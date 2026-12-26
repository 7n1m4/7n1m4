// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app, test_app_with_runtime};
use anima_core::settings::{
    CaptionLayoutMode, CaptionsSettings, CardsSettings, ControlStripButton, ControlStripSettings,
    SettingsSection,
};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use anima_store::{Database, SettingsRepo};
use rune::{Env, Key, KeyEvent, Mods, Runtime, rune_json::Value};
use serde_json::json;

const SIZE: (f32, f32) = (360., 640.);
const DT: f64 = 1. / 60.;
const ROUTE: &str = "settings-route-stage-captions";

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn state(tree: &Value, key: &str, flag: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|flags| flags.iter().any(|f| f.as_str() == Some(flag)))
}

fn input<'a>(tree: &'a Value, key: &str) -> Option<&'a str> {
    node(node(tree, key)?, "input")?.get("value")?.as_str()
}

fn until(ui: &mut Runtime<State>, condition: impl Fn(&Value) -> bool) {
    until_view(ui, |ui| condition(&ui.accessibility_json()));
}

fn until_view(ui: &mut Runtime<State>, condition: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        if condition(ui) {
            return;
        }
        assert!(Instant::now() < deadline, "caption action did not settle");
        std::thread::yield_now();
    }
}

fn press(ui: &mut Runtime<State>, key: &'static str) {
    ui.update(move |_, tx| tx.scroll_into_view(key));
    ui.frame(DT);
    ui.click(key);
    ui.frame(DT);
}

