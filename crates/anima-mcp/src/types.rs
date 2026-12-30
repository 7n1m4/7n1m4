// SPDX-License-Identifier: MIT

//! Public value types exchanged with an MCP server.
//!
//! These mirror, in struct form, the deleted renderer-side types in
//! `packages/stage-ui/src/stores/mcp-tool-bridge.ts` (web-death C3,
//! `f40c2d277`):
//! [`McpToolDescriptor`] matches `McpToolDescriptor`, and the structured
//! payload of a `tools/call` response is broken into [`McpToolResult`] /
//! [`McpToolContent`] matching `McpCallToolResult`.

use serde_json::{Map, Value};

/// JSON-RPC protocol revision this client speaks to the server.
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Separator used by the Electron implementation to qualify a tool name with
/// its server name (`server::tool`). Not used by the wire format — the wire
/// always carries the bare tool name — but documented here so the port has a
/// single obvious reference point.
pub const TOOL_NAME_SEPARATOR: &str = "::";

/// Default per-request timeout, matching the mission spec (5 s). The Electron
/// implementation used 10 s (`mcpRequestTimeoutMsec`) with a 15 s ceiling; the
/// Rust client uses a single 5 s default and lets callers override it via
/// [`crate::McpStdioClient::set_timeout`].
pub const DEFAULT_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Identity of the client sent in the `initialize` handshake, matching the
/// Electron client's `Client({ name, version })` shape.
pub const CLIENT_NAME: &str = "airi-mcp";

/// Result of the `initialize` handshake.
#[derive(Debug, Clone, PartialEq)]
pub struct McpInitializeResult {
    /// Protocol version reported by the server (usually `"2024-11-05"`, but
    /// never validated against [`MCP_PROTOCOL_VERSION`] by this client).
    pub protocol_version: String,
    /// Server capabilities, verbatim from the `initialize` result.
    pub capabilities: Value,
    /// Optional server identity (`serverInfo`).
    pub server_info: Option<McpServerInfo>,
    /// The raw `result` object, for callers that need fields this struct
    /// does not model.
    pub raw: Value,
}

/// Identity of the server from the `initialize` handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerInfo {
    /// Server name, e.g. `serverInfo.name`.
    pub name: String,
    /// Server version, e.g. `serverInfo.version`.
    pub version: String,
}

/// A tool advertised by the server's `tools/list` response.
///
/// Note the field name: the wire key is `inputSchema` (camelCase, per the MCP
/// spec) or the non-standard `input_schema` alias; both are accepted during
/// parsing and this struct exposes the normalised `input_schema`.
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolDescriptor {
    /// Bare tool name as reported by the server (no `server::` prefix).
    pub name: String,
    /// Optional human-readable description.
    pub description: Option<String>,
    /// JSON Schema object describing the tool's arguments. Empty when the
    /// server omitted it or sent a non-object schema.
    pub input_schema: Map<String, Value>,
}

/// One content block from a `tools/call` result.
#[derive(Debug, Clone, PartialEq)]
pub enum McpToolContent {
    /// A `{ "type": "text", "text": "…" }` block.
    Text(String),
    /// Any other content block (`image`, `resource`, …), kept verbatim.
    Other {
        /// The value of the block's `type` field, or `"unknown"` when absent.
        content_type: String,
        /// The full content block object.
        raw: Value,
    },
}

/// Structured result of `tools/call`.
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolResult {
    /// The `content` array, normalised into typed blocks. Text blocks are
    /// turned into [`McpToolContent::Text`]; everything else is preserved in
    /// [`McpToolContent::Other`].
    pub content: Vec<McpToolContent>,
    /// The optional `structuredContent` object, when the server sent one and
    /// it is a JSON object.
    pub structured_content: Option<Value>,
    /// The optional `isError` flag. MCP uses this to signal a tool-level
    /// failure *without* a JSON-RPC error; this client does not retry or
    /// error out on it — it is surfaced to the caller verbatim.
    pub is_error: bool,
}

