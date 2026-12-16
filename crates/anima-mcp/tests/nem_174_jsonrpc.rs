// SPDX-License-Identifier: MIT

//! Deterministic edge-case integration tests for `crates/anima-mcp/src/jsonrpc.rs`.
//!
//! The parsers in `jsonrpc.rs` are `pub(crate)`, so this test includes the
//! module via `#[path = "../src/jsonrpc.rs"]` and re-exports the types it
//! references (`crate::types::*` and `crate::types::MCP_PROTOCOL_VERSION`)
//! through the public `anima_mcp` re-exports. No `#[allow(...)]` is used.

mod types {
    pub use anima_mcp::{
        McpInitializeResult, McpServerInfo, McpToolContent, McpToolDescriptor, McpToolResult,
    };
    pub use anima_mcp::MCP_PROTOCOL_VERSION;
}

#[path = "../src/jsonrpc.rs"]
mod jsonrpc;

use jsonrpc::{initialize_params, parse_initialize_result, parse_tool_result, parse_tools_list};
use types::MCP_PROTOCOL_VERSION;
use serde_json::json;

#[test]
fn parse_tools_list_input_schema_null_defaults_empty_map() {
    let result = json!({
        "tools": [
            {"name": "n", "inputSchema": null}
        ]
    });
    let tools = parse_tools_list(&result);
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].input_schema, serde_json::Map::new());
}

#[test]
fn parse_tools_list_description_non_string_is_none() {
    let result = json!({
        "tools": [
            {"name": "n", "description": 42}
        ]
    });
    let tools = parse_tools_list(&result);
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].description, None);
}

#[test]
fn parse_tools_list_tools_scalar_returns_empty() {
    for tools in [json!("nope"), json!(42), json!(true)] {
        let result = json!({"tools": tools});
        assert!(parse_tools_list(&result).is_empty());
    }
}

#[test]
fn parse_tool_result_content_null_defaults_empty() {
    let parsed = parse_tool_result(&json!({"content": null}));
    assert!(parsed.content.is_empty());
    assert_eq!(parsed.text(), "");
}

#[test]
fn parse_tool_result_structured_content_null_is_none() {
    let parsed = parse_tool_result(&json!({"structuredContent": null}));
    assert_eq!(parsed.structured_content, None);
}

#[test]
fn parse_tool_result_is_error_null_defaults_false() {
    let parsed = parse_tool_result(&json!({"isError": null}));
    assert!(!parsed.is_error);
}

#[test]
fn parse_tool_result_text_only_other_blocks_returns_empty() {
    let parsed = parse_tool_result(&json!({
        "content": [
            {"type": "image", "data": "abc"},
            {"type": "resource", "uri": "file:///x"}
        ]
    }));
    assert_eq!(parsed.text(), "");
    assert_eq!(parsed.content.len(), 2);
}

#[test]
fn initialize_params_empty_name_and_version() {
    let params = initialize_params("", "");
    assert_eq!(params["protocolVersion"], MCP_PROTOCOL_VERSION);
    assert_eq!(params["capabilities"], json!({}));
    assert_eq!(params["clientInfo"]["name"], "");
    assert_eq!(params["clientInfo"]["version"], "");
}

#[test]
fn parse_initialize_result_server_info_non_object_is_none() {
    let null_info = parse_initialize_result(&json!({"serverInfo": null}));
    assert!(null_info.server_info.is_none());

    let string_info = parse_initialize_result(&json!({"serverInfo": "not-an-object"}));
    assert!(string_info.server_info.is_none());
}

#[test]
fn parse_initialize_result_capabilities_passed_verbatim() {
    let parsed = parse_initialize_result(&json!({"capabilities": "not-an-object"}));
    assert_eq!(parsed.capabilities, json!("not-an-object"));
}
