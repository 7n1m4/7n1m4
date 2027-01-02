// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{Screen, State, preview_app, test_app};
use anima_core::{
    CoreEvent,
    settings::{
        AudioDeviceSettings, CaptionLayoutMode, CaptionsSettings, ControlStripButton,
        ControlStripSettings, GeneralSettings, OnboardingSettings, SettingsSection,
        StageModelSettings, StageWindowSettings, ThemeSettings,
    },
};
use anima_runtime::{AppEvent, ProfilePaths};
use anima_store::{Database, SettingsRepo};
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

fn has_state(tree: &Value, key: &str, state: &str) -> bool {
    node(tree, key)
        .and_then(|item| item.get("states"))
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(state)))
}

fn selected(tree: &Value, key: &str) -> bool {
    has_state(tree, key, "selected")
}

fn field<'a>(tree: &'a Value, key: &str) -> Option<&'a str> {
    node(node(tree, key)?, "input")?.get("value")?.as_str()
}

fn scroll_click(ui: &mut Runtime<State>, key: &str) {
    ui.update(|_, tx| tx.scroll_into_view(key));
    ui.frame(0.0);
    ui.click(key);
}

fn preview_stage(
    seed: impl FnOnce(&SettingsRepo),
) -> (tempfile::TempDir, ProfilePaths, Runtime<State>) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let store = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    store
        .set(
            OnboardingSettings::KEY,
            &OnboardingSettings {
                skipped: true,
                ..Default::default()
            },
        )
        .unwrap();
    seed(&store);
    drop(store);
    let ui = preview_app(root.path().to_owned())
        .unwrap()
        .headless_runtime_with_on_ready((450., 600.), Env::new(true, 1.));
    (root, paths, ui)
}

fn avatar_library() -> serde_json::Value {
    serde_json::json!({
        "modelId": "aria-vrm",
        "catalog": [
            {"id":"aria-vrm", "name":"Mira", "format":"vrm", "source":"file",
             "file":"private-first.vrm", "url":""},
            {"id":"aria-inp", "name":"Mira", "format":"inochi2d", "source":"file",
             "file":"private-second.inp", "url":"", "vendor":{"variant":7}},
            {"id":"dawn", "name":"Dawn", "format":"inochi2d", "source":"file",
             "file":"private-third.inp", "url":""}
        ],
        "sectionExtra":"keep"
    })
}

fn discover(section: &serde_json::Value) -> (tempfile::TempDir, SettingsRepo, Runtime<State>) {
    let (root, paths, mut ui) = preview_stage(|store| {
        store.set(StageModelSettings::KEY, section).unwrap();
        store
            .set(
                StageWindowSettings::KEY,
                &StageWindowSettings { visible: false },
            )
            .unwrap();
        store
            .set(
                ControlStripSettings::KEY,
                &ControlStripSettings {
                    buttons: vec![ControlStripButton {
                        id: "settings".into(),
                        label: "Settings".into(),
                        icon: String::new(),
                        enabled: true,
                    }],
                    ..Default::default()
                },
            )
            .unwrap();
    });
    until(&mut ui, |ui| ui.find("stage-open-settings").is_some());
    ui.click("stage-open-settings");
    until(&mut ui, |ui| {
        ui.find("settings-route-mdl-explore").is_some()
    });
    scroll_click(&mut ui, "settings-route-mdl-explore");
    until(&mut ui, |ui| ui.find("discover-reload").is_some());
    let store = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    (root, store, ui)
}

fn avatar_row(ui: &Runtime<State>, label: &str) -> Option<String> {
    ui.elements()
        .iter()
        .find(|e| !e.exiting && e.label.as_deref() == Some(label))
        .and_then(|e| e.key.as_deref().map(str::to_owned))
}

fn avatar_search(ui: &mut Runtime<State>, query: &str) {
    ui.update(|_, tx| {
        tx.scroll_into_view("discover-query");
        tx.focus("discover-query", true);
    });
    ui.frame(0.);
    ui.key(KeyEvent::from(Key::Text(query.into())));
    ui.frame(0.);
}

