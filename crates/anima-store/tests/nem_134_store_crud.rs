//! Deterministic integration tests for SQLite store CRUD, upsert idempotence,
//! and cascade/scope invariants in `crates/anima-store`.
//!
//! Uses only the exact public exports: `Database`, every `*Repo`, every
//! `Stored*` row type, `ProviderKind`, `JournalScope`, `SummaryScope`, and
//! `retag_universe`. Each test opens a fresh unique `/tmp` SQLite DB so tests
//! are independent and order-independent.

use std::path::Path;

use anima_store::{
    params, retag_universe, CardMetadata, CardMetadataRepo, CardRepo, Database, EchoChipRepo,
    JournalRepo, JournalScope, MessageRepo, ProviderRepo, RetaggedArtifacts, SessionRepo,
    SettingsRepo, StoredCard, StoredEchoChip, StoredMessage, StoredSummary, SummaryRepo,
    SummaryScope,
};

fn db_in_tmp(name: &str) -> Database {
    let path = Path::new("/tmp").join(format!("nem_134_{name}.sqlite"));
    // Remove any stale file from a previous interrupted run so each test
    // starts from a clean, unique database.
    let _ = std::fs::remove_file(&path);
    Database::open(&path).expect("open db")
}

/// 5–6 / §settings: upsert + get round-trips typed JSON, idempotent same-key
/// writes, delete returns presence, and list_keys exposes the written key.
#[test]
fn settings_upsert_get_and_delete() {
    let db = db_in_tmp("settings");
    let repo = SettingsRepo::new(db.clone());

    assert!(repo.get::<String>("ui.theme").unwrap().is_none());
    assert!(!repo.delete("ui.theme").unwrap());

    repo.set("ui.theme", &"dark").unwrap();
    assert_eq!(
        repo.get::<String>("ui.theme").unwrap().as_deref(),
        Some("dark")
    );

    // Idempotent upsert replaces the value in place.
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

    assert!(repo.delete("ui.theme").unwrap());
    assert!(repo.get::<String>("ui.theme").unwrap().is_none());
    assert!(!repo.delete("ui.theme").unwrap());

    let keys = repo.list_keys(Some("voice")).unwrap();
    assert_eq!(keys, vec!["voice/kokoro".to_string()]);
}

/// 5–6 / §session+message ordering: messages insert oldest-first for a
/// session, touch the session's updated_at, and deleting the session cascades
/// to its messages.
#[test]
fn session_message_ordering_and_cascade() {
    let db = db_in_tmp("sessions");
    let sessions = SessionRepo::new(db.clone());
    let messages = MessageRepo::new(db.clone());

    let _s1 = sessions.create("s1", "First").unwrap();
    let _s2 = sessions.create("s2", "Second").unwrap();

    let base = _s1.created_at;
    let msg = |id: &str, session_id: &str, offset: i64| StoredMessage {
        id: id.to_string(),
        session_id: session_id.to_string(),
        role: "user".into(),
        content: format!("body {id}"),
        created_at: base + offset,
        metadata: serde_json::json!({}),
    };
    // Insert out of timestamp order; reads must be oldest-first.
    messages.insert(&msg("m-late", "s1", 100)).unwrap();
    messages.insert(&msg("m-early", "s1", 0)).unwrap();
    messages.insert(&msg("m-mid", "s1", 50)).unwrap();
    messages.insert(&msg("m-other", "s2", 0)).unwrap();

    let listed = messages.list("s1").unwrap();
    assert_eq!(
        listed.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["m-early", "m-mid", "m-late"]
    );

    // Inserting a message bumps the session's updated_at.
    let touched = sessions.get("s1").unwrap().unwrap();
    assert!(touched.updated_at >= base + 100);
    let before = touched.updated_at;
    messages.insert(&msg("m-new", "s1", before + 1)).unwrap();
    assert!(sessions.get("s1").unwrap().unwrap().updated_at > before);

    // Cascade: deleting a session removes its messages; the sibling session
    // and its messages survive.
    assert!(sessions.delete("s1").unwrap());
    assert!(sessions.get("s1").unwrap().is_none());
    assert!(messages.list("s1").unwrap().is_empty());
    assert!(messages.get("m-early").unwrap().is_none());
    assert!(sessions.get("s2").unwrap().is_some());
    assert_eq!(messages.list("s2").unwrap().len(), 1);
}

