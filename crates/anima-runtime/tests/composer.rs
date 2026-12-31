// SPDX-License-Identifier: MIT

use anima_runtime::composer::{
    build_producer_messages, compile_producer_prompt, parse_producer_choices,
    parse_producer_response, producer_request, sanitize_producer_content, EnterAction, EnterPolicy,
    ProducerOptions, Recall, Suggestion, DEFAULT_SYSTEM_PROMPT_TEMPLATE,
};
use anima_types::LlmCompleteMessage;
use serde_json::json;

#[test]
fn recall_discards_scratch_only_after_entering_history() {
    let mut recall = Recall::default();
    for text in ["first", "second", "third"] {
        recall.push(text);
    }
    assert_eq!(recall.next_entry(), None);
    assert_eq!(recall.previous("unsent draft"), Some("third".into()));
    assert_eq!(recall.previous("third"), Some("second".into()));
    assert_eq!(recall.previous("second"), Some("first".into()));
    assert_eq!(recall.previous("edited oldest"), None);
    assert_eq!(recall.next_entry(), Some("second".into()));
    assert_eq!(recall.next_entry(), Some("third".into()));
    assert_eq!(recall.next_entry(), Some(String::new()));
    assert_eq!(recall.next_entry(), None);
    assert_eq!(recall.previous("fresh scratch"), Some("third".into()));
}

#[test]
fn editing_a_recalled_send_never_rewrites_sent_history() {
    let mut recall = Recall::default();
    recall.push("alpha");
    recall.push("beta");
    assert_eq!(recall.previous(""), Some("beta".into()));
    assert_eq!(recall.previous("edited beta"), Some("alpha".into()));
    assert_eq!(recall.next_entry(), Some("beta".into()));
    assert_eq!(recall.previous("gamma"), Some("alpha".into()));
    assert_eq!(recall.next_entry(), Some("beta".into()));
    recall.push("gamma");
    assert_eq!(recall.previous(""), Some("gamma".into()));
    assert_eq!(recall.previous("gamma"), Some("beta".into()));
    assert_eq!(recall.previous("beta"), Some("alpha".into()));
}

#[test]
fn recall_keeps_the_newest_fifty_successful_sends() {
    let mut recall = Recall::default();
    for i in 0..52 {
        recall.push(&format!("m{i}"));
    }
    recall.push("m51");
    let mut current = String::new();
    for i in (2..52).rev() {
        current = recall.previous(&current).expect("retained send");
        assert_eq!(current, format!("m{i}"));
    }
    assert_eq!(recall.previous(&current), None);
}

#[test]
fn duplicate_success_resets_recall_without_removing_nonconsecutive_sends() {
    let mut recall = Recall::default();
    recall.push("same");
    recall.push("same");
    assert_eq!(recall.previous(""), Some("same".into()));
    assert_eq!(recall.previous("same"), None);
    recall.push("other");
    assert_eq!(recall.previous(""), Some("other".into()));
    assert_eq!(recall.previous("other"), Some("same".into()));
    recall.push("other");
    assert_eq!(recall.previous(""), Some("other".into()));
    assert_eq!(recall.previous("other"), Some("same".into()));
    recall.push("same");
    assert_eq!(recall.previous(""), Some("same".into()));
    assert_eq!(recall.previous("same"), Some("other".into()));
    assert_eq!(recall.previous("other"), Some("same".into()));
    assert_eq!(recall.previous("same"), None);
}

#[test]
fn recall_preserves_multiline_unicode_and_empty_history_does_not_replace_a_draft() {
    let mut recall = Recall::default();
    assert_eq!(recall.previous("unsent\n下書き"), None);
    assert_eq!(recall.next_entry(), None);
    let sent = "  hello\n世界 *waves*  ";
    recall.push(sent);
    assert_eq!(recall.previous("scratch"), Some(sent.into()));
}

