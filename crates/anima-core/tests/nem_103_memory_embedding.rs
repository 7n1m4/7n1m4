// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the public API of
//! `anima_core::memory::embedding`. Exercises only exported items:
//! `DEFAULT_EMBEDDING_MODEL`, `EmbeddingError`, `Embedder`, and
//! `EmbeddingClient` (`new`, `from_provider_config`, `model`, `embed`).
//! No network is used; empty-text and connection-refused paths stay local.

use anima_core::memory::embedding::{
    DEFAULT_EMBEDDING_MODEL, Embedder, EmbeddingClient, EmbeddingError,
};
use anima_llm::ProviderConfig;

#[test]
fn default_model_constant_has_documented_value() {
    assert_eq!(DEFAULT_EMBEDDING_MODEL, "text-embedding-3-small");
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

#[test]
fn new_empty_model_selects_default_and_trims_inputs() {
    let client = EmbeddingClient::new("http://127.0.0.1:9999/v1///".into(), None, "  custom-model  ");
    assert_eq!(client.model(), "custom-model");

    let client = EmbeddingClient::new("http://127.0.0.1:1".into(), None, "   \t  ");
    assert_eq!(client.model(), DEFAULT_EMBEDDING_MODEL);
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

#[test]
fn from_provider_config_accepts_valid_config_and_applies_defaults() {
    let config = ProviderConfig {
        api_key: Some("sk-live".into()),
        base_url: Some("http://127.0.0.1:9999/v1".into()),
        model: None,
        extra_json: serde_json::Map::new(),
    };
    let client = EmbeddingClient::from_provider_config(&config, "").unwrap();
    assert_eq!(client.model(), DEFAULT_EMBEDDING_MODEL);
}

#[tokio::test]
async fn embed_empty_texts_returns_empty_without_network() {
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
