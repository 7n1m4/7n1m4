// SPDX-License-Identifier: MIT

//! STT (speech-to-text) clients.
//!
//! Two shapes of client:
//!
//! - Whole-blob via the [`SttClient`] trait (OpenAI-compatible
//!   `POST {base}/audio/transcriptions`, works with Groq etc.). The PCM blob is
//!   encoded to WAV in-memory and uploaded as multipart/form-data.
//! - Streaming via [`SttStream`] (Deepgram `wss://api.deepgram.com/v1/listen`,
//!   Aliyun NLS `wss://nls-gateway-<region>.aliyuncs.com/ws/v1`). The caller
//!   pushes 512-sample / arbitrary s16 PCM frames with [`SttStream::send_pcm`],
//!   and subscribes to [`SttEvent::Interim`] / [`SttEvent::Final`] on
//!   [`SttStream::events`]. Drop the stream after [`SttStream::finish`] —
//!   the server emits its terminal event and the pump tasks exit.
//!
//! [`SttEvent`] is the common interim/final vocabulary for streaming sessions.

pub mod aliyun;
pub mod deepgram;
pub mod openai;
#[cfg(feature = "whisper-local")]
pub mod whisper_local;

pub use aliyun::{parse_aliyun_ws_url, AliyunNlsClient, AliyunNlsConfig};
pub use deepgram::{DeepgramStreamingClient, DEEPGRAM_DEFAULT_MODEL};
pub use openai::{OpenAiTranscribeClient, OPENAI_DEFAULT_MODEL};
#[cfg(feature = "whisper-local")]
pub use whisper_local::{
    ensure_model as ensure_whisper_model, WhisperLocalClient, WhisperModelError,
};

use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use thiserror::Error;
use tokio::sync::{broadcast, mpsc, watch};

/// One whole-utterance transcription request.
#[derive(Debug, Clone)]
pub struct SttRequest {
    /// Mono 16-bit little-endian PCM samples.
    pub pcm_s16le: Vec<i16>,
    /// Sample rate in Hz (16000 for everything this crate produces).
    pub sample_rate: u32,
    /// BCP-47 language hint, e.g. `"en"`, `"zh"`. Optional; provider-dependent.
    pub language: Option<String>,
    /// Model override; `None` → provider default (`whisper-1` for OpenAI).
    pub model: Option<String>,
    /// Optional prompt to bias the transcription. Optional.
    pub prompt: Option<String>,
}

impl SttRequest {
    /// Duration of the audio in milliseconds.
    #[must_use]
    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            return 0;
        }
        (self.pcm_s16le.len() as u64 * 1000) / self.sample_rate as u64
    }
}

/// Common event vocabulary for streaming STT sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SttEvent {
    /// Provisional text (may change as more audio arrives). Deepgram:
    /// `is_final == false`. Aliyun: `TranscriptionResultChanged`.
    Interim { text: String },
    /// Final text for the current segment/utterance. Deepgram: `is_final == true`.
    /// Aliyun: `SentenceEnd`.
    Final { text: String },
    /// Non-fatal session error surfaced from the server or the transport.
    Error { message: String },
}

#[derive(Debug, Error)]
pub enum SttError {
    #[error("http transport: {0}")]
    Http(#[from] reqwest::Error),
    #[error("provider returned HTTP {status}: {body}")]
    Provider { status: u16, body: String },
    #[error("websocket error: {0}")]
    WebSocket(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("configuration: {0}")]
    Config(String),
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("stream is already finished")]
    Finished,
}

/// Whole-blob transcription client (e.g. OpenAI-compatible
/// `/audio/transcriptions`). For streaming sessions see [`SttStream`].
#[async_trait]
pub trait SttClient: Send + Sync {
    /// Stable provider identifier (`"openai-compatible"`, `"groq"`, …).
    fn id(&self) -> &str;
    /// Transcribe a complete PCM blob. Returns the final transcript text.
    async fn transcribe_pcm(&self, req: SttRequest) -> Result<String, SttError>;
}

