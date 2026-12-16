// SPDX-License-Identifier: MIT

//! Zero-dependency local HTTP mock server for unit-testing TTS HTTP clients.
//!
//! Binds a `tokio::net::TcpListener` on `127.0.0.1:0`, captures incoming HTTP/1.1
//! requests (`method`, `path`, lowercased `headers`, raw `body`), and serves
//! scripted responses (JSON, binary audio, SSE, 4xx/5xx, empty body, malformed
//! JSON, or abrupt connection drops). Shuts down cleanly on [`Drop`].

#![allow(dead_code)]

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// A single HTTP/1.1 request captured by [`MockHttpServer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CapturedRequest {
    /// HTTP method (e.g. `"GET"`, `"POST"`).
    pub(crate) method: String,
    /// Raw request target including any query string (e.g. `"/audio/speech?foo=1"`).
    pub(crate) path: String,
    /// Request headers with ASCII-lowercased keys.
    pub(crate) headers: BTreeMap<String, String>,
    /// Raw request body bytes.
    pub(crate) body: Vec<u8>,
}

impl CapturedRequest {
    /// Look up a header value case-insensitively.
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// Decode the captured body as lossy UTF-8.
    pub(crate) fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Parse the captured body as JSON, panicking with context on malformed input.
    pub(crate) fn body_json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|err| {
            panic!(
                "captured request body is not valid JSON ({err}): {:?}",
                self.body_text()
            )
        })
    }
}

/// Scripted server reaction for the next incoming request.
#[derive(Debug, Clone)]
pub(crate) enum MockResponse {
    /// Send a complete HTTP/1.1 response and close the connection cleanly.
    Response {
        /// HTTP status code (e.g. `200`, `401`, `500`).
        status: u16,
        /// `Content-Type` header value.
        content_type: String,
        /// Extra response headers appended after the standard headers.
        headers: Vec<(String, String)>,
        /// Raw response body bytes.
        body: Vec<u8>,
    },
    /// Record the incoming request, then drop the TCP stream without replying.
    DropConnection,
}

impl MockResponse {
    /// Build a response from `(status, content_type, body_bytes)`.
    pub(crate) fn new(
        status: u16,
        content_type: impl Into<String>,
        body: impl Into<Vec<u8>>,
    ) -> Self {
        Self::Response {
            status,
            content_type: content_type.into(),
            headers: Vec::new(),
            body: body.into(),
        }
    }

    /// Build a JSON response (`application/json`).
    pub(crate) fn json(status: u16, body: impl Into<String>) -> Self {
        Self::new(status, "application/json", body.into().into_bytes())
    }

    /// Build a binary response (e.g. WAV, PCM, MP3).
    pub(crate) fn bytes(
        status: u16,
        content_type: impl Into<String>,
        body: impl Into<Vec<u8>>,
    ) -> Self {
        Self::new(status, content_type, body)
    }

    /// Build a plain-text response (`text/plain; charset=utf-8`).
    pub(crate) fn text(status: u16, body: impl Into<String>) -> Self {
        Self::new(
            status,
            "text/plain; charset=utf-8",
            body.into().into_bytes(),
        )
    }

    /// Build a 200 OK Server-Sent Events response (`text/event-stream`).
    pub(crate) fn sse(body: impl Into<String>) -> Self {
        Self::new(200, "text/event-stream", body.into().into_bytes())
    }

    /// Build an empty-body response with the given status code.
    pub(crate) fn empty(status: u16) -> Self {
        Self::new(status, "application/octet-stream", Vec::new())
    }

    /// Drop the TCP connection without writing an HTTP response.
    pub(crate) fn drop_connection() -> Self {
        Self::DropConnection
    }

    /// Attach an additional response header (no-op for [`MockResponse::DropConnection`]).
    pub(crate) fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        if let Self::Response { headers, .. } = &mut self {
            headers.push((name.into(), value.into()));
        }
        self
    }
}

impl From<(u16, &str, Vec<u8>)> for MockResponse {
    fn from((status, content_type, body): (u16, &str, Vec<u8>)) -> Self {
        Self::new(status, content_type, body)
    }
}

impl From<(u16, &str, &[u8])> for MockResponse {
    fn from((status, content_type, body): (u16, &str, &[u8])) -> Self {
        Self::new(status, content_type, body.to_vec())
    }
}

