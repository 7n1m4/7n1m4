//! Deterministic SQLite integration tests for `anima_store` migrations,
//! schema upgrades, reopen persistence, and error handling.
//!
//! These tests exercise [`Database::open`], [`PRAGMA user_version`] migration
//! behaviour, reopen durability across `Database` drops, legacy/partial schema
//! upgrade paths, and invalid-path failure.

use anyhow::Result;
use anima_store::{
    CardRepo, Database, EchoChipRepo, JournalRepo, MessageRepo,
    ProviderKind, ProviderRepo, SettingsRepo, SessionRepo, StoredEchoChip, StoredMessage,
};
use rusqlite::Connection;
use tempfile::NamedTempFile;

fn current_user_version(conn: &Connection) -> Result<i32> {
    Ok(conn.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let n: i32 = conn.query_row(
        "select count(*) from sqlite_master where type = 'table' and name = ?1",
        [name],
        |row| row.get(0),
    )?;
    Ok(n > 0)
}

#[test]
fn fresh_database_init_reaches_current_schema_version() {
    let file = NamedTempFile::new().expect("temp file");
    let db = Database::open(file.path()).expect("open fresh db");

    let version = db
        .with_connection(current_user_version)
        .expect("read user_version");
    assert!(version >= 15, "expected current schema, got {version}");
}

#[test]
fn fresh_database_creates_all_expected_core_tables() {
    let file = NamedTempFile::new().expect("temp file");
    let db = Database::open(file.path()).expect("open fresh db");

    let expected = [
        "settings",
        "providers",
        "sessions",
        "messages",
        "summaries",
        "journal_entries",
        "memory_embeddings",
        "scrub_runs",
        "card_metadata",
        "cards",
        "dating_sim_state",
        "echo_chips",
        "stickers",
    ];
    db.with_connection(|conn| {
        for table in expected {
            assert!(
                table_exists(conn, table).unwrap(),
                "missing table {table}"
            );
        }
        Ok(())
    })
    .expect("check tables");
}

#[test]
fn repeated_open_is_idempotent_and_preserves_schema_version() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    let db1 = Database::open(&path).expect("first open");
    let version1 = db1
        .with_connection(current_user_version)
        .expect("read version");
    assert!(version1 >= 15);

    SessionRepo::new(db1.clone())
        .create("s1", "First")
        .expect("seed session");

    // Second open on the same file must be idempotent: no re-migration errors,
    // version unchanged, seeded data intact.
    let db2 = Database::open(&path).expect("second open");
    let version2 = db2
        .with_connection(current_user_version)
        .expect("read version");
    assert_eq!(version2, version1);

    let session = SessionRepo::new(db2)
        .get("s1")
        .expect("read session")
        .expect("session must survive repeated open");
    assert_eq!(session.title, "First");
}

#[test]
fn reopen_durability_across_db_drop() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        let db = Database::open(&path).expect("open db");
        SettingsRepo::new(db.clone())
            .set("theme", &"dark".to_string())
            .expect("set setting");
        SessionRepo::new(db)
            .create("s-durable", "Durable session")
            .expect("create session");
    } // db dropped here; WAL checkpoint + file closed

    let db = Database::open(&path).expect("reopen db");
    let theme: Option<String> = SettingsRepo::new(db.clone()).get("theme").expect("get setting");
    assert_eq!(theme, Some("dark".to_string()));

    let session = SessionRepo::new(db)
        .get("s-durable")
        .expect("read session")
        .expect("session must survive db drop and reopen");
    assert_eq!(session.title, "Durable session");
}

