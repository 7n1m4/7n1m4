// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{GeneralSettings, ThemeSettings};
use rune::rune_json::Value;
use rune::{BackGestureEvent, Env, Key, KeyEvent, Mods, Runtime};
use std::time::{Duration, Instant};

const SIZE: (f32, f32) = (920.0, 1200.0);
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
    if let Some(key) = tree.get("key").and_then(Value::as_str) {
        if key.starts_with("settings-search-result-") {
            keys.push(key.to_owned());
        }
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

fn role_count(tree: &Value, role: &str) -> usize {
    usize::from(tree.get("role").and_then(Value::as_str) == Some(role))
        + tree
            .get("children")
            .and_then(Value::as_array)
            .map_or(0, |children| {
                children
                    .iter()
                    .map(|child| role_count(child, role))
                    .sum::<usize>()
            })
}

fn has_state(node: &Value, state: &str) -> bool {
    node.get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|value| value.as_str() == Some(state)))
}

fn type_text(rt: &mut Runtime<State>, text: &str) {
    for ch in text.chars() {
        rt.key(KeyEvent::from(Key::Text(ch.to_string())));
        rt.frame(DT);
    }
}

fn until(rt: &mut Runtime<State>, condition: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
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

#[test]
fn visible_search_filters_clears_and_never_offers_removed_connections() {
    let mut rt = settings();
    rt.click("settings-search");
    let suggestions = results(&rt);
    assert_eq!(
        suggestions.len(),
        8,
        "focused blank search displays eight actual suggestions"
    );
    type_text(&mut rt, "memory");
    assert_eq!(results(&rt), ["settings-search-result-area-memory"]);
    rt.click("settings-search-clear");
    assert_eq!(
        results(&rt),
        suggestions,
        "clearing replaces filtered rows with the original suggestion slice"
    );
    for query in [
        "zzz-no-match",
        "connection",
        "pairing",
        "artistry",
        "[appearance].*",
    ] {
        type_text(&mut rt, query);
        assert!(
            results(&rt).is_empty(),
            "{query} must not produce a retained route"
        );
        assert!(node(&rt.accessibility_json(), "settings-search-empty").is_some());
        rt.click("settings-search-clear");
    }
    for (query, expected) in [
        ("API KEY", "settings-search-result-area-providers"),
        ("Floating Controls", "settings-search-result-area-stage"),
    ] {
        type_text(&mut rt, query);
        assert_eq!(
            results(&rt),
            [expected],
            "curated aliases must expose their live feature"
        );
        rt.click("settings-search-clear");
    }
}

#[test]
fn selecting_search_then_back_restores_focus_without_reopening_suggestions() {
    let mut rt = settings();
    rt.update(|_, tx| tx.focus("settings-route-area-card", true));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Command('k')));
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("settings-search"));
    type_text(&mut rt, "appearance");
    assert_eq!(results(&rt), ["settings-search-result-area-appearance"]);
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::Appearance);
    assert!(
        node(&rt.accessibility_json(), "settings-search").is_none(),
        "unmounted search cannot steal a subpage's focus"
    );
    rt.key(KeyEvent::from(Key::Command('k')));
    rt.frame(DT);
    assert_ne!(rt.presented_focus_key(), Some("settings-search"));
    rt.click("settings-back");
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::Settings);
    assert_eq!(rt.presented_focus_key(), Some("settings-search"));
    assert!(
        results(&rt).is_empty(),
        "returning from a selection leaves the suggestion panel dismissed"
    );
    rt.key(KeyEvent::from(Key::Command('k')));
    rt.frame(DT);
    assert_eq!(results(&rt).len(), 8);
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(DT);
    rt.frame(DT);
    assert!(results(&rt).is_empty());
    assert_eq!(
        rt.presented_focus_key(),
        Some("settings-route-area-card"),
        "Escape restores the control that search replaced"
    );
}

#[test]
fn retained_rows_open_their_live_screens() {
    for (key, screen) in [
        ("area-memory", Screen::Memory),
        ("area-data", Screen::Data),
        ("area-voice", Screen::Voice),
        ("area-card", Screen::Cards),
        ("area-sessions", Screen::Sessions),
        ("area-providers", Screen::Providers),
        ("area-appearance", Screen::Appearance),
        ("area-about", Screen::About),
        ("area-story", Screen::Story),
        ("area-integrations", Screen::Integrations),
    ] {
        let mut rt = settings();
        rt.update(|_, tx| tx.scroll_into_view(format!("settings-route-{key}")));
        rt.frame(DT);
        rt.click(&format!("settings-route-{key}"));
        rt.frame(DT);
        assert_eq!(
            rt.state.screen, screen,
            "{key} must select its actual feature, not a placeholder"
        );
        assert!(node(&rt.accessibility_json(), "settings-page").is_none());
    }
}

