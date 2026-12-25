// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_core::settings::{ControlStripButton, ControlStripSettings, StageWindowSettings};
use rune::rune_json::Value;
use rune::{Env, Runtime};

fn keyed<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| keyed(child, key))
}

fn stage(scene: &str) -> Runtime<anima_app::State> {
    let mut runtime = anima_app::test_app(scene, (450.0, 600.0))
        .headless_runtime((450.0, 600.0), Env::new(true, 1.0));
    let action = match scene {
        "model-error" => "stage-change-model",
        "stage" => "stage-choose-model",
        _ => panic!("unexpected stage scene: {scene}"),
    };
    wait_for_element(&mut runtime, action);
    runtime
}

fn wait_for_element(runtime: &mut Runtime<anima_app::State>, key: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        runtime.frame(1.0 / 60.0);
        if keyed(&runtime.accessibility_json(), key).is_some() {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "stage did not mount {key}"
        );
        std::thread::yield_now();
    }
}

#[test]
fn no_model_offers_a_real_picker_without_claiming_a_ready_avatar() {
    let mut runtime = stage("stage");
    let tree = runtime.accessibility_json();
    assert!(keyed(&tree, "stage-choose-model").is_some());
    assert!(keyed(&tree, "stage-model-frame").is_none());
    assert!(keyed(&tree, "stage-model-error").is_none());
    runtime.click("stage-choose-model");
    assert!(
        runtime.file_dialog().is_some(),
        "Choose model must open the native picker"
    );
    runtime.resolve_file_dialog(None).unwrap();
    runtime.frame(0.0);
    let cancelled = runtime.accessibility_json();
    assert!(keyed(&cancelled, "stage-choose-model").is_some());
    assert!(keyed(&cancelled, "stage-model-error").is_none());
}

#[test]
fn tablet_format_sheet_commits_a_portrait_manifest_and_its_relative_image() {
    let size = (1024.0, 768.0);
    let mut runtime =
        anima_app::test_app("tablet", size).headless_runtime(size, Env::new(true, 1.0));
    wait_for_element(&mut runtime, "stage-choose-model");
    let directory = tempfile::tempdir().unwrap();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([12, 24, 48, 255]))
        .save(directory.path().join("portrait.png"))
        .unwrap();
    let manifest = directory.path().join("vessel.json");
    std::fs::write(&manifest, r#"{"baseSprite":"portrait.png"}"#).unwrap();
    runtime.click("stage-choose-model");
    runtime.resolve_file_dialog(Some(manifest)).unwrap();
    wait_for_element(&mut runtime, "stage-pick-tachie");
    let sheet = runtime.accessibility_json();
    assert!(keyed(&sheet, "mobile-model-format").is_some());
    assert!(sheet.to_string().contains("vessel.json"));
    runtime.click("stage-pick-tachie");
    wait_for_element(&mut runtime, "stage-model-frame");
    let result = runtime.accessibility_json();
    assert!(result.to_string().contains("Portrait character"));
    assert!(keyed(&result, "mobile-model-format").is_none());
    assert!(
        runtime.file_dialog().is_none(),
        "choosing a format must reuse the selected document"
    );
}

