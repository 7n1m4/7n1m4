// SPDX-License-Identifier: MIT

//! Deterministic loopback HTTP integration tests for [`GoogleGeminiClient`].
//!
//! Every test binds a real `tokio` TCP listener on `127.0.0.1:0`, serves one
//! hand-written HTTP/1.1 response (SSE streaming deltas, `functionCall` tool
//! parts, error statuses, or the model list), and drives the Gemini client
//! through `reqwest` against it. Nothing leaves loopback.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anima_llm::{
    ChatChunk, ChatMessage, ChatProvider, ChatRequest, ChatStream, GoogleGeminiClient, LlmError,
    ProviderConfig, ProviderRegistry, Role,
};
use futures_util::StreamExt as _;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn cfg(base_url: &str, api_key: Option<&str>) -> ProviderConfig {
    ProviderConfig {
        api_key: api_key.map(str::to_owned),
        base_url: Some(base_url.to_owned()),
        model: None,
        extra_json: Default::default(),
    }
}

fn client(base_url: &str, api_key: Option<&str>) -> GoogleGeminiClient {
    let def = *ProviderRegistry::new()
        .get("google-generative-ai")
        .expect("gemini def registered");
    GoogleGeminiClient::new(def, cfg(base_url, api_key)).expect("valid gemini client")
}

fn simple_request() -> ChatRequest {
    ChatRequest::new(
        "test-model",
        vec![ChatMessage::text(Role::User, "Say hi")],
    )
}

fn sse_frame(payload: &str) -> String {
    format!("data: {payload}\n\n")
}

#[derive(Clone, Debug)]
struct RequestInfo {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

#[derive(Clone, Debug)]
struct ResponsePlan {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn content_length(headers: &str) -> usize {
    for line in headers.lines() {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                return value.trim().parse().unwrap_or(0);
            }
        }
    }
    0
}

fn parse_request(buf: &[u8]) -> RequestInfo {
    let text = String::from_utf8_lossy(buf);
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    for line in lines.by_ref() {
        if line.is_empty() {
            break;
        }
        if let Some(colon) = line.find(':') {
            headers.push((
                line[..colon].to_string(),
                line[colon + 1..].trim_start().to_string(),
            ));
        }
    }
    let pos = find_header_end(buf).unwrap_or(buf.len());
    let body = buf.get(pos + 4..).unwrap_or_default().to_vec();
    RequestInfo {
        method,
        path,
        headers,
        body,
    }
}

async fn read_full_request(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut content_len: Option<usize> = None;
    loop {
        let mut tmp = [0u8; 1024];
        let n = stream.read(&mut tmp).await.expect("read request bytes");
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if content_len.is_none() {
            if let Some(pos) = find_header_end(&buf) {
                let headers = String::from_utf8_lossy(&buf[..pos]);
                content_len = Some(content_length(&headers));
            }
            let Some(len) = content_len else {
                continue;
            };
            if buf.len() >= find_header_end(&buf).expect("header end known") + 4 + len {
                break;
            }
        } else {
            let pos = find_header_end(&buf).expect("headers already seen");
            let Some(len) = content_len else {
                continue;
            };
            if buf.len() >= pos + 4 + len {
                break;
            }
        }
        if buf.len() > 1 << 20 {
            break;
        }
    }
    buf
}

async fn serve_once(
    listener: TcpListener,
    plan: Arc<Mutex<ResponsePlan>>,
    captured: Arc<Mutex<Option<RequestInfo>>>,
) {
    let (mut stream, _) = listener.accept().await.expect("accept connection");
    let buf = read_full_request(&mut stream).await;
    {
        let mut guard = captured.lock().unwrap();
        *guard = Some(parse_request(&buf));
    }
    let plan = { let g = plan.lock().unwrap(); g.clone() };
    let mut out = String::new();
    out.push_str(&format!("HTTP/1.1 {} {}\r\n", plan.status, plan.reason));
    for (name, value) in &plan.headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str(&format!("Content-Length: {}\r\n", plan.body.len()));
    out.push_str("\r\n");
    stream.write_all(out.as_bytes()).await.expect("write response headers");
    stream.write_all(&plan.body).await.expect("write response body");
    let _ = stream.shutdown().await;
}

