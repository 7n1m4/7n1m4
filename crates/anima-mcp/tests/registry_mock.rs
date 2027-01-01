// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Registry discovery tests for [`list_registry_servers`] against a
//! [`mockito`] server. The official registry is never contacted; the
//! `base_url` parameter always points at the mock.

use anima_mcp::{list_registry_servers, McpError};

const CANNED_REGISTRY: &str = r#"{
    "servers": [
        {
            "server": {
                "name": "io.github.acme/widgets-mcp",
                "description": "Widgets for everything",
                "websiteUrl": "https://widgets.example.com",
                "version": "1.2.3",
                "repository": {"url": "https://github.com/acme/widgets-mcp"},
                "remotes": [{"type": "streamable-http", "url": "https://mcp.widgets.example.com"}]
            },
            "_meta": {"published": true}
        },
        {
            "server": {
                "name": "com.example/search-mcp",
                "description": "Search things",
                "version": "0.4.0",
                "packages": [{"registryType": "npm", "identifier": "@example/search-mcp"}]
            }
        }
    ],
    "metadata": {"nextCursor": null, "count": 2}
}"#;

#[test]
fn canned_registry_json_is_parsed_into_entries() {
    let mut server = mockito::Server::new();
    let mock = server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("version".into(), "latest".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "30".into()),
            mockito::Matcher::UrlEncoded("search".into(), "widgets".into()),
        ]))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(CANNED_REGISTRY)
        .expect(1)
        .create();

    let entries = list_registry_servers(&format!("{}/v0.1/servers", server.url()), "widgets", 30)
        .expect("registry response parses");

    assert_eq!(entries.len(), 2);

    assert_eq!(entries[0].name, "io.github.acme/widgets-mcp");
    assert_eq!(entries[0].description, "Widgets for everything");
    assert_eq!(entries[0].url, "https://widgets.example.com");
    assert_eq!(entries[0].version.as_deref(), Some("1.2.3"));

    assert_eq!(entries[1].name, "com.example/search-mcp");
    assert_eq!(entries[1].description, "Search things");
    // No websiteUrl / repository / remotes → falls back to empty string.
    assert_eq!(entries[1].url, "");
    assert_eq!(entries[1].version.as_deref(), Some("0.4.0"));

    mock.assert();
}

#[test]
fn mixed_entries_preserve_transport_metadata() {
    const MIXED: &str = r#"{
        "servers": [
            {
                "server": {
                    "name": "io.example/stdio-mcp",
                    "description": "Local stdio server",
                    "version": "1.0.0",
                    "repository": {"url": "https://github.com/acme/stdio-mcp"},
                    "packages": [{"registryType": "npm", "identifier": "@acme/stdio-mcp", "transport": {"type": "stdio"}}]
                }
            },
            {
                "server": {
                    "name": "io.example/http-mcp",
                    "description": "Remote HTTP server",
                    "version": "2.0.0",
                    "remotes": [{"type": "streamable-http", "url": "https://mcp.http.example.com"}]
                }
            }
        ],
        "metadata": {"nextCursor": null, "count": 2}
    }"#;
    let mut server = mockito::Server::new();
    let mock = server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(MIXED)
        .expect(1)
        .create();
    let entries = list_registry_servers(&format!("{}/v0.1/servers", server.url()), "", 10)
        .expect("mixed registry parses");
    assert_eq!(entries.len(), 2);
    // stdio entry: no websiteUrl/remotes, repository URL is preserved.
    assert_eq!(entries[0].name, "io.example/stdio-mcp");
    assert_eq!(entries[0].url, "https://github.com/acme/stdio-mcp");
    assert_eq!(entries[0].version.as_deref(), Some("1.0.0"));
    // HTTP entry: remote streamable-http URL is preserved as `url`.
    assert_eq!(entries[1].name, "io.example/http-mcp");
    assert_eq!(entries[1].url, "https://mcp.http.example.com");
    assert_eq!(entries[1].version.as_deref(), Some("2.0.0"));
    mock.assert();
}

