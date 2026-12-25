// SPDX-License-Identifier: MIT

//! Provider lifecycle, model discovery, settings mirroring and UI-facing
//! provider values exercise the real `anima-runtime` API: no wire transport,
//! no daemon, no Flutter surface.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use anima_core::settings::{ChatProviderSettings, ConsciousnessSettings};
use anima_llm::{ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::provider_tools::{Availability, ProviderCategory, ProviderToolsError};
use anima_runtime::providers::{config_hash, ProviderEdit};
use anima_runtime::settings::ModelFavoritesSettings;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider};
use async_trait::async_trait;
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

fn row(id: &str, instance: &str, config: Value) -> StoredProvider {
    StoredProvider {
        id: id.into(),
        kind: ProviderKind::OpenAiCompatible,
        config,
        enabled: true,
        updated_at: 0,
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

struct DeterministicProvider {
    calls: AtomicUsize,
}

#[async_trait]
impl ChatProvider for DeterministicProvider {
    fn id(&self) -> &str {
        "openai"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(vec![ModelInfo {
            id: "gpt-4o".into(),
            owned_by: Some("openai".into()),
        }])
    }

    async fn stream(&self, _: ChatRequest) -> Result<ChatStream, LlmError> {
        Err(LlmError::Provider("not a chat turn".into()))
    }
}

struct FailureProvider {
    calls: AtomicUsize,
}

#[async_trait]
impl ChatProvider for FailureProvider {
    fn id(&self) -> &str {
        "openai"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(LlmError::Provider(
            "https://user:LEAKED@host/v1?token=LEAKED fail".into(),
        ))
    }

    async fn stream(&self, _: ChatRequest) -> Result<ChatStream, LlmError> {
        Err(LlmError::Provider("not a chat turn".into()))
    }
}

fn open_with(id: &str, provider: Arc<dyn ChatProvider>, paths: &ProfilePaths) -> Runtime {
    let providers: HashMap<String, Arc<dyn ChatProvider>> = HashMap::from([(id.into(), provider)]);
    Runtime::open_with_providers(paths.clone(), providers).unwrap()
}

#[tokio::test]
async fn provider_save_delete_roundtrip_excludes_secret_and_reports_false_repeats() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    ProviderRepo::new(db.clone())
        .upsert_instance(&row("openai", "work", json!({ "model": "old" })))
        .unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();

    let mut save = edit("openai", "work", "gpt-4o");
    save.api_key = Some("sk-secret-123".into());
    handle.save_provider(save).await.unwrap();

    let listed = handle.providers().await.unwrap();
    let stored = listed
        .iter()
        .find(|p| p.id == "openai" && p.instance_id.as_deref() == Some("work"))
        .expect("stored instance");
    assert_eq!(stored.model, "gpt-4o");
    assert!(
        !stored.config.to_string().contains("sk-secret-123"),
        "credential must never appear in listing"
    );

    assert!(
        handle.delete_provider("openai", "work").await.unwrap(),
        "first deletion removes the row"
    );
    assert!(
        !handle.delete_provider("openai", "work").await.unwrap(),
        "repeat deletion reports false"
    );

    // Credential rotation through save_provider.
    let mut rotation = edit("openai", "work", "gpt-4o");
    rotation.api_key = Some("sk-rotated".into());
    handle.save_provider(rotation).await.unwrap();
    let relisted = handle.providers().await.unwrap();
    let again = relisted
        .iter()
        .find(|p| p.id == "openai" && p.instance_id.as_deref() == Some("work"))
        .expect("re-saved instance");
    assert_eq!(again.model, "gpt-4o");
    assert!(
        !again.config.to_string().contains("sk-secret-123"),
        "rotated secret must not linger"
    );
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let _ = db;
}

#[tokio::test]
async fn provider_definitions_expose_public_categories_without_credentials() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    let definitions = handle.provider_definitions().await.unwrap();
    let openai = definitions
        .iter()
        .find(|d| d.id == "openai")
        .expect("openai definition present");
    assert_eq!(openai.category, ProviderCategory::Chat);
    assert!(openai.capabilities.chat);
    assert!(openai
        .credentials
        .iter()
        .any(|field| field.key == "api_key" && field.secret && field.required));
    let kokoro = definitions
        .iter()
        .find(|d| d.id == "kokoro-local")
        .expect("kokoro definition present");
    assert_eq!(kokoro.category, ProviderCategory::Speech);
    let kokoro_expected = if cfg!(feature = "kokoro") {
        Availability::Supported
    } else {
        Availability::FeatureDisabled
    };
    assert_eq!(kokoro.capabilities.availability, kokoro_expected);
    assert_eq!(kokoro.capabilities.speech, cfg!(feature = "kokoro"));
    let whisper = definitions
        .iter()
        .find(|d| d.id == "whisper-local")
        .expect("whisper definition present");
    assert_eq!(whisper.category, ProviderCategory::Transcription);
    let whisper_expected = if cfg!(feature = "whisper-local") {
        Availability::Supported
    } else {
        Availability::FeatureDisabled
    };
    assert_eq!(whisper.capabilities.availability, whisper_expected);
    assert_eq!(
        whisper.capabilities.transcription,
        cfg!(feature = "whisper-local")
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn provider_catalog_is_static_public_metadata() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    let catalog = handle.provider_catalog().await.unwrap();
    let gemini = catalog
        .models
        .iter()
        .find(|model| model.model_id == "gemini-3.5-flash")
        .expect("catalog model present");
    assert_eq!(gemini.platform, "google");
    assert_eq!(
        gemini.limits.as_ref().and_then(|limits| limits.rpm),
        Some(10)
    );
    assert!(catalog
        .platforms
        .iter()
        .any(|platform| platform.id == "google"));
    assert!(catalog
        .transcription_models
        .iter()
        .any(|model| model.model_id == "whisper-large-v3-turbo"));
    assert!(catalog
        .search_engines
        .iter()
        .any(|engine| engine.engine_id == "tavily-search"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn provider_discovery_projects_public_models_without_echoing_credentials() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    ProviderRepo::new(db.clone())
        .upsert_instance(&row(
            "openai",
            "work",
            json!({ "apiKey": "sk-secret", "model": "saved-model" }),
        ))
        .unwrap();
    let provider = Arc::new(DeterministicProvider {
        calls: AtomicUsize::new(0),
    });
    let runtime = open_with("openai:work", provider.clone(), &paths);
    let handle = runtime.handle();

    let models = handle.provider_models("openai", "work").await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "gpt-4o");
    assert_eq!(models[0].owned_by.as_deref(), Some("openai"));
    assert_eq!(
        provider.calls.load(Ordering::SeqCst),
        1,
        "registered account provider was invoked once"
    );
    assert!(
        !format!("{models:?}").contains("sk-secret"),
        "discovered models never echo credentials"
    );
    let account = handle
        .provider_account("openai", "work")
        .await
        .unwrap()
        .expect("account");
    assert_eq!(account.model.as_deref(), Some("saved-model"));
    assert!(
        !format!("{account:?}").contains("sk-secret"),
        "account projection never echoes credentials"
    );

    runtime.shutdown().await.unwrap();
    drop(runtime);
    let _ = db;
}

#[tokio::test]
async fn provider_discovery_failure_conceals_upstream_errors_and_secrets() {
    // A failing probe surfaces a safe error instead of leaking upstream text.
    let (_directory, paths) = profile();
    let db = database(&paths);
    ProviderRepo::new(db.clone())
        .upsert_instance(&row(
            "openai",
            "work",
            json!({ "apiKey": "sk-secret", "model": "saved-model" }),
        ))
        .unwrap();
    let provider = Arc::new(FailureProvider {
        calls: AtomicUsize::new(0),
    });
    let runtime = open_with("openai:work", provider.clone(), &paths);
    let handle = runtime.handle();
    let err = handle.provider_models("openai", "work").await.unwrap_err();
    assert_eq!(
        provider.calls.load(Ordering::SeqCst),
        1,
        "genuine provider failure was exercised"
    );
    let text = err.to_string();
    assert!(
        !text.contains("sk-secret"),
        "discovery failure must not echo the submitted secret"
    );
    assert!(
        !text.contains("LEAKED"),
        "upstream error text must not reach the caller"
    );
    assert!(matches!(err, ProviderToolsError::DiscoveryFailed));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let _ = db;
}

#[tokio::test]
async fn model_favorites_round_trip_preserves_opaque_records() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();

    handle
        .update::<ModelFavoritesSettings>(|models| {
            models.favorites.push(json!({
                "id": "1",
                "provider": "openai",
                "model": "gpt-4o",
                "options": { "temperature": 0.7 },
            }));
            models.deleted_keys.push("old::gone".into());
        })
        .await
        .unwrap();

    let favorites = handle.settings::<ModelFavoritesSettings>().await.unwrap();
    assert_eq!(favorites.favorites[0]["options"]["temperature"], 0.7);
    assert_eq!(favorites.deleted_keys, ["old::gone"]);

    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    let persisted = reopened
        .handle()
        .settings::<ModelFavoritesSettings>()
        .await
        .unwrap();
    assert_eq!(persisted.favorites[0]["options"]["temperature"], 0.7);
    assert_eq!(persisted.deleted_keys, ["old::gone"]);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn ust_options_resolve_virtual_then_base_and_passthrough_when_disabled() {
    use anima_core::settings::SpeechSettings;
    use anima_runtime::voice::UstOptions;

    let virtual_profile = SpeechSettings {
        active_provider: "virtual-audio-studio".into(),
        voice: "v1".into(),
        voice_profiles: vec![json!({
            "id": "v1",
            "ust": { "enabled": true, "tildeReplacement": "~" }
        })],
        ..SpeechSettings::default()
    };
    let resolved = UstOptions::from_settings(&virtual_profile);
    assert!(resolved.enabled);
    assert_eq!(resolved.tilde_replacement.as_deref(), Some("~"));

    let base_profile = SpeechSettings {
        active_provider: "piper-local".into(),
        voice: "alloy".into(),
        voice_profiles: vec![json!({
            "baseVoice": "alloy",
            "baseProvider": "piper-local",
            "ust": { "enabled": true, "tildeReplacement": "@" }
        })],
        ..SpeechSettings::default()
    };
    let fallback = UstOptions::from_settings(&base_profile);
    assert!(fallback.enabled);
    assert_eq!(fallback.tilde_replacement.as_deref(), Some("@"));

    let disabled_ust = SpeechSettings {
        active_provider: "virtual-audio-studio".into(),
        voice: "v1".into(),
        voice_profiles: vec![json!({
            "id": "v1",
            "ust": { "enabled": false }
        })],
        ..SpeechSettings::default()
    };
    let bypass_provider = SpeechSettings {
        active_provider: "chatterbox".into(),
        voice: "nyan".into(),
        voice_profiles: vec![json!({
            "id": "nyan",
            "ust": { "enabled": true, "tildeReplacement": "nyan" }
        })],
        ..SpeechSettings::default()
    };
    for settings in [&disabled_ust, &bypass_provider] {
        let options = UstOptions::from_settings(settings);
        assert!(!options.enabled);
        let input = "keep (this) text ~ *intact*";
        assert_eq!(
            anima_runtime::voice::apply_ust(input, Some(&options)),
            input
        );
    }
}

#[tokio::test]
async fn selection_trims_and_preserves_unknown_consciousness_keys() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    handle
        .save_provider(edit("openai", "", "gpt-4o"))
        .await
        .unwrap();

    handle
        .update::<ConsciousnessSettings>(|consciousness| {
            consciousness.active_provider = "  openai  ".into();
            consciousness.active_model = "  gpt-4o  ".into();
        })
        .await
        .unwrap();

    handle.select_provider("openai", "gpt-4o").await.unwrap();

    let chat = handle.settings::<ChatProviderSettings>().await.unwrap();
    assert_eq!(chat.active_provider.trim(), "openai");
    assert_eq!(chat.active_model.trim(), "gpt-4o");
    let consciousness = handle.settings::<ConsciousnessSettings>().await.unwrap();
    assert_eq!(consciousness.active_provider.trim(), "openai");
    assert_eq!(consciousness.active_model.trim(), "gpt-4o");
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let _ = paths;
}

#[tokio::test]
async fn config_hash_is_deterministic_and_sensitive_to_changes() {
    let config = json!({ "model": "gpt-4", "apiKey": "sk-1" });
    let reordered = json!({ "apiKey": "sk-1", "model": "gpt-4" });

    let stable = config_hash(&config);
    let reordered_hash = config_hash(&reordered);
    assert_eq!(stable.algorithm, "sha256-v1");
    assert_eq!(stable.value.len(), 64);
    assert_eq!(
        reordered_hash.value, stable.value,
        "key order must not change the digest"
    );

    let changed_model = json!({ "model": "gpt-5", "apiKey": "sk-1" });
    assert_ne!(
        config_hash(&changed_model).value,
        stable.value,
        "changing the model must invalidate the digest"
    );
    let changed_key = json!({ "model": "gpt-4", "apiKey": "sk-2" });
    assert_ne!(
        config_hash(&changed_key).value,
        stable.value,
        "changing the credential must invalidate the digest"
    );
}
