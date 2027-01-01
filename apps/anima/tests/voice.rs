// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

#[path = "support/capture.rs"]
mod capture;

use std::time::{Duration, Instant};

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{
    AudioDeviceSettings, ChatProviderSettings, ConsciousnessSettings, GeneralSettings,
    HearingSettings, LocalLlmSettings, SettingsSection, SpeechSettings,
};
use anima_runtime::providers::ProviderEdit;
use anima_runtime::{ProfilePaths, Runtime as Profile};
use rune::{Env, Key, KeyEvent, Mods, Runtime, rune_json::Value};
use rusqlite::Connection;
use serde_json::{Value as Json, json};

const SIZE: (f32, f32) = (960.0, 1800.0);
const MODEL_PATH: &str = if cfg!(windows) {
    "C:/models/a.gguf"
} else {
    "/models/a.gguf"
};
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
    rt.update(|_, tx| {
        tx.scroll_into_view(key);
        tx.focus(key, true);
    });
    rt.frame(DT);
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        },
    });
    rt.frame(DT);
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

fn audio(input: &str, output: &str, enabled: bool) -> Json {
    json!({
        "selectedInputDevice":input, "selectedOutputDevice":output,
        "inputEnabled":enabled, "unknownAudio":"keep-audio"
    })
}

fn set_row(db: &Connection, key: &str, value: Json) {
    db.execute(
        "INSERT OR REPLACE INTO settings(key,value,updated_at) VALUES(?1,?2,0)",
        [key, &value.to_string()],
    )
    .unwrap();
}

fn checked(ui: &Runtime<State>) -> bool {
    let tree = ui.accessibility_json();
    node(&tree, "voice-input-enabled")
        .unwrap()
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("checked")))
}

struct Devices {
    ui: Runtime<State>,
    db: Connection,
    _dir: tempfile::TempDir,
}

impl Devices {
    fn open(seed: impl FnOnce(&Connection)) -> Self {
        Self::open_at(SIZE, seed)
    }

    fn open_at(size: (f32, f32), seed: impl FnOnce(&Connection)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(dir.path()).unwrap();
        let profile = Profile::open(paths.clone()).unwrap();
        run(profile.handle().skip_onboarding()).unwrap();
        let db = Connection::open(paths.data.join("airi.sqlite")).unwrap();
        seed(&db);
        db.execute_batch(
            "CREATE TABLE saved_sections(section TEXT);
             CREATE TRIGGER record_insert AFTER INSERT ON settings
             BEGIN INSERT INTO saved_sections VALUES(NEW.key); END;
             CREATE TRIGGER record_update AFTER UPDATE ON settings
             BEGIN INSERT INTO saved_sections VALUES(NEW.key); END;",
        )
        .unwrap();
        let mut ui = test_app_with_runtime("voice", size, profile)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.));
        ui.frame(0.);
        ui.click("voice-tab-listening");
        pump_until(&mut ui, |rt| {
            rt.find("voice-loading").is_none() && rt.find("voice-input").is_some()
        });
        Self { ui, db, _dir: dir }
    }

    fn with_audio(value: Json) -> Self {
        Self::open(|db| set_row(db, AudioDeviceSettings::KEY, value))
    }

    fn writes(&self) -> i64 {
        self.db
            .query_row(
                "SELECT COUNT(*) FROM saved_sections WHERE section IN (?1,?2,?3,?4)",
                [
                    AudioDeviceSettings::KEY,
                    LocalLlmSettings::KEY,
                    ChatProviderSettings::KEY,
                    ConsciousnessSettings::KEY,
                ],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn stored(&self) -> Json {
        let raw: String = self
            .db
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                [AudioDeviceSettings::KEY],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&raw).unwrap()
    }

    fn reject_audio(&self) {
        self.db.execute_batch(
            "CREATE TRIGGER deny_input BEFORE INSERT ON settings WHEN NEW.key='settings/audio-device'
             BEGIN SELECT RAISE(ABORT, 'secret=abc'); END;
             CREATE TRIGGER deny_update BEFORE UPDATE ON settings WHEN NEW.key='settings/audio-device'
             BEGIN SELECT RAISE(ABORT, 'secret=abc'); END;"
        ).unwrap();
    }

    // Hold the profile's real serialized writer from another section. No UI
    // timing assumption or database busy-timeout controls when Save completes.
    fn while_save_pending(&mut self, inspect: impl FnOnce(&mut Self)) {
        let handle = self.ui.state.runtime_handle().unwrap();
        let (started, acquired) = std::sync::mpsc::channel();
        let (release, held) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            run(handle.update::<GeneralSettings>(move |_| {
                started.send(()).unwrap();
                held.recv_timeout(Duration::from_secs(5)).unwrap();
            }))
            .unwrap();
        });
        acquired.recv_timeout(Duration::from_secs(5)).unwrap();
        self.ui.click("voice-save-devices");
        self.ui.frame(DT);
        assert!(self.ui.accessibility_json().to_string().contains("Saving…"));
        inspect(self);
        release.send(()).unwrap();
        writer.join().unwrap();
    }

    fn navigate(&mut self, to: Screen) {
        self.ui.update(move |s, _| s.navigate(to));
        self.ui.frame(DT);
    }

    fn open_local_model(&mut self) {
        self.navigate(Screen::Settings);
        self.ui
            .update(|_, tx| tx.scroll_into_view("settings-route-local-inference"));
        self.ui.frame(DT);
        self.ui.click("settings-route-local-inference");
        pump_until(&mut self.ui, |rt| {
            let tree = rt.accessibility_json();
            node(&tree, "local-llm-path").is_some() && node(&tree, "chat-choice-model").is_some()
        });
    }

    fn save(&mut self) {
        self.ui.click("voice-save-devices");
        pump_until(&mut self.ui, |rt| {
            rt.find("voice-devices-saved").is_some() && rt.find("voice-loading").is_none()
        });
    }
}

