// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Deterministic integration tests for `anima_mcp` multi-server registry
//! behaviour orchestrated by the test harness: one [`McpStdioClient`] per
//! server, `server::tool` namespacing via [`TOOL_NAME_SEPARATOR`], partial
//! server failure isolation, tool refresh, and unknown server/tool rejection.
//!
//! The crate itself handles exactly one server per client and never contacts
//! the network here; each mock server is a child copy of this test binary
//! speaking newline-delimited JSON-RPC 2.0 over stdio, exactly like
//! `tests/stdio_mock.rs`.

use std::env;
use std::io::{self, BufRead, Write};
use std::thread;
use std::time::Duration;

use anima_mcp::{McpError, McpStdioClient, TOOL_NAME_SEPARATOR};
use serde_json::{json, Value};

const CHILD_ENV: &str = "ANIMA_MCP_MULTI_CHILD";
const ROLE_ENV: &str = "ANIMA_MCP_MULTI_ROLE";

/// Spawns one mock MCP server (a child copy of this test binary) for `role`
/// and returns a connected, un-initialized client.
fn spawn_mock(role: &str) -> McpStdioClient {
    let exe = env::current_exe().expect("locate test executable");
    let args = [
        "--quiet",
        "--exact",
        "multi_server_registry_child",
        "--nocapture",
    ];
    let env = [
        (CHILD_ENV.to_owned(), "1".to_owned()),
        (ROLE_ENV.to_owned(), role.to_owned()),
    ];
    McpStdioClient::spawn(exe.to_str().expect("UTF-8 test path"), &args, Some(&env))
        .expect("spawn mock server")
}

/// One `{ "type": "text", "text": … }` content block.
fn text_block(text: String) -> Value {
    json!({"type": "text", "text": text})
}

/// Full `tools/list` tool array for a given server role.
fn tools_for_role(role: &str) -> Value {
    match role {
        "alpha" | "v1" => {
            json!([{"name": "read", "inputSchema": {"type": "object"}}, {"name": "write", "inputSchema": {"type": "object"}}])
        }
        "beta" => {
            json!([{"name": "read", "inputSchema": {"type": "object"}}, {"name": "sum", "inputSchema": {"type": "object"}}])
        }
        "gamma" => json!([{"name": "add", "inputSchema": {"type": "object"}}]),
        "v2" => json!([
            {"name": "read", "inputSchema": {"type": "object"}},
            {"name": "write", "inputSchema": {"type": "object"}},
            {"name": "delete", "inputSchema": {"type": "object"}},
        ]),
        "err" => json!([{"name": "fail", "inputSchema": {"type": "object"}}]),
        _ => json!([]),
    }
}

/// Dispatches one JSON-RPC request from a mock server role, returning the
/// full response envelope and whether the server process should exit after
/// replying (used to simulate a server crash).
fn dispatch(role: &str, msg: &Value, gamma_calls: &mut u32) -> (Value, bool) {
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let method = msg["method"].as_str().unwrap_or("");
    let result = |v: Value| json!({"jsonrpc": "2.0", "id": id, "result": v});
    let error = |code: i64, message: &str| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}});
    match method {
        "initialize" => (
            result(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": role, "version": "0.1.0"},
            })),
            false,
        ),
        "tools/list" => (result(json!({"tools": tools_for_role(role)})), false),
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or("");
            let args = &msg["params"]["arguments"];
            // `gamma` serves exactly one `add` call, then exits to simulate a
            // crashed server while its peers keep running.
            if role == "gamma" {
                if name == "add" {
                    *gamma_calls += 1;
                    let text = format!("gamma:add:{}", gamma_calls);
                    return (
                        result(json!({"content": [text_block(text)], "isError": false})),
                        *gamma_calls >= 1,
                    );
                }
                return (error(-32601, "Tool not found"), false);
            }
            let content = match role {
                "alpha" => match name {
                    "read" => text_block(format!(
                        "alpha:read:{}",
                        args["text"].as_str().unwrap_or("")
                    )),
                    "write" => text_block("alpha:write:ok".to_string()),
                    _ => return (error(-32601, "Tool not found"), false),
                },
                "beta" => match name {
                    "read" => {
                        text_block(format!("beta:read:{}", args["text"].as_str().unwrap_or("")))
                    }
                    "sum" => {
                        let a = args["a"].as_i64().unwrap_or(0);
                        let b = args["b"].as_i64().unwrap_or(0);
                        text_block(format!("beta:sum:{}", a + b))
                    }
                    _ => return (error(-32601, "Tool not found"), false),
                },
                "v1" => match name {
                    "read" => {
                        text_block(format!("v1:read:{}", args["text"].as_str().unwrap_or("")))
                    }
                    "write" => text_block("v1:write:ok".to_string()),
                    _ => return (error(-32601, "Tool not found"), false),
                },
                "v2" => match name {
                    "read" => {
                        text_block(format!("v2:read:{}", args["text"].as_str().unwrap_or("")))
                    }
                    "write" => text_block("v2:write:ok".to_string()),
                    "delete" => text_block("v2:delete:ok".to_string()),
                    _ => return (error(-32601, "Tool not found"), false),
                },
                "err" => match name {
                    "fail" => return (error(-32000, "boom"), false),
                    _ => return (error(-32601, "Tool not found"), false),
                },
                _ => return (error(-32601, "Tool not found"), false),
            };
            (
                result(json!({"content": [content], "isError": false})),
                false,
            )
        }
        _ => (error(-32601, "Method not found"), false),
    }
}

