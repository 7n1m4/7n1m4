// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Text-to-speech synthesis for OpenAI-compatible services and local engines.
//!
//! [`build_tts_client`] selects a [`SpeechSynthesizer`] from [`TTS_PROVIDER_DEFS`].
//! OpenAI and compatible services use `POST /audio/speech`; OpenRouter audio uses
//! OpenAI chat completions with streamed PCM16 audio. For a custom speech endpoint,
//! choose `openai-compatible-audio-speech` and supply the service's API base URL.
//! The configured model id is sent unchanged, including any provider prefix.
//!
//! VOICEVOX, AivisSpeech and Player2 use their own protocols on loopback only.
//! Synthesis requests never follow redirects. Kokoro runs locally when the
//! `kokoro` feature is enabled. `speech-noop` returns an empty WAV without I/O.
//! Composition is handled by the calling application, not a separate HTTP service.
//! Entries without a standalone engine return [`SpeechError::UnsupportedProvider`]
//! rather than substituting another provider.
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

mod client_common;
#[cfg(feature = "kokoro")]
mod client_kokoro;
mod client_noop;
mod client_openai;
mod client_openrouter;
mod client_player2;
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
    fn catalog_has_unique_ids() {
        let expected_ids: HashSet<&str> = [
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
        ]
        .into_iter()
        .collect();
        assert_eq!(TTS_PROVIDER_DEFS.len(), 17);
        let seen: HashSet<&str> = TTS_PROVIDER_DEFS.iter().map(|d| d.id).collect();
        assert_eq!(seen.len(), TTS_PROVIDER_DEFS.len());
        assert_eq!(seen, expected_ids);

        let aliases: Vec<(&str, &str)> = TTS_PROVIDER_DEFS
            .iter()
            .filter_map(|d| d.alias_of.map(|target| (d.id, target)))
            .collect();
        assert_eq!(
            aliases,
            [
                ("chatterbox", "airi-audio-server"),
                ("openai-compatible-audio-speech", "openai-audio-speech"),
                ("aivis-speech", "voicevox"),
            ]
        );
    }

    #[test]
    fn catalog_status_counts_match_documented_split() {
        let expected_status = [
            ("speech-noop", TtsStatus::Ported),
            ("virtual-audio-studio", TtsStatus::Unsupported),
            ("kokoro-local", TtsStatus::Partial),
            ("moss-nano-local", TtsStatus::Unsupported),
            ("pocket-tts-local", TtsStatus::Unsupported),
            ("ming3-local", TtsStatus::Unsupported),
            ("airi-audio-server", TtsStatus::Ported),
            ("chatterbox", TtsStatus::Ported),
            ("openai-audio-speech", TtsStatus::Ported),
            ("openai-compatible-audio-speech", TtsStatus::Ported),
            ("comet-api-speech", TtsStatus::Ported),
            ("xai-audio-speech", TtsStatus::Ported),
            ("index-tts-vllm", TtsStatus::Ported),
            ("voicevox", TtsStatus::Ported),
            ("aivis-speech", TtsStatus::Ported),
            ("player2-speech", TtsStatus::Ported),
            ("openrouter-audio-speech", TtsStatus::Ported),
        ];
        assert_eq!(expected_status.len(), TTS_PROVIDER_DEFS.len());
        for (id, status) in expected_status {
            let def = find_tts_provider(id).unwrap_or_else(|| panic!("{id} missing from catalog"));
            assert_eq!(def.status, status, "{id}");
        }
        let count = |status: TtsStatus| {
            TTS_PROVIDER_DEFS
                .iter()
                .filter(|d| d.status == status)
                .count()
        };
        assert_eq!(count(TtsStatus::Ported), 12);
        assert_eq!(count(TtsStatus::Partial), 1);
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
            (TtsProviderKind::VoicevoxFamily, "\"voicevox-family\""),
            (TtsProviderKind::Player2, "\"player2\""),
            (TtsProviderKind::OpenRouterAudio, "\"open-router-audio\""),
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

    #[tokio::test]
    async fn tts_provider_config_default_is_empty_and_clone_preserves_fields() {
        let cfg = TtsProviderConfig::default();
        assert!(cfg.id.is_empty());
        assert_eq!(cfg.kind, None);
        assert_eq!(cfg.api_key, None);
        assert_eq!(cfg.base_url, None);
        assert_eq!(cfg.model, None);
        assert_eq!(cfg.voice, None);
        assert!(cfg.extra.is_empty());

        let mut cfg = TtsProviderConfig {
            id: "openai-compatible-audio-speech".to_owned(),
            kind: Some(TtsProviderKind::OpenAiCompatible),
            api_key: Some("test-key".to_owned()),
            base_url: Some("https://example.invalid/".to_owned()),
            model: Some("tts-1".to_owned()),
            voice: Some("nova".to_owned()),
            extra: serde_json::Map::new(),
        };
        cfg.extra
            .insert("instructions".to_owned(), serde_json::json!("softly"));
        let cloned = cfg.clone();
        assert_eq!(cloned.id, "openai-compatible-audio-speech");
        assert_eq!(cloned.kind, Some(TtsProviderKind::OpenAiCompatible));
        assert_eq!(cloned.api_key.as_deref(), Some("test-key"));
        assert_eq!(cloned.base_url.as_deref(), Some("https://example.invalid/"));
        assert_eq!(cloned.model.as_deref(), Some("tts-1"));
        assert_eq!(cloned.voice.as_deref(), Some("nova"));
        assert_eq!(cloned.extra["instructions"], serde_json::json!("softly"));

        // The stored provider fields must survive into the outgoing request.
        let server = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", [7, 8])]).await;
        let mut stored = cloned;
        stored.api_key = Some("sk-test".to_owned());
        stored.base_url = Some(server.base_url());
        let client = build_tts_client(stored).expect("build configured provider");
        let stream = client
            .synthesize("hello", "", &SynthesizeOptions::default())
            .await
            .expect("synthesize");
        assert_eq!(collect_bytes(stream).await, [7, 8]);
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].path, "/audio/speech");
        assert_eq!(requests[0].header("authorization"), Some("Bearer sk-test"));
        assert_eq!(
            requests[0].body_json(),
            serde_json::json!({
                "input": "hello",
                "voice": "nova",
                "model": "tts-1",
                "instructions": "softly",
            })
        );
    }

    #[test]
    fn synthesize_options_default_all_none_and_clone_preserves_fields() {
        let opts = SynthesizeOptions::default();
        assert_eq!(opts.model, None);
        assert_eq!(opts.speed, None);
        assert_eq!(opts.pitch, None);
        assert_eq!(opts.response_format, None);
        assert_eq!(opts.intonation, None);
        assert_eq!(opts.volume, None);
        assert!(opts.extra.is_empty());

        let mut opts = SynthesizeOptions {
            model: Some("tts-1-hd".to_owned()),
            speed: Some(1.25),
            pitch: Some(-0.5),
            response_format: Some(AudioFormat::Flac),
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
        assert_eq!(cloned.intonation, Some(0.4));
        assert_eq!(cloned.volume, Some(0.9));
        assert_eq!(cloned.extra["instructions"], serde_json::json!("calm"));

        opts.extra.insert(
            "instructions".to_owned(),
            serde_json::json!("edited source"),
        );
        let exercise = async {
            let server = MockHttpServer::start([
                MockResponse::bytes(200, "audio/flac", [1, 2, 3]),
                MockResponse::json(
                    200,
                    r#"{"kana":"テスト","speedScale":0.5,"pitchScale":0.2,"intonationScale":1.2,"volumeScale":1.1}"#,
                ),
                MockResponse::bytes(200, "audio/wav", [4, 5, 6]),
            ])
            .await;
            let mut cfg = cfg_for("openai-audio-speech");
            cfg.api_key = Some("sk-test".to_owned());
            cfg.base_url = Some(server.base_url());
            let openai = build_tts_client(cfg).expect("build OpenAI client");
            let stream = openai
                .synthesize("read this", "nova", &cloned)
                .await
                .expect("OpenAI synthesis");
            assert_eq!(collect_bytes(stream).await, [1, 2, 3]);

            let mut cfg = cfg_for("voicevox");
            cfg.base_url = Some(server.base_url());
            let voicevox = build_tts_client(cfg).expect("build VOICEVOX client");
            let stream = voicevox
                .synthesize("local & clear", "17", &cloned)
                .await
                .expect("VOICEVOX synthesis");
            assert_eq!(collect_bytes(stream).await, [4, 5, 6]);

            let requests = server.requests();
            assert_eq!(requests.len(), 3);
            for request in &requests {
                assert_eq!(request.method, "POST");
            }
            assert_eq!(requests[0].path, "/audio/speech");
            assert_eq!(
                requests[0].body_json(),
                serde_json::json!({
                    "input": "read this",
                    "voice": "nova",
                    "model": "tts-1-hd",
                    "speed": 1.25,
                    "response_format": "flac",
                    "instructions": "calm",
                })
            );
            assert_eq!(
                requests[1].path,
                "/audio_query?speaker=17&text=local%20%26%20clear"
            );
            assert_eq!(requests[2].path, "/synthesis?speaker=17");
            let body = requests[2].body_json();
            assert_eq!(body.as_object().unwrap().len(), 5, "only kana and scales");
            assert_eq!(body["kana"], "テスト");
            assert_eq!(body["speedScale"], 1.25);
            assert_eq!(body["pitchScale"], -0.5);
            assert!((body["intonationScale"].as_f64().unwrap() - 0.4).abs() < 1e-6);
            assert!((body["volumeScale"].as_f64().unwrap() - 0.9).abs() < 1e-6);
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), exercise)
                .await
                .expect("loopback synthesis timed out");
        });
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

    #[tokio::test]
    async fn factory_dispatches_every_catalog_id() {
        use crate::wav::wav_from_pcm16;
        let wav = wav_from_pcm16(&[1, 0, 255, 127], 24_000, 1);
        for def in TTS_PROVIDER_DEFS {
            // Kokoro needs an explicit on-disk config; covered separately below
            // with a tempdir so the factory loop never touches the real data dir.
            if def.id == "kokoro-local" {
                continue;
            }
            let mut cfg = cfg_for(def.id);
            cfg.api_key = Some("test-credential".to_owned());
            if def.status == TtsStatus::Unsupported {
                match build_tts_client(cfg) {
                    Err(SpeechError::UnsupportedProvider(msg)) => {
                        assert!(msg.starts_with(def.id), "{msg}");
                        assert!(msg.contains(def.note), "{msg}");
                    }
                    Err(other) => {
                        panic!("{}: expected UnsupportedProvider, got {other:?}", def.id)
                    }
                    Ok(_) => panic!("{}: expected UnsupportedProvider, got Ok", def.id),
                }
                continue;
            }

            // Operate each supported client against a scripted loopback server so
            // the loop proves synthesis, not just construction.
            let (responses, expected, voice) = match def.kind {
                TtsProviderKind::Noop => (Vec::new(), wav_from_pcm16(&[], 24_000, 1), ""),
                TtsProviderKind::OpenAiCompatible => (
                    vec![MockResponse::bytes(200, "audio/mpeg", [1, 2])],
                    vec![1, 2],
                    "",
                ),
                TtsProviderKind::VoicevoxFamily => (
                    vec![
                        MockResponse::json(200, r#"{"kana":"テスト"}"#),
                        MockResponse::bytes(200, "audio/wav", wav.as_slice()),
                    ],
                    wav.clone(),
                    "37",
                ),
                TtsProviderKind::Player2 => (
                    vec![MockResponse::json(200, r#"{"data":"AQID"}"#)],
                    vec![1, 2, 3],
                    "",
                ),
                TtsProviderKind::OpenRouterAudio => (
                    vec![MockResponse::sse(concat!(
                        r#"data: {"choices":[{"delta":{"audio":{"data":"AQIDBA=="}}}]}"#,
                        "\n\ndata: [DONE]\n\n"
                    ))],
                    wav_from_pcm16(&[1, 2, 3, 4], 24_000, 1),
                    "",
                ),
                kind => panic!("{}: unhandled catalog kind {kind:?}", def.id),
            };
            let server = MockHttpServer::start(responses).await;
            if def.kind != TtsProviderKind::Noop {
                cfg.base_url = Some(server.base_url());
            }
            let client = build_tts_client(cfg)
                .unwrap_or_else(|e| panic!("{}: expected Ok build, got {e:?}", def.id));
            assert_eq!(client.id(), def.id);
            let stream = client
                .synthesize("hello", voice, &SynthesizeOptions::default())
                .await
                .unwrap_or_else(|e| panic!("{}: synthesize failed: {e:?}", def.id));
            assert_eq!(collect_bytes(stream).await, expected, "{}", def.id);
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
