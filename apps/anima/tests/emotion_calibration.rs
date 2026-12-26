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
const CHANGE: &str = "emotion-model-change";
const LABEL: &str = "emotion-model-label";
const APPLY: &str = "emotion-apply-preset";
const PRESET: &str = "emotion-preset-status";
const LOADING: &str = "emotion-calibration-loading";
const LOAD_ERROR: &str = "emotion-calibration-load-error";
const SAVED: &str = "emotion-calibration-saved";
const RETRY: &str = "emotion-calibration-retry";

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

fn kira() -> Json {
    json!({"name":"Kira", "extensions":{
        "other":"keep-other", "airi":{
            "displayModelId":"preset-live2d-1", "keepMe":"airi-sibling",
            "acting":{"siblingAct":"act-sibling", "modelExpressionPrompt":"old prompt"}
        }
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
            let name = doc
                .get("name")
                .or_else(|| doc.pointer("/data/name"))
                .unwrap();
            id = run(h.create_card(name.as_str().unwrap(), doc.to_string()))
                .unwrap()
                .id;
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
        self.wait_for(key, |_| true);
    }

    fn wait_for(&mut self, key: &str, ready: impl Fn(&Value) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            if node(&self.ui.accessibility_json(), key).is_some_and(&ready) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "calibration did not settle: {key}"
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

    fn text(&self, key: &str, expected: &str) {
        let tree = self.ui.accessibility_json();
        let control = node(&tree, key).unwrap_or_else(|| panic!("missing {key}"));
        assert!(control.to_string().contains(expected), "{key}: {control}");
    }

    fn absent(&self, keys: &[&str]) {
        let tree = self.ui.accessibility_json();
        for key in keys {
            assert!(node(&tree, key).is_none(), "unexpected {key}");
        }
    }

    fn disabled(&self, key: &str) -> bool {
        self.ui
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .disabled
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

    fn db(&self) -> rusqlite::Connection {
        let paths = ProfilePaths::preview(self.root.path()).unwrap();
        rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap()
    }

    fn seed_selection(&self, value: Json) {
        self.db()
            .execute(
                "INSERT OR REPLACE INTO settings(key, value, updated_at) VALUES (?1, ?2, 0)",
                [CardsSettings::KEY, &value.to_string()],
            )
            .unwrap();
    }

    fn track_writes(&self) {
        self.db()
            .execute_batch(
                "CREATE TABLE calibration_changes (id TEXT);
             CREATE TRIGGER count_calibration AFTER UPDATE OF document ON cards
             BEGIN INSERT INTO calibration_changes VALUES (NEW.id); END;",
            )
            .unwrap();
    }

    fn written_ids(&self) -> Vec<String> {
        self.db()
            .prepare("SELECT id FROM calibration_changes ORDER BY rowid")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    // Calibration reads and writes share this selection gate. Hold a genuine
    // pending selection across an interaction, without waiting on a frame race.
    fn while_selecting(&mut self, id: String, interact: impl FnOnce(&mut Page)) {
        let handle = self.h.clone();
        let (entered, ready) = std::sync::mpsc::sync_channel(1);
        let (release, waiting) = std::sync::mpsc::sync_channel(1);
        std::thread::scope(|scope| {
            let writer = scope.spawn(move || {
                run(handle.update::<CardsSettings>(move |cards| {
                    cards.active_card_id = id;
                    entered.send(()).unwrap();
                    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
                }))
                .unwrap();
            });
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            interact(self);
            release.send(()).unwrap();
            writer.join().unwrap();
        });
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
    page.press(CHANGE);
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
    page.press(CHANGE);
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
    page.press(CHANGE);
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
    let db = page.db();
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
    empty.text("emotion-calibration-empty", "Select one in the library");
    empty.absent(&[SAVE, CHANGE, NOTES, LOAD_ERROR]);
    empty.press(RETRY);
    empty.wait("emotion-calibration-empty");
    assert!(node(&empty.ui.accessibility_json(), SAVE).is_none());
    empty.absent(&[NOTES, LOAD_ERROR]);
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

#[test]
fn root_extension_slots_and_directives_remain_on_their_original_wrapped_card() {
    let mut doc = json!({
        "spec":"chara_card_v2", "data":{"name":"Emotion Test Card"},
        "extensions":{"airi":{
            "displayModelId":"preset-live2d-2", "emotionMappings":{},
            "acting":{"modelExpressionPrompt":"Default directives."}
        }}
    });
    let mut page = Page::new(Some(&doc));
    page.wait(SAVE);
    let tree = page.ui.accessibility_json().to_string();
    for label in [
        "Emotion Calibration",
        "Smile",
        "Blush",
        "Pout",
        "Surprise",
        "Wink",
        "Shy",
    ] {
        assert!(tree.contains(label), "missing {label}");
    }
    page.text(LABEL, "Model: preset-live2d-2");
    page.expect(NOTES, "Default directives.");
    page.replace(SMILE, "CustomSmile");
    page.press(APPLY);
    page.text(PRESET, "Applied the built-in preset for preset-live2d-2.");
    page.expect(SMILE, "exp_01");
    page.expect("emotion-slot-blush", "exp_02");
    page.replace(SMILE, "Joyful");
    page.expect("emotion-slot-blush", "exp_02");
    page.replace(NOTES, "Express with intensity.");
    page.replace("emotion-slot-shy", "Timid");
    page.expect(NOTES, "Express with intensity.");
    page.replace(NOTES, "Custom acting note.");
    assert_eq!(page.document(), doc);
    page.save();
    page.text(SAVED, "Emotion calibration saved.");
    let mappings = json!({"smile":"Joyful", "blush":"exp_02", "pout":"exp_03",
        "surprise":"exp_04", "wink":"exp_05", "shy":"Timid"});
    let airi = &mut doc["extensions"]["airi"];
    airi["emotionMappings"] = mappings.clone();
    airi["acting"] = json!({"emotionMappings":mappings, "emotionCalibrationModelId":"preset-live2d-2",
        "modelExpressionPrompt":"Custom acting note."});
    assert_eq!(page.document(), doc);
    page.reopen();
    page.expect(SMILE, "Joyful");
    page.expect("emotion-slot-shy", "Timid");
    page.expect(NOTES, "Custom acting note.");
}

#[test]
fn selection_in_flight_hides_save_until_the_actual_vrm_card_is_loaded() {
    let mut page = Page::new(None);
    page.wait("emotion-calibration-empty");
    page.press("settings-back");
    let card = character(json!({"displayModelId":"preset-vrm-1"}));
    let selected = run(page.h.create_card("Mira", card.to_string())).unwrap();
    page.while_selecting(selected.id, |page| {
        page.open();
        page.wait(LOADING);
        page.absent(&[SAVE, SMILE, NOTES]);
    });
    page.wait(SAVE);
    page.absent(&[LOADING, LOAD_ERROR]);
    page.expect(SMILE, "Fun");
    page.expect("emotion-slot-shy", "Sorrow");
    page.text(LABEL, "Model: preset-vrm-1");
}

#[test]
fn leaving_a_pending_read_cannot_publish_its_character_or_error_into_a_new_visit() {
    let mut page = Page::new(Some(&kira()));
    page.wait(SAVE);
    let sol = run(page.h.create_card(
        "Sol",
        json!({
            "name":"Sol", "extensions":{"airi":{
                "displayModelId":"preset-vrm-1", "acting":{"modelExpressionPrompt":"Sol only"}
            }}
        })
        .to_string(),
    ))
    .unwrap();
    page.track_writes();
    for previous in [page.id.clone(), "missing-card".to_owned()] {
        page.press("settings-back");
        page.while_selecting(previous, |page| {
            page.open();
            page.wait(LOADING);
            page.press("settings-back");
            page.wait(ROUTE);
            page.absent(&[NOTES, SMILE, LOAD_ERROR, SAVE]);
        });
        // An old completion can arrive while the hub is showing, or during
        // the next visit. Neither is permission to expose an old draft.
        page.while_selecting(sol.id.clone(), |page| {
            page.wait(ROUTE);
            page.absent(&[NOTES, SMILE, LOAD_ERROR, SAVE]);
            page.open();
            page.wait(LOADING);
            page.absent(&["emotion-character", NOTES, SMILE, LOAD_ERROR, SAVE]);
        });
        page.wait(SAVE);
        page.text("emotion-character", "Sol");
        page.expect(NOTES, "Sol only");
        page.expect(SMILE, "Fun");
        page.replace(NOTES, "A new draft");
        page.absent(&[LOADING, LOAD_ERROR, "emotion-calibration-stale"]);
        assert!(!page.disabled(SAVE));
    }
    assert!(page.written_ids().is_empty());
    assert_eq!(page.document(), kira());
    assert_eq!(run(page.h.export_card(&sol.id)).unwrap(), sol.document);
}

#[test]
fn missing_empty_and_invalid_selections_never_offer_an_unbound_calibration() {
    let doc = json!({"name":"Kira"});
    let mut page = Page::new(Some(&doc));
    page.wait(SAVE);
    page.track_writes();
    for selection in [
        json!({}),
        json!({"activeCardId":""}),
        // The old response alias must not independently select a saved card.
        json!({"active_card_id":page.id}),
    ] {
        page.press("settings-back");
        page.seed_selection(selection);
        page.open();
        page.wait("emotion-calibration-empty");
        page.text("emotion-calibration-empty", "in the library");
        page.absent(&[SAVE, NOTES, SMILE, LOAD_ERROR]);
    }
    for value in [json!({"activeCardId":42}), json!("slow token=zzz")] {
        page.press("settings-back");
        page.seed_selection(value);
        page.open();
        page.wait(LOAD_ERROR);
        page.text(
            LOAD_ERROR,
            "Could not load the active character. Try again.",
        );
        page.absent(&[SAVE, NOTES, SMILE, "emotion-character"]);
        assert!(!page.ui.accessibility_json().to_string().contains("zzz"));
    }
    page.seed_selection(json!({"activeCardId":page.id}));
    page.press(RETRY);
    page.wait(SAVE);
    page.text("emotion-character", "Kira");
    page.text(LABEL, "Model: preset-live2d-2");
    page.expect(SMILE, "exp_01");
    page.expect("emotion-slot-wink", "exp_05");
    page.expect("emotion-slot-shy", "exp_06");
    page.expect(NOTES, "");
    page.replace(SMILE, "Warm");
    assert!(!page.disabled(SAVE));
    assert!(page.written_ids().is_empty());
    assert_eq!(page.document(), doc);
}

#[test]
fn model_resolution_and_custom_mappings_preserve_good_values_without_coercing_bad_card_data() {
    let mut page = Page::new(Some(&kira()));
    page.wait(SAVE);
    for (airi, model) in [
        (
            json!({"active_state":{"displayModelId":"m-active"},
            "modules":{"displayModelId":"m-modules"},"displayModelId":"m-top"}),
            "m-active",
        ),
        (
            json!({"active_state":{"displayModelId":"  "},
            "modules":{"displayModelId":"m-modules"},"displayModelId":"m-top"}),
            "m-modules",
        ),
        (
            json!({"displayModelId":"m-top", "acting":{"other":"x"}}),
            "m-top",
        ),
    ] {
        page.press("settings-back");
        run(page
            .h
            .update_card(&page.id, None, character(airi).to_string()))
        .unwrap();
        page.open();
        page.wait(SAVE);
        page.text(LABEL, &format!("Model: {model}"));
        page.expect(NOTES, "");
        page.expect(SMILE, "");
    }
    let custom = json!({
        "displayModelId":"preset-live2d-1",
        "emotionMappings":{"1":"Nope", "smile":"CustomSmile", "blush":"   ", "surprise":"Spec"},
        "acting":{"modelExpressionPrompt":"Betsuni. Smile wide."}
    });
    page.press("settings-back");
    run(page
        .h
        .update_card(&page.id, None, character(custom.clone()).to_string()))
    .unwrap();
    page.open();
    page.wait(SAVE);
    page.expect(SMILE, "CustomSmile");
    page.expect("emotion-slot-blush", "exp_02");
    page.expect("emotion-slot-pout", "exp_03");
    page.expect("emotion-slot-surprise", "Spec");
    page.expect("emotion-slot-wink", "exp_05");
    page.expect(NOTES, "Betsuni. Smile wide.");

    // Corrupt an existing row, not a new import: malformed calibration data
    // must never become an apparently editable default and then be lost.
    let mut invalid_slot = custom;
    invalid_slot["emotionMappings"]["pout"] = json!(42);
    for bad in [
        json!({"active_state":"not-a-map", "modules":7, "displayModelId":99}),
        invalid_slot,
        json!({"acting":"nope"}),
        json!({"acting":{"modelExpressionPrompt":5}}),
        json!({"acting":{"emotionMappings":"boom secret=hunter2"}}),
    ] {
        page.press("settings-back");
        let raw = character(bad).to_string();
        page.db()
            .execute(
                "UPDATE cards SET document = ?1 WHERE id = ?2",
                [&raw, &page.id],
            )
            .unwrap();
        page.open();
        page.wait(LOAD_ERROR);
        page.text(LOAD_ERROR, "can’t be edited safely");
        page.absent(&[SAVE, NOTES, SMILE, "emotion-character"]);
        assert!(!page.ui.accessibility_json().to_string().contains("hunter2"));
        assert_eq!(run(page.h.card(&page.id)).unwrap().unwrap().document, raw);
    }
}

#[test]
fn model_change_preview_and_preset_actions_keep_unknown_mappings_until_explicit_replacement() {
    let original = character(
        json!({"displayModelId":"preset-live2d-1", "emotionMappings":{"smile":"Custom"}}),
    );
    let mut page = Page::new(Some(&original));
    page.wait(SAVE);
    page.absent(&[MODEL]);
    page.text(CHANGE, "Change");
    page.press(CHANGE);
    page.replace(MODEL, "preset-vrm-2");
    page.text(LABEL, "Model: preset-vrm-2");
    page.text(CHANGE, "Done");
    page.press(CHANGE);
    page.absent(&[MODEL]);
    page.text(LABEL, "Model: preset-live2d-1");
    page.text("emotion-model-draft", "preset-vrm-2");
    page.press(CHANGE);
    page.expect(MODEL, "preset-vrm-2");
    page.replace(MODEL, "no-such-model");
    page.press(APPLY);
    page.text(PRESET, "No built-in preset for model no-such-model.");
    page.expect(SMILE, "Custom");
    page.expect("emotion-slot-blush", "exp_02");
    page.replace(MODEL, "");
    page.press(APPLY);
    page.text(PRESET, "Applied the built-in preset for preset-live2d-1.");
    page.expect(SMILE, "exp_01");
    page.replace(MODEL, "preset-vrm-1");
    page.press(APPLY);
    page.text(PRESET, "Applied the built-in preset for preset-vrm-1.");
    page.expect(SMILE, "Fun");
    page.expect("emotion-slot-blush", "Joy");
    page.expect("emotion-slot-shy", "Sorrow");
    assert_eq!(page.document(), original);
    page.save();
    page.absent(&[MODEL, PRESET]);
    page.reopen();
    page.text(LABEL, "Model: preset-vrm-1");
    page.expect(SMILE, "Fun");
    assert_eq!(
        page.document()["data"]["extensions"]["airi"]["displayModelId"],
        "preset-live2d-1"
    );
}

#[test]
fn invalid_ids_cannot_write_and_a_new_model_never_inherits_the_previous_presets() {
    let mut page = Page::new(Some(&kira()));
    page.wait(SAVE);
    page.track_writes();
    page.press(CHANGE);
    page.press(APPLY);
    page.replace(MODEL, "");
    page.press(SAVE);
    page.text(
        "emotion-calibration-invalid",
        "Enter a display model ID before saving.",
    );
    page.absent(&[PRESET, SAVED]);
    page.replace(MODEL, "preset-\nvrm-1");
    page.press(SAVE);
    page.text("emotion-calibration-invalid", "Use one line");
    assert!(page.written_ids().is_empty());
    assert_eq!(page.document(), kira());
    page.press("emotion-calibration-discard");
    page.wait(SAVE);
    page.press(CHANGE);
    page.replace(MODEL, " custom-rig ");
    page.replace(SMILE, "Own expression");
    page.save();
    page.reopen();
    page.text(LABEL, "Model: custom-rig");
    page.expect("emotion-slot-blush", "");
    let doc = page.document();
    let airi = &doc["extensions"]["airi"];
    assert_eq!(airi["emotionMappings"], json!({"smile":"Own expression"}));
    assert_eq!(airi["acting"]["emotionMappings"], airi["emotionMappings"]);
    assert_eq!(airi["displayModelId"], "preset-live2d-1");
}

#[test]
fn flat_card_save_trims_and_removes_blank_slots_in_both_mirrors_without_replacing_siblings() {
    let mut expected = kira();
    let mut page = Page::new(Some(&expected));
    page.wait(SAVE);
    page.track_writes();
    page.replace(NOTES, "new prompt");
    page.replace(SMILE, "  Joy2  ");
    page.replace("emotion-slot-blush", "   ");
    page.replace("emotion-slot-wink", "");
    page.save();
    page.text(SAVED, "Emotion calibration saved.");
    page.absent(&[
        "emotion-calibration-save-error",
        "emotion-calibration-stale",
    ]);
    let mappings = json!({"smile":"Joy2", "pout":"exp_03", "surprise":"exp_04", "shy":"exp_06"});
    let airi = &mut expected["extensions"]["airi"];
    airi["acting"]["modelExpressionPrompt"] = "new prompt".into();
    airi["acting"]["emotionCalibrationModelId"] = "preset-live2d-1".into();
    airi["acting"]["emotionMappings"] = mappings.clone();
    airi["emotionMappings"] = mappings;
    assert_eq!(page.document(), expected);
    assert_eq!(run(page.h.card(&page.id)).unwrap().unwrap().name, "Kira");
    assert_eq!(page.written_ids(), [page.id.as_str()]);
}

#[test]
fn a_concurrent_rename_is_not_a_conflict_but_a_deleted_card_cannot_be_recreated() {
    let mut fresh = kira();
    let mut page = Page::new(Some(&fresh));
    page.wait(SAVE);
    page.replace(NOTES, "For Kira");
    fresh["name"] = "Kira v2".into();
    fresh["extensions"]["other"] = json!({"concurrent":true});
    run(page
        .h
        .update_card(&page.id, Some("Kira v2"), fresh.to_string()))
    .unwrap();
    page.wait_for("emotion-character", |c| c.to_string().contains("Kira v2"));
    page.expect(NOTES, "For Kira");
    page.save();
    fresh["extensions"]["airi"]["acting"]["modelExpressionPrompt"] = "For Kira".into();
    fresh["extensions"]["airi"]["acting"]["emotionCalibrationModelId"] = "preset-live2d-1".into();
    assert_eq!(page.document(), fresh);
    assert_eq!(run(page.h.card(&page.id)).unwrap().unwrap().name, "Kira v2");
    page.track_writes();
    page.replace(NOTES, "Don't resurrect Kira");
    // No invalidation before submit: the runtime must itself check the row.
    page.db()
        .execute("DELETE FROM cards WHERE id = ?1", [&page.id])
        .unwrap();
    page.press(SAVE);
    page.wait("emotion-calibration-stale");
    page.absent(&[SAVED]);
    assert!(page.disabled(SAVE));
    assert!(run(page.h.card(&page.id)).unwrap().is_none());
    assert!(page.written_ids().is_empty());
}

#[test]
fn failed_write_keeps_editable_notes_and_one_retry_survives_an_unreadable_recheck() {
    let mut page = Page::new(Some(&kira()));
    page.wait(SAVE);
    page.track_writes();
    let db = page.db();
    db.execute_batch(
        "CREATE TRIGGER reject BEFORE UPDATE ON cards
         BEGIN SELECT RAISE(ABORT, 'nope token=abc123'); END;",
    )
    .unwrap();
    page.replace(NOTES, "Attempt one");
    page.press(SAVE);
    page.wait("emotion-calibration-save-error");
    page.text(
        "emotion-calibration-save-error",
        "Could not save the calibration.",
    );
    assert!(!page.ui.accessibility_json().to_string().contains("abc123"));
    page.absent(&[SAVED]);
    assert!(!page.disabled(SAVE));
    assert!(!page.disabled(NOTES));
    page.expect(NOTES, "Attempt one");
    assert_eq!(page.document(), kira());
    // Make the selection unreadable at commit, before CardsChanged can
    // dispatch its profile read. The write itself still has a valid receipt.
    db.execute_batch(&format!(
        "DROP TRIGGER reject;
         CREATE TRIGGER unreadable_selection AFTER UPDATE OF document ON cards
         BEGIN UPDATE settings SET value = 'false' WHERE key = '{}'; END;",
        CardsSettings::KEY
    ))
    .unwrap();
    page.replace(NOTES, "Corrected on retry");
    page.save();
    // A failed profile refresh wraps the entire page in a notice. Focus the
    // new Reload control, not the one that existed before that replacement.
    page.wait("app-notice");
    page.text("app-notice", "Could not refresh the profile.");
    page.text(SAVED, "Emotion calibration saved.");
    page.press("emotion-calibration-reload");
    page.wait("emotion-calibration-recheck");
    page.text(SAVED, "Emotion calibration saved.");
    page.absent(&[
        LOAD_ERROR,
        "emotion-calibration-read-error",
        "emotion-calibration-save-error",
    ]);
    page.expect(NOTES, "Corrected on retry");
    page.seed_selection(json!({"activeCardId":page.id}));
    page.press(RETRY);
    page.wait("emotion-calibration-reload");
    page.absent(&["emotion-calibration-recheck"]);
    assert_eq!(page.written_ids(), [page.id.as_str()]);
    assert_eq!(
        page.document()["extensions"]["airi"]["acting"]["modelExpressionPrompt"],
        "Corrected on retry"
    );
}

#[test]
fn a_pending_save_locks_the_whole_draft_then_allows_the_next_edit() {
    let mut page = Page::new(Some(&kira()));
    page.wait(SAVE);
    page.track_writes();
    page.replace(NOTES, "Once only");
    let db = page.db();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    page.press(SAVE);
    for control in [SAVE, CHANGE, NOTES, SMILE] {
        assert!(page.disabled(control), "still enabled: {control}");
    }
    page.focus(NOTES);
    page.ui.paste("should not enter the draft");
    page.ui.frame(DT);
    page.expect(NOTES, "Once only");
    page.absent(&[SAVED]);
    db.execute_batch("COMMIT").unwrap();
    page.wait(SAVED);
    for control in [CHANGE, NOTES, SMILE] {
        assert!(!page.disabled(control), "still disabled: {control}");
    }
    page.replace(NOTES, "A new edit");
    assert!(!page.disabled(SAVE));
    page.absent(&[SAVED]);
    assert_eq!(page.written_ids(), [page.id.as_str()]);
    let doc = page.document();
    assert_eq!(doc["name"], "Kira");
    assert_eq!(
        doc["extensions"]["airi"]["acting"]["modelExpressionPrompt"],
        "Once only"
    );
}

#[test]
fn returning_before_a_save_finishes_reloads_the_card_without_a_previous_visits_receipt() {
    let mut page = Page::new(Some(&kira()));
    page.wait(SAVE);
    page.track_writes();
    page.replace(NOTES, "Submitted before Back");
    let db = page.db();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    page.press(SAVE);
    page.press("settings-back");
    page.open();
    page.wait(LOADING);
    page.absent(&[SAVE, NOTES, SAVED]);
    db.execute_batch("COMMIT").unwrap();
    page.wait(SAVE);
    page.expect(NOTES, "Submitted before Back");
    page.absent(&[LOADING, SAVED, "emotion-calibration-save-error"]);
    assert_eq!(page.written_ids(), [page.id.as_str()]);
}

#[test]
fn selecting_another_card_before_an_away_write_is_admitted_rejects_instead_of_retargeting() {
    let mut page = Page::new(Some(&kira()));
    page.wait(SAVE);
    let sol = run(page.h.create_card("Sol", r#"{"name":"Sol"}"#.into())).unwrap();
    page.track_writes();
    page.replace(NOTES, "For Kira only");
    page.while_selecting(sol.id.clone(), |page| {
        page.press(SAVE);
        page.press("settings-back");
        page.wait(ROUTE);
    });
    page.open();
    page.wait("emotion-calibration-stale");
    page.expect(NOTES, "For Kira only");
    assert!(page.disabled(SAVE));
    page.absent(&[SAVED]);
    page.press("emotion-calibration-discard");
    page.wait(SAVE);
    page.text("emotion-character", "Sol");
    page.expect(NOTES, "");
    assert!(page.written_ids().is_empty());
    assert_eq!(page.document(), kira());
    assert_eq!(run(page.h.export_card(&sol.id)).unwrap(), sol.document);
}

#[test]
fn a_display_model_change_before_save_forbids_applying_an_old_preset() {
    let mut fresh =
        json!({"name":"Kira", "extensions":{"airi":{"displayModelId":"preset-live2d-1"}}});
    let mut page = Page::new(Some(&fresh));
    page.wait(SAVE);
    page.press(APPLY);
    fresh["extensions"]["airi"]["active_state"] = json!({"displayModelId":"preset-vrm-1"});
    page.db()
        .execute(
            "UPDATE cards SET document = ?1 WHERE id = ?2",
            [&fresh.to_string(), &page.id],
        )
        .unwrap();
    page.track_writes();
    page.press(SAVE);
    page.wait("emotion-calibration-stale");
    page.expect(SMILE, "exp_01");
    assert!(page.disabled(SAVE));
    page.absent(&[SAVED]);
    page.press("emotion-calibration-discard");
    page.wait(SAVE);
    page.text(LABEL, "Model: preset-vrm-1");
    page.expect(SMILE, "Fun");
    assert!(page.written_ids().is_empty());
    assert_eq!(page.document(), fresh);
}

#[test]
fn held_clear_does_not_erase_an_incoming_characters_expression() {
    let mut page = Page::new(Some(&kira()));
    page.wait(SAVE);
    let other =
        json!({"name":"Sol", "extensions":{"airi":{"emotionMappings":{"smile":"Sunbeam"}}}});
    let sol = run(page.h.create_card("Sol", other.to_string())).unwrap();
    let key = "emotion-clear-mappings";
    page.focus(key);
    let (x, y) = page.ui.find(key).unwrap();
    page.ui.pointer_down(x, y);
    page.ui.frame(0.);
    assert!(page.ui.pressing());
    run(page
        .h
        .update::<CardsSettings>(move |settings| settings.active_card_id = sol.id))
    .unwrap();
    page.wait_for(SMILE, |field| field_value(field) == Some("Sunbeam"));
    page.ui.pointer_up(x, y);
    page.ui.frame(0.);
    page.text("emotion-character", "Sol");
    page.expect(SMILE, "Sunbeam");
    assert!(page.disabled(SAVE));
    page.press(key);
    page.expect(SMILE, "");
    assert!(!page.disabled(SAVE));
}
