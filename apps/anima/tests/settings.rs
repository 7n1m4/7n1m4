// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{
    CaptionsSettings, ChatSettings, ControlStripSettings, GeneralSettings, SettingsSection,
    ThemeSettings, UserProfileSettings, VisionSettings,
};
use anima_runtime::providers::ProviderEdit;
use rune::rune_json::Value;
use rune::{BackGestureEvent, Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value as Json, json};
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
    assert_eq!(
        results(&rt),
        [
            "settings-search-result-area-memory",
            "settings-search-result-mem-dream-signals"
        ]
    );
    rt.click("settings-search-clear");
    assert_eq!(
        results(&rt),
        suggestions,
        "clearing replaces filtered rows with the original suggestion slice"
    );
    for query in [
        "zzz-no-match",
        "live conversation",
        "gemini live",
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
    // The unrelated Live2D editor can still match this term.
    type_text(&mut rt, "live");
    assert!(
        !results(&rt)
            .iter()
            .any(|id| id == "settings-search-result-area-voice")
    );
    rt.click("settings-search-clear");
    for query in ["system", "  SYSTEM  ", "sYsTeM"] {
        type_text(&mut rt, query);
        assert_eq!(
            results(&rt),
            [
                "settings-search-result-area-memory",
                "settings-search-result-sys-general",
                "settings-search-result-area-appearance",
                "settings-search-result-mem-dream-signals"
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
    assert_eq!(
        results(&rt),
        [
            "settings-search-result-area-memory",
            "settings-search-result-mem-dream-signals"
        ]
    );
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
fn back_from_signals_restores_its_filtered_anchor_before_leaving_the_area() {
    let size = (320., 560.);
    let mut ui =
        test_app("settings", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
    ui.frame(0.);
    press_control(&mut ui, "settings-areas");
    press_control(&mut ui, "settings-filter-area-memory");
    let signal = "settings-route-mem-dream-signals";
    assert!(ui.find("settings-route-area-memory").is_some());
    assert!(ui.find("settings-route-area-card").is_none());
    press_control(&mut ui, signal);
    assert!(ui.find("settings-page-mem-dream-signals").is_some());
    ui.key(KeyEvent::from(Key::BrowserBack));
    ui.frame(DT);
    assert_eq!(ui.presented_focus_key(), Some(signal));
    assert!(ui.find("settings-route-area-card").is_none());
    press_control(&mut ui, "settings-areas");
    let tree = ui.accessibility_json();
    let path = node(&tree, "settings-area-path").unwrap().to_string();
    assert!(
        path.contains("Settings / Memory / The Dream State"),
        "{path}"
    );
    assert!(has_state(
        node(&tree, "settings-filter-area-memory").unwrap(),
        "selected"
    ));
    assert!(ui.back_gesture(BackGestureEvent::Cancelled));
    ui.frame(DT);
    assert!(ui.find("settings-filter-area-memory").is_some());
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    ui.frame(DT);
    assert_eq!(ui.presented_focus_key(), Some("settings-areas"));
    assert!(ui.find(signal).is_some());
    assert!(ui.find("settings-route-area-card").is_none());
    ui.key(KeyEvent::from(Key::Escape));
    ui.frame(DT);
    assert_eq!(ui.state.screen, Screen::Settings);
    assert!(ui.find("settings-route-area-card").is_some());
    assert!(ui.find("general-preferences").is_some());
}

#[test]
fn stage_filter_opens_captions_as_a_leaf_and_back_restores_its_siblings() {
    let mut rt = settings();
    press_control(&mut rt, "settings-areas");
    press_control(&mut rt, "settings-filter-area-stage");
    let captions = "settings-route-stage-captions";
    let controls = "settings-route-stage-controls";
    assert!(rt.find(controls).is_some());
    press_control(&mut rt, captions);
    wait_for_key(&mut rt, "caption-enabled");
    assert!(rt.find("caption-save").is_some());
    assert!(rt.find("settings-areas").is_none());
    assert!(rt.find(controls).is_none());
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    until(&mut rt, |rt| rt.presented_focus_key() == Some(captions));
    let tree = rt.accessibility_json();
    assert_eq!(
        node(&tree, "settings-areas")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Stage")
    );
    assert!(node(&tree, controls).is_some());
    assert!(node(&tree, "settings-route-area-card").is_none());
    assert!(node(&tree, "caption-enabled").is_none());
}

#[test]
fn compact_sessions_filter_and_full_row_keep_the_same_name_after_back() {
    let size = (320., 640.);
    let mut ui =
        test_app("settings", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
    ui.frame(DT);
    press_control(&mut ui, "settings-areas");
    let filter = "settings-filter-area-sessions";
    let row = "settings-route-area-sessions";
    for key in [filter, row] {
        let tree = ui.accessibility_json();
        assert_eq!(
            node(&tree, key)
                .unwrap()
                .get("name")
                .and_then(Value::as_str),
            Some("Sessions")
        );
        press_control(&mut ui, key);
    }
    until(&mut ui, |ui| ui.find("session-new").is_some());
    press_control(&mut ui, "back");
    until(&mut ui, |ui| ui.presented_focus_key() == Some(row));
    let tree = ui.accessibility_json();
    assert_eq!(
        node(&tree, "settings-areas")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Sessions")
    );
    assert!(node(&tree, "settings-route-area-card").is_none());
}

#[test]
fn returning_from_a_global_result_does_not_relabel_the_filtered_area() {
    let mut ui = settings();
    press_control(&mut ui, "settings-areas");
    press_control(&mut ui, "settings-filter-area-data");
    ui.click("settings-search");
    type_text(&mut ui, "vision");
    press_control(&mut ui, "settings-search-result-vision");
    assert!(ui.find("settings-page-vision").is_some());
    press_control(&mut ui, "settings-back");
    assert!(ui.find("settings-route-area-data").is_some());
    assert!(ui.find("settings-route-vision").is_none());
    press_control(&mut ui, "settings-areas");
    let tree = ui.accessibility_json();
    let path = node(&tree, "settings-area-path").unwrap().to_string();
    assert!(path.contains("Settings / Data"), "{path}");
    assert!(!path.contains("Vision"));
    assert!(has_state(
        node(&tree, "settings-filter-area-data").unwrap(),
        "selected"
    ));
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
    let ownership = profile_lock(&paths);
    rt.request_quit(rune::QuitReason::User);
    rt.frame(DT);
    assert!(
        rt.state.runtime_handle().is_some(),
        "Quit must drain the hidden editor"
    );
    db.execute_batch("COMMIT").unwrap();
    drop(db);
    await_profile_release(&mut rt, ownership);
    let reopened =
        anima_runtime::Runtime::open(paths).expect("could not reopen the settings profile");
    drop(rt);
    let saved = executor
        .block_on(reopened.handle().saved_settings::<CaptionsSettings>())
        .unwrap()
        .unwrap();
    assert_eq!(saved.enabled, !initial);
    executor.block_on(reopened.shutdown()).unwrap();
}

// Closing hides the handle before shutdown releases the stable lock.
// Reopening earlier can race validation of SQLite's retiring sidecars.
fn profile_lock(paths: &anima_runtime::ProfilePaths) -> std::fs::File {
    std::fs::File::options()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap()
}

fn await_profile_release(rt: &mut Runtime<State>, ownership: std::fs::File) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(DT);
        assert!(rt.find("retry-close").is_none(), "profile shutdown failed");
        if rt.state.runtime_handle().is_none() {
            match ownership.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {}
                Err(std::fs::TryLockError::Error(error)) => panic!("profile lock failed: {error}"),
            }
        }
        assert!(
            Instant::now() < deadline,
            "Quit did not release the profile"
        );
        std::thread::yield_now();
    }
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
fn releasing_a_removed_search_hit_cannot_open_its_replacement() {
    let mut rt = settings();
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for (instance, label, model) in [
        ("gone", "Mystery Node", "former-model"),
        ("kept", "Another Node", "mystery-model"),
    ] {
        executor
            .block_on(handle.save_provider(ProviderEdit {
                id: "openai".into(),
                instance_id: instance.into(),
                label: label.into(),
                model: model.into(),
                ..Default::default()
            }))
            .unwrap();
    }
    let gone = "settings-search-result-prov-openai:gone";
    let kept = "settings-search-result-prov-openai:kept";
    search(&mut rt, "mystery");
    until(&mut rt, |rt| results(rt) == [gone, kept]);
    let (x, y) = rt.find(gone).unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    assert!(
        executor
            .block_on(handle.delete_provider("openai", "gone"))
            .unwrap()
    );
    until(&mut rt, |rt| results(rt) == [kept]);
    assert_eq!(rt.find(kept), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::Settings);
    assert!(rt.find("provider-editor").is_none());
    assert_eq!(results(&rt), [kept]);
    for query in ["Mystery Node", "absent"] {
        search(&mut rt, query);
        assert!(rt.find("settings-search-empty").is_some());
        rt.key(Key::Enter.into());
        rt.frame(DT);
        assert_eq!(rt.state.screen, Screen::Settings);
    }
    search(&mut rt, "mystery");
    rt.click(kept);
    wait_for_key(&mut rt, "provider-editor");
    let tree = rt.accessibility_json();
    assert_eq!(field_value(&tree, "provider-label"), Some("Another Node"));
    assert_eq!(field_value(&tree, "provider-model"), Some("mystery-model"));
}

#[test]
fn tool_search_opens_mcp_settings_without_starting_and_back_restores_the_hit() {
    use anima_runtime::integrations::{McpEdit, PeerState, SecretUpdate};

    let mut rt = settings();
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor
        .block_on(handle.save_mcp(McpEdit {
            name: "files".into(),
            enabled: true,
            command: SecretUpdate::Set("private-program-canary".into()),
            ..Default::default()
        }))
        .unwrap();
    // A generic Integrations visit would resume ACP rather than open the tool settings.
    search(&mut rt, "acp");
    rt.click("settings-search-result-area-integrations");
    rt.click("integrations-acp");
    wait_for_key(&mut rt, "acp-add");
    rt.click("back");
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-search")
    });

    search(&mut rt, "tool");
    let hit = "settings-search-result-external-tools";
    let original = results(&rt);
    assert_eq!(original.first().map(String::as_str), Some(hit));
    let tree = rt.accessibility_json();
    assert_eq!(
        node(&tree, hit)
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("External Tools (MCP)")
    );
    rt.key(Key::Enter.into());
    wait_for_key(&mut rt, "mcp-edit-files");
    assert_eq!(rt.state.screen, Screen::Integrations);
    assert!(has_state(
        node(&rt.accessibility_json(), "integrations-mcp").unwrap(),
        "selected"
    ));
    assert!(rt.find("integration-confirmation").is_none());
    rt.click("mcp-edit-files");
    let editor = rt.accessibility_json();
    assert_eq!(field_value(&editor, "integration-name"), Some("files"));
    assert!(node(&editor, "integration-stdio").is_some());
    assert!(!editor.to_string().contains("private-program-canary"));
    rt.click("back");
    until(&mut rt, |rt| rt.presented_focus_key() == Some(hit));
    assert_eq!(results(&rt), original);
    let tree = rt.accessibility_json();
    let field = node(&tree, "settings-search").unwrap();
    assert_eq!(field.get("value").and_then(Value::as_str), Some("tool"));
    assert!(!tree.to_string().contains("private-program-canary"));
    rt.click(hit);
    wait_for_key(&mut rt, "integration-editor");
    assert_eq!(
        field_value(&rt.accessibility_json(), "integration-name"),
        Some("files")
    );
    rt.click("integration-editor-cancel");
    let peers = executor.block_on(handle.mcp_peers()).unwrap();
    assert_eq!(peers[0].name, "files");
    assert!(matches!(peers[0].state, PeerState::Stopped));
    assert_eq!(peers[0].discovered_tools, None);
}

#[test]
fn phone_tool_back_keeps_the_query_without_refocusing_text_but_a_new_visit_drops_it() {
    let size = (390.0, 844.0);
    let mut rt = test_app("phone", size).headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    rt.frame(DT);
    rt.update(|s, _| s.navigate(Screen::Settings));
    wait_for_key(&mut rt, "settings-search");
    rt.click("settings-search");
    type_text(&mut rt, "tool");
    let hit = "settings-search-result-external-tools";
    let original = results(&rt);
    rt.click(hit);
    wait_for_key(&mut rt, "mcp-add");
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    wait_for_key(&mut rt, hit);
    rt.frame(DT);
    assert_eq!(results(&rt), original);
    let tree = rt.accessibility_json();
    let field = node(&tree, "settings-search").unwrap();
    assert_eq!(field.get("value").and_then(Value::as_str), Some("tool"));
    assert!(!has_state(field, "focused"));
    assert_ne!(rt.presented_focus_key(), Some("settings-search"));

    rt.click(hit);
    wait_for_key(&mut rt, "mcp-add");
    rt.update(|s, _| s.navigate(Screen::Stage));
    wait_for_key(&mut rt, "mobile-menu");
    rt.update(|s, _| s.navigate(Screen::Settings));
    wait_for_key(&mut rt, "settings-search");
    assert!(results(&rt).is_empty());
    let tree = rt.accessibility_json();
    let field = node(&tree, "settings-search").unwrap();
    assert_eq!(field.get("value").and_then(Value::as_str), Some(""));
}

#[test]
fn tool_shortcut_cannot_replace_an_unfinished_agent_draft() {
    let mut rt = settings();
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let guide = executor
        .block_on(handle.create_card("Tool guide", r#"{"name":"Tool guide"}"#.into()))
        .unwrap();
    let guide_key = format!("settings-search-result-card-{}", guide.id);
    let card = guide_key.as_str();
    let mcp = "settings-search-result-external-tools";
    let integrations = "settings-search-result-area-integrations";
    let controls = "settings-search-result-stage-controls";
    let category = |rt: &Runtime<State>, key: &str, expected: &str| {
        let tree = rt.accessibility_json();
        let help = node(&tree, key)
            .unwrap()
            .get("description")
            .and_then(Value::as_str)
            .unwrap();
        assert_eq!(help.split_once(" · ").unwrap().0, expected);
    };
    search(&mut rt, "providers (chat)");
    category(
        &rt,
        "settings-search-result-provider-chat",
        "Providers (Chat)",
    );
    search(&mut rt, "tool");
    wait_for_key(&mut rt, card);
    assert_eq!(results(&rt), [card, mcp, integrations, controls]);
    category(&rt, mcp, "Developer Tools");
    search(&mut rt, "acp");
    rt.click(integrations);
    rt.click("integrations-acp");
    wait_for_key(&mut rt, "acp-empty");
    rt.click("acp-add");
    rt.update(|_, tx| tx.focus("integration-name", true));
    rt.frame(DT);
    type_text(&mut rt, "working draft");
    rt.click("back");
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-search")
    });
    search(&mut rt, "tool");
    assert!(rt.find(mcp).is_none());
    assert_eq!(results(&rt), [card, integrations, controls]);
    rt.click(card);
    wait_for_key(&mut rt, "card-detail");
    let tree = rt.accessibility_json();
    assert_eq!(
        node(&tree, "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Tool guide")
    );
    rt.key(Key::BrowserBack.into());
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-search")
    });
    search(&mut rt, "tool");
    rt.click(controls);
    wait_for_key(&mut rt, "strip-collapsed");
    rt.click("settings-back");
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-search")
    });
    search(&mut rt, "tool");
    assert_eq!(results(&rt), [card, integrations, controls]);
    rt.click(integrations);
    let tree = rt.accessibility_json();
    assert_eq!(
        field_value(&tree, "integration-name"),
        Some("working draft")
    );
    assert!(node(&tree, "integration-stdio").is_none());
}

