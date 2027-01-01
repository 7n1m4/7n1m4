// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app, test_app_with_runtime};
use anima_core::CoreEvent;
use anima_core::settings::{
    CaptionLayoutMode, CaptionsSettings, CardsSettings, ControlStripButton, ControlStripSettings,
    SettingsSection,
};
use anima_runtime::integrations::{McpEdit, PeerState, SecretUpdate};
use anima_runtime::{AppEvent, ProfilePaths, Runtime as Profile};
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
    until(ui, |tree| !state(tree, "caption-save", "disabled"));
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

fn raw(paths: &ProfilePaths, key: &str) -> serde_json::Value {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let value: String = connection
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .unwrap();
    serde_json::from_str(&value).unwrap()
}

fn expect_change(events: &mut tokio::sync::broadcast::Receiver<AppEvent>, section: &str) {
    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let AppEvent::Core(CoreEvent::SettingsChanged { key }) =
                    events.recv().await.unwrap()
                    && key == section
                {
                    return;
                }
            }
        })
        .await
        .expect("missing settings invalidation");
    });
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
                 BEGIN SELECT RAISE(ABORT, 'private write diagnostic: write denied'); END;
                 CREATE TRIGGER deny_caption_update BEFORE UPDATE ON settings WHEN NEW.key = 'settings/captions'
                 BEGIN SELECT RAISE(ABORT, 'private write diagnostic: write denied'); END;",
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
    assert!(state(&tree, "caption-tether", "checked"));
    assert_eq!(input(&tree, "caption-strength"), Some("65"));
    let guidance = tree.to_string();
    assert!(guidance.contains("On supported VRM models"));
    assert!(guidance.contains("when no head is available, they stay at the top centre"));
    let row = raw(&paths, CaptionsSettings::KEY);
    assert_eq!(row["futureKey"], "keep-me");
    assert_eq!(row["headTetheredCaptionOffset"]["anchor"], "left");
    assert_eq!(row["fontSize"], 150.0);
    assert!(row.get("font_size").is_none());
}

#[test]
fn visibility_save_migrates_legacy_size_without_overwriting_invalid_or_unknown_values() {
    for (key, size) in [("font_size", 150), ("font_size", 250), ("fontSize", 100)] {
        let source = json!({
            (key): size, "docking": "bottom", "layoutMode": "single", "opacity": 20,
            "followStageVisibility": true, "headTetheredCaptionFollowStrength": 100.,
            "headTetheredCaptionOffset": {"x": 0., "y": -15.}, "futureKey": "keep-me"
        });
        let (_dir, paths, runtime) = seed(source.clone(), false);
        let mut ui = app("settings", runtime);
        edit(&mut ui);
        let tree = ui.accessibility_json();
        assert_eq!(
            input(&tree, "caption-font"),
            Some(size.to_string().as_str())
        );
        assert!(state(&tree, "caption-follow-visibility", "checked"));
        press(&mut ui, "caption-follow-visibility");
        if size == 250 {
            let tree = ui.accessibility_json();
            assert!(state(&tree, "caption-save", "disabled"));
            assert!(node(&tree, "caption-error").is_some());
            assert_eq!(raw(&paths, CaptionsSettings::KEY), source);
            replace(&mut ui, "caption-font", "120");
        }
        save(&mut ui);
        assert!(ui.find("caption-error").is_none());
        let row = raw(&paths, CaptionsSettings::KEY);
        assert_eq!(row["followStageVisibility"], false);
        assert_eq!(
            row["fontSize"],
            if size == 250 { 120. } else { f64::from(size) }
        );
        assert!(row.get("font_size").is_none());
        assert_eq!(row["futureKey"], "keep-me");
        assert_eq!(row["layoutMode"], "single");
        assert_eq!(
            row["headTetheredCaptionOffset"],
            source["headTetheredCaptionOffset"]
        );
        assert_eq!(row["headTetheredCaptionFollowStrength"], 100.);
    }
}

