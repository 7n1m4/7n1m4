// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{CardsSettings, SettingsSection};
use anima_runtime::{AppEvent, ProfilePaths, Runtime as Profile, RuntimeHandle};
use rune::{Env, Key, KeyEvent, Mods, Runtime, rune_json::Value};
use rusqlite::Connection;
use serde_json::{Value as Json, json};

const SIZE: (f32, f32) = (900., 1200.);
const DT: f64 = 1. / 60.;
const ROUTE: &str = "settings-route-mem-dream-signals";
const SESSIONS: &str = "dream-max-sessions";
const TIMEOUT: &str = "dream-timeout";
const TURNS: &str = "dream-min-turns";
const ENABLED: &str = "dream-state-enabled";
const AFK: &str = "dream-strict-afk";
const BALANCED: &str = "dream-journaling-threshold-balanced";
const MINIMAL: &str = "dream-journaling-threshold-minimal";
const LUSH: &str = "dream-journaling-threshold-lush";
const SAVED: &str = "dream-save-status";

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

fn input<'a>(tree: &'a Value, key: &str) -> Option<&'a str> {
    node(node(tree, key)?, "input")?.get("value")?.as_str()
}

fn state(tree: &Value, key: &str, flag: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|v| v.as_str() == Some(flag)))
}

fn message(tree: &Value, key: &str, expected: &str) {
    let current = node(tree, key).unwrap_or_else(|| panic!("missing {key}"));
    assert!(current.to_string().contains(expected), "{key}: {current:?}");
}

fn card(sessions: u32, minutes: u32) -> Json {
    json!({
        "name":"Test Card", "description":"Observatory", "extensions": {
            "vendor":{"keep":"private-extra"}, "airi": {
                "modules":{"speech":{"enabled":true}},
                "dreamState": {
                    "enabled":false, "journalingThreshold":"balanced", "strictAfkGating":true,
                    "maxSessionsPerDay":sessions, "sessionTimeoutMinutes":minutes,
                    "minConversationTurns":4, "dailyRunCount":2, "futureKey":"keep"
                }
            }
        }
    })
}

fn wrapped() -> Json {
    let mut document = card(4, 60);
    document.as_object_mut().unwrap().remove("name");
    document["spec"] = json!("chara_card_v3");
    document["data"] = json!({"name":"Dreamer"});
    document["extensions"]["airi"]["dreamState"]["enabled"] = json!(true);
    document
}

fn stored(handle: &RuntimeHandle, id: &str) -> Json {
    let record = run(handle.card(id)).unwrap().unwrap();
    serde_json::from_str(&record.document).unwrap()
}

struct Signals {
    ui: Runtime<State>,
    paths: ProfilePaths,
    id: String,
    _dir: tempfile::TempDir,
}

impl Signals {
    fn new(document: Json) -> Self {
        let mut app = Self::at_hub(document);
        app.press(ROUTE);
        app
    }

