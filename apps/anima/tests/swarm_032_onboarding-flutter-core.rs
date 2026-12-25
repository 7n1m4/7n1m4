// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, preview_app, test_app, test_app_with_runtime};
use anima_core::settings::{OnboardingSettings, onboarding_module_preset};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Runtime as Ui};
use serde_json::json;
use std::time::Duration;

const SIZE: (f32, f32) = (960.0, 800.0);
const DT: f64 = 1.0 / 60.0;

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn text_present(tree: &Value, needle: &str) -> bool {
    ["name", "value"].iter().any(|field| {
        tree.get(*field)
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains(needle))
    }) || tree
        .get("children")
        .and_then(Value::as_array)
        .is_some_and(|children| children.iter().any(|child| text_present(child, needle)))
}

fn press(rt: &mut Ui<State>, key: &str) {
    let target = key.to_owned();
    rt.update(move |_, tx| tx.scroll_into_view(target));
    rt.frame(DT);
    rt.click(key);
}

fn jump_keys(tree: &Value, keys: &mut Vec<String>) {
    if let Some(key) = tree
        .get("key")
        .and_then(Value::as_str)
        .filter(|key| key.starts_with("setup-jump-"))
    {
        keys.push(key.to_owned());
    }
    if let Some(children) = tree.get("children").and_then(Value::as_array) {
        for child in children {
            jump_keys(child, keys);
        }
    }
}

fn wait_for(rt: &mut Ui<State>, key: &str) {
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), key).is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("setup did not expose {key}");
}

fn setup() -> Ui<State> {
    let mut rt =
        test_app("onboarding", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    rt
}

fn type_text(rt: &mut Ui<State>, key: &str, text: &str) {
    press(rt, key);
    for ch in text.chars() {
        rt.key(KeyEvent::from(Key::Text(ch.to_string())));
    }
    rt.frame(DT);
}

#[test]
fn onboarding_draft_json_round_trip_preserves_values_and_defaults() {
    let settings: OnboardingSettings = serde_json::from_value(json!({
        "onboarding/v3-draft": {
            "userName": "Ada",
            "llmProvider": "gemini",
            "modules": {"artistry": true, "vision": true}
        }
    }))
    .unwrap();
    let restored: OnboardingSettings =
        serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
    assert_eq!(restored.draft["userName"], "Ada");
    assert_eq!(restored.draft["llmProvider"], "gemini");
    assert_eq!(restored.draft["modules"]["artistry"], true);
    assert_eq!(restored.draft["modules"]["vision"], true);
    assert_eq!(restored.draft["experienceArchetype"], "casual");

    let absent: OnboardingSettings =
        serde_json::from_value(json!({"onboarding/v3-draft": "not a map"})).unwrap();
    assert_eq!(absent.draft["experienceArchetype"], "casual");
    assert_eq!(absent.draft["modules"], onboarding_module_preset("casual"));
    assert_eq!(absent.draft["personaCardId"], "relu");
}

#[test]
fn onboarding_module_preset_archetypes_prune_modules() {
    let casual = json!({
        "hearing": true,
        "speech": true,
        "thinking": true,
        "emotions": true,
        "memory": true,
        "vision": true,
        "screen": false,
        "proactivity": false,
        "artistry": false,
        "tools": false,
    });
    for archetype in ["casual", "no-such-archetype", ""] {
        assert_eq!(onboarding_module_preset(archetype), casual);
    }
    let quiet = onboarding_module_preset("quiet");
    assert_eq!(quiet["memory"], true);
    assert_eq!(quiet["speech"], false);
    assert_eq!(quiet["hearing"], false);
    assert_eq!(quiet["tools"], true);
}

#[test]
fn onboarding_step_copy_and_order_render_on_the_setup_screen() {
    let mut rt = setup();
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "Anima Companion Setup"));
    assert!(text_present(&tree, "Welcome to Anima"));
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-finale");
    let mut keys = Vec::new();
    jump_keys(&rt.accessibility_json(), &mut keys);
    assert_eq!(keys.first().map(String::as_str), Some("setup-jump-welcome"));
    assert_eq!(keys.last().map(String::as_str), Some("setup-jump-finale"));
    assert!(text_present(&rt.accessibility_json(), "Welcome"));
    press(&mut rt, "setup-jump-appearance");
    wait_for(&mut rt, "setup-step-appearance");
    assert!(text_present(
        &rt.accessibility_json(),
        "Language & Appearance"
    ));
}

#[test]
fn next_advances_welcome_to_triage_and_persists_draft() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut rt = setup();
    let handle = rt.state.runtime_handle().unwrap();
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-triage");
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["currentStep"], "triage");
    assert_eq!(saved.draft["architecture"], "local");
    assert!(!saved.completed);
}

#[test]
fn non_string_draft_text_value_starts_empty_and_accepts_replacement() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(database)
        .set(
            "settings/onboarding",
            &json!({"onboarding/v3-draft": {"userName": 42, "currentStep": "profile"}}),
        )
        .unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { Runtime::open(paths).unwrap() });
    let handle = runtime.handle();
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "setup-step-profile");
    type_text(&mut rt, "setup-user-name", "rewritten");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-vessel");
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["userName"], "rewritten");
}

#[test]
fn completed_profile_opens_the_stage_instead_of_onboarding() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    executor.block_on(async {
        let runtime = Runtime::open(paths).unwrap();
        runtime
            .handle()
            .commit_starter("aria", "Ada")
            .await
            .unwrap();
        runtime.shutdown().await.unwrap();
    });
    // Launch from storage rather than forcing the onboarding fixture scene.
    let mut rt = preview_app(directory.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "stage-chat");
    assert_eq!(rt.state.screen, Screen::Stage);
}
