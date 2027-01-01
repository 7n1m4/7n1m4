// SPDX-License-Identifier: MIT

//! Deterministic integration tests for `anima_speech` audio/WAV/PCM handling
//! through the public crate surface.
//!
//! The `wav` module is private (`mod wav;` in `src/lib.rs`) and its items are
//! not re-exported, so WAV/PCM conversion is exercised via the `speech-noop`
//! synthesizer, which wraps raw PCM16 into a 44-byte RIFF/PCM WAV header
//! (`wav_from_pcm16(&[], 24_000, 1)`). Corrupt and empty audio are rejected at
//! the config/synthesize boundary and by the `rune_audio` WAV decoder. Network
//! use is confined to a `127.0.0.1:0` loopback server.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anima_speech::{
    build_tts_client, AudioFormat, SpeechError, SpeechSynthesizer, SynthesizeOptions,
    TtsProviderConfig, TtsProviderKind,
};
use bytes::Bytes;
use futures_util::StreamExt as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const NOOP_SAMPLE_RATE: u32 = 24_000;
const NOOP_CHANNELS: u16 = 1;
const WAV_HEADER_LEN: usize = 44;

fn noop_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "speech-noop".to_string(),
        ..Default::default()
    }
}

async fn collect_noop_wav() -> Vec<u8> {
    let client = build_tts_client(noop_cfg()).expect("speech-noop builds");
    let stream = client
        .synthesize("anything", "", &SynthesizeOptions::default())
        .await
        .expect("noop synthesize");
    stream
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .map(|chunk| chunk.expect("audio chunk"))
        .flat_map(|bytes| bytes.to_vec())
        .collect()
}

fn u16_le(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(bytes[off..off + 2].try_into().unwrap())
}

fn u32_le(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
}

fn assert_riff_pcm_header(wav: &[u8], pcm_len: usize, sample_rate: u32, channels: u16) {
    assert_eq!(wav.len(), WAV_HEADER_LEN + pcm_len);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(u32_le(wav, 4), 36 + pcm_len as u32, "RIFF chunk size");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(&wav[12..16], b"fmt ");
    assert_eq!(u32_le(wav, 16), 16, "fmt chunk size");
    assert_eq!(u16_le(wav, 20), 1, "audio format = PCM");
    assert_eq!(u16_le(wav, 22), channels, "channel count");
    assert_eq!(u32_le(wav, 24), sample_rate, "sample rate");
    assert_eq!(
        u32_le(wav, 28),
        sample_rate * u32::from(channels) * 2,
        "byte rate"
    );
    assert_eq!(u16_le(wav, 32), channels * 2, "block align");
    assert_eq!(u16_le(wav, 34), 16, "bits per sample");
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(u32_le(wav, 40), pcm_len as u32, "data chunk size");
}

#[tokio::test]
async fn wav_via_noop_is_valid_empty_riff_pcm() {
    // PCM→WAV conversion through the public `speech-noop` path yields a
    // header-only RIFF/PCM WAV with zero PCM data.
    let wav = collect_noop_wav().await;
    assert_riff_pcm_header(&wav, 0, NOOP_SAMPLE_RATE, NOOP_CHANNELS);
    assert_eq!(wav.len(), WAV_HEADER_LEN);
    assert!(wav[WAV_HEADER_LEN..].is_empty());
    // Empty PCM: the data chunk carries no samples and the RIFF size covers
    // the header alone (36 + 0).
    assert_eq!(u32_le(&wav, 40), 0, "data chunk size = 0 for empty PCM");
    assert_eq!(u32_le(&wav, 4), 36, "RIFF size = 36 + 0");
}

#[tokio::test]
async fn wav_via_noop_single_chunk_then_stream_terminates() {
    // The noop emitter produces exactly one chunk and the stream ends.
    let client = build_tts_client(noop_cfg()).expect("speech-noop builds");
    let stream = client
        .synthesize("hello", "default-voice", &SynthesizeOptions::default())
        .await
        .expect("noop synthesize");
    let chunks: Vec<Result<Bytes, _>> = stream.collect().await;
    assert_eq!(chunks.len(), 1, "noop must emit a single one-shot chunk");
    let wav: Vec<u8> = chunks
        .into_iter()
        .flat_map(|c| c.unwrap().to_vec())
        .collect();
    assert_eq!(wav.len(), WAV_HEADER_LEN);
}

