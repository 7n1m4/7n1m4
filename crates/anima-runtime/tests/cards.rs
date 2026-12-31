// SPDX-License-Identifier: MIT
//! Card behavior through the real, profile-scoped runtime and SQLite store.

use anima_core::cards::{
    AiriCompactionStrategy, AiriJournalingThreshold, CardSpec, WrappedCard, CARD_IMPORT_MAX_BYTES,
};
use anima_core::settings::CardsSettings;
use anima_runtime::cards::{
    card_form_system_prompt, parse_document, CardError, CardFlag, CardFormEdits, CardImport,
    CardImportOutcome,
};
use anima_runtime::{AppEvent, ProfilePaths, Runtime, RuntimeError};
use anima_store::{CardMetadata, CardRepo, Database};
use base64::Engine;
use serde_json::{json, Value};

fn paths(dir: &tempfile::TempDir) -> ProfilePaths {
    ProfilePaths::preview(dir.path()).unwrap()
}

fn v2(name: &str) -> String {
    json!({"spec": "chara_card_v2", "data": {"name": name}}).to_string()
}

fn lain() -> String {
    json!({
        "spec": "chara_card_v2",
        "data": {
            "name": "Lain",
            "description": "wired",
            "extensions": {"airi": {"cognition": {"enabled": true}}},
            "x_vendor_probe": {"nested": [1, 2, 3]}
        }
    })
    .to_string()
}

fn fixture(paths: &ProfilePaths, sql: &str) {
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    db.with_connection(|conn| {
        conn.execute_batch(sql)?;
        Ok(())
    })
    .unwrap();
}

async fn activate(runtime: &Runtime, id: &str) {
    let id = id.to_owned();
    runtime
        .handle()
        .update::<CardsSettings>(move |s| s.active_card_id = id)
        .await
        .unwrap();
}

fn assert_store_failure(error: CardError) {
    assert!(matches!(error, CardError::Runtime(RuntimeError::Store)));
    let message = format!("{error:?}: {error}");
    assert!(!message.contains("PRIVATE-SQL-DETAIL"));
}

#[tokio::test]
async fn full_documents_remain_available_after_restart_without_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let document = lain();
    let created = handle.create_card("Lain", document.clone()).await.unwrap();
    assert_eq!(
        handle.cards().await.unwrap(),
        std::slice::from_ref(&created)
    );
    let aria_document = json!({
        "spec": "chara_card_v2",
        "data": {
            "name": "Aria", "description": "test",
            "extensions": {"airi": {"model": "vrm"}},
            "x_unknown": 42
        }
    })
    .to_string();
    let aria = handle
        .create_card("Aria", aria_document.clone())
        .await
        .unwrap();
    handle
        .set_card_metadata(
            "metadata-only",
            CardMetadata {
                liked: true,
                bookmarked: true,
            },
        )
        .await
        .unwrap();

    assert!(!created.id.is_empty());
    assert_ne!(created.id, aria.id);
    assert_eq!(created.name, "Lain");
    assert_eq!(
        handle.card(&created.id).await.unwrap(),
        Some(created.clone())
    );
    let listed = handle.cards().await.unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.contains(&created));
    assert!(listed.contains(&aria));
    assert_eq!(created.document, document);
    let typed = handle.card_document(&created.id).await.unwrap().unwrap();
    assert_eq!(typed.spec, CardSpec::V2);
    assert_eq!(typed.data.extra["x_vendor_probe"]["nested"][2], 3);
    let aria_typed = handle.card_document(&aria.id).await.unwrap().unwrap();
    assert_eq!(
        aria_typed.data.extensions.airi.unwrap().extra["model"],
        "vrm"
    );
    assert_eq!(aria_typed.data.extra["x_unknown"], 42);
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let listed = handle.cards().await.unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.contains(&created));
    assert!(listed.contains(&aria));
    assert_eq!(handle.export_card(&created.id).await.unwrap(), document);
    assert_eq!(handle.export_card(&aria.id).await.unwrap(), aria_document);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_unanswered_card_export_cannot_replace_a_file_after_profile_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let card = handle.create_card("Lain", lain()).await.unwrap();
    let pending = handle.prepare_card_export(&card.id).await.unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = Runtime::open(paths).unwrap();
    let destination = dir.path().join("existing.json");
    std::fs::write(&destination, b"keep this file").unwrap();
    assert!(matches!(
        pending.save(destination.clone()).await,
        Err(anima_runtime::transfer::TransferError::Runtime(
            RuntimeError::Closed
        ))
    ));
    assert_eq!(std::fs::read(destination).unwrap(), b"keep this file");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn raw_edits_preserve_identity_greetings_and_vendor_extensions_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let source = r#"{
        "spec": "chara_card_v3", "spec_version": "3.0", "name": "Vendor root",
        "unknownTopLevelKey": {"keep": [null, "雪", 42], "exportId": 18446744073709551617},
        "data": {
            "name": "Card One", "description": "before",
            "system\u0050rompt": "old prompt", "system_prompt": "inactive prompt",
            "first_mes": "old first greeting",
            "alternate_greetings": ["second greeting", "third greeting", "", "   "],
            "greetings": ["old first", "second gre\u0065ting", "third greeting", {"id": 28446744073709551618}],
            "extensions": {
                "vendor": {"origin": "upstream-tool", "nested": {"flags": ["keep", "exact"]}},
                "airi": {"generation": {
                    "known": {"maxTokens": 256, "temperature": 0.9,
                              "vendorSampler": {"keep": true, "id": 38446744073709551619}},
                    "compaction": {"strategy": "winnow", "vendorWindow": 7, "id": 48446744073709551620}
                }}
            }
        }
    }"#;
    let original: Value = serde_json::from_str(source).unwrap();
    let created = handle
        .create_card("Card One", source.to_owned())
        .await
        .unwrap();
    let other = handle.create_card("Other", v2("Other")).await.unwrap();
    let raw = created
        .document
        .replace("old first greeting", "new first greeting");
    let edited = CardFormEdits {
        name: Some("Iris"),
        description: Some("updated description"),
        system_prompt: Some("new prompt"),
        greeting: Some("new list greeting"),
        max_tokens: Some(Some(512.into())),
        temperature: Some(serde_json::Number::from_f64(0.5)),
        strategy: Some(Some(AiriCompactionStrategy::Prune)),
        ..Default::default()
    }
    .apply(&raw)
    .unwrap();
    // The outer name could let an invalidated wrapper pass as a flat card.
    let envelope: WrappedCard = serde_json::from_str(&edited).unwrap();
    assert_eq!(envelope.data.name, "Iris");
    let mut draft = original.clone();
    draft["data"]["name"] = json!("Iris");
    draft["data"]["description"] = json!("updated description");
    draft["data"]["systemPrompt"] = json!("new prompt");
    draft["data"]["first_mes"] = json!("new first greeting");
    draft["data"]["greetings"][0] = json!("new list greeting");
    draft["data"]["extensions"]["airi"]["generation"]["known"]["maxTokens"] = json!(512);
    draft["data"]["extensions"]["airi"]["generation"]["known"]["temperature"] = json!(0.5);
    draft["data"]["extensions"]["airi"]["generation"]["compaction"]["strategy"] = json!("prune");
    assert_eq!(
        handle.card(&created.id).await.unwrap(),
        Some(created.clone())
    );

    let saved = handle
        .update_card(&format!("  {}\t", created.id), Some(" Iris "), edited)
        .await
        .unwrap();
    assert_eq!(saved.id, created.id);
    assert_eq!(saved.created_at, created.created_at);
    assert!(saved.updated_at >= created.updated_at);
    assert_eq!(saved.name, "Iris");
    assert_eq!(handle.card(&other.id).await.unwrap(), Some(other.clone()));
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let loaded = handle.card(&created.id).await.unwrap().unwrap();
    let document: Value = serde_json::from_str(&loaded.document).unwrap();
    assert_eq!(document, draft);
    assert_eq!(document["name"], "Vendor root");
    assert_eq!(card_form_system_prompt(&document["data"]), "new prompt");
    // Value equality alone can hide rounding of distinct vendor identifiers.
    for token in [
        "18446744073709551617",
        "28446744073709551618",
        "38446744073709551619",
        "48446744073709551620",
        r#""second gre\u0065ting""#,
    ] {
        assert!(loaded.document.contains(token), "lost source token {token}");
    }
    assert_eq!(
        document["data"]["greetings"],
        json!([
            "new list greeting",
            "second greeting",
            "third greeting",
            original["data"]["greetings"][3]
        ])
    );
    assert_eq!(
        document["data"]["extensions"]["vendor"],
        original["data"]["extensions"]["vendor"]
    );
    assert_eq!(
        document["unknownTopLevelKey"],
        original["unknownTopLevelKey"]
    );
    assert_eq!(
        document["data"]["extensions"]["airi"]["generation"]["known"]["vendorSampler"]["keep"],
        true
    );
    let typed = handle.card_document(&created.id).await.unwrap().unwrap();
    assert_eq!(typed.spec, CardSpec::V3);
    assert_eq!(typed.spec_version.as_deref(), Some("3.0"));
    assert_eq!(typed.data.description, "updated description");
    assert_eq!(typed.data.first_mes, "new first greeting");
    assert_eq!(
        typed.alternate_greetings(),
        ["second greeting", "third greeting", "", "   "]
    );
    let generation = typed.airi_extension().unwrap().generation.as_ref().unwrap();
    assert_eq!(generation.known.as_ref().unwrap().max_tokens, Some(512.0));
    assert_eq!(generation.known.as_ref().unwrap().temperature, Some(0.5));
    assert!(handle.cards().await.unwrap().contains(&loaded));
    assert_eq!(handle.card(&other.id).await.unwrap(), Some(other));
    reopened.shutdown().await.unwrap();
}

