// SPDX-License-Identifier: MIT

//! Deterministic integration tests for [`anima_llm::OpenAiCompatibleClient`].
//!
//! Public-API only: construction/config validation plus a local loopback mock
//! HTTP server (mockito) for serialization/streaming edge cases. No real
//! internet calls, no private module access.

use anima_llm::{
    build_client, ChatMessage, ChatProvider, ChatRequest, LlmError, OpenAiCompatibleClient,
    ProviderConfig, ProviderRegistry, Role,
};
use futures_util::StreamExt as _;
use mockito::{Matcher, Server};
use serde_json::json;

fn openai_compatible_def() -> &'static anima_llm::ProviderDef {
    ProviderRegistry::new()
        .get("openai-compatible")
        .expect("registry def openai-compatible")
}

fn config(api_key: Option<&str>, base_url: Option<&str>) -> ProviderConfig {
    ProviderConfig {
        api_key: api_key.map(str::to_owned),
        base_url: base_url.map(str::to_owned),
        model: None,
        extra_json: serde_json::Map::new(),
    }
}

#[test]
fn client_construction_and_defaults() {
    // id matches the def; trailing slashes are stored verbatim in config
    // (normalization is done lazily at request time).
    let client = OpenAiCompatibleClient::new(
        *openai_compatible_def(),
        config(Some("sk-test"), Some("https://example.test/v1///")),
    )
    .expect("valid config");
    assert_eq!(client.id(), "openai-compatible");
    assert_eq!(
        client.config.base_url.as_deref(),
        Some("https://example.test/v1///")
    );
    assert_eq!(client.config.api_key.as_deref(), Some("sk-test"));

    // Keyless local provider falls back to the registry default base URL.
    let lm = ProviderRegistry::new()
        .get("lm-studio")
        .expect("registry def lm-studio");
    let client =
        OpenAiCompatibleClient::new(*lm, config(None, None)).expect("keyless local provider");
    assert_eq!(client.id(), "lm-studio");
    assert_eq!(client.config.api_key, None);

    // A blank key is dropped (not sent) for keyless providers.
    let client = OpenAiCompatibleClient::new(*lm, config(Some("  "), None))
        .expect("blank key ok when not required");
    assert_eq!(client.config.api_key.as_deref(), Some("  "));
}

#[tokio::test]
async fn stored_base_url_slashes_normalize_at_request_time() {
    // The stored config keeps the raw string; routing trims the trailing
    // slashes so the request path never doubles up.
    let mut server = Server::new_async().await;
    let mock = server
        .mock("GET", "/v1/models")
        .match_header("authorization", "Bearer sk-test")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"data":[]}"#)
        .create_async()
        .await;

    let raw = format!("{}/v1///", server.url());
    let client = OpenAiCompatibleClient::new(
        *openai_compatible_def(),
        config(Some("sk-test"), Some(&raw)),
    )
    .expect("valid config");
    assert_eq!(client.config.base_url, Some(raw));

    client.models().await.expect("normalized route must answer");
    mock.assert_async().await;
}

#[tokio::test]
async fn lm_studio_routes_to_its_default_endpoint_without_authorization() {
    let lm = ProviderRegistry::new()
        .get("lm-studio")
        .expect("registry def lm-studio");
    let def = *lm;

    // No config supplies an endpoint, so the registry default is used verbatim
    // and a whitespace-only key is dropped instead of being sent.
    let client =
        OpenAiCompatibleClient::new(def, config(Some("   "), None)).expect("keyless provider");
    assert_eq!(client.id(), "lm-studio");
    assert_eq!(
        client.def.base_url.as_deref(),
        Some("http://localhost:1234/v1"),
        "lm-studio default endpoint is the registry row's"
    );
    // A config with no endpoint at all still validates against that default.
    OpenAiCompatibleClient::new(def, config(None, None)).expect("keyless provider");

    let mut server = Server::new_async().await;
    let mock = server
        .mock("GET", "/v1/models")
        .match_header("authorization", Matcher::Missing)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"data":[]}"#)
        .create_async()
        .await;

    let client = OpenAiCompatibleClient::new(
        def,
        config(Some("   "), Some(&format!("{}/v1", server.url()))),
    )
    .expect("blank key ok when not required");
    client
        .models()
        .await
        .expect("blank key must not block routing");
    mock.assert_async().await;
}

#[test]
fn new_rejects_missing_base_url_and_api_key() {
    let err = match OpenAiCompatibleClient::new(*openai_compatible_def(), config(None, None)) {
        Ok(_) => panic!("missing base_url must fail"),
        Err(e) => e,
    };
    match err {
        LlmError::InvalidConfig(msg) => {
            assert_eq!(msg, "openai-compatible: base_url is required")
        }
        _ => panic!("expected InvalidConfig"),
    }

    let oa = ProviderRegistry::new()
        .get("openai")
        .expect("registry def openai");
    for key in [None, Some(""), Some("   ")] {
        let err = match OpenAiCompatibleClient::new(*oa, config(key, None)) {
            Ok(_) => panic!("missing api_key must fail"),
            Err(e) => e,
        };
        match err {
            LlmError::InvalidConfig(msg) => assert_eq!(msg, "openai: api_key is required"),
            _ => panic!("expected InvalidConfig"),
        }
    }
}

