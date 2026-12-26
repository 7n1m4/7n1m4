// SPDX-License-Identifier: MIT
//! Legacy story, dating-simulation, vision and user-profile cases exercised
//! through their surviving typed owners (types, core evaluator/vision, runtime
//! story and profile-aware chat). The daemon RPC frame shapes are gone.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anima_core::chat::ChatService;
use anima_core::dating_sim::evaluate_with_settings;
use anima_core::dating_sim_choices::ParseError;
use anima_core::settings::{DatingSimSettings, UserProfileSettings};
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo, Role};
use anima_runtime::chat::TurnOutcome;
use anima_runtime::{ProfilePaths, Runtime, RuntimeHandle};
use anima_store::{Database, DatingSimStateRepo};
use anima_types::{
    ChatSendRequest, DatingSimGenerateNarrativeReply, DatingSimGenerateNarrativeRequest,
    VisionDescribeRequest,
};
use async_trait::async_trait;
use serde_json::json;

struct RecordingProvider {
    requests: Mutex<Vec<ChatRequest>>,
    reply: &'static str,
}

#[async_trait]
impl ChatProvider for RecordingProvider {
    fn id(&self) -> &str {
        "capture"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(Vec::new())
    }

    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        self.requests.lock().unwrap().push(request);
        Ok(Box::pin(futures_util::stream::iter([
            Ok(ChatChunk::text(self.reply)),
            Ok(ChatChunk::finish("stop")),
        ])))
    }
}

async fn chat_prompt(
    handle: &RuntimeHandle,
    provider: &RecordingProvider,
    character: &str,
    excluded: &[&str],
) -> String {
    // A named, fresh session keeps history and automatic title requests out of the capture.
    let session = handle
        .create_session_with_metadata("Settings regression", json!({"characterId": character}))
        .await
        .unwrap();
    let mut turn = handle.subscribe_turn(&session.id).await.unwrap();
    let revision = handle.history_revision(&session.id).unwrap();
    let request = ChatSendRequest {
        session_id: session.id,
        content: "Tell me about the stars.".into(),
        gen_ui: false,
        persona: None,
        attachments: Vec::new(),
        tools_enabled: false,
        trigger_only: false,
        scene_hint: None,
    };
    handle
        .send_for_character(request, character, revision, None)
        .await
        .unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(outcome) = turn.changed().await.unwrap().outcome {
                break outcome;
            }
        }
    })
    .await
    .expect("chat turn did not finish");
    assert_eq!(outcome, TurnOutcome::Complete);

    let mut requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let request = requests.pop().unwrap();
    for text in request
        .system
        .iter()
        .chain(request.messages.iter().map(|m| &m.content))
    {
        assert!(
            !excluded.iter().any(|marker| text.contains(*marker)),
            "unexpected profile data in provider request"
        );
    }
    request
        .system
        .or_else(|| {
            request
                .messages
                .into_iter()
                .find(|m| m.role == Role::System)
                .map(|m| m.content)
        })
        .expect("missing system prompt")
}

#[test]
fn narrative_request_and_reply_preserve_documented_camel_case_fields() {
    let minimal: DatingSimGenerateNarrativeRequest =
        serde_json::from_value(json!({ "context": "A quiet cafe." })).unwrap();
    assert_eq!(minimal.context, "A quiet cafe.");
    assert!(minimal.character_id.is_none());
    assert!(minimal.universe_id.is_none());
    assert!(minimal.mood.is_none());
    let serialized = serde_json::to_value(&minimal).unwrap();
    assert!(serialized.get("characterId").is_none());
    assert!(serialized.get("universeId").is_none());

    let full: DatingSimGenerateNarrativeRequest = serde_json::from_value(json!({
        "characterId": "c1",
        "universeId": "u1",
        "context": "ctx",
        "mood": 42.5,
        "intimacy": 10.0,
    }))
    .unwrap();
    let value = serde_json::to_value(&full).unwrap();
    assert_eq!(value["characterId"], json!("c1"));
    assert_eq!(value["universeId"], json!("u1"));
    assert_eq!(value["mood"], json!(42.5));
    assert_eq!(value["intimacy"], json!(10.0));
    assert!(value.get("character_id").is_none());
    let round: DatingSimGenerateNarrativeRequest = serde_json::from_value(value).unwrap();
    assert_eq!(round, full);

    let reply = DatingSimGenerateNarrativeReply {
        subtitle: "She smiles.".into(),
        choices: vec!["Ask about her day".into(), "Offer tea".into()],
        provider_id: "openai".into(),
        model: "gpt-4o-mini".into(),
    };
    let value = serde_json::to_value(&reply).unwrap();
    assert_eq!(value["subtitle"], json!("She smiles."));
    assert_eq!(value["choices"], json!(["Ask about her day", "Offer tea"]));
    assert_eq!(value["providerId"], json!("openai"));
    assert_eq!(value["model"], json!("gpt-4o-mini"));
    let decoded: DatingSimGenerateNarrativeReply = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, reply);
}

