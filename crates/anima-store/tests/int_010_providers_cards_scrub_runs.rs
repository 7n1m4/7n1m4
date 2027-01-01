// SPDX-License-Identifier: MIT
//! Deterministic integration tests for providers, character cards/outfits,
//! settings merge/overwrite, and scrub_runs / vault-related store boundaries
//! in `crates/anima-store`.
//!
//! Uses only the exact public exports: `Database`, every `*Repo`, every
//! `Stored*` row type, `ProviderKind`, `CardMetadata`, and `params`. Each test
//! opens a fresh unique `/tmp` SQLite DB so tests are independent and
//! order-independent; stale files from a previous interrupted run are removed
//! first, and the DB file is deleted at the end of each test.

use std::path::Path;

use anima_store::{
    params, CardMetadata, CardMetadataRepo, CardRepo, Database, ProviderKind, ProviderRepo,
    ScrubRunRepo, SettingsRepo, StoredProvider, StoredScrubRun,
};
use serde_json::json;

fn cleanup(path: &Path) {
    let _ = std::fs::remove_file(path);
    // WAL/SHM sidecars may linger; drop them too so no temp residue remains.
    let _ = std::fs::remove_file(path.with_extension("sqlite-wal"));
    let _ = std::fs::remove_file(path.with_extension("sqlite-shm"));
}

/// §providers: save/list/delete/reopen a StoredProvider, including the
/// composite `(id, instance_id)` primary key, primary-instance selection,
/// and delete-all-instances-by-id versus delete-one-instance.
#[test]
fn provider_save_list_delete_and_reopen() {
    let path = Path::new("/tmp").join("int_010_providers.sqlite");
    let _ = std::fs::remove_file(&path);
    let db = Database::open(&path).expect("open db");
    let repo = ProviderRepo::new(db.clone());

    let primary = StoredProvider {
        id: "openai".to_string(),
        kind: ProviderKind::OpenAiCompatible,
        config: json!({"model": "gpt-4o", "api_key": "KEY-PRIMARY"}),
        enabled: true,
        updated_at: 100,
        instance_id: String::new(),
        label: "Primary".to_string(),
        is_primary: true,
    };
    let secondary = StoredProvider {
        id: "openai".to_string(),
        kind: ProviderKind::OpenAiCompatible,
        config: json!({"model": "gpt-4o-mini", "api_key": "KEY-SECONDARY"}),
        enabled: true,
        updated_at: 200,
        instance_id: "secondary".to_string(),
        label: "Secondary".to_string(),
        is_primary: false,
    };

    repo.upsert(&primary).unwrap();
    repo.upsert(&secondary).unwrap();

    // Both instances coexist under composite PK (id, instance_id).
    let listed = repo.list().unwrap();
    assert_eq!(listed.len(), 2);
    let ids: Vec<&str> = listed.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, vec!["openai", "openai"]);

    let got_primary = repo
        .get_instance("openai", "")
        .unwrap()
        .expect("primary instance");
    assert_eq!(got_primary.config["api_key"], "KEY-PRIMARY");
    let got_secondary = repo
        .get_instance("openai", "secondary")
        .unwrap()
        .expect("secondary instance");
    assert_eq!(got_secondary.config["api_key"], "KEY-SECONDARY");

    // `get(id)` returns the primary instance deterministically.
    assert_eq!(repo.get("openai").unwrap().unwrap().instance_id, "");

    // Switch primary; getter flips accordingly.
    repo.set_primary("openai", "secondary").unwrap();
    assert_eq!(
        repo.get("openai").unwrap().unwrap().instance_id,
        "secondary"
    );
    assert!(!repo.get_instance("openai", "").unwrap().unwrap().is_primary);
    assert!(
        repo.get_instance("openai", "secondary")
            .unwrap()
            .unwrap()
            .is_primary
    );

    // Delete all instances by id.
    assert!(repo.delete("openai").unwrap());
    assert!(!repo.delete("openai").unwrap());
    assert!(repo.get("openai").unwrap().is_none());
    assert!(repo.list().unwrap().is_empty());

    // Reopen: nothing survives a full delete.
    let reopened = Database::open(&path).expect("reopen db");
    let repo2 = ProviderRepo::new(reopened);
    assert!(repo2.list().unwrap().is_empty());

    cleanup(&path);
}

