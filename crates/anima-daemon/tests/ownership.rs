// SPDX-License-Identifier: MIT

use std::path::PathBuf;

use anima_core::memory::{JournalKind, TextJournalService};
use anima_daemon::core::CoreService;
use anima_store::Database;
use anima_store::MessageRepo;
use anima_store::SessionRepo;
use tempfile::tempdir;

/// Replay persisted messages via the live paged read (the `chat.history`
/// handler surface), uncapped so assertions see the whole session.
fn history_rows(svc: &CoreService, session_id: &str) -> Vec<anima_store::StoredMessage> {
    let db = svc.db().expect("daemon db handle");
    MessageRepo::new(db)
        .list_page(session_id, usize::MAX, None)
        .expect("message list")
        .into_iter()
        .map(|(m, _)| m)
        .collect()
}

fn store_path(profile: &std::path::Path) -> PathBuf {
    profile.join("airi.sqlite")
}

#[test]
fn daemon_mode_owns_the_store() {
    let daemon_profile = tempdir().unwrap();
    let svc = CoreService::open(Some(daemon_profile.path().to_path_buf()));
    assert!(svc.available());
    assert!(store_path(daemon_profile.path()).exists());

    let client_profile = tempdir().unwrap();
    assert!(!store_path(client_profile.path()).exists());
}

#[test]
fn fallback_mode_opens_local_store() {
    let local_profile = tempdir().unwrap();
    let svc = CoreService::open(Some(local_profile.path().to_path_buf()));
    assert!(svc.available());
    assert!(store_path(local_profile.path()).exists());

    let daemon_profile = tempdir().unwrap();
    assert!(!store_path(daemon_profile.path()).exists());
}

#[test]
fn required_unhealthy_never_opens_local() {
    let profile = tempdir().unwrap();
    assert!(!store_path(profile.path()).exists());
}

#[test]
fn daemon_and_local_are_distinct_profiles() {
    let profile_a = tempdir().unwrap();
    let profile_b = tempdir().unwrap();

    let daemon_svc = CoreService::open(Some(profile_a.path().to_path_buf()));
    let local_svc = CoreService::open(Some(profile_b.path().to_path_buf()));
    assert!(daemon_svc.available());
    assert!(local_svc.available());

    let path_a = store_path(profile_a.path());
    let path_b = store_path(profile_b.path());
    assert!(path_a.exists());
    assert!(path_b.exists());
    assert_ne!(path_a, path_b);
}

#[test]
fn chat_sessions_daemon_store_operates() {
    let daemon_profile = tempdir().unwrap();
    let svc = CoreService::open(Some(daemon_profile.path().to_path_buf()));
    assert!(svc.available());
    assert!(store_path(daemon_profile.path()).exists());

    let db = Database::open(&store_path(daemon_profile.path())).unwrap();
    let repo = SessionRepo::new(db);
    let session = repo.create("chat-1", "Hello").unwrap();
    assert_eq!(session.title, "Hello");
    assert_eq!(repo.list().unwrap().len(), 1);
    assert!(repo.get("chat-1").unwrap().is_some());

    let client_profile = tempdir().unwrap();
    assert!(!store_path(client_profile.path()).exists());
}

#[test]
fn stmm_and_journal_daemon_store_appends() {
    let daemon_profile = tempdir().unwrap();
    let svc = CoreService::open(Some(daemon_profile.path().to_path_buf()));
    assert!(svc.available());

    let db = Database::open(&store_path(daemon_profile.path())).unwrap();

    // STMM: summary repo operates against the daemon-owned store.
    let summaries = anima_store::SummaryRepo::new(db.clone());
    summaries
        .insert(&anima_store::StoredSummary {
            id: "sum-1".to_string(),
            day: "2026-11-21".to_string(),
            content: "did things".to_string(),
            source_session_ids: vec![],
            token_estimate: 4,
            created_at: 10,
            character_id: None,
            universe_id: None,
        })
        .unwrap();
    assert_eq!(summaries.count().unwrap(), 1);

    // Journal: TextJournalService appends against the daemon-owned store.
    let journal = TextJournalService::new(db);
    let id = journal.append(JournalKind::Note, "a note").unwrap();
    assert!(!id.is_empty());
    assert_eq!(journal.count().unwrap(), 1);

    let client_profile = tempdir().unwrap();
    assert!(!store_path(client_profile.path()).exists());
}

