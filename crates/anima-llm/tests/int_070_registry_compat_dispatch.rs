// SPDX-License-Identifier: MIT
//! Integration tests for `anima_llm`'s provider registry, `CompatFlags`,
//! credential validation, and `build_client` dispatch across registered backends.
//!
//! Deterministic: no network, no clocks, no random inputs. Every case reads the
//! static registry and/or constructs in-memory configs.

use anima_llm::{
    build_client, ChatMessage, ChatRequest, CompatFlags, CredentialSchema, LlmError,
    LlmProviderKind, ProviderConfig, ProviderDef, ProviderRegistry, Role,
};
fn cfg(api_key: Option<&str>, base_url: Option<&str>) -> ProviderConfig {
    ProviderConfig {
        api_key: api_key.map(str::to_owned),
        base_url: base_url.map(str::to_owned),
        model: Some("test-model".into()),
        extra_json: serde_json::Map::new(),
    }
}

fn def(id: &str) -> ProviderDef {
    *ProviderRegistry::new().get(id).expect("{id} registered")
}

#[test]
fn registry_catalog_count_unique_nonempty_ids() {
    let reg = ProviderRegistry::new();
    assert_eq!(reg.len(), 41);
    assert!(!reg.is_empty());
    assert_eq!(reg.all().len(), 41);
    let ids: Vec<&str> = reg.ids().collect();
    assert_eq!(ids.len(), 41);
    for (i, id) in ids.iter().enumerate() {
        assert!(!id.is_empty(), "id at index {i} is empty");
        assert!(!ids[..i].contains(id), "duplicate id {id}");
    }
    // Stateless default registry agrees.
    assert_eq!(ProviderRegistry.len(), 41);
    assert_eq!(ProviderRegistry::new().len(), 41);
}

#[test]
fn lookup_by_id_returns_known_defs_and_kinds() {
    let reg = ProviderRegistry::new();
    let openai = reg.get("openai").expect("openai present");
    assert_eq!(openai.kind, LlmProviderKind::OpenAiCompatible);
    assert_eq!(openai.base_url, Some("https://api.openai.com/v1"));
    assert_eq!(
        reg.get("ollama").unwrap().kind,
        LlmProviderKind::LocalServer
    );
    assert_eq!(
        reg.get("llama-cpp-local").unwrap().kind,
        LlmProviderKind::LocalServer
    );
    // Cloudflare requires account_id and is OpenAI-compatible wire.
    let cf = reg.get("cloudflare-workers-ai").unwrap();
    assert_eq!(cf.kind, LlmProviderKind::OpenAiCompatible);
    assert!(cf.credential.field("account_id").unwrap().required);
}

#[test]
fn missing_and_case_sensitive_ids_return_none() {
    let reg = ProviderRegistry::new();
    assert!(reg.get("does-not-exist").is_none());
    assert!(reg.get("OpenAI").is_none());
    assert!(reg.get("openai ").is_none());
    assert!(reg.get("").is_none());
}

#[test]
fn aliases_point_at_existing_canonical_rows_without_chains() {
    let reg = ProviderRegistry::new();
    let mut seen_alias_targets = 0usize;
    for d in reg.all() {
        if let Some(target) = d.alias_of {
            let canon = reg.get(target).expect("alias target exists");
            assert_ne!(
                canon.id, d.id,
                "alias must not be self-referential: {}",
                d.id
            );
            assert!(
                canon.alias_of.is_none(),
                "alias chain via {} -> {}",
                d.id,
                target
            );
            seen_alias_targets += 1;
        }
    }
    assert_eq!(
        seen_alias_targets, 3,
        "expected azure-ai-foundry, byteplus-coding-plan, volcengine-coding-plan aliases"
    );
    assert_eq!(
        reg.get("azure-ai-foundry").unwrap().alias_of,
        Some("azure-openai")
    );
    assert_eq!(
        reg.get("byteplus-coding-plan").unwrap().alias_of,
        Some("byteplus")
    );
    assert_eq!(
        reg.get("volcengine-coding-plan").unwrap().alias_of,
        Some("byteplus")
    );
    // Canonical rows carry no alias_of.
    assert_eq!(reg.get("azure-openai").unwrap().alias_of, None);
    assert_eq!(reg.get("byteplus").unwrap().alias_of, None);
}

#[test]
fn credential_schemas_match_kind_requirements() {
    let reg = ProviderRegistry::new();
    // Hosted OpenAI-compatible requires api_key; base_url optional; model required.
    let schema = CredentialSchema::openai_standard();
    assert!(schema.requires_api_key());
    assert!(schema.field("api_key").unwrap().secret);
    assert!(schema.field("api_key").unwrap().required);
    assert!(!schema.field("base_url").unwrap().required);
    assert!(schema.field("model").unwrap().required);
    assert!(schema.field("account_id").is_none());

    // Local / optional-key rows do not require api_key.
    assert!(!reg.get("ollama").unwrap().credential.requires_api_key());
    assert!(!reg
        .get("pollinations")
        .unwrap()
        .credential
        .requires_api_key());
    assert!(!CredentialSchema::local_engine().requires_api_key());
    assert!(CredentialSchema::local_engine().fields.is_empty());

    // Cloudflare requires account_id alongside api_key.
    let cf = reg.get("cloudflare-workers-ai").unwrap();
    assert!(cf.credential.requires_api_key());
    assert!(cf.credential.field("account_id").unwrap().required);

    // The Azure alias needs an explicit deployment URL just like its canonical row.
    for id in ["azure-ai-foundry", "azure-openai"] {
        let azure = reg.get(id).unwrap();
        assert!(azure.credential.requires_api_key());
        assert!(azure.credential.field("base_url").unwrap().required);
        assert!(azure.credential.field("model").unwrap().required);
    }
}

