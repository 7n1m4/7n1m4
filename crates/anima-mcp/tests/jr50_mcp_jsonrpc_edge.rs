// SPDX-License-Identifier: MIT

//! Edge-case and round-trip tests for JSON-RPC 2.0 envelopes and MCP types.
//!
//! Note: [`JsonRpcRequest`]/[`JsonRpcNotification`] derive `Serialize` only, and
//! the [`crate::types`] structs derive `Debug/Clone/PartialEq` only (no serde
//! derives), so round-trips are asserted at the `serde_json::Value` level or
//! field-by-field against the wire shape rather than via serde deserialize on
//! the source structs themselves.

use anima_jsonrpc::{JsonRpcNotification, JsonRpcRequest};
use anima_mcp::{
    McpError, McpInitializeResult, McpServerInfo, McpToolContent, McpToolDescriptor, McpToolResult,
    MCP_PROTOCOL_VERSION,
};
use serde_json::{json, Value};

#[test]
fn jsonrpc_request_round_trips_method_params_id() {
    let request = JsonRpcRequest::new(42, "tools/list", json!({"text": "hello", "n": 7}));
    let encoded = serde_json::to_string(&request).unwrap();
    let value: Value = serde_json::to_value(&request).unwrap();

    assert_eq!(value["jsonrpc"], "2.0");
    assert_eq!(value["id"], 42);
    assert_eq!(value["method"], "tools/list");
    assert_eq!(value["params"], json!({"text": "hello", "n": 7}));

    // Deserialize back into a generic Value: lossless round-trip of the envelope.
    let back: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(back, value);
    assert_eq!(back["id"], 42);
    assert_eq!(back["method"], "tools/list");
    assert_eq!(back["params"], json!({"text": "hello", "n": 7}));
}

#[test]
fn jsonrpc_notification_has_no_id_and_round_trips() {
    let notification = JsonRpcNotification::new("notifications/initialized", json!({}));
    let encoded = serde_json::to_string(&notification).unwrap();
    let value: Value = serde_json::to_value(&notification).unwrap();

    assert_eq!(value["jsonrpc"], "2.0");
    assert_eq!(value["method"], "notifications/initialized");
    assert!(value.get("id").is_none());

    let back: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(back, value);
    assert!(back.get("id").is_none());
    assert_eq!(back["method"], "notifications/initialized");
}

#[test]
fn jsonrpc_success_and_error_response_round_trip() {
    // Success response: result is returned verbatim.
    let success = json!({"jsonrpc": "2.0", "id": 1, "result": {"ok": true}});
    let result = anima_jsonrpc::response_to_result::<McpError>(&success).unwrap();
    assert_eq!(result, json!({"ok": true}));

    // Missing result defaults to Null.
    let missing = json!({"jsonrpc": "2.0", "id": 2});
    assert_eq!(
        anima_jsonrpc::response_to_result::<McpError>(&missing).unwrap(),
        Value::Null
    );

    // Error response maps to McpError::JsonRpc with code/message/data.
    let error_resp = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "error": {"code": -32601, "message": "method not found", "data": {"method": "bogus"}}
    });
    let err = anima_jsonrpc::response_to_result::<McpError>(&error_resp).unwrap_err();
    assert!(
        matches!(
            err,
            McpError::JsonRpc {
                code: -32601,
                message,
                data: Some(_)
            } if message == "method not found"
        )
    );

    // jsonrpc_error_from tolerates missing fields (code 0, "unknown error", no data).
    let bare = json!({"code": -32600});
    let typed = anima_jsonrpc::jsonrpc_error_from::<McpError>(&bare);
    assert!(
        matches!(
            typed,
            McpError::JsonRpc {
                code: -32600,
                message,
                data: None
            } if message == "unknown error"
        )
    );
}

