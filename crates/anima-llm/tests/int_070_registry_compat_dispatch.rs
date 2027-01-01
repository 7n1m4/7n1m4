// SPDX-License-Identifier: MIT
//! Integration tests for `anima_llm`'s provider registry, `CompatFlags`,
//! credential validation, and `build_client` dispatch across registered backends.
//!
//! Deterministic: no network, no clocks, no random inputs. Every case reads the
//! static registry and/or constructs in-memory configs.

use anima_llm::{
    build_client, ChatClient, ChatMessage, ChatRequest, CompatFlags, CredentialSchema, LlmError,
    LlmProviderKind, ProviderConfig, ProviderDef, ProviderRegistry, Role, ToolSpec,
};
use futures_util::StreamExt as _;
use mockito::{Matcher, Server};
use serde_json::{json, Value};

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

/// One-chunk SSE completion answering `hi`; callers assert on the request the
/// mock received rather than on stream decoding (covered elsewhere).
const SSE_ANSWER: &str = concat!(
    "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n",
    "data: [DONE]\n\n",
);

fn chat_request(model: &str) -> ChatRequest {
    ChatRequest::new(model, vec![ChatMessage::text(Role::User, "hello")])
}

fn url_config(api_key: Option<&str>, base_url: &str, model: &str) -> ProviderConfig {
    ProviderConfig {
        api_key: api_key.map(str::to_owned),
        base_url: Some(base_url.to_owned()),
        model: Some(model.to_owned()),
        extra_json: serde_json::Map::new(),
    }
}

/// Drive a streaming request to completion, returning the concatenated delta
/// text.
async fn answer_text(client: &dyn ChatClient, req: ChatRequest) -> String {
    let mut stream = client.stream(req).await.expect("stream opens");
    let mut text = String::new();
    while let Some(chunk) = stream.next().await {
        text.push_str(&chunk.expect("stream chunk").delta);
    }
    text
}

/// Mock `POST /v1/chat/completions` for `expected` (plus `stream: true`),
/// carrying `Bearer <key>` when a key is given, and answer with [`SSE_ANSWER`].
/// The caller awaits `mock.assert_async()` after the request has been sent, so
/// a miss fails the test rather than passing silently.
async fn chat_mock(server: &mut Server, key: Option<&str>, expected: Value) -> mockito::Mock {
    let expected = match expected {
        Value::Object(mut map) => {
            map.insert("stream".into(), Value::Bool(true));
            Value::Object(map)
        }
        other => other,
    };
    let mut mock = server
        .mock("POST", "/v1/chat/completions")
        .match_body(Matcher::PartialJson(expected))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(SSE_ANSWER);
    if let Some(key) = key {
        mock = mock.match_header("authorization", Matcher::Exact(format!("Bearer {key}")));
    }
    mock.create_async().await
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

    // A count alone would miss a substituted provider: pin the catalog's
    // identities, and prove every row is a usable entry (resolvable by its own
    // id, named, and supported by the OpenAI-compatible or local-server wire).
    let mut ids = reg.all().iter().map(|d| d.id).collect::<Vec<&str>>();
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
    for d in reg.all() {
        assert!(
            matches!(
                d.kind,
                LlmProviderKind::OpenAiCompatible | LlmProviderKind::LocalServer
            ),
            "{}: unsupported provider kind {:?}",
            d.id,
            d.kind
        );
        assert_eq!(
            reg.get(d.id).map(|found| found.id),
            Some(d.id),
            "{}: row is not resolvable by its own id",
            d.id
        );
        assert!(
            !d.label.trim().is_empty(),
            "{}: catalog entry has no label",
            d.id
        );
        assert_eq!(
            d.credential.fields.is_empty(),
            matches!(d.kind, LlmProviderKind::LocalServer) && !d.compat.chat,
            "{}: credential surface disagrees with the row's kind",
            d.id
        );
    }
}

