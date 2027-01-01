// SPDX-License-Identifier: MIT

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anima_llm::{ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::provider_tools::{
    Availability, EngineState, ProviderCategory, ProviderToolsError, ValidationFailure,
};
use anima_runtime::providers::{config_hash, ProviderEdit};
use anima_runtime::{OpenError, ProfilePaths, Runtime};
use anima_store::{Database, ProviderKind, ProviderRepo, SettingsRepo, StoredProvider};
use serde_json::{json, Value};
use tokio::sync::oneshot;

const SECRET: &str = "sk-provider-tools-private-canary";
const NESTED_SECRET: &str = "nested-provider-tools-private-canary";
const URL_SECRET: &str = "url-provider-tools-private-canary";
const URL_TOKEN: &str = "query-provider-tools-private-canary";
const VALIDATION: &str = "settings/provider-validation";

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

fn successful_entry(key: &str, config: &Value) -> Value {
    json!({
        "instanceId": key,
        "validated": true,
        "validationBypassed": false,
        "hash": config_hash(config),
    })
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
        "browser-web-speech-api",
        "mimo-audio-transcription",
    ] {
        assert!(!definitions.iter().any(|definition| definition.id == id));
        assert!(matches!(
            handle.provider_capabilities(id).await,
            Err(ProviderToolsError::UnknownProvider)
        ));
    }
    for id in ["ming3-local", "moss-nano-local"] {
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
    assert!(!catalog
        .platforms
        .iter()
        .any(|platform| platform.id == "google"));
    let groq = catalog
        .models
        .iter()
        .find(|model| model.platform == "groq" && model.model_id == "openai/gpt-oss-120b")
        .unwrap();
    assert_eq!(groq.limits.as_ref().unwrap().rpm, Some(30));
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
async fn reserved_on_device_accounts_never_reach_http_adapters() {
    use anima_core::settings::{ChatProviderSettings, SettingsSection};
    use anima_runtime::provider_tools::chat_eligible;

    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db.clone());
    let settings = SettingsRepo::new(db.clone());
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let ids = [
        "web-llm",
        "webllm",
        "apple-core-ai",
        "web-rwkv",
        "moondream-local",
        "blip-local",
        "WEB-LLM",
    ];
    for id in ids {
        for (instance, kind) in [
            ("local", ProviderKind::LocalServer),
            ("compatible", ProviderKind::OpenAiCompatible),
        ] {
            let mut account = row(
                id,
                instance,
                json!({"base_url":endpoint, "api_key":SECRET, "model":"private-model"}),
            );
            account.kind = kind;
            account.is_primary = instance == "local";
            repo.upsert_instance(&account).unwrap();
        }
    }
    let mut no_url = row("web-llm", "offline", json!({"model":"offline"}));
    no_url.kind = ProviderKind::LocalServer;
    repo.upsert_instance(&no_url).unwrap();
    settings
        .set(
            ChatProviderSettings::KEY,
            &json!({"activeProvider":"web-llm"}),
        )
        .unwrap();
    let before = repo.list().unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let accounts = handle.providers().await.unwrap();
    assert_eq!(accounts.len(), before.len());
    assert!(accounts.iter().all(|account| !chat_eligible(account)));
    assert!(!serde_json::to_string(&accounts).unwrap().contains(SECRET));
    assert!(handle
        .select_provider("web-llm:offline", "wrong")
        .await
        .is_err());
    for id in ids {
        assert!(handle.select_provider(id, "wrong").await.is_err());
        for instance in ["local", "compatible"] {
            let selector = format!("{id}:{instance}");
            assert!(handle.select_provider(&selector, "wrong").await.is_err());
            let result = async {
                let discovered = handle.provider_models(id, instance).await;
                assert!(matches!(discovered, Err(ProviderToolsError::Unavailable)));
                let check = handle.validate_provider(id, instance, true).await.unwrap();
                assert_eq!(check.reason, Some(ValidationFailure::Unavailable));
                assert!(check.has_credentials && !check.valid && !check.bypassed);
            };
            tokio::select! {
                _ = listener.accept() => panic!("an on-device account attempted HTTP"),
                () = result => {}
            }
            let caps = handle.provider_capabilities(&selector).await.unwrap();
            assert_eq!(caps.availability, Availability::Unavailable);
            assert!(!caps.chat && !caps.models && !caps.tools);
            let status = handle.provider_engine_status(id, instance).await.unwrap();
            assert_eq!(status.state, EngineState::Unavailable);
        }
    }
    // The restriction is on exact engine identities, not the local protocol
    // or substrings in a user's own server name.
    let mut custom = row(
        "my-web-llm",
        "",
        json!({"base_url":endpoint, "model":"local-model"}),
    );
    custom.kind = ProviderKind::LocalServer;
    repo.upsert_instance(&custom).unwrap();
    assert!(
        handle
            .provider_capabilities("my-web-llm")
            .await
            .unwrap()
            .chat
    );
    let native = handle
        .provider_capabilities("llama-cpp-local")
        .await
        .unwrap();
    assert_eq!(native.chat, cfg!(feature = "local-llm"));
    assert!(!native.models);
    runtime.shutdown().await.unwrap();
    let core = anima_core::AppCore::new(db);
    assert!(anima_runtime::providers::selection(&core)
        .unwrap()
        .is_none());
    for account in before {
        let stored = repo
            .get_instance(&account.id, &account.instance_id)
            .unwrap();
        assert!(stored.as_ref() == Some(&account));
    }
}

#[tokio::test]
async fn retired_accounts_cannot_reuse_cached_validation_discover_or_prepare_a_client() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db.clone());
    let settings = SettingsRepo::new(db);
    let mut decisions = json!({});
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let cases = [
        ("google-generative-ai", ProviderKind::OpenAiCompatible),
        ("anthropic", ProviderKind::LocalServer),
        ("amazon-bedrock", ProviderKind::OpenAiCompatible),
        ("typesafe-ai", ProviderKind::OpenAiCompatible),
        ("deepgram-transcription", ProviderKind::OpenAiCompatible),
        ("elevenlabs-native", ProviderKind::OpenAiCompatible),
        ("retired-custom", ProviderKind::AwsBedrock),
        ("ollama", ProviderKind::Anthropic),
        ("whisper-local", ProviderKind::GoogleGemini),
    ];
    for (id, kind) in cases {
        let mut account = row(
            id,
            "work",
            json!({"model":"opaque-model", "api_key":SECRET, "base_url":endpoint}),
        );
        account.kind = kind;
        account.is_primary = true;
        account.updated_at = 13;
        let key = format!("{id}:work");
        decisions[&key] = successful_entry(&key, &account.config);
        repo.upsert_instance(&account).unwrap();
    }
    settings.set(VALIDATION, &decisions).unwrap();
    let before = repo.list().unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let listing = handle.provider_listing().await.unwrap();
    assert!(listing.accounts.is_empty() && listing.blocked_families.is_empty());
    for (id, _) in cases {
        let key = format!("{id}:work");
        assert!(handle.provider_account(id, "work").await.unwrap().is_none());
        assert!(handle.provider_validation(id, "work").await.is_err());
        assert!(handle.prepare_chat_connection(&key).await.is_err());
        assert!(handle.select_provider(id, "alternate").await.is_err());
        assert!(handle.select_provider(&key, "alternate").await.is_err());
        assert!(handle.save_provider(edit(id, "work")).await.is_err());
        assert!(handle
            .delete_provider_if_current(id, "work", 13)
            .await
            .is_err());
        for force in [false, true] {
            assert!(matches!(
                handle.validate_provider(id, "work", force).await,
                Err(ProviderToolsError::UnknownProvider)
            ));
            assert!(matches!(
                handle
                    .set_provider_validation_bypass(id, "work", force)
                    .await,
                Err(ProviderToolsError::UnknownProvider)
            ));
        }
        let discovery = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            handle.provider_models_if_current(id, "work", 13),
        )
        .await
        .expect("a retired account must be rejected before contacting its endpoint");
        assert!(matches!(
            discovery,
            Err(ProviderToolsError::UnknownProvider)
        ));
        assert!(matches!(
            handle.provider_engine_status(id, "work").await,
            Err(ProviderToolsError::UnknownProvider)
        ));
        assert!(matches!(
            handle.load_provider_engine_if_current(id, "work", 13).await,
            Err(ProviderToolsError::UnknownProvider)
        ));
        assert!(matches!(
            handle.dispose_provider_engine(id, "work").await,
            Err(ProviderToolsError::UnknownProvider)
        ));
    }
    for id in [
        "google-generative-ai",
        "deepgram-transcription",
        "elevenlabs-native",
    ] {
        assert!(handle.save_provider(edit(id, "new")).await.is_err());
    }
    runtime.shutdown().await.unwrap();
    assert!(repo.list().unwrap() == before);
    assert!(settings.get::<Value>(VALIDATION).unwrap().as_ref() == Some(&decisions));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let reopened = Runtime::open(paths).unwrap();
    assert!(reopened.handle().providers().await.unwrap().is_empty());
    reopened.shutdown().await.unwrap();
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
    saved["apiKey"] = json!(format!("  {SECRET}  "));
    saved["extra"]["alternate"] =
        json!("//user:relative-password@invalid.test?api_key=relative-token");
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
        models("contains-relative-password"),
        models("contains-relative-token"),
        failure(),
        models("safe-model"),
    ]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let handle = runtime.handle();
    for _ in 0..7 {
        let error = handle.provider_models("openai", "").await.unwrap_err();
        assert!(matches!(error, ProviderToolsError::DiscoveryFailed));
        let display = format!("{error:?}: {error}");
        for secret in [
            SECRET,
            NESTED_SECRET,
            URL_SECRET,
            URL_TOKEN,
            "relative-password",
            "relative-token",
        ] {
            assert!(!display.contains(secret));
        }
        assert!(!display.contains("private/path") && !display.contains("invalid.test"));
    }
    let public = handle.provider_models("openai", "").await.unwrap();
    assert_eq!(public[0].id, "safe-model");
    assert_eq!(public[0].owned_by.as_deref(), Some("owner"));
    assert_eq!(calls.load(Ordering::SeqCst), 8);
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
    repo.upsert_instance(&row("laya-local", "", config()))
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
    assert!(!local.has_credentials && !local.cached && local.reason.is_none());
    assert_eq!(
        handle
            .provider_validation("ollama", "")
            .await
            .unwrap()
            .validation
            .unwrap()
            .instance_id,
        "ollama:*"
    );
    assert!(
        handle
            .validate_provider("ollama", "", false)
            .await
            .unwrap()
            .cached
    );
    let unsupported = handle
        .validate_provider("laya-local", "", false)
        .await
        .unwrap();
    assert!(!unsupported.valid && !unsupported.bypassed);
    assert_eq!(unsupported.reason, Some(ValidationFailure::Unavailable));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn partial_credentials_replace_a_stale_positive_and_retain_the_cached_missing_key_reason() {
    let (_directory, paths, db) = profile();
    let saved = row(
        "cloudflare-workers-ai",
        "work",
        json!({"api_key":SECRET, "model":"worker"}),
    );
    let repo = ProviderRepo::new(db.clone());
    repo.upsert_instance(&saved).unwrap();
    let key = "cloudflare-workers-ai:work";
    SettingsRepo::new(db)
        .set(
            VALIDATION,
            &json!({(key): successful_entry(key, &saved.config)}),
        )
        .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let prior = handle
        .provider_validation("cloudflare-workers-ai", "work")
        .await
        .unwrap();
    assert!(prior.has_credentials && prior.validation.is_none());
    for cached in [false, true] {
        let verdict = handle
            .validate_provider("cloudflare-workers-ai", "work", false)
            .await
            .unwrap();
        assert!(
            verdict.has_credentials && !verdict.valid && !verdict.bypassed && !verdict.validated
        );
        assert_eq!(verdict.reason, Some(ValidationFailure::MissingCredentials));
        assert_eq!(verdict.cached, cached);
    }
    // A usable account-scoped endpoint may be supplied by either saved shape
    // or explicitly by the user. Checking admission must not probe those URLs.
    for mut config in [
        json!({"accountId":"workspace"}),
        json!({"extra_json":{"account_id":"workspace"}}),
        json!({"baseUrl":"https://compatible.invalid/v1"}),
    ] {
        config["api_key"] = json!(SECRET);
        config["model"] = json!("worker");
        repo.upsert_instance(&row("cloudflare-workers-ai", "work", config))
            .unwrap();
        let admitted = handle
            .set_provider_validation_bypass("cloudflare-workers-ai", "work", true)
            .await
            .unwrap();
        assert!(
            admitted.has_credentials && admitted.valid && admitted.bypassed && !admitted.validated
        );
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn empty_instance_checks_the_default_and_forcing_work_replaces_only_its_bypass() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db);
    repo.upsert_instance(&row("openai", "", config())).unwrap();
    let mut work = row("openai", "work", config());
    work.is_primary = true;
    repo.upsert_instance(&work).unwrap();
    let reviewed = repo
        .get_instance("openai", "work")
        .unwrap()
        .unwrap()
        .updated_at;
    let (family, family_calls) = client(vec![]);
    let (default, default_calls) = client(vec![failure()]);
    let (named, named_calls) = client(vec![models("work-model")]);
    let runtime = Runtime::open_with_providers(
        paths,
        HashMap::from([
            ("openai".into(), family),
            ("openai:*".into(), default),
            ("openai:work".into(), named),
        ]),
    )
    .unwrap();
    let handle = runtime.handle();
    let bypass = handle
        .set_provider_validation_bypass_if_current("openai", "work", true, reviewed)
        .await
        .unwrap();
    assert!(bypass.valid && bypass.bypassed && !bypass.validated);
    let rejected = handle.validate_provider("openai", "", false).await.unwrap();
    assert!(!rejected.valid && !rejected.cached);
    assert_eq!(rejected.reason, Some(ValidationFailure::ProbeFailed));
    let checked = handle
        .validate_provider_if_current("openai", "work", true, reviewed)
        .await
        .unwrap();
    assert!(checked.valid && checked.validated && !checked.bypassed && !checked.cached);
    assert_eq!(checked.reason, None);
    let prior = handle.validate_provider("openai", "", false).await.unwrap();
    assert!(prior.cached && !prior.valid);
    assert_eq!(family_calls.load(Ordering::SeqCst), 0);
    assert_eq!(default_calls.load(Ordering::SeqCst), 1);
    assert_eq!(named_calls.load(Ordering::SeqCst), 1);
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
async fn late_instance_a_failure_preserves_instance_b_success_and_both_fingerprints() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db);
    let a = json!({"api_key":SECRET, "model":"a"});
    let b = json!({"api_key":SECRET, "model":"b"});
    repo.upsert_instance(&row("openai", "instance-a", a.clone()))
        .unwrap();
    repo.upsert_instance(&row("openai", "instance-b", b.clone()))
        .unwrap();
    let (reply, entered, release) = held(failure());
    let (first, _) = client(vec![reply]);
    let (second, _) = client(vec![models("b")]);
    let runtime = Runtime::open_with_providers(
        paths,
        HashMap::from([
            ("openai:instance-a".into(), first),
            ("openai:instance-b".into(), second),
        ]),
    )
    .unwrap();
    let handle = runtime.handle();
    let pending = handle.clone();
    let late = tokio::spawn(async move {
        pending
            .validate_provider("openai", "instance-a", true)
            .await
    });
    entered.await.unwrap();
    assert!(
        handle
            .validate_provider("openai", "instance-b", true)
            .await
            .unwrap()
            .validated
    );
    release.send(()).unwrap();
    assert_eq!(
        late.await.unwrap().unwrap().reason,
        Some(ValidationFailure::ProbeFailed)
    );
    for (instance, expected, valid) in [("instance-a", a, false), ("instance-b", b, true)] {
        let state = handle
            .provider_validation("openai", instance)
            .await
            .unwrap()
            .validation
            .unwrap();
        assert_eq!(state.validated, valid);
        assert!(!state.validation_bypassed);
        assert_eq!(state.hash, config_hash(&expected));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn checks_discovery_and_bypass_require_the_reviewed_revision_even_after_model_undo() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db);
    let (reply, entered, release) = held(models("old-model"));
    let (provider, calls) = client(vec![reply, models("after-undo")]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai:work".into(), provider)]))
            .unwrap();
    let handle = runtime.handle();
    let mut initial = edit("openai", "work");
    initial.api_key = Some(SECRET.into());
    handle.save_provider(initial).await.unwrap();
    let saved = repo.get_instance("openai", "work").unwrap().unwrap();
    let old = saved.updated_at;
    let pending = handle.clone();
    let late = tokio::spawn(async move {
        pending
            .validate_provider_if_current("openai", "work", true, old)
            .await
    });
    entered.await.unwrap();
    let mut change = edit("openai", "work");
    change.model = "temporary-model".into();
    handle.save_provider(change).await.unwrap();
    handle.save_provider(edit("openai", "work")).await.unwrap();
    let current = repo.get_instance("openai", "work").unwrap().unwrap();
    assert!(saved.config == current.config && old != current.updated_at);
    release.send(()).unwrap();
    assert!(matches!(
        late.await.unwrap(),
        Err(ProviderToolsError::ConfigurationChanged)
    ));
    assert!(matches!(
        handle
            .provider_models_if_current("openai", "work", old)
            .await,
        Err(ProviderToolsError::ConfigurationChanged)
    ));
    assert!(matches!(
        handle
            .validate_provider_if_current("openai", "work", true, old)
            .await,
        Err(ProviderToolsError::ConfigurationChanged)
    ));
    assert!(matches!(
        handle
            .set_provider_validation_bypass_if_current("openai", "work", true, old)
            .await,
        Err(ProviderToolsError::ConfigurationChanged)
    ));
    assert!(handle
        .provider_validation("openai", "work")
        .await
        .unwrap()
        .validation
        .is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let models = handle
        .provider_models_if_current("openai", "work", current.updated_at)
        .await
        .unwrap();
    assert_eq!(models[0].id, "after-undo");
    let mut disabled = edit("openai", "work");
    disabled.enabled = false;
    handle.save_provider(disabled).await.unwrap();
    assert!(matches!(
        handle.validate_provider("openai", "work", true).await,
        Err(ProviderToolsError::Disabled)
    ));
    assert!(matches!(
        handle
            .set_provider_validation_bypass("openai", "work", true)
            .await,
        Err(ProviderToolsError::Disabled)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn explicit_bypass_and_revocation_supersede_a_pending_check_even_if_the_slot_ends_empty() {
    let (_directory, paths, db) = profile();
    ProviderRepo::new(db)
        .upsert_instance(&row("openai", "", config()))
        .unwrap();
    let (reply, entered, release) = held(models("stale-success"));
    let (provider, _) = client(vec![reply]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let handle = runtime.handle();
    let pending = handle.clone();
    let late = tokio::spawn(async move { pending.validate_provider("openai", "", true).await });
    entered.await.unwrap();
    assert!(
        handle
            .set_provider_validation_bypass("openai", "", true)
            .await
            .unwrap()
            .bypassed
    );
    let revoke = handle
        .set_provider_validation_bypass("openai", "", false)
        .await
        .unwrap();
    assert_eq!(revoke.reason, Some(ValidationFailure::NotValidated));
    release.send(()).unwrap();
    assert!(matches!(
        late.await.unwrap(),
        Err(ProviderToolsError::Superseded)
    ));
    assert!(handle
        .provider_validation("openai", "")
        .await
        .unwrap()
        .validation
        .is_none());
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
async fn a_slot_replaced_during_discovery_cannot_be_reverted_by_the_pending_result() {
    let (_directory, paths, db) = profile();
    ProviderRepo::new(db.clone())
        .upsert_instance(&row("openai", "", config()))
        .unwrap();
    let settings = SettingsRepo::new(db);
    let (reply, entered, release) = held(failure());
    let (provider, _) = client(vec![reply]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let handle = runtime.handle();
    let pending = handle.clone();
    let late = tokio::spawn(async move { pending.validate_provider("openai", "", true).await });
    entered.await.unwrap();
    // A restored profile slot has no in-memory attempt number or decision time.
    let replacement = json!({"openai:*":successful_entry("openai:*", &config())});
    settings.set(VALIDATION, &replacement).unwrap();
    release.send(()).unwrap();
    assert!(matches!(
        late.await.unwrap(),
        Err(ProviderToolsError::Superseded)
    ));
    assert_eq!(
        settings.get::<Value>(VALIDATION).unwrap().unwrap(),
        replacement
    );
    assert!(
        handle
            .validate_provider("openai", "", false)
            .await
            .unwrap()
            .validated
    );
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
async fn invalid_database_path_denies_validation_before_an_account_or_probe_can_be_opened() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let database = paths.data.join("airi.sqlite");
    std::fs::create_dir_all(&database).unwrap();
    let (provider, calls) = client(vec![]);
    assert!(matches!(
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])),
        Err(OpenError::InvalidPath)
    ));
    assert!(database.is_dir());
    assert!(std::fs::read_dir(database).unwrap().next().is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn stale_validation_blob_writes_cannot_undo_the_default_or_drop_a_new_sibling() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db.clone());
    repo.upsert_instance(&row("openai", "", config())).unwrap();
    repo.upsert_instance(&row("ollama", "local", json!({"model":"m"})))
        .unwrap();
    let first = SettingsRepo::new(db);
    let second = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    let (provider, _) = client(vec![models("m")]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let handle = runtime.handle();
    assert!(
        handle
            .validate_provider("openai", "", true)
            .await
            .unwrap()
            .validated
    );
    let snapshot = |repo: &SettingsRepo| {
        repo.get_with_updated_at::<Value>(VALIDATION)
            .unwrap()
            .unwrap()
    };
    let (mut stale, stamp) = snapshot(&first);
    let (other, other_stamp) = snapshot(&second);
    assert_eq!(stamp, other_stamp);
    assert_eq!(stale, other);
    assert!(
        handle
            .set_provider_validation_bypass("ollama", "local", true)
            .await
            .unwrap()
            .bypassed
    );
    stale["openai:*"]["validated"] = json!(false);
    for repo in [&first, &second] {
        let error = repo
            .set_if_unchanged(VALIDATION, &stale, stamp)
            .unwrap_err();
        assert!(error.to_string().contains("stale snapshot"));
        let (stored, current) = snapshot(repo);
        assert!(current > stamp);
        assert_eq!(stored.as_object().unwrap().len(), 2);
        assert_eq!(stored["openai:*"]["validated"], true);
        assert_eq!(stored["ollama:local"]["validationBypassed"], true);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn replacing_primary_validation_keeps_the_other_adapters_bypass_and_fingerprint() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db.clone());
    let settings = SettingsRepo::new(db);
    let original = config();
    repo.upsert_instance(&row("openai", "primary", original.clone()))
        .unwrap();
    repo.upsert_instance(&row("ollama", "local", original.clone()))
        .unwrap();
    let (provider, _) = client(vec![models("m"), failure()]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai:primary".into(), provider)]))
            .unwrap();
    let handle = runtime.handle();
    assert!(
        handle
            .validate_provider("openai", "primary", false)
            .await
            .unwrap()
            .validated
    );
    let bypass = handle
        .set_provider_validation_bypass("ollama", "local", true)
        .await
        .unwrap();
    assert!(!bypass.validated && bypass.bypassed);
    let before: Value = settings.get(VALIDATION).unwrap().unwrap();
    assert_eq!(before.as_object().unwrap().len(), 2);
    assert_eq!(before["openai:primary"]["validated"], true);
    assert_eq!(before["ollama:local"]["validated"], false);
    assert_eq!(before["ollama:local"]["validationBypassed"], true);
    let mut update = edit("openai", "primary");
    update.model = "changed".into();
    handle.save_provider(update).await.unwrap();
    let changed = repo.get_instance("openai", "primary").unwrap().unwrap();
    let rejected = handle
        .validate_provider("openai", "primary", false)
        .await
        .unwrap();
    assert!(!rejected.valid && !rejected.cached);
    let after: Value = settings.get(VALIDATION).unwrap().unwrap();
    assert_eq!(after.as_object().unwrap().len(), 2);
    assert_eq!(after["openai:primary"]["validated"], false);
    assert_eq!(
        after["openai:primary"]["hash"],
        json!(config_hash(&changed.config))
    );
    assert_eq!(after["ollama:local"], before["ollama:local"]);
    assert_eq!(after["ollama:local"]["hash"], json!(config_hash(&original)));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mismatched_inner_identity_cannot_redirect_a_saved_decision_or_its_cache_hit() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db.clone());
    repo.upsert_instance(&row("openai", "", config())).unwrap();
    repo.upsert_instance(&row("inner", "other", config()))
        .unwrap();
    let settings = SettingsRepo::new(db);
    let planted = json!({"openai:*": successful_entry("inner:other", &config())});
    settings.set(VALIDATION, &planted).unwrap();
    let (provider, calls) = client(vec![]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let handle = runtime.handle();
    let saved = handle
        .provider_validation("openai", "")
        .await
        .unwrap()
        .validation
        .unwrap();
    assert!(saved.validated);
    assert_eq!(saved.instance_id, "openai:*");
    assert!(handle
        .provider_validation("inner", "other")
        .await
        .unwrap()
        .validation
        .is_none());
    let verdict = handle.validate_provider("openai", "", false).await.unwrap();
    assert!(verdict.valid && verdict.cached && verdict.validated);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(settings.get::<Value>(VALIDATION).unwrap().unwrap(), planted);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn validation_reuse_respects_json_types_shape_order_and_equivalent_decoding() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db.clone());
    let settings = SettingsRepo::new(db);
    let pairs = [
        (json!(true), json!(1), false),
        (json!(true), json!("true"), false),
        (json!(false), Value::Null, false),
        (json!(false), json!(0), false),
        (json!(""), Value::Null, false),
        (json!(1), json!(1.0), false),
        (json!(["a", "b"]), json!(["b", "a"]), false),
        (json!([1, 2]), json!({"0":1,"1":2}), false),
        (json!({}), json!([]), false),
        (json!({"a":1}), json!({"a":1, "b":null}), false),
        (
            serde_json::from_str(
                r#"{ "nested": {"b": 2, "a": "caf\u00e9"}, "apiKey": "sk-\u0065" }"#,
            )
            .unwrap(),
            json!({"apiKey":"sk-e", "nested":{"a":"café","b":2}}),
            true,
        ),
        (
            serde_json::from_str(r#"{"model":"a","model":"b"}"#).unwrap(),
            json!({"model":"b"}),
            true,
        ),
    ];
    let mut saved = json!({});
    for (index, (left, right, equivalent)) in pairs.iter().enumerate() {
        assert_eq!(config_hash(left) == config_hash(right), *equivalent);
        let instance = index.to_string();
        let key = format!("ollama:{instance}");
        let local = |extra: &Value| json!({"model":"local","extra":extra});
        repo.upsert_instance(&row("ollama", &instance, local(right)))
            .unwrap();
        saved[&key] = successful_entry(&key, &local(left));
    }
    settings.set(VALIDATION, &saved).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    for (index, (_, _, equivalent)) in pairs.into_iter().enumerate() {
        let instance = index.to_string();
        let prior = handle
            .provider_validation("ollama", &instance)
            .await
            .unwrap();
        assert_eq!(prior.validation.is_some(), equivalent);
        let verdict = handle
            .validate_provider("ollama", &instance, false)
            .await
            .unwrap();
        assert_eq!(verdict.cached, equivalent);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn future_dated_decision_survives_a_failed_attempt_and_sibling_write_but_not_revocation() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db.clone());
    let old = config();
    let mut new = old.clone();
    new["model"] = json!("different");
    repo.upsert_instance(&row("openai", "", new)).unwrap();
    repo.upsert_instance(&row("ollama", "local", json!({"model":"m"})))
        .unwrap();
    let settings = SettingsRepo::new(db);
    let mut planted = successful_entry("openai:*", &old);
    planted["lastValidated"] = json!(9_999_999_999_999_i64);
    settings
        .set(VALIDATION, &json!({"openai:*":planted}))
        .unwrap();
    let (provider, calls) = client(vec![failure()]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let handle = runtime.handle();
    assert!(matches!(
        handle.validate_provider("openai", "", true).await,
        Err(ProviderToolsError::Superseded)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(handle
        .provider_validation("openai", "")
        .await
        .unwrap()
        .validation
        .is_none());
    assert!(
        handle
            .set_provider_validation_bypass("ollama", "local", true)
            .await
            .unwrap()
            .bypassed
    );
    let after: Value = settings.get(VALIDATION).unwrap().unwrap();
    assert_eq!(after.as_object().unwrap().len(), 2);
    assert_eq!(after["openai:*"], planted);
    assert_eq!(after["openai:*"]["hash"], json!(config_hash(&old)));
    handle
        .set_provider_validation_bypass("openai", "", false)
        .await
        .unwrap();
    let revoked: Value = settings.get(VALIDATION).unwrap().unwrap();
    assert!(revoked.get("openai:*").is_none());
    assert_eq!(revoked["ollama:local"], after["ollama:local"]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn oversized_sibling_numbers_prevent_probes_and_writes_without_rounding_opaque_values() {
    let (_directory, paths, db) = profile();
    ProviderRepo::new(db)
        .upsert_instance(&row("openai", "", config()))
        .unwrap();
    let writer = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let raw = r#"{"sibling":{"opaque":[18446744073709551617]}}"#;
    writer
        .execute(
            "INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,1)",
            [VALIDATION, raw],
        )
        .unwrap();
    let (provider, calls) = client(vec![models("recovered")]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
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
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let stored = || {
        writer
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                [VALIDATION],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
    };
    assert_eq!(stored(), raw);
    let exact = r#"{"sibling":{"opaque":[18446744073709551615]}}"#;
    writer
        .execute(
            "UPDATE settings SET value=?2,updated_at=2 WHERE key=?1",
            [VALIDATION, exact],
        )
        .unwrap();
    assert!(
        handle
            .validate_provider("openai", "", true)
            .await
            .unwrap()
            .validated
    );
    let recovered: Value = serde_json::from_str(&stored()).unwrap();
    assert_eq!(recovered["sibling"]["opaque"][0], u64::MAX);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_validation_storage_is_an_error_and_is_never_replaced() {
    for malformed in [
        json!([]),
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
    let (_directory, paths, db) = profile();
    ProviderRepo::new(db.clone())
        .upsert_instance(&row("openai", "", config()))
        .unwrap();
    let settings = SettingsRepo::new(db);
    settings
        .set(VALIDATION, &json!({"openai:*":{"lastValidated":"9999"}}))
        .unwrap();
    let (provider, _) = client(vec![models("m")]);
    let runtime =
        Runtime::open_with_providers(paths, HashMap::from([("openai".into(), provider)])).unwrap();
    let result = runtime
        .handle()
        .validate_provider("openai", "", true)
        .await
        .unwrap();
    assert!(result.validated && !result.cached);
    let after: Value = settings.get(VALIDATION).unwrap().unwrap();
    assert_eq!(after["openai:*"]["validated"], true);
    assert!(after["openai:*"]["lastValidated"].is_i64());
    runtime.shutdown().await.unwrap();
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
async fn saved_voice_designs_round_trip_and_malformed_rows_stay_untouched() {
    let (_directory, paths, db) = profile();
    let settings = SettingsRepo::new(db);
    settings
        .set(
            "settings/voices",
            &json!({"designs": {}, "unknownRow": {"keep": true}}),
        )
        .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let saved = handle
        .save_voice_design(
            "kokoro-local",
            json!({"id":"warm-1","name":"Warm","designPrompt":"a warm voice","vendor":{"tone":2}}),
        )
        .await
        .unwrap();
    assert_eq!(saved["id"], "warm-1");
    let catalog = handle.provider_voices("kokoro-local").await.unwrap();
    let design = catalog
        .voices
        .iter()
        .find(|voice| voice.id == "warm-1")
        .unwrap();
    assert_eq!(design.name, "Warm");
    // Another provider's list never includes this design.
    let other = handle.provider_voices("ming3-local").await.unwrap();
    assert!(!other.voices.iter().any(|voice| voice.id == "warm-1"));

    // Unknown id and wrong provider both fail closed without writing anything.
    assert!(!handle
        .delete_voice_design("kokoro-local", "absent")
        .await
        .unwrap());
    assert!(!handle
        .delete_voice_design("ming3-local", "warm-1")
        .await
        .unwrap());
    assert_eq!(handle.voice_designs("kokoro-local").await.unwrap().len(), 1);

    // Credential-shaped fields never leave the store or the returned record.
    let masked = handle
        .save_voice_design(
            "kokoro-local",
            json!({"id":"warm-1","name":"Warm","designPrompt":"a warm voice","apiKey":SECRET}),
        )
        .await
        .unwrap();
    assert!(!format!("{masked:?}").contains(SECRET));
    let listed = handle.voice_designs("kokoro-local").await.unwrap();
    assert!(!format!("{listed:?}").contains(SECRET));
    assert!(!format!(
        "{:?}",
        handle.provider_voices("kokoro-local").await.unwrap()
    )
    .contains(SECRET));
    let stored: Value = settings.get("settings/voices").unwrap().unwrap();
    assert_eq!(stored["designs"]["kokoro-local"][0]["vendor"]["tone"], 2);
    assert_eq!(stored["designs"]["kokoro-local"][0]["apiKey"], SECRET);
    assert_eq!(stored["unknownRow"], json!({"keep": true}));

    // A malformed row is never rewritten: the design operation fails closed.
    settings
        .set(
            "settings/voices",
            &json!({"designs": {"kokoro-local": "not a list"}}),
        )
        .unwrap();
    assert!(handle.voice_designs("kokoro-local").await.is_err());
    assert!(handle
        .save_voice_design(
            "kokoro-local",
            json!({"id":"warm-2","name":"W","designPrompt":"p"})
        )
        .await
        .is_err());
    assert!(!handle
        .delete_voice_design("kokoro-local", "warm-2")
        .await
        .unwrap());
    let preserved: Value = settings.get("settings/voices").unwrap().unwrap();
    assert_eq!(
        preserved,
        json!({"designs": {"kokoro-local": "not a list"}})
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn reviewed_engine_actions_reject_replacement_and_deletion_before_native_access() {
    let (_directory, paths, db) = profile();
    let repo = ProviderRepo::new(db);
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let id = "kokoro-local";
    let instance = "reader";
    let revision = || repo.get_instance(id, instance).unwrap().unwrap().updated_at;
    handle.save_provider(edit(id, instance)).await.unwrap();
    let first = revision();
    handle
        .delete_provider_if_current(id, instance, first)
        .await
        .unwrap();
    assert!(matches!(
        handle
            .load_provider_engine_if_current(id, instance, first)
            .await,
        Err(ProviderToolsError::ConfigurationChanged)
    ));
    // Reusing the label, model and key must not transfer authority to the new row.
    handle.save_provider(edit(id, instance)).await.unwrap();
    let current = revision();
    for stale in [
        handle
            .provider_engine_status_if_current(id, instance, first)
            .await,
        handle
            .load_provider_engine_if_current(id, instance, first)
            .await,
        handle
            .dispose_provider_engine_if_current(id, instance, first)
            .await,
    ] {
        assert!(matches!(
            stale,
            Err(ProviderToolsError::ConfigurationChanged)
        ));
    }
    let status = handle
        .provider_engine_status_if_current(id, instance, current)
        .await
        .unwrap();
    assert_eq!(status.instance_id, instance);
    assert_eq!(
        status.state,
        if cfg!(feature = "kokoro") {
            EngineState::Unloaded
        } else {
            EngineState::FeatureDisabled
        }
    );
    let mut disabled = edit(id, instance);
    disabled.enabled = false;
    handle.save_provider(disabled).await.unwrap();
    let disabled = revision();
    assert!(matches!(
        handle
            .load_provider_engine_if_current(id, instance, disabled)
            .await,
        Err(ProviderToolsError::Disabled)
    ));
    assert!(matches!(
        handle
            .dispose_provider_engine_if_current(id, instance, current)
            .await,
        Err(ProviderToolsError::ConfigurationChanged)
    ));
    let release = handle
        .dispose_provider_engine_if_current(id, instance, disabled)
        .await
        .unwrap();
    assert_eq!(release.state, status.state);
    assert!(!release.disposed);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn unavailable_lifecycle_actions_never_report_prepared_or_disposed() {
    let (_directory, paths, _db) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    for id in ["ming3-local", "moss-nano-local", "pocket-tts-local"] {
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
