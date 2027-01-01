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
use rune::{Env, Key, KeyEvent, KeyPlatform, Mods, Runtime};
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

fn has_state(node: &Value, state: &str) -> bool {
    node.get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|value| value.as_str() == Some(state)))
}

fn search_value(tree: &Value) -> &str {
    node(tree, "settings-search")
        .and_then(|field| field.get("value"))
        .and_then(Value::as_str)
        .expect("mounted search field")
}

fn key(rt: &mut Runtime<State>, event: KeyEvent) -> bool {
    rt.core_mut().take_key_consumed();
    rt.key(event);
    rt.frame(DT);
    rt.core_mut().take_key_consumed()
}

fn repeat_key(rt: &mut Runtime<State>, event: KeyEvent) -> bool {
    rt.core_mut().take_key_consumed();
    rt.repeat_key(event);
    rt.frame(DT);
    rt.core_mut().take_key_consumed()
}

fn command_k(mods: Mods) -> KeyEvent {
    KeyEvent {
        key: Key::Command('k'),
        mods,
    }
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
    for query in ["artistry", "zzzznope"] {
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
fn search_opens_the_named_model_memory_and_vision_editors_then_returns_to_a_closed_hub() {
    let mut rt = settings();
    let handle = rt.state.runtime_handle().unwrap();
    executor().block_on(async {
        let card = handle
            .create_card("Hana", r#"{"name":"Hana"}"#.into())
            .await
            .unwrap();
        handle
            .update::<anima_core::settings::CardsSettings>(move |cards| {
                cards.active_card_id = card.id;
            })
            .await
            .unwrap();
    });
    for (query, id, title, control) in [
        (
            "display models",
            "mdl-display-models",
            "Display Models",
            "display-models-reload",
        ),
        (
            "emotion calibration",
            "mdl-emotions",
            "Emotion Calibration",
            "emotion-slot-smile",
        ),
        (
            "discover avatars",
            "mdl-explore",
            "Discover Avatars",
            "discover-query",
        ),
        (
            "the dream state",
            "mem-dream-signals",
            "The Dream State",
            "dream-state-enabled",
        ),
        ("vision", "vision", "Vision", "vision-temperature"),
    ] {
        rt.click("settings-search");
        type_text(&mut rt, query);
        let hit = format!("settings-search-result-{id}");
        let tree = rt.accessibility_json();
        assert_eq!(
            node(&tree, &hit)
                .unwrap()
                .get("name")
                .and_then(Value::as_str),
            Some(title)
        );
        rt.click(&hit);
        until(&mut rt, |rt| rt.find(control).is_some());
        assert_eq!(rt.state.screen, Screen::Settings, "{query} → {control}");
        assert!(rt.find("settings-search").is_none());
        assert!(rt.elements().iter().any(|el| {
            !el.exiting
                && el.key.as_deref() == Some("settings-stage-title")
                && el.text.as_deref() == Some(title)
        }));
        rt.click("settings-back");
        until(&mut rt, |rt| {
            rt.presented_focus_key() == Some("settings-search")
        });
        let tree = rt.accessibility_json();
        assert_eq!(search_value(&tree), "");
        assert!(results(&rt).is_empty());
        assert!(node(&tree, control).is_none());
        let row = node(&tree, &format!("settings-route-{id}")).unwrap();
        assert!(has_state(row, "selected"));
    }
}

#[test]
fn visible_catalog_queries_rank_real_destinations_and_leave_removed_pages_out() {
    let mut rt = settings();
    rt.click("settings-search");
    for query in [
        "system preferences",
        "SYSTEM PREFERENCES",
        "System Preferences",
    ] {
        type_text(&mut rt, query);
        assert_eq!(
            results(&rt),
            [
                "settings-search-result-sys-general",
                "settings-search-result-area-appearance"
            ]
        );
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, "settings-search-result-sys-general")
                .unwrap()
                .to_string()
                .contains("System Preferences")
        );
        rt.click("settings-search-clear");
    }
    type_text(&mut rt, "LOCALE");
    assert_eq!(results(&rt), ["settings-search-result-sys-general"]);
    rt.click("settings-search-clear");
    type_text(&mut rt, "sys");
    let tree = rt.accessibility_json();
    assert_eq!(
        node(&tree, "settings-search-result-area-memory")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Memory Systems")
    );
    rt.click("settings-search-clear");
    type_text(&mut rt, "floating controls");
    assert_eq!(
        results(&rt),
        [
            "settings-search-result-stage-controls",
            "settings-search-result-area-stage"
        ]
    );
    rt.click("settings-search-clear");
    type_text(&mut rt, "settings");
    let hits = results(&rt);
    assert!(!hits.is_empty());
    let tree = rt.accessibility_json();
    for hit in hits {
        assert_ne!(hit, "settings-search-result-hub");
        let name = node(&tree, &hit)
            .unwrap()
            .get("name")
            .and_then(Value::as_str)
            .unwrap();
        assert!(!matches!(name, "Settings" | "Settings Hub"));
    }
    for removed in ["artistry", "connection"] {
        rt.click("settings-search-clear");
        type_text(&mut rt, removed);
        assert!(results(&rt).is_empty());
        assert!(rt.find("settings-search-empty").is_some());
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Artistry (Deprecated)")
        );
    }
    rt.click("settings-search-clear");
    type_text(&mut rt, "sticker");
    assert_eq!(results(&rt), ["settings-search-result-stage-stickers"]);
    rt.click("settings-search-result-stage-stickers");
    until(&mut rt, |rt| rt.find("stickers-add").is_some());
    assert_eq!(rt.state.screen, Screen::Settings);
    assert!(results(&rt).is_empty());
    rt.click("settings-back");
    until(&mut rt, |rt| {
        rt.find("settings-route-stage-stickers").is_some()
    });
    let tree = rt.accessibility_json();
    assert_eq!(search_value(&tree), "");
    assert!(results(&rt).is_empty());
    assert!(!tree.to_string().contains("Suggestions"));
    assert!(!tree.to_string().contains("Search results"));
}

