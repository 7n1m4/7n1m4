// SPDX-License-Identifier: MIT

//! Non-HTTP boundary for on-device engines.
//!
//! `build_client` succeeds so the UI can render the
//! row with its declared credential schema; `models()` and `stream()` return
//! [`LlmError::UnsupportedProvider`] describing exactly what is missing.
//! Nothing here fakes a wire protocol.

use async_trait::async_trait;

use crate::registry::ProviderDef;
use crate::types::{ChatRequest, ModelInfo};
use crate::{ChatProvider, ChatStream, LlmError};

/// Placeholder provider that always reports itself unsupported.
///
/// `build_client` returns this (rather than failing) so a UI can still render
/// the registry row and its credential schema; the gap surfaces at call time as
/// [`LlmError::UnsupportedProvider`] carrying the row's `compat.note`.
pub struct UnsupportedChatClient {
    id: String,
    reason: String,
}

impl UnsupportedChatClient {
    /// Create the stub from a registry row; the reason comes from `compat.note`.
    pub fn new(def: &ProviderDef) -> Self {
        Self {
            id: def.id.to_owned(),
            reason: def
                .compat
                .note
                .map(str::to_owned)
                .unwrap_or_else(|| "no chat client wired yet".to_owned()),
        }
    }
}

#[async_trait]
impl ChatProvider for UnsupportedChatClient {
    fn id(&self) -> &str {
        &self.id
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Err(LlmError::UnsupportedProvider(format!(
            "{}: {}",
            self.id, self.reason
        )))
    }

    async fn stream(&self, _req: ChatRequest) -> Result<ChatStream, LlmError> {
        Err(LlmError::UnsupportedProvider(format!(
            "{}: {}",
            self.id, self.reason
        )))
    }
}

#[cfg(test)]
mod tdd_w030_tests {
    use super::*;
    use crate::ProviderRegistry;

    fn def_with_note(note: Option<&'static str>) -> ProviderDef {
        let mut def = *ProviderRegistry::new().get("laya-local").unwrap();
        def.compat.note = note;
        def
    }

    #[tokio::test]
    async fn id_returns_def_id() {
        let client = UnsupportedChatClient::new(&def_with_note(Some("on-device engine")));
        assert_eq!(client.id(), "laya-local");
        // Both operations fail explicitly, naming the row and its declared gap.
        for outcome in [
            client.models().await.err(),
            client
                .stream(ChatRequest::new("model-x", vec![]))
                .await
                .err(),
        ] {
            match outcome {
                Some(LlmError::UnsupportedProvider(msg)) => {
                    assert_eq!(msg, "laya-local: on-device engine")
                }
                other => panic!("expected UnsupportedProvider, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn models_returns_unsupported_with_note() {
        let client = UnsupportedChatClient::new(&def_with_note(Some("on-device engine")));
        match client.models().await {
            Err(LlmError::UnsupportedProvider(msg)) => {
                assert_eq!(msg, "laya-local: on-device engine");
            }
            _ => panic!("expected UnsupportedProvider"),
        }
    }

    #[tokio::test]
    async fn stream_returns_unsupported_with_note() {
        let client = UnsupportedChatClient::new(&def_with_note(Some("on-device engine")));
        match client.stream(ChatRequest::new("model-x", vec![])).await {
            Err(LlmError::UnsupportedProvider(msg)) => {
                assert_eq!(msg, "laya-local: on-device engine");
            }
            _ => panic!("expected UnsupportedProvider"),
        }
    }

    #[tokio::test]
    async fn models_falls_back_when_no_note() {
        let client = UnsupportedChatClient::new(&def_with_note(None));
        match client.models().await {
            Err(LlmError::UnsupportedProvider(msg)) => {
                assert_eq!(msg, "laya-local: no chat client wired yet");
            }
            _ => panic!("expected UnsupportedProvider"),
        }
    }

    #[tokio::test]
    async fn stream_falls_back_when_no_note() {
        let client = UnsupportedChatClient::new(&def_with_note(None));
        match client.stream(ChatRequest::new("model-x", vec![])).await {
            Err(LlmError::UnsupportedProvider(msg)) => {
                assert_eq!(msg, "laya-local: no chat client wired yet");
            }
            _ => panic!("expected UnsupportedProvider"),
        }
    }
}
