// SPDX-License-Identifier: MIT
//! Deterministic integration tests for TTS client construction edge cases.
//!
//! Covers missing-credential rejection at build time across the public client
//! constructors. Uses only the public API surface; no network calls — every
//! error is raised before any HTTP request. The base_url and empty-text cases
//! are covered by `nem_115_error.rs` and `nem_131_client_common.rs`.
//!
//! `SpeechError` is module-private, so errors are asserted through their
//! `Display` representation (`to_string`).

use anima_speech::{build_tts_client, TtsProviderConfig, TTS_PROVIDER_DEFS};

fn err_msg<T, E: std::fmt::Display>(result: Result<T, E>) -> String {
    match result {
        Ok(_) => panic!("expected an error, got Ok"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn missing_api_key_rejected_at_build_for_credential_required_providers() {
    let required: Vec<String> = TTS_PROVIDER_DEFS
        .iter()
        .filter(|d| d.requires_api_key)
        .map(|d| d.id.to_string())
        .collect();

    assert!(
        !required.is_empty(),
        "expected at least one key-required provider"
    );

    for id in required {
        let cfg = TtsProviderConfig {
            id: id.clone(),
            ..Default::default()
        };
        let msg = err_msg(build_tts_client(cfg));
        assert!(
            msg.contains("API key required for speech provider"),
            "{id}: unexpected error: {msg}"
        );
        assert!(
            msg.contains(&id),
            "{id}: error does not name provider: {msg}"
        );
    }
}
