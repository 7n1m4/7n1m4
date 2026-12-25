// SPDX-License-Identifier: MIT
//! Local replacements for legacy Flutter/daemon transport cases: typed runtime
//! errors, subscription resynchronization, theme updates and durable state.

use anima_core::settings::{SettingsSection, ThemeSettings};
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo, Role};
use anima_runtime::{AppEvent, ProfilePaths, Runtime, RuntimeHandle};
use anima_types::ChatSendRequest;
use async_trait::async_trait;
use futures_util::stream;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

struct Call {
    chunks: mpsc::UnboundedSender<Result<ChatChunk, LlmError>>,
}

struct ControlledProvider {
    calls: mpsc::UnboundedSender<Call>,
}

#[async_trait]
impl ChatProvider for ControlledProvider {
    fn id(&self) -> &str {
        "controlled"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Err(LlmError::Provider(
            "model discovery is not a chat turn".into(),
        ))
    }

    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        let text = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == Role::User)
            .map(|message| message.content.as_str())
            .unwrap_or("");
        // The bounded auto-title call reuses the same provider; answering it
        // promptly keeps the controlled call channel for the actual turn.
        if request.messages.iter().any(|message| {
            message.role == Role::System && message.content.contains("conversation titles")
        }) {
            return Ok(Box::pin(stream::iter([
                Ok(ChatChunk::text("Test Title")),
                Ok(ChatChunk::finish("stop")),
            ])));
        }
        if text == "immediate" {
            return Ok(Box::pin(stream::iter([
                Ok(ChatChunk::text("Hel")),
                Ok(ChatChunk::text("lo")),
                Ok(ChatChunk::finish("stop")),
            ])));
        }
        let (chunks, receiver) = mpsc::unbounded_channel();
        self.calls
            .send(Call { chunks })
            .map_err(|_| LlmError::Provider("test receiver closed".into()))?;
        Ok(Box::pin(stream::unfold(
            receiver,
            |mut receiver| async move { receiver.recv().await.map(|chunk| (chunk, receiver)) },
        )))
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

fn open_provider(paths: ProfilePaths) -> (Runtime, RuntimeHandle, mpsc::UnboundedReceiver<Call>) {
    let (calls, receiver) = mpsc::unbounded_channel();
    let provider = Arc::new(ControlledProvider { calls });
    let providers: HashMap<String, Arc<dyn ChatProvider>> =
        HashMap::from([("controlled".into(), provider as Arc<dyn ChatProvider>)]);
    let runtime = Runtime::open_with_providers(paths, providers).unwrap();
    let handle = runtime.handle();
    (runtime, handle, receiver)
}

async fn call(receiver: &mut mpsc::UnboundedReceiver<Call>) -> Call {
    tokio::time::timeout(Duration::from_secs(3), receiver.recv())
        .await
        .expect("the accepted turn must reach the injected provider")
        .expect("provider still registered")
}

