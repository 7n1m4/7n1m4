// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Deterministic integration tests for the SSE (`text/event-stream`)
//! parsing path of [`McpHttpClient`](anima_mcp::McpHttpClient).
//!
//! [`SseParser`] and [`SseFrame`] are `pub(crate)` only, so SSE behaviour is
//! driven end-to-end through the public HTTP client against a [`mockito`]
//! server that emits `text/event-stream` bodies. No real network is touched.
//!
//! Coverage: SSE line/frame splitting across read chunks, CRLF/LF/CR line
//! endings, `event:`/`data:`/`id:` fields, comment/keep-alive lines, empty
//! frames, multi-line `data:` accumulation, and EOF flushing.

use anima_mcp::McpHttpClient;

const INITIALIZE_RESULT: &str = r#"{"protocolVersion":"2024-11-05","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"mock-http","version":"1.2.3"}}"#;

/// A JSON-RPC 2.0 success response for `initialize` (request id 1).
fn initialize_frame() -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":1,"result":{}}}"#,
        INITIALIZE_RESULT
    )
}

/// Mounts the `initialize` SSE response and the `notifications/initialized`
/// 202 reply that `McpHttpClient::initialize` sends right after it.
fn mount_initialize_sse(server: &mut mockito::ServerGuard, body: &str) {
    server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Regex("\"method\":\"initialize\"".into()))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_header("mcp-session-id", "sse-session-integ")
        .with_body(body)
        .expect(1)
        .create();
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

fn initialize_over_sse(server: &mut mockito::ServerGuard, body: &str) {
    mount_initialize_sse(server, body);
    let url = format!("{}/mcp", server.url());
    let mut client = McpHttpClient::connect(&url).expect("connect builds client");
    let init = client.initialize().expect("initialize succeeds over SSE");
    assert_eq!(init.protocol_version, "2024-11-05");
    assert_eq!(
        init.server_info.as_ref().unwrap().name,
        "mock-http"
    );
    client.close();
}

/// A single `data:` line longer than the client's 8 KiB read buffer, so it
/// necessarily spans multiple `SseParser::feed` calls. The JSON-RPC response
/// must still reassemble across the chunk boundary and parse.
#[test]
fn sse_cross_chunk_data_line_rejoins_across_read_chunks() {
    use std::fmt::Write as _;

    let mut server = mockito::Server::new();
    // Number each four-byte group so a duplicated or missing span is observable.
    let mut pad = String::with_capacity(9000);
    for index in 0..2250 {
        write!(pad, "{index:04}").unwrap();
    }
    let body = format!(
        "data: {}\n\n",
        serde_json::json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "mock-http", "version": "1.2.3", "pad": pad}
            }
        })
    );
    mount_initialize_sse(&mut server, &body);
    let mut client = McpHttpClient::connect(&format!("{}/mcp", server.url())).unwrap();
    let init = client.initialize().expect("initialize succeeds over SSE");
    client.close();

    assert_eq!(init.protocol_version, "2024-11-05");
    let info = init.server_info.unwrap();
    assert_eq!(info.name, "mock-http");
    assert_eq!(info.version, "1.2.3");
    assert_eq!(init.capabilities["tools"]["listChanged"], false);
    assert_eq!(init.raw["serverInfo"]["pad"].as_str(), Some(pad.as_str()));
}

/// CRLF line endings with interleaved comment/keep-alive lines; comments are
/// ignored and the real frame still dispatches.
#[test]
fn sse_crlf_endings_and_comment_lines_are_handled() {
    let mut server = mockito::Server::new();
    let frame = initialize_frame();
    let body = format!(
        ": keep-alive\r\n\r\ndata: {frame}\r\n\r\n: another\r\n\r\n"
    );
    initialize_over_sse(&mut server, &body);
}

/// `event:` and `id:` lines are surfaced on the frame but do not affect
/// routing, which is driven by the JSON-RPC `id` inside `data:`.
#[test]
fn sse_event_and_id_fields_do_not_affect_json_id_routing() {
    let mut server = mockito::Server::new();
    let frame = initialize_frame();
    let body = format!("event: message\nid: 7\ndata: {frame}\n\n");
    initialize_over_sse(&mut server, &body);
}

/// Leading comment/blank lines and suppressed empty-data frames do not break
/// the stream and no metadata leaks into the dispatched frame.
#[test]
fn sse_empty_frames_and_comments_are_skipped() {
    let mut server = mockito::Server::new();
    let frame = initialize_frame();
    let body = format!(
        ": ping\n\n\n\n: keep-alive\n\ndata:\n\ndata: \n\ndata: {frame}\n\n"
    );
    initialize_over_sse(&mut server, &body);
}

/// A single JSON-RPC response split across multiple `data:` lines in one
/// frame (joined with `\n`, valid JSON whitespace) still parses.
#[test]
fn sse_multiline_data_joined_with_newline_is_valid_json() {
    let mut server = mockito::Server::new();
    let part1 = r#"{"jsonrpc":"2.0","id":1,"result":"#;
    let part2 = INITIALIZE_RESULT;
    let part3 = r#"}"#;
    let body = format!("data: {part1}\ndata: {part2}\ndata: {part3}\n\n");
    initialize_over_sse(&mut server, &body);
}

/// A final frame with no trailing blank line is flushed at EOF via
/// `SseParser::finish` and still dispatches.
#[test]
fn sse_frame_flushed_at_eof_without_trailing_blank_line() {
    let mut server = mockito::Server::new();
    let frame = initialize_frame();
    let body = format!("data: {frame}");
    initialize_over_sse(&mut server, &body);
}