#[test]
fn attention_disappears_only_after_real_character_and_provider_configuration() {
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    let runtime = executor.block_on(async { anima_runtime::Runtime::open(paths).unwrap() });
    let handle = runtime.handle();
    let mut rt = test_app_with_runtime("settings", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(node(&rt.accessibility_json(), "settings-attention-character").is_some());
    assert!(node(&rt.accessibility_json(), "settings-attention-provider").is_some());
    executor
        .block_on(handle.create_card(
            "Lain",
            r#"{"spec":"chara_card_v2","data":{"name":"Lain"}}"#.into(),
        ))
        .unwrap();
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "settings-attention-character").is_none()
    });
    assert!(node(&rt.accessibility_json(), "settings-attention-provider").is_some());
    rt.click("settings-attention-provider");
    assert_eq!(rt.state.screen, Screen::Providers);
    executor
        .block_on(
            handle.save_provider(anima_runtime::providers::ProviderEdit {
                id: "openai".into(),
                instance_id: "local-test".into(),
                label: "My account".into(),
                model: "my-model".into(),
                enabled: true,
                ..Default::default()
            }),
        )
        .unwrap();
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(DT);
    until(&mut rt, |rt| rt.state.screen == Screen::Settings);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "settings-attention-provider").is_none()
    });
}

#[test]
fn sticky_search_and_back_preserve_the_selected_row_position() {
    let size = (640.0, 600.0);
    let mut rt =
        test_app("settings", size).headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    rt.frame(0.0);
    let initial = rt.find("settings-search").expect("search field");
    rt.update(|_, tx| tx.scroll_into_view("settings-route-area-about"));
    rt.frame(DT);
    let scrolled = rt.find("settings-search").expect("search remains visible");
    assert!(
        (initial.1 - scrolled.1).abs() < 1.0,
        "search stays outside the scrolling route list"
    );
    let row_before = rt
        .find("settings-route-area-about")
        .expect("About route scrolled into view");
    rt.click("settings-route-area-about");
    rt.click("settings-back");
    rt.frame(DT);
    let row_after = rt
        .find("settings-route-area-about")
        .expect("return restores the selected route");
    assert!(
        (row_before.1 - row_after.1).abs() < 1.0,
        "back retains the list's scroll anchor"
    );
    let tree = rt.accessibility_json();
    assert!(has_state(
        node(&tree, "settings-route-area-about").unwrap(),
        "selected"
    ));
    assert_eq!(rt.presented_focus_key(), Some("settings-route-area-about"));
}

#[test]
fn card_search_opens_the_exact_reserved_identity_instead_of_its_decoy() {
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    let runtime = executor.block_on(async { anima_runtime::Runtime::open(paths.clone()).unwrap() });
    let db = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let cards = anima_store::CardRepo::new(db);
    cards.insert("untitled", r#"{"name":""}"#, "").unwrap();
    cards
        .insert(
            "kira/",
            r#"{"spec":"chara_card_v2","data":{"name":"Decoy Kira"}}"#,
            "Decoy Kira",
        )
        .unwrap();
    cards
        .insert(
            "kira/&alt",
            r#"{"spec":"chara_card_v2","data":{"name":"Special Kira"}}"#,
            "Special Kira",
        )
        .unwrap();
    let mut rt = test_app_with_runtime("settings", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.click("settings-search");
    type_text(&mut rt, "unnamed character");
    assert_eq!(results(&rt), ["settings-search-result-card-untitled"]);
    assert!(rt.find_by_role("button", "Unnamed Character").is_ok());
    rt.click("settings-search-clear");
    type_text(&mut rt, "kira");
    until(&mut rt, |rt| {
        results(rt).contains(&"settings-search-result-card-kira/&alt".to_owned())
    });
    rt.click("settings-search-result-card-kira/&alt");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "card-detail").is_some()
    });
    assert_eq!(rt.state.screen, Screen::Cards);
    let tree = rt.accessibility_json();
    assert_eq!(
        node(&tree, "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Special Kira")
    );
    assert!(tree.to_string().contains("Special Kira"));
    assert_ne!(
        node(&tree, "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Decoy Kira")
    );
}

