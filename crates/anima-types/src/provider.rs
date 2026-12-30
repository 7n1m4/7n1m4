// SPDX-License-Identifier: MIT

//! Secret-free provider values shared across application boundaries.
//!
//! These values contain only public metadata, secret-redacted config, or a
//! one-way fingerprint of a configuration snapshot. They never contain
//! credentials, tokens, raw configuration, paths or prompts.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Lists configured LLM providers (metadata only, no secrets).
///
/// The API key is never included in this reply; it is write-only through the
/// provider configuration operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersListReply {
    /// List of provider metadata (no secrets).
    pub providers: Vec<ProviderInfo>,
}

/// Provider metadata (no secrets).
///
/// `config` is the secret-redacted stored config: secret-shaped keys are
/// dropped, matching `providers.get_instance` policy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    /// Provider identifier (e.g. `openai`, `llama-cpp-local`).
    pub id: String,
    /// Provider kind tag (`openai`, `llama-cpp`, etc.).
    pub kind: String,
    /// Model name (empty string if not configured).
    pub model: String,
    /// Base URL (empty string if using default).
    pub base_url: String,
    /// Whether this provider is active.
    pub enabled: bool,
    /// Unix milliseconds of last update.
    pub updated_at: i64,
    /// Instance id, if any (legacy rows project `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    /// Human-readable label, if any (legacy rows project `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Whether this instance is the primary one.
    #[serde(default)]
    pub is_primary: bool,
    /// Secret-redacted stored config. Credential-shaped keys are absent.
    #[serde(default)]
    pub config: Value,
}

/// Full metadata for one provider instance (secret-redacted config).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInstanceInfo {
    /// Provider identifier (e.g. `openai`).
    pub id: String,
    /// Stored provider kind tag (`open-ai-compatible`, `anthropic`, ...).
    pub kind: String,
    /// Secret-redacted stored config. Secret-shaped keys are absent.
    pub config: Value,
    /// Whether this instance is enabled.
    pub enabled: bool,
    /// Unix milliseconds of last update.
    pub updated_at: i64,
    /// Instance id within the provider (empty string for the legacy row).
    pub instance_id: String,
    /// Human-readable label (empty string when unset).
    pub label: String,
    /// Whether this instance is the primary one for its provider id.
    #[serde(default)]
    pub is_primary: bool,
}

/// Secret-free result of a provider validation request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersValidateReply {
    /// Whether the effective config validates.
    pub valid: bool,
    /// Human-readable failure reason (empty when valid); never contains a credential.
    pub reason: String,
    /// Whether required credential fields are present (presence only).
    pub has_credentials: bool,
    /// Whether the verdict came from the config-hash cache (no re-probe).
    pub cached: bool,
}

/// One voice in a provider-voices reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderVoiceInfo {
    /// Voice identifier the TTS call expects.
    pub id: String,
    /// Human-readable voice name.
    pub name: String,
    /// Owning speech provider id.
    pub provider: String,
    /// Short description, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Gender label (`female`/`male`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gender: Option<String>,
    /// Compatible model ids, when the provider scopes voices to models.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compatible_models: Vec<String>,
    /// BCP-47-ish `{code,title}` language tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<ProviderVoiceLanguage>,
}

/// Language tag on a [`ProviderVoiceInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderVoiceLanguage {
    /// Language code (e.g. `en-US`).
    pub code: String,
    /// Human-readable language title.
    pub title: String,
}

/// Secret-free provider-voices reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersVoicesReply {
    /// Speech provider id the voices belong to.
    pub provider: String,
    /// Discovered voices (empty for providers with no daemon-side catalog).
    pub voices: Vec<ProviderVoiceInfo>,
}

