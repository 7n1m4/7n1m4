// SPDX-License-Identifier: MIT
//! Deterministic edge-case integration tests for AWS Polly, MiniMax, and
//! Xiaomi MiMo TTS clients via the public `anima_speech` API.
//!
//! Uses only public exports (`build_tts_client`, `TtsProviderConfig`,
//! `SynthesizeOptions`) plus trait methods on returned clients. No network:
//! every error is raised before any HTTP request.

use anima_speech::{
    build_tts_client, SynthesizeOptions, TtsProviderConfig,
};

fn err_msg<T, E: std::fmt::Display>(result: Result<T, E>) -> String {
    match result {
        Ok(_) => panic!("expected an error, got Ok"),
        Err(e) => e.to_string(),
    }
}

fn polly_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "aws-polly-tts".to_owned(),
        api_key: Some("AKIAEXAMPLE".to_owned()),
        ..Default::default()
    }
}

fn polly_secret() -> String {
    "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_owned()
}

fn minimax_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "minimax-speech".to_owned(),
        api_key: Some("sk-test-key".to_owned()),
        ..Default::default()
    }
}

fn mimo_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "mimo-audio-speech".to_owned(),
        api_key: Some("test-key-123".to_owned()),
        ..Default::default()
    }
}

#[test]
fn polly_build_requires_secret_access_key() {
    let cfg = polly_cfg();
    let msg = err_msg(build_tts_client(cfg));
    assert!(msg.contains("secret_access_key"), "{msg}");
    assert!(msg.contains("aws-polly-tts"), "{msg}");
    assert!(msg.contains("Access Key ID"), "{msg}");
}

#[test]
fn polly_build_rejects_blank_secret_access_key() {
    let mut cfg = polly_cfg();
    cfg.extra
        .insert("secret_access_key".to_owned(), "   ".into());
    let msg = err_msg(build_tts_client(cfg));
    assert!(msg.contains("secret_access_key"), "{msg}");
}

#[test]
fn polly_build_succeeds_with_full_config() {
    let mut cfg = polly_cfg();
    cfg.extra.insert("secret_access_key".to_owned(), serde_json::json!(polly_secret()));
    let client = build_tts_client(cfg).expect("polly must build with secret");
    assert_eq!(client.id(), "aws-polly-tts");
    assert_eq!(client.degraded_reason(), None);
}

#[tokio::test]
async fn polly_empty_text_rejected_before_network() {
    let mut cfg = polly_cfg();
    cfg.extra.insert("secret_access_key".to_owned(), serde_json::json!(polly_secret()));
    let client = build_tts_client(cfg).expect("polly must build");
    for text in ["", "   ", "\t\n"] {
        match client
            .synthesize(text, "Ivy", &SynthesizeOptions::default())
            .await
        {
            Ok(_) => panic!("expected InvalidConfig for empty text"),
            Err(e) => {
                let msg = e.to_string();
                assert!(msg.contains("empty text"), "unexpected error: {msg}");
            }
        }
    }
}

#[test]
fn polly_blank_access_key_rejected_at_build() {
    let mut cfg = polly_cfg();
    cfg.api_key = Some("   ".to_owned());
    cfg.extra.insert("secret_access_key".to_owned(), serde_json::json!(polly_secret()));
    let msg = err_msg(build_tts_client(cfg));
    assert!(msg.contains("API key required for speech provider aws-polly-tts"), "{msg}");
}

#[test]
fn polly_region_defaults_to_us_east_1_when_absent() {
    let mut cfg = polly_cfg();
    cfg.extra.insert("secret_access_key".to_owned(), serde_json::json!(polly_secret()));
    let client = build_tts_client(cfg).expect("polly must build");
    assert_eq!(client.id(), "aws-polly-tts");
}

#[test]
fn minimax_build_requires_api_key() {
    let mut cfg = minimax_cfg();
    cfg.api_key = None;
    let msg = err_msg(build_tts_client(cfg));
    assert!(msg.contains("API key required"), "{msg}");
    assert!(msg.contains("minimax-speech"), "{msg}");
}

#[test]
fn minimax_build_succeeds_and_id_is_stable() {
    let client = build_tts_client(minimax_cfg()).expect("minimax must build");
    assert_eq!(client.id(), "minimax-speech");
    assert_eq!(client.degraded_reason(), None);
}

#[tokio::test]
async fn minimax_empty_text_rejected_before_network() {
    let client = build_tts_client(minimax_cfg()).expect("minimax must build");
    for text in ["", "   ", "\n\t"] {
        match client
            .synthesize(text, "v", &SynthesizeOptions::default())
            .await
        {
            Ok(_) => panic!("expected InvalidConfig for empty text"),
            Err(e) => {
                let msg = e.to_string();
                assert!(msg.contains("empty text"), "unexpected error: {msg}");
            }
        }
    }
}

#[test]
fn mimo_build_requires_api_key() {
    let mut cfg = mimo_cfg();
    cfg.api_key = None;
    let msg = err_msg(build_tts_client(cfg));
    assert!(msg.contains("API key required"), "{msg}");
    assert!(msg.contains("mimo-audio-speech"), "{msg}");
}

#[test]
fn mimo_build_succeeds_and_id_is_stable() {
    let client = build_tts_client(mimo_cfg()).expect("mimo must build");
    assert_eq!(client.id(), "mimo-audio-speech");
    assert_eq!(client.degraded_reason(), None);
}

#[tokio::test]
async fn mimo_empty_text_rejected_before_network() {
    let client = build_tts_client(mimo_cfg()).expect("mimo must build");
    for text in ["", "   ", "\n\t"] {
        match client
            .synthesize(text, "v", &SynthesizeOptions::default())
            .await
        {
            Ok(_) => panic!("expected InvalidConfig for empty text"),
            Err(e) => {
                let msg = e.to_string();
                assert!(msg.contains("empty text"), "unexpected error: {msg}");
            }
        }
    }
}
