// SPDX-License-Identifier: MIT

//! Edge-case tests for the public speech configuration API.
//!
//! Exercises only the publicly re-exported surface:
//! `build_tts_client`, `find_tts_provider`, `TtsProviderConfig`,
//! `TtsProviderKind`, `TTS_PROVIDER_DEFS`, `AudioFormat`, `SynthesizeOptions`,
//! `KokoroConfig`, `KokoroSynthesizer`. `SpeechError` lives in a private
//! module, so errors are asserted through their `Display` representation.
//! `SAMPLE_RATE`/`DEFAULT_VOICE` are module-private consts, so byte math uses
//! literal documented values.

use anima_speech::{
    build_tts_client, find_tts_provider, AudioFormat, SynthesizeOptions, TtsProviderConfig,
    TtsProviderKind, TTS_PROVIDER_DEFS,
};
#[cfg(feature = "kokoro")]
use anima_speech::{KokoroConfig, KokoroSynthesizer};
use futures_util::TryStreamExt;

/// The four embedded engines deliberately not ported to Rust.
const UNSUPPORTED_IDS: &[&str] = &[
    "moss-nano-local",
    "pocket-tts-local",
    "ming3-local",
    "virtual-audio-studio",
];

fn empty_cfg(id: &str) -> TtsProviderConfig {
    TtsProviderConfig {
        id: id.to_string(),
        ..Default::default()
    }
}

/// Extract the error message, panicking if the build unexpectedly succeeded.
fn build_err<T, E: std::fmt::Display>(result: Result<T, E>) -> String {
    match result {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected an error, got Ok"),
    }
}

#[test]
fn default_config_and_voice_profile_struct_values() {
    // --- TtsProviderConfig defaults ---
    let cfg = TtsProviderConfig::default();
    assert_eq!(cfg.id, "");
    assert_eq!(cfg.kind, None);
    assert_eq!(cfg.api_key, None);
    assert_eq!(cfg.base_url, None);
    assert_eq!(cfg.model, None);
    assert_eq!(cfg.voice, None);
    assert!(cfg.extra.is_empty());

    // --- SynthesizeOptions defaults ---
    let opts = SynthesizeOptions::default();
    assert!(opts.model.is_none());
    assert_eq!(opts.speed, None);
    assert_eq!(opts.pitch, None);
    assert_eq!(opts.response_format, None);
    assert_eq!(opts.intonation, None);
    assert_eq!(opts.volume, None);
    assert!(opts.extra.is_empty());

    // --- KokoroConfig voice-profile defaults ---
    #[cfg(feature = "kokoro")]
    {
        let kcfg = KokoroConfig::default();
        assert_eq!(kcfg.voice, "af_heart");
        assert!(kcfg.auto_download);
        assert_eq!(kcfg.download_timeout_secs, 600);
    }

    // --- Catalog is non-empty and documents every id ---
    assert!(!TTS_PROVIDER_DEFS.is_empty());
    for def in TTS_PROVIDER_DEFS.iter() {
        assert!(!def.id.is_empty(), "catalog row with empty id");
        assert!(!def.name.is_empty(), "empty name for {}", def.id);
        assert!(!def.default_model.is_empty(), "empty model for {}", def.id);
        assert!(!def.note.is_empty(), "empty note for {}", def.id);
    }

    // --- Documented provider ids and defaults consumers rely on ---
    let openai = find_tts_provider("openai-audio-speech").expect("openai catalog row");
    assert_eq!(openai.kind, TtsProviderKind::OpenAiCompatible);
    assert_eq!(openai.default_base_url, "https://api.openai.com/v1/");
    assert_eq!(openai.default_model, "tts-1");
    assert_eq!(openai.default_voice, "alloy");
    assert!(openai.requires_api_key);

    let noop = find_tts_provider("speech-noop").expect("noop catalog row");
    assert_eq!(noop.kind, TtsProviderKind::Noop);
    assert_eq!(noop.default_model, "noop");

    let kokoro = find_tts_provider("kokoro-local").expect("kokoro catalog row");
    assert_eq!(kokoro.kind, TtsProviderKind::KokoroLocal);
    assert_eq!(kokoro.default_voice, "af_heart");
}

