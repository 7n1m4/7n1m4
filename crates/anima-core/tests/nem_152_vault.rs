// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the public API of
//! `anima_core::vault`. Uses only exported items and isolated temp dirs.
//!
//! Covers:
//!   - ZIP export/inspect/import round-trip (chats + memory + characters)
//!   - Provider-secret exclusion (collect + commit rejections)
//!   - Corrupt ZIP / tampered archive rejection
//!   - INSERT OR IGNORE idempotent re-import (sessions, messages, cards)

use anima_core::vault::{
    collect_archive, commit_archive, inspect_archive, zip_stored, VaultSelection,
};
use anima_store::{
    CardRepo, Database, MessageRepo, ProviderRepo, SessionRepo, StoredMessage, StoredProvider,
};
use serde_json::json;
use tempfile::Builder;

fn new_db(label: &str) -> (tempfile::TempDir, Database) {
    let dir = Builder::new()
        .prefix(label)
        .tempdir()
        .expect("failed to create isolated temp dir");
    let db = Database::open(&dir.path().join("vault.sqlite")).expect("open db");
    (dir, db)
}

fn seed_chats(db: &Database) {
    SessionRepo::new(db.clone())
        .create("s1", "first")
        .expect("create session s1");
    SessionRepo::new(db.clone())
        .create("s2", "second")
        .expect("create session s2");
    MessageRepo::new(db.clone())
        .insert(&StoredMessage {
            id: "m1".into(),
            session_id: "s1".into(),
            role: "user".into(),
            content: "hello".into(),
            created_at: 1000,
            metadata: json!({}),
        })
        .expect("insert m1");
    MessageRepo::new(db.clone())
        .insert(&StoredMessage {
            id: "m2".into(),
            session_id: "s2".into(),
            role: "assistant".into(),
            content: "world".into(),
            created_at: 1100,
            metadata: json!({}),
        })
        .expect("insert m2");
}

fn seed_providers(db: &Database) {
    ProviderRepo::new(db.clone())
        .upsert(&StoredProvider {
            id: "openai".into(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config: json!({"api_key": "sk-secret-12345", "base_url": "https://api.openai.com"}),
            enabled: true,
            updated_at: 1000,
            instance_id: String::new(),
            label: String::new(),
            is_primary: true,
        })
        .expect("upsert provider");
    ProviderRepo::new(db.clone())
        .upsert(&StoredProvider {
            id: "anthropic".into(),
            kind: anima_store::ProviderKind::Anthropic,
            config: json!({"api_key": "sk-ant-secret", "base_url": "https://api.anthropic.com"}),
            enabled: true,
            updated_at: 1100,
            instance_id: String::new(),
            label: String::new(),
            is_primary: true,
        })
        .expect("upsert provider");
}

fn seed_sqlite_card(db: &Database) {
    CardRepo::new(db.clone())
        .insert(
            "card-1",
            r#"{"spec":"chara_card_v3","spec_version":"3.0","data":{"name":"SqliteHero"}}"#,
            "SqliteHero",
        )
        .expect("insert sqlite card");
}

fn all_domains() -> VaultSelection {
    VaultSelection {
        characters: true,
        chats: true,
        memory: true,
        providers: true,
    }
}

// ============================================================================
// ZIP export / inspect / import round-trip
// ============================================================================

#[test]
fn roundtrip_chats_memory_and_sqlite_cards() {
    let (src_dir, src_db) = new_db("nem152-src");
    seed_chats(&src_db);
    seed_sqlite_card(&src_db);

    // Write a card file on disk too so the characters domain covers both paths.
    std::fs::write(
        src_dir.path().join("FilesystemHero.json"),
        serde_json::json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": { "name": "FilesystemHero" },
        })
        .to_string(),
    )
    .expect("write card file");

    let archive = collect_archive(&src_db, &[src_dir.path().to_path_buf()], all_domains())
        .expect("collect archive");

    // Inspection is read-only and reports every domain.
    let report = inspect_archive(&archive).expect("inspect archive");
    assert_eq!(report.format, "airi-vault");
    assert_eq!(report.version, 1);
    assert_eq!(report.session_count, 2);
    assert_eq!(report.message_count, 2);
    assert!(report.includes_secrets);
    assert!(report.companion_names.contains(&"SqliteHero".to_string()));
    assert!(report
        .companion_names
        .contains(&"FilesystemHero".to_string()));

    // Import into a fresh db and verify lossless restore.
    let (_dst_dir, dst_db) = new_db("nem152-dst");
    let report = commit_archive(&dst_db, &archive).expect("commit archive");
    assert_eq!(report.sessions_inserted, 2);
    assert_eq!(report.messages_inserted, 2);
    assert_eq!(report.sessions_skipped, 0);
    assert_eq!(report.messages_skipped, 0);
    assert!(report.applied.contains(&"chats".to_string()));
    assert!(report.applied.contains(&"memory".to_string()));
    assert!(report.applied.contains(&"characters".to_string()));
    assert_eq!(
        report.not_applied,
        vec!["providers".to_string(), "characters".to_string()]
    );

    let sessions = SessionRepo::new(dst_db.clone())
        .list()
        .expect("list sessions");
    assert_eq!(sessions.len(), 2);
    let ids: Vec<_> = sessions.iter().map(|s| s.id.as_str()).collect();
    assert!(ids.contains(&"s1"));
    assert!(ids.contains(&"s2"));
    let messages = MessageRepo::new(dst_db.clone())
        .list_all()
        .expect("list messages");
    assert_eq!(messages.len(), 2);
    assert!(messages
        .iter()
        .any(|m| m.id == "m1" && m.content == "hello"));
    assert!(messages
        .iter()
        .any(|m| m.id == "m2" && m.content == "world"));
    let card = CardRepo::new(dst_db.clone())
        .get("card-1")
        .expect("get card")
        .expect("card restored");
    assert_eq!(card.name, "SqliteHero");
}

