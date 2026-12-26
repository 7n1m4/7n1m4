// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{
    AudioDeviceSettings, ChatProviderSettings, ConsciousnessSettings, HearingSettings,
    LocalLlmSettings, SettingsSection,
};
use anima_runtime::downloads::{DownloadState, ModelId, ModelSnapshot};
use anima_runtime::engines::MANAGED_WHISPER_MODEL;
use anima_runtime::providers::ProviderEdit;
use anima_runtime::settings::local_inference::LOCAL_LLM_AVAILABLE;
use anima_runtime::{ProfilePaths, Runtime as Profile};
use rune::{Env, Key, KeyEvent, Mods, Runtime, rune_json::Value};
use rusqlite::Connection;
use serde_json::{Value as Json, json};

const SIZE: (f32, f32) = (960., 1600.);
const DT: f64 = 1. / 60.;
const PRIVATE: &str = "private-inference-extension";
const ORIGINAL: &str = if cfg!(windows) {
    "C:/models/a.gguf"
} else {
    "/models/a.gguf"
};
const REPLACEMENT: &str = if cfg!(windows) {
    "C:/models/b.gguf"
} else {
    "/models/b.gguf"
};
const LOCAL: &str = LocalLlmSettings::KEY;
const CHOICE: &str = ConsciousnessSettings::KEY;
const CHAT: &str = ChatProviderSettings::KEY;

fn options() -> Json {
    json!({
        "modelPath":ORIGINAL, "contextSize":8192, "temperature":0.7,
        "maxTokens":1024, "gpuLayers":12, "unknownLlm":"keep-llm",
        "extension":{"apiKey":PRIVATE}
    })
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

fn value(tree: &Value) -> Option<&str> {
    tree.get("value")
        .and_then(Value::as_str)
        .or_else(|| tree.get("children")?.as_array()?.iter().find_map(value))
}

fn field<'a>(tree: &'a Value, key: &str) -> &'a str {
    value(node(tree, key).unwrap_or_else(|| panic!("missing {key}"))).unwrap_or_default()
}

fn disabled(tree: &Value, key: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| {
            states
                .iter()
                .any(|state| state.as_str() == Some("disabled"))
        })
}

fn seed(db: &Connection, key: &str, row: Json) {
    db.execute(
        "insert or replace into settings (key, value, updated_at) values (?1, ?2, 0)",
        [key, &row.to_string()],
    )
    .unwrap();
}

struct Page {
    ui: Runtime<State>,
    db: Connection,
    workers: tokio::runtime::Runtime,
    _root: tempfile::TempDir,
}

impl Page {
    fn new(local: Json) -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let workers = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let profile = workers.block_on(async { Profile::open(paths.clone()).unwrap() });
        let handle = profile.handle();
        workers.block_on(handle.skip_onboarding()).unwrap();
        for id in ["prov-1", "prov-2", "ollama", "disabled"] {
            workers
                .block_on(handle.save_provider(ProviderEdit {
                    id: id.into(),
                    enabled: id != "disabled",
                    ..Default::default()
                }))
                .unwrap();
        }
        let db = Connection::open(paths.data.join("airi.sqlite")).unwrap();
        seed(&db, LOCAL, local);
        seed(
            &db,
            CHOICE,
            json!({
                "activeProvider":"prov-1", "activeModel":"model-1", "activeCustomModel":"custom-1",
                "unknownConscious":"keep-conscious", "private":{"token":PRIVATE}
            }),
        );
        seed(
            &db,
            CHAT,
            json!({"activeProvider":"prov-1", "activeModel":"model-1", "opaque":PRIVATE}),
        );
        seed(
            &db,
            AudioDeviceSettings::KEY,
            json!({
                "selectedInputDevice":"mic-1", "selectedOutputDevice":"spk-1", "inputEnabled":false
            }),
        );
        db.execute_batch(
            "create table changes (section text);
             create table blocked (section text primary key);
             create trigger log_insert after insert on settings
             begin insert into changes values (new.key); end;
             create trigger log_update after update on settings
             begin insert into changes values (new.key); end;
             create trigger reject_insert before insert on settings
             when new.key in (select section from blocked)
             begin select raise(abort, 'private-inference-extension'); end;
             create trigger reject_update before update on settings
             when new.key in (select section from blocked)
             begin select raise(abort, 'private-inference-extension'); end;",
        )
        .unwrap();
        let mut ui = test_app_with_runtime("settings", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        ui.frame(0.);
        let mut page = Self {
            ui,
            db,
            workers,
            _root: root,
        };
        page.press("settings-route-local-inference");
        page.wait_for("chat-choice-model");
        page
    }

