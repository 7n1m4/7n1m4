// SPDX-License-Identifier: MIT

//! Loopback HTTP mock-server integration tests for `OpenAiCompatibleClient`.
//!
//! Spins a real tokio TCP/HTTP server on `127.0.0.1:0` and drives
//! `anima_llm`'s OpenAI-compatible client end to end over real HTTP.
//! No mockito, no external network.

use anima_llm::{
    build_client, ChatMessage, ChatRequest, LlmError, ModelInfo, ProviderConfig, ProviderRegistry,
    Role,
};
use futures_util::StreamExt as _;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Debug)]
struct RequestInfo {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

#[derive(Clone, Debug)]
struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// A real loopback HTTP/1.1 server bound to an ephemeral port.
struct TestServer {
    addr: String,
    requests: Arc<Mutex<Vec<RequestInfo>>>,
}

impl TestServer {
    /// Spawn an accept loop that handles each connection with `handler`.
    async fn spawn<F>(handler: F) -> Self
    where
        F: Fn(&RequestInfo) -> Response + Send + Sync + 'static,
    {
        let requests: Arc<Mutex<Vec<RequestInfo>>> = Arc::new(Mutex::new(Vec::new()));
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let addr = format!(
            "http://127.0.0.1:{}",
            listener.local_addr().expect("local addr").port()
        );
        let handler = Arc::new(handler);
        let reqs = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let handler = handler.clone();
                let reqs = reqs.clone();
                tokio::spawn(async move {
                    if let Ok(req) = read_request(&mut stream).await {
                        reqs.lock().unwrap().push(req.clone());
                        let resp = handler(&req);
                        let _ = write_response(&mut stream, &resp).await;
                    }
                });
            }
        });
        Self { addr, requests }
    }

    fn requests(&self) -> Vec<RequestInfo> {
        self.requests.lock().unwrap().clone()
    }
}

/// Read one HTTP/1.1 request (headers + optional body) from a TCP stream.
async fn read_request(stream: &mut TcpStream) -> std::io::Result<RequestInfo> {
    let mut buf = Vec::new();
    let mut temp = [0u8; 1024];
    loop {
        let n = stream.read(&mut temp).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&temp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let header_end = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "missing header terminator")
        })?;
    let header_str = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_lowercase(), value.trim().to_string());
        }
    }
    let mut body = Vec::new();
    let body_start = header_end + 4;
    if body_start < buf.len() {
        body.extend_from_slice(&buf[body_start..]);
    }
    if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        while body.len() < len {
            let n = stream.read(&mut temp).await?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&temp[..n]);
        }
        body.truncate(len);
    }
    Ok(RequestInfo {
        method,
        path,
        headers,
        body,
    })
}

/// Write one HTTP/1.1 response and close.
async fn write_response(stream: &mut TcpStream, resp: &Response) -> std::io::Result<()> {
    let status_text = match resp.status {
        200 => "OK",
        401 => "Unauthorized",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Unknown",
    };
    let mut s = format!("HTTP/1.1 {} {}\r\n", resp.status, status_text);
    for (name, value) in &resp.headers {
        s.push_str(&format!("{}: {}\r\n", name, value));
    }
    s.push_str(&format!("Content-Length: {}\r\n", resp.body.len()));
    s.push_str("Connection: close\r\n");
    s.push_str("\r\n");
    stream.write_all(s.as_bytes()).await?;
    stream.write_all(&resp.body).await?;
    Ok(())
}

fn test_config(base_url: &str) -> ProviderConfig {
    ProviderConfig {
        api_key: Some("sk-test".into()),
        base_url: Some(base_url.into()),
        model: Some("test-model".into()),
        extra_json: serde_json::Map::new(),
    }
}

fn simple_request() -> ChatRequest {
    ChatRequest::new("test-model", vec![ChatMessage::text(Role::User, "Say hi")])
}

/// Collect all streamed chunks into deltas, reasoning, finish reasons, and tool calls.
async fn collect_stream(
    stream: &mut anima_llm::ChatStream,
) -> (
    Vec<String>,
    Vec<String>,
    Vec<String>,
    Vec<anima_llm::ToolCall>,
) {
    let mut deltas = Vec::new();
    let mut reasoning = Vec::new();
    let mut finishes = Vec::new();
    let mut tool_calls = Vec::new();
    while let Some(item) = stream.next().await {
        let chunk = item.expect("stream item must be Ok");
        if !chunk.delta.is_empty() {
            deltas.push(chunk.delta);
        }
        if let Some(r) = chunk.reasoning {
            reasoning.push(r);
        }
        if let Some(f) = chunk.finish_reason {
            finishes.push(f);
        }
        tool_calls.extend(chunk.tool_calls);
    }
    (deltas, reasoning, finishes, tool_calls)
}

