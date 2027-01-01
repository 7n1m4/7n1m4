// SPDX-License-Identifier: MIT

//! Speech error type shared by all clients.

/// Error type for speech synthesis and playback.
#[derive(Debug, thiserror::Error)]
pub enum SpeechError {
    /// I/O or transport failure talking to the provider.
    #[error("transport error: {0}")]
    Transport(#[from] reqwest::Error),
    /// Invalid or incomplete provider configuration.
    #[error("invalid config: {0}")]
    InvalidConfig(String),
    /// Provider is registered in the catalog but not ported to Rust.
    #[error("unsupported provider: {0}")]
    UnsupportedProvider(String),
    /// The provider returned a non-success status or an undecodable payload.
    #[error("provider error: {0}")]
    Provider(String),
    /// Local espeak-ng binary could not be spawned / exited non-zero (Kokoro G2P).
    #[error("espeak error: {0}")]
    Espeak(String),
    /// Local I/O failure (model files, voice bins).
    #[error("io error: {0}")]
    Io(String),
}

impl From<std::io::Error> for SpeechError {
    fn from(err: std::io::Error) -> Self {
        SpeechError::Io(format!("io: {err}"))
    }
}

#[cfg(test)]
mod tdd_w003_tests {
    use super::SpeechError;
    use crate::test_http::{MockHttpServer, MockResponse};
    use std::io;

    fn io_payload(err: &SpeechError) -> Option<&str> {
        match err {
            SpeechError::Io(payload) => Some(payload.as_str()),
            _ => None,
        }
    }

    fn read_file_via_speech_error(path: &std::path::Path) -> Result<Vec<u8>, SpeechError> {
        let bytes = std::fs::read(path)?;
        Ok(bytes)
    }

    fn boxed_provider_error() -> Result<(), Box<dyn std::error::Error>> {
        Err::<(), SpeechError>(SpeechError::Provider("upstream exploded".to_owned()))?;
        Ok(())
    }

    #[test]
    fn display_invalid_config_includes_prefix_and_payload() {
        let err = SpeechError::InvalidConfig("missing model path".to_owned());
        assert_eq!(err.to_string(), "invalid config: missing model path");
        assert_eq!(format!("{err}"), "invalid config: missing model path");
    }

    #[test]
    fn display_unsupported_provider_includes_prefix_and_payload() {
        let err = SpeechError::UnsupportedProvider("moss-nano-local".to_owned());
        assert_eq!(err.to_string(), "unsupported provider: moss-nano-local");
    }

    #[test]
    fn display_provider_includes_prefix_and_payload() {
        let err = SpeechError::Provider("tts returned 429: too many requests".to_owned());
        assert_eq!(
            err.to_string(),
            "provider error: tts returned 429: too many requests"
        );
    }

    #[test]
    fn display_espeak_includes_prefix_and_payload() {
        let err = SpeechError::Espeak("espeak-ng exited with status 1".to_owned());
        assert_eq!(
            err.to_string(),
            "espeak error: espeak-ng exited with status 1"
        );
    }

    #[test]
    fn display_io_variant_includes_prefix_and_payload() {
        let err = SpeechError::Io("cannot open voice/model.bin".to_owned());
        assert_eq!(err.to_string(), "io error: cannot open voice/model.bin");
    }

    #[test]
    fn display_empty_payloads_keep_their_prefixes() {
        let cases: [(SpeechError, &str); 5] = [
            (
                SpeechError::InvalidConfig(String::new()),
                "invalid config: ",
            ),
            (
                SpeechError::UnsupportedProvider(String::new()),
                "unsupported provider: ",
            ),
            (SpeechError::Provider(String::new()), "provider error: "),
            (SpeechError::Espeak(String::new()), "espeak error: "),
            (SpeechError::Io(String::new()), "io error: "),
        ];
        for (err, expected) in cases {
            assert_eq!(err.to_string(), expected);
        }
    }