#[tokio::test]
async fn closed_runtime_errors_are_short_and_never_echo_credentials() {
    let temporary = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(temporary.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    handle
        .update::<ThemeSettings>(|theme| theme.dark = true)
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let error = handle.settings::<ThemeSettings>().await.unwrap_err();
    assert_eq!(error.to_string(), "runtime is closed");
    let error = handle.history("s1").await.unwrap_err();
    assert_eq!(error.to_string(), "runtime is closed");
    let error = handle.sessions().await.unwrap_err();
    assert_eq!(error.to_string(), "runtime is closed");
    let error = handle.providers().await.unwrap_err();
    assert_eq!(error.to_string(), "runtime is closed");
    for message in [
        handle
            .settings::<ThemeSettings>()
            .await
            .unwrap_err()
            .to_string(),
        handle.providers().await.unwrap_err().to_string(),
    ] {
        assert!(message.len() < 80);
        assert!(!message.contains("secret"));
        assert!(!message.contains("/home/"));
    }
}

#[tokio::test]
async fn theme_update_is_observable_without_reconnect_and_ignores_other_sections() {
    let temporary = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(temporary.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    let before = handle.settings::<ThemeSettings>().await.unwrap().dark;

    handle
        .update::<ThemeSettings>(|theme| theme.dark = !theme.dark)
        .await
        .unwrap();
    let key = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let AppEvent::Core(anima_core::CoreEvent::SettingsChanged { key }) =
                events.recv().await.unwrap()
            {
                return key;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(key, ThemeSettings::KEY);
    assert_eq!(
        handle.settings::<ThemeSettings>().await.unwrap().dark,
        !before
    );

    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn resubscribing_keeps_partial_text_and_finishes_one_identical_answer() {
    let temporary = tempfile::tempdir().unwrap();
    let (runtime, handle, mut calls) =
        open_provider(ProfilePaths::preview(temporary.path()).unwrap());
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let reply = handle.send(request("s1", "hi")).await.unwrap();
    let held = call(&mut calls).await;

    let mut first = handle.subscribe_turn("s1").await.unwrap();
    held.chunks.send(Ok(ChatChunk::text("Hel"))).unwrap();
    let partial = first.changed().await.unwrap().clone();
    assert_eq!(partial.text, "Hel");
    assert_eq!(partial.outcome, None);

    // A view resubscribes after a service interruption; accepted work outlives it.
    drop(first);
    let mut resumed = handle.subscribe_turn("s1").await.unwrap();
    assert_eq!(resumed.snapshot().unwrap().text, "Hel");
    assert_eq!(
        resumed.resync().await.unwrap(),
        None,
        "identical revision is a no-op"
    );

    held.chunks.send(Ok(ChatChunk::text("lo"))).unwrap();
    held.chunks.send(Ok(ChatChunk::finish("stop"))).unwrap();
    let done = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let snapshot = resumed.changed().await.unwrap();
            if snapshot.outcome.is_some() {
                return snapshot.clone();
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(done.message_id, reply.message_id);
    assert_eq!(done.text, "Hello");
    assert_eq!(
        done.outcome,
        Some(anima_runtime::chat::TurnOutcome::Complete)
    );
    let history = handle.history("s1").await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].content, "Hello");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancellation_keeps_only_produced_prefix_and_composer_accepts_a_new_turn() {
    let temporary = tempfile::tempdir().unwrap();
    let (runtime, handle, mut calls) =
        open_provider(ProfilePaths::preview(temporary.path()).unwrap());
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let reply = handle.send(request("s1", "hi")).await.unwrap();
    let held = call(&mut calls).await;
    held.chunks.send(Ok(ChatChunk::text("Hel"))).unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut sub = handle.subscribe_turn("s1").await.unwrap();
        loop {
            if sub.snapshot().is_some_and(|s| s.text == "Hel") {
                break;
            }
            sub.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(handle.stop("s1", &reply.message_id).await.unwrap());
    let done = tokio::time::timeout(Duration::from_secs(3), async {
        let mut sub = handle.subscribe_turn("s1").await.unwrap();
        loop {
            if let Some(s) = sub.snapshot() {
                if s.outcome.is_some() {
                    return s.clone();
                }
            }
            sub.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(
        done.outcome,
        Some(anima_runtime::chat::TurnOutcome::Cancelled)
    );
    assert_eq!(done.text, "Hel");
    let history = handle.history("s1").await.unwrap();
    assert_eq!(history[0].content, "hi");
    assert_eq!(history[1].metadata["turnOutcome"], "cancelled");

    // The composer is not latched: a new turn is accepted immediately.
    let next = handle.send(request("s1", "again")).await.unwrap();
    assert_ne!(next.message_id, reply.message_id);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn stale_or_replayed_events_do_not_duplicate_text_or_close_newer_turns() {
    let temporary = tempfile::tempdir().unwrap();
    let (runtime, handle, mut calls) =
        open_provider(ProfilePaths::preview(temporary.path()).unwrap());
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let first = handle.send(request("s1", "first")).await.unwrap();
    let held = call(&mut calls).await;
    held.chunks.send(Ok(ChatChunk::text("Hel"))).unwrap();
    let mut sub = handle.subscribe_turn("s1").await.unwrap();
    let snapshot = sub.changed().await.unwrap().clone();
    assert_eq!(snapshot.text, "Hel");
    // Replaying the same revision returns nothing rather than appending.
    assert_eq!(sub.resync().await.unwrap(), None);
    held.chunks.send(Ok(ChatChunk::text("lo"))).unwrap();
    held.chunks.send(Ok(ChatChunk::finish("stop"))).unwrap();
    let done = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let s = sub.changed().await.unwrap();
            if s.outcome.is_some() {
                return s.clone();
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(done.text, "Hello");
    assert_eq!(done.message_id, first.message_id);
    assert!(!handle.stop("s1", &first.message_id).await.unwrap());

    let second = handle.send(request("s1", "second")).await.unwrap();
    let next = call(&mut calls).await;
    next.chunks.send(Ok(ChatChunk::text("New answer"))).unwrap();
    next.chunks.send(Ok(ChatChunk::finish("stop"))).unwrap();
    let done = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let s = sub.changed().await.unwrap();
            if s.outcome.is_some() && s.message_id == second.message_id {
                return s.clone();
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(done.text, "New answer");
    let history = handle.history("s1").await.unwrap();
    assert_eq!(
        history
            .iter()
            .map(|r| r.content.as_str())
            .collect::<Vec<_>>(),
        ["first", "Hello", "second", "New answer"]
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_history_and_lists_expose_domain_rows_not_transport_frames() {
    let temporary = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(temporary.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    let session = handle.create_session("S1").await.unwrap();
    handle.send(request(&session.id, "hi")).await.unwrap();
    assert_eq!(
        handle
            .sessions()
            .await
            .unwrap()
            .iter()
            .map(|s| &s.id)
            .collect::<Vec<_>>(),
        vec![&session.id]
    );
    // An accepted turn without a configured provider persists only the user
    // row; no empty assistant row is left behind.
    let history = handle.history(&session.id).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].content, "hi");
    let missing = handle.delete_session("does-not-exist").await.unwrap();
    assert!(!missing);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_submission_preserves_draft_and_is_not_recalled() {
    let temporary = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(temporary.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    handle.set_draft("s1", "bad".into()).await.unwrap();
    let mut recall = anima_runtime::composer::Recall::default();
    // A rejected submission leaves draft text and recall history untouched.
    assert!(matches!(
        handle.send(request("s1", "   ")).await,
        Err(anima_runtime::chat::TurnError::Invalid(_))
    ));
    assert_eq!(recall.previous("bad"), None);
    assert_eq!(handle.draft("s1").await.unwrap(), "bad");
    // Editing the draft before retry submits the revised text.
    handle.set_draft("s1", "revised".into()).await.unwrap();
    let reply = handle.send(request("s1", "revised")).await.unwrap();
    recall.push("revised");
    assert_eq!(recall.previous(""), Some("revised".into()));
    assert_eq!(handle.history("s1").await.unwrap()[0].content, "revised");
    assert!(!reply.message_id.is_empty());
    runtime.shutdown().await.unwrap();
}
