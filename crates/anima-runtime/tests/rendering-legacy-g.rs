// SPDX-License-Identifier: MIT

//! Runtime-owned rendering/acting configuration behavior. Flutter stage widget
//! parsers and widget state machines do not exist in the Rust product; these
//! tests pin the surviving typed contracts: cue kinds and actor routing, model
//! placement settings, per-kind render settings, catalog format aliases, and
//! settings updates through a real temporary profile.

use anima_core::acting::{ActCue, CueParser};
use anima_core::settings::{PositionScale, PositioningSettings, SettingsSection};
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
fn positioning_maps_parse_partial_defaults() {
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
    assert_eq!(PositioningSettings::KEY, "settings/positioning");
}

#[test]
fn catalog_formats_read_retired_renderers_as_vrm_and_reject_unknown_values() {
    for (wire, kind) in [("vrm", CatalogFormat::Vrm), ("inochi2d", CatalogFormat::Inochi2d)] {
        let parsed: CatalogFormat = serde_json::from_str(&format!("\"{wire}\"")).unwrap();
        assert_eq!(parsed, kind);
        assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{wire}\""));
    }
    for retired in [
        "live2d-zip",
        "live2d-directory",
        "spine-zip",
        "pmx-zip",
        "pmx-directory",
        "pmd",
    ] {
        let parsed: CatalogFormat = serde_json::from_str(&format!("\"{retired}\"")).unwrap();
        assert_eq!(parsed, CatalogFormat::Vrm);
        assert_eq!(serde_json::to_string(&parsed).unwrap(), "\"vrm\"");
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
        .update::<PositioningSettings>(|placements| {
            placements.models.insert(
                "hero".to_owned(),
                PositionScale {
                    x: 12.0,
                    y: -8.0,
                    scale: 2.0,
                },
            );
        })
        .await
        .unwrap();
    let saved = handle.settings::<PositioningSettings>().await.unwrap();
    assert_eq!(
        saved.models["hero"],
        PositionScale {
            x: 12.0,
            y: -8.0,
            scale: 2.0
        }
    );
    let error = handle
        .update::<PositioningSettings>(|placements| {
            placements.models.get_mut("hero").unwrap().scale = f64::INFINITY;
        })
        .await
        .err();
    assert!(matches!(error, Some(SettingsError::Invalid)));
    let unchanged = handle.settings::<PositioningSettings>().await.unwrap();
    assert_eq!(unchanged.models["hero"].scale, 2.0);
    runtime.shutdown().await.unwrap();
}
