// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_core::cards::parse_card_json;
use anima_core::settings::{ControlStripDockedEdge, ControlStripSettings};
use anima_runtime::scenes::SceneLibrary;
use anima_runtime::{ProfilePaths, Runtime as AppRuntime};
use rune::rune_json::Value;
use rune::{Env, Runtime};
use std::time::{Duration, Instant};

const DT: f64 = 1.0 / 60.0;

fn executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn open(paths: &ProfilePaths) -> AppRuntime {
    let runtime = executor().block_on(async { AppRuntime::open(paths.clone()).unwrap() });
    executor().block_on(async { runtime.handle().skip_onboarding().await.unwrap() });
    runtime
}

fn keyed<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| keyed(child, key))
}

fn settle(rt: &mut Runtime<anima_app::State>, done: impl Fn(&Runtime<anima_app::State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        rt.frame(DT);
        if done(rt) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "local UI operation did not settle"
        );
        std::thread::yield_now();
    }
}

#[test]
fn tint_scenes_accept_rrggbb_and_aarrggbb_and_reject_malformed_hex() {
    let temp = tempfile::tempdir().unwrap();
    let mut library = SceneLibrary::open(temp.path()).unwrap();
    let before = library.entries().len();

    assert!(
        library.add_tint("#zzzzzzzz").is_err(),
        "non-hex 8 digits must not become a tint"
    );
    assert!(library.add_tint("not-a-color").is_err());
    assert!(library.add_tint("#12345").is_err());
    assert!(library.add_tint("zzz").is_err());
    assert_eq!(
        library.entries().len(),
        before,
        "rejected tint must leave the library untouched"
    );

    let opaque = library.add_tint("#00ff00").unwrap();
    assert_eq!(
        opaque.tint,
        Some(0xff00_ff00),
        "six-digit tint gains an opaque alpha"
    );
    assert_eq!(opaque.image_path, None);
    let translucent = library.add_tint("#7f0000ff").unwrap();
    assert_eq!(
        translucent.tint,
        Some(0x7f00_00ff),
        "eight-digit tint preserves its alpha"
    );
}

#[test]
fn image_scenes_require_a_real_local_file_and_keep_absolute_paths() {
    let temp = tempfile::tempdir().unwrap();
    let support = temp.path().join("support");
    std::fs::create_dir_all(&support).unwrap();
    let mut library = SceneLibrary::open(&support).unwrap();

    assert!(
        library
            .add_image(&support.join("does-not-exist.png"))
            .is_err()
    );
    assert!(
        library
            .add_image(std::path::Path::new("https://example.com/bg.png"))
            .is_err()
    );
    assert!(
        library
            .add_image(std::path::Path::new("http://example.com/bg.png"))
            .is_err()
    );

    let image = support.join("bg.png");
    std::fs::write(&image, [1u8, 2, 3]).unwrap();
    let added = library.add_image(&image).unwrap();
    assert_eq!(
        added.image_path.as_deref(),
        Some(image.canonicalize().unwrap().to_str().unwrap())
    );
    assert_eq!(added.tint, None);
    assert_eq!(added.label, "bg.png");
    // Image scenes carry no tint; tint scenes carry no path; repeated calls are independent.
    let tint = library.add_tint("#ff0000").unwrap();
    assert_eq!(tint.tint, Some(0xffff_0000));
    assert_eq!(tint.image_path, None);
    assert_eq!(library.active_id(), None);
}

#[test]
fn control_strip_defaults_toggle_dock_edges_and_toggle_collapsed_independently() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(&paths);
    let handle = runtime.handle();
    executor().block_on(async {
        let defaults = handle.settings::<ControlStripSettings>().await.unwrap();
        assert_eq!(defaults.docked_edge, ControlStripDockedEdge::Right);
        assert!(!defaults.collapsed);
        assert_eq!(defaults.enabled_buttons.get("stage"), Some(&true));
        assert_eq!(defaults.enabled_buttons.get("caption"), Some(&true));
        assert_eq!(defaults.enabled_buttons.get("chat"), None);
        let ids: Vec<&str> = defaults.buttons.iter().map(|b| b.id.as_str()).collect();
        assert!(
            ids.contains(&"stage") && ids.contains(&"stage-atmosphere") && ids.contains(&"caption")
        );

        let collapsed = handle
            .update::<ControlStripSettings>(|strip| strip.collapsed = true)
            .await
            .unwrap();
        assert!(collapsed.collapsed);
        assert_eq!(collapsed.enabled_buttons.get("stage"), Some(&true));
        let expanded = handle
            .update::<ControlStripSettings>(|strip| strip.collapsed = false)
            .await
            .unwrap();
        assert!(!expanded.collapsed);
        let edge = handle
            .update::<ControlStripSettings>(|strip| {
                strip.docked_edge = ControlStripDockedEdge::Bottom
            })
            .await
            .unwrap();
        assert_eq!(edge.docked_edge, ControlStripDockedEdge::Bottom);
        assert_eq!(edge.enabled_buttons.get("caption"), Some(&true));
    });
    executor().block_on(runtime.shutdown()).unwrap();
}

