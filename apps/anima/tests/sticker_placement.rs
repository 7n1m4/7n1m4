// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::io::Cursor;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anima_app::{Screen, State, test_app};
use anima_core::settings::CardsSettings;
use anima_runtime::{models::ModelImport, stickers::StickerPut};
use rune::{
    BackGestureEvent, ClockChangeKind, ElementInfo, Env, FileHandle, Key, KeyEvent, Mods,
    RotateEvent, Runtime, TouchPhase,
};

const FIRST: &str = "sticker-placement-1";
const SIZE: (f32, f32) = (1072.0, 800.0);

fn stage() -> Runtime<State> {
    let mut ui = test_app("sticker-stage", SIZE).headless_runtime(SIZE, Env::new(true, 1.0));
    ui.set_wall_time(UNIX_EPOCH + Duration::from_secs(1_800_000_000));
    wait(&mut ui, |ui| {
        ui.find("stage-model-frame").is_some() && ui.find("sticker-image-1").is_some()
    });
    ui
}

fn settle(ui: &mut Runtime<State>) {
    ui.settle_all();
    ui.frame(0.0);
}

fn wait(ui: &mut Runtime<State>, ready: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(0.0);
        if ready(ui) {
            settle(ui);
            return;
        }
        assert!(Instant::now() < deadline, "sticker action did not settle");
        std::thread::yield_now();
    }
}

fn element(ui: &Runtime<State>, key: &str) -> ElementInfo {
    ui.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn press(ui: &mut Runtime<State>, key: &'static str) {
    ui.update(move |_, tx| tx.scroll_into_view(key));
    settle(ui);
    ui.click(key);
}

fn shelf(ui: &mut Runtime<State>) {
    ui.click("stage-more");
    press(ui, "stage-stickers");
    wait(ui, |ui| {
        ui.find("sticker-place-cat").is_some() && !element(ui, "sticker-place-cat").disabled
    });
    assert_eq!(ui.state.screen, Screen::Settings);
    assert!(ui.find("sticker-layer").is_none());
}

fn place(ui: &mut Runtime<State>, duration: &'static str, expected: &str) {
    press(ui, duration);
    press(ui, "sticker-place-cat");
    wait(ui, |ui| {
        ui.state.screen == Screen::Stage && ui.find(expected).is_some()
    });
}

fn set_time(ui: &mut Runtime<State>, time: SystemTime) {
    ui.set_wall_time(time);
    ui.notify_clock_change(ClockChangeKind::SystemClockAdjusted);
    settle(ui);
}

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.6, "{actual} != {expected}");
}

fn at(ui: &Runtime<State>, x: f32, y: f32) {
    let [left, top, ..] = element(ui, "stage-backdrop").rect;
    let [px, py, ..] = element(ui, FIRST).rect;
    close(px - left, x);
    close(py - top, y);
}

fn pixel(ui: &mut Runtime<State>, key: &str, x: usize, y: usize, expected: [u8; 4]) {
    ui.capture_subtree_pixels(key)
        .unwrap()
        .with_rgba(|w, h, rgba| {
            assert!(x < w as usize && y < h as usize);
            let i = (y * w as usize + x) * 4;
            let actual = &rgba[i..i + 4];
            assert!(
                actual.iter().zip(expected).all(|(a, e)| a.abs_diff(e) <= 8),
                "{key} at {x},{y}: expected {expected:?}, got {actual:?}"
            );
        })
        .unwrap();
}

fn drag(ui: &mut Runtime<State>, key: &str, dx: f32, dy: f32) {
    let (x, y) = ui.find(key).unwrap();
    ui.touch(1, TouchPhase::Started, x, y, 1.0);
    ui.touch(1, TouchPhase::Moved, x + dx, y + dy, 1.05);
    ui.touch(1, TouchPhase::Ended, x + dx, y + dy, 1.1);
    settle(ui);
}

