// SPDX-License-Identifier: MIT

//! Deterministic integration tests for the secret-free provider validation
//! wire DTOs, covering only the exact public exports:
//! `anima_channel::provider::ProviderValidationHash` and
//! `anima_channel::provider::ProviderValidationState`.

use anima_channel::provider::{ProviderValidationHash, ProviderValidationState};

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
fn hash_construction_and_equality() {
    let h = hash();
    assert_eq!(h.algorithm, "sha256");
    assert_eq!(h.value, "deadbeef");
    assert_eq!(h.clone(), h);

    let mut other = hash();
    other.value = "00".to_string();
    assert_ne!(other, h);
}

#[test]
fn state_construction_and_flag_independence() {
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
    assert!(json.contains("\"validated\":true"), "{json}");
    assert!(json.contains("\"validationBypassed\":false"), "{json}");
    assert!(json.contains("\"hash\":{\"algorithm\":\"sha256\",\"value\":\"deadbeef\"}"), "{json}");
    assert!(!json.contains("instance_id"), "{json}");
    assert!(!json.contains("validation_bypassed"), "{json}");
    assert!(!json.contains("validationBypassed\":true"), "{json}");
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
fn invalid_payloads_are_rejected() {
    // Missing required hash field on state.
    assert!(serde_json::from_str::<ProviderValidationState>(
        r#"{"instanceId":"p2","validated":true,"validationBypassed":false}"#
    )
    .is_err());
    // Missing required value field on hash.
    assert!(serde_json::from_str::<ProviderValidationHash>(
        r#"{"algorithm":"sha256"}"#
    )
    .is_err());
    // Missing required algorithm field on hash.
    assert!(serde_json::from_str::<ProviderValidationHash>(
        r#"{"value":"abc"}"#
    )
    .is_err());
    // Wrong type for a bool flag.
    assert!(serde_json::from_str::<ProviderValidationState>(
        r#"{"instanceId":"p2","validated":"yes","validationBypassed":false,"hash":{"algorithm":"sha256","value":"abc"}}"#
    )
    .is_err());
    // Wrong type for instance_id.
    assert!(serde_json::from_str::<ProviderValidationState>(
        r#"{"instanceId":42,"validated":true,"validationBypassed":false,"hash":{"algorithm":"sha256","value":"abc"}}"#
    )
    .is_err());
}
