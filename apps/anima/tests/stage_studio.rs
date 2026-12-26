// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{Screen, State, test_app};
use anima_core::settings::{AudioDeviceSettings, CaptionLayoutMode, CaptionsSettings};
use rune::rune_json::Value;
use rune::{BackGestureEvent, ElementInfo, Env, Key, KeyEvent, Runtime};

fn until(ui: &mut Runtime<State>, ready: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(0.0);
        if ready(ui) {
            ui.settle_all();
            ui.frame(0.0);
            return;
        }
        assert!(
            Instant::now() < deadline,
            "studio did not settle: {}",
            ui.accessibility_json()
        );
        std::thread::yield_now();
    }
}

fn element<'a>(elements: &'a [ElementInfo], key: &str) -> &'a ElementInfo {
    elements
        .iter()
        .find(|item| !item.exiting && item.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn selected(tree: &Value, key: &str) -> bool {
    node(tree, key)
        .and_then(|item| item.get("states"))
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("selected")))
}

fn field<'a>(tree: &'a Value, key: &str) -> Option<&'a str> {
    node(node(tree, key)?, "input")?.get("value")?.as_str()
}

fn scroll_click(ui: &mut Runtime<State>, key: &str) {
    ui.update(|_, tx| tx.scroll_into_view(key));
    ui.frame(0.0);
    ui.click(key);
}

#[test]
fn voice_profile_back_blurs_the_field_then_discards_only_the_unsaved_edit() {
    let size = (390., 844.);
    let mut ui = test_app("voice-profiles", size).headless_runtime(size, Env::new(true, 1.));
    until(&mut ui, |ui| ui.find("voice-profile-preview").is_some());
    ui.update(|_, tx| {
        tx.scroll_into_view("voice-profile-tilde");
        tx.focus("voice-profile-tilde", true);
    });
    ui.frame(0.);
    ui.key(KeyEvent::from(Key::End));
    ui.key(KeyEvent::from(Key::Text("s".into())));
    ui.frame(0.);
    assert_eq!(
        field(&ui.accessibility_json(), "voice-profile-tilde"),
        Some("meows")
    );
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    ui.frame(0.);
    assert_eq!(
        field(&ui.accessibility_json(), "voice-profile-tilde"),
        Some("meows")
    );
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    until(&mut ui, |ui| ui.find("voice-profile-edit-cafe").is_some());
    assert_eq!(ui.state.screen, Screen::Voice);
    assert!(ui.find("voice-profile-save").is_none());
    scroll_click(&mut ui, "voice-profile-edit-cafe");
    until(&mut ui, |ui| ui.find("voice-profile-preview").is_some());
    assert_eq!(
        field(&ui.accessibility_json(), "voice-profile-tilde"),
        Some("meow")
    );
    ui.click("voice-back");
    until(&mut ui, |ui| ui.find("voice-profile-edit-cafe").is_some());
    ui.click("voice-back");
    assert_eq!(ui.state.screen, Screen::Stage);
}

#[test]
fn returning_to_voice_reloads_the_saved_profile_without_restoring_mic_consent() {
    let size = (450., 600.);
    let mut ui = test_app("voice-profiles", size).headless_runtime(size, Env::new(true, 1.));
    until(&mut ui, |ui| ui.find("voice-profile-preview").is_some());
    ui.click("voice-back");
    scroll_click(&mut ui, "voice-tab-listening");
    scroll_click(&mut ui, "voice-listen");
    assert!(ui.find("voice-mic-consent").is_some());
    ui.set_live_visible(false);
    let handle = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor.block_on(async {
        let profiles = handle.voice_profiles().await.unwrap();
        let cafe = profiles
            .profiles
            .into_iter()
            .find(|p| p.id == "cafe")
            .unwrap();
        let mut edited = cafe.clone();
        edited.ust.tilde_replacement = Some("purr".into());
        handle.edit_voice_profile(cafe, edited).await.unwrap();
        // A speech-only invalidation cannot refresh the input device. Its value
        // distinguishes a real resume read from a delayed profile event.
        handle
            .update::<AudioDeviceSettings>(|audio| {
                audio.selected_input_device = "Studio USB".into();
            })
            .await
            .unwrap();
    });
    ui.set_live_visible(true);
    until(&mut ui, |ui| {
        field(&ui.accessibility_json(), "voice-input") == Some("Studio USB")
    });
    for key in [
        "voice-mic-consent",
        "voice-mic-opening",
        "voice-mic-capturing",
    ] {
        assert!(ui.find(key).is_none(), "resumed {key}");
    }
    scroll_click(&mut ui, "voice-tab-profiles");
    until(&mut ui, |ui| ui.find("voice-profile-edit-cafe").is_some());
    scroll_click(&mut ui, "voice-profile-edit-cafe");
    until(&mut ui, |ui| {
        field(&ui.accessibility_json(), "voice-profile-tilde") == Some("purr")
    });
}

fn sentence_count(elements: &[ElementInfo], sentence: &str) -> usize {
    elements
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.text.as_deref())
        .map(|text| text.matches(sentence).count())
        .sum()
}

