// SPDX-License-Identifier: MIT
//! Settings catalog, search, theme clock, captions/profile and strip behavior from Flutter.
#![cfg(feature = "ui-test")]

use anima_app::theme::Theme;
use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{
    CaptionLayoutMode, CaptionsSettings, ControlStripDockedEdge, ControlStripSettings,
    GeneralSettings, HeadTetheredCaptionOffset, SettingsSection, ThemeSettings,
    UserProfileSettings,
};
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime as AppRuntime};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Runtime};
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

fn result_keys(tree: &Value, keys: &mut Vec<String>) {
    if let Some(key) = tree.get("key").and_then(Value::as_str)
        && key.starts_with("settings-search-result-")
    {
        keys.push(key.to_owned());
    }
    if let Some(children) = tree.get("children").and_then(Value::as_array) {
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

#[test]
fn search_opens_retained_destinations_and_omits_removed_destinations() {
    for (query, destination, screen) in [
        ("airi card editor", "area-card", Screen::Cards),
        ("data management", "area-data", Screen::Data),
        ("system preferences", "area-appearance", Screen::Appearance),
        ("floating controls", "area-stage", Screen::Stage),
        ("inference providers", "area-providers", Screen::Providers),
        ("memory systems", "area-memory", Screen::Memory),
        (
            "companion connectors",
            "area-integrations",
            Screen::Integrations,
        ),
        ("sessions", "area-sessions", Screen::Sessions),
    ] {
        let mut rt = settings();
        rt.click("settings-search");
        type_text(&mut rt, query);
        let key = format!("settings-search-result-{destination}");
        assert!(
            results(&rt).contains(&key),
            "{query} must offer its retained destination"
        );
        rt.click(&key);
        until(&mut rt, |rt| rt.state.screen == screen);
        let control = match screen {
            Screen::Cards => "card-new",
            Screen::Data => "data-export-vault",
            Screen::Providers => "providers-new",
            Screen::Memory => "memory-tab-journal",
            Screen::Integrations => "integrations-mcp",
            Screen::Sessions => "session-new",
            Screen::Appearance => "appearance-dark",
            Screen::Stage => "stage-backdrop",
            _ => unreachable!(),
        };
        assert!(
            node(&rt.accessibility_json(), control).is_some(),
            "{query} must reach {control}"
        );
    }
    let mut rt = settings();
    rt.click("settings-search");
    type_text(&mut rt, "companion avatars");
    assert_eq!(results(&rt), ["settings-search-result-stage-models"]);
    rt.click("settings-search-result-stage-models");
    until(&mut rt, |rt| rt.find("model-customizer-reload").is_some());
    assert_eq!(rt.state.screen, Screen::Settings);
    rt.click("settings-back");
    rt.click("settings-search");
    type_text(&mut rt, "stickers");
    rt.click("settings-search-result-stage-stickers");
    until(&mut rt, |rt| rt.find("stickers-empty").is_some());
    assert!(rt.find("stickers-add").is_some());
    assert_eq!(rt.state.screen, Screen::Settings);
    drop(rt);
    for query in [
        "display models",
        "emotion calibration",
        "discover avatars",
        "the dream state",
        "zzzznope",
    ] {
        let mut rt = settings();
        rt.click("settings-search");
        type_text(&mut rt, query);
        assert!(
            results(&rt).is_empty(),
            "{query} must not offer a removed destination"
        );
        assert!(node(&rt.accessibility_json(), "settings-search-empty").is_some());
        assert_eq!(rt.state.screen, Screen::Settings);
    }
    let mut rt = settings();
    rt.key(KeyEvent::from(Key::Command('k')));
    type_text(&mut rt, "DATA MANAGEMENT");
    rt.key(KeyEvent::from(Key::Enter));
    until(&mut rt, |rt| rt.state.screen == Screen::Data);
    assert_eq!(rt.state.screen, Screen::Data);
}

#[test]
fn search_groups_card_and_provider_entries_with_flat_destination_categories() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(&paths);
    let handle = runtime.handle();
    executor().block_on(async {
        handle
            .create_card("Special Kira", r#"{"name":"Special Kira"}"#.into())
            .await
            .unwrap();
        handle
            .save_provider(anima_runtime::providers::ProviderEdit {
                id: "openai".into(),
                instance_id: "local-test".into(),
                label: "Special Account".into(),
                model: "my-model".into(),
                enabled: true,
                ..Default::default()
            })
            .await
            .unwrap();
    });
    let mut rt = test_app_with_runtime("settings", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.click("settings-search");
    type_text(&mut rt, "special");
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Providers (Chat)")
    });
    assert_eq!(results(&rt).len(), 2);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Character Cards · Edit this character card."));
    assert!(tree.contains("Providers (Chat) · Edit this provider account."));
    rt.click("settings-search-clear");
    type_text(&mut rt, "memory");
    assert_eq!(results(&rt), ["settings-search-result-area-memory"]);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Settings · Review character-scoped summaries")
    );
}