#[test]
fn command_k_only_takes_the_visible_hub_and_escape_restores_the_actual_origin() {
    let mut rt = settings();
    rt.set_key_platform(KeyPlatform::Linux);
    rt.click("settings-route-area-appearance");
    rt.update(|_, tx| tx.focus("appearance-dark", true));
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("appearance-dark"));
    assert!(!key(&mut rt, command_k(Mods::CTRL)));
    assert_eq!(rt.presented_focus_key(), Some("appearance-dark"));
    assert!(rt.find("settings-search").is_none());
    rt.click("settings-back");
    rt.click("settings-route-stage-controls");
    until(&mut rt, |rt| rt.find("strip-collapsed").is_some());
    assert_eq!(rt.presented_focus_key(), Some("settings-back"));
    assert!(!key(&mut rt, command_k(Mods::CTRL)));
    assert_eq!(rt.presented_focus_key(), Some("settings-back"));
    assert!(rt.find("settings-search").is_none());
    rt.click("settings-back");
    rt.update(|_, tx| {
        tx.scroll_into_view("general-reduce-motion");
        tx.focus("general-reduce-motion", true);
    });
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("general-reduce-motion"));
    assert!(!repeat_key(&mut rt, command_k(Mods::CTRL)));
    assert_eq!(rt.presented_focus_key(), Some("general-reduce-motion"));
    assert!(results(&rt).is_empty());
    assert!(key(&mut rt, command_k(Mods::CTRL)));
    assert_eq!(rt.presented_focus_key(), Some("settings-search"));
    assert_eq!(search_value(&rt.accessibility_json()), "");
    assert_eq!(results(&rt).len(), 8);
    type_text(&mut rt, "connection");
    let tree = rt.accessibility_json();
    assert_eq!(search_value(&tree), "connection");
    assert!(tree.to_string().contains("Search results"));
    assert!(key(&mut rt, Key::Escape.into()));
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("general-reduce-motion")
    });
    let tree = rt.accessibility_json();
    assert_eq!(search_value(&tree), "");
    assert!(!tree.to_string().contains("Search results"));
    assert!(rt.find("settings-search-empty").is_none());
    assert!(results(&rt).is_empty());
}

