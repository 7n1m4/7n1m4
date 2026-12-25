// SPDX-License-Identifier: MIT
//! Ported stage behavior from the Flutter stage runtime, scene-library and
//! sticker tests. Each case maps 1:1 to a row in maps/034.jsonl.

#![cfg(feature = "ui-test")]

use anima_core::acting::CueParser;
use anima_core::settings::CaptionsSettings;
use anima_runtime::scenes::{SceneEntry, SceneLibrary};
use anima_runtime::{ProfilePaths, Runtime as AppRuntime};
use anima_types::CueKind;

fn executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn open(directory: &std::path::Path) -> AppRuntime {
    executor().block_on(async {
        AppRuntime::open(ProfilePaths::preview(directory).unwrap()).expect("open preview profile")
    })
}

/// A freshly seeded library: both bundled image scenes exist, nothing active.
fn seeded_library(directory: &std::path::Path) -> SceneLibrary {
    SceneLibrary::open(directory).expect("open scene library")
}

fn write_png(directory: &std::path::Path, name: &str, rgba: [u8; 4]) -> std::path::PathBuf {
    let path = directory.join(name);
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba(rgba));
    image.save(&path).expect("write fixture png");
    path
}

#[test]
fn scene_library_fresh_seed_repairs_stale_builtins_and_persists_custom_entries() {
    let directory = tempfile::tempdir().unwrap();
    // First open seeds the two bundled images and activates nothing.
    let library = seeded_library(directory.path());
    let ids: Vec<&str> = library
        .entries()
        .iter()
        .map(|entry| entry.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec!["builtin:cozy-tea-corner", "builtin:cute-streaming-room"]
    );
    assert_eq!(library.entries()[0].label, "Cozy tea corner in pastel hues");
    assert!(
        library.entries()[0].image_path.is_some(),
        "a fresh builtin is an image with a local path"
    );
    assert_eq!(
        library.active_id(),
        None,
        "seeding does not activate a scene"
    );

    // A stale bundled copy is repaired on reload: truncate the cached copy and
    // reopen; the packaged image is restored and no longer the stale bytes.
    let cached = directory
        .path()
        .join("builtins/cozy-tea-corner-in-pastel-hues.jpg");
    std::fs::write(&cached, [1u8, 2, 3]).unwrap();
    let reopened = seeded_library(directory.path());
    let repaired = std::fs::read(&cached).unwrap();
    assert_ne!(
        repaired.as_slice(),
        [1u8, 2, 3],
        "the stale copy must not survive reload"
    );
    drop(reopened);

    // A custom tint and image added before the reload survive alongside both builtins.
    let mut library = seeded_library(directory.path());
    let tint = library.add_tint("#123456").unwrap();
    let image = write_png(directory.path(), "Loft.png", [24, 56, 88, 255]);
    let image_entry = library.add_image(&image).unwrap();
    assert_eq!(image_entry.label, "Loft.png");
    assert_eq!(
        image_entry.image_path.as_deref(),
        Some(image.canonicalize().unwrap().to_str().unwrap())
    );
    assert!(image_entry.tint.is_none());

    let reloaded = seeded_library(directory.path());
    let custom: Vec<&str> = reloaded
        .entries()
        .iter()
        .filter(|entry| !entry.id.starts_with("builtin:"))
        .map(|entry| entry.id.as_str())
        .collect();
    assert_eq!(custom, vec![tint.id.as_str(), image_entry.id.as_str()]);
    assert_eq!(reloaded.entries().len(), 4);
}

