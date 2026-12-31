// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app, test_app_with_runtime};
use anima_core::settings::OnboardingSettings;
use anima_runtime::ProfilePaths;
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
        tree.get(field)
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains(needle))
    }) || tree
        .get("children")
        .and_then(Value::as_array)
        .is_some_and(|children| children.iter().any(|child| text_present(child, needle)))
}

fn named(tree: &Value, key: &str, label: &str) {
    assert_eq!(
        node(tree, key)
            .and_then(|item| item.get("name"))
            .and_then(Value::as_str),
        Some(label),
        "{key}"
    );
}

fn field_named(tree: &Value, key: &str, label: &str) {
    let field = node(tree, key).unwrap_or_else(|| panic!("missing {key}"));
    let input = node(field, "input").unwrap_or_else(|| panic!("missing editor for {key}"));
    assert_eq!(
        input.get("role").and_then(Value::as_str),
        Some("text-input"),
        "{key}"
    );
    assert_eq!(
        input.get("name").and_then(Value::as_str),
        Some(label),
        "{key}"
    );
}

fn checked(tree: &Value, key: &str, expected: bool) {
    let item = node(tree, key).unwrap_or_else(|| panic!("missing {key}"));
    assert!(
        matches!(
            item.get("role").and_then(Value::as_str),
            Some("radio-button" | "switch")
        ),
        "{key}"
    );
    let state = if expected { "checked" } else { "unchecked" };
    assert!(
        item.get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| { states.iter().any(|entry| entry.as_str() == Some(state)) }),
        "{key} not {state}"
    );
}

fn guided(tree: &Value, key: &str, label: &str, explanation: &str) {
    let group =
        node(tree, &format!("{key}-guide")).unwrap_or_else(|| panic!("missing help for {key}"));
    named(group, key, label);
    assert!(
        text_present(group, explanation),
        "{key} missing visible {explanation}"
    );
    assert!(
        node(group, key)
            .and_then(|item| item.get("description"))
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains(explanation)),
        "{key} missing accessible help"
    );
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

fn seeded(
    executor: &tokio::runtime::Runtime,
    draft: serde_json::Value,
) -> (tempfile::TempDir, Ui<State>) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = executor.block_on(async {
        let runtime = anima_runtime::Runtime::open(paths).unwrap();
        runtime
            .handle()
            .update::<OnboardingSettings>(move |settings| settings.draft = draft)
            .await
            .unwrap();
        runtime
    });
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    (directory, rt)
}

fn saved(executor: &tokio::runtime::Runtime, rt: &Ui<State>) -> serde_json::Value {
    executor
        .block_on(
            rt.state
                .runtime_handle()
                .unwrap()
                .settings::<OnboardingSettings>(),
        )
        .unwrap()
        .draft
}

fn jump(rt: &mut Ui<State>, step: &str) {
    press(rt, "setup-all-steps");
    go(rt, &format!("setup-jump-{step}"), step);
}

