// SPDX-License-Identifier: MIT

//! Chat prompt assembly.
//!
//! Two paths, tried in order by the provider:
//!
//! 1. **Model chat template** — llama.cpp's built-in template engine via
//!    `LlamaModel::chat_template(None)` + `LlamaModel::apply_chat_template`.
//!    Preferred: the GGUF ships the format the model was fine-tuned with.
//! 2. **Generic fallback** — [`fallback_prompt`], a simple
//!    `### System:` / `### User:` / `### Assistant:` layout. Used when the
//!    model has no template or the engine rejects it.
//!
//! DEVIATION (documented loudly): the fallback is *not* a valid template for
//! any particular model — it is a last-resort approximation that works
//! tolerably with instruction-tuned models that understand turn markers. If
//! you see degraded output with a template-less GGUF, that is expected;
//! prefer a model with a baked-in template.

use anima_llm::{ChatMessage, LlmError, Role, ToolSpec};

/// Role/content pair fed into `LlamaModel::apply_chat_template`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PromptMessage {
    pub(crate) role: &'static str,
    pub(crate) content: String,
}

/// Render a role as the fallback `### <Role>:` marker label.
fn role_label(role: Role) -> &'static str {
    match role {
        Role::System => "System",
        Role::User => "User",
        Role::Assistant => "Assistant",
        Role::Tool => "Tool",
    }
}