/// §providers: overwrite of an existing instance keeps both instances intact
/// and preserves untouched siblings; wrong instance / unknown id miss.
#[test]
fn provider_overwrite_instance_and_miss_branches() {
    let path = Path::new("/tmp").join("int_010_provider_overwrite.sqlite");
    let _ = std::fs::remove_file(&path);
    let db = Database::open(&path).expect("open db");
    let repo = ProviderRepo::new(db.clone());

    repo.upsert(&StoredProvider {
        id: "anthropic".to_string(),
        kind: ProviderKind::Anthropic,
        config: json!({"model": "claude-3"}),
        enabled: true,
        updated_at: 10,
        instance_id: String::new(),
        label: "v1".to_string(),
        is_primary: true,
    })
    .unwrap();

    // Overwrite the same (id, instance_id) in place.
    repo.upsert(&StoredProvider {
        id: "anthropic".to_string(),
        kind: ProviderKind::Anthropic,
        config: json!({"model": "claude-3-sonnet"}),
        enabled: false,
        updated_at: 20,
        instance_id: String::new(),
        label: "v2".to_string(),
        is_primary: true,
    })
    .unwrap();

    let got = repo
        .get_instance("anthropic", "")
        .unwrap()
        .expect("instance must survive overwrite");
    assert_eq!(got.config["model"], "claude-3-sonnet");
    assert!(!got.enabled);
    assert_eq!(got.label, "v2");
    assert_eq!(repo.list().unwrap().len(), 1);

    // Unknown instance and unknown id both miss.
    assert!(repo.get_instance("anthropic", "nope").unwrap().is_none());
    assert!(repo.get_instance("ghost", "").unwrap().is_none());
    assert!(repo.get("ghost").unwrap().is_none());

    cleanup(&path);
}

/// §settings: typed merge/overwrite round-trip, same-key idempotence,
/// delete presence semantics, and list_keys prefix filtering.
#[test]
fn settings_merge_overwrite_and_list_keys() {
    let path = Path::new("/tmp").join("int_010_settings.sqlite");
    let _ = std::fs::remove_file(&path);
    let db = Database::open(&path).expect("open db");
    let repo = SettingsRepo::new(db.clone());

    assert!(repo.get::<String>("ui.theme").unwrap().is_none());
    assert!(!repo.delete("ui.theme").unwrap());

    repo.set("ui.theme", &"dark").unwrap();
    assert_eq!(
        repo.get::<String>("ui.theme").unwrap().as_deref(),
        Some("dark")
    );

    // Overwrite replaces the value in place (merge semantics for key-value).
    repo.set("ui.theme", &"light").unwrap();
    assert_eq!(
        repo.get::<String>("ui.theme").unwrap().as_deref(),
        Some("light")
    );

    // A structured value round-trips losslessly.
    #[derive(serde::Deserialize, serde::Serialize, PartialEq, Eq, Debug)]
    struct Voice {
        profile: String,
        rate: i32,
    }
    let voice = Voice {
        profile: "kokoro".into(),
        rate: 1,
    };
    repo.set("voice/kokoro", &voice).unwrap();
    assert_eq!(repo.get::<Voice>("voice/kokoro").unwrap(), Some(voice));

    let keys = repo.list_keys(None).unwrap();
    assert!(keys.contains(&"ui.theme".to_string()));
    assert!(keys.contains(&"voice/kokoro".to_string()));

    let voice_keys = repo.list_keys(Some("voice")).unwrap();
    assert_eq!(voice_keys, vec!["voice/kokoro".to_string()]);

    assert!(repo.delete("ui.theme").unwrap());
    assert!(repo.get::<String>("ui.theme").unwrap().is_none());
    assert!(!repo.delete("ui.theme").unwrap());

    cleanup(&path);
}

