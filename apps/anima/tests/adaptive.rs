// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::CardsSettings;
use anima_runtime::{ProfilePaths, Runtime as Companion};
use rune::rune_json::Value;
use rune::{BackGestureEvent, BackSwipeEdge, ElementInfo, Env, Key, KeyEvent, Runtime, TouchPhase};
use std::time::{Duration, Instant};

const DT: f64 = 1.0 / 60.0;

fn app(scene: &str, size: (f32, f32)) -> Runtime<State> {
    let mut rt = test_app(scene, size).headless_runtime(size, Env::new(true, 1.0));
    rt.frame(0.0);
    rt
}

fn element(rt: &Runtime<State>, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key) && !el.exiting)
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

fn enabled(rt: &Runtime<State>, key: &str) -> bool {
    node(&rt.accessibility_json(), key).is_some_and(|button| {
        !button
            .get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("disabled")))
    })
}

fn draft(rt: &Runtime<State>) -> String {
    let tree = rt.accessibility_json();
    node(&tree, "composer")
        .and_then(|n| n.get("value"))
        .and_then(Value::as_str)
        .expect("visible composer value")
        .to_owned()
}

fn type_text(rt: &mut Runtime<State>, text: &str) {
    rt.click("composer");
    for ch in text.chars() {
        rt.key(KeyEvent::from(Key::Text(ch.to_string())));
    }
    rt.frame(DT);
}

fn press_return(rt: &mut Runtime<State>, key: &str) {
    let key = key.to_owned();
    rt.update(move |_, tx| {
        tx.scroll_into_view(key.clone());
        tx.focus(key, true);
    });
    rt.frame(DT);
    rt.key(Key::Enter.into());
    rt.frame(DT);
}

fn escape(rt: &mut Runtime<State>) {
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(DT);
}

fn swipe(rt: &mut Runtime<State>, key: &str, dx: f32, dy: f32, cancelled: bool) {
    let [x, y, w, _] = element(rt, key).rect;
    let (x, y) = (x + w * 0.4, y + 12.0);
    rt.touch(1, TouchPhase::Started, x, y, 1.0);
    rt.touch(1, TouchPhase::Moved, x + dx, y + dy, 1.05);
    rt.touch(
        1,
        if cancelled {
            TouchPhase::Cancelled
        } else {
            TouchPhase::Ended
        },
        x + dx,
        y + dy,
        1.1,
    );
    rt.frame(DT);
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 0.5, "{a} != {b}");
}

