// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_core::settings::{
    CaptionsSettings, ControlStripButton, ControlStripSettings, StageWindowSettings, ThemeSettings,
};
use rune::rune_json::Value;
use rune::{BackGestureEvent, Env, Runtime};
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

fn wait_for(runtime: &mut Runtime<anima_app::State>, key: &str, ready: impl Fn(&Value) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        runtime.frame(1.0 / 60.0);
        if keyed(&runtime.accessibility_json(), key).is_some_and(&ready) {
            return;
        }
        assert!(Instant::now() < deadline, "stage did not settle {key}");
        std::thread::yield_now();
    }
}

fn wait_for_element(runtime: &mut Runtime<anima_app::State>, key: &str) {
    wait_for(runtime, key, |_| true);
}

fn wait_for_action(runtime: &mut Runtime<anima_app::State>, key: &str, name: &str) {
    wait_for(runtime, key, |node| {
        node.get("name").and_then(Value::as_str) == Some(name)
            && !node
                .get("states")
                .and_then(Value::as_array)
                .is_some_and(|states| {
                    states
                        .iter()
                        .any(|state| state.as_str() == Some("disabled"))
                })
    });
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
    use rune::FileHandle;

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
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        runtime.frame(1.0 / 60.0);
        let tree = runtime.accessibility_json();
        if keyed(&tree, "stage-model-frame").is_some()
            || keyed(&tree, "stage-model-error").is_some()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the selected model never settled"
        );
        std::thread::yield_now();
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
fn unreadable_caption_preferences_leave_the_selected_portrait_and_recovery_actions_mounted() {
    use anima_core::settings::{CardsSettings, SettingsSection};
    use anima_runtime::{ProfilePaths, Runtime as Profile};
    use anima_store::{Database, SettingsRepo};

    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(db.clone())
        .set(
            CaptionsSettings::KEY,
            &serde_json::json!({"enabled": "PRIVATE-bad-switch"}),
        )
        .unwrap();
    drop(db);
    let image = directory.path().join("face.png");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([32, 64, 128, 255]))
        .save(&image)
        .unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let profile = Profile::open(paths).unwrap();
    let h = profile.handle();
    executor.block_on(async {
        h.skip_onboarding().await.unwrap();
        let card = h
            .create_card("Mira", r#"{"name":"Mira"}"#.into())
            .await
            .unwrap();
        h.set_card_model(&card.id, "tachie", image.to_str().unwrap())
            .await
            .unwrap();
        h.update::<CardsSettings>(move |cards| cards.active_card_id = card.id)
            .await
            .unwrap();
    });
    let size = (450.0, 600.0);
    let mut ui = anima_app::test_app_with_runtime("stage", size, profile)
        .headless_runtime(size, Env::new(true, 1.0));
    wait_for_element(&mut ui, "stage-model-frame");
    wait_for_element(&mut ui, "stage-caption-retry");
    let tree = ui.accessibility_json();
    assert_eq!(
        keyed(&tree, "stage-caption-error")
            .unwrap()
            .get("role")
            .and_then(Value::as_str),
        Some("alert")
    );
    assert_eq!(
        keyed(&tree, "stage-model-frame")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Portrait character")
    );
    assert!(!tree.to_string().contains("PRIVATE-bad-switch"));
    assert!(keyed(&tree, "stage-model-error").is_none());
    ui.click("stage-caption-retry");
    wait_for_action(&mut ui, "stage-caption-retry", "Retry captions");
    assert!(ui.find("stage-model-frame").is_some());
    ui.click("stage-more");
    assert!(ui.find("stage-edit-captions").is_some());
    assert!(executor.block_on(h.settings::<CaptionsSettings>()).is_err());
}