/// Mock server main loop: reads JSON-RPC requests from stdin and writes
/// responses to stdout. Called only from the child test entry.
fn serve_mock() -> io::Result<()> {
    let mut out = io::stdout().lock();
    // Keep any partial libtest output off the first JSON-RPC line.
    writeln!(out)?;
    out.flush()?;
    let role = env::var(ROLE_ENV).unwrap_or_default();
    let mut gamma_calls = 0u32;
    for line in io::stdin().lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => break,
        };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(_id) = msg.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let method = msg["method"].as_str().unwrap_or("");
        if method == "notifications/initialized" {
            continue;
        }
        let (reply, should_exit) = dispatch(&role, &msg, &mut gamma_calls);
        writeln!(out, "{reply}")?;
        out.flush()?;
        if should_exit {
            break;
        }
    }
    Ok(())
}

/// Child test entry: serves MCP requests when `ANIMA_MCP_MULTI_CHILD=1`,
/// otherwise a no-op so it can be referenced by `--exact` from the parent
/// tests without running anything.
#[test]
fn multi_server_registry_child() {
    if env::var(CHILD_ENV).as_deref() != Ok("1") {
        return;
    }
    serve_mock().expect("serve MCP requests");
}

/// The wire always carries the bare tool name; identical bare names on two
/// servers are disambiguated by the `server::tool` qualifier built with
/// [`TOOL_NAME_SEPARATOR`].
#[test]
fn namespacing_distinguishes_duplicate_tool_names_across_servers() {
    let mut alpha = spawn_mock("alpha");
    let mut beta = spawn_mock("beta");
    alpha.initialize().expect("alpha initialize");
    beta.initialize().expect("beta initialize");

    assert_eq!(TOOL_NAME_SEPARATOR, "::");
    let alpha_read = format!("alpha{TOOL_NAME_SEPARATOR}read");
    let beta_read = format!("beta{TOOL_NAME_SEPARATOR}read");
    assert_ne!(alpha_read, beta_read);

    let a = alpha
        .tools_call("read", json!({"text": "from-alpha"}))
        .expect("alpha read");
    let b = beta
        .tools_call("read", json!({"text": "from-beta"}))
        .expect("beta read");
    assert_eq!(a.text(), "alpha:read:from-alpha");
    assert_eq!(b.text(), "beta:read:from-beta");

    alpha.close();
    beta.close();
}

/// Calling a tool a server never advertised yields a mapped `-32601`
/// [`McpError::Unsupported`] error instead of a hang.
#[test]
fn unknown_tool_is_rejected_with_method_not_found() {
    let mut alpha = spawn_mock("alpha");
    alpha.initialize().expect("alpha initialize");

    match alpha
        .tools_call("no_such_tool", json!({}))
        .expect_err("unknown tool should error")
    {
        McpError::Unsupported { method } => assert_eq!(method, "tools/call"),
        other => panic!("expected Unsupported (-32601), got {other:?}"),
    }

    alpha.close();
}

/// Spawning a nonexistent server command surfaces a typed [`McpError::Spawn`].
#[test]
fn unknown_server_spawn_is_rejected() {
    let err = McpStdioClient::spawn("airi-mcp-multi-definitely-not-a-server-x9k2", &[], None)
        .err()
        .expect("spawning an unknown server must fail");
    assert!(
        matches!(err, McpError::Spawn(_)),
        "expected Spawn, got {err:?}"
    );
}