#[test]
fn evaluator_applies_exact_deltas_and_rejects_malformed_input() {
    let settings = DatingSimSettings::default();
    let outcome = evaluate_with_settings(
        r#"{"intimacyChange":5,"tensionChange":-2,"mood":"happy"}"#,
        10.0,
        20.0,
        &settings,
    )
    .unwrap();
    assert_eq!((outcome.intimacy, outcome.tension), (15.0, 18.0));
    assert_eq!(outcome.mood.as_deref(), Some("happy"));

    let no_json = evaluate_with_settings("not json", 10.0, 20.0, &settings).unwrap_err();
    assert_eq!(no_json, ParseError::NoJsonObject);
    assert_eq!(no_json.to_string(), "No JSON object found in response");
    let malformed = evaluate_with_settings("{not valid json}", 10.0, 20.0, &settings).unwrap_err();
    assert!(
        matches!(malformed, ParseError::InvalidJson(_)),
        "{malformed:?}"
    );
    assert!(
        malformed.to_string().starts_with("Invalid JSON object: "),
        "{malformed}"
    );
    let plain = evaluate_with_settings("hello", 10.0, 20.0, &settings).unwrap_err();
    assert_eq!(plain, ParseError::NoJsonObject);

    // With intimacy gating off, the reported intimacy stays fixed while tension still applies.
    let ungated = DatingSimSettings {
        intimacy_gating: false,
        ..DatingSimSettings::default()
    };
    let locked = evaluate_with_settings(
        r#"{"intimacyChange":5,"tensionChange":-2,"mood":"happy"}"#,
        10.0,
        20.0,
        &ungated,
    )
    .unwrap();
    assert_eq!((locked.intimacy, locked.tension), (10.0, 18.0));
    assert_eq!(locked.mood.as_deref(), Some("happy"));
}