    fn at_hub(document: Json) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(dir.path()).unwrap();
        let runtime = Profile::open(paths.clone()).unwrap();
        let id = run(async {
            let handle = runtime.handle();
            handle.skip_onboarding().await.unwrap();
            let saved = handle
                .create_card("Test Card", document.to_string())
                .await
                .unwrap();
            let active = saved.id.clone();
            handle
                .update::<CardsSettings>(move |c| c.active_card_id = active)
                .await
                .unwrap();
            saved.id
        });
        let mut ui = test_app_with_runtime("settings", SIZE, runtime)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        ui.frame(0.);
        let app = Self {
            ui,
            paths,
            id,
            _dir: dir,
        };
        // Count real card writes, including duplicates that leave the same final JSON.
        app.db()
            .execute_batch(
                "CREATE TABLE dream_commits (id TEXT, document TEXT);
             CREATE TRIGGER watch_dream AFTER UPDATE OF document ON cards
             BEGIN INSERT INTO dream_commits VALUES (NEW.id, NEW.document); END;",
            )
            .unwrap();
        app
    }

    fn loaded() -> Self {
        let mut app = Self::new(card(4, 60));
        app.wait_for(SESSIONS);
        app
    }

    fn handle(&self) -> RuntimeHandle {
        self.ui.state.runtime_handle().unwrap()
    }

    fn db(&self) -> Connection {
        Connection::open(self.paths.data.join("airi.sqlite")).unwrap()
    }

    fn commits(&self) -> Vec<Json> {
        let db = self.db();
        let mut rows = db
            .prepare("SELECT id, document FROM dream_commits ORDER BY rowid")
            .unwrap();
        rows.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .unwrap()
            .map(|r| {
                let (id, document) = r.unwrap();
                assert_eq!(id, self.id, "wrote a different character");
                serde_json::from_str(&document).unwrap()
            })
            .collect()
    }

    fn until(&mut self, ready: impl Fn(&Runtime<State>) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.ui.frame(DT);
            if ready(&self.ui) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "Dream State action did not settle"
            );
            std::thread::yield_now();
        }
    }

    fn wait_for(&mut self, key: &str) {
        self.until(|ui| node(&ui.accessibility_json(), key).is_some());
    }

    fn press(&mut self, key: &'static str) {
        self.ui.update(move |_, tx| tx.scroll_into_view(key));
        self.ui.frame(DT);
        self.ui.click(key);
        self.ui.frame(DT);
    }

    fn saved(&mut self) {
        self.wait_for(SAVED);
        let tree = self.ui.accessibility_json();
        message(&tree, SAVED, "Dream state updated.");
        assert!(node(&tree, "dream-save-error").is_none());
        assert!(node(&tree, "dream-sync-warning").is_none());
    }

    fn reject_writes(&self) {
        self.db()
            .execute_batch(
                "CREATE TRIGGER reject_dream BEFORE UPDATE ON cards
                 BEGIN SELECT RAISE(ABORT, 'private-write-detail'); END;",
            )
            .unwrap();
    }

    fn replace(&mut self, key: &'static str, value: &str) {
        self.ui.update(move |_, tx| {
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
        self.ui.paste(value);
        self.ui.frame(DT);
        assert_eq!(input(&self.ui.accessibility_json(), key), Some(value));
    }
}

#[test]
fn absent_and_empty_selections_never_edit_a_library_card_even_on_back() {
    for selection in [None, Some(r#"{"activeCardId":""}"#)] {
        let mut app = Signals::at_hub(card(9, 90));
        let db = app.db();
        if let Some(value) = selection {
            db.execute(
                "UPDATE settings SET value=?1 WHERE key=?2",
                [value, CardsSettings::KEY],
            )
            .unwrap();
        } else {
            db.execute("DELETE FROM settings WHERE key=?1", [CardsSettings::KEY])
                .unwrap();
        }
        app.press(ROUTE);
        app.wait_for("dream-no-card");
        let tree = app.ui.accessibility_json();
        assert!(tree.to_string().contains("The Dream State"));
        message(&tree, "dream-no-card", "No active card selected.");
        for key in [
            ENABLED,
            BALANCED,
            SESSIONS,
            "dream-save-error",
            "dream-load-error",
        ] {
            assert!(node(&tree, key).is_none(), "unexpected {key}");
        }
        app.press("settings-back");
        assert!(app.commits().is_empty());
        assert_eq!(stored(&app.handle(), &app.id), card(9, 90));
    }
}

#[test]
fn missing_selection_and_unreadable_settings_or_card_hide_controls_until_reloaded() {
    let mut app = Signals::at_hub(card(9, 90));
    let db = app.db();
    let select = |settings: Json| {
        db.execute(
            "UPDATE settings SET value=?1 WHERE key=?2",
            [settings.to_string().as_str(), CardsSettings::KEY],
        )
        .unwrap();
    };
    let failed = |app: &mut Signals, expected: &str| {
        app.until(|ui| {
            node(&ui.accessibility_json(), "dream-load-error")
                .is_some_and(|n| n.to_string().contains(expected))
        });
        let tree = app.ui.accessibility_json();
        for key in [ENABLED, SESSIONS, SAVED, "dream-save-error"] {
            assert!(node(&tree, key).is_none(), "unexpected {key}");
        }
        assert!(!tree.to_string().contains("private-"));
        assert!(app.commits().is_empty());
    };
    select(json!({"activeCardId":["private-selection-detail"]}));
    app.press(ROUTE);
    failed(&mut app, "Could not load Memory Signals.");
    select(json!({"activeCardId":"private-missing-id"}));
    app.press("dream-reload");
    failed(&mut app, "Card not found.");
    app.press("settings-back");
    assert!(app.commits().is_empty());
    select(json!({"activeCardId":app.id}));
    db.execute_batch("UPDATE cards SET name=CAST(X'FF' AS TEXT)")
        .unwrap();
    app.press(ROUTE);
    failed(&mut app, "Could not load Memory Signals.");
    db.execute_batch("UPDATE cards SET name='Recovered'")
        .unwrap();
    app.press("dream-reload");
    app.wait_for(SESSIONS);
    let tree = app.ui.accessibility_json();
    message(&tree, "dream-character", "Recovered");
    assert_eq!(input(&tree, SESSIONS), Some("9"));
    assert!(node(&tree, "dream-load-error").is_none());
    assert!(app.commits().is_empty());
}

#[test]
fn wrapped_envelope_dream_controls_load_and_commit_to_the_original_location() {
    let mut expected = wrapped();
    let mut app = Signals::new(expected.clone());
    app.wait_for(ENABLED);
    let tree = app.ui.accessibility_json();
    assert!(tree.to_string().contains("The Dream State"));
    assert!(state(&tree, ENABLED, "checked"));
    assert!(state(&tree, AFK, "checked"));
    assert!(state(&tree, BALANCED, "selected"));
    assert_eq!(input(&tree, SESSIONS), Some("4"));
    assert_eq!(input(&tree, TIMEOUT), Some("60"));
    assert_eq!(input(&tree, TURNS), Some("4"));
    app.press(AFK);
    app.saved();
    expected["extensions"]["airi"]["dreamState"]["strictAfkGating"] = json!(false);
    assert_eq!(stored(&app.handle(), &app.id), expected);
    app.press(LUSH);
    app.saved();
    expected["extensions"]["airi"]["dreamState"]["journalingThreshold"] = json!("lush");
    assert_eq!(stored(&app.handle(), &app.id), expected);
    app.replace(SESSIONS, "8");
    assert_eq!(app.commits().len(), 2);
    app.ui.frame(0.200);
    app.saved();
    expected["extensions"]["airi"]["dreamState"]["maxSessionsPerDay"] = json!(8);
    assert_eq!(stored(&app.handle(), &app.id), expected);
    app.press(ENABLED);
    app.saved();
    expected["extensions"]["airi"]["dreamState"]["enabled"] = json!(false);
    assert_eq!(stored(&app.handle(), &app.id), expected);
    assert_eq!(app.commits().len(), 4);
    app.press("settings-back");
    app.press(ROUTE);
    app.wait_for(ENABLED);
    let tree = app.ui.accessibility_json();
    assert!(!state(&tree, ENABLED, "checked"));
    assert!(!state(&tree, AFK, "checked"));
    assert!(state(&tree, LUSH, "selected"));
    assert_eq!(input(&tree, SESSIONS), Some("8"));
}

#[test]
fn retrying_a_refused_disable_clears_the_error_only_after_commit() {
    let mut app = Signals::new(wrapped());
    app.wait_for(ENABLED);
    app.reject_writes();
    app.press(ENABLED);
    app.wait_for("dream-retry");
    let tree = app.ui.accessibility_json();
    message(&tree, "dream-save-error", "Could not save Memory Signals.");
    assert!(!tree.to_string().contains("private-write-detail"));
    assert!(node(&tree, SAVED).is_none());
    assert!(!state(&tree, ENABLED, "checked"));
    assert!(app.commits().is_empty());
    app.db().execute_batch("DROP TRIGGER reject_dream").unwrap();
    app.press("dream-retry");
    app.saved();
    let mut expected = wrapped();
    expected["extensions"]["airi"]["dreamState"]["enabled"] = json!(false);
    assert_eq!(app.commits(), [expected]);
}

#[test]
fn enabling_once_and_changing_each_rule_preserves_the_other_card_fields() {
    let mut app = Signals::loaded();
    let mut expected = card(4, 60);
    app.press(ENABLED);
    app.saved();
    expected["extensions"]["airi"]["dreamState"]["enabled"] = json!(true);
    assert_eq!(app.commits(), [expected.clone()]);
    assert!(state(&app.ui.accessibility_json(), ENABLED, "checked"));
    app.press(LUSH);
    app.saved();
    expected["extensions"]["airi"]["dreamState"]["journalingThreshold"] = json!("lush");
    assert_eq!(stored(&app.handle(), &app.id), expected);
    app.press(AFK);
    app.saved();
    expected["extensions"]["airi"]["dreamState"]["strictAfkGating"] = json!(false);
    assert_eq!(stored(&app.handle(), &app.id), expected);
    app.replace(TURNS, "7");
    app.ui.frame(0.200);
    app.saved();
    expected["extensions"]["airi"]["dreamState"]["minConversationTurns"] = json!(7);
    assert_eq!(stored(&app.handle(), &app.id), expected);
    assert_eq!(app.commits().len(), 4);
}

#[test]
fn settled_numeric_saves_retain_the_previous_edit_and_write_normalized_limits() {
    let mut app = Signals::loaded();
    for (key, typed, visible, expected) in [
        (SESSIONS, "9", "9", card(9, 60)),
        (TIMEOUT, "90", "90", card(9, 90)),
        (SESSIONS, "0", "4", card(4, 90)),
        (SESSIONS, "999", "24", card(24, 90)),
    ] {
        app.replace(key, typed);
        app.ui.frame(0.200);
        app.saved();
        assert_eq!(input(&app.ui.accessibility_json(), key), Some(visible));
        assert_eq!(stored(&app.handle(), &app.id), expected);
    }
    assert_eq!(
        app.commits(),
        [card(9, 60), card(9, 90), card(4, 90), card(24, 90)]
    );
}

#[test]
fn enter_commits_clamped_sessions_before_the_debounce_and_does_not_repeat() {
    let mut app = Signals::loaded();
    let start = app.ui.clock();
    app.replace(SESSIONS, "999");
    assert!(app.commits().is_empty());
    app.ui.key(KeyEvent::from(Key::Enter));
    let deadline = Instant::now() + Duration::from_secs(5);
    while node(&app.ui.accessibility_json(), SAVED).is_none() {
        assert!(Instant::now() < deadline, "Enter did not flush the field");
        app.ui.frame(0.);
        std::thread::yield_now();
    }
    assert!(app.ui.clock() - start < 0.150);
    let tree = app.ui.accessibility_json();
    message(&tree, SAVED, "Dream state updated.");
    assert_eq!(input(&tree, SESSIONS), Some("24"));
    assert_eq!(app.commits(), [card(24, 60)]);
    app.ui.frame(0.200);
    assert_eq!(app.commits(), [card(24, 60)]);
}

#[test]
fn both_nondefault_thresholds_load_selected_and_can_be_swapped_in_one_write() {
    for (before, selected, label, next, after) in [
        ("minimal", MINIMAL, "Minimal — tags only", LUSH, "lush"),
        ("lush", LUSH, "Lush — most sessions", MINIMAL, "minimal"),
    ] {
        let mut expected = card(4, 60);
        expected["extensions"]["airi"]["dreamState"]["journalingThreshold"] = json!(before);
        let mut app = Signals::new(expected.clone());
        app.wait_for(selected);
        let tree = app.ui.accessibility_json();
        message(&tree, selected, label);
        assert!(state(&tree, selected, "selected"));
        assert!(!state(&tree, next, "selected"));
        app.press(next);
        app.saved();
        let tree = app.ui.accessibility_json();
        assert!(!state(&tree, selected, "selected"));
        assert!(state(&tree, next, "selected"));
        expected["extensions"]["airi"]["dreamState"]["journalingThreshold"] = json!(after);
        assert_eq!(app.commits(), [expected]);
    }
}

#[test]
fn unknown_threshold_displays_balanced_without_overwriting_the_stored_choice() {
    let mut app = Signals::at_hub(card(4, 60));
    let mut dense = card(4, 60);
    dense["extensions"]["airi"]["dreamState"]["journalingThreshold"] = json!("dense");
    app.db()
        .execute("UPDATE cards SET document=?1", [dense.to_string()])
        .unwrap();
    app.press(ROUTE);
    app.wait_for(BALANCED);
    let tree = app.ui.accessibility_json();
    message(&tree, BALANCED, "Balanced — significant moments");
    assert!(state(&tree, BALANCED, "selected"));
    assert!(!state(&tree, LUSH, "selected"));
    assert!(!state(&tree, MINIMAL, "selected"));
    assert_eq!(app.commits(), [dense.clone()]);
    app.press(ENABLED);
    app.saved();
    dense["extensions"]["airi"]["dreamState"]["enabled"] = json!(true);
    assert_eq!(stored(&app.handle(), &app.id), dense);
}

#[test]
fn refresh_failure_retains_a_successful_enable_and_retry_does_not_rewrite() {
    let mut app = Signals::loaded();
    let db = app.db();
    // Corrupt only the listing read after the real document update commits.
    db.execute_batch(
        "CREATE TRIGGER fail_readback AFTER UPDATE OF document ON cards
         BEGIN UPDATE cards SET name=CAST(X'FF' AS TEXT) WHERE id=NEW.id; END;",
    )
    .unwrap();
    app.press(ENABLED);
    app.wait_for("dream-sync-warning");
    let tree = app.ui.accessibility_json();
    message(&tree, "dream-sync-warning", "Saved, but could not refresh");
    message(&tree, SAVED, "Dream state updated.");
    assert!(node(&tree, "dream-save-error").is_none());
    assert!(node(&tree, "dream-reload").is_some());
    assert!(state(&tree, ENABLED, "checked"));
    assert!(!state(&tree, ENABLED, "disabled"));
    assert!(!tree.to_string().contains("private-extra"));
    let mut saved = card(4, 60);
    saved["extensions"]["airi"]["dreamState"]["enabled"] = json!(true);
    assert_eq!(app.commits(), [saved.clone()]);
    db.execute_batch("DROP TRIGGER fail_readback; UPDATE cards SET name='Test Card';")
        .unwrap();
    app.press("dream-reload");
    app.until(|ui| node(&ui.accessibility_json(), "dream-sync-warning").is_none());
    let tree = app.ui.accessibility_json();
    message(&tree, SAVED, "Dream state updated.");
    assert!(state(&tree, ENABLED, "checked"));
    assert!(!state(&tree, ENABLED, "disabled"));
    assert_eq!(app.commits(), [saved]);
    app.press(ENABLED);
    app.saved();
    assert_eq!(stored(&app.handle(), &app.id), card(4, 60));
}

#[test]
fn failed_edits_survive_back_but_retry_cannot_overwrite_a_competing_change() {
    let mut app = Signals::loaded();
    app.reject_writes();
    app.replace(SESSIONS, "9");
    app.ui.frame(0.200);
    app.wait_for("dream-retry");
    let tree = app.ui.accessibility_json();
    message(&tree, "dream-save-error", "Could not save Memory Signals.");
    assert!(node(&tree, SAVED).is_none());
    assert!(node(&tree, "dream-sync-warning").is_none());
    assert!(!tree.to_string().contains("private-write-detail"));
    assert_eq!(input(&tree, SESSIONS), Some("9"));
    app.replace(TIMEOUT, "90");
    app.ui.frame(0.200);
    app.press("dream-retry");
    app.wait_for("dream-retry");
    let tree = app.ui.accessibility_json();
    assert!(node(&tree, "dream-save-error").is_some());
    assert_eq!(input(&tree, SESSIONS), Some("9"));
    assert_eq!(input(&tree, TIMEOUT), Some("90"));
    assert!(app.commits().is_empty());
    app.press("settings-back");
    app.db().execute_batch("DROP TRIGGER reject_dream").unwrap();
    run(app
        .handle()
        .update_card(&app.id, None, card(7, 60).to_string()))
    .unwrap();
    app.press(ROUTE);
    app.wait_for("dream-retry");
    app.press("dream-retry");
    app.wait_for("dream-discard");
    let tree = app.ui.accessibility_json();
    assert!(node(&tree, "dream-retry").is_none());
    assert_eq!(input(&tree, SESSIONS), Some("9"));
    assert_eq!(input(&tree, TIMEOUT), Some("90"));
    app.press("dream-discard");
    app.until(|ui| input(&ui.accessibility_json(), SESSIONS) == Some("7"));
    assert_eq!(input(&app.ui.accessibility_json(), TIMEOUT), Some("60"));
    assert_eq!(app.commits(), [card(7, 60)]);
}

#[test]
fn a_held_threshold_cannot_overwrite_an_unseen_revision_merged_by_a_numeric_save() {
    let mut app = Signals::loaded();
    app.replace(SESSIONS, "9");
    app.ui.update(|_, tx| tx.scroll_into_view(LUSH));
    app.ui.frame(DT);
    let (x, y) = app.ui.find(LUSH).unwrap();
    app.ui.pointer_down(x, y);
    app.ui.frame(DT);
    assert!(app.ui.pressing());
    // Change only the backing revision, not the displayed Balanced selection.
    let mut external = card(4, 60);
    external["extensions"]["airi"]["dreamState"]["journalingThreshold"] = json!("dense");
    app.db()
        .execute("UPDATE cards SET document=?1", [external.to_string()])
        .unwrap();
    app.ui.frame(0.200);
    app.saved();
    app.ui.pointer_up(x, y);
    app.ui.frame(DT);
    assert!(state(&app.ui.accessibility_json(), BALANCED, "selected"));
    let mut merged = external.clone();
    merged["extensions"]["airi"]["dreamState"]["maxSessionsPerDay"] = json!(9);
    assert_eq!(app.commits(), [external, merged.clone()]);
    app.press(LUSH);
    app.saved();
    merged["extensions"]["airi"]["dreamState"]["journalingThreshold"] = json!("lush");
    assert_eq!(stored(&app.handle(), &app.id), merged);
}

#[test]
fn held_switch_never_enables_the_replacement_character() {
    let mut app = Signals::loaded();
    let handle = app.handle();
    let other = run(handle.create_card("Other", card(7, 80).to_string())).unwrap();
    let (x, y) = app.ui.find(ENABLED).unwrap();
    app.ui.pointer_down(x, y);
    app.ui.frame(DT);
    assert!(app.ui.pressing());
    let active = other.id.clone();
    run(handle.update::<CardsSettings>(move |c| c.active_card_id = active)).unwrap();
    app.until(|ui| input(&ui.accessibility_json(), SESSIONS) == Some("7"));
    app.ui.pointer_up(x, y);
    app.ui.frame(DT);
    assert!(!state(&app.ui.accessibility_json(), ENABLED, "checked"));
    assert!(app.commits().is_empty());
    assert_eq!(stored(&handle, &app.id), card(4, 60));
    app.id = other.id;
    app.press(ENABLED);
    app.saved();
    let mut expected = card(7, 80);
    expected["extensions"]["airi"]["dreamState"]["enabled"] = json!(true);
    assert_eq!(app.commits(), [expected]);
}

#[test]
fn rapid_edits_commit_nine_sessions_and_ninety_minutes_together() {
    let mut app = Signals::loaded();
    let start = app.ui.clock();
    app.replace(SESSIONS, "9");
    app.replace(TIMEOUT, "90");
    assert!(app.ui.clock() - start < 0.150);
    assert!(app.commits().is_empty());
    app.ui.frame(0.200);
    app.wait_for("dream-save-status");
    assert_eq!(app.commits(), [card(9, 90)]);
    assert_eq!(stored(&app.handle(), &app.id), card(9, 90));
}

#[test]
fn back_before_debounce_flushes_nine_sessions_exactly_once() {
    let mut app = Signals::loaded();
    let mut events = app.handle().subscribe();
    let start = app.ui.clock();
    app.replace(SESSIONS, "9");
    assert!(app.commits().is_empty());
    app.press("settings-back");
    assert!(app.ui.clock() - start < 0.150);
    assert!(node(&app.ui.accessibility_json(), ROUTE).is_some());
    // Do not advance the UI clock until the write lands: a surviving timer
    // cannot substitute for flushing when Back dismissed the editor.
    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !matches!(events.recv().await.unwrap(), AppEvent::CardsChanged) {}
        })
        .await
        .expect("Back did not flush the edit");
    });
    assert_eq!(app.commits(), [card(9, 60)]);
    app.ui.frame(0.200);
    app.press(ROUTE);
    app.wait_for(SESSIONS);
    assert_eq!(input(&app.ui.accessibility_json(), SESSIONS), Some("9"));
    assert_eq!(app.commits(), [card(9, 60)]);
    assert_eq!(stored(&app.handle(), &app.id), card(9, 60));
}

