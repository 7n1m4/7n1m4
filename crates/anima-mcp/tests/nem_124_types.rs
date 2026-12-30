// SPDX-License-Identifier: MIT

//! Deterministic integration tests for the public exports of
//! `crates/anima-mcp/src/types.rs`, exercised only through the crate-root
//! re-exports (`anima_mcp::*`).
//!
//! These types carry no `Serialize`/`Deserialize` derives (parsing is manual
//! in `client.rs`), so "serde round-trips" are exercised by constructing the
//! structs from `serde_json::json!` wire-shaped values and asserting the
//! exposed fields match the wire shape. There is no secret masking in
//! `types.rs`, and no malformed-payload rejection (that lives in the client
//! parsers), so those contract points are not applicable here.

use anima_mcp::*;
use serde_json::{json, Map};

#[test]
fn tool_descriptor_round_trip_matches_wire_shape() {
    let mut server = mockito::Server::new();
    let initialize = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION")}
            }
        })))
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "jsonrpc": "2.0", "id": 1,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "files", "version": "1.0"}
                }
            })
            .to_string(),
        )
        .create();
    let initialized = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(json!({
            "jsonrpc": "2.0", "method": "notifications/initialized", "params": {}
        })))
        .with_status(202)
        .create();
    let mut client = McpHttpClient::connect(&format!("{}/mcp", server.url())).unwrap();
    client.initialize().unwrap();
    initialize.assert();
    initialized.assert();

    let list = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}
        })))
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "jsonrpc": "2.0", "id": 2,
                "result": {"tools": [
                    {
                        "name": "read_file", "description": "Read a file",
                        "inputSchema": {
                            "type": "object", "required": ["path"],
                            "properties": {"path": {"type": "string", "minLength": 1}},
                            "additionalProperties": false
                        }
                    },
                    {
                        "name": "inspect_file", "description": "Inspect file metadata",
                        "input_schema": {
                            "type": "object", "required": ["path"],
                            "properties": {"path": {"type": "string", "minLength": 3}}
                        }
                    }
                ]}
            })
            .to_string(),
        )
        .expect(1)
        .create();
    let tools = client.tools_list().unwrap();
    list.assert();
    let delete = server.mock("DELETE", "/mcp").with_status(204).create();
    client.close();
    delete.assert();

    let [desc, inspect] = tools.as_slice() else {
        panic!("expected two tool descriptors, got {tools:?}");
    };

    assert_eq!(desc.name, "read_file");
    assert!(!desc.name.contains(TOOL_NAME_SEPARATOR));
    assert_eq!(desc.description.as_deref(), Some("Read a file"));
    assert_eq!(desc.input_schema["type"], json!("object"));
    assert_eq!(
        desc.input_schema["properties"]["path"]["type"],
        json!("string")
    );
    assert_eq!(desc.input_schema["required"], json!(["path"]));
    assert_eq!(desc.input_schema["properties"]["path"]["minLength"], 1);
    assert_eq!(desc.input_schema["additionalProperties"], false);

    assert_eq!(inspect.name, "inspect_file");
    assert_eq!(
        inspect.description.as_deref(),
        Some("Inspect file metadata")
    );
    assert_eq!(inspect.input_schema["type"], json!("object"));
    assert_eq!(inspect.input_schema["required"], json!(["path"]));
    assert_eq!(inspect.input_schema["properties"]["path"]["type"], "string");
    assert_eq!(inspect.input_schema["properties"]["path"]["minLength"], 3);
    assert!(!inspect.input_schema.contains_key("additionalProperties"));
}

