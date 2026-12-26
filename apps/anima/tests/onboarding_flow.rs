// SPDX-License-Identifier: MIT
//! Real setup controls against a disposable profile, including blocked and rejected writes.
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app_with_runtime};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value as Node;
use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime as Ui};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const DT: f64 = 1.0 / 60.0;
const SIZE: (f32, f32) = (960., 800.);
const SETUP: &str = "settings/onboarding";
const PROFILE: &str = "settings/user-profile";
const DRAFT: &str = "onboarding/v3-draft";

fn node<'a>(tree: &'a Node, key: &str) -> Option<&'a Node> {
    if tree.get("key").and_then(Node::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn state(tree: &Node, key: &str, expected: &str) -> bool {
    node(tree, key)
        .unwrap()
        .get("states")
        .and_then(Node::as_array)
        .is_some_and(|states| states.iter().any(|state| state.as_str() == Some(expected)))
}

struct Wizard {
    ui: Ui<State>,
    db: Connection,
    _directory: tempfile::TempDir,
}

impl Wizard {
    fn open(size: (f32, f32), draft: Value) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        std::fs::create_dir_all(&paths.data).unwrap();
        let file = paths.data.join("airi.sqlite");
        let settings = SettingsRepo::new(Database::open(&file).unwrap());
        settings
            .set(SETUP, &json!({"onboarding/v3-draft": draft}))
            .unwrap();
        settings
            .set(
                PROFILE,
                &json!({
                    "name":"Pia", "description":"Saved biography", "prompt":"Saved prompt",
                    "voiceProfileId":"voice-42", "futureSetting":27
                }),
            )
            .unwrap();
        drop(settings);
        let db = Connection::open(file).unwrap();
        db.execute_batch(
            "CREATE TABLE setup_writes (value TEXT NOT NULL);
             CREATE TRIGGER setup_insert AFTER INSERT ON settings WHEN NEW.key='settings/onboarding'
             BEGIN INSERT INTO setup_writes VALUES (NEW.value); END;
             CREATE TRIGGER setup_update AFTER UPDATE ON settings WHEN NEW.key='settings/onboarding'
             BEGIN INSERT INTO setup_writes VALUES (NEW.value); END;",
        )
        .unwrap();
        let runtime = Runtime::open(paths).unwrap();
        let ui = test_app_with_runtime("onboarding", size, runtime)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.));
        let mut wizard = Self {
            ui,
            db,
            _directory: directory,
        };
        wizard.wait("setup-all-steps");
        wizard
    }

    fn wait(&mut self, key: &str) {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            if self.ui.find(key).is_some() {
                return;
            }
            assert!(Instant::now() < until, "setup did not reach {key}");
            std::thread::yield_now();
        }
    }

    fn element(&self, key: &str) -> ElementInfo {
        self.ui
            .elements()
            .into_iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
    }

    fn reveal(&mut self, key: &str) {
        self.ui.update(|_, tx| tx.scroll_into_view(key));
        self.ui.frame(DT);
    }

    fn press(&mut self, key: &str) {
        self.reveal(key);
        self.ui.click(key);
        self.ui.frame(DT);
    }

    fn key(&mut self, key: Key) {
        self.ui.key(KeyEvent::from(key));
        self.ui.frame(DT);
    }

    fn replace(&mut self, key: &str, value: &str) {
        self.press(key);
        self.ui.key(KeyEvent {
            key: Key::Command('a'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                ..Mods::default()
            },
        });
        self.key(Key::Backspace);
        if !value.is_empty() {
            self.key(Key::Text(value.into()));
        }
    }

    fn jump(&mut self, step: &str) {
        self.press("setup-all-steps");
        self.press(&format!("setup-jump-{step}"));
        self.wait(&format!("setup-step-{step}"));
        self.wait(if step == "finale" {
            "setup-launch"
        } else {
            "setup-next"
        });
        assert!(self.ui.find("setup-picker").is_none());
    }

    fn section(&self, key: &str) -> Value {
        let text: String = self
            .db
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn count(&self, sql: &str) -> usize {
        self.db.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn saved_step(&mut self, step: &str, writes: usize) {
        self.wait(&format!("setup-step-{step}"));
        self.wait(if step == "finale" {
            "setup-launch"
        } else {
            "setup-next"
        });
        assert_eq!(self.section(SETUP)[DRAFT]["currentStep"], step);
        assert_eq!(self.count("SELECT count(*) FROM setup_writes"), writes);
    }

    fn single_card(&self) -> Value {
        assert_eq!(self.count("SELECT count(*) FROM cards"), 1);
        let (id, text): (String, String) = self
            .db
            .query_row("SELECT id, document FROM cards", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(self.section("settings/cards")["activeCardId"], id);
        serde_json::from_str(&text).unwrap()
    }

    fn block_action(&mut self, action: &str, status: &str) {
        self.db.execute_batch("BEGIN IMMEDIATE").unwrap();
        self.press(action);
        self.wait("setup-saving");
        assert!(self.ui.accessibility_json().to_string().contains(status));
        for key in [
            "setup-skip",
            "setup-launch",
            "setup-next",
            "setup-back",
            "setup-all-steps",
            "setup-next-step",
            "setup-previous-step",
        ] {
            assert!(self.ui.find(key).is_none(), "{key} still accepts input");
        }
        self.key(Key::Enter);
        self.key(Key::BrowserBack);
        assert!(self.ui.find("setup-saving").is_some());
        assert!(self.ui.find("stage-chat").is_none());
        assert_eq!(self.count("SELECT count(*) FROM setup_writes"), 0);
        assert_eq!(self.count("SELECT count(*) FROM cards"), 0);
        self.db.execute_batch("COMMIT").unwrap();
    }
}

#[test]
fn keyboard_continue_back_and_stepper_actions_save_each_real_destination_once() {
    let mut w = Wizard::open(SIZE, json!({"currentStep":"welcome"}));
    assert!(w.ui.find("setup-back").is_none());
    assert!(w.ui.find("setup-previous-step").is_none());
    assert!(w.ui.find("setup-near-profile").is_some());
    assert!(w.ui.find("setup-near-vessel").is_none());
    w.ui.update(|_, tx| {
        tx.scroll_into_view("setup-next");
        tx.focus("setup-next", true);
    });
    w.ui.frame(DT);
    assert!(w.element("setup-next").focused);
    assert!(w.ui.find("setup-saving").is_none());
    assert_eq!(w.count("SELECT count(*) FROM setup_writes"), 0);
    w.key(Key::Enter);
    w.saved_step("triage", 1);
    assert!(
        w.ui.accessibility_json()
            .to_string()
            .contains("Step 2 of 15 · This device")
    );
    w.press("setup-back");
    w.saved_step("welcome", 2);
    w.press("setup-near-appearance");
    w.saved_step("appearance", 3);
    w.press("setup-near-welcome");
    w.saved_step("welcome", 4);
    w.press("setup-next-step");
    w.saved_step("triage", 5);
    w.press("setup-near-experience");
    w.saved_step("experience", 6);
    assert!(w.ui.find("setup-near-welcome").is_none());
    assert!(w.ui.find("setup-near-consciousness").is_none());
    for id in ["triage", "appearance", "experience", "profile", "vessel"] {
        assert!(w.ui.find(&format!("setup-near-{id}")).is_some());
    }
    w.press("setup-previous-step");
    w.saved_step("appearance", 7);
    w.jump("profile");
    w.saved_step("profile", 8);
    w.jump("finale");
    w.saved_step("finale", 9);
    assert!(w.ui.find("setup-next-step").is_none());
    assert!(w.ui.find("setup-near-welcome").is_none());
    w.press("setup-previous-step");
    w.saved_step("memory", 10);
    w.press("setup-near-finale");
    w.saved_step("finale", 11);
    w.press("setup-near-thinking");
    w.saved_step("thinking", 12);
    w.jump("welcome");
    w.saved_step("welcome", 13);
    for writes in [14, 16] {
        assert!(w.ui.find("setup-back").is_none());
        w.press("setup-next");
        w.saved_step("triage", writes);
        w.press("setup-back");
        w.saved_step("welcome", writes + 1);
    }
}

#[test]
fn quick_start_rejoins_its_pruned_path_after_an_explicit_editor_and_keyboard_back() {
    let mut w = Wizard::open(SIZE, json!({"modules":{"speech":false, "thinking":false}}));
    w.press("setup-quick-start");
    w.saved_step("consciousness", 1);
    assert!(
        w.ui.accessibility_json()
            .to_string()
            .contains("Step 2 of 4 · Reasoning engine")
    );
    for id in ["welcome", "consciousness", "persona", "finale"] {
        assert!(w.ui.find(&format!("setup-near-{id}")).is_some());
    }
    assert!(w.ui.find("setup-near-vessel").is_none());
    w.press("setup-all-steps");
    assert!(w.ui.find("setup-jump-speech").is_none());
    assert!(w.ui.find("setup-jump-thinking").is_none());
    w.key(Key::Escape);
    w.saved_step("consciousness", 1);
    w.jump("hearing");
    w.saved_step("hearing", 2);
    assert!(
        w.ui.accessibility_json()
            .to_string()
            .contains("Step 4 of 5 · Hearing")
    );
    w.press("setup-next");
    w.saved_step("finale", 3);
    assert!(
        w.ui.accessibility_json()
            .to_string()
            .contains("Step 4 of 4 · Ready for the stage")
    );
    w.key(Key::BrowserBack);
    w.saved_step("persona", 4);
    w.press("setup-back");
    w.saved_step("consciousness", 5);
    w.press("setup-llm-model");
    let focused = w.ui.accessibility_json();
    assert!(state(
        node(&focused, "setup-llm-model").unwrap(),
        "input",
        "focused"
    ));
    w.key(Key::Escape);
    let blurred = w.ui.accessibility_json();
    assert!(!state(
        node(&blurred, "setup-llm-model").unwrap(),
        "input",
        "focused"
    ));
    w.saved_step("consciousness", 5);
    w.key(Key::Escape);
    w.saved_step("welcome", 6);
    w.press("setup-guided");
    w.saved_step("triage", 7);
    assert_eq!(w.section(SETUP)[DRAFT]["quickStart"], false);
    assert!(
        w.ui.accessibility_json()
            .to_string()
            .contains("Step 2 of 13 · This device")
    );
}

#[test]
fn narrow_scrolling_reaches_the_last_switch_and_resets_for_the_next_page() {
    let mut w = Wizard::open((340., 600.), json!({"currentStep":"experience"}));
    w.ui.set_safe_area([30., 12., 22., 12.]);
    w.ui.set_keyboard_inset(140.);
    w.ui.frame(DT);
    let [x, y, width, height] = w.element("setup-scroll").rect;
    assert!(x >= 12. && x + width <= 328. && y >= 30. && y + height <= 460.);
    for key in [
        "setup-progress",
        "setup-subtitle",
        "setup-near-triage",
        "setup-near-vessel",
    ] {
        let item = w.element(key);
        assert!(item.visible[2] > 0. && item.visible[3] > 0., "{key}");
        assert!(
            (item.rect[2] - item.visible[2]).abs() < 0.5,
            "{key} clipped"
        );
    }
    assert_eq!(w.element("setup-module-tools").visible[3], 0.);
    w.reveal("setup-module-tools");
    let tools = w.element("setup-module-tools");
    assert!(tools.visible[2] >= 48. && tools.visible[3] >= 47.5);
    w.ui.click("setup-module-tools");
    w.press("setup-next");
    w.saved_step("profile", 1);
    assert_eq!(w.section(SETUP)[DRAFT]["modules"]["tools"], true);
    let progress = w.element("setup-progress");
    assert!(progress.visible[3] > 0. && (progress.rect[1] - y).abs() < 1.);
    assert!(
        w.ui.accessibility_json()
            .to_string()
            .contains("Step 5 of 16 · Your profile")
    );
    w.press("setup-all-steps");
    w.reveal("setup-jump-finale");
    assert!(w.element("setup-jump-finale").visible[3] >= 47.5);
    w.ui.click("setup-jump-finale");
    w.saved_step("finale", 2);
    assert!(w.element("setup-progress").visible[3] > 0.);
    w.ui.set_viewport((448., 600.), 1.);
    w.ui.set_safe_area([30., 12., 22., 12.]);
    w.ui.set_keyboard_inset(0.);
    w.ui.frame(DT);
    let [x, _, width, _] = w.element("setup-panel").rect;
    assert!((width - 400.).abs() < 0.5 && (x - 24.).abs() < 0.5);
    w.reveal("setup-launch");
    assert!(w.element("setup-launch").visible[3] >= 47.5);
}

#[test]
fn rejected_continue_keeps_profile_edits_for_one_retry_and_back_applies_a_deliberate_clear() {
    let mut w = Wizard::open(SIZE, json!({"currentStep":"profile", "userName":"seed"}));
    let panel = w.element("setup-panel");
    assert!((panel.rect[2] - 720.).abs() < 0.5);
    assert!((panel.rect[0] * 2. + panel.rect[2] - SIZE.0).abs() < 0.5);
    let initial = w.ui.accessibility_json();
    assert!(initial.to_string().contains("Who are you?"));
    let input = node(node(&initial, "setup-user-name").unwrap(), "input").unwrap();
    assert_eq!(input.get("value").and_then(Node::as_str), Some("seed"));
    w.replace("setup-user-name", "typed-value");
    w.replace("setup-user-prompt", "changed");
    w.replace("setup-user-prompt", "");
    w.db.execute_batch(
        "CREATE TRIGGER ignore_step BEFORE INSERT ON settings WHEN NEW.key='settings/onboarding'
         BEGIN SELECT RAISE(IGNORE); END;
         CREATE TRIGGER ignore_step_update BEFORE UPDATE ON settings WHEN NEW.key='settings/onboarding'
         BEGIN SELECT RAISE(IGNORE); END;"
    ).unwrap();
    w.press("setup-next");
    w.wait("setup-error");
    let failed = w.ui.accessibility_json().to_string();
    assert!(
        failed
            .contains("Could not save your setup. Your choices are still here. Please try again.")
    );
    assert!(failed.contains("typed-value"));
    assert!(w.ui.find("setup-step-profile").is_some());
    assert!(w.ui.find("setup-step-vessel").is_none());
    assert_eq!(w.section(SETUP)[DRAFT]["userName"], "seed");
    assert_eq!(w.section(SETUP)[DRAFT]["currentStep"], "profile");
    w.db.execute_batch("DROP TRIGGER ignore_step; DROP TRIGGER ignore_step_update;")
        .unwrap();
    w.block_action("setup-next", "Saving your choices…");
    w.saved_step("vessel", 1);
    let saved = w.section(SETUP);
    assert_eq!(saved[DRAFT]["userName"], "typed-value");
    assert_eq!(saved[DRAFT]["userPrompt"], "");
    w.press("setup-back");
    w.saved_step("profile", 2);
    assert!(
        w.ui.accessibility_json()
            .to_string()
            .contains("typed-value")
    );
    w.replace("setup-user-name", "");
    w.press("setup-back");
    w.saved_step("experience", 3);
    assert_eq!(w.section(SETUP)[DRAFT]["userName"], "");
    assert_eq!(w.section(PROFILE)["prompt"], "Saved prompt");
    w.jump("finale");
    w.press("setup-launch");
    w.wait("stage-chat");
    let user = w.section(PROFILE);
    assert_eq!(user["prompt"], "");
    assert_eq!(user["description"], "Saved biography");
    assert_eq!(user["voiceProfileId"], "voice-42");
}

#[test]
fn reselecting_a_displayed_default_overrides_a_saved_forward_strategy_only_at_launch() {
    let mut w = Wizard::open(SIZE, json!({"currentStep":"vision"}));
    let handle = w.ui.state.runtime_handle().unwrap();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(
            handle.update::<anima_core::settings::VisionSettings>(|settings| {
                settings.strategy = anima_core::settings::VisionStrategy::Forward;
            }),
        )
        .unwrap();
    assert!(w.section(SETUP)[DRAFT].get("visionStrategy").is_none());
    assert!(state(
        &w.ui.accessibility_json(),
        "setup-vision-direct",
        "checked"
    ));
    w.press("setup-vision-direct");
    assert!(state(
        &w.ui.accessibility_json(),
        "setup-vision-direct",
        "checked"
    ));
    assert!(state(
        &w.ui.accessibility_json(),
        "setup-vision-forward",
        "unchecked"
    ));
    w.jump("finale");
    assert_eq!(w.section(SETUP)[DRAFT]["visionStrategy"], "direct");
    assert_eq!(w.section("settings/vision")["strategy"], "forward");
    w.press("setup-launch");
    w.wait("stage-chat");
    assert_eq!(w.section("settings/vision")["strategy"], "direct");
}

#[test]
fn changing_a_preset_preserves_newer_unknown_preferences_and_their_nested_modules() {
    let mut w = Wizard::open(
        SIZE,
        json!({"currentStep":"experience", "future":"old", "modules":{"extension":{"value":"old"}}}),
    );
    let handle = w.ui.state.runtime_handle().unwrap();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(
            handle.update::<anima_core::settings::OnboardingSettings>(|settings| {
                settings.draft["future"] = json!("new");
                settings.draft["modules"]["extension"] = json!({"value":"new"});
                settings.draft["llmProvider"] = json!("changed-elsewhere");
            }),
        )
        .unwrap();
    w.press("setup-archetype-quiet");
    w.wait("setup-step-profile");
    let saved = w.section(SETUP);
    let draft = &saved[DRAFT];
    assert_eq!(draft["future"], "new");
    assert_eq!(draft["modules"]["extension"]["value"], "new");
    assert_eq!(draft["llmProvider"], "changed-elsewhere");
    assert_eq!(draft["experienceArchetype"], "quiet");
    assert_eq!(draft["vesselDisplayModelId"], "");
    w.press("setup-next");
    w.wait("setup-step-consciousness");
    assert!(w.ui.find("setup-near-vessel").is_none());
}

#[test]
fn skip_blocks_reentry_and_waits_for_the_durable_flag_without_creating_a_card() {
    let mut w = Wizard::open(SIZE, json!({"currentStep":"profile", "userName":"seed"}));
    w.replace("setup-user-name", "Nora");
    w.block_action("setup-skip", "Saving setup for later…");
    w.wait("stage-chat");
    let saved = w.section(SETUP);
    assert_eq!(saved["onboarding/v3-skipped"], true);
    assert_ne!(saved["onboarding/v3-completed"], true);
    assert_eq!(saved[DRAFT]["userName"], "Nora");
    assert_eq!(w.section(PROFILE)["name"], "Pia");
    assert_eq!(w.count("SELECT count(*) FROM setup_writes WHERE json_extract(value, '$.\"onboarding/v3-skipped\"')=1"), 1);
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    assert!(w.ui.find("setup-root").is_none());
}

#[test]
fn failed_skip_retains_the_saved_draft_and_allows_retry_without_leaking_store_errors() {
    let mut w = Wizard::open(SIZE, json!({"currentStep":"profile"}));
    w.replace("setup-user-name", "Momo");
    w.db.execute_batch(
        "CREATE TRIGGER reject_skip BEFORE INSERT ON settings WHEN NEW.key='settings/onboarding'
         AND json_extract(NEW.value, '$.\"onboarding/v3-skipped\"')=1
         BEGIN SELECT RAISE(ABORT,'fixture-private-detail'); END;
         CREATE TRIGGER reject_skip_update BEFORE UPDATE ON settings WHEN NEW.key='settings/onboarding'
         AND json_extract(NEW.value, '$.\"onboarding/v3-skipped\"')=1
         BEGIN SELECT RAISE(ABORT,'fixture-private-detail'); END;"
    ).unwrap();
    w.press("setup-skip");
    w.wait("setup-error");
    let failed = w.ui.accessibility_json().to_string();
    assert!(failed.contains("Could not save your setup choice. Please try again."));
    assert!(!failed.contains("fixture-private-detail"));
    assert!(w.ui.find("setup-skip").is_some());
    assert!(w.ui.find("setup-step-profile").is_some());
    assert!(w.ui.find("stage-chat").is_none());
    assert_ne!(w.section(SETUP)["onboarding/v3-skipped"], true);
    assert_eq!(w.section(SETUP)[DRAFT]["userName"], "Momo");
    w.db.execute_batch("DROP TRIGGER reject_skip; DROP TRIGGER reject_skip_update;")
        .unwrap();
    w.press("setup-skip");
    w.wait("stage-chat");
    assert_eq!(w.section(SETUP)["onboarding/v3-skipped"], true);
    assert_eq!(w.count("SELECT count(*) FROM setup_writes WHERE json_extract(value, '$.\"onboarding/v3-skipped\"')=1"), 1);
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
}

#[test]
fn launch_blocks_repeat_activation_until_one_named_card_is_committed() {
    let mut w = Wizard::open(
        SIZE,
        json!({"currentStep":"finale", "companionName":"Momo", "llmProvider":"", "llmModel":""}),
    );
    let review = w.ui.accessibility_json().to_string();
    assert!(review.contains("Meet Momo"));
    assert!(review.contains("with the starter model"));
    assert!(review.contains("Reasoning: Anima will choose a default provider"));
    assert!(
        review
            .contains("Hearing: transcription not tested. Your microphone stays off during setup.")
    );
    assert!(review.contains(
        "Speech: local Kokoro selected. Playback needs an installed model and an enabled voice."
    ));
    assert!(review.contains("Launch Anima Stage"));
    assert!(w.ui.find("setup-next").is_none());
    w.block_action("setup-launch", "Launching your companion…");
    w.wait("stage-chat");
    let saved = w.section(SETUP);
    assert_eq!(saved["onboarding/v3-completed"], true);
    assert_eq!(saved["onboarding/v3-skipped"], false);
    assert!(saved[DRAFT].get("llmProvider").is_none() && saved[DRAFT].get("llmModel").is_none());
    assert_eq!(w.count("SELECT count(*) FROM setup_writes WHERE json_extract(value, '$.\"onboarding/v3-completed\"')=1"), 1);
    let card = w.single_card();
    assert_eq!(card["spec"], "chara_card_v3");
    assert_eq!(card["data"]["name"], "Momo");
    assert_default_provider(&w, &card);
    assert!(w.ui.find("setup-root").is_none());
}

fn assert_default_provider(w: &Wizard, card: &Value) {
    let provider = if cfg!(target_os = "ios") {
        "apple-core-ai"
    } else {
        "openai"
    };
    let airi = &card["data"]["extensions"]["airi"];
    for selection in [&airi["generation"], &airi["modules"]["consciousness"]] {
        assert_eq!(selection["provider"], provider);
        assert_eq!(selection["model"], "default");
    }
    let chat = w.section("settings/chat-provider");
    assert_eq!(chat["activeProvider"], provider);
    assert_eq!(chat["activeModel"], "default");
}

#[test]
fn quick_launch_retries_an_ignored_insert_without_overwriting_the_existing_profile() {
    let mut w = Wizard::open(
        SIZE,
        json!({"llmProvider":"old-provider", "llmModel":"old-model", "companionName":"Momo"}),
    );
    let original = w.section(PROFILE);
    w.press("setup-quick-start");
    w.wait("setup-llm-provider");
    w.replace("setup-llm-provider", "");
    w.replace("setup-llm-model", "");
    for id in ["persona", "speech", "thinking", "finale"] {
        w.press("setup-next");
        w.wait(&format!("setup-step-{id}"));
    }
    let saved = w.section(SETUP);
    for key in [
        "userName",
        "userDescription",
        "userPrompt",
        "llmProvider",
        "llmModel",
    ] {
        assert!(saved[DRAFT].get(key).is_none(), "materialized {key}");
    }
    w.db.execute_batch(
        "CREATE TRIGGER ignore_card BEFORE INSERT ON cards BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    w.press("setup-launch");
    w.wait("setup-error");
    let error = w.ui.accessibility_json().to_string();
    assert!(error.contains("Could not create your companion. Please try again."));
    assert!(error.contains("Meet Momo"));
    assert!(w.ui.find("setup-step-finale").is_some());
    assert!(w.ui.find("setup-launch").is_some());
    assert!(w.ui.find("stage-chat").is_none());
    assert_eq!(w.section(PROFILE), original);
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    assert_ne!(w.section(SETUP)["onboarding/v3-completed"], true);
    w.db.execute_batch("DROP TRIGGER ignore_card").unwrap();
    w.press("setup-launch");
    w.wait("stage-chat");
    assert_eq!(w.section(PROFILE), original);
    assert_eq!(w.section(SETUP)["onboarding/v3-completed"], true);
    let card = w.single_card();
    assert_eq!(card["data"]["name"], "Momo");
    assert!(
        card["data"]["first_mes"]
            .as_str()
            .unwrap()
            .starts_with("Good morning, Pia!")
    );
    assert_default_provider(&w, &card);
}
