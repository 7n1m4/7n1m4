// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! AIRi LLM provider registry, config, and streaming chat clients.
//!
//! - [`ProviderRegistry`] / [`PROVIDER_DEFS`]: static data-driven registry of the
//!   44 provider ids from `docs/port-manifest/providers.md` plus the port-native
//!   `llama-cpp-local` row (45 total). OpenAI-compatible wiring is driven by
//!   [`ProviderDef`], [`LlmProviderKind`], [`CredentialSchema`], [`CompatFlags`], and
//!   [`ProviderConfig`].
//! - [`ChatProvider`]: the canonical client trait (`id` / `models` / `stream`).
//! - [`ChatClient`]: compat trait exposing `stream_chat` (used by `airi-core`),
//!   blanket-implemented for every [`ChatProvider`] — that blanket impl is what
//!   `airi-core` consumes as `Arc<dyn ChatClient>`.
//! - [`build_client`]: constructs the right client for a [`ProviderDef`].
//!
//! Layering: no toolkit, no `airi-store`, no `airi-core`, no `airi-i18n` — only
//! tokio-compatible async deps and `reqwest`. JSON appears only at the HTTP and
//! config boundaries; public APIs use typed structs.
//!
//! Streaming wire strategy is hand-rolled `reqwest` + an incremental SSE parser
//! for all providers. `data: [DONE]` terminates OpenAI streams; Anthropic
//! `message_stop` and Gemini end-of-body terminate theirs.
//!
//! Client-module map:
//! - `sse`: incremental `text/event-stream` parser (partial lines, `\r\n`).
//! - `client_openai`: OpenAI-compatible wire.
//!   Hand-rolled reqwest + SSE; also serves Ollama / LM Studio / Pollinations.
//! - `client_anthropic`: native Anthropic Messages API wire.
//! - `client_gemini`: native Google Gemini wire.
//! - `client_stub`: [`UnsupportedChatClient`] for not-yet-wired kinds.
//!
//! Implemented vs stub status:
//! - Live: `OpenAiCompatible`, `LocalServer` (ollama, lm-studio), `Anthropic`,
//!   `GoogleGemini` — each with a real wire client and tests.
//! - Stubbed via [`UnsupportedChatClient`] (`LlmError::UnsupportedProvider` from
//!   `models()` / `stream()`, never a faked wire): `AwsBedrock` (SigV4), the
//!   on-device `laya-local` / `openjev-local` engines, and `typesafe-ai` (a
//!   System-1 decision engine, not a chat provider).
//!
//! Stub convention (single, crate-wide): every not-yet-wired row builds an
//! [`UnsupportedChatClient`] through [`build_client`] and fails at call time
//! with [`LlmError::UnsupportedProvider`]. No error is raised at build time
//! and no wire is faked. (`anima-speech` follows the same rule at its
//! `build_tts_client` boundary: catalog rows with no port return
//! `SpeechError::UnsupportedProvider` instead of a client.)
//!
//! ## Auth / key handling
//!
//! API keys are sent in HTTP headers only — never in URLs. Provider error
//! payloads surface as [`LlmError::Provider`] with the response body truncated
//! to 512 chars.
//!
//! ## Registry caveats
//!
//! - Azure uses a deployment-scoped base URL plus `?api-version=` passthrough not
//!   implemented; front with a proxy or use `openai-compatible`.
//! - BytePlus / Volcengine Ark are OpenAI-wire compatible; the manifest's
//!   `OpenAI-compatible: no` reflects custom validators, not the protocol.
//! - MiniMax defaults to the international endpoint; CN is an override
//!   (`https://api.minimaxi.com/v1`).
//! - Alibaba Cloud has no default `base_url` — endpoints are workspace-scoped.
//! - Cloudflare Workers AI is account-scoped via its base URL
//!   (`https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/v1`).
//! - Pollinations is keyless by default.
//! - `azure-ai-foundry`, `byteplus-coding-plan`, `volcengine-coding-plan` are
//!   catalog aliases ([`ProviderDef::alias_of`]) of `azure-openai` / `byteplus`:
//!   same wire and credential schema, kept as rows for stored configs.
//! - Vision support is not represented in [`CompatFlags`] (per-model property,
//!   not per-provider).
//!
//! # Testing
//!
//! Run `cargo test -p anima-llm --all-targets`. `tests/mock_provider.rs` spins
//! up a mockito server asserting streamed deltas, finish reasons, `[DONE]`
//! termination, and model-list parsing across the three wires.

