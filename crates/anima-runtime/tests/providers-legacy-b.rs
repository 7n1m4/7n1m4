// SPDX-License-Identifier: MIT

//! Provider account edits, per-instance validation and voice metadata against
//! the real runtime API.

use anima_core::settings::{ConsciousnessSettings, SettingsSection};
use anima_runtime::providers::{config_hash, ProviderEdit};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider};
use anima_types::{ProviderVoiceInfo, ProvidersVoicesReply};
use serde_json::{json, Value};

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

fn database(paths: &ProfilePaths) -> Database {
    std::fs::create_dir_all(&paths.data).unwrap();
    Database::open(&paths.data.join("airi.sqlite")).unwrap()
}

fn row(
    id: &str,
    instance: &str,
    kind: ProviderKind,
    config: Value,
    updated_at: i64,
) -> StoredProvider {
    StoredProvider {
        id: id.into(),
        kind,
        config,
        enabled: true,
        updated_at,
        instance_id: instance.into(),
        label: String::new(),
        is_primary: false,
    }
}

fn edit(id: &str, instance: &str, model: &str) -> ProviderEdit {
    ProviderEdit {
        id: id.into(),
        instance_id: instance.into(),
        label: String::new(),
        model: model.into(),
        base_url: None,
        api_key: None,
        enabled: true,
        primary: false,
    }
}

