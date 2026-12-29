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
//! - [`stt`]: the whole-utterance [`stt::SttClient`] trait and [`stt::SttRequest`].
//! - [`stt::openai`]: [`stt::OpenAiTranscribeClient`] — OpenAI-compatible
//!   multipart transcription (also Groq).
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
//! - Inserting transcripts into the composer.
//! - Resampling: local Whisper requires 16 kHz mono PCM.

pub mod stt;

/// Mono sample rate (Hz) shared by every STT provider.
pub const SAMPLE_RATE_HZ: u32 = 16_000;

#[cfg(feature = "whisper-local")]
pub use stt::WhisperLocalClient;
pub use stt::{OpenAiTranscribeClient, SttClient, SttError, SttRequest};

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
            SttError::Config("bad key".to_string()).to_string(),
            "configuration: bad key"
        );
        assert_eq!(
            SttError::Protocol("missing text".to_string()).to_string(),
            "protocol: missing text"
        );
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
}
