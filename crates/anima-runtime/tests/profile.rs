// SPDX-License-Identifier: MIT
//! Disposable profile ownership, upgrade, and recovery proofs.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anima_runtime::{profile::ProfileHealth, OpenError, ProfilePaths, Runtime, RuntimeError};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

fn fixture() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

fn create_database(paths: &ProfilePaths) {
    fs::create_dir_all(&paths.data).unwrap();
    let database = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
    database
        .with_connection(|connection| {
            connection.execute_batch(
                "INSERT INTO settings (key, value, updated_at)
                 VALUES ('fixture/identity', '\"identity-42\"', 1);
                 CREATE TABLE recovery_probe (id TEXT PRIMARY KEY, payload TEXT NOT NULL);",
            )?;
            Ok(())
        })
        .unwrap();
}

fn wal_writer(paths: &ProfilePaths) -> Connection {
    let connection = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA wal_autocheckpoint=0;
             PRAGMA wal_checkpoint(TRUNCATE);
             INSERT INTO recovery_probe VALUES ('wal-only', 'recover this committed row');",
        )
        .unwrap();
    assert!(
        fs::metadata(paths.data.join("airi.sqlite-wal"))
            .unwrap()
            .len()
            > 0
    );
    connection
}

fn remove_database_sidecars(paths: &ProfilePaths) {
    for suffix in ["-wal", "-shm", "-journal"] {
        let path = paths.data.join(format!("airi.sqlite{suffix}"));
        if path.try_exists().unwrap() {
            fs::remove_file(path).unwrap();
        }
    }
}

fn latest_directory(paths: &ProfilePaths) -> PathBuf {
    let pointer: Value =
        serde_json::from_slice(&fs::read(paths.data.join("rollback/latest.json")).unwrap())
            .unwrap();
    paths
        .data
        .join("rollback")
        .join(pointer["directory"].as_str().unwrap())
}

fn read_database(path: &Path) -> Connection {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .unwrap()
}

