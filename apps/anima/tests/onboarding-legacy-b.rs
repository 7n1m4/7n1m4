// SPDX-License-Identifier: MIT
//! Legacy onboarding catalog, draft-default and atomic-commit behavior.
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app, test_app_with_runtime};
use anima_core::cards::{CharacterCard, parse_card_json};
use anima_core::settings::{OnboardingSettings, SpeechSettings};
use anima_runtime::onboarding::OnboardingError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value as UiValue;
use rune::{Env, Key, KeyEvent, Mods, Runtime as Ui};
use serde_json::{Value, json};
use std::time::Duration;

const SIZE: (f32, f32) = (960.0, 800.0);
const DT: f64 = 1.0 / 60.0;

fn node<'a>(tree: &'a UiValue, key: &str) -> Option<&'a UiValue> {
    if tree.get("key").and_then(UiValue::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn text_present(tree: &UiValue, needle: &str) -> bool {
    ["name", "value"].iter().any(|field| {
        tree.get(field)
            .and_then(UiValue::as_str)
            .is_some_and(|text| text.contains(needle))
    }) || tree
        .get("children")
        .and_then(UiValue::as_array)
        .is_some_and(|children| children.iter().any(|child| text_present(child, needle)))
}

fn field_value<'a>(tree: &'a UiValue, key: &str) -> &'a str {
    fn editor_value(tree: &UiValue) -> Option<&str> {
        if tree.get("role").and_then(UiValue::as_str) == Some("text-input") {
            return tree.get("value").and_then(UiValue::as_str);
        }
        tree.get("children")?
            .as_array()?
            .iter()
            .find_map(editor_value)
    }
    node(tree, key)
        .and_then(editor_value)
        .unwrap_or_else(|| panic!("missing editor value for {key}"))
}

fn assert_guided_radio(tree: &UiValue, key: &str, label: &str, help: &str) {
    let group =
        node(tree, &format!("{key}-guide")).unwrap_or_else(|| panic!("missing {key} guide"));
    let control = node(group, key).unwrap_or_else(|| panic!("missing {key} choice"));
    assert_eq!(
        control.get("role").and_then(UiValue::as_str),
        Some("radio-button")
    );
    assert_eq!(control.get("name").and_then(UiValue::as_str), Some(label));
    assert!(text_present(group, help), "wrong description for {key}");
}

fn companion_order<'a>(tree: &'a UiValue, ids: &mut Vec<&'a str>) {
    if tree.get("role").and_then(UiValue::as_str) == Some("radio-button")
        && let Some(id) = tree
            .get("key")
            .and_then(UiValue::as_str)
            .and_then(|key| key.strip_prefix("setup-companion-"))
    {
        ids.push(id);
    }
    if let Some(children) = tree.get("children").and_then(UiValue::as_array) {
        for child in children {
            companion_order(child, ids);
        }
    }
}

