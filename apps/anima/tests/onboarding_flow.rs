// SPDX-License-Identifier: MIT
//! Real setup controls against a disposable profile, including blocked and rejected writes.
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app_with_runtime};
use anima_runtime::{
    ProfilePaths, Runtime,
    downloads::{DownloadError, DownloadState, ModelId, ModelSnapshot},
    engines::MANAGED_WHISPER_MODEL,
};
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
        if action != "setup-skip" {
            let label = if action == "setup-launch" {
                "Launching…"
            } else {
                "Continue"
            };
            let busy = self.ui.accessibility_json();
            let button = node(&busy, "setup-pending-action").unwrap();
            assert_eq!(button.get("name").and_then(Node::as_str), Some(label));
            assert!(state(&busy, "setup-pending-action", "disabled"));
            assert!(!self.element("setup-pending-action").focusable);
            self.press("setup-pending-action");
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
    let review = w.ui.accessibility_json();
    assert!(
        node(&review, "setup-greeting-text")
            .unwrap()
            .to_string()
            .contains("Good morning, there!")
    );
    w.press("setup-launch");
    w.wait("stage-chat");
    assert!(
        w.single_card()["data"]["first_mes"]
            .as_str()
            .unwrap()
            .starts_with("Good morning, there!")
    );
    let user = w.section(PROFILE);
    assert_eq!(user["name"], "Pia");
    assert_eq!(user["prompt"], "");
    assert_eq!(user["description"], "Saved biography");
    assert_eq!(user["voiceProfileId"], "voice-42");
}

#[test]
fn multiline_profile_edits_keep_line_breaks_and_scroll_without_submitting() {
    let mut w = Wizard::open(
        (390., 690.),
        json!({"currentStep":"profile", "userDescription":"multi"}),
    );
    let original = w.ui.accessibility_json();
    let bio = node(&original, "setup-user-bio").unwrap();
    let editor = node(bio, "input").unwrap();
    assert_eq!(editor.get("value").and_then(Node::as_str), Some("multi"));
    for field in ["description", "placeholder"] {
        assert!(
            editor
                .get(field)
                .and_then(Node::as_str)
                .is_none_or(str::is_empty)
        );
    }
    let height = w.element("setup-user-bio").rect[3];
    assert!(
        (height - 84.).abs() < 1.,
        "three lines and editor padding: {height}"
    );
    assert!((w.element("setup-user-prompt").rect[3] - 64.).abs() < 1.);
    w.replace("setup-user-bio", "multi");
    for line in ["second", "third", "fourth"] {
        w.key(Key::Enter);
        w.key(Key::Text(line.into()));
    }
    assert_eq!(w.element("setup-user-bio").rect[3], height);
    assert_eq!(w.count("SELECT count(*) FROM setup_writes"), 0);
    w.replace("setup-user-prompt", "first\nnext");
    w.press("setup-next");
    w.saved_step("vessel", 1);
    let draft = w.section(SETUP);
    assert_eq!(
        draft[DRAFT]["userDescription"],
        "multi\nsecond\nthird\nfourth"
    );
    assert_eq!(draft[DRAFT]["userPrompt"], "first\nnext");
    assert_eq!(w.section(PROFILE)["description"], "Saved biography");
    w.press("setup-back");
    w.saved_step("profile", 2);
    let profile = w.ui.accessibility_json();
    assert!(
        node(&profile, "setup-user-bio")
            .unwrap()
            .to_string()
            .contains("fourth")
    );
}

#[test]
fn every_starter_keeps_its_reviewed_opening_when_the_user_name_is_blank() {
    for (id, expected) in [
        ("default", "Good morning, there!"),
        ("aria", "Monitoring signal drift"),
        ("lupin", "All is secure, there."),
    ] {
        let mut w = Wizard::open(
            SIZE,
            json!({"currentStep":"finale", "personaCardId":id, "userName":""}),
        );
        let review = w.ui.accessibility_json();
        let preview = node(&review, "setup-greeting-text").unwrap();
        let opening = ["name", "value"]
            .into_iter()
            .filter_map(|field| preview.get(field).and_then(Node::as_str))
            .find(|text| text.contains(expected))
            .unwrap_or_else(|| panic!("wrong opening for {id}"));
        assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
        w.press("setup-launch");
        w.wait("stage-chat");
        let card = w.single_card();
        assert_eq!(card["data"]["first_mes"], opening);
        assert_eq!(w.section(PROFILE)["name"], "Pia");
    }
}

#[test]
fn greeting_card_belongs_to_the_chosen_starter_not_the_profile_heading() {
    let mut w = Wizard::open(SIZE, json!({"currentStep":"profile"}));
    let profile = w.ui.accessibility_json();
    assert!(
        node(&profile, "setup-progress")
            .unwrap()
            .to_string()
            .contains("Your profile")
    );
    assert!(
        node(&profile, "setup-subtitle")
            .unwrap()
            .to_string()
            .contains("how to address you")
    );
    assert!(node(&profile, "setup-greeting").is_none());
    w.replace("setup-user-name", "User");
    w.jump("persona");
    for (step, horizontal, vertical) in [("persona", 0., 8.), ("finale", 24., 24.)] {
        if step == "finale" {
            w.jump(step);
        }
        let tree = w.ui.accessibility_json();
        let page = node(&tree, &format!("setup-step-{step}")).unwrap();
        let card = node(page, "setup-greeting").unwrap();
        assert!(
            node(card, "setup-greeting-title")
                .unwrap()
                .to_string()
                .contains("Opening dialogue preview")
        );
        assert!(
            node(card, "setup-greeting-text")
                .unwrap()
                .to_string()
                .contains("Good morning, Richy!")
        );
        let [x, y, width, height] = w.element("setup-greeting-frame").rect;
        let [cx, cy, cw, ch] = w.element("setup-greeting").rect;
        assert!((cx - x - horizontal).abs() < 1. && (x + width - cx - cw - horizontal).abs() < 1.);
        assert!((cy - y - vertical).abs() < 1. && (y + height - cy - ch - vertical).abs() < 1.);
    }
    w.press("setup-launch");
    w.wait("stage-chat");
    assert!(
        w.single_card()["data"]["first_mes"]
            .as_str()
            .unwrap()
            .starts_with("Good morning, Richy!")
    );
}

