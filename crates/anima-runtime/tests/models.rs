// SPDX-License-Identifier: MIT

use anima_core::settings::{SettingsSection, StageModelSettings};
use anima_runtime::models::{Aura, CapabilityKind, ModelChange, ModelEditError};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use serde_json::{json, Value};

fn model(id: &str) -> Value {
    json!({"id":id, "name":"Aria", "format":"vrm", "source":"daemon", "file":"a.vrm", "url":""})
}

fn profile() -> (tempfile::TempDir, ProfilePaths, Runtime, SettingsRepo) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let repo = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    (dir, paths, runtime, repo)
}

fn raw(repo: &SettingsRepo) -> Option<(Value, i64)> {
    repo.get_with_updated_at(StageModelSettings::KEY).unwrap()
}

#[tokio::test]
async fn editing_the_exact_descriptor_preserves_extended_siblings_after_reordering_and_reopen() {
    let (_dir, paths, runtime, repo) = profile();
    let h = runtime.handle();
    let mut target = model("a");
    target["previewImage"] = json!("https://example.invalid/a.png");
    target["groups"] = json!(["main"]);
    target["tags"] = json!(["humanoid"]);
    target["externalCatalogId"] = json!("ext-1");
    target["nsfw"] = json!(false);
    target["vendor"] = json!({"local":true});
    target["expressionCapabilities"] =
        json!([{"rawKey":"Joy", "label":"Joy", "usable":true, "capExtra":9}]);
    target["motionCapabilities"] = json!([{"rawKey":"Wave", "label":"Wave", "usable":true}]);
    target["outfits"] = json!([{"id":"o1", "name":"Casual"}]);
    target["vfxMappings"] = json!({"sparkle":["star"]});
    let bare = model("b");
    let mut section = json!({"modelId":"a", "catalog":[&target,&bare],"extension":{"nested":42}});
    repo.set(StageModelSettings::KEY, &section).unwrap();
    let saved = h.settings::<StageModelSettings>().await.unwrap();
    assert_eq!(serde_json::to_value(&saved.catalog[1]).unwrap(), bare);
    assert_eq!(saved.catalog[1].preview_image, None);
    assert_eq!(saved.catalog[1].tags, None);
    assert_eq!(saved.catalog[1].groups, None);
    let token = h
        .model_catalog(None)
        .await
        .unwrap()
        .selected
        .unwrap()
        .target;
    section["catalog"].as_array_mut().unwrap().reverse();
    section["catalog"][0]["siblingExtra"] = json!([4, 5]);
    section["modelId"] = json!("b");
    repo.set(StageModelSettings::KEY, &section).unwrap();
    h.edit_model(
        token,
        ModelChange::SetUsable(CapabilityKind::Expression, "Joy".into(), false),
    )
    .await
    .unwrap();
    section["catalog"][1]["expressionCapabilities"][0]["usable"] = json!(false);
    assert_eq!(raw(&repo).unwrap().0, section);
    drop(repo);
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    let saved = reopened
        .handle()
        .settings::<StageModelSettings>()
        .await
        .unwrap();
    assert_eq!(saved.model_id, "b");
    let entry = &saved.catalog[1];
    assert_eq!(entry.nsfw, Some(false));
    assert_eq!(entry.external_catalog_id.as_deref(), Some("ext-1"));
    assert_eq!(
        entry.expression_capabilities.as_ref().unwrap()[0],
        section["catalog"][1]["expressionCapabilities"][0]
    );
    assert_eq!(
        serde_json::to_value(&entry.motion_capabilities).unwrap(),
        target["motionCapabilities"]
    );
    assert_eq!(
        serde_json::to_value(&entry.outfits).unwrap(),
        target["outfits"]
    );
    assert_eq!(entry.vfx_mappings.as_ref().unwrap(), &target["vfxMappings"]);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn changed_removed_duplicated_and_deleted_targets_never_write_or_recreate_settings() {
    let (_dir, _paths, runtime, repo) = profile();
    let h = runtime.handle();
    let original = model("m");
    repo.set(StageModelSettings::KEY, &json!({"catalog":[&original]}))
        .unwrap();
    let token = h
        .model_catalog(Some("m".into()))
        .await
        .unwrap()
        .selected
        .unwrap()
        .target;
    let mut changed = original.clone();
    changed["privateExtension"] = json!({"value":42});
    for replacement in [
        Some(json!({"catalog":[changed]})),
        Some(json!({"modelId":"other","catalog":[model("other")]})),
        Some(json!({"catalog":[&original,&original]})),
        None,
    ] {
        if let Some(value) = replacement {
            repo.set(StageModelSettings::KEY, &value).unwrap();
        } else {
            repo.delete(StageModelSettings::KEY).unwrap();
        }
        let before = raw(&repo);
        for change in [
            ModelChange::Bind(Aura::Fire, "new".into()),
            ModelChange::SetStageDefault,
        ] {
            let result = h.edit_model(token.clone(), change).await;
            assert!(matches!(result, Err(ModelEditError::Conflict)));
            assert_eq!(raw(&repo), before);
        }
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_unreadable_default_after_review_cannot_be_overwritten_or_issue_a_new_target() {
    let (_dir, _paths, runtime, repo) = profile();
    let h = runtime.handle();
    let mut section = json!({"modelId":"a", "catalog":[model("a"), model("b")]});
    repo.set(StageModelSettings::KEY, &section).unwrap();
    let target = h
        .model_catalog(Some("b".into()))
        .await
        .unwrap()
        .selected
        .unwrap()
        .target;
    section["modelId"] = json!({"private":"unreadable"});
    repo.set(StageModelSettings::KEY, &section).unwrap();
    let before = raw(&repo);
    assert!(matches!(
        h.edit_model(target, ModelChange::SetStageDefault).await,
        Err(ModelEditError::Catalog)
    ));
    let catalog = h.model_catalog(Some("b".into())).await.unwrap();
    assert!(catalog.default_id.is_none() && catalog.selected.is_none());
    assert_eq!(raw(&repo), before);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_shapes_and_aliases_do_not_admit_partial_edits() {
    let (_dir, _paths, runtime, repo) = profile();
    let h = runtime.handle();
    for broken in [
        json!({"expressionCapabilities":[{"rawKey":123}]}),
        json!({"expressionCapabilities":[{"rawKey":"Joy"},{"rawKey":42}]}),
        json!({"expressionCapabilities":[{"rawKey":"Joy","label":7}]}),
        json!({"expressionCapabilities":["not a map"]}),
        json!({"expressionCapabilities":[{"rawKey":"Joy","usable":"yes"}]}),
        json!({"expressionCapabilities":[{"rawKey":"  "}]}),
        json!({"expressionCapabilities":[{"rawKey":"Joy"},{"rawKey":"JOY"}]}),
        json!({"expressionCapabilities":[{"rawKey":"Joy","label":"Calm"},{"rawKey":"calm"}]}),
        json!({"expressionCapabilities":false}),
        json!({"motionCapabilities":42}),
        json!({"motionCapabilities":[{"rawKey":"A","label":"Smile"},{"rawKey":"B","label":"smile"}]}),
        json!({"outfits":[{"defaultEnabled":"yes"}]}),
        json!({"outfits":[{"icon":7}]}),
        json!({"outfits":[{"id":7}]}),
        json!({"outfits":[{"id":"a"},{"id":"a"}]}),
        json!({"outfits":[{"meshes":[1]}]}),
        json!({"outfits":[{"meshes":"Body"}]}),
        json!({"outfits":[{"name":7}]}),
        json!({"outfits":["x"]}),
        json!({"outfits":[{"tag":7}]}),
        json!({"outfits":"nope"}),
        json!({"vfxMappings":{"fire":[1]}}),
        json!({"vfxMappings":{"fire":"rage"}}),
        json!({"vfxMappings":{"fire":["rage","Rage"]}}),
        json!({"vfxMappings":["rage"]}),
    ] {
        let mut row = model("a");
        row.as_object_mut()
            .unwrap()
            .extend(broken.as_object().unwrap().clone());
        repo.set(
            StageModelSettings::KEY,
            &json!({"modelId":"a","catalog":[row]}),
        )
        .unwrap();
        let before = raw(&repo);
        assert!(
            matches!(h.model_catalog(None).await, Err(ModelEditError::Mappings)),
            "{broken}"
        );
        assert_eq!(raw(&repo), before);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn hidden_format_controls_and_new_alias_collisions_are_rejected_by_the_writer() {
    let (_dir, _paths, runtime, repo) = profile();
    let h = runtime.handle();
    let mut row = model("a");
    row["format"] = json!("spine-zip");
    row["expressionCapabilities"] = json!([{"rawKey":"Joy"},{"rawKey":"Calm","usable":false}]);
    repo.set(
        StageModelSettings::KEY,
        &json!({"modelId":"a","catalog":[row]}),
    )
    .unwrap();
    let before = raw(&repo);
    let target = h
        .model_catalog(None)
        .await
        .unwrap()
        .selected
        .unwrap()
        .target;
    for change in [
        ModelChange::Rename(CapabilityKind::Expression, "Joy".into(), "calm".into()),
        ModelChange::SetUsable(CapabilityKind::Expression, "joy".into(), false),
        ModelChange::Bind(Aura::Fire, "rage".into()),
        ModelChange::AddOutfit {
            name: "Party".into(),
            tag: String::new(),
            meshes: vec!["Hat".into()],
        },
    ] {
        assert!(h.edit_model(target.clone(), change).await.is_err());
        assert_eq!(raw(&repo), before);
    }
    runtime.shutdown().await.unwrap();
}
