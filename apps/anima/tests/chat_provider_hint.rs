// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{ChatProviderSettings, ConsciousnessSettings, SettingsSection};
use anima_runtime::{
    ProfilePaths, Runtime as Profile,
    settings::{ChatWindowPlacement, ChatWindowSettings},
};
use rune::{ElementInfo, Env, Key, Runtime, rune_json::Value};
use rusqlite::Connection;
use std::time::{Duration, Instant};

const SIZE: (f32, f32) = (970., 800.);
const DT: f64 = 1. / 60.;
const NUDGE: &str = "chat-provider-nudge";
const OPEN: &str = "chat-provider-nudge-open-settings";
const ERROR: &str = "chat-provider-selection-error";
const PROVIDER: &str = "No chat provider configured";
const MODEL: &str = "No explicit chat model selected";

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn element(ui: &Runtime<State>, key: &str) -> Option<ElementInfo> {
    ui.elements()
        .into_iter()
        .find(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn draft(ui: &Runtime<State>) -> String {
    fn composer(tree: &Value) -> Option<&str> {
        if tree.get("key").and_then(Value::as_str) == Some("composer") {
            return tree.get("value")?.as_str();
        }
        tree.get("children")?.as_array()?.iter().find_map(composer)
    }
    composer(&ui.accessibility_json()).unwrap().to_owned()
}

#[track_caller]
fn wait(ui: &mut Runtime<State>, mut ready: impl FnMut(&mut Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        if ready(ui) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "chat did not reach the expected state"
        );
        std::thread::yield_now();
    }
}

fn expect_hint(ui: &mut Runtime<State>, message: Option<&str>) {
    wait(ui, |ui| {
        let elements = ui.elements();
        let has = |text| {
            elements
                .iter()
                .any(|el| !el.exiting && el.text.as_deref() == Some(text))
        };
        let count = |key| {
            elements
                .iter()
                .filter(|el| !el.exiting && el.key.as_deref() == Some(key))
                .count()
        };
        count(ERROR) == 0
            && count(NUDGE) == usize::from(message.is_some())
            && count(OPEN) == usize::from(message.is_some())
            && has(PROVIDER) == (message == Some(PROVIDER))
            && has(MODEL) == (message == Some(MODEL))
            && has("Open provider settings") == message.is_some()
    });
}

fn chat() -> Runtime<State> {
    let mut ui = test_app("floating", SIZE).headless_runtime_with_on_ready(SIZE, Env::default());
    expect_hint(&mut ui, Some(PROVIDER));
    wait(&mut ui, |ui| {
        element(ui, "composer").is_some_and(|el| !el.disabled)
    });
    ui
}

fn set(ui: &Runtime<State>, provider: &'static str, model: &'static str) {
    let handle = ui.state.runtime_handle().unwrap();
    run(handle.update::<ChatProviderSettings>(move |row| {
        row.active_provider = provider.into();
        row.active_model = model.into();
    }))
    .unwrap();
}

#[test]
fn changing_the_typed_choice_preserves_the_caret_and_never_sends_or_navigates() {
    let mut ui = chat();
    let handle = ui.state.runtime_handle().unwrap();
    let session = run(handle.active_session()).unwrap().unwrap();
    ui.click("composer");
    ui.key(Key::Text("Keep ".into()).into());
    ui.frame(DT);
    let caret = element(&ui, "composer").unwrap().edit_range;
    assert_eq!(caret, Some([5, 5]));
    for (provider, model, message) in [
        ("chosen", "", Some(MODEL)),
        ("chosen", "model-a", None),
        ("", "some-model", Some(PROVIDER)),
        ("some-provider", "", Some(MODEL)),
        ("some-provider", "some-model", None),
        ("", "", Some(PROVIDER)),
        ("chosen", "picked-model", None),
    ] {
        set(&ui, provider, model);
        expect_hint(&mut ui, message);
        assert_eq!(ui.state.screen, Screen::Chat);
        assert_eq!(element(&ui, "composer").unwrap().edit_range, caret);
    }
    ui.key(Key::Text("typing".into()).into());
    ui.frame(DT);
    assert_eq!(draft(&ui), "Keep typing");
    assert!(run(handle.history(&session.id)).unwrap().is_empty());
}

#[test]
fn a_model_alone_keeps_setup_but_a_complete_choice_reclaims_its_space() {
    let mut ui = chat();
    let handle = ui.state.runtime_handle().unwrap();
    let id = run(handle.active_session()).unwrap().unwrap().id;
    set(&ui, "", "gpt-4o");
    ui.update(|s, _| s.refresh());
    expect_hint(&mut ui, Some(PROVIDER));
    set(&ui, "openai", "gpt-4o");
    expect_hint(&mut ui, None);
    assert_eq!(ui.state.screen, Screen::Chat);

    // Re-enter the model-only state from a hidden hint as well, so an old
    // visible result cannot satisfy the check for this specific choice.
    set(&ui, "", "gpt-4o");
    expect_hint(&mut ui, Some(PROVIDER));
    let panel = element(&ui, NUDGE).unwrap();
    assert_eq!(panel.inset, [12., 4., 12., 4.]);
    assert!(!element(&ui, OPEN).unwrap().disabled);
    let history = format!("chat-history-{id}");
    ui.settle_all();
    let height = element(&ui, &history).unwrap().rect[3];
    run(handle.update::<ChatProviderSettings>(|row| row.active_provider = "openai".into()))
        .unwrap();
    expect_hint(&mut ui, None);
    ui.settle_all();
    ui.frame(0.);
    let [_, y, _, h] = element(&ui, &history).unwrap().rect;
    let composer = element(&ui, "chat-composer").unwrap();
    assert!(h >= height + panel.rect[3] - 0.5);
    assert!((composer.rect[1] - (y + h) - 8.).abs() < 0.5);
    assert_eq!(ui.state.screen, Screen::Chat);

    set(&ui, "openai", "");
    expect_hint(&mut ui, Some(MODEL));
    set(&ui, "  openai ", " gpt-4o\t");
    expect_hint(&mut ui, None);
    set(&ui, "openai", "  ");
    expect_hint(&mut ui, Some(MODEL));
    run(handle.update::<ConsciousnessSettings>(|row| row.active_custom_model = " local ".into()))
        .unwrap();
    expect_hint(&mut ui, None);
    run(handle.update::<ConsciousnessSettings>(|row| row.active_custom_model = "\t".into()))
        .unwrap();
    expect_hint(&mut ui, Some(MODEL));

    // Queue a read which can resolve the old provider via its override. A
    // later provider change must win even if the override is still present.
    run(handle.update::<ConsciousnessSettings>(|row| row.active_custom_model = "local".into()))
        .unwrap();
    ui.update(|s, _| s.refresh());
    set(&ui, "", "new-model");
    expect_hint(&mut ui, Some(PROVIDER));
    set(&ui, "chosen", "new-model");
    expect_hint(&mut ui, None);
}

#[test]
fn each_explicit_setup_press_opens_one_provider_page_and_back_keeps_the_draft() {
    let mut ui = chat();
    ui.click("composer");
    ui.key(Key::Text("Don't send this".into()).into());
    ui.frame(DT);
    for provider in ["", "", "   "] {
        if !provider.is_empty() {
            set(&ui, "chosen", "picked-model");
            expect_hint(&mut ui, None);
            set(&ui, provider, "");
        }
        expect_hint(&mut ui, Some(PROVIDER));
        assert_eq!(ui.state.screen, Screen::Chat);
        assert!(!element(&ui, OPEN).unwrap().disabled);
        ui.click(OPEN);
        wait(&mut ui, |ui| element(ui, "providers-new").is_some());
        assert_eq!(ui.state.screen, Screen::Providers);
        ui.key(Key::BrowserBack.into());
        expect_hint(&mut ui, Some(PROVIDER));
        assert_eq!(ui.state.screen, Screen::Chat);
        assert_eq!(draft(&ui), "Don't send this");
    }
}

#[test]
fn the_phone_hint_and_action_fit_at_320_by_600() {
    let size = (320., 600.);
    let mut ui = test_app("phone", size).headless_runtime(size, Env::new(true, 1.));
    expect_hint(&mut ui, Some(PROVIDER));
    ui.settle_all();
    ui.frame(0.);
    let elements = ui.elements();
    for text in [PROVIDER, "Open provider settings"] {
        let label = elements
            .iter()
            .find(|el| !el.exiting && el.text.as_deref() == Some(text))
            .unwrap();
        let [x, y, w, h] = label.rect;
        assert!(!label.text_cut && w > 0. && h > 0.);
        assert!(x >= -0.5 && x + w <= 320.5 && y >= -0.5 && y + h <= 600.5);
        assert!(label.visible[2] >= w - 0.5 && label.visible[3] >= h - 0.5);
    }
    let button = element(&ui, OPEN).unwrap();
    assert!(button.visible[2] >= 48. && button.visible[3] >= 48.);
    ui.click(OPEN);
    ui.frame(DT);
    assert_eq!(ui.state.screen, Screen::Providers);
}

#[test]
fn enlarged_phone_setup_and_recovery_labels_fit_inside_their_actions() {
    let size = (320., 1100.);
    let mut ui = test_app("phone", size).headless_runtime(size, Env::new(true, 1.));
    ui.set_system_text_scale(2.);
    expect_hint(&mut ui, Some(PROVIDER));
    wait(&mut ui, |ui| {
        element(ui, "composer").is_some_and(|el| !el.disabled) && ui.find("chat-empty").is_some()
    });
    let check = |ui: &mut Runtime<State>, key: &str, name: &str| {
        ui.settle_all();
        ui.frame(0.);
        let button = element(ui, key).unwrap();
        let [x, y, w, h] = button.rect;
        let [left, top, right, bottom] = button.inset;
        assert!(!button.disabled && x >= -0.5 && x + w <= size.0 + 0.5);
        assert!(button.visible[2] >= 48. && button.visible[3] >= 48.);
        let label = ui
            .elements()
            .into_iter()
            .find(|el| {
                !el.exiting && el.path.starts_with(&button.path) && el.text.as_deref() == Some(name)
            })
            .unwrap();
        let [lx, ly, lw, lh] = label.rect;
        assert!(!label.text_cut && lw > 0. && lh > 0., "clipped {name}");
        assert!(
            lx >= x + left - 0.5 && lx + lw <= x + w - right + 0.5,
            "{name}"
        );
        assert!(
            ly >= y + top - 0.5 && ly + lh <= y + h - bottom + 0.5,
            "{name}"
        );
        assert!(
            label.visible[2] >= lw - 0.5 && label.visible[3] >= lh - 0.5,
            "{name}"
        );
        if key == OPEN {
            assert!(lh > label.text_style.as_ref().unwrap().line_height);
        }
    };
    check(&mut ui, OPEN, "Open provider settings");
    ui.click("composer");
    ui.key(Key::Text("A saved question".into()).into());
    ui.frame(DT);
    ui.click("send");
    wait(&mut ui, |ui| {
        element(ui, "chat-retry-reply").is_some_and(|el| !el.disabled)
    });
    check(&mut ui, "chat-open-providers", "Set up a provider");
    check(&mut ui, "chat-retry-reply", "Try reply again");
    ui.click("chat-open-providers");
    ui.frame(DT);
    assert_eq!(ui.state.screen, Screen::Providers);
}

fn seeded() -> (tempfile::TempDir, Connection, Profile) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = run(async {
        let profile = Profile::open(paths.clone()).unwrap();
        let h = profile.handle();
        h.skip_onboarding().await.unwrap();
        let card = h
            .create_card("Iris", r#"{"name":"Iris"}"#.into())
            .await
            .unwrap();
        let session = h
            .create_session_with_metadata("Afternoon", serde_json::json!({"characterId":card.id}))
            .await
            .unwrap();
        h.activate_session(Some(&session.id)).await.unwrap();
        h.set_draft(&session.id, "Unsent".into()).await.unwrap();
        profile
    });
    let db = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    (root, db, profile)
}

fn start(profile: Profile) -> Runtime<State> {
    let mut ui = test_app_with_runtime("floating", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::default());
    ui.frame(0.);
    ui
}

#[test]
fn unreadable_selection_is_not_a_blank_choice_and_refresh_recovers_without_replacing_input() {
    let (_root, db, profile) = seeded();
    let raw = r#"{"activeProvider":false,"activeModel":"private-selector"}"#;
    db.execute(
        "insert or replace into settings(key,value,updated_at) values(?1,?2,0)",
        [ChatProviderSettings::KEY, raw],
    )
    .unwrap();
    let mut ui = start(profile);
    wait(&mut ui, |ui| {
        element(ui, ERROR).is_some() && element(ui, "composer").is_some_and(|el| !el.disabled)
    });
    assert!(element(&ui, NUDGE).is_none());
    let tree = ui.accessibility_json().to_string();
    assert!(tree.contains("Could not read your chat provider settings."));
    assert!(!tree.contains("private-selector"));
    assert_eq!(draft(&ui), "Unsent");
    ui.click(OPEN);
    wait(&mut ui, |ui| {
        element(ui, "providers-selection-error").is_some()
    });
    assert!(element(&ui, "providers-new").is_some());
    assert!(
        !ui.accessibility_json()
            .to_string()
            .contains("private-selector")
    );
    ui.key(Key::BrowserBack.into());
    wait(&mut ui, |ui| element(ui, ERROR).is_some());
    let saved: String = db
        .query_row(
            "select value from settings where key=?1",
            [ChatProviderSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, raw);
    db.execute(
        "update settings set value='{}' where key=?1",
        [ChatProviderSettings::KEY],
    )
    .unwrap();
    ui.update(|s, _| s.refresh());
    expect_hint(&mut ui, Some(PROVIDER));
    assert_eq!(draft(&ui), "Unsent");
}

#[test]
fn selection_hint_is_independent_of_an_unreadable_account_catalog() {
    let (_root, db, profile) = seeded();
    db.execute(
        "insert into providers(id,kind,config,updated_at) values('broken','openai','private-bad-json',0)",
        [],
    )
    .unwrap();
    let mut ui = start(profile);
    expect_hint(&mut ui, Some(PROVIDER));
    set(&ui, "chosen", "");
    expect_hint(&mut ui, Some(MODEL));
    set(&ui, "chosen", "picked-model");
    expect_hint(&mut ui, None);
    set(&ui, "", "");
    expect_hint(&mut ui, Some(PROVIDER));
    assert_eq!(ui.state.screen, Screen::Chat);
    ui.click(OPEN);
    wait(&mut ui, |ui| element(ui, "providers-load-error").is_some());
    assert_eq!(ui.state.screen, Screen::Providers);
    assert!(
        !ui.accessibility_json()
            .to_string()
            .contains("private-bad-json")
    );
}

#[test]
fn detached_chat_keeps_the_hint_but_cannot_reopen_an_already_visible_provider_page() {
    let (_root, _db, profile) = seeded();
    run(profile
        .handle()
        .update::<ChatWindowSettings>(|w| w.placement = ChatWindowPlacement::Free))
    .unwrap();
    let mut ui = start(profile);
    // The headless primary is attached by on_ready, after the initial scene.
    ui.update(|s, _| s.navigate(Screen::Chat));
    wait(&mut ui, |ui| {
        ui.shared_window_keys().contains(&"conversation")
    });
    ui.update(|s, _| s.navigate(Screen::Providers));
    wait(&mut ui, |ui| element(ui, "providers-new").is_some());
    wait(&mut ui, |ui| {
        ui.with_window("conversation", |chat| {
            chat.frame(DT);
            element(chat, OPEN).is_some_and(|el| el.disabled)
        })
        .unwrap()
    });
    for (provider, model) in [(" ", "gpt-4o"), ("  ", "m")] {
        set(&ui, "openai", "gpt-4o");
        wait(&mut ui, |ui| {
            ui.with_window("conversation", |chat| {
                chat.frame(DT);
                element(chat, "composer").is_some_and(|el| !el.disabled)
                    && element(chat, OPEN).is_none()
            })
            .unwrap()
        });
        set(&ui, provider, model);
        wait(&mut ui, |ui| {
            ui.with_window("conversation", |chat| {
                chat.frame(DT);
                element(chat, OPEN).is_some_and(|el| el.disabled)
            })
            .unwrap()
        });
        ui.with_window("conversation", |chat| {
            assert!(element(chat, NUDGE).is_some());
            assert!(element(chat, OPEN).unwrap().visible[2] > 0.);
            assert!(chat.accessibility_json().to_string().contains(PROVIDER));
            chat.click(OPEN);
            chat.frame(DT);
            assert!(element(chat, NUDGE).is_some());
            assert!(element(chat, OPEN).unwrap().disabled);
            assert_eq!(draft(chat), "Unsent");
        })
        .unwrap();
        assert_eq!(ui.state.screen, Screen::Providers);
    }
    ui.request_close();
    ui.frame(DT);
    ui.with_window("conversation", |chat| {
        chat.frame(DT);
        assert!(!element(chat, OPEN).unwrap().disabled);
        chat.click(OPEN);
    })
    .unwrap();
    ui.frame(DT);
    assert!(ui.request_close_window("conversation"));
    ui.frame(DT);
    assert!(element(&ui, "providers-new").is_some());
}

#[test]
fn an_accepted_message_offers_one_setup_path_and_keeps_manual_retry() {
    let mut ui = chat();
    ui.click("composer");
    ui.key(Key::Text("A saved question".into()).into());
    ui.frame(DT);
    ui.click("send");
    wait(&mut ui, |ui| element(ui, "chat-provider-setup").is_some());
    assert!(element(&ui, NUDGE).is_none());
    assert!(element(&ui, OPEN).is_none());
    assert!(!element(&ui, "chat-retry-reply").unwrap().disabled);
    ui.click("chat-add");
    ui.click("chat-add-image");
    ui.frame(DT);
    assert!(element(&ui, "chat-retry-reply").unwrap().disabled);
    ui.resolve_file_dialog_handles(None).unwrap();
    ui.frame(DT);
    assert!(!element(&ui, "chat-retry-reply").unwrap().disabled);
    ui.click("chat-open-providers");
    wait(&mut ui, |ui| element(ui, "providers-new").is_some());
    ui.key(Key::BrowserBack.into());
    wait(&mut ui, |ui| element(ui, "chat-retry-reply").is_some());
    let handle = ui.state.runtime_handle().unwrap();
    let session = run(handle.active_session()).unwrap().unwrap();
    let history = run(handle.history(&session.id)).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].content, "A saved question");
}