#[test]
fn compact_hearing_search_reveals_the_account_below_audio_devices() {
    let size = (360.0, 640.0);
    let mut rt =
        test_app("settings", size).headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    rt.frame(DT);
    search(&mut rt, "providers (hearing)");
    rt.key(Key::Enter.into());
    until(&mut rt, |rt| {
        rt.find("voice-hearing-provider").is_some() && rt.find("voice-loading").is_none()
    });
    rt.frame(0.300);
    let elements = rt.elements();
    let rect = |key: &str| {
        elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap()
            .rect
    };
    let [_, top, _, height] = rect("voice-scroll");
    let [_, y, _, h] = rect("voice-hearing-provider");
    assert!(h > 0. && y >= top - 0.5 && y + h <= top + height + 0.5);
    assert_ne!(rt.presented_focus_key(), Some("voice-hearing-provider"));
    assert!(rt.find("voice-mic-consent").is_none());
}

#[test]
fn provider_category_search_opens_the_matching_setup_without_an_account() {
    let mut rt = settings();
    for (category, id, label, control, back) in [
        (
            "Providers (Chat)",
            "provider-chat",
            "Chat provider",
            "providers-new",
            "back",
        ),
        (
            "Providers (Speech)",
            "provider-speech",
            "Speech provider",
            "voice-provider",
            "voice-back",
        ),
        (
            "Providers (Hearing)",
            "provider-hearing",
            "Hearing provider",
            "voice-hearing-provider",
            "voice-back",
        ),
    ] {
        search(&mut rt, &category.to_lowercase());
        let key = format!("settings-search-result-{id}");
        assert_eq!(results(&rt), [key.as_str()]);
        let tree = rt.accessibility_json();
        let hit = node(&tree, &key).unwrap();
        assert_eq!(hit.get("name").and_then(Value::as_str), Some(label));
        let help = hit.get("description").and_then(Value::as_str).unwrap();
        assert_eq!(help.split_once(" · ").unwrap().0, category);
        rt.key(Key::Enter.into());
        until(&mut rt, |rt| rt.find(control).is_some());
        assert!(rt.find("settings-search").is_none());
        assert!(rt.find("voice-mic-consent").is_none());
        assert!(rt.find("voice-mic-opening").is_none());
        assert!(rt.find("voice-mic-capturing").is_none());
        if id == "provider-chat" {
            rt.click(control);
            wait_for_key(&mut rt, "provider-definition-search");
            rt.click("provider-editor-back");
        }
        rt.click(back);
        until(&mut rt, |rt| {
            rt.presented_focus_key() == Some("settings-search")
        });
        assert!(results(&rt).is_empty());
        assert!(rt.find("settings-search-clear").is_none());
    }
}

