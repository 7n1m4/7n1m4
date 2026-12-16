//! Deterministic edge-case tests for the local LLM provider's public tool
//! API. Exercises `LlamaChatProvider`, `LocalLlmConfig`, and tool schema
//! validation through `ChatProvider::stream`.

use anima_local_llm::{LocalLlmConfig, LlamaChatProvider};
use anima_llm::{ChatMessage, ChatProvider, ChatRequest, LlmError, Role, ToolSpec};

#[tokio::test]
async fn test_provider_new_preserves_config() {
    let config = LocalLlmConfig::new("/tmp/test.gguf");
    let provider = LlamaChatProvider::new(config.clone());
    assert_eq!(provider.config(), &config);
}

#[tokio::test]
async fn test_provider_model_stem_extracts_file_stem() {
    let provider = LlamaChatProvider::new(LocalLlmConfig::new("/tmp/models/my-model.gguf"));
    assert_eq!(provider.model_stem(), "my-model");
}

#[tokio::test]
async fn test_stream_rejects_invalid_tool_schema() {
    let provider = LlamaChatProvider::new(LocalLlmConfig::new("/tmp/any.gguf"));
    let mut req = ChatRequest::new("test", vec![ChatMessage::text(Role::User, "hi")]);
    req.tools = vec![ToolSpec::new("broken::tool", "Bad schema", "{not-json")];
    match provider.stream(req).await {
        Err(LlmError::InvalidConfig(msg)) => {
            assert!(msg.contains("broken::tool"), "got: {msg}");
            assert!(msg.contains("parameters_schema"), "got: {msg}");
        }
        Err(other) => panic!("expected InvalidConfig, got {other:?}"),
        Ok(_stream) => panic!("expected Err for invalid tool schema, got Ok"),
    }
}

#[tokio::test]
async fn test_stream_valid_tools_passes_schema_validation() {
    let provider = LlamaChatProvider::new(LocalLlmConfig::new("/tmp/nonexistent.gguf"));
    let mut req = ChatRequest::new("test", vec![ChatMessage::text(Role::User, "hi")]);
    req.tools = vec![ToolSpec::new(
        "weather::lookup",
        "Look up weather",
        r#"{"type":"object","properties":{"city":{"type":"string"}},"required":["city"]}"#,
    )];
    match provider.stream(req).await {
        Err(LlmError::InvalidConfig(msg)) => {
            assert!(
                msg.contains("model file not found"),
                "expected model-not-found, got: {msg}"
            );
        }
        Err(other) => panic!("expected InvalidConfig for missing model, got {other:?}"),
        Ok(_stream) => panic!("expected Err for missing model, got Ok"),
    }
}

#[tokio::test]
async fn test_stream_rejects_empty_model_path() {
    let provider = LlamaChatProvider::new(LocalLlmConfig::new(""));
    let req = ChatRequest::new("test", vec![ChatMessage::text(Role::User, "hi")]);
    match provider.stream(req).await {
        Err(LlmError::InvalidConfig(msg)) => {
            assert!(msg.contains("model path is empty"), "got: {msg}");
        }
        Err(other) => panic!("expected InvalidConfig, got {other:?}"),
        Ok(_stream) => panic!("expected Err for empty model path, got Ok"),
    }
}

#[tokio::test]
async fn test_local_config_defaults_match_specified_values() {
    let config = LocalLlmConfig::new("/tmp/test.gguf");
    assert_eq!(config.context_size, 2048);
    assert_eq!(config.temperature, 0.8);
    assert_eq!(config.max_tokens, 512);
    assert_eq!(config.gpu_layers, 0);
    assert_eq!(config.seed, 0x5EED_5EED);
}
