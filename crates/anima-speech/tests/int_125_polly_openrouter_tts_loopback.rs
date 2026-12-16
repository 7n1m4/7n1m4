// SPDX-License-Identifier: MIT

//! Integration tests for `anima_speech`'s OpenRouter and Polly TTS clients against a
//! real local `127.0.0.1:0` TCP/HTTP mock server.
//!
//! No network is used. `MockHttpServer` is `pub(crate)`, so this integration test
//! ships its own loopback server and drives the public `build_tts_client` API.

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anima_speech::{build_tts_client, SpeechError, SpeechSynthesizer, SynthesizeOptions, TtsProviderConfig, TtsProviderKind};
use base64::Engine as _;
use futures_util::StreamExt;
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
        204 => "No Content",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "",
    }
}

fn build_openrouter_client(server: &LoopbackServer, api_key: Option<&str>) -> Arc<dyn SpeechSynthesizer> {
    build_tts_client(TtsProviderConfig {
        id: "openrouter-audio-speech".into(),
        kind: Some(TtsProviderKind::OpenRouterAudio),
        api_key: api_key.map(|s| s.to_string()),
        base_url: Some(server.base_url()),
        model: None,
        voice: None,
        extra: Default::default(),
    })
    .expect("build_tts_client must succeed for openrouter family")
}

fn build_polly_client(server: &LoopbackServer, api_key: Option<&str>, secret: Option<&str>) -> Arc<dyn SpeechSynthesizer> {
    let mut extra = serde_json::Map::new();
    if let Some(s) = secret {
        extra.insert("secret_access_key".into(), serde_json::Value::String(s.to_string()));
    }
    extra.insert("region".into(), serde_json::Value::String("us-east-1".into()));
    build_tts_client(TtsProviderConfig {
        id: "aws-polly-tts".into(),
        kind: Some(TtsProviderKind::Polly),
        api_key: api_key.map(|s| s.to_string()),
        base_url: Some(server.base_url()),
        model: None,
        voice: None,
        extra,
    })
    .expect("build_tts_client must succeed for polly family")
}

async fn collect(
    mut stream: std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<bytes::Bytes, SpeechError>> + Send>>,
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

// ---- OpenRouter: PCM/WAV audio delivery over HTTP ----

#[tokio::test]
async fn openrouter_happy_path_pcm_wav_audio_delivery() {
    let pcm: Vec<u8> = vec![0x01, 0x00, 0x00, 0x00, 0xff, 0x7f, 0x00, 0x80];
    let encoded = base64::engine::general_purpose::STANDARD.encode(&pcm);
    let body = format!(
        "data: {{\"choices\":[{{\"delta\":{{\"audio\":{{\"data\":\"{}\"}}}}}}]}}\n\ndata: [DONE]\n\n",
        encoded
    );
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "text/event-stream".into(),
        body: body.into_bytes(),
    }])
    .await;

    let client = build_openrouter_client(&server, Some("sk-test-key"));
    let opts = SynthesizeOptions::default();
    let audio = collect(
        client
            .synthesize("hello world", "alloy", &opts)
            .await
            .expect("synthesize must succeed"),
    )
    .await;

    assert_eq!(&audio[0..4], b"RIFF");
    assert_eq!(&audio[8..12], b"WAVE");
    assert_eq!(&audio[12..16], b"fmt ");
    assert_eq!(u16::from_le_bytes([audio[22], audio[23]]), 1);
    assert_eq!(u32::from_le_bytes([audio[24], audio[25], audio[26], audio[27]]), 24_000);
    assert_eq!(u16::from_le_bytes([audio[34], audio[35]]), 16);
    assert_eq!(
        u32::from_le_bytes([audio[40], audio[41], audio[42], audio[43]]) as usize,
        pcm.len()
    );
    assert_eq!(&audio[44..], pcm.as_slice());

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, "/chat/completions");
    assert_eq!(
        reqs[0].header("authorization"),
        Some("Bearer sk-test-key")
    );
    let body_json = json_body(&reqs[0]);
    assert_eq!(body_json["model"], "openai/gpt-audio-mini");
    assert_eq!(body_json["modalities"], serde_json::json!(["text", "audio"]));
    assert_eq!(
        body_json["audio"],
        serde_json::json!({"voice": "alloy", "format": "pcm16"})
    );
    assert_eq!(body_json["stream"], true);
}