#[test]
fn phone_pathless_selection_can_be_cancelled_or_imported_without_a_second_picker() {
    use anima_core::settings::CardsSettings;
    use rune::{BackGestureEvent, FileHandle};

    let size = (390.0, 844.0);
    let mut runtime =
        anima_app::test_app("phone", size).headless_runtime(size, Env::new(true, 1.0));
    wait_for_element(&mut runtime, "stage-choose-model");
    let h = runtime.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let card = executor
        .block_on(h.settings::<CardsSettings>())
        .unwrap()
        .active_card_id;
    let before = executor.block_on(h.export_card(&card)).unwrap();
    runtime.click("mobile-menu");
    runtime.click("mobile-menu-model");
    runtime
        .resolve_file_dialog_handle(Some(FileHandle::from_bytes(
            "vessel.zip",
            b"unopened".to_vec(),
        )))
        .unwrap();
    wait_for_element(&mut runtime, "stage-pick-spine");
    assert!(runtime.back_gesture(BackGestureEvent::Committed));
    runtime.frame(0.0);
    assert!(keyed(&runtime.accessibility_json(), "mobile-model-format").is_none());
    assert_eq!(executor.block_on(h.export_card(&card)).unwrap(), before);

    runtime.click("mobile-menu");
    runtime.click("mobile-menu-model");
    runtime
        .resolve_file_dialog_handle(Some(FileHandle::from_bytes(
            "orphan.json",
            br#"{"baseSprite":"sibling.png"}"#.to_vec(),
        )))
        .unwrap();
    wait_for_element(&mut runtime, "stage-pick-tachie");
    runtime.click("stage-pick-tachie");
    wait_for_element(&mut runtime, "app-notice");
    assert!(
        runtime
            .accessibility_json()
            .to_string()
            .contains("self-contained")
    );
    assert_eq!(executor.block_on(h.export_card(&card)).unwrap(), before);
    runtime.click("dismiss-notice");

    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 2, image::Rgba([21, 55, 89, 255]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let bytes = bytes.into_inner();
    runtime.click("mobile-menu");
    runtime.click("mobile-menu-model");
    runtime
        .resolve_file_dialog_handle(Some(FileHandle::from_bytes("Portrait.PNG", bytes.clone())))
        .unwrap();
    wait_for_element(&mut runtime, "stage-model-frame");
    let saved: serde_json::Value =
        serde_json::from_str(&executor.block_on(h.export_card(&card)).unwrap()).unwrap();
    let reference = saved["extensions"]["airi"]["tachie"]["file"]
        .as_str()
        .unwrap();
    assert!(reference.starts_with("model-asset:") && reference.ends_with(".png"));
    let path = executor
        .block_on(h.model_asset_path("tachie", reference))
        .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert!(keyed(&runtime.accessibility_json(), "mobile-drawer").is_none());
}

#[test]
fn a_picker_answer_after_leaving_and_returning_cannot_open_a_stale_format_sheet() {
    let size = (390.0, 844.0);
    let mut runtime =
        anima_app::test_app("phone", size).headless_runtime(size, Env::new(true, 1.0));
    wait_for_element(&mut runtime, "stage-choose-model");
    runtime.click("mobile-menu");
    runtime.click("mobile-menu-model");
    runtime.update(|s, _| {
        s.navigate(anima_app::Screen::Cards);
        s.navigate(anima_app::Screen::Stage);
    });
    runtime
        .resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes("late.zip", vec![1, 2])))
        .unwrap();
    wait_for_element(&mut runtime, "stage-choose-model");
    assert!(keyed(&runtime.accessibility_json(), "mobile-model-format").is_none());
}

#[test]
fn choosing_a_real_vrm_commits_the_selection_and_displays_its_frame() {
    let mut runtime = stage("stage");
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
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let tree = runtime.accessibility_json();
    assert!(
        keyed(&tree, "stage-model-frame").is_some(),
        "the committed local model must produce a real displayed frame: {tree}"
    );
    assert!(keyed(&tree, "stage-choose-model").is_none());
    assert!(keyed(&tree, "stage-model-error").is_none());
}

#[test]
fn missing_file_is_distinct_from_no_selection_and_can_be_reselected() {
    let mut runtime = stage("model-error");
    let tree = runtime.accessibility_json();
    let error = keyed(&tree, "stage-model-error").expect("selected missing asset explanation");
    assert_eq!(error.get("role").and_then(Value::as_str), Some("alert"));
    let text = tree.to_string();
    assert!(text.contains("does not exist on this device"));
    assert!(!text.contains("/etc/shadow"));
    assert!(keyed(&tree, "stage-model-frame").is_none());
    assert!(keyed(&tree, "stage-retry-model").is_some());
    // A full selection reread must retain the missing asset, not turn into an
    // empty card. The newly painted tint proves that refresh has actually landed.
    let handle = runtime.state.runtime_handle().unwrap();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let tint = handle
                .add_scene(Some("#465973".into()), None)
                .await
                .unwrap();
            handle.select_scene(None, Some(tint.id)).await.unwrap();
        });
    wait_for_element(&mut runtime, "stage-background-colour");
    let refreshed = runtime.accessibility_json();
    assert!(keyed(&refreshed, "stage-model-error").is_some());
    assert!(keyed(&refreshed, "stage-change-model").is_some());
    assert!(keyed(&refreshed, "stage-choose-model").is_none());
    runtime.click("stage-change-model");
    assert!(runtime.file_dialog().is_some());
    runtime.resolve_file_dialog(None).unwrap();
    runtime.frame(0.0);
    assert!(
        keyed(&runtime.accessibility_json(), "stage-model-error").is_some(),
        "cancelling reselect must retain the existing error/selection"
    );
}

