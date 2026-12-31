// SPDX-License-Identifier: MIT

use anima_core::dating_sim::MoodState;
use anima_core::memory::short_term::previous_local_day_key;
use anima_core::memory::{format_local_day_key, JournalKind, ShortTermMemoryConfig};
use anima_core::settings::DatingSimSettings;
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo, Role};
use anima_runtime::memory::{MemoryCancellation, MemoryScope};
use anima_runtime::story::{
    StoryAction, StoryCancellation, StoryError, StoryRequest, SummaryRange,
};
use anima_runtime::{AppEvent, ProfilePaths, Runtime, RuntimeError};
use anima_store::{
    Database, DatingSimStateRepo, MessageRepo, SessionRepo, StoredMessage, StoredSummary,
    SummaryRepo,
};
use async_trait::async_trait;
use futures_util::stream;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

struct Completion {
    request: ChatRequest,
    chunks: mpsc::UnboundedSender<Result<ChatChunk, LlmError>>,
}

struct ControlledProvider {
    calls: mpsc::UnboundedSender<Completion>,
}

#[async_trait]
impl ChatProvider for ControlledProvider {
    fn id(&self) -> &str {
        "controlled"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Err(LlmError::Provider("discovery was not requested".into()))
    }

    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        let (chunks, receiver) = mpsc::unbounded_channel();
        self.calls
            .send(Completion { request, chunks })
            .map_err(|_| LlmError::Provider("receiver closed".into()))?;
        Ok(Box::pin(stream::unfold(
            receiver,
            |mut receiver| async move { receiver.recv().await.map(|chunk| (chunk, receiver)) },
        )))
    }
}

