// SPDX-License-Identifier: MIT
//! Deterministic edge-case integration tests for `client_openrouter.rs`,
//! `client_unspeech.rs`, and `client_player2.rs` via the public exports of
//! `anima_speech`.
//!
//! Uses only `build_tts_client`, `TtsProviderConfig`, and `SynthesizeOptions`;
//! no `src/` internals, no `#[allow(...)]`, no external network. Local
//! loopback mock HTTP is used for happy-path and error-mapping coverage.

use anima_speech::{build_tts_client, SynthesizeOptions, TtsProviderConfig};
use base64::Engine as _;
use bytes::Bytes;
use futures_util::StreamExt as _;
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// A scripted HTTP response for [`MockServer`].
struct MockResponse {
    status: u16,
    content_type: String,
    body: Vec<u8>,
}

impl MockResponse {
    fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type: "application/json".into(),
            body: body.into().into_bytes(),
        }
    }

    fn bytes(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type: content_type.into(),
            body: body.into(),
        }
    }

    fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: "application/octet-stream".into(),
            body: Vec::new(),
        }
    }
}

/// A single captured HTTP/1.1 request.
#[derive(Clone, Debug)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

/// Deterministic localhost HTTP/1.1 mock server.
///
/// Accepts connections, reads one request per connection, stores it, pops
/// the next scripted response from a FIFO queue, sends it, and closes the
/// connection. When the queue is exhausted, responds with 500.
struct MockServer {
    base_url: String,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    _task: JoinHandle<()>,
}

impl MockServer {
    async fn start(responses: Vec<MockResponse>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server");
        let addr = listener.local_addr().expect("local addr");
        let base_url = format!("http://127.0.0.1:{}", addr.port());

        let requests = Arc::new(Mutex::new(Vec::new()));
        let responses = Arc::new(Mutex::new(responses.into_iter().collect()));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel();

        let req_store = Arc::clone(&requests);
        let resp_queue = Arc::clone(&responses);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown_rx => break,
                    res = listener.accept() => {
                        let (stream, _peer) = match res {
                            Ok(s) => s,
                            Err(_) => break,
                        };
                        let req_store = Arc::clone(&req_store);
                        let resp_queue = Arc::clone(&resp_queue);
                        tokio::spawn(async move {
                            let _ = handle_connection(stream, req_store, resp_queue).await;
                        });
                    }
                }
            }
        });

        Self {
            base_url,
            requests,
            shutdown_tx: Some(shutdown_tx),
            _task: task,
        }
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.requests.lock().expect("poisoned").clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self._task.abort();
    }
}

async fn handle_connection(
    mut stream: tokio::net::TcpStream,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    responses: Arc<Mutex<VecDeque<MockResponse>>>,
) -> std::io::Result<()> {
    // Read headers
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head.split("\r\n");

    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    // Read body based on Content-Length
    let mut body = Vec::new();
    if let Some(cl) = headers.get("content-length").and_then(|v| v.parse::<usize>().ok()) {
        let after_headers = &buf[header_end + 4..];
        let take = cl.min(after_headers.len());
        body.extend_from_slice(&after_headers[..take]);
        let mut remaining = cl.saturating_sub(take);
        while remaining > 0 {
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            let take = remaining.min(n);
            body.extend_from_slice(&chunk[..take]);
            remaining -= take;
        }
    }

    // Capture request
    requests.lock().expect("poisoned").push(CapturedRequest {
        method,
        path,
        headers,
        body,
    });

    // Pop response
    let next = responses
        .lock()
        .expect("poisoned")
        .pop_front()
        .unwrap_or_else(|| MockResponse::empty(500));

    let head_str = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        next.status,
        reason_phrase(next.status),
        next.content_type,
        next.body.len()
    );
    stream.write_all(head_str.as_bytes()).await?;
    if !next.body.is_empty() {
        stream.write_all(&next.body).await?;
    }
    stream.shutdown().await
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

fn cfg_for(id: &str) -> TtsProviderConfig {
    TtsProviderConfig {
        id: id.to_owned(),
        ..Default::default()
    }
}

