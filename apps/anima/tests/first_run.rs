// SPDX-License-Identifier: MIT
//! Exercise the actual profile opener, before any scene can select a screen.
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{Screen, State, preview_app};
use anima_core::settings::{
    CardsSettings, ControlStripSettings, OnboardingSettings, SettingsSection,
};
use anima_runtime::settings::{ChatWindowPlacement, ChatWindowSettings};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use anima_store::{Database, SettingsRepo};
use rune::{BackGestureEvent, Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use tempfile::TempDir;

const SIZE: (f32, f32) = (960., 900.);
const DT: f64 = 1. / 60.;

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn profile() -> (TempDir, ProfilePaths) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    (root, paths)
}

fn settings(paths: &ProfilePaths) -> SettingsRepo {
    std::fs::create_dir_all(&paths.data).unwrap();
    SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap())
}

fn present(ui: &Runtime<State>, key: &str) -> bool {
    ui.elements()
        .iter()
        .any(|element| !element.exiting && element.key.as_deref() == Some(key))
}

fn no_conversation(ui: &mut Runtime<State>) {
    for key in [
        "companion-stage",
        "stage-controls",
        "stage-chat",
        "chat",
        "composer",
    ] {
        assert!(!present(ui, key), "{key} escaped first-run setup");
    }
    assert!(!ui.shared_window_keys().contains(&"conversation"));
}

fn open(root: &TempDir) -> Runtime<State> {
    let mut ui = preview_app(root.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::default());
    // on_ready queues the profile open only after the first painted frame.
    ui.frame(0.);
    assert!(present(&ui, "opening-profile"));
    assert!(ui.state.runtime_handle().is_none());
    assert!(!present(&ui, "setup-root"));
    no_conversation(&mut ui);
    ui
}

#[track_caller]
fn until(ui: &mut Runtime<State>, ready: impl Fn(&mut Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        if ready(ui) {
            return;
        }
        assert!(Instant::now() < deadline, "profile transition timed out");
        std::thread::yield_now();
    }
}

fn setup(ui: &mut Runtime<State>, key: &str) {
    until(ui, |ui| {
        no_conversation(ui);
        present(ui, key)
    });
    assert_eq!(ui.state.screen, Screen::Onboarding);
    assert!(present(ui, "setup-root"));
    assert!(!present(ui, "opening-profile") && !present(ui, "profile-error"));
}

fn stage(ui: &mut Runtime<State>) {
    until(ui, |ui| {
        assert!(!present(ui, "setup-root"));
        present(ui, "stage-chat")
    });
    assert_eq!(ui.state.screen, Screen::Stage);
    assert!(present(ui, "stage-controls"));
    assert!(!present(ui, "opening-profile") && !present(ui, "profile-error"));
}

fn press(ui: &mut Runtime<State>, key: &str) {
    ui.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view(key);
    });
    ui.frame(DT);
    ui.click(key);
}

fn review(ui: &mut Runtime<State>) {
    setup(ui, "setup-guided");
    press(ui, "setup-all-steps");
    press(ui, "setup-jump-finale");
    setup(ui, "setup-launch");
}

fn quit(ui: &mut Runtime<State>, paths: &ProfilePaths) {
    let lock = std::fs::File::options()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    ui.request_quit(rune::QuitReason::User);
    until(ui, |ui| {
        assert!(!present(ui, "retry-close"));
        if ui.state.runtime_handle().is_some() {
            return false;
        }
        match lock.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(std::fs::TryLockError::Error(error)) => panic!("profile lock: {error}"),
        }
    });
}

#[test]
fn loading_resolves_to_welcome_without_chat_or_stage() {
    let (root, _paths) = profile();
    let mut ui = open(&root);
    setup(&mut ui, "setup-step-welcome");
    assert!(
        ui.accessibility_json()
            .to_string()
            .contains("Welcome to Anima")
    );
    assert!(!present(&ui, "setup-back"));
    assert!(present(&ui, "setup-next") && present(&ui, "setup-skip"));
    ui.key(KeyEvent::from(Key::Escape));
    ui.frame(DT);
    assert!(present(&ui, "setup-step-welcome"));
    no_conversation(&mut ui);
    let h = ui.state.runtime_handle().unwrap();
    assert!(
        run(h.saved_settings::<OnboardingSettings>())
            .unwrap()
            .is_none()
    );
    assert!(run(h.cards()).unwrap().is_empty());
}