#[test]
fn composer_actions_fit_the_padded_phone_and_resized_tablet_without_overlap() {
    let check = |ui: &mut Runtime<State>, width: f32, bottom: f32| {
        ui.settle_all();
        ui.frame(0.0);
        let [pane_x, pane_y, pane_w, pane_h] = element(ui, "mobile-conversation").rect;
        close(pane_w, width);
        let panel = element(ui, "chat-composer");
        let [x, y, w, h] = panel.rect;
        let [pl, pt, pr, pb] = panel.inset;
        assert!(x >= pane_x - 0.5 && x + w <= pane_x + pane_w + 0.5);
        assert!(y >= pane_y - 0.5 && y + h <= (pane_y + pane_h).min(bottom) + 0.5);
        let targets = ["chat-add", "composer", "chat-mic", "send"].map(|key| {
            let button = element(ui, key);
            assert!(!button.flying);
            for (visible, raw) in button.visible.into_iter().zip(button.rect) {
                close(visible, raw);
            }
            (key, button.rect)
        });
        let [field_x, field_y, field_w, field_h] = element(ui, "chat-input").rect;
        let [mic_x, mic_y, mic_w, mic_h] = element(ui, "chat-mic").rect;
        assert!(mic_x >= field_x && mic_x + mic_w <= field_x + field_w + 0.5);
        assert!(mic_y >= field_y && mic_y + mic_h <= field_y + field_h + 0.5);
        assert!(ui.find("chat-send-key").is_none());
        for pair in targets.windows(2) {
            let (_, [x, _, w, _]) = pair[0];
            assert!(x + w <= pair[1].1[0], "phone actions must stay in one row");
        }
        for (i, (key, [left, top, width, height])) in targets.iter().copied().enumerate() {
            assert!(
                width >= 48.0 && height >= 48.0,
                "{key} lost its touch target"
            );
            assert!(
                left >= x + pl - 0.5 && left + width <= x + w - pr + 0.5,
                "{key} crosses the padded composer edges at {pane_w} points"
            );
            assert!(
                top >= y + pt - 0.5 && top + height <= y + h - pb + 0.5,
                "{key} crosses the padded composer height at {pane_w} points"
            );
            for &(other, [ox, oy, ow, oh]) in &targets[..i] {
                assert!(
                    left >= ox + ow || ox >= left + width || top >= oy + oh || oy >= top + height,
                    "{key} overlaps {other} at {pane_w} points"
                );
            }
        }
        ui.click("chat-add");
        ui.settle_all();
        ui.frame(0.);
        let [_, add_y, _, _] = element(ui, "chat-add").rect;
        let mut previous_bottom = 0.;
        for key in ["chat-add-image", "chat-suggest"] {
            let item = element(ui, key);
            for (visible, raw) in item.visible.into_iter().zip(item.rect) {
                close(visible, raw);
            }
            let [left, top, width, height] = item.rect;
            assert!(
                width >= 48. && height >= 48.,
                "{key} is not a full touch target"
            );
            assert!(left >= pane_x - 0.5 && left + width <= pane_x + pane_w + 0.5);
            assert!(top >= previous_bottom && top + height <= add_y + 0.5);
            previous_bottom = top + height;
        }
        escape(ui);
        assert!(ui.file_dialog().is_none());
    };
    let mut phone = app("phone", (390.0, 844.0));
    phone.set_keyboard_inset(300.0);
    phone.frame(DT);
    check(&mut phone, 390.0, 544.0);
    phone.set_viewport((320.0, 844.0), 1.0);
    phone.frame(DT);
    check(&mut phone, 320.0, 544.0);

    let mut tablet = app("tablet", (1024.0, 768.0));
    check(&mut tablet, 384.0, 768.0);
    swipe(&mut tablet, "mobile-chat-resize", 100.0, 0.0, false);
    check(&mut tablet, 320.0, 768.0);
}

#[test]
fn mobile_add_consumes_back_and_escape_without_blurring_or_losing_the_draft() {
    let mut rt = app("phone", (320.0, 844.0));
    rt.update(|s, _| s.screen = Screen::Chat);
    rt.set_safe_area([47.0, 9.0, 34.0, 7.0]);
    rt.set_keyboard_inset(300.0);
    rt.frame(DT);
    type_text(&mut rt, "Keep me here");
    let selection = element(&rt, "composer").edit_range;
    for exit in [Key::BrowserBack, Key::Escape] {
        rt.click("chat-add");
        rt.frame(DT);
        assert!(rt.find("chat-add-menu").is_some());
        rt.key(exit.into());
        rt.frame(DT);
        assert!(rt.find("chat-add-menu").is_none());
        assert!(element(&rt, "composer").focused);
        assert_eq!(rt.state.screen, Screen::Chat);
    }
    rt.click("chat-add");
    rt.settle_all();
    rt.frame(0.);
    let [x, y, w, h] = element(&rt, "chat-add-menu").rect;
    assert!(x >= 7.0 && x + w <= 311.5 && y >= 47.0 && y + h <= 544.5);
    assert!(rt.back_gesture(BackGestureEvent::Started {
        touch_y: 400.,
        edge: BackSwipeEdge::Left,
    }));
    assert!(rt.back_gesture(BackGestureEvent::Cancelled));
    rt.frame(DT);
    assert!(rt.find("chat-add-menu").is_some());
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert!(rt.find("chat-add-menu").is_none());
    assert_eq!(rt.state.screen, Screen::Chat);
    assert!(element(&rt, "composer").focused);
    assert_eq!(element(&rt, "composer").edit_range, selection);
    assert_eq!(draft(&rt), "Keep me here");
    assert!(rt.file_dialog().is_none());
    assert!(rt.find("chat-suggestions").is_none());
    assert!(rt.find("stop").is_none());
}

#[test]
fn phone_reserves_the_larger_of_keyboard_and_safe_area_not_their_sum() {
    let mut rt = app("phone", (390.0, 844.0));
    rt.set_safe_area([47.0, 9.0, 34.0, 7.0]);
    rt.set_keyboard_inset(300.0);
    rt.frame(DT);

    let [x, y, w, h] = element(&rt, "mobile-content").rect;
    close(x, 7.0);
    close(y, 47.0);
    close(w, 374.0);
    close(y + h, 544.0);
    let composer = element(&rt, "composer").rect;
    assert!(composer[1] + composer[3] <= 544.5);
    assert!(composer[3] > 0.0);

    rt.set_keyboard_inset(12.0);
    rt.frame(DT);
    let [_, y, _, h] = element(&rt, "mobile-content").rect;
    close(y + h, 810.0);
}