#[test]
fn quit_drains_a_later_timeout_edit_behind_a_blocked_sessions_write() {
    let mut app = Signals::loaded();
    let db = app.db();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    app.replace(SESSIONS, "9");
    app.ui.frame(0.200);
    app.wait_for("dream-saving");
    let start = app.ui.clock();
    app.replace(TIMEOUT, "90");
    let ownership = std::fs::File::options()
        .read(true)
        .write(true)
        .open(app.paths.data.join("anima.lock"))
        .unwrap();
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    assert!(app.ui.clock() - start < 0.150);
    assert!(app.ui.state.runtime_handle().is_some());
    db.execute_batch("COMMIT").unwrap();
    drop(db);
    app.until(|ui| {
        assert!(ui.find("retry-close").is_none(), "profile shutdown failed");
        if ui.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(std::fs::TryLockError::Error(error)) => panic!("profile lock failed: {error}"),
        }
    });
    drop(ownership);
    let reopened = Profile::open(app.paths.clone()).expect("Quit did not release the profile");
    assert_eq!(stored(&reopened.handle(), &app.id), card(9, 90));
    assert_eq!(app.commits(), [card(9, 60), card(9, 90)]);
}

#[test]
fn rejection_after_back_and_quit_retains_both_edits_for_an_explicit_retry() {
    let mut app = Signals::loaded();
    let db = app.db();
    db.execute_batch(
        "CREATE TRIGGER reject_dream BEFORE UPDATE ON cards
         BEGIN SELECT RAISE(ABORT, 'private-write-detail'); END; BEGIN IMMEDIATE;",
    )
    .unwrap();
    app.replace(SESSIONS, "9");
    app.replace(TIMEOUT, "90");
    app.press("settings-back");
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    db.execute_batch("COMMIT").unwrap();
    app.wait_for("dream-retry");
    let tree = app.ui.accessibility_json();
    assert_eq!(input(&tree, SESSIONS), Some("9"));
    assert_eq!(input(&tree, TIMEOUT), Some("90"));
    assert!(node(&tree, "dream-save-error").is_some());
    assert!(node(&tree, "dream-save-status").is_none());
    assert!(!tree.to_string().contains("private-write-detail"));
    assert!(!tree.to_string().contains("private-extra"));
    db.execute_batch("DROP TRIGGER reject_dream").unwrap();
    app.ui.frame(0.200);
    assert!(app.commits().is_empty());
    app.press("dream-retry");
    app.wait_for("dream-save-status");
    assert_eq!(app.commits(), [card(9, 90)]);
}

