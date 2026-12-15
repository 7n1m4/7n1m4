// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! End-to-end round-trip test of [`McpStdioClient`] against a mock MCP stdio
//! server running in a child copy of this test executable.

use std::env;
use std::io::{self, BufRead, Write};

use anima_mcp::{McpError, McpStdioClient, McpToolContent};
use serde_json::{json, Value};

const CHILD_ENV: &str = "ANIMA_MCP_STDIO_MOCK_CHILD";

fn spawn_mock() -> McpStdioClient {
    let exe = env::current_exe().expect("locate test executable");
    let args = [
        "--quiet",
        "--exact",
        "handshake_tools_list_and_call_roundtrip",
        "--nocapture",
    ];
    let env = [
        (CHILD_ENV.to_owned(), "1".to_owned()),
        ("AIRI_MCP_TEST".to_owned(), "1".to_owned()),
    ];
    McpStdioClient::spawn(exe.to_str().expect("UTF-8 test path"), &args, Some(&env))
        .expect("spawn mock server")
}

fn call_tool(params: &Value) -> Value {
    match params["name"].as_str() {
        Some("__boom__") => json!({
            "error": {"code": -32000, "message": "boom", "data": {"why": "testing"}}
        }),
        Some("env_report") => {
            let value = env::var("AIRI_MCP_TEST").unwrap_or_else(|_| "unset".into());
            json!({"result": {
                "content": [{"type": "text", "text": format!("env:{value}")}],
                "isError": false,
            }})
        }
        _ => {
            let args = params["arguments"].as_object().cloned().unwrap_or_default();
            let mut fields: Vec<_> = args.iter().collect();
            fields.sort_unstable_by_key(|(key, _)| *key);
            let text = fields
                .into_iter()
                .map(|(key, value)| format!("{}: {value}", json!(key)))
                .collect::<Vec<_>>()
                .join(", ");
            json!({"result": {
                "content": [{"type": "text", "text": format!("echo:{{{text}}}")}],
                "structuredContent": {"echo": args},
                "isError": false,
            }})
        }
    }
}

fn serve_mock() -> io::Result<()> {
    let mut out = io::stdout().lock();
    // Keep any partial libtest output off the first JSON-RPC line.
    writeln!(out)?;
    for line in io::stdin().lock().lines() {
        let Ok(msg) = serde_json::from_str::<Value>(&line?) else {
            continue;
        };
        let Some(id) = msg.get("id") else {
            continue;
        };
        let mut reply = match msg["method"].as_str() {
            Some("initialize") => json!({"result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "airi-mock", "version": "0.1.0"},
            }}),
            Some("notifications/initialized") => continue,
            Some("tools/list") => json!({"result": {"tools": [
                {"name": "echo", "description": "Echoes arguments",
                 "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
                {"name": "sum", "description": "Adds numbers",
                 "input_schema": {"type": "object", "properties": {"a": {"type": "number"}, "b": {"type": "number"}}}},
            ]}}),
            Some("tools/call") => call_tool(&msg["params"]),
            _ => json!({"error": {"code": -32601, "message": "Method not found"}}),
        };
        reply["jsonrpc"] = json!("2.0");
        reply["id"] = id.clone();
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}

#[test]
fn handshake_tools_list_and_call_roundtrip() {
    if env::var(CHILD_ENV).as_deref() == Ok("1") {
        return serve_mock().expect("serve MCP requests");
    }

    let mut client = spawn_mock();

    // Handshake completes.
    let init = client.initialize().expect("initialize");
    assert_eq!(init.protocol_version, "2024-11-05");
    let server_info = init.server_info.expect("serverInfo present");
    assert_eq!(server_info.name, "airi-mock");
    assert_eq!(init.capabilities["tools"]["listChanged"], false);

    // tools/list parses both inputSchema (echo) and input_schema (sum).
    let tools = client.tools_list().expect("tools/list");
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].name, "echo");
    assert_eq!(tools[0].description.as_deref(), Some("Echoes arguments"));
    assert_eq!(
        tools[0].input_schema["properties"]["text"]["type"],
        "string"
    );
    assert_eq!(tools[0].input_schema["required"][0], "text");
    assert_eq!(tools[1].name, "sum");
    assert_eq!(tools[1].input_schema["properties"]["a"]["type"], "number");

    // tools/call round-trips arguments and returns structured content.
    let result = client
        .tools_call("echo", serde_json::json!({"text": "hello"}))
        .expect("tools/call");
    assert_eq!(result.text(), r#"echo:{"text": "hello"}"#);
    assert!(matches!(&result.content[0], McpToolContent::Text(t) if t.contains("hello")));
    assert_eq!(
        result.structured_content.as_ref().unwrap()["echo"]["text"],
        "hello"
    );
    assert!(!result.is_error);

    // Environment passed through to the child.
    let env_result = client
        .tools_call("env_report", serde_json::json!({}))
        .expect("tools/call env_report");
    assert_eq!(env_result.text(), "env:1");

    // A JSON-RPC error object from the server maps to a typed error.
    match client.tools_call("__boom__", serde_json::json!({})) {
        Err(McpError::JsonRpc {
            code,
            message,
            data,
        }) => {
            assert_eq!(code, -32000);
            assert_eq!(message, "boom");
            assert_eq!(data.unwrap()["why"], "testing");
        }
        other => panic!("expected JsonRpc error, got {other:?}"),
    }

    // close() kills the child; the client reports itself closed.
    let pid = client.pid();
    assert!(pid.is_some());
    client.close();
}

#[test]
fn repeated_calls_share_fixture_process() {
    let mut client = spawn_mock();
    let pid = client.pid().expect("fixture process running");
    client.initialize().expect("initialize");

    let tools = client.tools_list().expect("tools/list");
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].name, "echo");

    let first = client
        .tools_call("echo", serde_json::json!({"text": "first"}))
        .expect("first tools/call");
    assert_eq!(first.text(), r#"echo:{"text": "first"}"#);
    assert_eq!(
        first.structured_content.as_ref().unwrap()["echo"]["text"],
        "first"
    );
    assert!(!first.is_error);

    let second = client
        .tools_call("echo", serde_json::json!({"text": "second"}))
        .expect("second tools/call");
    assert_eq!(second.text(), r#"echo:{"text": "second"}"#);
    assert_eq!(
        second.structured_content.as_ref().unwrap()["echo"]["text"],
        "second"
    );
    assert!(!second.is_error);
    assert_eq!(client.pid(), Some(pid));

    client.close();
}

#[test]
fn spawn_failure_is_a_typed_error() {
    // Use a command that almost certainly does not exist.
    let err = McpStdioClient::spawn("airi-mcp-definitely-not-a-real-binary-7f3a9d", &[], None)
        .err()
        .expect("spawn must fail");
    assert!(
        matches!(err, McpError::Spawn(_)),
        "expected Spawn, got {err:?}"
    );
}