#[test]
fn ambiguous_documents_offer_only_compatible_formats_and_cancel_without_selection() {
    let size = (500., 760.);
    let mut ui = test_app("stage", size).headless_runtime(size, Env::new(true, 1.));
    until(&mut ui, |ui| ui.find("stage-choose-model").is_some());
    let dir = tempfile::tempdir().unwrap();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([12, 24, 48, 255]))
        .save(dir.path().join("portrait.png"))
        .unwrap();
    for (name, offered) in [
        ("vessel.inp", &["inochi2d"][..]),
        ("manifest.json", &["tachie"][..]),
    ] {
        ui.click("stage-choose-model");
        if name == "manifest.json" {
            let manifest = dir.path().join(name);
            std::fs::write(&manifest, r#"{"baseSprite":"portrait.png"}"#).unwrap();
            ui.resolve_file_dialog(Some(manifest)).unwrap();
        } else {
            ui.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes(name, vec![1])))
                .unwrap();
        }
        until(&mut ui, |ui| ui.find("stage-background-panel").is_some());
        let tree = ui.accessibility_json();
        for format in ["vrm", "inochi2d", "tachie"] {
            assert_eq!(
                node(&tree, &format!("stage-pick-{format}")).is_some(),
                offered.contains(&format),
                "{name} as {format}"
            );
        }
        ui.click("stage-close-backgrounds");
        until(&mut ui, |ui| ui.find("stage-background-panel").is_none());
        assert!(ui.find("stage-choose-model").is_some());
        assert!(ui.find("stage-model-error").is_none());
    }
}

#[test]
fn fbx_cannot_replace_a_portrait_through_the_picker_or_an_explicit_format() {
    let size = (500., 760.);
    let mut ui = test_app("stage", size).headless_runtime(size, Env::new(true, 1.));
    until(&mut ui, |ui| ui.find("stage-choose-model").is_some());
    let dir = tempfile::tempdir().unwrap();
    let portrait = dir.path().join("portrait.png");
    image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 30, 60, 255]))
        .save(&portrait)
        .unwrap();
    ui.click("stage-choose-model");
    ui.resolve_file_dialog(Some(portrait)).unwrap();
    until(&mut ui, |ui| ui.find("stage-model-frame").is_some());
    let handle = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let id = executor
        .block_on(handle.settings::<anima_core::settings::CardsSettings>())
        .unwrap()
        .active_card_id;
    let card = || executor.block_on(handle.export_card(&id)).unwrap();
    let before = card();
    for (file, explicit, reason) in [
        ("PRIVATE-actor.FbX", false, "FBX is not supported"),
        ("PRIVATE-actor.obj", false, "format is not supported"),
        ("PRIVATE-actor.FBX", true, "FBX is not supported"),
        (
            "PRIVATE-actor.PNG",
            true,
            "does not match the selected format",
        ),
    ] {
        ui.click("stage-more");
        if explicit {
            scroll_click(&mut ui, "stage-backgrounds");
            scroll_click(&mut ui, "stage-pick-vrm");
            let path = dir.path().join(file);
            std::fs::write(&path, b"unsupported").unwrap();
            ui.resolve_file_dialog(Some(path)).unwrap();
        } else {
            scroll_click(&mut ui, "stage-menu-model");
            ui.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes(file, vec![1])))
                .unwrap();
        }
        until(&mut ui, |ui| ui.find("app-notice").is_some());
        let tree = ui.accessibility_json();
        let notice = node(&tree, "app-notice").unwrap().to_string();
        assert!(notice.contains(reason), "{notice}");
        if file.ends_with(".PNG") {
            assert!(notice.contains("Choose another file or format"));
        } else {
            assert!(notice.contains("VRM") && notice.contains("portrait"));
        }
        assert!(!tree.to_string().contains("PRIVATE-"));
        assert_eq!(ui.find("stage-background-panel").is_some(), explicit);
        assert!(ui.find("stage-model-frame").is_some());
        assert_eq!(card(), before);
        ui.click("dismiss-notice");
        ui.frame(0.);
        if explicit {
            ui.click("stage-close-backgrounds");
            until(&mut ui, |ui| ui.find("stage-background-panel").is_none());
        }
    }
}

