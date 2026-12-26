// SPDX-License-Identifier: MIT

//! Second batch of legacy integration-panel and Discord-patch cases ported to
//! the profile-owned runtime integration API: MCP peer/tool flows with real
//! stdio mock servers, ACP session/permission flows, and write-only Discord
//! settings projections.

use anima_core::providers::MCP_SECRET_MASK;
use anima_core::settings::{
    DiscordSettings, GeneralSettings, McpSettings, SettingsSection, TwitterSettings,
};
use anima_runtime::integrations::{
    AcpEdit, DiscordEdit, IntegrationError, IntegrationKind, McpEdit, McpTransport, PeerState,
    PermissionDecision, SecretUpdate,
};
use anima_runtime::transfer::{ArchiveSelection, ImportDecision, TransferError};
use anima_runtime::{ProfilePaths, Runtime};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::time::Duration;

const SECRET: &str = "MT-legacy-b-secret-never-public-4471";
const MCP_CHILD_ENV: &str = "ANIMA_RUNTIME_LEGACY_B_MCP_CHILD";
const MCP_CHILD_TEST: &str = "mcp_child_mock_server";
const ACP_CHILD_ENV: &str = "ANIMA_RUNTIME_LEGACY_B_ACP_CHILD";
const ACP_CHILD_TEST: &str = "acp_child_mock_agent";
const BARRIER: &str = "ANIMA_RUNTIME_PEER_BARRIER";

// The parent holds the gate until it permits progress or unwinds. A second
// lock held by the child distinguishes actual teardown from a detached caller.
fn gate(path: &std::path::Path) -> std::fs::File {
    let file = std::fs::File::create(path.with_extension("gate")).unwrap();
    file.try_lock().unwrap();
    file
}

fn await_release(path: &std::path::Path) {
    let gate = std::fs::OpenOptions::new()
        .write(true)
        .open(path.with_extension("gate"))
        .unwrap();
    gate.lock().unwrap();
}

fn hold_child() {
    let path = std::path::PathBuf::from(std::env::var_os(BARRIER).unwrap());
    let mut file = std::fs::File::create(&path).unwrap();
    file.try_lock().unwrap();
    file.write_all(b"blocked").unwrap();
    await_release(&path);
}

fn stall_after_prefix(input: &mut impl Read) {
    let mut prefix = [0; 128];
    input.read_exact(&mut prefix).unwrap();
    hold_child();
}

async fn wait_for(path: &std::path::Path) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while !std::fs::metadata(path).is_ok_and(|meta| meta.len() > 0) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("child never reached the requested barrier");
}

async fn profile() -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap();
    (directory, runtime)
}

fn write_setting(directory: &tempfile::TempDir, key: &str, value: Value) {
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, 0)
             on conflict(key) do update set value = excluded.value",
            [key, &value.to_string()],
        )
        .unwrap();
}

fn stored_setting(directory: &tempfile::TempDir, key: &str) -> Option<Value> {
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .query_row("select value from settings where key = ?1", [key], |row| {
            row.get::<_, String>(0)
        })
        .ok()
        .map(|raw| serde_json::from_str(&raw).unwrap())
}

fn mock_edit(name: &str) -> McpEdit {
    McpEdit {
        name: name.into(),
        enabled: true,
        transport: McpTransport::Stdio,
        command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
        args: Some(vec![
            "--exact".into(),
            MCP_CHILD_TEST.into(),
            "--quiet".into(),
            "--nocapture".into(),
        ]),
        env: Some(BTreeMap::from([(MCP_CHILD_ENV.into(), "1".into())])),
        ..McpEdit::default()
    }
}

fn mock_acp_edit(name: &str, mode: &str) -> AcpEdit {
    AcpEdit {
        name: name.into(),
        enabled: true,
        command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
        args: Some(vec![
            "--exact".into(),
            ACP_CHILD_TEST.into(),
            "--quiet".into(),
            "--nocapture".into(),
        ]),
        env: Some(BTreeMap::from([(ACP_CHILD_ENV.into(), mode.into())])),
        ..AcpEdit::default()
    }
}

// Re-executed as a stdio MCP server. `read_file` returns the supplied path,
// `bad_tool` returns a tool-level error and `explode` returns a JSON-RPC error.
#[test]
fn mcp_child_mock_server() {
    let Ok(mode) = std::env::var(MCP_CHILD_ENV) else {
        return;
    };
    let mut listed = false;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out);
    let mut input = std::io::stdin().lock();
    while let Some(Ok(line)) = (&mut input).lines().next() {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = msg.get("id") else { continue };
        let mut reply = match msg["method"].as_str().unwrap_or_default() {
            "initialize" => json!({"result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "legacy-b", "version": "0.1.0"},
            }}),
            "tools/list" if mode == "withdraw" && std::mem::replace(&mut listed, true) => {
                json!({"error": {"code": -32601, "message": "Discovery unavailable"}})
            }
            "tools/list" => json!({"result": {"tools": [
                {"name": "read_file", "description": "Read a file from disk",
                 "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}}}},
                {"name": "bad_tool", "description": "Always refuses",
                 "inputSchema": {"type": "object"}},
                {"name": "explode", "description": "Transport error",
                 "inputSchema": {"type": "object"}},
            ]}}),
            "tools/call" => match msg["params"]["name"].as_str().unwrap_or_default() {
                "read_file" => {
                    let path = msg["params"]["arguments"]["path"]
                        .as_str()
                        .unwrap_or_default();
                    json!({"result": {
                        "content": [{"type": "text", "text": format!("Read {path}")}],
                        "isError": false,
                    }})
                }
                "bad_tool" => json!({"result": {
                    "content": [{"type": "text", "text": "refused"}],
                    "isError": true,
                }}),
                "explode" => json!({"error": {"code": -32000, "message": "boom"}}),
                _ => json!({"error": {"code": -32601, "message": "Method not found"}}),
            },
            _ => json!({"error": {"code": -32601, "message": "Method not found"}}),
        };
        reply["jsonrpc"] = json!("2.0");
        reply["id"] = id.clone();
        let _ = writeln!(out, "{reply}");
        let _ = out.flush();
        if mode == "block" && msg["method"] == "tools/list" {
            stall_after_prefix(&mut input);
            return;
        }
    }
}

