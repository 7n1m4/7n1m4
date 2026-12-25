// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! AIRI speech (TTS) crate — P5 lane.
//!
//! Port of the AIRI speech provider registry (`packages/stage-ui/src/stores/providers/registry/speech.ts`,
//! deleted web-death C3, `f40c2d277`) to Rust: provider-family clients.
//!
//! - `SpeechSynthesizer`: the provider trait. Implementations are plain HTTP clients
//!   (plus one noop) and, with the default `kokoro` feature, an in-process ONNX
//!   engine, `KokoroSynthesizer`; the
//!   in-process/WASM adapters the Vue app has (Moss, Pocket TTS, Ming) are not here.
//! - [`build_tts_client`]: config → `Arc<dyn SpeechSynthesizer>`; [`TTS_PROVIDER_DEFS`]
//!   is the full registry catalog (26 ids) with per-provider port status.
//!
//! Layering: no toolkit, no `airi-core`.
//!
//! # Provider support
//!
//! [`TTS_PROVIDER_DEFS`] is the catalog; per-family wire notes live on each client
//! module (`client_openai`, `client_elevenlabs`, `client_unspeech`, `client_voicevox`,
//! `client_player2`, `client_minimax`, `client_mimo`, `client_gemini_tts`,
//! `client_openrouter`, `client_polly`, `client_kokoro`, `client_noop`).
//!
//! - **Ported:** every OpenAI-compatible id (`openai-audio-speech`,
//!   `openai-compatible-audio-speech`, `comet-api-speech`, `xai-audio-speech`,
//!   `airi-audio-server`, `chatterbox`, `index-tts-vllm`), `elevenlabs`,
//!   the unspeech-proxy ids (`microsoft-speech`, `deepgram-tts`,
//!   `alibaba-cloud-model-studio`, `volcengine`), the VOICEVOX family
//!   (`voicevox`, `aivis-speech`), `player2-speech`, `minimax-speech`,
//!   `mimo-audio-speech`, `google-gemini-audio-speech`, `openrouter-audio-speech`,
//!   and `speech-noop` (a 44-byte silent WAV, no network).
//! - **Partial:** `aws-polly-tts` (SigV4 signed locally with HMAC-SHA256, covered by
//!   unit tests only — never verified against live AWS) and `kokoro-local`
//!   (in-process ONNX; model + voices fetched on first run, never committed).
//!   Disabling default features excludes ONNX Runtime and the Kokoro module/exports;
//!   the catalog keeps `kokoro-local`, and selecting it returns an explicit
//!   `SpeechError::UnsupportedProvider` explaining the required `kokoro` feature.
//! - **Unsupported:** `moss-nano-local`, `pocket-tts-local`, `ming3-local` (in-process
//!   adapters, no wire contract) and `virtual-audio-studio` (Vue-only FX composition).
//!   They stay in the catalog so a UI can enumerate and explain them;
//!   [`build_tts_client`] yields `SpeechError::UnsupportedProvider` with the reason.
//!
//! Stub convention (single, crate-wide; mirrors `anima-llm`): catalog rows
//! with no port fail at [`build_tts_client`] with
//! `SpeechError::UnsupportedProvider` carrying the row note — there is no
//! buildable stub synthesizer and no faked wire. `speech-noop` is a real
//! synthesizer (silent WAV), not a stub.
//!
//! # Configuration
//!
//! ```no_run
//! use anima_speech::{build_tts_client, TtsProviderConfig};
//!
//! let client = build_tts_client(TtsProviderConfig {
//!     id: "openai-audio-speech".into(),
//!     kind: None,
//!     api_key: Some("sk-…".into()),
//!     base_url: None,           // catalog default (https://api.openai.com/v1/)
//!     model: None,              // catalog default (tts-1)
//!     voice: None,
//!     extra: Default::default(),
//! })?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! For Polly, `api_key` is the Access Key ID and `extra.secret_access_key` /
//! `extra.region` (default `us-east-1`) are required. For unspeech Volcengine,
//! `extra.app_id` is required. `extra.extra_body` (object, wire-shaped keys) is merged
//! into unspeech requests verbatim.
//!
//! # Known gaps
//!
//! - No streaming-into-playback: every client collects bytes, then decodes.
//! - The AWS Polly signature is unverified against the live service, and
//!   VOICEVOX/AivisSpeech/Player2 have no sandbox here — their ports are byte-faithful
//!   from the Vue/xsai sources but not desk-verified against live engines.
//! - `speech-noop` emits WAV silence rather than an empty buffer (an empty buffer does not
//!   decode), which differs from the Vue provider whose output never reaches a decoder.
//! - `anima-core` does not re-export this crate yet (integration step for a later phase),
//!   and the stage app does not depend on it — `--smoke` (the GUI tour) is unaffected.
//! - The plan said "27 providers"; this repo's registry defines **26** ids.
//!
//! # Testing
//!
//! `cargo test -p anima-speech --all-targets` — Polly signing unit tests.

