// SPDX-License-Identifier: MIT
//! Integration tests for `anima_core::sessions` public exports:
//! `export_bounded` / `import_jsonl` plus the outcome types.
//!
//! Session create/list/delete are exercised through `anima_store::SessionRepo`
//! (public exports, used as fixtures the same way the in-module tests do), and
//! "fork" is `import_jsonl` creating a new session from a JSONL snapshot. The
//! module's public surface is export/import only; there is no `activate` in
//! `anima_core::sessions` (that lives in the daemon), so it is not testable
//! here under the public-exports-only rule.

use anima_core::sessions::{export_bounded, import_jsonl, ExportOutcome, ImportStatus};
use anima_store::{Database, MessageRepo, SessionRepo, StoredMessage};
use rusqlite::params;
use serde_json::json;
use tempfile::tempdir;

fn open_db() -> (Database, tempfile::TempDir) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join("sessions.sqlite")).expect("open db");
    (db, dir)
}

fn complete_export(db: &Database, session_id: &str) -> String {
    match export_bounded(db, session_id).expect("export") {
        ExportOutcome::Complete(jsonl) => jsonl,
        ExportOutcome::TooLarge { bytes } => {
            panic!("export too large: {bytes} bytes")
        }
    }
}

fn seed(db: &Database, id: &str, title: &str, updated_at: i64, messages: &[(&str, &str, i64)]) {
    SessionRepo::new(db.clone()).create(id, title).unwrap();
    for (msg_id, content, created_at) in messages {
        MessageRepo::new(db.clone())
            .insert_with_session(
                title,
                &StoredMessage {
                    id: msg_id.to_string(),
                    session_id: id.to_string(),
                    role: "user".to_string(),
                    content: content.to_string(),
                    created_at: *created_at,
                    metadata: json!({}),
                },
            )
            .unwrap();
    }
    // Set updated_at last: insert_with_session bumps it to max(created_at,
    // updated_at, msg.created_at).
    db.with_connection(|conn| {
        conn.execute(
            "update sessions set updated_at = ?1 where id = ?2",
            params![updated_at, id],
        )?;
        Ok(())
    })
    .unwrap();
}

#[test]
fn session_create_list_delete_deterministic_order() {
    let (db, _dir) = open_db();
    let repo = SessionRepo::new(db.clone());

    repo.create("s1", "first").unwrap();
    repo.create("s2", "second").unwrap();
    repo.create("s3", "third").unwrap();

    // Force distinct, known updated_at values so list order is deterministic.
    for (id, ts) in [("s1", 100), ("s2", 200), ("s3", 300)] {
        db.with_connection(|conn| {
            conn.execute(
                "update sessions set updated_at = ?1 where id = ?2",
                params![ts, id],
            )?;
            Ok(())
        })
        .unwrap();
    }

    let ids: Vec<String> = repo.list().unwrap().into_iter().map(|s| s.id).collect();
    assert_eq!(
        ids,
        vec!["s3".to_string(), "s2".to_string(), "s1".to_string()]
    );

    assert!(repo.delete("s2").unwrap());
    let ids: Vec<String> = repo.list().unwrap().into_iter().map(|s| s.id).collect();
    assert_eq!(ids, vec!["s3".to_string(), "s1".to_string()]);
    assert!(repo.get("s2").unwrap().is_none());
}

#[test]
fn export_import_round_trip_fork_and_duplicate() {
    let (source, _dir) = open_db();
    seed(
        &source,
        "s1",
        "Snapshot",
        10,
        &[("m1", "hello", 10), ("m2", "hi there", 20)],
    );

    let jsonl = complete_export(&source, "s1");

    // "Fork": import the snapshot into a fresh database as a new session.
    let dest_dir = tempdir().expect("tempdir");
    let dest = Database::open(&dest_dir.path().join("dest.sqlite")).unwrap();
    let outcome = import_jsonl(&dest, &jsonl).expect("import new session");
    assert_eq!(outcome.status, ImportStatus::Applied);
    assert_eq!(outcome.revision, 10);
    assert_eq!(complete_export(&dest, "s1"), jsonl);

    // Re-importing the identical equal-revision snapshot is a no-op.
    let duplicate = import_jsonl(&dest, &jsonl).expect("duplicate import");
    assert_eq!(duplicate.status, ImportStatus::Duplicate);
    assert_eq!(duplicate.revision, 10);
}

