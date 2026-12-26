// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app, test_app_with_runtime};
use anima_core::settings::{
    HearingSettings, OnboardingSettings, SpeechSettings, UserProfileSettings,
};
use anima_runtime::ProfilePaths;
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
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

fn press(rt: &mut Runtime<State>, key: &str) {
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

fn wait_for(rt: &mut Runtime<State>, key: &str) {
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), key).is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("setup did not expose {key}");
}

fn setup() -> Runtime<State> {
    let mut rt =
        test_app("onboarding", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    rt
}

fn jump(rt: &mut Runtime<State>, step: &str) {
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

fn type_text(rt: &mut Runtime<State>, key: &str, text: &str) {
    press(rt, key);
    for ch in text.chars() {
        rt.key(KeyEvent::from(Key::Text(ch.to_string())));
    }
    rt.frame(DT);
}

fn replace_text(rt: &mut Runtime<State>, key: &str, text: &str) {
    press(rt, key);
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    rt.key(KeyEvent::from(Key::Backspace));
    rt.key(KeyEvent::from(Key::Text(text.into())));
    rt.frame(DT);
}

#[test]
fn quiet_selection_prunes_body_and_voice_but_keeps_profile_when_revisited() {
    let mut rt = setup();
    assert!(text_present(&rt.accessibility_json(), "Welcome to Anima"));
    assert!(node(&rt.accessibility_json(), "setup-back").is_none());
    press(&mut rt, "setup-all-steps");
    assert!(node(&rt.accessibility_json(), "setup-jump-vessel").is_some());
    press(&mut rt, "setup-jump-welcome");
    wait_for(&mut rt, "setup-next");
    for step in ["triage", "appearance", "experience"] {
        press(&mut rt, "setup-next");
        wait_for(&mut rt, &format!("setup-step-{step}"));
        wait_for(&mut rt, "setup-next");
    }
    press(&mut rt, "setup-archetype-quiet");
    wait_for(&mut rt, "setup-user-name");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let saved = executor
        .block_on(
            rt.state
                .runtime_handle()
                .unwrap()
                .settings::<OnboardingSettings>(),
        )
        .unwrap();
    assert_eq!(saved.draft["experienceArchetype"], "quiet");
    assert_eq!(saved.draft["modules"]["hearing"], false);
    assert_eq!(saved.draft["modules"]["speech"], false);
    assert_eq!(saved.draft["modules"]["memory"], true);
    assert_eq!(saved.draft["modules"]["tools"], true);
    assert_eq!(saved.draft["vesselDisplayModelId"], "");
    assert_eq!(saved.draft["screenWatcherEnabled"], false);
    assert_eq!(saved.draft["heartbeatsEnabled"], false);
    type_text(&mut rt, "setup-user-name", " Ada");
    press(&mut rt, "setup-back");
    wait_for(&mut rt, "setup-archetype-quiet");
    press(&mut rt, "setup-all-steps");
    let steps = rt.accessibility_json();
    assert!(node(&steps, "setup-jump-vessel").is_none());
    assert!(node(&steps, "setup-jump-speech").is_none());
    assert!(node(&steps, "setup-jump-hearing").is_none());
    assert!(node(&steps, "setup-jump-memory").is_some());
    assert!(node(&steps, "setup-jump-tools").is_some());
    press(&mut rt, "setup-jump-profile");
    wait_for(&mut rt, "setup-user-name");
    assert!(text_present(&rt.accessibility_json(), "Ada"));
}

#[test]
fn module_controls_change_real_step_navigation_and_screen_is_independent() {
    let mut rt = setup();
    jump(&mut rt, "experience");
    press(&mut rt, "setup-module-speech");
    press(&mut rt, "setup-module-screen");
    press(&mut rt, "setup-all-steps");
    let steps = rt.accessibility_json();
    assert!(node(&steps, "setup-jump-speech").is_none());
    assert!(node(&steps, "setup-jump-screen").is_some());
    assert!(node(&steps, "setup-jump-vision").is_some());
    assert!(node(&steps, "setup-jump-proactivity").is_none());
    press(&mut rt, "setup-jump-screen");
    wait_for(&mut rt, "setup-screen-enabled");
}

#[test]
fn companion_choices_and_review_keep_user_edits_without_secret_controls() {
    let mut rt = setup();
    jump(&mut rt, "persona");
    assert!(node(&rt.accessibility_json(), "setup-companion-default").is_some());
    assert!(node(&rt.accessibility_json(), "setup-companion-aria").is_some());
    assert!(node(&rt.accessibility_json(), "setup-companion-lupin").is_some());
    press(&mut rt, "setup-companion-aria");
    type_text(&mut rt, "setup-companion-name", "Our Aria");
    jump(&mut rt, "consciousness");
    assert!(text_present(&rt.accessibility_json(), "Provider settings"));
    assert!(!text_present(&rt.accessibility_json(), "API key"));
    jump(&mut rt, "finale");
    let review = rt.accessibility_json();
    assert!(text_present(&review, "Our Aria"));
    assert!(node(&review, "setup-launch").is_some());
    press(&mut rt, "setup-edit-persona");
    wait_for(&mut rt, "setup-companion-name");
    assert!(text_present(&rt.accessibility_json(), "Our Aria"));
}

#[test]
fn local_device_guidance_has_real_import_route_and_no_account_requirement() {
    let mut rt = setup();
    jump(&mut rt, "triage");
    let guidance = rt.accessibility_json();
    assert!(text_present(&guidance, "this device"));
    assert!(text_present(&guidance, "No account"));
    press(&mut rt, "setup-import");
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), "setup-import").is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("import did not leave onboarding");
}

