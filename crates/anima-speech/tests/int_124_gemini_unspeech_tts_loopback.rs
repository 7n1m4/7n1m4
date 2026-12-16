// SPDX-License-Identifier: MIT

//! Integration tests for the Gemini native TTS client (`google-gemini-audio-speech`) and the
//! unspeech proxy Microsoft backend (`microsoft-speech`) against a real local
//! `127.0.0.1:0` TCP/HTTP mock server, driven through the public `build_tts_client` API.
//!
//! No network is used. `MockHttpServer` is `pub(crate)`, so this integration test ships its
//! own loopback server (same harness shape as `int_014_openai_tts_loopback.rs`).

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anima_speech::{
    build_tts_client, SpeechError, SpeechSynthesizer, SynthesizeOptions, TtsProviderConfig,
};
use base64::Engine as _;
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// One request captured by the loopback server.
#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl CapturedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("captured request body must be valid JSON")
    }
}

/// Scripted reaction for the next incoming request.
#[derive(Clone)]
enum Script {
    /// Send a complete response and close the connection.
    Reply {
        status: u16,
        content_type: String,
        body: Vec<u8>,
    },
}

/// Real loopback HTTP/1.1 server bound to `127.0.0.1:0`.
struct LoopbackServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    _task: JoinHandle<()>,
    _shutdown: Option<oneshot::Sender<()>>,
}

