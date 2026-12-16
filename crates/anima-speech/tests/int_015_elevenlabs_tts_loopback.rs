// SPDX-License-Identifier: MIT
//! Deterministic loopback HTTP mock-server integration tests for
//! `anima_speech`'s ElevenLabs TTS client (`client_elevenlabs`).
//!
//! Drives the real `ElevenLabsClient` (via `build_tts_client`) against a
//! local `127.0.0.1:0` TCP/HTTP mock server. Asserts the `xi-api-key`
//! header, voice_id path encoding, returned audio bytes, and HTTP 401/429/500
//! provider errors. `SpeechError` is not publicly re-exported, so errors are
//! asserted through their `Display` representation. No external network is used.
//!
//! The ElevenLabs client exposes only `synthesize` (no `list_voices`/catalog
//! endpoint on this client), so that rule is not applicable here.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use anima_speech::{build_tts_client, SynthesizeOptions, TtsProviderConfig, TtsProviderKind};
use bytes::Bytes;
use futures_util::StreamExt as _;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex as TokioMutex, oneshot};

// --- Minimal local-loopback mock HTTP server ---

#[derive(Clone)]
enum ScriptedResponse {
    Reply {
        status: u16,
        content_type: String,
        body: Vec<u8>,
    },
    /// Drop the TCP connection without sending an HTTP response.
    Drop,
}

#[derive(Clone, Debug)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl CapturedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(name)
            .map(String::as_str)
    }
}

struct MockHttpServer {
    addr: SocketAddr,
    requests: Arc<TokioMutex<Vec<CapturedRequest>>>,
    shutdown: Option<oneshot::Sender<()>>,
    _handle: tokio::task::JoinHandle<()>,
}

impl MockHttpServer {
    async fn start(response: ScriptedResponse) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server on 127.0.0.1:0");
        let addr = listener.local_addr().expect("mock server local_addr");
        let requests = Arc::new(TokioMutex::new(Vec::new()));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let req_store = Arc::clone(&requests);
        let resp = response.clone();
        let handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _peer)) => {
                                let req_store = Arc::clone(&req_store);
                                let resp = resp.clone();
                                tokio::spawn(async move {
                                    if let Some(req) = serve_one(stream, resp).await {
                                        req_store.lock().await.push(req);
                                    }
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        });

        Self {
            addr,
            requests,
            shutdown: Some(shutdown_tx),
            _handle: handle,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    async fn requests(&self) -> Vec<CapturedRequest> {
        self.requests.lock().await.clone()
    }
}

impl Drop for MockHttpServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        self._handle.abort();
    }
}

async fn serve_one(mut stream: TcpStream, response: ScriptedResponse) -> Option<CapturedRequest> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];

    // Read until end of headers.
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        match stream.read(&mut chunk).await {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head.split("\r\n");

    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    // Read body per Content-Length.
    let mut body = Vec::new();
    if let Some(len) = headers.get("content-length").and_then(|v| v.parse::<usize>().ok()) {
        let body_start = header_end + 4;
        if buf.len() > body_start {
            body.extend_from_slice(&buf[body_start..]);
            body.truncate(len);
        }
        while body.len() < len {
            match stream.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => {
                    body.extend_from_slice(&chunk[..n]);
                    body.truncate(len);
                }
                Err(_) => break,
            }
        }
    }

    let req = CapturedRequest {
        method,
        path,
        headers,
        body,
    };

    match response {
        ScriptedResponse::Reply {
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
            if !body.is_empty() {
                let _ = stream.write_all(&body).await;
            }
            let _ = stream.shutdown().await;
        }
        ScriptedResponse::Drop => {
            // Close without replying.
        }
    }

    Some(req)
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "OK",
    }
}

// --- Test helpers ---

fn elevenlabs_cfg(api_key: Option<&str>, base_url: Option<&str>) -> TtsProviderConfig {
    TtsProviderConfig {
        id: "elevenlabs".to_string(),
        kind: Some(TtsProviderKind::ElevenLabsNative),
        api_key: api_key.map(|s| s.to_string()),
        base_url: base_url.map(|s| s.to_string()),
        model: None,
        voice: None,
        extra: serde_json::Map::new(),
    }
}

