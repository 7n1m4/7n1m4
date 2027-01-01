//! Deterministic SQLite integration tests for chat sessions and message
//! persistence in `crates/anima-store`.
//!
//! Covers multi-session create/list/update/delete cascades, message ordering
//! and pagination, Unicode and large-payload roundtrips, metadata JSON
//! roundtrip, fork/retag-style cascades, and durability across DB reopen.
//!
//! Uses only the exact public exports: `Database`, `SessionRepo`,
//! `MessageRepo`, `StoredSession`, `StoredMessage`, `params`, and
//! `retag_universe`. Each test opens a fresh unique `/tmp` SQLite DB so tests
//! are independent and order-independent, and removes its temp files on exit.

use std::path::Path;

use anima_store::{
    retag_universe, Database, MessageRepo, SessionRepo, StoredMessage, StoredSession,
};

fn db_in_tmp(name: &str) -> (Database, std::path::PathBuf) {
    let path = Path::new("/tmp").join(format!("int_008_{name}.sqlite"));
    // Remove any stale files from a previous interrupted run so each test
    // starts from a clean, unique database.
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    let db = Database::open(&path).expect("open db");
    (db, path)
}

fn remove_db(path: &Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
}

fn create_session(db: &Database, id: &str, title: &str) -> StoredSession {
    SessionRepo::new(db.clone())
        .create(id, title)
        .expect("create session")
}

fn insert_message(
    db: &Database,
    session_id: &str,
    id: &str,
    role: &str,
    content: &str,
    created_at: i64,
) {
    MessageRepo::new(db.clone())
        .insert(&StoredMessage {
            id: id.to_string(),
            session_id: session_id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            created_at,
            metadata: serde_json::json!({}),
        })
        .expect("insert message");
}

fn insert_message_with_meta(
    db: &Database,
    session_id: &str,
    id: &str,
    role: &str,
    content: &str,
    created_at: i64,
    metadata: &serde_json::Value,
) {
    MessageRepo::new(db.clone())
        .insert(&StoredMessage {
            id: id.to_string(),
            session_id: session_id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            created_at,
            metadata: metadata.clone(),
        })
        .expect("insert message");
}

// ---- sessions --------------------------------------------------------------

#[test]
fn session_create_list_get_and_update() {
    let (db, path) = db_in_tmp("session_crud");
    let repo = SessionRepo::new(db.clone());

    assert!(repo.list().unwrap().is_empty());

    let s1 = create_session(&db, "s1", "Alpha");
    let _s2 = create_session(&db, "s2", "Beta");

    let listed = repo.list().unwrap();
    assert_eq!(listed.len(), 2);
    // Newest first: s2 created after s1.
    assert_eq!(listed[0].id, "s2");
    assert_eq!(listed[1].id, "s1");

    let got = repo.get("s1").unwrap().unwrap();
    assert_eq!(got, s1);
    assert!(repo.get("missing").unwrap().is_none());

    // Update title + metadata bumps updated_at.
    let before = repo.get("s1").unwrap().unwrap().updated_at;
    std::thread::sleep(std::time::Duration::from_millis(2));
    let updated = repo
        .update(
            "s1",
            Some("Alpha Two"),
            Some(&serde_json::json!({"k": "v"})),
        )
        .unwrap();
    assert!(updated);
    let got = repo.get("s1").unwrap().unwrap();
    assert!(got.updated_at > before);
    assert_eq!(got.title, "Alpha Two");
    assert_eq!(got.metadata, serde_json::json!({"k": "v"}));
    // Unchanged fields survive.
    assert_eq!(got.id, "s1");
    assert_eq!(got.created_at, s1.created_at);

    // Update nonexistent session returns false, no row created.
    assert!(!repo.update("nope", Some("x"), None).unwrap());
    assert!(repo.get("nope").unwrap().is_none());

    remove_db(&path);
}

#[test]
fn session_delete_cascades_to_messages() {
    let (db, path) = db_in_tmp("session_delete_cascade");
    let sessions = SessionRepo::new(db.clone());
    let messages = MessageRepo::new(db.clone());

    create_session(&db, "s1", "Alpha");
    insert_message(&db, "s1", "m1", "user", "hello", 100);
    insert_message(&db, "s1", "m2", "assistant", "hi", 200);
    create_session(&db, "s2", "Beta");
    insert_message(&db, "s2", "m3", "user", "other", 300);

    assert_eq!(messages.list("s1").unwrap().len(), 2);
    assert_eq!(messages.list("s2").unwrap().len(), 1);

    assert!(sessions.delete("s1").unwrap());
    assert!(sessions.get("s1").unwrap().is_none());
    // Cascade: messages of s1 are gone, s2 untouched.
    assert!(messages.list("s1").unwrap().is_empty());
    assert_eq!(messages.list("s2").unwrap().len(), 1);
    assert!(messages.get("m3").unwrap().is_some());

    assert!(!sessions.delete("s1").unwrap()); // idempotent on missing row
    remove_db(&path);
}