#[test]
fn search_yields_to_the_language_editor_and_uses_the_runtime_primary_modifier() {
    let mut rt = settings();
    rt.set_key_platform(KeyPlatform::Linux);
    rt.update(|_, tx| {
        tx.scroll_into_view("general-language");
        tx.focus("general-language", true);
    });
    rt.frame(DT);
    rt.key(Key::Command('a').into());
    rt.frame(DT);
    type_text(&mut rt, "en");
    let assert_language = |rt: &Runtime<State>| {
        let tree = rt.accessibility_json();
        let editor = node(node(&tree, "general-language").unwrap(), "input").unwrap();
        assert!(has_state(editor, "focused"));
        assert_eq!(editor.get("value").and_then(Value::as_str), Some("en"));
        assert_eq!(search_value(&tree), "");
        assert!(results(rt).is_empty());
    };
    assert_language(&rt);
    assert!(!key(&mut rt, command_k(Mods::CTRL)));
    assert_language(&rt);
    rt.update(|_, tx| tx.focus("settings-back", true));
    rt.frame(DT);
    rt.set_key_platform(KeyPlatform::Mac);
    assert!(!key(
        &mut rt,
        KeyEvent {
            key: Key::Text("k".into()),
            mods: Mods::CTRL
        }
    ));
    assert!(!key(&mut rt, command_k(Mods::CTRL)));
    assert_eq!(rt.presented_focus_key(), Some("settings-back"));
    assert!(results(&rt).is_empty());
    assert!(key(&mut rt, command_k(Mods::LOGO)));
    assert_eq!(rt.presented_focus_key(), Some("settings-search"));
    assert_eq!(search_value(&rt.accessibility_json()), "");
    assert_eq!(results(&rt).len(), 8);
}

#[test]
fn escape_falls_back_to_back_when_the_first_character_prompt_disappears() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(&paths);
    let handle = runtime.handle();
    let mut rt = test_app_with_runtime("settings", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    rt.frame(0.);
    rt.update(|_, tx| tx.focus("settings-attention-character", true));
    rt.frame(DT);
    assert_eq!(
        rt.presented_focus_key(),
        Some("settings-attention-character")
    );
    assert!(key(&mut rt, Key::Command('k').into()));
    let card = executor()
        .block_on(handle.create_card("Lain", r#"{"name":"Lain"}"#.into()))
        .unwrap();
    let result = format!("settings-search-result-card-{}", card.id);
    until(&mut rt, |rt| rt.find(&result).is_some());
    assert!(key(&mut rt, Key::Escape.into()));
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-back")
    });
    assert!(rt.find("settings-attention-character").is_none());
    assert!(rt.find("settings-route-area-card").is_some());
    assert!(results(&rt).is_empty());
}

#[test]
fn escape_avoids_a_save_button_disabled_by_a_matching_external_edit() {
    let mut rt = settings();
    rt.update(|_, tx| tx.focus("general-language", true));
    rt.frame(DT);
    rt.key(Key::Command('a').into());
    rt.frame(DT);
    type_text(&mut rt, "de");
    rt.update(|_, tx| tx.focus("general-save", true));
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("general-save"));
    assert!(key(&mut rt, Key::Command('k').into()));
    let handle = rt.state.runtime_handle().unwrap();
    let card = executor().block_on(async {
        handle
            .update::<GeneralSettings>(|g| g.language = "de".into())
            .await
            .unwrap();
        handle
            .create_card("Mika", r#"{"name":"Mika"}"#.into())
            .await
            .unwrap()
    });
    // One full refresh makes the new card a visible marker for the updated snapshot.
    rt.state.refresh();
    let result = format!("settings-search-result-card-{}", card.id);
    until(&mut rt, |rt| rt.find(&result).is_some());
    assert!(key(&mut rt, Key::Escape.into()));
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-back")
    });
    assert!(has_state(
        node(&rt.accessibility_json(), "general-save").unwrap(),
        "disabled"
    ));
    assert!(results(&rt).is_empty());
}