#[tokio::test]
async fn universe_id_is_normalized_to_absence_for_nonstrings_empty_and_saved_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let repo = DatingSimStateRepo::new(db);
    repo.set(
        "numeric",
        r#"{"characterId":"numeric","universeId":42,"choices":["Go"]}"#,
    )
    .unwrap();
    repo.set(
        "empty",
        r#"{"characterId":"empty","universeId":"","choices":["Go"]}"#,
    )
    .unwrap();
    repo.set(
        "present",
        r#"{"characterId":"present","universeId":"uni-9","mood":30,"intimacy":42.5,"transcript":["hi"]}"#,
    )
    .unwrap();
    assert_eq!(
        handle.story_state("numeric").await.unwrap().universe_id,
        None
    );
    assert_eq!(handle.story_state("empty").await.unwrap().universe_id, None);
    assert_eq!(
        handle
            .story_state("present")
            .await
            .unwrap()
            .universe_id
            .as_deref(),
        Some("uni-9")
    );

    let mut state = handle.story_state("present").await.unwrap();
    state.universe_id = None;
    let revision = state.revision;
    let state = handle.save_story(state, revision).await.unwrap();
    assert_eq!(state.universe_id, None);
    let raw = DatingSimStateRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap())
        .get("present")
        .unwrap()
        .unwrap();
    assert!(
        !raw.contains("universeId"),
        "absent universe must stay omitted from persisted JSON"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn chat_injects_only_an_explicitly_saved_nonempty_user_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let provider = Arc::new(RecordingProvider {
        requests: Mutex::new(Vec::new()),
        reply: "ok",
    });
    let providers: HashMap<String, Arc<dyn ChatProvider>> = HashMap::from([(
        "capture".to_string(),
        provider.clone() as Arc<dyn ChatProvider>,
    )]);
    let runtime = Runtime::open_with_providers(paths, providers).unwrap();
    let handle = runtime.handle();
    handle
        .select_provider("capture", "chat-model")
        .await
        .unwrap();

    let card = handle
        .create_card(
            "Aria",
            json!({"name":"Aria", "system_prompt":"You are an astronomer."}).to_string(),
        )
        .await
        .unwrap();
    let original = chat_prompt(&handle, &provider, &card.id, &["[User Profile]", "Richy"]).await;
    assert!(original.starts_with("You are an astronomer.\n"));

    const VOICE_ID: &str = "voice-only-not-a-prompt";
    handle
        .update::<UserProfileSettings>(|profile| {
            profile.name = "Ada".into();
            profile.description = "Builds telescopes.".into();
            profile.prompt = "Prefer direct explanations.".into();
            profile.voice_profile_id = VOICE_ID.into();
        })
        .await
        .unwrap();
    let saved = chat_prompt(&handle, &provider, &card.id, &[VOICE_ID]).await;
    assert!(saved.starts_with(
        "You are an astronomer.\n\n[User Profile]\n\
          Name: Ada\nDescription: Builds telescopes.\nPrompt: Prefer direct explanations.\n"
    ));

    let cleared = handle
        .update::<UserProfileSettings>(|profile| {
            profile.name = "  ".into();
            profile.description.clear();
            profile.prompt = "\n".into();
        })
        .await
        .unwrap();
    assert_eq!(cleared.voice_profile_id, VOICE_ID);
    let blank = chat_prompt(
        &handle,
        &provider,
        &card.id,
        &[
            "[User Profile]",
            "Richy",
            "Ada",
            "Builds telescopes.",
            "Prefer direct explanations.",
            VOICE_ID,
        ],
    )
    .await;
    assert!(blank.starts_with("You are an astronomer.\n"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn vision_description_sends_supplied_prompt_and_image_with_capped_tokens_and_prompt_size() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("vision.sqlite")).unwrap();
    let service = ChatService::new(db);
    let provider = Arc::new(RecordingProvider {
        requests: Mutex::new(Vec::new()),
        reply: "a chart",
    });
    service.register_client("capture", provider.clone());
    let request = VisionDescribeRequest {
        provider_id: None,
        model: None,
        image: Arc::from(&b"hello"[..]),
        mime_type: "Image/PNG".into(),
        prompt: Some("Read the title.".into()),
        timeout_ms: None,
    };
    let reply = service
        .describe_vision("capture", Default::default(), "request-model", request)
        .await
        .unwrap();
    assert_eq!(reply.provider_id, "capture");
    assert_eq!(reply.model, "request-model");
    let recorded = provider.requests.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].model, "request-model");
    assert_eq!(recorded[0].max_tokens, Some(1024));
    let message = &recorded[0].messages[0];
    assert_eq!(message.content, "Read the title.");
    assert_eq!(message.images.len(), 1);
    assert_eq!(message.images[0].mime_type, "image/png");
    assert_eq!(message.images[0].data_b64, "aGVsbG8=");
    drop(recorded);

    let oversized = VisionDescribeRequest {
        provider_id: None,
        model: None,
        image: Arc::from(&b"hello"[..]),
        mime_type: "image/png".into(),
        prompt: Some("x".repeat(2049)),
        timeout_ms: None,
    };
    let error = oversized.validate_metadata().unwrap_err();
    assert!(error.contains("prompt too large"), "{error}");
}