#[test]
fn taskless_chat_and_unlabelled_speech_keep_their_exact_accounts_in_search() {
    let mut rt = settings();
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for (id, instance, label, model, enabled) in [
        ("openai", "勤務/大阪&?", "Local", "shared", true),
        ("openai", "勤務/東京&?", "Local", "shared", false),
        ("kokoro-local", "reader", "", "narrator", true),
    ] {
        executor
            .block_on(handle.save_provider(ProviderEdit {
                id: id.into(),
                instance_id: instance.into(),
                label: label.into(),
                model: model.into(),
                enabled,
                ..Default::default()
            }))
            .unwrap();
    }
    let osaka = "settings-search-result-prov-openai:勤務/大阪&?";
    let tokyo = "settings-search-result-prov-openai:勤務/東京&?";
    search(&mut rt, "providers (chat)");
    until(&mut rt, |rt| {
        rt.find(osaka).is_some() && rt.find(tokyo).is_some()
    });
    for term in ["openai", "Local", "chat", "勤務"] {
        search(&mut rt, term);
        let tree = rt.accessibility_json();
        for (key, instance) in [(osaka, "勤務/大阪&?"), (tokyo, "勤務/東京&?")] {
            let row = node(&tree, key).unwrap_or_else(|| panic!("{term} lost {instance}"));
            assert_eq!(row.get("name").and_then(Value::as_str), Some("Local"));
            let help = row.get("description").and_then(Value::as_str).unwrap();
            assert!(help.starts_with("Providers (Chat) · "));
            assert!(help.contains(instance));
        }
    }
    search(&mut rt, "勤務/東京&?");
    assert_eq!(results(&rt), [tokyo]);
    rt.key(Key::Enter.into());
    wait_for_key(&mut rt, "provider-editor");
    let tree = rt.accessibility_json();
    assert_eq!(field_value(&tree, "provider-label"), Some("Local"));
    assert_eq!(field_value(&tree, "provider-model"), Some("shared"));
    assert_eq!(
        node(&tree, "provider-enabled")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Account disabled")
    );
    rt.click("provider-editor-back");
    rt.click("back");
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-search")
    });
    assert!(results(&rt).is_empty());
    search(&mut rt, "providers (speech)");
    let speech = "settings-search-result-prov-kokoro-local:reader";
    wait_for_key(&mut rt, speech);
    assert_eq!(
        results(&rt),
        [speech, "settings-search-result-provider-speech"]
    );
    let tree = rt.accessibility_json();
    let hit = node(&tree, speech).unwrap();
    assert_eq!(
        hit.get("name").and_then(Value::as_str),
        Some("kokoro-local")
    );
    assert!(
        hit.get("description")
            .and_then(Value::as_str)
            .unwrap()
            .starts_with("Providers (Speech) · ")
    );
    rt.key(Key::Enter.into());
    wait_for_key(&mut rt, "provider-editor");
    let tree = rt.accessibility_json();
    assert_eq!(field_value(&tree, "provider-label"), Some(""));
    assert_eq!(field_value(&tree, "provider-model"), Some("narrator"));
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
    for (id, kind) in [
        ("google-gemini", ProviderKind::OpenAiCompatible),
        ("openai", ProviderKind::GoogleGemini),
    ] {
        repo.upsert_instance(&StoredProvider {
            id: id.into(),
            kind,
            label: "Retired search marker".into(),
            config: json!({"model":"retired-model-marker"}),
            enabled: true,
            updated_at: 1,
            instance_id: "old".into(),
            is_primary: true,
        })
        .unwrap();
    }
    drop(repo);
    anima_store::CardRepo::new(db)
        .insert("card-1", r#"{"name":"Mika"}"#, "Mika")
        .unwrap();
    let profile = anima_runtime::Runtime::open(paths).unwrap();
    let mut rt = test_app_with_runtime("settings", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    rt.frame(DT);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "settings-provider-status")
            .and_then(|status| status.get("name"))
            .and_then(Value::as_str)
            == Some("Providers: 0 enabled")
    });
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
        let shortcut = match query {
            "providers (speech)" => Some("settings-search-result-provider-speech"),
            "providers (hearing)" => Some("settings-search-result-provider-hearing"),
            "providers (chat)" => Some("settings-search-result-provider-chat"),
            "TRANSCRIPTION" => Some("settings-search-result-local-inference"),
            _ => None,
        };
        if let Some(shortcut) = shortcut {
            assert_eq!(results(&rt), [key.as_str(), shortcut], "{query}");
        } else {
            assert_eq!(results(&rt), [key.as_str()], "{query}");
        }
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
        "retired search marker",
        "retired-model-marker",
        "google-gemini",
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
    search(&mut rt, "providers (chat)");
    rt.click("settings-search-result-provider-chat");
    wait_for_key(&mut rt, "provider-chat-picker");
    let tree = rt.accessibility_json();
    let picker = node(&tree, "provider-chat-picker").unwrap();
    assert!(node(picker, "provider-chat-model").is_some());
    assert!(node(&tree, "provider-editor").is_none());
    press_control(&mut rt, "back");
    until(&mut rt, |rt| {
        rt.presented_focus_key() == Some("settings-search")
    });
    assert!(results(&rt).is_empty());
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
fn account_search_uses_public_names_models_and_roles_not_protocol_or_private_options() {
    use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider};
    let root = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let repo = ProviderRepo::new(db.clone());
    for (id, label, config) in [
        (
            "p1",
            "Local",
            json!({
                "model":"custom-reader", "category":"quantum", "deployment":"gpt-prod",
                "tasks":["chat", "embedding", 7], "secret-extension":"hidden-value"
            }),
        ),
        (
            "whisper-local",
            "内存Memory设定",
            json!({"model":"dictation-small", "deployment":"azure-eastus-deployment"}),
        ),
        ("openai", "設定", json!({"model":"gpt-prod"})),
    ] {
        repo.upsert_instance(&StoredProvider {
            id: id.into(),
            kind: ProviderKind::OpenAiCompatible,
            label: label.into(),
            config,
            enabled: false,
            updated_at: 0,
            instance_id: String::new(),
            is_primary: false,
        })
        .unwrap();
    }
    drop(repo);
    anima_store::CardRepo::new(db)
        .insert("card", r#"{"name":"Hana"}"#, "Hana")
        .unwrap();
    let profile = anima_runtime::Runtime::open(paths).unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor
        .block_on(
            profile
                .handle()
                .update::<GeneralSettings>(|s| s.language = "zh-Hant".into()),
        )
        .unwrap();
    let mut rt = test_app_with_runtime("settings", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    rt.frame(DT);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "general-locale")
            .and_then(|n| n.get("name"))
            .and_then(Value::as_str)
            == Some("Requested: zh-Hant. Interface: English only.")
    });
    let local = "settings-search-result-prov-p1:";
    let whisper = "settings-search-result-prov-whisper-local:";
    let chat = "settings-search-result-prov-openai:";
    search(&mut rt, "transcription");
    wait_for_key(&mut rt, whisper);
    assert_eq!(
        results(&rt),
        [whisper, "settings-search-result-local-inference"]
    );
    for query in [
        "azure-eastus-deployment",
        "embedding",
        "7",
        "quantum",
        "secret-extension",
        "hidden-value",
        "open-ai-compatible",
        "Edit this provider account",
        "Whisper (Local) · dictation-small",
    ] {
        search(&mut rt, query);
        assert!(results(&rt).is_empty(), "unexpected match for {query}");
        assert!(rt.find("settings-search-empty").is_some());
    }
    search(&mut rt, "chat");
    assert!(rt.find(chat).is_some());
    assert!(rt.find(local).is_none());
    search(&mut rt, "内存MEMORY设定");
    assert_eq!(results(&rt), [whisper]);
    search(&mut rt, "dictation-small");
    assert_eq!(results(&rt), [whisper]);
    for (query, key, name, category, model) in [
        (
            "WHISPER (LOCAL)",
            whisper,
            "内存Memory设定",
            "Providers (Hearing)",
            "dictation-small",
        ),
        (
            "custom-reader",
            local,
            "Local",
            "Providers",
            "custom-reader",
        ),
        ("GPT-PROD", chat, "設定", "Providers (Chat)", "gpt-prod"),
    ] {
        search(&mut rt, query);
        assert_eq!(results(&rt), [key]);
        let tree = rt.accessibility_json();
        let row = node(&tree, key).unwrap();
        assert_eq!(row.get("name").and_then(Value::as_str), Some(name));
        let help = row.get("description").and_then(Value::as_str).unwrap();
        assert_eq!(help.split_once(" · ").unwrap().0, category);
        assert!(help.contains(model));
        if key == whisper {
            assert!(help.contains("Whisper (Local)"));
        }
        for private in [
            "azure-eastus-deployment",
            "quantum",
            "embedding",
            "hidden-value",
            "open-ai-compatible",
        ] {
            assert!(!help.contains(private));
        }
        if key == local {
            assert!(!help.contains("gpt-prod"));
        }
        rt.key(Key::Enter.into());
        wait_for_key(&mut rt, "provider-editor");
        let tree = rt.accessibility_json();
        assert_eq!(field_value(&tree, "provider-label"), Some(name));
        assert_eq!(field_value(&tree, "provider-model"), Some(model));
        rt.click("provider-editor-back");
        rt.click("back");
        until(&mut rt, |rt| {
            rt.presented_focus_key() == Some("settings-search")
        });
    }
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
    replace_field(rt, "general-language", value);
}