#[tokio::test]
async fn wav_noop_24khz_mono_pcm16_fields() {
    // Resample target: mono 24 kHz PCM16 header fields carried verbatim.
    let wav = collect_noop_wav().await;
    assert_eq!(u16_le(&wav, 22), NOOP_CHANNELS, "mono");
    assert_eq!(u32_le(&wav, 24), NOOP_SAMPLE_RATE, "sample rate");
    assert_eq!(
        u32_le(&wav, 28),
        NOOP_SAMPLE_RATE * u32::from(NOOP_CHANNELS) * 2,
        "byte rate = sample_rate * channels * 2"
    );
    assert_eq!(
        u16_le(&wav, 32),
        NOOP_CHANNELS * 2,
        "block align = channels * 2"
    );
    assert_eq!(u16_le(&wav, 34), 16, "bits per sample = 16");
    assert_eq!(u16_le(&wav, 20), 1, "audio format tag = PCM");
}

#[tokio::test]
async fn wav_header_magic_and_chunk_ids_at_expected_offsets() {
    // RIFF/WAVE/fmt/data markers live at the canonical RIFF offsets.
    let wav = collect_noop_wav().await;
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(&wav[12..16], b"fmt ");
    assert_eq!(&wav[36..40], b"data");
}

#[tokio::test]
async fn wav_corrupt_magic_is_detectable_at_known_offsets() {
    // Corrupting any container marker must be refused by the WAV decoder, not
    // merely visible as different bytes at a known offset.
    let wav = collect_noop_wav().await;
    assert!(
        rune_audio::decode_wav(&wav).is_ok(),
        "uncorrupted noop WAV must decode"
    );

    for (label, offset) in [("RIFF", 0), ("WAVE", 8), ("fmt ", 12), ("data", 36)] {
        let mut bad = wav.clone();
        bad[offset..offset + 4].copy_from_slice(b"NOPE");
        assert!(
            rune_audio::decode_wav(&bad).is_err(),
            "corrupted {label} chunk must be rejected by the decoder"
        );
    }
}

#[tokio::test]
async fn wav_truncated_below_header_is_rejected() {
    // A WAV shorter than 44 bytes cannot carry a complete RIFF/PCM header, and
    // the decoder must refuse every such length instead of guessing.
    let wav = collect_noop_wav().await;
    assert!(rune_audio::decode_wav(&wav).is_ok(), "full header decodes");
    for len in [0, 1, 20, 43] {
        let truncated = &wav[..len];
        assert!(truncated.len() < WAV_HEADER_LEN);
        assert!(
            truncated.get(40..44).is_none(),
            "data chunk size absent at {len}"
        );
        assert!(
            rune_audio::decode_wav(truncated).is_err(),
            "a {len}-byte WAV must be rejected"
        );
    }
}

#[tokio::test]
async fn explicit_noop_kind_custom_id_builds_and_synthesizes() {
    // The `Noop` family can be selected by explicit kind with an arbitrary id.
    let mut cfg = noop_cfg();
    cfg.id = "custom-noop-instance".to_string();
    cfg.kind = Some(TtsProviderKind::Noop);
    let client = build_tts_client(cfg).expect("explicit noop kind builds");
    assert_eq!(client.id(), "custom-noop-instance");

    let mut stream = client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
        .expect("custom noop synthesis");
    let wav = stream
        .next()
        .await
        .expect("WAV chunk")
        .expect("valid audio");
    assert!(stream.next().await.is_none(), "expected one WAV chunk");
    assert_eq!(wav.len(), WAV_HEADER_LEN);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_riff_pcm_header(&wav, 0, NOOP_SAMPLE_RATE, NOOP_CHANNELS);
}