#[test]
fn scene_library_tint_image_activation_and_removal_clear_selections() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = seeded_library(directory.path());

    // Adding a tint permits activation and exposes an opaque ARGB tint.
    let tint = library.add_tint("#123456").unwrap();
    assert_eq!(tint.tint, Some(0xff12_3456));
    assert_eq!(tint.image_path, None);
    assert!(library.select(None, Some(&tint.id)).unwrap());
    assert_eq!(library.active_id(), Some(tint.id.as_str()));
    assert_eq!(library.active_for(None).unwrap().tint, Some(0xff12_3456));

    // An image scene keeps its absolute path; removing it clears the card selection.
    let image = write_png(directory.path(), "backdrop.png", [9, 9, 9, 255]);
    let image_entry = library.add_image(&image).unwrap();
    assert_eq!(
        image_entry.image_path.as_deref(),
        Some(image.canonicalize().unwrap().to_str().unwrap())
    );
    assert!(
        library
            .select(Some("card-1"), Some(&image_entry.id))
            .unwrap()
    );
    assert_eq!(
        library.active_for_card("card-1").unwrap().id,
        image_entry.id
    );
    assert!(library.remove(&image_entry.id).unwrap());
    assert_eq!(
        library.active_id(),
        Some(tint.id.as_str()),
        "global selection survives removing a card-only image"
    );
    assert_eq!(
        library.active_for_card("card-1"),
        None,
        "removing the image clears the card selection"
    );

    // An unknown id is a loud error and leaves the library untouched.
    let before = library.entries().len();
    assert!(library.select(None, Some("bg-does-not-exist")).is_err());
    assert_eq!(library.entries().len(), before);
}

#[test]
fn scene_library_missing_image_and_unknown_activation_fail_loudly() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = seeded_library(directory.path());

    // A missing image is a loud error, not an empty scene, and adds nothing.
    let before = library.entries().len();
    assert!(
        library
            .add_image(&directory.path().join("missing.png"))
            .is_err()
    );
    assert_eq!(library.entries().len(), before);

    // Activating an unknown id fails loudly rather than selecting nothing.
    assert!(library.select(None, Some("bg-gone")).is_err());
    assert_eq!(library.active_id(), None);
}

#[test]
fn scene_library_reload_preserves_insertion_order_and_per_card_selections() {
    let directory = tempfile::tempdir().unwrap();
    let mut first = seeded_library(directory.path());
    let tint = first.add_tint("#111111").unwrap();
    let image = write_png(directory.path(), "reload.png", [1, 2, 3, 255]);
    let image_entry = first.add_image(&image).unwrap();
    first.select(Some("card-1"), Some(&image_entry.id)).unwrap();
    first.select(None, Some(&tint.id)).unwrap();

    let second = seeded_library(directory.path());
    let custom: Vec<&str> = second
        .entries()
        .iter()
        .filter(|entry| !entry.id.starts_with("builtin:"))
        .map(|entry| entry.id.as_str())
        .collect();
    assert_eq!(custom, vec![tint.id.as_str(), image_entry.id.as_str()]);
    assert_eq!(second.active_id(), Some(tint.id.as_str()));
    assert_eq!(second.active_for_card("card-1").unwrap().id, image_entry.id);
    assert_eq!(second.active_for(None).unwrap().tint, Some(0xff11_1111));

    // A globally selected image is restored with its identity and absolute path.
    first.select(None, Some(&image_entry.id)).unwrap();
    let third = seeded_library(directory.path());
    assert_eq!(third.active_id(), Some(image_entry.id.as_str()));
    assert_eq!(
        third.active_for(None).unwrap().image_path.as_deref(),
        Some(image.canonicalize().unwrap().to_str().unwrap())
    );
}

#[test]
fn scene_library_per_card_selection_survives_reload_and_removal_only_clears_its_card() {
    let directory = tempfile::tempdir().unwrap();
    let mut first = seeded_library(directory.path());
    let one = first.add_tint("#111111").unwrap();
    let two = first.add_tint("#222222").unwrap();
    let global_image = write_png(directory.path(), "global.png", [3, 4, 5, 255]);
    let global_entry = first.add_image(&global_image).unwrap();
    first.select(Some("card-1"), Some(&one.id)).unwrap();
    first.select(Some("card-2"), Some(&two.id)).unwrap();
    first.select(None, Some(&global_entry.id)).unwrap();

    let mut second = seeded_library(directory.path());
    assert_eq!(
        second.active_for_card("card-1").unwrap().tint,
        Some(0xff11_1111)
    );
    assert_eq!(
        second.active_for_card("card-2").unwrap().tint,
        Some(0xff22_2222)
    );
    assert_eq!(second.active_id(), Some(global_entry.id.as_str()));
    assert_eq!(
        second.active_for(None).unwrap().image_path.as_deref(),
        Some(global_image.canonicalize().unwrap().to_str().unwrap())
    );

    // Removing a scene clears only the per-card selection that used it.
    assert!(second.remove(&one.id).unwrap());
    assert_eq!(second.active_for_card("card-1"), None);
    assert_eq!(second.active_for_card("card-2").unwrap().id, two.id);
    assert_eq!(second.active_for_card("card-3"), None);

    // Removing the restored global image clears the global selection too.
    assert!(second.remove(&global_entry.id).unwrap());
    assert_eq!(second.active_id(), None);
    assert_eq!(second.active_for(None), None);
    assert_eq!(second.active_for_card("card-2").unwrap().id, two.id);
}