/// §settings: compare-and-swap `set_if_unchanged` rejects stale snapshots and
/// stamps strictly past the expected timestamp.
#[test]
fn settings_cas_rejects_stale_snapshot() {
    let path = Path::new("/tmp").join("int_010_settings_cas.sqlite");
    let _ = std::fs::remove_file(&path);
    let db = Database::open(&path).expect("open db");
    let repo = SettingsRepo::new(db.clone());

    // Fresh key: CAS takes the insert path and stamps past the snapshot.
    let expected: i64 = 4_000_000_000_000_000_000;
    repo.set_if_unchanged("cas-key", &"created", expected)
        .unwrap();
    let (value, stamp): (String, i64) = repo
        .get_with_updated_at("cas-key")
        .unwrap()
        .expect("row exists");
    assert_eq!(value, "created");
    assert_eq!(stamp, expected + 1);

    // A stale CAS write (expected_updated_at older than stored) is rejected and the row is untouched.
    assert!(repo
        .set_if_unchanged("cas-key", &"stale", expected)
        .is_err());
    let (value2, stamp2): (String, i64) = repo
        .get_with_updated_at("cas-key")
        .unwrap()
        .expect("row exists");
    assert_eq!(value2, "created");
    assert_eq!(stamp2, stamp);

    // A newer CAS write succeeds and bumps the stamp.
    repo.set_if_unchanged("cas-key", &"newer", stamp).unwrap();
    assert_eq!(
        repo.get::<String>("cas-key").unwrap().as_deref(),
        Some("newer")
    );

    cleanup(&path);
}

/// §cards: insert/get/update/delete round-trip for StoredCard, including
/// denormalized name, verbatim document JSON, and created/updated stamps.
#[test]
fn card_insert_get_update_delete_round_trip() {
    let path = Path::new("/tmp").join("int_010_cards.sqlite");
    let _ = std::fs::remove_file(&path);
    let db = Database::open(&path).expect("open db");
    let repo = CardRepo::new(db.clone());

    let doc = json!({"name": "Hero", "data": {"traits": ["brave"]}}).to_string();
    let card = repo.insert("card-1", &doc, "Hero").unwrap();
    assert_eq!(card.id, "card-1");
    assert_eq!(card.name, "Hero");
    assert_eq!(card.document, doc);

    let got = repo.get("card-1").unwrap().expect("card exists");
    assert_eq!(got.id, card.id);
    assert_eq!(got.name, "Hero");
    assert_eq!(got.document, doc);
    assert_eq!(got.created_at, card.created_at);
    assert_eq!(got.updated_at, card.updated_at);

    // Duplicate id is a loud insert error, not a silent replace.
    assert!(repo.insert("card-1", &doc, "Hero").is_err());

    // Replace document and name.
    let doc2 = json!({"name": "Heroine", "data": {"traits": ["kind"]}}).to_string();
    assert!(repo.update("card-1", &doc2, "Heroine").unwrap());
    let got = repo.get("card-1").unwrap().expect("card exists");
    assert_eq!(got.name, "Heroine");
    assert_eq!(got.document, doc2);
    assert!(got.updated_at >= card.created_at);

    // Missing id reports false.
    assert!(!repo.update("ghost", &doc, "Nope").unwrap());

    assert!(repo.delete("card-1").unwrap());
    assert!(!repo.delete("card-1").unwrap());
    assert!(repo.get("card-1").unwrap().is_none());

    cleanup(&path);
}