#[test]
fn changing_character_before_flush_never_retargets_the_pending_draft() {
    let mut app = Signals::loaded();
    let handle = app.handle();
    let other = run(handle.create_card("Other", card(7, 80).to_string())).unwrap();
    app.replace(SESSIONS, "9");
    let id = other.id.clone();
    run(handle.update::<CardsSettings>(move |c| c.active_card_id = id)).unwrap();
    app.ui.frame(0.200);
    app.wait_for("dream-discard");
    let tree = app.ui.accessibility_json();
    assert_eq!(input(&tree, SESSIONS), Some("9"));
    assert!(node(&tree, "dream-retry").is_none());
    app.press("dream-discard");
    app.until(|ui| input(&ui.accessibility_json(), SESSIONS) == Some("7"));
    assert!(app.commits().is_empty());
    assert_eq!(stored(&handle, &app.id), card(4, 60));
    assert_eq!(stored(&handle, &other.id), card(7, 80));
}

#[test]
fn invalid_stored_limit_never_becomes_an_editable_default() {
    let mut app = Signals::new(card(25, 60));
    app.wait_for("dream-load-error");
    let tree = app.ui.accessibility_json();
    assert!(node(&tree, SESSIONS).is_none());
    assert!(node(&tree, "dream-state-enabled").is_none());
    assert!(!tree.to_string().contains("private-extra"));
    app.press("settings-back");
    assert!(app.commits().is_empty());
    assert_eq!(stored(&app.handle(), &app.id), card(25, 60));
}