#[test]
fn compat_flags_chat_wire_rows_vs_stub_rows() {
    let reg = ProviderRegistry::new();
    let wire_flags = |id: &str| -> CompatFlags { reg.get(id).unwrap().compat };
    // Fully wired OpenAI-compatible rows.
    for id in [
        "openai",
        "openai-compatible",
        "groq",
        "deepseek",
        "openrouter-ai",
    ] {
        let f = wire_flags(id);
        assert!(f.chat, "{id} chat");
        assert!(f.streaming, "{id} streaming");
        assert!(f.tools, "{id} tools");
        assert!(f.models_endpoint, "{id} models_endpoint");
        assert_eq!(f.note, None, "{id} note");
    }
    // Stubbed / not-yet-wired rows are not chat.
    for id in ["laya-local", "openjev-local"] {
        let f = wire_flags(id);
        assert!(!f.chat, "{id} must not be chat");
        assert!(f.note.is_some(), "{id} must carry a note");
    }
    // llama-cpp-local: native in-process, streaming but no tools/models endpoint.
    let llama = wire_flags("llama-cpp-local");
    assert!(!llama.chat && llama.streaming);
    assert!(!llama.tools && !llama.models_endpoint);
    assert!(llama.note.is_some());
    // Every chat:false row except llama-cpp-local carries an explanatory note.
    for d in reg.all() {
        if !d.compat.chat && d.id != "llama-cpp-local" {
            assert!(d.compat.note.is_some(), "no_chat row {} lacks note", d.id);
        }
    }
}

#[test]
fn retired_native_and_cloud_ids_are_not_registered() {
    let registry = ProviderRegistry::new();
    for id in [
        "amazon-bedrock",
        "anthropic",
        "google-generative-ai",
        "typesafe-ai",
    ] {
        assert!(registry.get(id).is_none(), "unexpected adapter for {id}");
    }
    for kind in ["anthropic", "google-gemini", "aws-bedrock"] {
        assert!(serde_json::from_value::<LlmProviderKind>(kind.into()).is_err());
    }
}

#[test]
fn build_client_invalid_config_names_provider() {
    let cases = [
        ("groq", "groq: api_key is required"),
        ("deepseek", "deepseek: api_key is required"),
        ("openai", "openai: api_key is required"),
    ];
    for (id, expected) in cases {
        let err = match build_client(&def(id), ProviderConfig::default()) {
            Ok(_) => panic!("{id}: expected InvalidConfig for missing api_key"),
            Err(e) => e,
        };
        assert!(
            matches!(&err, LlmError::InvalidConfig(msg) if msg == expected),
            "{id}: {err:?}"
        );
    }
    // A blank api_key counts as missing.
    let err = match build_client(&def("openai"), cfg(Some("   "), None)) {
        Ok(_) => panic!("expected InvalidConfig"),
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
    assert_eq!(d.base_url, None);
    assert!(d.credential.field("base_url").unwrap().required);
    let err = match build_client(&d, cfg(Some("sk-test"), None)) {
        Ok(_) => panic!("expected InvalidConfig"),
        Err(e) => e,
    };
    assert!(
        matches!(&err, LlmError::InvalidConfig(m) if m == "openai-compatible: base_url is required"),
        "{err:?}"
    );
    // With a base_url it builds.
    let client =
        build_client(&d, cfg(Some("sk-test"), Some("https://example.invalid/v1"))).unwrap();
    assert_eq!(client.id(), "openai-compatible");
}

#[tokio::test]
async fn non_chat_providers_build_stubs_and_fail_at_call_time() {
    let stub_ids = ["laya-local", "openjev-local", "llama-cpp-local"];
    for id in stub_ids {
        let client = build_client(&def(id), ProviderConfig::default()).unwrap();
        assert_eq!(client.id(), id, "stub id for {id}");
        // Stub builds fine; failure surfaces at call time.
        let req = ChatRequest::new("test-model", vec![ChatMessage::text(Role::User, "hello")]);
        let err = match client.stream(req).await {
            Ok(_) => panic!("{id}: stub stream must not complete"),
            Err(e) => e,
        };
        match err {
            LlmError::UnsupportedProvider(msg) => {
                assert!(
                    msg.starts_with(&format!("{id}: ")),
                    "stub reason for {id}: {msg}"
                );
            }
            other => panic!("{id}: expected UnsupportedProvider, got {other:?}"),
        }
    }
}

#[test]
fn provider_config_extra_str_round_trip_and_default() {
    // Default config is empty.
    let default = ProviderConfig::default();
    assert!(default.api_key.is_none());
    assert!(default.base_url.is_none());
    assert!(default.model.is_none());
    assert!(default.extra_json.is_empty());
    assert!(default.extra_str("account_id").is_none());

    // account_id arrives at the top level and lands in extra_json via StoredConfig.
    let config: ProviderConfig =
        serde_json::from_str(r#"{"apiKey":"sk-stored","accountId":"acct-1","model":"m"}"#).unwrap();
    assert_eq!(config.api_key.as_deref(), Some("sk-stored"));
    assert_eq!(config.model.as_deref(), Some("m"));
    assert_eq!(config.extra_str("account_id"), Some("acct-1"));
    assert_eq!(config.extra_str("missing"), None);
}

#[test]
fn custom_provider_with_explicit_config_builds() {
    let base = *ProviderRegistry::new().get("openai-compatible").unwrap();
    assert!(ProviderRegistry::new().get("custom-vendor").is_none());
    let def = ProviderDef {
        id: "custom-vendor",
        base_url: None,
        ..base
    };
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
    assert_eq!(client.id(), "custom-vendor");
}