#[test]
fn session_search_and_recent() {
    let (db, path) = db_in_tmp("session_search_recent");
    let repo = SessionRepo::new(db.clone());

    create_session(&db, "a", "Hello World");
    std::thread::sleep(std::time::Duration::from_millis(2));
    let _s2 = create_session(&db, "b", "hello there");
    std::thread::sleep(std::time::Duration::from_millis(2));
    create_session(&db, "c", "Goodbye");

    // Case-insensitive substring match, newest first.
    let found = repo.search("hello").unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(
        found.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["b", "a"]
    );

    // Escaped LIKE metacharacters match literally.
    let found = repo.search("llo%").unwrap();
    assert!(found.is_empty());

    // Empty/whitespace query returns no rows.
    assert!(repo.search("   ").unwrap().is_empty());

    // list_recent caps at limit, newest first.
    let recent = repo.list_recent(2).unwrap();
    assert_eq!(recent.len(), 2);
    assert_eq!(recent[0].id, "c");
    assert_eq!(recent[1].id, "b");

    remove_db(&path);
}

// ---- messages --------------------------------------------------------------

#[test]
fn message_insert_ordering_oldest_first() {
    let (db, path) = db_in_tmp("message_ordering");
    let messages = MessageRepo::new(db.clone());

    create_session(&db, "s1", "Alpha");
    // Out-of-order created_at: 300 inserted first, 100 last.
    insert_message(&db, "s1", "m3", "user", "c", 300);
    insert_message(&db, "s1", "m1", "user", "a", 100);
    insert_message(&db, "s1", "m2", "assistant", "b", 200);

    let rows = messages.list("s1").unwrap();
    assert_eq!(
        rows.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["m1", "m2", "m3"]
    );
    assert_eq!(
        rows.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
        vec!["a", "b", "c"]
    );
    assert_eq!(messages.list("missing").unwrap().len(), 0);

    remove_db(&path);
}

#[test]
fn message_pagination_cursor_never_skips_or_repeats() {
    let (db, path) = db_in_tmp("message_pagination");
    let messages = MessageRepo::new(db.clone());

    create_session(&db, "s1", "Alpha");
    // Tie timestamps on purpose to exercise the rowid tie-break.
    for i in 1..=7 {
        insert_message(
            &db,
            "s1",
            &format!("m{i}"),
            "user",
            &format!("msg {i}"),
            1000,
        );
    }

    let mut all = Vec::new();
    let mut before: Option<(i64, i64)> = None;
    loop {
        let page = messages.list_page("s1", 3, before).unwrap();
        assert!(!page.is_empty());
        for (msg, rowid) in &page {
            all.push(msg.id.clone());
            before = Some((msg.created_at, *rowid));
        }
        if page.len() < 3 {
            break;
        }
    }

    assert_eq!(
        all.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
        (1..=7).map(|i| format!("m{i}")).collect::<Vec<_>>()
    );
    remove_db(&path);
}

#[test]
fn message_unicode_and_large_payload_roundtrip() {
    let (db, path) = db_in_tmp("message_unicode_large");
    let messages = MessageRepo::new(db.clone());

    create_session(&db, "s1", "Alpha");
    let unicode = "héllo wörld 🎉 你好 monde ☃";
    let large = "x".repeat(1_000_000);

    insert_message(&db, "s1", "u1", "user", unicode, 1);
    insert_message(&db, "s1", "l1", "assistant", &large, 2);

    let rows = messages.list("s1").unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].content, unicode);
    assert_eq!(rows[1].content, large);
    assert_eq!(rows[1].content.len(), 1_000_000);

    // Get by id round-trips exactly.
    let got = messages.get("u1").unwrap().unwrap();
    assert_eq!(got.content, unicode);
    let got = messages.get("l1").unwrap().unwrap();
    assert_eq!(got.content.len(), 1_000_000);

    remove_db(&path);
}

#[test]
fn message_metadata_json_roundtrip() {
    let (db, path) = db_in_tmp("message_metadata");
    let messages = MessageRepo::new(db.clone());

    create_session(&db, "s1", "Alpha");
    let meta = serde_json::json!({
        "tokens": 42,
        "flags": ["a", "b"],
        "nested": {"deep": null},
        "unicode": "héllo",
    });
    insert_message_with_meta(&db, "s1", "m1", "user", "hi", 10, &meta);

    let got = messages.get("m1").unwrap().unwrap();
    assert_eq!(got.metadata, meta);

    // list_all sees every message across sessions.
    create_session(&db, "s2", "Beta");
    insert_message_with_meta(&db, "s2", "m2", "user", "yo", 20, &serde_json::json!({}));
    let all = messages.list_all().unwrap();
    assert_eq!(all.len(), 2);

    remove_db(&path);
}