#[test]
fn dynamic_hue_clock_wraps_hourly_and_reduced_motion_freezes_it() {
    let dynamic = ThemeSettings {
        hue: 220.44,
        hue_dynamic: true,
        ..Default::default()
    };
    let first = Theme::at_millis(&dynamic, false, 0);
    let quarter = Theme::at_millis(&dynamic, false, 900_000);
    assert_ne!(
        first.accent, quarter.accent,
        "a fifteen-minute tick shifts the dynamic hue"
    );
    assert_eq!(
        first.accent,
        Theme::at_millis(&dynamic, false, 3_600_000).accent,
        "dynamic hue wraps each hour"
    );
    assert_eq!(
        first.accent,
        Theme::at_millis(&dynamic, true, 900_000).accent,
        "reduced motion freezes dynamic hue"
    );
    let fixed = ThemeSettings {
        hue_dynamic: false,
        ..dynamic.clone()
    };
    assert_eq!(
        Theme::at_millis(&fixed, false, 0).accent,
        Theme::at_millis(&fixed, false, 900_000).accent,
        "fixed hue ignores the clock"
    );
    let reduced = Theme::at_millis(&fixed, true, 0);
    assert!(reduced.reduced_motion);
    assert_eq!(
        reduced.kit.motion.press.map(|motion| motion.0),
        Some(rune::Anim::INSTANT)
    );
    assert!(!Theme::at_millis(&fixed, false, 0).reduced_motion);
}

#[test]
fn general_language_is_persisted_verbatim_and_rejects_malformed_storage() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(&paths);
    let handle = runtime.handle();
    executor().block_on(async {
        let defaults = handle.settings::<GeneralSettings>().await.unwrap();
        assert_eq!(defaults.language, "");
        assert!(defaults.disable_transitions);
        assert!(
            handle
                .saved_settings::<GeneralSettings>()
                .await
                .unwrap()
                .is_none()
        );
        let saved = handle
            .update::<GeneralSettings>(|general| {
                general.language = " JA ".into();
                general.disable_transitions = true;
            })
            .await
            .unwrap();
        assert_eq!(saved.language, " JA ");
        assert!(saved.disable_transitions);
        assert_eq!(
            handle.settings::<GeneralSettings>().await.unwrap().language,
            " JA "
        );
    });
    executor().block_on(runtime.shutdown()).unwrap();

    let malformed = ProfilePaths::preview(directory.path()).unwrap();
    seed(&malformed, GeneralSettings::KEY, "{\"language\":42}");
    let reopened = open(&malformed);
    let error = executor()
        .block_on(reopened.handle().settings::<GeneralSettings>())
        .unwrap_err();
    assert!(matches!(error, SettingsError::Storage));
    executor().block_on(reopened.shutdown()).unwrap();
}

#[test]
fn captions_and_profile_round_trip_and_reject_malformed_shapes() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(&paths);
    let handle = runtime.handle();
    executor().block_on(async {
        let captions = handle
            .update::<CaptionsSettings>(|captions| {
                captions.docking = "top".into();
                captions.layout_mode = CaptionLayoutMode::Multi;
                captions.font_size = 125.0;
                captions.head_tethered_caption_offset =
                    HeadTetheredCaptionOffset { x: -2.25, y: 7.0 };
            })
            .await
            .unwrap();
        assert_eq!(captions.docking, "top");
        assert_eq!(captions.layout_mode, CaptionLayoutMode::Multi);
        assert_eq!(captions.font_size, 125.0);
        assert_eq!(captions.head_tethered_caption_offset.x, -2.25);
        assert_eq!(captions.head_tethered_caption_offset.y, 7.0);

        let profile = handle
            .update::<UserProfileSettings>(|profile| {
                profile.description = "About Kira".into();
                profile.voice_profile_id = "vp-1".into();
            })
            .await
            .unwrap();
        assert_eq!(profile.description, "About Kira");
        assert_eq!(profile.voice_profile_id, "vp-1");
    });
    executor().block_on(runtime.shutdown()).unwrap();

    for (key, raw) in [
        (
            CaptionsSettings::KEY,
            "{\"docking\":\"sideways\",\"layoutMode\":42,\"fontSize\":\"big\",\"headTetheredCaptionOffset\":{\"x\":\"bad\",\"y\":3.5}}",
        ),
        (
            UserProfileSettings::KEY,
            "{\"name\":42,\"description\":\"About Kira\",\"prompt\":true,\"voiceProfileId\":\"vp-1\"}",
        ),
    ] {
        let broken_paths = ProfilePaths::preview(directory.path()).unwrap();
        seed(&broken_paths, key, raw);
        let reopened = open(&broken_paths);
        let error = executor()
            .block_on(reopened.handle().settings::<CaptionsSettings>())
            .err();
        let profile_error = executor()
            .block_on(reopened.handle().settings::<UserProfileSettings>())
            .err();
        match key {
            k if k == CaptionsSettings::KEY => {
                assert!(matches!(error, Some(SettingsError::Storage)))
            }
            _ => assert!(matches!(profile_error, Some(SettingsError::Invalid))),
        }
        executor().block_on(reopened.shutdown()).unwrap();
    }
}

