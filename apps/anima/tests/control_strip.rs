// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{
    CaptionsSettings, CardsSettings, ControlStripButton, ControlStripDockedEdge as Edge,
    ControlStripSettings as Strip, SettingsSection,
};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value as Json, json};
use std::time::{Duration, Instant};

const SIZE: (f32, f32) = (820.0, 1120.0);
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

fn state(tree: &Value, key: &str, name: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(name)))
}

fn keys(tree: &Value, keep: fn(&str) -> bool) -> Vec<&str> {
    fn collect<'a>(tree: &'a Value, keep: fn(&str) -> bool, out: &mut Vec<&'a str>) {
        if let Some(key) = tree.get("key").and_then(Value::as_str).filter(|k| keep(k)) {
            out.push(key);
        }
        if let Some(children) = tree.get("children").and_then(Value::as_array) {
            for child in children {
                collect(child, keep, out);
            }
        }
    }
    let mut out = Vec::new();
    collect(tree, keep, &mut out);
    out
}

fn dock(tree: &Value) -> Vec<&str> {
    keys(tree, |key| {
        matches!(
            key,
            "stage-grip"
                | "stage-visibility"
                | "stage-caption-toggle"
                | "stage-chat"
                | "stage-mic"
                | "stage-actor"
                | "stage-scenes"
                | "stage-open-settings"
                | "stage-edit"
                | "stage-collapse"
                | "stage-more"
                | "stage-expand"
        )
    })
}

fn until(ui: &mut Runtime<State>, target: &str, ready: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        let tree = ui.accessibility_json();
        if ready(&tree) {
            return tree;
        }
        assert!(Instant::now() < deadline, "did not reach {target}");
        std::thread::yield_now();
    }
}

fn wait_for(ui: &mut Runtime<State>, key: &str) -> Value {
    until(ui, key, |tree| node(tree, key).is_some())
}

fn press(ui: &mut Runtime<State>, key: &'static str) {
    ui.update(move |_, tx| tx.scroll_into_view(key));
    ui.frame(DT);
    ui.click(key);
}

fn tint(tree: &Value) -> &str {
    let field = node(tree, "strip-tint").unwrap();
    node(field, "input")
        .unwrap()
        .get("value")
        .unwrap()
        .as_str()
        .unwrap()
}

fn replace_tint(ui: &mut Runtime<State>, value: &str) -> Value {
    ui.update(|_, tx| {
        tx.scroll_into_view("strip-tint");
        tx.focus("strip-tint", true);
    });
    ui.frame(DT);
    ui.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        },
    });
    ui.key(KeyEvent::from(Key::Text(value.into())));
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert_eq!(tint(&tree), value);
    tree
}

fn editor(ui: &mut Runtime<State>) -> Value {
    ui.click("stage-more");
    press(ui, "stage-edit-controls");
    wait_for(ui, "strip-save")
}

fn save(ui: &mut Runtime<State>) -> Value {
    press(ui, "strip-save");
    let tree = wait_for(ui, "strip-saved");
    assert_eq!(
        node(&tree, "strip-saved")
            .unwrap()
            .get("role")
            .and_then(Value::as_str),
        Some("status")
    );
    assert!(tree.to_string().contains("Stage controls saved."));
    assert!(state(&tree, "strip-save", "disabled"));
    assert!(node(&tree, "strip-error").is_none());
    tree
}

fn button(id: &str, enabled: bool) -> ControlStripButton {
    ControlStripButton {
        id: id.into(),
        label: format!("Custom {id}"),
        icon: format!("icon-{id}"),
        enabled,
    }
}

fn executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

// Seed the legacy stored shape before opening the profile. None means no row,
// not a persisted JSON null (which must never become writable defaults).
fn seeded(source: Option<Json>) -> (tempfile::TempDir, ProfilePaths, Profile) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    if let Some(source) = source {
        std::fs::create_dir_all(&paths.data).unwrap();
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        SettingsRepo::new(db).set(Strip::KEY, &source).unwrap();
    }
    let profile = Profile::open(paths.clone()).unwrap();
    executor()
        .block_on(profile.handle().skip_onboarding())
        .unwrap();
    (root, paths, profile)
}

fn raw_strip(paths: &ProfilePaths) -> Json {
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let value: String = db
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [Strip::KEY],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&value).unwrap()
}

fn rows(strip: &Json) -> Vec<(&str, bool)> {
    strip["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["id"].as_str().unwrap(),
                row["enabled"].as_bool().unwrap(),
            )
        })
        .collect()
}

fn quit_and_reopen(ui: &mut Runtime<State>, paths: &ProfilePaths) -> Profile {
    // Closing hides the handle before the writer releases its ownership lock.
    let ownership = std::fs::File::options()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    ui.request_quit(rune::QuitReason::User);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        assert!(ui.find("retry-close").is_none(), "profile shutdown failed");
        if ui.state.runtime_handle().is_none() {
            match ownership.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {}
                Err(std::fs::TryLockError::Error(error)) => panic!("profile lock failed: {error}"),
            }
        }
        assert!(Instant::now() < deadline, "profile did not close");
        std::thread::yield_now();
    }
    drop(ownership);
    Profile::open(paths.clone()).expect("could not reopen the saved dock profile")
}

fn stage(profile: Profile) -> Runtime<State> {
    let mut ui = test_app_with_runtime("stage", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut ui, "stage-choose-model");
    ui
}

fn saved(ui: &Runtime<State>) -> Strip {
    executor()
        .block_on(ui.state.runtime_handle().unwrap().settings::<Strip>())
        .unwrap()
}