#[test]
fn a_missing_replacement_model_does_not_silence_the_current_caption_or_block_its_switch() {
    use anima_core::settings::CardsSettings;
    let size = (450.0, 600.0);
    let mut ui =
        anima_app::test_app("caption-stage", size).headless_runtime(size, Env::new(true, 1.0));
    wait_for_element(&mut ui, "stage-model-frame");
    wait_for_element(&mut ui, "stage-caption-active");
    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing.vrm");
    executor.block_on(async {
        let card = h.settings::<CardsSettings>().await.unwrap().active_card_id;
        h.set_card_model(&card, "vrm", missing.to_str().unwrap())
            .await
            .unwrap();
    });
    wait_for_element(&mut ui, "stage-model-error");
    wait_for_action(&mut ui, "stage-caption-toggle", "Hide captions");
    let tree = ui.accessibility_json();
    assert!(tree.to_string().contains("does not exist on this device"));
    assert!(ui.find("stage-model-frame").is_none());
    assert!(ui.find("stage-caption-active").is_some());
    assert!(
        ui.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some("stage-caption-active")
                && item.text.as_deref() == Some("Hello, café.")
                && item.visible[3] > 0.0)
    );
    ui.click("stage-more");
    ui.click("stage-more-caption-toggle");
    wait_for_action(&mut ui, "stage-caption-toggle", "Show captions");
    assert!(ui.find("stage-captions").is_none());
    assert!(ui.find("stage-retry-model").is_some());
    assert!(
        !executor
            .block_on(h.settings::<CaptionsSettings>())
            .unwrap()
            .enabled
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
    wait_for_action(&mut runtime, "stage-visibility", "Hide character");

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
    wait_for_action(&mut runtime, "stage-visibility", "Hide character");

    executor.block_on(async {
        let before = handle.render_options().await.unwrap();
        let mut edited = before.clone();
        edited.visible = false;
        handle
            .save_render_options(
                anima_runtime::settings::render_options::RenderSection::StageWindow,
                before,
                edited,
            )
            .await
            .unwrap();
    });
    wait_for_action(&mut runtime, "stage-visibility", "Show character");
}

#[test]
fn ordered_stage_caption_chat_actions_commit_once_and_expand_restores_the_same_controls() {
    let mut ui = stage("stage");
    let handle = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let mut events = handle.subscribe();
    let saved = executor
        .block_on(handle.update::<ControlStripSettings>(|strip| {
            strip.buttons = ["stage", "caption", "chat", "edit", "collapse"]
                .into_iter()
                .map(|id| ControlStripButton {
                    id: id.into(),
                    enabled: true,
                    label: id.into(),
                    icon: String::new(),
                })
                .collect();
        }))
        .unwrap();
    wait_for_action(&mut ui, "stage-caption-toggle", "Hide captions");
    let ordered = |ui: &Runtime<anima_app::State>| {
        let names = [
            ("button", "Hide character"),
            ("switch", "Hide captions"),
            ("button", "Open conversation"),
        ];
        let controls =
            names.map(|(role, label)| ui.find_by_role_in("stage-controls", role, label).unwrap());
        assert!(
            controls
                .windows(2)
                .all(|pair| pair[0].rect[1] + pair[0].rect[3] <= pair[1].rect[1])
        );
    };
    ordered(&ui);
    ui.click("stage-caption-toggle");
    wait_for_action(&mut ui, "stage-caption-toggle", "Show captions");
    assert!(
        !executor
            .block_on(handle.settings::<CaptionsSettings>())
            .unwrap()
            .enabled
    );
    assert!(
        executor
            .block_on(handle.settings::<StageWindowSettings>())
            .unwrap()
            .visible
    );
    ui.click("stage-visibility");
    wait_for_action(&mut ui, "stage-visibility", "Show character");
    assert!(keyed(&ui.accessibility_json(), "stage-no-model").is_none());
    let deadline = Instant::now() + Duration::from_secs(5);
    while executor
        .block_on(handle.settings::<StageWindowSettings>())
        .unwrap()
        .visible
    {
        ui.frame(0.0);
        assert!(Instant::now() < deadline, "stage visibility did not commit");
        std::thread::yield_now();
    }
    ui.click("stage-collapse");
    wait_for_action(&mut ui, "stage-expand", "Expand stage controls");
    let tree = ui.accessibility_json();
    for key in [
        "stage-visibility",
        "stage-caption-toggle",
        "stage-chat",
        "stage-more",
        "stage-edit",
        "stage-collapse",
    ] {
        assert!(
            keyed(&tree, key).is_none(),
            "collapsed dock still exposed {key}"
        );
    }
    assert_eq!(
        ui.find_all_by_role("button", "Expand stage controls").len(),
        1
    );
    assert!(ui.find("stage-grip").is_some());
    assert!(
        executor
            .block_on(handle.settings::<ControlStripSettings>())
            .unwrap()
            .collapsed
    );
    ui.click("stage-expand");
    wait_for_action(&mut ui, "stage-caption-toggle", "Show captions");
    assert!(keyed(&ui.accessibility_json(), "stage-expand").is_none());
    assert_eq!(
        executor
            .block_on(handle.settings::<ControlStripSettings>())
            .unwrap(),
        saved
    );
    // A different settings write is an ordered end marker for the local core relay.
    let writes = executor.block_on(async {
        handle
            .update::<ThemeSettings>(|t| t.dark = !t.dark)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut writes = Vec::new();
            loop {
                if let anima_runtime::AppEvent::Core(anima_core::CoreEvent::SettingsChanged {
                    key,
                }) = events.recv().await.unwrap()
                {
                    match key.as_str() {
                        "settings/theme" => break writes,
                        "settings/captions"
                        | "settings/stage-window"
                        | "settings/control-strip" => writes.push(key),
                        _ => {}
                    }
                }
            }
        })
        .await
        .unwrap()
    });
    assert_eq!(
        writes,
        [
            "settings/control-strip", // Initial ordered catalog.
            "settings/captions",
            "settings/stage-window",
            "settings/control-strip",
            "settings/control-strip", // Collapse, then expand.
        ]
    );
    ui.click("stage-caption-toggle");
    wait_for_action(&mut ui, "stage-caption-toggle", "Hide captions");
    ui.click("stage-visibility");
    wait_for_element(&mut ui, "stage-choose-model");
    ordered(&ui);
}

