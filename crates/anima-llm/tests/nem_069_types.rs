// SPDX-License-Identifier: MIT

//! Integration tests for the public type exports of `anima-llm::types`.
//!
//! Exercises only the exact public exports: `ChatChunk`, `ChatMessage`,
//! `ChatRequest`, `ContentPart`, `ImagePart`, `ModelInfo`, `Role`, `ToolCall`,
//! `ToolSpec`. Deterministic serde round-trips and empty/optional edge cases.

use anima_llm::{ChatChunk, ChatMessage, ChatRequest, ContentPart, ImagePart, ModelInfo, Role, ToolCall, ToolSpec};

#[test]
fn role_serde_lowercase_and_case_sensitive() {
    for (role, json) in [
        (Role::System, "\"system\""),
        (Role::User, "\"user\""),
        (Role::Assistant, "\"assistant\""),
        (Role::Tool, "\"tool\""),
    ] {
        assert_eq!(serde_json::to_string(&role).unwrap(), json);
        let back: Role = serde_json::from_str(json).unwrap();
        assert_eq!(back, role);
    }
    assert!(serde_json::from_str::<Role>("\"User\"").is_err());
    assert!(serde_json::from_str::<Role>("\"ADMIN\"").is_err());
    assert!(serde_json::from_str::<Role>("\"\"").is_err());
}