#[test]
fn compact_defaults_move_by_identity_and_cancel_without_writing() {
    let mut ui = test_app("stage", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    let tree = wait_for(&mut ui, "stage-choose-model");
    let compact = ["stage-grip", "stage-mic", "stage-chat", "stage-more"];
    assert_eq!(dock(&tree), compact);
    let before = saved(&ui);
    let tree = editor(&mut ui);
    assert!(state(&tree, "strip-edge-right", "selected"));
    assert!(state(&tree, "strip-toggle-mic", "checked"));
    assert!(state(&tree, "strip-toggle-chat", "checked"));
    assert!(!state(&tree, "strip-toggle-stage", "checked"));
    assert!(!state(&tree, "strip-toggle-caption", "checked"));
    assert!(state(&tree, "strip-up-mic", "disabled"));
    assert!(state(&tree, "strip-down-collapse", "disabled"));
    let choices = keys(&tree, |k| k.starts_with("strip-toggle-"));
    assert_eq!(
        choices,
        [
            "strip-toggle-mic",
            "strip-toggle-chat",
            "strip-toggle-stage",
            "strip-toggle-caption",
            "strip-toggle-actor",
            "strip-toggle-stage-atmosphere",
            "strip-toggle-settings",
            "strip-toggle-edit",
            "strip-toggle-collapse"
        ]
    );
    press(&mut ui, "strip-up-mic");
    press(&mut ui, "strip-down-collapse");
    assert!(state(&ui.accessibility_json(), "strip-save", "disabled"));
    press(&mut ui, "strip-up-chat");
    let tree = ui.accessibility_json();
    assert!(state(&tree, "strip-up-chat", "disabled"));
    assert_eq!(
        &keys(&tree, |k| k.starts_with("strip-toggle-"))[..2],
        ["strip-toggle-chat", "strip-toggle-mic"]
    );
    press(&mut ui, "strip-down-chat");
    let tree = ui.accessibility_json();
    assert_eq!(keys(&tree, |k| k.starts_with("strip-toggle-")), choices);
    assert!(state(&tree, "strip-save", "disabled"));
    press(&mut ui, "strip-toggle-stage");
    press(&mut ui, "strip-up-stage");
    press(&mut ui, "strip-edge-left");
    press(&mut ui, "strip-collapsed");
    press(&mut ui, "strip-cancel");
    assert_eq!(dock(&wait_for(&mut ui, "stage-more")), compact);
    assert_eq!(saved(&ui), before);

    let tree = editor(&mut ui);
    assert!(state(&tree, "strip-edge-right", "selected"));
    assert!(!state(&tree, "strip-collapsed", "checked"));
    assert!(!state(&tree, "strip-toggle-stage", "checked"));
    press(&mut ui, "strip-toggle-stage");
    press(&mut ui, "strip-up-stage");
    press(&mut ui, "strip-toggle-caption");
    save(&mut ui);
    ui.click("settings-back");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-caption-toggle")),
        [
            "stage-grip",
            "stage-mic",
            "stage-visibility",
            "stage-chat",
            "stage-caption-toggle",
            "stage-more"
        ]
    );
}

#[test]
fn retired_controls_keep_the_old_default_dock_compact_and_survive_layout_edits() {
    let mut source = json!(Strip::default());
    let retired = [
        "gemini-session",
        "gemini-witness",
        "gemini-frequency",
        "gemini-tts",
        "gemini-voice",
        "gemini-schedule",
        "gemini-grounding",
    ];
    for (index, id) in retired.into_iter().enumerate() {
        source["buttons"].as_array_mut().unwrap().insert(
            index + 2,
            json!({
                "id":id, "label":"Retired control", "icon":"old-icon",
                "enabled":true, "extension":{"position":index}
            }),
        );
        source["enabledButtons"][id] = json!(true);
    }
    let (_root, paths, profile) = seeded(Some(source.clone()));
    let mut ui = stage(profile);
    let compact = ["stage-grip", "stage-mic", "stage-chat", "stage-more"];
    assert_eq!(dock(&ui.accessibility_json()), compact);
    let tree = editor(&mut ui);
    assert!(state(&tree, "strip-toggle-mic", "checked"));
    assert!(state(&tree, "strip-toggle-chat", "checked"));
    assert!(!state(&tree, "strip-toggle-caption", "checked"));
    assert!(!tree.to_string().contains("Retired control"));
    for id in retired {
        assert!(node(&tree, &format!("strip-toggle-{id}")).is_none());
    }
    press(&mut ui, "strip-edge-left");
    save(&mut ui);
    source["dockedEdge"] = json!("left");
    assert_eq!(raw_strip(&paths), source);
    ui.click("settings-back");
    assert_eq!(dock(&wait_for(&mut ui, "stage-more")), compact);
    editor(&mut ui);
    press(&mut ui, "strip-toggle-caption");
    save(&mut ui);
    let saved = raw_strip(&paths);
    for (index, id) in retired.into_iter().enumerate() {
        assert_eq!(saved["buttons"][index + 2], source["buttons"][index + 2]);
        assert_eq!(saved["enabledButtons"][id], true);
    }
    let reopened = quit_and_reopen(&mut ui, &paths);
    drop(ui);
    let mut ui = stage(reopened);
    let tree = wait_for(&mut ui, "stage-caption-toggle");
    assert_eq!(
        dock(&tree),
        [
            "stage-grip",
            "stage-mic",
            "stage-chat",
            "stage-caption-toggle",
            "stage-more"
        ]
    );
    assert!(!tree.to_string().contains("Retired control"));
}

