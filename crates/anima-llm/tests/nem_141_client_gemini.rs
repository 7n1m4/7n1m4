// SPDX-License-Identifier: MIT

//! Deterministic edge-case integration tests for [`crate::client_gemini`].
//!
//! No live internet: everything is exercised either against pure registry
//! metadata or an in-process [`mockito`] server. Tests cover client
//! construction (missing / blank key rejection), provider ID / compat
//! metadata, base URL defaulting and override, model-list `models/` prefix
//! stripping, streaming deltas + finish reason, provider-error mapping, and
//! function-call parts.

use anima_llm::{
    build_client, ChatMessage, ChatProvider, ChatRequest, GoogleGeminiClient, LlmError,
    LlmProviderKind, ProviderConfig, ProviderRegistry, Role,
};
use futures_util::StreamExt as _;
use mockito::{Matcher, Server};
use serde_json::json;

fn cfg(api_key: Option<&str>, base_url: Option<&str>) -> ProviderConfig {
    ProviderConfig {
        api_key: api_key.map(str::to_owned),
        base_url: base_url.map(str::to_owned),
        model: None,
        extra_json: Default::default(),
    }
}

fn client(api_key: Option<&str>, base_url: Option<&str>) -> GoogleGeminiClient {
    let def = *ProviderRegistry::new()
        .get("google-generative-ai")
        .expect("gemini def registered");
    GoogleGeminiClient::new(def, cfg(api_key, base_url)).expect("valid gemini client")
}

fn simple_request() -> ChatRequest {
    ChatRequest::new(
        "test-model",
        vec![ChatMessage::text(Role::User, "Say hi")],
    )
}

#[test]
fn construction_accepts_key_and_rejects_missing_and_blank() {
    // A non-empty key builds successfully.
    let c = client(Some("k"), None);
    assert_eq!(c.id(), "google-generative-ai");
    // Missing key fails construction.
    let def = *ProviderRegistry::new()
        .get("google-generative-ai")
        .expect("gemini def registered");
    let err = match GoogleGeminiClient::new(def, cfg(None, None)) {
        Ok(_) => panic!("missing key must error"),
        Err(e) => e,
    };
    assert!(
        matches!(&err, LlmError::InvalidConfig(m) if m.contains("api_key is required")),
        "{err:?}",
    );
    // Blank key fails construction.
    let def = *ProviderRegistry::new()
        .get("google-generative-ai")
        .expect("gemini def registered");
    let err = match GoogleGeminiClient::new(def, cfg(Some("   "), None)) {
        Ok(_) => panic!("blank key must error"),
        Err(e) => e,
    };
    assert!(
        matches!(&err, LlmError::InvalidConfig(m) if m.contains("api_key is required")),
        "{err:?}",
    );
}

#[test]
fn provider_id_and_compat_metadata() {
    let def = *ProviderRegistry::new()
        .get("google-generative-ai")
        .expect("gemini def registered");
    assert_eq!(def.id, "google-generative-ai");
    assert_eq!(def.label, "Google Gemini");
    assert_eq!(def.kind, LlmProviderKind::GoogleGemini);
    // Wired for chat + streaming + model listing.
    assert!(def.compat.chat);
    assert!(def.compat.streaming);
    assert!(def.compat.tools);
    assert!(def.compat.models_endpoint);
    assert_eq!(def.compat.note, None);
    assert_eq!(def.base_url, Some("https://generativelanguage.googleapis.com/v1beta"));

    // build_client routes GoogleGemini to GoogleGeminiClient.
    let client = build_client(
        &def,
        cfg(Some("k"), Some("https://example.test/v1beta")),
    )
    .unwrap();
    assert_eq!(client.id(), "google-generative-ai");
}

#[tokio::test]
async fn models_strips_models_prefix_and_uses_config_base_url() {
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("GET", "/v1beta/models")
        .match_header("x-goog-api-key", "sk-test")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "models": [
                    {"name": "models/gemini-mock-1"},
                    {"name": "gemini-mock-2"},
                    {"name": "models/"},
                ]
            })
            .to_string(),
        )
        .create_async()
        .await;

    let def = *ProviderRegistry::new()
        .get("google-generative-ai")
        .expect("gemini def registered");
    let client = build_client(
        &def,
        cfg(Some("sk-test"), Some(&format!("{}/v1beta", server.url()))),
    )
    .unwrap();

    let models = client.models().await.expect("models list");
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["gemini-mock-1", "gemini-mock-2", ""]);
}

#[tokio::test]
async fn stream_emits_deltas_and_finish_reason() {
    let mut server = Server::new_async().await;
    let sse_body = concat!(
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Hello\"}]}}]}\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\" from gemini\"}]}}]}\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"\"}]},\"finishReason\":\"STOP\"}]}\n\n",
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

    let def = *ProviderRegistry::new()
        .get("google-generative-ai")
        .expect("gemini def registered");
    let client = build_client(
        &def,
        cfg(Some("sk-test"), Some(&format!("{}/v1beta", server.url()))),
    )
    .unwrap();

    let mut stream = client
        .stream(simple_request())
        .await
        .expect("stream opens");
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
    assert_eq!(deltas, vec!["Hello", " from gemini"]);
    assert_eq!(finishes, vec!["STOP"]);
    mock.assert_async().await;
}

#[tokio::test]
async fn stream_non_success_maps_to_provider_error() {
    let mut server = Server::new_async().await;
    let _mock = server
        .mock(
            "POST",
            "/v1beta/models/test-model:streamGenerateContent?alt=sse",
        )
        .with_status(400)
        .with_header("content-type", "application/json")
        .with_body(r#"{"error":{"message":"API key invalid"}} "#)
        .create_async()
        .await;

    let def = *ProviderRegistry::new()
        .get("google-generative-ai")
        .expect("gemini def registered");
    let client = build_client(
        &def,
        cfg(Some("sk-test"), Some(&format!("{}/v1beta", server.url()))),
    )
    .unwrap();

    let err = match client.stream(simple_request()).await {
        Ok(_) => panic!("expected provider error"),
        Err(e) => e,
    };
    match err {
        LlmError::Provider(msg) => assert!(msg.contains("API key invalid"), "unexpected: {msg}"),
        other => panic!("expected Provider error, got {other:?}"),
    }
}

#[tokio::test]
async fn stream_function_call_parts_surface() {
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

    let def = *ProviderRegistry::new()
        .get("google-generative-ai")
        .expect("gemini def registered");
    let client = build_client(
        &def,
        cfg(Some("sk-test"), Some(&format!("{}/v1beta", server.url()))),
    )
    .unwrap();

    let mut stream = client.stream(simple_request()).await.unwrap();
    let mut calls = Vec::new();
    while let Some(item) = stream.next().await {
        calls.extend(item.unwrap().tool_calls);
    }
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].id, None);
    assert_eq!(calls[0].name, "get_time");
    assert_eq!(calls[0].arguments, "{\"tz\":\"UTC\"}");
}