#[test]
fn only_a_current_affirmative_decision_can_bypass_welcome() {
    for raw in [
        json!({}),
        json!({"completed": false}),
        json!({"onboarding/v3-draft": {}}),
        json!({"onboarding/v3-completed": false, "onboarding/v3-skipped": false}),
        json!({"onboarding/v1-completed": true, "onboarding/completed": true, "onboarding/skipped": true}),
        json!({"onboarding/v3-draft": {"done": true}, "theme": "dark"}),
    ] {
        let (root, paths) = profile();
        settings(&paths).set(OnboardingSettings::KEY, &raw).unwrap();
        let mut ui = open(&root);
        setup(&mut ui, "setup-step-welcome");
        quit(&mut ui, &paths);
        assert_eq!(
            settings(&paths)
                .get::<Value>(OnboardingSettings::KEY)
                .unwrap(),
            Some(raw)
        );
    }
}

fn selected_relu(ui: &Runtime<State>) -> String {
    let h = ui.state.runtime_handle().unwrap();
    let cards = run(h.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].name, "ReLU");
    let selected = run(h.settings::<CardsSettings>()).unwrap().active_card_id;
    assert!(!selected.is_empty());
    assert_eq!(selected, cards[0].id);
    assert!(run(h.settings::<OnboardingSettings>()).unwrap().completed);
    selected
}

#[test]
fn completed_profiles_restore_the_only_selected_starter() {
    let (root, paths) = profile();
    let mut ui = open(&root);
    review(&mut ui);
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    assert!(!present(&ui, "setup-root"));
    let id = selected_relu(&ui);
    quit(&mut ui, &paths);
    for raw in [
        json!({"onboarding/v3-completed": true}),
        json!({"onboarding/v3-completed": true, "onboarding/v3-skipped": false}),
        json!({"onboarding/v3-completed": true, "onboarding/v3-skipped": true}),
    ] {
        settings(&paths).set(OnboardingSettings::KEY, &raw).unwrap();
        let mut reopened = open(&root);
        stage(&mut reopened);
        assert_eq!(selected_relu(&reopened), id);
        quit(&mut reopened, &paths);
    }
}

#[test]
fn setup_later_survives_reopen_without_creating_a_starter() {
    let (root, paths) = profile();
    let mut ui = open(&root);
    setup(&mut ui, "setup-guided");
    press(&mut ui, "setup-guided");
    setup(&mut ui, "setup-step-triage");
    press(&mut ui, "setup-skip");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    quit(&mut ui, &paths);
    for raw in [
        None,
        Some(json!({"onboarding/v3-skipped": true})),
        Some(json!({"onboarding/v3-completed": false, "onboarding/v3-skipped": true})),
    ] {
        if let Some(flags) = &raw {
            settings(&paths)
                .set(OnboardingSettings::KEY, flags)
                .unwrap();
        }
        let mut reopened = open(&root);
        stage(&mut reopened);
        let h = reopened.state.runtime_handle().unwrap();
        let saved = run(h.settings::<OnboardingSettings>()).unwrap();
        assert!(saved.skipped && !saved.completed);
        if raw.is_none() {
            assert_eq!(saved.draft["currentStep"], "triage");
            assert!(
                !reopened
                    .accessibility_json()
                    .to_string()
                    .contains("Setup saved for later")
            );
            press(&mut reopened, "stage-more");
            press(&mut reopened, "stage-settings");
            press(&mut reopened, "settings-route-area-setup");
            setup(&mut reopened, "setup-step-triage");
            assert!(present(&reopened, "setup-import-card"));
        }
        assert!(run(h.cards()).unwrap().is_empty());
        assert!(
            run(h.settings::<CardsSettings>())
                .unwrap()
                .active_card_id
                .is_empty()
        );
        quit(&mut reopened, &paths);
    }
}