#[test]
fn discover_filters_local_avatars_and_only_saves_the_exact_reviewed_model() {
    const FIRST: &str = "Review Mira (aria-vrm)";
    const SECOND: &str = "Review Mira (aria-inp)";
    let review_second = |ui: &mut Runtime<State>| {
        let second = avatar_row(ui, SECOND).unwrap();
        scroll_click(ui, &second);
        let choice = "display-model-select-1";
        until(ui, |ui| {
            ui.find("display-models-review").is_some()
                && ui.find(choice).is_some()
                && ui.find("display-models-busy").is_none()
        });
        ui.update(|_, tx| tx.scroll_into_view(choice));
        ui.frame(0.);
        assert_eq!(
            element(&ui.elements(), choice).label.as_deref(),
            Some("Choose Mira · Inochi2D · aria-inp")
        );
        assert!(has_state(&ui.accessibility_json(), choice, "checked"));
    };
    let mut section = avatar_library();
    let (_root, store, mut ui) = discover(&section);
    let saved = || {
        store
            .get_with_updated_at::<serde_json::Value>(StageModelSettings::KEY)
            .unwrap()
            .unwrap()
    };
    let before = saved();
    assert_eq!(before.0, section);
    assert!(!ui.accessibility_json().to_string().contains("private-"));
    let first = avatar_row(&ui, FIRST).unwrap();
    assert!(selected(&ui.accessibility_json(), &first));
    assert!(avatar_row(&ui, "Review Dawn (dawn)").is_some());
    avatar_search(&mut ui, "mIrA");
    assert!(avatar_row(&ui, FIRST).is_some());
    assert!(avatar_row(&ui, SECOND).is_some());
    assert!(avatar_row(&ui, "Review Dawn (dawn)").is_none());
    scroll_click(&mut ui, "discover-filter-vrm");
    assert!(avatar_row(&ui, FIRST).is_some() && avatar_row(&ui, SECOND).is_none());
    assert!(ui.find("discover-no-match").is_none());
    assert!(ui.find("discover-empty").is_none());
    scroll_click(&mut ui, "discover-filter-inochi2d");
    assert!(avatar_row(&ui, FIRST).is_none());
    review_second(&mut ui);
    assert_eq!(saved(), before, "review is not permission to save");
    scroll_click(&mut ui, "settings-back");
    until(&mut ui, |ui| avatar_row(ui, SECOND).is_some());
    let second = avatar_row(&ui, SECOND).unwrap();
    assert_eq!(ui.presented_focus_key(), Some(second.as_str()));
    let tree = ui.accessibility_json();
    assert_eq!(field(&tree, "discover-query"), Some("mIrA"));
    assert!(has_state(&tree, "discover-filter-inochi2d", "checked"));
    assert!(avatar_row(&ui, FIRST).is_none());
    ui.key(KeyEvent::from(Key::BrowserBack));
    until(&mut ui, |ui| {
        ui.find("settings-route-mdl-explore").is_some()
    });
    assert_eq!(ui.presented_focus_key(), Some("settings-route-mdl-explore"));
    assert_eq!(saved(), before, "Back discards the proposed default");
    scroll_click(&mut ui, "settings-route-mdl-explore");
    until(&mut ui, |ui| avatar_row(ui, FIRST).is_some());
    assert_eq!(field(&ui.accessibility_json(), "discover-query"), Some(""));
    avatar_search(&mut ui, "-INP");
    assert!(avatar_row(&ui, FIRST).is_none());
    review_second(&mut ui);
    assert_eq!(saved(), before);
    scroll_click(&mut ui, "display-models-save");
    until(&mut ui, |ui| ui.find("display-models-saved").is_some());
    section["modelId"] = serde_json::json!("aria-inp");
    assert_eq!(saved().0, section);
    ui.click("settings-back");
    until(&mut ui, |ui| avatar_row(ui, SECOND).is_some());
    let current = avatar_row(&ui, SECOND).unwrap();
    assert_eq!(ui.presented_focus_key(), Some(current.as_str()));
    assert!(selected(&ui.accessibility_json(), &current));
}

