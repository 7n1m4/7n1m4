// SPDX-License-Identifier: MIT

//! MCP-specific result parsing. The shared JSON-RPC 2.0 envelope
//! (requests, notifications, `encode_line`, `normalize_response_id`,
//! `response_to_result`, `-32601` mapping) lives in `anima-jsonrpc`.

use serde_json::{Map, Value};

/// Parses a `tools/list` result object. Accepts both `inputSchema` (spec,
/// camelCase) and `input_schema` as aliases, mirroring the renderer bridge
/// which consumes `inputSchema` while some servers emit snake_case.
pub(crate) fn parse_tools_list(result: &Value) -> Vec<crate::types::McpToolDescriptor> {
    let tools = result
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    tools.into_iter().filter_map(parse_tool).collect()
}

fn parse_tool(tool: Value) -> Option<crate::types::McpToolDescriptor> {
    let name = tool.get("name")?.as_str()?.to_string();
    let description = tool
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_string);
    let schema_value = tool
        .get("inputSchema")
        .or_else(|| tool.get("input_schema"))
        .cloned();
    let input_schema = match schema_value {
        Some(Value::Object(map)) => map,
        Some(_) => Map::new(),
        None => Map::new(),
    };
    Some(crate::types::McpToolDescriptor {
        name,
        description,
        input_schema,
    })
}

