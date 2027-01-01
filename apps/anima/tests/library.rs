// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::State;
use anima_core::settings::{CardsSettings, OnboardingSettings, SettingsSection};
use anima_runtime::{ProfilePaths, Runtime as Profile, RuntimeHandle};
use rune::rune_json::Value;
use rune::{Env, FileHandle, FileHandleProvider, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

#[path = "support/capture.rs"]
mod capture;

const SIZE: (f32, f32) = (1100.0, 900.0);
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

fn wait_for(rt: &mut Runtime<State>, predicate: impl Fn(&mut Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(DT);
        if predicate(rt) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "library action did not settle: {}",
            rt.accessibility_json()
        );
        std::thread::yield_now();
    }
}

fn has(rt: &Runtime<State>, key: &str) -> bool {
    node(&rt.accessibility_json(), key).is_some()
}

fn has_name(tree: &Value, name: &str) -> bool {
    tree.get("name").and_then(Value::as_str) == Some(name)
        || tree
            .get("children")
            .and_then(Value::as_array)
            .is_some_and(|children| children.iter().any(|child| has_name(child, name)))
}

trait Activate {
    fn activate(&mut self, key: &str);
}

impl Activate for Runtime<State> {
    fn activate(&mut self, key: &str) {
        assert!(has(self, key), "missing action {key}");
        let key = key.to_owned();
        self.update(move |_, tx| {
            tx.scroll_into_view(key.clone());
            tx.focus(key, true);
        });
        self.frame(DT);
        self.key(KeyEvent::from(Key::Enter));
        self.frame(DT);
    }
}

fn replace(rt: &mut Runtime<State>, key: &str, value: &str) {
    let key = key.to_owned();
    rt.update(move |_, tx| {
        tx.scroll_into_view(key.clone());
        tx.focus(key, true);
    });
    rt.frame(DT);
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Backspace));
    rt.frame(DT);
    if !value.is_empty() {
        rt.key(KeyEvent::from(Key::Text(value.into())));
    }
    rt.frame(DT);
}

fn start(scene: &str) -> Runtime<State> {
    let mut rt =
        anima_app::test_app(scene, SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, |rt| {
        rt.state.runtime_handle().is_some() && has(rt, "library-refresh")
    });
    rt
}

fn handle(rt: &Runtime<State>) -> RuntimeHandle {
    rt.state.runtime_handle().unwrap()
}

fn create_card(rt: &mut Runtime<State>, name: &str) -> String {
    rt.activate("card-new");
    replace(rt, "card-name", name);
    rt.activate("card-save");
    wait_for(rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let executor = tokio::runtime::Runtime::new().unwrap();
    executor
        .block_on(handle(rt).cards())
        .unwrap()
        .into_iter()
        .find(|card| card.name == name)
        .unwrap()
        .id
}

fn save_card(rt: &mut Runtime<State>) {
    rt.activate("card-save");
    wait_for(rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "library-status").is_some()
            && node(&tree, "library-working").is_none()
            && node(&tree, "library-loading").is_none()
    });
}

fn reopen_card(rt: &mut Runtime<State>, id: &str) {
    let row = format!("card-{id}");
    rt.activate("card-close");
    wait_for(rt, |rt| {
        has(rt, &row) && !has(rt, "library-working") && !has(rt, "library-loading")
    });
    rt.activate(&row);
    wait_for(rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
}

fn card_text<'a>(tree: &'a Value, key: &str) -> &'a str {
    node(tree, key)
        .and_then(|field| field.get("value"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("missing text for {key}"))
}

fn reveal_card_control(rt: &mut Runtime<State>, key: &'static str) -> [f32; 4] {
    rt.update(move |_, tx| {
        tx.instant();
        tx.scroll_into_view(key);
    });
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.);
    let elements = rt.elements();
    let control = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(key) && !el.exiting)
        .unwrap();
    assert!(
        !control.text_cut && control.rect[2] > 0. && control.rect[3] > 0.,
        "{key}"
    );
    for (visible, raw) in control.visible.into_iter().zip(control.rect) {
        assert!((visible - raw).abs() < 0.5, "clipped {key}");
    }
    control.rect
}

fn capture_card_prompt(rt: &mut Runtime<State>, name: &str) {
    reveal_card_control(rt, "card-system");
    capture::save(rt, "ANIMA_CM_CAPTURE_DIR", "card-system", name);
}

fn assert_vendor_token(document: &str) {
    static TOKEN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#""vendorId"\s*:\s*18446744073709551617\s*[,}]"#).unwrap()
    });
    assert!(TOKEN.is_match(document), "missing or rounded vendorId");
}

#[test]
fn create_edit_and_refresh_preserve_unknown_document_and_later_greetings() {
    let mut rt = start("cards");
    rt.activate("card-new");
    replace(&mut rt, "card-name", " Aria ");
    let source = r#"{
        "spec":"chara_card_v2", "data":{
            "name":"Original", "description":"before", "greetings":["first", "second", "third"],
            "systemPrompt":"Speak softly.", "system_prompt":"Inactive instruction",
            "extensions":{"vendor":{"vendorId":18446744073709551617,"nested":{"keep":["exact",3]}}}
        }, "unknownTopLevelKey":{"keep":true}
    }"#;
    replace(&mut rt, "card-document", source);
    save_card(&mut rt);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let created = executor.block_on(runtime.cards()).unwrap().remove(0);
    assert_eq!(created.name, "Aria");
    assert_vendor_token(&created.document);
    let original: serde_json::Value = serde_json::from_str(&created.document).unwrap();
    assert_eq!(original["data"]["name"], "Aria");
    assert_eq!(
        original["data"]["extensions"]["vendor"]["nested"]["keep"],
        json!(["exact", 3])
    );
    assert_eq!(original["unknownTopLevelKey"], json!({"keep":true}));
    let created_id = created.id;
    assert_eq!(
        card_text(&rt.accessibility_json(), "card-system"),
        "Speak softly."
    );
    replace(&mut rt, "card-greeting", "new first");
    replace(&mut rt, "card-description", "after");
    replace(&mut rt, "card-system", "Tell a quiet story.");
    replace(&mut rt, "card-name", "Iris");
    save_card(&mut rt);
    executor
        .block_on(handle(&rt).create_card(
            "Newer character",
            json!({"name":"Newer character"}).to_string(),
        ))
        .unwrap();
    rt.activate("library-refresh");
    assert!(
        rt.file_dialog().is_none(),
        "Refresh must not activate the file picker"
    );
    wait_for(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "library-loading").is_none()
            && node(&tree, "library-working").is_none()
            && has_name(&tree, "Newer character")
    });
    let cards = executor.block_on(handle(&rt).cards()).unwrap();
    assert_eq!(cards.len(), 2);
    let edited = cards.iter().find(|card| card.id == created_id).unwrap();
    assert_eq!(edited.name, "Iris");
    assert_vendor_token(&edited.document);
    let saved: serde_json::Value = serde_json::from_str(&edited.document).unwrap();
    assert_eq!(saved["data"]["name"], "Iris");
    assert_eq!(saved["data"]["systemPrompt"], "Tell a quiet story.");
    assert_eq!(saved["data"]["system_prompt"], "Inactive instruction");
    assert_eq!(
        saved["data"]["greetings"],
        json!(["new first", "second", "third"])
    );
    assert_eq!(saved["data"]["description"], "after");
    assert_eq!(saved["data"]["extensions"], original["data"]["extensions"]);
    assert_eq!(saved["unknownTopLevelKey"], original["unknownTopLevelKey"]);
    let tree = rt.accessibility_json();
    assert_eq!(
        node(&tree, "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Iris")
    );
    reopen_card(&mut rt, &created_id);
    assert_eq!(
        card_text(&rt.accessibility_json(), "card-system"),
        "Tell a quiet story."
    );
    capture_card_prompt(&mut rt, "cm1-desktop");
    replace(&mut rt, "card-system", "");
    save_card(&mut rt);
    reopen_card(&mut rt, &created_id);
    assert_eq!(card_text(&rt.accessibility_json(), "card-system"), "");
    let cleared = executor
        .block_on(runtime.card(&created_id))
        .unwrap()
        .unwrap();
    assert_vendor_token(&cleared.document);
    let cleared: serde_json::Value = serde_json::from_str(&cleared.document).unwrap();
    assert_eq!(cleared["data"]["systemPrompt"], "");
    assert_eq!(cleared["data"]["system_prompt"], "Inactive instruction");
}

#[test]
fn empty_greetings_hide_first_message_and_rejected_edits_keep_the_draft() {
    let size = (390., 844.);
    let mut rt =
        anima_app::test_app("cards", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
    wait_for(&mut rt, |rt| {
        has(rt, "card-new") && !has(rt, "library-loading")
    });
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    rt.activate("card-new");
    replace(&mut rt, "card-name", "June");
    let source = r#"{
        "name":"June", "first_mes":"Hidden greeting", "greetings":[],
        "system_prompt":"Describe the sea."
    }"#;
    replace(&mut rt, "card-document", source);
    save_card(&mut rt);
    let saved = executor.block_on(runtime.cards()).unwrap().remove(0);
    reopen_card(&mut rt, &saved.id);
    let tree = rt.accessibility_json();
    assert_eq!(card_text(&tree, "card-greeting"), "");
    assert_eq!(card_text(&tree, "card-system"), "Describe the sea.");
    capture_card_prompt(&mut rt, "cm1-narrow");

    // The raw draft adds a higher-priority prompt after the controls were opened.
    let draft = r#"{
        "name":"June", "first_mes":"Hidden greeting", "greetings":[42],
        "system_prompt":"Raw fallback", "systemPrompt":"Raw instruction",
        "vendorId":18446744073709551617
    }"#;
    replace(&mut rt, "card-document", draft);
    replace(&mut rt, "card-system", "Describe the lighthouse.");
    replace(&mut rt, "card-greeting", "Welcome ashore!");
    rt.activate("card-save");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "library-error").is_some());
    assert!(node(&tree, "library-status").is_none());
    assert_eq!(card_text(&tree, "card-document"), draft);
    assert_eq!(card_text(&tree, "card-greeting"), "Welcome ashore!");
    assert_eq!(card_text(&tree, "card-system"), "Describe the lighthouse.");
    assert_eq!(
        executor.block_on(runtime.card(&saved.id)).unwrap().unwrap(),
        saved
    );
    capture_card_prompt(&mut rt, "cm1-failed-draft");

    // Repair only the raw list. Both typed edits must still apply, including slot zero.
    replace(&mut rt, "card-document", &draft.replace("[42]", "[]"));
    save_card(&mut rt);
    let written = executor.block_on(runtime.card(&saved.id)).unwrap().unwrap();
    assert_vendor_token(&written.document);
    let edited: serde_json::Value = serde_json::from_str(&written.document).unwrap();
    assert_eq!(edited["first_mes"], "Hidden greeting");
    assert_eq!(edited["greetings"], json!(["Welcome ashore!"]));
    assert_eq!(edited["system_prompt"], "Raw fallback");
    assert_eq!(edited["systemPrompt"], "Describe the lighthouse.");
    reopen_card(&mut rt, &saved.id);
    let tree = rt.accessibility_json();
    assert_eq!(card_text(&tree, "card-system"), "Describe the lighthouse.");
    assert_eq!(card_text(&tree, "card-greeting"), "Welcome ashore!");

    let raw_only = r#"{  "name" : "June",    "vendorId":18446744073709551617,
        "system_prompt" : "Speak freely.", "first_mes" : "Hello!"  }"#;
    replace(&mut rt, "card-document", raw_only);
    save_card(&mut rt);
    let raw = executor.block_on(runtime.card(&saved.id)).unwrap().unwrap();
    assert_eq!(raw.document, raw_only);
    reopen_card(&mut rt, &saved.id);
    let tree = rt.accessibility_json();
    assert_eq!(card_text(&tree, "card-document"), raw_only);
    assert_eq!(card_text(&tree, "card-system"), "Speak freely.");
    assert_eq!(card_text(&tree, "card-greeting"), "Hello!");
}

const GENERATION_TOGGLE: &str = "card-generation-enabled";

#[test]
fn generation_overrides_require_explicit_activation_and_survive_reopen() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (size, viewport) in [(SIZE, "desktop"), ((390., 844.), "narrow")] {
        let mut rt = anima_app::test_app("cards", size)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.));
        wait_for(&mut rt, |rt| {
            has(rt, "card-new") && !has(rt, "library-loading")
        });
        let runtime = handle(&rt);
        rt.activate("card-new");
        let tree = rt.accessibility_json();
        let toggle = node(&tree, GENERATION_TOGGLE).unwrap();
        assert_eq!(toggle["role"].as_str(), Some("check-box"));
        assert_eq!(toggle["name"].as_str(), Some("Use generation overrides"));
        assert!(!checked(&tree, GENERATION_TOGGLE));
        replace(&mut rt, "card-name", "April");
        replace(&mut rt, "card-max-tokens", "128");
        replace(&mut rt, "card-temperature", "0.35");
        replace(&mut rt, "card-top-p", "0.9");
        save_card(&mut rt);
        let created = executor.block_on(runtime.cards()).unwrap().remove(0);
        let initial: serde_json::Value = serde_json::from_str(&created.document).unwrap();
        assert_eq!(
            initial.pointer("/extensions/airi/generation"),
            Some(&json!({"known":{"maxTokens":128,"temperature":0.35,"topP":0.9}}))
        );
        let id = created.id;
        let stored = || executor.block_on(runtime.card(&id)).unwrap().unwrap();
        reopen_card(&mut rt, &id);
        assert!(!checked(&rt.accessibility_json(), GENERATION_TOGGLE));

        let raw = r#"{ "name" : "April", "extensions":{"airi":{"generation":{
            "enabled":false, "provider":"other", "model":"card-model",
            "known":{"maxTokens":128,"temperature":0.2,"topP":0.9,"allowedTools":[]},
            "vendorId":18446744073709551617
        }}} }"#;
        replace(&mut rt, "card-document", raw);
        save_card(&mut rt);
        assert_eq!(stored().document, raw);
        replace(&mut rt, "card-temperature", "0.35");
        save_card(&mut rt);
        let disabled = stored();
        let mut expected: serde_json::Value = serde_json::from_str(raw).unwrap();
        expected["extensions"]["airi"]["generation"]["known"]["temperature"] = json!(0.35);
        assert_vendor_token(&disabled.document);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&disabled.document).unwrap(),
            expected
        );
        assert!(!checked(&rt.accessibility_json(), GENERATION_TOGGLE));

        rt.activate(GENERATION_TOGGLE);
        replace(&mut rt, "card-temperature", "NaN");
        rt.activate("card-save");
        let tree = rt.accessibility_json();
        assert!(node(&tree, "library-error").is_some());
        assert!(node(&tree, "library-status").is_none());
        assert!(checked(&tree, GENERATION_TOGGLE));
        assert_eq!(stored(), disabled);
        replace(&mut rt, "card-temperature", "0.35");

        // Repair returns the number to its baseline. Only the checkbox changes on both saves.
        for (active, suffix) in [(true, "on"), (false, "off")] {
            if !active {
                rt.activate(GENERATION_TOGGLE);
            }
            save_card(&mut rt);
            reopen_card(&mut rt, &id);
            let saved = stored();
            expected["extensions"]["airi"]["generation"]["enabled"] = json!(active);
            assert_vendor_token(&saved.document);
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&saved.document).unwrap(),
                expected
            );
            let [x, y, w, h] = reveal_card_control(&mut rt, GENERATION_TOGGLE);
            assert!(w >= 48. && h >= 48. && rt.find(GENERATION_TOGGLE).is_some());
            assert!(x >= 0. && y >= 0. && x + w <= size.0 + 0.5 && y + h <= size.1 + 0.5);
            let tree = rt.accessibility_json();
            assert_eq!(checked(&tree, GENERATION_TOGGLE), active);
            for (key, value) in [
                ("card-max-tokens", "128"),
                ("card-temperature", "0.35"),
                ("card-top-p", "0.9"),
            ] {
                assert_field(&tree, key, value);
            }
            capture::save(
                &mut rt,
                "ANIMA_CO_CAPTURE_DIR",
                GENERATION_TOGGLE,
                &format!("co1-{viewport}-{suffix}"),
            );
        }

        // A reverted toggle is no override, even when a different typed field is dirty.
        rt.activate(GENERATION_TOGGLE);
        assert!(checked(&rt.accessibility_json(), GENERATION_TOGGLE));
        rt.activate(GENERATION_TOGGLE);
        assert!(!checked(&rt.accessibility_json(), GENERATION_TOGGLE));
        let raw_on = raw.replace("\"enabled\":false", "\"enabled\":true");
        replace(&mut rt, "card-document", &raw_on);
        replace(&mut rt, "card-description", "A navigator");
        save_card(&mut rt);
        reopen_card(&mut rt, &id);
        let mixed = stored();
        let mut expected: serde_json::Value = serde_json::from_str(&raw_on).unwrap();
        expected["description"] = json!("A navigator");
        assert_vendor_token(&mixed.document);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&mixed.document).unwrap(),
            expected
        );
        assert!(checked(&rt.accessibility_json(), GENERATION_TOGGLE));
    }
}

#[test]
fn held_generation_toggle_cannot_enable_a_replacement_draft() {
    let mut rt = start("cards");
    rt.activate("card-new");
    replace(&mut rt, "card-name", "First draft");
    assert_field(&rt.accessibility_json(), "card-name", "First draft");
    reveal_card_control(&mut rt, GENERATION_TOGGLE);
    let (x, y) = rt.find(GENERATION_TOGGLE).unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    rt.activate("card-new");
    assert_field(&rt.accessibility_json(), "card-name", "");
    reveal_card_control(&mut rt, GENERATION_TOGGLE);
    assert_eq!(rt.find(GENERATION_TOGGLE), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(!checked(&rt.accessibility_json(), GENERATION_TOGGLE));
    rt.click(GENERATION_TOGGLE);
    rt.frame(DT);
    assert!(checked(&rt.accessibility_json(), GENERATION_TOGGLE));
}

#[test]
fn generation_edits_preserve_raw_changes_and_reject_invalid_drafts_before_saving() {
    let mut rt = start("cards");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let source = r#"{
        "spec": "chara_card_v3", "data": {"name": "Aria", "extensions": {"airi": {
            "generation": {
                "enabled": true, "provider": "saved",
                "known": {"maxTokens": 256, "temperature": 0.3, "topP": 0.9,
                    "contextWidth": 4096, "allowedTools": [], "vendor": "retain",
                    "vendorId": 18446744073709551617},
                "compaction": {"strategy": "winnow", "minKeepTurns": 2}
            }
        }}}
    }"#;
    rt.activate("card-new");
    replace(&mut rt, "card-name", "Aria");
    replace(&mut rt, "card-document", source);
    rt.activate("card-save");
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let saved = executor.block_on(runtime.cards()).unwrap().remove(0);
    let tree = rt.accessibility_json();
    for (key, value) in [
        ("card-max-tokens", "256"),
        ("card-temperature", "0.3"),
        ("card-top-p", "0.9"),
        ("card-context-width", "4096"),
        ("card-compaction", "winnow"),
    ] {
        assert!(
            node(&tree, key).unwrap().to_string().contains(value),
            "{key}"
        );
    }
    let draft = source.replace("\"topP\": 0.9", "\"topP\": 0.7");
    replace(&mut rt, "card-document", &draft);
    replace(&mut rt, "card-max-tokens", "512");
    replace(&mut rt, "card-temperature", "NaN");
    replace(&mut rt, "card-context-width", "");
    rt.activate("card-save");
    assert!(has(&rt, "library-error"));
    assert!(!has(&rt, "library-status"));
    assert_eq!(card_text(&rt.accessibility_json(), "card-document"), draft);
    assert_eq!(
        executor.block_on(runtime.card(&saved.id)).unwrap().unwrap(),
        saved
    );
    replace(&mut rt, "card-temperature", "0.5");
    replace(&mut rt, "card-compaction", "invented");
    rt.activate("card-save");
    assert!(has(&rt, "library-error"));
    assert_eq!(
        executor.block_on(runtime.card(&saved.id)).unwrap().unwrap(),
        saved
    );
    replace(&mut rt, "card-compaction", "prune");
    rt.activate("card-save");
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working")
    });
    let mut document: serde_json::Value = serde_json::from_str(source).unwrap();
    let generation = &mut document["data"]["extensions"]["airi"]["generation"];
    generation["known"]["maxTokens"] = json!(512);
    generation["known"]["topP"] = json!(0.7);
    generation["known"]["temperature"] = json!(0.5);
    generation["known"]
        .as_object_mut()
        .unwrap()
        .remove("contextWidth");
    generation["compaction"]["strategy"] = json!("prune");
    let edited = executor.block_on(runtime.card(&saved.id)).unwrap().unwrap();
    assert_vendor_token(&edited.document);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&edited.document).unwrap(),
        document
    );
    replace(&mut rt, "card-compaction", "");
    rt.activate("card-save");
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working")
    });
    let edited = executor.block_on(runtime.card(&saved.id)).unwrap().unwrap();
    assert_vendor_token(&edited.document);
    let edited: serde_json::Value = serde_json::from_str(&edited.document).unwrap();
    assert_eq!(
        edited.pointer("/data/extensions/airi/generation/compaction"),
        Some(&json!({"minKeepTurns": 2}))
    );
}