#[test]
fn skip_saves_current_draft_without_completing_or_creating_a_companion() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut rt = setup();
    let handle = rt.state.runtime_handle().unwrap();
    executor
        .block_on(handle.update::<OnboardingSettings>(|settings| {
            settings.draft["futurePreference"] = serde_json::json!("preserved");
        }))
        .unwrap();
    jump(&mut rt, "profile");
    type_text(&mut rt, "setup-user-name", " Ada");
    rt.click("setup-skip");
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), "setup-root").is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(node(&rt.accessibility_json(), "setup-root").is_none());
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert!(saved.skipped);
    assert!(!saved.completed);
    assert!(saved.draft["userName"].as_str().unwrap().contains("Ada"));
    assert_eq!(saved.draft["futurePreference"], "preserved");
    assert!(executor.block_on(handle.cards()).unwrap().is_empty());
}

#[test]
fn failed_launch_retains_review_and_retry_creates_exactly_one_companion() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    database.with_connection(|connection| {
        connection.execute_batch("CREATE TRIGGER reject_setup BEFORE INSERT ON cards BEGIN SELECT RAISE(FAIL, 'private-fixture-detail'); END;")?;
        Ok(())
    }).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { anima_runtime::Runtime::open(paths).unwrap() });
    let handle = runtime.handle();
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    jump(&mut rt, "persona");
    press(&mut rt, "setup-companion-lupin");
    type_text(&mut rt, "setup-companion-name", "Our Lupin");
    jump(&mut rt, "finale");
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "setup-error");
    let failed = rt.accessibility_json();
    assert!(text_present(&failed, "Our Lupin"));
    assert!(!text_present(&failed, "private-fixture-detail"));
    assert!(node(&failed, "setup-launch").is_some());
    assert!(executor.block_on(handle.cards()).unwrap().is_empty());
    assert!(
        !executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap()
            .completed
    );
    database
        .with_connection(|connection| {
            connection.execute_batch("DROP TRIGGER reject_setup")?;
            Ok(())
        })
        .unwrap();
    press(&mut rt, "setup-launch");
    for _ in 0..500 {
        rt.frame(DT);
        if executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap()
            .completed
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), "setup-root").is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap()
            .completed
    );
    let cards = executor.block_on(handle.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].name, "Our Lupin");
    assert!(node(&rt.accessibility_json(), "setup-root").is_none());
}