#[test]
fn audio_format_serde_round_trip_all_variants() {
    // `AudioFormat` is the public format-negotiation enum; every variant
    // serializes to its lowercase tag and round-trips.
    for (format, tag) in [
        (AudioFormat::Mp3, "mp3"),
        (AudioFormat::Opus, "opus"),
        (AudioFormat::Aac, "aac"),
        (AudioFormat::Flac, "flac"),
        (AudioFormat::Wav, "wav"),
        (AudioFormat::Pcm, "pcm"),
    ] {
        let json = serde_json::to_string(&format).expect("serialize format");
        assert_eq!(json, format!("\"{tag}\""));
        let back: AudioFormat = serde_json::from_str(&json).expect("deserialize format");
        assert_eq!(back, format);
        assert_eq!(AudioFormat::parse(tag), Some(format));
    }
    assert!(serde_json::from_str::<AudioFormat>("\"ogg\"").is_err());
    assert_eq!(AudioFormat::parse("wave"), Some(AudioFormat::Wav));
    assert_eq!(AudioFormat::parse("pcm16"), Some(AudioFormat::Pcm));
}

#[tokio::test]
async fn synthesize_options_default_is_empty() {
    // Synthesis options default to all-none with an empty pass-through map.
    let opts = SynthesizeOptions::default();
    assert_eq!(opts.model, None);
    assert_eq!(opts.speed, None);
    assert_eq!(opts.pitch, None);
    assert_eq!(opts.response_format, None);
    assert_eq!(opts.intonation, None);
    assert_eq!(opts.volume, None);
    assert!(opts.extra.is_empty());
    assert!(opts.clone().extra.is_empty());

    // Options change the provider payload and extra fields survive the merge.
    let server = LoopbackServer::start(vec![b"default".to_vec(), b"payload".to_vec()]).await;
    let client = loopback_client(&server);
    collect(
        client
            .synthesize("hello", "nova", &SynthesizeOptions::default())
            .await
            .expect("default synth"),
    )
    .await;
    let default_body: serde_json::Value =
        serde_json::from_slice(&server.requests()[0]).expect("default request body must be JSON");
    assert_eq!(default_body.get("speed"), None);
    assert_eq!(default_body.get("response_format"), None);

    let mut extra = serde_json::Map::new();
    extra.insert("seed".into(), serde_json::json!(7));
    extra.insert("tag".into(), serde_json::json!("stereo"));
    let opts = SynthesizeOptions {
        model: Some("tts-1-hd".to_string()),
        speed: Some(1.5),
        response_format: Some(AudioFormat::Wav),
        extra,
        ..Default::default()
    };
    collect(
        client
            .synthesize("hello", "nova", &opts)
            .await
            .expect("custom synth"),
    )
    .await;
    let custom_body: serde_json::Value =
        serde_json::from_slice(&server.requests()[1]).expect("custom request body must be JSON");
    assert_eq!(custom_body["model"], "tts-1-hd");
    assert_eq!(custom_body["speed"], 1.5);
    assert_eq!(custom_body["response_format"], "wav");
    assert_eq!(custom_body["seed"], serde_json::json!(7));
    assert_eq!(custom_body["tag"], serde_json::json!("stereo"));
    assert_eq!(custom_body["input"], "hello");
}

#[tokio::test]
async fn empty_text_rejected_before_network() {
    // Empty/whitespace text is rejected at synthesize time before any request
    // reaches the provider.
    let server = LoopbackServer::start(vec![]).await;
    let client = loopback_client(&server);
    for text in ["", "   ", "\t\n"] {
        let err = client
            .synthesize(text, "", &SynthesizeOptions::default())
            .await
            .err()
            .unwrap_or_else(|| panic!("expected error for empty text {text:?}, got Ok"));
        assert!(
            matches!(err, SpeechError::InvalidConfig(_)),
            "{text:?} should fail validation before network, got {err:?}"
        );
        let msg = err.to_string();
        assert!(
            msg.contains("empty text"),
            "unexpected error for {text:?}: {msg}"
        );
    }
    assert!(
        server.requests().is_empty(),
        "whitespace text must not reach the loopback provider"
    );
}