#[test]
fn font_then_opacity_saves_notify_observers_without_projecting_private_peer_values() {
    let (_dir, paths, runtime) = seed(
        json!({"enabled": true, "docking": "none", "fontSize": 100, "opacity": 70, "futureKey": "keep-me"}),
        false,
    );
    let mut ui = app("settings", runtime);
    edit(&mut ui);
    let handle = ui.state.runtime_handle().unwrap();
    let mut events = handle.subscribe();
    let discord = run(handle.discord_status()).unwrap();
    assert!(!discord.running && !discord.has_token);
    // The legacy fixture's 18 is outside the editor's 50–200% range.
    replace(&mut ui, "caption-font", "18");
    assert!(state(&ui.accessibility_json(), "caption-save", "disabled"));
    assert_eq!(stored(&ui).font_size, 100.);
    replace(&mut ui, "caption-font", "150");
    save(&mut ui);
    expect_change(&mut events, CaptionsSettings::KEY);
    let first = stored(&ui);
    assert!(first.enabled);
    assert_eq!((first.font_size, first.opacity), (150., 70.));
    assert_eq!(first.docking, "none");
    assert_eq!(raw(&paths, CaptionsSettings::KEY)["futureKey"], "keep-me");
    assert!(
        node(&ui.accessibility_json(), "caption-saved")
            .unwrap()
            .to_string()
            .contains("Captions settings saved.")
    );
    replace(&mut ui, "caption-opacity", "50");
    save(&mut ui);
    expect_change(&mut events, CaptionsSettings::KEY);
    assert_eq!(
        stored(&ui),
        CaptionsSettings {
            opacity: 50.,
            ..first
        }
    );

    let private = [
        "caption-arg-marker",
        "caption-env-marker",
        "caption-auth-marker",
    ];
    run(handle.save_mcp(McpEdit {
        name: "demo".into(),
        enabled: true,
        command: SecretUpdate::Set("/never-execute/demo".into()),
        args: Some(vec!["--token".into(), private[0].into()]),
        env: Some([("API_KEY".into(), private[1].into())].into()),
        headers: Some([("Authorization".into(), private[2].into())].into()),
        ..Default::default()
    }))
    .unwrap();
    expect_change(&mut events, "settings/mcp");
    let peers = run(handle.mcp_peers()).unwrap();
    assert_eq!(peers[0].name, "demo");
    assert!(peers[0].has_secrets);
    assert_eq!(peers[0].state, PeerState::Stopped);
    let projection = format!("{peers:?}");
    let saved = raw(&paths, "settings/mcp");
    for (value, marker) in [
        (&saved["demo"]["args"][1], private[0]),
        (&saved["demo"]["env"]["API_KEY"], private[1]),
        (&saved["demo"]["headers"]["Authorization"], private[2]),
    ] {
        assert!(value.as_str() == Some(marker));
        assert!(!projection.contains(marker));
    }
}