#[test]
fn sparse_stage_and_caption_catalog_completes_hidden_rows_without_losing_order() {
    let size = (390., 844.);
    let mut ui = test_app("stage", size).headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    wait_for(&mut ui, "stage-choose-model");
    let handle = ui.state.runtime_handle().unwrap();
    executor()
        .block_on(handle.update::<Strip>(|strip| {
            strip.buttons = vec![button("stage", true), button("caption", true)];
        }))
        .unwrap();
    let tree = wait_for(&mut ui, "stage-caption-toggle");
    assert_eq!(
        dock(&tree),
        [
            "stage-grip",
            "stage-visibility",
            "stage-caption-toggle",
            "stage-more"
        ]
    );
    editor(&mut ui);
    for key in ["strip-toggle-stage", "strip-up-stage", "strip-down-stage"] {
        let action = ui
            .elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .unwrap();
        let [x, _, width, height] = action.rect;
        assert!(
            x >= 0. && x + width <= size.0 && width >= 48. && height >= 48.,
            "{key} must fit the narrow view"
        );
    }
    for key in [
        "strip-toggle-stage",
        "strip-toggle-chat",
        "strip-toggle-stage-atmosphere",
    ] {
        press(&mut ui, key);
        press(&mut ui, key);
    }
    assert!(state(&ui.accessibility_json(), "strip-save", "disabled"));
    press(&mut ui, "strip-toggle-caption");
    press(&mut ui, "strip-edge-top");
    save(&mut ui);
    let strip = saved(&ui);
    assert_eq!(strip.docked_edge, Edge::Top);
    assert_eq!(
        strip
            .buttons
            .iter()
            .map(|b| (b.id.as_str(), b.enabled))
            .collect::<Vec<_>>(),
        [
            ("stage", true),
            ("caption", false),
            ("chat", false),
            ("actor", false),
            ("mic", false),
            ("stage-atmosphere", false),
            ("settings", false),
            ("edit", false),
            ("collapse", false),
        ]
    );
    ui.click("settings-back");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-visibility")),
        ["stage-grip", "stage-visibility", "stage-more"]
    );
    let tree = editor(&mut ui);
    assert!(state(&tree, "strip-edge-top", "selected"));
    assert!(!state(&tree, "strip-toggle-caption", "checked"));
    press(&mut ui, "strip-edge-bottom");
    save(&mut ui);
    let moved = saved(&ui);
    assert_eq!(moved.docked_edge, Edge::Bottom);
    assert_eq!(moved.buttons, strip.buttons);
}
#[test]
fn left_collapsed_and_disabled_caption_survive_profile_reopen_and_expand() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let worker = executor();
    worker.block_on(profile.handle().skip_onboarding()).unwrap();
    worker
        .block_on(profile.handle().update::<Strip>(|strip| {
            strip.buttons = vec![
                button("stage", true),
                button("caption", true),
                button("chat", true),
                button("actor", false),
                button("mic", false),
                button("atmosphere", false),
            ];
        }))
        .unwrap();
    let mut ui = stage(profile);
    let tree = wait_for(&mut ui, "stage-caption-toggle");
    assert_eq!(
        dock(&tree),
        [
            "stage-grip",
            "stage-visibility",
            "stage-caption-toggle",
            "stage-chat",
            "stage-more"
        ]
    );
    for key in ["stage-visibility", "stage-caption-toggle", "stage-chat"] {
        let button = node(&tree, key).unwrap();
        assert!(
            button
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| !name.is_empty())
        );
    }
    editor(&mut ui);
    press(&mut ui, "strip-edge-left");
    press(&mut ui, "strip-collapsed");
    press(&mut ui, "strip-toggle-caption");
    save(&mut ui);
    let reopened = quit_and_reopen(&mut ui, &paths);
    drop(ui);
    let strip = worker
        .block_on(reopened.handle().settings::<Strip>())
        .unwrap();
    assert_eq!(strip.docked_edge, Edge::Left);
    assert!(strip.collapsed);
    assert_eq!(
        strip
            .buttons
            .iter()
            .map(|b| (b.id.as_str(), b.enabled))
            .collect::<Vec<_>>(),
        [
            ("stage", true),
            ("caption", false),
            ("chat", true),
            ("actor", false),
            ("mic", false),
            ("atmosphere", false),
            ("settings", false),
            ("edit", false),
            ("collapse", false),
        ]
    );
    assert_eq!(strip.enabled_buttons.get("caption"), Some(&false));
    let mut ui = stage(reopened);
    let tree = wait_for(&mut ui, "stage-expand");
    assert_eq!(dock(&tree), ["stage-grip", "stage-expand"]);
    assert_eq!(
        node(&tree, "stage-expand")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Expand stage controls")
    );
    let (x, y) = ui.find("stage-expand").unwrap();
    assert!(x < SIZE.0 * 0.15 && (y - SIZE.1 / 2.0).abs() < 80.0);
    ui.update(|s, _| s.navigate(Screen::Settings));
    ui.frame(DT);
    press(&mut ui, "settings-route-stage-controls");
    let tree = wait_for(&mut ui, "strip-save");
    assert!(state(&tree, "strip-edge-left", "selected"));
    assert!(state(&tree, "strip-collapsed", "checked"));
    assert!(!state(&tree, "strip-toggle-caption", "checked"));
    press(&mut ui, "strip-cancel");
    wait_for(&mut ui, "settings-route-stage-controls");
    ui.click("settings-back");
    wait_for(&mut ui, "stage-expand");
    ui.click("stage-expand");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-chat")),
        ["stage-grip", "stage-visibility", "stage-chat", "stage-more"]
    );
    let expanded = saved(&ui);
    assert!(!expanded.collapsed);
    assert_eq!(expanded.docked_edge, Edge::Left);
    assert_eq!(expanded.buttons, strip.buttons);
}

#[test]
fn canonical_rows_reorder_without_losing_latest_metadata_overrides_or_favorites() {
    let root = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    let worker = executor();
    let handle = profile.handle();
    worker.block_on(handle.skip_onboarding()).unwrap();
    worker
        .block_on(handle.update::<Strip>(|strip| {
            strip.buttons = vec![
                button("chat", true),
                button("future", true),
                button("actor-characters", false),
                button("actor", true),
                button("caption", true),
                button("caption", true),
                button("mic", true),
                button("stage", true),
            ];
            strip.enabled_buttons.insert("caption".into(), false);
            strip.enabled_buttons.insert("future".into(), true);
        }))
        .unwrap();
    let mut ui = stage(profile);
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-visibility")),
        [
            "stage-grip",
            "stage-chat",
            "stage-mic",
            "stage-visibility",
            "stage-more"
        ]
    );
    let tree = editor(&mut ui);
    assert!(!tree.to_string().contains("future"));
    assert!(!state(&tree, "strip-toggle-caption", "checked"));
    assert!(!state(&tree, "strip-toggle-actor", "checked"));
    press(&mut ui, "strip-toggle-caption");
    press(&mut ui, "strip-toggle-actor");
    press(&mut ui, "strip-up-caption");
    press(&mut ui, "strip-up-caption");
    let concurrent = worker
        .block_on(handle.update::<Strip>(|strip| {
            strip.buttons[4].icon = "new-icon".into();
            strip.buttons[4].label = "New label".into();
            strip.buttons.push(button("another-future", false));
            strip.buttons_version = "next".into();
            strip.enabled_buttons.insert("chat".into(), false);
            strip.chat_open = true;
            strip.caption_open = true;
            strip.character_favorites_global = vec!["Mira".into()];
            strip
                .avatar_favorites_by_char
                .insert("Mira".into(), vec!["Portrait".into()]);
            strip.voice_favorites = vec!["local:voice".into()];
            strip.background_tint = "#315976".into();
            strip.docked_edge = Edge::Bottom;
        }))
        .unwrap();
    let tree = save(&mut ui);
    assert!(state(&tree, "strip-edge-bottom", "selected"));
    assert!(!state(&tree, "strip-toggle-chat", "checked"));
    let strip = saved(&ui);
    assert_eq!(strip.buttons_version, concurrent.buttons_version);
    assert_eq!(strip.buttons[0], concurrent.buttons[4]);
    assert_eq!(strip.buttons[1], concurrent.buttons[1]);
    assert_eq!(strip.buttons[2], concurrent.buttons[0]);
    assert_eq!(strip.buttons[3], button("actor-characters", true));
    assert!(strip.buttons.contains(&button("another-future", false)));
    assert_eq!(
        strip.buttons.iter().filter(|b| b.id == "caption").count(),
        1
    );
    assert!(!strip.buttons.iter().any(|b| b.id == "actor"));
    assert_eq!(strip.enabled_buttons.get("future"), Some(&true));
    assert_eq!(strip.enabled_buttons.get("chat"), Some(&false));
    assert_eq!(strip.enabled_buttons.get("caption"), Some(&true));
    assert!(strip.chat_open && strip.caption_open);
    assert_eq!(
        strip.character_favorites_global,
        concurrent.character_favorites_global
    );
    assert_eq!(
        strip.avatar_favorites_by_char,
        concurrent.avatar_favorites_by_char
    );
    assert_eq!(strip.voice_favorites, concurrent.voice_favorites);
    assert_eq!(strip.background_tint, concurrent.background_tint);
    assert_eq!(tint(&tree), "#315976");
    ui.click("settings-back");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-caption-toggle")),
        [
            "stage-grip",
            "stage-caption-toggle",
            "stage-actor",
            "stage-mic",
            "stage-visibility",
            "stage-more"
        ]
    );
    let (x, y) = ui.find("stage-grip").unwrap();
    assert!(y > SIZE.1 * 0.85 && x < SIZE.0 / 2.0);
}

