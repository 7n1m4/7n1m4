// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the VOICEVOX-family speech clients
//! (VOICEVOX and AivisSpeech) through the public `anima_speech` API.
//!
//! Only publicly re-exported symbols are used: `build_tts_client`,
//! `find_tts_provider`, `TtsProviderConfig`, `TtsProviderKind`,
//! `TTS_PROVIDER_DEFS`, `SynthesizeOptions`, and the `SpeechSynthesizer`
//! trait methods on the resulting client. No live network calls are made;
//! every error path is triggered before any HTTP request (empty text,
//! missing voice), so no mock server or loopback port is needed.
//!
//! `SpeechError` is module-private, so errors are asserted through their
//! `Display` representation (`to_string`).

use anima_speech::{
    build_tts_client, find_tts_provider, SynthesizeOptions, TtsProviderConfig,
    TtsProviderKind, TTS_PROVIDER_DEFS,
};

fn voicevox_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "voicevox".to_owned(),
        ..Default::default()
    }
}

fn aivis_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "aivis-speech".to_owned(),
        ..Default::default()
    }
}

#[test]
fn voicevox_builds_from_catalog_with_correct_id() {
    let client = build_tts_client(voicevox_cfg()).expect("voicevox client must build");
    assert_eq!(client.id(), "voicevox");
    assert_eq!(client.degraded_reason(), None);
}

#[test]
fn aivis_speech_builds_from_catalog_with_correct_id() {
    let client = build_tts_client(aivis_cfg()).expect("aivis-speech client must build");
    assert_eq!(client.id(), "aivis-speech");
    assert_eq!(client.degraded_reason(), None);
}

#[test]
fn voicevox_catalog_def_metadata() {
    let def = find_tts_provider("voicevox").expect("voicevox def must exist");
    assert_eq!(def.id, "voicevox");
    assert_eq!(def.name, "VOICEVOX");
    assert_eq!(def.kind, TtsProviderKind::VoicevoxFamily);
    assert_eq!(def.default_base_url, "http://localhost:50021/");
    assert_eq!(def.default_model, "default");
    assert_eq!(def.default_voice, "");
    assert!(!def.requires_api_key);
    assert_eq!(def.alias_of, None);
}

#[test]
fn aivis_speech_catalog_def_metadata() {
    let def = find_tts_provider("aivis-speech").expect("aivis-speech def must exist");
    assert_eq!(def.id, "aivis-speech");
    assert_eq!(def.name, "AivisSpeech");
    assert_eq!(def.kind, TtsProviderKind::VoicevoxFamily);
    assert_eq!(def.default_base_url, "http://localhost:10101/");
    assert_eq!(def.default_model, "default");
    assert_eq!(def.default_voice, "");
    assert!(!def.requires_api_key);
    assert_eq!(def.alias_of, Some("voicevox"));
}

#[test]
fn tts_provider_defs_contains_voicevox_family() {
    let ids: Vec<&str> = TTS_PROVIDER_DEFS.iter().map(|d| d.id).collect();
    assert!(ids.contains(&"voicevox"), "voicevox missing from catalog: {ids:?}");
    assert!(
        ids.contains(&"aivis-speech"),
        "aivis-speech missing from catalog: {ids:?}"
    );
    let voicevox = TTS_PROVIDER_DEFS
        .iter()
        .find(|d| d.id == "voicevox")
        .expect("voicevox row");
    assert_eq!(voicevox.kind, TtsProviderKind::VoicevoxFamily);
    let aivis = TTS_PROVIDER_DEFS
        .iter()
        .find(|d| d.id == "aivis-speech")
        .expect("aivis-speech row");
    assert_eq!(aivis.kind, TtsProviderKind::VoicevoxFamily);
}

#[tokio::test]
async fn synthesize_rejects_empty_text_before_network() {
    let client = build_tts_client(voicevox_cfg()).expect("voicevox client must build");
    let err = match client
        .synthesize("", "3", &SynthesizeOptions::default())
        .await
    {
        Err(e) => e,
        Ok(_) => panic!("expected an error for empty text"),
    };
    let msg = err.to_string();
    assert!(msg.contains("invalid config"), "{msg}");
    assert!(msg.contains("cannot synthesize empty text"), "{msg}");
}

#[tokio::test]
async fn synthesize_rejects_whitespace_text_before_network() {
    let client = build_tts_client(voicevox_cfg()).expect("voicevox client must build");
    for text in ["   ", "\n\t", " "] {
        let err = match client
            .synthesize(text, "3", &SynthesizeOptions::default())
            .await
        {
            Err(e) => e,
            Ok(_) => panic!("expected an error for whitespace text {text:?}"),
        };
        let msg = err.to_string();
        assert!(msg.contains("invalid config"), "text {text:?}: {msg}");
        assert!(
            msg.contains("cannot synthesize empty text"),
            "text {text:?}: {msg}"
        );
    }
}

#[tokio::test]
async fn synthesize_rejects_missing_voice_before_network() {
    let client = build_tts_client(voicevox_cfg()).expect("voicevox client must build");
    for voice in ["", "   "] {
        let err = match client
            .synthesize("hello", voice, &SynthesizeOptions::default())
            .await
        {
            Err(e) => e,
            Ok(_) => panic!("expected an error for voice {voice:?}"),
        };
        let msg = err.to_string();
        assert!(msg.contains("invalid config"), "voice {voice:?}: {msg}");
        assert!(msg.contains("style id"), "voice {voice:?}: {msg}");
        assert!(msg.contains("VOICEVOX"), "voice {voice:?}: {msg}");
    }
}

#[test]
fn build_tts_client_with_explicit_base_url_for_voicevox() {
    let cfg = TtsProviderConfig {
        id: "voicevox".to_owned(),
        base_url: Some("http://127.0.0.1:50021/".to_owned()),
        ..Default::default()
    };
    let client = build_tts_client(cfg).expect("voicevox with explicit base_url must build");
    assert_eq!(client.id(), "voicevox");
}

#[test]
fn build_tts_client_with_voice_config_and_kind_override_for_voicevox() {
    let cfg = TtsProviderConfig {
        id: "custom-voicevox".to_owned(),
        kind: Some(TtsProviderKind::VoicevoxFamily),
        base_url: Some("http://127.0.0.1:9999/".to_owned()),
        voice: Some("8".to_owned()),
        ..Default::default()
    };
    let client = build_tts_client(cfg).expect("custom voicevox client must build");
    assert_eq!(client.id(), "custom-voicevox");
}