// ============================================================================
// Provider-secret exclusion
// ============================================================================

#[test]
fn collect_excludes_provider_config_when_providers_not_selected() {
    let (_dir, db) = new_db("nem152-no-providers");
    seed_providers(&db);
    seed_chats(&db);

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
    .expect("collect chats only");

    let text = String::from_utf8_lossy(&archive);
    assert!(
        !text.contains("sk-secret-12345"),
        "provider config leaked without providers domain"
    );
    assert!(
        !text.contains("sk-ant-secret"),
        "anthropic key leaked without providers domain"
    );
    assert!(!inspect_archive(&archive).expect("inspect").includes_secrets);
}

#[test]
fn collect_includes_provider_config_when_providers_selected() {
    let (_dir, db) = new_db("nem152-with-providers");
    seed_providers(&db);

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
    .expect("collect providers only");

    let text = String::from_utf8_lossy(&archive);
    assert!(
        text.contains("sk-secret-12345"),
        "provider config must be present"
    );
    assert!(
        text.contains("sk-ant-secret"),
        "anthropic key must be present"
    );
    assert!(inspect_archive(&archive).expect("inspect").includes_secrets);
}

#[test]
fn commit_rejects_provider_config_even_in_handcrafted_archive() {
    let (_dir, db) = new_db("nem152-no-import-secrets");
    let manifest = serde_json::to_vec(&json!({
        "format": "airi-vault",
        "version": 1u8,
        "created_at": 1i64,
        "includes_secrets": true,
        "domains": ["providers"],
        "counts": {},
    }))
    .expect("manifest");
    let providers = serde_json::to_vec(&json!([
        {"id": "openai", "kind": "OpenAiCompatible", "config": {"api_key": "sk-must-not-import"}, "enabled": true, "updated_at": 1000}
    ]))
    .expect("providers json");
    let archive = zip_stored(&[
        ("manifest.json", manifest.as_slice()),
        ("providers/providers.json", providers.as_slice()),
    ])
    .expect("zip");

    let report = commit_archive(&db, &archive).expect("commit must not error");
    assert!(
        report.applied.is_empty(),
        "providers must not be applied: {:?}",
        report.applied
    );
    assert_eq!(report.not_applied, vec!["providers".to_string()]);
    assert_eq!(
        ProviderRepo::new(db.clone())
            .list()
            .expect("list providers")
            .len(),
        0,
        "no provider rows may be inserted"
    );
}

// ============================================================================
// Corrupt ZIP / tampered archive rejection
// ============================================================================

#[test]
fn commit_rejects_corrupt_zip_without_writes() {
    let (_dir, db) = new_db("nem152-corrupt");
    // Arbitrary garbage is not a ZIP at all.
    assert!(commit_archive(&db, b"this is not a zip archive").is_err());
    // Truncated ZIP.
    let good = zip_stored(&[("manifest.json", b"{}")]).expect("zip");
    assert!(commit_archive(&db, &good[..good.len() - 5]).is_err());
    // Tampered local-header signature.
    let mut tampered = good.clone();
    tampered[0] ^= 0xFF;
    assert!(commit_archive(&db, &tampered).is_err());
    // No partial writes may have landed from any of the above.
    assert_eq!(
        SessionRepo::new(db.clone())
            .list()
            .expect("list sessions")
            .len(),
        0,
        "corrupt archive must not write anything"
    );
}

