// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{
    CaptionsSettings, GeneralSettings, SettingsSection, ThemeSettings, UserProfileSettings,
};
use anima_runtime::providers::ProviderEdit;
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
    for query in ["system", "  SYSTEM  ", "sYsTeM"] {
        type_text(&mut rt, query);
        assert_eq!(
            results(&rt),
            [
                "settings-search-result-area-memory",
                "settings-search-result-sys-general",
                "settings-search-result-area-appearance"
            ]
        );
        rt.click("settings-search-clear");
    }
    type_text(&mut rt, "API KEY");
    assert_eq!(results(&rt), ["settings-search-result-area-providers"]);
    rt.click("settings-search-clear");
    type_text(&mut rt, "  Floating Controls  ");
    assert_eq!(
        results(&rt),
        [
            "settings-search-result-stage-controls",
            "settings-search-result-area-stage",
        ],
        "offer the editor first without hiding the companion stage"
    );
    rt.key(KeyEvent::from(Key::Enter));
    until(&mut rt, |rt| rt.find("strip-collapsed").is_some());
    assert_eq!(rt.state.screen, Screen::Settings);
    assert!(rt.find("settings-stage-title").unwrap().1 < 250.0);
    assert!(rt.find("settings-search").is_none());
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
fn find_tabs_through_ranked_hits_and_cancel_returns_to_the_original_control() {
    let mut rt = settings();
    rt.update(|_, tx| tx.focus("settings-route-area-card", true));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Command('f')));
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("settings-search"));
    let blank = results(&rt);
    type_text(&mut rt, "   ");
    assert_eq!(results(&rt), blank);
    rt.key(KeyEvent::from(Key::Command('f')));
    rt.frame(DT);
    type_text(&mut rt, "system preferences");
    let hits = [
        "settings-search-result-sys-general",
        "settings-search-result-area-appearance",
    ];
    assert_eq!(results(&rt), hits);
    for hit in hits {
        rt.key(KeyEvent::from(Key::Tab));
        rt.frame(DT);
        assert_eq!(rt.presented_focus_key(), Some(hit));
    }
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(DT);
    assert_eq!(
        rt.state.screen,
        Screen::Appearance,
        "Enter must follow focus, not the first hit"
    );
    rt.key(KeyEvent::from(Key::Command('f')));
    rt.frame(DT);
    assert!(rt.find("settings-search").is_none());
    rt.click("settings-back");
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("settings-search"));
    assert!(results(&rt).is_empty());
    type_text(&mut rt, "memory");
    rt.key(KeyEvent::from(Key::Command('f')));
    rt.frame(DT);
    assert_eq!(results(&rt), ["settings-search-result-area-memory"]);
    type_text(&mut rt, "zzzznope");
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(DT);
    let tree = rt.accessibility_json();
    assert_eq!(rt.state.screen, Screen::Settings);
    assert!(tree.to_string().contains("Search results"));
    assert!(
        node(&tree, "settings-search-empty")
            .unwrap()
            .to_string()
            .contains("No results")
    );
    assert_eq!(
        node(&tree, "settings-search")
            .unwrap()
            .get("value")
            .and_then(Value::as_str),
        Some("zzzznope")
    );
    assert!(rt.back_gesture(BackGestureEvent::Cancelled));
    rt.frame(DT);
    assert!(rt.find("settings-search-empty").is_some());
    rt.key(KeyEvent::from(Key::Tab));
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("settings-search-clear"));
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(DT);
    assert_eq!(results(&rt), blank);
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("settings-route-area-card"));
    assert!(results(&rt).is_empty());
}