#[test]
fn flat_form_edits_preserve_vendor_data_and_clear_only_selected_generation_fields() {
    let source = r#"{
        "name":"Flat", "data":{"name":"Vendor", "description":"opaque"},
        "systemPrompt":false, "system_prompt":"old", "first_mes":"inactive", "greetings":[],
        "extensions":{"airi":{"generation":{
            "known":{"maxTokens":256,"topP":0.9,"temperature":0.4000,"allowedTools":["journal"]},
            "compaction":{"strat\u0065gy":"prune","minKeepTurns":2,"vendor":18446744073709551617}
        }}}
    }"#;
    let original: Value = serde_json::from_str(source).unwrap();
    assert_eq!(card_form_system_prompt(&original), "old");
    let edited = CardFormEdits {
        name: Some("Renamed"),
        personality: Some("kind"),
        scenario: Some("winter"),
        greeting: Some("Hello, \"Iris\""),
        system_prompt: Some("new"),
        max_tokens: Some(None),
        top_p: Some(None),
        context_width: Some(Some(4096.into())),
        strategy: Some(None),
        ..Default::default()
    }
    .apply(source)
    .unwrap();
    let card = parse_document(&edited).unwrap();
    assert_eq!(card.data.name, "Renamed");
    assert_eq!(card.data.personality, "kind");
    assert_eq!(card.data.scenario, "winter");
    assert_eq!(card.data.system_prompt, "new");
    assert_eq!(card.data.first_mes, "inactive");
    let saved: Value = serde_json::from_str(&edited).unwrap();
    assert_eq!(saved["data"], original["data"]);
    assert_eq!(saved["systemPrompt"], false);
    assert_eq!(saved["greetings"], json!(["Hello, \"Iris\""]));
    let generation = &saved["extensions"]["airi"]["generation"];
    assert_eq!(
        generation["known"],
        json!({"temperature":0.4, "allowedTools":["journal"], "contextWidth":4096})
    );
    let compaction = &generation["compaction"];
    assert!(compaction.get("strategy").is_none());
    assert_eq!(compaction["minKeepTurns"], 2);
    assert!(edited.contains("18446744073709551617"));
    assert!(edited.contains("0.4000"));

    // The raw draft may already have removed the options shown on opening.
    for source in [
        r#"{"name":"A"}"#,
        r#"{"name":"A","extensions":{"airi":null}}"#,
        r#"{"name":"A","extensions":{"airi":{"generation":null}}}"#,
        r#"{"name":"A","extensions":{"airi":{"generation":{"known":null,"compaction":null}}}}"#,
        r#"{"name":"A","extensions":{"airi":{"generation":{"model":"keep","compaction":{}}}}}"#,
    ] {
        let cleared = CardFormEdits {
            max_tokens: Some(None),
            strategy: Some(None),
            ..Default::default()
        }
        .apply(source)
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&cleared).unwrap(),
            serde_json::from_str::<Value>(source).unwrap()
        );
    }

    // Inserting data.extensions.airi would shadow the envelope's outfit list.
    let wrapped = r#"{
        "spec":"chara_card_v3", "data":{"name":"A"},
        "extensions":{"airi":{"outfits":[{"id":"coat","defaultEnabled":false}]}}
    }"#;
    let cleared = CardFormEdits {
        strategy: Some(None),
        ..Default::default()
    }
    .apply(wrapped)
    .unwrap();
    let selected = anima_runtime::cards::select_outfit_document(&cleared, "coat").unwrap();
    let saved: Value = serde_json::from_str(&selected).unwrap();
    assert!(saved["data"].get("extensions").is_none());
    assert_eq!(
        saved["extensions"]["airi"]["outfits"][0]["defaultEnabled"],
        true
    );

    // Explicit "none" disables compaction. Clearing that last option removes it.
    let disabled = CardFormEdits {
        greeting: Some("first"),
        max_tokens: Some(None),
        strategy: Some(Some(AiriCompactionStrategy::None)),
        ..Default::default()
    }
    .apply(r#"{"spec":"vendor","name":"Flat","first_mes":"old"}"#)
    .unwrap();
    let saved: Value = serde_json::from_str(&disabled).unwrap();
    assert_eq!(saved["spec"], "vendor");
    assert_eq!(saved["first_mes"], "first");
    assert!(saved.get("greetings").is_none());
    assert_eq!(
        saved["extensions"]["airi"]["generation"],
        json!({"compaction":{"strategy":"none"}})
    );
    let cleared = CardFormEdits {
        strategy: Some(None),
        ..Default::default()
    }
    .apply(&disabled)
    .unwrap();
    let saved: Value = serde_json::from_str(&cleared).unwrap();
    assert!(saved
        .pointer("/extensions/airi/generation/compaction")
        .is_none());
}

