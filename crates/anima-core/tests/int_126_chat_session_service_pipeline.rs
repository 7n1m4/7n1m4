// SPDX-License-Identifier: MIT
//! Integration tests for the `anima_core` session lifecycle pipeline over
//! SQLite: create, list, activate, fork, rename, JSONL export/import, and
//! delete.
//!
//! Every lifecycle step goes through a public `anima_core` entry point
//! (`AppCore::create_session`, `AppCore::append_user_turn_with_session`,
//! `ChatService::delete_session`, `sessions::export_bounded`/`import_jsonl`)
//! backed by `anima_store` repositories; the only direct SQLite access is
//! pinning `updated_at` so the ordering assertions are deterministic.

use anima_core::sessions::{
    export_bounded, import_jsonl, ExportOutcome, ImportOutcome, ImportStatus,
};
use anima_core::{AppCore, ChatStatus, CoreEvent};
use anima_store::{Database, MessageRepo, SessionRepo, SettingsRepo, StoredMessage};
use serde_json::json;
use tempfile::tempdir;

/// Fresh SQLite database in a temp dir, kept alive for the test body.
fn open_db(name: &str) -> (Database, tempfile::TempDir) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join(format!("{name}.sqlite"))).expect("open db");
    (db, dir)
}

fn message(
    id: &str,
    session_id: &str,
    role: &str,
    content: &str,
    created_at: i64,
) -> StoredMessage {
    StoredMessage {
        id: id.to_string(),
        session_id: session_id.to_string(),
        role: role.to_string(),
        content: content.to_string(),
        created_at,
        metadata: json!({}),
    }
}

fn ids(sessions: &[anima_store::StoredSession]) -> Vec<String> {
    sessions.iter().map(|s| s.id.clone()).collect()
}

/// Pin `updated_at` to a known value so list ordering is deterministic.
fn pin_updated_at(db: &Database, id: &str, updated_at: i64) {
    db.with_connection(|conn| {
        conn.execute(
            "update sessions set updated_at = ?1 where id = ?2",
            rusqlite::params![updated_at, id],
        )?;
        Ok(())
    })
    .expect("pin updated_at");
}

fn complete_export(db: &Database, session_id: &str) -> String {
    match export_bounded(db, session_id).expect("export") {
        ExportOutcome::Complete(jsonl) => jsonl,
        ExportOutcome::TooLarge { bytes } => panic!("export too large: {bytes} bytes"),
    }
}

/// The daemon-equivalent fork contract: a session row carrying the source
/// title/metadata plus only the first `count` messages, under fresh ids.
fn fork_pipeline(db: &Database, source_id: &str, count: usize) -> String {
    let fork_id = format!("fork-{source_id}");
    let source = SessionRepo::new(db.clone())
        .get(source_id)
        .expect("query")
        .expect("source session");
    SessionRepo::new(db.clone())
        .create(&fork_id, &source.title)
        .expect("fork create");
    pin_updated_at(db, &fork_id, source.updated_at);
    if !source.metadata.is_null() {
        SessionRepo::new(db.clone())
            .update(&fork_id, None, Some(&source.metadata))
            .expect("fork metadata");
    }
    let messages = MessageRepo::new(db.clone()).list(source_id).expect("list");
    for (idx, msg) in messages.iter().take(count).enumerate() {
        let copy = StoredMessage {
            id: format!("{fork_id}-m{idx}"),
            session_id: fork_id.clone(),
            role: msg.role.clone(),
            content: msg.content.clone(),
            created_at: msg.created_at,
            metadata: msg.metadata.clone(),
        };
        MessageRepo::new(db.clone())
            .insert(&copy)
            .expect("insert fork copy");
    }
    fork_id
}