fn replace_field(rt: &mut Runtime<State>, key: &'static str, value: &str) {
    rt.update(|_, tx| {
        tx.scroll_into_view(key);
        tx.focus(key, true);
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

struct Preferences {
    ui: Runtime<State>,
    db: rusqlite::Connection,
    workers: tokio::runtime::Runtime,
    _root: tempfile::TempDir,
}

impl Preferences {
    fn new(general: Json, dark: bool) -> Self {
        Self::with_host(general, dark, SIZE, |paths| {
            anima_runtime::Runtime::open(paths).unwrap()
        })
    }

    fn with_host(
        general: Json,
        dark: bool,
        size: (f32, f32),
        open: fn(anima_runtime::ProfilePaths) -> anima_runtime::Runtime,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths = anima_runtime::ProfilePaths::preview(root.path()).unwrap();
        let workers = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let profile = workers.block_on(async { open(paths.clone()) });
        workers
            .block_on(profile.handle().skip_onboarding())
            .unwrap();
        let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        seed_preference(&db, GeneralSettings::KEY, &general);
        seed_preference(&db, ThemeSettings::KEY, &json!({"dark":dark}));
        let mut ui = test_app_with_runtime("settings", size, profile)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.));
        ui.frame(0.);
        Self {
            ui,
            db,
            workers,
            _root: root,
        }
    }

    fn stored(&self, key: &str) -> Json {
        let value: String = self
            .db
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .unwrap();
        serde_json::from_str(&value).unwrap()
    }

    fn general(&self) -> GeneralSettings {
        self.workers
            .block_on(
                self.ui
                    .state
                    .runtime_handle()
                    .unwrap()
                    .settings::<GeneralSettings>(),
            )
            .unwrap()
    }

    fn watch_writes(&self) {
        self.db
            .execute_batch(
                "CREATE TABLE preference_writes (key TEXT, value TEXT);
             CREATE TRIGGER record_preference AFTER UPDATE ON settings
             WHEN NEW.key IN ('settings/general','settings/captions')
             BEGIN INSERT INTO preference_writes VALUES(NEW.key, NEW.value); END;",
            )
            .unwrap();
    }

    fn writes(&self, key: &str) -> Vec<Json> {
        let mut statement = self
            .db
            .prepare("SELECT value FROM preference_writes WHERE key=?1 ORDER BY rowid")
            .unwrap();
        statement
            .query_map([key], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|value| serde_json::from_str(&value.unwrap()).unwrap())
            .collect()
    }

    fn reject_general(&self) {
        self.db.execute_batch(
            "CREATE TRIGGER reject_general BEFORE UPDATE ON settings WHEN NEW.key='settings/general'
             BEGIN SELECT RAISE(ABORT, 'private-write-detail'); END;",
        ).unwrap();
    }
}

fn seed_preference(db: &rusqlite::Connection, key: &str, section: &Json) {
    db.execute(
        "INSERT OR REPLACE INTO settings(key, value, updated_at) VALUES(?1, ?2, 0)",
        [key, &section.to_string()],
    )
    .unwrap();
}

fn press_control(rt: &mut Runtime<State>, key: &str) {
    reveal(rt, key);
    rt.click(key);
    rt.frame(DT);
}

fn wait_for_key(rt: &mut Runtime<State>, key: &str) {
    until(rt, |rt| rt.find(key).is_some());
}

fn assert_general_feedback(rt: &mut Runtime<State>, key: &str, role: &str, message: &str) {
    wait_for_key(rt, key);
    rt.frame(0.300);
    let tree = rt.accessibility_json();
    let general = node(&tree, "general-preferences").unwrap();
    let feedback = node(general, key).unwrap();
    assert_eq!(
        role_count(general, "alert") + role_count(general, "status"),
        1
    );
    assert_eq!(feedback.get("role").and_then(Value::as_str), Some(role));
    assert_eq!(feedback.get("name").and_then(Value::as_str), Some(message));
    let elements = rt.elements();
    let [_, top, _, height] = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("settings-scroll"))
        .unwrap()
        .rect;
    let mut messages = elements
        .iter()
        .filter(|e| e.text.as_deref() == Some(message));
    let [_, y, _, h] = messages.next().unwrap().rect;
    assert!(h > 0. && y >= top - 0.5 && y + h <= top + height + 0.5);
    assert!(messages.next().is_none());
    assert!(!tree.to_string().contains("private-write-detail"));
}

#[test]
fn language_save_and_rejected_retry_replace_one_visible_message_in_both_themes() {
    for dark in [false, true] {
        let mut app = Preferences::new(json!({"language":"en"}), dark);
        let expected = anima_app::theme::Theme::new(
            &ThemeSettings {
                dark,
                ..Default::default()
            },
            true,
        );
        assert_eq!(
            app.ui
                .elements()
                .iter()
                .find(|e| e.key.as_deref() == Some("settings-page"))
                .unwrap()
                .fill,
            expected.bg
        );
        replace_language(&mut app.ui, "de");
        save_general(&mut app.ui);
        assert_general_feedback(
            &mut app.ui,
            "general-saved",
            "status",
            "General preferences saved.",
        );
        assert_eq!(app.general().language, "de");

        replace_language(&mut app.ui, "fr");
        assert!(app.ui.find("general-saved").is_none());
        app.reject_general();
        save_general(&mut app.ui);
        assert_general_feedback(
            &mut app.ui,
            "general-error",
            "alert",
            "Could not save general preferences. Your edits are still here. Try saving again.",
        );
        assert!(app.ui.find("general-saved").is_none());
        assert_eq!(
            field_value(&app.ui.accessibility_json(), "general-language"),
            Some("fr")
        );
        assert_eq!(app.general().language, "de");
        app.db.execute_batch("DROP TRIGGER reject_general").unwrap();
        save_general(&mut app.ui);
        assert_general_feedback(
            &mut app.ui,
            "general-saved",
            "status",
            "General preferences saved.",
        );
        assert!(app.ui.find("general-error").is_none());
        assert_eq!(app.general().language, "fr");
    }
}

#[test]
fn opening_profile_blocks_blind_saves_then_language_updates_preserve_the_retired_sync_key() {
    let root = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let path = paths.data.join("airi.sqlite");
    let rows = anima_store::SettingsRepo::new(anima_store::Database::open(&path).unwrap());
    rows.set(
        anima_core::settings::OnboardingSettings::KEY,
        &json!({"onboarding/v3-skipped":true}),
    )
    .unwrap();
    rows.set(
        GeneralSettings::KEY,
        &json!({"language":"en", "disableTransitions":true,
        "usePageSpecificTransitions":true, "remoteSyncEnabled":true}),
    )
    .unwrap();
    drop(rows);
    let mut ui = anima_app::preview_app(root.path().to_path_buf())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.);
    assert!(ui.find("opening-profile").is_some());
    assert!(ui.find("general-save").is_none());
    assert!(ui.state.runtime_handle().is_none());
    wait_for_key(&mut ui, "stage-more");
    ui.click("stage-more");
    press_control(&mut ui, "stage-settings");
    wait_for_key(&mut ui, "general-language");
    let tree = ui.accessibility_json();
    assert_eq!(field_value(&tree, "general-language"), Some("en"));
    assert!(has_state(node(&tree, "general-save").unwrap(), "disabled"));
    replace_language(&mut ui, "ja");
    assert!(!has_state(
        node(&ui.accessibility_json(), "general-save").unwrap(),
        "disabled"
    ));
    save_general(&mut ui);
    wait_for_key(&mut ui, "general-saved");
    let rows = anima_store::SettingsRepo::new(anima_store::Database::open(&path).unwrap());
    let saved = rows.get::<Json>(GeneralSettings::KEY).unwrap().unwrap();
    assert_eq!(saved["language"], "ja");
    assert_eq!(saved["disableTransitions"], true);
    assert_eq!(saved["usePageSpecificTransitions"], true);
    assert_eq!(saved["remoteSyncEnabled"], true);
}

