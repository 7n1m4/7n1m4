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
        // Descriptor: bare name, optional description, object-shaped schema.
        let mut schema = Map::new();
        schema.insert(
            "type".to_string(),
            serde_json::json!("object"),
        );
        schema.insert(
            "properties".to_string(),
            serde_json::json!({"path": {"type": "string"}}),
        );
        let desc = McpToolDescriptor {
            name: "read_file".to_string(),
            description: Some("Read a file".to_string()),
            input_schema: schema.clone(),
        };
        assert_eq!(desc.name, "read_file");
        assert_eq!(desc.description.as_deref(), Some("Read a file"));
        assert_eq!(desc.input_schema["type"], serde_json::json!("object"));
        assert_eq!(desc.input_schema["properties"]["path"]["type"], serde_json::json!("string"));
        let bare = McpToolDescriptor { name: "ping".to_string(), description: None, input_schema: Map::new() };
        assert_eq!(bare.description, None);
        assert!(bare.input_schema.is_empty());

        // Result flags / structured content surfaced verbatim (isError is not an error here).
        let err = McpToolResult {
            content: vec![McpToolContent::Text("boom".into())],
            structured_content: Some(serde_json::json!({"code": 42})),
            is_error: true,
        };
        assert!(err.is_error);
        assert_eq!(err.text(), "boom");
        assert_eq!(err.structured_content, Some(serde_json::json!({"code": 42})));

        // Protocol constants consumers rely on.
        assert_eq!(MCP_PROTOCOL_VERSION, "2024-11-05");
        assert_eq!(TOOL_NAME_SEPARATOR, "::");
        assert_eq!(CLIENT_NAME, "airi-mcp");
        assert_eq!(DEFAULT_REQUEST_TIMEOUT, std::time::Duration::from_secs(5));
        let info = McpServerInfo { name: "srv".into(), version: "1.2.3".into() };
        assert_eq!(format!("{}@{}", info.name, info.version), "srv@1.2.3");
    }
}