#[test]
fn stage_changes_block_stale_outfit_and_editor_writes_without_discarding_the_draft() {
    let mut rt = start("cards");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let original = json!({"spec":"chara_card_v3", "data":{
        "name":"Mira", "extensions":{"airi":{"outfits":[{"id":"formal"}]}}
    }});
    rt.activate("card-new");
    replace(&mut rt, "card-name", "Mira");
    replace(&mut rt, "card-document", &original.to_string());
    rt.activate("card-save");
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let id = executor.block_on(runtime.cards()).unwrap().remove(0).id;
    rt.update(|s, _| s.navigate(anima_app::Screen::Stage));
    let newer = executor
        .block_on(runtime.set_card_background(&id, "forest"))
        .unwrap();
    rt.update(|s, _| s.navigate(anima_app::Screen::Cards));
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-loading")
    });
    replace(&mut rt, "card-description", "Unsaved edits");
    for action in ["card-outfit-0", "card-save"] {
        rt.activate(action);
        wait_for(&mut rt, |rt| !has(rt, "library-working"));
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, "library-error")
                .unwrap()
                .to_string()
                .contains("changed")
        );
        assert!(node(&tree, "library-status").is_none());
        assert!(
            node(&tree, "card-description")
                .unwrap()
                .to_string()
                .contains("Unsaved edits")
        );
        assert_eq!(
            executor.block_on(runtime.card(&id)).unwrap(),
            Some(newer.clone())
        );
    }
    rt.activate("card-close");
    rt.activate(&format!("card-{id}"));
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    replace(&mut rt, "card-description", "Reapplied");
    rt.activate("card-save");
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working")
    });
    let document: serde_json::Value =
        serde_json::from_str(&executor.block_on(runtime.export_card(&id)).unwrap()).unwrap();
    assert_eq!(document["data"]["description"], "Reapplied");
    for airi in [
        &document["extensions"]["airi"],
        &document["data"]["extensions"]["airi"],
    ] {
        assert_eq!(airi["active_state"]["activeBackgroundId"], "forest");
        assert_eq!(airi["modules"]["activeBackgroundId"], "forest");
    }
}

#[test]
fn invalid_card_document_and_blank_name_never_change_storage() {
    let mut rt = start("cards");
    rt.activate("card-new");
    replace(&mut rt, "card-name", "Unwritten");
    replace(&mut rt, "card-document", "[1,2,3]");
    rt.activate("card-save");
    assert!(has(&rt, "library-error"));
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert!(executor.block_on(handle(&rt).cards()).unwrap().is_empty());
    replace(&mut rt, "card-document", r#"{"name":"Unwritten"}"#);
    replace(&mut rt, "card-name", " ");
    rt.activate("card-save");
    assert!(has(&rt, "library-error"));
    assert!(executor.block_on(handle(&rt).cards()).unwrap().is_empty());
    replace(&mut rt, "card-name", "Unwritten");
    rt.activate("card-save");
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let saved = executor.block_on(handle(&rt).cards()).unwrap().remove(0);
    replace(&mut rt, "card-name", "");
    rt.activate("card-save");
    assert!(has(&rt, "library-error"));
    assert_eq!(
        executor
            .block_on(handle(&rt).card(&saved.id))
            .unwrap()
            .unwrap(),
        saved
    );
}

fn checked(tree: &Value, key: &str) -> bool {
    node(tree, key)
        .unwrap()
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|state| state.as_str() == Some("checked")))
}

#[test]
fn chat_like_reconciles_the_retained_character_draft_on_return() {
    let mut rt = start("cards");
    let id = create_card(&mut rt, "Alpha");
    replace(&mut rt, "card-description", "Unsubmitted description");
    rt.activate("card-chat");
    wait_for(&mut rt, |rt| has(rt, "chat-style"));
    rt.activate("chat-style");
    wait_for(&mut rt, |rt| enabled(&rt.accessibility_json(), "chat-like"));
    rt.activate("chat-like");
    wait_for(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        enabled(&tree, "chat-like") && checked(&tree, "chat-like")
    });
    rt.update(|s, _| s.navigate(anima_app::Screen::Cards));
    wait_for(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        enabled(&tree, "card-liked") && checked(&tree, "card-liked")
    });
    let tree = rt.accessibility_json();
    assert!(!checked(&tree, "card-bookmarked"));
    assert!(
        node(&tree, "card-description")
            .unwrap()
            .to_string()
            .contains("Unsubmitted description")
    );
    rt.activate("card-save");
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working")
    });
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    assert!(executor.block_on(runtime.card_metadata(&id)).unwrap().liked);
    assert!(checked(&rt.accessibility_json(), "card-liked"));
    let saved = executor.block_on(runtime.card(&id)).unwrap().unwrap();
    assert!(saved.document.contains("Unsubmitted description"));
}

#[test]
fn detached_chat_bookmark_refreshes_the_dirty_editor_and_survives_library_like() {
    use anima_runtime::settings::{ChatWindowMode, ChatWindowPlacement, ChatWindowSettings};

    // Start with Free placement: interactive Detach awaits a native first frame
    // that Rune headless does not emit. Opening Chat still creates the real window.
    let root = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = profile.handle();
    executor.block_on(runtime.skip_onboarding()).unwrap();
    executor
        .block_on(runtime.update::<ChatWindowSettings>(|window| {
            window.mode = ChatWindowMode::Floating;
            window.placement = ChatWindowPlacement::Free;
        }))
        .unwrap();
    let mut rt = anima_app::test_app_with_runtime("cards", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, |rt| has(rt, "card-new"));
    let id = create_card(&mut rt, "Alpha");
    let original = executor.block_on(runtime.card(&id)).unwrap().unwrap();
    replace(&mut rt, "card-description", "Unsubmitted description");
    rt.activate("card-chat");
    wait_for(&mut rt, |rt| {
        rt.shared_window_keys().contains(&"conversation")
    });
    rt.update(|s, _| s.navigate(anima_app::Screen::Cards));
    wait_for(&mut rt, |rt| {
        !has(rt, "library-loading") && enabled(&rt.accessibility_json(), "card-bookmarked")
    });
    rt.with_window("conversation", |chat| {
        chat.frame(DT);
        chat.activate("chat-style");
    })
    .unwrap();
    wait_for(&mut rt, |rt| {
        rt.with_window("conversation", |chat| {
            chat.frame(DT);
            enabled(&chat.accessibility_json(), "chat-bookmark")
        })
        .unwrap()
    });
    let tree = rt.accessibility_json();
    assert!(!checked(&tree, "card-liked") && !checked(&tree, "card-bookmarked"));

    // No re-entry or manual refresh after the detached action. The editor must
    // display its new sibling value before any local write can reconcile it.
    rt.with_window("conversation", |chat| chat.activate("chat-bookmark"))
        .unwrap();
    wait_for(&mut rt, |rt| {
        checked(&rt.accessibility_json(), "card-bookmarked")
    });
    let tree = rt.accessibility_json();
    assert!(!checked(&tree, "card-liked"));
    assert!(
        node(&tree, "card-description")
            .unwrap()
            .to_string()
            .contains("Unsubmitted description")
    );
    rt.activate("card-liked");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    let tree = rt.accessibility_json();
    assert!(checked(&tree, "card-liked") && checked(&tree, "card-bookmarked"));
    let pair = executor.block_on(runtime.card_metadata(&id)).unwrap();
    assert!(pair.liked && pair.bookmarked);
    assert_eq!(
        executor.block_on(runtime.card(&id)).unwrap().unwrap(),
        original
    );
}

#[test]
fn held_like_cannot_toggle_a_replaced_flag_while_editing() {
    let mut rt = start("cards");
    let id = create_card(&mut rt, "Alpha");
    replace(&mut rt, "card-description", "Unsubmitted description");
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view("card-liked");
    });
    rt.frame(DT);
    let (x, y) = rt.find("card-liked").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());

    // A detached Chat changes the same flag twice before pointer-up. The
    // label and position are identical again, but the press is obsolete.
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    for liked in [true, false] {
        executor
            .block_on(runtime.set_card_flag(&id, anima_runtime::cards::CardFlag::Liked(liked)))
            .unwrap();
        wait_for(&mut rt, |rt| {
            checked(&rt.accessibility_json(), "card-liked") == liked
        });
    }
    assert_eq!(rt.find("card-liked"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(!has(&rt, "library-working"));
    assert!(!checked(&rt.accessibility_json(), "card-liked"));
    assert!(!executor.block_on(runtime.card_metadata(&id)).unwrap().liked);
    rt.click("card-liked");
    wait_for(&mut rt, |rt| {
        !has(rt, "library-working") && checked(&rt.accessibility_json(), "card-liked")
    });
    assert!(executor.block_on(runtime.card_metadata(&id)).unwrap().liked);
    assert!(
        node(&rt.accessibility_json(), "card-description")
            .unwrap()
            .to_string()
            .contains("Unsubmitted description")
    );
}

#[test]
fn library_flag_updates_preserve_a_newer_sibling_and_reconcile_both_controls() {
    let mut rt = start("cards");
    let id = create_card(&mut rt, "Alpha");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let original = executor.block_on(runtime.card(&id)).unwrap().unwrap();
    replace(&mut rt, "card-description", "Unsubmitted description");

    // Another view bookmarks Alpha while both local checkboxes are clear. After
    // Like reconciles them, the other view unlikes Alpha while both are checked.
    for (action, expected) in [("card-liked", true), ("card-bookmarked", false)] {
        rt.update(move |_, tx| {
            tx.scroll_into_view(action);
            tx.focus(action, true);
        });
        rt.frame(DT);
        executor
            .block_on(runtime.set_card_metadata(
                &id,
                anima_store::CardMetadata {
                    liked: false,
                    bookmarked: true,
                },
            ))
            .unwrap();
        // Submit against the still-rendered pair before the next frame
        // can apply the other view's invalidation and replace this control.
        rt.key(KeyEvent::from(Key::Enter));
        wait_for(&mut rt, |rt| !has(rt, "library-working"));
        let tree = rt.accessibility_json();
        assert!(node(&tree, "library-error").is_none());
        let flags = executor.block_on(runtime.card_metadata(&id)).unwrap();
        assert_eq!((flags.liked, flags.bookmarked), (expected, expected));
        for key in ["card-liked", "card-bookmarked"] {
            assert_eq!(checked(&tree, key), expected, "{key} after {action}");
        }
        assert!(
            node(&tree, "card-description")
                .unwrap()
                .to_string()
                .contains("Unsubmitted description")
        );
        assert_eq!(
            executor.block_on(runtime.card(&id)).unwrap().unwrap(),
            original
        );
    }
}

#[test]
fn quit_drains_a_character_flag_write_after_the_editor_is_replaced() {
    let (root, db, mut rt) = card_library(SIZE, CARD_ONE);
    let paths = ProfilePaths::preview(root.path()).unwrap();
    rt.activate("card-card-1");
    wait_for(&mut rt, |rt| {
        enabled(&rt.accessibility_json(), "card-liked")
    });
    let ownership = ownership_probe(&paths);
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    rt.activate("card-liked");
    assert!(has(&rt, "library-working"));
    // Entering Sessions replaces the Cards editor and its request identity.
    rt.update(|s, _| s.navigate(anima_app::Screen::Sessions));
    rt.frame(DT);
    assert_eq!(rt.state.screen, anima_app::Screen::Sessions);
    assert!(!has(&rt, "card-detail"));
    rt.request_quit(rune::QuitReason::User);
    rt.frame(DT);
    assert!(rt.state.runtime_handle().is_some(), "Quit abandoned Like");
    db.execute_batch("COMMIT").unwrap();
    drop(db);
    let reopened = reopen_after_quit(&mut rt, &paths, ownership);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let pair = executor
        .block_on(reopened.handle().card_metadata("card-1"))
        .unwrap();
    assert!(pair.liked && !pair.bookmarked);
    executor.block_on(reopened.shutdown()).unwrap();
}

#[test]
fn metadata_is_independent_of_unsaved_document_and_persists_on_reopen() {
    let mut rt = start("cards");
    let id = create_card(&mut rt, "Aria");
    replace(&mut rt, "card-description", "private draft");
    rt.activate("card-liked");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    rt.activate("card-bookmarked");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    rt.activate("card-close");
    rt.activate(&format!("card-{id}"));
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let executor = tokio::runtime::Runtime::new().unwrap();
    let metadata = executor.block_on(handle(&rt).card_metadata(&id)).unwrap();
    assert!(metadata.liked && metadata.bookmarked);
    let saved = executor.block_on(handle(&rt).card(&id)).unwrap().unwrap();
    assert!(!saved.document.contains("private draft"));
    let tree = rt.accessibility_json();
    for key in ["card-liked", "card-bookmarked"] {
        assert!(
            node(&tree, key)
                .unwrap()
                .get("states")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .any(|state| state.as_str() == Some("checked"))
        );
    }
}

#[test]
fn chat_pick_does_not_persist_stage_selection_but_explicit_activation_does() {
    let mut rt = start("cards");
    let id = create_card(&mut rt, "Chat only");
    rt.activate("card-chat");
    wait_for(&mut rt, |rt| rt.state.screen == anima_app::Screen::Chat);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let before = executor
        .block_on(handle(&rt).settings::<CardsSettings>())
        .unwrap();
    assert!(before.active_card_id.is_empty());
    rt.update(|s, _| s.navigate(anima_app::Screen::Cards));
    wait_for(&mut rt, |rt| has(rt, "library-refresh"));
    if !has(&rt, "card-detail") {
        rt.activate(&format!("card-{id}"));
        wait_for(&mut rt, |rt| {
            has(rt, "card-detail") && !has(rt, "library-working")
        });
    }
    rt.activate("card-activate");
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working")
    });
    assert_eq!(
        executor
            .block_on(handle(&rt).settings::<CardsSettings>())
            .unwrap()
            .active_card_id,
        id
    );
}

#[test]
fn cancel_and_confirm_deletion_target_only_the_selected_card() {
    let mut rt = start("cards");
    let first = create_card(&mut rt, "Keep");
    rt.activate("card-delete");
    assert!(has(&rt, "library-delete-confirmation"));
    rt.activate("library-delete-cancel");
    let second = create_card(&mut rt, "Remove");
    rt.activate("card-delete");
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert_eq!(executor.block_on(handle(&rt).cards()).unwrap().len(), 2);
    rt.activate("library-delete-confirm");
    wait_for(&mut rt, |rt| {
        !has(rt, "library-working") && !has(rt, "library-delete-confirmation")
    });
    assert!(
        executor
            .block_on(handle(&rt).card(&first))
            .unwrap()
            .is_some()
    );
    assert!(
        executor
            .block_on(handle(&rt).card(&second))
            .unwrap()
            .is_none()
    );
    assert!(has(&rt, &format!("card-{first}")));
    assert!(!has(&rt, &format!("card-{second}")));
    rt.activate(&format!("card-{first}"));
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    rt.activate("card-delete");
    rt.activate("library-delete-confirm");
    wait_for(&mut rt, |rt| {
        !has(rt, "library-working")
            && !has(rt, "library-delete-confirmation")
            && has(rt, "library-empty")
    });
    assert!(executor.block_on(handle(&rt).cards()).unwrap().is_empty());
}

fn card_library(
    size: (f32, f32),
    cards: &[(&str, &str)],
) -> (tempfile::TempDir, rusqlite::Connection, Runtime<State>) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    for &(id, name) in cards {
        db.execute(
            "insert into cards(id,name,document,created_at,updated_at) values (?1,?2,?3,1,1)",
            rusqlite::params![id, name, json!({"name": name}).to_string()],
        )
        .unwrap();
    }
    let mut rt = anima_app::test_app_with_runtime("cards", size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    let first = format!("card-{}", cards[0].0);
    wait_for(&mut rt, |rt| has(rt, &first) && !has(rt, "library-loading"));
    (root, db, rt)
}

const CARD_ONE: &[(&str, &str)] = &[("card-1", "Card One")];
const DELETE_ONE: &str = "library-delete-card-card-1";
const WARNING_ONE: &str = "Delete \"Card One\" (card-1)? This cannot be undone.";

#[test]
fn card_row_delete_cancel_keeps_both_characters() {
    for size in [(390.0, 844.0), SIZE] {
        let (_root, _db, mut rt) = card_library(size, &[("other", "Card One"), CARD_ONE[0]]);
        let executor = tokio::runtime::Runtime::new().unwrap();
        let before = executor.block_on(handle(&rt).cards()).unwrap();
        let elements = rt.elements();
        let [open, delete] = ["card-card-1", DELETE_ONE].map(|key| {
            let button = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key) && !el.exiting)
                .unwrap();
            let [x, y, w, h] = button.rect;
            assert!(w >= 48.0 && h >= 48.0 && x + w <= size.0 && y + h <= size.1);
            for (visible, raw) in button.visible.into_iter().zip(button.rect) {
                assert!((visible - raw).abs() < 0.5, "clipped {key}");
            }
            button.rect
        });
        assert!(open[0] + open[2] <= delete[0] || open[1] + open[3] <= delete[1]);
        assert!(has_name(
            node(&rt.accessibility_json(), DELETE_ONE).unwrap(),
            "Delete Card One (card-1)"
        ));
        rt.click(DELETE_ONE);
        assert!(has_name(&rt.accessibility_json(), WARNING_ONE));
        rt.click("library-delete-cancel");
        for key in [Key::Escape, Key::BrowserBack] {
            rt.activate(DELETE_ONE);
            assert!(has(&rt, "library-delete-confirmation"));
            rt.key(KeyEvent::from(key));
            rt.frame(DT);
            assert!(!has(&rt, "library-delete-confirmation"));
        }
        rt.activate(DELETE_ONE);
        assert!(rt.back_gesture(rune::BackGestureEvent::Committed));
        rt.frame(DT);
        assert!(!has(&rt, "library-delete-confirmation") && !has(&rt, "card-detail"));
        assert!(has(&rt, "card-card-1") && has(&rt, "card-other"));
        assert!(!has(&rt, "library-status") && !has(&rt, "library-working"));
        assert_eq!(executor.block_on(handle(&rt).cards()).unwrap(), before);
    }
}

#[test]
fn card_row_delete_preserves_another_editors_draft() {
    let (_root, _db, mut rt) = card_library(
        SIZE,
        &[("other", "Neko Alpha"), ("neko-alpha", "Neko Alpha")],
    );
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let saved = executor.block_on(runtime.card("other")).unwrap().unwrap();
    let flags = anima_store::CardMetadata {
        liked: true,
        bookmarked: true,
    };
    let conversation = executor.block_on(async {
        runtime.set_card_metadata("other", flags).await.unwrap();
        runtime
            .set_card_metadata("neko-alpha", flags)
            .await
            .unwrap();
        runtime
            .update::<CardsSettings>(|s| s.active_card_id = "neko-alpha".into())
            .await
            .unwrap();
        let session = runtime.create_session("Alpha history").await.unwrap();
        runtime
            .set_session_character(&session.id, "neko-alpha")
            .await
            .unwrap();
        session.id
    });
    rt.activate("card-other");
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    replace(&mut rt, "card-name", "An unsaved name");
    replace(&mut rt, "library-search", "Neko");
    rt.activate("library-delete-card-neko-alpha");
    let tree = rt.accessibility_json();
    assert!(has_name(
        &tree,
        "Delete \"Neko Alpha\" (neko-alpha)? This cannot be undone."
    ));
    assert!(has_name(
        &tree,
        "This removes the character and its library flags. Conversations stay."
    ));
    assert!(
        executor
            .block_on(runtime.card("neko-alpha"))
            .unwrap()
            .is_some()
    );
    rt.activate("library-delete-confirm");
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working")
    });
    let tree = rt.accessibility_json();
    assert!(has_name(
        node(&tree, "library-status").unwrap(),
        "Deleted \"Neko Alpha\"."
    ));
    assert!(node(&tree, "card-neko-alpha").is_none() && node(&tree, "card-other").is_some());
    assert!(
        node(&tree, "card-name")
            .unwrap()
            .to_string()
            .contains("An unsaved name")
    );
    assert!(
        node(&tree, "library-search")
            .unwrap()
            .to_string()
            .contains("Neko")
    );
    executor.block_on(async {
        assert_eq!(runtime.cards().await.unwrap(), [saved]);
        assert_eq!(runtime.card_metadata("other").await.unwrap(), flags);
        assert_eq!(
            runtime.card_metadata("neko-alpha").await.unwrap(),
            anima_store::CardMetadata::default()
        );
        assert!(
            runtime
                .settings::<CardsSettings>()
                .await
                .unwrap()
                .active_card_id
                .is_empty()
        );
        assert_eq!(
            runtime.session(&conversation).await.unwrap().unwrap().title,
            "Alpha history"
        );
    });
    rt.activate("card-save");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    assert_eq!(
        executor
            .block_on(runtime.card("other"))
            .unwrap()
            .unwrap()
            .name,
        "An unsaved name"
    );
}

