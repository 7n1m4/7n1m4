// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app};
use anima_core::settings::{AudioDeviceSettings, HearingSettings, SpeechSettings};
use anima_runtime::providers::ProviderEdit;
use rune::{Env, Key, KeyEvent, Runtime, rune_json::Value};

const SIZE: (f32, f32) = (960.0, 1800.0);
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

fn pump_until(rt: &mut Runtime<State>, predicate: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !predicate(rt) {
        assert!(Instant::now() < deadline, "voice operation did not settle");
        std::thread::yield_now();
        rt.frame(DT);
    }
}

fn app() -> Runtime<State> {
    let mut rt = test_app("voice", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    pump_until(&mut rt, |rt| rt.state.runtime_handle().is_some());
    rt.click("voice-refresh");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-loading").is_none()
    });
    rt
}

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn type_into(rt: &mut Runtime<State>, key: &str, value: &str) {
    rt.update(|_, tx| tx.focus(key, true));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Command('a')));
    rt.key(KeyEvent::from(Key::Text(value.to_owned())));
    rt.frame(DT);
}

fn value(rt: &Runtime<State>, key: &str) -> String {
    fn walk(tree: &Value) -> Option<String> {
        if let Some(v) = tree.get("value").and_then(Value::as_str) {
            return Some(v.to_owned());
        }
        tree.get("children")?.as_array()?.iter().find_map(walk)
    }
    node(&rt.accessibility_json(), key)
        .and_then(walk)
        .unwrap_or_default()
}

#[test]
fn whitespace_synthesis_preserves_the_text_and_never_reports_playback() {
    let mut rt = app();
    type_into(&mut rt, "voice-test-text", "   ");
    rt.click("voice-synthesize");
    let tree = rt.accessibility_json();
    assert!(
        tree.to_string()
            .contains("Enter some text to try this voice.")
    );
    assert_eq!(value(&rt, "voice-test-text"), "   ");
    assert!(node(&tree, "voice-playback-busy").is_none());
    assert!(node(&tree, "voice-playback-status").is_none());
}

#[test]
fn saved_device_choices_and_disabled_mic_survive_without_enumerating_hardware() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.update::<AudioDeviceSettings>(|audio| {
        audio.selected_input_device = "USB-Mic-1".into();
        audio.selected_output_device = "Studio-Out".into();
        audio.input_enabled = true;
    }))
    .unwrap();
    rt.click("voice-refresh");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-loading").is_none()
    });
    rt.click("voice-tab-listening");
    rt.click("voice-input-enabled");
    type_into(&mut rt, "voice-input", "USB-Mic-1");
    type_into(&mut rt, "voice-output", "Studio-Out");
    rt.click("voice-save-devices");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Audio devices saved.")
    });
    let audio = run(rt
        .state
        .runtime_handle()
        .unwrap()
        .settings::<AudioDeviceSettings>())
    .unwrap();
    assert_eq!(audio.selected_input_device, "USB-Mic-1");
    assert_eq!(audio.selected_output_device, "Studio-Out");
    assert!(!audio.input_enabled);
    rt.click("voice-refresh");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-loading").is_none()
    });
    assert_eq!(value(&rt, "voice-input"), "USB-Mic-1");
    assert_eq!(value(&rt, "voice-output"), "Studio-Out");
    assert!(node(&rt.accessibility_json(), "voice-mic-capturing").is_none());
}

#[test]
fn speech_save_preserves_voice_profiles_and_rejects_bad_numbers_without_a_write() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.update::<SpeechSettings>(|speech| {
        speech.voice_profiles =
            vec![serde_json::json!({"id":"quiet","ust":{"stripBrackets":true}})];
        speech.rate = 0.8;
    }))
    .unwrap();
    rt.click("voice-refresh");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-loading").is_none()
    });
    rt.click("voice-tab-speech");
    type_into(&mut rt, "voice-provider", "openai-audio-speech");
    type_into(&mut rt, "voice-voice", "alloy");
    type_into(&mut rt, "voice-rate", "not a rate");
    rt.click("voice-save-speech");
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Rate must be between 0.25 and 4")
    );
    assert_eq!(value(&rt, "voice-rate"), "not a rate");
    assert_eq!(run(handle.settings::<SpeechSettings>()).unwrap().rate, 0.8);
    type_into(&mut rt, "voice-rate", "1.25");
    rt.click("voice-save-speech");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Voice settings saved.")
    });
    let speech = run(handle.settings::<SpeechSettings>()).unwrap();
    assert_eq!(speech.rate, 1.25);
    assert_eq!(speech.voice, "alloy");
    assert_eq!(
        speech.voice_profiles,
        vec![serde_json::json!({"id":"quiet","ust":{"stripBrackets":true}})]
    );
}

