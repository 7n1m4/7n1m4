//! Integration tests driving `anima_llm`'s [`AnthropicClient`] against a real
//! local `127.0.0.1:0` tokio TCP/HTTP server.
//!
//! The server is hand-rolled (no mockito, no network): it binds an ephemeral
//! loopback port, reads the client's HTTP request, and writes a scripted
//! response. Every test is deterministic and never leaves loopback.

use anima_llm::{
    AnthropicClient, ChatMessage, ChatProvider, ChatRequest, LlmError, ModelInfo, ProviderConfig,
    ProviderRegistry, Role,
};
use futures_util::StreamExt as _;
use std::io::Write;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn anthropic_def() -> anima_llm::ProviderDef {
    *ProviderRegistry::new()
        .get("anthropic")
        .expect("anthropic def registered")
}

fn cfg(base_url: &str) -> ProviderConfig {
    ProviderConfig {
        api_key: Some("sk-ant-test".to_owned()),
        base_url: Some(base_url.to_owned()),
        model: None,
        extra_json: Default::default(),
    }
}

fn client(base_url: &str) -> AnthropicClient {
    AnthropicClient::new(anthropic_def(), cfg(base_url)).expect("client builds with key")
}

struct ReceivedRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl ReceivedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> std::io::Result<ReceivedRequest> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if find_header_end(&buf).is_some() {
            break;
        }
        if buf.len() > 65536 {
            return Err(std::io::Error::other("headers too large"));
        }
    }
    let end = find_header_end(&buf).unwrap_or(buf.len());
    let head = std::str::from_utf8(&buf[..end]).unwrap_or("");
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            let (k, v) = line.split_once(':')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect();
    // Consume the request body (if any) so the client's write completes cleanly
    // before we close the connection.
    if let Some(len) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
    {
        let body_start = end;
        let have = buf.len() - body_start;
        if have < len {
            let mut need = vec![0u8; len - have];
            stream.read_exact(&mut need).await.ok();
        }
    }

    Ok(ReceivedRequest {
        method,
        path,
        headers,
    })
}

fn http_response(status: &str, content_type: &str, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = writeln!(out, "HTTP/1.1 {status}");
    let _ = writeln!(out, "content-type: {content_type}");
    let _ = writeln!(out, "content-length: {}", body.len());
    let _ = writeln!(out, "connection: close");
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(body);
    out
}

async fn expect_stream_error<F>(base_url: &str, msg: &str, check: F)
where
    F: FnOnce(LlmError),
{
    let err = match client(base_url)
        .stream(ChatRequest::new(
            "claude-test",
            vec![ChatMessage::text(Role::User, "hi")],
        ))
        .await
    {
        Ok(_) => panic!("{msg} must not open a stream"),
        Err(e) => e,
    };
    check(err);
}

/// A mock that binds a loopback port and handles exactly one request.
struct Mock {
    port: u16,
    handle: tokio::task::JoinHandle<ReceivedRequest>,
}

impl Mock {
    async fn new<F>(respond: F) -> Self
    where
        F: FnOnce(&ReceivedRequest) -> Vec<u8> + Send + 'static,
    {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        let handle = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let req = read_request(&mut stream).await.expect("read request");
            let body = respond(&req);
            stream.write_all(&body).await.expect("write response");
            let _ = stream.shutdown().await;
            req
        });
        Self { port, handle }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    async fn into_request(self) -> ReceivedRequest {
        self.handle.await.expect("server task")
    }
}

async fn collect_stream(
    stream: &mut anima_llm::ChatStream,
) -> Vec<Result<anima_llm::ChatChunk, LlmError>> {
    let mut items = Vec::new();
    while let Some(item) = stream.next().await {
        items.push(item);
    }
    items
}

#[tokio::test]
async fn stream_emits_text_deltas_and_stop_reason() {
    let body = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[],\"model\":\"claude-test\",\"stop_reason\":null}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\" world\"}}\n\n\
event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"stop\"}}\n\n\
event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let mock = Mock::new(move |req| {
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/messages");
        http_response("200 OK", "text/event-stream", body.as_bytes())
    })
    .await;
    let mut stream = client(&mock.base_url())
        .stream(ChatRequest::new(
            "claude-test",
            vec![ChatMessage::text(Role::User, "Say hi")],
        ))
        .await
        .expect("stream opens");
    let items = collect_stream(&mut stream).await;
    let _req = mock.into_request().await;
    let deltas: Vec<String> = items
        .iter()
        .filter_map(|i| i.as_ref().ok())
        .filter(|c| !c.delta.is_empty())
        .map(|c| c.delta.clone())
        .collect();
    let finishes: Vec<String> = items
        .iter()
        .filter_map(|i| i.as_ref().ok())
        .filter_map(|c| c.finish_reason.clone())
        .collect();
    assert_eq!(deltas, vec!["Hello", " world"]);
    assert_eq!(finishes, vec!["stop"]);
}