    #[test]
    fn display_preserves_unicode_newlines_and_format_braces_verbatim() {
        let payload = "héllo {0} %s \nsecond line \"quoted\" \t tabbed 💬".to_owned();
        let err = SpeechError::Provider(payload.clone());
        assert_eq!(err.to_string(), format!("provider error: {payload}"));
        let err = SpeechError::InvalidConfig(payload.clone());
        assert_eq!(err.to_string(), format!("invalid config: {payload}"));
    }

    #[test]
    fn display_very_long_payload_is_not_truncated() {
        let payload = "x".repeat(10_000);
        let err = SpeechError::Espeak(payload.clone());
        let shown = err.to_string();
        assert_eq!(shown.len(), "espeak error: ".len() + payload.len());
        assert!(shown.starts_with("espeak error: xxxx"));
        assert!(shown.ends_with("xxxx"));
    }

    #[test]
    fn same_payload_in_different_variants_has_distinct_display_and_debug() {
        let payload = "same payload".to_owned();
        let io_err = SpeechError::Io(payload.clone());
        let provider_err = SpeechError::Provider(payload.clone());
        let config_err = SpeechError::InvalidConfig(payload.clone());
        let espeak_err = SpeechError::Espeak(payload);
        assert_eq!(io_err.to_string(), "io error: same payload");
        assert_eq!(provider_err.to_string(), "provider error: same payload");
        assert_eq!(config_err.to_string(), "invalid config: same payload");
        assert_eq!(espeak_err.to_string(), "espeak error: same payload");
        assert_ne!(io_err.to_string(), provider_err.to_string());
        assert_ne!(format!("{io_err:?}"), format!("{provider_err:?}"));
    }

    #[tokio::test]
    async fn debug_string_variants_name_the_variant_and_show_payload() {
        let cases: [(String, &str); 5] = [
            (
                format!("{:?}", SpeechError::InvalidConfig("bad-voice".to_owned())),
                "InvalidConfig(\"bad-voice\")",
            ),
            (
                format!("{:?}", SpeechError::UnsupportedProvider("coqui".to_owned())),
                "UnsupportedProvider(\"coqui\")",
            ),
            (
                format!("{:?}", SpeechError::Provider("503 down".to_owned())),
                "Provider(\"503 down\")",
            ),
            (
                format!("{:?}", SpeechError::Espeak("spawn failed".to_owned())),
                "Espeak(\"spawn failed\")",
            ),
            (
                format!("{:?}", SpeechError::Io("open failed".to_owned())),
                "Io(\"open failed\")",
            ),
        ];
        for (debug, expected) in cases {
            assert_eq!(debug, expected);
        }

        // A real provider failure logs useful variant context without leaking the key.
        let server = MockHttpServer::start([MockResponse::text(401, "bad key")]).await;
        let client = crate::build_tts_client(crate::TtsProviderConfig {
            id: "openai-audio-speech".into(),
            api_key: Some("sk-super-secret-key".into()),
            base_url: Some(server.base_url()),
            ..Default::default()
        })
        .expect("build loopback speech client");
        let err = match client
            .synthesize("hello", "alloy", &crate::SynthesizeOptions::default())
            .await
        {
            Err(err) => err,
            Ok(_) => panic!("401 must not yield an audio stream"),
        };
        let debug = format!("{err:?}");
        assert!(debug.starts_with("Provider("), "{debug}");
        assert!(debug.contains("401"), "{debug}");
        assert!(!debug.contains("sk-super-secret-key"), "{debug}");
        assert!(!err.to_string().contains("sk-super-secret-key"));
    }

    #[test]
    fn debug_escapes_quotes_and_newlines_in_payload() {
        let err = SpeechError::Provider("line one\nline \"two\"".to_owned());
        let debug = format!("{err:?}");
        assert_eq!(debug, "Provider(\"line one\\nline \\\"two\\\"\")");
        // Display must keep the payload verbatim, unlike Debug.
        assert_eq!(err.to_string(), "provider error: line one\nline \"two\"");
    }