#[test]
fn invalid_json_returns_parse_error_without_panicking() {
    // Garbage input is a parse error, not a panic.
    let garbage = serde_json::from_str::<Value>("{ not valid json");
    assert!(garbage.is_err());

    // A non-object response is a protocol error, not a panic.
    let non_object = anima_jsonrpc::response_to_result::<McpError>(&json!(42));
    assert!(non_object.is_err());
    assert!(matches!(non_object, Err(McpError::Protocol(_))));

    // Missing error.code still yields a typed error (code 0), no panic.
    let no_code = json!({"jsonrpc": "2.0", "id": 1, "error": {"message": "broken"}});
    let err = anima_jsonrpc::response_to_result::<McpError>(&no_code).unwrap_err();
    assert!(matches!(err, McpError::JsonRpc { code: 0, .. }));
}

#[test]
fn mcp_tool_types_round_trip_json_losslessly() {
    // McpToolDescriptor: name, optional description, input_schema map.
    let mut schema = serde_json::Map::new();
    schema.insert("type".to_string(), json!("object"));
    schema.insert(
        "properties".to_string(),
        json!({"path": {"type": "string"}}),
    );
    let desc = McpToolDescriptor {
        name: "read_file".to_string(),
        description: Some("Read a file".to_string()),
        input_schema: schema.clone(),
    };
    assert_eq!(desc.name, "read_file");
    assert_eq!(desc.description.as_deref(), Some("Read a file"));
    assert_eq!(desc.input_schema["type"], json!("object"));
    assert_eq!(
        desc.input_schema["properties"]["path"]["type"],
        json!("string")
    );

    // McpToolContent: Text and Other (raw preserved verbatim).
    let text = McpToolContent::Text("hello".to_string());
    let other = McpToolContent::Other {
        content_type: "image".to_string(),
        raw: json!({"type": "image", "data": "base64=="}),
    };
    match &text {
        McpToolContent::Text(t) => assert_eq!(t, "hello"),
        _ => panic!("expected Text"),
    }
    match &other {
        McpToolContent::Other { content_type, raw } => {
            assert_eq!(content_type, "image");
            assert_eq!(*raw, json!({"type": "image", "data": "base64=="}));
        }
        _ => panic!("expected Other"),
    }

    // McpToolResult: content blocks, structured_content, is_error.
    let result = McpToolResult {
        content: vec![text, other],
        structured_content: Some(json!({"answer": 42})),
        is_error: true,
    };
    assert_eq!(result.text(), "hello");
    assert_eq!(result.structured_content, Some(json!({"answer": 42})));
    assert!(result.is_error);
    assert_eq!(result.content.len(), 2);

    // McpInitializeResult + McpServerInfo.
    let info = McpServerInfo {
        name: "srv".to_string(),
        version: "1.2.3".to_string(),
    };
    let init = McpInitializeResult {
        protocol_version: MCP_PROTOCOL_VERSION.to_string(),
        capabilities: json!({}),
        server_info: Some(info.clone()),
        raw: json!({"protocolVersion": "2024-11-05"}),
    };
    assert_eq!(init.protocol_version, "2024-11-05");
    assert_eq!(init.capabilities, json!({}));
    assert_eq!(init.server_info.as_ref().unwrap().name, "srv");
    assert_eq!(init.server_info.as_ref().unwrap().version, "1.2.3");
    assert_eq!(init.raw, json!({"protocolVersion": "2024-11-05"}));
    assert_eq!(format!("{}@{}", info.name, info.version), "srv@1.2.3");

    let mut server = mockito::Server::new();
    let url = format!("{}/mcp", server.url());
    let mut client = anima_mcp::McpHttpClient::connect(&url).unwrap();
    let initialized = server
        .mock("POST", "/mcp")
        .match_body(mockito::Matcher::Json(json!({
            "jsonrpc": "2.0", "method": "notifications/initialized", "params": {}
        })))
        .with_status(202)
        .create();
    let mut rpc = |id: u64, method: &str, params: Value, reply: Value| {
        server
            .mock("POST", "/mcp")
            .match_body(mockito::Matcher::Json(json!({
                "jsonrpc": "2.0", "id": id, "method": method, "params": params
            })))
            .with_header("content-type", "application/json")
            .with_body(json!({"jsonrpc": "2.0", "id": id, "result": reply}).to_string())
            .expect(1)
            .create()
    };
    let handshake = json!({
        "protocolVersion": "2024-11-05",
        "serverInfo": {"name": "srv", "version": "1.2.3"},
        "capabilities": {"tools": {"listChanged": false}},
        "vendorMetadata": {"fixture": "embedded-resource"}
    });
    let initialize = rpc(
        1,
        "initialize",
        json!({
            "protocolVersion": "2024-11-05", "capabilities": {},
            "clientInfo": {"name": "airi-mcp", "version": env!("CARGO_PKG_VERSION")}
        }),
        handshake.clone(),
    );
    let parsed = client.initialize().unwrap();
    initialize.assert();
    initialized.assert();
    assert_eq!(parsed.protocol_version, "2024-11-05");
    assert_eq!(parsed.server_info.as_ref(), Some(&info));
    assert_eq!(
        parsed.capabilities,
        json!({"tools": {"listChanged": false}})
    );
    assert_eq!(parsed.raw, handshake);

    let list = rpc(
        2,
        "tools/list",
        json!({}),
        json!({"tools": [{
            "name": "read_file", "description": "Read a file",
            "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}}}
        }]}),
    );
    let tools = client.tools_list().unwrap();
    list.assert();
    assert_eq!(tools, [desc]);

    let resource = json!({
        "type": "resource",
        "resource": {
            "uri": "example://fixture/read", "mimeType": "text/plain",
            "text": "private-in-block"
        },
        "annotations": {"audience": ["user"], "priority": 0.5},
        "vendorMetadata": {"source": "fixture-block", "revision": 7}
    });
    let call = rpc(
        3,
        "tools/call",
        json!({"name": "read_file", "arguments": {"path": "fixture.txt"}}),
        json!({
            "isError": true, "structuredContent": {"answer": 42},
            "content": [
                {"type": "text", "text": "hello"},
                {"type": "image", "data": "base64=="},
                resource,
                {"type": "text", "text": "end"}
            ]
        }),
    );
    let reply = client
        .tools_call(&tools[0].name, json!({"path": "fixture.txt"}))
        .unwrap();
    call.assert();
    let delete = server.mock("DELETE", "/mcp").with_status(204).create();
    client.close();
    delete.assert();

    assert!(reply.is_error);
    assert_eq!(reply.structured_content, Some(json!({"answer": 42})));
    let mut expected = result.content;
    expected.push(McpToolContent::Other {
        content_type: "resource".into(),
        raw: resource,
    });
    expected.push(McpToolContent::Text("end".into()));
    assert_eq!(reply.content, expected);
    assert_eq!(reply.text(), "hello\nend");
}