async fn collect_stream<S, E>(mut stream: S) -> Vec<u8>
where
    S: futures_util::Stream<Item = Result<Bytes, E>> + Unpin,
    E: std::fmt::Debug,
{
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        out.extend_from_slice(&chunk.expect("audio chunk must not be an error"));
    }
    out
}

// --- Tests ---

#[test]
fn build_rejects_missing_api_key() {
    let result = build_tts_client(elevenlabs_cfg(None, None));
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("elevenlabs without api key must fail"),
    };
    let msg = err.to_string();
    assert!(msg.contains("invalid config"), "{msg}");
    assert!(msg.contains("API key"), "{msg}");
    assert!(msg.contains("elevenlabs"), "{msg}");
}

#[tokio::test]
async fn build_succeeds_with_api_key() {
    let client = build_tts_client(elevenlabs_cfg(Some("sk_test_key"), None))
        .expect("elevenlabs client must build");
    assert_eq!(client.id(), "elevenlabs");
}

#[tokio::test]
async fn synthesize_happy_path_verifies_wire_shape() {
    let server = MockHttpServer::start(ScriptedResponse::Reply {
        status: 200,
        content_type: "audio/mpeg".to_string(),
        body: b"\xff\xfbmp3".to_vec(),
    })
    .await;
    let client = build_tts_client(elevenlabs_cfg(
        Some("sk_test_key"),
        Some(&server.base_url()),
    ))
    .expect("client builds");

    let stream = client
        .synthesize("hello world", "voice-42", &SynthesizeOptions::default())
        .await
        .expect("synthesize must succeed");
    assert_eq!(collect_stream(stream).await, b"\xff\xfbmp3".to_vec());

    let reqs = server.requests().await;
    assert_eq!(reqs.len(), 1);
    let req = &reqs[0];
    assert_eq!(req.method, "POST");
    assert_eq!(req.path, "/text-to-speech/voice-42");
    assert_eq!(req.header("xi-api-key"), Some("sk_test_key"));
    assert_eq!(
        req.header("content-type"),
        Some("application/json")
    );
    assert_eq!(req.header("accept"), Some("audio/mpeg"));

    let body: Value = serde_json::from_slice(&req.body).expect("body is JSON");
    assert_eq!(body["text"], "hello world");
    assert_eq!(body["model_id"], "eleven_multilingual_v2");
    assert_eq!(body["voice_settings"]["stability"], 0.5);
    assert_eq!(body["voice_settings"]["similarity_boost"], 0.75);
    assert!(body["voice_settings"].get("style").is_none());
}

#[tokio::test]
async fn synthesize_strips_elevenlabs_model_prefix() {
    let server = MockHttpServer::start(ScriptedResponse::Reply {
        status: 200,
        content_type: "audio/mpeg".to_string(),
        body: vec![1],
    })
    .await;
    let client = build_tts_client(elevenlabs_cfg(
        Some("sk_test_key"),
        Some(&server.base_url()),
    ))
    .expect("client builds");

    let opts = SynthesizeOptions {
        model: Some("elevenlabs/eleven_turbo_v2".to_string()),
        ..SynthesizeOptions::default()
    };
    let _ = collect_stream(client.synthesize("hi", "v", &opts).await.expect("ok")).await;

    let body: Value =
        serde_json::from_slice(&server.requests().await[0].body).expect("body is JSON");
    assert_eq!(body["model_id"], "eleven_turbo_v2");
}

