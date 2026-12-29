// SPDX-License-Identifier: MIT

//! Integration tests for `anima_speech`: TTS provider registry, voice
//! profiles/UST, config validation, and `build_tts_client` dispatch across
//! registered backends.

use anima_speech::{
    build_tts_client, find_tts_provider, SpeechError, SynthesizeOptions, TtsProviderConfig,
    TtsProviderKind, TTS_PROVIDER_DEFS,
};
#[cfg(feature = "kokoro")]
use anima_speech::{KokoroConfig, KokoroSynthesizer};
use futures_util::TryStreamExt as _;
use std::collections::HashSet;
#[cfg(feature = "kokoro")]
use tempfile::tempdir;

fn cfg_for(id: &str) -> TtsProviderConfig {
    TtsProviderConfig {
        id: id.to_owned(),
        ..Default::default()
    }
}

#[test]
fn catalog_has_unique_ids() {
    let expected = [
        "speech-noop",
        "virtual-audio-studio",
        "kokoro-local",
        "moss-nano-local",
        "pocket-tts-local",
        "ming3-local",
        "airi-audio-server",
        "chatterbox",
        "openai-audio-speech",
        "openai-compatible-audio-speech",
        "comet-api-speech",
        "xai-audio-speech",
        "index-tts-vllm",
        "voicevox",
        "aivis-speech",
        "player2-speech",
        "openrouter-audio-speech",
    ];
    assert_eq!(TTS_PROVIDER_DEFS.len(), expected.len());
    let mut seen = HashSet::new();
    for def in TTS_PROVIDER_DEFS {
        assert!(seen.insert(def.id), "duplicate catalog id {}", def.id);
    }
    assert_eq!(seen, HashSet::from(expected));
}

#[test]
fn catalog_rows_complete_and_kebab_ids() {
    for def in TTS_PROVIDER_DEFS {
        assert!(!def.id.is_empty(), "empty id");
        assert!(!def.name.is_empty(), "empty name for {}", def.id);
        assert!(!def.default_model.is_empty(), "empty model for {}", def.id);
        assert!(!def.note.is_empty(), "empty note for {}", def.id);
        assert!(
            def.id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
            "non-kebab catalog id {}",
            def.id
        );
        // Every registry id carries a default voice (possibly empty) — the
        // voice profile / UST resolution input.
        let _ = &def.default_voice;
    }
}

#[test]
fn unsupported_kind_count_is_four() {
    let unsupported: Vec<_> = TTS_PROVIDER_DEFS
        .iter()
        .filter(|d| d.kind == TtsProviderKind::Unsupported)
        .collect();
    assert_eq!(unsupported.len(), 4);
    for def in &unsupported {
        assert!(
            !def.note.is_empty(),
            "unsupported {} needs a reason note",
            def.id
        );
    }
}

#[test]
fn alias_targets_resolve_and_share_kind() {
    let aliases = [
        ("chatterbox", "airi-audio-server"),
        ("aivis-speech", "voicevox"),
        ("openai-compatible-audio-speech", "openai-audio-speech"),
    ];
    for (alias_id, target_id) in aliases {
        let alias = find_tts_provider(alias_id).expect("alias row exists");
        let target = find_tts_provider(target_id).expect("alias target exists");
        assert_eq!(
            alias.alias_of,
            Some(target_id),
            "{} alias_of should be {}",
            alias_id,
            target_id
        );
        assert_eq!(
            alias.kind, target.kind,
            "alias {} must share the wire kind of {}",
            alias_id, target_id
        );
    }
}

#[test]
fn find_tts_provider_is_exact_case_sensitive_no_trim() {
    assert!(find_tts_provider("openai-audio-speech").is_some());
    for miss in [
        "",
        "openai",
        "OpenAI-Audio-Speech",
        " openai-audio-speech",
        "openai-audio-speech ",
        "no-such-provider",
        "speech-noop ",
    ] {
        assert!(find_tts_provider(miss).is_none(), "{miss:?}");
    }
    let noop = find_tts_provider("speech-noop").expect("noop row");
    assert_eq!(noop.id, "speech-noop");
    assert_eq!(noop.kind, TtsProviderKind::Noop);
    assert!(!noop.requires_api_key);
}