/// WAV (RIFF) encoding of mono s16 PCM. Public for reuse by tests and the mic pipeline.
pub fn wav_bytes(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_len = samples.len() * 2;
    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// Raw s16 little-endian bytes of mono PCM (what Deepgram/Aliyun frames want).
pub fn s16le_bytes(samples: &[i16]) -> bytes::Bytes {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    bytes::Bytes::from(out)
}

// ---------------------------------------------------------------------------
// Streaming plumbing shared by Deepgram and Aliyun
// ---------------------------------------------------------------------------

/// Commands from [`SttStream`] into the WebSocket writer task.
pub(crate) enum StreamCommand {
    Pcm(Vec<i16>),
    Close,
}

/// Outcome of parsing one server text message.
pub(crate) struct PumpOutput {
    /// Event to forward to [`SttStream::events`], if any.
    pub event: Option<SttEvent>,
    /// Server acknowledged session start (Aliyun `TranscriptionStarted`).
    pub started: bool,
    /// Server completed the session (Aliyun `TranscriptionCompleted`).
    pub completed: bool,
}

impl PumpOutput {
    pub(crate) const IGNORED: Self = Self {
        event: None,
        started: false,
        completed: false,
    };
}

/// A live streaming STT session. Frames go in via [`SttStream::send_pcm`];
/// interim/final events come out on [`SttStream::events`].
pub struct SttStream {
    /// Broadcast of interim/final/error events from the server.
    pub events: broadcast::Receiver<SttEvent>,
    audio_tx: mpsc::Sender<StreamCommand>,
    finished: AtomicBool,
}

impl std::fmt::Debug for SttStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SttStream").finish_non_exhaustive()
    }
}

impl SttStream {
    /// Queue PCM frames for sending. Cheap; frames are handed to the writer task.
    /// Errors once [`SttStream::finish`] has been called.
    pub async fn send_pcm(&self, samples: &[i16]) -> Result<(), SttError> {
        if self.finished.load(Ordering::Acquire) {
            return Err(SttError::Finished);
        }
        self.audio_tx
            .send(StreamCommand::Pcm(samples.to_vec()))
            .await
            .map_err(|_| SttError::Finished)
    }

    /// Request session shutdown. The provider-specific close handshake runs in
    /// the background (deepgram: `CloseStream`; aliyun: `StopTranscription`);
    /// the server is expected to close the connection after its terminal event,
    /// and any interim/final events it emits before closing are delivered on
    /// [`SttStream::events`].
    pub async fn finish(&self) -> Result<(), SttError> {
        if self.finished.swap(true, Ordering::AcqRel) {
            return Err(SttError::Finished);
        }
        // Best-effort: the writer task may have already exited.
        let _ = self.audio_tx.send(StreamCommand::Close).await;
        Ok(())
    }
}

/// The halves of a streaming session, before tasks are spawned.
pub(crate) struct StreamChannels {
    pub(crate) stream: SttStream,
    pub(crate) audio_rx: mpsc::Receiver<StreamCommand>,
    pub(crate) events_tx: broadcast::Sender<SttEvent>,
    pub(crate) started_tx: Option<watch::Sender<bool>>,
    pub(crate) started_rx: Option<watch::Receiver<bool>>,
}

/// Provider-specific bits the shared WebSocket pump needs.
pub(crate) struct WsPumpConfig {
    /// Text frame sent when the caller finishes the session (provider-specific close).
    pub(crate) close_message: String,
    /// Decode one server text message.
    pub(crate) parse: fn(&str) -> PumpOutput,
    /// Optional frame sent before anything else (e.g. aliyun StartTranscription).
    pub(crate) pre_text: Option<String>,
}

/// Wire up the shared stream halves. Returns the public stream, the writer-side
/// command receiver, the event sender, and optional start gates used by
/// providers that require an acknowledgement dance before audio can flow.
pub(crate) fn stream_channels(with_gate: bool) -> StreamChannels {
    let (events_tx, events_rx) = broadcast::channel(64);
    let (audio_tx, audio_rx) = mpsc::channel(512);
    let stream = SttStream {
        events: events_rx,
        audio_tx,
        finished: AtomicBool::new(false),
    };
    if with_gate {
        let (started_tx, started_rx) = watch::channel(false);
        StreamChannels {
            stream,
            audio_rx,
            events_tx,
            started_tx: Some(started_tx),
            started_rx: Some(started_rx),
        }
    } else {
        StreamChannels {
            stream,
            audio_rx,
            events_tx,
            started_tx: None,
            started_rx: None,
        }
    }
}