fn assert_selected_companion(tree: &UiValue, selected: &str) {
    for id in ["default", "aria", "lupin"] {
        let states = node(tree, &format!("setup-companion-{id}"))
            .unwrap()
            .get("states")
            .and_then(UiValue::as_array)
            .unwrap();
        let expected = if id == selected {
            "checked"
        } else {
            "unchecked"
        };
        assert!(
            states.iter().any(|s| s.as_str() == Some(expected)),
            "{id} should be {expected}"
        );
    }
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

fn type_text(rt: &mut Ui<State>, key: &str, text: &str) {
    press(rt, key);
    for ch in text.chars() {
        rt.key(KeyEvent::from(Key::Text(ch.to_string())));
    }
    rt.frame(DT);
}

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

fn seed(paths: &ProfilePaths, draft: Value) {
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(database)
        .set(
            "settings/onboarding",
            &json!({"onboarding/v3-draft": draft}),
        )
        .unwrap();
}

fn stored_card(paths: &ProfilePaths, id: &str) -> (CharacterCard, Value) {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let text: String = connection
        .query_row("SELECT document FROM cards WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap();
    (
        parse_card_json(text.as_bytes()).unwrap(),
        serde_json::from_str(&text).unwrap(),
    )
}

fn card_count(paths: &ProfilePaths) -> i64 {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .query_row("SELECT count(*) FROM cards", [], |row| row.get(0))
        .unwrap()
}

fn completed(paths: &ProfilePaths) -> bool {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let value: Option<String> = connection
        .query_row(
            "SELECT value FROM settings WHERE key = 'settings/onboarding'",
            [],
            |row| row.get(0),
        )
        .ok();
    value
        .map(|text| serde_json::from_str::<Value>(&text).unwrap())
        .and_then(|section| section["onboarding/v3-completed"].as_bool())
        .unwrap_or(false)
}

async fn close(runtime: Runtime) {
    runtime.shutdown().await.unwrap();
    drop(runtime);
}

#[test]
fn starter_catalog_commits_ordered_personas_and_unknown_ids_fall_back_to_relu() {
    for (id, name, tag, vessel) in [
        ("default", "ReLU", "default", "preset-live2d-2"),
        ("aria", "Dr. Aria", "aria", "preset-vrm-1"),
        ("lupin", "Lupin", "lupin", "preset-vrm-2"),
        ("unknown", "ReLU", "default", "preset-live2d-2"),
    ] {
        let (_directory, paths) = profile();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let runtime = executor.block_on(async { Runtime::open(paths.clone()).unwrap() });
        let card_id = executor
            .block_on(runtime.handle().commit_starter(id, ""))
            .unwrap();
        executor.block_on(close(runtime));
        let (card, document) = stored_card(&paths, &card_id);
        assert_eq!(card.name(), name, "{id}");
        let tags = document["data"]["tags"].as_array().unwrap();
        assert_eq!(tags[0], "starter");
        assert_eq!(tags[1], tag);
        let airi = &document["data"]["extensions"]["airi"];
        assert_eq!(airi["active_state"]["displayModelId"], vessel);
        assert_eq!(airi["generation"]["known"]["allowedTools"], json!([]));
    }
}

#[test]
fn malformed_or_absent_draft_choices_default_without_mutating_the_draft() {
    for (draft, provider, model) in [
        (
            json!({}),
            if cfg!(target_os = "ios") {
                "apple-core-ai"
            } else {
                "openai"
            },
            "default",
        ),
        (
            json!({"llmProvider": 7, "llmModel": true}),
            if cfg!(target_os = "ios") {
                "apple-core-ai"
            } else {
                "openai"
            },
            "default",
        ),
    ] {
        let (_directory, paths) = profile();
        seed(&paths, draft);
        let executor = tokio::runtime::Runtime::new().unwrap();
        let runtime = executor.block_on(async { Runtime::open(paths.clone()).unwrap() });
        let handle = runtime.handle();
        let id = executor
            .block_on(handle.commit_starter("default", ""))
            .unwrap();
        executor.block_on(close(runtime));
        let (card, document) = stored_card(&paths, &id);
        assert_eq!(card.name(), "ReLU");
        let generation = &document["data"]["extensions"]["airi"]["generation"];
        assert_eq!(generation["provider"], provider);
        assert_eq!(generation["model"], model);
        assert_eq!(
            document["data"]["extensions"]["airi"]["modules"]["consciousness"],
            json!({"provider": provider, "model": model})
        );
    }
}

#[test]
fn supplied_starter_name_is_used_consistently_as_card_identity() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"companionName": "Aria-chan", "personaCardId": "aria"}),
    );
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { Runtime::open(paths.clone()).unwrap() });
    let id = executor
        .block_on(runtime.handle().commit_starter("aria", "Aria-chan"))
        .unwrap();
    executor.block_on(close(runtime));
    let (card, document) = stored_card(&paths, &id);
    assert_eq!(card.name(), "Aria-chan");
    assert_eq!(document["data"]["name"], "Aria-chan");
    assert_eq!(document["data"]["nickname"], "Aria-chan");
}