#[test]
fn english_settings_route_to_real_controls_and_a_non_deferred_chat_composer() {
    // A skipped, empty profile offers character selection instead of a composer.
    let mut ui = test_app("stage", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    wait_for_key(&mut ui, "stage-more");
    ui.click("stage-more");
    press_control(&mut ui, "stage-settings");
    wait_for_key(&mut ui, "general-language");
    replace_language(&mut ui, "en");
    save_general(&mut ui);
    wait_for_key(&mut ui, "general-saved");
    let tree = ui.accessibility_json();
    for (key, expected) in [
        ("settings-title", "Settings"),
        ("settings-route-stage-controls", "Stage controls"),
        ("settings-route-area-chat", "Conversation"),
        ("general-locale", "Requested: en. Interface: English only."),
    ] {
        assert_eq!(
            node(&tree, key)
                .unwrap()
                .get("name")
                .and_then(Value::as_str),
            Some(expected)
        );
    }
    assert!(!tree.to_string().contains("Host"));
    press_control(&mut ui, "settings-route-stage-controls");
    wait_for_key(&mut ui, "strip-collapsed");
    ui.click("settings-back");
    press_control(&mut ui, "settings-route-area-chat");
    assert_eq!(ui.state.screen, Screen::Chat);
    until(&mut ui, |ui| {
        node(&ui.accessibility_json(), "composer").is_some_and(|n| !has_state(n, "disabled"))
    });
    ui.click("composer");
    type_text(&mut ui, "Hello");
    let tree = ui.accessibility_json();
    assert!(!has_state(node(&tree, "send").unwrap(), "disabled"));
    for (key, expected) in [("composer", "Message"), ("send", "Send")] {
        assert_eq!(
            node(&tree, key)
                .unwrap()
                .get("name")
                .and_then(Value::as_str),
            Some(expected)
        );
    }
    assert!(!tree.to_string().contains("deferred"));
}

#[test]
fn failed_general_read_blocks_save_until_retry_then_ja_commits_once_with_untouched_keys() {
    let invalid = json!({"language":42, "internal":"private-corruption"});
    let mut app = Preferences::new(invalid.clone(), false);
    app.watch_writes();
    let tree = app.ui.accessibility_json();
    assert!(has_state(node(&tree, "general-save").unwrap(), "disabled"));
    assert!(node(&tree, "general-language").is_none());
    assert!(
        node(&tree, "general-locale")
            .unwrap()
            .to_string()
            .contains("Using system default")
    );
    assert!(!tree.to_string().contains("private-corruption"));
    assert_eq!(app.stored(GeneralSettings::KEY), invalid);
    assert!(app.writes(GeneralSettings::KEY).is_empty());
    seed_preference(
        &app.db,
        GeneralSettings::KEY,
        &json!({"language":"en", "remoteSyncEnabled":true, "future":{"mode":"custom"}}),
    );
    press_control(&mut app.ui, "general-retry");
    until(&mut app.ui, |ui| {
        field_value(&ui.accessibility_json(), "general-language") == Some("en")
    });
    assert!(app.ui.find("general-load-error").is_none());
    replace_language(&mut app.ui, "ja");
    assert!(!has_state(
        node(&app.ui.accessibility_json(), "general-save").unwrap(),
        "disabled"
    ));
    app.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    save_general(&mut app.ui);
    assert!(has_state(
        node(&app.ui.accessibility_json(), "general-save").unwrap(),
        "disabled"
    ));
    app.ui.click("general-save");
    assert!(app.ui.find("general-saved").is_none());
    app.db.execute_batch("COMMIT").unwrap();
    wait_for_key(&mut app.ui, "general-saved");
    let writes = app.writes(GeneralSettings::KEY);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["language"], "ja");
    assert_eq!(writes[0]["remoteSyncEnabled"], true);
    assert_eq!(writes[0]["future"]["mode"], "custom");
    assert_eq!(app.general().language, "ja");
}

#[test]
fn failed_general_caption_and_controls_reads_never_offer_writable_defaults() {
    let general = json!({"language":false});
    let captions = json!({"fontSize":"private-invalid-size"});
    let controls = json!([]);
    let mut app = Preferences::new(general.clone(), true);
    let tree = app.ui.accessibility_json();
    assert!(node(&tree, "general-retry").is_some());
    assert!(has_state(node(&tree, "general-save").unwrap(), "disabled"));
    // Corrupt the editor rows only after the shell has read its launch settings.
    seed_preference(&app.db, CaptionsSettings::KEY, &captions);
    seed_preference(&app.db, ControlStripSettings::KEY, &controls);
    press_control(&mut app.ui, "settings-route-stage-captions");
    wait_for_key(&mut app.ui, "caption-retry");
    let tree = app.ui.accessibility_json();
    assert!(!tree.to_string().contains("private-invalid-size"));
    assert!(has_state(node(&tree, "caption-save").unwrap(), "disabled"));
    app.ui.click("settings-back");
    press_control(&mut app.ui, "settings-route-stage-controls");
    wait_for_key(&mut app.ui, "strip-retry");
    assert!(app.ui.find("strip-save").is_none());
    for (key, value) in [
        (GeneralSettings::KEY, general),
        (CaptionsSettings::KEY, captions),
        (ControlStripSettings::KEY, controls),
    ] {
        assert_eq!(app.stored(key), value);
    }
}

#[test]
fn stored_locale_requests_resolve_script_and_region_without_claiming_translations() {
    let mut app = Preferences::new(json!({"language":"ja", "disableTransitions":true}), true);
    let tree = app.ui.accessibility_json();
    assert!(has_state(
        node(&tree, "general-reduce-motion").unwrap(),
        "checked"
    ));
    assert!(app.ui.reduced_motion());
    let general = node(&tree, "general-preferences").unwrap();
    assert_eq!(
        role_count(general, "combobox") + role_count(general, "option"),
        0
    );
    assert!(general.to_string().contains("Language code"));
    assert!(general.to_string().contains("Save general"));
    let handle = app.ui.state.runtime_handle().unwrap();
    for (raw, expected) in [
        ("ja", "ja"),
        ("en", "en"),
        ("en-US", "en-US"),
        ("zh-Hans", "zh-Hans"),
        ("zh-CN", "zh-CN"),
        ("ko", "ko"),
        (" ZH-hANT-tw ", "zh-Hant-TW"),
        ("es-419", "es-419"),
        ("en-1234", "en"),
        ("de-DE-1996", "de-DE"),
        ("en-US-u-hc-h12", "en-US"),
        ("en-x-private", "en"),
        ("", "system default"),
        ("  ", "system default"),
        ("en_US", ""),
        ("not--a-tag", ""),
        ("ja-", ""),
        ("-en", ""),
        ("1n", ""),
        ("en-12", ""),
        ("en-US-u", ""),
        ("en-x", ""),
    ] {
        if raw != "ja" {
            app.workers
                .block_on(handle.update::<GeneralSettings>(move |s| s.language = raw.into()))
                .unwrap();
        }
        until(&mut app.ui, |ui| {
            field_value(&ui.accessibility_json(), "general-language") == Some(raw)
        });
        let tree = app.ui.accessibility_json();
        let summary = node(&tree, "general-locale")
            .unwrap()
            .get("name")
            .and_then(Value::as_str)
            .unwrap();
        if expected.is_empty() {
            assert_eq!(
                summary,
                "Unrecognized language code. Using system default. Interface: English only."
            );
        } else {
            assert_eq!(
                summary,
                format!("Requested: {expected}. Interface: English only.")
            );
        }
        assert_eq!(app.general().language, raw);
        assert!(has_state(node(&tree, "general-save").unwrap(), "disabled"));
    }
    for wrong_type in [Json::Null, json!(42), json!(true)] {
        let invalid = json!({"language":wrong_type});
        seed_preference(&app.db, GeneralSettings::KEY, &invalid);
        app.ui.update(|s, _| s.refresh());
        wait_for_key(&mut app.ui, "general-load-error");
        assert!(has_state(
            node(&app.ui.accessibility_json(), "general-save").unwrap(),
            "disabled"
        ));
        assert_eq!(app.stored(GeneralSettings::KEY), invalid);
        seed_preference(&app.db, GeneralSettings::KEY, &json!({"language":"ja"}));
        press_control(&mut app.ui, "general-retry");
        until(&mut app.ui, |ui| ui.find("general-load-error").is_none());
        assert_eq!(
            field_value(&app.ui.accessibility_json(), "general-language"),
            Some("ja")
        );
    }
}

