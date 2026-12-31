// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{Screen, State, preview_app, test_app, test_app_with_runtime};
use anima_core::settings::{GeneralSettings, OnboardingSettings, SettingsSection, ThemeSettings};
use anima_runtime::{ProfilePaths, Runtime, providers::ProviderEdit};
use anima_store::{Database, SettingsRepo};
use rune::{BackGestureEvent, Env, Key, KeyEvent, rune_json::Value};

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

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn settings_search(ui: &mut rune::Runtime<State>, query: &str, result: &str) {
    ui.key(KeyEvent::from(Key::Command('k')));
    ui.frame(0.);
    ui.key(KeyEvent::from(Key::Text(query.into())));
    settle(ui, |ui| visible(ui, result));
}

fn open_provider_result(ui: &mut rune::Runtime<State>, id: &str, model: &str) {
    let key = format!("settings-search-result-prov-{id}:");
    let results = ui.accessibility_json();
    let hit = node(&results, &key).unwrap();
    assert_eq!(hit.get("name").and_then(Value::as_str), Some(id));
    assert!(hit.to_string().contains(model));
    ui.click(&key);
    settle(ui, |ui| visible(ui, "provider-editor-account"));
    assert_eq!(ui.state.screen, Screen::Providers);
    let tree = ui.accessibility_json();
    let editor = node(&tree, "provider-editor").unwrap();
    assert_eq!(
        node(editor, "provider-editor-account")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some(format!("Provider: {id}:*").as_str())
    );
    let input = node(node(editor, "provider-model").unwrap(), "input").unwrap();
    assert_eq!(input.get("value").and_then(Value::as_str), Some(model));
}

#[test]
fn live_settings_results_open_kira_and_the_saved_openai_model() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let profile = Runtime::open(paths.clone()).unwrap();
    anima_store::CardRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap())
        .insert("c1", r#"{"name":"Kira"}"#, "Kira")
        .unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let size = (1200., 1400.);
    let mut ui = test_app_with_runtime("settings", size, profile)
        .headless_runtime_with_on_ready(size, Env::default());
    ui.frame(0.);
    let h = ui.state.runtime_handle().unwrap();
    executor
        .block_on(h.save_provider(ProviderEdit {
            id: "openai".into(),
            model: "gpt-test".into(),
            enabled: true,
            ..Default::default()
        }))
        .unwrap();
    settings_search(&mut ui, "kira", "settings-search-result-card-c1");
    assert_eq!(
        node(&ui.accessibility_json(), "settings-search-result-card-c1")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Kira")
    );
    ui.click("settings-search-result-card-c1");
    settle(&mut ui, |ui| visible(ui, "card-detail"));
    assert_eq!(ui.state.screen, Screen::Cards);
    assert_eq!(
        node(&ui.accessibility_json(), "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("Kira")
    );
    ui.key(KeyEvent::from(Key::BrowserBack));
    settle(&mut ui, |ui| {
        ui.presented_focus_key() == Some("settings-search")
    });
    settings_search(&mut ui, "openai", "settings-search-result-prov-openai:");
    open_provider_result(&mut ui, "openai", "gpt-test");
}

#[test]
fn settings_search_opens_the_character_after_the_two_hundredth_row() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let profile = Runtime::open(paths.clone()).unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    // All timestamps tie. Only the row identity separates the last two records.
    db.execute_batch(
        r#"
        insert into cards(rowid,id,name,document,created_at,updated_at) values
            (8,'c2','ZedBeyond','{"name":"ZedBeyond"}',1,100),
            (9,'c1','Kira','{"name":"Kira"}',1,100);
        with recursive ranks(n) as (values(10) union all select n+1 from ranks where n < 208)
        insert into cards(rowid,id,name,document,created_at,updated_at)
            select n, 'other-' || n, 'Other', '{"name":"Other"}', 1, 100 from ranks;
    "#,
    )
    .unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let h = profile.handle();
    executor.block_on(async {
        let first = h.cards_page(200, None).await.unwrap();
        assert_eq!(first.records.len(), 200);
        assert_eq!(first.records.last().unwrap().id, "c1");
        let cursor = first.next.unwrap();
        assert_eq!((cursor.updated_at, cursor.row_id), (100, 9));
        let last = h.cards_page(200, Some(cursor)).await.unwrap();
        assert_eq!(last.records.len(), 1);
        assert_eq!(last.records[0].id, "c2");
        assert!(last.next.is_none());
    });
    let size = (1200., 1400.);
    let mut ui = test_app_with_runtime("settings", size, profile)
        .headless_runtime_with_on_ready(size, Env::default());
    ui.frame(0.);
    settings_search(&mut ui, "zedbeyond", "settings-search-result-card-c2");
    ui.click("settings-search-result-card-c2");
    settle(&mut ui, |ui| visible(ui, "card-detail"));
    assert_eq!(ui.state.screen, Screen::Cards);
    assert_eq!(
        node(&ui.accessibility_json(), "card-detail")
            .unwrap()
            .get("name")
            .and_then(Value::as_str),
        Some("ZedBeyond")
    );
}

