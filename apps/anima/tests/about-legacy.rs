// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State};
use rune::rune_json::Value;
use rune::{BackGestureEvent, Env, Key, KeyEvent, Runtime};

const SIZE: (f32, f32) = (800.0, 1400.0);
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

fn name<'a>(tree: &'a Value, key: &str) -> &'a str {
    node(tree, key)
        .and_then(|n| n.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("missing text for {key}"))
}

fn description<'a>(tree: &'a Value, key: &str) -> &'a str {
    node(tree, key)
        .and_then(|n| n.get("description"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("missing description for {key}"))
}

fn document_actions<'a>(tree: &'a Value, actions: &mut Vec<&'a str>) {
    match tree.get("role").and_then(Value::as_str) {
        Some("button") if tree.get("key").and_then(Value::as_str) != Some("settings-back") => {
            actions.push(
                tree.get("name")
                    .and_then(Value::as_str)
                    .expect("named document"),
            );
        }
        Some("text-input" | "multiline-text-input" | "search-input" | "link") => {
            panic!("the catalog should offer only its bundled documents, not a path or URL")
        }
        _ => {}
    }
    if let Some(children) = tree.get("children").and_then(Value::as_array) {
        for child in children {
            document_actions(child, actions);
        }
    }
}

fn about_notices() -> Runtime<State> {
    let mut rt = anima_app::test_app("settings", SIZE)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.click("settings-route-area-about");
    rt.click("about-notices");
    rt.frame(DT);
    rt
}

fn reveal(rt: &mut Runtime<State>, key: &str) {
    rt.update(|_, tx| tx.scroll_into_view(key));
    rt.frame(DT);
}

fn select_document(rt: &mut Runtime<State>, key: &str, expected: &str) {
    rt.update(|_, tx| tx.select_all_text(key));
    rt.frame(DT);
    assert!(
        rt.selected_text().as_deref() == Some(expected),
        "{key} must select the full original text"
    );
    assert!(rt.take_url_requests().is_empty());
}

#[test]
fn about_notices_lists_bundled_documents_and_opens_the_inochi2d_notice() {
    let mut rt = about_notices();
    let tree = rt.accessibility_json();
    assert_eq!(name(&tree, "settings-title"), "Third-party notices");
    let mut actions = Vec::new();
    document_actions(&tree, &mut actions);
    assert_eq!(actions, ["Anima license", "Inochi2D"]);
    let models = name(&tree, "about-models");
    assert!(models.contains("No character model is bundled. Character assets are user-supplied"));
    assert!(models.contains("responsible for the license of every asset you load"));
    assert!(description(&tree, "about-license").contains("Anima source code"));
    reveal(&mut rt, "about-inochi2d");
    rt.click("about-inochi2d");
    let tree = rt.accessibility_json();
    assert_eq!(name(&tree, "about-source"), "BSD-2-Clause");
    assert!(name(&tree, "about-coverage").contains("BSD-2-Clause"));
    let notice = name(&tree, "about-license-text");
    assert!(notice.contains("Copyright (c) 2020-2026, Inochi2D Project / Kitsunebi Games"));
    assert!(notice.contains("Redistributions of source code must retain the above copyright notice"));
    assert!(notice.contains("THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS"));
    select_document(&mut rt, "about-license-text", notice);
    rt.click("settings-back");
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("about-inochi2d"));
    assert!(rt.selected_text().is_none());
    assert!(node(&rt.accessibility_json(), "about-license-text").is_none());
}

#[test]
fn about_notice_selection_opens_the_verbatim_mit_text_then_returns() {
    let mut rt = about_notices();
    reveal(&mut rt, "about-license");
    rt.click("about-license");
    let tree = rt.accessibility_json();
    assert_eq!(name(&tree, "about-source"), "LICENSE");
    assert!(name(&tree, "about-coverage").contains("Anima source code"));
    let mit_text = name(&tree, "about-license-text");
    assert_eq!(mit_text, include_str!("../../../LICENSE"));
    select_document(&mut rt, "about-license-text", mit_text);
    for clause in [
        "MIT License",
        "Permission is hereby granted, free of charge",
        "THE SOFTWARE IS PROVIDED \"AS IS\"",
    ] {
        assert!(mit_text.contains(clause), "MIT text must contain: {clause}");
    }
    rt.click("settings-back");
    rt.frame(DT);
    assert!(
        node(&rt.accessibility_json(), "about-license").is_some(),
        "Back must restore the license notice row"
    );
    assert!(node(&rt.accessibility_json(), "about-license-text").is_none());
    assert!(rt.selected_text().is_none());
    assert_eq!(rt.presented_focus_key(), Some("about-license"));
}

#[test]
fn about_notices_are_loaded_synchronously_without_a_pending_asset_request() {
    let mut rt = about_notices();
    reveal(&mut rt, "about-inochi2d");
    rt.click("about-inochi2d");
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("about-inochi2d"));
    assert!(rt.selected_text().is_none());
    assert!(node(&rt.accessibility_json(), "about-license-text").is_none());
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("about-notices"));
    let tree = rt.accessibility_json();
    assert!(node(&tree, "about-inochi2d").is_none());
    rt.click("about-notices");
    assert!(node(&rt.accessibility_json(), "about-license-text").is_none());
    reveal(&mut rt, "about-license");
    rt.click("about-license");
    let tree = rt.accessibility_json();
    assert_eq!(name(&tree, "about-source"), "LICENSE");
    assert!(rt.selected_text().is_none());
    assert!(rt.take_url_requests().is_empty());
}

#[test]
fn narrow_about_keeps_the_notice_names_readable() {
    let size = (360., 720.);
    let mut rt =
        anima_app::test_app("phone", size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
    rt.set_safe_area([32., 8., 20., 8.]);
    rt.frame(0.);
    rt.click("mobile-menu");
    reveal(&mut rt, "mobile-menu-about");
    rt.click("mobile-menu-about");
    reveal(&mut rt, "about-notices");
    rt.click("about-notices");
    let readable = |rt: &Runtime<State>, value: &str| {
        let line = rt
            .elements()
            .into_iter()
            .find(|el| !el.exiting && el.text.as_deref() == Some(value))
            .unwrap_or_else(|| panic!("missing displayed text: {value}"));
        let [w, h] = line.text_size.unwrap();
        assert!(
            !line.text_cut && w <= line.visible[2] + 1. && h <= line.visible[3] + 1.,
            "clipped: {value}"
        );
    };
    for (key, title, source) in [
        ("about-license", "Anima license", "LICENSE"),
        ("about-inochi2d", "Inochi2D", "BSD-2-Clause"),
    ] {
        reveal(&mut rt, key);
        rt.settle_all();
        readable(&rt, title);
        rt.click(key);
        rt.frame(DT);
        readable(&rt, title);
        readable(&rt, source);
        assert!(rt.back_gesture(BackGestureEvent::Committed));
        rt.frame(DT);
        assert_eq!(rt.presented_focus_key(), Some(key));
    }
}
