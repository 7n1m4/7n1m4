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

fn seeded(draft: serde_json::Value) -> (tempfile::TempDir, Ui<State>) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap())
        .set("settings/onboarding", &json!({"onboarding/v3-draft":draft}))
        .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "setup-next");
    (directory, rt)
}

fn checked(tree: &Value, key: &str, on: bool) {
    let control = node(tree, key).unwrap_or_else(|| panic!("missing {key}"));
    let state = if on { "checked" } else { "unchecked" };
    assert!(
        control
            .get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| { states.iter().any(|entry| entry.as_str() == Some(state)) }),
        "{key} not {state}"
    );
}

fn jump(rt: &mut Ui<State>, step: &str) {
    press(rt, "setup-all-steps");
    press(rt, &format!("setup-jump-{step}"));
    wait_for(rt, &format!("setup-step-{step}"));
    wait_for(
        rt,
        if step == "finale" {
            "setup-launch"
        } else {
            "setup-next"
        },
    );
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
    for (id, enabled) in [
        ("quiet", &["memory", "tools"][..]),
        (
            "muse",
            &[
                "speech", "thinking", "emotions", "memory", "vision", "artistry",
            ],
        ),
        (
            "copilot",
            &[
                "hearing",
                "speech",
                "thinking",
                "memory",
                "proactivity",
                "tools",
            ],
        ),
        (
            "roommate",
            &["speech", "thinking", "emotions", "memory", "proactivity"],
        ),
        (
            "swiss-army",
            &[
                "hearing",
                "speech",
                "thinking",
                "emotions",
                "memory",
                "vision",
                "proactivity",
                "artistry",
                "tools",
            ],
        ),
        (
            "performer",
            &[
                "hearing",
                "speech",
                "thinking",
                "emotions",
                "memory",
                "vision",
                "proactivity",
                "artistry",
                "tools",
            ],
        ),
    ] {
        let mut expected = casual.clone();
        for (name, flag) in expected.as_object_mut().unwrap() {
            *flag = json!(enabled.contains(&name.as_str()));
        }
        assert_eq!(onboarding_module_preset(id), expected, "{id}");
        let restored: OnboardingSettings = serde_json::from_value(json!({
            "onboarding/v3-draft":{"experienceArchetype":id}
        }))
        .unwrap();
        assert_eq!(restored.draft["modules"], expected, "{id}");
    }
}

#[test]
fn fresh_casual_setup_shows_six_active_modules_and_keeps_starter_choices_unset() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut rt = setup();
    let handle = rt.state.runtime_handle().unwrap();
    let draft = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap()
        .draft;
    assert_eq!(draft["experienceArchetype"], "casual");
    assert_eq!(draft["modules"], onboarding_module_preset("casual"));
    assert_eq!(draft["personaCardId"], "relu");
    assert_eq!(draft["userName"], "Richy");
    assert_eq!(draft["ttsProvider"], "kokoro-local");
    assert_eq!(draft["sttProvider"], "whisper-local");
    assert_eq!(draft["pacingPreset"], "balanced");
    for key in [
        "companionName",
        "llmProvider",
        "llmModel",
        "ttsVoiceId",
        "ttsModel",
        "sttModel",
        "vesselDisplayModelId",
    ] {
        assert!(draft.get(key).is_none(), "{key}");
    }
    jump(&mut rt, "experience");
    let tree = rt.accessibility_json();
    checked(&tree, "setup-archetype-casual", true);
    for key in [
        "hearing", "speech", "thinking", "emotions", "memory", "vision",
    ] {
        checked(&tree, &format!("setup-module-{key}"), true);
    }
    for key in ["screen", "proactivity", "artistry", "tools"] {
        checked(&tree, &format!("setup-module-{key}"), false);
    }
    press(&mut rt, "setup-all-steps");
    let picker = rt.accessibility_json();
    let mut steps = Vec::new();
    jump_keys(&picker, &mut steps);
    assert_eq!(
        &steps[8..],
        [
            "setup-jump-hearing",
            "setup-jump-speech",
            "setup-jump-thinking",
            "setup-jump-emotions",
            "setup-jump-vision",
            "setup-jump-memory",
            "setup-jump-finale"
        ]
    );
    assert!(node(&picker, "setup-jump-vessel").is_some());
    press(&mut rt, "setup-jump-persona");
    wait_for(&mut rt, "setup-companion-default");
    checked(&rt.accessibility_json(), "setup-companion-default", true);
    jump(&mut rt, "hearing");
    checked(&rt.accessibility_json(), "setup-stt-local", true);
    jump(&mut rt, "speech");
    checked(&rt.accessibility_json(), "setup-tts-kokoro", true);
    jump(&mut rt, "thinking");
    checked(&rt.accessibility_json(), "setup-pacing-balanced", true);
    jump(&mut rt, "finale");
    assert!(text_present(
        &rt.accessibility_json(),
        "with the starter model"
    ));
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "stage-chat");
    let cards = executor.block_on(handle.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].name, "ReLU");
    let document: serde_json::Value = serde_json::from_str(&cards[0].document).unwrap();
    let airi = &document["data"]["extensions"]["airi"];
    assert_eq!(airi["modules"]["displayModelId"], "preset-live2d-2");
    assert_eq!(airi["acting"]["pacing"]["enabled"], true);
    assert_eq!(airi["generation"]["known"]["allowedTools"], json!([]));
}

