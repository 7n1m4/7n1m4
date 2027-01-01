// SPDX-License-Identifier: MIT
//! Settings navigation, startup polarity, malformed storage and palette behavior.
#![cfg(feature = "ui-test")]

use anima_app::theme::Theme;
use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{OnboardingSettings, SettingsSection, ThemeSettings};
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime as AppRuntime};
use rune::rune_json::Value;
use rune::{BackGestureEvent, Env, Key, Runtime};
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

fn state(tree: &Value, key: &str, flag: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|flags| flags.iter().any(|v| v.as_str() == Some(flag)))
}

fn reveal(ui: &mut Runtime<State>, key: &str) {
    ui.update(|_, tx| tx.scroll_into_view(key));
    ui.frame(DT);
    ui.settle_all();
}

fn assert_label_fits(ui: &Runtime<State>, key: &str, title: &str) {
    let elements = ui.elements();
    let row = elements
        .iter()
        .find(|el| !el.exiting && el.key.as_deref() == Some(key))
        .unwrap();
    let label = elements
        .iter()
        .find(|el| {
            !el.exiting && el.path.starts_with(&row.path) && el.text.as_deref() == Some(title)
        })
        .unwrap();
    let [w, h] = label.text_size.unwrap();
    assert!(
        !label.text_cut && w <= label.visible[2] + 1. && h <= label.visible[3] + 1.,
        "clipped {title}"
    );
}

fn open_settings(ui: &mut Runtime<State>) {
    until(ui, |ui| ui.find("stage-more").is_some());
    ui.click("stage-more");
    reveal(ui, "stage-settings");
    ui.click("stage-settings");
    until(ui, |ui| ui.find("settings-search").is_some());
    assert_eq!(ui.state.screen, Screen::Settings);
}

fn search(ui: &mut Runtime<State>, query: &str) {
    ui.click("settings-search");
    ui.key(Key::Text(query.into()).into());
    ui.frame(DT);
}