fn go(rt: &mut Ui<State>, key: &str, step: &str) {
    press(rt, key);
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

fn ordered_keys(tree: &Value, prefix: &str, keys: &mut Vec<String>) {
    if let Some(key) = tree
        .get("key")
        .and_then(Value::as_str)
        .filter(|key| key.starts_with(prefix) && !key.ends_with("-guide"))
    {
        keys.push(key.to_owned());
    }
    if let Some(children) = tree.get("children").and_then(Value::as_array) {
        for child in children {
            ordered_keys(child, prefix, keys);
        }
    }
}

#[test]
fn canonical_steps_render_labels_in_declaration_order_with_welcome_first_and_finale_last() {
    let mut rt = setup();
    press(&mut rt, "setup-all-steps");
    let tree = rt.accessibility_json();
    let mut keys = Vec::new();
    ordered_keys(&tree, "setup-jump-", &mut keys);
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
    assert!(text_present(
        &tree,
        "on-device engine needs an installed model"
    ));
    assert!(text_present(
        &tree,
        "cloud provider receives the conversation"
    ));
    assert!(text_present(
        &tree,
        "Saving an ID does not test the connection"
    ));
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
    assert!(text_present(&tree, "personality and opening greetings"));
    guided(
        &tree,
        "setup-persona-import",
        "Import a character card",
        "import a PNG or JSON card",
    );
    assert!(text_present(
        &tree,
        "Importing a card does not replace this starter"
    ));
    assert!(text_present(&tree, "Leave the name blank to use ReLU."));
    press(&mut rt, "setup-companion-lupin");
    rt.frame(DT);
    let changed = rt.accessibility_json();
    checked(&changed, "setup-companion-lupin", true);
    assert!(text_present(&changed, "Leave the name blank to use Lupin."));
    assert!(!text_present(&changed, "Leave the name blank to use ReLU."));
    press(&mut rt, "setup-persona-import");
    wait_for(&mut rt, "library-refresh");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let draft = saved(&executor, &rt);
    assert_eq!(draft["personaCardId"], "lupin");
    assert_eq!(draft["currentStep"], "persona");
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
    guided(
        &tree,
        "setup-stt-local",
        "Local Whisper",
        "Transcribe on this device",
    );
    guided(
        &tree,
        "setup-stt-openai",
        "OpenAI transcription",
        "sends the audio you submit to OpenAI",
    );
    press(&mut rt, "setup-stt-openai");
    jump(&mut rt, "finale");
    let review = rt.accessibility_json();
    assert!(text_present(&review, "OpenAI receives audio you submit"));
    assert!(text_present(&review, "microphone stays off during setup"));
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
    assert!(text_present(
        &tree,
        "playback is unavailable in this version"
    ));
    assert!(text_present(&tree, "For the local engines above"));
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
    let mut keys = Vec::new();
    ordered_keys(&tree, "setup-pacing-", &mut keys);
    assert_eq!(
        keys,
        [
            "setup-pacing-snappy",
            "setup-pacing-balanced",
            "setup-pacing-deep"
        ]
    );
    assert!(text_present(&tree, "not a guarantee of how fast"));
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (id, label, help) in [
        ("snappy", "Snappy", "Quick exchanges with little pause"),
        (
            "balanced",
            "Balanced",
            "conversational rhythm with room to think",
        ),
        ("deep", "Deep", "slower pace for complex questions"),
    ] {
        let key = format!("setup-pacing-{id}");
        guided(&tree, &key, label, help);
        press(&mut rt, &key);
        rt.frame(DT);
        let selection = rt.accessibility_json();
        for candidate in &keys {
            checked(&selection, candidate, candidate == &key);
        }
        go(&mut rt, "setup-next", "emotions");
        assert_eq!(saved(&executor, &rt)["pacingPreset"], id);
        go(&mut rt, "setup-back", "thinking");
        checked(&rt.accessibility_json(), &key, true);
    }
}

#[test]
fn emotions_step_explains_expression_depends_on_model_and_is_not_a_message() {
    let mut rt = setup();
    jump(&mut rt, "emotions");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "expressions and motion"));
    assert!(text_present(&tree, "never a separate message"));
    assert!(text_present(
        &tree,
        "directs them to the matching character"
    ));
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
    assert!(text_present(&tree, "conversation provider can receive it"));
    assert!(text_present(&tree, "currently uses the conversation model"));
}

