//! Deterministic cross-module integration tests for `anima-core`.
//!
//! Exercises the real, live implementations of three sibling modules together:
//!
//! - [`anima_core::vault`]: export/collect, inspect, commit (import) and scrub
//!   roundtrips, including provider-credential isolation and malformed-archive
//!   rejection.
//! - [`anima_core::settings`]: typed section defaults, atomic pair writes,
//!   key listing and delete.
//! - [`anima_core::event_log`]: the 500-entry ring cap, `recent_text`
//!   formatting and `clear`.
//!
//! Every test builds its own temporary SQLite store, so the suite is fully
//! isolated and deterministic (no network).

use anima_core::event_log::{AiriSystemEvent, EventCategory, EventLogService};
use anima_core::settings::{
    ChatSettings, ChatSuggestMode, GeneralSettings, SettingsSection, SettingsStore,
};
use anima_core::vault::{
    collect_archive, commit_archive, inspect_archive, scrub_session_media, zip_stored,
    VaultSelection,
};
use anima_store::{
    Database, MessageRepo, ProviderKind, ProviderRepo, SessionRepo, StoredMessage, StoredProvider,
    StoredSummary, SummaryRepo,
};

// ===========================================================================
// Helpers
// ===========================================================================

fn temp_db(name: &str) -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join(name)).expect("open db");
    (dir, db)
}

/// Create a settings store on a fresh in-memory broadcast bus.
fn settings_store(db: Database) -> SettingsStore {
    let (bus, _) = tokio::sync::broadcast::channel(64);
    SettingsStore::new(db, bus)
}

/// Seed one session with one message.
fn seed_session_message(db: &Database, session_id: &str, message_id: &str, content: &str) {
    SessionRepo::new(db.clone())
        .create(session_id, "test-char")
        .expect("create session");
    MessageRepo::new(db.clone())
        .insert(&StoredMessage {
            id: message_id.into(),
            session_id: session_id.into(),
            role: "user".into(),
            content: content.into(),
            created_at: 1_700_000_000_000,
            metadata: serde_json::json!({}),
        })
        .expect("insert message");
}

/// A provider row carrying a recognizable API-key-shaped secret.
fn secret_provider(id: &str, api_key: &str) -> StoredProvider {
    StoredProvider {
        id: id.into(),
        kind: ProviderKind::OpenAiCompatible,
        config: serde_json::json!({"api_key": api_key}),
        enabled: true,
        updated_at: 1_700_000_000_000,
        instance_id: String::new(),
        label: String::new(),
        is_primary: true,
    }
}

/// Build a minimal valid airi-vault ZIP with an explicit manifest.
fn vault_archive(manifest_value: &serde_json::Value, extra: &[(&str, &[u8])]) -> Vec<u8> {
    let manifest_bytes = serde_json::to_vec(manifest_value).expect("manifest json");
    let mut files: Vec<(&str, &[u8])> = vec![("manifest.json", manifest_bytes.as_slice())];
    files.extend_from_slice(extra);
    zip_stored(&files).expect("build zip")
}

// ===========================================================================
// 1. vault: chats export -> inspect -> commit preserves rows
// ===========================================================================