/// Spawn the writer + reader tasks for a connected WebSocket.
///
/// `parse` decodes one server text message; its gate flags are wired to the
/// optional `started` watch. The writer holds PCM until `started` is set when
/// a gate is present (aliyun), else sends immediately (deepgram).
pub(crate) fn spawn_ws_pump(
    ws: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    channels: StreamChannels,
    config: WsPumpConfig,
) -> SttStream {
    let StreamChannels {
        stream,
        audio_rx,
        events_tx,
        started_tx,
        started_rx,
    } = channels;
    let WsPumpConfig {
        close_message,
        parse,
        pre_text,
    } = config;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let (mut sink, mut read) = ws.split();

    // Writer task.
    tokio::spawn(async move {
        // Handshake frame sent before any audio (e.g. aliyun StartTranscription).
        if let Some(text) = pre_text {
            if sink.send(Message::Text(text)).await.is_err() {
                return;
            }
        }
        if let Some(mut started_rx) = started_rx {
            // A dropped gate means rejection, timeout or EOF. Never flush
            // queued speech to a socket that has not acknowledged startup.
            if started_rx.wait_for(|v| *v).await.is_err() {
                return;
            }
        }
        let mut audio_rx = audio_rx;
        while let Some(cmd) = audio_rx.recv().await {
            match cmd {
                StreamCommand::Pcm(samples) => {
                    if sink
                        .send(Message::Binary(s16le_bytes(&samples).to_vec()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                StreamCommand::Close => {
                    let _ = sink.send(Message::Text(close_message.clone())).await;
                    // Give the server a beat to flush terminal events, then close.
                    let _ = sink.close().await;
                    break;
                }
            }
        }
    });

    // Reader task.
    tokio::spawn(async move {
        let mut pending = started_tx;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            let msg = if pending.is_some() {
                match tokio::time::timeout_at(deadline, read.next()).await {
                    Ok(msg) => msg,
                    Err(_) => {
                        let _ = events_tx.send(SttEvent::Error {
                            message: "transcription startup timed out".into(),
                        });
                        break;
                    }
                }
            } else {
                read.next().await
            };
            let Some(msg) = msg else { break };
            match msg {
                Ok(Message::Text(text)) => {
                    let output = parse(&text);
                    let rejected =
                        pending.is_some() && matches!(output.event, Some(SttEvent::Error { .. }));
                    if output.started && !rejected {
                        if let Some(tx) = pending.take() {
                            let _ = tx.send(true);
                        }
                    }
                    if let Some(event) = output.event {
                        let _ = events_tx.send(event);
                    }
                    if rejected || output.completed {
                        // Session is done; the read half ends and the WS closes.
                        break;
                    }
                }
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(err) => {
                    let _ = events_tx.send(SttEvent::Error {
                        message: format!("websocket receive failed: {err}"),
                    });
                    break;
                }
            }
        }
    });

    stream
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejected_aliyun_start_releases_full_queue_without_pcm() {
        use futures_util::{SinkExt, StreamExt};
        use tokio::net::TcpListener;
        use tokio_tungstenite::tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            assert_eq!(
                ws.next().await.unwrap().unwrap(),
                Message::Text("start".into())
            );
            ws.send(Message::Text(r#"{"header":{"status":40000001}}"#.into()))
                .await
                .unwrap();
            // Keep the socket open until the client drops it.
            while let Some(Ok(frame)) = ws.next().await {
                assert!(!frame.is_binary());
            }
        });
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        let channels = stream_channels(true);
        for _ in 0..channels.stream.audio_tx.capacity() {
            channels.stream.send_pcm(&[1]).await.unwrap();
        }
        let mut stream = spawn_ws_pump(
            ws,
            channels,
            WsPumpConfig {
                close_message: "stop".into(),
                parse: aliyun::parse_aliyun_message,
                pre_text: Some("start".into()),
            },
        );
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            assert!(matches!(
                stream.events.recv().await,
                Ok(SttEvent::Error { .. })
            ));
            assert!(matches!(
                stream.send_pcm(&[2]).await,
                Err(SttError::Finished)
            ));
            stream.finish().await.unwrap();
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[test]
    fn wav_header_is_well_formed() {
        let samples = vec![0i16, 100, -100, 32767, -32768];
        let wav = wav_bytes(&samples, crate::SAMPLE_RATE_HZ);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16); // fmt size
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1); // PCM
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1); // mono
        assert_eq!(
            u32::from_le_bytes(wav[24..28].try_into().unwrap()),
            crate::SAMPLE_RATE_HZ
        );
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(
            u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize,
            samples.len() * 2
        );
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize,
            wav.len() - 8
        );
    }

    #[test]
    fn chunked_pcm_preserves_wav_payload() {
        let first = vec![-32768i16, -100, -1];
        let second = vec![1i16, 100, 32767];
        let mut joined = first.clone();
        joined.extend_from_slice(&second);
        let wav = wav_bytes(&joined, crate::SAMPLE_RATE_HZ);
        assert_eq!(wav.len(), 44 + joined.len() * 2);
        assert_eq!(
            u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize,
            joined.len() * 2
        );
        assert_eq!(
            &wav[44..],
            joined
                .iter()
                .flat_map(|s| s.to_le_bytes())
                .collect::<Vec<_>>()
                .as_slice()
        );
        for (i, &sample) in joined.iter().enumerate() {
            assert_eq!(
                i16::from_le_bytes([wav[44 + i * 2], wav[45 + i * 2]]),
                sample
            );
        }
        assert_eq!(&joined[..first.len()], first.as_slice());
        assert_eq!(&joined[first.len()..], second.as_slice());
    }

    #[test]
    fn s16le_roundtrip_bytes() {
        let samples = vec![1i16, -2, 256, i16::MAX];
        let bytes = s16le_bytes(&samples);
        assert_eq!(bytes.len(), 8);
        assert_eq!(i16::from_le_bytes([bytes[0], bytes[1]]), 1);
        assert_eq!(i16::from_le_bytes([bytes[6], bytes[7]]), i16::MAX);
    }

    #[test]
    fn s16le_chunked_extrema_preserves_bytes() {
        let first = vec![i16::MIN, -1];
        let second = vec![1i16, 0, i16::MAX];
        let mut joined = first.clone();
        joined.extend_from_slice(&second);
        let single = s16le_bytes(&joined);
        let mut chunked = s16le_bytes(&first).to_vec();
        chunked.extend_from_slice(&s16le_bytes(&second));
        assert_eq!(&single[..], chunked.as_slice());
        for (i, &sample) in joined.iter().enumerate() {
            assert_eq!(
                i16::from_le_bytes([single[i * 2], single[i * 2 + 1]]),
                sample
            );
        }
    }

    #[test]
    fn request_duration_ms() {
        let req = SttRequest {
            pcm_s16le: vec![0; crate::SAMPLE_RATE_HZ as usize],
            sample_rate: crate::SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        };
        assert_eq!(req.duration_ms(), 1000);
    }
}