fn quit_during_held_write(
    workers: &tokio::runtime::Runtime,
    mut ui: Runtime<anima_app::State>,
    paths: &anima_runtime::ProfilePaths,
    confirm: impl FnOnce(&mut Runtime<anima_app::State>),
) -> anima_runtime::Runtime {
    use std::sync::mpsc;

    let h = ui.state.runtime_handle().unwrap();
    let (entered, held) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let writer = workers.spawn(async move {
        h.update::<ThemeSettings>(move |theme| {
            entered.send(()).unwrap();
            let _ = resume.recv_timeout(Duration::from_secs(5));
            theme.dark = !theme.dark;
        })
        .await
        .unwrap();
    });
    held.recv_timeout(Duration::from_secs(5)).unwrap();
    confirm(&mut ui);
    ui.request_quit(rune::QuitReason::User);
    ui.frame(0.0);
    assert!(
        ui.state.runtime_handle().is_some(),
        "quit abandoned the pending stage write while the writer was held"
    );
    release.send(()).unwrap();
    workers.block_on(writer).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(1.0 / 60.0);
        if let Ok(profile) = anima_runtime::Runtime::open(paths.clone()) {
            return profile;
        }
        assert!(
            Instant::now() < deadline,
            "stage save did not drain before close"
        );
        std::thread::yield_now();
    }
}