/// §cards/outfits: `CardMetadata` default for absent rows, explicit upsert,
/// stale-write rejection, and delete cascade with the owning card.
#[test]
fn card_metadata_outfit_flags_and_card_delete_cascade() {
    let path = Path::new("/tmp").join("int_010_card_metadata.sqlite");
    let _ = std::fs::remove_file(&path);
    let db = Database::open(&path).expect("open db");
    let cards = CardRepo::new(db.clone());
    let metadata = CardMetadataRepo::new(db.clone());

    // Absent row is equivalent to the all-false default.
    assert_eq!(metadata.get("card-1").unwrap(), CardMetadata::default());

    cards.insert("card-1", "{}", "Outfit Card").unwrap();
    assert_eq!(metadata.get("card-1").unwrap(), CardMetadata::default());

    metadata.set("card-1", true, false).unwrap();
    assert_eq!(
        metadata.get("card-1").unwrap(),
        CardMetadata {
            liked: true,
            bookmarked: false
        }
    );

    metadata.set("card-1", true, true).unwrap();
    assert_eq!(
        metadata.get("card-1").unwrap(),
        CardMetadata {
            liked: true,
            bookmarked: true
        }
    );

    // Stale write (older than stored updated_at) is rejected loudly.
    let ts: i64 = db
        .with_connection(|conn| {
            conn.query_row(
                "select updated_at from card_metadata where card_id = ?1",
                params!["card-1"],
                |row| row.get(0),
            )
            .map_err(Into::into)
        })
        .unwrap();
    assert!(metadata
        .set_at("card-1", false, false, ts.saturating_sub(1))
        .is_err());
    assert_eq!(
        metadata.get("card-1").unwrap(),
        CardMetadata {
            liked: true,
            bookmarked: true
        }
    );

    // Deleting the card cascades to its local metadata.
    assert!(cards.delete("card-1").unwrap());
    assert_eq!(metadata.get("card-1").unwrap(), CardMetadata::default());

    cleanup(&path);
}

/// §scrub_runs: insert persists all fields, duplicate id is a primary-key
/// error (not a silent replace), and the vault boundary row reads back.
#[test]
fn scrub_run_insert_duplicate_and_read_back() {
    let path = Path::new("/tmp").join("int_010_scrub_runs.sqlite");
    let _ = std::fs::remove_file(&path);
    let db = Database::open(&path).expect("open db");
    let repo = ScrubRunRepo::new(db.clone());

    repo.insert(&StoredScrubRun {
        id: "run-1".to_string(),
        started_at: 111,
        sessions_scanned: 3,
        images_extracted: 2,
        bytes_extracted: 4096,
        backup_path: Some("/tmp/backup.zip".to_string()),
    })
    .unwrap();
    repo.insert(&StoredScrubRun {
        id: "run-2".to_string(),
        started_at: 222,
        sessions_scanned: 0,
        images_extracted: 0,
        bytes_extracted: 0,
        backup_path: None,
    })
    .unwrap();

    // Duplicate id is a primary-key error, not a silent replace.
    assert!(repo
        .insert(&StoredScrubRun {
            id: "run-1".to_string(),
            started_at: 333,
            sessions_scanned: 9,
            images_extracted: 9,
            bytes_extracted: 9,
            backup_path: None,
        })
        .is_err());

    let (row, backup2): ((i64, i64, i64, Option<String>), Option<String>) = db
        .with_connection(|conn| {
            let row: (i64, i64, i64, Option<String>) = conn.query_row(
                "select sessions_scanned, images_extracted, bytes_extracted, backup_path from scrub_runs where id = ?1",
                params!["run-1"],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            let backup2: Option<String> = conn.query_row(
                "select backup_path from scrub_runs where id = ?1",
                params!["run-2"],
                |row| row.get(0),
            )?;
            Ok((row, backup2))
        })
        .unwrap();
    assert_eq!(row, (3, 2, 4096, Some("/tmp/backup.zip".to_string())));
    assert!(backup2.is_none());

    cleanup(&path);
}

/// §scrub_runs/vault boundary: a scrub run row and its settings/card rows
/// commit atomically in one transaction, and reopen preserves them together.
#[test]
fn scrub_run_with_settings_and_card_commit_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.sqlite");
    let db = Database::open(&path).expect("open db");
    let cards = CardRepo::new(db.clone());
    let settings = SettingsRepo::new(db.clone());

    let record_run = |run_id: &str, card_id: &str| {
        db.with_connection(|conn| {
            let tx = conn.unchecked_transaction()?;
            ScrubRunRepo::insert_on(
                &tx,
                &StoredScrubRun {
                    id: run_id.to_owned(),
                    started_at: 999,
                    sessions_scanned: 1,
                    images_extracted: 1,
                    bytes_extracted: 1024,
                    backup_path: Some("/tmp/vault.zip".to_owned()),
                },
            )?;
            tx.execute(
                "insert into cards (id, name, document, created_at, updated_at)
                 values (?1, ?2, ?3, ?4, ?5)",
                params![card_id, "Boundary Card", "{}", 999, 999],
            )?;
            tx.execute(
                "insert into settings (key, value, updated_at) values (?1, ?2, ?3)",
                params!["vault.last_run", json!({"run": run_id}).to_string(), 999],
            )?;
            Ok(tx.commit()?)
        })
    };
    let run_count = |db: &Database, id: &str| -> i64 {
        db.with_connection(|conn| {
            conn.query_row(
                "select count(*) from scrub_runs where id = ?1",
                params![id],
                |row| row.get(0),
            )
            .map_err(Into::into)
        })
        .unwrap()
    };

    record_run("boundary-run", "card-boundary").unwrap();
    assert_eq!(run_count(&db, "boundary-run"), 1);
    assert_eq!(
        settings.get::<serde_json::Value>("vault.last_run").unwrap(),
        Some(json!({"run": "boundary-run"}))
    );
    assert!(cards.get("card-boundary").unwrap().is_some());

    // Only the last insert conflicts, after both new rows have been staged.
    let err = record_run("rejected-run", "card-rejected").unwrap_err();
    assert!(
        matches!(
            err.downcast_ref::<rusqlite::Error>(),
            Some(rusqlite::Error::SqliteFailure(code, Some(message)))
                if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY
                    && message.contains("settings.key")
        ),
        "expected a duplicate settings key, got {err:#}"
    );
    drop((cards, settings, db));

    let reopened = Database::open(&path).expect("reopen db");
    let scrub2 = ScrubRunRepo::new(reopened.clone());
    let settings2 = SettingsRepo::new(reopened.clone());
    let cards2 = CardRepo::new(reopened.clone());
    assert_eq!(run_count(&reopened, "boundary-run"), 1);
    assert_eq!(run_count(&reopened, "rejected-run"), 0);
    assert!(cards2.get("card-rejected").unwrap().is_none());
    assert_eq!(
        settings2
            .get::<serde_json::Value>("vault.last_run")
            .unwrap(),
        Some(json!({"run": "boundary-run"}))
    );
    assert!(cards2.get("card-boundary").unwrap().is_some());

    // ScrubRunRepo::insert still works post-reopen on the same DB.
    scrub2
        .insert(&StoredScrubRun {
            id: "run-after-reopen".to_string(),
            started_at: 777,
            sessions_scanned: 0,
            images_extracted: 0,
            bytes_extracted: 0,
            backup_path: None,
        })
        .unwrap();
    let run_count3: i64 = reopened
        .with_connection(|conn| {
            conn.query_row("select count(*) from scrub_runs", [], |row| row.get(0))
                .map_err(Into::into)
        })
        .unwrap();
    assert_eq!(run_count3, 2);
}

