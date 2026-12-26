// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State};
use rune::rune_json::Value;
use rune::{BackGestureEvent, Env, Key, KeyEvent, Runtime};

const SIZE: (f32, f32) = (800.0, 1400.0);
const DT: f64 = 1.0 / 60.0;

const PINNED_NOTICES: [(&str, &str); 9] = [
    ("MIT.txt", "Anima source code and MIT-licensed components"),
    ("BSD-3-Clause.txt", "retained notices for the Flutter SDK"),
    (
        "Apache-2.0.txt",
        "Apache-2.0 components, including a2ui_core",
    ),
    (
        "MPL-2.0.txt",
        "MPL-2.0 components, including the dbus package",
    ),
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
];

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

fn open_license(rt: &mut Runtime<State>, file: &str) {
    let key = format!("about-license-{file}");
    reveal(rt, &key);
    rt.click(&key);
    rt.frame(DT);
    assert_eq!(name(&rt.accessibility_json(), "settings-title"), file);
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
fn about_notices_lists_pinned_license_inventory_in_order() {
    let mut rt = about_notices();
    let tree = rt.accessibility_json();
    assert_eq!(name(&tree, "settings-title"), "Third-party notices");
    assert_eq!(
        description(&tree, "about-distribution"),
        "THIRD_PARTY_NOTICES.md"
    );
    assert!(name(&tree, "about-sources").contains("LICENSES/"));
    // These are all actions, not just rows with an expected key prefix. There
    // is no free-form path to trim, interpolate or follow outside the bundle.
    let mut actions = Vec::new();
    document_actions(&tree, &mut actions);
    assert_eq!(
        &actions[..2],
        ["Distribution notice set", "Live2D release policy"]
    );
    assert_eq!(&actions[2..], PINNED_NOTICES.map(|(file, _)| file));
    for (file, covers) in PINNED_NOTICES {
        let key = format!("about-license-{file}");
        assert_eq!(name(&tree, &key), file);
        assert!(
            description(&tree, &key).contains(covers),
            "missing coverage for {file}: {covers}"
        );
    }
    let spine = name(&tree, "about-spine");
    assert!(spine.contains("Every user of a build that embeds the Spine Runtimes must hold their own Spine Editor license"));
    assert!(spine.contains("Redistribution must include the copyright notice and full agreement"));
    let models = name(&tree, "about-models");
    assert!(models.contains("No character model is bundled. Character assets are user-supplied"));
    assert!(models.contains("responsible for the license of every asset you load"));
    let policy = name(&tree, "about-cubism");
    assert!(policy.contains("Cubism Core is not bundled. Live2D requires a user-supplied Core"));
    assert!(policy.contains("legal review before release"));
    assert!(policy.contains("Live2D and Cubism notices are not shipped"));
    assert_eq!(
        description(&tree, "about-live2d"),
        "docs/design-live2d-legal-gate.md"
    );
    rt.click("about-live2d");
    let tree = rt.accessibility_json();
    assert_eq!(
        name(&tree, "about-source"),
        "docs/design-live2d-legal-gate.md"
    );
    assert!(
        name(&tree, "about-notice-text").contains("user's consent does not substitute for it.")
    );
    select_document(
        &mut rt,
        "about-notice-text",
        include_str!("../../../docs/design-live2d-legal-gate.md"),
    );
    rt.click("settings-back");
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("about-live2d"));
    assert!(rt.selected_text().is_none());
    assert!(node(&rt.accessibility_json(), "about-notice-text").is_none());
}