impl LoopbackServer {
    async fn start(scripts: Vec<Script>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback server to 127.0.0.1:0");
        let addr = listener.local_addr().expect("read loopback server local_addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let queue: VecDeque<Script> = scripts.into_iter().collect();
        let queue = Arc::new(Mutex::new(queue));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let req_store = Arc::clone(&requests);
        let script_queue = Arc::clone(&queue);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => match accepted {
                        Ok((stream, _peer)) => {
                            let req_store = Arc::clone(&req_store);
                            let script_queue = Arc::clone(&script_queue);
                            tokio::spawn(async move {
                                handle_connection(stream, req_store, script_queue).await;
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
            _task: task,
            _shutdown: Some(shutdown_tx),
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.requests
            .lock()
            .expect("loopback server requests mutex poisoned")
            .clone()
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        if let Some(tx) = self._shutdown.take() {
            let _ = tx.send(());
        }
        self._task.abort();
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    scripts: Arc<Mutex<VecDeque<Script>>>,
) {
    let Ok(Some(req)) = read_http_request(&mut stream).await else {
        return;
    };

    requests
        .lock()
        .expect("loopback server requests mutex poisoned")
        .push(req);

    let script = scripts
        .lock()
        .expect("loopback server scripts mutex poisoned")
        .pop_front()
        .unwrap_or(Script::Reply {
            status: 500,
            content_type: "text/plain".into(),
            body: b"loopback: response queue exhausted".to_vec(),
        });

    match script {
        Script::Reply {
            status,
            content_type,
            body,
        } => {
            let head = format!(
                "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reason_phrase(status),
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.shutdown().await;
        }
    }
}

async fn read_http_request(stream: &mut TcpStream) -> std::io::Result<Option<CapturedRequest>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];

    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let head_bytes = &buf[..header_end];
    let body_start = header_end + 4;
    let head_str = String::from_utf8_lossy(head_bytes);
    let mut lines = head_str.split("\r\n");

    let request_line = match lines.next() {
        Some(line) if !line.is_empty() => line,
        _ => return Ok(None),
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let mut body = Vec::new();
    if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        body.extend_from_slice(&buf[body_start..]);
        while body.len() < len {
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(len);
    }

    Ok(Some(CapturedRequest {
        method,
        path,
        headers,
        body,
    }))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "",
    }
}

/// Deterministic PCM16 payload: 8 samples of an ascending ramp.
const PCM: &[u8] = &[0x00, 0x01, 0xF0, 0xFF, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80];

/// base64 PCM payload shaped like a Gemini `inlineData` part, with camelCase key.
fn gemini_audio_json(pcm: &[u8]) -> Vec<u8> {
    let b64 = base64::engine::general_purpose::STANDARD.encode(pcm);
    serde_json::to_vec(&json!({
        "candidates": [{
            "content": { "parts": [{ "inlineData": { "mimeType": "audio/l16;rate=24000", "data": b64 } }] }
        }]
    }))
    .expect("serialize gemini audio json")
}

fn build_gemini(server: &LoopbackServer) -> Arc<dyn SpeechSynthesizer> {
    build_tts_client(TtsProviderConfig {
        id: "google-gemini-audio-speech".into(),
        kind: None,
        api_key: Some("gemini-test-key".into()),
        base_url: Some(server.base_url()),
        model: None,
        voice: None,
        extra: Default::default(),
    })
    .expect("build_tts_client must succeed for google-gemini-audio-speech")
}

/// `TtsProviderKind::UnspeechProxy(UnspeechBackend)` is not publicly constructible from an
/// integration test (`UnspeechBackend` is not re-exported), so the Microsoft backend is
/// selected through the registry id alone (`kind: None`), exactly as a daemon config would.
fn build_microsoft(server: &LoopbackServer, voice: Option<&str>) -> Arc<dyn SpeechSynthesizer> {
    build_tts_client(TtsProviderConfig {
        id: "microsoft-speech".into(),
        kind: None,
        api_key: Some("unspeech-test-key".into()),
        base_url: Some(server.base_url()),
        model: None,
        voice: voice.map(|s| s.to_string()),
        extra: Default::default(),
    })
    .expect("build_tts_client must succeed for microsoft-speech")
}

async fn collect(
    mut stream: std::pin::Pin<
        Box<dyn futures_util::Stream<Item = Result<bytes::Bytes, SpeechError>> + Send>,
    >,
) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        out.extend_from_slice(&chunk.expect("audio chunk must not be an error"));
    }
    out
}

fn default_options() -> SynthesizeOptions {
    SynthesizeOptions::default()
}

// ---- Gemini happy path: POST generateContent, x-goog-api-key, base64 PCM16 → WAV ----

#[tokio::test]
async fn gemini_happy_path_wraps_base64_pcm_in_wav() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "application/json".into(),
        body: gemini_audio_json(PCM),
    }])
    .await;
    let client = build_gemini(&server);

    let stream = client
        .synthesize("hello world", "Kore", &default_options())
        .await
        .expect("gemini synthesize must succeed");
    let audio = collect(stream).await;

    assert!(
        audio.starts_with(b"RIFF") && audio[8..12] == *b"WAVE",
        "output must be WAV-wrapped, got {} bytes starting {:?}",
        audio.len(),
        audio.iter().take(4).copied().collect::<Vec<u8>>()
    );
    // 44-byte canonical header + 12 PCM bytes; data chunk claims the raw PCM length.
    assert_eq!(audio.len(), 44 + PCM.len());
    assert_eq!(&audio[36..40], b"data");
    assert_eq!(
        u32::from_le_bytes([audio[40], audio[41], audio[42], audio[43]]),
        PCM.len() as u32,
        "data chunk size must equal the raw PCM length"
    );
    assert_eq!(&audio[44..], PCM, "WAV data chunk must carry the decoded PCM verbatim");

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1, "exactly one request must reach the server");
    let req = &reqs[0];
    assert_eq!(req.method, "POST");
    assert_eq!(
        req.path, "/models/gemini-2.5-flash-preview-tts:generateContent",
        "catalog default model must appear in the generateContent path"
    );
    assert_eq!(req.header("x-goog-api-key"), Some("gemini-test-key"));
}