#[test]
fn provider_search_preserves_account_identity_and_never_renders_credentials() {
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    let runtime = executor.block_on(async { anima_runtime::Runtime::open(paths).unwrap() });
    executor
        .block_on(
            runtime
                .handle()
                .save_provider(anima_runtime::providers::ProviderEdit {
                    id: "openai".into(),
                    instance_id: "account&?alt".into(),
                    label: "Special Account".into(),
                    model: "model-for-special-account".into(),
                    api_key: Some("test-private-key-must-not-appear".into()),
                    enabled: true,
                    ..Default::default()
                }),
        )
        .unwrap();
    let mut rt = test_app_with_runtime("settings", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.click("settings-search");
    type_text(&mut rt, "special account");
    until(&mut rt, |rt| !results(rt).is_empty());
    assert_eq!(
        results(&rt),
        ["settings-search-result-prov-openai:account&?alt"]
    );
    rt.key(KeyEvent::from(Key::Enter));
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-editor").is_some()
    });
    assert_eq!(rt.state.screen, Screen::Providers);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Special Account"));
    assert!(tree.contains("model-for-special-account"));
    assert!(!tree.contains("test-private-key-must-not-appear"));
}

// Rune Kit routes focus through the keyed control to its nested text editor.
fn language_editor(tree: &Value) -> Option<&Value> {
    node(node(tree, "general-language")?, "input")
}

fn replace_language(rt: &mut Runtime<State>, value: &str) {
    rt.update(|_, tx| {
        tx.scroll_into_view("general-language");
        tx.focus("general-language", true);
    });
    rt.frame(DT);
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        },
    });
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Backspace));
    rt.frame(DT);
    type_text(rt, value);
}

fn save_general(rt: &mut Runtime<State>) {
    rt.update(|_, tx| tx.scroll_into_view("general-save"));
    rt.frame(DT);
    rt.click("general-save");
    rt.frame(DT);
}

#[test]
fn language_search_opens_the_editor_and_rejects_invalid_codes_without_writing() {
    let mut rt = settings();
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.click("settings-search");
    type_text(&mut rt, "locale");
    rt.key(KeyEvent::from(Key::Enter));
    until(&mut rt, |rt| {
        language_editor(&rt.accessibility_json()).is_some_and(|editor| has_state(editor, "focused"))
    });
    assert!(results(&rt).is_empty());
    type_text(&mut rt, "not a locale!");
    rt.key(KeyEvent::from(Key::Command('k')));
    rt.frame(DT);
    let tree = rt.accessibility_json();
    let editor = language_editor(&tree).expect("language editor remains mounted");
    assert!(has_state(editor, "focused"));
    assert_eq!(
        editor.get("value").and_then(Value::as_str),
        Some("not a locale!")
    );
    assert!(results(&rt).is_empty());
    save_general(&mut rt);
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "general-error")
            .unwrap()
            .to_string()
            .contains("zh-Hant")
    );
    assert!(node(&tree, "general-saved").is_none());
    assert!(
        executor
            .block_on(handle.saved_settings::<GeneralSettings>())
            .unwrap()
            .is_none()
    );

    replace_language(&mut rt, " zh-Hant ");
    assert!(node(&rt.accessibility_json(), "general-error").is_none());
    save_general(&mut rt);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "general-saved").is_some()
    });
    assert_eq!(
        executor
            .block_on(handle.settings::<GeneralSettings>())
            .unwrap()
            .language,
        "zh-Hant"
    );
    assert!(rt.accessibility_json().to_string().contains("English"));
    replace_language(&mut rt, "");
    assert!(node(&rt.accessibility_json(), "general-saved").is_none());
    rt.click("general-reduce-motion");
    save_general(&mut rt);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "general-saved").is_some()
    });
    let saved = executor
        .block_on(handle.settings::<GeneralSettings>())
        .unwrap();
    assert!(
        saved.language.is_empty(),
        "blank requests the system language"
    );
    assert!(!saved.disable_transitions);
}

#[test]
fn general_refresh_keeps_the_language_draft_but_adopts_untouched_motion_preferences() {
    let mut rt = settings();
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    replace_language(&mut rt, "fr-FR");
    executor
        .block_on(handle.update::<GeneralSettings>(|general| {
            general.language = "ja".into();
            general.disable_transitions = false;
            general.remote_sync_enabled = true;
            general.autostart = true;
        }))
        .unwrap();
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "general-reduce-motion")
            .is_some_and(|n| !has_state(n, "checked"))
    });
    save_general(&mut rt);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "general-saved").is_some()
    });
    let saved = executor
        .block_on(handle.settings::<GeneralSettings>())
        .unwrap();
    assert_eq!(saved.language, "fr-FR");
    assert!(!saved.disable_transitions);
    assert!(saved.remote_sync_enabled && saved.autostart);
    let tree = rt.accessibility_json().to_string();
    assert!(!tree.contains("remoteSyncEnabled") && !tree.contains("websocket"));
    executor
        .block_on(handle.update::<GeneralSettings>(|general| general.language = "ko".into()))
        .unwrap();
    until(&mut rt, |rt| {
        language_editor(&rt.accessibility_json())
            .and_then(|editor| editor.get("value"))
            .and_then(Value::as_str)
            == Some("ko")
    });
    assert!(node(&rt.accessibility_json(), "general-saved").is_none());
}

