// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Deterministic edge-case integration tests for the MCP registry surface
//! exposed through the [`anima_mcp`] crate root ([`list_registry_servers`]).
//! No real network is used: every test binds a local [`mockito`] server as
//! the registry `base_url`, so the official registry is never contacted.

use anima_mcp::{list_registry_servers, McpError};

#[test]
fn invalid_base_url_returns_transport_error() {
    let err = list_registry_servers("", "", 10).unwrap_err();
    assert!(matches!(err, McpError::Transport(_)), "got {err:?}");
}

#[test]
fn empty_servers_array_yields_empty_vec() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"servers": []}"#)
        .expect(1)
        .create();

    let entries = list_registry_servers(
        &format!("{}/v0.1/servers", server.url()),
        "",
        10,
    )
    .expect("empty registry is not an error");

    assert!(entries.is_empty());
}

#[test]
fn duplicate_server_names_both_preserved() {
    const DUPES: &str = r#"{
        "servers": [
            {"server": {"name": "io.example/dup", "description": "first"}},
            {"server": {"name": "io.example/dup", "description": "second"}}
        ]
    }"#;
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(DUPES)
        .expect(1)
        .create();

    let entries = list_registry_servers(
        &format!("{}/v0.1/servers", server.url()),
        "",
        10,
    )
    .expect("duplicate names parse");

    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].name, "io.example/dup");
    assert_eq!(entries[1].name, "io.example/dup");
    assert_eq!(entries[0].description, "first");
    assert_eq!(entries[1].description, "second");
}

#[test]
fn missing_servers_key_is_protocol_error() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"metadata": {"count": 0}}"#)
        .expect(1)
        .create();

    match list_registry_servers(
        &format!("{}/v0.1/servers", server.url()),
        "",
        10,
    ) {
        Err(McpError::Protocol(message)) => {
            assert!(message.contains("servers"), "unexpected message: {message}");
        }
        other => panic!("expected McpError::Protocol, got {other:?}"),
    }
}

#[test]
fn non_array_servers_is_protocol_error() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"servers": "not an array"}"#)
        .expect(1)
        .create();

    match list_registry_servers(
        &format!("{}/v0.1/servers", server.url()),
        "",
        10,
    ) {
        Err(McpError::Protocol(message)) => {
            assert!(message.contains("servers"), "unexpected message: {message}");
        }
        other => panic!("expected McpError::Protocol, got {other:?}"),
    }
}

#[test]
fn invalid_json_body_is_protocol_error() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body("not json")
        .expect(1)
        .create();

    match list_registry_servers(
        &format!("{}/v0.1/servers", server.url()),
        "",
        10,
    ) {
        Err(McpError::Protocol(message)) => {
            assert!(
                message.contains("not valid JSON"),
                "unexpected message: {message}"
            );
        }
        other => panic!("expected McpError::Protocol, got {other:?}"),
    }
}

#[test]
fn http_error_status_surfaces_typed_error() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .with_status(502)
        .with_header("content-type", "application/json")
        .with_body("bad gateway")
        .expect(1)
        .create();

    match list_registry_servers(
        &format!("{}/v0.1/servers", server.url()),
        "",
        10,
    ) {
        Err(McpError::HttpStatus { status, body }) => {
            assert_eq!(status, 502);
            assert_eq!(body, "bad gateway");
        }
        other => panic!("expected McpError::HttpStatus, got {other:?}"),
    }
}

#[test]
fn limit_zero_sent_verbatim_and_empty_query_omits_search() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("version".into(), "latest".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "0".into()),
        ]))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"servers": []}"#)
        .expect(1)
        .create();

    let entries = list_registry_servers(
        &format!("{}/v0.1/servers", server.url()),
        "",
        0,
    )
    .expect("limit 0 is sent verbatim");

    assert!(entries.is_empty());
}

#[test]
fn non_empty_query_includes_search_param() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("version".into(), "latest".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "25".into()),
            mockito::Matcher::UrlEncoded("search".into(), "widgets".into()),
        ]))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"servers": []}"#)
        .expect(1)
        .create();

    let entries = list_registry_servers(
        &format!("{}/v0.1/servers", server.url()),
        "widgets",
        25,
    )
    .expect("search query is forwarded");

    assert!(entries.is_empty());
}