#[test]
fn repeated_commits_return_the_same_card_and_leave_the_original_draft_untouched() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"personaCardId": "aria", "companionName": ""}),
    );
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { Runtime::open(paths.clone()).unwrap() });
    let handle = runtime.handle();
    let first = executor
        .block_on(handle.commit_starter("aria", ""))
        .unwrap();
    let (_, document) = stored_card(&paths, &first);
    let second = executor
        .block_on(handle.commit_starter("aria", "Changed"))
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(stored_card(&paths, &first).1, document);
    assert_eq!(card_count(&paths), 1);
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["personaCardId"], "aria");
    assert_eq!(saved.draft["companionName"], "");
    executor.block_on(close(runtime));
}

#[test]
fn failed_commit_rolls_back_once_and_retry_creates_exactly_one_companion() {
    let (_directory, paths) = profile();
    seed(&paths, json!({"personaCardId": "lupin"}));
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    database
        .with_connection(|connection| {
            connection.execute_batch(
                "CREATE TRIGGER reject_setup BEFORE INSERT ON cards BEGIN SELECT RAISE(FAIL, 'blocked'); END;",
            )?;
            Ok(())
        })
        .unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { Runtime::open(paths.clone()).unwrap() });
    let handle = runtime.handle();
    assert!(matches!(
        executor.block_on(handle.commit_starter("lupin", "")),
        Err(OnboardingError::Store)
    ));
    assert_eq!(card_count(&paths), 0);
    assert!(!completed(&paths));
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["personaCardId"], "lupin");
    database
        .with_connection(|connection| {
            connection.execute_batch("DROP TRIGGER reject_setup")?;
            Ok(())
        })
        .unwrap();
    let id = executor
        .block_on(handle.commit_starter("lupin", ""))
        .unwrap();
    assert_eq!(card_count(&paths), 1);
    assert!(completed(&paths));
    assert_eq!(stored_card(&paths, &id).0.name(), "Lupin");
    executor.block_on(close(runtime));
}

#[test]
fn setup_screen_exposes_every_step_and_archetype_copy_on_the_real_form() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({
            "experienceArchetype": "swiss-army",
            "modules": {"screen": true}
        }),
    );
    let runtime = Runtime::open(paths).unwrap();
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-experience");
    let tree = rt.accessibility_json();
    for (step, label) in [
        ("welcome", "Welcome"),
        ("triage", "This device"),
        ("appearance", "Appearance"),
        ("experience", "Experience"),
        ("profile", "Your profile"),
        ("vessel", "Physical vessel"),
        ("consciousness", "Reasoning engine"),
        ("persona", "Your companion"),
        ("hearing", "Hearing"),
        ("speech", "Speech"),
        ("thinking", "Thinking"),
        ("emotions", "Emotions"),
        ("vision", "Vision"),
        ("screen", "Screen"),
        ("proactivity", "Proactivity"),
        ("artistry", "Artistry"),
        ("memory", "Memory"),
        ("tools", "Tools"),
        ("finale", "Ready for the stage"),
    ] {
        let key = format!("setup-jump-{step}");
        assert_eq!(
            node(&tree, &key)
                .and_then(|item| item.get("name"))
                .and_then(UiValue::as_str),
            Some(label),
            "wrong visible label for {key}"
        );
    }
    press(&mut rt, "setup-jump-experience");
    wait_for(&mut rt, "setup-archetype-quiet");
    let experience = rt.accessibility_json();
    assert!(text_present(
        &experience,
        "How would you like to spend time together?"
    ));
    assert!(text_present(
        &experience,
        "Choose a preset to reset the module switches and continue. To keep your own mix, adjust the switches below and choose Continue."
    ));
    for (id, label, tag, help) in [
        (
            "quiet",
            "Quiet Observer",
            "Minimalist",
            "Text and memory, without a body or voice.",
        ),
        (
            "casual",
            "Casual Companion",
            "Voice & vision",
            "Dictation, spoken replies and shared photos.",
        ),
        (
            "muse",
            "Creative Muse",
            "Visual focus",
            "Photos, expressive reactions and spoken replies.",
        ),
        (
            "copilot",
            "Executive Copilot",
            "Productivity",
            "Dictation, speech and tool preferences.",
        ),
        (
            "roommate",
            "Ambient Roommate",
            "Proactive presence",
            "Spoken replies, check-in preferences and quiet hours.",
        ),
        (
            "swiss-army",
            "Swiss Army",
            "Most steps",
            "All setup modules except screen awareness.",
        ),
    ] {
        let key = format!("setup-archetype-{id}");
        assert_guided_radio(&experience, &key, label, help);
        assert!(
            text_present(node(&experience, &format!("{key}-guide")).unwrap(), tag),
            "wrong badge for {label}"
        );
    }
    assert!(text_present(
        &experience,
        "10 modules included · 19 guided steps available (of 19)"
    ));
    press(&mut rt, "setup-archetype-quiet");
    wait_for(&mut rt, "setup-user-name");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-persona");
    let pruned = rt.accessibility_json();
    assert!(node(&pruned, "setup-jump-vessel").is_none());
    assert!(node(&pruned, "setup-jump-speech").is_none());
    assert!(node(&pruned, "setup-jump-memory").is_some());
    press(&mut rt, "setup-jump-experience");
    wait_for(&mut rt, "setup-archetype-swiss-army");
    assert!(text_present(
        &rt.accessibility_json(),
        "2 modules included · 10 guided steps available (of 19)"
    ));
    press(&mut rt, "setup-archetype-swiss-army");
    wait_for(&mut rt, "setup-step-profile");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-vessel");
    let restored = rt.accessibility_json();
    assert!(node(&restored, "setup-jump-vessel").is_some());
    assert!(node(&restored, "setup-jump-speech").is_some());
}