#[test]
fn discover_tracks_its_own_mapping_edit_through_a_failed_return_read_but_never_reuses_the_old_save()
{
    let mut section = avatar_library();
    section["catalog"][1]["expressionCapabilities"] =
        serde_json::json!([{"rawKey":"Shine", "usable":true}]);
    let (_root, store, mut ui) = discover(&section);
    avatar_search(&mut ui, "-INP");
    let label = "Review Mira (aria-inp)";
    let row = avatar_row(&ui, label).unwrap();
    scroll_click(&mut ui, &row);
    let edit = "display-model-customize-1";
    until(&mut ui, |ui| {
        ui.find(edit).is_some() && ui.find("display-models-busy").is_none()
    });
    scroll_click(&mut ui, edit);
    until(&mut ui, |ui| ui.find("model-use-0").is_some());
    assert!(
        ui.accessibility_json()
            .to_string()
            .contains("Mira · aria-inp")
    );
    scroll_click(&mut ui, "model-use-0");
    until(&mut ui, |ui| ui.find("model-customizer-saved").is_some());
    section["catalog"][1]["expressionCapabilities"][0]["usable"] = serde_json::json!(false);
    assert_eq!(
        store
            .get::<serde_json::Value>(StageModelSettings::KEY)
            .unwrap(),
        Some(section.clone())
    );
    ui.key(KeyEvent::from(Key::BrowserBack));
    until(&mut ui, |ui| ui.find("display-models-error").is_some());
    assert!(element(&ui.elements(), "display-models-save").disabled);
    assert_eq!(ui.presented_focus_key(), Some(edit));
    store
        .set(
            StageModelSettings::KEY,
            &serde_json::json!({"catalog":"private-broken"}),
        )
        .unwrap();
    ui.click("settings-back");
    until(&mut ui, |ui| ui.find("discover-error").is_some());
    assert!(
        !ui.accessibility_json()
            .to_string()
            .contains("private-broken")
    );
    store.set(StageModelSettings::KEY, &section).unwrap();
    scroll_click(&mut ui, "discover-reload");
    until(&mut ui, |ui| avatar_row(ui, label).is_some());
    let restored = avatar_row(&ui, label).unwrap();
    assert_eq!(ui.presented_focus_key(), Some(restored.as_str()));
    assert_eq!(
        field(&ui.accessibility_json(), "discover-query"),
        Some("-INP")
    );
    assert!(!selected(&ui.accessibility_json(), &restored));
}

#[test]
fn discover_retries_ambiguous_libraries_and_does_not_retarget_replaced_results() {
    let mut section = avatar_library();
    let mut broken = section.clone();
    broken["catalog"][1]["id"] = serde_json::json!("aria-vrm");
    let (_root, store, mut ui) = discover(&broken);
    assert!(ui.find("discover-error").is_some());
    assert!(ui.find("discover-empty").is_none());
    assert!(!ui.accessibility_json().to_string().contains("private-"));
    assert_eq!(
        store
            .get::<serde_json::Value>(StageModelSettings::KEY)
            .unwrap(),
        Some(broken)
    );
    store
        .set(StageModelSettings::KEY, &serde_json::json!({"catalog":[]}))
        .unwrap();
    scroll_click(&mut ui, "discover-reload");
    until(&mut ui, |ui| ui.find("discover-empty").is_some());
    assert!(ui.find("discover-error").is_none());
    assert!(ui.find("discover-no-match").is_none());
    store.set(StageModelSettings::KEY, &section).unwrap();
    scroll_click(&mut ui, "discover-reload");
    until(&mut ui, |ui| {
        avatar_row(ui, "Review Mira (aria-inp)").is_some()
    });
    scroll_click(&mut ui, "discover-filter-vrm");
    assert!(avatar_row(&ui, "Review Mira (aria-inp)").is_none());
    assert!(avatar_row(&ui, "Review Mira (aria-vrm)").is_some());
    scroll_click(&mut ui, "discover-reset");
    let row = avatar_row(&ui, "Review Mira (aria-inp)").unwrap();
    // A different descriptor acquired the same ID after the search completed.
    section["catalog"][1]["file"] = serde_json::json!("private-replacement.inp");
    store.set(StageModelSettings::KEY, &section).unwrap();
    scroll_click(&mut ui, &row);
    until(&mut ui, |ui| ui.find("display-models-error").is_some());
    assert!(element(&ui.elements(), "display-models-save").disabled);
    ui.click("settings-back");
    until(&mut ui, |ui| {
        avatar_row(ui, "Review Mira (aria-inp)").is_some()
    });
    assert_eq!(ui.presented_focus_key(), Some("settings-back"));
    assert_eq!(
        store
            .get::<serde_json::Value>(StageModelSettings::KEY)
            .unwrap(),
        Some(section)
    );
}