/// 5–6 / §card CRUD: insert/get/update/delete round-trip the verbatim
/// document; deleting a card cascades to its local metadata.
#[test]
fn card_crud_and_metadata_cascade() {
    let db = db_in_tmp("cards");
    let cards = CardRepo::new(db.clone());
    let card_meta = CardMetadataRepo::new(db.clone());

    let doc = r#"{"spec":"chara_card_v2","data":{"name":"Lain","age":17}}"#;
    assert!(cards.get("c1").unwrap().is_none());
    assert!(!cards.delete("c1").unwrap());

    let card = cards.insert("c1", doc, "Lain").unwrap();
    assert_eq!(card.id, "c1");
    assert_eq!(card.name, "Lain");
    assert_eq!(card.document, doc);
    assert_eq!(card.created_at, card.updated_at);

    let got = cards.get("c1").unwrap().unwrap();
    assert_eq!(got.document, doc);
    assert_eq!(got.name, "Lain");

    // Update replaces document and name and strictly advances updated_at.
    assert!(cards.update("c1", "new doc", "Lain (2)").unwrap());
    let got = cards.get("c1").unwrap().unwrap();
    assert_eq!(got.document, "new doc");
    assert_eq!(got.name, "Lain (2)");
    assert!(got.updated_at > card.updated_at);

    // Upserting metadata then deleting the card cascades to metadata.
    card_meta.set("c1", true, false).unwrap();
    assert_eq!(
        card_meta.get("c1").unwrap(),
        CardMetadata {
            liked: true,
            bookmarked: false
        }
    );
    assert!(cards.delete("c1").unwrap());
    assert!(cards.get("c1").unwrap().is_none());
    assert_eq!(
        card_meta.get("c1").unwrap(),
        CardMetadata::default(),
        "card metadata must cascade with the card"
    );

    // Re-insert after delete is allowed (no orphan left behind).
    let card2 = cards.insert("c1", doc, "Lain").unwrap();
    assert_eq!(card2.document, doc);
    assert!(card2.updated_at > card.updated_at);
    cards.delete("c1").unwrap();
}

/// 5–6 / §journal kind whitelist: the store rejects a kind outside
/// `note | dream | milestone | summary`, so the wire strings cannot drift
/// into a silently stored typo.
#[test]
fn journal_append_rejects_kinds_outside_the_whitelist() {
    let db = db_in_tmp("journal_kind");
    let journal = JournalRepo::new(db);

    for kind in ["note", "dream", "milestone", "summary"] {
        journal
            .append(kind, "whitelisted kind", None)
            .unwrap_or_else(|err| panic!("kind {kind:?} must be accepted: {err:#}"));
    }
    assert_eq!(journal.count().unwrap(), 4);

    let err = journal
        .append("notes", "typoed kind", None)
        .expect_err("unknown kind must be rejected");
    assert!(
        format!("{err:#}").contains("invalid journal entry kind"),
        "unexpected: {err:#}"
    );
    assert_eq!(
        journal.count().unwrap(),
        4,
        "rejected append writes nothing"
    );
}

