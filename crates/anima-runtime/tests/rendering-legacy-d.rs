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
    default_control_strip_buttons, CaptionsSettings, ControlStripSettings,
    HeadTetheredCaptionOffset, Live2dSettings, MmdSettings, PositionScale, SpineSettings,
    StageModelSettings, StageWindowSettings,
};
use anima_runtime::settings::{PublicSection, SettingsError};
use anima_runtime::{ProfilePaths, Runtime, RuntimeHandle};
use anima_types::{CatalogDescriptor, CatalogFormat};
use serde_json::json;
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

async fn assert_malformed_section_preserved<S: PublicSection>(
    paths: &ProfilePaths,
    handle: &RuntimeHandle,
    malformed: &str,
    edit: impl FnOnce(&mut S) + Send + 'static,
) {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, 0)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![S::KEY, malformed],
        )
        .unwrap();
    let snapshot = || {
        connection
            .query_row(
                "select value, updated_at from settings where key = ?1",
                [S::KEY],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap()
    };
    let seeded = snapshot();
    assert_eq!(seeded.0, malformed);
    assert!(matches!(
        handle.settings::<S>().await,
        Err(SettingsError::Storage)
    ));
    assert_eq!(snapshot(), seeded, "read rewrote {}", S::KEY);
    assert!(matches!(
        handle.update::<S>(edit).await,
        Err(SettingsError::Storage)
    ));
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
