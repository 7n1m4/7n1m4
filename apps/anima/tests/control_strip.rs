// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{
    ControlStripButton, ControlStripDockedEdge as Edge, ControlStripSettings as Strip,
};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Runtime};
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

fn wait_for(ui: &mut Runtime<State>, key: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        let tree = ui.accessibility_json();
        if node(&tree, key).is_some() {
            return tree;
        }
        assert!(Instant::now() < deadline, "did not reach {key}");
        std::thread::yield_now();
    }
}

fn press(ui: &mut Runtime<State>, key: &'static str) {
    ui.update(move |_, tx| tx.scroll_into_view(key));
    ui.frame(DT);
    ui.click(key);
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
    ui.request_quit(rune::QuitReason::User);
    let deadline = Instant::now() + Duration::from_secs(5);
    let reopened = loop {
        ui.frame(DT);
        if let Ok(profile) = Profile::open(paths.clone()) {
            break profile;
        }
        assert!(Instant::now() < deadline, "profile did not close");
        std::thread::yield_now();
    };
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