#[tokio::test]
async fn openrouter_request_json_payload_matches() {
    let body = "data: {\"choices\":[{\"delta\":{\"audio\":{\"data\":\"AAAA\"}}}]}\n\ndata: [DONE]\n\n";
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "text/event-stream".into(),
        body: body.as_bytes().to_vec(),
    }])
    .await;

    let client = build_openrouter_client(&server, Some("sk-payload-test"));
    let opts = SynthesizeOptions::default();
    let _audio = collect(
        client
            .synthesize("test text", "nova", &opts)
            .await
            .expect("synthesize must succeed"),
    )
    .await;

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    let body_json = json_body(&reqs[0]);
    assert_eq!(body_json["model"], "openai/gpt-audio-mini");
    assert_eq!(body_json["modalities"], serde_json::json!(["text", "audio"]));
    assert_eq!(
        body_json["audio"],
        serde_json::json!({"voice": "nova", "format": "pcm16"})
    );
    assert_eq!(body_json["stream"], true);
    let messages = body_json["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
    assert!(messages[0]["content"].as_str().unwrap().contains("test text"));
}

// ---- OpenRouter: empty text ----

#[tokio::test]
async fn openrouter_empty_text_returns_invalid_config_no_request() {
    let server = LoopbackServer::start(vec![]).await;
    let client = build_openrouter_client(&server, Some("sk-empty-test"));
    let opts = SynthesizeOptions::default();

    let result = client
        .synthesize("", "alloy", &opts)
        .await;
    let err = match result {
        Ok(_) => panic!("empty text must fail"),
        Err(e) => e
    };
    assert!(matches!(&err, SpeechError::InvalidConfig(m) if m.contains("empty")));

    let result = client
        .synthesize("   ", "alloy", &opts)
        .await;
    let err = match result {
        Ok(_) => panic!("whitespace-only text must fail"),
        Err(e) => e
    };
    assert!(matches!(&err, SpeechError::InvalidConfig(m) if m.contains("empty")));

    assert_eq!(server.requests().len(), 0);
}

// ---- OpenRouter: HTTP error mapping ----

#[tokio::test]
async fn openrouter_http_401_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 401,
        content_type: "application/json".into(),
        body: br#"{"error":{"message":"Invalid API key"}}"#.to_vec(),
    }])
    .await;

    let client = build_openrouter_client(&server, Some("sk-invalid"));
    let opts = SynthesizeOptions::default();
    let result = client
        .synthesize("hello", "alloy", &opts)
        .await;
    let err = match result {
        Ok(_) => panic!("401 must fail"),
        Err(e) => e
    };
    assert!(matches!(err, SpeechError::Provider(_)));
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn openrouter_http_429_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 429,
        content_type: "application/json".into(),
        body: br#"{"error":{"message":"Rate limit exceeded"}}"#.to_vec(),
    }])
    .await;

    let client = build_openrouter_client(&server, Some("sk-ratelimit"));
    let opts = SynthesizeOptions::default();
    let result = client
        .synthesize("hello", "alloy", &opts)
        .await;
    let err = match result {
        Ok(_) => panic!("429 must fail"),
        Err(e) => e
    };
    assert!(matches!(err, SpeechError::Provider(_)));
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn openrouter_http_500_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 500,
        content_type: "application/json".into(),
        body: br#"{"error":{"message":"Internal server error"}}"#.to_vec(),
    }])
    .await;

    let client = build_openrouter_client(&server, Some("sk-server-error"));
    let opts = SynthesizeOptions::default();
    let result = client
        .synthesize("hello", "alloy", &opts)
        .await;
    let err = match result {
        Ok(_) => panic!("500 must fail"),
        Err(e) => e
    };
    assert!(matches!(err, SpeechError::Provider(_)));
    assert_eq!(server.requests().len(), 1);
}