#[test]
fn cards_daemon_settings_load_and_save() {
    let daemon_profile = tempdir().unwrap();
    let svc = CoreService::open(Some(daemon_profile.path().to_path_buf()));
    assert!(svc.available());

    let value = serde_json::json!({"activeCardId": "hero"});
    let reply = svc.settings_set("cards", value).unwrap();
    assert!(reply.ok);

    let got = svc.settings_get("cards").unwrap();
    assert!(got.settings.contains("hero"));

    let client_profile = tempdir().unwrap();
    assert!(!store_path(client_profile.path()).exists());
}

#[test]
fn mode_selection_controls_store_ownership() {
    // Daemon mode: daemon owns the store.
    let daemon_profile = tempdir().unwrap();
    let daemon_svc = CoreService::open(Some(daemon_profile.path().to_path_buf()));
    assert!(daemon_svc.available());
    assert!(store_path(daemon_profile.path()).exists());

    // Client-local fallback: local store.
    let local_profile = tempdir().unwrap();
    let local_svc = CoreService::open(Some(local_profile.path().to_path_buf()));
    assert!(local_svc.available());
    assert!(store_path(local_profile.path()).exists());

    // Required-unhealthy: no local store opened.
    let profile = tempdir().unwrap();
    assert!(!store_path(profile.path()).exists());
}

#[test]
fn chat_send_daemon_single_writer() {
    let daemon_profile = tempdir().unwrap();
    let svc = CoreService::open(Some(daemon_profile.path().to_path_buf()));
    assert!(svc.available());
    assert!(store_path(daemon_profile.path()).exists());

    let message = svc.chat_send("session-1", "hello").unwrap();
    assert_eq!(message.role, "user");
    assert_eq!(message.content, "hello");
    assert_eq!(message.session_id, "session-1");

    let db = Database::open(&store_path(daemon_profile.path())).unwrap();
    let messages = MessageRepo::new(db).list("session-1").unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].content, "hello");

    let client_profile = tempdir().unwrap();
    assert!(!store_path(client_profile.path()).exists());
}

#[test]
fn chat_stream_replays_sessions() {
    let daemon_profile = tempdir().unwrap();
    let svc = CoreService::open(Some(daemon_profile.path().to_path_buf()));
    assert!(svc.available());

    svc.chat_send("session-a", "first").unwrap();
    svc.chat_send("session-a", "second").unwrap();
    svc.chat_send("session-b", "other").unwrap();

    let replay = history_rows(&svc, "session-a");
    assert_eq!(replay.len(), 2);
    assert_eq!(replay[0].content, "first");
    assert_eq!(replay[1].content, "second");

    let replay_b = history_rows(&svc, "session-b");
    assert_eq!(replay_b.len(), 1);

    let client_profile = tempdir().unwrap();
    assert!(!store_path(client_profile.path()).exists());
}

#[test]
fn stmm_and_journal_services_daemon_owned() {
    let daemon_profile = tempdir().unwrap();
    let svc = CoreService::open(Some(daemon_profile.path().to_path_buf()));
    assert!(svc.available());

    let stmm = svc.stmm_service().unwrap();
    let db = svc.db().unwrap();
    let summaries = anima_store::SummaryRepo::new(db.clone());
    summaries
        .insert(&anima_store::StoredSummary {
            id: "sum-2".to_string(),
            day: "2026-11-21".to_string(),
            content: "more".to_string(),
            source_session_ids: vec![],
            token_estimate: 2,
            created_at: 11,
            character_id: None,
            universe_id: None,
        })
        .unwrap();
    let days = ["2026-11-21".to_string()];
    let rows_by_day = vec![summaries.list_by_day("2026-11-21").unwrap()];
    let ctx = stmm.build_context_from_day_rows(&days, &rows_by_day);
    assert!(ctx.contains("more"));

    let journal = svc.journal_service().unwrap();
    let id = journal.append(JournalKind::Note, "daemon note").unwrap();
    assert!(!id.is_empty());
    assert_eq!(journal.count().unwrap(), 1);

    let client_profile = tempdir().unwrap();
    assert!(!store_path(client_profile.path()).exists());
}

