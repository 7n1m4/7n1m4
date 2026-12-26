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
use anima_core::DatingSimService;
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo, Role};
use anima_runtime::chat::TurnOutcome;
use anima_runtime::providers::ProviderEdit;
use anima_runtime::story::{StoryAction, StoryCancellation, StoryError, StoryRequest, StoryState};
use anima_runtime::{ProfilePaths, Runtime, RuntimeHandle};
use anima_store::{CardRepo, Database, DatingSimStateRepo};
use anima_types::{
    ChatSendRequest, DatingSimGenerateNarrativeReply, DatingSimGenerateNarrativeRequest,
    VisionDescribeRequest,
};
use async_trait::async_trait;
use serde_json::json;

struct RecordingProvider {
    id: &'static str,
    requests: Mutex<Vec<ChatRequest>>,
    reply: &'static str,
}

impl RecordingProvider {
    fn new(id: &'static str, reply: &'static str) -> Arc<Self> {
        Arc::new(Self {
            id,
            requests: Mutex::new(Vec::new()),
            reply,
        })
    }
}

#[async_trait]
impl ChatProvider for RecordingProvider {
    fn id(&self) -> &str {
        self.id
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
        .send_for_character(request, character, revision, None, &Default::default())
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
    assert!(minimal.intimacy.is_none());
    let serialized = serde_json::to_value(&minimal).unwrap();
    assert!(serialized.get("characterId").is_none());
    assert!(serialized.get("universeId").is_none());
    assert!(serialized.get("mood").is_none());
    assert!(serialized.get("intimacy").is_none());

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

fn story_fixture(
    paths: &ProfilePaths,
    raw: &str,
    id: &'static str,
    reply: &'static str,
) -> (Runtime, Arc<RecordingProvider>) {
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    CardRepo::new(db.clone())
        .insert("c1", r#"{"name":"Hana"}"#, "Hana")
        .unwrap();
    DatingSimService::new(db).set_state("c1", raw).unwrap();
    let provider = RecordingProvider::new(id, reply);
    let providers: HashMap<String, Arc<dyn ChatProvider>> = HashMap::from([
        (id.to_owned(), provider.clone() as Arc<dyn ChatProvider>),
        (
            "unselected".to_owned(),
            RecordingProvider::new("unselected", "wrong account") as Arc<dyn ChatProvider>,
        ),
    ]);
    (
        Runtime::open_with_providers(paths.clone(), providers).unwrap(),
        provider,
    )
}

fn begin(premise: &str) -> StoryRequest {
    StoryRequest {
        character_id: "c1".into(),
        revision: 0,
        action: StoryAction::Begin(premise.into()),
    }
}

fn narrative_request(provider: &RecordingProvider, model: &str, context: &str) -> String {
    let mut requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let request = requests.pop().unwrap();
    assert_eq!(request.model, model);
    assert!(request.tools.is_empty());
    let mut messages = request.messages.into_iter();
    let system = messages.next().unwrap();
    let user = messages.next().unwrap();
    assert_eq!(system.role, Role::System);
    assert_eq!(user.role, Role::User);
    assert_eq!(user.content, format!("Here is the conversation history so far:\n{context}\n\nGenerate 4 options for what the User could say next and the subtitle."));
    assert!(messages.next().is_none());
    system.content
}

#[tokio::test]
async fn beginning_a_scene_keeps_character_metrics_optional_scope_and_provider_attribution() {
    for (id, model, universe, mood, intimacy, reply, subtitle, choices) in [
        (
            "p1",
            "m1",
            None,
            30.0,
            Some(1.5),
            r#"{"subtitle":"S","topics":["a"]}"#,
            "S",
            &["a"][..],
        ),
        (
            "prov",
            "mod",
            Some("u1"),
            0.5,
            None,
            r#"{"subtitle":"Under the rain","topics":["a","b"]}"#,
            "Under the rain",
            &["a", "b"][..],
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(tmp.path()).unwrap();
        let seed = StoryState {
            character_id: "c1".into(),
            universe_id: universe.map(str::to_owned),
            mood: Some(mood),
            intimacy,
            ..StoryState::default()
        };
        let (runtime, provider) =
            story_fixture(&paths, &serde_json::to_string(&seed).unwrap(), id, reply);
        let h = runtime.handle();
        h.select_provider(id, model).await.unwrap();
        let turn = h
            .advance_story(begin("ctx"), StoryCancellation::default())
            .await
            .unwrap();
        let system = narrative_request(&provider, model, "ctx");
        assert!(system.contains(&format!("Current mood: {mood}\n")));
        if let Some(value) = intimacy {
            assert!(system.contains(&format!("Current intimacy: {value}\n")));
        } else {
            assert!(!system.contains("Current intimacy:"));
        }
        assert_eq!(
            (turn.provider_id.as_str(), turn.model.as_str()),
            (id, model)
        );
        assert_eq!(turn.state.character_id, "c1");
        assert_eq!(turn.state.universe_id.as_deref(), universe);
        assert_eq!(
            (turn.state.mood, turn.state.intimacy),
            (Some(mood), intimacy)
        );
        assert_eq!(turn.state.subtitle, subtitle);
        assert_eq!(turn.state.choices, choices);
        assert_eq!(turn.state.transcript, ["ctx", subtitle]);
        assert_eq!(h.story_state("c1").await.unwrap(), turn.state);
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn saved_narrative_account_receives_the_selected_model_and_can_be_revoked() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let (runtime, provider) = story_fixture(
        &paths,
        r#"{"mood":42,"intimacy":12}"#,
        "openai",
        r#"{"subtitle":"A quiet smile.","topics":["Look at Orion","Share tea"]}"#,
    );
    let h = runtime.handle();
    let account = |enabled| ProviderEdit {
        id: "openai".into(),
        model: "account-default".into(),
        enabled,
        ..ProviderEdit::default()
    };
    h.save_provider(account(true)).await.unwrap();
    h.select_provider("openai", "narrative-model")
        .await
        .unwrap();
    h.save_provider(account(false)).await.unwrap();
    let before = h.story_state("c1").await.unwrap();
    assert!(matches!(
        h.advance_story(begin("User: hi"), StoryCancellation::default())
            .await,
        Err(StoryError::ProviderUnavailable)
    ));
    assert!(provider.requests.lock().unwrap().is_empty());
    assert_eq!(h.story_state("c1").await.unwrap(), before);

    h.save_provider(account(true)).await.unwrap();
    let context = "Recent conversation\nNewest conversation";
    let turn = h
        .advance_story(begin(context), StoryCancellation::default())
        .await
        .unwrap();
    let system = narrative_request(&provider, "narrative-model", context);
    assert!(system.contains("Current mood: 42\n"));
    assert!(system.contains("Current intimacy: 12\n"));
    assert_eq!(turn.provider_id, "openai");
    assert_eq!(turn.model, "narrative-model");
    assert_eq!(turn.state.subtitle, "A quiet smile.");
    assert_eq!(turn.state.choices, ["Look at Orion", "Share tea"]);
    assert_eq!(turn.state.transcript, [context, "A quiet smile."]);
    assert_eq!(h.story_state("c1").await.unwrap(), turn.state);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_premises_never_dispatch_and_legacy_overrides_cannot_redirect_a_valid_scene() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let raw = r#"{"apiKey":"CLIENT-SECRET-a","api_key":"CLIENT-SECRET-b","baseUrl":"CLIENT-SECRET-c","base_url":"CLIENT-SECRET-d","providerId":"unselected","model":"not-the-model"}"#;
    let (runtime, provider) = story_fixture(
        &paths,
        raw,
        "capture",
        r#"{"subtitle":"At dusk","topics":["Wait"]}"#,
    );
    let h = runtime.handle();
    h.select_provider("capture", "story-model").await.unwrap();
    let before = h.story_state("c1").await.unwrap();
    let exact = "é".repeat(4096);
    for premise in [
        String::new(),
        " \t\n".into(),
        "x".repeat(8193),
        format!("{exact}a"),
    ] {
        let error = h
            .advance_story(begin(&premise), StoryCancellation::default())
            .await
            .unwrap_err();
        assert!(matches!(error, StoryError::InvalidChoice));
        assert!(!error.to_string().contains("CLIENT-SECRET"));
        assert_eq!(h.story_state("c1").await.unwrap(), before);
    }
    assert!(provider.requests.lock().unwrap().is_empty());
    let turn = h
        .advance_story(begin(&exact), StoryCancellation::default())
        .await
        .unwrap();
    let system = narrative_request(&provider, "story-model", &exact);
    assert!(!system.contains("CLIENT-SECRET"));
    assert_eq!(turn.provider_id, "capture");
    assert_eq!(turn.state.transcript, [exact.as_str(), "At dusk"]);
    assert_eq!(turn.state.revision, 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn unsupported_progress_cannot_be_replaced_by_a_premise_save_or_evaluation() {
    for raw in [
        r#"{"transcript":["private scene"]"#,
        r#"["legacy progress"]"#,
        "null",
        "true",
        "7",
        r#"{"transcript":{"lines":["private scene"]}}"#,
        r#"{"transcript":[{"text":"private scene"}]}"#,
        r#"{"transcript":["",null,{"text":"private scene"}]}"#,
        r#"{"choices":"unknown format"}"#,
        r#"{"choices":[" ",{"text":"legacy choice"}]}"#,
        r#"{"choices":["A","B","C","D","E"]}"#,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(tmp.path()).unwrap();
        let (runtime, provider) = story_fixture(
            &paths,
            raw,
            "capture",
            r#"{"subtitle":"Replacement","topics":["Overwrite"]}"#,
        );
        let h = runtime.handle();
        h.select_provider("capture", "story-model").await.unwrap();
        assert!(matches!(
            h.story_state("c1").await,
            Err(StoryError::InvalidState)
        ));
        assert!(matches!(
            h.advance_story(begin("Replace"), StoryCancellation::default())
                .await,
            Err(StoryError::InvalidState)
        ));
        let empty = StoryState {
            character_id: "c1".into(),
            ..StoryState::default()
        };
        assert!(matches!(
            h.save_story(empty, 0).await,
            Err(StoryError::InvalidState)
        ));
        assert!(matches!(
            h.evaluate_story("c1", 0, r#"{"tensionChange":2}"#.into())
                .await,
            Err(StoryError::InvalidState)
        ));
        assert!(provider.requests.lock().unwrap().is_empty());
        runtime.shutdown().await.unwrap();
        let service =
            DatingSimService::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
        assert_eq!(service.get_state("c1").unwrap().as_deref(), Some(raw));
    }
}

#[tokio::test]
async fn malformed_legacy_choices_do_not_hide_or_truncate_valid_siblings() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let edge = "é".repeat(256);
    let over = format!("{edge}x");
    let raw = json!({"transcript":["Open"],"choices":[" ", over, 42, edge, "Wait"]});
    let (runtime, provider) = story_fixture(
        &paths,
        &raw.to_string(),
        "capture",
        r#"{"subtitle":"Next","topics":["Go"]}"#,
    );
    let h = runtime.handle();
    h.select_provider("capture", "story-model").await.unwrap();
    let mut initial = h.story_state("c1").await.unwrap();
    assert_eq!(initial.choices, [edge.as_str(), "Wait"]);
    initial.mood = Some(0.5);
    let edited = h.save_story(initial, 0).await.unwrap();
    let before = h
        .evaluate_story("c1", edited.revision, r#"{"tensionChange":2}"#.into())
        .await
        .unwrap();
    let stored = DatingSimStateRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap())
        .get("c1")
        .unwrap()
        .unwrap();
    let updated: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(updated["choices"], raw["choices"]);
    let choose = |choice| StoryRequest {
        character_id: "c1".into(),
        revision: before.revision,
        action: StoryAction::Choice(choice),
    };
    for bad in [" ".to_owned(), over] {
        assert!(matches!(
            h.advance_story(choose(bad), StoryCancellation::default())
                .await,
            Err(StoryError::InvalidChoice)
        ));
    }
    assert!(provider.requests.lock().unwrap().is_empty());
    assert_eq!(h.story_state("c1").await.unwrap(), before);
    let turn = h
        .advance_story(choose(edge.clone()), StoryCancellation::default())
        .await
        .unwrap();
    narrative_request(&provider, "story-model", &format!("Open\n{edge}"));
    assert_eq!(turn.state.transcript, ["Open", edge.as_str(), "Next"]);
    assert_eq!(h.story_state("c1").await.unwrap().choices, ["Go"]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mixed_legacy_transcript_keeps_opaque_entries_but_only_dialogue_reaches_the_provider() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let raw =
        r#"{"transcript":[{"text":"private scene"},"Open","",42,"Then",null],"choices":["Go"]}"#;
    let (runtime, provider) = story_fixture(
        &paths,
        raw,
        "capture",
        r#"{"subtitle":"Next","topics":["Wait"]}"#,
    );
    let h = runtime.handle();
    h.select_provider("capture", "story-model").await.unwrap();
    let mut state = h.story_state("c1").await.unwrap();
    assert_eq!(state.transcript, ["Open", "Then"]);
    let mut replacement = state.clone();
    replacement.transcript.clear();
    assert!(matches!(
        h.save_story(replacement, 0).await,
        Err(StoryError::InvalidState)
    ));
    state.mood = Some(0.5);
    let edited = h.save_story(state, 0).await.unwrap();
    let evaluated = h
        .evaluate_story("c1", edited.revision, r#"{"tensionChange":3}"#.into())
        .await
        .unwrap();
    let action = StoryRequest {
        character_id: "c1".into(),
        revision: evaluated.revision,
        action: StoryAction::Choice("Go".into()),
    };
    let turn = h
        .advance_story(action, StoryCancellation::default())
        .await
        .unwrap();
    let system = narrative_request(&provider, "story-model", "Open\nThen\nGo");
    assert!(!system.contains("private scene"));
    assert_eq!(turn.state.transcript, ["Open", "Then", "Go", "Next"]);
    assert_eq!(
        (turn.state.mood, turn.state.tension, turn.state.revision),
        (Some(0.5), 53.0, 3)
    );
    assert_eq!(h.story_state("c1").await.unwrap(), turn.state);
    runtime.shutdown().await.unwrap();
    let service = DatingSimService::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    let saved: serde_json::Value =
        serde_json::from_str(&service.get_state("c1").unwrap().unwrap()).unwrap();
    assert_eq!(
        saved["transcript"],
        json!([{"text":"private scene"}, "Open", "", 42, "Then", null, "Go", "Next"])
    );
}

#[tokio::test]
async fn absent_and_opaque_character_rows_survive_native_reads_and_rejected_edits_byte_for_byte() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let path = paths.data.join("airi.sqlite");
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let missing = h.story_state("c1").await.unwrap();
    assert_eq!(missing.character_id, "c1");
    assert!(
        missing.transcript.is_empty() && missing.subtitle.is_empty() && missing.choices.is_empty()
    );
    assert_eq!(
        (missing.mood, missing.intimacy, missing.universe_id),
        (None, None, None)
    );
    assert_eq!(missing.revision, 0);
    runtime.shutdown().await.unwrap();
    let c1 = r#"{"x":1}"#;
    let aria = r#"{"enabled":true,"variables":{"intimacy":7.0,"tension":30.0,"mood":50.0}}"#;
    {
        let service = DatingSimService::new(Database::open(&path).unwrap());
        assert_eq!(service.get_state("c1").unwrap(), None);
        service.set_state("c1", c1).unwrap();
        service.set_state("aria", aria).unwrap();
    }
    let runtime = Runtime::open(paths).unwrap();
    let h = runtime.handle();
    let first = h.story_state("c1").await.unwrap();
    assert!(first.transcript.is_empty() && first.choices.is_empty());
    let second = h.story_state("aria").await.unwrap();
    assert_eq!(
        (second.intimacy, second.tension, second.mood),
        (Some(7.0), 30.0, Some(50.0))
    );
    assert!(matches!(
        h.save_story(StoryState::default(), 0).await,
        Err(StoryError::InvalidCharacter)
    ));
    runtime.shutdown().await.unwrap();
    let service = DatingSimService::new(Database::open(&path).unwrap());
    assert_eq!(service.get_state("c1").unwrap().as_deref(), Some(c1));
    assert_eq!(service.get_state("aria").unwrap().as_deref(), Some(aria));
    assert_eq!(service.get_state("").unwrap(), None);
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
    let provider = RecordingProvider::new("capture", "ok");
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
    let provider = RecordingProvider::new("capture", "a chart");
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