#[test]
fn rejected_save_retains_the_draft_and_recovers_without_exposing_storage_errors() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    executor()
        .block_on(profile.handle().skip_onboarding())
        .unwrap();
    let mut ui = stage(profile);
    let before = saved(&ui);
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_strip BEFORE INSERT ON settings WHEN NEW.key = 'settings/control-strip' BEGIN SELECT RAISE(ABORT, 'private-sql-detail'); END").unwrap();
    editor(&mut ui);
    press(&mut ui, "strip-edge-left");
    press(&mut ui, "strip-collapsed");
    press(&mut ui, "strip-save");
    let tree = wait_for(&mut ui, "strip-error");
    assert_eq!(
        node(&tree, "strip-error")
            .unwrap()
            .get("role")
            .and_then(Value::as_str),
        Some("alert")
    );
    assert!(!tree.to_string().contains("private-sql-detail"));
    assert!(node(&tree, "strip-saved").is_none());
    assert!(state(&tree, "strip-edge-left", "selected"));
    assert!(state(&tree, "strip-collapsed", "checked"));
    assert!(!state(&tree, "strip-save", "disabled"));
    assert_eq!(saved(&ui), before);
    db.execute_batch("DROP TRIGGER reject_strip").unwrap();
    save(&mut ui);
    let strip = saved(&ui);
    assert_eq!(strip.docked_edge, Edge::Left);
    assert!(strip.collapsed);
    assert_eq!(strip.buttons, before.buttons);
    assert_eq!(strip.enabled_buttons, before.enabled_buttons);
    press(&mut ui, "strip-collapsed");
    assert!(node(&ui.accessibility_json(), "strip-saved").is_none());
    ui.key(KeyEvent::from(Key::Escape));
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-expand")),
        ["stage-grip", "stage-expand"]
    );
    ui.click("stage-expand");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-mic")),
        ["stage-grip", "stage-mic", "stage-chat", "stage-more"]
    );
}

#[test]
fn top_dock_collapses_and_reset_restores_compact_controls_even_from_an_empty_selection() {
    let root = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    let worker = executor();
    worker.block_on(profile.handle().skip_onboarding()).unwrap();
    worker
        .block_on(profile.handle().update::<Strip>(|strip| {
            strip.buttons = vec![
                button("layout", true),
                button("future", false),
                button("collapse", true),
            ];
            strip.docked_edge = Edge::Top;
            strip.enabled_buttons.insert("mic".into(), false);
        }))
        .unwrap();
    let mut ui = stage(profile);
    let tree = wait_for(&mut ui, "stage-edit");
    assert_eq!(
        dock(&tree),
        ["stage-grip", "stage-edit", "stage-collapse", "stage-more"]
    );
    let (x, y) = ui.find("stage-edit").unwrap();
    assert!(y < SIZE.1 * 0.15 && (x - SIZE.0 / 2.0).abs() < 80.0);
    ui.click("stage-collapse");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-expand")),
        ["stage-grip", "stage-expand"]
    );
    assert!(saved(&ui).collapsed);
    ui.click("stage-expand");
    wait_for(&mut ui, "stage-edit");
    ui.click("stage-edit");
    let tree = wait_for(&mut ui, "strip-save");
    assert!(state(&tree, "strip-edge-top", "selected"));
    press(&mut ui, "strip-toggle-edit");
    press(&mut ui, "strip-toggle-collapse");
    save(&mut ui);
    ui.click("settings-back");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-more")),
        ["stage-grip", "stage-more"]
    );
    editor(&mut ui);
    press(&mut ui, "strip-reset");
    let tree = ui.accessibility_json();
    assert!(state(&tree, "strip-edge-right", "selected"));
    assert!(!state(&tree, "strip-collapsed", "checked"));
    assert!(state(&tree, "strip-toggle-mic", "checked"));
    assert_eq!(saved(&ui).docked_edge, Edge::Top);
    save(&mut ui);
    ui.click("settings-back");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-mic")),
        ["stage-grip", "stage-mic", "stage-chat", "stage-more"]
    );
    assert!(saved(&ui).buttons.contains(&button("future", false)));
}

#[test]
fn live_collapse_replaces_the_expanded_dock_and_quit_detaches_the_old_window() {
    let (_root, paths, profile) = seeded(Some(json!({
        "dockedEdge": "left", "collapsed": false,
        "buttons": [{"id":"stage","enabled":true}, {"id":"caption","enabled":false}, {"id":"chat","enabled":true}]
    })));
    let mut ui = stage(profile);
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-visibility")),
        ["stage-grip", "stage-visibility", "stage-chat", "stage-more"]
    );
    assert!(ui.find("stage-visibility").unwrap().0 < SIZE.0 * 0.15);
    executor()
        .block_on(
            ui.state
                .runtime_handle()
                .unwrap()
                .update_control_strip(None, |s| {
                    s.docked_edge = Edge::Right;
                    s.collapsed = true;
                    s.buttons = vec![button("stage", true), button("caption", true)];
                }),
        )
        .unwrap();
    let tree = wait_for(&mut ui, "stage-expand");
    assert_eq!(dock(&tree), ["stage-grip", "stage-expand"]);
    assert_eq!(
        node(&tree, "stage-expand")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Expand stage controls")
    );
    assert!(ui.find("stage-expand").unwrap().0 > SIZE.0 * 0.85);

    let reopened = quit_and_reopen(&mut ui, &paths);
    executor()
        .block_on(reopened.handle().update::<Strip>(|s| s.collapsed = false))
        .unwrap();
    ui.frame(DT);
    assert!(ui.state.runtime_handle().is_none());
    assert!(node(&ui.accessibility_json(), "stage-controls").is_none());
    drop(ui);
    let mut current = stage(reopened);
    assert_eq!(
        dock(&wait_for(&mut current, "stage-caption-toggle")),
        [
            "stage-grip",
            "stage-visibility",
            "stage-caption-toggle",
            "stage-more"
        ]
    );
}

