// SPDX-License-Identifier: MIT

//! Ported app-chat legacy cases: decoded request contract, typed turn outcomes,
//! attachment validation/persistence, persona composition, and ACT cues.

use anima_core::acting::ActCue;
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::chat::{TurnError, TurnOutcome, TurnSnapshot};
use anima_runtime::events::CueParser;
use anima_runtime::{ProfilePaths, Runtime, RuntimeHandle};
use anima_types::{
    validate_chat_attachments, AttachmentDescriptor, ChatSendRequest, CueKind, PersonaPrompt,
    CHAT_ATTACHMENT_MAX_BYTES, CHAT_ATTACHMENT_MAX_COUNT, CHAT_ATTACHMENT_MAX_TOTAL_BYTES,
};
use async_trait::async_trait;
use futures_util::stream;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

fn cues(input: &str) -> Vec<ActCue> {
    let mut parser = CueParser::default();
    parser.feed(input, true)
}

fn split_cues(parts: &[&str]) -> Vec<ActCue> {
    let mut parser = CueParser::default();
    let mut out = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        out.extend(parser.feed(part, index + 1 == parts.len()));
    }
    out
}

fn attachment(
    mime: &str,
    bytes: usize,
    name: Option<&str>,
    url: Option<&str>,
) -> AttachmentDescriptor {
    AttachmentDescriptor {
        mime_type: mime.into(),
        data: vec![0u8; bytes].into(),
        file_name: name.map(str::to_owned),
        url: url.map(str::to_owned),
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

struct ScriptedProvider;

#[async_trait]
impl ChatProvider for ScriptedProvider {
    fn id(&self) -> &str {
        "scripted"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(vec![])
    }

    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        let text = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == anima_llm::Role::User)
            .map(|message| message.content.as_str())
            .unwrap_or("");
        match text {
            "cancel-me" => Ok(Box::pin(stream::pending::<Result<ChatChunk, LlmError>>())),
            "fail" => Ok(Box::pin(stream::iter(vec![Err(LlmError::Provider(
                "boom".into(),
            ))]))),
            "joy" => Ok(Box::pin(stream::iter(vec![
                Ok(ChatChunk::text("hel<|ACT:emotion=")),
                Ok(ChatChunk::text("\"joy\",intensity=0.85,duration=2.5|>lo")),
                Ok(ChatChunk::finish("stop")),
            ]))),
            _ => Ok(Box::pin(stream::iter(vec![
                Ok(ChatChunk::text("Hi")),
                Ok(ChatChunk::finish("stop")),
            ]))),
        }
    }
}

fn open_runtime() -> (tempfile::TempDir, Runtime) {
    let temporary = tempfile::tempdir().unwrap();
    let providers: HashMap<String, Arc<dyn ChatProvider>> = HashMap::from([(
        "scripted".into(),
        Arc::new(ScriptedProvider) as Arc<dyn ChatProvider>,
    )]);
    let runtime =
        Runtime::open_with_providers(ProfilePaths::preview(temporary.path()).unwrap(), providers)
            .unwrap();
    (temporary, runtime)
}

async fn terminal(handle: &RuntimeHandle, session: &str) -> TurnSnapshot {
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
    .expect("the authoritative turn must reach a terminal state")
}

#[test]
fn legacy_request_defaults_and_empty_attachments_validate() {
    let legacy = request("s1", "hi");
    assert_eq!(legacy.session_id, "s1");
    assert_eq!(legacy.content, "hi");
    assert!(!legacy.gen_ui);
    assert!(legacy.persona.is_none());
    assert!(legacy.scene_hint.is_none());
    assert!(!legacy.trigger_only);
    assert!(legacy.attachments.is_empty());
    assert!(legacy.validate().is_ok());

    let mut explicit_empty = request("s1", "hi");
    explicit_empty.attachments = vec![];
    assert!(explicit_empty.validate().is_ok());
    assert!(explicit_empty.attachments.is_empty());

    let mut missing_content = request("s", "");
    missing_content.attachments = vec![];
    assert_eq!(missing_content.validate(), Err("empty content"));
}