#[test]
fn scene_library_seed_active_for_card_ignores_unknown_and_clears_with_none() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = seeded_library(directory.path());
    let entry = library.add_tint("#abcdef").unwrap();
    assert!(library.seed_active_for_card("card-1", Some(&entry.id)));
    assert_eq!(library.active_for_card("card-1").unwrap().id, entry.id);
    // An unknown scene is ignored, not persisted.
    assert!(!library.seed_active_for_card("card-1", Some("builtin:does-not-exist")));
    assert_eq!(library.active_for_card("card-1").unwrap().id, entry.id);
    // The document sentinel clears the per-card override without touching the global.
    assert!(library.seed_active_for_card("card-1", Some("none")));
    assert_eq!(library.active_for_card("card-1"), None);
}

#[test]
fn scene_library_select_falls_back_to_global_for_unknown_card_and_clears_per_card() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = seeded_library(directory.path());
    let global = library.add_tint("#111111").unwrap();
    let card = library.add_tint("#222222").unwrap();
    assert!(library.select(None, Some(&global.id)).unwrap());
    assert!(library.select(Some("card-1"), Some(&card.id)).unwrap());
    assert_eq!(
        library.active_for(Some("unknown-card")).unwrap().id,
        global.id
    );
    assert_eq!(library.active_for_card("card-1").unwrap().id, card.id);
    assert_eq!(library.active_for(Some("card-1")).unwrap().id, card.id);
    // Clearing only the card override falls back to the global.
    assert!(library.select(Some("card-1"), None).unwrap());
    assert_eq!(library.active_for_card("card-1"), None);
    assert_eq!(library.active_for(Some("card-1")).unwrap().id, global.id);
    assert_eq!(library.active_id(), Some(global.id.as_str()));
}

#[test]
fn scene_library_none_string_is_not_a_scene_entry() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = seeded_library(directory.path());
    // "none" is a sentinel, not an entry: selecting it leaves the global unset.
    assert!(!library.select(None, Some("none")).unwrap());
    assert_eq!(library.active_id(), None);
    assert!(library.entries().iter().all(|entry| entry.id != "none"));
}

#[test]
fn cue_parser_routes_emotion_motion_vfx_and_drops_unknown_markers() {
    let mut parser = CueParser::default();
    let cues = parser.feed(
        "hi <|ACT:vfx=sparkle|><|ACT:motion=wave|><|ACT:emotion=happy|>",
        false,
    );
    assert_eq!(cues.len(), 3);
    assert_eq!(cues[0].kind, CueKind::Vfx);
    assert_eq!(cues[0].tag, "sparkle");
    assert_eq!(cues[1].kind, CueKind::Motion);
    assert_eq!(cues[1].tag, "wave");
    assert_eq!(cues[2].kind, CueKind::Emotion);
    assert_eq!(cues[2].tag, "happy");
    assert!(parser.feed("<|ACT:unknown=value|>", true).is_empty());
}

#[test]
fn tts_chunker_splits_sentences_and_drops_pending_output_on_reset() {
    let mut chunker = anima_runtime::voice::TtsChunker::new(1, 240);
    let mut parts = chunker.push("First. Second! Third?");
    parts.extend(chunker.flush());
    assert_eq!(parts, ["First.", "Second!", "Third?"]);
    // A reset drops pending output rather than flushing a stale turn.
    assert!(chunker.push("Pending output").is_empty());
    chunker.reset();
    assert!(chunker.flush().is_empty());
}