#[test]
fn screen_step_labels_delivery_modes_and_requires_separate_activation() {
    let mut rt = setup();
    jump(&mut rt, "experience");
    press(&mut rt, "setup-module-screen");
    jump(&mut rt, "screen");
    wait_for(&mut rt, "setup-awareness-review");
    let tree = rt.accessibility_json();
    named(&tree, "setup-awareness-review", "Review access");
    assert!(node(&tree, "setup-awareness-list").is_none());
    assert!(text_present(&tree, "Text bubbles only"));
    assert!(text_present(&tree, "Voice and bubbles"));
    assert!(text_present(&tree, "Quiet"));
    let interest = node(&tree, "setup-screen-enabled").unwrap();
    let was_on = interest.get("name").and_then(Value::as_str) == Some("Screen interest: On");
    guided(
        &tree,
        "setup-screen-enabled",
        if was_on {
            "Screen interest: On"
        } else {
            "Screen interest: Off"
        },
        "never grants screen access",
    );
    checked(&tree, "setup-screen-enabled", was_on);
    press(&mut rt, "setup-awareness-review");
    wait_for(&mut rt, "setup-awareness-list");
    press(&mut rt, "setup-screen-enabled");
    rt.frame(DT);
    let toggled = rt.accessibility_json();
    named(
        &toggled,
        "setup-screen-enabled",
        if was_on {
            "Screen interest: Off"
        } else {
            "Screen interest: On"
        },
    );
    checked(&toggled, "setup-screen-enabled", !was_on);
    named(&toggled, "setup-awareness-review", "Review access");
    assert!(node(&toggled, "setup-awareness-list").is_none());
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (suffix, label, help, mode) in [
        (
            "bubble",
            "Text bubbles only",
            "without a spoken reaction",
            "bubble-only",
        ),
        (
            "voice",
            "Voice only",
            "without showing a bubble",
            "voice-only",
        ),
        (
            "muted",
            "Quiet",
            "No spoken reaction or text notification",
            "muted",
        ),
    ] {
        let key = format!("setup-screen-{suffix}");
        guided(&tree, &key, label, help);
        press(&mut rt, &key);
        jump(&mut rt, "finale");
        assert_eq!(saved(&executor, &rt)["screenWatcherMode"], mode);
        jump(&mut rt, "screen");
        wait_for(&mut rt, "setup-awareness-review");
        let restored = rt.accessibility_json();
        checked(&restored, &key, true);
        named(&restored, "setup-awareness-review", "Review access");
        assert!(node(&restored, "setup-awareness-list").is_none());
    }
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
    field_named(&tree, "setup-bed-time", "Quiet from (HH:MM)");
    field_named(&tree, "setup-wake-time", "Wake at (HH:MM)");
    assert!(text_present(&tree, "does not run automatic check-ins"));
    assert!(text_present(
        node(&tree, "setup-schedule-guide").unwrap(),
        "quiet period from bedtime until you wake up"
    ));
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
    assert!(text_present(&tree, "image generation is disabled"));
    assert!(text_present(
        &tree,
        "leaves existing images and Artistry preferences in place"
    ));
    assert!(!text_present(&tree, "Pollinations"));
    jump(&mut rt, "memory");
    let memory = rt.accessibility_json();
    assert!(text_present(
        &memory,
        "Preferred context: 3 days of daily summaries"
    ));
    assert!(text_present(&memory, "not a deletion schedule"));
}

#[test]
fn memory_step_exposes_summary_journal_and_reflection_switches() {
    let mut rt = setup();
    jump(&mut rt, "memory");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "setup-memory-recent").is_some());
    assert!(text_present(&tree, "Chat can still use recent summaries"));
    assert!(node(&tree, "setup-memory-journal").is_some());
    assert!(node(&tree, "setup-memory-dream").is_some());
    named(&tree, "setup-memory-recent", "Recent summaries: On");
    named(&tree, "setup-memory-journal", "Long-term journal: On");
    named(&tree, "setup-memory-lifetime", "Lifetime memory: On");
    named(&tree, "setup-memory-dream", "Memory reflection: On");
    assert!(text_present(
        node(&tree, "setup-memory-journal-guide").unwrap(),
        "add or delete entries, not rewrite them"
    ));
    assert!(text_present(
        node(&tree, "setup-memory-lifetime-guide").unwrap(),
        "relationship milestones"
    ));
    assert!(text_present(
        node(&tree, "setup-memory-dream-guide").unwrap(),
        "does not schedule background work"
    ));
    press(&mut rt, "setup-memory-lifetime");
    jump(&mut rt, "finale");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let draft = saved(&executor, &rt);
    assert_eq!(draft["memoryLifetimeEnabled"], false);
    assert_eq!(draft["memoryLongTermJournalEnabled"], true);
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
    assert!(text_present(
        &tree,
        "need separate configuration and permission"
    ));
    guided(
        &tree,
        "setup-tools-search",
        "Web search: Off",
        "information from the web",
    );
    guided(
        &tree,
        "setup-tools-files",
        "Filesystem tools: Off",
        "files through a separately configured tool",
    );
    guided(
        &tree,
        "setup-tools-motion",
        "Motion generation: Off",
        "movement for a character",
    );
}

