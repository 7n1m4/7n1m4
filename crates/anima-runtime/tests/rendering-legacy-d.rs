// SPDX-License-Identifier: MIT

//! Runtime-owned rendering settings: per-kind defaults, map-only placement
//! parsing, stage-model catalog aliases, cache-directory scoping, scene tint
//! ARGB parsing, control-strip enabled overrides, caption/head-tethered flags
//! and stage-window persistence.
//!
//! Flutter-only value objects (stage status lifecycle, snapshots, runtime
//! exceptions) and pure widgets (overlay paint, presence chip, resource
//! island, overlay state machine) have no Rust counterpart here; they map to
//! the closest typed settings surface instead.

use anima_core::settings::{
    default_control_strip_buttons, CaptionLayoutMode, CaptionsSettings, ControlStripSettings,
    HeadTetheredCaptionOffset, Live2dSettings, MmdSettings, PositionScale, SettingsSection,
    SpineSettings, StageModelSettings, StageWindowSettings,
};
use anima_runtime::settings::{valid_captions, PublicSection, SettingsError};
use anima_runtime::{ProfilePaths, Runtime, RuntimeHandle};
use anima_types::{CatalogDescriptor, CatalogFormat};
use serde_json::{json, Value};
use tempfile::TempDir;

fn profile() -> (TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

async fn open(paths: &ProfilePaths) -> Runtime {
    let paths = paths.clone();
    tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap()
}

fn seed_section<S: PublicSection>(paths: &ProfilePaths, raw: &str) -> impl Fn() -> (String, i64) {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, 0)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![S::KEY, raw],
        )
        .unwrap();
    move || {
        connection
            .query_row(
                "select value, updated_at from settings where key = ?1",
                [S::KEY],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap()
    }
}

async fn assert_malformed_section_preserved<S: PublicSection>(
    paths: &ProfilePaths,
    handle: &RuntimeHandle,
    malformed: &str,
    edit: impl FnOnce(&mut S) + Send + 'static,
) {
    let snapshot = seed_section::<S>(paths, malformed);
    let seeded = snapshot();
    assert_eq!(seeded.0, malformed);
    let rejected = |error| {
        if S::KEY == CaptionsSettings::KEY {
            assert!(matches!(error, Some(SettingsError::Invalid)));
        } else {
            assert!(matches!(error, Some(SettingsError::Storage)));
        }
    };
    rejected(handle.settings::<S>().await.err());
    rejected(handle.saved_settings::<S>().await.err());
    assert_eq!(snapshot(), seeded, "read rewrote {}", S::KEY);
    rejected(handle.update::<S>(edit).await.err());
    assert_eq!(snapshot(), seeded, "edit rewrote {}", S::KEY);
}

#[test]
fn per_kind_render_settings_defaults_and_rejected_wrong_types() {
    let spine: SpineSettings = serde_json::from_value(json!({})).unwrap();
    assert_eq!(spine.max_fps, 0);
    assert_eq!(spine.render_scale, 1.0);
    assert_eq!(spine.mix_duration, 0.2);
    assert_eq!(spine.animation_speed, 1.0);
    assert!(spine.idle_animation_enabled);

    let mmd: MmdSettings = serde_json::from_value(json!({})).unwrap();
    assert!(mmd.mmd_idle_animation_enabled);
    assert_eq!(mmd.mmd_render_scale, 1.0);

    let live2d: Live2dSettings = serde_json::from_value(json!({})).unwrap();
    assert_eq!(live2d.live2d_follow_speed, 0.5);
    assert_eq!(live2d.live2d_max_fps, 0);
    assert!(live2d.live2d_idle_animation_enabled);
    assert!(live2d.live2d_auto_blink_enabled);

    // Wrong shapes fail closed rather than silently clamping.
    assert!(serde_json::from_value::<SpineSettings>(json!({"maxFps": "fast"})).is_err());
    assert!(serde_json::from_value::<MmdSettings>(json!({"mmdIdleAnimationEnabled": 1})).is_err());
    assert!(serde_json::from_value::<Live2dSettings>(json!({"live2dMaxFps": -1})).is_err());
}