#[test]
fn every_hub_row_has_one_readable_label_and_opens_its_own_controls() {
    let size = (390., 760.);
    let mut ui = test_app("stage", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
    open_settings(&mut ui);
    let rows = [
        (
            "stage-captions",
            "Captions",
            Screen::Settings,
            "caption-enabled",
        ),
        (
            "stage-controls",
            "Stage controls",
            Screen::Settings,
            "strip-collapsed",
        ),
        (
            "stage-models",
            "Model customizer",
            Screen::Settings,
            "model-customizer-reload",
        ),
        (
            "stage-stickers",
            "Stickers",
            Screen::Settings,
            "stickers-add",
        ),
        (
            "user-profile",
            "Your profile",
            Screen::Settings,
            "user-profile-name",
        ),
        (
            "mdl-display-models",
            "Display Models",
            Screen::Settings,
            "display-models-reload",
        ),
        (
            "mdl-explore",
            "Discover Avatars",
            Screen::Settings,
            "discover-query",
        ),
        (
            "mdl-emotions",
            "Emotion Calibration",
            Screen::Settings,
            "emotion-calibration-help",
        ),
        (
            "mem-dream-signals",
            "The Dream State",
            Screen::Settings,
            "dream-state-summary",
        ),
        ("vision", "Vision", Screen::Settings, "vision-temperature"),
        (
            "chat-preferences",
            "Chat preferences",
            Screen::Settings,
            "chat-stream-idle-timeout-ms",
        ),
        (
            "local-inference",
            "Local inference",
            Screen::Settings,
            "local-llm-path",
        ),
        (
            "render-options",
            "Rendering options",
            Screen::Settings,
            "render-spine-scale",
        ),
        (
            "factorio",
            "Factorio",
            Screen::Settings,
            "factorio-save",
        ),
        ("area-card", "Character Cards", Screen::Cards, "card-new"),
        ("area-stage", "Companion Stage", Screen::Stage, "stage-chat"),
        (
            "area-memory",
            "Memory Systems",
            Screen::Memory,
            "memory-tab-journal",
        ),
        (
            "area-providers",
            "Inference Providers",
            Screen::Providers,
            "providers-new",
        ),
        ("area-sessions", "Sessions", Screen::Sessions, "session-new"),
        (
            "area-data",
            "Data Management",
            Screen::Data,
            "data-export-vault",
        ),
        (
            "area-appearance",
            "Appearance",
            Screen::Appearance,
            "appearance-dark",
        ),
        (
            "area-voice",
            "Voice & Hearing",
            Screen::Voice,
            "voice-tab-listening",
        ),
        ("area-about", "About Anima", Screen::About, "about-notices"),
        ("area-chat", "Conversation", Screen::Chat, "composer"),
        ("area-setup", "Setup", Screen::Onboarding, "setup-next"),
        (
            "area-story",
            "Story & Dating Sim",
            Screen::Story,
            "story-tab-scene",
        ),
        (
            "area-integrations",
            "Integrations & Permissions",
            Screen::Integrations,
            "integrations-mcp",
        ),
    ];
    let elements = ui.elements();
    let ids: Vec<_> = elements
        .iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.key.as_deref()?.strip_prefix("settings-route-"))
        .collect();
    assert_eq!(
        ids,
        rows.map(|(id, ..)| id),
        "missing, repeated or unexpected hub destination"
    );
    for (id, title, screen, control) in rows {
        // A rendered row can still disappear from search if two routes collapse
        // to the same key. Use the words people type, not the internal IDs.
        let query = match id {
            "stage-controls" => "shortcut bar",
            "stage-models" => "avatars",
            "area-card" => "character sheet",
            "area-providers" => "Providers",
            "area-data" => "Data",
            "area-voice" => "AudioLLM",
            _ => title,
        };
        search(&mut ui, query);
        let hits = ui.accessibility_json();
        let hit = node(&hits, &format!("settings-search-result-{id}"))
            .unwrap_or_else(|| panic!("{query} lost {title}"));
        assert_eq!(hit.get("name").and_then(Value::as_str), Some(title));
        if id == "stage-controls" {
            assert!(
                hit.get("description")
                    .and_then(Value::as_str)
                    .unwrap()
                    .starts_with("Stage · ")
            );
        }
        ui.key(Key::Escape.into());
        ui.frame(DT);
        let key = format!("settings-route-{id}");
        reveal(&mut ui, &key);
        let tree = ui.accessibility_json();
        let action = node(&tree, &key).unwrap();
        assert_eq!(action.get("role").and_then(Value::as_str), Some("button"));
        assert_eq!(action.get("name").and_then(Value::as_str), Some(title));
        assert!(
            action
                .get("description")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        );
        assert_label_fits(&ui, &key, title);
        ui.click(&key);
        until(&mut ui, |ui| ui.find(control).is_some());
        assert_eq!(ui.state.screen, screen, "{title} must reach {control}");
        assert!(ui.find("settings-search").is_none());
        if screen == Screen::Settings {
            assert!(ui.elements().iter().any(|el| {
                !el.exiting
                    && el.key.as_deref() == Some("settings-stage-title")
                    && el.text.as_deref() == Some(title)
            }));
        }
        if screen == Screen::About {
            assert!(ui.find_by_role("link", "Documentation").is_ok());
            assert!(ui.take_url_requests().is_empty());
        }
        let back = match screen {
            Screen::Settings | Screen::About | Screen::Appearance => "settings-back",
            Screen::Voice => "voice-back",
            Screen::Data => "data-back",
            Screen::Onboarding => "setup-back",
            Screen::Chat | Screen::Stage => {
                // These are workspaces, not editors stacked on top of the hub.
                if screen == Screen::Chat {
                    ui.click("chat-fold");
                }
                open_settings(&mut ui);
                continue;
            }
            _ => "back",
        };
        reveal(&mut ui, back);
        ui.click(back);
        until(&mut ui, |ui| ui.presented_focus_key() == Some(key.as_str()));
        assert_eq!(ui.state.screen, Screen::Settings);
        assert!(state(&ui.accessibility_json(), &key, "selected"));
    }
}