#[test]
fn inspect_rejects_tampered_manifest_and_missing_manifest() {
    let bad_manifest = zip_stored(&[(
        "manifest.json",
        serde_json::to_vec(&json!({"format": "nope", "version": 1}))
            .unwrap()
            .as_slice(),
    )])
    .expect("zip");
    assert!(inspect_archive(&bad_manifest).is_err());

    let missing_manifest = zip_stored(&[("chats/sessions.json", b"[]")]).expect("zip");
    assert!(inspect_archive(&missing_manifest).is_err());

    // Wrong format marker is rejected even though it parses as JSON.
    let wrong_format = zip_stored(&[(
        "manifest.json",
        serde_json::to_vec(&json!({"format": "not-airi-vault", "version": 1}))
            .unwrap()
            .as_slice(),
    )])
    .expect("zip");
    assert!(inspect_archive(&wrong_format).is_err());
}

// ============================================================================
// INSERT OR IGNORE idempotent re-import
// ============================================================================

#[test]
fn reimport_skips_existing_rows_and_wins() {
    let (_src_dir, src_db) = new_db("nem152-src-idempotent");
    seed_chats(&src_db);
    let archive = collect_archive(
        &src_db,
        &[],
        VaultSelection {
            characters: false,
            chats: true,
            memory: true,
            providers: false,
        },
    )
    .expect("collect archive");

    let (_dst_dir, dst_db) = new_db("nem152-dst-idempotent");
    // Pre-seed an existing session with different content to prove existing-row-wins.
    SessionRepo::new(dst_db.clone())
        .create("s1", "original title")
        .expect("pre-seed session s1");
    MessageRepo::new(dst_db.clone())
        .insert(&StoredMessage {
            id: "m1".into(),
            session_id: "s1".into(),
            role: "user".into(),
            content: "original content".into(),
            created_at: 999,
            metadata: json!({}),
        })
        .expect("pre-seed message m1");

    let first = commit_archive(&dst_db, &archive).expect("first commit");
    assert_eq!(first.sessions_inserted, 1); // s2 only; s1 already exists
    assert_eq!(first.sessions_skipped, 1); // s1 skipped
    assert_eq!(first.messages_inserted, 1); // m2 only; m1 already exists
    assert_eq!(first.messages_skipped, 1); // m1 skipped

    // Existing rows keep their original values.
    let sessions = SessionRepo::new(dst_db.clone())
        .list()
        .expect("list sessions");
    let s1 = sessions.iter().find(|s| s.id == "s1").expect("s1");
    assert_eq!(s1.title, "original title");
    let messages = MessageRepo::new(dst_db.clone())
        .list_all()
        .expect("list messages");
    let m1 = messages.iter().find(|m| m.id == "m1").expect("m1");
    assert_eq!(m1.content, "original content");

    // Second import is fully idempotent: nothing new inserted.
    let second = commit_archive(&dst_db, &archive).expect("second commit");
    assert_eq!(second.sessions_inserted, 0);
    assert_eq!(second.sessions_skipped, 2);
    assert_eq!(second.messages_inserted, 0);
    assert_eq!(second.messages_skipped, 2);
    assert_eq!(
        SessionRepo::new(dst_db.clone()).list().expect("list").len(),
        2
    );
    assert_eq!(
        MessageRepo::new(dst_db.clone())
            .list_all()
            .expect("list")
            .len(),
        2
    );
}

#[test]
fn sqlite_card_restore_is_idempotent() {
    let (src_dir, src_db) = new_db("nem152-src-card");
    seed_sqlite_card(&src_db);
    let archive = collect_archive(&src_db, &[src_dir.path().to_path_buf()], all_domains())
        .expect("collect archive");

    let (_dst_dir, dst_db) = new_db("nem152-dst-card");
    let first = commit_archive(&dst_db, &archive).expect("first commit");
    assert!(first.applied.contains(&"characters".to_string()));
    let card = CardRepo::new(dst_db.clone())
        .get("card-1")
        .expect("get card")
        .expect("card restored");
    assert_eq!(card.name, "SqliteHero");

    let second = commit_archive(&dst_db, &archive).expect("second commit");
    assert!(second.applied.contains(&"characters".to_string()));
    let card = CardRepo::new(dst_db.clone())
        .get("card-1")
        .expect("get card")
        .expect("card still there");
    assert_eq!(card.name, "SqliteHero");
    // Exactly one copy: INSERT OR IGNORE did not duplicate.
    assert_eq!(
        dst_db
            .with_connection(|conn| {
                let n: i64 =
                    conn.query_row("select count(*) from cards where id = 'card-1'", [], |r| {
                        r.get(0)
                    })?;
                Ok::<i64, anyhow::Error>(n)
            })
            .expect("count cards"),
        1
    );
}
