// SPDX-License-Identifier: MIT

//! Integration tests for `common.rs` helpers exercised through the public API.
//!
//! The helpers in `common.rs` are `pub(crate)`, so this suite covers their
//! behavior via the only public entry points that route through them:
//! [`build_client`], [`ChatProvider::models`], [`ChatProvider::stream`], and
//! [`LlmError`].
//!
//! Covered: URL normalization, HTTP error classification, header/auth helpers,
//! and timeout/retry client construction (implicitly, via `build_client` success).
//! Endpoint-resolution assertions include the real `common.rs` module via
//! `#[path]`, so they hit the actual `effective_base_url` logic.

use anima_llm::{
    build_client, ChatMessage, ChatRequest, LlmError, ProviderConfig, ProviderRegistry, Role,
    ToolSpec,
};
use mockito::Server;
use serde_json::json;

// Pulling the real `common.rs` module (with its `pub(crate)` endpoint
// resolution) into this integration-test crate keeps these assertions on the
// actual resolution logic instead of a hand-maintained copy.
#[path = "../src/common.rs"]
#[allow(dead_code)]
mod common;

// Shims so `common.rs`'s `crate::` paths resolve in this test crate.
mod registry {
    pub use anima_llm::{ProviderConfig, ProviderDef};
}

mod types {
    pub use anima_llm::{ChatMessage, ChatRequest, ImagePart, Role, ToolSpec};
}

fn base_config(base_url: Option<&str>, api_key: Option<&str>) -> ProviderConfig {
    ProviderConfig {
        api_key: api_key.map(str::to_owned),
        base_url: base_url.map(str::to_owned),
        model: Some("test-model".into()),
        extra_json: serde_json::Map::new(),
    }
}

#[test]
fn openai_compatible_requires_base_url() {
    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let err = match build_client(def, base_config(None, Some("sk-test"))) {
        Ok(_) => panic!("expected InvalidConfig for missing base_url"),
        Err(e) => e,
    };
    assert!(
        matches!(&err, LlmError::InvalidConfig(m) if m.contains("base_url is required")),
        "expected base_url error, got {err:?}"
    );
}

#[test]
fn deepseek_blank_base_url_falls_back_to_registry_default() {
    let reg = ProviderRegistry::new();
    let def = reg.get("deepseek").unwrap();
    let client = build_client(def, base_config(Some("  "), Some("sk-test"))).unwrap();
    assert_eq!(client.id(), "deepseek");

    // A whitespace configured base_url is not an endpoint: the client resolves
    // against the registry default instead of sending requests to the blank
    // value verbatim.
    assert_eq!(
        common::effective_base_url(def, &base_config(Some("  "), Some("sk-test"))).unwrap(),
        "https://api.deepseek.com"
    );
}

#[test]
fn cloudflare_account_endpoint_valid_and_invalid() {
    let reg = ProviderRegistry::new();
    let def = reg.get("cloudflare-workers-ai").unwrap();

    // valid account_id builds the account-scoped endpoint
    let mut extra = serde_json::Map::new();
    extra.insert("account_id".into(), json!("acct-01"));
    let config = ProviderConfig {
        api_key: Some("token".into()),
        base_url: None,
        model: Some("model".into()),
        extra_json: extra,
    };
    // the resolved base URL is the account-scoped endpoint
    assert_eq!(
        common::effective_base_url(def, &config).unwrap(),
        "https://api.cloudflare.com/client/v4/accounts/acct-01/ai/v1"
    );

    let client = build_client(def, config).unwrap();
    assert_eq!(client.id(), "cloudflare-workers-ai");

    // invalid account_id is rejected
    let mut extra = serde_json::Map::new();
    extra.insert("account_id".into(), json!("bad id!"));
    let config = ProviderConfig {
        api_key: Some("token".into()),
        base_url: None,
        model: Some("model".into()),
        extra_json: extra,
    };
    let err = match build_client(def, config) {
        Ok(_) => panic!("expected InvalidConfig for invalid account_id"),
        Err(e) => e,
    };
    assert!(
        matches!(&err, LlmError::InvalidConfig(m) if m.contains("account_id")),
        "expected account_id error, got {err:?}"
    );
}

#[test]
fn api_key_required_blank_and_keyless() {
    let reg = ProviderRegistry::new();

    // openai requires an api_key
    let def = reg.get("openai").unwrap();
    let err = match build_client(def, ProviderConfig::default()) {
        Ok(_) => panic!("expected InvalidConfig for missing api_key"),
        Err(e) => e,
    };
    assert!(
        matches!(&err, LlmError::InvalidConfig(m) if m.contains("api_key is required")),
        "expected api_key error, got {err:?}"
    );

    // a blank api_key is treated as missing
    let err = match build_client(def, base_config(None, Some("  "))) {
        Ok(_) => panic!("expected InvalidConfig for blank api_key"),
        Err(e) => e,
    };
    assert!(
        matches!(&err, LlmError::InvalidConfig(m) if m.contains("api_key is required")),
        "expected blank api_key error, got {err:?}"
    );

    // ollama is keyless
    let def = reg.get("ollama").unwrap();
    let client = build_client(def, ProviderConfig::default()).unwrap();
    assert_eq!(client.id(), "ollama");

    // pollinations is keyless
    let def = reg.get("pollinations").unwrap();
    let client = build_client(def, ProviderConfig::default()).unwrap();
    assert_eq!(client.id(), "pollinations");
}

#[tokio::test]
async fn http_error_classification_provider_vs_transport() {
    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();

    // provider error: server returns 401
    let mut server = Server::new_async().await;
    let _mock = server
        .mock("GET", "/v1/models")
        .with_status(401)
        .with_header("content-type", "application/json")
        .with_body(json!({"error": {"message": "bad key"}}).to_string())
        .create_async()
        .await;
    let client = build_client(
        def,
        base_config(Some(&format!("{}/v1", server.url())), Some("sk-bad")),
    )
    .unwrap();
    let err = client.models().await.unwrap_err();
    assert!(
        matches!(&err, LlmError::Provider(m) if m.contains("HTTP 401")),
        "expected Provider error, got {err:?}"
    );

    // transport error: connection refused on a dead port
    let client = build_client(
        def,
        base_config(Some("http://127.0.0.1:1/v1"), Some("sk-test")),
    )
    .unwrap();
    let err = client.models().await.unwrap_err();
    assert!(
        matches!(&err, LlmError::Transport(_)),
        "expected Transport error, got {err:?}"
    );
}

#[tokio::test]
async fn tool_schema_invalid_json_errors_before_network() {
    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(
        def,
        base_config(Some("http://127.0.0.1:1/v1"), Some("sk-test")),
    )
    .unwrap();

    let req = ChatRequest {
        model: "m".into(),
        messages: vec![ChatMessage::text(Role::User, "hi")],
        system: None,
        temperature: None,
        top_p: None,
        max_tokens: None,
        tools: vec![ToolSpec::new("badtool", "d", "{not json")],
    };

    let err = match client.stream(req).await {
        Ok(_) => panic!("expected InvalidConfig for bad tool schema"),
        Err(e) => e,
    };
    assert!(
        matches!(&err, LlmError::InvalidConfig(m) if m.contains("badtool") && m.contains("parameters_schema")),
        "expected InvalidConfig, got {err:?}"
    );
}
