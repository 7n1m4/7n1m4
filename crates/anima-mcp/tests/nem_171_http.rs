// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Deterministic edge-case integration tests for the streamable-HTTP
//! transport ([`McpHttpClient`](anima_mcp::McpHttpClient)).
//!
//! Every test drives the public [`anima_mcp`] exports against a local
//! [`mockito`] loopback server — no external network, no `src/` changes.
//! Coverage: URL validation, connection refusal, non-2xx status, SSE stream
//! exhaustion, malformed SSE frames, JSON-RPC error responses, session-id
//! capture/reuse, and bearer-token behaviour on every request (including
//! scrubbing in error bodies).

use anima_mcp::{McpError, McpHttpClient, SESSION_ID_HEADER};

const INITIALIZE_RESULT: &str = r#"{"protocolVersion":"2024-11-05","capabilities":{},"serverInfo":{"name":"mock","version":"1"}}"#;

const TOKEN: &str = "s3cr3t.tok-1";

fn json_response(id: u64, result: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
        id, result
    )
}

/// Mounts a successful `initialize` (JSON) plus the `notifications/initialized`
/// 202 reply that [`McpHttpClient::initialize`] sends immediately after.
fn mount_initialize_json(server: &mut mockito::ServerGuard, session_id: Option<&str>) {
    let mut m = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(json_response(1, INITIALIZE_RESULT))
        .expect(1);
    if let Some(sid) = session_id {
        m = m.with_header("mcp-session-id", sid);
    }
    m.create();

    server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex(
            "\"method\":\"notifications/initialized\"".into(),
        ))
        .with_status(202)
        .with_body("")
        .expect(1)
        .create();
}

/// Mounts a best-effort `close()` `DELETE` returning `204 No Content`.
fn mount_close_delete(server: &mut mockito::ServerGuard) {
    server
        .mock("DELETE", "/mcp")
        .with_status(204)
        .with_body("")
        .expect(1)
        .create();
}

#[test]
fn connect_rejects_non_http_schemes_and_invalid_urls() {
    for bad in [
        "ftp://127.0.0.1/mcp",
        "ws://127.0.0.1/mcp",
        "/relative/mcp",
        "",
    ] {
        assert!(
            matches!(McpHttpClient::connect(bad), Err(McpError::Transport(_))),
            "url {bad:?} must be rejected",
        );
    }
    let https = McpHttpClient::connect("https://127.0.0.1:1/mcp").expect("https accepted");
    assert_eq!(https.endpoint(), "https://127.0.0.1:1/mcp");
    let http = McpHttpClient::connect("http://127.0.0.1:1/mcp").expect("http accepted");
    assert_eq!(http.endpoint(), "http://127.0.0.1:1/mcp");
}

#[test]
fn connection_refused_is_a_transport_error() {
    let mut client =
        McpHttpClient::connect("http://127.0.0.1:1/mcp").expect("connect builds without I/O");
    let err = client
        .initialize()
        .expect_err("nothing is listening on port 1");
    assert!(matches!(err, McpError::Transport(_)));
}

#[test]
fn non_2xx_status_is_http_status_with_scrubbed_body() {
    let mut server = mockito::Server::new();
    server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .match_header(
            "authorization",
            mockito::Matcher::Exact(format!("Bearer {TOKEN}")),
        )
        .with_status(401)
        .with_header("content-type", "application/json")
        .with_body(format!("{{\"error\":\"token {TOKEN} rejected\"}}"))
        .expect(1)
        .create();
    mount_close_delete(&mut server);

    let mut client =
        McpHttpClient::connect_with_auth(&format!("{}/mcp", server.url()), Some(TOKEN))
            .expect("valid token accepted");
    let err = client.initialize().expect_err("401 must surface");
    assert!(matches!(err, McpError::HttpStatus { status: 401, .. }));
    assert!(
        !err.to_string().contains(TOKEN),
        "token leaked in error body: {err}"
    );
    client.close();
}

#[test]
fn sse_stream_ends_without_matching_response() {
    let mut server = mockito::Server::new();
    // A frame for a *different* id, then EOF: initialize (id 1) never gets its response.
    let body = format!("data: {}\n\n", json_response(999, INITIALIZE_RESULT));
    server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(body)
        .expect(1)
        .create();

    let mut client =
        McpHttpClient::connect(&format!("{}/mcp", server.url())).expect("connect builds");
    let err = client
        .initialize()
        .expect_err("SSE stream ending without id 1 is an error");
    assert!(matches!(err, McpError::Sse(_)));
    client.close();
}

#[test]
fn sse_invalid_json_frame_is_sse_error() {
    let mut server = mockito::Server::new();
    let body = "data: not-json-at-all\n\n";
    server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(body)
        .expect(1)
        .create();

    let mut client =
        McpHttpClient::connect(&format!("{}/mcp", server.url())).expect("connect builds");
    let err = client
        .initialize()
        .expect_err("invalid JSON SSE frame is an error");
    assert!(matches!(err, McpError::Sse(_)));
    client.close();
}

