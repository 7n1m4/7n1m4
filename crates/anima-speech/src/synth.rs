// SPDX-License-Identifier: MIT

//! The canonical speech provider trait.

use crate::error::SpeechError;
use crate::types::{AudioStream, SynthesizeOptions};

/// Text-to-speech client. Mirrors the plan's `SpeechSynthesizer`:
///
/// `async fn synthesize(&self, text, voice, options) -> Result<AudioStream, SpeechError>`.
///
/// Implementations must be cheap to call: no global mutable state, no network I/O
/// outside of `synthesize`. Registry clients constructed via
/// [`crate::build_tts_client`] share these semantics.
#[async_trait::async_trait]
pub trait SpeechSynthesizer: Send + Sync {
    /// The registry id this instance was built for (e.g. `voicevox`).
    fn id(&self) -> &str;

    /// Provider health note for callers (e.g. Kokoro degraded G2P).
    /// `None` means fully operational.
    fn degraded_reason(&self) -> Option<&'static str> {
        None
    }

    /// Synthesize `text` with `voice`.
    ///
    /// - `voice == ""` means "use the provider default voice".
    /// - The returned stream yields raw bytes of the provider's audio container
    ///   (mp3/wav/opus/pcm-wrapped-wav …). Consumers collect the stream; see
    ///   a playback pipeline.
    async fn synthesize(
        &self,
        text: &str,
        voice: &str,
        options: &SynthesizeOptions,
    ) -> Result<AudioStream, SpeechError>;
}

#[cfg(test)]
mod tdd_w005_tests {
    use std::sync::{Arc, Mutex};

    use bytes::Bytes;
    use futures_util::StreamExt as _;

    use super::{AudioStream, SpeechError, SpeechSynthesizer, SynthesizeOptions};

    fn assert_send_sync<T: Send + Sync + ?Sized>() {}

    /// Healthy synthesizer: relies on the trait's default `degraded_reason`.
    struct HealthyFake {
        id: String,
        chunks: Vec<Bytes>,
    }

    impl HealthyFake {
        fn new(id: &str, chunks: Vec<Bytes>) -> Self {
            Self {
                id: id.to_string(),
                chunks,
            }
        }
    }

    #[async_trait::async_trait]
    impl SpeechSynthesizer for HealthyFake {
        fn id(&self) -> &str {
            &self.id
        }

        async fn synthesize(
            &self,
            _text: &str,
            _voice: &str,
            _options: &SynthesizeOptions,
        ) -> Result<AudioStream, SpeechError> {
            let items: Vec<Result<Bytes, SpeechError>> =
                self.chunks.iter().cloned().map(Ok).collect();
            Ok(Box::pin(futures_util::stream::iter(items)))
        }
    }

    /// Degraded synthesizer: overrides `degraded_reason`, emits an empty stream.
    struct DegradedFake {
        id: String,
        reason: &'static str,
    }

    #[async_trait::async_trait]
    impl SpeechSynthesizer for DegradedFake {
        fn id(&self) -> &str {
            &self.id
        }

        fn degraded_reason(&self) -> Option<&'static str> {
            Some(self.reason)
        }

