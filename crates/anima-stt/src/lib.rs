// SPDX-License-Identifier: MIT

//! Speech-to-text clients.
//!
//! No toolkit dependencies — pure tokio / reqwest. The default-on
//! `whisper-local` feature adds the on-device engine and its `whisper-rs`
//! native dependency. Disable default features for cloud-only builds. The model
//! download path lives on `stt::whisper_local::model_path` when enabled.
//!
//! Module map:
//!
//! - [`stt`]: the whole-blob [`stt::SttClient`] trait plus streaming
//!   [`stt::SttStream`] sessions over the shared [`stt::SttEvent`] vocabulary.
//! - [`stt::openai`]: [`stt::OpenAiTranscribeClient`] — OpenAI-compatible
//!   multipart transcription (also Groq).
//! - [`stt::deepgram`]: [`stt::DeepgramStreamingClient`] — Deepgram WS
//!   streaming.
//! - [`stt::aliyun`]: [`stt::AliyunNlsClient`] — Alibaba Cloud NLS
//!   `SpeechTranscriber` WS streaming.
//! - `stt::whisper_local`: `stt::WhisperLocalClient` — on-device
//!   whisper.cpp whole-blob transcription (requires `whisper-local`).
//!
//! # Testing
//!
//! `cargo test -p anima-stt --all-targets`. The OpenAI-compatible path runs
//! against an in-process mock TCP server (`tests/common/mod.rs`, raw HTTP/1.1).
//! Whisper tests skip gracefully when their model cannot be obtained; set
//! `AIRI_QT_WHISPER_SKIP_DOWNLOAD=1` to exercise only the cache-hit path.
//!
//! # Deliberately out of scope
//!
//! - Echo cancellation / duplex self-listening.
//! - Composer transcript injection (bridge wiring, later phase).
//! - Resampling: non-16 kHz devices error out.
//! - Aliyun AK/SK token exchange — [`stt::AliyunNlsConfig::token`] is
//!   pre-issued.
//! - Hot-swapping streaming providers mid-session.

pub mod stt;

/// Mono sample rate (Hz) shared by every STT provider.
pub const SAMPLE_RATE_HZ: u32 = 16_000;

#[cfg(feature = "whisper-local")]
pub use stt::WhisperLocalClient;
pub use stt::{
    AliyunNlsClient, AliyunNlsConfig, DeepgramStreamingClient, OpenAiTranscribeClient, SttClient,
    SttError, SttEvent, SttRequest, SttStream,
};

#[cfg(test)]
mod tdd_w035_tests {
    use super::*;

    fn request(pcm: Vec<i16>, sample_rate: u32) -> SttRequest {
        SttRequest {
            pcm_s16le: pcm,
            sample_rate,
            language: None,
            model: None,
            prompt: None,
        }
    }

    #[test]
    fn sample_rate_constant_and_request_duration_edges() {
        assert_eq!(SAMPLE_RATE_HZ, 16_000);
        // Empty audio is 0 ms even at the canonical rate.
        assert_eq!(request(Vec::new(), SAMPLE_RATE_HZ).duration_ms(), 0);
        // Half a second at 16 kHz, and integer-division flooring just below it.
        assert_eq!(request(vec![0; 8_000], SAMPLE_RATE_HZ).duration_ms(), 500);
        assert_eq!(request(vec![0; 7_999], SAMPLE_RATE_HZ).duration_ms(), 499);
        // A zero rate yields 0 rather than dividing by zero.
        assert_eq!(request(vec![0; 123], 0).duration_ms(), 0);
        // The computation is rate-generic, not hard-coded to 16 kHz.
        assert_eq!(request(vec![0; 44_100], 44_100).duration_ms(), 1_000);
    }

    #[test]
    fn request_clone_is_deep_and_preserves_optional_fields() {
        let original = SttRequest {
            pcm_s16le: vec![1, -2, 3],
            sample_rate: SAMPLE_RATE_HZ,
            language: Some("zh".to_string()),
            model: Some("whisper-large-v3".to_string()),
            prompt: Some("names: Anima".to_string()),
        };
        let mut cloned = original.clone();
        cloned.pcm_s16le.push(4);
        cloned.language = Some("en".to_string());

        assert_eq!(original.pcm_s16le, vec![1, -2, 3]);
        assert_eq!(original.language.as_deref(), Some("zh"));
        assert_eq!(original.model.as_deref(), Some("whisper-large-v3"));
        assert_eq!(original.prompt.as_deref(), Some("names: Anima"));
        assert_eq!(cloned.pcm_s16le.len(), 4);
    }