fn model_options() -> Json {
    json!({"modelPath":MODEL_PATH, "contextSize":8192, "temperature":0.7,
        "maxTokens":1024, "gpuLayers":12})
}

#[test]
fn populated_device_and_model_pages_show_both_profiles_exactly_without_writes() {
    for (input, output) in [("USB-Mic-1", "Studio-Out"), ("mic-1", "spk-1")] {
        let mut page = Devices::open(|db| {
            set_row(db, AudioDeviceSettings::KEY, audio(input, output, false));
            set_row(db, LocalLlmSettings::KEY, model_options());
            set_row(
                db,
                ChatProviderSettings::KEY,
                json!({"activeProvider":"prov-1", "activeModel":"model-1"}),
            );
            set_row(
                db,
                ConsciousnessSettings::KEY,
                json!({"activeProvider":"prov-1", "activeModel":"model-1", "activeCustomModel":"custom-1"}),
            );
        });
        assert_eq!(value(&page.ui, "voice-input"), input);
        assert_eq!(value(&page.ui, "voice-output"), output);
        assert!(!checked(&page.ui));
        assert!(page.ui.find("voice-retry").is_none());
        page.open_local_model();
        for (key, expected) in [
            ("local-llm-path", MODEL_PATH),
            ("local-llm-context", "8192"),
            ("local-llm-temperature", "0.7"),
            ("local-llm-tokens", "1024"),
            ("local-llm-gpu", "12"),
            ("chat-choice-provider", "prov-1"),
            ("chat-choice-model", "model-1"),
            ("chat-choice-custom", "custom-1"),
        ] {
            assert_eq!(value(&page.ui, key), expected, "{key}");
        }
        assert_eq!(page.writes(), 0);
    }
}

#[test]
fn absent_and_empty_sections_never_enable_the_microphone_or_write_defaults() {
    for empty_rows in [false, true] {
        let mut page = Devices::open(|db| {
            for key in [
                AudioDeviceSettings::KEY,
                LocalLlmSettings::KEY,
                ChatProviderSettings::KEY,
                ConsciousnessSettings::KEY,
            ] {
                if empty_rows {
                    set_row(db, key, json!({}));
                } else {
                    db.execute("DELETE FROM settings WHERE key=?1", [key])
                        .unwrap();
                }
            }
        });
        assert!(page.ui.find("voice-output").is_some());
        assert_eq!(value(&page.ui, "voice-input"), "");
        assert_eq!(value(&page.ui, "voice-output"), "");
        assert!(!checked(&page.ui));
        assert!(page.ui.find("voice-mic-consent").is_none());
        assert!(page.ui.find("voice-retry").is_none());
        page.open_local_model();
        let route = ChatProviderSettings::default();
        let tree = page.ui.accessibility_json();
        assert!(node(&tree, "chat-choice-provider").is_some());
        assert!(node(&tree, "chat-choice-custom").is_some());
        assert_eq!(value(&page.ui, "local-llm-path"), "");
        assert_eq!(
            value(&page.ui, "local-llm-context"),
            LocalLlmSettings::default().context_size.to_string()
        );
        assert_eq!(
            value(&page.ui, "chat-choice-provider"),
            route.active_provider
        );
        assert_eq!(value(&page.ui, "chat-choice-model"), route.active_model);
        assert_eq!(value(&page.ui, "chat-choice-custom"), "");
        assert_eq!(page.writes(), 0);
    }
}

#[test]
fn retry_restores_devices_and_leaves_the_other_settings_and_draft_intact() {
    for input in ["USB-Mic-1", "mic-1"] {
        let mut page = Devices::open(|db| {
            set_row(
                db,
                AudioDeviceSettings::KEY,
                json!({"selectedInputDevice":"hunter2", "inputEnabled":"bad"}),
            );
            set_row(db, LocalLlmSettings::KEY, model_options());
        });
        let tree = page.ui.accessibility_json();
        assert!(node(&tree, "voice-retry").is_some());
        assert!(
            tree.to_string()
                .contains("Some voice settings could not be loaded.")
        );
        assert!(!tree.to_string().contains("hunter2"));
        assert_eq!(value(&page.ui, "voice-input"), "");
        type_into(&mut page.ui, "voice-hearing-provider", "whisper-local");
        assert_eq!(page.writes(), 0);
        set_row(
            &page.db,
            AudioDeviceSettings::KEY,
            audio(input, "spk-1", false),
        );
        page.ui.click("voice-retry");
        pump_until(&mut page.ui, |rt| {
            rt.find("voice-retry").is_none() && rt.find("voice-loading").is_none()
        });
        assert_eq!(value(&page.ui, "voice-input"), input);
        assert_eq!(value(&page.ui, "voice-hearing-provider"), "whisper-local");
        page.open_local_model();
        assert_eq!(value(&page.ui, "local-llm-path"), MODEL_PATH);
        assert_eq!(page.writes(), 1, "only the external repair wrote a setting");
    }
}

#[test]
fn unreadable_sections_offer_retry_and_block_saving_unloaded_devices() {
    let mut page = Devices::open(|db| {
        for key in [
            AudioDeviceSettings::KEY,
            SpeechSettings::KEY,
            HearingSettings::KEY,
        ] {
            set_row(db, key, json!(["unexpected shape", "hunter2"]));
        }
    });
    let tree = page.ui.accessibility_json();
    assert!(
        tree.to_string()
            .contains("Some voice settings could not be loaded.")
    );
    assert!(node(&tree, "voice-retry").is_some());
    assert!(!tree.to_string().contains("hunter2"));
    page.ui.click("voice-save-devices");
    let tree = page.ui.accessibility_json();
    assert!(
        tree.to_string()
            .contains("Audio devices haven’t loaded. Retry before saving.")
    );
    assert!(node(&tree, "voice-devices-saved").is_none());
    assert_eq!(page.writes(), 0);
    assert_eq!(page.stored(), json!(["unexpected shape", "hunter2"]));
}