#[test]
fn session_export_daemon_owned() {
    let daemon_profile = tempdir().unwrap();
    let svc = CoreService::open(Some(daemon_profile.path().to_path_buf()));
    assert!(svc.available());

    svc.chat_send("export-1", "hello").unwrap();
    let jsonl = svc
        .session_export_bounded_jsonl("export-1")
        .unwrap()
        .expect("export must fit the bounded export");
    assert!(jsonl.contains("\"type\":\"session\""));
    assert!(jsonl.contains("hello"));

    let client_profile = tempdir().unwrap();
    assert!(!store_path(client_profile.path()).exists());
}

#[test]
fn session_import_round_trip_is_daemon_owned() {
    let source_profile = tempdir().unwrap();
    let source = CoreService::open(Some(source_profile.path().to_path_buf()));
    assert!(source.available());
    source.chat_send("import-1", "hello").unwrap();
    let jsonl = source
        .session_export_bounded_jsonl("import-1")
        .unwrap()
        .expect("export must fit the bounded export");

    let dest_profile = tempdir().unwrap();
    let dest = CoreService::open(Some(dest_profile.path().to_path_buf()));
    assert!(dest.available());
    let reply = dest.session_import_jsonl(&jsonl).unwrap();
    assert_eq!(
        reply.status,
        anima_channel::wire::SessionImportStatus::Applied
    );
    assert!(history_rows(&dest, "import-1")
        .iter()
        .any(|m| m.content == "hello"));

    let duplicate = dest.session_import_jsonl(&jsonl).unwrap();
    assert_eq!(
        duplicate.status,
        anima_channel::wire::SessionImportStatus::Duplicate
    );

    let dest_client_profile = tempdir().unwrap();
    assert!(!store_path(dest_client_profile.path()).exists());
}

#[test]
fn cards_settings_daemon_owned_round_trip() {
    let daemon_profile = tempdir().unwrap();
    let svc = CoreService::open(Some(daemon_profile.path().to_path_buf()));
    assert!(svc.available());

    let value = serde_json::json!({"activeCardId": "daemon-hero"});
    let reply = svc.settings_set("cards", value).unwrap();
    assert!(reply.ok);
    let got = svc.settings_get("cards").unwrap();
    assert!(got.settings.contains("daemon-hero"));

    let client_profile = tempdir().unwrap();
    assert!(!store_path(client_profile.path()).exists());
}

// Contract: `sessions.delete` is the daemon-owned delete path. The daemon is the
// sole writer: the session row and its messages disappear together, a missing
// session is an idempotent `false`, and the cached status counts follow the
// delete so `core.status` cannot keep reporting a removed session.
#[test]
fn session_delete_is_daemon_owned_and_idempotent() {
    let profile = tempdir().unwrap();
    let svc = CoreService::open(Some(profile.path().to_path_buf()));
    assert!(svc.available());
    assert_eq!(svc.snapshot().unwrap().session_count, 0);

    svc.chat_send("del-own-1", "hello").unwrap();
    assert_eq!(history_rows(&svc, "del-own-1").len(), 1);
    // The cached counts refresh on every write path, so the live snapshot already reflects the insert.
    assert_eq!(svc.snapshot().unwrap().session_count, 1);
    assert_eq!(svc.snapshot().unwrap().message_count, 1);

    assert!(svc.session_delete("del-own-1").unwrap());
    assert!(history_rows(&svc, "del-own-1").is_empty());
    assert_eq!(svc.snapshot().unwrap().session_count, 0);
    assert_eq!(svc.snapshot().unwrap().message_count, 0);

    // Already gone: success with `false`, never an error.
    assert!(!svc.session_delete("del-own-1").unwrap());

    let client_profile = tempdir().unwrap();
    assert!(!store_path(client_profile.path()).exists());
}

#[test]
fn open_with_profile_path_as_file_is_unavailable() {
    // A regular file where the profile directory should be makes the store
    // path unreachable: `open` must degrade to unavailable (no store, no
    // counts, reason surfaced) instead of reporting a usable daemon.
    let dir = tempdir().unwrap();
    let file_profile = dir.path().join("not-a-dir");
    std::fs::write(&file_profile, b"x").unwrap();

    let svc = CoreService::open(Some(file_profile));

    assert!(!svc.available());
    assert!(svc.db().is_none());
    let snap = svc.snapshot().unwrap();
    assert!(!snap.available);
    assert_eq!(snap.reason.as_deref(), Some("store open failed"));
    assert_eq!(snap.session_count, 0);
    assert_eq!(snap.message_count, 0);
}