#[test]
fn finale_step_offers_edit_links_and_defers_creation_until_launch() {
    let mut rt = setup();
    let welcome = rt.accessibility_json();
    assert!(text_present(&welcome, "Anima Companion Setup"));
    assert!(text_present(&welcome, "setup draft stays on this device"));
    assert!(text_present(&welcome, "Cloud providers can receive"));
    named(&welcome, "setup-skip", "Setup Later");
    jump(&mut rt, "finale");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "setup-launch").is_some());
    assert!(node(&tree, "setup-edit-persona").is_some());
    assert!(node(&tree, "setup-edit-provider").is_some());
    assert!(node(&tree, "setup-edit-preferences").is_some());
    assert!(text_present(&tree, "Nothing is created until you launch"));
    assert!(text_present(
        &tree,
        "choices stay here so you can try again"
    ));
    assert!(text_present(&tree, "Anima will choose a default provider"));
    assert!(text_present(&tree, "Playback needs an installed model"));
    for _ in 0..2 {
        named(
            &rt.accessibility_json(),
            "setup-launch",
            "Launch Anima Stage",
        );
        jump(&mut rt, "welcome");
        assert!(text_present(&rt.accessibility_json(), "Welcome to Anima"));
        jump(&mut rt, "finale");
    }
}

#[test]
fn quick_start_entry_offers_quick_start_and_guided_setup() {
    let mut rt = setup();
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "Quick Start"));
    assert!(text_present(&tree, "Guided Setup"));
    assert!(node(&tree, "setup-quick-start").is_some());
    assert!(node(&tree, "setup-guided").is_some());
    assert!(text_present(&tree, "Welcome to Anima"));
    assert!(text_present(
        &tree,
        "text chats, spoken replies or a quiet presence"
    ));
    assert!(text_present(&tree, "Voice needs a configured engine"));
    assert!(text_present(&tree, "setup draft stays on this device"));
    assert!(text_present(
        &tree,
        "Cloud providers can receive messages, images or audio"
    ));
    assert!(!text_present(&tree, "100% Offline"));
    guided(
        &tree,
        "setup-quick-start",
        "Quick Start (60s)",
        "voice and pacing if included",
    );
    guided(
        &tree,
        "setup-guided",
        "Guided Setup",
        "appearance, profile, body and individual modules",
    );
    named(&tree, "setup-skip", "Setup Later");
    assert!(text_present(
        &tree,
        "without creating a companion or applying these preferences"
    ));
    go(&mut rt, "setup-guided", "triage");
    let local = rt.accessibility_json();
    named(&local, "setup-progress", "Step 2 of 15 · This device");
    named(&local, "setup-previous-step", "Previous step");
    named(&local, "setup-next-step", "Next step");
    named(&local, "setup-all-steps", "All Onboarding Steps");
    assert!(text_present(&local, "No account is required"));
    assert!(text_present(
        &local,
        "stored in this device's local profile"
    ));
    assert!(text_present(&local, "no automatic sync"));
    assert!(text_present(
        &local,
        "Local storage does not make a cloud provider offline"
    ));
    guided(
        &local,
        "setup-import",
        "Import a local backup",
        "Inspect a backup in Data Management",
    );
    guided(
        &local,
        "setup-import-card",
        "Import a character card",
        "PNG or JSON card into the library",
    );
}

