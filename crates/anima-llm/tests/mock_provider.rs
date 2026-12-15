// SPDX-License-Identifier: MIT

//! Mock-server integration tests for the chat clients.
//!
//! Uses `mockito` to stand up an in-test HTTP provider. The SSE responses
//! exercise the incremental parser (partial lines, `\r\n`, provider-specific
//! frame shapes) end to end: `stream()` must surface typed deltas and the
//! terminal finish reason, and `models()` must parse each provider's wire
//! format.

use anima_llm::{
    build_client, ChatMessage, ChatRequest, LlmError, ProviderConfig, ProviderRegistry, Role,
};
use futures_util::StreamExt as _;
use mockito::{Matcher, Server};
use serde_json::json;

fn test_config(base_url: &str) -> ProviderConfig {
    ProviderConfig {
        api_key: Some("sk-test".into()),
        base_url: Some(base_url.into()),
        model: Some("test-model".into()),
        extra_json: serde_json::Map::new(),
    }
}

fn simple_request() -> ChatRequest {
    ChatRequest::new(
        "test-model",
        vec![ChatMessage {
            role: Role::User,
            content: "Say hi".into(),
            tool_call_id: None,
            tool_calls: Vec::new(),
            images: Vec::new(),
        }],
    )
}

async fn collect_text(
    stream: &mut anima_llm::ChatStream,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut deltas = Vec::new();
    let mut reasoning = Vec::new();
    let mut finishes = Vec::new();
    while let Some(item) = stream.next().await {
        let chunk = item.expect("stream item must be Ok");
        if !chunk.delta.is_empty() {
            deltas.push(chunk.delta);
        }
        if let Some(r) = chunk.reasoning {
            reasoning.push(r);
        }
        if let Some(f) = chunk.finish_reason {
            finishes.push(f);
        }
    }
    (deltas, reasoning, finishes)
}

#[tokio::test]
async fn openai_compatible_stream_emits_deltas_and_terminates_on_done() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"id\":\"chatcmpl-mock\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hello\"},\"finish_reason\":null}]}\n",
        "\n",
        "data: {\"id\":\"chatcmpl-mock\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\" world\"},\"finish_reason\":null}]}\n",
        "\n",
        "data: {\"id\":\"chatcmpl-mock\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n",
        "\n",
        "data: [DONE]\n",
        "\n",
    );
    let mock = server
        .mock("POST", "/v1/chat/completions")
        .match_header("authorization", "Bearer sk-test")
        .match_body(Matcher::PartialJson(json!({
            "model": "test-model",
            "stream": true,
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();

    let mut stream = client.stream(simple_request()).await.unwrap();
    let (deltas, _, finishes) = collect_text(&mut stream).await;

    assert_eq!(deltas, vec!["Hello", " world"]);
    assert_eq!(finishes, vec!["stop"]);
    mock.assert_async().await;
}

#[tokio::test]
async fn openai_compatible_stream_surfaces_reasoning_content() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"thinking\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"answer\"},\"finish_reason\":null}]}\n\n",
        "data: [DONE]\n\n",
    );
    let _mock = server
        .mock("POST", "/v1/chat/completions")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("deepseek").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();

    let mut stream = client.stream(simple_request()).await.unwrap();
    let (deltas, reasoning, _) = collect_text(&mut stream).await;

    assert_eq!(reasoning, vec!["thinking"]);
    assert_eq!(deltas, vec!["answer"]);
}

#[tokio::test]
async fn openai_compatible_models_parses_the_data_array() {
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("GET", "/v1/models")
        .match_header("authorization", "Bearer sk-test")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "object": "list",
                "data": [
                    {"id": "model-a", "object": "model", "created": 1, "owned_by": "acme"},
                    {"id": "model-b", "object": "model", "created": 2, "owned_by": "acme"},
                ]
            })
            .to_string(),
        )
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();

    let models = client.models().await.unwrap();
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["model-a", "model-b"]);
}