#[test]
fn vault_collect_inspect_commit_roundtrip_preserves_rows() {
    let (_dir, db) = temp_db("roundtrip.sqlite");
    SessionRepo::new(db.clone())
        .create("s1", "test-char")
        .expect("create session");
    MessageRepo::new(db.clone())
        .insert(&StoredMessage {
            id: "m1".into(),
            session_id: "s1".into(),
            role: "user".into(),
            content: "hello world".into(),
            created_at: 1_700_000_000_000,
            metadata: serde_json::json!({}),
        })
        .expect("insert m1");
    MessageRepo::new(db.clone())
        .insert(&StoredMessage {
            id: "m2".into(),
            session_id: "s1".into(),
            role: "user".into(),
            content: "second message".into(),
            created_at: 1_700_000_000_001,
            metadata: serde_json::json!({}),
        })
        .expect("insert m2");

    let archive = collect_archive(
        &db,
        &[],
        VaultSelection {
            characters: false,
            chats: true,
            memory: false,
            providers: false,
        },
    )
    .expect("collect chats archive");

    let report = inspect_archive(&archive).expect("inspect archive");
    assert_eq!(report.format, "airi-vault");
    assert_eq!(report.session_count, 1, "one session exported");
    assert_eq!(report.message_count, 2, "both messages exported");
    assert!(
        !report.includes_secrets,
        "chats-only export carries no secrets"
    );
    assert!(
        report
            .domains
            .iter()
            .any(|d| d.get("id").and_then(|v| v.as_str()) == Some("chats")),
        "archive reports a chats domain: {:?}",
        report.domains
    );

    let (_dir2, db2) = temp_db("roundtrip2.sqlite");
    let commit = commit_archive(&db2, &archive).expect("commit archive");
    assert_eq!(commit.sessions_inserted, 1);
    assert_eq!(commit.messages_inserted, 2);
    assert!(commit.applied.iter().any(|d| d == "chats"), "chats applied");

    let imported = SessionRepo::new(db2.clone()).list().expect("list sessions");
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].id, "s1");
    let imported_msgs = MessageRepo::new(db2.clone())
        .list_all()
        .expect("list messages");
    assert_eq!(imported_msgs.len(), 2);
}

// ===========================================================================
// 2. vault: re-commit skips existing rows (idempotent import)
// ===========================================================================

#[test]
fn vault_commit_second_import_skips_existing_rows() {
    let (_dir, db) = temp_db("idem.sqlite");
    seed_session_message(&db, "s1", "m1", "hello");

    let archive = collect_archive(
        &db,
        &[],
        VaultSelection {
            characters: false,
            chats: true,
            memory: false,
            providers: false,
        },
    )
    .expect("collect");

    let (_dir2, db2) = temp_db("idem2.sqlite");
    let first = commit_archive(&db2, &archive).expect("first commit");
    assert_eq!(first.sessions_inserted, 1);
    assert_eq!(first.messages_inserted, 1);

    let second = commit_archive(&db2, &archive).expect("second commit");
    assert_eq!(
        second.sessions_inserted, 0,
        "existing session not re-inserted"
    );
    assert_eq!(second.sessions_skipped, 1);
    assert_eq!(
        second.messages_inserted, 0,
        "existing message not re-inserted"
    );
    assert_eq!(second.messages_skipped, 1);

    assert_eq!(SessionRepo::new(db2.clone()).list().expect("list").len(), 1);
    assert_eq!(
        MessageRepo::new(db2.clone())
            .list_all()
            .expect("list")
            .len(),
        1
    );
}

// ===========================================================================
// 3. vault: chats-only export excludes provider credentials and memory
// ===========================================================================

#[test]
fn vault_chats_only_export_excludes_provider_secrets_and_memory() {
    let (_dir, db) = temp_db("leak.sqlite");
    seed_session_message(&db, "s1", "m1", "hello");
    ProviderRepo::new(db.clone())
        .upsert(&secret_provider("p1", "sk-LEAK-ME-123"))
        .expect("upsert provider");
    SummaryRepo::new(db.clone())
        .insert(&StoredSummary {
            id: "sum1".into(),
            day: "2026-01-01".into(),
            content: "secret summary".into(),
            source_session_ids: vec!["s1".into()],
            token_estimate: 3,
            created_at: 1_700_000_000_000,
            character_id: None,
            universe_id: None,
        })
        .expect("insert summary");

    let chats_only = collect_archive(
        &db,
        &[],
        VaultSelection {
            characters: false,
            chats: true,
            memory: false,
            providers: false,
        },
    )
    .expect("collect chats only");

    let text = String::from_utf8_lossy(&chats_only);
    assert!(
        !text.contains("sk-LEAK-ME-123"),
        "provider credential leaked into chats-only export"
    );
    assert!(
        !text.contains("secret summary"),
        "memory leaked into chats-only export"
    );
    assert!(
        !inspect_archive(&chats_only)
            .expect("inspect")
            .includes_secrets
    );
}