#[test]
fn placed_cat_paints_at_its_offset_and_only_committed_drag_updates_the_position() {
    let mut ui = stage();
    at(&ui, 120.0, 60.0);
    pixel(&mut ui, "stage-backdrop", 192, 132, [250, 115, 45, 255]);
    drag(&mut ui, FIRST, -20.0, 40.0);
    at(&ui, 100.0, 100.0);

    let (x, y) = ui.find(FIRST).unwrap();
    ui.touch(2, TouchPhase::Started, x, y, 2.0);
    ui.touch(2, TouchPhase::Moved, x + 20.0, y + 10.0, 2.02);
    settle(&mut ui);
    at(&ui, 120.0, 110.0);
    ui.touch(2, TouchPhase::Moved, x + 45.0, y + 30.0, 2.04);
    ui.touch(2, TouchPhase::Ended, x + 45.0, y + 30.0, 2.06);
    settle(&mut ui);
    at(&ui, 145.0, 130.0);
    pixel(&mut ui, "stage-backdrop", 217, 202, [250, 115, 45, 255]);

    let (x, y) = ui.find(FIRST).unwrap();
    ui.touch(3, TouchPhase::Started, x, y, 3.0);
    ui.touch(3, TouchPhase::Moved, x + 100.0, y + 60.0, 3.05);
    settle(&mut ui);
    at(&ui, 245.0, 190.0);
    ui.touch(3, TouchPhase::Cancelled, x + 100.0, y + 60.0, 3.1);
    settle(&mut ui);
    at(&ui, 145.0, 130.0);
}

#[test]
fn editing_scale_and_rotation_moves_the_real_cat_mark_without_duplicating_the_instance() {
    let mut ui = stage();
    // The cream patch is four source pixels right and two up from the centre.
    pixel(&mut ui, FIRST, 97, 62, [255, 239, 196, 255]);
    ui.click(FIRST);
    ui.click("sticker-edit-larger-1");
    for _ in 0..6 {
        ui.click("sticker-edit-right-1");
    }
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    settle(&mut ui);
    assert!(ui.find("sticker-tools").is_none());
    assert_eq!(ui.state.screen, Screen::Stage);
    assert_eq!(ui.find_all_by_role("button", "Edit Cat sticker").len(), 1);
    let placement = element(&ui, FIRST);
    let [left, top, w, h] = placement.rect;
    close(w, 180.0);
    close(h, 180.0);
    assert!(placement.description.unwrap().contains("rotation 95.0°"));
    let [x, y, iw, ih] = element(&ui, "sticker-image-1").rect;
    let (sin, cos) = 95_f32.to_radians().sin_cos();
    let extent = 120.0 * (cos.abs() + sin.abs());
    close(iw, extent);
    close(ih, extent);
    close(x + iw / 2.0, left + w / 2.0);
    close(y + ih / 2.0, top + h / 2.0);

    // Rune's isolated CPU painter draws non-quarter-turn layers unrotated.
    // Use a real counterclockwise gesture to land on a supported quarter turn.
    // At 125%, the patch offset (30, -15) must rotate clockwise to (15, 30).
    let (cx, cy) = ui.find(FIRST).unwrap();
    ui.rotate_event(RotateEvent::new(5.0).at(cx, cy));
    settle(&mut ui);
    assert!(
        element(&ui, FIRST)
            .description
            .unwrap()
            .contains("rotation 90.0°")
    );
    pixel(&mut ui, FIRST, 105, 120, [255, 239, 196, 255]);
    ui.key(KeyEvent::from(Key::Right));
    settle(&mut ui);
    at(&ui, 128.0, 60.0);
}

#[test]
fn back_immediately_after_opening_tools_keeps_focus_on_the_sticker_until_it_is_deleted() {
    let mut ui = stage();
    for key in [Key::Escape, Key::BrowserBack] {
        ui.click(FIRST);
        assert!(ui.find("sticker-tools").is_some());
        ui.key(KeyEvent::from(key));
        settle(&mut ui);
        assert!(ui.find("sticker-tools").is_none());
        assert!(element(&ui, FIRST).focused);
        assert_eq!(ui.state.screen, Screen::Stage);
    }
    ui.key(KeyEvent::from(Key::Delete));
    settle(&mut ui);
    assert!(ui.find(FIRST).is_none());
    assert!(element(&ui, "stage-more").focused);
}

