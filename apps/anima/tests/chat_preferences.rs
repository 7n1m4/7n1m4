// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{ChatSendMode, ChatSettings, ChatSuggestMode, SettingsSection};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use rune::{Env, Key, KeyEvent, Mods, Runtime, rune_json::Value};
use rusqlite::Connection;
use serde_json::{Value as Json, json};

const SIZE: (f32, f32) = (900., 1200.);
const DT: f64 = 1. / 60.;
const ROUTE: &str = "settings-route-chat-preferences";
const FIELD: &str = "chat-stream-idle-timeout-ms";
const INVALID: &str = "Chat settings contain invalid values. Check each field and try again.";

fn values(send: &str, suggest: &str, timeout: u64) -> Json {
    json!({
        "sendMode": send, "suggestMode": suggest,
        "streamIdleTimeoutMs": timeout, "futureKey": "keep-me"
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

fn flag(tree: &Value, key: &str, state: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(state)))
}

fn value(tree: &Value) -> Option<&str> {
    tree.get("value")
        .and_then(Value::as_str)
        .or_else(|| tree.get("children")?.as_array()?.iter().find_map(value))
}

fn timeout(tree: &Value) -> Option<&str> {
    value(node(tree, FIELD)?)
}

fn errors(tree: &Value) -> usize {
    usize::from(tree.get("name").and_then(Value::as_str) == Some(INVALID))
        + tree
            .get("children")
            .and_then(Value::as_array)
            .map_or(0, |children| children.iter().map(errors).sum())
}

fn displayed(tree: &Value, send: &str, suggest: &str, limit: &str) {
    for (prefix, modes, selected) in [
        ("send", &["enter", "ctrl-enter", "double-enter"][..], send),
        (
            "suggest",
            &["enter", "ctrl-enter", "double-enter", "disabled"][..],
            suggest,
        ),
    ] {
        for &mode in modes {
            let key = format!("chat-{prefix}-{mode}");
            assert_eq!(flag(tree, &key, "selected"), mode == selected, "{key}");
        }
    }
    assert_eq!(timeout(tree), Some(limit));
    assert_eq!(errors(tree), 0);
}

fn start(profile: Profile) -> Runtime<State> {
    let mut ui = test_app_with_runtime("settings", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.);
    ui
}

struct Chat {
    ui: Runtime<State>,
    workers: tokio::runtime::Runtime,
    paths: ProfilePaths,
    _root: tempfile::TempDir,
}

impl Chat {
    fn new() -> Self {
        Self::seed(&values("enter", "double-enter", 600_000).to_string())
    }

    fn seed(raw: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let workers = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let profile = workers.block_on(async { Profile::open(paths.clone()).unwrap() });
        workers
            .block_on(profile.handle().skip_onboarding())
            .unwrap();
        let db = Connection::open(paths.data.join("airi.sqlite")).unwrap();
        db.execute(
            "insert or replace into settings (key, value, updated_at) values (?1, ?2, 0)",
            [ChatSettings::KEY, raw],
        )
        .unwrap();
        db.execute_batch(
            "create table chat_writes (n integer);
             create trigger update_chat after update on settings when new.key = 'settings/chat'
             begin insert into chat_writes values (1); end;
             create trigger insert_chat after insert on settings when new.key = 'settings/chat'
             begin insert into chat_writes values (1); end;",
        )
        .unwrap();
        Self {
            ui: start(profile),
            workers,
            paths,
            _root: root,
        }
    }

    fn raw(&self, writes: i64) -> String {
        let db = Connection::open(self.paths.data.join("airi.sqlite")).unwrap();
        let (actual, raw): (i64, String) = db
            .query_row(
                "select (select count(*) from chat_writes), value from settings where key = ?1",
                [ChatSettings::KEY],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(actual, writes, "chat write count");
        raw
    }

    fn persisted(&self, writes: i64, expected: Json) {
        assert_eq!(
            serde_json::from_str::<Json>(&self.raw(writes)).unwrap(),
            expected
        );
    }

    fn update(&self, change: impl FnOnce(&mut ChatSettings) + Send + 'static) {
        let handle = self.ui.state.runtime_handle().unwrap();
        self.workers
            .block_on(handle.update::<ChatSettings>(change))
            .unwrap();
    }

    fn unseen_change(&self, other: &Json) {
        Connection::open(self.paths.data.join("airi.sqlite"))
            .unwrap()
            .execute(
                "update settings set value = ?1 where key = ?2",
                [other.to_string().as_str(), ChatSettings::KEY],
            )
            .unwrap();
    }

    fn press(&mut self, key: &str) {
        self.ui.update(|_, tx| tx.scroll_into_view(key));
        self.ui.frame(DT);
        self.ui.click(key);
        self.ui.frame(DT);
    }

    fn until(&mut self, condition: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            let tree = self.ui.accessibility_json();
            if condition(&tree) {
                assert!(!tree.to_string().contains("keep-me"));
                return tree;
            }
            assert!(Instant::now() < deadline, "chat preference did not settle");
            std::thread::yield_now();
        }
    }

    fn wait_for(&mut self, key: &str) -> Value {
        self.until(|tree| node(tree, key).is_some())
    }

    fn open(&mut self) -> Value {
        self.press(ROUTE);
        self.wait_for(FIELD)
    }

    fn replace(&mut self, text: &str) -> Value {
        self.ui.update(|_, tx| {
            tx.scroll_into_view(FIELD);
            tx.focus(FIELD, true);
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
        let tree = self.ui.accessibility_json();
        assert_eq!(timeout(&tree), Some(text));
        tree
    }

    fn save(&mut self) -> Value {
        assert!(!flag(
            &self.ui.accessibility_json(),
            "chat-save",
            "disabled"
        ));
        self.press("chat-save");
        self.wait_for("chat-saved")
    }

    fn restart(&mut self) {
        // The handle goes away before shutdown releases profile ownership.
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .open(self.paths.data.join("anima.lock"))
            .unwrap();
        self.ui.request_quit(rune::QuitReason::User);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            assert!(self.ui.find("retry-close").is_none(), "shutdown failed");
            if self.ui.state.runtime_handle().is_none() {
                match lock.try_lock() {
                    Ok(()) => break,
                    Err(std::fs::TryLockError::WouldBlock) => {}
                    Err(std::fs::TryLockError::Error(error)) => panic!("profile lock: {error}"),
                }
            }
            assert!(Instant::now() < deadline, "chat profile still in use");
            std::thread::yield_now();
        }
        drop(lock);
        let profile = self
            .workers
            .block_on(async { Profile::open(self.paths.clone()).unwrap() });
        self.ui = start(profile);
    }
}

#[test]
fn both_shortcuts_and_timeout_commit_once_and_survive_restart() {
    let mut app = Chat::new();
    displayed(&app.open(), "enter", "double-enter", "600000");
    app.press("chat-send-ctrl-enter");
    app.press("chat-suggest-disabled");
    displayed(&app.replace("120000"), "ctrl-enter", "disabled", "120000");
    app.persisted(0, values("enter", "double-enter", 600_000));
    displayed(&app.save(), "ctrl-enter", "disabled", "120000");
    app.persisted(1, values("ctrl-enter", "disabled", 120_000));
    app.restart();
    displayed(&app.open(), "ctrl-enter", "disabled", "120000");
    app.persisted(1, values("ctrl-enter", "disabled", 120_000));
}

#[test]
fn timeout_edited_first_survives_a_later_send_change() {
    let mut app = Chat::new();
    app.open();
    app.replace("120000");
    app.press("chat-send-ctrl-enter");
    displayed(&app.save(), "ctrl-enter", "double-enter", "120000");
    app.persisted(1, values("ctrl-enter", "double-enter", 120_000));
}

#[test]
fn typed_update_refreshes_all_three_fields_without_an_editor_write() {
    let mut app = Chat::new();
    displayed(&app.open(), "enter", "double-enter", "600000");
    app.update(|chat| {
        chat.send_mode = ChatSendMode::DoubleEnter;
        chat.suggest_mode = ChatSuggestMode::Enter;
        chat.stream_idle_timeout_ms = 42_000;
    });
    let tree = app.until(|tree| timeout(tree) == Some("42000"));
    displayed(&tree, "double-enter", "enter", "42000");
    let hint = node(&tree, "chat-shortcut-hint")
        .unwrap()
        .get("name")
        .unwrap();
    assert!(hint.as_str().unwrap().contains("Use the Send button"));
    app.persisted(1, values("double-enter", "enter", 42_000));
}

#[test]
fn legacy_integer_timeout_projects_ten_minutes_until_explicit_save() {
    let legacy = values("enter", "double-enter", 30_000);
    let mut app = Chat::seed(&legacy.to_string());
    displayed(&app.open(), "enter", "double-enter", "600000");
    app.persisted(0, legacy);
    displayed(&app.save(), "enter", "double-enter", "600000");
    app.persisted(1, values("enter", "double-enter", 600_000));
}

fn blocked(raw: &str) -> Value {
    let mut app = Chat::seed(raw);
    app.press(ROUTE);
    let tree = app.wait_for("chat-load-error");
    let error = node(&tree, "chat-load-error").unwrap();
    assert_eq!(error.get("name").and_then(Value::as_str), Some(INVALID));
    assert_eq!(error.get("role").and_then(Value::as_str), Some("alert"));
    assert_eq!(errors(&tree), 1);
    assert!(
        node(&tree, FIELD).is_none(),
        "do not present editable defaults"
    );
    assert!(flag(&tree, "chat-save", "disabled"));
    app.press("chat-save");
    assert_eq!(app.raw(0), raw);
    tree
}

#[test]
fn malformed_persisted_shortcuts_and_timeouts_block_save_with_one_fixed_alert() {
    for (key, bad) in [
        ("sendMode", json!("shift-enter")),
        ("sendMode", json!(1)),
        ("suggestMode", json!("space")),
        ("suggestMode", json!(["enter"])),
        ("streamIdleTimeoutMs", json!(1.5)),
        ("streamIdleTimeoutMs", json!(-1)),
        ("streamIdleTimeoutMs", json!("soon")),
        ("streamIdleTimeoutMs", json!(30000.0)),
    ] {
        let mut row = values("enter", "double-enter", 600_000);
        row[key] = bad;
        blocked(&row.to_string());
    }
}

#[test]
fn unsupported_shortcut_and_out_of_range_integer_are_never_echoed() {
    let tree = blocked(r#"{"sendMode":"shift-enter","streamIdleTimeoutMs":18446744073709551616}"#);
    let error = node(&tree, "chat-load-error").unwrap().to_string();
    assert!(!error.to_lowercase().contains("shift"));
    let visible = tree.to_string();
    assert!(!visible.contains("shift-enter"));
    assert!(!visible.contains("18446744073709551616"));
}

#[test]
fn invalid_timeout_pastes_cannot_be_coerced_into_a_save() {
    let mut app = Chat::new();
    app.open();
    app.press("chat-suggest-ctrl-enter");
    for bad in ["-1", "1.5", "1\n2", " +1", "1e3", "18446744073709551616"] {
        let tree = app.replace(bad);
        assert!(node(&tree, "chat-timeout-error").is_some());
        assert!(flag(&tree, "chat-save", "disabled"));
        app.press("chat-save");
        app.persisted(0, values("enter", "double-enter", 600_000));
    }
    assert!(node(&app.replace("0"), "chat-timeout-error").is_none());
    displayed(&app.save(), "enter", "ctrl-enter", "0");
    app.persisted(1, values("enter", "ctrl-enter", 0));
    app.replace("30000");
    displayed(&app.save(), "enter", "ctrl-enter", "600000");
    app.persisted(2, values("enter", "ctrl-enter", 600_000));
}

#[test]
fn external_edits_rebase_untouched_choices_but_cannot_overwrite_a_pending_timeout() {
    let mut app = Chat::new();
    app.open();
    app.replace("120000");
    app.update(|chat| chat.suggest_mode = ChatSuggestMode::Disabled);
    let tree = app.until(|tree| flag(tree, "chat-suggest-disabled", "selected"));
    displayed(&tree, "enter", "disabled", "120000");
    app.update(|chat| chat.stream_idle_timeout_ms = 42_000);
    let conflict = app.wait_for("chat-stale");
    assert_eq!(timeout(&conflict), Some("120000"));
    assert!(flag(&conflict, "chat-save", "disabled"));
    app.press("chat-save");
    app.press("chat-reload");
    displayed(&app.wait_for(FIELD), "enter", "disabled", "42000");
    app.persisted(2, values("enter", "disabled", 42_000));
}

#[test]
fn unseen_conflict_rejects_the_whole_submission_until_explicit_discard() {
    let mut app = Chat::new();
    app.open();
    app.press("chat-send-ctrl-enter");
    app.replace("120000");
    // Simulate a change the editor has not yet received. Save must recheck the
    // original, not just trust that no invalidation has been presented.
    let other = values("enter", "double-enter", 42_000);
    app.unseen_change(&other);
    app.press("chat-save");
    let stale = app.wait_for("chat-stale");
    assert_eq!(timeout(&stale), Some("120000"));
    assert!(flag(&stale, "chat-send-ctrl-enter", "selected"));
    app.press("settings-back");
    app.press(ROUTE);
    let retained = app.wait_for("chat-stale");
    assert_eq!(timeout(&retained), Some("120000"));
    app.press("chat-reload");
    displayed(&app.wait_for(FIELD), "enter", "double-enter", "42000");
    app.persisted(1, other);
}

#[test]
fn invalid_refresh_after_rejection_permits_discard_without_repairing_storage() {
    let mut app = Chat::new();
    app.open();
    app.replace("120000");
    let damaged = values("private-invalid-shortcut", "double-enter", 42_000);
    app.unseen_change(&damaged);
    app.press("chat-save");
    let invalid = app.wait_for("chat-load-error");
    assert_eq!(errors(&invalid), 1);
    assert!(!invalid.to_string().contains("private-invalid-shortcut"));
    assert_eq!(timeout(&invalid), Some("120000"));
    assert!(flag(&invalid, "chat-save", "disabled"));
    app.press("settings-back");
    app.press(ROUTE);
    let retained = app.wait_for("chat-reload");
    assert_eq!(timeout(&retained), Some("120000"));
    app.press("chat-reload");
    let discarded = app.wait_for("chat-load-error");
    assert!(node(&discarded, FIELD).is_none());
    assert!(node(&discarded, "chat-reload").is_none());
    app.persisted(1, damaged);
    let repaired = values("ctrl-enter", "disabled", 42_000);
    app.unseen_change(&repaired);
    app.press("chat-retry");
    displayed(&app.wait_for(FIELD), "ctrl-enter", "disabled", "42000");
    app.persisted(2, repaired);
}