impl From<(u16, &str, &str)> for MockResponse {
    fn from((status, content_type, body): (u16, &str, &str)) -> Self {
        Self::new(status, content_type, body.as_bytes().to_vec())
    }
}

/// Deterministic localhost HTTP/1.1 mock server backed by `tokio::net::TcpListener`.
pub(crate) struct MockHttpServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    responses: Arc<Mutex<VecDeque<MockResponse>>>,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl MockHttpServer {
    /// Bind `127.0.0.1:0` and serve `responses` in FIFO order.
    pub(crate) async fn start<I, R>(responses: I) -> Self
    where
        I: IntoIterator<Item = R>,
        R: Into<MockResponse>,
    {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind MockHttpServer to 127.0.0.1:0");
        let addr = listener
            .local_addr()
            .expect("read MockHttpServer local_addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let queue: VecDeque<MockResponse> = responses.into_iter().map(Into::into).collect();
        let responses = Arc::new(Mutex::new(queue));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let req_store = Arc::clone(&requests);
        let resp_queue = Arc::clone(&responses);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _peer)) = accepted else {
                            break;
                        };
                        let req_store = Arc::clone(&req_store);
                        let resp_queue = Arc::clone(&resp_queue);
                        tokio::spawn(async move {
                            handle_connection(stream, req_store, resp_queue).await;
                        });
                    }
                }
            }
        });

        Self {
            addr,
            requests,
            responses,
            shutdown: Some(shutdown_tx),
            task,
        }
    }

    /// Base URL without trailing slash, e.g. `"http://127.0.0.1:41234"`.
    pub(crate) fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    /// Join a relative or leading-slash path onto [`Self::base_url`].
    pub(crate) fn url(&self, path: &str) -> String {
        let suffix = path.strip_prefix('/').unwrap_or(path);
        format!("{}/{suffix}", self.base_url())
    }

    /// Snapshot all requests captured so far in arrival order.
    pub(crate) fn requests(&self) -> Vec<CapturedRequest> {
        self.requests
            .lock()
            .expect("MockHttpServer requests mutex poisoned")
            .clone()
    }

    /// Append another scripted response to the back of the queue.
    pub(crate) fn enqueue(&self, response: impl Into<MockResponse>) {
        self.responses
            .lock()
            .expect("MockHttpServer responses mutex poisoned")
            .push_back(response.into());
    }
}

impl Drop for MockHttpServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    responses: Arc<Mutex<VecDeque<MockResponse>>>,
) {
    let Ok(Some(req)) = read_http_request(&mut stream).await else {
        return;
    };

    // Record the request and pop the next response BEFORE writing/closing so
    // callers inspecting `server.requests()` right after awaiting their client
    // always observe the captured request deterministically.
    requests
        .lock()
        .expect("MockHttpServer requests mutex poisoned")
        .push(req);

    let next = responses
        .lock()
        .expect("MockHttpServer responses mutex poisoned")
        .pop_front()
        .unwrap_or_else(|| MockResponse::text(500, "MockHttpServer: response queue exhausted"));

    match next {
        MockResponse::DropConnection => {
            drop(stream);
        }
        MockResponse::Response {
            status,
            content_type,
            headers,
            body,
        } => {
            let mut head = format!(
                "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
                reason_phrase(status),
                body.len()
            );
            for (name, value) in headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("\r\n");

            if stream.write_all(head.as_bytes()).await.is_ok() && !body.is_empty() {
                let _ = stream.write_all(&body).await;
            }
            let _ = stream.shutdown().await;
        }
    }
}

async fn read_http_request(stream: &mut TcpStream) -> std::io::Result<Option<CapturedRequest>> {
    let mut buf = Vec::with_capacity(1024);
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

    let is_chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));

    let mut body = Vec::new();
    if is_chunked {
        let mut raw = buf[body_start..].to_vec();
        body = read_chunked_body(stream, &mut raw).await?;
    } else if let Some(len) = headers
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

