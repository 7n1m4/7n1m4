// SPDX-License-Identifier: MIT
//! Legacy Flutter card CRUD and editor flows exercised through the local
//! runtime card services and a real profile SQLite store.

use anima_core::cards::AiriCompactionStrategy;
use anima_runtime::cards::{CardError, CardImport, CardImportOutcome};
use anima_runtime::{ProfilePaths, Runtime, RuntimeError};
use anima_store::{CardMetadata, Database};
use serde_json::{json, Value};

fn paths(dir: &tempfile::TempDir) -> ProfilePaths {
    ProfilePaths::preview(dir.path()).unwrap()
}

fn v2(name: &str) -> String {
    json!({"spec": "chara_card_v2", "data": {"name": name}}).to_string()
}

fn fixture(paths: &ProfilePaths, sql: &str) {
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    db.with_connection(|conn| {
        conn.execute_batch(sql)?;
        Ok(())
    })
    .unwrap();
}

fn assert_store_failure(error: CardError) {
    assert!(matches!(error, CardError::Runtime(RuntimeError::Store)));
    let message = format!("{error:?}: {error}");
    assert!(!message.contains("PRIVATE-SQL-DETAIL"));
}

#[tokio::test]
async fn raw_document_export_matches_stored_text_without_typed_rewrite() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let document = json!({
        "spec": "chara_card_v3", "spec_version": "3.0",
        "unknownTopLevelKey": {"keep": [null, "雪", 42]},
        "data": {
            "name": "Card One", "description": "A seeded description",
            "system_prompt": "You are a helpful assistant.",
            "personality": "cheerful", "scenario": "a coffee shop",
            "greetings": ["Hello there!"],
            "extensions": {"airi": {
                "generation": {"known": {"maxTokens": 256, "temperature": 0.9}},
                "liked": false
            }}
        }
    });
    let created = handle
        .create_card("Card One", document.to_string())
        .await
        .unwrap();
    assert_eq!(
        handle.export_card(&created.id).await.unwrap(),
        document.to_string()
    );
    let typed = handle.card_document(&created.id).await.unwrap().unwrap();
    assert_eq!(typed.name(), "Card One");
    assert_eq!(typed.data.description, "A seeded description");
    assert_eq!(typed.data.system_prompt, "You are a helpful assistant.");
    assert_eq!(typed.data.personality, "cheerful");
    assert_eq!(typed.data.scenario, "a coffee shop");
    let generation = typed.airi_extension().unwrap().generation.as_ref().unwrap();
    assert_eq!(generation.known.as_ref().unwrap().max_tokens, Some(256.0));
    assert_eq!(generation.known.as_ref().unwrap().temperature, Some(0.9));
    assert_eq!(
        handle.export_card(&created.id).await.unwrap(),
        document.to_string()
    );
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(
        reopened.handle().export_card(&created.id).await.unwrap(),
        document.to_string()
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_update_preserves_identity_and_other_cards() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let original = handle
        .create_card("Card One", v2("Card One"))
        .await
        .unwrap();
    let other = handle
        .create_card("Card Two", v2("Card Two"))
        .await
        .unwrap();
    let mut draft: Value = serde_json::from_str(&original.document).unwrap();
    draft["data"]["description"] = json!("Updated celestial companion");
    let saved = handle
        .update_card(&original.id, None, draft.to_string())
        .await
        .unwrap();
    assert_eq!(saved.id, original.id);
    assert_eq!(saved.created_at, original.created_at);
    assert_eq!(saved.name, "Card One");
    assert_eq!(
        serde_json::from_str::<Value>(&saved.document).unwrap(),
        draft
    );
    assert_eq!(handle.card(&other.id).await.unwrap(), Some(other.clone()));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let persisted: Value =
        serde_json::from_str(&handle.card(&original.id).await.unwrap().unwrap().document).unwrap();
    assert_eq!(
        persisted["data"]["description"],
        "Updated celestial companion"
    );
    assert_eq!(handle.card(&other.id).await.unwrap(), Some(other));
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_update_keeps_the_original_card_until_retry() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let original = handle
        .create_card("Card One", v2("Card One"))
        .await
        .unwrap();
    let liked = CardMetadata {
        liked: true,
        bookmarked: true,
    };
    assert_eq!(
        handle.set_card_metadata(&original.id, liked).await.unwrap(),
        liked
    );
    for invalid in ["", "{not json", "\"just a string\"", "{}"] {
        let error = handle
            .update_card(&original.id, None, invalid.into())
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            CardError::MissingDocument
                | CardError::InvalidJson
                | CardError::ObjectRequired
                | CardError::InvalidDocument
        ));
        assert_eq!(
            handle.card(&original.id).await.unwrap(),
            Some(original.clone())
        );
        assert_eq!(handle.card_metadata(&original.id).await.unwrap(), liked);
    }
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "create trigger deny_card_update before update on cards begin select raise(abort, 'PRIVATE-SQL-DETAIL'); end;");
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let mut draft: Value = serde_json::from_str(&original.document).unwrap();
    draft["data"]["description"] = json!("New desc");
    assert_store_failure(
        handle
            .update_card(&original.id, None, draft.to_string())
            .await
            .unwrap_err(),
    );
    assert_eq!(
        handle.card(&original.id).await.unwrap(),
        Some(original.clone())
    );
    assert_eq!(handle.card_metadata(&original.id).await.unwrap(), liked);
    assert!(handle
        .card_document(&original.id)
        .await
        .unwrap()
        .unwrap()
        .data
        .description
        .is_empty());
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "drop trigger deny_card_update;");
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let saved = handle
        .update_card(&original.id, None, draft.to_string())
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&saved.document).unwrap()["data"]["description"],
        "New desc"
    );
    assert_eq!(handle.card_metadata(&original.id).await.unwrap(), liked);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn create_guards_reject_blank_names_and_invalid_documents() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    for name in ["", "   "] {
        assert!(matches!(
            handle.create_card(name, v2("Named")).await,
            Err(CardError::MissingName)
        ));
    }
    for (document, expected) in [
        ("", "missing"),
        ("{not json", "json"),
        ("\"just a string\"", "object"),
        ("[1,2,3]", "object"),
        ("{}", "schema"),
        (
            r#"{"spec":"chara_card_v2","data":{"name":"Named","extensions":{"airi":{"generation":{"known":{"maxTokens":"lots"}}}}}}"#,
            "schema",
        ),
        (
            r#"{"spec":"chara_card_v2","data":{"name":"Named","extensions":{"airi":{"generation":{"compaction":{"strategy":"explode"}}}}}}"#,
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
    let created = handle
        .create_card("Nova Create", v2("Nova Create"))
        .await
        .unwrap();
    assert_eq!(created.name, "Nova Create");
    assert_eq!(handle.cards().await.unwrap(), [created]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn create_and_import_produce_distinct_listable_cards() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    assert!(handle.cards().await.unwrap().is_empty());
    let created = handle
        .create_card("Neko Alpha", v2("Neko Alpha"))
        .await
        .unwrap();
    let CardImportOutcome::Imported(imported) = handle
        .import_card(CardImport::Json(
            json!({"spec":"chara_card_v2","data":{"name":"Luna Import"}}).to_string(),
        ))
        .await
        .unwrap()
    else {
        panic!("a free import name must not be renamed");
    };
    let CardImportOutcome::Renamed(second) = handle
        .import_card(CardImport::Json(v2("Neko Alpha")))
        .await
        .unwrap()
    else {
        panic!("a duplicate import name must be renamed");
    };
    assert_eq!(second.name, "Neko Alpha (2)");
    let listed = handle.cards().await.unwrap();
    let names: Vec<&str> = listed.iter().map(|card| card.name.as_str()).collect();
    assert!(names.contains(&"Neko Alpha"));
    assert!(names.contains(&"Luna Import"));
    assert!(names.contains(&"Neko Alpha (2)"));
    assert_eq!(listed.len(), 3);
    assert!(listed.contains(&created));
    assert!(listed.contains(&imported));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn deletion_is_idempotent_and_failed_deletion_retains_the_card() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let target = handle
        .create_card("Card One", v2("Card One"))
        .await
        .unwrap();
    let keeper = handle
        .create_card("Card Two", v2("Card Two"))
        .await
        .unwrap();
    assert_eq!(
        handle
            .set_card_metadata(
                &target.id,
                CardMetadata {
                    liked: true,
                    bookmarked: false
                }
            )
            .await
            .unwrap(),
        CardMetadata {
            liked: true,
            bookmarked: false
        }
    );
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "create trigger deny_metadata_delete before delete on card_metadata begin select raise(abort, 'PRIVATE-SQL-DETAIL'); end;");
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_store_failure(handle.delete_card(&target.id).await.unwrap_err());
    let still_listed = handle.cards().await.unwrap();
    assert!(still_listed.iter().any(|card| card.id == target.id));
    assert!(still_listed.iter().any(|card| card.id == keeper.id));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "drop trigger deny_metadata_delete;");
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert!(handle.delete_card(&target.id).await.unwrap());
    assert!(!handle.delete_card(&target.id).await.unwrap());
    assert_eq!(handle.cards().await.unwrap(), [keeper]);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_pages_are_newest_first_with_numeric_keyset_cursors() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let mut ids = Vec::new();
    for name in ["Card One", "Card Two", "Card Three"] {
        ids.push(handle.create_card(name, v2(name)).await.unwrap().id);
    }
    runtime.shutdown().await.unwrap();
    drop(runtime);
    fixture(&paths, "update cards set updated_at = 100;");
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let first = handle.cards_page(1, None).await.unwrap();
    assert_eq!(first.records.len(), 1);
    let cursor = first.next.unwrap();
    assert_eq!(cursor.updated_at, 100);
    assert!(cursor.row_id > 0);
    let mut seen = vec![first.records[0].id.clone()];
    let mut cursor = Some(cursor);
    while let Some(boundary) = cursor {
        let page = handle.cards_page(1, Some(boundary)).await.unwrap();
        for record in &page.records {
            assert!(!seen.contains(&record.id));
            seen.push(record.id.clone());
        }
        cursor = page.next;
    }
    let mut expected = ids;
    expected.reverse();
    assert_eq!(seen, expected);
    assert!(handle.cards_page(0, None).await.unwrap().records.is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn metadata_flags_are_isolated_per_card_and_survive_reload() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let one = handle
        .create_card("Card One", v2("Card One"))
        .await
        .unwrap();
    let two = handle
        .create_card("Card Two", v2("Card Two"))
        .await
        .unwrap();
    assert_eq!(
        handle.card_metadata(&one.id).await.unwrap(),
        CardMetadata::default()
    );
    let liked = CardMetadata {
        liked: true,
        bookmarked: false,
    };
    assert_eq!(
        handle
            .set_card_metadata(&format!(" {} \t", one.id), liked)
            .await
            .unwrap(),
        liked
    );
    assert_eq!(
        handle
            .set_card_metadata(
                &two.id,
                CardMetadata {
                    liked: false,
                    bookmarked: true
                }
            )
            .await
            .unwrap(),
        CardMetadata {
            liked: false,
            bookmarked: true
        }
    );
    assert_eq!(handle.card_metadata(&one.id).await.unwrap(), liked);
    assert_eq!(
        handle.card_metadata(&two.id).await.unwrap(),
        CardMetadata {
            liked: false,
            bookmarked: true
        }
    );
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert_eq!(handle.card_metadata(&one.id).await.unwrap(), liked);
    assert!(!handle.card_metadata(&one.id).await.unwrap().bookmarked);
    assert_eq!(
        handle.card_metadata(&two.id).await.unwrap(),
        CardMetadata {
            liked: false,
            bookmarked: true
        }
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn outfit_selection_applies_only_to_the_target_card() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    let document = json!({
        "spec": "chara_card_v3", "data": {"name": "Outfit Card", "extensions": {"airi": {
            "outfits": [
                {"id": "casual", "name": "Casual", "defaultEnabled": true, "vendor": {"keep": true}},
                {"id": "formal", "name": "Formal", "meshes": ["jacket", "pants"]}
            ]
        }}}
    });
    let target = handle
        .create_card("Outfit Card", document.to_string())
        .await
        .unwrap();
    let other = handle.create_card("Other", v2("Other")).await.unwrap();
    let selected = handle.set_card_outfit(&target.id, "formal").await.unwrap();
    let saved: Value = serde_json::from_str(&selected.document).unwrap();
    assert_eq!(
        saved["data"]["extensions"]["airi"]["outfits"][0]["id"],
        "casual"
    );
    assert_eq!(
        saved["data"]["extensions"]["airi"]["outfits"][0]["defaultEnabled"],
        false
    );
    assert_eq!(
        saved["data"]["extensions"]["airi"]["outfits"][0]["vendor"],
        json!({"keep": true})
    );
    assert_eq!(
        saved["data"]["extensions"]["airi"]["outfits"][1]["defaultEnabled"],
        true
    );
    assert_eq!(
        saved["data"]["extensions"]["airi"]["outfits"][1]["meshes"],
        json!(["jacket", "pants"])
    );
    assert_eq!(selected.name, "Outfit Card");
    assert!(matches!(
        handle.set_card_outfit(&target.id, "missing").await,
        Err(CardError::InvalidDocument)
    ));
    assert_eq!(
        handle.card(&target.id).await.unwrap(),
        Some(selected.clone())
    );
    assert_eq!(handle.card(&other.id).await.unwrap(), Some(other));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn unknown_and_blank_card_identifiers_are_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(paths(&dir)).unwrap();
    let handle = runtime.handle();
    assert!(handle.card("missing-1").await.unwrap().is_none());
    assert!(handle.card_document("missing-1").await.unwrap().is_none());
    assert!(handle.card("   ").await.is_err());
    assert!(matches!(
        handle.card("   ").await,
        Err(CardError::MissingId)
    ));
    assert!(matches!(
        handle.export_card("missing-1").await,
        Err(CardError::NotFound)
    ));
    assert!(matches!(handle.delete_card("missing-1").await, Ok(false)));
    let card = handle
        .create_card("Card One", v2("Card One"))
        .await
        .unwrap();
    assert!(matches!(
        handle.set_card_outfit("missing-1", "formal").await,
        Err(CardError::NotFound)
    ));
    assert_eq!(handle.card(&card.id).await.unwrap(), Some(card));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn typed_document_edits_persist_generation_and_compaction_values() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let original = handle
        .create_card(
            "Generation",
            json!({"spec": "chara_card_v3", "data": {"name": "Generation"}}).to_string(),
        )
        .await
        .unwrap();
    let mut draft: Value = serde_json::from_str(&original.document).unwrap();
    draft["data"]["extensions"] = json!({"airi": {"generation": {
        "known": {"maxTokens": 512, "temperature": 0.5},
        "compaction": {"strategy": "prune"}
    }}});
    let saved = handle
        .update_card(&original.id, None, draft.to_string())
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let loaded = handle.card_document(&original.id).await.unwrap().unwrap();
    let generation = loaded
        .airi_extension()
        .unwrap()
        .generation
        .as_ref()
        .unwrap();
    assert_eq!(generation.known.as_ref().unwrap().max_tokens, Some(512.0));
    assert_eq!(generation.known.as_ref().unwrap().temperature, Some(0.5));
    assert_eq!(
        generation.compaction.as_ref().unwrap().strategy,
        Some(AiriCompactionStrategy::Prune)
    );
    assert_eq!(
        serde_json::from_str::<Value>(&saved.document).unwrap(),
        draft
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_listing_failure_is_visible_and_never_invents_rows() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let card = handle
        .create_card("Card One", v2("Card One"))
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let db_path = paths.data.join("airi.sqlite");
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let db = Database::open(&db_path).unwrap();
    db.with_connection(|conn| {
        conn.execute_batch("alter table cards rename to cards_unavailable;")?;
        Ok(())
    })
    .unwrap();
    assert_store_failure(handle.cards().await.unwrap_err());
    assert_store_failure(handle.card(&card.id).await.unwrap_err());
    db.with_connection(|conn| {
        conn.execute_batch("alter table cards_unavailable rename to cards;")?;
        Ok(())
    })
    .unwrap();
    assert_eq!(handle.cards().await.unwrap(), [card]);
    runtime.shutdown().await.unwrap();
}
