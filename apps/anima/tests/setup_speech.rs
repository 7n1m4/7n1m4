// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::sync::mpsc;
use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{GeneralSettings, OnboardingSettings, SpeechSettings};
use anima_runtime::{ProfilePaths, Runtime as Profile, onboarding::SETUP_SPEECH_SAMPLE};
use rune::{Env, Key, KeyEvent, Runtime, rune_json::Value};

const SIZE: (f32, f32) = (960.0, 1500.0);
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

fn contains(tree: &Value, text: &str) -> bool {
    ["name", "value", "description"].iter().any(|field| {
        tree.get(field)
            .and_then(Value::as_str)
            .is_some_and(|label| label.contains(text))
    }) || tree
        .get("children")
        .and_then(Value::as_array)
        .is_some_and(|children| children.iter().any(|child| contains(child, text)))
}

fn named<'a>(tree: &'a Value, key: &str, name: &str) -> &'a Value {
    let item = node(tree, key).unwrap_or_else(|| panic!("missing {key}"));
    assert_eq!(
        item.get("name").and_then(Value::as_str),
        Some(name),
        "{key}"
    );
    item
}

fn press(ui: &mut Runtime<State>, key: &str) {
    ui.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view(key);
    });
    ui.frame(DT);
    ui.click(key);
    ui.frame(DT);
}

fn wait_for(ui: &mut Runtime<State>, key: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        if node(&ui.accessibility_json(), key).is_some() {
            return;
        }
        assert!(Instant::now() < deadline, "setup did not reach {key}");
        std::thread::yield_now();
    }
}

fn open(
    executor: &tokio::runtime::Runtime,
    provider: &'static str,
    voice: &'static str,
) -> (tempfile::TempDir, Runtime<State>) {
    let root = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    let handle = profile.handle();
    executor.block_on(async {
        handle
            .update::<SpeechSettings>(|speech| {
                speech.active_provider = "openai-audio-speech:previous".into();
                speech.voice = "previous-voice".into();
                speech.rate = 0.9;
                speech.pitch = -0.04;
            })
            .await
            .unwrap();
        handle
            .update::<OnboardingSettings>(move |settings| {
                settings.draft["currentStep"] = "speech".into();
                settings.draft["ttsProvider"] = provider.into();
                settings.draft["ttsVoiceId"] = voice.into();
            })
            .await
            .unwrap();
    });
    let mut ui = test_app_with_runtime("onboarding", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut ui, "setup-tts-sample");
    (root, ui)
}

#[test]
fn speech_controls_describe_their_engines_and_sample_without_applying_the_draft() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_root, mut ui) = open(&executor, "kokoro-local", "draft-voice");
    let handle = ui.state.runtime_handle().unwrap();
    let local = ui.accessibility_json();
    for (key, label, description) in [
        ("setup-tts-kokoro", "Local Kokoro", "installed model"),
        (
            "setup-tts-pocket",
            "Pocket TTS",
            "Pocket playback is unavailable",
        ),
        (
            "setup-tts-moss",
            "Moss Nano",
            "Moss playback is unavailable",
        ),
        ("setup-tts-voicevox", "VOICEVOX", "speaker style ID"),
        ("setup-tts-openai", "OpenAI speech", "sends text to OpenAI"),
        (
            "setup-tts-compatible",
            "OpenAI-compatible speech",
            "configured OpenAI-compatible endpoint",
        ),
        ("setup-tts-off", "No speech", "Keep replies silent"),
    ] {
        let group = node(&local, &format!("{key}-guide")).unwrap();
        assert!(
            named(group, key, label)
                .get("description")
                .and_then(Value::as_str)
                .is_some_and(|help| help.contains(description)),
            "{key}"
        );
    }
    assert!(contains(&local, "Changing provider clears the draft model"));
    named(
        node(&local, "setup-tts-voice").unwrap(),
        "input",
        "Voice ID",
    );
    named(&local, "setup-tts-rate", "Speaking rate");
    assert!(node(&local, "setup-tts-pitch").is_none());
    assert!(node(&local, "setup-tts-status").is_none());
    assert!(node(&local, "setup-tts-stop").is_none());
    press(&mut ui, "setup-tts-pocket");
    assert!(node(&ui.accessibility_json(), "setup-tts-preview").is_none());
    press(&mut ui, "setup-tts-off");
    let off = ui.accessibility_json();
    assert!(node(&off, "setup-tts-rate").is_none());
    assert!(node(&off, "setup-tts-pitch").is_none());
    assert!(node(&off, "setup-tts-preview").is_none());
    press(&mut ui, "setup-tts-voicevox");
    let service = ui.accessibility_json();
    named(
        named(&service, "setup-tts-rate", "Speaking rate"),
        "setup-tts-rate-fast",
        "Faster · 1.2×",
    );
    named(
        named(&service, "setup-tts-pitch", "Voice pitch"),
        "setup-tts-pitch-high",
        "Higher",
    );
    let sample = named(&service, "setup-tts-preview", "Listen to voice sample");
    assert_eq!(
        sample.get("description").and_then(Value::as_str),
        Some(SETUP_SPEECH_SAMPLE)
    );
    press(&mut ui, "setup-tts-voice");
    ui.key(KeyEvent::from(Key::Text("42".into())));
    ui.frame(DT);
    press(&mut ui, "setup-tts-rate-fast");
    press(&mut ui, "setup-tts-pitch-high");
    // This new profile has no VOICEVOX account. Failure precedes any network or device access.
    press(&mut ui, "setup-tts-preview");
    wait_for(&mut ui, "setup-tts-status");
    let failed = ui.accessibility_json();
    assert!(contains(
        node(&failed, "setup-tts-status").unwrap(),
        "Voice is unavailable"
    ));
    assert!(node(&failed, "setup-tts-stop").is_none());
    let stored = executor
        .block_on(handle.settings::<SpeechSettings>())
        .unwrap();
    assert_eq!(stored.active_provider, "openai-audio-speech:previous");
    assert_eq!(stored.voice, "previous-voice");
    assert_eq!((stored.rate, stored.pitch), (0.9, -0.04));
    let untouched = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(untouched.draft["ttsProvider"], "kokoro-local");
    assert_eq!(untouched.draft["ttsVoiceId"], "draft-voice");
    press(&mut ui, "setup-all-steps");
    wait_for(&mut ui, "setup-jump-finale");
    press(&mut ui, "setup-jump-finale");
    wait_for(&mut ui, "setup-launch");
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["ttsVoiceId"], "42");
    assert_eq!(saved.draft["ttsRate"], 1.2);
    assert_eq!(saved.draft["ttsPitch"], 0.05);
    press(&mut ui, "setup-launch");
    wait_for(&mut ui, "stage-chat");
    let launched = executor
        .block_on(handle.settings::<SpeechSettings>())
        .unwrap();
    assert_eq!(launched.active_provider, "voicevox");
    assert_eq!(launched.voice, "42");
    assert_eq!((launched.rate, launched.pitch), (1.2, 0.05));
}

