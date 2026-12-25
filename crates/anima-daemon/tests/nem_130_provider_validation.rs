// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `anima-daemon::provider_validation` edge cases.
//!
//! Only the public surface of `crates/anima-daemon/src/provider_validation.rs` is
//! exercised: `config_hash`, `cached_is_configured`, `state`, `load_states`,
//! `record_validation`, `SETTINGS_KEY`, `HASH_ALGORITHM`, `CoreService::open`.
//! No live network calls; every config is hashed locally.

use anima_daemon::core::CoreService;
use anima_daemon::provider_validation::{
    cached_is_configured, config_hash, load_states, record_validation, state, HASH_ALGORITHM,
    SETTINGS_KEY,
};
use anima_types::ProviderValidationHash;
use serde_json::json;

fn core_at(dir: &tempfile::TempDir) -> CoreService {
    CoreService::open(Some(dir.path().to_path_buf()))
}

fn seed_blob(core: &CoreService, blob: &serde_json::Value) {
    anima_store::SettingsRepo::new(core.db().expect("daemon db handle"))
        .set(SETTINGS_KEY, blob)
        .expect("seed validation blob");
}

// ---- Validation hash stability ----

#[test]
fn hash_is_stable_across_identical_configs_and_sensitive_to_every_field() {
    let a = json!({ "apiKey": "sk-1", "model": "gpt-4", "nested": { "x": 1, "y": 2 } });
    // Same values, different key order: the canonical digest ignores order.
    let b = json!({ "nested": { "y": 2, "x": 1 }, "model": "gpt-4", "apiKey": "sk-1" });
    assert_eq!(config_hash(&a), config_hash(&b));

    // Any single-field change invalidates the digest, credentials included.
    let changed_model = json!({ "apiKey": "sk-1", "model": "gpt-5", "nested": { "x": 1, "y": 2 } });
    let changed_key = json!({ "apiKey": "sk-2", "model": "gpt-4", "nested": { "x": 1, "y": 2 } });
    assert_ne!(config_hash(&a), config_hash(&changed_model));
    assert_ne!(config_hash(&a), config_hash(&changed_key));
}

#[test]
fn hash_algorithm_marker_is_consistent_and_wire_shaped() {
    let hash: ProviderValidationHash = config_hash(&json!({ "apiKey": "sk-marker" }));
    assert_eq!(hash.algorithm, HASH_ALGORITHM);
    assert_eq!(hash.value.len(), 64, "SHA-256 must be 64 hex chars");
    assert!(hash.value.bytes().all(|byte| byte.is_ascii_hexdigit()));
}

// ---- Secret-free output ----

#[test]
fn record_validation_and_state_never_leak_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_at(&dir);
    let config = json!({
        "apiKey": "sk-super-secret-value",
        "accessKeyId": "AKIDSECRETVALUE",
        "appKey": "app-secret-value",
        "secret": "secret-value",
        "token": "token-value",
        "model": "gpt-4",
    });

    let recorded = record_validation(&core, "openai:*", &config, true, true, false).unwrap();
    assert_eq!(recorded.instance_id, "openai:*");
    assert_eq!(recorded.hash, config_hash(&config));

    // The returned metadata carries no credential keys or values.
    let value_text = serde_json::to_string(&recorded).unwrap();
    // The persisted blob carries no credential keys or values either.
    let saved = state(&core, "openai:*").unwrap().expect("saved state");
    assert_eq!(saved, recorded);
    let raw = anima_store::SettingsRepo::new(core.db().expect("daemon db handle"))
        .get::<serde_json::Value>(SETTINGS_KEY)
        .expect("settings read")
        .expect("validation blob exists");
    let blob_text = raw.to_string();

    for needle in [
        "sk-super-secret-value",
        "AKIDSECRETVALUE",
        "app-secret-value",
        "secret-value",
        "token-value",
    ] {
        assert!(
            !blob_text.contains(needle),
            "credential value in blob: {needle}"
        );
        assert!(
            !value_text.contains(needle),
            "credential value in reply: {needle}"
        );
    }
    let lower_blob = blob_text.to_ascii_lowercase();
    let lower_value = value_text.to_ascii_lowercase();
    for field in [
        "apikey",
        "secret",
        "token",
        "password",
        "credential",
        "authorization",
    ] {
        assert!(
            !lower_blob.contains(field),
            "credential field in blob: {field}"
        );
        assert!(
            !lower_value.contains(field),
            "credential field in reply: {field}"
        );
    }

    // Round-trip stability: state and hash are reproducible.
    let recorded2 = record_validation(&core, "openai:*", &config, true, true, false).unwrap();
    assert_eq!(recorded2.hash, recorded.hash);
    assert_eq!(recorded2.is_configured, recorded.is_configured);
    assert_eq!(recorded2.validated, recorded.validated);
    assert_eq!(recorded2.validation_bypassed, recorded.validation_bypassed);
}