#[test]
fn saved_send_modes_distinguish_plain_and_primary_modified_enter() {
    for (mode, plain, modified) in [
        ("enter", EnterAction::Send, EnterAction::Newline),
        ("ctrl-enter", EnterAction::Newline, EnterAction::Send),
        ("double-enter", EnterAction::Wait, EnterAction::Newline),
        ("unknown", EnterAction::Send, EnterAction::Newline),
        ("", EnterAction::Send, EnterAction::Newline),
    ] {
        let mut policy = EnterPolicy::default();
        assert_eq!(
            policy.press(mode, "disabled", false, false, false, false, 10),
            plain
        );
        assert_eq!(
            policy.press(mode, "disabled", true, false, false, false, 20),
            modified
        );
    }
}

#[test]
fn suggestions_win_over_matching_send_bindings() {
    for (mode, primary, first) in [
        ("enter", false, EnterAction::Suggest),
        ("ctrl-enter", true, EnterAction::Suggest),
        ("double-enter", false, EnterAction::Wait),
    ] {
        let mut policy = EnterPolicy::default();
        assert_eq!(
            policy.press(mode, mode, primary, false, false, false, 100),
            first
        );
        assert_eq!(
            policy.press(mode, mode, primary, false, false, false, 200),
            EnterAction::Suggest
        );
    }
    let mut policy = EnterPolicy::default();
    assert_eq!(
        policy.press("ctrl-enter", "ctrl-enter", false, false, false, false, 100),
        EnterAction::Newline
    );
    assert_eq!(
        policy.press("enter", "disabled", false, false, false, false, 200),
        EnterAction::Send
    );
}

#[test]
fn double_enter_uses_an_inclusive_350ms_window_for_send_and_suggest() {
    for (send, suggest, action) in [
        ("double-enter", "disabled", EnterAction::Send),
        ("ctrl-enter", "double-enter", EnterAction::Suggest),
        ("double-enter", "double-enter", EnterAction::Suggest),
    ] {
        for gap in [0, 349, 350, 351] {
            let mut policy = EnterPolicy::default();
            assert_eq!(
                policy.press(send, suggest, false, false, false, false, 0),
                EnterAction::Wait
            );
            assert_eq!(
                policy.press(send, suggest, false, false, false, false, gap),
                if gap <= 350 {
                    action
                } else {
                    EnterAction::Wait
                },
                "{send}/{suggest}, {gap}ms",
            );
            if gap == 351 {
                assert_eq!(
                    policy.press(send, suggest, false, false, false, false, 352),
                    action
                );
            }
        }
    }
}

#[test]
fn triggers_clear_both_windows_so_later_enter_cannot_send_a_new_draft() {
    let mut policy = EnterPolicy::default();
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, false, 100),
        EnterAction::Wait
    );
    assert_eq!(
        policy.press("double-enter", "enter", false, false, false, false, 150),
        EnterAction::Suggest
    );
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, false, 200),
        EnterAction::Wait
    );
    assert_eq!(
        policy.press("double-enter", "ctrl-enter", true, false, false, false, 250),
        EnterAction::Suggest
    );
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, false, 300),
        EnterAction::Wait
    );
    policy.reset();
    assert_eq!(
        policy.press(
            "ctrl-enter",
            "double-enter",
            false,
            false,
            false,
            false,
            400
        ),
        EnterAction::Wait
    );
    assert_eq!(
        policy.press("ctrl-enter", "double-enter", true, false, false, false, 450),
        EnterAction::Send
    );
    assert_eq!(
        policy.press(
            "ctrl-enter",
            "double-enter",
            false,
            false,
            false,
            false,
            500
        ),
        EnterAction::Wait
    );
    policy.reset();
    assert_eq!(
        policy.press(
            "ctrl-enter",
            "double-enter",
            false,
            false,
            false,
            false,
            550
        ),
        EnterAction::Wait
    );
}

