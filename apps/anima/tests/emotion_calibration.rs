// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{CardsSettings, SettingsSection};
use anima_runtime::{ProfilePaths, Runtime as Profile, RuntimeHandle};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value as Json, json};

const SIZE: (f32, f32) = (390., 844.);
const DT: f64 = 1. / 60.;
const ROUTE: &str = "settings-route-mdl-emotions";
const SAVE: &str = "emotion-calibration-save";
const MODEL: &str = "emotion-model-id";
const NOTES: &str = "emotion-directives";
const SMILE: &str = "emotion-slot-smile";

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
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

fn field_value(node: &Value) -> Option<&str> {
    node.get("value").and_then(Value::as_str).or_else(|| {
        node.get("children")?
            .as_array()?
            .iter()
            .find_map(field_value)
    })
}

fn character(airi: Json) -> Json {
    json!({"spec":"chara_card_v2", "data":{
        "name":"Mira", "vendor":{"number":7},
        "extensions":{"other":["keep", true], "airi":airi}
    }})
}

struct Page {
    ui: Runtime<State>,
    h: RuntimeHandle,
    id: String,
    root: tempfile::TempDir,
}

impl Page {
    fn new(card: Option<&Json>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let h = profile.handle();
        run(h.skip_onboarding()).unwrap();
        let mut id = String::new();
        if let Some(doc) = card {
            id = run(h.create_card("Mira", doc.to_string())).unwrap().id;
            let active = id.clone();
            run(h.update::<CardsSettings>(move |s| s.active_card_id = active)).unwrap();
        }
        let ui = test_app_with_runtime("settings", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        let mut page = Self { ui, h, id, root };
        page.open();
        page
    }

    fn open(&mut self) {
        self.wait(ROUTE);
        self.press(ROUTE);
        self.wait("emotion-calibration");
    }

    fn wait(&mut self, key: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            if node(&self.ui.accessibility_json(), key).is_some() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "missing calibration control: {key}"
            );
            std::thread::yield_now();
        }
    }

    fn focus(&mut self, key: &str) {
        self.ui.update(|_, tx| {
            tx.scroll_into_view(key);
            tx.focus(key, true);
        });
        self.ui.frame(DT);
    }

    fn press(&mut self, key: &str) {
        self.focus(key);
        self.ui.key(KeyEvent::from(Key::Enter));
        self.ui.frame(DT);
    }

    fn expect(&self, key: &str, expected: &str) {
        let tree = self.ui.accessibility_json();
        let field = node(&tree, key).unwrap_or_else(|| panic!("missing {key}"));
        assert_eq!(field_value(field).unwrap_or_default(), expected, "{key}");
    }

    fn replace(&mut self, key: &str, text: &str) {
        self.focus(key);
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
        self.expect(key, text);
    }

    fn save(&mut self) {
        self.press(SAVE);
        self.wait("emotion-calibration-saved");
    }

    fn reopen(&mut self) {
        self.press("settings-back");
        self.open();
        self.wait(SAVE);
    }

    fn document(&self) -> Json {
        serde_json::from_str(&run(self.h.export_card(&self.id)).unwrap()).unwrap()
    }
}