#[test]
fn responsive_reflow_at_768_keeps_the_same_draft_and_selection() {
    let mut rt = app("phone", (767.0, 900.0));
    type_text(&mut rt, "Unsent across rotation");
    let before = element(&rt, "composer").edit_range;
    let [stage_x, _, stage_w, _] = element(&rt, "mobile-stage").rect;
    let phone_chat = element(&rt, "mobile-conversation").rect;
    close(stage_x, phone_chat[0]);
    close(stage_w, phone_chat[2]);

    rt.set_viewport((768.0, 1024.0), 1.0);
    rt.frame(DT);
    let rail = element(&rt, "mobile-rail").rect;
    let stage = element(&rt, "mobile-stage").rect;
    let chat = element(&rt, "mobile-conversation").rect;
    close(rail[2], 56.0);
    assert!(stage[0] >= rail[0] + rail[2] - 0.5);
    assert!(stage[0] + stage[2] <= chat[0] + 0.5);
    assert!(stage[2] >= 240.0 && chat[2] >= 320.0);
    assert_eq!(draft(&rt), "Unsent across rotation");
    assert_eq!(element(&rt, "composer").edit_range, before);

    rt.set_viewport((390.0, 844.0), 1.0);
    rt.frame(DT);
    assert_eq!(draft(&rt), "Unsent across rotation");
    assert_eq!(element(&rt, "composer").edit_range, before);
    let avatar = element(&rt, "mobile-avatar").rect;
    close(avatar[2], 40.0);
    close(avatar[3], 40.0);
    let title = element(&rt, "mobile-title").rect;
    close(title[0] + title[2] * 0.5, 195.0);
}

#[test]
fn tablet_reflows_when_side_insets_leave_no_room_for_both_panes() {
    let mut rt = app("tablet", (768.0, 900.0));
    type_text(&mut rt, "Keep the same conversation");
    let selection = element(&rt, "composer").edit_range;
    rt.set_safe_area([0.0, 90.0, 0.0, 90.0]);
    rt.frame(DT);
    let stage = element(&rt, "mobile-stage").rect;
    let chat = element(&rt, "mobile-conversation").rect;
    close(stage[0], 90.0);
    close(stage[2], 588.0);
    close(chat[0], stage[0]);
    close(chat[2], stage[2]);
    rt.set_safe_area([0.0; 4]);
    rt.frame(DT);
    assert!(element(&rt, "mobile-stage").rect[2] >= 240.0);
    assert!(element(&rt, "mobile-conversation").rect[2] >= 320.0);
    assert_eq!(draft(&rt), "Keep the same conversation");
    assert_eq!(element(&rt, "composer").edit_range, selection);
}

#[test]
fn phone_settings_keep_editable_content_above_the_keyboard_and_inside_safe_edges() {
    let mut rt = app("phone", (390.0, 844.0));
    rt.set_safe_area([47.0, 9.0, 34.0, 7.0]);
    rt.set_keyboard_inset(300.0);
    rt.frame(DT);
    rt.click("mobile-menu");
    rt.update(|_, tx| tx.scroll_into_view("mobile-menu-settings"));
    rt.frame(DT);
    rt.click("mobile-menu-settings");
    rt.frame(DT);
    let [x, y, w, h] = element(&rt, "settings-page").rect;
    close(x, 7.0);
    close(y, 47.0);
    close(w, 374.0);
    close(y + h, 544.0);
    rt.update(|_, tx| tx.scroll_into_view("general-save"));
    rt.frame(DT);
    let [_, top, _, height] = element(&rt, "general-save").rect;
    assert!(top >= 47.0 && height >= 48.0 && top + height <= 544.5);
}