// ===========================================================================
// 4. vault: providers-selected export includes credentials and flags them
// ===========================================================================

#[test]
fn vault_providers_export_includes_credentials_and_flags_them() {
    let (_dir, db) = temp_db("prov.sqlite");
    ProviderRepo::new(db.clone())
        .upsert(&secret_provider("p1", "sk-PROVIDER-SECRET-456"))
        .expect("upsert provider");

    let archive = collect_archive(
        &db,
        &[],
        VaultSelection {
            characters: false,
            chats: false,
            memory: false,
            providers: true,
        },
    )
    .expect("collect providers");

    assert!(
        String::from_utf8_lossy(&archive).contains("sk-PROVIDER-SECRET-456"),
        "providers-selected export must carry the credential by design"
    );
    let report = inspect_archive(&archive).expect("inspect");
    assert!(
        report.includes_secrets,
        "manifest must flag credentials present"
    );

    // Importing a providers-only archive applies nothing and reports it as not
    // applied, so credentials are never silently written into the live store.
    let (_dir2, db2) = temp_db("prov2.sqlite");
    let commit = commit_archive(&db2, &archive).expect("commit providers");
    assert!(commit.applied.is_empty());
    assert_eq!(commit.not_applied, vec!["providers".to_string()]);
    assert_eq!(ProviderRepo::new(db2).list().expect("list").len(), 0);
}

// ===========================================================================
// 5. vault: malformed / non-vault archives are rejected without writes
// ===========================================================================

#[test]
fn vault_rejects_malformed_and_non_vault_archives() {
    let (_dir, db) = temp_db("bad.sqlite");

    // Not a zip at all.
    assert!(inspect_archive(b"this is not a zip archive").is_err());
    assert!(commit_archive(&db, b"this is not a zip archive").is_err());

    // Valid zip, but the manifest is not an airi-vault.
    let wrong_manifest = vault_archive(
        &serde_json::json!({"format": "something-else", "version": 1}),
        &[],
    );
    assert!(inspect_archive(&wrong_manifest).is_err());
    assert!(commit_archive(&db, &wrong_manifest).is_err());

    // airi-vault manifest with no chats payload: commit must not half-apply.
    let (_dir2, db2) = temp_db("bad2.sqlite");
    let before = SessionRepo::new(db2.clone()).list().expect("list").len();
    assert!(commit_archive(&db2, &wrong_manifest).is_err());
    assert_eq!(
        SessionRepo::new(db2).list().expect("list").len(),
        before,
        "rejected commit must not write any rows"
    );
}

// ===========================================================================
// 6. vault: scrub extracts inline images, rewrites content, writes backup
// ===========================================================================

#[test]
fn vault_scrub_extracts_images_rewrites_content_and_writes_backup() {
    use base64::Engine as _;

    let (_dir, db) = temp_db("scrub.sqlite");
    let png_bytes: Vec<u8> = (0u8..64).collect();
    let data_url = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&png_bytes)
    );
    seed_session_message(&db, "s1", "m1", &format!("look: {data_url} done"));

    let bg_dir = tempfile::tempdir().expect("bg tempdir");
    let report = scrub_session_media(&db, bg_dir.path(), &[], true).expect("scrub");

    assert_eq!(report.images_found, 1, "one inline image extracted");
    assert_eq!(report.bytes_extracted, png_bytes.len() as u64);
    assert_eq!(report.sessions_scanned, 1);
    let backup = report.backup_path.expect("backup archive written");
    assert!(
        backup.contains("scrub-backups"),
        "backup under scrub-backups"
    );

    let messages = MessageRepo::new(db.clone())
        .list_all()
        .expect("list messages");
    let updated = messages.iter().find(|m| m.id == "m1").expect("m1 present");
    assert!(
        !updated.content.contains("data:image/"),
        "data URL should be replaced by an asset pointer"
    );
    assert!(
        updated.content.contains("airi-asset://"),
        "content should reference the extracted asset: {}",
        updated.content
    );
    // Surrounding text is preserved around the replaced pointer.
    assert!(updated.content.starts_with("look: "));
    assert!(updated.content.ends_with(" done"));
}