#[test]
fn unreadable_strip_keeps_stage_actions_reachable_and_retry_restores_the_saved_dock() {
    let damaged = serde_json::json!({
        "voiceFavorites": 42, "chatOpen": true, "collapsed": true,
        "extra": "PRIVATE-strip-value"
    });
    let (_root, paths, mut ui) = preview_stage(|store| {
        store.set(ControlStripSettings::KEY, &damaged).unwrap();
    });
    let recovered_actions = |ui: &Runtime<State>| {
        ui.find("stage-feedback").is_some()
            && ui.find("stage-visibility").is_some()
            && ui.elements().iter().any(|e| {
                !e.exiting && !e.disabled && e.key.as_deref() == Some("stage-caption-toggle")
            })
    };
    until(&mut ui, recovered_actions);
    assert_eq!(ui.state.screen, Screen::Stage);
    let elements = ui.elements();
    for (key, label) in [
        ("stage-visibility", "Hide character"),
        ("stage-caption-toggle", "Hide captions"),
    ] {
        let action = element(&elements, key);
        assert!(action.visible[2] > 0. && action.visible[3] > 0.);
        assert_eq!(action.label.as_deref(), Some(label));
    }
    assert!(
        !ui.accessibility_json()
            .to_string()
            .contains("PRIVATE-strip-value")
    );
    let store = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    assert_eq!(
        store
            .get::<serde_json::Value>(ControlStripSettings::KEY)
            .unwrap(),
        Some(damaged.clone())
    );
    store
        .set(
            ControlStripSettings::KEY,
            &ControlStripSettings {
                collapsed: true,
                ..Default::default()
            },
        )
        .unwrap();
    ui.click("stage-more");
    scroll_click(&mut ui, "stage-retry-controls");
    until(&mut ui, |ui| ui.find("stage-expand").is_some());
    assert!(ui.find("stage-feedback").is_none());
    assert!(ui.find("stage-caption-toggle").is_none());

    // A second failure on resume must not trap the user behind Expand,
    // which cannot safely write to the unreadable section.
    ui.set_live_visible(false);
    store.set(ControlStripSettings::KEY, &damaged).unwrap();
    ui.set_live_visible(true);
    until(&mut ui, recovered_actions);
    assert!(ui.find("stage-expand").is_none());
    ui.click("stage-more");
    assert!(ui.back_gesture(BackGestureEvent::Committed));
    ui.frame(0.);
    assert!(element(&ui.elements(), "stage-more").focused);

    // A readable sibling can still navigate even when an invalid button
    // prevents persisting a change to the stored collapse preference.
    let mixed = serde_json::json!({
        "collapsed": true, "buttons": [{"id": 3}, {"id": "actor"}]
    });
    store.set(ControlStripSettings::KEY, &mixed).unwrap();
    ui.click("stage-more");
    scroll_click(&mut ui, "stage-retry-controls");
    until(&mut ui, |ui| ui.find("stage-actor").is_some());
    assert!(ui.find("stage-expand").is_none());
    ui.click("stage-actor");
    assert_eq!(ui.state.screen, Screen::Cards);
    assert_eq!(
        store
            .get::<serde_json::Value>(ControlStripSettings::KEY)
            .unwrap(),
        Some(mixed)
    );
}

fn next_setting(
    ui: &mut Runtime<State>,
    events: &mut tokio::sync::broadcast::Receiver<AppEvent>,
) -> String {
    use tokio::sync::broadcast::error::TryRecvError;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(0.);
        match events.try_recv() {
            Ok(AppEvent::Core(CoreEvent::SettingsChanged { key })) => return key,
            Ok(_) | Err(TryRecvError::Empty) => {}
            Err(error) => panic!("settings subscription failed: {error}"),
        }
        assert!(Instant::now() < deadline, "missing settings notification");
        std::thread::yield_now();
    }
}