#[test]
fn unknown_provider_id_rejected_invalid_config() {
    let cfg = TtsProviderConfig {
        id: "no-such-speech-provider".to_string(),
        ..Default::default()
    };
    match build_tts_client(cfg) {
        Err(err) => {
            let msg = err.to_string();
            assert!(msg.contains("unknown speech provider id"), "{msg}");
            assert!(msg.contains("no-such-speech-provider"), "{msg}");
        }
        Ok(_) => panic!("expected InvalidConfig for unknown id, got Ok"),
    }
}

#[tokio::test]
async fn unsupported_provider_rejected_unsupported_provider() {
    // Catalog rows registered but not ported surface `UnsupportedProvider`.
    let cfg = TtsProviderConfig {
        id: "moss-nano-local".to_string(),
        ..Default::default()
    };
    match build_tts_client(cfg) {
        Err(SpeechError::UnsupportedProvider(msg)) => {
            assert!(msg.contains("moss-nano-local"), "{msg}");
            assert!(msg.contains("In-process adapter"), "{msg}");
        }
        Err(other) => panic!("expected UnsupportedProvider, got {other:?}"),
        Ok(_) => panic!("expected UnsupportedProvider, got Ok"),
    }
}

#[tokio::test]
async fn multi_chunk_stream_concatenates_in_order() {
    // Chunking: real provider streamed audio arrives over a live connection and
    // concatenates in delivery order into one buffer.
    const FIRST: &[u8] = b"chunk-one";
    const REST: &[u8] = b"chunk-twochunk-three";
    const FULL: &[u8] = b"chunk-onechunk-twochunk-three";

    let server = LoopbackServer::start(vec![FIRST.to_vec(), REST.to_vec()]).await;
    let client = loopback_client(&server);

    let audio = collect(
        client
            .synthesize("hello", "nova", &SynthesizeOptions::default())
            .await
            .expect("synthesize must succeed"),
    )
    .await;
    assert_eq!(audio, FULL);
    assert_eq!(server.requests().len(), 1, "exactly one provider request");
}

/// Real loopback HTTP/1.1 server on `127.0.0.1:0` that captures request bodies
/// and answers in scripted audio chunks, each flushed as a separate TCP segment.
struct LoopbackServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl LoopbackServer {
    async fn start(chunks: Vec<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback server");
        let addr = listener.local_addr().expect("read loopback addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let chunks = Arc::new(chunks);
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let req_store = Arc::clone(&requests);
        let chunk_store = Arc::clone(&chunks);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => match accepted {
                        Ok((mut stream, _)) => {
                            let req_store = Arc::clone(&req_store);
                            let chunk_store = Arc::clone(&chunk_store);
                            tokio::spawn(async move {
                                if let Some(body) = read_http_body(&mut stream).await {
                                    req_store.lock().expect("requests mutex").push(body);
                                    let total: usize = chunk_store.iter().map(Vec::len).sum();
                                    let head = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                                    );
                                    let _ = stream.write_all(head.as_bytes()).await;
                                    for chunk in chunk_store.iter() {
                                        let _ = stream.write_all(chunk).await;
                                        let _ = stream.flush().await;
                                        tokio::task::yield_now().await;
                                    }
                                    let _ = stream.shutdown().await;
                                }
                            });
                        }
                        Err(_) => break,
                    },
                }
            }
        });

        Self {
            addr,
            requests,
            shutdown: Some(shutdown_tx),
            task,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    fn requests(&self) -> Vec<Vec<u8>> {
        self.requests.lock().expect("requests mutex").clone()
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

async fn read_http_body(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let len = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < len {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    Some(body)
}

fn loopback_client(server: &LoopbackServer) -> Arc<dyn SpeechSynthesizer> {
    build_tts_client(TtsProviderConfig {
        id: "openai-compatible-audio-speech".to_string(),
        kind: Some(TtsProviderKind::OpenAiCompatible),
        api_key: Some("sk-test".to_string()),
        base_url: Some(server.base_url()),
        ..Default::default()
    })
    .expect("openai-compatible loopback client builds")
}

async fn collect(
    mut stream: std::pin::Pin<
        Box<dyn futures_util::Stream<Item = Result<Bytes, SpeechError>> + Send>,
    >,
) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        out.extend_from_slice(&chunk.expect("audio chunk"));
    }
    out
}