#[test]
fn restored_picker_order_titles_and_voices_survive_review_and_launch() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (restored, selected, name, vessel, authored, expected_voice) in [
        (
            "default",
            "default",
            "ReLU",
            "preset-live2d-2",
            false,
            "af_bella",
        ),
        (
            " aria",
            "default",
            "ReLU",
            "preset-live2d-2",
            false,
            "af_bella",
        ),
        (
            "aria",
            "aria",
            "Dr. Aria",
            "preset-vrm-1",
            false,
            "af_sarah",
        ),
        (
            "lupin",
            "lupin",
            "Lupin",
            "preset-vrm-2",
            false,
            "af_nicole",
        ),
        ("relu", "aria", "Dr. Aria", "preset-vrm-1", true, "af_bella"),
    ] {
        let (_directory, paths) = profile();
        let mut draft = json!({
            "currentStep": "persona", "personaCardId": restored,
            "ttsProvider": "kokoro-local", "ttsModel": "q4"
        });
        if authored {
            draft["ttsVoiceId"] = json!("af_bella");
        }
        seed(&paths, draft);
        let runtime = Runtime::open(paths).unwrap();
        let handle = runtime.handle();
        let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
        wait_for(&mut rt, "setup-companion-default");
        let picker = rt.accessibility_json();
        let mut order = Vec::new();
        companion_order(&picker, &mut order);
        assert_eq!(order, ["default", "aria", "lupin"]);
        for (id, label, description) in [
            ("default", "ReLU", "Playful, curious and warm."),
            ("aria", "Dr. Aria", "Analytical, witty and thoughtful."),
            ("lupin", "Lupin", "Quiet, loyal and grounding."),
        ] {
            assert_guided_radio(
                &picker,
                &format!("setup-companion-{id}"),
                label,
                description,
            );
        }
        assert_selected_companion(&picker, if authored { "default" } else { selected });
        if authored {
            // This is an explicit voice matching the factory hint. It must
            // survive changing the starter, unlike an absent voice field.
            press(&mut rt, "setup-companion-aria");
            rt.frame(DT);
            assert_selected_companion(&rt.accessibility_json(), selected);
        }
        press(&mut rt, "setup-all-steps");
        wait_for(&mut rt, "setup-jump-speech");
        press(&mut rt, "setup-jump-speech");
        wait_for(&mut rt, "setup-tts-voice");
        let speech = rt.accessibility_json();
        assert_eq!(
            field_value(&speech, "setup-tts-voice"),
            if authored { "af_bella" } else { "" }
        );
        assert_eq!(field_value(&speech, "setup-tts-model"), "");
        press(&mut rt, "setup-all-steps");
        wait_for(&mut rt, "setup-jump-finale");
        press(&mut rt, "setup-jump-finale");
        wait_for(&mut rt, "setup-launch");
        assert!(text_present(
            &rt.accessibility_json(),
            &format!("Meet {name}.")
        ));
        press(&mut rt, "setup-launch");
        wait_for(&mut rt, "stage-chat");
        let cards = executor.block_on(handle.cards()).unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].name, name);
        let document: Value = serde_json::from_str(&cards[0].document).unwrap();
        assert_eq!(document["data"]["nickname"], name);
        assert_eq!(document["data"]["tags"], json!(["starter", selected]));
        let airi = &document["data"]["extensions"]["airi"];
        assert_eq!(airi["modules"]["displayModelId"], vessel);
        assert_eq!(airi["active_state"]["displayModelId"], vessel);
        let speech = executor
            .block_on(handle.settings::<SpeechSettings>())
            .unwrap();
        assert_eq!(speech.active_provider, "kokoro-local");
        assert_eq!(speech.voice, expected_voice, "restoring {restored:?}");
    }
}