#[test]
fn quit_drains_confirmed_background_image_and_restores_its_card_selection() {
    use anima_core::settings::CardsSettings;
    use anima_runtime::{ProfilePaths, Runtime as Profile};

    let workers = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let image = directory.path().join("observatory.png");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([20, 45, 84, 255]))
        .save(&image)
        .unwrap();
    let image = image.canonicalize().unwrap();
    let (card, global) = workers.block_on(async {
        let h = profile.handle();
        h.skip_onboarding().await.unwrap();
        let global = h.add_scene(Some("#375942".into()), None).await.unwrap();
        h.select_scene(None, Some(global.id.clone())).await.unwrap();
        let card = h
            .create_card("Mira", r#"{"name":"Mira"}"#.into())
            .await
            .unwrap();
        let selected = card.id.clone();
        h.update::<CardsSettings>(move |cards| cards.active_card_id = selected)
            .await
            .unwrap();
        (card.id, global.id)
    });
    let size = (450.0, 600.0);
    let mut ui = anima_app::test_app_with_runtime("stage", size, profile)
        .headless_runtime(size, Env::new(true, 1.0));
    wait_for_element(&mut ui, "stage-background-colour");
    ui.click("stage-more");
    ui.click("stage-backgrounds");
    ui.click("stage-add-image");
    let reopened = quit_during_held_write(&workers, ui, &paths, |ui| {
        ui.resolve_file_dialog(Some(image.clone())).unwrap();
        ui.frame(0.0);
        assert!(
            ui.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("stage-add-image") && e.disabled)
        );
    });
    let h = reopened.handle();
    let scenes = workers.block_on(h.scenes()).unwrap();
    assert_eq!(scenes.active_id(), Some(global.as_str()));
    let scene = scenes
        .entries()
        .iter()
        .find(|scene| scene.image_path.as_deref() == image.to_str())
        .expect("the confirmed image must be in the reopened library");
    let saved: serde_json::Value =
        serde_json::from_str(&workers.block_on(h.export_card(&card)).unwrap()).unwrap();
    for field in ["active_state", "modules"] {
        assert_eq!(
            saved["extensions"]["airi"][field]["activeBackgroundId"].as_str(),
            Some(scene.id.as_str())
        );
    }
    // The card override is seeded from its document by the real stage on open.
    let mut ui = anima_app::test_app_with_runtime("stage", size, reopened)
        .headless_runtime(size, Env::new(true, 1.0));
    wait_for_element(&mut ui, "stage-background-image");
    assert_eq!(
        workers.block_on(h.scenes()).unwrap().active_for_card(&card),
        Some(scene)
    );
    assert!(ui.find("stage-background-colour").is_none());
}

#[test]
fn quit_drains_held_dock_write_and_last_visibility_intent() {
    use anima_runtime::{ProfilePaths, Runtime as Profile};

    let workers = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let size = (450.0, 600.0);
    // Exercise each guard in isolation: an unrelated save must not keep the
    // runtime open long enough to disguise a missing drain condition.
    for action in ["stage-collapse", "stage-expand", "stage-visibility"] {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let profile = Profile::open(paths.clone()).unwrap();
        let h = profile.handle();
        workers.block_on(h.skip_onboarding()).unwrap();
        let mut expected = workers
            .block_on(h.update::<ControlStripSettings>(move |strip| {
                strip.collapsed = action == "stage-expand";
                strip.buttons = ["stage", "collapse"]
                    .into_iter()
                    .map(|id| ControlStripButton {
                        id: id.into(),
                        enabled: true,
                        label: id.into(),
                        icon: String::new(),
                    })
                    .collect();
            }))
            .unwrap();
        let mut ui = anima_app::test_app_with_runtime("stage", size, profile)
            .headless_runtime(size, Env::new(true, 1.0));
        wait_for_element(&mut ui, "stage-choose-model");
        wait_for_element(&mut ui, action);
        let reopened = quit_during_held_write(&workers, ui, &paths, |ui| {
            ui.click(action);
            if action == "stage-visibility" {
                wait_for_action(ui, action, "Show character");
                ui.click(action);
                wait_for_action(ui, action, "Hide character");
            } else {
                expected.collapsed = !expected.collapsed;
                assert!(
                    ui.elements()
                        .iter()
                        .any(|e| e.key.as_deref() == Some(action) && e.disabled)
                );
            }
        });
        let h = reopened.handle();
        assert_eq!(
            workers
                .block_on(h.settings::<ControlStripSettings>())
                .unwrap(),
            expected
        );
        if action == "stage-visibility" {
            assert_eq!(
                workers
                    .block_on(h.saved_settings::<StageWindowSettings>())
                    .unwrap(),
                Some(StageWindowSettings { visible: true }),
                "the final Show must be saved, not merely the default"
            );
        }
        workers.block_on(reopened.shutdown()).unwrap();
    }
}