#[test]
fn back_from_reopened_setup_returns_to_settings_without_another_decision() {
    let (root, paths) = profile();
    let mut ui = open(&root);
    setup(&mut ui, "setup-skip");
    press(&mut ui, "setup-skip");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    assert!(
        ui.accessibility_json()
            .to_string()
            .contains("Setup saved for later. Reopen it in Settings → Setup.")
    );
    let h = ui.state.runtime_handle().unwrap();
    let before = run(h.settings::<OnboardingSettings>()).unwrap();
    assert!(before.skipped && !before.completed);
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_decision BEFORE INSERT ON settings
        WHEN NEW.key = 'settings/onboarding' BEGIN SELECT RAISE(ABORT, 'unexpected decision'); END;").unwrap();
    press(&mut ui, "stage-more");
    press(&mut ui, "stage-settings");
    for key in [None, Some(Key::Escape), Some(Key::BrowserBack)] {
        until(&mut ui, |ui| present(ui, "settings-route-area-setup"));
        press(&mut ui, "settings-route-area-setup");
        setup(&mut ui, "setup-step-welcome");
        assert!(present(&ui, "setup-back"));
        if let Some(key) = key {
            ui.key(KeyEvent::from(key));
        } else {
            press(&mut ui, "setup-back");
        }
        until(&mut ui, |ui| present(ui, "settings-search"));
        assert_eq!(ui.state.screen, Screen::Settings);
        assert!(!present(&ui, "setup-root"));
        assert_eq!(run(h.settings::<OnboardingSettings>()).unwrap(), before);
    }
    assert!(run(h.cards()).unwrap().is_empty());
}

#[test]
fn malformed_decisions_offer_retry_without_overwriting_or_opening_chat() {
    let (root, paths) = profile();
    let prior = Profile::open(paths.clone()).unwrap();
    run(async {
        let h = prior.handle();
        h.update::<ChatWindowSettings>(|window| window.placement = ChatWindowPlacement::Free)
            .await
            .unwrap();
        h.update::<ControlStripSettings>(|strip| strip.chat_open = true)
            .await
            .unwrap();
        prior.shutdown().await.unwrap();
    });
    drop(prior);
    for raw in [
        json!({"onboarding/v3-completed": null, "onboarding/v3-skipped": null}),
        json!({"onboarding/v3-completed": "true", "onboarding/v3-skipped": 1}),
        json!({"onboarding/v3-completed": "true", "onboarding/v3-skipped": "true"}),
        json!({"onboarding/v3-completed": 1, "onboarding/v3-skipped": 1}),
        json!({"onboarding/v3-completed": {"value": true}, "onboarding/v3-skipped": [true]}),
        json!({"onboarding/v3-completed": true, "onboarding/v3-skipped": "private-invalid-flag"}),
        json!(["private-invalid-section"]),
    ] {
        settings(&paths).set(OnboardingSettings::KEY, &raw).unwrap();
        let mut ui = open(&root);
        until(&mut ui, |ui| {
            no_conversation(ui);
            assert!(!present(ui, "setup-root"));
            present(ui, "retry-profile")
        });
        assert!(present(&ui, "profile-error") && present(&ui, "quit"));
        assert!(!present(&ui, "opening-profile"));
        assert!(ui.state.runtime_handle().is_none());
        let error = ui.accessibility_json().to_string();
        assert!(
            !error.contains("private-invalid-") && !error.contains(root.path().to_str().unwrap())
        );
        let saved = settings(&paths);
        assert_eq!(
            saved.get::<Value>(OnboardingSettings::KEY).unwrap(),
            Some(raw)
        );
        // Correct only the user's row while the failed opener owns no profile.
        saved
            .set(
                OnboardingSettings::KEY,
                &json!({"onboarding/v3-draft": {
                    "currentStep": "profile", "userName": "Rowan"
                }}),
            )
            .unwrap();
        drop(saved);
        ui.click("retry-profile");
        setup(&mut ui, "setup-user-name");
        assert!(ui.accessibility_json().to_string().contains("Rowan"));
        let h = ui.state.runtime_handle().unwrap();
        assert!(run(h.cards()).unwrap().is_empty());
        assert!(run(h.settings::<ControlStripSettings>()).unwrap().chat_open);
        quit(&mut ui, &paths);
    }
}