#[test]
fn card_row_delete_keeps_the_loaded_page_and_search() {
    let (_root, db, mut rt) = card_library(SIZE, &[CARD_ONE[0], ("card-2", "Card Two")]);
    db.execute_batch(
        "with recursive filler(n) as (values(1) union all select n+1 from filler where n<200)
         insert into cards(id,name,document,created_at,updated_at)
         select 'newer-'||n,'Newer','{\"name\":\"Newer\"}',1,2 from filler;",
    )
    .unwrap();
    rt.activate("library-refresh");
    wait_for(&mut rt, |rt| {
        has(rt, "library-load-more") && !has(rt, "library-loading")
    });
    replace(&mut rt, "library-search", "Card");
    assert!(has(&rt, "library-no-matches"));
    rt.activate("library-load-more");
    wait_for(&mut rt, |rt| has(rt, DELETE_ONE) && has(rt, "card-card-2"));
    rt.activate(DELETE_ONE);
    rt.activate("library-delete-confirm");
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-loading")
    });
    assert!(!has(&rt, DELETE_ONE) && !has(&rt, "library-load-more"));
    assert!(has(&rt, "card-card-2") && !has(&rt, "card-newer-1"));
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert!(
        executor
            .block_on(handle(&rt).card("card-1"))
            .unwrap()
            .is_none()
    );
    assert!(
        executor
            .block_on(handle(&rt).card("newer-1"))
            .unwrap()
            .is_some()
    );
}

#[test]
fn card_row_delete_held_confirmation_cannot_authorize_a_reopened_request() {
    let (_root, _db, mut rt) = card_library(SIZE, CARD_ONE);
    rt.activate("card-new");
    replace(&mut rt, "card-name", "Still writing");
    rt.activate("library-import-file");
    wait_for(&mut rt, |rt| rt.file_dialog().is_some());
    assert!(!enabled(&rt.accessibility_json(), DELETE_ONE));
    rt.resolve_file_dialog_handle(None).unwrap();
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    rt.activate(DELETE_ONE);
    let (x, y) = rt.find("library-delete-confirm").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    rt.activate("library-delete-cancel");
    assert!(!has(&rt, "library-delete-confirmation"));
    rt.activate(DELETE_ONE);
    assert_eq!(rt.find("library-delete-confirm"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(has(&rt, "library-delete-confirmation") && !has(&rt, "library-working"));
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert!(
        executor
            .block_on(handle(&rt).card("card-1"))
            .unwrap()
            .is_some()
    );
    rt.click("library-delete-confirm");
    wait_for(&mut rt, |rt| {
        has(rt, "library-empty") && !has(rt, "library-working")
    });
    assert!(has(&rt, "card-editor"));
    assert!(
        node(&rt.accessibility_json(), "card-name")
            .unwrap()
            .to_string()
            .contains("Still writing")
    );
    assert!(executor.block_on(handle(&rt).cards()).unwrap().is_empty());
}

#[test]
fn card_row_delete_reports_already_gone() {
    let (_root, db, mut rt) = card_library(SIZE, CARD_ONE);
    rt.activate("card-card-1");
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    rt.activate(DELETE_ONE);
    assert_eq!(
        db.execute("delete from cards where id='card-1'", [])
            .unwrap(),
        1
    );
    rt.activate("library-delete-confirm");
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && has(rt, "library-empty")
    });
    let tree = rt.accessibility_json();
    assert!(has_name(
        node(&tree, "library-status").unwrap(),
        "\"Card One\" was already gone."
    ));
    assert!(node(&tree, "library-error").is_none() && node(&tree, "library-empty").is_some());
    assert!(node(&tree, "card-card-1").is_none() && node(&tree, "card-detail").is_none());
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert!(
        executor
            .block_on(handle(&rt).card("card-1"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn card_row_delete_denial_preserves_flags_and_allows_retry() {
    let (_root, db, mut rt) = card_library(SIZE, &[CARD_ONE[0], ("other", "Other")]);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let flags = anima_store::CardMetadata {
        liked: true,
        bookmarked: false,
    };
    executor
        .block_on(runtime.set_card_metadata("card-1", flags))
        .unwrap();
    let saved = executor.block_on(runtime.card("card-1")).unwrap().unwrap();
    rt.activate("card-card-1");
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    replace(&mut rt, "card-name", "Draft name");
    rt.activate(DELETE_ONE);
    assert!(has_name(&rt.accessibility_json(), WARNING_ONE));
    db.execute_batch(
        "create trigger deny_flags before delete on card_metadata
         begin select raise(abort, 'PRIVATE-SQL-DETAIL'); end;
         update cards set name='Out of band' where id='other';",
    )
    .unwrap();
    rt.activate("library-delete-confirm");
    wait_for(&mut rt, |rt| {
        has(rt, "library-error") && !has(rt, "library-working")
    });
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "library-error")
            .unwrap()
            .to_string()
            .contains("The character was not deleted.")
    );
    assert!(!tree.to_string().contains("PRIVATE-SQL-DETAIL"));
    assert!(node(&tree, "library-status").is_none() && node(&tree, "library-loading").is_none());
    assert!(has_name(node(&tree, "card-card-1").unwrap(), "Card One"));
    assert!(has_name(node(&tree, "card-other").unwrap(), "Other"));
    assert!(
        node(&tree, "card-name")
            .unwrap()
            .to_string()
            .contains("Draft name")
    );
    assert_eq!(
        executor.block_on(runtime.card("card-1")).unwrap(),
        Some(saved)
    );
    assert_eq!(
        executor.block_on(runtime.card_metadata("card-1")).unwrap(),
        flags
    );
    db.execute_batch("drop trigger deny_flags;").unwrap();
    rt.activate(DELETE_ONE);
    assert!(has_name(&rt.accessibility_json(), WARNING_ONE));
    assert!(!has(&rt, "library-error"));
    rt.activate("library-delete-confirm");
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working")
    });
    assert!(has_name(&rt.accessibility_json(), "Deleted \"Card One\"."));
    assert!(!has(&rt, "card-detail") && !has(&rt, "card-card-1") && !has(&rt, "library-error"));
    assert!(executor.block_on(runtime.card("card-1")).unwrap().is_none());
    assert_eq!(
        executor.block_on(runtime.card_metadata("card-1")).unwrap(),
        anima_store::CardMetadata::default()
    );
}

#[test]
fn card_row_delete_rejects_blank_and_noncanonical_ids() {
    let (_root, _db, mut rt) = card_library(
        SIZE,
        &[
            CARD_ONE[0],
            ("", "Blank"),
            ("  ", "Spaces"),
            (" card-1 ", "Alias"),
        ],
    );
    let tree = rt.accessibility_json();
    for id in ["", "  ", " card-1 "] {
        let delete = format!("library-delete-card-{id}");
        assert!(node(&tree, &delete).is_some() && !enabled(&tree, &delete));
        assert!(!enabled(&tree, &format!("card-{id}")));
        rt.activate(&delete);
        assert!(!has(&rt, "library-delete-confirmation") && !has(&rt, "card-detail"));
    }
    assert!(enabled(&tree, DELETE_ONE));
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert_eq!(
        executor
            .block_on(handle(&rt).card("card-1"))
            .unwrap()
            .unwrap()
            .name,
        "Card One"
    );
}

fn open_card_export(rt: &mut Runtime<State>) {
    rt.activate("card-export");
    wait_for(rt, |rt| rt.file_dialog().is_some());
}

const EXPORT_JSON: &str = r#"{
  "spec": "chara_card_v3", "spec_version": "3.0", "opaque": 18446744073709551619,
  "data": {"name": "ReLU — こんにちは", "extensions": {"vendor": [true, null, "雪"]}}
}
"#;

fn selected_export_card(id: &str) -> (tempfile::TempDir, Runtime<State>) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    {
        let db = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
        let repo = anima_store::CardRepo::new(db);
        repo.insert(id, EXPORT_JSON, "Selected listing").unwrap();
        repo.insert("other-id", r#"{"name":"Other"}"#, "Other")
            .unwrap();
    }
    let profile = Profile::open(paths).unwrap();
    let mut rt = anima_app::test_app_with_runtime("cards", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    let row = format!("card-{id}");
    wait_for(&mut rt, |rt| has(rt, &row) && has(rt, "card-other-id"));
    rt.activate(&row);
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    (root, rt)
}

#[test]
fn chosen_card_destination_receives_the_saved_snapshot_and_reports_its_path() {
    let (_root, mut rt) = selected_export_card("card-1");
    let directory = tempfile::tempdir().unwrap();
    let destination = directory.path().join("companion.json");
    replace(&mut rt, "card-description", "unsaved description");
    rt.activate("card-liked");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    open_card_export(&mut rt);
    assert_eq!(
        rt.file_dialog().unwrap().1.file_name.as_deref(),
        Some("card-1.json")
    );
    // A saved edit made while choosing a destination belongs to the next export.
    let executor = tokio::runtime::Runtime::new().unwrap();
    let newer = executor
        .block_on(handle(&rt).update_card("card-1", None, r#"{"name":"Later"}"#.into()))
        .unwrap();
    assert!(!destination.exists());
    rt.resolve_file_dialog_handle(Some(FileHandle::from_path(destination.clone())))
        .unwrap();
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working")
    });
    assert_eq!(std::fs::read(&destination).unwrap(), EXPORT_JSON.as_bytes());
    let tree = rt.accessibility_json();
    assert!(has_name(
        node(&tree, "library-status").unwrap(),
        &format!(
            "Saved document exported. Unsaved edits were not included. Saved to: {}",
            destination.display()
        )
    ));
    assert!(
        node(&tree, "card-description")
            .unwrap()
            .to_string()
            .contains("unsaved description")
    );
    assert_eq!(
        executor.block_on(handle(&rt).card("card-1")).unwrap(),
        Some(newer)
    );
    assert!(
        executor
            .block_on(handle(&rt).card_metadata("card-1"))
            .unwrap()
            .liked
    );
    assert!(rt.file_dialog().is_none());
    assert!(!has(&rt, "library-error"));
}

#[test]
fn native_card_save_offers_the_selected_id_and_json_mime_and_reports_the_written_location() {
    let (_root, mut rt) = selected_export_card("card-1");
    let directory = tempfile::tempdir().unwrap();
    let destination = directory.path().join("card-1.json");
    open_card_export(&mut rt);
    let (kind, options) = rt.file_dialog().unwrap();
    assert_eq!(kind, rune::FileDialogKind::Save);
    assert!(rt.file_dialog_handles());
    assert_eq!(options.file_name.as_deref(), Some("card-1.json"));
    assert_eq!(options.filters.len(), 1);
    assert_eq!(options.filters[0].1, ["json", "application/json"]);
    assert!(!options.add_to_recent);
    rt.resolve_file_dialog(Some(destination.clone())).unwrap();
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working")
    });
    assert_eq!(std::fs::read(&destination).unwrap(), EXPORT_JSON.as_bytes());
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "library-status")
            .unwrap()
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|message| message.contains(destination.to_str().unwrap()))
    );
    assert!(rt.file_dialog().is_none());
    assert!(!has(&rt, "library-error"));
}

#[test]
fn card_export_never_suggests_a_path_or_device_from_an_id_or_displays_a_provider_uri() {
    for id in ["../private-card", "cOm1"] {
        let (_root, mut rt) = selected_export_card(id);
        open_card_export(&mut rt);
        let (_, options) = rt.file_dialog().unwrap();
        assert_eq!(options.file_name.as_deref(), Some("character.json"));
        assert!(options.directory.is_none());
        let destination = FileHandle::from_bytes(
            "content://private-provider/secret?grant=private",
            Vec::new(),
        );
        rt.resolve_file_dialog_handle(Some(destination.clone()))
            .unwrap();
        wait_for(&mut rt, |rt| {
            has(rt, "library-status") && !has(rt, "library-working")
        });
        assert_eq!(destination.read_bytes().unwrap(), EXPORT_JSON.as_bytes());
        let tree = rt.accessibility_json();
        assert!(
            !node(&tree, "library-status")
                .unwrap()
                .to_string()
                .contains("private")
        );
    }
}

#[test]
fn deleted_selected_card_fails_before_the_save_picker_and_keeps_the_draft() {
    let (_root, mut rt) = selected_export_card("card-1");
    replace(&mut rt, "card-description", "private draft");
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert!(
        executor
            .block_on(handle(&rt).delete_card("card-1"))
            .unwrap()
    );
    // The delete receipt precedes CardsChanged delivery. Let the list remove
    // the row before moving focus: rebuilding it between focus and Enter can
    // otherwise send Enter to Create character instead of Export.
    wait_for(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "card-card-1").is_none()
            && node(&tree, "card-other-id").is_some()
            && node(&tree, "library-loading").is_none()
    });
    rt.update(|_, tx| {
        let key = "card-export".to_owned();
        tx.scroll_into_view(key.clone());
        tx.focus(key, true);
    });
    rt.frame(DT);
    let tree = rt.accessibility_json();
    assert_eq!(
        node(&tree, "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Selected listing")
    );
    assert!(
        node(&tree, "card-export")
            .unwrap()
            .get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| states.iter().any(|state| state.as_str() == Some("focused")))
    );
    rt.key(KeyEvent::from(Key::Enter));
    assert!(rt.file_dialog().is_none());
    wait_for(&mut rt, |rt| {
        assert!(
            rt.file_dialog().is_none(),
            "an unavailable card must not request a destination"
        );
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, "card-detail").is_some(),
            "export replaced the saved editor"
        );
        node(&tree, "library-working").is_none() && node(&tree, "library-error").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(has_name(
        node(&tree, "library-error").unwrap(),
        "Could not export the saved character. The card was not found."
    ));
    assert!(node(&tree, "library-status").is_none());
    assert_eq!(
        node(&tree, "card-description")
            .unwrap()
            .get("value")
            .and_then(Value::as_str),
        Some("private draft")
    );
}

#[test]
fn cancelling_saved_card_export_leaves_the_editor_and_saved_document_untouched() {
    let mut rt = start("cards");
    let id = create_card(&mut rt, "Keep me");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let before = executor.block_on(handle(&rt).card(&id)).unwrap().unwrap();
    replace(&mut rt, "card-description", "Unsaved description");
    open_card_export(&mut rt);
    let (_, options) = rt.file_dialog().expect("save picker");
    assert_eq!(options.file_name, Some(format!("{id}.json")));
    rt.resolve_file_dialog_handle(None).unwrap();
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    let tree = rt.accessibility_json();
    assert!(node(&tree, "library-status").is_none());
    assert!(node(&tree, "library-error").is_none());
    assert!(
        node(&tree, "card-description")
            .unwrap()
            .to_string()
            .contains("Unsaved description")
    );
    assert_eq!(executor.block_on(handle(&rt).cards()).unwrap(), [before]);
    assert!(rt.file_dialog().is_none());
}

fn pick_character_json(rt: &mut Runtime<State>, document: &str) {
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_bytes(
        "character.json",
        document.as_bytes().to_vec(),
    )))
    .unwrap();
    wait_for(rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working") && !has(rt, "library-loading")
    });
}

#[test]
fn successful_file_import_preserves_the_open_character_draft() {
    let mut rt = start("cards");
    let id = create_card(&mut rt, "Alpha");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let original = executor.block_on(runtime.card(&id)).unwrap().unwrap();
    let draft = r#"{"name":"Alpha","vendor":{"note":"unfinished map"}}"#;
    replace(&mut rt, "card-document", draft);
    replace(&mut rt, "card-description", "A cartographer in training");
    let imported = r#"{"name":"Beta","description":"A lighthouse keeper"}"#;
    pick_character_json(&mut rt, imported);
    let cards = executor.block_on(runtime.cards()).unwrap();
    assert_eq!(cards.len(), 2);
    let beta = cards.iter().find(|card| card.id != id).unwrap();
    assert_eq!(beta.document, imported);
    assert_eq!(
        executor.block_on(runtime.card(&id)).unwrap().unwrap(),
        original
    );
    let tree = rt.accessibility_json();
    assert!(has_name(
        node(&tree, "library-status").unwrap(),
        "Imported \"Beta\"."
    ));
    assert!(node(&tree, &format!("card-{}", beta.id)).is_some());
    assert_eq!(
        node(&tree, "card-detail").unwrap()["name"].as_str(),
        Some("Alpha")
    );
    assert!(
        node(&tree, "card-document")
            .unwrap()
            .to_string()
            .contains("unfinished map")
    );
    assert!(
        node(&tree, "card-description")
            .unwrap()
            .to_string()
            .contains("A cartographer in training")
    );
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view("card-description");
    });
    rt.frame(DT);
    capture::save(
        &mut rt,
        "ANIMA_CF_CAPTURE_DIR",
        "card-description",
        "cf2-import-draft",
    );

    rt.activate("card-save");
    wait_for(&mut rt, |rt| {
        has_name(&rt.accessibility_json(), "Saved \"Alpha\".") && !has(rt, "library-working")
    });
    let saved = executor.block_on(runtime.card(&id)).unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&saved.document).unwrap(),
        json!({"name":"Alpha", "description":"A cartographer in training", "vendor":{"note":"unfinished map"}})
    );
    assert_eq!(
        &executor.block_on(runtime.card(&beta.id)).unwrap().unwrap(),
        beta
    );
}

#[test]
fn file_import_keeps_clean_and_blank_editors_until_explicit_json_import() {
    let mut rt = start("cards");
    let alpha = create_card(&mut rt, "Alpha");
    pick_character_json(&mut rt, r#"{"name":"Beta"}"#);
    let tree = rt.accessibility_json();
    assert_eq!(
        node(&tree, "card-detail").unwrap()["name"].as_str(),
        Some("Alpha")
    );
    assert!(has_name(&tree, "Beta"));

    rt.activate("card-new");
    pick_character_json(&mut rt, r#"{"name":"Gamma"}"#);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "card-editor").is_some());
    assert!(node(&tree, "card-detail").is_none());
    assert!(has_name(&tree, "Gamma"));
    let pasted = r#"{"name":"Delta","vendor":"pasted"}"#;
    replace(&mut rt, "card-document", pasted);
    rt.activate("card-import-json");
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let tree = rt.accessibility_json();
    assert_eq!(
        node(&tree, "card-detail").unwrap()["name"].as_str(),
        Some("Delta")
    );
    let executor = tokio::runtime::Runtime::new().unwrap();
    let cards = executor.block_on(handle(&rt).cards()).unwrap();
    assert_eq!(cards.len(), 4);
    assert!(
        cards
            .iter()
            .any(|card| card.id == alpha && card.name == "Alpha")
    );
    assert!(cards.iter().any(|card| card.document == pasted));
}

#[test]
fn picked_json_import_retains_extensions_and_exports_saved_not_draft_json() {
    let mut rt = start("cards");
    let original = json!({"name":"Imported", "extensions":{"vendor":{"keep":[true,7]}}});
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_bytes(
        "card.json",
        original.to_string().into_bytes(),
    )))
    .unwrap();
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    replace(&mut rt, "card-description", "not saved");
    open_card_export(&mut rt);
    let destination = FileHandle::from_bytes("export.json", Vec::new());
    rt.resolve_file_dialog_handle(Some(destination.clone()))
        .unwrap();
    wait_for(&mut rt, |rt| {
        !has(rt, "library-working") && has(rt, "library-status")
    });
    let exported: serde_json::Value =
        serde_json::from_slice(&destination.read_bytes().unwrap()).unwrap();
    assert_eq!(exported, original);
    assert!(has_name(
        &rt.accessibility_json(),
        "Saved document exported. Unsaved edits were not included. Saved to: export.json"
    ));
    rt.activate("card-close");
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(None).unwrap();
    rt.frame(DT);
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert_eq!(executor.block_on(handle(&rt).cards()).unwrap().len(), 1);
}

fn library_png(document: &str) -> Vec<u8> {
    use image::ImageEncoder;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&[0], 1, 1, image::ExtendedColorType::L8)
        .unwrap();
    // Insert a UTF-8 card immediately after the fixed-size IHDR.
    let text = format!("iTXtCcV3\0\0\0\0\0{document}");
    let mut crc = u32::MAX;
    for byte in text.bytes() {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0_u32.wrapping_sub(crc & 1));
        }
    }
    let length = (text.len() - 4) as u32;
    png.splice(
        33..33,
        length
            .to_be_bytes()
            .into_iter()
            .chain(text.bytes())
            .chain((!crc).to_be_bytes()),
    );
    png
}