#[test]
fn persona_prompt_join_orders_sections_and_rejects_wire_overrides() {
    let persona: PersonaPrompt = serde_json::from_value(serde_json::json!({
        "systemPrompt": "SYS",
        "nickname": "Ari",
        "description": "A curious companion",
        "personality": "Playful",
        "scenario": "A sunny balcony",
        "greetings": ["Hi!", "Hello!"],
        "actingDirectives": ["ACT1", "ACT2"],
        "artistryInstruction": "ART",
        "textJournalInstruction": "JOURNAL",
        "sandboxInstruction": "SANDBOX",
        "datingSimPremise": "PREMISE",
        "datingSimAppearances": "LOOKS",
        "datingSimScene": "PLACE",
    }))
    .unwrap();
    let expected = [
        "SYS",
        "Nickname: Ari",
        "A curious companion",
        "Playful",
        "A sunny balcony",
        "Greetings / Dialog Starters:\n- Hi!\n- Hello!",
        "ACT1",
        "ACT2",
        "ART",
        "JOURNAL",
        "SANDBOX",
        "The user wants to customize or tweak the premise of this encounter, please adjust to the text below: PREMISE",
        "This is what your appearance is for this story. Try to make it work with your known appearance; you're free to modify or adjust as needed: LOOKS",
        "The setting and location for this encounter is: PLACE",
    ]
    .join("\n");
    let joined = persona.join();
    assert_eq!(joined, expected);
    assert!(joined.contains("The setting and location for this encounter is: PLACE"));

    for forbidden in ["system", "a2ui", "genUi"] {
        let value = serde_json::json!({ forbidden: "daemon-owned" });
        assert!(
            serde_json::from_value::<PersonaPrompt>(value).is_err(),
            "persona must reject `{forbidden}` at the decode boundary"
        );
    }
}

#[test]
fn attachment_validation_accepts_empty_single_and_total_budget() {
    assert!(validate_chat_attachments(&[]).is_ok());
    let one = attachment(
        "image/png",
        CHAT_ATTACHMENT_MAX_BYTES,
        Some("shot.png"),
        None,
    );
    assert!(validate_chat_attachments(std::slice::from_ref(&one)).is_ok());
    let at_total: Vec<_> = (0..CHAT_ATTACHMENT_MAX_TOTAL_BYTES / CHAT_ATTACHMENT_MAX_BYTES)
        .map(|_| one.clone())
        .collect();
    assert!(validate_chat_attachments(&at_total).is_ok());
    assert_eq!(at_total.len(), CHAT_ATTACHMENT_MAX_COUNT - 1);

    let mut over_total = at_total.clone();
    over_total.push(attachment("image/png", 1, Some("tiny.png"), None));
    assert_eq!(over_total.len(), CHAT_ATTACHMENT_MAX_COUNT);
    assert_eq!(
        validate_chat_attachments(&over_total),
        Err("attachments too large")
    );
}