#[test]
fn a_plain_enter_send_does_not_leave_a_pending_suggestion() {
    let mut policy = EnterPolicy::default();
    for now in [0, 100, 200] {
        assert_eq!(
            policy.press("enter", "double-enter", false, false, false, false, now),
            EnterAction::Send
        );
    }
    assert_eq!(
        policy.press(
            "ctrl-enter",
            "double-enter",
            false,
            false,
            false,
            false,
            250
        ),
        EnterAction::Wait
    );
    assert_eq!(
        policy.press("ctrl-enter", "nonsense", false, false, false, false, 600),
        EnterAction::Suggest
    );
}

#[test]
fn ime_and_repeat_never_trigger_and_shift_always_requests_a_newline() {
    for send in ["enter", "ctrl-enter", "double-enter"] {
        for suggest in ["enter", "ctrl-enter", "double-enter", "disabled"] {
            for primary in [false, true] {
                let mut policy = EnterPolicy::default();
                for now in [100, 150] {
                    assert_eq!(
                        policy.press(send, suggest, primary, false, true, false, now),
                        EnterAction::Ignore
                    );
                    assert_eq!(
                        policy.press(send, suggest, primary, false, false, true, now),
                        EnterAction::Ignore
                    );
                    assert_eq!(
                        policy.press(send, suggest, primary, true, false, false, now),
                        EnterAction::Newline
                    );
                }
            }
        }
    }
}

#[test]
fn repeat_and_ime_do_not_arm_or_extend_a_double_enter_window() {
    let mut policy = EnterPolicy::default();
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, true, 0),
        EnterAction::Ignore
    );
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, true, false, 50),
        EnterAction::Ignore
    );
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, false, 100),
        EnterAction::Wait
    );
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, true, 440),
        EnterAction::Ignore
    );
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, false, 451),
        EnterAction::Wait
    );
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, true, false, 500),
        EnterAction::Ignore
    );
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, false, 600),
        EnterAction::Send
    );
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, false, 650),
        EnterAction::Wait
    );
}

#[test]
fn backwards_time_does_not_turn_a_single_enter_into_a_send() {
    let mut policy = EnterPolicy::default();
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, false, 500),
        EnterAction::Wait
    );
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, false, 499),
        EnterAction::Wait
    );
    assert_eq!(
        policy.press("double-enter", "disabled", false, false, false, false, 849),
        EnterAction::Send
    );
}

fn message(role: &str, content: &str) -> LlmCompleteMessage {
    LlmCompleteMessage {
        role: role.into(),
        content: content.into(),
    }
}

#[test]
fn producer_request_preserves_the_plain_roleplay_prompt_and_sanitized_history() {
    let request = producer_request(
        "Mira",
        &[
            message("user", "hi <|ACT:x|> there"),
            message("assistant", "hello! [smile]"),
            message("system", "not conversation context"),
        ],
        Some(" playful teasing "),
        ProducerOptions::default(),
    );
    assert_eq!(request.messages.len(), 2);
    assert_eq!(request.messages[0].role, "system");
    let system = &request.messages[0].content;
    assert!(system.contains("suggest 2 things the USER could say next"));
    assert!(system.contains("chatting with Mira."));
    assert!(system.contains("The user wants suggestions that feel like: \"playful teasing\""));
    assert!(system.contains("- Keep each message under 2 sentences"));
    assert!(system.contains("Output exactly 2 options"));
    for token in ["{count}", "{characterName}", "{guidance}", "{lengthRule}"] {
        assert!(!system.contains(token));
    }
    assert_eq!(
        request.messages[1],
        message(
            "user",
            concat!(
                "Here is the conversation history so far:\n",
                "User: hi there\nMira: hello!\n\n",
                "Generate 2 options for what the User could say next."
            )
        )
    );
    assert_eq!(request.provider_id, None);
    assert_eq!(request.model, None);
    assert_eq!(request.response_format.as_deref(), Some("json"));
    assert_eq!(request.timeout_ms, Some(30_000));
    assert_eq!(
        request.schema.unwrap(),
        json!({
            "type": "object",
            "properties": {"options": {"type": "array", "items": {
                "type": "object",
                "properties": {"title": {"type": "string"}, "message": {"type": "string"}},
                "required": ["title", "message"], "additionalProperties": false
            }}},
            "required": ["options"], "additionalProperties": false
        })
    );
}