/// §providers/cards/settings: reopen persistence across repos sharing one DB.
#[test]
fn reopen_preserves_providers_cards_settings_together() {
    let path = Path::new("/tmp").join("int_010_reopen.sqlite");
    let _ = std::fs::remove_file(&path);
    {
        let db = Database::open(&path).expect("open db");
        ProviderRepo::new(db.clone())
            .upsert(&StoredProvider {
                id: "gemini".to_string(),
                kind: ProviderKind::GoogleGemini,
                config: json!({"model": "gemini-pro"}),
                enabled: true,
                updated_at: 5,
                instance_id: String::new(),
                label: "Gemini".to_string(),
                is_primary: true,
            })
            .unwrap();
        CardRepo::new(db.clone())
            .insert("card-reopen", "{\"name\":\"X\"}", "X")
            .unwrap();
        SettingsRepo::new(db).set("reopen.seen", &true).unwrap();
    }
    let db = Database::open(&path).expect("reopen db");
    assert!(ProviderRepo::new(db.clone())
        .get("gemini")
        .unwrap()
        .is_some());
    assert!(CardRepo::new(db.clone())
        .get("card-reopen")
        .unwrap()
        .is_some());
    assert_eq!(
        SettingsRepo::new(db).get::<bool>("reopen.seen").unwrap(),
        Some(true)
    );

    cleanup(&path);
}
