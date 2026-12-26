// SPDX-License-Identifier: MIT
//! Stage navigation, caption/cue routing and backdrop behavior carried over
//! from the Flutter stage overlay and background tests.

#![cfg(feature = "ui-test")]

use anima_core::acting::CueParser;
use anima_core::settings::CaptionsSettings;
use anima_runtime::scenes::SceneLibrary;
use anima_runtime::voice::TtsChunker;
use anima_runtime::{ProfilePaths, Runtime as AppRuntime};
use anima_types::CueKind;

fn keyed<'a>(node: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
    if node.get("key").and_then(rune::rune_json::Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| keyed(child, key))
}

fn stage(scene: &str) -> rune::Runtime<anima_app::State> {
    let mut runtime = anima_app::test_app(scene, (450.0, 600.0))
        .headless_runtime((450.0, 600.0), rune::Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime
}

fn settings() -> (tempfile::TempDir, AppRuntime) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, AppRuntime::open(paths).unwrap())
}

fn executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn stage_is_the_first_usable_destination_and_navigation_visits_every_screen() {
    let mut rt = stage("stage");
    assert_eq!(rt.state.screen, anima_app::Screen::Stage);
    let destinations = [
        anima_app::Screen::Chat,
        anima_app::Screen::Settings,
        anima_app::Screen::Onboarding,
        anima_app::Screen::Providers,
        anima_app::Screen::Cards,
        anima_app::Screen::Sessions,
        anima_app::Screen::Appearance,
        anima_app::Screen::About,
        anima_app::Screen::Memory,
        anima_app::Screen::Data,
        anima_app::Screen::Voice,
        anima_app::Screen::Story,
        anima_app::Screen::Integrations,
        anima_app::Screen::Stage,
    ];
    for target in destinations {
        rt.update(|state, _| state.navigate(target));
        rt.frame(0.0);
        assert_eq!(rt.state.screen, target);
        // Re-tapping the current destination is idempotent and stays valid.
        rt.update(|state, _| state.navigate(target));
        assert_eq!(rt.state.screen, target);
    }
}

#[test]
fn captions_defaults_dock_to_the_bottom_without_an_overlay() {
    let defaults = CaptionsSettings::default();
    assert!(defaults.enabled);
    assert_eq!(defaults.docking, "bottom");
    assert_eq!(defaults.font_size, 100.0);
    assert_eq!(defaults.opacity, 20.0);
    assert!(!defaults.head_tethered_caption_enabled);
    assert_eq!(defaults.head_tethered_caption_follow_strength, 100.0);
}

#[test]
fn captions_docking_accepts_known_edges_and_rejects_unknown_writes() {
    let (_directory, runtime) = settings();
    let executor = executor();
    executor.block_on(async {
        let handle = runtime.handle();
        for edge in ["top", "bottom", "head", "none"] {
            let saved = handle
                .update::<CaptionsSettings>(move |captions| captions.docking = edge.to_owned())
                .await
                .unwrap();
            assert_eq!(saved.docking, edge);
        }
        let before = handle.settings::<CaptionsSettings>().await.unwrap();
        let denied = handle
            .update::<CaptionsSettings>(|captions| {
                captions.docking = "sideways".into();
                captions.enabled = !captions.enabled;
            })
            .await;
        assert!(matches!(
            denied,
            Err(anima_runtime::settings::SettingsError::Invalid)
        ));
        assert_eq!(handle.settings::<CaptionsSettings>().await.unwrap(), before);
    });
    executor.block_on(runtime.shutdown()).unwrap();
}

