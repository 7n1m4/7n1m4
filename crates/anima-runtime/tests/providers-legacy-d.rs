// SPDX-License-Identifier: MIT

//! Provider validation, composite instance identity, sticker custody and
//! fresh-store defaults exercise the real `anima-runtime` API surface.

use anima_runtime::provider_tools::{Availability, EngineState};
use anima_runtime::providers::config_hash;
use anima_runtime::voice::UstOptions;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, StickerRepo};
use anima_types::{ProviderValidationHash, ProviderValidationState};
use serde_json::{json, Value};

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

fn db(paths: &ProfilePaths) -> Database {
    std::fs::create_dir_all(&paths.data).unwrap();
    Database::open(&paths.data.join("airi.sqlite")).unwrap()
}

#[tokio::test]
async fn provider_validation_state_serde_is_camel_case_and_secret_free() {
    let state = ProviderValidationState {
        instance_id: "openai:work".into(),
        validated: true,
        validation_bypassed: false,
        hash: ProviderValidationHash {
            algorithm: "sha256-v1".into(),
            value: "00".repeat(32),
        },
    };

    let wire = serde_json::to_string(&state).unwrap();
    assert!(wire.contains("\"instanceId\":\"openai:work\""), "{wire}");
    assert!(wire.contains("\"validated\":true"), "{wire}");
    assert!(wire.contains("\"validationBypassed\":false"), "{wire}");
    assert!(
        wire.contains("\"hash\":{\"algorithm\":\"sha256-v1\",\"value\":"),
        "{wire}"
    );
    assert!(!wire.contains("instance_id"), "{wire}");
    assert!(!wire.contains("validation_bypassed"), "{wire}");

    let back: ProviderValidationState = serde_json::from_str(&wire).unwrap();
    assert_eq!(back, state);

    // Credentials never serialize into validation state: no field carries them.
    assert_eq!(state.hash.algorithm, "sha256-v1");
    assert_eq!(state.hash.value.len(), 64);
    let _ = Availability::Supported;
    let _ = EngineState::Unavailable;
}