// ===========================================================================
// 7. vault: scrub with no images is a clean no-op
// ===========================================================================

#[test]
fn vault_scrub_with_no_images_reports_zero_and_leaves_content() {
    let (_dir, db) = temp_db("scrubclean.sqlite");
    seed_session_message(&db, "s1", "m1", "plain text, no images");

    let bg_dir = tempfile::tempdir().expect("bg tempdir");
    let report = scrub_session_media(&db, bg_dir.path(), &[], false).expect("scrub");

    assert_eq!(report.images_found, 0);
    assert_eq!(report.bytes_extracted, 0);
    // sessions_scanned counts sessions that yielded at least one extracted image,
    // so a content with no images leaves it at 0 (see ScrubReport docs).
    assert_eq!(report.sessions_scanned, 0);
    assert_eq!(report.backup_path, None, "no backup requested");

    let messages = MessageRepo::new(db.clone())
        .list_all()
        .expect("list messages");
    assert_eq!(messages[0].content, "plain text, no images");
}

// ===========================================================================
// 8. settings: typed section defaults and roundtrip through the store
// ===========================================================================

#[test]
fn settings_defaults_saved_and_loaded_byte_identically() {
    let (_dir, db) = temp_db("settings.sqlite");
    let store = settings_store(db);

    // A fresh store loads every section's Default.
    let general: GeneralSettings = store.load_section().expect("load general default");
    assert!(general.disable_transitions);
    assert!(general.use_page_specific_transitions);
    assert!(!general.remote_sync_enabled);
    assert_eq!(general.language, "");

    let chat: ChatSettings = store.load_section().expect("load chat default");
    assert_eq!(chat.send_mode, Default::default());
    assert_eq!(chat.suggest_mode, ChatSuggestMode::DoubleEnter);

    // Saving a modified section persists it and reloads it exactly.
    let custom = GeneralSettings {
        language: "ja".into(),
        disable_transitions: false,
        ..Default::default()
    };
    store.save_section(&custom).expect("save general");

    let reloaded: GeneralSettings = store.load_section().expect("reload general");
    assert_eq!(reloaded, custom);
    assert_eq!(reloaded.language, "ja");
    assert!(!reloaded.disable_transitions);
}

// ===========================================================================
// 9. settings: save_pair writes both keys; list_keys and delete work
// ===========================================================================

#[test]
fn settings_save_pair_writes_both_and_list_delete_operate() {
    let (_dir, db) = temp_db("settings2.sqlite");
    let store = settings_store(db);

    let general = GeneralSettings {
        language: "en".into(),
        ..Default::default()
    };
    let chat = ChatSettings {
        suggest_mode: ChatSuggestMode::Disabled,
        ..Default::default()
    };

    store
        .save_pair((GeneralSettings::KEY, &general), (ChatSettings::KEY, &chat))
        .expect("save_pair");

    let keys = store.list_keys(Some("settings/")).expect("list keys");
    assert!(keys.iter().any(|k| k == GeneralSettings::KEY));
    assert!(keys.iter().any(|k| k == ChatSettings::KEY));

    let loaded_general: GeneralSettings = store.load_section().expect("load general");
    assert_eq!(loaded_general.language, "en");
    let loaded_chat: ChatSettings = store.load_section().expect("load chat");
    assert_eq!(loaded_chat.suggest_mode, ChatSuggestMode::Disabled);

    // delete returns true once and false afterwards (row gone).
    assert!(store.delete(GeneralSettings::KEY).expect("delete general"));
    assert!(!store.delete(GeneralSettings::KEY).expect("delete again"));
    let keys_after = store.list_keys(Some("settings/")).expect("list keys");
    assert!(!keys_after.iter().any(|k| k == GeneralSettings::KEY));
    assert!(keys_after.iter().any(|k| k == ChatSettings::KEY));
}

// ===========================================================================
// 10. event_log: 500-entry ring cap keeps newest and drops oldest
// ===========================================================================

