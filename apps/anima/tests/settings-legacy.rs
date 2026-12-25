// SPDX-License-Identifier: MIT
//! Theme settings parsing, startup polarity, malformed storage and palette behavior from Flutter.
#![cfg(feature = "ui-test")]

use anima_app::theme::Theme;
use anima_app::{State, test_app, test_app_with_runtime};
use anima_core::settings::{SettingsSection, ThemeSettings};
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime as AppRuntime};
use rune::rune_json::Value;
use rune::{Env, Runtime};
use std::time::{Duration, Instant};

const SIZE: (f32, f32) = (920.0, 1400.0);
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

fn until(rt: &mut Runtime<State>, condition: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(DT);
        if condition(rt) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "local UI operation did not settle"
        );
        std::thread::yield_now();
    }
}

fn executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn seed(paths: &ProfilePaths, key: &str, value: &str) {
    let runtime = AppRuntime::open(paths.clone()).unwrap();
    executor().block_on(runtime.shutdown()).unwrap();
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, 0)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![key, value],
        )
        .unwrap();
}

fn hue(c: rune::Color) -> f32 {
    let c = c.to_oklab();
    c[2].atan2(c[1]).to_degrees().rem_euclid(360.0)
}

#[test]
fn theme_settings_parse_missing_and_partial_fields_with_stored_defaults() {
    let defaults: ThemeSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(defaults.hue, 220.44);
    assert!(!defaults.hue_dynamic);
    assert_eq!(defaults.chroma_multiplier, 1.0);
    assert!(defaults.dark);

    let partial: ThemeSettings =
        serde_json::from_str(r#"{"dark":false,"chromaMultiplier":0.5}"#).unwrap();
    assert!(!partial.dark);
    assert_eq!(partial.chroma_multiplier, 0.5);
    assert_eq!(partial.hue, 220.44);
    assert!(!partial.hue_dynamic);

    let round_trip: ThemeSettings = serde_json::from_str(
        r#"{"hue":210.5,"hueDynamic":true,"chromaMultiplier":1.3,"dark":false}"#,
    )
    .unwrap();
    assert_eq!(round_trip.hue, 210.5);
    assert!(round_trip.hue_dynamic);
    assert_eq!(round_trip.chroma_multiplier, 1.3);
    assert!(!round_trip.dark);

    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    seed(
        &paths,
        ThemeSettings::KEY,
        r#"{"dark":false,"hueDynamic":true,"extensionLabel":"warm"}"#,
    );
    let runtime = AppRuntime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let saved = executor()
        .block_on(handle.update::<ThemeSettings>(|theme| theme.hue = 200.0))
        .unwrap();
    assert_eq!(saved.hue, 200.0);
    assert!(!saved.dark);
    assert!(saved.hue_dynamic);
    assert_eq!(saved.chroma_multiplier, 1.0);
    executor().block_on(runtime.shutdown()).unwrap();
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let stored: String = connection
        .query_row(
            "select value from settings where key = ?1",
            [ThemeSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(parsed["hue"].as_f64(), Some(200.0));
    assert_eq!(parsed["dark"].as_bool(), Some(false));
    assert_eq!(parsed["hueDynamic"].as_bool(), Some(true));
    assert_eq!(parsed["extensionLabel"].as_str(), Some("warm"));
}

#[test]
fn malformed_theme_values_never_become_partial_light_or_zero_chroma_settings() {
    for bad in [
        r#"{"hue":"not-a-number","hueDynamic":"yes","chromaMultiplier":1.0,"dark":1}"#,
        r#"{"hue":"not-a-number","chromaMultiplier":0.0,"dark":false}"#,
    ] {
        assert!(
            serde_json::from_str::<ThemeSettings>(bad).is_err(),
            "strict serde must reject {bad}"
        );
    }
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let original = r#"{"hue":"not-a-number","chromaMultiplier":0.0,"dark":false}"#;
    seed(&paths, ThemeSettings::KEY, original);
    let runtime = AppRuntime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let error = executor()
        .block_on(handle.settings::<ThemeSettings>())
        .unwrap_err();
    assert!(matches!(error, SettingsError::Storage));
    assert!(matches!(
        executor().block_on(handle.update::<ThemeSettings>(|theme| theme.dark = true)),
        Err(SettingsError::Storage)
    ));
    executor().block_on(runtime.shutdown()).unwrap();
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let stored: String = connection
        .query_row(
            "select value from settings where key = ?1",
            [ThemeSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, original);
}

#[test]
fn invalid_numeric_theme_fields_repair_only_the_bad_component_and_keep_polarity() {
    let repaired = Theme::at_millis(
        &ThemeSettings {
            hue: f64::NAN,
            chroma_multiplier: 0.0,
            dark: false,
            ..Default::default()
        },
        false,
        0,
    );
    assert!(!repaired.dark);
    let reference = Theme::at_millis(
        &ThemeSettings {
            hue: 220.44,
            chroma_multiplier: 0.0,
            dark: false,
            ..Default::default()
        },
        false,
        0,
    );
    assert_eq!(
        repaired.accent, reference.accent,
        "malformed hue keeps the established hue and zero chroma"
    );
    assert!((repaired.accent.r - repaired.accent.g).abs() < 0.00001);
    assert!((repaired.accent.g - repaired.accent.b).abs() < 0.00001);
    assert!(
        repaired.bg.luminance() > 0.85,
        "valid light polarity survives a malformed hue"
    );
}

#[test]
fn seed_hues_follow_requested_angle_and_distinct_hues_stay_opaque() {
    for requested in [220.44, 10.0] {
        let t = Theme::at_millis(
            &ThemeSettings {
                hue: requested,
                ..Default::default()
            },
            false,
            0,
        );
        let delta = (hue(t.accent) - requested as f32).abs().rem_euclid(360.0);
        assert!(
            delta.min(360.0 - delta) < 10.0,
            "accent hue must track {requested}"
        );
    }
    let red = Theme::at_millis(
        &ThemeSettings {
            hue: 0.0,
            ..Default::default()
        },
        false,
        0,
    )
    .accent;
    let green = Theme::at_millis(
        &ThemeSettings {
            hue: 120.0,
            ..Default::default()
        },
        false,
        0,
    )
    .accent;
    let blue = Theme::at_millis(
        &ThemeSettings {
            hue: 240.0,
            ..Default::default()
        },
        false,
        0,
    )
    .accent;
    for color in [red, green, blue] {
        assert_eq!(color.a, 1.0);
    }
    assert_ne!(red, green);
    assert_ne!(green, blue);
    assert_ne!(red, blue);
}

#[test]
fn startup_theme_uses_saved_light_polarity_and_live_change_updates_the_mounted_app() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = AppRuntime::open(paths).unwrap();
    let handle = runtime.handle();
    executor()
        .block_on(handle.update::<ThemeSettings>(|theme| {
            theme.dark = false;
            theme.hue = 130.0;
        }))
        .unwrap();
    let mut rt = test_app_with_runtime("appearance", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "appearance-dark")
            .is_some_and(|node| node.get("name").and_then(Value::as_str) == Some("Dark mode · Off"))
    });
    let saved = executor()
        .block_on(handle.settings::<ThemeSettings>())
        .unwrap();
    assert_eq!(saved.hue, 130.0);
    assert!(!saved.dark);

    executor()
        .block_on(handle.update::<ThemeSettings>(|theme| theme.dark = true))
        .unwrap();
    rt.update(|state, _| state.refresh());
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "appearance-dark")
            .is_some_and(|node| node.get("name").and_then(Value::as_str) == Some("Dark mode · On"))
    });
}