#[test]
fn hearing_save_keeps_existing_provider_options_and_never_auto_sends_dictation() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.update::<HearingSettings>(|hearing| {
        hearing.auto_send_enabled = true;
        hearing.transcription_provider_settings = serde_json::json!({"language":"ja"});
    }))
    .unwrap();
    rt.click("voice-refresh");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-loading").is_none()
    });
    rt.click("voice-tab-listening");
    type_into(&mut rt, "voice-hearing-provider", "whisper-local");
    type_into(&mut rt, "voice-vad-threshold", "0.8");
    rt.click("voice-save-hearing");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Listening settings saved.")
    });
    let hearing = run(handle.settings::<HearingSettings>()).unwrap();
    assert_eq!(hearing.active_provider, "whisper-local");
    assert_eq!(hearing.vad_threshold, 0.8);
    assert_eq!(
        hearing.transcription_provider_settings,
        serde_json::json!({"language":"ja"})
    );
    assert!(
        hearing.auto_send_enabled,
        "this screen must not rewrite an unrelated saved preference"
    );
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Final words go to your draft, never send automatically.")
    );
}

const TRANSCRIPTION: &str = "openai-compatible-audio-transcription";

fn listening_with_primary() -> Runtime<State> {
    let mut rt = app();
    let h = rt.state.runtime_handle().unwrap();
    for instance in ["", "work"] {
        run(h.save_provider(ProviderEdit {
            id: TRANSCRIPTION.into(),
            label: instance.into(),
            instance_id: instance.into(),
            enabled: true,
            primary: instance == "work",
            ..Default::default()
        }))
        .unwrap();
    }
    run(h.update::<HearingSettings>(|hearing| {
        hearing.active_provider = TRANSCRIPTION.into();
        hearing.active_model = "catalog".into();
        hearing.active_custom_model = "studio".into();
        hearing.vad_threshold = 0.5;
        hearing.transcription_provider_settings = serde_json::json!({"language":"ja"});
    }))
    .unwrap();
    rt.click("voice-refresh");
    rt.click("voice-tab-listening");
    pump_until(&mut rt, |rt| rt.find("voice-loading").is_none());
    assert_eq!(value(&rt, "voice-hearing-model"), "catalog");
    rt
}

#[test]
fn listening_reload_and_discard_show_the_model_used_by_each_transcription_route() {
    let mut rt = listening_with_primary();
    let h = rt.state.runtime_handle().unwrap();
    for (provider, model, custom, shown) in [
        (TRANSCRIPTION, " custom ", " studio ", "studio"),
        (
            "deepgram-transcription:work",
            "catalog",
            " studio ",
            "studio",
        ),
        ("deepgram-transcription:work", "catalog", "  ", "catalog"),
        (TRANSCRIPTION, "catalog", "studio", "catalog"),
    ] {
        let stored = run(h.update::<HearingSettings>(move |s| {
            s.active_provider = provider.into();
            s.active_model = model.into();
            s.active_custom_model = custom.into();
        }))
        .unwrap();
        rt.click("voice-refresh");
        pump_until(&mut rt, |rt| rt.find("voice-loading").is_none());
        assert_eq!(value(&rt, "voice-hearing-model"), shown);
        type_into(&mut rt, "voice-hearing-model", "temporary");
        rt.click("voice-reset-hearing");
        pump_until(&mut rt, |rt| rt.find("voice-loading").is_none());
        assert_eq!(value(&rt, "voice-hearing-model"), shown);
        assert_eq!(run(h.settings::<HearingSettings>()).unwrap(), stored);
    }
}

#[test]
fn vad_only_save_after_provider_deletion_keeps_the_exact_pin_and_both_model_fields() {
    let mut rt = listening_with_primary();
    let h = rt.state.runtime_handle().unwrap();
    type_into(&mut rt, "voice-vad-threshold", "0.72");
    rt.click("voice-tab-speech");
    rt.click("voice-providers");
    let edit = format!("provider-edit-{TRANSCRIPTION}:work");
    pump_until(&mut rt, |rt| rt.find(&edit).is_some());
    rt.click(&edit);
    rt.click("provider-delete");
    rt.click("provider-delete-confirm");
    pump_until(&mut rt, |rt| {
        rt.find("provider-editor").is_none() && rt.find("providers-loading").is_none()
    });
    let pinned = run(h.settings::<HearingSettings>()).unwrap();
    assert_eq!(pinned.active_provider, format!("{TRANSCRIPTION}:work"));
    rt.click("back");
    rt.click("voice-tab-listening");
    pump_until(&mut rt, |rt| rt.find("voice-loading").is_none());
    assert_eq!(value(&rt, "voice-hearing-provider"), pinned.active_provider);
    assert_eq!(value(&rt, "voice-vad-threshold"), "0.72");
    rt.click("voice-save-hearing");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Listening settings saved.")
    });
    assert_eq!(
        run(h.settings::<HearingSettings>()).unwrap(),
        HearingSettings {
            vad_threshold: 0.72,
            ..pinned
        }
    );
    assert!(rt.find("voice-mic-consent").is_none());
    assert!(rt.find("voice-mic-capturing").is_none());
}