#[tokio::test]
async fn gemini_request_payload_matches_generate_content_contract() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "application/json".into(),
        body: gemini_audio_json(PCM),
    }])
    .await;
    let client = build_gemini(&server);

    let mut options = default_options();
    options.model = Some("gemini-2.5-pro-preview-tts".into());
    let stream = client
        .synthesize("say this", "", &options)
        .await
        .expect("gemini synthesize must succeed");
    let _ = collect(stream).await;

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    let req = &reqs[0];
    assert_eq!(
        req.path,
        "/models/gemini-2.5-pro-preview-tts:generateContent",
        "options.model override must select the path model"
    );
    assert_eq!(req.header("content-type"), Some("application/json"));

    let body = req.json();
    assert_eq!(
        body,
        json!({
            "contents": [{ "parts": [{ "text": "say this" }] }],
            "generationConfig": {
                "responseModalities": ["AUDIO"],
                "speechConfig": { "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": "Kore" } } }
            }
        }),
        "empty call voice must fall back to the catalog default voice Kore"
    );
}

// ---- Gemini rejections: empty text / missing key never reach the wire ----

#[tokio::test]
async fn gemini_empty_text_rejected_without_request() {
    let server = LoopbackServer::start(vec![]).await;
    let client = build_gemini(&server);

    match client
        .synthesize("   ", "Kore", &default_options())
        .await {
    Err(err) => match err {
            SpeechError::InvalidConfig(msg) => {
                assert!(
                    msg.contains("missing input text"),
                    "unexpected message: {msg}"
                );
            }
            other => panic!("expected InvalidConfig, got {other:?}"),
    },
    Ok(_) => panic!("whitespace-only text must be rejected"),
}
    assert!(server.requests().is_empty(), "no request may be sent");
}

#[tokio::test]
async fn gemini_missing_api_key_rejected_at_build() {
    let server = LoopbackServer::start(vec![]).await;
    match build_tts_client(TtsProviderConfig {
        id: "google-gemini-audio-speech".into(),
        kind: None,
        api_key: None,
        base_url: Some(server.base_url()),
        model: None,
        voice: None,
        extra: Default::default(),
    }) {
    Err(err) => match err {
            SpeechError::InvalidConfig(msg) => {
                assert!(msg.contains("API key required"), "unexpected message: {msg}");
            }
            other => panic!("expected InvalidConfig, got {other:?}"),
    },
    Ok(_) => panic!("catalog requires_api_key must be enforced"),
}
    assert!(server.requests().is_empty());
}

// ---- Gemini HTTP error mapping ----

#[tokio::test]
async fn gemini_http_401_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 401,
        content_type: "text/plain".into(),
        body: b"invalid api key".to_vec(),
    }])
    .await;
    let client = build_gemini(&server);

    match client
        .synthesize("hello", "Kore", &default_options())
        .await {
    Err(err) => match err {
            SpeechError::Provider(msg) => {
                assert!(msg.contains("401"), "status must be surfaced: {msg}");
                assert!(msg.contains("invalid api key"), "error body must be embedded: {msg}");
            }
            other => panic!("expected Provider, got {other:?}"),
    },
    Ok(_) => panic!("401 must not succeed"),
}
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn gemini_http_429_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 429,
        content_type: "text/plain".into(),
        body: b"rate limited".to_vec(),
    }])
    .await;
    let client = build_gemini(&server);

    match client
        .synthesize("hello", "Kore", &default_options())
        .await {
    Err(err) => match err {
            SpeechError::Provider(msg) => {
                assert!(msg.contains("429") && msg.contains("rate limited"), "{msg}");
            }
            other => panic!("expected Provider, got {other:?}"),
    },
    Ok(_) => panic!("429 must not succeed"),
}
}

#[tokio::test]
async fn gemini_http_500_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 500,
        content_type: "text/plain".into(),
        body: b"boom".to_vec(),
    }])
    .await;
    let client = build_gemini(&server);

    match client
        .synthesize("hello", "Kore", &default_options())
        .await {
    Err(err) => match err {
            SpeechError::Provider(msg) => {
                assert!(msg.contains("500") && msg.contains("boom"), "{msg}");
            }
            other => panic!("expected Provider, got {other:?}"),
    },
    Ok(_) => panic!("500 must not succeed"),
}
}

