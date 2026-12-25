// SPDX-License-Identifier: MIT

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anima_core::settings::{
    ChatProviderSettings, ConsciousnessSettings, HearingSettings, SpeechSettings,
};
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::providers::{config_hash, selection, ProviderEdit};
use anima_runtime::{ProfilePaths, Runtime, RuntimeHandle};
use anima_store::{Database, ProviderKind, ProviderRepo, SettingsRepo, StoredProvider};
use anima_types::{ChatSendRequest, ProviderValidationState};
use serde_json::{json, Value};
use tokio::sync::mpsc;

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
        updated_at: 7,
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

#[derive(Debug, PartialEq, Eq)]
struct Invocation {
    provider: String,
    model: String,
}

struct DeterministicProvider {
    id: &'static str,
    calls: mpsc::UnboundedSender<Invocation>,
}

#[async_trait::async_trait]
impl ChatProvider for DeterministicProvider {
    fn id(&self) -> &str {
        self.id
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(vec![ModelInfo {
            id: "discovered-model".into(),
            owned_by: None,
        }])
    }

    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        self.calls
            .send(Invocation {
                provider: self.id.into(),
                model: request.model,
            })
            .expect("the test keeps its invocation receiver alive");
        Ok(Box::pin(futures_util::stream::iter([
            Ok(ChatChunk::text("deterministic answer")),
            Ok(ChatChunk::finish("stop")),
        ])))
    }
}

fn injected() -> (
    HashMap<String, Arc<dyn ChatProvider>>,
    mpsc::UnboundedReceiver<Invocation>,
) {
    let (calls, receiver) = mpsc::unbounded_channel();
    let mut providers: HashMap<String, Arc<dyn ChatProvider>> = HashMap::new();
    for id in ["provider-a", "provider-b"] {
        providers.insert(
            id.into(),
            Arc::new(DeterministicProvider {
                id,
                calls: calls.clone(),
            }),
        );
    }
    (providers, receiver)
}

fn request(session: &str) -> ChatSendRequest {
    ChatSendRequest {
        session_id: session.into(),
        content: "which configured model answers?".into(),
        gen_ui: false,
        persona: None,
        attachments: Vec::new(),
        tools_enabled: false,
        trigger_only: false,
        scene_hint: None,
    }
}

async fn invocation(calls: &mut mpsc::UnboundedReceiver<Invocation>) -> Invocation {
    tokio::time::timeout(Duration::from_secs(3), calls.recv())
        .await
        .expect("the selected deterministic provider must receive the turn")
        .expect("the runtime retains its injected providers")
}

async fn send(handle: &RuntimeHandle, title: &str) -> anima_types::ChatSendReply {
    let session = handle.create_session(title).await.unwrap();
    handle.send(request(&session.id)).await.unwrap()
}

async fn missing_provider(handle: &RuntimeHandle, session: &str) {
    let mut events = handle.subscribe();
    let sent = send(handle, session).await;
    let snapshot = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(snapshot) = handle.turn(&sent.session_id).await.unwrap() {
                assert_eq!(snapshot.message_id, sent.message_id);
                if snapshot.outcome.is_some() {
                    break snapshot;
                }
            }
            events.recv().await.unwrap();
        }
    })
    .await
    .expect("a missing-provider turn must terminate without external work");
    assert_eq!(
        snapshot.outcome,
        Some(anima_runtime::chat::TurnOutcome::MissingProvider)
    );
}

