// SPDX-License-Identifier: MIT

//! Secret-free provider validation state wire DTOs.
//!
//! Additive metadata only: a provider instance identifier, two presence flags,
//! and a one-way digest of the snapshot that was validated. No credential,
//! token, API key, raw config, path or prompt ever crosses the gateway wire —
//! same rule as [`crate::wire::ProviderInfo`] and
//! [`crate::wire::DiscordStatusReply`]. These types carry no RPC verb; they are
//! payload shapes for a future, separately-gated daemon verb.

use serde::{Deserialize, Serialize};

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
        assert!(serde_json::from_str::<ProviderValidationHash>(
            r#"{"algorithm":"sha256"}"#
        )
        .is_err());
    }
}