#[tokio::test]
async fn streaming_text_deltas_and_done() {
    let delta1 = serde_json::json!({"role": "assistant", "content": "Hello"});
    let chunk1 = serde_json::json!({"id": "c1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": delta1, "finish_reason": null}]});
    let delta2 = serde_json::json!({"content": " world"});
    let chunk2 = serde_json::json!({"id": "c1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": delta2, "finish_reason": null}]});
    let delta3 = serde_json::json!({"content": "!"});
    let chunk3 = serde_json::json!({"id": "c1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": delta3, "finish_reason": "stop"}]});
    let body = format!(
        "data: {}\n\ndata: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        serde_json::to_string(&chunk1).unwrap(),
        serde_json::to_string(&chunk2).unwrap(),
        serde_json::to_string(&chunk3).unwrap()
    );

    let server = TestServer::spawn(move |_req| Response {
        status: 200,
        headers: vec![("content-type".to_string(), "text/event-stream".to_string())],
        body: body.as_bytes().to_vec(),
    })
    .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.addr))).unwrap();

    let mut stream = client.stream(simple_request()).await.unwrap();
    let (deltas, _, finishes, _) = collect_stream(&mut stream).await;

    assert_eq!(deltas, vec!["Hello", " world", "!"]);
    assert_eq!(finishes, vec!["stop"]);
}

#[tokio::test]
async fn tool_call_delta_streaming() {
    let chunk1 = serde_json::json!({
        "id": "c1",
        "object": "chat.completion.chunk",
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": "call_abc",
                    "function": {
                        "name": "get_weather",
                        "arguments": "{\"city\":\"Paris\"}"
                    }
                }]
            },
            "finish_reason": null
        }]
    });
    let chunk2 = serde_json::json!({
        "id": "c1",
        "object": "chat.completion.chunk",
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": "tool_calls"
        }]
    });
    let body = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        serde_json::to_string(&chunk1).unwrap(),
        serde_json::to_string(&chunk2).unwrap()
    );

    let server = TestServer::spawn(move |_req| Response {
        status: 200,
        headers: vec![("content-type".to_string(), "text/event-stream".to_string())],
        body: body.as_bytes().to_vec(),
    })
    .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.addr))).unwrap();

    let mut stream = client.stream(simple_request()).await.unwrap();
    let (_, _, finishes, tool_calls) = collect_stream(&mut stream).await;

    assert_eq!(finishes, vec!["tool_calls"]);
    assert_eq!(tool_calls.len(), 1);
    assert_eq!(tool_calls[0].id.as_deref(), Some("call_abc"));
    assert_eq!(tool_calls[0].name, "get_weather");
    assert_eq!(tool_calls[0].arguments, r#"{"city":"Paris"}"#);
}

#[tokio::test]
async fn request_headers_and_body_verification() {
    let server = TestServer::spawn(|req| {
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/v1/chat/completions");
        assert_eq!(
            req.headers.get("authorization"),
            Some(&"Bearer sk-test".to_string())
        );
        assert_eq!(
            req.headers.get("content-type"),
            Some(&"application/json".to_string())
        );
        assert_eq!(
            req.headers.get("accept"),
            Some(&"text/event-stream".to_string())
        );

        let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["model"], "test-model");
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"], "Say hi");

        let done = serde_json::json!({"id": "c1", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
        let body = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            serde_json::to_string(&done).unwrap()
        );
        Response {
            status: 200,
            headers: vec![("content-type".to_string(), "text/event-stream".to_string())],
            body: body.as_bytes().to_vec(),
        }
    }).await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.addr))).unwrap();

    let mut stream = client.stream(simple_request()).await.unwrap();
    let (deltas, _, finishes, _) = collect_stream(&mut stream).await;

    assert_eq!(deltas, Vec::<String>::new());
    assert_eq!(finishes, vec!["stop"]);

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/chat/completions");
}

