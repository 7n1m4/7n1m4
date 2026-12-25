// SPDX-License-Identifier: MIT

//! Runtime-owned rendering/acting configuration behavior. Flutter stage widget
//! parsers and widget state machines do not exist in the Rust product; these
//! tests pin the surviving typed contracts: cue kinds and actor routing, model
//! placement settings, per-kind render settings, catalog format aliases, and
//! settings updates through a real temporary profile.

use anima_core::acting::{ActCue, CueParser};
use anima_core::settings::{
    Live2dSettings, MmdSettings, PositionScale, PositioningSettings, SettingsSection, SpineSettings,
};
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_types::{CatalogFormat, CueKind};
use serde_json::json;

fn cue(body: &str) -> Vec<ActCue> {
    CueParser::default().feed(&format!("<|ACT:{body}|>"), false)
}

#[test]
fn cue_kinds_serialize_as_exact_lowercase_names_and_reject_case_variants() {
    for (kind, wire) in [
        (CueKind::Emotion, "emotion"),
        (CueKind::Motion, "motion"),
        (CueKind::Vfx, "vfx"),
    ] {
        assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{wire}\""));
        assert_eq!(
            serde_json::from_str::<CueKind>(&format!("\"{wire}\"")).unwrap(),
            kind
        );
    }
    for bad in [
        "\"Emotion\"",
        "\"EMOTION\"",
        "\"Motion\"",
        "\"VFX\"",
        "\" emotion\"",
        "1",
        "null",
    ] {
        assert!(serde_json::from_str::<CueKind>(bad).is_err(), "{bad}");
    }
}

#[test]
fn cue_parser_scopes_actor_ids_and_defaults_missing_actor() {
    let mut parser = CueParser::default();
    let defaulted = parser.feed("<|ACT:emotion=happy|>", false);
    assert_eq!(defaulted[0].actor_id, "default");
    assert_eq!(parser.feed("<|ACTOR:pet-1|>", false).len(), 0);
    let scoped = parser.feed("<|ACT:motion=wave,actor=pet-1|>", false);
    assert_eq!(scoped[0].actor_id, "pet-1");
    assert_eq!(scoped[0].kind, CueKind::Motion);
}

#[test]
fn cue_intensity_clamps_to_unit_interval_and_defaults_on_non_finite() {
    assert_eq!(cue("emotion=happy,intensity=2.5")[0].intensity, 1.0);
    assert_eq!(cue("emotion=happy,intensity=-1")[0].intensity, 0.0);
    assert_eq!(cue("emotion=happy,intensity=0.25")[0].intensity, 0.25);
    assert_eq!(cue("emotion=happy,intensity=NaN")[0].intensity, 0.7);
}

#[test]
fn positioning_scale_defaults_missing_axes_and_keeps_values_verbatim() {
    let identity = PositionScale::default();
    assert_eq!((identity.x, identity.y, identity.scale), (0.0, 0.0, 1.0));
    let partial: PositionScale = serde_json::from_value(json!({"y": 2})).unwrap();
    assert_eq!((partial.x, partial.y, partial.scale), (0.0, 2.0, 1.0));
    let raw: PositionScale = serde_json::from_value(json!({
        "x": 200000.0, "y": -200000.0, "scale": 99.0, "unknown": true
    }))
    .unwrap();
    assert_eq!((raw.x, raw.y, raw.scale), (200000.0, -200000.0, 99.0));
    assert!(serde_json::from_value::<PositionScale>(json!({"x": "nope"})).is_err());
    assert!(serde_json::from_value::<PositionScale>(json!([])).is_err());
}