#[test]
fn disabling_every_module_keeps_the_canonical_always_visible_steps() {
    let mut rt = setup();
    jump(&mut rt, "experience");
    for module in [
        "hearing", "speech", "thinking", "emotions", "vision", "memory",
    ] {
        press(&mut rt, &format!("setup-module-{module}"));
    }
    press(&mut rt, "setup-all-steps");
    let mut keys = Vec::new();
    jump_keys(&rt.accessibility_json(), &mut keys);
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
            "finale"
        ]
        .map(|step| format!("setup-jump-{step}"))
    );
}

#[test]
fn quick_start_provider_voice_and_aside_edits_resume_in_the_same_real_form() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut rt = setup();
    let handle = rt.state.runtime_handle().unwrap();
    press(&mut rt, "setup-quick-start");
    wait_for(&mut rt, "setup-llm-provider");
    type_text(&mut rt, "setup-llm-provider", "openai");
    type_text(&mut rt, "setup-llm-model", "gpt-4o-mini");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-companion-name");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-tts-voice");
    replace_text(&mut rt, "setup-tts-voice", "kokoro-female");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-asides");
    press(&mut rt, "setup-asides");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-launch");
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["llmProvider"], "openai");
    assert_eq!(saved.draft["llmModel"], "gpt-4o-mini");
    assert_eq!(saved.draft["ttsVoiceId"], "kokoro-female");
    assert_eq!(saved.draft["subconsciousAsides"], false);
    assert!(!saved.completed);
    assert!(!saved.skipped);
    let runtime = executor.block_on(async {
        let directory = tempfile::tempdir().unwrap();
        let runtime =
            anima_runtime::Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        runtime
            .handle()
            .update::<OnboardingSettings>(move |settings| settings.draft = saved.draft)
            .await
            .unwrap();
        (directory, runtime)
    });
    let (_directory, runtime) = runtime;
    let mut resumed = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut resumed, "setup-launch");
    press(&mut resumed, "setup-edit-provider");
    wait_for(&mut resumed, "setup-llm-model");
    assert!(text_present(&resumed.accessibility_json(), "gpt-4o-mini"));
}

#[test]
fn switching_a_restored_virtual_voice_to_kokoro_uses_the_starter_or_a_new_explicit_voice() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (previous, edit, expected) in [
        ("virtual-audio-studio", "", "af_sarah"),
        (" virtual-audio-studio:* ", "af_nicole", "af_nicole"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let profile = anima_runtime::Runtime::open(paths).unwrap();
        let handle = profile.handle();
        executor
            .block_on(handle.update::<OnboardingSettings>(move |settings| {
                settings.draft["currentStep"] = "speech".into();
                settings.draft["personaCardId"] = "aria".into();
                settings.draft["ttsProvider"] = previous.into();
                settings.draft["ttsVoiceId"] = "private-local-id".into();
                settings.draft["ttsModel"] = "private-model".into();
            }))
            .unwrap();
        let mut rt = test_app_with_runtime("onboarding", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
        wait_for(&mut rt, "setup-tts-voice");
        assert!(text_present(&rt.accessibility_json(), "private-local-id"));
        press(&mut rt, "setup-tts-kokoro");
        rt.frame(DT);
        let tree = rt.accessibility_json();
        assert!(!text_present(&tree, "private-local-id"));
        assert!(!text_present(&tree, "private-model"));
        if !edit.is_empty() {
            replace_text(&mut rt, "setup-tts-voice", edit);
        }
        jump(&mut rt, "finale");
        let saved = executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap();
        assert_eq!(saved.draft["ttsVoiceId"], edit);
        press(&mut rt, "setup-launch");
        wait_for(&mut rt, "stage-chat");
        let speech = executor
            .block_on(handle.settings::<SpeechSettings>())
            .unwrap();
        assert_eq!(speech.active_provider, "kokoro-local");
        assert!(speech.active_model.is_empty());
        assert_eq!(speech.voice, expected);
    }
}

#[test]
fn quick_start_keeps_the_starter_vessel_and_voice_without_browser_model_hints() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut rt = setup();
    let handle = rt.state.runtime_handle().unwrap();
    press(&mut rt, "setup-quick-start");
    wait_for(&mut rt, "setup-llm-provider");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-companion-aria");
    press(&mut rt, "setup-companion-aria");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-tts-model");
    assert!(!text_present(&rt.accessibility_json(), "q4"));
    jump(&mut rt, "hearing");
    replace_text(&mut rt, "setup-stt-model", "/models/whisper.bin");
    press(&mut rt, "setup-stt-openai");
    jump(&mut rt, "thinking");
    press(&mut rt, "setup-pacing-deep");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-launch");
    press(&mut rt, "setup-launch");
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), "setup-root").is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let speech = executor
        .block_on(handle.settings::<SpeechSettings>())
        .unwrap();
    assert_eq!(speech.active_provider, "kokoro-local");
    assert_eq!(speech.active_model, "");
    assert_eq!(speech.voice, "af_sarah");
    let hearing = executor
        .block_on(handle.settings::<HearingSettings>())
        .unwrap();
    assert_eq!(hearing.active_provider, "openai-audio-transcription");
    assert_eq!(hearing.active_model, "");
    let cards = executor.block_on(handle.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    let document: serde_json::Value = serde_json::from_str(&cards[0].document).unwrap();
    let airi = &document["data"]["extensions"]["airi"];
    assert_eq!(airi["active_state"]["displayModelId"], "preset-vrm-1");
    assert_eq!(airi["acting"]["pacing"]["pacingProfile"], "deep_cot");
}

