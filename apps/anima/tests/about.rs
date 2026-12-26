// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant, SystemTime};

use anima_app::{Screen, State, test_app_with_runtime};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use rune::rune_json::Value;
use rune::{Env, Runtime};
use tokio::sync::broadcast::error::TryRecvError;

const SIZE: (f32, f32) = (920., 1200.);
const DT: f64 = 1. / 60.;

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn press(ui: &mut Runtime<State>, key: &str) {
    ui.update(|_, tx| tx.scroll_into_view(key));
    ui.frame(DT);
    ui.click(key);
}

fn check(ui: &mut Runtime<State>, key: &str) -> Value {
    press(ui, "about-health-check");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        let tree = ui.accessibility_json();
        if node(&tree, key).is_some() {
            return tree;
        }
        assert!(Instant::now() < deadline, "profile check did not settle");
        std::thread::yield_now();
    }
}

fn assert_idle(ui: &Runtime<State>) {
    let tree = ui.accessibility_json();
    assert!(node(&tree, "about-health-check").is_some());
    for key in [
        "about-health-checking",
        "about-health-result",
        "about-health-error",
    ] {
        assert!(
            node(&tree, key).is_none(),
            "unexpected profile check state: {key}"
        );
    }
}

#[test]
fn local_check_reads_current_counts_and_timing_privately_without_notifying() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let workers = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let profile = workers.block_on(async { Profile::open(paths.clone()).unwrap() });
    let handle = profile.handle();
    workers.block_on(handle.skip_onboarding()).unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch(
        r#"INSERT INTO providers (id, kind, config, enabled, updated_at, label)
             VALUES ('openai', 'open-ai-compatible', '{"api_key":"private-credential"}', 0, 1, 'private-account');
           INSERT INTO sessions (id, title, created_at, updated_at) VALUES
             ('private-first', 'private-title', 1, 1), ('private-second', 'private-other', 2, 2);
           INSERT INTO messages (id, session_id, role, content, created_at) VALUES
             ('private-one', 'private-first', 'user', 'private-text', 1),
             ('private-two', 'private-first', 'assistant', 'private-reply', 2),
             ('private-three', 'private-second', 'user', 'private-followup', 3);"#,
    )
    .unwrap();
    let mut ui = test_app_with_runtime("settings", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.);
    press(&mut ui, "settings-route-area-about");
    assert_eq!(ui.state.screen, Screen::About);
    assert_idle(&ui);

    let start = SystemTime::now();
    let tree = check(&mut ui, "about-health-result");
    let result = node(&tree, "about-health-result").unwrap();
    assert_eq!(result.get("role").and_then(Value::as_str), Some("status"));
    let report = result.get("name").and_then(Value::as_str).unwrap();
    assert!(report.contains("Local profile readable"));
    assert!(report.contains(concat!("Anima package: ", env!("CARGO_PKG_VERSION"))));
    assert!(report.contains("Sessions: 2"));
    assert!(report.contains("Messages: 3"));
    let mut clock = report
        .split_once("Checked at: ")
        .unwrap()
        .1
        .split_once(" UTC")
        .unwrap()
        .0
        .split(':');
    let [hour, minute, second]: [u8; 3] =
        std::array::from_fn(|_| clock.next().unwrap().parse().unwrap());
    assert!(hour < 24 && minute < 60 && second < 60 && clock.next().is_none());
    let uptime: f64 = report
        .split_once("Profile uptime: ")
        .unwrap()
        .1
        .trim_end_matches(" s")
        .parse()
        .unwrap();
    assert!(uptime >= 0.0);
    assert!(tree.to_string().contains("Version: "));
    let private = |text: &str| {
        text.contains("private-")
            || text.contains(root.path().to_str().unwrap())
            || text.contains("api_key")
            || text.contains("airi.sqlite")
    };
    assert!(!private(&tree.to_string()));

    // The same user action and an independent read of the unchanged profile
    // must not publish a spurious invalidation to other windows.
    let mut events = handle.subscribe();
    check(&mut ui, "about-health-result");
    let snapshot = workers.block_on(handle.profile_health()).unwrap();
    assert_eq!((snapshot.sessions, snapshot.messages), (2, 3));
    assert!(snapshot.checked_at >= start && snapshot.checked_at <= SystemTime::now());
    assert!(uptime <= snapshot.uptime.as_secs_f64() + 0.001);
    assert!(!private(&format!("{snapshot:?}")));
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));

    db.execute_batch("ALTER TABLE messages RENAME TO private_messages")
        .unwrap();
    let failed = check(&mut ui, "about-health-error");
    let alert = node(&failed, "about-health-error").unwrap();
    assert_eq!(alert.get("role").and_then(Value::as_str), Some("alert"));
    assert_eq!(
        alert.get("name").and_then(Value::as_str),
        Some("Could not read local chat counts. Try again.")
    );
    assert!(node(&failed, "about-health-result").is_none());
    assert!(!private(&failed.to_string()));
    db.execute_batch(
        "ALTER TABLE private_messages RENAME TO messages;
         DELETE FROM messages WHERE session_id = 'private-first';",
    )
    .unwrap();
    let retry = check(&mut ui, "about-health-result");
    assert!(
        node(&retry, "about-health-result")
            .unwrap()
            .to_string()
            .contains("Messages: 1")
    );
    assert!(node(&retry, "about-health-error").is_none());

    press(&mut ui, "about-notices");
    assert!(node(&ui.accessibility_json(), "about-distribution").is_some());
    ui.click("settings-back");
    assert_idle(&ui);
    check(&mut ui, "about-health-result");
    ui.click("settings-back");
    assert_eq!(ui.state.screen, Screen::Settings);
    press(&mut ui, "settings-route-area-about");
    assert_idle(&ui);
    assert!(ui.take_url_requests().is_empty());
}