mod client_common;
mod client_elevenlabs;
mod client_gemini_tts;
#[cfg(feature = "kokoro")]
mod client_kokoro;
mod client_mimo;
mod client_minimax;
mod client_noop;
mod client_openai;
mod client_openrouter;
mod client_player2;
mod client_polly;
mod client_unspeech;
mod client_voicevox;
mod config;
mod error;
mod synth;
#[cfg(test)]
pub(crate) mod test_http;
mod types;
mod wav;

#[cfg(feature = "kokoro")]
pub use client_kokoro::{KokoroConfig, KokoroSynthesizer};
pub use config::{
    build_tts_client, find_tts_provider, TtsProviderConfig, TtsProviderDef, TtsProviderKind,
    TTS_PROVIDER_DEFS,
};
pub use error::SpeechError;
pub use synth::SpeechSynthesizer;
pub use types::{AudioFormat, SynthesizeOptions};
#[cfg(test)]
mod tdd_w001_tests {
    use std::collections::HashSet;

    use super::{
        build_tts_client, find_tts_provider, AudioFormat, SynthesizeOptions, TtsProviderConfig,
        TtsProviderKind, TTS_PROVIDER_DEFS,
    };
    #[cfg(feature = "kokoro")]
    use super::{KokoroConfig, KokoroSynthesizer};
    use crate::client_unspeech::UnspeechBackend;
    use crate::config::{build_tts_client_with_voice, TtsStatus};
    use crate::error::SpeechError;
    #[cfg(feature = "kokoro")]
    use crate::synth::SpeechSynthesizer;
    use crate::test_http::{MockHttpServer, MockResponse};
    use crate::types::AudioStream;
    use futures_util::StreamExt as _;

    fn cfg_for(id: &str) -> TtsProviderConfig {
        TtsProviderConfig {
            id: id.to_owned(),
            ..Default::default()
        }
    }

    async fn collect_bytes(stream: AudioStream) -> Vec<u8> {
        let chunks: Vec<Result<bytes::Bytes, SpeechError>> = stream.collect().await;
        let mut out = Vec::new();
        for chunk in chunks {
            out.extend_from_slice(&chunk.expect("audio chunk"));
        }
        out
    }

    #[test]
    fn catalog_has_26_unique_ids() {
        assert_eq!(TTS_PROVIDER_DEFS.len(), 26);
        let mut seen = HashSet::new();
        for def in TTS_PROVIDER_DEFS {
            assert!(seen.insert(def.id), "duplicate catalog id {}", def.id);
        }
        assert_eq!(seen.len(), 26);
    }

    #[test]
    fn catalog_status_counts_match_documented_split() {
        let count = |status: TtsStatus| {
            TTS_PROVIDER_DEFS
                .iter()
                .filter(|d| d.status == status)
                .count()
        };
        assert_eq!(count(TtsStatus::Ported), 20);
        assert_eq!(count(TtsStatus::Partial), 2);
        assert_eq!(count(TtsStatus::Unsupported), 4);
    }

