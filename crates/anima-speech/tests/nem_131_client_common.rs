// SPDX-License-Identifier: MIT

//! Deterministic integration tests for the shared HTTP helpers in
//! `crates/anima-speech/src/client_common.rs`.
//!
//! `client_common` is a private module; its helpers (`url_join`, `http_client`,
//! `one_shot`, `byte_stream`, `error_body`, `truncate`) are only reachable
//! through public provider clients built by [`build_tts_client`]. These tests
//! exercise exactly that public surface: URL joining/header behavior, empty
//! text guards, and response-body truncation/validation against an inline
//! loopback HTTP mock server. No network, no clock, no randomness.

use anima_speech::{build_tts_client, SynthesizeOptions, TtsProviderConfig};
use bytes::Bytes;
use futures_util::stream::StreamExt as _;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

/// A captured HTTP/1.1 request.
#[derive(Clone, Debug)]
struct Captured {
    method: String,
    path: String,
    headers: HashMap<String, String>,
}

/// A scripted response for the next incoming request.
#[derive(Clone)]
enum Scripted {
    Response {
        status: u16,
        content_type: String,
        body: Vec<u8>,
    },
}

/// A minimal loopback HTTP/1.1 mock server for integration tests.
///
/// Accepts a single connection on a blocking thread, reads one request,
/// returns the next scripted response, then closes.
struct MockServer {
    port: u16,
    captured: Arc<Mutex<Option<Captured>>>,
}

impl MockServer {
    fn start(scripts: impl IntoIterator<Item = Scripted>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let port = listener.local_addr().expect("mock addr").port();
        let captured: Arc<Mutex<Option<Captured>>> = Arc::new(Mutex::new(None));
        let scripts: Arc<Mutex<Vec<Scripted>>> =
            Arc::new(Mutex::new(scripts.into_iter().collect()));
        let captured_clone = Arc::clone(&captured);
        let scripts_clone = Arc::clone(&scripts);
        thread::spawn(move || {
            let (mut stream, _peer) = listener.accept().expect("accept");
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).expect("read request");
            let raw = String::from_utf8_lossy(&buf[..n]);
            let (header_part, rest) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_ref(), ""));
            let mut lines = header_part.split("\r\n");
            let request_line = lines.next().unwrap_or("");
            let mut parts = request_line.split_whitespace();
            let _method = parts.next().unwrap_or("").to_string();
            let path = parts.next().unwrap_or("").to_string();
            let mut headers = HashMap::new();
            for line in lines {
                if line.is_empty() {
                    break;
                }
                if let Some((key, value)) = line.split_once(':') {
                    headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
                }
            }
            // Body may already be in the first read buffer; take only what's needed.
            let mut body = rest.as_bytes().to_vec();
            if let Some(len) = headers
                .get("content-length")
                .and_then(|v| v.parse::<usize>().ok())
            {
                if body.len() < len {
                    let mut remaining = len - body.len();
                    while remaining > 0 {
                        let take = remaining.min(buf.len());
                        let chunk = &mut buf[..take];
                        let m = stream.read(chunk).expect("read body");
                        if m == 0 {
                            break;
                        }
                        body.extend_from_slice(&chunk[..m]);
                        remaining -= m;
                    }
                } else {
                    body.truncate(len);
                }
            }
            *captured_clone.lock().expect("lock") = Some(Captured {
                method: _method,
                path,
                headers,
            });

            let script = scripts_clone.lock().expect("lock").remove(0);
            match script {
                Scripted::Response {
                    status,
                    content_type,
                    body,
                } => {
                    let head = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                }
            }
            drop(stream);
        });
        Self { port, captured }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}/{path}", self.port)
    }

    fn captured(&self) -> Option<Captured> {
        self.captured.lock().expect("lock").clone()
    }
}

fn openai_compatible_cfg(base_url: &str) -> TtsProviderConfig {
    TtsProviderConfig {
        id: "openai-compatible-audio-speech".to_string(),
        kind: Some(anima_speech::TtsProviderKind::OpenAiCompatible),
        api_key: None,
        base_url: Some(base_url.to_string()),
        model: None,
        voice: None,
        extra: Default::default(),
    }
}

// ---- url_join helpers (via OpenAI-compatible client) ----

#[tokio::test]
async fn url_join_ensures_trailing_slash_on_base() {
    // Base without trailing slash: `.../v1` + `audio/speech` -> `.../v1/audio/speech`.
    let server = MockServer::start([Scripted::Response {
        status: 200,
        content_type: "audio/mpeg".into(),
        body: b"ok".to_vec(),
    }]);
    let client = build_tts_client(openai_compatible_cfg(&server.url("v1"))).expect("build");
    let _stream = client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
        .expect("synthesize");
    let cap = server.captured().expect("request captured");
    assert_eq!(cap.method, "POST");
    assert_eq!(cap.path, "/v1/audio/speech");

    // Base with trailing slash: `.../v1/` + `audio/speech` -> `.../v1/audio/speech`.
    let server = MockServer::start([Scripted::Response {
        status: 200,
        content_type: "audio/mpeg".into(),
        body: b"ok".to_vec(),
    }]);
    let client = build_tts_client(openai_compatible_cfg(&server.url("v1/"))).expect("build");
    let _stream = client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
        .expect("synthesize");
    let cap = server.captured().expect("request captured");
    assert_eq!(cap.path, "/v1/audio/speech");
}

