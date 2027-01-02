// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{
    ControlStripSettings, PositioningSettings, SettingsSection, StageModelSettings,
    StageWindowSettings,
};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use rune::rune_json::Value as Node;
use rune::{Env, Key, KeyEvent, Runtime};
use rusqlite::Connection;
use serde_json::{Value, json};

const SIZE: (f32, f32) = (880., 1080.);
const DT: f64 = 1. / 60.;
const ROUTE: &str = "settings-route-render-options";
const PRIVATE: &str = "private-render-value";
const MODEL: &str = StageModelSettings::KEY;
const PLACEMENT: &str = PositioningSettings::KEY;
const WINDOW: &str = StageWindowSettings::KEY;

fn node<'a>(tree: &'a Node, key: &str) -> Option<&'a Node> {
    if tree.get("key").and_then(Node::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|n| node(n, key))
}

fn state(tree: &Node, key: &str, flag: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Node::as_array)
        .is_some_and(|flags| flags.iter().any(|f| f.as_str() == Some(flag)))
}

fn says(tree: &Node, key: &str, expected: &str) {
    let child = node(tree, key).unwrap_or_else(|| panic!("missing {key}"));
    assert!(
        child.to_string().contains(expected),
        "{key} should present {expected}"
    );
}

fn alert(tree: &Node, key: &str, message: &str) {
    let child = node(tree, key).unwrap_or_else(|| panic!("missing {key}"));
    assert_eq!(child.get("role").and_then(Node::as_str), Some("alert"));
    says(tree, key, message);
}

fn seed(db: &Connection, key: &str, row: &Value) {
    db.execute(
        "INSERT OR REPLACE INTO settings(key,value,updated_at) VALUES (?1,?2,0)",
        [key, &row.to_string()],
    )
    .unwrap();
}

struct Editor {
    ui: Runtime<State>,
    db: Connection,
    _workers: tokio::runtime::Runtime,
    _root: tempfile::TempDir,
}

impl Editor {
    fn new(overrides: &[(&str, Value)]) -> Self {
        let mut editor = Self::start("settings", overrides);
        editor.wait(ROUTE);
        editor
    }