#[tokio::test]
async fn list_projects_public_metadata_and_recursively_removes_credentials() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    let repo = ProviderRepo::new(db);
    let mut pooled = row(
        "system-pool",
        "",
        json!({
            "model": "gpt-pooled",
            "base_url": "https://snake.example.invalid/v1",
            "baseUrl": "https://camel.example.invalid/v1",
            "apiKey": "SYSTEM-SECRET",
            "credentials": {"region": "us-east", "accessToken": "NESTED-SECRET"},
            "extra": [{"authorization": "BEARER-SECRET", "maxTokens": 100}, 9]
        }),
    );
    pooled.is_primary = true;
    repo.upsert_instance(&pooled).unwrap();
    repo.upsert_instance(&row(
        "legacy-camel",
        "work",
        json!({"baseUrl": "https://legacy.example.invalid/v1"}),
    ))
    .unwrap();
    repo.upsert_instance(&row("invalid-config", "", json!("SCALAR-SECRET")))
        .unwrap();
    drop(repo);

    let runtime = Runtime::open(paths).unwrap();
    let listed = runtime.handle().providers().await.unwrap();
    let public = listed.iter().find(|p| p.id == "system-pool").unwrap();
    assert_eq!(public.kind, "open-ai-compatible");
    assert_eq!(public.model, "gpt-pooled");
    assert_eq!(public.base_url, "https://snake.example.invalid/v1");
    assert!(public.enabled && public.is_primary);
    assert_eq!(public.updated_at, 7);
    assert!(public.instance_id.is_none() && public.label.is_none());
    assert_eq!(public.config["extra"][0]["maxTokens"], 100);
    assert_eq!(public.config["extra"][1], 9);
    let legacy = listed.iter().find(|p| p.id == "legacy-camel").unwrap();
    assert_eq!(legacy.instance_id.as_deref(), Some("work"));
    assert_eq!(legacy.base_url, "https://legacy.example.invalid/v1");
    assert_eq!(legacy.model, "");
    let malformed = listed.iter().find(|p| p.id == "invalid-config").unwrap();
    assert_eq!(malformed.model, "");
    assert_eq!(malformed.base_url, "");
    assert_eq!(malformed.config, json!({}));
    let serialized = serde_json::to_string(&listed).unwrap();
    for forbidden in [
        "SYSTEM-SECRET",
        "NESTED-SECRET",
        "BEARER-SECRET",
        "SCALAR-SECRET",
        "apiKey",
        "api_key",
        "accessToken",
        "authorization",
    ] {
        assert!(!serialized.contains(forbidden));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn masked_edits_keep_managed_credentials_and_unmentioned_options() {
    let (_directory, paths) = profile();
    let repo = ProviderRepo::new(database(&paths));
    repo.upsert_instance(&row(
        "managed",
        "",
        json!({
            "model": "old-model", "api_key": "MANAGED-SECRET", "account_id": "acct-1",
            "headers": {"x-region": "eu", "authorization": "BEARER-OLD"},
            "extra_json": {"region": "eu", "client_secret": "EXTRA-SECRET"}
        }),
    ))
    .unwrap();
    drop(repo);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    for key in [None, Some(""), Some("   "), Some("********")] {
        let mut change = edit("managed", "", "new-model");
        change.api_key = key.map(str::to_owned);
        change.base_url = Some("https://new.example.invalid/v1".into());
        handle.save_provider(change).await.unwrap();
        let validation = handle.provider_validation("managed", "").await.unwrap();
        assert!(validation.has_credentials);
        assert!(validation.validation.is_none());
        let public = handle.providers().await.unwrap().remove(0);
        assert_eq!(public.model, "new-model");
        assert_eq!(public.config["headers"], json!({"x-region": "eu"}));
        assert_eq!(public.config["extra_json"], json!({"region": "eu"}));
        let text = serde_json::to_string(&(public, validation)).unwrap();
        for secret in ["MANAGED-SECRET", "BEARER-OLD", "EXTRA-SECRET", "********"] {
            assert!(!text.contains(secret));
        }
    }
    runtime.shutdown().await.unwrap();
    let stored = ProviderRepo::new(database(&paths))
        .get_instance("managed", "")
        .unwrap()
        .unwrap();
    assert_eq!(stored.config["api_key"], "MANAGED-SECRET");
    assert!(stored.config.get("apiKey").is_none());
    assert_eq!(stored.config["model"], "new-model");
    assert_eq!(stored.config["account_id"], "acct-1");
    assert_eq!(stored.config["headers"]["authorization"], "BEARER-OLD");
    assert_eq!(stored.config["extra_json"]["client_secret"], "EXTRA-SECRET");
}

#[tokio::test]
async fn explicit_key_rotation_is_write_only_and_keeps_other_instances_unchanged() {
    let (_directory, paths) = profile();
    let repo = ProviderRepo::new(database(&paths));
    for (instance, key, region) in [
        ("", "KEY-PRIMARY", "eu"),
        ("secondary", "KEY-SECONDARY", "us"),
    ] {
        repo.upsert_instance(&row(
            "cloudflare-workers-ai",
            instance,
            json!({
                "apiKey": key,
                "account_id": format!("acct-{region}"),
                "headers": {"x-region": region, "authorization": "BEARER-OLD"},
                "extra_json": {"region": region}
            }),
        ))
        .unwrap();
    }
    drop(repo);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let mut change = edit("cloudflare-workers-ai", "secondary", "cf-model-v2");
    change.label = "Secondary CF".into();
    change.api_key = Some("ROTATED-KEY".into());
    runtime.handle().save_provider(change).await.unwrap();
    let listed = runtime.handle().providers().await.unwrap();
    let secondary = listed
        .iter()
        .find(|p| p.instance_id.as_deref() == Some("secondary"))
        .unwrap();
    assert_eq!(secondary.label.as_deref(), Some("Secondary CF"));
    assert_eq!(secondary.model, "cf-model-v2");
    assert_eq!(secondary.config["account_id"], "acct-us");
    assert_eq!(secondary.config["extra_json"]["region"], "us");
    let text = serde_json::to_string(&listed).unwrap();
    for forbidden in [
        "KEY-PRIMARY",
        "KEY-SECONDARY",
        "ROTATED-KEY",
        "BEARER-OLD",
        "apiKey",
        "api_key",
    ] {
        assert!(!text.contains(forbidden));
    }
    runtime.shutdown().await.unwrap();
    let repo = ProviderRepo::new(database(&paths));
    let primary = repo
        .get_instance("cloudflare-workers-ai", "")
        .unwrap()
        .unwrap();
    let secondary = repo
        .get_instance("cloudflare-workers-ai", "secondary")
        .unwrap()
        .unwrap();
    assert_eq!(primary.config["apiKey"], "KEY-PRIMARY");
    assert_eq!(primary.config["account_id"], "acct-eu");
    assert_eq!(primary.config["extra_json"]["region"], "eu");
    assert_eq!(secondary.config["apiKey"], "ROTATED-KEY");
    assert!(secondary.config.get("api_key").is_none());
    assert_eq!(secondary.config["model"], "cf-model-v2");
    assert_eq!(secondary.label, "Secondary CF");
    assert_eq!(secondary.config["account_id"], "acct-us");
    assert_eq!(secondary.config["extra_json"]["region"], "us");
    assert_eq!(secondary.config["headers"]["authorization"], "BEARER-OLD");
    assert!(!secondary.config.to_string().contains("KEY-SECONDARY"));
}

#[tokio::test]
async fn creating_a_provider_never_echoes_its_key_but_retains_presence_after_reopen() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let mut change = edit("acme-llm", "work", "gpt-4o-mini");
    change.label = "Work account".into();
    change.base_url = Some("https://acme.example.invalid/v1".into());
    change.api_key = Some("sk-test-write-only-key-123".into());
    runtime.handle().save_provider(change).await.unwrap();
    let public = runtime.handle().providers().await.unwrap().remove(0);
    assert_eq!(public.id, "acme-llm");
    assert_eq!(public.instance_id.as_deref(), Some("work"));
    assert_eq!(public.label.as_deref(), Some("Work account"));
    assert_eq!(public.model, "gpt-4o-mini");
    assert_eq!(public.base_url, "https://acme.example.invalid/v1");
    assert!(public.config.get("api_key").is_none());
    assert!(public.config.get("apiKey").is_none());
    assert!(!serde_json::to_string(&public)
        .unwrap()
        .contains("sk-test-write-only-key-123"));
    let state = runtime
        .handle()
        .provider_validation("acme-llm", "work")
        .await
        .unwrap();
    assert!(state.has_credentials);
    assert!(
        state.validation.is_none(),
        "key presence is not successful validation"
    );
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths.clone()).unwrap();
    assert_eq!(
        reopened
            .handle()
            .provider_validation("acme-llm", "work")
            .await
            .unwrap(),
        state
    );
    let public = reopened.handle().providers().await.unwrap();
    assert!(!serde_json::to_string(&public)
        .unwrap()
        .contains("sk-test-write-only-key-123"));
    reopened.shutdown().await.unwrap();
    let row = ProviderRepo::new(database(&paths))
        .get_instance("acme-llm", "work")
        .unwrap()
        .unwrap();
    assert_eq!(row.config["api_key"], "sk-test-write-only-key-123");
}

