// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::State;
use anima_core::settings::{CardsSettings, OnboardingSettings, SettingsSection};
use anima_runtime::{ProfilePaths, Runtime as Profile, RuntimeHandle};
use rune::rune_json::Value;
use rune::{Env, FileHandle, FileHandleProvider, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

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

fn wait_for(rt: &mut Runtime<State>, predicate: impl Fn(&Runtime<State>) -> bool) {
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

#[test]
fn create_edit_and_refresh_preserve_unknown_document_and_later_greetings() {
    let mut rt = start("cards");
    rt.activate("card-new");
    replace(&mut rt, "card-name", "Aria");
    let original = json!({"spec":"chara_card_v2", "data":{"name":"Aria", "description":"before", "greetings":["first", "second", "third"], "extensions":{"vendor":{"nested":{"keep":["exact",3]}}}}, "unknownTopLevelKey":{"keep":true}});
    replace(&mut rt, "card-document", &original.to_string());
    rt.activate("card-save");
    wait_for(&mut rt, |rt| {
        has(rt, "card-detail") && !has(rt, "library-working")
    });
    let executor = tokio::runtime::Runtime::new().unwrap();
    let created_id = executor.block_on(handle(&rt).cards()).unwrap()[0]
        .id
        .clone();
    replace(&mut rt, "card-greeting", "new first");
    replace(&mut rt, "card-description", "after");
    replace(&mut rt, "card-name", "Iris");
    rt.activate("card-save");
    wait_for(&mut rt, |rt| {
        has(rt, "library-status") && !has(rt, "library-working")
    });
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
    let saved: serde_json::Value = serde_json::from_str(&edited.document).unwrap();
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
}

#[test]
fn generation_edits_preserve_raw_changes_and_reject_invalid_drafts_before_saving() {
    let mut rt = start("cards");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = handle(&rt);
    let mut document = json!({
        "spec": "chara_card_v3", "data": {"name": "Aria", "extensions": {"airi": {
            "generation": {
                "enabled": true, "provider": "saved",
                "known": {"maxTokens": 256, "temperature": 0.3, "topP": 0.9,
                    "contextWidth": 4096, "allowedTools": [], "vendor": "retain"},
                "compaction": {"strategy": "winnow", "minKeepTurns": 2}
            }
        }}}
    });
    rt.activate("card-new");
    replace(&mut rt, "card-name", "Aria");
    replace(&mut rt, "card-document", &document.to_string());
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
    document["data"]["extensions"]["airi"]["generation"]["known"]["topP"] = json!(0.7);
    replace(&mut rt, "card-document", &document.to_string());
    replace(&mut rt, "card-max-tokens", "512");
    replace(&mut rt, "card-temperature", "NaN");
    replace(&mut rt, "card-context-width", "");
    rt.activate("card-save");
    assert!(has(&rt, "library-error"));
    assert!(!has(&rt, "library-status"));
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
    let generation = &mut document["data"]["extensions"]["airi"]["generation"];
    generation["known"]["maxTokens"] = json!(512);
    generation["known"]["temperature"] = json!(0.5);
    generation["known"]
        .as_object_mut()
        .unwrap()
        .remove("contextWidth");
    generation["compaction"]["strategy"] = json!("prune");
    let edited = executor.block_on(runtime.card(&saved.id)).unwrap().unwrap();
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

    for bytes in [Vec::new(), library_png("{private-broken-card")] {
        rt.activate("library-import-file");
        rt.resolve_file_dialog_handle(Some(FileHandle::from_bytes("card.PnG", bytes)))
            .unwrap();
        wait_for(&mut rt, |rt| {
            has(rt, "library-error") && !has(rt, "library-working")
        });
        let tree = rt.accessibility_json();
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
    let reopened = reopen_after_quit(&mut rt, &paths);
    assert_eq!(
        executor
            .block_on(reopened.handle().export_card(&id))
            .unwrap(),
        expected
    );
    executor.block_on(reopened.shutdown()).unwrap();
}

fn reopen_after_quit(rt: &mut Runtime<State>, paths: &ProfilePaths) -> Profile {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(DT);
        if let Ok(profile) = Profile::open(paths.clone()) {
            return profile;
        }
        assert!(
            Instant::now() < deadline,
            "quit did not release the profile"
        );
        std::thread::yield_now();
    }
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
    let mut draft = original.clone();
    draft["privateEdit"] = json!("still drafting");
    draft["extensions"]["airi"]["outfits"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"draft-only", "defaultEnabled":true}));
    replace(&mut rt, "card-document", &draft.to_string());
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
    let persisted = executor.block_on(runtime.card(&card.id)).unwrap().unwrap();
    let persisted: serde_json::Value = serde_json::from_str(&persisted.document).unwrap();
    assert_eq!(persisted["privateEdit"], "still drafting");
    assert_eq!(
        persisted.pointer("/extensions/airi/outfits/1/defaultEnabled"),
        Some(&json!(true))
    );
    assert_eq!(
        persisted.pointer("/extensions/airi/outfits/2"),
        Some(&json!({"id":"draft-only", "defaultEnabled":false}))
    );
    draft["extensions"]["airi"]["outfits"] = json!([{"id":"a"}, "unreadable", {"id":"b"}]);
    replace(&mut rt, "card-document", &draft.to_string());
    rt.activate("card-outfit-2");
    assert!(has(&rt, "library-error"));
    let unchanged = executor.block_on(runtime.card(&card.id)).unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&unchanged.document).unwrap(),
        persisted
    );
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
    rt.update(|s, _| s.navigate(anima_app::Screen::About));
    rt.request_quit(rune::QuitReason::User);
    rt.frame(DT);
    assert!(
        rt.state.runtime_handle().is_some(),
        "quit abandoned an accepted file read"
    );
    release.send(()).unwrap();
    let reopened = reopen_after_quit(&mut rt, &paths);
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
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert!(executor.block_on(handle(&rt).cards()).unwrap().is_empty());
    assert!(!has(&rt, "library-status"));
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
        has(&rt, &format!("data-export-{}", sessions[0].id)),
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