#[test]
fn narrowed_stage_clamps_the_rotated_picture_and_drag_resumes_at_the_visible_edge() {
    let mut ui = stage();
    drag(&mut ui, FIRST, 810.0, 650.0);
    ui.set_viewport((260.0, 330.0), 1.0);
    settle(&mut ui);
    let [x, y, w, h] = element(&ui, "sticker-layer").rect;
    let [dock_x, ..] = element(&ui, "stage-controls").rect;
    assert!(x + w <= dock_x + 0.5);
    let [left, top, width, height] = element(&ui, FIRST).rect;
    close(left + width, x + w);
    close(top + height, y + h);
    let [ix, iy, iw, ih] = element(&ui, "sticker-image-1").rect;
    assert!(ix >= x && iy >= y && ix + iw <= x + w && iy + ih <= y + h);
    drag(&mut ui, FIRST, -30.0, -45.0);
    let [next_x, next_y, ..] = element(&ui, FIRST).rect;
    close(next_x, left - 30.0);
    close(next_y, top - 45.0);
    ui.click("stage-more");
    assert!(ui.find("stage-stickers").is_some());
}

#[test]
fn move_and_scale_preserve_a_new_deadline_and_expiry_removes_both_tools_and_pixels() {
    let mut ui = stage();
    ui.click(FIRST);
    ui.click("sticker-edit-10-1");
    let start = ui.wall_time();
    ui.click("sticker-edit-larger-1");
    drag(&mut ui, FIRST, 45.0, 30.0);
    at(&ui, 165.0, 90.0);
    ui.click("sticker-edit-right-1");
    set_time(&mut ui, start + Duration::from_millis(9_999));
    assert!(element(&ui, "sticker-image-1").opacity < 0.5);
    assert!(ui.find("sticker-tools").is_some());
    set_time(&mut ui, start + Duration::from_secs(10));
    assert!(ui.find(FIRST).is_none());
    assert!(ui.find("sticker-image-1").is_none());
    assert!(ui.find("sticker-layer").is_none());
    assert!(ui.find("sticker-tools").is_none());
    assert!(element(&ui, "stage-more").focused);
    // A clock correction cannot resurrect a placement removed from the layer.
    set_time(&mut ui, start);
    assert!(ui.find(FIRST).is_none());
}

#[test]
fn replacing_then_cancelling_a_timer_keeps_the_original_placement_until_removed() {
    let mut ui = stage();
    ui.click(FIRST);
    ui.click("sticker-edit-10-1");
    ui.frame(4.0);
    ui.click("sticker-edit-60-1");
    ui.frame(11.0);
    assert!(ui.find("sticker-image-1").is_some());
    ui.click("sticker-edit-stay-1");
    ui.click("sticker-edit-stay-1");
    ui.key(KeyEvent::from(Key::Escape));
    settle(&mut ui);
    assert!(ui.find("sticker-tools").is_none());
    ui.frame(3600.0);
    at(&ui, 120.0, 60.0);
    pixel(&mut ui, "stage-backdrop", 192, 132, [250, 115, 45, 255]);
    ui.click(FIRST);
    ui.click("sticker-edit-remove-1");
    assert!(ui.find("sticker-layer").is_none());
}

#[test]
fn backing_out_of_duration_choices_places_nothing_and_the_next_place_still_works() {
    let mut ui = stage();
    shelf(&mut ui);
    assert!(ui.find("sticker-duration-prompt").is_some());
    press(&mut ui, "sticker-duration-stay");
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    wait(&mut ui, |ui| {
        ui.state.screen == Screen::Stage && ui.find(FIRST).is_some()
    });
    assert_eq!(ui.find_all_by_role("button", "Edit Cat sticker").len(), 1);
    assert!(ui.find("sticker-image-2").is_none());
    at(&ui, 120., 60.);
    shelf(&mut ui);
    assert!(!element(&ui, "sticker-place-cat").disabled);
    place(&mut ui, "sticker-duration-60", "sticker-image-2");
    assert_eq!(ui.find_all_by_role("button", "Edit Cat sticker").len(), 2);
}

