// SPDX-License-Identifier: MIT
//! Exercise the actual profile opener, before any scene can select a screen.
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{Screen, State, preview_app};
use anima_core::settings::{
    CardsSettings, ChatProviderSettings, ChatSettings, ControlStripSettings, GeneralSettings,
    OnboardingSettings, SettingsSection, StageModelSettings, ThemeSettings, UserProfileSettings,
};
use anima_runtime::downloads::{DownloadState, ModelId, ModelSnapshot};
use anima_runtime::settings::{ChatWindowPlacement, ChatWindowSettings};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value as Node;
use rune::{BackGestureEvent, Env, Key, KeyEvent, Mods, Runtime};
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

fn reveal(ui: &mut Runtime<State>, key: &str) {
    ui.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view(key);
    });
    ui.frame(DT);
}

fn press(ui: &mut Runtime<State>, key: &str) {
    reveal(ui, key);
    ui.click(key);
}

fn step(ui: &mut Runtime<State>, step: &str) {
    press(ui, "setup-all-steps");
    press(ui, &format!("setup-jump-{step}"));
    setup(ui, &format!("setup-step-{step}"));
}

fn choose(ui: &mut Runtime<State>, key: &str) {
    press(ui, key);
    ui.frame(DT);
}

fn replace(ui: &mut Runtime<State>, key: &str, value: &str) {
    press(ui, key);
    ui.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    ui.key(KeyEvent::from(Key::Backspace));
    if !value.is_empty() {
        ui.key(KeyEvent::from(Key::Text(value.into())));
    }
    ui.frame(DT);
}

fn node<'a>(tree: &'a Node, key: &str) -> &'a Node {
    fn find<'a>(tree: &'a Node, key: &str) -> Option<&'a Node> {
        if tree.get("key").and_then(Node::as_str) == Some(key) {
            return Some(tree);
        }
        tree.get("children")?
            .as_array()?
            .iter()
            .find_map(|child| find(child, key))
    }
    find(tree, key).unwrap_or_else(|| panic!("missing {key}"))
}

fn has_text(tree: &Node, needle: &str) -> bool {
    ["name", "value"].iter().any(|field| {
        tree.get(field)
            .and_then(Node::as_str)
            .is_some_and(|value| value.contains(needle))
    }) || tree
        .get("children")
        .and_then(Node::as_array)
        .is_some_and(|children| children.iter().any(|child| has_text(child, needle)))
}

#[track_caller]
fn shows(tree: &Node, key: &str, text: &str) {
    assert!(has_text(node(tree, key), text), "{key} should show {text}");
}

#[track_caller]
fn state(tree: &Node, key: &str, value: &str) {
    assert!(
        node(tree, key)
            .get("states")
            .and_then(Node::as_array)
            .is_some_and(|states| states.iter().any(|v| v.as_str() == Some(value))),
        "{key} should be {value}"
    );
}

