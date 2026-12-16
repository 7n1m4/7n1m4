// SPDX-License-Identifier: MIT

//! Deterministic integration tests for edge cases of `anima-llm::registry`.
//!
//! Tests only exact public exports: [`ProviderRegistry`], [`PROVIDER_DEFS`],
//! [`ProviderDef`], [`CompatFlags`], [`CredentialSchema`], [`CredentialField`],
//! [`LlmProviderKind`], [`ProviderConfig`].

use anima_llm::{
    CredentialSchema, LlmProviderKind, ProviderConfig, ProviderDef, ProviderRegistry,
    PROVIDER_DEFS,
};

fn known_provider<'a>(registry: &'a ProviderRegistry, id: &str) -> &'a ProviderDef {
    registry.get(id).unwrap_or_else(|| panic!("provider {id} missing from catalog"))
}

#[test]
fn lookup_by_id_alias_and_case_sensitive_miss() {
    let registry = ProviderRegistry::new();

    // Canonical ids resolve.
    let openai = known_provider(&registry, "openai");
    assert_eq!(openai.kind, LlmProviderKind::OpenAiCompatible);
    assert_eq!(openai.base_url, Some("https://api.openai.com/v1"));

    // Alias rows resolve by their own id and carry alias_of.
    let foundry = known_provider(&registry, "azure-ai-foundry");
    assert_eq!(foundry.alias_of, Some("azure-openai"));
    assert_ne!(foundry.id, foundry.alias_of.unwrap());

    let canon = known_provider(&registry, foundry.alias_of.unwrap());
    assert!(canon.alias_of.is_none(), "alias chain via azure-ai-foundry");

    // Case-sensitive exact matching: no casing folds.
    assert!(registry.get("OpenAI").is_none());
    assert!(registry.get("OPENAI").is_none());
    assert!(registry.get("Anthropic").is_none());
    assert!(registry.get("unknown-provider").is_none());
    assert!(registry.get("").is_none());
}

#[test]
fn catalog_ids_unique_nonempty_match_len_and_all() {
    let registry = ProviderRegistry::new();

    assert_eq!(registry.len(), PROVIDER_DEFS.len());
    assert_eq!(registry.all().len(), registry.len());
    assert!(!registry.is_empty());

    let ids: Vec<&str> = registry.ids().collect();
    assert_eq!(ids.len(), registry.len());
    for id in &ids {
        assert!(!id.is_empty(), "empty provider id");
        assert!(registry.get(id).is_some(), "id {id} not resolvable");
    }

    // No duplicates across the whole catalog.
    for (i, id) in ids.iter().enumerate() {
        let rest = &ids[i + 1..];
        assert!(!rest.contains(id), "duplicate provider id {id}");
    }
}

#[test]
fn every_alias_target_exists_and_is_canonical() {
    let registry = ProviderRegistry::new();

    for def in registry.all() {
        if let Some(target) = def.alias_of {
            let target_def = known_provider(&registry, target);
            assert_ne!(target_def.id, def.id);
            assert!(
                target_def.alias_of.is_none(),
                "alias chain through {} -> {}",
                def.id,
                target
            );
            // Alias and canonical share kind + credential schema.
            assert_eq!(target_def.kind, def.kind);
            assert_eq!(
                target_def.credential.fields.len(),
                def.credential.fields.len()
            );
        }
    }

    // Canonical rows carry no alias_of.
    for def in registry.all() {
        if def.alias_of.is_some() {
            continue;
        }
        // Spot-check two canonical rows.
        if def.id == "openai" || def.id == "azure-openai" || def.id == "byteplus" {
            assert!(def.alias_of.is_none());
        }
    }
}