#[test]
fn saving_trimmed_device_names_preserves_extensions_and_requires_explicit_enablement() {
    let initial = audio("mic-1", "spk-1", false);
    let mut page = Devices::with_audio(initial.clone());
    type_into(&mut page.ui, "voice-input", "  mic-2 ");
    type_into(&mut page.ui, "voice-output", " spk-2  ");
    page.ui.click("voice-input-enabled");
    assert!(checked(&page.ui));
    assert_eq!(page.writes(), 0);
    assert_eq!(page.stored(), initial);
    page.save();
    assert_eq!(page.stored(), audio("mic-2", "spk-2", true));
    assert_eq!(page.writes(), 1);
    assert_eq!(value(&page.ui, "voice-input"), "mic-2");
    assert_eq!(value(&page.ui, "voice-output"), "spk-2");
    assert!(page.ui.find("voice-mic-opening").is_none());
    assert!(page.ui.find("voice-mic-capturing").is_none());
}

#[test]
fn multiline_device_paste_is_rejected_without_replacing_the_saved_output() {
    let original = audio("mic-1", "spk-1", false);
    let mut page = Devices::with_audio(original.clone());
    page.ui.update(|_, tx| tx.focus("voice-output", true));
    page.ui.frame(DT);
    page.ui.paste("line one\nline two");
    page.ui.frame(DT);
    page.ui.click("voice-save-devices");
    let tree = page.ui.accessibility_json();
    assert!(tree.to_string().contains("Enter one device name per field"));
    assert!(value(&page.ui, "voice-output").contains("line one\nline two"));
    assert!(node(&tree, "voice-devices-saved").is_none());
    assert_eq!(page.writes(), 0);
    assert_eq!(page.stored(), original);
}

#[test]
fn switching_the_microphone_off_preserves_the_input_and_an_intervening_output_change() {
    let mut page = Devices::with_audio(audio("mic-1", "spk-1", true));
    assert!(checked(&page.ui));
    page.ui.click("voice-input-enabled");
    assert!(!checked(&page.ui));
    set_row(
        &page.db,
        AudioDeviceSettings::KEY,
        audio("mic-1", "spk-2", true),
    );
    page.save();
    assert_eq!(page.stored(), audio("mic-1", "spk-2", false));
    assert_eq!(value(&page.ui, "voice-output"), "spk-2");
    assert_eq!(page.writes(), 2);
}

#[test]
fn rejected_device_save_does_not_become_a_load_error_or_leak_the_database_diagnostic() {
    let initial = audio("USB-Mic-1", "Studio-Out", true);
    let mut page = Devices::with_audio(initial.clone());
    page.reject_audio();
    page.ui.click("voice-save-devices");
    pump_until(&mut page.ui, |rt| {
        rt.find("voice-device-save-error").is_some()
    });
    let tree = page.ui.accessibility_json();
    assert!(tree.to_string().contains("Could not save audio devices."));
    assert!(!tree.to_string().contains("secret=abc"));
    assert!(node(&tree, "voice-retry").is_none());
    assert!(node(&tree, "voice-devices-saved").is_none());
    assert_eq!(page.writes(), 0);
    assert_eq!(page.stored(), initial);
    type_into(&mut page.ui, "voice-input", "corrected mic");
    assert_eq!(value(&page.ui, "voice-input"), "corrected mic");
    page.db
        .execute_batch("DROP TRIGGER deny_input; DROP TRIGGER deny_update;")
        .unwrap();
    page.save();
    assert_eq!(page.stored(), audio("corrected mic", "Studio-Out", true));
    assert!(page.ui.find("voice-device-save-error").is_none());
}

#[test]
fn pending_audio_save_locks_the_listening_form_until_its_single_receipt() {
    fn controls(ui: &Runtime<State>, disabled: bool) {
        let elements = ui.elements();
        for key in [
            "voice-input",
            "voice-output",
            "voice-input-enabled",
            "voice-list-devices",
            "voice-save-devices",
            "voice-hearing-provider",
            "voice-save-hearing",
        ] {
            let control = elements
                .iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(control.disabled, disabled, "{key}");
        }
    }
    let mut page = Devices::with_audio(audio("mic-1", "spk-1", false));
    type_into(&mut page.ui, "voice-input", "mic-9");
    page.while_save_pending(|page| {
        controls(&page.ui, true);
        page.ui.click("voice-input-enabled");
        page.ui.click("voice-save-devices");
        assert!(!checked(&page.ui));
        assert_eq!(page.writes(), 0);
    });
    pump_until(&mut page.ui, |rt| {
        rt.find("voice-devices-saved").is_some() && rt.find("voice-loading").is_none()
    });
    controls(&page.ui, false);
    assert_eq!(page.stored(), audio("mic-9", "spk-1", false));
    assert_eq!(page.writes(), 1);
    type_into(&mut page.ui, "voice-input", "new draft");
    assert_eq!(value(&page.ui, "voice-input"), "new draft");
    assert!(page.ui.find("voice-devices-saved").is_none());
}