#[test]
fn expression_examples_explain_draft_saving_without_editing_or_continuing() {
    let mut w = Wizard::open((360., 660.), json!({"currentStep":"thinking"}));
    w.press("setup-asides");
    w.press("setup-next");
    w.saved_step("emotions", 1);
    let saved = w.section(SETUP);
    assert_eq!(saved[DRAFT]["subconsciousAsides"], false);
    assert!(saved[DRAFT].get("userName").is_none());
    let tree = w.ui.accessibility_json();
    let page = node(&tree, "setup-step-emotions").unwrap();
    let examples = node(page, "setup-expression-examples").unwrap();
    assert!(examples.to_string().contains("Expression examples"));
    assert!(examples.to_string().contains("not a live preview"));
    let note = node(page, "setup-expression-draft").unwrap().to_string();
    assert!(note.contains("saved in the setup draft as you change steps"));
    assert!(note.contains("examples do not change it"));
    for (key, label) in [
        ("setup-expression-surprised", "Surprised"),
        ("setup-expression-wink", "Playful Wink"),
    ] {
        assert!(node(examples, key).unwrap().to_string().contains(label));
        w.press(key);
        assert!(!w.element(key).focusable);
        assert!(w.ui.find("setup-step-emotions").is_some());
        assert!(w.ui.find("setup-saving").is_none());
    }
    assert_eq!(w.count("SELECT count(*) FROM setup_writes"), 1);
    assert_eq!(w.section(SETUP), saved);
}

#[test]
fn cloud_draft_requires_explicit_local_storage_before_continue_or_launch() {
    let mut w = Wizard::open(
        (390., 680.),
        json!({"currentStep":"welcome", "architecture":"cloud"}),
    );
    w.press("setup-guided");
    w.saved_step("triage", 1);
    let tree = w.ui.accessibility_json();
    let local = node(&tree, "setup-local").unwrap();
    assert_eq!(
        local.get("name").and_then(Node::as_str),
        Some("Use local storage")
    );
    assert!(state(&tree, "setup-local", "unchecked"));
    assert!(state(&tree, "setup-next", "disabled"));
    assert!(state(&tree, "setup-next-step", "disabled"));
    assert_eq!(
        node(&tree, "setup-next")
            .unwrap()
            .get("name")
            .and_then(Node::as_str),
        Some("Continue")
    );
    assert!(tree.to_string().contains("Cloud sync is unavailable"));
    w.press("setup-next");
    w.press("setup-next-step");
    assert!(w.ui.find("setup-saving").is_none());
    w.saved_step("triage", 1);
    w.jump("finale");
    let review = w.ui.accessibility_json();
    assert_eq!(
        node(&review, "setup-launch")
            .unwrap()
            .get("name")
            .and_then(Node::as_str),
        Some("Choose storage")
    );
    assert!(!review.to_string().contains("Launch Anima Stage"));
    assert!(node(&review, "setup-next").is_none());
    w.press("setup-launch");
    w.saved_step("triage", 3);
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    assert_eq!(w.section(SETUP)[DRAFT]["architecture"], "cloud");
    w.press("setup-local");
    let selected = w.ui.accessibility_json();
    assert!(state(&selected, "setup-local", "checked"));
    assert!(!state(&selected, "setup-next", "disabled"));
    assert_eq!(
        node(&selected, "setup-local")
            .unwrap()
            .get("name")
            .and_then(Node::as_str),
        Some("Local storage selected")
    );
    assert_eq!(
        node(&selected, "setup-next")
            .unwrap()
            .get("name")
            .and_then(Node::as_str),
        Some("Continue locally")
    );
    assert!(selected.to_string().contains("No account is required"));
    assert!(
        selected
            .to_string()
            .contains("stored in this device's local profile")
    );
    assert!(
        selected
            .to_string()
            .contains("Cloud providers can still receive what you send")
    );
    assert!(!selected.to_string().contains("Cloud sync is unavailable"));
    assert_eq!(w.section(SETUP)[DRAFT]["architecture"], "cloud");
    w.press("setup-next");
    w.saved_step("appearance", 4);
    assert_eq!(w.section(SETUP)[DRAFT]["architecture"], "local");
    w.press("setup-back");
    w.saved_step("triage", 5);
    assert!(state(&w.ui.accessibility_json(), "setup-local", "checked"));
    w.jump("finale");
    assert!(
        w.ui.accessibility_json()
            .to_string()
            .contains("Launch Anima Stage")
    );
}