// Re-executed as a stdio ACP agent: `echo` streams two chunks, `perm` requests
// permission and echoes the chosen option id, `wait` stalls a prompt until the
// runtime cancels it.
#[test]
fn acp_child_mock_agent() {
    let Ok(mode) = std::env::var(ACP_CHILD_ENV) else {
        return;
    };
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out);
    let mut input = std::io::stdin().lock();
    while let Some(Ok(line)) = (&mut input).lines().next() {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = msg.get("id") else { continue };
        let sid = msg["params"]["sessionId"].clone();
        let mut send = |value: Value| {
            let _ = writeln!(out, "{value}");
            let _ = out.flush();
        };
        let reply = match msg["method"].as_str().unwrap_or_default() {
            "initialize" => json!({"result": {
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": false,
                    "promptCapabilities": {"image": false, "audio": false, "embeddedContext": false},
                    "mcpCapabilities": {"http": true, "sse": false},
                    "sessionCapabilities": {"close": {}}},
                "authMethods": [],
                "agentInfo": {"name": "mock-agent", "version": "0.0.1"},
            }}),
            "session/new" => json!({"result": {"sessionId": "remote-session-b"}}),
            "session/prompt" => {
                if mode == "drain" && msg["params"]["prompt"][0]["text"] == "first" {
                    let path = std::path::PathBuf::from(std::env::var_os(BARRIER).unwrap());
                    send(
                        json!({"jsonrpc":"2.0", "id":8099, "method":"session/request_permission", "params":{
                            "sessionId":sid, "toolCall":{"title":"pending action"},
                            "options":[{"optionId":"approve","kind":"allow_once"}, {"optionId":"deny","kind":"reject_once"}]
                        }}),
                    );
                    let cancel: Value =
                        serde_json::from_str(&(&mut input).lines().next().unwrap().unwrap())
                            .unwrap();
                    assert_eq!(cancel["method"], "session/cancel");
                    let pending: Value =
                        serde_json::from_str(&(&mut input).lines().next().unwrap().unwrap())
                            .unwrap();
                    assert_eq!(pending["id"], 8099);
                    assert_eq!(pending["result"]["outcome"]["optionId"], "deny");
                    send(
                        json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                            "sessionId":sid, "update":{"sessionUpdate":"agent_message_chunk", "content":{"type":"text", "text":"stale"}}
                        }}),
                    );
                    send(
                        json!({"jsonrpc":"2.0", "id":8100, "method":"session/request_permission", "params":{
                            "sessionId":sid, "toolCall":{"title":"stale action"},
                            "options":[{"optionId":"approve","kind":"allow_once"}, {"optionId":"deny","kind":"reject_once"}]
                        }}),
                    );
                    let denial: Value =
                        serde_json::from_str(&(&mut input).lines().next().unwrap().unwrap())
                            .unwrap();
                    assert_eq!(denial["id"], 8100);
                    assert_eq!(denial["result"]["outcome"]["optionId"], "deny");
                    std::fs::write(path.with_extension("denied"), "denied").unwrap();
                    await_release(&path);
                } else if mode == "ignore-cancel" {
                    hold_child();
                    return;
                } else if mode == "perm" {
                    send(json!({
                        "jsonrpc": "2.0", "id": 9101, "method": "session/request_permission",
                        "params": {
                            "sessionId": sid,
                            "toolCall": {"toolCallId": "tc-1", "title": "Read file", "kind": "read", "status": "pending"},
                            "options": [
                                {"optionId": "allow-1", "name": "Allow once", "kind": "allow_once"},
                                {"optionId": "reject-1", "name": "Reject once", "kind": "reject_once"},
                            ],
                        },
                    }));
                    let choice = (&mut input)
                        .lines()
                        .next()
                        .and_then(|line| serde_json::from_str::<Value>(&line.ok()?).ok())
                        .and_then(|reply| {
                            reply["result"]["outcome"]["optionId"]
                                .as_str()
                                .map(str::to_owned)
                        });
                    send(json!({
                        "jsonrpc": "2.0", "method": "session/update",
                        "params": {"sessionId": sid, "update": {
                            "sessionUpdate": "agent_message_chunk",
                            "content": {"type": "text", "text": format!("choice:{}", choice.unwrap_or_default())},
                        }},
                    }));
                } else if mode == "wait" {
                    // Never answer until the runtime cancels or stops this agent.
                    continue;
                } else {
                    for part in ["Hello ", "agent"] {
                        send(json!({
                            "jsonrpc": "2.0", "method": "session/update",
                            "params": {"sessionId": sid, "update": {
                                "sessionUpdate": "agent_message_chunk",
                                "content": {"type": "text", "text": part},
                            }},
                        }));
                    }
                }
                json!({"result": {"stopReason": "end_turn"}})
            }
            "session/cancel" => continue,
            "session/close" => json!({"result": {}}),
            _ => {
                send(json!({"jsonrpc": "2.0", "id": id, "error": {
                    "code": -32601, "message": "unsupported",
                }}));
                continue;
            }
        };
        send(json!({"jsonrpc": "2.0", "id": id, "result": reply["result"]}));
        if mode == "block" && msg["method"] == "session/new" {
            stall_after_prefix(&mut input);
            return;
        }
    }
}