#[tokio::test]
async fn config_hash_distinguishes_types_order_and_shapes() {
    let base = json!({ "model": "gpt-4", "retries": 3, "options": { "temperature": 0.2 } });

    // Reordered object keys must preserve the digest.
    assert_eq!(
        config_hash(&json!({ "retries": 3, "model": "gpt-4", "options": { "temperature": 0.2 } })),
        config_hash(&base)
    );

    // Every field change changes the digest.
    assert_ne!(
        config_hash(&json!({ "model": "gpt-5", "retries": 3, "options": { "temperature": 0.2 } })),
        config_hash(&base)
    );
    assert_ne!(
        config_hash(&json!({ "model": "gpt-4", "retries": 4, "options": { "temperature": 0.2 } })),
        config_hash(&base)
    );
    assert_ne!(
        config_hash(&json!({ "model": "gpt-4", "retries": 3, "options": { "temperature": 0.3 } })),
        config_hash(&base)
    );

    // Types and boundaries stay distinguishable.
    assert_ne!(
        config_hash(&json!({ "retries": 3 })),
        config_hash(&json!({ "retries": "3" }))
    );
    assert_ne!(
        config_hash(&json!({ "retries": 3 })),
        config_hash(&json!({ "retries": 3.0 }))
    );
    assert_ne!(
        config_hash(&json!({ "models": ["a", "b"] })),
        config_hash(&json!({ "models": ["b", "a"] }))
    );
    assert_ne!(
        config_hash(&json!({ "models": ["a", "b"] })),
        config_hash(&json!({ "models": { "a": "b" } }))
    );
    assert_ne!(
        config_hash(&json!({ "models": [] })),
        config_hash(&json!({ "models": {} }))
    );
    assert_ne!(
        config_hash(&json!({ "model": null })),
        config_hash(&json!({ "model": "gpt-4" })),
        "added null field changes the digest"
    );

    // Duplicate object keys resolve to the final parsed value.
    let dup = serde_json::from_str::<Value>(r#"{"model": "gpt-4", "model": "gpt-5"}"#).unwrap();
    assert_eq!(config_hash(&dup), config_hash(&json!({ "model": "gpt-5" })));
}

#[tokio::test]
async fn sticker_repository_round_trips_bytes_and_reports_false_deletion() {
    let (_directory, paths) = profile();
    let database = db(&paths);
    let repo = StickerRepo::new(database);

    assert!(repo.list().unwrap().is_empty());

    let original = *b"\x89PNG\r\n\x1a\n";
    repo.put(
        "stk-1",
        "First",
        &original,
        Some("Lbl"),
        Some("card-a"),
        Some("image/png"),
    )
    .unwrap();
    let stored = repo.get("stk-1").unwrap().unwrap();
    assert_eq!(stored.data, original);
    assert_eq!(stored.label.as_deref(), Some("Lbl"));
    assert_eq!(stored.character_id.as_deref(), Some("card-a"));
    assert_eq!(stored.mime_type.as_deref(), Some("image/png"));

    let replacement = b"\x01\x02\x03\x04\x05";
    repo.put(
        "stk-1",
        "Second",
        replacement,
        Some("Lbl2"),
        Some("card-b"),
        Some("image/jpeg"),
    )
    .unwrap();
    let replaced = repo.get("stk-1").unwrap().unwrap();
    assert_eq!(replaced.data, replacement);
    assert_eq!(replaced.name, "Second");
    assert_eq!(replaced.label.as_deref(), Some("Lbl2"));
    assert_eq!(replaced.character_id.as_deref(), Some("card-b"));
    assert_eq!(replaced.mime_type.as_deref(), Some("image/jpeg"));
    let listed = repo.list().unwrap();
    assert_eq!(listed.len(), 1, "replacement keeps one entry");
    assert_eq!(listed[0].id, "stk-1");
    assert!(repo.get("missing").unwrap().is_none());

    assert!(repo.delete("stk-1").unwrap());
    assert!(
        !repo.delete("stk-1").unwrap(),
        "repeat deletion reports false"
    );
    assert!(repo.list().unwrap().is_empty());
}

#[tokio::test]
async fn fresh_runtime_lists_no_providers() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert!(
        handle.providers().await.unwrap().is_empty(),
        "a fresh store lists no providers"
    );
    assert!(
        !handle.delete_provider("openai", "").await.unwrap(),
        "deleting an unknown provider reports false"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn composite_instance_resolves_specific_named_instance_and_stays_secret_free() {
    let (_directory, paths) = profile();
    let database = db(&paths);
    let repo = anima_store::ProviderRepo::new(database.clone());
    repo.upsert_instance(&anima_store::StoredProvider {
        id: "openai".into(),
        kind: anima_store::ProviderKind::OpenAiCompatible,
        config: json!({ "model": "primary-model", "apiKey": "sk-primary" }),
        enabled: true,
        updated_at: 0,
        instance_id: "".into(),
        label: String::new(),
        is_primary: true,
    })
    .unwrap();
    repo.upsert_instance(&anima_store::StoredProvider {
        id: "openai".into(),
        kind: anima_store::ProviderKind::OpenAiCompatible,
        config: json!({ "model": "prod-model", "apiKey": "sk-prod" }),
        enabled: true,
        updated_at: 0,
        instance_id: "prod".into(),
        label: String::new(),
        is_primary: false,
    })
    .unwrap();

    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();

    let named = handle
        .provider_account("openai", "prod")
        .await
        .unwrap()
        .expect("named instance");
    assert_eq!(named.model.as_deref(), Some("prod-model"));
    assert!(
        !format!("{named:?}").contains("sk-prod"),
        "named instance account hides its credential"
    );

    // A missing named instance must not fall back to the family default.
    assert!(handle
        .provider_account("openai", "staging")
        .await
        .unwrap()
        .is_none());

    let default = handle
        .provider_account("openai", "")
        .await
        .unwrap()
        .expect("default instance");
    assert_eq!(default.model.as_deref(), Some("primary-model"));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let _ = database;
}

#[tokio::test]
async fn ust_options_ust_section_keys_round_trip() {
    use anima_core::settings::SpeechSettings;

    let profile = SpeechSettings {
        active_provider: "piper-local".into(),
        voice: "alloy".into(),
        voice_profiles: vec![json!({
            "baseVoice": "alloy",
            "baseProvider": "piper-local",
            "ust": { "enabled": true, "asterisks": "flatten", "squareBrackets": "mute" }
        })],
        ..SpeechSettings::default()
    };
    let options = UstOptions::from_settings(&profile);
    assert_eq!(
        options.asterisks,
        Some(anima_runtime::voice::BracketAction::Flatten)
    );
    assert_eq!(
        options.square_brackets,
        Some(anima_runtime::voice::BracketAction::Mute)
    );
    let _ = profile;
    let _ = options;
}