#[tokio::test]
async fn decoded_attachment_metadata_preserves_mime_name_and_url_in_history() {
    let (_temporary, runtime) = open_runtime();
    let handle = runtime.handle();
    let mut send = request("attachment-history", "look");
    send.attachments = vec![attachment(
        "Image/PNG",
        3,
        Some("shot.png"),
        Some("file:///shot.png"),
    )];
    let reply = handle.send(send).await.unwrap();
    assert_eq!(
        terminal(&handle, "attachment-history").await.message_id,
        reply.message_id
    );
    let history = handle.history("attachment-history").await.unwrap();
    let saved = &history[0].metadata["attachments"][0];
    assert_eq!(saved["mimeType"], "image/png");
    assert_eq!(saved["fileName"], "shot.png");
    assert_eq!(saved["url"], "file:///shot.png");
    assert_eq!(saved["data"].as_str().unwrap(), "AAAA");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn persona_wire_overrides_and_tool_opt_in_fail_closed() {
    let (_temporary, runtime) = open_runtime();
    let handle = runtime.handle();
    let mut denied = request("bypass-tools", "hi");
    denied.tools_enabled = true;
    assert!(matches!(
        handle.send(denied).await,
        Err(TurnError::PermissionRequired)
    ));
    assert!(handle.history("bypass-tools").await.unwrap().is_empty());
    assert!(handle.session("bypass-tools").await.unwrap().is_none());

    for payload in [
        serde_json::json!({"system": "override"}),
        serde_json::json!({"a2ui": true}),
        serde_json::json!({"genUi": true}),
        serde_json::json!({"systemPrompt": {"nested": "injection"}}),
    ] {
        assert!(serde_json::from_value::<PersonaPrompt>(payload).is_err());
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn terminal_outcomes_distinguish_complete_cancelled_and_failed() {
    let (_temporary, runtime) = open_runtime();
    let handle = runtime.handle();
    handle
        .select_provider("scripted", "chat-model")
        .await
        .unwrap();

    handle
        .send(request("complete-session", "hello"))
        .await
        .unwrap();
    assert_eq!(
        terminal(&handle, "complete-session").await.outcome,
        Some(TurnOutcome::Complete)
    );

    let cancelled_reply = handle
        .send(request("cancel-session", "cancel-me"))
        .await
        .unwrap();
    assert!(handle
        .stop("cancel-session", &cancelled_reply.message_id)
        .await
        .unwrap());
    let cancelled = terminal(&handle, "cancel-session").await;
    assert_eq!(cancelled.outcome, Some(TurnOutcome::Cancelled));
    assert_eq!(cancelled.text, "");

    handle.send(request("fail-session", "fail")).await.unwrap();
    let failed = terminal(&handle, "fail-session").await;
    assert_eq!(failed.outcome, Some(TurnOutcome::Failed));
    assert_eq!(failed.text, "");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn split_act_markers_produce_timed_joy_cue_and_cancel_persists_text() {
    let (_temporary, runtime) = open_runtime();
    let handle = runtime.handle();
    handle
        .select_provider("scripted", "chat-model")
        .await
        .unwrap();
    let mut events = handle.subscribe();
    handle.send(request("joy-session", "joy")).await.unwrap();
    let done = terminal(&handle, "joy-session").await;
    assert_eq!(done.outcome, Some(TurnOutcome::Complete));
    assert_eq!(
        done.text,
        "hel<|ACT:emotion=\"joy\",intensity=0.85,duration=2.5|>lo"
    );
    let mut cue = None;
    while let Ok(event) = events.try_recv() {
        if let anima_runtime::AppEvent::Cue { cue: parsed, .. } = event {
            cue = Some(parsed);
        }
    }
    let cue = cue.expect("joy cue must be emitted once");
    assert_eq!(cue.kind, CueKind::Emotion);
    assert_eq!(cue.tag, "joy");
    assert_eq!(cue.intensity, 0.85);
    assert_eq!(cue.duration_ms, Some(2500));

    let reply = handle
        .send(request("cancel-text", "cancel-me"))
        .await
        .unwrap();
    assert!(handle.stop("cancel-text", &reply.message_id).await.unwrap());
    assert_eq!(
        terminal(&handle, "cancel-text").await.outcome,
        Some(TurnOutcome::Cancelled)
    );
    assert_eq!(
        handle.history("cancel-text").await.unwrap()[0].content,
        "cancel-me"
    );
    runtime.shutdown().await.unwrap();
}

#[test]
fn aura_aliases_to_vfx_and_actor_marker_scopes_following_cues() {
    let got = cues(r#"<|ACT:aura="fire"|>"#);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].tag, "fire");
    assert_eq!(got[0].kind, CueKind::Vfx);

    let got = split_cues(&["<|ACTOR:hero_1|>", "<|ACT:emotion=happy|>"]);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].actor_id, "hero_1");
    assert_eq!(got[0].tag, "happy");
}

#[test]
fn act_byte_splitting_matches_single_chunk_with_expected_cues() {
    let input = r#"<|ACT:{"emotion":{"name":"happy","intensity":0.8,"duration":3}}|><|ACT:emotion="sad",motion="wave"|>"#;
    let single = cues(input);
    for (index, _) in input.char_indices().chain([(input.len(), ' ')]) {
        let split = split_cues(&[&input[..index], &input[index..]]);
        assert_eq!(split, single, "split at byte {index}");
    }
    assert_eq!(single.len(), 3);
    assert_eq!(
        (single[0].kind, single[0].tag.as_str()),
        (CueKind::Emotion, "happy")
    );
    assert!((single[0].intensity - 0.8).abs() < 1e-6);
    assert_eq!(single[0].duration_ms, Some(3000));
    assert_eq!(
        (single[1].kind, single[1].tag.as_str()),
        (CueKind::Emotion, "sad")
    );
    assert_eq!(single[1].duration_ms, None);
    assert_eq!(
        (single[2].kind, single[2].tag.as_str()),
        (CueKind::Motion, "wave")
    );
    assert_eq!(single[2].duration_ms, None);
}

#[test]
fn oversized_unclosed_tail_resets_for_next_message() {
    let padding = "x".repeat(1100);
    let unclosed = format!(r#"<|ACT:{{"emotion":"happy","padding":"{padding}""#);
    assert!(unclosed.len() > 1024);
    let mut parser = CueParser::default();
    assert!(parser.feed(&unclosed, false).is_empty());
    assert!(
        parser.feed("", true).is_empty(),
        "unclosed tail must emit no cue"
    );
    let got = parser.feed(r#"<|ACT:{"emotion":"calm"}|>"#, true);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].tag, "calm");
}

#[test]
fn act_json_duration_alias_and_identity() {
    let got = cues(
        r#"<|aCt {"emotion":{"name":"HAPPY","intensity":0.8,"duration":3},"motion":"Peace_Sign","vfx":"magic","aura":"fire","duration":4}|>"#,
    );
    assert_eq!(got.len(), 4);
    assert_eq!(got[0].tag, "happy");
    assert!((got[0].intensity - 0.8).abs() < 1e-6);
    assert_eq!(got[0].duration_ms, Some(3000));
    assert_eq!(got[1].duration_ms, Some(4000));
    assert_eq!(
        (got[1].kind, got[1].tag.as_str()),
        (CueKind::Motion, "Peace_Sign")
    );
    assert_eq!((got[2].kind, got[2].tag.as_str()), (CueKind::Vfx, "magic"));
    assert_eq!((got[3].kind, got[3].tag.as_str()), (CueKind::Vfx, "fire"));
    assert!(got.iter().all(|cue| cue.actor_id == "default"));
}

#[test]
fn act_brace_defaults_and_dedup() {
    let got = cues(r#"<|ACT:"emotion":"happy","vfx":"fire","aura":"fire"|}"#);
    assert_eq!(got.len(), 2, "aura and vfx must not execute twice");
    assert_eq!(got[0].intensity, 1.0);
    assert_eq!(got[0].duration_ms, None);
    assert_eq!(got[1].kind, CueKind::Vfx);
    assert_eq!(got[1].tag, "fire");
}

#[test]
fn act_short_colon_legacy_and_ms_override() {
    let got = cues(
        r#"<|act:emotion:'HAPPY',motion=wave,intensity:'0.8',duration:3,duration_ms=125,actor=Hero_1><|ACT:emotion=calm|>"#,
    );
    assert_eq!(got.len(), 3);
    assert!((got[0].intensity - 0.8).abs() < 1e-6);
    assert_eq!(got[0].duration_ms, Some(125));
    assert_eq!(got[0].actor_id, "hero_1");
    assert_eq!(
        got[2].intensity, 0.7,
        "short form keeps the historical default"
    );
    assert_eq!(
        got[2].actor_id, "default",
        "explicit actor does not switch the turn"
    );
}

#[test]
fn act_every_delta_boundary_preserves_actor_and_cues() {
    let input = "雪<|ACTOR:hero_1|><|ACT:{\"emotion\":\"HAPPY\"}|><|ACT motion=wave>";
    for split in input
        .char_indices()
        .map(|(index, _)| index)
        .chain([input.len()])
    {
        let got = split_cues(&[&input[..split], &input[split..]]);
        assert_eq!(got.len(), 2, "split at byte {split}");
        assert!(got.iter().all(|cue| cue.actor_id == "hero_1"));
    }
}

#[test]
fn act_actor_is_turn_scoped_and_explicit_actor_wins() {
    let mut m = CueParser::default();
    let mut other = CueParser::default();
    let mut again = CueParser::default();
    let mut got = Vec::new();
    got.extend(m.feed("<|ACTOR:Hero_1|><|ACT:emotion=happy|>", false));
    got.extend(other.feed("<|ACT:emotion=happy|>", true));
    got.extend(m.feed(
        "<|ACT:emotion=calm,actor=other|><|ACTOR:bad/actor|><|ACT:motion=wave|>",
        true,
    ));
    got.extend(again.feed("<|ACT:emotion=happy|>", true));
    assert_eq!(
        got.iter()
            .map(|cue| cue.actor_id.as_str())
            .collect::<Vec<_>>(),
        ["Hero_1", "default", "other", "Hero_1", "default"]
    );
}

#[test]
fn act_bounds_recovery_and_unsupported_calls() {
    let mut parser = CueParser::default();
    let oversized = format!(
        r#"<|ACT:{{"emotion":"happy","padding":"{}"}}}}|>"#,
        "雪".repeat(1100)
    );
    assert!(parser.feed(&oversized, false).is_empty());
    let recovers = parser.feed(
        r#"<|ACT:{"call":{"name":"exec"},"emotion":"bad/tag","motion":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}|><|ACT:{"emotion":"happy"}|>"#,
        true,
    );
    assert_eq!(
        recovers.len(),
        1,
        "unsafe, oversized, and arbitrary calls must not dispatch"
    );
    assert_eq!(recovers[0].tag, "happy");
}

#[test]
fn act_json_finite_numbers_and_object_duration() {
    let got = cues(
        r#"<|ACT:{"emotion":{"name":"happy","intensity":9,"duration":"0"},"motion":{"name":"wave","duration":"2.5"},"duration":"4","duration_ms":900}|>"#,
    );
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].intensity, 1.0);
    assert_eq!(got[0].duration_ms, Some(0));
    assert_eq!(got[1].duration_ms, Some(2500));
}
