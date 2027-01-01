// SPDX-License-Identifier: MIT

//! Integration tests for [`anima_mcp::McpError`] public exports.
//!
//! Covers Display/Debug formatting, JSON-RPC error code preservation,
//! timeout/transport error variants, and non-empty messages.

use std::error::Error as _;
use std::time::Duration;

use anima_jsonrpc::JsonRpcError;
use anima_mcp::{McpError, JSONRPC_METHOD_NOT_FOUND};

#[test]
fn display_formatting_all_variants() {
    assert_eq!(
        McpError::Spawn(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "missing binary"
        ))
        .to_string(),
        "failed to spawn MCP stdio server: missing binary",
    );
    assert_eq!(
        McpError::Transport("conn reset".to_string()).to_string(),
        "MCP transport error: conn reset",
    );
    assert_eq!(
        McpError::Closed.to_string(),
        "MCP transport closed: the server closed its output stream or exited",
    );
    assert_eq!(
        McpError::JsonRpc {
            code: -32001,
            message: "server error".to_string(),
            data: Some(serde_json::json!({"hint": "retry"})),
        }
        .to_string(),
        "JSON-RPC error -32001: server error",
    );
    assert_eq!(
        McpError::HttpStatus {
            status: 503,
            body: "unavailable".to_string(),
        }
        .to_string(),
        "HTTP 503 from MCP endpoint: unavailable",
    );
    assert_eq!(
        McpError::Sse("bad frame".to_string()).to_string(),
        "SSE stream error: bad frame",
    );
    assert_eq!(
        McpError::Timeout {
            method: "ping".to_string(),
            timeout: Duration::from_secs(5),
        }
        .to_string(),
        "timed out after 5s waiting for response to `ping`",
    );
    assert_eq!(
        McpError::Protocol("missing code".to_string()).to_string(),
        "MCP protocol violation: missing code",
    );
    assert_eq!(
        McpError::Unsupported {
            method: "tools/list".to_string(),
        }
        .to_string(),
        "MCP server does not support `tools/list` (method not found, JSON-RPC -32601)",
    );
}

#[test]
fn debug_formatting_all_variants() {
    use anima_mcp::McpHttpClient;
    use serde_json::json;

    let transport = McpError::Transport("conn reset".to_string());
    let dbg = format!("{transport:?}");
    assert!(dbg.contains("Transport"));
    assert!(dbg.contains("conn reset"));

    let jsonrpc = McpError::JsonRpc {
        code: -32601,
        message: "no such method".to_string(),
        data: None,
    };
    let dbg = format!("{jsonrpc:?}");
    assert!(dbg.contains("JsonRpc"));
    assert!(dbg.contains("-32601"));
    assert!(dbg.contains("no such method"));

    let http = McpError::HttpStatus {
        status: 503,
        body: "unavailable".to_string(),
    };
    let dbg = format!("{http:?}");
    assert!(dbg.contains("HttpStatus"));
    assert!(dbg.contains("503"));

    let timeout = McpError::Timeout {
        method: "ping".to_string(),
        timeout: Duration::from_secs(5),
    };
    let dbg = format!("{timeout:?}");
    assert!(dbg.contains("Timeout"));
    assert!(dbg.contains("ping"));

    assert_eq!(format!("{:?}", McpError::Closed), "Closed");

    let spawn = McpError::Spawn(std::io::Error::new(std::io::ErrorKind::NotFound, "x"));
    let dbg = format!("{spawn:?}");
    assert!(dbg.contains("Spawn"));

    const BEARER: &str = "fixture-bearer-71";
    const API_KEY: &str = "custom-key-92";
    let mut server = mockito::Server::new();
    let response = json!({
        "jsonrpc": "2.0", "id": 1,
        "error": {
            "code": -32042,
            "message": format!("initialize denied: bearer={BEARER}, key={API_KEY}"),
            "data": {
                "checks": [{"detail": format!("received {BEARER} and {API_KEY}"), "attempt": 3}],
                "phase": "handshake", "retry": false
            }
        }
    });
    let initialize = server
        .mock("POST", "/mcp")
        .match_header(
            "authorization",
            mockito::Matcher::Exact(format!("Bearer {BEARER}")),
        )
        .match_header("x-api-key", API_KEY)
        .match_body(mockito::Matcher::PartialJson(json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize"
        })))
        .with_status(200)
        .with_header("content-type", "text/event-stream")
        .with_body(format!("data: {response}\n\n"))
        .expect(1)
        .create();
    let Ok(mut client) = McpHttpClient::connect_with_auth_and_headers(
        &format!("{}/mcp", server.url()),
        Some(BEARER),
        Some(&[("x-api-key".into(), API_KEY.into())]),
    ) else {
        panic!("expected valid test credentials");
    };
    let result = client.initialize();
    // Avoid including request headers in a mock mismatch diagnostic.
    assert!(
        initialize.matched(),
        "expected one authenticated initialize"
    );
    let Err(error) = result else {
        panic!("expected initialization to fail");
    };
    let McpError::JsonRpc {
        code,
        message,
        data: Some(data),
    } = &error
    else {
        panic!("expected a JSON-RPC error with data");
    };
    assert_eq!(*code, -32042);
    let expected_message = "initialize denied: bearer=***, key=***";
    assert!(message == expected_message, "incorrectly scrubbed message");
    let expected_data = json!({
        "checks": [{"detail": "received *** and ***", "attempt": 3}],
        "phase": "handshake", "retry": false
    });
    assert!(data == &expected_data, "incorrectly scrubbed error data");
    let display = error.to_string();
    let debug = format!("{error:?}");
    for diagnostic in [&display, &debug] {
        assert!(diagnostic.contains("-32042"));
        assert!(diagnostic.contains(expected_message));
    }
    for text in [display, debug, data.to_string()] {
        assert!(!text.contains(BEARER));
        assert!(!text.contains(API_KEY));
    }
}

