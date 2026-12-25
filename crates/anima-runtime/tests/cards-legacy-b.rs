// SPDX-License-Identifier: MIT
//! Legacy daemon/gateway card verbs re-expressed as local runtime card,
//! metadata, outfit, pagination, and session-scope operations.

use anima_core::cards::AiriCompactionStrategy;
use anima_runtime::cards::CardError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::CardMetadata;
use serde_json::{json, Value};

fn paths(dir: &tempfile::TempDir) -> ProfilePaths {
    ProfilePaths::preview(dir.path()).unwrap()
}

fn v2(name: &str) -> String {
    json!({"spec": "chara_card_v2", "data": {"name": name}}).to_string()
}

#[tokio::test]
async fn outfit_without_name_keeps_empty_name_and_meshes_through_selection() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let document = json!({
        "spec": "chara_card_v2",
        "data": {
            "name": "Untitled Subject",
            "extensions": {
                "airi": {
                    "outfits": [
                        {"id": "base", "name": "Base", "meshes": ["body"], "defaultEnabled": true},
                        {"id": "overlay", "meshes": ["ribbon", "glasses"]}
                    ]
                }
            }
        }
    });
    let card = handle
        .create_card("Untitled Subject", document.to_string())
        .await
        .unwrap();
    let selected = handle.set_card_outfit(&card.id, "overlay").await.unwrap();
    let saved: Value = serde_json::from_str(&selected.document).unwrap();
    let outfits = saved["data"]["extensions"]["airi"]["outfits"]
        .as_array()
        .unwrap();
    // The unnamed outfit keeps its meshes and is selected without inventing a name.
    assert_eq!(outfits[1]["id"], "overlay");
    assert_eq!(outfits[1]["meshes"], json!(["ribbon", "glasses"]));
    assert!(outfits[1]
        .get("name")
        .map(|v| v.is_null() || v.as_str() == Some(""))
        .unwrap_or(true));
    assert_eq!(outfits[1]["defaultEnabled"], true);
    assert_eq!(outfits[0]["defaultEnabled"], false);
    // Matching an unknown outfit id is rejected without changing the document.
    assert!(matches!(
        handle.set_card_outfit(&card.id, "unknown").await,
        Err(CardError::InvalidDocument)
    ));
    assert_eq!(handle.card(&card.id).await.unwrap(), Some(selected.clone()));
    // A malformed outfit list is rejected as a whole without touching sibling data.
    let malformed = json!({
        "spec": "chara_card_v2",
        "data": {
            "name": "Malformed Subject",
            "extensions": {
                "airi": {
                    "outfits": [
                        {"id": "dup", "name": "One", "meshes": ["body"]},
                        {"id": "dup", "name": "Two", "meshes": ["ribbon"]},
                    ],
                    "sibling": {"keep": true}
                }
            }
        }
    });
    let broken = handle
        .create_card("Malformed Subject", malformed.to_string())
        .await
        .unwrap();
    assert!(matches!(
        handle.set_card_outfit(&broken.id, "dup").await,
        Err(CardError::InvalidDocument)
    ));
    let unchanged = handle.card(&broken.id).await.unwrap().unwrap();
    let unchanged_doc: Value = serde_json::from_str(&unchanged.document).unwrap();
    assert_eq!(unchanged_doc, malformed);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_metadata_defaults_false_and_survives_reload() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let card = handle.create_card("Aria", v2("Aria")).await.unwrap();
    assert_eq!(
        handle.card_metadata(&card.id).await.unwrap(),
        CardMetadata::default()
    );
    let flags = CardMetadata {
        liked: true,
        bookmarked: false,
    };
    assert_eq!(
        handle
            .set_card_metadata(&format!("  {}\t", card.id), flags)
            .await
            .unwrap(),
        flags
    );
    assert_eq!(handle.card_metadata(&card.id).await.unwrap(), flags);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(
        reopened.handle().card_metadata(&card.id).await.unwrap(),
        flags
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_keyset_cursor_is_numeric_and_page_exhaustion_omits_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    for name in ["Card One", "Card Two", "Card Three"] {
        handle.create_card(name, v2(name)).await.unwrap();
    }
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let page = handle.cards_page(2, None).await.unwrap();
    assert_eq!(page.records.len(), 2);
    let cursor = page.next.unwrap();
    assert!(cursor.updated_at >= 0);
    assert!(cursor.row_id > 0);
    let remainder = handle.cards_page(2, Some(cursor)).await.unwrap();
    assert_eq!(remainder.records.len(), 1);
    assert!(remainder.next.is_none());
    assert!(handle.cards_page(0, None).await.unwrap().records.is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_create_update_delete_round_trip_preserves_document() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let document = json!({
        "spec": "chara_card_v3",
        "data": {"name": "Lain", "description": "wired"},
        "extensions": {"airi": {"model": "vrm"}},
        "x_unknown": {"nested": [1, 2, 3]}
    });
    let created = handle
        .create_card("Lain", document.to_string())
        .await
        .unwrap();
    assert_eq!(handle.cards().await.unwrap().len(), 1);
    let stored: Value =
        serde_json::from_str(&handle.card(&created.id).await.unwrap().unwrap().document).unwrap();
    assert_eq!(stored, document);
    assert_eq!(stored["x_unknown"]["nested"][2], 3);
    assert!(stored["data"].get("x_unknown").is_none());
    let replaced =
        json!({"spec": "chara_card_v2", "data": {"name": "New", "x_extra": true}}).to_string();
    let updated = handle
        .update_card(&created.id, None, replaced.clone())
        .await
        .unwrap();
    assert_eq!(updated.name, "Lain");
    let updated_stored: Value =
        serde_json::from_str(&handle.card(&created.id).await.unwrap().unwrap().document).unwrap();
    assert_eq!(
        updated_stored,
        serde_json::from_str::<Value>(&replaced).unwrap()
    );
    assert_eq!(updated_stored["data"]["x_extra"], true);
    assert!(updated_stored.get("x_extra").is_none());
    assert!(updated_stored.get("x_unknown").is_none());
    let typed = handle.card_document(&created.id).await.unwrap().unwrap();
    assert_eq!(typed.name(), "New");
    assert!(typed.data.extra.contains_key("x_extra"));
    assert!(handle.delete_card(&created.id).await.unwrap());
    assert!(!handle.delete_card(&created.id).await.unwrap());
    assert!(handle.card(&created.id).await.unwrap().is_none());
    assert!(handle.cards().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_detail_save_guards_reject_invalid_max_tokens_and_compaction_strategy() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(&dir);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let card = handle
        .create_card("Named Card", v2("Named Card"))
        .await
        .unwrap();
    let bad_tokens: Value = serde_json::from_str(
        r#"{"spec":"chara_card_v3","data":{"name":"Named Card","extensions":{"airi":{"generation":{"known":{"maxTokens":"lots"}}}}}}"#,
    )
    .unwrap();
    assert!(matches!(
        handle
            .update_card(&card.id, None, bad_tokens.to_string())
            .await,
        Err(CardError::InvalidDocument)
    ));
    let bad_strategy: Value = serde_json::from_str(
        r#"{"spec":"chara_card_v3","data":{"name":"Named Card","extensions":{"airi":{"generation":{"compaction":{"strategy":"explode"}}}}}}"#,
    )
    .unwrap();
    assert!(matches!(
        handle
            .update_card(&card.id, None, bad_strategy.to_string())
            .await,
        Err(CardError::InvalidDocument)
    ));
    let mut strategy: Value = serde_json::from_str(&card.document).unwrap();
    strategy["data"]["extensions"] =
        json!({"airi": {"generation": {"compaction": {"strategy": "prune"}}}});
    let saved = handle
        .update_card(&card.id, None, strategy.to_string())
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let document = handle.card_document(&card.id).await.unwrap().unwrap();
    let compaction = document
        .airi_extension()
        .unwrap()
        .generation
        .as_ref()
        .unwrap()
        .compaction
        .as_ref()
        .unwrap();
    assert_eq!(compaction.strategy, Some(AiriCompactionStrategy::Prune));
    assert_eq!(
        serde_json::from_str::<Value>(&saved.document).unwrap()["data"]["extensions"]["airi"]
            ["generation"]["compaction"]["strategy"],
        "prune"
    );
    reopened.shutdown().await.unwrap();
}