#[test]
fn six_slots_and_expression_notes_save_to_the_active_wrapped_card_and_reload() {
    let original = character(json!({
        "displayModelId":"preset-live2d-1",
        "active_state":{"displayModelId":"preset-vrm-1"},
        "emotionMappings":{"smile":"Warm", "blush":"Rose", "other":[7]},
        "vendor":false,
        "acting":{"modelExpressionPrompt":"Smile.", "vendor":"keep",
            "emotionMappings":{"blush":"Rose", "other":{"deep":true}}}
    }));
    let mut page = Page::new(Some(&original));
    page.wait(SAVE);
    page.expect(MODEL, "preset-vrm-1");
    page.expect(SMILE, "Warm");
    page.expect("emotion-slot-blush", "Rose");
    page.expect("emotion-slot-pout", "Angry");
    page.expect("emotion-slot-surprise", "Surprised");
    page.expect("emotion-slot-wink", "Blink_L");
    page.expect("emotion-slot-shy", "Sorrow");
    page.expect(NOTES, "Smile.");
    page.replace(SMILE, "  Soft smile  ");
    page.replace("emotion-slot-blush", "   ");
    let notes = "Use a soft smile.\n葵 — only when requested.";
    page.replace(NOTES, notes);
    assert_eq!(page.document(), original, "typing must not edit the card");
    page.save();

    let mut expected = original;
    let airi = &mut expected["data"]["extensions"]["airi"];
    let mut slots = json!({"smile":"Soft smile", "pout":"Angry", "surprise":"Surprised",
        "wink":"Blink_L", "shy":"Sorrow", "other":[7]});
    airi["emotionMappings"] = slots.clone();
    slots["other"] = json!({"deep":true});
    airi["acting"]["emotionMappings"] = slots;
    airi["acting"]["emotionCalibrationModelId"] = "preset-vrm-1".into();
    airi["acting"]["modelExpressionPrompt"] = notes.into();
    assert_eq!(page.document(), expected);
    let parsed = run(page.h.card_document(&page.id)).unwrap().unwrap();
    let acting = parsed.data.extensions.airi.unwrap().acting.unwrap();
    assert_eq!(acting.model_expression_prompt, notes);
    page.reopen();
    page.expect(SMILE, "Soft smile");
    page.expect("emotion-slot-blush", "");
    page.expect(NOTES, notes);
}

#[test]
fn presets_are_explicit_and_cleared_slots_stay_empty_after_notes_only_saves() {
    let mut page = Page::new(Some(&character(json!({}))));
    page.wait(SAVE);
    page.expect(SMILE, "exp_01");
    page.replace(NOTES, "Keep it quiet.");
    page.save();
    let saved = page.document();
    let airi = &saved["data"]["extensions"]["airi"];
    assert!(airi.get("emotionMappings").is_none());
    assert!(airi["acting"].get("emotionMappings").is_none());
    page.replace(SMILE, "Hand-picked");
    page.replace(MODEL, "custom");
    page.press("emotion-apply-preset");
    page.expect(SMILE, "Hand-picked");
    page.replace(MODEL, "");
    page.press(SAVE);
    page.wait("emotion-calibration-invalid");
    assert_eq!(page.document(), saved);
    page.replace(MODEL, "preset-vrm-2");
    page.press("emotion-apply-preset");
    page.expect(SMILE, "Fun");
    page.expect("emotion-slot-shy", "Sorrow");
    page.save();
    page.reopen();
    page.expect(MODEL, "preset-vrm-2");
    page.expect(SMILE, "Fun");
    page.press("emotion-clear-mappings");
    page.save();
    page.replace(NOTES, "");
    page.save();
    page.reopen();
    page.expect(NOTES, "");
    page.expect(SMILE, "");
    page.expect("emotion-slot-shy", "");
    let doc = page.document();
    let airi = &doc["data"]["extensions"]["airi"];
    assert_eq!(airi["emotionMappings"], json!({}));
    assert_eq!(airi["acting"]["emotionMappings"], json!({}));
    assert_eq!(airi["acting"]["modelExpressionPrompt"], "");
}