#[test]
fn system_and_general_preferences_reveal_the_inline_language_editor_and_clear_search() {
    let size = (480., 500.);
    for query in ["system preferences", "general preferences"] {
        let mut rt =
            test_app("settings", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
        rt.frame(DT);
        let before = rt.find("general-preferences").unwrap().1;
        rt.click("settings-search");
        type_text(&mut rt, query);
        assert_eq!(
            results(&rt).first().map(String::as_str),
            Some("settings-search-result-sys-general")
        );
        rt.key(KeyEvent::from(Key::Enter));
        until(&mut rt, |rt| {
            language_editor(&rt.accessibility_json())
                .is_some_and(|editor| has_state(editor, "focused"))
        });
        let y = rt.find("general-preferences").unwrap().1;
        assert!(y < before, "{query} did not scroll to General");
        let elements = rt.elements();
        let rect = |key: &str| {
            elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let [left, top, width, height] = rect("settings-scroll");
        let [x, y, w, h] = rect("general-language");
        assert!(
            w > 0.
                && h > 0.
                && x >= left
                && y >= top
                && x + w <= left + width
                && y + h <= top + height,
            "{query} clipped the focused language editor"
        );
        assert_eq!(rt.state.screen, Screen::Settings);
        let tree = rt.accessibility_json();
        let search = node(&tree, "settings-search").unwrap();
        assert_eq!(
            node(search, "input")
                .unwrap_or(search)
                .get("value")
                .and_then(Value::as_str),
            Some("")
        );
        assert!(rt.find("settings-search-clear").is_none());
        assert!(results(&rt).is_empty());
        type_text(&mut rt, "fr");
        rt.key(KeyEvent::from(Key::Command('f')));
        rt.frame(DT);
        let tree = rt.accessibility_json();
        let editor = language_editor(&tree).unwrap();
        assert!(has_state(editor, "focused"));
        assert_eq!(editor.get("value").and_then(Value::as_str), Some("fr"));
        assert!(results(&rt).is_empty());
    }
}

#[test]
fn control_strip_and_audio_aliases_offer_working_controls_not_a_module_placeholder() {
    let mut rt = settings();
    rt.click("settings-search");
    type_text(&mut rt, "control strip");
    assert_eq!(results(&rt), ["settings-search-result-stage-controls"]);
    rt.key(KeyEvent::from(Key::Enter));
    until(&mut rt, |rt| rt.find("strip-toggle-mic").is_some());
    assert_eq!(rt.state.screen, Screen::Settings);
    rt.click("settings-back");
    for (id, screen, control) in [
        ("area-voice", Screen::Voice, "voice-tab-listening"),
        ("area-providers", Screen::Providers, "providers-new"),
    ] {
        rt.click("settings-search");
        type_text(&mut rt, "audio & llm");
        assert_eq!(
            results(&rt),
            [
                "settings-search-result-area-providers",
                "settings-search-result-area-voice"
            ]
        );
        rt.click(&format!("settings-search-result-{id}"));
        until(&mut rt, |rt| rt.find(control).is_some());
        assert_eq!(rt.state.screen, screen);
        assert!(rt.find("voice-mic-consent").is_none());
        if screen == Screen::Voice {
            rt.click(control);
            until(&mut rt, |rt| rt.find("voice-hearing-provider").is_some());
            rt.click("voice-back");
        }
    }
}

#[test]
fn dating_sim_reopens_the_saved_scene_after_preferences_and_returns_to_closed_search() {
    let mut rt = settings();
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let saved = executor.block_on(async {
        let card = handle
            .create_card("Hana", r#"{"name":"Hana"}"#.into())
            .await
            .unwrap();
        let mut scene = handle.story_state(&card.id).await.unwrap();
        let revision = scene.revision;
        scene.subtitle = "The train pulls into the station.".into();
        scene.choices = vec!["Step onto the platform".into()];
        handle.save_story(scene, revision).await.unwrap()
    });
    rt.click("settings-search");
    type_text(&mut rt, "story preferences");
    rt.click("settings-search-result-story-preferences");
    until(&mut rt, |rt| rt.find("story-settings-save").is_some());
    assert_eq!(rt.state.screen, Screen::Story);
    assert!(has_state(
        node(&rt.accessibility_json(), "story-tab-settings").unwrap(),
        "selected"
    ));
    rt.click("back");
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-search")
    });
    assert!(results(&rt).is_empty());
    type_text(&mut rt, "dating sim");
    assert_eq!(
        results(&rt),
        [
            "settings-search-result-area-story",
            "settings-search-result-story-preferences"
        ]
    );
    rt.key(KeyEvent::from(Key::Enter));
    until(&mut rt, |rt| rt.find("story-choice-0").is_some());
    assert_eq!(rt.state.screen, Screen::Story);
    let tree = rt.accessibility_json();
    assert!(has_state(
        node(&tree, "story-tab-scene").unwrap(),
        "selected"
    ));
    assert!(
        tree.to_string()
            .contains("The train pulls into the station.")
    );
    assert_eq!(
        node(&tree, "story-choice-0")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Step onto the platform")
    );
    rt.click("back");
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-search")
    });
    assert_eq!(rt.state.screen, Screen::Settings);
    assert!(results(&rt).is_empty());
    assert!(rt.find("settings-search-clear").is_none());
    assert_eq!(
        executor
            .block_on(handle.story_state(&saved.character_id))
            .unwrap(),
        saved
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

fn reveal(rt: &mut Runtime<State>, key: &str) {
    rt.update(|_, tx| tx.scroll_into_view(key));
    rt.frame(DT);
}

#[test]
fn stage_rows_and_search_open_the_same_editors_and_restore_their_origin() {
    let mut rt = settings();
    let [left, _, width, _] = rt.find_by_role("button", "Captions").unwrap().rect;
    let [right, _, _, _] = rt.find_by_role("button", "Character Cards").unwrap().rect;
    assert!(
        left + width <= right,
        "both sections fit side by side on desktop"
    );
    for (id, label, control) in [
        ("stage-captions", "Captions", "caption-enabled"),
        ("stage-controls", "Stage controls", "strip-collapsed"),
        (
            "stage-models",
            "Model customizer",
            "model-customizer-reload",
        ),
        ("stage-stickers", "Stickers", "stickers-add"),
        ("user-profile", "Your profile", "user-profile-save"),
    ] {
        let ready = |rt: &Runtime<State>| {
            node(&rt.accessibility_json(), control).is_some_and(|el| !has_state(el, "disabled"))
        };
        let row = format!("settings-route-{id}");
        reveal(&mut rt, &row);
        let anchor = rt.find_by_role("button", label).unwrap().rect[1];
        rt.click(&row);
        until(&mut rt, ready);
        assert_eq!(rt.state.screen, Screen::Settings);
        assert!(rt.find("settings-search").is_none());
        rt.key(KeyEvent::from(Key::Command('k')));
        rt.frame(DT);
        assert!(
            rt.find(control).is_some(),
            "hidden search must not steal {label}"
        );
        rt.click("settings-back");
        rt.frame(DT);
        assert_eq!(rt.presented_focus_key(), Some(row.as_str()));
        assert!(results(&rt).is_empty());
        assert!((rt.find_by_role("button", label).unwrap().rect[1] - anchor).abs() < 1.0);

        rt.key(KeyEvent::from(Key::Command('k')));
        rt.frame(DT);
        type_text(&mut rt, label);
        assert_eq!(results(&rt), [format!("settings-search-result-{id}")]);
        rt.key(KeyEvent::from(Key::Enter));
        until(&mut rt, ready);
        assert_eq!(rt.state.screen, Screen::Settings);
        rt.key(KeyEvent::from(Key::BrowserBack));
        rt.frame(DT);
        assert_eq!(rt.presented_focus_key(), Some("settings-search"));
        assert!(results(&rt).is_empty());
        assert!(rt.find("settings-search-clear").is_none());
        assert!(rt.find(control).is_none());
    }
    type_text(&mut rt, "subtitles");
    assert_eq!(results(&rt), ["settings-search-result-stage-captions"]);
}

#[test]
fn scrolling_a_caption_draft_keeps_back_visible_and_leaving_discards_the_edit() {
    let size = (360., 540.);
    let mut rt =
        test_app("settings", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
    rt.frame(0.);
    let row = "settings-route-stage-captions";
    let [_, studio_y, _, studio_h] = rt.find_by_role("button", "Your profile").unwrap().rect;
    let [_, nav_y, _, _] = rt.find_by_role("button", "Character Cards").unwrap().rect;
    assert!(
        nav_y >= studio_y + studio_h,
        "narrow settings stack the two sections"
    );
    reveal(&mut rt, row);
    let anchor = rt.find(row).unwrap().1;
    rt.click(row);
    until(&mut rt, |rt| rt.find("caption-enabled").is_some());
    let enabled = |rt: &Runtime<State>| {
        has_state(
            node(&rt.accessibility_json(), "caption-enabled").unwrap(),
            "checked",
        )
    };
    let initial = enabled(&rt);
    reveal(&mut rt, "caption-enabled");
    rt.click("caption-enabled");
    assert_ne!(enabled(&rt), initial);
    let back = rt.find("settings-back").unwrap();
    reveal(&mut rt, "caption-save");
    assert!(rt.find("caption-save").unwrap().1 < size.1);
    assert_eq!(rt.find("settings-back").unwrap(), back);
    rt.back_gesture(BackGestureEvent::Cancelled);
    rt.frame(DT);
    assert_ne!(
        enabled(&rt),
        initial,
        "cancelled Back cannot dispose the editor"
    );
    rt.click("settings-back");
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some(row));
    assert!((rt.find(row).unwrap().1 - anchor).abs() < 1.0);
    rt.click(row);
    until(&mut rt, |rt| rt.find("caption-enabled").is_some());
    assert_eq!(
        enabled(&rt),
        initial,
        "the new editor reads the saved setting"
    );
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert!(
        executor
            .block_on(handle.saved_settings::<CaptionsSettings>())
            .unwrap()
            .is_none()
    );
}

#[test]
fn quit_after_back_waits_for_the_caption_save_before_releasing_the_profile() {
    let root = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(root.path()).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let profile = executor.block_on(async { anima_runtime::Runtime::open(paths.clone()).unwrap() });
    executor
        .block_on(profile.handle().skip_onboarding())
        .unwrap();
    let mut rt = test_app_with_runtime("settings", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    rt.frame(0.);
    rt.click("settings-route-stage-captions");
    until(&mut rt, |rt| rt.find("caption-enabled").is_some());
    let initial = has_state(
        node(&rt.accessibility_json(), "caption-enabled").unwrap(),
        "checked",
    );
    rt.click("caption-enabled");
    reveal(&mut rt, "caption-save");
    // Hold the real profile write until the editor is gone and Quit has begun.
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    rt.click("caption-save");
    rt.click("settings-back");
    assert!(rt.find("settings-route-stage-captions").is_some());
    rt.request_quit(rune::QuitReason::User);
    rt.frame(DT);
    assert!(
        rt.state.runtime_handle().is_some(),
        "Quit must drain the hidden editor"
    );
    db.execute_batch("COMMIT").unwrap();
    drop(db);
    let deadline = Instant::now() + Duration::from_secs(5);
    let reopened = loop {
        rt.frame(DT);
        match anima_runtime::Runtime::open(paths.clone()) {
            Ok(profile) => break profile,
            Err(anima_runtime::OpenError::InUse) => {}
            Err(_) => panic!("could not reopen the settings profile"),
        }
        assert!(
            Instant::now() < deadline,
            "Quit did not release the profile"
        );
        std::thread::yield_now();
    };
    drop(rt);
    let saved = executor
        .block_on(reopened.handle().saved_settings::<CaptionsSettings>())
        .unwrap()
        .unwrap();
    assert_eq!(saved.enabled, !initial);
    executor.block_on(reopened.shutdown()).unwrap();
}

#[test]
fn phone_back_dismisses_input_then_the_editor_and_direct_controls_skip_the_hub() {
    let size = (360., 720.);
    let mut rt = test_app("phone", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
    rt.set_safe_area([32., 8., 20., 8.]);
    rt.frame(0.);
    rt.click("mobile-menu");
    reveal(&mut rt, "mobile-menu-settings");
    rt.click("mobile-menu-settings");
    rt.click("settings-search");
    type_text(&mut rt, "User Profile");
    rt.click("settings-search-result-user-profile");
    until(&mut rt, |rt| rt.find("user-profile-name").is_some());
    rt.update(|_, tx| tx.focus("user-profile-name", true));
    rt.set_keyboard_inset(280.);
    rt.frame(DT);
    type_text(&mut rt, "River");
    let tree = rt.accessibility_json();
    let name = node(node(&tree, "user-profile-name").unwrap(), "input").unwrap();
    assert!(has_state(name, "focused"));
    assert!(
        name.get("value")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("River")
    );
    let [x, y, w, h] = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("settings-stage-scroll"))
        .unwrap()
        .rect;
    assert!(x >= 8. && x + w <= 352. && y >= 32. && h > 0. && y + h <= 440.);
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.set_keyboard_inset(0.);
    rt.frame(DT);
    let tree = rt.accessibility_json();
    let blurred = node(node(&tree, "user-profile-name").unwrap(), "input").unwrap();
    assert!(!has_state(blurred, "focused"));
    assert_eq!(blurred.get("value"), name.get("value"));
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert!(rt.find("settings-route-user-profile").is_some());
    assert_ne!(rt.presented_focus_key(), Some("settings-search"));
    assert!(results(&rt).is_empty());
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::Stage);

    rt.click("mobile-menu");
    reveal(&mut rt, "mobile-menu-view");
    rt.click("mobile-menu-view");
    until(&mut rt, |rt| rt.find("strip-collapsed").is_some());
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::Stage);
    assert_eq!(rt.presented_focus_key(), Some("mobile-menu"));
    assert!(rt.find("mobile-drawer").is_none());
    assert!(rt.find("settings-search").is_none());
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

fn search(rt: &mut Runtime<State>, query: &str) {
    rt.key(KeyEvent::from(Key::Command('k')));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Text(query.into())));
    rt.frame(DT);
}