impl McpToolResult {
    /// Concatenates all [`McpToolContent::Text`] blocks with `\n` separators.
    /// This is the quickest way to render a text tool result for an LLM or a
    /// log line.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| match block {
                McpToolContent::Text(text) => Some(text.as_str()),
                McpToolContent::Other { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tdd_w109_tests {
    use super::*;

    fn result(content: Vec<McpToolContent>) -> McpToolResult {
        McpToolResult {
            content,
            structured_content: None,
            is_error: false,
        }
    }

    #[test]
    fn text_joins_multiple_text_blocks_with_newline() {
        let r = result(vec![
            McpToolContent::Text("hello".into()),
            McpToolContent::Text("world".into()),
        ]);
        assert_eq!(r.text(), "hello\nworld");
    }

    #[test]
    fn text_filters_out_non_text_blocks() {
        let r = result(vec![
            McpToolContent::Text("first".into()),
            McpToolContent::Other {
                content_type: "image".into(),
                raw: serde_json::json!({"type": "image", "data": "abc"}),
            },
            McpToolContent::Text("last".into()),
            McpToolContent::Other {
                content_type: "unknown".into(),
                raw: serde_json::json!({"foo": 1}),
            },
        ]);
        assert_eq!(r.text(), "first\nlast");
        // Non-text payloads retained verbatim alongside.
        assert_eq!(r.content.len(), 4);
    }

    #[test]
    fn text_empty_content_is_empty_string() {
        assert_eq!(result(vec![]).text(), "");
    }

    #[test]
    fn text_only_non_text_blocks_is_empty_and_single_text_has_no_separator() {
        let only_other = result(vec![McpToolContent::Other {
            content_type: "resource".into(),
            raw: serde_json::json!({"type": "resource", "uri": "file:///x"}),
        }]);
        assert_eq!(only_other.text(), "");
        let single = result(vec![McpToolContent::Text("solo".into())]);
        assert_eq!(single.text(), "solo");
    }

    #[test]
    fn text_preserves_embedded_newlines_and_empty_text_blocks() {
        // Empty string block still participates in join (produces a separator).
        let r = result(vec![
            McpToolContent::Text("a\nb".into()),
            McpToolContent::Text(String::new()),
            McpToolContent::Text("c".into()),
        ]);
        assert_eq!(r.text(), "a\nb\n\nc");
    }

    #[test]
    fn descriptor_and_result_fields_match_wire_shapes_and_constants() {
        use serde_json::json;

        let mut server = mockito::Server::new();
        let mut client = crate::McpHttpClient::connect(&format!("{}/mcp", server.url())).unwrap();
        let initialized = server
            .mock("POST", "/mcp")
            .match_body(mockito::Matcher::Json(json!({
                "jsonrpc": "2.0", "method": "notifications/initialized", "params": {}
            })))
            .with_status(202)
            .create();
        let mut rpc = |id: u64, method: &str, params: Value, result: Value| {
            server
                .mock("POST", "/mcp")
                .match_body(mockito::Matcher::Json(json!({
                    "jsonrpc": "2.0", "id": id, "method": method, "params": params
                })))
                .with_header("content-type", "application/json")
                .with_body(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string())
                .expect(1)
                .create()
        };
        let initialize = rpc(
            1,
            "initialize",
            json!({
                "protocolVersion": "2024-11-05", "capabilities": {},
                "clientInfo": {"name": "airi-mcp", "version": env!("CARGO_PKG_VERSION")}
            }),
            json!({
                "protocolVersion": "2024-11-05", "capabilities": {"tools": {}},
                "serverInfo": {"name": "srv", "version": "1.2.3"}
            }),
        );
        let init = client.initialize().unwrap();
        initialize.assert();
        initialized.assert();
        assert_eq!(init.protocol_version, MCP_PROTOCOL_VERSION);
        assert_eq!(init.capabilities, json!({"tools": {}}));
        let info = init.server_info.unwrap();
        assert_eq!(format!("{}@{}", info.name, info.version), "srv@1.2.3");

        let list = rpc(
            2,
            "tools/list",
            json!({}),
            json!({"tools": [
                {
                    "name": "read_file", "description": "Read a file",
                    "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}}},
                    "input_schema": {"type": "object", "properties": {"path": {"type": "integer"}}}
                },
                {"name": "ping"}
            ]}),
        );
        let tools = client.tools_list().unwrap();
        list.assert();
        let [desc, bare] = tools.as_slice() else {
            panic!("expected read_file followed by ping, got {tools:?}");
        };
        assert_eq!(desc.name, "read_file");
        assert_eq!(desc.description.as_deref(), Some("Read a file"));
        assert_eq!(desc.input_schema["type"], serde_json::json!("object"));
        assert_eq!(
            desc.input_schema["properties"]["path"]["type"],
            serde_json::json!("string")
        );
        assert_eq!(bare.name, "ping");
        assert_eq!(bare.description, None);
        assert!(bare.input_schema.is_empty());

        let read = rpc(
            3,
            "tools/call",
            json!({"name": "read_file", "arguments": {"path": "notes.txt"}}),
            json!({
                "content": [{"type": "text", "text": "boom"}],
                "structuredContent": {"code": 42}, "isError": true,
                "structured_content": {"code": 0}, "is_error": false
            }),
        );
        let err = client
            .tools_call(&desc.name, json!({"path": "notes.txt"}))
            .unwrap();
        read.assert();
        assert!(err.is_error);
        assert_eq!(err.content, [McpToolContent::Text("boom".into())]);
        assert_eq!(err.text(), "boom");
        assert_eq!(
            err.structured_content,
            Some(serde_json::json!({"code": 42}))
        );

        let ping = rpc(
            4,
            "tools/call",
            json!({"name": "ping", "arguments": {}}),
            json!({
                "content": [{"type": "text", "text": "pong"}, {"type": "text", "text": "ready"}],
                "structuredContent": {"online": true}, "isError": false,
                "structured_content": {"online": false}, "is_error": true
            }),
        );
        let ok = client.tools_call(&bare.name, json!({})).unwrap();
        ping.assert();
        assert!(!ok.is_error);
        assert_eq!(ok.structured_content, Some(json!({"online": true})));
        assert_eq!(
            ok.content,
            [
                McpToolContent::Text("pong".into()),
                McpToolContent::Text("ready".into())
            ]
        );
        assert_eq!(ok.text(), "pong\nready");

        let delete = server.mock("DELETE", "/mcp").with_status(204).create();
        client.close();
        delete.assert();

        // Protocol constants consumers rely on.
        assert_eq!(MCP_PROTOCOL_VERSION, "2024-11-05");
        assert_eq!(TOOL_NAME_SEPARATOR, "::");
        assert_eq!(CLIENT_NAME, "airi-mcp");
        assert_eq!(DEFAULT_REQUEST_TIMEOUT, std::time::Duration::from_secs(5));
    }
}