#[test]
fn tts_provider_kind_serde_kebab_round_trip() {
    let cases = [
        TtsProviderKind::OpenAiCompatible,
        TtsProviderKind::VoicevoxFamily,
        TtsProviderKind::Player2,
        TtsProviderKind::OpenRouterAudio,
        TtsProviderKind::KokoroLocal,
        TtsProviderKind::Unsupported,
        TtsProviderKind::Noop,
    ];
    for kind in cases {
        let encoded = serde_json::to_string(&kind).expect("serialize kind");
        let decoded: TtsProviderKind = serde_json::from_str(&encoded).expect("deserialize kind");
        assert_eq!(decoded, kind, "round trip for {kind:?}");
    }
    assert!(serde_json::from_str::<TtsProviderKind>("\"banana\"").is_err());
    assert!(serde_json::from_str::<TtsProviderKind>("\"openai-compatible\"").is_err());
}

#[test]
fn build_rejects_unknown_id_invalid_config() {
    match build_tts_client(cfg_for("no-such-provider")) {
        Err(SpeechError::InvalidConfig(msg)) => {
            assert!(
                msg.contains("unknown speech provider id: no-such-provider"),
                "{msg}"
            );
        }
        Err(other) => panic!("expected InvalidConfig for unknown id, got {other:?}"),
        Ok(_) => panic!("expected InvalidConfig for unknown id, got Ok"),
    }
    match build_tts_client(cfg_for("")) {
        Err(SpeechError::InvalidConfig(msg)) => {
            assert!(msg.contains("unknown speech provider id: "), "{msg}");
        }
        Err(other) => panic!("expected InvalidConfig for empty id, got {other:?}"),
        Ok(_) => panic!("expected InvalidConfig for empty id, got Ok"),
    }
}

#[test]
fn retired_accounts_cannot_be_reinterpreted_as_custom_speech_endpoints() {
    for id in [
        "elevenlabs",
        "google-gemini-audio-speech",
        "aws-polly-tts",
        "minimax-speech",
        "mimo-audio-speech",
        "microsoft-speech",
        "deepgram-tts",
        "alibaba-cloud-model-studio",
        "volcengine",
        "  ELEVENLABS ",
        "ELEVENLABS:work",
        "elevenlabs-native",
        " ElevenLabs-Native :work",
        "azure-speech",
        "AZURE-SPEECH:*",
        "microsoft-speech:account:subaccount",
    ] {
        for kind in [
            None,
            Some(TtsProviderKind::OpenAiCompatible),
            Some(TtsProviderKind::OpenRouterAudio),
        ] {
            let cfg = TtsProviderConfig {
                id: id.into(),
                kind,
                api_key: Some("old-secret".into()),
                base_url: Some("https://example.invalid/v1/".into()),
                ..Default::default()
            };
            assert!(
                matches!(build_tts_client(cfg), Err(SpeechError::InvalidConfig(message))
                if message.contains("unknown speech provider") && !message.contains("old-secret")),
                "{id}: {kind:?}"
            );
        }
    }
}

#[test]
fn custom_speech_identity_is_not_blocked_by_substrings_instance_or_model() {
    for id in [
        "custom-elevenlabs-native",
        "azure-speech-proxy",
        "custom:elevenlabs",
    ] {
        let client = build_tts_client(TtsProviderConfig {
            id: id.into(),
            kind: Some(TtsProviderKind::OpenAiCompatible),
            base_url: Some("http://127.0.0.1:9/v1/".into()),
            model: Some("elevenlabs-native/voice".into()),
            ..Default::default()
        })
        .expect("explicit compatible endpoint");
        assert_eq!(client.id(), id);
    }
}

#[test]
fn build_rejects_missing_blank_api_key() {
    for key in [None, Some(String::new()), Some("   ".to_owned())] {
        let mut cfg = cfg_for("openai-audio-speech");
        cfg.api_key = key;
        match build_tts_client(cfg) {
            Err(SpeechError::InvalidConfig(msg)) => {
                assert!(
                    msg.contains("API key required for speech provider openai-audio-speech"),
                    "{msg}"
                );
            }
            Err(other) => panic!("expected InvalidConfig for missing key, got {other:?}"),
            Ok(_) => panic!("expected InvalidConfig for missing key, got Ok"),
        }
    }
    // A provider without a key requirement builds without a key.
    let client = build_tts_client(cfg_for("voicevox")).expect("voicevox builds without key");
    assert_eq!(client.id(), "voicevox");
}