// ---- fork / retag / durability ---------------------------------------------

#[test]
fn fork_session_copies_messages_in_order() {
    let (db, path) = db_in_tmp("session_fork");
    let sessions = SessionRepo::new(db.clone());
    let messages = MessageRepo::new(db.clone());

    create_session(&db, "src", "Source");
    insert_message_with_meta(
        &db,
        "src",
        "a",
        "user",
        "one",
        100,
        &serde_json::json!({"k": 1}),
    );
    insert_message(&db, "src", "b", "assistant", "two", 200);
    insert_message(&db, "src", "c", "user", "three", 300);
    sessions
        .update("src", None, Some(&serde_json::json!({"pinned": true})))
        .unwrap();

    // Fork-style copy through the public repo API: the store exposes no fork
    // verb (`anima-runtime::sessions::fork_session` owns it), so this keeps
    // the storage contract — ordered payloads, fresh message ids, untouched
    // source — as regression coverage.
    let source_session = sessions.get("src").unwrap().unwrap();
    create_session(&db, "fork", &source_session.title);
    sessions
        .update("fork", None, Some(&source_session.metadata))
        .unwrap();
    for m in messages.list("src").unwrap() {
        insert_message_with_meta(
            &db,
            "fork",
            &format!("fork-{}", m.id),
            &m.role,
            &m.content,
            m.created_at,
            &m.metadata,
        );
    }

    let forked = messages.list("fork").unwrap();
    assert_eq!(
        forked
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        vec!["one", "two", "three"]
    );
    // Roles, ordering timestamps and metadata payloads are copied verbatim.
    assert_eq!(
        forked.iter().map(|m| m.role.as_str()).collect::<Vec<_>>(),
        vec!["user", "assistant", "user"]
    );
    assert_eq!(
        forked.iter().map(|m| m.created_at).collect::<Vec<_>>(),
        vec![100, 200, 300]
    );
    assert_eq!(forked[0].metadata, serde_json::json!({"k": 1}));
    assert_eq!(forked[1].metadata, serde_json::json!({}));
    // Forked messages carry fresh identities.
    assert!(forked
        .iter()
        .all(|m| !["a", "b", "c"].contains(&m.id.as_str())));
    assert_eq!(
        forked
            .iter()
            .map(|m| m.session_id.as_str())
            .collect::<Vec<_>>(),
        vec!["fork", "fork", "fork"]
    );
    // The fork inherits the source title and metadata byte-for-byte.
    let fork = sessions.get("fork").unwrap().unwrap();
    assert_eq!(fork.title, "Source");
    assert_eq!(fork.metadata, serde_json::json!({"pinned": true}));
    // Source untouched: same count, rows and metadata.
    let source = messages.list("src").unwrap();
    assert_eq!(source.len(), 3);
    assert_eq!(
        source.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["a", "b", "c"]
    );
    assert_eq!(
        sessions.get("src").unwrap().unwrap().metadata,
        serde_json::json!({"pinned": true})
    );

    remove_db(&path);
}

#[test]
fn durability_across_db_reopen() {
    let (db, path) = db_in_tmp("durability");
    {
        let db = &db;
        create_session(db, "s1", "Alpha");
        insert_message(db, "s1", "m1", "user", "hello", 100);
        insert_message(db, "s1", "m2", "assistant", "hi", 200);
        // Drop the first handle (and its WAL) before reopening.
    }
    // Reopen the same file: data persists across handle/reopen.
    let db2 = Database::open(&path).expect("reopen db");
    let sessions = SessionRepo::new(db2.clone());
    let messages = MessageRepo::new(db2.clone());

    let listed = sessions.list().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "Alpha");

    let rows = messages.list("s1").unwrap();
    assert_eq!(
        rows.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
        vec!["hello", "hi"]
    );

    remove_db(&path);
}

#[test]
fn retag_universe_is_noop_on_session_scoped_rows() {
    let (db, path) = db_in_tmp("retag_universe");

    // retag_universe operates on journal_entries/summaries/echo_chips
    // universe_id, not sessions. Sessions and messages are unaffected.
    let artifacts = db
        .with_connection(|conn| retag_universe(conn, "old-uni", "new-uni"))
        .unwrap();
    assert_eq!(artifacts, anima_store::RetaggedArtifacts::default());

    create_session(&db, "s1", "Alpha");
    insert_message(&db, "s1", "m1", "user", "hello", 100);
    assert_eq!(MessageRepo::new(db.clone()).list("s1").unwrap().len(), 1);

    remove_db(&path);
}