#[test]
fn failed_setup_reentry_keeps_stale_fields_hidden_until_retry_reads_the_profile() {
    let mut w = Wizard::open(SIZE, json!({"currentStep":"profile", "userPrompt":""}));
    w.press("setup-skip");
    w.wait("stage-chat");
    w.press("stage-more");
    w.press("stage-settings");
    w.wait("settings-route-area-setup");
    let saved = w.section(SETUP);
    w.db.execute(
        "UPDATE settings SET value=?1 WHERE key=?2",
        [
            r#"{"onboarding/v3-completed":"invalid-private-value"}"#,
            SETUP,
        ],
    )
    .unwrap();
    w.press("settings-route-area-setup");
    w.wait("setup-profile-error");
    let failed = w.ui.accessibility_json();
    assert!(!failed.to_string().contains("invalid-private-value"));
    for key in [
        "setup-user-bio",
        "setup-next",
        "setup-skip",
        "setup-all-steps",
    ] {
        assert!(node(&failed, key).is_none(), "stale {key}");
    }
    w.db.execute(
        "UPDATE settings SET value=?1 WHERE key=?2",
        [saved.to_string().as_str(), SETUP],
    )
    .unwrap();
    w.db.execute(
        "UPDATE settings SET value=?1 WHERE key=?2",
        [
            r#"{"name":"Pia","description":"Latest biography","prompt":"Must not replace clear"}"#,
            PROFILE,
        ],
    )
    .unwrap();
    w.press("setup-retry-profile");
    w.wait("setup-user-bio");
    let refreshed = w.ui.accessibility_json();
    assert!(
        node(&refreshed, "setup-user-bio")
            .unwrap()
            .to_string()
            .contains("Latest biography")
    );
    assert!(!refreshed.to_string().contains("Must not replace clear"));
    assert_eq!(w.section(SETUP), saved);
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
}