#[test]
fn quick_start_applies_known_delays_to_the_saved_preset_and_starter_card() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_directory, mut rt) = seeded(json!({
        "quickStart": true, "currentStep": "thinking", "pacingPreset": "deep"
    }));
    let handle = rt.state.runtime_handle().unwrap();
    let mut expected = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap()
        .draft;
    expected["currentStep"] = json!("finale");
    let mut previous = "deep";
    let mut delays = [
        (0, "snappy"),
        (800, "balanced"),
        (799, "snappy"),
        (2500, "balanced"),
        (i64::MAX, "deep"),
        (i64::MIN, "snappy"),
        (2501, "deep"),
    ]
    .into_iter()
    .peekable();
    while let Some((ms, preset)) = delays.next() {
        wait_for(&mut rt, "setup-ttft");
        assert!(node(&rt.accessibility_json(), "setup-ttft-apply").is_none());
        let sample = ms.to_string();
        type_text(&mut rt, "setup-ttft", &sample);
        let tree = rt.accessibility_json();
        let input = node(node(&tree, "setup-ttft").unwrap(), "input").unwrap();
        assert_eq!(
            input.get("value").and_then(Value::as_str),
            Some(sample.as_str())
        );
        checked(&tree, &format!("setup-pacing-{previous}"), true);
        press(&mut rt, "setup-ttft-apply");
        rt.frame(DT);
        let tree = rt.accessibility_json();
        checked(&tree, &format!("setup-pacing-{previous}"), false);
        checked(&tree, &format!("setup-pacing-{preset}"), true);
        press(&mut rt, "setup-next");
        wait_for(&mut rt, "setup-launch");
        // Nothing about the sample itself belongs in the saved wizard.
        expected["pacingPreset"] = json!(preset);
        let saved = executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap();
        assert_eq!(saved.draft, expected, "{ms} ms");
        if delays.peek().is_some() {
            press(&mut rt, "setup-back");
        }
        previous = preset;
    }
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "stage-chat");
    let cards = executor.block_on(handle.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    let document: serde_json::Value = serde_json::from_str(&cards[0].document).unwrap();
    let pacing = &document["data"]["extensions"]["airi"]["acting"]["pacing"];
    assert_eq!(pacing["enabled"], true);
    assert_eq!(pacing["pacingProfile"], "deep_cot");
}

#[test]
fn invalid_delay_and_returning_to_thinking_preserve_the_manual_override() {
    let (_directory, mut rt) = seeded(json!({
        "quickStart": true, "currentStep": "thinking", "pacingPreset": "balanced"
    }));
    type_text(&mut rt, "setup-ttft", "2501");
    press(&mut rt, "setup-ttft-apply");
    rt.frame(DT);
    checked(&rt.accessibility_json(), "setup-pacing-deep", true);
    press(&mut rt, "setup-pacing-snappy");
    for invalid in ["9223372036854775808", "not a delay"] {
        press(&mut rt, "setup-next");
        wait_for(&mut rt, "setup-launch");
        press(&mut rt, "setup-back");
        wait_for(&mut rt, "setup-ttft");
        let tree = rt.accessibility_json();
        checked(&tree, "setup-pacing-snappy", true);
        assert!(node(&tree, "setup-ttft-apply").is_none());
        type_text(&mut rt, "setup-ttft", invalid);
        let tree = rt.accessibility_json();
        assert!(node(&tree, "setup-ttft-apply").is_none());
        checked(&tree, "setup-pacing-snappy", true);
    }
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-launch");
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "stage-chat");
    let handle = rt.state.runtime_handle().unwrap();
    let cards = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(handle.cards())
        .unwrap();
    let document: serde_json::Value = serde_json::from_str(&cards[0].document).unwrap();
    assert_eq!(
        document["data"]["extensions"]["airi"]["acting"]["pacing"]["pacingProfile"],
        "snappy"
    );
}

