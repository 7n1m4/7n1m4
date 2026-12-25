// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State};
use rune::rune_json::Value;
use rune::{Env, Runtime};

const SIZE: (f32, f32) = (920.0, 1400.0);
const DT: f64 = 1.0 / 60.0;

const PINNED_NOTICES: [(&str, &str); 9] = [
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

fn license_keys(tree: &Value, keys: &mut Vec<String>) {
    if let Some(key) = tree.get("key").and_then(Value::as_str) {
        if let Some(file) = key.strip_prefix("about-license-") {
            keys.push(file.to_owned());
        }
    }
    if let Some(children) = tree.get("children").and_then(Value::as_array) {
        for child in children {
            license_keys(child, keys);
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

fn open_license(rt: &mut Runtime<State>, file: &str) {
    let key = format!("about-license-{file}");
    let scroll_key = key.clone();
    rt.update(move |_, tx| tx.scroll_into_view(scroll_key));
    rt.frame(DT);
    rt.click(&key);
    rt.frame(DT);
}

#[test]
fn about_notices_lists_pinned_license_inventory_in_order() {
    let rt = about_notices();
    let tree = rt.accessibility_json().to_string();
    let mut ordered = Vec::new();
    license_keys(&rt.accessibility_json(), &mut ordered);
    let expected: Vec<String> = PINNED_NOTICES
        .iter()
        .map(|(file, _)| (*file).to_owned())
        .collect();
    assert_eq!(
        ordered, expected,
        "notice rows must appear in the pinned reading order"
    );
    for (file, covers) in PINNED_NOTICES {
        assert!(
            tree.contains(covers),
            "missing coverage text for {file}: {covers}"
        );
    }
    for (file, component) in [("MPL-2.0.txt", "dbus"), ("Apache-2.0.txt", "a2ui_core")] {
        let key = format!("about-license-{file}");
        let notices = rt.accessibility_json();
        let row = node(&notices, &key).expect("license row");
        assert!(
            row.to_string().contains(component),
            "{component} belongs to {file}"
        );
    }
    for fact in [
        "docs/design-live2d-legal-gate.md",
        "Every user of a build that embeds the Spine Runtimes must hold their own Spine Editor license",
        "No character model is bundled. Character assets are user-supplied",
        "Cubism Core is not bundled. Live2D requires a user-supplied Core",
    ] {
        assert!(
            tree.contains(fact),
            "missing distribution notice fact: {fact}"
        );
    }
    assert!(
        rt.accessibility_json().to_string().contains("MIT.txt"),
        "the MIT notice row must be listed"
    );
}

#[test]
fn about_notice_selection_opens_verbatim_mit_and_gpl_texts_then_returns() {
    let mut rt = about_notices();
    open_license(&mut rt, "MIT.txt");
    // Quote-bearing clauses are asserted on the node's raw text; the
    // serialized accessibility JSON escapes double quotes.
    let mit_text = node(&rt.accessibility_json(), "about-license-text")
        .and_then(|node| node.get("name").and_then(Value::as_str))
        .unwrap_or("")
        .to_owned();
    assert!(
        !mit_text.is_empty(),
        "notice detail must render its license body"
    );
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

    open_license(&mut rt, "GPL-3.0-or-later.txt");
    let tree = rt.accessibility_json().to_string();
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

    rt.update(|_, tx| tx.scroll_into_view("about-distribution"));
    rt.frame(DT);
    rt.click("about-distribution");
    rt.frame(DT);
    let tree = rt.accessibility_json().to_string();
    assert_eq!(rt.state.screen, Screen::About);
    assert!(
        tree.contains("JSZip"),
        "distribution notice set must name JSZip"
    );
    assert!(node(&rt.accessibility_json(), "about-notice-text").is_some());

    rt.click("settings-back");
    rt.frame(DT);
    assert_eq!(rt.state.screen, Screen::About);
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
    // Every notice body is compiled into the binary, so selection cannot leave
    // the view waiting on an asset load or leak a late navigation after leaving.
    open_license(&mut rt, "BSD-3-Clause.txt");
    assert!(node(&rt.accessibility_json(), "about-license-text").is_some());
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Redistribution and use in source and binary forms")
    );
    rt.click("settings-back");
    rt.frame(DT);
    rt.click("settings-back");
    rt.frame(DT);
    assert!(
        node(&rt.accessibility_json(), "about-license-text").is_none(),
        "no license body remains mounted after Back"
    );
    assert!(
        node(&rt.accessibility_json(), "about-notices").is_some(),
        "Back from notices restores the About overview"
    );
}