#[test]
fn card_form_rejects_malformed_and_ambiguous_edited_paths() {
    for source in [
        r#"{"name":"A","greetings":null,"first_mes":"inactive"}"#,
        r#"{"name":"A","greetings":"broken"}"#,
        r#"{"name":"A","greetings":[false,"keep"]}"#,
        r#"{"name":"A","greetings":[],"greet\u0069ngs":["other"]}"#,
        r#"{"name":"A","first_mes":"one","first_\u006des":"two"}"#,
        r#"{"name":"A","systemPrompt":"one","system\u0050rompt":"two"}"#,
        r#"{"name":"A","system_prompt":"one","system_\u0070rompt":"two"}"#,
        r#"{"name":"A","systemPrompt":"active","system\u0050rompt":4,"system_prompt":"shadow"}"#,
        r#"{"name":"A","extensions":{"airi":{"generation":{"known":false}}}}"#,
        r#"{"name":"A","extensions":{"airi":{"generation":{"compaction":"broken"}}}}"#,
        r#"{"name":"A","extensions":{"airi":{"generation":{"known":{"maxTokens":1,"max\u0054okens":2}}}}}"#,
        r#"{"name":"A","extensions":{"airi":{"generation":{"compaction":{"strategy":"prune","strat\u0065gy":"winnow"}}}}}"#,
    ] {
        let result = CardFormEdits {
            name: Some("New"),
            system_prompt: Some("new prompt"),
            greeting: Some("new greeting"),
            max_tokens: Some(Some(512.into())),
            strategy: Some(None),
            ..Default::default()
        }
        .apply(source);
        assert!(
            matches!(
                result,
                Err(CardError::InvalidDocument
                    | CardError::InvalidGreetings
                    | CardError::InvalidGeneration)
            ),
            "expected a card edit rejection for {source}"
        );
    }

    // A last null or empty alias cannot hide an earlier subtree from a clear.
    for source in [
        r#"{"name":"A","extensions":{"airi":{}},"extens\u0069ons":{}}"#,
        r#"{"name":"A","extensions":{"airi":{"generation":{}},"air\u0069":null}}"#,
        r#"{"name":"A","extensions":{"airi":{"generation":{"known":{"maxTokens":8}},"gener\u0061tion":null}}}"#,
        r#"{"name":"A","extensions":{"airi":{"generation":{"known":{"maxTokens":8},"kno\u0077n":null}}}}"#,
        r#"{"name":"A","extensions":{"airi":{"generation":{"compaction":{"strategy":"prune"},"compact\u0069on":null}}}}"#,
    ] {
        let result = CardFormEdits {
            max_tokens: Some(None),
            strategy: Some(None),
            ..Default::default()
        }
        .apply(source);
        assert!(
            matches!(result, Err(CardError::InvalidDocument)),
            "{source}"
        );
    }

    // Changing only the prompt must not retarget a broken declared wrapper to
    // the vendor root, or hide a duplicate name by first collapsing to Value.
    for source in [
        r#"{"spec":"chara_card_v3","name":"vendor"}"#,
        r#"{"spec":"chara_card_v2","sp\u0065c":"vendor","name":"outer"}"#,
        r#"{"spec":"chara_card_v3","name":"vendor","data":{"name":"Mira","description":5}}"#,
        r#"{"spec":"chara_card_v3","name":"vendor","data":{"name":"a","na\u006de":"b"}}"#,
        r#"{"spec":"chara_card_v2","data":{"name":"a"},"d\u0061ta":{"name":"b"}}"#,
    ] {
        let result = CardFormEdits {
            system_prompt: Some("new prompt"),
            ..Default::default()
        }
        .apply(source);
        assert!(
            matches!(result, Err(CardError::InvalidDocument)),
            "{source}"
        );
    }
}
#[tokio::test]
async fn replacement_retains_listing_name_and_rejects_missing_updates() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let original = handle.create_card("Old", v2("Old")).await.unwrap();
    let other = handle
        .create_card("Unchanged", v2("Unchanged"))
        .await
        .unwrap();
    let replacement =
        json!({"spec": "chara_card_v2", "data": {"name": "New", "x_extra": true}}).to_string();
    let updated = handle
        .update_card(&original.id, None, replacement.clone())
        .await
        .unwrap();
    assert_eq!(updated.id, original.id);
    assert_eq!(updated.created_at, original.created_at);
    assert_eq!(updated.name, "Old");
    assert_eq!(updated.document, replacement);
    assert_eq!(
        handle
            .card_document(&updated.id)
            .await
            .unwrap()
            .unwrap()
            .name(),
        "New"
    );
    assert!(handle
        .card_document(&updated.id)
        .await
        .unwrap()
        .unwrap()
        .data
        .extra["x_extra"]
        .as_bool()
        .unwrap());
    assert_eq!(handle.card(&other.id).await.unwrap(), Some(other));
    assert!(handle.cards().await.unwrap().contains(&updated));
    assert!(matches!(
        handle.update_card("missing", None, "{}".into()).await,
        Err(CardError::NotFound)
    ));
    assert_eq!(handle.card(&updated.id).await.unwrap(), Some(updated));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_documents_and_blank_identifiers_do_not_mutate_cards() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    assert!(handle.card("nope").await.unwrap().is_none());
    assert!(matches!(
        handle.card("   ").await,
        Err(CardError::MissingId)
    ));
    assert!(matches!(
        handle.export_card("nope").await,
        Err(CardError::NotFound)
    ));
    for name in ["", "   "] {
        assert!(matches!(
            handle.create_card(name, lain()).await,
            Err(CardError::MissingName)
        ));
    }
    for (document, expected) in [
        ("", "missing"),
        ("{not json", "json"),
        ("{broken", "json"),
        ("[1,2,3]", "object"),
        ("\"just a string\"", "object"),
        ("{}", "schema"),
        (
            r#"{"spec":"chara_card_v4","data":{"name":"Bad"}}"#,
            "schema",
        ),
        (
            r#"{"spec":"chara_card_v3","data":{"name":"Bad","extensions":{"airi":{"generation":{"known":{"maxTokens":"lots"}}}}}}"#,
            "schema",
        ),
        (
            r#"{"spec":"chara_card_v3","data":{"name":"Bad","extensions":{"airi":{"generation":{"compaction":{"strategy":"explode"}}}}}}"#,
            "schema",
        ),
    ] {
        let error = handle
            .create_card("Named Card", document.into())
            .await
            .unwrap_err();
        assert!(match expected {
            "missing" => matches!(error, CardError::MissingDocument),
            "json" => matches!(error, CardError::InvalidJson),
            "object" => matches!(error, CardError::ObjectRequired),
            "schema" => matches!(error, CardError::InvalidDocument),
            _ => unreachable!(),
        });
    }
    assert!(handle.cards().await.unwrap().is_empty());
    let original = handle.create_card("Lain", lain()).await.unwrap();
    assert!(matches!(
        handle.update_card(&original.id, Some(""), lain()).await,
        Err(CardError::MissingName)
    ));
    assert!(matches!(
        handle
            .update_card(&original.id, None, "{broken".into())
            .await,
        Err(CardError::InvalidJson)
    ));
    assert_eq!(handle.card(&original.id).await.unwrap(), Some(original));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn metadata_uses_the_exact_normalized_id_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_eq!(
        handle.card_metadata("never-seen").await.unwrap(),
        CardMetadata::default()
    );
    let liked = CardMetadata {
        liked: true,
        bookmarked: false,
    };
    assert_eq!(
        handle.set_card_metadata("  card-1\t", liked).await.unwrap(),
        liked
    );
    assert_eq!(handle.card_metadata("  card-1\t").await.unwrap(), liked);
    assert_eq!(handle.card_metadata("card-1").await.unwrap(), liked);
    assert_eq!(
        handle.card_metadata("card-2").await.unwrap(),
        CardMetadata::default()
    );
    let both = CardMetadata {
        liked: true,
        bookmarked: true,
    };
    assert_eq!(
        handle.set_card_metadata("card-1", both).await.unwrap(),
        both
    );
    let bookmarked = CardMetadata {
        liked: false,
        bookmarked: true,
    };
    assert_eq!(
        handle
            .set_card_metadata("card-1", bookmarked)
            .await
            .unwrap(),
        bookmarked
    );
    assert_eq!(handle.card_metadata("card-1").await.unwrap(), bookmarked);
    assert!(matches!(
        handle.card_metadata("  \t ").await,
        Err(CardError::MissingId)
    ));
    assert!(matches!(
        handle.set_card_metadata("  \t ", both).await,
        Err(CardError::MissingId)
    ));
    assert!(handle.cards().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert_eq!(handle.card_metadata("card-1").await.unwrap(), bookmarked);
    assert_eq!(
        handle.card_metadata("card-2").await.unwrap(),
        CardMetadata::default()
    );
    assert!(handle.cards().await.unwrap().is_empty());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_flag_writes_merge_concurrent_choices_and_stale_repeats_after_reopen() {
    use tokio::sync::broadcast::error::TryRecvError;

    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let chat = runtime.handle();
    let library = runtime.handle();
    let card = chat.create_card("Lain", lain()).await.unwrap();
    let mut events = chat.subscribe();
    let (like, bookmark) = tokio::join!(
        chat.set_card_flag(&card.id, CardFlag::Liked(true)),
        library.set_card_flag(&card.id, CardFlag::Bookmarked(true)),
    );
    let like = like.unwrap();
    let bookmark = bookmark.unwrap();
    let both = CardMetadata {
        liked: true,
        bookmarked: true,
    };
    // Either writer can win admission; the second must see the first commit.
    assert!(like.liked && bookmark.bookmarked);
    assert_ne!(like == both, bookmark == both);
    assert_eq!(chat.card_metadata(&card.id).await.unwrap(), both);
    for _ in 0..2 {
        assert!(matches!(events.try_recv(), Ok(AppEvent::CardFlagsChanged)));
    }
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    // A stale Like action is explicit, not a second toggle.
    assert_eq!(
        chat.set_card_flag(&format!(" {}\t", card.id), CardFlag::Liked(true))
            .await
            .unwrap(),
        both
    );
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    let only_like = CardMetadata {
        liked: true,
        bookmarked: false,
    };
    assert_eq!(
        library
            .set_card_flag(&card.id, CardFlag::Bookmarked(false))
            .await
            .unwrap(),
        only_like
    );
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert_eq!(handle.card_metadata(&card.id).await.unwrap(), only_like);
    assert_eq!(handle.card(&card.id).await.unwrap(), Some(card));
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_flag_full_state_write_invalidates_only_flags_until_document_deletion() {
    use tokio::sync::broadcast::error::TryRecvError;

    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let card = handle.create_card("Lain", lain()).await.unwrap();
    let mut events = handle.subscribe();
    let flags = CardMetadata {
        liked: true,
        bookmarked: true,
    };
    handle.set_card_metadata(&card.id, flags).await.unwrap();
    assert!(matches!(events.try_recv(), Ok(AppEvent::CardFlagsChanged)));
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));

    // Deletion removes both the document and its flags, requiring a full refresh.
    assert!(handle.delete_card(&card.id).await.unwrap());
    assert!(matches!(events.try_recv(), Ok(AppEvent::CardsChanged)));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_flag_rejects_deleted_cards_without_recreating_metadata_or_notifying() {
    use tokio::sync::broadcast::error::TryRecvError;

    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let card = handle.create_card("Lain", lain()).await.unwrap();
    handle
        .set_card_flag(&card.id, CardFlag::Liked(true))
        .await
        .unwrap();
    assert!(handle.delete_card(&card.id).await.unwrap());
    let mut events = handle.subscribe();
    for flag in [CardFlag::Liked(false), CardFlag::Bookmarked(true)] {
        assert!(matches!(
            handle.set_card_flag(&card.id, flag).await,
            Err(CardError::NotFound)
        ));
    }
    assert_eq!(
        handle.card_metadata(&card.id).await.unwrap(),
        CardMetadata::default()
    );
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn keyset_pages_preserve_tied_rows_during_interleaved_creation() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let mut originals = Vec::new();
    for i in 0..3 {
        let name = format!("Card {i}");
        originals.push(
            handle
                .create_card(&name, json!({"name": name}).to_string())
                .await
                .unwrap(),
        );
    }
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "update cards set updated_at = 100;");

    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let first = handle.cards_page(2, None).await.unwrap();
    assert_eq!(
        first.records.iter().map(|c| &c.id).collect::<Vec<_>>(),
        [&originals[2].id, &originals[1].id]
    );
    let cursor = first.next.unwrap();
    assert_eq!(cursor.updated_at, 100);
    assert!(cursor.row_id > 0);
    let interleaved = handle.create_card("Newer", v2("Newer")).await.unwrap();
    let second = handle.cards_page(2, Some(cursor)).await.unwrap();
    assert_eq!(
        second.records.iter().map(|c| &c.id).collect::<Vec<_>>(),
        [&originals[0].id]
    );
    assert!(second.next.is_none());
    assert!(!second.records.iter().any(|c| c.id == interleaved.id));
    let zero = handle.cards_page(0, None).await.unwrap();
    assert!(zero.records.is_empty());
    assert!(zero.next.is_none());
    assert_eq!(handle.cards().await.unwrap().len(), 4);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn complete_listing_includes_documents_beyond_the_first_two_hundred() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    {
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        let cards = CardRepo::new(db);
        for i in 0..205 {
            let name = format!("Card {i}");
            cards
                .insert(&format!("fixture-{i}"), &v2(&name), &name)
                .unwrap();
        }
    }
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let all = handle.cards().await.unwrap();
    assert_eq!(all.len(), 205);
    for i in 0..205 {
        let card = all.iter().find(|c| c.id == format!("fixture-{i}")).unwrap();
        assert_eq!(
            parse_document(&card.document).unwrap().name(),
            format!("Card {i}")
        );
    }
    let first = handle.cards_page(200, None).await.unwrap();
    assert_eq!(first.records.len(), 200);
    let second = handle.cards_page(200, first.next).await.unwrap();
    assert_eq!(second.records.len(), 5);
    assert!(second.next.is_none());
    let mut ids = first
        .records
        .into_iter()
        .chain(second.records)
        .map(|c| c.id)
        .collect::<Vec<_>>();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 205);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn deletion_is_explicit_idempotent_and_removes_only_target_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    for document in [json!({"name": "Temp"}).to_string(), v2("Temp")] {
        let target = handle.create_card("Temp", document).await.unwrap();
        let keeper = handle.create_card("Keeper", v2("Keeper")).await.unwrap();
        let flags = CardMetadata {
            liked: true,
            bookmarked: true,
        };
        handle.set_card_metadata(&target.id, flags).await.unwrap();
        handle.set_card_metadata(&keeper.id, flags).await.unwrap();
        assert!(handle.delete_card(&target.id).await.unwrap());
        assert!(!handle.delete_card(&target.id).await.unwrap());
        assert!(handle.card(&target.id).await.unwrap().is_none());
        assert_eq!(
            handle.card_metadata(&target.id).await.unwrap(),
            CardMetadata::default()
        );
        assert_eq!(handle.card_metadata(&keeper.id).await.unwrap(), flags);
        assert_eq!(handle.cards().await.unwrap(), std::slice::from_ref(&keeper));
        assert!(handle.delete_card(&keeper.id).await.unwrap());
        assert!(handle.cards().await.unwrap().is_empty());
    }
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert!(reopened.handle().cards().await.unwrap().is_empty());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_writes_do_not_claim_success_or_replace_persisted_state() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let original = handle.create_card("Lain", lain()).await.unwrap();
    let flags = CardMetadata {
        liked: false,
        bookmarked: true,
    };
    handle.set_card_metadata(&original.id, flags).await.unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "
        create trigger deny_card_create before insert on cards begin select raise(abort, 'PRIVATE-SQL-DETAIL'); end;
        create trigger deny_card_update before update on cards begin select raise(abort, 'PRIVATE-SQL-DETAIL'); end;
        create trigger deny_metadata_update before update on card_metadata begin select raise(abort, 'PRIVATE-SQL-DETAIL'); end;
    ");
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_store_failure(
        handle
            .create_card("Rejected", v2("Rejected"))
            .await
            .unwrap_err(),
    );
    assert_store_failure(
        handle
            .update_card(&original.id, Some("Rejected"), v2("Rejected"))
            .await
            .unwrap_err(),
    );
    assert_store_failure(
        handle
            .set_card_metadata(&original.id, CardMetadata::default())
            .await
            .unwrap_err(),
    );
    let mut events = handle.subscribe();
    assert_store_failure(
        handle
            .set_card_flag(&original.id, CardFlag::Liked(true))
            .await
            .unwrap_err(),
    );
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    activate(&runtime, &original.id).await;
    let dream = handle.dream_preferences().await.unwrap().unwrap();
    // A no-op must not reach the rejecting trigger or materialize fallback values.
    assert_eq!(
        handle
            .save_dream_preferences(dream.clone(), dream.settings)
            .await
            .unwrap(),
        dream
    );
    let mut edited = dream.settings;
    edited.enabled = true;
    assert_store_failure(
        handle
            .save_dream_preferences(dream, edited)
            .await
            .unwrap_err(),
    );
    let emotion = handle.emotion_preferences().await.unwrap().unwrap();
    let mut edited = emotion.settings.clone();
    edited.mappings[0] = "smile-1".to_owned();
    assert_store_failure(
        handle
            .save_emotion_preferences(emotion, edited)
            .await
            .unwrap_err(),
    );
    assert_eq!(
        handle.card(&original.id).await.unwrap(),
        Some(original.clone())
    );
    assert_eq!(
        handle.cards().await.unwrap(),
        std::slice::from_ref(&original)
    );
    assert_eq!(handle.card_metadata(&original.id).await.unwrap(), flags);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().cards().await.unwrap(), [original]);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_delete_rolls_back_card_and_metadata_and_can_be_retried() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let original = handle.create_card("Lain", lain()).await.unwrap();
    let flags = CardMetadata {
        liked: true,
        bookmarked: false,
    };
    handle.set_card_metadata(&original.id, flags).await.unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "create trigger deny_metadata_delete before delete on card_metadata begin select raise(abort, 'PRIVATE-SQL-DETAIL'); end;");
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_store_failure(handle.delete_card(&original.id).await.unwrap_err());
    assert_eq!(
        handle.card(&original.id).await.unwrap(),
        Some(original.clone())
    );
    assert_eq!(
        handle.cards().await.unwrap(),
        std::slice::from_ref(&original)
    );
    assert_eq!(handle.card_metadata(&original.id).await.unwrap(), flags);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "drop trigger deny_metadata_delete;");
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert!(handle.delete_card(&original.id).await.unwrap());
    assert!(!handle.delete_card(&original.id).await.unwrap());
    assert!(handle.card(&original.id).await.unwrap().is_none());
    assert_eq!(
        handle.card_metadata(&original.id).await.unwrap(),
        CardMetadata::default()
    );
    assert!(handle.cards().await.unwrap().is_empty());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn imports_preserve_documents_and_collision_names_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let document = json!({
        "spec": "chara_card_v3", "spec_version": "3.0",
        "vendorEnvelope": {"keep": true},
        "data": {
            "name": "Lain", "first_mes": "Welcome!", "alternate_greetings": ["", "   ", "Hello"],
            "extensions": {"vendor": {"nested": [1, 2, 3]}},
            "x_payload": {"source": "first"}
        }
    });
    let CardImportOutcome::Imported(first) = handle
        .import_card(CardImport::Json(document.to_string()))
        .await
        .unwrap()
    else {
        panic!("a free name must not be reported as renamed");
    };
    assert_eq!(first.name, "Lain");
    let CardImportOutcome::Renamed(second) = handle
        .import_card(CardImport::Json(document.to_string()))
        .await
        .unwrap()
    else {
        panic!("a collision must be reported");
    };
    assert_eq!(second.name, "Lain (2)");
    let renamed: Value = serde_json::from_str(&second.document).unwrap();
    let mut expected = document.clone();
    expected["data"]["name"] = json!("Lain (2)");
    assert_eq!(renamed, expected);
    let flat = r#"{"name":"Lain","description":"legacy flat","data":{"name":"vendor data","payload":1},"unknownTopLevel":42,"extensions":{"vendor":{"keep":true}}}"#;
    let CardImportOutcome::Renamed(third) = handle
        .import_card(CardImport::Json(flat.into()))
        .await
        .unwrap()
    else {
        panic!("the suffix must advance past existing names");
    };
    assert_eq!(third.name, "Lain (3)");
    let typed = handle.card_document(&third.id).await.unwrap().unwrap();
    assert_eq!(typed.spec, CardSpec::V2);
    assert!(typed.spec_version.is_none());
    assert_eq!(typed.name(), "Lain (3)");
    assert_eq!(typed.data.extra["unknownTopLevel"], 42);
    assert_eq!(
        typed.data.extra["data"],
        json!({"name": "vendor data", "payload": 1})
    );
    assert_ne!(first.id, second.id);
    assert_ne!(second.id, third.id);
    let before = handle.cards().await.unwrap();
    assert!(matches!(
        handle
            .import_card(CardImport::Json("{broken PRIVATE-SQL-DETAIL".into()))
            .await,
        Err(CardError::InvalidJson)
    ));
    assert!(matches!(
        handle.import_card(CardImport::Json("{}".into())).await,
        Err(CardError::InvalidDocument)
    ));
    assert!(matches!(
        handle.import_card(CardImport::Png(vec![0, 1, 2, 3])).await,
        Err(CardError::InvalidPng)
    ));
    assert_eq!(handle.cards().await.unwrap(), before);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert_eq!(handle.card(&first.id).await.unwrap(), Some(first));
    assert_eq!(handle.card(&second.id).await.unwrap(), Some(second));
    assert_eq!(handle.card(&third.id).await.unwrap(), Some(third));
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn corrupt_records_are_not_hidden_as_missing_cards_or_an_empty_library() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let broken = {
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        CardRepo::new(db)
            .insert("broken", "{broken", "Repair me")
            .unwrap()
    };
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_eq!(handle.card("broken").await.unwrap(), Some(broken.clone()));
    assert_eq!(handle.cards().await.unwrap(), [broken]);
    assert!(matches!(
        handle.card_document("broken").await,
        Err(CardError::InvalidJson)
    ));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(
        &paths,
        "update cards set document = zeroblob(1) where id = 'broken';",
    );
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert_store_failure(handle.cards().await.unwrap_err());
    assert_store_failure(handle.card("broken").await.unwrap_err());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn outfit_selection_preserves_saved_sources_and_latest_fields_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let outfits = json!([
        {"id": "a", "name": "Casual", "defaultEnabled": true, "vendor": {"keep": [1, null, "雪"]}},
        {"id": "b", "name": "Formal", "texture": "blue"}
    ]);
    let sources = [
        (
            json!({
                "spec": "chara_card_v3", "spec_version": "3.0",
                "vendorEnvelope": {"keep": true},
                "data": {"name": "Outfit Card", "extensions": {
                    "airi": {"outfits": outfits.clone(), "vendorAiri": 7},
                    "vendor": {"keep": "wrapped"}
                }},
                "extensions": {"airi": {"outfits": [{"id": "shadow"}]}}
            }),
            "/data/extensions/airi/outfits",
        ),
        (
            json!({
                "name": "Outfit Card", "description": "flat",
                "extensions": {"airi": {"outfits": outfits.clone()}, "vendor": {"keep": "flat"}}
            }),
            "/extensions/airi/outfits",
        ),
        (
            json!({
                "spec": "chara_card_v2", "data": {"name": "Outfit Card", "extensions": {"airi": {"outfits": null}}},
                "outfits": outfits.clone(),
                "extensions": {"airi": {"outfits": [{"id": "shadow"}]}}
            }),
            "/outfits",
        ),
        (
            json!({"name": "Outfit Card", "outfits": outfits}),
            "/outfits",
        ),
    ];
    let mut committed = Vec::new();
    for (index, (mut document, source)) in sources.into_iter().enumerate() {
        let card = handle
            .create_card(&format!("Listing {index}"), document.to_string())
            .await
            .unwrap();
        // Another saved edit must not be replaced by the selection's older view.
        document["updatedElsewhere"] = json!({"keep": index});
        let current = handle
            .update_card(&card.id, None, document.to_string())
            .await
            .unwrap();
        let flags = CardMetadata {
            liked: true,
            bookmarked: false,
        };
        handle.set_card_metadata(&card.id, flags).await.unwrap();
        for row in document
            .pointer_mut(source)
            .unwrap()
            .as_array_mut()
            .unwrap()
        {
            row["defaultEnabled"] = json!(row["id"] == "b");
        }
        let selected = handle
            .set_card_outfit(&format!(" {}\t", card.id), "b")
            .await
            .unwrap();
        assert_eq!(selected.id, card.id);
        assert_eq!(selected.name, current.name);
        assert_eq!(selected.created_at, card.created_at);
        assert_eq!(
            serde_json::from_str::<Value>(&selected.document).unwrap(),
            document
        );
        assert_eq!(handle.card(&card.id).await.unwrap(), Some(selected.clone()));
        assert_eq!(handle.card_metadata(&card.id).await.unwrap(), flags);
        committed.push(selected);
    }
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let listed = handle.cards().await.unwrap();
    assert_eq!(listed.len(), committed.len());
    for selected in committed {
        assert_eq!(
            handle.card(&selected.id).await.unwrap(),
            Some(selected.clone())
        );
        assert!(listed.contains(&selected));
    }
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn unreadable_or_ambiguous_saved_outfits_are_rejected_without_data_loss() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let valid = json!([{"id": "a", "defaultEnabled": true}, {"id": "b"}]);
    let cases = [
        (json!([{"id": "a"}, "unknown entry", {"id": "b"}]), "b"),
        (json!("not a list"), "b"),
        (json!([["a", "not an object"], {"id": "b"}]), "b"),
        (Value::Null, "b"),
        (json!([]), "b"),
        (json!([{"id": "a"}, {"id": "a"}, {"id": "b"}]), "b"),
        (json!([{"id": "b"}, {"id": "b"}]), "b"),
        (json!([{"name": "Missing ID"}, {"id": "b"}]), "b"),
        (json!([{"id": 7}, {"id": "b"}]), "b"),
        (json!([{"id": "  "}, {"id": "b"}]), "b"),
        (
            json!([{"id": "a", "defaultEnabled": "yes"}, {"id": "b"}]),
            "b",
        ),
        (json!([{"id": "a", "name": 7}, {"id": "b"}]), "b"),
        (json!([{"id": "a", "meshes": [1]}, {"id": "b"}]), "b"),
        (valid.clone(), "missing"),
        (valid.clone(), ""),
        (valid.clone(), "   "),
    ];
    let originals = {
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        let repo = CardRepo::new(db);
        cases
            .into_iter()
            .enumerate()
            .map(|(index, (outfits, selected))| {
                let mut document = json!({
                    "spec": "chara_card_v3", "data": {"name": "Repair outfits", "extensions": {
                        "airi": {"outfits": outfits}, "vendor": {"keep": [1, 2, 3]}
                    }}
                });
                if index == 1 {
                    // A malformed canonical list must not silently select a fallback.
                    document["outfits"] = valid.clone();
                }
                let card = repo
                    .insert(
                        &format!("bad-outfits-{index}"),
                        &document.to_string(),
                        "Repair outfits",
                    )
                    .unwrap();
                (card, selected)
            })
            .collect::<Vec<_>>()
    };
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    for (original, selected) in &originals {
        assert!(matches!(
            handle.set_card_outfit(&original.id, selected).await,
            Err(CardError::InvalidDocument)
        ));
        assert_eq!(
            handle.card(&original.id).await.unwrap(),
            Some(original.clone())
        );
    }
    assert_eq!(handle.cards().await.unwrap().len(), originals.len());
    assert!(matches!(
        handle.set_card_outfit("missing", "b").await,
        Err(CardError::NotFound)
    ));
    assert!(matches!(
        handle.set_card_outfit("  ", "b").await,
        Err(CardError::MissingId)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_outfit_write_retains_the_saved_selection_until_retry_commits() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let document = json!({
        "spec": "chara_card_v3", "data": {"name": "Outfit Card", "extensions": {"airi": {
            "outfits": [{"id": "a", "defaultEnabled": true}, {"id": "b", "texture": "blue"}]
        }}}
    });
    let original = handle
        .create_card("Outfit Card", document.to_string())
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "create trigger deny_outfit_update before update on cards begin select raise(abort, 'PRIVATE-SQL-DETAIL'); end;");
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_store_failure(handle.set_card_outfit(&original.id, "b").await.unwrap_err());
    assert_eq!(
        handle.card(&original.id).await.unwrap(),
        Some(original.clone())
    );
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "drop trigger deny_outfit_update;");
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let selected = handle.set_card_outfit(&original.id, "b").await.unwrap();
    let saved: Value = serde_json::from_str(&selected.document).unwrap();
    assert_eq!(
        saved["data"]["extensions"]["airi"]["outfits"],
        json!([
            {"id": "a", "defaultEnabled": false},
            {"id": "b", "texture": "blue", "defaultEnabled": true}
        ])
    );
    assert_eq!(handle.card(&original.id).await.unwrap(), Some(selected));
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn checked_saves_compare_both_listing_and_document_not_only_the_timestamp() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let original = handle.create_card("Lain", lain()).await.unwrap();
    let mut replaced = original.clone();
    replaced.created_at -= 1;
    let mut padded = original.clone();
    padded.id.push(' ');
    for stale in [replaced, padded] {
        assert!(matches!(
            handle
                .update_card_if_unchanged(stale, "Other", v2("Other"))
                .await,
            Err(CardError::Changed)
        ));
    }
    assert_eq!(
        handle.card(&original.id).await.unwrap(),
        Some(original.clone())
    );
    let renamed = handle
        .update_card(
            &original.id,
            Some("Listing edit"),
            original.document.clone(),
        )
        .await
        .unwrap();
    assert!(matches!(
        handle
            .update_card_if_unchanged(original, "Stale", lain())
            .await,
        Err(CardError::Changed)
    ));
    let newer = handle
        .set_card_background(&renamed.id, "forest")
        .await
        .unwrap();
    assert!(matches!(
        handle
            .update_card_if_unchanged(renamed, "Listing edit", lain())
            .await,
        Err(CardError::Changed)
    ));
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(
        reopened.handle().card(&newer.id).await.unwrap().as_ref(),
        Some(&newer)
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn explicit_model_and_background_selections_preserve_mirrors_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let document = json!({
        "spec": "chara_card_v3", "spec_version": "3.0", "vendorEnvelope": [null, "雪"],
        "extensions": {"rootVendor": true, "airi": {
            "vrm": {"source": "file", "file": "old.vrm"},
            "displayModelId": "legacy-root",
            "active_state": {"displayModelId": "old-root", "rootState": 7},
            "modules": {"displayModelId": "old-root", "rootModule": true},
            "rootAiri": {"keep": [1, 2]}
        }},
        "data": {"name": "Stage Card", "description": "before", "extensions": {"nestedVendor": 42, "airi": {
            "tachie": {"file": "old.json"},
            "displayModelId": "legacy-nested",
            "active_state": {"displayModelId": "old-nested", "nestedState": false},
            "modules": {"displayModelId": "old-nested", "speech": {"voice_id": "saved-voice"}}
        }}}
    });
    let original = handle
        .create_card("Stage Card", document.to_string())
        .await
        .unwrap();
    let keeper = handle.create_card("Keeper", v2("Keeper")).await.unwrap();
    let mut latest = document.clone();
    latest["data"]["description"] = json!("saved elsewhere");
    handle
        .update_card(&original.id, None, latest.to_string())
        .await
        .unwrap();
    let selected = handle
        .set_card_model(&original.id, "spine", "/private fixture/actor.json")
        .await
        .unwrap();
    let selected_doc: Value = serde_json::from_str(&selected.document).unwrap();
    for pointer in ["/extensions/airi", "/data/extensions/airi"] {
        let airi = selected_doc.pointer(pointer).unwrap();
        assert_eq!(
            airi["spine"],
            json!({"source": "file", "file": "/private fixture/actor.json"})
        );
        assert_eq!(airi["displayModelId"], "");
        assert_eq!(airi["active_state"]["displayModelId"], "");
        assert_eq!(airi["modules"]["displayModelId"], "");
        for stale in ["vrm", "live2d", "mmd", "tachie"] {
            assert!(airi.get(stale).is_none());
        }
    }
    assert_eq!(selected_doc["data"]["description"], "saved elsewhere");
    assert_eq!(selected_doc["extensions"]["rootVendor"], true);
    assert_eq!(selected_doc["data"]["extensions"]["nestedVendor"], 42);
    assert_eq!(
        selected_doc["extensions"]["airi"]["rootAiri"],
        document["extensions"]["airi"]["rootAiri"]
    );
    assert_eq!(selected_doc["vendorEnvelope"], document["vendorEnvelope"]);
    let selected = handle
        .select_card_model(&original.id, " catalog-model ")
        .await
        .unwrap();
    let selected_doc: Value = serde_json::from_str(&selected.document).unwrap();
    for pointer in ["/extensions/airi", "/data/extensions/airi"] {
        let airi = selected_doc.pointer(pointer).unwrap();
        for kind in ["vrm", "live2d", "mmd", "spine", "tachie"] {
            assert!(airi.get(kind).is_none());
        }
        assert_eq!(airi["displayModelId"], "catalog-model");
        assert_eq!(airi["active_state"]["displayModelId"], "catalog-model");
        assert_eq!(airi["modules"]["displayModelId"], "catalog-model");
    }
    assert_eq!(
        selected_doc["extensions"]["airi"]["active_state"]["rootState"],
        7
    );
    assert_eq!(
        selected_doc["extensions"]["airi"]["modules"]["rootModule"],
        true
    );
    assert_eq!(
        selected_doc["data"]["extensions"]["airi"]["active_state"]["nestedState"],
        false
    );
    assert_eq!(
        selected_doc["data"]["extensions"]["airi"]["modules"]["speech"]["voice_id"],
        "saved-voice"
    );
    let background = handle
        .set_card_background(&original.id, "builtin:cozy-tea-corner")
        .await
        .unwrap();
    let background_doc: Value = serde_json::from_str(&background.document).unwrap();
    for pointer in ["/extensions/airi", "/data/extensions/airi"] {
        let airi = background_doc.pointer(pointer).unwrap();
        assert_eq!(
            airi["active_state"]["activeBackgroundId"],
            "builtin:cozy-tea-corner"
        );
        assert_eq!(
            airi["modules"]["activeBackgroundId"],
            "builtin:cozy-tea-corner"
        );
        assert_eq!(airi["active_state"]["displayModelId"], "catalog-model");
    }
    let cleared = handle
        .set_card_background(&original.id, "none")
        .await
        .unwrap();
    let cleared_doc: Value = serde_json::from_str(&cleared.document).unwrap();
    for pointer in ["/extensions/airi", "/data/extensions/airi"] {
        let airi = cleared_doc.pointer(pointer).unwrap();
        assert_eq!(airi["active_state"]["activeBackgroundId"], "none");
        assert_eq!(airi["modules"]["activeBackgroundId"], "none");
    }
    assert_eq!(cleared.id, original.id);
    assert_eq!(cleared.created_at, original.created_at);
    assert_eq!(cleared.name, original.name);
    assert_eq!(handle.card(&keeper.id).await.unwrap(), Some(keeper.clone()));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(
        reopened.handle().card(&original.id).await.unwrap(),
        Some(cleared)
    );
    assert_eq!(
        reopened.handle().card(&keeper.id).await.unwrap(),
        Some(keeper)
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn stage_mutations_reject_unreadable_mirrors_and_invalid_inputs_without_loss() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let plain = handle
        .create_card("Flat", json!({"name": "Flat", "vendor": true}).to_string())
        .await
        .unwrap();
    for (kind, path) in [("unknown", "model.bin"), ("vrm", "  ")] {
        assert!(matches!(
            handle.set_card_model(&plain.id, kind, path).await,
            Err(CardError::InvalidDocument)
        ));
    }
    assert!(matches!(
        handle.select_card_model(&plain.id, "   ").await,
        Err(CardError::MissingId)
    ));
    assert!(matches!(
        handle.set_card_background(&plain.id, "   ").await,
        Err(CardError::MissingId)
    ));
    assert_eq!(handle.card(&plain.id).await.unwrap(), Some(plain.clone()));
    let background = handle.set_card_background(&plain.id, "none").await.unwrap();
    let background_doc: Value = serde_json::from_str(&background.document).unwrap();
    assert_eq!(
        background_doc["extensions"]["airi"]["modules"]["activeBackgroundId"],
        "none"
    );
    assert_eq!(
        background_doc["extensions"]["airi"]["active_state"]["activeBackgroundId"],
        "none"
    );
    assert!(background_doc.get("data").is_none());
    assert_eq!(background_doc["vendor"], true);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let bad_cards = {
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        let repo = CardRepo::new(db);
        [
            json!({"name": "Bad", "extensions": "unreadable"}),
            json!({"name": "Bad", "extensions": {"airi": [1, 2]}}),
            json!({"name": "Bad", "extensions": {"airi": {"active_state": "keep me"}}}),
            json!({"spec": "chara_card_v3", "data": {"name": "Bad", "extensions": {"airi": {"modules": [1]}}}}),
        ].into_iter().enumerate().map(|(i, doc)| repo.insert(&format!("bad-stage-{i}"), &doc.to_string(), "Bad").unwrap()).collect::<Vec<_>>()
    };
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    for card in bad_cards {
        assert!(matches!(
            handle.set_card_model(&card.id, "vrm", "/fixture.vrm").await,
            Err(CardError::InvalidDocument)
        ));
        assert!(matches!(
            handle.select_card_model(&card.id, "chosen").await,
            Err(CardError::InvalidDocument)
        ));
        assert!(matches!(
            handle.set_card_background(&card.id, "none").await,
            Err(CardError::InvalidDocument)
        ));
        assert_eq!(handle.card(&card.id).await.unwrap(), Some(card));
    }
    assert!(matches!(
        handle
            .set_card_model("missing", "vrm", "/fixture.vrm")
            .await,
        Err(CardError::NotFound)
    ));
    assert!(matches!(
        handle.select_card_model("missing", "chosen").await,
        Err(CardError::NotFound)
    ));
    assert!(matches!(
        handle.set_card_background("missing", "none").await,
        Err(CardError::NotFound)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_stage_selection_writes_leave_saved_models_and_backgrounds_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let original = runtime
        .handle()
        .create_card("Stage Card", v2("Stage Card"))
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "create trigger deny_stage_update before update on cards begin select raise(abort, 'PRIVATE-SQL-DETAIL'); end;");
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    assert_store_failure(
        handle
            .set_card_model(&original.id, "vrm", "/fixture.vrm")
            .await
            .unwrap_err(),
    );
    assert_store_failure(
        handle
            .select_card_model(&original.id, "chosen")
            .await
            .unwrap_err(),
    );
    assert_store_failure(
        handle
            .set_card_background(&original.id, "none")
            .await
            .unwrap_err(),
    );
    assert_eq!(handle.card(&original.id).await.unwrap(), Some(original));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dream_preferences_merge_into_the_latest_wrapped_card_without_replaying_consumed_chips() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let document = r#"{
        "spec":"chara_card_v3", "extensions":{"airi":{"dreamState":{"enabled":false}}},
        "data":{"name":"A", "opaque":184467440737095516199, "extensions":{"airi":{
            "dream\u0053tate":{"pendingDreamChips":["moon"],"pendingDreamTimestamp":11,
                "pendingDreamMood":"quiet","afkThresholdMinutes":17,"injectDreamContext":true}
        }}}
    }"#;
    let card = handle.create_card("A", document.into()).await.unwrap();
    activate(&runtime, &card.id).await;
    let before = handle.dream_preferences().await.unwrap().unwrap();
    let mut changed = before.settings;
    changed.enabled = true;
    changed.journaling_threshold = AiriJournalingThreshold::Lush;
    changed.max_sessions_per_day = 24;
    let latest = document.replace(
        r#""pendingDreamChips":["moon"],"pendingDreamTimestamp":11"#,
        r#""vendor":"new","minConversationTurns":7"#,
    );
    handle
        .update_card(&card.id, Some("Renamed"), latest)
        .await
        .unwrap();
    let saved = handle
        .save_dream_preferences(before, changed)
        .await
        .unwrap();
    assert_eq!(saved.name, "Renamed");
    assert_eq!(saved.settings.min_conversation_turns, 7);
    runtime.shutdown().await.unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let reopened = handle.dream_preferences().await.unwrap().unwrap();
    assert_eq!(reopened.settings, saved.settings);
    let raw = handle.export_card(&card.id).await.unwrap();
    assert!(raw.contains("184467440737095516199"));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        doc["extensions"]["airi"]["dreamState"],
        json!({"enabled":false})
    );
    assert_eq!(
        doc["data"]["extensions"]["airi"]["dreamState"],
        json!({
            "enabled":true, "journalingThreshold":"lush", "maxSessionsPerDay":24,
            "pendingDreamMood":"quiet", "afkThresholdMinutes":17, "injectDreamContext":true,
            "vendor":"new", "minConversationTurns":7
        })
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dream_edits_cannot_move_from_the_envelope_to_a_new_canonical_section() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let mut doc = json!({
        "spec":"chara_card_v3", "data":{"name":"A"},
        "extensions":{"airi":{"dreamState":{"enabled":true}}}
    });
    let card = handle.create_card("A", doc.to_string()).await.unwrap();
    activate(&runtime, &card.id).await;
    let before = handle.dream_preferences().await.unwrap().unwrap();
    assert!(before.settings.enabled);
    let mut edit = before.settings;
    edit.enabled = false;
    doc["data"]["extensions"]["airi"]["dreamState"] = json!({"enabled":true});
    let newer = handle
        .update_card(&card.id, None, doc.to_string())
        .await
        .unwrap();
    assert!(matches!(
        handle.save_dream_preferences(before, edit).await,
        Err(CardError::Changed)
    ));
    assert_eq!(handle.card(&card.id).await.unwrap(), Some(newer));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn opaque_envelope_metadata_never_blocks_or_receives_a_new_dream_section() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    for vendor in [json!("private-extension"), json!({"airi":null})] {
        let mut doc = json!({
            "spec":"chara_card_v3", "data":{"name":"A"}, "extensions":vendor
        });
        let card = handle.create_card("A", doc.to_string()).await.unwrap();
        activate(&runtime, &card.id).await;
        let before = handle.dream_preferences().await.unwrap().unwrap();
        let mut edit = before.settings;
        edit.enabled = true;
        handle.save_dream_preferences(before, edit).await.unwrap();
        let raw = handle.export_card(&card.id).await.unwrap();
        doc["data"]["extensions"]["airi"]["dreamState"] = json!({"enabled":true});
        assert_eq!(serde_json::from_str::<Value>(&raw).unwrap(), doc);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn unknown_thresholds_remain_distinct_revisions_and_do_not_mask_invalid_card_fields() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let card = handle.create_card("A", v2("A")).await.unwrap();
    activate(&runtime, &card.id).await;
    // Legacy data already in the profile, not permission to import a bad card.
    let dense = r#"{"spec":"chara_card_v2","data":{"name":"A","extensions":{"airi":{
        "dreamState":{"journalingThreshold":"dense","pendingDreamChips":["moon"]}
    }}}}"#;
    assert!(matches!(
        parse_document(dense),
        Err(CardError::InvalidDocument)
    ));
    fixture(&paths, &format!("UPDATE cards SET document='{dense}'"));
    let before = handle.dream_preferences().await.unwrap().unwrap();
    assert_eq!(
        before.settings.journaling_threshold,
        AiriJournalingThreshold::Balanced
    );
    let mut edit = before.settings;
    edit.journaling_threshold = AiriJournalingThreshold::Lush;
    let newer = dense
        .replace("dense", "sparse")
        .replace(r#","pendingDreamChips":["moon"]"#, "");
    fixture(&paths, &format!("UPDATE cards SET document='{newer}'"));
    assert!(matches!(
        handle.save_dream_preferences(before, edit).await,
        Err(CardError::Changed)
    ));
    assert_eq!(
        handle.card(&card.id).await.unwrap().unwrap().document,
        newer
    );
    let latest = handle.dream_preferences().await.unwrap().unwrap();
    handle.save_dream_preferences(latest, edit).await.unwrap();
    let saved = handle.card(&card.id).await.unwrap().unwrap();
    let doc: Value = serde_json::from_str(&saved.document).unwrap();
    assert_eq!(
        doc["data"]["extensions"]["airi"]["dreamState"],
        json!({"journalingThreshold":"lush"})
    );
    for invalid in [
        dense.replace(r#""dense""#, "17"),
        dense.replace(r#"["moon"]"#, "false"),
        dense.replace(r#""dense""#, r#""dense","enabled":7"#),
    ] {
        fixture(&paths, &format!("UPDATE cards SET document='{invalid}'"));
        assert!(matches!(
            handle.dream_preferences().await,
            Err(CardError::InvalidDocument)
        ));
        assert_eq!(
            handle.card(&card.id).await.unwrap().unwrap().document,
            invalid
        );
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn dream_preferences_reject_touched_and_queued_collisions_even_at_the_displayed_default() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let card = handle.create_card("A", v2("A")).await.unwrap();
    activate(&runtime, &card.id).await;
    let before = handle.dream_preferences().await.unwrap().unwrap();
    let mut sent = before.settings;
    sent.enabled = true;
    let mut queued = sent;
    queued.session_timeout_minutes = 15;
    let mut newer: Value = serde_json::from_str(&card.document).unwrap();
    newer["data"]["extensions"]["airi"]["dreamState"] = json!({
        "sessionTimeoutMinutes": before.settings.session_timeout_minutes
    });
    let stored = handle
        .update_card(&card.id, None, newer.to_string())
        .await
        .unwrap();
    assert!(matches!(
        handle.save_dream_preferences(before.clone(), queued).await,
        Err(CardError::Changed)
    ));
    assert_eq!(handle.card(&card.id).await.unwrap(), Some(stored));
    let saved = handle
        .save_dream_preferences(before.clone(), sent)
        .await
        .unwrap();
    assert!(!before.matches_submission(sent, &saved));
    assert!(!before.can_rebase(sent, queued, &saved));
    let mut independent = sent;
    independent.strict_afk_gating = false;
    assert!(before.can_rebase(sent, independent, &saved));
    let mut invalid = independent;
    invalid.min_conversation_turns = 0;
    assert!(matches!(
        handle.save_dream_preferences(saved.clone(), invalid).await,
        Err(CardError::InvalidDocument)
    ));
    assert_eq!(handle.dream_preferences().await.unwrap(), Some(saved));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn emotion_preferences_mirror_only_edited_slots_without_selecting_a_model() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let mut doc = json!({
        "name":"Flat", "data":{"extensions":{"airi":{"vendor":true}}},
        "extensions":{"airi":{
            "active_state":{"displayModelId":"current"},
            "emotionMappings":{"smile":"Original", "blush":" ", "pout":"remove", "future":"keep"},
            "acting":{"emotionMappings":{"smile":"Old", "blush":"Pink", "pout":"Old pout"},
                "speechMannerismPrompt":"untouched"}
        }}
    });
    let card = handle
        .create_card("Listing", doc.to_string())
        .await
        .unwrap();
    activate(&runtime, &card.id).await;
    let before = handle.emotion_preferences().await.unwrap().unwrap();
    assert_eq!(before.settings.model_id, "current");
    assert_eq!(before.settings.mappings[0], "Original");
    assert_eq!(before.settings.mappings[1], "Pink");
    let mut edited = before.settings.clone();
    edited.model_id = "other".into();
    edited.mappings[0] = "  Bright  ".into();
    edited.mappings[2].clear();
    edited.model_expression_prompt = "  literal {example}\n".into();
    doc["extensions"]["airi"]["acting"]["emotionMappings"]["wink"] = json!("New wink");
    handle
        .update_card(&card.id, None, doc.to_string())
        .await
        .unwrap();
    let saved = handle
        .save_emotion_preferences(before, edited)
        .await
        .unwrap();
    assert!(saved.calibrated);
    assert_eq!(saved.settings.mappings[4], "New wink");
    let airi = &mut doc["extensions"]["airi"];
    airi["acting"]["emotionCalibrationModelId"] = json!("other");
    airi["acting"]["modelExpressionPrompt"] = json!("  literal {example}\n");
    for mappings in ["/emotionMappings", "/acting/emotionMappings"] {
        let map = airi.pointer_mut(mappings).unwrap().as_object_mut().unwrap();
        map.insert("smile".into(), json!("Bright"));
        map.remove("pout");
    }
    let raw = handle.export_card(&card.id).await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&raw).unwrap(), doc);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_vendor_name_cannot_redirect_malformed_wrapped_calibration_to_the_root() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    // Without a spec this data is opaque and the flat draft is legitimate.
    let mut doc = json!({"name":"vendor","data":{"name":"Kira","extensions":{"airi":{
        "acting":{"modelExpressionPrompt":5}
    }}}});
    let card = handle.create_card("Kira", doc.to_string()).await.unwrap();
    activate(&runtime, &card.id).await;
    let before = handle.emotion_preferences().await.unwrap().unwrap();
    let mut edit = before.settings.clone();
    edit.model_expression_prompt = "Only for the flat card".into();
    doc["spec"] = json!("chara_card_v2");
    fixture(&paths, &format!("UPDATE cards SET document='{doc}'"));
    let malformed = handle.card(&card.id).await.unwrap().unwrap();
    assert!(matches!(
        handle.emotion_preferences().await,
        Err(CardError::InvalidDocument)
    ));
    assert!(matches!(
        handle.save_emotion_preferences(before, edit).await,
        Err(CardError::InvalidDocument)
    ));
    assert_eq!(handle.card(&card.id).await.unwrap(), Some(malformed));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn canonical_model_ownership_excludes_envelope_calibration_and_invalidates_a_root_draft() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let mut doc = json!({
        "spec":"chara_card_v2", "data":{"name":"A","extensions":{"airi":{
            "modules":{"speech":{"enabled":true}}
        }}},
        "extensions":{"airi":{"displayModelId":"old", "emotionMappings":{"smile":"Old smile"},
            "acting":{"modelExpressionPrompt":"Old prompt"}}}
    });
    let card = handle.create_card("A", doc.to_string()).await.unwrap();
    activate(&runtime, &card.id).await;
    let before = handle.emotion_preferences().await.unwrap().unwrap();
    assert_eq!(before.settings.model_id, "old");
    assert_eq!(before.settings.mappings[0], "Old smile");
    assert_eq!(before.settings.model_expression_prompt, "Old prompt");
    let mut edited = before.settings.clone();
    edited.mappings[0] = "New smile".to_owned();
    doc["data"]["extensions"]["airi"]["modules"]["displayModelId"] = json!("canonical");
    let newer = handle
        .update_card(&card.id, None, doc.to_string())
        .await
        .unwrap();
    let latest = handle.emotion_preferences().await.unwrap().unwrap();
    assert_eq!(latest.settings.model_id, "canonical");
    assert!(latest.settings.mappings[0].is_empty());
    assert!(latest.settings.model_expression_prompt.is_empty());
    assert!(matches!(
        handle.save_emotion_preferences(before, edited).await,
        Err(CardError::Changed)
    ));
    assert_eq!(handle.card(&card.id).await.unwrap(), Some(newer));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn emotion_preferences_refuse_shadow_only_mapping_conflicts_and_stage_switches() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let mut doc = json!({"name":"First", "extensions":{"airi":{
        "emotionMappings":{"smile":"Visible"}, "acting":{"emotionMappings":{"smile":"Shadow"}}
    }}});
    let card = handle.create_card("First", doc.to_string()).await.unwrap();
    activate(&runtime, &card.id).await;
    let before = handle.emotion_preferences().await.unwrap().unwrap();
    handle
        .update_card(&card.id, Some("Renamed"), doc.to_string())
        .await
        .unwrap();
    let renamed = handle.emotion_preferences().await.unwrap().unwrap();
    assert!(before.same_calibration(&renamed));
    let mut edited = before.settings.clone();
    edited.mappings[0] = "Edit".into();
    edited.model_expression_prompt = "must not be applied".into();
    doc["extensions"]["airi"]["acting"]["emotionMappings"]["smile"] = json!("Other");
    let newer = handle
        .update_card(&card.id, None, doc.to_string())
        .await
        .unwrap();
    let shadowed = handle.emotion_preferences().await.unwrap().unwrap();
    assert_eq!(renamed.settings, shadowed.settings);
    assert!(!renamed.same_calibration(&shadowed));
    assert!(matches!(
        handle
            .save_emotion_preferences(before, edited.clone())
            .await,
        Err(CardError::Changed)
    ));
    assert_eq!(handle.card(&card.id).await.unwrap(), Some(newer));
    let before = handle.emotion_preferences().await.unwrap().unwrap();
    let switched = handle
        .select_card_model(&card.id, "second-model")
        .await
        .unwrap();
    assert!(matches!(
        handle.save_emotion_preferences(before, edited).await,
        Err(CardError::Changed)
    ));
    assert_eq!(handle.card(&card.id).await.unwrap(), Some(switched));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn preferences_cannot_retarget_a_switched_card_or_reopened_profile() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_eq!(handle.dream_preferences().await.unwrap(), None);
    let first = handle.create_card("First", v2("First")).await.unwrap();
    let other = handle.create_card("Other", v2("Other")).await.unwrap();
    activate(&runtime, &first.id).await;
    let draft = handle.dream_preferences().await.unwrap().unwrap();
    let mut edit = draft.settings;
    edit.enabled = true;
    activate(&runtime, &other.id).await;
    assert!(matches!(
        handle.save_dream_preferences(draft.clone(), edit).await,
        Err(CardError::Changed)
    ));
    assert_eq!(handle.card(&other.id).await.unwrap(), Some(other));
    activate(&runtime, &first.id).await;
    runtime.shutdown().await.unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    assert!(matches!(
        handle.save_dream_preferences(draft, edit).await,
        Err(CardError::Changed)
    ));
    assert_eq!(handle.card(&first.id).await.unwrap(), Some(first));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn preferences_reject_ambiguous_or_ill_typed_saved_values_without_repairing_them() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let document = r#"{"name":"A","extensions":{"airi":{
        "emotionMappings":{"smile":"One","sm\u0069le":"Two"},
        "dreamState":{"maxSessionsPerDay":1.5}
    }}}"#;
    let card = handle.create_card("A", document.into()).await.unwrap();
    activate(&runtime, &card.id).await;
    assert!(matches!(
        handle.emotion_preferences().await,
        Err(CardError::InvalidDocument)
    ));
    assert!(matches!(
        handle.dream_preferences().await,
        Err(CardError::InvalidDocument)
    ));
    assert_eq!(handle.card(&card.id).await.unwrap(), Some(card));
    runtime.shutdown().await.unwrap();
}