#[test]
fn restored_archetypes_and_preset_changes_reset_only_their_bound_fields() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (restored, selected, canonical, vessel, expected, observing) in [
        ("", "casual", "casual", None, "preset-live2d-2", false),
        (
            "performer",
            "swiss-army",
            "swiss-army",
            Some(json!("")),
            "preset-live2d-2",
            true,
        ),
        (
            "casual",
            "quiet",
            "casual",
            Some(json!("preset-vrm-1")),
            "",
            false,
        ),
        (
            "casual",
            "copilot",
            "casual",
            Some(json!("preset-vrm-7")),
            "preset-vrm-7",
            true,
        ),
        (
            "casual",
            "roommate",
            "casual",
            None,
            "preset-live2d-2",
            true,
        ),
        ("casual", "muse", "casual", None, "preset-live2d-2", false),
        (
            "casual",
            "muse",
            "casual",
            Some(json!("")),
            "preset-live2d-2",
            false,
        ),
        (
            "casual",
            "muse",
            "casual",
            Some(json!(42)),
            "preset-live2d-2",
            false,
        ),
    ] {
        let mut draft = json!({"currentStep":"experience", "experienceArchetype":restored,
            "screenWatcherEnabled":!observing,"heartbeatsEnabled":!observing, "modules":{"screen":true}});
        if let Some(value) = vessel {
            draft["vesselDisplayModelId"] = value;
        }
        let (_directory, mut rt) = seeded(draft);
        checked(
            &rt.accessibility_json(),
            &format!("setup-archetype-{canonical}"),
            true,
        );
        press(&mut rt, &format!("setup-archetype-{selected}"));
        wait_for(&mut rt, "setup-step-profile");
        let handle = rt.state.runtime_handle().unwrap();
        let saved = executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap()
            .draft;
        assert_eq!(saved["experienceArchetype"], selected);
        assert_eq!(saved["modules"], onboarding_module_preset(selected));
        assert_eq!(saved["screenWatcherEnabled"], observing);
        assert_eq!(saved["heartbeatsEnabled"], observing);
        assert_eq!(saved["vesselDisplayModelId"], expected);
        press(&mut rt, "setup-all-steps");
        let tree = rt.accessibility_json();
        assert_eq!(
            node(&tree, "setup-jump-vessel").is_some(),
            selected != "quiet"
        );
        assert!(node(&tree, "setup-jump-screen").is_none());
    }
}

#[test]
fn unknown_preset_and_numeric_screen_flag_do_not_grant_an_extra_step() {
    let (_directory, mut rt) = seeded(
        json!({"currentStep":"experience", "experienceArchetype":"chaos",
        "modules":{"vision":true,"screen":1},"screenWatcherEnabled":false,"heartbeatsEnabled":false}),
    );
    let tree = rt.accessibility_json();
    checked(&tree, "setup-module-vision", true);
    checked(&tree, "setup-module-screen", false);
    press(&mut rt, "setup-all-steps");
    let picker = rt.accessibility_json();
    assert!(node(&picker, "setup-jump-vision").is_some());
    assert!(node(&picker, "setup-jump-screen").is_none());
    assert!(node(&picker, "setup-jump-missing").is_none());
    press(&mut rt, "setup-jump-finale");
    wait_for(&mut rt, "setup-launch");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let handle = rt.state.runtime_handle().unwrap();
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap()
        .draft;
    assert_eq!(saved["experienceArchetype"], "chaos");
    assert_eq!(saved["screenWatcherEnabled"], false);
    assert_eq!(saved["heartbeatsEnabled"], false);
    for (id, enabled) in onboarding_module_preset("casual").as_object().unwrap() {
        assert_eq!(
            saved["modules"][id] == true,
            enabled.as_bool().unwrap(),
            "{id}"
        );
    }
}

#[test]
fn welcome_cannot_advance_twice_while_saving_and_finale_can_launch() {
    let (directory, mut rt) = seeded(json!({"currentStep":"welcome"}));
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    assert!(node(&rt.accessibility_json(), "setup-back").is_none());
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-saving");
    let busy = rt.accessibility_json();
    assert!(node(&busy, "setup-next").is_none());
    assert!(node(&busy, "setup-next-step").is_none());
    assert!(node(&busy, "setup-step-triage").is_none());
    db.execute_batch("COMMIT").unwrap();
    wait_for(&mut rt, "setup-step-triage");
    jump(&mut rt, "finale");
    assert!(text_present(
        node(&rt.accessibility_json(), "setup-launch").unwrap(),
        "Launch Anima Stage"
    ));
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "stage-chat");
    assert_eq!(rt.state.screen, Screen::Stage);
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
    let tree = rt.accessibility_json();
    let input = node(node(&tree, "setup-user-name").unwrap(), "input").unwrap();
    assert_eq!(
        input
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        ""
    );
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