#[test]
fn picked_png_opens_the_saved_character_and_exports_the_complete_embedded_json() {
    let mut rt = start("cards");
    let raw = serde_json::to_string_pretty(&json!({
        "spec":"chara_card_v3", "spec_version":"3.0", "vendorEnvelope":{"nullable":null},
        "data":{"name":"Snow", "first_mes":"雪", "extensions":{
            "vendor":{"keep":[true,7]}, "airi":{"generation":{"known":{"future":[1,"春"]}}}
        }}
    }))
    .unwrap();
    rt.activate("library-import-file");
    let (_, options) = rt.file_dialog().unwrap();
    assert_eq!(options.filters.len(), 1);
    assert_eq!(options.filters[0].1, ["json", "png"]);
    rt.resolve_file_dialog_handle(Some(FileHandle::from_bytes("card.PNG", library_png(&raw))))
        .unwrap();
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let executor = tokio::runtime::Runtime::new().unwrap();
    let cards = executor.block_on(handle(&rt).cards()).unwrap();
    let [saved] = cards.as_slice() else {
        panic!("one saved card expected")
    };
    assert_eq!(saved.name, "Snow");
    assert_eq!(saved.document, raw);
    let tree = rt.accessibility_json();
    assert_eq!(
        node(&tree, "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Snow")
    );
    let row = node(&tree, &format!("card-{}", saved.id)).unwrap();
    assert_eq!(
        row.get("description").and_then(Value::as_str),
        Some(saved.id.as_str())
    );
    replace(&mut rt, "card-greeting", "unsaved replacement");
    open_card_export(&mut rt);
    let destination = FileHandle::from_bytes("saved.json", Vec::new());
    rt.resolve_file_dialog_handle(Some(destination.clone()))
        .unwrap();
    wait_for(&mut rt, |rt| {
        !has(rt, "library-working") && has(rt, "library-status")
    });
    assert_eq!(destination.read_bytes().unwrap(), raw.as_bytes());

    for (name, bytes, error) in [
        (
            "card.PnG",
            Vec::new(),
            "Nothing was imported. The selected document is empty.",
        ),
        (
            "card.PnG",
            library_png("{private-broken-card"),
            "Nothing was imported. The PNG does not contain a readable character card.",
        ),
        (
            "roundtrip.png",
            vec![1, 2, 3],
            "Nothing was imported. The PNG does not contain a readable character card.",
        ),
        (
            "card.PNG",
            vec![0x89, 0x50, 0x4e, 0x47, 1, 2],
            "Nothing was imported. The PNG does not contain a readable character card.",
        ),
    ] {
        rt.activate("library-import-file");
        rt.resolve_file_dialog_handle(Some(FileHandle::from_bytes(name, bytes)))
            .unwrap();
        wait_for(&mut rt, |rt| {
            has(rt, "library-error") && !has(rt, "library-working")
        });
        let tree = rt.accessibility_json();
        assert!(has_name(node(&tree, "library-error").unwrap(), error));
        assert!(!tree.to_string().contains("private-broken-card"));
        assert!(node(&tree, "library-status").is_none());
        assert!(
            node(&tree, "card-greeting")
                .unwrap()
                .to_string()
                .contains("unsaved replacement")
        );
        assert_eq!(executor.block_on(handle(&rt).cards()).unwrap(), cards);
    }
}

#[test]
fn pasted_vendor_card_is_not_unwrapped_but_a_picked_transfer_envelope_is() {
    let mut rt = start("cards");
    let flat = r#"{ "name":"Outer", "card":{"name":"Vendor"}, "data":{"name":"Opaque"} }"#;
    rt.activate("card-new");
    replace(&mut rt, "card-document", flat);
    rt.activate("card-import-json");
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let outer = executor.block_on(runtime.cards()).unwrap().remove(0);
    assert_eq!(outer.name, "Outer");
    assert_eq!(
        executor.block_on(runtime.export_card(&outer.id)).unwrap(),
        flat
    );

    let inner = r#"{ "name":"Émilia — 桜", "id":18446744073709551619, "data":{"flags":[true,false,null,{"nested":["café",42,null]}]}, "card":{"name":"Vendor"} }"#;
    let wrapped = format!(r#"{{"unrelated_outer":"do not save", "ca\u0072d":{inner}}}"#);
    rt.activate("card-close");
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_bytes(
        "wrapped.json",
        wrapped.into_bytes(),
    )))
    .unwrap();
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let cards = executor.block_on(runtime.cards()).unwrap();
    let saved = cards.iter().find(|card| card.id != outer.id).unwrap();
    assert_eq!(saved.name, "Émilia — 桜");
    assert_eq!(saved.document, inner);
}

#[test]
fn card_export_reports_missing_card_and_rejects_blank_id() {
    let rt = start("cards");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let map = r#"{"name":"Kept","version":"2.0","tags":["a","b"]}"#;
    let created = executor
        .block_on(runtime.create_card("Kept", map.into()))
        .unwrap();
    assert_eq!(
        executor.block_on(runtime.export_card(&created.id)).unwrap(),
        map
    );
    let prepared = executor
        .block_on(runtime.prepare_card_export(&created.id))
        .unwrap();
    assert_eq!(prepared.into_bytes(), map.as_bytes());
    assert_eq!(
        executor
            .block_on(runtime.export_card(""))
            .unwrap_err()
            .to_string(),
        "A card identifier is required."
    );
    assert!(executor.block_on(runtime.delete_card(&created.id)).unwrap());
    for error in [
        executor.block_on(runtime.export_card(&created.id)).err(),
        executor
            .block_on(runtime.prepare_card_export(&created.id))
            .err(),
    ] {
        let error = error.expect("a missing card must not export").to_string();
        assert_eq!(error, "The card was not found.");
    }
}

struct HeldFlush {
    bytes: Vec<u8>,
    destination: FileHandle,
    entered: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<bool>,
}

impl std::io::Write for HeldFlush {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.entered.send(()).map_err(std::io::Error::other)?;
        if !self
            .release
            .recv_timeout(Duration::from_secs(5))
            .map_err(std::io::Error::other)?
        {
            return Err(std::io::Error::other("private native write failure"));
        }
        self.destination.write_bytes(&self.bytes)
    }
}

struct ExportDocument(std::sync::Mutex<Option<HeldFlush>>);

impl FileHandleProvider for ExportDocument {
    fn reader(&self) -> std::io::Result<Box<dyn std::io::Read + Send>> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    fn writer(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
        Ok(Box::new(self.0.lock().unwrap().take().unwrap()))
    }
}

#[test]
fn pathless_export_reports_failed_flush_and_quit_drains_the_confirmed_retry() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let mut rt = anima_app::test_app_with_runtime("cards", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, |rt| {
        has(rt, "library-refresh") && rt.state.runtime_handle().is_some()
    });
    let id = create_card(&mut rt, "Flushed");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let expected = executor.block_on(handle(&rt).export_card(&id)).unwrap();
    let destination = FileHandle::from_bytes("saved.json", Vec::new());
    let ownership = ownership_probe(&paths);
    for retry in [false, true] {
        let (entered, flushing) = std::sync::mpsc::channel();
        let (release, gate) = std::sync::mpsc::channel();
        let writer = HeldFlush {
            bytes: Vec::new(),
            destination: destination.clone(),
            entered,
            release: gate,
        };
        open_card_export(&mut rt);
        rt.resolve_file_dialog_handle(Some(FileHandle::from_provider(
            "saved.json",
            ExportDocument(std::sync::Mutex::new(Some(writer))),
        )))
        .unwrap();
        rt.frame(DT);
        flushing.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(destination.read_bytes().unwrap().is_empty());
        if !retry {
            release.send(false).unwrap();
            wait_for(&mut rt, |rt| {
                has(rt, "library-error") && !has(rt, "library-working")
            });
            assert!(!has(&rt, "library-status"));
            let tree = rt.accessibility_json();
            assert!(node(&tree, "library-error").unwrap().to_string().contains(
                "The export could not be saved completely. Choose a destination and try again."
            ));
            assert!(!tree.to_string().contains("private native write failure"));
            assert!(destination.read_bytes().unwrap().is_empty());
            assert_eq!(
                executor.block_on(handle(&rt).export_card(&id)).unwrap(),
                expected
            );
            continue;
        }
        // Replacing the editor invalidates its feedback but cannot discard the write.
        rt.activate("card-new");
        rt.update(|s, _| s.navigate(anima_app::Screen::About));
        rt.request_quit(rune::QuitReason::User);
        rt.frame(DT);
        assert!(
            rt.state.runtime_handle().is_some(),
            "quit abandoned a confirmed export"
        );
        release.send(true).unwrap();
    }
    wait_for(&mut rt, |rt| rt.state.runtime_handle().is_none());
    assert_eq!(destination.read_bytes().unwrap(), expected.as_bytes());
    let reopened = reopen_after_quit(&mut rt, &paths, ownership);
    assert_eq!(
        executor
            .block_on(reopened.handle().export_card(&id))
            .unwrap(),
        expected
    );
    executor.block_on(reopened.shutdown()).unwrap();
}

fn ownership_probe(paths: &ProfilePaths) -> std::fs::File {
    std::fs::File::options()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap()
}

fn reopen_after_quit(
    rt: &mut Runtime<State>,
    paths: &ProfilePaths,
    ownership: std::fs::File,
) -> Profile {
    // Closing hides the runtime handle before shutdown releases the profile.
    wait_for(rt, |rt| {
        assert!(!has(rt, "retry-close"), "profile shutdown failed");
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(std::fs::TryLockError::Error(error)) => panic!("profile lock failed: {error}"),
        }
    });
    drop(ownership);
    Profile::open(paths.clone()).expect("could not reopen the saved library profile")
}

struct PickerAccess(std::sync::mpsc::Sender<&'static str>);

impl FileHandleProvider for PickerAccess {
    fn reader(&self) -> std::io::Result<Box<dyn std::io::Read + Send>> {
        self.0.send("read").map_err(std::io::Error::other)?;
        Ok(Box::new(std::io::Cursor::new(br#"{"name":"Stale"}"#)))
    }

    fn writer(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
        self.0.send("write").map_err(std::io::Error::other)?;
        Ok(Box::new(Vec::new()))
    }
}

#[test]
fn back_and_reentry_discard_unanswered_import_and_export_without_losing_the_draft() {
    let mut rt = start("cards");
    let id = create_card(&mut rt, "Keep");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let saved = executor.block_on(runtime.card(&id)).unwrap().unwrap();
    replace(&mut rt, "card-description", "unsaved draft");
    for action in ["library-import-file", "card-export"] {
        rt.activate(action);
        wait_for(&mut rt, |rt| rt.file_dialog().is_some());
        let (access, opened) = std::sync::mpsc::channel();
        let answer = FileHandle::from_provider("card.json", PickerAccess(access));
        if action == "library-import-file" {
            rt.key(KeyEvent::from(Key::BrowserBack));
            rt.frame(DT);
            assert_ne!(rt.state.screen, anima_app::Screen::Cards);
            rt.update(|s, _| s.navigate(anima_app::Screen::Cards));
            rt.resolve_file_dialog_handle(Some(answer)).unwrap();
        } else {
            // A positive native answer can already be queued for the next frame.
            rt.resolve_file_dialog_handle(Some(answer)).unwrap();
            rt.update(|s, _| {
                s.navigate(anima_app::Screen::About);
                s.navigate(anima_app::Screen::Cards);
            });
        }
        wait_for(&mut rt, |rt| {
            has(rt, "card-detail") && !has(rt, "library-working")
        });
        assert_eq!(
            opened.recv_timeout(Duration::from_secs(5)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(
            node(&rt.accessibility_json(), "card-description")
                .unwrap()
                .to_string()
                .contains("unsaved draft")
        );
    }
    assert_eq!(executor.block_on(runtime.cards()).unwrap(), [saved]);
}

#[test]
fn session_search_rename_scope_fork_and_confirmed_delete_use_real_records() {
    let temp = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(temp.path()).unwrap()).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = profile.handle();
    let alpha = executor
        .block_on(runtime.create_session_with_metadata(
            "Alpha",
            json!({"characterId":"old-character","universeId":"old-world","vendor":{"keep":true}}),
        ))
        .unwrap();
    let beta = executor.block_on(runtime.create_session("Beta")).unwrap();
    let mut snapshot = alpha.clone();
    snapshot.updated_at += 1;
    let message = anima_store::StoredMessage {
        id: "source-message".into(),
        session_id: alpha.id.clone(),
        role: "user".into(),
        content: "An existing conversation".into(),
        created_at: alpha.created_at,
        metadata: json!({"vendor":"preserved"}),
    };
    let jsonl = format!(
        "{}\n{}\n",
        json!({"type":"session","session":snapshot}),
        json!({"type":"message","message":message})
    );
    executor
        .block_on(runtime.import_session(jsonl.into_bytes()))
        .unwrap();
    let mut rt = anima_app::test_app_with_runtime("sessions", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, |rt| {
        has(rt, &format!("session-{}", alpha.id)) && has(rt, &format!("session-{}", beta.id))
    });
    replace(&mut rt, "library-search", "Alpha");
    assert!(has(&rt, &format!("session-{}", alpha.id)));
    assert!(!has(&rt, &format!("session-{}", beta.id)));
    rt.activate(&format!("session-{}", alpha.id));
    wait_for(&mut rt, |rt| {
        has(rt, "session-detail") && !has(rt, "library-working")
    });
    replace(&mut rt, "session-title", "Renamed");
    rt.activate("session-rename");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    replace(&mut rt, "session-universe", "new-world");
    rt.activate("session-set-universe");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    replace(&mut rt, "session-character", "new-character");
    rt.activate("session-set-character");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    let changed = executor
        .block_on(runtime.session(&alpha.id))
        .unwrap()
        .unwrap();
    assert_eq!(changed.title, "Renamed");
    assert_eq!(
        changed.metadata,
        json!({"characterId":"new-character", "universeId":"new-world", "vendor":{"keep":true}})
    );
    replace(&mut rt, "library-search", "");
    rt.activate("session-fork");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    let sessions = executor.block_on(runtime.sessions()).unwrap();
    let fork = sessions
        .iter()
        .find(|row| row.id != alpha.id && row.id != beta.id)
        .unwrap();
    assert_eq!(fork.metadata, changed.metadata);
    assert_eq!(fork.title, "Renamed");
    assert!(has(&rt, &format!("session-{}", fork.id)));
    let copied = executor.block_on(runtime.history(&fork.id)).unwrap();
    assert_eq!(copied.len(), 1);
    assert_ne!(copied[0].id, message.id);
    assert_eq!(copied[0].session_id, fork.id);
    assert_eq!(copied[0].content, message.content);
    assert_eq!(copied[0].metadata, message.metadata);
    assert_eq!(
        executor.block_on(runtime.history(&alpha.id)).unwrap(),
        vec![message]
    );
    rt.activate("session-activate");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    assert_eq!(
        executor
            .block_on(runtime.active_session())
            .unwrap()
            .unwrap()
            .id,
        fork.id
    );
    rt.activate("session-auto-title");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    assert_eq!(
        executor
            .block_on(runtime.session(&fork.id))
            .unwrap()
            .unwrap()
            .title,
        "An existing conversation"
    );
    assert_eq!(
        executor
            .block_on(runtime.session(&alpha.id))
            .unwrap()
            .unwrap()
            .title,
        "Renamed"
    );
    assert_eq!(
        node(&rt.accessibility_json(), "session-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("An existing conversation")
    );
    rt.activate("session-delete");
    rt.activate("library-delete-cancel");
    assert_eq!(executor.block_on(runtime.sessions()).unwrap().len(), 3);
    rt.activate("session-delete");
    rt.activate("library-delete-confirm");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    assert!(
        executor
            .block_on(runtime.session(&fork.id))
            .unwrap()
            .is_none()
    );
    assert!(
        executor
            .block_on(runtime.session(&alpha.id))
            .unwrap()
            .is_some()
    );
    assert!(
        executor
            .block_on(runtime.session(&beta.id))
            .unwrap()
            .is_some()
    );
    replace(&mut rt, "library-search", "missing");
    assert!(has(&rt, "library-no-matches"));
    replace(&mut rt, "library-search", "");
    assert!(has(&rt, &format!("session-{}", alpha.id)));
    assert!(has(&rt, &format!("session-{}", beta.id)));
    assert!(!has(&rt, &format!("session-{}", fork.id)));
    replace(&mut rt, "library-search", &beta.id);
    assert!(has(&rt, &format!("session-{}", beta.id)));
    assert!(!has(&rt, &format!("session-{}", alpha.id)));
}

#[test]
fn choosing_an_outfit_keeps_other_json_edits_local_and_rejects_unreadable_entries() {
    let temp = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(temp.path()).unwrap()).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = profile.handle();
    let original = json!({"name":"Wardrobe", "extensions":{"airi":{"outfits":[{"id":"a","defaultEnabled":true},{"id":"b","texture":"blue","defaultEnabled":false}]},"vendor":{"keep":true}}});
    let card = executor
        .block_on(runtime.create_card("Wardrobe", original.to_string()))
        .unwrap();
    let mut rt = anima_app::test_app_with_runtime("cards", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, |rt| has(rt, &format!("card-{}", card.id)));
    rt.activate(&format!("card-{}", card.id));
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let draft = r#"{
        "name":"Wardrobe", "privateEdit":"still drafting",
        "extensions":{
            "airi":{"outfits":[
                {"id":"a","defaultEnabled":true},
                {"id":"b","texture":"blue","defaultEnabled":false},
                {"id":"draft-only","defaultEnabled":true}
            ]},
            "vendor":{"keep":true,"vendorId":18446744073709551617}
        }
    }"#;
    replace(&mut rt, "card-document", draft);
    rt.activate("card-outfit-1");
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    let persisted = executor.block_on(runtime.card(&card.id)).unwrap().unwrap();
    let persisted: serde_json::Value = serde_json::from_str(&persisted.document).unwrap();
    assert_eq!(
        persisted.pointer("/extensions/airi/outfits/0/defaultEnabled"),
        Some(&json!(false))
    );
    assert_eq!(
        persisted.pointer("/extensions/airi/outfits/1/defaultEnabled"),
        Some(&json!(true))
    );
    assert_eq!(
        persisted.pointer("/extensions/airi/outfits/1/texture"),
        Some(&json!("blue"))
    );
    assert!(persisted.get("privateEdit").is_none());
    assert!(persisted.pointer("/extensions/vendor/vendorId").is_none());
    assert!(
        node(&rt.accessibility_json(), "card-document")
            .unwrap()
            .to_string()
            .contains("still drafting")
    );
    assert!(persisted.pointer("/extensions/airi/outfits/2").is_none());
    rt.activate("card-save");
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working")
    });
    let saved = executor.block_on(runtime.card(&card.id)).unwrap().unwrap();
    assert_vendor_token(&saved.document);
    let persisted: serde_json::Value = serde_json::from_str(&saved.document).unwrap();
    assert_eq!(persisted["privateEdit"], "still drafting");
    assert_eq!(
        persisted.pointer("/extensions/airi/outfits/1/defaultEnabled"),
        Some(&json!(true))
    );
    assert_eq!(
        persisted.pointer("/extensions/airi/outfits/2"),
        Some(&json!({"id":"draft-only", "defaultEnabled":false}))
    );
    let mut malformed = original;
    malformed["extensions"]["airi"]["outfits"] = json!([{"id":"a"}, "unreadable", {"id":"b"}]);
    replace(&mut rt, "card-document", &malformed.to_string());
    rt.activate("card-outfit-2");
    assert!(has(&rt, "library-error"));
    let unchanged = executor.block_on(runtime.card(&card.id)).unwrap().unwrap();
    assert_eq!(unchanged.document, saved.document);
    rt.activate("card-close");
    rt.activate(&format!("card-{}", card.id));
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "card-outfit-1")
            .unwrap()
            .get("states")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .any(|state| state.as_str() == Some("checked"))
    );
}