#[test]
fn position_scale_is_map_only_with_partial_defaults_and_ignored_unknown_keys() {
    assert_eq!(
        serde_json::from_str::<PositionScale>("{}").unwrap(),
        PositionScale {
            x: 0.0,
            y: 0.0,
            scale: 1.0
        }
    );
    assert!(serde_json::from_str::<PositionScale>("null").is_err());
    assert!(serde_json::from_str::<PositionScale>("42").is_err());
    assert!(serde_json::from_str::<PositionScale>("[1, 2]").is_err());

    let partial: PositionScale = serde_json::from_str("{\"y\": 2.5}").unwrap();
    assert_eq!(partial.x, 0.0);
    assert_eq!(partial.y, 2.5);
    assert_eq!(partial.scale, 1.0);

    let kept: PositionScale = serde_json::from_str(r#"{"x": 1.0, "note": "keep"}"#).unwrap();
    assert_eq!(kept.x, 1.0);
    assert_eq!(kept.y, 0.0);
    assert_eq!(kept.scale, 1.0);
}

#[tokio::test]
async fn stage_model_catalog_round_trips_descriptors_and_rejects_unknown_format() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    let entry: CatalogDescriptor = serde_json::from_value(json!({
        "id": "vrm-1", "name": "Vrm One", "format": "vrm",
        "source": "file", "file": "/models/vrm-1.vrm", "url": ""
    }))
    .unwrap();
    let entry2: CatalogDescriptor = serde_json::from_value(json!({
        "id": "live2d-2", "name": "Live2 Two", "format": "live2d-zip",
        "source": "url", "file": "", "url": "https://example.invalid/l2"
    }))
    .unwrap();

    handle
        .update::<StageModelSettings>(|models| {
            models.model_id = "live2d-2".into();
            models.catalog = vec![entry, entry2];
        })
        .await
        .unwrap();

    let saved = handle.settings::<StageModelSettings>().await.unwrap();
    assert_eq!(saved.model_id, "live2d-2");
    assert_eq!(saved.catalog.len(), 2);
    assert_eq!(saved.catalog[0].format, CatalogFormat::Vrm);
    assert_eq!(saved.catalog[1].format, CatalogFormat::Live2dZip);

    assert_malformed_section_preserved::<StageModelSettings>(
        &paths,
        &handle,
        r#"{"modelId": "vrm-1", "catalog": "not-a-list"}"#,
        |models| models.model_id = "live2d-2".into(),
    )
    .await;

    // Unknown wire alias is rejected at parse time.
    assert!(serde_json::from_value::<CatalogDescriptor>(json!({
        "id": "x", "name": "X", "format": "gltf",
        "source": "file", "file": "/x.gltf", "url": ""
    }))
    .is_err());

    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn runtime_cache_directory_is_profile_scoped() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    assert_eq!(handle.cache_directory().unwrap(), paths.cache);

    let (other_dir, other_paths) = profile();
    let other = open(&other_paths).await;
    assert_ne!(other.handle().cache_directory().unwrap(), paths.cache);
    assert!(other_paths.cache.starts_with(other_dir.path()));

    runtime.shutdown().await.unwrap();
    other.shutdown().await.unwrap();
}