#[test]
fn about_notice_selection_opens_verbatim_mit_and_gpl_texts_then_returns() {
    let mut rt = about_notices();
    let tree = rt.accessibility_json();
    assert_eq!(
        description(&tree, "about-distribution"),
        "THIRD_PARTY_NOTICES.md"
    );
    assert!(name(&tree, "about-sources").contains("LICENSES/"));
    assert!(description(&tree, "about-license-MIT.txt").contains("Anima source code"));
    open_license(&mut rt, "MIT.txt");
    let tree = rt.accessibility_json();
    assert_eq!(name(&tree, "about-source"), "LICENSES/MIT.txt");
    assert!(name(&tree, "about-coverage").contains("Anima source code"));
    let mit_text = name(&tree, "about-license-text");
    assert_eq!(mit_text, include_str!("../../../LICENSES/MIT.txt"));
    select_document(&mut rt, "about-license-text", mit_text);
    for clause in [
        "MIT License",
        "Copyright (c) 2024-PRESENT Neko Ayaka",
        "Permission is hereby granted, free of charge",
        "copies or substantial portions of the Software.",
        "THE SOFTWARE IS PROVIDED \"AS IS\"",
    ] {
        assert!(mit_text.contains(clause), "MIT text must contain: {clause}");
    }
    rt.click("settings-back");
    rt.frame(DT);
    assert!(
        node(&rt.accessibility_json(), "about-license-MIT.txt").is_some(),
        "Back must restore the MIT notice row"
    );
    assert!(node(&rt.accessibility_json(), "about-license-text").is_none());
    assert!(rt.selected_text().is_none());
    assert_eq!(rt.presented_focus_key(), Some("about-license-MIT.txt"));

    open_license(&mut rt, "GPL-3.0-or-later.txt");
    let detail = rt.accessibility_json();
    assert!(name(&detail, "about-coverage").contains("JSZip"));
    let tree = name(&detail, "about-license-text");
    assert!(tree == include_str!("../../../LICENSES/GPL-3.0-or-later.txt"));
    assert!(
        tree.contains("GNU GENERAL PUBLIC LICENSE"),
        "GPL text must be shown verbatim"
    );
    assert!(
        tree.contains("Version 3, 29 June 2007"),
        "GPL text must include its version line"
    );
    rt.click("settings-back");
    rt.frame(DT);
    assert!(
        node(
            &rt.accessibility_json(),
            "about-license-GPL-3.0-or-later.txt"
        )
        .is_some(),
        "Back restores the GPL notice row"
    );

    assert_eq!(
        rt.presented_focus_key(),
        Some("about-license-GPL-3.0-or-later.txt")
    );
    let tree = rt.accessibility_json();
    assert_eq!(name(&tree, "settings-title"), "Third-party notices");
    assert!(node(&tree, "about-license-text").is_none());
    reveal(&mut rt, "about-distribution");
    rt.click("about-distribution");
    rt.frame(DT);
    let tree = rt.accessibility_json();
    assert_eq!(rt.state.screen, Screen::About);
    assert_eq!(name(&tree, "about-source"), "THIRD_PARTY_NOTICES.md");
    let text = name(&tree, "about-notice-text");
    assert!(
        text.contains("JSZip"),
        "distribution notice set must name JSZip"
    );
    assert!(text.contains(
        "The [MIT License](LICENSES/MIT.txt) covers Anima's own code and documentation."
    ));
    assert!(text == include_str!("../../../THIRD_PARTY_NOTICES.md"));
    select_document(&mut rt, "about-notice-text", text);

    rt.click("settings-back");
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::About);
    assert_eq!(rt.presented_focus_key(), Some("about-distribution"));
    assert!(rt.selected_text().is_none());
    assert!(
        node(&rt.accessibility_json(), "about-distribution").is_some(),
        "Back from distribution restores the notices row"
    );
    assert!(
        node(
            &rt.accessibility_json(),
            "about-license-GPL-3.0-or-later.txt"
        )
        .is_some(),
        "Back from distribution restores the notices list"
    );
    assert!(
        node(&rt.accessibility_json(), "about-notice-text").is_none(),
        "distribution detail must clear after Back"
    );

    rt.click("settings-back");
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::About);
    assert!(
        node(&rt.accessibility_json(), "about-notices").is_some(),
        "Back from notices restores the About overview"
    );
    assert!(
        node(&rt.accessibility_json(), "about-notice-text").is_none(),
        "distribution detail must stay cleared on About"
    );
    assert!(
        node(&rt.accessibility_json(), "about-distribution").is_none(),
        "leaving notices must clear the notices list"
    );
}

#[test]
fn about_notices_are_loaded_synchronously_without_a_pending_asset_request() {
    let mut rt = about_notices();
    // A committed Back can leave immediately without a later asset callback
    // re-opening BSD over the list, the overview or a different selection.
    reveal(&mut rt, "about-license-BSD-3-Clause.txt");
    rt.click("about-license-BSD-3-Clause.txt");
    let bsd = include_str!("../../../LICENSES/BSD-3-Clause.txt");
    assert_eq!(name(&rt.accessibility_json(), "about-license-text"), bsd);
    select_document(&mut rt, "about-license-text", bsd);
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert_eq!(
        rt.presented_focus_key(),
        Some("about-license-BSD-3-Clause.txt")
    );
    assert!(rt.selected_text().is_none());
    assert!(node(&rt.accessibility_json(), "about-license-text").is_none());
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(DT);
    assert_eq!(rt.presented_focus_key(), Some("about-notices"));
    let tree = rt.accessibility_json();
    assert!(node(&tree, "about-distribution").is_none());
    assert!(node(&tree, "about-license-text").is_none());
    rt.click("about-notices");
    assert!(node(&rt.accessibility_json(), "about-license-text").is_none());
    open_license(&mut rt, "Apache-2.0.txt");
    let tree = rt.accessibility_json();
    assert_eq!(name(&tree, "about-source"), "LICENSES/Apache-2.0.txt");
    assert!(name(&tree, "about-license-text") == include_str!("../../../LICENSES/Apache-2.0.txt"));
    assert!(rt.selected_text().is_none());
    assert!(rt.take_url_requests().is_empty());
}

#[test]
fn narrow_about_keeps_the_policy_and_long_license_names_readable() {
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
        (
            "about-live2d",
            "Live2D release policy",
            "docs/design-live2d-legal-gate.md",
        ),
        (
            "about-license-Spine-Runtimes-License-Agreement-2025-04-05.txt",
            "Spine-Runtimes-License-Agreement-2025-04-05.txt",
            "LICENSES/Spine-Runtimes-License-Agreement-2025-04-05.txt",
        ),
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