/// Static capability metadata for a provider definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersCapabilitiesReply {
    /// Provider definition id (`openai`, `kokoro-local`, ...).
    pub provider_id: String,
    /// Registry label, when the definition is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Category: `chat`, `speech`, `transcription`, ... (first match wins).
    pub category: String,
    /// Capability tasks (`chat`, `text-to-speech`, ...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<String>,
    /// Whether the provider can serve chat via a wired daemon client.
    #[serde(default)]
    pub chat: bool,
    /// Whether streaming (SSE) responses are supported.
    #[serde(default)]
    pub streaming: bool,
    /// Whether the wire accepts a `tools` parameter.
    #[serde(default)]
    pub tools: bool,
    /// Whether a models list endpoint exists.
    #[serde(default)]
    pub models_endpoint: bool,
    /// Whether `speech.synthesize` admits this provider id today.
    #[serde(default)]
    pub speech_synthesize: bool,
    /// Whether an API key is required (LLM credential schema / speech def).
    #[serde(default)]
    pub requires_api_key: bool,
    /// Default base URL from the definition, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Default model id from the definition, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
}

/// Reply describing a loaded provider model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersLoadModelReply {
    /// Composite `providerId:instanceId` (or bare provider id) that loaded.
    pub provider_id: String,
    /// Whether the daemon owns a live local-engine handle for this instance.
    pub loaded: bool,
    /// Honest note: client-side adapters (`loaded: false`) stay on-device.
    pub note: String,
}

/// Curated provider catalog metadata, with opaque catalog data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersCatalogReply {
    /// Catalog version string (e.g. `2026.11.07.3db98c`).
    pub version: String,
    /// Generation timestamp from the bundled catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<String>,
    /// Tier label (`monthly`, ...), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// Section counts object, verbatim.
    pub counts: Value,
    /// Platform rows, verbatim.
    pub platforms: Value,
    /// Model rows, verbatim.
    pub models: Value,
    /// Quirk rows, verbatim.
    pub quirks: Value,
    /// Embedding rows, verbatim (empty array when absent).
    pub embeddings: Value,
    /// Transcription model rows, verbatim (empty array when absent).
    pub transcription_models: Value,
    /// Video model rows, verbatim (empty array when absent).
    pub video_models: Value,
    /// Search engine rows, verbatim (empty array when absent).
    pub search_engines: Value,
    /// Decision model rows, verbatim (empty array when absent).
    pub decision_models: Value,
}

/// Live provider registry metadata, carried as an opaque JSON value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersRegistryReply {
    /// Registry schema version (bumped on envelope changes only).
    pub version: u32,
    /// Provider entries as JSON metadata, with no credentials.
    pub providers: Value,
}

/// Model metadata returned by a provider's model listing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelInfo {
    /// Model identifier (e.g. `gpt-4o`).
    pub id: String,
    /// Owning organization, if reported by the provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
    /// Human-readable name, when the upstream reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Description, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Capability tags (e.g. `vision`, `tools`), when known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// Context window length in tokens, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_length: Option<i64>,
}

/// Reply listing models for one provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersModelsReply {
    /// Provider identifier the models belong to.
    pub provider_id: String,
    /// Available models.
    pub models: Vec<ProviderModelInfo>,
}

/// Reply describing a disposed provider model instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersDisposeReply {
    /// Composite `providerId:instanceId` (or bare provider id) disposed.
    pub provider_id: String,
    /// Whether a daemon-held handle was actually released.
    pub disposed: bool,
    /// Honest note: client-side adapters (`disposed: false`) stay on-device.
    pub note: String,
}

/// One-way fingerprint metadata for the configuration snapshot a validation
/// ran against. The digest cannot reveal its input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderValidationHash {
    /// Digest algorithm tag (e.g. `sha256`), never the input material.
    pub algorithm: String,
    /// Hex-encoded digest of the validation input; not reversible.
    pub value: String,
}

/// Secret-free validation state for one configured provider instance.
///
/// The two flags describe presence of a recorded validation result, not the
/// credential itself. `validation_bypassed` means the operator deliberately
/// skipped validation; `validated` means the hashed snapshot passed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderValidationState {
    /// Stable provider instance identifier. Not a credential.
    pub instance_id: String,
    /// Whether validation succeeded on the hashed snapshot.
    pub validated: bool,
    /// Whether validation was deliberately bypassed by the operator.
    pub validation_bypassed: bool,
    /// Digest of the snapshot that produced this state.
    pub hash: ProviderValidationHash,
}