#[test]
fn chat_message_text_multimodal_and_tool_calls_edge_cases() {
    // Text-only: optionals skipped, images empty.
    let m = ChatMessage::text(Role::User, "hello");
    assert!(!m.has_images());
    assert_eq!(
        serde_json::to_string(&m).unwrap(),
        r#"{"role":"user","content":"hello"}"#
    );
    let back: ChatMessage = serde_json::from_str(r#"{"role":"user","content":"hello"}"#).unwrap();
    assert_eq!(back.role, Role::User);
    assert_eq!(back.content, "hello");
    assert_eq!(back.tool_call_id, None);
    assert!(back.tool_calls.is_empty());
    assert!(back.images.is_empty());

    // Multimodal: images skipped on wire but carried in memory.
    let img = ImagePart {
        mime_type: "image/png".to_string(),
        data_b64: "aGVsbG8=".to_string(),
    };
    let m = ChatMessage::with_images(Role::Assistant, "", vec![img.clone()]);
    assert!(m.has_images());
    assert_eq!(
        serde_json::to_string(&m).unwrap(),
        r#"{"role":"assistant","content":""}"#
    );
    let back: ChatMessage = serde_json::from_str(r#"{"role":"assistant","content":""}"#).unwrap();
    assert!(!back.has_images());
    assert_eq!(
        serde_json::to_string(&img).unwrap(),
        r#"{"mime_type":"image/png","data_b64":"aGVsbG8="}"#
    );
    let part_back: ImagePart =
        serde_json::from_str(r#"{"mime_type":"image/png","data_b64":"aGVsbG8="}"#).unwrap();
    assert_eq!(part_back, img);
    assert_eq!(ContentPart::Image(img), ContentPart::Image(part_back));
    assert_eq!(ContentPart::Text("x".into()), ContentPart::Text("x".into()));

    // Tool message: tool_call_id and tool_calls serialize when present.
    let mut tool_msg = ChatMessage::text(Role::Tool, "result");
    tool_msg.tool_call_id = Some("call_1".to_string());
    tool_msg.tool_calls = vec![ToolCall {
        id: Some("call_1".to_string()),
        name: "lookup".to_string(),
        arguments: r#"{"q":1}"#.to_string(),
    }];
    let json = serde_json::to_string(&tool_msg).unwrap();
    assert_eq!(
        json,
        r#"{"role":"tool","content":"result","tool_call_id":"call_1","tool_calls":[{"id":"call_1","name":"lookup","arguments":"{\"q\":1}"}]}"#
    );
    let back: ChatMessage = serde_json::from_str(&json).unwrap();
    assert_eq!(back.tool_call_id.as_deref(), Some("call_1"));
    assert_eq!(back.tool_calls[0].arguments, r#"{"q":1}"#);
}

#[test]
fn chat_request_empty_and_full_roundtrip() {
    // Minimal: no optionals set.
    let req = ChatRequest::new("gpt-x", vec![ChatMessage::text(Role::User, "hi")]);
    assert_eq!(
        serde_json::to_string(&req).unwrap(),
        r#"{"model":"gpt-x","messages":[{"role":"user","content":"hi"}]}"#
    );
    // Missing required `model` is an error.
    assert!(serde_json::from_str::<ChatRequest>(r#"{"messages":[]}"#).is_err());

    // Full: every optional set.
    let mut full = req.clone();
    full.system = Some("be brief".to_string());
    full.temperature = Some(0.5);
    full.top_p = Some(0.9);
    full.max_tokens = Some(128);
    full.tools = vec![ToolSpec::new("t", "d", "{}")];
    let json = serde_json::to_string(&full).unwrap();
    assert_eq!(
        json,
        r#"{"model":"gpt-x","messages":[{"role":"user","content":"hi"}],"system":"be brief","temperature":0.5,"top_p":0.9,"max_tokens":128,"tools":[{"name":"t","description":"d","parameters_schema":"{}"}]}"#
    );
    let back: ChatRequest = serde_json::from_str(&json).unwrap();
    assert_eq!(back.model, "gpt-x");
    assert_eq!(back.system.as_deref(), Some("be brief"));
    assert_eq!(back.temperature, Some(0.5));
    assert_eq!(back.top_p, Some(0.9));
    assert_eq!(back.max_tokens, Some(128));
    assert_eq!(back.tools[0].name, "t");

    // Missing optionals deserialize to None/empty.
    let minimal: ChatRequest = serde_json::from_str(r#"{"model":"m","messages":[]}"#).unwrap();
    assert_eq!(minimal.system, None);
    assert_eq!(minimal.temperature, None);
    assert_eq!(minimal.top_p, None);
    assert_eq!(minimal.max_tokens, None);
    assert!(minimal.tools.is_empty());
}

#[test]
fn chat_chunk_constructors_defaults_and_roundtrip() {
    let text = ChatChunk::text("ab");
    assert_eq!(text.delta, "ab");
    assert_eq!(text.finish_reason, None);
    assert_eq!(text.reasoning, None);
    assert!(text.tool_calls.is_empty());
    assert_eq!(serde_json::to_string(&text).unwrap(), r#"{"delta":"ab"}"#);

    let reasoning = ChatChunk::reasoning("think");
    assert_eq!(reasoning.delta, "");
    assert_eq!(reasoning.reasoning.as_deref(), Some("think"));
    assert_eq!(
        serde_json::to_string(&reasoning).unwrap(),
        r#"{"delta":"","reasoning":"think"}"#
    );

    let finish = ChatChunk::finish("stop");
    assert_eq!(
        serde_json::to_string(&finish).unwrap(),
        r#"{"delta":"","finish_reason":"stop"}"#
    );

    let tc = ChatChunk::tool_calls(vec![ToolCall {
        id: None,
        name: "f".to_string(),
        arguments: "{}".to_string(),
    }]);
    assert_eq!(tc.finish_reason.as_deref(), Some("tool_calls"));
    assert_eq!(
        serde_json::to_string(&tc).unwrap(),
        r#"{"delta":"","finish_reason":"tool_calls","tool_calls":[{"name":"f","arguments":"{}"}]}"#
    );

    let def = ChatChunk::default();
    assert_eq!(serde_json::to_string(&def).unwrap(), r#"{"delta":""}"#);
    let back: ChatChunk = serde_json::from_str(r#"{"delta":"x"}"#).unwrap();
    assert_eq!(back.delta, "x");
    assert_eq!(back.finish_reason, None);
    assert!(back.tool_calls.is_empty());
}

#[test]
fn tool_spec_and_tool_call_serde_edge_cases() {
    // ToolSpec: parameters_schema stays a raw JSON string.
    let spec = ToolSpec::new("search", "search docs", r#"{"type":"object"}"#);
    assert_eq!(
        serde_json::to_string(&spec).unwrap(),
        r#"{"name":"search","description":"search docs","parameters_schema":"{\"type\":\"object\"}"}"#
    );
    let back: ToolSpec = serde_json::from_str(
        r#"{"name":"search","description":"search docs","parameters_schema":"{\"type\":\"object\"}"}"#,
    )
    .unwrap();
    assert_eq!(back.name, "search");
    assert_eq!(back.parameters_schema, r#"{"type":"object"}"#);

    // ToolCall: id optional-skipped, arguments defaults to "".
    let bare = ToolCall::default();
    assert_eq!(bare.id, None);
    assert_eq!(bare.name, "");
    assert_eq!(bare.arguments, "");
    assert_eq!(
        serde_json::to_string(&ToolCall {
            name: "f".to_string(),
            ..Default::default()
        })
        .unwrap(),
        r#"{"name":"f","arguments":""}"#
    );
    let parsed: ToolCall = serde_json::from_str(r#"{"name":"f"}"#).unwrap();
    assert_eq!(parsed.id, None);
    assert_eq!(parsed.arguments, "");
    let full: ToolCall = serde_json::from_str(
        r#"{"id":"c1","name":"f","arguments":"{\"a\":1}"}"#,
    )
    .unwrap();
    assert_eq!(full.id.as_deref(), Some("c1"));
    assert_eq!(full.arguments, r#"{"a":1}"#);
}

#[test]
fn model_info_owned_by_optional_and_empty_id_edge_cases() {
    let bare = ModelInfo {
        id: "m1".to_string(),
        owned_by: None,
    };
    assert_eq!(serde_json::to_string(&bare).unwrap(), r#"{"id":"m1"}"#);
    let owned = ModelInfo {
        id: "m1".to_string(),
        owned_by: Some("org".to_string()),
    };
    assert_eq!(
        serde_json::to_string(&owned).unwrap(),
        r#"{"id":"m1","owned_by":"org"}"#
    );
    let back: ModelInfo = serde_json::from_str(r#"{"id":"m1"}"#).unwrap();
    assert_eq!(back.id, "m1");
    assert_eq!(back.owned_by, None);
    let empty_id: ModelInfo = serde_json::from_str(r#"{"id":""}"#).unwrap();
    assert_eq!(empty_id.id, "");
    assert!(serde_json::from_str::<ModelInfo>(r#"{"owned_by":"o"}"#).is_err());
}
