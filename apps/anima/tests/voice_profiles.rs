// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{Screen, State, test_app};
use anima_core::settings::SpeechSettings;
use anima_runtime::{
    RuntimeHandle, providers::ProviderEdit, settings::VoiceProfile, voice::UstOptions,
};
use rune::{Env, Key, KeyEvent, Mods, Runtime, rune_json::Value};
use serde_json::json;

const SIZE: (f32, f32) = (360., 640.);
const DT: f64 = 1. / 60.;

fn run<T>(task: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(task)
}

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn input<'a>(tree: &'a Value, key: &str) -> Option<&'a str> {
    fn value(tree: &Value) -> Option<&str> {
        tree.get("value")
            .and_then(Value::as_str)
            .or_else(|| tree.get("children")?.as_array()?.iter().find_map(value))
    }
    node(tree, key).map(|field| value(field).unwrap_or_default())
}

fn has(tree: &Value, key: &str, state: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(state)))
}

struct Desk {
    ui: Runtime<State>,
    handle: RuntimeHandle,
}

impl Desk {
    fn new() -> Self {
        let mut ui =
            test_app("voice", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        ui.frame(0.);
        let handle = ui.state.runtime_handle().unwrap();
        let mut desk = Self { ui, handle };
        desk.press("voice-tab-profiles");
        desk.wait_for("voice-profile-add");
        desk
    }

    fn until(&mut self, condition: impl Fn(&Runtime<State>) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            if condition(&self.ui) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "voice profile action did not settle: {}",
                self.ui.accessibility_json()
            );
            std::thread::yield_now();
        }
    }

    fn wait_for(&mut self, key: &str) {
        self.until(|ui| ui.find(key).is_some());
    }

    fn press(&mut self, key: &str) {
        self.ui.update(|_, tx| {
            // Finish editing before scrolling away from the caret. Centre the
            // control so a changing status line cannot push it below the fold.
            tx.blur();
            tx.instant();
            tx.scroll_center(key);
        });
        self.until(|ui| {
            ui.elements().iter().any(|item| {
                item.key.as_deref() == Some(key)
                    && !item.exiting
                    && !item.disabled
                    && !item.inert
                    && item.visible[2] > 0.
                    && item.visible[3] > 0.
            })
        });
        self.ui.click(key);
        self.ui.frame(DT);
    }

    fn replace(&mut self, key: &str, text: &str) {
        self.ui.update(|_, tx| {
            tx.scroll_into_view(key);
            tx.focus(key, true);
        });
        self.ui.frame(DT);
        self.ui.key(KeyEvent {
            key: Key::Command('a'),
            mods: Mods {
                ctrl: true,
                cmd: true,
                ..Default::default()
            },
        });
        self.ui.frame(DT);
        self.ui.paste(text);
        self.ui.frame(DT);
        assert_eq!(input(&self.ui.accessibility_json(), key), Some(text));
    }

    fn preview(&mut self, expected: &str) {
        self.until(|ui| {
            ui.elements().iter().any(|item| {
                !item.exiting
                    && item.key.as_deref() == Some("voice-profile-preview")
                    && item.text.as_deref() == Some(expected)
            })
        });
    }

    fn speech(&self) -> SpeechSettings {
        run(self.handle.settings::<SpeechSettings>()).unwrap()
    }

    fn add_from_another_window(&mut self, id: &str) -> VoiceProfile {
        let saved = run(self.handle.create_voice_profile(VoiceProfile {
            id: id.into(),
            name: "Morning".into(),
            base_provider: "piper".into(),
            base_model: "en-gb".into(),
            base_voice: "amy".into(),
            ..Default::default()
        }))
        .unwrap();
        // No reload: the open list must observe the runtime invalidation.
        self.wait_for(&format!("voice-profile-edit-{id}"));
        saved.profiles.into_iter().find(|row| row.id == id).unwrap()
    }
}