#[test]
fn completed_setup_reviews_steps_without_rewriting_the_draft_or_relaunching() {
    let mut w = Wizard::open(
        SIZE,
        json!({"currentStep":"finale", "companionName":"Juno"}),
    );
    w.press("setup-launch");
    w.wait("stage-chat");
    let card = w.single_card();
    let before = w.section(SETUP);
    let writes = w.count("SELECT count(*) FROM setup_writes");
    w.press("stage-more");
    w.press("stage-settings");
    w.wait("settings-route-area-setup");
    w.press("settings-route-area-setup");
    w.wait("setup-step-finale");
    let review = w.ui.accessibility_json();
    assert!(review.to_string().contains("Starter: Juno"));
    assert!(review.to_string().contains("Read-only"));
    for key in ["setup-skip", "setup-launch", "setup-edit-persona"] {
        assert!(node(&review, key).is_none());
    }
    w.jump("experience");
    w.press("setup-module-hearing");
    assert!(state(
        &w.ui.accessibility_json(),
        "setup-module-hearing",
        "checked"
    ));
    assert!(!w.element("setup-module-hearing").focusable);
    w.jump("profile");
    let fields = w.ui.accessibility_json();
    let bio = node(&fields, "setup-user-bio").unwrap();
    assert!(bio.to_string().contains("Saved biography"));
    assert!(node(bio, "input").is_none());
    w.press("setup-close-review");
    w.wait("settings-search");
    assert_eq!(w.count("SELECT count(*) FROM setup_writes"), writes);
    assert_eq!(w.section(SETUP), before);
    assert_eq!(w.single_card(), card);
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
fn a_retired_image_primary_cannot_fall_through_to_its_compatible_default() {
    let mut w = Wizard::open(
        SIZE,
        json!({
            "currentStep":"vision", "modules":{"vision":true},
            "llmProvider":"custom:*", "visionProvider":"custom"
        }),
    );
    w.db.execute_batch(
        "INSERT INTO providers (id, kind, config, enabled, updated_at, instance_id, label, is_primary)
         VALUES ('custom', 'open-ai-compatible', '{}', 1, 10, '', '', 0),
                ('custom', 'google-gemini', '{}', 1, 11, 'private-account', 'private-name', 1);",
    )
    .unwrap();
    w.press("setup-capability-check");
    w.wait("setup-capability-result");
    let tree = w.ui.accessibility_json();
    let result = node(&tree, "setup-capability-result").unwrap().to_string();
    assert!(result.contains("Conversation: Enabled chat account"));
    assert!(result.contains("Image preference only: This provider is unavailable"));
    assert!(!result.contains("private-"));
    w.jump("finale");
    w.press("setup-launch");
    w.wait("setup-error");
    assert!(w.ui.find("setup-step-vision").is_some());
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    assert_eq!(w.section(SETUP)[DRAFT]["visionProvider"], "custom");
    w.replace("setup-vision-provider", "custom:*");
    w.jump("finale");
    w.press("setup-launch");
    w.wait("stage-chat");
    assert_eq!(w.section("settings/vision")["activeProvider"], "custom:*");
    assert_eq!(w.count("SELECT count(*) FROM providers WHERE is_primary = 1 AND instance_id = 'private-account'"), 1);
}

#[test]
fn dismissing_all_steps_drops_the_check_but_preserves_unsaved_vision_edits() {
    let mut w = Wizard::open(SIZE, json!({"currentStep":"vision"}));
    w.replace("setup-vision-provider", "edited-provider");
    w.press("setup-capability-check");
    w.wait("setup-capability-result");
    w.press("setup-all-steps");
    w.wait("setup-picker");
    w.key(Key::BrowserBack);
    w.wait("setup-vision-provider");
    assert!(w.ui.find("setup-capability-result").is_none());
    assert_eq!(w.count("SELECT count(*) FROM setup_writes"), 0);
    w.jump("finale");
    assert_eq!(w.section(SETUP)[DRAFT]["visionProvider"], "edited-provider");
}

#[test]
fn malformed_hidden_pitch_can_be_cleared_before_retrying_launch() {
    let mut w = Wizard::open(
        SIZE,
        json!({
            "currentStep":"finale", "ttsProvider":"kokoro-local",
            "ttsRate":1.2, "ttsPitch":"invalid-private-value"
        }),
    );
    w.press("setup-launch");
    w.wait("setup-error");
    assert!(w.ui.find("setup-step-speech").is_some());
    let error = w.ui.accessibility_json().to_string();
    assert!(error.contains("Choose Clear adjustments"));
    assert!(!error.contains("invalid-private-value"));
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    w.press("setup-tts-reset-adjustments");
    w.jump("finale");
    let saved = w.section(SETUP);
    assert!(saved[DRAFT].get("ttsRate").is_none());
    assert!(saved[DRAFT].get("ttsPitch").is_none());
    w.press("setup-launch");
    w.wait("stage-chat");
    assert_eq!(w.count("SELECT count(*) FROM cards"), 1);
}

#[test]
fn unavailable_local_setup_requires_a_choice_without_probing_or_replacing_the_draft() {
    let mut w = Wizard::open(
        SIZE,
        json!({
            "currentStep":"finale", "quickStart":true,
            "llmProvider":"webllm:work", "llmModel":"local-model", "userName":"Ada"
        }),
    );
    assert!(
        w.ui.accessibility_json()
            .to_string()
            .contains("on-device engine is unavailable")
    );
    w.press("setup-launch");
    w.wait("setup-error");
    assert!(w.ui.find("setup-step-consciousness").is_some());
    assert!(w.element("setup-test-connection").disabled);
    assert!(
        node(&w.ui.accessibility_json(), "setup-connection-status")
            .unwrap()
            .to_string()
            .contains("No connection will be made")
    );
    let saved = w.section(SETUP);
    assert_eq!(saved[DRAFT]["llmProvider"], "webllm:work");
    assert_eq!(saved[DRAFT]["llmModel"], "local-model");
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    w.press("setup-provider-ollama");
    w.jump("finale");
    w.press("setup-launch");
    w.wait("stage-chat");
    let chat = w.section("settings/chat-provider");
    assert_eq!(chat["activeProvider"], "ollama");
    assert_eq!(chat["activeModel"], "default");
    assert_eq!(w.section(PROFILE)["name"], "Ada");
}

#[test]
fn retired_setup_choices_stay_unavailable_until_explicit_replacement() {
    let mut w = Wizard::open(
        SIZE,
        json!({
            "currentStep":"finale", "quickStart":true,
            "llmProvider":"google-generative-ai:private-chat", "llmModel":"private-model",
            "speechProvider":"elevenlabs-native:private-voice", "ttsVoiceId":"old-voice",
            "modules":{"speech":true}, "userName":"Ada"
        }),
    );
    let review = w.ui.accessibility_json().to_string();
    assert!(review.contains("Reasoning: this provider is unavailable"));
    assert!(review.contains("Speech: this provider is unavailable"));
    assert!(!review.contains("private-"));
    w.press("setup-launch");
    w.wait("setup-error");
    assert!(w.ui.find("setup-step-consciousness").is_some());
    assert!(w.ui.find("setup-provider-google-generative-ai").is_none());
    assert!(w.ui.find("setup-provider-anthropic").is_none());
    assert!(w.element("setup-test-connection").disabled);
    assert_eq!(
        w.section(SETUP)[DRAFT]["llmProvider"],
        "google-generative-ai:private-chat"
    );
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    w.press("setup-provider-ollama");
    w.jump("finale");
    w.press("setup-launch");
    w.wait("setup-error");
    assert!(w.ui.find("setup-step-speech").is_some());
    assert!(w.ui.find("setup-tts-preview").is_none());
    assert!(w.ui.find("setup-tts-elevenlabs").is_none());
    assert!(w.ui.find("setup-tts-azure").is_none());
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    w.press("setup-tts-off");
    w.jump("finale");
    w.press("setup-launch");
    w.wait("stage-chat");
    let card = w.single_card();
    let generation = &card["data"]["extensions"]["airi"]["generation"];
    assert_eq!(generation["provider"], "ollama");
    assert_eq!(generation["model"], "default");
    let voice = w.section("settings/speech");
    assert_eq!(voice["activeProvider"], "speech-noop");
    assert_eq!(voice["enabled"], false);
    assert_ne!(voice["voice"], "old-voice");
    assert_eq!(w.section(PROFILE)["name"], "Ada");
}

#[test]
fn malformed_skipped_hearing_account_can_be_replaced_without_exposing_it_or_creating_a_card() {
    let mut w = Wizard::open(
        SIZE,
        json!({
            "currentStep":"finale", "modules":{"hearing":false},
            "sttProvider":"openai-audio-transcription: private-account"
        }),
    );
    w.press("setup-launch");
    w.wait("setup-error");
    assert!(w.ui.find("setup-step-experience").is_some());
    let error = w.ui.accessibility_json().to_string();
    assert!(error.contains("Include Hearing"));
    assert!(!error.contains("private-account"));
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    w.press("setup-module-hearing");
    w.jump("hearing");
    assert!(
        !w.ui
            .accessibility_json()
            .to_string()
            .contains("private-account")
    );
    w.press("setup-stt-local");
    w.jump("finale");
    assert_eq!(w.section(SETUP)[DRAFT]["sttProvider"], "whisper-local");
    w.press("setup-launch");
    w.wait("stage-chat");
    assert_eq!(w.count("SELECT count(*) FROM cards"), 1);
}

#[test]
fn switching_speech_accounts_clears_private_voice_model_and_tuning_without_losing_new_edits() {
    let mut w = Wizard::open(
        SIZE,
        json!({
            "currentStep":"speech", "ttsProvider":"kokoro-local:studio",
            "ttsVoiceId":"studio-voice", "ttsModel":"studio-file.onnx",
            "ttsRate":1.2, "ttsPitch":1.1
        }),
    );
    w.wait("setup-tts-voice");
    w.replace("setup-tts-voice", "studio-edit");
    w.press("setup-tts-kokoro");
    let current = w.ui.accessibility_json().to_string();
    assert!(!current.contains("studio-edit"));
    assert!(!current.contains("studio-file.onnx"));
    w.replace("setup-tts-voice", "af_bella");
    w.press("setup-tts-kokoro");
    w.jump("finale");
    let saved = w.section(SETUP);
    let draft = &saved[DRAFT];
    assert_eq!(draft["ttsProvider"], "kokoro-local");
    assert_eq!(draft["ttsVoiceId"], "af_bella");
    assert_eq!(draft["ttsModel"], "");
    assert!(draft.get("ttsRate").is_none());
    assert!(draft.get("ttsPitch").is_none());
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
fn replacing_an_interest_at_the_same_count_requires_another_review_before_launch() {
    let mut w = Wizard::open(
        SIZE,
        json!({"currentStep":"finale", "modules":{"tools":true}, "mcpWebSearchEnabled":true}),
    );
    let original = w.ui.accessibility_json();
    assert!(
        node(&original, "setup-review-tools")
            .unwrap()
            .to_string()
            .contains("Web search")
    );
    let handle = w.ui.state.runtime_handle().unwrap();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(handle.save_onboarding_draft(serde_json::Map::from_iter([
            ("mcpWebSearchEnabled".into(), json!(false)),
            ("mcpFilesystemEnabled".into(), json!(true)),
        ])))
        .unwrap();
    w.press("setup-launch");
    w.wait("setup-error");
    let latest = w.ui.accessibility_json();
    assert!(
        node(&latest, "setup-error")
            .unwrap()
            .to_string()
            .contains("Review them again")
    );
    let interests = node(&latest, "setup-review-tools").unwrap().to_string();
    assert!(interests.contains("Filesystem tools") && !interests.contains("Web search"));
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    assert_ne!(w.section(SETUP)["onboarding/v3-completed"], true);
    w.press("setup-launch");
    w.wait("stage-chat");
    let card = w.single_card();
    assert_eq!(
        card["data"]["extensions"]["airi"]["generation"]["known"]["allowedTools"],
        json!([])
    );
    let saved = w.section(SETUP);
    assert_eq!(saved[DRAFT]["mcpWebSearchEnabled"], false);
    assert_eq!(saved[DRAFT]["mcpFilesystemEnabled"], true);
}

#[test]
fn clearing_a_typed_model_is_not_the_same_as_following_the_starter() {
    let mut w = Wizard::open(SIZE, json!({"currentStep":"vessel"}));
    w.replace("setup-vessel", "preset-vrm-1");
    w.replace("setup-vessel", "");
    w.jump("finale");
    assert!(
        w.ui.accessibility_json()
            .to_string()
            .contains("without a body")
    );
    assert_eq!(w.section(SETUP)[DRAFT]["vesselDisplayModelId"], "");
    w.press("setup-launch");
    w.wait("stage-chat");
    let card = w.single_card();
    assert!(anima_runtime::onboarding::starter_without_body(&card));
}

#[test]
fn hearing_review_follows_the_selected_family_even_after_skipping_the_step() {
    let mut w = Wizard::open(
        (360., 660.),
        json!({
            "currentStep":"finale", "modules":{"hearing":true},
            "sttProvider":"openai-compatible-audio-transcription:whisper-local",
            "sttModel":"private-model"
        }),
    );
    let review = w.ui.accessibility_json();
    let cloud = node(&review, "setup-review-hearing").unwrap().to_string();
    assert!(cloud.contains("configured OpenAI-compatible endpoint"));
    assert!(!cloud.contains("OpenAI receives"));
    let visible = review.to_string();
    assert!(!visible.contains("whisper-local"));
    assert!(!visible.contains("private-model"));
    w.press("setup-edit-hearing");
    w.wait("setup-stt-local");
    w.press("setup-stt-local");
    w.jump("experience");
    w.press("setup-module-hearing");
    w.jump("finale");
    let review = w.ui.accessibility_json();
    let local = node(&review, "setup-review-hearing").unwrap().to_string();
    assert!(local.contains("setup skipped. Local Whisper is still selected"));
    assert!(local.contains("local GGML model file"));
    assert!(local.contains(if cfg!(feature = "whisper-local") {
        "Setup does not download it automatically."
    } else {
        "This build does not include Whisper"
    }));
    assert!(!local.contains("OpenAI"));
    assert!(node(&review, "setup-edit-hearing").is_none());
    w.press("setup-launch");
    w.wait("stage-chat");
    let hearing = w.section("settings/hearing");
    assert_eq!(hearing["activeProvider"], "whisper-local");
    assert_eq!(hearing["activeModel"], "");
}

#[test]
fn rejected_screen_navigation_retires_listing_consent_but_keeps_preferences() {
    let mut w = Wizard::open(
        SIZE,
        json!({
            "currentStep":"screen", "modules":{"screen":true,"proactivity":true},
            "screenWatcherEnabled":true, "screenWatcherMode":"muted"
        }),
    );
    w.wait("setup-awareness-review");
    assert!(w.ui.find("setup-awareness-list").is_none());
    w.press("setup-screen-voice");
    // Open the disclosure only. Never grant access to the host compositor.
    w.press("setup-awareness-review");
    w.wait("setup-awareness-list");
    w.db.execute_batch(
        "CREATE TRIGGER reject_screen BEFORE INSERT ON setup_writes
         BEGIN SELECT RAISE(ABORT, 'reject screen step'); END;",
    )
    .unwrap();
    w.press("setup-next");
    w.wait("setup-error");
    w.wait("setup-awareness-review");
    let failed = w.ui.accessibility_json();
    assert!(node(&failed, "setup-awareness-list").is_none());
    assert!(state(&failed, "setup-screen-voice", "checked"));
    assert_eq!(w.section(SETUP)[DRAFT]["screenWatcherMode"], "muted");

    w.db.execute_batch("DROP TRIGGER reject_screen").unwrap();
    w.press("setup-awareness-review");
    w.wait("setup-awareness-list");
    w.press("setup-next");
    w.saved_step("proactivity", 1);
    assert_eq!(w.section(SETUP)[DRAFT]["screenWatcherMode"], "voice-only");
    w.press("setup-back");
    w.saved_step("screen", 2);
    w.wait("setup-awareness-review");
    let returned = w.ui.accessibility_json();
    assert!(node(&returned, "setup-awareness-list").is_none());
    assert!(state(&returned, "setup-screen-voice", "checked"));
}

#[test]
fn changing_only_the_reviewed_analysis_method_requires_another_launch_without_granting_capture() {
    let mut w = Wizard::open(
        SIZE,
        json!({
            "currentStep":"screen", "modules":{"screen":true,"proactivity":true},
            "heartbeatsEnabled":true, "heartbeatsInterval":15,
            "screenWatcherEnabled":true, "screenWatcherInterval":5000,
            "screenWatcherMode":"voice-only", "screenWatcherTier":"lightweight"
        }),
    );
    w.press("setup-screen-moondream");
    w.press("setup-screen-enabled");
    w.jump("finale");
    let off = w.ui.accessibility_json();
    let summary = node(&off, "setup-expectation-summary").unwrap().to_string();
    assert!(summary.contains("Periodic check-ins only"));
    assert!(summary.contains("No background check-ins or screen capture"));
    assert!(node(&off, "setup-analysis-preference").is_none());
    assert!(
        !node(&off, "setup-expectations")
            .unwrap()
            .to_string()
            .contains("Commentary:")
    );
    w.press("setup-edit-screen");
    w.wait("setup-screen-enabled");
    assert!(state(
        &w.ui.accessibility_json(),
        "setup-screen-moondream",
        "checked"
    ));
    w.press("setup-screen-enabled");
    w.jump("finale");
    let local = w.ui.accessibility_json();
    let method = node(&local, "setup-analysis-preference")
        .unwrap()
        .to_string();
    assert!(method.contains("on-device Moondream"));
    assert!(method.contains("does not install or run"));

    let handle = w.ui.state.runtime_handle().unwrap();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(handle.save_onboarding_draft(serde_json::Map::from_iter([(
            "screenWatcherTier".into(),
            json!("external"),
        )])))
        .unwrap();
    w.press("setup-launch");
    w.wait("setup-error");
    let changed = w.ui.accessibility_json();
    assert!(
        node(&changed, "setup-error")
            .unwrap()
            .to_string()
            .contains("Review them again")
    );
    let method = node(&changed, "setup-analysis-preference")
        .unwrap()
        .to_string();
    assert!(method.contains("external vision model"));
    assert!(method.contains("No images are sent"));
    assert!(!method.contains("Moondream"));
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    assert_eq!(w.section(SETUP)[DRAFT]["screenWatcherTier"], "external");
    w.press("setup-launch");
    w.wait("stage-chat");
    let card = w.single_card();
    let screen = &card["data"]["extensions"]["airi"]["screenWatching"];
    assert_eq!(screen["vlmTier"], "external");
    assert_eq!(screen["captureIntervalMs"], 5000.0);
    assert_eq!(screen["deliveryMode"], "tts_only");
    assert_eq!(screen["enabled"], false);
    assert_eq!(screen["enableVlm"], false);
}

#[test]
fn hearing_download_recovery_preserves_the_local_file_and_never_verifies_listening() {
    let mut w = Wizard::open(
        SIZE,
        json!({"currentStep":"hearing", "modules":{"hearing":true}, "sttProvider":" ", "sttModel":""}),
    );
    let shows = |w: &Wizard, key: &str, expected: &str| {
        let tree = w.ui.accessibility_json();
        let item = node(&tree, key).unwrap_or_else(|| panic!("missing {key}"));
        assert!(item.to_string().contains(expected), "{key}: {item}");
    };
    shows(
        &w,
        "setup-stt-unavailable",
        "No engine selected. Choose a transcription engine to test.",
    );
    assert!(w.ui.find("setup-stt-check").is_none());
    assert!(w.ui.find("model-whisper-review").is_none());
    w.press("setup-stt-local");
    w.wait("model-whisper-review");
    shows(
        &w,
        "setup-stt-model-guide",
        "No model selected here. Leave blank for the configured model",
    );
    shows(
        &w,
        "setup-stt-cache-guide",
        "Optional download for offline use",
    );
    shows(&w, "model-whisper-status", "Not downloaded.");
    assert!(w.ui.find("model-whisper-use").is_none());
    w.press("model-whisper-review");
    shows(
        &w,
        "setup-step-hearing",
        "Downloading a file does not start the engine or change your selection.",
    );
    assert!(w.ui.find("model-whisper-start").is_some());
    w.press("model-whisper-decline");
    assert!(w.ui.find("model-whisper-start").is_none());
    let path = w._directory.path().join("missing.ggml");
    let path = path.to_str().unwrap();
    w.replace("setup-stt-model", path);
    w.press("setup-stt-check");
    w.wait("setup-mic-error");
    if cfg!(feature = "whisper-local") {
        shows(
            &w,
            "setup-mic-error",
            "Whisper model unavailable. Check your GGML file path",
        );
    } else {
        shows(
            &w,
            "setup-stt-no-whisper",
            "Downloading a model won’t install the engine.",
        );
        shows(
            &w,
            "setup-mic-error",
            "Local Whisper is not included in this build.",
        );
    }
    // Exercise the actual panel with ordered worker receipts. Do not start a
    // network transfer, load a model or request access to a device.
    let mut revision = 10_000;
    let mut receipt = |w: &mut Wizard, state: DownloadState, verified| {
        revision += 1;
        w.ui.update(|s, _| {
            s.preview_model_snapshot(ModelSnapshot {
                id: ModelId::Whisper,
                revision,
                verified,
                state,
            });
        });
        w.ui.frame(DT);
    };
    let halfway = DownloadState::Downloading {
        received: ModelId::Whisper.info().bytes.div_ceil(2),
    };
    receipt(&mut w, halfway, false);
    shows(&w, "model-whisper-status", "Downloading · 50%");
    shows(&w, "model-whisper-cancel", "Cancel download");
    assert!(!w.element("model-whisper-cancel").disabled);
    assert!(w.ui.find("model-whisper-use").is_none());
    receipt(&mut w, DownloadState::Cancelled, false);
    shows(&w, "model-whisper-status", "Download cancelled.");
    shows(&w, "model-whisper-retry", "Retry download");
    assert!(w.ui.find("model-whisper-cancel").is_none());
    w.press("model-whisper-retry");
    assert!(w.ui.find("model-whisper-start").is_some());
    w.press("model-whisper-decline");
    for (error, message) in [
        (
            DownloadError::Memory,
            "Not enough memory. Close other apps, then retry.",
        ),
        (
            DownloadError::Network,
            "Download interrupted. Check your connection, then retry.",
        ),
        (
            DownloadError::Integrity,
            "Verification failed. The file size or checksum didn’t match. Retry the download.",
        ),
    ] {
        receipt(&mut w, DownloadState::Failed(error), false);
        shows(&w, "model-whisper-error", message);
        assert!(w.ui.find("model-whisper-use").is_none());
        assert!(w.ui.find("setup-mic-consent").is_none());
        w.press("model-whisper-retry");
        assert!(w.ui.find("model-whisper-start").is_some());
        w.press("model-whisper-decline");
        shows(&w, "model-whisper-error", message);
    }
    receipt(&mut w, halfway, false);
    receipt(&mut w, DownloadState::Idle, true);
    shows(
        &w,
        "model-whisper-verified",
        "Download complete. File verified.",
    );
    shows(&w, "model-whisper-review", "Download again");
    shows(&w, "model-whisper-use", "Replace with download");
    shows(
        &w,
        "setup-stt-model-guide",
        "Your GGML file path takes priority",
    );
    assert!(w.ui.find("setup-stt-managed").is_none());
    assert!(w.ui.find("setup-mic-verified").is_none());
    assert!(w.ui.find("setup-mic-consent").is_none());
    w.press("model-whisper-review");
    assert!(w.ui.find("model-whisper-start").is_some());
    assert!(w.ui.find("model-whisper-use").is_none());
    w.press("model-whisper-decline");
    // The real runtime rechecks the file on Use. This empty profile has no
    // matching file, so even a once-verified receipt cannot replace our path.
    w.press("model-whisper-use");
    w.wait("setup-stt-use-error");
    shows(
        &w,
        "setup-stt-use-error",
        "Your model choice hasn’t changed.",
    );
    assert!(w.ui.find("setup-mic-consent").is_none());
    assert_eq!(w.count("SELECT count(*) FROM setup_writes"), 0);
    w.jump("finale");
    assert_eq!(w.section(SETUP)[DRAFT]["sttModel"], path);
    w.press("setup-launch");
    w.wait("stage-chat");
    assert_eq!(w.section("settings/hearing")["activeModel"], path);
}

#[test]
fn managed_whisper_draft_launches_as_a_preference_not_a_microphone_grant() {
    let mut w = Wizard::open(
        SIZE,
        json!({"currentStep":"hearing", "modules":{"hearing":true}, "sttProvider":"whisper-local", "sttModel":MANAGED_WHISPER_MODEL}),
    );
    assert!(w.ui.find("setup-stt-managed").is_some());
    assert!(w.ui.find("setup-mic-verified").is_none());
    assert!(
        !w.ui
            .accessibility_json()
            .to_string()
            .contains(MANAGED_WHISPER_MODEL)
    );
    w.jump("finale");
    assert_eq!(w.section(SETUP)[DRAFT]["sttModel"], MANAGED_WHISPER_MODEL);
    w.press("setup-launch");
    w.wait("stage-chat");
    let settings = w.section("settings/hearing");
    assert_eq!(settings["activeProvider"], "whisper-local");
    assert_eq!(settings["activeModel"], MANAGED_WHISPER_MODEL);
    assert_eq!(w.count("SELECT count(*) FROM settings WHERE key='settings/audio-device' AND json_extract(value,'$.inputEnabled')=1"), 0);
}

#[test]
fn manual_and_cloud_choices_replace_managed_whisper_without_leaking_its_marker() {
    for local in [true, false] {
        let mut w = Wizard::open(
            SIZE,
            json!({"currentStep":"hearing", "modules":{"hearing":true}, "sttProvider":"whisper-local", "sttModel":MANAGED_WHISPER_MODEL}),
        );
        if local {
            w.press("setup-stt-manual");
            w.replace("setup-stt-model", "mine.ggml");
        } else {
            w.press("setup-stt-openai");
            assert!(w.ui.find("model-whisper-review").is_none());
        }
        assert!(w.ui.find("setup-stt-managed").is_none());
        w.jump("finale");
        let expected = if local { "mine.ggml" } else { "" };
        assert_eq!(w.section(SETUP)[DRAFT]["sttModel"], expected);
        w.press("setup-launch");
        w.wait("stage-chat");
        let hearing = w.section("settings/hearing");
        assert_eq!(
            hearing["activeProvider"],
            if local {
                "whisper-local"
            } else {
                "openai-audio-transcription"
            }
        );
        assert_eq!(hearing["activeModel"], expected);
    }
}

#[test]
fn hearing_choices_explain_processing_and_dictation_needs_consent_each_time() {
    let mut w = Wizard::open(
        SIZE,
        json!({"currentStep":"hearing", "modules":{"hearing":true}, "sttProvider":"whisper-local"}),
    );
    w.press("setup-stt-openai");
    let cloud = w.ui.accessibility_json();
    let selected = node(&cloud, "setup-stt-selected").unwrap().to_string();
    assert!(selected.contains("Selected engine: OpenAI (configured account)"));
    let guide = node(&cloud, "setup-stt-openai-guide").unwrap().to_string();
    assert!(guide.contains("sends the audio you submit to OpenAI"));
    assert!(guide.contains("OpenAI requires an API key") && guide.contains("Charges may apply"));
    w.press("setup-stt-local");
    let local = w.ui.accessibility_json();
    let selected = node(&local, "setup-stt-selected").unwrap().to_string();
    assert!(selected.contains("Local Whisper (local configuration)"));
    let guide = node(&local, "setup-stt-local-guide").unwrap().to_string();
    assert!(guide.contains("Transcribe on this device") && guide.contains("No API key"));
    let controls = node(&local, "setup-dictation-guide").unwrap().to_string();
    assert!(controls.contains("in-app controls only") && controls.contains("Dictate in Chat"));
    assert!(controls.contains("Allow and listen") && controls.contains("Not now"));
    let devices = node(&local, "setup-mic-list").unwrap().to_string();
    assert!(devices.contains("List audio devices"));
    assert!(state(&local, "setup-mic-test", "disabled"));
    assert!(node(&local, "setup-mic-consent").is_none());
    w.jump("finale");
    w.press("setup-launch");
    w.wait("stage-chat");
    w.press("stage-chat");
    w.wait("chat-mic");
    let until = Instant::now() + Duration::from_secs(5);
    while w.element("chat-mic").disabled {
        assert!(Instant::now() < until, "chat recipient did not load");
        w.ui.frame(DT);
        std::thread::yield_now();
    }
    w.press("chat-mic");
    w.wait("voice-mic-consent");
    let prompt = w.ui.accessibility_json();
    let consent = node(&prompt, "voice-mic-consent").unwrap();
    assert!(consent.to_string().contains("Allow dictation"));
    let allow = node(consent, "voice-mic-allow").unwrap().to_string();
    let cancel = node(consent, "voice-mic-cancel").unwrap().to_string();
    assert!(allow.contains("Allow and listen") && cancel.contains("Not now"));
    assert!(node(&prompt, "voice-mic-opening").is_none());
    assert!(node(&prompt, "voice-mic-capturing").is_none());
    w.press("voice-mic-cancel");
    assert!(w.ui.find("voice-mic-consent").is_none());
    w.press("voice-tab-listening");
    w.wait("voice-input-enabled");
    let listening = w.ui.accessibility_json();
    assert!(!state(&listening, "voice-input-enabled", "checked"));
    w.press("voice-listen");
    w.wait("voice-mic-consent");
    w.press("voice-stop");
    assert!(w.ui.find("voice-mic-consent").is_none());
    assert!(w.ui.find("voice-mic-capturing").is_none());
}

#[test]
fn a_local_transcription_review_cannot_activate_a_replacement_cloud_account() {
    let mut w = Wizard::open(
        SIZE,
        json!({"currentStep":"finale", "sttProvider":"whisper-local"}),
    );
    assert!(
        w.ui.accessibility_json()
            .to_string()
            .contains("Hearing: local Whisper")
    );
    let handle = w.ui.state.runtime_handle().unwrap();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(handle.save_onboarding_draft(serde_json::Map::from_iter([(
            "sttProvider".into(),
            json!("openai-audio-transcription:private-account"),
        )])))
        .unwrap();
    w.press("setup-launch");
    w.wait("setup-error");
    let review = w.ui.accessibility_json().to_string();
    assert!(review.contains("Review them again"));
    assert!(review.contains("OpenAI receives audio you submit"));
    assert!(!review.contains("private-account"));
    assert_eq!(w.count("SELECT count(*) FROM cards"), 0);
    assert_ne!(w.section(SETUP)["onboarding/v3-completed"], true);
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
    assert!(review.contains(
        "Hearing: local Whisper selected. Dictation requires separate microphone access."
    ));
    assert!(!review.contains("transcription not tested"));
    assert!(
        review
            .contains("Your microphone stays off during setup unless you explicitly allow a test.")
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