#[test]
fn provider_back_discards_the_decoy_edit_before_opening_the_literal_reserved_id() {
    let size = (1200., 1400.);
    let mut ui = test_app("settings", size).headless_runtime(size, Env::default());
    ui.frame(0.);
    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for (id, model) in [("acme&", "decoy-model"), ("acme&?rival", "special-model")] {
        executor
            .block_on(h.save_provider(ProviderEdit {
                id: id.into(),
                model: model.into(),
                enabled: true,
                ..Default::default()
            }))
            .unwrap();
    }
    let target = "settings-search-result-prov-acme&?rival:";
    settings_search(&mut ui, "acme", target);
    open_provider_result(&mut ui, "acme&", "decoy-model");
    ui.click("provider-model");
    ui.key(KeyEvent::from(Key::Text("-unsaved".into())));
    ui.frame(0.);
    ui.key(KeyEvent::from(Key::BrowserBack));
    ui.frame(0.);
    ui.repeat_key(Key::BrowserBack.into());
    ui.frame(0.);
    assert!(
        node(&ui.accessibility_json(), "provider-model")
            .unwrap()
            .to_string()
            .contains("-unsaved")
    );
    ui.key(KeyEvent::from(Key::BrowserBack));
    settle(&mut ui, |ui| {
        visible(ui, "providers-new") && !visible(ui, "provider-editor")
    });
    ui.key(KeyEvent::from(Key::BrowserBack));
    settle(&mut ui, |ui| {
        ui.presented_focus_key() == Some("settings-search")
    });
    settings_search(&mut ui, "acme", target);
    open_provider_result(&mut ui, "acme&?rival", "special-model");
    let saved = executor.block_on(h.providers()).unwrap();
    assert_eq!(
        saved.iter().find(|p| p.id == "acme&").unwrap().model,
        "decoy-model"
    );
}

fn painted(ui: &rune::Runtime<State>, key: &str) -> rune::Color {
    ui.elements()
        .into_iter()
        .find(|node| !node.exiting && node.key.as_deref() == Some(key))
        .and_then(|node| node.effective_fill)
        .unwrap_or_else(|| panic!("missing painted {key}"))
}

fn seed_stage(root: &tempfile::TempDir) -> SettingsRepo {
    let paths = ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let settings = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    settings
        .set(
            OnboardingSettings::KEY,
            &serde_json::json!({"onboarding/v3-skipped": true}),
        )
        .unwrap();
    settings
}

#[test]
fn startup_paints_dark_while_loading_then_uses_the_stored_light_stage() {
    let root = tempfile::tempdir().unwrap();
    seed_stage(&root)
        .set(
            ThemeSettings::KEY,
            &serde_json::json!({"dark":false, "hue":220.44}),
        )
        .unwrap();
    let mut ui = preview_app(root.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.);
    assert!(visible(&ui, "opening-profile"));
    assert!(ui.elements().iter().any(|el| {
        el.visible[2] >= SIZE.0
            && el.visible[3] >= SIZE.1
            && el
                .effective_fill
                .is_some_and(|fill| fill.luminance() < 0.02)
    }));
    settle(&mut ui, |ui| visible(ui, "stage-backdrop"));
    assert!(painted(&ui, "stage-backdrop").luminance() > 0.9);
    assert_eq!(ui.state.screen, Screen::Stage);
}