// Hold the profile writer at a typed update, before any request can prepare its engine.
fn hold_writer(
    executor: &tokio::runtime::Runtime,
    ui: &Runtime<State>,
) -> (mpsc::Sender<()>, tokio::task::JoinHandle<()>) {
    let writer = ui.state.runtime_handle().unwrap();
    let (entered, ready) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let barrier = executor.spawn(async move {
        writer
            .update::<GeneralSettings>(move |_| {
                entered.send(()).unwrap();
                blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            })
            .await
            .unwrap();
    });
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    (release, barrier)
}

#[test]
fn held_listen_and_stop_cannot_target_an_edited_or_replacement_sample() {
    fn hold(ui: &mut Runtime<State>, key: &str) -> (f32, f32) {
        ui.update(|_, tx| {
            tx.instant();
            tx.scroll_into_view(key);
        });
        ui.frame(DT);
        let (x, y) = ui.find(key).unwrap();
        ui.pointer_move(x, y);
        ui.pointer_down(x, y);
        ui.frame(DT);
        assert!(ui.pressing());
        (x, y)
    }

    fn keyboard(ui: &mut Runtime<State>, key: &str, event: Key) {
        ui.update(|_, tx| tx.focus(key, true));
        ui.frame(DT);
        ui.key(KeyEvent::from(event));
        ui.frame(DT);
    }

    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_root, mut ui) = open(&executor, "voicevox:private-instance", "42");
    let (release, barrier) = hold_writer(&executor, &ui);
    let (x, y) = hold(&mut ui, "setup-tts-preview");
    keyboard(&mut ui, "setup-tts-model", Key::Text("new-model".into()));
    let edited = ui.accessibility_json();
    assert!(contains(
        node(&edited, "setup-tts-model").unwrap(),
        "new-model"
    ));
    assert_eq!(ui.find("setup-tts-preview"), Some((x, y)));
    ui.pointer_up(x, y);
    ui.frame(DT);
    assert!(ui.find("setup-tts-preview").is_some());
    assert!(ui.find("setup-tts-stop").is_none());
    assert!(ui.find("setup-tts-status").is_none());

    // A fresh press can start the edited sample. Replace it via keyboard
    // without changing any draft fields while the earlier Stop is held.
    press(&mut ui, "setup-tts-preview");
    let (x, y) = hold(&mut ui, "setup-tts-stop");
    keyboard(&mut ui, "setup-tts-stop", Key::Enter);
    assert!(contains(&ui.accessibility_json(), "Voice sample stopped."));
    keyboard(&mut ui, "setup-tts-preview", Key::Enter);
    assert_eq!(ui.find("setup-tts-stop"), Some((x, y)));
    ui.pointer_up(x, y);
    ui.frame(DT);
    assert!(ui.find("setup-tts-stop").is_some());
    assert!(ui.find("setup-tts-status").is_none());
    press(&mut ui, "setup-tts-stop");
    assert!(contains(&ui.accessibility_json(), "Voice sample stopped."));
    release.send(()).unwrap();
    executor.block_on(barrier).unwrap();
}