#[test]
fn empty_and_omitted_optional_params_serialize_cleanly() {
    // Empty params object serializes and round-trips losslessly.
    let empty_params = JsonRpcRequest::new(1, "ping", json!({}));
    let value: Value = serde_json::to_value(&empty_params).unwrap();
    assert_eq!(value["params"], json!({}));
    let back: Value = serde_json::from_str(&serde_json::to_string(&empty_params).unwrap()).unwrap();
    assert_eq!(back["params"], json!({}));

    // McpToolDescriptor with omitted description and empty schema.
    let bare = McpToolDescriptor {
        name: "ping".to_string(),
        description: None,
        input_schema: serde_json::Map::new(),
    };
    assert_eq!(bare.description, None);
    assert!(bare.input_schema.is_empty());

    // McpToolResult with all optionals omitted/empty.
    let minimal = McpToolResult {
        content: vec![],
        structured_content: None,
        is_error: false,
    };
    assert!(minimal.content.is_empty());
    assert!(minimal.structured_content.is_none());
    assert!(!minimal.is_error);
    assert_eq!(minimal.text(), "");

    // Null params value serializes as null without breaking the envelope.
    let null_params = JsonRpcRequest::new(2, "notify", Value::Null);
    let value: Value = serde_json::to_value(&null_params).unwrap();
    assert_eq!(value["params"], Value::Null);
}