#[test]
fn quit_recovers_a_late_rejected_device_write_until_explicit_discard() {
    let initial = audio("mic-1", "spk-1", false);
    let mut page = Devices::with_audio(initial.clone());
    page.reject_audio();
    type_into(&mut page.ui, "voice-input", "unsaved mic");
    page.while_save_pending(|page| {
        page.navigate(Screen::Settings);
        page.ui.request_quit(rune::QuitReason::User);
        page.ui.frame(DT);
    });
    pump_until(&mut page.ui, |rt| {
        rt.find("voice-device-save-error").is_some() && rt.find("voice-loading").is_none()
    });
    assert_eq!(value(&page.ui, "voice-input"), "unsaved mic");
    assert!(
        !page
            .ui
            .accessibility_json()
            .to_string()
            .contains("secret=abc")
    );
    page.ui.click("voice-stop");
    assert!(page.ui.find("voice-discard-devices").is_some());
    page.ui.click("voice-discard-devices");
    pump_until(&mut page.ui, |rt| {
        rt.find("voice-loading").is_none() && value(rt, "voice-input") == "mic-1"
    });
    assert!(page.ui.find("voice-device-save-error").is_none());
    assert_eq!(page.writes(), 0);
    assert_eq!(page.stored(), initial);
    let paths = ProfilePaths::preview(page._dir.path()).unwrap();
    let ownership = std::fs::File::options()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    page.ui.request_quit(rune::QuitReason::User);
    pump_until(&mut page.ui, |rt| {
        assert!(rt.find("retry-close").is_none(), "profile shutdown failed");
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(std::fs::TryLockError::Error(error)) => panic!("profile lock failed: {error}"),
        }
    });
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

fn preset_page(size: (f32, f32)) -> Devices {
    Devices::open_at(size, |db| {
        set_row(
            db,
            HearingSettings::KEY,
            json!({
                "activeProvider":"whisper-local", "activeModel":"custom", "activeCustomModel":"studio",
                "speechProviderSettings":{
                    "app-local-audio-speech":{
                        "deviceId":"default", "sampleRate":16000,
                        "futureNestedKey":{"value":"private-extra"}, "apiKey":"private-key"
                    },
                    "language":"private-language", "options-only":{"language":"private-option"},
                    "incompatible":{"deviceId":false,"sampleRate":"private-rate"}
                },
                "transcriptionProviderSettings":{
                    "whisper-local":{"deviceId":"default", "sampleRate":16000, "language":"ja"}
                }
            }),
        );
    })
}