#[test]
fn persisted_stage_visibility_is_restored_by_refresh() {
    let mut runtime = stage("stage");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let handle = runtime.state.runtime_handle().unwrap();
    executor
        .block_on(handle.update::<ControlStripSettings>(|settings| {
            settings.buttons = vec![ControlStripButton {
                id: "stage".into(),
                enabled: true,
                label: "Stage".into(),
                icon: String::new(),
            }];
        }))
        .unwrap();
    executor
        .block_on(handle.update::<StageWindowSettings>(|settings| settings.visible = true))
        .unwrap();
    runtime.update(|state, _| state.refresh());
    for _ in 0..200 {
        runtime.frame(1.0 / 60.0);
        if runtime
            .accessibility_json()
            .to_string()
            .contains("Hide character")
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        runtime
            .accessibility_json()
            .to_string()
            .contains("Hide character")
    );

    runtime.click("stage-visibility");
    runtime.frame(0.0);
    assert!(
        runtime
            .accessibility_json()
            .to_string()
            .contains("Show character")
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        runtime.frame(1.0 / 60.0);
        let saved_hidden = executor
            .block_on(handle.saved_settings::<StageWindowSettings>())
            .unwrap()
            .is_some_and(|settings| !settings.visible);
        if saved_hidden
            && runtime
                .accessibility_json()
                .to_string()
                .contains("Show character")
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "visibility write did not settle"
        );
        std::thread::yield_now();
    }

    // An external write for the same card must reach the stage via subscription alone.
    executor
        .block_on(handle.update::<StageWindowSettings>(|settings| settings.visible = true))
        .unwrap();
    for _ in 0..200 {
        runtime.frame(1.0 / 60.0);
        if runtime
            .accessibility_json()
            .to_string()
            .contains("Hide character")
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        runtime
            .accessibility_json()
            .to_string()
            .contains("Hide character")
    );
}

#[test]
fn more_mounts_actions_only_when_open_and_character_action_navigates() {
    let mut runtime = stage("stage");
    assert!(keyed(&runtime.accessibility_json(), "stage-manage-character").is_none());
    runtime.click("stage-more");
    let menu = runtime.accessibility_json();
    assert!(keyed(&menu, "stage-manage-character").is_some());
    assert!(keyed(&menu, "stage-backgrounds").is_some());
    assert!(keyed(&menu, "stage-voice").is_some());
    runtime.click("stage-manage-character");
    let target = runtime.accessibility_json();
    assert!(keyed(&target, "stage-more-menu").is_none());
    assert!(
        keyed(&target, "stage-controls").is_none(),
        "character management must leave Stage"
    );
}

#[test]
fn background_action_replaces_menu_with_the_live_scene_editor() {
    let mut runtime = stage("stage");
    runtime.click("stage-more");
    runtime.click("stage-backgrounds");
    let tree = runtime.accessibility_json();
    assert!(keyed(&tree, "stage-more-menu").is_none());
    assert!(keyed(&tree, "stage-scene-controls").is_some());
    assert!(keyed(&tree, "stage-add-image").is_some());
    runtime.click("stage-add-image");
    assert!(runtime.file_dialog().is_some());
    runtime.resolve_file_dialog(None).unwrap();
    runtime.frame(0.0);
    assert!(keyed(&runtime.accessibility_json(), "stage-scene-controls").is_some());
}