async fn read_chunked_body(stream: &mut TcpStream, raw: &mut Vec<u8>) -> std::io::Result<Vec<u8>> {
    let mut decoded = Vec::new();
    let mut cursor = 0usize;
    let mut tmp = [0u8; 4096];

    loop {
        let line_end = loop {
            if let Some(rel) = find_crlf(&raw[cursor..]) {
                break cursor + rel;
            }
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Ok(decoded);
            }
            raw.extend_from_slice(&tmp[..n]);
        };

        let size_line = String::from_utf8_lossy(&raw[cursor..line_end]);
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(size_hex, 16).unwrap_or(0);
        cursor = line_end + 2;

        if chunk_len == 0 {
            return Ok(decoded);
        }

        let needed = cursor + chunk_len + 2;
        while raw.len() < needed {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&tmp[..n]);
        }

        let end = (cursor + chunk_len).min(raw.len());
        decoded.extend_from_slice(&raw[cursor..end]);
        cursor = (cursor + chunk_len + 2).min(raw.len());
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn captures_get_and_post_requests_with_scripted_responses() {
        let server = MockHttpServer::start([
            MockResponse::json(200, r#"{"ok":true}"#),
            MockResponse::bytes(201, "audio/wav", b"RIFF\x00\x00\x00\x00WAVE".to_vec())
                .with_header("X-Test-Trace", "abc123"),
            MockResponse::text(429, "rate limited"),
        ])
        .await;

        let client = reqwest::Client::new();

        let get_resp = client
            .get(server.url("/v1/voices?lang=en"))
            .header("X-Api-Key", "secret-key")
            .send()
            .await
            .expect("GET request succeeds");
        assert_eq!(get_resp.status().as_u16(), 200);
        assert_eq!(
            get_resp.headers().get("content-type").unwrap(),
            "application/json"
        );
        assert_eq!(get_resp.text().await.unwrap(), r#"{"ok":true}"#);

        let post_resp = client
            .post(server.url("/v1/audio/speech"))
            .bearer_auth("tok-1")
            .json(&serde_json::json!({"input": "hello", "voice": "alloy"}))
            .send()
            .await
            .expect("POST request succeeds");
        assert_eq!(post_resp.status().as_u16(), 201);
        assert_eq!(
            post_resp.headers().get("content-type").unwrap(),
            "audio/wav"
        );
        assert_eq!(post_resp.headers().get("x-test-trace").unwrap(), "abc123");
        assert_eq!(
            post_resp.bytes().await.unwrap().as_ref(),
            b"RIFF\x00\x00\x00\x00WAVE"
        );

        let err_resp = client
            .post(server.url("/v1/audio/speech"))
            .body("retry")
            .send()
            .await
            .expect("429 request succeeds");
        assert_eq!(err_resp.status().as_u16(), 429);
        assert_eq!(err_resp.text().await.unwrap(), "rate limited");

        let captured = server.requests();
        assert_eq!(captured.len(), 3);

        assert_eq!(captured[0].method, "GET");
        assert_eq!(captured[0].path, "/v1/voices?lang=en");
        assert_eq!(captured[0].header("X-Api-Key"), Some("secret-key"));
        assert!(captured[0].body.is_empty());

        assert_eq!(captured[1].method, "POST");
        assert_eq!(captured[1].path, "/v1/audio/speech");
        assert_eq!(captured[1].header("authorization"), Some("Bearer tok-1"));
        assert_eq!(
            captured[1].body_json(),
            serde_json::json!({"input": "hello", "voice": "alloy"})
        );

        assert_eq!(captured[2].method, "POST");
        assert_eq!(captured[2].body_text(), "retry");
    }

    #[tokio::test]
    async fn supports_connection_drop_and_shuts_down_on_drop() {
        let server = MockHttpServer::start([MockResponse::drop_connection()]).await;
        let base_url = server.base_url();
        let client = reqwest::Client::new();

        let err = client
            .post(format!("{base_url}/drop-me"))
            .body("ping")
            .send()
            .await
            .expect_err("connection drop must surface as a reqwest error");
        assert!(
            err.is_request() || err.is_body() || err.is_decode(),
            "unexpected reqwest error kind: {err}"
        );

        let captured = server.requests();
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0].path, "/drop-me");
        assert_eq!(captured[0].body_text(), "ping");

        drop(server);
        tokio::task::yield_now().await;

        let after_drop = client.get(format!("{base_url}/after-drop")).send().await;
        assert!(
            after_drop.is_err(),
            "server port must stop accepting connections once MockHttpServer is dropped"
        );
    }
}