#[tokio::test]
async fn stream_emits_tool_use_and_input_json_fragments() {
    let body = "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tu_1\",\"name\":\"get_weather\",\"input\":{}}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"city\\\":\\\"Oslo\\\"}\"}}\n\n\
event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n\n\
event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let mock = Mock::new(move |_| http_response("200 OK", "text/event-stream", body.as_bytes()))
        .await;
    let mut stream = client(&mock.base_url())
        .stream(ChatRequest::new(
            "claude-test",
            vec![ChatMessage::text(Role::User, "what is the weather")],
        ))
        .await
        .expect("stream opens");
    let items = collect_stream(&mut stream).await;
    let _req = mock.into_request().await;
    let calls: Vec<(Option<String>, String, String)> = items
        .iter()
        .filter_map(|i| i.as_ref().ok())
        .flat_map(|c| {
            c.tool_calls
                .iter()
                .map(|t| (t.id.clone(), t.name.clone(), t.arguments.clone()))
        })
        .collect();
    assert_eq!(
        calls,
        vec![
            (Some("tu_1".to_owned()), "get_weather".to_owned(), String::new()),
            (
                Some("tu_1".to_owned()),
                "get_weather".to_owned(),
                "{\"city\":\"Oslo\"}".to_owned()
            ),
        ]
    );
    let finishes: Vec<String> = items
        .iter()
        .filter_map(|i| i.as_ref().ok())
        .filter_map(|c| c.finish_reason.clone())
        .collect();
    assert_eq!(finishes, vec!["tool_use"]);
}

#[tokio::test]
async fn request_carries_required_anthropic_headers() {
    let mock = Mock::new(|req| {
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/messages");
        http_response("200 OK", "text/event-stream", b"")
    })
    .await;
    let mut stream = client(&mock.base_url())
        .stream(ChatRequest::new(
            "claude-test",
            vec![ChatMessage::text(Role::User, "hi")],
        ))
        .await
        .expect("stream opens");
    let _ = collect_stream(&mut stream).await;
    let req = mock.into_request().await;
    assert_eq!(req.header("x-api-key"), Some("sk-ant-test"));
    assert_eq!(req.header("anthropic-version"), Some("2023-06-01"));
    assert_eq!(req.header("accept"), Some("text/event-stream"));
    assert!(req
        .header("content-type")
        .is_some_and(|v| v.contains("application/json")));
}

#[tokio::test]
async fn http_401_maps_to_provider_error() {
    let mock = Mock::new(|_| {
        http_response(
            "401 Unauthorized",
            "application/json",
            br#"{"error":{"type":"authentication_error","message":"invalid api key"}}"#,
        )
    })
    .await;
    expect_stream_error(&mock.base_url(), "401", |err| {
        assert!(matches!(err, LlmError::Provider(msg) if msg.contains("HTTP 401")));
    }).await;
    let _req = mock.into_request().await;
}

#[tokio::test]
async fn http_429_maps_to_provider_error() {
    let mock = Mock::new(|_| {
        http_response("429 Too Many Requests", "application/json", br#"{"error":{"message":"rate limited"}}"#)
    })
    .await;
    expect_stream_error(&mock.base_url(), "429", |err| {
        assert!(matches!(err, LlmError::Provider(msg) if msg.contains("HTTP 429")));
    }).await;
    let _req = mock.into_request().await;
}

#[tokio::test]
async fn http_500_maps_to_provider_error() {
    let mock = Mock::new(|_| {
        http_response("500 Internal Server Error", "application/json", br#"{"error":{"message":"upstream failure"}}"#)
    })
    .await;
    expect_stream_error(&mock.base_url(), "500", |err| {
        assert!(matches!(err, LlmError::Provider(msg) if msg.contains("HTTP 500")));
    }).await;
    let _req = mock.into_request().await;
}

#[tokio::test]
async fn truncated_stream_yields_decode_error() {
    let body = "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"He\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"llo";
    let mock = Mock::new(|_| http_response("200 OK", "text/event-stream", body.as_bytes()))
        .await;
    let mut stream = client(&mock.base_url())
        .stream(ChatRequest::new(
            "claude-test",
            vec![ChatMessage::text(Role::User, "hi")],
        ))
        .await
        .expect("stream opens");
    let first = stream
        .next()
        .await
        .expect("first item")
        .expect("first item ok");
    assert_eq!(first.delta, "He");
    let second = stream.next().await.expect("second item");
    assert!(matches!(second, Err(LlmError::Decode(_))));
    assert!(stream.next().await.is_none());
    let _req = mock.into_request().await;
}

#[tokio::test]
async fn models_endpoint_parses_data_array() {
    let mock = Mock::new(|req| {
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, "/models");
        http_response(
            "200 OK",
            "application/json",
            br#"{"data":[{"id":"claude-3-haiku-20240307"},{"id":"claude-3-opus-20240229"}]}"#,
        )
    })
    .await;
    let models: Vec<ModelInfo> = client(&mock.base_url())
        .models()
        .await
        .expect("models lists");
    let _req = mock.into_request().await;
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["claude-3-haiku-20240307", "claude-3-opus-20240229"]
    );
}