#[test]
fn isolated_preview_does_not_offer_desktop_login_registration() {
    let root = tempfile::tempdir().unwrap();
    seed_stage(&root);
    let mut ui = preview_app(root.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    settle(&mut ui, |ui| visible(ui, "stage-backdrop"));
    ui.update(|s, _| s.navigate(Screen::Settings));
    settle(&mut ui, |ui| {
        node(&ui.accessibility_json(), "general-login-status")
            .and_then(|status| status.get("name"))
            .and_then(Value::as_str)
            == Some("Launch at login is unavailable for this app or profile.")
    });
    assert!(!visible(&ui, "general-login"));
    assert!(!visible(&ui, "general-login-retry"));
}

#[test]
fn narrow_hearing_review_can_be_declined_without_starting_a_transfer() {
    let size = (390., 844.);
    let mut ui = test_app("onboarding-hearing-review", size).headless_runtime(size, Env::default());
    settle(&mut ui, |ui| {
        ["model-whisper-start", "model-whisper-decline"]
            .iter()
            .all(|&key| {
                ui.elements().iter().any(|el| {
                    el.key.as_deref() == Some(key)
                        && !el.exiting
                        && !el.disabled
                        && el.visible[2] >= 44.
                        && el.visible[3] >= 44.
                })
            })
    });
    ui.click("model-whisper-decline");
    settle(&mut ui, |ui| visible(ui, "model-whisper-review"));
    assert!(!visible(&ui, "model-whisper-start"));
    assert!(!visible(&ui, "model-whisper-cancel"));
    assert!(!visible(&ui, "model-whisper-error"));
}

#[test]
fn malformed_preferences_keep_the_stage_safe_until_an_explicit_clean_retry() {
    let root = tempfile::tempdir().unwrap();
    let theme = serde_json::json!({"dark":"private-invalid-theme"});
    let general = serde_json::json!({"language":false, "disableTransitions":"false"});
    let rows = seed_stage(&root);
    rows.set(ThemeSettings::KEY, &theme).unwrap();
    rows.set(GeneralSettings::KEY, &general).unwrap();
    drop(rows);
    let mut ui = preview_app(root.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready(SIZE, Env::new(false, 1.));
    settle(&mut ui, |ui| visible(ui, "stage-chat"));
    assert!(visible(&ui, "app-notice"));
    assert!(painted(&ui, "stage-backdrop").luminance() < 0.02);
    assert!(ui.reduced_motion());
    ui.update(|s, _| s.navigate(Screen::Settings));
    ui.frame(0.);
    let tree = ui.accessibility_json().to_string();
    assert!(visible(&ui, "general-load-error") && visible(&ui, "general-retry"));
    assert!(tree.contains("Using system default. Interface: English only."));
    assert!(!tree.contains("private-invalid-theme"));
    ui.update(|s, _| s.navigate(Screen::Appearance));
    ui.frame(0.);
    assert!(visible(&ui, "appearance-load-error"));
    let save_disabled = |ui: &rune::Runtime<State>| {
        ui.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("appearance-save") && !e.exiting)
            .unwrap()
            .disabled
    };
    assert!(save_disabled(&ui));
    assert!(painted(&ui, "appearance-page").luminance() < 0.02);
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let rows = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    assert_eq!(
        rows.get::<serde_json::Value>(ThemeSettings::KEY).unwrap(),
        Some(theme)
    );
    assert_eq!(
        rows.get::<serde_json::Value>(GeneralSettings::KEY).unwrap(),
        Some(general.clone())
    );
    rows.set(ThemeSettings::KEY, &serde_json::json!({"dark":false}))
        .unwrap();
    ui.click("appearance-retry");
    settle(&mut ui, |ui| visible(ui, "appearance-dark"));
    assert!(
        ui.accessibility_json()
            .to_string()
            .contains("Dark mode · Off")
    );
    assert!(painted(&ui, "appearance-page").luminance() > 0.9);
    // A clean load alone is not an instruction to write. Save a different
    // preference and verify that the late brightness, not the default, survives.
    assert!(save_disabled(&ui));
    ui.click("appearance-dynamic");
    ui.frame(0.);
    assert!(!save_disabled(&ui));
    ui.click("appearance-save");
    settle(&mut ui, |ui| visible(ui, "appearance-saved"));
    let saved = rows
        .get::<ThemeSettings>(ThemeSettings::KEY)
        .unwrap()
        .unwrap();
    assert!(!saved.dark && saved.hue_dynamic);
    assert_eq!(
        rows.get::<serde_json::Value>(GeneralSettings::KEY).unwrap(),
        Some(general)
    );
}

#[test]
fn live_theme_and_language_changes_repaint_and_save_only_the_touched_preference() {
    let size = (960., 1400.);
    let mut ui = test_app("settings", size).headless_runtime(size, Env::default());
    let handle = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    ui.frame(0.);
    assert!(painted(&ui, "settings-page").luminance() < 0.02);
    let language = |code: &'static str| {
        executor
            .block_on(handle.update::<GeneralSettings>(move |general| {
                general.language = code.into();
                general.remote_sync_enabled = true;
            }))
            .unwrap();
    };
    let locale = |ui: &rune::Runtime<State>, label: &str| {
        ui.elements().iter().any(|node| {
            !node.exiting
                && node.key.as_deref() == Some("general-locale")
                && node.text.as_deref() == Some(label)
        })
    };
    language("en");
    settle(&mut ui, |ui| {
        locale(ui, "Requested: en. Interface: English only.")
    });
    assert!(painted(&ui, "settings-page").luminance() < 0.02);
    executor
        .block_on(handle.update::<ThemeSettings>(|theme| {
            theme.dark = false;
            theme.hue = 130.;
        }))
        .unwrap();
    let saved = executor
        .block_on(handle.settings::<ThemeSettings>())
        .unwrap();
    assert!(!saved.dark && saved.hue == 130. && saved.chroma_multiplier == 1.);
    let accent = anima_app::theme::Theme::at_millis(&saved, ui.reduced_motion(), 0).accent;
    settle(&mut ui, |ui| {
        painted(ui, "settings-page").luminance() > 0.9 && painted(ui, "general-save") == accent
    });
    // Gamut mapping at full vibrancy can shift the displayed hue. Measure
    // the angle independently on the same control with an in-gamut seed.
    let muted = executor
        .block_on(handle.update::<ThemeSettings>(|theme| theme.chroma_multiplier = 0.2))
        .unwrap();
    let expected = anima_app::theme::Theme::at_millis(&muted, ui.reduced_motion(), 0).accent;
    assert_ne!(expected, accent);
    settle(&mut ui, |ui| painted(ui, "general-save") == expected);
    let accent = painted(&ui, "general-save").to_oklab();
    let angle = accent[2].atan2(accent[1]).to_degrees().rem_euclid(360.);
    assert!((angle - 130.).abs() < 1., "rendered OKLCH hue: {angle}");
    language("fr-FR");
    settle(&mut ui, |ui| {
        locale(ui, "Requested: fr-FR. Interface: English only.")
    });
    language("not a locale");
    settle(&mut ui, |ui| {
        locale(
            ui,
            "Unrecognized language code. Using system default. Interface: English only.",
        )
    });
    assert_eq!(
        executor
            .block_on(handle.settings::<GeneralSettings>())
            .unwrap()
            .language,
        "not a locale"
    );
    language("ja");
    settle(&mut ui, |ui| {
        locale(ui, "Requested: ja. Interface: English only.")
    });
    for key in ["general-reduce-motion", "general-save"] {
        ui.update(|_, tx| tx.scroll_into_view(key));
        ui.frame(0.);
        ui.click(key);
        ui.frame(0.);
    }
    settle(&mut ui, |ui| {
        visible(ui, "general-saved") && !ui.reduced_motion()
    });
    let saved = executor
        .block_on(handle.settings::<GeneralSettings>())
        .unwrap();
    assert_eq!(saved.language, "ja");
    assert!(saved.remote_sync_enabled && !saved.disable_transitions);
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
fn appearance_preview_never_recolors_a_detached_conversation_or_leaks_after_back() {
    let directory = tempfile::tempdir().unwrap();
    let mut ui = detached_conversation(&directory);
    let chat_color = |ui: &mut rune::Runtime<State>| {
        ui.with_window("conversation", |chat| {
            chat.frame(1. / 60.);
            painted(chat, "composer")
        })
        .unwrap()
    };
    let original = chat_color(&mut ui);
    let original_stage = painted(&ui, "stage-backdrop");
    assert!(original.luminance() < 0.02);
    ui.update(|s, _| s.navigate(Screen::Appearance));
    ui.frame(0.);
    ui.click("appearance-dark");
    ui.frame(0.);
    assert!(ui.elements().iter().any(|el| {
        !el.exiting
            && el.key.as_deref() == Some("appearance-dark")
            && el.accessible_name.as_deref() == Some("Dark mode · Off")
    }));
    assert_eq!(chat_color(&mut ui), original);
    // The background color can ease even when spatial motion is reduced.
    settle(&mut ui, |ui| {
        assert_eq!(chat_color(ui), original);
        painted(ui, "appearance-page").luminance() > 0.9
    });
    ui.key(KeyEvent::from(Key::BrowserBack));
    ui.frame(0.);
    assert_eq!(ui.state.screen, Screen::Chat);
    assert_eq!(painted(&ui, "stage-backdrop"), original_stage);
    assert_eq!(chat_color(&mut ui), original);
}

fn close_with_pending_export(ui: &mut rune::Runtime<State>, busy: &str, name: &str) {
    struct Destination(std::sync::mpsc::Sender<()>);
    impl rune::FileHandleProvider for Destination {
        fn reader(&self) -> std::io::Result<Box<dyn std::io::Read + Send>> {
            self.0.send(()).map_err(std::io::Error::other)?;
            Ok(Box::new(std::io::Cursor::new(b"unchanged")))
        }
        fn writer(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
            self.0.send(()).map_err(std::io::Error::other)?;
            Ok(Box::new(Vec::new()))
        }
    }
    settle(ui, |ui| ui.file_dialog().is_some());
    let (opened, access) = std::sync::mpsc::channel();
    ui.resolve_file_dialog_handle(Some(rune::FileHandle::from_provider(
        name.to_owned(),
        Destination(opened),
    )))
    .unwrap();
    ui.request_close();
    ui.frame(0.);
    assert!(ui.shared_window_keys().contains(&"conversation"));
    assert!(!visible(ui, busy));
    assert_eq!(
        access.recv_timeout(Duration::from_secs(5)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
}

#[test]
fn closing_the_companion_cancels_a_queued_session_destination_while_chat_survives() {
    let directory = tempfile::tempdir().unwrap();
    let mut ui = detached_conversation(&directory);
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let h = ui.state.runtime_handle().unwrap();
    let session = executor.block_on(h.active_session()).unwrap().unwrap();
    ui.update(|s, _| s.navigate(Screen::Data));
    let key = format!("data-export-session-{}", session.id);
    settle(&mut ui, |ui| visible(ui, &key));
    ui.update(|_, tx| tx.scroll_into_view(key.clone()));
    ui.frame(0.);
    ui.click(&key);
    close_with_pending_export(&mut ui, "data-busy", "answer.jsonl");
    assert_eq!(
        executor.block_on(h.active_session()).unwrap().unwrap().id,
        session.id
    );
}

fn activate_library_action(ui: &mut rune::Runtime<State>, key: &str) {
    let key = key.to_owned();
    ui.update(|_, tx| {
        tx.scroll_into_view(key.clone());
        tx.focus(key, true);
    });
    ui.frame(0.);
    ui.key(KeyEvent::from(Key::Enter));
    ui.frame(0.);
}
#[test]
fn closing_the_companion_cancels_a_queued_export_answer_while_chat_survives() {
    let directory = tempfile::tempdir().unwrap();
    let mut ui = detached_conversation(&directory);
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let handle = ui.state.runtime_handle().unwrap();
    let card = executor.block_on(handle.cards()).unwrap().pop().unwrap();
    ui.update(|s, _| s.navigate(Screen::Cards));
    let key = format!("card-{}", card.id);
    settle(&mut ui, |ui| visible(ui, &key));
    activate_library_action(&mut ui, &key);
    settle(&mut ui, |ui| {
        visible(ui, "card-detail") && !visible(ui, "library-working")
    });
    activate_library_action(&mut ui, "card-export");
    close_with_pending_export(&mut ui, "library-working", "answer.json");
    assert_eq!(executor.block_on(handle.cards()).unwrap(), [card]);
}

fn session_executor() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn with_history(session: &anima_store::StoredSession) -> Vec<u8> {
    format!(
        "{}\n{}\n",
        serde_json::json!({"type":"session", "session":session}),
        serde_json::json!({"type":"message", "message":{
            "id":"letter", "session_id":session.id, "role":"user",
            "content":"See you tomorrow", "created_at":session.created_at, "metadata":{}
        }})
    )
    .into_bytes()
}

fn incoming_session() -> Vec<u8> {
    with_history(&anima_store::StoredSession {
        id: "incoming".into(),
        title: "Postcards".into(),
        created_at: 1,
        updated_at: 2,
        metadata: serde_json::json!({}),
    })
}

fn review_session(ui: &mut rune::Runtime<State>, bytes: Vec<u8>) {
    settle(ui, |ui| {
        visible(ui, "library-import-file") && !visible(ui, "library-loading")
    });
    activate_library_action(ui, "library-import-file");
    ui.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes("chat.jsonl", bytes)))
        .unwrap();
    settle(ui, |ui| visible(ui, "session-import-confirm"));
}

fn assert_import_retired(ui: &rune::Runtime<State>) {
    assert_eq!(ui.state.screen, Screen::Sessions);
    assert!(visible(ui, "library-import-file"));
    assert!(!visible(ui, "session-import-review"));
    assert!(!visible(ui, "session-import-confirm"));
    assert!(!visible(ui, "library-working"));
    let handle = ui.state.runtime_handle().unwrap();
    assert!(
        session_executor()
            .block_on(handle.session("incoming"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn session_import_back_dismisses_only_the_review() {
    let size = (390., 844.);
    let mut ui = test_app("contacts", size).headless_runtime_with_on_ready(size, Env::default());
    settle(&mut ui, |ui| visible(ui, "mobile-all-sessions"));
    ui.click("mobile-all-sessions");
    review_session(&mut ui, incoming_session());
    assert!(ui.back_gesture(BackGestureEvent::Started {
        touch_y: 400.,
        edge: rune::BackSwipeEdge::Left,
    }));
    assert!(ui.back_gesture(BackGestureEvent::Cancelled));
    ui.frame(0.);
    assert!(visible(&ui, "session-import-confirm"));
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    settle(&mut ui, |ui| {
        ui.presented_focus_key() == Some("library-import-file")
    });
    assert_import_retired(&ui);
    review_session(&mut ui, incoming_session());
    ui.key(KeyEvent::from(Key::BrowserBack));
    settle(&mut ui, |ui| {
        ui.presented_focus_key() == Some("library-import-file")
    });
    assert_import_retired(&ui);
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    assert_eq!(ui.state.screen, Screen::Stage);
}

fn detached_sessions(ui: &mut rune::Runtime<State>) {
    ui.with_window("conversation", |chat| {
        chat.frame(0.);
        chat.click("chat-sessions");
    })
    .unwrap();
    settle(ui, |ui| visible(ui, "library-import-file"));
}

#[test]
fn session_import_primary_close_retires_review_while_chat_survives() {
    let directory = tempfile::tempdir().unwrap();
    let mut ui = detached_conversation(&directory);
    detached_sessions(&mut ui);
    review_session(&mut ui, incoming_session());
    assert_eq!(ui.request_close(), rune::CloseResponse::Defer);
    ui.frame(0.);
    assert_import_retired(&ui);
    // Open the same route: navigating away first would cancel the review on leave.
    detached_sessions(&mut ui);
    assert_import_retired(&ui);
    settle(&mut ui, |ui| {
        ui.with_window("conversation", |chat| {
            chat.frame(0.);
            node(&chat.accessibility_json(), "composer").is_some_and(|input| {
                input.get("value").and_then(Value::as_str) == Some("Keep this unsent message")
            })
        })
        .unwrap_or(false)
    });
}

#[test]
fn session_import_quit_after_navigation_persists_the_confirmed_history() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let profile = Runtime::open(paths.clone()).unwrap();
    let executor = session_executor();
    executor
        .block_on(profile.handle().skip_onboarding())
        .unwrap();
    let mut ui = test_app_with_runtime("sessions", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::default());
    review_session(&mut ui, incoming_session());
    let ownership = std::fs::File::options()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    activate_library_action(&mut ui, "session-import-confirm");
    assert!(visible(&ui, "library-working"));
    assert!(!visible(&ui, "session-import-confirm"));
    // Back and Quit run synchronously, before the next frame can apply the receipt.
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    assert_eq!(ui.state.screen, Screen::Stage);
    assert_eq!(
        ui.request_quit(rune::QuitReason::User),
        rune::QuitResponse::Defer
    );
    assert!(
        ui.state.runtime_handle().is_some(),
        "Quit abandoned the import"
    );
    settle(&mut ui, |ui| {
        assert!(!visible(ui, "retry-close"), "profile shutdown failed");
        if ui.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(std::fs::TryLockError::Error(error)) => panic!("profile lock failed: {error}"),
        }
    });
    drop(ownership);
    let reopened = Runtime::open(paths).unwrap();
    drop(ui);
    executor.block_on(async {
        let handle = reopened.handle();
        let row = handle.session("incoming").await.unwrap().unwrap();
        assert_eq!(row.title, "Postcards");
        let history = handle.history(&row.id).await.unwrap();
        let [message] = history.as_slice() else {
            panic!("the confirmed conversation must contain its one message")
        };
        assert_eq!(message.id, "letter");
        assert_eq!(message.content, "See you tomorrow");
        reopened.shutdown().await.unwrap();
    });
}

#[test]
fn session_import_header_only_replacement_clears_detached_history_not_the_draft() {
    let directory = tempfile::tempdir().unwrap();
    let mut ui = detached_conversation(&directory);
    let handle = ui.state.runtime_handle().unwrap();
    let executor = session_executor();
    let mut row = executor.block_on(handle.active_session()).unwrap().unwrap();
    row.updated_at += 1;
    executor
        .block_on(handle.import_session(with_history(&row)))
        .unwrap();
    let history = format!("chat-history-{}", row.id);
    let wait_for_chat = |ui: &mut rune::Runtime<State>, content: &str| {
        settle(ui, |ui| {
            ui.with_window("conversation", |chat| {
                chat.frame(0.);
                let tree = chat.accessibility_json();
                node(&tree, &history).is_some_and(|log| node(log, content).is_some())
                    && node(&tree, "composer").is_some_and(|input| {
                        input.get("value").and_then(Value::as_str)
                            == Some("Keep this unsent message")
                    })
            })
            .unwrap_or(false)
        });
    };
    wait_for_chat(&mut ui, "message-letter");
    detached_sessions(&mut ui);
    row.updated_at += 1;
    let header = serde_json::to_vec(&serde_json::json!({"type":"session", "session":row})).unwrap();
    review_session(&mut ui, header);
    activate_library_action(&mut ui, "session-import-confirm");
    // Returning to Chat would refresh history and hide a missed invalidation.
    wait_for_chat(&mut ui, "chat-empty");
    assert_eq!(ui.state.screen, Screen::Sessions);
    ui.with_window("conversation", |chat| {
        assert!(!visible(chat, "message-letter"))
    })
    .unwrap();
    assert_eq!(
        executor.block_on(handle.active_session()).unwrap().unwrap(),
        row
    );
    assert!(
        executor
            .block_on(handle.history(&row.id))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn session_import_vetoed_quit_discards_review_but_keeps_activation_recovery() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let mut ui = detached_conversation(&directory);
    let handle = ui.state.runtime_handle().unwrap();
    let executor = session_executor();
    let first = executor.block_on(handle.active_session()).unwrap().unwrap();
    let second = executor
        .block_on(handle.create_session_with_metadata("Evening", first.metadata))
        .unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_insert BEFORE INSERT ON settings WHEN new.key='settings/chat'
         BEGIN SELECT RAISE(ABORT,'activation rejected'); END;
         CREATE TRIGGER reject_update BEFORE UPDATE ON settings WHEN new.key='settings/chat'
         BEGIN SELECT RAISE(ABORT,'activation rejected'); END;",
    )
    .unwrap();
    detached_sessions(&mut ui);
    let key = format!("session-{}", second.id);
    settle(&mut ui, |ui| visible(ui, &key));
    activate_library_action(&mut ui, &key);
    settle(&mut ui, |ui| {
        visible(ui, "session-open") && !visible(ui, "library-working")
    });
    activate_library_action(&mut ui, "session-open");
    settle(&mut ui, |ui| visible(ui, "retry-activation"));
    detached_sessions(&mut ui);
    review_session(&mut ui, incoming_session());
    assert_eq!(
        ui.request_quit(rune::QuitReason::User),
        rune::QuitResponse::Defer
    );
    ui.frame(0.);
    assert_import_retired(&ui);
    assert!(visible(&ui, "retry-activation"));
    assert_eq!(
        executor
            .block_on(handle.active_session())
            .unwrap()
            .unwrap()
            .id,
        first.id
    );
    db.execute_batch("DROP TRIGGER reject_insert; DROP TRIGGER reject_update;")
        .unwrap();
    ui.click("retry-activation");
    settle(&mut ui, |ui| {
        !visible(ui, "session-activation-error")
            && executor
                .block_on(handle.active_session())
                .unwrap()
                .unwrap()
                .id
                == second.id
    });
}
#[test]
fn provider_setup_back_preserves_the_composer_and_the_phone_session_return_route() {
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for (scene, size, focus) in [
        ("provider-hint", (1100., 920.), "chat-providers"),
        ("provider-hint-phone", (390., 844.), "mobile-menu"),
    ] {
        let mut ui = test_app(scene, size).headless_runtime(size, Env::default());
        let h = ui.state.runtime_handle().unwrap();
        let session = executor.block_on(h.active_session()).unwrap().unwrap();
        let row = format!("session-{}", session.id);
        ui.update(|s, _| s.navigate(Screen::Sessions));
        settle(&mut ui, |ui| visible(ui, &row));
        ui.click(&row);
        settle(&mut ui, |ui| {
            visible(ui, "session-open") && !visible(ui, "library-working")
        });
        ui.update(|_, tx| tx.scroll_into_view("session-open"));
        ui.frame(0.);
        ui.click("session-open");
        let setup = "chat-provider-nudge-open-settings";
        settle(&mut ui, |ui| {
            visible(ui, setup)
                && node(&ui.accessibility_json(), "composer").is_some_and(|input| {
                    input.get("value").and_then(Value::as_str) == Some("What can we see tonight?")
                })
        });
        ui.click("composer");
        ui.key(KeyEvent::from(Key::Text("Unsent".into())));
        ui.frame(0.);
        let before = ui.accessibility_json();
        let draft = node(&before, "composer")
            .unwrap()
            .get("value")
            .and_then(Value::as_str)
            .unwrap();
        assert!(draft.contains("Unsent"));
        ui.click(setup);
        settle(&mut ui, |ui| visible(ui, "providers-new"));
        assert!(ui.back_gesture(BackGestureEvent::Committed));
        settle(&mut ui, |ui| ui.presented_focus_key() == Some(focus));
        assert_eq!(ui.state.screen, Screen::Chat);
        assert_eq!(
            node(&ui.accessibility_json(), "composer")
                .unwrap()
                .get("value")
                .and_then(Value::as_str),
            Some(draft)
        );
        assert!(ui.back_gesture(BackGestureEvent::Committed));
        settle(&mut ui, |ui| visible(ui, &row));
        assert_eq!(ui.state.screen, Screen::Sessions);
        assert_eq!(
            executor.block_on(h.active_session()).unwrap().unwrap().id,
            session.id
        );
        assert!(
            executor
                .block_on(h.history(&session.id))
                .unwrap()
                .is_empty()
        );
    }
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
    ui.key(KeyEvent::from(Key::BrowserBack));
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
