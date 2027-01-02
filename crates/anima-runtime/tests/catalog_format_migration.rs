// SPDX-License-Identifier: MIT

//! A catalog row written by a retired renderer stays readable as VRM and is
//! canonicalized only by an explicit save.

use anima_core::settings::{SettingsSection, StageModelSettings};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use anima_types::CatalogFormat;
use serde_json::{json, Value};

fn profile() -> (tempfile::TempDir, Runtime, SettingsRepo) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let repo = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    (dir, runtime, repo)
}

fn raw(repo: &SettingsRepo, key: &str) -> Value {
    repo.get_with_updated_at(key).unwrap().unwrap().0
}

#[tokio::test]
async fn legacy_format_reads_as_vrm_and_commits_only_on_explicit_save() {
    let (_dir, runtime, repo) = profile();
    let handle = runtime.handle();
    let seeded = json!({
        "modelId": "legacy",
        "catalog": [{
            "id": "legacy", "name": "Legacy", "format": "live2d-zip",
            "source": "file", "file": "/models/legacy.zip", "url": ""
        }]
    });
    repo.set(StageModelSettings::KEY, &seeded).unwrap();

    let inventory = handle.model_inventory().await.unwrap();
    assert_eq!(inventory.entries[0].format, CatalogFormat::Vrm);
    assert_eq!(inventory.entries[0].format_label(), "VRM");
    assert_eq!(raw(&repo, StageModelSettings::KEY), seeded);

    let catalog = handle.model_catalog(None).await.unwrap();
    assert_eq!(catalog.choices[0].2, CatalogFormat::Vrm);
    assert_eq!(raw(&repo, StageModelSettings::KEY), seeded);

    // An explicit save canonicalizes the legacy row to "vrm".
    handle
        .update::<StageModelSettings>(|models| {
            models.catalog[0].name = "Renamed".into();
        })
        .await
        .unwrap();
    let saved = raw(&repo, StageModelSettings::KEY);
    assert_eq!(saved["catalog"][0]["name"], "Renamed");
    assert_eq!(saved["catalog"][0]["format"], "vrm");
}

#[tokio::test]
async fn inochi2d_round_trips_and_unknown_formats_stay_rejected() {
    let (_dir, runtime, repo) = profile();
    let handle = runtime.handle();
    let seeded = json!({
        "modelId": "inochi",
        "catalog": [{
            "id": "inochi", "name": "Inochi", "format": "inochi2d",
            "source": "file", "file": "/models/inochi.inp", "url": ""
        }]
    });
    repo.set(StageModelSettings::KEY, &seeded).unwrap();
    let inventory = handle.model_inventory().await.unwrap();
    assert_eq!(inventory.entries[0].format, CatalogFormat::Inochi2d);
    assert_eq!(inventory.entries[0].format_label(), "Inochi2D");
    handle
        .update::<StageModelSettings>(|models| models.model_id = "inochi".into())
        .await
        .unwrap();
    assert_eq!(raw(&repo, StageModelSettings::KEY), seeded);
    assert_eq!(
        serde_json::to_value(CatalogFormat::Inochi2d).unwrap(),
        json!("inochi2d")
    );

    for unknown in ["something-else", "gltf", ""] {
        assert!(
            serde_json::from_value::<CatalogFormat>(json!(unknown)).is_err(),
            "{unknown} must stay rejected"
        );
    }
}