#[tokio::test]
async fn synthesize_voice_settings_from_options() {
    let server = MockHttpServer::start(ScriptedResponse::Reply {
        status: 200,
        content_type: "audio/mpeg".to_string(),
        body: vec![1],
    })
    .await;
    let client = build_tts_client(elevenlabs_cfg(
        Some("sk_test_key"),
        Some(&server.base_url()),
    ))
    .expect("client builds");

    let opts = SynthesizeOptions {
        stability: Some(0.2),
        similarity_boost: Some(0.3),
        style: Some(0.4),
        speaker_boost: Some(true),
        ..SynthesizeOptions::default()
    };
    let _ = collect_stream(client.synthesize("hi", "v", &opts).await.expect("ok")).await;

    let body: Value =
        serde_json::from_slice(&server.requests().await[0].body).expect("body is JSON");
    let vs = &body["voice_settings"];
    assert!((vs["stability"].as_f64().unwrap() - 0.2).abs() < 1e-6);
    assert!((vs["similarity_boost"].as_f64().unwrap() - 0.3).abs() < 1e-6);
    assert!((vs["style"].as_f64().unwrap() - 0.4).abs() < 1e-6);
    assert_eq!(vs["use_speaker_boost"], true);
}

#[tokio::test]
async fn synthesize_provider_error_401() {
    let server = MockHttpServer::start(ScriptedResponse::Reply {
        status: 401,
        content_type: "text/plain".to_string(),
        body: b"invalid api key".to_vec(),
    })
    .await;
    let client = build_tts_client(elevenlabs_cfg(
        Some("sk_test_key"),
        Some(&server.base_url()),
    ))
    .expect("client builds");

    let result = client
        .synthesize("hi", "v", &SynthesizeOptions::default())
        .await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("401 must be an error"),
    };
    let msg = err.to_string();
    assert!(msg.contains("provider error"), "{msg}");
    assert!(msg.contains("401"), "{msg}");
}

#[tokio::test]
async fn synthesize_provider_error_429() {
    let server = MockHttpServer::start(ScriptedResponse::Reply {
        status: 429,
        content_type: "text/plain".to_string(),
        body: b"rate limited".to_vec(),
    })
    .await;
    let client = build_tts_client(elevenlabs_cfg(
        Some("sk_test_key"),
        Some(&server.base_url()),
    ))
    .expect("client builds");

    let result = client
        .synthesize("hi", "v", &SynthesizeOptions::default())
        .await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("429 must be an error"),
    };
    let msg = err.to_string();
    assert!(msg.contains("provider error"), "{msg}");
    assert!(msg.contains("429"), "{msg}");
    assert!(msg.contains("rate limited"), "{msg}");
}

#[tokio::test]
async fn synthesize_provider_error_500() {
    let server = MockHttpServer::start(ScriptedResponse::Reply {
        status: 500,
        content_type: "text/plain".to_string(),
        body: b"boom server".to_vec(),
    })
    .await;
    let client = build_tts_client(elevenlabs_cfg(
        Some("sk_test_key"),
        Some(&server.base_url()),
    ))
    .expect("client builds");

    let result = client
        .synthesize("hi", "v", &SynthesizeOptions::default())
        .await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("500 must be an error"),
    };
    let msg = err.to_string();
    assert!(msg.contains("provider error"), "{msg}");
    assert!(msg.contains("500"), "{msg}");
}

#[tokio::test]
async fn synthesize_connection_drop_is_transport_error() {
    let server = MockHttpServer::start(ScriptedResponse::Drop).await;
    let client = build_tts_client(elevenlabs_cfg(
        Some("sk_test_key"),
        Some(&server.base_url()),
    ))
    .expect("client builds");

    let result = client
        .synthesize("hi", "v", &SynthesizeOptions::default())
        .await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("connection drop must be an error"),
    };
    let msg = err.to_string();
    assert!(msg.contains("transport"), "{msg}");
    assert_eq!(server.requests().await.len(), 1);
}

#[tokio::test]
async fn synthesize_voice_id_url_encoded() {
    let server = MockHttpServer::start(ScriptedResponse::Reply {
        status: 200,
        content_type: "audio/mpeg".to_string(),
        body: vec![1],
    })
    .await;
    let client = build_tts_client(elevenlabs_cfg(
        Some("sk_test_key"),
        Some(&server.base_url()),
    ))
    .expect("client builds");

    let _ = collect_stream(
        client.synthesize("hi", "a/b c?d", &SynthesizeOptions::default()).await.expect("ok"),
    )
    .await;

    let reqs = server.requests().await;
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].path,
        "/text-to-speech/a%2Fb%20c%3Fd",
        "voice id must be URL-encoded in path"
    );
}
