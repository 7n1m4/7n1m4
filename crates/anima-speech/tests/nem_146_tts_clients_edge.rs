// SPDX-License-Identifier: MIT
//! Deterministic integration tests for TTS client construction edge cases.
//!
//! Covers missing-credential rejection at build time, empty-text rejection at
//! synthesize time, and base_url validation across the public client
//! constructors. Uses only the public API surface; no network calls — every
//! error is raised before any HTTP request.
//!
//! `SpeechError` is module-private, so errors are asserted through their
//! `Display` representation (`to_string`).

use anima_speech::{
    build_tts_client, SynthesizeOptions, TtsProviderConfig, TTS_PROVIDER_DEFS,
};
use serde_json::json;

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

    assert!(!required.is_empty(), "expected at least one key-required provider");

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
        assert!(msg.contains(&id), "{id}: error does not name provider: {msg}");
    }
}

#[test]
fn missing_base_url_rejected_for_openai_compatible() {
    let cfg = TtsProviderConfig {
        id: "openai-compatible-audio-speech".to_owned(),
        ..Default::default()
    };

    let msg = err_msg(build_tts_client(cfg.clone()));
    assert!(
        msg.contains("base_url required for openai-compatible-audio-speech"),
        "unexpected error: {msg}"
    );

    let cfg = TtsProviderConfig {
        id: "openai-compatible-audio-speech".to_owned(),
        base_url: Some("http://127.0.0.1:9/v1/".to_owned()),
        ..Default::default()
    };
    let client = build_tts_client(cfg).expect("builds once base_url supplied");
    assert_eq!(client.id(), "openai-compatible-audio-speech");
}

#[tokio::test]
async fn empty_text_rejected_at_synthesize_for_openai() {
    let cfg = TtsProviderConfig {
        id: "openai-audio-speech".to_owned(),
        api_key: Some("sk-test".to_owned()),
        ..Default::default()
    };
    let client = build_tts_client(cfg).expect("build openai client");

    match client
        .synthesize("   ", "", &SynthesizeOptions::default())
        .await
    {
        Ok(_) => panic!("expected error for empty text, got Ok"),
        Err(e) => {
            let msg = e.to_string();
            assert!(msg.contains("empty text"), "unexpected error: {msg}");
        }
    }
}

#[tokio::test]
async fn empty_text_rejected_at_synthesize_for_elevenlabs() {
    let cfg = TtsProviderConfig {
        id: "elevenlabs".to_owned(),
        api_key: Some("sk-test".to_owned()),
        ..Default::default()
    };
    let client = build_tts_client(cfg).expect("build elevenlabs client");

    match client
        .synthesize("   ", "", &SynthesizeOptions::default())
        .await
    {
        Ok(_) => panic!("expected error for empty text, got Ok"),
        Err(e) => {
            let msg = e.to_string();
            assert!(msg.contains("empty text"), "unexpected error: {msg}");
        }
    }
}

#[tokio::test]
async fn empty_text_rejected_at_synthesize_for_gemini() {
    let cfg = TtsProviderConfig {
        id: "google-gemini-audio-speech".to_owned(),
        api_key: Some("sk-test".to_owned()),
        ..Default::default()
    };
    let client = build_tts_client(cfg).expect("build gemini client");

    match client
        .synthesize("   ", "", &SynthesizeOptions::default())
        .await
    {
        Ok(_) => panic!("expected error for empty text, got Ok"),
        Err(e) => {
            let msg = e.to_string();
            assert!(msg.contains("missing input text"), "unexpected error: {msg}");
        }
    }
}

#[tokio::test]
async fn empty_text_rejected_at_synthesize_for_polly() {
    let mut cfg = TtsProviderConfig {
        id: "aws-polly-tts".to_owned(),
        api_key: Some("AKIDEXAMPLE".to_owned()),
        ..Default::default()
    };
    cfg.extra
        .insert("secret_access_key".to_owned(), json!("test-secret"));
    let client = build_tts_client(cfg).expect("build polly client");

    match client
        .synthesize("   ", "", &SynthesizeOptions::default())
        .await
    {
        Ok(_) => panic!("expected error for empty text, got Ok"),
        Err(e) => {
            let msg = e.to_string();
            assert!(msg.contains("empty text"), "unexpected error: {msg}");
        }
    }
}