#[cfg(test)]
mod tdd_w036_tests {
    use super::*;

    fn make_req(samples: usize, sample_rate: u32) -> SttRequest {
        SttRequest {
            pcm_s16le: vec![0; samples],
            sample_rate,
            language: None,
            model: None,
            prompt: None,
        }
    }

    fn parse_gate_test(text: &str) -> PumpOutput {
        match text {
            "started" => PumpOutput {
                event: None,
                started: true,
                completed: false,
            },
            other => PumpOutput {
                event: Some(SttEvent::Final {
                    text: other.to_string(),
                }),
                started: false,
                completed: false,
            },
        }
    }

    fn parse_ungated_test(text: &str) -> PumpOutput {
        match text {
            "interim" => PumpOutput {
                event: Some(SttEvent::Interim {
                    text: "hel".to_string(),
                }),
                started: false,
                completed: false,
            },
            "oops" => PumpOutput {
                event: Some(SttEvent::Error {
                    message: "provider hiccup".to_string(),
                }),
                started: false,
                completed: false,
            },
            "final" => PumpOutput {
                event: Some(SttEvent::Final {
                    text: "hello".to_string(),
                }),
                started: false,
                completed: false,
            },
            "complete" => PumpOutput {
                event: None,
                started: false,
                completed: true,
            },
            _ => PumpOutput::IGNORED,
        }
    }

    #[test]
    fn duration_ms_zero_rate_empty_audio_and_truncation() {
        assert_eq!(make_req(16000, 0).duration_ms(), 0);
        assert_eq!(make_req(0, 0).duration_ms(), 0);
        assert_eq!(make_req(0, 16000).duration_ms(), 0);
        assert_eq!(make_req(15999, 16000).duration_ms(), 999);
        assert_eq!(make_req(1, 16000).duration_ms(), 0);
        assert_eq!(make_req(32001, 16000).duration_ms(), 2000);
        assert_eq!(make_req(22050, 44100).duration_ms(), 500);
        assert_eq!(make_req(8000, 8000).duration_ms(), 1000);
    }