fn role_str(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

/// Validate and render `tools` into a system-prompt instruction block.
///
/// Returns `Ok(None)` when `tools` is empty so non-tool requests stay
/// byte-identical. Returns [`LlmError::InvalidConfig`] naming the offending
/// tool when any `parameters_schema` is not valid JSON.
pub(crate) fn tools_system_block(tools: &[ToolSpec]) -> Result<Option<String>, LlmError> {
    if tools.is_empty() {
        return Ok(None);
    }
    let mut rendered_tools = Vec::with_capacity(tools.len());
    for spec in tools {
        let schema: serde_json::Value =
            serde_json::from_str(&spec.parameters_schema).map_err(|err| {
                LlmError::InvalidConfig(format!(
                    "tool `{}`: parameters_schema is not valid JSON: {err}",
                    spec.name
                ))
            })?;
        let entry = serde_json::json!({
            "type": "function",
            "function": {
                "name": spec.name,
                "description": spec.description,
                "parameters": schema,
            }
        });
        rendered_tools.push(entry.to_string());
    }

    let mut block = String::from(
        "# Tools\n\n\
         You may call one or more functions to assist with the user query.\n\n\
         You are provided with function signatures within <tools></tools> XML tags:\n\
         <tools>\n",
    );
    for line in rendered_tools {
        block.push_str(&line);
        block.push('\n');
    }
    block.push_str(
        "</tools>\n\n\
         For each function call, return a json object with function name and arguments within <tool_call></tool_call> XML tags:\n\
         <tool_call>\n\
         {\"name\": \"<function-name>\", \"arguments\": <args-json-object>}\n\
         </tool_call>",
    );
    Ok(Some(block))
}

/// Append serialized `tool_calls` inline into message content because
/// llama.cpp's chat-template API carries only `(role, content)` text pairs.
pub(crate) fn append_inline_tool_calls(messages: &mut [ChatMessage]) {
    for message in messages {
        if !message.tool_calls.is_empty() {
            if !message.content.is_empty() {
                message.content.push('\n');
            }
            message
                .content
                .push_str(&serde_json::json!({"tool_calls": message.tool_calls}).to_string());
        }
    }
}

/// Assemble `(role, content)` pairs for `LlamaModel::apply_chat_template`.
///
/// When `tools_block` is `None`, reproduces the exact legacy message sequence.
/// When `tools_block` is `Some`, merges it into the leading system message (or
/// prepends one if absent) so templates requiring a single leading system role
/// stay valid.
pub(crate) fn build_template_messages(
    system: Option<&str>,
    messages: &[ChatMessage],
    tools_block: Option<&str>,
) -> Vec<PromptMessage> {
    let mut out = Vec::with_capacity(messages.len() + 1);
    let mut skip_first = false;

    match tools_block {
        None => {
            if let Some(sys) = system {
                out.push(PromptMessage {
                    role: "system",
                    content: sys.to_string(),
                });
            }
        }
        Some(block) => {
            if let Some(sys) = system.filter(|s| !s.trim().is_empty()) {
                out.push(PromptMessage {
                    role: "system",
                    content: format!("{sys}\n\n{block}"),
                });
            } else if let Some(first) = messages.first().filter(|m| m.role == Role::System) {
                let merged = if first.content.trim().is_empty() {
                    block.to_string()
                } else {
                    format!("{}\n\n{block}", first.content)
                };
                out.push(PromptMessage {
                    role: "system",
                    content: merged,
                });
                skip_first = true;
            } else {
                out.push(PromptMessage {
                    role: "system",
                    content: block.to_string(),
                });
            }
        }
    }

    let slice = if skip_first { &messages[1..] } else { messages };
    for message in slice {
        out.push(PromptMessage {
            role: role_str(message.role),
            content: message.content.clone(),
        });
    }
    out
}

/// Generic fallback prompt with optional tool declarations merged into the
/// leading system block. Byte-identical to [`fallback_prompt`] when
/// `tools_block` is `None`.
pub(crate) fn fallback_prompt_with_tools(
    system: Option<&str>,
    messages: &[ChatMessage],
    tools_block: Option<&str>,
) -> String {
    let Some(block) = tools_block else {
        return fallback_prompt(system, messages);
    };
    if let Some(sys) = system.filter(|s| !s.trim().is_empty()) {
        let combined = format!("{}\n\n{block}", sys.trim());
        return fallback_prompt(Some(&combined), messages);
    }
    if let Some(first) = messages.first().filter(|m| m.role == Role::System) {
        let merged = if first.content.trim().is_empty() {
            block.to_string()
        } else {
            format!("{}\n\n{block}", first.content.trim())
        };
        return fallback_prompt(Some(&merged), &messages[1..]);
    }
    fallback_prompt(Some(block), messages)
}

/// Generic fallback chat prompt.
///
/// Produces:
///
/// ```text
/// ### System:
/// <system prompt, when present>
///
/// ### User:
/// <content>
///
/// ### Assistant:
/// <content>
///
/// ### Assistant:
/// ```
///
/// The trailing `### Assistant:\n` opens the assistant turn; the model is
/// expected to complete it. The `### User` marker is registered as a stop
/// pattern by the generation loop so the model cannot run on into a fake
/// next user turn.
///
/// `system` (the request-level system prompt) is emitted first; system
/// *messages* in the history are emitted in place, in order.
pub(crate) fn fallback_prompt(system: Option<&str>, messages: &[ChatMessage]) -> String {
    let mut out = String::new();
    if let Some(system) = system {
        let trimmed = system.trim();
        if !trimmed.is_empty() {
            out.push_str("### System:\n");
            out.push_str(trimmed);
            out.push_str("\n\n");
        }
    }
    for message in messages {
        let content = message.content.trim();
        if content.is_empty() {
            continue;
        }
        out.push_str("### ");
        out.push_str(role_label(message.role));
        out.push_str(":\n");
        out.push_str(content);
        out.push_str("\n\n");
    }
    out.push_str("### Assistant:\n");
    out
}

/// BOS markers emitted textually by the common chat templates. If the
/// rendered prompt already starts with one, the tokenizer must not add a
/// second BOS on top.
pub(crate) const TEMPLATE_BOS_MARKERS: &[&str] =
    &["<|begin_of_text|>", "<|start_of_text|>", "<bos>", "<s>"];

/// Whether the rendered prompt already starts with a BOS marker.
pub(crate) fn prompt_has_bos_marker(prompt: &str) -> bool {
    TEMPLATE_BOS_MARKERS.iter().any(|m| prompt.starts_with(m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_llm::ChatMessage;

    fn msg(role: Role, content: &str) -> ChatMessage {
        ChatMessage {
            role,
            content: content.to_string(),
            tool_call_id: None,
            tool_calls: Vec::new(),
            images: Vec::new(),
        }
    }

    #[test]
    fn simple_user_turn_opens_assistant() {
        let out = fallback_prompt(None, &[msg(Role::User, "hello")]);
        assert_eq!(out, "### User:\nhello\n\n### Assistant:\n");
    }

    #[test]
    fn system_param_is_prepended() {
        let out = fallback_prompt(Some("be terse"), &[msg(Role::User, "hello")]);
        assert_eq!(
            out,
            "### System:\nbe terse\n\n### User:\nhello\n\n### Assistant:\n"
        );
    }

    #[test]
    fn whitespace_only_system_param_emits_no_system_block() {
        let out = fallback_prompt(Some("   \n\t "), &[msg(Role::User, "hello")]);
        assert_eq!(out, "### User:\nhello\n\n### Assistant:\n");
    }

    #[test]
    fn system_messages_in_history_are_kept_in_place() {
        let out = fallback_prompt(
            None,
            &[msg(Role::System, "from-history"), msg(Role::User, "hi")],
        );
        assert_eq!(
            out,
            "### System:\nfrom-history\n\n### User:\nhi\n\n### Assistant:\n"
        );
    }

    #[test]
    fn multi_turn_history_renders_in_order() {
        let out = fallback_prompt(
            Some("sys"),
            &[
                msg(Role::User, "u1"),
                msg(Role::Assistant, "a1"),
                msg(Role::User, "u2"),
            ],
        );
        assert_eq!(
            out,
            "### System:\nsys\n\n### User:\nu1\n\n### Assistant:\na1\n\n### User:\nu2\n\n### Assistant:\n"
        );
    }

    #[test]
    fn history_ends_with_pending_assistant() {
        let out = fallback_prompt(
            None,
            &[
                msg(Role::System, "S"),
                msg(Role::User, "A"),
                msg(Role::Assistant, "B"),
                msg(Role::User, "C"),
            ],
        );
        assert_eq!(
            out,
            "### System:\nS\n\n### User:\nA\n\n### Assistant:\nB\n\n### User:\nC\n\n### Assistant:\n"
        );
        assert!(out.ends_with("### Assistant:\n"));
        let s = out.find("### System:\nS").expect("system marker");
        let a = out.find("### User:\nA").expect("user A marker");
        let b = out.find("### Assistant:\nB").expect("assistant B marker");
        let c = out.find("### User:\nC").expect("user C marker");
        let opener = out.rfind("### Assistant:\n").expect("final opener");
        assert!(s < a && a < b && b < c && c < opener);
    }

    #[test]
    fn empty_messages_are_skipped() {
        let out = fallback_prompt(None, &[msg(Role::User, "   "), msg(Role::User, "real")]);
        assert_eq!(out, "### User:\nreal\n\n### Assistant:\n");
    }

    #[test]
    fn tool_messages_use_tool_label() {
        let out = fallback_prompt(None, &[msg(Role::Tool, "result")]);
        assert_eq!(out, "### Tool:\nresult\n\n### Assistant:\n");
    }

    #[test]
    fn bos_marker_detection() {
        assert!(prompt_has_bos_marker("<|begin_of_text|>..."));
        assert!(prompt_has_bos_marker("<s>x"));
        assert!(!prompt_has_bos_marker("plain prompt"));
    }
}

#[cfg(test)]
mod tdd_w032_tests {
    use super::*;
    use anima_llm::ImagePart;

    fn msg(role: Role, content: &str) -> ChatMessage {
        ChatMessage::text(role, content)
    }

    #[test]
    fn no_system_and_no_messages_is_bare_assistant_opener() {
        assert_eq!(fallback_prompt(None, &[]), "### Assistant:\n");
    }

    #[test]
    fn system_only_with_no_messages_still_opens_assistant() {
        assert_eq!(
            fallback_prompt(Some("be terse"), &[]),
            "### System:\nbe terse\n\n### Assistant:\n"
        );
    }

    #[test]
    fn empty_string_system_param_emits_no_system_block() {
        assert_eq!(fallback_prompt(Some(""), &[]), "### Assistant:\n");
        assert_eq!(
            fallback_prompt(Some(""), &[msg(Role::User, "hi")]),
            "### User:\nhi\n\n### Assistant:\n"
        );
    }

    #[test]
    fn system_param_is_trimmed_but_interior_preserved() {
        assert_eq!(
            fallback_prompt(Some(" \n  line one\n\nline two \t "), &[]),
            "### System:\nline one\n\nline two\n\n### Assistant:\n"
        );
    }

    #[test]
    fn unicode_whitespace_system_param_emits_no_system_block() {
        // NBSP, em-space and ideographic-space are all Pattern_White_Space.
        assert_eq!(
            fallback_prompt(Some("\u{00a0}\u{2003}\u{3000}"), &[msg(Role::User, "hi")]),
            "### User:\nhi\n\n### Assistant:\n"
        );
    }

    #[test]
    fn message_content_is_trimmed_at_both_ends_only() {
        assert_eq!(
            fallback_prompt(None, &[msg(Role::User, " \t\n hello world \n\t ")]),
            "### User:\nhello world\n\n### Assistant:\n"
        );
    }

    #[test]
    fn interior_whitespace_newlines_and_tabs_are_preserved() {
        assert_eq!(
            fallback_prompt(None, &[msg(Role::Assistant, "a\n\nb\tc  d")]),
            "### Assistant:\na\n\nb\tc  d\n\n### Assistant:\n"
        );
    }

    #[test]
    fn interior_crlf_is_preserved_verbatim() {
        assert_eq!(
            fallback_prompt(None, &[msg(Role::User, "first\r\nsecond")]),
            "### User:\nfirst\r\nsecond\n\n### Assistant:\n"
        );
    }

    #[test]
    fn unicode_content_is_preserved_verbatim() {
        assert_eq!(
            fallback_prompt(
                Some("日本語のシステム"),
                &[msg(Role::User, "こんにちは 🌸 café")]
            ),
            "### System:\n日本語のシステム\n\n### User:\nこんにちは 🌸 café\n\n### Assistant:\n"
        );
    }

    #[test]
    fn unicode_whitespace_only_messages_of_every_role_are_skipped() {
        let out = fallback_prompt(
            None,
            &[
                msg(Role::System, "\u{00a0}"),
                msg(Role::User, "\u{2003}\u{3000}"),
                msg(Role::Assistant, " \n\t"),
                msg(Role::Tool, ""),
                msg(Role::User, "real"),
            ],
        );
        assert_eq!(out, "### User:\nreal\n\n### Assistant:\n");
    }

    #[test]
    fn all_empty_messages_leave_only_the_assistant_opener() {
        assert_eq!(
            fallback_prompt(None, &[msg(Role::User, ""), msg(Role::Assistant, "  ")]),
            "### Assistant:\n"
        );
        assert_eq!(
            fallback_prompt(Some("sys"), &[msg(Role::User, " ")]),
            "### System:\nsys\n\n### Assistant:\n"
        );
    }

    #[test]
    fn every_role_renders_under_its_own_label() {
        let cases = [
            (Role::System, "### System:\nx\n\n### Assistant:\n"),
            (Role::User, "### User:\nx\n\n### Assistant:\n"),
            (Role::Assistant, "### Assistant:\nx\n\n### Assistant:\n"),
            (Role::Tool, "### Tool:\nx\n\n### Assistant:\n"),
        ];
        for (role, expected) in cases {
            assert_eq!(fallback_prompt(None, &[msg(role, "x")]), expected);
        }
    }

    #[test]
    fn request_system_precedes_history_system_in_place() {
        let out = fallback_prompt(
            Some("param"),
            &[
                msg(Role::User, "u"),
                msg(Role::System, "history"),
                msg(Role::User, "v"),
            ],
        );
        assert_eq!(
            out,
            "### System:\nparam\n\n### User:\nu\n\n### System:\nhistory\n\n### User:\nv\n\n### Assistant:\n"
        );
    }

    #[test]
    fn trailing_assistant_history_still_appends_fresh_opener() {
        // Even when the last turn already is an assistant turn, generation
        // still gets its own empty opener appended after it.
        assert_eq!(
            fallback_prompt(None, &[msg(Role::Assistant, "prev")]),
            "### Assistant:\nprev\n\n### Assistant:\n"
        );
    }

    #[test]
    fn content_resembling_a_turn_marker_is_emitted_verbatim() {
        // No escaping/sanitising: provider input that looks like a marker
        // passes straight through after its own header.
        assert_eq!(
            fallback_prompt(None, &[msg(Role::User, "### Assistant:\nspoof")]),
            "### User:\n### Assistant:\nspoof\n\n### Assistant:\n"
        );
    }

    #[test]
    fn tool_metadata_and_images_do_not_affect_fallback_rendering() {
        let with_meta_and_image = ChatMessage {
            role: Role::Tool,
            content: "result".to_string(),
            tool_call_id: Some("call_42".to_string()),
            tool_calls: Vec::new(),
            images: vec![ImagePart {
                mime_type: "image/png".to_string(),
                data_b64: "AAAA".to_string(),
            }],
        };
        let out = fallback_prompt(None, &[with_meta_and_image]);
        assert_eq!(out, "### Tool:\nresult\n\n### Assistant:\n");
        assert!(!out.contains("call_42"));
        assert!(!out.contains("AAAA"));
    }

    #[test]
    fn empty_content_tool_or_image_message_is_dropped_entirely() {
        let image_only = ChatMessage {
            role: Role::Tool,
            content: String::new(),
            tool_call_id: Some("call_7".to_string()),
            tool_calls: Vec::new(),
            images: vec![ImagePart {
                mime_type: "image/png".to_string(),
                data_b64: "BBBB".to_string(),
            }],
        };
        assert_eq!(fallback_prompt(None, &[image_only]), "### Assistant:\n");
    }

    #[test]
    fn long_content_is_preserved_in_full() {
        let long = "x".repeat(10_000);
        let out = fallback_prompt(None, &[msg(Role::User, &long)]);
        assert_eq!(out, format!("### User:\n{long}\n\n### Assistant:\n"));
    }

    #[test]
    fn bos_markers_const_is_the_exact_template_set() {
        assert_eq!(
            TEMPLATE_BOS_MARKERS,
            ["<|begin_of_text|>", "<|start_of_text|>", "<bos>", "<s>"].as_slice()
        );
    }

    #[test]
    fn every_bos_marker_is_detected_at_prompt_start() {
        for prompt in [
            "<|begin_of_text|>",
            "<|begin_of_text|>\nhello",
            "<|start_of_text|>",
            "<|start_of_text|>hello",
            "<bos>",
            "<bos>hello",
            "<s>",
            "<s>hello",
        ] {
            assert!(prompt_has_bos_marker(prompt), "expected BOS in {prompt:?}");
        }
    }

    #[test]
    fn bos_marker_not_at_start_is_not_detected() {
        for prompt in [
            "",
            " <s>leading space",
            "\n<bos>leading newline",
            "\t<|begin_of_text|>leading tab",
            "x<bos>",
            "### User:\n<s>later",
            "plain prompt",
            "\u{00a0}<s>nbsp prefix",
        ] {
            assert!(
                !prompt_has_bos_marker(prompt),
                "unexpected BOS in {prompt:?}"
            );
        }
    }

    #[test]
    fn partial_and_misscased_bos_markers_are_not_detected() {
        for prompt in [
            "<",
            "<s",
            "<ss>",
            "<bos",
            "<bo>",
            "<|begin_of_text|",
            "<|start_of_text|",
            "<|begin_of_text>",
            "<S>",
            "<BOS>",
            "<|BEGIN_OF_TEXT|>",
            "<|Start_Of_Text|>",
        ] {
            assert!(
                !prompt_has_bos_marker(prompt),
                "unexpected BOS in {prompt:?}"
            );
        }
    }

    #[test]
    fn bos_marker_followed_by_extra_angle_bracket_is_still_detected() {
        assert!(prompt_has_bos_marker("<bos>>"));
        assert!(prompt_has_bos_marker("<s>>"));
        assert!(prompt_has_bos_marker("<|begin_of_text|>>"));
    }
}

#[cfg(test)]
mod a15_tools_prompt_tests {
    use super::*;
    use anima_llm::{ToolCall, ToolSpec};

    fn sample_tools() -> Vec<ToolSpec> {
        vec![
            ToolSpec::new(
                "weather::lookup",
                "Look up current weather by city",
                r#"{"type":"object","properties":{"city":{"type":"string"}},"required":["city"]}"#,
            ),
            ToolSpec::new("time::now", "Get current UTC time", r#"{"type":"object"}"#),
        ]
    }

    #[test]
    fn tools_system_block_is_none_for_empty_tools() {
        assert_eq!(tools_system_block(&[]).expect("empty tools"), None);
    }

    #[test]
    fn tools_system_block_renders_names_descriptions_schemas_and_call_syntax() {
        let block = tools_system_block(&sample_tools())
            .expect("valid tools")
            .expect("some block");
        assert!(block.contains("<tools>"), "missing <tools>: {block}");
        assert!(block.contains("</tools>"), "missing </tools>: {block}");
        assert!(
            block.contains("<tool_call>") && block.contains("</tool_call>"),
            "missing <tool_call> instructions: {block}"
        );
        assert!(block.contains("weather::lookup"), "missing tool 1: {block}");
        assert!(
            block.contains("Look up current weather by city"),
            "missing description: {block}"
        );
        assert!(
            block.contains("\"required\":[\"city\"]"),
            "missing schema: {block}"
        );
        assert!(block.contains("time::now"), "missing tool 2: {block}");
    }

    #[test]
    fn tools_system_block_rejects_malformed_schema_naming_tool() {
        let bad = vec![ToolSpec::new("broken::tool", "Bad schema", "{not-json")];
        let err = tools_system_block(&bad).expect_err("must reject invalid JSON");
        match err {
            LlmError::InvalidConfig(msg) => {
                assert!(msg.contains("broken::tool"), "got: {msg}");
                assert!(msg.contains("parameters_schema"), "got: {msg}");
            }
            other => panic!("expected InvalidConfig, got {other:?}"),
        }
    }

    #[test]
    fn build_template_messages_without_tools_matches_legacy_sequence() {
        let msgs = vec![ChatMessage::text(Role::User, "hi")];
        let out = build_template_messages(Some("be helpful"), &msgs, None);
        assert_eq!(
            out,
            vec![
                PromptMessage {
                    role: "system",
                    content: "be helpful".to_string(),
                },
                PromptMessage {
                    role: "user",
                    content: "hi".to_string(),
                },
            ]
        );
    }

    #[test]
    fn build_template_messages_merges_tools_into_single_leading_system_message() {
        let block = tools_system_block(&sample_tools())
            .unwrap()
            .expect("tools block");

        // Case 1: explicit request system prompt.
        let with_req_sys = build_template_messages(
            Some("You are Aria."),
            &[ChatMessage::text(Role::User, "weather in Kyoto?")],
            Some(&block),
        );
        assert_eq!(with_req_sys.len(), 2);
        assert_eq!(with_req_sys[0].role, "system");
        assert!(with_req_sys[0].content.starts_with("You are Aria.\n\n"));
        assert!(with_req_sys[0].content.contains("weather::lookup"));
        assert_eq!(with_req_sys[1].role, "user");

        // Case 2: leading Role::System message in history, no req.system.
        let with_hist_sys = build_template_messages(
            None,
            &[
                ChatMessage::text(Role::System, "History sys"),
                ChatMessage::text(Role::User, "hi"),
            ],
            Some(&block),
        );
        assert_eq!(with_hist_sys.len(), 2);
        assert_eq!(with_hist_sys[0].role, "system");
        assert!(with_hist_sys[0].content.starts_with("History sys\n\n"));
        assert!(with_hist_sys[0].content.contains("weather::lookup"));
        assert_eq!(with_hist_sys[1].role, "user");

        // Case 3: no system prompt at all -> prepends a leading system message.
        let without_sys =
            build_template_messages(None, &[ChatMessage::text(Role::User, "hi")], Some(&block));
        assert_eq!(without_sys.len(), 2);
        assert_eq!(without_sys[0].role, "system");
        assert_eq!(without_sys[0].content, block);
        assert_eq!(without_sys[1].role, "user");
    }

    #[test]
    fn fallback_prompt_with_tools_is_byte_identical_when_none_and_injects_when_some() {
        let msgs = vec![ChatMessage::text(Role::User, "hello")];
        assert_eq!(
            fallback_prompt_with_tools(Some("sys"), &msgs, None),
            fallback_prompt(Some("sys"), &msgs)
        );
        assert_eq!(
            fallback_prompt_with_tools(None, &msgs, None),
            fallback_prompt(None, &msgs)
        );

        let block = tools_system_block(&sample_tools())
            .unwrap()
            .expect("tools block");
        let with_sys = fallback_prompt_with_tools(Some("sys"), &msgs, Some(&block));
        assert!(with_sys.starts_with("### System:\nsys\n\n# Tools\n"));
        assert!(with_sys.contains("weather::lookup"));
        assert!(with_sys.ends_with("### User:\nhello\n\n### Assistant:\n"));

        let without_sys = fallback_prompt_with_tools(None, &msgs, Some(&block));
        assert!(without_sys.starts_with("### System:\n# Tools\n"));
        assert!(without_sys.ends_with("### User:\nhello\n\n### Assistant:\n"));

        let hist_sys = fallback_prompt_with_tools(
            None,
            &[
                ChatMessage::text(Role::System, "hist"),
                ChatMessage::text(Role::User, "hello"),
            ],
            Some(&block),
        );
        assert_eq!(hist_sys.matches("### System:\n").count(), 1);
        assert!(hist_sys.starts_with("### System:\nhist\n\n# Tools\n"));
    }

    #[test]
    fn append_inline_tool_calls_serializes_assistant_calls_into_content() {
        let mut msgs = vec![ChatMessage {
            role: Role::Assistant,
            content: "Calling tool".to_string(),
            tool_call_id: None,
            tool_calls: vec![ToolCall {
                id: Some("call_local_1".to_string()),
                name: "time::now".to_string(),
                arguments: "{}".to_string(),
            }],
            images: Vec::new(),
        }];
        append_inline_tool_calls(&mut msgs);
        assert!(msgs[0].content.starts_with("Calling tool\n"));
        assert!(msgs[0].content.contains("\"tool_calls\""));
        assert!(msgs[0].content.contains("time::now"));
        let (prefix, appended) = msgs[0].content.split_once('\n').expect("appended JSON");
        assert_eq!(prefix, "Calling tool");
        let payload: serde_json::Value =
            serde_json::from_str(appended).expect("valid tool-call JSON");
        assert_eq!(
            payload,
            serde_json::json!({
                "tool_calls": [{
                    "id": "call_local_1",
                    "name": "time::now",
                    "arguments": "{}"
                }]
            })
        );
    }
}
