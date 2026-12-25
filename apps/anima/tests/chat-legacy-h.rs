// SPDX-License-Identifier: MIT
//! Producer suggestion prompt and decode behavior carried over from Flutter.

use anima_runtime::composer::{ProducerOptions, build_producer_messages, parse_producer_response};
use anima_types::LlmCompleteMessage;

fn message(role: &str, content: &str) -> LlmCompleteMessage {
    LlmCompleteMessage {
        role: role.into(),
        content: content.into(),
    }
}

#[test]
fn producer_context_depth_zero_with_count_four_omits_history() {
    let messages = build_producer_messages(
        "Mira",
        &[
            message("system", "system rule"),
            message("user", "oldest [wave] <|ACT:joy|>line"),
            message("tool", "tool output"),
            message("assistant", "Hi [wave] <|ACT:joy|>there"),
            message("user", "latest"),
        ],
        None,
        ProducerOptions {
            count: 4,
            context_depth: 0,
            ..ProducerOptions::default()
        },
    );
    assert_eq!(
        messages[1].content,
        "Here is the conversation history so far:\n\n\nGenerate 4 options for what the User could say next."
    );
    assert!(!messages[1].content.contains("oldest"));
    assert!(!messages[1].content.contains("latest"));
    assert!(!messages[1].content.contains("system rule"));
}

#[test]
fn producer_text_json_array_is_not_coerced_into_choices() {
    let error = parse_producer_response(None, r#"["a","b"]"#, 2).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Could not generate suggestions. Check your provider settings and retry."
    );
}