#[tokio::test]
async fn primary_changes_and_exact_deletion_never_promote_or_route_to_a_successor() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    for (instance, primary) in [("", false), ("work", true), ("home", false)] {
        let mut change = edit("openai", instance, instance);
        change.primary = primary;
        handle.save_provider(change).await.unwrap();
    }
    let mut home = edit("openai", "openai:openai:home", "home-model");
    home.primary = true;
    handle.save_provider(home).await.unwrap();
    let rows = handle.providers().await.unwrap();
    assert_eq!(rows.iter().filter(|row| row.is_primary).count(), 1);
    assert_eq!(
        rows.iter()
            .find(|row| row.is_primary)
            .unwrap()
            .instance_id
            .as_deref(),
        Some("home")
    );
    handle.select_provider("openai", "").await.unwrap();
    // Legacy profiles can contain a family selection rather than an exact
    // named identity. Deletion must not turn that into the surviving default.
    handle
        .update::<ChatProviderSettings>(|settings| {
            settings.active_provider = "openai".into();
        })
        .await
        .unwrap();
    assert!(handle.delete_provider("openai", "home").await.unwrap());
    assert!(!handle.delete_provider("openai", "home").await.unwrap());
    assert!(!handle.delete_provider("unknown", "work").await.unwrap());
    let rows = handle.providers().await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| !row.is_primary));
    assert!(rows
        .iter()
        .any(|row| row.instance_id.as_deref() == Some("work")));
    assert!(rows.iter().any(|row| row.instance_id.is_none()));
    runtime.shutdown().await.unwrap();
    let core = anima_core::AppCore::new(database(&paths));
    assert!(selection(&core).unwrap().is_none());
}

