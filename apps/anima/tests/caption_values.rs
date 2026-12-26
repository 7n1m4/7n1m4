// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::{
    CaptionsSettings, CardsSettings, HeadTetheredCaptionOffset, SettingsSection,
};
use anima_runtime::{ProfilePaths, Runtime as Profile, settings::valid_captions};
use anima_store::{Database, SettingsRepo};
use rune::{ElementInfo, Env, Runtime};
use serde_json::{Value, json};

const SIZE: (f32, f32) = (450., 600.);
const DT: f64 = 1. / 60.;

fn run<T>(task: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(task)
}

// Inject the original persisted shape before the shell reads it. In particular,
// going through a typed update here would erase the legacy spelling under test.
fn surface(scene: &str, source: Option<Value>) -> (tempfile::TempDir, Runtime<State>) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    if let Some(source) = source {
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        SettingsRepo::new(db)
            .set(CaptionsSettings::KEY, &source)
            .unwrap();
    }
    let profile = Profile::open(paths).unwrap();
    let handle = profile.handle();
    run(async {
        handle.skip_onboarding().await.unwrap();
        if scene == "caption-stage" {
            let card = handle
                .create_card(
                    "Mira",
                    r#"{"name":"Mira","description":"Watches the rain."}"#.into(),
                )
                .await
                .unwrap();
            let session = handle
                .create_session_with_metadata("Rain", json!({"characterId":card.id}))
                .await
                .unwrap();
            handle.activate_session(Some(&session.id)).await.unwrap();
            handle
                .update::<CardsSettings>(move |cards| cards.active_card_id = card.id)
                .await
                .unwrap();
        }
    });
    let ui = test_app_with_runtime(scene, SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    (dir, ui)
}

fn current(ui: &Runtime<State>, key: &str) -> Option<ElementInfo> {
    ui.elements()
        .into_iter()
        .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(key))
}

fn until(ui: &mut Runtime<State>, ready: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        if ready(ui) {
            return;
        }
        assert!(Instant::now() < deadline, "caption state did not settle");
        std::thread::yield_now();
    }
}

fn style(ui: &Runtime<State>) -> CaptionsSettings {
    run(ui
        .state
        .runtime_handle()
        .unwrap()
        .settings::<CaptionsSettings>())
    .unwrap()
}

fn assert_bar(ui: &mut Runtime<State>, top: bool, size: f32, alpha: f32) {
    until(ui, |ui| ui.find("stage-caption-active").is_some());
    let bar = current(ui, "stage-captions").unwrap();
    assert_eq!(bar.rect[1] < SIZE.1 / 2., top);
    // The stage applies the percentage to its 85%-opaque panel, not the text.
    assert!((bar.fill.a - alpha).abs() < 0.001);
    let line = current(ui, "stage-caption-active").unwrap();
    assert_eq!(line.text.as_deref(), Some("Hello, café."));
    assert!(line.visible[2] > 0. && line.visible[3] > 0.);
    assert!((line.text_style.unwrap().size - size).abs() < 0.001);
}

#[test]
fn the_first_reply_uses_a_bottom_bar_for_absent_and_empty_preferences() {
    for source in [None, Some(json!({}))] {
        let has_row = source.is_some();
        let (_dir, mut ui) = surface("caption-stage", source);
        assert_bar(&mut ui, false, 16., 0.17);
        assert!(current(&ui, "stage-caption-plank").is_none());
        let settings = style(&ui);
        assert!(settings.enabled && !settings.head_tethered_caption_enabled);
        assert_eq!(settings.docking, "bottom");
        assert_eq!((settings.font_size, settings.opacity), (100., 20.));
        assert_eq!(
            settings.head_tethered_caption_offset,
            HeadTetheredCaptionOffset { x: 0., y: -15. }
        );
        assert_eq!(settings.head_tethered_caption_follow_strength, 100.);
        let saved = run(ui
            .state
            .runtime_handle()
            .unwrap()
            .saved_settings::<CaptionsSettings>())
        .unwrap();
        assert_eq!(saved.is_some(), has_row);
    }
}

#[test]
fn the_stage_scales_saved_text_and_alpha_with_current_font_spelling_taking_precedence() {
    for (row, size, alpha) in [
        (
            json!({"docking":"top","fontSize":150,"opacity":40}),
            24.,
            0.34,
        ),
        (
            json!({"docking":"top","font_size":150,"opacity":40}),
            24.,
            0.34,
        ),
        (
            json!({"docking":"top","fontSize":90,"font_size":150,"opacity":40}),
            14.4,
            0.34,
        ),
    ] {
        let (_dir, mut ui) = surface("caption-stage", Some(row));
        assert_bar(&mut ui, true, size, alpha);
    }
}