fn png_chunk(png: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    let mut crc = u32::MAX;
    for &byte in kind.iter().chain(payload) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0_u32.wrapping_sub(crc & 1));
        }
    }
    png.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    png.extend_from_slice(kind);
    png.extend_from_slice(payload);
    png.extend_from_slice(&(!crc).to_be_bytes());
}

// One RGB pixel, with the requested metadata before the compressed scanline.
fn metadata_png(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png_chunk(&mut png, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]);
    for &(kind, payload) in chunks {
        png_chunk(&mut png, kind, payload);
    }
    png_chunk(
        &mut png,
        b"IDAT",
        &[0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0, 0, 3, 1, 1, 0],
    );
    png_chunk(&mut png, b"IEND", &[]);
    png
}

fn card_png(document: &str) -> Vec<u8> {
    metadata_png(&[(b"iTXt", format!("ccv3\0\0\0\0\0{document}").as_bytes())])
}

#[tokio::test]
async fn png_collisions_keep_distinct_opaque_wrapped_and_flat_documents_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let first =
        r#"{ "spec":"chara_card_v2", "data":{"name":"Lain","description":"wired"}, "x":1 }"#;
    let legacy = format!(
        "chara\0{}",
        base64::engine::general_purpose::STANDARD.encode(first)
    );
    let CardImportOutcome::Imported(original) = handle
        .import_card(CardImport::Png(metadata_png(&[(
            b"tEXt",
            legacy.as_bytes(),
        )])))
        .await
        .unwrap()
    else {
        panic!("the legacy name was free")
    };
    assert_eq!(original.name, "Lain");
    let mut wrapped = json!({
        "spec":"chara_card_v3", "name":"envelope owner", "x":{"source":"second"},
        "data":{"name":"Lain", "description":"wired", "extensions":{
            "opaque":[true,null,7], "airi":{"generation":{"known":{"future":["雪", null]}}}
        }}
    });
    let preferred = format!("CcV3\0\0\0\0\0{wrapped}");
    let CardImportOutcome::Renamed(second) = handle
        .import_card(CardImport::Png(metadata_png(&[
            (b"tEXt", legacy.as_bytes()),
            (b"iTXt", preferred.as_bytes()),
        ])))
        .await
        .unwrap()
    else {
        panic!("the wrapped name must collide")
    };
    assert_eq!(second.name, "Lain (2)");
    assert_ne!(original.id, second.id);
    wrapped["data"]["name"] = json!("Lain (2)");
    let mut flat = json!({
        "name":"Lain", "data":{"name":"vendor", "extension":null},
        "extensions":{"vendor":{"name":"unchanged"}}, "x":{"source":"third"}
    });
    let CardImportOutcome::Renamed(third) = handle
        .import_card(CardImport::Png(card_png(&flat.to_string())))
        .await
        .unwrap()
    else {
        panic!("the flat name must collide")
    };
    assert_eq!(third.name, "Lain (3)");
    assert_ne!(original.id, third.id);
    assert_ne!(second.id, third.id);
    flat["name"] = json!("Lain (3)");
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert_eq!(handle.export_card(&original.id).await.unwrap(), first);
    for (card, expected) in [(second, wrapped), (third, flat)] {
        assert_eq!(
            handle
                .card_document(&card.id)
                .await
                .unwrap()
                .unwrap()
                .name(),
            card.name
        );
        let exported = handle.export_card(&card.id).await.unwrap();
        assert_eq!(serde_json::from_str::<Value>(&exported).unwrap(), expected);
    }
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn png_rename_changes_only_the_escaped_name_token_not_opaque_numeric_ids() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let source = r#"{ "spec":"chara_card_v3", "name":"vendor", "id":18446744073709551619, "d\u0061ta": { "tags":["雪"], "n\u0061me":"桜 \"A\" \\" } }"#;
    let CardImportOutcome::Imported(first) = handle
        .import_card(CardImport::Png(card_png(source)))
        .await
        .unwrap()
    else {
        panic!("free name must survive intact")
    };
    let CardImportOutcome::Renamed(copy) = handle
        .import_card(CardImport::Png(card_png(source)))
        .await
        .unwrap()
    else {
        panic!("expected a collision")
    };
    assert_eq!(copy.name, "桜 \"A\" \\ (2)");
    assert_eq!(handle.export_card(&first.id).await.unwrap(), source);
    assert_eq!(
        handle.export_card(&copy.id).await.unwrap(),
        r#"{ "spec":"chara_card_v3", "name":"vendor", "id":18446744073709551619, "d\u0061ta": { "tags":["雪"], "n\u0061me":"桜 \"A\" \\ (2)" } }"#
    );
    assert!(matches!(
        CardImport::from_json_input(r#"{"card":{"name":"one"},"ca\u0072d":{"name":"two"}}"#.into()),
        Err(CardError::InvalidDocument)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn damaged_or_invalid_png_metadata_never_imports_a_fallback_or_partial_card() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let original = handle.create_card("Keep", v2("Keep")).await.unwrap();
    let mut bad_crc = card_png(&v2("Readable"));
    // Change only the metadata CRC, not the JSON bytes.
    let idat = bad_crc.windows(4).position(|w| w == b"IDAT").unwrap();
    bad_crc[idat - 5] ^= 1;
    let mut truncated = card_png(&v2("Incomplete"));
    truncated.truncate(truncated.len() - 12);
    for png in [
        bad_crc,
        truncated,
        metadata_png(&[]),
        card_png("{broken PRIVATE-PAYLOAD"),
        card_png(r#"{"spec":"chara_card_v3","data":{"name":4}}"#),
        card_png(r#"["chara_card_v2","2.0",{"name":"Not an object"}]"#),
        metadata_png(&[
            (b"tEXt", b"chara\0{\"name\":\"Fallback\"}"),
            (b"zTXt", b"ccv3\0\0not zlib"),
        ]),
    ] {
        assert!(matches!(
            handle.import_card(CardImport::Png(png)).await,
            Err(CardError::InvalidPng)
        ));
    }
    assert!(matches!(
        handle
            .import_card(CardImport::Png(card_png(r#"{"name":"   "}"#)))
            .await,
        Err(CardError::MissingName)
    ));
    assert_eq!(handle.cards().await.unwrap(), [original]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_import_bounds_apply_to_both_sources_and_the_final_collision_name() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let mut png = card_png(&v2("Too big"));
    png.resize(CARD_IMPORT_MAX_BYTES + 1, 0);
    assert!(matches!(
        handle.import_card(CardImport::Png(png)).await,
        Err(CardError::TooLarge)
    ));
    let mut document = String::from(r#"{"name":"Sized","opaque":""#);
    document.extend(std::iter::repeat_n(
        'x',
        CARD_IMPORT_MAX_BYTES - document.len() - 2,
    ));
    document.push_str("\"}");
    let mut oversized = document.clone();
    oversized.push(' ');
    assert!(matches!(
        handle.import_card(CardImport::Json(oversized)).await,
        Err(CardError::TooLarge)
    ));
    let CardImportOutcome::Imported(first) = handle
        .import_card(CardImport::Json(document.clone()))
        .await
        .unwrap()
    else {
        panic!("an exact-limit document must be accepted")
    };
    assert_eq!(first.document, document);
    assert!(matches!(
        handle.import_card(CardImport::Json(document)).await,
        Err(CardError::TooLarge)
    ));
    assert_eq!(handle.cards().await.unwrap(), [first]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn png_import_uses_the_embedded_character_document() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let document = json!({
        "spec": "chara_card_v3", "spec_version": "3.0",
        "vendorEnvelope": {"future": [1, "雪"]},
        "data": {"name": "PNG Aria", "nickname": "Ari", "first_mes": "hello from PNG",
            "alternate_greetings": ["", "Welcome!"],
            "extensions": {"vendor": {"unchanged": [1, null, "雪"]},
                "airi": {"generation": {"known": {"contextWidth": 8192, "vendor": "retained"}}}}}
    });
    let CardImportOutcome::Imported(stored) = handle
        .import_card(CardImport::Png(card_png(&document.to_string())))
        .await
        .unwrap()
    else {
        panic!("the PNG card's free name should be retained");
    };
    assert_eq!(stored.name, "PNG Aria");
    assert_eq!(
        handle.export_card(&stored.id).await.unwrap(),
        document.to_string()
    );
    let typed = handle.card_document(&stored.id).await.unwrap().unwrap();
    assert_eq!(typed.spec, CardSpec::V3);
    assert_eq!(typed.name(), "PNG Aria");
    assert_eq!(typed.nickname(), Some("Ari"));
    assert_eq!(typed.data.first_mes, "hello from PNG");
    assert_eq!(typed.alternate_greetings(), ["", "Welcome!"]);
    assert_eq!(
        typed.data.extensions.extra["vendor"]["unchanged"],
        json!([1, null, "雪"])
    );
    assert_eq!(handle.cards().await.unwrap(), [stored]);
    let encoded = base64::engine::general_purpose::STANDARD.encode(document.to_string());
    let CardImportOutcome::Renamed(copy) = handle
        .import_card(CardImport::Png(card_png(&encoded)))
        .await
        .unwrap()
    else {
        panic!("a second PNG import must get a distinct name");
    };
    let mut expected = document;
    expected["data"]["name"] = json!("PNG Aria (2)");
    assert_eq!(
        serde_json::from_str::<Value>(&handle.export_card(&copy.id).await.unwrap()).unwrap(),
        expected
    );
    runtime.shutdown().await.unwrap();
}