    #[tokio::test]
    async fn string_variants_have_no_error_source() {
        let cases = [
            SpeechError::InvalidConfig("cfg".to_owned()),
            SpeechError::UnsupportedProvider("nope".to_owned()),
            SpeechError::Provider("boom".to_owned()),
            SpeechError::Espeak("espeak boom".to_owned()),
            SpeechError::Io("io boom".to_owned()),
            SpeechError::Io("io: model missing".to_owned()),
        ];
        for err in &cases {
            assert!(
                std::error::Error::source(err).is_none(),
                "string variant must not expose a source: {err:?}"
            );
            assert!(
                !err.to_string().is_empty(),
                "string variant must still carry actionable text"
            );
        }

        // Local failures retain their OS cause in the displayed message even without a source.
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "model.bin missing");
        let local = SpeechError::from(io_err);
        assert!(std::error::Error::source(&local).is_none());
        assert!(
            local.to_string().contains("model.bin missing"),
            "display must retain the OS cause: {local}"
        );

        // Transport failures expose the underlying reqwest error for diagnostics.
        let server = MockHttpServer::start([MockResponse::drop_connection()]).await;
        let reqwest_err = reqwest::Client::new()
            .get(server.url("/drop"))
            .send()
            .await
            .expect_err("dropped connection must fail");
        let transport = SpeechError::from(reqwest_err);
        assert!(
            std::error::Error::source(&transport)
                .and_then(|source| source.downcast_ref::<reqwest::Error>())
                .is_some(),
            "transport must expose its reqwest cause: {transport:?}"
        );
    }

    #[tokio::test]
    async fn speech_error_is_usable_as_dyn_error_and_downcasts_back() {
        fn assert_send_sync_static<T: Send + Sync + 'static>() {}
        assert_send_sync_static::<SpeechError>();

        let boxed: Box<dyn std::error::Error> =
            Box::new(SpeechError::InvalidConfig("no api key".to_owned()));
        assert_eq!(boxed.to_string(), "invalid config: no api key");
        assert_eq!(format!("{boxed:?}"), "InvalidConfig(\"no api key\")");
        assert!(boxed.downcast_ref::<SpeechError>().is_some());
        assert!(boxed.source().is_none());

        let boxed_io: Box<dyn std::error::Error> =
            Box::new(SpeechError::Io("io: disk full".to_owned()));
        assert_eq!(boxed_io.to_string(), "io error: io: disk full");
        assert!(matches!(
            boxed_io.downcast_ref::<SpeechError>(),
            Some(SpeechError::Io(payload)) if payload == "io: disk full"
        ));

        // The app boundary: a real provider rejection boxes into a typed error.
        let server = MockHttpServer::start([MockResponse::text(500, "server down")]).await;
        let client = crate::build_tts_client(crate::TtsProviderConfig {
            id: "openai-audio-speech".into(),
            api_key: Some("test-key".into()),
            base_url: Some(server.base_url()),
            ..Default::default()
        })
        .expect("build loopback speech client");
        let boxed: Box<dyn std::error::Error> = match client
            .synthesize("hello", "alloy", &crate::SynthesizeOptions::default())
            .await
        {
            Err(err) => Box::new(err),
            Ok(_) => panic!("500 must not yield an audio stream"),
        };
        assert!(
            boxed
                .to_string()
                .starts_with("provider error: openai-audio-speech answered 500 for audio/speech: "),
            "{boxed}"
        );
        assert!(boxed.downcast_ref::<SpeechError>().is_some());
    }