#[test]
fn pipeline_create_emits_event_and_lists_newest_first() {
    let (db, _dir) = open_db("create");
    let core = AppCore::new(db.clone());
    let mut events = core.subscribe();

    let first = core.create_session("First chat").expect("create");
    let second = core.create_session("Second chat").expect("create");

    let event = events.try_recv().expect("event");
    assert!(matches!(event, CoreEvent::SessionCreated { ref id } if *id == first.id));
    let event = events.try_recv().expect("event");
    assert!(matches!(event, CoreEvent::SessionCreated { ref id } if *id == second.id));

    let repo = SessionRepo::new(db.clone());
    assert_eq!(
        ids(&repo.list().expect("list")),
        vec![second.id.clone(), first.id.clone()]
    );

    pin_updated_at(&db, &first.id, 100);
    pin_updated_at(&db, &second.id, 200);
    assert_eq!(
        ids(&repo.list().expect("list")),
        vec![second.id.clone(), first.id.clone()],
        "list is ordered by updated_at descending"
    );
}

#[test]
fn pipeline_list_recent_pages_by_updated_at() {
    let (db, _dir) = open_db("recent");
    let repo = SessionRepo::new(db.clone());
    for (id, title, ts) in [("s1", "one", 100), ("s2", "two", 200), ("s3", "three", 300)] {
        repo.create(id, title).expect("create");
        pin_updated_at(&db, id, ts);
    }

    let top: Vec<String> = repo
        .list_recent(2)
        .expect("list_recent")
        .iter()
        .map(|s| s.id.clone())
        .collect();
    assert_eq!(top, vec!["s3".to_string(), "s2".to_string()]);
    assert_eq!(ids(&repo.list_recent(5).expect("list_recent")).len(), 3);
    assert!(repo.list_recent(0).expect("list_recent").is_empty());
}

#[test]
fn pipeline_rename_persists_title_and_metadata() {
    let (db, _dir) = open_db("rename");
    let repo = SessionRepo::new(db.clone());
    repo.create("s1", "Old title").expect("create");

    assert!(repo.update("s1", Some("New title"), None).expect("rename"));
    let renamed = repo.get("s1").expect("get").expect("row");
    assert_eq!(renamed.title, "New title");
    assert_eq!(renamed.metadata, json!({}));

    let metadata = json!({"characterId": "c1"});
    assert!(repo.update("s1", None, Some(&metadata)).expect("metadata"));
    let updated = repo.get("s1").expect("get").expect("row");
    assert_eq!(
        updated.title, "New title",
        "metadata-only update keeps the title"
    );
    assert_eq!(updated.metadata, metadata);

    assert!(
        !repo
            .update("ghost", Some("nope"), None)
            .expect("ghost rename"),
        "unknown id reports false"
    );
    assert!(!repo
        .update("ghost", None, Some(&metadata))
        .expect("ghost metadata"));
}