#[test]
fn language_and_stage_actions_notify_committed_sections_and_unknown_buttons_cannot_write() {
    let strip = ControlStripSettings {
        buttons: ["stage", "caption", "bogus_button", "settings"]
            .into_iter()
            .map(|id| ControlStripButton {
                id: id.into(),
                label: id.into(),
                icon: String::new(),
                enabled: true,
            })
            .collect(),
        ..Default::default()
    };
    let (_root, paths, mut ui) = preview_stage(|store| {
        store.set(ControlStripSettings::KEY, &strip).unwrap();
        store
            .set(
                StageWindowSettings::KEY,
                &StageWindowSettings { visible: false },
            )
            .unwrap();
        store
            .set(
                CaptionsSettings::KEY,
                &CaptionsSettings {
                    enabled: false,
                    docking: "none".into(),
                    ..Default::default()
                },
            )
            .unwrap();
    });
    until(&mut ui, |ui| {
        ui.find_by_role_in("stage-controls", "button", "Show character")
            .is_ok()
    });
    let handle = ui.state.runtime_handle().unwrap();
    let mut events = handle.subscribe();
    let store = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    ui.click("stage-open-settings");
    until(&mut ui, |ui| {
        field(&ui.accessibility_json(), "general-language").is_some()
    });
    ui.update(|_, tx| {
        tx.scroll_into_view("general-language");
        tx.focus("general-language", true);
    });
    ui.frame(0.);
    ui.key(KeyEvent::from(Key::Text("ja".into())));
    ui.frame(0.);
    scroll_click(&mut ui, "general-save");
    assert_eq!(next_setting(&mut ui, &mut events), GeneralSettings::KEY);
    // Local notifications carry only the section key. Read the commit stamp
    // and language together from the row that notification invalidated.
    let (general, stamp) = store
        .get_with_updated_at::<GeneralSettings>(GeneralSettings::KEY)
        .unwrap()
        .unwrap();
    assert_eq!(general.language, "ja");
    assert!(stamp > 0);
    until(&mut ui, |ui| ui.find("general-saved").is_some());
    ui.click("settings-back");
    until(&mut ui, |ui| ui.find("stage-visibility").is_some());
    assert!(ui.find("stage-choose-model").is_none());
    ui.click("stage-visibility");
    assert_eq!(next_setting(&mut ui, &mut events), StageWindowSettings::KEY);
    let shown = || {
        store
            .get::<StageWindowSettings>(StageWindowSettings::KEY)
            .unwrap()
            .unwrap()
            .visible
    };
    assert!(shown());
    until(&mut ui, |ui| ui.find("stage-choose-model").is_some());
    ui.click("stage-more");
    scroll_click(&mut ui, "stage-more-visibility");
    assert_eq!(next_setting(&mut ui, &mut events), StageWindowSettings::KEY);
    assert!(!shown());
    assert!(ui.find("stage-choose-model").is_none());
    until(&mut ui, |ui| {
        ui.elements().iter().any(|e| {
            !e.exiting
                && !e.disabled
                && e.key.as_deref() == Some("stage-caption-toggle")
                && e.label.as_deref() == Some("Show captions")
        })
    });
    ui.click("stage-caption-toggle");
    let notified = [
        next_setting(&mut ui, &mut events),
        next_setting(&mut ui, &mut events),
    ];
    assert!(notified.iter().any(|key| key == CaptionsSettings::KEY));
    assert!(notified.iter().any(|key| key == ControlStripSettings::KEY));
    let caption = store
        .get::<CaptionsSettings>(CaptionsSettings::KEY)
        .unwrap()
        .unwrap();
    assert!(caption.enabled);
    assert_eq!(caption.docking, "bottom");
    let expected = ControlStripSettings {
        caption_open: true,
        ..strip
    };
    assert_eq!(
        store
            .get::<ControlStripSettings>(ControlStripSettings::KEY)
            .unwrap()
            .unwrap(),
        expected
    );
    assert!(
        ui.find_by_role_in("stage-controls", "switch", "Hide captions")
            .is_ok()
    );

    // An unrecognized saved row stays in the catalog but never gains a
    // clickable action. A distinct commit closes the observation window.
    assert!(
        !node(&ui.accessibility_json(), "stage-controls")
            .unwrap()
            .to_string()
            .contains("bogus_button")
    );
    assert!(ui.try_click("stage-bogus_button").is_err());
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(handle.update::<ThemeSettings>(|t| t.dark = !t.dark))
        .unwrap();
    assert_eq!(next_setting(&mut ui, &mut events), ThemeSettings::KEY);
    assert!(!shown());
    assert_eq!(
        store
            .get::<CaptionsSettings>(CaptionsSettings::KEY)
            .unwrap()
            .unwrap(),
        caption
    );
    assert_eq!(
        store
            .get::<ControlStripSettings>(ControlStripSettings::KEY)
            .unwrap()
            .unwrap(),
        expected
    );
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