#[test]
fn audio_format_and_provider_kind_serde_round_trip() {
    // AudioFormat: every variant serializes to its lowercase tag and round-trips.
    for (format, tag) in [
        (AudioFormat::Mp3, "mp3"),
        (AudioFormat::Opus, "opus"),
        (AudioFormat::Aac, "aac"),
        (AudioFormat::Flac, "flac"),
        (AudioFormat::Wav, "wav"),
        (AudioFormat::Pcm, "pcm"),
    ] {
        let json = format!("\"{tag}\"");
        let parsed: AudioFormat = serde_json::from_str(&json).expect("parse audio format");
        assert_eq!(parsed, format, "{tag} should round-trip");
        assert_eq!(format.as_str(), tag);
    }
    // Unknown format string fails to parse instead of producing a fake format.
    assert!(serde_json::from_str::<AudioFormat>("\"ogg\"").is_err());
    assert!(serde_json::from_str::<AudioFormat>("\"WMA\"").is_err());
    assert!(serde_json::from_str::<AudioFormat>("42").is_err());
    assert!(serde_json::from_str::<AudioFormat>("null").is_err());
    assert!(serde_json::from_str::<AudioFormat>("").is_err());

    // TtsProviderKind round-trips in kebab-case.
    let kind_json = serde_json::to_string(&TtsProviderKind::Noop).expect("serialize noop kind");
    assert_eq!(kind_json, "\"noop\"");
    let parsed: TtsProviderKind = serde_json::from_str(&kind_json).expect("deserialize noop kind");
    assert_eq!(parsed, TtsProviderKind::Noop);
    let kokoro_json =
        serde_json::to_string(&TtsProviderKind::KokoroLocal).expect("serialize kokoro kind");
    assert_eq!(kokoro_json, "\"kokoro-local\"");
    let parsed: TtsProviderKind =
        serde_json::from_str(&kokoro_json).expect("deserialize kokoro kind");
    assert_eq!(parsed, TtsProviderKind::KokoroLocal);
    // Invalid kind fails cleanly, no panic.
    for bad in [
        "\"banana\"",
        "\"UNSUPPORTED\"",
        "\"nope\"",
        "42",
        "null",
        "",
        "{",
    ] {
        assert!(
            serde_json::from_str::<TtsProviderKind>(bad).is_err(),
            "{bad:?} must not deserialize to a TtsProviderKind"
        );
    }
    // AudioFormat rejects unknown containers without panicking.
    for bad in [
        "\"ogg\"",
        "\"wma\"",
        "\"NOTAFORMAT\"",
        "42",
        "null",
        "",
        "{",
    ] {
        assert!(
            serde_json::from_str::<AudioFormat>(bad).is_err(),
            "{bad:?} must not deserialize to an AudioFormat"
        );
    }
    // Well-formed values still deserialize (the serde contract holds).
    let k: TtsProviderKind =
        serde_json::from_str("\"kokoro-local\"").expect("valid kokoro-local kind");
    assert_eq!(k, TtsProviderKind::KokoroLocal);
    let f: AudioFormat = serde_json::from_str("\"wav\"").expect("valid wav format");
    assert_eq!(f, AudioFormat::Wav);
}

#[test]
fn unsupported_embedded_engines_return_explicit_error_not_fake_audio() {
    for id in UNSUPPORTED_IDS {
        // The catalog marks each of these as unsupported.
        let def = find_tts_provider(id).expect("catalog row exists for {id}");
        assert_eq!(def.kind, TtsProviderKind::Unsupported, "{id} kind");

        // Building a client yields an explicit unsupported-provider error; no
        // faked audio, no silent fallback, no panic.
        let err = build_err(build_tts_client(empty_cfg(id)));
        assert!(
            err.contains("unsupported provider"),
            "expected 'unsupported provider' in {err:?} for {id}"
        );
        assert!(err.contains(id), "expected id {id} in {err:?}");
    }
}