// ---- Cache hit / invalidation ----

#[test]
fn cached_is_configured_hits_when_hash_matches_and_misses_on_any_change() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_at(&dir);
    let before = json!({ "apiKey": "sk-one", "model": "gpt-4" });
    let after = json!({ "apiKey": "sk-two", "model": "gpt-4" });
    record_validation(&core, "openai:*", &before, true, true, false).unwrap();

    // Cache hit on the identical config.
    assert_eq!(
        cached_is_configured(&core, "openai:*", &before, false).unwrap(),
        Some(true)
    );
    // Cache miss when any field of the config changes — credentials included.
    assert_eq!(
        cached_is_configured(&core, "openai:*", &after, false).unwrap(),
        None
    );
    // `force: true` always revalidates (miss) regardless of stored state.
    assert_eq!(
        cached_is_configured(&core, "openai:*", &before, true).unwrap(),
        None
    );

    // Re-recording against the new config restores a hit for that config.
    record_validation(&core, "openai:*", &after, false, false, false).unwrap();
    assert_eq!(
        cached_is_configured(&core, "openai:*", &after, false).unwrap(),
        Some(false)
    );
    assert_eq!(
        cached_is_configured(&core, "openai:*", &before, false).unwrap(),
        None
    );
}

#[test]
fn missing_instance_has_no_cached_decision() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_at(&dir);
    let config = json!({ "model": "m" });
    assert!(state(&core, "never-seen:*").unwrap().is_none());
    assert_eq!(
        cached_is_configured(&core, "never-seen:*", &config, false).unwrap(),
        None
    );
}

#[test]
fn load_states_keys_by_blob_map_key_preserves_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_at(&dir);
    let config = json!({ "model": "m" });

    record_validation(&core, "openai:primary", &config, true, true, false).unwrap();
    record_validation(&core, "ollama:local", &config, false, false, true).unwrap();

    let states = load_states(&core).unwrap();
    assert_eq!(states.len(), 2);
    assert!(states["openai:primary"].is_configured);
    assert!(!states["ollama:local"].is_configured);
    assert!(states["ollama:local"].validation_bypassed);

    // Updating one slot is a read-modify-write: siblings survive unchanged.
    let changed = json!({ "model": "m2" });
    record_validation(&core, "openai:primary", &changed, false, true, false).unwrap();
    let states = load_states(&core).unwrap();
    assert_eq!(states.len(), 2);
    assert_eq!(states["openai:primary"].hash, config_hash(&changed));
    assert_eq!(states["ollama:local"].hash, config_hash(&config));
    assert!(states["ollama:local"].validation_bypassed);
}

// ---- Malformed / missing credential rejection ----

#[test]
fn malformed_entries_are_skipped_by_the_typed_view_but_survive_the_raw_blob() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_at(&dir);
    let config = json!({ "model": "m" });
    let good = anima_daemon::provider_validation::ProviderValidationState {
        instance_id: "good:one".to_string(),
        is_configured: true,
        validated: true,
        validation_bypassed: false,
        hash: config_hash(&config),
        last_validated: Some(1000),
    };
    let missing_fields = json!({ "instanceId": "bad:one" });
    let wrong_types = json!({
        "instanceId": "bad:two",
        "isConfigured": "yes",
        "validated": true,
        "validationBypassed": false,
        "hash": { "algorithm": "sha256-v1", "value": "00" },
    });
    seed_blob(
        &core,
        &json!({
            "good:one": serde_json::to_value(&good).unwrap(),
            "bad:one": missing_fields.clone(),
            "bad:two": wrong_types.clone(),
        }),
    );

    let loaded = load_states(&core).unwrap();
    assert_eq!(loaded.len(), 1, "malformed entries must be skipped");
    assert_eq!(loaded["good:one"], good);
    assert!(state(&core, "bad:one").unwrap().is_none());

    // A fresh record edits the blob as raw JSON: malformed entries survive.
    record_validation(&core, "new:one", &config, false, false, true).unwrap();
    let raw = anima_store::SettingsRepo::new(core.db().expect("daemon db handle"))
        .get::<serde_json::Value>(SETTINGS_KEY)
        .expect("settings read")
        .expect("validation blob exists");
    assert_eq!(
        raw["bad:one"], missing_fields,
        "raw malformed entry preserved"
    );
    assert_eq!(raw["bad:two"], wrong_types, "raw malformed entry preserved");
    let loaded = load_states(&core).unwrap();
    assert_eq!(loaded.len(), 2);
    assert!(loaded.contains_key("new:one"));
    assert!(!loaded["new:one"].is_configured);
}