fn stored_hearing(page: &Devices) -> Json {
    let raw: String = page
        .db
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [HearingSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn press(ui: &mut Runtime<State>, key: &str) {
    ui.update(|_, tx| tx.scroll_into_view(key));
    ui.frame(DT);
    ui.click(key);
    ui.frame(DT);
}

fn save_listening(ui: &mut Runtime<State>) {
    press(ui, "voice-save-hearing");
    pump_until(ui, |ui| {
        ui.find("voice-loading").is_none()
            && ui
                .accessibility_json()
                .to_string()
                .contains("Listening settings saved.")
    });
}

#[test]
fn listening_presets_save_typed_values_and_keep_private_options_on_their_provider() {
    let mut page = preset_page(SIZE);
    let mut expected = stored_hearing(&page);
    let ui = &mut page.ui;
    ui.update(|_, tx| {
        tx.scroll_into_view("voice-speech-presets");
        tx.focus("voice-speech-presets", true);
    });
    ui.frame(DT);
    ui.key(KeyEvent::from(Key::Enter));
    ui.frame(DT);
    assert_eq!(
        value(ui, "voice-speech-preset-provider"),
        "app-local-audio-speech"
    );
    assert_eq!(value(ui, "voice-speech-preset-device"), "default");
    assert_eq!(value(ui, "voice-speech-preset-rate"), "16000");
    assert!(!ui.accessibility_json().to_string().contains("private-"));
    type_into(ui, "voice-speech-preset-device", "mic-9");
    type_into(ui, "voice-speech-preset-rate", "22050");
    save_listening(ui);
    let source = &mut expected["speechProviderSettings"]["app-local-audio-speech"];
    source["deviceId"] = json!("mic-9");
    source["sampleRate"] = json!(22050);
    let stored = stored_hearing(&page);
    for key in [
        "activeProvider",
        "activeModel",
        "activeCustomModel",
        "speechProviderSettings",
        "transcriptionProviderSettings",
    ] {
        assert_eq!(stored[key], expected[key], "{key}");
    }
    type_into(
        &mut page.ui,
        "voice-speech-preset-provider",
        " piper-local ",
    );
    save_listening(&mut page.ui);
    let saved = stored_hearing(&page);
    let speech = &saved["speechProviderSettings"];
    assert_eq!(
        speech["piper-local"],
        json!({"deviceId":"mic-9", "sampleRate":22050})
    );
    assert_eq!(
        speech["app-local-audio-speech"],
        json!({
            "futureNestedKey":{"value":"private-extra"}, "apiKey":"private-key"
        })
    );
    assert!(
        !page
            .ui
            .accessibility_json()
            .to_string()
            .contains("private-")
    );
    assert_eq!(page.writes(), 0, "presets must not select audio devices");
    assert!(page.ui.find("voice-mic-consent").is_none());
}

#[test]
fn listening_presets_add_switch_and_remove_only_the_selected_provider() {
    let mut page = preset_page(SIZE);
    let original = stored_hearing(&page);
    let ui = &mut page.ui;
    press(ui, "voice-speech-presets");
    press(ui, "voice-speech-preset-add");
    type_into(ui, "voice-speech-preset-provider", "piper-local");
    type_into(ui, "voice-speech-preset-device", "spk-2");
    type_into(ui, "voice-speech-preset-rate", "48000");
    press(ui, "voice-speech-preset-previous");
    assert_eq!(
        value(ui, "voice-speech-preset-provider"),
        "app-local-audio-speech"
    );
    press(ui, "voice-speech-preset-next");
    assert_eq!(value(ui, "voice-speech-preset-device"), "spk-2");
    save_listening(ui);
    let saved = stored_hearing(&page);
    let mut expected = original["speechProviderSettings"].clone();
    expected["piper-local"] = json!({"deviceId":"spk-2", "sampleRate":48000});
    assert_eq!(saved["speechProviderSettings"], expected);
    assert_eq!(
        value(&page.ui, "voice-speech-preset-provider"),
        "piper-local"
    );
    press(&mut page.ui, "voice-speech-preset-remove");
    assert_eq!(
        stored_hearing(&page),
        saved,
        "Remove changes only the draft"
    );
    save_listening(&mut page.ui);
    assert_eq!(
        stored_hearing(&page)["speechProviderSettings"],
        original["speechProviderSettings"]
    );
}

#[test]
fn invalid_listening_presets_block_the_entire_save_and_reopen_the_invalid_row() {
    const PHONE: (f32, f32) = (390., 844.);
    fn visible_error(ui: &mut Runtime<State>, field: &str, error: &str) {
        pump_until(ui, |ui| {
            [field, "voice-preset-validation"].iter().all(|key| {
                ui.find(key).is_some_and(|(x, y)| {
                    (0.0..PHONE.0).contains(&x) && (0.0..PHONE.1).contains(&y)
                })
            })
        });
        let tree = ui.accessibility_json();
        assert!(
            node(&tree, "voice-preset-validation")
                .unwrap()
                .to_string()
                .contains(error)
        );
        assert!(node(&tree, "voice-error").is_none());
    }
    let mut page = preset_page(PHONE);
    let original = stored_hearing(&page);
    let ui = &mut page.ui;
    type_into(ui, "voice-vad-threshold", "0.78");
    press(ui, "voice-speech-presets");
    press(ui, "voice-speech-preset-add");
    for (id, error) in [
        (
            "   ",
            "Speech provider settings provider IDs cannot be empty.",
        ),
        (
            " app-local-audio-speech ",
            "Speech provider settings provider IDs must be unique.",
        ),
    ] {
        type_into(ui, "voice-speech-preset-provider", id);
        press(ui, "voice-speech-preset-previous");
        press(ui, "voice-speech-presets");
        press(ui, "voice-save-hearing");
        visible_error(ui, "voice-speech-preset-provider", error);
        assert_eq!(value(ui, "voice-speech-preset-provider"), id);
    }
    // The same provider may have separate settings in the two groups.
    type_into(ui, "voice-speech-preset-provider", "whisper-local");
    assert!(ui.find("voice-preset-validation").is_none());
    type_into(ui, "voice-speech-preset-device", "out");
    press(ui, "voice-transcription-presets");
    type_into(ui, "voice-transcription-preset-rate", "fast");
    press(ui, "voice-save-hearing");
    visible_error(
        ui,
        "voice-transcription-preset-rate",
        "Transcription provider settings sample rate must be a number.",
    );
    assert_eq!(value(ui, "voice-transcription-preset-rate"), "fast");
    let writes: i64 = page
        .db
        .query_row(
            "SELECT COUNT(*) FROM saved_sections WHERE section=?1",
            [HearingSettings::KEY],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(writes, 0);
    assert_eq!(stored_hearing(&page), original);
    type_into(&mut page.ui, "voice-transcription-preset-rate", "44100");
    save_listening(&mut page.ui);
    let saved = stored_hearing(&page);
    assert_eq!(saved["vadThreshold"], 0.78);
    assert_eq!(
        saved["speechProviderSettings"]["whisper-local"],
        json!({"deviceId":"out"})
    );
    assert_eq!(
        saved["transcriptionProviderSettings"]["whisper-local"],
        json!({
            "deviceId":"default", "sampleRate":44100, "language":"ja"
        })
    );
}

#[test]
fn stale_listening_preset_keeps_the_draft_and_discard_preserves_other_edits() {
    let mut page = preset_page(SIZE);
    let mut newer = stored_hearing(&page);
    let ui = &mut page.ui;
    press(ui, "voice-speech-presets");
    type_into(ui, "voice-speech-preset-device", "draft");
    type_into(ui, "voice-hearing-model", "new-model");
    type_into(ui, "voice-vad-threshold", "0.37");
    newer["speechProviderSettings"]["app-local-audio-speech"]["deviceId"] = json!("external");
    set_row(&page.db, HearingSettings::KEY, newer.clone());
    press(ui, "voice-refresh");
    pump_until(ui, |ui| ui.find("voice-loading").is_none());
    assert_eq!(value(ui, "voice-speech-preset-device"), "draft");
    press(ui, "voice-save-hearing");
    pump_until(ui, |ui| ui.find("voice-preset-save-error").is_some());
    assert_eq!(value(ui, "voice-speech-preset-device"), "draft");
    assert_eq!(stored_hearing(&page), newer);
    press(&mut page.ui, "voice-speech-preset-discard");
    pump_until(&mut page.ui, |ui| ui.find("voice-loading").is_none());
    assert_eq!(value(&page.ui, "voice-speech-preset-device"), "external");
    assert_eq!(value(&page.ui, "voice-hearing-model"), "new-model");
    assert_eq!(value(&page.ui, "voice-vad-threshold"), "0.37");
    save_listening(&mut page.ui);
    let saved = stored_hearing(&page);
    assert_eq!(
        saved["speechProviderSettings"],
        newer["speechProviderSettings"]
    );
    assert_eq!(saved["activeModel"], "new-model");
    assert_eq!(saved["vadThreshold"], 0.37);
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
        ("whisper-local", " custom ", " studio ", "studio"),
        ("whisper-local", "catalog", "studio", "catalog"),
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
fn microphone_consent_reviews_the_saved_input_and_exact_destination_for_both_actions() {
    let mut ui = app();
    let handle = ui.state.runtime_handle().unwrap();
    run(handle.update::<AudioDeviceSettings>(|audio| {
        audio.selected_input_device = "Studio USB".into();
        audio.input_enabled = true;
    }))
    .unwrap();
    for instance in ["", "studio"] {
        run(handle.save_provider(ProviderEdit {
            id: TRANSCRIPTION.into(),
            instance_id: instance.into(),
            enabled: true,
            primary: instance == "studio",
            base_url: Some("https://example.invalid/v1".into()),
            api_key: Some("fixture-secret".into()),
            model: "test-model".into(),
            ..Default::default()
        }))
        .unwrap();
    }
    for (selection, destination) in [
        ("whisper-local".into(), "Whisper on this device".to_owned()),
        (TRANSCRIPTION.into(), format!("{TRANSCRIPTION}:studio")),
        (format!("{TRANSCRIPTION}:*"), format!("{TRANSCRIPTION}:*")),
    ] {
        run(handle.update::<HearingSettings>(move |s| s.active_provider = selection)).unwrap();
        press(&mut ui, "voice-refresh");
        pump_until(&mut ui, |ui| ui.find("voice-loading").is_none());
        press(&mut ui, "voice-tab-listening");
        type_into(&mut ui, "voice-input", "Unsaved microphone");
        press(&mut ui, "voice-tab-playground");
        for (start, prompt, cancel) in [
            ("voice-listen", "voice-mic-consent", "voice-mic-cancel"),
            ("voice-test-mic", "voice-test-consent", "voice-test-cancel"),
        ] {
            press(&mut ui, start);
            let tree = ui.accessibility_json();
            let review = node(&tree, prompt).unwrap().to_string();
            assert!(review.contains("Studio USB") && review.contains(&destination));
            assert_eq!(
                review.contains("remote account"),
                destination.starts_with(TRANSCRIPTION)
            );
            assert!(!review.contains("Unsaved microphone"));
            assert!(!review.contains("fixture-secret") && !review.contains("example.invalid"));
            assert!(
                ui.find("voice-mic-opening").is_none() && ui.find("voice-test-status").is_none()
            );
            if destination.ends_with(":studio") {
                ui.update(|_, tx| tx.scroll_into_view(prompt));
                ui.frame(DT);
                capture::save(&mut ui, "ANIMA_CT_MIC_CAPTURE_DIR", "voice-scroll", prompt);
            }
            press(&mut ui, cancel);
        }
    }
}

#[test]
fn microphone_consent_blocks_unreviewable_input_or_destination_before_capture() {
    for (input, provider) in [
        ("sk-do-not-disclose", "whisper-local"),
        ("Studio USB", "openai-audio-transcription:missing"),
    ] {
        let mut page = Devices::open(|db| {
            set_row(db, AudioDeviceSettings::KEY, audio(input, "", true));
            set_row(db, HearingSettings::KEY, json!({"activeProvider":provider}));
        });
        let ui = &mut page.ui;
        press(ui, "voice-tab-playground");
        for (start, allow, error) in [
            ("voice-listen", "voice-mic-allow", "voice-error"),
            ("voice-test-mic", "voice-test-allow", "voice-test-error"),
        ] {
            press(ui, start);
            assert!(ui.find(allow).is_none());
            assert!(ui.find(error).is_some());
            assert!(
                !ui.accessibility_json()
                    .to_string()
                    .contains("sk-do-not-disclose")
            );
            assert!(
                ui.find("voice-mic-opening").is_none() && ui.find("voice-test-status").is_none()
            );
            if start == "voice-listen" {
                press(ui, "voice-mic-cancel");
            }
        }
    }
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
fn retired_transcription_account_blocks_recording_and_dictation_without_switching() {
    // Start with a complete row so normalization of omitted defaults cannot
    // hide an unintended rewrite of an existing preference or provider option.
    let mut saved = json!({
        "activeProvider":"deepgram-transcription:work", "activeModel":"catalog",
        "activeCustomModel":"hidden", "vadThreshold":0.55,
        "autoSendEnabled":false, "autoSendDelay":3750, "detectionMode":"manual",
        "tapToTalk":false, "voiceInputMode":"voice-message",
        "speechProviderSettings":{"piper-local":{"deviceId":"studio", "sampleRate":24000}},
        "transcriptionProviderSettings":{
            "deepgram-transcription":{"deviceId":"archive", "options":{"language":"ja"}}
        },
        "futureHearing":{"channels":[1, 3]}
    });
    let mut page = Devices::open(|db| set_row(db, HearingSettings::KEY, saved.clone()));
    let handle = page.ui.state.runtime_handle().unwrap();
    run(handle.save_provider(ProviderEdit {
        id: TRANSCRIPTION.into(),
        instance_id: "work".into(),
        enabled: true,
        primary: true,
        ..Default::default()
    }))
    .unwrap();
    press(&mut page.ui, "voice-refresh");
    pump_until(&mut page.ui, |ui| ui.find("voice-loading").is_none());
    assert_eq!(stored_hearing(&page), saved);
    assert_eq!(
        value(&page.ui, "voice-hearing-provider"),
        "deepgram-transcription:work"
    );
    assert_eq!(value(&page.ui, "voice-hearing-model"), "catalog");
    type_into(&mut page.ui, "voice-vad-threshold", "0.72");
    save_listening(&mut page.ui);
    saved["vadThreshold"] = json!(0.72);
    assert_eq!(stored_hearing(&page), saved);

    let ui = &mut page.ui;
    press(ui, "voice-tab-playground");
    press(ui, "voice-pick-wav");
    assert!(ui.file_dialog().is_none());
    assert!(
        ui.accessibility_json()
            .to_string()
            .contains("transcription provider is no longer available")
    );
    press(ui, "voice-listen");
    let tree = ui.accessibility_json();
    assert!(
        tree.to_string()
            .contains("transcription provider is no longer available")
    );
    assert!(node(&tree, "voice-mic-consent").is_none());
    assert!(node(&tree, "voice-mic-opening").is_none());
    assert!(node(&tree, "voice-mic-capturing").is_none());
    assert_eq!(stored_hearing(&page), saved);

    let ui = &mut page.ui;
    press(ui, "voice-tab-listening");
    type_into(
        ui,
        "voice-hearing-provider",
        &format!("{TRANSCRIPTION}:work"),
    );
    save_listening(ui);
    press(ui, "voice-listen");
    let tree = ui.accessibility_json();
    assert!(node(&tree, "voice-mic-consent").is_some());
    assert!(node(&tree, "voice-mic-opening").is_none());
    press(ui, "voice-mic-cancel");
    saved["activeProvider"] = json!(format!("{TRANSCRIPTION}:work"));
    assert_eq!(stored_hearing(&page), saved);
}

// Mono 16 kHz s16 WAVE with two signed samples.
const RECORDING: &[u8] = b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\x04\0\0\0\x00\x40\x00\xc0";

struct HeldRecording {
    started: std::sync::mpsc::Sender<()>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl rune::FileHandleProvider for HeldRecording {
    fn size(&self) -> Option<u64> {
        Some(RECORDING.len() as u64)
    }

    fn reader(&self) -> std::io::Result<Box<dyn std::io::Read + Send>> {
        self.started.send(()).map_err(std::io::Error::other)?;
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .map_err(std::io::Error::other)?;
        Ok(Box::new(std::io::Cursor::new(RECORDING)))
    }
}

fn hold_recording(
    rt: &mut Runtime<State>,
) -> (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>) {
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
    (release, reading)
}

// Only the external recognition service is synthetic. Exercise the real file
// selection, decoder, route, provider request and completion in the app.
fn transcription_playground() -> (Runtime<State>, std::net::TcpListener) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut ui = app();
    let handle = ui.state.runtime_handle().unwrap();
    run(handle.save_provider(ProviderEdit {
        id: TRANSCRIPTION.into(),
        instance_id: "test".into(),
        enabled: true,
        base_url: Some(format!("http://{}/v1", listener.local_addr().unwrap())),
        ..Default::default()
    }))
    .unwrap();
    run(handle.update::<HearingSettings>(|hearing| {
        hearing.active_provider = format!("{TRANSCRIPTION}:test");
        hearing.active_model = "whisper-1".into();
    }))
    .unwrap();
    press(&mut ui, "voice-refresh");
    pump_until(&mut ui, |ui| ui.find("voice-loading").is_none());
    (ui, listener)
}

fn answer_transcription(listener: &std::net::TcpListener, expected_wav: &[u8], text: &str) {
    use std::io::{BufRead, BufReader, ErrorKind, Read, Write};

    let timeout = Duration::from_secs(3);
    let deadline = Instant::now() + timeout;
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline, "no transcription request");
                std::thread::yield_now();
            }
            Err(err) => panic!("accept transcription: {err}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(timeout)).unwrap();
    stream.set_write_timeout(Some(timeout)).unwrap();
    let mut reader = BufReader::new((&stream).take(16 * 1024));
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
    }
    assert!(headers.starts_with("POST /v1/audio/transcriptions "));
    let length = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().unwrap())
        })
        .unwrap();
    assert!(length <= 16 * 1024);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    assert!(
        body.windows(expected_wav.len())
            .any(|wav| wav == expected_wav),
        "unexpected recording reached transcription"
    );
    let reply = json!({"text": text}).to_string();
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
}