#[test]
fn narrow_more_keeps_drag_and_editors_reachable_and_back_closes_one_layer() {
    let mut ui = stage("stage");
    ui.set_viewport((320.0, 360.0), 1.0);
    ui.frame(0.0);
    for key in ["stage-grip", "stage-mic", "stage-chat", "stage-more"] {
        let (x, y) = ui.find(key).unwrap();
        assert!((24.0..=296.0).contains(&x) && (24.0..=336.0).contains(&y));
    }
    ui.click("stage-more");
    assert!(ui.back_gesture(BackGestureEvent::Cancelled));
    ui.frame(0.0);
    assert!(ui.find("stage-more-menu").is_some());
    let [x, y, w, h] = ui
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("stage-more-menu"))
        .unwrap()
        .rect;
    assert!(x >= 0.0 && y >= 0.0 && x + w <= 320.0 && y + h <= 360.0);
    assert!(x + w <= ui.find("stage-grip").unwrap().0 - 24.0);
    for key in [
        "stage-more-caption-toggle",
        "stage-edit-captions",
        "stage-edit-controls",
        "stage-model-customizer",
        "stage-stickers",
        "stage-user-profile",
        "stage-quit",
    ] {
        ui.update(move |_, tx| tx.scroll_into_view(key));
        ui.settle_all();
        ui.frame(0.0);
        let (cx, cy) = ui.find(key).unwrap_or_else(|| panic!("unreachable {key}"));
        assert!(cx >= x && cx <= x + w && cy >= y && cy <= y + h);
    }
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    ui.frame(0.0);
    assert!(ui.find("stage-more-menu").is_none());
    assert_eq!(ui.presented_focus_key(), Some("stage-more"));
    assert_eq!(ui.state.screen, anima_app::Screen::Stage);
    ui.click("stage-more");
    ui.click("stage-backgrounds");
    assert!(ui.find("stage-background-panel").is_some());
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    ui.frame(0.0);
    assert!(ui.find("stage-background-panel").is_none());
    assert!(ui.find("stage-more-menu").is_none());
    assert_eq!(ui.presented_focus_key(), Some("stage-more"));
}

#[test]
fn short_bottom_dock_scrolls_the_action_list_without_losing_grip_or_more() {
    use anima_core::settings::ControlStripDockedEdge;
    let mut ui = stage("stage");
    ui.set_viewport((320.0, 360.0), 1.0);
    let h = ui.state.runtime_handle().unwrap();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(h.update::<ControlStripSettings>(|strip| {
            strip.docked_edge = ControlStripDockedEdge::Bottom;
            strip.buttons = [
                "stage",
                "caption",
                "chat",
                "actor",
                "mic",
                "stage-atmosphere",
                "settings",
                "edit",
                "collapse",
            ]
            .into_iter()
            .map(|id| ControlStripButton {
                id: id.into(),
                enabled: true,
                label: id.into(),
                icon: String::new(),
            })
            .collect();
        }))
        .unwrap();
    wait_for_element(&mut ui, "stage-visibility");
    let grip = ui.find("stage-grip").unwrap();
    let more = ui.find("stage-more").unwrap();
    assert!(grip.0 >= 24.0 && more.0 <= 296.0 && grip.1 > 280.0);
    let shown = |ui: &Runtime<anima_app::State>| {
        ui.elements()
            .into_iter()
            .find(|item| item.key.as_deref() == Some("stage-collapse"))
            .unwrap()
            .visible[2]
    };
    assert_eq!(shown(&ui), 0.0);
    ui.update(|_, tx| tx.scroll_into_view("stage-collapse"));
    ui.settle_all();
    ui.frame(0.0);
    assert!(shown(&ui) >= 48.0);
    let (x, _) = ui
        .find("stage-collapse")
        .expect("the final action must scroll into view");
    assert!(grip.0 + 48.0 <= x && x + 48.0 <= more.0);
    assert_eq!(ui.find("stage-grip"), Some(grip));
    assert_eq!(ui.find("stage-more"), Some(more));
    ui.click("stage-collapse");
    wait_for_action(&mut ui, "stage-expand", "Expand stage controls");
    assert!(ui.find("stage-expand").unwrap().1 > 280.0);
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