#[test]
fn two_timed_spawns_expire_separately_while_the_permanent_instance_survives() {
    let mut ui = stage();
    shelf(&mut ui);
    place(&mut ui, "sticker-duration-60", "sticker-image-2");
    let first_spawn = ui.wall_time();
    let [x, y, w, h] = element(&ui, "sticker-placement-2").rect;
    assert!((100.0..=900.0).contains(&x) && (80.0..=720.0).contains(&y));
    close(w, 144.0);
    close(h, 144.0);
    let info = element(&ui, "sticker-placement-2").description.unwrap();
    let angle: f32 = info
        .split_once("rotation ")
        .unwrap()
        .1
        .split_once('°')
        .unwrap()
        .0
        .parse()
        .unwrap();
    assert!((3.0..=8.0).contains(&angle.abs()));
    ui.frame(5.0);
    shelf(&mut ui);
    place(&mut ui, "sticker-duration-300", "sticker-image-3");
    let second_spawn = ui.wall_time();
    assert_eq!(ui.find_all_by_role("button", "Edit Cat sticker").len(), 3);
    shelf(&mut ui);
    place(&mut ui, "sticker-duration-stay", "sticker-image-4");
    assert!(
        element(&ui, "sticker-placement-4")
            .description
            .unwrap()
            .starts_with("Until removed.")
    );
    assert_eq!(ui.find_all_by_role("button", "Edit Cat sticker").len(), 4);
    set_time(&mut ui, first_spawn + Duration::from_millis(59_999));
    assert!(ui.find("sticker-image-2").is_some());
    set_time(&mut ui, first_spawn + Duration::from_secs(60));
    assert!(ui.find("sticker-image-2").is_none());
    assert!(ui.find("sticker-image-3").is_some());
    at(&ui, 120.0, 60.0);
    set_time(&mut ui, second_spawn + Duration::from_millis(299_999));
    assert!(ui.find("sticker-image-3").is_some());
    set_time(&mut ui, second_spawn + Duration::from_secs(300));
    assert!(ui.find("sticker-image-3").is_none());
    at(&ui, 120.0, 60.0);
    set_time(&mut ui, second_spawn + Duration::from_secs(3600));
    assert!(ui.find("sticker-image-4").is_some());
    assert_eq!(ui.find_all_by_role("button", "Edit Cat sticker").len(), 2);
}

#[test]
fn hover_delete_targets_one_copy_and_clear_removes_the_rest_without_deleting_the_library() {
    let mut ui = stage();
    drag(&mut ui, FIRST, -120.0, -60.0);
    shelf(&mut ui);
    place(&mut ui, "sticker-duration-stay", "sticker-image-2");
    let other = element(&ui, "sticker-placement-2").rect;
    ui.pointer_move(72.0, 72.0);
    settle(&mut ui);
    let (x, y) = ui.find("sticker-remove-1").unwrap();
    ui.pointer_move(x, y);
    settle(&mut ui);
    assert!(ui.find("sticker-remove-1").is_some());
    ui.pointer_move(20.0, 300.0);
    settle(&mut ui);
    assert!(ui.find("sticker-remove-1").is_none());
    ui.pointer_move(72.0, 72.0);
    settle(&mut ui);
    ui.click("sticker-remove-1");
    assert!(ui.find(FIRST).is_none());
    assert_eq!(element(&ui, "sticker-placement-2").rect, other);
    shelf(&mut ui);
    place(&mut ui, "sticker-duration-stay", "sticker-image-3");
    shelf(&mut ui);
    press(&mut ui, "stickers-clear");
    assert!(ui.find("stickers-clear").is_none());
    place(&mut ui, "sticker-duration-stay", "sticker-image-4");
    assert!(ui.find("sticker-image-2").is_none());
    assert!(ui.find("sticker-image-3").is_none());
    assert_eq!(ui.find_all_by_role("button", "Edit Cat sticker").len(), 1);
}

#[test]
fn a_paused_stage_drops_the_drag_preview_and_expires_only_the_due_copy() {
    let mut ui = stage();
    ui.click(FIRST);
    ui.click("sticker-edit-10-1");
    ui.click("sticker-edit-done-1");
    let (x, y) = ui.find(FIRST).unwrap();
    ui.touch(1, TouchPhase::Started, x, y, 1.0);
    ui.touch(1, TouchPhase::Moved, x + 40.0, y + 20.0, 1.05);
    settle(&mut ui);
    at(&ui, 160.0, 80.0);
    ui.update(|s, _| s.navigate(Screen::Settings));
    settle(&mut ui);
    assert!(ui.find("sticker-layer").is_none());
    ui.touch(1, TouchPhase::Ended, x + 90.0, y + 60.0, 1.1);
    ui.key(KeyEvent::from(Key::Escape));
    wait(&mut ui, |ui| {
        ui.state.screen == Screen::Stage && ui.find(FIRST).is_some()
    });
    at(&ui, 120.0, 60.0);
    shelf(&mut ui);
    ui.frame(12.0);
    assert!(ui.find("stickers-clear").is_none());
    place(&mut ui, "sticker-duration-stay", "sticker-image-2");
    assert!(ui.find(FIRST).is_none());
    assert!(ui.find("sticker-tools").is_none());
}

