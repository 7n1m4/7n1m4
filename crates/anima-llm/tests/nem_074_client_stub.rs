//! Deterministic integration tests for the stub client surface of
//! `crates/anima-llm/src/client_stub.rs`.
//!
//! Uses only public exports from the `anima_llm` crate root. The stub never
//! fakes a wire protocol: `models()` and `stream()` always return
//! [`LlmError::UnsupportedProvider`] regardless of input, so these tests are
//! fully deterministic and need no network.

use anima_llm::{build_client, ChatProvider, LlmError, ProviderConfig};
use anima_llm::{ChatRequest, CompatFlags, CredentialSchema, LlmProviderKind, ProviderDef};

fn bedrock_def(note: Option<&'static str>) -> ProviderDef {
    ProviderDef {
        id: "aws-bedrock-stub",
        label: "AWS Bedrock stub",
        kind: LlmProviderKind::AwsBedrock,
        base_url: None,
        credential: CredentialSchema { fields: &[] },
        compat: CompatFlags {
            chat: false,
            streaming: false,
            tools: false,
            models_endpoint: false,
            note,
        },
        alias_of: None,
    }
}

fn empty_request() -> ChatRequest {
    ChatRequest::new("model-x", vec![])
}

#[test]
fn stub_id_returns_def_id() {
    let client = anima_llm::UnsupportedChatClient::new(&bedrock_def(Some("SigV4 not wired")));
    assert_eq!(client.id(), "aws-bedrock-stub");
}

#[tokio::test]
async fn stub_models_returns_unsupported_with_note() {
    let client = anima_llm::UnsupportedChatClient::new(&bedrock_def(Some("SigV4 not wired")));
    match client.models().await {
        Err(LlmError::UnsupportedProvider(msg)) => {
            assert_eq!(msg, "aws-bedrock-stub: SigV4 not wired");
        }
        other => panic!("expected UnsupportedProvider, got {other:?}"),
    }
}

#[tokio::test]
async fn stub_stream_returns_unsupported_with_note() {
    let client = anima_llm::UnsupportedChatClient::new(&bedrock_def(Some("SigV4 not wired")));
    match client.stream(empty_request()).await {
        Err(LlmError::UnsupportedProvider(msg)) => {
            assert_eq!(msg, "aws-bedrock-stub: SigV4 not wired");
        }
        Ok(_) => panic!("expected UnsupportedProvider, got Ok stream"),
        Err(other) => panic!("expected UnsupportedProvider, got {other:?}"),
    }
}

#[tokio::test]
async fn stub_falls_back_to_default_reason_when_no_note() {
    let client = anima_llm::UnsupportedChatClient::new(&bedrock_def(None));
    match client.models().await {
        Err(LlmError::UnsupportedProvider(msg)) => {
            assert_eq!(msg, "aws-bedrock-stub: no chat client wired yet");
        }
        other => panic!("expected UnsupportedProvider, got {other:?}"),
    }
}

#[tokio::test]
async fn build_client_routes_chat_false_to_stub() {
    let client = build_client(&bedrock_def(Some("SigV4 not wired")), ProviderConfig::default())
        .expect("build_client must succeed for stubbed rows");
    assert_eq!(client.id(), "aws-bedrock-stub");
    match client.models().await {
        Err(LlmError::UnsupportedProvider(msg)) => {
            assert_eq!(msg, "aws-bedrock-stub: SigV4 not wired");
        }
        other => panic!("expected UnsupportedProvider, got {other:?}"),
    }
    match client.stream(empty_request()).await {
        Err(LlmError::UnsupportedProvider(_)) => {}
        Ok(_) => panic!("expected UnsupportedProvider, got Ok stream"),
        Err(other) => panic!("expected UnsupportedProvider, got {other:?}"),
    }
}

#[tokio::test]
async fn stream_errors_before_touching_prompt_even_when_empty() {
    // Empty prompt (no messages) must still surface UnsupportedProvider; the
    // stub never inspects or forwards the request body.
    let client = anima_llm::UnsupportedChatClient::new(&bedrock_def(Some("on-device engine")));
    let empty = ChatRequest::new("model-x", vec![]);
    match client.stream(empty).await {
        Err(LlmError::UnsupportedProvider(msg)) => {
            assert_eq!(msg, "aws-bedrock-stub: on-device engine");
        }
        Ok(_) => panic!("expected UnsupportedProvider, got Ok stream"),
        Err(other) => panic!("expected UnsupportedProvider, got {other:?}"),
    }
}