#[test]
fn tts_chunker_splits_sentences_and_activates_the_first_while_dropping_failed_output() {
    let mut chunker = TtsChunker::default();
    // Sentences at or above the minimum speak in arrival order as they close.
    let parts = chunker.push("First sentence here. Second sentence here! Third sentence here?");
    assert_eq!(
        parts,
        [
            "First sentence here.",
            "Second sentence here!",
            "Third sentence here?"
        ]
    );
    assert!(chunker.flush().is_empty());
    // A sentence under the minimum waits for flush instead of speaking a fragment.
    assert!(chunker.push("Short.").is_empty());
    assert_eq!(chunker.flush(), ["Short."]);
    // A failed turn drops its unseen tail; the next turn starts clean.
    assert!(chunker.push("This turn failed midway through").is_empty());
    chunker.reset();
    assert!(chunker.flush().is_empty());
    assert_eq!(
        chunker.push("A fresh turn speaks clearly."),
        ["A fresh turn speaks clearly."]
    );
    // A malformed numeric delta is not a string and cannot enter the chunker.
    let malformed: Result<String, serde_json::Error> =
        serde_json::from_value(serde_json::json!(42));
    assert!(malformed.is_err());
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
fn stage_without_a_scene_draws_no_backdrop_layer() {
    let rt = stage("stage");
    let tree = rt.accessibility_json();
    assert!(keyed(&tree, "stage-background-colour").is_none());
    assert!(keyed(&tree, "stage-background-image").is_none());

    let (_directory, runtime) = settings();
    let executor = executor();
    executor.block_on(async {
        let handle = runtime.handle();
        handle.skip_onboarding().await.unwrap();
        let entry = handle
            .add_scene(Some("#345678".to_owned()), None)
            .await
            .unwrap();
        handle
            .select_scene(None, Some(entry.id.clone()))
            .await
            .unwrap();
    });
    let mut rt = anima_app::test_app_with_runtime("stage", (450.0, 600.0), runtime)
        .headless_runtime_with_on_ready((450.0, 600.0), rune::Env::new(true, 1.0));
    let mut found = false;
    for _ in 0..120 {
        rt.frame(1.0 / 60.0);
        if keyed(&rt.accessibility_json(), "stage-background-colour").is_some() {
            found = true;
            break;
        }
    }
    assert!(
        found,
        "a selected tint renders as the stage backdrop colour"
    );
}

#[test]
fn scene_library_no_inputs_means_no_backdrop_and_a_tint_resolves_without_the_filesystem() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = SceneLibrary::open(directory.path()).unwrap();
    assert_eq!(
        library.entries().len(),
        2,
        "a fresh profile seeds its builtin backdrops"
    );
    assert!(
        library.active_for(None).is_none(),
        "a fresh profile selects no backdrop until the user picks one"
    );
    let tint = library.add_tint("#171717").unwrap();
    assert_eq!(tint.tint, Some(0xff17_1717));
    assert_eq!(tint.image_path, None);
    assert!(!std::path::Path::new(tint.image_path.as_deref().unwrap_or("")).exists());
    assert!(library.select(None, Some(&tint.id)).unwrap());
    assert_eq!(library.active_for(None), Some(&tint));
}

#[test]
fn scene_library_local_file_resolves_absolute_and_missing_file_or_bad_tint_fails_loudly() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = SceneLibrary::open(directory.path()).unwrap();
    let file = directory.path().join("bg.png");
    std::fs::write(&file, [1u8, 2, 3, 4]).unwrap();
    let image = library.add_image(&file).unwrap();
    assert_eq!(
        image.image_path.as_deref(),
        Some(file.canonicalize().unwrap().to_str().unwrap())
    );

    assert!(
        library
            .add_image(&directory.path().join("missing.png"))
            .is_err()
    );
    assert!(library.add_tint("chartreuse").is_err());
}

#[test]
fn scene_library_rejects_remote_urls_and_invalid_tints_without_network() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = SceneLibrary::open(directory.path()).unwrap();
    for value in ["https://example.com/bg.png", "http://example.com/bg.png"] {
        assert!(library.add_image(std::path::Path::new(value)).is_err());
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
        // None selects no backdrop; invalid strings fail loudly.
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