#[test]
fn stale_listening_model_is_rejected_before_refresh_and_discard_keeps_the_vad_edit() {
    let mut rt = listening_with_primary();
    let h = rt.state.runtime_handle().unwrap();
    type_into(&mut rt, "voice-hearing-model", "unsaved");
    type_into(&mut rt, "voice-vad-threshold", "0.75");
    assert!(run(h.delete_provider(TRANSCRIPTION, "work")).unwrap());
    let pinned = run(h.settings::<HearingSettings>()).unwrap();
    rt.click("voice-save-hearing");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("saved listening account changed")
    });
    assert_eq!(value(&rt, "voice-hearing-model"), "unsaved");
    assert_eq!(run(h.settings::<HearingSettings>()).unwrap(), pinned);
    rt.click("voice-reset-hearing");
    pump_until(&mut rt, |rt| value(rt, "voice-hearing-model") == "catalog");
    assert_eq!(value(&rt, "voice-vad-threshold"), "0.75");
    assert_eq!(
        value(&rt, "voice-hearing-provider"),
        format!("{TRANSCRIPTION}:work")
    );
    rt.click("voice-save-hearing");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Listening settings saved.")
    });
    assert_eq!(
        run(h.settings::<HearingSettings>()).unwrap(),
        HearingSettings {
            vad_threshold: 0.75,
            ..pinned
        }
    );
}

#[test]
fn microphone_requires_explicit_consent_and_an_input_choice_even_when_start_is_requested() {
    let mut rt = app();
    rt.click("voice-listen");
    assert!(node(&rt.accessibility_json(), "voice-mic-consent").is_some());
    assert!(node(&rt.accessibility_json(), "voice-mic-capturing").is_none());
    rt.click("voice-mic-allow");
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Choose an input device and save it before listening.")
    );
    assert!(node(&rt.accessibility_json(), "voice-mic-capturing").is_none());
    rt.click("voice-listen");
    assert!(
        node(&rt.accessibility_json(), "voice-mic-consent").is_some(),
        "a failed request cannot grant the next capture"
    );
    rt.click("voice-mic-cancel");
    assert!(node(&rt.accessibility_json(), "voice-mic-consent").is_none());
    rt.click("voice-listen");
    assert!(node(&rt.accessibility_json(), "voice-mic-consent").is_some());
    rt.click("voice-stop");
    assert!(node(&rt.accessibility_json(), "voice-mic-consent").is_none());
}

#[test]
fn saving_a_new_input_revokes_the_old_pending_microphone_request() {
    let mut rt = app();
    rt.click("voice-tab-listening");
    rt.click("voice-listen");
    assert!(node(&rt.accessibility_json(), "voice-mic-consent").is_some());
    type_into(&mut rt, "voice-input", "different microphone");
    rt.click("voice-save-devices");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Audio devices saved.")
    });
    let tree = rt.accessibility_json();
    assert!(node(&tree, "voice-mic-consent").is_none());
    assert!(node(&tree, "voice-mic-capturing").is_none());
    rt.click("voice-listen");
    assert!(node(&rt.accessibility_json(), "voice-mic-consent").is_some());
}

#[test]
fn changed_hearing_while_awaiting_consent_requires_a_new_request_before_capture() {
    let mut rt = app();
    rt.click("voice-listen");
    assert!(node(&rt.accessibility_json(), "voice-mic-allow").is_some());
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.update::<HearingSettings>(|s| s.active_provider = "whisper-local".into())).unwrap();
    // Deliver the invalidation first. A stale Allow must not remain actionable
    // while the updated listening settings are being read.
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-mic-consent").is_none()
    });
    let tree = rt.accessibility_json();
    assert!(tree.to_string().contains("Listening settings changed"));
    assert!(node(&tree, "voice-mic-opening").is_none());
    assert!(node(&tree, "voice-mic-capturing").is_none());
    assert!(node(&tree, "voice-mic-allow").is_none());
    assert!(node(&tree, "voice-mic-consent").is_none());
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-loading").is_none()
    });
    assert!(node(&rt.accessibility_json(), "voice-mic-consent").is_none());
    rt.click("voice-listen");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "voice-mic-consent").is_some());
    assert!(node(&tree, "voice-mic-allow").is_some());
    assert!(node(&tree, "voice-mic-opening").is_none());
    assert!(node(&tree, "voice-mic-capturing").is_none());
}

