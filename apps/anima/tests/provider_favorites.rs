// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{ChatProviderSettings, ConsciousnessSettings, SettingsSection};
use anima_runtime::providers::ProviderEdit;
use anima_runtime::settings::{ModelFavoritesSettings, SettingsError};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use rune::{Env, Runtime, rune_json::Value as Node};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

const SIZE: (f32, f32) = (960., 1800.);
const DT: f64 = 1. / 60.;
const SAVE: &str = "provider-favorite-save";
const EMPTY: &str = "No favorite models yet";
const OPENAI: &str = "p-openai";
const ANTHROPIC: &str = "p-anthropic";

fn run<T>(task: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(task)
}

fn node<'a>(tree: &'a Node, key: &str) -> Option<&'a Node> {
    if tree.get("key").and_then(Node::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn model(tree: &Node) -> Option<&str> {
    fn value(tree: &Node) -> Option<&str> {
        tree.get("value")
            .and_then(Node::as_str)
            .or_else(|| tree.get("children")?.as_array()?.iter().find_map(value))
    }
    value(node(tree, "provider-chat-model")?)
}

struct Favorites {
    ui: Runtime<State>,
    db: Connection,
    dir: tempfile::TempDir,
}

impl Favorites {
    fn open(source: impl rusqlite::ToSql, active: (&'static str, &'static str)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(dir.path()).unwrap();
        let profile = Profile::open(paths.clone()).unwrap();
        run(async {
            let handle = profile.handle();
            handle.skip_onboarding().await.unwrap();
            for (id, instance, label) in [
                (OPENAI, "", "Personal"),
                (ANTHROPIC, "", "Home"),
                (ANTHROPIC, "work", "Studio"),
            ] {
                handle
                    .save_provider(ProviderEdit {
                        id: id.into(),
                        instance_id: instance.into(),
                        primary: instance == "work",
                        label: label.into(),
                        enabled: true,
                        ..ProviderEdit::default()
                    })
                    .await
                    .unwrap();
            }
            if !active.0.is_empty() {
                handle
                    .update::<ChatProviderSettings>(move |s| {
                        s.active_provider = active.0.into();
                        s.active_model = active.1.into();
                    })
                    .await
                    .unwrap();
            }
        });
        let db = Connection::open(paths.data.join("airi.sqlite")).unwrap();
        db.execute(
            "INSERT OR REPLACE INTO settings(key,value,updated_at) VALUES (?1,?2,0)",
            params![ModelFavoritesSettings::KEY, source],
        )
        .unwrap();
        Self::show(profile, db, dir)
    }

    fn show(profile: Profile, db: Connection, dir: tempfile::TempDir) -> Self {
        let ui = test_app_with_runtime("providers", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        let mut page = Self { ui, db, dir };
        page.until(|ui| ui.find("provider-use-chat").is_some());
        page
    }

    fn reopen(mut self) -> Self {
        let paths = ProfilePaths::preview(self.dir.path()).unwrap();
        let ownership = std::fs::File::options()
            .read(true)
            .write(true)
            .open(paths.data.join("anima.lock"))
            .unwrap();
        self.ui.request_quit(rune::QuitReason::User);
        self.until(|ui| {
            assert!(ui.find("retry-close").is_none(), "profile shutdown failed");
            if ui.state.runtime_handle().is_some() {
                return false;
            }
            match ownership.try_lock() {
                Ok(()) => true,
                Err(std::fs::TryLockError::WouldBlock) => false,
                Err(std::fs::TryLockError::Error(error)) => panic!("profile lock: {error}"),
            }
        });
        drop(self.ui);
        drop(self.db);
        drop(ownership);
        let profile = Profile::open(paths.clone()).unwrap();
        let db = Connection::open(paths.data.join("airi.sqlite")).unwrap();
        Self::show(profile, db, self.dir)
    }

    fn until(&mut self, ready: impl Fn(&Runtime<State>) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            if ready(&self.ui) {
                return;
            }
            assert!(Instant::now() < deadline, "favorites did not settle");
            std::thread::yield_now();
        }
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

    fn feedback(&mut self, key: &str, role: &str, message: &str) {
        self.until(|ui| ui.find(key).is_some());
        let tree = self.ui.accessibility_json();
        let result = node(&tree, key).unwrap();
        assert_eq!(result.get("role").and_then(Node::as_str), Some(role));
        assert_eq!(result.get("name").and_then(Node::as_str), Some(message));
        if role == "alert" {
            assert!(node(&tree, "provider-status").is_none());
        } else {
            assert!(node(&tree, "provider-error").is_none());
        }
    }

    fn save(&mut self) {
        self.press(SAVE);
        self.feedback("provider-status", "status", "Favorite saved.");
    }

    fn remove(&mut self) {
        self.press("provider-favorite-remove-0");
        self.press("provider-favorite-confirm");
    }

    fn rejected(&mut self) {
        self.feedback(
            "provider-error",
            "alert",
            "Could not update favorites. Refresh and try again.",
        );
        assert!(self.ui.find(SAVE).is_some());
        let tree = self.ui.accessibility_json().to_string();
        assert!(tree.contains("Favorite models"));
        assert!(!tree.contains("sk-LEAKED"));
    }

    fn raw(&self) -> String {
        self.db
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                [ModelFavoritesSettings::KEY],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn stored(&self) -> Value {
        serde_json::from_str(&self.raw()).unwrap()
    }
}

#[test]
fn stored_name_and_pair_give_way_to_one_of_each_tombstone_on_removal() {
    let source = json!({
        "favorites":[{"id":"fav-1", "name":"OpenAI (gpt-4o)", "provider":OPENAI,
            "model":"gpt-4o", "serverWebSearch":true, "options":{"temperature":0.7}}],
        "deletedKeys":["p-openai::gpt-4o"]
    });
    let mut page = Favorites::open(source.to_string(), ("", ""));
    let tree = page.ui.accessibility_json().to_string();
    assert!(tree.contains("Favorite models"));
    assert!(tree.contains("OpenAI (gpt-4o)"));
    assert!(tree.contains("p-openai · gpt-4o"));
    assert!(!tree.contains(EMPTY));
    page.remove();
    page.feedback("provider-status", "status", "Favorite removed.");
    let saved = page.stored();
    assert_eq!(saved["favorites"], json!([]));
    let keys = saved["deletedKeys"].as_array().unwrap();
    for expected in ["p-openai::gpt-4o", "p-openai:gpt-4o"] {
        assert_eq!(keys.iter().filter(|key| *key == expected).count(), 1);
    }
    let tree = page.ui.accessibility_json();
    assert!(tree.to_string().contains(EMPTY));
    assert!(node(&tree, "provider-favorite-remove-0").is_none());
}

#[test]
fn malformed_and_unreadable_favorites_leave_chat_usable_without_offering_a_reset() {
    let malformed = r#"{"favorites":"not-a-list","deletedKeys":42}"#;
    let valid = r#"{"favorites":[],"deletedKeys":[]}"#;
    // A BLOB is a storage read error for the TEXT column, even with valid JSON bytes.
    for source in [
        rusqlite::types::Value::Text(malformed.into()),
        rusqlite::types::Value::Blob(valid.as_bytes().into()),
    ] {
        let mut page = Favorites::open(&source, (OPENAI, "gpt-4o"));
        page.feedback(
            "providers-favorites-error",
            "alert",
            "Could not load favorites. Refresh to try again.",
        );
        let tree = page.ui.accessibility_json();
        assert_eq!(model(&tree), Some("gpt-4o"));
        assert!(node(&tree, "provider-use-chat").is_some());
        assert!(node(&tree, SAVE).is_none());
        assert!(node(&tree, "provider-favorite-remove-0").is_none());
        let text = tree.to_string();
        assert!(text.contains("Favorite models") && !text.contains(EMPTY));
        let raw: rusqlite::types::Value = page
            .db
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                [ModelFavoritesSettings::KEY],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raw, source);
        page.db
            .execute(
                "UPDATE settings SET value=?1 WHERE key=?2",
                [valid, ModelFavoritesSettings::KEY],
            )
            .unwrap();
        page.press("providers-reload");
        page.until(|ui| ui.find(SAVE).is_some());
        let repaired = page.ui.accessibility_json();
        assert!(node(&repaired, "providers-favorites-error").is_none());
        assert!(repaired.to_string().contains(EMPTY));
    }
}

#[test]
fn saving_a_primary_clears_family_tombstones_but_saving_its_sibling_does_not() {
    let family = ["p-anthropic::claude-3", "p-anthropic:claude-3"];
    let primary = ["p-anthropic:work::claude-3", "p-anthropic:work:claude-3"];
    let sibling = ["p-anthropic:*::claude-3", "p-anthropic:*:claude-3"];
    let tombstones = [family, primary, sibling].concat();
    let source = json!({"favorites":[], "deletedKeys":tombstones});
    for (active, expected, retained) in [
        (ANTHROPIC, "p-anthropic:work", sibling.to_vec()),
        ("p-anthropic:*", "p-anthropic:*", [family, primary].concat()),
    ] {
        let mut page = Favorites::open(source.to_string(), (active, "claude-3"));
        page.save();
        let saved = page.stored();
        let [favorite] = saved["favorites"].as_array().unwrap().as_slice() else {
            panic!("expected one favorite");
        };
        assert!(favorite["id"].as_str().is_some_and(|id| !id.is_empty()));
        assert_eq!(favorite["provider"], expected);
        assert_eq!(favorite["model"], "claude-3");
        assert_eq!(favorite["name"], format!("{expected} (claude-3)"));
        assert_eq!(saved["deletedKeys"], json!(retained));
    }
}

#[test]
fn resaving_a_family_favorite_renames_once_and_preserves_its_private_options() {
    for model in ["gpt-4o", "gpt"] {
        let mut row = json!({"id":"fav-1", "name":"Custom name", "provider":OPENAI,
            "model":model, "serverWebSearch":true, "options":{"temperature":0.5}});
        if model == "gpt" {
            row["options"]["apiKey"] = json!("sk-LEAKED");
        }
        let mut page = Favorites::open(json!({"favorites":[row]}).to_string(), (OPENAI, model));
        page.db
            .execute_batch(
                "CREATE TABLE writes(n INTEGER);
                 CREATE TRIGGER count_save AFTER UPDATE ON settings
                 WHEN NEW.key='settings/model-favorites'
                 BEGIN INSERT INTO writes VALUES(1); END;",
            )
            .unwrap();
        assert!(
            !page
                .ui
                .accessibility_json()
                .to_string()
                .contains("sk-LEAKED")
        );
        page.save();
        let writes: i64 = page
            .db
            .query_row("SELECT count(*) FROM writes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(writes, 1);
        let name = format!("p-openai ({model})");
        row["name"] = json!(name);
        assert!(page.stored()["favorites"] == json!([row]));
        let tree = page.ui.accessibility_json().to_string();
        assert!(tree.contains(&name) && !tree.contains("sk-LEAKED"));
        let handle = page.ui.state.runtime_handle().unwrap();
        let projected = run(handle.settings::<ModelFavoritesSettings>()).unwrap();
        assert!(projected.favorites[0]["options"].get("apiKey").is_none());
        assert_eq!(projected.favorites[0]["options"]["temperature"], 0.5);
    }
}

#[test]
fn oversized_option_is_readable_but_save_cannot_round_it() {
    let source = r#"{"favorites":[{"id":"fav-1","provider":"p-openai","model":"gpt","name":"Old","options":{"uid":18446744073709551617}}]}"#;
    let mut page = Favorites::open(source, (OPENAI, "gpt"));
    assert!(page.ui.find("provider-favorite-0").is_some());
    page.press(SAVE);
    page.rejected();
    assert_eq!(page.raw(), source);
    let handle = page.ui.state.runtime_handle().unwrap();
    assert!(matches!(
        run(handle.update::<ModelFavoritesSettings>(|s| s.deleted_keys.push("other::old".into()))),
        Err(SettingsError::Invalid)
    ));
    assert_eq!(page.raw(), source);
    let exact = source.replace("18446744073709551617", "18446744073709551615");
    page.db
        .execute(
            "UPDATE settings SET value=?1 WHERE key=?2",
            [exact.as_str(), ModelFavoritesSettings::KEY],
        )
        .unwrap();
    page.save();
    let saved = page.stored();
    assert_eq!(saved["favorites"][0]["name"], "p-openai (gpt)");
    assert_eq!(saved["favorites"][0]["options"]["uid"], u64::MAX);
}

#[test]
fn denied_save_or_removal_keeps_the_list_and_never_announces_success() {
    for remove in [false, true] {
        let (source, active) = if remove {
            (
                r#"{"favorites":[{"id":"fav-1","provider":"p-openai","model":"gpt","name":"Mine"}]}"#,
                (OPENAI, "gpt"),
            )
        } else {
            (r#"{"favorites":[]}"#, (ANTHROPIC, "claude-3"))
        };
        let mut page = Favorites::open(source, active);
        page.db
            .execute_batch(
                "CREATE TRIGGER reject_write BEFORE UPDATE ON settings
                 WHEN NEW.key='settings/model-favorites'
                 BEGIN SELECT RAISE(ABORT, 'delete failed key sk-LEAKED'); END;",
            )
            .unwrap();
        if remove {
            page.remove();
        } else {
            page.press(SAVE);
        }
        page.rejected();
        assert_eq!(page.raw(), source);
        let tree = page.ui.accessibility_json();
        if remove {
            assert!(tree.to_string().contains("p-openai · gpt"));
            assert!(node(&tree, "provider-favorite-remove-0").is_some());
        } else {
            assert!(tree.to_string().contains(EMPTY));
            assert_eq!(model(&tree), Some("claude-3"));
        }
        page.db.execute_batch("DROP TRIGGER reject_write").unwrap();
        if remove {
            page.remove();
            page.feedback("provider-status", "status", "Favorite removed.");
            assert_eq!(page.stored()["favorites"], json!([]));
        } else {
            page.save();
            assert_eq!(page.stored()["favorites"][0]["model"], "claude-3");
        }
    }
}

#[test]
fn a_family_favorite_stages_the_named_primary_until_use_for_chat() {
    let source = json!({"favorites":[{"id":"fav-1", "name":"Anthropic (claude-3)",
        "provider":ANTHROPIC, "model":"claude-3"}]});
    let mut page = Favorites::open(source.to_string(), ("", ""));
    let handle = page.ui.state.runtime_handle().unwrap();
    let before = run(handle.saved_settings::<ChatProviderSettings>()).unwrap();
    let mirror = run(handle.saved_settings::<ConsciousnessSettings>()).unwrap();
    page.press("provider-favorite-0");
    let tree = page.ui.accessibility_json();
    assert_eq!(model(&tree), Some("claude-3"));
    assert!(tree.to_string().contains("Selected account: Studio"));
    assert!(node(&tree, "provider-status").is_none());
    assert_eq!(
        run(handle.saved_settings::<ChatProviderSettings>()).unwrap(),
        before
    );
    assert_eq!(
        run(handle.saved_settings::<ConsciousnessSettings>()).unwrap(),
        mirror
    );
    page.press("provider-use-chat");
    page.feedback("provider-status", "status", "Chat provider saved.");
    let chat = run(handle.settings::<ChatProviderSettings>()).unwrap();
    let saved = run(handle.settings::<ConsciousnessSettings>()).unwrap();
    assert_eq!(chat.active_provider, "p-anthropic:work");
    assert_eq!(chat.active_model, "claude-3");
    assert_eq!(saved.active_provider, chat.active_provider);
    assert_eq!(saved.active_model, chat.active_model);
    assert!(
        page.ui
            .accessibility_json()
            .to_string()
            .contains("Selected account: Studio")
    );
    assert_eq!(page.stored(), source);
}

#[test]
fn removing_one_favorite_keeps_the_other_named_after_quit_and_reopen() {
    let a = json!({"id":"fav-a", "name":"OpenAI (gpt-4o)", "provider":OPENAI, "model":"gpt-4o"});
    let b = json!({"id":"fav-b", "name":"Anthropic (claude-3)", "provider":ANTHROPIC, "model":"claude-3"});
    let mut page = Favorites::open(json!({"favorites":[a,b]}).to_string(), ("", ""));
    page.remove();
    page.feedback("provider-status", "status", "Favorite removed.");
    let surviving = |page: &Favorites| {
        let saved = page.stored();
        assert_eq!(saved["favorites"], json!([b]));
        assert!(
            saved["deletedKeys"]
                .as_array()
                .unwrap()
                .contains(&json!("p-openai::gpt-4o"))
        );
        let tree = page.ui.accessibility_json().to_string();
        assert!(tree.contains("Anthropic (claude-3)") && tree.contains("p-anthropic · claude-3"));
        assert!(!tree.contains("OpenAI (gpt-4o)") && !tree.contains("p-openai · gpt-4o"));
    };
    surviving(&page);
    surviving(&page.reopen());
}

#[test]
fn saving_again_after_quit_and_reopen_reuses_the_same_record() {
    let mut page = Favorites::open(r#"{"favorites":[]}"#, (OPENAI, "gpt-4o"));
    page.save();
    let saved = page.stored();
    assert_eq!(saved["favorites"].as_array().unwrap().len(), 1);
    assert_eq!(saved["favorites"][0]["provider"], "p-openai:*");
    assert_eq!(saved["favorites"][0]["model"], "gpt-4o");
    let mut page = page.reopen();
    assert!(page.ui.find("provider-favorite-0").is_some());
    page.save();
    assert_eq!(page.stored(), saved);
}

#[test]
fn held_favorite_actions_cannot_choose_or_remove_a_replacement_in_the_same_slot() {
    let source = json!({"favorites":[{"id":"fav-1", "name":"Custom",
        "provider":OPENAI, "model":"gpt-4o"}]});
    let mut page = Favorites::open(source.to_string(), (ANTHROPIC, "claude-3"));
    let handle = page.ui.state.runtime_handle().unwrap();
    for (key, next) in [
        ("provider-favorite-0", "gpt-4x"),
        ("provider-favorite-remove-0", "gpt-4y"),
    ] {
        page.ui.update(|_, tx| {
            tx.instant();
            tx.scroll_into_view(key);
        });
        page.ui.frame(DT);
        let (x, y) = page.ui.find(key).unwrap();
        page.ui.pointer_down(x, y);
        page.ui.frame(DT);
        assert!(page.ui.pressing());
        run(handle.update::<ModelFavoritesSettings>(move |s| {
            s.favorites[0]["model"] = json!(next);
        }))
        .unwrap();
        page.until(|ui| ui.accessibility_json().to_string().contains(next));
        assert_eq!(page.ui.find(key), Some((x, y)));
        page.ui.pointer_up(x, y);
        page.ui.frame(DT);
        let tree = page.ui.accessibility_json();
        assert_eq!(model(&tree), Some("claude-3"));
        assert!(node(&tree, "provider-favorite-confirm").is_none());
        assert_eq!(page.stored()["favorites"][0]["model"], next);
    }
    page.press("provider-favorite-0");
    assert_eq!(model(&page.ui.accessibility_json()), Some("gpt-4y"));
    page.press("provider-favorite-remove-0");
    assert!(page.ui.find("provider-favorite-confirm").is_some());
}