    #[test]
    fn wav_bytes_empty_and_custom_rate_header_fields() {
        let empty = wav_bytes(&[], 8000);
        assert_eq!(empty.len(), 44);
        assert_eq!(&empty[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(empty[4..8].try_into().unwrap()), 36);
        assert_eq!(u32::from_le_bytes(empty[24..28].try_into().unwrap()), 8000);
        // byte rate = sample_rate * 2 (mono s16).
        assert_eq!(u32::from_le_bytes(empty[28..32].try_into().unwrap()), 16000);
        assert_eq!(u16::from_le_bytes(empty[32..34].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(empty[34..36].try_into().unwrap()), 16);
        assert_eq!(u32::from_le_bytes(empty[40..44].try_into().unwrap()), 0);
        assert!(empty[44..].is_empty());

        let wav = wav_bytes(&[-1], 44100);
        assert_eq!(wav.len(), 46);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 88200);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 2);
        assert_eq!(i16::from_le_bytes([wav[44], wav[45]]), -1);
    }

    #[test]
    fn s16le_empty_and_extrema_exact_bytes() {
        assert!(s16le_bytes(&[]).is_empty());
        let bytes = s16le_bytes(&[i16::MIN, i16::MAX, 0, -1, 1]);
        assert_eq!(
            &bytes[..],
            &[0x00u8, 0x80, 0xFF, 0x7F, 0x00, 0x00, 0xFF, 0xFF, 0x01, 0x00]
        );
    }

    #[test]
    fn error_display_covers_non_transport_variants() {
        assert_eq!(
            SttError::Provider {
                status: 429,
                body: "rate limited".to_string(),
            }
            .to_string(),
            "provider returned HTTP 429: rate limited"
        );
        assert_eq!(
            SttError::WebSocket("handshake failed".to_string()).to_string(),
            "websocket error: handshake failed"
        );
        assert_eq!(
            SttError::Config("missing api key".to_string()).to_string(),
            "configuration: missing api key"
        );
        assert_eq!(
            SttError::Protocol("bad frame".to_string()).to_string(),
            "protocol: bad frame"
        );
        assert_eq!(SttError::Finished.to_string(), "stream is already finished");
        let io_err: SttError =
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad pts").into();
        assert_eq!(io_err.to_string(), "io: bad pts");
    }

    #[test]
    fn stt_event_equality_distinguishes_kind_and_text() {
        let interim = SttEvent::Interim {
            text: "same".to_string(),
        };
        let final_ev = SttEvent::Final {
            text: "same".to_string(),
        };
        assert_ne!(interim, final_ev);
        assert_eq!(interim.clone(), interim);
        assert_ne!(
            interim,
            SttEvent::Interim {
                text: "different".to_string(),
            }
        );
        assert_eq!(
            SttEvent::Error {
                message: "boom".to_string(),
            },
            SttEvent::Error {
                message: "boom".to_string(),
            }
        );
        assert_ne!(
            SttEvent::Error {
                message: "boom".to_string(),
            },
            SttEvent::Error {
                message: "other".to_string(),
            }
        );
    }

    #[test]
    fn pump_output_ignored_is_inert() {
        let ignored = PumpOutput::IGNORED;
        assert_eq!(
            (ignored.event, ignored.started, ignored.completed),
            (None, false, false)
        );
    }

    #[tokio::test]
    async fn stream_channels_without_gate_routes_pcm_then_close_and_rejects_after_finish() {
        let StreamChannels {
            stream,
            mut audio_rx,
            started_tx,
            started_rx,
            ..
        } = stream_channels(false);
        assert!(started_tx.is_none());
        assert!(started_rx.is_none());

        stream.send_pcm(&[1, -2, 3]).await.unwrap();
        match audio_rx.recv().await {
            Some(StreamCommand::Pcm(samples)) => assert_eq!(samples, vec![1, -2, 3]),
            _ => panic!("expected Pcm command"),
        }

        stream.finish().await.unwrap();
        assert!(matches!(audio_rx.recv().await, Some(StreamCommand::Close)));

        assert!(matches!(stream.finish().await, Err(SttError::Finished)));
        assert!(matches!(
            stream.send_pcm(&[9]).await,
            Err(SttError::Finished)
        ));
        // Debug must not panic and must not leak channel internals.
        let dbg = format!("{stream:?}");
        assert!(dbg.contains("SttStream"), "debug output: {dbg}");
    }