fn png(rgba: [u8; 4]) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(8, 8, image::Rgba(rgba))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

#[test]
fn a_touch_placement_avoids_phone_chat_and_the_tablet_resize_handle_after_reflow() {
    let size = (390.0, 844.0);
    let mut ui = test_app("phone", size).headless_runtime(size, Env::new(true, 1.0));
    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    executor.block_on(async {
        let card = h.settings::<CardsSettings>().await.unwrap().active_card_id;
        h.import_card_model(card, "tachie", "png", ModelImport::default(), || {
            let data = png([12, 24, 48, 255]);
            Ok((Some(data.len() as u64), Cursor::new(data)))
        })
        .await
        .unwrap();
        h.put_sticker(StickerPut {
            id: "cat".into(),
            name: "Cat".into(),
            data: png([250, 115, 45, 255]),
            label: None,
            character_id: None,
            mime_type: Some("image/png".into()),
            expected_updated_at: None,
        })
        .await
        .unwrap();
    });
    wait(&mut ui, |ui| ui.find("stage-model-frame").is_some());
    ui.click("mobile-menu");
    press(&mut ui, "mobile-menu-settings");
    press(&mut ui, "settings-route-stage-stickers");
    wait(&mut ui, |ui| ui.find("sticker-place-cat").is_some());
    place(&mut ui, "sticker-duration-stay", "sticker-image-1");
    let [_, top, _, height] = element(&ui, FIRST).rect;
    assert!(top + height <= element(&ui, "mobile-conversation").rect[1] + 0.5);
    let (x, y) = ui.find(FIRST).unwrap();
    ui.touch(5, TouchPhase::Started, x, y, 0.1);
    ui.touch(5, TouchPhase::Ended, x, y, 0.2);
    settle(&mut ui);
    assert!(ui.find("sticker-tools").is_some());
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    settle(&mut ui);
    drag(&mut ui, FIRST, -600.0, -600.0);
    at(&ui, 0.0, 0.0);
    ui.set_viewport((1024.0, 768.0), 1.0);
    settle(&mut ui);
    drag(&mut ui, FIRST, 900.0, 40.0);
    let [left, _, width, _] = element(&ui, FIRST).rect;
    close(left + width, element(&ui, "mobile-chat-resize").rect[0]);
    let [rail_x, _, rail_width, _] = element(&ui, "mobile-rail").rect;
    assert!(left >= rail_x + rail_width);
    ui.click("mobile-menu");
    assert!(ui.find(FIRST).is_none());
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    settle(&mut ui);
    close(element(&ui, FIRST).rect[0], left);
}

fn saved_cat(ui: &Runtime<State>) -> bool {
    ui.find("stickers-status").is_some()
        && ui.find("sticker-place-cat").is_some()
        && !element(ui, "sticker-place-cat").disabled
}