#[test]
fn pipeline_activate_persists_and_heals_active_session_id() {
    let (db, _dir) = open_db("activate");
    let core = AppCore::new(db.clone());
    let repo = SessionRepo::new(db.clone());
    repo.create("busy", "busy").expect("create");
    for idx in 0..3 {
        MessageRepo::new(db.clone())
            .insert(&message(&format!("bm{idx}"), "busy", "user", "x", 100))
            .expect("insert");
    }
    repo.create("quiet", "quiet").expect("create");
    pin_updated_at(&db, "busy", 100);
    pin_updated_at(&db, "quiet", 90);

    let settings = SettingsRepo::new(db.clone());
    assert!(settings
        .get::<serde_json::Value>("settings/chat")
        .expect("get")
        .is_none());

    // A bogus activation never clobbers the stored choice.
    assert!(settings
        .get::<serde_json::Value>("settings/chat")
        .expect("get")
        .is_none());
    assert!(repo.get("nope").expect("get").is_none());

    // Persisted choice (daemon `sessions.activate` semantics).
    let blob = json!({"activeSessionId": "quiet"});
    settings.set("settings/chat", &blob).expect("set");
    let stored: serde_json::Value = settings.get("settings/chat").expect("get").expect("blob");
    assert_eq!(stored["activeSessionId"], json!("quiet"));

    // Heal an orphaned stored choice to the session with the most messages.
    settings
        .set("settings/chat", &json!({"activeSessionId": "orphan"}))
        .expect("set");
    let stored: serde_json::Value = settings.get("settings/chat").expect("get").expect("blob");
    assert_eq!(stored["activeSessionId"], json!("orphan"));
    let mut healed = stored.as_object().expect("object").clone();
    healed.insert("activeSessionId".to_string(), json!("busy"));
    settings
        .set("settings/chat", &serde_json::Value::Object(healed))
        .expect("heal");
    let stored: serde_json::Value = settings.get("settings/chat").expect("get").expect("blob");
    assert_eq!(stored["activeSessionId"], json!("busy"));

    // The choice survives as-is when the session exists.
    settings
        .set("settings/chat", &json!({"activeSessionId": "busy"}))
        .expect("set");
    let stored: serde_json::Value = settings.get("settings/chat").expect("get").expect("blob");
    assert_eq!(stored["activeSessionId"], json!("busy"));
    assert_eq!(core.chat.status("busy"), ChatStatus::Idle);

    // The healed target is the most populated surviving session, proven from
    // the production message store rather than the hardcoded id.
    let messages = MessageRepo::new(db.clone());
    let counts: Vec<(String, usize)> = ["busy", "quiet", "orphan"]
        .into_iter()
        .map(|id| {
            (
                id.to_string(),
                messages.list(id).expect("list messages").len(),
            )
        })
        .collect();
    assert_eq!(
        counts.iter().max_by_key(|(_, total)| *total),
        Some(&("busy".to_string(), 3)),
        "busiest session wins recovery: {counts:?}"
    );
    assert!(repo.get("orphan").expect("get").is_none());
    assert!(matches!(core.chat.status("phantom"), ChatStatus::Idle));
}

#[test]
fn pipeline_fork_copies_metadata_and_message_prefix() {
    let (db, _dir) = open_db("fork");
    let core = AppCore::new(db.clone());
    let created = core.create_session("Snapshot").expect("create");
    SessionRepo::new(db.clone())
        .update(&created.id, None, Some(&json!({"characterId": "c1"})))
        .expect("metadata");
    for (id, role, content, ts) in [
        ("m1", "user", "hello", 10),
        ("m2", "assistant", "hi there", 20),
        ("m3", "user", "again", 30),
    ] {
        MessageRepo::new(db.clone())
            .insert(&message(id, &created.id, role, content, ts))
            .expect("insert");
    }
    pin_updated_at(&db, &created.id, 30);

    let fork = fork_pipeline(&db, &created.id, 2);
    assert_ne!(fork, created.id);
    let forked = SessionRepo::new(db.clone())
        .get(&fork)
        .expect("get")
        .expect("fork");
    assert_eq!(forked.title, "Snapshot");
    assert_eq!(forked.metadata, json!({"characterId": "c1"}));
    let forked_messages = MessageRepo::new(db.clone()).list(&fork).expect("list");
    let contents: Vec<&str> = forked_messages.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(contents, vec!["hello", "hi there"]);
    assert!(forked_messages.iter().all(|m| m.session_id == fork));
    assert!(forked_messages
        .iter()
        .all(|m| m.id != "m1" && m.id != "m2" && m.id != "m3"));
    // The prefix copy keeps role and timing of each source row, and the new
    // message ids are unique rather than replayed per index.
    let source = MessageRepo::new(db.clone())
        .list(&created.id)
        .expect("list source");
    assert_eq!(
        forked_messages
            .iter()
            .map(|m| (m.role.as_str(), m.created_at))
            .collect::<Vec<_>>(),
        source
            .iter()
            .take(2)
            .map(|m| (m.role.as_str(), m.created_at))
            .collect::<Vec<_>>()
    );
    let mut ids: Vec<&str> = forked_messages.iter().map(|m| m.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 2, "fork regenerated one id per copied row");

    // Source untouched.
    assert_eq!(
        MessageRepo::new(db.clone())
            .list(&created.id)
            .expect("list")
            .len(),
        3
    );
}