fn complete_wav(
    ui: &mut Runtime<State>,
    listener: &std::net::TcpListener,
    wav: &[u8],
    words: &str,
) {
    ui.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes("fresh.wav", wav)))
        .unwrap();
    ui.frame(DT);
    answer_transcription(listener, wav, words);
    pump_until(ui, |ui| {
        ui.find("voice-error").is_some() || ui.find("voice-picked-transcript").is_some()
    });
}

fn assert_recording_words(ui: &Runtime<State>, words: &str) {
    assert!(ui.find("voice-error").is_none());
    assert!(ui.elements().iter().any(|e| !e.exiting
        && !e.flying
        && e.key.as_deref() == Some("voice-picked-transcript")
        && e.text.as_deref() == Some(words)));
}

#[test]
fn wav_choice_after_a_tab_round_trip_is_ignored() {
    let mut ui = app();
    press(&mut ui, "voice-pick-wav");
    assert!(ui.file_dialog().is_some());
    press(&mut ui, "voice-tab-listening");
    press(&mut ui, "voice-tab-playground");
    ui.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes("private.wav", RECORDING)))
        .unwrap();
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert!(!tree.to_string().contains("private.wav"));
    assert!(node(&tree, "voice-picked-transcript").is_none());
    assert!(node(&tree, "voice-error").is_none());
    press(&mut ui, "voice-pick-wav");
    assert!(ui.file_dialog().is_some());
    ui.resolve_file_dialog_handle(None).unwrap();
    ui.frame(DT);
}