#[test]
fn switches_threshold_and_clamped_limits_survive_submit_and_reset() {
    let mut app = Signals::loaded();
    app.press("dream-state-enabled");
    app.press("dream-journaling-threshold-lush");
    app.press("dream-strict-afk");
    app.replace(SESSIONS, "999");
    app.replace(TIMEOUT, "9999");
    app.replace(TURNS, "101");
    app.ui.key(KeyEvent::from(Key::Enter));
    app.ui.frame(DT);
    let tree = app.ui.accessibility_json();
    assert_eq!(input(&tree, SESSIONS), Some("24"));
    assert_eq!(input(&tree, TIMEOUT), Some("1440"));
    assert_eq!(input(&tree, TURNS), Some("100"));
    app.wait_for("dream-save-status");
    let mut expected = card(24, 1440);
    let dream = &mut expected["extensions"]["airi"]["dreamState"];
    dream["enabled"] = json!(true);
    dream["strictAfkGating"] = json!(false);
    dream["journalingThreshold"] = json!("lush");
    dream["minConversationTurns"] = json!(100);
    assert_eq!(stored(&app.handle(), &app.id), expected);
    app.replace(SESSIONS, "0");
    app.ui.frame(0.200);
    app.wait_for("dream-save-status");
    expected["extensions"]["airi"]["dreamState"]["maxSessionsPerDay"] = json!(4);
    assert_eq!(stored(&app.handle(), &app.id), expected);
    assert_eq!(input(&app.ui.accessibility_json(), SESSIONS), Some("4"));
}