    #[test]
    fn catalog_rows_are_complete_and_aliases_resolve() {
        for def in TTS_PROVIDER_DEFS {
            assert!(
                !def.id.is_empty()
                    && !def.name.is_empty()
                    && !def.note.is_empty()
                    && !def.default_model.is_empty(),
                "incomplete catalog row {}",
                def.id
            );
            assert!(
                def.id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "non-kebab catalog id {}",
                def.id
            );
            if let Some(target) = def.alias_of {
                let target_def = find_tts_provider(target)
                    .unwrap_or_else(|| panic!("alias target {target} for {} missing", def.id));
                assert_eq!(
                    target_def.kind, def.kind,
                    "alias {} must share the wire kind of {target}",
                    def.id
                );
            }
        }
    }

    #[test]
    fn find_tts_provider_uses_exact_match() {
        let def = find_tts_provider("openai-audio-speech").expect("known id resolves");
        assert_eq!(def.id, "openai-audio-speech");
        assert_eq!(def.kind, TtsProviderKind::OpenAiCompatible);
        assert_eq!(def.default_base_url, "https://api.openai.com/v1/");
        assert_eq!(def.default_model, "tts-1");
        assert!(def.requires_api_key);

        for miss in [
            "",
            "openai",
            "OpenAI-Audio-Speech",
            " openai-audio-speech",
            "openai-audio-speech ",
            "no-such-provider",
        ] {
            assert!(find_tts_provider(miss).is_none(), "{miss:?}");
        }
    }

    #[test]
    fn tts_provider_kind_serializes_kebab_case_and_round_trips() {
        let cases = [
            (TtsProviderKind::OpenAiCompatible, "\"open-ai-compatible\""),
            (TtsProviderKind::ElevenLabsNative, "\"eleven-labs-native\""),
            (TtsProviderKind::VoicevoxFamily, "\"voicevox-family\""),
            (TtsProviderKind::Player2, "\"player2\""),
            (TtsProviderKind::Minimax, "\"minimax\""),
            (TtsProviderKind::MimoAudio, "\"mimo-audio\""),
            (TtsProviderKind::GeminiNative, "\"gemini-native\""),
            (TtsProviderKind::OpenRouterAudio, "\"open-router-audio\""),
            (TtsProviderKind::Polly, "\"polly\""),
            (TtsProviderKind::KokoroLocal, "\"kokoro-local\""),
            (TtsProviderKind::Unsupported, "\"unsupported\""),
            (TtsProviderKind::Noop, "\"noop\""),
        ];
        for (kind, expected) in cases {
            assert_eq!(
                serde_json::to_string(&kind).expect("serialize kind"),
                expected
            );
            assert_eq!(
                serde_json::from_str::<TtsProviderKind>(expected).expect("deserialize kind"),
                kind
            );
        }
        for backend in [
            UnspeechBackend::Microsoft,
            UnspeechBackend::Deepgram,
            UnspeechBackend::Alibaba,
            UnspeechBackend::Volcengine,
        ] {
            let kind = TtsProviderKind::UnspeechProxy(backend);
            let text = serde_json::to_string(&kind).expect("serialize unspeech kind");
            assert_eq!(
                serde_json::from_str::<TtsProviderKind>(&text).expect("unspeech round trip"),
                kind
            );
            assert!(text.contains(backend.model_prefix()), "{text}");
        }
        assert!(serde_json::from_str::<TtsProviderKind>("\"banana\"").is_err());
    }