    #[tokio::test]
    async fn stream_channels_with_gate_starts_closed_and_broadcasts_events() {
        let StreamChannels {
            mut stream,
            events_tx,
            started_tx,
            started_rx,
            ..
        } = stream_channels(true);
        assert!(started_tx.is_some());
        let started_rx = started_rx.expect("gate receiver");
        assert!(!*started_rx.borrow());

        events_tx
            .send(SttEvent::Interim {
                text: "live".to_string(),
            })
            .unwrap();
        let ev = tokio::time::timeout(std::time::Duration::from_secs(2), stream.events.recv())
            .await
            .expect("event within timeout")
            .unwrap();
        assert_eq!(
            ev,
            SttEvent::Interim {
                text: "live".to_string(),
            }
        );
    }

    #[tokio::test]
    async fn send_pcm_after_audio_receiver_dropped_reports_finished() {
        let StreamChannels {
            stream, audio_rx, ..
        } = stream_channels(false);
        drop(audio_rx);
        assert!(matches!(
            stream.send_pcm(&[1, 2]).await,
            Err(SttError::Finished)
        ));
    }

    #[tokio::test]
    async fn gated_pump_flushes_queued_pcm_only_after_started_acknowledgement() {
        use futures_util::{SinkExt, StreamExt};
        use tokio::net::TcpListener;
        use tokio_tungstenite::tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            assert_eq!(
                ws.next().await.unwrap().unwrap(),
                Message::Text("start".into())
            );
            ws.send(Message::Text("started".into())).await.unwrap();
            // Queued PCM must arrive only now, after the acknowledgement.
            match ws.next().await.unwrap().unwrap() {
                Message::Binary(bytes) => {
                    assert_eq!(bytes, s16le_bytes(&[7, -8]).to_vec());
                }
                _ => panic!("expected Binary PCM"),
            }
            assert_eq!(
                ws.next().await.unwrap().unwrap(),
                Message::Text("stop".into())
            );
            ws.send(Message::Text("hello".into())).await.unwrap();
        });

        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        let channels = stream_channels(true);
        channels.stream.send_pcm(&[7, -8]).await.unwrap();
        let mut stream = spawn_ws_pump(
            ws,
            channels,
            WsPumpConfig {
                close_message: "stop".into(),
                parse: parse_gate_test,
                pre_text: Some("start".into()),
            },
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            stream.finish().await.unwrap();
            assert_eq!(
                stream.events.recv().await.unwrap(),
                SttEvent::Final {
                    text: "hello".to_string(),
                }
            );
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn ungated_pump_forwards_events_ignores_binary_and_stops_on_completed() {
        use futures_util::{SinkExt, StreamExt};
        use tokio::net::TcpListener;
        use tokio_tungstenite::tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            // No pre_text: first frame must be the PCM binary itself.
            match ws.next().await.unwrap().unwrap() {
                Message::Binary(bytes) => {
                    assert_eq!(bytes, s16le_bytes(&[1, 2]).to_vec());
                }
                _ => panic!("expected Binary PCM"),
            }
            ws.send(Message::Text("interim".into())).await.unwrap();
            // Binary server frames are ignored by the reader pump.
            ws.send(Message::Binary(vec![9, 9])).await.unwrap();
            ws.send(Message::Text("oops".into())).await.unwrap();
            ws.send(Message::Text("unknown-noise".into()))
                .await
                .unwrap();
            ws.send(Message::Text("final".into())).await.unwrap();
            ws.send(Message::Text("complete".into())).await.unwrap();
            // Reader breaks on completed; writer still honours finish().
            assert_eq!(
                ws.next().await.unwrap().unwrap(),
                Message::Text("bye".into())
            );
        });

        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        let mut stream = spawn_ws_pump(
            ws,
            stream_channels(false),
            WsPumpConfig {
                close_message: "bye".into(),
                parse: parse_ungated_test,
                pre_text: None,
            },
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            stream.send_pcm(&[1, 2]).await.unwrap();
            assert_eq!(
                stream.events.recv().await.unwrap(),
                SttEvent::Interim {
                    text: "hel".to_string(),
                }
            );
            assert_eq!(
                stream.events.recv().await.unwrap(),
                SttEvent::Error {
                    message: "provider hiccup".to_string(),
                }
            );
            assert_eq!(
                stream.events.recv().await.unwrap(),
                SttEvent::Final {
                    text: "hello".to_string(),
                }
            );
            stream.finish().await.unwrap();
            server.await.unwrap();
        })
        .await
        .unwrap();
    }
}