#[test]
fn changed_slot_and_character_switch_preserve_the_draft_without_retargeting_save() {
    let mut page = Page::new(Some(&character(json!({}))));
    page.wait(SAVE);
    page.replace(SMILE, "My unsaved smile");
    let newer = character(json!({"emotionMappings":{"smile":"Newer"}}));
    run(page.h.update_card(&page.id, None, newer.to_string())).unwrap();
    page.wait("emotion-calibration-stale");
    page.expect(SMILE, "My unsaved smile");
    assert!(
        page.ui
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(SAVE) && e.disabled)
    );
    page.press("emotion-calibration-discard");
    page.wait(SAVE);
    page.expect(SMILE, "Newer");
    page.replace(NOTES, "Mira only");
    let other = run(page.h.create_card("Sol", r#"{"name":"Sol"}"#.into())).unwrap();
    let active = other.id.clone();
    run(page
        .h
        .update::<CardsSettings>(move |cards| cards.active_card_id = active))
    .unwrap();
    page.wait("emotion-calibration-stale");
    page.expect(NOTES, "Mira only");
    assert!(
        page.ui
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(SAVE) && e.disabled)
    );
    page.press("emotion-calibration-discard");
    page.wait(SAVE);
    page.expect(NOTES, "");
    page.expect(SMILE, "exp_01");
    assert_eq!(page.document(), newer);
    assert_eq!(run(page.h.export_card(&other.id)).unwrap(), other.document);
}

#[test]
fn rejection_after_back_keeps_the_submitted_draft_for_explicit_retry() {
    let original = character(json!({}));
    let mut page = Page::new(Some(&original));
    page.wait(SAVE);
    page.replace(NOTES, "Keep this line.");
    let paths = ProfilePaths::preview(page.root.path()).unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_calibration BEFORE UPDATE ON cards
        BEGIN SELECT RAISE(ABORT, 'private-write-detail'); END; BEGIN IMMEDIATE;",
    )
    .unwrap();
    page.press(SAVE);
    page.press("settings-back");
    db.execute_batch("COMMIT").unwrap();
    page.open();
    page.wait("emotion-calibration-save-error");
    page.expect(NOTES, "Keep this line.");
    assert!(
        !page
            .ui
            .accessibility_json()
            .to_string()
            .contains("private-write-detail")
    );
    assert_eq!(page.document(), original);
    db.execute_batch("DROP TRIGGER reject_calibration").unwrap();
    // A temporarily unreadable selection while returning must not force us to
    // discard a rejected submission just to check the same card again.
    page.press("settings-back");
    let original: String = db
        .query_row(
            "select value from settings where key = ?1",
            [CardsSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    db.execute(
        "update settings set value = 'false' where key = ?1",
        [CardsSettings::KEY],
    )
    .unwrap();
    page.open();
    page.wait("emotion-calibration-read-error");
    page.expect(NOTES, "Keep this line.");
    db.execute(
        "update settings set value = ?1 where key = ?2",
        [original.as_str(), CardsSettings::KEY],
    )
    .unwrap();
    page.press("emotion-calibration-retry");
    page.wait("emotion-calibration-save-error");
    page.expect(NOTES, "Keep this line.");
    page.save();
    assert_eq!(
        page.document()["data"]["extensions"]["airi"]["acting"]["modelExpressionPrompt"],
        "Keep this line."
    );
}

#[test]
fn no_card_and_malformed_mapping_have_a_safe_retry_but_no_save() {
    let mut empty = Page::new(None);
    empty.wait("emotion-calibration-empty");
    empty.press("emotion-calibration-retry");
    empty.wait("emotion-calibration-empty");
    assert!(node(&empty.ui.accessibility_json(), SAVE).is_none());
    drop(empty);

    let malformed = character(json!({"acting":{"emotionMappings":"private-invalid-detail"}}));
    let mut page = Page::new(Some(&malformed));
    page.wait("emotion-calibration-load-error");
    page.press("emotion-calibration-retry");
    page.wait("emotion-calibration-load-error");
    let tree = page.ui.accessibility_json();
    assert!(!tree.to_string().contains("private-invalid-detail"));
    assert!(node(&tree, SAVE).is_none());
    assert_eq!(page.document(), malformed);
    let repaired = character(json!({"emotionMappings":{"smile":"Repaired"}}));
    run(page.h.update_card(&page.id, None, repaired.to_string())).unwrap();
    page.wait(SAVE);
    page.expect(SMILE, "Repaired");
}
