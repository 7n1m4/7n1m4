// SPDX-License-Identifier: MIT

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anima_llm::{ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::provider_tools::{
    Availability, EngineState, ProviderCategory, ProviderToolsError, ValidationFailure,
};
use anima_runtime::providers::{config_hash, ProviderEdit};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, ProviderKind, ProviderRepo, SettingsRepo, StoredProvider};
use serde_json::{json, Value};
use tokio::sync::oneshot;

const SECRET: &str = "sk-provider-tools-private-canary";
const NESTED_SECRET: &str = "nested-provider-tools-private-canary";
const URL_SECRET: &str = "url-provider-tools-private-canary";
const URL_TOKEN: &str = "query-provider-tools-private-canary";

struct Reply {
    models: Result<Vec<ModelInfo>, String>,
    entered: Option<oneshot::Sender<()>>,
    release: Option<oneshot::Receiver<()>>,
}

fn models(id: &str) -> Reply {
    Reply {
        models: Ok(vec![ModelInfo {
            id: id.into(),
            owned_by: Some("owner".into()),
        }]),
        entered: None,
        release: None,
    }
}

fn failure() -> Reply {
    Reply {
        models: Err(format!(
            "https://user:{SECRET}@invalid.test/private/path?token={NESTED_SECRET}"
        )),
        entered: None,
        release: None,
    }
}

fn held(reply: Reply) -> (Reply, oneshot::Receiver<()>, oneshot::Sender<()>) {
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    (
        Reply {
            entered: Some(entered_tx),
            release: Some(release_rx),
            ..reply
        },
        entered_rx,
        release_tx,
    )
}

struct Provider {
    calls: Arc<AtomicUsize>,
    replies: Mutex<VecDeque<Reply>>,
}

#[async_trait::async_trait]
impl ChatProvider for Provider {
    fn id(&self) -> &str {
        "explicit-provider-tools-test-client"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected provider probe");
        if let Some(entered) = reply.entered {
            let _ = entered.send(());
        }
        if let Some(release) = reply.release {
            release.await.expect("test releases held probe");
        }
        reply.models.map_err(LlmError::Provider)
    }

    async fn stream(&self, _: ChatRequest) -> Result<ChatStream, LlmError> {
        panic!("provider tooling must never start inference")
    }
}

fn client(replies: Vec<Reply>) -> (Arc<dyn ChatProvider>, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    (
        Arc::new(Provider {
            calls: calls.clone(),
            replies: Mutex::new(replies.into()),
        }),
        calls,
    )
}

fn profile() -> (tempfile::TempDir, ProfilePaths, Database) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    (directory, paths, db)
}

fn row(id: &str, instance: &str, config: Value) -> StoredProvider {
    StoredProvider {
        id: id.into(),
        kind: ProviderKind::OpenAiCompatible,
        config,
        enabled: true,
        updated_at: 0,
        instance_id: instance.into(),
        label: format!("Account {instance}"),
        is_primary: false,
    }
}

fn config() -> Value {
    json!({"apiKey":SECRET,"model":"saved-model","baseUrl":"https://invalid.test/v1",
        "extra":{"authorization":NESTED_SECRET,"temperature":0.2}})
}

fn edit(id: &str, instance: &str) -> ProviderEdit {
    ProviderEdit {
        id: id.into(),
        instance_id: instance.into(),
        label: format!("Account {instance}"),
        model: "saved-model".into(),
        enabled: true,
        ..ProviderEdit::default()
    }
}