fn open(paths: ProfilePaths) -> (Runtime, mpsc::UnboundedReceiver<Completion>) {
    let (calls, receiver) = mpsc::unbounded_channel();
    let providers: HashMap<String, Arc<dyn ChatProvider>> = HashMap::from([(
        "controlled".into(),
        Arc::new(ControlledProvider { calls }) as Arc<dyn ChatProvider>,
    )]);
    let runtime = Runtime::open_with_providers(paths.clone(), providers).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    anima_store::CardRepo::new(db)
        .insert("hana", r#"{"name":"Hana"}"#, "Hana")
        .unwrap();
    (runtime, receiver)
}

async fn next(receiver: &mut mpsc::UnboundedReceiver<Completion>) -> Completion {
    tokio::time::timeout(Duration::from_secs(3), receiver.recv())
        .await
        .expect("explicitly selected provider must receive the operation")
        .expect("provider still registered")
}

fn finish(completion: Completion, text: &str) {
    completion.chunks.send(Ok(ChatChunk::text(text))).unwrap();
    completion
        .chunks
        .send(Ok(ChatChunk::finish("stop")))
        .unwrap();
}

fn request(character: &str, revision: u64, action: StoryAction) -> StoryRequest {
    StoryRequest {
        character_id: character.into(),
        revision,
        action,
    }
}

fn scope(character: &str, universe: &str) -> MemoryScope {
    MemoryScope::new(Some(character), Some(universe)).unwrap()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn seed_session(
    db: &Database,
    id: &str,
    character: &str,
    universe: &str,
    messages: &[(i64, &str)],
) {
    seed_session_with_metadata(
        db,
        id,
        serde_json::json!({"characterId": character, "universeId": universe}),
        messages,
    );
}

fn seed_session_with_metadata(
    db: &Database,
    id: &str,
    metadata: serde_json::Value,
    messages: &[(i64, &str)],
) {
    let sessions = SessionRepo::new(db.clone());
    sessions.create(id, id).unwrap();
    sessions.update(id, None, Some(&metadata)).unwrap();
    for (index, (created_at, content)) in messages.iter().enumerate() {
        MessageRepo::new(db.clone())
            .insert(&StoredMessage {
                id: format!("{id}-{index}"),
                session_id: id.into(),
                role: "user".into(),
                content: (*content).into(),
                created_at: *created_at,
                metadata: serde_json::json!({}),
            })
            .unwrap();
    }
}

#[tokio::test]
async fn saved_story_is_card_scoped_durable_and_keeps_legacy_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    DatingSimStateRepo::new(db.clone()).set("hana", r#"{"characterId":"hana","universeId":"tokyo","mood":30,"intimacy":42.5,"transcript":["Opening line"],"subtitle":"Opening line","choices":["Approach","Wait"],"extension":{"keep":true}}"#).unwrap();
    let h = runtime.handle();
    let hana = h.story_state("hana").await.unwrap();
    assert_eq!(hana.character_id, "hana");
    assert_eq!(hana.universe_id.as_deref(), Some("tokyo"));
    assert_eq!((hana.mood, hana.intimacy), (Some(30.0), Some(42.5)));
    assert_eq!(hana.transcript, ["Opening line"]);
    assert_eq!(hana.subtitle, "Opening line");
    assert_eq!(hana.choices, ["Approach", "Wait"]);
    let missing = h.story_state("no-such-character").await.unwrap();
    assert_eq!(missing.character_id, "no-such-character");
    assert!(
        missing.transcript.is_empty() && missing.subtitle.is_empty() && missing.choices.is_empty()
    );
    let mut bea = h.story_state("bea").await.unwrap();
    assert!(bea.transcript.is_empty());
    assert!(bea.subtitle.is_empty());
    assert!(bea.choices.is_empty());
    bea.subtitle = "Bea at the market".into();
    bea.transcript = vec![bea.subtitle.clone()];
    bea.choices = vec!["Browse".into()];
    let bea = h.save_story(bea, 0).await.unwrap();
    let mut edited = hana.clone();
    edited.intimacy = Some(44.0);
    let edited = h.save_story(edited, hana.revision).await.unwrap();
    assert_eq!(h.story_state("bea").await.unwrap(), bea);
    assert!(matches!(
        h.save_story(hana, 0).await,
        Err(StoryError::Stale)
    ));
    let raw = DatingSimStateRepo::new(db).get("hana").unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&raw).unwrap()["extension"]["keep"],
        true
    );
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().story_state("hana").await.unwrap(), edited);
    assert_eq!(reopened.handle().story_state("bea").await.unwrap(), bea);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn legacy_nonfinite_metric_drops_only_that_metric_and_invalid_owner_never_redirects() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let repo = DatingSimStateRepo::new(db);
    repo.set("hana", r#"{"characterId":"hana","mood":1e999,"intimacy":42.5,"transcript":["Opening line"],"subtitle":"Opening line","choices":["Approach"]}"#).unwrap();
    let h = runtime.handle();
    let state = h.story_state("hana").await.unwrap();
    assert_eq!(state.mood, None);
    assert_eq!(state.intimacy, Some(42.5));
    let state = h.save_story(state, 0).await.unwrap();
    assert_eq!(state.intimacy, Some(42.5));
    let saved: serde_json::Value =
        serde_json::from_str(&repo.get("hana").unwrap().unwrap()).unwrap();
    assert!(saved.get("mood").is_none());
    assert_eq!(saved["intimacy"], 42.5);
    h.select_provider("controlled", "story-model")
        .await
        .unwrap();
    let task = tokio::spawn({
        let h = h.clone();
        let revision = state.revision;
        async move {
            h.advance_story(
                request("hana", revision, StoryAction::Choice("Approach".into())),
                StoryCancellation::default(),
            )
            .await
        }
    });
    let call = next(&mut calls).await;
    let system = &call
        .request
        .messages
        .iter()
        .find(|m| m.role == Role::System)
        .unwrap()
        .content;
    assert!(!system.contains("Current mood:"));
    assert!(system.contains("Current intimacy: 42.5"));
    finish(call, r#"{"subtitle":"Next scene","topics":["Stay"]}"#);
    let state = task.await.unwrap().unwrap().state;
    assert_eq!((state.mood, state.intimacy), (None, Some(42.5)));
    let saved: serde_json::Value =
        serde_json::from_str(&repo.get("hana").unwrap().unwrap()).unwrap();
    assert!(saved.get("mood").is_none());
    assert_eq!(saved["intimacy"], 42.5);
    repo.set(
        "intruder",
        r#"{"characterId":"hana","subtitle":"wrong owner","choices":["Steal"]}"#,
    )
    .unwrap();
    assert!(matches!(
        h.story_state("intruder").await,
        Err(StoryError::InvalidState)
    ));
    assert!(matches!(
        h.story_state(" ").await,
        Err(StoryError::InvalidCharacter)
    ));
    assert_eq!(h.story_state("hana").await.unwrap(), state);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn choices_use_saved_provider_and_preserve_metrics_and_ordered_history() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths);
    let h = runtime.handle();
    h.select_provider("controlled", "narrative-model")
        .await
        .unwrap();
    let mut state = h.story_state("hana").await.unwrap();
    state.universe_id = Some("tokyo".into());
    state.mood = Some(30.0);
    state.intimacy = Some(42.5);
    state.transcript = vec!["Opening line".into()];
    state.subtitle = "Opening line".into();
    state.choices = vec!["Approach".into()];
    state = h.save_story(state, 0).await.unwrap();
    let task = tokio::spawn({
        let h = h.clone();
        let revision = state.revision;
        async move {
            h.advance_story(
                request("hana", revision, StoryAction::Choice("Approach".into())),
                StoryCancellation::default(),
            )
            .await
        }
    });
    let call = next(&mut calls).await;
    assert_eq!(call.request.model, "narrative-model");
    let system = &call
        .request
        .messages
        .iter()
        .find(|m| m.role == Role::System)
        .unwrap()
        .content;
    assert!(system.contains("Current mood: 30"));
    assert!(system.contains("Current intimacy: 42.5"));
    assert!(call
        .request
        .messages
        .iter()
        .find(|m| m.role == Role::User)
        .unwrap()
        .content
        .contains("Opening line\nApproach"));
    finish(
        call,
        r#"{"subtitle":"Next scene","topics":["Stay","Leave"]}"#,
    );
    let turn = task.await.unwrap().unwrap();
    assert_eq!(
        (turn.provider_id.as_str(), turn.model.as_str()),
        ("controlled", "narrative-model")
    );
    assert_eq!(turn.state.universe_id.as_deref(), Some("tokyo"));
    assert_eq!(
        (turn.state.mood, turn.state.intimacy),
        (Some(30.0), Some(42.5))
    );
    assert_eq!(turn.state.subtitle, "Next scene");
    assert_eq!(turn.state.choices, ["Stay", "Leave"]);
    let task = tokio::spawn({
        let h = h.clone();
        let revision = turn.state.revision;
        async move {
            h.advance_story(
                request("hana", revision, StoryAction::Choice("Stay".into())),
                StoryCancellation::default(),
            )
            .await
        }
    });
    let call = next(&mut calls).await;
    assert!(call
        .request
        .messages
        .iter()
        .find(|m| m.role == Role::User)
        .unwrap()
        .content
        .contains("Opening line\nApproach\nNext scene\nStay"));
    finish(call, r#"{"subtitle":"Third scene","topics":["Wave"]}"#);
    let turn = task.await.unwrap().unwrap();
    assert_eq!(
        turn.state.transcript,
        [
            "Opening line",
            "Approach",
            "Next scene",
            "Stay",
            "Third scene"
        ]
    );
    assert_eq!(
        (turn.state.mood, turn.state.intimacy),
        (Some(30.0), Some(42.5))
    );
    assert_eq!(h.story_state("hana").await.unwrap(), turn.state);
    assert!(h.story_state("bea").await.unwrap().transcript.is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn bounded_unicode_context_keeps_recent_turns_and_saved_gameplay_hints() {
    let tmp = tempfile::tempdir().unwrap();
    let (runtime, mut calls) = open(ProfilePaths::preview(tmp.path()).unwrap());
    let h = runtime.handle();
    h.select_provider("controlled", "story-model")
        .await
        .unwrap();
    h.update::<DatingSimSettings>(|s| {
        s.context_depth = 100;
        s.intimacy_gating = false;
        s.branching_choices = false;
        s.lightning_rounds = true;
    })
    .await
    .unwrap();
    let mut state = h.story_state("hana").await.unwrap();
    state.intimacy = Some(42.5);
    state.mood = Some(30.0);
    state.transcript = (0..40)
        .map(|i| format!("line-{i} {}", "星".repeat(300)))
        .collect();
    state.choices = vec!["Go".into()];
    let state = h.save_story(state, 0).await.unwrap();
    let task = tokio::spawn({
        let h = h.clone();
        async move {
            h.advance_story(
                request("hana", state.revision, StoryAction::Choice("Go".into())),
                StoryCancellation::default(),
            )
            .await
        }
    });
    let call = next(&mut calls).await;
    let context = &call
        .request
        .messages
        .iter()
        .find(|m| m.role == Role::User)
        .unwrap()
        .content;
    assert!(!context.contains("line-0 "));
    assert!(context.contains("line-39 "));
    assert!(context.contains("Go"));
    let bounded = context
        .strip_prefix("Here is the conversation history so far:\n")
        .unwrap()
        .strip_suffix("\n\nGenerate 4 options for what the User could say next and the subtitle.")
        .unwrap();
    assert!(bounded.len() <= 8 * 1024);
    let system = &call
        .request
        .messages
        .iter()
        .find(|m| m.role == Role::System)
        .unwrap()
        .content;
    assert!(!system.contains("Current intimacy:"));
    assert!(system.contains("Branching choices: disabled"));
    assert!(system.contains("Lightning rounds: enabled"));
    finish(
        call,
        r#"{"subtitle":"Under the stars","topics":["Look up"]}"#,
    );
    task.await.unwrap().unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn narrative_honors_saved_context_depth_and_gameplay_preferences() {
    let tmp = tempfile::tempdir().unwrap();
    let (runtime, mut calls) = open(ProfilePaths::preview(tmp.path()).unwrap());
    let h = runtime.handle();
    h.select_provider("controlled", "narrative-model")
        .await
        .unwrap();
    h.update::<DatingSimSettings>(|s| {
        s.context_depth = 2;
        s.game_mode = "open_ended".into();
        s.max_score = 23;
        s.max_turns = 31;
        s.lightning_rounds = true;
        s.intimacy_gating = false;
    })
    .await
    .unwrap();
    let mut state = h.story_state("hana").await.unwrap();
    state.mood = Some(42.0);
    state.intimacy = Some(12.0);
    state.transcript = vec!["Old discarded turn".into(), "Recent conversation".into()];
    state.choices = vec!["Newest conversation".into()];
    let state = h.save_story(state, 0).await.unwrap();
    let task = tokio::spawn({
        let h = h.clone();
        async move {
            h.advance_story(
                request(
                    "hana",
                    state.revision,
                    StoryAction::Choice("Newest conversation".into()),
                ),
                StoryCancellation::default(),
            )
            .await
        }
    });
    let call = next(&mut calls).await;
    let system = &call
        .request
        .messages
        .iter()
        .find(|m| m.role == Role::System)
        .unwrap()
        .content;
    assert!(system.contains("Game mode: open_ended"));
    assert!(system.contains("Maximum score: 23"));
    assert!(system.contains("Maximum turns: 31"));
    assert!(system.contains("Lightning rounds: enabled"));
    assert!(!system.contains("Current intimacy:"));
    let context = &call
        .request
        .messages
        .iter()
        .find(|m| m.role == Role::User)
        .unwrap()
        .content;
    assert!(!context.contains("Old discarded turn"));
    assert!(context.contains("Recent conversation\nNewest conversation"));
    finish(
        call,
        r#"{"subtitle":"A quiet smile.","topics":["Smile back"]}"#,
    );
    let turn = task.await.unwrap().unwrap();
    assert_eq!(turn.state.subtitle, "A quiet smile.");
    assert_eq!(
        (turn.provider_id.as_str(), turn.model.as_str()),
        ("controlled", "narrative-model")
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_subtitle_only_scene_cannot_be_overwritten_by_a_new_premise() {
    let tmp = tempfile::tempdir().unwrap();
    let (runtime, _) = open(ProfilePaths::preview(tmp.path()).unwrap());
    let handle = runtime.handle();
    let mut state = handle.story_state("hana").await.unwrap();
    state.subtitle = "The train pulls away.".into();
    let saved = handle.save_story(state, 0).await.unwrap();
    let begin = request(
        "hana",
        saved.revision,
        StoryAction::Begin("Start over".into()),
    );
    assert!(matches!(
        handle
            .advance_story(begin, StoryCancellation::default())
            .await,
        Err(StoryError::InvalidChoice)
    ));
    assert_eq!(handle.story_state("hana").await.unwrap(), saved);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn unavailable_provider_invalid_choice_and_bad_completion_never_change_progress() {
    let tmp = tempfile::tempdir().unwrap();
    let (runtime, mut calls) = open(ProfilePaths::preview(tmp.path()).unwrap());
    let h = runtime.handle();
    let mut state = h.story_state("hana").await.unwrap();
    state.transcript = vec!["Opening line".into()];
    state.subtitle = "Opening line".into();
    state.choices = vec!["Approach".into()];
    let state = h.save_story(state, 0).await.unwrap();
    let action = || {
        request(
            "hana",
            state.revision,
            StoryAction::Choice("Approach".into()),
        )
    };
    assert!(matches!(
        h.advance_story(action(), StoryCancellation::default())
            .await,
        Err(StoryError::ProviderUnavailable)
    ));
    assert_eq!(h.story_state("hana").await.unwrap(), state);
    h.select_provider("controlled", "story-model")
        .await
        .unwrap();
    assert!(matches!(
        h.advance_story(
            request(
                "hana",
                state.revision,
                StoryAction::Choice("not offered".into())
            ),
            StoryCancellation::default()
        )
        .await,
        Err(StoryError::InvalidChoice)
    ));
    assert!(calls.try_recv().is_err());
    let task = tokio::spawn({
        let h = h.clone();
        let req = action();
        async move { h.advance_story(req, StoryCancellation::default()).await }
    });
    let call = next(&mut calls).await;
    finish(
        call,
        r#"{"subtitle":"private provider output","topics":[]}"#,
    );
    let error = task.await.unwrap().unwrap_err();
    assert!(matches!(error, StoryError::GenerationFailed));
    assert!(!error.to_string().contains("private provider output"));
    assert_eq!(h.story_state("hana").await.unwrap(), state);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancelled_or_stale_generation_cannot_overwrite_newer_state_or_other_cards() {
    let tmp = tempfile::tempdir().unwrap();
    let (runtime, mut calls) = open(ProfilePaths::preview(tmp.path()).unwrap());
    let h = runtime.handle();
    h.select_provider("controlled", "story-model")
        .await
        .unwrap();
    let cancel = StoryCancellation::default();
    let task = tokio::spawn({
        let h = h.clone();
        let cancel = cancel.clone();
        async move {
            h.advance_story(
                request("hana", 0, StoryAction::Begin("At the observatory".into())),
                cancel,
            )
            .await
        }
    });
    let held = next(&mut calls).await;
    cancel.cancel();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap(),
        Err(StoryError::Cancelled)
    ));
    assert!(held
        .chunks
        .send(Ok(ChatChunk::text("must be discarded")))
        .is_err());
    assert!(h.story_state("hana").await.unwrap().transcript.is_empty());
    let task = tokio::spawn({
        let h = h.clone();
        async move {
            h.advance_story(
                request("hana", 0, StoryAction::Begin("At the observatory".into())),
                StoryCancellation::default(),
            )
            .await
        }
    });
    let held = next(&mut calls).await;
    let mut replacement = h.story_state("hana").await.unwrap();
    replacement.subtitle = "A newer scene".into();
    replacement.transcript = vec![replacement.subtitle.clone()];
    replacement.choices = vec!["Keep".into()];
    let replacement = h.save_story(replacement, 0).await.unwrap();
    let mut bea = h.story_state("bea").await.unwrap();
    bea.subtitle = "Bea's own scene".into();
    bea.transcript = vec![bea.subtitle.clone()];
    let bea = h.save_story(bea, 0).await.unwrap();
    finish(
        held,
        r#"{"subtitle":"Obsolete scene","topics":["Overwrite"]}"#,
    );
    assert!(matches!(task.await.unwrap(), Err(StoryError::Stale)));
    assert_eq!(h.story_state("hana").await.unwrap(), replacement);
    assert_eq!(h.story_state("bea").await.unwrap(), bea);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn opaque_edits_at_the_same_revision_invalidate_a_pending_scene() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let h = runtime.handle();
    h.select_provider("controlled", "story-model")
        .await
        .unwrap();
    let repo = DatingSimStateRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    let raw = r#"{"revision":7,"universeId":"park","transcript":["Open"],"choices":["Go"],"extension":{"memo":"before"}}"#;
    repo.set("hana", raw).unwrap();
    let before = h.story_state("hana").await.unwrap();
    let task = tokio::spawn(async move {
        h.advance_story(
            request("hana", 7, StoryAction::Choice("Go".into())),
            StoryCancellation::default(),
        )
        .await
    });
    let held = next(&mut calls).await;
    let replacement = raw.replace("before", "edited elsewhere");
    repo.set("hana", &replacement).unwrap();
    finish(
        held,
        r#"{"subtitle":"Obsolete scene","topics":["Overwrite"]}"#,
    );
    assert!(matches!(task.await.unwrap(), Err(StoryError::Stale)));
    assert_eq!(repo.get("hana").unwrap(), Some(replacement));
    assert_eq!(runtime.handle().story_state("hana").await.unwrap(), before);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn deleting_the_character_during_generation_refuses_the_turn_and_future_requests() {
    let tmp = tempfile::tempdir().unwrap();
    let (runtime, mut calls) = open(ProfilePaths::preview(tmp.path()).unwrap());
    let h = runtime.handle();
    h.select_provider("controlled", "story-model")
        .await
        .unwrap();
    let begin = request("hana", 0, StoryAction::Begin("The station".into()));
    let task = tokio::spawn({
        let h = h.clone();
        let request = begin.clone();
        async move { h.advance_story(request, StoryCancellation::default()).await }
    });
    let held = next(&mut calls).await;
    assert!(h.delete_card("hana").await.unwrap());
    finish(held, r#"{"subtitle":"Obsolete","topics":["Wrong"]}"#);
    assert!(matches!(
        task.await.unwrap(),
        Err(StoryError::InvalidCharacter)
    ));
    assert!(matches!(
        h.advance_story(begin, StoryCancellation::default()).await,
        Err(StoryError::InvalidCharacter)
    ));
    assert!(calls.try_recv().is_err());
    let state = h.story_state("hana").await.unwrap();
    assert_eq!(state.revision, 0);
    assert!(state.transcript.is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn sqlite_commit_failure_rolls_back_generated_choice_and_revision() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let h = runtime.handle();
    h.select_provider("controlled", "story-model")
        .await
        .unwrap();
    let mut state = h.story_state("hana").await.unwrap();
    state.transcript = vec!["Opening line".into()];
    state.subtitle = "Opening line".into();
    state.choices = vec!["Approach".into()];
    let state = h.save_story(state, 0).await.unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    db.with_connection(|c| { c.execute_batch("create trigger deny_story before update on dating_sim_state begin select raise(abort,'private sqlite refusal'); end;")?; Ok(()) }).unwrap();
    let task = tokio::spawn({
        let h = h.clone();
        let revision = state.revision;
        async move {
            h.advance_story(
                request("hana", revision, StoryAction::Choice("Approach".into())),
                StoryCancellation::default(),
            )
            .await
        }
    });
    finish(
        next(&mut calls).await,
        r#"{"subtitle":"Not committed","topics":["Stay"]}"#,
    );
    let error = task.await.unwrap().unwrap_err();
    assert!(!error.to_string().contains("private sqlite refusal"));
    assert_eq!(h.story_state("hana").await.unwrap(), state);
    db.with_connection(|c| {
        c.execute_batch("drop trigger deny_story")?;
        Ok(())
    })
    .unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn ignored_story_inserts_and_updates_never_publish_a_saved_scene() {
    for operation in ["insert", "update"] {
        let tmp = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(tmp.path()).unwrap();
        let (runtime, mut calls) = open(paths.clone());
        let h = runtime.handle();
        h.select_provider("controlled", "story-model")
            .await
            .unwrap();
        let mut before = h.story_state("hana").await.unwrap();
        let action = if operation == "update" {
            before.transcript = vec!["Opening line".into()];
            before.choices = vec!["Approach".into()];
            before = h.save_story(before, 0).await.unwrap();
            StoryAction::Choice("Approach".into())
        } else {
            StoryAction::Begin("A new scene".into())
        };
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        db.with_connection(|c| {
            c.execute_batch(&format!("create trigger ignore_story before {operation} on dating_sim_state begin select raise(ignore); end;"))?;
            Ok(())
        }).unwrap();
        drop(db);
        let mut events = h.subscribe();
        let req = request("hana", before.revision, action);
        let task =
            tokio::spawn(async move { h.advance_story(req, StoryCancellation::default()).await });
        finish(
            next(&mut calls).await,
            r#"{"subtitle":"Not saved","topics":["Retry"]}"#,
        );
        assert!(matches!(
            task.await.unwrap(),
            Err(StoryError::Runtime(RuntimeError::Store))
        ));
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(event, AppEvent::StoryChanged { .. }));
        }
        assert_eq!(runtime.handle().story_state("hana").await.unwrap(), before);
        runtime.shutdown().await.unwrap();
        let reopened = Runtime::open(paths).unwrap();
        assert_eq!(reopened.handle().story_state("hana").await.unwrap(), before);
        reopened.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn only_recognized_evaluations_can_advance_a_saved_scene_and_its_revision() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    DatingSimStateRepo::new(db).set("c1", r#"{"revision":4,"variables":{"intimacy":10,"tension":20,"mood":0.7,"turn":3},"choices":["Wait"]}"#).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let before = h.story_state("c1").await.unwrap();
    for raw in [
        r#"{"choice":"x"}"#,
        r#"{"choice":"accept","mood":0.7,"nested":{"turn":3}}"#,
        "hello",
        "not json",
        r#"{"intimacyChange":"private invalid input"}"#,
    ] {
        let err = h.evaluate_story("c1", 4, raw.into()).await.unwrap_err();
        assert!(matches!(err, StoryError::InvalidState));
        assert!(!err.to_string().contains("private invalid input"));
        assert_eq!(h.story_state("c1").await.unwrap(), before);
    }
    let evaluation = r#"{"intimacyChange":5,"tensionChange":-2,"mood":"happy"}"#;
    let after = h.evaluate_story("c1", 4, evaluation.into()).await.unwrap();
    assert_eq!((after.intimacy, after.tension), (Some(15.0), 18.0));
    assert_eq!(after.emotion.as_deref(), Some("happy"));
    assert_eq!(after.mood, Some(0.7));
    assert_eq!(after.choices, ["Wait"]);
    assert_eq!(after.revision, 5);
    assert!(matches!(
        h.evaluate_story("c1", 4, evaluation.into()).await,
        Err(StoryError::Stale)
    ));
    runtime.shutdown().await.unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let raw = DatingSimStateRepo::new(db).get("c1").unwrap().unwrap();
    let saved: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        saved["variables"],
        serde_json::json!({"intimacy":15.0,"tension":18.0,"mood":0.7,"turn":3})
    );
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().story_state("c1").await.unwrap(), after);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn absent_intimacy_stays_unset_until_an_enabled_numeric_delta_is_applied() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    h.update::<DatingSimSettings>(|s| s.intimacy_gating = false)
        .await
        .unwrap();
    let locked = h
        .evaluate_story(
            "hana",
            0,
            r#"{"intimacyChange":8,"tensionChange":-3}"#.into(),
        )
        .await
        .unwrap();
    assert_eq!((locked.intimacy, locked.tension), (None, 47.0));
    h.update::<DatingSimSettings>(|s| s.intimacy_gating = true)
        .await
        .unwrap();
    let unaffected = h
        .evaluate_story("hana", locked.revision, r#"{"tensionChange":0}"#.into())
        .await
        .unwrap();
    assert_eq!((unaffected.intimacy, unaffected.tension), (None, 47.0));
    let explicit = h
        .evaluate_story(
            "hana",
            unaffected.revision,
            r#"{"intimacyChange":-9}"#.into(),
        )
        .await
        .unwrap();
    assert_eq!((explicit.intimacy, explicit.tension), (Some(0.0), 47.0));
    assert_eq!(h.story_state("hana").await.unwrap(), explicit);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn actual_evaluator_clamps_metrics_and_obeys_saved_intimacy_gate_atomically() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let mut state = h.story_state("hana").await.unwrap();
    state.intimacy = Some(12.0);
    state.tension = 40.0;
    let state = h.save_story(state, 0).await.unwrap();
    h.update::<DatingSimSettings>(|s| s.intimacy_gating = false)
        .await
        .unwrap();
    let state = h
        .evaluate_story(
            "hana",
            state.revision,
            r#"{"intimacyChange":9,"tensionChange":-2,"mood":"calm"}"#.into(),
        )
        .await
        .unwrap();
    assert_eq!((state.intimacy, state.tension), (Some(12.0), 38.0));
    assert_eq!(state.emotion.as_deref(), Some("calm"));
    h.update::<DatingSimSettings>(|s| s.intimacy_gating = true)
        .await
        .unwrap();
    let mut state = state;
    state.tension = 40.0;
    let revision = state.revision;
    let state = h.save_story(state, revision).await.unwrap();
    let state = h
        .evaluate_story(
            "hana",
            state.revision,
            r#"{"intimacyChange":9,"tensionChange":-2,"mood":"calm"}"#.into(),
        )
        .await
        .unwrap();
    assert_eq!((state.intimacy, state.tension), (Some(21.0), 38.0));
    let state = h
        .evaluate_story(
            "hana",
            state.revision,
            r#"{"intimacyChange":1000,"tensionChange":-1000}"#.into(),
        )
        .await
        .unwrap();
    assert_eq!((state.intimacy, state.tension), (Some(100.0), 0.0));
    assert_eq!(state.mood_state(), MoodState::Low);
    assert!(matches!(
        h.evaluate_story("hana", state.revision, "private invalid text".into())
            .await,
        Err(StoryError::InvalidState)
    ));
    assert_eq!(h.story_state("hana").await.unwrap(), state);
    assert_eq!(h.story_state("bea").await.unwrap().intimacy, None);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_rebuild_uses_exact_scope_and_only_each_days_own_messages() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let h = runtime.handle();
    h.select_provider("controlled", "summary-model")
        .await
        .unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let old = 1_700_000_000_000;
    let recent = old + 3 * 86_400_000;
    seed_session(
        &db,
        "hana",
        "hana",
        "tokyo",
        &[(old, "Old rooftop stars"), (recent, "New cafe plans")],
    );
    seed_session(&db, "bea", "bea", "tokyo", &[(old, "Private Bea memory")]);
    seed_session(
        &db,
        "hana-other",
        "hana",
        "elsewhere",
        &[(old, "Another universe")],
    );
    let task = tokio::spawn({
        let h = h.clone();
        async move {
            h.rebuild_summaries(
                scope("hana", "tokyo"),
                SummaryRange::All,
                StoryCancellation::default(),
            )
            .await
        }
    });
    let first = next(&mut calls).await;
    let prompt = &first
        .request
        .messages
        .iter()
        .find(|m| m.role == Role::User)
        .unwrap()
        .content;
    assert_eq!(first.request.model, "summary-model");
    assert!(prompt.contains("Old rooftop stars"));
    assert!(!prompt.contains("New cafe plans"));
    assert!(!prompt.contains("Private Bea memory"));
    assert!(!prompt.contains("Another universe"));
    finish(first, "Rooftop stars remembered");
    let second = next(&mut calls).await;
    let prompt = &second
        .request
        .messages
        .iter()
        .find(|m| m.role == Role::User)
        .unwrap()
        .content;
    assert!(prompt.contains("New cafe plans"));
    assert!(!prompt.contains("Old rooftop stars"));
    finish(second, "Cafe plans remembered");
    let result = task.await.unwrap().unwrap();
    assert_eq!(
        (
            result.created,
            result.updated,
            result.skipped,
            result.pruned
        ),
        (2, 0, 0, 0)
    );
    let summaries = h.summaries(scope("hana", "tokyo"), None).await.unwrap();
    assert_eq!(
        summaries
            .iter()
            .map(|r| r.content.as_str())
            .collect::<Vec<_>>(),
        ["Cafe plans remembered", "Rooftop stars remembered"]
    );
    assert_eq!(
        summaries.iter().map(|r| r.day.clone()).collect::<Vec<_>>(),
        [format_local_day_key(recent), format_local_day_key(old)]
    );
    for row in &summaries {
        assert_eq!(row.character_id.as_deref(), Some("hana"));
        assert_eq!(row.universe_id.as_deref(), Some("tokyo"));
        assert_eq!(row.source_session_ids, ["hana"]);
        assert!((1_000_000_000_000..10_000_000_000_000).contains(&row.created_at));
    }
    assert!(h
        .summaries(scope("bea", "tokyo"), None)
        .await
        .unwrap()
        .is_empty());
    let again = tokio::spawn({
        let h = h.clone();
        async move {
            h.rebuild_summaries(
                scope("hana", "tokyo"),
                SummaryRange::All,
                StoryCancellation::default(),
            )
            .await
        }
    });
    finish(next(&mut calls).await, "Updated rooftop memory");
    finish(next(&mut calls).await, "Updated cafe memory");
    let result = again.await.unwrap().unwrap();
    assert_eq!(
        (
            result.created,
            result.updated,
            result.skipped,
            result.pruned
        ),
        (0, 2, 0, 0)
    );
    let rows = h.summaries(scope("hana", "tokyo"), None).await.unwrap();
    assert_eq!(
        rows.len(),
        4,
        "rebuild must not erase distinct existing blocks for the same day"
    );
    assert!(rows.iter().any(|row| row.content == "Updated cafe memory"));
    assert!(rows
        .iter()
        .any(|row| row.content == "Updated rooftop memory"));
    assert!(rows
        .iter()
        .any(|row| row.content == "Cafe plans remembered"));
    assert!(rows
        .iter()
        .any(|row| row.content == "Rooftop stars remembered"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_sqlite_failure_rolls_back_earlier_generated_day() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let h = runtime.handle();
    h.select_provider("controlled", "summary-model")
        .await
        .unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let day = 1_700_000_000_000;
    seed_session(
        &db,
        "hana",
        "hana",
        "tokyo",
        &[(day, "First day"), (day + 3 * 86_400_000, "Second day")],
    );
    db.with_connection(|c| {
        c.execute_batch("create trigger deny_second_summary before insert on summaries when new.content = 'Second generated block' begin select raise(abort,'private refusal'); end;")?;
        Ok(())
    }).unwrap();
    let task = tokio::spawn({
        let h = h.clone();
        async move {
            h.rebuild_summaries(
                scope("hana", "tokyo"),
                SummaryRange::All,
                StoryCancellation::default(),
            )
            .await
        }
    });
    finish(next(&mut calls).await, "First generated block");
    finish(next(&mut calls).await, "Second generated block");
    let error = task.await.unwrap().unwrap_err();
    assert!(!error.to_string().contains("private refusal"));
    assert!(h
        .summaries(scope("hana", "tokyo"), None)
        .await
        .unwrap()
        .is_empty());
    db.with_connection(|c| {
        c.execute_batch("drop trigger deny_second_summary")?;
        Ok(())
    })
    .unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_source_changed_during_generation_rejects_the_entire_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let h = runtime.handle();
    h.select_provider("controlled", "summary-model")
        .await
        .unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let created_at = 1_700_000_000_000;
    seed_session(
        &db,
        "hana",
        "hana",
        "tokyo",
        &[(created_at, "Before the edit")],
    );
    let task = tokio::spawn({
        let h = h.clone();
        async move {
            h.rebuild_summaries(
                scope("hana", "tokyo"),
                SummaryRange::All,
                StoryCancellation::default(),
            )
            .await
        }
    });
    let held = next(&mut calls).await;
    MessageRepo::new(db)
        .insert(&StoredMessage {
            id: "newer".into(),
            session_id: "hana".into(),
            role: "user".into(),
            content: "New source after generation began".into(),
            created_at: created_at + 1,
            metadata: serde_json::json!({}),
        })
        .unwrap();
    finish(held, "Stale generated summary");
    assert!(matches!(task.await.unwrap(), Err(StoryError::Stale)));
    assert!(h
        .summaries(scope("hana", "tokyo"), None)
        .await
        .unwrap()
        .is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn late_summary_failure_or_cancellation_leaves_every_existing_row_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let h = runtime.handle();
    h.select_provider("controlled", "summary-model")
        .await
        .unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let old = 1_700_000_000_000;
    seed_session(
        &db,
        "hana",
        "hana",
        "tokyo",
        &[(old, "First day"), (old + 3 * 86_400_000, "Second day")],
    );
    let original = StoredSummary {
        id: "keep".into(),
        day: format_local_day_key(old),
        content: "Original summary".into(),
        source_session_ids: vec!["hana".into()],
        token_estimate: 3,
        created_at: old,
        character_id: Some("hana".into()),
        universe_id: Some("tokyo".into()),
    };
    SummaryRepo::new(db.clone()).insert(&original).unwrap();
    let task = tokio::spawn({
        let h = h.clone();
        async move {
            h.rebuild_summaries(
                scope("hana", "tokyo"),
                SummaryRange::All,
                StoryCancellation::default(),
            )
            .await
        }
    });
    finish(next(&mut calls).await, "Must not be committed");
    let second = next(&mut calls).await;
    second
        .chunks
        .send(Err(LlmError::Provider("private provider refusal".into())))
        .unwrap();
    drop(second);
    let error = task.await.unwrap().unwrap_err();
    assert!(matches!(error, StoryError::GenerationFailed));
    assert!(!error.to_string().contains("private provider refusal"));
    assert_eq!(
        h.summaries(scope("hana", "tokyo"), None)
            .await
            .unwrap()
            .as_slice(),
        std::slice::from_ref(&original)
    );
    let cancel = StoryCancellation::default();
    let task = tokio::spawn({
        let h = h.clone();
        let cancel = cancel.clone();
        async move {
            h.rebuild_summaries(scope("hana", "tokyo"), SummaryRange::All, cancel)
                .await
        }
    });
    let held = next(&mut calls).await;
    cancel.cancel();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap(),
        Err(StoryError::Cancelled)
    ));
    assert!(held.chunks.send(Ok(ChatChunk::text("late"))).is_err());
    assert_eq!(
        h.summaries(scope("hana", "tokyo"), None).await.unwrap(),
        [original]
    );
    runtime.shutdown().await.unwrap();
}

fn seed_excess_summaries(db: &Database, owner: &MemoryScope) -> u32 {
    let limit = ShortTermMemoryConfig::default().max_days;
    db.with_connection(|c| {
        c.execute(
            "with recursive days(n) as (select 0 union all select n+1 from days where n < ?1)
             insert into summaries (id,day,content,source_session_ids,token_estimate,created_at,character_id,universe_id)
             select 'archive-' || n, date('2000-01-01', '+' || n || ' days'), 'Archive ' || n,
                    '[]', 2, n, ?2, ?3 from days",
            anima_store::params![limit, owner.character_id(), owner.universe_id()],
        )?;
        c.execute(
            "insert into memory_embeddings (id,kind,content,vector,created_at)
             values ('summary:archive-0','summary','Archive 0','[0.25,-0.5]',0)",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    limit + 1
}

fn archive_state(db: &Database) -> (u32, bool) {
    db.with_connection(|c| {
        Ok(c.query_row(
            "select count(*), exists(select 1 from memory_embeddings where id = 'summary:archive-0')
             from summaries where id like 'archive-%'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    })
    .unwrap()
}

fn assert_memory_changes(events: &mut tokio::sync::broadcast::Receiver<AppEvent>, expected: usize) {
    let mut count = 0;
    loop {
        match events.try_recv() {
            Ok(AppEvent::MemoryChanged) => count += 1,
            // The earlier provider selection is relayed asynchronously.
            Ok(AppEvent::Core(anima_core::CoreEvent::SettingsChanged { .. })) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
            other => panic!("unexpected summary notification: {other:?}"),
        }
    }
    assert_eq!(count, expected);
}

#[tokio::test]
async fn daily_no_activity_keeps_excess_history_and_embeddings_but_all_still_prunes() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let h = runtime.handle();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let owner = MemoryScope::default();
    let archived = seed_excess_summaries(&db, &owner);
    assert!(matches!(
        h.rebuild_summaries(
            owner.clone(),
            SummaryRange::All,
            StoryCancellation::default()
        )
        .await,
        Err(StoryError::ProviderUnavailable)
    ));
    h.select_provider("controlled", "summary-model")
        .await
        .unwrap();
    let mut events = h.subscribe();
    for range in [SummaryRange::Today, SummaryRange::Yesterday] {
        let result = h
            .rebuild_summaries(owner.clone(), range, StoryCancellation::default())
            .await
            .unwrap();
        assert_eq!((result.created, result.updated, result.pruned), (0, 0, 0));
        assert_eq!(archive_state(&db), (archived, true));
        assert_memory_changes(&mut events, 0);
    }
    let result = h
        .rebuild_summaries(owner, SummaryRange::All, StoryCancellation::default())
        .await
        .unwrap();
    assert_eq!((result.created, result.updated, result.pruned), (0, 0, 1));
    assert_eq!(archive_state(&db), (archived - 1, false));
    assert_memory_changes(&mut events, 1);
    assert!(calls.try_recv().is_err());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn legacy_today_excludes_malformed_and_owned_sessions_and_retains_only_its_days() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let h = runtime.handle();
    h.select_provider("controlled", "summary-model")
        .await
        .unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let archived = seed_excess_summaries(&db, &MemoryScope::default());
    let today = now_ms();
    seed_session_with_metadata(
        &db,
        "legacy",
        serde_json::json!({"topic":"travel"}),
        &[(today, "Shared itinerary")],
    );
    for (id, metadata) in [
        ("root", serde_json::json!(["hana"])),
        ("missing-object", serde_json::Value::Null),
        ("array", serde_json::json!({"characterId":["hana"]})),
        ("number", serde_json::json!({"universeId":42})),
        ("null", serde_json::json!({"characterId":null})),
        ("blank", serde_json::json!({"universeId":"  "})),
        ("character", serde_json::json!({"characterId":"hana"})),
        ("universe", serde_json::json!({"universeId":"tokyo"})),
    ] {
        seed_session_with_metadata(&db, id, metadata, &[(today, "Private itinerary")]);
    }
    let foreign = StoredSummary {
        id: "foreign".into(),
        day: "1999-12-31".into(),
        content: "Another universe".into(),
        source_session_ids: vec![],
        token_estimate: 3,
        created_at: 1,
        character_id: None,
        universe_id: Some("tokyo".into()),
    };
    let summaries = SummaryRepo::new(db.clone());
    summaries.insert(&foreign).unwrap();
    let task = tokio::spawn({
        let h = h.clone();
        async move {
            h.rebuild_summaries(
                MemoryScope::default(),
                SummaryRange::Today,
                StoryCancellation::default(),
            )
            .await
        }
    });
    let completion = next(&mut calls).await;
    let messages = &completion.request.messages;
    assert!(messages
        .iter()
        .any(|m| m.content.contains("Shared itinerary")));
    assert!(!messages
        .iter()
        .any(|m| m.content.contains("Private itinerary")));
    finish(completion, "Shared travel plans");
    let result = task.await.unwrap().unwrap();
    assert_eq!((result.created, result.updated, result.pruned), (1, 0, 2));
    let saved = summaries.list_by_day(&format_local_day_key(today)).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].content, "Shared travel plans");
    assert_eq!(saved[0].source_session_ids, ["legacy"]);
    assert!(saved[0].character_id.is_none() && saved[0].universe_id.is_none());
    assert_eq!(archive_state(&db), (archived - 2, false));
    assert_eq!(summaries.list_by_day(&foreign.day).unwrap(), [foreign]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn ignored_summary_insert_rolls_back_previous_day_and_preserves_retention() {
    check_ignored_summary_write(
        "create trigger ignore_second_summary before insert on summaries
         when new.content = 'Second block' begin select raise(ignore); end;",
    )
    .await;
}

#[tokio::test]
async fn ignored_retention_deletes_roll_back_generation_summaries_and_embeddings() {
    check_ignored_summary_write(
        "create trigger keep_summary before delete on summaries
         when old.id = 'archive-0' begin select raise(ignore); end;",
    )
    .await;
    check_ignored_summary_write(
        "create trigger keep_embedding before delete on memory_embeddings
         when old.id = 'summary:archive-0' begin select raise(ignore); end;",
    )
    .await;
}

async fn check_ignored_summary_write(trigger: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let h = runtime.handle();
    h.select_provider("controlled", "summary-model")
        .await
        .unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let owner = MemoryScope::default();
    let archived = seed_excess_summaries(&db, &owner);
    let first = 1_700_000_000_000;
    seed_session_with_metadata(
        &db,
        "legacy",
        serde_json::json!({}),
        &[(first, "First"), (first + 3 * 86_400_000, "Second")],
    );
    db.with_connection(|c| {
        c.execute_batch(trigger)?;
        Ok(())
    })
    .unwrap();
    let before = h.summaries(owner.clone(), None).await.unwrap();
    let mut events = h.subscribe();
    let task = tokio::spawn({
        let h = h.clone();
        let owner = owner.clone();
        async move {
            h.rebuild_summaries(owner, SummaryRange::All, StoryCancellation::default())
                .await
        }
    });
    finish(next(&mut calls).await, "First block");
    finish(next(&mut calls).await, "Second block");
    assert!(matches!(
        task.await.unwrap(),
        Err(StoryError::Runtime(RuntimeError::Store))
    ));
    assert_eq!(h.summaries(owner, None).await.unwrap(), before);
    assert_eq!(archive_state(&db), (archived, true));
    assert_memory_changes(&mut events, 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn yesterday_rebuild_is_idempotent_and_unavailable_provider_never_prunes() {
    check_yesterday_rebuild(
        scope("hana", "tokyo"),
        serde_json::json!({"characterId":"hana","universeId":"tokyo"}),
    )
    .await;
    check_yesterday_rebuild(MemoryScope::default(), serde_json::json!({})).await;
}

async fn check_yesterday_rebuild(owner: MemoryScope, metadata: serde_json::Value) {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let h = runtime.handle();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let archived = seed_excess_summaries(&db, &owner);
    let now = now_ms();
    let day = previous_local_day_key(now);
    // Pick a real instant on the preceding civil date even across a DST change.
    let yesterday = (1..=48)
        .map(|hours| now - hours * 3_600_000)
        .find(|&instant| format_local_day_key(instant) == day)
        .unwrap();
    seed_session_with_metadata(
        &db,
        "observatory",
        metadata,
        &[(yesterday, "Yesterday at the observatory")],
    );
    let foreign = StoredSummary {
        id: "universe-only".into(),
        day: day.clone(),
        content: "Different owner".into(),
        source_session_ids: vec![],
        token_estimate: 2,
        created_at: yesterday,
        character_id: None,
        universe_id: Some("tokyo".into()),
    };
    SummaryRepo::new(db.clone()).insert(&foreign).unwrap();
    assert!(matches!(
        h.rebuild_summaries(
            owner.clone(),
            SummaryRange::Yesterday,
            StoryCancellation::default()
        )
        .await,
        Err(StoryError::ProviderUnavailable)
    ));
    assert_eq!(archive_state(&db), (archived, true));
    h.select_provider("controlled", "summary-model")
        .await
        .unwrap();
    let mut events = h.subscribe();
    let task = tokio::spawn({
        let h = h.clone();
        let owner = owner.clone();
        async move {
            h.rebuild_summaries(owner, SummaryRange::Yesterday, StoryCancellation::default())
                .await
        }
    });
    finish(next(&mut calls).await, "Yesterday's observatory visit");
    let result = task.await.unwrap().unwrap();
    assert_eq!((result.created, result.updated, result.pruned), (1, 0, 0));
    assert_memory_changes(&mut events, 1);
    assert_eq!(archive_state(&db), (archived, true));
    let original = h.summaries(owner.clone(), None).await.unwrap();
    assert!(original.contains(&foreign));
    let created = original
        .iter()
        .find(|row| row.content == "Yesterday's observatory visit")
        .unwrap();
    assert_eq!(created.day, day);
    assert_eq!(created.source_session_ids, ["observatory"]);
    assert_eq!(created.character_id.as_deref(), owner.character_id());
    assert_eq!(created.universe_id.as_deref(), owner.universe_id());
    let result = h
        .rebuild_summaries(
            owner.clone(),
            SummaryRange::Yesterday,
            StoryCancellation::default(),
        )
        .await
        .unwrap();
    assert_eq!((result.created, result.updated, result.pruned), (0, 0, 0));
    assert!(calls.try_recv().is_err());
    assert_memory_changes(&mut events, 0);
    assert_eq!(archive_state(&db), (archived, true));
    assert_eq!(h.summaries(owner, None).await.unwrap(), original);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn runtime_shutdown_cancels_held_story_work_without_durable_progress() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, mut calls) = open(paths.clone());
    let h = runtime.handle();
    h.select_provider("controlled", "story-model")
        .await
        .unwrap();
    let task = tokio::spawn({
        let h = h.clone();
        async move {
            h.advance_story(
                request("hana", 0, StoryAction::Begin("A quiet evening".into())),
                StoryCancellation::default(),
            )
            .await
        }
    });
    let held = next(&mut calls).await;
    tokio::time::timeout(Duration::from_secs(3), runtime.shutdown())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(task.await.unwrap(), Err(StoryError::Cancelled)));
    assert!(held.chunks.send(Ok(ChatChunk::text("late"))).is_err());
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert!(reopened
        .handle()
        .story_state("hana")
        .await
        .unwrap()
        .transcript
        .is_empty());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn actual_event_ledger_is_newest_first_bounded_and_clear_preserves_memory() {
    use anima_core::{AiriSystemEvent, EventCategory};
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = scope("hana", "tokyo");
    let id = h
        .append_journal(
            owner.clone(),
            JournalKind::Note,
            "Keep this memory".into(),
            None,
        )
        .await
        .unwrap();
    for (id, text) in [
        ("alpha", "Alpha scope event one"),
        ("beta", "Beta scope event two"),
    ] {
        h.append_event(AiriSystemEvent {
            id: id.into(),
            timestamp: 1_700_000_000_000,
            iso_time: String::new(),
            category: EventCategory::Chat,
            event_type: "turn.complete".into(),
            source: "story-test".into(),
            text_summary: text.into(),
            autonomous: Some(false),
            payload: None,
            inspectable: Some(false),
        })
        .await
        .unwrap();
    }
    let first = h.recent_events(10).await.unwrap();
    assert_eq!(
        first
            .iter()
            .map(|event| event.id.as_str())
            .collect::<Vec<_>>(),
        ["beta", "alpha"]
    );
    let text = h.recent_event_text(10).await.unwrap();
    assert!(text.contains("Alpha scope event one") && text.contains("Beta scope event two"));
    h.clear_events().await.unwrap();
    assert!(h.recent_events(10).await.unwrap().is_empty());
    assert!(h.recent_event_text(10).await.unwrap().is_empty());
    for i in 0..502 {
        h.append_event(AiriSystemEvent {
            id: format!("event-{i}"),
            timestamp: 1_700_000_000_000 + i,
            iso_time: String::new(),
            category: EventCategory::Chat,
            event_type: "turn.complete".into(),
            source: "story-test".into(),
            text_summary: format!("Event {i}"),
            autonomous: Some(false),
            payload: None,
            inspectable: Some(false),
        })
        .await
        .unwrap();
    }
    let events = h.recent_events(usize::MAX).await.unwrap();
    assert_eq!(events.len(), 500);
    assert_eq!(events.first().unwrap().id, "event-501");
    assert_eq!(events.last().unwrap().id, "event-2");
    assert_eq!(
        h.recent_events(1).await.unwrap()[0].text_summary,
        "Event 501"
    );
    assert!(!events[0].iso_time.is_empty());
    h.clear_events().await.unwrap();
    assert!(h.recent_events(10).await.unwrap().is_empty());
    assert!(h.recent_event_text(10).await.unwrap().is_empty());
    let rows = h
        .search_journal(owner, "", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(rows.entries[0].id, id);
    assert_eq!(rows.entries[0].content, "Keep this memory");
    runtime.shutdown().await.unwrap();
}
