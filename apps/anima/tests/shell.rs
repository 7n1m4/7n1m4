// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{Screen, State, preview_app, test_app};
use anima_runtime::{ProfilePaths, Runtime};
use rune::{BackGestureEvent, Env, Key, KeyEvent};

const SIZE: (f32, f32) = (450., 600.);

fn settle(ui: &mut rune::Runtime<State>, predicate: impl Fn(&mut rune::Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(1. / 60.);
        if predicate(ui) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "application did not reach expected visible state: {}",
            ui.accessibility_json()
        );
        std::thread::yield_now();
    }
}

fn visible(ui: &rune::Runtime<State>, key: &str) -> bool {
    ui.elements()
        .iter()
        .any(|element| !element.exiting && element.key.as_deref() == Some(key))
}

#[test]
fn locked_profile_cannot_be_mistaken_for_first_run_and_retries_in_place() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let previous = Runtime::open(paths).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    executor
        .block_on(previous.handle().commit_starter("aria", "Ada"))
        .unwrap();
    let mut ui = preview_app(directory.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::new(false, 1.));
    ui.frame(0.);
    assert!(visible(&ui, "opening-profile"));
    settle(&mut ui, |ui| visible(ui, "retry-profile"));
    assert!(
        ui.accessibility_json()
            .to_string()
            .contains("Profile already in use")
    );
    assert!(ui.state.runtime_handle().is_none());
    assert!(visible(&ui, "profile-error"));
    assert!(
        !ui.accessibility_json()
            .to_string()
            .contains(&directory.path().display().to_string())
    );
    executor.block_on(previous.shutdown()).unwrap();
    drop(previous);
    ui.click("retry-profile");
    settle(&mut ui, |ui| visible(ui, "stage-chat"));
    assert_eq!(ui.state.screen, Screen::Stage);
    assert!(!visible(&ui, "profile-error"));
    let rows = executor
        .block_on(ui.state.runtime_handle().unwrap().cards())
        .unwrap();
    assert_eq!(
        rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
        ["Ada"]
    );
}