#[test]
fn phone_controls_replace_the_drawer_and_back_returns_to_the_same_draft() {
    let mut ui = app("phone", (320.0, 760.0));
    ui.set_safe_area([34.0, 4.0, 20.0, 4.0]);
    ui.frame(DT);
    type_text(&mut ui, "Keep the conversation here");
    ui.click("mobile-menu");
    ui.click("mobile-menu-view");
    assert_eq!(ui.state.screen, Screen::Settings);
    assert!(ui.find("mobile-drawer").is_none());
    assert!(ui.find("settings-stage-scroll").is_some());
    let deadline = Instant::now() + Duration::from_secs(5);
    while node(&ui.accessibility_json(), "strip-edge-right").is_none() {
        ui.frame(DT);
        assert!(Instant::now() < deadline, "stage controls did not load");
        std::thread::yield_now();
    }
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    ui.frame(DT);
    assert_eq!(ui.state.screen, Screen::Stage);
    assert!(ui.find("mobile-drawer").is_none());
    assert!(ui.find("settings-stage-scroll").is_none());
    assert!(element(&ui, "mobile-menu").focused);
    assert!(!element(&ui, "composer").focused);
    assert_eq!(draft(&ui), "Keep the conversation here");
}

#[test]
fn mobile_character_visibility_can_be_restored_without_a_desktop_dock() {
    let mut ui = app("phone", (320.0, 720.0));
    let wait = |ui: &mut Runtime<State>, key: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while ui.find(key).is_none() {
            ui.frame(DT);
            assert!(Instant::now() < deadline, "missing {key}");
            std::thread::yield_now();
        }
    };
    wait(&mut ui, "stage-choose-model");
    let directory = tempfile::tempdir().unwrap();
    let portrait = directory.path().join("portrait.png");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([7, 14, 21, 255]))
        .save(&portrait)
        .unwrap();
    let [_, y, _, h] = element(&ui, "stage-choose-model").rect;
    assert!(y + h <= element(&ui, "mobile-conversation").rect[1]);
    ui.click("stage-choose-model");
    ui.resolve_file_dialog(Some(portrait)).unwrap();
    wait(&mut ui, "stage-model-frame");
    for (label, visible) in [("Hide character", false), ("Show character", true)] {
        ui.click("mobile-menu");
        ui.update(|_, tx| tx.scroll_into_view("mobile-menu-visibility"));
        ui.frame(DT);
        assert_eq!(
            node(&ui.accessibility_json(), "mobile-menu-visibility")
                .unwrap()
                .get("name")
                .and_then(Value::as_str),
            Some(label)
        );
        ui.click("mobile-menu-visibility");
        ui.frame(DT);
        assert!(ui.find("mobile-drawer").is_none());
        assert!(ui.find("stage-controls").is_none());
        assert_eq!(ui.find("stage-model-frame").is_some(), visible);
        assert!(ui.find("stage-no-model").is_none());
    }
    assert_eq!(
        element(&ui, "stage-model-frame").label.as_deref(),
        Some("Portrait character")
    );
}

#[test]
fn only_a_committed_56_point_right_swipe_opens_contacts() {
    let mut rt = app("phone", (390.0, 844.0));
    for (dx, dy, cancelled) in [
        (55.0, 0.0, false),
        (-80.0, 0.0, false),
        (60.0, 90.0, false),
        (80.0, 0.0, true),
    ] {
        swipe(&mut rt, "mobile-conversation", dx, dy, cancelled);
        assert!(rt.find("mobile-contacts").is_none());
    }
    swipe(&mut rt, "mobile-conversation", 56.0, 0.0, false);
    assert!(rt.find("mobile-contacts").is_some());
    escape(&mut rt);
    assert!(rt.find("mobile-contacts").is_none());
    rt.click("mobile-contacts-open");
    assert!(rt.find("mobile-contacts").is_some());
}

#[test]
fn drawer_is_top_menu_only_and_only_its_handle_drags_to_dismiss() {
    let mut rt = app("phone", (390.0, 844.0));
    swipe(&mut rt, "mobile-stage", 0.0, -160.0, false);
    assert!(rt.find("mobile-drawer").is_none());
    rt.click("mobile-menu");
    let panel = element(&rt, "mobile-drawer").rect;
    assert!(panel[2] <= 512.0 && panel[3] <= 844.0 * 0.9);
    close(element(&rt, "mobile-scrim").fill.a, 0.35);

    swipe(&mut rt, "mobile-drawer-body", 0.0, 100.0, false);
    assert!(
        rt.find("mobile-drawer").is_some(),
        "body scroll is not a sheet drag"
    );
    swipe(&mut rt, "mobile-drawer-handle", 0.0, 55.0, false);
    assert!(rt.find("mobile-drawer").is_some());
    swipe(&mut rt, "mobile-drawer-handle", 0.0, 80.0, true);
    assert!(rt.find("mobile-drawer").is_some());
    swipe(&mut rt, "mobile-drawer-handle", 0.0, 56.0, false);
    assert!(rt.find("mobile-drawer").is_none());
    assert!(element(&rt, "mobile-menu").focused);
}

