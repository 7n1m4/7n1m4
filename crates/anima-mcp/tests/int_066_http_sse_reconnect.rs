// SPDX-License-Identifier: MIT
//! End-to-end loopback tests of [`McpHttpClient`] against [`mockito`] servers.
//!
//! Covers HTTP client tool discovery, `tools/call`, custom/secret headers,
//! and HTTP/SSE error recovery. No real network is touched; every server
//! binds a local ephemeral port.

use anima_mcp::{McpError, McpHttpClient, McpToolContent};

const INITIALIZE_RESULT: &str = r#"{"protocolVersion":"2024-11-05","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"mock-http","version":"1.2.3"}}"#;

const TOOLS_LIST_RESULT: &str = r#"{"tools":[{"name":"echo","description":"Echoes text","inputSchema":{"type":"object","properties":{"text":{"type":"string"}}}}]}"#;

const TOOLS_CALL_RESULT: &str = r#"{"content":[{"type":"text","text":"echo:hi"}],"structuredContent":{"echo":"hi"},"isError":false}"#;

fn json_response(id: u64, result: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#)
}

fn sse_body(payloads: &[&str]) -> String {
    let mut out = String::new();
    for payload in payloads {
        out.push_str("data: ");
        out.push_str(payload);
        out.push_str("\n\n");
    }
    out
}

const SECRET_HEADER_NAME: &str = "x-api-key";
const SECRET_HEADER_VALUE: &str = "super-secret-value-99";
const CLIENT_HEADER_NAME: &str = "x-client-name";
const CLIENT_HEADER_VALUE: &str = "recon-test-client";

fn mount_notification_mock(
    server: &mut mockito::ServerGuard,
    session_matcher: Option<mockito::Matcher>,
) {
    let mut mock = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex(
            "\"method\":\"notifications/initialized\"".into(),
        ))
        .match_header(
            SECRET_HEADER_NAME,
            mockito::Matcher::Exact(SECRET_HEADER_VALUE.into()),
        )
        .match_header(
            CLIENT_HEADER_NAME,
            mockito::Matcher::Exact(CLIENT_HEADER_VALUE.into()),
        )
        .with_status(202)
        .with_body("")
        .expect(1);
    if let Some(matcher) = session_matcher {
        mock = mock.match_header("mcp-session-id", matcher);
    }
    mock.create();
}

fn mount_json_initialize(
    server: &mut mockito::ServerGuard,
    session_id: &str,
    status: usize,
    body: &str,
) {
    server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .match_header(
            "content-type",
            mockito::Matcher::Exact("application/json".into()),
        )
        .match_header(
            SECRET_HEADER_NAME,
            mockito::Matcher::Exact(SECRET_HEADER_VALUE.into()),
        )
        .match_header(
            CLIENT_HEADER_NAME,
            mockito::Matcher::Exact(CLIENT_HEADER_VALUE.into()),
        )
        .with_status(status)
        .with_header("content-type", "application/json")
        .with_header("mcp-session-id", session_id)
        .with_body(body)
        .expect(1)
        .create();
}

