// SPDX-License-Identifier: MIT
//! Deterministic live-daemon WebSocket integration tests for
//! `discord.status`/`start`/`stop` and `mcp.config`/`status`/`tools`
//! (including masked secret fields) against [`TestDaemon`].

mod common;

use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::TestDaemon;

/// MCP secret mask echoed back by the daemon on the wire.
const MCP_SECRET_MASK: &str = "********";

/// Write an executable helper script inside `dir` and return its path.
fn write_temp_script(dir: &Path, filename: &str, contents: &str) -> PathBuf {
    let path = dir.join(filename);
    fs::write(&path, contents).expect("write helper script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .expect("chmod +x helper script");
    }
    path
}

/// Deterministic Python3 stdio fake MCP JSON-RPC 2.0 server.
fn fake_mcp_server_script() -> &'static str {
    r#"#!/usr/bin/env python3
import json, sys

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fake-int-113-mcp", "version": "0.1.0"},
            },
        }
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "tools": [
                    {
                        "name": "observatory_add",
                        "description": "Adds two numbers deterministically",
                        "inputSchema": {
                            "type": "object",
                            "properties": {"a": {"type": "number"}, "b": {"type": "number"}},
                            "required": ["a", "b"],
                        },
                    }
                ]
            },
        }
    elif method == "tools/call":
        params = msg.get("params") or {}
        args = params.get("arguments") or {}
        total = args.get("a", 0) + args.get("b", 0)
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "content": [{"type": "text", "text": f"sum={total}"}],
                "structuredContent": {"sum": total},
                "isError": False,
            },
        }
    elif req_id is not None:
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {"code": -32601, "message": f"unknown method: {method}"},
        }
    else:
        continue
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#
}

const MCP_SECRET: &str = "mcp-super-secret-token-int-113";

#[tokio::test]
async fn int_ws_discord_status_initial_not_running() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let status = client.rpc_expect_ok("discord.status", json!({})).await;
    assert_eq!(status["running"], false);
    assert_eq!(status["hasToken"], false);
}

#[tokio::test]
async fn int_ws_discord_start_stop_flips_running_flag() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    let initial = client.rpc_expect_ok("discord.status", json!({})).await;
    assert_eq!(initial["running"], false);

    let started = client.rpc_expect_ok("discord.start", json!({})).await;
    assert_eq!(started["ok"], true);
    assert_eq!(started["connected"], false);
    assert_eq!(started["stub"], true);

    let ev_start = client
        .next_event_matching(
            "settings.changed",
            |v| v["data"]["section"] == "discord",
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(ev_start["data"]["section"], "discord");

    let running = client.rpc_expect_ok("discord.status", json!({})).await;
    assert_eq!(running["running"], true);

    let stopped = client.rpc_expect_ok("discord.stop", json!({})).await;
    assert_eq!(stopped["ok"], true);
    assert_eq!(stopped["stub"], true);

    let ev_stop = client
        .next_event_matching(
            "settings.changed",
            |v| v["data"]["section"] == "discord",
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(ev_stop["data"]["section"], "discord");

    let status = client.rpc_expect_ok("discord.status", json!({})).await;
    assert_eq!(status["running"], false);
}

#[tokio::test]
async fn int_ws_mcp_config_get_empty_initial() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let cfg = client.rpc_expect_ok("mcp.config.get", json!({})).await;
    assert!(cfg.is_object());
    assert_eq!(cfg.as_object().unwrap().len(), 0);
}

#[tokio::test]
async fn int_ws_mcp_config_set_masks_secrets() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    let script_path = write_temp_script(
        daemon.temp_dir(),
        "fake_mcp_server.py",
        fake_mcp_server_script(),
    );
    let script_str = script_path.to_str().expect("utf8 script path");
    let secret = MCP_SECRET;

    let set = client
        .rpc_expect_ok(
            "mcp.config.set",
            json!({
                "fake-obs": {
                    "transport": "stdio",
                    "command": "python3",
                    "args": [script_str],
                    "env": { "API_TOKEN": secret },
                    "enabled": true
                }
            }),
        )
        .await;
    assert_eq!(set["ok"], true);
    assert!(
        !set.to_string().contains(secret),
        "mcp.config.set must never echo secrets"
    );

    let ev = client
        .next_event_matching(
            "settings.changed",
            |v| v["data"]["section"] == "mcp",
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(ev["data"]["section"], "mcp");

    let cfg = client.rpc_expect_ok("mcp.config.get", json!({})).await;
    assert!(
        !cfg.to_string().contains(secret),
        "mcp.config.get leaked secret env value: {cfg}"
    );
    assert_eq!(cfg["fake-obs"]["env"]["API_TOKEN"], MCP_SECRET_MASK);
    assert_eq!(cfg["fake-obs"]["transport"], "stdio");
    assert_eq!(cfg["fake-obs"]["command"], "python3");
    assert_eq!(cfg["fake-obs"]["enabled"], true);
}

#[tokio::test]
async fn int_ws_mcp_status_secret_free() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let script_path = write_temp_script(
        daemon.temp_dir(),
        "fake_mcp_server.py",
        fake_mcp_server_script(),
    );
    let script_str = script_path.to_str().expect("utf8 script path");
    let secret = MCP_SECRET;

    let _ = client
        .rpc_expect_ok(
            "mcp.config.set",
            json!({
                "fake-obs": {
                    "transport": "stdio",
                    "command": "python3",
                    "args": [script_str],
                    "env": { "API_TOKEN": secret },
                    "enabled": true
                }
            }),
        )
        .await;

    let st = client.rpc_expect_ok("mcp.status", json!({})).await;
    assert!(
        !st.to_string().contains(secret),
        "mcp.status leaked secret: {st}"
    );
    assert!(st.is_object());
    let servers = st["servers"].as_array().expect("servers array");
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0], "fake-obs");
}

#[tokio::test]
async fn int_ws_mcp_tools_list_lists_fake_tool() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let script_path = write_temp_script(
        daemon.temp_dir(),
        "fake_mcp_server.py",
        fake_mcp_server_script(),
    );
    let script_str = script_path.to_str().expect("utf8 script path");

    let tools = client
        .rpc_expect_ok(
            "mcp.tools_list",
            json!({
                "transport": "stdio",
                "command": "python3",
                "args": [script_str],
                "timeout": 5
            }),
        )
        .await;
    let tool_list = tools["tools"].as_array().expect("tools array");
    assert_eq!(tool_list.len(), 1);
    assert_eq!(tool_list[0]["name"], "observatory_add");
    assert!(tool_list[0]["inputSchema"].is_object());
}

#[tokio::test]
async fn int_ws_mcp_tools_call_returns_sum_42() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let script_path = write_temp_script(
        daemon.temp_dir(),
        "fake_mcp_server.py",
        fake_mcp_server_script(),
    );
    let script_str = script_path.to_str().expect("utf8 script path");

    let call = client
        .rpc_expect_ok(
            "mcp.tools_call",
            json!({
                "transport": "stdio",
                "command": "python3",
                "args": [script_str],
                "tool": "observatory_add",
                "arguments": { "a": 19, "b": 23 },
                "timeout": 5
            }),
        )
        .await;
    assert_eq!(call["text"], "sum=42");
    assert_eq!(call["structuredContent"]["sum"], 42);
    assert_eq!(call["isError"], false);
}
