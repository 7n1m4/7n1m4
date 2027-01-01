// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::net::TcpListener;
use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{FactorioSettings, SettingsSection};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use rune::{Env, Key, KeyEvent, Mods, Runtime, rune_json::Value};
use rusqlite::Connection;
use serde_json::{Value as Json, json};

const SIZE: (f32, f32) = (900., 1200.);
const DT: f64 = 1. / 60.;
const ROUTE: &str = "settings-route-factorio";
const ADDRESS: &str = "factorio-server-address";
const PORT: &str = "factorio-server-port";
const INVALID_PORT: &str =
    "Server port must be a whole number between 1 and 65535, or blank to leave it unset.";
const INVALID_HOST: &str = "Server address must be a host name or IP address, without a port.";

fn values(address: &str, port: u16, username: &str) -> Json {
    json!({
        "enabled": true,
        "serverAddress": address,
        "serverPort": port,
        "username": username,
        "futureKey": "keep-me"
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

fn value<'a>(tree: &'a Value, key: &str) -> Option<&'a str> {
    tree.get("value").and_then(Value::as_str).or_else(|| {
        tree.get("children")?
            .as_array()?
            .iter()
            .find_map(|c| value(c, key))
    })
}

fn field<'a>(tree: &'a Value, key: &str) -> Option<&'a str> {
    value(node(tree, key)?, key)
}

fn named(tree: &Value, text: &str) -> bool {
    tree.get("name").and_then(Value::as_str) == Some(text)
        || tree
            .get("children")
            .and_then(Value::as_array)
            .is_some_and(|children| children.iter().any(|c| named(c, text)))
}

struct App {
    ui: Runtime<State>,
    workers: tokio::runtime::Runtime,
    paths: ProfilePaths,
    _root: tempfile::TempDir,
    listener: TcpListener,
}

impl App {
    fn new() -> Self {
        Self::seed(&values("", 34197, "").to_string())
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
            [FactorioSettings::KEY, raw],
        )
        .unwrap();
        db.execute(
            "insert or replace into settings (key, value, updated_at) values ('settings/chat', ?1, 0)",
            [r#"{"sendMode":"enter","untouched":true}"#],
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut ui = test_app_with_runtime("settings", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        ui.frame(0.);
        Self {
            ui,
            workers,
            paths,
            _root: root,
            listener,
        }
    }

    fn raw(&self) -> String {
        Connection::open(self.paths.data.join("airi.sqlite"))
            .unwrap()
            .query_row(
                "select value from settings where key = ?1",
                [FactorioSettings::KEY],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn persisted(&self, expected: &Json) {
        let raw: Json = serde_json::from_str(&self.raw()).unwrap();
        assert_eq!(&raw, expected);
    }

    /// True when an explicit check dialed the loopback listener.
    fn dialed(&self) -> bool {
        match self.listener.accept() {
            Ok((_stream, _)) => true,
            Err(error) => {
                assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
                false
            }
        }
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
            assert!(
                Instant::now() < deadline,
                "Factorio settings did not settle"
            );
            std::thread::yield_now();
        }
    }

    fn open(&mut self) -> Value {
        self.press(ROUTE);
        self.until(|tree| node(tree, PORT).is_some())
    }

    fn replace(&mut self, key: &str, text: &str) -> Value {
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
        self.ui.accessibility_json()
    }

    fn save(&mut self) -> Value {
        assert!(!flag(
            &self.ui.accessibility_json(),
            "factorio-save",
            "disabled"
        ));
        self.press("factorio-save");
        self.until(|tree| node(tree, "factorio-saved").is_some())
    }
}

#[test]
fn saving_changes_preserves_unknown_fields_and_never_dials() {
    let mut app = App::new();
    let tree = app.open();
    assert!(node(&tree, "factorio-reachability").is_none());
    assert_eq!(field(&tree, PORT), Some("34197"));
    assert!(!app.dialed(), "opening must not probe");

    let tree = app.replace(ADDRESS, "127.0.0.1");
    assert!(node(&tree, "factorio-address-error").is_none());
    app.replace("factorio-username", "  engineer  ");
    let tree = app.save();
    assert!(node(&tree, "factorio-reachability").is_none());
    assert!(!app.dialed(), "saving must not probe");
    app.persisted(&values("127.0.0.1", 34197, "engineer"));

    let chat: Json = Connection::open(app.paths.data.join("airi.sqlite"))
        .unwrap()
        .query_row(
            "select value from settings where key = 'settings/chat'",
            [],
            |row| row.get(0),
        )
        .map(|raw: String| serde_json::from_str(&raw).unwrap())
        .unwrap();
    assert_eq!(chat, json!({"sendMode": "enter", "untouched": true}));
}

#[test]
fn invalid_port_and_address_block_save_with_local_messages() {
    let mut app = App::new();
    app.open();
    for bad in ["-1", "1.5", "70000", "1\n2", " +1", "1e3", "abc"] {
        let tree = app.replace(PORT, bad);
        assert!(named(&tree, INVALID_PORT), "port {bad} had no local error");
        assert!(flag(&tree, "factorio-save", "disabled"));
        app.press("factorio-save");
        app.persisted(&values("", 34197, ""));
    }
    let tree = app.replace(PORT, "34197");
    assert!(!named(&tree, INVALID_PORT));
    let tree = app.replace(ADDRESS, "http://127.0.0.1:34197");
    assert!(named(&tree, INVALID_HOST));
    assert!(flag(&tree, "factorio-save", "disabled"));
    assert!(flag(&tree, "factorio-check", "disabled"));
    app.press("factorio-check");
    assert!(!app.dialed(), "an invalid address must not be dialed");

    let tree = app.replace(ADDRESS, "127.0.0.1");
    assert!(!named(&tree, INVALID_HOST));
    // A blank port is the stored "unset" value.
    app.replace(PORT, "");
    let tree = app.save();
    assert!(node(&tree, "factorio-reachability").is_none());
    app.persisted(&values("127.0.0.1", 0, ""));
}

#[test]
fn reachability_reflects_only_the_explicit_check_for_the_current_endpoint() {
    let mut app = App::new();
    app.open();
    let port = app.listener.local_addr().unwrap().port().to_string();
    let tree = app.replace(ADDRESS, "127.0.0.1");
    assert!(node(&tree, "factorio-check").is_some());
    app.replace(PORT, &port);
    app.save();
    assert!(!app.dialed(), "saving must not probe");

    app.press("factorio-check");
    let tree = app
        .until(|tree| node(tree, "factorio-reachability").is_some_and(|n| named(n, "Reachable.")));
    assert!(app.dialed());
    assert!(node(&tree, "factorio-reachability").is_some());

    // Editing the endpoint retires the earlier result.
    let tree = app.replace(ADDRESS, "127.0.0.2");
    assert!(node(&tree, "factorio-reachability").is_none());
    app.replace(PORT, "34198");
    app.press("factorio-check");
    app.until(|tree| {
        node(tree, "factorio-reachability").is_some_and(|n| named(n, "Not reachable."))
    });
}

#[test]
fn a_closed_endpoint_reports_not_reachable() {
    let mut app = App::new();
    app.open();
    app.replace(ADDRESS, "127.0.0.1");
    app.replace(PORT, "1");
    app.press("factorio-check");
    let tree = app.until(|tree| {
        node(tree, "factorio-reachability").is_some_and(|n| named(n, "Not reachable."))
    });
    // Nothing is pre-filled as reachable, and the failure kept the draft.
    assert_eq!(field(&tree, PORT), Some("1"));
    assert!(node(&tree, "factorio-check-hint").is_none());
}
