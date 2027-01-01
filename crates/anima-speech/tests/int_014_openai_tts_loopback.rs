// SPDX-License-Identifier: MIT

//! Integration tests for `anima_speech`'s OpenAI-compatible TTS client against a
//! real local `127.0.0.1:0` TCP/HTTP mock server.
//!
//! No network is used. `MockHttpServer` is `pub(crate)`, so this integration test
//! ships its own loopback server and drives the public `build_tts_client` API.

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anima_speech::{
    build_tts_client, AudioFormat, SpeechError, SpeechSynthesizer, SynthesizeOptions,
    TtsProviderConfig, TtsProviderKind,
};
use futures_util::StreamExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, Notify};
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
    /// Send the headers + `first` body bytes, wait for `gate`, then send `rest` and close.
    Stage {
        status: u16,
        content_type: String,
        first: Vec<u8>,
        rest: Vec<u8>,
        gate: Arc<Notify>,
    },
    /// Drop the TCP stream without replying.
    Drop,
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
        let addr = listener
            .local_addr()
            .expect("read loopback server local_addr");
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
        Script::Stage {
            status,
            content_type,
            first,
            rest,
            gate,
        } => {
            let head = format!(
                "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reason_phrase(status),
                first.len() + rest.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&first).await;
            gate.notified().await;
            let _ = stream.write_all(&rest).await;
            let _ = stream.shutdown().await;
        }
        Script::Drop => {
            drop(stream);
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
        204 => "No Content",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "",
    }
}

fn build_client(server: &LoopbackServer, api_key: Option<&str>) -> Arc<dyn SpeechSynthesizer> {
    build_tts_client(TtsProviderConfig {
        id: "openai-compatible-audio-speech".into(),
        kind: Some(TtsProviderKind::OpenAiCompatible),
        api_key: api_key.map(|s| s.to_string()),
        base_url: Some(server.base_url()),
        model: None,
        voice: None,
        extra: Default::default(),
    })
    .expect("build_tts_client must succeed for openai-compatible family")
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

fn json_body(req: &CapturedRequest) -> serde_json::Value {
    serde_json::from_slice(&req.body).expect("captured request body must be valid JSON")
}

// ---- PCM/WAV audio byte delivery over HTTP ----

/// One valid silent MPEG-1 Layer III mono frame (44.1 kHz, 128 kbps, 417 bytes).
fn silent_mp3_frame() -> Vec<u8> {
    let mut frame = vec![0u8; 417];
    frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0xC0]);
    frame
}

#[tokio::test]
async fn happy_path_pcm_wav_audio_delivery() {
    let mp3 = silent_mp3_frame();
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "audio/mpeg".into(),
        body: mp3.clone(),
    }])
    .await;

    let client = build_client(&server, Some("sk-test-key"));
    let opts = SynthesizeOptions {
        speed: Some(1.25),
        response_format: Some(AudioFormat::Mp3),
        ..Default::default()
    };
    let audio = collect(
        client
            .synthesize("hello world", "nova", &opts)
            .await
            .expect("synthesize must succeed"),
    )
    .await;
    assert_eq!(audio, mp3, "delivered bytes must match the MP3 payload");
    let decoded = rune_audio::decode(&audio).expect("delivered bytes must be valid MP3");
    assert_eq!(decoded.info.format, rune_audio::AudioFormat::Mp3);
    assert_eq!(decoded.info.sample_rate, 44_100);
    assert_eq!(decoded.info.channels, 1);
    assert_eq!(decoded.samples.len(), 1152);
    assert!(
        decoded.samples.iter().all(|&s| s == 0.0),
        "silent MP3 frame must decode to zero PCM"
    );

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, "/audio/speech");
    assert_eq!(reqs[0].header("authorization"), Some("Bearer sk-test-key"));
    assert_eq!(reqs[0].header("content-type"), Some("application/json"));

    let body = json_body(&reqs[0]);
    assert_eq!(body["model"], "tts-1");
    assert_eq!(body["input"], "hello world");
    assert_eq!(body["voice"], "nova");
    assert_eq!(body["speed"], 1.25);
    assert_eq!(body["response_format"], "mp3");
}

// ---- auth header & request JSON payload ----

#[tokio::test]
async fn auth_header_omitted_without_api_key() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "audio/mpeg".into(),
        body: vec![9],
    }])
    .await;

    let client = build_client(&server, None);
    let audio = collect(
        client
            .synthesize("hi", "", &SynthesizeOptions::default())
            .await
            .expect("synthesize must succeed"),
    )
    .await;
    assert_eq!(audio, vec![9]);

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].header("authorization").is_none());
    assert_eq!(json_body(&reqs[0])["voice"], "alloy");
}

#[tokio::test]
async fn request_json_payload_matches() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "audio/wav".into(),
        body: vec![5, 6],
    }])
    .await;

    let client = build_client(&server, Some("sk-test-key"));
    let mut opts = SynthesizeOptions {
        model: Some("tts-1-hd".into()),
        speed: Some(1.25),
        response_format: Some(AudioFormat::Wav),
        ..Default::default()
    };
    opts.extra
        .insert("language".into(), serde_json::json!("fr"));
    let _ = collect(
        client
            .synthesize("bonjour", "", &opts)
            .await
            .expect("synthesize must succeed"),
    )
    .await;

    let body = json_body(&server.requests()[0]);
    assert_eq!(body["model"], "tts-1-hd");
    assert_eq!(body["input"], "bonjour");
    assert_eq!(body["voice"], "alloy");
    assert_eq!(body["speed"], 1.25);
    assert_eq!(body["response_format"], "wav");
    assert_eq!(body["language"], "fr");
}

// ---- empty text ----