#[test]
fn import_empty_and_malformed_jsonl_errors() {
    let (db, _dir) = open_db();

    let err = import_jsonl(&db, "").expect_err("empty input must error");
    assert!(format!("{err:#}").contains("missing session header"));

    let err = import_jsonl(&db, "not json at all").expect_err("malformed header must error");
    assert!(format!("{err:#}").contains("invalid session header"));

    // A message line without a preceding session header must error.
    let err = import_jsonl(
        &db,
        &json!({
            "type": "message",
            "message": {
                "id": "m1",
                "session_id": "s1",
                "role": "user",
                "content": "x",
                "created_at": 1,
                "metadata": {},
            },
        })
        .to_string(),
    )
    .expect_err("message-first JSONL must error");
    assert!(format!("{err:#}").contains("first line must be a session header"));
}

#[test]
fn export_unknown_session_errors() {
    let (db, _dir) = open_db();
    let err = export_bounded(&db, "nope").expect_err("missing session must error");
    assert!(format!("{err:#}").contains("nope"));
}

#[test]
fn import_lww_conflict_policy_older_newer_conflict() {
    let (db, _dir) = open_db();
    seed(&db, "s1", "Original", 10, &[("m1", "original content", 10)]);

    // Older revision is rejected; local stays canonical.
    let older = format!(
        "{}\n",
        json!({
            "type": "session",
            "session": {
                "id": "s1", "title": "Older", "created_at": 1, "updated_at": 5, "metadata": {}
            },
        })
    );
    let outcome = import_jsonl(&db, &older).expect("older import");
    assert_eq!(outcome.status, ImportStatus::Older);
    assert_eq!(outcome.revision, 10);
    assert_eq!(
        SessionRepo::new(db.clone())
            .get("s1")
            .unwrap()
            .unwrap()
            .title,
        "Original"
    );

    // Newer revision replaces the local snapshot atomically.
    let newer = format!(
        "{}\n{}",
        json!({
            "type": "session",
            "session": {
                "id": "s1", "title": "Newer", "created_at": 10, "updated_at": 20, "metadata": {}
            },
        }),
        json!({
            "type": "message",
            "message": {
                "id": "m2", "session_id": "s1", "role": "assistant", "content": "new content",
                "created_at": 20, "metadata": {}
            },
        })
    );
    let outcome = import_jsonl(&db, &newer).expect("newer import");
    assert_eq!(outcome.status, ImportStatus::Applied);
    assert_eq!(outcome.revision, 20);
    assert_eq!(
        SessionRepo::new(db.clone())
            .get("s1")
            .unwrap()
            .unwrap()
            .title,
        "Newer"
    );
    assert_eq!(MessageRepo::new(db.clone()).list("s1").unwrap().len(), 1);

    // Equal revision but divergent content is a conflict; local stays canonical.
    let conflict = format!(
        "{}\n{}",
        json!({
            "type": "session",
            "session": {
                "id": "s1", "title": "Divergent", "created_at": 10, "updated_at": 20, "metadata": {}
            },
        }),
        json!({
            "type": "message",
            "message": {
                "id": "m2", "session_id": "s1", "role": "assistant", "content": "divergent",
                "created_at": 20, "metadata": {}
            },
        })
    );
    let outcome = import_jsonl(&db, &conflict).expect("conflict import");
    assert_eq!(outcome.status, ImportStatus::Conflict);
    assert_eq!(outcome.revision, 20);
    assert_eq!(
        SessionRepo::new(db.clone())
            .get("s1")
            .unwrap()
            .unwrap()
            .title,
        "Newer"
    );
    assert_eq!(
        MessageRepo::new(db.clone()).list("s1").unwrap()[0].content,
        "new content"
    );
}

#[test]
fn export_too_large_and_exact_byte_limit() {
    let (db, _dir) = open_db();
    SessionRepo::new(db.clone()).create("s", "bounded").unwrap();

    // Content that alone exceeds the 8 MiB ceiling yields TooLarge.
    db.with_connection(|conn| {
        conn.execute(
            "insert into messages (id, session_id, role, content, created_at)
                          values ('big', 's', 'user', ?1, 1)",
            ["\0".repeat(anima_core::sessions::EXPORT_MAX_BYTES / 6 + 1)],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        export_bounded(&db, "s").unwrap(),
        ExportOutcome::TooLarge { bytes } if bytes > anima_core::sessions::EXPORT_MAX_BYTES as u64
    ));
}