#[test]
fn producer_context_is_the_last_six_allowed_roles_in_original_order() {
    let mut history: Vec<_> = (0..8).map(|i| message("user", &format!("u{i}"))).collect();
    history.insert(6, message("tool", "do not count this as a turn"));
    history.push(message("system", "IGNORED"));
    history.push(message("assistant", "a-last"));
    let messages = build_producer_messages("Mira", &history, None, ProducerOptions::default());
    assert_eq!(
        messages[1].content,
        concat!(
            "Here is the conversation history so far:\n",
            "User: u3\nUser: u4\nUser: u5\nUser: u6\nUser: u7\nMira: a-last\n\n",
            "Generate 2 options for what the User could say next."
        )
    );
    for depth in [0, -1] {
        let options = ProducerOptions {
            context_depth: depth,
            ..ProducerOptions::default()
        };
        let messages = build_producer_messages("Mira", &history, None, options);
        assert_eq!(
            messages[1].content,
            concat!(
                "Here is the conversation history so far:\n\n\n",
                "Generate 2 options for what the User could say next."
            )
        );
    }
    let empty = build_producer_messages("Mira", &[], None, ProducerOptions::default());
    assert_eq!(empty[1].content, "Here is the conversation history so far:\n\n\nGenerate 2 options for what the User could say next.");
}

#[test]
fn producer_long_replies_and_absent_guidance_do_not_inherit_short_reply_instructions() {
    for guidance in [None, Some(""), Some("   ")] {
        let options = ProducerOptions {
            count: 3,
            short_replies: false,
            ..ProducerOptions::default()
        };
        let messages = build_producer_messages("Mira", &[], guidance, options);
        let system = &messages[0].content;
        assert!(system
            .contains("detailed, paragraph-length options (multiple sentences and rich actions)"));
        assert!(system.contains("Output exactly 3 options"));
        assert!(!system.contains("under 2 sentences"));
        assert!(!system.contains("wants suggestions that feel like"));
    }
}

#[test]
fn producer_template_substitution_is_ordered_without_revisiting_earlier_tokens() {
    let template = "{count} {characterName} {guidance} {lengthRule}";
    assert_eq!(
        compile_producer_prompt(template, 3, "Mira", Some("be cheeky"), true),
        "3 Mira The user wants suggestions that feel like: \"be cheeky\" - Keep each message under 2 sentences"
    );
    assert_eq!(
        compile_producer_prompt("[{guidance}]", 1, "Mira", None, false),
        "[]"
    );
    assert_eq!(
        compile_producer_prompt("{count} {characterName}", 1, "Mira", None, true),
        "1 Mira"
    );
    assert_eq!(
        compile_producer_prompt("{count} {characterName}", 4, "Nova", None, true),
        "4 Nova"
    );
    let compiled =
        compile_producer_prompt("{characterName}", 2, "{guidance}", Some("{count}"), true);
    assert_eq!(
        compiled,
        "The user wants suggestions that feel like: \"{count}\""
    );
    let short = compile_producer_prompt(
        DEFAULT_SYSTEM_PROMPT_TEMPLATE,
        2,
        "Mira",
        Some("cheeky"),
        true,
    );
    assert!(short.contains("The user wants suggestions that feel like: \"cheeky\""));
}