#[test]
fn openrouter_build_rejects_missing_api_key() {
    let cfg = TtsProviderConfig {
        id: "openrouter-audio-speech".to_owned(),
        ..Default::default()
    };
    let err = match build_tts_client(cfg) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let msg = err.to_string();
    assert!(msg.contains("invalid config"), "{msg}");
    assert!(msg.contains("API key required"), "{msg}");
    assert!(msg.contains("openrouter-audio-speech"), "{msg}");
}

#[tokio::test]
async fn openrouter_empty_text_rejected_before_network() {
    let mut cfg = cfg_for("openrouter-audio-speech");
    cfg.api_key = Some("sk-test".to_owned());
    cfg.base_url = Some("http://127.0.0.1:9/v1/".to_owned());
    let client = build_tts_client(cfg).expect("build openrouter client");

    for text in ["", "   ", "\t\n"] {
        let err = match client
            .synthesize(text, "", &SynthesizeOptions::default())
            .await
        {
            Err(e) => e,
            Ok(_) => panic!("expected an error, got Ok"),
        };
        let msg = err.to_string();
        assert!(msg.contains("empty text"), "unexpected error: {msg}");
    }
}

#[tokio::test]
async fn openrouter_happy_path_mocked_wav() {
    let pcm: Vec<u8> = vec![0x01, 0x00, 0x00, 0x00, 0xff, 0x7f, 0x00, 0x80];
    let encoded = base64::engine::general_purpose::STANDARD.encode(&pcm);
    let body = format!(
        "data: {{\"choices\":[{{\"delta\":{{\"audio\":{{\"data\":\"{}\"}}}}}}]}}\n\ndata: [DONE]\n\n",
        encoded
    );
    let server = MockServer::start(vec![MockResponse::bytes(200, "text/event-stream", body)]).await;

    let mut cfg = cfg_for("openrouter-audio-speech");
    cfg.api_key = Some("sk-test".to_owned());
    cfg.base_url = Some(server.base_url().to_owned());
    let client = build_tts_client(cfg).expect("build openrouter client");

    let stream = client
        .synthesize("hello world", "alloy", &SynthesizeOptions::default())
        .await
        .expect("synthesize");
    let chunks: Vec<Result<Bytes, _>> = stream.collect().await;
    let wav: Vec<u8> = chunks
        .into_iter()
        .flat_map(|c| c.expect("audio chunk ok").to_vec())
        .collect();

    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(&wav[12..16], b"fmt ");
    assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1);
    assert_eq!(u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]), 24_000);
    assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16);
    assert_eq!(
        u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]) as usize,
        pcm.len()
    );
    assert_eq!(&wav[44..], pcm.as_slice());

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, "/chat/completions");
    assert_eq!(
        reqs[0].headers.get("authorization"),
        Some(&"Bearer sk-test".to_string())
    );
    let body_json: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    assert_eq!(body_json["model"], "openai/gpt-audio-mini");
    assert_eq!(body_json["modalities"], json!(["text", "audio"]));
    assert_eq!(
        body_json["audio"],
        json!({"voice": "alloy", "format": "pcm16"})
    );
    assert_eq!(body_json["stream"], true);
}

#[test]
fn unspeech_build_rejects_missing_api_key_microsoft() {
    let cfg = TtsProviderConfig {
        id: "microsoft-speech".to_owned(),
        ..Default::default()
    };
    let err = match build_tts_client(cfg) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let msg = err.to_string();
    assert!(msg.contains("invalid config"), "{msg}");
    assert!(msg.contains("API key required"), "{msg}");
    assert!(msg.contains("microsoft-speech"), "{msg}");
}

#[tokio::test]
async fn unspeech_empty_text_rejected_before_network() {
    let mut cfg = cfg_for("microsoft-speech");
    cfg.api_key = Some("secret-key".to_owned());
    cfg.base_url = Some("http://127.0.0.1:9/v1/".to_owned());
    let client = build_tts_client(cfg).expect("build microsoft client");

    for text in ["", "   ", "\t\n"] {
        let err = match client
            .synthesize(text, "", &SynthesizeOptions::default())
            .await
        {
            Err(e) => e,
            Ok(_) => panic!("expected an error, got Ok"),
        };
        let msg = err.to_string();
        assert!(msg.contains("empty text"), "unexpected error: {msg}");
    }
}