/// 5–6 / §journal/STMM/echo scoping: scoped rows round-trip their scope,
/// NULL/global rows match every summary scope, journal exact-match excludes
/// NULLs, echo chips follow R-047 visibility, and retag_universe moves only
/// matching universe rows across all three tables idempotently.
#[test]
fn journal_stmm_echo_scoping_and_retag() {
    let db = db_in_tmp("scoping");
    let journal = JournalRepo::new(db.clone());
    let summaries = SummaryRepo::new(db.clone());
    let echoes = EchoChipRepo::new(db.clone());

    let global_entry = journal.append("note", "global entry", None).unwrap();
    let scoped_entry = journal
        .append_scoped(
            "note",
            "hero u1",
            None,
            &JournalScope {
                character_id: Some("hero".into()),
                universe_id: Some("u1".into()),
            },
        )
        .unwrap();

    // Journal exact-match: a `Some` filter excludes NULL-scoped rows.
    let all = journal.search_scoped(&JournalScope::all(), 10).unwrap();
    let all_ids: Vec<String> = all.iter().map(|e| e.id.clone()).collect();
    assert!(all_ids.contains(&global_entry));
    assert!(all_ids.contains(&scoped_entry));
    let hero = journal
        .search_scoped(
            &JournalScope {
                character_id: Some("hero".into()),
                universe_id: Some("u1".into()),
            },
            10,
        )
        .unwrap();
    let hero_ids: Vec<String> = hero.iter().map(|e| e.id.clone()).collect();
    assert_eq!(hero_ids, vec![scoped_entry]);
    let ghost = journal
        .search_scoped(
            &JournalScope {
                character_id: Some("ghost".into()),
                universe_id: None,
            },
            10,
        )
        .unwrap();
    assert!(ghost.is_empty());

    // Summary scope: NULL rows match every scope; scoped rows match only theirs.
    summaries
        .insert(&StoredSummary {
            id: "sum-global".into(),
            day: "2026-11-10".into(),
            content: "global".into(),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: 1,
            character_id: None,
            universe_id: None,
        })
        .unwrap();
    summaries
        .insert(&StoredSummary {
            id: "sum-hero".into(),
            day: "2026-11-10".into(),
            content: "hero".into(),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: 2,
            character_id: Some("hero".into()),
            universe_id: Some("u1".into()),
        })
        .unwrap();

    let hero_u1 = SummaryScope {
        character_id: Some("hero".into()),
        universe_id: Some("u1".into()),
    };
    let rows = summaries.list_recent_scoped(10, &hero_u1).unwrap();
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, vec!["sum-hero", "sum-global"]);

    let villain_u1 = SummaryScope {
        character_id: Some("villain".into()),
        universe_id: Some("u1".into()),
    };
    let rows = summaries.list_recent_scoped(10, &villain_u1).unwrap();
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, vec!["sum-global"]);

    // Echo chips: insert_chip with a NULL scope stores a global chip;
    // insert_chip carries scope otherwise.
    let chip_plain = StoredEchoChip {
        id: "chip-plain".into(),
        character_id: "hero".into(),
        universe_id: None,
        chip_json: "{}".into(),
        created_at: 5,
    };
    echoes.insert_chip(&chip_plain).unwrap();
    let chip_u1 = StoredEchoChip {
        id: "chip-u1".into(),
        character_id: "hero".into(),
        universe_id: Some("u1".into()),
        chip_json: "{\"u1\": true}".into(),
        created_at: 10,
    };
    let chip_u2 = StoredEchoChip {
        id: "chip-u2".into(),
        character_id: "hero".into(),
        universe_id: Some("u2".into()),
        chip_json: "{\"u2\": true}".into(),
        created_at: 20,
    };
    echoes.insert_chip(&chip_u1).unwrap();
    echoes.insert_chip(&chip_u2).unwrap();

    let u1_visible = echoes.list_by_character_scoped("hero", Some("u1")).unwrap();
    let u1_ids: Vec<&str> = u1_visible.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(u1_ids, vec!["chip-u1", "chip-plain"]);

    let all_hero = echoes.list_by_character("hero").unwrap();
    let all_hero_ids: Vec<&str> = all_hero.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(all_hero_ids, vec!["chip-u2", "chip-u1", "chip-plain"]);

    // retag_universe moves only matching rows across all three tables.
    journal
        .append_scoped(
            "note",
            "to retag",
            None,
            &JournalScope {
                character_id: Some("hero".into()),
                universe_id: Some("u-old".into()),
            },
        )
        .unwrap();
    summaries
        .insert(&StoredSummary {
            id: "sum-old".into(),
            day: "2026-11-10".into(),
            content: "old".into(),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: 3,
            character_id: Some("hero".into()),
            universe_id: Some("u-old".into()),
        })
        .unwrap();
    let chip_old = StoredEchoChip {
        id: "chip-old".into(),
        character_id: "hero".into(),
        universe_id: Some("u-old".into()),
        chip_json: "{}".into(),
        created_at: 4,
    };
    echoes.insert_chip(&chip_old).unwrap();

    let counts = db
        .with_connection(|conn| retag_universe(conn, "u-old", "u-new"))
        .unwrap();
    assert_eq!(
        counts,
        RetaggedArtifacts {
            journal_entries: 1,
            summaries: 1,
            echo_chips: 1,
        }
    );

    let retagged = journal
        .search_scoped(
            &JournalScope {
                character_id: Some("hero".into()),
                universe_id: Some("u-new".into()),
            },
            10,
        )
        .unwrap();
    assert_eq!(
        retagged
            .iter()
            .map(|e| e.content.as_str())
            .collect::<Vec<_>>(),
        vec!["to retag"]
    );
    assert_eq!(
        retagged[0].updated_at, retagged[0].created_at,
        "retag preserves append-only timestamps"
    );

    let sum = summaries
        .list_recent_scoped(
            10,
            &SummaryScope {
                character_id: Some("hero".into()),
                universe_id: Some("u-new".into()),
            },
        )
        .unwrap();
    assert_eq!(
        sum.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        vec!["sum-old", "sum-global"]
    );

    let chip = echoes
        .list_by_character_scoped("hero", Some("u-new"))
        .unwrap();
    assert_eq!(
        chip.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        vec!["chip-plain", "chip-old"]
    );

    // Idempotent re-run: matches nothing and returns zeros.
    let again = db
        .with_connection(|conn| retag_universe(conn, "u-old", "u-new"))
        .unwrap();
    assert_eq!(again, RetaggedArtifacts::default());
}