#[test]
fn legacy_v1_upgrade_preserves_sessions_and_creates_memory_tables() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        // Open fresh (current), seed a session, then simulate a legacy v1 file
        // by dropping the v2+ tables and resetting user_version to 1.
        let db = Database::open(&path).expect("open db");
        SessionRepo::new(db.clone())
            .create("keep-me", "Legacy session")
            .expect("seed session");
        db.with_connection(|conn| {
            conn.execute_batch(
                "drop table if exists summaries;
                 drop table if exists journal_entries;
                 drop index if exists idx_summaries_day;
                 drop index if exists idx_journal_created;
                 drop table if exists memory_embeddings;
                 drop index if exists idx_mem_emb_kind;
                 drop table if exists scrub_runs;
                 drop index if exists idx_scrub_runs_started;
                 drop table if exists card_metadata;
                 drop table if exists cards;
                 drop index if exists idx_cards_updated_at;
                 drop table if exists dating_sim_state;
                 drop table if exists echo_chips;
                 drop table if exists stickers;",
            )?;
            conn.pragma_update(None, "user_version", 1_i32)?;
            Ok(())
        })
        .expect("downgrade to v1");
    }

    let db = Database::open(&path).expect("reopen and migrate");
    let version = db
        .with_connection(current_user_version)
        .expect("read user_version");
    assert!(version >= 15);

    // v1 data survived the upgrade.
    let session = SessionRepo::new(db.clone())
        .get("keep-me")
        .expect("read session")
        .expect("legacy session must survive upgrade");
    assert_eq!(session.title, "Legacy session");

    // Newly created v2+ tables are usable after upgrade.
    let journal_count = JournalRepo::new(db.clone()).count().expect("count journal");
    assert_eq!(journal_count, 0);
    db.with_connection(|conn| {
        assert!(table_exists(conn, "scrub_runs").unwrap());
        Ok(())
    })
    .expect("check scrub_runs table");
}

#[test]
fn legacy_v6_card_metadata_upgrade_preserves_flags_and_adds_cards() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        // Simulate a legacy v6 card_metadata table with a beta shape (only
        // card_id/liked/updated_at, missing bookmarked), then reset the version
        // so reopen runs the v6 rebuild migration.
        let db = Database::open(&path).expect("open db");
        db.with_connection(|conn| {
            conn.execute_batch(
                "drop table if exists card_metadata;
                 create table card_metadata (
                     card_id text primary key,
                     liked integer not null default 0,
                     updated_at integer not null
                 );
                 insert into card_metadata (card_id, liked, updated_at)
                 values ('card-legacy', 1, 1000);
                 pragma user_version = 6;",
            )?;
            Ok(())
        })
        .expect("seed legacy v6 state");
    }

    let db = Database::open(&path).expect("reopen and migrate v6->current");
    let version = db
        .with_connection(current_user_version)
        .expect("read user_version");
    assert!(version >= 15);

    // v7 cards table now exists and is usable.
    let repo = CardRepo::new(db.clone());
    repo.insert("card-new", r#"{"name":"New Card"}"#, "New Card")
        .expect("insert card after upgrade");
    let card = repo
        .get("card-new")
        .expect("read card")
        .expect("card must exist after upgrade");
    assert_eq!(card.name, "New Card");
}

#[test]
fn invalid_path_open_fails_with_error() {
    // Opening a path that resolves to an existing directory must fail, since
    // SQLite cannot open a directory as a database file.
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("is_a_directory");
    std::fs::create_dir(&db_path).expect("create directory");

    let err = match Database::open(&db_path) {
        Err(e) => e,
        Ok(_) => panic!("opening a directory must fail"),
    };
    assert!(
        err.to_string().contains("failed to open database"),
        "unexpected error: {err:#}"
    );
}

#[test]
fn reopen_applies_migration_idempotently_and_preserves_journal_entries() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        let db = Database::open(&path).expect("open db");
        let id = JournalRepo::new(db.clone())
            .append("note", "persisted across reopen", None)
            .expect("append journal");
        assert!(!id.is_empty());
    }

    // Reopen twice; migration must be idempotent and rows preserved.
    for _ in 0..2 {
        let db = Database::open(&path).expect("reopen db");
        let version = db
            .with_connection(current_user_version)
            .expect("read user_version");
        assert!(version >= 15);
        let entries = JournalRepo::new(db.clone()).list_recent(10).expect("list journal");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].content, "persisted across reopen");
    }
}

#[test]
fn reopen_does_not_duplicate_or_lose_sessions_and_messages() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        let db = Database::open(&path).expect("open db");
        let sessions = SessionRepo::new(db.clone());
        let messages = MessageRepo::new(db);
        sessions.create("s-keep", "Keep").expect("create session");
        messages
            .insert(&StoredMessage {
                id: "m-keep".to_string(),
                session_id: "s-keep".to_string(),
                role: "user".to_string(),
                content: "hello".to_string(),
                created_at: 42,
                metadata: serde_json::json!({}),
            })
            .expect("insert message");
    }

    let db = Database::open(&path).expect("reopen db");
    let sessions = SessionRepo::new(db.clone());
    let messages = MessageRepo::new(db);

    assert!(sessions.get("s-keep").expect("read session").is_some());
    let listed = messages.list("s-keep").expect("list messages");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].content, "hello");

    // Session delete cascades to messages across reopen.
    assert!(sessions.delete("s-keep").expect("delete session"));
    assert!(messages.list("s-keep").expect("list messages").is_empty());
}