#[test]
fn tablet_drawer_caps_width_and_uses_only_the_available_height_above_keyboard() {
    let mut rt = app("tablet", (1024.0, 768.0));
    rt.set_safe_area([24.0, 12.0, 20.0, 12.0]);
    rt.set_keyboard_inset(300.0);
    rt.frame(DT);
    rt.click("mobile-menu");
    let [x, y, w, h] = element(&rt, "mobile-drawer").rect;
    close(w, 512.0);
    close(x + w * 0.5, 512.0);
    assert!(h <= (768.0 - 24.0 - 300.0) * 0.9 + 0.5);
    close(y + h, 468.0);
    assert!(y >= 24.0);
}

#[test]
fn sibling_sheets_replace_each_other_and_back_closes_only_the_top_overlay() {
    let mut rt = app("phone", (390.0, 844.0));
    type_text(&mut rt, "Keep this draft");
    rt.click("mobile-menu");
    rt.click("mobile-menu-contacts");
    assert!(rt.find("mobile-drawer").is_none());
    assert!(rt.find("mobile-contacts").is_some());
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert!(rt.find("mobile-contacts").is_none());
    assert!(rt.find("mobile-content").is_some());
    assert_eq!(draft(&rt), "Keep this draft");

    rt.click("mobile-menu");
    rt.click("mobile-menu-background");
    assert!(rt.find("mobile-drawer").is_none());
    assert!(rt.find("mobile-background").is_some());
    escape(&mut rt);
    assert!(rt.find("mobile-background").is_none());
    assert!(
        rt.find("mobile-drawer").is_none(),
        "Back must not reopen a sibling"
    );
    assert_eq!(draft(&rt), "Keep this draft");
}

#[track_caller]
fn until(rt: &mut Runtime<State>, ready: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(DT);
        if ready(rt) {
            return;
        }
        assert!(Instant::now() < deadline, "mobile chat did not settle");
        std::thread::yield_now();
    }
}

#[test]
fn contacts_new_chat_preserves_the_original_history_and_draft() {
    let mut rt = app("phone", (360.0, 844.0));
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let old = executor.block_on(handle.active_session()).unwrap().unwrap();
    until(&mut rt, |rt| rt.find("chat-empty").is_some());
    type_text(&mut rt, "Remember the observatory");
    rt.click("send");
    until(&mut rt, |rt| rt.find("chat-retry-reply").is_some());
    let history = executor.block_on(handle.history(&old.id)).unwrap();
    let message = format!("message-{}", history[0].id);
    assert_eq!(history[0].content, "Remember the observatory");
    assert!(element(&rt, &message).visible[3] > 0.0);
    type_text(&mut rt, "Unsent question");
    rt.click("mobile-contacts-open");
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert!(element(&rt, "mobile-contacts-open").focused);
    assert_eq!(draft(&rt), "Unsent question");
    rt.click("mobile-contacts-open");
    rt.click("mobile-new-chat");
    until(&mut rt, |rt| {
        rt.find("mobile-contacts").is_none()
            && rt.find("chat-empty").is_some()
            && element(rt, "composer").focused
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .is_some_and(|session| session.id != old.id)
    });
    let new = executor.block_on(handle.active_session()).unwrap().unwrap();
    assert_eq!(new.metadata["characterId"], old.metadata["characterId"]);
    assert!(draft(&rt).is_empty());
    assert!(rt.find(&message).is_none());
    type_text(&mut rt, "A new thought");
    rt.click("mobile-contacts-open");
    rt.click(&format!("mobile-session-{}", old.id));
    until(&mut rt, |rt| rt.find(&message).is_some());
    assert!(element(&rt, &message).visible[3] > 0.0);
    assert_eq!(draft(&rt), "Unsent question");
    rt.click("mobile-contacts-open");
    rt.click(&format!("mobile-session-{}", new.id));
    until(&mut rt, |rt| rt.find("chat-empty").is_some());
    assert_eq!(draft(&rt), "A new thought");
    assert!(rt.find(&message).is_none());
}