struct HeldDocument {
    data: Vec<u8>,
    started: std::sync::mpsc::SyncSender<()>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl FileHandleProvider for HeldDocument {
    fn reader(&self) -> std::io::Result<Box<dyn std::io::Read + Send>> {
        self.started.send(()).map_err(std::io::Error::other)?;
        self.release
            .lock()
            .map_err(|_| std::io::Error::other("reader lock poisoned"))?
            .recv_timeout(Duration::from_secs(5))
            .map_err(std::io::Error::other)?;
        Ok(Box::new(std::io::Cursor::new(self.data.clone())))
    }
    fn size(&self) -> Option<u64> {
        Some(self.data.len() as u64)
    }
}

#[test]
fn quit_waits_for_a_confirmed_png_read_before_runtime_admission() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let mut rt = anima_app::test_app_with_runtime("cards", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, |rt| {
        has(rt, "library-refresh") && rt.state.runtime_handle().is_some()
    });
    // An already admitted but rejected import must release its receipt. A leak
    // would leave the later, successful retry waiting forever during shutdown.
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_bytes(
        "rejected.png",
        library_png("{broken"),
    )))
    .unwrap();
    wait_for(&mut rt, |rt| {
        has(rt, "library-error") && !has(rt, "library-working")
    });
    assert!(!has(&rt, "library-status"));
    let (started, reading) = std::sync::mpsc::sync_channel(1);
    let (release, held) = std::sync::mpsc::channel();
    let document = r#"{ "name":"Accepted", "vendor":{"before":"quit"} }"#;
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_provider(
        "accepted.png",
        HeldDocument {
            data: library_png(document),
            started,
            release: std::sync::Mutex::new(held),
        },
    )))
    .unwrap();
    rt.frame(DT);
    reading.recv_timeout(Duration::from_secs(5)).unwrap();
    let ownership = ownership_probe(&paths);
    rt.update(|s, _| s.navigate(anima_app::Screen::About));
    rt.request_quit(rune::QuitReason::User);
    rt.frame(DT);
    assert!(
        rt.state.runtime_handle().is_some(),
        "quit abandoned an accepted file read"
    );
    release.send(()).unwrap();
    let reopened = reopen_after_quit(&mut rt, &paths, ownership);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let cards = executor.block_on(reopened.handle().cards()).unwrap();
    let [saved] = cards.as_slice() else {
        panic!("the accepted import must commit exactly once")
    };
    assert_eq!(saved.name, "Accepted");
    assert_eq!(saved.document, document);
    executor.block_on(reopened.shutdown()).unwrap();
}

#[test]
fn a_late_file_import_cannot_replace_the_character_selected_while_reading() {
    let mut rt = start("cards");
    let first = create_card(&mut rt, "Keep selected");
    create_card(&mut rt, "Other character");
    rt.activate("card-close");
    let (started, reading) = std::sync::mpsc::sync_channel(1);
    let (release, held) = std::sync::mpsc::channel();
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_provider(
        "card.json",
        HeldDocument {
            data: br#"{"name":"Imported late"}"#.to_vec(),
            started,
            release: std::sync::Mutex::new(held),
        },
    )))
    .unwrap();
    rt.frame(DT);
    reading.recv_timeout(Duration::from_secs(5)).unwrap();
    rt.activate(&format!("card-{first}"));
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    release.send(()).unwrap();
    wait_for(&mut rt, |rt| {
        has_name(&rt.accessibility_json(), "Imported late")
    });
    let tree = rt.accessibility_json();
    assert_eq!(
        node(&tree, "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Keep selected")
    );
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert_eq!(executor.block_on(handle(&rt).cards()).unwrap().len(), 3);
}

struct PartialDocument;

impl FileHandleProvider for PartialDocument {
    fn reader(&self) -> std::io::Result<Box<dyn std::io::Read + Send>> {
        Ok(Box::new(std::io::Cursor::new(
            br#"{"name":"Partial"}"#.to_vec(),
        )))
    }
    fn size(&self) -> Option<u64> {
        Some(200)
    }
}

#[test]
fn a_short_document_provider_read_is_not_imported_or_reported_as_success() {
    let mut rt = start("cards");
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_provider(
        "card.json",
        PartialDocument,
    )))
    .unwrap();
    wait_for(&mut rt, |rt| {
        !has(rt, "library-working") && has(rt, "library-error")
    });
    let tree = rt.accessibility_json();
    assert!(has_name(
        node(&tree, "library-error").unwrap(),
        "Nothing was imported. The document changed or was only partially read. Choose it again."
    ));
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert!(executor.block_on(handle(&rt).cards()).unwrap().is_empty());
    assert!(!has(&rt, "library-status"));
}

const PREFIX: &[u8] = br#"{"name":"Ready"}"#;

struct AlwaysError;

impl std::io::Read for AlwaysError {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("private synthetic provider cause"))
    }
}

struct ReadFailsAfterPrefix;

impl FileHandleProvider for ReadFailsAfterPrefix {
    fn reader(&self) -> std::io::Result<Box<dyn std::io::Read + Send>> {
        Ok(Box::new(std::io::Read::chain(PREFIX, AlwaysError)))
    }

    fn size(&self) -> Option<u64> {
        Some(PREFIX.len() as u64)
    }
}

fn assert_read_failure_feedback(rt: &mut Runtime<State>) {
    wait_for(rt, |rt| {
        has(rt, "library-error") && !has(rt, "library-working")
    });
    let tree = rt.accessibility_json();
    assert!(has_name(
        node(&tree, "library-error").unwrap(),
        "Nothing was imported. The selected document could not be read completely."
    ));
    assert!(
        !tree
            .to_string()
            .contains("private synthetic provider cause")
    );
    assert!(!has(rt, "library-status"));
}

#[test]
fn provider_read_error_after_prefix_reports_one_safe_message_for_cards_and_sessions() {
    let mut cards = start("cards");
    cards.activate("library-import-file");
    cards
        .resolve_file_dialog_handle(Some(FileHandle::from_provider(
            "card.json",
            ReadFailsAfterPrefix,
        )))
        .unwrap();
    assert_read_failure_feedback(&mut cards);
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert!(
        executor
            .block_on(handle(&cards).cards())
            .unwrap()
            .is_empty()
    );

    let (_root, _db, mut sessions) = session_library("");
    sessions.activate("library-import-file");
    sessions
        .resolve_file_dialog_handle(Some(FileHandle::from_provider(
            "conversation.jsonl",
            ReadFailsAfterPrefix,
        )))
        .unwrap();
    assert_read_failure_feedback(&mut sessions);
    assert!(!has(&sessions, "session-import-review"));
    assert!(
        executor
            .block_on(handle(&sessions).sessions())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn malformed_array_and_png_envelope_json_files_offer_no_import_then_valid_file_recovers() {
    let mut rt = start("cards");
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (name, bytes, error) in [
        (
            "broken.json",
            b"not json".to_vec(),
            "Nothing was imported. The document is not valid JSON.",
        ),
        (
            "list.json",
            b"[1,2,3]".to_vec(),
            "Nothing was imported. The document must be a JSON object.",
        ),
        (
            "envelope.json",
            br#"{"pngBase64":"aGk="}"#.to_vec(),
            "Nothing was imported. The document is not a valid character card.",
        ),
    ] {
        rt.activate("library-import-file");
        rt.resolve_file_dialog_handle(Some(FileHandle::from_bytes(name, bytes)))
            .unwrap();
        wait_for(&mut rt, |rt| {
            has(rt, "library-error") && !has(rt, "library-working")
        });
        let tree = rt.accessibility_json();
        assert!(has_name(node(&tree, "library-error").unwrap(), error));
        assert!(node(&tree, "library-status").is_none());
        assert!(executor.block_on(handle(&rt).cards()).unwrap().is_empty());
    }
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_bytes(
        "iris.json",
        br#"{"name":"Iris","spec":"chara_card_v2"}"#.to_vec(),
    )))
    .unwrap();
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let cards = executor.block_on(handle(&rt).cards()).unwrap();
    let [saved] = cards.as_slice() else {
        panic!("one imported character expected")
    };
    assert_eq!(saved.name, "Iris");
    assert_eq!(saved.document, r#"{"name":"Iris","spec":"chara_card_v2"}"#);
    let tree = rt.accessibility_json();
    assert!(has_name(
        node(&tree, "library-status").unwrap(),
        "Imported \"Iris\"."
    ));
    assert_eq!(
        node(&tree, "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Iris")
    );
    assert_eq!(
        node(&tree, &format!("card-{}", saved.id))
            .unwrap()
            .get("description")
            .and_then(Value::as_str),
        Some(saved.id.as_str())
    );
}

#[test]
fn card_picker_cancel_and_failure_leave_library_unchanged() {
    let mut rt = start("cards");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let before = executor.block_on(handle(&rt).cards()).unwrap();
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(None).unwrap();
    wait_for(&mut rt, |rt| !has(rt, "library-working"));
    let tree = rt.accessibility_json();
    assert!(node(&tree, "library-error").is_none());
    assert!(node(&tree, "library-status").is_none());
    assert!(node(&tree, "card-detail").is_none());
    assert_eq!(executor.block_on(handle(&rt).cards()).unwrap(), before);

    rt.activate("library-import-file");
    rt.refuse_file_dialog("picker unavailable");
    wait_for(&mut rt, |rt| {
        has(rt, "library-error") && !has(rt, "library-working")
    });
    let tree = rt.accessibility_json();
    assert!(has_name(
        node(&tree, "library-error").unwrap(),
        "The file picker could not open. Try again."
    ));
    assert!(!tree.to_string().contains("picker unavailable"));
    assert!(node(&tree, "library-status").is_none());
    assert!(node(&tree, "card-detail").is_none());
    assert_eq!(executor.block_on(handle(&rt).cards()).unwrap(), before);
}

#[test]
fn library_refresh_recovers_changed_and_deleted_rows_when_the_shell_snapshot_is_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let runtime = profile.handle();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor.block_on(runtime.skip_onboarding()).unwrap();
    let saved = executor
        .block_on(runtime.create_card("Before", r#"{"name":"Before"}"#.into()))
        .unwrap();
    let mut rt = anima_app::test_app_with_runtime("settings", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    rt.frame(DT);
    rt.activate("settings-route-area-card");
    let row = format!("card-{}", saved.id);
    wait_for(&mut rt, |rt| has(rt, &row) && !has(rt, "library-loading"));
    // An unrelated corrupt section prevents the global snapshot from repairing
    // this list. Explicit refresh must use the labels from its own page read.
    anima_store::SettingsRepo::new(
        anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
    )
    .set(
        OnboardingSettings::KEY,
        &json!({"onboarding/v3-completed":"not a boolean"}),
    )
    .unwrap();
    let id = saved.id.clone();
    executor
        .block_on(runtime.update_card_if_unchanged(saved, "After", r#"{"name":"After"}"#.into()))
        .unwrap();
    // Observe the failed global read first: the notice reflows the page, and
    // the old label proves that only the manual keyset read can repair it.
    wait_for(&mut rt, |rt| {
        has(rt, "app-notice") && !has(rt, "library-loading")
    });
    assert_eq!(
        node(&rt.accessibility_json(), &row)
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Before")
    );
    rt.click("library-refresh");
    wait_for(&mut rt, |rt| {
        !has(rt, "library-loading")
            && node(&rt.accessibility_json(), &row)
                .and_then(|row| row.get("name"))
                .and_then(Value::as_str)
                == Some("After")
    });
    // Leave and return before the response can be delivered to the first visit.
    rt.update(|s, _| {
        s.navigate(anima_app::Screen::Settings);
        s.navigate(anima_app::Screen::Cards);
        s.navigate(anima_app::Screen::Settings);
    });
    assert!(executor.block_on(runtime.delete_card(&id)).unwrap());
    rt.update(|s, _| s.navigate(anima_app::Screen::Cards));
    wait_for(&mut rt, |rt| {
        has(rt, "library-empty") && !has(rt, "library-loading")
    });
    assert!(!has(&rt, &row));
    assert!(!has(&rt, "library-load-more"));
    assert!(!has(&rt, "library-error"));
}

#[test]
fn card_initial_list_failure_shows_error_not_empty_and_refresh_recovers() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor
        .block_on(profile.handle().skip_onboarding())
        .unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let mut rt = anima_app::test_app_with_runtime("settings", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    wait_for(&mut rt, |rt| has(rt, "settings-route-area-card"));
    // Fail the first Cards page, after the profile itself has become usable.
    db.execute_batch(
        "insert into cards(id,name,document,created_at,updated_at)
        values('broken','Repair me',cast('PRIVATE-CARD-DOCUMENT' as blob),1,1);",
    )
    .unwrap();
    rt.activate("settings-route-area-card");
    wait_for(&mut rt, |rt| {
        has(rt, "library-error") && !has(rt, "library-loading")
    });
    let tree = rt.accessibility_json();
    let error = node(&tree, "library-error").unwrap();
    assert!(
        error
            .get("name")
            .and_then(Value::as_str)
            .unwrap()
            .starts_with("Could not refresh characters.")
    );
    for absent in [
        "library-empty",
        "library-status",
        "library-load-more",
        "card-broken",
    ] {
        assert!(node(&tree, absent).is_none(), "unexpected state: {absent}");
    }
    let visible = tree.to_string();
    for absent in [
        "PRIVATE-CARD-DOCUMENT",
        "Invalid column type",
        "not available on the local daemon",
        "unsupported",
    ] {
        assert!(
            !visible.contains(absent),
            "unexpected read-failure message: {absent}"
        );
    }
    // Error is not a successful empty list. Only a successful retry may show it.
    db.execute("delete from cards where id='broken'", [])
        .unwrap();
    rt.activate("library-refresh");
    wait_for(&mut rt, |rt| {
        has(rt, "library-empty") && !has(rt, "library-loading")
    });
    assert!(!has(&rt, "library-error"));
    db.execute_batch(
        r#"insert into cards(id,name,document,created_at,updated_at) values
        ('neko','Neko Alpha','{"name":"Neko Alpha"}',1,2),
        ('luna','Luna Import','{"name":"Luna Import"}',1,1);"#,
    )
    .unwrap();
    rt.activate("library-refresh");
    wait_for(&mut rt, |rt| {
        has(rt, "card-neko") && has(rt, "card-luna") && !has(rt, "library-loading")
    });
    let tree = rt.accessibility_json();
    assert!(has_name(node(&tree, "card-neko").unwrap(), "Neko Alpha"));
    assert!(has_name(node(&tree, "card-luna").unwrap(), "Luna Import"));
    assert!(!has(&rt, "library-empty") && !has(&rt, "library-error"));
    assert_eq!(
        executor
            .block_on(handle(&rt).cards())
            .unwrap()
            .iter()
            .map(|card| card.id.as_str())
            .collect::<Vec<_>>(),
        ["neko", "luna"]
    );
}

fn session_library(seed: &str) -> (tempfile::TempDir, rusqlite::Connection, Runtime<State>) {
    session_library_with_recipient(seed, None)
}

fn session_library_with_recipient(
    seed: &str,
    recipient: Option<(&str, &str)>,
) -> (tempfile::TempDir, rusqlite::Connection, Runtime<State>) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch(seed).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let runtime = profile.handle();
            runtime.skip_onboarding().await.unwrap();
            if let Some((session, name)) = recipient {
                let stage = runtime
                    .create_card("Mira", r#"{"name":"Mira"}"#.into())
                    .await
                    .unwrap();
                runtime
                    .update::<CardsSettings>(move |s| s.active_card_id = stage.id)
                    .await
                    .unwrap();
                let speaker = runtime
                    .create_card(name, json!({"name": name}).to_string())
                    .await
                    .unwrap();
                runtime
                    .set_session_character(session, &speaker.id)
                    .await
                    .unwrap();
            }
        });
    let mut rt = anima_app::test_app_with_runtime("sessions", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    wait_for(&mut rt, |rt| {
        has(rt, "session-totals") && !has(rt, "library-loading")
    });
    (root, db, rt)
}

fn session_name(rt: &Runtime<State>, key: &str) -> String {
    node(&rt.accessibility_json(), key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("name")
        .and_then(Value::as_str)
        .unwrap()
        .to_owned()
}

fn select_session(rt: &mut Runtime<State>, id: &str) {
    rt.activate(&format!("session-{id}"));
    wait_for(rt, |rt| {
        !has(rt, "library-working")
            && node(&rt.accessibility_json(), "session-detail")
                .is_some_and(|detail| has_name(detail, id))
    });
}

fn session_receipt(rt: &mut Runtime<State>) -> String {
    wait_for(rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-loading") && !has(rt, "library-working")
    });
    session_name(rt, "library-status")
}

#[test]
fn empty_conversations_keep_search_and_first_creation_has_a_saved_identity() {
    let (_root, _db, mut rt) = session_library("");
    assert!(has(&rt, "library-search"));
    assert!(session_name(&rt, "library-empty").starts_with("No conversations yet."));
    assert!(!has(&rt, "library-no-matches"));
    rt.activate("session-new");
    replace(&mut rt, "session-title", "Brand New Session");
    rt.activate("session-rename");
    assert_eq!(session_receipt(&mut rt), "Saved \"Brand New Session\".");
    let saved = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(handle(&rt).sessions())
        .unwrap();
    let [created] = saved.as_slice() else {
        panic!("expected just the created conversation")
    };
    assert!(!created.id.is_empty());
    assert_eq!(created.title, "Brand New Session");
    assert_eq!(
        session_name(&rt, &format!("session-{}", created.id)),
        created.title
    );
    assert!(!has(&rt, "library-empty"));
}

#[test]
fn saved_titles_and_counts_survive_filtering_by_name_or_exact_identifier() {
    let (_root, _db, mut rt) = session_library(
        "insert into sessions(id,title,created_at,updated_at) values
         ('one','Alpha Session',1,3),('two','Beta Session',1,2);
         insert into messages(id,session_id,role,content,created_at) values
         ('m1','one','user','Hello',1),('m2','one','assistant','Hi',2),('m3','two','user','Hello',3);",
    );
    assert_eq!(session_name(&rt, "session-one"), "Alpha Session");
    assert_eq!(session_name(&rt, "session-two"), "Beta Session");
    replace(&mut rt, "library-search", "  bETa  ");
    assert!(has(&rt, "session-two") && !has(&rt, "session-one"));
    replace(&mut rt, "library-search", "one");
    assert!(has(&rt, "session-one") && !has(&rt, "session-two"));
    assert_eq!(
        session_name(&rt, "session-totals"),
        "Conversations: 2 · Messages: 3"
    );
}

const TIDE: &str = "session-message-result-tide";
const TWIN: &str = "session-message-result-twin";

fn message_library(scene: &str) -> (tempfile::TempDir, Runtime<State>, String) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let runtime = profile.handle();
    let stage = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            runtime.skip_onboarding().await.unwrap();
            let stage = runtime
                .create_card("Mira", r#"{"name":"Mira"}"#.into())
                .await
                .unwrap();
            let speaker = runtime
                .create_card("Oriel", r#"{"name":"Oriel"}"#.into())
                .await
                .unwrap();
            let active = stage.id.clone();
            runtime
                .update::<CardsSettings>(move |s| s.active_card_id = active)
                .await
                .unwrap();
            db.execute(
                "insert into sessions(id,title,created_at,updated_at,metadata) values
                 ('source','Harbor',1,500,json_object('characterId',?1)),
                 ('by-title','Lantern',1,499,json_object('characterId',?1)),
                 ('stage','Other speaker',1,498,json_object('characterId',?2)),
                 ('unbound','Unassigned',1,497,'{}'),
                 ('tide','Night walk',1,4,json_object('characterId',?1)),
                 ('twin','Night walk',1,3,json_object('characterId',?1))",
                [&speaker.id, &stage.id],
            )
            .unwrap();
            if scene != "sessions" {
                // Neither hit is in the loaded title/ID page.
                db.execute(
                    "with recursive n(i) as (values(1) union all select i+1 from n where i<200)
                     insert into sessions(id,title,created_at,updated_at,metadata)
                     select 'pier-' || i, 'Pier', 1, 100+i, json_object('characterId',?1) from n",
                    [&stage.id],
                )
                .unwrap();
            }
            db.execute_batch(
                "insert into messages(id,session_id,role,content,created_at) values
                 ('start','source','user','Meet me at the harbor',1),
                 ('old','tide','user','Old lantern at noon',1),
                 ('latest','tide','assistant','A Lantern by the sea',2),
                 ('end','tide','user','See you at dusk',3),
                 ('other','twin','user','Red LANTERN on the hill',1),
                 ('foreign','stage','user','Mira only lantern',1),
                 ('missing','unbound','user','Unbound lantern',1);",
            )
            .unwrap();
            runtime.activate_session(Some("source")).await.unwrap();
            runtime
                .set_draft("tide", "Tide draft".into())
                .await
                .unwrap();
            stage.id
        });
    let size = if scene == "phone" { (320., 844.) } else { SIZE };
    let mut rt = anima_app::test_app_with_runtime(scene, size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.));
    if scene != "sessions" {
        wait_for(&mut rt, |rt| {
            has(rt, "chat-history-source") && !has(rt, "chat-loading") && has(rt, "composer")
        });
        replace(&mut rt, "composer", "Unsent from the harbor");
        if scene == "phone" {
            rt.set_safe_area([44., 0., 34., 0.]);
            rt.frame(DT);
            rt.activate("mobile-contacts-open");
            rt.activate("mobile-all-sessions");
        } else {
            rt.activate("chat-sessions");
        }
    }
    wait_for(&mut rt, |rt| {
        has(rt, "session-source") && !has(rt, "library-loading")
    });
    (root, rt, stage)
}

fn search_lantern(rt: &mut Runtime<State>) {
    rt.activate("session-search-messages");
    assert!(session_name(rt, "session-message-scope").contains("Oriel"));
    replace(rt, "session-message-query", "  lAnTeRn  ");
    rt.activate("session-message-search");
    wait_for(rt, |rt| has(rt, TIDE) && has(rt, TWIN));
}

#[test]
fn saved_message_search_opens_the_exact_history_on_desktop_and_phone() {
    for (scene, name) in [("legacy", "cr1-desktop"), ("phone", "cr1-phone")] {
        let (_root, mut rt, _) = message_library(scene);
        assert!(has(&rt, "library-load-more") && !has(&rt, "session-tide"));
        replace(&mut rt, "library-search", "lantern");
        assert!(has(&rt, "session-by-title") && !has(&rt, "session-stage"));
        if scene == "phone" {
            rt.set_keyboard_inset(300.);
            rt.frame(DT);
        }
        search_lantern(&mut rt);
        let tree = rt.accessibility_json();
        for (key, id, snippet) in [
            (TIDE, "tide", "A Lantern by the sea"),
            (TWIN, "twin", "Red LANTERN on the hill"),
        ] {
            let row = node(&tree, key).unwrap();
            assert_eq!(row.get("name").and_then(Value::as_str), Some("Night walk"));
            let description = row.get("description").and_then(Value::as_str).unwrap();
            assert!(description.contains(id) && description.contains(snippet));
        }
        for id in ["stage", "unbound", "by-title", "source"] {
            assert!(node(&tree, &format!("session-message-result-{id}")).is_none());
        }
        assert!(!tree.to_string().contains("Old lantern at noon"));
        if scene == "phone" {
            for key in [
                "session-message-search",
                "session-message-clear",
                TIDE,
                TWIN,
            ] {
                let [x, y, w, h] = reveal_card_control(&mut rt, key);
                assert!(x >= 0. && x + w <= 320.5 && y >= 44. && y + h <= 544.5);
                assert!(w >= 48. && h >= 48. && rt.find(key).is_some(), "{key}");
            }
            rt.set_keyboard_inset(0.);
            rt.frame(DT);
        }
        reveal_card_control(&mut rt, TIDE);
        assert!(rt.find(TWIN).is_some());
        capture::save(
            &mut rt,
            "ANIMA_CR_CAPTURE_DIR",
            "session-message-results",
            name,
        );
        rt.click(TIDE);
        wait_for(&mut rt, |rt| {
            node(&rt.accessibility_json(), "session-detail").is_some_and(|d| has_name(d, "tide"))
                && !has(rt, "library-working")
        });
        rt.activate("session-open");
        wait_for(&mut rt, |rt| {
            has(rt, "chat-history-tide") && !has(rt, "chat-loading") && has(rt, "composer")
        });
        let tree = rt.accessibility_json();
        let log = node(&tree, "chat-history-tide").unwrap().to_string();
        assert!(log.contains("A Lantern by the sea") && log.contains("See you at dusk"));
        assert!(!log.contains("Red LANTERN on the hill"));
        assert_field(&tree, "composer", "Tide draft");
        let executor = tokio::runtime::Runtime::new().unwrap();
        let runtime = handle(&rt);
        wait_for(&mut rt, |_| {
            executor.block_on(runtime.draft("source")).unwrap() == "Unsent from the harbor"
        });
        if scene == "legacy" {
            rt.activate("chat-sessions");
            wait_for(&mut rt, |rt| {
                has(rt, "library-search") && !has(rt, "library-loading")
            });
            assert!(!has(&rt, TIDE) && !has(&rt, TWIN));
            rt.activate("session-search-messages");
            assert_field(&rt.accessibility_json(), "session-message-query", "");
        }
    }
}

async fn replace_tide_history(runtime: &RuntimeHandle, title: &str) {
    let mut session = runtime.session("tide").await.unwrap().unwrap();
    session.updated_at += 1;
    session.title = title.into();
    session.metadata["universeId"] = json!("estuary");
    let mut message = runtime
        .history("tide")
        .await
        .unwrap()
        .into_iter()
        .find(|m| m.id == "latest")
        .unwrap();
    message.content = "A Lantern by the bay".into();
    let replacement = format!(
        "{}\n{}\n",
        json!({"type":"session","session":session}),
        json!({"type":"message","message":message})
    );
    runtime
        .import_session(replacement.into_bytes())
        .await
        .unwrap();
}

fn off_page_tide() -> (tempfile::TempDir, Runtime<State>) {
    let (root, mut rt, _) = message_library("legacy");
    assert!(has(&rt, "library-load-more") && !has(&rt, "session-tide"));
    search_lantern(&mut rt);
    rt.activate(TIDE);
    wait_for(&mut rt, |rt| {
        node(&rt.accessibility_json(), "session-detail").is_some_and(|d| has_name(d, "tide"))
            && !has(rt, "library-working")
    });
    (root, rt)
}

#[test]
fn saved_message_search_retires_pending_delete_on_replacement() {
    let (_root, mut rt) = off_page_tide();
    let runtime = handle(&rt);
    let executor = tokio::runtime::Runtime::new().unwrap();
    rt.activate("session-delete");
    assert_eq!(
        session_name(&rt, "library-delete-confirmation"),
        "Delete \"Night walk\"?"
    );
    let (x, y) = rt.find("library-delete-confirm").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    executor.block_on(replace_tide_history(&runtime, "Morning walk"));
    wait_for(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, TIDE).is_some_and(|hit| hit.to_string().contains("A Lantern by the bay"))
            && enabled(&tree, "session-delete")
            && node(&tree, "library-loading").is_none()
    });
    assert!(!has(&rt, "library-delete-confirmation"));
    assert_field(&rt.accessibility_json(), "session-title", "Morning walk");
    rt.activate("session-delete");
    assert_eq!(
        session_name(&rt, "library-delete-confirmation"),
        "Delete \"Morning walk\"?"
    );
    assert_eq!(rt.find("library-delete-confirm"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(has(&rt, "library-delete-confirmation") && !has(&rt, "library-working"));
    assert_eq!(
        executor.block_on(runtime.history("tide")).unwrap()[0].content,
        "A Lantern by the bay"
    );
    rt.click("library-delete-confirm");
    assert_eq!(
        session_receipt(&mut rt),
        "Deleted session tide (\"Morning walk\")."
    );
    assert!(
        executor
            .block_on(runtime.session("tide"))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        executor.block_on(runtime.history("twin")).unwrap()[0].content,
        "Red LANTERN on the hill"
    );
}

#[test]
fn saved_message_search_retag_retires_unanswered_export() {
    let (root, mut rt, stage) = message_library("sessions");
    let runtime = handle(&rt);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let original = executor.block_on(runtime.session("tide")).unwrap().unwrap();
    let speaker = original.metadata["characterId"].as_str().unwrap();
    search_lantern(&mut rt);
    rt.activate(TIDE);
    wait_for(&mut rt, |rt| {
        enabled(&rt.accessibility_json(), "session-export")
    });
    replace(&mut rt, "session-title", "Unsent title");
    rt.activate("session-export");
    wait_for(&mut rt, |rt| rt.file_dialog().is_some());
    executor
        .block_on(runtime.set_session_character("tide", &stage))
        .unwrap();
    wait_for(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, TIDE).is_none()
            && node(&tree, TWIN).is_some()
            && node(&tree, "library-working").is_none()
            && node(&tree, "library-loading").is_none()
    });
    let tree = rt.accessibility_json();
    assert_field(&tree, "session-title", "Unsent title");
    assert!(node(&tree, "session-export").is_some() && !enabled(&tree, "session-export"));
    assert!(!enabled(&tree, "session-delete"));
    let saved = executor.block_on(runtime.export_session("tide")).unwrap();
    let (access, opened) = std::sync::mpsc::channel();
    rt.resolve_file_dialog_handle(Some(FileHandle::from_provider(
        "stale.jsonl",
        PickerAccess(access),
    )))
    .unwrap();
    wait_for(&mut rt, |rt| {
        rt.file_dialog().is_none() && !has(rt, "library-working")
    });
    assert_eq!(
        opened.recv_timeout(Duration::from_secs(5)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
    assert_eq!(
        executor.block_on(runtime.export_session("tide")).unwrap(),
        saved
    );
    assert!(!enabled(&rt.accessibility_json(), "session-export"));

    executor
        .block_on(runtime.set_session_character("tide", speaker))
        .unwrap();
    wait_for(&mut rt, |rt| {
        has(rt, TIDE) && enabled(&rt.accessibility_json(), "session-export")
    });
    let expected = executor.block_on(runtime.export_session("tide")).unwrap();
    let destination = root.path().join("fresh.jsonl");
    rt.activate("session-export");
    wait_for(&mut rt, |rt| rt.file_dialog().is_some());
    // The same unanswered chooser survives a visibility-driven profile reload.
    rt.window_focus(false);
    rt.set_live_visible(false);
    rt.frame(DT);
    rt.set_live_visible(true);
    rt.window_focus(true);
    wait_for(&mut rt, |rt| has(rt, TIDE) && !has(rt, "library-loading"));
    assert!(has(&rt, "library-working"));
    rt.resolve_file_dialog_handle(Some(FileHandle::from_path(destination.clone())))
        .unwrap();
    assert!(session_receipt(&mut rt).contains("fresh.jsonl"));
    assert_eq!(std::fs::read(destination).unwrap(), expected);
    assert_field(&rt.accessibility_json(), "session-title", "Unsent title");
}

#[test]
fn saved_message_search_refreshes_retained_detail_off_route() {
    let (_root, mut rt) = off_page_tide();
    replace(&mut rt, "session-universe", "Unsent coast");
    rt.update(|s, _| s.navigate(anima_app::Screen::Chat));
    wait_for(&mut rt, |rt| has(rt, "chat-session-tide"));
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(replace_tide_history(&handle(&rt), "Morning walk"));
    // See the new profile in Chat before returning to the paged library.
    wait_for(&mut rt, |rt| {
        node(&rt.accessibility_json(), "chat-session-tide")
            .is_some_and(|row| row.to_string().contains("Morning walk"))
    });
    rt.activate("chat-sessions");
    wait_for(&mut rt, |rt| {
        has(rt, "session-detail") && has(rt, "library-load-more") && !has(rt, "library-loading")
    });
    let tree = rt.accessibility_json();
    assert!(node(&tree, "session-tide").is_none());
    assert_field(&tree, "session-title", "Morning walk");
    assert_field(&tree, "session-universe", "Unsent coast");
}

#[test]
fn saved_message_search_refreshes_off_page_scope_without_overwriting_edits() {
    let (_root, mut rt) = off_page_tide();
    replace(&mut rt, "session-universe", "Unsent coast");
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(replace_tide_history(&handle(&rt), "Morning walk"));
    wait_for(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, TIDE)
            .and_then(|hit| hit.get("name"))
            .and_then(Value::as_str)
            == Some("Morning walk")
            && node(&tree, "library-loading").is_none()
            && node(&tree, "library-working").is_none()
    });
    let tree = rt.accessibility_json();
    assert_field(&tree, "session-title", "Morning walk");
    assert_field(&tree, "session-universe", "Unsent coast");
    assert!(!enabled(&tree, TIDE));
}