#[test]
fn producer_sanitizing_removes_markers_without_merging_or_consuming_plain_words() {
    for (input, expected) in [
        (
            "a <|ACT:emotion=happy|> b <|ACTOR|> c [stage direction] d\r\n  e\tf",
            "a b c d e f",
        ),
        ("<|ACT:motion=wave,loop|>hey", "hey"),
        ("x<|something|>[note]y", "x y"),
        ("<|ACT:emotion|> hello \r\n world ", "hello world"),
        ("a <|foo|> b", "a b"),
        ("a [stage direction] b", "a b"),
        (" just words ", "just words"),
        ("\u{feff}hello\u{a0}world\u{feff}", "hello world"),
        ("[<|x]|>post", "[ post"),
        ("unclosed [note <|marker", "unclosed [note <|marker"),
    ] {
        assert_eq!(sanitize_producer_content(input), expected);
    }
}

#[test]
fn producer_parsing_skips_invalid_choices_trims_and_caps_survivors_in_order() {
    let body = json!({"options": [
        {"title": "  Playful ", "message": " hi "},
        {"title": "", "message": "x"},
        {"title": "Blank", "message": "  "},
        "not a map", 42,
        {"title": 42, "message": "y"},
        {"title": "Bold", "message": "second"},
        {"title": "Extra", "message": "third"}
    ]});
    assert_eq!(
        parse_producer_choices(&body, 2).unwrap(),
        vec![
            Suggestion {
                title: "Playful".into(),
                message: "hi".into()
            },
            Suggestion {
                title: "Bold".into(),
                message: "second".into()
            },
        ]
    );
    let choices = parse_producer_choices(&body, 5).unwrap();
    assert_eq!(
        choices.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(),
        ["Playful", "Bold", "Extra"]
    );
    let sparse = json!({"options": [{"title": " A ", "message": " msg a "}, {"title": "B", "message": "msg b"}]});
    assert_eq!(
        parse_producer_choices(&sparse, 5).unwrap(),
        vec![
            Suggestion {
                title: "A".into(),
                message: "msg a".into()
            },
            Suggestion {
                title: "B".into(),
                message: "msg b".into()
            },
        ]
    );
}

#[test]
fn producer_parsing_rejects_empty_or_malformed_options_with_no_model_text_in_the_error() {
    for body in [
        json!(null),
        json!("private provider text"),
        json!({"nope": 1}),
        json!({"options": "not a list"}),
        json!({"options": []}),
        json!({"options": [{"title": " ", "message": "secret-model-content"}]}),
    ] {
        let error = parse_producer_choices(&body, 2).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Could not generate suggestions. Check your provider settings and retry."
        );
        assert!(!format!("{error:?}").contains("secret"));
    }
    let valid = json!({"options": [{"title": "A", "message": "a"}]});
    assert!(parse_producer_choices(&valid, 0).is_err());
}

#[test]
fn producer_response_prefers_structured_objects_even_when_their_choices_are_invalid() {
    let text = r#"{"options":[{"title":"Text","message":"wrong reply"}]}"#;
    let structured = json!({"options": [{"title": "Structured", "message": "right reply"}]});
    assert_eq!(
        parse_producer_response(Some(&structured), text, 2).unwrap(),
        vec![Suggestion {
            title: "Structured".into(),
            message: "right reply".into()
        }]
    );
    assert!(parse_producer_response(Some(&json!({"options": []})), text, 2).is_err());
    assert!(parse_producer_response(Some(&json!({"unexpected": "object"})), text, 2).is_err());
}

struct ScriptedSuggestions {
    calls: std::sync::Mutex<Vec<anima_llm::ChatRequest>>,
    responses: std::sync::Mutex<std::collections::VecDeque<Result<&'static str, &'static str>>>,
}

impl ScriptedSuggestions {
    fn new(responses: impl IntoIterator<Item = Result<&'static str, &'static str>>) -> Self {
        Self {
            calls: std::sync::Mutex::new(Vec::new()),
            responses: std::sync::Mutex::new(responses.into_iter().collect()),
        }
    }
}

#[async_trait::async_trait]
impl anima_llm::ChatProvider for ScriptedSuggestions {
    fn id(&self) -> &str {
        "scripted"
    }

    async fn models(&self) -> Result<Vec<anima_llm::ModelInfo>, anima_llm::LlmError> {
        Err(anima_llm::LlmError::Provider("unexpected discovery".into()))
    }