#[test]
fn first_run_requires_a_real_decision_and_a_corrupt_profile_is_not_reset() {
    let directory = tempfile::tempdir().unwrap();
    let mut ui = preview_app(directory.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::default());
    settle(&mut ui, |ui| ui.state.runtime_handle().is_some());
    assert_eq!(ui.state.screen, Screen::Onboarding);
    assert!(!visible(&ui, "stage-chat"));
    drop(ui);

    let corrupt = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(corrupt.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let file = paths.data.join("airi.sqlite");
    std::fs::write(&file, b"not a database").unwrap();
    let mut ui = preview_app(corrupt.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::default());
    settle(&mut ui, |ui| visible(ui, "retry-profile"));
    assert!(ui.state.runtime_handle().is_none());
    assert_eq!(std::fs::read(file).unwrap(), b"not a database");
}

#[test]
fn closing_with_a_failed_draft_write_preserves_the_editor_and_can_retry() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let profile = Runtime::open(paths.clone()).unwrap();
    let exe = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let handle = profile.handle();
    exe.block_on(handle.skip_onboarding()).unwrap();
    let card = exe
        .block_on(handle.create_card(
            "Mira",
            r#"{"name":"Mira","description":"A thoughtful companion"}"#.into(),
        ))
        .unwrap();
    let session = exe
        .block_on(
            handle.create_session_with_metadata(
                "Morning",
                serde_json::json!({"characterId": card.id}),
            ),
        )
        .unwrap();
    exe.block_on(handle.activate_session(Some(&session.id)))
        .unwrap();
    let mut ui = anima_app::test_app_with_runtime("floating", SIZE, profile)
        .headless_runtime(SIZE, Env::default());
    settle(&mut ui, |ui| visible(ui, "composer"));
    let file = paths.support.join("composer_drafts.json");
    std::fs::create_dir(&file).unwrap();
    ui.click("composer");
    ui.key(KeyEvent::from(Key::Text("unfinished".into())));
    ui.frame(1. / 60.);
    // Start both reads in the last UI turn. Neither can deliver its callback
    // before the close request, even if the worker finishes immediately.
    ui.update(|s, _| {
        s.navigate(Screen::Chat);
        s.refresh();
        s.refresh();
    });
    ui.request_close();
    settle(&mut ui, |ui| visible(ui, "retry-close"));
    assert!(
        handle.cache_directory().is_ok(),
        "recoverable failure released the profile"
    );
    ui.click("keep-editing");
    assert!(ui.accessibility_json().to_string().contains("unfinished"));
    std::fs::remove_dir(&file).unwrap();
    let next = exe
        .block_on(handle.create_card("Sora", r#"{"name":"Sora"}"#.into()))
        .unwrap();
    exe.block_on(handle.send(anima_types::ChatSendRequest {
        session_id: session.id.clone(),
        content: "A new question after recovery".into(),
        attachments: Vec::new(),
        gen_ui: false,
        persona: None,
        tools_enabled: false,
        trigger_only: false,
        scene_hint: None,
    }))
    .unwrap();
    let rail_key = format!("chat-character-{}", next.id);
    settle(&mut ui, |ui| {
        visible(ui, &rail_key)
            && ui
                .accessibility_json()
                .to_string()
                .contains("A new question after recovery")
    });
    assert!(ui.accessibility_json().to_string().contains("unfinished"));
    ui.request_quit(rune::QuitReason::User);
    // Closing starts draining before it releases the profile lock; wait for the
    // lock itself so a reopened runtime proves the quit finished.
    let deadline = Instant::now() + Duration::from_secs(5);
    let reopened = loop {
        ui.frame(1. / 60.);
        if let Ok(reopened) = Runtime::open(paths.clone()) {
            break reopened;
        }
        assert!(
            Instant::now() < deadline,
            "profile was not released after quit"
        );
        std::thread::yield_now();
    };
    assert!(
        file.is_file(),
        "the draft file must exist after a successful quit"
    );
    drop(ui);
    assert_eq!(
        exe.block_on(reopened.handle().draft(&session.id)).unwrap(),
        "unfinished"
    );
}

#[test]
fn quit_waits_for_a_confirmed_transfer_even_after_leaving_data() {
    use anima_app::data::{DocumentKind, apply_import, prepare_import};
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let source = tempfile::tempdir().unwrap();
    let (id, document) = executor.block_on(async {
        let profile = Runtime::open(ProfilePaths::preview(source.path()).unwrap()).unwrap();
        let handle = profile.handle();
        let session = handle
            .create_session("Keep this conversation")
            .await
            .unwrap();
        let bytes = handle.export_session(&session.id).await.unwrap();
        profile.shutdown().await.unwrap();
        (
            session.id,
            rune::FileHandle::from_bytes("session.jsonl", bytes),
        )
    });
    let destination = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(destination.path()).unwrap();
    let profile = Runtime::open(paths.clone()).unwrap();
    let handle = profile.handle();
    let mut ui = anima_app::test_app_with_runtime("data", SIZE, profile)
        .headless_runtime(SIZE, Env::default());
    ui.frame(0.);
    let operation = ui.state.data.begin_import().unwrap();
    let result = executor.block_on(prepare_import(
        &handle,
        document,
        DocumentKind::Session,
        &operation,
    ));
    assert!(ui.state.data.finish_import(&operation, result));
    let (operation, pending) = ui.state.data.confirm_import().unwrap();
    ui.update(|s, _| s.navigate(Screen::Stage));
    ui.request_quit(rune::QuitReason::User);
    ui.frame(1. / 60.);
    assert!(
        ui.state.runtime_handle().is_some(),
        "quit abandoned a confirmed transfer"
    );
    let result = executor.block_on(apply_import(&handle, pending));
    assert!(ui.state.data.finish_apply(&operation, result));
    settle(&mut ui, |ui| ui.state.runtime_handle().is_none());
    settle(&mut ui, |_| Runtime::open(paths.clone()).is_ok());
    let reopened = Runtime::open(paths).unwrap();
    let row = executor
        .block_on(reopened.handle().session(&id))
        .unwrap()
        .unwrap();
    assert_eq!(row.title, "Keep this conversation");
}

fn detached_conversation(directory: &tempfile::TempDir) -> rune::Runtime<State> {
    use anima_runtime::settings::{ChatWindowPlacement, ChatWindowSettings};
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor.block_on(async {
        let profile = Runtime::open(paths.clone()).unwrap();
        let handle = profile.handle();
        handle.skip_onboarding().await.unwrap();
        let card = handle
            .create_card("Iris", r#"{"name":"Iris"}"#.into())
            .await
            .unwrap();
        let session = handle
            .create_session_with_metadata("Afternoon", serde_json::json!({"characterId": card.id}))
            .await
            .unwrap();
        handle.activate_session(Some(&session.id)).await.unwrap();
        handle
            .set_draft(&session.id, "Keep this unsent message".into())
            .await
            .unwrap();
        handle
            .update::<ChatWindowSettings>(|window| window.placement = ChatWindowPlacement::Free)
            .await
            .unwrap();
        handle
            .update::<anima_core::settings::ControlStripSettings>(|strip| strip.chat_open = true)
            .await
            .unwrap();
        profile.shutdown().await.unwrap();
    });
    let mut ui = preview_app(directory.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::default());
    settle(&mut ui, |ui| {
        ui.shared_window_keys().contains(&"conversation")
    });
    ui
}

#[test]
fn provider_action_in_detached_chat_restores_the_closed_companion_and_keeps_the_draft() {
    let directory = tempfile::tempdir().unwrap();
    let mut ui = detached_conversation(&directory);
    ui.request_close();
    settle(&mut ui, |ui| {
        ui.with_window("conversation", |chat| {
            chat.frame(1. / 60.);
            chat.accessibility_json()
                .to_string()
                .contains("Keep this unsent message")
        })
        .unwrap_or(false)
    });
    ui.with_window("conversation", |chat| chat.click("chat-providers"))
        .unwrap();
    settle(&mut ui, |ui| visible(ui, "providers-new"));
    // Closing chat now must leave the requested page, not quit a hidden app.
    assert!(ui.request_close_window("conversation"));
    ui.frame(1. / 60.);
    assert!(visible(&ui, "providers-new"));
    ui.update(|s, _| s.navigate(Screen::Chat));
    settle(&mut ui, |ui| {
        ui.with_window("conversation", |chat| {
            chat.frame(1. / 60.);
            chat.accessibility_json()
                .to_string()
                .contains("Keep this unsent message")
        })
        .unwrap_or(false)
    });
}

#[test]
fn detached_back_cannot_dismiss_the_primary_tool_and_primary_back_unwinds_one_page() {
    let directory = tempfile::tempdir().unwrap();
    let mut ui = detached_conversation(&directory);
    ui.update(|s, _| s.navigate(Screen::Settings));
    let row = "settings-route-stage-captions";
    settle(&mut ui, |ui| visible(ui, row));
    ui.update(|_, tx| tx.scroll_into_view(row));
    ui.frame(0.);
    ui.click(row);
    settle(&mut ui, |ui| visible(ui, "caption-enabled"));
    ui.with_window("conversation", |chat| {
        chat.frame(0.);
        chat.key(KeyEvent::from(Key::BrowserBack));
    })
    .unwrap();
    ui.frame(0.);
    assert!(visible(&ui, "caption-enabled"));
    assert!(!visible(&ui, row));
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    settle(&mut ui, |ui| visible(ui, row));
    assert_eq!(ui.state.screen, Screen::Settings);
    assert!(!visible(&ui, "caption-enabled"));
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    settle(&mut ui, |ui| {
        ui.state.screen == Screen::Chat
            && ui
                .with_window("conversation", |chat| {
                    chat.frame(0.);
                    chat.accessibility_json()
                        .to_string()
                        .contains("Keep this unsent message")
                })
                .unwrap_or(false)
    });
}

#[test]
fn closing_the_last_detached_conversation_drains_and_releases_the_profile() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let mut ui = detached_conversation(&directory);
    let handle = ui.state.runtime_handle().unwrap();
    ui.request_close();
    ui.frame(1. / 60.);
    assert!(
        handle.cache_directory().is_ok(),
        "the detached conversation is still open"
    );
    assert!(ui.request_close_window("conversation"));
    settle(&mut ui, |_| Runtime::open(paths.clone()).is_ok());
    assert!(handle.cache_directory().is_err());
}

#[test]
fn folding_and_reopening_chat_keeps_the_unsent_selection_in_this_profile() {
    let mut ui = test_app("stage", SIZE).headless_runtime(SIZE, Env::default());
    ui.frame(0.);
    ui.click("stage-chat");
    settle(&mut ui, |ui| visible(ui, "composer"));
    ui.click("composer");
    ui.key(KeyEvent::from(Key::Text("not sent".into())));
    ui.frame(1. / 60.);
    ui.update(|s, _| s.navigate(Screen::Stage));
    ui.frame(1. / 60.);
    assert!(visible(&ui, "stage-chat"));
    assert!(!visible(&ui, "composer"));
    ui.click("stage-chat");
    settle(&mut ui, |ui| {
        ui.accessibility_json().to_string().contains("not sent")
    });
    assert!(!visible(&ui, "stop"));
}