#[test]
fn saved_message_search_held_open_cannot_navigate_to_replaced_history() {
    let (_root, mut rt) = off_page_tide();
    let ready = |tree: &Value, snippet: &str| {
        node(tree, TIDE)
            .and_then(|row| row.get("description"))
            .and_then(Value::as_str)
            .is_some_and(|description| description.contains(snippet))
            && node(tree, "session-detail").is_some_and(|detail| has_name(detail, "tide"))
            && node(tree, "library-working").is_none()
            && node(tree, "library-loading").is_none()
            && enabled(tree, "session-open")
    };
    wait_for(&mut rt, |rt| {
        ready(&rt.accessibility_json(), "A Lantern by the sea")
    });
    assert_field(&rt.accessibility_json(), "session-universe", "");
    reveal_card_control(&mut rt, "session-open");
    let (x, y) = rt.find("session-open").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());

    // A disabled action during refresh would also ignore Up. Wait for the same hit
    // to show its new snippet and for its detail to be actionable again.
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(replace_tide_history(&handle(&rt), "Night walk"));
    wait_for(&mut rt, |rt| {
        ready(&rt.accessibility_json(), "A Lantern by the bay")
    });
    reveal_card_control(&mut rt, "session-open");
    assert_eq!(rt.find("session-open"), Some((x, y)));
    assert!(ready(&rt.accessibility_json(), "A Lantern by the bay"));
    assert_field(&rt.accessibility_json(), "session-universe", "estuary");
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert_eq!(rt.state.screen, anima_app::Screen::Sessions);
    assert!(has(&rt, "session-detail") && !has(&rt, "chat-history-tide"));

    rt.click("session-open");
    wait_for(&mut rt, |rt| {
        has(rt, "chat-history-tide") && !has(rt, "chat-loading")
    });
    let tree = rt.accessibility_json();
    let history = node(&tree, "chat-history-tide").unwrap().to_string();
    assert!(history.contains("A Lantern by the bay"));
    assert!(!history.contains("A Lantern by the sea"));
}

#[test]
fn saved_message_search_rejects_held_replacements_and_scope_changes() {
    let (_root, mut rt, stage) = message_library("sessions");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    search_lantern(&mut rt);
    reveal_card_control(&mut rt, TIDE);
    let (x, y) = rt.find(TIDE).unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());

    // Same conversation, message, title and position, but not the history we pressed.
    executor.block_on(replace_tide_history(&runtime, "Night walk"));
    wait_for(&mut rt, |rt| {
        node(&rt.accessibility_json(), TIDE)
            .is_some_and(|hit| hit.to_string().contains("A Lantern by the bay"))
    });
    reveal_card_control(&mut rt, TIDE);
    assert_eq!(rt.find(TIDE), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(!has(&rt, "library-working") && !has(&rt, "session-detail"));
    rt.click(TIDE);
    wait_for(&mut rt, |rt| {
        node(&rt.accessibility_json(), "session-detail").is_some_and(|d| has_name(d, "tide"))
            && !has(rt, "library-working")
    });
    rt.activate("session-close");
    wait_for(&mut rt, |rt| has(rt, TIDE) && has(rt, TWIN));
    rt.click("session-message-query");
    rt.key(KeyEvent::from(Key::End));
    rt.frame(DT);
    rt.ime(rune::Ime::Preedit("かな".into(), Some((6, 6)), Vec::new()));
    rt.frame(DT);
    assert_eq!(rt.focused_preedit(), Some(("かな", Some((6, 6)))));
    rt.ime(rune::Ime::Commit("漢字".into()));
    rt.frame(DT);
    assert!(!has(&rt, TIDE) && !has(&rt, TWIN));
    // Retiring the old hits must leave typing and Enter in the same query editor.
    rt.key(KeyEvent::from(Key::Text("!".into())));
    rt.frame(DT);
    assert_field(
        &rt.accessibility_json(),
        "session-message-query",
        "  lAnTeRn  漢字!",
    );
    rt.key(KeyEvent::from(Key::Enter));
    wait_for(&mut rt, |rt| has(rt, "session-message-empty"));
    replace(&mut rt, "session-message-query", "lantern");
    rt.activate("session-message-search");
    wait_for(&mut rt, |rt| has(rt, TIDE) && has(rt, TWIN));

    // A metadata-only change to an unrelated session invalidates its hit, not the search.
    executor
        .block_on(runtime.set_session_character("tide", &stage))
        .unwrap();
    wait_for(&mut rt, |rt| !has(rt, TIDE) && has(rt, TWIN));
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("A Lantern by the bay")
    );
    executor
        .block_on(runtime.set_session_character("source", &stage))
        .unwrap();
    wait_for(&mut rt, |rt| {
        node(&rt.accessibility_json(), "session-message-scope")
            .is_some_and(|scope| scope.to_string().contains("Mira"))
    });
    assert!(!has(&rt, TWIN) && !has(&rt, TIDE));
    assert_field(&rt.accessibility_json(), "session-message-query", "");
    replace(&mut rt, "session-message-query", "lantern");
    rt.activate("session-message-search");
    wait_for(&mut rt, |rt| {
        has(rt, TIDE) && has(rt, "session-message-result-stage")
    });
    assert!(!has(&rt, TWIN) && !has(&rt, "session-message-result-unbound"));
    executor
        .block_on(runtime.set_session_character("source", "orphan"))
        .unwrap();
    wait_for(&mut rt, |rt| has(rt, "session-message-unavailable"));
    let tree = rt.accessibility_json();
    assert!(!enabled(&tree, "session-message-search"));
    assert!(node(&tree, TIDE).is_none() && node(&tree, "session-message-result-stage").is_none());
    assert_field(&tree, "session-message-query", "");
}

#[test]
fn saved_message_search_protects_unsaved_session_edits() {
    let (_root, mut rt, _) = message_library("sessions");
    replace(&mut rt, "library-search", "tide");
    select_session(&mut rt, "tide");
    replace(&mut rt, "session-title", "Edited walk");
    replace(&mut rt, "session-universe", "coast");
    search_lantern(&mut rt);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "session-message-unsaved").is_some());
    assert!(!enabled(&tree, TIDE) && !enabled(&tree, TWIN));
    rt.activate("session-message-clear");
    assert!(!has(&rt, TIDE) && !has(&rt, TWIN));
    assert_field(&rt.accessibility_json(), "session-message-query", "");
    rt.activate("session-search-messages");
    let tree = rt.accessibility_json();
    assert_field(&tree, "library-search", "tide");
    assert!(node(&tree, "session-tide").is_some() && node(&tree, "session-twin").is_none());
    assert_field(&tree, "session-title", "Edited walk");
    assert_field(&tree, "session-universe", "coast");
}

#[test]
fn saved_message_search_requires_a_recipient() {
    let (_root, _db, mut rt) = session_library(ALPHA_HISTORY);
    rt.activate("session-search-messages");
    let tree = rt.accessibility_json();
    assert!(session_name(&rt, "session-message-unavailable").contains("Choose a character"));
    assert!(node(&tree, "session-message-search").is_some());
    assert!(!enabled(&tree, "session-message-search"));
    assert!(node(&tree, "session-message-empty").is_none());
    rt.activate("session-search-messages");
    assert!(has(&rt, "session-alpha"));
}

#[test]
fn conversation_dates_show_creation_and_last_activity_or_the_specific_undated_id() {
    let (_root, _db, rt) = session_library(
        "insert into sessions(id,title,created_at,updated_at) values
         ('dated','Timed',1741944360000,1748801100000),
         ('untimed','Missing',-9223372036854775808,3),
         ('nonfinite','Out of range',9223372036854775807,9223372036854775807);",
    );
    let tree = rt.accessibility_json();
    let dated = node(&tree, "library-session-row-dated").unwrap();
    assert!(has_name(
        dated,
        "Mar 14, 2025 09:26 UTC\nLast active Jun 1, 2025 18:05 UTC"
    ));
    assert!(!has_name(dated, "dated"));
    for id in ["untimed", "nonfinite"] {
        assert!(has_name(
            node(&tree, &format!("library-session-row-{id}")).unwrap(),
            id
        ));
    }
}

#[test]
fn activation_reports_the_exact_id_and_preserves_uncommitted_title_and_scope() {
    let (_root, _db, mut rt) = session_library(
        "insert into sessions(id,title,created_at,updated_at) values
         ('s1','To activate',1,1),('s10','To activate',2,2);",
    );
    select_session(&mut rt, "s1");
    replace(&mut rt, "session-title", "A draft");
    replace(&mut rt, "session-universe", "draft-world");
    rt.activate("session-activate");
    assert_eq!(
        session_receipt(&mut rt),
        "Activated session s1 (\"To activate\")."
    );
    let executor = tokio::runtime::Runtime::new().unwrap();
    let active = executor
        .block_on(handle(&rt).active_session())
        .unwrap()
        .unwrap();
    assert_eq!(active.id, "s1");
    assert_eq!(active.title, "To activate");
    assert_eq!(active.metadata, json!({}));
    let tree = rt.accessibility_json();
    assert!(has_name(
        node(&tree, "library-session-row-s1").unwrap(),
        "Active conversation"
    ));
    assert!(!has_name(
        node(&tree, "library-session-row-s10").unwrap(),
        "Active conversation"
    ));
    assert!(
        node(&tree, "session-title")
            .unwrap()
            .to_string()
            .contains("A draft")
    );
    assert!(
        node(&tree, "session-universe")
            .unwrap()
            .to_string()
            .contains("draft-world")
    );
    rt.activate("session-set-universe");
    session_receipt(&mut rt);
    assert!(
        node(&rt.accessibility_json(), "session-title")
            .unwrap()
            .to_string()
            .contains("A draft")
    );
    let saved = executor
        .block_on(handle(&rt).session("s1"))
        .unwrap()
        .unwrap();
    assert_eq!(saved.title, "To activate");
    assert_eq!(saved.metadata["universeId"], "draft-world");
}