#[test]
fn collapsed_strip_shows_only_expand_and_expanding_commits_the_settings() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(&paths);
    let handle = runtime.handle();
    executor()
        .block_on(handle.update::<ControlStripSettings>(|strip| strip.collapsed = true))
        .unwrap();
    let mut rt = anima_app::test_app_with_runtime("stage", (450.0, 600.0), runtime)
        .headless_runtime_with_on_ready((450.0, 600.0), Env::new(true, 1.0));
    settle(&mut rt, |rt| {
        keyed(&rt.accessibility_json(), "stage-expand").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(keyed(&tree, "stage-expand").is_some());
    assert!(
        keyed(&tree, "stage-chat").is_none(),
        "collapsed strip hides its buttons"
    );
    assert!(keyed(&tree, "stage-mic").is_none());

    rt.click("stage-expand");
    settle(&mut rt, |rt| {
        keyed(&rt.accessibility_json(), "stage-chat").is_some()
    });
    let expanded_tree = rt.accessibility_json();
    assert!(keyed(&expanded_tree, "stage-expand").is_none());
    let saved = executor()
        .block_on(handle.settings::<ControlStripSettings>())
        .unwrap();
    assert!(!saved.collapsed);
}

#[test]
fn sticker_extension_keeps_placement_fields_and_unknown_keys_verbatim() {
    let document = serde_json::json!({
        "name": "Mira",
        "extensions": {"airi": {"stickers": {
            "stk-9": {
                "id": "stk-9",
                "label": "Wave",
                "description": "Waving sticker",
                "emotions": ["happy"],
                "createdAt": 1700000000000.0,
                "x": -12.5,
                "rotation": -270.25,
                "scale": 1e6,
                "expiresAt": 1893456000000.0
            },
            "stk-10": {
                "id": "stk-10",
                "label": "Pinned",
                "description": "Never expires",
                "emotions": [],
                "createdAt": 1.0,
                "dataUrl": "data:image/png;base64,AA=="
            }
        }}}
    });
    let card = parse_card_json(&serde_json::to_vec(&document).unwrap()).unwrap();
    let stickers = card.airi_extension().unwrap().stickers.as_ref().unwrap();
    let pinned = &stickers["stk-10"];
    assert_eq!(pinned.label, "Pinned");
    assert_eq!(
        pinned.data_url.as_deref(),
        Some("data:image/png;base64,AA==")
    );
    assert_eq!(
        pinned.extra.get("expiresAt"),
        None,
        "absent expiry stays absent"
    );
    let timed = &stickers["stk-9"];
    assert_eq!(timed.emotions, ["happy"]);
    assert_eq!(
        timed.extra.get("x").and_then(serde_json::Value::as_f64),
        Some(-12.5)
    );
    assert_eq!(
        timed
            .extra
            .get("rotation")
            .and_then(serde_json::Value::as_f64),
        Some(-270.25)
    );
    assert_eq!(
        timed.extra.get("scale").and_then(serde_json::Value::as_f64),
        Some(1e6)
    );
    assert_eq!(
        timed
            .extra
            .get("expiresAt")
            .and_then(serde_json::Value::as_f64),
        Some(1_893_456_000_000.0)
    );
    // Round-tripping the card must not drop or clamp the stored geometry.
    let round_trip = parse_card_json(&serde_json::to_vec(&card).unwrap()).unwrap();
    assert_eq!(
        round_trip
            .airi_extension()
            .unwrap()
            .stickers
            .as_ref()
            .unwrap(),
        stickers
    );
}