    #[tokio::test]
    async fn question_mark_converts_speech_error_into_boxed_dyn_error() {
        let err = boxed_provider_error().expect_err("helper must surface the provider error");
        assert_eq!(err.to_string(), "provider error: upstream exploded");
        assert!(err.downcast_ref::<SpeechError>().is_some());

        // A real provider failure through `?` reaches the UI with an intelligible message.
        async fn synthesize(
            client: std::sync::Arc<dyn crate::SpeechSynthesizer>,
        ) -> Result<crate::types::AudioStream, Box<dyn std::error::Error>> {
            Ok(client
                .synthesize("hello", "alloy", &crate::SynthesizeOptions::default())
                .await?)
        }
        let server = MockHttpServer::start([MockResponse::text(503, "busy")]).await;
        let client = crate::build_tts_client(crate::TtsProviderConfig {
            id: "openai-audio-speech".into(),
            api_key: Some("test-key".into()),
            base_url: Some(server.base_url()),
            ..Default::default()
        })
        .expect("build loopback speech client");
        let err = synthesize(client).await.err().expect("503 must surface");
        assert_eq!(
            err.to_string(),
            "provider error: openai-audio-speech answered 503 for audio/speech: busy"
        );
        assert!(err.downcast_ref::<SpeechError>().is_some());
    }

    #[test]
    fn from_io_error_new_not_found_wraps_custom_message_with_io_prefix() {
        let io_err = io::Error::new(io::ErrorKind::NotFound, "model file missing");
        let err = SpeechError::from(io_err);
        assert_eq!(io_payload(&err), Some("io: model file missing"));
        assert_eq!(err.to_string(), "io error: io: model file missing");
        assert_eq!(format!("{err:?}"), "Io(\"io: model file missing\")");
    }

    #[test]
    fn from_io_error_new_preserves_message_for_other_kinds() {
        for (kind, message) in [
            (io::ErrorKind::PermissionDenied, "voice bin unreadable"),
            (io::ErrorKind::AlreadyExists, "cache entry already written"),
            (io::ErrorKind::InvalidInput, "empty phoneme sequence"),
            (io::ErrorKind::TimedOut, "synthesis timed out"),
            (io::ErrorKind::ConnectionRefused, "local server refused"),
        ] {
            let err = SpeechError::from(io::Error::new(kind, message));
            assert_eq!(io_payload(&err), Some(format!("io: {message}").as_str()));
            assert_eq!(err.to_string(), format!("io error: io: {message}"));
            assert!(std::error::Error::source(&err).is_none());
        }
    }

    #[test]
    fn from_io_error_from_kind_uses_std_error_display_text() {
        for kind in [
            io::ErrorKind::NotFound,
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::ConnectionRefused,
        ] {
            let io_err = io::Error::from(kind);
            let expected_io_display = io_err.to_string();
            assert!(
                !expected_io_display.is_empty(),
                "std io::Error from {kind:?} must have display text to embed"
            );
            let err = SpeechError::from(io_err);
            let shown = err.to_string();
            assert_eq!(
                io_payload(&err),
                Some(format!("io: {expected_io_display}").as_str())
            );
            assert_eq!(shown, format!("io error: io: {expected_io_display}"));
            assert!(
                !shown.starts_with("io error: io: io:"),
                "kind-only error must not double the prefix: {shown}"
            );
            assert!(
                shown.len() > "io error: io: ".len(),
                "diagnostic must carry the OS text: {shown}"
            );
        }
    }

    #[test]
    fn from_io_error_with_empty_message_yields_bare_io_prefix() {
        let err = SpeechError::from(io::Error::new(io::ErrorKind::InvalidInput, ""));
        assert_eq!(io_payload(&err), Some("io: "));
        assert_eq!(err.to_string(), "io error: io: ");
    }

    #[test]
    fn from_io_error_with_unicode_and_newline_message_is_preserved() {
        let message = "modèle introuvable\ncfg/broken 💥".to_owned();
        let err = SpeechError::from(io::Error::new(io::ErrorKind::NotFound, message.clone()));
        assert_eq!(io_payload(&err), Some(format!("io: {message}").as_str()));
        assert_eq!(err.to_string(), format!("io error: io: {message}"));
    }

    #[test]
    fn io_error_into_operator_selects_io_variant() {
        let io_err = io::Error::new(io::ErrorKind::PermissionDenied, "cannot write cache");
        let err: SpeechError = io_err.into();
        assert!(matches!(&err, SpeechError::Io(payload) if payload == "io: cannot write cache"));
        assert_eq!(err.to_string(), "io error: io: cannot write cache");
    }