#[test]
fn held_activation_cannot_move_to_a_same_title_replacement() {
    let (_root, _db, mut rt) = session_library(
        "insert into sessions(id,title,created_at,updated_at) values
         ('aa','Identical',1,2),('bb','Identical',1,3);",
    );
    select_session(&mut rt, "aa");
    let (x, y) = rt.find("session-activate").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    select_session(&mut rt, "bb");
    assert_eq!(rt.find("session-activate"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(!has(&rt, "library-working") && !has(&rt, "library-status"));
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert!(
        executor
            .block_on(handle(&rt).active_session())
            .unwrap()
            .is_none()
    );
    rt.click("session-activate");
    assert_eq!(
        session_receipt(&mut rt),
        "Activated session bb (\"Identical\")."
    );
    assert_eq!(
        executor
            .block_on(handle(&rt).active_session())
            .unwrap()
            .unwrap()
            .id,
        "bb"
    );
}

#[test]
fn activation_denial_keeps_the_original_selection_and_allows_retry() {
    let (_root, db, mut rt) = session_library(
        "insert into sessions(id,title,created_at,updated_at) values
         ('s1','First session',1,2),('s2','Second session',1,1);",
    );
    let executor = tokio::runtime::Runtime::new().unwrap();
    executor
        .block_on(handle(&rt).activate_session(Some("s2")))
        .unwrap();
    select_session(&mut rt, "s1");
    db.execute_batch(
        "create trigger deny_activation before insert on settings when new.key='settings/chat'
         begin select raise(abort,'private activation denial'); end;
         create trigger deny_update before update on settings when new.key='settings/chat'
         begin select raise(abort,'private activation denial'); end;",
    )
    .unwrap();
    rt.activate("session-activate");
    wait_for(&mut rt, |rt| {
        has(rt, "library-error") && !has(rt, "library-working")
    });
    assert!(session_name(&rt, "library-error").contains("The conversation was not changed."));
    assert_eq!(session_name(&rt, "session-s1"), "First session");
    assert!(!has(&rt, "library-status"));
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private activation denial")
    );
    assert_eq!(
        executor
            .block_on(handle(&rt).active_session())
            .unwrap()
            .unwrap()
            .id,
        "s2"
    );
    db.execute_batch("drop trigger deny_activation; drop trigger deny_update;")
        .unwrap();
    rt.activate("session-activate");
    assert_eq!(
        session_receipt(&mut rt),
        "Activated session s1 (\"First session\")."
    );
    assert_eq!(
        executor
            .block_on(handle(&rt).active_session())
            .unwrap()
            .unwrap()
            .id,
        "s1"
    );
    assert!(!has(&rt, "library-error"));
}

#[test]
fn fork_receipt_identifies_source_and_copy_even_with_identical_titles() {
    let (_root, _db, mut rt) = session_library(
        "insert into sessions(id,title,created_at,updated_at) values
         ('target','To fork',1,2),('another','To fork',1,3);
         insert into messages(id,session_id,role,content,created_at) values
         ('original','target','user','Only in the selected thread',1);",
    );
    select_session(&mut rt, "target");
    rt.activate("session-fork");
    let receipt = session_receipt(&mut rt);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let sessions = executor.block_on(handle(&rt).sessions()).unwrap();
    let copy = sessions
        .iter()
        .find(|s| s.id != "target" && s.id != "another")
        .unwrap();
    assert_eq!(copy.title, "To fork");
    assert_eq!(
        receipt,
        format!(
            "Forked session target into {}. The original is unchanged.",
            copy.id
        )
    );
    assert_eq!(
        session_name(&rt, &format!("session-{}", copy.id)),
        "To fork"
    );
    assert_eq!(session_name(&rt, "session-target"), "To fork");
    let history = executor.block_on(handle(&rt).history(&copy.id)).unwrap();
    assert_eq!(history[0].content, "Only in the selected thread");
    assert_ne!(history[0].id, "original");
    assert_eq!(
        executor.block_on(handle(&rt).history("target")).unwrap()[0].id,
        "original"
    );
}

#[test]
fn held_session_fork_rejects_same_id_history_replacement() {
    let (_root, _db, mut rt) = session_library("");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    executor
        .block_on(runtime.import_session(session_document("source", 3, "Reviewed message")))
        .unwrap();
    wait_for(&mut rt, |rt| {
        has(rt, "session-source") && !has(rt, "library-loading")
    });
    executor
        .block_on(runtime.activate_session(Some("source")))
        .unwrap();
    executor
        .block_on(runtime.set_draft("source", "Still writing".into()))
        .unwrap();
    select_session(&mut rt, "source");
    reveal_card_control(&mut rt, "session-fork");
    let (x, y) = rt.find("session-fork").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());

    let mut replacement = session_document("source", 4, "Replacement message");
    let tail = json!({"type":"message", "message":{
        "id":"source-tail", "session_id":"source", "role":"assistant",
        "content":"Replacement tail", "created_at":3, "metadata":{}
    }});
    replacement.extend_from_slice(format!("{tail}\n").as_bytes());
    executor
        .block_on(runtime.import_session(replacement))
        .unwrap();
    wait_for(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "session-totals")
            .is_some_and(|totals| has_name(totals, "Conversations: 1 · Messages: 2"))
            && node(&tree, "library-loading").is_none()
            && node(&tree, "library-working").is_none()
            && enabled(&tree, "session-fork")
    });
    reveal_card_control(&mut rt, "session-fork");
    assert_eq!(rt.find("session-fork"), Some((x, y)));

    // Keep an incorrectly admitted fork pending until its busy state is observed.
    let (entered, ready) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let writer = runtime.clone();
    executor.spawn(async move {
        writer
            .update::<CardsSettings>(move |_| {
                entered.send(()).unwrap();
                let _ = resume.recv_timeout(Duration::from_secs(8));
            })
            .await
            .unwrap();
    });
    ready.recv_timeout(Duration::from_secs(8)).unwrap();
    rt.pointer_up(x, y);
    rt.frame(DT);
    let tree = rt.accessibility_json();
    release.send(()).unwrap();
    assert!(enabled(&tree, "session-fork"), "stale fork was admitted");
    assert!(node(&tree, "library-working").is_none());
    assert_eq!(executor.block_on(runtime.sessions()).unwrap().len(), 1);
    assert_eq!(
        executor
            .block_on(runtime.active_session())
            .unwrap()
            .unwrap()
            .id,
        "source"
    );
    assert_eq!(
        executor.block_on(runtime.draft("source")).unwrap(),
        "Still writing"
    );

    rt.click("session-fork");
    let receipt = session_receipt(&mut rt);
    let sessions = executor.block_on(runtime.sessions()).unwrap();
    let copy = sessions.iter().find(|row| row.id != "source").unwrap();
    assert_eq!(sessions.len(), 2);
    assert_eq!(
        receipt,
        format!(
            "Forked session source into {}. The original is unchanged.",
            copy.id
        )
    );
    let history = executor.block_on(runtime.history(&copy.id)).unwrap();
    assert_eq!(
        history
            .iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["Replacement message", "Replacement tail"]
    );
    assert!(
        executor
            .block_on(runtime.draft(&copy.id))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        executor.block_on(runtime.draft("source")).unwrap(),
        "Still writing"
    );
}

#[test]
fn blank_saved_ids_cannot_open_or_activate_a_different_conversation() {
    let (_root, _db, mut rt) = session_library(
        "insert into sessions(id,title,created_at,updated_at) values
         ('','No ID',1,3),('  ','Spaces',1,2),('valid','Saved conversation',1,1);",
    );
    let tree = rt.accessibility_json();
    for (id, title) in [("", "No ID"), ("  ", "Spaces")] {
        let row = node(&tree, &format!("library-session-row-{id}")).unwrap();
        assert!(has_name(row, title));
        assert!(has_name(
            row,
            "Cannot open this conversation: missing identifier."
        ));
        assert!(!enabled(row, &format!("session-{id}")));
        rt.activate(&format!("session-{id}"));
        assert!(!has(&rt, "session-open") && !has(&rt, "session-activate"));
        assert!(!has(&rt, "composer") && !has(&rt, "library-working"));
    }
    select_session(&mut rt, "valid");
    let tree = rt.accessibility_json();
    assert!(enabled(&tree, "session-open") && enabled(&tree, "session-activate"));
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert!(
        executor
            .block_on(handle(&rt).active_session())
            .unwrap()
            .is_none()
    );
}

#[test]
fn library_exports_selected_jsonl_not_the_active_thread_or_unsaved_fields() {
    let (root, _db, mut rt) = session_library(
        "insert into sessions(id,title,created_at,updated_at) values
         ('selected','Saved thread',1,2),('other','Active thread',1,3);
         insert into messages(id,session_id,role,content,created_at) values
         ('source','selected','user','Keep this message',1);",
    );
    let executor = tokio::runtime::Runtime::new().unwrap();
    executor
        .block_on(handle(&rt).activate_session(Some("other")))
        .unwrap();
    let expected = executor
        .block_on(handle(&rt).export_session("selected"))
        .unwrap();
    select_session(&mut rt, "selected");
    replace(&mut rt, "session-title", "Not saved");
    rt.activate("session-export");
    assert_eq!(
        rt.file_dialog().unwrap().1.file_name.as_deref(),
        Some("anima-session-selected.jsonl")
    );
    let destination = root.path().join("chosen.jsonl");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_path(destination.clone())))
        .unwrap();
    assert_eq!(
        session_receipt(&mut rt),
        "Exported session selected to chosen.jsonl. Unsaved edits were not included."
    );
    assert_eq!(std::fs::read(destination).unwrap(), expected);
    assert_eq!(
        executor
            .block_on(handle(&rt).active_session())
            .unwrap()
            .unwrap()
            .id,
        "other"
    );
    assert!(
        node(&rt.accessibility_json(), "session-title")
            .unwrap()
            .to_string()
            .contains("Not saved")
    );
}

fn session_document(id: &str, revision: i64, content: &str) -> Vec<u8> {
    let session = anima_store::StoredSession {
        id: id.into(),
        title: "Imported star chart".into(),
        created_at: 1,
        updated_at: revision,
        metadata: json!({"characterId":"new-reader"}),
    };
    let message = anima_store::StoredMessage {
        id: format!("{id}-line"),
        session_id: id.into(),
        role: "user".into(),
        content: content.into(),
        created_at: 2,
        metadata: json!({"vendor":[true,null]}),
    };
    format!(
        "{{\"type\":\"session\",\"session\":{}}}\n{{\"type\":\"message\",\"message\":{}}}\n",
        serde_json::to_string(&session).unwrap(),
        serde_json::to_string(&message).unwrap(),
    )
    .into_bytes()
}

fn review_session_file(rt: &mut Runtime<State>, file: FileHandle) {
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(Some(file)).unwrap();
    wait_for(rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "session-import-review").is_some()
            || (node(&tree, "library-working").is_none()
                && (node(&tree, "library-error").is_some()
                    || node(&tree, "library-status").is_some()))
    });
    assert!(
        has(rt, "session-import-review"),
        "missing consent before import"
    );
}

fn review_session(rt: &mut Runtime<State>, bytes: Vec<u8>) {
    review_session_file(rt, FileHandle::from_bytes("private-source.jsonl", bytes));
}

#[test]
fn session_import_reviews_original_bytes_and_reports_every_revision_outcome() {
    let (root, db, mut rt) = session_library("");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let original = session_document("private-id", 7, "雪\nprivate message");
    let path = root.path().join("private-source.jsonl");
    std::fs::write(&path, &original).unwrap();
    review_session_file(&mut rt, FileHandle::from_path(path.clone()));
    let review = rt.accessibility_json().to_string();
    for secret in [
        "private-source",
        "private-id",
        "Imported star chart",
        "private message",
    ] {
        assert!(!review.contains(secret));
    }
    assert!(review.contains(&format!("Session document · {} B", original.len())));
    assert!(review.contains("newer revision") && review.contains("entire message history"));
    assert!(executor.block_on(runtime.sessions()).unwrap().is_empty());

    // Reopening the chosen path at confirmation would import a different revision.
    std::fs::write(&path, session_document("private-id", 9, "substituted")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    rt.activate("session-import-confirm");
    assert!(!has(&rt, "session-import-review") && has(&rt, "library-working"));
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(DT);
    assert!(rt.file_dialog().is_none());
    assert_eq!(rt.state.screen, anima_app::Screen::Sessions);
    let pending = rt.accessibility_json();
    assert!(node(&pending, "session-title").is_none());
    assert!(node(&pending, "session-detail").is_none());
    assert!(node(&pending, "session-import-review").is_none());
    assert!(node(&pending, "library-working").is_some());
    db.execute_batch("COMMIT").unwrap();
    assert_eq!(session_receipt(&mut rt), "Imported session (revision 7).");
    let saved = || {
        executor
            .block_on(runtime.export_session("private-id"))
            .unwrap()
    };
    assert_eq!(saved(), original);

    for (bytes, reason) in [
        (original.clone(), "duplicate"),
        (session_document("private-id", 6, "stale"), "older"),
        (session_document("private-id", 7, "divergent"), "conflict"),
    ] {
        review_session(&mut rt, bytes);
        rt.activate("session-import-confirm");
        assert_eq!(
            session_receipt(&mut rt),
            format!("Session was not applied ({reason}, revision 7).")
        );
        assert_eq!(saved(), original);
    }
    let mut invalid = session_document("private-id", 8, "Must roll back");
    invalid.extend_from_slice(b"private malformed suffix\n");
    review_session(&mut rt, invalid);
    rt.activate("session-import-confirm");
    wait_for(&mut rt, |rt| {
        has(rt, "library-error") && !has(rt, "library-working")
    });
    assert!(session_name(&rt, "library-error").contains("no session was changed"));
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private malformed suffix")
    );
    assert!(!has(&rt, "library-status") && !has(&rt, "session-import-review"));
    assert_eq!(saved(), original);

    // Even valid, newer session bytes under a vault extension must not reach review.
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_bytes(
        "vault.zip",
        session_document("private-id", 9, "Wrong document type"),
    )))
    .unwrap();
    wait_for(&mut rt, |rt| {
        has(rt, "session-import-review")
            || (has(rt, "library-error") && !has(rt, "library-working"))
    });
    assert!(!has(&rt, "session-import-review") && !has(&rt, "library-status"));
    let guidance = session_name(&rt, "library-error").to_ascii_lowercase();
    assert!(guidance.contains("jsonl") && !guidance.contains("zip") && !guidance.contains("vault"));
    assert_eq!(saved(), original);
}

#[test]
fn session_import_cancellation_retires_a_blocked_read_before_the_next_review() {
    let (_root, _db, mut rt) = session_library("");
    rt.activate("library-import-file");
    assert!(has(&rt, "session-import-cancel-read"));
    rt.resolve_file_dialog_handle(None).unwrap();
    assert_eq!(
        session_receipt(&mut rt),
        "Session import cancelled. No file was selected."
    );
    let (started, reading) = std::sync::mpsc::sync_channel(1);
    let (release, held) = std::sync::mpsc::channel();
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(Some(FileHandle::from_provider(
        "old.jsonl",
        HeldDocument {
            data: session_document("retired", 7, "Old document"),
            started,
            release: std::sync::Mutex::new(held),
        },
    )))
    .unwrap();
    rt.frame(DT);
    reading.recv_timeout(Duration::from_secs(5)).unwrap();
    rt.activate("session-import-cancel-read");
    assert_eq!(session_receipt(&mut rt), "Cancelled; nothing was changed.");
    let next = session_document("current", 8, "Replacement document");
    review_session(&mut rt, next.clone());
    release.send(()).unwrap();
    // The provider owns the only sender. Wait for the abandoned reader to exit.
    assert_eq!(
        reading.recv_timeout(Duration::from_secs(5)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    assert!(executor.block_on(runtime.sessions()).unwrap().is_empty());
    rt.frame(DT);
    assert!(has(&rt, "session-import-review") && !has(&rt, "library-error"));
    rt.activate("session-import-confirm");
    assert_eq!(session_receipt(&mut rt), "Imported session (revision 8).");
    assert_eq!(
        executor
            .block_on(runtime.export_session("current"))
            .unwrap(),
        next
    );
    assert!(
        executor
            .block_on(runtime.session("retired"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn session_import_held_confirm_and_cancel_cannot_act_on_a_replacement() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    for action in ["session-import-confirm", "session-import-cancel"] {
        let (_root, _db, mut rt) = session_library("");
        review_session(&mut rt, session_document("a", 7, "first"));
        let (x, y) = rt.find(action).unwrap();
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.frame(DT);
        assert!(rt.pressing());
        rt.activate("session-import-cancel");
        assert_eq!(session_receipt(&mut rt), "Cancelled; nothing was changed.");
        let replacement = session_document("b", 7, "other");
        review_session(&mut rt, replacement.clone());
        assert_eq!(rt.find(action), Some((x, y)));
        rt.pointer_up(x, y);
        rt.frame(DT);
        assert!(
            has(&rt, "session-import-review"),
            "stale {action} activated"
        );
        let runtime = handle(&rt);
        assert!(executor.block_on(runtime.sessions()).unwrap().is_empty());
        rt.click("session-import-confirm");
        assert_eq!(session_receipt(&mut rt), "Imported session (revision 7).");
        assert_eq!(
            executor.block_on(runtime.export_session("b")).unwrap(),
            replacement
        );
        assert!(executor.block_on(runtime.session("a")).unwrap().is_none());
    }
}

fn assert_field(tree: &Value, key: &str, expected: &str) {
    fn value(tree: &Value) -> Option<&str> {
        tree.get("value")
            .and_then(Value::as_str)
            .or_else(|| tree.get("children")?.as_array()?.iter().find_map(value))
    }
    assert_eq!(node(tree, key).and_then(value), Some(expected), "{key}");
}

#[test]
fn session_import_preserves_filter_loaded_prefix_selection_and_dirty_editor() {
    let (_root, db, mut rt) = session_library(
        "with recursive n(i) as (values(1) union all select i+1 from n where i<200)
         insert into sessions(id,title,created_at,updated_at)
         select 'other-' || i, 'Hidden', 1, 100+i from n;
         insert into sessions(id,title,created_at,updated_at) values
         ('active','Star neighbor',1,3),('edited','Star before',1,2),('tail','Star archive',1,1);",
    );
    assert!(!has(&rt, "session-tail"));
    rt.activate("library-load-more");
    wait_for(&mut rt, |rt| has(rt, "session-tail"));
    replace(&mut rt, "library-search", "star");
    select_session(&mut rt, "active");
    rt.activate("session-activate");
    session_receipt(&mut rt);
    select_session(&mut rt, "edited");
    replace(&mut rt, "session-title", "Unsent title");
    replace(&mut rt, "session-universe", "draft-world");
    let incoming = session_document("edited", 7, "Replaced history");
    review_session(&mut rt, incoming.clone());
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    rt.activate("session-import-confirm");
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(DT);
    assert_eq!(rt.state.screen, anima_app::Screen::Sessions);
    assert!(rt.file_dialog().is_none());
    let pending = rt.accessibility_json();
    assert!(node(&pending, "session-import-review").is_none());
    assert!(node(&pending, "library-working").is_some());
    assert!(has_name(
        node(&pending, "session-detail").unwrap(),
        "edited"
    ));
    assert_field(&pending, "session-title", "Unsent title");
    assert_field(&pending, "session-universe", "draft-world");
    db.execute_batch("COMMIT").unwrap();
    assert_eq!(session_receipt(&mut rt), "Imported session (revision 7).");
    assert_eq!(session_name(&rt, "session-edited"), "Imported star chart");
    assert_eq!(session_name(&rt, "session-tail"), "Star archive");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "session-other-1").is_none());
    assert!(has_name(node(&tree, "session-detail").unwrap(), "edited"));
    assert!(has_name(
        node(&tree, "library-session-row-active").unwrap(),
        "Active conversation"
    ));
    for (key, value) in [
        ("library-search", "star"),
        ("session-title", "Unsent title"),
        ("session-universe", "draft-world"),
        ("session-character", "new-reader"),
    ] {
        assert_field(&tree, key, value);
    }
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let active = executor
        .block_on(runtime.active_session())
        .unwrap()
        .unwrap();
    assert_eq!(active.id, "active");
    assert_eq!(
        executor.block_on(runtime.export_session("edited")).unwrap(),
        incoming
    );
}

#[test]
fn session_import_review_fits_desktop_and_keyboard_phone() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (scene, size, name) in [
        ("stage", SIZE, "ck1-session-import-review-desktop"),
        ("phone", (390., 844.), "ck1-session-import-review-phone"),
    ] {
        let mut rt = anima_app::test_app(scene, size)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.));
        rt.frame(DT);
        let active = executor
            .block_on(handle(&rt).active_session())
            .unwrap()
            .unwrap();
        rt.update(|s, _| s.navigate(anima_app::Screen::Sessions));
        wait_for(&mut rt, |rt| {
            has(rt, "session-totals") && !has(rt, "library-loading")
        });
        replace(&mut rt, "library-search", &active.title);
        select_session(&mut rt, &active.id);
        replace(&mut rt, "session-universe", "keep-this-edit");
        let (top, bottom) = if scene == "phone" {
            rt.set_safe_area([44., 0., 34., 0.]);
            rt.set_keyboard_inset(300.);
            rt.frame(DT);
            (44., 544.)
        } else {
            (0., size.1)
        };
        review_session(&mut rt, session_document("new", 7, "Private history"));
        rt.settle_all();
        rt.frame(0.);
        assert_eq!(rt.presented_focus_key(), Some("session-import-cancel"));
        let tree = rt.accessibility_json();
        for key in [
            "library-import-file",
            "library-search",
            "session-detail",
            "session-new",
        ] {
            assert!(node(&tree, key).is_none(), "{key} behind review");
        }
        let elements = rt.elements();
        let [warning, cancel, confirm] = [
            "session-import-warning",
            "session-import-cancel",
            "session-import-confirm",
        ]
        .map(|key| {
            let item = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key) && !el.exiting)
                .unwrap_or_else(|| panic!("missing {key}"));
            let [x, y, w, h] = item.rect;
            assert!(!item.text_cut && w > 0. && h > 0., "{key}");
            assert!(
                x >= 0. && y >= top && x + w <= size.0 + 0.5 && y + h <= bottom + 0.5,
                "{key}: {:?}",
                item.rect
            );
            for (visible, raw) in item.visible.into_iter().zip(item.rect) {
                assert!((visible - raw).abs() < 0.5, "{key} clipped");
            }
            if key != "session-import-warning" {
                assert!(w >= 48. && h >= 48. && rt.find(key).is_some(), "{key}");
            }
            item.rect
        });
        assert!(warning[1] + warning[3] <= cancel[1].min(confirm[1]));
        if scene == "phone" {
            assert!(cancel[1] + cancel[3] <= confirm[1]);
        } else {
            assert!(cancel[0] + cancel[2] <= confirm[0]);
        }
        capture::save(
            &mut rt,
            "ANIMA_CK_CAPTURE_DIR",
            "session-import-review",
            name,
        );
        rt.key(KeyEvent::from(Key::Tab));
        rt.frame(DT);
        assert_eq!(rt.presented_focus_key(), Some("session-import-confirm"));
        rt.key(KeyEvent::from(Key::Escape));
        wait_for(&mut rt, |rt| {
            rt.presented_focus_key() == Some("library-import-file")
        });
        let tree = rt.accessibility_json();
        assert!(has_name(node(&tree, "session-detail").unwrap(), &active.id));
        assert_field(&tree, "session-universe", "keep-this-edit");
        assert!(
            executor
                .block_on(handle(&rt).session("new"))
                .unwrap()
                .is_none()
        );
    }
}