    #[test]
    fn stt_error_display_for_owned_variants() {
        assert_eq!(
            SttError::Provider {
                status: 429,
                body: "slow down".to_string()
            }
            .to_string(),
            "provider returned HTTP 429: slow down"
        );
        assert_eq!(
            SttError::WebSocket("socket closed".to_string()).to_string(),
            "websocket error: socket closed"
        );
        assert_eq!(
            SttError::Config("bad key".to_string()).to_string(),
            "configuration: bad key"
        );
        assert_eq!(
            SttError::Protocol("missing text".to_string()).to_string(),
            "protocol: missing text"
        );
        assert_eq!(SttError::Finished.to_string(), "stream is already finished");
    }

    #[test]
    fn stt_error_from_io_preserves_message_as_source() {
        use std::error::Error as _;

        let err: SttError =
            std::io::Error::new(std::io::ErrorKind::InvalidData, "disk gone").into();
        assert!(matches!(err, SttError::Io(_)));
        assert_eq!(err.to_string(), "io: disk gone");
        let source = err.source().expect("io variant carries a source error");
        assert_eq!(source.to_string(), "disk gone");
    }

    #[test]
    fn stt_event_clone_equality_and_variant_distinction() {
        let interim = SttEvent::Interim {
            text: "hello".to_string(),
        };
        assert_eq!(interim, interim.clone());
        // Same text in a different variant is a different event.
        assert_ne!(
            interim,
            SttEvent::Final {
                text: "hello".to_string()
            }
        );
        assert_ne!(
            interim,
            SttEvent::Error {
                message: "hello".to_string()
            }
        );
        assert!(format!("{interim:?}").contains("\"hello\""));
    }

    #[test]
    fn root_openai_client_defaults_and_debug_hides_key() {
        let client = OpenAiTranscribeClient::new(
            "https://example.test/v1///",
            Some("sk-secret".to_string()),
        );
        assert_eq!(client.base_url(), "https://example.test/v1");
        let debug = format!("{client:?}");
        assert!(
            debug.contains("whisper-1"),
            "debug should show default model: {debug}"
        );
        assert!(debug.contains("api_key_configured: true"), "{debug}");
        assert!(
            !debug.contains("sk-secret"),
            "debug must not leak the key: {debug}"
        );

        let keyless = OpenAiTranscribeClient::new("https://example.test", Some("   ".to_string()));
        let debug = format!("{keyless:?}");
        assert!(debug.contains("api_key_configured: false"), "{debug}");
    }

    #[test]
    fn root_openai_with_model_and_id_via_trait() {
        let client = OpenAiTranscribeClient::new("https://example.test/v1", None)
            .with_model("whisper-large-v3-turbo");
        assert!(format!("{client:?}").contains("whisper-large-v3-turbo"));
        let boxed: Box<dyn SttClient> = Box::new(client);
        assert_eq!(boxed.id(), "openai-compatible");
    }

    #[test]
    fn root_deepgram_builder_chain_builds_exact_listen_url() {
        let client = DeepgramStreamingClient::new(Some("dg-key".to_string()))
            .expect("non-empty key constructs")
            .with_base_url("ws://127.0.0.1:40123///")
            .with_model("nova-2")
            .with_language("de");
        assert_eq!(
            client.listen_url(),
            "ws://127.0.0.1:40123/v1/listen?model=nova-2&interim_results=true\
             &encoding=linear16&sample_rate=16000&channels=1&language=de"
        );
    }

    #[test]
    fn root_deepgram_blank_key_is_config_error_with_message() {
        match DeepgramStreamingClient::new(Some("   ".to_string())) {
            Err(SttError::Config(message)) => {
                assert!(message.contains("api_key"), "unexpected message: {message}");
            }
            Err(other) => panic!("expected Config error, got {other:?}"),
            Ok(_) => panic!("blank api key must not construct a client"),
        }
    }