#[test]
fn captions_settings_keep_enabled_docking_scale_and_opacity_independent() {
    let defaults = CaptionsSettings::default();
    assert!(defaults.enabled);
    assert_eq!(defaults.opacity, 20.0);
    assert_eq!(defaults.font_size, 100.0);

    // A missing enabled flag leaves captions on, independent of docking.
    let missing: CaptionsSettings = serde_json::from_str("{\"docking\":\"bottom\"}").unwrap();
    assert!(missing.enabled);
    assert_eq!(missing.docking, "bottom");
    assert_eq!(missing.opacity, 20.0);

    // Disabling captions does not disturb docking, opacity, or scale fields.
    let hidden: CaptionsSettings =
        serde_json::from_str("{\"enabled\":false,\"docking\":\"bottom\",\"opacity\":50}").unwrap();
    assert!(!hidden.enabled);
    assert_eq!(hidden.docking, "bottom");
    assert_eq!(hidden.opacity, 50.0);

    let top: CaptionsSettings =
        serde_json::from_str("{\"docking\":\"top\",\"fontSize\":150,\"opacity\":40}").unwrap();
    assert_eq!(top.docking, "top");
    assert_eq!(top.font_size, 150.0);
    assert_eq!(top.opacity, 40.0);

    // A malformed switch fails closed instead of silently disabling captions.
    assert!(serde_json::from_str::<CaptionsSettings>("{\"enabled\":\"false\"}").is_err());
    for edge in ["none", "top", "head", "bottom"] {
        let decoded: CaptionsSettings =
            serde_json::from_value(serde_json::json!({"docking": edge})).unwrap();
        assert_eq!(decoded.docking, edge);
    }
}

#[test]
fn runtime_handle_captions_round_trip_through_the_profile() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = open(directory.path());
    let handle = runtime.handle();
    executor().block_on(async {
        let saved = handle
            .update::<CaptionsSettings>(|captions| {
                captions.docking = "head".into();
                captions.opacity = 40.0;
            })
            .await
            .unwrap();
        assert_eq!(saved.docking, "head");
        assert_eq!(saved.opacity, 40.0);

        let read_back = handle.settings::<CaptionsSettings>().await.unwrap();
        assert_eq!(read_back.docking, "head");
        assert_eq!(read_back.opacity, 40.0);
    });
    executor().block_on(runtime.shutdown()).unwrap();
}

#[test]
fn scene_library_entry_clone_preserves_every_public_field() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = seeded_library(directory.path());
    let tint = library.add_tint("#654321").unwrap();
    let clone: SceneEntry = tint.clone();
    assert_eq!(clone.id, tint.id);
    assert_eq!(clone.label, tint.label);
    assert_eq!(clone.tint, tint.tint);
    assert_eq!(clone.image_path, tint.image_path);
}

#[test]
fn scene_library_remove_reports_false_for_unknown_id_without_changing_entries() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = seeded_library(directory.path());
    let before = library.entries().len();
    assert!(!library.remove("bg-not-there").unwrap());
    assert_eq!(library.entries().len(), before);
    assert_eq!(library.active_id(), None);
}

#[test]
fn scene_library_remote_url_and_empty_tint_inputs_are_rejected_without_network() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = seeded_library(directory.path());
    for url in ["https://example.com/bg.png", "http://example.com/bg.png"] {
        assert!(library.add_image(std::path::Path::new(url)).is_err());
    }
    for value in [
        None,
        Some(""),
        Some("#abc"),
        Some("#nothex"),
        Some("#1234567890"),
        Some("#8010101G"),
        Some("http://example.com/bg.png"),
    ] {
        let result = match value {
            None => Err(()),
            Some(raw) => library.add_tint(raw).map(|_| ()).map_err(|_| ()),
        };
        assert!(
            result.is_err(),
            "invalid tint input must not create a scene: {value:?}"
        );
    }
    let before = library.entries().len();
    assert!(library.add_tint("#80101010").is_ok());
    assert_eq!(library.entries().len(), before + 1);
}