fn mount_json_tools_list(server: &mut mockito::ServerGuard, session_id: &str) {
    server
        .mock("POST", "/mcp")
        .match_header("mcp-session-id", mockito::Matcher::Exact(session_id.into()))
        .match_header(
            SECRET_HEADER_NAME,
            mockito::Matcher::Exact(SECRET_HEADER_VALUE.into()),
        )
        .match_header(
            CLIENT_HEADER_NAME,
            mockito::Matcher::Exact(CLIENT_HEADER_VALUE.into()),
        )
        .match_body(mockito::Matcher::Regex("\"method\":\"tools/list\"".into()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(json_response(2, TOOLS_LIST_RESULT))
        .expect(1)
        .create();
}

fn connect_with_headers(url: &str) -> McpHttpClient {
    McpHttpClient::connect_with_auth_and_headers(
        url,
        None,
        Some(&[
            (
                SECRET_HEADER_NAME.to_string(),
                SECRET_HEADER_VALUE.to_string(),
            ),
            (
                CLIENT_HEADER_NAME.to_string(),
                CLIENT_HEADER_VALUE.to_string(),
            ),
        ]),
    )
    .expect("connect builds client")
}

#[test]
fn http_custom_headers_sent_on_every_request() {
    // Custom (including secret) headers accompany initialize, the
    // notification, tools/list and tools/call; tool discovery and call_tool
    // both succeed over JSON transport.
    let mut server = mockito::Server::new();
    let initialize = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .match_header("content-type", "application/json")
        .match_header(SECRET_HEADER_NAME, SECRET_HEADER_VALUE)
        .match_header(CLIENT_HEADER_NAME, CLIENT_HEADER_VALUE)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_header("mcp-session-id", "custom-session-1")
        .with_body(json_response(1, INITIALIZE_RESULT))
        .expect(1)
        .create();
    let initialized = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex(
            "\"method\":\"notifications/initialized\"".into(),
        ))
        .match_header("mcp-session-id", "custom-session-1")
        .match_header(SECRET_HEADER_NAME, SECRET_HEADER_VALUE)
        .match_header(CLIENT_HEADER_NAME, CLIENT_HEADER_VALUE)
        .with_status(202)
        .with_body("")
        .expect(1)
        .create();
    let discovery = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"tools/list\"".into()))
        .match_header("mcp-session-id", "custom-session-1")
        .match_header(SECRET_HEADER_NAME, SECRET_HEADER_VALUE)
        .match_header(CLIENT_HEADER_NAME, CLIENT_HEADER_VALUE)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(json_response(2, TOOLS_LIST_RESULT))
        .expect(1)
        .create();
    let invocation = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"tools/call\"".into()))
        .match_header("mcp-session-id", "custom-session-1")
        .match_header(SECRET_HEADER_NAME, SECRET_HEADER_VALUE)
        .match_header(CLIENT_HEADER_NAME, CLIENT_HEADER_VALUE)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(json_response(3, TOOLS_CALL_RESULT))
        .expect(1)
        .create();
    let url = format!("{}/mcp", server.url());

    let mut client = connect_with_headers(&url);
    let init = client
        .initialize()
        .expect("initialize succeeds with custom headers");
    assert_eq!(init.protocol_version, "2024-11-05");
    assert_eq!(client.session_id().as_deref(), Some("custom-session-1"));

    let tools = client
        .tools_list()
        .expect("tools/list succeeds with custom headers");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");

    let result = client
        .tools_call("echo", serde_json::json!({"text": "hi"}))
        .expect("tools/call succeeds with custom headers");
    assert!(!result.is_error);
    assert_eq!(result.text(), "echo:hi");

    client.close();
    initialize.assert();
    initialized.assert();
    discovery.assert();
    invocation.assert();
}

#[test]
fn http_secret_header_scrubbed_from_500_error() {
    // A 500 whose body echoes the configured secret header value must have
    // the secret scrubbed (`***`) in the surfaced `McpError::HttpStatus`.
    let mut server = mockito::Server::new();
    mount_json_initialize(
        &mut server,
        "scrub-session",
        500,
        "server boom: super-secret-value-99",
    );
    let url = format!("{}/mcp", server.url());

    let mut client = connect_with_headers(&url);
    match client.initialize() {
        Err(McpError::HttpStatus { status, body }) => {
            assert_eq!(status, 500);
            assert!(!body.contains(SECRET_HEADER_VALUE), "secret leaked: {body}");
            assert!(body.contains("***"), "secret not scrubbed: {body}");
        }
        other => panic!("expected McpError::HttpStatus(500), got {other:?}"),
    }
}