    #[test]
    fn client_debug_output_redacts_secrets() {
        let deepgram = DeepgramStreamingClient::new(Some("dg-top-secret".to_string())).unwrap();
        let debug = format!("{deepgram:?}");
        assert!(debug.contains("api_key_configured: true"), "{debug}");
        assert!(
            !debug.contains("dg-top-secret"),
            "debug leaked key: {debug}"
        );

        let config = AliyunNlsConfig {
            app_key: "app-secret".to_string(),
            token: "token-secret".to_string(),
            ..AliyunNlsConfig::default()
        };
        let aliyun = AliyunNlsClient::new(config).unwrap();
        let debug = format!("{aliyun:?}");
        assert!(debug.contains("cn-shanghai"), "{debug}");
        assert!(debug.contains("app_key_configured: true"), "{debug}");
        assert!(debug.contains("token_configured: true"), "{debug}");
        assert!(
            !debug.contains("app-secret"),
            "debug leaked app key: {debug}"
        );
        assert!(
            !debug.contains("token-secret"),
            "debug leaked token: {debug}"
        );
    }

    #[test]
    fn aliyun_default_config_values() {
        let config = AliyunNlsConfig::default();
        assert_eq!(config.region, "cn-shanghai");
        assert!(config.app_key.is_empty());
        assert!(config.token.is_empty());
        assert!(config.enable_intermediate_result);
        assert_eq!(config.max_sentence_silence_ms, None);
        assert!(config.enable_punctuation_prediction);
        assert!(config.enable_inverse_text_normalization);
        assert_eq!(config, config.clone());
    }

    #[test]
    fn aliyun_unknown_and_internal_region_urls_via_client() {
        let base = AliyunNlsConfig {
            app_key: "app".to_string(),
            token: "tok".to_string(),
            ..AliyunNlsConfig::default()
        };
        // Unknown regions keep the public gateway pattern (occurrence not in
        // the sibling module mapping test, which only covers known regions).
        let unknown = AliyunNlsClient::new(AliyunNlsConfig {
            region: "eu-west-1".to_string(),
            ..base.clone()
        })
        .unwrap();
        assert_eq!(
            unknown.ws_url(),
            "wss://nls-gateway-eu-west-1.aliyuncs.com/ws/v1"
        );
        assert_eq!(
            unknown.handshake_url(),
            "wss://nls-gateway-eu-west-1.aliyuncs.com/ws/v1?token=tok"
        );

        let internal = AliyunNlsClient::new(AliyunNlsConfig {
            region: "cn-beijing-internal".to_string(),
            ..base
        })
        .unwrap();
        assert_eq!(
            internal.ws_url(),
            "wss://nls-gateway-cn-beijing-internal.aliyuncs.com:80/ws/v1"
        );
        // The stt-root re-export of the URL helper agrees with the client.
        assert_eq!(
            stt::parse_aliyun_ws_url("eu-west-1"),
            "wss://nls-gateway-eu-west-1.aliyuncs.com/ws/v1"
        );
    }

    #[test]
    fn aliyun_whitespace_credentials_rejected_and_lower_silence_bound_ok() {
        let whitespace_app = AliyunNlsConfig {
            app_key: "   ".to_string(),
            token: "tok".to_string(),
            ..AliyunNlsConfig::default()
        };
        match AliyunNlsClient::new(whitespace_app) {
            Err(SttError::Config(message)) => {
                assert!(message.contains("app_key"), "unexpected message: {message}");
            }
            other => panic!("whitespace app_key must be a Config error, got {other:?}"),
        }

        let whitespace_token = AliyunNlsConfig {
            app_key: "app".to_string(),
            token: "  ".to_string(),
            ..AliyunNlsConfig::default()
        };
        match AliyunNlsClient::new(whitespace_token) {
            Err(SttError::Config(message)) => {
                assert!(message.contains("token"), "unexpected message: {message}");
            }
            other => panic!("whitespace token must be a Config error, got {other:?}"),
        }

        // Lower boundary of the documented 200..=2000 ms range is accepted.
        let lower_bound = AliyunNlsConfig {
            app_key: "app".to_string(),
            token: "tok".to_string(),
            max_sentence_silence_ms: Some(200),
            ..AliyunNlsConfig::default()
        };
        assert!(AliyunNlsClient::new(lower_bound).is_ok());
    }

