// SPDX-License-Identifier: MIT
//! Legacy Flutter settings-screen, captions, strip, theme hash and catalog cases.
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{
    CaptionLayoutMode, CaptionsSettings, CardsSettings, ControlStripDockedEdge,
    ControlStripSettings, GeneralSettings, HeadTetheredCaptionOffset, SettingsSection,
    StageModelSettings, ThemeSettings,
};
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime as AppRuntime};
use rune::{Env, Key, KeyEvent, Runtime, rune_json::Value as Node};
use serde_json::Value;
use std::time::{Duration, Instant};

const SIZE: (f32, f32) = (920.0, 1400.0);
const DT: f64 = 1.0 / 60.0;

fn node<'a>(tree: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
    if tree.get("key").and_then(rune::rune_json::Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn result_keys(tree: &rune::rune_json::Value, keys: &mut Vec<String>) {
    if let Some(key) = tree.get("key").and_then(rune::rune_json::Value::as_str)
        && key.starts_with("settings-search-result-")
    {
        keys.push(key.to_owned());
    }
    if let Some(children) = tree
        .get("children")
        .and_then(rune::rune_json::Value::as_array)
    {
        for child in children {
            result_keys(child, keys);
        }
    }
}

fn results(rt: &Runtime<State>) -> Vec<String> {
    let mut keys = Vec::new();
    result_keys(&rt.accessibility_json(), &mut keys);
    keys
}

fn type_text(rt: &mut Runtime<State>, text: &str) {
    for ch in text.chars() {
        rt.key(KeyEvent::from(Key::Text(ch.to_string())));
        rt.frame(DT);
    }
}

fn settings() -> Runtime<State> {
    let mut rt =
        test_app("settings", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    rt
}

fn executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn open(paths: &ProfilePaths) -> AppRuntime {
    executor().block_on(async { AppRuntime::open(paths.clone()).unwrap() })
}

fn seed(paths: &ProfilePaths, key: &str, value: &str) {
    if !paths.data.join("airi.sqlite").exists() {
        let created = open(paths);
        executor().block_on(created.shutdown()).unwrap();
    }
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, 0)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![key, value],
        )
        .unwrap();
}

fn raw_stored(paths: &ProfilePaths, key: &str) -> String {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .query_row(
            "select value from settings where key = ?1",
            rusqlite::params![key],
            |row| row.get(0),
        )
        .unwrap()
}

fn stored(paths: &ProfilePaths, key: &str) -> Value {
    serde_json::from_str(&raw_stored(paths, key)).unwrap()
}

fn preferences(paths: &ProfilePaths) -> Runtime<State> {
    let profile = AppRuntime::open(paths.clone()).unwrap();
    executor()
        .block_on(profile.handle().skip_onboarding())
        .unwrap();
    let mut ui = test_app_with_runtime("settings", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.);
    ui
}

fn state(tree: &Node, key: &str, flag: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Node::as_array)
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(flag)))
}

fn press(ui: &mut Runtime<State>, key: &str) {
    ui.update(|_, tx| tx.scroll_into_view(key));
    ui.frame(DT);
    ui.click(key);
    ui.frame(DT);
}

fn wait_for(ui: &mut Runtime<State>, key: &str) -> Node {
    wait_for_tree(ui, key, |tree| node(tree, key).is_some())
}

fn wait_for_tree(ui: &mut Runtime<State>, expected: &str, ready: impl Fn(&Node) -> bool) -> Node {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        let tree = ui.accessibility_json();
        if ready(&tree) {
            return tree;
        }
        assert!(Instant::now() < deadline, "missing {expected}");
        std::thread::yield_now();
    }
}

#[test]
fn caption_write_failure_surfaces_safe_error_without_success() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let malformed = r#"{"enabled":"write denied"}"#;
    seed(&paths, CaptionsSettings::KEY, malformed);
    let runtime = open(&paths);
    let workers = executor();
    let disable = || {
        workers
            .block_on(
                runtime
                    .handle()
                    .update::<CaptionsSettings>(|captions| captions.enabled = false),
            )
            .unwrap_err()
    };
    let invalid = disable();
    assert!(matches!(invalid, SettingsError::Invalid));
    assert!(!invalid.to_string().contains("write denied"));
    assert_eq!(raw_stored(&paths, CaptionsSettings::KEY), malformed);

    let original = r#"{"enabled":true}"#;
    seed(&paths, CaptionsSettings::KEY, original);
    drop(reject_writes::<CaptionsSettings>(&paths));
    let error = disable();
    assert!(matches!(error, SettingsError::Storage));
    let text = error.to_string();
    assert!(text.contains("Settings could not be read or saved"));
    assert!(!text.contains("private SQL detail"));
    assert_eq!(raw_stored(&paths, CaptionsSettings::KEY), original);
    workers.block_on(runtime.shutdown()).unwrap();
}

#[test]
fn caption_settings_round_trip_without_an_overlay() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(&paths);
    let handle = runtime.handle();
    executor().block_on(async {
        let saved = handle
            .update::<CaptionsSettings>(|captions| {
                captions.enabled = false;
                captions.font_size = 150.0;
                captions.opacity = 20.0;
                captions.docking = "top".into();
            })
            .await
            .unwrap();
        assert!(!saved.enabled);
        assert_eq!(saved.font_size, 150.0);
        assert_eq!(saved.opacity, 20.0);
        assert_eq!(saved.docking, "top");

        let toggled = handle
            .update::<CaptionsSettings>(|captions| {
                captions.enabled = true;
                captions.docking = "bottom".into();
            })
            .await
            .unwrap();
        assert!(toggled.enabled);
        assert_eq!(toggled.docking, "bottom");
        let reread = handle.settings::<CaptionsSettings>().await.unwrap();
        assert_eq!(
            reread.font_size, 150.0,
            "re-entering the stage rereads authoritative values"
        );
        assert_eq!(reread.docking, "bottom");
    });
    executor().block_on(runtime.shutdown()).unwrap();
}

