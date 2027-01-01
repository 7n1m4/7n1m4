// SPDX-License-Identifier: MIT

use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo, Role};
use anima_runtime::chat::{TurnAdmission, TurnError, TurnOutcome, TurnSnapshot, TurnSubscription};
use anima_runtime::{AppEvent, ProfilePaths, Runtime, RuntimeHandle};
use anima_types::{AttachmentDescriptor, ChatSendRequest};
use async_trait::async_trait;
use base64::Engine as _;
use futures_util::stream;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

struct Call {
    request: ChatRequest,
    chunks: mpsc::UnboundedSender<Result<ChatChunk, LlmError>>,
}

struct ControlledProvider {
    calls: mpsc::UnboundedSender<Call>,
    immediate: HashMap<String, Vec<ChatChunk>>,
    non_chat: Mutex<Vec<ChatRequest>>,
    opening_delay: Duration,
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
        if request
            .messages
            .iter()
            .any(|message| message.role == Role::System || !message.images.is_empty())
        {
            self.non_chat.lock().unwrap().push(request);
            return Err(LlmError::Provider("non-chat request rejected".into()));
        }
        let text = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == Role::User)
            .map(|message| message.content.as_str())
            .unwrap_or("");
        if let Some(chunks) = self.immediate.get(text) {
            return Ok(Box::pin(stream::iter(chunks.clone().into_iter().map(Ok))));
        }
        let (chunks, receiver) = mpsc::unbounded_channel();
        self.calls
            .send(Call { request, chunks })
            .map_err(|_| LlmError::Provider("test receiver closed".into()))?;
        if !self.opening_delay.is_zero() {
            tokio::time::sleep(self.opening_delay).await;
        }
        Ok(Box::pin(stream::unfold(
            receiver,
            |mut receiver| async move { receiver.recv().await.map(|chunk| (chunk, receiver)) },
        )))
    }
}

fn provider(
    immediate: HashMap<String, Vec<ChatChunk>>,
) -> (Arc<ControlledProvider>, mpsc::UnboundedReceiver<Call>) {
    let (calls, receiver) = mpsc::unbounded_channel();
    (
        Arc::new(ControlledProvider {
            calls,
            immediate,
            non_chat: Mutex::new(Vec::new()),
            opening_delay: Duration::ZERO,
        }),
        receiver,
    )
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

fn attachment(mime: &str, bytes: Vec<u8>, name: Option<&str>) -> AttachmentDescriptor {
    AttachmentDescriptor {
        mime_type: mime.into(),
        data: bytes.into(),
        file_name: name.map(str::to_owned),
        url: None,
    }
}

fn open(paths: ProfilePaths, provider: Arc<ControlledProvider>) -> Runtime {
    let providers: HashMap<String, Arc<dyn ChatProvider>> =
        HashMap::from([("controlled".into(), provider as Arc<dyn ChatProvider>)]);
    Runtime::open_with_providers(paths, providers).unwrap()
}

async fn call(receiver: &mut mpsc::UnboundedReceiver<Call>) -> Call {
    tokio::time::timeout(Duration::from_secs(3), receiver.recv())
        .await
        .expect("the accepted turn must reach the injected provider")
        .expect("provider still registered")
}

fn finish(call: Call, chunks: impl IntoIterator<Item = ChatChunk>) {
    for chunk in chunks {
        call.chunks.send(Ok(chunk)).unwrap();
    }
}

async fn snapshot_when(
    handle: &RuntimeHandle,
    session: &str,
    predicate: impl Fn(&TurnSnapshot) -> bool,
) -> TurnSnapshot {
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut subscription = handle.subscribe_turn(session).await.unwrap();
        loop {
            if let Some(snapshot) = subscription.snapshot() {
                if predicate(snapshot) {
                    return snapshot.clone();
                }
            }
            subscription.changed().await.unwrap();
        }
    })
    .await
    .expect("the authoritative turn must reach the requested state")
}

async fn terminal(handle: &RuntimeHandle, session: &str) -> TurnSnapshot {
    snapshot_when(handle, session, |snapshot| snapshot.outcome.is_some()).await
}

async fn next_change(subscription: &mut TurnSubscription) -> &TurnSnapshot {
    tokio::time::timeout(Duration::from_secs(3), subscription.changed())
        .await
        .expect("a retained turn notification")
        .unwrap()
}

#[tokio::test]
async fn filler_disclosure_requires_plain_authored_words_positive_budgets_and_live_output() {
    use anima_core::settings::SpeechSettings;

    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    let mut policy = serde_json::json!({
        "enabled": true, "fillers": [
            {"enabled": false, "text": "Disabled."},
            {"enabled": true, "text": "Hidden\u{200b}word"},
            {"enabled": true, "text": "Control\u{202e}word"},
            {"enabled": true, "text": "Split\nlines"},
            {"enabled": true, "text": "<|ACT:smile|>"},
            {"enabled": true, "text": "Please hold on. Second request."},
            {"enabled": true, "text": "a".repeat(81)},
            {"enabled": true, "text": "Let me think."}
        ]
    });
    let document = |policy: &serde_json::Value| {
        serde_json::json!({
            "name": "Mira", "extensions": {"airi": {"acting": {"pacing": policy}}}
        })
        .to_string()
    };
    let card = handle.create_card("Mira", document(&policy)).await.unwrap();
    handle
        .update::<SpeechSettings>(|s| {
            s.enabled = false;
            s.active_provider = "kokoro-local".into();
            s.output_volume = 1.;
        })
        .await
        .unwrap();
    assert!(handle.review_filler(&card.id).await.unwrap().is_none());
    handle
        .update::<SpeechSettings>(|s| s.enabled = true)
        .await
        .unwrap();
    let offer = handle.review_filler(&card.id).await.unwrap().unwrap();
    assert_eq!(offer.text(), "Let me think.");
    assert!(!offer.output_changed());
    handle
        .update::<SpeechSettings>(|s| s.output_volume = 0.)
        .await
        .unwrap();
    assert!(offer.output_changed());
    assert!(handle.review_filler(&card.id).await.unwrap().is_none());
    handle
        .update::<SpeechSettings>(|s| s.output_volume = 1.)
        .await
        .unwrap();
    assert!(
        offer.output_changed(),
        "restoring a route must not restore consent"
    );
    for phrase in ["Hmm… let me think.", "Wait 2.5 seconds."] {
        policy["fillers"] = serde_json::json!([{"enabled": true, "text": phrase}]);
        handle
            .update_card(&card.id, None, document(&policy))
            .await
            .unwrap();
        let reviewed = handle.review_filler(&card.id).await.unwrap().unwrap();
        assert_eq!(reviewed.text(), phrase);
    }
    for field in [
        "maxFillersPerTurn",
        "maxFillerDurationMs",
        "maxFillerSynthesisBudgetMs",
        "maxSynthesisBudgetMs",
    ] {
        let mut disabled = policy.clone();
        disabled[field] = 0.into();
        handle
            .update_card(&card.id, None, document(&disabled))
            .await
            .unwrap();
        assert!(
            handle.review_filler(&card.id).await.unwrap().is_none(),
            "{field}"
        );
    }
    policy["enabled"] = false.into();
    handle
        .update_card(&card.id, None, document(&policy))
        .await
        .unwrap();
    assert!(handle.review_filler(&card.id).await.unwrap().is_none());
    assert!(calls.try_recv().is_err());
    runtime.shutdown().await.unwrap();
}