#[test]
fn blank_and_multiline_ids_keep_the_draft_without_creating_a_speech_row() {
    let mut d = Desk::new();
    d.press("voice-profile-add");
    d.replace("voice-profile-name", "Rain");
    d.replace("voice-profile-provider", "piper");
    d.replace("voice-profile-voice", "amy");
    d.press("voice-profile-save");
    let tree = d.ui.accessibility_json();
    assert!(
        node(&tree, "voice-profile-error")
            .unwrap()
            .to_string()
            .contains("ID cannot be empty")
    );
    assert_eq!(input(&tree, "voice-profile-name"), Some("Rain"));
    assert!(
        run(d.handle.saved_settings::<SpeechSettings>())
            .unwrap()
            .is_none()
    );
    d.replace("voice-profile-id", "ra\nin");
    d.press("voice-profile-save");
    assert!(d.ui.find("voice-profile-error").is_some());
    assert!(
        run(d.handle.saved_settings::<SpeechSettings>())
            .unwrap()
            .is_none()
    );
    d.press("voice-profile-cancel");
    assert!(d.ui.find("voice-profile-add").is_some());
    assert!(d.ui.find("voice-profile-edit-rain").is_none());
}

#[test]
fn tilde_preview_changes_without_playback_then_reload_distinguishes_cancel_from_save() {
    let mut d = Desk::new();
    let before = d.speech();
    d.press("voice-profile-add");
    d.replace("voice-profile-id", "pet");
    d.replace("voice-profile-name", "Pet");
    d.replace("voice-profile-provider", "piper:studio");
    d.replace("voice-profile-model", "en-us");
    d.replace("voice-profile-voice", "amy");
    d.replace("voice-profile-sample", "Yes~ *nods*");
    d.replace("voice-profile-tilde", "nyan");
    d.preview("Yes nyan");
    assert_eq!(d.speech(), before);
    assert!(d.ui.find("voice-playback-busy").is_none());
    assert!(d.ui.find("voice-mic-consent").is_none());
    d.press("voice-profile-save");
    d.wait_for("voice-profile-edit-pet");
    assert_eq!(d.speech().active_provider, before.active_provider);
    assert_eq!(d.speech().voice, before.voice);
    d.press("voice-profile-edit-pet");
    assert!(d.ui.find("voice-profile-id").is_none());
    d.replace("voice-profile-tilde", "meow");
    d.preview("Hello meow");
    d.press("voice-profile-cancel");
    d.press("voice-profile-edit-pet");
    d.preview("Hello nyan");
    d.replace("voice-profile-tilde", "meow");
    d.press("voice-profile-advanced");
    d.press("voice-profile-asterisks-flatten");
    d.preview("Hello meow smiles");
    d.press("voice-profile-save");
    d.wait_for("voice-profile-edit-pet");
    d.press("voice-profile-use-pet");
    d.wait_for("voice-profile-current-pet");
    d.until(|ui| ui.find("voice-loading").is_none());
    d.press("voice-refresh");
    d.until(|ui| ui.find("voice-loading").is_none());
    let speech = d.speech();
    assert_eq!(speech.active_provider, "virtual-audio-studio");
    assert_eq!(speech.active_model, "en-us");
    assert_eq!(speech.voice, "pet");
    assert_eq!(speech.voice_profiles[0]["baseProvider"], "piper:studio");
    assert_eq!(speech.voice_profiles[0]["baseVoice"], "amy");
    assert_eq!(
        UstOptions::from_settings(&speech)
            .tilde_replacement
            .as_deref(),
        Some("meow")
    );
    d.press("voice-profile-edit-pet");
    d.preview("Hello meow smiles");
    assert_eq!(
        input(&d.ui.accessibility_json(), "voice-profile-sample"),
        Some("Hello~ *smiles*")
    );
    assert!(d.ui.find("voice-playback-status").is_none());
}

#[test]
fn stale_edit_cannot_overwrite_a_peer_or_recreate_a_removed_profile() {
    let mut d = Desk::new();
    let original = d.add_from_another_window("dawn");
    d.press("voice-profile-edit-dawn");
    d.replace("voice-profile-name", "My draft");
    let mut peer = original.clone();
    peer.name = "Another window".into();
    let current = run(d.handle.edit_voice_profile(original, peer))
        .unwrap()
        .profiles
        .remove(0);
    d.press("voice-profile-save");
    d.wait_for("voice-profile-error");
    let tree = d.ui.accessibility_json();
    assert!(tree.to_string().contains("changed or was removed"));
    assert_eq!(input(&tree, "voice-profile-name"), Some("My draft"));
    assert_eq!(d.speech().voice_profiles[0]["name"], "Another window");
    d.press("voice-profile-reload");
    d.until(|ui| input(&ui.accessibility_json(), "voice-profile-name") == Some("Another window"));
    d.replace("voice-profile-name", "Still editing");
    run(d.handle.delete_voice_profile(current)).unwrap();
    d.press("voice-profile-save");
    d.wait_for("voice-profile-error");
    d.press("voice-profile-reload");
    d.until(|ui| {
        ui.accessibility_json()
            .to_string()
            .contains("This voice profile was removed")
    });
    assert_eq!(
        input(&d.ui.accessibility_json(), "voice-profile-name"),
        Some("Still editing")
    );
    assert!(d.speech().voice_profiles.is_empty());
    d.press("voice-profile-cancel");
    assert!(d.ui.find("voice-profile-edit-dawn").is_none());
}

