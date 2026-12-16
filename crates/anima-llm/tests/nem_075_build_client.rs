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

#[test]
fn build_client_unknown_provider_with_explicit_config_builds() {
    // A provider id not in the registry still builds when given an explicit
    // OpenAI-compatible config: build_client routes by kind, not by registry
    // membership, and names the def's id in any error message.
    let base = *def("openai-compatible");
    let def = ProviderDef {
        id: "unknown-custom-provider",
        ..base
    };
    assert!(reg().get(def.id).is_none(), "id must not be registered");
    let client = build_client(
        &def,
        cfg(Some("sk-explicit"), Some("https://example.invalid/v1")),
    )
    .expect("unknown provider with explicit config must build");
    assert_eq!(client.id(), "unknown-custom-provider");
    // The blanket ChatClient impl is usable through the trait object.
    let _dyn_client: &dyn ChatClient = &*client;
    let _ = _dyn_client;
}

#[test]
fn build_client_missing_api_key_rejected_for_hosted_providers() {
    for (id, expected) in [
        ("openai", "openai: api_key is required"),
        ("anthropic", "anthropic: api_key is required"),
        ("google-generative-ai", "google-generative-ai: api_key is required"),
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
    assert_eq!(d.base_url, None, "openai-compatible has no default base_url");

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
    // Valid config constructs a real client locally; no HTTP is issued at
    // build time, so no live endpoint is needed.
    let client = build_client(
        def("openai"),
        cfg(Some("sk-test"), Some("https://example.invalid/v1")),
    )
    .expect("openai with api_key + base_url must build");
    assert_eq!(client.id(), "openai");

    // Same for a registry row whose default base_url is used (ollama is
    // keyless; local server kind with default base_url).
    let client = build_client(def("ollama"), cfg(None, None)).expect("ollama must build");
    assert_eq!(client.id(), "ollama");
}

#[test]
fn build_client_stub_for_non_chat_rows() {
    // chat == false rows (Bedrock, on-device engines, TypeSafe) build a stub
    // that reports UnsupportedProvider at call time, never at build time.
    for id in ["amazon-bedrock", "laya-local", "openjev-local", "typesafe-ai"] {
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