#[test]
fn explicit_expanded_stage_draft_survives_peer_collapse_until_saved() {
    let (_root, _paths, profile) = seeded(Some(json!({
        "collapsed": true, "buttons": [{"id":"chat","enabled":true}]
    })));
    let mut ui = stage(profile);
    wait_for(&mut ui, "stage-expand");
    ui.update(|s, _| s.navigate(Screen::Settings));
    wait_for(&mut ui, "settings-route-stage-controls");
    press(&mut ui, "settings-route-stage-controls");
    wait_for(&mut ui, "strip-save");
    for key in ["strip-collapsed", "strip-toggle-chat", "strip-toggle-stage"] {
        press(&mut ui, key);
    }
    // The favorite labels are supplied by the refreshed stage, not the draft.
    // A new known name establishes that the invalidation was actually applied.
    let worker = executor();
    let handle = ui.state.runtime_handle().unwrap();
    let peer = worker
        .block_on(handle.create_card(
            "Peer",
            r#"{"name":"Peer","description":"Companion"}"#.into(),
        ))
        .unwrap();
    let id = peer.id.clone();
    worker
        .block_on(handle.update::<CardsSettings>(move |s| s.active_card_id = id))
        .unwrap();
    worker
        .block_on(handle.update_control_strip(Some((peer.id, true)), |s| {
            s.docked_edge = Edge::Bottom;
        }))
        .unwrap();
    let tree = until(&mut ui, "peer favorite", |tree| {
        node(tree, "strip-saved-character-0")
            .is_some_and(|label| label.to_string().contains("Peer"))
    });
    assert!(state(&tree, "strip-toggle-stage", "checked"));
    assert!(!state(&tree, "strip-toggle-chat", "checked"));
    assert!(!state(&tree, "strip-collapsed", "checked"));
    let persisted = worker.block_on(handle.control_strip_for_edit()).unwrap();
    assert!(persisted.collapsed);
    assert_eq!(persisted.buttons[0].id, "chat");
    assert!(persisted.buttons[0].enabled);
    save(&mut ui);
    ui.click("settings-back");
    wait_for(&mut ui, "settings-route-stage-controls");
    ui.click("settings-back");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-visibility")),
        ["stage-grip", "stage-visibility", "stage-more"]
    );
    assert!(ui.find("stage-visibility").unwrap().1 > SIZE.1 * 0.85);
}

#[test]
fn every_saved_edge_places_the_collapsed_control_at_its_own_boundary() {
    for (name, expected, key) in [
        ("top", Edge::Top, "strip-edge-top"),
        ("bottom", Edge::Bottom, "strip-edge-bottom"),
        ("left", Edge::Left, "strip-edge-left"),
        ("right", Edge::Right, "strip-edge-right"),
    ] {
        let (_root, _paths, profile) = seeded(Some(json!({"dockedEdge":name,"collapsed":true})));
        let mut ui = stage(profile);
        wait_for(&mut ui, "stage-expand");
        let (x, y) = ui.find("stage-expand").unwrap();
        let inside = match expected {
            Edge::Top => y < SIZE.1 * 0.15,
            Edge::Bottom => y > SIZE.1 * 0.85,
            Edge::Left => x < SIZE.0 * 0.15,
            Edge::Right => x > SIZE.0 * 0.85,
        };
        assert!(inside, "{name} control at {x}, {y}");
        ui.click("stage-expand");
        wait_for(&mut ui, "stage-more");
        assert!(state(&editor(&mut ui), key, "selected"));
        assert_eq!(saved(&ui).docked_edge, expected);
    }
}

#[test]
fn bad_edge_values_show_a_right_dock_without_rewriting_the_profile() {
    for source in [
        Some(json!({"dockedEdge":"diagonal"})),
        Some(json!({"dockedEdge":""})),
        Some(json!({"dockedEdge":"TOP"})),
        Some(json!({"dockedEdge":null})),
        Some(json!({"dockedEdge":42})),
        Some(json!({})),
        None,
    ] {
        let (_root, paths, profile) = seeded(source.clone());
        let strip = executor()
            .block_on(profile.handle().strip_for_display())
            .unwrap();
        assert_eq!(strip.docked_edge, Edge::Right);
        assert!(!strip.collapsed);
        let mut ui = stage(profile);
        let tree = wait_for(&mut ui, "stage-more");
        assert_eq!(
            dock(&tree),
            ["stage-grip", "stage-mic", "stage-chat", "stage-more"]
        );
        assert!(ui.find("stage-more").unwrap().0 > SIZE.0 * 0.85);
        if let Some(source) = source {
            assert_eq!(raw_strip(&paths), source);
        } else {
            assert!(
                executor()
                    .block_on(ui.state.runtime_handle().unwrap().saved_settings::<Strip>())
                    .unwrap()
                    .is_none()
            );
        }
    }
}

#[test]
fn malformed_fields_recover_only_for_display_and_explicit_exclusions_stay_hidden() {
    let worker = executor();
    let compact = ["stage-grip", "stage-mic", "stage-chat", "stage-more"];
    for source in [
        None,
        Some(
            json!({"dockedEdge":"diagonal","collapsed":"yes","backgroundTint":42,"captionOpen":"no","buttons":"stage"}),
        ),
        Some(json!({"dockedEdge":"elsewhere","buttons":["not a map",42],"backgroundTint":12})),
    ] {
        let (_root, paths, profile) = seeded(source.clone());
        let handle = profile.handle();
        let strip = worker.block_on(handle.strip_for_display()).unwrap();
        assert_eq!(strip.docked_edge, Edge::Right);
        assert!(!strip.collapsed);
        assert_eq!(strip.background_tint, "#171717");
        let captions = worker
            .block_on(handle.settings::<CaptionsSettings>())
            .unwrap();
        assert!(captions.enabled);
        assert_eq!(captions.docking, "bottom");
        let mut ui = stage(profile);
        assert_eq!(dock(&wait_for(&mut ui, "stage-mic")), compact);
        if let Some(source) = source {
            ui.click("stage-more");
            press(&mut ui, "stage-edit-controls");
            let tree = wait_for(&mut ui, "strip-retry");
            assert!(node(&tree, "strip-save").is_none());
            assert_eq!(raw_strip(&paths), source);
        }
    }
    for buttons in [
        json!([{"id":"not-in-catalog","enabled":true}]),
        json!([{"id":"stage","enabled":false},{"id":"caption","enabled":false}]),
    ] {
        let (_root, _paths, profile) = seeded(Some(json!({"buttons":buttons})));
        let mut ui = stage(profile);
        let tree = until(&mut ui, "all controls hidden", |tree| {
            dock(tree) == ["stage-grip", "stage-more"]
        });
        assert!(node(&tree, "stage-expand").is_none());
        let tree = editor(&mut ui);
        assert!(!state(&tree, "strip-toggle-stage", "checked"));
        assert!(!state(&tree, "strip-toggle-caption", "checked"));
        assert!(!state(&tree, "strip-toggle-mic", "checked"));
    }
    let (_root, paths, profile) = seeded(Some(json!({
        "buttons":[{"id":7,"enabled":true},{"id":"actor","enabled":true}]
    })));
    let mut ui = stage(profile);
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-actor")),
        ["stage-grip", "stage-actor", "stage-more"]
    );
    assert_eq!(raw_strip(&paths)["buttons"][0]["id"], 7);
}