#[test]
fn tool_descriptor_absent_fields_are_empty_and_none() {
    let mut server = mockito::Server::new();
    let initialize = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION")}
            }
        })))
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "jsonrpc": "2.0", "id": 1,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "network", "version": "1.0"}
                }
            })
            .to_string(),
        )
        .create();
    let initialized = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(json!({
            "jsonrpc": "2.0", "method": "notifications/initialized", "params": {}
        })))
        .with_status(202)
        .create();
    let mut client = McpHttpClient::connect(&format!("{}/mcp", server.url())).unwrap();
    client.initialize().unwrap();
    initialize.assert();
    initialized.assert();

    let mut list = |id: u64, tool: serde_json::Value| {
        server
            .mock("POST", "/mcp")
            .match_body(mockito::Matcher::Json(json!({
                "jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {}
            })))
            .with_header("content-type", "application/json")
            .with_body(json!({"jsonrpc": "2.0", "id": id, "result": {"tools": [tool]}}).to_string())
            .expect(1)
            .create()
    };
    let populated = list(
        2,
        json!({
            "name": "ping", "description": "Ping a host",
            "inputSchema": {
                "type": "object", "required": ["host"],
                "properties": {"host": {"type": "string"}}
            }
        }),
    );
    let first = client.tools_list().unwrap();
    let [ping] = first.as_slice() else {
        panic!("expected only the populated ping descriptor, got {first:?}");
    };
    assert_eq!(ping.name, "ping");
    assert_eq!(ping.description.as_deref(), Some("Ping a host"));
    let expected = Map::from_iter([
        ("type".to_owned(), json!("object")),
        ("required".to_owned(), json!(["host"])),
        ("properties".to_owned(), json!({"host": {"type": "string"}})),
    ]);
    assert_eq!(ping.input_schema, expected);

    let name_only = list(3, json!({"name": "ping"}));
    let second = client.tools_list().unwrap();
    populated.assert();
    name_only.assert();
    let delete = server.mock("DELETE", "/mcp").with_status(204).create();
    client.close();
    delete.assert();

    let [desc] = second.as_slice() else {
        panic!("expected only the name-only ping descriptor, got {second:?}");
    };
    assert_eq!(desc.name, "ping");
    assert_eq!(desc.description, None);
    assert!(desc.input_schema.is_empty());
}

#[test]
fn tool_content_text_joins_edges() {
    // Single text block: no separator.
    let single = McpToolResult {
        content: vec![McpToolContent::Text("solo".into())],
        structured_content: None,
        is_error: false,
    };
    assert_eq!(single.text(), "solo");

    // Empty text block still participates in the join (produces a separator).
    let with_empty = McpToolResult {
        content: vec![
            McpToolContent::Text("a\nb".into()),
            McpToolContent::Text(String::new()),
            McpToolContent::Text("c".into()),
        ],
        structured_content: None,
        is_error: false,
    };
    assert_eq!(with_empty.text(), "a\nb\n\nc");

    // Empty content yields empty string.
    assert_eq!(
        McpToolResult {
            content: vec![],
            structured_content: None,
            is_error: false
        }
        .text(),
        ""
    );
}

#[test]
fn tool_content_other_preserves_type_and_raw_verbatim() {
    let mut server = mockito::Server::new();
    let initialize = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION")}
            }
        })))
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "jsonrpc": "2.0", "id": 1,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "gallery", "version": "1.0"}
                }
            })
            .to_string(),
        )
        .create();
    let initialized = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(json!({
            "jsonrpc": "2.0", "method": "notifications/initialized", "params": {}
        })))
        .with_status(202)
        .create();
    let mut client = McpHttpClient::connect(&format!("{}/mcp", server.url())).unwrap();
    client.initialize().unwrap();
    initialize.assert();
    initialized.assert();

    let image = json!({"type": "image", "data": "abc", "mime": "image/png"});
    let untyped = json!({"foo": 1});
    let call = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "preview", "arguments": {"page": 3}}
        })))
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "jsonrpc": "2.0", "id": 2,
                "result": {"content": [
                    {"type": "text", "text": "before"},
                    image,
                    untyped,
                    {"type": "text", "text": "after"}
                ]}
            })
            .to_string(),
        )
        .create();
    let result = client.tools_call("preview", json!({"page": 3})).unwrap();
    call.assert();

    assert_eq!(result.text(), "before\nafter");
    assert_eq!(
        result.content,
        [
            McpToolContent::Text("before".into()),
            McpToolContent::Other {
                content_type: "image".into(),
                raw: image,
            },
            McpToolContent::Other {
                content_type: "unknown".into(),
                raw: untyped,
            },
            McpToolContent::Text("after".into()),
        ]
    );
    let unknown = &result.content[2];
    assert!(single_text_excludes_other(std::slice::from_ref(unknown)));
}

fn single_text_excludes_other(blocks: &[McpToolContent]) -> bool {
    blocks
        .iter()
        .filter_map(|b| match b {
            McpToolContent::Text(t) => Some(t.as_str()),
            McpToolContent::Other { .. } => None,
        })
        .next()
        .is_none()
}