/// Parses a `tools/call` result object into an [`crate::types::McpToolResult`].
pub(crate) fn parse_tool_result(result: &Value) -> crate::types::McpToolResult {
    use crate::types::{McpToolContent, McpToolResult};

    let content = result
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .map(|block| {
                    let block_type = block
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    if block_type == "text" {
                        McpToolContent::Text(
                            block
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        )
                    } else {
                        McpToolContent::Other {
                            content_type: block_type.to_string(),
                            raw: block.clone(),
                        }
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let structured_content = result
        .get("structuredContent")
        .or_else(|| result.get("structured_content"))
        .filter(|v| v.is_object())
        .cloned();

    let is_error = result
        .get("isError")
        .or_else(|| result.get("is_error"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    McpToolResult {
        content,
        structured_content,
        is_error,
    }
}

/// Builds the `params` object for the `initialize` request.
pub(crate) fn initialize_params(client_name: &str, client_version: &str) -> Value {
    serde_json::json!({
        "protocolVersion": crate::types::MCP_PROTOCOL_VERSION,
        "capabilities": {},
        "clientInfo": {
            "name": client_name,
            "version": client_version,
        },
    })
}

/// Parses the `result` object of the `initialize` response.
pub(crate) fn parse_initialize_result(result: &Value) -> crate::types::McpInitializeResult {
    use crate::types::{McpInitializeResult, McpServerInfo};

    let protocol_version = result
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let capabilities = result.get("capabilities").cloned().unwrap_or(Value::Null);
    let server_info = result.get("serverInfo").and_then(|info| {
        let name = info.get("name").and_then(Value::as_str)?;
        let version = info
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Some(McpServerInfo {
            name: name.to_string(),
            version: version.to_string(),
        })
    });

    McpInitializeResult {
        protocol_version,
        capabilities,
        server_info,
        raw: result.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn initialize_params_shape_matches_spec() {
        let params = initialize_params("airi-mcp", "0.1.0");
        assert_eq!(params["protocolVersion"], "2024-11-05");
        assert_eq!(params["capabilities"], json!({}));
        assert_eq!(params["clientInfo"]["name"], "airi-mcp");
        assert_eq!(params["clientInfo"]["version"], "0.1.0");
    }

    #[test]
    fn parse_initialize_result_extracts_fields() {
        let result = json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "mock", "version": "1.2.3"}
        });
        let parsed = parse_initialize_result(&result);
        assert_eq!(parsed.protocol_version, "2024-11-05");
        assert_eq!(parsed.server_info.as_ref().unwrap().name, "mock");
        assert_eq!(parsed.server_info.unwrap().version, "1.2.3");
        assert_eq!(parsed.capabilities["tools"]["listChanged"], false);
    }

    #[test]
    fn parse_tools_list_accepts_input_schema_alias() {
        let result = json!({
            "tools": [
                {
                    "name": "echo",
                    "description": "Echoes text",
                    "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}
                },
                {
                    "name": "sum",
                    "input_schema": {"type": "object", "properties": {}}
                },
                {
                    "name": "noschema"
                },
                {
                    "name": "badschema",
                    "inputSchema": "not-an-object"
                }
            ]
        });
        let tools = parse_tools_list(&result);
        assert_eq!(tools.len(), 4);
        assert_eq!(tools[0].name, "echo");
        assert_eq!(tools[0].description.as_deref(), Some("Echoes text"));
        assert_eq!(
            tools[0].input_schema["properties"]["text"]["type"],
            "string"
        );
        assert_eq!(tools[1].input_schema["type"], "object");
        assert_eq!(tools[1].description, None);
        assert_eq!(tools[2].input_schema, Map::new());
        assert_eq!(tools[3].input_schema, Map::new());
    }

    #[test]
    fn parse_tools_list_skips_entries_without_names() {
        let result = json!({"tools": [{"description": "no name"}, {"name": "ok"}]});
        let tools = parse_tools_list(&result);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "ok");
    }

    #[test]
    fn parse_tools_list_mixing_malformed_and_valid_entries_skips_malformed() {
        let result = json!({
            "tools": [
                null,
                "not-an-object",
                {"name": 42},
                {"name": "first", "inputSchema": {"type": "object"}},
                {"description": "missing name"},
                {"name": null},
                {"name": "second"}
            ]
        });
        let tools = parse_tools_list(&result);
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "first");
        assert_eq!(tools[0].input_schema["type"], "object");
        assert_eq!(tools[1].name, "second");
    }

    #[test]
    fn parse_tools_list_defaults_to_empty() {
        assert_eq!(parse_tools_list(&json!({})), vec![]);
        assert_eq!(parse_tools_list(&json!({"tools": "nope"})), vec![]);
    }

    #[test]
    fn parse_tool_result_maps_text_blocks_and_flags() {
        let result = json!({
            "content": [
                {"type": "text", "text": "hello"},
                {"type": "image", "data": "base64=="},
                {"type": "text", "text": "world"}
            ],
            "structuredContent": {"answer": 42},
            "isError": true
        });
        let parsed = parse_tool_result(&result);
        assert_eq!(parsed.text(), "hello\nworld");
        assert_eq!(parsed.structured_content, Some(json!({"answer": 42})));
        assert!(parsed.is_error);
        assert_eq!(parsed.content.len(), 3);
    }

    #[test]
    fn multi_item_error_tool_result() {
        use crate::types::McpToolContent;

        let result = json!({
            "content": [
                {"type": "text", "text": "A"},
                {"type": "image", "data": "B"}
            ],
            "isError": true
        });
        let parsed = parse_tool_result(&result);
        assert_eq!(
            parsed.content,
            vec![
                McpToolContent::Text("A".to_string()),
                McpToolContent::Other {
                    content_type: "image".to_string(),
                    raw: json!({"type": "image", "data": "B"}),
                },
            ]
        );
        assert_eq!(parsed.text(), "A");
        assert!(parsed.is_error);
        assert_eq!(parsed.structured_content, None);
    }

    #[test]
    fn parse_tool_result_defaults_for_minimal_response() {
        let parsed = parse_tool_result(&json!({}));
        assert!(parsed.content.is_empty());
        assert!(parsed.structured_content.is_none());
        assert!(!parsed.is_error);
        assert_eq!(parsed.text(), "");
    }
}

#[cfg(test)]
mod tdd_w110_tests {
    use super::*;
    use crate::types::McpToolContent;
    use serde_json::json;

    #[test]
    fn w110_input_schema_camel_wins_and_null_tools_empty() {
        let tools = parse_tools_list(&json!({"tools": [
            {"name": "both", "inputSchema": {"which": "camel"}, "input_schema": {"which": "snake"}},
            {"name": "arrschema", "inputSchema": [1, 2]}
        ]}));
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].input_schema["which"], "camel");
        assert!(tools[1].input_schema.is_empty());
        assert!(parse_tools_list(&json!({"tools": null})).is_empty());
        assert!(parse_tools_list(&Value::Null).is_empty());
    }

    #[test]
    fn w110_tool_result_snake_aliases_and_filtered_structured() {
        let parsed = parse_tool_result(&json!({
            "content": "not-an-array",
            "structured_content": {"k": 1},
            "is_error": true
        }));
        assert!(parsed.content.is_empty());
        assert_eq!(parsed.structured_content, Some(json!({"k": 1})));
        assert!(parsed.is_error);
        // Non-object structuredContent is dropped; non-bool is_error defaults false.
        let bad = parse_tool_result(&json!({"structuredContent": [1], "isError": "yes"}));
        assert_eq!(bad.structured_content, None);
        assert!(!bad.is_error);
    }

    #[test]
    fn w110_tool_result_unknown_and_textless_blocks() {
        let parsed = parse_tool_result(&json!({"content": [
            {"text": "no type here"},
            {"type": "text"},
            {"type": "text", "text": 42}
        ]}));
        assert_eq!(parsed.content.len(), 3);
        match &parsed.content[0] {
            McpToolContent::Other { content_type, raw } => {
                assert_eq!(content_type, "unknown");
                assert_eq!(raw["text"], "no type here");
            }
            other => panic!("expected Other, got {other:?}"),
        }
        assert_eq!(parsed.content[1], McpToolContent::Text(String::new()));
        assert_eq!(parsed.content[2], McpToolContent::Text(String::new()));
    }

    #[test]
    fn w110_initialize_params_exact_shape() {
        let params = initialize_params("me", "9");
        assert_eq!(
            params,
            json!({
                "protocolVersion": crate::types::MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "me", "version": "9"}
            })
        );
    }

    #[test]
    fn w110_parse_initialize_result_missing_and_partial_fields() {
        let empty = parse_initialize_result(&json!({}));
        assert_eq!(empty.protocol_version, "");
        assert_eq!(empty.capabilities, Value::Null);
        assert!(empty.server_info.is_none());
        assert_eq!(empty.raw, json!({}));

        let partial = parse_initialize_result(&json!({
            "protocolVersion": 2024,
            "serverInfo": {"version": "2.0"}
        }));
        assert_eq!(partial.protocol_version, "");
        assert!(partial.server_info.is_none());

        let no_version = parse_initialize_result(&json!({
            "protocolVersion": "v1",
            "serverInfo": {"name": "svc"}
        }));
        let info = no_version.server_info.unwrap();
        assert_eq!(info.name, "svc");
        assert_eq!(info.version, "");
    }
}