#[test]
fn build_requires_base_url_for_openai_compatible_byo() {
    match build_tts_client(cfg_for("openai-compatible-audio-speech")) {
        Err(SpeechError::InvalidConfig(msg)) => {
            assert!(
                msg.contains("base_url required for openai-compatible-audio-speech"),
                "{msg}"
            );
        }
        Err(other) => panic!("expected InvalidConfig for missing base_url, got {other:?}"),
        Ok(_) => panic!("expected InvalidConfig for missing base_url, got Ok"),
    }
    let mut cfg = cfg_for("openai-compatible-audio-speech");
    cfg.base_url = Some("http://127.0.0.1:9/v1/".to_owned());
    assert_eq!(
        build_tts_client(cfg)
            .expect("builds once base_url supplied")
            .id(),
        "openai-compatible-audio-speech"
    );
    // A blank base_url does not rescue it.
    let mut cfg = cfg_for("custom-openai");
    cfg.kind = Some(TtsProviderKind::OpenAiCompatible);
    cfg.base_url = Some("   ".to_owned());
    match build_tts_client(cfg) {
        Err(SpeechError::InvalidConfig(msg)) => {
            assert!(msg.contains("base_url required"), "{msg}");
        }
        Err(other) => panic!("expected InvalidConfig for blank base_url, got {other:?}"),
        Ok(_) => panic!("expected InvalidConfig for blank base_url, got Ok"),
    }
}

#[test]
fn build_dispatches_every_catalog_id() {
    for def in TTS_PROVIDER_DEFS {
        let cfg = TtsProviderConfig {
            id: def.id.to_owned(),
            kind: None,
            api_key: Some("test-key".to_owned()),
            base_url: Some("http://127.0.0.1:9/v1/".to_owned()),
            model: None,
            voice: None,
            extra: Default::default(),
        };
        let res = build_tts_client(cfg);
        match def.kind {
            TtsProviderKind::Unsupported => match res {
                Err(SpeechError::UnsupportedProvider(msg)) => {
                    assert!(
                        msg.starts_with(def.id),
                        "{}: msg starts with id, got {msg:?}",
                        def.id
                    );
                    assert!(
                        msg.contains(def.note),
                        "{}: msg contains note, got {msg:?}",
                        def.id
                    );
                }
                Err(other) => panic!("{}: expected UnsupportedProvider, got {other:?}", def.id),
                Ok(_) => panic!("{}: expected UnsupportedProvider, got Ok", def.id),
            },
            #[cfg(feature = "kokoro")]
            TtsProviderKind::KokoroLocal => match res {
                Ok(client) => assert_eq!(client.id(), def.id, "{0} id", def.id),
                Err(SpeechError::Provider(msg)) => {
                    assert!(msg.contains("kokoro"), "{0}: {msg}", def.id);
                }
                Err(other) => panic!("{0}: expected Ok/Provider, got {other:?}", def.id),
            },
            #[cfg(not(feature = "kokoro"))]
            TtsProviderKind::KokoroLocal => match res {
                Err(SpeechError::UnsupportedProvider(msg)) => {
                    assert!(msg.contains(def.id), "{msg}");
                    assert!(msg.contains("enable the `kokoro` feature"), "{msg}");
                }
                Err(other) => panic!("expected disabled-engine error, got {other:?}"),
                Ok(_) => panic!("disabled Kokoro must not build a synthesizer"),
            },
            _ => {
                let client =
                    res.unwrap_or_else(|e| panic!("{}: expected Ok build, got {e:?}", def.id));
                assert_eq!(client.id(), def.id, "{0} id", def.id);
            }
        }
    }
}

#[tokio::test]
async fn noop_client_id_and_silent_wav() {
    let client = build_tts_client(cfg_for("speech-noop")).expect("build noop");
    assert_eq!(client.id(), "speech-noop");
    assert_eq!(client.degraded_reason(), None);

    let stream = client
        .synthesize(
            "anything at all",
            "ignored-voice",
            &SynthesizeOptions::default(),
        )
        .await
        .expect("noop synthesize");
    let wav: Vec<u8> = stream
        .try_fold(Vec::new(), |mut acc, chunk| async move {
            acc.extend(&chunk);
            Ok(acc)
        })
        .await
        .expect("collect noop stream");
    assert_eq!(wav.len(), 44);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(
        u32::from_le_bytes(wav[40..44].try_into().expect("data size")),
        0
    );
}

#[cfg(feature = "kokoro")]
#[test]
fn kokoro_local_missing_model_provider_error() {
    let dir = tempdir().expect("tempdir");
    let config = KokoroConfig {
        model_path: dir.path().join("kokoro-v1.0.onnx"),
        voices_dir: dir.path().join("voices"),
        voice: "am_michael".to_owned(),
        auto_download: false,
        espeak_path: None,
        download_timeout_secs: 0,
    };
    match KokoroSynthesizer::with_config(config) {
        Err(SpeechError::Provider(msg)) => {
            assert!(msg.contains("kokoro"), "{msg}");
            assert!(msg.contains("auto-download disabled"), "{msg}");
        }
        Err(other) => panic!("expected Provider error, got {other:?}"),
        Ok(_) => panic!("expected missing-model error, got Ok"),
    }
}