use std::pin::Pin;
use std::sync::Arc;

use futures_util::Stream;
use thiserror::Error;

mod client_anthropic;
mod client_gemini;
mod client_openai;
mod client_stub;
mod common;
mod registry;
mod sse;
mod stream;
mod types;

pub use client_anthropic::AnthropicClient;
pub use client_gemini::GoogleGeminiClient;
pub use client_openai::OpenAiCompatibleClient;
pub use client_stub::UnsupportedChatClient;
pub use registry::{
    CompatFlags, CredentialField, CredentialSchema, LlmProviderKind, ProviderConfig, ProviderDef,
    ProviderRegistry, PROVIDER_DEFS,
};
pub use sse::{SseFrame, SseItem, SseParser};
pub use types::{
    ChatChunk, ChatMessage, ChatRequest, ContentPart, ImagePart, ModelInfo, Role, ToolCall,
    ToolSpec,
};

/// Alias mapping the plan's `ProviderError` name onto [`LlmError`].
pub type ProviderError = LlmError;

/// Chat stream type: a boxed stream of typed chunks.
pub type ChatStream = Pin<Box<dyn Stream<Item = Result<ChatChunk, LlmError>> + Send>>;

/// LLM error.
#[derive(Debug, Error)]
pub enum LlmError {
    /// I/O or transport failure.
    #[error("transport error: {0}")]
    Transport(#[from] reqwest::Error),
    /// Invalid provider config.
    #[error("invalid config: {0}")]
    InvalidConfig(String),
    /// Unsupported provider (stubbed or not wired yet).
    #[error("unsupported provider: {0}")]
    UnsupportedProvider(String),
    /// Provider returned error payload.
    #[error("provider error: {0}")]
    Provider(String),
    /// Streaming decode error.
    #[error("decode error: {0}")]
    Decode(String),
}

/// Canonical streaming chat provider trait.
#[async_trait::async_trait]
pub trait ChatProvider: Send + Sync {
    /// Provider id from the registry.
    fn id(&self) -> &str;

    /// List models offered by the provider.
    async fn models(&self) -> Result<Vec<ModelInfo>, ProviderError>;