#[test]
fn clearing_about_you_survives_continue_restart_and_launch() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let profile = anima_runtime::Runtime::open(paths.clone()).unwrap();
    let handle = profile.handle();
    executor
        .block_on(handle.update::<UserProfileSettings>(|profile| {
            profile.description = "Old profile".into();
        }))
        .unwrap();
    let mut rt = test_app_with_runtime("onboarding", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "setup-next");
    jump(&mut rt, "profile");
    replace_text(&mut rt, "setup-user-bio", "");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-vessel");
    assert_eq!(
        executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap()
            .draft["userDescription"],
        ""
    );
    assert_eq!(
        executor
            .block_on(handle.settings::<UserProfileSettings>())
            .unwrap()
            .description,
        "Old profile"
    );
    rt.request_quit(rune::QuitReason::User);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let reopened = loop {
        rt.frame(DT);
        if let Ok(profile) = anima_runtime::Runtime::open(paths.clone()) {
            break profile;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the preview profile did not close"
        );
        std::thread::yield_now();
    };
    drop(rt);
    let handle = reopened.handle();
    let mut rt = test_app_with_runtime("onboarding", SIZE, reopened)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "setup-step-vessel");
    jump(&mut rt, "finale");
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "stage-chat");
    assert_eq!(
        executor
            .block_on(handle.settings::<UserProfileSettings>())
            .unwrap()
            .description,
        ""
    );
    assert_eq!(executor.block_on(handle.cards()).unwrap().len(), 1);
}

#[test]
fn vessel_path_is_rejected_before_launch_and_a_catalog_id_can_be_corrected() {
    let mut rt = setup();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let handle = rt.state.runtime_handle().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("example.vrm");
    let file = path.clone();
    executor
        .block_on(
            handle.update::<anima_core::settings::StageModelSettings>(move |models| {
                models.catalog = serde_json::from_value(serde_json::json!([{
                    "id": "custom-avatar", "name": "Avatar", "format": "vrm", "source": "file",
                    "file": file, "url": ""
                }]))
                .unwrap();
            }),
        )
        .unwrap();
    jump(&mut rt, "vessel");
    replace_text(&mut rt, "setup-vessel", path.to_str().unwrap());
    jump(&mut rt, "finale");
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "setup-error");
    assert!(text_present(
        &rt.accessibility_json(),
        "Choose a model file"
    ));
    assert!(executor.block_on(handle.cards()).unwrap().is_empty());
    wait_for(&mut rt, "setup-step-vessel");
    replace_text(&mut rt, "setup-vessel", " custom-avatar ");
    jump(&mut rt, "finale");
    press(&mut rt, "setup-launch");
    // A known descriptor with a missing asset must reach the local file
    // resolver, not fail as an unknown catalog ID or no selected model.
    wait_for(&mut rt, "stage-model-error");
    assert!(text_present(
        &rt.accessibility_json(),
        "does not exist on this device"
    ));
    let cards = executor.block_on(handle.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    let document: serde_json::Value = serde_json::from_str(&cards[0].document).unwrap();
    let airi = &document["data"]["extensions"]["airi"];
    assert_eq!(airi["active_state"]["displayModelId"], "custom-avatar");
    assert_eq!(airi["modules"]["displayModelId"], "custom-avatar");
    assert!(!cards[0].document.contains("example.vrm"));
}