#[tokio::test]
async fn lookup_by_id_returns_known_defs_and_kinds() {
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

    // The required account_id is enforced, not merely declared.
    for account_id in [None, Some("   "), Some("acct/../../evil")] {
        let mut config = cfg(Some("cf-token"), None);
        if let Some(account_id) = account_id {
            config
                .extra_json
                .insert("account_id".into(), account_id.into());
        }
        let err = match build_client(cf, config) {
            Ok(_) => panic!("cloudflare must reject account_id {account_id:?}"),
            Err(e) => e,
        };
        assert!(
            matches!(
                &err,
                LlmError::InvalidConfig(m)
                    if m == "cloudflare-workers-ai: invalid or missing account_id"
            ),
            "{account_id:?}: {err:?}"
        );
    }

    // The selected providers actually speak their declared protocol: the
    // OpenAI-compatible row and the local server both reach the
    // OpenAI-compatible wire, keyless where no key is required.
    let mut server = Server::new_async().await;
    for (id, key) in [("openai", Some("sk-openai")), ("ollama", None)] {
        let d = reg.get(id).unwrap();
        let base = format!("{}/v1", server.url());
        let mock = chat_mock(&mut server, key, json!({"model": "proto-model"})).await;
        let client = build_client(d, url_config(key, &base, "proto-model")).expect("client builds");
        assert_eq!(client.id(), id);
        assert_eq!(
            answer_text(&*client, chat_request("proto-model")).await,
            "hi",
            "{id}: wire response not surfaced"
        );
        mock.assert_async().await;
    }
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

    // Declared requirements are enforced at the config boundary, and secret
    // fields stay concealed rather than echoed into diagnostics.
    let secret_key = "sk-super-secret-value";
    for d in reg.all() {
        let required_key = d.credential.requires_api_key();
        let required_url = d.credential.field("base_url").is_some_and(|f| f.required);
        let config = ProviderConfig {
            api_key: required_key.then(|| secret_key.to_owned()),
            base_url: Some("https://example.invalid/v1".to_owned()),
            model: Some("test-model".into()),
            extra_json: serde_json::Map::new(),
        };
        assert!(
            build_client(d, config.clone()).is_ok(),
            "{}: schema-declared credentials must build",
            d.id
        );

        // Each declared requirement, dropped on its own, must be rejected by
        // identity instead of building a client that later fails obscurely.
        for (required, missing) in [
            (
                required_key,
                ProviderConfig {
                    api_key: None,
                    ..config.clone()
                },
            ),
            (
                required_url,
                ProviderConfig {
                    base_url: None,
                    ..config.clone()
                },
            ),
        ] {
            if !required {
                continue;
            }
            let err = match build_client(d, missing) {
                Ok(_) => panic!("{}: build must reject the missing credential", d.id),
                Err(e) => e,
            };
            assert!(
                matches!(&err, LlmError::InvalidConfig(m) if m.starts_with(&format!("{}: ", d.id))),
                "{}: {err:?}",
                d.id
            );
            assert!(
                !format!("{err:?}").contains(secret_key),
                "{}: secret leaked into {err:?}",
                d.id
            );
        }

        // Only the API key is a secret; nothing else may be flagged secret.
        for f in d.credential.fields {
            assert!(
                !f.secret || f.key == "api_key",
                "{}: unexpected secret field {}",
                d.id,
                f.key
            );
        }
    }
}

#[tokio::test]
async fn compat_flags_chat_wire_rows_vs_stub_rows() {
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
        // The refusal explains itself and names the row it refused.
        let client = build_client(reg.get(id).unwrap(), ProviderConfig::default()).unwrap();
        for err in [
            client.models().await.err(),
            client.stream(chat_request("test-model")).await.err(),
        ] {
            match err {
                Some(LlmError::UnsupportedProvider(msg)) => assert!(
                    msg.starts_with(&format!("{id}: ")) && msg.len() > id.len() + 2,
                    "{id}: explanation must name {id} and say why, got {msg:?}"
                ),
                other => panic!("{id}: expected an explained UnsupportedProvider, got {other:?}"),
            }
        }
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

    // Advertised capabilities are execution-backed, not just labels: for a
    // wired row the tool schema reaches the wire, the models endpoint answers,
    // and the stream delivers the reply.
    let mut server = Server::new_async().await;
    let base = format!("{}/v1", server.url());
    let tools = vec![ToolSpec::new(
        "lookup",
        "look up a fact",
        r#"{"type":"object","properties":{}}"#,
    )];
    let chat_mock = chat_mock(
        &mut server,
        Some("sk-wire"),
        json!({
            "model": "wire-model",
            "tools": [{
                "type": "function",
                "function": {"name": "lookup", "description": "look up a fact"},
            }],
        }),
    )
    .await;
    let models_mock = server
        .mock("GET", "/v1/models")
        .match_header("authorization", "Bearer sk-wire")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"object":"list","data":[{"id":"wire-model","owned_by":"acme"}]}"#)
        .create_async()
        .await;

    let d = reg.get("openai").unwrap();
    let client = build_client(d, url_config(Some("sk-wire"), &base, "wire-model")).unwrap();
    let mut req = chat_request("wire-model");
    req.tools = tools;
    assert_eq!(answer_text(&*client, req).await, "hi");
    let listed = client.models().await.expect("models endpoint answers");
    assert_eq!(listed.len(), 1, "models listing: {listed:?}");
    assert_eq!(listed[0].id, "wire-model");
    chat_mock.assert_async().await;
    models_mock.assert_async().await;

    // The stubbed row advertises no chat, so no wire call happens at all.
    let untouched = server
        .mock("POST", "/v1/chat/completions")
        .expect(0)
        .create_async()
        .await;
    let stub = reg.get("laya-local").unwrap();
    let stub_client = build_client(stub, url_config(Some("sk-wire"), &base, "wire-model")).unwrap();
    assert!(stub_client.models().await.is_err());
    untouched.assert_async().await;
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

#[tokio::test]
async fn custom_provider_with_explicit_config_builds() {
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

    // The explicit endpoint, auth and model must reach the compatible wire.
    let mut server = Server::new_async().await;
    let endpoint = format!("{}/v1", server.url());
    let mock = chat_mock(
        &mut server,
        Some("sk-explicit"),
        json!({
            "model": "explicit-model",
            "messages": [{"role": "user", "content": "hello"}],
        }),
    )
    .await;
    let client = build_client(
        &def,
        url_config(Some("sk-explicit"), &endpoint, "explicit-model"),
    )
    .unwrap();
    assert_eq!(
        answer_text(&*client, chat_request("explicit-model")).await,
        "hi"
    );
    mock.assert_async().await;

    // ...and its required credentials are still enforced for the custom row.
    let err = match build_client(&def, cfg(None, Some(&endpoint))) {
        Ok(_) => panic!("custom row must require an api_key"),
        Err(e) => e,
    };
    assert!(
        matches!(&err, LlmError::InvalidConfig(m) if m == "custom-vendor: api_key is required"),
        "{err:?}"
    );
}