#[test]
fn jsonrpc_error_code_preservation() {
    let e = McpError::JsonRpc {
        code: -32001,
        message: "server error".to_string(),
        data: Some(serde_json::json!({"hint": "retry"})),
    };
    match &e {
        McpError::JsonRpc {
            code,
            message,
            data,
        } => {
            assert_eq!(*code, -32001);
            assert_eq!(message, "server error");
            assert_eq!(data, &Some(serde_json::json!({"hint": "retry"})));
        }
        other => panic!("expected JsonRpc, got {other:?}"),
    }
    assert_eq!(e.to_string(), "JSON-RPC error -32001: server error");
    assert!(!e.is_method_not_found());

    let e2 = McpError::json_rpc_error(
        JSONRPC_METHOD_NOT_FOUND,
        "Method not found".to_string(),
        None,
    );
    assert!(e2.is_method_not_found());
    assert_eq!(e2.to_string(), "JSON-RPC error -32601: Method not found");
}

#[test]
fn is_method_not_found_covers_jsonrpc_and_unsupported() {
    assert!(McpError::JsonRpc {
        code: JSONRPC_METHOD_NOT_FOUND,
        message: "x".to_string(),
        data: None,
    }
    .is_method_not_found());

    assert!(McpError::Unsupported {
        method: "tools/list".to_string(),
    }
    .is_method_not_found());

    assert!(!McpError::JsonRpc {
        code: -32603,
        message: "internal".to_string(),
        data: None,
    }
    .is_method_not_found());

    assert!(!McpError::Protocol("bad".to_string()).is_method_not_found());
    assert!(!McpError::Closed.is_method_not_found());
    assert!(!McpError::Transport("x".to_string()).is_method_not_found());
}

#[test]
fn timeout_and_transport_error_variants() {
    let timeout = McpError::Timeout {
        method: "initialize".to_string(),
        timeout: Duration::from_millis(250),
    };
    assert_eq!(
        timeout.to_string(),
        "timed out after 250ms waiting for response to `initialize`"
    );
    match &timeout {
        McpError::Timeout { method, timeout } => {
            assert_eq!(method, "initialize");
            assert_eq!(*timeout, Duration::from_millis(250));
        }
        other => panic!("expected Timeout, got {other:?}"),
    }

    let transport = McpError::Transport("connect refused".to_string());
    assert_eq!(
        transport.to_string(),
        "MCP transport error: connect refused"
    );
    assert!(format!("{transport:?}").contains("Transport"));

    // String-wrapped variants carry no #[source].
    assert!(transport.source().is_none());
}

#[test]
fn spawn_source_preserved_and_non_empty_messages() {
    let io = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "permission denied");
    let e = McpError::Spawn(io);
    assert_eq!(
        e.to_string(),
        "failed to spawn MCP stdio server: permission denied"
    );
    assert!(e.source().is_some());
    assert_eq!(e.source().unwrap().to_string(), "permission denied");

    assert_eq!(
        McpError::Protocol("violation".to_string()).to_string(),
        "MCP protocol violation: violation",
    );
    assert_eq!(
        McpError::Sse("frame".to_string()).to_string(),
        "SSE stream error: frame",
    );
}