#[tokio::test]
async fn deleting_the_default_account_keeps_a_legacy_family_on_its_named_primary() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    handle
        .save_provider(edit("provider-a", "", "default"))
        .await
        .unwrap();
    let mut work = edit("provider-a", "work", "work-model");
    work.primary = true;
    handle.save_provider(work).await.unwrap();
    handle
        .update::<ChatProviderSettings>(|settings| settings.active_provider = "provider-a".into())
        .await
        .unwrap();
    assert!(handle.delete_provider("provider-a", "").await.unwrap());
    assert_eq!(
        handle
            .settings::<ChatProviderSettings>()
            .await
            .unwrap()
            .active_provider,
        "provider-a"
    );
    assert_eq!(
        handle
            .settings::<ConsciousnessSettings>()
            .await
            .unwrap()
            .active_provider,
        "provider-a"
    );
    runtime.shutdown().await.unwrap();
    let core = anima_core::AppCore::new(database(&paths));
    let (_, _, model) = selection(&core).unwrap().unwrap();
    assert_eq!(model, "work-model");
}

#[tokio::test]
async fn saved_selection_routes_the_saved_or_explicit_model_to_only_its_injected_provider() {
    let (_directory, paths) = profile();
    let (providers, mut calls) = injected();
    let runtime = Runtime::open_with_providers(paths.clone(), providers).unwrap();
    let handle = runtime.handle();
    handle
        .save_provider(edit("provider-a", "", "model-a"))
        .await
        .unwrap();
    handle
        .save_provider(edit("provider-b", "", "model-b"))
        .await
        .unwrap();
    handle
        .select_provider(" provider-b ", " picked-model ")
        .await
        .unwrap();
    send(&handle, "selected-b").await;
    assert_eq!(
        invocation(&mut calls).await,
        Invocation {
            provider: "provider-b".into(),
            model: "picked-model".into()
        }
    );
    handle.select_provider(" provider-a ", "  ").await.unwrap();
    send(&handle, "selected-a").await;
    assert_eq!(
        invocation(&mut calls).await,
        Invocation {
            provider: "provider-a".into(),
            model: "model-a".into()
        }
    );
    runtime.shutdown().await.unwrap();

    let (providers, mut calls) = injected();
    let reopened = Runtime::open_with_providers(paths, providers).unwrap();
    let saved = reopened
        .handle()
        .settings::<ChatProviderSettings>()
        .await
        .unwrap();
    assert_eq!(saved.active_provider, "provider-a");
    assert_eq!(saved.active_model, "");
    let mirrored = reopened
        .handle()
        .settings::<ConsciousnessSettings>()
        .await
        .unwrap();
    assert_eq!(mirrored.active_provider, saved.active_provider);
    assert_eq!(mirrored.active_model, saved.active_model);
    send(&reopened.handle(), "after-reopen").await;
    assert_eq!(
        invocation(&mut calls).await,
        Invocation {
            provider: "provider-a".into(),
            model: "model-a".into()
        }
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn named_selection_routes_its_own_model_and_deletion_cannot_borrow_a_siblings_client() {
    let (_directory, paths) = profile();
    let (providers, mut calls) = injected();
    let runtime = Runtime::open_with_providers(paths, providers).unwrap();
    let handle = runtime.handle();
    for (instance, model) in [("prod", "production-model"), ("staging", "staging-model")] {
        let mut change = edit("provider-a", instance, model);
        change.api_key = Some(format!("TEST-ONLY-{instance}-SECRET"));
        handle.save_provider(change).await.unwrap();
    }
    handle.select_provider("provider-a:prod", "").await.unwrap();
    send(&handle, "named-prod").await;
    assert_eq!(
        invocation(&mut calls).await,
        Invocation {
            provider: "provider-a".into(),
            model: "production-model".into()
        }
    );
    handle
        .select_provider("provider-a:staging", "")
        .await
        .unwrap();
    send(&handle, "named-staging").await;
    assert_eq!(
        invocation(&mut calls).await,
        Invocation {
            provider: "provider-a".into(),
            model: "staging-model".into()
        }
    );
    assert!(handle
        .delete_provider("provider-a", "staging")
        .await
        .unwrap());
    missing_provider(&handle, "deleted-named-selection").await;
    assert!(calls.try_recv().is_err());
    let remaining = handle.providers().await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].instance_id.as_deref(), Some("prod"));
    assert_eq!(remaining[0].model, "production-model");
    assert!(!serde_json::to_string(&remaining)
        .unwrap()
        .contains("SECRET"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn absent_disabled_and_stale_selections_do_not_use_other_rows_or_injected_clients() {
    let (_directory, paths) = profile();
    let (providers, mut calls) = injected();
    let runtime = Runtime::open_with_providers(paths, providers).unwrap();
    let handle = runtime.handle();
    missing_provider(&handle, "no-configured-provider").await;
    handle
        .save_provider(edit("provider-b", "", "unrelated-model"))
        .await
        .unwrap();
    missing_provider(&handle, "no-selection").await;
    handle
        .select_provider("provider-a", "injected-model")
        .await
        .unwrap();
    send(&handle, "explicit-injection").await;
    assert_eq!(
        invocation(&mut calls).await,
        Invocation {
            provider: "provider-a".into(),
            model: "injected-model".into()
        }
    );
    let mut disabled = edit("provider-a", "", "disabled-model");
    disabled.enabled = false;
    handle.save_provider(disabled).await.unwrap();
    missing_provider(&handle, "disabled-selection").await;
    handle.delete_provider("provider-a", "").await.unwrap();
    missing_provider(&handle, "deleted-selection").await;
    assert!(handle
        .select_provider("deleted-provider", "picked-model")
        .await
        .is_err());
    // A stale selection can already be present on an upgraded profile.
    handle
        .update::<ChatProviderSettings>(|chat| {
            chat.active_provider = "deleted-provider".into();
            chat.active_model = "picked-model".into();
        })
        .await
        .unwrap();
    missing_provider(&handle, "stale-selection").await;
    assert!(calls.try_recv().is_err());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn config_edits_invalidate_only_the_changed_instances_validation_without_disclosing_secrets()
{
    for changed_field in ["model", "base_url", "api_key"] {
        let (_directory, paths) = profile();
        let db = database(&paths);
        let repo = ProviderRepo::new(db.clone());
        let config = json!({"model": "old-model", "base_url": "https://old.example.invalid/v1", "api_key": "OLD-SECRET"});
        for instance in ["prod", "sibling"] {
            repo.upsert_instance(&row("openai", instance, config.clone()))
                .unwrap();
        }
        let state = |instance: &str| ProviderValidationState {
            instance_id: format!("openai:{instance}"),
            validated: true,
            validation_bypassed: false,
            hash: config_hash(&config),
        };
        SettingsRepo::new(db)
            .set(
                "settings/provider-validation",
                &json!({
                    "openai:prod": state("prod"), "openai:sibling": state("sibling")
                }),
            )
            .unwrap();
        drop(repo);
        let runtime = Runtime::open(paths).unwrap();
        let handle = runtime.handle();
        let before = handle.provider_validation("openai", "prod").await.unwrap();
        assert!(before.has_credentials);
        assert!(before.validation.as_ref().unwrap().validated);
        let mut unchanged = edit("openai", "prod", "old-model");
        unchanged.label = "Renamed without changing configuration".into();
        unchanged.api_key = Some("********".into());
        handle.save_provider(unchanged).await.unwrap();
        assert_eq!(
            handle.provider_validation("openai", "prod").await.unwrap(),
            before
        );
        let mut changed = edit("openai", "prod", "old-model");
        match changed_field {
            "model" => changed.model = "new-model".into(),
            "base_url" => changed.base_url = Some("https://new.example.invalid/v1".into()),
            "api_key" => changed.api_key = Some("NEW-SECRET".into()),
            _ => unreachable!(),
        }
        handle.save_provider(changed).await.unwrap();
        let after = handle.provider_validation("openai", "prod").await.unwrap();
        assert!(after.has_credentials);
        assert!(after.validation.is_none());
        assert!(
            handle
                .provider_validation("openai", "sibling")
                .await
                .unwrap()
                .validation
                .unwrap()
                .validated
        );
        let text =
            serde_json::to_string(&(before, after, handle.providers().await.unwrap())).unwrap();
        for forbidden in ["OLD-SECRET", "NEW-SECRET", "api_key", "apiKey"] {
            assert!(!text.contains(forbidden));
        }
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn custom_account_uses_its_discovery_endpoint_for_chat_and_suggestions_after_reopen() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    let (_directory, paths) = profile();
    // External provider fixture only. The runtime has no injected clients.
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    for instance in ["work", "other"] {
        let mut change = edit("acme-llm", instance, "row-default");
        change.base_url = Some(format!("{base}/{instance}/v1"));
        change.api_key = Some(format!("fixture-{instance}"));
        change.primary = instance == "other";
        handle.save_provider(change).await.unwrap();
    }
    let provider = async move {
        for step in 0..3 {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            let endpoint = if step == 0 {
                "GET /work/v1/models "
            } else {
                "POST /work/v1/chat/completions "
            };
            assert!(
                line.starts_with(endpoint),
                "request did not reach the selected account"
            );
            let mut length = 0;
            let mut authorized = false;
            loop {
                line.clear();
                assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let (key, value) = line.split_once(':').unwrap();
                if key.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse::<usize>().unwrap();
                }
                if key.eq_ignore_ascii_case("authorization") {
                    authorized = value.trim() == "Bearer fixture-work";
                }
            }
            assert!(authorized, "request used the wrong account");
            let (content_type, response) = if step == 0 {
                (
                    "application/json",
                    json!({"data":[{"id":"picked"}]}).to_string(),
                )
            } else {
                let mut body = vec![0; length];
                socket.read_exact(&mut body).await.unwrap();
                let input: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(input["model"], "picked");
                let reply = if step == 1 {
                    "response from work"
                } else {
                    r#"{"options":[{"title":"Follow up","message":"What happened next?"}]}"#
                };
                let chunk = json!({"choices":[{"index":0,"delta":{"content":reply},"finish_reason":"stop"}]});
                (
                    "text/event-stream",
                    format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                )
            };
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len());
            socket
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    };
    let user = async move {
        let models = handle.provider_models("acme-llm", "work").await.unwrap();
        handle
            .select_provider("acme-llm:work", &models[0].id)
            .await
            .unwrap();
        runtime.shutdown().await.unwrap();
        drop(runtime);
        let reopened = Runtime::open(paths).unwrap();
        let handle = reopened.handle();
        assert_eq!(
            handle
                .settings::<ChatProviderSettings>()
                .await
                .unwrap()
                .active_provider,
            "acme-llm:work"
        );
        let sent = send(&handle, "custom conversation").await;
        let mut sub = handle.subscribe_turn(&sent.session_id).await.unwrap();
        while sub.snapshot().is_none_or(|turn| turn.outcome.is_none()) {
            sub.changed().await.unwrap();
        }
        assert_eq!(
            sub.snapshot().unwrap().outcome,
            Some(anima_runtime::chat::TurnOutcome::Complete)
        );
        let history = handle.history(&sent.session_id).await.unwrap();
        assert_eq!(history[1].id, sent.message_id);
        assert_eq!(history[1].content, "response from work");
        let choices = handle
            .suggest_replies(&sent.session_id, "Mira", "")
            .await
            .unwrap();
        assert_eq!(choices[0].message, "What happened next?");
        reopened.shutdown().await.unwrap();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(provider, user)
    })
    .await
    .expect("custom endpoint requests did not complete");
}

#[tokio::test]
async fn explicit_switch_clears_only_the_previous_chat_model_override_after_reopen() {
    let (_directory, paths) = profile();
    let (providers, _) = injected();
    let runtime = Runtime::open_with_providers(paths.clone(), providers).unwrap();
    let handle = runtime.handle();
    handle
        .save_provider(edit("provider-a", "work", "default-model"))
        .await
        .unwrap();
    handle
        .select_provider("provider-b", "old-model")
        .await
        .unwrap();
    handle
        .update::<ConsciousnessSettings>(|settings| {
            settings.active_custom_model = "previous-override".into();
        })
        .await
        .unwrap();
    handle
        .update::<HearingSettings>(|settings| {
            settings.active_custom_model = "hearing-override".into();
        })
        .await
        .unwrap();
    handle
        .select_provider("provider-a:work", "chosen-model")
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    let (providers, mut calls) = injected();
    let reopened = Runtime::open_with_providers(paths, providers).unwrap();
    let handle = reopened.handle();
    assert_eq!(
        handle
            .settings::<HearingSettings>()
            .await
            .unwrap()
            .active_custom_model,
        "hearing-override"
    );
    assert!(handle
        .settings::<ConsciousnessSettings>()
        .await
        .unwrap()
        .active_custom_model
        .is_empty());
    send(&handle, "chosen-after-reopen").await;
    assert_eq!(
        invocation(&mut calls).await,
        Invocation {
            provider: "provider-a".into(),
            model: "chosen-model".into()
        }
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn non_chat_disabled_and_missing_accounts_cannot_replace_a_working_selection() {
    let (_directory, paths) = profile();
    let (providers, mut calls) = injected();
    let runtime = Runtime::open_with_providers(paths, providers).unwrap();
    let handle = runtime.handle();
    handle
        .select_provider("provider-b", "chosen-model")
        .await
        .unwrap();
    handle
        .update::<ConsciousnessSettings>(|settings| {
            settings.active_custom_model = "active-override".into()
        })
        .await
        .unwrap();
    let before = handle.settings::<ConsciousnessSettings>().await.unwrap();
    for family in [
        "openai-audio-speech",
        "deepgram-transcription",
        "amazon-bedrock",
        "typesafe-ai",
        "provider-a",
    ] {
        let mut change = edit(family, "work", "wrong-model");
        change.enabled = family != "provider-a";
        change.primary = true;
        handle.save_provider(change).await.unwrap();
        for target in [
            family.to_owned(),
            format!("{family}:work"),
            format!("{family}:missing"),
        ] {
            assert!(handle
                .select_provider(&target, "wrong-model")
                .await
                .is_err());
        }
    }
    assert_eq!(
        handle.settings::<ConsciousnessSettings>().await.unwrap(),
        before
    );
    assert_eq!(
        handle
            .settings::<ChatProviderSettings>()
            .await
            .unwrap()
            .active_provider,
        "provider-b"
    );
    send(&handle, "still-selected").await;
    assert_eq!(
        invocation(&mut calls).await,
        Invocation {
            provider: "provider-b".into(),
            model: "active-override".into()
        }
    );
    handle
        .update::<ChatProviderSettings>(|settings| {
            settings.active_provider = "openai-audio-speech:work".into()
        })
        .await
        .unwrap();
    missing_provider(&handle, "upgraded-non-chat-selection").await;
    assert!(calls.try_recv().is_err());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn rejected_audio_selection_pin_rolls_back_the_provider_deletion() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    let mut primary = row("openai-audio-speech", "work", json!({"model": "chosen"}));
    primary.is_primary = true;
    ProviderRepo::new(db.clone())
        .upsert_instance(&primary)
        .unwrap();
    db.with_connection(|connection| {
        connection.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES ('settings/speech', ?1, ?2)",
            rusqlite::params![
                r#"{"activeProvider":"openai-audio-speech","voice":"alloy"}"#,
                i64::MAX
            ],
        )?;
        Ok(())
    })
    .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    assert!(handle
        .delete_provider("openai-audio-speech", "work")
        .await
        .is_err());
    assert!(
        handle
            .provider_account("openai-audio-speech", "work")
            .await
            .unwrap()
            .unwrap()
            .primary
    );
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert_eq!(speech.active_provider, "openai-audio-speech");
    assert_eq!(speech.voice, "alloy");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn deleting_audio_primaries_pins_legacy_selections_without_touching_unrelated_settings() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    for family in ["openai-audio-speech", "deepgram-transcription"] {
        handle
            .save_provider(edit(family, "", "unrelated-default"))
            .await
            .unwrap();
        let mut primary = edit(family, "work", "selected-account");
        primary.primary = true;
        handle.save_provider(primary).await.unwrap();
    }
    handle
        .update::<SpeechSettings>(|settings| {
            settings.active_provider = "openai-audio-speech".into();
            settings.voice = "alloy".into();
        })
        .await
        .unwrap();
    handle
        .update::<HearingSettings>(|settings| {
            settings.active_provider = "deepgram-transcription".into();
            settings.active_custom_model = "voice-model".into();
        })
        .await
        .unwrap();
    assert!(handle
        .delete_provider("openai-audio-speech", "work")
        .await
        .unwrap());
    assert_eq!(
        handle
            .settings::<HearingSettings>()
            .await
            .unwrap()
            .active_provider,
        "deepgram-transcription"
    );
    assert!(handle
        .delete_provider("deepgram-transcription", "work")
        .await
        .unwrap());
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert_eq!(speech.active_provider, "openai-audio-speech:work");
    assert_eq!(speech.voice, "alloy");
    let hearing = handle.settings::<HearingSettings>().await.unwrap();
    assert_eq!(hearing.active_provider, "deepgram-transcription:work");
    assert_eq!(hearing.active_custom_model, "voice-model");
    assert!(handle
        .saved_settings::<ChatProviderSettings>()
        .await
        .unwrap()
        .is_none());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn custom_consciousness_model_overrides_the_selection_without_changing_its_provider() {
    let (_directory, paths) = profile();
    let (providers, mut calls) = injected();
    let runtime = Runtime::open_with_providers(paths, providers).unwrap();
    let handle = runtime.handle();
    handle
        .select_provider("provider-b", "catalog-model")
        .await
        .unwrap();
    handle
        .update::<ConsciousnessSettings>(|settings| {
            settings.active_custom_model = "  private-custom-model  ".into();
        })
        .await
        .unwrap();
    send(&handle, "custom-model").await;
    assert_eq!(
        invocation(&mut calls).await,
        Invocation {
            provider: "provider-b".into(),
            model: "private-custom-model".into()
        }
    );
    runtime.shutdown().await.unwrap();
}