#[tokio::test]
async fn openai_compatible_provider_error_body_maps_to_provider_error() {
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("POST", "/v1/chat/completions")
        .with_status(401)
        .with_header("content-type", "application/json")
        .with_body(r#"{"error":{"message":"invalid api key"}}"#)
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();

    let err = match client.stream(simple_request()).await {
        Ok(_) => panic!("expected provider error"),
        Err(e) => e,
    };
    match err {
        LlmError::Provider(msg) => assert!(msg.contains("401"), "unexpected message: {msg}"),
        other => panic!("expected Provider error, got {other:?}"),
    }
}

#[tokio::test]
async fn partial_deltas_before_provider_error() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"A\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"B\"},\"finish_reason\":null}]}\n\n",
        "data: {\"error\":{\"message\":\"boom after partials\"}}\n\n",
    );
    let _mock = server
        .mock("POST", "/v1/chat/completions")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();

    let mut stream = client.stream(simple_request()).await.unwrap();
    let mut deltas = Vec::new();
    let mut err = None;
    while let Some(item) = stream.next().await {
        match item {
            Ok(chunk) if !chunk.delta.is_empty() => deltas.push(chunk.delta),
            Ok(_) => {}
            Err(e) => {
                err = Some(e);
                break;
            }
        }
    }

    assert_eq!(deltas, vec!["A", "B"]);
    match err {
        Some(LlmError::Provider(msg)) => assert_eq!(msg, "boom after partials"),
        other => panic!("expected Provider error after partials, got {other:?}"),
    }
}

#[tokio::test]
async fn openai_malformed_sse_payload_after_delta_is_decode_error_and_terminates() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"A\"},\"finish_reason\":null}]}\n\n",
        "data: {not json}\n\n",
        "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"B\"},\"finish_reason\":null}]}\n\n",
        "data: [DONE]\n\n",
    );
    let _mock = server
        .mock("POST", "/v1/chat/completions")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();
    let mut deltas = Vec::new();
    let mut err = None;
    while let Some(item) = stream.next().await {
        match item {
            Ok(chunk) if !chunk.delta.is_empty() => deltas.push(chunk.delta),
            Ok(_) => {}
            Err(e) => {
                err = Some(e);
                break;
            }
        }
    }
    assert_eq!(deltas, vec!["A"]);
    assert!(
        matches!(err, Some(LlmError::Decode(_))),
        "expected Decode error after partials, got {err:?}"
    );
    // Stream terminated on the decode error: no further items (no "B").
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn anthropic_stream_emits_text_and_stop_reason() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_mock\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-mock\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n",
        "\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n",
        "\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n",
        "\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\" there\"}}\n",
        "\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n",
        "\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":2}}\n",
        "\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n",
        "\n",
    );
    let mock = server
        .mock("POST", "/v1/messages")
        .match_header("x-api-key", "sk-test")
        .match_header("anthropic-version", "2023-06-01")
        .match_body(Matcher::PartialJson(json!({
            "model": "test-model",
            "stream": true,
            "max_tokens": 4096,
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("anthropic").unwrap();
    // Base URL override to point at the mock; path stays /v1/messages.
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();

    let mut stream = client.stream(simple_request()).await.unwrap();
    let (deltas, _, finishes) = collect_text(&mut stream).await;

    assert_eq!(deltas, vec!["Hi", " there"]);
    assert_eq!(finishes, vec!["end_turn"]);
    mock.assert_async().await;
}

#[tokio::test]
async fn anthropic_models_parses_the_data_array() {
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("GET", "/v1/models")
        .match_header("x-api-key", "sk-test")
        .match_header("anthropic-version", "2023-06-01")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "data": [
                    {"id": "claude-mock-1", "display_name": "Claude Mock 1", "created_at": "2024-10-22T00:00:00Z"},
                ],
                "has_more": false,
                "first_id": "claude-mock-1",
                "last_id": "claude-mock-1",
            })
            .to_string(),
        )
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("anthropic").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();

    let models = client.models().await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "claude-mock-1");
}