#[test]
fn failed_theme_read_keeps_the_dark_defaults_without_resetting_the_profile() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let original = r#"{"dark":"off"}"#;
    seed(&paths, ThemeSettings::KEY, original);
    let mut rt = anima_app::preview_app(directory.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "retry-profile").is_some()
    });
    let tree = rt.accessibility_json().to_string();
    assert!(
        tree.contains("Your profile could not be opened"),
        "corrupt theme fails closed"
    );
    assert!(
        rt.state.runtime_handle().is_none(),
        "refused startup does not attach the profile"
    );
    let defaults = Theme::at_millis(&ThemeSettings::default(), false, 0);
    assert!(defaults.dark);
    rt.click("retry-profile");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "retry-profile").is_some()
            && rt.state.runtime_handle().is_none()
    });
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let stored: String = connection
        .query_row(
            "select value from settings where key = ?1",
            [ThemeSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        stored, original,
        "refused startup preserves the stored theme row"
    );
}

#[test]
fn default_stage_before_any_theme_section_renders_dark() {
    let mut rt =
        test_app("stage", (450.0, 600.0)).headless_runtime((450.0, 600.0), Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "stage-backdrop").is_some()
    });
    let defaults = Theme::at_millis(&ThemeSettings::default(), false, 0);
    assert!(defaults.dark);
    assert!(defaults.bg.luminance() < 0.02);
}