#[test]
fn unavailable_core_fails_closed_but_force_bypasses_the_read() {
    let dir = tempfile::tempdir().unwrap();
    // A directory at the db path makes `open` unavailable, not panicking.
    std::fs::create_dir_all(dir.path().join("airi.sqlite")).unwrap();
    let core = CoreService::open(Some(dir.path().to_path_buf()));
    assert!(!core.available());
    let config = json!({ "model": "m" });

    assert_eq!(load_states(&core).unwrap_err(), "core unavailable");
    assert_eq!(state(&core, "openai:*").unwrap_err(), "core unavailable");
    assert_eq!(
        cached_is_configured(&core, "openai:*", &config, false).unwrap_err(),
        "core unavailable"
    );
    assert_eq!(
        record_validation(&core, "openai:*", &config, true, true, false).unwrap_err(),
        "core unavailable"
    );
    // Force never reads the blob, so unavailability cannot fail it.
    assert_eq!(
        cached_is_configured(&core, "openai:*", &config, true).unwrap(),
        None
    );
}

#[test]
fn non_object_blob_is_an_error_for_load_state_and_cache() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_at(&dir);
    let config = json!({ "model": "m" });
    for blob in [json!([]), json!("nope"), json!(42), json!(true)] {
        seed_blob(&core, &blob);
        assert_eq!(
            load_states(&core).unwrap_err(),
            "invalid provider validation settings",
            "blob shape: {blob}"
        );
        assert_eq!(
            state(&core, "openai:*").unwrap_err(),
            "invalid provider validation settings",
            "state() must propagate, blob shape: {blob}"
        );
        assert_eq!(
            cached_is_configured(&core, "openai:*", &config, false).unwrap_err(),
            "invalid provider validation settings",
            "cached_is_configured must propagate, blob shape: {blob}"
        );
    }
}

#[test]
fn hash_distinguishes_types_array_order_and_shape_confusions() {
    let pairs = [
        (json!({ "v": true }), json!({ "v": 1 })),
        (json!({ "v": true }), json!({ "v": "true" })),
        (json!({ "v": false }), json!({ "v": null })),
        (json!({ "v": false }), json!({ "v": 0 })),
        (json!({ "v": "" }), json!({ "v": null })),
        (json!(1), json!(1.0)),
        (json!({ "t": ["a", "b"] }), json!({ "t": ["b", "a"] })),
        (json!({ "a": [1, 2] }), json!({ "a": { "0": 1, "1": 2 } })),
        (json!({}), json!([])),
        (json!({ "a": 1 }), json!({ "a": 1, "b": null })),
    ];
    for (left, right) in pairs {
        assert_ne!(
            config_hash(&left),
            config_hash(&right),
            "must differ: {left} vs {right}"
        );
    }
}

#[test]
fn parsed_and_constructed_configs_hash_identically() {
    let parsed: serde_json::Value = serde_json::from_str(
        "{ \"nested\": {\"b\": 2, \"a\": \"caf\\u00e9\"}, \"apiKey\": \"sk-\\u0065\" }",
    )
    .unwrap();
    let built = json!({
        "apiKey": "sk-e",
        "nested": { "a": "café", "b": 2 },
    });
    assert_eq!(config_hash(&parsed), config_hash(&built));

    let duplicated: serde_json::Value =
        serde_json::from_str("{\"model\":\"a\",\"model\":\"b\"}").unwrap();
    assert_eq!(
        config_hash(&duplicated),
        config_hash(&json!({ "model": "b" }))
    );
}
