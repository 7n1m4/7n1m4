// SPDX-License-Identifier: MIT

//! Runtime-owned card documents, model catalog, stickers, cache paths and acting cues.

use anima_core::acting::CueParser;
use anima_core::settings::StageModelSettings;
use anima_runtime::cards::CardError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, StickerRepo};
use anima_types::{CatalogDescriptor, CatalogFormat, CueKind};
use serde_json::{json, Value};
use tempfile::TempDir;

fn profile() -> (TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

async fn open(paths: &ProfilePaths) -> Runtime {
    let paths = paths.clone();
    tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn card_document_update_preserves_siblings_and_updates_both_mirrors() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    let document = serde_json::to_string(&json!({
        "spec": "chara_card_v2",
        "data": {
            "name": "Kira",
            "description": "wired",
            "extensions": {
                "airi": {
                    "acting": {
                        "emotionMappings": { "smile": "happy" }
                    },
                    "keepMe": "airi-sibling"
                }
            }
        },
        "extensions": {
            "airi": { "vrm": { "source": "file", "file": "/models/k.vrm" } },
            "other": "keep-root"
        }
    }))
    .unwrap();

    let card = handle.create_card("Kira", document).await.unwrap();

    let next = serde_json::to_string(&json!({
        "spec": "chara_card_v2",
        "data": {
            "name": "Kira v2",
            "description": "wired",
            "extensions": {
                "airi": {
                    "acting": {
                        "emotionMappings": { "blush": "joy" }
                    },
                    "keepMe": "airi-sibling"
                }
            }
        },
        "extensions": {
            "airi": { "other": "keep-root" },
            "other": "keep-root"
        }
    }))
    .unwrap();

    let updated = handle.update_card(&card.id, None, next).await.unwrap();
    // None keeps the existing listing name.
    assert_eq!(updated.name, "Kira");

    let stored: Value = serde_json::from_str(&updated.document).unwrap();
    assert_eq!(stored["data"]["name"], "Kira v2");
    // Siblings stay verbatim in both AIRI mirrors.
    assert_eq!(stored["extensions"]["other"], "keep-root");
    assert_eq!(
        stored["data"]["extensions"]["airi"]["keepMe"],
        "airi-sibling"
    );
    assert_eq!(
        stored["data"]["extensions"]["airi"]["acting"]["emotionMappings"],
        json!({ "blush": "joy" })
    );
    assert_eq!(stored["extensions"]["airi"]["other"], "keep-root");

    // Invalid JSON is rejected without writing anything; the fixed error text
    // never echoes caller input.
    let bad = handle.update_card(&card.id, None, "not json".into()).await;
    assert!(matches!(bad, Err(CardError::InvalidJson)));
    let err_text = bad.unwrap_err().to_string();
    assert!(!err_text.contains("not json"));
    let unchanged = handle.card(&card.id).await.unwrap().unwrap();
    assert_eq!(unchanged.document, updated.document);

    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn model_and_background_selection_write_both_mirrors_and_clear_stale_kinds() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    let card = handle
        .create_card(
            "Kira",
            r#"{"spec":"chara_card_v2","data":{"name":"Kira"}}"#.into(),
        )
        .await
        .unwrap();

    handle
        .set_card_model(&card.id, "tachie", "/private/tachie.png")
        .await
        .unwrap();
    let stored: Value =
        serde_json::from_str(&handle.card(&card.id).await.unwrap().unwrap().document).unwrap();
    let inline = &stored["extensions"]["airi"]["tachie"];
    assert_eq!(
        *inline,
        json!({ "source": "file", "file": "/private/tachie.png" })
    );
    assert_eq!(
        stored["extensions"]["airi"]["active_state"]["displayModelId"],
        ""
    );
    assert_eq!(
        stored["extensions"]["airi"]["modules"]["displayModelId"],
        ""
    );
    assert_eq!(&stored["data"]["extensions"]["airi"]["tachie"], inline);
    assert_eq!(
        stored["data"]["extensions"]["airi"]["active_state"]["displayModelId"],
        ""
    );
    assert_eq!(
        stored["data"]["extensions"]["airi"]["modules"]["displayModelId"],
        ""
    );

    // Selecting a catalog id clears every inline descriptor and records the
    // catalog id in both mirrors.
    handle
        .select_card_model(&card.id, "catalog-1")
        .await
        .unwrap();
    let stored: Value =
        serde_json::from_str(&handle.card(&card.id).await.unwrap().unwrap().document).unwrap();
    assert!(stored["extensions"]["airi"].get("tachie").is_none());
    assert!(stored["data"]["extensions"]["airi"].get("tachie").is_none());
    assert_eq!(
        stored["extensions"]["airi"]["active_state"]["displayModelId"],
        "catalog-1"
    );
    assert_eq!(
        stored["extensions"]["airi"]["modules"]["displayModelId"],
        "catalog-1"
    );
    assert_eq!(
        stored["data"]["extensions"]["airi"]["active_state"]["displayModelId"],
        "catalog-1"
    );
    assert_eq!(
        stored["data"]["extensions"]["airi"]["modules"]["displayModelId"],
        "catalog-1"
    );

    handle.set_card_background(&card.id, "bg-2").await.unwrap();
    let stored: Value =
        serde_json::from_str(&handle.card(&card.id).await.unwrap().unwrap().document).unwrap();
    assert_eq!(
        stored["extensions"]["airi"]["active_state"]["activeBackgroundId"],
        "bg-2"
    );
    assert_eq!(
        stored["extensions"]["airi"]["modules"]["activeBackgroundId"],
        "bg-2"
    );
    assert_eq!(
        stored["data"]["extensions"]["airi"]["active_state"]["activeBackgroundId"],
        "bg-2"
    );
    assert_eq!(
        stored["data"]["extensions"]["airi"]["modules"]["activeBackgroundId"],
        "bg-2"
    );

    // Blank paths and unsupported kinds are rejected without writing; each
    // refusal leaves the latest background and both model mirrors intact.
    assert!(matches!(
        handle.set_card_model(&card.id, "vrm", "   ").await,
        Err(CardError::InvalidDocument)
    ));
    let after_blank: Value =
        serde_json::from_str(&handle.card(&card.id).await.unwrap().unwrap().document).unwrap();
    assert_eq!(after_blank, stored);
    assert_eq!(
        after_blank["extensions"]["airi"]["active_state"]["activeBackgroundId"],
        "bg-2"
    );
    assert_eq!(
        after_blank["extensions"]["airi"]["modules"]["displayModelId"],
        "catalog-1"
    );
    assert_eq!(
        after_blank["data"]["extensions"]["airi"]["active_state"]["activeBackgroundId"],
        "bg-2"
    );
    assert_eq!(
        after_blank["data"]["extensions"]["airi"]["modules"]["displayModelId"],
        "catalog-1"
    );

    assert!(matches!(
        handle.set_card_model(&card.id, "bust", "/x.vrm").await,
        Err(CardError::InvalidDocument)
    ));
    let after_bust: Value =
        serde_json::from_str(&handle.card(&card.id).await.unwrap().unwrap().document).unwrap();
    assert_eq!(after_bust, stored);
    assert_eq!(
        after_bust["extensions"]["airi"]["active_state"]["activeBackgroundId"],
        "bg-2"
    );
    assert_eq!(
        after_bust["extensions"]["airi"]["modules"]["displayModelId"],
        "catalog-1"
    );
    assert_eq!(
        after_bust["data"]["extensions"]["airi"]["active_state"]["activeBackgroundId"],
        "bg-2"
    );
    assert_eq!(
        after_bust["data"]["extensions"]["airi"]["modules"]["displayModelId"],
        "catalog-1"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn catalog_entries_keep_format_aliases_and_fields() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    let entries: Vec<CatalogDescriptor> = vec![
        serde_json::from_value(json!({
            "id": "vrm-1", "name": "Vrm One", "format": "vrm",
            "source": "file", "file": "/models/vrm-1.vrm", "url": ""
        }))
        .unwrap(),
        serde_json::from_value(json!({
            "id": "inochi-2", "name": "Inochi Two", "format": "inochi2d",
            "source": "url", "file": "", "url": "https://example.invalid/l2"
        }))
        .unwrap(),
        // A retired renderer format still reads as VRM, never as an error.
        serde_json::from_value(json!({
            "id": "legacy-3", "name": "Legacy Three", "format": "pmd",
            "source": "file", "file": "/models/pmd-3.pmd", "url": ""
        }))
        .unwrap(),
    ];

    handle
        .update::<StageModelSettings>(move |models| {
            models.model_id = "inochi-2".into();
            models.catalog = entries;
        })
        .await
        .unwrap();

    let saved = handle.settings::<StageModelSettings>().await.unwrap();
    assert_eq!(saved.catalog.len(), 3);
    assert_eq!(saved.catalog[0].format, CatalogFormat::Vrm);
    assert_eq!(saved.catalog[1].format, CatalogFormat::Inochi2d);
    assert_eq!(saved.catalog[2].format, CatalogFormat::Vrm);

    // Filtering by format keeps only matching entries (the runtime keeps the
    // whole catalog; the client owns the filter UI).
    let vrm_only: Vec<&CatalogDescriptor> = saved
        .catalog
        .iter()
        .filter(|entry| entry.format == CatalogFormat::Vrm)
        .collect();
    assert_eq!(vrm_only.len(), 2);
    assert_eq!(vrm_only[0].id, "vrm-1");
    assert_eq!(vrm_only[1].id, "legacy-3");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn sticker_rows_round_trip_and_delete_is_idempotent() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(&directory.path().join("stickers.sqlite")).unwrap();
    let repo = StickerRepo::new(db);

    repo.put("a", "A", &[1], None, None, None).unwrap();
    repo.put(
        "b",
        "B",
        &[2],
        Some("lbl"),
        Some("card-a"),
        Some("image/png"),
    )
    .unwrap();

    let list = repo.list().unwrap();
    assert_eq!(list.len(), 2);
    // Newest first.
    assert_eq!(list[0].id, "b");
    assert_eq!(list[0].label.as_deref(), Some("lbl"));
    assert_eq!(list[0].character_id.as_deref(), Some("card-a"));
    assert_eq!(list[0].mime_type.as_deref(), Some("image/png"));

    let stored = repo.get("b").unwrap().unwrap();
    assert_eq!(stored.data, &[2]);

    assert!(repo.delete("b").unwrap());
    assert_eq!(repo.get("b").unwrap(), None);
    // Deleting an already-gone row is idempotent.
    assert!(!repo.delete("b").unwrap());
    assert_eq!(repo.list().unwrap().len(), 1);
}

#[tokio::test]
async fn expression_cue_parsing_clamps_intensity_durations_and_rejects_unsafe_tags() {
    let cues = CueParser::default().feed("<|ACT:emotion=joy,intensity=2.5,duration=90|>", false);
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].intensity, 1.0);
    // Duration above 60 seconds is ignored.
    assert_eq!(cues[0].duration_ms, None);

    let cues =
        CueParser::default().feed("<|ACT:motion=wave,intensity=-1,duration_ms=999999|>", false);
    assert_eq!(cues[0].intensity, 0.0);
    assert_eq!(cues[0].duration_ms, Some(60_000));

    // Non-finite intensity keeps the default rather than being accepted.
    let cues = CueParser::default().feed("<|ACT:vfx=sparkle,intensity=NaN|>", false);
    assert_eq!(cues[0].intensity, 0.7);

    // Whitespace-only and numeric-only tags are never executable cues.
    assert!(CueParser::default()
        .feed("<|ACT:emotion=  |>", false)
        .is_empty());
    assert!(CueParser::default()
        .feed("<|ACT:emotion=7|>", false)
        .is_empty());

    let cues = CueParser::default().feed(
        "<|ACT:emotion=happy|><|ACT:motion=wave|><|ACT:vfx=sparkle|>",
        false,
    );
    assert_eq!(cues[0].kind, CueKind::Emotion);
    assert_eq!(cues[1].kind, CueKind::Motion);
    assert_eq!(cues[2].kind, CueKind::Vfx);
    assert_eq!(cues[0].tag, "happy");
    assert_eq!(cues[1].tag, "wave");
    assert_eq!(cues[2].tag, "sparkle");

    // Duplicates within one marker coalesce, but later markers can change intensity.
    let cues = CueParser::default().feed(
        "<|ACT:emotion=happy,emotion=happy,intensity=0.5|><|ACT:emotion=happy,intensity=0.9|>",
        false,
    );
    assert_eq!(cues.len(), 2);
    assert_eq!((cues[0].tag.as_str(), cues[0].intensity), ("happy", 0.5));
    assert_eq!((cues[1].tag.as_str(), cues[1].intensity), ("happy", 0.9));
}

#[tokio::test]
async fn runtime_cache_directory_is_profile_scoped_and_never_private_data_root() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    let cache = handle.cache_directory().unwrap();
    assert_eq!(cache, paths.cache);
    assert!(!cache.starts_with(paths.data));
    assert!(!cache.starts_with(paths.support));

    runtime.shutdown().await.unwrap();
}
