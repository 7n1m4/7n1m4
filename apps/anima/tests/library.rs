// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::State;
use anima_core::settings::CardsSettings;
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
    wait_for(&mut rt, |rt| {
        !has(rt, "library-loading") && !has(rt, "library-working")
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
    rt.activate("card-export");
    let destination = FileHandle::from_bytes("export.json", Vec::new());
    rt.resolve_file_dialog_handle(Some(destination.clone()))
        .unwrap();
    wait_for(&mut rt, |rt| {
        !has(rt, "library-working") && has(rt, "library-status")
    });
    let exported: serde_json::Value =
        serde_json::from_slice(&destination.read_bytes().unwrap()).unwrap();
    assert_eq!(exported, original);
    rt.activate("card-close");
    rt.activate("library-import-file");
    rt.resolve_file_dialog_handle(None).unwrap();
    rt.frame(DT);
    let executor = tokio::runtime::Runtime::new().unwrap();
    assert_eq!(executor.block_on(handle(&rt).cards()).unwrap().len(), 1);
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
fn cards_and_sessions_reach_records_beyond_the_first_page_without_losing_newer_rows() {
    let temp = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(temp.path()).unwrap()).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = profile.handle();
    let (cards, sessions) = executor.block_on(async {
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
    let mut rt = anima_app::test_app_with_runtime("cards", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, |rt| {
        has(rt, "library-load-more") && !has(rt, "library-loading")
    });
    assert!(!has(&rt, &format!("card-{}", cards[0].id)));
    assert!(has(&rt, &format!("card-{}", cards[200].id)));
    rt.activate("library-load-more");
    wait_for(&mut rt, |rt| {
        has(rt, &format!("card-{}", cards[0].id)) && !has(rt, "library-load-more")
    });
    for card in &cards {
        assert!(has(&rt, &format!("card-{}", card.id)));
    }
    rt.update(|s, _| s.navigate(anima_app::Screen::Sessions));
    wait_for(&mut rt, |rt| {
        has(rt, "library-load-more") && !has(rt, "library-loading")
    });
    assert!(!has(&rt, &format!("session-{}", sessions[0].id)));
    assert!(has(&rt, &format!("session-{}", sessions[200].id)));
    rt.activate("library-load-more");
    wait_for(&mut rt, |rt| {
        has(rt, &format!("session-{}", sessions[0].id)) && !has(rt, "library-load-more")
    });
    for session in &sessions {
        assert!(has(&rt, &format!("session-{}", session.id)));
    }
    assert!(rt.duplicate_keys().is_empty());
}