#[test]
fn ranked_hits_keep_typed_card_and_account_identity_across_enter_repeat_and_back() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let cards = anima_store::CardRepo::new(
        anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
    );
    for (id, name) in [
        ("c1", "Kira"),
        ("kira/", "Decoy"),
        ("kira/&alt", "Flux Alpha"),
    ] {
        cards
            .insert(id, &serde_json::json!({"name":name}).to_string(), name)
            .unwrap();
    }
    drop(cards);
    let runtime = open(&paths);
    let handle = runtime.handle();
    executor().block_on(async {
        for (id, instance, label, model) in [
            ("acme", "work&?", "Other family", "not-the-family"),
            ("acme&?rival", "", "Other account", "not-the-instance"),
            ("acme&?rival", "work&?", "Flux Zeta", "target-model"),
            ("openai", "desk", "GGUF desk", "desk-model"),
        ] {
            handle
                .save_provider(anima_runtime::providers::ProviderEdit {
                    id: id.into(),
                    instance_id: instance.into(),
                    label: label.into(),
                    model: model.into(),
                    api_key: Some("Flux Hidden".into()),
                    enabled: true,
                    ..Default::default()
                })
                .await
                .unwrap();
        }
    });
    let mut rt = test_app_with_runtime("settings", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    rt.frame(0.);
    rt.click("settings-search");
    type_text(&mut rt, "kira");
    assert_eq!(
        results(&rt).first().map(String::as_str),
        Some("settings-search-result-card-c1")
    );
    // Rune consumes autorepeat inside a single-line editor, without submitting or blurring.
    assert!(repeat_key(&mut rt, Key::Enter.into()));
    assert_eq!(rt.state.screen, Screen::Settings);
    assert_eq!(rt.presented_focus_key(), Some("settings-search"));
    assert_eq!(search_value(&rt.accessibility_json()), "kira");
    assert!(rt.find("card-detail").is_none());
    assert!(key(&mut rt, Key::Enter.into()));
    until(&mut rt, |rt| rt.find("card-detail").is_some());
    assert_eq!(rt.state.screen, Screen::Cards);
    assert_eq!(
        node(&rt.accessibility_json(), "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Kira")
    );
    assert!(
        !repeat_key(&mut rt, Key::Enter.into()),
        "held Return cannot activate a new surface"
    );
    rt.click("back");
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-search")
    });
    assert_eq!(search_value(&rt.accessibility_json()), "");
    assert!(results(&rt).is_empty());

    // A real account's label outranks a matching local engine description.
    // Its key must never become another match, even on a shared keyword.
    type_text(&mut rt, "GGUF");
    until(&mut rt, |rt| {
        rt.find("settings-search-result-prov-openai:desk").is_some()
    });
    assert_eq!(
        results(&rt),
        [
            "settings-search-result-prov-openai:desk",
            "settings-search-result-local-inference"
        ]
    );
    assert!(key(&mut rt, Key::Enter.into()));
    until(&mut rt, |rt| rt.find("provider-editor").is_some());
    let tree = rt.accessibility_json();
    let model = node(node(&tree, "provider-model").unwrap(), "input").unwrap();
    assert_eq!(
        model.get("value").and_then(Value::as_str),
        Some("desk-model")
    );
    assert!(!tree.to_string().contains("Flux Hidden"));
    rt.click("provider-editor-back");
    rt.click("back");
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-search")
    });
    let card_key = "settings-search-result-card-kira/&alt";
    let provider_key = "settings-search-result-prov-acme&?rival:work&?";
    type_text(&mut rt, "flux");
    until(&mut rt, |rt| rt.find(provider_key).is_some());
    assert_eq!(results(&rt), [card_key, provider_key]);
    assert!(!rt.accessibility_json().to_string().contains("Flux Hidden"));
    rt.click(card_key);
    until(&mut rt, |rt| rt.find("card-detail").is_some());
    assert_eq!(
        node(&rt.accessibility_json(), "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Flux Alpha")
    );
    rt.click("back");
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-search")
    });
    type_text(&mut rt, "flux hidden");
    assert!(
        results(&rt).is_empty(),
        "a credential must never create a search hit"
    );
    rt.click("settings-search-clear");
    type_text(&mut rt, " FLUX ");
    assert_eq!(results(&rt), [card_key, provider_key]);
    rt.click(provider_key);
    until(&mut rt, |rt| rt.find("provider-editor").is_some());
    let tree = rt.accessibility_json();
    let editor = node(&tree, "provider-editor").unwrap();
    assert!(editor.to_string().contains("Provider: acme&?rival"));
    let model = node(node(editor, "provider-model").unwrap(), "input").unwrap();
    assert_eq!(
        model.get("value").and_then(Value::as_str),
        Some("target-model")
    );
    assert!(!tree.to_string().contains("Flux Hidden"));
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
    assert_eq!(
        results(&rt),
        [
            "settings-search-result-area-memory",
            "settings-search-result-mem-dream-signals"
        ]
    );
    let tree = rt.accessibility_json();
    for (id, category) in [
        (
            "area-memory",
            "Settings · Review character-scoped summaries",
        ),
        ("mem-dream-signals", "Memory Systems · "),
    ] {
        assert!(
            node(&tree, &format!("settings-search-result-{id}"))
                .unwrap()
                .get("description")
                .and_then(Value::as_str)
                .is_some_and(|help| help.starts_with(category))
        );
    }
}