    #[test]
    fn audio_format_as_str_parse_and_serde_agree() {
        for (format, tag) in [
            (AudioFormat::Mp3, "mp3"),
            (AudioFormat::Opus, "opus"),
            (AudioFormat::Aac, "aac"),
            (AudioFormat::Flac, "flac"),
            (AudioFormat::Wav, "wav"),
            (AudioFormat::Pcm, "pcm"),
        ] {
            assert_eq!(format.as_str(), tag);
            assert_eq!(AudioFormat::parse(tag), Some(format));
            assert_eq!(
                serde_json::to_string(&format).expect("serialize format"),
                format!("\"{tag}\"")
            );
            assert_eq!(
                serde_json::from_str::<AudioFormat>(&format!("\"{tag}\"")).expect("format"),
                format
            );
        }
        assert_eq!(AudioFormat::parse("mpeg"), Some(AudioFormat::Mp3));
        assert_eq!(AudioFormat::parse("MP3"), Some(AudioFormat::Mp3));
        assert_eq!(AudioFormat::parse("wave"), Some(AudioFormat::Wav));
        assert_eq!(AudioFormat::parse("pcm16"), Some(AudioFormat::Pcm));
        assert_eq!(AudioFormat::parse("lpcm"), Some(AudioFormat::Pcm));
        for unknown in ["", "ogg", " mp3", "mp44"] {
            assert_eq!(AudioFormat::parse(unknown), None, "{unknown:?}");
        }
        assert!(serde_json::from_str::<AudioFormat>("\"ogg\"").is_err());
    }

    #[test]
    fn tts_provider_config_default_is_empty_and_clone_preserves_fields() {
        let cfg = TtsProviderConfig::default();
        assert!(cfg.id.is_empty());
        assert_eq!(cfg.kind, None);
        assert_eq!(cfg.api_key, None);
        assert_eq!(cfg.base_url, None);
        assert_eq!(cfg.model, None);
        assert_eq!(cfg.voice, None);
        assert!(cfg.extra.is_empty());

        let mut cfg = TtsProviderConfig {
            id: "aws-polly-tts".to_owned(),
            kind: Some(TtsProviderKind::Polly),
            api_key: Some("AKIDEXAMPLE".to_owned()),
            base_url: Some("https://example.invalid/".to_owned()),
            model: Some("neural".to_owned()),
            voice: Some("Ivy".to_owned()),
            extra: serde_json::Map::new(),
        };
        cfg.extra
            .insert("region".to_owned(), serde_json::json!("eu-west-1"));
        let cloned = cfg.clone();
        assert_eq!(cloned.id, "aws-polly-tts");
        assert_eq!(cloned.kind, Some(TtsProviderKind::Polly));
        assert_eq!(cloned.api_key.as_deref(), Some("AKIDEXAMPLE"));
        assert_eq!(cloned.base_url.as_deref(), Some("https://example.invalid/"));
        assert_eq!(cloned.model.as_deref(), Some("neural"));
        assert_eq!(cloned.voice.as_deref(), Some("Ivy"));
        assert_eq!(cloned.extra["region"], serde_json::json!("eu-west-1"));
    }

    #[test]
    fn synthesize_options_default_all_none_and_clone_preserves_fields() {
        let opts = SynthesizeOptions::default();
        assert_eq!(opts.model, None);
        assert_eq!(opts.speed, None);
        assert_eq!(opts.pitch, None);
        assert_eq!(opts.response_format, None);
        assert_eq!(opts.style, None);
        assert_eq!(opts.stability, None);
        assert_eq!(opts.similarity_boost, None);
        assert_eq!(opts.speaker_boost, None);
        assert_eq!(opts.intonation, None);
        assert_eq!(opts.volume, None);
        assert!(opts.extra.is_empty());

        let mut opts = SynthesizeOptions {
            model: Some("tts-1-hd".to_owned()),
            speed: Some(1.25),
            pitch: Some(-0.5),
            response_format: Some(AudioFormat::Flac),
            style: Some(0.1),
            stability: Some(0.2),
            similarity_boost: Some(0.3),
            speaker_boost: Some(true),
            intonation: Some(0.4),
            volume: Some(0.9),
            extra: serde_json::Map::new(),
        };
        opts.extra
            .insert("instructions".to_owned(), serde_json::json!("calm"));
        let cloned = opts.clone();
        assert_eq!(cloned.model.as_deref(), Some("tts-1-hd"));
        assert_eq!(cloned.speed, Some(1.25));
        assert_eq!(cloned.pitch, Some(-0.5));
        assert_eq!(cloned.response_format, Some(AudioFormat::Flac));
        assert_eq!(cloned.style, Some(0.1));
        assert_eq!(cloned.stability, Some(0.2));
        assert_eq!(cloned.similarity_boost, Some(0.3));
        assert_eq!(cloned.speaker_boost, Some(true));
        assert_eq!(cloned.intonation, Some(0.4));
        assert_eq!(cloned.volume, Some(0.9));
        assert_eq!(cloned.extra["instructions"], serde_json::json!("calm"));
    }