#[tokio::test]
async fn browsing_metadata_never_probes_and_distinguishes_real_adapters() {
    let (_directory, paths, db) = profile();
    ProviderRepo::new(db)
        .upsert_instance(&row("openai", "", config()))
        .unwrap();
    let (provider, calls) = client(vec![]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let handle = runtime.handle();
    let definitions = handle.provider_definitions().await.unwrap();
    let openai = definitions.iter().find(|d| d.id == "openai").unwrap();
    assert_eq!(openai.category, ProviderCategory::Chat);
    assert!(openai.capabilities.chat && openai.capabilities.models);
    assert!(openai
        .credentials
        .iter()
        .any(|f| f.key == "api_key" && f.secret && f.required));
    for id in [
        "amazon-bedrock",
        "ming3-local",
        "browser-web-speech-api",
        "mimo-audio-transcription",
    ] {
        let unavailable = handle.provider_capabilities(id).await.unwrap();
        assert_eq!(unavailable.availability, Availability::Unavailable, "{id}");
        assert!(
            !unavailable.chat && !unavailable.speech && !unavailable.transcription,
            "{id}"
        );
    }
    let account = handle
        .provider_account("openai", "")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(account.model.as_deref(), Some("saved-model"));
    assert!(!format!("{account:?}").contains(SECRET));
    assert_eq!(
        handle
            .provider_engine_status("openai", "")
            .await
            .unwrap()
            .state,
        EngineState::Remote
    );
    let no_voices = handle.provider_voices("openai-audio-speech").await.unwrap();
    assert!(no_voices.voices.is_empty());
    let voices = handle.provider_voices("kokoro-local").await.unwrap();
    assert!(voices.voices.iter().any(|voice| voice.id == "af_bella"));
    let catalog = handle.provider_catalog().await.unwrap();
    assert!(catalog
        .platforms
        .iter()
        .any(|platform| platform.id == "google"));
    let gemini = catalog
        .models
        .iter()
        .find(|model| model.model_id == "gemini-3.5-flash")
        .unwrap();
    assert_eq!(gemini.platform, "google");
    assert_eq!(gemini.limits.as_ref().unwrap().rpm, Some(10));
    assert!(catalog
        .transcription_models
        .iter()
        .any(|model| model.model_id == "whisper-large-v3-turbo"));
    assert_eq!(
        catalog
            .search_engines
            .iter()
            .find(|engine| engine.engine_id == "tavily-search")
            .unwrap()
            .credits_per_query,
        Some(1)
    );
    assert_eq!(
        catalog
            .search_engines
            .iter()
            .find(|engine| engine.engine_id == "exa-search")
            .unwrap()
            .credits_per_query,
        None
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn model_discovery_addresses_the_exact_account_and_never_borrows_a_sibling() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db);
    repo.upsert_instance(&row("openai", "", config())).unwrap();
    let mut work = row("openai", "work", config());
    work.is_primary = true;
    repo.upsert_instance(&work).unwrap();
    let mut disabled = row("openai", "disabled", config());
    disabled.enabled = false;
    repo.upsert_instance(&disabled).unwrap();
    repo.upsert_instance(&row("custom-provider", "named-only", config()))
        .unwrap();
    let (default, default_calls) = client(vec![models("default-model")]);
    let (named, named_calls) = client(vec![models("work-model")]);
    let runtime = Runtime::open_with_providers(
        paths,
        HashMap::from([("openai".into(), default), ("openai:work".into(), named)]),
    )
    .unwrap();
    let handle = runtime.handle();
    let named_account = handle
        .provider_account("openai:openai:work", "")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(named_account.id, "openai");
    assert_eq!(named_account.instance_id, "work");
    assert!(named_account.primary);
    let default_account = handle
        .provider_account("openai", "")
        .await
        .unwrap()
        .unwrap();
    assert!(default_account.instance_id.is_empty());
    assert!(!default_account.primary);
    assert_eq!(default_account.label, "Account ");
    assert_eq!(
        handle.provider_models("openai", "work").await.unwrap()[0].id,
        "work-model"
    );
    assert_eq!(
        handle.provider_models("openai", "").await.unwrap()[0].id,
        "default-model"
    );
    assert!(matches!(
        handle.provider_models("openai", "missing").await,
        Err(ProviderToolsError::MissingAccount)
    ));
    assert!(matches!(
        handle.provider_models("openai", "disabled").await,
        Err(ProviderToolsError::Disabled)
    ));
    assert_eq!(default_calls.load(Ordering::SeqCst), 1);
    assert_eq!(named_calls.load(Ordering::SeqCst), 1);
    assert!(
        handle
            .provider_capabilities("custom-provider:named-only")
            .await
            .unwrap()
            .chat
    );
    let custom = handle
        .provider_engine_status("custom-provider", "named-only")
        .await
        .unwrap();
    assert_eq!(custom.provider_id, "custom-provider");
    assert_eq!(custom.instance_id, "named-only");
    assert_eq!(custom.state, EngineState::Remote);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn known_adapter_aliases_never_rewrite_the_saved_account_identity() {
    let (_directory, paths, db) = profile();
    ProviderRepo::new(db)
        .upsert_instance(&row("kokoro", "work", json!({"model":"kokoro"})))
        .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let alias = handle
        .provider_account("kokoro", "work")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(alias.id, "kokoro");
    assert_eq!(alias.instance_id, "work");
    assert!(handle
        .provider_account("kokoro-local", "work")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        handle.provider_capabilities("kokoro:work").await.unwrap(),
        handle.provider_capabilities("kokoro-local").await.unwrap()
    );
    assert!(handle
        .provider_voices("kokoro")
        .await
        .unwrap()
        .voices
        .iter()
        .any(|voice| voice.id == "af_bella"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discovery_never_returns_credentials_echoed_as_models_owners_or_errors() {
    let (_directory, paths, db) = profile();
    let mut saved = config();
    saved["baseUrl"] = json!(format!(
        "https://account:{URL_SECRET}@invalid.test/v1?token={URL_TOKEN}"
    ));
    ProviderRepo::new(db)
        .upsert_instance(&row("openai", "", saved))
        .unwrap();
    let mut owner = models("safe-model");
    owner.models.as_mut().unwrap()[0].owned_by = Some(format!("owner {NESTED_SECRET}"));
    let (provider, calls) = client(vec![
        models(&format!("model-{SECRET}")),
        owner,
        models(URL_SECRET),
        models(URL_TOKEN),
        failure(),
        models("safe-model"),
    ]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let handle = runtime.handle();
    for _ in 0..5 {
        let error = handle.provider_models("openai", "").await.unwrap_err();
        assert!(matches!(error, ProviderToolsError::DiscoveryFailed));
        let display = format!("{error:?}: {error}");
        for secret in [SECRET, NESTED_SECRET, URL_SECRET, URL_TOKEN] {
            assert!(!display.contains(secret));
        }
        assert!(!display.contains("private/path") && !display.contains("invalid.test"));
    }
    let public = handle.provider_models("openai", "").await.unwrap();
    assert_eq!(public[0].id, "safe-model");
    assert_eq!(public[0].owned_by.as_deref(), Some("owner"));
    assert_eq!(calls.load(Ordering::SeqCst), 6);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn validation_caches_negative_and_positive_results_but_force_and_edits_reprobe() {
    let (_directory, paths, db) = profile();
    ProviderRepo::new(db.clone())
        .upsert_instance(&row("openai", "", config()))
        .unwrap();
    let (provider, calls) = client(vec![
        models("first"),
        failure(),
        models("rotated"),
        models("new-endpoint"),
    ]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let handle = runtime.handle();
    let first = handle.validate_provider("openai", "", false).await.unwrap();
    assert!(
        first.valid && first.validated && first.has_credentials && !first.cached && !first.bypassed
    );
    let public_validation = handle.provider_validation("openai", "").await.unwrap();
    let returned = serde_json::to_string(&public_validation).unwrap();
    for private in [SECRET, NESTED_SECRET, "apiKey", "authorization"] {
        assert!(!returned.contains(private));
    }
    let cached = handle.validate_provider("openai", "", false).await.unwrap();
    assert!(cached.valid && cached.cached);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let rejected = handle.validate_provider("openai", "", true).await.unwrap();
    assert!(!rejected.valid && rejected.has_credentials && !rejected.cached);
    assert_eq!(rejected.reason, Some(ValidationFailure::ProbeFailed));
    let cached_failure = handle.validate_provider("openai", "", false).await.unwrap();
    assert!(!cached_failure.valid && cached_failure.cached);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let mut rotation = edit("openai", "");
    rotation.api_key = Some("sk-new-write-only-canary".into());
    handle.save_provider(rotation).await.unwrap();
    assert!(handle
        .provider_validation("openai", "")
        .await
        .unwrap()
        .validation
        .is_none());
    assert!(
        handle
            .validate_provider("openai", "", false)
            .await
            .unwrap()
            .valid
    );
    let mut endpoint = edit("openai", "");
    endpoint.base_url = Some("https://replacement.invalid/v1".into());
    handle.save_provider(endpoint).await.unwrap();
    let changed = handle.validate_provider("openai", "", false).await.unwrap();
    assert!(changed.valid && !changed.cached);
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let blob: Value = SettingsRepo::new(db)
        .get("settings/provider-validation")
        .unwrap()
        .unwrap();
    let encoded = serde_json::to_string(&blob).unwrap();
    for credential in [
        SECRET,
        NESTED_SECRET,
        "sk-new-write-only-canary",
        "apiKey",
        "authorization",
    ] {
        assert!(!encoded.contains(credential));
    }
    assert!(blob["openai:*"]["validated"].as_bool().unwrap());
    assert_eq!(blob["openai:*"]["validationBypassed"], false);
    assert_eq!(blob["openai:*"]["hash"]["algorithm"], "sha256-v1");
    let digest = blob["openai:*"]["hash"]["value"].as_str().unwrap();
    assert_eq!(digest.len(), 64);
    assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn bypass_is_explicit_revocable_and_never_substitutes_for_required_credentials() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db);
    repo.upsert_instance(&row("openai", "", config())).unwrap();
    repo.upsert_instance(&row("openai", "missing", json!({"model":"m"})))
        .unwrap();
    repo.upsert_instance(&row("ollama", "", json!({"model":"llama3"})))
        .unwrap();
    repo.upsert_instance(&row("typesafe-ai", "", config()))
        .unwrap();
    let (provider, calls) = client(vec![models("probed")]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let handle = runtime.handle();
    let skipped = handle
        .set_provider_validation_bypass("openai", "", true)
        .await
        .unwrap();
    assert!(skipped.valid && skipped.bypassed && !skipped.validated);
    let saved = handle
        .provider_validation("openai", "")
        .await
        .unwrap()
        .validation
        .unwrap();
    assert!(saved.validation_bypassed && !saved.validated);
    assert!(
        handle
            .validate_provider("openai", "", false)
            .await
            .unwrap()
            .cached
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let revoked = handle
        .set_provider_validation_bypass("openai", "", false)
        .await
        .unwrap();
    assert!(!revoked.valid && !revoked.bypassed && !revoked.validated);
    assert!(handle
        .provider_validation("openai", "")
        .await
        .unwrap()
        .validation
        .is_none());
    let probed = handle.validate_provider("openai", "", false).await.unwrap();
    assert!(probed.valid && probed.validated && !probed.bypassed);
    let missing = handle
        .set_provider_validation_bypass("openai", "missing", true)
        .await
        .unwrap();
    assert!(!missing.valid && !missing.has_credentials && !missing.bypassed);
    assert_eq!(missing.reason, Some(ValidationFailure::MissingCredentials));
    let local = handle.validate_provider("ollama", "", false).await.unwrap();
    assert!(local.valid && local.bypassed && !local.validated);
    assert!(
        handle
            .validate_provider("ollama", "", false)
            .await
            .unwrap()
            .cached
    );
    let unsupported = handle
        .validate_provider("typesafe-ai", "", false)
        .await
        .unwrap();
    assert!(!unsupported.valid && !unsupported.bypassed);
    assert_eq!(unsupported.reason, Some(ValidationFailure::Unavailable));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn chat_check_rejects_disabled_rotated_and_unprobeable_accounts_without_writing() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db.clone());
    let mut account = row("openai", "work", config());
    account.updated_at = 37;
    repo.upsert_instance(&account).unwrap();
    repo.upsert_instance(&row("ollama", "", json!({"model":"local"})))
        .unwrap();
    repo.upsert_instance(&row("openai", "empty", json!({"model":"no-key"})))
        .unwrap();
    let (provider, calls) = client(vec![]);
    let runtime = Runtime::open_with_providers(
        paths,
        HashMap::from([
            ("openai:work".into(), provider.clone()),
            ("ollama".into(), provider),
        ]),
    )
    .unwrap();
    let handle = runtime.handle();
    assert!(matches!(
        handle.prepare_chat_connection("openai").await,
        Err(ProviderToolsError::MissingAccount)
    ));
    assert!(matches!(
        handle.prepare_chat_connection("openai:").await,
        Err(ProviderToolsError::InvalidConfiguration)
    ));
    assert!(matches!(
        handle.prepare_chat_connection("openai:empty").await,
        Err(ProviderToolsError::InvalidConfiguration)
    ));
    assert!(matches!(
        handle.prepare_chat_connection("ollama").await,
        Err(ProviderToolsError::Unavailable)
    ));
    let prepared = handle.prepare_chat_connection("openai:work").await.unwrap();
    account.enabled = false;
    repo.upsert_instance(&account).unwrap();
    assert!(matches!(
        handle.prepare_chat_connection("openai:work").await,
        Err(ProviderToolsError::Disabled)
    ));
    assert!(matches!(
        handle.validate_chat_connection(prepared.clone()).await,
        Err(ProviderToolsError::ConfigurationChanged)
    ));
    account.enabled = true;
    account.config["apiKey"] = json!("sk-rotated-key");
    repo.upsert_instance(&account).unwrap();
    assert!(matches!(
        handle.validate_chat_connection(prepared).await,
        Err(ProviderToolsError::ConfigurationChanged)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(SettingsRepo::new(db)
        .get::<Value>("settings/provider-validation")
        .unwrap()
        .is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn chat_check_rejects_a_moved_primary_but_forces_discovery_for_the_exact_default() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db.clone());
    repo.upsert_instance(&row("openai", "", config())).unwrap();
    let (reply, entered, release) = held(models("stale-success"));
    let (default, default_calls) = client(vec![reply, models("fresh-success")]);
    let (work, work_calls) = client(vec![failure()]);
    let runtime = Runtime::open_with_providers(
        paths,
        HashMap::from([("openai".into(), default), ("openai:work".into(), work)]),
    )
    .unwrap();
    let handle = runtime.handle();
    let family = handle.prepare_chat_connection("openai").await.unwrap();
    let exact = handle.prepare_chat_connection("openai:*").await.unwrap();
    let pending = handle.clone();
    let task = tokio::spawn(async move { pending.validate_chat_connection(family).await });
    entered.await.unwrap();
    let mut primary = row("openai", "work", config());
    primary.is_primary = true;
    repo.upsert_instance(&primary).unwrap();
    release.send(()).unwrap();
    assert!(matches!(
        task.await.unwrap(),
        Err(ProviderToolsError::ConfigurationChanged)
    ));
    assert!(SettingsRepo::new(db)
        .get::<Value>("settings/provider-validation")
        .unwrap()
        .is_none());
    let bypass = handle
        .set_provider_validation_bypass("openai", "", true)
        .await
        .unwrap();
    assert!(bypass.bypassed && !bypass.validated);
    let verified = handle.validate_chat_connection(exact).await.unwrap();
    assert!(verified.validated && !verified.cached && !verified.bypassed);
    let selected = handle.prepare_chat_connection("openai").await.unwrap();
    let failed = handle.validate_chat_connection(selected).await.unwrap();
    assert_eq!(failed.reason, Some(ValidationFailure::ProbeFailed));
    assert_eq!(default_calls.load(Ordering::SeqCst), 2);
    assert_eq!(work_calls.load(Ordering::SeqCst), 1);
    assert!(
        handle
            .provider_validation("openai", "")
            .await
            .unwrap()
            .validation
            .unwrap()
            .validated
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn concurrent_instance_verdicts_preserve_siblings_and_malformed_cache_entries() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db.clone());
    let settings = SettingsRepo::new(db.clone());
    settings
        .set(
            "settings/provider-validation",
            &json!({"legacy":{"unknown":"preserve"},"openai:malformed":{"validated":"invalid"}}),
        )
        .unwrap();
    repo.upsert_instance(&row("openai", "malformed", config()))
        .unwrap();
    let mut providers = HashMap::new();
    for index in 0..16 {
        let instance = format!("account-{index}");
        let mut saved = row("openai", &instance, config());
        saved.config["model"] = json!(format!("model-{index}"));
        repo.upsert_instance(&saved).unwrap();
        let (provider, _) = client(vec![if index % 2 == 0 {
            models("valid-model")
        } else {
            failure()
        }]);
        providers.insert(format!("openai:{instance}"), provider);
    }
    let runtime = Runtime::open_with_providers(paths, providers).unwrap();
    let handle = runtime.handle();
    assert!(handle
        .provider_validation("openai", "malformed")
        .await
        .unwrap()
        .validation
        .is_none());
    let results = futures_util::future::join_all((0..16).map(|index| {
        let handle = handle.clone();
        async move {
            (
                index,
                handle
                    .validate_provider("openai", &format!("account-{index}"), false)
                    .await
                    .unwrap(),
            )
        }
    }))
    .await;
    for (index, result) in results {
        assert_eq!(result.valid, index % 2 == 0);
    }
    let blob: Value = settings
        .get("settings/provider-validation")
        .unwrap()
        .unwrap();
    assert_eq!(blob["legacy"], json!({"unknown":"preserve"}));
    assert_eq!(blob["openai:malformed"], json!({"validated":"invalid"}));
    for index in 0..16 {
        let instance = format!("account-{index}");
        let entry = &blob[format!("openai:{instance}")];
        assert_eq!(entry["validated"], index % 2 == 0);
        assert_eq!(entry["validationBypassed"], false);
        let saved = repo.get_instance("openai", &instance).unwrap().unwrap();
        assert_eq!(
            entry["hash"],
            serde_json::to_value(config_hash(&saved.config)).unwrap()
        );
    }
    assert!(!blob.to_string().contains(SECRET));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_probe_for_an_edited_or_deleted_account_cannot_record_a_current_validation() {
    for delete in [false, true] {
        let (_directory, paths, db) = profile();
        ProviderRepo::new(db)
            .upsert_instance(&row("openai", "", config()))
            .unwrap();
        let (reply, entered, release) = held(models("old-config-model"));
        let (provider, _) = client(vec![reply]);
        let runtime =
            Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)]))
                .unwrap();
        let handle = runtime.handle();
        let pending_handle = handle.clone();
        let pending =
            tokio::spawn(async move { pending_handle.validate_provider("openai", "", true).await });
        entered.await.unwrap();
        if delete {
            assert!(handle.delete_provider("openai", "").await.unwrap());
        } else {
            let mut changed = edit("openai", "");
            changed.api_key = Some("sk-rotated-while-pending".into());
            handle.save_provider(changed).await.unwrap();
        }
        release.send(()).unwrap();
        assert!(matches!(
            pending.await.unwrap(),
            Err(ProviderToolsError::ConfigurationChanged)
        ));
        assert!(handle
            .provider_validation("openai", "")
            .await
            .unwrap()
            .validation
            .is_none());
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn a_slow_old_probe_cannot_overwrite_a_new_forced_verdict() {
    let (_directory, paths, db) = profile();
    ProviderRepo::new(db)
        .upsert_instance(&row("openai", "", config()))
        .unwrap();
    let (reply, entered, release) = held(models("stale-success"));
    let (provider, calls) = client(vec![reply, failure()]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let handle = runtime.handle();
    let pending_handle = handle.clone();
    let pending =
        tokio::spawn(async move { pending_handle.validate_provider("openai", "", true).await });
    entered.await.unwrap();
    let newer = handle.validate_provider("openai", "", true).await.unwrap();
    assert!(!newer.valid && !newer.cached);
    release.send(()).unwrap();
    assert!(matches!(
        pending.await.unwrap(),
        Err(ProviderToolsError::Superseded)
    ));
    let still_failed = handle.validate_provider("openai", "", false).await.unwrap();
    assert!(!still_failed.valid && still_failed.cached);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_malformed_keyless_account_cannot_be_marked_valid_by_bypass() {
    let (_directory, paths, db) = profile();
    ProviderRepo::new(db.clone())
        .upsert_instance(&row("ollama", "", json!("malformed configuration")))
        .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    assert!(matches!(
        handle.validate_provider("ollama", "", false).await,
        Err(ProviderToolsError::InvalidConfiguration)
    ));
    assert!(matches!(
        handle
            .set_provider_validation_bypass("ollama", "", true)
            .await,
        Err(ProviderToolsError::InvalidConfiguration)
    ));
    assert!(SettingsRepo::new(db)
        .get::<Value>("settings/provider-validation")
        .unwrap()
        .is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_validation_storage_is_an_error_and_is_never_replaced() {
    for malformed in [
        json!(["not-an-object"]),
        json!("not-an-object"),
        json!(false),
        json!(5),
        Value::Null,
    ] {
        let (_directory, paths, db) = profile();
        ProviderRepo::new(db.clone())
            .upsert_instance(&row("openai", "", config()))
            .unwrap();
        let settings = SettingsRepo::new(db);
        settings
            .set("settings/provider-validation", &malformed)
            .unwrap();
        let (provider, calls) = client(vec![]);
        let runtime =
            Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)]))
                .unwrap();
        let handle = runtime.handle();
        assert!(matches!(
            handle.validate_provider("openai", "", true).await,
            Err(ProviderToolsError::InvalidConfiguration)
        ));
        assert!(matches!(
            handle
                .set_provider_validation_bypass("openai", "", true)
                .await,
            Err(ProviderToolsError::InvalidConfiguration)
        ));
        assert!(matches!(
            handle.provider_validation("openai", "").await,
            Err(anima_runtime::providers::ProviderError::InvalidConfiguration)
        ));
        assert_eq!(
            settings
                .get::<Value>("settings/provider-validation")
                .unwrap()
                .unwrap(),
            malformed
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn validation_survives_reopen_but_not_a_changed_hash_marker_or_missing_account() {
    let (_directory, paths, db) = profile();
    ProviderRepo::new(db.clone())
        .upsert_instance(&row("openai", "work", config()))
        .unwrap();
    let (provider, first_calls) = client(vec![models("confirmed")]);
    let runtime = Runtime::open_with_providers(
        paths.clone(),
        HashMap::from([("openai:work".into(), provider)]),
    )
    .unwrap();
    assert!(
        runtime
            .handle()
            .validate_provider("openai", "work", false)
            .await
            .unwrap()
            .valid
    );
    assert_eq!(first_calls.load(Ordering::SeqCst), 1);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let (provider, reopened_calls) = client(vec![failure()]);
    let reopened =
        Runtime::open_with_providers(paths, HashMap::from([("openai:work".into(), provider)]))
            .unwrap();
    let handle = reopened.handle();
    let reused = handle
        .validate_provider("openai", "work", false)
        .await
        .unwrap();
    assert!(reused.valid && reused.cached && reused.validated && !reused.bypassed);
    assert_eq!(reopened_calls.load(Ordering::SeqCst), 0);
    let missing = handle
        .validate_provider("openai", "absent", false)
        .await
        .unwrap();
    assert!(!missing.valid && !missing.cached && !missing.has_credentials);
    assert_eq!(missing.reason, Some(ValidationFailure::MissingAccount));
    assert!(handle
        .provider_validation("openai", "absent")
        .await
        .unwrap()
        .validation
        .is_none());
    assert!(matches!(
        handle
            .validate_provider("nonexistent-provider-int111-xyz", "", true)
            .await,
        Err(ProviderToolsError::UnknownProvider)
    ));
    let settings = SettingsRepo::new(db);
    let mut blob: Value = settings
        .get("settings/provider-validation")
        .unwrap()
        .unwrap();
    blob["openai:work"]["hash"]["algorithm"] = json!("sha256-v0");
    let (_, stamp) = settings
        .get_with_updated_at::<Value>("settings/provider-validation")
        .unwrap()
        .unwrap();
    settings
        .set_if_unchanged("settings/provider-validation", &blob, stamp)
        .unwrap();
    let reprobed = handle
        .validate_provider("openai", "work", false)
        .await
        .unwrap();
    assert!(!reprobed.valid && !reprobed.cached);
    assert_eq!(reopened_calls.load(Ordering::SeqCst), 1);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn saved_voice_metadata_is_typed_and_never_echoes_nested_credentials() {
    let (_directory, paths, db) = profile();
    let settings = SettingsRepo::new(db);
    settings.set("settings/voices", &json!({"designs":{"ming3-local":[
        {"id":"designed-voice","name":"Quiet voice","designPrompt":"private prompt", "compatibleModels":["ming3"]},
        {"id":"other-voice","name":"Other voice"}
    ]}})).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let catalog = handle.provider_voices("ming3-local").await.unwrap();
    assert_eq!(catalog.availability, Availability::Unavailable);
    let design = catalog
        .voices
        .iter()
        .find(|voice| voice.id == "designed-voice")
        .unwrap();
    assert_eq!(design.name, "Quiet voice");
    assert_eq!(design.compatible_models, ["ming3"]);
    assert!(!format!("{catalog:?}").contains("private prompt"));
    settings.set("settings/voices", &json!({"designs":{"ming3-local":[
        {"id":"bad-voice","name":format!("Echo {NESTED_SECRET}"),"nested":{"apiKey":NESTED_SECRET}}
    ]}})).unwrap();
    let error = handle.provider_voices("ming3-local").await.unwrap_err();
    assert!(matches!(error, ProviderToolsError::InvalidConfiguration));
    assert!(!format!("{error:?}: {error}").contains(NESTED_SECRET));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn unavailable_lifecycle_actions_never_report_prepared_or_disposed() {
    let (_directory, paths, _db) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    for id in ["ming3-local", "moss-nano-local", "browser-web-speech-api"] {
        for status in [
            handle.provider_engine_status(id, "").await.unwrap(),
            handle.load_provider_engine(id, "").await.unwrap(),
            handle.dispose_provider_engine(id, "").await.unwrap(),
        ] {
            assert_eq!(status.provider_id, id);
            assert_eq!(status.state, EngineState::Unavailable);
            assert!(!status.disposed);
        }
    }
    let remote = handle.load_provider_engine("openai", "work").await.unwrap();
    assert_eq!(remote.state, EngineState::Remote);
    assert_eq!(remote.instance_id, "work");
    assert!(
        !handle
            .dispose_provider_engine("openai", "work")
            .await
            .unwrap()
            .disposed
    );
    #[cfg(not(feature = "kokoro"))]
    {
        let disabled = handle
            .load_provider_engine("kokoro-local", "")
            .await
            .unwrap();
        assert_eq!(disabled.state, EngineState::FeatureDisabled);
        assert!(!disabled.disposed);
        assert_eq!(
            handle
                .provider_voices("kokoro-local")
                .await
                .unwrap()
                .availability,
            Availability::FeatureDisabled
        );
    }
    assert!(matches!(
        handle.load_provider_engine("unknown-engine", "").await,
        Err(ProviderToolsError::UnknownProvider)
    ));
    runtime.shutdown().await.unwrap();
}