const TWO_CONVERSATIONS: &str = "insert into sessions(id,title,created_at,updated_at) values
    ('s1','first',1,3),('s2','second',1,2);";

fn confirm_removal(rt: &mut Runtime<State>, id: &str) {
    select_session(rt, id);
    rt.activate("session-delete");
    assert!(has(rt, "library-delete-confirmation"));
    rt.activate("library-delete-confirm");
}

#[test]
fn cancelled_confirmation_cannot_delete_a_reopened_conversation_on_release() {
    let (_root, _db, mut rt) = session_library(
        "insert into sessions(id,title,created_at,updated_at) values ('exact','To delete',1,2);",
    );
    select_session(&mut rt, "exact");
    rt.activate("session-delete");
    assert_eq!(
        session_name(&rt, "library-delete-confirmation"),
        "Delete \"To delete\"?"
    );
    let (x, y) = rt.find("library-delete-confirm").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    rt.activate("library-delete-cancel");
    assert!(!has(&rt, "library-delete-confirmation"));
    rt.activate("session-delete");
    assert_eq!(rt.find("library-delete-confirm"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(has(&rt, "library-delete-confirmation") && !has(&rt, "library-working"));
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert!(
        executor
            .block_on(handle(&rt).session("exact"))
            .unwrap()
            .is_some()
    );
    rt.click("library-delete-confirm");
    assert_eq!(
        session_receipt(&mut rt),
        "Deleted session exact (\"To delete\")."
    );
    assert!(!has_name(&rt.accessibility_json(), "To delete"));
    assert!(!has(&rt, "session-exact"));
    assert!(
        executor
            .block_on(handle(&rt).session("exact"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn cancelling_first_confirmation_then_deleting_second_targets_only_the_second_id() {
    let (_root, _db, mut rt) = session_library(TWO_CONVERSATIONS);
    select_session(&mut rt, "s1");
    rt.activate("session-delete");
    assert_eq!(
        session_name(&rt, "library-delete-confirmation"),
        "Delete \"first\"?"
    );
    rt.activate("library-delete-cancel");
    assert!(!has(&rt, "library-delete-confirmation") && !has(&rt, "library-status"));
    assert!(has(&rt, "session-s1") && has(&rt, "session-s2"));
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert_eq!(executor.block_on(handle(&rt).sessions()).unwrap().len(), 2);
    confirm_removal(&mut rt, "s2");
    assert_eq!(session_receipt(&mut rt), "Deleted session s2 (\"second\").");
    assert_eq!(session_name(&rt, "session-s1"), "first");
    assert!(!has(&rt, "session-s2"));
    let saved = executor.block_on(handle(&rt).sessions()).unwrap();
    assert_eq!(
        saved.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["s1"]
    );
}

#[test]
fn cancelling_and_retrying_a_denied_second_session_preserves_the_first() {
    let (_root, db, mut rt) = session_library(
        "insert into sessions(id,title,created_at,updated_at) values
         ('s1','First session',1,3),('s2','Second session',1,2);",
    );
    select_session(&mut rt, "s2");
    rt.activate("session-delete");
    assert_eq!(
        session_name(&rt, "library-delete-confirmation"),
        "Delete \"Second session\"?"
    );
    rt.activate("library-delete-cancel");
    assert!(!has(&rt, "library-delete-confirmation") && !has(&rt, "library-status"));
    assert_eq!(session_name(&rt, "session-s1"), "First session");
    assert_eq!(session_name(&rt, "session-s2"), "Second session");
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert_eq!(executor.block_on(handle(&rt).sessions()).unwrap().len(), 2);

    db.execute_batch(
        "create trigger deny_second before delete on sessions when old.id='s2'
        begin select raise(abort,'private rejected deletion'); end;
        update sessions set title='First session updated' where id='s1';",
    )
    .unwrap();
    rt.activate("session-delete");
    rt.activate("library-delete-confirm");
    wait_for(&mut rt, |rt| {
        has(rt, "library-error") && !has(rt, "library-working")
    });
    assert!(session_name(&rt, "library-error").contains("The conversation was not deleted."));
    assert!(!has(&rt, "library-loading") && !has(&rt, "library-status"));
    assert_eq!(session_name(&rt, "session-s1"), "First session");
    assert_eq!(session_name(&rt, "session-s2"), "Second session");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private rejected deletion")
    );
    db.execute_batch("drop trigger deny_second;").unwrap();
    rt.activate("session-delete");
    rt.activate("library-delete-confirm");
    assert_eq!(
        session_receipt(&mut rt),
        "Deleted session s2 (\"Second session\")."
    );
    assert_eq!(session_name(&rt, "session-s1"), "First session updated");
    assert!(!has(&rt, "session-s2") && !has(&rt, "library-error"));
}

#[test]
fn failed_refresh_after_removal_keeps_survivor_and_distinguishes_already_gone() {
    for already_gone in [false, true] {
        let (_root, db, mut rt) = session_library(TWO_CONVERSATIONS);
        select_session(&mut rt, "s1");
        rt.activate("session-delete");
        if already_gone {
            db.execute("delete from sessions where id='s1'", [])
                .unwrap();
        }
        db.execute("update sessions set metadata='broken' where id='s2'", [])
            .unwrap();
        rt.activate("library-delete-confirm");
        let receipt = session_receipt(&mut rt);
        assert!(session_name(&rt, "library-error").contains("Could not refresh conversations."));
        assert_eq!(session_name(&rt, "session-s2"), "second");
        assert!(!has(&rt, "session-s1"));
        assert!(!has_name(&rt.accessibility_json(), "first"));
        if already_gone {
            assert_eq!(receipt, "Session s1 was already gone.");
            assert!(
                !rt.accessibility_json()
                    .to_string()
                    .contains("Deleted session")
            );
        } else {
            assert_eq!(receipt, "Deleted session s1 (\"first\").");
        }
        let remaining: String = db
            .query_row("select id from sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, "s2");
    }
}

#[test]
fn rejected_delete_preserves_both_rows_without_reloading_and_never_claims_success() {
    for target in ["s1", "s2"] {
        let (_root, db, mut rt) = session_library(TWO_CONVERSATIONS);
        // A silent out-of-band title change makes an unintended follow-up read observable.
        db.execute_batch(&format!(
            "create trigger reject_delete before delete on sessions when old.id='{target}'
             begin select raise(abort,'private deletion denial'); end;
             update sessions set title='Changed outside the page' where id != '{target}';"
        ))
        .unwrap();
        confirm_removal(&mut rt, target);
        wait_for(&mut rt, |rt| {
            has(rt, "library-error") && !has(rt, "library-working")
        });
        assert!(session_name(&rt, "library-error").contains("The conversation was not deleted."));
        assert!(!has(&rt, "library-loading") && !has(&rt, "library-status"));
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("private deletion denial")
        );
        assert_eq!(session_name(&rt, "session-s1"), "first");
        assert_eq!(session_name(&rt, "session-s2"), "second");
        assert_eq!(
            db.query_row("select count(*) from sessions", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        rt.activate("library-refresh");
        wait_for(&mut rt, |rt| {
            has_name(&rt.accessibility_json(), "Changed outside the page")
        });
    }
}

#[test]
fn unavailable_listing_ends_loading_and_refresh_recovers_the_saved_conversation() {
    let (_root, db, mut rt) = session_library("");
    db.execute_batch(
        "insert into sessions(id,title,created_at,updated_at,metadata)
        values ('bad','Recoverable',1,2,'private damaged row');",
    )
    .unwrap();
    rt.activate("library-refresh");
    wait_for(&mut rt, |rt| {
        has(rt, "library-error") && !has(rt, "library-loading")
    });
    assert!(
        session_name(&rt, "library-error")
            .contains("Could not refresh conversations. local operation failed")
    );
    assert!(!has(&rt, "library-empty"));
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private damaged row")
    );
    db.execute("update sessions set metadata='{}' where id='bad'", [])
        .unwrap();
    rt.activate("library-refresh");
    wait_for(&mut rt, |rt| {
        has(rt, "session-bad") && !has(rt, "library-loading")
    });
    assert_eq!(session_name(&rt, "session-bad"), "Recoverable");
    assert!(!has(&rt, "library-error"));
}

const ALPHA_HISTORY: &str = "insert into sessions(id,title,created_at,updated_at) values
    ('alpha','Alpha session',1,2);
    insert into messages(id,session_id,role,content,created_at) values
    ('earlier','alpha','user','Preserved Alpha message',1);";

fn enabled(tree: &Value, key: &str) -> bool {
    node(tree, key).is_some_and(|button| {
        !button
            .get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| {
                states
                    .iter()
                    .any(|state| state.as_str() == Some("disabled"))
            })
    })
}

fn back_from_chat(rt: &mut Runtime<State>) {
    rt.update(|_, tx| tx.focus("chat-fold", true));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::BrowserBack));
    wait_for(rt, |rt| {
        has(rt, "session-alpha") && !has(rt, "library-loading")
    });
}

fn open_alpha(rt: &mut Runtime<State>) {
    select_session(rt, "alpha");
    rt.activate("session-open");
    wait_for(rt, |rt| {
        has(rt, "chat-history-alpha") && !has(rt, "chat-loading")
    });
    assert_eq!(session_name(rt, "chat-title"), "Alpha session");
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Preserved Alpha message")
    );
}

#[test]
fn new_chat_without_a_recipient_opens_characters_and_preserves_the_conversation_and_drafts() {
    let (_root, _db, mut rt) = session_library(ALPHA_HISTORY);
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    executor
        .block_on(runtime.set_draft("alpha", "Unsent reply".into()))
        .unwrap();
    select_session(&mut rt, "alpha");
    rt.activate("session-activate");
    session_receipt(&mut rt);
    replace(&mut rt, "session-title", "Unsaved title");
    rt.activate("session-new-chat");
    wait_for(&mut rt, |rt| {
        has(rt, "card-new") && !has(rt, "library-loading")
    });
    assert!(!has(&rt, "composer"));
    assert!(!has(&rt, "session-title"));
    rt.activate("card-new");
    assert!(has(&rt, "card-editor"));
    rt.key(KeyEvent::from(Key::BrowserBack));
    wait_for(&mut rt, |rt| {
        has(rt, "session-alpha") && !has(rt, "library-loading")
    });
    let tree = rt.accessibility_json();
    assert!(enabled(&tree, "session-new"));
    assert!(
        node(&tree, "session-title")
            .unwrap()
            .to_string()
            .contains("Unsaved title")
    );
    let saved = executor.block_on(runtime.sessions()).unwrap();
    let [alpha] = saved.as_slice() else {
        panic!("New chat without a recipient must not create an empty conversation")
    };
    assert_eq!(alpha.id, "alpha");
    assert_eq!(alpha.title, "Alpha session");
    assert_eq!(
        executor
            .block_on(runtime.active_session())
            .unwrap()
            .unwrap()
            .id,
        "alpha"
    );
    assert_eq!(
        executor.block_on(runtime.draft("alpha")).unwrap(),
        "Unsent reply"
    );
    assert_eq!(
        executor.block_on(runtime.history("alpha")).unwrap()[0].content,
        "Preserved Alpha message"
    );
}

#[test]
fn new_chat_opens_blank_and_back_shows_fresh_and_existing_sessions() {
    let (_root, db, mut rt) =
        session_library_with_recipient(ALPHA_HISTORY, Some(("alpha", "Oriel")));
    open_alpha(&mut rt);
    rt.activate("chat-sessions");
    wait_for(&mut rt, |rt| {
        has(rt, "session-alpha")
            && !has(rt, "library-loading")
            && enabled(&rt.accessibility_json(), "session-new-chat")
    });
    assert!(!has_name(&rt.accessibility_json(), "Fresh session"));
    rt.activate("session-new-chat");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    wait_for(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "chat-empty").is_some()
            && node(&tree, "chat-loading").is_none()
            && enabled(&tree, "composer")
            && executor
                .block_on(runtime.active_session())
                .unwrap()
                .is_some_and(|row| row.id != "alpha")
    });
    let fresh = executor
        .block_on(runtime.active_session())
        .unwrap()
        .unwrap();
    assert!(!fresh.id.is_empty());
    assert_ne!(fresh.id, "alpha");
    let stage = executor
        .block_on(runtime.settings::<CardsSettings>())
        .unwrap();
    let alpha = executor
        .block_on(runtime.session("alpha"))
        .unwrap()
        .unwrap();
    assert_eq!(fresh.metadata["characterId"], alpha.metadata["characterId"]);
    assert_ne!(fresh.metadata["characterId"], stage.active_card_id);
    let tree = rt.accessibility_json();
    let history = node(&tree, &format!("chat-history-{}", fresh.id)).unwrap();
    assert!(has_name(node(history, "chat-empty").unwrap(), "Oriel"));
    assert_eq!(session_name(&rt, "chat-title"), "New chat");
    assert!(!tree.to_string().contains("Preserved Alpha message"));
    assert!(enabled(&tree, "composer"));
    assert!(
        executor
            .block_on(runtime.history(&fresh.id))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        executor.block_on(runtime.history("alpha")).unwrap()[0].content,
        "Preserved Alpha message"
    );
    assert!(
        executor
            .block_on(runtime.draft(&fresh.id))
            .unwrap()
            .is_empty()
    );
    rt.click("composer");
    rt.key(KeyEvent::from(Key::Text("Draft for Oriel".into())));
    wait_for(&mut rt, |_| {
        executor.block_on(runtime.draft(&fresh.id)).unwrap() == "Draft for Oriel"
    });
    assert!(
        executor
            .block_on(runtime.draft("alpha"))
            .unwrap()
            .is_empty()
    );
    assert!(enabled(&rt.accessibility_json(), "send"));
    // No invalidation event: the return visit itself must reload the list.
    db.execute(
        "update sessions set title='Fresh session' where id=?1",
        [&fresh.id],
    )
    .unwrap();
    back_from_chat(&mut rt);
    assert_eq!(session_name(&rt, "session-alpha"), "Alpha session");
    assert_eq!(
        session_name(&rt, &format!("session-{}", fresh.id)),
        "Fresh session"
    );
    assert!(!has(&rt, "composer"));
}

#[test]
fn opening_alpha_and_returning_after_rename_replaces_the_old_title() {
    let (_root, db, mut rt) = session_library(ALPHA_HISTORY);
    open_alpha(&mut rt);
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert_eq!(
        executor
            .block_on(handle(&rt).active_session())
            .unwrap()
            .unwrap()
            .id,
        "alpha"
    );
    db.execute(
        "update sessions set title='Renamed session' where id='alpha'",
        [],
    )
    .unwrap();
    back_from_chat(&mut rt);
    assert_eq!(session_name(&rt, "session-alpha"), "Renamed session");
    assert!(!has_name(&rt.accessibility_json(), "Alpha session"));
    assert!(!has(&rt, "composer"));
}

#[test]
fn cards_and_sessions_reach_records_beyond_the_first_page_without_losing_newer_rows() {
    let temp = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(temp.path()).unwrap()).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = profile.handle();
    let (cards, sessions) = executor.block_on(async {
        runtime.skip_onboarding().await.unwrap();
        let mut cards = Vec::new();
        let mut sessions = Vec::new();
        for number in 0..=200 {
            let name = format!("Character {number:03}");
            cards.push(
                runtime
                    .create_card(&name, json!({"name":name}).to_string())
                    .await
                    .unwrap(),
            );
            sessions.push(
                runtime
                    .create_session(&format!("Conversation {number:03}"))
                    .await
                    .unwrap(),
            );
        }
        (cards, sessions)
    });
    let mut rt = anima_app::test_app_with_runtime("settings", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(DT);
    let oldest = format!("settings-search-result-card-{}", cards[0].id);
    replace(&mut rt, "settings-search", "Character 000");
    assert!(has(&rt, &oldest));
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(DT);
    rt.activate("settings-route-area-card");
    wait_for(&mut rt, |rt| {
        has(rt, "library-load-more") && !has(rt, "library-loading")
    });
    assert!(!has(&rt, &format!("card-{}", cards[0].id)));
    assert!(has(&rt, &format!("card-{}", cards[200].id)));
    rt.activate("back");
    replace(&mut rt, "settings-search", "Character 000");
    assert!(
        has(&rt, &oldest),
        "a library page must not truncate hub search"
    );
    rt.activate(&oldest);
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && has(rt, "library-load-more") && !has(rt, "library-loading")
    });
    assert_eq!(
        node(&rt.accessibility_json(), "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Character 000")
    );
    rt.activate("library-load-more");
    wait_for(&mut rt, |rt| {
        has(rt, &format!("card-{}", cards[0].id)) && !has(rt, "library-load-more")
    });
    for card in &cards {
        assert!(has(&rt, &format!("card-{}", card.id)));
    }
    rt.activate("back");
    rt.activate("settings-route-area-sessions");
    wait_for(&mut rt, |rt| {
        has(rt, "library-load-more") && !has(rt, "library-loading")
    });
    assert!(!has(&rt, &format!("session-{}", sessions[0].id)));
    assert!(has(&rt, &format!("session-{}", sessions[200].id)));
    rt.activate("back");
    rt.activate("settings-route-area-data");
    assert!(
        has(&rt, &format!("data-export-session-{}", sessions[0].id)),
        "a paged library cannot hide an exportable session"
    );
    rt.activate("data-back");
    rt.activate("settings-route-area-sessions");
    wait_for(&mut rt, |rt| {
        has(rt, "library-load-more") && !has(rt, "library-loading")
    });
    rt.activate("library-load-more");
    wait_for(&mut rt, |rt| {
        has(rt, &format!("session-{}", sessions[0].id)) && !has(rt, "library-load-more")
    });
    for session in &sessions {
        assert!(has(&rt, &format!("session-{}", session.id)));
    }
    assert!(rt.duplicate_keys().is_empty());
}