#[test]
fn failed_reload_keeps_the_unsaved_code_but_blocks_it_until_clean_siblings_rebase() {
    let mut app = Preferences::new(json!({"language":"en", "disableTransitions":true}), false);
    replace_language(&mut app.ui, "fr");
    let malformed = json!({"language":false, "disableTransitions":"private-bad-data"});
    seed_preference(&app.db, GeneralSettings::KEY, &malformed);
    app.ui.update(|s, _| s.refresh());
    wait_for_key(&mut app.ui, "general-load-error");
    let tree = app.ui.accessibility_json();
    assert!(has_state(node(&tree, "general-save").unwrap(), "disabled"));
    assert!(
        node(&tree, "general-locale")
            .unwrap()
            .to_string()
            .contains("Requested: en.")
    );
    assert!(!tree.to_string().contains("private-bad-data"));
    assert_eq!(app.stored(GeneralSettings::KEY), malformed);
    seed_preference(
        &app.db,
        GeneralSettings::KEY,
        &json!({"language":"ja", "disableTransitions":false}),
    );
    press_control(&mut app.ui, "general-retry");
    until(&mut app.ui, |ui| ui.find("general-load-error").is_none());
    let tree = app.ui.accessibility_json();
    assert!(
        node(&tree, "general-locale")
            .unwrap()
            .to_string()
            .contains("Requested: ja.")
    );
    assert_eq!(field_value(&tree, "general-language"), Some("fr"));
    assert!(!has_state(
        node(&tree, "general-reduce-motion").unwrap(),
        "checked"
    ));
    save_general(&mut app.ui);
    wait_for_key(&mut app.ui, "general-saved");
    let saved = app.general();
    assert_eq!(saved.language, "fr");
    assert!(!saved.disable_transitions);
}

#[cfg(target_os = "linux")]
fn isolated_login(paths: anima_runtime::ProfilePaths) -> anima_runtime::Runtime {
    use std::os::unix::fs::DirBuilderExt;
    let root = paths.data.parent().unwrap();
    let config = root.join("login-config");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(config.join("autostart"))
        .unwrap();
    let login = anima_runtime::login::LoginRegistration::isolated(root, &config);
    anima_runtime::Runtime::open_with_login(paths, login).unwrap()
}

#[cfg(target_os = "linux")]
fn wait_for_registration(ui: &mut Runtime<State>, enabled: bool) {
    until(ui, |ui| {
        node(&ui.accessibility_json(), "general-login").is_some_and(|control| {
            control.get("role").and_then(Value::as_str) == Some("switch")
                && !has_state(control, "disabled")
                && has_state(control, "checked") == enabled
        })
    });
}

#[cfg(target_os = "linux")]
#[test]
fn launch_at_login_survives_a_motion_save_and_reopen_without_rewriting_legacy_preferences() {
    let mut expected = json!({
        "language":"en", "disableTransitions":true, "usePageSpecificTransitions":true,
        "autostart":true, "websocketSecureEnabled":true, "remoteSyncEnabled":true,
        "extension":{"id":u64::MAX, "opaque":"private-login-extension"}
    });
    let mut app = Preferences::with_host(expected.clone(), true, (360., 540.), isolated_login);
    let paths = anima_runtime::ProfilePaths::preview(app._root.path()).unwrap();
    let entry = paths
        .data
        .parent()
        .unwrap()
        .join("login-config/autostart/anima-rune.desktop");
    app.watch_writes();
    wait_for_registration(&mut app.ui, false);
    let tree = app.ui.accessibility_json();
    assert!(has_state(
        node(&tree, "general-reduce-motion").unwrap(),
        "checked"
    ));
    for hidden in [
        "websocket",
        "remoteSyncEnabled",
        "private-login-extension",
        "page-specific",
    ] {
        assert!(!tree.to_string().contains(hidden));
    }
    press_control(&mut app.ui, "general-reduce-motion");
    search(&mut app.ui, "autostart");
    assert_eq!(results(&app.ui), ["settings-search-result-sys-login"]);
    app.ui.key(Key::Enter.into());
    until(&mut app.ui, |ui| {
        ui.presented_focus_key() == Some("general-login")
    });
    let elements = app.ui.elements();
    let [_, top, _, height] = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("settings-scroll") && !el.exiting)
        .unwrap()
        .rect;
    let control = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("general-login") && !el.exiting)
        .unwrap();
    assert!(
        control.rect[1] >= top - 0.5 && control.rect[1] + control.rect[3] <= top + height + 0.5
    );
    assert!(control.visible[2] >= 48. && control.visible[3] >= 47.5);
    assert!(results(&app.ui).is_empty());
    assert!(
        !entry.try_exists().unwrap(),
        "neither legacy true nor search is consent"
    );
    assert!(app.writes(GeneralSettings::KEY).is_empty());
    app.ui.key(Key::Enter.into());
    wait_for_registration(&mut app.ui, true);
    let registration = std::fs::read_to_string(&entry).unwrap();
    assert!(registration.contains("--profile"));
    assert_eq!(app.stored(GeneralSettings::KEY), expected);
    assert!(app.writes(GeneralSettings::KEY).is_empty());
    save_general(&mut app.ui);
    wait_for_key(&mut app.ui, "general-saved");
    expected["disableTransitions"] = json!(false);
    assert_eq!(app.writes(GeneralSettings::KEY), [expected.clone()]);
    assert_eq!(app.stored(GeneralSettings::KEY), expected);
    assert_eq!(std::fs::read_to_string(&entry).unwrap(), registration);

    let ownership = profile_lock(&paths);
    drop(app.db);
    app.ui.request_quit(rune::QuitReason::User);
    await_profile_release(&mut app.ui, ownership);
    drop(app.ui);
    let reopened = app
        .workers
        .block_on(async { isolated_login(paths.clone()) });
    let mut ui = test_app_with_runtime("settings", SIZE, reopened)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    wait_for_registration(&mut ui, true);
    let tree = ui.accessibility_json();
    assert!(!has_state(
        node(&tree, "general-reduce-motion").unwrap(),
        "checked"
    ));
    assert!(has_state(node(&tree, "general-save").unwrap(), "disabled"));
    press_control(&mut ui, "general-login");
    wait_for_registration(&mut ui, false);
    assert!(!entry.try_exists().unwrap());
    let stored = app
        .workers
        .block_on(
            ui.state
                .runtime_handle()
                .unwrap()
                .settings::<GeneralSettings>(),
        )
        .unwrap();
    assert!(
        stored.autostart
            && stored.use_page_specific_transitions
            && stored.websocket_secure_enabled
            && stored.remote_sync_enabled
    );
    assert!(!stored.disable_transitions);
}

#[cfg(target_os = "linux")]
#[test]
fn login_conflict_after_inspection_never_overwrites_another_entry_and_retry_only_checks() {
    use std::os::unix::fs::PermissionsExt;
    let mut app = Preferences::with_host(json!({"autostart":false}), false, SIZE, isolated_login);
    wait_for_registration(&mut app.ui, false);
    let paths = anima_runtime::ProfilePaths::preview(app._root.path()).unwrap();
    let entry = paths
        .data
        .parent()
        .unwrap()
        .join("login-config/autostart/anima-rune.desktop");
    let foreign = "[Desktop Entry]\nType=Application\nExec=private-other-launch\n";
    std::fs::write(&entry, foreign).unwrap();
    std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o600)).unwrap();
    press_control(&mut app.ui, "general-login");
    wait_for_key(&mut app.ui, "general-login-change-error");
    let tree = app.ui.accessibility_json();
    assert!(node(&tree, "general-login").is_none());
    assert!(
        node(&tree, "general-login-status")
            .unwrap()
            .to_string()
            .contains("modified login entry")
    );
    assert!(!tree.to_string().contains("private-other-launch"));
    assert!(
        !tree
            .to_string()
            .contains(paths.data.parent().unwrap().to_str().unwrap())
    );
    assert_eq!(std::fs::read_to_string(&entry).unwrap(), foreign);
    std::fs::remove_file(&entry).unwrap();
    press_control(&mut app.ui, "general-login-retry");
    wait_for_registration(&mut app.ui, false);
    assert!(!entry.try_exists().unwrap());
    assert!(app.ui.find("general-login-change-error").is_none());
    press_control(&mut app.ui, "general-login");
    wait_for_registration(&mut app.ui, true);
    assert!(entry.is_file());
    assert_eq!(app.stored(GeneralSettings::KEY), json!({"autostart":false}));
    std::fs::remove_file(&entry).unwrap();
    press_control(&mut app.ui, "settings-route-area-about");
    press_control(&mut app.ui, "settings-back");
    wait_for_registration(&mut app.ui, false);
    assert!(!entry.try_exists().unwrap());
}

#[test]
fn motion_only_save_does_not_validate_or_rewrite_an_untouched_legacy_locale() {
    let mut original = json!({
        "language":"en_US", "disableTransitions":true, "usePageSpecificTransitions":true,
        "autostart":true, "websocketSecureEnabled":false, "remoteSyncEnabled":true,
        "extra":{"secret":"unrendered-value"}
    });
    let mut app = Preferences::new(original.clone(), true);
    until(&mut app.ui, |ui| {
        node(&ui.accessibility_json(), "general-login-status")
            .is_some_and(|status| status.to_string().contains("unavailable"))
    });
    let tree = app.ui.accessibility_json();
    assert!(
        node(&tree, "general-login").is_none(),
        "legacy autostart grants no desktop access"
    );
    let general = node(&tree, "general-preferences").unwrap();
    assert_eq!(role_count(general, "switch"), 1);
    for hidden in ["websocket", "remoteSyncEnabled", "unrendered-value"] {
        assert!(!general.to_string().contains(hidden));
    }
    press_control(&mut app.ui, "general-reduce-motion");
    save_general(&mut app.ui);
    wait_for_key(&mut app.ui, "general-saved");
    original["disableTransitions"] = json!(false);
    assert_eq!(app.stored(GeneralSettings::KEY), original);
    assert_eq!(
        field_value(&app.ui.accessibility_json(), "general-language"),
        Some("en_US")
    );
}

