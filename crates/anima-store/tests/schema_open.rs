// SPDX-License-Identifier: MIT

use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider, SCHEMA_VERSION};
use anyhow::Result;
use rusqlite::Connection;
use tempfile::NamedTempFile;

fn user_version(conn: &Connection) -> rusqlite::Result<i32> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
}

fn seed_rejected_database(path: &std::path::Path, version: i32) {
    let conn = Connection::open(path).expect("open fixture database");
    conn.execute_batch(
        "PRAGMA journal_mode = DELETE;
         CREATE TABLE sentinel (value TEXT NOT NULL);
         INSERT INTO sentinel (value) VALUES ('preserve me');",
    )
    .expect("seed fixture data");
    conn.pragma_update(None, "user_version", version)
        .expect("set fixture schema version");
}

fn assert_rejected_without_changes(path: &std::path::Path, version: i32) {
    let original_bytes = std::fs::read(path).expect("read fixture bytes");
    let result = Database::open(path);
    assert!(
        result.is_err(),
        "schema version {version} must be rejected, not treated as an empty/current schema"
    );
    assert_eq!(
        std::fs::read(path).expect("read database after rejected open"),
        original_bytes,
        "rejected open must not change the database file"
    );

    let conn = Connection::open(path).expect("reopen unchanged fixture");
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("read journal mode");
    assert_eq!(journal_mode, "delete");
    assert_eq!(user_version(&conn).expect("read schema version"), version);
    let value: String = conn
        .query_row("SELECT value FROM sentinel", [], |row| row.get(0))
        .expect("read retained sentinel");
    assert_eq!(value, "preserve me");
}

#[test]
fn future_version_is_rejected_before_wal_or_schema_changes() {
    let file = NamedTempFile::new().expect("temp file");
    seed_rejected_database(file.path(), SCHEMA_VERSION + 1);

    assert_rejected_without_changes(file.path(), SCHEMA_VERSION + 1);
}

#[test]
fn negative_version_is_rejected_without_falling_back_to_zero() {
    let file = NamedTempFile::new().expect("temp file");
    seed_rejected_database(file.path(), -1);

    assert_rejected_without_changes(file.path(), -1);
}

#[test]
fn corrupt_database_is_rejected_without_replacing_its_contents() {
    let file = NamedTempFile::new().expect("temp file");
    let corrupt_bytes = b"not a SQLite database";
    std::fs::write(file.path(), corrupt_bytes).expect("write corrupt fixture");

    assert!(Database::open(file.path()).is_err());
    assert_eq!(
        std::fs::read(file.path()).expect("read corrupt fixture after rejected open"),
        corrupt_bytes
    );
}

#[cfg(unix)]
#[test]
fn final_symlink_database_path_is_rejected_without_touching_target() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().expect("temp dir");
    let target = dir.path().join("database.sqlite");
    let alias = dir.path().join("database-alias.sqlite");
    seed_rejected_database(&target, SCHEMA_VERSION);
    let original_bytes = std::fs::read(&target).expect("read fixture bytes");
    symlink(&target, &alias).expect("create database symlink");

    assert!(
        Database::open(&alias).is_err(),
        "SQLite must reject a database path whose final component is a symlink"
    );
    assert_eq!(
        std::fs::read(&target).expect("read target after rejected open"),
        original_bytes
    );
    let conn = Connection::open(&target).expect("open unchanged target");
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("read target journal mode");
    assert_eq!(journal_mode, "delete");
}

#[test]
fn older_version_migrates_and_preserves_existing_rows() -> Result<()> {
    assert_eq!(SCHEMA_VERSION, 15);
    let file = NamedTempFile::new().expect("temp file");
    let conn = Connection::open(file.path())?;
    conn.execute_batch(
        "PRAGMA journal_mode = DELETE;
         CREATE TABLE providers (
             id TEXT NOT NULL PRIMARY KEY,
             kind TEXT NOT NULL,
             config TEXT NOT NULL,
             enabled INTEGER NOT NULL DEFAULT 1,
             updated_at INTEGER NOT NULL,
             instance_id TEXT NOT NULL DEFAULT '',
             label TEXT NOT NULL DEFAULT '',
             is_primary INTEGER NOT NULL DEFAULT 0
         );
         INSERT INTO providers (id, kind, config, enabled, updated_at, instance_id, label, is_primary)
         VALUES ('provider-1', 'openai', '{\"model\":\"model-a\"}', 1, 100, 'named', 'Named', 1);
         CREATE TABLE sessions (
             id TEXT PRIMARY KEY,
             title TEXT NOT NULL DEFAULT '',
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL,
             metadata TEXT NOT NULL DEFAULT '{}'
         );
         INSERT INTO sessions (id, title, created_at, updated_at, metadata)
         VALUES ('session-1', 'Keep session', 101, 102, '{\"source\":\"legacy\"}');
         CREATE TABLE messages (
             id TEXT PRIMARY KEY,
             session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
             role TEXT NOT NULL,
             content TEXT NOT NULL,
             created_at INTEGER NOT NULL,
             metadata TEXT NOT NULL DEFAULT '{}'
         );
         INSERT INTO messages (id, session_id, role, content, created_at, metadata)
         VALUES ('message-1', 'session-1', 'user', 'Keep message', 103, '{\"source\":\"legacy\"}');
         PRAGMA user_version = 14;",
    )?;
    drop(conn);

    let db = Database::open(file.path())?;
    // The v14 key allowed only one row per provider. A new default account
    // must now coexist with the named account without rewriting its legacy kind.
    let providers = ProviderRepo::new(db.clone());
    let default = StoredProvider {
        id: "provider-1".into(),
        kind: ProviderKind::OpenAiCompatible,
        config: serde_json::json!({"model": "model-b"}),
        enabled: true,
        updated_at: 104,
        instance_id: String::new(),
        label: "Default".into(),
        is_primary: false,
    };
    providers.upsert(&default)?;
    assert_eq!(providers.get_instance("provider-1", "")?, Some(default));

    db.with_connection(|conn| {
        assert_eq!(user_version(conn)?, SCHEMA_VERSION);

        let provider: (String, String, String, String) = conn.query_row(
            "SELECT id, instance_id, kind, config FROM providers WHERE instance_id = 'named'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        assert_eq!(
            provider,
            (
                "provider-1".to_string(),
                "named".to_string(),
                "openai".to_string(),
                "{\"model\":\"model-a\"}".to_string(),
            )
        );

        let session: (String, String, i64, i64, String) = conn.query_row(
            "SELECT id, title, created_at, updated_at, metadata FROM sessions",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )?;
        assert_eq!(
            session,
            (
                "session-1".to_string(),
                "Keep session".to_string(),
                101,
                102,
                "{\"source\":\"legacy\"}".to_string(),
            )
        );

        let message: (String, String, String, String, i64, String) = conn.query_row(
            "SELECT id, session_id, role, content, created_at, metadata FROM messages",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )?;
        assert_eq!(
            message,
            (
                "message-1".to_string(),
                "session-1".to_string(),
                "user".to_string(),
                "Keep message".to_string(),
                103,
                "{\"source\":\"legacy\"}".to_string(),
            )
        );
        Ok(())
    })?;

    Ok(())
}