    #[tokio::test]
    async fn noop_from_catalog_synthesizes_silent_wav() {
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
        let wav = collect_bytes(stream).await;
        assert_eq!(wav.len(), 44);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().expect("riff size")),
            36
        );
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(
            u16::from_le_bytes(wav[22..24].try_into().expect("channels")),
            1
        );
        assert_eq!(
            u32::from_le_bytes(wav[24..28].try_into().expect("sample rate")),
            24_000
        );
        assert_eq!(
            u32::from_le_bytes(wav[40..44].try_into().expect("data size")),
            0
        );
    }

    #[test]
    fn explicit_kind_bypasses_catalog_lookup() {
        let mut cfg = cfg_for("totally-custom-noop");
        cfg.kind = Some(TtsProviderKind::Noop);
        let client = build_tts_client(cfg).expect("explicit noop kind builds");
        assert_eq!(client.id(), "totally-custom-noop");

        let mut cfg = cfg_for("openai-audio-speech");
        cfg.api_key = Some("sk-test".into());
        cfg.kind = Some(TtsProviderKind::Unsupported);
        match build_tts_client(cfg) {
            Err(SpeechError::UnsupportedProvider(msg)) => {
                assert!(msg.starts_with("openai-audio-speech: "), "{msg}");
                let note = find_tts_provider("openai-audio-speech")
                    .expect("catalog row")
                    .note;
                assert!(msg.contains(note), "{msg}");
            }
            Err(other) => panic!("expected UnsupportedProvider, got {other:?}"),
            Ok(_) => panic!("expected UnsupportedProvider, got Ok"),
        }
    }

    #[test]
    fn build_rejects_unknown_id_missing_key_and_missing_base_url() {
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

        let mut cfg = cfg_for("elevenlabs");
        match build_tts_client(cfg.clone()) {
            Err(SpeechError::InvalidConfig(msg)) => {
                assert!(msg.contains("elevenlabs"), "{msg}");
            }
            Err(other) => panic!("expected InvalidConfig for elevenlabs key, got {other:?}"),
            Ok(_) => panic!("expected InvalidConfig for elevenlabs key, got Ok"),
        }
        cfg.api_key = Some("sk-test".to_owned());
        assert_eq!(
            build_tts_client(cfg)
                .expect("elevenlabs builds with key")
                .id(),
            "elevenlabs"
        );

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
    }

    #[test]
    fn build_polly_requires_secret_access_key_then_builds() {
        let mut cfg = cfg_for("aws-polly-tts");
        cfg.api_key = Some("AKIDEXAMPLE".to_owned());
        match build_tts_client(cfg.clone()) {
            Err(SpeechError::InvalidConfig(msg)) => {
                assert!(msg.contains("secret_access_key"), "{msg}");
            }
            Err(other) => panic!("expected InvalidConfig without secret, got {other:?}"),
            Ok(_) => panic!("expected InvalidConfig without secret, got Ok"),
        }

        cfg.extra
            .insert("secret_access_key".to_owned(), serde_json::json!("   "));
        match build_tts_client(cfg) {
            Err(SpeechError::InvalidConfig(msg)) => {
                assert!(msg.contains("secret_access_key"), "{msg}");
            }
            Err(other) => panic!("expected InvalidConfig for blank secret, got {other:?}"),
            Ok(_) => panic!("expected InvalidConfig for blank secret, got Ok"),
        }

        let mut cfg = cfg_for("aws-polly-tts");
        cfg.api_key = Some("AKIDEXAMPLE".to_owned());
        cfg.extra.insert(
            "secret_access_key".to_owned(),
            serde_json::json!("test-secret"),
        );
        assert_eq!(
            build_tts_client(cfg)
                .expect("polly builds with secret")
                .id(),
            "aws-polly-tts"
        );
    }

    #[test]
    fn factory_dispatches_every_catalog_id() {
        for def in TTS_PROVIDER_DEFS {
            // Kokoro needs an explicit on-disk config; covered separately below
            // with a tempdir so the factory loop never touches the real data dir.
            if def.id == "kokoro-local" {
                continue;
            }
            let mut cfg = cfg_for(def.id);
            cfg.api_key = Some("test-credential".to_owned());
            if def.default_base_url.is_empty() && def.kind == TtsProviderKind::OpenAiCompatible {
                cfg.base_url = Some("http://127.0.0.1:9/v1/".to_owned());
            }
            cfg.extra.insert(
                "secret_access_key".to_owned(),
                serde_json::json!("test-secret"),
            );
            let result = build_tts_client(cfg);
            if def.status == TtsStatus::Unsupported {
                match result {
                    Err(SpeechError::UnsupportedProvider(msg)) => {
                        assert!(msg.starts_with(def.id), "{msg}");
                        assert!(msg.contains(def.note), "{msg}");
                    }
                    Err(other) => {
                        panic!("{}: expected UnsupportedProvider, got {other:?}", def.id)
                    }
                    Ok(_) => panic!("{}: expected UnsupportedProvider, got Ok", def.id),
                }
            } else {
                let client =
                    result.unwrap_or_else(|e| panic!("{}: expected Ok build, got {e:?}", def.id));
                assert_eq!(client.id(), def.id);
            }
        }
    }

    #[cfg(feature = "kokoro")]
    #[test]
    fn kokoro_with_config_missing_model_degraded_state_and_debug() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut kcfg = KokoroConfig {
            model_path: dir.path().join("kokoro-v1.0.onnx"),
            voices_dir: dir.path().join("voices"),
            voice: "am_michael".to_owned(),
            auto_download: false,
            espeak_path: None,
            download_timeout_secs: 0,
        };
        match KokoroSynthesizer::with_config(kcfg.clone()) {
            Err(SpeechError::Provider(msg)) => {
                assert!(msg.contains("auto-download disabled"), "{msg}");
                assert!(msg.contains("kokoro-v1.0.onnx"), "{msg}");
            }
            Err(other) => panic!("expected Provider error, got {other:?}"),
            Ok(_) => panic!("expected missing-model error, got Ok"),
        }

        std::fs::write(&kcfg.model_path, b"placeholder").expect("write dummy model file");
        let synth = KokoroSynthesizer::with_config(kcfg.clone())
            .expect("builds once the model file exists");
        assert_eq!(synth.id(), "kokoro-local");
        assert!(synth.is_degraded());
        assert_eq!(
            synth.degraded_reason(),
            Some("espeak-ng not found; degraded rule-based G2P in use")
        );
        let debug = format!("{synth:?}");
        assert!(debug.contains("am_michael"), "{debug}");
        assert!(debug.contains("kokoro-v1.0.onnx"), "{debug}");

        kcfg.espeak_path = Some(dir.path().join("espeak-ng"));
        let synth = KokoroSynthesizer::with_config(kcfg).expect("builds with espeak configured");
        assert!(!synth.is_degraded());
        assert_eq!(synth.degraded_reason(), None);
    }

    #[tokio::test]
    async fn openai_factory_client_end_to_end_against_mock_server() {
        let server = MockHttpServer::start(vec![MockResponse::bytes(
            200,
            "audio/mpeg",
            b"fake-mp3-bytes".to_vec(),
        )])
        .await;
        let mut cfg = cfg_for("openai-audio-speech");
        cfg.api_key = Some("sk-test".to_owned());
        cfg.base_url = Some(server.base_url());
        let client = build_tts_client(cfg).expect("build openai client");
        assert_eq!(client.id(), "openai-audio-speech");
        assert_eq!(client.degraded_reason(), None);

        let stream = client
            .synthesize("hello world", "", &SynthesizeOptions::default())
            .await
            .expect("synthesize");
        assert_eq!(collect_bytes(stream).await, b"fake-mp3-bytes");

        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        let req = &requests[0];
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/audio/speech");
        assert_eq!(req.header("authorization"), Some("Bearer sk-test"));
        let body = req.body_json();
        assert_eq!(body["model"], "tts-1");
        assert_eq!(body["input"], "hello world");
        assert_eq!(body["voice"], "alloy");
        assert!(body.get("speed").is_none());
        assert!(body.get("response_format").is_none());
    }

    #[tokio::test]
    async fn openai_client_rejects_empty_text_without_network() {
        let server = MockHttpServer::start(Vec::<MockResponse>::new()).await;
        let mut cfg = cfg_for("openai-audio-speech");
        cfg.api_key = Some("sk-test".to_owned());
        cfg.base_url = Some(server.base_url());
        let client = build_tts_client(cfg).expect("build openai client");

        match client
            .synthesize("   ", "", &SynthesizeOptions::default())
            .await
        {
            Err(SpeechError::InvalidConfig(msg)) => {
                assert!(msg.contains("empty text"), "{msg}");
            }
            Err(other) => panic!("expected InvalidConfig, got {other:?}"),
            Ok(_) => panic!("expected InvalidConfig, got Ok"),
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn with_voice_seed_tiebreaks_and_option_overrides_reach_the_wire() {
        let server = MockHttpServer::start(vec![
            MockResponse::bytes(200, "audio/mpeg", b"one".to_vec()),
            MockResponse::bytes(200, "audio/mpeg", b"two".to_vec()),
            MockResponse::bytes(200, "audio/mpeg", b"three".to_vec()),
        ])
        .await;
        let base_cfg = |voice: Option<&str>| {
            let mut cfg = cfg_for("openai-audio-speech");
            cfg.api_key = Some("sk-test".to_owned());
            cfg.base_url = Some(server.base_url());
            cfg.voice = voice.map(str::to_owned);
            cfg
        };

        // No config voice: the call-voice seed wins over the catalog default.
        let client = build_tts_client_with_voice(base_cfg(None), "nova").expect("build with seed");
        let stream = client
            .synthesize("hi", "", &SynthesizeOptions::default())
            .await
            .expect("synthesize one");
        assert_eq!(collect_bytes(stream).await, b"one");

        // Config voice beats the seed; per-call model/speed/format win on the wire.
        let client =
            build_tts_client_with_voice(base_cfg(Some("echo")), "nova").expect("build cfg voice");
        let opts = SynthesizeOptions {
            model: Some("tts-1-hd".to_owned()),
            speed: Some(1.25),
            response_format: Some(AudioFormat::Opus),
            ..Default::default()
        };
        let stream = client
            .synthesize("hi", "", &opts)
            .await
            .expect("synthesize two");
        assert_eq!(collect_bytes(stream).await, b"two");

        // Blank config voice falls back to the (trimmed) seed.
        let client = build_tts_client_with_voice(base_cfg(Some("   ")), "  nova  ")
            .expect("build with blank cfg voice");
        let stream = client
            .synthesize("hi", "", &SynthesizeOptions::default())
            .await
            .expect("synthesize three");
        assert_eq!(collect_bytes(stream).await, b"three");

        let requests = server.requests();
        assert_eq!(requests.len(), 3);

        let first = requests[0].body_json();
        assert_eq!(first["voice"], "nova");
        assert_eq!(first["model"], "tts-1");
        assert!(first.get("speed").is_none());

        let second = requests[1].body_json();
        assert_eq!(second["voice"], "echo");
        assert_eq!(second["model"], "tts-1-hd");
        assert_eq!(second["speed"], serde_json::json!(1.25));
        assert_eq!(second["response_format"], "opus");

        let third = requests[2].body_json();
        assert_eq!(third["voice"], "nova");
    }
}