/// One server crashing must not prevent its peers from serving. `gamma`
/// exits after its first `add` call while `alpha` keeps answering.
#[test]
fn failing_server_isolates_its_failure_from_other_servers() {
    let mut alpha = spawn_mock("alpha");
    let mut gamma = spawn_mock("gamma");
    alpha.initialize().expect("alpha initialize");
    gamma.initialize().expect("gamma initialize");

    let first = alpha
        .tools_call("read", json!({"text": "one"}))
        .expect("alpha read");
    assert_eq!(first.text(), "alpha:read:one");

    let added = gamma
        .tools_call("add", json!({"a": 2, "b": 3}))
        .expect("gamma add");
    assert_eq!(added.text(), "gamma:add:1");

    // gamma's server process exited after its first call; a further call on
    // it fails fast, while alpha is unaffected.
    gamma.set_timeout(Duration::from_secs(1));
    assert!(gamma.tools_call("add", json!({"a": 1, "b": 1})).is_err());

    let second = alpha
        .tools_call("read", json!({"text": "two"}))
        .expect("alpha still works after gamma died");
    assert_eq!(second.text(), "alpha:read:two");

    alpha.close();
    gamma.close();
}

/// Re-listing tools after reconnecting to a refreshed server picks up the
/// new tool set (adds `delete`, keeps `read`/`write`).
#[test]
fn tool_refresh_picks_up_new_tool_set_after_reconnect() {
    let mut v1 = spawn_mock("v1");
    v1.initialize().expect("v1 initialize");
    let before = v1.tools_list().expect("v1 tools/list");
    assert_eq!(before.len(), 2);
    assert!(before.iter().any(|t| t.name == "read"));
    assert!(before.iter().any(|t| t.name == "write"));
    assert!(!before.iter().any(|t| t.name == "delete"));
    v1.close();

    let mut v2 = spawn_mock("v2");
    v2.initialize().expect("v2 initialize");
    let after = v2.tools_list().expect("v2 tools/list");
    assert_eq!(after.len(), 3);
    assert!(after.iter().any(|t| t.name == "read"));
    assert!(after.iter().any(|t| t.name == "write"));
    assert!(after.iter().any(|t| t.name == "delete"));
    v2.close();
}

/// Closing one server's client leaves the other server fully usable.
#[test]
fn closing_one_server_keeps_others_alive() {
    let mut alpha = spawn_mock("alpha");
    let mut beta = spawn_mock("beta");
    alpha.initialize().expect("alpha initialize");
    beta.initialize().expect("beta initialize");

    assert!(alpha.pid().is_some(), "alpha server should be running");
    alpha.close();

    let beta_result = beta
        .tools_call("read", json!({"text": "beta"}))
        .expect("beta still serves after alpha closed");
    assert_eq!(beta_result.text(), "beta:read:beta");

    assert!(!beta.is_closed());
    beta.close();
}

/// Concurrent `tools/call` on two independent servers both succeed without
/// cross-talk.
#[test]
fn concurrent_calls_on_multiple_servers_all_succeed() {
    let mut alpha = spawn_mock("alpha");
    let mut beta = spawn_mock("beta");
    alpha.initialize().expect("alpha initialize");
    beta.initialize().expect("beta initialize");

    let handle_a = thread::spawn(move || {
        let mut client = spawn_mock("alpha");
        client.initialize().expect("alpha initialize");
        client
            .tools_call("read", json!({"text": "t1"}))
            .expect("concurrent alpha read")
    });
    let handle_b = thread::spawn(move || {
        let mut client = spawn_mock("beta");
        client.initialize().expect("beta initialize");
        client
            .tools_call("read", json!({"text": "t2"}))
            .expect("concurrent beta read")
    });
    let a = handle_a.join().expect("join alpha thread").text();
    let b = handle_b.join().expect("join beta thread").text();
    assert_eq!(a, "alpha:read:t1");
    assert_eq!(b, "beta:read:t2");

    alpha.close();
    beta.close();
}

/// A JSON-RPC error from one server is surfaced as [`McpError::JsonRpc`]
/// without affecting a peer server.
#[test]
fn json_rpc_error_from_one_server_is_typed_and_isolated() {
    let mut err = spawn_mock("err");
    let mut alpha = spawn_mock("alpha");
    err.initialize().expect("err initialize");
    alpha.initialize().expect("alpha initialize");

    match err
        .tools_call("fail", json!({}))
        .expect_err("fail should error")
    {
        McpError::JsonRpc { code, message, .. } => {
            assert_eq!(code, -32000);
            assert_eq!(message, "boom");
        }
        other => panic!("expected JsonRpc error, got {other:?}"),
    };

    let ok = alpha
        .tools_call("read", json!({"text": "ok"}))
        .expect("alpha still works after peer errored");
    assert_eq!(ok.text(), "alpha:read:ok");

    err.close();
    alpha.close();
}