    #[test]
    fn question_mark_converts_real_missing_file_io_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("definitely-not-there-model.bin");
        let err = read_file_via_speech_error(&missing).expect_err("missing file must fail");
        let shown = err.to_string();
        assert!(
            shown.starts_with("io error: io: "),
            "missing-file error must carry both prefixes, got: {shown}"
        );
        assert!(
            shown.contains(&missing.to_string_lossy().to_string())
                || shown.to_lowercase().contains("no such file"),
            "missing-file error should mention the OS failure or path, got: {shown}"
        );
        assert!(matches!(&err, SpeechError::Io(_)));
    }

    #[test]
    fn question_mark_converts_reading_a_directory_io_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let io_err = std::fs::read(dir.path()).expect_err("reading a directory must fail");
        let expected_io_display = io_err.to_string();
        let err = SpeechError::from(io_err);
        assert_eq!(
            err.to_string(),
            format!("io error: io: {expected_io_display}")
        );
        assert_eq!(
            io_payload(&err),
            Some(format!("io: {expected_io_display}").as_str())
        );
    }

    #[test]
    fn successful_file_read_through_speech_error_helper_round_trips_bytes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("voice.bin");
        std::fs::write(&file, b"RIFF fake wav").expect("write fixture");
        let bytes = read_file_via_speech_error(&file).expect("read must succeed");
        assert_eq!(bytes, b"RIFF fake wav");
    }

    #[tokio::test]
    async fn from_reqwest_drop_connection_becomes_transport_with_source() {
        // Merge of `question_mark_converts_reqwest_error_into_transport`:
        // cover the async `?` conversion path in one witness.
        async fn fetch(url: String) -> Result<reqwest::Response, SpeechError> {
            let response = reqwest::Client::new().get(url).send().await?;
            Ok(response)
        }

        let server = MockHttpServer::start([
            MockResponse::drop_connection(),
            MockResponse::drop_connection(),
        ])
        .await;
        let q_err = fetch(server.url("/drop-me"))
            .await
            .expect_err("dropped connection must surface through `?`");
        assert!(matches!(&q_err, SpeechError::Transport(_)));
        assert!(q_err.to_string().starts_with("transport error: "));
        assert!(std::error::Error::source(&q_err)
            .and_then(|source| source.downcast_ref::<reqwest::Error>())
            .is_some());

        let reqwest_err = reqwest::Client::new()
            .get(server.url("/audio/speech"))
            .send()
            .await
            .expect_err("dropped connection must fail at reqwest layer");
        let expected_display = format!("transport error: {reqwest_err}");
        let expected_underlying = reqwest_err.to_string();

        let err = SpeechError::from(reqwest_err);
        assert!(matches!(&err, SpeechError::Transport(_)));
        assert_eq!(err.to_string(), expected_display);
        assert!(err.to_string().starts_with("transport error: "));
        assert!(err.to_string().contains(&expected_underlying));

        let source = std::error::Error::source(&err)
            .expect("transport variant must expose the reqwest error as source");
        assert!(
            source.downcast_ref::<reqwest::Error>().is_some(),
            "source must downcast to reqwest::Error, got: {source:?}"
        );
        assert_eq!(source.to_string(), expected_underlying);
        assert!(format!("{err:?}").starts_with("Transport("));
    }

    #[tokio::test]
    async fn transport_from_error_for_status_keeps_http_status_in_message() {
        let server =
            MockHttpServer::start([MockResponse::text(500, "internal synth explosion")]).await;
        let response = reqwest::Client::new()
            .get(server.url("/v1/audio/speech"))
            .send()
            .await
            .expect("500 response still arrives at transport layer");
        assert_eq!(response.status().as_u16(), 500);
        let reqwest_err = response
            .error_for_status()
            .expect_err("500 must be an error");
        let expected_underlying = reqwest_err.to_string();
        assert!(
            expected_underlying.contains("500"),
            "sanity: reqwest status error should name the status, got: {expected_underlying}"
        );

        let err = SpeechError::from(reqwest_err);
        assert!(matches!(&err, SpeechError::Transport(_)));
        assert_eq!(
            err.to_string(),
            format!("transport error: {expected_underlying}")
        );
        assert!(err.to_string().contains("500"));
        let source = std::error::Error::source(&err).expect("transport source present");
        let downcast = source
            .downcast_ref::<reqwest::Error>()
            .expect("source is the reqwest error");
        assert_eq!(downcast.status().map(|status| status.as_u16()), Some(500));
    }

    #[tokio::test]
    async fn transport_from_decode_error_keeps_decode_failure() {
        let server = MockHttpServer::start([MockResponse::text(200, "this is not json")]).await;
        let response = reqwest::Client::new()
            .get(server.url("/voices"))
            .send()
            .await
            .expect("200 response arrives");
        let reqwest_err = response
            .json::<serde_json::Value>()
            .await
            .expect_err("non-JSON body must fail to decode");
        assert!(
            reqwest_err.is_decode(),
            "expected decode error, got: {reqwest_err}"
        );
        let expected_underlying = reqwest_err.to_string();

        let err: SpeechError = reqwest_err.into();
        assert!(matches!(&err, SpeechError::Transport(_)));
        assert_eq!(
            err.to_string(),
            format!("transport error: {expected_underlying}")
        );
        assert!(
            std::error::Error::source(&err)
                .and_then(|source| source.downcast_ref::<reqwest::Error>())
                .is_some(),
            "decode transport error must expose its reqwest source"
        );
    }

    #[tokio::test]
    async fn transport_debug_and_display_differ_but_share_underlying_text() {
        use futures_util::StreamExt as _;

        let server = MockHttpServer::start([MockResponse::empty(503)]).await;
        let response = reqwest::Client::new()
            .get(server.url("/tts"))
            .send()
            .await
            .expect("503 response arrives");
        let reqwest_err = response
            .error_for_status()
            .expect_err("503 must be an error");
        let underlying = reqwest_err.to_string();
        let err = SpeechError::Transport(reqwest_err);

        let display = err.to_string();
        let debug = format!("{err:?}");
        assert_eq!(display, format!("transport error: {underlying}"));
        assert!(debug.starts_with("Transport("));
        assert!(
            debug.contains("503") || debug.contains("127.0.0.1"),
            "debug should retain reqwest detail, got: {debug}"
        );
        assert_ne!(display, debug);

        let audio = [0xff, 0xfb, 0x00, 0x42];
        let provider = MockHttpServer::start([
            MockResponse::text(503, "  service busy\n"),
            MockResponse::bytes(200, "audio/mpeg", audio),
        ])
        .await;
        let client = crate::build_tts_client(crate::TtsProviderConfig {
            id: "openai-audio-speech".into(),
            api_key: Some("test-key".into()),
            base_url: Some(provider.base_url()),
            ..Default::default()
        })
        .expect("build loopback speech client");
        let options = crate::SynthesizeOptions::default();
        match client.synthesize("first request", "alloy", &options).await {
            Err(SpeechError::Provider(message)) => assert_eq!(
                message,
                "openai-audio-speech answered 503 for audio/speech: service busy"
            ),
            Err(other) => panic!("expected provider failure, got {other:?}"),
            Ok(_) => panic!("503 must not yield an audio stream"),
        }
        let first = provider.requests();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].method, "POST");
        assert_eq!(first[0].path, "/audio/speech");
        assert_eq!(first[0].body_json()["input"], "first request");

        let mut stream = client
            .synthesize("second request", "alloy", &options)
            .await
            .expect("same client must accept a new request after the 503");
        let mut received = Vec::new();
        while let Some(chunk) = stream.next().await {
            received.extend_from_slice(&chunk.expect("audio chunk"));
        }
        assert_eq!(received, audio);
        let requests = provider.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].method, "POST");
        assert_eq!(requests[1].path, "/audio/speech");
        assert_eq!(requests[1].body_json()["input"], "second request");
    }
}