#[test]
fn http_recover_after_500_on_fresh_endpoint() {
    // After initialize fails with 500 on one endpoint, a fresh endpoint
    // completes initialize + tools/list.
    let mut failing = mockito::Server::new();
    mount_json_initialize(&mut failing, "fail-session", 500, "upstream exploded");
    let failing_url = format!("{}/mcp", failing.url());

    let mut client = connect_with_headers(&failing_url);
    match client.initialize() {
        Err(McpError::HttpStatus { status, .. }) => assert_eq!(status, 500),
        other => panic!("expected McpError::HttpStatus(500), got {other:?}"),
    }
    drop(client);

    let mut healthy = mockito::Server::new();
    mount_json_initialize(
        &mut healthy,
        "recover-session",
        200,
        &json_response(1, INITIALIZE_RESULT),
    );
    mount_notification_mock(
        &mut healthy,
        Some(mockito::Matcher::Exact("recover-session".into())),
    );
    mount_json_tools_list(&mut healthy, "recover-session");
    let healthy_url = format!("{}/mcp", healthy.url());

    let mut recovered = connect_with_headers(&healthy_url);
    let init = recovered
        .initialize()
        .expect("recovered initialize succeeds");
    assert_eq!(init.protocol_version, "2024-11-05");
    assert_eq!(recovered.session_id().as_deref(), Some("recover-session"));

    let tools = recovered
        .tools_list()
        .expect("recovered tools/list succeeds");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");

    recovered.close();
}

#[test]
fn http_recover_after_connection_refused() {
    // A transport failure (nothing listening) is followed by a successful
    // initialize + tools/list on a fresh endpoint.
    let refused_url = "http://127.0.0.1:1/mcp";
    let mut client = connect_with_headers(refused_url);
    match client.initialize() {
        Err(McpError::Transport(_)) => {}
        other => panic!("expected McpError::Transport, got {other:?}"),
    }
    drop(client);

    let mut healthy = mockito::Server::new();
    mount_json_initialize(
        &mut healthy,
        "refused-recover-session",
        200,
        &json_response(1, INITIALIZE_RESULT),
    );
    mount_notification_mock(
        &mut healthy,
        Some(mockito::Matcher::Exact("refused-recover-session".into())),
    );
    mount_json_tools_list(&mut healthy, "refused-recover-session");
    let healthy_url = format!("{}/mcp", healthy.url());

    let mut recovered = connect_with_headers(&healthy_url);
    recovered
        .initialize()
        .expect("recovered initialize succeeds");
    let tools = recovered
        .tools_list()
        .expect("recovered tools/list succeeds");
    assert_eq!(tools.len(), 1);
    recovered.close();
}