fn replace(ui: &mut Runtime<State>, key: &'static str, text: &str) {
    ui.update(move |_, tx| {
        tx.scroll_into_view(key);
        tx.focus(key, true);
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
    ui.key(KeyEvent::from(Key::Backspace));
    ui.key(KeyEvent::from(Key::Text(text.to_owned())));
    ui.frame(DT);
    assert_eq!(input(&ui.accessibility_json(), key), Some(text));
}

fn edit(ui: &mut Runtime<State>) {
    press(ui, ROUTE);
    until(ui, |tree| input(tree, "caption-font").is_some());
}

fn save(ui: &mut Runtime<State>) {
    press(ui, "caption-save");
    until(ui, |tree| node(tree, "caption-saved").is_some());
}

fn run<T>(task: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(task)
}

fn stored(ui: &Runtime<State>) -> CaptionsSettings {
    run(ui
        .state
        .runtime_handle()
        .unwrap()
        .settings::<CaptionsSettings>())
    .unwrap()
}

fn seed(
    source: serde_json::Value,
    reject_writes: bool,
) -> (tempfile::TempDir, ProfilePaths, Profile) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(db.clone())
        .set(CaptionsSettings::KEY, &source)
        .unwrap();
    if reject_writes {
        db.with_connection(|connection| {
            connection.execute_batch(
                "CREATE TRIGGER deny_caption BEFORE INSERT ON settings WHEN NEW.key = 'settings/captions'
                 BEGIN SELECT RAISE(ABORT, 'private write diagnostic'); END;
                 CREATE TRIGGER deny_caption_update BEFORE UPDATE ON settings WHEN NEW.key = 'settings/captions'
                 BEGIN SELECT RAISE(ABORT, 'private write diagnostic'); END;",
            )?;
            Ok(())
        }).unwrap();
    }
    drop(db);
    let runtime = Profile::open(paths.clone()).unwrap();
    run(runtime.handle().skip_onboarding()).unwrap();
    (dir, paths, runtime)
}

fn app(scene: &str, runtime: Profile) -> Runtime<State> {
    let mut ui = test_app_with_runtime(scene, SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.);
    ui
}

#[test]
fn caption_edits_preview_without_writing_then_survive_quit_and_reopen() {
    let (_dir, paths, runtime) = seed(
        json!({
            "enabled": false, "docking": "head", "font_size": 150, "opacity": 70,
            "resetTrigger": 41, "futureKey": "keep-me",
            "headTetheredCaptionOffset": {"x": -2.25, "y": 7, "anchor": "left"}
        }),
        false,
    );
    let mut ui = app("settings", runtime);
    edit(&mut ui);
    let tree = ui.accessibility_json();
    assert!(!state(&tree, "caption-enabled", "checked"));
    assert!(state(&tree, "caption-dock-head", "selected"));
    assert_eq!(input(&tree, "caption-font"), Some("150"));
    assert_eq!(input(&tree, "caption-opacity"), Some("70"));
    assert_eq!(input(&tree, "caption-x"), Some("-2.25"));
    assert_eq!(input(&tree, "caption-y"), Some("7"));
    assert!(ui.find("caption-preview-bar").is_none());
    assert!(ui.find("stage-caption-plank").is_none());
    press(&mut ui, "caption-enabled");
    assert!(ui.find("stage-caption-plank").is_some());
    assert!(ui.find("caption-preview-bar").is_none());
    press(&mut ui, "caption-dock-top");
    assert!(ui.find("caption-preview-bar").is_some());
    assert!(ui.find("stage-caption-1").is_none());
    press(&mut ui, "caption-layout-multi");
    ui.update(|_, tx| tx.scroll_into_view("caption-preview"));
    ui.frame(DT);
    let elements = ui.elements();
    for (key, expected) in [
        ("stage-caption-active", "Listen to the rain."),
        ("stage-caption-1", "The garden is waking up."),
    ] {
        let line = elements
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .unwrap();
        assert_eq!(line.text.as_deref(), Some(expected));
        assert!(line.visible[2] > 0. && line.visible[3] > 0. && !line.text_cut);
    }
    press(&mut ui, "caption-follow-visibility");
    press(&mut ui, "caption-follow-position");
    press(&mut ui, "caption-tether");
    replace(&mut ui, "caption-x", "13");
    replace(&mut ui, "caption-y", "-32");
    replace(&mut ui, "caption-strength", "65");
    press(&mut ui, "caption-reset");
    let before = stored(&ui);
    assert!(!before.enabled);
    assert_eq!(before.reset_trigger, 41);
    assert_eq!(before.docking, "head");
    save(&mut ui);
    // Closing hides the handle before shutdown finishes. Observe the stable
    // lock, released last, instead of opening SQLite while its sidecars retire.
    let ownership = std::fs::File::options()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    ui.request_quit(rune::QuitReason::User);
    until_view(&mut ui, |ui| {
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
    let reopened =
        Profile::open(paths.clone()).expect("could not reopen the saved caption profile");
    drop(ui);
    let mut ui = app("settings", reopened);
    edit(&mut ui);
    let saved = stored(&ui);
    assert!(saved.enabled && saved.head_tethered_caption_enabled);
    assert_eq!(saved.docking, "top");
    assert_eq!((saved.font_size, saved.opacity), (150., 70.));
    assert!(!saved.follow_stage_visibility && !saved.follow_stage_position);
    assert_eq!(saved.layout_mode, CaptionLayoutMode::Multi);
    assert_eq!(saved.reset_trigger, 42);
    assert_eq!(saved.head_tethered_caption_offset.x, 13.);
    assert_eq!(saved.head_tethered_caption_offset.y, -32.);
    assert_eq!(saved.head_tethered_caption_follow_strength, 65.);
    let tree = ui.accessibility_json();
    assert!(state(&tree, "caption-dock-top", "selected"));
    assert!(state(&tree, "caption-layout-multi", "selected"));
    assert_eq!(input(&tree, "caption-y"), Some("-32"));
    assert!(tree.to_string().contains("No head tracking"));
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let raw: String = connection
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [CaptionsSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    let row: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(row["futureKey"], "keep-me");
    assert_eq!(row["headTetheredCaptionOffset"]["anchor"], "left");
    assert_eq!(row["fontSize"], 150.0);
    assert!(row.get("font_size").is_none());
}

#[test]
fn dirty_offset_survives_invalidation_while_clean_siblings_and_resets_rebase() {
    let mut ui =
        test_app("settings", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.);
    edit(&mut ui);
    replace(&mut ui, "caption-x", "123");
    press(&mut ui, "caption-reset");
    let handle = ui.state.runtime_handle().unwrap();
    run(handle.update::<CaptionsSettings>(|s| {
        s.head_tethered_caption_offset.x = -5.;
        s.head_tethered_caption_offset.y = -15.;
        s.opacity = 70.;
        s.reset_trigger = 8;
        s.docking = "none".into();
    }))
    .unwrap();
    until(&mut ui, |tree| input(tree, "caption-opacity") == Some("70"));
    let tree = ui.accessibility_json();
    assert_eq!(input(&tree, "caption-x"), Some("123"));
    assert_eq!(input(&tree, "caption-y"), Some("-15"));
    assert!(state(&tree, "caption-dock-none", "selected"));
    assert!(ui.find("caption-preview-bar").is_none());
    assert!(ui.find("stage-caption-plank").is_none());
    replace(&mut ui, "caption-font", "150");
    save(&mut ui);
    let saved = stored(&ui);
    assert_eq!((saved.font_size, saved.opacity), (150., 70.));
    assert_eq!(saved.docking, "none");
    assert_eq!(saved.reset_trigger, 9);
    assert_eq!(saved.head_tethered_caption_offset.x, 123.);
    assert_eq!(saved.head_tethered_caption_offset.y, -15.);
    press(&mut ui, "caption-dock-top");
    replace(&mut ui, "caption-x", "-18");
    assert!(node(&ui.accessibility_json(), "caption-saved").is_none());
    press(&mut ui, "caption-cancel");
    edit(&mut ui);
    let tree = ui.accessibility_json();
    assert_eq!(input(&tree, "caption-x"), Some("123"));
    assert!(state(&tree, "caption-dock-none", "selected"));
    assert_eq!(stored(&ui), saved);
}

#[test]
fn invalid_legacy_values_and_partial_numeric_edits_must_be_corrected_before_save() {
    let (_dir, _, runtime) = seed(
        json!({
            "docking": "PRIVATE-bad-edge", "fontSize": 201, "opacity": -1,
            "headTetheredCaptionFollowStrength": 101
        }),
        false,
    );
    let mut ui = app("settings", runtime);
    edit(&mut ui);
    let original = stored(&ui);
    let tree = ui.accessibility_json();
    assert!(!tree.to_string().contains("PRIVATE-bad-edge"));
    assert_eq!(input(&tree, "caption-font"), Some("201"));
    press(&mut ui, "caption-dock-bottom");
    for (key, invalid, correct) in [
        ("caption-opacity", "101", "0"),
        ("caption-strength", "-1", "100"),
        ("caption-font", ".", "120"),
        ("caption-font", "49.9", "200"),
        ("caption-x", "NaN", "0"),
        ("caption-y", "inf", "-15"),
    ] {
        replace(&mut ui, key, invalid);
        let tree = ui.accessibility_json();
        assert!(state(&tree, "caption-save", "disabled"));
        let error = node(&tree, "caption-error").unwrap().to_string();
        assert!(error.contains("Check each field"));
        assert!(!error.contains("PRIVATE-bad-edge"));
        assert!(node(&tree, "caption-saved").is_none());
        assert_eq!(stored(&ui), original);
        replace(&mut ui, key, correct);
    }
    save(&mut ui);
    let saved = stored(&ui);
    assert_eq!((saved.font_size, saved.opacity), (200., 0.));
    assert_eq!(saved.head_tethered_caption_follow_strength, 100.);
    assert_eq!(saved.docking, "bottom");
    replace(&mut ui, "caption-font", "50");
    replace(&mut ui, "caption-opacity", "100");
    replace(&mut ui, "caption-strength", "0");
    save(&mut ui);
    let saved = stored(&ui);
    assert_eq!((saved.font_size, saved.opacity), (50., 100.));
    assert_eq!(saved.head_tethered_caption_follow_strength, 0.);
}

#[test]
fn unreadable_captions_offer_retry_not_a_writable_default() {
    let (_dir, _, runtime) = seed(
        json!({"layoutMode":"PRIVATE-bad-layout", "resetTrigger":-1}),
        false,
    );
    let mut ui = app("settings", runtime);
    press(&mut ui, ROUTE);
    until(&mut ui, |tree| node(tree, "caption-retry").is_some());
    let tree = ui.accessibility_json();
    assert!(state(&tree, "caption-save", "disabled"));
    assert!(node(&tree, "caption-enabled").is_none());
    assert!(!tree.to_string().contains("PRIVATE-bad-layout"));
    press(&mut ui, "caption-retry");
    until(&mut ui, |tree| node(tree, "caption-retry").is_some());
    assert!(
        run(ui
            .state
            .runtime_handle()
            .unwrap()
            .settings::<CaptionsSettings>())
        .is_err()
    );
}

#[test]
fn failed_visibility_and_editor_writes_restore_the_prior_style_and_keep_the_draft() {
    let (_dir, _, runtime) = seed(
        json!({"docking":"bottom", "enabled":true, "opacity":70}),
        true,
    );
    run(async {
        let handle = runtime.handle();
        let card = handle
            .create_card(
                "Mira",
                r#"{"name":"Mira","description":"Watches the rain."}"#.into(),
            )
            .await
            .unwrap();
        let session = handle
            .create_session_with_metadata("Captions", json!({"characterId":card.id}))
            .await
            .unwrap();
        handle.activate_session(Some(&session.id)).await.unwrap();
        handle
            .update::<CardsSettings>(move |s| s.active_card_id = card.id)
            .await
            .unwrap();
        handle
            .update::<ControlStripSettings>(|s| {
                s.buttons = vec![ControlStripButton {
                    id: "caption".into(),
                    label: "Captions".into(),
                    enabled: true,
                    icon: String::new(),
                }];
            })
            .await
            .unwrap();
    });
    let mut ui = app("caption-stage", runtime);
    until(&mut ui, |tree| {
        node(tree, "stage-caption-toggle").is_some()
            && state(tree, "stage-caption-toggle", "checked")
            && !state(tree, "stage-caption-toggle", "disabled")
    });
    assert!(ui.find("stage-caption-active").is_some());
    let before = stored(&ui);
    press(&mut ui, "stage-caption-toggle");
    until(&mut ui, |tree| node(tree, "stage-caption-error").is_some());
    let tree = ui.accessibility_json();
    assert!(state(&tree, "stage-caption-toggle", "checked"));
    assert!(ui.find("stage-caption-active").is_some());
    assert!(!tree.to_string().contains("private write diagnostic"));
    assert_eq!(stored(&ui), before);
    press(&mut ui, "stage-more");
    press(&mut ui, "stage-edit-captions");
    until(&mut ui, |tree| input(tree, "caption-opacity") == Some("70"));
    replace(&mut ui, "caption-opacity", "80");
    press(&mut ui, "caption-save");
    until(&mut ui, |tree| node(tree, "caption-error").is_some());
    let tree = ui.accessibility_json();
    assert!(tree.to_string().contains("Could not save captions"));
    assert!(!tree.to_string().contains("private write diagnostic"));
    assert_eq!(input(&tree, "caption-opacity"), Some("80"));
    assert!(!state(&tree, "caption-save", "disabled"));
    assert!(node(&tree, "caption-saved").is_none());
    assert_eq!(stored(&ui), before);
}

#[test]
fn stage_toggle_from_none_selects_bottom_and_disabling_preserves_top_and_tether() {
    let mut ui =
        test_app("caption-stage", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    until(&mut ui, |tree| {
        node(tree, "stage-caption-toggle").is_some()
            && state(tree, "stage-caption-toggle", "checked")
            && !state(tree, "stage-caption-toggle", "disabled")
    });
    assert!(ui.find("stage-caption-active").is_some());
    let handle = ui.state.runtime_handle().unwrap();
    run(handle.update::<CaptionsSettings>(|s| {
        s.docking = "none".into();
        s.enabled = false;
        s.head_tethered_caption_enabled = true;
        s.head_tethered_caption_offset.x = 13.;
        s.head_tethered_caption_offset.y = -32.;
        s.head_tethered_caption_follow_strength = 65.;
    }))
    .unwrap();
    until(&mut ui, |tree| {
        !state(tree, "stage-caption-toggle", "checked")
            && !state(tree, "stage-caption-toggle", "disabled")
    });
    assert!(ui.find("stage-captions").is_none() && ui.find("stage-caption-plank").is_none());
    press(&mut ui, "stage-caption-toggle");
    until(&mut ui, |tree| {
        state(tree, "stage-caption-toggle", "checked")
            && !state(tree, "stage-caption-toggle", "disabled")
    });
    assert!(ui.find("stage-captions").is_some() && ui.find("stage-caption-plank").is_some());
    let activated = stored(&ui);
    assert!(activated.enabled);
    assert_eq!(activated.docking, "bottom");
    let bottom_y = ui.find("stage-captions").unwrap().1;
    run(handle.update::<CaptionsSettings>(|s| s.docking = "top".into())).unwrap();
    until_view(&mut ui, |ui| {
        ui.find("stage-captions")
            .is_some_and(|bar| bar.1 < bottom_y)
    });
    press(&mut ui, "stage-more");
    until(&mut ui, |tree| {
        node(tree, "stage-more-caption-toggle").is_some()
            && !state(tree, "stage-more-caption-toggle", "disabled")
    });
    press(&mut ui, "stage-more-caption-toggle");
    until(&mut ui, |tree| {
        !state(tree, "stage-caption-toggle", "checked")
            && !state(tree, "stage-caption-toggle", "disabled")
    });
    assert!(ui.find("stage-captions").is_none() && ui.find("stage-caption-plank").is_none());
    let disabled = stored(&ui);
    assert!(!disabled.enabled);
    assert_eq!(disabled.docking, "top");
    press(&mut ui, "stage-caption-toggle");
    until(&mut ui, |tree| {
        state(tree, "stage-caption-toggle", "checked")
            && !state(tree, "stage-caption-toggle", "disabled")
    });
    assert!(ui.find("stage-captions").is_some() && ui.find("stage-caption-plank").is_some());
    let restored = stored(&ui);
    assert!(restored.enabled && restored.head_tethered_caption_enabled);
    assert_eq!(restored.docking, "top");
    assert_eq!(restored.head_tethered_caption_offset.x, 13.);
    assert_eq!(restored.head_tethered_caption_offset.y, -32.);
    assert_eq!(restored.head_tethered_caption_follow_strength, 65.);
}

#[test]
fn narrow_caption_choices_and_save_are_reachable_without_horizontal_clipping() {
    let mut ui =
        test_app("settings", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.);
    edit(&mut ui);
    press(&mut ui, "caption-dock-none");
    for key in [
        "caption-enabled",
        "caption-dock-bottom",
        "caption-dock-none",
        "caption-layout-multi",
        "caption-follow-visibility",
        "caption-tether",
        "caption-reset",
        "caption-save",
        "caption-cancel",
    ] {
        ui.update(move |_, tx| tx.scroll_into_view(key));
        ui.frame(DT);
        ui.settle_all();
        let target = ui
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap();
        let [x, _, width, height] = target.rect;
        assert!(
            x >= -0.5 && x + width <= SIZE.0 + 0.5,
            "{key} exceeded viewport"
        );
        assert!(width >= 48. && height >= 48., "{key} lost its touch target");
        assert!(
            target.visible[2] >= width - 0.5 && target.visible[3] >= height - 0.5,
            "{key} was clipped"
        );
    }
    save(&mut ui);
    assert_eq!(stored(&ui).docking, "none");
}