#[test]
fn tool_result_is_error_and_structured_content_surfaced_verbatim() {
    let mut server = mockito::Server::new();
    let initialize = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::PartialJson(json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize"
        })))
        .with_header("content-type", "application/json")
        .with_body(
            json!({
                "jsonrpc": "2.0", "id": 1,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "echo", "version": "1.0"}
                }
            })
            .to_string(),
        )
        .create();
    let initialized = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(json!({
            "jsonrpc": "2.0", "method": "notifications/initialized", "params": {}
        })))
        .with_status(202)
        .create();
    let mut client = McpHttpClient::connect(&format!("{}/mcp", server.url())).unwrap();
    client.initialize().unwrap();
    initialize.assert();
    initialized.assert();
    let mut call = |id: u64, result: serde_json::Value| {
        let reply = server
            .mock("POST", "/mcp")
            .match_body(mockito::Matcher::PartialJson(json!({
                "id": id, "method": "tools/call", "params": {"name": "echo"}
            })))
            .with_header("content-type", "application/json")
            .with_body(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string())
            .create();
        let response = client.tools_call("echo", json!({}));
        reply.assert();
        response
    };

    let err = call(
        2,
        json!({
            "content": [{"type": "text", "text": "boom"}],
            "structuredContent": {"code": 42, "detail": "x"},
            "isError": true
        }),
    )
    .expect("tool failure must be a successful transport result");

    assert!(err.is_error);
    assert_eq!(err.text(), "boom");
    assert_eq!(
        err.structured_content,
        Some(json!({"code": 42, "detail": "x"}))
    );

    let ok = call(3, json!({"content": [{"type": "text", "text": "hi"}]}))
        .expect("second tool call must succeed");
    assert_eq!(ok.text(), "hi");
    assert!(!ok.is_error);
    assert_eq!(ok.structured_content, None);
}

#[test]
fn mcp_constants_server_info_and_initialize_result() {
    assert_eq!(MCP_PROTOCOL_VERSION, "2024-11-05");
    assert_eq!(TOOL_NAME_SEPARATOR, "::");
    assert_eq!(CLIENT_NAME, "airi-mcp");
    assert_eq!(DEFAULT_REQUEST_TIMEOUT, std::time::Duration::from_secs(5));

    let info = McpServerInfo {
        name: "srv".into(),
        version: "1.2.3".into(),
    };
    assert_eq!(format!("{}@{}", info.name, info.version), "srv@1.2.3");

    let init = McpInitializeResult {
        protocol_version: MCP_PROTOCOL_VERSION.to_string(),
        capabilities: json!({}),
        server_info: Some(info.clone()),
        raw: json!({"protocolVersion": "2024-11-05"}),
    };
    assert_eq!(init.protocol_version, MCP_PROTOCOL_VERSION);
    assert_eq!(init.server_info.unwrap(), info);
    assert_eq!(init.raw, json!({"protocolVersion": "2024-11-05"}));

    // server_info absent is a valid initialize result.
    let no_info = McpInitializeResult {
        protocol_version: MCP_PROTOCOL_VERSION.to_string(),
        capabilities: json!({}),
        server_info: None,
        raw: json!({}),
    };
    assert_eq!(no_info.server_info, None);

    for (expected_info, raw) in [
        (
            Some(info),
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {"tools": {"listChanged": true}},
                "serverInfo": {"name": "srv", "version": "1.2.3"}
            }),
        ),
        (
            None,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {"resources": {"subscribe": false}}
            }),
        ),
    ] {
        let mut server = mockito::Server::new();
        let initialize = server
            .mock("POST", "/mcp")
            .match_body(mockito::Matcher::Json(json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {"name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION")}
                }
            })))
            .with_header("content-type", "application/json")
            .with_header("mcp-session-id", "negotiated")
            .with_body(json!({"jsonrpc": "2.0", "id": 1, "result": raw}).to_string())
            .create();
        let initialized = server
            .mock("POST", "/mcp")
            .match_header("mcp-session-id", "negotiated")
            .match_body(mockito::Matcher::Json(json!({
                "jsonrpc": "2.0", "method": "notifications/initialized", "params": {}
            })))
            .with_status(202)
            .create();
        let mut client = McpHttpClient::connect(&format!("{}/mcp", server.url())).unwrap();
        let parsed = client.initialize().expect("initialize MCP client");
        initialize.assert();
        initialized.assert();
        client.close();
        assert_eq!(parsed.protocol_version, MCP_PROTOCOL_VERSION);
        assert_eq!(parsed.server_info, expected_info);
        assert_eq!(parsed.capabilities, raw["capabilities"]);
        assert_eq!(parsed.raw, raw);
    }
}