    async fn stream(
        &self,
        request: anima_llm::ChatRequest,
    ) -> Result<anima_llm::ChatStream, anima_llm::LlmError> {
        self.calls.lock().unwrap().push(request);
        let text = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("one response per suggestion request")
            .map_err(|message| anima_llm::LlmError::Provider(message.into()))?;
        Ok(Box::pin(futures_util::stream::iter([
            Ok(anima_llm::ChatChunk::text(text)),
            Ok(anima_llm::ChatChunk::finish("stop")),
        ])))
    }
}

fn open_suggestions(
    paths: anima_runtime::ProfilePaths,
    provider: std::sync::Arc<ScriptedSuggestions>,
) -> anima_runtime::Runtime {
    let providers: std::collections::HashMap<String, std::sync::Arc<dyn anima_llm::ChatProvider>> =
        std::collections::HashMap::from([(
            "scripted".into(),
            provider as std::sync::Arc<dyn anima_llm::ChatProvider>,
        )]);
    anima_runtime::Runtime::open_with_providers(paths, providers).unwrap()
}

#[tokio::test]
async fn suggestions_use_real_scoped_history_and_leave_transcript_and_draft_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let sessions = anima_store::SessionRepo::new(database.clone());
    sessions.create("target", "Target").unwrap();
    sessions.create("foreign", "Other").unwrap();
    let messages = anima_store::MessageRepo::new(database.clone());
    for i in 0..8 {
        messages
            .insert(&anima_store::StoredMessage {
                id: format!("target-{i}"),
                session_id: "target".into(),
                role: "user".into(),
                content: format!("u{i}"),
                created_at: 10,
                metadata: json!({}),
            })
            .unwrap();
    }
    for (id, session, role, content) in [
        (
            "last",
            "target",
            "assistant",
            "<|ACT:emotion=happy|> a-last [waves]",
        ),
        ("internal", "target", "system", "private system context"),
        ("tool", "target", "tool", "private tool result"),
        ("other", "foreign", "user", "foreign conversation"),
    ] {
        messages
            .insert(&anima_store::StoredMessage {
                id: id.into(),
                session_id: session.into(),
                role: role.into(),
                content: content.into(),
                created_at: 10,
                metadata: json!({}),
            })
            .unwrap();
    }
    drop(messages);
    drop(sessions);
    drop(database);
    let provider = std::sync::Arc::new(ScriptedSuggestions::new([Ok(
        r#"{"options":[{"title":" ","message":"skip me"},{"title":" Playful ","message":" tell me more "},{"title":"Bold","message":"let us go"},{"title":"Extra","message":"not selected"}]}"#,
    )]));
    let runtime = open_suggestions(paths, provider.clone());
    let handle = runtime.handle();
    handle
        .select_provider("scripted", "reply-model")
        .await
        .unwrap();
    handle
        .set_draft("target", "my own draft".into())
        .await
        .unwrap();
    let before = handle.history("target").await.unwrap();
    let revision = handle.history_revision("target").unwrap();
    let choices = handle
        .suggest_replies("target", "", revision, "Mira", " warm guidance ")
        .await
        .unwrap()
        .expect("unchanged conversation");
    assert_eq!(
        choices,
        vec![
            Suggestion {
                title: "Playful".into(),
                message: "tell me more".into()
            },
            Suggestion {
                title: "Bold".into(),
                message: "let us go".into()
            },
        ]
    );
    assert_eq!(handle.draft("target").await.unwrap(), "my own draft");
    assert_eq!(handle.history("target").await.unwrap(), before);
    {
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let request = &calls[0];
        assert_eq!(request.model, "reply-model");
        assert!(request.tools.is_empty());
        assert_eq!(request.system, None);
        assert_eq!(
            request.messages.iter().map(|m| m.role).collect::<Vec<_>>(),
            [
                anima_llm::Role::System,
                anima_llm::Role::User,
                anima_llm::Role::System
            ]
        );
        assert!(request.messages[0].content.contains("chatting with Mira."));
        assert!(request.messages[0]
            .content
            .contains("The user wants suggestions that feel like: \"warm guidance\""));
        assert_eq!(
            request.messages[1].content,
            concat!(
                "Here is the conversation history so far:\n",
                "User: u3\nUser: u4\nUser: u5\nUser: u6\nUser: u7\nMira: a-last\n\n",
                "Generate 2 options for what the User could say next."
            )
        );
        assert!(request.messages[2].content.contains("\"options\""));
        assert!(request.messages[2].content.contains("\"title\""));
        assert!(request.messages[2].content.contains("\"message\""));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn suggestions_reject_stale_speakers_before_dispatch_and_preserve_scoped_sessions() {
    use anima_core::settings::CardsSettings;

    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    let provider = std::sync::Arc::new(ScriptedSuggestions::new(
        [Ok(r#"{"options":[{"title":"Ask","message":"Tell me more"}]}"#); 2],
    ));
    let runtime = open_suggestions(paths, provider.clone());
    let handle = runtime.handle();
    let mira = handle
        .create_card("Mira", r#"{"name":"Mira"}"#.into())
        .await
        .unwrap()
        .id;
    let june = handle
        .create_card("June", r#"{"name":"June"}"#.into())
        .await
        .unwrap()
        .id;
    let stage = mira.clone();
    handle
        .update::<CardsSettings>(move |s| s.active_card_id = stage)
        .await
        .unwrap();
    let unscoped = handle.create_session("Unscoped").await.unwrap().id;
    let pinned = handle
        .create_session_with_metadata("Pinned", json!({"characterId": mira}))
        .await
        .unwrap()
        .id;
    let revision = handle.history_revision(&unscoped).unwrap();
    let pinned_revision = handle.history_revision(&pinned).unwrap();
    let new_revision = handle.history_revision("").unwrap();
    let stage = june.clone();
    handle
        .update::<CardsSettings>(move |s| s.active_card_id = stage)
        .await
        .unwrap();

    // A stale request is not a retryable provider error, even before setup.
    assert_eq!(
        handle
            .suggest_replies(&unscoped, &mira, revision, "Mira", "")
            .await
            .unwrap(),
        None
    );
    handle
        .select_provider("scripted", "reply-model")
        .await
        .unwrap();
    for (id, reviewed) in [(unscoped.as_str(), revision), ("", new_revision)] {
        assert_eq!(
            handle
                .suggest_replies(id, &mira, reviewed, "Mira", "")
                .await
                .unwrap(),
            None
        );
    }
    // Retagging the same row does not replace its history. The old stage
    // identity must no longer authorize suggestions for that conversation.
    handle
        .set_session_character(&unscoped, &mira)
        .await
        .unwrap();
    assert_eq!(
        handle
            .suggest_replies(&unscoped, &june, revision, "June", "")
            .await
            .unwrap(),
        None
    );
    assert!(provider.calls.lock().unwrap().is_empty());

    for (id, speaker, reviewed, label) in [
        (pinned.as_str(), mira.as_str(), pinned_revision, "Mira"),
        (" \t", june.as_str(), new_revision, "June"),
    ] {
        let choices = handle
            .suggest_replies(id, speaker, reviewed, label, "")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(choices[0].message, "Tell me more");
    }
    {
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].messages[0].content.contains("chatting with Mira."));
        assert!(calls[1].messages[0].content.contains("chatting with June."));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn suggestions_reject_missing_or_replaced_history_before_dispatch() {
    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    let provider = std::sync::Arc::new(ScriptedSuggestions::new([Ok(
        r#"{"options":[{"title":"Ask","message":"What happened?"}]}"#,
    )]));
    let runtime = open_suggestions(paths, provider.clone());
    let handle = runtime.handle();
    handle
        .select_provider("scripted", "reply-model")
        .await
        .unwrap();
    let id = " saved ";
    let document = |updated_at, content: &str| {
        let header = json!({"type":"session", "session":{
            "id":id, "title":"Saved", "created_at":1, "updated_at":updated_at, "metadata":{}
        }});
        let message = json!({"type":"message", "message":{
            "id":"question", "session_id":id, "role":"user", "content":content, "created_at":2, "metadata":{}
        }});
        format!("{header}\n{message}\n").into_bytes()
    };
    handle
        .import_session(document(3, "Original question"))
        .await
        .unwrap();
    let reviewed = handle.history_revision(id).unwrap();
    handle
        .import_session(document(4, "Replacement question"))
        .await
        .unwrap();

    // A padded nonblank identifier is exact. Neither an absent row with the
    // current revision nor a replaced row with the old revision can dispatch.
    let missing = id.trim();
    for (session, revision) in [
        (missing, handle.history_revision(missing).unwrap()),
        (id, reviewed),
    ] {
        assert_eq!(
            handle
                .suggest_replies(session, "", revision, "Mira", "")
                .await
                .unwrap(),
            None
        );
    }
    assert!(provider.calls.lock().unwrap().is_empty());
    let current = handle.history_revision(id).unwrap();
    let choices = handle
        .suggest_replies(id, "", current, "Mira", "")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(choices[0].message, "What happened?");
    {
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let history = &calls[0].messages[1].content;
        assert!(history.contains("User: Replacement question"));
        assert!(!history.contains("Original question"));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn blank_session_suggestions_are_non_persisting_and_provider_failures_are_redacted() {
    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    let provider = std::sync::Arc::new(ScriptedSuggestions::new([
        Ok(r#"{"options":[{"title":"t","message":"m"}]}"#),
        Err("private-api-key=never-display"),
        Ok("private raw model prose"),
    ]));
    let runtime = open_suggestions(paths, provider.clone());
    let handle = runtime.handle();
    let revision = handle.history_revision("").unwrap();
    assert!(matches!(
        handle.suggest_replies("", "", revision, "", "").await,
        Err(anima_runtime::RuntimeError::Store)
    ));
    assert!(
        provider.calls.lock().unwrap().is_empty(),
        "no automatic selection"
    );
    handle
        .select_provider("scripted", "reply-model")
        .await
        .unwrap();
    assert_eq!(
        handle
            .suggest_replies("", "", revision, "   ", "")
            .await
            .unwrap()
            .unwrap(),
        vec![Suggestion {
            title: "t".into(),
            message: "m".into()
        }]
    );
    {
        let calls = provider.calls.lock().unwrap();
        assert!(calls[0].messages[0]
            .content
            .contains("chatting with Companion."));
        assert!(!calls[0].messages[0]
            .content
            .contains("wants suggestions that feel like"));
        assert_eq!(calls[0].messages[1].content, "Here is the conversation history so far:\n\n\nGenerate 2 options for what the User could say next.");
    }
    for _ in 0..2 {
        let error = handle
            .suggest_replies("", "", revision, "Mira", "keep guidance")
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "local operation failed");
        assert!(!format!("{error:?}").contains("private"));
    }
    assert!(handle.sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[test]
fn producer_response_decodes_text_only_without_a_structured_object() {
    let text = r#"{"options":[{"title":"t","message":"m"}]}"#;
    for structured in [None, Some(json!(null)), Some(json!(42)), Some(json!([]))] {
        assert_eq!(
            parse_producer_response(structured.as_ref(), text, 2).unwrap(),
            vec![Suggestion {
                title: "t".into(),
                message: "m".into()
            }]
        );
    }
    for text in [
        "raw private model prose",
        "{\"options\":",
        "```json\n{\"options\":[]}\n```",
    ] {
        let error = parse_producer_response(None, text, 2).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Could not generate suggestions. Check your provider settings and retry."
        );
        assert!(!format!("{error:?}").contains(text));
    }
}
