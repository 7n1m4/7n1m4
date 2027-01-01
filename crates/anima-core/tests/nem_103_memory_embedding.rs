// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the public API of
//! `anima_core::memory::embedding`. Exercises only exported items:
//! `DEFAULT_EMBEDDING_MODEL`, `EmbeddingError`, `Embedder`, and
//! `EmbeddingClient` (`new`, `from_provider_config`, `model`, `embed`).
//! No network is used: the request-capturing tests bind a local mockito
//! loopback server, and the unavailable-endpoint tests use a refused port.

use anima_core::memory::embedding::{
    Embedder, EmbeddingClient, EmbeddingError, DEFAULT_EMBEDDING_MODEL,
};
use anima_llm::ProviderConfig;

/// Local-only embeddings call guarded by a deadline so a hung request fails
/// the test instead of stalling the suite.
async fn embed_local(client: &EmbeddingClient, text: &str) -> Vec<Vec<f32>> {
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        client.embed(&[text.to_owned()]),
    )
    .await
    .expect("local embedding request must finish")
    .unwrap()
}

#[test]
fn default_model_constant_has_documented_value() {
    assert_eq!(DEFAULT_EMBEDDING_MODEL, "text-embedding-3-small");
}

#[tokio::test]
async fn default_model_constant_is_the_model_sent_when_unspecified() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("POST", "/v1/embeddings")
        .match_body(mockito::Matcher::Json(serde_json::json!({
            "model": DEFAULT_EMBEDDING_MODEL,
            "input": ["unspecified model probe"],
        })))
        .expect(1)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"data":[{"index":0,"embedding":[0.5,0.25]}]}"#)
        .create_async()
        .await;
    let client = EmbeddingClient::new(format!("{}/v1", server.url()), None, "");
    assert_eq!(client.model(), DEFAULT_EMBEDDING_MODEL);
    assert_eq!(
        embed_local(&client, "unspecified model probe").await,
        vec![vec![0.5, 0.25]]
    );
    mock.assert_async().await;
}

#[test]
fn embedding_error_display_strings_are_stable() {
    assert_eq!(
        EmbeddingError::Empty.to_string(),
        "empty embeddings response"
    );
    assert_eq!(
        EmbeddingError::InvalidConfig("nope".into()).to_string(),
        "invalid config: nope"
    );
    assert_eq!(
        EmbeddingError::Decode("bad shape".into()).to_string(),
        "decode error: bad shape"
    );
}

#[tokio::test]
async fn new_empty_model_selects_default_and_trims_inputs() {
    let client = EmbeddingClient::new(
        "http://127.0.0.1:9999/v1///".into(),
        None,
        "  custom-model  ",
    );
    assert_eq!(client.model(), "custom-model");

    let client = EmbeddingClient::new("http://127.0.0.1:1".into(), None, "   \t  ");
    assert_eq!(client.model(), DEFAULT_EMBEDDING_MODEL);

    // The trimmed name and the default are what the wire request carries.
    let mut server = mockito::Server::new_async().await;
    let trimmed = server
        .mock("POST", "/v1/embeddings")
        .match_body(mockito::Matcher::Json(serde_json::json!({
            "model": "custom-model",
            "input": ["trimmed probe"],
        })))
        .expect(1)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"data":[{"index":0,"embedding":[0.125,0.25]}]}"#)
        .create_async()
        .await;
    let trimmed_client =
        EmbeddingClient::new(format!("{}/v1///", server.url()), None, "  custom-model  ");
    embed_local(&trimmed_client, "trimmed probe").await;
    trimmed.assert_async().await;

    let blank = server
        .mock("POST", "/v1/embeddings")
        .match_body(mockito::Matcher::Json(serde_json::json!({
            "model": DEFAULT_EMBEDDING_MODEL,
            "input": ["whitespace model probe"],
        })))
        .expect(1)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"data":[{"index":0,"embedding":[0.375,-0.5]}]}"#)
        .create_async()
        .await;
    let blank_client = EmbeddingClient::new(format!("{}/v1", server.url()), None, "   \t  ");
    assert_eq!(blank_client.model(), DEFAULT_EMBEDDING_MODEL);
    embed_local(&blank_client, "whitespace model probe").await;
    blank.assert_async().await;
}

#[test]
fn from_provider_config_rejects_whitespace_base_url_without_env_fallback() {
    let config = ProviderConfig {
        api_key: None,
        base_url: Some("   ".into()),
        model: None,
        extra_json: serde_json::Map::new(),
    };
    match EmbeddingClient::from_provider_config(&config, "m") {
        Err(EmbeddingError::InvalidConfig(msg)) => {
            assert!(msg.contains("base_url is required"), "msg={msg}");
        }
        Err(other) => panic!("expected InvalidConfig, got Err({other})"),
        Ok(_) => panic!("expected InvalidConfig, got Ok"),
    }
}

#[tokio::test]
async fn from_provider_config_accepts_valid_config_and_applies_defaults() {
    let config = ProviderConfig {
        api_key: Some("sk-live".into()),
        base_url: Some("http://127.0.0.1:9999/v1".into()),
        model: None,
        extra_json: serde_json::Map::new(),
    };
    let client = EmbeddingClient::from_provider_config(&config, "").unwrap();
    assert_eq!(client.model(), DEFAULT_EMBEDDING_MODEL);

    // The configured endpoint receives that default model over the wire.
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("POST", "/v1/embeddings")
        .match_header("authorization", "Bearer sk-live")
        .match_body(mockito::Matcher::Json(serde_json::json!({
            "model": DEFAULT_EMBEDDING_MODEL,
            "input": ["provider default probe"],
        })))
        .expect(1)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"data":[{"index":0,"embedding":[0.75,0.625]}]}"#)
        .create_async()
        .await;
    let config = ProviderConfig {
        base_url: Some(format!("{}/v1/", server.url())),
        ..config
    };
    let client = EmbeddingClient::from_provider_config(&config, "").unwrap();
    assert_eq!(
        embed_local(&client, "provider default probe").await,
        vec![vec![0.75, 0.625]]
    );
    mock.assert_async().await;
}

#[tokio::test]
async fn embed_empty_texts_returns_empty_without_network() {
    // A live mock expects zero requests: an empty batch must not POST, and a
    // network attempt against the refused port below would error, not Ok.
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("POST", "/embeddings")
        .expect(0)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"data":[{"index":0,"embedding":[1.0]}]}"#)
        .create_async()
        .await;
    let live = EmbeddingClient::new(server.url(), None, "m");
    let vectors = live.embed(&[]).await.unwrap();
    assert!(vectors.is_empty());
    mock.assert_async().await;

    // Port 1 refuses connections; any network attempt would error, not Ok.
    let client = EmbeddingClient::new("http://127.0.0.1:1".into(), None, "m");
    let vectors = client.embed(&[]).await.unwrap();
    assert!(vectors.is_empty());
}

#[tokio::test]
async fn embed_connection_refused_is_transport_error() {
    let client = EmbeddingClient::new("http://127.0.0.1:1".into(), None, "m");
    let result = client.embed(&["hello".to_string()]).await;
    assert!(matches!(result, Err(EmbeddingError::Transport(_))));
}