#[tokio::test]
async fn scene_tints_store_opaque_argb_and_reject_malformed_hex() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    let red = handle
        .add_scene(Some("#ff0000".into()), None)
        .await
        .unwrap();
    assert_eq!(red.tint, Some(0xffff0000));
    assert_eq!(red.label, "Tint #ff0000");

    let alpha = handle
        .add_scene(Some("80ff0000".into()), None)
        .await
        .unwrap();
    assert_eq!(alpha.tint, Some(0x80ff0000));

    assert!(handle.add_scene(Some("ff00".into()), None).await.is_err());
    assert!(handle.add_scene(Some("zzzzzz".into()), None).await.is_err());

    let library = handle.scenes().await.unwrap();
    assert!(library.entries().iter().any(|e| e.tint == Some(0xffff0000)));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn control_strip_enabled_overrides_persist_and_catalog_stays_intact() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    let before = handle.settings::<ControlStripSettings>().await.unwrap();
    assert_eq!(before.enabled_buttons.get("stage"), Some(&true));
    assert_eq!(before.enabled_buttons.get("caption"), Some(&true));
    assert_eq!(before.buttons, default_control_strip_buttons());

    handle
        .update::<ControlStripSettings>(|strip| {
            strip.enabled_buttons.insert("stage".into(), false);
            strip.enabled_buttons.insert("caption".into(), false);
        })
        .await
        .unwrap();

    let after = handle.settings::<ControlStripSettings>().await.unwrap();
    assert!(!after.enabled_buttons["stage"]);
    assert!(!after.enabled_buttons["caption"]);
    assert_eq!(after.buttons, before.buttons);
    assert_eq!(after.buttons_version, before.buttons_version);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn captions_and_head_tethered_settings_round_trip_and_fail_closed() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    let defaults = handle.settings::<CaptionsSettings>().await.unwrap();
    assert!(defaults.enabled);
    assert_eq!(defaults.font_size, 100.0);
    assert_eq!(defaults.opacity, 20.0);
    assert_eq!(defaults.docking, "bottom");
    assert!(!defaults.head_tethered_caption_enabled);
    assert_eq!(defaults.head_tethered_caption_offset.x, 0.0);
    assert_eq!(defaults.head_tethered_caption_offset.y, -15.0);
    assert_eq!(defaults.head_tethered_caption_follow_strength, 100.0);

    handle
        .update::<CaptionsSettings>(|captions| {
            captions.enabled = false;
            captions.docking = "head".into();
            captions.head_tethered_caption_enabled = true;
            captions.head_tethered_caption_offset = HeadTetheredCaptionOffset { x: 4.0, y: -6.0 };
            captions.head_tethered_caption_follow_strength = 33.0;
        })
        .await
        .unwrap();

    let saved = handle.settings::<CaptionsSettings>().await.unwrap();
    assert!(!saved.enabled);
    assert_eq!(saved.docking, "head");
    assert!(saved.head_tethered_caption_enabled);
    assert_eq!(saved.head_tethered_caption_offset.x, 4.0);
    assert_eq!(saved.head_tethered_caption_offset.y, -6.0);
    assert_eq!(saved.head_tethered_caption_follow_strength, 33.0);

    for malformed in [
        r#"{"enabled":"false"}"#,
        r#"{"headTetheredCaptionOffset":[4.0,-6.0]}"#,
    ] {
        assert_malformed_section_preserved::<CaptionsSettings>(&paths, &handle, malformed, |s| {
            s.docking = "top".into();
        })
        .await;
    }

    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn absent_caption_keys_do_not_create_preferences_or_share_draft_offsets() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let defaults = handle.settings::<CaptionsSettings>().await.unwrap();
    assert!(handle
        .saved_settings::<CaptionsSettings>()
        .await
        .unwrap()
        .is_none());
    let mut expected = json!({
        "enabled": true, "fontSize": 100.0, "opacity": 20.0, "docking": "bottom",
        "followStageVisibility": true, "followStagePosition": true, "layoutMode": "single",
        "resetTrigger": 0, "headTetheredCaptionEnabled": false,
        "headTetheredCaptionOffset": {"x": 0.0, "y": -15.0},
        "headTetheredCaptionFollowStrength": 100.0
    });
    assert_eq!(serde_json::to_value(&defaults).unwrap(), expected);

    let snapshot = seed_section::<CaptionsSettings>(&paths, "{}");
    let mut draft = handle
        .saved_settings::<CaptionsSettings>()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(draft, defaults);
    assert!(valid_captions(&draft));
    draft.head_tethered_caption_offset.x = 999.;
    let next = handle.settings::<CaptionsSettings>().await.unwrap();
    assert_ne!(
        draft.head_tethered_caption_offset,
        next.head_tethered_caption_offset
    );
    assert_eq!(next, defaults);
    assert_eq!(snapshot(), ("{}".into(), 0));

    let saved = handle
        .update::<CaptionsSettings>(|c| c.docking = "none".into())
        .await
        .unwrap();
    assert!(valid_captions(&saved));
    expected["docking"] = json!("none");
    assert_eq!(
        serde_json::from_str::<Value>(&snapshot().0).unwrap(),
        expected
    );
    drop(snapshot);
    runtime.shutdown().await.unwrap();
    let reopened = open(&paths).await;
    assert_eq!(
        reopened
            .handle()
            .saved_settings::<CaptionsSettings>()
            .await
            .unwrap(),
        Some(saved)
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn sparse_caption_edits_keep_present_choices_and_future_fields() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    for (source, enabled, font, opacity, dock) in [
        (json!({"enabled":false}), false, 100., 20., "bottom"),
        (
            json!({"enabled":false,"fontSize":77.0}),
            false,
            77.,
            20.,
            "bottom",
        ),
        (
            json!({"fontSize":150.0,"opacity":50.0}),
            true,
            150.,
            50.,
            "bottom",
        ),
        (
            json!({"enabled":true,"customKey":"customValue"}),
            true,
            100.,
            20.,
            "bottom",
        ),
        (
            json!({"docking":"top","futureKey":"keep-me"}),
            true,
            100.,
            20.,
            "top",
        ),
    ] {
        let snapshot = seed_section::<CaptionsSettings>(&paths, &source.to_string());
        let mut expected = CaptionsSettings {
            enabled,
            font_size: font,
            opacity,
            docking: dock.into(),
            ..Default::default()
        };
        let draft = handle.settings::<CaptionsSettings>().await.unwrap();
        assert_eq!(draft, expected);
        assert!(valid_captions(&draft));
        assert_eq!(snapshot(), (source.to_string(), 0));
        expected.follow_stage_position = false;
        let saved = handle
            .update::<CaptionsSettings>(|c| c.follow_stage_position = false)
            .await
            .unwrap();
        assert_eq!(saved, expected);
        assert!(valid_captions(&saved));
        let row: Value = serde_json::from_str(&snapshot().0).unwrap();
        assert_eq!(row["fontSize"], font);
        assert_eq!(row["opacity"], opacity);
        assert_eq!(row["docking"], dock);
        assert_eq!(row["enabled"], enabled);
        assert_eq!(row["resetTrigger"], 0);
        assert_eq!(row["headTetheredCaptionOffset"], json!({"x":0.0,"y":-15.0}));
        assert_eq!(row.get("futureKey"), source.get("futureKey"));
        assert_eq!(row.get("customKey"), source.get("customKey"));
        let typed = serde_json::to_value(&expected).unwrap();
        for (key, value) in typed.as_object().unwrap() {
            assert_eq!(
                row.get(key),
                Some(value),
                "missing caption preference: {key}"
            );
        }
        assert_eq!(
            handle.settings::<CaptionsSettings>().await.unwrap(),
            expected
        );
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn caption_aliases_migrate_only_after_a_valid_edit_and_never_rescue_bad_current_fields() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    for (source, font) in [
        (r#"{"font_size":90}"#, 90.),
        (r#"{"font_size":120.0}"#, 120.),
        (r#"{"font_size":123.0}"#, 123.),
        (r#"{"fontSize":80,"font_size":120}"#, 80.),
    ] {
        let snapshot = seed_section::<CaptionsSettings>(&paths, source);
        let draft = handle.settings::<CaptionsSettings>().await.unwrap();
        assert_eq!(draft.font_size, font);
        assert!(valid_captions(&draft));
        assert_eq!(snapshot(), (source.into(), 0));
        let saved = handle
            .update::<CaptionsSettings>(|c| c.opacity = 35.)
            .await
            .unwrap();
        assert_eq!((saved.font_size, saved.opacity), (font, 35.));
        let row: Value = serde_json::from_str(&snapshot().0).unwrap();
        assert_eq!(row["fontSize"], font);
        assert!(!row.as_object().unwrap().contains_key("font_size"));
    }
    for malformed in [
        r#"{"fontSize":null,"font_size":150}"#,
        r#"{"fontSize":"big","font_size":150}"#,
        r#"{"font_size":"big"}"#,
        r#"{"unknownKey":"keep","fontSize":999,"enabled":"yes"}"#,
    ] {
        assert_malformed_section_preserved::<CaptionsSettings>(&paths, &handle, malformed, |c| {
            c.enabled = false
        })
        .await;
    }
    for source in [
        r#"{"font_size":999.0}"#,
        r#"{"font_size":999}"#,
        r#"{"fontSize":999,"font_size":80}"#,
    ] {
        let snapshot = seed_section::<CaptionsSettings>(&paths, source);
        let draft = handle.settings::<CaptionsSettings>().await.unwrap();
        assert_eq!(draft.font_size, 999.);
        let projected = serde_json::to_value(&draft).unwrap();
        assert_eq!(projected["fontSize"], 999.);
        assert!(projected.get("font_size").is_none());
        assert!(!valid_captions(&draft));
        assert!(matches!(
            handle.set_caption_visibility(false).await,
            Err(SettingsError::Invalid)
        ));
        assert_eq!(snapshot(), (source.into(), 0));
        let saved = handle
            .update::<CaptionsSettings>(|c| c.font_size = 150.)
            .await
            .unwrap();
        assert_eq!(saved.font_size, 150.);
        let row: Value = serde_json::from_str(&snapshot().0).unwrap();
        assert_eq!(row["fontSize"], 150.);
        assert!(row.get("font_size").is_none());
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn caption_switches_refuse_coercion_but_keep_explicit_false_and_true() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    for key in [
        "enabled",
        "followStageVisibility",
        "followStagePosition",
        "headTetheredCaptionEnabled",
    ] {
        for bad in [json!("yes"), json!(1), json!(0), Value::Null] {
            let source = json!({(key):bad}).to_string();
            assert_malformed_section_preserved::<CaptionsSettings>(&paths, &handle, &source, |c| {
                c.opacity = 50.
            })
            .await;
        }
    }
    for value in [false, true] {
        let source = json!({
            "enabled":value, "followStageVisibility":value,
            "followStagePosition":value,"headTetheredCaptionEnabled":value
        });
        let snapshot = seed_section::<CaptionsSettings>(&paths, &source.to_string());
        let style = handle
            .update::<CaptionsSettings>(|c| c.opacity = 50.)
            .await
            .unwrap();
        assert_eq!(style.enabled, value);
        assert_eq!(style.follow_stage_visibility, value);
        assert_eq!(style.follow_stage_position, value);
        assert_eq!(style.head_tethered_caption_enabled, value);
        let row: Value = serde_json::from_str(&snapshot().0).unwrap();
        for key in source.as_object().unwrap().keys() {
            assert_eq!(row[key], value);
        }
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn caption_docking_and_layout_require_known_strings_before_toggling() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    for dock in ["top", "bottom", "head", "none"] {
        for (mode, expected) in [
            ("single", CaptionLayoutMode::Single),
            ("multi", CaptionLayoutMode::Multi),
        ] {
            let source = json!({"docking":dock, "layoutMode":mode});
            let snapshot = seed_section::<CaptionsSettings>(&paths, &source.to_string());
            let saved = handle
                .update::<CaptionsSettings>(|c| c.opacity = 50.)
                .await
                .unwrap();
            assert_eq!(saved.docking, dock);
            assert_eq!(saved.layout_mode, expected);
            let row: Value = serde_json::from_str(&snapshot().0).unwrap();
            assert_eq!(row["docking"], dock);
            assert_eq!(row["layoutMode"], mode);
        }
    }
    for broken in [
        r#"{"docking":42}"#,
        r#"{"docking":123}"#,
        r#"{"docking":null}"#,
        r#"{"layoutMode":"dual"}"#,
        r#"{"layoutMode":"grid"}"#,
        r#"{"layoutMode":1}"#,
        r#"{"layoutMode":true}"#,
        r#"{"layoutMode":{"single":null}}"#,
    ] {
        assert_malformed_section_preserved::<CaptionsSettings>(&paths, &handle, broken, |c| {
            c.enabled = false
        })
        .await;
    }
    for bad in ["left", "center", "PRIVATE-docking-marker"] {
        let source = json!({"docking":bad, "font_size":123, "future":{"keep":true}}).to_string();
        let snapshot = seed_section::<CaptionsSettings>(&paths, &source);
        let draft = handle.settings::<CaptionsSettings>().await.unwrap();
        assert!(draft.docking.is_empty());
        assert!(!valid_captions(&draft));
        let saved = handle
            .saved_settings::<CaptionsSettings>()
            .await
            .unwrap()
            .unwrap();
        assert!(saved.docking.is_empty());
        let edit = handle
            .update::<CaptionsSettings>(|c| {
                assert!(c.docking.is_empty());
                c.enabled = false;
            })
            .await;
        for rejected in [edit, handle.set_caption_visibility(true).await] {
            let error = rejected.unwrap_err();
            assert!(matches!(error, SettingsError::Invalid));
            assert!(!format!("{error:?}: {error}").contains(bad));
        }
        assert!(snapshot() == (source, 0));
        let fixed = handle
            .update::<CaptionsSettings>(|c| c.docking = "head".into())
            .await
            .unwrap();
        assert_eq!(fixed.docking, "head");
        let row: Value = serde_json::from_str(&snapshot().0).unwrap();
        assert_eq!(row["docking"], "head");
        assert_eq!(row["fontSize"], 123.);
        assert_eq!(row["future"]["keep"], true);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn caption_limits_accept_exact_endpoints_and_reject_invalid_percentages_or_reset_counts() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    for (font, opacity, strength, reset) in [
        (json!(50), 0, 100, 0),
        (json!(200), 0, 100, 0),
        (json!(50), 100, 0, 0),
        (json!(50.0), 100, 0, 42),
    ] {
        let source = json!({
            "fontSize":font, "opacity":opacity, "headTetheredCaptionFollowStrength":strength,
            "resetTrigger":reset, "headTetheredCaptionOffset":{"x":0.0,"y":0.0}
        });
        let snapshot = seed_section::<CaptionsSettings>(&paths, &source.to_string());
        let draft = handle.settings::<CaptionsSettings>().await.unwrap();
        assert!(valid_captions(&draft));
        let saved = handle
            .update::<CaptionsSettings>(|c| c.enabled = false)
            .await
            .unwrap();
        assert_eq!(saved.font_size, font.as_f64().unwrap());
        assert_eq!(saved.opacity, f64::from(opacity));
        assert_eq!(
            saved.head_tethered_caption_follow_strength,
            f64::from(strength)
        );
        assert_eq!(saved.reset_trigger, reset);
        assert_eq!(saved.head_tethered_caption_offset.y, 0.);
        assert_eq!(handle.settings::<CaptionsSettings>().await.unwrap(), saved);
        let row: Value = serde_json::from_str(&snapshot().0).unwrap();
        assert_eq!(row["resetTrigger"], reset);
    }
    let snapshot = seed_section::<CaptionsSettings>(&paths, r#"{"opacity":75,"fontSize":120}"#);
    let before = snapshot();
    for (size, alpha, follow) in [
        (49., 20., 100.),
        (49.9, 20., 100.),
        (201., 20., 100.),
        (f64::NAN, 20., 100.),
        (100., -0.1, 100.),
        (100., 100.1, 100.),
        (100., -1., 100.),
        (100., 101., 100.),
        (100., f64::INFINITY, 100.),
        (100., 20., -1.),
        (100., 20., 101.),
        (100., 20., f64::NEG_INFINITY),
    ] {
        let rejected = handle
            .update::<CaptionsSettings>(move |c| {
                c.font_size = size;
                c.opacity = alpha;
                c.head_tethered_caption_follow_strength = follow;
                assert!(!valid_captions(c));
            })
            .await;
        assert!(matches!(rejected, Err(SettingsError::Invalid)));
    }
    assert_eq!(snapshot(), before);
    for bad in ["1.5", "-3", r#""5""#, "-1", "1.0", "0.5", r#""0""#] {
        let source = format!(r#"{{"resetTrigger":{bad}}}"#);
        assert_malformed_section_preserved::<CaptionsSettings>(&paths, &handle, &source, |c| {
            c.reset_trigger = 0
        })
        .await;
    }
    assert_malformed_section_preserved::<CaptionsSettings>(
        &paths,
        &handle,
        r#"{"fontSize":"big"}"#,
        |c| c.font_size = 100.,
    )
    .await;
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn partial_offsets_inherit_only_missing_axes_and_reject_bad_components() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    for (offset, x, y) in [
        (json!({}), 0., -15.),
        (json!({"x":0}), 0., -15.),
        (json!({"y":-15}), 0., -15.),
        (json!({"x":0,"y":-15}), 0., -15.),
        (json!({"x":0.0,"y":-15.0}), 0., -15.),
        (json!({"x":8,"anchor":"left"}), 8., -15.),
        (json!({"y":-40}), 0., -40.),
    ] {
        let source = json!({"headTetheredCaptionOffset": offset});
        let snapshot = seed_section::<CaptionsSettings>(&paths, &source.to_string());
        let style = handle.settings::<CaptionsSettings>().await.unwrap();
        assert_eq!(
            style.head_tethered_caption_offset,
            HeadTetheredCaptionOffset { x, y }
        );
        assert!(valid_captions(&style));
        assert_eq!(snapshot(), (source.to_string(), 0));
        handle
            .update::<CaptionsSettings>(|c| c.head_tethered_caption_offset.x += 1.)
            .await
            .unwrap();
        let row: Value = serde_json::from_str(&snapshot().0).unwrap();
        let saved = &row["headTetheredCaptionOffset"];
        assert_eq!(saved["x"], x + 1.);
        assert_eq!(saved["y"], y);
        assert_eq!(saved.get("anchor"), offset.get("anchor"));
    }
    for offset in [
        json!("x"),
        json!("offset"),
        json!(15),
        json!(-15),
        Value::Null,
        json!([0, -15]),
        json!({"x":"0","y":-15}),
        json!({"x":0,"y":null}),
    ] {
        let source = json!({"headTetheredCaptionOffset":offset}).to_string();
        assert_malformed_section_preserved::<CaptionsSettings>(&paths, &handle, &source, |c| {
            c.enabled = false
        })
        .await;
    }
    let snapshot =
        seed_section::<CaptionsSettings>(&paths, r#"{"headTetheredCaptionOffset":{"x":5,"y":-8}}"#);
    let before = snapshot();
    for (x, y) in [
        (f64::NAN, 0.),
        (0., f64::INFINITY),
        (f64::NEG_INFINITY, 0.),
        (f64::INFINITY, -15.),
    ] {
        let change = handle
            .update::<CaptionsSettings>(move |c| {
                c.head_tethered_caption_offset = HeadTetheredCaptionOffset { x, y };
                assert!(!valid_captions(c));
            })
            .await;
        assert!(matches!(change, Err(SettingsError::Invalid)));
        assert_eq!(snapshot(), before);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_caption_rows_and_unavailable_storage_both_block_stage_changes() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    for source in ["{", "null", "[]", r#"{"layoutMode":{"single":null}}"#] {
        let snapshot = seed_section::<CaptionsSettings>(&paths, source);
        assert!(matches!(
            handle.settings::<CaptionsSettings>().await,
            Err(SettingsError::Invalid)
        ));
        assert!(matches!(
            handle.set_caption_visibility(true).await,
            Err(SettingsError::Invalid)
        ));
        assert_eq!(snapshot(), (source.into(), 0));
        assert!(handle
            .saved_settings::<ControlStripSettings>()
            .await
            .unwrap()
            .is_none());
    }
    let source = r#"{"font_size":90}"#;
    let snapshot = seed_section::<CaptionsSettings>(&paths, source);
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch("ALTER TABLE settings RENAME TO unavailable_settings")
        .unwrap();
    assert!(matches!(
        handle.settings::<CaptionsSettings>().await,
        Err(SettingsError::Storage)
    ));
    assert!(matches!(
        handle
            .update::<CaptionsSettings>(|c| c.enabled = false)
            .await,
        Err(SettingsError::Storage)
    ));
    db.execute_batch("ALTER TABLE unavailable_settings RENAME TO settings")
        .unwrap();
    assert_eq!(snapshot(), (source.into(), 0));
    assert_eq!(
        handle
            .settings::<CaptionsSettings>()
            .await
            .unwrap()
            .font_size,
        90.
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn stage_window_visibility_survives_restart_and_rejects_bad_shapes() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    runtime
        .handle()
        .update::<StageWindowSettings>(|window| window.visible = false)
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();

    let reopened = open(&paths).await;
    assert!(
        !reopened
            .handle()
            .settings::<StageWindowSettings>()
            .await
            .unwrap()
            .visible
    );

    assert_malformed_section_preserved::<StageWindowSettings>(
        &paths,
        &reopened.handle(),
        r#"{"visible":"true"}"#,
        |window| window.visible = false,
    )
    .await;
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn removing_a_scene_clears_its_selection_and_is_idempotent() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    let entry = handle
        .add_scene(Some("#123456".into()), None)
        .await
        .unwrap();
    handle
        .select_scene(None, Some(entry.id.clone()))
        .await
        .unwrap();
    assert_eq!(
        handle.scenes().await.unwrap().active_id(),
        Some(entry.id.as_str())
    );

    assert!(handle.remove_scene(entry.id.clone()).await.unwrap());
    let library = handle.scenes().await.unwrap();
    assert_eq!(library.active_id(), None);
    assert_eq!(library.entries().len(), 2);

    assert!(!handle.remove_scene(entry.id.clone()).await.unwrap());
    runtime.shutdown().await.unwrap();
}
