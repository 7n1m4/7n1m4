// SPDX-License-Identifier: MIT

use anima_core::settings::{PositioningSettings, SettingsSection, StageModelSettings, StageWindowSettings};
use anima_runtime::settings::render_options::RenderSection;
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use serde_json::{json, Value};

fn profile() -> (tempfile::TempDir, Runtime, SettingsRepo) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let repo = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    (dir, runtime, repo)
}

fn raw(repo: &SettingsRepo, key: &str) -> (Value, i64) {
    repo.get_with_updated_at(key).unwrap().unwrap()
}

#[tokio::test]
async fn invalid_flags_and_summaries_reject_even_a_previously_valid_draft() {
    let (_dir, runtime, repo) = profile();
    let handle = runtime.handle();
    let before = handle.render_options().await.unwrap();
    let rows = [
        (
            RenderSection::StageWindow,
            StageWindowSettings::KEY,
            json!({"visible":"true"}),
        ),
        (
            RenderSection::Positioning,
            PositioningSettings::KEY,
            json!({"models":"not-a-map"}),
        ),
        (
            RenderSection::StageModel,
            StageModelSettings::KEY,
            json!({"modelId":"vrm-1", "catalog":"nope"}),
        ),
    ];
    for (_, key, row) in &rows {
        repo.set(key, row).unwrap();
    }
    let stored = rows.each_ref().map(|(_, key, _)| raw(&repo, key));
    let invalid = handle.render_options().await.unwrap();
    assert_eq!(invalid.placements, 0);
    assert_eq!(invalid.known_models, 0);
    assert!(invalid.model_id.is_empty());
    let mut edit = before.clone();
    edit.visible = false;
    for (section, _, _) in &rows {
        assert!(!invalid.valid(*section));
        for base in [&before, &invalid] {
            assert!(matches!(
                handle
                    .save_render_options(*section, base.clone(), edit.clone())
                    .await,
                Err(SettingsError::Invalid)
            ));
        }
    }
    assert_eq!(rows.each_ref().map(|(_, key, _)| raw(&repo, key)), stored);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn visibility_edits_keep_extensions_and_read_only_sections_stay_rejected() {
    let (_dir, runtime, repo) = profile();
    let handle = runtime.handle();
    repo.set(StageWindowSettings::KEY, &json!({"visible":true,"extra":1}))
        .unwrap();
    let before = handle.render_options().await.unwrap();
    let mut edited = before.clone();
    edited.visible = false;
    let saved = handle
        .save_render_options(RenderSection::StageWindow, before.clone(), edited.clone())
        .await
        .unwrap();
    assert!(!saved.visible);
    assert_eq!(
        raw(&repo, StageWindowSettings::KEY).0,
        json!({"visible":false,"extra":1})
    );
    for section in [RenderSection::StageModel, RenderSection::Positioning] {
        assert!(matches!(
            handle
                .save_render_options(section, before.clone(), edited.clone())
                .await,
            Err(SettingsError::Invalid)
        ));
    }
    assert_eq!(
        raw(&repo, StageWindowSettings::KEY).0,
        json!({"visible":false,"extra":1})
    );
    runtime.shutdown().await.unwrap();
}