#[tokio::test]
async fn gemini_stream_emits_text_and_finish_reason() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Hello\"}]},\"index\":0}],\"usageMetadata\":{\"promptTokenCount\":4,\"candidatesTokenCount\":1,\"totalTokenCount\":5}}\n",
        "\n",
        "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\" from gemini\"}]},\"index\":0}]}\n",
        "\n",
        "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"\"}]},\"finishReason\":\"STOP\",\"index\":0}]}\n",
        "\n",
    );
    let mock = server
        .mock(
            "POST",
            "/v1beta/models/test-model:streamGenerateContent?alt=sse",
        )
        .match_header("x-goog-api-key", "sk-test")
        .match_body(Matcher::PartialJson(json!({
            "contents": [{ "role": "user", "parts": [{ "text": "Say hi" }] }],
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("google-generative-ai").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1beta", server.url()))).unwrap();

    let mut req = simple_request();
    req.model = "test-model".into();
    let mut stream = client.stream(req).await.unwrap();
    let (deltas, _, finishes) = collect_text(&mut stream).await;

    assert_eq!(deltas, vec!["Hello", " from gemini"]);
    assert_eq!(finishes, vec!["STOP"]);
    mock.assert_async().await;
}

#[tokio::test]
async fn gemini_models_strips_the_models_prefix() {
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("GET", "/v1beta/models")
        .match_header("x-goog-api-key", "sk-test")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "models": [
                    {"name": "models/gemini-mock-1", "displayName": "Gemini Mock 1", "inputTokenLimit": 1000000},
                ]
            })
            .to_string(),
        )
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("google-generative-ai").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1beta", server.url()))).unwrap();

    let models = client.models().await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "gemini-mock-1");
}

#[tokio::test]
async fn unsupported_providers_report_unsupported_at_call_time() {
    let reg = ProviderRegistry::new();
    for id in [
        "amazon-bedrock",
        "laya-local",
        "openjev-local",
        "typesafe-ai",
    ] {
        let def = reg.get(id).unwrap();
        let client = build_client(def, ProviderConfig::default()).unwrap();

        let models_err = client.models().await.unwrap_err();
        assert!(
            matches!(models_err, LlmError::UnsupportedProvider(_)),
            "{id}: expected UnsupportedProvider, got {models_err:?}"
        );

        let stream_err = match client.stream(simple_request()).await {
            Ok(_) => panic!("expected unsupported-provider error"),
            Err(e) => e,
        };
        assert!(
            matches!(stream_err, LlmError::UnsupportedProvider(_)),
            "{id}: expected UnsupportedProvider, got {stream_err:?}"
        );
    }
}

#[tokio::test]
async fn ollama_builds_without_api_key() {
    let reg = ProviderRegistry::new();
    let def = reg.get("ollama").unwrap();
    // No api_key in config; local providers must build fine.
    let client = build_client(
        def,
        ProviderConfig {
            api_key: None,
            base_url: Some("http://127.0.0.1:11434/v1".into()),
            model: Some("llama3".into()),
            extra_json: serde_json::Map::new(),
        },
    )
    .unwrap();
    assert_eq!(client.id(), "ollama");
}