#[tokio::test]
async fn stream_serializes_request_and_emits_deltas() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello\"},\"finish_reason\":null}]}\n",
        "\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\" world\"},\"finish_reason\":null}]}\n",
        "\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n",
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

    let client = OpenAiCompatibleClient::new(
        *openai_compatible_def(),
        config(Some("sk-test"), Some(&format!("{}/v1", server.url()))),
    )
    .expect("valid config");

    let mut stream = client
        .stream(ChatRequest::new(
            "test-model",
            vec![ChatMessage::text(Role::User, "Say hi")],
        ))
        .await
        .expect("stream must open");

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

    assert_eq!(deltas, vec!["Hello", " world"]);
    assert_eq!(finishes, vec!["stop"]);
    mock.assert_async().await;
}

#[tokio::test]
async fn stream_surfaces_reasoning_content_and_terminates_on_done() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"thinking\"},\"finish_reason\":null}]}\n",
        "\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"answer\"},\"finish_reason\":null}]}\n",
        "\n",
        "data: [DONE]\n",
        "\n",
    );
    let _mock = server
        .mock("POST", "/v1/chat/completions")
        .match_header("authorization", "Bearer sk-test")
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body)
        .create_async()
        .await;

    let client = OpenAiCompatibleClient::new(
        *openai_compatible_def(),
        config(Some("sk-test"), Some(&format!("{}/v1", server.url()))),
    )
    .expect("valid config");

    let mut stream = client
        .stream(ChatRequest::new(
            "test-model",
            vec![ChatMessage::text(Role::User, "Say hi")],
        ))
        .await
        .expect("stream must open");

    let mut reasoning = Vec::new();
    let mut deltas = Vec::new();
    while let Some(item) = stream.next().await {
        let chunk = item.expect("stream item must be Ok");
        if !chunk.delta.is_empty() {
            deltas.push(chunk.delta);
        }
        if let Some(r) = chunk.reasoning {
            reasoning.push(r);
        }
    }

    assert_eq!(reasoning, vec!["thinking"]);
    assert_eq!(deltas, vec!["answer"]);
    _mock.assert_async().await;
}

#[tokio::test]
async fn models_parses_data_array() {
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("GET", "/v1/models")
        .match_header("authorization", "Bearer sk-test")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{"object":"list","data":[{"id":"gpt-4o","owned_by":"openai"},{"id":"gpt-4o-mini"}]}"#,
        )
        .create_async()
        .await;

    let client = OpenAiCompatibleClient::new(
        *openai_compatible_def(),
        config(Some("sk-test"), Some(&format!("{}/v1", server.url()))),
    )
    .expect("valid config");

    let models = client.models().await.expect("models must parse");
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "gpt-4o");
    assert_eq!(models[0].owned_by.as_deref(), Some("openai"));
    assert_eq!(models[1].id, "gpt-4o-mini");
    assert_eq!(models[1].owned_by, None);
    _mock.assert_async().await;
}

#[tokio::test]
async fn stream_error_paths_map_to_llm_errors() {
    // Non-JSON models payload -> Decode.
    let mut server = Server::new_async().await;
    let decode_mock = server
        .mock("GET", "/v1/models")
        .match_header("authorization", "Bearer sk-test")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body("not json at all")
        .create_async()
        .await;

    let client = OpenAiCompatibleClient::new(
        *openai_compatible_def(),
        config(Some("sk-test"), Some(&format!("{}/v1", server.url()))),
    )
    .expect("valid config");

    match client.models().await {
        Err(LlmError::Decode(msg)) => assert!(msg.contains("not JSON"), "{msg}"),
        Ok(_) => panic!("expected Decode, got Ok"),
        _ => panic!("expected Decode"),
    }
    decode_mock.assert_async().await;

    // Provider error body -> Provider.
    let provider_mock = server
        .mock("POST", "/v1/chat/completions")
        .match_header("authorization", "Bearer sk-test")
        .with_status(401)
        .with_header("content-type", "application/json")
        .with_body(r#"{"error":{"message":"Invalid API key"}}"#)
        .create_async()
        .await;

    match client
        .stream(ChatRequest::new(
            "test-model",
            vec![ChatMessage::text(Role::User, "hi")],
        ))
        .await
    {
        Err(LlmError::Provider(msg)) => assert!(msg.contains("Invalid API key"), "{msg}"),
        Ok(_) => panic!("expected Provider, got Ok"),
        _ => panic!("expected Provider"),
    }
    provider_mock.assert_async().await;

    // build_client routes OpenAiCompatible through the OpenAI wire client.
    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, config(Some("sk"), Some("https://x.test/v1")))
        .expect("build must succeed");
    assert_eq!(client.id(), def.id);
}