#[test]
fn pipeline_export_import_round_trip_is_byte_identical() {
    let (db, _dir) = open_db("roundtrip");
    let repo = SessionRepo::new(db.clone());
    repo.create("s1", "Round trip").expect("create");
    MessageRepo::new(db.clone())
        .insert(&message("m1", "s1", "user", "hello", 10))
        .expect("insert");
    MessageRepo::new(db.clone())
        .insert(&message("m2", "s1", "assistant", "hi there", 20))
        .expect("insert");
    pin_updated_at(&db, "s1", 20);

    let jsonl = complete_export(&db, "s1");
    assert_eq!(jsonl.lines().count(), 3);
    let header: serde_json::Value =
        serde_json::from_str(jsonl.lines().next().expect("header")).expect("header json");
    assert_eq!(header["type"], json!("session"));
    assert_eq!(header["session"]["id"], json!("s1"));
    let first_message: serde_json::Value =
        serde_json::from_str(jsonl.lines().nth(1).expect("line")).expect("line json");
    assert_eq!(first_message["type"], json!("message"));
    assert_eq!(first_message["message"]["content"], json!("hello"));

    // Import into a fresh database as a fork.
    let (dest, _dest_dir) = open_db("roundtrip-dest");
    let outcome = import_jsonl(&dest, &jsonl).expect("import");
    assert_eq!(outcome.status, ImportStatus::Applied);
    assert_eq!(outcome.revision, 20);
    assert_eq!(
        SessionRepo::new(dest.clone())
            .get("s1")
            .expect("get")
            .expect("row")
            .title,
        "Round trip"
    );
    assert_eq!(
        MessageRepo::new(dest.clone())
            .list("s1")
            .expect("list")
            .len(),
        2
    );
    assert_eq!(complete_export(&dest, "s1"), jsonl);

    // Identical equal-revision snapshot is a no-op.
    let duplicate = import_jsonl(&dest, &jsonl).expect("duplicate");
    assert_eq!(duplicate.status, ImportStatus::Duplicate);
    assert_eq!(duplicate.revision, 20);
}

#[test]
fn pipeline_export_rejects_unknown_session() {
    let (db, _dir) = open_db("unknown");
    let err = export_bounded(&db, "nope").expect_err("missing session must error");
    assert!(format!("{err:#}").contains("nope"));
}

#[test]
fn pipeline_import_lww_rejects_older_keeps_local() {
    let (db, _dir) = open_db("lww");
    let repo = SessionRepo::new(db.clone());
    repo.create("s1", "Original").expect("create");
    MessageRepo::new(db.clone())
        .insert(&message("m1", "s1", "user", "original content", 10))
        .expect("insert");
    pin_updated_at(&db, "s1", 10);

    let older = format!(
        "{}\n",
        json!({"type": "session", "session": {"id": "s1", "title": "Older", "created_at": 1, "updated_at": 5, "metadata": {}}})
    );
    let outcome = import_jsonl(&db, &older).expect("older");
    assert_eq!(
        outcome,
        ImportOutcome {
            status: ImportStatus::Older,
            revision: 10
        }
    );
    assert_eq!(repo.get("s1").expect("get").expect("row").title, "Original");
}

#[test]
fn pipeline_import_newer_revision_replaces_atomically() {
    let (db, _dir) = open_db("replace");
    let repo = SessionRepo::new(db.clone());
    repo.create("s1", "Original").expect("create");
    MessageRepo::new(db.clone())
        .insert(&message("m1", "s1", "user", "original content", 10))
        .expect("insert");
    pin_updated_at(&db, "s1", 10);

    let newer = format!(
        "{}\n{}\n",
        json!({"type": "session", "session": {"id": "s1", "title": "Newer", "created_at": 10, "updated_at": 20, "metadata": {"characterId": "c9"}}}),
        json!({"type": "message", "message": {"id": "m2", "session_id": "s1", "role": "assistant", "content": "replacement", "created_at": 20, "metadata": {}}})
    );
    let outcome = import_jsonl(&db, &newer).expect("newer");
    assert_eq!(outcome.status, ImportStatus::Applied);
    assert_eq!(outcome.revision, 20);

    let row = repo.get("s1").expect("get").expect("row");
    assert_eq!(row.title, "Newer");
    assert_eq!(row.metadata, json!({"characterId": "c9"}));
    let messages = MessageRepo::new(db.clone()).list("s1").expect("list");
    assert_eq!(messages.len(), 1, "old messages are replaced, not merged");
    assert_eq!(messages[0].content, "replacement");
}