// ---- Gemini malformed response handling ----

#[tokio::test]
async fn gemini_non_json_200_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "text/plain".into(),
        body: b"<html>not json</html>".to_vec(),
    }])
    .await;
    let client = build_gemini(&server);

    match client
        .synthesize("hello", "Kore", &default_options())
        .await {
    Err(err) => match err {
            SpeechError::Provider(msg) => {
                assert!(msg.contains("non-JSON"), "unexpected message: {msg}");
            }
            other => panic!("expected Provider, got {other:?}"),
    },
    Ok(_) => panic!("non-JSON body must not succeed"),
}
}

#[tokio::test]
async fn gemini_missing_inline_data_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "application/json".into(),
        body: serde_json::to_vec(&json!({ "candidates": [{ "content": { "parts": [] } }] }))
            .expect("serialize"),
    }])
    .await;
    let client = build_gemini(&server);

    match client
        .synthesize("hello", "Kore", &default_options())
        .await {
    Err(err) => match err {
            SpeechError::Provider(msg) => {
                assert!(msg.contains("inlineData"), "unexpected message: {msg}");
            }
            other => panic!("expected Provider, got {other:?}"),
    },
    Ok(_) => panic!("missing inlineData must not succeed"),
}
}

#[tokio::test]
async fn gemini_invalid_base64_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "application/json".into(),
        body: serde_json::to_vec(&json!({
            "candidates": [{
                "content": { "parts": [{ "inlineData": { "data": "!!!not-base64!!!" } }] }
            }]
        }))
        .expect("serialize"),
    }])
    .await;
    let client = build_gemini(&server);

    match client
        .synthesize("hello", "Kore", &default_options())
        .await {
    Err(err) => match err {
            SpeechError::Provider(msg) => {
                assert!(msg.contains("base64"), "unexpected message: {msg}");
            }
            other => panic!("expected Provider, got {other:?}"),
    },
    Ok(_) => panic!("invalid base64 must not succeed"),
}
}

// ---- Unspeech Microsoft happy path ----

#[tokio::test]
async fn unspeech_microsoft_happy_path_bearer_post_binary_stream() {
    let binary = b"mp3-audio-from-unspeech\x00\xff";
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "audio/mpeg".into(),
        body: binary.to_vec(),
    }])
    .await;
    let client = build_microsoft(&server, Some("Aria"));

    let stream = client
        .synthesize("hello world", "", &default_options())
        .await
        .expect("unspeech synthesize must succeed");
    let audio = collect(stream).await;
    assert_eq!(audio, binary, "unspeech bytes must pass through verbatim");

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    let req = &reqs[0];
    assert_eq!(req.method, "POST");
    assert_eq!(req.path, "/audio/speech");
    assert_eq!(
        req.header("authorization"),
        Some("Bearer unspeech-test-key"),
        "unspeech auth must be a Bearer token"
    );
    assert_eq!(req.header("content-type"), Some("application/json"));

    let body = req.json();
    assert_eq!(body["model"], json!("microsoft/v1"), "model must be provider-prefixed");
    assert_eq!(body["input"], json!("hello world"));
    assert_eq!(body["voice"], json!("Aria"), "explicit call voice must be sent");
    assert!(
        body.get("extra_body").is_none(),
        "no extras configured, extra_body must be absent: {body}"
    );
}

#[tokio::test]
async fn unspeech_microsoft_empty_call_voice_omits_voice_field() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "audio/mpeg".into(),
        body: b"x".to_vec(),
    }])
    .await;
    let client = build_microsoft(&server, None);

    let stream = client
        .synthesize("hi", "", &default_options())
        .await
        .expect("unspeech synthesize must succeed");
    let _ = collect(stream).await;

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    let body = reqs[0].json();
    assert!(
        body.get("voice").is_none(),
        "empty voice must not be sent on the wire: {body}"
    );
    assert_eq!(body["model"], json!("microsoft/v1"));
}