    fn start(scene: &'static str, overrides: &[(&str, Value)]) -> Self {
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
        for (key, row) in [
            (
                MODEL,
                json!({"modelId":"vrm-1", "catalog":[], "extra":"keep-stage"}),
            ),
            (PLACEMENT, json!({"models":{},"extra":"keep-positioning"})),
            (WINDOW, json!({"visible":true,"extra":"keep-window"})),
        ] {
            seed(&db, key, &row);
        }
        for (key, row) in overrides {
            seed(&db, key, row);
        }
        db.execute_batch(
            "CREATE TABLE render_writes (section TEXT);
             CREATE TRIGGER render_update AFTER UPDATE ON settings
             BEGIN INSERT INTO render_writes VALUES (NEW.key); END;
             CREATE TRIGGER render_insert AFTER INSERT ON settings
             BEGIN INSERT INTO render_writes VALUES (NEW.key); END;",
        )
        .unwrap();
        let mut ui = test_app_with_runtime(scene, SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        ui.frame(0.);
        Self {
            ui,
            db,
            _workers: workers,
            _root: root,
        }
    }

    fn raw(&self, key: &str) -> Value {
        let row: String = self
            .db
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .unwrap();
        serde_json::from_str(&row).unwrap()
    }

    fn writes(&self, expected: &[&str]) {
        let mut sql = self
            .db
            .prepare(
                "SELECT section FROM render_writes WHERE section IN (?1,?2,?3) ORDER BY rowid",
            )
            .unwrap();
        let changes = sql
            .query_map([MODEL, PLACEMENT, WINDOW], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(changes, expected);
    }

    fn until(&mut self, key: &str, matches: impl Fn(&Node) -> bool) -> Node {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            let tree = self.ui.accessibility_json();
            if node(&tree, key).is_some() && matches(&tree) {
                assert!(!tree.to_string().contains(PRIVATE));
                return tree;
            }
            assert!(
                Instant::now() < deadline,
                "rendering options did not settle: {key}"
            );
            std::thread::yield_now();
        }
    }

    fn wait(&mut self, key: &str) -> Node {
        self.until(key, |_| true)
    }

    fn focus(&mut self, key: &'static str) {
        self.ui.update(move |_, tx| {
            tx.scroll_into_view(key);
            tx.focus(key, true);
        });
        self.ui.frame(DT);
    }

    fn press(&mut self, key: &'static str) {
        self.focus(key);
        self.ui.key(KeyEvent::from(Key::Enter));
        self.ui.frame(DT);
    }

    fn open(&mut self) -> Node {
        self.press(ROUTE);
        self.wait("render-window-visible")
    }

    fn save(&mut self, key: &'static str, receipt: &str) -> Node {
        self.press(key);
        self.wait(receipt)
    }

    fn blocked(&mut self, group: &'static str) {
        let save = format!("render-{group}-save");
        let message = format!("render-{group}-invalid");
        let tree = self.wait(&message);
        assert!(state(&tree, &save, "disabled"));
        alert(&tree, &message, "These saved settings are invalid");
        self.ui.update(|_, tx| tx.scroll_into_view(save.as_str()));
        self.ui.frame(DT);
        self.ui.try_click(&save).expect("visible disabled Save");
        self.ui.frame(DT);
        let tree = self.ui.accessibility_json();
        assert!(node(&tree, &message).is_some());
        assert!(node(&tree, &format!("render-{group}-saved")).is_none());
    }
}

#[test]
fn window_save_keeps_its_extension_and_leaves_model_and_placement_untouched() {
    let mut app = Editor::new(&[]);
    let tree = app.open();
    says(&tree, "rendering-options", "Stage model");
    says(&tree, "render-window-save", "Save Stage visibility");
    says(&tree, "render-stage-model", "vrm-1");
    says(&tree, "render-model-count", "Known models: 0");
    assert!(node(&tree, "render-window-invalid").is_none());
    assert!(state(&tree, "render-window-visible", "checked"));
    assert!(node(&tree, "render-window-visible-number-error").is_none());
    app.writes(&[]);
    app.press("render-window-visible");
    let tree = app.save("render-window-save", "render-window-saved");
    assert!(!state(&tree, "render-window-visible", "checked"));
    assert_eq!(
        app.raw(WINDOW),
        json!({"visible":false,"extra":"keep-window"})
    );
    assert_eq!(
        app.raw(PLACEMENT),
        json!({"models":{},"extra":"keep-positioning"})
    );
    assert_eq!(
        app.raw(MODEL),
        json!({"modelId":"vrm-1", "catalog":[], "extra":"keep-stage"})
    );
    app.writes(&[WINDOW]);
}

#[test]
fn malformed_window_and_siblings_stay_read_only_while_the_visible_section_recovers() {
    let rows = [
        (WINDOW, json!({"visible":"true","extra":"keep-window"})),
        (
            PLACEMENT,
            json!({"models":"not-a-map","extra":"keep-positioning"}),
        ),
        (MODEL, json!({"modelId":"vrm-1","catalog":"nope"})),
    ];
    let mut app = Editor::new(&rows);
    let tree = app.open();
    alert(
        &tree,
        "render-positioning-invalid",
        "Saved model placements are invalid",
    );
    says(&tree, "render-model-count", "Known models: 0");
    app.blocked("window");
    app.writes(&[]);
    for (key, value) in &rows {
        assert_eq!(&app.raw(key), value);
    }
    seed(
        &app.db,
        WINDOW,
        &json!({"visible":true,"extra":"keep-window"}),
    );
    app.press("render-reload");
    let tree = app.until("render-window-visible", |tree| {
        node(tree, "render-window-invalid").is_none()
    });
    assert!(state(&tree, "render-window-visible", "checked"));
    app.press("render-window-visible");
    let tree = app.save("render-window-save", "render-window-saved");
    assert!(!state(&tree, "render-window-visible", "checked"));
    assert_eq!(
        app.raw(WINDOW),
        json!({"visible":false,"extra":"keep-window"})
    );
}

#[test]
fn catalog_count_is_informational_and_an_integer_default_is_not_a_selection() {
    let row = json!({"modelId":42,"extra":"keep-stage"});
    let mut app = Editor::new(&[(MODEL, row.clone())]);
    let tree = app.open();
    says(&tree, "render-stage-model", "No stage default");
    alert(
        &tree,
        "render-model-invalid",
        "The saved stage model is invalid",
    );
    assert_ne!(
        node(&tree, "render-stage-model")
            .unwrap()
            .get("name")
            .and_then(Node::as_str),
        Some("42")
    );
    app.press("settings-back");
    app.press("settings-route-mdl-display-models");
    let tree = app.wait("display-models-error");
    assert!(
        node(&tree, "display-models-save").is_none()
            || state(&tree, "display-models-save", "disabled")
    );
    assert_eq!(app.raw(MODEL), row);
    app.writes(&[]);
    app.press("settings-back");
    seed(
        &app.db,
        MODEL,
        &json!({"modelId":"vrm-1","catalog":["a","b","c"]}),
    );
    says(&app.open(), "render-model-count", "Known models: 3");
}

#[test]
fn visibility_save_changes_the_stage_action_and_a_stage_toggle_reaches_the_editor() {
    let strip = json!({"buttons":[{"id":"stage","enabled":true,"label":"Stage","icon":""}]});
    let mut app = Editor::start(
        "stage",
        &[(ControlStripSettings::KEY, strip), (MODEL, json!({}))],
    );
    let action = |tree: &Node, name: &str| {
        node(tree, "stage-visibility")
            .and_then(|n| n.get("name"))
            .and_then(Node::as_str)
            == Some(name)
            && !state(tree, "stage-visibility", "disabled")
    };
    app.until("stage-visibility", |tree| action(tree, "Hide character"));
    app.press("stage-more");
    app.press("stage-settings");
    app.wait(ROUTE);
    let tree = app.open();
    assert!(state(&tree, "render-window-visible", "checked"));
    app.press("render-window-visible");
    app.save("render-window-save", "render-window-saved");
    app.press("settings-back");
    app.press("settings-back");
    app.until("stage-visibility", |tree| action(tree, "Show character"));
    assert_eq!(
        app.raw(WINDOW),
        json!({"visible":false,"extra":"keep-window"})
    );
    app.press("stage-visibility");
    app.until("stage-visibility", |tree| action(tree, "Hide character"));
    app.press("stage-more");
    app.press("stage-settings");
    app.wait(ROUTE);
    app.open();
    // Stage flips its control optimistically. The editor only observes committed values.
    app.until("render-window-visible", |tree| {
        state(tree, "render-window-visible", "checked")
    });
    assert_eq!(
        app.raw(WINDOW),
        json!({"visible":true,"extra":"keep-window"})
    );
}