#[test]
fn sparse_left_dock_ignores_unknown_actions_preserves_tint_and_uses_the_caption_preference() {
    for (buttons, expected) in [
        (
            json!([
                {"id":"stage","enabled":false}, {"id":"caption","enabled":true}, {"id":"mic","enabled":true},
                {"id":"not-in-catalog","enabled":true}, {"id":"actor"}
            ]),
            vec![
                "stage-grip",
                "stage-caption-toggle",
                "stage-mic",
                "stage-actor",
                "stage-more",
            ],
        ),
        (
            json!([
                {"id":"stage","enabled":true},{"id":"chat","enabled":false},
                {"id":"caption","enabled":true},{"id":"bogus","enabled":true}
            ]),
            vec![
                "stage-grip",
                "stage-visibility",
                "stage-caption-toggle",
                "stage-more",
            ],
        ),
        (
            json!([
                {"id":"stage","enabled":true},{"id":"chat","enabled":false},
                {"id":"caption","enabled":true},{"id":"unknown-button","enabled":true}
            ]),
            vec![
                "stage-grip",
                "stage-visibility",
                "stage-caption-toggle",
                "stage-more",
            ],
        ),
    ] {
        let (_root, paths, profile) = seeded(Some(json!({
            "dockedEdge":"left", "collapsed":true, "backgroundTint":"#123456",
            "captionOpen":false, "buttons":buttons,
        })));
        let handle = profile.handle();
        // Drop the single-threaded seed executor before attaching the stage so
        // the app executor owns the event relay while Rune pumps frames.
        executor()
            .block_on(handle.update::<CaptionsSettings>(|s| s.docking = "none".into()))
            .unwrap();
        let mut ui = stage(profile);
        let worker = executor();
        assert_eq!(
            dock(&wait_for(&mut ui, "stage-expand")),
            ["stage-grip", "stage-expand"]
        );
        assert!(ui.find("stage-expand").unwrap().0 < SIZE.0 * 0.15);
        ui.click("stage-expand");
        let tree = until(&mut ui, "loaded caption toggle", |tree| {
            node(tree, "stage-caption-toggle").is_some()
                && !state(tree, "stage-caption-toggle", "disabled")
        });
        assert_eq!(dock(&tree), expected);
        assert!(!state(&tree, "stage-caption-toggle", "checked"));
        assert!(node(&tree, "stage-background-panel").is_none());
        let strip = worker.block_on(handle.control_strip_for_edit()).unwrap();
        assert_eq!(strip.docked_edge, Edge::Left);
        assert!(!strip.collapsed);
        assert!(!strip.caption_open);
        assert_eq!(strip.background_tint, "#123456");
        let stored = raw_strip(&paths);
        assert_eq!(stored["buttons"], buttons);
        assert_eq!(stored["backgroundTint"], "#123456");
        let captions = worker
            .block_on(handle.settings::<CaptionsSettings>())
            .unwrap();
        assert!(captions.enabled);
        assert_eq!(captions.docking, "none");
        // An independent caption edit wins over the legacy panel flag.
        worker
            .block_on(handle.update::<CaptionsSettings>(|s| s.docking = "bottom".into()))
            .unwrap();
        until(&mut ui, "caption enabled and committed", |tree| {
            node(tree, "stage-caption-toggle").is_some()
                && state(tree, "stage-caption-toggle", "checked")
                && !state(tree, "stage-caption-toggle", "disabled")
        });
        assert_eq!(
            worker
                .block_on(handle.settings::<CaptionsSettings>())
                .unwrap()
                .docking,
            "bottom"
        );
        assert_eq!(raw_strip(&paths)["captionOpen"], false);
        assert_eq!(tint(&editor(&mut ui)), "#123456");
    }
}

#[test]
fn edge_edit_preserves_unknown_button_position_metadata_and_disabled_overrides() {
    let unknown = json!({
        "id":"gemini-tts", "enabled":false, "label":"TTS Output Toggle",
        "icon":"i-solar:volume-loud-linear", "vendor":{"channel": 7}
    });
    let source = json!({
        "dockedEdge":"right", "collapsed":false, "captionOpen":false, "backgroundTint":"#171717",
        "buttons":[{"id":"stage","enabled":true,"revision":5}, unknown, {"id":"caption","enabled":true}],
        "extension":[1,2,3]
    });
    let (_root, paths, profile) = seeded(Some(source.clone()));
    let mut ui = stage(profile);
    wait_for(&mut ui, "stage-caption-toggle");
    let tree = editor(&mut ui);
    assert!(state(&tree, "strip-edge-right", "selected"));
    assert!(!tree.to_string().contains("TTS Output Toggle"));
    press(&mut ui, "strip-edge-left");
    assert_eq!(raw_strip(&paths), source);
    let tree = save(&mut ui);
    assert!(state(&tree, "strip-edge-left", "selected"));
    let raw = raw_strip(&paths);
    assert_eq!(raw["dockedEdge"], "left");
    assert_eq!(raw["backgroundTint"], "#171717");
    assert_eq!(raw["captionOpen"], false);
    assert_eq!(raw["extension"], json!([1, 2, 3]));
    assert_eq!(raw["buttons"][0]["revision"], 5);
    assert_eq!(raw["buttons"][1], unknown);
    assert_eq!(
        rows(&raw),
        [
            ("stage", true),
            ("gemini-tts", false),
            ("caption", true),
            ("chat", false),
            ("actor", false),
            ("mic", false),
            ("stage-atmosphere", false),
            ("settings", false),
            ("edit", false),
            ("collapse", false),
        ]
    );
    ui.click("settings-back");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-caption-toggle")),
        [
            "stage-grip",
            "stage-visibility",
            "stage-caption-toggle",
            "stage-more"
        ]
    );
    assert!(ui.find("stage-caption-toggle").unwrap().0 < SIZE.0 * 0.15);
}

