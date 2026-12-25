// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_core::settings::{
    CaptionsSettings, ControlStripButton, ControlStripSettings, StageWindowSettings,
};
use anima_runtime::{ProfilePaths, Runtime as AppRuntime};
use rune::rune_json::Value;
use rune::{Env, Runtime};

const SIZE: (f32, f32) = (450.0, 600.0);
const DT: f64 = 1.0 / 60.0;

fn executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn open(paths: &ProfilePaths) -> AppRuntime {
    let runtime = executor().block_on(async { AppRuntime::open(paths.clone()).unwrap() });
    executor().block_on(async { runtime.handle().skip_onboarding().await.unwrap() });
    runtime
}

fn keyed<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| keyed(child, key))
}

fn settle(rt: &mut Runtime<anima_app::State>, done: impl Fn(&Runtime<anima_app::State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(DT);
        if done(rt) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "local UI operation did not settle: {}",
            rt.accessibility_json()
        );
        std::thread::yield_now();
    }
}

fn with_runtime(runtime: AppRuntime) -> Runtime<anima_app::State> {
    anima_app::test_app_with_runtime("stage", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0))
}

fn with_custom_buttons(
    strip: impl FnOnce(&mut ControlStripSettings) + Send + 'static,
) -> (Runtime<anima_app::State>, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(&paths);
    executor()
        .block_on(runtime.handle().update::<ControlStripSettings>(|saved| {
            saved.buttons = vec![
                ControlStripButton {
                    id: "stage".into(),
                    enabled: true,
                    label: "Stage".into(),
                    icon: String::new(),
                },
                ControlStripButton {
                    id: "stage-atmosphere".into(),
                    enabled: true,
                    label: "Background".into(),
                    icon: String::new(),
                },
            ];
            strip(saved);
        }))
        .unwrap();
    (with_runtime(runtime), directory)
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
fn control_strip_defaults_render_enabled_controls_and_hide_disabled_ones() {
    let mut rt = anima_app::test_app("stage", SIZE).headless_runtime(SIZE, Env::new(true, 1.0));
    settle(&mut rt, |rt| {
        keyed(&rt.accessibility_json(), "stage-controls").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(keyed(&tree, "stage-chat").is_some());
    assert!(keyed(&tree, "stage-mic").is_some());
    assert!(
        keyed(&tree, "stage-visibility").is_none(),
        "default strip does not include stage visibility"
    );
    assert!(keyed(&tree, "stage-more").is_some());
}

#[test]
fn collapsed_strip_exposes_only_expand_and_expanding_commits_the_catalog() {
    let (mut rt, _paths) = with_custom_buttons(|strip| strip.collapsed = true);
    settle(&mut rt, |rt| {
        keyed(&rt.accessibility_json(), "stage-expand").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(keyed(&tree, "stage-visibility").is_none());
    assert!(keyed(&tree, "stage-scenes").is_none());
    rt.click("stage-expand");
    settle(&mut rt, |rt| {
        keyed(&rt.accessibility_json(), "stage-visibility").is_some()
    });
    assert!(keyed(&rt.accessibility_json(), "stage-expand").is_none());
    let handle = rt.state.runtime_handle().unwrap();
    let saved = executor()
        .block_on(handle.settings::<ControlStripSettings>())
        .unwrap();
    assert!(!saved.collapsed);
}

#[test]
fn stage_visibility_toggles_locally_without_erasing_sibling_controls() {
    let (mut rt, _paths) = with_custom_buttons(|_| {});
    settle(&mut rt, |rt| {
        keyed(&rt.accessibility_json(), "stage-visibility").is_some()
    });
    rt.click("stage-visibility");
    rt.frame(DT);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Show character")
    );
    assert!(keyed(&rt.accessibility_json(), "stage-more").is_some());
    assert!(keyed(&rt.accessibility_json(), "stage-scenes").is_some());
    rt.click("stage-visibility");
    rt.frame(DT);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Hide character")
    );
    let handle = rt.state.runtime_handle().unwrap();
    let executor = executor();
    settle(&mut rt, |rt| {
        executor
            .block_on(handle.saved_settings::<StageWindowSettings>())
            .unwrap()
            .is_some_and(|window| window.visible)
            && rt
                .accessibility_json()
                .to_string()
                .contains("Hide character")
    });
    assert!(keyed(&rt.accessibility_json(), "stage-scenes").is_some());
}

#[test]
fn selected_scene_tint_renders_and_the_editor_marks_the_active_choice() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(&paths);
    let handle = runtime.handle();
    let entry = executor()
        .block_on(handle.add_scene(Some("#345678".to_owned()), None))
        .unwrap();
    executor()
        .block_on(handle.select_scene(None, Some(entry.id.clone())))
        .unwrap();
    let mut rt = with_runtime(runtime);
    settle(&mut rt, |rt| {
        keyed(&rt.accessibility_json(), "stage-background-colour").is_some()
    });
    assert!(keyed(&rt.accessibility_json(), "stage-scene-controls").is_none());

    rt.click("stage-more");
    rt.click("stage-backgrounds");
    let panel = rt.accessibility_json();
    assert!(keyed(&panel, &format!("stage-scene-{}", entry.id)).is_some());
    assert!(keyed(&panel, "stage-add-image").is_some());
    assert!(panel.to_string().contains("Selected"));
}

#[test]
fn reopening_a_profile_restores_the_selected_scene_tint() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(&paths);
    let entry = executor()
        .block_on(runtime.handle().add_scene(Some("#111111".to_owned()), None))
        .unwrap();
    executor()
        .block_on(runtime.handle().select_scene(None, Some(entry.id.clone())))
        .unwrap();
    executor().block_on(runtime.shutdown()).unwrap();
    let reopened = open(&paths);
    let mut rt = with_runtime(reopened);
    settle(&mut rt, |rt| {
        keyed(&rt.accessibility_json(), "stage-background-colour").is_some()
    });
}

#[test]
fn unknown_scene_reference_leaves_the_local_selection_alone() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = anima_runtime::scenes::SceneLibrary::open(directory.path()).unwrap();
    let tint = library.add_tint("#123456").unwrap();
    library.select(Some("card-1"), Some(&tint.id)).unwrap();
    assert!(
        library
            .select(Some("card-1"), Some("builtin:does-not-exist"))
            .is_err()
    );
    assert_eq!(
        library.active_for_card("card-1").unwrap().tint,
        Some(0xff12_3456)
    );
    library.seed_active_for_card("card-1", Some("builtin:does-not-exist"));
    assert_eq!(
        library.active_for_card("card-1").unwrap().tint,
        Some(0xff12_3456)
    );
}

#[test]
fn removing_the_selected_scene_falls_back_without_erasing_another_cards_choice() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = anima_runtime::scenes::SceneLibrary::open(directory.path()).unwrap();
    let tint = library.add_tint("#654321").unwrap();
    library.select(Some("card-1"), Some(&tint.id)).unwrap();
    library
        .select(Some("card-2"), Some("builtin:cute-streaming-room"))
        .unwrap();
    library
        .select(None, Some("builtin:cozy-tea-corner"))
        .unwrap();
    assert!(library.remove(&tint.id).unwrap());
    assert_eq!(
        library.active_for(Some("card-1")).unwrap().id,
        "builtin:cozy-tea-corner"
    );
    assert_eq!(
        library.active_for(Some("card-2")).unwrap().id,
        "builtin:cute-streaming-room"
    );
}