#[test]
fn deepgram_recording_explains_streaming_only_before_opening_the_picker() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    run(handle
        .update::<HearingSettings>(|s| s.active_provider = "deepgram-transcription:work".into()))
    .unwrap();
    rt.click("voice-refresh");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-loading").is_none()
    });
    rt.click("voice-pick-wav");
    assert!(rt.file_dialog().is_none());
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Deepgram supports microphone dictation only")
    );
}

struct HeldRecording {
    started: std::sync::mpsc::Sender<()>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl rune::FileHandleProvider for HeldRecording {
    fn size(&self) -> Option<u64> {
        Some(48)
    }

    fn reader(&self) -> std::io::Result<Box<dyn std::io::Read + Send>> {
        self.started.send(()).map_err(std::io::Error::other)?;
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .map_err(std::io::Error::other)?;
        // Valid mono 16 kHz s16 WAVE with two signed samples.
        let bytes = b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\x04\0\0\0\x00\x40\x00\xc0";
        Ok(Box::new(std::io::Cursor::new(bytes.as_slice())))
    }
}

#[test]
fn recording_held_across_an_external_hearing_change_is_cancelled_before_dispatch() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    let (started, reading) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel();
    rt.click("voice-pick-wav");
    rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_provider(
        "recording.wav",
        HeldRecording {
            started,
            release: std::sync::Mutex::new(held),
        },
    )))
    .unwrap();
    rt.frame(DT);
    reading.recv_timeout(Duration::from_secs(3)).unwrap();
    run(handle.update::<HearingSettings>(|s| {
        s.active_provider = "openai-audio-transcription:missing".into()
    }))
    .unwrap();
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-error").is_some()
    });
    release.send(()).unwrap();
    let tree = rt.accessibility_json();
    assert!(tree.to_string().contains("Audio was cancelled."));
    assert!(node(&tree, "voice-picked-transcript").is_none());
}

#[test]
fn stop_all_revokes_a_held_recording_and_a_fresh_choice_survives() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    let before = handle.voice_route().unwrap();
    let (started, reading) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel();
    rt.click("voice-pick-wav");
    rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_provider(
        "recording.wav",
        HeldRecording {
            started,
            release: std::sync::Mutex::new(held),
        },
    )))
    .unwrap();
    rt.frame(DT);
    reading.recv_timeout(Duration::from_secs(3)).unwrap();
    rt.click("voice-stop");
    assert!(matches!(
        run(before.transcribe(vec![42])),
        Err(anima_runtime::voice::VoiceError::Cancelled)
    ));
    rt.click("voice-refresh");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-loading").is_none()
    });
    rt.click("voice-pick-wav");
    assert!(rt.file_dialog().is_some());
    release.send(()).unwrap();
    rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes("fresh.wav", vec![1, 2])))
        .unwrap();
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-error").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(tree.to_string().contains("fresh.wav"));
    assert!(tree.to_string().contains("The audio is empty, unsupported"));
    assert!(node(&tree, "voice-picked-transcript").is_none());
}

#[test]
fn saving_a_new_provider_while_a_recording_is_open_revokes_the_picker() {
    let mut rt = app();
    rt.click("voice-pick-wav");
    assert!(rt.file_dialog().is_some());
    rt.click("voice-tab-listening");
    type_into(
        &mut rt,
        "voice-hearing-provider",
        "openai-audio-transcription:missing",
    );
    rt.click("voice-save-hearing");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Listening settings saved.")
    });
    rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes(
        "private.wav",
        vec![1, 2, 3],
    )))
    .unwrap();
    rt.click("voice-tab-playground");
    let tree = rt.accessibility_json();
    assert!(!tree.to_string().contains("private.wav"));
    assert!(node(&tree, "voice-picked-transcript").is_none());
    assert!(node(&tree, "voice-error").is_none());
}

#[test]
fn live_start_without_a_saved_google_account_shows_unavailable_and_keeps_microphone_off() {
    let mut rt = app();
    rt.click("voice-tab-live");
    rt.click("voice-live-start");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "voice-live-connecting").is_none()
    });
    let tree = rt.accessibility_json();
    assert!(tree.to_string().contains("Live is unavailable"));
    assert!(node(&tree, "voice-live-send").is_none());
    assert!(node(&tree, "voice-mic-capturing").is_none());
    assert!(node(&tree, "voice-live-start").is_some());
}
