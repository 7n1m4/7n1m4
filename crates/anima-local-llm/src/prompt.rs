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

use anima_llm::{ChatMessage, Role};

/// Render a role as the fallback `### <Role>:` marker label.
fn role_label(role: Role) -> &'static str {
    match role {
        Role::System => "System",
        Role::User => "User",
        Role::Assistant => "Assistant",
        Role::Tool => "Tool",
    }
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
            fallback_prompt(Some("日本語のシステム"), &[msg(Role::User, "こんにちは 🌸 café")]),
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
            assert!(!prompt_has_bos_marker(prompt), "unexpected BOS in {prompt:?}");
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
            assert!(!prompt_has_bos_marker(prompt), "unexpected BOS in {prompt:?}");
        }
    }

    #[test]
    fn bos_marker_followed_by_extra_angle_bracket_is_still_detected() {
        assert!(prompt_has_bos_marker("<bos>>"));
        assert!(prompt_has_bos_marker("<s>>"));
        assert!(prompt_has_bos_marker("<|begin_of_text|>>"));
    }
}