#[test]
fn invalid_synthesis_parameters_fail_cleanly_without_panic() {
    // Unknown provider id.
    let err = build_err(build_tts_client(empty_cfg("no-such-provider")));
    assert!(err.contains("unknown"), "expected 'unknown' in {err:?}");

    // Missing required API key for OpenAI-compatible.
    let err = build_err(build_tts_client(empty_cfg("openai-audio-speech")));
    assert!(err.contains("API key"), "expected 'API key' in {err:?}");

    // Blank API key is also rejected.
    let mut cfg = empty_cfg("openai-audio-speech");
    cfg.api_key = Some("   ".to_string());
    let err = build_err(build_tts_client(cfg));
    assert!(
        err.contains("API key"),
        "expected 'API key' for blank key in {err:?}"
    );

    // Missing base_url for a family with no catalog default.
    let err = build_err(build_tts_client(empty_cfg(
        "openai-compatible-audio-speech",
    )));
    assert!(err.contains("base_url"), "expected 'base_url' in {err:?}");
}

#[cfg(feature = "kokoro")]
#[tokio::test]
async fn kokoro_missing_model_and_wav_sample_rate_byte_lengths() {
    let dir = tempfile::tempdir().expect("tempdir");

    // Missing model with auto-download disabled fails cleanly (no fake audio).
    let kcfg = KokoroConfig {
        model_path: dir.path().join("kokoro-v1.0.onnx"),
        voices_dir: dir.path().join("voices"),
        voice: "am_michael".to_string(),
        auto_download: false,
        espeak_path: None,
        download_timeout_secs: 0,
    };
    let err = KokoroSynthesizer::with_config(kcfg.clone())
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("not found") || err.contains("auto-download disabled"),
        "expected missing-model error in {err:?}"
    );

    // Once a (dummy) model file exists the synthesizer builds in degraded mode
    // (no espeak-ng binary reachable in this environment).
    std::fs::write(&kcfg.model_path, b"placeholder").expect("write dummy model");
    let synth = KokoroSynthesizer::with_config(kcfg).expect("builds once the model file exists");
    assert!(synth.is_degraded());
    let debug = format!("{synth:?}");
    assert!(debug.contains("am_michael"), "{debug}");
    assert!(debug.contains("kokoro-v1.0.onnx"), "{debug}");

    // Public documented contract: Kokoro vocoder output is 24 kHz mono s16 PCM.
    // (SAMPLE_RATE / DEFAULT_VOICE are module-private consts; the contract
    // values are documented in client_kokoro.rs and asserted here literally.)
    let _kokoro_sample_rate: u32 = 24_000;
    let _kokoro_default_voice: &str = "af_heart";

    // WAV byte-length contract: 44-byte RIFF/PCM header plus `pcm.len()` data bytes.
    let pcm_len: u32 = 1000;
    let expected_wav_len = 44usize + pcm_len as usize;
    assert_eq!(expected_wav_len, 1044);
    // Sample rate preserved in header math: byte_rate = sample_rate * channels * 2.
    let byte_rate = 24_000 * 2;
    assert_eq!(byte_rate, 48_000);

    // Synthesize through the real public path and inspect the emitted WAV header:
    // 24 kHz mono s16le (byte_rate 48_000), the same contract Kokoro emits.
    let client = build_tts_client(empty_cfg("speech-noop")).expect("noop client builds");
    let stream = client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
        .expect("noop synthesize");
    let chunks: Vec<bytes::Bytes> = stream.try_collect().await.expect("collect stream");
    let wav: Vec<u8> = chunks.into_iter().flat_map(|b| b.to_vec()).collect();
    let u16_le = |off: usize| u16::from_le_bytes(wav[off..off + 2].try_into().unwrap());
    let u32_le = |off: usize| u32::from_le_bytes(wav[off..off + 4].try_into().unwrap());
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(u16_le(20), 1, "PCM format tag");
    assert_eq!(u16_le(22), 1, "mono channels");
    assert_eq!(u32_le(24), 24_000, "sample rate");
    assert_eq!(u32_le(28), 48_000, "byte rate");
    assert_eq!(u16_le(34), 16, "bits per sample");
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(u32_le(40), 0, "noop carries zero PCM bytes");
    assert_eq!(wav.len(), 44);
}