#[tokio::test]
async fn unspeech_happy_path_mocked_audio() {
    let server = MockServer::start(vec![MockResponse::bytes(200, "audio/mpeg", vec![9, 8, 7])])
        .await;

    let mut cfg = cfg_for("microsoft-speech");
    cfg.api_key = Some("secret-key".to_owned());
    cfg.base_url = Some(server.base_url().to_owned());
    let client = build_tts_client(cfg).expect("build microsoft client");

    let stream = client
        .synthesize("hello", "Aria", &SynthesizeOptions::default())
        .await
        .expect("synthesize");
    let chunks: Vec<Result<Bytes, _>> = stream.collect().await;
    let audio: Vec<u8> = chunks
        .into_iter()
        .flat_map(|c| c.expect("audio chunk ok").to_vec())
        .collect();

    assert_eq!(audio, vec![9, 8, 7]);

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, "/audio/speech");
    assert_eq!(
        reqs[0].headers.get("authorization"),
        Some(&"Bearer secret-key".to_string())
    );
    let body_json: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    assert_eq!(body_json["model"], "microsoft/v1");
    assert_eq!(body_json["input"], "hello");
    assert_eq!(body_json["voice"], "Aria");
}

#[tokio::test]
async fn unspeech_volcengine_rejects_missing_app_id() {
    let mut cfg = cfg_for("volcengine");
    cfg.api_key = Some("secret-key".to_owned());
    cfg.base_url = Some("http://127.0.0.1:9/v1/".to_owned());
    let client = build_tts_client(cfg).expect("build volcengine client");

    let err = match client
        .synthesize("hi", "", &SynthesizeOptions::default())
        .await
    {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let msg = err.to_string();
    assert!(msg.contains("app_id"), "{msg}");
}

#[tokio::test]
async fn player2_empty_text_rejected_before_network() {
    let mut cfg = cfg_for("player2-speech");
    cfg.base_url = Some("http://127.0.0.1:9/v1/".to_owned());
    let client = build_tts_client(cfg).expect("build player2 client");

    for text in ["", "   ", "\t\n"] {
        let err = match client
            .synthesize(text, "", &SynthesizeOptions::default())
            .await
        {
            Err(e) => e,
            Ok(_) => panic!("expected an error, got Ok"),
        };
        let msg = err.to_string();
        assert!(msg.contains("empty text"), "unexpected error: {msg}");
    }
}

#[tokio::test]
async fn player2_happy_path_mocked_audio() {
    let encoded = base64::engine::general_purpose::STANDARD.encode([9u8, 8u8, 7u8]);
    let payload = json!({ "data": encoded }).to_string();
    let server = MockServer::start(vec![MockResponse::json(200, payload)]).await;

    let mut cfg = cfg_for("player2-speech");
    cfg.base_url = Some(server.base_url().to_owned());
    let client = build_tts_client(cfg).expect("build player2 client");

    let stream = client
        .synthesize("hello", "spoken-voice", &SynthesizeOptions::default())
        .await
        .expect("synthesize");
    let chunks: Vec<Result<Bytes, _>> = stream.collect().await;
    let audio: Vec<u8> = chunks
        .into_iter()
        .flat_map(|c| c.expect("audio chunk ok").to_vec())
        .collect();

    assert_eq!(audio, vec![9, 8, 7]);

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, "/tts/speak");
    assert_eq!(
        reqs[0].headers.get("player2-game-key"),
        Some(&"airi".to_string())
    );
    let body_json: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    assert_eq!(body_json["text"], "hello");
    assert_eq!(body_json["voice_ids"], json!(["spoken-voice"]));
    assert_eq!(body_json["play_in_app"], false);
    assert_eq!(body_json["speed"], 1.0);
}

#[test]
fn unknown_provider_id_rejected_invalid_config() {
    let cfg = TtsProviderConfig {
        id: "no-such-speech-provider".to_owned(),
        ..Default::default()
    };
    let err = match build_tts_client(cfg) {
        Err(e) => e,
        Ok(_) => panic!("expected an error, got Ok"),
    };
    let msg = err.to_string();
    let debug = format!("{err:?}");
    assert!(msg.contains("unknown speech provider id"), "{msg}");
    assert!(debug.starts_with("InvalidConfig("), "{debug}");
}