#[test]
fn top_bar_and_independent_plank_share_saved_style_without_losing_signed_offsets() {
    let (_dir, mut ui) = surface(
        "caption-stage",
        Some(json!({
            "enabled":true, "docking":"top", "fontSize":150, "opacity":70,
            "headTetheredCaptionEnabled":true, "headTetheredCaptionOffset":{"x":5,"y":-8},
            "headTetheredCaptionFollowStrength":40
        })),
    );
    assert_bar(&mut ui, true, 24., 0.595);
    until(&mut ui, |ui| ui.find("stage-caption-phrase").is_some());
    let plank = current(&ui, "stage-caption-plank").unwrap();
    assert!((plank.fill.a - 0.595).abs() < 0.001);
    let settings = style(&ui);
    assert!(settings.enabled && settings.head_tethered_caption_enabled);
    assert_eq!(settings.docking, "top");
    assert_eq!((settings.font_size, settings.opacity), (150., 70.));
    assert_eq!(
        settings.head_tethered_caption_offset,
        HeadTetheredCaptionOffset { x: 5., y: -8. }
    );
    assert_eq!(settings.head_tethered_caption_follow_strength, 40.);
}

#[test]
fn legacy_extremes_are_bounded_for_paint_without_replacing_the_stored_values() {
    for enabled in [false, true] {
        let (_dir, mut ui) = surface(
            "caption-stage",
            Some(json!({
                "enabled":enabled, "docking":"top", "font_size":300, "opacity":-10,
                "headTetheredCaptionEnabled":true, "headTetheredCaptionOffset":{"x":7,"y":-3},
                "headTetheredCaptionFollowStrength":250
            })),
        );
        until(&mut ui, |ui| ui.find("stage-caption-error").is_some());
        if enabled {
            assert_bar(&mut ui, true, 32., 0.);
        } else {
            assert!(current(&ui, "stage-captions").is_none());
            assert!(current(&ui, "stage-caption-plank").is_none());
        }
        let settings = style(&ui);
        assert!(!valid_captions(&settings));
        assert_eq!(settings.enabled, enabled);
        assert_eq!(settings.docking, "top");
        assert_eq!((settings.font_size, settings.opacity), (300., -10.));
        assert!(settings.head_tethered_caption_enabled);
        assert_eq!(
            settings.head_tethered_caption_offset,
            HeadTetheredCaptionOffset { x: 7., y: -3. }
        );
        assert_eq!(settings.head_tethered_caption_follow_strength, 250.);
    }
}

#[test]
fn only_an_unknown_string_gets_a_presentation_fallback_not_a_savable_dock() {
    for (dock, key) in [
        ("top", "stage-captions"),
        ("head", "stage-caption-plank"),
        ("bogus", "stage-caption-error"),
    ] {
        let (_dir, mut ui) = surface("caption-stage", Some(json!({"docking":dock})));
        until(&mut ui, |ui| ui.find(key).is_some());
        match dock {
            "top" => assert_bar(&mut ui, true, 16., 0.17),
            "head" => assert!(current(&ui, "stage-captions").is_none()),
            _ => {
                assert_bar(&mut ui, false, 16., 0.17);
                let draft = style(&ui);
                assert!(draft.docking.is_empty() && !valid_captions(&draft));
                continue;
            }
        }
        let handle = ui.state.runtime_handle().unwrap();
        run(handle.update::<CaptionsSettings>(|s| s.docking = "none".into())).unwrap();
        until(&mut ui, |ui| {
            current(ui, "stage-captions").is_none() && current(ui, "stage-caption-plank").is_none()
        });
        assert_eq!(style(&ui).docking, "none");
    }
    let (_dir, mut ui) = surface("caption-stage", Some(json!({"docking":null})));
    until(&mut ui, |ui| ui.find("stage-caption-retry").is_some());
    assert!(current(&ui, "stage-captions").is_none());
}

fn assert_alert(ui: &mut Runtime<State>, key: &'static str, message: &str) {
    until(ui, |ui| current(ui, key).is_some());
    ui.update(move |_, tx| tx.scroll_into_view(key));
    until(ui, |ui| {
        current(ui, key).is_some_and(|e| e.visible[3] > 0. && e.opacity > 0.)
    });
    let alert = current(ui, key).unwrap();
    assert_eq!(alert.role, "alert");
    assert!(alert.text.as_deref() == Some(message));
    assert!(alert.visible[2] > 0. && !alert.text_cut);
    assert!(current(ui, "caption-save").unwrap().disabled);
    assert!(current(ui, "caption-saved").is_none());
}

