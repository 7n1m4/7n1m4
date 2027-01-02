// SPDX-License-Identifier: MIT

use anima_core::settings::{SettingsSection, StageModelSettings};
use anima_runtime::models::{
    Aura, CapabilityKind, ModelAvailability, ModelChange, ModelEditError, ModelImport,
    ModelImportError,
};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use serde_json::{Value, json};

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
async fn inventory_uses_the_exact_cache_key_and_never_falls_back_from_a_nonblank_file() {
    let (_dir, paths, runtime, repo) = profile();
    let handle = runtime.handle();
    let url = "https://models.example.invalid/avatar.vrm";
    let root = paths.cache.join("model-cache");
    std::fs::create_dir_all(&root).unwrap();
    let cached = root.join("beb53838690f136e11e7b1d0775c6741.bin");
    std::fs::write(&cached, b"cached bytes").unwrap();
    let local = paths.data.join("local avatar.vrm");
    std::fs::write(&local, b"local bytes").unwrap();
    let mut remote = model("remote");
    remote["file"] = json!("");
    remote["url"] = json!(url);
    let mut other_query = remote.clone();
    other_query["id"] = json!("other-query");
    other_query["url"] = json!(format!("{url}?variant=other"));
    let mut absent = remote.clone();
    absent["id"] = json!("absent");
    absent["file"] = json!(paths.data.join("deleted.vrm"));
    let mut present = remote.clone();
    present["id"] = json!("present");
    present["file"] = json!(reqwest::Url::from_file_path(&local).unwrap().as_str());
    repo.set(
        StageModelSettings::KEY,
        &json!({"catalog":[remote, other_query, absent, present]}),
    )
    .unwrap();
    let before = raw(&repo);
    let inventory = handle.model_inventory().await.unwrap();
    assert_eq!(
        inventory
            .entries
            .iter()
            .map(|row| row.availability)
            .collect::<Vec<_>>(),
        [
            ModelAvailability::Cached,
            ModelAvailability::Missing,
            ModelAvailability::Missing,
            ModelAvailability::Local
        ]
    );
    std::fs::remove_file(cached).unwrap();
    std::fs::remove_file(local).unwrap();
    let refreshed = handle.model_inventory().await.unwrap();
    assert!(
        refreshed
            .entries
            .iter()
            .all(|row| row.availability == ModelAvailability::Missing)
    );
    assert!(
        inventory.entries[0]
            .target
            .same_descriptor(&refreshed.entries[0].target)
    );
    assert_eq!(raw(&repo), before);
    runtime.shutdown().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_cache_root_or_leaf_redirect_cannot_claim_another_profiles_asset() {
    use std::os::unix::fs::symlink;
    let (dir, paths, runtime, repo) = profile();
    let root = paths.cache.join("model-cache");
    std::fs::create_dir_all(&paths.cache).unwrap();
    let other = dir.path().join("other-cache");
    std::fs::create_dir(&other).unwrap();
    let key = "beb53838690f136e11e7b1d0775c6741.bin";
    std::fs::write(other.join(key), b"foreign").unwrap();
    let mut remote = model("remote");
    remote["file"] = json!("");
    remote["url"] = json!("https://models.example.invalid/avatar.vrm");
    repo.set(StageModelSettings::KEY, &json!({"catalog":[remote]}))
        .unwrap();
    let handle = runtime.handle();
    symlink(&other, &root).unwrap();
    assert_eq!(
        handle.model_inventory().await.unwrap().entries[0].availability,
        ModelAvailability::Missing
    );
    std::fs::remove_file(&root).unwrap();
    std::fs::create_dir(&root).unwrap();
    symlink(other.join(key), root.join(key)).unwrap();
    assert_eq!(
        handle.model_inventory().await.unwrap().entries[0].availability,
        ModelAvailability::Missing
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn adding_a_desktop_model_keeps_the_original_file_and_does_not_select_it() {
    let (dir, paths, runtime, repo) = profile();
    let handle = runtime.handle();
    let bundle = dir.path().join("bundle");
    std::fs::create_dir(&bundle).unwrap();
    let file = bundle.join("..").join("private-name.VRM");
    std::fs::write(&file, b"chosen bytes").unwrap();
    let entry = handle
        .add_catalog_model("vrm", file.clone(), ModelImport::default())
        .await
        .unwrap();
    assert_eq!(entry.availability, ModelAvailability::Local);
    assert!(!entry.name.contains("private-name"));
    let section = raw(&repo).unwrap().0;
    assert!(section.get("modelId").is_none());
    assert_eq!(section["catalog"][0]["file"], json!(file));
    std::fs::remove_file(file).unwrap();
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    let inventory = reopened.handle().model_inventory().await.unwrap();
    assert_eq!(
        inventory.entries[0].availability,
        ModelAvailability::Missing
    );
    assert!(inventory.entries[0].target.same_descriptor(&entry.target));
    assert!(inventory.default_id.is_none());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_catalog_id_that_looks_like_an_import_is_not_a_file_reference() {
    let (_dir, paths, runtime, repo) = profile();
    let handle = runtime.handle();
    let imported = handle
        .import_catalog_model("vrm", "vrm", ModelImport::default(), || {
            Ok((None, &b"private document"[..]))
        })
        .await
        .unwrap();
    let mut section = raw(&repo).unwrap().0;
    let token = section["catalog"][0]["file"].as_str().unwrap().to_owned();
    let mut namesake = model(&token);
    namesake["file"] = json!(paths.data.join("absent.vrm"));
    let mut wrong_kind = model("not-a-vrm");
    wrong_kind["format"] = json!("inochi2d");
    wrong_kind["file"] = json!(token);
    section["catalog"]
        .as_array_mut()
        .unwrap()
        .extend([namesake, wrong_kind]);
    repo.set(StageModelSettings::KEY, &section).unwrap();
    let inventory = handle.model_inventory().await.unwrap();
    assert_eq!(inventory.entries[0].id, imported.id);
    assert_eq!(
        inventory.entries[0].availability,
        ModelAvailability::Imported
    );
    assert_eq!(inventory.entries[1].id, token);
    assert_eq!(
        inventory.entries[1].availability,
        ModelAvailability::Missing
    );
    assert_eq!(
        inventory.entries[2].availability,
        ModelAvailability::Missing
    );
    let selected = handle
        .select_stage_model(inventory.entries[1].target.clone())
        .await
        .unwrap();
    assert_eq!(selected.default_id.as_deref(), Some(token.as_str()));
    assert_eq!(selected.entries[1].availability, ModelAvailability::Missing);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_ambiguous_library_rejects_import_and_removes_the_uncommitted_document() {
    let (_dir, paths, runtime, repo) = profile();
    let rows = json!({"modelId":"same", "catalog":[model("same"),model("same")]});
    repo.set(StageModelSettings::KEY, &rows).unwrap();
    let before = raw(&repo);
    let result = runtime
        .handle()
        .import_catalog_model("vrm", "vrm", ModelImport::default(), || {
            Ok((None, &b"refused document"[..]))
        })
        .await;
    assert!(matches!(result, Err(ModelImportError::Save)));
    assert_eq!(raw(&repo), before);
    assert!(
        paths
            .support
            .join("models")
            .read_dir()
            .unwrap()
            .next()
            .is_none()
    );
    runtime.shutdown().await.unwrap();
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
async fn inventory_selection_preserves_reordered_siblings_and_private_fields_across_reopen() {
    let (_dir, paths, runtime, repo) = profile();
    let h = runtime.handle();
    let mut chosen = model("aria-inp");
    chosen["format"] = json!("inochi2d");
    chosen["file"] = json!("/private/chosen.zip");
    chosen["vendor"] = json!({"token":"private-marker"});
    let mut section = json!({"modelId":"a", "catalog":[model("a"), chosen]});
    repo.set(StageModelSettings::KEY, &section).unwrap();
    let before = raw(&repo);
    let inventory = h.model_inventory().await.unwrap();
    assert_eq!(inventory.default_id.as_deref(), Some("a"));
    let choice = &inventory.entries[1];
    assert_eq!(
        (&*choice.id, &*choice.name, choice.format_label()),
        ("aria-inp", "Aria", "Inochi2D")
    );
    assert_eq!(raw(&repo), before);

    section["catalog"].as_array_mut().unwrap().reverse();
    section["catalog"][1]["expressionCapabilities"] = json!([{"rawKey":"Joy","label":"Happy"}]);
    section["scale"] = json!(1.25);
    repo.set(StageModelSettings::KEY, &section).unwrap();
    let saved = h.select_stage_model(choice.target.clone()).await.unwrap();
    section["modelId"] = json!("aria-inp");
    assert_eq!(saved.default_id.as_deref(), Some("aria-inp"));
    assert_eq!(saved.entries[0].id, "aria-inp");
    assert!(choice.target.same_descriptor(&saved.entries[0].target));
    assert!(choice.target != saved.entries[0].target);
    assert_eq!(raw(&repo).unwrap().0, section);
    drop(repo);
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    let settings = reopened
        .handle()
        .settings::<StageModelSettings>()
        .await
        .unwrap();
    assert_eq!(settings.model_id, "aria-inp");
    assert_eq!(settings.catalog[0].file, "/private/chosen.zip");
    assert_eq!(
        settings.catalog[1]
            .expression_capabilities
            .as_ref()
            .unwrap()[0]["label"],
        "Happy"
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn stage_selection_keeps_oversize_extension_ids_exact_and_refuses_rounded_targets() {
    let (_dir, paths, runtime, _repo) = profile();
    let h = runtime.handle();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let original = r#"{"vendor":{"id":18446744073709551617},"catalog":[{"id":"a","name":"Aria","format":"vrm","source":"file","file":"a.vrm","url":""}]}"#;
    db.execute(
        "INSERT OR REPLACE INTO settings(key, value, updated_at) VALUES (?1, ?2, 0)",
        [StageModelSettings::KEY, original],
    )
    .unwrap();
    let reviewed = h.model_inventory().await.unwrap().entries.remove(0);
    h.select_stage_model(reviewed.target).await.unwrap();
    let (id, vendor): (String, String) = db
        .query_row(
            "SELECT value ->> '$.modelId', value -> '$.vendor.id' FROM settings WHERE key = ?1",
            [StageModelSettings::KEY],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(id, "a");
    assert_eq!(vendor, "18446744073709551617");

    db.execute(
        "UPDATE settings SET value = json_set(value, '$.catalog[0].vendor', json(?1)) WHERE key = ?2",
        [r#"{"id":18446744073709551617}"#, StageModelSettings::KEY],
    ).unwrap();
    assert!(matches!(
        h.model_inventory().await,
        Err(ModelEditError::Catalog)
    ));
    assert!(matches!(
        h.model_catalog(None).await,
        Err(ModelEditError::Catalog)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn duplicate_raw_selection_catalog_or_asset_keys_never_retarget_a_reviewed_edit() {
    let (_dir, paths, runtime, repo) = profile();
    let h = runtime.handle();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let (a, b) = (model("a"), model("b"));
    repo.set(
        StageModelSettings::KEY,
        &json!({"modelId":"a","catalog":[&a,&b]}),
    )
    .unwrap();
    let picked = h.model_inventory().await.unwrap().entries.remove(1).target;
    let duplicate_file = r#"{"id":"b","name":"Aria","format":"vrm","source":"daemon","file":"other.vrm","file":"a.vrm","url":""}"#;
    for raw in [
        format!(r#"{{"modelId":"other","modelId":"a","catalog":[{a},{b}]}}"#),
        format!(r#"{{"modelId":"a","catalog":[{b}],"catalog":[{a},{b}]}}"#),
        format!(r#"{{"modelId":"a","catalog":[{a},{duplicate_file}]}}"#),
    ] {
        db.execute(
            "UPDATE settings SET value = ?1, updated_at = 0 WHERE key = ?2",
            [raw.as_str(), StageModelSettings::KEY],
        )
        .unwrap();
        assert!(matches!(
            h.model_inventory().await,
            Err(ModelEditError::Catalog)
        ));
        assert!(matches!(
            h.select_stage_model(picked.clone()).await,
            Err(ModelEditError::Catalog)
        ));
        assert!(matches!(
            h.edit_model(
                picked.clone(),
                ModelChange::Bind(Aura::Fire, "bright".into())
            )
            .await,
            Err(ModelEditError::Catalog)
        ));
        let stored: (String, i64) = db
            .query_row(
                "SELECT value, updated_at FROM settings WHERE key = ?1",
                [StageModelSettings::KEY],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored, (raw, 0));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn inventory_and_customizer_reject_changed_defaults_and_replaced_or_ambiguous_rows() {
    let (_dir, _paths, runtime, repo) = profile();
    let h = runtime.handle();
    let section = json!({"modelId":"a", "catalog":[model("a"), model("b"), model("c")]});
    repo.set(StageModelSettings::KEY, &section).unwrap();
    let inventory = h.model_inventory().await.unwrap();
    let picked = &inventory.entries[1].target;
    let editor = h
        .model_catalog(Some("b".into()))
        .await
        .unwrap()
        .selected
        .unwrap()
        .target;
    for (field, value) in [
        ("/modelId", json!("c")),
        ("/catalog/1/file", json!("/private/replaced.vrm")),
        ("/catalog/1/source", json!("imported")),
        ("/catalog/2", json!({"id":"b"})),
    ] {
        let mut changed = section.clone();
        *changed.pointer_mut(field).unwrap() = value;
        repo.set(StageModelSettings::KEY, &changed).unwrap();
        let before = raw(&repo);
        assert!(matches!(
            h.select_stage_model(picked.clone()).await,
            Err(ModelEditError::Conflict)
        ));
        assert!(matches!(
            h.edit_model(editor.clone(), ModelChange::SetStageDefault)
                .await,
            Err(ModelEditError::Conflict)
        ));
        assert_eq!(raw(&repo), before);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn inventory_hides_paths_and_rejects_unselectable_or_ambiguous_identity_without_writing() {
    let (_dir, _paths, runtime, repo) = profile();
    let h = runtime.handle();
    let mut remote = model("remote");
    remote["name"] = json!("https://example.invalid/private?token=marker");
    remote["file"] = json!("");
    remote["url"] = remote["name"].clone();
    let mut absent = model("missing");
    absent["file"] = json!("");
    let section = json!({"modelId":"missing", "catalog":[&absent, &remote]});
    repo.set(StageModelSettings::KEY, &section).unwrap();
    let before = raw(&repo);
    let inventory = h.model_inventory().await.unwrap();
    assert_eq!(inventory.default_id.as_deref(), Some("missing"));
    let labels: Vec<_> = inventory
        .entries
        .iter()
        .map(|row| (row.id.as_str(), row.name.as_str()))
        .collect();
    assert_eq!(labels, [("remote", "remote")]);
    let editor = h
        .model_catalog(None)
        .await
        .unwrap()
        .selected
        .unwrap()
        .target;
    assert!(matches!(
        h.select_stage_model(editor).await,
        Err(ModelEditError::Conflict)
    ));
    assert_eq!(raw(&repo), before);

    absent["id"] = json!("remote");
    for broken in [
        json!({"catalog":null}),
        json!({"catalog":[&remote, absent]}),
        json!({"catalog":[model("/private/path.vrm")]}),
        json!({"modelId":{"token":"private-marker"},"catalog":[&remote]}),
    ] {
        repo.set(StageModelSettings::KEY, &broken).unwrap();
        let before = raw(&repo);
        assert!(matches!(
            h.model_inventory().await,
            Err(ModelEditError::Catalog)
        ));
        assert_eq!(raw(&repo), before);
    }
    runtime.shutdown().await.unwrap();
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
async fn unsupported_siblings_cannot_be_browsed_or_issue_an_edit_target() {
    let (_dir, _paths, runtime, repo) = profile();
    let h = runtime.handle();
    let mut other = model("other");
    other["format"] = json!("fbx");
    for default in [
        json!(""),
        json!("known"),
        json!("other"),
        json!({"private":"invalid"}),
    ] {
        let section = json!({"modelId":default,"catalog":[model("known"), &other]});
        repo.set(StageModelSettings::KEY, &section).unwrap();
        let before = raw(&repo);
        for requested in [None, Some("known".into()), Some(String::new())] {
            assert!(matches!(
                h.model_catalog(requested).await,
                Err(ModelEditError::Unsupported)
            ));
        }
        assert!(matches!(
            h.model_inventory().await,
            Err(ModelEditError::Unsupported)
        ));
        assert_eq!(raw(&repo), before);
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
    row["format"] = json!("inochi2d");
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