#[test]
fn wav_read_is_retired_when_leaving_playground() {
    let (mut ui, listener) = transcription_playground();
    let route = ui.state.runtime_handle().unwrap().voice_route().unwrap();
    type_into(&mut ui, "voice-test-text", "Unplayed voice sample");
    let (release, reading) = hold_recording(&mut ui);
    assert!(
        ui.accessibility_json()
            .to_string()
            .contains("recording.wav")
    );
    press(&mut ui, "voice-tab-listening");
    press(&mut ui, "voice-tab-playground");
    assert!(
        !route.input_changed() && !route.output_changed(),
        "tab exit must not stop all audio"
    );
    assert_eq!(value(&ui, "voice-test-text"), "Unplayed voice sample");
    assert!(
        ui.find("voice-picked-name").is_none(),
        "abandoned recording is still selected"
    );
    press(&mut ui, "voice-pick-wav");
    assert!(
        ui.file_dialog().is_some(),
        "a fresh choice must be possible before the old read returns"
    );
    release.send(()).unwrap();
    // The provider owns the last sender until the blocking read has returned.
    assert_eq!(
        reading.recv_timeout(Duration::from_secs(3)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
    ui.frame(DT);
    assert!(ui.find("voice-picked-name").is_none());
    assert!(ui.find("voice-picked-transcript").is_none());
    assert!(ui.find("voice-error").is_none());
    let mut fresh = RECORDING.to_vec();
    fresh[45] = 0x20; // Distinguish the fresh PCM from the abandoned recording.
    complete_wav(&mut ui, &listener, &fresh, "New selection");
    assert_recording_words(&ui, "New selection");
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn empty_wav_transcription_offers_recovery_without_inserting_a_transcript() {
    let (mut ui, listener) = transcription_playground();
    press(&mut ui, "voice-pick-wav");
    complete_wav(&mut ui, &listener, RECORDING, " \n\t");
    let tree = ui.accessibility_json();
    let error = node(&tree, "voice-error")
        .expect("silence needs feedback")
        .to_string();
    assert!(error.contains("No words were recognized") && error.contains("recording"));
    assert!(node(&tree, "voice-picked-transcript").is_none());
    press(&mut ui, "voice-pick-wav");
    complete_wav(&mut ui, &listener, RECORDING, "Words on retry");
    assert_recording_words(&ui, "Words on retry");
}

#[test]
fn recording_held_across_an_external_hearing_change_is_cancelled_before_dispatch() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    let (release, _) = hold_recording(&mut rt);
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
fn wav_picker_and_microphone_consent_require_separate_fresh_starts() {
    let mut page = Devices::open(|db| {
        set_row(db, AudioDeviceSettings::KEY, audio("Studio mic", "", true));
        set_row(
            db,
            HearingSettings::KEY,
            json!({"activeProvider":"whisper-local"}),
        );
    });
    let ui = &mut page.ui;
    press(ui, "voice-tab-playground");
    press(ui, "voice-pick-wav");
    assert!(ui.file_dialog().is_some());
    assert!(
        ui.elements()
            .iter()
            .any(|e| { !e.exiting && e.key.as_deref() == Some("voice-test-mic") && e.disabled })
    );
    press(ui, "voice-test-mic");
    assert!(ui.find("voice-test-allow").is_none());
    ui.resolve_file_dialog_handle(None).unwrap();
    ui.frame(DT);
    assert!(ui.find("voice-test-allow").is_none());

    press(ui, "voice-test-mic");
    assert!(ui.find("voice-test-allow").is_some());
    assert!(
        ui.elements()
            .iter()
            .any(|e| { !e.exiting && e.key.as_deref() == Some("voice-pick-wav") && e.disabled })
    );
    press(ui, "voice-pick-wav");
    assert!(ui.file_dialog().is_none());
    assert!(ui.find("voice-test-allow").is_some());
    capture::save(ui, "ANIMA_CF5_CAPTURE_DIR", "voice-scroll", "mic-consent");
    press(ui, "voice-test-cancel");
    assert!(ui.find("voice-test-status").is_none());
    assert!(ui.file_dialog().is_none());
    press(ui, "voice-pick-wav");
    assert!(ui.file_dialog().is_some());
    ui.resolve_file_dialog_handle(None).unwrap();
    ui.frame(DT);
    assert!(ui.find("voice-test-allow").is_none());
}

#[test]
fn stop_all_revokes_a_held_recording_and_a_fresh_choice_survives() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    let before = handle.voice_route().unwrap();
    let (release, _) = hold_recording(&mut rt);
    assert!(rt.file_dialog().is_none());
    assert!(
        rt.elements()
            .iter()
            .any(|e| { !e.exiting && e.key.as_deref() == Some("voice-test-mic") && e.disabled })
    );
    rt.click("voice-stop");
    assert!(
        rt.elements()
            .iter()
            .any(|e| { !e.exiting && e.key.as_deref() == Some("voice-test-mic") && !e.disabled })
    );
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
fn retired_speech_and_profile_remain_editable_without_activating_a_replacement() {
    let mut page = Devices::open(|db| {
        // Repair an inactive profile, not the direct account's selected transform.
        set_row(
            db,
            SpeechSettings::KEY,
            json!({
                "activeProvider":"elevenlabs:work", "voice":"narrator", "enabled":false,
                "voiceProfiles":[{"id":"saved", "baseProvider":"elevenlabs:archive", "baseVoice":"narrator"}]
            }),
        );
    });
    let ui = &mut page.ui;
    let handle = ui.state.runtime_handle().unwrap();
    let before = run(handle.settings::<SpeechSettings>()).unwrap();
    press(ui, "voice-tab-speech");
    assert_eq!(value(ui, "voice-provider"), "elevenlabs:work");
    press(ui, "voice-enabled");
    press(ui, "voice-save-speech");
    assert!(
        ui.accessibility_json()
            .to_string()
            .contains("speech provider is no longer available")
    );
    assert_eq!(run(handle.settings::<SpeechSettings>()).unwrap(), before);

    press(ui, "voice-tab-profiles");
    assert!(
        ui.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some("voice-profile-use-saved") && item.disabled)
    );
    press(ui, "voice-profile-edit-saved");
    assert_eq!(value(ui, "voice-profile-provider"), "elevenlabs:archive");
    press(ui, "voice-profile-save");
    assert!(
        node(&ui.accessibility_json(), "voice-profile-error")
            .unwrap()
            .to_string()
            .contains("speech provider is no longer available")
    );
    assert_eq!(run(handle.settings::<SpeechSettings>()).unwrap(), before);
    type_into(ui, "voice-profile-provider", "piper-local");
    press(ui, "voice-profile-save");
    pump_until(ui, |ui| ui.find("voice-profile-edit-saved").is_some());
    let repaired = run(handle.settings::<SpeechSettings>()).unwrap();
    assert_eq!(repaired.voice_profiles[0]["baseProvider"], "piper-local");
    assert_eq!(repaired.active_provider, before.active_provider);
    assert_eq!(repaired.voice, before.voice);
    assert!(!repaired.enabled);
}