// ---- OpenRouter: empty body ----

#[tokio::test]
async fn openrouter_empty_200_body_yields_no_audio_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "text/event-stream".into(),
        body: Vec::new(),
    }])
    .await;

    let client = build_openrouter_client(&server, Some("sk-empty-body"));
    let opts = SynthesizeOptions::default();
    let result = client
        .synthesize("hello", "alloy", &opts)
        .await;
    let err = match result {
        Ok(_) => panic!("empty body must fail"),
        Err(e) => e
    };
    assert!(matches!(err, SpeechError::Provider(_)));
    assert_eq!(server.requests().len(), 1);
}

// ---- OpenRouter: sequential requests ----

#[tokio::test]
async fn openrouter_sequential_requests_receive_fifo_bodies() {
    let body1 = "data: {\"choices\":[{\"delta\":{\"audio\":{\"data\":\"AAAA\"}}}]}\n\ndata: [DONE]\n\n";
    let body2 = "data: {\"choices\":[{\"delta\":{\"audio\":{\"data\":\"BBBB\"}}}]}\n\ndata: [DONE]\n\n";
    let server = LoopbackServer::start(vec![
        Script::Reply {
            status: 200,
            content_type: "text/event-stream".into(),
            body: body1.as_bytes().to_vec(),
        },
        Script::Reply {
            status: 200,
            content_type: "text/event-stream".into(),
            body: body2.as_bytes().to_vec(),
        },
    ])
    .await;

    let client = build_openrouter_client(&server, Some("sk-sequential"));
    let opts = SynthesizeOptions::default();

    let audio1 = collect(
        client
            .synthesize("first", "alloy", &opts)
            .await
            .expect("first synthesize must succeed"),
    )
    .await;
    let audio2 = collect(
        client
            .synthesize("second", "nova", &opts)
            .await
            .expect("second synthesize must succeed"),
    )
    .await;

    assert!(!audio1.is_empty());
    assert!(!audio2.is_empty());

    let reqs = server.requests();
    assert_eq!(reqs.len(), 2);
    let body1_json = json_body(&reqs[0]);
    let body2_json = json_body(&reqs[1]);
    assert!(body1_json["messages"][0]["content"].as_str().unwrap().contains("first"));
    assert!(body2_json["messages"][0]["content"].as_str().unwrap().contains("second"));
    assert_eq!(body1_json["audio"]["voice"], "alloy");
    assert_eq!(body2_json["audio"]["voice"], "nova");
}

// ---- Polly: empty text (no network needed) ----

#[tokio::test]
async fn polly_empty_text_returns_invalid_config_no_request() {
    let server = LoopbackServer::start(vec![]).await;
    let client = build_polly_client(&server, Some("AKIAEXAMPLE"), Some("secret-key"));
    let opts = SynthesizeOptions::default();

    let result = client
        .synthesize("", "Ivy", &opts)
        .await;
    let err = match result {
        Ok(_) => panic!("empty text must fail"),
        Err(e) => e
    };
    assert!(matches!(&err, SpeechError::InvalidConfig(m) if m.contains("empty")));

    let result = client
        .synthesize("   ", "Ivy", &opts)
        .await;
    let err = match result {
        Ok(_) => panic!("whitespace-only text must fail"),
        Err(e) => e
    };
    assert!(matches!(&err, SpeechError::InvalidConfig(m) if m.contains("empty")));

    assert_eq!(server.requests().len(), 0);
}

// ---- Polly: missing secret access key (fails at build time) ----

#[test]
fn polly_missing_secret_key_fails_at_build_time() {
    let result = build_tts_client(TtsProviderConfig {
        id: "aws-polly-tts".into(),
        kind: Some(TtsProviderKind::Polly),
        api_key: Some("AKIAnoSecret".into()),
        base_url: None,
        model: None,
        voice: None,
        extra: serde_json::Map::new(),
    });
    match result {
        Err(SpeechError::InvalidConfig(msg)) => {
            assert!(msg.contains("secret_access_key"));
        }
        _ => panic!("expected InvalidConfig error for missing secret_access_key"),
    }
}

