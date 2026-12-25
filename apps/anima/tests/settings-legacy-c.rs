// SPDX-License-Identifier: MIT
//! Legacy Flutter settings-screen, captions, strip, theme hash and catalog cases.
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, test_app};
use anima_core::settings::{
    CaptionLayoutMode, CaptionsSettings, ControlStripDockedEdge, ControlStripSettings,
    GeneralSettings, HeadTetheredCaptionOffset, SettingsSection, StageModelSettings, ThemeSettings,
};
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime as AppRuntime};
use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::Value;
use std::time::Duration;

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
    if let Some(key) = tree.get("key").and_then(rune::rune_json::Value::as_str) {
        if key.starts_with("settings-search-result-") {
            keys.push(key.to_owned());
        }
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

fn stored(paths: &ProfilePaths, key: &str) -> Value {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let raw: String = connection
        .query_row(
            "select value from settings where key = ?1",
            rusqlite::params![key],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&raw).unwrap()
}

#[test]
fn caption_write_failure_surfaces_safe_error_without_success() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    seed(
        &paths,
        CaptionsSettings::KEY,
        r#"{"enabled":"write denied"}"#,
    );
    let runtime = open(&paths);
    let error = executor()
        .block_on(
            runtime
                .handle()
                .update::<CaptionsSettings>(|captions| captions.enabled = false),
        )
        .unwrap_err();
    assert!(matches!(error, SettingsError::Storage));
    let text = error.to_string();
    assert!(text.contains("Settings could not be read or saved"));
    assert!(
        !text.contains("write denied"),
        "raw storage text is never rendered"
    );
    assert_eq!(
        stored(&paths, CaptionsSettings::KEY)["enabled"],
        "write denied"
    );
    executor().block_on(runtime.shutdown()).unwrap();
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
                match events.recv().await.unwrap() {
                    anima_runtime::AppEvent::Core(anima_core::CoreEvent::SettingsChanged {
                        key,
                    }) => return key,
                    _ => {}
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
    let base = ThemeSettings::default();
    let copy = ThemeSettings {
        hue: 220.44,
        hue_dynamic: false,
        chroma_multiplier: 1.0,
        dark: true,
    };
    assert_eq!(base, copy);
    assert_eq!(base, base.clone());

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
    assert_eq!(results(&rt), ["settings-search-result-area-memory"]);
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
    assert_eq!(results(&rt), ["settings-search-result-area-memory"]);
    let tree = rt.accessibility_json().to_string();
    assert!(
        !tree.contains("settings-path-"),
        "flat search has no nested topology path rows"
    );
    assert!(!tree.contains("shortLabel"));
}
