// SPDX-License-Identifier: MIT

//! Provider account edits, definition catalog, voice metadata and per-instance
//! validation against the real runtime API.

use anima_runtime::provider_tools::{Availability, EngineState};
use anima_runtime::providers::ProviderEdit;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, ProviderKind, ProviderRepo, SettingsRepo, StoredProvider};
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

#[tokio::test]
async fn provider_definitions_list_chat_capable_rows_with_public_credentials() {
    let (_directory, paths) = profile();
    let repo = ProviderRepo::new(database(&paths));
    repo.upsert_instance(&row(
        "amazon-bedrock",
        "work",
        ProviderKind::AwsBedrock,
        json!({
            "region": "us-east-1",
            "aws_access_key_id": "synthetic-bedrock-access",
            "aws_secret_access_key": "synthetic-bedrock-secret",
            "extra_json": [{"awsAccessKeyId": "synthetic-bedrock-nested", "maxTokens": 256}]
        }),
        1,
    ))
    .unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let definitions = handle.provider_definitions().await.unwrap();
    let openai = definitions.iter().find(|d| d.id == "openai").unwrap();
    assert_eq!(
        openai.category,
        anima_runtime::provider_tools::ProviderCategory::Chat
    );
    assert!(openai.capabilities.chat);
    assert!(openai
        .credentials
        .iter()
        .any(|f| f.key == "api_key" && f.secret && f.required));
    let bedrock = definitions
        .iter()
        .find(|d| d.id == "amazon-bedrock")
        .unwrap();
    for key in ["aws_access_key_id", "aws_secret_access_key"] {
        assert!(bedrock
            .credentials
            .iter()
            .any(|field| field.key == key && field.secret && field.required));
    }
    let accounts = handle.providers().await.unwrap();
    let work = accounts
        .iter()
        .find(|row| row.id == "amazon-bedrock")
        .unwrap();
    assert_eq!(work.config["region"], "us-east-1");
    assert_eq!(work.config["extra_json"][0]["maxTokens"], 256);
    assert!(work.config.get("aws_access_key_id").is_none());
    assert!(work.config.get("aws_secret_access_key").is_none());
    assert!(work.config["extra_json"][0].get("awsAccessKeyId").is_none());
    let public = serde_json::to_string(&(&definitions, &accounts)).unwrap();
    assert!(
        !public.contains("synthetic-bedrock-"),
        "a provider projection exposed a credential"
    );
    runtime.shutdown().await.unwrap();
    let stored = repo
        .get_instance("amazon-bedrock", "work")
        .unwrap()
        .unwrap();
    assert!(stored.config["aws_access_key_id"] == "synthetic-bedrock-access");
    assert!(stored.config["aws_secret_access_key"] == "synthetic-bedrock-secret");
    assert!(stored.config["extra_json"][0]["awsAccessKeyId"] == "synthetic-bedrock-nested");
}

#[tokio::test]
async fn provider_catalog_decodes_and_lists_public_models_without_probing() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let catalog = handle.provider_catalog().await.unwrap();
    assert!(!catalog.models.is_empty());
    let google = catalog
        .models
        .iter()
        .find(|m| m.platform == "google" && m.model_id == "gemini-3.5-flash")
        .unwrap();
    let bundle: Value = serde_json::from_str(include_str!(
        "../../anima-core/assets/free-ai-catalog-baseline.json"
    ))
    .unwrap();
    let model = bundle["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["platform"] == google.platform && entry["modelId"] == google.model_id)
        .unwrap();
    assert_eq!(
        google.context_window,
        Some(model["contextWindow"].as_u64().unwrap())
    );
    let engines = bundle["searchEngines"].as_array().unwrap();
    assert_eq!(
        catalog.search_engines.len() as u64,
        bundle["counts"]["searchEngines"].as_u64().unwrap()
    );
    assert!(catalog
        .search_engines
        .iter()
        .map(|engine| engine.engine_id.as_str())
        .eq(engines
            .iter()
            .map(|entry| entry["engineId"].as_str().unwrap())));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn provider_account_reports_secret_free_selected_instance() {
    let (_directory, paths) = profile();
    {
        let repo = ProviderRepo::new(database(&paths));
        repo.upsert_instance(&row(
            "openai",
            "",
            ProviderKind::OpenAiCompatible,
            json!({"model": "gpt-4o", "api_key": "sk-live-canary", "base_url": "https://old.example"}),
            1,
        ))
        .unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let account = handle
        .provider_account("openai", "")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(account.model.as_deref(), Some("gpt-4o"));
    assert!(account.enabled && !account.primary);
    let display = format!("{account:?}");
    for secret in ["sk-live-canary", "api_key", "base_url"] {
        assert!(!display.contains(secret));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn provider_validation_default_and_named_instance_are_isolated() {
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
    let default = handle.provider_validation("openai", "").await.unwrap();
    assert!(default.has_credentials && default.validation.is_none());
    let work = handle.provider_validation("openai", "work").await.unwrap();
    assert!(work.has_credentials && work.validation.is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn provider_voices_decode_stock_voices_and_mask_saved_designs() {
    let (_directory, paths) = profile();
    {
        let db = database(&paths);
        SettingsRepo::new(db)
            .set(
                "settings/voices",
                &json!({"designs":{"kokoro-local":[
                    {"id":"designed-voice","name":"Quiet voice","designPrompt":"private prompt","compatibleModels":["ming3"]},
                    {"id":"other-voice","name":"Other voice"}
                ]}}),
            )
            .unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let voices = handle.provider_voices("kokoro-local").await.unwrap();
    let expected = if cfg!(feature = "kokoro") {
        Availability::Supported
    } else {
        Availability::FeatureDisabled
    };
    assert_eq!(voices.availability, expected);
    assert!(voices.voices.iter().any(|v| v.id == "af_bella"));
    let designed = voices
        .voices
        .iter()
        .find(|v| v.id == "designed-voice")
        .unwrap();
    assert_eq!(designed.name, "Quiet voice");
    assert_eq!(designed.compatible_models, ["ming3"]);
    let display = format!("{voices:?}");
    assert!(!display.contains("private prompt"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn save_provider_rejects_blank_family_id() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert!(handle
        .save_provider(ProviderEdit {
            id: "   ".into(),
            instance_id: String::new(),
            label: String::new(),
            model: String::new(),
            base_url: None,
            api_key: None,
            enabled: true,
            primary: false,
        })
        .await
        .is_err());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn engine_status_reports_unavailable_without_loading_models() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let unavailable = handle
        .provider_engine_status("browser-web-speech-api", "")
        .await
        .unwrap();
    assert_eq!(unavailable.state, EngineState::Unavailable);
    assert!(!unavailable.disposed);
    let missing = handle
        .load_provider_engine("unknown-engine-9x8m2", "")
        .await
        .unwrap_err();
    match missing {
        anima_runtime::provider_tools::ProviderToolsError::UnknownProvider => {}
        other => panic!("expected UnknownProvider, got {other:?}"),
    }
    runtime.shutdown().await.unwrap();
}
