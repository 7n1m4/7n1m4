//! Deterministic integration tests for `build_client` dispatch and
//! missing-credential rejection in `crates/anima-llm/src/lib.rs`.
//!
//! Uses only public exports from the `anima_llm` crate root. Client
//! construction validates config locally and never touches the network, so
//! these tests are fully deterministic and need no live endpoints.

use anima_llm::{
    build_client, ChatClient, LlmError, ProviderConfig, ProviderDef, ProviderRegistry, Role,
};
use anima_llm::{ChatMessage, ChatRequest};

fn reg() -> ProviderRegistry {
    ProviderRegistry::new()
}

fn def(id: &str) -> &'static ProviderDef {
    reg().get(id).expect("provider id present in registry")
}

fn cfg(api_key: Option<&str>, base_url: Option<&str>) -> ProviderConfig {
    ProviderConfig {
        api_key: api_key.map(str::to_owned),
        base_url: base_url.map(str::to_owned),
        model: Some("test-model".into()),
        extra_json: Default::default(),
    }
}

fn request() -> ChatRequest {
    ChatRequest::new("test-model", vec![ChatMessage::text(Role::User, "hello")])
}

#[tokio::test]
async fn build_client_unknown_provider_with_explicit_config_builds() {
    use futures_util::StreamExt as _;
    // A provider id not in the registry still builds when given an explicit
    // OpenAI-compatible config: build_client routes by kind, not by registry
    // membership, and names the def's id in any error message.
    let base = *def("openai-compatible");
    let def = ProviderDef {
        id: "unknown-custom-provider",
        ..base
    };
    assert!(reg().get(def.id).is_none(), "id must not be registered");
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("POST", "/v1/chat/completions")
        .match_header("authorization", "Bearer sk-explicit")
        .match_body(mockito::Matcher::Json(serde_json::json!({
            "model": "test-model",
            "messages": [{"role": "user", "content": "hello"}],
            "stream": true,
        })))
        .expect(1)
        .with_header("content-type", "text/event-stream")
        .with_body(concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"custom reply\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ))
        .create_async()
        .await;
    let endpoint = format!("{}/v1", server.url());
    let client = build_client(&def, cfg(Some("sk-explicit"), Some(&endpoint)))
        .expect("unknown provider with explicit config must build");
    assert_eq!(client.id(), "unknown-custom-provider");
    // The blanket ChatClient impl is usable through the trait object.
    let dyn_client: &dyn ChatClient = &*client;
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        let mut stream = dyn_client.stream_chat(request()).await.unwrap();
        let text = stream.next().await.unwrap().unwrap();
        assert_eq!(text.delta, "custom reply");
        assert_eq!(text.finish_reason, None);
        let terminal = stream.next().await.unwrap().unwrap();
        assert!(terminal.delta.is_empty());
        assert_eq!(terminal.finish_reason.as_deref(), Some("stop"));
        assert!(stream.next().await.is_none());
    })
    .await
    .expect("local custom provider stream must finish");
    mock.assert_async().await;
}

#[test]
fn build_client_missing_api_key_rejected_for_hosted_providers() {
    for (id, expected) in [
        ("openai", "openai: api_key is required"),
        ("deepseek", "deepseek: api_key is required"),
        ("openrouter-ai", "openrouter-ai: api_key is required"),
    ] {
        let err = match build_client(def(id), ProviderConfig::default()) {
            Ok(_) => panic!("{id}: expected InvalidConfig for missing api_key"),
            Err(e) => e,
        };
        assert!(
            matches!(&err, LlmError::InvalidConfig(msg) if msg == expected),
            "{id}: {err:?}"
        );
    }
}

#[test]
fn build_client_blank_api_key_counts_as_missing() {
    let err = match build_client(def("openai"), cfg(Some("   "), None)) {
        Ok(_) => panic!("expected InvalidConfig for blank api_key"),
        Err(e) => e,
    };
    assert!(
        matches!(&err, LlmError::InvalidConfig(m) if m == "openai: api_key is required"),
        "{err:?}"
    );
}

#[test]
fn build_client_openai_compatible_requires_base_url() {
    let d = def("openai-compatible");
    assert_eq!(
        d.base_url, None,
        "openai-compatible has no default base_url"
    );

    // Missing base_url is InvalidConfig.
    let err = match build_client(d, cfg(Some("sk-test"), None)) {
        Ok(_) => panic!("expected InvalidConfig for missing base_url"),
        Err(e) => e,
    };
    assert!(
        matches!(&err, LlmError::InvalidConfig(m) if m == "openai-compatible: base_url is required"),
        "{err:?}"
    );

    // A config-supplied base_url satisfies the requirement and builds.
    let client = build_client(d, cfg(Some("sk-test"), Some("https://example.invalid/v1")))
        .expect("openai-compatible with config base_url must build");
    assert_eq!(client.id(), "openai-compatible");
}

#[test]
fn build_client_valid_construction_no_network() {
    // No HTTP is issued at build time: both a hosted row and a keyless local
    // row construct locally against an unresolvable endpoint.
    let client = build_client(
        def("openai"),
        cfg(Some("sk-test"), Some("https://example.invalid/v1")),
    )
    .expect("openai with api_key + base_url must build");
    assert_eq!(client.id(), "openai");
    assert_eq!(
        def("openai").base_url.as_deref(),
        Some("https://api.openai.com/v1"),
        "explicit routing keeps the hosted row's own default"
    );

    // Same for a registry row whose default base_url is used (ollama is
    // keyless; local server kind with default base_url).
    let client = build_client(def("ollama"), cfg(None, None)).expect("ollama must build");
    assert_eq!(client.id(), "ollama");
    assert_eq!(
        def("ollama").base_url.as_deref(),
        Some("http://localhost:11434/v1"),
        "keyless local row falls back to its registry endpoint"
    );
}

#[tokio::test]
async fn build_client_ollama_request_is_keyless_against_loopback() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/v1/models")
        .match_header("authorization", mockito::Matcher::Missing)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"object":"list","data":[{"id":"llama3"}]}"#)
        .create_async()
        .await;

    let client = build_client(
        def("ollama"),
        cfg(None, Some(&format!("{}/v1", server.url()))),
    )
    .expect("ollama must build without a key");
    assert_eq!(client.id(), "ollama");

    let models = client.models().await.expect("ollama models must parse");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "llama3");
    mock.assert_async().await;
}

#[test]
fn build_client_stub_for_non_chat_rows() {
    // On-device rows report UnsupportedProvider at call time, never at build time.
    for id in ["laya-local", "openjev-local", "llama-cpp-local"] {
        let client = build_client(def(id), ProviderConfig::default())
            .unwrap_or_else(|e| panic!("{id}: stub must build, got {e:?}"));
        assert_eq!(client.id(), id);
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        match rt.block_on(client.stream(request())) {
            Ok(_) => panic!("{id}: expected UnsupportedProvider from stream"),
            Err(LlmError::UnsupportedProvider(_)) => {}
            Err(e) => panic!("{id}: expected UnsupportedProvider, got {e:?}"),
        }
    }
}