#[tokio::test]
async fn openai_compatible_request_carries_typed_tools() {
    let mut server = Server::new_async().await;
    let sse_body = "data: [DONE]\n\n";
    let mock = server
        .mock("POST", "/v1/chat/completions")
        .match_body(Matcher::PartialJson(json!({
            "tools": [{
                "type": "function",
                "function": {
                    "name": "get_time",
                    "description": "Get the current time",
                    "parameters": { "type": "object", "properties": {} },
                },
            }],
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .expect(1)
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();

    let mut req = simple_request();
    req.tools = vec![anima_llm::ToolSpec::new(
        "get_time",
        "Get the current time",
        r#"{"type":"object","properties":{}}"#,
    )];
    let mut stream = client.stream(req).await.unwrap();
    let (deltas, _, _) = collect_text(&mut stream).await;
    assert!(deltas.is_empty());
    mock.assert_async().await;
}

#[tokio::test]
async fn invalid_tool_schema_fails_before_any_request() {
    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config("http://127.0.0.1:1/v1")).unwrap();

    let mut req = simple_request();
    req.tools = vec![anima_llm::ToolSpec::new("bad_tool", "Broken", "{not json")];
    let err = match client.stream(req).await {
        Ok(_) => panic!("expected InvalidConfig"),
        Err(e) => e,
    };
    assert!(matches!(err, LlmError::InvalidConfig(_)));
}

fn image_request() -> ChatRequest {
    ChatRequest::new(
        "test-model",
        vec![ChatMessage::with_images(
            Role::User,
            "Describe this image",
            vec![anima_llm::ImagePart {
                mime_type: "image/png".into(),
                data_b64: "aGVsbG8=".into(),
            }],
        )],
    )
}

#[test]
fn text_only_message_serializes_without_images_field() {
    // Legacy shape pin: `images` is skipped, so existing stored/wire
    // payloads stay byte-identical for text-only callers.
    let msg = ChatMessage::text(Role::User, "Say hi");
    let value = serde_json::to_value(&msg).unwrap();
    assert_eq!(value, json!({ "role": "user", "content": "Say hi" }));
}

#[tokio::test]
async fn openai_image_part_emits_content_parts_array() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/v1/chat/completions")
        .match_body(Matcher::PartialJson(json!({
            "messages": [{
                "role": "user",
                "content": [
                    { "type": "text", "text": "Describe this image" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,aGVsbG8=" } },
                ],
            }],
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body("data: [DONE]\n\n")
        .expect(1)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();
    let mut stream = client.stream(image_request()).await.unwrap();
    let _ = collect_text(&mut stream).await;
    mock.assert_async().await;
}

#[tokio::test]
async fn anthropic_image_part_emits_image_blocks() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/v1/messages")
        .match_body(Matcher::PartialJson(json!({
            "messages": [{
                "role": "user",
                "content": [
                    { "type": "text", "text": "Describe this image" },
                    { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "aGVsbG8=" } },
                ],
            }],
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n")
        .expect(1)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("anthropic").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();
    let mut stream = client.stream(image_request()).await.unwrap();
    let _ = collect_text(&mut stream).await;
    mock.assert_async().await;
}

#[tokio::test]
async fn gemini_image_part_emits_inline_data() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock(
            "POST",
            "/v1beta/models/test-model:streamGenerateContent?alt=sse",
        )
        .match_body(Matcher::PartialJson(json!({
            "contents": [{
                "role": "user",
                "parts": [
                    { "text": "Describe this image" },
                    { "inline_data": { "mime_type": "image/png", "data": "aGVsbG8=" } },
                ],
            }],
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body("data: {}\n\n")
        .expect(1)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("google-generative-ai").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1beta", server.url()))).unwrap();
    let mut stream = client.stream(image_request()).await.unwrap();
    let _ = collect_text(&mut stream).await;
    mock.assert_async().await;
}

#[tokio::test]
async fn openai_text_only_request_keeps_plain_string_content() {
    // Byte-identical pin: text-only messages must NOT switch to the
    // content-parts array form.
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/v1/chat/completions")
        .match_body(Matcher::PartialJson(json!({
            "messages": [{ "role": "user", "content": "Say hi" }],
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body("data: [DONE]\n\n")
        .expect(1)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();
    let _ = collect_text(&mut stream).await;
    mock.assert_async().await;
}

#[tokio::test]
async fn anthropic_text_only_request_keeps_plain_string_content() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/v1/messages")
        .match_body(Matcher::PartialJson(json!({
            "messages": [{ "role": "user", "content": "Say hi" }],
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n")
        .expect(1)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("anthropic").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();
    let _ = collect_text(&mut stream).await;
    mock.assert_async().await;
}

#[tokio::test]
async fn gemini_text_only_request_keeps_single_text_part() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock(
            "POST",
            "/v1beta/models/test-model:streamGenerateContent?alt=sse",
        )
        .match_body(Matcher::PartialJson(json!({
            "contents": [{ "role": "user", "parts": [{ "text": "Say hi" }] }],
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body("data: {}\n\n")
        .expect(1)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("google-generative-ai").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1beta", server.url()))).unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();
    let _ = collect_text(&mut stream).await;
    mock.assert_async().await;
}

#[tokio::test]
async fn provider_history_matches_calls_to_results_and_forwards_sampling() {
    let output = "photo\n[image] {\"data\":\"YWJj\"}\n{\"score\":42}";
    let arguments = r#"{"tz":"UTC"}"#;
    let mut assistant = ChatMessage::text(Role::Assistant, "Checking.");
    assistant.tool_calls.push(anima_llm::ToolCall {
        id: Some("call_1".into()),
        name: "get_time".into(),
        arguments: arguments.into(),
    });
    let mut result = ChatMessage::text(Role::Tool, output);
    result.tool_call_id = Some("call_1".into());
    let mut request = simple_request();
    request.messages.extend([assistant, result]);
    request.top_p = Some(0.75);
    for (provider, path, body) in [
        (
            "openai",
            "/chat/completions",
            json!({"top_p":0.75,"messages":[
                {"role":"user","content":"Say hi"},
                {"role":"assistant","content":"Checking.","tool_calls":[{"type":"function","id":"call_1",
                    "function":{"name":"get_time","arguments":arguments}}]},
                {"role":"tool","tool_call_id":"call_1","content":output}
            ]}),
        ),
        (
            "anthropic",
            "/messages",
            json!({"top_p":0.75,"messages":[
                {"role":"user","content":"Say hi"},
                {"role":"assistant","content":[{"type":"text","text":"Checking."},
                    {"type":"tool_use","id":"call_1","name":"get_time","input":{"tz":"UTC"}}]},
                {"role":"user","content":[{"type":"tool_result","tool_use_id":"call_1","content":output}]}
            ]}),
        ),
        (
            "google-generative-ai",
            "/models/test-model:streamGenerateContent?alt=sse",
            json!({
                "generationConfig":{"topP":0.75},"contents":[
                    {"role":"user","parts":[{"text":"Say hi"}]},
                    {"role":"model","parts":[{"text":"Checking."},
                        {"functionCall":{"id":"call_1","name":"get_time","args":{"tz":"UTC"}}}]},
                    {"role":"user","parts":[{"functionResponse":{"id":"call_1","name":"get_time","response":{"output":output}}}]}
                ]
            }),
        ),
    ] {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("POST", path)
            .match_body(Matcher::PartialJson(body))
            .with_body("data: [DONE]\n\n")
            .create_async()
            .await;
        let def = ProviderRegistry::new().get(provider).unwrap();
        let client = build_client(def, test_config(&server.url())).unwrap();
        let mut stream = client.stream(request.clone()).await.unwrap();
        assert!(stream.next().await.is_none());
        mock.assert_async().await;
    }
}

#[tokio::test]
async fn done_discards_unterminated_tail() {
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("POST", "/chat/completions")
        .with_body("data: [DONE]\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"late\"}}]}")
        .create_async()
        .await;
    let def = ProviderRegistry::new().get("openai").unwrap();
    let client = build_client(def, test_config(&server.url())).unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn gemini_prompt_block_is_a_provider_error() {
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("POST", "/models/test-model:streamGenerateContent?alt=sse")
        .with_body("data: {\"promptFeedback\":{\"blockReason\":\"SAFETY\"}}\n\n")
        .create_async()
        .await;
    let def = ProviderRegistry::new().get("google-generative-ai").unwrap();
    let client = build_client(def, test_config(&server.url())).unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();
    assert!(
        matches!(stream.next().await, Some(Err(LlmError::Provider(reason))) if reason.contains("SAFETY"))
    );
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn openai_tool_call_deltas_surface_on_chunks() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        r#"data: {"choices":[{"delta":{"tool_calls":[{"id":"call_1","function":{"name":"get_time","arguments":"{\"tz\":"}}]},"finish_reason":null}]}"#,
        "\n\n",
        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"UTC\"}"}}]},"finish_reason":"tool_calls"}]}"#,
        "\n\n",
        "data: [DONE]\n\n",
    );
    let _mock = server
        .mock("POST", "/v1/chat/completions")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();
    let mut calls = Vec::new();
    let mut finish = None;
    while let Some(item) = stream.next().await {
        let chunk = item.unwrap();
        calls.extend(chunk.tool_calls);
        if chunk.finish_reason.is_some() {
            finish = chunk.finish_reason;
        }
    }
    assert_eq!(finish.as_deref(), Some("tool_calls"));
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].id.as_deref(), Some("call_1"));
    assert_eq!(calls[1].id, calls[0].id);
    assert_eq!(calls[0].name, "get_time");
    let joined: String = calls.iter().map(|c| c.arguments.clone()).collect();
    assert_eq!(joined, "{\"tz\":\"UTC\"}");
}

#[tokio::test]
async fn openai_interleaved_tool_fragments_keep_call_ids() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"A","function":{"arguments":"{\"city\":"}},{"index":1,"id":"B","function":{"arguments":"{\"tz\":"}}]},"finish_reason":null}]}"#,
        "\n\n",
        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":1,"function":{"arguments":"\"UTC\"}"}}]},"finish_reason":null}]}"#,
        "\n\n",
        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"Oslo\"}"}}]},"finish_reason":"tool_calls"}]}"#,
        "\n\n",
        "data: [DONE]\n\n",
    );
    let _mock = server
        .mock("POST", "/v1/chat/completions")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();
    let mut calls = Vec::new();
    let mut finish = None;
    while let Some(item) = stream.next().await {
        let chunk = item.unwrap();
        calls.extend(chunk.tool_calls);
        if chunk.finish_reason.is_some() {
            finish = chunk.finish_reason;
        }
    }
    assert_eq!(finish.as_deref(), Some("tool_calls"));
    let ids: Vec<Option<&str>> = calls.iter().map(|c| c.id.as_deref()).collect();
    assert_eq!(ids, vec![Some("A"), Some("B"), Some("B"), Some("A")]);
    let joined_for = |id: &str| {
        calls
            .iter()
            .filter(|c| c.id.as_deref() == Some(id))
            .map(|c| c.arguments.as_str())
            .collect::<String>()
    };
    assert_eq!(joined_for("A"), "{\"city\":\"Oslo\"}");
    assert_eq!(joined_for("B"), "{\"tz\":\"UTC\"}");
}

