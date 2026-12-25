// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use rune::rune_json::Value;
use rune::{Env, Runtime};
use std::time::{Duration, Instant};

fn keyed<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| keyed(child, key))
}

#[test]
fn cue_parser_every_utf16_boundary_preserves_markers_and_surrogates() {
    let input = "雪😀<|ACTOR:hero_1|><|ACT:emotion=\"happy\",motion=wave|><|DELAY:50|><|STICKER:spark|>café";
    for split in 0..=input.len() {
        if !input.is_char_boundary(split) {
            continue;
        }
        let mut parser = anima_runtime::events::CueParser::default();
        let mut cues = parser.feed(&input[..split], false);
        cues.extend(parser.feed(&input[split..], true));
        let tags: Vec<_> = cues
            .iter()
            .map(|cue| (cue.actor_id.as_str(), cue.tag.as_str()))
            .collect();
        assert_eq!(
            tags,
            [("hero_1", "happy"), ("hero_1", "wave")],
            "split {split}"
        );
        let display = anima_runtime::display::strip_markers(input);
        assert_eq!(display.as_ref(), "雪😀café", "split {split}");
        // Astral characters legitimately encode as surrogate PAIRS; the
        // invariant is that no unit is left unpaired.
        let units: Vec<u16> = display.encode_utf16().collect();
        let mut index = 0;
        while index < units.len() {
            if (0xd800..=0xdbff).contains(&units[index]) {
                assert!(
                    units
                        .get(index + 1)
                        .is_some_and(|low| (0xdc00..=0xdfff).contains(low)),
                    "lone high surrogate at {index}, split {split}"
                );
                index += 2;
            } else {
                assert!(
                    !(0xdc00..=0xdfff).contains(&units[index]),
                    "lone low surrogate at {index}, split {split}"
                );
                index += 1;
            }
        }
    }
}

#[test]
fn opening_profile_status_is_a_leaf_label_without_hidden_children() {
    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    let previous = anima_runtime::Runtime::open(paths).unwrap();
    let mut ui = anima_app::preview_app(directory.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready((450.0, 600.0), Env::new(false, 1.));
    ui.frame(0.);
    let tree = ui.accessibility_json();
    let node = keyed(&tree, "opening-profile").expect("opening status is exposed");
    assert_eq!(
        node.get("name").and_then(Value::as_str),
        Some("Opening your local profile…")
    );
    assert_ne!(node.get("role").and_then(Value::as_str), Some("alert"));
    assert!(!node.to_string().contains("Inner secret"));
    let children = node
        .get("children")
        .and_then(Value::as_array)
        .map(|children| children.len())
        .unwrap_or(0);
    assert!(children <= 1, "status exposes only its own label");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(1. / 60.);
        if keyed(&ui.accessibility_json(), "retry-profile").is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "profile contention did not surface"
        );
        std::thread::yield_now();
    }
    let settled = ui.accessibility_json();
    assert!(
        keyed(&settled, "opening-profile").is_none(),
        "opening status is replaced once contention is known"
    );
    assert_eq!(
        keyed(&settled, "retry-profile").and_then(|node| node.get("name").and_then(Value::as_str)),
        Some("Retry")
    );
    let exe = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    exe.block_on(previous.shutdown()).unwrap();
}

#[test]
fn selecting_a_model_clears_picker_only_when_a_ready_frame_is_present() {
    let mut runtime: Runtime<anima_app::State> = anima_app::test_app("stage", (450.0, 600.0))
        .headless_runtime((450.0, 600.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    let before = runtime.accessibility_json();
    assert!(keyed(&before, "stage-model-frame").is_none());
    runtime.click("stage-choose-model");
    runtime
        .resolve_file_dialog(Some(std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/flutter/test/fixtures/AvatarSample_A.vrm"
        ))))
        .unwrap();
    for _ in 0..200 {
        runtime.frame(1.0 / 60.0);
        let tree = runtime.accessibility_json();
        if keyed(&tree, "stage-model-frame").is_some()
            || keyed(&tree, "stage-model-error").is_some()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let after = runtime.accessibility_json();
    assert!(
        keyed(&after, "stage-model-frame").is_some(),
        "ready frame required: {after}"
    );
    assert!(keyed(&after, "stage-choose-model").is_none());
}