#[test]
fn positioning_maps_and_spine_mmd_live2d_settings_parse_partial_defaults() {
    let positioning: PositioningSettings =
        serde_json::from_value(json!({"models": {"hero": {"x": 4}}})).unwrap();
    assert_eq!(
        positioning.models["hero"],
        PositionScale {
            x: 4.0,
            y: 0.0,
            scale: 1.0
        }
    );
    assert!(serde_json::from_value::<PositioningSettings>(json!({"models": "x"})).is_err());

    let spine: SpineSettings = serde_json::from_value(json!({"maxFps": 30})).unwrap();
    assert_eq!(spine.max_fps, 30);
    assert_eq!(spine.render_scale, 1.0);
    assert_eq!(spine.mix_duration, 0.2);
    assert!(spine.idle_animation_enabled);
    assert_eq!(spine.scale_pos, PositionScale::default());
    assert!(serde_json::from_value::<SpineSettings>(json!({"renderScale": "abc"})).is_err());
    assert!(serde_json::from_value::<SpineSettings>(json!({"maxFps": -1})).is_err());

    let mmd: MmdSettings = serde_json::from_value(json!({"mmdRenderScale": 0.1})).unwrap();
    assert_eq!(mmd.mmd_render_scale, 0.1);
    assert!(mmd.mmd_idle_animation_enabled);
    assert!(serde_json::from_value::<MmdSettings>(json!({"mmdIdleAnimationEnabled": 1})).is_err());

    let live2d: Live2dSettings = serde_json::from_value(json!({
        "live2dMaxFps": 30, "live2dFollowSpeed": 0.0, "live2dDisableFocus": true
    }))
    .unwrap();
    assert_eq!(live2d.live2d_max_fps, 30);
    assert_eq!(live2d.live2d_follow_speed, 0.0);
    assert!(live2d.live2d_disable_focus);
    assert!(live2d.live2d_auto_blink_enabled);
    assert!(
        serde_json::from_value::<Live2dSettings>(json!({"live2dFollowSpeed": "fast"})).is_err()
    );

    assert_eq!(PositioningSettings::KEY, "settings/positioning");
    assert_eq!(SpineSettings::KEY, "settings/spine");
    assert_eq!(MmdSettings::KEY, "settings/mmd");
    assert_eq!(Live2dSettings::KEY, "settings/live2d");
}

#[test]
fn catalog_formats_use_kebab_wire_aliases_and_reject_unknown_values() {
    for (wire, kind) in [
        ("vrm", CatalogFormat::Vrm),
        ("live2d-zip", CatalogFormat::Live2dZip),
        ("live2d-directory", CatalogFormat::Live2dDirectory),
        ("pmx-zip", CatalogFormat::PmxZip),
        ("pmx-directory", CatalogFormat::PmxDirectory),
        ("pmd", CatalogFormat::Pmd),
        ("spine-zip", CatalogFormat::SpineZip),
    ] {
        let parsed: CatalogFormat = serde_json::from_str(&format!("\"{wire}\"")).unwrap();
        assert_eq!(parsed, kind);
        assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{wire}\""));
    }
    for bad in ["gltf", "", "live2dzip", "VRM"] {
        assert!(serde_json::from_str::<CatalogFormat>(&format!("\"{bad}\"")).is_err());
    }
}

#[tokio::test]
async fn stage_render_settings_update_through_profile_and_reject_nonfinite() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    handle
        .update::<SpineSettings>(|spine| {
            spine.max_fps = 60;
            spine.render_scale = 2.0;
            spine.scale_pos = PositionScale {
                x: 12.0,
                y: -8.0,
                scale: 2.0,
            };
        })
        .await
        .unwrap();
    let saved = handle.settings::<SpineSettings>().await.unwrap();
    assert_eq!(saved.max_fps, 60);
    assert_eq!(saved.render_scale, 2.0);
    assert_eq!(
        saved.scale_pos,
        PositionScale {
            x: 12.0,
            y: -8.0,
            scale: 2.0
        }
    );
    let error = handle
        .update::<SpineSettings>(|spine| spine.render_scale = f64::INFINITY)
        .await
        .unwrap_err();
    assert!(matches!(error, SettingsError::Invalid));
    let unchanged = handle.settings::<SpineSettings>().await.unwrap();
    assert_eq!(unchanged.render_scale, 2.0);
    runtime.shutdown().await.unwrap();
}