fn starter(ui: &Runtime<State>) -> Value {
    let h = ui.state.runtime_handle().unwrap();
    let cards = run(h.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    serde_json::from_str(&cards[0].document).unwrap()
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
fn language_requests_preserve_english_fallback_and_retain_exact_codes() {
    let (root, paths) = profile();
    settings(&paths)
        .set(
            OnboardingSettings::KEY,
            &json!({"onboarding/v3-draft": {
                "currentStep": "appearance", "language": "pt-BR"
            }}),
        )
        .unwrap();
    settings(&paths)
        .set(
            ThemeSettings::KEY,
            &json!({"hue": 101.5, "hueDynamic": true}),
        )
        .unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-theme-dark");
    state(&ui.accessibility_json(), "setup-language-en", "unchecked");
    choose(&mut ui, "setup-appearance-options");
    let tree = ui.accessibility_json();
    shows(
        &tree,
        "setup-appearance-choices",
        "11 language preferences, including English",
    );
    shows(
        &tree,
        "setup-appearance-choices",
        "Menus stay in English in this version",
    );
    for (code, name) in [
        ("en", "English"),
        ("ja", "Japanese"),
        ("zh-Hans", "Simplified Chinese"),
        ("ko", "Korean"),
        ("es", "Spanish"),
        ("fr", "French"),
        ("ru", "Russian"),
        ("vi", "Vietnamese"),
        ("id", "Indonesian"),
        ("th", "Thai"),
        ("zh-Hant", "Traditional Chinese"),
    ] {
        let key = format!("setup-language-{code}");
        assert_eq!(
            node(&tree, &key).get("name").and_then(Node::as_str),
            Some(name)
        );
        choose(&mut ui, &key);
        let current = ui.accessibility_json();
        state(&current, &key, "checked");
        shows(
            &current,
            "setup-language-request",
            &format!("Requested language: {name} ({code})"),
        );
    }
    choose(&mut ui, "setup-appearance-options");
    assert!(!present(&ui, "setup-language-th"));
    shows(
        &ui.accessibility_json(),
        "setup-language-request",
        "Traditional Chinese (zh-Hant)",
    );
    step(&mut ui, "finale");
    let h = ui.state.runtime_handle().unwrap();
    assert_eq!(
        run(h.settings::<OnboardingSettings>()).unwrap().draft["language"],
        "zh-Hant"
    );
    assert!(
        run(h.settings::<GeneralSettings>())
            .unwrap()
            .language
            .is_empty()
    );
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    assert_eq!(
        run(h.settings::<GeneralSettings>()).unwrap().language,
        "zh-Hant"
    );
    let theme = run(h.settings::<ThemeSettings>()).unwrap();
    assert!(theme.hue_dynamic);
    assert_eq!(theme.hue, 101.5);
}

#[test]
fn swatches_preview_exact_hues_reset_and_apply_only_on_launch() {
    let (root, paths) = profile();
    settings(&paths)
        .set(
            ThemeSettings::KEY,
            &json!({
                "dark":true, "hue":32.25, "hueDynamic":true, "chromaMultiplier":1.25
            }),
        )
        .unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-guided");
    ui.set_viewport((360., 700.), 1.);
    ui.frame(DT);
    step(&mut ui, "appearance");
    let initial = ui.accessibility_json();
    shows(&initial, "setup-accent-active", "Active accent: Dynamic");
    shows(
        &initial,
        "setup-theme-dark-guide",
        "Light text on dark surfaces",
    );
    shows(
        &initial,
        "setup-theme-light-guide",
        "Dark text on light surfaces",
    );
    shows(&initial, "setup-theme-current", "Keep current theme");
    shows(
        &initial,
        "setup-language-en-guide",
        "only interface language available here",
    );
    shows(&initial, "setup-step-appearance", "Continue to Experience");
    choose(&mut ui, "setup-theme-light");
    choose(&mut ui, "setup-appearance-options");
    choose(&mut ui, "setup-language-ja");
    for (key, label, hue) in [
        ("crimson", "Crimson", 17.58),
        ("coral", "Coral", 16.44),
        ("tangerine", "Tangerine", 41.12),
        ("marigold", "Marigold", 70.08),
        ("amber", "Amber", 86.05),
        ("lemon", "Lemon", 130.85),
        ("lime", "Lime", 131.68),
        ("emerald", "Emerald", 149.21),
        ("mint", "Mint", 162.48),
        ("jade", "Jade", 163.23),
        ("viridian", "Viridian", 184.70),
        ("teal", "Teal", 221.72),
        ("turquoise", "Turquoise", 215.22),
        ("cyan", "Cyan", 220.44),
        ("cerulean", "Cerulean", 262.88),
        ("cobalt", "Cobalt", 259.81),
        ("sapphire", "Sapphire", 276.97),
        ("denim", "Denim", 277.12),
        ("indigo", "Indigo", 293.01),
        ("amethyst", "Amethyst", 302.32),
        ("violet", "Violet", 303.90),
        ("fuchsia", "Fuchsia", 322.90),
        ("magenta", "Magenta", 0.58),
        ("rose", "Rose", 2.17),
    ] {
        let key = format!("setup-accent-{key}");
        choose(&mut ui, &key);
        let swatch = ui
            .elements()
            .into_iter()
            .find(|item| !item.exiting && item.key.as_deref() == Some(key.as_str()))
            .unwrap();
        assert!(
            swatch.visible[3] >= 47.5 && (swatch.rect[2] - swatch.visible[2]).abs() < 0.5,
            "{key} clipped on a phone"
        );
        let selected = ui.accessibility_json();
        assert_eq!(
            node(&selected, &key).get("name").and_then(Node::as_str),
            Some(label)
        );
        state(&selected, &key, "selected");
        shows(
            &selected,
            "setup-accent-active",
            &format!("Active accent: {label} ({hue:.2}°)"),
        );
    }
    let tree = ui.accessibility_json();
    shows(&tree, "setup-accent-reset-guide", "Reset to Anima cyan");
    shows(
        &tree,
        "setup-accent-reset-guide",
        "Language and theme stay on this device",
    );
    choose(&mut ui, "setup-accent-keep");
    shows(
        &ui.accessibility_json(),
        "setup-accent-active",
        "Active accent: Dynamic",
    );
    choose(&mut ui, "setup-accent-reset");
    let reset = ui.accessibility_json();
    state(&reset, "setup-accent-cyan", "selected");
    state(&reset, "setup-theme-light", "checked");
    shows(
        &reset,
        "setup-accent-active",
        "Active accent: Cyan (220.44°)",
    );
    press(&mut ui, "setup-next");
    setup(&mut ui, "setup-step-experience");
    let h = ui.state.runtime_handle().unwrap();
    let draft = run(h.settings::<OnboardingSettings>()).unwrap().draft;
    assert_eq!(draft["themeHue"], 220.44);
    assert_eq!(draft["themeMode"], "light");
    let prior = run(h.settings::<ThemeSettings>()).unwrap();
    assert!(prior.dark && prior.hue_dynamic);
    assert_eq!(prior.hue, 32.25);
    drop(h);
    quit(&mut ui, &paths);
    let mut ui = open(&root);
    setup(&mut ui, "setup-step-experience");
    press(&mut ui, "setup-back");
    setup(&mut ui, "setup-step-appearance");
    shows(
        &ui.accessibility_json(),
        "setup-accent-active",
        "Cyan (220.44°)",
    );
    choose(&mut ui, "setup-appearance-options");
    choose(&mut ui, "setup-accent-emerald");
    step(&mut ui, "finale");
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let h = ui.state.runtime_handle().unwrap();
    let theme = run(h.settings::<ThemeSettings>()).unwrap();
    assert_eq!(theme.hue, 149.21);
    assert!(!theme.hue_dynamic && !theme.dark);
    assert_eq!(theme.chroma_multiplier, 1.25);
    assert_eq!(run(h.settings::<GeneralSettings>()).unwrap().language, "ja");
}

#[test]
fn identity_examples_edit_only_the_intended_profile_lines() {
    let (root, paths) = profile();
    settings(&paths).set(UserProfileSettings::KEY, &json!({
        "name":"Jo", "description":"I teach.\nPronouns: ask me first.", "voiceProfileId":"local-id"
    })).unwrap();
    settings(&paths)
        .set(
            OnboardingSettings::KEY,
            &json!({"onboarding/v3-draft": {
                "currentStep":"profile"
            }}),
        )
        .unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-user-name");
    let original = ui.accessibility_json();
    shows(&original, "setup-user-name-guide", "Your name");
    shows(&original, "setup-user-name-guide", "For example, Alex");
    shows(
        &original,
        "setup-user-bio-guide",
        "Optional. Share a few interests",
    );
    shows(&original, "setup-user-bio-guide", "I teach.");
    shows(
        &original,
        "setup-pronouns",
        "write your own pronouns in About you",
    );
    for (group, labels) in [
        ("setup-pronouns", &["he/him", "she/her", "they/them"][..]),
        (
            "setup-gender",
            &["Male", "Female", "Non-binary", "Prefer not to say"][..],
        ),
        (
            "setup-relationship",
            &[
                "Close friend",
                "Professional assistant",
                "Affectionate partner",
                "Mentor and advisor",
                "Curious apprentice",
            ][..],
        ),
    ] {
        for label in labels {
            shows(&original, group, label);
        }
    }
    shows(&original, "setup-step-profile", "edit or remove it there");
    shows(
        &original,
        "setup-user-prompt-guide",
        "Optional visual description",
    );
    shows(&original, "setup-user-prompt-guide", "not an image request");
    choose(&mut ui, "setup-visual-example");
    shows(
        &ui.accessibility_json(),
        "setup-user-prompt-guide",
        "Short hair, casual clothes and a warm smile.",
    );
    replace(&mut ui, "setup-user-prompt", "Short hair and a blue cap.");
    choose(&mut ui, "setup-pronouns-he");
    choose(&mut ui, "setup-gender-female");
    choose(&mut ui, "setup-relationship-mentor");
    choose(&mut ui, "setup-pronouns-they");
    let edited = ui.accessibility_json();
    state(&edited, "setup-pronouns-they", "checked");
    state(&edited, "setup-pronouns-he", "unchecked");
    state(&edited, "setup-gender-female", "checked");
    state(&edited, "setup-relationship-mentor", "checked");
    let bio = "I teach.\nPronouns: ask me first.\nPronouns: they/them\nGender: Female\nRelationship: Mentor and advisor";
    press(&mut ui, "setup-skip");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let h = ui.state.runtime_handle().unwrap();
    assert!(run(h.cards()).unwrap().is_empty());
    assert_eq!(
        run(h.settings::<OnboardingSettings>()).unwrap().draft["userDescription"],
        bio
    );
    assert_eq!(
        run(h.settings::<UserProfileSettings>())
            .unwrap()
            .description,
        "I teach.\nPronouns: ask me first."
    );
    press(&mut ui, "stage-more");
    press(&mut ui, "stage-settings");
    press(&mut ui, "settings-route-area-setup");
    setup(&mut ui, "setup-step-profile");
    state(&ui.accessibility_json(), "setup-pronouns-they", "checked");
    step(&mut ui, "finale");
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let user = run(h.settings::<UserProfileSettings>()).unwrap();
    assert_eq!(user.name, "Jo");
    assert_eq!(user.description, bio);
    assert_eq!(user.prompt, "Short hair and a blue cap.");
    assert_eq!(user.voice_profile_id, "local-id");
}

#[test]
fn reopened_review_names_the_exact_missing_model_and_saved_interests_without_reusing_a_check() {
    let (root, paths) = profile();
    let stage = json!({"modelId":"profile-default", "catalog":[{
        "id":"amber", "format":"vrm", "name":"Amber", "source":"file",
        "file":"/PRIVATE-location/missing.vrm", "url":"", "vendor":{"secret":"PRIVATE-token"}
    }]});
    settings(&paths)
        .set(StageModelSettings::KEY, &stage)
        .unwrap();
    settings(&paths)
        .set(
            OnboardingSettings::KEY,
            &json!({"onboarding/v3-draft": {
                "currentStep":"vessel", "modules":{"tools":true}
            }}),
        )
        .unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-vessel-browse");
    choose(&mut ui, "setup-vessel-browse");
    setup(&mut ui, "setup-vessel-count");
    let choice = ui
        .elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.key)
        .find(|key| key.starts_with("setup-vessel-pick-"))
        .unwrap();
    choose(&mut ui, &choice);
    step(&mut ui, "tools");
    choose(&mut ui, "setup-tools-files");
    choose(&mut ui, "setup-capability-check");
    setup(&mut ui, "setup-capability-result");
    step(&mut ui, "finale");
    setup(&mut ui, "setup-launch");
    quit(&mut ui, &paths);

    let mut ui = open(&root);
    setup(&mut ui, "setup-review-vessel-missing");
    let review = ui.accessibility_json();
    shows(
        &review,
        "setup-review-vessel",
        "Selected model: Amber · VRM (amber)",
    );
    shows(
        &review,
        "setup-review-vessel-missing",
        "not available on this device",
    );
    shows(
        &review,
        "setup-review-tools",
        "1 of 3 selected. No permissions granted.",
    );
    shows(&review, "setup-review-tools", "Filesystem tools");
    assert!(!review.to_string().contains("PRIVATE-"));
    press(&mut ui, "setup-edit-tools");
    setup(&mut ui, "setup-tools-files");
    state(&ui.accessibility_json(), "setup-tools-files", "checked");
    assert!(!present(&ui, "setup-capability-result"));
    step(&mut ui, "finale");
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let card = starter(&ui);
    let airi = &card["data"]["extensions"]["airi"];
    assert_eq!(airi["active_state"]["displayModelId"], "amber");
    assert_eq!(airi["modules"]["displayModelId"], "amber");
    assert_eq!(airi["generation"]["known"]["allowedTools"], json!([]));
    assert_eq!(
        settings(&paths)
            .get::<Value>(StageModelSettings::KEY)
            .unwrap(),
        Some(stage)
    );
}

#[test]
fn fixed_body_is_independent_of_personality_until_follow_starter_is_requested() {
    let (root, paths) = profile();
    settings(&paths)
        .set(
            OnboardingSettings::KEY,
            &json!({"onboarding/v3-draft": {
                "currentStep":"vessel", "personaCardId":"lupin"
            }}),
        )
        .unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-vessel");
    shows(
        &ui.accessibility_json(),
        "setup-step-vessel",
        "Using the starter model",
    );
    choose(&mut ui, "setup-model-default");
    let fixed = ui.accessibility_json();
    shows(&fixed, "setup-selected-model", "ReLU · Live2D");
    shows(&fixed, "setup-vessel", "preset-live2d-2");
    shows(
        &fixed,
        "setup-step-vessel",
        "does not mean the model is installed",
    );
    choose(&mut ui, "setup-starter-vessel");
    assert!(!present(&ui, "setup-selected-model"));
    state(&ui.accessibility_json(), "setup-model-default", "unchecked");
    choose(&mut ui, "setup-model-aria");
    step(&mut ui, "persona");
    choose(&mut ui, "setup-companion-default");
    step(&mut ui, "vessel");
    let restored = ui.accessibility_json();
    shows(&restored, "setup-selected-model", "Dr. Aria · VRM");
    state(&restored, "setup-model-aria", "checked");
    step(&mut ui, "finale");
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let card = starter(&ui);
    assert_eq!(card["data"]["name"], "ReLU");
    let airi = &card["data"]["extensions"]["airi"];
    assert_eq!(airi["active_state"]["displayModelId"], "preset-vrm-1");
    assert_eq!(airi["modules"]["displayModelId"], "preset-vrm-1");
}

#[test]
fn skipped_hearing_still_discloses_saved_cloud_audio_without_echoing_custom_speech() {
    let (root, paths) = profile();
    settings(&paths).set(OnboardingSettings::KEY, &json!({"onboarding/v3-draft": {
        "currentStep":"hearing", "ttsProvider":"private-custom-account", "sttModel":"private-model",
        "sttProvider":"openai-audio-transcription:private-instance"
    }})).unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-stt-openai");
    step(&mut ui, "finale");
    let inherited = ui.accessibility_json();
    shows(
        &inherited,
        "setup-step-finale",
        "OpenAI receives audio you submit",
    );
    assert!(!has_text(&inherited, "private-instance"));
    press(&mut ui, "setup-edit-hearing");
    setup(&mut ui, "setup-stt-openai");
    choose(&mut ui, "setup-stt-openai");
    assert!(!has_text(&ui.accessibility_json(), "private-model"));
    step(&mut ui, "experience");
    choose(&mut ui, "setup-module-hearing");
    step(&mut ui, "finale");
    let review = ui.accessibility_json();
    shows(
        &review,
        "setup-step-finale",
        "setup skipped, but OpenAI transcription is still selected",
    );
    shows(
        &review,
        "setup-step-finale",
        "OpenAI receives audio you submit",
    );
    shows(
        &review,
        "setup-step-finale",
        "unless you explicitly allow a test",
    );
    shows(
        &review,
        "setup-step-finale",
        "Speech: review the saved account and voice",
    );
    assert!(!has_text(&review, "playback not tested"));
    assert!(!present(&ui, "setup-edit-hearing"));
    assert!(!has_text(&review, "Pocket TTS"));
    assert!(!has_text(&review, "private-custom-account"));
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let h = ui.state.runtime_handle().unwrap();
    let hearing = run(h.settings::<anima_core::settings::HearingSettings>()).unwrap();
    assert_eq!(hearing.active_provider, "openai-audio-transcription");
    assert!(hearing.active_model.is_empty());
}

#[test]
fn quick_review_updates_cloud_disclosures_without_exposing_account_qualifiers() {
    let (root, paths) = profile();
    settings(&paths)
        .set(
            OnboardingSettings::KEY,
            &json!({"onboarding/v3-draft": {
                "currentStep":"finale", "quickStart":true,
                "modules":{"hearing":true, "speech":true, "screen":false, "proactivity":false},
                "sttProvider":"deepgram-transcription:private-listener",
                "ttsProvider":"elevenlabs-native:private-speaker", "ttsVoiceId":"private-voice"
            }}),
        )
        .unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-launch");
    let initial = ui.accessibility_json();
    shows(&initial, "setup-step-finale", "send audio to Deepgram");
    shows(
        &initial,
        "setup-step-finale",
        "ElevenLabs can receive reply text",
    );
    assert!(!has_text(&initial, "private-"));
    assert!(!present(&ui, "setup-edit-screen"));
    assert!(!present(&ui, "setup-edit-check-ins"));

    // A Quick Start review can revisit a guided step without granting microphone access.
    press(&mut ui, "setup-edit-hearing");
    setup(&mut ui, "setup-stt-local");
    choose(&mut ui, "setup-stt-local");
    press(&mut ui, "setup-next");
    setup(&mut ui, "setup-tts-azure");
    choose(&mut ui, "setup-tts-azure");
    step(&mut ui, "finale");
    let revised = ui.accessibility_json();
    shows(&revised, "setup-step-finale", "local Whisper selected");
    shows(
        &revised,
        "setup-step-finale",
        "Azure Speech can receive reply text through the configured Unspeech proxy",
    );
    for stale in [
        "ElevenLabs",
        "Deepgram",
        "private-",
        "transcription not tested",
    ] {
        assert!(!has_text(&revised, stale));
    }
}

#[test]
fn reasoning_shortcuts_select_exact_ids_without_reusing_another_accounts_model() {
    let (root, paths) = profile();
    settings(&paths).set(OnboardingSettings::KEY, &json!({"onboarding/v3-draft": {
        "currentStep":"consciousness", "llmProvider":"openai:custom", "llmModel":"custom-model"
    }})).unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-llm-provider");
    let before = ui.accessibility_json();
    state(&before, "setup-provider-openai", "unchecked");
    shows(&before, "setup-llm-model", "custom-model");
    for (group, id, label) in [
        ("cloud", "google-generative-ai", "Google Gemini"),
        ("cloud", "openai", "OpenAI"),
        ("cloud", "anthropic", "Anthropic"),
        ("cloud", "openrouter-ai", "OpenRouter"),
        ("local", "lm-studio", "LM Studio"),
        ("local", "ollama", "Ollama"),
    ] {
        let key = format!("setup-provider-{id}");
        let container = node(&before, &format!("setup-providers-{group}"));
        assert_eq!(
            node(container, &key).get("name").and_then(Node::as_str),
            Some(label)
        );
        choose(&mut ui, &key);
        let tree = ui.accessibility_json();
        state(&tree, &key, "checked");
        shows(&tree, "setup-llm-provider", id);
        assert!(!has_text(&tree, "custom-model"));
    }
    replace(&mut ui, "setup-llm-model", "chosen-model");
    choose(&mut ui, "setup-provider-ollama");
    step(&mut ui, "finale");
    shows(
        &ui.accessibility_json(),
        "setup-step-finale",
        "connection not tested with the conversation model",
    );
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let h = ui.state.runtime_handle().unwrap();
    let route = run(h.settings::<ChatProviderSettings>()).unwrap();
    assert_eq!(route.active_provider, "ollama");
    assert_eq!(route.active_model, "chosen-model");
}

#[test]
fn screen_and_check_in_summaries_follow_choices_without_granting_capture() {
    let (root, paths) = profile();
    settings(&paths).set(OnboardingSettings::KEY, &json!({"onboarding/v3-draft": {
        "currentStep":"proactivity", "modules":{"screen":true, "proactivity":true},
        "screenWatcherEnabled":false, "heartbeatsEnabled":false, "heartbeatsInterval":5.0, "screenWatcherMode":"muted"
    }})).unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-heartbeats");
    let initial = ui.accessibility_json();
    shows(&initial, "setup-heartbeats", "Check-ins: Off");
    state(&initial, "setup-heartbeats", "unchecked");
    shows(
        &initial,
        "setup-expectations",
        "On demand only. You start conversations.",
    );
    choose(&mut ui, "setup-heartbeats");
    state(
        &ui.accessibility_json(),
        "setup-check-in-minutes-5",
        "checked",
    );
    choose(&mut ui, "setup-check-in-minutes-15");
    let periodic = ui.accessibility_json();
    shows(&periodic, "setup-heartbeats", "Check-ins: On");
    state(&periodic, "setup-heartbeats", "checked");
    shows(&periodic, "setup-expectations", "Periodic check-ins only");
    shows(
        &periodic,
        "setup-expectations",
        "Preferred interval: 15 minutes",
    );
    choose(&mut ui, "setup-heartbeats");
    press(&mut ui, "setup-edit-screen");
    setup(&mut ui, "setup-awareness-review");
    let off = ui.accessibility_json();
    shows(&off, "setup-screen-enabled", "Screen interest: Off");
    state(&off, "setup-screen-enabled", "unchecked");
    shows(&off, "setup-expectations", "On demand only");
    assert!(!has_text(node(&off, "setup-expectations"), "Commentary:"));
    choose(&mut ui, "setup-screen-enabled");
    choose(&mut ui, "setup-screen-interval-5000");
    let screen = ui.accessibility_json();
    shows(&screen, "setup-screen-enabled", "Screen interest: On");
    state(&screen, "setup-screen-enabled", "checked");
    shows(&screen, "setup-awareness-review", "Review access");
    assert!(!present(&ui, "setup-awareness-list"));
    shows(
        &screen,
        "setup-step-screen",
        "remove passwords and banking details",
    );
    shows(
        &screen,
        "setup-expectations",
        "Preferred screen interval: 5000 ms",
    );
    shows(&screen, "setup-expectations", "Screen preferences only");
    shows(
        &screen,
        "setup-expectations",
        "Quiet awareness: no spoken or visible comments",
    );
    shows(&screen, "setup-screen-ocr-guide", "Read text only");
    shows(
        &screen,
        "setup-screen-moondream-guide",
        "Roughly 2 GB of video memory",
    );
    shows(
        &screen,
        "setup-screen-external-guide",
        "does not share any screen content",
    );
    shows(
        &screen,
        "setup-step-screen",
        "does not install a model, collect background images or turn on analysis",
    );
    shows(
        &screen,
        "setup-screen-both-guide",
        "spoken reaction with a text bubble",
    );
    choose(&mut ui, "setup-screen-both");
    choose(&mut ui, "setup-screen-muted");
    shows(
        &ui.accessibility_json(),
        "setup-expectations",
        "Quiet awareness: no spoken or visible comments",
    );
    for (mode, label, summary) in [
        ("both", "Voice and bubbles", "voice and text bubbles"),
        ("bubble", "Text bubbles only", "text bubbles only"),
        ("voice", "Voice only", "voice only"),
    ] {
        let key = format!("setup-screen-{mode}");
        choose(&mut ui, &key);
        let selected = ui.accessibility_json();
        shows(&selected, &key, label);
        state(&selected, &key, "checked");
        shows(
            &selected,
            "setup-expectations",
            &format!("Commentary: {summary}."),
        );
    }
    for (option, tier) in [
        ("external", "external"),
        ("ocr", "lightweight"),
        ("moondream", "moondream"),
    ] {
        let key = format!("setup-screen-{option}");
        choose(&mut ui, &key);
        state(&ui.accessibility_json(), &key, "checked");
        press(&mut ui, "setup-next");
        setup(&mut ui, "setup-heartbeats");
        let h = ui.state.runtime_handle().unwrap();
        assert_eq!(
            run(h.settings::<OnboardingSettings>()).unwrap().draft["screenWatcherTier"],
            tier
        );
        press(&mut ui, "setup-edit-screen");
        setup(&mut ui, &key);
    }
    let restored = ui.accessibility_json();
    state(&restored, "setup-screen-ocr", "unchecked");
    state(&restored, "setup-screen-interval-5000", "checked");
    press(&mut ui, "setup-edit-check-ins");
    setup(&mut ui, "setup-heartbeats");
    choose(&mut ui, "setup-heartbeats");
    let both = ui.accessibility_json();
    shows(
        &both,
        "setup-expectations",
        "Periodic check-ins and screen preferences",
    );
    shows(&both, "setup-expectations", "Commentary: voice only");
    shows(
        &both,
        "setup-expectations",
        "No background check-ins or screen capture",
    );
    step(&mut ui, "finale");
    let review = ui.accessibility_json();
    shows(
        &review,
        "setup-expectations",
        "Preferred interval: 15 minutes",
    );
    shows(
        &review,
        "setup-expectations",
        "Preferred screen interval: 5000 ms",
    );
    shows(
        &review,
        "setup-expectations",
        "No background check-ins or screen capture",
    );
    shows(&review, "setup-expectations", "access is never saved");
    assert!(!present(&ui, "setup-awareness-review"));
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let card = starter(&ui);
    let data = &card["data"]["extensions"]["airi"];
    assert_eq!(data["heartbeats"]["enabled"], true);
    assert_eq!(data["heartbeats"]["intervalMinutes"], 15.0);
    let watching = &data["screenWatching"];
    assert_eq!(watching["deliveryMode"], "tts_only");
    assert_eq!(watching["captureIntervalMs"], 5000.0);
    assert_eq!(watching["vlmTier"], "moondream");
    assert_eq!(watching["enabled"], false);
    assert_eq!(watching["enableVlm"], false);
    assert!(watching.get("sourceId").is_none());
}

#[test]
fn reopening_setup_keeps_later_profile_changes_when_adding_an_example() {
    let (root, paths) = profile();
    settings(&paths)
        .set(
            OnboardingSettings::KEY,
            &json!({"onboarding/v3-draft": {
                "currentStep":"profile", "userPrompt":""
            }}),
        )
        .unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-user-name");
    press(&mut ui, "setup-skip");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let handle = ui.state.runtime_handle().unwrap();
    run(handle.update::<UserProfileSettings>(|user| {
        user.name = "Tess".into();
        user.description = "Preserve my new bio.".into();
        user.prompt = "The wizard already has a deliberate clear.".into();
    }))
    .unwrap();
    press(&mut ui, "stage-more");
    press(&mut ui, "stage-settings");
    press(&mut ui, "settings-route-area-setup");
    setup(&mut ui, "setup-step-profile");
    let profile = ui.accessibility_json();
    shows(&profile, "setup-user-name", "Tess");
    shows(&profile, "setup-user-bio", "Preserve my new bio.");
    assert!(!has_text(&profile, "already has a deliberate clear"));
    choose(&mut ui, "setup-pronouns-she");
    step(&mut ui, "finale");
    shows(
        &ui.accessibility_json(),
        "setup-greeting-text",
        "Good morning, Tess!",
    );
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let user = run(handle.settings::<UserProfileSettings>()).unwrap();
    assert_eq!(user.description, "Preserve my new bio.\nPronouns: she/her");
    assert!(user.prompt.is_empty());
}

fn edit_profile_after_setup_later(root: &TempDir, paths: &ProfilePaths) -> Runtime<State> {
    let repo = settings(paths);
    repo.set(
        UserProfileSettings::KEY,
        &json!({"description":"Original bio.", "prompt":"Original visual description."}),
    )
    .unwrap();
    repo.set(
        OnboardingSettings::KEY,
        &json!({"onboarding/v3-draft":{"currentStep":"profile"}}),
    )
    .unwrap();
    drop(repo);
    let mut ui = open(root);
    setup(&mut ui, "setup-step-profile");
    shows(
        &ui.accessibility_json(),
        "setup-user-prompt",
        "Original visual description.",
    );
    replace(&mut ui, "setup-user-prompt", "");
    press(&mut ui, "setup-skip");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    press(&mut ui, "stage-more");
    press(&mut ui, "stage-settings");
    press(&mut ui, "settings-route-user-profile");
    until(&mut ui, |ui| present(ui, "user-profile-description"));
    replace(&mut ui, "user-profile-description", "My latest bio.");
    ui
}

fn save_profile_and_reenter_setup(ui: &mut Runtime<State>) {
    let handle = ui.state.runtime_handle().unwrap();
    std::thread::scope(|scope| {
        // Hold the writer, not SQLite: an unfenced Setup read can still return
        // the old biography. Unwinding drops the release sender before joining.
        let (entered, ready) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        scope.spawn(move || {
            run(handle.update::<GeneralSettings>(move |_| {
                entered.send(()).unwrap();
                let _ = resume.recv();
            }))
            .unwrap();
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        choose(ui, "user-profile-save");
        let saving = ui.accessibility_json();
        shows(&saving, "user-profile-save", "Saving…");
        state(&saving, "user-profile-save", "disabled");
        press(ui, "settings-back");
        until(ui, |ui| present(ui, "settings-route-area-setup"));
        press(ui, "settings-route-area-setup");
        setup(ui, "setup-root");
        assert!(present(ui, "setup-await-profile-save"));
        for key in [
            "setup-user-bio",
            "setup-pronouns-they",
            "setup-skip",
            "setup-all-steps",
            "setup-next",
        ] {
            assert!(
                !present(ui, key),
                "{key} was available before the save receipt"
            );
        }
        release.send(()).unwrap();
    });
    setup(ui, "setup-step-profile");
    assert!(!present(ui, "setup-await-profile-save"));
    assert!(
        present(ui, "setup-visual-example"),
        "replaced an authored blank"
    );
}

#[test]
fn setup_waits_for_the_profile_save_before_an_example_can_become_authored() {
    let (root, paths) = profile();
    let mut ui = edit_profile_after_setup_later(&root, &paths);
    save_profile_and_reenter_setup(&mut ui);
    shows(&ui.accessibility_json(), "setup-user-bio", "My latest bio.");
    let handle = ui.state.runtime_handle().unwrap();
    let accepted = run(handle.settings::<UserProfileSettings>()).unwrap();
    assert_eq!(accepted.description, "My latest bio.");
    assert_eq!(accepted.prompt, "Original visual description.");
    choose(&mut ui, "setup-pronouns-they");
    step(&mut ui, "finale");
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let user = run(handle.settings::<UserProfileSettings>()).unwrap();
    assert_eq!(user.description, "My latest bio.\nPronouns: they/them");
    assert!(user.prompt.is_empty());
}

#[test]
fn rejected_profile_save_unblocks_setup_and_rereads_without_an_invalidation() {
    let (root, paths) = profile();
    let mut ui = edit_profile_after_setup_later(&root, &paths);
    // Simulate a missed invalidation. Neither the cached setup value nor the
    // rejected editor text is the biography now present in storage.
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let key = UserProfileSettings::KEY;
    db.execute_batch(&format!(
        "UPDATE settings SET value = json_set(value, '$.description', 'Other saved bio.') WHERE key = '{key}';
         CREATE TRIGGER reject_profile BEFORE UPDATE ON settings WHEN NEW.key = '{key}'
         BEGIN SELECT RAISE(ABORT, 'private-rejection'); END;"
    ))
    .unwrap();
    save_profile_and_reenter_setup(&mut ui);
    let tree = ui.accessibility_json();
    shows(&tree, "app-notice", "Open Your profile to retry");
    assert!(!has_text(&tree, "private-rejection"));
    shows(&tree, "setup-user-bio", "Other saved bio.");
    choose(&mut ui, "setup-pronouns-they");
    step(&mut ui, "finale");
    let handle = ui.state.runtime_handle().unwrap();
    let draft = run(handle.settings::<OnboardingSettings>()).unwrap().draft;
    assert_eq!(
        draft["userDescription"],
        "Other saved bio.\nPronouns: they/them"
    );
    assert_eq!(draft["userPrompt"], "");
    let user = run(handle.settings::<UserProfileSettings>()).unwrap();
    assert_eq!(user.description, "Other saved bio.");
    assert_eq!(user.prompt, "Original visual description.");
}

#[test]
fn finishing_the_whisper_cache_check_keeps_continue_in_reach() {
    let (root, paths) = profile();
    settings(&paths)
        .set(
            OnboardingSettings::KEY,
            &json!({"onboarding/v3-draft": {
                "currentStep":"hearing", "sttProvider":"whisper-local",
                "modules":{"hearing":true, "speech":true}
            }}),
        )
        .unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "model-whisper-review");
    // Deliver the empty-cache result precisely between revealing Continue and
    // clicking it, without racing the initial observer or scrolling a second time.
    let receipt = |ui: &mut Runtime<State>, state| {
        ui.update(move |s, _| {
            s.preview_model_snapshot(ModelSnapshot {
                id: ModelId::Whisper,
                revision: u64::MAX,
                verified: false,
                state,
            });
        });
        ui.frame(DT);
    };
    receipt(&mut ui, DownloadState::Checking);
    state(
        &ui.accessibility_json(),
        "model-whisper-checking",
        "disabled",
    );
    reveal(&mut ui, "setup-next");
    receipt(&mut ui, DownloadState::Idle);
    assert!(present(&ui, "model-whisper-review"));
    ui.click("setup-next");
    setup(&mut ui, "setup-step-speech");
}

#[test]
fn guided_sections_explain_their_actual_choices_and_resolve_counts() {
    fn clean_text(tree: &Node) {
        if let Some(name) = tree.get("name").and_then(Node::as_str) {
            assert_eq!(name, name.trim());
            assert!(!name.contains(['{', '}']), "unresolved template: {name}");
        }
        if let Some(children) = tree.get("children").and_then(Node::as_array) {
            for child in children {
                clean_text(child);
            }
        }
    }
    let (root, paths) = profile();
    settings(&paths)
        .set(
            OnboardingSettings::KEY,
            &json!({"onboarding/v3-draft": {
                "experienceArchetype":"swiss-army", "modules":{"screen":true}
            }}),
        )
        .unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-guided");
    let welcome = ui.accessibility_json();
    shows(
        &welcome,
        "setup-quick-start-guide",
        "voice and pacing if included",
    );
    assert!(has_text(&welcome, "Anima Companion Setup"));
    choose(&mut ui, "setup-all-steps");
    shows(&ui.accessibility_json(), "setup-picker", "19");
    choose(&mut ui, "setup-all-steps");
    for (index, (id, detail)) in [
        ("welcome", "Voice needs a configured engine"),
        (
            "triage",
            "Local storage does not make a cloud provider offline",
        ),
        ("appearance", "only interface language available here"),
        (
            "experience",
            "These switches choose setup pages, not permissions",
        ),
        (
            "profile",
            "profile can be sent to the conversation provider",
        ),
        ("vessel", "Models are not downloaded during setup"),
        ("consciousness", "Saving an ID does not test the connection"),
        ("persona", "personality and opening greetings"),
        ("hearing", "microphone stays off"),
        ("speech", "does not download a model or start playback"),
        ("thinking", "does not run a speed test or save this number"),
        ("emotions", "ACTOR marker identifies the character"),
        ("vision", "Chat currently uses the conversation model"),
        ("screen", "never grants screen access"),
        ("proactivity", "does not run automatic check-ins"),
        ("artistry", "image generation is disabled"),
        ("memory", "Review or delete entries in Memory"),
        ("tools", "does not launch a process"),
        ("finale", "Nothing is created until you launch"),
    ]
    .into_iter()
    .enumerate()
    {
        if index > 0 {
            press(&mut ui, "setup-next");
            setup(&mut ui, &format!("setup-step-{id}"));
        }
        if id == "appearance" {
            choose(&mut ui, "setup-appearance-options");
        }
        let current = ui.accessibility_json();
        shows(
            &current,
            "setup-progress",
            &format!("Step {} of 19", index + 1),
        );
        let page = node(&current, &format!("setup-step-{id}"));
        assert!(has_text(page, detail), "missing {id} guidance");
        clean_text(page);
        match id {
            "appearance" => {
                shows(page, "setup-accent-active", "Active accent: Cyan (220.44°)");
                shows(page, "setup-appearance-choices", "11 language preferences");
            }
            "hearing" => {
                shows(page, "setup-stt-local-guide", "local GGML file");
                shows(page, "setup-stt-openai-guide", "audio you submit to OpenAI");
            }
            "speech" => {
                shows(page, "setup-tts-kokoro-guide", "installed model");
                shows(page, "setup-tts-preview", "Listen to voice sample");
                shows(
                    page,
                    "setup-tts-azure-guide",
                    "through the configured Unspeech proxy",
                );
                shows(
                    page,
                    "setup-tts-elevenlabs-guide",
                    "sends text to ElevenLabs",
                );
                assert!(has_text(page, "Edge TTS isn't available in this version"));
                shows(
                    page,
                    "setup-tts-pocket-guide",
                    "Pocket playback is unavailable",
                );
                shows(page, "setup-tts-moss-guide", "Moss playback is unavailable");
                assert!(has_text(page, "adjust pitch and rate in Voice settings"));
                assert!(has_text(
                    page,
                    "Try a voice to play a sample with your saved settings"
                ));
            }
            "thinking" => {
                shows(page, "setup-pacing-snappy-guide", "under 800 ms");
                shows(page, "setup-pacing-balanced-guide", "800 to 2500 ms");
                shows(page, "setup-pacing-deep-guide", "more than 2500 ms");
                assert!(has_text(page, "not a guarantee of how fast"));
            }
            "emotions" => {
                assert!(has_text(page, "reads the emotion name in lowercase"));
                assert!(has_text(page, "<|ACT:emotion=\"Happy\"|> requests happy"));
                assert!(has_text(page, "Ordinary prose is not converted into cues"));
                assert!(has_text(page, "for the cues that follow in the same reply"));
                shows(page, "setup-expression-examples", "not a live preview");
                for example in ["Happy", "Flustered", "Contemplating"] {
                    shows(page, "setup-expression-examples", example);
                }
            }
            "memory" => {
                shows(
                    page,
                    "setup-memory-journal-guide",
                    "add or delete entries, not rewrite them",
                );
                shows(
                    page,
                    "setup-memory-lifetime-guide",
                    "relationship milestones",
                );
                shows(
                    page,
                    "setup-memory-dream-guide",
                    "does not schedule background work",
                );
                choose(&mut ui, "setup-memory-days-1");
                shows(
                    &ui.accessibility_json(),
                    "setup-step-memory",
                    "Preferred context: 1 day of daily summaries",
                );
                choose(&mut ui, "setup-memory-days-7");
                shows(
                    &ui.accessibility_json(),
                    "setup-step-memory",
                    "Preferred context: 7 days of daily summaries. This is not a deletion schedule.",
                );
                choose(&mut ui, "setup-memory-journal");
            }
            "tools" => {
                shows(page, "setup-tool-count", "Tool interests: 0 of 3 selected");
                shows(
                    page,
                    "setup-tools-files-guide",
                    "does not let an MCP server read files or run scripts",
                );
                shows(
                    page,
                    "setup-tools-motion-guide",
                    "does not provide a motion generator",
                );
                choose(&mut ui, "setup-tools-files");
                choose(&mut ui, "setup-tools-motion");
                shows(
                    &ui.accessibility_json(),
                    "setup-tool-count",
                    "Tool interests: 2 of 3 selected. No permissions granted.",
                );
            }
            _ => {}
        }
    }
    press(&mut ui, "setup-launch");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    let card = starter(&ui);
    let airi = &card["data"]["extensions"]["airi"];
    assert_eq!(airi["shortTermMemory"]["windowSize"], 7.0);
    assert_eq!(airi["textJournal"]["injectJournalContext"], false);
    assert_eq!(airi["generation"]["known"]["allowedTools"], json!([]));
}

#[test]
fn preview_changes_with_the_starter_then_matches_the_saved_opening() {
    let (root, paths) = profile();
    settings(&paths)
        .set(UserProfileSettings::KEY, &json!({"name":"Jules"}))
        .unwrap();
    settings(&paths)
        .set(
            OnboardingSettings::KEY,
            &json!({"onboarding/v3-draft": {
                "currentStep":"persona"
            }}),
        )
        .unwrap();
    let mut ui = open(&root);
    setup(&mut ui, "setup-companion-lupin");
    shows(
        &ui.accessibility_json(),
        "setup-greeting-text",
        "Good morning, Jules!",
    );
    choose(&mut ui, "setup-companion-lupin");
    let text = "[nods] I've been watching the perimeter. All is secure, Jules.";
    shows(&ui.accessibility_json(), "setup-greeting-text", text);
    step(&mut ui, "finale");
    let review = ui.accessibility_json();
    shows(&review, "setup-greeting-title", "Opening dialogue preview");
    shows(&review, "setup-greeting-text", text);
    shows(&review, "setup-launch", "Launch Anima Stage");
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    press(&mut ui, "setup-launch");
    setup(&mut ui, "setup-saving");
    assert!(!present(&ui, "setup-launch"));
    shows(
        &ui.accessibility_json(),
        "setup-saving",
        "Launching your companion",
    );
    db.execute_batch("COMMIT").unwrap();
    until(&mut ui, |ui| present(ui, "stage-chat"));
    assert_eq!(starter(&ui)["data"]["first_mes"], text);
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
    // Break the active-session read on the next profile refresh. Window and
    // strip preferences are now read only on initial open. A second Launch
    // would trip the second trigger even before commit_starter.
    db.execute_batch(&format!(
        "CREATE TRIGGER break_snapshot AFTER INSERT ON cards BEGIN
        INSERT OR REPLACE INTO settings (key, value, updated_at) VALUES ('{}', 'false', 0);
        END;",
        ChatSettings::KEY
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
        ChatSettings::KEY,
        OnboardingSettings::KEY
    ))
    .unwrap();
    ui.click("retry-setup-refresh");
    until(&mut ui, |ui| present(ui, "stage-chat"));
    assert_eq!(selected_relu(&ui), selected);
    assert!(!present(&ui, "setup-root") && !present(&ui, "retry-setup-refresh"));
}