fn header_value<'a>(headers: &'a [(String, String)], name: &'a str) -> Option<&'a String> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

async fn spawn_server(plan: ResponsePlan) -> (SocketAddr, Arc<Mutex<Option<RequestInfo>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind loopback");
    let addr = listener.local_addr().expect("local address");
    let plan = Arc::new(Mutex::new(plan));
    let captured: Arc<Mutex<Option<RequestInfo>>> = Arc::new(Mutex::new(None));
    let plan_clone = plan.clone();
    let captured_clone = captured.clone();
    tokio::spawn(async move {
        serve_once(listener, plan_clone, captured_clone).await;
    });
    (addr, captured)
}

async fn collect_all(stream: &mut ChatStream) -> Vec<Result<ChatChunk, LlmError>> {
    let mut out = Vec::new();
    while let Some(item) = stream.next().await {
        out.push(item);
    }
    out
}

#[tokio::test]
async fn stream_emits_text_deltas_and_finish_reason() {
    let mut body = String::new();
    body.push_str(&sse_frame(
        &json!({"candidates":[{"content":{"parts":[{"text":"Hel"}]}}]}).to_string(),
    ));
    body.push_str(&sse_frame(
        &json!({"candidates":[{"content":{"parts":[{"text":"lo"}]}}]}).to_string(),
    ));
    body.push_str(&sse_frame(
        &json!({"candidates":[{"content":{"parts":[{"text":"!"}]},"finishReason":"STOP"}]}).to_string(),
    ));
    let plan = ResponsePlan {
        status: 200,
        reason: "OK".into(),
        headers: vec![("content-type".into(), "text/event-stream".into())],
        body: body.into_bytes(),
    };
    let (addr, _captured) = spawn_server(plan).await;
    let base = format!("http://{addr}");
    let c = client(&base, Some("test-key"));
    let mut stream = c.stream(simple_request()).await.expect("stream opens");
    let chunks = collect_all(&mut stream).await;
    let mut deltas = Vec::new();
    let mut finishes = Vec::new();
    for item in chunks {
        let chunk = item.expect("stream item must be Ok");
        deltas.push(chunk.delta);
        if let Some(reason) = chunk.finish_reason {
            finishes.push(reason);
        }
    }
    assert_eq!(deltas, vec!["Hel", "lo", "!"]);
    assert_eq!(finishes, vec!["STOP"]);
}