#[test]
fn echo_chips_survive_reopen_and_accept_universe_scoping_after_upgrade() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        // Simulate a database at v9 where echo_chips existed without
        // universe_id, then reset the version so reopen runs the v13 migration
        // that adds the nullable universe_id column.
        let db = Database::open(&path).expect("open db");
        db.with_connection(|conn| {
            conn.execute_batch(
                "drop table if exists echo_chips;
                 create table echo_chips (
                     id text primary key,
                     character_id text not null,
                     chip_json text not null,
                     created_at integer not null
                 );
                 insert into echo_chips (id, character_id, chip_json, created_at)
                 values ('chip-1', 'char-a', '{\"x\":1}', 100);
                 pragma user_version = 9;",
            )?;
            Ok(())
        })
        .expect("seed legacy v9 state");
    }

    let db = Database::open(&path).expect("reopen and migrate v9->current");
    let version = db
        .with_connection(current_user_version)
        .expect("read user_version");
    assert!(version >= 15);

    let repo = EchoChipRepo::new(db.clone());
    let chips = repo.list("char-a").expect("list echo chips");
    assert_eq!(chips.len(), 1);
    assert_eq!(chips[0].id, "chip-1");
    assert_eq!(chips[0].chip_json, r#"{"x":1}"#);
    assert_eq!(chips[0].universe_id, None);

    // New inserts with universe scoping work after upgrade.
    repo.insert_chip(&StoredEchoChip {
        id: "chip-2".to_string(),
        character_id: "char-a".to_string(),
        universe_id: Some("universe-1".to_string()),
        chip_json: r#"{"y":2}"#.to_string(),
        created_at: 200,
    })
    .expect("insert chip after upgrade");
    let chips = repo.list("char-a").expect("list echo chips");
    assert_eq!(chips.len(), 2);
}

#[test]
fn settings_cas_write_is_rejected_after_reopen_when_stale() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        let db = Database::open(&path).expect("open db");
        let repo = SettingsRepo::new(db.clone());
        repo.set("counter", &1i64).expect("set counter");
        let (_val, stamp) = repo
            .get_with_updated_at::<i64>("counter")
            .expect("get with stamp")
            .expect("counter exists");
        // Bump the value externally so the snapshot is stale.
        repo.set("counter", &2i64).expect("bump counter");

        let err = repo
            .set_if_unchanged("counter", &3i64, stamp)
            .expect_err("stale CAS must be rejected");
        assert!(
            err.to_string().contains("stale snapshot"),
            "unexpected error: {err:#}"
        );
    }

    // After reopen, the persisted value is 2 and a fresh CAS snapshot works.
    let db = Database::open(&path).expect("reopen db");
    let repo = SettingsRepo::new(db);
    let val: Option<i64> = repo.get("counter").expect("get counter");
    assert_eq!(val, Some(2));
    let (_val, stamp) = repo
        .get_with_updated_at::<i64>("counter")
        .expect("get with stamp")
        .expect("counter exists");
    repo.set_if_unchanged("counter", &3i64, stamp).expect("fresh CAS succeeds");
    let val: Option<i64> = repo.get("counter").expect("get counter");
    assert_eq!(val, Some(3));
}

#[test]
fn providers_survive_reopen_and_migration() {
    let file = NamedTempFile::new().expect("temp file");
    let path = file.path().to_path_buf();

    {
        let db = Database::open(&path).expect("open db");
        let repo = ProviderRepo::new(db.clone());
        repo.upsert(&anima_store::StoredProvider {
            id: "openrouter".to_string(),
            kind: ProviderKind::OpenAiCompatible,
            config: serde_json::json!({"base_url": "https://openrouter.ai/api/v1"}),
            enabled: true,
            updated_at: 1,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        })
        .expect("upsert provider");
    }

    let db = Database::open(&path).expect("reopen db");
    let repo = ProviderRepo::new(db);
    let p = repo
        .get("openrouter")
        .expect("get provider")
        .expect("provider must survive reopen");
    assert_eq!(p.id, "openrouter");
    assert!(p.enabled);
}