#[test]
fn registry_redirect_does_not_contact_destination() {
    let mut origin = mockito::Server::new();
    let mut destination = mockito::Server::new();
    let untouched = destination
        .mock("GET", mockito::Matcher::Any)
        .expect(0)
        .with_status(200)
        .with_body(r#"{"servers":[]}"#)
        .create();
    let redirect = origin
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .with_status(302)
        .with_header(
            "location",
            &format!("{}/redirect-destination", destination.url()),
        )
        .expect(1)
        .create();
    assert!(matches!(
        list_registry_servers(&format!("{}/v0.1/servers", origin.url()), "", 50),
        Err(McpError::HttpStatus { status: 302, .. })
    ));
    redirect.assert();
    untouched.assert();
}

#[test]
fn registry_ignores_ambient_proxy_credentials() {
    const CHILD_ENDPOINT: &str = "ANIMA_REGISTRY_PROXY_CHILD_ENDPOINT";
    const RECEIPT: &str = "registry-origin-reached-without-proxy";
    if let Some(endpoint) = std::env::var_os(CHILD_ENDPOINT) {
        let entries = list_registry_servers(endpoint.to_str().unwrap(), "", 50).unwrap();
        assert_eq!(entries[0].name, "io.example/direct-origin");
        println!("{RECEIPT}");
        return;
    }
    let mut origin = mockito::Server::new();
    let mut proxy = mockito::Server::new();
    let direct = origin
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .match_header("proxy-authorization", mockito::Matcher::Missing)
        .match_header("authorization", mockito::Matcher::Missing)
        .with_status(200)
        .with_body(r#"{"servers":[{"server":{"name":"io.example/direct-origin"}}]}"#)
        .expect(1)
        .create();
    let untouched = proxy
        .mock("GET", mockito::Matcher::Any)
        .expect(0)
        .with_status(502)
        .with_body("proxy-credential-canary")
        .create();
    let proxy_url =
        proxy
            .url()
            .replacen("http://", "http://proxy-user:proxy-credential-canary@", 1);
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            "registry_ignores_ambient_proxy_credentials",
            "--nocapture",
        ])
        .env_clear()
        .env(CHILD_ENDPOINT, format!("{}/v0.1/servers", origin.url()));
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        child.env(key, &proxy_url);
    }
    let output = child.output().unwrap();
    assert!(
        output.status.success(),
        "isolated registry child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(RECEIPT));
    direct.assert();
    untouched.assert();
}

#[test]
fn empty_registry_result_yields_empty_vec() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("version".into(), "latest".into()),
            mockito::Matcher::UrlEncoded("limit".into(), "5".into()),
        ]))
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"servers": [], "metadata": {"count": 0}}"#)
        .expect(1)
        .create();

    let entries = list_registry_servers(&format!("{}/v0.1/servers", server.url()), "", 5)
        .expect("empty registry is not an error");
    assert!(entries.is_empty());
}

#[test]
fn registry_http_error_surfaces_typed_error() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .with_status(503)
        .with_body("registry unavailable")
        .expect(1)
        .create();

    match list_registry_servers(&format!("{}/v0.1/servers", server.url()), "", 10) {
        Err(McpError::HttpStatus { status, body }) => {
            assert_eq!(status, 503);
            assert_eq!(body, "registry unavailable");
        }
        other => panic!("expected McpError::HttpStatus, got {other:?}"),
    }
}

#[test]
fn registry_response_without_servers_array_surfaces_protocol_error() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"unexpected": true}"#)
        .expect(1)
        .create();

    match list_registry_servers(&format!("{}/v0.1/servers", server.url()), "", 10) {
        Err(McpError::Protocol(message)) => {
            assert!(message.contains("servers"), "unexpected message: {message}");
        }
        other => panic!("expected McpError::Protocol, got {other:?}"),
    }
}

#[test]
fn registry_invalid_json_body_surfaces_protocol_error() {
    let mut server = mockito::Server::new();
    server
        .mock("GET", "/v0.1/servers")
        .match_query(mockito::Matcher::Any)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body("not json")
        .expect(1)
        .create();

    match list_registry_servers(&format!("{}/v0.1/servers", server.url()), "", 10) {
        Err(McpError::Protocol(message)) => {
            assert!(
                message.contains("not valid JSON"),
                "unexpected message: {message}"
            );
        }
        other => panic!("expected McpError::Protocol, got {other:?}"),
    }
}