    /// Open a streaming chat completion.
    async fn stream(&self, req: ChatRequest) -> Result<ChatStream, ProviderError>;
}

/// Compat trait with the P0 `stream_chat` method name (used by `airi-core`).
///
/// Supertrait of [`ChatProvider`], so `Arc<dyn ChatClient>` also exposes
/// `id` / `models` / `stream`. Blanket-implemented for every [`ChatProvider`];
/// new code should use [`ChatProvider`] directly.
#[async_trait::async_trait]
pub trait ChatClient: ChatProvider {
    /// Stream a chat completion.
    async fn stream_chat(&self, req: ChatRequest) -> Result<ChatStream, LlmError> {
        self.stream(req).await
    }
}

#[async_trait::async_trait]
impl<T: ChatProvider> ChatClient for T {}

/// Build a provider client from a registry def and stored config.
///
/// Routing:
/// - `compat.chat == false` (Bedrock, on-device engines, TypeSafe) →
///   [`UnsupportedChatClient`] stub that reports
///   [`LlmError::UnsupportedProvider`] from `models()`/`stream()`.
/// - [`LlmProviderKind::OpenAiCompatible`] / [`LlmProviderKind::LocalServer`] →
///   [`OpenAiCompatibleClient`].
/// - [`LlmProviderKind::Anthropic`] → [`AnthropicClient`].
/// - [`LlmProviderKind::GoogleGemini`] → [`GoogleGeminiClient`].
/// - [`LlmProviderKind::AwsBedrock`] → [`UnsupportedChatClient`] (SigV4 not wired yet).
///
/// Fails with [`LlmError::InvalidConfig`] when required config is missing
/// (e.g. `api_key` for hosted providers, `base_url` for `openai-compatible`).
pub fn build_client(
    def: &ProviderDef,
    config: ProviderConfig,
) -> Result<Arc<dyn ChatClient>, LlmError> {
    // Native in-process row: intercepted by id in airi-core before this
    // fallback (anima-local-llm::LlamaChatProvider); never build an HTTP
    // client for it here. CompatFlags.chat is also false for this row.
    if def.id == "llama-cpp-local" || !def.compat.chat {
        return Ok(Arc::new(UnsupportedChatClient::new(def)));
    }
    match def.kind {
        LlmProviderKind::OpenAiCompatible | LlmProviderKind::LocalServer => {
            Ok(Arc::new(OpenAiCompatibleClient::new(*def, config)?))
        }
        LlmProviderKind::Anthropic => Ok(Arc::new(AnthropicClient::new(*def, config)?)),
        LlmProviderKind::GoogleGemini => Ok(Arc::new(GoogleGeminiClient::new(*def, config)?)),
        LlmProviderKind::AwsBedrock => Ok(Arc::new(UnsupportedChatClient::new(def))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_has_exactly_45_unique_providers() {
        let reg = ProviderRegistry::new();
        assert_eq!(reg.len(), 45);
        assert_eq!(reg.all().len(), 45);
        let mut ids: Vec<&str> = reg.ids().collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 45);
    }

    #[test]
    fn registry_manifest_ids_present() {
        let reg = ProviderRegistry::new();
        for id in [
            "302-ai",
            "aihubmix",
            "alibaba-cloud",
            "amazon-bedrock",
            "anthropic",
            "atlascloud",
            "azure-ai-foundry",
            "azure-openai",
            "byteplus",
            "byteplus-coding-plan",
            "cerebras-ai",
            "cloudflare-workers-ai",
            "comet-api",
            "deepseek",
            "featherless-ai",
            "fireworks-ai",
            "google-generative-ai",
            "groq",
            "kilo",
            "laya-local",
            "lm-studio",
            "mimo",
            "minimax",
            "mistral-ai",
            "modelscope",
            "moonshot-ai",
            "n1n",
            "novita-ai",
            "nvidia",
            "ollama",
            "openai",
            "openai-compatible",
            "opencode-go",
            "openjev-local",
            "openpaths",
            "openrouter-ai",
            "opper",
            "perplexity-ai",
            "pollinations",
            "together-ai",
            "typesafe-ai",
            "volcengine-coding-plan",
            "xai",
            "zai",
        ] {
            assert!(reg.get(id).is_some(), "missing provider id: {id}");
        }
    }

    #[test]
    fn every_chat_provider_with_default_base_url_builds() {
        let reg = ProviderRegistry::new();
        for def in reg.all() {
            if !def.compat.chat || def.base_url.is_none() {
                continue;
            }
            let cfg = ProviderConfig {
                api_key: Some("sk-test".into()),
                base_url: None,
                model: Some("test-model".into()),
                extra_json: serde_json::Map::new(),
            };
            let client = build_client(def, cfg);
            assert!(
                client.is_ok(),
                "build_client failed for {}: {:?}",
                def.id,
                client.err()
            );
        }
    }

    #[test]
    fn unknown_provider_with_explicit_configuration_builds() {
        let base = *ProviderRegistry::new().get("openai-compatible").unwrap();
        let def = ProviderDef {
            id: "unknown-custom-provider",
            base_url: None,
            ..base
        };
        assert!(ProviderRegistry::new().get(def.id).is_none());
        let client = build_client(
            &def,
            ProviderConfig {
                api_key: Some("sk-explicit".into()),
                base_url: Some("https://example.invalid/v1".into()),
                model: Some("explicit-model".into()),
                extra_json: serde_json::Map::new(),
            },
        )
        .unwrap();
        assert_eq!(client.id(), "unknown-custom-provider");
    }

    #[test]
    fn build_openai_compatible_client() {
        let reg = ProviderRegistry::new();
        let def = reg.get("openai-compatible").unwrap();
        let client = build_client(
            def,
            ProviderConfig {
                api_key: Some("sk-test".into()),
                base_url: Some("http://127.0.0.1:1234/v1".into()),
                model: Some("local-model".into()),
                extra_json: serde_json::Map::new(),
            },
        )
        .unwrap();
        assert_eq!(client.id(), "openai-compatible");
    }

    #[test]
    fn missing_api_key_is_invalid_config() {
        let reg = ProviderRegistry::new();
        let def = reg.get("openai").unwrap();
        let err = match build_client(def, ProviderConfig::default()) {
            Ok(_) => panic!("expected InvalidConfig for missing api_key"),
            Err(e) => e,
        };
        assert!(matches!(err, LlmError::InvalidConfig(_)));
    }

    #[test]
    fn non_chat_providers_build_a_stub() {
        let reg = ProviderRegistry::new();
        for id in [
            "amazon-bedrock",
            "laya-local",
            "openjev-local",
            "typesafe-ai",
        ] {
            let def = reg.get(id).unwrap();
            // Stub builds fine; failures surface at call time.
            let client = build_client(def, ProviderConfig::default()).unwrap();
            assert_eq!(client.id(), id);
        }
    }

    #[tokio::test]
    async fn constructed_stub_completes_prompt() {
        let reg = ProviderRegistry::new();
        let def = reg.get("amazon-bedrock").unwrap();
        let client = build_client(def, ProviderConfig::default()).unwrap();
        let req = ChatRequest::new("test-model", vec![ChatMessage::text(Role::User, "hello")]);
        let err = match client.stream(req).await {
            Ok(_) => panic!("stub stream must not complete"),
            Err(e) => e,
        };
        match err {
            LlmError::UnsupportedProvider(msg) => {
                assert!(msg.starts_with("amazon-bedrock: "), "stub reason: {msg}");
            }
            other => panic!("expected UnsupportedProvider, got {other:?}"),
        }
    }

    #[test]
    fn compat_chat_client_trait_object() {
        // airi-core consumes Arc<dyn ChatClient>; ensure the blanket impl works.
        let reg = ProviderRegistry::new();
        let def = reg.get("ollama").unwrap();
        let compat: Arc<dyn ChatClient> =
            Arc::new(OpenAiCompatibleClient::new(*def, ProviderConfig::default()).unwrap());
        let _ = compat;
    }
}

#[cfg(test)]
mod tdd_w021_tests {
    use super::*;

    fn cfg(api_key: Option<&str>, base_url: Option<&str>) -> ProviderConfig {
        ProviderConfig {
            api_key: api_key.map(str::to_owned),
            base_url: base_url.map(str::to_owned),
            model: Some("test-model".into()),
            extra_json: serde_json::Map::new(),
        }
    }

    fn def(id: &str) -> ProviderDef {
        *ProviderRegistry::new().get(id).unwrap()
    }

    struct EmptyProvider;

    #[async_trait::async_trait]
    impl ChatProvider for EmptyProvider {
        fn id(&self) -> &str {
            "empty-fake"
        }
        async fn models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(vec![ModelInfo {
                id: "only-model".into(),
                owned_by: Some("fake".into()),
            }])
        }
        async fn stream(&self, _req: ChatRequest) -> Result<ChatStream, ProviderError> {
            Ok(Box::pin(futures_util::stream::empty()))
        }
    }

    #[test]
    fn build_client_dispatches_anthropic_and_gemini() {
        for id in ["anthropic", "google-generative-ai"] {
            let client = build_client(&def(id), cfg(Some("sk-test"), None)).unwrap();
            assert_eq!(client.id(), id);
            // Blanket ChatClient impl is usable through the trait object.
            let dyn_client: &dyn ChatClient = &*client;
            assert_eq!(dyn_client.id(), id);
        }
    }

    #[test]
    fn build_client_missing_api_key_names_provider() {
        for (id, key_part) in [
            ("anthropic", "anthropic: api_key is required"),
            ("google-generative-ai", "google-generative-ai: api_key is required"),
            ("openai", "openai: api_key is required"),
        ] {
            let err = match build_client(&def(id), ProviderConfig::default()) {
                Ok(_) => panic!("{id}: expected InvalidConfig"),
                Err(e) => e,
            };
            assert!(
                matches!(&err, LlmError::InvalidConfig(msg) if msg == key_part),
                "{id}: {err:?}"
            );
        }
    }

    #[test]
    fn build_client_blank_api_key_counts_as_missing() {
        let err = match build_client(&def("openai"), cfg(Some("   "), None)) {
            Ok(_) => panic!("expected InvalidConfig"),
            Err(e) => e,
        };
        assert!(matches!(&err, LlmError::InvalidConfig(m) if m == "openai: api_key is required"));
    }

    #[test]
    fn build_client_openai_compatible_without_base_url_is_invalid_config() {
        let d = def("openai-compatible");
        assert_eq!(d.base_url, None);
        let err = match build_client(&d, cfg(Some("sk-test"), None)) {
            Ok(_) => panic!("expected InvalidConfig"),
            Err(e) => e,
        };
        assert!(matches!(&err, LlmError::InvalidConfig(m) if m == "openai-compatible: base_url is required"));
    }

    #[test]
    fn llama_cpp_local_builds_stub_even_with_config() {
        let client = build_client(&def("llama-cpp-local"), cfg(Some("sk-test"), None)).unwrap();
        assert_eq!(client.id(), "llama-cpp-local");
    }

    #[tokio::test]
    async fn default_stream_chat_delegates_to_stream() {
        // Error path: stub via build_client surfaces UnsupportedProvider through stream_chat.
        let stub = build_client(&def("typesafe-ai"), ProviderConfig::default()).unwrap();
        let req = ChatRequest::new("test-model", vec![ChatMessage::text(Role::User, "hi")]);
        let err = match stub.stream_chat(req).await {
            Ok(_) => panic!("expected UnsupportedProvider"),
            Err(e) => e,
        };
        assert!(matches!(err, LlmError::UnsupportedProvider(_)), "{err:?}");

        // Success path: a ChatProvider gets stream_chat for free via the blanket impl.
        let fake = EmptyProvider;
        assert_eq!(fake.id(), "empty-fake");
        assert_eq!(fake.models().await.unwrap()[0].id, "only-model");
        let req = ChatRequest::new("only-model", vec![ChatMessage::text(Role::User, "hi")]);
        let stream = fake.stream_chat(req).await.unwrap();
        assert_eq!(futures_util::StreamExt::count(stream).await, 0);
    }

    #[test]
    fn llm_error_display_and_provider_error_alias() {
        assert_eq!(LlmError::InvalidConfig("bad".into()).to_string(), "invalid config: bad");
        assert_eq!(
            LlmError::UnsupportedProvider("nope".into()).to_string(),
            "unsupported provider: nope"
        );
        assert_eq!(LlmError::Provider("boom".into()).to_string(), "provider error: boom");
        assert_eq!(LlmError::Decode("junk".into()).to_string(), "decode error: junk");
        // ProviderError is the same type, so conversion is identity.
        let err: ProviderError = LlmError::Provider("boom".into());
        assert!(matches!(err, LlmError::Provider(_)));
    }
}