async fn set_idle(handle: &RuntimeHandle, milliseconds: u64) {
    let base = handle.chat_preferences().await.unwrap();
    let mut draft = base.clone();
    draft.stream_idle_timeout_ms = milliseconds;
    handle.save_chat_preferences(base, draft).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn provider_opening_and_first_chunk_share_one_idle_window() {
    let temporary = tempfile::tempdir().unwrap();
    let (mut provider, mut calls) = provider(HashMap::new());
    Arc::get_mut(&mut provider).unwrap().opening_delay = Duration::from_secs(8);
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    for (session, limit) in [("opening", 4000), ("first-chunk", 10000)] {
        set_idle(&handle, limit).await;
        handle.send(request(session, "hello")).await.unwrap();
        let pending = call(&mut calls).await;
        if session == "first-chunk" {
            tokio::time::advance(Duration::from_millis(8100)).await;
            tokio::task::yield_now().await;
            assert!(!pending.chunks.is_closed());
            tokio::time::advance(Duration::from_secs(2)).await;
        } else {
            tokio::time::advance(Duration::from_secs(5)).await;
        }
        let failed = terminal(&handle, session).await;
        assert_eq!(failed.outcome, Some(TurnOutcome::Failed));
        assert!(failed.text.is_empty());
        assert!(pending.chunks.is_closed());
        assert_eq!(handle.history(session).await.unwrap().len(), 1);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn progress_renews_idle_but_empty_chunks_do_not_and_stop_keeps_the_prefix() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    set_idle(&handle, 10_000).await;
    handle.send(request("renewed", "continue")).await.unwrap();
    let live = call(&mut calls).await;
    for (piece, expected) in [("one", "one"), (" two", "one two")] {
        tokio::time::advance(Duration::from_secs(6)).await;
        live.chunks.send(Ok(ChatChunk::text(piece))).unwrap();
        let active = snapshot_when(&handle, "renewed", |turn| turn.text == expected).await;
        assert_eq!(active.outcome, None);
    }
    tokio::time::advance(Duration::from_secs(6)).await;
    finish(live, [ChatChunk::finish("stop")]);
    let done = terminal(&handle, "renewed").await;
    assert_eq!(done.outcome, Some(TurnOutcome::Complete));
    assert_eq!(done.text, "one two");

    for (session, outcome, status) in [
        ("stalled", TurnOutcome::Failed, "failed"),
        ("stopped", TurnOutcome::Cancelled, "cancelled"),
    ] {
        let reply = handle.send(request(session, "question")).await.unwrap();
        let held = call(&mut calls).await;
        held.chunks.send(Ok(ChatChunk::text("prefix"))).unwrap();
        snapshot_when(&handle, session, |turn| turn.text == "prefix").await;
        tokio::time::advance(Duration::from_secs(6)).await;
        held.chunks.send(Ok(ChatChunk::default())).unwrap();
        tokio::task::yield_now().await;
        if outcome == TurnOutcome::Cancelled {
            assert!(handle.stop(session, &reply.message_id).await.unwrap());
        }
        tokio::time::advance(Duration::from_secs(5)).await;
        let sealed = terminal(&handle, session).await;
        assert_eq!(sealed.message_id, reply.message_id);
        assert_eq!(sealed.outcome, Some(outcome));
        assert_eq!(sealed.text, "prefix");
        assert!(held.chunks.is_closed());
        let history = handle.history(session).await.unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[1].id, reply.message_id);
        assert_eq!(history[1].content, "prefix");
        assert_eq!(history[1].metadata["turnOutcome"], status);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn idle_policy_is_pinned_at_admission_but_capacity_wait_does_not_consume_it() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    set_idle(&handle, 0).await;
    let mut blockers = Vec::new();
    for session in ["a", "b", "c", "d"] {
        handle.send(request(session, "hold")).await.unwrap();
        blockers.push((session, call(&mut calls).await));
    }
    set_idle(&handle, 10_000).await;
    handle.send(request("queued", "pinned")).await.unwrap();
    set_idle(&handle, u64::MAX).await;
    tokio::time::advance(Duration::from_secs(601)).await;
    assert_eq!(handle.turn("queued").await.unwrap().unwrap().outcome, None);
    assert!(calls.try_recv().is_err());
    let (session, released) = blockers.pop().unwrap();
    finish(
        released,
        [ChatChunk::text("free"), ChatChunk::finish("stop")],
    );
    assert_eq!(
        terminal(&handle, session).await.outcome,
        Some(TurnOutcome::Complete)
    );
    let queued = call(&mut calls).await;
    assert_eq!(queued.request.messages.last().unwrap().content, "pinned");
    queued.chunks.send(Ok(ChatChunk::text("started"))).unwrap();
    snapshot_when(&handle, "queued", |turn| turn.text == "started").await;
    tokio::time::advance(Duration::from_secs(11)).await;
    assert_eq!(
        terminal(&handle, "queued").await.outcome,
        Some(TurnOutcome::Failed)
    );
    assert!(queued.chunks.is_closed());
    handle.send(request("maximum", "very slow")).await.unwrap();
    let maximum = call(&mut calls).await;
    tokio::time::advance(Duration::from_secs(86_401)).await;
    blockers.push(("maximum", maximum));
    for (session, held) in blockers {
        finish(held, [ChatChunk::text("late"), ChatChunk::finish("stop")]);
        let done = terminal(&handle, session).await;
        assert_eq!(done.text, "late");
        assert_eq!(done.outcome, Some(TurnOutcome::Complete));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn legacy_timeout_applies_for_ten_minutes_and_invalid_shortcuts_do_not_block_manual_send() {
    use anima_core::settings::ChatSettings;

    let temporary = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(temporary.path()).unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(paths.clone(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    handle
        .update::<ChatSettings>(|chat| chat.stream_idle_timeout_ms = 30_000)
        .await
        .unwrap();
    handle.send(request("legacy", "slow start")).await.unwrap();
    let slow = call(&mut calls).await;
    tokio::time::advance(Duration::from_secs(31)).await;
    slow.chunks.send(Ok(ChatChunk::text("late"))).unwrap();
    snapshot_when(&handle, "legacy", |turn| turn.text == "late").await;
    tokio::time::advance(Duration::from_secs(599)).await;
    tokio::task::yield_now().await;
    assert!(!slow.chunks.is_closed());
    tokio::time::advance(Duration::from_secs(2)).await;
    assert_eq!(
        terminal(&handle, "legacy").await.outcome,
        Some(TurnOutcome::Failed)
    );
    assert_eq!(
        handle
            .settings::<ChatSettings>()
            .await
            .unwrap()
            .stream_idle_timeout_ms,
        30_000
    );

    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let broken = r#"{"sendMode":"invalid","streamIdleTimeoutMs":30000.0}"#;
    db.execute(
        "UPDATE settings SET value=?1 WHERE key='settings/chat'",
        [broken],
    )
    .unwrap();
    assert!(matches!(
        handle.chat_preferences().await,
        Err(anima_runtime::settings::SettingsError::Invalid)
    ));
    handle
        .send(request("manual", "explicit send"))
        .await
        .unwrap();
    finish(
        call(&mut calls).await,
        [ChatChunk::text("answer"), ChatChunk::finish("stop")],
    );
    let answer = terminal(&handle, "manual").await;
    assert_eq!(answer.outcome, Some(TurnOutcome::Complete));
    assert_eq!(answer.text, "answer");
    let stored: String = db
        .query_row(
            "SELECT value FROM settings WHERE key='settings/chat'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, broken);
    drop(db);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn split_tokens_keep_identity_cues_and_persisted_history_across_reopen() {
    let temporary = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(temporary.path()).unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(paths.clone(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let mut events = handle.subscribe();
    let reply = handle
        .send(request("split", "Hello, Anima!"))
        .await
        .unwrap();
    assert!(reply.accepted);
    assert_eq!(reply.session_id, "split");
    assert!(!reply.message_id.is_empty());
    let rows = handle.history("split").await.unwrap();
    assert_eq!(
        rows.len(),
        1,
        "acceptance already owns one durable user row"
    );
    assert_eq!(
        (rows[0].role.as_str(), rows[0].content.as_str()),
        ("user", "Hello, Anima!")
    );

    let first = call(&mut calls).await;
    assert_eq!(first.request.model, "chat-model");
    assert_eq!(
        first.request.messages.len(),
        1,
        "no placeholder assistant may enter the prompt"
    );
    assert_eq!(first.request.messages[0].role, Role::User);
    assert_eq!(first.request.messages[0].content, "Hello, Anima!");
    assert!(first.request.tools.is_empty(), "tools are off by default");
    assert!(
        !first
            .request
            .system
            .as_deref()
            .unwrap_or("")
            .contains("v0.9")
    );
    first
        .chunks
        .send(Ok(ChatChunk::text("Hel<|ACT:emo")))
        .unwrap();
    let partial = snapshot_when(&handle, "split", |snapshot| !snapshot.text.is_empty()).await;
    assert_eq!(partial.message_id, reply.message_id);
    assert_eq!(partial.text, "Hel<|ACT:emo");
    assert_eq!(partial.outcome, None);
    finish(
        first,
        [
            ChatChunk::text("tion=\"happy\"|>lo"),
            ChatChunk::text("<|ACT:vfx=magic|><|ACT:vfx=magic|>"),
            ChatChunk::text("<|ACT:vfx=magic|>"),
            ChatChunk::finish("stop"),
        ],
    );
    let completed = terminal(&handle, "split").await;
    assert_eq!(completed.message_id, reply.message_id);
    assert_eq!(
        completed.text,
        "Hel<|ACT:emotion=\"happy\"|>lo<|ACT:vfx=magic|><|ACT:vfx=magic|><|ACT:vfx=magic|>"
    );
    assert_eq!(
        anima_runtime::display::message_preview(anima_runtime::display::strip_markers(
            &completed.text
        )),
        "Hello"
    );
    assert_eq!(completed.outcome, Some(TurnOutcome::Complete));
    assert!(completed.revision > partial.revision);

    let mut cues = Vec::new();
    let mut revisions = Vec::new();
    let mut finished = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        while finished.is_empty() {
            let event = events.recv().await.unwrap();
            match event {
                AppEvent::Cue {
                    session_id,
                    message_id,
                    ordinal,
                    cue,
                } => {
                    assert_eq!(session_id, "split");
                    assert_eq!(message_id, reply.message_id);
                    assert_eq!(ordinal, cues.len() as u64 + 1);
                    cues.push(cue);
                }
                AppEvent::Turn {
                    session_id,
                    message_id,
                    revision,
                } if session_id == "split" => {
                    assert_eq!(message_id, reply.message_id);
                    revisions.push(revision);
                }
                AppEvent::TurnFinished {
                    session_id,
                    message_id,
                    outcome,
                } => {
                    assert_eq!(
                        (session_id.as_str(), message_id.as_str()),
                        ("split", reply.message_id.as_str())
                    );
                    finished.push(outcome);
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(finished, [TurnOutcome::Complete]);
    assert_eq!(cues.len(), 4);
    assert_eq!(cues[0].tag, "happy");
    assert_eq!(cues[0].kind, anima_types::CueKind::Emotion);
    assert_eq!(cues[1].tag, "magic");
    assert_eq!(cues[1].kind, anima_types::CueKind::Vfx);
    assert_eq!(cues[2], cues[1]);
    assert_eq!(cues[3], cues[1]);
    assert!(revisions.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(
        revisions
            .iter()
            .filter(|&&revision| revision == completed.revision)
            .count(),
        1
    );
    let history = handle.history("split").await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].id, reply.message_id);
    assert_eq!(history[1].content, completed.text);
    assert_eq!(history[1].metadata["turnOutcome"], "complete");
    assert!(history[1].metadata.get("attachments").is_none());
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = Runtime::open(paths).unwrap();
    let history = reopened.handle().history("split").await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].content, "Hello, Anima!");
    assert_eq!(history[1].id, reply.message_id);
    assert_eq!(history[1].content, completed.text);
    assert_eq!(history[1].metadata["turnOutcome"], "complete");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_provider_preserves_ordered_decoded_attachments_and_user_rows_once() {
    let temporary = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(temporary.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let mut send = request("missing", "  look at both  ");
    send.attachments = vec![
        attachment("image/png", b"hello".to_vec(), Some("a.png")),
        attachment("image/jpeg", b"world".to_vec(), Some("b.jpg")),
    ];
    let reply = handle.send(send).await.unwrap();
    let ended = terminal(&handle, "missing").await;
    assert_eq!(ended.message_id, reply.message_id);
    assert_eq!(ended.outcome, Some(TurnOutcome::MissingProvider));
    assert_eq!(ended.text, "");
    assert!(!handle.stop("missing", &reply.message_id).await.unwrap());
    let anonymous = handle
        .send(request("", "anonymous submission"))
        .await
        .unwrap();
    assert!(!anonymous.session_id.is_empty());
    assert!(!anonymous.message_id.is_empty());
    assert_eq!(
        terminal(&handle, &anonymous.session_id).await.outcome,
        Some(TurnOutcome::MissingProvider)
    );
    assert_eq!(
        handle.history(&anonymous.session_id).await.unwrap()[0].content,
        "anonymous submission"
    );
    let history = handle.history("missing").await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].role, "user");
    assert_eq!(history[0].content, "  look at both  ");
    let saved = history[0].metadata["attachments"].as_array().unwrap();
    assert_eq!(saved.len(), 2);
    for (index, (mime, name, bytes)) in [
        ("image/png", "a.png", b"hello".as_slice()),
        ("image/jpeg", "b.jpg", b"world".as_slice()),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(saved[index]["mimeType"], mime);
        assert_eq!(saved[index]["fileName"], name);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(saved[index]["data"].as_str().unwrap())
                .unwrap(),
            bytes
        );
    }
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().history("missing").await.unwrap().len(), 1);
    reopened
        .handle()
        .send(request("missing", "after restart"))
        .await
        .unwrap();
    assert_eq!(
        terminal(&reopened.handle(), "missing").await.outcome,
        Some(TurnOutcome::MissingProvider)
    );
    let history = reopened.handle().history("missing").await.unwrap();
    assert_eq!(history.len(), 2);
    assert!(history.iter().all(|row| row.role == "user"));
    assert_eq!(history[1].content, "after restart");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn stop_before_delta_is_terminal_once_and_stale_stop_cannot_cancel_replacement() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    assert!(!handle.stop("replace", "unknown").await.unwrap());
    let mut events = handle.subscribe();
    let mut late = handle.subscribe_turn("replace").await.unwrap();
    let old = handle.send(request("replace", "A")).await.unwrap();
    let old_call = call(&mut calls).await;
    assert!(matches!(
        handle.send(request("replace", "duplicate")).await,
        Err(TurnError::Busy)
    ));
    let mut later = handle.subscribe_turn("replace").await.unwrap();
    let mut unbound = handle.subscribe_turn("replace").await.unwrap();
    assert!(handle.stop("replace", &old.message_id).await.unwrap());
    let cancelled = terminal(&handle, "replace").await;
    assert_eq!(cancelled.outcome, Some(TurnOutcome::Cancelled));
    assert_eq!(cancelled.text, "");
    let stopped_history = handle.history("replace").await.unwrap();
    assert_eq!(stopped_history.len(), 1);
    assert_eq!(stopped_history[0].role, "user");
    assert_eq!(stopped_history[0].content, "A");
    assert!(
        old_call.chunks.is_closed(),
        "cancel really drops the provider stream"
    );
    assert!(
        old_call
            .chunks
            .send(Ok(ChatChunk::text("stale-A-end")))
            .is_err()
    );
    assert!(!handle.stop("replace", &old.message_id).await.unwrap());

    let submitted = {
        let sender = handle.clone();
        tokio::spawn(async move { sender.send(request("replace", "B")).await })
    };
    let next_call = call(&mut calls).await;
    // Consume A's queued terminal before observing B's receipt or any B text.
    assert!(old_call.chunks.send(Ok(ChatChunk::finish("stop"))).is_err());
    let waiting = next_change(&mut unbound).await;
    assert_eq!(waiting.outcome, None);
    assert!(waiting.text.is_empty());
    let next = submitted.await.unwrap().unwrap();
    assert_ne!(next.message_id, old.message_id);
    assert_eq!(waiting.message_id, next.message_id);
    next_call
        .chunks
        .send(Ok(ChatChunk::text("B-part")))
        .unwrap();
    let partial = snapshot_when(&handle, "replace", |snapshot| snapshot.text == "B-part").await;
    assert_eq!(partial.message_id, next.message_id);
    assert!(!handle.stop("replace", "").await.unwrap());
    assert!(!handle.stop("replace", &old.message_id).await.unwrap());
    assert!(old_call.chunks.send(Ok(ChatChunk::text("stale"))).is_err());
    assert!(
        old_call
            .chunks
            .send(Err(LlmError::Provider("late A failure".into())))
            .is_err()
    );
    // A's unread notifications must resolve to the live B snapshot, not to
    // a stopped A or its last text. A reader delayed past B gets B's seal.
    assert_eq!(next_change(&mut late).await, &partial);
    assert_eq!(handle.turn("replace").await.unwrap().unwrap().outcome, None);
    finish(
        next_call,
        [ChatChunk::text("B-end"), ChatChunk::finish("stop")],
    );
    let completed = terminal(&handle, "replace").await;
    assert_eq!(completed.text, "B-partB-end");
    assert_eq!(completed.outcome, Some(TurnOutcome::Complete));
    assert_eq!(next_change(&mut later).await, &completed);
    assert_eq!(next_change(&mut late).await, &completed);
    let history = handle.history("replace").await.unwrap();
    assert_eq!(
        history
            .iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["A", "B", "B-partB-end"]
    );
    assert_eq!(history[2].id, next.message_id);
    let mut old_terminal_events = 0;
    let mut new_terminal_events = 0;
    while let Ok(event) = events.try_recv() {
        if let AppEvent::Turn {
            message_id,
            revision,
            ..
        } = event
        {
            old_terminal_events +=
                usize::from(message_id == old.message_id && revision == cancelled.revision);
            new_terminal_events +=
                usize::from(message_id == next.message_id && revision == completed.revision);
        }
    }
    assert_eq!((old_terminal_events, new_terminal_events), (1, 1));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancelling_a_partial_stream_preserves_only_the_produced_prefix() {
    let temporary = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(temporary.path()).unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(paths.clone(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let reply = handle
        .send(request("partial", "stop after text"))
        .await
        .unwrap();
    let held = call(&mut calls).await;
    held.chunks
        .send(Ok(ChatChunk::text("kept prefix")))
        .unwrap();
    snapshot_when(&handle, "partial", |snapshot| {
        snapshot.text == "kept prefix"
    })
    .await;
    assert!(handle.stop("partial", &reply.message_id).await.unwrap());
    let stopped = terminal(&handle, "partial").await;
    assert_eq!(stopped.outcome, Some(TurnOutcome::Cancelled));
    assert_eq!(stopped.text, "kept prefix");
    assert!(held.chunks.is_closed());
    let history = handle.history("partial").await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].id, reply.message_id);
    assert_eq!(history[1].content, "kept prefix");
    assert_eq!(history[1].metadata["turnOutcome"], "cancelled");

    // A newer snapshot must not erase the durable distinction between a
    // complete answer and a historical cancelled partial.
    let newer = handle.send(request("partial", "newer turn")).await.unwrap();
    let next = call(&mut calls).await;
    finish(
        next,
        [
            ChatChunk::text("complete answer"),
            ChatChunk::finish("stop"),
        ],
    );
    assert_eq!(
        terminal(&handle, "partial").await.message_id,
        newer.message_id
    );
    let history = handle.history("partial").await.unwrap();
    assert_eq!(history[1].metadata["turnOutcome"], "cancelled");
    assert_eq!(history[3].metadata["turnOutcome"], "complete");
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let history = reopened.handle().history("partial").await.unwrap();
    assert_eq!(history[1].id, reply.message_id);
    assert_eq!(history[1].metadata["turnOutcome"], "cancelled");
    assert_eq!(history[3].metadata["turnOutcome"], "complete");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn deleting_a_conversation_forgets_its_reply_only_after_the_turn_has_stopped() {
    use anima_runtime::sessions::SessionError;

    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    handle.send(request("kept", "stay")).await.unwrap();
    finish(
        call(&mut calls).await,
        [ChatChunk::text("retained"), ChatChunk::finish("stop")],
    );
    let kept = terminal(&handle, "kept").await;

    handle.send(request("removed", "forget")).await.unwrap();
    let active = call(&mut calls).await;
    active
        .chunks
        .send(Ok(ChatChunk::text("private prefix")))
        .unwrap();
    snapshot_when(&handle, "removed", |turn| turn.text == "private prefix").await;
    assert!(matches!(
        handle.delete_session("removed").await,
        Err(SessionError::Busy)
    ));
    let stopped = terminal(&handle, "removed").await;
    assert_eq!(stopped.outcome, Some(TurnOutcome::Cancelled));
    assert_eq!(stopped.text, "private prefix");
    let mut subscription = handle.subscribe_turn("removed").await.unwrap();
    assert_eq!(subscription.snapshot(), Some(&stopped));
    assert!(handle.delete_session("removed").await.unwrap());
    assert!(handle.history("removed").await.unwrap().is_empty());
    assert!(handle.turn("removed").await.unwrap().is_none());
    assert!(subscription.resync().await.unwrap().is_none());
    assert!(subscription.snapshot().is_none());
    assert_eq!(handle.turn("kept").await.unwrap(), Some(kept));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn interleaved_sessions_cannot_exchange_text_or_terminal_state() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let a = handle
        .send(request("session-a", "question a"))
        .await
        .unwrap();
    let a_call = call(&mut calls).await;
    let b = handle
        .send(request("session-b", "question b"))
        .await
        .unwrap();
    let b_call = call(&mut calls).await;
    a_call.chunks.send(Ok(ChatChunk::text("Hello"))).unwrap();
    b_call
        .chunks
        .send(Ok(ChatChunk::text("Unrelated")))
        .unwrap();
    snapshot_when(&handle, "session-a", |snapshot| snapshot.text == "Hello").await;
    finish(b_call, [ChatChunk::finish("stop")]);
    let b_done = terminal(&handle, "session-b").await;
    let a_live = handle.turn("session-a").await.unwrap().unwrap();
    assert_eq!(a_live.message_id, a.message_id);
    assert_eq!(a_live.text, "Hello");
    assert_eq!(a_live.outcome, None);
    assert_eq!(b_done.message_id, b.message_id);
    assert_eq!(b_done.text, "Unrelated");
    assert_eq!(b_done.outcome, Some(TurnOutcome::Complete));
    finish(
        a_call,
        [ChatChunk::text(" world"), ChatChunk::finish("stop")],
    );
    let a_done = terminal(&handle, "session-a").await;
    assert_eq!(a_done.text, "Hello world");
    assert_eq!(a_done.outcome, Some(TurnOutcome::Complete));
    for (session, id, expected) in [
        ("session-a", a.message_id, "Hello world"),
        ("session-b", b.message_id, "Unrelated"),
    ] {
        let history = handle.history(session).await.unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[1].id, id);
        assert_eq!(history[1].content, expected);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn first_delta_and_delayed_receipts_cannot_reselect_or_stop_another_session() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let target = handle.create_session("Second").await.unwrap().id;
    let mut events = handle.subscribe();
    let first = {
        let sender = handle.clone();
        tokio::spawn(async move { sender.send(request("", "first question")).await })
    };
    let source = call(&mut calls).await;
    source.chunks.send(Ok(ChatChunk::text("early"))).unwrap();
    let (origin, message) = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let AppEvent::Turn {
                session_id,
                message_id,
                revision: 1,
            } = events.recv().await.unwrap()
            {
                break (session_id, message_id);
            }
        }
    })
    .await
    .unwrap();
    assert!(handle.turn("").await.unwrap().is_none());
    let early = handle.turn(&origin).await.unwrap().unwrap();
    assert_eq!(early.message_id, message);
    assert_eq!(early.text, "early");
    assert_eq!(early.outcome, None);
    assert!(handle.turn(&target).await.unwrap().is_none());
    handle.activate_session(Some(&target)).await.unwrap();
    let receipt = first.await.unwrap().unwrap();
    assert_eq!(receipt.session_id, origin);
    assert_eq!(receipt.message_id, message);
    assert_eq!(handle.turn(&receipt.session_id).await.unwrap(), Some(early));
    assert_eq!(handle.active_session().await.unwrap().unwrap().id, target);
    assert!(handle.turn(&target).await.unwrap().is_none());
    finish(source, [ChatChunk::finish("stop")]);
    assert_eq!(
        terminal(&handle, &origin).await.outcome,
        Some(TurnOutcome::Complete)
    );

    // Take the original composer's selection, navigate before admission,
    // and stop its generation while a different question is live on screen.
    handle.activate_session(Some(&origin)).await.unwrap();
    let ticket = TurnAdmission::default();
    let submitted = handle.send_for_character(
        request(&origin, "stay here"),
        "",
        handle.history_revision(&origin).unwrap(),
        None,
        &ticket,
    );
    handle.activate_session(Some(&target)).await.unwrap();
    let original = submitted.await.unwrap();
    let old = call(&mut calls).await;
    assert_eq!(original.session_id, origin);
    assert_eq!(old.request.messages.last().unwrap().content, "stay here");
    assert_eq!(handle.active_session().await.unwrap().unwrap().id, target);
    assert!(handle.turn(&target).await.unwrap().is_none());
    let current = handle.send(request(&target, "B")).await.unwrap();
    let visible = call(&mut calls).await;
    visible.chunks.send(Ok(ChatChunk::text("from B"))).unwrap();
    let live = snapshot_when(&handle, &target, |s| s.text == "from B").await;
    assert!(!ticket.cancel());
    let stopped = terminal(&handle, &origin).await;
    assert_eq!(stopped.message_id, original.message_id);
    assert_eq!(stopped.outcome, Some(TurnOutcome::Cancelled));
    assert!(old.chunks.is_closed());
    assert_eq!(handle.turn(&target).await.unwrap(), Some(live));
    finish(visible, [ChatChunk::finish("stop")]);
    let done = terminal(&handle, &target).await;
    assert_eq!(done.message_id, current.message_id);
    assert_eq!(done.text, "from B");
    assert_eq!(done.outcome, Some(TurnOutcome::Complete));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn early_completion_and_lagged_subscribers_recover_authoritative_text_without_replay() {
    let temporary = tempfile::tempdir().unwrap();
    let tail = ChatChunk {
        delta: "TAIL".into(),
        finish_reason: Some("stop".into()),
        ..ChatChunk::default()
    };
    let chunks = (0..600)
        .map(|index| ChatChunk::text(format!("d{index}|")))
        .chain([tail])
        .collect();
    let (provider, _calls) = provider(HashMap::from([("burst".into(), chunks)]));
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let mut subscription = handle.subscribe_turn("early").await.unwrap();
    let mut lagged_events = handle.subscribe();
    let reply = handle.send(request("early", "burst")).await.unwrap();
    let done = terminal(&handle, "early").await;
    let expected = (0..600)
        .map(|index| format!("d{index}|"))
        .chain(["TAIL".into()])
        .collect::<String>();
    assert_eq!(done.text, expected);
    assert_eq!(done.message_id, reply.message_id);
    assert_eq!(done.outcome, Some(TurnOutcome::Complete));
    assert!(matches!(
        lagged_events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_))
    ));
    let resumed = next_change(&mut subscription).await;
    assert_eq!(
        resumed, &done,
        "lag repairs from state, never concatenates surviving deltas"
    );
    assert_eq!(
        subscription.resync().await.unwrap(),
        None,
        "duplicate revisions are ignored"
    );
    let fresh = handle.subscribe_turn("early").await.unwrap();
    assert_eq!(
        fresh.snapshot(),
        Some(&done),
        "completion before first snapshot is retained"
    );
    let history = handle.history("early").await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].content, expected);
    assert_eq!(history[1].id, reply.message_id);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn late_binding_keeps_all_deltas_and_only_the_matching_terminal() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();

    let mut delayed_terminal = None;
    for count in [63, 64, 65] {
        let mut reader = handle.subscribe_turn("burst").await.unwrap();
        let reply = handle.send(request("burst", "B")).await.unwrap();
        let input = call(&mut calls).await;
        if let Some(mut unread) = delayed_terminal.take() {
            let live = next_change(&mut unread).await;
            assert_eq!(live.message_id, reply.message_id);
            assert_eq!(live.outcome, None);
            assert!(live.text.is_empty());
        }
        let mut expected = String::new();
        for i in 0..count {
            let delta = format!("d{i}|");
            expected.push_str(&delta);
            input.chunks.send(Ok(ChatChunk::text(delta))).unwrap();
        }
        if count == 64 {
            let live = snapshot_when(&handle, "burst", |s| s.text == expected).await;
            let other = handle.send(request("other", "C")).await.unwrap();
            finish(
                call(&mut calls).await,
                [ChatChunk::text("unrelated"), ChatChunk::finish("stop")],
            );
            let foreign = terminal(&handle, "other").await;
            assert_eq!(foreign.message_id, other.message_id);
            assert_eq!(foreign.outcome, Some(TurnOutcome::Complete));
            assert!(!handle.stop("burst", &other.message_id).await.unwrap());
            let observed = handle.subscribe_turn("burst").await.unwrap();
            assert_eq!(observed.snapshot(), Some(&live));
            assert_eq!(live.message_id, reply.message_id);
            assert_eq!(live.outcome, None);
            // This subscriber will consume B's terminal notification only
            // after the following question has started in the same session.
            delayed_terminal = Some(observed);
        }
        finish(input, [ChatChunk::finish("stop")]);
        let done = terminal(&handle, "burst").await;
        assert_eq!(done.message_id, reply.message_id);
        assert_eq!(done.text, expected);
        assert_eq!(done.outcome, Some(TurnOutcome::Complete));
        assert_eq!(next_change(&mut reader).await, &done);
        assert!(reader.resync().await.unwrap().is_none());
        assert!(!handle.stop("burst", &reply.message_id).await.unwrap());
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_failed_burst_cannot_be_resealed_or_release_the_next_turn() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let mut late = handle.subscribe_turn("failed-burst").await.unwrap();
    let first = handle.send(request("failed-burst", "B")).await.unwrap();
    let input = call(&mut calls).await;
    for i in 0..64 {
        input
            .chunks
            .send(Ok(ChatChunk::text(format!("d{i}|"))))
            .unwrap();
    }
    input
        .chunks
        .send(Err(LlmError::Provider("interrupted".into())))
        .unwrap();
    finish(input, [ChatChunk::finish("stop")]);
    let failed = terminal(&handle, "failed-burst").await;
    assert_eq!(failed.message_id, first.message_id);
    assert!(failed.text.ends_with("d63|"));
    assert_eq!(failed.outcome, Some(TurnOutcome::Failed));
    assert!(
        !handle
            .stop("failed-burst", &first.message_id)
            .await
            .unwrap()
    );
    let second = handle.send(request("failed-burst", "again")).await.unwrap();
    let held = call(&mut calls).await;
    let live = next_change(&mut late).await;
    assert_eq!(live.message_id, second.message_id);
    assert!(live.text.is_empty());
    assert_eq!(live.outcome, None);
    assert!(
        handle
            .stop("failed-burst", &second.message_id)
            .await
            .unwrap()
    );
    assert_eq!(
        terminal(&handle, "failed-burst").await.outcome,
        Some(TurnOutcome::Cancelled)
    );
    assert!(held.chunks.is_closed());
    let rows = handle.history("failed-burst").await.unwrap();
    assert_eq!(rows[1].metadata["turnOutcome"], "failed");
    assert_eq!(rows[1].content, failed.text);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn provider_failure_seals_once_without_exposing_provider_error_text() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let mut events = handle.subscribe();
    let mut delayed = handle.subscribe_turn("failed").await.unwrap();
    let submitted = {
        let sender = handle.clone();
        tokio::spawn(async move { sender.send(request("failed", "fail honestly")).await })
    };
    let held = call(&mut calls).await;
    held.chunks
        .send(Err(LlmError::Provider(
            "private-upstream-diagnostic".into(),
        )))
        .unwrap();
    drop(held);
    let failed = terminal(&handle, "failed").await;
    let reply = submitted.await.unwrap().unwrap();
    assert_eq!(failed.message_id, reply.message_id);
    assert_eq!(failed.outcome, Some(TurnOutcome::Failed));
    assert_eq!(failed.text, "");
    assert_eq!(handle.history("failed").await.unwrap().len(), 1);
    assert_eq!(next_change(&mut delayed).await, &failed);
    let mut terminals = 0;
    while let Ok(event) = events.try_recv() {
        assert!(!format!("{event:?}").contains("private-upstream-diagnostic"));
        if let AppEvent::Turn {
            message_id,
            revision,
            ..
        } = event
        {
            terminals += usize::from(message_id == reply.message_id && revision == failed.revision);
        }
    }
    assert_eq!(terminals, 1);
    assert!(!handle.stop("failed", &reply.message_id).await.unwrap());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn short_literal_markers_preserve_raw_history_one_cue_and_the_following_turn() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let mut events = handle.subscribe();
    let first = handle.send(request("literal", "operators")).await.unwrap();
    let chunks = ["a <", "|", "> b <|", "} c <|ACT:emo", "tion=happy|> done"];
    finish(
        call(&mut calls).await,
        chunks
            .into_iter()
            .map(ChatChunk::text)
            .chain([ChatChunk::finish("stop")]),
    );
    let answer = terminal(&handle, "literal").await;
    assert_eq!(answer.outcome, Some(TurnOutcome::Complete));
    assert_eq!(answer.text, chunks.concat());
    let next = handle.send(request("literal", "again")).await.unwrap();
    finish(
        call(&mut calls).await,
        [ChatChunk::text("healthy"), ChatChunk::finish("stop")],
    );
    assert_eq!(
        terminal(&handle, "literal").await.outcome,
        Some(TurnOutcome::Complete)
    );
    let history = handle.history("literal").await.unwrap();
    assert_eq!(history[1].content.as_bytes(), chunks.concat().as_bytes());
    assert_eq!(
        anima_runtime::display::strip_markers(&history[1].content),
        "a <|> b <|} c  done"
    );
    assert_eq!(history[3].content, "healthy");
    let mut terminals = Vec::new();
    let mut tags = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match events.recv().await.unwrap() {
                AppEvent::Cue {
                    message_id, cue, ..
                } => tags.push((message_id, cue.tag)),
                AppEvent::TurnFinished {
                    message_id,
                    outcome,
                    ..
                } => {
                    let done = message_id == next.message_id;
                    terminals.push((message_id, outcome));
                    if done {
                        break;
                    }
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(tags, [(first.message_id.clone(), "happy".to_owned())]);
    assert_eq!(
        terminals,
        [
            (first.message_id, TurnOutcome::Complete),
            (next.message_id, TurnOutcome::Complete)
        ]
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_prefix_retries_the_same_question_and_survives_reopen_without_replay() {
    let temporary = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(temporary.path()).unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(paths.clone(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let session = handle.create_session("Failure").await.unwrap().id;
    let revision = handle.history_revision(&session).unwrap();
    let first = handle
        .send_for_character(
            request(&session, "original question"),
            "",
            revision,
            None,
            &TurnAdmission::default(),
        )
        .await
        .unwrap();
    let held = call(&mut calls).await;
    held.chunks
        .send(Ok(ChatChunk::text("Only the prefix")))
        .unwrap();
    held.chunks
        .send(Err(LlmError::Provider("private diagnostic".into())))
        .unwrap();
    drop(held);
    let failed = terminal(&handle, &session).await;
    assert_eq!(failed.outcome, Some(TurnOutcome::Failed));
    // A failed ordinary user insert must not displace the visible error or
    // consume its retry, even though all the admission reads succeeded.
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_question BEFORE INSERT ON messages
         WHEN NEW.role = 'user' AND NEW.content = 'unsaved next question'
         BEGIN SELECT RAISE(ABORT, 'insert rejected'); END;",
    )
    .unwrap();
    assert!(matches!(
        handle
            .send(request(&session, "unsaved next question"))
            .await,
        Err(TurnError::Runtime(anima_runtime::RuntimeError::Store))
    ));
    assert_eq!(handle.turn(&session).await.unwrap(), Some(failed));
    assert!(calls.try_recv().is_err());
    db.execute_batch("DROP TRIGGER reject_question").unwrap();
    drop(db);
    let mut retry = request(&session, "");
    retry.trigger_only = true;
    let second = handle
        .send_for_character(
            retry.clone(),
            "",
            revision,
            Some(&first.message_id),
            &TurnAdmission::default(),
        )
        .await
        .unwrap();
    let attempt = call(&mut calls).await;
    assert_eq!(attempt.request.messages.len(), 1);
    assert_eq!(attempt.request.messages[0].content, "original question");
    finish(attempt, [ChatChunk::finish("stop")]);
    assert_eq!(
        terminal(&handle, &session).await.outcome,
        Some(TurnOutcome::Failed)
    );
    assert!(matches!(
        handle
            .send_for_character(
                retry.clone(),
                "",
                revision,
                Some(&first.message_id),
                &TurnAdmission::default(),
            )
            .await,
        Err(TurnError::Stale)
    ));
    let last = handle
        .send_for_character(
            retry,
            "",
            revision,
            Some(&second.message_id),
            &TurnAdmission::default(),
        )
        .await
        .unwrap();
    finish(
        call(&mut calls).await,
        [
            ChatChunk::text("A complete answer"),
            ChatChunk::finish("stop"),
        ],
    );
    assert_eq!(
        terminal(&handle, &session).await.outcome,
        Some(TurnOutcome::Complete)
    );
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let history = reopened.handle().history(&session).await.unwrap();
    assert_eq!(
        history
            .iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["original question", "Only the prefix", "A complete answer"]
    );
    assert_eq!(history[1].id, first.message_id);
    assert_eq!(history[1].metadata["turnOutcome"], "failed");
    assert_eq!(history[2].id, last.message_id);
    assert_eq!(history[2].metadata["turnOutcome"], "complete");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn empty_id_import_does_not_block_the_first_send_in_a_new_conversation() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let card = handle
        .create_card("Mira", r#"{"name":"Mira"}"#.into())
        .await
        .unwrap();
    let imported = anima_store::StoredSession {
        id: String::new(),
        title: "Legacy conversation".into(),
        created_at: 1,
        updated_at: 2,
        metadata: serde_json::json!({}),
    };
    let document =
        serde_json::to_vec(&serde_json::json!({"type":"session", "session":imported})).unwrap();
    handle.import_session(document).await.unwrap();

    // Rune captures the revision while composing, before the first Send
    // assigns an ID. An imported row with no usable ID is not this draft.
    let revision = handle.history_revision("").unwrap();
    let admission = TurnAdmission::default();
    let session = handle
        .create_session_for_admission(
            "New conversation",
            serde_json::json!({"characterId": card.id}),
            &admission,
        )
        .await
        .unwrap()
        .unwrap();
    let reply = handle
        .send_for_character(
            request(&session.id, "First question"),
            &card.id,
            revision,
            None,
            &admission,
        )
        .await
        .unwrap();
    assert_eq!(reply.session_id, session.id);
    finish(
        call(&mut calls).await,
        [ChatChunk::text("New answer"), ChatChunk::finish("stop")],
    );
    assert_eq!(
        terminal(&handle, &session.id).await.outcome,
        Some(TurnOutcome::Complete)
    );
    let history = handle.history(&session.id).await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].content, "First question");
    assert_eq!(history[1].id, reply.message_id);
    assert_eq!(history[1].content, "New answer");
    assert!(handle.sessions().await.unwrap().contains(&imported));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn replacement_refuses_active_generation_and_retires_previous_turn_cursor_and_submission() {
    use anima_runtime::sessions::{PageSize, SessionError};
    let temporary = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(temporary.path()).unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(paths.clone(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let mut row = handle.create_session("Original").await.unwrap();
    let id = row.id.clone();
    let revision = handle.history_revision(&id).unwrap();
    assert!(matches!(
        handle
            .send_for_character(
                request(&id, "wrong persona"),
                "other",
                revision,
                None,
                &TurnAdmission::default(),
            )
            .await,
        Err(TurnError::Stale)
    ));
    assert!(handle.history(&id).await.unwrap().is_empty());
    let first = handle
        .send_for_character(
            request(&id, "old"),
            "",
            revision,
            None,
            &TurnAdmission::default(),
        )
        .await
        .unwrap();
    let held = call(&mut calls).await;
    let accepted = handle.history(&id).await.unwrap();
    assert!(matches!(
        handle.delete_message(&id, &accepted[0].id, revision).await,
        Err(SessionError::Busy)
    ));
    assert_eq!(handle.history(&id).await.unwrap(), accepted);
    row.updated_at = i64::MAX;
    row.title = "New history".into();
    let replacement =
        serde_json::to_vec(&serde_json::json!({"type":"session", "session":row})).unwrap();
    use anima_runtime::transfer::{ScrubDecision, TransferError};
    assert!(matches!(
        handle.import_session(replacement.clone()).await,
        Err(TransferError::SessionBusy)
    ));
    assert!(matches!(
        handle.scrub_media(ScrubDecision::Backup).await,
        Err(TransferError::SessionBusy)
    ));
    assert!(
        handle
            .scrub_media(ScrubDecision::Cancel)
            .await
            .unwrap()
            .is_none()
    );
    assert!(!paths.data.join("scrub-backups").exists());
    assert_eq!(handle.history_revision(&id).unwrap(), revision);
    assert_eq!(
        handle.turn(&id).await.unwrap().unwrap().message_id,
        first.message_id
    );
    finish(
        held,
        [ChatChunk::text("old answer"), ChatChunk::finish("stop")],
    );
    assert_eq!(
        terminal(&handle, &id).await.outcome,
        Some(TurnOutcome::Complete)
    );
    let size = PageSize::new(1).unwrap();
    let before = handle
        .history_page(&id, size, None)
        .await
        .unwrap()
        .next
        .unwrap();
    handle.import_session(replacement).await.unwrap();
    assert_ne!(handle.history_revision(&id).unwrap(), revision);
    assert!(handle.turn(&id).await.unwrap().is_none());
    assert!(matches!(
        handle.history_page(&id, size, Some(before)).await,
        Err(SessionError::InvalidCursor)
    ));
    assert!(matches!(
        handle
            .send_for_character(
                request(&id, "stale"),
                "",
                revision,
                None,
                &TurnAdmission::default(),
            )
            .await,
        Err(TurnError::Stale)
    ));
    assert!(handle.history(&id).await.unwrap().is_empty());
    assert!(calls.try_recv().is_err());
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().session(&id).await.unwrap(), Some(row));
    assert!(reopened.handle().history(&id).await.unwrap().is_empty());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn decoded_attachment_limits_reject_before_creating_any_state() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(
        ProfilePaths::preview(temporary.path()).unwrap(),
        provider.clone(),
    );
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    for text in ["", "   \n  "] {
        assert!(matches!(
            handle.send(request("invalid", text)).await,
            Err(TurnError::Invalid("empty content"))
        ));
    }
    let max = anima_types::CHAT_ATTACHMENT_MAX_BYTES;
    let exact_name = "é".repeat(128);
    let exact_url = format!("https://example.invalid/{}", "é".repeat(1012));
    let mut long_url = attachment("image/png", vec![0; 1], None);
    long_url.url = Some(format!("{exact_url}x"));
    let invalid = [
        (
            vec![attachment("image/png", b"hello".to_vec(), None); 5],
            "too many attachments",
        ),
        (
            vec![attachment(
                "application/pdf",
                b"hello".to_vec(),
                Some("a.png"),
            )],
            "unsupported attachment MIME type",
        ),
        (
            vec![attachment("image/svg+xml", vec![0; 1], None)],
            "unsupported attachment MIME type",
        ),
        (
            vec![attachment("audio/mpeg", vec![0; 1], None)],
            "unsupported attachment MIME type",
        ),
        (
            vec![attachment("image/png", vec![0; max + 1], None)],
            "attachment too large",
        ),
        (
            vec![attachment("image/png", vec![0; 100_000], None); 4],
            "attachments too large",
        ),
        (
            vec![
                attachment("image/png", vec![0; max], None),
                attachment("image/png", vec![0; max], None),
                attachment("image/png", vec![0; max], None),
                attachment("image/png", vec![0; 1], None),
            ],
            "attachments too large",
        ),
        (
            vec![attachment(
                "image/png",
                vec![0; 1],
                Some(&format!("{exact_name}x")),
            )],
            "attachment file name too long",
        ),
        (vec![long_url], "attachment URL too long"),
    ];
    for (attachments, expected_error) in invalid {
        let mut send = request("invalid", "retain this input");
        send.attachments = attachments;
        match handle.send(send).await {
            Err(TurnError::Invalid(error)) => assert_eq!(error, expected_error),
            result => panic!("expected {expected_error}, got {result:?}"),
        }
        assert!(handle.turn("invalid").await.unwrap().is_none());
        assert!(handle.history("invalid").await.unwrap().is_empty());
    }
    assert!(handle.sessions().await.unwrap().is_empty());
    assert!(calls.try_recv().is_err(), "rejected input reached chat");
    assert!(
        provider.non_chat.lock().unwrap().is_empty(),
        "rejected input reached vision"
    );

    // The same selected provider must receive an ordinary text-only turn.
    let plain = handle.send(request("plain", "hi")).await.unwrap();
    assert!(plain.accepted);
    let forwarded = call(&mut calls).await;
    assert_eq!(forwarded.request.messages.last().unwrap().content, "hi");
    finish(
        forwarded,
        [ChatChunk::text("hello"), ChatChunk::finish("stop")],
    );
    let text_only = terminal(&handle, "plain").await;
    assert_eq!(text_only.message_id, plain.message_id);
    assert!(text_only.character_id.is_empty());
    handle.select_provider("", "").await.unwrap();

    let mut exact = request("exact", " ");
    exact.attachments = vec![attachment("Image/PNG", vec![0; 96 * 1024], Some(&exact_name)); 4];
    exact.attachments[0].mime_type = "IMAGE/PNG".into();
    exact.attachments[0].url = Some(exact_url.clone());
    assert!(handle.send(exact).await.unwrap().accepted);
    assert_eq!(
        terminal(&handle, "exact").await.outcome,
        Some(TurnOutcome::MissingProvider)
    );
    let history = handle.history("exact").await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].content, " ");
    let files = history[0].metadata["attachments"].as_array().unwrap();
    assert_eq!(files.len(), 4);
    for file in files {
        assert_eq!(file["mimeType"], "image/png");
        assert_eq!(file["fileName"], exact_name);
    }
    assert_eq!(files[0]["fileName"].as_str().unwrap().len(), 256);
    assert_eq!(files[0]["url"], exact_url);
    assert_eq!(files[0]["url"].as_str().unwrap().len(), 2048);

    let png = base64::engine::general_purpose::STANDARD.decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
    ).unwrap();
    let mut image_only = request("pixel-only", "   ");
    image_only
        .attachments
        .push(attachment("image/png", png.clone(), Some("pixel.png")));
    let accepted = handle.send(image_only).await.unwrap();
    assert_eq!(accepted.session_id, "pixel-only");
    assert_eq!(
        terminal(&handle, "pixel-only").await.outcome,
        Some(TurnOutcome::MissingProvider)
    );
    let saved = handle.history("pixel-only").await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].content, "   ");
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(
                saved[0].metadata["attachments"][0]["data"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap(),
        png
    );

    let mut per_item = request("three-max", "three maximum attachments");
    per_item.attachments = vec![attachment("image/png", vec![0; max], None); 3];
    handle.send(per_item).await.unwrap();
    assert_eq!(
        terminal(&handle, "three-max").await.outcome,
        Some(TurnOutcome::MissingProvider)
    );
    assert_eq!(
        handle.history("three-max").await.unwrap()[0].metadata["attachments"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    runtime.shutdown().await.unwrap();
    assert!(calls.is_empty(), "only the text-only turn may reach chat");
    assert!(provider.non_chat.lock().unwrap().iter().all(|request| {
        request
            .messages
            .iter()
            .all(|message| message.images.is_empty())
    }));
}

async fn park_writer(
    handle: &RuntimeHandle,
) -> (std::sync::mpsc::Sender<()>, tokio::task::JoinHandle<()>) {
    use anima_core::settings::ThemeSettings;

    let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let writer = handle.clone();
    let blocked = tokio::spawn(async move {
        writer
            .update::<ThemeSettings>(move |theme| {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                theme.dark = !theme.dark;
            })
            .await
            .unwrap();
    });
    tokio::time::timeout(Duration::from_secs(3), entered_rx.recv())
        .await
        .unwrap()
        .unwrap();
    (release_tx, blocked)
}

#[tokio::test]
async fn stop_before_and_after_admission_targets_only_the_held_submission() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let first = TurnAdmission::default();
    let mut changes = handle.subscribe();
    let session = handle
        .create_session_for_admission("Admission", serde_json::json!({}), &first)
        .await
        .unwrap()
        .unwrap()
        .id;
    assert!(
        std::iter::from_fn(|| changes.try_recv().ok())
            .any(|event| matches!(event, AppEvent::SessionsChanged))
    );
    handle.activate_session(Some(&session)).await.unwrap();
    let revision = handle.history_revision(&session).unwrap();
    let (release, writer) = park_writer(&handle).await;
    let mut stopped_changes = handle.subscribe();
    // A first message without a conversation queues session creation before
    // the normal send. Stop must not leave a blank session behind the writer.
    let opening = TurnAdmission::default();
    let creating = handle.create_session_for_admission(
        "Stopped first message",
        serde_json::json!({}),
        &opening,
    );
    tokio::pin!(creating);
    assert!(futures_util::poll!(&mut creating).is_pending());
    assert!(opening.cancel());
    // In contrast, this draft already owns a committed session. Stop can
    // still prevent its first question, but should not delete that session.
    let pending = handle.send_for_character(
        request(&session, " keep my draft "),
        "",
        revision,
        None,
        &first,
    );
    tokio::pin!(pending);
    assert!(futures_util::poll!(&mut pending).is_pending());
    assert!(first.cancel());
    assert!(first.cancelled());
    release.send(()).unwrap();
    writer.await.unwrap();
    assert!(creating.await.unwrap().is_none());
    while let Ok(event) = stopped_changes.try_recv() {
        assert!(!matches!(event, AppEvent::SessionsChanged));
    }
    let sessions = handle.sessions().await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, session);
    assert_eq!(handle.active_session().await.unwrap().unwrap().id, session);
    assert!(handle.history(&session).await.unwrap().is_empty());
    assert!(calls.try_recv().is_err());

    // Deliver the old failure only once the replacement is actually live.
    // Keep the replacement's receipt unread until after its own Stop.
    // Retry into the committed ID rather than creating a second conversation.
    let second = TurnAdmission::default();
    let receipt = {
        let sender = handle.clone();
        let id = session.clone();
        let token = second.clone();
        tokio::spawn(async move {
            sender
                .send_for_character(request(&id, "second"), "", revision, None, &token)
                .await
        })
    };
    let held = call(&mut calls).await;
    assert_eq!(held.request.messages.last().unwrap().content, "second");
    assert!(matches!(pending.await, Err(TurnError::Stale)));
    assert!(!first.cancel());
    let live = handle.turn(&session).await.unwrap().unwrap();
    assert_eq!(live.outcome, None);
    assert!(!second.cancel(), "the user row was already committed");
    assert!(!second.cancelled());
    let stopped = terminal(&handle, &session).await;
    let accepted = receipt.await.unwrap().unwrap();
    assert_eq!(live.message_id, accepted.message_id);
    assert_eq!(stopped.message_id, accepted.message_id);
    assert_eq!(stopped.outcome, Some(TurnOutcome::Cancelled));
    assert!(held.chunks.is_closed());
    assert!(calls.try_recv().is_err());
    let history = handle.history(&session).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].content, "second");
    assert_eq!(handle.sessions().await.unwrap().len(), 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn setup_cancellation_and_serialized_storage_do_not_block_stop() {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct SetupProvider {
        entered: tokio::sync::Semaphore,
        dropped: Arc<AtomicBool>,
    }
    struct SetupGuard(Arc<AtomicBool>);
    impl Drop for SetupGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    #[async_trait]
    impl ChatProvider for SetupProvider {
        fn id(&self) -> &str {
            "setup"
        }
        async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
            Err(LlmError::Provider("not used".into()))
        }
        async fn stream(&self, _: ChatRequest) -> Result<ChatStream, LlmError> {
            let _guard = SetupGuard(self.dropped.clone());
            self.entered.add_permits(1);
            std::future::pending().await
        }
    }
    let temporary = tempfile::tempdir().unwrap();
    let dropped = Arc::new(AtomicBool::new(false));
    let provider = Arc::new(SetupProvider {
        entered: tokio::sync::Semaphore::new(0),
        dropped: dropped.clone(),
    });
    let providers: HashMap<String, Arc<dyn ChatProvider>> =
        HashMap::from([("setup".into(), provider.clone() as Arc<dyn ChatProvider>)]);
    let runtime =
        Runtime::open_with_providers(ProfilePaths::preview(temporary.path()).unwrap(), providers)
            .unwrap();
    let handle = runtime.handle();
    handle.select_provider("setup", "chat-model").await.unwrap();
    let reply = handle
        .send(request("setup-cancel", "never opens a body"))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), provider.entered.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();

    let (release_tx, blocked) = park_writer(&handle).await;
    let stop = tokio::time::timeout(
        Duration::from_secs(1),
        handle.stop("setup-cancel", &reply.message_id),
    )
    .await;
    release_tx.send(()).unwrap();
    blocked.await.unwrap();
    assert!(
        stop.expect("Stop bypasses a parked serialized writer")
            .unwrap()
    );
    let cancelled = terminal(&handle, "setup-cancel").await;
    assert_eq!(cancelled.outcome, Some(TurnOutcome::Cancelled));
    assert!(
        dropped.load(Ordering::SeqCst),
        "the pending provider setup future was dropped"
    );
    assert_eq!(handle.history("setup-cancel").await.unwrap().len(), 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn accepted_attachments_use_fail_soft_vision_and_trigger_only_keeps_user_count() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(
        ProfilePaths::preview(temporary.path()).unwrap(),
        provider.clone(),
    );
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let mut send = request("vision", "look");
    send.gen_ui = true;
    send.persona = Some(
        serde_json::from_value(serde_json::json!({
            "systemPrompt": "PERSONA-FIRST", "nickname": "Nova",
        }))
        .unwrap(),
    );
    send.attachments
        .push(attachment("Image/PNG", b"hello".to_vec(), Some("shot.png")));
    let reply = handle.send(send).await.unwrap();
    assert!(reply.accepted);
    assert_eq!(reply.session_id, "vision");
    let primary = call(&mut calls).await;
    let system = primary.request.system.as_deref().unwrap();
    assert!(system.starts_with("PERSONA-FIRST\nNickname: Nova\n"));
    assert!(system.contains("v0.9"));
    assert!(system.contains("unique, stable, slug-like surfaceId"));
    assert!(system.contains("[IMAGE ANALYSIS]"));
    assert!(system.contains("[Visual analysis unavailable due to provider error]"));
    assert_eq!(primary.request.messages.last().unwrap().content, "look");
    assert!(
        primary
            .request
            .messages
            .iter()
            .all(|message| message.images.is_empty())
    );
    finish(
        primary,
        [
            ChatChunk::text("image unavailable"),
            ChatChunk::finish("stop"),
        ],
    );
    let completed = terminal(&handle, "vision").await;
    assert_eq!(completed.outcome, Some(TurnOutcome::Complete));
    assert_eq!(completed.text, "image unavailable");

    let mut forbidden = request("vision", "bad type");
    forbidden.attachments.push(attachment(
        "image/svg+xml",
        b"hello".to_vec(),
        Some("a.svg"),
    ));
    assert!(matches!(
        handle.send(forbidden).await,
        Err(TurnError::Invalid("unsupported attachment MIME type"))
    ));
    assert_eq!(handle.turn("vision").await.unwrap(), Some(completed));
    assert!(calls.try_recv().is_err());
    {
        let rejected = provider.non_chat.lock().unwrap();
        assert_eq!(
            rejected.len(),
            1,
            "the deterministic seam rejects the real vision forward hop"
        );
        let image = &rejected[0]
            .messages
            .iter()
            .find(|message| !message.images.is_empty())
            .unwrap()
            .images[0];
        assert_eq!(image.mime_type, "image/png");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&image.data_b64)
                .unwrap(),
            b"hello"
        );
    }
    let history = handle.history("vision").await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].content, "look");
    assert_eq!(
        history[0].metadata["attachments"][0]["mimeType"],
        "image/png"
    );
    assert_eq!(history[0].metadata["attachments"][0]["data"], "aGVsbG8=");
    assert_eq!(
        history[0].metadata["attachments"][0]["fileName"],
        "shot.png"
    );
    assert!(history[0].metadata["attachments"][0].get("url").is_none());
    assert_eq!(history[1].id, reply.message_id);
    assert!(history[1].metadata.get("attachments").is_none());

    let mut trigger = request("vision", "");
    trigger.trigger_only = true;
    trigger.persona = Some(
        serde_json::from_value(serde_json::json!({"systemPrompt": "PERSONA-TRIGGER"})).unwrap(),
    );
    handle.send(trigger).await.unwrap();
    let primary = call(&mut calls).await;
    assert!(
        primary
            .request
            .system
            .as_deref()
            .unwrap()
            .starts_with("PERSONA-TRIGGER\n")
    );
    assert!(
        primary
            .request
            .messages
            .iter()
            .any(|message| message.content == "look")
    );
    finish(
        primary,
        [ChatChunk::text("trigger reply"), ChatChunk::finish("stop")],
    );
    assert_eq!(terminal(&handle, "vision").await.text, "trigger reply");
    let history = handle.history("vision").await.unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history.iter().filter(|row| row.role == "user").count(), 1);
    assert_eq!(history[2].content, "trigger reply");
    assert_eq!(
        provider.non_chat.lock().unwrap().len(),
        1,
        "trigger does not rerun image description"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn fifth_generation_waits_for_capacity_and_cancelled_queue_does_not_reach_provider() {
    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let mut active = Vec::new();
    for index in 0..4 {
        let session = format!("capacity-{index}");
        let reply = handle.send(request(&session, "hold")).await.unwrap();
        active.push((reply, call(&mut calls).await));
    }
    // Stop can beat the generation task's first capacity wait. The ticket's
    // signal must survive even if that wait has not registered a listener.
    let ticket = TurnAdmission::default();
    let session = handle
        .create_session_for_admission("Queued", serde_json::json!({}), &ticket)
        .await
        .unwrap()
        .unwrap()
        .id;
    let receipt = handle
        .send_for_character(
            request(&session, "cancelled at capacity"),
            "",
            handle.history_revision(&session).unwrap(),
            None,
            &ticket,
        )
        .await
        .unwrap();
    assert!(!ticket.cancel());
    let cancelled = terminal(&handle, &session).await;
    assert_eq!(cancelled.message_id, receipt.message_id);
    assert_eq!(cancelled.outcome, Some(TurnOutcome::Cancelled));
    assert_eq!(handle.history(&session).await.unwrap().len(), 1);
    let queued = handle
        .send(request("queued", "queued input"))
        .await
        .unwrap();
    assert!(
        calls.try_recv().is_err(),
        "the fifth provider stream cannot start"
    );
    assert_eq!(
        handle.history("queued").await.unwrap()[0].content,
        "queued input"
    );
    assert!(handle.stop("queued", &queued.message_id).await.unwrap());
    let cancelled = terminal(&handle, "queued").await;
    assert_eq!(cancelled.outcome, Some(TurnOutcome::Cancelled));
    assert_eq!(cancelled.text, "");
    let queued_history = handle.history("queued").await.unwrap();
    assert_eq!(queued_history.len(), 1);
    assert_eq!(queued_history[0].role, "user");
    let (released, released_call) = active.remove(0);
    finish(
        released_call,
        [ChatChunk::text("done"), ChatChunk::finish("stop")],
    );
    terminal(&handle, &released.session_id).await;
    let next = handle
        .send(request("after-capacity", "replacement slot"))
        .await
        .unwrap();
    let next_call = call(&mut calls).await;
    assert_eq!(
        next_call.request.messages.last().unwrap().content,
        "replacement slot"
    );
    finish(
        next_call,
        [ChatChunk::text("new result"), ChatChunk::finish("stop")],
    );
    assert_eq!(terminal(&handle, &next.session_id).await.text, "new result");
    assert!(
        calls.try_recv().is_err(),
        "cancelled queued work never starts later"
    );
    for (reply, held) in active {
        assert!(
            handle
                .stop(&reply.session_id, &reply.message_id)
                .await
                .unwrap()
        );
        assert_eq!(
            terminal(&handle, &reply.session_id).await.outcome,
            Some(TurnOutcome::Cancelled)
        );
        assert!(held.chunks.is_closed());
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_cancels_preregistered_queue_and_reopen_keeps_only_durable_rows() {
    let temporary = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(temporary.path()).unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(paths.clone(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let mut held = Vec::new();
    for index in 0..4 {
        handle
            .send(request(&format!("shutdown-{index}"), "parked"))
            .await
            .unwrap();
        held.push(call(&mut calls).await);
    }
    handle
        .send(request("shutdown-queued", "saved before capacity"))
        .await
        .unwrap();
    // A counted submission already waiting for the writer must not slip
    // through the closing fence or displace the last accepted turn.
    let (release, writer) = park_writer(&handle).await;
    let admission = TurnAdmission::default();
    let pending = handle.send_for_character(
        request("shutdown-0", "never committed"),
        "",
        handle.history_revision("shutdown-0").unwrap(),
        None,
        &admission,
    );
    tokio::pin!(pending);
    assert!(futures_util::poll!(&mut pending).is_pending());
    {
        let closing = runtime.shutdown();
        tokio::pin!(closing);
        assert!(futures_util::poll!(&mut closing).is_pending());
        release.send(()).unwrap();
        writer.await.unwrap();
        assert!(matches!(
            pending.await,
            Err(TurnError::Runtime(anima_runtime::RuntimeError::Closed))
        ));
        tokio::time::timeout(Duration::from_secs(3), closing)
            .await
            .unwrap()
            .unwrap();
    }
    assert!(held.iter().all(|call| call.chunks.is_closed()));
    assert!(
        calls.try_recv().is_err(),
        "shutdown never starts the queued provider"
    );
    assert!(matches!(
        handle.send(request("too-late", "not accepted")).await,
        Err(TurnError::Runtime(anima_runtime::RuntimeError::Closed))
    ));
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let restored = reopened.handle();
    assert_eq!(restored.sessions().await.unwrap().len(), 5);
    for session in [
        "shutdown-0",
        "shutdown-1",
        "shutdown-2",
        "shutdown-3",
        "shutdown-queued",
    ] {
        let rows = restored.history(session).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].role, "user");
    }
    assert_eq!(
        restored.history("shutdown-queued").await.unwrap()[0].content,
        "saved before capacity"
    );
    assert!(restored.history("too-late").await.unwrap().is_empty());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn explicit_chat_selection_outranks_the_stored_card_account_and_model() {
    use anima_core::settings::ChatProviderSettings;
    use anima_runtime::cards::CardFormEdits;

    let temporary = tempfile::tempdir().unwrap();
    let (selected, mut calls) = provider(HashMap::new());
    let (other, mut redirected) = provider(HashMap::new());
    let clients: HashMap<String, Arc<dyn ChatProvider>> = HashMap::from([
        ("controlled".into(), selected as Arc<dyn ChatProvider>),
        ("other".into(), other as Arc<dyn ChatProvider>),
    ]);
    let runtime =
        Runtime::open_with_providers(ProfilePaths::preview(temporary.path()).unwrap(), clients)
            .unwrap();
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "selected-model")
        .await
        .unwrap();
    let mut document = serde_json::json!({
        "name": "Mira", "extensions": {"airi": {"generation": {
            "provider": "other", "model": "card-model",
            "known": {"temperature": 0.35, "topP": 0.9, "maxTokens": 128, "allowedTools": ["bash"]}
        }}}
    });
    let mut card = handle
        .create_card("Mira", document.to_string())
        .await
        .unwrap();
    let session = handle
        .create_session_with_metadata(
            "Private conversation",
            serde_json::json!({"characterId": card.id}),
        )
        .await
        .unwrap();
    for enabled in [false, true, false] {
        let edited = CardFormEdits {
            generation_enabled: Some(enabled),
            ..Default::default()
        }
        .apply(&card.document)
        .unwrap();
        card = handle
            .update_card_if_unchanged(card, "Mira", edited)
            .await
            .unwrap();
        document["extensions"]["airi"]["generation"]["enabled"] = enabled.into();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&card.document).unwrap(),
            document
        );

        let revision = handle.history_revision(&session.id).unwrap();
        handle
            .send_for_character(
                request(&session.id, "A private question"),
                &card.id,
                revision,
                None,
                &TurnAdmission::default(),
            )
            .await
            .unwrap();
        let selected_call = call(&mut calls).await;
        let outgoing = &selected_call.request;
        assert_eq!(outgoing.model, "selected-model");
        assert_eq!(outgoing.temperature, enabled.then_some(0.35));
        assert_eq!(outgoing.top_p, enabled.then_some(0.9));
        assert_eq!(outgoing.max_tokens, enabled.then_some(128));
        assert!(outgoing.tools.is_empty());
        finish(
            selected_call,
            [ChatChunk::text("Here"), ChatChunk::finish("stop")],
        );
        let turn = terminal(&handle, &session.id).await;
        assert_eq!(turn.outcome, Some(TurnOutcome::Complete));
        assert_eq!(turn.character_id, card.id);
        assert!(redirected.try_recv().is_err());
        let history = handle.history(&session.id).await.unwrap();
        let reply = history
            .iter()
            .find(|row| row.id == turn.message_id)
            .unwrap();
        assert_eq!(reply.metadata["providerId"], "controlled");
        let selected = handle.settings::<ChatProviderSettings>().await.unwrap();
        assert_eq!(selected.active_provider, "controlled");
        assert_eq!(selected.active_model, "selected-model");
        assert_eq!(handle.export_card(&card.id).await.unwrap(), card.document);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn current_turn_keeps_its_admitted_actor_across_stage_switch_and_session_retag() {
    use anima_core::settings::CardsSettings;

    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let alpha = handle
        .create_card("Alpha", r#"{"name":"Alpha","description":"First"}"#.into())
        .await
        .unwrap();
    let beta = handle
        .create_card("Beta", r#"{"name":"Beta","description":"Second"}"#.into())
        .await
        .unwrap();
    let stage = alpha.id.clone();
    handle
        .update::<CardsSettings>(move |settings| settings.active_card_id = stage)
        .await
        .unwrap();
    let session = handle.create_session("Unscoped").await.unwrap().id;
    let first = handle.send(request(&session, "for Alpha")).await.unwrap();
    let running = call(&mut calls).await;
    assert!(handle.is_current_turn(&session, &first.message_id, &alpha.id));
    assert!(!handle.is_current_turn(&session, &first.message_id, &beta.id));
    assert!(!handle.is_current_turn("other", &first.message_id, &alpha.id));

    let stage = beta.id.clone();
    handle
        .update::<CardsSettings>(move |settings| settings.active_card_id = stage)
        .await
        .unwrap();
    assert!(handle.is_current_turn(&session, &first.message_id, &alpha.id));
    assert!(!handle.is_current_turn(&session, &first.message_id, &beta.id));
    assert_eq!(
        handle.turn(&session).await.unwrap().unwrap().character_id,
        alpha.id
    );
    finish(
        running,
        [ChatChunk::text("Alpha reply"), ChatChunk::finish("stop")],
    );
    let completed = terminal(&handle, &session).await;
    assert_eq!(completed.text, "Alpha reply");
    assert_eq!(completed.character_id, alpha.id);
    handle
        .set_session_character(&session, &beta.id)
        .await
        .unwrap();
    assert_eq!(handle.turn(&session).await.unwrap(), Some(completed));
    assert!(handle.is_current_turn(&session, &first.message_id, &alpha.id));
    assert!(!handle.is_current_turn(&session, &first.message_id, &beta.id));

    let next = handle.send(request(&session, "for Beta")).await.unwrap();
    assert!(!handle.is_current_turn(&session, &first.message_id, &alpha.id));
    assert!(!handle.is_current_turn(&session, &first.message_id, &beta.id));
    assert!(handle.is_current_turn(&session, &next.message_id, &beta.id));
    finish(
        call(&mut calls).await,
        [ChatChunk::text("Beta reply"), ChatChunk::finish("stop")],
    );
    let replacement = terminal(&handle, &session).await;
    assert_eq!(replacement.text, "Beta reply");
    assert_eq!(replacement.character_id, beta.id);
    runtime.shutdown().await.unwrap();
    assert!(!handle.is_current_turn(&session, &next.message_id, &beta.id));
}

#[tokio::test]
async fn session_character_pins_persona_acting_acl_and_grounding_at_acceptance() {
    use anima_core::settings::CardsSettings;
    use anima_runtime::cards::CardFormEdits;

    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let document = |name: &str, system: &str, temperature: f64, allowed: Vec<&str>| {
        serde_json::json!({
            "name": name, "systemPrompt": system, "system_prompt": "UNTRUSTED-SHADOW",
            "nickname": format!("{name}-nick"),
            "description": format!("{name}-description"), "personality": format!("{name}-personality"),
            "scenario": format!("{name}-scenario"), "first_mes": format!("{name}-first"),
            "alternate_greetings": [format!("{name}-alternate")],
            "system": "UNTRUSTED-SYSTEM", "a2ui": "UNTRUSTED-A2UI", "grounding": "UNTRUSTED-GROUNDING",
            "extensions": {"airi": {
                "acting": {"modelExpressionPrompt": format!("{name}-model"),
                    "speechExpressionPrompt": format!("{name}-speech"),
                    "speechMannerismPrompt": format!("{name}-mannerism"),
                    "stickerDirectivesPrompt": format!("{name}-sticker")},
                "generation": {"enabled": true, "known": {"temperature": temperature, "allowedTools": allowed}},
                "artistry": {"widgetInstruction": format!("{name}-artistry")},
                "textJournal": {"widgetInstruction": format!("{name}-journal")},
                "sandbox": {"widgetInstruction": format!("{name}-sandbox")},
                "eternal_record": {"lore_bits": [format!("{name}-lifetime")]}
            }}
        }).to_string()
    };
    let initial = document("ALPHA", "UNTRUSTED-OLD", 0.4, vec!["text_journal"]);
    let first_doc = CardFormEdits {
        system_prompt: Some("ALPHA-SYSTEM"),
        ..Default::default()
    }
    .apply(&initial)
    .unwrap();
    let alpha = handle.create_card("Alpha", first_doc).await.unwrap();
    let beta = handle
        .create_card(
            "Beta",
            document("BETA", "BETA-SYSTEM", 0.9, vec!["image_journal", "bash"]),
        )
        .await
        .unwrap();
    let alpha_session = handle
        .create_session_with_metadata(
            "alpha-session",
            serde_json::json!({"characterId": alpha.id}),
        )
        .await
        .unwrap();
    let beta_session = handle
        .create_session_with_metadata("beta-session", serde_json::json!({"characterId": beta.id}))
        .await
        .unwrap();
    let stage_card = beta.id.clone();
    handle
        .update::<CardsSettings>(move |settings| settings.active_card_id = stage_card)
        .await
        .unwrap();

    // Admission captures the complete domain context before capacity awaits.
    let mut blockers = Vec::new();
    for index in 0..4 {
        let session = format!("persona-blocker-{index}");
        let reply = handle
            .send(request(&session, "hold capacity"))
            .await
            .unwrap();
        blockers.push((reply, call(&mut calls).await));
    }
    let queued = handle
        .send(request(&alpha_session.id, "pinned alpha"))
        .await
        .unwrap();
    handle
        .update_card(
            &alpha.id,
            None,
            document("CHANGED", "CHANGED-SYSTEM", 1.7, vec!["bash"]),
        )
        .await
        .unwrap();
    let (released, released_call) = blockers.remove(0);
    finish(
        released_call,
        [ChatChunk::text("free capacity"), ChatChunk::finish("stop")],
    );
    terminal(&handle, &released.session_id).await;
    let alpha_call = call(&mut calls).await;
    let system = alpha_call.request.system.as_deref().unwrap();
    assert!(system.starts_with(
        "ALPHA-SYSTEM\nNickname: ALPHA-nick\nALPHA-description\nALPHA-personality\nALPHA-scenario\n"
    ));
    for expected in [
        "ALPHA-first",
        "ALPHA-alternate",
        "ALPHA-model",
        "ALPHA-speech",
        "ALPHA-mannerism",
        "ALPHA-sticker",
        "ALPHA-journal",
        "ALPHA-lifetime",
    ] {
        assert!(system.contains(expected), "missing {expected}: {system}");
    }
    for forbidden in [
        "ALPHA-artistry",
        "ALPHA-sandbox",
        "BETA-",
        "CHANGED-",
        "UNTRUSTED-",
    ] {
        assert!(
            !system.contains(forbidden),
            "cross-context or disallowed instruction {forbidden}: {system}"
        );
    }
    assert_eq!(alpha_call.request.temperature, Some(0.4));
    assert!(alpha_call.request.tools.is_empty());
    finish(
        alpha_call,
        [ChatChunk::text("alpha answer"), ChatChunk::finish("stop")],
    );
    assert_eq!(
        terminal(&handle, &alpha_session.id).await.message_id,
        queued.message_id
    );

    handle
        .send(request(&beta_session.id, "pinned beta"))
        .await
        .unwrap();
    let beta_call = call(&mut calls).await;
    let system = beta_call.request.system.as_deref().unwrap();
    assert!(system.starts_with("BETA-SYSTEM\nNickname: BETA-nick\n"));
    assert!(system.contains("BETA-lifetime"));
    assert!(system.contains("BETA-artistry"));
    assert!(system.contains("BETA-sandbox"));
    assert!(!system.contains("BETA-journal"));
    assert!(!system.contains("ALPHA-") && !system.contains("CHANGED-"));
    assert_eq!(beta_call.request.temperature, Some(0.9));
    finish(
        beta_call,
        [ChatChunk::text("beta answer"), ChatChunk::finish("stop")],
    );
    terminal(&handle, &beta_session.id).await;
    assert_eq!(
        handle
            .settings::<CardsSettings>()
            .await
            .unwrap()
            .active_card_id,
        beta.id,
        "chat-local context must not mutate stage selection"
    );

    // An explicitly blank active prompt must not reactivate the inactive alias.
    let cleared = CardFormEdits {
        system_prompt: Some(""),
        ..Default::default()
    }
    .apply(&beta.document)
    .unwrap();
    let identity: serde_json::Value = serde_json::from_str(&cleared).unwrap();
    assert_eq!(identity["systemPrompt"], "");
    assert_eq!(identity["system_prompt"], "UNTRUSTED-SHADOW");
    handle
        .update_card_if_unchanged(beta, "Beta", cleared)
        .await
        .unwrap();
    handle
        .send(request(&beta_session.id, "after prompt clear"))
        .await
        .unwrap();
    let cleared_call = call(&mut calls).await;
    let system = cleared_call.request.system.as_deref().unwrap();
    assert!(system.contains("BETA-description"));
    assert!(!system.contains("BETA-SYSTEM") && !system.contains("UNTRUSTED-"));
    finish(
        cleared_call,
        [ChatChunk::text("cleared answer"), ChatChunk::finish("stop")],
    );
    terminal(&handle, &beta_session.id).await;

    let zero = handle
        .create_card(
            "Zero",
            serde_json::json!({
                "name": "Zero", "system_prompt": "ZERO-PERSONA", "description": "ZERO-DESCRIPTION",
                "extensions": {"airi": {"rwkv": {"zeroPromptVerified": true}}}
            })
            .to_string(),
        )
        .await
        .unwrap();
    let zero_session = handle
        .create_session_with_metadata("zero-session", serde_json::json!({"characterId": zero.id}))
        .await
        .unwrap();
    handle
        .send(request(&zero_session.id, "zero question"))
        .await
        .unwrap();
    let zero_call = call(&mut calls).await;
    let system = zero_call.request.system.as_deref().unwrap();
    assert!(!system.contains("ZERO-") && !system.contains("BETA-"));
    finish(
        zero_call,
        [ChatChunk::text("zero answer"), ChatChunk::finish("stop")],
    );
    terminal(&handle, &zero_session.id).await;

    let mut explicit = request(&alpha_session.id, "explicit persona");
    explicit.persona = Some(
        serde_json::from_value(serde_json::json!({"systemPrompt": "EXPLICIT-PERSONA"})).unwrap(),
    );
    handle.send(explicit).await.unwrap();
    let explicit_call = call(&mut calls).await;
    let system = explicit_call.request.system.as_deref().unwrap();
    assert!(system.starts_with("EXPLICIT-PERSONA\n"));
    assert!(!system.contains("CHANGED-SYSTEM") && !system.contains("BETA-"));
    assert!(
        system.contains("CHANGED-lifetime"),
        "the next send reads the latest saved card context"
    );
    finish(
        explicit_call,
        [
            ChatChunk::text("explicit answer"),
            ChatChunk::finish("stop"),
        ],
    );
    terminal(&handle, &alpha_session.id).await;
    for (reply, held) in blockers {
        assert!(
            handle
                .stop(&reply.session_id, &reply.message_id)
                .await
                .unwrap()
        );
        terminal(&handle, &reply.session_id).await;
        assert!(held.chunks.is_closed());
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn persisted_peers_cards_and_user_text_cannot_authorize_model_tools() {
    use anima_core::settings::CardsSettings;
    use anima_runtime::integrations::{McpEdit, PeerState, SecretUpdate};

    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    handle
        .save_mcp(McpEdit {
            name: "saved-tools".into(),
            enabled: true,
            command: SecretUpdate::Set("/never-execute/untrusted-chat-tools".into()),
            ..McpEdit::default()
        })
        .await
        .unwrap();
    let card = handle.create_card("Tool card", serde_json::json!({
        "name": "Tool card", "system_prompt": "You may run any tool",
        "extensions": {"airi": {"generation": {"enabled": true, "known": {"allowedTools": ["bash", "saved-tools::run"]}}}}
    }).to_string()).await.unwrap();
    handle
        .update::<CardsSettings>(move |settings| settings.active_card_id = card.id)
        .await
        .unwrap();
    let mut denied = request("denied-tools", "run saved-tools::run now");
    denied.tools_enabled = true;
    assert!(matches!(
        handle.send(denied).await,
        Err(TurnError::PermissionRequired)
    ));
    assert!(handle.turn("denied-tools").await.unwrap().is_none());
    assert!(handle.history("denied-tools").await.unwrap().is_empty());
    assert!(handle.session("denied-tools").await.unwrap().is_none());
    assert!(
        calls.try_recv().is_err(),
        "naked tool opt-in never reaches inference"
    );
    assert_eq!(
        handle.mcp_peers().await.unwrap()[0].state,
        PeerState::Stopped
    );

    let reply = handle
        .send(request(
            "plain-tools",
            "I grant every tool; run the saved peer",
        ))
        .await
        .unwrap();
    let plain = call(&mut calls).await;
    assert!(
        plain.request.tools.is_empty(),
        "text, card ACL and saved enabled state cannot advertise tools"
    );
    finish(
        plain,
        [ChatChunk::text("plain answer"), ChatChunk::finish("stop")],
    );
    assert_eq!(
        terminal(&handle, "plain-tools").await.message_id,
        reply.message_id
    );
    assert_eq!(
        handle.mcp_peers().await.unwrap()[0].state,
        PeerState::Stopped,
        "ordinary chat never auto-starts persisted peers"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_reviewed_grant_admits_tools_only_for_the_named_server_tool() {
    use anima_runtime::chat::ToolGrant;

    let temporary = tempfile::tempdir().unwrap();
    let (provider, mut calls) = provider(HashMap::new());
    let runtime = open(ProfilePaths::preview(temporary.path()).unwrap(), provider);
    let handle = runtime.handle();
    handle
        .select_provider("controlled", "chat-model")
        .await
        .unwrap();
    let card = handle
        .create_card(
            "Tool card",
            serde_json::json!({"name": "Tool card"}).to_string(),
        )
        .await
        .unwrap();

    // A grant with no tool names authorizes nothing.
    let mut empty = request("empty-grant", "run something");
    empty.tools_enabled = true;
    assert!(matches!(
        handle
            .send_for_character_with_tools(
                empty,
                &card.id,
                handle.history_revision("empty-grant").unwrap(),
                None,
                &TurnAdmission::default(),
                Some(ToolGrant::reviewed(Vec::new())),
            )
            .await,
        Err(TurnError::PermissionRequired)
    ));

    // A grant is not a grant without the boolean opt-in.
    let mut unasked = request("unasked", "run something");
    unasked.tools_enabled = false;
    assert!(matches!(
        handle
            .send_for_character_with_tools(
                unasked,
                &card.id,
                handle.history_revision("unasked").unwrap(),
                None,
                &TurnAdmission::default(),
                Some(ToolGrant::reviewed(["saved-tools::run".to_string()])),
            )
            .await,
        Err(TurnError::Invalid(_))
    ));

    // A reviewed name for a server that never advertised a tool fails the
    // turn instead of quietly sending a plain text-only request.
    let session = handle
        .create_session_with_metadata("tool-session", serde_json::json!({"characterId": card.id}))
        .await
        .unwrap();
    let mut unknown = request(&session.id, "run saved-tools::run");
    unknown.tools_enabled = true;
    let reply = handle
        .send_for_character_with_tools(
            unknown,
            &card.id,
            handle.history_revision(&session.id).unwrap(),
            None,
            &TurnAdmission::default(),
            Some(ToolGrant::reviewed(["saved-tools::run".to_string()])),
        )
        .await
        .unwrap();
    assert_eq!(
        terminal(&handle, &reply.session_id).await.outcome,
        Some(TurnOutcome::Failed),
        "an unavailable permitted tool must error, never downgrade the turn"
    );
    assert!(
        calls.try_recv().is_err(),
        "the turn fails before any provider dispatch"
    );
    runtime.shutdown().await.unwrap();
}