#[test]
fn left_caption_only_layout_completes_disabled_actions_on_confirmed_collapse() {
    let source = json!({
        "backgroundTint":"#171717", "dockedEdge":"left", "buttons":[{"id":"caption","enabled":true}]
    });
    let (_root, paths, profile) = seeded(Some(source.clone()));
    let mut ui = stage(profile);
    wait_for(&mut ui, "stage-caption-toggle");
    let tree = editor(&mut ui);
    assert!(state(&tree, "strip-toggle-caption", "checked"));
    assert!(state(&tree, "strip-save", "disabled"));
    press(&mut ui, "strip-collapsed");
    ui.click("settings-back");
    wait_for(&mut ui, "stage-caption-toggle");
    assert_eq!(raw_strip(&paths), source);
    editor(&mut ui);
    press(&mut ui, "strip-collapsed");
    save(&mut ui);
    let raw = raw_strip(&paths);
    assert_eq!(raw["dockedEdge"], "left");
    assert_eq!(raw["collapsed"], true);
    assert_eq!(
        rows(&raw),
        [
            ("caption", true),
            ("stage", false),
            ("chat", false),
            ("actor", false),
            ("mic", false),
            ("stage-atmosphere", false),
            ("settings", false),
            ("edit", false),
            ("collapse", false),
        ]
    );
    ui.click("settings-back");
    wait_for(&mut ui, "stage-expand");
    ui.click("stage-expand");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-caption-toggle")),
        ["stage-grip", "stage-caption-toggle", "stage-more"]
    );
}

#[test]
fn broken_button_list_keeps_a_usable_dock_but_never_writes_the_preview() {
    let source = json!({"backgroundTint":"#171717", "dockedEdge":"right", "buttons":"garbage"});
    let (_root, paths, profile) = seeded(Some(source.clone()));
    let mut ui = stage(profile);
    let tree = wait_for(&mut ui, "stage-mic");
    assert_eq!(
        dock(&tree),
        ["stage-grip", "stage-mic", "stage-chat", "stage-more"]
    );
    assert!(ui.find("stage-more").unwrap().0 > SIZE.0 * 0.85);
    ui.click("stage-more");
    press(&mut ui, "stage-edit-controls");
    let tree = wait_for(&mut ui, "strip-retry");
    assert!(node(&tree, "strip-save").is_none());
    assert!(node(&tree, "strip-toggle-mic").is_none());
    assert!(!tree.to_string().contains("garbage"));
    assert!(
        executor()
            .block_on(
                ui.state
                    .runtime_handle()
                    .unwrap()
                    .update_control_strip(None, |s| s.collapsed = true)
            )
            .is_err()
    );
    assert_eq!(raw_strip(&paths), source);
}

#[test]
fn microphone_edit_after_edge_repair_keeps_custom_and_unknown_rows_in_place() {
    let mut source = json!({
        "backgroundTint":"#222222", "dockedEdge":"diagonal",
        "buttons":[{"id":"stage","enabled":true,"label":"Stage X","command":"private-marker"},
                   {"id":"unknown-thing","enabled":false,"label":"Keep Me","icon":"custom"}]
    });
    let (_root, paths, profile) = seeded(Some(source.clone()));
    let mut ui = stage(profile);
    let tree = wait_for(&mut ui, "stage-visibility");
    assert_eq!(
        dock(&tree),
        ["stage-grip", "stage-visibility", "stage-more"]
    );
    assert!(ui.find("stage-more").unwrap().0 > SIZE.0 * 0.85);
    ui.click("stage-more");
    press(&mut ui, "stage-edit-controls");
    let tree = wait_for(&mut ui, "strip-retry");
    assert!(node(&tree, "strip-save").is_none());
    assert!(!tree.to_string().contains("Keep Me"));
    assert_eq!(raw_strip(&paths), source);
    // Simulate an external repair of only the bad edge. Retry must read the
    // original catalog, never save the display fallback over the damaged row.
    source["dockedEdge"] = json!("right");
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute(
        "UPDATE settings SET value=?1 WHERE key=?2",
        [source.to_string(), Strip::KEY.into()],
    )
    .unwrap();
    drop(db);
    press(&mut ui, "strip-retry");
    let tree = wait_for(&mut ui, "strip-save");
    assert_eq!(raw_strip(&paths), source);
    assert!(state(&tree, "strip-edge-right", "selected"));
    for key in [
        "strip-toggle-chat",
        "strip-toggle-actor",
        "strip-toggle-mic",
    ] {
        assert!(!state(&tree, key, "checked"));
    }
    assert!(!tree.to_string().contains("private-marker"));
    press(&mut ui, "strip-toggle-mic");
    save(&mut ui);
    let raw = raw_strip(&paths);
    assert_eq!(
        rows(&raw),
        [
            ("stage", true),
            ("unknown-thing", false),
            ("caption", false),
            ("chat", false),
            ("actor", false),
            ("mic", true),
            ("stage-atmosphere", false),
            ("settings", false),
            ("edit", false),
            ("collapse", false),
        ]
    );
    assert_eq!(raw["buttons"][0]["label"], "Stage X");
    assert_eq!(raw["buttons"][0]["command"], "private-marker");
    assert_eq!(raw["buttons"][1]["label"], "Keep Me");
    assert_eq!(raw["buttons"][1]["icon"], "custom");
    assert_eq!(raw["backgroundTint"], "#222222");
    ui.click("settings-back");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-visibility")),
        ["stage-grip", "stage-visibility", "stage-mic", "stage-more"]
    );
}

#[test]
fn tint_input_invalidates_success_rejects_partial_hex_and_resets_only_on_save() {
    let (_root, paths, profile) = seeded(Some(json!({"backgroundTint":"#444444", "untouched":47})));
    let mut ui = stage(profile);
    assert_eq!(tint(&editor(&mut ui)), "#444444");
    press(&mut ui, "strip-edge-top");
    let tree = save(&mut ui);
    assert_eq!(tint(&tree), "#444444");
    let tree = replace_tint(&mut ui, "#111111");
    assert!(node(&tree, "strip-saved").is_none());
    assert!(!state(&tree, "strip-save", "disabled"));
    assert_eq!(saved(&ui).background_tint, "#444444");
    let tree = replace_tint(&mut ui, "#11z");
    assert!(state(&tree, "strip-save", "disabled"));
    assert!(node(&tree, "strip-tint-error").is_some());
    press(&mut ui, "strip-cancel");
    wait_for(&mut ui, "stage-more");
    assert_eq!(tint(&editor(&mut ui)), "#444444");
    replace_tint(&mut ui, "#111111");
    save(&mut ui);
    assert_eq!(saved(&ui).background_tint, "#111111");
    press(&mut ui, "strip-reset");
    let tree = ui.accessibility_json();
    assert_eq!(tint(&tree), "#171717");
    assert!(state(&tree, "strip-edge-right", "selected"));
    assert!(node(&tree, "strip-saved").is_none());
    assert_eq!(saved(&ui).background_tint, "#111111");
    save(&mut ui);
    let raw = raw_strip(&paths);
    assert_eq!(raw["backgroundTint"], "#171717");
    assert_eq!(raw["untouched"], 47);
}