#[test]
fn saving_caption_layout_redocks_the_same_unicode_reply_and_hides_the_inactive_sentence() {
    let size = (450., 600.);
    let mut ui = test_app("caption-stage", size).headless_runtime(size, Env::new(true, 1.));
    until(&mut ui, |ui| {
        ui.find("stage-model-frame").is_some()
            && ui.find("stage-caption-toggle").is_some()
            && ui.find("stage-caption-1").is_some()
    });
    let elements = ui.elements();
    let [left, top, width, height] = element(&elements, "stage-backdrop").rect;
    let [dock_x, _, dock_w, _] = element(&elements, "stage-controls").rect;
    let [x, y, w, h] = element(&elements, "stage-captions").rect;
    let free_center = (dock_x + dock_w + left + width) / 2.;
    assert!(x >= dock_x + dock_w && (x + w / 2. - free_center).abs() < 8.);
    assert!(y >= top && y + h < top + height / 2.);
    let speaker = element(&elements, "stage-caption-speaker");
    let first = element(&elements, "stage-caption-active");
    let second = element(&elements, "stage-caption-1");
    assert_eq!(speaker.text.as_deref(), Some("Neko"));
    assert_eq!(first.text.as_deref(), Some("Hello, café."));
    assert_eq!(second.text.as_deref(), Some("Good night!"));
    // Include unkeyed and combined text nodes, not just the expected spans.
    assert_eq!(sentence_count(&elements, "Hello, café."), 1);
    assert_eq!(sentence_count(&elements, "Good night!"), 1);
    assert!(!first.text_cut && !second.text_cut);
    let active = first.text_style.as_ref().unwrap();
    assert_eq!((active.size, active.weight), (24., 700.));
    assert_eq!(second.text_style.as_ref().unwrap().weight, 500.);
    assert_ne!(first.text_color, second.text_color);

    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let saved = || {
        executor
            .block_on(h.saved_settings::<CaptionsSettings>())
            .unwrap()
            .unwrap()
    };
    let before = saved();
    ui.click("stage-more");
    scroll_click(&mut ui, "stage-edit-captions");
    until(&mut ui, |ui| ui.find("caption-layout-single").is_some());
    let tree = ui.accessibility_json();
    assert!(selected(&tree, "caption-layout-multi"));
    assert!(selected(&tree, "caption-dock-top"));
    scroll_click(&mut ui, "caption-layout-single");
    scroll_click(&mut ui, "caption-dock-bottom");
    assert_eq!(saved(), before, "an unsaved draft changed the profile");
    scroll_click(&mut ui, "caption-save");
    until(&mut ui, |ui| ui.find("caption-saved").is_some());
    assert_eq!(
        saved(),
        CaptionsSettings {
            layout_mode: CaptionLayoutMode::Single,
            docking: "bottom".into(),
            ..before
        }
    );

    ui.click("settings-back");
    until(&mut ui, |ui| {
        ui.find("stage-caption-active").is_some() && ui.find("stage-caption-1").is_none()
    });
    assert_eq!(ui.state.screen, Screen::Stage);
    let elements = ui.elements();
    let first = element(&elements, "stage-caption-active");
    assert_eq!(first.text.as_deref(), Some("Hello, café."));
    assert!(first.rect[1] > top + height / 2. && first.visible[3] > 0.);
    assert_eq!(sentence_count(&elements, "Hello, café."), 1);
    assert_eq!(sentence_count(&elements, "Good night!"), 0);
}

#[test]
fn placing_cat_for_sixty_seconds_from_the_stage_shelf_paints_the_selected_image() {
    let size = (920., 800.);
    let mut ui = test_app("stickers", size).headless_runtime(size, Env::new(true, 1.));
    ui.set_wall_time(std::time::UNIX_EPOCH);
    until(&mut ui, |ui| ui.find("sticker-place-cat").is_some());
    ui.click("settings-back");
    until(&mut ui, |ui| ui.find("stage-model-frame").is_some());
    assert!(ui.find("sticker-placement-1").is_none());
    ui.click("stage-more");
    scroll_click(&mut ui, "stage-stickers");
    until(&mut ui, |ui| ui.find("sticker-place-cat").is_some());
    scroll_click(&mut ui, "sticker-duration-60");
    assert!(selected(&ui.accessibility_json(), "sticker-duration-60"));
    scroll_click(&mut ui, "sticker-place-cat");
    until(&mut ui, |ui| {
        ui.find("stage-model-frame").is_some() && ui.find("sticker-image-1").is_some()
    });
    assert_eq!(ui.state.screen, Screen::Stage);
    let elements = ui.elements();
    let [left, top, width, height] = element(&elements, "stage-backdrop").rect;
    let [x, y, w, h] = element(&elements, "sticker-placement-1").rect;
    let (cx, cy) = ui.find("sticker-image-1").unwrap();
    assert!(cx > x && cx < x + w && cy > y && cy < y + h);
    assert!(cx > left && cx < left + width && cy > top && cy < top + height);

    // Sample the composed backdrop, not the source PNG or an isolated image node.
    let pixels = ui.capture_subtree_pixels("stage-backdrop").unwrap();
    pixels
        .with_rgba(|pw, ph, bytes| {
            assert_eq!((pw, ph), (width as u32, height as u32));
            let x = (cx - left) as u32;
            let y = (cy - top) as u32;
            let orange_at = |x: u32| {
                let i = ((y * pw + x) * 4) as usize;
                bytes[i..i + 4]
                    .iter()
                    .zip([250, 115, 45, 255])
                    .all(|(&actual, expected)| actual.abs_diff(expected) <= 3)
            };
            assert!(orange_at(x), "Cat is not painted at its placement center");
            assert!(!orange_at((x + pw / 2) % pw), "Cat filled the background");
        })
        .expect("the painted stage has CPU-readable pixels");

    // Advance Rune's clock, not the executor. Expiry removes the instance only.
    ui.advance_wall_time(Duration::from_secs(59));
    ui.frame(0.);
    assert!(ui.find("sticker-image-1").is_some());
    ui.advance_wall_time(Duration::from_secs(1));
    ui.frame(0.);
    assert!(ui.find("sticker-placement-1").is_none());
    ui.click("stage-more");
    scroll_click(&mut ui, "stage-stickers");
    until(&mut ui, |ui| ui.find("sticker-place-cat").is_some());
    assert!(ui.find("stickers-clear").is_none());
}