// ---- header helpers ----

#[tokio::test]
async fn headers_sent_on_request() {
    let server = MockServer::start([Scripted::Response {
        status: 200,
        content_type: "audio/mpeg".into(),
        body: b"ok".to_vec(),
    }]);
    let client = build_tts_client(openai_compatible_cfg(&server.url("v1"))).expect("build");
    let _stream = client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
        .expect("synthesize");
    let cap = server.captured().expect("request captured");
    assert_eq!(
        cap.headers.get("content-type"),
        Some(&"application/json".to_string())
    );

    // With an API key, `Authorization: Bearer <key>` is sent.
    let server = MockServer::start([Scripted::Response {
        status: 200,
        content_type: "audio/mpeg".into(),
        body: b"ok".to_vec(),
    }]);
    let mut cfg = openai_compatible_cfg(&server.url("v1"));
    cfg.api_key = Some("sk-test-123".to_string());
    let client = build_tts_client(cfg).expect("build");
    let _stream = client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
        .expect("synthesize");
    let cap = server.captured().expect("request captured");
    assert_eq!(
        cap.headers.get("authorization"),
        Some(&"Bearer sk-test-123".to_string())
    );
}

// ---- empty text guards ----

#[tokio::test]
async fn empty_text_guard_rejects_empty_and_whitespace() {
    for text in ["", "   \t\n  "] {
        let server = MockServer::start(Vec::<Scripted>::new());
        let client = build_tts_client(openai_compatible_cfg(&server.url("v1"))).expect("build");
        let err = match client
            .synthesize(text, "", &SynthesizeOptions::default())
            .await
        {
            Err(e) => e.to_string(),
            Ok(_) => panic!("expected an error for text {text:?}"),
        };
        assert!(err.contains("empty text"), "unexpected error: {err}");
        assert!(server.captured().is_none(), "no request should be sent");
    }
}

// ---- response body truncation/validation (error_body) ----

#[tokio::test]
async fn error_body_long_text_truncated_to_512_chars_plus_ellipsis() {
    let long = "x".repeat(700);
    let server = MockServer::start([Scripted::Response {
        status: 500,
        content_type: "text/plain; charset=utf-8".into(),
        body: long.into_bytes(),
    }]);
    let client = build_tts_client(openai_compatible_cfg(&server.url("err"))).expect("build");
    let msg = match client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
    {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected an error"),
    };
    let expected_tail = format!("{}…", "x".repeat(512));
    assert!(msg.contains(&expected_tail), "message: {msg}");
    assert!(msg.ends_with('…'), "message: {msg}");
}

#[tokio::test]
async fn error_body_exact_512_chars_is_not_truncated() {
    let exact = "y".repeat(512);
    let server = MockServer::start([Scripted::Response {
        status: 500,
        content_type: "text/plain; charset=utf-8".into(),
        body: exact.clone().into_bytes(),
    }]);
    let client = build_tts_client(openai_compatible_cfg(&server.url("err"))).expect("build");
    let msg = match client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
    {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected an error"),
    };
    assert!(
        msg.contains(&exact),
        "512-char body must not be truncated, message: {msg}"
    );
    assert!(
        !msg.ends_with('…'),
        "no ellipsis for exact fit, message: {msg}"
    );
}

// ---- byte_stream transport error mapping (truncated body on a 200) ----

#[tokio::test]
async fn byte_stream_truncated_body_surfaces_transport_error() {
    // Server promises Content-Length: 100 on a 200 but sends only 5 bytes and
    // closes -- consuming the byte stream must surface a transport error.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    thread::spawn(move || {
        if let Ok(mut stream) = listener.accept().map(|(s, _)| s) {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: 100\r\nConnection: close\r\n\r\nhello",
            );
            drop(stream);
        }
    });
    let url = format!("http://127.0.0.1:{}/audio", addr.port());
    let client = build_tts_client(openai_compatible_cfg(&url)).expect("build");
    let stream = client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
        .expect("200 response accepted");
    let chunks: Vec<Result<Bytes, _>> = stream.collect().await;
    let mut saw_transport = false;
    for chunk in chunks {
        if let Err(e) = chunk {
            assert!(
                e.to_string().contains("transport"),
                "expected transport error, got {e:?}"
            );
            saw_transport = true;
        }
    }
    assert!(
        saw_transport,
        "expected a transport error from truncated body"
    );
}