#[tokio::test]
async fn anthropic_tool_use_fragments_accumulate() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        r#"event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"get_time","input":{}}}"#,
        "\n\n",
        r#"event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"tz\":"}}"#,
        "\n\n",
        r#"event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"UTC\"}"}}"#,
        "\n\n",
        r#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
        "\n\n",
    );
    let _mock = server
        .mock("POST", "/v1/messages")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("anthropic").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();
    let mut calls = Vec::new();
    while let Some(item) = stream.next().await {
        calls.extend(item.unwrap().tool_calls);
    }
    assert!(calls
        .iter()
        .all(|call| call.id.as_deref() == Some("toolu_1")));
    assert_eq!(calls[0].name, "get_time");
    let joined: String = calls.iter().map(|c| c.arguments.clone()).collect();
    assert_eq!(joined, "{\"tz\":\"UTC\"}");
}

#[tokio::test]
async fn gemini_function_call_parts_surface() {
    let mut server = Server::new_async().await;
    let sse_body = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"get_time\",\"args\":{\"tz\":\"UTC\"}}}]},\"finishReason\":\"STOP\"}]}\n\n";
    let _mock = server
        .mock(
            "POST",
            "/v1beta/models/test-model:streamGenerateContent?alt=sse",
        )
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("google-generative-ai").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1beta", server.url()))).unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();
    let mut calls = Vec::new();
    while let Some(item) = stream.next().await {
        calls.extend(item.unwrap().tool_calls);
    }
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "get_time");
    assert_eq!(calls[0].arguments, "{\"tz\":\"UTC\"}");
}

#[tokio::test]
async fn openai_stream_bom_bare_cr_unicode_and_post_done_leak_guard() {
    let mut server = Server::new_async().await;
    // Initial UTF-8 BOM (\u{feff}) + bare-CR line/frame delimiters (\r\r),
    // Unicode delta text, then [DONE]; the valid extra delta after DONE
    // must not leak into visible text (collect_text also asserts no Err).
    let sse_body = concat!(
        "\u{feff}data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"café \"},\"finish_reason\":null}]}\r\r",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"雪 ❄\"},\"finish_reason\":null}]}\r\r",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\r\r",
        "data: [DONE]\r\r",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"LEAKED\"},\"finish_reason\":null}]}\r\r",
    );
    let mock = server
        .mock("POST", "/v1/chat/completions")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;
    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url()))).unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();
    let (deltas, reasoning, finishes) = collect_text(&mut stream).await;
    assert_eq!(deltas, vec!["café ", "雪 ❄"]);
    assert_eq!(deltas.join(""), "café 雪 ❄");
    assert!(reasoning.is_empty());
    assert_eq!(finishes, vec!["stop"]);
    mock.assert_async().await;
}