#[test]
fn raw_legacy_speech_provider_survives_restore_without_borrowing_kokoro_hints() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (mut draft, restored_provider, switch_to_kokoro) in [
        (
            serde_json::json!({"speechProvider":"virtual-audio-studio", "ttsVoiceId":"private-local-id"}),
            "virtual-audio-studio",
            true,
        ),
        (
            serde_json::json!({"ttsProvider":"  ", "speechProvider":" openai-audio-speech:work "}),
            "openai-audio-speech:work",
            false,
        ),
        (
            serde_json::json!({"ttsProvider":"piper-local:reader", "speechProvider":"virtual-audio-studio"}),
            "piper-local:reader",
            false,
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        std::fs::create_dir_all(&paths.data).unwrap();
        draft["currentStep"] = "speech".into();
        draft["personaCardId"] = "aria".into();
        // Seed the pre-normalization row, not a typed update with factory keys.
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        SettingsRepo::new(db)
            .set(
                "settings/onboarding",
                &serde_json::json!({"onboarding/v3-draft":draft}),
            )
            .unwrap();
        let profile = anima_runtime::Runtime::open(paths).unwrap();
        let handle = profile.handle();
        let restored = executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap();
        assert_eq!(restored.draft["ttsProvider"], restored_provider);
        assert!(restored.draft.get("ttsModel").is_none());
        let mut rt = test_app_with_runtime("onboarding", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
        wait_for(&mut rt, "setup-tts-voice");
        if switch_to_kokoro {
            assert!(text_present(&rt.accessibility_json(), "private-local-id"));
            press(&mut rt, "setup-tts-kokoro");
        } else {
            assert!(restored.draft.get("ttsVoiceId").is_none());
        }
        jump(&mut rt, "finale");
        press(&mut rt, "setup-launch");
        wait_for(&mut rt, "stage-chat");
        let speech = executor
            .block_on(handle.settings::<SpeechSettings>())
            .unwrap();
        assert!(speech.active_model.is_empty());
        if switch_to_kokoro {
            assert_eq!(speech.active_provider, "kokoro-local");
            assert_eq!(speech.voice, "af_sarah");
        } else {
            assert_eq!(speech.active_provider, restored_provider);
            assert!(speech.voice.is_empty());
        }
    }
}

#[test]
fn resumed_quiet_draft_reconciles_a_pruned_step_without_echoing_credentials() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(database).set("settings/onboarding", &serde_json::json!({
        "onboarding/v3-draft": {
            "experienceArchetype": "quiet", "currentStep": "speech",
            "userName": "Ada", "companionName": "Mira", "llmApiKey": "private-fixture-secret"
        }
    })).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { anima_runtime::Runtime::open(paths).unwrap() });
    let handle = runtime.handle();
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "setup-archetype-quiet");
    press(&mut rt, "setup-all-steps");
    let steps = rt.accessibility_json();
    assert!(node(&steps, "setup-jump-speech").is_none());
    assert!(node(&steps, "setup-jump-vessel").is_none());
    assert!(!text_present(&steps, "private-fixture-secret"));
    press(&mut rt, "setup-jump-persona");
    wait_for(&mut rt, "setup-companion-name");
    assert!(text_present(&rt.accessibility_json(), "Mira"));
    assert!(executor.block_on(handle.cards()).unwrap().is_empty());
}