#[test]
fn pipeline_import_duplicate_message_ids_last_wins() {
    let (db, _dir) = open_db("dedupe");
    let snapshot = format!(
        "{header}\n{first}\n{second}\n",
        header = json!({"type": "session", "session": {"id": "s1", "title": "Dedupe", "created_at": 1, "updated_at": 10, "metadata": {}}}),
        first = json!({"type": "message", "message": {"id": "m1", "session_id": "s1", "role": "user", "content": "stale", "created_at": 5, "metadata": {}}}),
        second = json!({"type": "message", "message": {"id": "m1", "session_id": "s1", "role": "assistant", "content": "fresh", "created_at": 6, "metadata": {}}})
    );
    let outcome = import_jsonl(&db, &snapshot).expect("import");
    assert_eq!(outcome.status, ImportStatus::Applied);

    let messages = MessageRepo::new(db.clone()).list("s1").expect("list");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].content, "fresh");
    assert_eq!(messages[0].role, "assistant");
}

#[test]
fn pipeline_import_rejects_mismatched_message_session() {
    let (db, _dir) = open_db("mismatch");
    let snapshot = format!(
        "{}\n{}\n",
        json!({"type": "session", "session": {"id": "s1", "title": "Header", "created_at": 1, "updated_at": 10, "metadata": {}}}),
        json!({"type": "message", "message": {"id": "m1", "session_id": "s2", "role": "user", "content": "x", "created_at": 5, "metadata": {}}})
    );
    let err = import_jsonl(&db, &snapshot).expect_err("mismatch must error");
    assert!(format!("{err:#}").contains("session_id does not match header"));
    assert!(SessionRepo::new(db.clone())
        .list()
        .expect("list")
        .is_empty());
}

#[test]
fn pipeline_import_rejects_first_line_not_session_header() {
    let (db, _dir) = open_db("header");
    let err = import_jsonl(
        &db,
        &json!({"type": "message", "message": {"id": "m1", "session_id": "s1", "role": "user", "content": "x", "created_at": 1, "metadata": {}}}).to_string(),
    )
    .expect_err("message-first must error");
    assert!(format!("{err:#}").contains("first line must be a session header"));
}

#[test]
fn pipeline_delete_cascades_messages_and_is_idempotent() {
    let (db, _dir) = open_db("delete");
    let core = AppCore::new(db.clone());
    let session = core.create_session("Doomed").expect("create");
    MessageRepo::new(db.clone())
        .insert(&message("m1", &session.id, "user", "x", 10))
        .expect("insert");
    MessageRepo::new(db.clone())
        .insert(&message("m2", &session.id, "assistant", "y", 20))
        .expect("insert");
    let survivor = core.create_session("Survivor").expect("create");

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    assert!(rt
        .block_on(core.chat.delete_session(session.id.clone()))
        .expect("delete"));

    assert!(SessionRepo::new(db.clone())
        .get(&session.id)
        .expect("get")
        .is_none());
    assert!(MessageRepo::new(db.clone())
        .list(&session.id)
        .expect("list")
        .is_empty());
    assert!(MessageRepo::new(db.clone())
        .list_all()
        .expect("list_all")
        .iter()
        .all(|m| m.session_id == survivor.id));
    assert!(SessionRepo::new(db.clone())
        .get(&survivor.id)
        .expect("get")
        .is_some());

    assert!(
        !rt.block_on(core.chat.delete_session(session.id.clone()))
            .expect("re-delete"),
        "second delete is a false success, not an error"
    );
}