#[test]
fn module_toggle_prunes_and_restores_its_real_step() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_dir, mut rt) = seeded(
        &executor,
        json!({
            "currentStep": "experience", "experienceArchetype": "casual",
            "vesselDisplayModelId": "preset-live2d-2", "screenWatcherEnabled": true
        }),
    );
    let before = rt.accessibility_json();
    checked(&before, "setup-archetype-quiet", false);
    checked(&before, "setup-archetype-casual", true);
    for (id, name, tag, description) in [
        (
            "quiet",
            "Quiet Observer",
            "Minimalist",
            "Text and memory, without a body or voice",
        ),
        (
            "casual",
            "Casual Companion",
            "Voice & vision",
            "Dictation, spoken replies and shared photos",
        ),
        (
            "muse",
            "Creative Muse",
            "Visual focus",
            "Photos, expressive reactions and spoken replies",
        ),
        (
            "copilot",
            "Executive Copilot",
            "Productivity",
            "Dictation, speech and tool preferences",
        ),
        (
            "roommate",
            "Ambient Roommate",
            "Proactive presence",
            "Spoken replies, check-in preferences and quiet hours",
        ),
        (
            "swiss-army",
            "Swiss Army",
            "Most steps",
            "All setup modules except screen awareness",
        ),
    ] {
        let key = format!("setup-archetype-{id}");
        guided(&before, &key, name, description);
        assert!(
            text_present(node(&before, &format!("{key}-guide")).unwrap(), tag),
            "wrong badge for {name}"
        );
    }
    checked(&before, "setup-module-hearing", true);
    assert!(text_present(
        &before,
        "6 modules included · 15 guided steps available (of 19)"
    ));
    assert!(text_present(
        &before,
        "reset the module switches and continue"
    ));
    assert!(text_present(
        &before,
        "Voice preferences can still be saved for skipped pages"
    ));
    for (id, label, help) in [
        (
            "hearing",
            "Hearing: On",
            "Transcribe speech locally or in the cloud",
        ),
        ("speech", "Speech: On", "Choose how replies sound"),
        (
            "thinking",
            "Thinking: On",
            "Set the pace and thinking asides",
        ),
        ("emotions", "Emotions: On", "Explore expressions and motion"),
        ("vision", "Vision: On", "handle attached photos"),
        ("screen", "Screen: Off", "without granting screen access"),
        (
            "proactivity",
            "Proactivity: Off",
            "Plan check-ins and quiet hours",
        ),
        (
            "artistry",
            "Artistry: Off",
            "deprecated). No image service runs",
        ),
        (
            "memory",
            "Memory: On",
            "summaries, journal context and reflection",
        ),
        (
            "tools",
            "Tools: Off",
            "Search, files and motion need separate permission",
        ),
    ] {
        guided(&before, &format!("setup-module-{id}"), label, help);
    }
    go(&mut rt, "setup-archetype-quiet", "profile");
    wait_for(&mut rt, "setup-user-name");
    let draft = saved(&executor, &rt);
    assert_eq!(draft["experienceArchetype"], "quiet");
    assert_eq!(draft["modules"]["hearing"], false);
    assert_eq!(draft["modules"]["speech"], false);
    assert_eq!(draft["modules"]["memory"], true);
    assert_eq!(draft["vesselDisplayModelId"], "");
    assert_eq!(draft["screenWatcherEnabled"], false);
    press(&mut rt, "setup-all-steps");
    let pruned = rt.accessibility_json();
    assert!(node(&pruned, "setup-jump-hearing").is_none());
    press(&mut rt, "setup-all-steps");
    jump(&mut rt, "experience");
    assert!(text_present(
        &rt.accessibility_json(),
        "2 modules included · 10 guided steps available (of 19)"
    ));
    press(&mut rt, "setup-module-tools");
    rt.frame(DT);
    assert!(text_present(
        &rt.accessibility_json(),
        "1 module included · 9 guided steps available (of 19)"
    ));
    press(&mut rt, "setup-module-tools");
    press(&mut rt, "setup-module-hearing");
    rt.frame(DT);
    assert!(text_present(
        &rt.accessibility_json(),
        "3 modules included · 11 guided steps available (of 19)"
    ));
    jump(&mut rt, "hearing");
    let restored = rt.accessibility_json();
    assert!(text_present(&restored, "Local Whisper"));
}

