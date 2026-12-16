// SPDX-License-Identifier: MIT

//! Deterministic edge-case integration tests for [`anima_mcp`] pub exports,
//! targeting [`McpStdioClient`] (client.rs) plus the local/no-network
//! [`McpHttpClient::connect`] config edge cases.
//!
//! All tests are local and deterministic: no network, no real MCP server, no
//! sleeps. They cover spawn/command errors, invalid HTTP config,
//! bearer-token validation, and the client lifecycle via the public API only.

use std::time::Duration;

use anima_mcp::{McpError, McpHttpClient, McpStdioClient, DEFAULT_REQUEST_TIMEOUT};

#[test]
fn spawn_missing_binary_is_spawn_error() {
    let result = McpStdioClient::spawn(
        "/nonexistent/anima-nem-172-missing-binary",
        &[],
        None,
    );
    assert!(matches!(result, Err(McpError::Spawn(_))));
}

#[test]
fn spawn_with_cwd_nonexistent_directory_is_spawn_error() {
    let result = McpStdioClient::spawn_with_cwd(
        "/bin/true",
        &[],
        None,
        Some(std::path::Path::new("/nonexistent/anima-nem-172-cwd")),
    );
    assert!(matches!(result, Err(McpError::Spawn(_))));
}

#[test]
fn set_timeout_round_trips_and_default_matches_constant() {
    let mut client = McpStdioClient::spawn("/bin/true", &[], None).unwrap();
    assert_eq!(client.timeout(), DEFAULT_REQUEST_TIMEOUT);
    client.set_timeout(Duration::from_millis(7));
    assert_eq!(client.timeout(), Duration::from_millis(7));
    client.set_timeout(DEFAULT_REQUEST_TIMEOUT);
    assert_eq!(client.timeout(), DEFAULT_REQUEST_TIMEOUT);
    client.close();
}

#[test]
fn pid_and_is_closed_before_close() {
    // `sleep` stays alive long enough that the reader cannot observe EOF yet.
    let client = McpStdioClient::spawn("/bin/sleep", &["30"], None).unwrap();
    assert!(client.pid().is_some_and(|pid| pid > 0));
    assert!(!client.is_closed());
    client.close();
}

#[test]
fn close_consumes_client_without_panic() {
    let client = McpStdioClient::spawn("/bin/true", &[], None).unwrap();
    client.close();
}

#[test]
fn http_connect_invalid_url_is_transport_error() {
    let result = McpHttpClient::connect("not-a-valid-url");
    assert!(matches!(result, Err(McpError::Transport(_))));
}

#[test]
fn http_connect_unsupported_scheme_is_transport_error() {
    let result = McpHttpClient::connect("ftp://example.com/mcp");
    assert!(matches!(result, Err(McpError::Transport(_))));
}

#[test]
fn http_connect_with_auth_empty_token_is_no_token() {
    let client = McpHttpClient::connect_with_auth("http://127.0.0.1:1/mcp", Some("")).unwrap();
    assert_eq!(client.endpoint(), "http://127.0.0.1:1/mcp");
}

#[test]
fn http_connect_with_auth_invalid_token_is_transport_error() {
    let result =
        McpHttpClient::connect_with_auth("http://127.0.0.1:1/mcp", Some("bad token"));
    assert!(matches!(result, Err(McpError::Transport(_))));
}

#[test]
fn http_connect_with_auth_valid_token_is_ok() {
    let client = McpHttpClient::connect_with_auth("http://127.0.0.1:1/mcp", Some("valid-token"))
        .unwrap();
    assert_eq!(client.endpoint(), "http://127.0.0.1:1/mcp");
}