#[tokio::test]
async fn empty_text_returns_invalid_config_no_request() {
    let server = LoopbackServer::start(vec![]).await;
    let client = build_client(&server, Some("sk-test-key"));

    for text in ["", "   ", "\n\t "] {
        let err = client
            .synthesize(text, "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("empty text must error");
        assert!(
            matches!(&err, SpeechError::InvalidConfig(m) if m.contains("empty")),
            "got: {err:?}",
        );
    }
    assert!(server.requests().is_empty());
}

// ---- HTTP error mapping ----

#[tokio::test]
async fn http_401_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 401,
        content_type: "application/json".into(),
        body: r#"{"error":"bad key"}"#.as_bytes().to_vec(),
    }])
    .await;

    let client = build_client(&server, Some("sk-test-key"));
    let err = client
        .synthesize("hi", "v", &SynthesizeOptions::default())
        .await
        .err()
        .expect("401 must error");
    let msg = err.to_string();
    assert!(msg.contains("401"), "{msg}");
    assert!(msg.contains("bad key"), "{msg}");
    assert!(matches!(err, SpeechError::Provider(_)));
}

#[tokio::test]
async fn http_429_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 429,
        content_type: "text/plain".into(),
        body: "slow down".as_bytes().to_vec(),
    }])
    .await;

    let client = build_client(&server, Some("sk-test-key"));
    let err = client
        .synthesize("hi", "v", &SynthesizeOptions::default())
        .await
        .err()
        .expect("429 must error");
    let msg = err.to_string();
    assert!(msg.contains("429"), "{msg}");
    assert!(msg.contains("slow down"), "{msg}");
    assert!(matches!(err, SpeechError::Provider(_)));
}

#[tokio::test]
async fn http_500_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 500,
        content_type: "text/plain".into(),
        body: "internal boom".as_bytes().to_vec(),
    }])
    .await;

    let client = build_client(&server, Some("sk-test-key"));
    let err = client
        .synthesize("hi", "v", &SynthesizeOptions::default())
        .await
        .err()
        .expect("500 must error");
    let msg = err.to_string();
    assert!(msg.contains("500"), "{msg}");
    assert!(msg.contains("internal boom"), "{msg}");
    assert!(matches!(err, SpeechError::Provider(_)));
}

// ---- transport errors ----

#[tokio::test]
async fn connection_drop_maps_to_transport_error() {
    let server = LoopbackServer::start(vec![Script::Drop]).await;

    let client = build_client(&server, Some("sk-test-key"));
    let err = client
        .synthesize("hi", "v", &SynthesizeOptions::default())
        .await
        .err()
        .expect("connection drop must error");
    assert!(matches!(err, SpeechError::Transport(_)), "got: {err:?}");
}

// ---- empty body ----
#[tokio::test]
async fn empty_200_body_yields_empty_stream() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "application/octet-stream".into(),
        body: Vec::new(),
    }])
    .await;

    let client = build_client(&server, Some("sk-test-key"));
    let audio = collect(
        client
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .expect("synthesize must succeed"),
    )
    .await;
    assert!(audio.is_empty());
}

// ---- streaming chunks ----

const STREAM_FIRST: &[u8] = b"first-chunk-";
const STREAM_REST: &[u8] = b"second-chunk!!";
const STREAM_FULL: &[u8] = b"first-chunk-second-chunk!!";

#[tokio::test]
async fn streaming_chunks_delivered_in_order() {
    let gate = Arc::new(Notify::new());
    let server = LoopbackServer::start(vec![Script::Stage {
        status: 200,
        content_type: "audio/mpeg".into(),
        first: STREAM_FIRST.to_vec(),
        rest: STREAM_REST.to_vec(),
        gate: gate.clone(),
    }])
    .await;

    let client = build_client(&server, Some("sk-test-key"));
    let mut stream = client
        .synthesize("hello", "alloy", &SynthesizeOptions::default())
        .await
        .expect("synthesize must succeed");

    // The first chunk arrives before we release the server's second half.
    let chunk1 = stream
        .next()
        .await
        .expect("first chunk must arrive")
        .expect("first chunk must not be an error");
    assert!(!chunk1.is_empty());
    assert_ne!(
        chunk1.as_ref(),
        STREAM_FULL,
        "first delivery must be partial"
    );

    gate.notify_waiters();

    let mut got: Vec<u8> = chunk1.to_vec();
    while let Some(chunk) = stream.next().await {
        got.extend_from_slice(&chunk.expect("streaming chunk must not be an error"));
    }
    assert_eq!(got, STREAM_FULL);
    assert_eq!(server.requests().len(), 1);
}

// ---- sequential requests receive FIFO bodies ----

#[tokio::test]
async fn sequential_requests_receive_fifo_bodies() {
    let server = LoopbackServer::start(vec![
        Script::Reply {
            status: 200,
            content_type: "audio/mpeg".into(),
            body: b"body-one".to_vec(),
        },
        Script::Reply {
            status: 200,
            content_type: "audio/mpeg".into(),
            body: b"body-two".to_vec(),
        },
    ])
    .await;

    let client = build_client(&server, Some("sk-test-key"));
    let opts = SynthesizeOptions::default();

    let a = collect(
        client
            .synthesize("one", "v", &opts)
            .await
            .expect("first synthesize must succeed"),
    )
    .await;
    let b = collect(
        client
            .synthesize("two", "v", &opts)
            .await
            .expect("second synthesize must succeed"),
    )
    .await;

    assert_eq!(a, b"body-one");
    assert_eq!(b, b"body-two");
    assert_eq!(server.requests().len(), 2);
    assert_eq!(json_body(&server.requests()[0])["input"], "one");
    assert_eq!(json_body(&server.requests()[1])["input"], "two");
}