    #[test]
    fn aliyun_start_payload_omits_silence_when_none_and_propagates_false_flags() {
        let config = AliyunNlsConfig {
            app_key: "my-app".to_string(),
            token: "my-token".to_string(),
            enable_intermediate_result: false,
            max_sentence_silence_ms: None,
            enable_punctuation_prediction: false,
            enable_inverse_text_normalization: false,
            ..AliyunNlsConfig::default()
        };
        let client = AliyunNlsClient::new(config).unwrap();
        let payload = client.start_payload("task-1", "msg-1");
        assert_eq!(payload["payload"]["enable_intermediate_result"], false);
        assert_eq!(payload["payload"]["enable_punctuation_prediction"], false);
        assert_eq!(
            payload["payload"]["enable_inverse_text_normalization"],
            false
        );
        assert!(
            payload["payload"].get("max_sentence_silence").is_none(),
            "silence key must be omitted when unset: {payload}"
        );
        let stop = client.stop_payload("task-1", "msg-2");
        assert_eq!(stop["header"]["appkey"], "my-app");
        assert_eq!(stop["header"]["task_id"], "task-1");
        assert_eq!(stop["header"]["message_id"], "msg-2");
    }

    #[tokio::test]
    async fn root_trait_dispatch_rejects_empty_pcm_before_network_or_model() {
        // OpenAI-compatible: empty blob fails before any HTTP attempt, so a
        // routable-but-dead loopback port is never contacted.
        let openai: Box<dyn SttClient> =
            Box::new(OpenAiTranscribeClient::new("http://127.0.0.1:1", None));
        match openai
            .transcribe_pcm(request(Vec::new(), SAMPLE_RATE_HZ))
            .await
        {
            Err(SttError::Config(message)) => {
                assert!(message.contains("empty"), "unexpected message: {message}");
            }
            other => panic!("expected empty-PCM Config error, got {other:?}"),
        }
    }

    #[cfg(feature = "whisper-local")]
    #[tokio::test]
    async fn root_whisper_trait_dispatch_reports_missing_model() {
        // Exercise the crate-root trait object with a nonexistent explicit model.
        let whisper: Box<dyn SttClient> = Box::new(
            WhisperLocalClient::new(Some(std::path::PathBuf::from(
                "/nonexistent/airi-test/ggml.bin",
            )))
            .with_language("zh"),
        );
        assert_eq!(whisper.id(), "whisper-local");
        match whisper
            .transcribe_pcm(request(vec![0; 16], SAMPLE_RATE_HZ))
            .await
        {
            Err(SttError::Config(message)) => {
                assert!(
                    message.contains("not found"),
                    "missing explicit model must be reported verbatim: {message}"
                );
            }
            other => panic!("expected missing-model Config error, got {other:?}"),
        }
    }

    #[cfg(feature = "whisper-local")]
    #[test]
    fn root_whisper_client_debug_shows_language_and_unloaded_model() {
        let client =
            WhisperLocalClient::new(Some(std::path::PathBuf::from("/models/ggml-base.en.bin")))
                .with_language("en");
        let debug = format!("{client:?}");
        assert!(debug.contains("/models/ggml-base.en.bin"), "{debug}");
        assert!(debug.contains("\"en\""), "{debug}");
        assert!(debug.contains("model_loaded: false"), "{debug}");
    }

    #[tokio::test]
    async fn stream_lifecycle_send_finish_and_finished_errors() {
        use std::time::Duration;

        let mut channels = stt::stream_channels(false);
        assert!(
            channels.started_rx.is_none(),
            "ungated channels carry no start gate"
        );
        let stream: SttStream = channels.stream;
        assert!(format!("{stream:?}").contains("SttStream"));

        stream.send_pcm(&[7, -8]).await.expect("send before finish");
        stream.finish().await.expect("first finish");

        assert!(matches!(
            stream.send_pcm(&[1]).await,
            Err(SttError::Finished)
        ));
        assert!(matches!(stream.finish().await, Err(SttError::Finished)));

        // The queued frames arrive in order: PCM first, then the close command.
        let first = tokio::time::timeout(Duration::from_secs(2), channels.audio_rx.recv())
            .await
            .expect("pcm command arrives promptly")
            .expect("audio receiver stays open");
        match first {
            stt::StreamCommand::Pcm(samples) => assert_eq!(samples, vec![7, -8]),
            stt::StreamCommand::Close => panic!("close must follow the pcm frame"),
        }
        let second = tokio::time::timeout(Duration::from_secs(2), channels.audio_rx.recv())
            .await
            .expect("close command arrives promptly")
            .expect("audio receiver stays open");
        assert!(matches!(second, stt::StreamCommand::Close));
    }
}