/// 5–6 / §nonexistent-ID delete/get: every repo reports absent for unknown
/// ids and delete returns false without creating rows; querying a provider
/// instance that does not exist returns None.
#[test]
fn nonexistent_id_delete_and_get_behavior() {
    let db = db_in_tmp("nonexistent");
    let settings = SettingsRepo::new(db.clone());
    let sessions = SessionRepo::new(db.clone());
    let messages = MessageRepo::new(db.clone());
    let summaries = SummaryRepo::new(db.clone());
    let journal = JournalRepo::new(db.clone());
    let echoes = EchoChipRepo::new(db.clone());
    let cards = CardRepo::new(db.clone());
    let providers = ProviderRepo::new(db.clone());

    assert!(settings.get::<String>("nope").unwrap().is_none());
    assert!(!settings.delete("nope").unwrap());

    assert!(sessions.get("no-session").unwrap().is_none());
    assert!(!sessions.delete("no-session").unwrap());

    assert!(messages.get("no-msg").unwrap().is_none());
    assert!(!messages.delete("no-msg").unwrap());

    assert!(summaries.list_by_day("no-day").unwrap().is_empty());
    assert!(!summaries.delete("no-summary").unwrap());

    assert!(!journal
        .search_scoped(&JournalScope::all(), 1)
        .unwrap()
        .iter()
        .any(|e| e.id == "no-entry"));
    assert!(!journal.delete("no-entry").unwrap());

    assert!(!echoes.delete("no-chip").unwrap());

    assert!(cards.get("no-card").unwrap().is_none());
    assert!(!cards.delete("no-card").unwrap());

    assert!(providers.get("no-provider").unwrap().is_none());
    assert!(providers
        .get_instance("no-provider", "no-instance")
        .unwrap()
        .is_none());
    assert!(!providers.delete("no-provider").unwrap());
    assert!(!providers
        .delete_instance("no-provider", "no-instance")
        .unwrap());
}

/// 5–6 / §atomic transaction: `create_card_and_set_setting` commits both rows
/// or neither, and the settings upsert's `updated_at` guard rolls back the
/// card when a newer value already exists.
#[test]
fn create_card_and_set_setting_is_atomic() {
    let db = db_in_tmp("atomic");
    let card = db
        .create_card_and_set_setting(
            "starter",
            r#"{"spec":"chara_card_v2","data":{"name":"Aria"}}"#,
            "Aria",
            "onboarding/completed",
            r#"{"value": true}"#,
        )
        .unwrap();
    assert_eq!(card.id, "starter");
    assert_eq!(cards_row(&db, "starter").name, "Aria");
    let value: serde_json::Value = SettingsRepo::new(db.clone())
        .get("onboarding/completed")
        .unwrap()
        .expect("setting persisted");
    assert_eq!(value["value"], true);

    // A newer `updated_at` already stored aborts the pair: card does not
    // survive a rejected settings write.
    let ts = card.updated_at + 10_000;
    db.with_connection(|conn| {
        conn.execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, ?3)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at
             where excluded.updated_at >= settings.updated_at",
            params!["onboarding/completed", r#"{"value": false}"#, ts],
        )?;
        Ok(())
    })
    .unwrap();

    let result = db.create_card_and_set_setting(
        "starter-2",
        r#"{"spec":"chara_card_v2"}"#,
        "Aria 2",
        "onboarding/completed",
        r#"{"value": true}"#,
    );
    assert!(result.is_err());
    assert!(
        CardRepo::new(db.clone())
            .get("starter-2")
            .unwrap()
            .is_none(),
        "card must roll back with the aborted settings write"
    );
}

fn cards_row(db: &Database, id: &str) -> StoredCard {
    CardRepo::new(db.clone())
        .get(id)
        .unwrap()
        .unwrap_or_else(|| panic!("card {id} should exist"))
}