#[test]
fn import_library_cannot_open_a_conversation_before_the_first_run_decision() {
    let (root, paths) = profile();
    let prior = Profile::open(paths).unwrap();
    let id = run(async {
        let h = prior.handle();
        let card = h
            .create_card("Rowan", r#"{"name":"Rowan"}"#.into())
            .await
            .unwrap();
        h.update::<OnboardingSettings>(|s| s.draft["currentStep"] = "triage".into())
            .await
            .unwrap();
        prior.shutdown().await.unwrap();
        card.id
    });
    drop(prior);
    let mut ui = open(&root);
    setup(&mut ui, "setup-import-card");
    press(&mut ui, "setup-import-card");
    let row = format!("card-{id}");
    until(&mut ui, |ui| {
        present(ui, &row) && !present(ui, "library-loading")
    });
    press(&mut ui, &row);
    until(&mut ui, |ui| present(ui, "card-chat"));
    press(&mut ui, "card-chat");
    ui.frame(DT);
    assert!(ui.accessibility_json().to_string().contains("Setup Later"));
    assert_eq!(ui.state.screen, Screen::Cards);
    no_conversation(&mut ui);
    let h = ui.state.runtime_handle().unwrap();
    assert!(run(h.sessions()).unwrap().is_empty());
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    setup(&mut ui, "setup-step-triage");
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    setup(&mut ui, "setup-step-welcome");
    let saved = run(h.settings::<OnboardingSettings>()).unwrap();
    assert!(!saved.completed && !saved.skipped);
    assert_eq!(saved.draft["currentStep"], "welcome");
}

#[test]
fn quitting_during_launch_waits_for_the_write_and_keeps_a_failed_review_editable() {
    let (root, paths) = profile();
    let mut ui = open(&root);
    review(&mut ui);
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_launch BEFORE INSERT ON cards
        BEGIN SELECT RAISE(ABORT, 'private-insert-error'); END; BEGIN IMMEDIATE;",
    )
    .unwrap();
    press(&mut ui, "setup-launch");
    ui.request_quit(rune::QuitReason::User);
    ui.frame(DT);
    assert!(ui.state.runtime_handle().is_some());
    db.execute_batch("COMMIT").unwrap();
    setup(&mut ui, "setup-error");
    assert!(present(&ui, "setup-launch"));
    assert!(
        !ui.accessibility_json()
            .to_string()
            .contains("private-insert-error")
    );
    let h = ui.state.runtime_handle().unwrap();
    assert!(run(h.cards()).unwrap().is_empty());
    db.execute_batch("DROP TRIGGER reject_launch").unwrap();
    drop(db);
    press(&mut ui, "setup-launch");
    quit(&mut ui, &paths);
    let mut reopened = open(&root);
    stage(&mut reopened);
    selected_relu(&reopened);
}

#[test]
fn retry_after_a_committed_launch_rereads_the_profile_instead_of_relaunching() {
    let (root, paths) = profile();
    let mut ui = open(&root);
    review(&mut ui);
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    // Fail the next shell snapshot, not the atomic starter transaction. A
    // second Launch would trip the second trigger even before commit_starter.
    db.execute_batch(&format!(
        "CREATE TRIGGER break_snapshot AFTER INSERT ON cards BEGIN
        INSERT OR REPLACE INTO settings (key, value, updated_at) VALUES ('{}', 'false', 0);
        END;",
        ControlStripSettings::KEY
    ))
    .unwrap();
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| {
        no_conversation(ui);
        present(ui, "retry-setup-refresh")
    });
    assert!(!present(&ui, "setup-launch"));
    let selected = selected_relu(&ui);
    db.execute_batch(&format!(
        "DELETE FROM settings WHERE key = '{}';
        CREATE TRIGGER reject_draft BEFORE UPDATE ON settings WHEN NEW.key = '{}'
        BEGIN SELECT RAISE(ABORT, 'another wizard write'); END;",
        ControlStripSettings::KEY,
        OnboardingSettings::KEY
    ))
    .unwrap();
    ui.click("retry-setup-refresh");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    assert_eq!(selected_relu(&ui), selected);
    assert!(!present(&ui, "setup-root") && !present(&ui, "retry-setup-refresh"));
}