#[test]
fn platform_back_closes_search_and_nested_notices_one_level_at_a_time() {
    let mut rt = settings();
    rt.click("settings-search");
    type_text(&mut rt, "license");
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::Settings);
    assert!(results(&rt).is_empty());
    rt.click("settings-route-area-about");
    rt.click("about-notices");
    rt.click("about-license-MIT.txt");
    assert!(node(&rt.accessibility_json(), "about-license-text").is_some());
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::About);
    assert_eq!(rt.presented_focus_key(), Some("about-license-MIT.txt"));
    assert!(node(&rt.accessibility_json(), "about-license-text").is_none());
    rt.key(KeyEvent::from(Key::BrowserBack));
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::About);
    assert_eq!(rt.presented_focus_key(), Some("about-notices"));
}

#[test]
fn unsaved_vibrancy_previews_the_latest_polarity_and_manual_hue_before_save() {
    let mut rt = settings();
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.click("settings-route-area-appearance");
    rt.update(|_, tx| tx.focus("appearance-chroma", true));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::End));
    rt.frame(DT);
    assert!(!has_state(
        node(&rt.accessibility_json(), "appearance-save").unwrap(),
        "disabled"
    ));
    rt.click("settings-back");
    let changed = executor
        .block_on(handle.update::<ThemeSettings>(|theme| {
            theme.dark = false;
            theme.hue = 17.58;
        }))
        .unwrap();
    assert_eq!(
        changed.chroma_multiplier, 1.0,
        "leaving did not save the preview"
    );
    rt.click("settings-route-area-appearance");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "appearance-dark").is_some_and(|control| {
            control.get("name").and_then(Value::as_str) == Some("Dark mode · Off")
        })
    });
    let tree = rt.accessibility_json();
    assert!(has_state(
        node(&tree, "theme-swatch-warm-crimson").unwrap(),
        "selected"
    ));
    assert!(!has_state(
        node(&tree, "appearance-save").unwrap(),
        "disabled"
    ));
    let expected = ThemeSettings {
        chroma_multiplier: 2.0,
        ..changed
    };
    let preview = anima_app::theme::Theme::at_millis(&expected, true, 0);
    let elements = rt.elements();
    let fill = |key: &str| {
        elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap()
            .fill
    };
    assert_eq!(fill("appearance-page"), preview.bg);
    assert_eq!(fill("appearance-save"), preview.accent);
    rt.click("appearance-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "appearance-saved").is_some()
    });
    assert_eq!(
        executor
            .block_on(handle.settings::<ThemeSettings>())
            .unwrap(),
        expected
    );
}

#[test]
fn appearance_edits_commit_and_reedit_clears_saved_state() {
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    let runtime = executor.block_on(async { anima_runtime::Runtime::open(paths).unwrap() });
    let handle = runtime.handle();
    executor
        .block_on(handle.update::<ThemeSettings>(|theme| {
            theme.hue = 12.5;
            theme.hue_dynamic = true;
            theme.chroma_multiplier = 1.5;
            theme.dark = false;
        }))
        .unwrap();
    let mut rt = test_app_with_runtime("settings", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.click("settings-route-area-appearance");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "appearance-dark")
            .is_some_and(|node| !has_state(node, "disabled"))
    });
    assert!(has_state(
        node(&rt.accessibility_json(), "appearance-hue").unwrap(),
        "disabled"
    ));
    rt.click("appearance-dark");
    rt.click("theme-swatch-warm-crimson");
    assert!(!has_state(
        node(&rt.accessibility_json(), "appearance-hue").unwrap(),
        "disabled"
    ));
    rt.click("appearance-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "appearance-saved").is_some()
    });
    let saved = executor
        .block_on(handle.settings::<ThemeSettings>())
        .unwrap();
    assert_eq!(saved.hue, 17.58);
    assert!(!saved.hue_dynamic);
    assert_eq!(saved.chroma_multiplier, 1.5);
    assert!(saved.dark);
    rt.click("appearance-dynamic");
    assert!(node(&rt.accessibility_json(), "appearance-saved").is_none());
    assert!(has_state(
        node(&rt.accessibility_json(), "appearance-hue").unwrap(),
        "disabled"
    ));
    rt.click("appearance-reset");
    rt.click("appearance-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "appearance-saved").is_some()
    });
    let reset = executor
        .block_on(handle.settings::<ThemeSettings>())
        .unwrap();
    assert_eq!(reset.hue, 220.44);
    assert_eq!(reset.chroma_multiplier, 1.0);
    assert!(!reset.hue_dynamic);
    assert!(
        reset.dark,
        "palette reset must preserve the edited brightness"
    );
    rt.update(|_, tx| tx.focus("appearance-hue", true));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::End));
    rt.frame(DT);
    rt.click("appearance-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "appearance-saved").is_some()
    });
    assert_eq!(
        executor
            .block_on(handle.settings::<ThemeSettings>())
            .unwrap()
            .hue,
        360.0,
        "manual hue keyboard edits are persisted"
    );
}

