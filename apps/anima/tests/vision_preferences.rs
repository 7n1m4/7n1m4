// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{SettingsSection, VisionSettings};
use anima_runtime::providers::ProviderEdit;
use anima_runtime::{ProfilePaths, Runtime as Profile};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rusqlite::Connection;
use serde_json::{Value as Json, json};

const SIZE: (f32, f32) = (900., 1200.);
const DT: f64 = 1. / 60.;
const FIELD: &str = "vision-temperature";
const PRIVATE: &str = "private-vision-option";
const NUMBER_ERROR: &str = "Advanced options temperature must be a number.";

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

fn number_errors(tree: &Value) -> usize {
    let here = tree.get("name").and_then(Value::as_str) == Some(NUMBER_ERROR)
        && tree.get("role").and_then(Value::as_str) == Some("alert");
    usize::from(here)
        + tree
            .get("children")
            .and_then(Value::as_array)
            .map_or(0, |children| children.iter().map(number_errors).sum())
}

struct Editor {
    ui: Runtime<State>,
    db: Connection,
    workers: tokio::runtime::Runtime,
    _root: tempfile::TempDir,
}

impl Editor {
    fn new(row: &Json) -> Self {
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
            [VisionSettings::KEY, &row.to_string()],
        )
        .unwrap();
        db.execute_batch(
            "create table vision_writes (n integer);
             create trigger update_vision after update on settings when new.key = 'settings/vision'
             begin insert into vision_writes values (1); end;
             create trigger insert_vision after insert on settings when new.key = 'settings/vision'
             begin insert into vision_writes values (1); end;",
        )
        .unwrap();
        let mut ui = test_app_with_runtime("settings", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        ui.frame(0.);
        Self {
            ui,
            db,
            workers,
            _root: root,
        }
    }

    fn primary(&self, instance: &str) {
        let handle = self.ui.state.runtime_handle().unwrap();
        self.workers
            .block_on(handle.save_provider(ProviderEdit {
                id: "openai".into(),
                instance_id: instance.into(),
                enabled: true,
                primary: true,
                ..Default::default()
            }))
            .unwrap();
    }

    fn persisted(&self, writes: i64, expected: &Json) {
        let (actual, raw): (i64, String) = self
            .db
            .query_row(
                "select (select count(*) from vision_writes), value from settings where key = ?1",
                [VisionSettings::KEY],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(actual, writes);
        assert_eq!(&serde_json::from_str::<Json>(&raw).unwrap(), expected);
    }

    fn press(&mut self, key: &str) {
        self.ui.update(|_, tx| tx.scroll_into_view(key));
        self.ui.frame(DT);
        self.ui.click(key);
        self.ui.frame(DT);
    }

    fn wait_for(&mut self, key: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            let tree = self.ui.accessibility_json();
            if node(&tree, key).is_some() {
                assert!(!tree.to_string().contains(PRIVATE));
                return tree;
            }
            assert!(Instant::now() < deadline, "Vision did not present {key}");
            std::thread::yield_now();
        }
    }

    fn open(&mut self) -> Value {
        self.press("settings-route-vision");
        self.wait_for(FIELD)
    }

    fn replace(&mut self, text: &str) {
        self.replace_field(FIELD, text);
    }

    fn replace_field(&mut self, key: &str, text: &str) {
        self.ui.update(|_, tx| {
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
        self.ui.paste(text);
        self.ui.frame(DT);
        let tree = self.ui.accessibility_json();
        assert_eq!(value(node(&tree, key).unwrap()), Some(text));
        assert_eq!(number_errors(&tree), 0, "editing must clear prior feedback");
    }
}

#[test]
fn vision_provider_model_and_context_window_save_without_a_temperature_edit() {
    let row = json!({
        "activeProvider": "openai", "activeModel": "image",
        "activeAdvanced": {"temperature": 0.2, "token": PRIVATE}
    });
    let mut app = Editor::new(&row);
    let tree = app.open();
    assert_eq!(
        value(node(&tree, "vision-provider").unwrap()),
        Some("openai")
    );
    assert_eq!(value(node(&tree, "vision-model").unwrap()), Some("image"));
    assert_eq!(
        value(node(&tree, "vision-context-window").unwrap()),
        Some("1")
    );
    app.replace_field("vision-provider", "openai:work");
    app.replace_field("vision-model", "vision-v2");
    app.replace_field("vision-context-window", "3");
    app.press("vision-save");
    app.wait_for("vision-saved");
    let (writes, saved): (i64, Json) = app
        .db
        .query_row(
            "select (select count(*) from vision_writes), value from settings where key = ?1",
            [VisionSettings::KEY],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map(|(writes, raw): (i64, String)| (writes, serde_json::from_str(&raw).unwrap()))
        .unwrap();
    assert_eq!(writes, 1);
    assert_eq!(saved["activeProvider"], json!("openai:work"));
    assert_eq!(saved["activeModel"], json!("vision-v2"));
    assert_eq!(saved["contextWindow"], json!(3));
    assert_eq!(saved["activeAdvanced"]["temperature"], json!(0.2));
    assert_eq!(saved["activeAdvanced"]["token"], json!(PRIVATE));
}

#[test]
fn invalid_advanced_temperature_blocks_save_until_corrected_without_option_loss() {
    let mut row = json!({
        "activeAdvanced": {
            "temperature": "warm", "detail": "high", "topP": 0.9, "maxTokens": 128,
            "apiKey": PRIVATE, "extension": [{"token": PRIVATE, "keep": 42}]
        },
        "promptShim": PRIVATE, "future": {"opaque": PRIVATE}
    });
    let mut app = Editor::new(&row);
    let tree = app.open();
    assert!(!tree.to_string().contains("warm"));
    assert!(node(&tree, "vision-repair").is_some());
    assert_eq!(value(node(&tree, FIELD).unwrap()).unwrap_or_default(), "");

    // Saving the untouched, masked legacy value must not turn it into a reset.
    app.press("vision-save");
    let tree = app.wait_for("vision-temperature-error");
    assert_eq!(number_errors(&tree), 1);
    assert!(!tree.to_string().contains("warm"));
    app.persisted(0, &row);
    for invalid in ["warm", "0.\n7", "NaN", "1e999"] {
        app.replace(invalid);
        app.press("vision-save");
        let tree = app.wait_for("vision-temperature-error");
        assert_eq!(number_errors(&tree), 1);
        app.persisted(0, &row);
    }
    app.replace("0.7");
    app.press("vision-save");
    let tree = app.wait_for("vision-saved");
    assert_eq!(number_errors(&tree), 0);
    row["activeAdvanced"]["temperature"] = json!(0.7);
    app.persisted(1, &row);
    app.press("settings-back");
    let reopened = app.open();
    assert_eq!(value(node(&reopened, FIELD).unwrap()), Some("0.7"));
}

#[test]
fn changed_vision_account_cannot_inherit_an_open_temperature_draft() {
    let row = json!({
        "activeProvider": "openai", "activeModel": "image",
        "activeAdvanced": {"temperature": 0.2, "token": PRIVATE}
    });
    let mut app = Editor::new(&row);
    app.primary("work");
    app.open();
    app.replace("0.7");
    app.primary("home");
    let stale = app.wait_for("vision-stale");
    assert_eq!(value(node(&stale, FIELD).unwrap()), Some("0.7"));
    app.press("vision-save");
    app.press("vision-reload");
    let fresh = app.wait_for(FIELD);
    assert_eq!(value(node(&fresh, FIELD).unwrap()), Some("0.2"));
    app.persisted(0, &row);
}