#[cfg(test)]
mod tdd_w122_tests {
    use super::*;

    fn hash() -> ProviderValidationHash {
        ProviderValidationHash {
            algorithm: "sha256".to_string(),
            value: "deadbeef".to_string(),
        }
    }

    fn state() -> ProviderValidationState {
        ProviderValidationState {
            instance_id: "prov-1".to_string(),
            validated: true,
            validation_bypassed: false,
            hash: hash(),
        }
    }

    #[test]
    fn hash_construction_and_clone_equality() {
        let h = hash();
        assert_eq!(h.algorithm, "sha256");
        assert_eq!(h.value, "deadbeef");
        assert_eq!(h.clone(), h);
        let mut other = hash();
        other.value = "00".to_string();
        assert_ne!(other, h);
    }

    #[test]
    fn state_stores_both_flags_independently() {
        let s = state();
        assert_eq!(s.instance_id, "prov-1");
        assert!(s.validated);
        assert!(!s.validation_bypassed);
        let bypassed = ProviderValidationState {
            validated: false,
            validation_bypassed: true,
            ..state()
        };
        assert!(!bypassed.validated && bypassed.validation_bypassed);
        assert_ne!(bypassed, s);
    }

    #[test]
    fn state_serde_uses_camel_case_wire_keys() {
        let json = serde_json::to_string(&state()).unwrap();
        assert!(json.contains("\"instanceId\":\"prov-1\""), "{json}");
        assert!(json.contains("\"validationBypassed\":false"), "{json}");
        assert!(json.contains("\"algorithm\":\"sha256\""), "{json}");
        assert!(json.contains("\"value\":\"deadbeef\""), "{json}");
        assert!(!json.contains("instance_id"), "{json}");
        assert!(!json.contains("validation_bypassed"), "{json}");
    }

    #[test]
    fn state_and_hash_roundtrip_through_json() {
        let s = state();
        let back: ProviderValidationState =
            serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        let h = hash();
        let h_back: ProviderValidationHash =
            serde_json::from_str(&serde_json::to_string(&h).unwrap()).unwrap();
        assert_eq!(h_back, h);

        let expected_state = serde_json::json!({
            "instanceId": "prov-1",
            "validated": true,
            "validationBypassed": false,
            "hash": {"algorithm": "sha256", "value": "deadbeef"}
        });
        let expected_hash = serde_json::json!({"algorithm": "sha256", "value": "deadbeef"});
        assert_eq!(serde_json::to_value(&s).unwrap(), expected_state);
        assert_eq!(serde_json::to_value(&h).unwrap(), expected_hash);

        let decoded: ProviderValidationHash = serde_json::from_value(expected_hash).unwrap();
        assert_eq!(decoded.algorithm, "sha256");
        assert_eq!(decoded.value, "deadbeef");

        let stored = serde_json::json!({
            "instanceId": "prov-1",
            "validated": true,
            "validationBypassed": false,
            "hash": {"algorithm": "sha256", "value": "deadbeef"},
            "lastValidated": 1_700_000_000_000_i64
        });
        let restored: ProviderValidationState = serde_json::from_value(stored).unwrap();
        assert_eq!(restored, s);
    }

    #[test]
    fn state_deserializes_from_exact_wire_payload() {
        let wire = r#"{"instanceId":"p2","validated":false,"validationBypassed":true,"hash":{"algorithm":"sha256","value":"abc"}}"#;
        let s: ProviderValidationState = serde_json::from_str(wire).unwrap();
        assert_eq!(s.instance_id, "p2");
        assert!(!s.validated && s.validation_bypassed);
        assert_eq!(s.hash.algorithm, "sha256");
        assert_eq!(s.hash.value, "abc");
    }

    #[test]
    fn state_missing_required_field_is_rejected() {
        assert!(serde_json::from_str::<ProviderValidationState>(
            r#"{"instanceId":"p2","validated":true,"validationBypassed":false}"#
        )
        .is_err());
        assert!(
            serde_json::from_str::<ProviderValidationHash>(r#"{"algorithm":"sha256"}"#).is_err()
        );
    }
}