#[test]
fn invalid_language_and_pasted_line_breaks_do_not_write_then_blank_restores_system_default() {
    let mut app = Preferences::new(json!({"language":"en"}), true);
    app.watch_writes();
    for raw in ["not a locale!", "en-12", "e\nn", "de\n"] {
        replace_language(&mut app.ui, "");
        app.ui.paste(raw);
        app.ui.frame(DT);
        assert_eq!(
            field_value(&app.ui.accessibility_json(), "general-language"),
            Some(raw)
        );
        save_general(&mut app.ui);
        let tree = app.ui.accessibility_json();
        let error = node(&tree, "general-error").unwrap();
        assert!(error.to_string().contains("en or zh-Hant"));
        assert!(node(&tree, "general-saved").is_none());
        assert_eq!(app.general().language, "en");
        assert!(app.writes(GeneralSettings::KEY).is_empty());
    }
    replace_language(&mut app.ui, "");
    assert!(app.ui.find("general-error").is_none());
    save_general(&mut app.ui);
    wait_for_key(&mut app.ui, "general-saved");
    assert_eq!(app.general().language, "");
    assert!(
        node(&app.ui.accessibility_json(), "general-locale")
            .unwrap()
            .to_string()
            .contains("system default")
    );
}

#[test]
fn quit_during_rejected_general_write_reopens_the_exact_draft_for_retry_or_discard() {
    let mut app = Preferences::new(json!({"language":"en"}), true);
    app.reject_general();
    replace_language(&mut app.ui, "de");
    app.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    save_general(&mut app.ui);
    press_control(&mut app.ui, "settings-route-area-about");
    assert_eq!(app.ui.state.screen, Screen::About);
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    assert!(app.ui.state.runtime_handle().is_some());
    app.db.execute_batch("COMMIT").unwrap();
    wait_for_key(&mut app.ui, "general-error");
    assert_eq!(app.ui.state.screen, Screen::Settings);
    let tree = app.ui.accessibility_json();
    assert_eq!(field_value(&tree, "general-language"), Some("de"));
    assert!(!has_state(node(&tree, "general-save").unwrap(), "disabled"));
    assert!(!tree.to_string().contains("private-write-detail"));
    press_control(&mut app.ui, "general-discard");
    let tree = app.ui.accessibility_json();
    assert!(node(&tree, "general-error").is_none());
    assert_eq!(field_value(&tree, "general-language"), Some("en"));
    assert_eq!(app.general().language, "en");
    assert!(has_state(node(&tree, "general-save").unwrap(), "disabled"));
}

#[test]
fn quit_after_leaving_vision_recovers_the_rejected_submission_not_the_visible_editor() {
    let mut app = Preferences::new(json!({"language":"en"}), true);
    app.reject_general();
    let initial = json!({"activeAdvanced":{"temperature":0.2}});
    seed_preference(&app.db, VisionSettings::KEY, &initial);
    press_control(&mut app.ui, "settings-route-vision");
    wait_for_key(&mut app.ui, "vision-temperature");
    replace_field(&mut app.ui, "vision-temperature", "0.7");
    app.db
        .execute_batch(
            "CREATE TRIGGER reject_vision BEFORE UPDATE ON settings WHEN NEW.key='settings/vision'
         BEGIN SELECT RAISE(ABORT, 'private-vision-detail'); END; BEGIN IMMEDIATE;",
        )
        .unwrap();
    press_control(&mut app.ui, "vision-save");
    press_control(&mut app.ui, "settings-back");
    replace_language(&mut app.ui, "de");
    save_general(&mut app.ui);
    press_control(&mut app.ui, "settings-route-stage-captions");
    assert!(app.ui.find("vision-temperature").is_none());
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    assert!(app.ui.state.runtime_handle().is_some());
    app.db.execute_batch("COMMIT").unwrap();
    wait_for_key(&mut app.ui, "general-error");
    let tree = app.ui.accessibility_json();
    assert_eq!(field_value(&tree, "general-language"), Some("de"));
    assert!(!tree.to_string().contains("private-write-detail"));
    assert_eq!(app.stored(GeneralSettings::KEY)["language"], "en");
    app.ui.request_quit(rune::QuitReason::User);
    wait_for_key(&mut app.ui, "vision-save-error");
    let tree = app.ui.accessibility_json();
    assert_eq!(field_value(&tree, "vision-temperature"), Some("0.7"));
    assert!(!tree.to_string().contains("private-vision-detail"));
    assert_eq!(app.stored(VisionSettings::KEY), initial);
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    assert!(app.ui.find("vision-save-error").is_some());
    app.db.execute_batch("DROP TRIGGER reject_vision").unwrap();
    press_control(&mut app.ui, "vision-save");
    wait_for_key(&mut app.ui, "vision-saved");
    assert_eq!(
        app.stored(VisionSettings::KEY)["activeAdvanced"]["temperature"],
        0.7
    );
}

#[test]
fn held_back_blurs_the_chat_timeout_without_discarding_the_draft_or_leaving_settings() {
    let mut app = Preferences::new(json!({}), false);
    let route = "settings-route-chat-preferences";
    let field = "chat-stream-idle-timeout-ms";
    press_control(&mut app.ui, route);
    wait_for_key(&mut app.ui, field);
    replace_field(&mut app.ui, field, "120000");
    let focused = |tree: &Value| {
        has_state(
            node(node(tree, field).unwrap(), "input").unwrap(),
            "focused",
        )
    };
    assert!(focused(&app.ui.accessibility_json()));
    app.ui.key(Key::BrowserBack.into());
    app.ui.frame(DT);
    assert!(!focused(&app.ui.accessibility_json()));
    app.ui.repeat_key(Key::BrowserBack.into());
    app.ui.frame(DT);
    assert_eq!(
        field_value(&app.ui.accessibility_json(), field),
        Some("120000")
    );
    app.ui.key(Key::BrowserBack.into());
    app.ui.frame(DT);
    app.ui.repeat_key(Key::BrowserBack.into());
    app.ui.frame(DT);
    assert_eq!(app.ui.state.screen, Screen::Settings);
    assert_eq!(app.ui.presented_focus_key(), Some(route));
}

#[test]
fn quit_drains_chat_after_back_and_restores_its_rejected_timeout_after_general() {
    let mut app = Preferences::new(json!({"language":"en"}), true);
    let field = "chat-stream-idle-timeout-ms";
    let initial = json!({"streamIdleTimeoutMs":600000});
    seed_preference(&app.db, ChatSettings::KEY, &initial);
    app.reject_general();
    press_control(&mut app.ui, "settings-route-chat-preferences");
    wait_for_key(&mut app.ui, field);
    replace_field(&mut app.ui, field, "120000");
    app.db
        .execute_batch(
            "CREATE TRIGGER reject_chat BEFORE UPDATE ON settings WHEN NEW.key='settings/chat'
         BEGIN SELECT RAISE(ABORT, 'private-chat-detail'); END; BEGIN IMMEDIATE;",
        )
        .unwrap();
    press_control(&mut app.ui, "chat-save");
    press_control(&mut app.ui, "settings-back");
    replace_language(&mut app.ui, "de");
    save_general(&mut app.ui);
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    assert!(app.ui.state.runtime_handle().is_some());
    app.db.execute_batch("COMMIT").unwrap();
    wait_for_key(&mut app.ui, "general-error");
    assert_eq!(
        field_value(&app.ui.accessibility_json(), "general-language"),
        Some("de")
    );
    assert_eq!(app.stored(GeneralSettings::KEY)["language"], "en");
    app.ui.request_quit(rune::QuitReason::User);
    wait_for_key(&mut app.ui, "chat-save-error");
    let tree = app.ui.accessibility_json();
    assert_eq!(field_value(&tree, field), Some("120000"));
    assert!(!tree.to_string().contains("private-chat-detail"));
    assert_eq!(app.stored(ChatSettings::KEY), initial);
    press_control(&mut app.ui, "settings-back");
    app.ui.request_quit(rune::QuitReason::User);
    wait_for_key(&mut app.ui, "chat-save-error");
    assert_eq!(
        field_value(&app.ui.accessibility_json(), field),
        Some("120000")
    );
    app.db.execute_batch("DROP TRIGGER reject_chat").unwrap();
    press_control(&mut app.ui, "chat-save");
    wait_for_key(&mut app.ui, "chat-saved");
    assert_eq!(app.stored(ChatSettings::KEY)["streamIdleTimeoutMs"], 120000);
    app.ui.request_quit(rune::QuitReason::User);
    until(&mut app.ui, |ui| ui.state.runtime_handle().is_none());
}