#[test]
fn appearance_keeps_the_requested_language_until_an_explicit_english_choice() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_dir, mut rt) = seeded(
        &executor,
        json!({
            "currentStep": "appearance", "themeMode": "light", "language": "ja"
        }),
    );
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "Language & Appearance"));
    named(&tree, "setup-progress", "Step 3 of 15 · Appearance");
    guided(
        &tree,
        "setup-theme-dark",
        "Dark",
        "Light text on dark surfaces",
    );
    guided(
        &tree,
        "setup-theme-light",
        "Light",
        "Dark text on light surfaces",
    );
    guided(
        &tree,
        "setup-language-en",
        "English",
        "only interface language available here",
    );
    checked(&tree, "setup-language-en", false);
    checked(&tree, "setup-theme-light", true);
    checked(&tree, "setup-theme-dark", false);
    press(&mut rt, "setup-theme-dark");
    rt.frame(DT);
    let edited = rt.accessibility_json();
    checked(&edited, "setup-theme-dark", true);
    checked(&edited, "setup-theme-light", false);
    assert!(node(&edited, "setup-step-appearance").is_some());
    go(&mut rt, "setup-next", "experience");
    let experience = rt.accessibility_json();
    named(&experience, "setup-progress", "Step 4 of 15 · Experience");
    assert!(text_present(
        &experience,
        "How would you like to spend time together?"
    ));
    let draft = saved(&executor, &rt);
    assert_eq!(draft["themeMode"], "dark");
    assert_eq!(draft["language"], "ja");
    assert_eq!(draft["currentStep"], "experience");
    go(&mut rt, "setup-back", "appearance");
    named(
        &rt.accessibility_json(),
        "setup-theme-current",
        "Keep current theme",
    );
    press(&mut rt, "setup-theme-current");
    press(&mut rt, "setup-language-en");
    go(&mut rt, "setup-next", "experience");
    let draft = saved(&executor, &rt);
    assert_eq!(draft["language"], "en");
    assert_eq!(draft["themeMode"], "system");
}

#[test]
fn appearance_groups_each_swatch_and_resets_only_the_local_accent() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_dir, mut rt) = seeded(
        &executor,
        json!({
            "currentStep":"appearance", "language":"ja", "themeMode":"light", "themeHue":2.17
        }),
    );
    press(&mut rt, "setup-appearance-options");
    wait_for(&mut rt, "setup-appearance-choices");
    let tree = rt.accessibility_json();
    for (index, (heading, names)) in [
        (
            "Warm & Fire",
            [
                "Crimson",
                "Coral",
                "Tangerine",
                "Marigold",
                "Amber",
                "Lemon",
            ],
        ),
        (
            "Earth & Flora",
            ["Lime", "Emerald", "Mint", "Jade", "Viridian", "Teal"],
        ),
        (
            "Ocean & Sky",
            [
                "Turquoise",
                "Cyan",
                "Cerulean",
                "Cobalt",
                "Sapphire",
                "Denim",
            ],
        ),
        (
            "Royal & Bloom",
            ["Indigo", "Amethyst", "Violet", "Fuchsia", "Magenta", "Rose"],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let group = node(&tree, &format!("setup-accent-group-{index}")).unwrap();
        assert!(text_present(group, heading));
        for name in names {
            named(
                group,
                &format!("setup-accent-{}", name.to_ascii_lowercase()),
                name,
            );
        }
    }
    guided(
        &tree,
        "setup-accent-reset",
        "Reset to Anima cyan",
        "Language and theme stay on this device. There is no automatic sync.",
    );
    assert!(text_present(&tree, "Continue to Experience"));
    assert!(text_present(
        node(&tree, "setup-accent-active").unwrap(),
        "Rose (2.17°)"
    ));
    press(&mut rt, "setup-accent-reset");
    rt.frame(DT);
    let reset = rt.accessibility_json();
    assert!(text_present(
        node(&reset, "setup-accent-active").unwrap(),
        "Cyan (220.44°)"
    ));
    checked(&reset, "setup-theme-light", true);
    go(&mut rt, "setup-next", "experience");
    let draft = saved(&executor, &rt);
    assert_eq!(draft["themeHue"], 220.44);
    assert_eq!(draft["language"], "ja");
    assert_eq!(draft["themeMode"], "light");
    go(&mut rt, "setup-back", "appearance");
    assert!(node(&rt.accessibility_json(), "setup-appearance-choices").is_none());
}