#[tokio::test]
async fn unspeech_microsoft_options_model_override_gets_prefixed() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "audio/mpeg".into(),
        body: b"x".to_vec(),
    }])
    .await;
    let client = build_microsoft(&server, None);

    let mut options = default_options();
    options.model = Some("v1".into());
    let stream = client
        .synthesize("hi", "", &options)
        .await
        .expect("unspeech synthesize must succeed");
    let _ = collect(stream).await;

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].json()["model"], json!("microsoft/v1"));
}

// ---- Unspeech rejections and error mapping ----

#[tokio::test]
async fn unspeech_microsoft_empty_text_rejected_without_request() {
    let server = LoopbackServer::start(vec![]).await;
    let client = build_microsoft(&server, Some("Aria"));

    match client
        .synthesize("", "Aria", &default_options())
        .await {
    Err(err) => match err {
            SpeechError::InvalidConfig(msg) => {
                assert!(msg.contains("empty text"), "unexpected message: {msg}");
            }
            other => panic!("expected InvalidConfig, got {other:?}"),
    },
    Ok(_) => panic!("empty text must be rejected"),
}
    assert!(server.requests().is_empty(), "no request may be sent");
}

#[tokio::test]
async fn unspeech_microsoft_http_401_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 401,
        content_type: "text/plain".into(),
        body: b"bad credential".to_vec(),
    }])
    .await;
    let client = build_microsoft(&server, Some("Aria"));

    match client
        .synthesize("hello", "Aria", &default_options())
        .await {
    Err(err) => match err {
            SpeechError::Provider(msg) => {
                assert!(msg.contains("401"), "status must be surfaced: {msg}");
                assert!(msg.contains("bad credential"), "error body must be embedded: {msg}");
            }
            other => panic!("expected Provider, got {other:?}"),
    },
    Ok(_) => panic!("401 must not succeed"),
}
}

#[tokio::test]
async fn unspeech_microsoft_http_429_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 429,
        content_type: "text/plain".into(),
        body: b"too many requests".to_vec(),
    }])
    .await;
    let client = build_microsoft(&server, Some("Aria"));

    match client
        .synthesize("hello", "Aria", &default_options())
        .await {
    Err(err) => match err {
            SpeechError::Provider(msg) => {
                assert!(msg.contains("429") && msg.contains("too many requests"), "{msg}");
            }
            other => panic!("expected Provider, got {other:?}"),
    },
    Ok(_) => panic!("429 must not succeed"),
}
}

#[tokio::test]
async fn unspeech_microsoft_http_500_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 500,
        content_type: "text/plain".into(),
        body: b"upstream failure".to_vec(),
    }])
    .await;
    let client = build_microsoft(&server, Some("Aria"));

    match client
        .synthesize("hello", "Aria", &default_options())
        .await {
    Err(err) => match err {
            SpeechError::Provider(msg) => {
                assert!(
                    msg.contains("500") && msg.contains("upstream failure"),
                    "{msg}"
                );
            }
            other => panic!("expected Provider, got {other:?}"),
    },
    Ok(_) => panic!("500 must not succeed"),
}
}

#[tokio::test]
async fn unspeech_microsoft_empty_200_body_yields_empty_stream() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "audio/mpeg".into(),
        body: Vec::new(),
    }])
    .await;
    let client = build_microsoft(&server, Some("Aria"));

    let stream = client
        .synthesize("hello", "Aria", &default_options())
        .await
        .expect("empty 200 must still produce a stream");
    let audio = collect(stream).await;
    assert!(audio.is_empty(), "empty response body yields zero audio bytes");
    assert_eq!(server.requests().len(), 1);
}