#[test]
fn stage_settings_groups_live_controls_and_persona_opens_the_character_library() {
    let mut ui = test_app("stage", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    open_settings(&mut ui);
    let tree = ui.accessibility_json();
    assert!(node(&tree, "general-language").is_some());
    assert!(node(&tree, "general-reduce-motion").is_some());
    assert!(node(&tree, "settings-route-area-scene").is_none());
    assert!(node(&tree, "settings-route-mod-artistry").is_none());
    search(&mut ui, "system preferences");
    let tree = ui.accessibility_json();
    for id in ["sys-general", "area-appearance"] {
        let row = node(&tree, &format!("settings-search-result-{id}")).unwrap();
        assert!(
            row.get("description")
                .and_then(Value::as_str)
                .unwrap()
                .starts_with("System Preferences · ")
        );
    }
    ui.click("settings-search-result-area-appearance");
    until(&mut ui, |ui| ui.find("appearance-hue").is_some());
    ui.click("settings-back");
    until(&mut ui, |ui| {
        ui.presented_focus_key() == Some("settings-search")
    });
    ui.key(Key::Text("dream".into()).into());
    ui.frame(DT);
    let tree = ui.accessibility_json();
    let row = node(&tree, "settings-search-result-mem-dream-signals").unwrap();
    assert!(
        row.get("description")
            .and_then(Value::as_str)
            .is_some_and(|help| help.starts_with("Memory Systems · "))
    );
    assert!(node(&tree, "settings-search-result-area-memory").is_some());
    // A title match must beat the broader Memory page's dream keyword.
    ui.key(Key::Enter.into());
    until(&mut ui, |ui| ui.find("dream-state-summary").is_some());
    assert_eq!(ui.state.screen, Screen::Settings);
    ui.key(Key::BrowserBack.into());
    until(&mut ui, |ui| {
        ui.presented_focus_key() == Some("settings-search")
    });
    assert!(ui.find("settings-results-scroll").is_none());
    for absent in ["websocket", "artistry", "stage backgrounds"] {
        ui.key(Key::Text(absent.into()).into());
        ui.frame(DT);
        assert!(
            ui.find("settings-search-empty").is_some(),
            "unexpected destination for {absent}"
        );
        ui.click("settings-search-clear");
    }
    ui.key(Key::Text("persona".into()).into());
    ui.frame(DT);
    let tree = ui.accessibility_json();
    let row = node(&tree, "settings-search-result-area-card").unwrap();
    assert_eq!(
        row.get("name").and_then(Value::as_str),
        Some("Character Cards")
    );
    assert!(
        row.get("description")
            .and_then(Value::as_str)
            .unwrap()
            .starts_with("Settings · ")
    );
    ui.key(Key::Enter.into());
    until(&mut ui, |ui| ui.find("card-new").is_some());
    assert_eq!(ui.state.screen, Screen::Cards);
    assert!(ui.find("user-profile-name").is_none());
    ui.click("back");
    until(&mut ui, |ui| {
        ui.presented_focus_key() == Some("settings-search")
    });
    assert!(ui.find("settings-route-area-card").is_some());
    assert!(ui.find("settings-results-scroll").is_none());
    ui.click("settings-back");
    until(&mut ui, |ui| ui.find("stage-more").is_some());
    assert_eq!(ui.state.screen, Screen::Stage);
}

#[test]
fn compact_area_labels_filter_the_hub_and_all_restores_the_hidden_rows() {
    let size = (320., 640.);
    let mut ui =
        test_app("settings", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
    ui.frame(DT);
    let areas = [
        ("area-card", "Cards", "area-card"),
        ("area-models", "Models", "render-options"),
        ("area-memory", "Memory", "area-memory"),
        ("area-modules", "Modules", "chat-preferences"),
        ("area-providers", "Providers", "local-inference"),
        ("area-sessions", "Sessions", "area-sessions"),
        ("area-data", "Data", "area-data"),
        ("area-system", "System", "area-appearance"),
        ("area-stage", "Stage", "stage-controls"),
    ];
    assert!(!ui.accessibility_json().to_string().contains("Artistry"));
    ui.click("settings-areas");
    let elements = ui.elements();
    let mut choices = elements
        .iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.key.as_deref()?.strip_prefix("settings-filter-"));
    assert_eq!(choices.next(), Some("hub"));
    assert_eq!(choices.collect::<Vec<_>>(), areas.map(|(id, ..)| id));
    assert!(!ui.accessibility_json().to_string().contains("Artistry"));
    for (id, label, route) in areas.into_iter().chain([("hub", "All", "area-card")]) {
        let key = format!("settings-filter-{id}");
        reveal(&mut ui, &key);
        let tree = ui.accessibility_json();
        assert_eq!(
            node(&tree, &key)
                .unwrap()
                .get("name")
                .and_then(Value::as_str),
            Some(label)
        );
        assert_label_fits(&ui, &key, label);
        ui.click(&key);
        until(&mut ui, |ui| {
            ui.presented_focus_key() == Some("settings-areas")
        });
        let tree = ui.accessibility_json();
        assert!(node(&tree, &key).is_none());
        assert!(node(&tree, &format!("settings-route-{route}")).is_some());
        assert_eq!(
            node(&tree, "settings-route-area-providers").is_some(),
            matches!(id, "area-providers" | "hub")
        );
        assert_eq!(
            node(&tree, "settings-route-area-data").is_some(),
            matches!(id, "area-data" | "hub")
        );
        if id != "hub" {
            ui.click("settings-areas");
        }
    }
}

#[test]
fn phone_search_opens_the_named_preference_and_back_keeps_its_area_without_the_keyboard() {
    let size = (360., 720.);
    let mut ui = test_app("phone", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
    ui.set_safe_area([32., 8., 20., 8.]);
    ui.frame(DT);
    ui.click("mobile-menu");
    reveal(&mut ui, "mobile-menu-settings");
    ui.click("mobile-menu-settings");
    ui.click("settings-areas");
    for (area, query, id, category, title, control) in [
        (
            "modules",
            "Ctrl+Enter",
            "chat-preferences",
            "Settings for modules",
            "Chat preferences",
            "chat-stream-idle-timeout-ms",
        ),
        (
            "modules",
            "factorio",
            "factorio",
            "Settings for modules",
            "Factorio",
            "factorio-save",
        ),
        (
            "providers",
            "llama.cpp",
            "local-inference",
            "Providers",
            "Local inference",
            "local-llm-path",
        ),
        (
            "models",
            "renderer",
            "render-options",
            "Models",
            "Rendering options",
            "render-spine-scale",
        ),
    ] {
        let filter = format!("settings-filter-area-{area}");
        reveal(&mut ui, &filter);
        ui.click(&filter);
        search(&mut ui, query);
        let result = format!("settings-search-result-{id}");
        let tree = ui.accessibility_json();
        let hit = node(&tree, &result).unwrap();
        assert_eq!(hit.get("name").and_then(Value::as_str), Some(title));
        let help = hit.get("description").and_then(Value::as_str).unwrap();
        assert_eq!(help.split_once(" · ").unwrap().0, category);
        assert_label_fits(&ui, &result, title);
        ui.key(Key::Enter.into());
        until(&mut ui, |ui| ui.find(control).is_some());
        assert!(ui.find("settings-search").is_none());
        assert!(ui.back_gesture(BackGestureEvent::Committed));
        until(&mut ui, |ui| ui.find("settings-search").is_some());
        assert_eq!(ui.presented_focus_key(), Some("settings-back"));
        assert!(ui.find("settings-results-scroll").is_none());
        assert!(ui.find("settings-search-clear").is_none());
        let tree = ui.accessibility_json();
        assert!(state(&tree, &format!("settings-route-{id}"), "selected"));
        assert!(node(&tree, "settings-route-area-card").is_none());
        ui.click("settings-areas");
        let tree = ui.accessibility_json();
        assert!(state(&tree, &filter, "selected"));
        let path = node(&tree, "settings-area-path").unwrap();
        let label = node(&tree, &filter)
            .unwrap()
            .get("name")
            .unwrap()
            .as_str()
            .unwrap();
        assert_eq!(
            path.get("name").and_then(Value::as_str),
            Some(format!("Settings / {label} / {title}").as_str())
        );
    }
}

#[test]
fn global_search_closes_the_area_chooser_without_losing_focus_or_hiding_preferences() {
    let mut ui =
        test_app("settings", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(DT);
    ui.click("settings-areas");
    reveal(&mut ui, "settings-filter-area-data");
    ui.click("settings-filter-area-data");
    until(&mut ui, |ui| ui.find("general-reduce-motion").is_none());
    ui.click("settings-areas");
    until(&mut ui, |ui| {
        ui.presented_focus_key() == Some("settings-filter-area-data")
    });
    ui.key(Key::Command('k').into());
    until(&mut ui, |ui| {
        ui.presented_focus_key() == Some("settings-search")
    });
    ui.key(Key::Escape.into());
    until(&mut ui, |ui| {
        ui.presented_focus_key() == Some("settings-areas")
    });
    assert!(ui.find("settings-filter-area-data").is_none());
    assert!(ui.find("settings-route-area-data").is_some());
    assert!(ui.find("general-reduce-motion").is_none());
    search(&mut ui, "reduce motion");
    ui.key(Key::Enter.into());
    until(&mut ui, |ui| {
        ui.presented_focus_key() == Some("general-reduce-motion")
    });
    assert!(ui.find("settings-results-scroll").is_none());
    assert!(ui.find("settings-route-area-data").is_some());
}

#[test]
fn modules_search_keeps_connectors_first_then_audio_and_story_without_artistry() {
    let mut ui =
        test_app("settings", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.);
    let modules = [
        (
            "area-integrations",
            "Integrations & Permissions",
            "integrations-mcp",
            "back",
        ),
        (
            "area-providers",
            "Inference Providers",
            "providers-new",
            "back",
        ),
        (
            "area-voice",
            "Voice & Hearing",
            "voice-tab-listening",
            "voice-back",
        ),
        (
            "area-story",
            "Story & Dating Sim",
            "story-tab-scene",
            "back",
        ),
        (
            "chat-preferences",
            "Chat preferences",
            "chat-stream-idle-timeout-ms",
            "settings-back",
        ),
        ("factorio", "Factorio", "factorio-save", "settings-back"),
    ];
    for (id, _, control, back) in modules {
        search(&mut ui, "modules");
        let tree = ui.accessibility_json();
        let elements = ui.elements();
        let results: Vec<_> = elements
            .iter()
            .filter(|el| !el.exiting)
            .filter_map(|el| {
                let key = el.key.as_deref()?;
                let id = key.strip_prefix("settings-search-result-")?;
                let hit = node(&tree, key).unwrap();
                assert!(
                    hit.get("description")
                        .and_then(Value::as_str)
                        .unwrap()
                        .starts_with("Settings for modules · ")
                );
                Some((id, hit.get("name").and_then(Value::as_str).unwrap()))
            })
            .collect();
        assert_eq!(results, modules.map(|(id, title, ..)| (id, title)));
        if id == "area-integrations" {
            ui.key(Key::Enter.into());
        } else {
            ui.click(&format!("settings-search-result-{id}"));
        }
        until(&mut ui, |ui| ui.find(control).is_some());
        if id == "area-story" {
            assert!(state(
                &ui.accessibility_json(),
                "story-tab-scene",
                "selected"
            ));
        }
        assert!(ui.find("voice-mic-consent").is_none());
        ui.click(back);
        until(&mut ui, |ui| {
            ui.presented_focus_key() == Some("settings-search")
        });
    }
}

#[test]
fn motion_aliases_reveal_the_switch_without_editing_language_or_toggling_on_arrival() {
    let size = (360., 540.);
    let mut ui =
        test_app("settings", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
    ui.frame(0.);
    let switch = "general-reduce-motion";
    let initial = state(&ui.accessibility_json(), switch, "checked");
    for query in [
        "reduce motion",
        "animations",
        "transitions",
        "accessibility",
    ] {
        search(&mut ui, query);
        let key = "settings-search-result-sys-reduce-motion";
        let tree = ui.accessibility_json();
        let hit = node(&tree, key).unwrap();
        assert_eq!(
            hit.get("name").and_then(Value::as_str),
            Some("Reduce motion")
        );
        assert!(
            hit.get("description")
                .and_then(Value::as_str)
                .unwrap()
                .starts_with("Accessibility · ")
        );
        assert!(node(&tree, "settings-search-result-sys-general").is_none());
        ui.key(Key::Enter.into());
        until(&mut ui, |ui| ui.presented_focus_key() == Some(switch));
        let tree = ui.accessibility_json();
        assert_eq!(state(&tree, switch, "checked"), initial, "{query}");
        assert!(state(&tree, "general-save", "disabled"));
        assert!(ui.find("settings-search-clear").is_none());
        let target = ui
            .elements()
            .into_iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some(switch))
            .unwrap();
        assert!(target.visible[3] >= target.rect[3] - 0.5 && target.visible[2] >= 48.);
    }
    ui.key(Key::Enter.into());
    ui.frame(DT);
    let tree = ui.accessibility_json();
    assert_eq!(state(&tree, switch, "checked"), !initial);
    assert!(!state(&tree, "general-save", "disabled"));
}

#[test]
fn unmatched_search_preserves_the_hub_and_back_unwinds_each_notice_level() {
    let mut ui =
        test_app("settings", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.);
    search(&mut ui, "does-not-exist-xyz");
    ui.key(Key::Enter.into());
    ui.frame(DT);
    assert_eq!(ui.state.screen, Screen::Settings);
    assert!(ui.find("settings-search-empty").is_some());
    ui.key(Key::Escape.into());
    until(&mut ui, |ui| ui.find("settings-route-area-about").is_some());
    for (key, title) in [
        ("settings-route-area-about", "About"),
        ("about-notices", "Third-party notices"),
        ("about-license-MIT.txt", "MIT.txt"),
    ] {
        reveal(&mut ui, key);
        ui.click(key);
        let tree = ui.accessibility_json();
        assert_eq!(
            node(&tree, "settings-title")
                .unwrap()
                .get("name")
                .and_then(Value::as_str),
            Some(title)
        );
    }
    assert!(ui.find("about-license-text").is_some());
    for (origin, title) in [
        ("about-license-MIT.txt", "Third-party notices"),
        ("about-notices", "About"),
        ("settings-route-area-about", "Settings"),
    ] {
        ui.click("settings-back");
        until(&mut ui, |ui| ui.presented_focus_key() == Some(origin));
        let tree = ui.accessibility_json();
        assert_eq!(
            node(&tree, "settings-title")
                .unwrap()
                .get("name")
                .and_then(Value::as_str),
            Some(title)
        );
        assert!(node(&tree, "about-license-text").is_none());
    }
    assert_eq!(ui.state.screen, Screen::Settings);
    assert!(ui.take_url_requests().is_empty());
}

fn executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn hub_reports_enabled_accounts_and_keeps_navigation_when_local_reads_fail() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    let runtime = AppRuntime::open(paths.clone()).unwrap();
    let executor = executor();
    for (instance, enabled) in [("work", true), ("spare", false)] {
        executor
            .block_on(
                runtime
                    .handle()
                    .save_provider(anima_runtime::providers::ProviderEdit {
                        id: "openai".into(),
                        instance_id: instance.into(),
                        label: instance.into(),
                        model: "gpt-test".into(),
                        enabled,
                        ..Default::default()
                    }),
            )
            .unwrap();
    }
    let mut ui = test_app_with_runtime("settings", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    let status = |ui: &mut Runtime<State>, local: &str, providers: &str| {
        until(ui, |ui| {
            let tree = ui.accessibility_json();
            [
                ("settings-runtime-status", local),
                ("settings-provider-status", providers),
            ]
            .iter()
            .all(|(key, label)| {
                node(&tree, key).is_some_and(|row| {
                    row.get("role").and_then(Value::as_str) == Some("status")
                        && row.get("name").and_then(Value::as_str) == Some(*label)
                })
            })
        });
    };
    let local = concat!("Runtime: Anima ", env!("CARGO_PKG_VERSION"));
    status(&mut ui, local, "Providers: 1 enabled");
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    // Returning from Cards requests fresh account and runtime data. A failed
    // read cannot masquerade as zero accounts or keep the previous total.
    for (sql, runtime_label, provider_label) in [
        (
            "ALTER TABLE providers RENAME TO private_providers",
            local,
            "Providers: unavailable",
        ),
        (
            "ALTER TABLE messages RENAME TO private_messages",
            "Runtime: unavailable",
            "Providers: unavailable",
        ),
        (
            "ALTER TABLE private_providers RENAME TO providers;
             ALTER TABLE private_messages RENAME TO messages",
            local,
            "Providers: 1 enabled",
        ),
    ] {
        let tree = ui.accessibility_json();
        assert_eq!(
            node(&tree, "settings-title")
                .unwrap()
                .get("name")
                .and_then(Value::as_str),
            Some("Settings")
        );
        assert!(!tree.to_string().contains("private_"));
        reveal(&mut ui, "settings-route-area-card");
        ui.click("settings-route-area-card");
        until(&mut ui, |ui| ui.find("card-new").is_some());
        db.execute_batch(sql).unwrap();
        ui.click("back");
        status(&mut ui, runtime_label, provider_label);
    }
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

const BROKEN_THEME: &str = r#"{"dark":"off"}"#;

fn broken_theme_profile(setup: &str) -> (tempfile::TempDir, rusqlite::Connection, Runtime<State>) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    seed(&paths, ThemeSettings::KEY, BROKEN_THEME);
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute(
        "insert or replace into settings (key,value,updated_at) values (?1,?2,0)",
        [OnboardingSettings::KEY, setup],
    )
    .unwrap();
    let mut ui = anima_app::preview_app(directory.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.);
    (directory, db, ui)
}

fn stored(db: &rusqlite::Connection, key: &str) -> String {
    db.query_row("select value from settings where key = ?1", [key], |row| {
        row.get(0)
    })
    .unwrap()
}

#[test]
fn failed_theme_read_keeps_the_dark_defaults_without_resetting_the_profile() {
    let (_directory, db, mut ui) = broken_theme_profile(r#"{"onboarding/v3-skipped":true}"#);
    until(&mut ui, |ui| {
        ui.find("app-notice").is_some() && ui.find("stage-more").is_some()
    });
    assert!(ui.state.runtime_handle().is_some());
    assert!(ui.find("retry-profile").is_none());
    let tree = ui.accessibility_json();
    assert!(
        node(&tree, "app-notice")
            .unwrap()
            .to_string()
            .contains("Open Settings to retry")
    );
    ui.click("dismiss-notice");
    open_settings(&mut ui);
    assert!(ui.find("general-language").is_some());
    reveal(&mut ui, "settings-route-area-appearance");
    ui.click("settings-route-area-appearance");
    until(&mut ui, |ui| ui.find("appearance-retry").is_some());
    let tree = ui.accessibility_json();
    assert_eq!(
        node(&tree, "appearance-load-error")
            .unwrap()
            .get("role")
            .and_then(Value::as_str),
        Some("alert")
    );
    assert!(state(&tree, "appearance-save", "disabled"));
    assert!(ui.find("appearance-dark").is_none());
    let background = |ui: &Runtime<State>| {
        ui.elements()
            .into_iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some("appearance-page"))
            .unwrap()
            .fill
    };
    let defaults = Theme::at_millis(&ThemeSettings::default(), false, 0);
    assert!(defaults.dark);
    assert_eq!(background(&ui), defaults.bg);
    assert_eq!(stored(&db, ThemeSettings::KEY), BROKEN_THEME);

    // Repair outside the view without notifying it. Retry must reread the stored
    // preference, not make the temporary fallback editable or persist it.
    let repaired = r#"{"dark":false,"extension":"keep"}"#;
    db.execute(
        "update settings set value=?1 where key=?2",
        [repaired, ThemeSettings::KEY],
    )
    .unwrap();
    ui.click("appearance-retry");
    until(&mut ui, |ui| ui.find("appearance-dark").is_some());
    let tree = ui.accessibility_json();
    assert!(!state(&tree, "appearance-dark", "disabled"));
    assert!(!state(&tree, "appearance-dark", "checked"));
    assert!(background(&ui).luminance() > 0.85);
    assert!(ui.find("appearance-load-error").is_none());
    assert_eq!(stored(&db, ThemeSettings::KEY), repaired);
}

#[test]
fn a_broken_theme_cannot_bypass_a_corrupt_required_setup_decision() {
    let invalid = r#"{"onboarding/v3-skipped":"private-invalid"}"#;
    let (_directory, db, mut ui) = broken_theme_profile(invalid);
    until(&mut ui, |ui| ui.find("retry-profile").is_some());
    let tree = ui.accessibility_json().to_string();
    assert!(tree.contains("Your profile could not be opened"));
    assert!(!tree.contains("private-invalid"));
    assert!(ui.state.runtime_handle().is_none());
    ui.click("retry-profile");
    until(&mut ui, |ui| {
        ui.find("retry-profile").is_some() && ui.state.runtime_handle().is_none()
    });
    assert!(ui.find("stage-more").is_none());
    assert_eq!(stored(&db, OnboardingSettings::KEY), invalid);
    assert_eq!(stored(&db, ThemeSettings::KEY), BROKEN_THEME);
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