#[test]
fn delete_back_keeps_the_editor_and_confirmation_removes_only_the_reviewed_id() {
    let mut d = Desk::new();
    d.add_from_another_window("first");
    d.add_from_another_window("second");
    let before = d.speech();
    d.press("voice-profile-edit-second");
    d.replace("voice-profile-name", "Uncommitted name");
    d.press("voice-profile-delete");
    assert!(d.ui.find("voice-profile-confirm").is_some());
    assert_eq!(d.speech(), before);
    d.press("voice-back");
    assert_eq!(d.ui.state.screen, Screen::Voice);
    assert_eq!(
        input(&d.ui.accessibility_json(), "voice-profile-name"),
        Some("Uncommitted name")
    );
    assert_eq!(d.speech(), before);
    d.press("voice-profile-delete");
    d.press("voice-profile-confirm");
    d.wait_for("voice-profile-edit-first");
    assert!(d.ui.find("voice-profile-edit-second").is_none());
    assert_eq!(
        d.speech().voice_profiles,
        vec![before.voice_profiles[0].clone()]
    );
}

#[test]
fn volume_draft_follows_explicit_selection_without_exporting_a_local_id_to_a_direct_voice() {
    let mut d = Desk::new();
    d.add_from_another_window("local-only");
    d.press("voice-tab-speech");
    d.replace("voice-volume", "0.37");
    run(d.handle.update::<SpeechSettings>(|s| s.enabled = false)).unwrap();
    d.press("voice-tab-profiles");
    d.press("voice-profile-use-local-only");
    d.wait_for("voice-profile-current-local-only");
    d.press("voice-tab-speech");
    let tree = d.ui.accessibility_json();
    assert_eq!(input(&tree, "voice-volume"), Some("0.37"));
    assert_eq!(input(&tree, "voice-voice"), Some("local-only"));
    d.press("voice-save-speech");
    d.until(|ui| {
        ui.accessibility_json()
            .to_string()
            .contains("Voice settings saved.")
    });
    let saved = d.speech();
    assert_eq!(saved.output_volume, 0.37);
    assert!(!saved.enabled);
    assert_eq!(saved.voice, "local-only");
    assert_eq!(saved.active_model, "en-gb");
    assert_eq!(saved.active_provider, "virtual-audio-studio");
    d.press("voice-direct");
    let tree = d.ui.accessibility_json();
    assert_eq!(input(&tree, "voice-voice"), Some(""));
    assert_eq!(input(&tree, "voice-model"), Some(""));
    d.replace("voice-provider", "openai-audio-speech:other");
    d.press("voice-tab-profiles");
    assert!(d.ui.find("voice-profile-route-pending").is_some());
    d.press("voice-tab-speech");
    d.press("voice-reset-route");
    d.until(|ui| input(&ui.accessibility_json(), "voice-voice") == Some("local-only"));
    assert_eq!(d.speech(), saved);
}

