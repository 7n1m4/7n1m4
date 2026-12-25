// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app};
use rune::rune_json::Value;
use rune::{Env, Runtime as Ui};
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

#[test]
fn canonical_steps_render_labels_in_declaration_order_with_welcome_first_and_finale_last() {
    let mut rt = setup();
    press(&mut rt, "setup-all-steps");
    let tree = rt.accessibility_json();
    let mut keys = Vec::new();
    jump_keys(&tree, &mut keys);
    assert_eq!(
        keys,
        [
            "welcome",
            "triage",
            "appearance",
            "experience",
            "profile",
            "vessel",
            "consciousness",
            "persona",
            "hearing",
            "speech",
            "thinking",
            "emotions",
            "vision",
            "memory",
            "finale",
        ]
        .map(|step| format!("setup-jump-{step}"))
    );
    for label in [
        "Welcome",
        "This device",
        "Appearance",
        "Experience",
        "Your profile",
        "Physical vessel",
        "Reasoning engine",
        "Your companion",
        "Hearing",
        "Speech",
        "Thinking",
        "Emotions",
        "Vision",
        "Memory",
        "Ready for the stage",
    ] {
        assert!(text_present(&tree, label), "step label {label} missing");
    }
    assert_eq!(keys.first().map(String::as_str), Some("setup-jump-welcome"));
    assert_eq!(keys.last().map(String::as_str), Some("setup-jump-finale"));
}

#[test]
fn consciousness_step_labels_provider_and_model_fields_without_inline_credentials() {
    let mut rt = setup();
    jump(&mut rt, "consciousness");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "Provider ID (optional)"));
    assert!(text_present(&tree, "Model ID (optional)"));
    assert!(text_present(&tree, "Provider settings"));
    assert!(text_present(&tree, "never credentials"));
    assert!(!text_present(&tree, "API key"));
}

#[test]
fn persona_step_lists_starter_companions_and_custom_name() {
    let mut rt = setup();
    jump(&mut rt, "persona");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "ReLU"));
    assert!(text_present(&tree, "Dr. Aria"));
    assert!(text_present(&tree, "Lupin"));
    assert!(node(&tree, "setup-companion-name").is_some());
    assert!(node(&tree, "setup-companion-default").is_some());
}

#[test]
fn hearing_step_names_local_and_cloud_transcription_and_disables_auto_mic() {
    let mut rt = setup();
    jump(&mut rt, "hearing");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "Local Whisper"));
    assert!(text_present(&tree, "OpenAI transcription"));
    assert!(text_present(&tree, "Transcription model"));
    assert!(text_present(&tree, "microphone stays off"));
}

#[test]
fn speech_step_offers_local_engine_choices_without_downloading() {
    let mut rt = setup();
    jump(&mut rt, "speech");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "Local Kokoro"));
    assert!(text_present(&tree, "Pocket TTS"));
    assert!(text_present(&tree, "Moss Nano"));
    assert!(text_present(&tree, "Voice ID"));
    assert!(text_present(&tree, "does not download"));
}

#[test]
fn thinking_step_labels_snappy_balanced_and_deep_presets() {
    let mut rt = setup();
    jump(&mut rt, "thinking");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "Snappy"));
    assert!(text_present(&tree, "Balanced"));
    assert!(text_present(&tree, "Deep"));
    assert!(node(&tree, "setup-asides").is_some());
}

#[test]
fn emotions_step_explains_expression_depends_on_model_and_is_not_a_message() {
    let mut rt = setup();
    jump(&mut rt, "emotions");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "expressions and motion"));
    assert!(text_present(&tree, "never a separate message"));
}

#[test]
fn vision_step_names_direct_and_forward_strategies() {
    let mut rt = setup();
    jump(&mut rt, "vision");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "Image provider ID"));
    assert!(text_present(&tree, "Reply in character"));
    assert!(text_present(&tree, "Describe for the conversation model"));
    assert!(text_present(&tree, "only when you attach an image"));
}

#[test]
fn screen_step_labels_delivery_modes_and_requires_separate_activation() {
    let mut rt = setup();
    jump(&mut rt, "experience");
    press(&mut rt, "setup-module-screen");
    jump(&mut rt, "screen");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "remember your preference"));
    assert!(text_present(&tree, "screen capture stays off"));
    assert!(text_present(&tree, "Text bubbles only"));
    assert!(text_present(&tree, "Voice and bubbles"));
    assert!(text_present(&tree, "Quiet"));
}

#[test]
fn proactivity_step_labels_heartbeat_and_quiet_hour_fields() {
    let mut rt = setup();
    jump(&mut rt, "experience");
    press(&mut rt, "setup-module-proactivity");
    jump(&mut rt, "proactivity");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "start a conversation"));
    assert!(text_present(&tree, "Keep quiet hours"));
    assert!(text_present(&tree, "Quiet from (HH:MM)"));
    assert!(text_present(&tree, "Wake at (HH:MM)"));
}

#[test]
fn artistry_step_matches_deprecation_notice() {
    let mut rt = setup();
    jump(&mut rt, "experience");
    press(&mut rt, "setup-module-artistry");
    jump(&mut rt, "artistry");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "About the image journal"));
    assert!(text_present(&tree, "deprecated"));
    assert!(text_present(&tree, "does not start an image service"));
}

#[test]
fn memory_step_exposes_summary_journal_and_reflection_switches() {
    let mut rt = setup();
    jump(&mut rt, "memory");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "setup-memory-recent").is_some());
    assert!(node(&tree, "setup-memory-journal").is_some());
    assert!(node(&tree, "setup-memory-dream").is_some());
}

#[test]
fn tools_step_requires_separate_permission_and_does_not_launch_processes() {
    let mut rt = setup();
    jump(&mut rt, "experience");
    press(&mut rt, "setup-module-tools");
    jump(&mut rt, "tools");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "setup-tools-search").is_some());
    assert!(node(&tree, "setup-tools-files").is_some());
    assert!(node(&tree, "setup-tools-motion").is_some());
    assert!(text_present(&tree, "does not launch a process"));
}

#[test]
fn finale_step_offers_edit_links_and_defers_creation_until_launch() {
    let mut rt = setup();
    jump(&mut rt, "finale");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "setup-launch").is_some());
    assert!(node(&tree, "setup-edit-persona").is_some());
    assert!(node(&tree, "setup-edit-provider").is_some());
    assert!(node(&tree, "setup-edit-preferences").is_some());
    assert!(text_present(&tree, "Nothing is created until you launch"));
}

#[test]
fn quick_start_entry_offers_quick_start_and_guided_setup() {
    let rt = setup();
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "Quick Start"));
    assert!(text_present(&tree, "Guided Setup"));
    assert!(node(&tree, "setup-quick-start").is_some());
    assert!(node(&tree, "setup-guided").is_some());
}

#[test]
fn module_toggle_prunes_and_restores_its_real_step() {
    let mut rt = setup();
    jump(&mut rt, "experience");
    press(&mut rt, "setup-archetype-quiet");
    wait_for(&mut rt, "setup-user-name");
    press(&mut rt, "setup-all-steps");
    let pruned = rt.accessibility_json();
    assert!(node(&pruned, "setup-jump-hearing").is_none());
    press(&mut rt, "setup-all-steps");
    jump(&mut rt, "experience");
    press(&mut rt, "setup-module-hearing");
    jump(&mut rt, "hearing");
    let restored = rt.accessibility_json();
    assert!(text_present(&restored, "Local Whisper"));
}
