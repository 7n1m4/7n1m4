// SPDX-License-Identifier: MIT

//! Local replacement for retired daemon-client transport cases: turn snapshot
//! revision filtering, subscription lifetime, ordered settings invalidations,
//! and user-safe local error text.

use anima_core::settings::SettingsSection;
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::chat::{TurnOutcome, TurnSnapshot};
use anima_runtime::settings::SettingsError;
use anima_runtime::{AppEvent, ProfilePaths, Runtime};
use anima_types::ChatSendRequest;
use async_trait::async_trait;
use futures_util::stream;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

struct ImmediateProvider;

#[async_trait]
impl ChatProvider for ImmediateProvider {
    fn id(&self) -> &str {
        "immediate"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Err(LlmError::Provider("no discovery".into()))
    }

    async fn stream(&self, _request: ChatRequest) -> Result<ChatStream, LlmError> {
        Ok(Box::pin(stream::iter([
            Ok(ChatChunk::text("Hel")),
            Ok(ChatChunk::text("lo")),
            Ok(ChatChunk::finish("stop")),
        ])))
    }
}

fn request(session: &str, content: &str) -> ChatSendRequest {
    ChatSendRequest {
        session_id: session.into(),
        content: content.into(),
        gen_ui: false,
        persona: None,
        attachments: Vec::new(),
        tools_enabled: false,
        trigger_only: false,
        scene_hint: None,
    }
}

async fn open(paths: ProfilePaths) -> Runtime {
    let providers: HashMap<String, Arc<dyn ChatProvider>> = HashMap::from([(
        "immediate".into(),
        Arc::new(ImmediateProvider) as Arc<dyn ChatProvider>,
    )]);
    tokio::task::spawn_blocking(move || Runtime::open_with_providers(paths, providers))
        .await
        .unwrap()
        .unwrap()
}

async fn terminal(handle: &anima_runtime::RuntimeHandle, session: &str) -> TurnSnapshot {
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut subscription = handle.subscribe_turn(session).await.unwrap();
        loop {
            if let Some(snapshot) = subscription.snapshot() {
                if snapshot.outcome.is_some() {
                    return snapshot.clone();
                }
            }
            subscription.changed().await.unwrap();
        }
    })
    .await
    .expect("the authoritative turn reaches a terminal state")
}

#[tokio::test]
async fn newer_revisions_replace_stale_ones_and_duplicates_are_ignored() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = open(ProfilePaths::preview(directory.path()).unwrap()).await;
    let handle = runtime.handle();
    handle
        .select_provider("immediate", "chat-model")
        .await
        .unwrap();
    let reply = handle.send(request("rev", "hi")).await.unwrap();
    let done = terminal(&handle, "rev").await;
    assert_eq!(done.text, "Hello");
    assert_eq!(done.message_id, reply.message_id);
    assert_eq!(done.outcome, Some(TurnOutcome::Complete));
    let mut subscription = handle.subscribe_turn("rev").await.unwrap();
    assert_eq!(
        subscription.snapshot(),
        Some(&done),
        "completion is retained before the first read"
    );
    assert_eq!(
        subscription.resync().await.unwrap(),
        None,
        "an equal revision is ignored"
    );
    let fresh = handle.subscribe_turn("rev").await.unwrap();
    assert_eq!(fresh.snapshot(), Some(&done));
    runtime.shutdown().await.unwrap();
}

#[test]
fn a_profile_opened_before_executor_entry_delivers_typed_settings_changes() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    let setup = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    setup.block_on(handle.sessions()).unwrap();
    drop(setup);
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor.block_on(async {
        use anima_core::settings::ThemeSettings;
        let before = handle.settings::<ThemeSettings>().await.unwrap().dark;
        handle.update::<ThemeSettings>(move |theme| theme.dark = !before).await.unwrap();
        let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
        assert!(matches!(event, AppEvent::Core(anima_core::CoreEvent::SettingsChanged { key }) if key == ThemeSettings::KEY));
        assert_eq!(handle.settings::<ThemeSettings>().await.unwrap().dark, !before);
        runtime.shutdown().await.unwrap();
    });
}

#[tokio::test]
async fn shutdown_closes_existing_and_late_listeners_without_dropping_the_owner() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = open(paths.clone()).await;
    let handle = runtime.handle();
    let existing = handle.subscribe();
    runtime.shutdown().await.unwrap();
    let reopened = open(paths).await;
    for mut events in [existing, handle.subscribe(), runtime.handle().subscribe()] {
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap(),
            Err(tokio::sync::broadcast::error::RecvError::Closed)
        ));
    }
    assert!(handle.sessions().await.is_err());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn closing_the_runtime_ends_a_dropped_subscription() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = open(ProfilePaths::preview(directory.path()).unwrap()).await;
    let handle = runtime.handle();
    let mut subscription = handle.subscribe_turn("gone").await.unwrap();
    runtime.shutdown().await.unwrap();
    drop(handle);
    drop(runtime);
    let ended = tokio::time::timeout(Duration::from_secs(2), subscription.changed())
        .await
        .unwrap();
    assert!(
        ended.is_err(),
        "a closed runtime never delivers further updates"
    );
}

#[tokio::test]
async fn settings_invalidations_are_published_in_write_order() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = open(ProfilePaths::preview(directory.path()).unwrap()).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    handle
        .update::<anima_core::settings::GeneralSettings>(|general| general.language = "en".into())
        .await
        .unwrap();
    handle
        .update::<anima_core::settings::ThemeSettings>(|theme| theme.dark = false)
        .await
        .unwrap();
    let mut keys = Vec::new();
    while keys.len() < 2 {
        match tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            AppEvent::Core(anima_core::CoreEvent::SettingsChanged { key }) => keys.push(key),
            _ => continue,
        }
    }
    assert_eq!(
        keys,
        vec![
            anima_core::settings::GeneralSettings::KEY.to_string(),
            anima_core::settings::ThemeSettings::KEY.to_string()
        ]
    );
    runtime.shutdown().await.unwrap();
}

#[test]
fn open_errors_are_actionable_without_paths_or_internals() {
    assert_eq!(
        anima_runtime::OpenError::InUse.to_string(),
        "Profile already in use. Close the other application and retry."
    );
    assert_eq!(
        anima_runtime::OpenError::Storage.to_string(),
        "The profile could not be opened safely. Check its permissions and application version."
    );
}

#[tokio::test]
async fn runtime_failures_stay_generic_and_never_echo_private_state() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = open(ProfilePaths::preview(directory.path()).unwrap()).await;
    let handle = runtime.handle();
    runtime.shutdown().await.unwrap();
    let error = handle
        .update::<anima_core::settings::GeneralSettings>(|general| {
            general.language = "private-secret-marker".into();
        })
        .await
        .unwrap_err();
    assert!(matches!(error, SettingsError::Runtime(_)));
    assert_eq!(error.to_string(), "runtime is closed");
    assert!(!format!("{error:?}").contains("private-secret-marker"));
}