    fn persisted(&self, key: &str, writes: i64) -> Json {
        let (count, row): (i64, String) = self.db.query_row(
            "select (select count(*) from changes where section = ?1), value from settings where key = ?1",
            [key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
        assert_eq!(count, writes, "writes to {key}");
        serde_json::from_str(&row).unwrap()
    }

    fn press(&mut self, key: &str) {
        self.ui.update(|_, tx| {
            tx.instant();
            tx.scroll_into_view(key);
        });
        self.ui.frame(DT);
        self.ui.click(key);
        self.ui.frame(DT);
    }

    fn wait_for(&mut self, key: &str) -> Value {
        self.until(key, |_| true)
    }

    fn until(&mut self, key: &str, ready: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            let tree = self.ui.accessibility_json();
            if node(&tree, key).is_some() && ready(&tree) {
                assert!(!tree.to_string().contains(PRIVATE));
                return tree;
            }
            assert!(Instant::now() < deadline, "missing {key}");
            std::thread::yield_now();
        }
    }

    fn replace(&mut self, key: &str, text: &str) {
        self.ui.update(|_, tx| {
            tx.instant();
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
        if text.is_empty() {
            self.ui.key(KeyEvent::from(Key::Backspace));
        } else {
            self.ui.paste(text);
        }
        self.ui.frame(DT);
        assert_eq!(field(&self.ui.accessibility_json(), key), text);
    }

    fn revisit_hearing(&mut self, route: Json) {
        self.press("settings-back");
        self.wait_for("settings-route-local-inference");
        seed(&self.db, HearingSettings::KEY, route);
        self.press("settings-route-local-inference");
        self.wait_for("chat-choice-model");
    }

    fn verified_whisper_receipt(&mut self, revision: u64) {
        self.ui.update(|state, _| {
            state.preview_model_snapshot(ModelSnapshot {
                id: ModelId::Whisper,
                revision,
                verified: true,
                state: DownloadState::Idle,
            });
        });
        self.ui.frame(DT);
    }

    fn invalid(&mut self, message: &str) {
        self.press("local-llm-save");
        let tree = self.wait_for("local-llm-validation");
        let alert = node(&tree, "local-llm-validation").unwrap();
        assert_eq!(alert.get("role").and_then(Value::as_str), Some("alert"));
        assert_eq!(alert.get("name").and_then(Value::as_str), Some(message));
        assert!(node(&tree, "local-llm-saved").is_none());
        self.persisted(LOCAL, 0);
    }
}

#[test]
fn held_use_cannot_adopt_a_replacement_whisper_or_overwrite_a_manual_choice() {
    let mut page = Page::new(options());
    let local = page._root.path().join(format!("{PRIVATE}.bin"));
    std::fs::write(&local, b"my file").unwrap();
    let hearing = json!({
        "activeProvider":"whisper-local:studio", "activeModel":"custom",
        "activeCustomModel":local, "unknown":"keep"
    });
    page.revisit_hearing(hearing.clone());
    page.verified_whisper_receipt(10_000);
    let key = "model-whisper-use";
    let available = page.wait_for(key);
    assert!(
        available
            .to_string()
            .contains("Moondream is a file download only.")
    );
    assert!(
        available
            .to_string()
            .contains("does not enable visual analysis or screen capture")
    );
    assert!(node(&available, "model-whisper-selected").is_none());
    assert_eq!(page.persisted(HearingSettings::KEY, 1), hearing);
    page.ui.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view(key);
    });
    page.ui.frame(DT);
    let (x, y) = page.ui.find(key).unwrap();
    page.ui.pointer_move(x, y);
    page.ui.pointer_down(x, y);
    page.ui.frame(DT);
    assert!(page.ui.pressing());
    page.verified_whisper_receipt(10_001);
    assert_eq!(page.ui.find(key), Some((x, y)));
    page.ui.pointer_up(x, y);
    page.ui.frame(DT);
    let released = page.ui.accessibility_json();
    assert!(node(&released, key).is_some());
    assert!(node(&released, "model-whisper-use-error").is_none());
    // A deliberate activation tries the real typed verification. The UI-only
    // receipt has no corresponding file or revision in this isolated runtime.
    page.press(key);
    let rejected = page.wait_for("model-whisper-use-error");
    assert!(
        rejected
            .to_string()
            .contains("listening model was not changed")
    );
    assert!(node(&rejected, "model-whisper-selected").is_none());
    assert_eq!(page.persisted(HearingSettings::KEY, 1), hearing);
    assert_eq!(std::fs::read(local).unwrap(), b"my file");
    assert_eq!(page.persisted(LOCAL, 0), options());
}

#[test]
fn saved_whisper_selection_is_not_proof_of_an_installed_file_or_an_engine() {
    let mut page = Page::new(options());
    let hearing = json!({"activeProvider":"whisper-local", "activeModel":MANAGED_WHISPER_MODEL});
    page.revisit_hearing(hearing.clone());
    let missing = page.wait_for("model-whisper-selected");
    assert!(
        missing
            .to_string()
            .contains("Hearing needs a verified file")
    );
    assert!(!missing.to_string().contains(MANAGED_WHISPER_MODEL));
    page.verified_whisper_receipt(10_000);
    let verified = page.wait_for("model-whisper-selected");
    assert!(
        verified
            .to_string()
            .contains("Downloaded Whisper selected for hearing.")
    );
    assert_eq!(
        verified
            .to_string()
            .contains("This build cannot transcribe with Whisper."),
        !cfg!(feature = "whisper-local")
    );
    assert!(node(&verified, "model-whisper-use").is_none());
    assert_eq!(page.persisted(HearingSettings::KEY, 1), hearing);
}

#[test]
fn gguf_save_trims_path_and_persists_numbers_without_switching_chat() {
    let mut page = Page::new(options());
    let tree = page.wait_for("local-llm-path");
    assert_eq!(field(&tree, "local-llm-path"), ORIGINAL);
    assert_eq!(field(&tree, "local-llm-gpu"), "12");
    assert_eq!(
        tree.to_string()
            .contains("Local inference is unavailable in this build."),
        !LOCAL_LLM_AVAILABLE
    );
    page.replace("local-llm-path", &format!("  {REPLACEMENT} "));
    page.replace("local-llm-context", "16384");
    page.replace("local-llm-temperature", "0.25");
    page.replace("local-llm-tokens", "2048");
    page.replace("local-llm-gpu", "0");
    assert_eq!(page.persisted(LOCAL, 0), options());
    page.press("local-llm-save");
    let saved = page.wait_for("local-llm-saved");
    assert!(saved.to_string().contains("Local model settings saved."));
    assert_eq!(field(&saved, "local-llm-path"), REPLACEMENT);
    assert_eq!(
        page.persisted(LOCAL, 1),
        json!({
            "modelPath":REPLACEMENT, "contextSize":16384, "temperature":0.25,
            "maxTokens":2048, "gpuLayers":0, "unknownLlm":"keep-llm",
            "extension":{"apiKey":PRIVATE}
        })
    );
    assert_eq!(page.persisted(CHAT, 0)["activeProvider"], "prov-1");
    assert_eq!(page.persisted(CHOICE, 0)["activeCustomModel"], "custom-1");
}

#[test]
fn clearing_two_then_all_numeric_fields_restores_the_loaded_values() {
    let mut page = Page::new(options());
    for (index, keys) in [
        &["local-llm-context", "local-llm-temperature"][..],
        &[
            "local-llm-context",
            "local-llm-temperature",
            "local-llm-tokens",
            "local-llm-gpu",
        ],
    ]
    .into_iter()
    .enumerate()
    {
        for key in keys {
            page.replace(key, "");
        }
        page.press("local-llm-save");
        let saved = page.wait_for("local-llm-saved");
        assert_eq!(page.persisted(LOCAL, index as i64 + 1), options());
        assert_eq!(field(&saved, "local-llm-context"), "8192");
        assert_eq!(field(&saved, "local-llm-temperature"), "0.7");
        assert_eq!(field(&saved, "local-llm-tokens"), "1024");
        assert_eq!(field(&saved, "local-llm-gpu"), "12");
    }
}

#[test]
fn invalid_context_blocks_default_profile_writes() {
    let mut page = Page::new(json!({}));
    page.replace("local-llm-context", "not-a-number");
    page.invalid("Context size must be an integer.");
    assert_eq!(page.persisted(LOCAL, 0), json!({}));
}

#[test]
fn invalid_numbers_never_write_and_can_be_corrected_in_place() {
    let mut page = Page::new(options());
    page.replace("local-llm-context", "eight-k");
    page.replace("local-llm-temperature", "not-a-number");
    page.invalid("Context size must be an integer.");
    page.replace("local-llm-context", "4096");
    for temperature in ["warm", "NaN", "1e999", "0.\n5"] {
        page.replace("local-llm-temperature", temperature);
        page.invalid("Temperature must be a number.");
    }
    page.replace("local-llm-temperature", "0.5");
    page.replace("local-llm-tokens", "2.5");
    page.invalid("Max tokens must be an integer.");
    page.replace("local-llm-tokens", "1024");
    page.replace("local-llm-gpu", "many");
    page.invalid("GPU layers must be an integer.");
    page.replace("local-llm-gpu", "-1");
    page.press("local-llm-save");
    let saved = page.wait_for("local-llm-saved");
    assert!(node(&saved, "local-llm-validation").is_none());
    let mut expected = options();
    expected["contextSize"] = json!(4096);
    expected["temperature"] = json!(0.5);
    expected["gpuLayers"] = json!(-1);
    assert_eq!(page.persisted(LOCAL, 1), expected);
}

#[test]
fn malformed_local_options_allow_retry_without_hiding_other_settings() {
    let mut page = Page::new(json!({"contextSize":"eight-k", "modelPath":PRIVATE}));
    let failed = page.wait_for("local-llm-load-error");
    assert!(
        failed
            .to_string()
            .contains("Could not load local model settings.")
    );
    assert!(node(&failed, "local-llm-path").is_none());
    assert_eq!(field(&failed, "chat-choice-provider"), "prov-1");
    assert_eq!(field(&failed, "chat-choice-model"), "model-1");
    page.persisted(LOCAL, 0);
    page.ui.update(|s, _| s.navigate(anima_app::Screen::Voice));
    page.ui.frame(DT);
    page.wait_for("voice-tab-listening");
    page.press("voice-tab-listening");
    page.until("voice-input", |tree| {
        node(tree, "voice-loading").is_none() && field(tree, "voice-input") == "mic-1"
    });
    page.ui
        .update(|s, _| s.navigate(anima_app::Screen::Settings));
    page.ui.frame(DT);
    page.press("settings-route-local-inference");
    page.wait_for("local-llm-load-error");
    page.replace("chat-choice-model", "draft");
    seed(&page.db, LOCAL, options());
    page.press("local-llm-retry");
    let repaired = page.wait_for("local-llm-path");
    assert_eq!(field(&repaired, "local-llm-context"), "8192");
    assert_eq!(field(&repaired, "chat-choice-model"), "draft");
    assert_eq!(page.persisted(CHAT, 0)["activeModel"], "model-1");
    assert_eq!(page.persisted(CHOICE, 0)["activeModel"], "model-1");
}

#[test]
fn explicit_chat_selection_trims_and_mirrors_models_without_extension_loss() {
    let mut page = Page::new(options());
    for (index, (provider, model, custom)) in [
        (" ollama ", " llama3 ", " my-llama "),
        (" prov-2 ", " model-2 ", " custom-2 "),
    ]
    .into_iter()
    .enumerate()
    {
        page.replace("chat-choice-provider", provider);
        page.replace("chat-choice-model", model);
        page.replace("chat-choice-custom", custom);
        page.persisted(CHAT, index as i64);
        page.persisted(CHOICE, index as i64);
        page.press("chat-choice-save");
        let saved = page.wait_for("chat-choice-saved");
        assert!(saved.to_string().contains("Chat selection saved."));
        assert_eq!(field(&saved, "chat-choice-custom"), custom.trim());
        assert_eq!(
            page.persisted(CHOICE, index as i64 + 1),
            json!({
                "activeProvider":provider.trim(), "activeModel":model.trim(),
                "activeCustomModel":custom.trim(), "unknownConscious":"keep-conscious",
                "private":{"token":PRIVATE}
            })
        );
        assert_eq!(
            page.persisted(CHAT, index as i64 + 1),
            json!({
                "activeProvider":provider.trim(), "activeModel":model.trim(), "opaque":PRIVATE
            })
        );
    }
    assert_eq!(page.persisted(LOCAL, 0), options());
}

#[test]
fn rejected_chat_choice_rolls_back_both_rows_and_restores_editing() {
    let mut page = Page::new(options());
    page.db
        .execute("insert into blocked values (?1)", [CHOICE])
        .unwrap();
    page.replace("chat-choice-model", "model-2");
    page.press("chat-choice-save");
    let failed = page.wait_for("chat-choice-save-error");
    assert!(
        failed
            .to_string()
            .contains("Could not save the chat selection.")
    );
    assert_eq!(field(&failed, "chat-choice-model"), "model-2");
    assert_eq!(page.persisted(CHAT, 0)["activeModel"], "model-1");
    assert_eq!(page.persisted(CHOICE, 0)["activeModel"], "model-1");
    page.db.execute("delete from blocked", []).unwrap();
    page.replace("chat-choice-model", "corrected");
    page.press("chat-choice-save");
    page.wait_for("chat-choice-saved");
    assert_eq!(page.persisted(CHAT, 1)["activeModel"], "corrected");
    assert_eq!(page.persisted(CHOICE, 1)["activeModel"], "corrected");
}

#[test]
fn local_save_failure_is_visible_and_retry_keeps_the_original_draft() {
    let mut page = Page::new(options());
    for path in ["relative.gguf", "/models/file.txt", "/models/\na.gguf"] {
        page.replace("local-llm-path", path);
        page.invalid("Enter an absolute path to a local .gguf file, or clear the path.");
    }
    page.db
        .execute("insert into blocked values (?1)", [LOCAL])
        .unwrap();
    page.replace("local-llm-path", REPLACEMENT);
    page.press("local-llm-save");
    let failed = page.wait_for("local-llm-save-error");
    assert!(failed.to_string().contains("Settings could not be saved."));
    assert!(node(&failed, "local-llm-saved").is_none());
    assert_eq!(field(&failed, "local-llm-path"), REPLACEMENT);
    assert_eq!(page.persisted(LOCAL, 0), options());
    page.press("settings-back");
    page.wait_for("settings-route-local-inference");
    page.ui.request_quit(rune::QuitReason::User);
    let recovered = page.wait_for("local-llm-save-error");
    assert!(page.ui.state.runtime_handle().is_some());
    assert_eq!(field(&recovered, "local-llm-path"), REPLACEMENT);
    assert!(node(&recovered, "app-notice").is_none());
    page.db.execute("delete from blocked", []).unwrap();
    page.press("local-llm-save");
    let saved = page.wait_for("local-llm-saved");
    assert!(node(&saved, "local-llm-save-error").is_none());
    assert!(node(&saved, "local-llm-reload").is_none());
    assert_eq!(page.persisted(LOCAL, 1)["modelPath"], REPLACEMENT);
}

#[test]
fn hidden_chat_success_preserves_a_rejected_model_draft_until_retry() {
    recover_after_chat_save(false);
}

#[test]
fn quitting_during_a_chat_write_recovers_the_rejection_without_a_stale_success() {
    recover_after_chat_save(true);
}

fn recover_after_chat_save(quit_while_pending: bool) {
    let mut page = Page::new(options());
    page.db
        .execute("insert into blocked values (?1)", [LOCAL])
        .unwrap();
    page.replace("local-llm-path", REPLACEMENT);
    page.press("local-llm-save");
    page.wait_for("local-llm-save-error");
    page.replace("local-llm-context", "4096");
    page.replace("chat-choice-model", "next-model");
    page.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    page.press("chat-choice-save");
    page.press("settings-back");
    let hub = page.wait_for("settings-route-local-inference");
    assert!(
        node(&hub, "app-notice")
            .unwrap()
            .to_string()
            .contains("Saving another section")
    );
    if !quit_while_pending {
        page.db.execute_batch("COMMIT").unwrap();
        // A committed SQLite row alone would not prove the hidden receipt was consumed.
        let settled = page.until("app-notice", |tree| {
            node(tree, "app-notice")
                .unwrap()
                .to_string()
                .contains("Open Local inference to retry")
        });
        assert!(node(&settled, "settings-route-local-inference").is_some());
    }
    page.ui.request_quit(rune::QuitReason::User);
    if quit_while_pending {
        let pending = page.wait_for("local-llm-save-error");
        assert!(disabled(&pending, "local-llm-save"));
        page.db.execute_batch("COMMIT").unwrap();
    }
    let recovered = page.until("chat-choice-model", |tree| {
        !disabled(tree, "local-llm-save")
    });
    assert!(page.ui.state.runtime_handle().is_some());
    assert!(node(&recovered, "app-notice").is_none());
    assert!(node(&recovered, "chat-choice-saved").is_none());
    assert!(node(&recovered, "local-llm-save-error").is_some());
    assert_eq!(field(&recovered, "chat-choice-model"), "next-model");
    assert_eq!(field(&recovered, "local-llm-path"), REPLACEMENT);
    assert_eq!(field(&recovered, "local-llm-context"), "4096");
    assert_eq!(page.persisted(LOCAL, 0), options());
    assert_eq!(page.persisted(CHAT, 1)["activeModel"], "next-model");
    assert_eq!(page.persisted(CHOICE, 1)["activeModel"], "next-model");
    page.db.execute("delete from blocked", []).unwrap();
    page.press("local-llm-save");
    let saved = page.wait_for("local-llm-saved");
    assert!(node(&saved, "local-llm-save-error").is_none());
    let row = page.persisted(LOCAL, 1);
    assert_eq!(row["contextSize"], 4096);
    assert_eq!(row["modelPath"], REPLACEMENT);
}

#[test]
fn failed_refresh_keeps_the_rejected_chat_draft_until_explicit_discard() {
    let mut page = Page::new(options());
    page.replace("chat-choice-model", "my-draft");
    let damaged = json!({"activeProvider":false, "activeModel":PRIVATE});
    seed(&page.db, CHAT, damaged.clone());
    page.press("chat-choice-save");
    let failed = page.wait_for("chat-choice-load-error");
    assert!(disabled(&failed, "chat-choice-save"));
    assert_eq!(field(&failed, "chat-choice-model"), "my-draft");
    page.press("settings-back");
    page.wait_for("settings-route-local-inference");
    page.ui.request_quit(rune::QuitReason::User);
    let recovered = page.wait_for("chat-choice-reload");
    assert_eq!(field(&recovered, "chat-choice-model"), "my-draft");
    assert!(node(&recovered, "chat-choice-retry").is_some());
    page.press("chat-choice-reload");
    let discarded = page.wait_for("chat-choice-load-error");
    assert!(node(&discarded, "chat-choice-model").is_none());
    assert!(node(&discarded, "chat-choice-reload").is_none());
    assert_eq!(page.persisted(CHAT, 1), damaged);
    assert_eq!(page.persisted(CHOICE, 0)["activeModel"], "model-1");
    seed(
        &page.db,
        CHAT,
        json!({"activeProvider":"prov-1", "activeModel":"repaired"}),
    );
    page.press("chat-choice-retry");
    let repaired = page.wait_for("chat-choice-model");
    assert_eq!(field(&repaired, "chat-choice-model"), "repaired");
    assert_eq!(page.persisted(CHAT, 2)["activeModel"], "repaired");
}

#[test]
fn chat_requires_a_saved_enabled_account_and_rejects_a_replaced_primary() {
    let mut page = Page::new(options());
    for account in ["unknown", "disabled", "ollama:missing"] {
        page.replace("chat-choice-provider", account);
        page.replace("chat-choice-model", "explicit-model");
        page.press("chat-choice-save");
        page.wait_for("chat-choice-save-error");
        page.persisted(CHAT, 0);
        page.persisted(CHOICE, 0);
    }
    page.replace("chat-choice-provider", "ollama");
    page.replace("chat-choice-model", "before-change");
    let handle = page.ui.state.runtime_handle().unwrap();
    page.workers
        .block_on(handle.save_provider(ProviderEdit {
            id: "ollama".into(),
            instance_id: "work".into(),
            primary: true,
            enabled: true,
            ..Default::default()
        }))
        .unwrap();
    let stale = page.wait_for("chat-choice-stale");
    assert_eq!(field(&stale, "chat-choice-provider"), "ollama");
    assert_eq!(field(&stale, "chat-choice-model"), "before-change");
    page.press("chat-choice-save");
    page.persisted(CHAT, 0);
    page.press("chat-choice-reload");
    let fresh = page.wait_for("chat-choice-provider");
    assert_eq!(field(&fresh, "chat-choice-custom"), "custom-1");
    page.replace("chat-choice-provider", "ollama");
    let changed = page.ui.accessibility_json();
    assert_eq!(field(&changed, "chat-choice-custom"), "");
    assert_eq!(field(&changed, "chat-choice-model"), "");
    page.replace("chat-choice-model", "local-model");
    page.press("chat-choice-save");
    page.wait_for("chat-choice-saved");
    assert_eq!(page.persisted(CHAT, 1)["activeProvider"], "ollama:work");
    assert_eq!(page.persisted(CHOICE, 1)["activeProvider"], "ollama:work");
    assert_eq!(page.persisted(CHOICE, 1)["activeCustomModel"], "");
}