#[tokio::test]
async fn stream_function_call_parts_surface() {
    let mut body = String::new();
    body.push_str(&sse_frame(
        &json!({"candidates":[{"content":{"parts":[{"functionCall":{"name":"get_weather","args":{"city":"Paris"}}}]}}]}).to_string(),
    ));
    body.push_str(&sse_frame(
        &json!({"candidates":[{"content":{"parts":[{"functionCall":{"name":"get_weather","args":{"city":"London"}}}]},"finishReason":"STOP"}]}).to_string(),
    ));
    let plan = ResponsePlan {
        status: 200,
        reason: "OK".into(),
        headers: vec![("content-type".into(), "text/event-stream".into())],
        body: body.into_bytes(),
    };
    let (addr, _captured) = spawn_server(plan).await;
    let base = format!("http://{addr}");
    let c = client(&base, Some("test-key"));
    let mut stream = c.stream(simple_request()).await.expect("stream opens");
    let chunks = collect_all(&mut stream).await;
    let mut calls = Vec::new();
    let mut finishes = Vec::new();
    for item in chunks {
        let chunk = item.expect("stream item must be Ok");
        for call in chunk.tool_calls {
            calls.push((call.name, call.arguments));
        }
        if let Some(reason) = chunk.finish_reason {
            finishes.push(reason);
        }
    }
    assert_eq!(
        calls,
        vec![
            ("get_weather".to_string(), r#"{"city":"Paris"}"#.to_string()),
            ("get_weather".to_string(), r#"{"city":"London"}"#.to_string()),
        ]
    );
    assert_eq!(finishes, vec!["STOP"]);
}

#[tokio::test]
async fn request_path_and_headers_are_verified() {
    let mut body = String::new();
    body.push_str(&sse_frame(
        &json!({"candidates":[{"content":{"parts":[{"text":"hi"}]},"finishReason":"STOP"}]}).to_string(),
    ));
    let plan = ResponsePlan {
        status: 200,
        reason: "OK".into(),
        headers: vec![("content-type".into(), "text/event-stream".into())],
        body: body.into_bytes(),
    };
    let (addr, captured) = spawn_server(plan).await;
    let base = format!("http://{addr}");
    let c = client(&base, Some("test-key"));
    let mut stream = c.stream(simple_request()).await.expect("stream opens");
    let _chunks = collect_all(&mut stream).await;
    let cap = captured.lock().unwrap().take().expect("request captured");
    assert_eq!(cap.method, "POST");
    assert_eq!(
        cap.path,
        "/models/test-model:streamGenerateContent?alt=sse"
    );
    assert_eq!(
        header_value(&cap.headers, "x-goog-api-key"),
        Some(&"test-key".to_string())
    );
    assert_eq!(
        header_value(&cap.headers, "content-type"),
        Some(&"application/json".to_string())
    );
    assert_eq!(
        header_value(&cap.headers, "accept"),
        Some(&"text/event-stream".to_string())
    );
    let body_json: serde_json::Value =
        serde_json::from_slice(&cap.body).expect("request body is JSON");
    assert!(
        body_json
            .get("contents")
            .expect("contents key present")
            .is_array()
    );
}

#[tokio::test]
async fn http_400_maps_to_provider_error() {
    let plan = ResponsePlan {
        status: 400,
        reason: "Bad Request".into(),
        headers: vec![("content-type".into(), "application/json".into())],
        body: r#"{"error":{"message":"bad request"}}"#.as_bytes().to_vec(),
    };
    let (addr, _) = spawn_server(plan).await;
    let base = format!("http://{addr}");
    let c = client(&base, Some("test-key"));
    let err = match c.stream(simple_request()).await {
        Err(e) => e,
        Ok(_) => panic!("expected error, got stream"),
    };
    assert!(
        matches!(&err, LlmError::Provider(msg) if msg.contains("HTTP 400")),
        "{err:?}"
    );
}

#[tokio::test]
async fn http_403_maps_to_provider_error() {
    let plan = ResponsePlan {
        status: 403,
        reason: "Forbidden".into(),
        headers: vec![("content-type".into(), "application/json".into())],
        body: r#"{"error":{"message":"API key invalid"}}"#.as_bytes().to_vec(),
    };
    let (addr, _) = spawn_server(plan).await;
    let base = format!("http://{addr}");
    let c = client(&base, Some("test-key"));
    let err = match c.stream(simple_request()).await {
        Err(e) => e,
        Ok(_) => panic!("expected error, got stream"),
    };
    assert!(
        matches!(&err, LlmError::Provider(msg) if msg.contains("HTTP 403")),
        "{err:?}"
    );
}

#[tokio::test]
async fn http_429_maps_to_provider_error() {
    let plan = ResponsePlan {
        status: 429,
        reason: "Too Many Requests".into(),
        headers: vec![("content-type".into(), "application/json".into())],
        body: r#"{"error":{"message":"quota exceeded"}}"#.as_bytes().to_vec(),
    };
    let (addr, _) = spawn_server(plan).await;
    let base = format!("http://{addr}");
    let c = client(&base, Some("test-key"));
    let err = match c.stream(simple_request()).await {
        Err(e) => e,
        Ok(_) => panic!("expected error, got stream"),
    };
    assert!(
        matches!(&err, LlmError::Provider(msg) if msg.contains("HTTP 429")),
        "{err:?}"
    );
}

#[tokio::test]
async fn http_500_maps_to_provider_error() {
    let plan = ResponsePlan {
        status: 500,
        reason: "Internal Server Error".into(),
        headers: vec![("content-type".into(), "application/json".into())],
        body: r#"{"error":{"message":"internal"}}"#.as_bytes().to_vec(),
    };
    let (addr, _) = spawn_server(plan).await;
    let base = format!("http://{addr}");
    let c = client(&base, Some("test-key"));
    let err = match c.stream(simple_request()).await {
        Err(e) => e,
        Ok(_) => panic!("expected error, got stream"),
    };
    assert!(
        matches!(&err, LlmError::Provider(msg) if msg.contains("HTTP 500")),
        "{err:?}"
    );
}

#[tokio::test]
async fn malformed_chunk_is_skipped_and_stream_recovers() {
    // An unrecognized (but well-formed) JSON frame is skipped; the stream
    // recovers and continues delivering the following valid candidate delta.
    let mut body = String::new();
    body.push_str(&sse_frame(
        &json!({"candidates":[{"content":{"parts":[{"text":"hi"}]}}]}).to_string(),
    ));
    body.push_str(&sse_frame(
        &json!({"event":"unknown","shape":"not-a-candidate"}).to_string(),
    ));
    body.push_str(&sse_frame(
        &json!({"candidates":[{"content":{"parts":[{"text":" there"}]},"finishReason":"STOP"}]}).to_string(),
    ));
    let plan = ResponsePlan {
        status: 200,
        reason: "OK".into(),
        headers: vec![("content-type".into(), "text/event-stream".into())],
        body: body.into_bytes(),
    };
    let (addr, _captured) = spawn_server(plan).await;
    let base = format!("http://{addr}");
    let c = client(&base, Some("test-key"));
    let mut stream = c.stream(simple_request()).await.expect("stream opens");
    let chunks = collect_all(&mut stream).await;
    let mut deltas = Vec::new();
    let mut finishes = Vec::new();
    for item in chunks {
        let chunk = item.expect("stream item must be Ok");
        deltas.push(chunk.delta);
        if let Some(reason) = chunk.finish_reason {
            finishes.push(reason);
        }
    }
    assert_eq!(deltas, vec!["hi", " there"]);
    assert_eq!(finishes, vec!["STOP"]);
}

#[tokio::test]
async fn invalid_json_payload_yields_decode_error() {
    let body = sse_frame("{not valid json");
    let plan = ResponsePlan {
        status: 200,
        reason: "OK".into(),
        headers: vec![("content-type".into(), "text/event-stream".into())],
        body: body.into_bytes(),
    };
    let (addr, _) = spawn_server(plan).await;
    let base = format!("http://{addr}");
    let c = client(&base, Some("test-key"));
    let mut stream = c.stream(simple_request()).await.expect("stream opens");
    let chunks = collect_all(&mut stream).await;
    assert_eq!(chunks.len(), 1);
    assert!(matches!(chunks[0], Err(LlmError::Decode(_))), "{chunks:?}");
}

#[tokio::test]
async fn models_endpoint_strips_models_prefix() {
    let body = serde_json::to_vec(&json!({
        "models": [
            {"name": "models/gemini-2.0-flash"},
            {"name": "gemini-1.5-pro"},
        ]
    }))
    .unwrap();
    let plan = ResponsePlan {
        status: 200,
        reason: "OK".into(),
        headers: vec![("content-type".into(), "application/json".into())],
        body,
    };
    let (addr, captured) = spawn_server(plan).await;
    let base = format!("http://{addr}");
    let c = client(&base, Some("test-key"));
    let models = c.models().await.expect("models lists");
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["gemini-2.0-flash", "gemini-1.5-pro"]);
    let cap = captured.lock().unwrap().take().expect("request captured");
    assert_eq!(cap.method, "GET");
    assert_eq!(cap.path, "/models");
    assert_eq!(
        header_value(&cap.headers, "x-goog-api-key"),
        Some(&"test-key".to_string())
    );
}