#[test]
fn opacity_patch_and_peer_refresh_keep_the_head_style_and_unsaved_horizontal_offset() {
    let (_dir, _, runtime) = seed(
        json!({"enabled": false, "docking": "head", "fontSize": 150, "opacity": 70,
            "headTetheredCaptionOffset": {"x": 0., "y": -15.}}),
        false,
    );
    let mut ui = app("settings", runtime);
    edit(&mut ui);
    let head_style = |tree: &Value, opacity: &str| {
        assert!(!state(tree, "caption-enabled", "checked"));
        assert!(state(tree, "caption-dock-head", "selected"));
        assert_eq!(input(tree, "caption-font"), Some("150"));
        assert_eq!(input(tree, "caption-opacity"), Some(opacity));
        assert_eq!(input(tree, "caption-y"), Some("-15"));
    };
    head_style(&ui.accessibility_json(), "70");
    let handle = ui.state.runtime_handle().unwrap();
    let mut events = handle.subscribe();
    let mut expected = stored(&ui);
    replace(&mut ui, "caption-opacity", "55");
    save(&mut ui);
    expect_change(&mut events, CaptionsSettings::KEY);
    expected.opacity = 55.;
    assert_eq!(stored(&ui), expected);

    run(handle.update::<CaptionsSettings>(|s| s.opacity = 70.)).unwrap();
    until(&mut ui, |tree| input(tree, "caption-opacity") == Some("70"));
    assert!(ui.find("caption-saved").is_none());
    replace(&mut ui, "caption-x", "123");
    run(handle.update::<CaptionsSettings>(|s| s.opacity = 55.)).unwrap();
    until(&mut ui, |tree| input(tree, "caption-opacity") == Some("55"));
    let tree = ui.accessibility_json();
    head_style(&tree, "55");
    assert_eq!(input(&tree, "caption-x"), Some("123"));
    assert_eq!(stored(&ui), expected, "refresh did not commit the draft");
    save(&mut ui);
    expected.head_tethered_caption_offset.x = 123.;
    assert_eq!(stored(&ui), expected);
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
fn each_invalid_persisted_field_blocks_an_unrelated_save_until_explicitly_corrected() {
    for (field, invalid, control, correction) in [
        ("docking", json!("side"), "caption-dock-bottom", "bottom"),
        (
            "headTetheredCaptionFollowStrength",
            json!(101),
            "caption-strength",
            "100",
        ),
        ("fontSize", json!(201), "caption-font", "120"),
        ("opacity", json!(-1), "caption-opacity", "30"),
    ] {
        let mut source = json!({
            "enabled": true, "fontSize": 100, "opacity": 20, "docking": "none",
            "layoutMode": "single", "resetTrigger": 0, "followStageVisibility": true,
            "headTetheredCaptionFollowStrength": 100., "futureKey": "keep-me"
        });
        source[field] = invalid;
        let (_dir, paths, runtime) = seed(source.clone(), false);
        let mut ui = app("settings", runtime);
        edit(&mut ui);
        press(&mut ui, "caption-follow-visibility");
        let assert_rejected = |ui: &mut Runtime<State>| {
            let tree = ui.accessibility_json();
            assert!(state(&tree, "caption-save", "disabled"), "{field}");
            assert!(!ui.accessibility_action("caption-save", rune::a11y::Action::Click, None));
            let error = node(&tree, "caption-error").unwrap();
            assert!(
                error
                    .to_string()
                    .contains("Captions settings contain invalid values.")
            );
            assert!(node(&tree, "caption-saved").is_none());
            assert_eq!(raw(&paths, CaptionsSettings::KEY), source);
        };
        assert_rejected(&mut ui);
        if field == "docking" {
            for dock in ["top", "bottom", "head", "none"] {
                assert!(!state(
                    &ui.accessibility_json(),
                    &format!("caption-dock-{dock}"),
                    "selected"
                ));
            }
            press(&mut ui, control);
        } else {
            assert_eq!(
                input(&ui.accessibility_json(), control),
                Some(source[field].to_string().as_str())
            );
            if field == "fontSize" {
                replace(&mut ui, control, ".");
                assert_rejected(&mut ui);
            }
            replace(&mut ui, control, correction);
        }
        assert!(ui.find("caption-error").is_none());
        save(&mut ui);
        let row = raw(&paths, CaptionsSettings::KEY);
        assert_eq!(row["followStageVisibility"], false);
        assert_eq!(row["futureKey"], "keep-me");
        if field == "docking" {
            assert_eq!(row[field], correction);
        } else {
            assert_eq!(row[field].as_f64(), Some(correction.parse().unwrap()));
        }
        if field == "fontSize" {
            assert_eq!(
                (row["fontSize"].as_f64(), row["opacity"].as_f64()),
                (Some(120.), Some(20.))
            );
        }
        assert!(ui.find("caption-error").is_none());
    }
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
    for source in [
        json!({"layoutMode":"PRIVATE-bad-layout", "resetTrigger":-1}),
        json!({"layoutMode":"triple", "futureKey":"keep-me"}),
        json!({"resetTrigger":-1, "futureKey":"keep-me"}),
    ] {
        let (_dir, paths, runtime) = seed(source.clone(), false);
        let mut ui = app("settings", runtime);
        press(&mut ui, ROUTE);
        until(&mut ui, |tree| node(tree, "caption-retry").is_some());
        let tree = ui.accessibility_json();
        assert!(state(&tree, "caption-save", "disabled"));
        assert!(!ui.accessibility_action("caption-save", rune::a11y::Action::Click, None));
        assert!(node(&tree, "caption-enabled").is_none());
        assert!(!tree.to_string().contains("PRIVATE-bad-layout"));
        assert!(!tree.to_string().contains("triple"));
        assert!(
            node(&tree, "caption-load-error")
                .unwrap()
                .to_string()
                .contains("Captions settings contain invalid values.")
        );
        press(&mut ui, "caption-retry");
        until(&mut ui, |tree| node(tree, "caption-retry").is_some());
        assert!(state(&ui.accessibility_json(), "caption-save", "disabled"));
        assert!(
            run(ui
                .state
                .runtime_handle()
                .unwrap()
                .settings::<CaptionsSettings>())
            .is_err()
        );
        assert_eq!(raw(&paths, CaptionsSettings::KEY), source);

        // Only a repaired source, not a failed read or retry, can unlock editing.
        let repaired = json!({"fontSize": 135, "opacity": 62, "docking": "top"});
        let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        db.execute(
            "UPDATE settings SET value=?1 WHERE key=?2",
            [repaired.to_string(), CaptionsSettings::KEY.into()],
        )
        .unwrap();
        press(&mut ui, "caption-retry");
        until(&mut ui, |tree| input(tree, "caption-font") == Some("135"));
        let tree = ui.accessibility_json();
        assert!(node(&tree, "caption-load-error").is_none());
        assert_eq!(input(&tree, "caption-opacity"), Some("62"));
        assert!(state(&tree, "caption-dock-top", "selected"));
        assert_eq!(raw(&paths, CaptionsSettings::KEY), repaired);
    }
}

#[test]
fn quit_recovers_a_rejected_caption_save_after_back_and_allows_retry() {
    let (_dir, paths, runtime) = seed(json!({"fontSize": 100}), true);
    let mut ui = app("settings", runtime);
    edit(&mut ui);
    replace(&mut ui, "caption-font", "145");
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    press(&mut ui, "caption-save");
    press(&mut ui, "settings-back");
    assert!(ui.find(ROUTE).is_some());
    ui.request_quit(rune::QuitReason::User);
    ui.frame(DT);
    assert!(ui.state.runtime_handle().is_some());
    db.execute_batch("COMMIT").unwrap();
    until_view(&mut ui, |ui| {
        assert!(
            ui.state.runtime_handle().is_some(),
            "lost rejected caption save on quit"
        );
        let tree = ui.accessibility_json();
        node(&tree, "caption-error").is_some() && !state(&tree, "caption-save", "disabled")
    });
    ui.request_quit(rune::QuitReason::User);
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert_eq!(input(&tree, "caption-font"), Some("145"));
    assert!(!tree.to_string().contains("private write diagnostic"));
    assert_eq!(stored(&ui).font_size, 100.);
    db.execute_batch("DROP TRIGGER deny_caption; DROP TRIGGER deny_caption_update;")
        .unwrap();
    drop(db);
    save(&mut ui);
    assert_eq!(stored(&ui).font_size, 145.);
    ui.request_quit(rune::QuitReason::User);
    until_view(&mut ui, |ui| ui.state.runtime_handle().is_none());
}

#[test]
fn a_denied_save_after_back_reopens_the_submitted_draft_for_retry() {
    let (_dir, paths, runtime) = seed(json!({"fontSize": 100, "opacity": 70}), true);
    let mut ui = app("settings", runtime);
    edit(&mut ui);
    replace(&mut ui, "caption-font", "145");
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    press(&mut ui, "caption-save");
    assert!(state(&ui.accessibility_json(), "caption-save", "disabled"));
    press(&mut ui, "settings-back");
    assert!(ui.find(ROUTE).is_some());
    press(&mut ui, ROUTE);
    db.execute_batch("COMMIT").unwrap();
    until(&mut ui, |tree| {
        node(tree, "caption-error").is_some() && !state(tree, "caption-save", "disabled")
    });
    let tree = ui.accessibility_json();
    assert_eq!(input(&tree, "caption-font"), Some("145"));
    assert!(tree.to_string().contains("Your edits are still here"));
    assert!(!tree.to_string().contains("write denied"));
    assert!(node(&tree, "caption-saved").is_none());
    assert_eq!(stored(&ui).font_size, 100.);
    db.execute_batch("DROP TRIGGER deny_caption; DROP TRIGGER deny_caption_update;")
        .unwrap();
    let handle = ui.state.runtime_handle().unwrap();
    run(handle.update::<CaptionsSettings>(|s| s.opacity = 55.)).unwrap();
    until(&mut ui, |tree| input(tree, "caption-opacity") == Some("55"));
    assert_eq!(input(&ui.accessibility_json(), "caption-font"), Some("145"));
    save(&mut ui);
    assert!(ui.find("caption-error").is_none());
    let saved = stored(&ui);
    assert_eq!((saved.font_size, saved.opacity), (145., 55.));
}

#[test]
fn failed_visibility_and_editor_writes_restore_the_prior_style_and_keep_the_draft() {
    let (_dir, paths, runtime) = seed(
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
    assert!(ui.find("stage-captions").unwrap().1 > SIZE.1 / 2.);
    let before = stored(&ui);
    press(&mut ui, "stage-caption-toggle");
    until(&mut ui, |tree| node(tree, "stage-caption-error").is_some());
    let tree = ui.accessibility_json();
    assert!(state(&tree, "stage-caption-toggle", "checked"));
    assert!(ui.find("stage-caption-active").is_some());
    assert!(ui.find("stage-captions").unwrap().1 > SIZE.1 / 2.);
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
    assert!(!tree.to_string().contains("write denied"));
    assert_eq!(input(&tree, "caption-opacity"), Some("80"));
    assert!(!state(&tree, "caption-save", "disabled"));
    assert!(node(&tree, "caption-saved").is_none());
    assert_eq!(stored(&ui), before);

    // Leave during a second attempt. A successful stage toggle must update
    // the retained draft's clean switch, even though the stage was optimistic.
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    press(&mut ui, "caption-save");
    press(&mut ui, "settings-back");
    db.execute_batch("COMMIT").unwrap();
    until(&mut ui, |tree| {
        node(tree, "stage-caption-error").is_some()
            && !state(tree, "stage-caption-toggle", "disabled")
    });
    db.execute_batch("DROP TRIGGER deny_caption; DROP TRIGGER deny_caption_update;")
        .unwrap();
    press(&mut ui, "stage-caption-toggle");
    until(&mut ui, |tree| {
        !state(tree, "stage-caption-toggle", "checked")
            && !state(tree, "stage-caption-toggle", "disabled")
    });
    let hidden = stored(&ui);
    assert!(!hidden.enabled);
    assert_eq!(hidden.opacity, 70.);
    press(&mut ui, "stage-more");
    press(&mut ui, "stage-edit-captions");
    until(&mut ui, |tree| {
        input(tree, "caption-opacity") == Some("80") && !state(tree, "caption-save", "disabled")
    });
    let tree = ui.accessibility_json();
    assert!(!state(&tree, "caption-enabled", "checked"));
    assert!(tree.to_string().contains("Captions are off."));
    assert!(node(&tree, "caption-saved").is_none());
    save(&mut ui);
    assert_eq!(
        stored(&ui),
        CaptionsSettings {
            opacity: 80.,
            ..hidden
        }
    );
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