#[test]
fn search_tool_selection_opens_corresponding_tool() {
    use anima_runtime::integrations::{McpEdit, SecretUpdate};

    let mut rt = settings();
    let handle = rt.state.runtime_handle().unwrap();
    executor()
        .block_on(handle.save_mcp(McpEdit {
            name: "files".into(),
            enabled: true,
            command: SecretUpdate::Set("private-program-canary".into()),
            ..Default::default()
        }))
        .unwrap();
    rt.click("settings-search");
    type_text(&mut rt, "tool");
    let hit = "settings-search-result-external-tools";
    assert!(
        results(&rt).contains(&hit.to_owned()),
        "tool query must offer the External Tools destination"
    );
    rt.click(hit);
    until(&mut rt, |rt| rt.state.screen == Screen::Integrations);
    until(&mut rt, |rt| rt.find("mcp-edit-files").is_some());
    assert!(has_state(
        node(&rt.accessibility_json(), "integrations-mcp").unwrap(),
        "selected"
    ));
    rt.click("mcp-edit-files");
    until(&mut rt, |rt| rt.find("integration-editor").is_some());
    let editor = rt.accessibility_json();
    let name = node(node(&editor, "integration-name").unwrap(), "input").unwrap();
    assert_eq!(name.get("value").and_then(Value::as_str), Some("files"));
    assert!(node(&editor, "integration-stdio").is_some());
    assert!(!editor.to_string().contains("private-program-canary"));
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
    fn reject_malformed<S: anima_runtime::settings::PublicSection>(
        paths: &ProfilePaths,
        raw: &str,
    ) {
        seed(paths, S::KEY, raw);
        let reopened = open(paths);
        executor().block_on(async {
            let handle = reopened.handle();
            assert!(matches!(
                handle.settings::<S>().await,
                Err(SettingsError::Invalid)
            ));
            assert!(matches!(
                handle.saved_settings::<S>().await,
                Err(SettingsError::Invalid)
            ));
            assert!(matches!(
                handle.update::<S>(|value| *value = S::default()).await,
                Err(SettingsError::Invalid)
            ));
            reopened.shutdown().await.unwrap();
        });
        let stored: String = rusqlite::Connection::open(paths.data.join("airi.sqlite"))
            .unwrap()
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [S::KEY],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, raw, "{} must survive the rejected edit", S::KEY);
    }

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

    reject_malformed::<CaptionsSettings>(
        &paths,
        r#"{"docking":"sideways","layoutMode":42,"fontSize":"big","headTetheredCaptionOffset":{"x":"bad","y":3.5}}"#,
    );
    reject_malformed::<UserProfileSettings>(
        &paths,
        r#"{"name":42,"description":"About Kira","prompt":true,"voiceProfileId":"vp-1"}"#,
    );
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
    let tree = rt.accessibility_json();
    for (group, title) in [
        ("warm", "Warm & Fire"),
        ("flora", "Earth & Flora"),
        ("ocean", "Ocean & Sky"),
        ("bloom", "Royal & Bloom"),
    ] {
        let section = node(&tree, &format!("theme-group-{group}")).unwrap();
        assert!(section.to_string().contains(title));
    }
    for (index, (group, key, hue)) in SWATCHES.into_iter().enumerate() {
        if index != 0 {
            rt.update(|_, tx| tx.scroll_into_view("appearance-dynamic"));
            rt.frame(DT);
            rt.click("appearance-dynamic");
        }
        let tree = rt.accessibility_json();
        assert!(has_state(
            node(&tree, "appearance-dynamic").unwrap(),
            "checked"
        ));
        let swatch = format!("theme-swatch-{group}-{key}");
        let section = node(&tree, &format!("theme-group-{group}")).unwrap();
        let button = node(section, &swatch).unwrap();
        assert_eq!(button.get("role").and_then(Value::as_str), Some("button"));
        assert!(!has_state(button, "disabled"));
        assert!(!has_state(button, "selected"));
        let target = swatch.clone();
        rt.update(move |_, tx| tx.scroll_into_view(target));
        rt.frame(DT);
        rt.click(&swatch);
        let tree = rt.accessibility_json();
        assert!(has_state(node(&tree, &swatch).unwrap(), "selected"));
        assert!(!has_state(
            node(&tree, "appearance-dynamic").unwrap(),
            "checked"
        ));
        assert!(node(&tree, "appearance-saved").is_none());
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