#[test]
fn enlarged_contacts_at_320_keeps_the_heading_and_draft_actions_readable() {
    let mut rt = app("phone", (320.0, 844.0));
    rt.set_safe_area([0.0, 16.0, 0.0, 16.0]);
    rt.update(|s, _| s.open_session(String::new()));
    until(&mut rt, |rt| rt.find("chat-empty").is_some());
    type_text(&mut rt, "A parked draft");
    rt.click("mobile-contacts-open");
    rt.click("mobile-new-chat");
    until(&mut rt, |rt| {
        rt.find("mobile-contacts").is_none() && element(rt, "composer").focused
    });
    press_return(&mut rt, "mobile-contacts-open");
    rt.set_system_text_scale(1.5);
    rt.frame(DT);
    rt.frame(DT);
    rt.settle_all();
    rt.frame(DT);
    let panel = element(&rt, "mobile-contact-sessions");
    let elements = rt.elements();
    for (label, size) in [
        ("Conversations", 30.0),
        ("Resume unsent draft", 21.0),
        ("All conversations", 21.0),
    ] {
        let text = elements
            .iter()
            .find(|e| {
                !e.exiting
                    && !e.flying
                    && e.path.starts_with(&panel.path)
                    && e.text.as_deref() == Some(label)
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        close(text.text_style.as_ref().unwrap().size, size);
        assert!(!text.text_cut, "truncated {label}");
        let [x, _, w, h] = text.rect;
        assert!(x >= panel.rect[0] && x + w <= panel.rect[0] + panel.rect[2] + 0.5);
        assert!(
            text.visible[2] >= w - 0.5 && text.visible[3] >= h - 0.5,
            "cropped {label}"
        );
    }
    press_return(&mut rt, "mobile-resume-draft");
    until(&mut rt, |rt| draft(rt) == "A parked draft");
    press_return(&mut rt, "mobile-contacts-open");
    press_return(&mut rt, "mobile-all-sessions");
    assert!(rt.state.screen == Screen::Sessions);
}

#[test]
fn contacts_recovers_unsaved_and_unscoped_drafts_only_for_the_stage_speaker() {
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let profile = executor.block_on(async {
        let profile = Companion::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let handle = profile.handle();
        handle.skip_onboarding().await.unwrap();
        let card = handle
            .create_card("Aria", r#"{"name":"Aria"}"#.into())
            .await
            .unwrap();
        handle
            .update::<CardsSettings>(move |settings| settings.active_card_id = card.id)
            .await
            .unwrap();
        profile
    });
    let size = (360.0, 844.0);
    let mut rt = test_app_with_runtime("phone", size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    until(&mut rt, |rt| rt.find("chat-empty").is_some());
    type_text(&mut rt, "Before my first conversation");
    press_return(&mut rt, "mobile-contacts-open");
    assert!(rt.find("mobile-contacts").is_some());
    press_return(&mut rt, "mobile-new-chat");
    until(&mut rt, |rt| {
        rt.find("mobile-contacts").is_none()
            && element(rt, "composer").focused
            && draft(rt).is_empty()
    });
    let handle = rt.state.runtime_handle().unwrap();
    let (unscoped, other, unrelated) = executor.block_on(async {
        let unscoped = handle.create_session("Unscoped").await.unwrap();
        let other = handle
            .create_card("June", r#"{"name":"June"}"#.into())
            .await
            .unwrap();
        let unrelated = handle
            .create_session_with_metadata("June only", serde_json::json!({"characterId":other.id}))
            .await
            .unwrap();
        (unscoped, other, unrelated)
    });
    let unscoped_row = format!("mobile-session-{}", unscoped.id);
    let other_row = format!("mobile-session-{}", unrelated.id);
    let other_contact = format!("mobile-contact-{}", other.id);
    rt.update(|s, _| s.refresh());
    press_return(&mut rt, "mobile-contacts-open");
    until(&mut rt, |rt| {
        rt.find(&unscoped_row).is_some() && rt.find(&other_contact).is_some()
    });
    assert!(rt.find(&other_row).is_none());
    assert!(rt.find("mobile-resume-draft").is_some());
    press_return(&mut rt, &unscoped_row);
    until(&mut rt, |rt| rt.find("chat-empty").is_some());
    type_text(&mut rt, "An unscoped thought");
    rt.click("mobile-contacts-open");
    rt.click("mobile-new-chat");
    until(&mut rt, |rt| {
        rt.find("mobile-contacts").is_none()
            && element(rt, "composer").focused
            && draft(rt).is_empty()
    });
    rt.click("mobile-contacts-open");
    rt.click(&unscoped_row);
    until(&mut rt, |rt| draft(rt) == "An unscoped thought");
    rt.click("mobile-contacts-open");
    press_return(&mut rt, &other_contact);
    until(&mut rt, |rt| {
        rt.find("mobile-contacts").is_none() && rt.find("chat-empty").is_some()
    });
    rt.click("mobile-contacts-open");
    assert!(rt.find(&other_row).is_some());
    assert!(rt.find(&unscoped_row).is_none());
    assert!(rt.find("mobile-resume-draft").is_none());
    let aria = rt
        .elements()
        .into_iter()
        .find(|el| el.label.as_deref() == Some("Aria") && el.role == "button")
        .and_then(|el| el.key)
        .unwrap();
    press_return(&mut rt, &aria);
    until(&mut rt, |rt| {
        rt.find("mobile-contacts").is_none() && rt.find("chat-empty").is_some()
    });
    rt.click("mobile-contacts-open");
    press_return(&mut rt, "mobile-resume-draft");
    until(&mut rt, |rt| {
        element(rt, "composer").focused && draft(rt) == "Before my first conversation"
    });
}

#[test]
fn contacts_without_a_character_offers_selection_instead_of_a_blank_chat() {
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let profile = executor.block_on(async {
        let profile = Companion::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
        profile.handle().skip_onboarding().await.unwrap();
        profile
    });
    let size = (360.0, 844.0);
    let mut rt = test_app_with_runtime("phone", size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.click("mobile-contacts-open");
    assert!(rt.find("mobile-new-chat").is_none());
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Choose a character to start a conversation.")
    );
    rt.click("mobile-manage-contacts");
    assert!(rt.state.screen == Screen::Cards);
}

#[test]
fn contacts_creation_failure_allows_retry_and_back_disowns_a_pending_result() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let path = paths.data.join("airi.sqlite");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (profile, old) = executor.block_on(async {
        let profile = Companion::open(paths).unwrap();
        let handle = profile.handle();
        handle.skip_onboarding().await.unwrap();
        let card = handle
            .create_card("Aria", r#"{"name":"Aria"}"#.into())
            .await
            .unwrap();
        let old = handle
            .create_session_with_metadata("Original", serde_json::json!({"characterId":card.id}))
            .await
            .unwrap();
        handle.activate_session(Some(&old.id)).await.unwrap();
        (profile, old)
    });
    let size = (360.0, 844.0);
    let mut rt = test_app_with_runtime("phone", size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    until(&mut rt, |rt| rt.find("chat-empty").is_some());
    let handle = rt.state.runtime_handle().unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_chat BEFORE INSERT ON sessions BEGIN
         SELECT RAISE(ABORT, 'creation rejected'); END;",
    )
    .unwrap();
    type_text(&mut rt, "Still here");
    rt.click("mobile-contacts-open");
    rt.click("mobile-new-chat");
    until(&mut rt, |rt| rt.find("mobile-new-chat-error").is_some());
    assert!(rt.find("mobile-contacts").is_some());
    assert_eq!(executor.block_on(handle.sessions()).unwrap().len(), 1);

    // Keep the insert pending through the repeated press and a new Contacts visit.
    db.execute_batch("DROP TRIGGER reject_chat; BEGIN IMMEDIATE;")
        .unwrap();
    rt.click("mobile-new-chat");
    rt.click("mobile-new-chat");
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    rt.click("mobile-contacts-open");
    db.execute_batch("COMMIT;").unwrap();
    until(&mut rt, |rt| enabled(rt, "mobile-new-chat"));
    assert!(rt.find("mobile-new-chat-error").is_none());
    assert_eq!(executor.block_on(handle.sessions()).unwrap().len(), 2);
    let active = executor.block_on(handle.active_session()).unwrap().unwrap();
    assert_eq!(active.id, old.id);
    escape(&mut rt);
    assert!(element(&rt, "mobile-contacts-open").focused);
    assert_eq!(draft(&rt), "Still here");

    // Unlike the header, a swipe from the focused editor returns to the editor
    // before the dismissed request finishes, not just on its eventual receipt.
    rt.click("composer");
    swipe(&mut rt, "mobile-conversation", 80.0, 0.0, false);
    db.execute_batch("BEGIN IMMEDIATE;").unwrap();
    rt.click("mobile-new-chat");
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert!(element(&rt, "composer").focused);
    db.execute_batch("COMMIT;").unwrap();
    until(&mut rt, |rt| enabled(rt, "send"));
    assert!(element(&rt, "composer").focused);
    assert_eq!(draft(&rt), "Still here");
}

#[test]
fn picking_a_contact_closes_the_drawer_and_changes_the_visible_conversation() {
    let mut rt = app("phone", (390.0, 844.0));
    let title_path = element(&rt, "mobile-title").path;
    let original = rt
        .elements()
        .into_iter()
        .find(|el| el.path.starts_with(&title_path) && el.text.is_some())
        .and_then(|el| el.text)
        .expect("active character title");
    rt.click("mobile-contacts-open");
    let chosen = rt
        .elements()
        .into_iter()
        .find(|el| {
            el.role == "button"
                && el.path.contains("mobile-contacts-rail/")
                && el
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("mobile-contact-"))
                && el.label.as_deref() != Some(original.as_str())
        })
        .expect("another saved character");
    let key = chosen.key.as_deref().unwrap();
    let recipient = key.strip_prefix("mobile-contact-").unwrap();
    rt.click(key);
    rt.frame(DT);
    assert!(rt.find("mobile-contacts").is_none());

    // The other contact has no conversation yet. Closing the drawer is
    // immediate, but the title must follow session creation, not precede it.
    let handle = rt.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(DT);
        if rt.state.screen == Screen::Chat
            && rt.find("chat-loading").is_none()
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .is_some_and(|row| row.metadata["characterId"].as_str() == Some(recipient))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the chosen contact's conversation did not open"
        );
        std::thread::yield_now();
    }
    assert!(
        rt.elements()
            .into_iter()
            .any(|el| el.path.starts_with(&title_path)
                && el.text.as_deref() == chosen.label.as_deref()),
        "the chosen contact must become the conversation title"
    );
    let page = rt.state.screen;
    rt.click("mobile-menu");
    escape(&mut rt);
    assert!(
        rt.state.screen == page,
        "closing a modal must not also pop its page"
    );
    assert!(
        rt.elements()
            .into_iter()
            .any(|el| el.path.starts_with(&title_path)
                && el.text.as_deref() == chosen.label.as_deref()),
        "dismissing presentation controls must not undo the local selection"
    );
}

#[test]
fn back_dismisses_the_composer_focus_before_leaving_the_mobile_page() {
    let mut rt = app("phone", (390.0, 844.0));
    rt.update(|s, _| s.screen = Screen::Chat);
    rt.frame(DT);
    type_text(&mut rt, "Do not clear me");
    assert!(element(&rt, "composer").focused);
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert!(!element(&rt, "composer").focused);
    assert!(
        rt.state.screen == Screen::Chat,
        "the keyboard must dismiss before page Back"
    );
    assert_eq!(draft(&rt), "Do not clear me");
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    rt.frame(DT);
    assert!(rt.state.screen == Screen::Stage);
    rt.click("composer");
    let [x, y, w, _] = element(&rt, "mobile-stage").rect;
    rt.pointer_down(x + w * 0.5, y + 12.0);
    rt.pointer_up(x + w * 0.5, y + 12.0);
    rt.frame(DT);
    assert!(
        !element(&rt, "composer").focused,
        "tapping the exposed stage dismisses the keyboard"
    );
    assert_eq!(draft(&rt), "Do not clear me");
}

#[test]
fn tablet_chat_resizes_without_replacing_the_editor_or_overrunning_stage() {
    let mut rt = app("tablet", (1024.0, 768.0));
    type_text(&mut rt, "Still here");
    let before = element(&rt, "mobile-conversation").rect;
    swipe(&mut rt, "mobile-chat-resize", -100.0, 0.0, false);
    let after = element(&rt, "mobile-conversation").rect;
    assert!(after[2] > before[2]);
    close(after[0] + after[2], 1024.0);
    assert!(element(&rt, "mobile-stage").rect[2] >= 240.0);
    assert_eq!(draft(&rt), "Still here");
    let resized = after[2];
    swipe(&mut rt, "mobile-chat-resize", 90.0, 0.0, true);
    close(element(&rt, "mobile-conversation").rect[2], resized);
    assert_eq!(draft(&rt), "Still here");
}
