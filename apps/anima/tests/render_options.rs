// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{
    ControlStripSettings, Live2dSettings, MmdSettings, PositioningSettings, SettingsSection,
    SpineSettings, StageModelSettings, StageWindowSettings,
};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use rune::rune_json::Value as Node;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rusqlite::Connection;
use serde_json::{Value, json};

const SIZE: (f32, f32) = (880., 1080.);
const DT: f64 = 1. / 60.;
const ROUTE: &str = "settings-route-render-options";
const SCALE: &str = "render-spine-scale";
const FOLLOW: &str = "render-live2d-follow";
const PRIVATE: &str = "private-render-value";
const MODEL: &str = StageModelSettings::KEY;
const LIVE: &str = Live2dSettings::KEY;
const SPINE: &str = SpineSettings::KEY;
const MMD: &str = MmdSettings::KEY;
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

fn value(tree: &Node) -> Option<&str> {
    tree.get("value")
        .and_then(Node::as_str)
        .or_else(|| tree.get("children")?.as_array()?.iter().find_map(value))
}

fn field(tree: &Node, key: &str, expected: &str) {
    assert_eq!(value(node(tree, key).unwrap()), Some(expected), "{key}");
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
            (
                LIVE,
                json!({"live2dFollowSpeed":0.5, "live2dShadowEnabled":true, "extra":"keep-live2d"}),
            ),
            (
                SPINE,
                json!({"maxFps":0,"renderScale":1.0,"mixDuration":0.2,"animationSpeed":1.0,
                "idleAnimationEnabled":true,"scalePos":{"x":0.0,"y":0.0,"scale":1.0},"extra":"keep-spine"}),
            ),
            (
                MMD,
                json!({"mmdIdleAnimationEnabled":true,"mmdRenderScale":1.0,"extra":"keep-mmd"}),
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
        let mut sql = self.db.prepare("SELECT section FROM render_writes WHERE section IN (?1,?2,?3,?4,?5,?6) ORDER BY rowid").unwrap();
        let changes = sql
            .query_map([MODEL, LIVE, SPINE, MMD, PLACEMENT, WINDOW], |row| {
                row.get::<_, String>(0)
            })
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

    fn replace(&mut self, key: &'static str, text: &str) {
        self.focus(key);
        self.ui.key(KeyEvent {
            key: Key::Command('a'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                ..Default::default()
            },
        });
        self.ui.frame(DT);
        self.ui.paste(text);
        self.ui.frame(DT);
        field(&self.ui.accessibility_json(), key, text);
    }

    fn open(&mut self) -> Node {
        self.press(ROUTE);
        self.wait(SCALE)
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
fn display_and_renderer_saves_keep_all_six_sections_and_their_extensions() {
    let entry = |id: &str| {
        json!({"id":id,"format":"vrm","source":"file","name":id,
        "file":format!("{PRIVATE}.vrm"),"url":"","extra":{"keep":true}})
    };
    let mut models =
        json!({"modelId":"vrm-1","catalog":[entry("vrm-1"),entry("vrm-2")],"extra":"keep-stage"});
    let mut app = Editor::new(&[(MODEL, models.clone())]);
    let tree = app.open();
    says(&tree, "rendering-options", "Stage model");
    says(&tree, "render-spine-save", "Save Spine");
    says(&tree, "render-stage-model", "vrm-1");
    says(&tree, "render-model-count", "Known models: 2");
    says(&tree, "render-spine-idle", "Idle animation");
    assert!(state(&tree, "render-spine-idle", "checked"));
    assert!(state(&tree, "render-window-visible", "checked"));
    app.writes(&[]);
    app.press("settings-back");
    app.press("settings-route-mdl-display-models");
    app.until("display-model-select-1", |tree| {
        node(tree, "display-models-busy").is_none()
    });
    app.press("display-model-select-1");
    app.save("display-models-save", "display-models-saved");
    models["modelId"] = json!("vrm-2");
    assert_eq!(app.raw(MODEL), models);
    app.press("settings-back");
    says(&app.open(), "render-stage-model", "vrm-2");
    app.replace(FOLLOW, "0.9");
    app.save("render-live2d-save", "render-live2d-saved");
    app.replace(SCALE, "2.0");
    app.save("render-spine-save", "render-spine-saved");
    app.replace("render-mmd-scale", "1.5");
    app.save("render-mmd-save", "render-mmd-saved");
    app.save("render-window-save", "render-window-saved");
    for (section, key, number, extra) in [
        (LIVE, "live2dFollowSpeed", 0.9, "keep-live2d"),
        (SPINE, "renderScale", 2.0, "keep-spine"),
        (MMD, "mmdRenderScale", 1.5, "keep-mmd"),
    ] {
        let saved = app.raw(section);
        assert_eq!(saved[key], number);
        assert_eq!(saved["extra"], extra);
    }
    assert_eq!(app.raw(MODEL), models);
    assert_eq!(
        app.raw(PLACEMENT),
        json!({"models":{},"extra":"keep-positioning"})
    );
    assert_eq!(
        app.raw(WINDOW),
        json!({"visible":true,"extra":"keep-window"})
    );
    app.writes(&[MODEL, LIVE, SPINE, MMD, WINDOW]);
}

#[test]
fn two_section_saves_keep_a_sibling_draft_and_deep_extensions() {
    let live = json!({"live2dFollowSpeed":0.5,"extra":"keep-live2d",
        "customLive2d":{"nested":{"deep":"keep-deep-live2d","value":PRIVATE}}});
    let spine = json!({"renderScale":1.0,"extra":"keep-spine",
        "scalePos":{"x":0,"y":0,"scale":1,"custom":"keep-scale-custom"},
        "customSpine":{"nested":{"deep":"keep-deep-spine","value":PRIVATE}}});
    let mut app = Editor::new(&[(LIVE, live.clone()), (SPINE, spine.clone())]);
    app.open();
    app.replace(FOLLOW, "0.75");
    app.replace(SCALE, "1.25");
    let tree = app.save("render-live2d-save", "render-live2d-saved");
    field(&tree, SCALE, "1.25");
    assert_eq!(app.raw(SPINE), spine);
    app.writes(&[LIVE]);
    app.save("render-spine-save", "render-spine-saved");
    app.writes(&[LIVE, SPINE]);
    let a = app.raw(LIVE);
    let b = app.raw(SPINE);
    assert_eq!(a["live2dFollowSpeed"], 0.75);
    assert_eq!(a["extra"], "keep-live2d");
    assert_eq!(a["customLive2d"], live["customLive2d"]);
    assert_eq!(b["renderScale"], 1.25);
    assert_eq!(b["extra"], "keep-spine");
    assert_eq!(b["customSpine"], spine["customSpine"]);
    assert_eq!(b["scalePos"]["custom"], "keep-scale-custom");
    assert!(b.get("idleAnimationEnabled").is_none());
}

#[test]
fn finite_numbers_clamp_on_save_while_an_incomplete_sign_keeps_the_old_speed() {
    let mut app = Editor::new(&[]);
    let tree = app.open();
    field(&tree, SCALE, "1");
    field(&tree, FOLLOW, "0.5");
    field(&tree, "render-spine-mix", "0.2");
    app.writes(&[]);
    app.replace(FOLLOW, "-");
    let tree = app.save("render-live2d-save", "render-live2d-saved");
    assert!(node(&tree, "render-live2d-number-error").is_none());
    field(&tree, FOLLOW, "0.5");
    assert_eq!(app.raw(LIVE)["live2dFollowSpeed"], 0.5);
    app.writes(&[LIVE]);
    app.replace(FOLLOW, "5");
    field(
        &app.save("render-live2d-save", "render-live2d-saved"),
        FOLLOW,
        "1",
    );
    assert_eq!(app.raw(LIVE)["live2dFollowSpeed"], 1.0);
    for (input, displayed, saved) in [("999", "8", 8.0), ("0", "0.1", 0.1)] {
        app.replace(SCALE, input);
        field(
            &app.save("render-spine-save", "render-spine-saved"),
            SCALE,
            displayed,
        );
        assert_eq!(app.raw(SPINE)["renderScale"], saved);
    }
}

#[test]
fn spine_placement_is_independent_from_catalog_entries_and_per_model_positions() {
    let model = json!({"extra":"keep-stage"});
    let positions = json!({"models":{"a":{},"b":{}},"extra":"keep-positioning"});
    let placement = json!({"x":5.0,"y":-3.0,"scale":2.0,"note":"keep"});
    let mut app = Editor::new(&[
        (MODEL, model.clone()),
        (PLACEMENT, positions.clone()),
        (SPINE, json!({"scalePos":placement})),
    ]);
    let tree = app.open();
    says(&tree, "render-stage-model", "No stage default");
    says(&tree, "render-placement-count", "Per-model placements: 2");
    assert!(node(&tree, "render-model-invalid").is_none());
    assert!(node(&tree, "render-positioning-invalid").is_none());
    field(&tree, "render-spine-x", "5");
    field(&tree, "render-spine-y", "-3");
    field(&tree, "render-spine-placement-scale", "2");
    app.writes(&[]);
    app.save("render-spine-save", "render-spine-saved");
    assert_eq!(app.raw(SPINE)["scalePos"], placement);
    app.replace("render-spine-y", "11");
    app.save("render-spine-save", "render-spine-saved");
    let saved = app.raw(SPINE);
    assert_eq!(saved["scalePos"]["y"], 11.0);
    assert_eq!(saved["scalePos"]["note"], "keep");
    assert_eq!(app.raw(MODEL), model);
    assert_eq!(app.raw(PLACEMENT), positions);
}

#[test]
fn out_of_bounds_placement_is_not_rewritten_until_spine_is_saved() {
    let raw = json!({"scalePos":{"x":200000.0,"y":-200000.0,"scale":99.0}});
    let mut app = Editor::new(&[(SPINE, raw.clone())]);
    app.open();
    assert_eq!(app.raw(SPINE), raw);
    app.writes(&[]);
    let tree = app.save("render-spine-save", "render-spine-saved");
    field(&tree, "render-spine-x", "100000");
    field(&tree, "render-spine-y", "-100000");
    field(&tree, "render-spine-placement-scale", "8");
    assert_eq!(
        app.raw(SPINE)["scalePos"],
        json!({"x":100000.0,"y":-100000.0,"scale":8.0})
    );
}

#[test]
fn malformed_live_and_visibility_cannot_undo_an_earlier_spine_save() {
    let live = json!({"live2dShadowEnabled":"oops","live2dFollowSpeed":0.5,"extra":"keep-live2d"});
    let window = json!({"visible":"oops","extra":"keep-window"});
    let mut app = Editor::new(&[(LIVE, live.clone()), (WINDOW, window.clone())]);
    app.open();
    app.replace(SCALE, "1.25");
    app.save("render-spine-save", "render-spine-saved");
    app.blocked("live2d");
    app.blocked("window");
    app.writes(&[SPINE]);
    assert_eq!(app.raw(SPINE)["renderScale"], 1.25);
    assert_eq!(app.raw(LIVE), live);
    assert_eq!(app.raw(WINDOW), window);
}

#[test]
fn malformed_sections_stay_read_only_while_valid_siblings_recover() {
    let rows = [
        (SPINE, json!({"idleAnimationEnabled":"yes"})),
        (
            MMD,
            json!({"mmdIdleAnimationEnabled":1,"mmdRenderScale":1.0,"extra":"keep-mmd"}),
        ),
        (LIVE, json!({"live2dShadowEnabled":"yes"})),
        (WINDOW, json!({"visible":"true","extra":"keep-window"})),
        (
            PLACEMENT,
            json!({"models":"not-a-map","extra":"keep-positioning"}),
        ),
        (MODEL, json!({"modelId":"vrm-1","catalog":"nope"})),
    ];
    let mut app = Editor::new(&rows);
    let tree = app.open();
    says(&tree, "render-placement-count", "Per-model placements: 0");
    alert(
        &tree,
        "render-positioning-invalid",
        "Saved model placements are invalid",
    );
    says(&tree, "render-model-count", "Known models: 0");
    for group in ["spine", "mmd", "live2d", "window"] {
        app.blocked(group);
    }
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
    app.blocked("spine");
    assert_eq!(app.raw(SPINE)["idleAnimationEnabled"], "yes");
}

#[test]
fn malformed_spine_placement_shows_inert_defaults_and_blocks_writes() {
    let row = json!({"scalePos":42,"extra":PRIVATE});
    let mut app = Editor::new(&[(SPINE, row.clone())]);
    let tree = app.open();
    field(&tree, "render-spine-x", "0");
    field(&tree, "render-spine-placement-scale", "1");
    app.ui.update(|_, tx| tx.scroll_into_view("render-spine-x"));
    app.ui.frame(DT);
    assert!(
        app.ui
            .elements()
            .iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some("render-spine-x") && e.disabled)
    );
    app.ui
        .try_click("render-spine-x")
        .expect("visible disabled offset");
    app.ui.paste("55");
    app.ui.frame(DT);
    field(&app.ui.accessibility_json(), "render-spine-x", "0");
    app.blocked("spine");
    app.writes(&[]);
    assert_eq!(app.raw(SPINE), row);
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
fn invalid_number_never_joins_pasted_lines_or_overwrites_a_sibling_and_can_be_corrected() {
    let mut app = Editor::new(&[]);
    app.open();
    app.replace(SCALE, "1\n2");
    app.save("render-spine-save", "render-spine-number-error");
    app.writes(&[]);
    app.press("render-mmd-idle");
    app.replace("render-mmd-scale", "9");
    let tree = app.save("render-mmd-save", "render-mmd-saved");
    field(&tree, SCALE, "1\n2");
    assert_eq!(app.raw(MMD)["mmdIdleAnimationEnabled"], false);
    assert_eq!(app.raw(MMD)["mmdRenderScale"], 4.0);
    assert_eq!(app.raw(SPINE)["renderScale"], 1.0);
    app.replace(SCALE, "1.25");
    let tree = app.save("render-spine-save", "render-spine-saved");
    assert!(node(&tree, "render-spine-number-error").is_none());
    assert_eq!(app.raw(SPINE)["renderScale"], 1.25);
}

#[test]
fn a_rejected_draft_survives_a_sibling_commit_away_and_quit_until_retry() {
    retry_after_sibling_save(true);
}

#[test]
fn a_successful_hidden_receipt_does_not_clear_the_other_rejected_section() {
    retry_after_sibling_save(false);
}

fn retry_after_sibling_save(quit_while_pending: bool) {
    let mut app = Editor::new(&[]);
    app.open();
    app.db
        .execute_batch(
            "CREATE TRIGGER reject_live BEFORE UPDATE ON settings WHEN NEW.key='settings/live2d'
        BEGIN SELECT RAISE(ABORT,'private-render-value'); END;",
        )
        .unwrap();
    app.replace(FOLLOW, "0.75");
    app.save("render-live2d-save", "render-live2d-save-error");
    app.replace(SCALE, "2");
    app.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    app.press("render-spine-save");
    app.press("settings-back");
    let hub = app.wait(ROUTE);
    says(
        &hub,
        "app-notice",
        "A rendering change failed. Saving another section",
    );
    if !quit_while_pending {
        app.db.execute_batch("COMMIT").unwrap();
        let tree = app.until("app-notice", |tree| {
            node(tree, "app-notice")
                .unwrap()
                .to_string()
                .contains("Open Rendering options to retry")
        });
        assert!(node(&tree, ROUTE).is_some());
        assert_eq!(app.raw(SPINE)["renderScale"], 2.0);
    }
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    assert!(app.ui.state.runtime_handle().is_some());
    if quit_while_pending {
        let tree = app.wait("render-live2d-save-error");
        assert!(state(&tree, "render-live2d-save", "disabled"));
        app.db.execute_batch("COMMIT").unwrap();
    }
    let tree = app.until("render-live2d-save-error", |tree| {
        !state(tree, "render-live2d-save", "disabled")
    });
    assert!(node(&tree, "render-spine-saved").is_none());
    assert!(node(&tree, "app-notice").is_none());
    field(&tree, FOLLOW, "0.75");
    field(&tree, SCALE, "2");
    assert_eq!(app.raw(SPINE)["renderScale"], 2.0);
    assert_eq!(app.raw(LIVE)["live2dFollowSpeed"], 0.5);
    app.db.execute_batch("DROP TRIGGER reject_live").unwrap();
    let tree = app.save("render-live2d-save", "render-live2d-saved");
    assert!(node(&tree, "render-live2d-save-error").is_none());
    assert_eq!(app.raw(LIVE)["live2dFollowSpeed"], 0.75);
    app.writes(&[SPINE, LIVE]);
}

#[test]
fn concurrent_render_scale_change_never_lends_its_revision_to_a_rejected_draft() {
    let mut app = Editor::new(&[]);
    app.open();
    app.replace(SCALE, "1.25");
    let newer = json!({"renderScale":2.5,"extra":PRIVATE});
    seed(&app.db, SPINE, &newer);
    app.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    app.press("render-spine-save");
    app.press("settings-back");
    app.wait(ROUTE);
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    app.db.execute_batch("COMMIT").unwrap();
    let tree = app.wait("render-spine-save-error");
    alert(&tree, "render-spine-save-error", "Saved values changed");
    field(&tree, SCALE, "1.25");
    assert!(state(&tree, "render-spine-save", "disabled"));
    assert_eq!(app.raw(SPINE), newer);
    app.press("render-spine-discard");
    let tree = app.until(SCALE, |tree| {
        value(node(tree, SCALE).unwrap()) == Some("2.5")
    });
    assert!(node(&tree, "render-spine-save-error").is_none());
    app.replace(SCALE, "1.5");
    app.save("render-spine-save", "render-spine-saved");
    assert_eq!(app.raw(SPINE)["renderScale"], 1.5);
    assert_eq!(app.raw(SPINE)["extra"], PRIVATE);
    app.writes(&[SPINE, SPINE]);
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