        async fn synthesize(
            &self,
            _text: &str,
            _voice: &str,
            _options: &SynthesizeOptions,
        ) -> Result<AudioStream, SpeechError> {
            Ok(Box::pin(futures_util::stream::empty()))
        }
    }

    #[derive(Clone, Copy)]
    enum FailKind {
        Provider,
        InvalidConfig,
        UnsupportedProvider,
        Espeak,
        Io,
    }

    /// Always fails `synthesize` itself (before any stream is produced).
    struct FailingFake {
        id: String,
        kind: FailKind,
        message: String,
    }

    #[async_trait::async_trait]
    impl SpeechSynthesizer for FailingFake {
        fn id(&self) -> &str {
            &self.id
        }

        async fn synthesize(
            &self,
            _text: &str,
            _voice: &str,
            _options: &SynthesizeOptions,
        ) -> Result<AudioStream, SpeechError> {
            Err(match self.kind {
                FailKind::Provider => SpeechError::Provider(self.message.clone()),
                FailKind::InvalidConfig => SpeechError::InvalidConfig(self.message.clone()),
                FailKind::UnsupportedProvider => {
                    SpeechError::UnsupportedProvider(self.message.clone())
                }
                FailKind::Espeak => SpeechError::Espeak(self.message.clone()),
                FailKind::Io => SpeechError::Io(self.message.clone()),
            })
        }
    }

    /// Succeeds with one chunk, then fails mid-stream.
    struct StreamFailFake;

    #[async_trait::async_trait]
    impl SpeechSynthesizer for StreamFailFake {
        fn id(&self) -> &str {
            "stream-fail"
        }

        async fn synthesize(
            &self,
            _text: &str,
            _voice: &str,
            _options: &SynthesizeOptions,
        ) -> Result<AudioStream, SpeechError> {
            let items: Vec<Result<Bytes, SpeechError>> = vec![
                Ok(Bytes::from_static(b"first")),
                Err(SpeechError::Provider("mid-stream boom".to_string())),
                Ok(Bytes::from_static(b"never-reached")),
            ];
            Ok(Box::pin(futures_util::stream::iter(items)))
        }
    }

    type RecordedCall = (String, String, Option<String>, Option<f32>);

    /// Records every (text, voice, model, speed) call for forwarding assertions.
    struct RecordingFake {
        id: String,
        calls: Mutex<Vec<RecordedCall>>,
    }

    #[async_trait::async_trait]
    impl SpeechSynthesizer for RecordingFake {
        fn id(&self) -> &str {
            &self.id
        }

        async fn synthesize(
            &self,
            text: &str,
            voice: &str,
            options: &SynthesizeOptions,
        ) -> Result<AudioStream, SpeechError> {
            self.calls.lock().unwrap().push((
                text.to_string(),
                voice.to_string(),
                options.model.clone(),
                options.speed,
            ));
            Ok(Box::pin(futures_util::stream::once(async {
                Ok(Bytes::from_static(b"x"))
            })))
        }
    }

    async fn collect_ok(stream: AudioStream) -> Vec<Bytes> {
        let mut stream = stream;
        let mut out = Vec::new();
        while let Some(item) = stream.next().await {
            out.push(item.expect("chunk should be Ok"));
        }
        out
    }

    fn default_options() -> SynthesizeOptions {
        SynthesizeOptions::default()
    }

    #[test]
    fn default_degraded_reason_is_none() {
        let fake = HealthyFake::new("voicevox", vec![]);
        assert_eq!(fake.degraded_reason(), None);

        // Real healthy synthesizers report no degradation.
        let noop = crate::build_tts_client(crate::TtsProviderConfig {
            id: "speech-noop".into(),
            ..Default::default()
        })
        .expect("build noop");
        assert_eq!(noop.degraded_reason(), None);
        let openai = crate::build_tts_client(crate::TtsProviderConfig {
            id: "openai-audio-speech".into(),
            api_key: Some("test-key".into()),
            ..Default::default()
        })
        .expect("build openai");
        assert_eq!(openai.degraded_reason(), None);
    }

    #[test]
    fn overridden_degraded_reason_returns_exact_static_str() {
        let fake = DegradedFake {
            id: "kokoro".to_string(),
            reason: "espeak-ng missing; degraded G2P",
        };
        assert_eq!(
            fake.degraded_reason(),
            Some("espeak-ng missing; degraded G2P")
        );

        // Real degraded Kokoro reports the exact stable diagnostic the view renders.
        #[cfg(feature = "kokoro")]
        {
            let dir = tempfile::tempdir().expect("tempdir");
            let model_path = dir.path().join("kokoro-v1.0.onnx");
            std::fs::write(&model_path, b"placeholder").expect("write placeholder model");
            let synth = crate::KokoroSynthesizer::with_config(crate::KokoroConfig {
                model_path,
                voices_dir: dir.path().join("voices"),
                voice: "af_heart".to_string(),
                auto_download: false,
                espeak_path: None,
                download_timeout_secs: 0,
            })
            .expect("build degraded kokoro");
            assert_eq!(
                synth.degraded_reason(),
                Some("espeak-ng not found; degraded rule-based G2P in use")
            );
        }
    }

    #[test]
    fn id_returns_stored_registry_id() {
        let fake = HealthyFake::new("openai", vec![]);
        assert_eq!(fake.id(), "openai");

        // Factory-built providers expose their configured registry ids.
        for (id, api_key) in [
            ("speech-noop", None),
            ("openai-audio-speech", Some("test-key")),
            ("voicevox", None),
        ] {
            let client = crate::build_tts_client(crate::TtsProviderConfig {
                id: id.into(),
                api_key: api_key.map(str::to_owned),
                ..Default::default()
            })
            .unwrap_or_else(|e| panic!("{id}: {e:?}"));
            assert_eq!(client.id(), id);
        }
    }

    #[test]
    fn id_returns_empty_string_when_stored_empty() {
        let fake = HealthyFake::new("", vec![]);
        assert_eq!(fake.id(), "");

        // A registered provider cannot be built with a missing identifier.
        let err = match crate::build_tts_client(crate::TtsProviderConfig::default()) {
            Err(err) => err,
            Ok(_) => panic!("empty provider id must be rejected"),
        };
        assert_eq!(
            err.to_string(),
            "invalid config: unknown speech provider id: "
        );
    }

    #[test]
    fn fakes_are_send_and_sync() {
        assert_send_sync::<HealthyFake>();
        assert_send_sync::<DegradedFake>();
        assert_send_sync::<FailingFake>();
        assert_send_sync::<dyn SpeechSynthesizer>();
    }

    #[tokio::test]
    async fn synthesize_yields_multiple_chunks_in_order() {
        use crate::test_http::{MockHttpServer, MockResponse};

        let fake = HealthyFake::new(
            "multi",
            vec![
                Bytes::from_static(b"RIFF"),
                Bytes::from_static(b"...."),
                Bytes::from_static(b"data"),
            ],
        );
        let stream = fake
            .synthesize("hello world", "voice-a", &default_options())
            .await
            .expect("synthesize should succeed");
        let chunks = collect_ok(stream).await;
        assert_eq!(chunks.len(), 3);
        let joined: Vec<u8> = chunks.iter().flat_map(|c| c.iter().copied()).collect();
        assert_eq!(joined, b"RIFF....data");

        // The real byte_stream helper used by providers preserves ordered chunks.
        let stream = crate::client_common::byte_stream(futures_util::stream::iter([
            Ok::<_, reqwest::Error>(Bytes::from_static(b"RIFF")),
            Ok(Bytes::from_static(b"....")),
            Ok(Bytes::from_static(b"data")),
        ]));
        let chunks = collect_ok(stream).await;
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks.concat(), b"RIFF....data");

        // A real provider returns the full ordered audio payload.
        let server = MockHttpServer::start([MockResponse::bytes(
            200,
            "audio/mpeg",
            b"RIFF....data".to_vec(),
        )])
        .await;
        let client = crate::build_tts_client(crate::TtsProviderConfig {
            id: "openai-audio-speech".into(),
            api_key: Some("test-key".into()),
            base_url: Some(server.base_url()),
            ..Default::default()
        })
        .expect("build openai client");
        let stream = client
            .synthesize("hello world", "alloy", &default_options())
            .await
            .expect("synthesize should succeed");
        assert_eq!(collect_ok(stream).await.concat(), b"RIFF....data");
    }

    #[tokio::test]
    async fn synthesize_empty_stream_yields_no_chunks() {
        use crate::test_http::{MockHttpServer, MockResponse};

        let fake = DegradedFake {
            id: "empty".to_string(),
            reason: "unused",
        };
        let stream = fake
            .synthesize("hi", "", &default_options())
            .await
            .expect("synthesize should succeed");
        assert!(collect_ok(stream).await.is_empty());

        // A real provider with an empty audio response yields no chunks.
        let server = MockHttpServer::start([MockResponse::empty(200)]).await;
        let client = crate::build_tts_client(crate::TtsProviderConfig {
            id: "openai-audio-speech".into(),
            api_key: Some("test-key".into()),
            base_url: Some(server.base_url()),
            ..Default::default()
        })
        .expect("build openai client");
        let stream = client
            .synthesize("hi", "alloy", &default_options())
            .await
            .expect("empty 200 still returns a stream");
        assert!(collect_ok(stream).await.is_empty());
    }

    #[tokio::test]
    async fn synthesize_single_empty_chunk_yields_one_empty_chunk() {
        let fake = HealthyFake::new("one-empty", vec![Bytes::new()]);
        let stream = fake
            .synthesize("hi", "", &default_options())
            .await
            .expect("synthesize should succeed");
        let chunks = collect_ok(stream).await;
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].is_empty());

        // Real streaming preserves an explicit zero-length boundary alongside data.
        let stream = crate::client_common::byte_stream(futures_util::stream::iter([
            Ok::<_, reqwest::Error>(Bytes::new()),
            Ok(Bytes::from_static(b"x")),
        ]));
        let chunks = collect_ok(stream).await;
        assert_eq!(chunks.len(), 2);
        assert!(chunks[0].is_empty());
        assert_eq!(chunks[1], Bytes::from_static(b"x"));
    }

    #[tokio::test]
    async fn synthesize_is_repeatable_on_same_instance() {
        use crate::test_http::{MockHttpServer, MockResponse};

        let fake = HealthyFake::new("again", vec![Bytes::from_static(b"ab")]);
        for _ in 0..2 {
            let stream = fake.synthesize("hi", "", &default_options()).await.unwrap();
            assert_eq!(collect_ok(stream).await, vec![Bytes::from_static(b"ab")]);
        }

        let server = MockHttpServer::start([
            MockResponse::bytes(200, "audio/mpeg", [1, 2]),
            MockResponse::bytes(200, "audio/mpeg", [3, 4]),
            MockResponse::bytes(200, "audio/mpeg", [5, 6]),
        ])
        .await;
        let client = crate::build_tts_client(crate::TtsProviderConfig {
            id: "openai-audio-speech".into(),
            api_key: Some("test-key".into()),
            base_url: Some(server.base_url()),
            model: Some("tts-1".into()),
            voice: Some("alloy".into()),
            ..Default::default()
        })
        .unwrap();
        let overrides = SynthesizeOptions {
            model: Some("tts-1-hd".into()),
            speed: Some(1.25),
            ..default_options()
        };
        for (voice, options, expected) in [
            ("", default_options(), [1, 2]),
            ("nova", overrides, [3, 4]),
            ("", default_options(), [5, 6]),
        ] {
            let mut stream = client.synthesize("hi", voice, &options).await.unwrap();
            let mut audio = Vec::new();
            while let Some(chunk) = stream.next().await {
                audio.extend_from_slice(&chunk.unwrap());
            }
            assert_eq!(audio, expected);
        }

        let requests = server.requests();
        assert_eq!(requests.len(), 3);
        for request in &requests {
            assert_eq!(request.method, "POST");
            assert_eq!(request.path, "/audio/speech");
        }
        for request in [&requests[0], &requests[2]] {
            let body = request.body_json();
            assert_eq!(body["input"], "hi");
            assert_eq!(body["model"], "tts-1");
            assert_eq!(body["voice"], "alloy");
            assert!(body.get("speed").is_none());
        }
        let middle = requests[1].body_json();
        assert_eq!(middle["input"], "hi");
        assert_eq!(middle["model"], "tts-1-hd");
        assert_eq!(middle["voice"], "nova");
        assert_eq!(middle["speed"], 1.25);
    }

    #[tokio::test]
    async fn synthesize_error_provider_variant_propagates() {
        use crate::test_http::{MockHttpServer, MockResponse};
        use tokio::time::{timeout, Duration};

        let fake = FailingFake {
            id: "failing".to_string(),
            kind: FailKind::Provider,
            message: "quota exhausted".to_string(),
        };
        let err = fake
            .synthesize("hi", "v", &default_options())
            .await
            .err()
            .expect("synthesize should fail");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m == "quota exhausted"),
            "unexpected error: {err:?}"
        );
        assert_eq!(err.to_string(), "provider error: quota exhausted");

        let server = MockHttpServer::start([
            MockResponse::text(429, "quota exhausted"),
            MockResponse::json(200, r#"{"kana":"セカンド"}"#),
            MockResponse::text(429, "quota exhausted"),
        ])
        .await;
        let client = crate::build_tts_client(crate::TtsProviderConfig {
            id: "aivis-speech".into(),
            base_url: Some(server.base_url()),
            ..Default::default()
        })
        .expect("build AivisSpeech client");
        let paths = [
            "/audio_query?speaker=37&text=first",
            "/audio_query?speaker=37&text=second",
            "/synthesis?speaker=37",
        ];
        for (text, stage, count) in [("first", "audio_query", 1), ("second", "synthesis", 3)] {
            let err = timeout(
                Duration::from_secs(3),
                client.synthesize(text, "37", &default_options()),
            )
            .await
            .expect("AivisSpeech request timed out")
            .err()
            .expect("quota rejection must not return an audio stream");
            let expected = format!("AivisSpeech answered 429 for {stage}: quota exhausted");
            assert!(
                matches!(&err, SpeechError::Provider(message) if message == &expected),
                "unexpected error: {err:?}"
            );
            assert_eq!(err.to_string(), format!("provider error: {expected}"));

            let requests = server.requests();
            assert_eq!(requests.len(), count);
            for (request, path) in requests.iter().zip(paths) {
                assert_eq!(request.method, "POST");
                assert_eq!(request.path, path);
            }
            if stage == "synthesis" {
                assert_eq!(requests[2].body_json()["kana"], "セカンド");
            }
        }
    }

    #[tokio::test]
    async fn synthesize_error_each_variant_displays_with_prefix() {
        let cases = [
            (FailKind::InvalidConfig, "invalid config: no voice"),
            (FailKind::UnsupportedProvider, "unsupported provider: bogus"),
            (FailKind::Espeak, "espeak error: spawn failed"),
            (FailKind::Io, "io error: model missing"),
        ];
        for (kind, expected) in cases {
            let message = expected
                .rsplit_once(": ")
                .map(|(_, tail)| tail.to_string())
                .unwrap();
            let fake = FailingFake {
                id: "failing".to_string(),
                kind,
                message,
            };
            let err = fake
                .synthesize("hi", "", &default_options())
                .await
                .err()
                .expect("synthesize should fail");
            assert_eq!(err.to_string(), expected);
        }
    }

    #[tokio::test]
    async fn synthesize_error_io_from_std_io_error() {
        let io_err = std::io::Error::from(std::io::ErrorKind::NotFound);
        let expected = format!("io error: io: {io_err}");
        let failing = FailingFake {
            id: "io-wrap".to_string(),
            kind: FailKind::Io,
            message: format!("io: {io_err}"),
        };
        // The failing fake mirrors `SpeechError::from(std::io::Error)` (`Io("io: …")`),
        // so a synthesizer surfacing an io failure reports the same display text.
        assert_eq!(
            SpeechError::from(std::io::Error::from(std::io::ErrorKind::NotFound)).to_string(),
            expected
        );
        let err = failing
            .synthesize("hi", "", &default_options())
            .await
            .err()
            .expect("synthesize should fail");
        assert_eq!(err.to_string(), expected);
    }

    #[tokio::test]
    async fn stream_error_after_first_chunk_surfaces_as_item_error() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;
        use tokio::sync::oneshot;
        use tokio::time::{timeout, Duration};

        let fake = StreamFailFake;
        let mut stream = fake
            .synthesize("hi", "", &default_options())
            .await
            .expect("synthesize itself should succeed");
        let first = stream.next().await.expect("first chunk").expect("first Ok");
        assert_eq!(first, Bytes::from_static(b"first"));
        let second = stream.next().await.expect("second chunk");
        assert!(
            matches!(&second, Err(SpeechError::Provider(m)) if m == "mid-stream boom"),
            "unexpected second item: {second:?}"
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = crate::build_tts_client(crate::TtsProviderConfig {
            id: "openai-compatible-audio-speech".into(),
            base_url: Some(format!("http://{}", listener.local_addr().unwrap())),
            ..Default::default()
        })
        .expect("build loopback speech client");
        let (received, ack) = oneshot::channel();
        let peer = async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = BufReader::new(&mut socket).take(8192);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                let n = request.read_line(&mut headers).await.unwrap();
                assert_ne!(n, 0, "incomplete or oversized request headers");
            }
            assert!(headers.starts_with("POST /audio/speech HTTP/1.1\r\n"));
            let length: usize = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then_some(value.trim())
                })
                .expect("Content-Length")
                .parse()
                .unwrap();
            assert!(length <= 8192 - headers.len());
            let mut body = vec![0; length];
            request.read_exact(&mut body).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["input"], "hello");
            assert_eq!(body["voice"], "alloy");

            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: 10\r\nConnection: close\r\n\r\nfirst",
                )
                .await
                .unwrap();
            // Truncate only after the consumer has observed the successful prefix.
            ack.await.expect("prefix acknowledged");
            socket.shutdown().await
        };
        let consumer = async move {
            let mut stream = client
                .synthesize("hello", "alloy", &default_options())
                .await
                .expect("HTTP 200 must return an audio stream");
            let mut remaining = b"first".as_slice();
            while !remaining.is_empty() {
                let chunk = stream
                    .next()
                    .await
                    .expect("prefix item")
                    .expect("audio bytes");
                assert!(!chunk.is_empty());
                remaining = remaining
                    .strip_prefix(chunk.as_ref())
                    .expect("ordered prefix");
            }
            received.send(()).expect("peer waiting for prefix");
            assert!(matches!(
                stream.next().await,
                Some(Err(SpeechError::Transport(_)))
            ));
            assert!(stream.next().await.is_none());
        };
        let (closed, ()) = timeout(Duration::from_secs(5), async {
            tokio::join!(peer, consumer)
        })
        .await
        .expect("timed out waiting for truncated speech response");
        closed.expect("peer closed the incomplete response");
    }

    #[tokio::test]
    async fn synthesize_forwards_text_voice_and_options_verbatim() {
        use crate::test_http::{MockHttpServer, MockResponse};
        use serde_json::json;
        use tokio::time::{timeout, Duration};

        let fake = RecordingFake {
            id: "recorder".to_string(),
            calls: Mutex::new(Vec::new()),
        };
        let options = SynthesizeOptions {
            model: Some("tts-1".to_string()),
            speed: Some(1.25),
            ..SynthesizeOptions::default()
        };
        let _stream1 = fake.synthesize("say this", "", &options).await.unwrap();
        let _stream2 = fake
            .synthesize("again", "explicit-voice", &default_options())
            .await
            .unwrap();
        {
            let calls = fake.calls.lock().unwrap();
            assert_eq!(calls.len(), 2);
            assert_eq!(
                calls[0],
                (
                    "say this".to_string(),
                    String::new(),
                    Some("tts-1".to_string()),
                    Some(1.25)
                )
            );
            assert_eq!(
                calls[1],
                (
                    "again".to_string(),
                    "explicit-voice".to_string(),
                    None,
                    None
                )
            );
        }

        let server = MockHttpServer::start([
            MockResponse::bytes(200, "audio/mpeg", [1, 2, 3]),
            MockResponse::bytes(200, "audio/mpeg", [4, 5, 6]),
        ])
        .await;
        let client = crate::build_tts_client(crate::TtsProviderConfig {
            id: "openai-audio-speech".into(),
            api_key: Some("test-key".into()),
            base_url: Some(server.base_url()),
            model: Some("tts-1-hd".into()),
            voice: Some("nova".into()),
            extra: [
                ("speed".into(), json!(0.875)),
                ("input".into(), json!("decoy-input")),
                ("model".into(), json!("decoy-model")),
                ("voice".into(), json!("decoy-voice")),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        })
        .expect("build loopback speech client");

        timeout(Duration::from_secs(5), async {
            let first = client.synthesize("say this", "", &options).await.unwrap();
            assert_eq!(collect_ok(first).await.concat(), [1, 2, 3]);
            let second = client
                .synthesize("again", "explicit-voice", &default_options())
                .await
                .unwrap();
            assert_eq!(collect_ok(second).await.concat(), [4, 5, 6]);
        })
        .await
        .expect("timed out waiting for speech responses");

        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        for request in &requests {
            assert_eq!(request.method, "POST");
            assert_eq!(request.path, "/audio/speech");
            assert_eq!(request.header("authorization"), Some("Bearer test-key"));
        }
        let first = requests[0].body_json();
        assert_eq!(first["input"], "say this");
        assert_eq!(first["voice"], "nova");
        assert_eq!(first["model"], "tts-1");
        assert_eq!(first["speed"], 1.25);

        let second = requests[1].body_json();
        assert_eq!(second["input"], "again");
        assert_eq!(second["voice"], "explicit-voice");
        assert_eq!(second["model"], "tts-1-hd");
        assert_eq!(second["speed"], 0.875);
    }

    #[tokio::test]
    async fn box_dyn_synthesizer_is_object_safe_and_uses_default_degraded() {
        let boxed: Box<dyn SpeechSynthesizer> =
            Box::new(HealthyFake::new("boxed", vec![Bytes::from_static(b"zz")]));
        assert_eq!(boxed.id(), "boxed");
        assert_eq!(boxed.degraded_reason(), None);
        let stream = boxed
            .synthesize("hi", "", &default_options())
            .await
            .expect("dyn synthesize should succeed");
        assert_eq!(collect_ok(stream).await, vec![Bytes::from_static(b"zz")]);
    }

    #[tokio::test]
    async fn box_dyn_synthesizer_surfaces_overridden_degraded_reason() {
        let mut boxed: Box<dyn SpeechSynthesizer> = Box::new(DegradedFake {
            id: "kokoro".to_string(),
            reason: "degraded G2P",
        });
        assert_eq!(boxed.id(), "kokoro");
        assert_eq!(boxed.degraded_reason(), Some("degraded G2P"));
        let stream = boxed
            .synthesize("hi", "", &default_options())
            .await
            .expect("dyn synthesize should succeed");
        assert!(collect_ok(stream).await.is_empty());
        boxed = Box::new(FailingFake {
            id: "boxed-fail".to_string(),
            kind: FailKind::Provider,
            message: "dyn boom".to_string(),
        });
        let err = boxed
            .synthesize("hi", "", &default_options())
            .await
            .err()
            .expect("dyn synthesize should fail");
        assert_eq!(err.to_string(), "provider error: dyn boom");
    }

    #[tokio::test]
    async fn arc_dyn_synthesizer_shared_across_clones() {
        let arc: Arc<dyn SpeechSynthesizer> = Arc::new(DegradedFake {
            id: "shared".to_string(),
            reason: "shared degraded",
        });
        assert_eq!(arc.id(), "shared");
        assert_eq!(arc.degraded_reason(), Some("shared degraded"));
        let clone = Arc::clone(&arc);
        let first = arc
            .synthesize("one", "", &default_options())
            .await
            .expect("first clone call should succeed");
        assert!(collect_ok(first).await.is_empty());
        let second = clone
            .synthesize("two", "v2", &default_options())
            .await
            .expect("second clone call should succeed");
        assert!(collect_ok(second).await.is_empty());
        assert_eq!(clone.degraded_reason(), Some("shared degraded"));
    }
}