#[test]
fn quick_start_review_distinguishes_skipping_a_body_from_restoring_the_starter() {
    let mut rt = setup();
    let executor = tokio::runtime::Runtime::new().unwrap();
    go(&mut rt, "setup-quick-start", "consciousness");
    let provider = rt.accessibility_json();
    field_named(&provider, "setup-llm-provider", "Provider ID (optional)");
    field_named(&provider, "setup-llm-model", "Model ID (optional)");
    assert!(text_present(
        &provider,
        "on-device engine needs an installed model"
    ));
    assert!(text_present(
        &provider,
        "cloud provider receives the conversation"
    ));
    press(&mut rt, "setup-llm-provider");
    rt.key(KeyEvent::from(Key::Text("private-provider-name".into())));
    go(&mut rt, "setup-next", "persona");
    let persona = rt.accessibility_json();
    field_named(&persona, "setup-companion-name", "Your companion's name");
    guided(
        &persona,
        "setup-persona-import",
        "Import a character card",
        "import a PNG or JSON card",
    );
    press(&mut rt, "setup-companion-aria");
    go(&mut rt, "setup-next", "speech");
    field_named(&rt.accessibility_json(), "setup-tts-voice", "Voice ID");
    press(&mut rt, "setup-tts-pocket");
    go(&mut rt, "setup-next", "thinking");
    go(&mut rt, "setup-next", "finale");
    let review = rt.accessibility_json();
    named(&review, "setup-launch", "Launch Anima Stage");
    assert!(text_present(
        &review,
        "Meet Dr. Aria. Your companion will start with the starter model."
    ));
    assert!(text_present(
        &review,
        "provider selected, connection not tested"
    ));
    assert!(!text_present(&review, "private-provider-name"));
    assert!(text_present(
        &review,
        "Pocket TTS and Moss Nano playback is unavailable"
    ));
    assert!(text_present(&review, "microphone stays off during setup"));
    go(&mut rt, "setup-edit-vessel", "vessel");
    field_named(
        &rt.accessibility_json(),
        "setup-vessel",
        "Display model catalog ID",
    );
    go(&mut rt, "setup-no-vessel", "consciousness");
    assert_eq!(saved(&executor, &rt)["vesselDisplayModelId"], "");
    jump(&mut rt, "finale");
    assert!(text_present(
        &rt.accessibility_json(),
        "Meet Dr. Aria. Your companion will start without a body."
    ));
    go(&mut rt, "setup-edit-vessel", "vessel");
    assert!(text_present(&rt.accessibility_json(), "No body selected"));
    press(&mut rt, "setup-starter-vessel");
    rt.frame(DT);
    assert!(text_present(
        &rt.accessibility_json(),
        "Using the starter model"
    ));
    jump(&mut rt, "finale");
    let draft = saved(&executor, &rt);
    assert!(draft.get("vesselDisplayModelId").is_none());
    assert_eq!(draft["quickStart"], true);
    assert_eq!(draft["personaCardId"], "aria");
    assert!(text_present(
        &rt.accessibility_json(),
        "Meet Dr. Aria. Your companion will start with the starter model."
    ));
}

#[test]
fn quiet_review_ignores_a_stale_body_and_flags_an_all_space_provider() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_dir, mut rt) = seeded(
        &executor,
        json!({
            "currentStep": "persona", "experienceArchetype": "quiet", "vesselDisplayModelId": "preset-vrm-2",
            "personaCardId": "lupin", "companionName": "  ", "llmProvider": "   ", "userName": ""
        }),
    );
    jump(&mut rt, "finale");
    let tree = rt.accessibility_json();
    assert!(text_present(
        &tree,
        "Meet Lupin. Your companion will start without a body."
    ));
    assert!(text_present(&tree, "Experience: Quiet Observer"));
    assert!(!text_present(&tree, "Richy"));
    assert!(text_present(
        node(&tree, "setup-greeting").unwrap(),
        "All is secure, there."
    ));
    assert!(node(&tree, "setup-edit-vessel").is_none());
    assert!(text_present(
        &tree,
        "provider ID contains spaces only. Clear it to use the default"
    ));
    assert!(!text_present(&tree, "will choose a default provider"));
    assert!(text_present(&tree, "Hearing: setup skipped"));
    assert!(text_present(
        &tree,
        "Speech: automatic playback will be off"
    ));
}