#[test]
fn sse_recover_after_stream_without_response() {
    // An SSE initialize whose stream carries only notifications (no
    // matching response frame) surfaces `McpError::Sse`; a fresh SSE
    // endpoint then completes initialize.
    let mut failing = mockito::Server::new();
    let initialize_frame = format!(r#"{{"jsonrpc":"2.0","id":1,"result":{INITIALIZE_RESULT}}}"#);
    // Deliberately no initialize response frame — only a progress
    // notification — so the client never observes a reply for id 1.
    failing
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .match_header(
            SECRET_HEADER_NAME,
            mockito::Matcher::Exact(SECRET_HEADER_VALUE.into()),
        )
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_header("mcp-session-id", "sse-fail-session")
        .with_body(sse_body(&[
            r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progress":1}}"#,
        ]))
        .expect(1)
        .create();
    let failing_url = format!("{}/mcp", failing.url());

    let mut client = connect_with_headers(&failing_url);
    assert!(matches!(client.initialize(), Err(McpError::Sse(_))));
    drop(client);

    let mut healthy = mockito::Server::new();
    healthy
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .match_header(
            SECRET_HEADER_NAME,
            mockito::Matcher::Exact(SECRET_HEADER_VALUE.into()),
        )
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_header("mcp-session-id", "sse-recover-session")
        .with_body(format!(
            ": keep-alive\n\n{body}",
            body = sse_body(&[&initialize_frame])
        ))
        .expect(1)
        .create();
    mount_notification_mock(
        &mut healthy,
        Some(mockito::Matcher::Exact("sse-recover-session".into())),
    );
    let list_frame = format!(r#"{{"jsonrpc":"2.0","id":2,"result":{TOOLS_LIST_RESULT}}}"#);
    healthy
        .mock("POST", "/mcp")
        .match_header(
            "mcp-session-id",
            mockito::Matcher::Exact("sse-recover-session".into()),
        )
        .match_header(
            SECRET_HEADER_NAME,
            mockito::Matcher::Exact(SECRET_HEADER_VALUE.into()),
        )
        .match_body(mockito::Matcher::Regex("\"method\":\"tools/list\"".into()))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body(&[&list_frame]))
        .expect(1)
        .create();
    let healthy_url = format!("{}/mcp", healthy.url());

    let mut recovered = connect_with_headers(&healthy_url);
    let init = recovered
        .initialize()
        .expect("recovered SSE initialize succeeds");
    assert_eq!(init.protocol_version, "2024-11-05");
    assert_eq!(
        recovered.session_id().as_deref(),
        Some("sse-recover-session")
    );

    let tools = recovered
        .tools_list()
        .expect("recovered SSE tools/list succeeds");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");

    recovered.close();
}

#[test]
fn sse_full_round_trip_after_reconnect() {
    // After a failed SSE initialize, a fresh endpoint completes initialize
    // + tools/list + tools/call over SSE.
    let mut failing = mockito::Server::new();
    failing
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .match_header(
            SECRET_HEADER_NAME,
            mockito::Matcher::Exact(SECRET_HEADER_VALUE.into()),
        )
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_header("mcp-session-id", "sse-roundtrip-fail")
        .with_body(sse_body(&[
            r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progress":1}}"#,
        ]))
        .expect(1)
        .create();
    let failing_url = format!("{}/mcp", failing.url());
    let mut client = connect_with_headers(&failing_url);
    assert!(matches!(client.initialize(), Err(McpError::Sse(_))));
    drop(client);

    let mut healthy = mockito::Server::new();
    let initialize_frame = format!(r#"{{"jsonrpc":"2.0","id":1,"result":{INITIALIZE_RESULT}}}"#);
    healthy
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .match_header(
            SECRET_HEADER_NAME,
            mockito::Matcher::Exact(SECRET_HEADER_VALUE.into()),
        )
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_header("mcp-session-id", "sse-roundtrip-ok")
        .with_body(format!(
            ": keep-alive\n\n{body}",
            body = sse_body(&[&initialize_frame])
        ))
        .expect(1)
        .create();
    let list_frame = format!(r#"{{"jsonrpc":"2.0","id":2,"result":{TOOLS_LIST_RESULT}}}"#);
    healthy
        .mock("POST", "/mcp")
        .match_header(
            "mcp-session-id",
            mockito::Matcher::Exact("sse-roundtrip-ok".into()),
        )
        .match_header(
            SECRET_HEADER_NAME,
            mockito::Matcher::Exact(SECRET_HEADER_VALUE.into()),
        )
        .match_body(mockito::Matcher::Regex("\"method\":\"tools/list\"".into()))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body(&[&list_frame]))
        .expect(1)
        .create();
    mount_notification_mock(
        &mut healthy,
        Some(mockito::Matcher::Exact("sse-roundtrip-ok".into())),
    );
    let call_frame = format!(r#"{{"jsonrpc":"2.0","id":3,"result":{TOOLS_CALL_RESULT}}}"#);
    healthy
        .mock("POST", "/mcp")
        .match_header(
            "mcp-session-id",
            mockito::Matcher::Exact("sse-roundtrip-ok".into()),
        )
        .match_header(
            SECRET_HEADER_NAME,
            mockito::Matcher::Exact(SECRET_HEADER_VALUE.into()),
        )
        .match_body(mockito::Matcher::Regex("\"method\":\"tools/call\"".into()))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(sse_body(&[
            r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progress":50}}"#,
            &call_frame,
        ]))
        .expect(1)
        .create();
    let healthy_url = format!("{}/mcp", healthy.url());

    let mut recovered = connect_with_headers(&healthy_url);
    recovered
        .initialize()
        .expect("recovered SSE initialize succeeds");
    let _tools = recovered
        .tools_list()
        .expect("recovered SSE tools/list succeeds");
    let result = recovered
        .tools_call("echo", serde_json::json!({"text": "hi"}))
        .expect("recovered SSE tools/call succeeds");
    assert!(!result.is_error);
    assert_eq!(result.text(), "echo:hi");

    recovered.close();
}

#[test]
fn http_tools_call_is_error_is_result_not_failure() {
    // A tool-level failure (`isError: true`) is surfaced via
    // `McpToolResult::is_error`, not as an `Err` transport failure.
    let mut server = mockito::Server::new();
    let initialize = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::PartialJson(serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize"
        })))
        .match_header("content-type", "application/json")
        .match_header(SECRET_HEADER_NAME, SECRET_HEADER_VALUE)
        .match_header(CLIENT_HEADER_NAME, CLIENT_HEADER_VALUE)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_header("mcp-session-id", "iserror-session")
        .with_body(json_response(1, INITIALIZE_RESULT))
        .expect(1)
        .create();
    let initialized = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(serde_json::json!({
            "jsonrpc": "2.0", "method": "notifications/initialized", "params": {}
        })))
        .match_header("mcp-session-id", "iserror-session")
        .match_header(SECRET_HEADER_NAME, SECRET_HEADER_VALUE)
        .match_header(CLIENT_HEADER_NAME, CLIENT_HEADER_VALUE)
        .with_status(202)
        .expect(1)
        .create();
    let invocation = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "__boom__", "arguments": {}}
        })))
        .match_header("mcp-session-id", "iserror-session")
        .match_header(SECRET_HEADER_NAME, SECRET_HEADER_VALUE)
        .match_header(CLIENT_HEADER_NAME, CLIENT_HEADER_VALUE)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_header("mcp-session-id", "not-the-initialized-session")
        .with_body(json_response(
            2,
            r#"{"content":[{"type":"text","text":"tool exploded"}],"isError":true}"#,
        ))
        .expect(1)
        .create();
    let url = format!("{}/mcp", server.url());

    let mut client = connect_with_headers(&url);
    client.initialize().expect("initialize succeeds");

    let result = client
        .tools_call("__boom__", serde_json::json!({}))
        .expect("isError is not a transport failure");
    assert!(result.is_error);
    assert_eq!(
        result.content,
        vec![McpToolContent::Text("tool exploded".to_string())]
    );
    assert_eq!(client.session_id().as_deref(), Some("iserror-session"));

    let delete = server
        .mock("DELETE", "/mcp")
        .match_header("mcp-session-id", "iserror-session")
        .match_header(SECRET_HEADER_NAME, SECRET_HEADER_VALUE)
        .match_header(CLIENT_HEADER_NAME, CLIENT_HEADER_VALUE)
        .with_status(204)
        .expect(1)
        .create();
    client.close();
    initialize.assert();
    initialized.assert();
    invocation.assert();
    delete.assert();
}

#[test]
fn http_3xx_not_followed_surfaces_as_http_status() {
    let mut server = mockito::Server::new();
    let mut destination = mockito::Server::new();
    assert_ne!(
        server.socket_address().port(),
        destination.socket_address().port()
    );
    let location = format!("{}/other", destination.url());
    let get = destination
        .mock("GET", mockito::Matcher::Any)
        .expect(0)
        .create();
    let post = destination
        .mock("POST", mockito::Matcher::Any)
        .expect(0)
        .create();
    let source = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::PartialJson(
            serde_json::json!({"method": "initialize"}),
        ))
        .match_header(SECRET_HEADER_NAME, SECRET_HEADER_VALUE)
        .match_request(|request| request.headers().get_all(SECRET_HEADER_NAME).iter().count() == 1)
        .with_status(302)
        .with_header("location", location.as_str())
        .with_body("moved")
        .expect(1)
        .create();
    let url = format!("{}/mcp", server.url());

    let mut client = connect_with_headers(&url);
    match client.initialize() {
        Err(McpError::HttpStatus { status, .. }) => assert_eq!(status, 302),
        other => panic!("expected McpError::HttpStatus(302), got {other:?}"),
    }
    source.assert();
    get.assert();
    post.assert();
}