#[test]
fn bottom_atmosphere_layout_and_tint_reopen_from_the_actual_saved_section() {
    let (_root, paths, profile) = seeded(Some(json!({"buttons":[
        {"id":"stage","enabled":true}, {"id":"caption","enabled":false},
        {"id":"chat","enabled":false}, {"id":"actor","enabled":false},
        {"id":"mic","enabled":false}, {"id":"atmosphere","enabled":false}
    ]})));
    let mut ui = stage(profile);
    wait_for(&mut ui, "stage-visibility");
    editor(&mut ui);
    press(&mut ui, "strip-toggle-stage-atmosphere");
    press(&mut ui, "strip-edge-bottom");
    press(&mut ui, "strip-collapsed");
    replace_tint(&mut ui, "#0b0b0b");
    save(&mut ui);
    let raw = raw_strip(&paths);
    assert_eq!(raw["dockedEdge"], "bottom");
    assert_eq!(raw["collapsed"], true);
    assert_eq!(raw["backgroundTint"], "#0b0b0b");
    assert_eq!(
        rows(&raw),
        [
            ("stage", true),
            ("caption", false),
            ("chat", false),
            ("actor", false),
            ("mic", false),
            ("atmosphere", true),
            ("settings", false),
            ("edit", false),
            ("collapse", false),
        ]
    );
    let profile = quit_and_reopen(&mut ui, &paths);
    drop(ui);
    let mut ui = stage(profile);
    wait_for(&mut ui, "stage-expand");
    assert!(ui.find("stage-expand").unwrap().1 > SIZE.1 * 0.85);
    ui.click("stage-expand");
    assert_eq!(
        dock(&wait_for(&mut ui, "stage-scenes")),
        [
            "stage-grip",
            "stage-visibility",
            "stage-scenes",
            "stage-more"
        ]
    );
    let tree = editor(&mut ui);
    assert_eq!(tint(&tree), "#0b0b0b");
    assert!(state(&tree, "strip-edge-bottom", "selected"));
}

fn favorite_names(ui: &mut Runtime<State>) -> Vec<String> {
    ui.update(|_, tx| tx.scroll_into_view("strip-save"));
    ui.frame(DT);
    ui.elements()
        .into_iter()
        .filter(|e| {
            !e.exiting
                && e.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("strip-saved-character-"))
        })
        .map(|e| {
            assert!(e.visible[2] > 0. && e.visible[3] > 0. && !e.text_cut);
            e.text.unwrap()
        })
        .collect()
}

#[test]
fn favorite_current_character_shows_the_last_three_saved_names_and_rejects_stale_edits() {
    let (_root, paths, profile) = seeded(None);
    let worker = executor();
    let handle = profile.handle();
    let [a, b, c, d] = ["Aster", "Briar", "Clover", "Dahlia"].map(|name| {
        worker
            .block_on(handle.create_card(
                name,
                json!({"name":name, "description":"Companion"}).to_string(),
            ))
            .unwrap()
            .id
    });
    let first = vec![a.clone(), b.clone()];
    worker
        .block_on(handle.update::<Strip>(move |s| {
            s.character_favorites_global = first;
            s.voice_favorites = vec!["voice:local".into()];
            s.avatar_favorites_by_char
                .insert("global".into(), vec!["portrait".into()]);
        }))
        .unwrap();
    let select = |worker: &tokio::runtime::Runtime, id: &str| {
        let id = id.to_owned();
        worker
            .block_on(handle.update::<CardsSettings>(move |s| s.active_card_id = id))
            .unwrap();
    };
    select(&worker, &c);
    // Release the seed relay before the stage subscribes. A peer write may
    // finish before its invalidation is polled, so Rune must own that relay.
    drop(worker);
    let mut ui = stage(profile);
    let worker = executor();
    let tree = editor(&mut ui);
    assert!(!state(&tree, "strip-favorite", "checked"));
    assert_eq!(favorite_names(&mut ui), ["Aster", "Briar"]);
    press(&mut ui, "strip-favorite");
    assert!(state(&ui.accessibility_json(), "strip-favorite", "checked"));
    assert_eq!(
        saved(&ui).character_favorites_global,
        [a.as_str(), b.as_str()]
    );
    save(&mut ui);
    assert_eq!(
        saved(&ui).character_favorites_global,
        [a.as_str(), b.as_str(), c.as_str()]
    );
    assert_eq!(favorite_names(&mut ui), ["Aster", "Briar", "Clover"]);

    // Removing Clover must not remove Dahlia instead if the selection moves
    // while this pane is open. Only the stale choice needs to be discarded.
    press(&mut ui, "strip-favorite");
    assert!(!state(
        &ui.accessibility_json(),
        "strip-favorite",
        "checked"
    ));
    press(&mut ui, "strip-edge-left");
    select(&worker, &d);
    let tree = wait_for(&mut ui, "strip-favorite-stale");
    assert!(state(&tree, "strip-save", "disabled"));
    assert!(node(&tree, "strip-saved").is_none());
    assert_eq!(saved(&ui).docked_edge, Edge::Right);
    assert_eq!(
        saved(&ui).character_favorites_global,
        [a.as_str(), b.as_str(), c.as_str()]
    );
    press(&mut ui, "strip-discard-favorite");
    let tree = wait_for(&mut ui, "strip-favorite");
    assert!(!state(&tree, "strip-favorite", "checked"));
    assert!(state(&tree, "strip-edge-left", "selected"));
    assert!(tree.to_string().contains("Dahlia"));
    press(&mut ui, "strip-favorite");
    worker
        .block_on(handle.update::<Strip>(|s| s.background_tint = "#567891".into()))
        .unwrap();
    save(&mut ui);
    let saved = saved(&ui);
    assert_eq!(
        saved.character_favorites_global,
        [b.as_str(), c.as_str(), d.as_str()]
    );
    assert_eq!(saved.docked_edge, Edge::Left);
    assert_eq!(saved.background_tint, "#567891");
    assert_eq!(saved.voice_favorites, ["voice:local"]);
    assert_eq!(saved.avatar_favorites_by_char["global"], ["portrait"]);
    assert_eq!(favorite_names(&mut ui), ["Briar", "Clover", "Dahlia"]);
    drop(handle);
    let reopened = quit_and_reopen(&mut ui, &paths);
    drop(ui);
    assert_eq!(
        raw_strip(&paths)["characterFavoritesGlobal"],
        json!([b, c, d])
    );
    let mut ui = stage(reopened);
    let tree = editor(&mut ui);
    assert!(state(&tree, "strip-favorite", "checked"));
    assert_eq!(favorite_names(&mut ui), ["Briar", "Clover", "Dahlia"]);
}
