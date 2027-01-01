// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! OpenAI-compatible and local chat provider registry, config, and streaming clients.
//!
//! - [`ProviderRegistry`] / [`PROVIDER_DEFS`]: static registry of compatible
//!   endpoints and local engines. OpenAI-compatible wiring is driven by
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
//! Hosted and local HTTP servers share the OpenAI-compatible wire:
//! `reqwest` + an incremental SSE parser, terminated by `data: [DONE]`.
//! `openai-compatible` requires an explicit base URL; the requested model ID is
//! passed through unchanged and never selects a different endpoint or protocol.
//!
//! On-device engines (`laya-local`, `openjev-local`, `llama-cpp-local`) are not
//! HTTP endpoints. [`build_client`] returns an [`UnsupportedChatClient`] for
//! these rows: `models()` and `stream()` return [`LlmError::UnsupportedProvider`].
//! The native llama.cpp client is constructed separately by `anima-core`.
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
//! termination, and model-list parsing on the OpenAI-compatible wire.

use std::pin::Pin;
use std::sync::Arc;

use futures_util::Stream;
use thiserror::Error;

mod client_openai;
mod client_stub;
mod common;
mod registry;
mod sse;
mod stream;
mod types;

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
/// - `compat.chat == false` (on-device engines) →
///   [`UnsupportedChatClient`] stub that reports
///   [`LlmError::UnsupportedProvider`] from `models()`/`stream()`.
/// - [`LlmProviderKind::OpenAiCompatible`] / [`LlmProviderKind::LocalServer`] →
///   [`OpenAiCompatibleClient`].
///
/// Fails with [`LlmError::InvalidConfig`] when required config is missing
/// (e.g. `api_key` for hosted providers, `base_url` for `openai-compatible`).
pub fn build_client(
    def: &ProviderDef,
    config: ProviderConfig,
) -> Result<Arc<dyn ChatClient>, LlmError> {
    // anima-core handles llama.cpp in-process; never route it to HTTP.
    if def.id == "llama-cpp-local" || !def.compat.chat {
        return Ok(Arc::new(UnsupportedChatClient::new(def)));
    }
    match def.kind {
        LlmProviderKind::OpenAiCompatible | LlmProviderKind::LocalServer => {
            Ok(Arc::new(OpenAiCompatibleClient::new(*def, config)?))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_has_exactly_41_unique_providers() {
        let reg = ProviderRegistry::new();
        assert_eq!(reg.len(), 41);
        assert_eq!(reg.all().len(), 41);
        let mut ids: Vec<&str> = reg.ids().collect();
        ids.sort_unstable();
        let mut expected = vec![
            "302-ai",
            "aihubmix",
            "alibaba-cloud",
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
            "groq",
            "kilo",
            "laya-local",
            "llama-cpp-local",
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
            "volcengine-coding-plan",
            "xai",
            "zai",
        ];
        expected.sort_unstable();
        assert_eq!(ids, expected, "registry ids drifted from the catalog");
    }

    #[test]
    fn registry_manifest_ids_present() {
        let reg = ProviderRegistry::new();
        let stored = ProviderConfig {
            api_key: Some("sk-test".into()),
            base_url: Some("https://example.invalid/v1".into()),
            model: Some("test-model".into()),
            extra_json: serde_json::Map::new(),
        };
        for def in reg.all() {
            let found = reg
                .get(def.id)
                .unwrap_or_else(|| panic!("missing provider id: {}", def.id));
            assert_eq!(found.id, def.id);
            // A stored config must resolve to a client that keeps the row's
            // identity; chat:false rows resolve to the refusal stub.
            let client = build_client(def, stored.clone())
                .unwrap_or_else(|e| panic!("{}: stored config must build: {e:?}", def.id));
            assert_eq!(client.id(), def.id, "built client lost its id");
            if !def.compat.chat {
                assert!(
                    matches!(def.kind, LlmProviderKind::LocalServer),
                    "{}: non-chat row must be a local server",
                    def.id
                );
                assert!(
                    def.compat.note.is_some_and(|note| !note.trim().is_empty()),
                    "{}: non-chat row lacks an actionable note",
                    def.id
                );
            }
        }
    }

    #[tokio::test]
    async fn every_chat_provider_with_default_base_url_builds() {
        use futures_util::StreamExt as _;
        use mockito::{Matcher, Server};

        let reg = ProviderRegistry::new();
        let mut defaulted: Vec<&str> = Vec::new();
        for def in reg.all() {
            if !def.compat.chat {
                continue;
            }
            let Some(base_url) = def.base_url else {
                continue;
            };
            assert!(
                base_url.starts_with("http://") || base_url.starts_with("https://"),
                "{}: default endpoint {base_url} is not an absolute URL",
                def.id
            );
            assert!(
                !base_url.ends_with('/'),
                "{}: default endpoint {base_url} has a trailing slash",
                def.id
            );
            let cfg = ProviderConfig {
                api_key: Some("sk-test".into()),
                base_url: None,
                model: Some("test-model".into()),
                extra_json: serde_json::Map::new(),
            };
            let client = build_client(def, cfg)
                .unwrap_or_else(|e| panic!("build_client failed for {}: {e:?}", def.id));
            assert_eq!(client.id(), def.id, "built client lost its registry id");
            defaulted.push(def.id);
        }
        // 38 chat rows minus the five workspace/deployment-scoped rows that
        // carry no default endpoint.
        assert_eq!(defaulted.len(), 33, "defaulted rows: {defaulted:?}");
        for id in [
            "alibaba-cloud",
            "azure-ai-foundry",
            "azure-openai",
            "cloudflare-workers-ai",
            "openai-compatible",
        ] {
            assert!(
                reg.get(id).unwrap().base_url.is_none(),
                "{id} must not carry a default endpoint"
            );
        }

        // Representative keyed and keyless rows: the configured endpoint,
        // bearer credential and wire body must all reach the request.
        let mut server = Server::new_async().await;
        let keyed_mock = server
            .mock("POST", "/keyed/v1/chat/completions")
            .match_header("authorization", "Bearer sk-test")
            .match_body(Matcher::PartialJson(serde_json::json!({
                "model": "test-model",
                "stream": true,
            })))
            .expect(1)
            .with_header("content-type", "text/event-stream")
            .with_body(concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"keyed\"}}]}\n\n",
                "data: [DONE]\n\n",
            ))
            .create_async()
            .await;
        let keyless_mock = server
            .mock("POST", "/keyless/v1/chat/completions")
            .match_header("authorization", Matcher::Missing)
            .match_body(Matcher::PartialJson(serde_json::json!({
                "model": "test-model",
                "stream": true,
            })))
            .expect(1)
            .with_header("content-type", "text/event-stream")
            .with_body(concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"keyless\"}}]}\n\n",
                "data: [DONE]\n\n",
            ))
            .create_async()
            .await;

        let keyed = build_client(
            reg.get("openai").unwrap(),
            ProviderConfig {
                api_key: Some("sk-test".into()),
                base_url: Some(format!("{}/keyed/v1", server.url())),
                model: Some("test-model".into()),
                extra_json: serde_json::Map::new(),
            },
        )
        .unwrap();
        let keyless = build_client(
            reg.get("pollinations").unwrap(),
            ProviderConfig {
                api_key: None,
                base_url: Some(format!("{}/keyless/v1", server.url())),
                model: Some("test-model".into()),
                extra_json: serde_json::Map::new(),
            },
        )
        .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            for (client, expected) in [(&keyed, "keyed"), (&keyless, "keyless")] {
                let req = ChatRequest::new(
                    "test-model",
                    vec![ChatMessage::text(Role::User, "ping")],
                );
                let mut stream = client.stream(req).await.unwrap();
                let first = stream.next().await.expect("missing delta").unwrap();
                assert_eq!(first.delta, expected);
                assert!(stream.next().await.is_none());
            }
        })
        .await
        .expect("loopback streams must finish");
        keyed_mock.assert_async().await;
        keyless_mock.assert_async().await;
    }

    #[tokio::test]
    async fn unknown_provider_with_explicit_configuration_builds() {
        use futures_util::StreamExt as _;
        use mockito::{Matcher, Server};

        let base = *ProviderRegistry::new().get("openai-compatible").unwrap();
        let def = ProviderDef {
            id: "unknown-custom-provider",
            base_url: None,
            ..base
        };
        assert!(ProviderRegistry::new().get(def.id).is_none());

        let mut server = Server::new_async().await;
        let mock = server
            .mock("POST", "/scoped/v1/chat/completions")
            .match_header("authorization", "Bearer sk-explicit")
            .match_body(Matcher::Json(serde_json::json!({
                "model": "explicit-model",
                "messages": [{"role": "user", "content": "ping"}],
                "stream": true,
            })))
            .expect(1)
            .with_header("content-type", "text/event-stream")
            .with_body(concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"explicit reply\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n",
            ))
            .create_async()
            .await;
        let client = build_client(
            &def,
            ProviderConfig {
                api_key: Some("sk-explicit".into()),
                base_url: Some(format!("{}/scoped/v1", server.url())),
                model: Some("explicit-model".into()),
                extra_json: serde_json::Map::new(),
            },
        )
        .unwrap();
        assert_eq!(client.id(), "unknown-custom-provider");
        let req = ChatRequest::new("explicit-model", vec![ChatMessage::text(Role::User, "ping")]);
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let mut stream = client.stream(req).await.unwrap();
            let first = stream.next().await.expect("missing delta").unwrap();
            assert_eq!(first.delta, "explicit reply");
            assert_eq!(first.finish_reason, None);
            let terminal = stream.next().await.expect("missing terminal").unwrap();
            assert!(terminal.delta.is_empty());
            assert_eq!(terminal.finish_reason.as_deref(), Some("stop"));
            assert!(stream.next().await.is_none());
        })
        .await
        .expect("loopback stream must finish");
        mock.assert_async().await;
    }

    #[test]
    fn build_openai_compatible_client() {
        use futures_util::StreamExt as _;
        use mockito::{Matcher, Server};

        let mut server = Server::new();
        let listing = server
            .mock("GET", "/tenant/v1/models")
            .match_header("authorization", "Bearer sk-test")
            .with_status(403)
            .with_body("listing denied")
            .expect(1)
            .create();
        let chat = server
            .mock("POST", "/tenant/v1/chat/completions")
            .match_header("authorization", "Bearer sk-test")
            .match_header("content-type", "application/json")
            .match_header("accept", "text/event-stream")
            .match_body(Matcher::Json(serde_json::json!({
                "model": "local-model",
                "messages": [{"role": "user", "content": "Are you available?"}],
                "stream": true,
            })))
            .with_header("content-type", "text/event-stream")
            .with_body(concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"Ready to chat\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n",
            ))
            .expect(1)
            .create();
        let reg = ProviderRegistry::new();
        let def = reg.get("openai-compatible").unwrap();
        let client = build_client(
            def,
            ProviderConfig {
                api_key: Some("sk-test".into()),
                base_url: Some(format!("{}/tenant/v1", server.url())),
                model: Some("local-model".into()),
                extra_json: serde_json::Map::new(),
            },
        )
        .unwrap();
        assert_eq!(client.id(), "openai-compatible");

        let exercise = async {
            assert!(matches!(
                client.models().await,
                Err(LlmError::Provider(message))
                    if message.contains("403") && message.contains("listing denied")
            ));
            listing.assert_async().await;

            let request = ChatRequest::new(
                "local-model",
                vec![ChatMessage::text(Role::User, "Are you available?")],
            );
            let mut stream = client.stream(request).await.unwrap();
            for (text, finish) in [("Ready to chat", None), ("", Some("stop"))] {
                let chunk = stream.next().await.expect("missing chat event").unwrap();
                assert_eq!(chunk.delta, text);
                assert_eq!(chunk.finish_reason.as_deref(), finish);
                assert!(chunk.reasoning.is_none());
                assert!(chunk.tool_calls.is_empty());
            }
            assert!(stream.next().await.is_none());
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(5), exercise).await
            })
            .expect("loopback discovery and chat timed out");
        listing.assert();
        chat.assert();
    }

    #[tokio::test]
    async fn non_chat_providers_build_a_stub() {
        let reg = ProviderRegistry::new();
        for id in ["laya-local", "openjev-local", "llama-cpp-local"] {
            let def = reg.get(id).unwrap();
            // Stub builds fine; failures surface at call time.
            let client = build_client(def, ProviderConfig::default()).unwrap();
            assert_eq!(client.id(), id);
            let note = def
                .compat
                .note
                .expect("chat:false rows carry an actionable note");
            let expected = format!("{id}: {note}");
            let Err(LlmError::UnsupportedProvider(reason)) = client.models().await else {
                panic!("{id}: models must refuse an unsupported provider");
            };
            assert_eq!(reason, expected);
            let req = ChatRequest::new("test-model", vec![ChatMessage::text(Role::User, "hello")]);
            let Err(LlmError::UnsupportedProvider(reason)) = client.stream(req).await else {
                panic!("{id}: stream must refuse an unsupported provider");
            };
            assert_eq!(reason, expected);
        }
    }

    #[tokio::test]
    async fn constructed_stub_completes_prompt() {
        let reg = ProviderRegistry::new();
        let def = reg.get("laya-local").unwrap();
        let client = build_client(def, ProviderConfig::default()).unwrap();
        let req = ChatRequest::new("test-model", vec![ChatMessage::text(Role::User, "hello")]);
        let err = match client.stream(req).await {
            Ok(_) => panic!("stub stream must not complete"),
            Err(e) => e,
        };
        match err {
            LlmError::UnsupportedProvider(msg) => {
                assert!(msg.starts_with("laya-local: "), "stub reason: {msg}");
            }
            other => panic!("expected UnsupportedProvider, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn compat_chat_client_trait_object() {
        use futures_util::StreamExt as _;
        use mockito::Matcher;

        let reg = ProviderRegistry::new();
        let def = reg.get("ollama").unwrap();
        let mut client = OpenAiCompatibleClient::new(*def, ProviderConfig::default()).unwrap();
        let mut server = mockito::Server::new_async().await;
        client.config.base_url = Some(format!("{}/v1", server.url()));
        let compat: Arc<dyn ChatClient> = Arc::new(client);

        let mut completion = |message: &str| {
            server
                .mock("POST", "/v1/chat/completions")
                .match_header("authorization", Matcher::Missing)
                .match_body(Matcher::Json(serde_json::json!({
                    "model": "local-model",
                    "messages": [{"role": "user", "content": message}],
                    "stream": true,
                })))
                .with_header("content-type", "text/event-stream")
                .expect(1)
        };
        let first = completion("first question")
            .with_body(concat!(
                "data: {\"error\":{\"message\":\"model unavailable\"}}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"poison\"}}]}\n\n",
                "data: [DONE]\n\n",
            ))
            .create_async()
            .await;
        let second = completion("second question")
            .with_body(concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"second reply\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n",
            ))
            .create_async()
            .await;

        let request = |message: &str| {
            ChatRequest::new("local-model", vec![ChatMessage::text(Role::User, message)])
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let mut stream = compat.stream_chat(request("first question")).await.unwrap();
            assert!(matches!(
                stream.next().await,
                Some(Err(LlmError::Provider(message))) if message == "model unavailable"
            ));
            assert!(stream.next().await.is_none(), "late frame after error");

            let mut stream = compat
                .stream_chat(request("second question"))
                .await
                .unwrap();
            for (text, reason) in [("second reply", None), ("", Some("stop"))] {
                let chunk = stream
                    .next()
                    .await
                    .expect("missing second-turn event")
                    .unwrap();
                assert_eq!(chunk.delta, text);
                assert_eq!(chunk.finish_reason.as_deref(), reason);
                assert!(chunk.reasoning.is_none());
                assert!(chunk.tool_calls.is_empty());
            }
            assert!(stream.next().await.is_none());
        })
        .await
        .expect("both loopback streams must terminate");
        first.assert_async().await;
        second.assert_async().await;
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
    fn build_client_missing_api_key_names_provider() {
        for (id, key_part) in [
            (
                "byteplus-coding-plan",
                "byteplus-coding-plan: api_key is required",
            ),
            (
                "volcengine-coding-plan",
                "volcengine-coding-plan: api_key is required",
            ),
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

    #[tokio::test]
    async fn llama_cpp_local_builds_stub_even_with_config() {
        let client = build_client(&def("llama-cpp-local"), cfg(Some("sk-test"), None)).unwrap();
        assert_eq!(client.id(), "llama-cpp-local");

        let Err(LlmError::UnsupportedProvider(reason)) = client.models().await else {
            panic!("configured llama-cpp-local discovery must report UnsupportedProvider");
        };
        assert!(reason.starts_with("llama-cpp-local: "));
        assert!(reason.contains("native in-process GGUF"));
        assert!(reason.contains("no HTTP server"));
        assert!(!reason.contains("sk-test"));
    }

    #[tokio::test]
    async fn default_stream_chat_delegates_to_stream() {
        use futures_util::StreamExt as _;

        // Error path: stub via build_client surfaces UnsupportedProvider through stream_chat.
        let stub = build_client(&def("openjev-local"), ProviderConfig::default()).unwrap();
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
        assert_eq!(stream.count().await, 0);

        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("POST", "/v1/chat/completions")
            .match_body(mockito::Matcher::PartialJson(serde_json::json!({
                "model": "requested-model",
                "messages": [{"role": "user", "content": "Count to two"}],
                "stream": true,
            })))
            .with_header("content-type", "text/event-stream")
            .with_body(concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"One\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\" two\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}\n\n",
                "data: [DONE]\n\n",
            ))
            .create_async()
            .await;
        let base = format!("{}/v1", server.url());
        let client =
            build_client(&def("openai-compatible"), cfg(Some("sk-test"), Some(&base))).unwrap();
        let req = ChatRequest::new(
            "requested-model",
            vec![ChatMessage::text(Role::User, "Count to two")],
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let mut stream = client.stream_chat(req).await.unwrap();
            for (text, reason) in [("One", None), (" two", None), ("", Some("length"))] {
                let chunk = stream.next().await.expect("missing stream event").unwrap();
                assert_eq!(chunk.delta, text);
                assert_eq!(chunk.finish_reason.as_deref(), reason);
            }
            assert!(stream.next().await.is_none());
        })
        .await
        .expect("loopback stream must complete");
        mock.assert_async().await;
    }

    #[test]
    fn llm_error_display_and_provider_error_alias() {
        assert_eq!(
            LlmError::InvalidConfig("bad".into()).to_string(),
            "invalid config: bad"
        );
        assert_eq!(
            LlmError::UnsupportedProvider("nope".into()).to_string(),
            "unsupported provider: nope"
        );
        assert_eq!(
            LlmError::Provider("boom".into()).to_string(),
            "provider error: boom"
        );
        assert_eq!(
            LlmError::Decode("junk".into()).to_string(),
            "decode error: junk"
        );
        // ProviderError is the same type, so conversion is identity.
        let err: ProviderError = LlmError::Provider("boom".into());
        assert!(matches!(err, LlmError::Provider(_)));
    }
}