#[test]
fn quit_reveals_both_interrupted_preferences_once_when_both_writes_fail() {
    let mut app = Preferences::new(json!({"language":"en"}), false);
    app.reject_general();
    replace_language(&mut app.ui, "fr");
    app.db.execute_batch(
        "CREATE TRIGGER reject_appearance BEFORE UPDATE ON settings WHEN NEW.key='settings/theme'
         BEGIN SELECT RAISE(ABORT, 'private-theme-detail'); END; BEGIN IMMEDIATE;",
    ).unwrap();
    save_general(&mut app.ui);
    press_control(&mut app.ui, "settings-route-area-appearance");
    app.ui.click("appearance-dark");
    app.ui.click("appearance-save");
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    app.db.execute_batch("COMMIT").unwrap();
    wait_for_key(&mut app.ui, "general-error");
    assert_eq!(
        field_value(&app.ui.accessibility_json(), "general-language"),
        Some("fr")
    );
    app.ui.request_quit(rune::QuitReason::User);
    wait_for_key(&mut app.ui, "appearance-error");
    let tree = app.ui.accessibility_json();
    assert!(has_state(
        node(&tree, "appearance-dark").unwrap(),
        "checked"
    ));
    assert!(!tree.to_string().contains("private-theme-detail"));
    assert_eq!(app.stored(ThemeSettings::KEY)["dark"], false);
    app.ui.request_quit(rune::QuitReason::User);
    until(&mut app.ui, |ui| ui.state.runtime_handle().is_none());
}

#[test]
fn hidden_general_failure_cannot_steal_a_later_interrupted_appearance_save() {
    let mut app = Preferences::new(json!({"language":"en"}), false);
    app.reject_general();
    replace_language(&mut app.ui, "fr");
    app.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    save_general(&mut app.ui);
    press_control(&mut app.ui, "settings-route-stage-captions");
    assert!(app.ui.find("general-preferences").is_none());
    app.db.execute_batch("COMMIT").unwrap();
    wait_for_key(&mut app.ui, "app-notice");
    let tree = app.ui.accessibility_json();
    assert!(
        node(&tree, "app-notice")
            .unwrap()
            .to_string()
            .contains("Open Settings to retry")
    );
    assert!(!tree.to_string().contains("private-write-detail"));
    app.ui.click("settings-back");
    wait_for_key(&mut app.ui, "general-error");
    assert!(app.ui.find("app-notice").is_none());
    assert_eq!(
        field_value(&app.ui.accessibility_json(), "general-language"),
        Some("fr")
    );
    press_control(&mut app.ui, "settings-route-area-appearance");
    app.ui.click("appearance-dark");
    app.db.execute_batch(
        "CREATE TRIGGER reject_appearance BEFORE UPDATE ON settings WHEN NEW.key='settings/theme'
         BEGIN SELECT RAISE(ABORT, 'private-theme-detail'); END; BEGIN IMMEDIATE;",
    ).unwrap();
    app.ui.click("appearance-save");
    app.ui.request_quit(rune::QuitReason::User);
    app.ui.frame(DT);
    app.db.execute_batch("COMMIT").unwrap();
    wait_for_key(&mut app.ui, "appearance-error");
    assert_eq!(app.ui.state.screen, Screen::Appearance);
    assert!(has_state(
        node(&app.ui.accessibility_json(), "appearance-dark").unwrap(),
        "checked"
    ));
    assert_eq!(app.stored(ThemeSettings::KEY)["dark"], false);
    assert_eq!(app.general().language, "en");
}

fn edit_caption_size(app: &mut Preferences) {
    seed_preference(
        &app.db,
        CaptionsSettings::KEY,
        &json!({"fontSize":100, "opacity":20}),
    );
    press_control(&mut app.ui, "settings-route-stage-captions");
    wait_for_key(&mut app.ui, "caption-font");
    assert_eq!(
        field_value(&app.ui.accessibility_json(), "caption-font"),
        Some("100")
    );
    app.ui.update(|_, tx| {
        tx.scroll_into_view("caption-font");
        tx.focus("caption-font", true);
    });
    app.ui.frame(DT);
    app.ui.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        },
    });
    app.ui.paste("150");
    app.ui.frame(DT);
    assert_eq!(
        field_value(&app.ui.accessibility_json(), "caption-font"),
        Some("150")
    );
}

fn refresh_caption_sibling(app: &mut Preferences) {
    let handle = app.ui.state.runtime_handle().unwrap();
    let fresh = app
        .workers
        .block_on(handle.update::<CaptionsSettings>(|s| s.opacity = 65.))
        .unwrap();
    assert_eq!(fresh.font_size, 100.);
    // The untouched opacity proves the observer actually applied this reload.
    until(&mut app.ui, |ui| {
        field_value(&ui.accessibility_json(), "caption-opacity") == Some("65")
    });
    assert_eq!(
        field_value(&app.ui.accessibility_json(), "caption-font"),
        Some("150")
    );
}

#[test]
fn dirty_caption_size_survives_a_reload_and_double_save_commits_once_during_invalidation() {
    use std::sync::mpsc;
    let mut app = Preferences::new(json!({}), false);
    edit_caption_size(&mut app);
    refresh_caption_sibling(&mut app);
    app.watch_writes();
    // A real peer edit holds the serialized writer. Its commit publishes the
    // invalidation while the UI's size patch waits behind it.
    let handle = app.ui.state.runtime_handle().unwrap();
    let (entered, waiting) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let peer = app.workers.spawn(async move {
        handle
            .update::<CaptionsSettings>(move |s| {
                s.opacity = 73.;
                entered.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(5)).unwrap();
            })
            .await
            .unwrap()
    });
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    press_control(&mut app.ui, "caption-save");
    app.ui.click("caption-save");
    app.ui.frame(DT);
    assert!(has_state(
        node(&app.ui.accessibility_json(), "caption-save").unwrap(),
        "disabled"
    ));
    assert!(app.ui.find("caption-saved").is_none());
    release.send(()).unwrap();
    assert_eq!(app.workers.block_on(peer).unwrap().font_size, 100.);
    wait_for_key(&mut app.ui, "caption-saved");
    let tree = app.ui.accessibility_json();
    assert!(has_state(node(&tree, "caption-save").unwrap(), "disabled"));
    assert_eq!(field_value(&tree, "caption-font"), Some("150"));
    assert_eq!(field_value(&tree, "caption-opacity"), Some("73"));
    let writes = app.writes(CaptionsSettings::KEY);
    assert_eq!(writes.len(), 2, "one peer update and one save");
    assert_eq!(writes[0]["fontSize"].as_f64(), Some(100.));
    assert_eq!(writes[1]["fontSize"].as_f64(), Some(150.));
    assert_eq!(writes[1]["opacity"].as_f64(), Some(73.));
}

#[test]
fn rejected_caption_size_stays_red_and_retries_150_after_a_saved_100_invalidation() {
    let mut app = Preferences::new(json!({}), true);
    edit_caption_size(&mut app);
    app.db
        .execute_batch(
            "CREATE TRIGGER reject_size BEFORE UPDATE ON settings
         WHEN NEW.key='settings/captions' AND json_extract(NEW.value, '$.fontSize')=150
         BEGIN SELECT RAISE(ABORT, 'private-size-diagnostic'); END;",
        )
        .unwrap();
    let error_color = anima_app::theme::Theme::new(
        &ThemeSettings {
            dark: true,
            ..Default::default()
        },
        true,
    )
    .danger;
    for attempt in 0..2 {
        app.db.execute_batch("BEGIN IMMEDIATE").unwrap();
        press_control(&mut app.ui, "caption-save");
        assert!(app.ui.find("caption-error").is_none());
        assert!(has_state(
            node(&app.ui.accessibility_json(), "caption-save").unwrap(),
            "disabled"
        ));
        app.db.execute_batch("COMMIT").unwrap();
        wait_for_key(&mut app.ui, "caption-error");
        let tree = app.ui.accessibility_json();
        let error = node(&tree, "caption-error").unwrap();
        assert_eq!(error.get("role").and_then(Value::as_str), Some("alert"));
        assert!(error.to_string().contains("Could not save captions"));
        assert!(!tree.to_string().contains("private-size-diagnostic"));
        assert!(node(&tree, "caption-saved").is_none());
        assert_eq!(
            app.ui
                .elements()
                .iter()
                .find(|e| e.key.as_deref() == Some("caption-error"))
                .unwrap()
                .text_color,
            Some(error_color)
        );
        assert_eq!(field_value(&tree, "caption-font"), Some("150"));
        assert_eq!(
            app.stored(CaptionsSettings::KEY)["fontSize"].as_f64(),
            Some(100.)
        );
        if attempt == 0 {
            refresh_caption_sibling(&mut app);
        }
    }
    app.db.execute_batch("DROP TRIGGER reject_size").unwrap();
    press_control(&mut app.ui, "caption-save");
    wait_for_key(&mut app.ui, "caption-saved");
    assert!(app.ui.find("caption-error").is_none());
    let stored = app.stored(CaptionsSettings::KEY);
    assert_eq!(stored["fontSize"].as_f64(), Some(150.));
    assert_eq!(stored["opacity"].as_f64(), Some(65.));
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