#[test]
fn a_private_dock_name_produces_only_the_fixed_error_until_an_explicit_correction() {
    const MARKER: &str = "PRIVATE-docking-value";
    let (_dir, mut ui) = surface(
        "caption-settings",
        Some(json!({"docking":MARKER,"opacity":40})),
    );
    assert_alert(
        &mut ui,
        "caption-error",
        "Captions settings contain invalid values. Check each field and try again.",
    );
    assert!(!ui.accessibility_json().to_string().contains(MARKER));
    assert!(!valid_captions(&style(&ui)));
    ui.update(|_, tx| tx.scroll_into_view("caption-dock-bottom"));
    ui.frame(DT);
    ui.click("caption-dock-bottom");
    until(&mut ui, |ui| current(ui, "caption-preview-bar").is_some());
    assert!(current(&ui, "caption-error").is_none());
    assert!(!current(&ui, "caption-save").unwrap().disabled);
    assert!(style(&ui).docking.is_empty());
    ui.update(|_, tx| tx.scroll_into_view("caption-save"));
    ui.frame(DT);
    ui.click("caption-save");
    until(&mut ui, |ui| current(ui, "caption-saved").is_some());
    let saved = style(&ui);
    assert!(valid_captions(&saved));
    assert_eq!(saved.docking, "bottom");
    assert_eq!(saved.opacity, 40.);
}

fn assert_read_only(source: Value) {
    let (_dir, mut ui) = surface("caption-settings", Some(source));
    assert_alert(
        &mut ui,
        "caption-load-error",
        "Captions settings contain invalid values. Retry after correcting the saved settings.",
    );
    assert!(!current(&ui, "caption-retry").unwrap().disabled);
    assert!(current(&ui, "caption-enabled").is_none());
    assert!(current(&ui, "caption-preview-bar").is_none());
    assert!(current(&ui, "stage-caption-plank").is_none());
}

#[test]
fn undecodable_caption_fields_offer_retry_instead_of_an_editable_default_or_raw_error() {
    let (_dir, mut ui) = surface("caption-settings", None);
    until(&mut ui, |ui| current(ui, "caption-preview-bar").is_some());
    let defaults = style(&ui);
    assert_eq!(defaults.docking, "bottom");
    assert_eq!((defaults.font_size, defaults.opacity), (100., 20.));
    drop(ui);
    assert_read_only(json!({
        "docking":"side", "fontSize":201, "opacity":-1, "layoutMode":"triple",
        "headTetheredCaptionFollowStrength":101, "resetTrigger":-1
    }));
    // Nonfinite input serializes as null, never as a legitimate opacity.
    assert_read_only(json!({"docking":"sideways", "fontSize":"not-a-number", "opacity":f64::NAN}));
    assert_read_only(json!({"layoutMode":{"single":null}}));
}

#[test]
fn head_placement_respects_explicit_visibility_and_malformed_rows_remain_read_only() {
    let (_dir, mut ui) = surface(
        "caption-stage",
        Some(json!({
            "docking":"head", "headTetheredCaptionEnabled":true,
            "headTetheredCaptionOffset":{"x":8,"y":-40}, "headTetheredCaptionFollowStrength":65
        })),
    );
    until(&mut ui, |ui| ui.find("stage-caption-phrase").is_some());
    assert!(current(&ui, "stage-captions").is_none());
    let settings = style(&ui);
    assert_eq!(settings.docking, "head");
    assert_eq!(
        settings.head_tethered_caption_offset,
        HeadTetheredCaptionOffset { x: 8., y: -40. }
    );
    assert_eq!(settings.head_tethered_caption_follow_strength, 65.);
    let handle = ui.state.runtime_handle().unwrap();
    run(handle.update::<CaptionsSettings>(|c| c.docking = "none".into())).unwrap();
    until(&mut ui, |ui| current(ui, "stage-caption-plank").is_none());
    assert!(current(&ui, "stage-captions").is_none());
    run(handle.update::<CaptionsSettings>(|c| c.docking = "bottom".into())).unwrap();
    assert_bar(&mut ui, false, 16., 0.17);
    assert!(current(&ui, "stage-caption-plank").is_some());
    run(handle.update::<CaptionsSettings>(|c| c.enabled = false)).unwrap();
    until(&mut ui, |ui| current(ui, "stage-caption-plank").is_none());
    assert!(current(&ui, "stage-captions").is_none());
    assert_read_only(json!({
        "headTetheredCaptionEnabled":"yes", "headTetheredCaptionOffset":"left",
        "headTetheredCaptionFollowStrength":"hard"
    }));
}