#[test]
fn asides_respect_explicit_false_and_do_not_change_check_ins() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    for stored in [None, Some(false)] {
        let mut draft = json!({
            "currentStep": "thinking", "modules": {"proactivity": true}, "heartbeatsEnabled": true
        });
        if let Some(value) = stored {
            draft["subconsciousAsides"] = value.into();
        }
        let (_dir, mut rt) = seeded(&executor, draft);
        let initial = rt.accessibility_json();
        let was_on = stored.unwrap_or(true);
        checked(&initial, "setup-asides", was_on);
        let guide = node(&initial, "setup-asides-guide").unwrap();
        assert!(text_present(guide, "Setup does not authorize speech"));
        assert!(text_present(guide, "approve"));
        assert!(text_present(guide, "in Chat for one send"));
        press(&mut rt, "setup-asides");
        rt.frame(DT);
        let toggled = rt.accessibility_json();
        assert!(node(&toggled, "setup-step-thinking").is_some());
        checked(&toggled, "setup-asides", !was_on);
        jump(&mut rt, "proactivity");
        checked(&rt.accessibility_json(), "setup-heartbeats", true);
        let saved = saved(&executor, &rt);
        assert_eq!(saved["heartbeatsEnabled"], true);
        assert_eq!(saved["subconsciousAsides"], !was_on);
        jump(&mut rt, "thinking");
        checked(&rt.accessibility_json(), "setup-asides", !was_on);
    }
}

#[test]
fn profile_theme_and_tool_interests_remain_independent_across_pages() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_dir, mut rt) = seeded(
        &executor,
        json!({
            "currentStep": "profile", "userName": "", "themeMode": "dark", "modules": {"tools": true}
        }),
    );
    let profile = rt.accessibility_json();
    field_named(&profile, "setup-user-name", "Your name");
    assert!(text_present(
        node(&profile, "setup-user-bio-guide").unwrap(),
        "Optional. Share a few interests"
    ));
    assert!(text_present(
        node(&profile, "setup-user-prompt-guide").unwrap(),
        "Leave out anything you want to keep private"
    ));
    press(&mut rt, "setup-user-name");
    rt.key(KeyEvent::from(Key::Text("Lin".into())));
    jump(&mut rt, "appearance");
    checked(&rt.accessibility_json(), "setup-theme-dark", true);
    press(&mut rt, "setup-theme-light");
    jump(&mut rt, "tools");
    let tools = rt.accessibility_json();
    assert!(text_present(&tools, "Setup does not launch a process"));
    checked(&tools, "setup-tools-search", false);
    press(&mut rt, "setup-tools-search");
    jump(&mut rt, "profile");
    assert!(text_present(&rt.accessibility_json(), "Lin"));
    jump(&mut rt, "tools");
    checked(&rt.accessibility_json(), "setup-tools-search", true);
    let draft = saved(&executor, &rt);
    assert_eq!(draft["userName"], "Lin");
    assert_eq!(draft["themeMode"], "light");
    assert_eq!(draft["mcpWebSearchEnabled"], true);
    assert_eq!(draft["mcpFilesystemEnabled"], false);
}

#[test]
fn summary_window_shows_the_saved_duration_only_when_included() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (days, duration) in [(1, "1 day"), (7, "7 days"), (30, "30 days")] {
        let (_dir, mut rt) = seeded(
            &executor,
            json!({
                "currentStep": "memory", "memoryShortTermEnabled": true, "memoryShortTermWindowSize": days
            }),
        );
        let tree = rt.accessibility_json();
        assert!(text_present(
            &tree,
            &format!("Preferred context: {duration} of daily summaries.")
        ));
        assert!(text_present(&tree, "not a deletion schedule"));
        press(&mut rt, "setup-memory-recent");
        rt.frame(DT);
        assert!(!text_present(
            &rt.accessibility_json(),
            "Preferred context:"
        ));
        jump(&mut rt, "finale");
        let draft = saved(&executor, &rt);
        assert_eq!(draft["memoryShortTermEnabled"], false);
        assert_eq!(draft["memoryShortTermWindowSize"], days);
    }
}