fn field_value<'a>(tree: &'a Value, key: &str) -> Option<&'a str> {
    node(node(tree, key)?, "input")?.get("value")?.as_str()
}

#[test]
fn saved_accounts_keep_literal_family_and_instance_through_search_and_back() {
    use anima_runtime::providers::ProviderError;
    let mut rt = settings();
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert!(matches!(
        executor.block_on(handle.save_provider(ProviderEdit::default())),
        Err(ProviderError::InvalidIdentity)
    ));
    let accounts = [
        ("plain", "", "ordinary"),
        ("openai", "", "gpt-test"),
        ("acme", "", "decoy-model"),
        ("acme/llm", "", "special-model"),
        ("acme/llm", "work&?", "work-model"),
        ("acme&?rival", "", "rival-model"),
        ("my prov", "", "spaces-model"),
    ];
    for (id, instance, model) in accounts {
        executor
            .block_on(handle.save_provider(ProviderEdit {
                id: id.into(),
                instance_id: instance.into(),
                model: model.into(),
                enabled: true,
                ..Default::default()
            }))
            .unwrap();
    }
    search(&mut rt, "acme");
    until(&mut rt, |rt| results(rt).len() == 4);
    let hits = results(&rt);
    for id in ["acme:", "acme/llm:", "acme/llm:work&?", "acme&?rival:"] {
        assert!(hits.contains(&format!("settings-search-result-prov-{id}")));
    }
    assert!(rt.duplicate_keys().is_empty());
    for (id, instance, model) in accounts {
        search(&mut rt, if id.starts_with("acme") { "acme" } else { id });
        let key = format!("settings-search-result-prov-{id}:{instance}");
        until(&mut rt, |rt| rt.find(&key).is_some());
        let tree = rt.accessibility_json();
        let result = node(&tree, &key).unwrap();
        assert_eq!(result.get("name").and_then(Value::as_str), Some(id));
        assert!(
            result.to_string().contains(model),
            "sibling accounts must be distinguishable"
        );
        rt.click(&key);
        until(&mut rt, |rt| rt.find("provider-editor").is_some());
        let tree = rt.accessibility_json();
        assert_eq!(rt.state.screen, Screen::Providers);
        assert!(
            node(&tree, "provider-editor")
                .unwrap()
                .to_string()
                .contains(&format!("Provider: {id}"))
        );
        assert_eq!(field_value(&tree, "provider-model"), Some(model));
        rt.click("provider-editor-back");
        rt.click("back");
        until(&mut rt, |rt| {
            rt.presented_focus_key() == Some("settings-search")
        });
        assert!(results(&rt).is_empty());
    }
}

