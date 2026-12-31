// SPDX-License-Identifier: MIT

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anima_core::settings::{
    ChatProviderSettings, ConsciousnessSettings, HearingSettings, SettingsSection, SpeechSettings,
    VisionSettings,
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
async fn credential_echoes_cannot_enter_editable_fields_or_scheme_less_endpoint_projections() {
    let (_directory, paths) = profile();
    let repo = ProviderRepo::new(database(&paths));
    let secret = "account-canary-never-redisplay";
    let endpoint = "//person:private-password@example.invalid/v1?api_key=private-query#fragment";
    repo.upsert_instance(&row(
        "openai",
        "",
        json!({
            "api_key": secret, "model": "original", "base_url": endpoint,
            "options": [{"hint":format!("mirror {secret}"), "region":"eu"}]
        }),
    ))
    .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let public = handle.providers().await.unwrap().remove(0);
    let text = serde_json::to_string(&public).unwrap();
    for private in [
        secret,
        "private-password",
        "private-query",
        "person:",
        "#fragment",
    ] {
        assert!(!text.contains(private));
    }
    assert_eq!(public.base_url, "//example.invalid/v1");
    assert_eq!(public.config["options"][0]["region"], "eu");
    for (model, label) in [(secret, "label"), ("original", secret)] {
        let mut echo = edit("openai", "", model);
        echo.label = label.into();
        assert!(handle
            .save_provider_if_current(echo, Some(public.updated_at))
            .await
            .is_err());
    }
    let mut change = edit("openai", "", &public.model);
    change.label = "New label".into();
    handle
        .save_provider_if_current(change, Some(public.updated_at))
        .await
        .unwrap();
    let after = handle.providers().await.unwrap().remove(0);
    assert_eq!(after.label.as_deref(), Some("New label"));
    assert!(!serde_json::to_string(&after).unwrap().contains(secret));
    runtime.shutdown().await.unwrap();
    let saved = repo.get_instance("openai", "").unwrap().unwrap();
    assert_eq!(saved.config["base_url"], endpoint);
    assert_eq!(saved.config["api_key"], secret);
    assert_eq!(
        saved.config["options"][0]["hint"],
        format!("mirror {secret}")
    );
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
async fn typed_accounts_reopen_without_disclosing_keys_and_delete_only_the_addressed_instance() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert!(handle.providers().await.unwrap().is_empty());
    let mut primary = edit("openai", "", "gpt-4o-int111");
    primary.primary = true;
    primary.base_url = Some("http://127.0.0.1:1/v1".into());
    primary.api_key = Some("primary-fixture-secret".into());
    handle
        .save_provider_if_current(primary, None)
        .await
        .unwrap();
    let first = handle.providers().await.unwrap();
    let [account] = first.as_slice() else {
        panic!("expected just the default account")
    };
    assert_eq!(account.id, "openai");
    assert!(account.enabled && account.is_primary && account.instance_id.is_none());
    assert_eq!(account.model, "gpt-4o-int111");
    assert_eq!(account.base_url, "http://127.0.0.1:1/v1");
    assert_eq!(account.config["model"], "gpt-4o-int111");
    assert!(!serde_json::to_string(account)
        .unwrap()
        .contains("primary-fixture-secret"));
    let mut secondary = edit("openai-compatible", "secondary", "secondary-model");
    secondary.label = "Secondary".into();
    secondary.api_key = Some("secondary-fixture-secret".into());
    handle.save_provider(secondary).await.unwrap();
    runtime.shutdown().await.unwrap();

    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let listed = handle.providers().await.unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed
        .iter()
        .any(|row| row.id == "openai" && row.is_primary));
    assert!(listed.iter().any(
        |row| row.id == "openai-compatible" && row.instance_id.as_deref() == Some("secondary")
    ));
    let details = handle
        .provider_account("openai-compatible", "secondary")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(details.id, "openai-compatible");
    assert_eq!(details.instance_id, "secondary");
    assert_eq!(details.label, "Secondary");
    assert_eq!(details.model.as_deref(), Some("secondary-model"));
    let text = serde_json::to_string(&(listed, details)).unwrap();
    for key in ["primary-fixture-secret", "secondary-fixture-secret"] {
        assert!(!text.contains(key));
    }
    assert!(handle
        .delete_provider("openai-compatible", "secondary")
        .await
        .unwrap());
    let remaining = handle.providers().await.unwrap();
    assert_eq!(
        remaining
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["openai"]
    );
    assert!(!serde_json::to_string(&remaining)
        .unwrap()
        .contains("fixture-secret"));
    assert!(handle.delete_provider("openai", "").await.unwrap());
    assert!(!handle.delete_provider("openai", "").await.unwrap());
    assert!(handle.providers().await.unwrap().is_empty());
    assert!(
        !handle
            .provider_validation("openai", "")
            .await
            .unwrap()
            .has_credentials
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn retired_primary_is_not_replaced_by_the_visible_default_after_an_edit_or_reopen() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    let repo = ProviderRepo::new(db.clone());
    let mut retired = row(
        "openai",
        "work",
        json!({"model":"retired", "api_key":"private-primary"}),
    );
    retired.kind = ProviderKind::GoogleGemini;
    retired.is_primary = true;
    repo.upsert_instance(&retired).unwrap();
    repo.upsert_instance(&row("openai", "", json!({"model":"personal"})))
        .unwrap();
    let saved = json!({"activeProvider":"openai", "activeModel":"selected-model"});
    let settings = SettingsRepo::new(db);
    for key in [ChatProviderSettings::KEY, ConsciousnessSettings::KEY] {
        settings.set(key, &saved).unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let listing = handle.provider_listing().await.unwrap();
    assert!(listing.blocked_families.contains("openai"));
    assert_eq!(listing.accounts.len(), 1);
    let visible = &listing.accounts[0];
    assert!(visible.instance_id.is_none() && !visible.is_primary);
    assert!(anima_runtime::provider_tools::chat_eligible(visible));
    assert!(handle
        .provider_account("openai", "work")
        .await
        .unwrap()
        .is_none());
    assert!(handle.provider_capabilities("openai").await.is_err());
    assert!(handle.provider_capabilities("openai:*").await.unwrap().chat);
    assert!(handle.select_provider("openai", "wrong").await.is_err());
    assert!(handle
        .select_provider("openai:work", "wrong")
        .await
        .is_err());
    let mut replacement = edit("openai", "work", "changed");
    replacement.api_key = Some("replacement-key".into());
    assert!(handle
        .save_provider_if_current(replacement, Some(retired.updated_at))
        .await
        .is_err());
    assert!(handle.delete_provider("openai", "work").await.is_err());
    let mut promotion = edit("openai", "", "changed");
    promotion.primary = true;
    assert!(handle.save_provider(promotion).await.is_err());
    handle
        .save_provider(edit("openai", "", "updated-default"))
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    for key in [ChatProviderSettings::KEY, ConsciousnessSettings::KEY] {
        assert_eq!(settings.get::<Value>(key).unwrap().as_ref(), Some(&saved));
    }
    assert!(repo.get_instance("openai", "work").unwrap().as_ref() == Some(&retired));
    assert!(selection(&anima_core::AppCore::new(database(&paths)))
        .unwrap()
        .is_none());
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert!(handle.prepare_chat_connection("openai").await.is_err());
    handle
        .select_provider("openai:*", "updated-default")
        .await
        .unwrap();
    assert_eq!(
        handle
            .settings::<ChatProviderSettings>()
            .await
            .unwrap()
            .active_provider,
        "openai:*"
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn named_primary_resolves_to_its_composite_but_empty_lookup_stays_on_the_default() {
    let (_directory, paths) = profile();
    let repo = ProviderRepo::new(database(&paths));
    let mut work = row("openai", "work", json!({"model":"work-model"}));
    work.is_primary = true;
    repo.upsert_instance(&work).unwrap();
    repo.upsert_instance(&row("openai", "", json!({"model":"personal-model"})))
        .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let primary = handle
        .provider_account("openai", "work")
        .await
        .unwrap()
        .unwrap();
    assert!(primary.primary);
    assert_eq!(primary.instance_id, "work");
    handle.select_provider("openai", "").await.unwrap();
    assert_eq!(
        handle
            .settings::<ChatProviderSettings>()
            .await
            .unwrap()
            .active_provider,
        "openai:work"
    );
    let default = handle
        .provider_account("openai", "")
        .await
        .unwrap()
        .unwrap();
    assert!(default.instance_id.is_empty() && !default.primary);
    assert_eq!(default.model.as_deref(), Some("personal-model"));
    assert_eq!(
        handle.provider_account("openai", "*").await.unwrap(),
        Some(default)
    );
    handle
        .select_provider_if_current("openai:*", "", 7)
        .await
        .unwrap();
    assert_eq!(
        handle
            .settings::<ConsciousnessSettings>()
            .await
            .unwrap()
            .active_provider,
        "openai:*"
    );
    assert!(handle
        .delete_provider_if_current("openai", "", 7)
        .await
        .unwrap());
    assert!(handle
        .provider_account("openai", "")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        handle.provider_account("openai", "work").await.unwrap(),
        Some(primary)
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn opaque_primary_flags_cannot_overrule_the_saved_default_or_its_bare_selection() {
    let (_directory, paths) = profile();
    let repo = ProviderRepo::new(database(&paths));
    let mut default = row("openai", "", json!({"isPrimary":false,"model":"personal"}));
    default.is_primary = true;
    repo.upsert_instance(&default).unwrap();
    repo.upsert_instance(&row(
        "openai",
        "work",
        json!({"isPrimary":true,"model":"office"}),
    ))
    .unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let account = handle
        .provider_account("openai", "")
        .await
        .unwrap()
        .unwrap();
    assert!(account.primary && account.instance_id.is_empty());
    assert!(
        !handle
            .provider_account("openai", "work")
            .await
            .unwrap()
            .unwrap()
            .primary
    );
    handle.select_provider("openai", "").await.unwrap();
    assert_eq!(
        handle
            .settings::<ChatProviderSettings>()
            .await
            .unwrap()
            .active_provider,
        "openai"
    );
    runtime.shutdown().await.unwrap();
    let core = anima_core::AppCore::new(database(&paths));
    assert_eq!(selection(&core).unwrap().unwrap().2, "personal");
}

#[tokio::test]
async fn malformed_account_stamp_cannot_become_an_editable_zero_revision() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    db.with_connection(|conn| {
        conn.execute("INSERT INTO providers (id, kind, config, enabled, updated_at, instance_id, label, is_primary)
                      VALUES ('openai', 'open-ai-compatible', '{}', 0, 'now', '', '', 0)", [])?;
        Ok(())
    }).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    assert!(handle.providers().await.is_err());
    assert!(handle.provider_account("openai", "").await.is_err());
    assert!(handle
        .save_provider_if_current(edit("openai", "", "replacement"), Some(0))
        .await
        .is_err());
    runtime.shutdown().await.unwrap();
    db.with_connection(|conn| {
        let unchanged: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM providers WHERE id='openai'
            AND updated_at='now' AND enabled=0 AND config='{}' AND instance_id='' AND label='' AND is_primary=0)",
            [], |row| row.get(0))?;
        assert!(unchanged);
        Ok(())
    }).unwrap();
}

#[tokio::test]
async fn stale_actions_cannot_replace_demoted_deleted_or_recreated_accounts() {
    let (_directory, paths) = profile();
    let mut old = row("openai", "", json!({"model":"original"}));
    old.is_primary = true;
    // Force the wall clock below the observed revision without a timing race.
    old.updated_at = 8_000_000_000_000;
    ProviderRepo::new(database(&paths))
        .upsert_instance(&old)
        .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    assert!(handle
        .save_provider_if_current(edit("openai", "*", "collision"), None)
        .await
        .is_err());
    let mut work = edit("openai", "work", "work-model");
    work.primary = true;
    handle.save_provider_if_current(work, None).await.unwrap();
    let accounts = handle.providers().await.unwrap();
    let demoted = accounts
        .iter()
        .find(|row| row.instance_id.is_none())
        .unwrap();
    assert!(!demoted.is_primary);
    assert_eq!(demoted.model, "original");
    assert!(demoted.updated_at > old.updated_at);
    assert!(handle
        .delete_provider_if_current("openai", "", old.updated_at)
        .await
        .is_err());
    handle
        .select_provider("openai:work", "chosen")
        .await
        .unwrap();
    let revision = demoted.updated_at;
    // Both accounts have the same revision after promotion. A reviewed
    // suffix must never be normalized into a different stored identity.
    for malformed in ["openai:work", " work", "*"] {
        assert!(handle
            .delete_provider_if_current("openai", malformed, revision)
            .await
            .is_err());
    }
    assert!(handle
        .delete_provider_if_current("openai", "", revision)
        .await
        .unwrap());
    assert!(handle
        .save_provider_if_current(edit("openai", "", "resurrect"), Some(revision))
        .await
        .is_err());
    let mut replacement = edit("openai", "", "replacement");
    replacement.api_key = Some("replacement-fixture-key".into());
    handle
        .save_provider_if_current(replacement, None)
        .await
        .unwrap();
    let current = handle
        .providers()
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.instance_id.is_none())
        .unwrap();
    assert!(current.updated_at > revision);
    assert!(handle
        .provider_validation_if_current("openai", "*", revision)
        .await
        .is_err());
    assert!(handle
        .select_provider_if_current("openai:*", "wrong", revision)
        .await
        .is_err());
    assert!(handle
        .delete_provider_if_current("openai", "", revision)
        .await
        .is_err());
    assert!(handle
        .save_provider_if_current(edit("openai", "", "overwrite"), Some(revision))
        .await
        .is_err());
    assert!(
        handle
            .provider_validation_if_current("openai", "", current.updated_at)
            .await
            .unwrap()
            .has_credentials
    );
    assert_eq!(
        handle
            .provider_account("openai", "")
            .await
            .unwrap()
            .unwrap()
            .model
            .as_deref(),
        Some("replacement")
    );
    let selected = handle.settings::<ChatProviderSettings>().await.unwrap();
    assert_eq!(
        (
            selected.active_provider.as_str(),
            selected.active_model.as_str()
        ),
        ("openai:work", "chosen")
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn rejected_primary_demotion_rolls_back_the_entire_replacement() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    let repo = ProviderRepo::new(db.clone());
    let mut original = row("openai", "", json!({"model":"original"}));
    original.is_primary = true;
    let sibling = row(
        "openai",
        "work",
        json!({"model":"unchanged","api_key":"original-fixture-key"}),
    );
    repo.upsert_instance(&original).unwrap();
    repo.upsert_instance(&sibling).unwrap();
    db.with_connection(|conn| {
        conn.execute_batch(
            "CREATE TRIGGER keep_primary BEFORE UPDATE OF is_primary ON providers
            WHEN old.is_primary = 1 AND new.is_primary = 0
            BEGIN SELECT raise(ABORT, 'demotion blocked'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let mut change = edit("openai", "work", "changed");
    change.primary = true;
    change.api_key = Some("rotated-fixture-key".into());
    assert!(runtime
        .handle()
        .save_provider_if_current(change, Some(7))
        .await
        .is_err());
    runtime.shutdown().await.unwrap();
    assert_eq!(repo.get_instance("openai", "").unwrap(), Some(original));
    assert_eq!(repo.get_instance("openai", "work").unwrap(), Some(sibling));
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
async fn exact_default_and_named_clients_win_and_unregistered_siblings_cannot_borrow_them() {
    let (_directory, paths) = profile();
    let (calls, mut receiver) = mpsc::unbounded_channel();
    let mut clients: HashMap<String, Arc<dyn ChatProvider>> = HashMap::new();
    for id in ["openai", "openai:*", "openai:work"] {
        clients.insert(
            id.into(),
            Arc::new(DeterministicProvider {
                id,
                calls: calls.clone(),
            }),
        );
    }
    let runtime = Runtime::open_with_providers(paths, clients).unwrap();
    let handle = runtime.handle();
    for instance in ["", "work", "unregistered"] {
        handle
            .save_provider(edit("openai", instance, "row-model"))
            .await
            .unwrap();
    }
    for malformed in ["openai:", "openai:openai:work", "openai: work"] {
        assert!(handle
            .select_provider(malformed, "bad-model")
            .await
            .is_err());
        handle
            .update::<ChatProviderSettings>(move |settings| {
                settings.active_provider = malformed.into();
                settings.active_model = "bad-model".into();
            })
            .await
            .unwrap();
        missing_provider(&handle, malformed).await;
        assert!(receiver.try_recv().is_err());
    }
    for selected in ["openai:work", "openai:*"] {
        handle
            .select_provider(selected, "chosen-model")
            .await
            .unwrap();
        send(&handle, selected).await;
        let call = invocation(&mut receiver).await;
        assert_eq!(call.provider, selected);
        assert_eq!(call.model, "chosen-model");
    }
    assert!(handle
        .select_provider("openai:unregistered", "")
        .await
        .is_err());
    assert!(handle.delete_provider("openai", "*").await.unwrap());
    missing_provider(&handle, "removed-default").await;
    assert!(receiver.try_recv().is_err());
    handle.select_provider("openai:work", "").await.unwrap();
    send(&handle, "retained-named").await;
    assert_eq!(invocation(&mut receiver).await.provider, "openai:work");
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
async fn matching_cached_success_cannot_authorize_an_account_missing_its_key() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    let config = json!({"model":"saved"});
    let repo = ProviderRepo::new(db.clone());
    let mut states = serde_json::Map::new();
    for (instance, validated) in [("claimed", true), ("skipped", false)] {
        repo.upsert_instance(&row("openai", instance, config.clone()))
            .unwrap();
        let key = format!("openai:{instance}");
        let state = ProviderValidationState {
            instance_id: key.clone(),
            validated,
            validation_bypassed: !validated,
            hash: config_hash(&config),
        };
        states.insert(key, serde_json::to_value(state).unwrap());
    }
    SettingsRepo::new(db)
        .set("settings/provider-validation", &Value::Object(states))
        .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    for instance in ["claimed", "skipped"] {
        let status = runtime
            .handle()
            .provider_validation("openai", instance)
            .await
            .unwrap();
        assert!(!status.has_credentials);
        assert!(status.validation.is_none());
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn contradictory_validation_flags_do_not_claim_a_successful_probe() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    let config = json!({"api_key":"validation-fixture-secret","model":"saved"});
    ProviderRepo::new(db.clone())
        .upsert_instance(&row("openai", "work", config.clone()))
        .unwrap();
    let record = ProviderValidationState {
        instance_id: "openai:work".into(),
        validated: true,
        validation_bypassed: true,
        hash: config_hash(&config),
    };
    SettingsRepo::new(db)
        .set(
            "settings/provider-validation",
            &json!({"openai:work":record}),
        )
        .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let status = runtime
        .handle()
        .provider_validation_if_current("openai", "work", 7)
        .await
        .unwrap();
    assert!(status.has_credentials);
    assert!(status.validation.is_none());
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
async fn model_and_disabled_account_edits_keep_the_original_request_credential() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    let (_directory, paths) = profile();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let mut initial = edit("openai", "", "gpt-4o-int111");
    initial.base_url = Some(endpoint.clone());
    initial.api_key = Some("original-request-fixture-key".into());
    handle.save_provider(initial).await.unwrap();

    let provider = async {
        for _ in 0..2 {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("GET /v1/models "));
            let mut authorized = false;
            loop {
                line.clear();
                assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let (header, value) = line.split_once(':').unwrap();
                if header.eq_ignore_ascii_case("authorization") {
                    authorized = value.trim() == "Bearer original-request-fixture-key";
                }
            }
            assert!(
                authorized,
                "the original credential must still authorize discovery"
            );
            let body = r#"{"data":[{"id":"permitted-model"}]}"#;
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            socket
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    };
    let user = async {
        handle
            .save_provider(edit("openai", "", "gpt-4o-int111-v2"))
            .await
            .unwrap();
        let saved = handle.providers().await.unwrap().remove(0);
        assert_eq!(saved.model, "gpt-4o-int111-v2");
        assert_eq!(saved.base_url, endpoint);
        assert_eq!(saved.kind, "open-ai-compatible");
        assert!(saved.enabled);
        assert!(!serde_json::to_string(&saved)
            .unwrap()
            .contains("original-request-fixture-key"));
        assert_eq!(
            handle.provider_models("openai", "").await.unwrap()[0].id,
            "permitted-model"
        );
        let mut disable = edit("openai", "", &saved.model);
        disable.api_key = Some("********".into());
        disable.enabled = false;
        handle
            .save_provider_if_current(disable, Some(saved.updated_at))
            .await
            .unwrap();
        let disabled = handle.providers().await.unwrap().remove(0);
        assert!(!disabled.enabled);
        assert_eq!(disabled.model, "gpt-4o-int111-v2");
        assert_eq!(disabled.base_url, endpoint);
        assert!(!serde_json::to_string(&disabled)
            .unwrap()
            .contains("original-request-fixture-key"));
        assert!(handle.provider_models("openai", "").await.is_err());
        handle
            .save_provider_if_current(
                edit("openai", "", &disabled.model),
                Some(disabled.updated_at),
            )
            .await
            .unwrap();
        assert_eq!(
            handle.provider_models("openai", "").await.unwrap()[0].id,
            "permitted-model"
        );
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(provider, user)
    })
    .await
    .expect("both authenticated discovery requests must complete");
    runtime.shutdown().await.unwrap();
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
        let revision = handle.history_revision(&sent.session_id).unwrap();
        let choices = handle
            .suggest_replies(&sent.session_id, "", revision, "Mira", "")
            .await
            .unwrap()
            .expect("the completed conversation is still current");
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
        "openai-audio-transcription",
        "laya-local",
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

fn seed_section(db: &Database, key: &str, json: &str) {
    db.with_connection(|conn| {
        conn.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, 7)",
            rusqlite::params![key, json],
        )?;
        Ok(())
    })
    .unwrap();
}

fn raw_section(db: &Database, key: &str) -> (String, i64) {
    db.with_connection(|conn| {
        Ok(conn.query_row(
            "SELECT value, updated_at FROM settings WHERE key = ?1",
            [key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    })
    .unwrap()
}

#[tokio::test]
async fn deleting_a_primary_pins_vision_and_only_the_matching_chat_mirror() {
    for (matching, divergent) in [
        (ChatProviderSettings::KEY, ConsciousnessSettings::KEY),
        (ConsciousnessSettings::KEY, ChatProviderSettings::KEY),
    ] {
        let (_directory, paths) = profile();
        let db = database(&paths);
        let repo = ProviderRepo::new(db.clone());
        let mut owner = row("openai", "work", json!({"model":"private"}));
        owner.is_primary = true;
        repo.upsert_instance(&owner).unwrap();
        let sibling = row("openai", "", json!({"model":"unselected"}));
        repo.upsert_instance(&sibling).unwrap();
        repo.upsert_instance(&row("groq", "", json!({"model":"other"})))
            .unwrap();
        let unrelated =
            r#"{"activeProvider":"groq","activeModel":"other","opaque":[18446744073709551617]}"#;
        seed_section(&db, divergent, unrelated);
        seed_section(
            &db,
            matching,
            r#"{"activeProvider":"openai","activeModel":"private","opaque":{"id":18446744073709551615}}"#,
        );
        seed_section(
            &db,
            VisionSettings::KEY,
            r#"{"activeProvider":" openai ","activeModel":"vision","activeAdvanced":{"temperature":0.25,"id":18446744073709551615}}"#,
        );
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        assert!(handle
            .delete_provider_if_current("openai", "work", owner.updated_at)
            .await
            .unwrap());
        runtime.shutdown().await.unwrap();

        assert_eq!(raw_section(&db, divergent), (unrelated.to_owned(), 7));
        let settings = SettingsRepo::new(database(&paths));
        let pinned = settings.get::<Value>(matching).unwrap().unwrap();
        assert_eq!(pinned["activeProvider"], "openai:work");
        assert_eq!(pinned["activeModel"], "private");
        assert_eq!(pinned["opaque"]["id"], u64::MAX);
        let vision = settings.get::<Value>(VisionSettings::KEY).unwrap().unwrap();
        assert_eq!(vision["activeProvider"], "openai:work");
        assert_eq!(vision["activeModel"], "vision");
        assert_eq!(
            vision["activeAdvanced"],
            json!({"temperature":0.25, "id":u64::MAX})
        );
        assert_eq!(repo.get_instance("openai", "").unwrap(), Some(sibling));
        assert!(repo.get_instance("openai", "work").unwrap().is_none());
        let choice = selection(&anima_core::AppCore::new(database(&paths))).unwrap();
        if matching == ChatProviderSettings::KEY {
            assert!(choice.is_none());
        } else {
            assert_eq!(choice.unwrap().0, "groq");
        }
    }
}

#[tokio::test]
async fn lossy_vision_pin_preserves_the_provider_and_both_selector_rows() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    let repo = ProviderRepo::new(db.clone());
    let mut primary = row("openai", "work", json!({"model":"chosen"}));
    primary.is_primary = true;
    repo.upsert_instance(&primary).unwrap();
    repo.upsert_instance(&row("openai", "", json!({"model":"other"})))
        .unwrap();
    let sections = [
        (
            ChatProviderSettings::KEY,
            r#"{"activeProvider":"openai","activeModel":"chosen"}"#,
        ),
        (
            ConsciousnessSettings::KEY,
            r#"{"activeProvider":"openai","activeCustomModel":"override"}"#,
        ),
        (
            VisionSettings::KEY,
            r#"{"activeProvider":"openai","activeAdvanced":{"id":18446744073709551617}}"#,
        ),
    ];
    for (key, raw) in sections {
        seed_section(&db, key, raw);
    }
    let runtime = Runtime::open(paths).unwrap();
    assert!(runtime
        .handle()
        .delete_provider_if_current("openai", "work", primary.updated_at)
        .await
        .is_err());
    runtime.shutdown().await.unwrap();
    assert_eq!(repo.get_instance("openai", "work").unwrap(), Some(primary));
    for (key, original) in sections {
        assert_eq!(raw_section(&db, key), (original.to_owned(), 7));
    }
}

#[tokio::test]
async fn either_lossy_selection_mirror_blocks_both_selection_and_account_deletion() {
    for unsafe_key in [ChatProviderSettings::KEY, ConsciousnessSettings::KEY] {
        let (_directory, paths) = profile();
        let db = database(&paths);
        let repo = ProviderRepo::new(db.clone());
        let old = row("openai", "", json!({"model":"old-model"}));
        repo.upsert_instance(&old).unwrap();
        let mirrors = [ChatProviderSettings::KEY, ConsciousnessSettings::KEY].map(|key| {
            let id = if key == unsafe_key {
                "18446744073709551617"
            } else {
                "18446744073709551615"
            };
            let raw = format!(
                r#"{{"activeProvider":"openai","activeModel":"before","opaque":[{{"id":{id}}}]}}"#
            );
            seed_section(&db, key, &raw);
            (key, raw)
        });
        let runtime = Runtime::open(paths).unwrap();
        let handle = runtime.handle();
        assert!(handle
            .select_provider("openai:*", "replacement")
            .await
            .is_err());
        assert!(handle.delete_provider("openai", "").await.is_err());
        runtime.shutdown().await.unwrap();
        assert_eq!(repo.get_instance("openai", "").unwrap(), Some(old));
        for (key, original) in mirrors {
            assert_eq!(raw_section(&db, key), (original, 7));
        }
    }
}

#[tokio::test]
async fn exact_large_extensions_survive_account_edits_selection_and_deletion_pins() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    let repo = ProviderRepo::new(db.clone());
    let ext = json!([{"id":u64::MAX,"weight":0.375}]);
    repo.upsert_instance(&row("openai", "", json!({"opaque":ext,"model":"before"})))
        .unwrap();
    for key in [ChatProviderSettings::KEY, ConsciousnessSettings::KEY] {
        seed_section(
            &db,
            key,
            r#"{"opaque":[{"id":18446744073709551615,"weight":0.375}]}"#,
        );
    }
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    handle
        .save_provider_if_current(edit("openai", "", "after"), Some(7))
        .await
        .unwrap();
    let saved = repo.get_instance("openai", "").unwrap().unwrap();
    assert_eq!(saved.config["opaque"], ext);
    assert_eq!(saved.config["model"], "after");
    handle.select_provider("openai", "chosen").await.unwrap();
    let settings = SettingsRepo::new(db);
    for expected in ["openai", "openai:*"] {
        if expected == "openai:*" {
            assert!(handle.delete_provider("openai", "").await.unwrap());
        }
        for key in [ChatProviderSettings::KEY, ConsciousnessSettings::KEY] {
            let section = settings.get::<Value>(key).unwrap().unwrap();
            assert_eq!(section["activeProvider"], expected);
            assert_eq!(section["activeModel"], "chosen");
            assert_eq!(section["opaque"], ext);
        }
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn opaque_account_ids_block_credential_rotation_without_touching_private_bytes() {
    let (_directory, paths) = profile();
    let db = database(&paths);
    let raw = r#"{"api_key":"fixture-original","model":"old-model","opaque":[{"id":18446744073709551617}]}"#;
    db.with_connection(|conn| {
        conn.execute("INSERT INTO providers (id, kind, config, enabled, updated_at, instance_id, label, is_primary)
                      VALUES ('openai', 'open-ai-compatible', ?1, 1, 7, 'work', 'Original', 0)", [raw])?;
        Ok(())
    }).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let mut change = edit("openai", "work", "new-model");
    change.api_key = Some("fixture-replacement".into());
    change.primary = true;
    assert!(handle
        .save_provider_if_current(change, Some(7))
        .await
        .is_err());
    let saved = handle
        .provider_account("openai", "work")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.label, "Original");
    assert!(!saved.primary);
    runtime.shutdown().await.unwrap();
    let persisted: (String, i64) = db
        .with_connection(|conn| {
            Ok(conn.query_row(
                "SELECT config, updated_at FROM providers WHERE id='openai' AND instance_id='work'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .unwrap();
    assert_eq!(persisted, (raw.to_owned(), 7));
}

#[tokio::test]
async fn lossy_audio_pins_block_deletion_for_direct_virtual_and_implicit_selections() {
    for (family, key, fields) in [
        (
            "openai-audio-speech",
            SpeechSettings::KEY,
            r#""activeProvider":"openai-audio-speech""#,
        ),
        (
            "openai-audio-speech",
            SpeechSettings::KEY,
            r#""activeProvider":"virtual","voiceProfiles":[{"baseProvider":"openai-audio-speech"}]"#,
        ),
        (
            "openai-audio-transcription",
            HearingSettings::KEY,
            r#""activeProvider":"openai-audio-transcription""#,
        ),
        (
            "whisper-local",
            HearingSettings::KEY,
            r#""activeProvider":"""#,
        ),
    ] {
        let (_directory, paths) = profile();
        let db = database(&paths);
        let repo = ProviderRepo::new(db.clone());
        let mut account = row(family, "work", json!({"model":"saved"}));
        account.is_primary = true;
        repo.upsert_instance(&account).unwrap();
        let raw = format!(r#"{{{fields},"opaque":[{{"id":18446744073709551617}}]}}"#);
        seed_section(&db, key, &raw);
        let runtime = Runtime::open(paths).unwrap();
        let handle = runtime.handle();
        // The other account does not rewrite this extension and must remain usable.
        handle
            .save_provider(edit("openai", "", "other"))
            .await
            .unwrap();
        assert!(handle.delete_provider("openai", "").await.unwrap());
        assert!(handle.delete_provider(family, "work").await.is_err());
        runtime.shutdown().await.unwrap();
        assert_eq!(raw_section(&db, key), (raw, 7));
        assert_eq!(repo.get_instance(family, "work").unwrap(), Some(account));
    }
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
    for family in ["openai-audio-speech", "openai-audio-transcription"] {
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
            settings.active_provider = "openai-audio-transcription".into();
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
        "openai-audio-transcription"
    );
    assert!(handle
        .delete_provider("openai-audio-transcription", "work")
        .await
        .unwrap());
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert_eq!(speech.active_provider, "openai-audio-speech:work");
    assert_eq!(speech.voice, "alloy");
    let hearing = handle.settings::<HearingSettings>().await.unwrap();
    assert_eq!(hearing.active_provider, "openai-audio-transcription:work");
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