#[test]
fn credential_metadata_invariants_per_provider_kind() {
    let registry = ProviderRegistry::new();

    // OpenAI-compatible: api_key required + secret, model required, base_url optional.
    let openai_schema = known_provider(&registry, "openai").credential;
    assert!(openai_schema.requires_api_key());
    assert!(openai_schema.field("api_key").unwrap().secret);
    assert!(openai_schema.field("api_key").unwrap().required);
    assert!(!openai_schema.field("base_url").unwrap().required);
    assert!(openai_schema.field("model").unwrap().required);
    assert!(openai_schema.field("account_id").is_none());

    // OpenAI Compatible (generic): base_url required too.
    let generic = known_provider(&registry, "openai-compatible");
    assert!(generic.base_url.is_none());
    assert!(generic.credential.field("base_url").unwrap().required);

    // Local servers do not require an api key; pollinations is keyless.
    assert!(!known_provider(&registry, "ollama").credential.requires_api_key());
    assert!(!known_provider(&registry, "pollinations").credential.requires_api_key());
    assert!(CredentialSchema::local_engine().fields.is_empty());
    assert!(!CredentialSchema::local_engine().requires_api_key());

    // Bedrock has secret AWS credential fields.
    let bedrock = known_provider(&registry, "amazon-bedrock");
    assert!(bedrock
        .credential
        .field("aws_secret_access_key")
        .unwrap()
        .secret);
    assert!(bedrock.credential.field("region").unwrap().required);

    // Cloudflare account_id required.
    let cf = known_provider(&registry, "cloudflare-workers-ai");
    assert!(cf.credential.field("account_id").unwrap().required);

    // ProviderConfig default is empty; optional fields stay None.
    let config = ProviderConfig::default();
    assert!(config.api_key.is_none());
    assert!(config.base_url.is_none());
    assert!(config.model.is_none());
    assert!(config.extra_json.is_empty());
}

#[test]
fn compat_flags_invariants_chat_no_chat_and_notes() {
    let registry = ProviderRegistry::new();

    // Wired OpenAI-compatible row: full capability set.
    let openai = known_provider(&registry, "openai");
    assert!(openai.compat.chat);
    assert!(openai.compat.streaming);
    assert!(openai.compat.tools);
    assert!(openai.compat.models_endpoint);
    assert!(openai.compat.note.is_none());

    // Chat:false rows carry explanatory notes (except the native llama row).
    let bedrock = known_provider(&registry, "amazon-bedrock");
    assert!(!bedrock.compat.chat);
    assert!(bedrock.compat.note.is_some());

    let typesafe = known_provider(&registry, "typesafe-ai");
    assert!(!typesafe.compat.chat);
    assert!(typesafe.compat.note.is_some());

    // llama-cpp-local: streaming native, no tools/models endpoint, note present.
    let llama = known_provider(&registry, "llama-cpp-local");
    assert!(!llama.compat.chat);
    assert!(llama.compat.streaming);
    assert!(!llama.compat.tools);
    assert!(!llama.compat.models_endpoint);
    assert!(llama.compat.note.is_some());

    // Global invariant: every chat:false row has a note.
    for def in registry.all() {
        if !def.compat.chat {
            assert!(
                def.compat.note.is_some(),
                "chat:false row {} lacks compat note",
                def.id
            );
        }
    }
}

#[test]
fn distinct_provider_kinds_in_catalog() {
    let registry = ProviderRegistry::new();

    let kinds_seen: Vec<LlmProviderKind> = registry.all().iter().map(|d| d.kind).collect();
    assert!(
        kinds_seen.contains(&LlmProviderKind::OpenAiCompatible),
        "OpenAiCompatible rows missing"
    );
    assert!(
        kinds_seen.contains(&LlmProviderKind::Anthropic),
        "Anthropic rows missing"
    );
    assert!(
        kinds_seen.contains(&LlmProviderKind::GoogleGemini),
        "GoogleGemini rows missing"
    );
    assert!(
        kinds_seen.contains(&LlmProviderKind::AwsBedrock),
        "AwsBedrock rows missing"
    );
    assert!(
        kinds_seen.contains(&LlmProviderKind::LocalServer),
        "LocalServer rows missing"
    );
}