#[test]
fn setup_review_uses_the_chosen_starter_name_when_the_name_field_is_blank() {
    let mut rt =
        test_app("onboarding", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-finale");
    press(&mut rt, "setup-jump-persona");
    wait_for(&mut rt, "setup-companion-aria");
    press(&mut rt, "setup-companion-aria");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-finale");
    press(&mut rt, "setup-jump-finale");
    wait_for(&mut rt, "setup-launch");
    let review = rt.accessibility_json();
    assert!(text_present(&review, "Meet Dr. Aria"));
    press(&mut rt, "setup-edit-persona");
    wait_for(&mut rt, "setup-companion-name");
    type_text(&mut rt, "setup-companion-name", "Our Aria");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-finale");
    press(&mut rt, "setup-jump-finale");
    wait_for(&mut rt, "setup-launch");
    assert!(text_present(&rt.accessibility_json(), "Meet Our Aria"));
}

#[test]
fn asleep_and_malformed_draft_values_never_render_into_the_setup_form() {
    let (_directory, paths) = profile();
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
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "setup-step-profile");
    let tree = rt.accessibility_json();
    assert_eq!(field_value(&tree, "setup-user-name"), "");
    let guide = node(&tree, "setup-user-name-guide").unwrap();
    assert!(text_present(
        guide,
        "For example, Alex. Some starter greetings use this name."
    ));
    type_text(&mut rt, "setup-user-name", "rewritten");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-vessel");
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    rt.key(KeyEvent::from(Key::Backspace));
    rt.frame(DT);
    let saved = executor
        .block_on(
            rt.state
                .runtime_handle()
                .unwrap()
                .settings::<OnboardingSettings>(),
        )
        .unwrap();
    assert_eq!(saved.draft["userName"], "rewritten");
}

#[test]
fn speech_engine_aliases_resolve_to_one_voice_catalog_and_unknown_ids_are_rejected() {
    let (_directory, paths) = profile();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { Runtime::open(paths).unwrap() });
    let handle = runtime.handle();
    for (alias, canonical) in [
        ("kokoro", "kokoro-local"),
        ("pocket", "pocket-tts-local"),
        ("moss", "moss-nano-local"),
    ] {
        let aliased = executor.block_on(handle.provider_voices(alias)).unwrap();
        let direct = executor
            .block_on(handle.provider_voices(canonical))
            .unwrap();
        assert_eq!(aliased.voices.len(), direct.voices.len(), "{alias}");
        assert!(
            aliased
                .voices
                .iter()
                .map(|voice| &voice.id)
                .eq(direct.voices.iter().map(|voice| &voice.id)),
            "wrong voice catalog for {alias}"
        );
    }
    let kokoro = executor
        .block_on(handle.provider_voices("kokoro-local"))
        .unwrap();
    assert!(kokoro.voices.iter().any(|voice| voice.id == "af_bella"));
    assert!(
        executor
            .block_on(handle.provider_voices("unknown-engine"))
            .is_err()
    );
    executor.block_on(close(runtime));
}
