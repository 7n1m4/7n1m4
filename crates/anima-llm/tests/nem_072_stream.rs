// SPDX-License-Identifier: MIT

//! Deterministic integration tests for [`crate::stream`] edge cases, exercised
//! through the public `build_client` / `ChatProvider::stream` surface.
//!
//! `sse_chat_stream` and `PayloadMapper` are `pub(crate)`, so the stream pump
//! is driven end-to-end over a mockito HTTP server. Covered: chunk
//! aggregation/collection, error propagation, empty stream, and
//! cancellation/drop safety.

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

#[tokio::test]
async fn stream_aggregates_deltas_reasoning_and_finish_reason() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello\",\"reasoning_content\":null},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\",\"reasoning_content\":\"thinking\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\" world\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let _mock = server
        .mock("POST", "/v1/chat/completions")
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
    let client = build_client(def, test_config(&format!("{}/v1", server.url())))
        .unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();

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

    assert_eq!(deltas, vec!["Hello", " world"]);
    assert_eq!(reasoning, vec!["thinking"]);
    assert_eq!(finishes, vec!["stop"]);
}

#[tokio::test]
async fn stream_propagates_http_error_as_provider_error() {
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("POST", "/v1/chat/completions")
        .with_status(500)
        .with_header("content-type", "application/json")
        .with_body(r#"{"error":{"message":"model overloaded"}}"#)
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url())))
        .unwrap();
    let err = match client.stream(simple_request()).await {
        Err(e) => e,
        Ok(_) => panic!("expected an error from a failing HTTP stream"),
    };

    match err {
        LlmError::Provider(msg) => assert!(msg.contains("HTTP 500")),
        other => panic!("expected Provider error, got {other:?}"),
    }
}

#[tokio::test]
async fn stream_empty_immediately_terminates() {
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("POST", "/v1/chat/completions")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body("data: [DONE]\n\n")
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url())))
        .unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();

    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn stream_drop_mid_stream_is_safe() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"first\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"second\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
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
    let client = build_client(def, test_config(&format!("{}/v1", server.url())))
        .unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();

    let first = stream.next().await.expect("first chunk must arrive").expect("first chunk Ok");
    assert_eq!(first.delta, "first");

    // Drop the stream before termination; must complete without panic or hang.
    drop(stream);
}

#[tokio::test]
async fn stream_malformed_payload_terminates_with_decode_error() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":null}]}\n\n",
        "data: not-valid-json\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"leaked\"},\"finish_reason\":null}]}\n\n",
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
    let client = build_client(def, test_config(&format!("{}/v1", server.url())))
        .unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();

    let first = stream.next().await.expect("first chunk").expect("first chunk Ok");
    assert_eq!(first.delta, "ok");

    let err = stream
        .next()
        .await
        .expect("malformed payload must terminate the stream")
        .expect_err("mapper error must surface");
    match err {
        LlmError::Decode(msg) => assert!(!msg.is_empty()),
        other => panic!("expected Decode error, got {other:?}"),
    }

    // Stream must terminate after the error; nothing may leak through.
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn stream_trailing_unterminated_frame_is_flushed_at_eof() {
    let mut server = Server::new_async().await;
    // Last frame has no trailing blank line and no [DONE]; the body simply
    // closes. `finish()` must flush the accumulated frame.
    let sse_body = "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"tail\"},\"finish_reason\":\"stop\"}]}";
    let _mock = server
        .mock("POST", "/v1/chat/completions")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.url())))
        .unwrap();
    let mut stream = client.stream(simple_request()).await.unwrap();

    let chunk = stream
        .next()
        .await
        .expect("trailing frame must be flushed at EOF")
        .expect("trailing frame Ok");
    assert_eq!(chunk.delta, "tail");
    assert_eq!(chunk.finish_reason.as_deref(), Some("stop"));

    assert!(stream.next().await.is_none());
}
