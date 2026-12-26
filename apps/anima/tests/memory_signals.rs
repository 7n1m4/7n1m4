// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::CardsSettings;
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

fn card(sessions: u32, minutes: u32) -> Json {
    json!({
        "name":"Test Card", "description":"Observatory", "extensions": {
            "vendor":{"keep":"private-extra"}, "airi": {
                "dreamState": {
                    "enabled":false, "journalingThreshold":"balanced", "strictAfkGating":true,
                    "maxSessionsPerDay":sessions, "sessionTimeoutMinutes":minutes,
                    "minConversationTurns":4, "dailyRunCount":2, "futureKey":"keep"
                }
            }
        }
    })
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
        let mut app = Self {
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
        app.press(ROUTE);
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