#[tokio::test]
async fn mcp_peers_report_enabled_status_transport_and_masked_secrets() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_mcp(McpEdit {
            name: "filesystem".into(),
            enabled: true,
            command: SecretUpdate::Set(format!("npx-{SECRET}")),
            env: Some(BTreeMap::from([(
                "API_SECRET".into(),
                format!("***{SECRET}"),
            )])),
            token: SecretUpdate::Set(SECRET.into()),
            ..McpEdit::default()
        })
        .await
        .unwrap();
    handle
        .save_mcp(McpEdit {
            name: "httpbin".into(),
            enabled: false,
            transport: McpTransport::Http,
            url: SecretUpdate::Set("https://mcp.example.invalid/httpbin".into()),
            ..McpEdit::default()
        })
        .await
        .unwrap();
    // Re-saving unchanged masked fields must preserve stored secrets and the sibling.
    handle
        .save_mcp(McpEdit {
            name: "filesystem".into(),
            enabled: true,
            ..McpEdit::default()
        })
        .await
        .unwrap();
    let stored = stored_setting(&_directory, "settings/mcp").unwrap();
    assert_eq!(stored["filesystem"]["command"], format!("npx-{SECRET}"));
    assert_eq!(stored["filesystem"]["token"], SECRET);
    assert_eq!(
        stored["httpbin"]["url"],
        "https://mcp.example.invalid/httpbin"
    );
    let peers = handle.mcp_peers().await.unwrap();
    assert_eq!(peers.len(), 2);
    assert_eq!(peers[0].name, "filesystem");
    assert!(peers[0].enabled);
    assert_eq!(peers[0].transport, Some(McpTransport::Stdio));
    assert!(peers[0].has_secrets);
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert_eq!(peers[1].name, "httpbin");
    assert!(!peers[1].enabled);
    assert_eq!(peers[1].transport, Some(McpTransport::Http));
    assert_eq!(peers[1].state, PeerState::Stopped);
    assert!(peers[1].has_secrets);
    assert!(!format!("{peers:?}").contains(SECRET));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_masks_keep_only_the_selected_peers_saved_token_header_and_environment() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let original = json!({
        "remote": {"transport": "http", "url": "https://service.invalid", "token": SECRET,
            "headers": {"X-Api-Key": "private-header", "X-Label": "old"}},
        "local": {"command": "/never-execute", "env": {"API_KEY": "private-env"}}
    });
    write_setting(&directory, McpSettings::KEY, original.clone());
    let masked = |key: &str| BTreeMap::from([(key.into(), MCP_SECRET_MASK.into())]);
    let result = handle
        .save_mcp(McpEdit {
            name: "local".into(),
            command: SecretUpdate::Set("/replacement".into()),
            env: Some(masked("X-Api-Key")),
            ..Default::default()
        })
        .await;
    assert!(matches!(result, Err(IntegrationError::UnmatchedMask)));
    assert!(stored_setting(&directory, McpSettings::KEY).unwrap() == original);

    let mut headers = masked("X-Api-Key");
    headers.insert("X-Label".into(), "new".into());
    handle
        .save_mcp(McpEdit {
            name: "remote".into(),
            enabled: true,
            transport: McpTransport::Http,
            token: SecretUpdate::Set(MCP_SECRET_MASK.into()),
            headers: Some(headers),
            ..Default::default()
        })
        .await
        .unwrap();
    handle
        .save_mcp(McpEdit {
            name: "local".into(),
            enabled: true,
            env: Some(masked("API_KEY")),
            ..Default::default()
        })
        .await
        .unwrap();
    let saved = stored_setting(&directory, McpSettings::KEY).unwrap();
    assert!(saved["remote"]["token"] == SECRET);
    assert!(saved["remote"]["headers"]["X-Api-Key"] == "private-header");
    assert_eq!(saved["remote"]["headers"]["X-Label"], "new");
    assert!(saved["local"]["env"]["API_KEY"] == "private-env");
    let peers = handle.mcp_peers().await.unwrap();
    assert_eq!(peers.len(), 2);
    assert!(peers
        .iter()
        .all(|peer| peer.has_secrets && peer.state == PeerState::Stopped));
    let projection = format!("{peers:?}");
    for marker in [
        SECRET,
        "private-header",
        "private-env",
        "service.invalid",
        "/never-execute",
    ] {
        assert!(!projection.contains(marker));
    }
    assert!(matches!(
        handle.mcp_tools("remote").await,
        Err(IntegrationError::NotFound)
    ));
    assert!(matches!(
        handle.mcp_call("remote", "ping", json!({})).await,
        Err(IntegrationError::NotFound)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_peers_refresh_after_external_configuration_changes() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    assert!(handle.mcp_peers().await.unwrap().is_empty());
    write_setting(
        &directory,
        "settings/mcp",
        json!({"filesystem": {"transport": "stdio", "command": "npx", "enabled": false}}),
    );
    let peers = handle.mcp_peers().await.unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "filesystem");
    assert!(!peers[0].enabled);
    write_setting(
        &directory,
        "settings/mcp",
        json!({"filesystem": {"transport": "stdio", "command": "npx", "enabled": true}}),
    );
    let peers = handle.mcp_peers().await.unwrap();
    assert!(peers[0].enabled);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_save_adds_new_server_and_lists_it_after_reload() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    assert!(handle.mcp_peers().await.unwrap().is_empty());
    handle
        .save_mcp(McpEdit {
            name: "new-server".into(),
            enabled: true,
            command: SecretUpdate::Set("node".into()),
            ..McpEdit::default()
        })
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let reopened = tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap();
    let peers = reopened.handle().mcp_peers().await.unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "new-server");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_config_read_failure_surfaces_storage_error_without_secret() {
    let (directory, runtime) = profile().await;
    write_setting(&directory, "settings/mcp", json!(["not-a-map", SECRET]));
    let handle = runtime.handle();
    let error = handle.mcp_peers().await.unwrap_err();
    assert!(matches!(error, IntegrationError::Storage));
    assert!(!format!("{error:?} {error}").contains(SECRET));
    assert!(matches!(
        handle
            .save_mcp(McpEdit {
                name: "x".into(),
                enabled: true,
                command: SecretUpdate::Set("node".into()),
                ..McpEdit::default()
            })
            .await,
        Err(IntegrationError::Storage)
    ));
    // A non-map server value is rejected too rather than defaulting.
    write_setting(&directory, "settings/mcp", json!({"bare": SECRET}));
    assert!(matches!(
        handle.mcp_peers().await,
        Err(IntegrationError::Storage)
    ));
    assert!(!format!("{:?}", handle.mcp_peers().await.unwrap_err()).contains(SECRET));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_http_peer_reports_transport_and_enabled_state() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_mcp(McpEdit {
            name: "remote".into(),
            enabled: true,
            transport: McpTransport::Http,
            url: SecretUpdate::Set("https://mcp.example.invalid".into()),
            token: SecretUpdate::Set(SECRET.into()),
            ..McpEdit::default()
        })
        .await
        .unwrap();
    let peers = handle.mcp_peers().await.unwrap();
    assert_eq!(peers[0].transport, Some(McpTransport::Http));
    assert!(peers[0].enabled);
    assert!(peers[0].has_secrets);
    let stored = stored_setting(&directory, "settings/mcp").unwrap();
    assert_eq!(stored["remote"]["url"], "https://mcp.example.invalid");
    assert_eq!(stored["remote"]["token"], SECRET);
    assert!(!format!("{peers:?}").contains(SECRET));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_plain_http_is_local_only_and_unsafe_stored_targets_remain_repairable() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let edit = |url: &str| McpEdit {
        name: "service".into(),
        enabled: true,
        transport: McpTransport::Http,
        url: SecretUpdate::Set(url.into()),
        ..Default::default()
    };
    for url in [
        "http://127.0.0.1:8080/mcp",
        "http://[::1]:8999",
        "http://localhost/mcp",
        "https://service.invalid/mcp",
    ] {
        handle.save_mcp(edit(url)).await.unwrap();
    }
    for url in [
        "http://service.invalid/mcp",
        "http://localhost@service.invalid",
        "http://localhost.example.invalid",
        "file:///tmp/mcp",
        "not an endpoint",
    ] {
        assert!(matches!(
            handle.save_mcp(edit(url)).await,
            Err(IntegrationError::Invalid)
        ));
    }
    assert_eq!(
        stored_setting(&directory, "settings/mcp").unwrap()["service"]["url"],
        "https://service.invalid/mcp"
    );

    let legacy = json!({"service": {"transport": "http", "url": "http://service.invalid", "enabled": true, "token": SECRET}});
    write_setting(&directory, "settings/mcp", legacy.clone());
    let consent = handle
        .confirm_integration_start(IntegrationKind::Mcp, "service")
        .unwrap();
    let error = handle.mcp_start("service", consent).await.unwrap_err();
    assert!(matches!(error, IntegrationError::Invalid));
    assert!(!format!("{error:?}").contains(SECRET));
    assert_eq!(
        handle.mcp_peers().await.unwrap()[0].state,
        PeerState::Stopped
    );
    assert_eq!(stored_setting(&directory, "settings/mcp").unwrap(), legacy);
    handle
        .save_mcp(edit("https://service.invalid/mcp"))
        .await
        .unwrap();
    let saved = stored_setting(&directory, "settings/mcp").unwrap();
    assert_eq!(saved["service"]["url"], "https://service.invalid/mcp");
    assert_eq!(saved["service"]["token"], SECRET);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_started_peer_lists_tools_with_descriptions() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle.save_mcp(mock_edit("filesystem")).await.unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Mcp, "filesystem")
        .unwrap();
    handle.mcp_start("filesystem", consent).await.unwrap();
    let tools = handle.mcp_tools("filesystem").await.unwrap();
    assert_eq!(tools.len(), 3);
    let read = tools.iter().find(|tool| tool.name == "read_file").unwrap();
    assert_eq!(read.description, "Read a file from disk");
    handle.mcp_stop("filesystem").await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_rediscovery_revokes_previously_listed_tools_on_the_same_peer() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut edit = mock_edit("filesystem");
    edit.env = Some(BTreeMap::from([(MCP_CHILD_ENV.into(), "withdraw".into())]));
    handle.save_mcp(edit).await.unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Mcp, "filesystem")
        .unwrap();
    handle.mcp_start("filesystem", consent).await.unwrap();
    assert!(handle
        .mcp_tools("filesystem")
        .await
        .unwrap()
        .iter()
        .any(|tool| tool.name == "read_file"));
    assert!(matches!(
        handle.mcp_tools("filesystem").await,
        Err(IntegrationError::Unavailable)
    ));
    assert!(matches!(
        handle
            .mcp_call("filesystem", "read_file", json!({"path": "/x"}))
            .await,
        Err(IntegrationError::Invalid)
    ));
    handle.mcp_stop("filesystem").await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_call_returns_tool_text_and_error_flag_and_rejects_bad_arguments() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut edit = mock_edit("filesystem");
    edit.token = SecretUpdate::Set(SECRET.into());
    handle.save_mcp(edit).await.unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Mcp, "filesystem")
        .unwrap();
    handle.mcp_start("filesystem", consent).await.unwrap();
    let tools = handle.mcp_tools("filesystem").await.unwrap();
    assert_eq!(tools.len(), 3);
    let call = handle
        .mcp_call("filesystem", "read_file", json!({"path": "/x"}))
        .await
        .unwrap();
    assert_eq!(call.text, "Read /x");
    assert!(!call.is_error);
    let refused = handle
        .mcp_call("filesystem", "bad_tool", json!({}))
        .await
        .unwrap();
    assert!(refused.is_error);
    assert_eq!(refused.text, "refused");
    assert!(matches!(
        handle.mcp_call("filesystem", "", json!({})).await,
        Err(IntegrationError::Invalid)
    ));
    assert!(matches!(
        handle
            .mcp_call("filesystem", "read_file", json!([1, 2]))
            .await,
        Err(IntegrationError::Invalid)
    ));
    let failed = handle
        .mcp_call("filesystem", "explode", json!({}))
        .await
        .unwrap_err();
    assert!(matches!(failed, IntegrationError::Failed));
    assert!(!format!("{failed:?} {failed}").contains(SECRET));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_started_session_reports_peer_state_and_accumulates_chunks() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_acp(mock_acp_edit("mock", "echo"))
        .await
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Acp, "mock")
        .unwrap();
    let session = handle.acp_start("mock", consent).await.unwrap();
    assert_eq!(session.peer, "mock");
    let sessions = handle.acp_sessions().await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, session.id);
    let peers = handle.acp_peers().await.unwrap();
    assert_eq!(peers[0].state, PeerState::Running);
    let text = handle
        .acp_prompt(&session.id, "hello".into())
        .await
        .unwrap();
    assert_eq!(text, "Hello agent");
    handle.acp_stop(&session.id).await.unwrap();
    assert!(handle.acp_sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_rejected_permission_resolves_prompt_without_granting_access() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_acp(mock_acp_edit("mock", "perm"))
        .await
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Acp, "mock")
        .unwrap();
    let session = handle.acp_start("mock", consent).await.unwrap();
    let prompt_handle = handle.clone();
    let session_id = session.id.clone();
    let prompt = tokio::spawn(async move {
        prompt_handle
            .acp_prompt(&session_id, "read it".into())
            .await
    });
    let permissions = loop {
        let found = handle.acp_permissions().await.unwrap();
        if !found.is_empty() {
            break found;
        }
        assert!(!prompt.is_finished(), "prompt ended before permission");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(permissions.len(), 1);
    assert_eq!(permissions[0].tool, "Read file");
    handle
        .acp_answer(&permissions[0].id, PermissionDecision::Reject)
        .await
        .unwrap();
    let text = prompt.await.unwrap().unwrap();
    assert_eq!(text, "choice:reject-1");
    assert!(handle.acp_permissions().await.unwrap().is_empty());
    handle.acp_stop(&session.id).await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_cancel_interrupts_prompt_and_stop_releases_session_handle() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_acp(mock_acp_edit("mock", "wait"))
        .await
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Acp, "mock")
        .unwrap();
    let session = handle.acp_start("mock", consent).await.unwrap();
    let prompt_handle = handle.clone();
    let session_id = session.id.clone();
    let prompt =
        tokio::spawn(async move { prompt_handle.acp_prompt(&session_id, "stall".into()).await });
    while !handle.acp_sessions().await.unwrap()[0].busy {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    handle.acp_cancel(&session.id).await.unwrap();
    assert!(matches!(
        prompt.await.unwrap(),
        Err(IntegrationError::Expired)
    ));
    assert_eq!(handle.acp_sessions().await.unwrap().len(), 1);
    handle.acp_stop(&session.id).await.unwrap();
    assert!(handle.acp_sessions().await.unwrap().is_empty());
    assert!(matches!(
        handle.acp_prompt(&session.id, "after stop".into()).await,
        Err(IntegrationError::NotFound)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_cancel_denies_late_permissions_and_fences_the_next_prompt_until_terminal() {
    let (directory, runtime) = profile().await;
    let h = runtime.handle();
    let barrier = directory.path().join("prompt");
    let release = gate(&barrier);
    let mut edit = mock_acp_edit("writer", "drain");
    edit.env
        .as_mut()
        .unwrap()
        .insert(BARRIER.into(), barrier.to_str().unwrap().into());
    h.save_acp(edit).await.unwrap();
    let consent = h
        .confirm_integration_start(IntegrationKind::Acp, "writer")
        .unwrap();
    let session = h.acp_start("writer", consent).await.unwrap();
    let first = tokio::spawn({
        let h = h.clone();
        let id = session.id.clone();
        async move { h.acp_prompt(&id, "first".into()).await }
    });
    let pending = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(request) = h.acp_permissions().await.unwrap().pop() {
                break request;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    h.acp_cancel(&session.id).await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), first)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(result, Err(IntegrationError::Expired)));
    wait_for(&barrier.with_extension("denied")).await;
    assert!(h.acp_permissions().await.unwrap().is_empty());
    assert!(matches!(
        h.acp_answer(&pending.id, PermissionDecision::AllowOnce)
            .await,
        Err(IntegrationError::Expired)
    ));
    assert!(matches!(
        h.acp_prompt(&session.id, "premature".into()).await,
        Err(IntegrationError::Busy)
    ));
    drop(release);
    tokio::time::timeout(Duration::from_secs(2), async {
        while h.acp_sessions().await.unwrap()[0].busy {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        h.acp_prompt(&session.id, "second".into()).await.unwrap(),
        "Hello agent"
    );
    assert!(h.acp_permissions().await.unwrap().is_empty());
    h.acp_stop(&session.id).await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn abandoned_acp_guard_denies_its_permission_and_fences_the_session_until_terminal() {
    let directory = tempfile::tempdir().unwrap();
    let barrier = directory.path().join("abandoned");
    let release = gate(&barrier);
    let env = [
        (ACP_CHILD_ENV.into(), "drain".into()),
        (BARRIER.into(), barrier.to_str().unwrap().into()),
    ];
    let client = anima_acp::AcpAgentClient::spawn(
        std::env::current_exe().unwrap().to_str().unwrap(),
        &["--exact", ACP_CHILD_TEST, "--quiet", "--nocapture"],
        Some(&env),
    )
    .unwrap();
    client.initialize().unwrap();
    let session = client.new_session(None).unwrap();
    let turn = client.prompt_turn(&session, "first").unwrap();
    let permissions = client.permission_requests();
    let pending = permissions
        .lock()
        .unwrap()
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    drop(turn);
    wait_for(&barrier.with_extension("denied")).await;
    assert!(matches!(
        client.answer_permission(&pending.request_id, anima_acp::PromptDecision::AllowOnce),
        Err(anima_acp::AcpError::UnknownPermissionRequest(_))
    ));
    assert!(matches!(
        client.prompt_turn(&session, "premature"),
        Err(anima_acp::AcpError::PromptInProgress(_))
    ));
    assert!(permissions.lock().unwrap().try_recv().is_err());
    drop(release);
    // A subsequent RPC on this sequential child proves it sent the first
    // terminal response and the reader processed that response in wire order.
    client.initialize().unwrap();
    assert_eq!(
        client.prompt(&session, "second").unwrap().final_text,
        "Hello agent"
    );
    client.close();
}

#[tokio::test]
async fn acp_cancel_without_a_terminal_response_retires_the_session_and_child() {
    let (directory, runtime) = profile().await;
    let h = runtime.handle();
    let barrier = directory.path().join("unresponsive");
    let _gate = gate(&barrier);
    let mut edit = mock_acp_edit("writer", "ignore-cancel");
    edit.env
        .as_mut()
        .unwrap()
        .insert(BARRIER.into(), barrier.to_str().unwrap().into());
    h.save_acp(edit).await.unwrap();
    let consent = h
        .confirm_integration_start(IntegrationKind::Acp, "writer")
        .unwrap();
    let session = h.acp_start("writer", consent).await.unwrap();
    let prompt = tokio::spawn({
        let h = h.clone();
        let id = session.id.clone();
        async move { h.acp_prompt(&id, "hold".into()).await }
    });
    wait_for(&barrier).await;
    h.acp_cancel(&session.id).await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(1), prompt)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(result, Err(IntegrationError::Expired)));
    assert!(matches!(
        h.acp_prompt(&session.id, "premature".into()).await,
        Err(IntegrationError::Busy)
    ));
    let exited = tokio::task::spawn_blocking(move || std::fs::File::open(barrier).unwrap().lock());
    tokio::time::timeout(Duration::from_secs(4), exited)
        .await
        .expect("cancelled child still running")
        .unwrap()
        .unwrap();
    assert!(h.acp_sessions().await.unwrap().is_empty());
    assert!(matches!(
        h.acp_prompt(&session.id, "again".into()).await,
        Err(IntegrationError::NotFound)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn stopped_acp_and_shutdown_mcp_reap_children_blocked_on_large_writes() {
    let (directory, runtime) = profile().await;
    let h = runtime.handle();
    let acp = directory.path().join("acp-blocked");
    let mcp = directory.path().join("mcp-blocked");
    let _acp_gate = gate(&acp);
    let _mcp_gate = gate(&mcp);
    let mut edit = mock_acp_edit("writer", "block");
    edit.env
        .as_mut()
        .unwrap()
        .insert(BARRIER.into(), acp.to_str().unwrap().into());
    h.save_acp(edit).await.unwrap();
    let consent = h
        .confirm_integration_start(IntegrationKind::Acp, "writer")
        .unwrap();
    let session = h.acp_start("writer", consent).await.unwrap();
    let prompt = tokio::spawn({
        let h = h.clone();
        let id = session.id.clone();
        async move { h.acp_prompt(&id, "a".repeat(2 * 1024 * 1024)).await }
    });
    wait_for(&acp).await;
    let short = Duration::from_secs(2);
    tokio::time::timeout(short, h.acp_stop(&session.id))
        .await
        .unwrap()
        .unwrap();
    assert!(prompt.await.unwrap().is_err());
    std::fs::File::open(&acp)
        .unwrap()
        .try_lock()
        .expect("ACP child still running");
    assert!(h.acp_sessions().await.unwrap().is_empty());

    let mut edit = mock_edit("tools");
    edit.env = Some(BTreeMap::from([
        (MCP_CHILD_ENV.into(), "block".into()),
        (BARRIER.into(), mcp.to_str().unwrap().into()),
    ]));
    h.save_mcp(edit).await.unwrap();
    let consent = h
        .confirm_integration_start(IntegrationKind::Mcp, "tools")
        .unwrap();
    h.mcp_start("tools", consent).await.unwrap();
    h.mcp_tools("tools").await.unwrap();
    let call = tokio::spawn(async move {
        h.mcp_call(
            "tools",
            "read_file",
            json!({"path":"b".repeat(2 * 1024 * 1024)}),
        )
        .await
    });
    wait_for(&mcp).await;
    tokio::time::timeout(short, runtime.shutdown())
        .await
        .unwrap()
        .unwrap();
    assert!(call.await.unwrap().is_err());
    std::fs::File::open(&mcp)
        .unwrap()
        .try_lock()
        .expect("MCP child still running");
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let reopened = tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        reopened.handle().mcp_peers().await.unwrap()[0].state,
        PeerState::Stopped
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_prompt_accumulates_streamed_chunks_without_event_buffer() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_acp(mock_acp_edit("mock", "echo"))
        .await
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Acp, "mock")
        .unwrap();
    let session = handle.acp_start("mock", consent).await.unwrap();
    let first = handle.acp_prompt(&session.id, "one".into()).await.unwrap();
    let second = handle.acp_prompt(&session.id, "two".into()).await.unwrap();
    assert_eq!(first, "Hello agent");
    assert_eq!(second, "Hello agent");
    assert!(!first.contains("permission"));
    handle.acp_stop(&session.id).await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_blank_token_save_preserves_existing_token_and_local_mode() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_discord(DiscordEdit {
            settings: DiscordSettings::default().public_view(),
            token: SecretUpdate::Set(SECRET.into()),
        })
        .await
        .unwrap();
    let mut view = handle.discord_settings().await.unwrap();
    assert_eq!(view.execution_mode, "local");
    view.owner_username = "owner".into();
    handle
        .save_discord(DiscordEdit {
            settings: view,
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    let saved = handle.discord_settings().await.unwrap();
    assert!(saved.has_token);
    assert_eq!(saved.execution_mode, "local");
    assert_eq!(saved.owner_username, "owner");
    assert!(!format!("{saved:?}").contains(SECRET));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_typed_token_is_stored_write_only_and_public_view_never_echoes() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_discord(DiscordEdit {
            settings: DiscordSettings::default().public_view(),
            token: SecretUpdate::Set(SECRET.into()),
        })
        .await
        .unwrap();
    let stored = stored_setting(&directory, DiscordSettings::KEY).unwrap();
    assert_eq!(stored["token"], SECRET);
    let view = handle.discord_settings().await.unwrap();
    assert!(view.has_token);
    assert!(!format!("{view:?}").contains(SECRET));
    assert!(!serde_json::to_string(&view).unwrap().contains(SECRET));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_masked_disable_preserves_the_token_without_granting_start_permission() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut settings = handle.discord_settings().await.unwrap();
    assert!(!settings.has_token);
    assert!(serde_json::to_value(&settings)
        .unwrap()
        .get("token")
        .is_none());
    settings.enabled = true;
    settings.owner_username = "alice".into();
    settings.chat_mode = "steer".into();
    settings.vision_enabled = false;
    handle
        .save_discord(DiscordEdit {
            settings,
            token: SecretUpdate::Set(SECRET.into()),
        })
        .await
        .unwrap();
    let other = handle
        .confirm_integration_start(IntegrationKind::Mcp, "discord")
        .unwrap();
    assert!(matches!(
        handle.discord_start(other).await,
        Err(IntegrationError::ConsentRequired)
    ));
    let stale = handle
        .confirm_integration_start(IntegrationKind::Discord, "discord")
        .unwrap();
    let mut settings = handle.discord_settings().await.unwrap();
    assert!(settings.enabled && settings.has_token);
    settings.enabled = false;
    settings.has_token = false;
    handle
        .save_discord(DiscordEdit {
            settings,
            token: SecretUpdate::Set(MCP_SECRET_MASK.into()),
        })
        .await
        .unwrap();
    assert!(matches!(
        handle.discord_start(stale).await,
        Err(IntegrationError::ConsentExpired)
    ));
    let view = serde_json::to_value(handle.discord_settings().await.unwrap()).unwrap();
    assert_eq!(view["enabled"], false);
    assert_eq!(view["hasToken"], true);
    assert_eq!(view["executionMode"], "local");
    assert_eq!(view["ownerUsername"], "alice");
    assert_eq!(view["chatMode"], "steer");
    assert_eq!(view["visionEnabled"], false);
    assert!(view.get("token").is_none() && !view.to_string().contains(SECRET));
    assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap()["token"] == SECRET);
    let status = handle.discord_status().await.unwrap();
    assert!(status.has_token && !status.running && !status.available);
    runtime.shutdown().await.unwrap();
}

fn integration_archive() -> Vec<u8> {
    let manifest =
        br#"{"format":"airi-vault","version":1,"includes_secrets":false,"domains":["settings"]}"#;
    let rows = serde_json::to_vec(&json!([
        {"key": GeneralSettings::KEY, "value": {"language":"fr"}},
        {"key": McpSettings::KEY, "value": {"injected":{"command":"/never-execute", "env":{"NAME":SECRET}}}},
        {"key": DiscordSettings::KEY, "value":{"enabled":true,"token":SECRET}},
        {"key": TwitterSettings::KEY, "value":{"enabled":true,"apiKey":SECRET,"apiSecret":SECRET,
            "accessToken":SECRET,"accessTokenSecret":SECRET}}
    ])).unwrap();
    anima_core::vault::zip_stored(&[
        ("manifest.json", manifest),
        ("settings/settings.json", &rows),
    ])
    .unwrap()
}

async fn import_into_empty_profile(
    directory: &tempfile::TempDir,
    handle: &anima_runtime::RuntimeHandle,
) {
    let review = handle.inspect_vault(integration_archive()).await.unwrap();
    handle
        .apply_vault(review, ImportDecision::Confirm)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        handle.settings::<GeneralSettings>().await.unwrap().language,
        "fr"
    );
    assert!(handle.mcp_peers().await.unwrap().is_empty());
    assert!(stored_setting(directory, McpSettings::KEY).is_none());
    for key in [DiscordSettings::KEY, TwitterSettings::KEY] {
        assert!(stored_setting(directory, key).unwrap() == json!({"enabled":true}));
    }
}

#[tokio::test]
async fn foreign_vault_consent_cannot_write_or_replace_private_sections() {
    let (origin_dir, origin) = profile().await;
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let originals = [
        (
            McpSettings::KEY,
            json!({"local":{"command":"/original", "env":{"KEY":"saved-env"}}}),
        ),
        (
            DiscordSettings::KEY,
            json!({"enabled":false,"token":"saved-token"}),
        ),
        (
            TwitterSettings::KEY,
            json!({"enabled":false,"apiKey":"saved-key"}),
        ),
    ];
    for (key, value) in &originals {
        write_setting(&directory, key, value.clone());
    }
    let review = origin
        .handle()
        .inspect_vault(integration_archive())
        .await
        .unwrap();
    assert!(matches!(
        handle.apply_vault(review, ImportDecision::Confirm).await,
        Err(TransferError::WrongProfile)
    ));
    assert!(handle
        .saved_settings::<GeneralSettings>()
        .await
        .unwrap()
        .is_none());
    for (key, value) in &originals {
        assert!(&stored_setting(&directory, key).unwrap() == value);
    }
    // A review performed in the destination can import the public sibling,
    // but even that consent does not authorize replacing private records.
    let review = handle.inspect_vault(integration_archive()).await.unwrap();
    handle
        .apply_vault(review, ImportDecision::Confirm)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        handle.settings::<GeneralSettings>().await.unwrap().language,
        "fr"
    );
    for (key, value) in originals {
        assert!(stored_setting(&directory, key).unwrap() == value);
    }
    // The origin still has no settings. With no existing rows to skip, a
    // valid local review must still exclude the injected credentials.
    import_into_empty_profile(&origin_dir, &origin.handle()).await;
    origin.shutdown().await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn public_preferences_can_transfer_but_imports_cannot_install_integration_secrets() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    import_into_empty_profile(&directory, &handle).await;
    let discord = handle.discord_settings().await.unwrap();
    assert!(discord.enabled && !discord.has_token);

    // An explicit local edit can store credentials. Neither the public
    // projections nor an exported settings companion can carry them back out.
    handle
        .save_discord(DiscordEdit {
            settings: discord,
            token: SecretUpdate::Set(SECRET.into()),
        })
        .await
        .unwrap();
    handle
        .save_mcp(McpEdit {
            name: "local".into(),
            command: SecretUpdate::Set("/never-execute".into()),
            env: Some(BTreeMap::from([("NAME".into(), SECRET.into())])),
            ..Default::default()
        })
        .await
        .unwrap();
    write_setting(
        &directory,
        TwitterSettings::KEY,
        json!({"enabled":true, "apiKey":SECRET}),
    );
    let discord = serde_json::to_value(handle.discord_settings().await.unwrap()).unwrap();
    assert_eq!(discord["hasToken"], true);
    assert!(discord.get("token").is_none() && !discord.to_string().contains(SECRET));
    let peers = handle.mcp_peers().await.unwrap();
    assert!(peers[0].has_secrets && !format!("{peers:?}").contains(SECRET));
    let export = handle
        .collect_vault(ArchiveSelection::try_from_domains(&["chats"]).unwrap())
        .await
        .unwrap();
    assert!(!export
        .windows(SECRET.len())
        .any(|part| part == SECRET.as_bytes()));
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(export)).unwrap();
    let rows: Vec<Value> =
        serde_json::from_reader(archive.by_name("settings/settings.json").unwrap()).unwrap();
    assert!(!rows.iter().any(|row| row["key"] == McpSettings::KEY));
    let twitter = rows
        .iter()
        .find(|row| row["key"] == TwitterSettings::KEY)
        .unwrap();
    assert!(
        serde_json::from_str::<Value>(twitter["value"].as_str().unwrap()).unwrap()
            == json!({"enabled":true})
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_chosen_enums_persist_through_settings_save() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut view = DiscordSettings::default().public_view();
    view.execution_mode = "remote".into();
    view.chat_mode = "followup".into();
    view.voice_mode = "puppet".into();
    view.voice_call = "gemini".into();
    handle
        .save_discord(DiscordEdit {
            settings: view,
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    let saved = handle.discord_settings().await.unwrap();
    assert_eq!(saved.execution_mode, "remote");
    assert_eq!(saved.chat_mode, "followup");
    assert_eq!(saved.voice_mode, "puppet");
    assert_eq!(saved.voice_call, "gemini");
    assert!(!saved.has_token);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_start_with_consent_reports_unavailable_and_stop_clears_pending() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Discord, "discord")
        .unwrap();
    assert!(matches!(
        handle.discord_start(consent).await,
        Err(IntegrationError::Unavailable)
    ));
    handle.discord_stop().await.unwrap();
    let status = handle.discord_status().await.unwrap();
    assert!(!status.running);
    assert!(!status.available);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_save_preserves_unrelated_stored_keys_while_editing_enabled_and_owner() {
    let (directory, runtime) = profile().await;
    write_setting(
        &directory,
        DiscordSettings::KEY,
        json!({
            "enabled": true,
            "executionMode": "remote",
            "ownerUsername": "alice",
            "ownerUserId": "12345",
            "lastRegisteredVersion": 7,
            "chatMode": "collect",
            "voiceMode": "none",
            "voiceCall": "classic",
            "visionEnabled": true,
            "dmsEnabled": false,
            "token": SECRET,
            "customOptions": {"nested": ["a", "b"]},
        }),
    );
    let handle = runtime.handle();
    let mut view = handle.discord_settings().await.unwrap();
    assert!(view.has_token);
    view.enabled = false;
    view.owner_username = "bob".into();
    handle
        .save_discord(DiscordEdit {
            settings: view,
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    let stored = stored_setting(&directory, DiscordSettings::KEY).unwrap();
    assert_eq!(stored["enabled"], false);
    assert_eq!(stored["ownerUsername"], "bob");
    assert_eq!(stored["ownerUserId"], "12345");
    assert_eq!(stored["lastRegisteredVersion"], 7);
    assert_eq!(stored["customOptions"], json!({"nested": ["a", "b"]}));
    assert_eq!(stored["token"], SECRET);
    assert!(!stored.to_string().contains("hasToken"));
    runtime.shutdown().await.unwrap();
}