#[test]
fn captions_parse_camel_case_and_ignore_legacy_snake_case() {
    let top: CaptionsSettings =
        serde_json::from_str(r#"{"docking":"top","fontSize":150,"opacity":40}"#).unwrap();
    assert_eq!(top.docking, "top");
    assert_eq!(top.font_size, 150.0);
    assert_eq!(top.opacity, 40.0);

    let legacy: CaptionsSettings =
        serde_json::from_str(r#"{"docking":"top","font_size":150,"opacity":40}"#).unwrap();
    assert_eq!(
        legacy.font_size, 100.0,
        "Rust typed settings do not migrate snake_case keys"
    );
    assert_eq!(legacy.opacity, 40.0);

    let both: CaptionsSettings =
        serde_json::from_str(r#"{"fontSize":90,"font_size":150}"#).unwrap();
    assert_eq!(both.font_size, 90.0);

    let head: CaptionsSettings = serde_json::from_str(
        r#"{"docking":"head","headTetheredCaptionEnabled":true,"headTetheredCaptionOffset":{"x":8,"y":-40},"headTetheredCaptionFollowStrength":65}"#,
    )
    .unwrap();
    assert_eq!(head.docking, "head");
    assert!(head.head_tethered_caption_enabled);
    assert_eq!(
        head.head_tethered_caption_offset,
        HeadTetheredCaptionOffset { x: 8.0, y: -40.0 }
    );
    assert_eq!(head.head_tethered_caption_follow_strength, 65.0);
}

#[test]
fn captions_storage_rejects_malformed_field_types() {
    for (key, bad) in [
        ("enabled", r#""yes""#),
        ("enabled", "1"),
        ("followStageVisibility", "0"),
        ("headTetheredCaptionEnabled", "null"),
        ("layoutMode", r#""grid""#),
        ("layoutMode", "1"),
        ("fontSize", r#""big""#),
        ("docking", "123"),
        ("resetTrigger", "-1"),
        ("resetTrigger", "1.0"),
        ("resetTrigger", r#""0""#),
        ("headTetheredCaptionOffset", r#""offset""#),
        ("headTetheredCaptionOffset", "[0,-15]"),
    ] {
        let json = serde_json::json!({ key: serde_json::from_str::<Value>(bad).unwrap() });
        assert!(
            serde_json::from_value::<CaptionsSettings>(json.clone()).is_err(),
            "{key}={bad} must fail closed"
        );
    }
    let defaults: CaptionsSettings = serde_json::from_str("{}").unwrap();
    assert!(defaults.enabled);
    assert_eq!(defaults.docking, "bottom");
    assert_eq!(defaults.font_size, 100.0);
    assert_eq!(defaults.opacity, 20.0);
    assert_eq!(
        defaults.head_tethered_caption_offset,
        HeadTetheredCaptionOffset { x: 0.0, y: -15.0 }
    );
    assert_eq!(defaults.layout_mode, CaptionLayoutMode::Single);

    let trigger: CaptionsSettings = serde_json::from_str(r#"{"resetTrigger":42}"#).unwrap();
    assert_eq!(trigger.reset_trigger, 42);
    let zero: CaptionsSettings = serde_json::from_str(r#"{"resetTrigger":0}"#).unwrap();
    assert_eq!(zero.reset_trigger, 0);

    // Rust validates field types through serde; numeric ranges are not clamped or rejected.
    let out_of_range: CaptionsSettings =
        serde_json::from_str(r#"{"fontSize":999,"opacity":101,"docking":"left"}"#).unwrap();
    assert_eq!(out_of_range.font_size, 999.0);
    assert_eq!(out_of_range.opacity, 101.0);
    assert_eq!(out_of_range.docking, "left");

    assert!(
        serde_json::from_value::<CaptionsSettings>(serde_json::json!({"fontSize": null})).is_err()
    );
    assert!(
        serde_json::from_value::<CaptionsSettings>(serde_json::json!({"opacity": null})).is_err()
    );
}

#[test]
fn captions_offset_missing_coordinates_use_documented_defaults() {
    let x_only: CaptionsSettings =
        serde_json::from_str(r#"{"headTetheredCaptionOffset":{"x":5}}"#).unwrap();
    assert_eq!(
        x_only.head_tethered_caption_offset,
        HeadTetheredCaptionOffset { x: 5.0, y: -15.0 }
    );
    let y_only: CaptionsSettings =
        serde_json::from_str(r#"{"headTetheredCaptionOffset":{"y":-3}}"#).unwrap();
    assert_eq!(
        y_only.head_tethered_caption_offset,
        HeadTetheredCaptionOffset { x: 0.0, y: -3.0 }
    );
    let empty: CaptionsSettings =
        serde_json::from_str(r#"{"headTetheredCaptionOffset":{}}"#).unwrap();
    assert_eq!(
        empty.head_tethered_caption_offset,
        HeadTetheredCaptionOffset { x: 0.0, y: -15.0 }
    );
    let valid: CaptionsSettings =
        serde_json::from_str(r#"{"headTetheredCaptionOffset":{"x":0,"y":-15}}"#).unwrap();
    assert_eq!(
        valid.head_tethered_caption_offset,
        HeadTetheredCaptionOffset { x: 0.0, y: -15.0 }
    );
    let valid_float: CaptionsSettings =
        serde_json::from_str(r#"{"headTetheredCaptionOffset":{"x":0.0,"y":-15.0}}"#).unwrap();
    assert_eq!(
        valid_float.head_tethered_caption_offset,
        HeadTetheredCaptionOffset { x: 0.0, y: -15.0 }
    );
    assert!(
        serde_json::from_str::<CaptionsSettings>(
            r#"{"headTetheredCaptionOffset":{"x":"0","y":-15}}"#
        )
        .is_err()
    );
}

#[test]
fn general_updates_preserve_retired_keys_and_emit_committed_changes() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    seed(
        &paths,
        GeneralSettings::KEY,
        r#"{"language":"en","disableTransitions":true,"usePageSpecificTransitions":true,"websocketSecureEnabled":false,"autostart":false,"remoteSyncEnabled":true}"#,
    );
    // The core event relay is owned by the executor that opens the profile.
    let workers = executor();
    let runtime = workers.block_on(async { AppRuntime::open(paths.clone()).unwrap() });
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    workers.block_on(async {
        let saved = handle
            .update::<GeneralSettings>(|general| {
                general.autostart = true;
                general.websocket_secure_enabled = true;
                general.disable_transitions = false;
                general.language = "ja".into();
            })
            .await
            .unwrap();
        assert!(saved.autostart);
        assert!(saved.websocket_secure_enabled);
        assert!(!saved.disable_transitions);
        assert!(saved.use_page_specific_transitions);
        assert_eq!(saved.language, "ja");
        assert!(saved.remote_sync_enabled);
        let event = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let anima_runtime::AppEvent::Core(anima_core::CoreEvent::SettingsChanged {
                    key,
                }) = events.recv().await.unwrap()
                {
                    return key;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(event, GeneralSettings::KEY);
        let persisted = stored(&paths, GeneralSettings::KEY);
        assert_eq!(
            persisted["remoteSyncEnabled"], true,
            "retired key is preserved, never rewritten"
        );
        assert_eq!(persisted["language"], "ja");
        assert_eq!(
            handle.settings::<GeneralSettings>().await.unwrap().language,
            "ja"
        );
    });
    workers.block_on(runtime.shutdown()).unwrap();
}

#[test]
fn general_reload_after_local_recovery_rebases_only_clean_fields() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    seed(
        &paths,
        GeneralSettings::KEY,
        r#"{"language":"en","disableTransitions":true}"#,
    );
    let mut ui = preferences(&paths);
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let ready = concat!("Runtime: Anima ", env!("CARGO_PKG_VERSION"));
    let status = |tree: &Node, label: &str| {
        node(tree, "settings-runtime-status")
            .and_then(|row| row.get("name"))
            .and_then(Node::as_str)
            == Some(label)
    };
    let language = |tree: &Node, code: &str| {
        node(tree, "general-language")
            .and_then(|field| node(field, "input"))
            .and_then(|input| input.get("value"))
            .and_then(Node::as_str)
            == Some(code)
    };
    let revisit = |ui: &mut Runtime<State>| {
        press(ui, "settings-route-area-about");
        assert_eq!(ui.state.screen, Screen::About);
        press(ui, "settings-back");
        assert_eq!(ui.state.screen, Screen::Settings);
    };
    wait_for_tree(&mut ui, ready, |tree| status(tree, ready));
    press(&mut ui, "general-reduce-motion");
    // Change storage without publishing an invalidation. Repeating a healthy
    // status is not a reason to reload General or replace an in-progress edit.
    seed(
        &paths,
        GeneralSettings::KEY,
        r#"{"language":"de","disableTransitions":true}"#,
    );
    revisit(&mut ui);
    let tree = wait_for_tree(&mut ui, ready, |tree| status(tree, ready));
    assert!(language(&tree, "en"));
    assert!(!state(&tree, "general-reduce-motion", "checked"));
    assert!(!state(&tree, "general-save", "disabled"));

    db.execute_batch("ALTER TABLE messages RENAME TO offline_messages")
        .unwrap();
    revisit(&mut ui);
    let tree = wait_for_tree(&mut ui, "failed health check", |tree| {
        status(tree, "Runtime: unavailable")
    });
    assert!(!state(&tree, "general-save", "disabled"));
    assert!(node(&tree, "general-load-error").is_none());
    db.execute_batch("ALTER TABLE offline_messages RENAME TO messages")
        .unwrap();
    revisit(&mut ui);
    let tree = wait_for_tree(&mut ui, "recovered German preference", |tree| {
        status(tree, ready) && language(tree, "de")
    });
    assert!(!state(&tree, "general-reduce-motion", "checked"));
    assert!(!state(&tree, "general-save", "disabled"));

    seed(&paths, GeneralSettings::KEY, r#"{"language":false}"#);
    ui.update(|s, _| s.refresh());
    let tree = wait_for(&mut ui, "general-load-error");
    assert!(language(&tree, "de"));
    assert!(state(&tree, "general-save", "disabled"));
    assert!(!state(&tree, "general-reduce-motion", "checked"));
    // Retry just this row. An unrelated broken card preference must not
    // prevent recovery, trigger a profile error, or get overwritten.
    let broken_cards = r#""private-card-data""#;
    seed(&paths, CardsSettings::KEY, broken_cards);
    seed(
        &paths,
        GeneralSettings::KEY,
        r#"{"language":"ja","disableTransitions":true,"autostart":false,"usePageSpecificTransitions":true,"websocketSecureEnabled":false,"remoteSyncEnabled":true}"#,
    );
    press(&mut ui, "general-retry");
    let tree = wait_for_tree(&mut ui, "corrected Japanese preference", |tree| {
        language(tree, "ja") && node(tree, "general-load-error").is_none()
    });
    assert_eq!(
        node(&tree, "general-locale")
            .unwrap()
            .get("name")
            .and_then(Node::as_str),
        Some("Requested: ja. Interface: English only.")
    );
    assert!(!tree.to_string().contains("Could not refresh the profile"));
    assert!(!state(&tree, "general-reduce-motion", "checked"));
    assert!(!state(&tree, "general-save", "disabled"));
    press(&mut ui, "general-save");
    wait_for(&mut ui, "general-saved");
    let saved = stored(&paths, GeneralSettings::KEY);
    assert_eq!(saved["language"], "ja");
    assert_eq!(saved["disableTransitions"], false);
    assert_eq!(saved["autostart"], false);
    assert_eq!(saved["usePageSpecificTransitions"], true);
    assert_eq!(saved["websocketSecureEnabled"], false);
    assert_eq!(saved["remoteSyncEnabled"], true);
    assert_eq!(raw_stored(&paths, CardsSettings::KEY), broken_cards);
}

#[test]
fn general_read_error_hides_private_values_and_offers_local_retry() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let broken = r#"{"language":"secret","disableTransitions":"abc123"}"#;
    seed(&paths, GeneralSettings::KEY, broken);
    let mut ui = preferences(&paths);
    let tree = wait_for(&mut ui, "general-load-error");
    let alert = node(&tree, "general-load-error").unwrap();
    assert_eq!(alert.get("role").and_then(Node::as_str), Some("alert"));
    assert_eq!(
        alert.get("name").and_then(Node::as_str),
        Some("Could not read general preferences. Retry before saving changes.")
    );
    assert!(!state(&tree, "general-retry", "disabled"));
    assert!(state(&tree, "general-save", "disabled"));
    assert!(node(&tree, "general-language").is_none());
    let visible = tree.to_string();
    assert!(!visible.contains("secret"));
    assert!(!visible.contains("abc123"));
    assert_eq!(raw_stored(&paths, GeneralSettings::KEY), broken);
    seed(&paths, GeneralSettings::KEY, r#"{"language":"it"}"#);
    press(&mut ui, "general-retry");
    let tree = wait_for(&mut ui, "general-language");
    assert!(node(&tree, "general-load-error").is_none());
    assert_eq!(
        node(&tree, "general-locale")
            .unwrap()
            .get("name")
            .and_then(Node::as_str),
        Some("Requested: it. Interface: English only.")
    );
    assert!(state(&tree, "general-save", "disabled"));
}

#[test]
fn failing_section_stays_isolated_from_siblings() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    seed(
        &paths,
        GeneralSettings::KEY,
        r#"{"language":"en","remoteSyncEnabled":true}"#,
    );
    seed(
        &paths,
        ThemeSettings::KEY,
        r#"{"dark":"theme decode failed"}"#,
    );
    let runtime = open(&paths);
    let handle = runtime.handle();
    executor().block_on(async {
        let general = handle.settings::<GeneralSettings>().await.unwrap();
        assert_eq!(general.language, "en");
        let saved = handle
            .update::<GeneralSettings>(|general| general.language = "en".into())
            .await
            .unwrap();
        assert_eq!(saved.language, "en");
        let theme = handle.settings::<ThemeSettings>().await;
        assert!(matches!(theme, Err(SettingsError::Storage)));
        let text = theme.unwrap_err().to_string();
        assert!(
            !text.contains("theme decode failed"),
            "raw decode text is never surfaced"
        );
    });
    executor().block_on(runtime.shutdown()).unwrap();
}

#[test]
fn unreadable_theme_blocks_only_appearance_and_keeps_decode_details_private() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let broken = r#"{"dark":"theme decode failed"}"#;
    seed(&paths, ThemeSettings::KEY, broken);
    seed(
        &paths,
        GeneralSettings::KEY,
        r#"{"language":"en","disableTransitions":true}"#,
    );
    seed(&paths, CaptionsSettings::KEY, r#"{"enabled":true}"#);
    seed(
        &paths,
        ControlStripSettings::KEY,
        r##"{"backgroundTint":"#171717","collapsed":false}"##,
    );
    let mut ui = preferences(&paths);
    assert!(
        !ui.accessibility_json()
            .to_string()
            .contains("theme decode failed")
    );
    press(&mut ui, "general-reduce-motion");
    assert!(!state(&ui.accessibility_json(), "general-save", "disabled"));
    press(&mut ui, "general-save");
    wait_for(&mut ui, "general-saved");
    let general = stored(&paths, GeneralSettings::KEY);
    assert_eq!(general["language"], "en");
    assert_eq!(general["disableTransitions"], false);

    press(&mut ui, "settings-route-area-appearance");
    let tree = wait_for(&mut ui, "appearance-load-error");
    let error = node(&tree, "appearance-load-error").unwrap();
    assert_eq!(error.get("role").and_then(Node::as_str), Some("alert"));
    assert!(!tree.to_string().contains("theme decode failed"));
    assert!(state(&tree, "appearance-save", "disabled"));
    assert!(node(&tree, "appearance-dark").is_none());
    ui.click("settings-back");
    for (route, switch, save, saved) in [
        (
            "settings-route-stage-controls",
            "strip-collapsed",
            "strip-save",
            "strip-saved",
        ),
        (
            "settings-route-stage-captions",
            "caption-enabled",
            "caption-save",
            "caption-saved",
        ),
    ] {
        press(&mut ui, route);
        wait_for(&mut ui, switch);
        press(&mut ui, switch);
        assert!(!state(&ui.accessibility_json(), save, "disabled"));
        press(&mut ui, save);
        wait_for(&mut ui, saved);
        ui.click("settings-back");
    }
    let strip = stored(&paths, ControlStripSettings::KEY);
    assert_eq!(strip["collapsed"], true);
    assert_eq!(strip["backgroundTint"], "#171717");
    assert_eq!(stored(&paths, CaptionsSettings::KEY)["enabled"], false);
    assert_eq!(raw_stored(&paths, ThemeSettings::KEY), broken);
}

#[test]
fn ocean_and_light_mode_require_a_valid_theme_reload_before_save() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let broken = r#"{"hue":12.5,"hueDynamic":false,"chromaMultiplier":"not a number","dark":true,"futureKey":"keep-me"}"#;
    seed(&paths, ThemeSettings::KEY, broken);
    let mut ui = preferences(&paths);
    press(&mut ui, "settings-route-area-appearance");
    let tree = wait_for(&mut ui, "appearance-load-error");
    assert!(state(&tree, "appearance-save", "disabled"));
    assert!(node(&tree, "appearance-reset").is_none());
    assert!(!tree.to_string().contains("not a number"));
    assert_eq!(raw_stored(&paths, ThemeSettings::KEY), broken);

    // A display fallback is not authority to replace a malformed profile row.
    let corrected = broken.replace("\"not a number\"", "1.0");
    seed(&paths, ThemeSettings::KEY, &corrected);
    ui.click("appearance-retry");
    let tree = wait_for(&mut ui, "appearance-dark");
    assert!(node(&tree, "appearance-load-error").is_none());
    assert!(state(&tree, "appearance-dark", "checked"));
    assert!(state(&tree, "appearance-save", "disabled"));
    let ocean = "theme-swatch-ocean-cerulean";
    assert_eq!(
        node(&tree, ocean)
            .unwrap()
            .get("name")
            .and_then(Node::as_str),
        Some("Ocean")
    );
    press(&mut ui, ocean);
    press(&mut ui, "appearance-dark");
    assert_eq!(raw_stored(&paths, ThemeSettings::KEY), corrected);
    ui.click("appearance-save");
    wait_for(&mut ui, "appearance-saved");
    let saved = stored(&paths, ThemeSettings::KEY);
    assert_eq!(saved["hue"], 262.88);
    assert_eq!(saved["hueDynamic"], false);
    assert_eq!(saved["chromaMultiplier"], 1.0);
    assert_eq!(saved["dark"], false);
    assert_eq!(saved["futureKey"], "keep-me");
}

#[test]
fn reset_previews_signature_cyan_and_saves_without_changing_light_mode() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let initial = r#"{"hue":17.58,"hueDynamic":true,"chromaMultiplier":1.5,"dark":false}"#;
    seed(&paths, ThemeSettings::KEY, initial);
    let mut ui = preferences(&paths);
    press(&mut ui, "settings-route-area-appearance");
    assert!(state(
        &ui.accessibility_json(),
        "appearance-hue",
        "disabled"
    ));
    press(&mut ui, "appearance-reset");
    let tree = ui.accessibility_json();
    assert!(state(&tree, "theme-swatch-ocean-cyan", "selected"));
    assert!(!state(&tree, "appearance-hue", "disabled"));
    assert!(!state(&tree, "appearance-dark", "checked"));
    assert_eq!(raw_stored(&paths, ThemeSettings::KEY), initial);
    ui.click("appearance-save");
    wait_for(&mut ui, "appearance-saved");
    let saved = stored(&paths, ThemeSettings::KEY);
    assert_eq!(saved["hue"], 220.44);
    assert_eq!(saved["hueDynamic"], false);
    assert_eq!(saved["chromaMultiplier"], 1.0);
    assert_eq!(saved["dark"], false);
}

#[test]
fn failed_refresh_holds_the_swatch_until_retry_can_rebase_untouched_fields() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    seed(
        &paths,
        ThemeSettings::KEY,
        r#"{"hue":12.5,"hueDynamic":true,"dark":true}"#,
    );
    let mut ui = preferences(&paths);
    press(&mut ui, "settings-route-area-appearance");
    press(&mut ui, "theme-swatch-warm-crimson");
    let broken = r#"{"hue":"invalid"}"#;
    seed(&paths, ThemeSettings::KEY, broken);
    ui.update(|s, _| s.refresh());
    let blocked = wait_for(&mut ui, "appearance-load-error");
    assert!(state(&blocked, "appearance-save", "disabled"));
    assert_eq!(raw_stored(&paths, ThemeSettings::KEY), broken);
    seed(
        &paths,
        ThemeSettings::KEY,
        r#"{"hue":65.0,"hueDynamic":true,"chromaMultiplier":0.75,"dark":false}"#,
    );
    ui.click("appearance-retry");
    let tree = wait_for(&mut ui, "appearance-dark");
    assert!(!state(&tree, "appearance-dark", "checked"));
    assert!(state(&tree, "theme-swatch-warm-crimson", "selected"));
    assert!(!state(&tree, "appearance-save", "disabled"));
    ui.click("appearance-save");
    wait_for(&mut ui, "appearance-saved");
    let saved = stored(&paths, ThemeSettings::KEY);
    assert_eq!(saved["hue"], 17.58);
    assert_eq!(saved["hueDynamic"], false);
    assert_eq!(saved["chromaMultiplier"], 0.75);
    assert_eq!(saved["dark"], false);
}

fn reject_writes<S: SettingsSection>(paths: &ProfilePaths) -> rusqlite::Connection {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute_batch(&format!(
            "CREATE TRIGGER reject_write BEFORE UPDATE ON settings WHEN NEW.key = '{}'
             BEGIN SELECT RAISE(ABORT, 'private SQL detail'); END;",
            S::KEY
        ))
        .unwrap();
    connection
}

#[test]
fn rejected_theme_save_interrupts_quit_and_preserves_the_choice_for_retry() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let original = r#"{"hue":12.5,"hueDynamic":true,"dark":false}"#;
    seed(&paths, ThemeSettings::KEY, original);
    let mut ui = preferences(&paths);
    press(&mut ui, "settings-route-area-appearance");
    let swatch = "theme-swatch-bloom-indigo";
    press(&mut ui, swatch);
    let connection = reject_writes::<ThemeSettings>(&paths);
    connection.execute_batch("BEGIN IMMEDIATE").unwrap();
    ui.click("appearance-save");
    let pending = ui.accessibility_json();
    assert!(state(&pending, "appearance-save", "disabled"));
    assert!(state(&pending, swatch, "disabled"));
    assert!(node(&pending, "appearance-saved").is_none());
    ui.click("settings-back");
    assert_eq!(ui.state.screen, Screen::Settings);
    ui.request_quit(rune::QuitReason::User);
    ui.frame(DT);
    assert!(
        ui.state.runtime_handle().is_some(),
        "Quit dropped a pending write"
    );
    connection.execute_batch("COMMIT").unwrap();
    let tree = wait_for(&mut ui, "appearance-error");
    assert_eq!(ui.state.screen, Screen::Appearance);
    assert!(!tree.to_string().contains("private SQL detail"));
    assert!(node(&tree, "appearance-saved").is_none());
    assert!(state(&tree, swatch, "selected"));
    assert!(!state(&tree, "appearance-save", "disabled"));
    assert_eq!(raw_stored(&paths, ThemeSettings::KEY), original);
    connection
        .execute_batch("DROP TRIGGER reject_write")
        .unwrap();
    ui.click("appearance-save");
    let saved = wait_for(&mut ui, "appearance-saved");
    assert!(node(&saved, "appearance-error").is_none());
    let theme = stored(&paths, ThemeSettings::KEY);
    assert_eq!(theme["hue"], 293.01);
    assert_eq!(theme["hueDynamic"], false);
    assert_eq!(theme["dark"], false);
}

#[test]
fn reselecting_a_failed_palette_clears_the_alert_and_discard_restores_the_saved_theme() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let original = r#"{"hue":17.58,"hueDynamic":false,"chromaMultiplier":1.5,"dark":false}"#;
    seed(&paths, ThemeSettings::KEY, original);
    let mut ui = preferences(&paths);
    press(&mut ui, "settings-route-area-appearance");
    drop(reject_writes::<ThemeSettings>(&paths));
    press(&mut ui, "appearance-reset");
    for same_choice in ["appearance-reset", "theme-swatch-ocean-cyan"] {
        ui.click("appearance-save");
        wait_for(&mut ui, "appearance-error");
        press(&mut ui, same_choice);
        let tree = ui.accessibility_json();
        assert!(node(&tree, "appearance-error").is_none());
        assert!(!state(&tree, "appearance-save", "disabled"));
    }
    ui.click("appearance-save");
    wait_for(&mut ui, "appearance-discard");
    ui.click("appearance-discard");
    let tree = ui.accessibility_json();
    assert!(state(&tree, "theme-swatch-warm-crimson", "selected"));
    assert!(state(&tree, "appearance-save", "disabled"));
    assert!(node(&tree, "appearance-error").is_none());
    assert!(node(&tree, "appearance-saved").is_none());
    assert_eq!(raw_stored(&paths, ThemeSettings::KEY), original);
}

#[test]
fn appearance_rejects_oversized_theme_extension_keeps_draft_and_leaves_general_editable() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let original = r#"{"hue":12.5,"hueDynamic":true,"chromaMultiplier":1.25,"dark":false,"future":{"nested":[{"id":18446744073709551617,"label":"opaque-theme-private-marker"}],"enabled":true},"futureSibling":"untouched"}"#;
    seed(&paths, ThemeSettings::KEY, original);
    seed(
        &paths,
        GeneralSettings::KEY,
        r#"{"language":"fr","disableTransitions":true,"futureGeneral":{"id":18446744073709551615}}"#,
    );
    let mut ui = preferences(&paths);
    press(&mut ui, "settings-route-area-appearance");
    let swatch = "theme-swatch-bloom-indigo";
    wait_for(&mut ui, swatch);
    press(&mut ui, swatch);
    let draft = ui.accessibility_json();
    assert!(state(&draft, swatch, "selected"));
    assert!(!state(&draft, "appearance-save", "disabled"));
    assert_eq!(raw_stored(&paths, ThemeSettings::KEY), original);
    press(&mut ui, "appearance-save");
    let tree = wait_for_tree(&mut ui, "theme save outcome", |tree| {
        node(tree, "appearance-error").is_some() || node(tree, "appearance-saved").is_some()
    });
    let error = node(&tree, "appearance-error")
        .expect("an unpreservable opaque integer must reject the real Appearance Save");
    assert_eq!(error.get("role").and_then(Node::as_str), Some("alert"));
    assert_eq!(
        error.get("name").and_then(Node::as_str),
        Some("Appearance could not be saved. Your changes are still here; please retry.")
    );
    assert!(!tree.to_string().contains("opaque-theme-private-marker"));
    assert!(node(&tree, "appearance-saved").is_none());
    assert!(state(&tree, swatch, "selected"));
    assert!(!state(&tree, "appearance-save", "disabled"));
    assert!(!state(&tree, "appearance-discard", "disabled"));
    assert_eq!(raw_stored(&paths, ThemeSettings::KEY), original);

    press(&mut ui, "settings-back");
    assert_eq!(ui.state.screen, Screen::Settings);
    let general = wait_for(&mut ui, "general-reduce-motion");
    assert!(state(&general, "general-reduce-motion", "checked"));
    press(&mut ui, "general-reduce-motion");
    press(&mut ui, "general-save");
    wait_for(&mut ui, "general-saved");
    let saved_general = stored(&paths, GeneralSettings::KEY);
    assert_eq!(saved_general["disableTransitions"], false);
    assert_eq!(saved_general["language"], "fr");
    assert_eq!(
        saved_general["futureGeneral"]["id"].as_u64(),
        Some(u64::MAX)
    );
    assert_eq!(raw_stored(&paths, ThemeSettings::KEY), original);

    press(&mut ui, "settings-route-area-appearance");
    let retained = wait_for(&mut ui, "appearance-error");
    assert!(state(&retained, swatch, "selected"));
    assert!(!state(&retained, "appearance-save", "disabled"));
    assert!(node(&retained, "appearance-saved").is_none());
    assert_eq!(raw_stored(&paths, ThemeSettings::KEY), original);
}

#[test]
fn narrow_palette_fits_the_selected_signature_cyan_label_and_touch_target() {
    let size = (320., 560.);
    let mut ui =
        test_app("appearance", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
    ui.frame(0.);
    let key = "theme-swatch-ocean-cyan";
    ui.update(|_, tx| tx.scroll_into_view(key));
    ui.frame(DT);
    ui.settle_all();
    let elements = ui.elements();
    let button = elements
        .iter()
        .find(|el| !el.exiting && el.key.as_deref() == Some(key))
        .unwrap();
    let [x, _, w, h] = button.rect;
    assert!(x >= 0. && x + w <= size.0 && w >= 48. && h >= 48.);
    let label = elements
        .iter()
        .find(|el| {
            !el.exiting
                && el.path.starts_with(&button.path)
                && el.text.as_deref() == Some("Signature Cyan")
        })
        .unwrap();
    let [width, height] = label.text_size.unwrap();
    assert!(!label.text_cut && width <= label.visible[2] + 1. && height <= label.visible[3] + 1.);
    assert!(state(&ui.accessibility_json(), key, "selected"));
}

#[test]
fn theme_update_preserves_unknown_keys_and_rejects_malformed_storage() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    seed(
        &paths,
        ThemeSettings::KEY,
        r#"{"hue":12.5,"hueDynamic":false,"chromaMultiplier":1.0,"dark":true,"futureKey":"keep-me"}"#,
    );
    let runtime = open(&paths);
    let handle = runtime.handle();
    executor().block_on(async {
        let saved = handle
            .update::<ThemeSettings>(|theme| {
                theme.hue = 262.88;
                theme.dark = false;
            })
            .await
            .unwrap();
        assert_eq!(saved.hue, 262.88);
        assert!(!saved.hue_dynamic);
        assert!(!saved.dark);
        let persisted = stored(&paths, ThemeSettings::KEY);
        assert_eq!(persisted["hue"], 262.88);
        assert_eq!(persisted["dark"], false);
        assert_eq!(persisted["futureKey"], "keep-me");
        let reread = handle.settings::<ThemeSettings>().await.unwrap();
        assert_eq!(reread.hue, 262.88);
        assert!(!reread.dark);
    });
    executor().block_on(runtime.shutdown()).unwrap();

    let broken = ProfilePaths::preview(directory.path()).unwrap();
    seed(
        &broken,
        ThemeSettings::KEY,
        r#"{"chromaMultiplier":"not a number"}"#,
    );
    let reopened = open(&broken);
    let error = executor()
        .block_on(reopened.handle().settings::<ThemeSettings>())
        .unwrap_err();
    assert!(
        matches!(error, SettingsError::Storage),
        "malformed typed value fails closed"
    );
    assert_eq!(
        stored(&broken, ThemeSettings::KEY)["chromaMultiplier"],
        "not a number"
    );
    executor().block_on(reopened.shutdown()).unwrap();
}

#[test]
fn theme_settings_equality_tracks_each_field_and_parsed_defaults() {
    use std::collections::{HashMap, HashSet};
    use std::hash::{DefaultHasher, Hash, Hasher};

    fn hash_of(settings: &ThemeSettings) -> u64 {
        let mut hasher = DefaultHasher::new();
        settings.hash(&mut hasher);
        hasher.finish()
    }

    let base = ThemeSettings::default();
    let copy = ThemeSettings {
        hue: 220.44,
        hue_dynamic: false,
        chroma_multiplier: 1.0,
        dark: true,
    };
    let parsed_own = ThemeSettings {
        hue: 220.44,
        hue_dynamic: false,
        chroma_multiplier: 1.0,
        dark: true,
    };
    assert_eq!(base, copy);
    assert_eq!(base, base.clone());
    assert_eq!(hash_of(&base), hash_of(&copy));
    assert_eq!(hash_of(&base), hash_of(&parsed_own));
    let set: HashSet<ThemeSettings> = [base.clone(), copy.clone(), parsed_own.clone()]
        .into_iter()
        .collect();
    assert_eq!(
        set.len(),
        1,
        "independently equal settings occupy one entry"
    );
    let mut map = HashMap::new();
    map.insert(base.clone(), "stored");
    assert_eq!(map.get(&copy), Some(&"stored"));
    map.insert(copy.clone(), "replaced");
    map.insert(parsed_own, "again");
    assert_eq!(map.len(), 1, "replacing equal keys adds no entry");
    assert_eq!(map.get(&base), Some(&"again"));

    let by_hue = ThemeSettings {
        hue: 221.44,
        ..base.clone()
    };
    let by_dynamic = ThemeSettings {
        hue_dynamic: true,
        ..base.clone()
    };
    let by_chroma = ThemeSettings {
        chroma_multiplier: 1.5,
        ..base.clone()
    };
    let by_dark = ThemeSettings {
        dark: false,
        ..base.clone()
    };
    for other in [&by_hue, &by_dynamic, &by_chroma, &by_dark] {
        assert_ne!(&base, other);
    }
    assert_ne!(by_hue, by_dynamic);
    assert_ne!(by_chroma, by_dark);

    let parsed: ThemeSettings = serde_json::from_str(
        r#"{"hue":220.44,"hueDynamic":false,"chromaMultiplier":1.0,"dark":true}"#,
    )
    .unwrap();
    assert_eq!(parsed, copy);
    let empty: ThemeSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, base);
    let partial: ThemeSettings = serde_json::from_str(r#"{"dark":false}"#).unwrap();
    assert!(!partial.dark);
    assert_eq!(partial.hue, base.hue);
    assert_ne!(partial, base);
    let malformed: Result<ThemeSettings, _> = serde_json::from_str(r#"{"hue":"blue"}"#);
    assert!(
        malformed.is_err(),
        "malformed typed values are rejected rather than defaulted"
    );
}

#[test]
fn stage_model_selection_updates_id_and_preserves_unknown_keys() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    seed(
        &paths,
        StageModelSettings::KEY,
        r#"{"modelId":"preset-vrm-1","extra":"keep-me","scale":1.5,"catalog":[]}"#,
    );
    let runtime = open(&paths);
    let saved = executor()
        .block_on(runtime.handle().update::<StageModelSettings>(|models| {
            models.model_id = "preset-live2d-1".into();
        }))
        .unwrap();
    assert_eq!(saved.model_id, "preset-live2d-1");
    let persisted = stored(&paths, StageModelSettings::KEY);
    assert_eq!(persisted["modelId"], "preset-live2d-1");
    assert_eq!(persisted["extra"], "keep-me");
    assert_eq!(persisted["scale"], 1.5);
    executor().block_on(runtime.shutdown()).unwrap();
}

#[test]
fn control_strip_edges_parse_exactly_and_unknown_edges_fail_closed() {
    for (raw, edge) in [
        ("top", ControlStripDockedEdge::Top),
        ("bottom", ControlStripDockedEdge::Bottom),
        ("left", ControlStripDockedEdge::Left),
        ("right", ControlStripDockedEdge::Right),
    ] {
        let strip: ControlStripSettings =
            serde_json::from_value(serde_json::json!({ "dockedEdge": raw })).unwrap();
        assert_eq!(strip.docked_edge, edge);
    }
    assert!(ControlStripSettings::default().docked_edge == ControlStripDockedEdge::Right);
    for bad in [
        serde_json::json!({"dockedEdge": "diagonal"}),
        serde_json::json!({"dockedEdge": ""}),
        serde_json::json!({"dockedEdge": "TOP"}),
        serde_json::json!({"dockedEdge": null}),
        serde_json::json!({"dockedEdge": 42}),
    ] {
        assert!(
            serde_json::from_value::<ControlStripSettings>(bad.clone()).is_err(),
            "unknown edge fails closed instead of falling back: {bad}"
        );
    }
}

#[test]
fn search_shortcuts_focus_and_clear_without_typing() {
    let mut rt = settings();
    assert_ne!(rt.presented_focus_key(), Some("settings-search"));
    rt.key(KeyEvent::from(Key::Command('k')));
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("settings-search"));
    assert_eq!(
        results(&rt).len(),
        8,
        "command chord focuses search without inserting a character"
    );
    type_text(&mut rt, "memory");
    assert_eq!(
        results(&rt),
        [
            "settings-search-result-area-memory",
            "settings-search-result-mem-dream-signals"
        ]
    );
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(DT);
    rt.frame(DT);
    assert!(
        results(&rt).is_empty(),
        "Escape closes suggestions and clears the query"
    );
    assert!(node(&rt.accessibility_json(), "settings-search-empty").is_none());
}

#[test]
fn search_shortcuts_ignore_plain_key_when_another_control_has_focus() {
    let mut rt = settings();
    rt.update(|_, tx| tx.focus("settings-route-area-card", true));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Text("k".into())));
    rt.frame(DT);
    assert_ne!(
        rt.presented_focus_key(),
        Some("settings-search"),
        "an unmodified key is not a shortcut"
    );
    assert!(results(&rt).is_empty());
    rt.key(KeyEvent::from(Key::Command('k')));
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("settings-search"));
    type_text(&mut rt, "zzz-no-match");
    assert!(results(&rt).is_empty());
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(DT);
    assert_eq!(
        rt.state.screen,
        Screen::Settings,
        "empty result set does not navigate"
    );
    rt.key(KeyEvent::from(Key::Command('k')));
    rt.frame(DT);
    assert_eq!(
        rt.presented_focus_key(),
        Some("settings-search"),
        "repeated command chord is idempotent"
    );
}

#[test]
fn tied_search_matches_keep_source_order() {
    let mut rt = settings();
    rt.click("settings-search");
    type_text(&mut rt, "settings");
    let keys = results(&rt);
    assert_eq!(keys.len(), 12, "bounded result slice");
    let expected = [
        "area-card",
        "area-stage",
        "area-memory",
        "area-providers",
        "area-sessions",
        "area-data",
        "area-appearance",
        "area-voice",
        "area-about",
        "area-chat",
        "area-setup",
        "area-story",
    ]
    .map(|id| format!("settings-search-result-{id}"));
    assert_eq!(keys, expected);
}

#[test]
fn repeat_enter_after_selection_does_not_navigate_twice() {
    let mut rt = settings();
    rt.click("settings-search");
    type_text(&mut rt, "character cards");
    assert_eq!(results(&rt), ["settings-search-result-area-card"]);
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::Cards);
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(DT);
    assert_eq!(
        rt.state.screen,
        Screen::Cards,
        "a repeated submit keeps the selected destination"
    );
}

#[test]
fn search_index_returns_only_flat_matching_destinations() {
    let mut rt = settings();
    rt.click("settings-search");
    type_text(&mut rt, "zzzznope");
    assert!(results(&rt).is_empty());
    assert!(node(&rt.accessibility_json(), "settings-search-empty").is_some());
    rt.click("settings-search-clear");
    type_text(&mut rt, "memory");
    assert_eq!(
        results(&rt),
        [
            "settings-search-result-area-memory",
            "settings-search-result-mem-dream-signals"
        ]
    );
    let tree = rt.accessibility_json().to_string();
    assert!(
        !tree.contains("settings-path-"),
        "flat search has no nested topology path rows"
    );
    assert!(!tree.contains("shortLabel"));
}