#[test]
fn renaming_keeps_each_placed_image_and_deadline_but_replacing_or_deleting_removes_it() {
    let mut ui = stage();
    drag(&mut ui, FIRST, -120.0, -60.0);
    at(&ui, 0.0, 0.0);
    shelf(&mut ui);
    place(&mut ui, "sticker-duration-60", "sticker-image-2");
    let start = ui.wall_time();
    let timed = element(&ui, "sticker-placement-2").rect;
    set_time(&mut ui, start + Duration::from_secs(15));
    shelf(&mut ui);
    press(&mut ui, "sticker-edit-cat");
    ui.update(|_, tx| tx.focus("sticker-name", true));
    ui.frame(0.0);
    ui.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            ctrl: true,
            cmd: true,
            ..Default::default()
        },
    });
    ui.frame(0.0);
    ui.key(KeyEvent::from(Key::Backspace));
    ui.frame(0.0);
    ui.key(KeyEvent::from(Key::Text("Tux".into())));
    ui.frame(0.0);
    press(&mut ui, "sticker-save");
    wait(&mut ui, saved_cat);
    ui.click("settings-back");
    wait(&mut ui, |ui| {
        ui.find_all_by_role("button", "Edit Tux sticker").len() == 2
    });
    at(&ui, 0.0, 0.0);
    assert_eq!(element(&ui, "sticker-placement-2").rect, timed);
    pixel(&mut ui, FIRST, 72, 72, [250, 115, 45, 255]);
    set_time(&mut ui, start + Duration::from_millis(59_999));
    assert!(ui.find("sticker-image-2").is_some());
    set_time(&mut ui, start + Duration::from_secs(60));
    assert!(ui.find("sticker-image-2").is_none());
    at(&ui, 0.0, 0.0);
    assert_eq!(ui.find_all_by_role("button", "Edit Tux sticker").len(), 1);

    // Reusing the very same ID for new art must not inherit the old placement.
    shelf(&mut ui);
    press(&mut ui, "sticker-edit-cat");
    press(&mut ui, "sticker-choose-image");
    let green = [24, 210, 48, 255];
    ui.resolve_file_dialog_handle(Some(FileHandle::from_bytes("new.png", png(green))))
        .unwrap();
    wait(&mut ui, |ui| !element(ui, "sticker-save").disabled);
    press(&mut ui, "sticker-save");
    press(&mut ui, "sticker-replace-confirm");
    wait(&mut ui, saved_cat);
    assert!(ui.find("stickers-clear").is_none());
    place(&mut ui, "sticker-duration-stay", "sticker-image-3");
    assert!(ui.find(FIRST).is_none());
    pixel(&mut ui, "sticker-placement-3", 72, 72, green);
    shelf(&mut ui);
    press(&mut ui, "sticker-delete-cat");
    press(&mut ui, "sticker-delete-confirm");
    wait(&mut ui, |ui| ui.find("stickers-empty").is_some());
    assert!(ui.find("stickers-clear").is_none());
    ui.click("settings-back");
    wait(&mut ui, |ui| {
        ui.state.screen == Screen::Stage && ui.find("stage-model-frame").is_some()
    });
    assert!(ui.find("sticker-layer").is_none());
}

#[test]
fn a_replaced_or_deleted_source_cannot_revive_old_artwork_or_a_captured_drag() {
    let mut ui = stage();
    let handle = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let original = executor
        .block_on(handle.get_sticker("cat"))
        .unwrap()
        .unwrap();
    let green = [24, 210, 48, 255];
    let new = executor
        .block_on(handle.put_sticker(StickerPut {
            id: original.id,
            name: "New cat".into(),
            data: png(green),
            label: None,
            character_id: None,
            mime_type: Some("image/png".into()),
            expected_updated_at: Some(original.updated_at),
        }))
        .unwrap();
    wait(&mut ui, |ui| ui.find(FIRST).is_none());
    shelf(&mut ui);
    place(&mut ui, "sticker-duration-stay", "sticker-image-2");
    let (x, y) = ui.find("sticker-placement-2").unwrap();
    pixel(&mut ui, "stage-backdrop", x as usize, y as usize, green);
    ui.touch(1, TouchPhase::Started, x, y, 1.0);
    ui.touch(1, TouchPhase::Moved, x + 36.0, y + 24.0, 1.05);
    settle(&mut ui);
    assert!(
        executor
            .block_on(handle.delete_sticker("cat", new.updated_at))
            .unwrap()
    );
    wait(&mut ui, |ui| ui.find("sticker-layer").is_none());
    ui.touch(1, TouchPhase::Ended, x + 48.0, y + 40.0, 1.1);
    settle(&mut ui);
    assert!(ui.find("sticker-image-2").is_none());
    assert!(ui.find("sticker-tools").is_none());
    ui.click("stage-more");
    press(&mut ui, "stage-stickers");
    wait(&mut ui, |ui| ui.find("stickers-empty").is_some());
    assert!(ui.find("stickers-clear").is_none());
}