#[test]
fn about_opens_bundled_notice_and_verbatim_license_without_network() {
    let mut rt = settings();
    rt.click("settings-route-area-about");
    assert_eq!(rt.state.screen, Screen::About);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("https://github.com/7n1m4/7n1m4/tree/main/docs"));
    assert!(tree.contains("https://github.com/7n1m4/7n1m4"));
    assert!(tree.contains("Build info"));
    assert_eq!(
        role_count(&rt.accessibility_json(), "link"),
        2,
        "only the two official external links are offered"
    );
    assert!(rt.find_by_role("link", "Documentation").is_ok());
    assert!(rt.find_by_role("link", "GitHub").is_ok());
    for (key, url) in [
        (
            "about-docs",
            "https://github.com/7n1m4/7n1m4/tree/main/docs",
        ),
        ("about-github", "https://github.com/7n1m4/7n1m4"),
    ] {
        assert!(rt.take_url_requests().is_empty());
        rt.click(key);
        assert_eq!(rt.take_url_requests(), [url]);
    }
    rt.click("about-notices");
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Spine Editor license"));
    assert!(tree.contains("user-supplied"));
    assert!(tree.contains("Cubism Core"));
    for (file, covers) in [
        ("MIT.txt", "Anima source code and MIT-licensed components"),
        ("BSD-3-Clause.txt", "retained notices for the Flutter SDK"),
        ("Apache-2.0.txt", "Apache-2.0 components"),
        ("MPL-2.0.txt", "MPL-2.0 components"),
        ("ISC.txt", "legacy yaml package"),
        ("OFL-1.1.txt", "Bundled fonts"),
        (
            "Spine-Runtimes-License-Agreement-2025-04-05.txt",
            "Spine Runtimes 4.2",
        ),
        (
            "Spine-Runtimes-License-Agreement-2019-05-01.txt",
            "Spine Runtimes 4.0 and 4.1",
        ),
        ("GPL-3.0-or-later.txt", "Alternative license for JSZip"),
    ] {
        assert!(tree.contains(file), "missing bundled notice: {file}");
        assert!(tree.contains(covers), "missing license coverage: {covers}");
    }
    for (file, content) in [
        ("MIT.txt", "Permission is hereby granted, free of charge"),
        (
            "BSD-3-Clause.txt",
            "Redistribution and use in source and binary forms",
        ),
        (
            "Apache-2.0.txt",
            "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION",
        ),
        ("MPL-2.0.txt", "Mozilla Public License Version 2.0"),
        (
            "ISC.txt",
            "Permission to use, copy, modify, and/or distribute",
        ),
        ("OFL-1.1.txt", "SIL OPEN FONT LICENSE Version 1.1"),
        (
            "Spine-Runtimes-License-Agreement-2025-04-05.txt",
            "Last updated April 5, 2025",
        ),
        (
            "Spine-Runtimes-License-Agreement-2019-05-01.txt",
            "Last updated May 1, 2019",
        ),
        ("GPL-3.0-or-later.txt", "GNU GENERAL PUBLIC LICENSE"),
    ] {
        let key = format!("about-license-{file}");
        let scroll_key = key.clone();
        rt.update(move |_, tx| tx.scroll_into_view(scroll_key));
        rt.frame(DT);
        rt.click(&key);
        assert!(
            rt.accessibility_json().to_string().contains(content),
            "{file} must open its own bundled license text"
        );
        rt.click("settings-back");
        assert!(
            node(&rt.accessibility_json(), &key).is_some(),
            "back returns to the selected license entry"
        );
    }
    rt.click("settings-back");
    assert!(node(&rt.accessibility_json(), "about-notices").is_some());
}
