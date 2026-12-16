//! Deterministic integration tests for `crates/anima-llm/src/client_anthropic.rs`.
//!
//! Uses only the crate's public exports. Client construction and config
//! validation are local and never touch the network; the loopback mock server
//! (mockito) binds 127.0.0.1 and never reaches the internet.

use anima_llm::{
    build_client, AnthropicClient, ChatProvider, LlmError, LlmProviderKind, ModelInfo,
    ProviderConfig, ProviderDef, ProviderRegistry, Role,
};

use anima_llm::{ChatMessage, ChatRequest};
use futures_util::StreamExt as _;

fn anthropic_def() -> ProviderDef {
    *ProviderRegistry::new()
        .get("anthropic")
        .expect("anthropic def registered")
}

fn cfg(api_key: Option<&str>, base_url: Option<&str>) -> ProviderConfig {
    ProviderConfig {
        api_key: api_key.map(str::to_owned),
        base_url: base_url.map(str::to_owned),
        model: None,
        extra_json: Default::default(),
    }
}

fn client(api_key: Option<&str>, base_url: Option<&str>) -> AnthropicClient {
    AnthropicClient::new(anthropic_def(), cfg(api_key, base_url)).expect("client builds")
}

fn simple_request() -> ChatRequest {
    ChatRequest::new(
        "claude-test",
        vec![ChatMessage::text(Role::User, "Say hi")],
    )
}

async fn collect_text(
    stream: &mut anima_llm::ChatStream,
) -> (Vec<String>, Vec<String>) {
    let mut deltas = Vec::new();
    let mut finishes = Vec::new();
    while let Some(item) = stream.next().await {
        let chunk = item.expect("stream item must be Ok");
        if !chunk.delta.is_empty() {
            deltas.push(chunk.delta);
        }
        if let Some(f) = chunk.finish_reason {
            finishes.push(f);
        }
    }
    (deltas, finishes)
}

#[test]
fn client_construction_reflects_def_and_config() {
    let c = client(Some("sk-ant-x"), None);
    assert_eq!(c.id(), "anthropic");
    assert_eq!(c.def.id, "anthropic");
    assert_eq!(c.def.label, "Anthropic");
    assert_eq!(c.config.api_key.as_deref(), Some("sk-ant-x"));
    assert_eq!(c.config.base_url.as_deref(), None);

    let custom = client(Some("sk-ant-x"), Some("https://proxy.example/v1///"));
    // base_url() is private; config stores the raw override verbatim.
    assert_eq!(custom.config.api_key.as_deref(), Some("sk-ant-x"));
    assert_eq!(
        custom.config.base_url.as_deref(),
        Some("https://proxy.example/v1///")
    );
}

#[test]
fn missing_api_key_rejected_at_construction() {
    let missing = AnthropicClient::new(anthropic_def(), cfg(None, None));
    match missing {
        Err(LlmError::InvalidConfig(msg)) => {
            assert!(msg.contains("api_key is required"), "msg: {msg}");
        }
        other => panic!("expected InvalidConfig, got {:?}", other.map(|_| "ok")),
    }

    let blank = AnthropicClient::new(
        anthropic_def(),
        cfg(Some("   "), None),
    );
    match blank {
        Err(LlmError::InvalidConfig(msg)) => {
            assert!(msg.contains("api_key is required"), "msg: {msg}");
        }
        other => panic!("expected InvalidConfig, got {:?}", other.map(|_| "ok")),
    }
}

#[test]
fn build_client_routes_anthropic_to_client() {
    let client = build_client(
        &anthropic_def(),
        cfg(Some("sk-ant-x"), None),
    )
    .expect("build_client succeeds with key");
    assert_eq!(client.id(), "anthropic");

    let missing = build_client(&anthropic_def(), cfg(None, None));
    match missing {
        Err(LlmError::InvalidConfig(msg)) => {
            assert!(msg.contains("api_key is required"), "msg: {msg}");
        }
        other => panic!("expected InvalidConfig, got {:?}", other.map(|_| "ok")),
    }
}

#[test]
fn provider_id_and_compat_metadata() {
    let def = anthropic_def();
    assert_eq!(def.id, "anthropic");
    assert_eq!(def.label, "Anthropic");
    assert_eq!(def.kind, LlmProviderKind::Anthropic);
    assert_eq!(def.base_url, Some("https://api.anthropic.com/v1"));

    let compat = def.compat;
    assert!(compat.chat, "anthropic supports chat");
    assert!(compat.streaming, "anthropic supports streaming");
    assert!(compat.tools, "anthropic supports tools");
    assert!(compat.models_endpoint, "anthropic exposes /models");
    assert!(compat.note.is_none());
}

#[tokio::test]
async fn loopback_mock_stream_parses_text_and_stop_reason() {
    let mut server = mockito::Server::new_async().await;
    let sse_body = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_mock\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-mock\",\"content\":[],\"stop_reason\":null}}\n",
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
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n",
        "\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n",
        "\n",
    );
    let _mock = server
        .mock("POST", "/messages")
        .match_header("x-api-key", "sk-ant-x")
        .match_header("anthropic-version", "2023-06-01")
        .match_body(mockito::Matcher::PartialJson(serde_json::json!({
            "model": "claude-test",
            "stream": true,
            "max_tokens": 4096,
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;

    let client = client(Some("sk-ant-x"), Some(&server.url()));
    let mut stream = client.stream(simple_request()).await.expect("stream opens");
    let (deltas, finishes) = collect_text(&mut stream).await;

    assert_eq!(deltas, vec!["Hi", " there"]);
    assert_eq!(finishes, vec!["end_turn"]);
    _mock.assert_async().await;
}

#[tokio::test]
async fn loopback_mock_models_parses_data_array() {
    let mut server = mockito::Server::new_async().await;
    let _mock = server
        .mock("GET", "/models")
        .match_header("x-api-key", "sk-ant-x")
        .match_header("anthropic-version", "2023-06-01")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            serde_json::json!({
                "data": [
                    {"id": "claude-mock-1"},
                    {"id": "claude-mock-2"},
                ],
                "has_more": false,
            })
            .to_string(),
        )
        .create_async()
        .await;

    let client = client(Some("sk-ant-x"), Some(&server.url()));
    let models: Vec<ModelInfo> = client.models().await.expect("models lists");
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["claude-mock-1", "claude-mock-2"]
    );
    assert!(models.iter().all(|m| m.owned_by.is_none()));
    _mock.assert_async().await;
}
