// SPDX-License-Identifier: MIT

//! Rendering-adjacent runtime invariants: catalog descriptor shapes, stage
//! model catalog validation, idle-animation settings, scene "none" selection,
//! and sticker blob custody.

use anima_core::settings::{MmdSettings, SettingsSection, SpineSettings, StageModelSettings};
use anima_runtime::scenes::SceneLibrary;
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, StickerRepo};
use anima_types::{CatalogDescriptor, CatalogFormat};
use rusqlite::OptionalExtension;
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

fn seed(paths: &ProfilePaths, key: &str, value: &Value) {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, 0)
             on conflict(key) do update set value = excluded.value",
            rusqlite::params![key, value.to_string()],
        )
        .unwrap();
}

fn raw(paths: &ProfilePaths, key: &str) -> Option<String> {
    rusqlite::Connection::open(paths.data.join("airi.sqlite"))
        .unwrap()
        .query_row("select value from settings where key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()
        .unwrap()
}

fn descriptor(format: &str) -> Result<CatalogDescriptor, serde_json::Error> {
    serde_json::from_value(json!({
        "id": "cat-1",
        "name": "Model",
        "format": format,
        "source": "file",
        "file": "/models/m.bin",
        "url": ""
    }))
}

#[test]
fn catalog_descriptor_formats_accept_every_alias_and_reject_unknown_kinds() {
    for (alias, expected) in [
        ("vrm", CatalogFormat::Vrm),
        ("live2d-zip", CatalogFormat::Live2dZip),
        ("live2d-directory", CatalogFormat::Live2dDirectory),
        ("spine-zip", CatalogFormat::SpineZip),
        ("pmx-zip", CatalogFormat::PmxZip),
        ("pmx-directory", CatalogFormat::PmxDirectory),
        ("pmd", CatalogFormat::Pmd),
    ] {
        let parsed = descriptor(alias).unwrap_or_else(|error| panic!("{alias}: {error}"));
        assert_eq!(parsed.format, expected, "{alias}");
        assert_eq!(parsed.file, "/models/m.bin", "{alias}");
    }
    for unknown in ["gltf", "obj-mesh", "pmx", ""] {
        assert!(descriptor(unknown).is_err(), "{unknown} must not resolve");
    }
}

#[tokio::test]
async fn empty_stage_model_catalog_reads_default_without_writing() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let stage = handle.settings::<StageModelSettings>().await.unwrap();
    assert!(stage.model_id.is_empty());
    assert!(stage.catalog.is_empty());
    assert_eq!(raw(&paths, StageModelSettings::KEY), None);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn null_or_malformed_catalog_shapes_fail_closed_without_writing() {
    let base = json!({"id": "m", "name": "M", "format": "vrm", "source": "file", "file": "/m.vrm", "url": ""});
    let mut malformed = vec![
        json!({"catalog": null}),
        json!({"catalog": "oops-not-a-list"}),
        json!({"modelId": 42, "extra": "keep-stage"}),
    ];
    let mut bad_expression = base.clone();
    bad_expression["expressionCapabilities"] = json!("nope");
    malformed.push(json!({"catalog": [bad_expression]}));
    let mut bad_motion = base.clone();
    bad_motion["motionCapabilities"] = json!(42);
    malformed.push(json!({"catalog": [bad_motion]}));

    for broken in malformed {
        let (_directory, paths) = profile();
        let runtime = open(&paths).await;
        let handle = runtime.handle();
        seed(&paths, StageModelSettings::KEY, &broken);
        let before = raw(&paths, StageModelSettings::KEY);
        assert!(
            matches!(
                handle.settings::<StageModelSettings>().await,
                Err(SettingsError::Storage)
            ),
            "{broken}"
        );
        assert!(matches!(
            handle
                .update::<StageModelSettings>(|s| s.model_id = "changed".into())
                .await,
            Err(SettingsError::Storage)
        ));
        assert_eq!(raw(&paths, StageModelSettings::KEY), before);
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn idle_animation_toggles_reject_non_bool_and_absent_values_persist_resolved_defaults() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let spine = handle.settings::<SpineSettings>().await.unwrap();
    let mmd = handle.settings::<MmdSettings>().await.unwrap();
    assert!(spine.idle_animation_enabled);
    assert!(mmd.mmd_idle_animation_enabled);

    seed(&paths, SpineSettings::KEY, &json!({"renderScale": 1.0}));
    handle
        .update::<SpineSettings>(|settings| settings.mix_duration = 0.5)
        .await
        .unwrap();
    let saved = serde_json::from_str::<Value>(&raw(&paths, SpineSettings::KEY).unwrap()).unwrap();
    assert_eq!(saved["idleAnimationEnabled"], true);
    assert_eq!(saved["mixDuration"], 0.5);
    runtime.shutdown().await.unwrap();

    for (section, broken) in [
        (SpineSettings::KEY, json!({"idleAnimationEnabled": "yes"})),
        (MmdSettings::KEY, json!({"mmdIdleAnimationEnabled": 1})),
    ] {
        let (_directory, paths) = profile();
        let runtime = open(&paths).await;
        let handle = runtime.handle();
        seed(&paths, section, &broken);
        let before = raw(&paths, section);
        let read = match section {
            SpineSettings::KEY => handle.settings::<SpineSettings>().await.err(),
            _ => handle.settings::<MmdSettings>().await.err(),
        };
        assert!(matches!(read, Some(SettingsError::Storage)), "{section}");
        assert_eq!(raw(&paths, section), before);
        runtime.shutdown().await.unwrap();
    }
}

#[test]
fn scene_none_clears_backdrop_without_adding_a_none_entry() {
    let temp = tempfile::tempdir().unwrap();
    let mut library = SceneLibrary::open(temp.path()).unwrap();
    let tint = library.add_tint("#123456").unwrap();
    library.select(None, Some(&tint.id)).unwrap();
    assert_eq!(library.active_for(None).unwrap().id, tint.id);
    let entries = library.entries().to_vec();
    assert!(!entries.iter().any(|entry| entry.id == "none"));
    assert!(entry("none", &entries).is_none());

    library.select(None, Some("none")).unwrap();
    assert!(library.active_for(None).is_none());
    assert_eq!(library.entries(), entries.as_slice());
}

fn entry<'a>(
    id: &str,
    entries: &'a [anima_runtime::scenes::SceneEntry],
) -> Option<&'a anima_runtime::scenes::SceneEntry> {
    entries.iter().find(|entry| entry.id == id)
}

#[test]
fn sticker_repo_empty_store_round_trips_raw_bytes_and_replaces_by_id() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(&directory.path().join("stickers.sqlite")).unwrap();
    let repo = StickerRepo::new(db);
    assert!(repo.list().unwrap().is_empty());

    let bytes = [0x89u8, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    repo.put(
        "x",
        "X",
        &bytes,
        Some("Lbl"),
        Some("card-a"),
        Some("image/png"),
    )
    .unwrap();
    let stored = repo.get("x").unwrap().unwrap();
    assert_eq!(stored.data, bytes);
    assert_eq!(stored.mime_type.as_deref(), Some("image/png"));
    assert_eq!(stored.label.as_deref(), Some("Lbl"));
    assert_eq!(stored.character_id.as_deref(), Some("card-a"));

    let replacement = [1u8, 2, 3];
    repo.put("x", "X2", &replacement, None, None, None).unwrap();
    let replaced = repo.get("x").unwrap().unwrap();
    assert_eq!(replaced.data, replacement);
    assert_eq!(replaced.name, "X2");
    assert!(repo.get("missing").unwrap().is_none());

    assert!(repo.delete("x").unwrap());
    assert!(!repo.delete("x").unwrap());
    assert!(repo.list().unwrap().is_empty());
}