#[tokio::test]
async fn saving_without_an_api_key_preserves_stored_credentials_and_does_not_rotate() {
    let (_directory, paths) = profile();
    {
        let repo = ProviderRepo::new(database(&paths));
        repo.upsert_instance(&row(
            "openai",
            "",
            ProviderKind::OpenAiCompatible,
            json!({"model": "old-model", "api_key": "stored-key", "base_url": "https://old.example"}),
            1,
        ))
        .unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    handle
        .save_provider(ProviderEdit {
            id: "p2".into(),
            instance_id: String::new(),
            label: String::new(),
            model: String::new(),
            base_url: Some(String::new()),
            api_key: None,
            enabled: true,
            primary: false,
        })
        .await
        .unwrap();
    handle
        .save_provider(edit("openai", "", "new-model"))
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();

    let repo = ProviderRepo::new(database(&paths));
    let default_row = repo.get_instance("openai", "").unwrap().unwrap();
    assert_eq!(
        default_row.config.get("api_key"),
        Some(&json!("stored-key"))
    );
    assert_eq!(default_row.config.get("model"), Some(&json!("new-model")));
    assert_eq!(
        default_row.config.get("base_url"),
        Some(&json!("https://old.example"))
    );

    let p2 = repo.get_instance("p2", "").unwrap().unwrap();
    assert_eq!(p2.config.get("model"), Some(&json!("")));
    assert!(
        p2.config.get("api_key").is_none(),
        "a blank key must not store or rotate a credential"
    );
    assert!(
        p2.config.get("base_url").is_none(),
        "an empty base URL clears rather than invents an endpoint"
    );
}

#[tokio::test]
async fn provider_list_projects_the_stored_updated_at() {
    let (_directory, paths) = profile();
    {
        let repo = ProviderRepo::new(database(&paths));
        repo.upsert_instance(&row(
            "openai",
            "",
            ProviderKind::OpenAiCompatible,
            json!({"model": "gpt-test"}),
            1_700_000_000_000,
        ))
        .unwrap();
    }
    let runtime = Runtime::open(paths).unwrap();
    let listed = runtime.handle().providers().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].updated_at, 1_700_000_000_000);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn validation_targets_the_named_and_default_instances_separately() {
    let (_directory, paths) = profile();
    {
        let db = database(&paths);
        let repo = ProviderRepo::new(db);
        repo.upsert_instance(&row(
            "openai",
            "",
            ProviderKind::OpenAiCompatible,
            json!({"model": "default-model", "api_key": "default-key"}),
            1,
        ))
        .unwrap();
        repo.upsert_instance(&row(
            "openai",
            "work",
            ProviderKind::OpenAiCompatible,
            json!({"model": "work-model", "api_key": "work-key"}),
            1,
        ))
        .unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();

    // An absent instance selector addresses the default account.
    let default = handle.provider_validation("openai", "").await.unwrap();
    assert!(default.has_credentials);
    let work = handle.provider_validation("openai", "work").await.unwrap();
    assert!(work.has_credentials);
    assert_eq!(
        work.validation, None,
        "an unvalidated instance has no verdict"
    );

    let stored_state = anima_types::ProviderValidationState {
        instance_id: "openai:work".into(),
        validated: true,
        validation_bypassed: false,
        hash: config_hash(&json!({"model": "work-model", "api_key": "work-key"})),
    };
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let store = anima_core::SettingsStore::new(db, tokio::sync::broadcast::channel(1).0);
    store
        .save(
            "settings/provider-validation",
            &json!({"openai:work": stored_state}),
        )
        .unwrap();
    drop(store);

    let work_validated = handle.provider_validation("openai", "work").await.unwrap();
    assert!(
        work_validated.validation.is_some(),
        "the named instance reuses its matching fingerprint"
    );
    let default_validated = handle.provider_validation("openai", "").await.unwrap();
    assert_eq!(
        default_validated.validation, None,
        "validation never leaks across instances"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn consciousness_selection_trims_and_preserves_unknown_keys() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    handle
        .save_provider(edit("prov-2", "", "model-2"))
        .await
        .unwrap();

    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let store = anima_core::SettingsStore::new(db, tokio::sync::broadcast::channel(1).0);
    store
        .save(
            ConsciousnessSettings::KEY,
            &json!({"unknownConscious": "keep-conscious"}),
        )
        .unwrap();
    drop(store);

    handle
        .select_provider(" prov-2 ", " model-2 ")
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();

    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let store = anima_core::SettingsStore::new(db, tokio::sync::broadcast::channel(1).0);
    let saved: Value = store.load(ConsciousnessSettings::KEY).unwrap();
    assert_eq!(saved["activeProvider"], json!("prov-2"));
    assert_eq!(saved["activeModel"], json!("model-2"));
    assert_eq!(
        saved["unknownConscious"],
        json!("keep-conscious"),
        "unrelated keys survive a selection edit"
    );
}

#[test]
fn provider_voice_reply_decodes_compatible_models_and_languages() {
    let reply: ProvidersVoicesReply = serde_json::from_value(json!({
        "provider": "kokoro",
        "voices": [
            {
                "id": "v1",
                "name": "Voice One",
                "provider": "kokoro",
                "compatibleModels": ["m-a", "m-b"],
                "languages": [{"code": "en", "title": "English"}],
            },
            {
                "id": "v2",
                "name": "Voice Two",
                "provider": "kokoro",
                "compatibleModels": [],
            }
        ]
    }))
    .unwrap();
    assert_eq!(reply.provider, "kokoro");
    assert_eq!(reply.voices.len(), 2);
    assert_eq!(
        reply.voices[0].compatible_models,
        vec!["m-a".to_owned(), "m-b".to_owned()]
    );
    assert_eq!(reply.voices[0].languages[0].code, "en");
    assert!(reply.voices[1].compatible_models.is_empty());
    let lone: ProviderVoiceInfo = serde_json::from_value(json!({
        "id": "v1", "name": "V", "provider": "p"
    }))
    .unwrap();
    assert!(
        lone.compatible_models.is_empty(),
        "a missing model list is empty, never invented"
    );
    assert!(lone.languages.is_empty());
}

#[tokio::test]
async fn named_primary_edit_projects_metadata_and_deletes_without_promoting_a_sibling() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    handle
        .save_provider(ProviderEdit {
            id: "openai".into(),
            instance_id: "*".into(),
            label: "Default".into(),
            model: "default-model".into(),
            base_url: Some("https://user:pass@default.example/v1?token=secret".into()),
            api_key: Some("default-secret".into()),
            enabled: true,
            primary: false,
        })
        .await
        .unwrap();
    handle
        .save_provider(ProviderEdit {
            id: "openai".into(),
            instance_id: "work".into(),
            label: "Work".into(),
            model: "work-model".into(),
            base_url: Some("https://work.example/v1".into()),
            api_key: Some("work-secret".into()),
            enabled: true,
            primary: true,
        })
        .await
        .unwrap();

    let listed = handle.providers().await.unwrap();
    assert_eq!(listed.len(), 2);
    let default = listed
        .iter()
        .find(|info| info.instance_id.is_none())
        .unwrap();
    assert!(
        !default.is_primary,
        "promoting one instance clears any prior primary"
    );
    assert_eq!(
        default.config.get("api_key"),
        None,
        "projections never expose credentials"
    );
    let work = listed
        .iter()
        .find(|info| info.instance_id.as_deref() == Some("work"))
        .unwrap();
    assert_eq!(work.label.as_deref(), Some("Work"));
    assert_eq!(work.model, "work-model");
    assert!(work.is_primary);
    assert_eq!(work.base_url, "https://work.example/v1");
    assert_eq!(work.config.get("api_key"), None);

    assert!(handle.delete_provider("openai", "work").await.unwrap());
    let remaining = handle.providers().await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert!(remaining[0].instance_id.is_none());
    assert!(
        !remaining[0].is_primary,
        "a sibling is never promoted on primary deletion"
    );
    runtime.shutdown().await.unwrap();
}