#[test]
fn jsonrpc_error_surfaces_as_json_rpc_error() {
    let mut server = mockito::Server::new();
    let body = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"server failure"}}"#;
    server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create();
    mount_close_delete(&mut server);

    let mut client =
        McpHttpClient::connect(&format!("{}/mcp", server.url())).expect("connect builds");
    let err = client
        .initialize()
        .expect_err("JSON-RPC error must surface");
    assert!(matches!(err, McpError::JsonRpc { code: -32000, .. }));
    client.close();
}

#[test]
fn session_id_is_captured_and_resent_on_subsequent_requests() {
    let mut server = mockito::Server::new();
    mount_initialize_json(&mut server, Some("sess-123"));
    // `tools/list` carries the captured session id.
    server
        .mock("POST", "/mcp")
        .match_header(
            SESSION_ID_HEADER,
            mockito::Matcher::Exact("sess-123".to_string()),
        )
        .match_body(mockito::Matcher::Regex("\"method\":\"tools/list\"".into()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}"#)
        .expect(1)
        .create();
    mount_close_delete(&mut server);

    let mut client =
        McpHttpClient::connect(&format!("{}/mcp", server.url())).expect("connect builds");
    let init = client.initialize().expect("initialize succeeds");
    assert_eq!(init.protocol_version, "2024-11-05");
    assert_eq!(client.session_id(), Some("sess-123".to_string()));
    let tools = client.tools_list().expect("tools/list succeeds");
    assert!(tools.is_empty());
    client.close();
}

#[test]
fn bearer_token_is_sent_on_every_request() {
    let mut server = mockito::Server::new();
    // `initialize` carries the bearer token.
    server
        .mock("POST", "/mcp")
        .match_header(
            "authorization",
            mockito::Matcher::Exact(format!("Bearer {TOKEN}")),
        )
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_header("mcp-session-id", "sess-auth")
        .with_body(json_response(1, INITIALIZE_RESULT))
        .expect(1)
        .create();
    // `notifications/initialized` carries the bearer token.
    server
        .mock("POST", "/mcp")
        .match_header(
            "authorization",
            mockito::Matcher::Exact(format!("Bearer {TOKEN}")),
        )
        .match_body(mockito::Matcher::Regex(
            "\"method\":\"notifications/initialized\"".into(),
        ))
        .with_status(202)
        .with_body("")
        .expect(1)
        .create();
    // `tools/list` carries bearer token + session id.
    server
        .mock("POST", "/mcp")
        .match_header(
            "authorization",
            mockito::Matcher::Exact(format!("Bearer {TOKEN}")),
        )
        .match_header(
            SESSION_ID_HEADER,
            mockito::Matcher::Exact("sess-auth".to_string()),
        )
        .match_body(mockito::Matcher::Regex("\"method\":\"tools/list\"".into()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}"#)
        .expect(1)
        .create();
    // `close()` `DELETE` carries bearer token + session id.
    server
        .mock("DELETE", "/mcp")
        .match_header(
            "authorization",
            mockito::Matcher::Exact(format!("Bearer {TOKEN}")),
        )
        .match_header(
            SESSION_ID_HEADER,
            mockito::Matcher::Exact("sess-auth".to_string()),
        )
        .with_status(204)
        .with_body("")
        .expect(1)
        .create();

    let mut client =
        McpHttpClient::connect_with_auth(&format!("{}/mcp", server.url()), Some(TOKEN))
            .expect("valid token accepted");
    client.initialize().expect("initialize with auth succeeds");
    assert_eq!(client.session_id(), Some("sess-auth".to_string()));
    client.tools_list().expect("tools/list with auth succeeds");
    client.close();
}

#[test]
fn tools_call_is_error_is_surfaced_not_returned_as_err() {
    let mut server = mockito::Server::new();
    mount_initialize_json(&mut server, None);
    server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"tools/call\"".into()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"boom"}],"isError":true}}"#,
        )
        .expect(1)
        .create();
    mount_close_delete(&mut server);

    let mut client =
        McpHttpClient::connect(&format!("{}/mcp", server.url())).expect("connect builds");
    client.initialize().expect("initialize succeeds");
    let result = client
        .tools_call("failing_tool", serde_json::json!({"arg": 1}))
        .expect("tools/call returns Ok even on tool-level error");
    assert!(result.is_error);
    assert_eq!(result.text(), "boom");
    client.close();
}

#[test]
fn tools_list_accepts_input_schema_snake_case_alias() {
    let mut server = mockito::Server::new();
    mount_initialize_json(&mut server, None);
    server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"tools/list\"".into()))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(
            r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"echo","input_schema":{"type":"object"}}]}}"#,
        )
        .expect(1)
        .create();
    mount_close_delete(&mut server);

    let mut client =
        McpHttpClient::connect(&format!("{}/mcp", server.url())).expect("connect builds");
    client.initialize().expect("initialize succeeds");
    let tools = client.tools_list().expect("tools/list succeeds");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");
    assert_eq!(tools[0].input_schema["type"], "object");
    client.close();
}