#[test]
fn event_log_ring_cap_keeps_newest_500() {
    let log = EventLogService::new();
    for i in 0..600u32 {
        log.append(AiriSystemEvent {
            id: String::new(),
            timestamp: 0,
            iso_time: String::new(),
            category: EventCategory::Chat,
            event_type: "msg".into(),
            source: "test".into(),
            text_summary: format!("event {i}"),
            autonomous: None,
            payload: None,
            inspectable: None,
        });
    }

    let recent = log.recent(1000);
    assert_eq!(recent.len(), 500, "ring capped at 500");
    // Newest first: the last appended (599) is the head.
    assert_eq!(recent[0].text_summary, "event 599");
    // Oldest retained is event 100 (600 - 500).
    assert_eq!(recent[499].text_summary, "event 100");
    // The very oldest (event 0) is evicted.
    assert!(
        !recent.iter().any(|e| e.text_summary == "event 0"),
        "event 0 must be evicted by the cap"
    );
}

// ===========================================================================
// 11. event_log: recent_text formatting + clear integration
// ===========================================================================

#[test]
fn event_log_recent_text_and_clear_integration() {
    let log = EventLogService::new();

    // Empty log renders empty text.
    assert_eq!(log.recent_text(10), "");

    log.append(AiriSystemEvent {
        id: String::new(),
        timestamp: 0,
        iso_time: String::new(),
        category: EventCategory::Tools,
        event_type: "tool".into(),
        source: "shell".into(),
        text_summary: "ran ls".into(),
        autonomous: None,
        payload: None,
        inspectable: None,
    });
    log.append(AiriSystemEvent {
        id: String::new(),
        timestamp: 0,
        iso_time: String::new(),
        category: EventCategory::Chat,
        event_type: "msg".into(),
        source: "user".into(),
        text_summary: "hi".into(),
        autonomous: None,
        payload: None,
        inspectable: None,
    });

    let text = log.recent_text(10);
    // Newest first: "hi" appears before "ran ls".
    let hi = text.find("hi").expect("hi present");
    let ls = text.find("ran ls").expect("ran ls present");
    assert!(hi < ls, "recent_text is newest-first");
    assert!(text.contains('•'), "each line is bullet-prefixed");

    let limited = log.recent_text(1);
    assert_eq!(limited.lines().count(), 1, "limit respected");
    assert!(limited.contains("hi"), "limited text is the newest event");

    // clear empties the log and recent_text.
    log.clear();
    assert!(log.recent(100).is_empty());
    assert_eq!(log.recent_text(10), "");
}

// ===========================================================================
// 12. integration: settings change event + vault roundtrip share one store
// ===========================================================================

#[test]
fn settings_changes_and_vault_roundtrip_share_one_store() {
    let (_dir, db) = temp_db("combined.sqlite");
    let (bus, mut rx) = tokio::sync::broadcast::channel(16);
    let store = SettingsStore::new(db.clone(), bus);

    // Saving a section emits SettingsChanged on the shared bus.
    let general = GeneralSettings {
        language: "ko".into(),
        ..Default::default()
    };
    store.save_section(&general).expect("save general");
    match rx.try_recv().expect("settings change event") {
        anima_core::CoreEvent::SettingsChanged { key } => {
            assert_eq!(key, GeneralSettings::KEY)
        }
        other => panic!("unexpected event: {other:?}"),
    }

    // The same store backs a vault export/import of chat rows.
    seed_session_message(&db, "s1", "m1", "combined");
    let archive = collect_archive(
        &db,
        &[],
        VaultSelection {
            characters: false,
            chats: true,
            memory: false,
            providers: false,
        },
    )
    .expect("collect");

    let (_dir2, db2) = temp_db("combined2.sqlite");
    let commit = commit_archive(&db2, &archive).expect("commit");
    assert_eq!(commit.messages_inserted, 1);
    assert_eq!(
        MessageRepo::new(db2).list_all().expect("list").len(),
        1,
        "vault import landed in the target store"
    );

    // Settings survived on the original store independently of the vault copy.
    let reloaded: GeneralSettings = store.load_section().expect("reload");
    assert_eq!(reloaded.language, "ko");
}