#[test]
fn model_edit_cannot_undo_the_deleted_primary_account_pin_after_returning_from_providers() {
    let mut d = Desk::new();
    for (instance, primary) in [("", false), ("work", true)] {
        run(d.handle.save_provider(ProviderEdit {
            id: "openai-audio-speech".into(),
            instance_id: instance.into(),
            label: if primary { "Work" } else { "Other" }.into(),
            model: "existing".into(),
            enabled: true,
            primary,
            ..Default::default()
        }))
        .unwrap();
    }
    run(d.handle.update::<SpeechSettings>(|speech| {
        speech.active_provider = "openai-audio-speech".into();
        speech.active_model = "existing".into();
        speech.voice = "narrator".into();
    }))
    .unwrap();
    d.press("voice-tab-speech");
    d.until(|ui| input(&ui.accessibility_json(), "voice-model") == Some("existing"));
    d.replace("voice-model", "my-draft");
    d.replace("voice-volume", "0.42");
    d.press("voice-providers");
    d.wait_for("provider-edit-openai-audio-speech:work");
    d.press("provider-edit-openai-audio-speech:work");
    d.press("provider-delete");
    d.press("provider-delete-confirm");
    d.until(|ui| ui.find("provider-editor").is_none() && ui.find("providers-loading").is_none());
    let pinned = d.speech();
    assert_eq!(pinned.active_provider, "openai-audio-speech:work");
    d.press("back");
    d.until(|ui| ui.find("voice-loading").is_none());
    d.press("voice-save-speech");
    d.until(|ui| {
        ui.accessibility_json()
            .to_string()
            .contains("saved voice choice changed")
    });
    let tree = d.ui.accessibility_json();
    assert_eq!(input(&tree, "voice-model"), Some("my-draft"));
    assert_eq!(input(&tree, "voice-volume"), Some("0.42"));
    assert_eq!(d.speech(), pinned);
    d.press("voice-reset-route");
    d.until(|ui| {
        input(&ui.accessibility_json(), "voice-provider") == Some("openai-audio-speech:work")
    });
    assert_eq!(
        input(&d.ui.accessibility_json(), "voice-model"),
        Some("existing")
    );
    d.press("voice-save-speech");
    d.until(|ui| {
        ui.accessibility_json()
            .to_string()
            .contains("Voice settings saved.")
    });
    assert_eq!(
        d.speech(),
        SpeechSettings {
            output_volume: 0.42,
            ..pinned
        }
    );
}

#[test]
fn virtual_pet_opens_the_named_profiles_flatten_rule_without_borrowing_nyan() {
    let mut d = Desk::new();
    run(d.handle.update::<SpeechSettings>(|s| {
        s.active_provider = "virtual-audio-studio".into();
        s.voice = "Pet".into();
        s.voice_profiles = vec![
            json!({"id":"pet-voice","baseVoice":"pet-voice","baseProvider":"piper","ust":{"enabled":true,"asterisks":"mute","tildeReplacement":"nyan"}}),
            json!({"id":"other","name":"Pet","ust":{"enabled":true,"asterisks":"flatten"}}),
        ];
    })).unwrap();
    d.wait_for("voice-profile-current-other");
    assert!(d.ui.find("voice-profile-current-pet-voice").is_none());
    d.press("voice-profile-edit-other");
    d.preview("Hello~ smiles");
    d.press("voice-profile-advanced");
    let tree = d.ui.accessibility_json();
    assert!(has(&tree, "voice-profile-asterisks-flatten", "selected"));
    assert!(has(&tree, "voice-profile-tilde-keep", "selected"));
}

#[test]
fn piper_base_voice_reopens_token_link_code_legacy_and_default_emoji_policies() {
    let mut d = Desk::new();
    run(d.handle.update::<SpeechSettings>(|s| {
        s.active_provider = "piper".into();
        s.voice = "pet-voice".into();
        s.voice_profiles = vec![json!({
            "id":"pet-voice", "baseVoice":"pet-voice", "baseProvider":"piper",
            "ust":{"enabled":true, "parentheses":"token", "preserveMarkdownLinks":"mute", "codeBlocks":"passThrough", "mode":"flatten"}
        })];
    })).unwrap();
    d.wait_for("voice-profile-current-pet-voice");
    d.press("voice-profile-edit-pet-voice");
    d.replace(
        "voice-profile-sample",
        "Hi (nods) [see](https://example.invalid) ```code``` \u{1f642}",
    );
    d.preview("Hi <|nods|> ```code```");
    d.press("voice-profile-advanced");
    let tree = d.ui.accessibility_json();
    for key in [
        "voice-profile-parentheses-token",
        "voice-profile-links-mute",
        "voice-profile-code-pass",
        "voice-profile-legacy-flatten",
    ] {
        assert!(has(&tree, key, "selected"), "wrong choice for {key}");
    }
    assert!(has(&tree, "voice-profile-emoji", "checked"));
}