#[test]
fn control_strip_keeps_stored_buttons_and_rejects_malformed_shapes() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    seed(&paths, ControlStripSettings::KEY, &serde_json::json!({
        "backgroundTint": "#222222",
        "dockedEdge": "left",
        "buttons": [
            {"id": "caption", "enabled": true, "label": "Caption", "icon": "i-test:caption"},
            {"id": "unknown-thing", "enabled": false, "label": "Keep Me", "icon": "i-test:keep"},
        ],
    }).to_string());
    let runtime = open(&paths);
    let handle = runtime.handle();
    executor().block_on(async {
        let strip = handle.settings::<ControlStripSettings>().await.unwrap();
        assert_eq!(strip.docked_edge, ControlStripDockedEdge::Left);
        assert_eq!(
            strip
                .buttons
                .iter()
                .map(|button| button.id.as_str())
                .collect::<Vec<_>>(),
            ["caption", "unknown-thing"]
        );
        let saved = handle
            .update::<ControlStripSettings>(|strip| {
                strip.buttons.reverse();
                strip.background_tint = "#101010".into();
            })
            .await
            .unwrap();
        assert_eq!(saved.docked_edge, ControlStripDockedEdge::Left);
        assert_eq!(
            saved
                .buttons
                .iter()
                .map(|button| button.id.as_str())
                .collect::<Vec<_>>(),
            ["unknown-thing", "caption"]
        );
        assert_eq!(saved.background_tint, "#101010");
        assert!(!saved.buttons[0].enabled);
        assert_eq!(saved.buttons[0].label, "Keep Me");
        assert_eq!(saved.buttons[0].icon, "i-test:keep");
    });
    executor().block_on(runtime.shutdown()).unwrap();

    for broken in [
        serde_json::json!({"backgroundTint": "#171717", "dockedEdge": "diagonal"}).to_string(),
        serde_json::json!({"backgroundTint": "#171717", "dockedEdge": "right", "buttons": "garbage"}).to_string(),
        serde_json::json!({"buttons": [{"id": "caption", "enabled": true}]}).to_string(),
    ] {
        let broken_paths = ProfilePaths::preview(directory.path()).unwrap();
        seed(&broken_paths, ControlStripSettings::KEY, &broken);
        let reopened = open(&broken_paths);
        let error = executor().block_on(reopened.handle().settings::<ControlStripSettings>()).err();
        assert!(matches!(error, Some(SettingsError::Storage)), "malformed control strip must fail closed: {broken}");
        executor().block_on(reopened.shutdown()).unwrap();
    }
}

#[test]
fn all_twenty_four_swatches_save_their_hue_and_disable_dynamic_mode() {
    const SWATCHES: [(&str, &str, f64); 24] = [
        ("warm", "crimson", 17.58),
        ("warm", "coral", 16.44),
        ("warm", "tangerine", 41.12),
        ("warm", "marigold", 70.08),
        ("warm", "amber", 86.05),
        ("warm", "lemon", 130.85),
        ("flora", "lime", 131.68),
        ("flora", "emerald", 149.21),
        ("flora", "mint", 162.48),
        ("flora", "jade", 163.23),
        ("flora", "viridian", 184.70),
        ("flora", "teal", 221.72),
        ("ocean", "turquoise", 215.22),
        ("ocean", "cyan", 220.44),
        ("ocean", "cerulean", 262.88),
        ("ocean", "cobalt", 259.81),
        ("ocean", "sapphire", 276.97),
        ("ocean", "denim", 277.12),
        ("bloom", "indigo", 293.01),
        ("bloom", "amethyst", 302.32),
        ("bloom", "violet", 303.90),
        ("bloom", "fuchsia", 322.90),
        ("bloom", "magenta", 0.58),
        ("bloom", "rose", 2.17),
    ];
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(&paths);
    let handle = runtime.handle();
    executor()
        .block_on(handle.update::<ThemeSettings>(|theme| {
            theme.hue = 12.5;
            theme.hue_dynamic = true;
            theme.chroma_multiplier = 1.5;
            theme.dark = true;
        }))
        .unwrap();
    let mut rt = test_app_with_runtime("settings", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.click("settings-route-area-appearance");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "appearance-dark").is_some_and(|node| {
            !node
                .get("states")
                .and_then(Value::as_array)
                .is_some_and(|states| states.iter().any(|v| v.as_str() == Some("disabled")))
        })
    });
    for (group, key, hue) in SWATCHES {
        let swatch = format!("theme-swatch-{group}-{key}");
        let target = swatch.clone();
        rt.update(move |_, tx| tx.scroll_into_view(target));
        rt.frame(DT);
        rt.click(&swatch);
        rt.click("appearance-save");
        until(&mut rt, |rt| {
            node(&rt.accessibility_json(), "appearance-saved").is_some()
        });
        let saved = executor()
            .block_on(handle.settings::<ThemeSettings>())
            .unwrap();
        assert_eq!(saved.hue, hue, "{group}/{key} must persist its exact hue");
        assert!(
            !saved.hue_dynamic,
            "choosing any swatch makes the hue manual"
        );
        assert_eq!(saved.chroma_multiplier, 1.5);
        assert!(saved.dark);
    }
}