#[test]
fn account_categories_come_from_the_registry_not_endpoints_or_private_options() {
    use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider};
    let root = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let repo = ProviderRepo::new(db.clone());
    for (id, label, model, category) in [
        ("openai", "Written answers", "local-model", ""),
        ("kokoro-local", "Read aloud", "voice-model", "chat"),
        ("whisper-local", "Dictation", "hearing-model", "speech"),
        ("p1", "Local", "custom-model", ""),
    ] {
        repo.upsert_instance(&StoredProvider {
            id: id.into(), kind: ProviderKind::OpenAiCompatible, label: label.into(),
            config: serde_json::json!({
                "model": model, "apiKey": "private-api-marker", "baseUrl": "https://private-host.example/?token=private-token-marker",
                "tasks": "private-scalar-task", "deployment": 42, "category": category,
                "extra": {"secret": "private-nested-marker"}
            }),
            enabled: false, updated_at: 0, instance_id: String::new(), is_primary: false,
        }).unwrap();
    }
    drop(repo);
    anima_store::CardRepo::new(db)
        .insert("card-1", r#"{"name":"Mika"}"#, "Mika")
        .unwrap();
    let profile = anima_runtime::Runtime::open(paths).unwrap();
    let mut rt = test_app_with_runtime("settings", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    rt.frame(DT);
    search(&mut rt, "providers (speech)");
    until(&mut rt, |rt| {
        rt.find("settings-search-result-prov-kokoro-local:")
            .is_some()
    });
    for (query, id, category) in [
        ("providers (speech)", "kokoro-local", "Providers (Speech)"),
        ("synthesis", "kokoro-local", "Providers (Speech)"),
        ("TRANSCRIPTION", "whisper-local", "Providers (Hearing)"),
        (
            "providers (hearing)",
            "whisper-local",
            "Providers (Hearing)",
        ),
        ("providers (chat)", "openai", "Providers (Chat)"),
        ("p1", "p1", "Providers"),
        ("CUSTOM-MODEL", "p1", "Providers"),
    ] {
        search(&mut rt, query);
        let key = format!("settings-search-result-prov-{id}:");
        assert_eq!(results(&rt), [key.as_str()], "{query}");
        let tree = rt.accessibility_json();
        let row = node(&tree, &key).unwrap();
        assert!(
            row.to_string()
                .contains(&format!("{category} · Edit this provider account."))
        );
        if id == "p1" {
            assert_eq!(row.get("name").and_then(Value::as_str), Some("Local"));
        }
        assert!(!tree.to_string().contains("private-"));
    }
    for query in [
        "private-api-marker",
        "private-token-marker",
        "private-host",
        "private-nested-marker",
        "private-scalar-task",
        "42",
        "zzz-no-such-term",
        "/settings/providers/",
        "prov-openai:",
    ] {
        search(&mut rt, query);
        assert!(
            results(&rt).is_empty(),
            "non-public metadata must not produce a hit"
        );
        assert!(rt.find("settings-search-empty").is_some());
    }
    search(&mut rt, "synthesis");
    rt.key(KeyEvent::from(Key::Enter));
    until(&mut rt, |rt| rt.find("provider-editor").is_some());
    let tree = rt.accessibility_json();
    assert_eq!(field_value(&tree, "provider-model"), Some("voice-model"));
    assert!(tree.to_string().contains("Account disabled"));
    assert!(!tree.to_string().contains("private-api-marker"));
    assert!(!tree.to_string().contains("private-token-marker"));
}

#[test]
fn character_search_preserves_display_case_missing_names_and_reserved_identities() {
    let root = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let cards = anima_store::CardRepo::new(
        anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
    );
    for (id, document, label) in [
        ("missing", "{}", ""),
        ("blank", r#"{"name":""}"#, ""),
        ("card-2", r#"{"name":"Ren"}"#, "Ren"),
        ("a b/c?d&e", r#"{"name":"MiKa Chan"}"#, "MiKa Chan"),
    ] {
        cards.insert(id, document, label).unwrap();
    }
    drop(cards);
    let runtime = anima_runtime::Runtime::open(paths).unwrap();
    let mut rt = test_app_with_runtime("settings", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    rt.frame(DT);
    search(&mut rt, "Unnamed Character");
    let tree = rt.accessibility_json();
    for id in ["blank", "missing"] {
        let row = node(&tree, &format!("settings-search-result-card-{id}")).unwrap();
        assert_eq!(
            row.get("name").and_then(Value::as_str),
            Some("Unnamed Character")
        );
        assert!(
            row.get("description")
                .and_then(Value::as_str)
                .unwrap()
                .contains("Unnamed Character")
        );
    }
    let special = "settings-search-result-card-a b/c?d&e";
    for query in ["character", "card"] {
        search(&mut rt, query);
        assert!(results(&rt).iter().any(|hit| hit == special));
    }
    for query in ["a b/c?d&e", "mika", "mika chan"] {
        search(&mut rt, query);
        assert_eq!(results(&rt), [special]);
        let tree = rt.accessibility_json();
        let row = node(&tree, special).unwrap();
        assert_eq!(row.get("name").and_then(Value::as_str), Some("MiKa Chan"));
        assert!(row.to_string().contains("Character Cards"));
    }
    rt.key(KeyEvent::from(Key::Enter));
    until(&mut rt, |rt| rt.find("card-detail").is_some());
    assert_eq!(
        node(&rt.accessibility_json(), "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("MiKa Chan")
    );
    assert_eq!(rt.state.screen, Screen::Cards);
}

#[test]
fn caption_search_opens_saved_top_multiline_style_with_fractional_and_integral_offsets() {
    use anima_core::settings::CaptionLayoutMode;
    let mut rt = settings();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor
        .block_on(
            rt.state
                .runtime_handle()
                .unwrap()
                .update::<CaptionsSettings>(|values| {
                    values.enabled = true;
                    values.docking = "top".into();
                    values.layout_mode = CaptionLayoutMode::Multi;
                    values.font_size = 125.;
                    values.head_tethered_caption_offset.x = -2.25;
                    values.head_tethered_caption_offset.y = 7.;
                }),
        )
        .unwrap();
    search(&mut rt, "closed captions");
    rt.key(KeyEvent::from(Key::Enter));
    until(&mut rt, |rt| rt.find("caption-font").is_some());
    let tree = rt.accessibility_json();
    assert!(has_state(
        node(&tree, "caption-dock-top").unwrap(),
        "selected"
    ));
    assert!(has_state(
        node(&tree, "caption-layout-multi").unwrap(),
        "selected"
    ));
    assert_eq!(field_value(&tree, "caption-font"), Some("125"));
    assert_eq!(field_value(&tree, "caption-x"), Some("-2.25"));
    assert_eq!(field_value(&tree, "caption-y"), Some("7"));
}

#[test]
fn searching_for_malformed_captions_or_profile_does_not_offer_a_destructive_default() {
    let root = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let repo = anima_store::SettingsRepo::new(
        anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
    );
    let captions = serde_json::json!({"enabled":true, "docking":"sideways", "layoutMode":42, "fontSize":"big", "headTetheredCaptionOffset":{"x":"bad","y":3.5}});
    let profile = serde_json::json!({"name":42, "description":"About Kira", "prompt":true, "voiceProfileId":"vp-1"});
    repo.set(CaptionsSettings::KEY, &captions).unwrap();
    repo.set(UserProfileSettings::KEY, &profile).unwrap();
    drop(repo);
    let runtime = anima_runtime::Runtime::open(paths.clone()).unwrap();
    let mut rt = test_app_with_runtime("settings", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    rt.frame(DT);
    search(&mut rt, "captions");
    rt.key(KeyEvent::from(Key::Enter));
    until(&mut rt, |rt| rt.find("caption-retry").is_some());
    let tree = rt.accessibility_json();
    assert!(has_state(node(&tree, "caption-save").unwrap(), "disabled"));
    assert!(node(&tree, "caption-font").is_none());
    rt.click("settings-back");
    search(&mut rt, "user profile");
    rt.key(KeyEvent::from(Key::Enter));
    until(&mut rt, |rt| rt.find("user-profile-retry").is_some());
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "user-profile-load-error")
            .unwrap()
            .to_string()
            .contains("invalid values")
    );
    assert!(node(&tree, "user-profile-save").is_none());
    assert!(!tree.to_string().contains("About Kira"));
    assert!(!tree.to_string().contains("vp-1"));
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    for (key, expected) in [
        (UserProfileSettings::KEY, profile),
        (CaptionsSettings::KEY, captions),
    ] {
        let stored: String = db
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&stored).unwrap(),
            expected
        );
    }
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
    let overview = rt.accessibility_json();
    let tree = overview.to_string();
    assert!(tree.contains("Build info"));
    assert!(tree.contains("Links"));
    assert!(tree.contains("MIT · Anima source code"));
    assert_eq!(
        role_count(&overview, "link"),
        2,
        "only the two official external links are offered"
    );
    for (key, label, url) in [
        (
            "about-docs",
            "Documentation",
            "https://github.com/7n1m4/7n1m4/tree/main/docs",
        ),
        ("about-github", "GitHub", "https://github.com/7n1m4/7n1m4"),
    ] {
        let link = node(&overview, key).expect("official link");
        assert_eq!(link.get("role").and_then(Value::as_str), Some("link"));
        assert_eq!(link.get("name").and_then(Value::as_str), Some(label));
        assert_eq!(link.get("description").and_then(Value::as_str), Some(url));
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.text.as_deref() == Some(url))
        );
        assert!(rt.take_url_requests().is_empty());
        rt.click(key);
        assert_eq!(rt.take_url_requests(), [url]);
        assert_eq!(rt.state.screen, Screen::About);
    }
    rt.click("about-notices");
    let catalog = rt.accessibility_json();
    let tree = catalog.to_string();
    assert!(tree.contains("Third-party notices"));
    assert!(tree.contains("Spine Editor license"));
    assert!(tree.contains("copyright notice and full agreement"));
    assert!(tree.contains("No character model is bundled. Character assets are user-supplied"));
    assert!(tree.contains("Cubism Core is not bundled"));
    assert!(tree.contains("Live2D and Cubism notices are not shipped"));
    assert!(tree.contains("docs/design-live2d-legal-gate.md"));
    for (file, covers, clause, original) in [
        (
            "MIT.txt",
            "Anima source code and MIT-licensed components",
            "Permission is hereby granted, free of charge",
            include_str!("../../../LICENSES/MIT.txt"),
        ),
        (
            "BSD-3-Clause.txt",
            "retained notices for the Flutter SDK",
            "Redistribution and use in source and binary forms",
            include_str!("../../../LICENSES/BSD-3-Clause.txt"),
        ),
        (
            "Apache-2.0.txt",
            "Apache-2.0 components",
            "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION",
            include_str!("../../../LICENSES/Apache-2.0.txt"),
        ),
        (
            "MPL-2.0.txt",
            "MPL-2.0 components",
            "Mozilla Public License Version 2.0",
            include_str!("../../../LICENSES/MPL-2.0.txt"),
        ),
        (
            "ISC.txt",
            "legacy yaml package",
            "Permission to use, copy, modify, and/or distribute",
            include_str!("../../../LICENSES/ISC.txt"),
        ),
        (
            "OFL-1.1.txt",
            "Bundled fonts",
            "SIL OPEN FONT LICENSE Version 1.1",
            include_str!("../../../LICENSES/OFL-1.1.txt"),
        ),
        (
            "Spine-Runtimes-License-Agreement-2025-04-05.txt",
            "Spine Runtimes 4.2",
            "Last updated April 5, 2025",
            include_str!("../../../LICENSES/Spine-Runtimes-License-Agreement-2025-04-05.txt"),
        ),
        (
            "Spine-Runtimes-License-Agreement-2019-05-01.txt",
            "Spine Runtimes 4.0 and 4.1",
            "Last updated May 1, 2019",
            include_str!("../../../LICENSES/Spine-Runtimes-License-Agreement-2019-05-01.txt"),
        ),
        (
            "GPL-3.0-or-later.txt",
            "Alternative license for JSZip",
            "GNU GENERAL PUBLIC LICENSE",
            include_str!("../../../LICENSES/GPL-3.0-or-later.txt"),
        ),
    ] {
        let key = format!("about-license-{file}");
        let row = node(&catalog, &key).expect("bundled license row");
        assert_eq!(row.get("name").and_then(Value::as_str), Some(file));
        let coverage = row.get("description").and_then(Value::as_str).unwrap();
        assert!(
            coverage.contains(covers),
            "missing license coverage for {file}"
        );
        reveal(&mut rt, &key);
        rt.click(&key);
        let detail = rt.accessibility_json();
        let text = |key| {
            node(&detail, key)
                .unwrap()
                .get("name")
                .and_then(Value::as_str)
                .unwrap()
        };
        assert_eq!(text("settings-title"), file);
        assert_eq!(text("about-source"), format!("LICENSES/{file}"));
        assert_eq!(text("about-coverage"), coverage);
        let body = text("about-license-text");
        assert!(
            body.contains(clause),
            "{file} must open its own bundled license text"
        );
        assert!(body == original, "{file} must be complete and unmodified");
        rt.click("settings-back");
        let list = rt.accessibility_json();
        assert!(
            node(&list, &key).is_some(),
            "back returns to the selected license entry"
        );
        assert!(node(&list, "about-license-text").is_none());
        assert!(rt.take_url_requests().is_empty());
    }
    rt.click("settings-back");
    assert!(node(&rt.accessibility_json(), "about-notices").is_some());
}