fn assert_open_error(paths: ProfilePaths, expected: OpenError) {
    match Runtime::open(paths) {
        Err(error) => assert_eq!(error, expected),
        Ok(_) => panic!("profile unexpectedly accepted a rejected fixture"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn profile_health_bounds_counts_measures_ownership_and_rejects_closed_handles() {
    let (_directory, paths) = fixture();
    let before_open = Instant::now();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let after_open = Instant::now();
    let handle = runtime.handle();
    let empty = handle.profile_health().await.unwrap();
    assert_eq!((empty.sessions, empty.messages), (0, 0));

    let db = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute(
        "INSERT INTO sessions (id, title, created_at, updated_at) VALUES ('s', 'private', 1, 1)",
        [],
    )
    .unwrap();
    db.execute(
        "WITH RECURSIVE rows(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM rows WHERE n < ?1)
         INSERT INTO messages (id, session_id, role, content, created_at)
         SELECT n, 's', 'user', 'private', n FROM rows",
        [ProfileHealth::COUNT_LIMIT + 1],
    )
    .unwrap();
    let lower_bound = after_open.elapsed();
    let report = handle.profile_health().await.unwrap();
    assert_eq!(
        (report.sessions, report.messages),
        (1, ProfileHealth::COUNT_LIMIT)
    );
    assert!((lower_bound..=before_open.elapsed()).contains(&report.uptime));
    drop(db);
    runtime.shutdown().await.unwrap();
    assert!(matches!(
        handle.profile_health().await,
        Err(RuntimeError::Closed)
    ));
}

#[test]
fn preview_resolves_missing_descendants_and_refuses_production_names_without_discovery() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory
        .path()
        .canonicalize()
        .unwrap()
        .join("not-created/preview");
    let paths = ProfilePaths::preview(&root).unwrap();
    assert_eq!(paths.data, root.join("data"));
    assert_eq!(paths.support, root.join("support"));
    assert_eq!(paths.cache, root.join("cache"));
    assert!(!root.exists());
    assert_eq!(
        ProfilePaths::preview(Path::new("relative-profile")).unwrap_err(),
        OpenError::InvalidPath
    );
    for production in [
        "airi-slint",
        "com.example.anima_control",
        "anima_control",
        "com.example/anima_control",
        "com.example.animaControl",
        "org.moeru.airi.anima_control",
        "AppData/Roaming/com.example/anima_control",
        "Library/Application Support/com.example.animaControl",
    ] {
        assert_eq!(
            ProfilePaths::preview(&directory.path().join(production).join("preview")).unwrap_err(),
            OpenError::InvalidPath,
            "{production} must not become a preview profile"
        );
    }
}

#[test]
fn direct_open_rejects_file_relative_and_overlapping_roots_without_creating_another_profile() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let file = root.join("profile-is-a-file");
    fs::write(&file, b"preserve selected file").unwrap();
    let error = ProfilePaths::preview(&file).unwrap_err();
    assert_eq!(error, OpenError::InvalidPath);
    let guidance = error.to_string();
    assert!(guidance.contains("directory"));
    assert!(!guidance.contains("profile-is-a-file"));
    for paths in [
        ProfilePaths {
            data: file.clone(),
            support: root.join("support"),
            cache: root.join("cache"),
        },
        ProfilePaths {
            data: root.join("data"),
            support: file.clone(),
            cache: root.join("cache"),
        },
        ProfilePaths {
            data: PathBuf::from("relative"),
            support: root.join("support"),
            cache: root.join("cache"),
        },
        ProfilePaths {
            data: root.join("shared"),
            support: root.join("shared"),
            cache: root.join("cache"),
        },
        ProfilePaths {
            data: root.join("shared"),
            support: root.join("shared/support"),
            cache: root.join("cache"),
        },
    ] {
        assert_open_error(paths, OpenError::InvalidPath);
    }
    assert_eq!(fs::read(&file).unwrap(), b"preserve selected file");
    for name in ["data", "support", "cache", "shared"] {
        assert!(!root.join(name).try_exists().unwrap());
    }
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn preview_refuses_a_child_or_root_alias_into_production() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("sentinel"), b"unchanged").unwrap();
    symlink(outside.path(), directory.path().join("data")).unwrap();
    assert_eq!(
        ProfilePaths::preview(directory.path()).unwrap_err(),
        OpenError::InvalidPath
    );
    assert_eq!(
        fs::read(outside.path().join("sentinel")).unwrap(),
        b"unchanged"
    );

    let production = outside.path().join("airi-slint");
    fs::create_dir(&production).unwrap();
    let alias = outside.path().join("friendly-preview");
    symlink(&production, &alias).unwrap();
    assert_eq!(
        ProfilePaths::preview(&alias).unwrap_err(),
        OpenError::InvalidPath
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exclusive_owner_releases_on_shutdown_and_drop_even_with_old_handles() {
    let (_directory, paths) = fixture();
    fs::create_dir_all(&paths.data).unwrap();
    fs::write(paths.data.join("anima.lock"), b"stable inode contents").unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let stale_handle = runtime.handle();
    assert_open_error(paths.clone(), OpenError::InUse);
    assert_eq!(
        fs::read(paths.data.join("anima.lock")).unwrap(),
        b"stable inode contents"
    );

    runtime.shutdown().await.unwrap();
    let next = Runtime::open(paths.clone()).unwrap();
    assert!(stale_handle.draft("session").await.is_err());
    let another_stale_handle = next.handle();
    drop(next);
    let final_owner = Runtime::open(paths.clone()).unwrap();
    assert!(another_stale_handle.draft("session").await.is_err());
    drop(final_owner);
    assert!(paths.data.join("anima.lock").is_file());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selected_profile_writes_survive_reopen_and_never_leak_into_a_second_profile() {
    let (_first_directory, first_paths) = fixture();
    let (second_directory, second_paths) = fixture();
    let first = Runtime::open(first_paths.clone()).unwrap();
    let session = first
        .handle()
        .create_session("first profile conversation")
        .await
        .unwrap();
    first
        .handle()
        .set_draft(&session.id, "first profile unsent text".to_owned())
        .await
        .unwrap();
    first.shutdown().await.unwrap();
    assert!(first_paths.data.join("airi.sqlite").is_file());
    assert_eq!(fs::read_dir(second_directory.path()).unwrap().count(), 0);
    let reopened = Runtime::open(first_paths.clone()).unwrap();
    assert_eq!(
        reopened.handle().draft(&session.id).await.unwrap(),
        "first profile unsent text"
    );
    let sessions = reopened.handle().sessions().await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, session.id);
    assert_eq!(sessions[0].title, "first profile conversation");

    let second = Runtime::open(second_paths.clone()).unwrap();
    let second_session = second
        .handle()
        .create_session("second profile conversation")
        .await
        .unwrap();
    assert_ne!(second_session.id, session.id);
    second
        .handle()
        .set_draft(&second_session.id, "second profile unsent text".to_owned())
        .await
        .unwrap();
    assert_eq!(
        second.handle().sessions().await.unwrap()[0].title,
        "second profile conversation"
    );
    assert_eq!(
        reopened.handle().sessions().await.unwrap()[0].id,
        session.id
    );
    assert_eq!(second.handle().draft(&session.id).await.unwrap(), "");
    assert_eq!(
        reopened.handle().draft(&second_session.id).await.unwrap(),
        ""
    );
    second.shutdown().await.unwrap();
    reopened.shutdown().await.unwrap();
    assert!(second_paths.data.join("airi.sqlite").is_file());

    // A live draft cache can hide a shared support file until both owners restart.
    for (paths, own, other, draft) in [
        (
            first_paths,
            &session,
            &second_session,
            "first profile unsent text",
        ),
        (
            second_paths,
            &second_session,
            &session,
            "second profile unsent text",
        ),
    ] {
        let runtime = Runtime::open(paths).unwrap();
        let handle = runtime.handle();
        let sessions = handle.sessions().await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, own.id);
        assert_eq!(sessions[0].title, own.title);
        assert_eq!(handle.draft(&own.id).await.unwrap(), draft);
        assert_eq!(handle.draft(&other.id).await.unwrap(), "");
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_first_use_records_absent_support_files_and_never_reseeds_a_lost_adopted_database() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory
        .path()
        .canonicalize()
        .unwrap()
        .join("new/nested/profile");
    let paths = ProfilePaths::preview(&root).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let complete = latest_directory(&paths);
    let manifest: Value =
        serde_json::from_slice(&fs::read(complete.join("complete.json")).unwrap()).unwrap();
    for name in ["acp.json", "composer_drafts.json", "scenes.json"] {
        assert!(
            manifest["files"][name].is_null(),
            "first-use absence of {name} is recoverable"
        );
    }
    assert!(manifest["files"]["airi.sqlite"].is_object());
    assert_eq!(manifest["schema"], anima_store::SCHEMA_VERSION);
    runtime
        .handle()
        .set_draft("session", "first-use text".to_owned())
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths.clone()).unwrap();
    assert_eq!(
        reopened.handle().draft("session").await.unwrap(),
        "first-use text"
    );
    assert_eq!(latest_directory(&paths), complete);
    reopened.shutdown().await.unwrap();
    drop(reopened);
    fs::remove_file(paths.data.join("airi.sqlite")).unwrap();
    assert_open_error(paths.clone(), OpenError::Storage);
    assert!(!paths.data.join("airi.sqlite").exists());
    assert_eq!(latest_directory(&paths), complete);

    // A partial restore may lose both the live database and the latest pointer.
    // No sidecar should be needed to recognize the surviving completed image.
    remove_database_sidecars(&paths);
    let marker = paths.data.join("rollback/latest.json");
    fs::remove_file(&marker).unwrap();
    let image = fs::read(complete.join("airi.sqlite")).unwrap();
    let manifest = fs::read(complete.join("complete.json")).unwrap();
    assert_open_error(paths.clone(), OpenError::Storage);
    assert!(!paths.data.join("airi.sqlite").try_exists().unwrap());
    assert!(!marker.try_exists().unwrap());
    assert_eq!(fs::read(complete.join("airi.sqlite")).unwrap(), image);
    assert_eq!(fs::read(complete.join("complete.json")).unwrap(), manifest);
}

#[tokio::test]
async fn interrupted_first_use_with_only_an_absence_snapshot_can_retry() {
    let (_directory, paths) = fixture();
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);

    // Publishing the database image can succeed before the pointer advances
    // from the initial absence record. The stale marker cannot authorize a reset.
    let rollback = paths.data.join("rollback");
    let complete = latest_directory(&paths);
    let absence = fs::read_dir(&rollback)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path != &complete && path.join("complete.json").is_file())
        .unwrap();
    let marker = rollback.join("latest.json");
    let mut pointer: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    pointer["directory"] = Value::from(absence.file_name().unwrap().to_str().unwrap());
    fs::write(&marker, serde_json::to_vec(&pointer).unwrap()).unwrap();
    let database = paths.data.join("airi.sqlite");
    remove_database_sidecars(&paths);
    fs::write(&database, []).unwrap();
    assert_open_error(paths.clone(), OpenError::Storage);
    assert_eq!(fs::metadata(&database).unwrap().len(), 0);
    assert_eq!(latest_directory(&paths), absence);

    // Before the rename only the absence record is published. This state is
    // genuinely retryable, even with the interrupted staging directory present.
    fs::rename(complete, rollback.join(".incomplete-fixture")).unwrap();
    let retry = Runtime::open(paths.clone()).unwrap();
    retry.shutdown().await.unwrap();
    assert!(paths.data.join("airi.sqlite").is_file());
    assert!(latest_directory(&paths).join("airi.sqlite").is_file());
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ambiguous_legacy_pid_blocks_adoption_without_stranding_the_stable_lock() {
    let (_directory, paths) = fixture();
    fs::create_dir_all(&paths.data).unwrap();
    let legacy = paths.data.join("airi-slint.lock");
    for contents in ["not-a-proven-dead-pid", "0", "4294967296", "+12", ""] {
        fs::write(&legacy, contents).unwrap();
        assert_open_error(paths.clone(), OpenError::InUse);
        assert!(!paths.data.join("airi.sqlite").exists());
        assert!(!paths.support.exists());
        assert!(!paths.cache.exists());
        assert_eq!(fs::read(&legacy).unwrap(), contents.as_bytes());
    }
    fs::remove_file(&legacy).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    assert_eq!(
        fs::read_to_string(&legacy).unwrap().trim(),
        std::process::id().to_string()
    );
    drop(runtime);
    assert!(!legacy.exists());
    let reopened = Runtime::open(paths).unwrap();
    drop(reopened);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adoption_backup_recovers_wal_and_support_files_into_an_empty_scratch_profile() {
    let (_directory, paths) = fixture();
    create_database(&paths);
    fs::create_dir_all(&paths.support).unwrap();
    let drafts = br#"{"version":1,"drafts":{"session":"unfinished","":"blank-session"}}"#;
    let scenes = br#"{"entries":[],"activeId":null,"activeByCard":{}}"#;
    let acp = br#"{"server":"local fixture"}"#;
    fs::write(paths.data.join("acp.json"), acp).unwrap();
    fs::write(paths.support.join("composer_drafts.json"), drafts).unwrap();
    fs::write(paths.support.join("scenes.json"), scenes).unwrap();
    let writer = wal_writer(&paths);

    let runtime = Runtime::open(paths.clone()).unwrap();
    let snapshot = latest_directory(&paths);
    let restored_database = read_database(&snapshot.join("airi.sqlite"));
    assert_eq!(
        restored_database
            .query_row(
                "SELECT payload FROM recovery_probe WHERE id='wal-only'",
                [],
                |row| { row.get::<_, String>(0) }
            )
            .unwrap(),
        "recover this committed row"
    );
    assert_eq!(
        restored_database
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
            .unwrap(),
        anima_store::SCHEMA_VERSION
    );
    assert_eq!(
        fs::read(snapshot.join("composer_drafts.json")).unwrap(),
        drafts
    );
    assert_eq!(fs::read(snapshot.join("scenes.json")).unwrap(), scenes);
    let manifest: Value =
        serde_json::from_slice(&fs::read(snapshot.join("complete.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["files"]["acp.json"]["sha256"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert_eq!(fs::read(snapshot.join("acp.json")).unwrap(), acp);
    assert!(manifest["files"]["composer_drafts.json"].is_object());
    assert_eq!(manifest["rows"]["recovery_probe"], 1);
    assert!(!snapshot.join("airi.sqlite-wal").exists());
    assert!(!snapshot.join("airi.sqlite-shm").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for sidecar in ["airi.sqlite-wal", "airi.sqlite-shm"] {
            assert_eq!(
                fs::metadata(paths.data.join(sidecar))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
    drop(restored_database);
    runtime.shutdown().await.unwrap();
    drop(writer);

    let (_restore_directory, restored_paths) = fixture();
    fs::create_dir_all(&restored_paths.data).unwrap();
    fs::create_dir_all(&restored_paths.support).unwrap();
    fs::copy(
        snapshot.join("airi.sqlite"),
        restored_paths.data.join("airi.sqlite"),
    )
    .unwrap();
    for file in ["composer_drafts.json", "scenes.json"] {
        fs::copy(snapshot.join(file), restored_paths.support.join(file)).unwrap();
    }
    let restored = Runtime::open(restored_paths.clone()).unwrap();
    assert_eq!(
        restored.handle().draft("session").await.unwrap(),
        "unfinished"
    );
    assert_eq!(restored.handle().draft("").await.unwrap(), "blank-session");
    let restored_connection = read_database(&restored_paths.data.join("airi.sqlite"));
    assert_eq!(
        restored_connection
            .query_row(
                "SELECT value FROM settings WHERE key='fixture/identity'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "\"identity-42\""
    );
    assert_eq!(
        restored_connection
            .query_row("SELECT payload FROM recovery_probe", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        "recover this committed row"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn older_schema_is_snapshotted_before_migration_and_current_reopen_keeps_that_snapshot() {
    let (_directory, paths) = fixture();
    create_database(&paths);
    let source = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    source
        .pragma_update(None, "user_version", anima_store::SCHEMA_VERSION - 1)
        .unwrap();
    drop(source);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let snapshot = latest_directory(&paths);
    let before = read_database(&snapshot.join("airi.sqlite"));
    assert_eq!(
        before
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
            .unwrap(),
        anima_store::SCHEMA_VERSION - 1
    );
    let after = read_database(&paths.data.join("airi.sqlite"));
    assert_eq!(
        after
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
            .unwrap(),
        anima_store::SCHEMA_VERSION
    );
    drop(after);
    drop(before);
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths.clone()).unwrap();
    assert_eq!(latest_directory(&paths), snapshot);
    drop(reopened);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_wal_writer_blocks_adoption_and_reopen_until_commit() {
    let (_directory, paths) = fixture();
    create_database(&paths);
    let writer = wal_writer(&paths);
    writer
        .execute_batch(
            "BEGIN IMMEDIATE;
             UPDATE recovery_probe SET payload='committed after conflict' WHERE id='wal-only';",
        )
        .unwrap();
    assert_open_error(paths.clone(), OpenError::InUse);
    assert!(!paths.data.join("rollback/latest.json").exists());

    writer.execute_batch("COMMIT").unwrap();
    let retry = Runtime::open(paths.clone()).unwrap();
    let snapshot = latest_directory(&paths);
    let backup = read_database(&snapshot.join("airi.sqlite"));
    assert_eq!(
        backup
            .query_row(
                "SELECT payload FROM recovery_probe WHERE id='wal-only'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "committed after conflict"
    );
    retry.shutdown().await.unwrap();

    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_open_error(paths.clone(), OpenError::InUse);
    assert_eq!(latest_directory(&paths), snapshot);
    writer.execute_batch("ROLLBACK").unwrap();
    Runtime::open(paths).unwrap().shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_uncooperative_sqlite_writer_fails_closed_and_releases_profile_ownership() {
    let (_directory, paths) = fixture();
    create_database(&paths);
    let writer = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=DELETE; BEGIN EXCLUSIVE;")
        .unwrap();
    assert_open_error(paths.clone(), OpenError::InUse);
    assert!(!paths.data.join("rollback/latest.json").exists());
    writer.execute_batch("ROLLBACK;").unwrap();
    drop(writer);
    let retry = Runtime::open(paths.clone()).unwrap();
    let connection = read_database(&paths.data.join("airi.sqlite"));
    assert_eq!(
        connection
            .query_row(
                "SELECT value FROM settings WHERE key='fixture/identity'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "\"identity-42\""
    );
    drop(retry);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn corrupt_and_future_databases_fail_closed_without_empty_replacements() {
    let (_directory, paths) = fixture();
    create_database(&paths);
    let connection = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .pragma_update(None, "user_version", anima_store::SCHEMA_VERSION + 1)
        .unwrap();
    connection
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    drop(connection);
    let original = fs::read(paths.data.join("airi.sqlite")).unwrap();
    assert_open_error(paths.clone(), OpenError::Storage);
    assert_eq!(fs::read(paths.data.join("airi.sqlite")).unwrap(), original);
    assert!(!paths.data.join("rollback/latest.json").exists());

    let (_corrupt_directory, corrupt_paths) = fixture();
    fs::create_dir_all(&corrupt_paths.data).unwrap();
    let corrupt = b"not a SQLite database; preserve this diagnostic fixture";
    fs::write(corrupt_paths.data.join("airi.sqlite"), corrupt).unwrap();
    assert_open_error(corrupt_paths.clone(), OpenError::Storage);
    assert_eq!(
        fs::read(corrupt_paths.data.join("airi.sqlite")).unwrap(),
        corrupt
    );
    assert!(!corrupt_paths.data.join("rollback/latest.json").exists());
}

#[tokio::test]
async fn a_truncated_database_never_replaces_the_adopted_recovery_image() {
    let (_directory, paths) = fixture();
    create_database(&paths);
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let backup = latest_directory(&paths);
    let file = paths.data.join("airi.sqlite");
    fs::write(&file, []).unwrap();

    assert_open_error(paths.clone(), OpenError::Storage);
    assert_eq!(fs::metadata(file).unwrap().len(), 0);
    assert_eq!(latest_directory(&paths), backup);
    let recovered = read_database(&backup.join("airi.sqlite"));
    assert_eq!(
        recovered
            .query_row(
                "SELECT value FROM settings WHERE key='fixture/identity'",
                [],
                |row| { row.get::<_, String>(0) }
            )
            .unwrap(),
        "\"identity-42\""
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_migration_preserves_source_rows_and_a_complete_pre_upgrade_recovery_image() {
    let (_directory, paths) = fixture();
    create_database(&paths);
    let connection = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute_batch(
            "DROP TABLE providers;
         CREATE TABLE providers (id TEXT PRIMARY KEY, config TEXT NOT NULL);
         INSERT INTO providers VALUES ('legacy-provider', '{\"api_key\":\"local-fixture-secret\"}');
         INSERT INTO recovery_probe VALUES ('pre-migration', 'do not discard');",
        )
        .unwrap();
    connection
        .pragma_update(None, "user_version", anima_store::SCHEMA_VERSION - 1)
        .unwrap();
    connection
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    drop(connection);
    assert_open_error(paths.clone(), OpenError::Storage);
    let source = read_database(&paths.data.join("airi.sqlite"));
    let snapshot = latest_directory(&paths);
    let backup = read_database(&snapshot.join("airi.sqlite"));
    for connection in [&source, &backup] {
        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
                .unwrap(),
            anima_store::SCHEMA_VERSION - 1
        );
        assert_eq!(
            connection
                .query_row("SELECT payload FROM recovery_probe", [], |row| row
                    .get::<_, String>(0))
                .unwrap(),
            "do not discard"
        );
        assert_eq!(
            connection
                .query_row("SELECT config FROM providers", [], |row| row
                    .get::<_, String>(0))
                .unwrap(),
            "{\"api_key\":\"local-fixture-secret\"}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn damaged_snapshot_marker_blocks_migration_and_retries_without_replacing_last_complete_image(
) {
    let (_directory, paths) = fixture();
    create_database(&paths);
    let adopted = Runtime::open(paths.clone()).unwrap();
    adopted.shutdown().await.unwrap();
    drop(adopted);
    let complete = latest_directory(&paths);
    let marker = paths.data.join("rollback/latest.json");
    let pointer = fs::read(&marker).unwrap();
    let stage = paths.data.join("rollback/.incomplete-fixture");
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("airi.sqlite"), b"interrupted backup bytes").unwrap();
    let connection = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .pragma_update(None, "user_version", anima_store::SCHEMA_VERSION - 1)
        .unwrap();
    connection
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    drop(connection);
    let damaged = b"incomplete recovery marker";
    fs::write(&marker, damaged).unwrap();
    assert_open_error(paths.clone(), OpenError::Backup);
    assert_eq!(fs::read(&marker).unwrap(), damaged);
    assert!(complete.join("complete.json").is_file());
    let unchanged = read_database(&paths.data.join("airi.sqlite"));
    assert_eq!(
        unchanged
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
            .unwrap(),
        anima_store::SCHEMA_VERSION - 1
    );
    drop(unchanged);
    fs::write(&marker, pointer).unwrap();
    let retry = Runtime::open(paths.clone()).unwrap();
    assert_ne!(latest_directory(&paths), complete);
    assert!(complete.join("complete.json").is_file());
    assert_eq!(
        fs::read(stage.join("airi.sqlite")).unwrap(),
        b"interrupted backup bytes"
    );
    drop(retry);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_backup_publication_preserves_closed_writer_database_and_wal_bytes() {
    use std::os::unix::fs::PermissionsExt;

    let (_directory, paths) = fixture();
    create_database(&paths);
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let complete = latest_directory(&paths);
    let marker = paths.data.join("rollback/latest.json");
    let pointer = fs::read(&marker).unwrap();
    let writer = wal_writer(&paths);
    writer
        .set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .unwrap();
    writer
        .pragma_update(None, "user_version", anima_store::SCHEMA_VERSION - 1)
        .unwrap();
    drop(writer);
    let database = paths.data.join("airi.sqlite");
    let wal = paths.data.join("airi.sqlite-wal");
    let database_bytes = fs::read(&database).unwrap();
    let wal_bytes = fs::read(&wal).unwrap();
    assert!(!wal_bytes.is_empty());

    fs::set_permissions(&marker, fs::Permissions::from_mode(0o400)).unwrap();
    assert_open_error(paths.clone(), OpenError::Backup);
    // Observe the source files before any reconnect can recover or checkpoint.
    assert!(
        fs::read(&database).unwrap() == database_bytes,
        "failed backup publication changed source database bytes"
    );
    assert!(
        fs::read(&wal).unwrap() == wal_bytes,
        "failed backup publication changed source WAL bytes"
    );
    assert_eq!(fs::read(&marker).unwrap(), pointer);
    assert_eq!(latest_directory(&paths), complete);

    let source = read_database(&database);
    assert_eq!(
        source
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
            .unwrap(),
        anima_store::SCHEMA_VERSION - 1
    );
    assert_eq!(
        source
            .query_row(
                "SELECT payload FROM recovery_probe WHERE id='wal-only'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "recover this committed row"
    );
    drop(source);
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();

    let retry = Runtime::open(paths.clone()).unwrap();
    assert_ne!(latest_directory(&paths), complete);
    assert!(complete.join("complete.json").is_file());
    let reopened = read_database(&database);
    assert_eq!(
        reopened
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
            .unwrap(),
        anima_store::SCHEMA_VERSION
    );
    assert_eq!(
        reopened
            .query_row(
                "SELECT payload FROM recovery_probe WHERE id='wal-only'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "recover this committed row"
    );
    drop(reopened);
    retry.shutdown().await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_backup_publication_preserves_last_complete_image_and_unmigrated_wal_rows() {
    use std::os::unix::fs::PermissionsExt;

    let (_directory, paths) = fixture();
    create_database(&paths);
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let complete = latest_directory(&paths);
    let marker = paths.data.join("rollback/latest.json");
    let pointer = fs::read(&marker).unwrap();
    let writer = wal_writer(&paths);
    writer
        .pragma_update(None, "user_version", anima_store::SCHEMA_VERSION - 1)
        .unwrap();
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o400)).unwrap();
    assert_open_error(paths.clone(), OpenError::Backup);
    assert_eq!(fs::read(&marker).unwrap(), pointer);
    assert_eq!(latest_directory(&paths), complete);
    assert_eq!(
        writer
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i32>(0))
            .unwrap(),
        anima_store::SCHEMA_VERSION - 1
    );
    assert_eq!(
        writer
            .query_row(
                "SELECT payload FROM recovery_probe WHERE id='wal-only'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "recover this committed row"
    );
    let previous = read_database(&complete.join("airi.sqlite"));
    assert_eq!(
        previous
            .query_row("SELECT count(*) FROM recovery_probe", [], |row| row
                .get::<_, u64>(0))
            .unwrap(),
        0
    );
    drop(previous);
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
    let retry = Runtime::open(paths.clone()).unwrap();
    assert_ne!(latest_directory(&paths), complete);
    assert!(complete.join("complete.json").is_file());
    drop(retry);
    drop(writer);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn symlinked_database_sidecars_and_support_files_never_modify_their_targets() {
    use std::os::unix::fs::symlink;

    for relative in [
        "airi.sqlite",
        "airi.sqlite-wal",
        "airi.sqlite-shm",
        "acp.json",
        "anima.lock",
    ] {
        let (_directory, paths) = fixture();
        fs::create_dir_all(&paths.data).unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        fs::write(outside.path(), b"outside profile").unwrap();
        symlink(outside.path(), paths.data.join(relative)).unwrap();
        assert_open_error(paths, OpenError::InvalidPath);
        assert_eq!(fs::read(outside.path()).unwrap(), b"outside profile");
    }
    for relative in ["composer_drafts.json", "scenes.json"] {
        let (_directory, paths) = fixture();
        fs::create_dir_all(&paths.support).unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        fs::write(outside.path(), b"outside support").unwrap();
        symlink(outside.path(), paths.support.join(relative)).unwrap();
        assert_open_error(paths, OpenError::InvalidPath);
        assert_eq!(fs::read(outside.path()).unwrap(), b"outside support");
    }
    let (_directory, paths) = fixture();
    fs::create_dir_all(&paths.support).unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("sentinel"), b"outside directory").unwrap();
    symlink(outside.path(), paths.support.join("builtins")).unwrap();
    assert_open_error(paths, OpenError::InvalidPath);
    assert_eq!(
        fs::read(outside.path().join("sentinel")).unwrap(),
        b"outside directory"
    );
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn read_only_database_is_not_chmodded_or_reseeded_and_created_secrets_are_private() {
    use std::os::unix::fs::PermissionsExt;

    let (_directory, paths) = fixture();
    create_database(&paths);
    let original = fs::read(paths.data.join("airi.sqlite")).unwrap();
    fs::set_permissions(
        paths.data.join("airi.sqlite"),
        fs::Permissions::from_mode(0o400),
    )
    .unwrap();
    assert_open_error(paths.clone(), OpenError::Storage);
    assert_eq!(fs::read(paths.data.join("airi.sqlite")).unwrap(), original);
    assert_eq!(
        fs::metadata(paths.data.join("airi.sqlite"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o400
    );
    fs::set_permissions(
        paths.data.join("airi.sqlite"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let snapshot = latest_directory(&paths);
    for path in [
        &paths.data,
        &paths.support,
        &paths.cache,
        &paths.data.join("rollback"),
        &snapshot,
    ] {
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    for path in [
        paths.data.join("airi.sqlite"),
        paths.data.join("anima.lock"),
        paths.data.join("rollback/latest.json"),
        snapshot.join("airi.sqlite"),
        snapshot.join("complete.json"),
    ] {
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    drop(runtime);
}
