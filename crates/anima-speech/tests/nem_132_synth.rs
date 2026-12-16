// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `SpeechSynthesizer` trait dispatch
//! through `build_tts_client`.
//!
//! Covers unknown provider rejection, missing-credential rejection,
//! missing base_url rejection, empty-text rejection at synthesize time,
//! noop client integration, and unsupported catalog row errors.
//! Uses only public exports; no live network calls.

use anima_speech::{
    build_tts_client, find_tts_provider, SynthesizeOptions, TtsProviderConfig,
    TtsProviderKind,
};
use bytes::Bytes;
use futures_util::StreamExt as _;

fn cfg_for(id: &str) -> TtsProviderConfig {
    TtsProviderConfig {
        id: id.to_owned(),
        ..Default::default()
    }
}

#[test]
fn builder_rejects_unknown_provider_id_invalid_config() {
    let err = match build_tts_client(cfg_for("no-such-provider")) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let msg = err.to_string();
    let debug = format!("{err:?}");
    assert!(
        msg.contains("unknown speech provider id"),
        "unexpected error: {msg}"
    );
    assert!(msg.contains("no-such-provider"), "{msg}");
    assert!(debug.starts_with("InvalidConfig("), "{debug}");
    assert!(!msg.is_empty());
    assert!(
        std::error::Error::source(&err).is_none(),
        "string variant must have no source: {msg}"
    );
}

#[test]
fn builder_missing_api_key_rejected_invalid_config() {
    let err = match build_tts_client(cfg_for("openai-audio-speech")) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let msg = err.to_string();
    let debug = format!("{err:?}");
    assert!(msg.contains("API key required"), "{msg}");
    assert!(msg.contains("openai-audio-speech"), "{msg}");
    assert!(!msg.contains("sk-"), "{msg} must not leak the key");
    assert!(debug.starts_with("InvalidConfig("), "{debug}");
    assert!(
        std::error::Error::source(&err).is_none(),
        "string variant must have no source: {msg}"
    );
}

#[test]
fn builder_missing_base_url_rejected_for_openai_compatible() {
    let mut cfg = cfg_for("openai-compatible-audio-speech");
    let err = match build_tts_client(cfg.clone()) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let msg = err.to_string();
    let debug = format!("{err:?}");
    assert!(
        msg.contains("base_url required for openai-compatible-audio-speech"),
        "{msg}"
    );
    assert!(debug.starts_with("InvalidConfig("), "{debug}");
    assert!(
        std::error::Error::source(&err).is_none(),
        "string variant must have no source: {msg}"
    );

    cfg.base_url = Some("http://127.0.0.1:9/v1/".to_owned());
    let client = build_tts_client(cfg).expect("builds once base_url supplied");
    assert_eq!(client.id(), "openai-compatible-audio-speech");
}

#[tokio::test]
async fn synthesize_rejects_empty_text_before_network() {
    let mut cfg = cfg_for("openai-audio-speech");
    cfg.api_key = Some("sk-test".to_owned());
    cfg.base_url = Some("http://127.0.0.1:9/v1/".to_owned());
    let client = build_tts_client(cfg).expect("build openai client");

    for text in ["", "   ", "\t\n"] {
        match client.synthesize(text, "", &SynthesizeOptions::default()).await {
            Ok(_) => panic!("expected error for empty text {text:?}, got Ok"),
            Err(e) => {
                let msg = e.to_string();
                assert!(
                    msg.contains("empty text"),
                    "unexpected error for {text:?}: {msg}"
                );
            }
        }
    }
}

#[tokio::test]
async fn noop_client_integration_synthesizes_silent_wav() {
    let client = build_tts_client(cfg_for("speech-noop")).expect("build noop");
    assert_eq!(client.id(), "speech-noop");
    assert_eq!(client.degraded_reason(), None);

    let stream = client
        .synthesize("anything at all", "ignored-voice", &SynthesizeOptions::default())
        .await
        .expect("noop synthesize");
    let chunks: Vec<Result<Bytes, _>> = stream.collect().await;
    let wav: Vec<u8> = chunks.into_iter().flat_map(|c| c.unwrap()).collect();

    assert_eq!(wav.len(), 44);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(
        u32::from_le_bytes(wav[40..44].try_into().expect("data size")),
        0
    );
}

#[test]
fn unsupported_catalog_row_surfaces_unsupported_provider_error() {
    for id in [
        "moss-nano-local",
        "pocket-tts-local",
        "ming3-local",
        "virtual-audio-studio",
    ] {
        let row = find_tts_provider(id).expect("catalog row exists");
        assert_eq!(row.kind, TtsProviderKind::Unsupported, "{id} kind");
        let err = match build_tts_client(cfg_for(id)) {
            Err(e) => e,
            Ok(_) => panic!("expected an error for {id}, got Ok"),
        };
        let msg = err.to_string();
        let debug = format!("{err:?}");
        assert!(
            msg.contains("unsupported provider"),
            "expected 'unsupported provider' for {id}, got: {msg}"
        );
        assert!(msg.contains(id), "expected id {id} in {msg}");
        assert!(debug.starts_with("UnsupportedProvider("), "{debug}");
        assert!(
            msg.contains(row.note),
            "expected note {:?} in {msg}",
            row.note
        );
        assert!(!msg.is_empty(), "{id} message must be non-empty");
        assert!(
            std::error::Error::source(&err).is_none(),
            "{id} string variant must have no source: {msg}"
        );
    }
}