#[tokio::test]
async fn http_401_maps_to_provider_error() {
    let server = TestServer::spawn(|_req| {
        let body = r#"{"error":{"message":"Invalid API key"}}"#;
        Response {
            status: 401,
            headers: vec![("content-type".to_string(), "application/json".to_string())],
            body: body.as_bytes().to_vec(),
        }
    })
    .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.addr))).unwrap();

    let err = match client.stream(simple_request()).await {
        Err(e) => e,
        Ok(_) => panic!("expected an error"),
    };
    assert!(
        matches!(&err, LlmError::Provider(msg) if msg.contains("401")),
        "got {err:?}"
    );
}

#[tokio::test]
async fn http_429_maps_to_provider_error() {
    let server = TestServer::spawn(|_req| {
        let body = r#"{"error":{"message":"Rate limit exceeded"}}"#;
        Response {
            status: 429,
            headers: vec![("content-type".to_string(), "application/json".to_string())],
            body: body.as_bytes().to_vec(),
        }
    })
    .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.addr))).unwrap();

    let err = match client.stream(simple_request()).await {
        Err(e) => e,
        Ok(_) => panic!("expected an error"),
    };
    assert!(
        matches!(&err, LlmError::Provider(msg) if msg.contains("429")),
        "got {err:?}"
    );
}

#[tokio::test]
async fn http_500_maps_to_provider_error() {
    let server = TestServer::spawn(|_req| {
        let body = r#"{"error":{"message":"Internal server error"}}"#;
        Response {
            status: 500,
            headers: vec![("content-type".to_string(), "application/json".to_string())],
            body: body.as_bytes().to_vec(),
        }
    })
    .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.addr))).unwrap();

    let err = match client.stream(simple_request()).await {
        Err(e) => e,
        Ok(_) => panic!("expected an error"),
    };
    assert!(
        matches!(&err, LlmError::Provider(msg) if msg.contains("500")),
        "got {err:?}"
    );
}

#[tokio::test]
async fn truncated_or_malformed_sse_is_decode_error() {
    let server = TestServer::spawn(|_req| {
        // First frame carries invalid JSON; the client must decode-error.
        let body = "data: {not valid json\n\ndata: [DONE]\n\n";
        Response {
            status: 200,
            headers: vec![("content-type".to_string(), "text/event-stream".to_string())],
            body: body.as_bytes().to_vec(),
        }
    })
    .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.addr))).unwrap();

    let mut stream = client.stream(simple_request()).await.unwrap();
    let err = stream.next().await.unwrap().unwrap_err();
    assert!(matches!(err, LlmError::Decode(_)), "got {err:?}");
}

#[tokio::test]
async fn models_endpoint_parses_data_array() {
    let server = TestServer::spawn(|req| {
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, "/v1/models");
        let body = r#"{"data":[{"id":"model-1","owned_by":"org-1"},{"id":"model-2"}]}"#;
        Response {
            status: 200,
            headers: vec![("content-type".to_string(), "application/json".to_string())],
            body: body.as_bytes().to_vec(),
        }
    })
    .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.addr))).unwrap();

    let models: Vec<ModelInfo> = client.models().await.unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "model-1");
    assert_eq!(models[0].owned_by.as_deref(), Some("org-1"));
    assert_eq!(models[1].id, "model-2");
    assert_eq!(models[1].owned_by, None);
}

#[tokio::test]
async fn reasoning_content_surfaced() {
    let chunk1 = serde_json::json!({
        "id": "c1",
        "object": "chat.completion.chunk",
        "choices": [{
            "index": 0,
            "delta": {"reasoning_content": "thinking"},
            "finish_reason": null
        }]
    });
    let chunk2 = serde_json::json!({
        "id": "c1",
        "object": "chat.completion.chunk",
        "choices": [{
            "index": 0,
            "delta": {"content": "answer"},
            "finish_reason": "stop"
        }]
    });
    let body = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        serde_json::to_string(&chunk1).unwrap(),
        serde_json::to_string(&chunk2).unwrap()
    );

    let server = TestServer::spawn(move |_req| Response {
        status: 200,
        headers: vec![("content-type".to_string(), "text/event-stream".to_string())],
        body: body.as_bytes().to_vec(),
    })
    .await;

    let reg = ProviderRegistry::new();
    let def = reg.get("openai-compatible").unwrap();
    let client = build_client(def, test_config(&format!("{}/v1", server.addr))).unwrap();

    let mut stream = client.stream(simple_request()).await.unwrap();
    let (deltas, reasoning, finishes, _) = collect_stream(&mut stream).await;

    assert_eq!(reasoning, vec!["thinking"]);
    assert_eq!(deltas, vec!["answer"]);
    assert_eq!(finishes, vec!["stop"]);
}
