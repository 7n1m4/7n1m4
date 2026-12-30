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
    let peer = "while IFS= read -r line; do :; done";
    let mut client = McpStdioClient::spawn("/bin/sh", &["-c", peer], None).unwrap();
    assert_eq!(client.timeout(), DEFAULT_REQUEST_TIMEOUT);
    client.set_timeout(Duration::from_millis(7));
    assert_eq!(client.timeout(), Duration::from_millis(7));
    let result = client.initialize();
    client.set_timeout(DEFAULT_REQUEST_TIMEOUT);
    assert_eq!(client.timeout(), DEFAULT_REQUEST_TIMEOUT);
    client.close();

    let Err(McpError::Timeout { method, timeout }) = result else {
        panic!("expected a timeout initializing the silent peer");
    };
    assert_eq!(method, "initialize");
    assert_eq!(timeout, Duration::from_millis(7));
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

    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;

        let client = McpStdioClient::spawn("/bin/sleep", &["30"], None).unwrap();
        let pid = client.pid().expect("sleep child PID");
        // Pin this process's procfs directory so PID reuse cannot redirect the check.
        let child = std::fs::File::open(format!("/proc/{pid}")).unwrap();
        let stat = format!("/proc/self/fd/{}/stat", child.as_raw_fd());
        let record = std::fs::read_to_string(&stat).unwrap();
        let (_, fields) = record.rsplit_once(')').unwrap();
        let mut fields = fields.split_whitespace();
        let state = fields.next().unwrap();
        let parent = fields.next().unwrap().parse::<u32>().unwrap();
        assert_eq!(parent, std::process::id());
        assert!(
            !matches!(state, "Z" | "X" | "x"),
            "child {pid} already exited"
        );

        client.close();

        // An exited but unreaped child still has a readable stat entry.
        match std::fs::metadata(&stat) {
            Err(err) if matches!(err.raw_os_error(), Some(2 | 3)) => {} // ENOENT or ESRCH
            Err(err) => panic!("cannot verify reaping of child {pid}: {err}"),
            Ok(_) => panic!("close returned without reaping child {pid}"),
        }
    }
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