#[test]
fn stop_edit_and_leaving_cancel_pending_samples_without_changing_the_saved_account() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_root, mut ui) = open(&executor, "voicevox:private-instance", "draft-voice");
    let handle = ui.state.runtime_handle().unwrap();
    let initial = ui.accessibility_json();
    assert!(!contains(&initial, "private-instance"));
    named(
        &initial,
        "setup-tts-voicevox",
        "VOICEVOX (primary or default account)",
    );
    let (release, barrier) = hold_writer(&executor, &ui);
    press(&mut ui, "setup-tts-preview");
    let pending = ui.accessibility_json();
    named(&pending, "setup-tts-stop", "Stop voice sample");
    assert!(node(&pending, "setup-tts-preview").is_none());
    press(&mut ui, "setup-tts-stop");
    assert!(contains(
        node(&ui.accessibility_json(), "setup-tts-status").unwrap(),
        "Voice sample stopped."
    ));
    press(&mut ui, "setup-tts-preview");
    press(&mut ui, "setup-tts-rate-slow");
    let edited = ui.accessibility_json();
    assert!(node(&edited, "setup-tts-stop").is_none());
    assert!(node(&edited, "setup-tts-status").is_none());
    press(&mut ui, "setup-tts-rate-saved");
    press(&mut ui, "setup-tts-preview");
    press(&mut ui, "setup-all-steps");
    wait_for(&mut ui, "setup-jump-speech");
    release.send(()).unwrap();
    executor.block_on(barrier).unwrap();
    press(&mut ui, "setup-jump-speech");
    // The same Speech page is already mounted, inert, during the draft save.
    // Wait for navigation to resume before checking the returning preview.
    wait_for(&mut ui, "setup-next");
    let resumed = ui.accessibility_json();
    assert!(node(&resumed, "setup-error").is_none());
    named(&resumed, "setup-tts-preview", "Listen to voice sample");
    assert!(node(&resumed, "setup-tts-status").is_none());
    assert!(node(&resumed, "setup-tts-stop").is_none());
    press(&mut ui, "setup-all-steps");
    wait_for(&mut ui, "setup-jump-finale");
    press(&mut ui, "setup-jump-finale");
    wait_for(&mut ui, "setup-launch");
    press(&mut ui, "setup-launch");
    wait_for(&mut ui, "stage-chat");
    let launched = executor
        .block_on(handle.settings::<SpeechSettings>())
        .unwrap();
    assert_eq!(launched.active_provider, "voicevox:private-instance");
    assert_eq!(launched.voice, "draft-voice");
    assert_eq!((launched.rate, launched.pitch), (0.9, -0.04));
}

#[test]
fn a_virtual_voice_cannot_preview_through_an_unseen_base_account() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_root, mut ui) = open(&executor, "virtual-audio-studio", "draft-voice");
    let tree = ui.accessibility_json();
    assert!(node(&tree, "setup-tts-preview").is_none());
    assert!(contains(
        node(&tree, "setup-tts-sample").unwrap(),
        "Voice samples are unavailable"
    ));
    press(&mut ui, "setup-tts-openai");
    let selected = ui.accessibility_json();
    assert!(node(&selected, "setup-tts-preview").is_some());
    assert!(contains(
        node(&selected, "setup-tts-disclosure").unwrap(),
        "configured OpenAI endpoint"
    ));
}

#[test]
fn restored_cloud_account_names_the_destination_and_rejects_a_local_voice_path() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_root, mut ui) = open(
        &executor,
        "openai-audio-speech:private-instance",
        "/local/voice.onnx",
    );
    let handle = ui.state.runtime_handle().unwrap();
    let tree = ui.accessibility_json();
    assert!(!contains(&tree, "private-instance"));
    let notice = node(&tree, "setup-tts-disclosure").unwrap();
    assert!(contains(
        notice,
        "sends the sample text and voice options to the configured OpenAI endpoint"
    ));
    press(&mut ui, "setup-tts-preview");
    wait_for(&mut ui, "setup-tts-status");
    let failed = ui.accessibility_json();
    let status = node(&failed, "setup-tts-status").unwrap();
    assert!(contains(status, "Voice is unavailable"));
    assert!(!contains(status, "/local/voice.onnx"));
    press(&mut ui, "setup-all-steps");
    wait_for(&mut ui, "setup-jump-finale");
    press(&mut ui, "setup-jump-finale");
    wait_for(&mut ui, "setup-launch");
    press(&mut ui, "setup-launch");
    wait_for(&mut ui, "setup-error");
    let returned = ui.accessibility_json();
    assert!(contains(
        node(&returned, "setup-error").unwrap(),
        "Check your speech provider and model"
    ));
    assert!(node(&returned, "setup-tts-voice").is_some());
    let saved = executor
        .block_on(handle.settings::<SpeechSettings>())
        .unwrap();
    assert_eq!(saved.active_provider, "openai-audio-speech:previous");
    assert_eq!(saved.voice, "previous-voice");
}
