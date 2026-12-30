// SPDX-License-Identifier: MIT

//! Integration behavior migrated from the legacy daemon core, gateway and
//! Flutter Discord patch tests: settings projections, secret masking, ACP
//! registry lifecycle and real stdio MCP/ACP round trips.

use anima_core::settings::{DiscordSettings, DiscordSettingsView, SettingsSection};
use anima_runtime::integrations::{
    AcpEdit, DiscordEdit, IntegrationError, IntegrationKind, McpEdit, McpTransport, PeerState,
    PermissionDecision, SecretUpdate,
};
use anima_runtime::{ProfilePaths, Runtime};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::time::Duration;

const SECRET: &str = "MT-legacy-secret-never-public-9931";
const MCP_MOCK_ENV: &str = "ANIMA_RUNTIME_MCP_MOCK_CHILD";
const ACP_MOCK_ENV: &str = "ANIMA_RUNTIME_ACP_MOCK_CHILD";
const MCP_MOCK_TEST: &str = "mcp_stdio_child_mock_server";
const ACP_MOCK_TEST: &str = "acp_stdio_child_mock_agent";

async fn open_profile(directory: &tempfile::TempDir) -> Runtime {
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap()
}

async fn profile() -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let runtime = open_profile(&directory).await;
    (directory, runtime)
}

fn settings_blob(directory: &tempfile::TempDir, key: &str) -> Option<Value> {
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .query_row("select value from settings where key = ?1", [key], |row| {
            row.get::<_, String>(0)
        })
        .ok()
        .map(|raw| serde_json::from_str(&raw).unwrap())
}

fn write_mcp(directory: &tempfile::TempDir, value: Value) {
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values ('settings/mcp', ?1, 0)
             on conflict(key) do update set value = excluded.value",
            [value.to_string()],
        )
        .unwrap();
}

fn mcp_edit(name: &str, enabled: bool) -> McpEdit {
    McpEdit {
        name: name.into(),
        enabled,
        ..McpEdit::default()
    }
}

// Standalone stdio MCP server: this same test executable re-enters and serves
// the JSON-RPC requests over stdin/stdout when the marker variable is set.
#[test]
fn mcp_stdio_child_mock_server() {
    if std::env::var(MCP_MOCK_ENV).is_err() {
        return;
    }
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out);
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = msg.get("id") else { continue };
        let mut reply = match msg["method"].as_str().unwrap_or_default() {
            "initialize" => json!({"result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "observatory", "version": "0.1.0"},
            }}),
            "tools/list" => json!({"result": {"tools": [{
                "name": "observatory_add",
                "description": "Adds two numbers",
                "inputSchema": {"type": "object", "properties": {
                    "a": {"type": "number"}, "b": {"type": "number"},
                }},
            }]}}),
            "tools/call" => {
                let a = msg["params"]["arguments"]["a"].as_i64().unwrap_or(0);
                let b = msg["params"]["arguments"]["b"].as_i64().unwrap_or(0);
                json!({"result": {
                    "content": [{"type": "text", "text": format!("sum={}", a + b)}],
                    "structuredContent": {"sum": a + b},
                    "isError": false,
                }})
            }
            _ => json!({"error": {"code": -32601, "message": "Method not found"}}),
        };
        reply["jsonrpc"] = json!("2.0");
        reply["id"] = id.clone();
        let _ = writeln!(out, "{reply}");
        let _ = out.flush();
    }
}

// Standalone stdio ACP agent: same re-exec pattern as the MCP mock. Echoes
// prompt text as chunks; `perm` prompts a permission request first.
#[test]
fn acp_stdio_child_mock_agent() {
    if std::env::var(ACP_MOCK_ENV).is_err() {
        return;
    }
    let mode = std::env::var(ACP_MOCK_ENV).unwrap_or_default();
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out);
    let mut input = std::io::stdin().lock().lines();
    while let Some(Ok(line)) = input.next() {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = msg.get("id") else { continue };
        let sid = msg["params"]["sessionId"].clone();
        let send = |out: &mut std::io::StdoutLock<'_>, value: Value| {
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
                "agentInfo": {"name": "mock-acp", "version": "0.0.1"},
            }}),
            "session/new" => json!({"result": {"sessionId": "remote-session-1"}}),
            "session/prompt" => {
                if mode == "perm" {
                    send(
                        &mut out,
                        json!({
                            "jsonrpc": "2.0", "id": 9001, "method": "session/request_permission",
                            "params": {
                                "sessionId": sid,
                                "toolCall": {"toolCallId": "tc-1", "title": "Read file", "kind": "read", "status": "pending"},
                                "options": [
                                    {"optionId": "allow-1", "name": "Allow once", "kind": "allow_once"},
                                    {"optionId": "reject-1", "name": "Reject once", "kind": "reject_once"},
                                ],
                            },
                        }),
                    );
                    let choice = input
                        .next()
                        .and_then(|line| serde_json::from_str::<Value>(&line.ok()?).ok())
                        .and_then(|reply| {
                            reply["result"]["outcome"]["optionId"]
                                .as_str()
                                .map(str::to_owned)
                        });
                    send(
                        &mut out,
                        json!({
                            "jsonrpc": "2.0", "method": "session/update",
                            "params": {"sessionId": sid, "update": {
                                "sessionUpdate": "agent_message_chunk",
                                "content": {"type": "text", "text": format!("choice:{}", choice.unwrap_or_default())},
                            }},
                        }),
                    );
                } else {
                    let text = msg["params"]["prompt"][0]["text"]
                        .as_str()
                        .unwrap_or_default();
                    for word in text.split(' ') {
                        send(
                            &mut out,
                            json!({
                                "jsonrpc": "2.0", "method": "session/update",
                                "params": {"sessionId": sid, "update": {
                                    "sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text", "text": format!("echo:{word} ")},
                                }},
                            }),
                        );
                    }
                }
                json!({"result": {"stopReason": "end_turn"}})
            }
            "session/cancel" => continue,
            "session/close" => json!({"result": {}}),
            _ => {
                send(
                    &mut out,
                    json!({"jsonrpc": "2.0", "id": id, "error": {
                        "code": -32601, "message": "unsupported",
                    }}),
                );
                continue;
            }
        };
        send(
            &mut out,
            json!({"jsonrpc": "2.0", "id": id, "result": reply["result"]}),
        );
    }
}

fn mock_mcp_edit(name: &str) -> McpEdit {
    McpEdit {
        name: name.into(),
        enabled: true,
        transport: McpTransport::Stdio,
        command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
        args: Some(vec![
            "--exact".into(),
            MCP_MOCK_TEST.into(),
            "--quiet".into(),
            "--nocapture".into(),
        ]),
        env: Some(BTreeMap::from([(MCP_MOCK_ENV.into(), "1".into())])),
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
            ACP_MOCK_TEST.into(),
            "--quiet".into(),
            "--nocapture".into(),
        ]),
        env: Some(BTreeMap::from([(ACP_MOCK_ENV.into(), mode.into())])),
        ..AcpEdit::default()
    }
}

#[tokio::test]
async fn discord_patch_projection_is_idempotent_and_keeps_ordinary_settings() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    let base = DiscordSettings::default().public_view();
    let mut edited = base.clone();
    enabled_patch(&mut edited);
    handle
        .save_discord(DiscordEdit {
            settings: edited.clone(),
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    let first = handle.discord_settings().await.unwrap();
    assert_enabled_roundtrip(&first);
    handle
        .save_discord(DiscordEdit {
            settings: first.clone(),
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    let second = handle.discord_settings().await.unwrap();
    assert_eq!(second, first);
    assert_enabled_roundtrip(&second);
    assert!(!second.has_token);
    runtime.shutdown().await.unwrap();
}

fn enabled_patch(settings: &mut DiscordSettingsView) {
    settings.enabled = true;
    settings.execution_mode = "remote".into();
    settings.chat_mode = "collect".into();
    settings.owner_username = "owner".into();
    settings.owner_user_id = "123456789".into();
    settings.last_registered_version = 7;
    settings.voice_mode = "voicenote".into();
    settings.voice_call = "classic".into();
    settings.vision_enabled = true;
    settings.dms_enabled = true;
}

fn assert_enabled_roundtrip(view: &DiscordSettingsView) {
    assert!(view.enabled);
    assert_eq!(view.execution_mode, "remote");
    assert_eq!(view.chat_mode, "collect");
    assert_eq!(view.owner_username, "owner");
    assert_eq!(view.owner_user_id, "123456789");
    assert_eq!(view.last_registered_version, 7);
    assert_eq!(view.voice_mode, "voicenote");
    assert_eq!(view.voice_call, "classic");
    assert!(view.vision_enabled);
    assert!(view.dms_enabled);
}

#[tokio::test]
async fn discord_enabled_persists_across_reopen() {
    let directory = tempfile::tempdir().unwrap();
    {
        let runtime = open_profile(&directory).await;
        let handle = runtime.handle();
        let mut settings = DiscordSettings::default().public_view();
        enabled_patch(&mut settings);
        handle
            .save_discord(DiscordEdit {
                settings: settings.clone(),
                token: SecretUpdate::Set(SECRET.into()),
            })
            .await
            .unwrap();
        assert!(handle.discord_settings().await.unwrap().enabled);
        runtime.shutdown().await.unwrap();
    }
    // Reopen the same data directory with a fresh runtime: the enabled flag and
    // metadata must be restored, not reset.
    let runtime = open_profile(&directory).await;
    let handle = runtime.handle();
    let view = handle.discord_settings().await.unwrap();
    assert_enabled_roundtrip(&view);
    assert!(view.has_token);
    assert!(!format!("{view:?}").contains(SECRET));
    // A sibling edit that keeps the stored token must not drop the enabled
    // flag or metadata, and must not project the token into the wire view.
    let mut sibling = view.clone();
    sibling.owner_username = "renamed".into();
    handle
        .save_discord(DiscordEdit {
            settings: sibling,
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    let after = handle.discord_settings().await.unwrap();
    assert!(after.enabled);
    assert_eq!(after.owner_username, "renamed");
    assert_eq!(after.execution_mode, "remote");
    assert_eq!(after.last_registered_version, 7);
    assert!(after.has_token);
    assert!(!format!("{after:?}").contains(SECRET));
    let stored = settings_blob(&directory, DiscordSettings::KEY).unwrap();
    assert_eq!(stored["token"], SECRET);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_token_is_dropped_from_public_projection_after_explicit_entry() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_discord(DiscordEdit {
            settings: DiscordSettings::default().public_view(),
            token: SecretUpdate::Set("tok".into()),
        })
        .await
        .unwrap();
    let view = handle.discord_settings().await.unwrap();
    assert!(view.has_token);
    assert!(serde_json::to_value(&view).unwrap().get("token").is_none());
    let mut copy = view.clone();
    copy.has_token = false;
    handle
        .save_discord(DiscordEdit {
            settings: copy,
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    let second = handle.discord_settings().await.unwrap();
    assert!(second.has_token);
    assert_eq!(second, view);
    assert!(serde_json::to_value(second).unwrap().get("token").is_none());
    let stored = settings_blob(&directory, DiscordSettings::KEY).unwrap();
    assert_eq!(stored["token"], "tok");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_view_and_edit_never_carry_token_strings() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    let edit = DiscordEdit {
        settings: DiscordSettings::default().public_view(),
        token: SecretUpdate::Set(SECRET.into()),
    };
    assert!(!format!("{edit:?}").contains(SECRET));
    handle.save_discord(edit).await.unwrap();
    let view = handle.discord_settings().await.unwrap();
    assert!(!format!("{view:?}").contains(SECRET));
    assert!(view.has_token);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_repeated_identical_saves_preserve_exact_settings() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut settings: DiscordSettingsView = DiscordSettings::default().public_view();
    settings.execution_mode = "remote".into();
    settings.voice_mode = "voicenote".into();
    settings.vision_enabled = true;
    handle
        .save_discord(DiscordEdit {
            settings: settings.clone(),
            token: SecretUpdate::Set("t".into()),
        })
        .await
        .unwrap();
    handle
        .save_discord(DiscordEdit {
            settings: settings.clone(),
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    let stored = handle.discord_settings().await.unwrap();
    assert_eq!(stored.execution_mode, "remote");
    assert_eq!(stored.voice_mode, "voicenote");
    assert!(stored.vision_enabled);
    assert!(stored.has_token);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_noop_does_not_inject_defaults_and_reopen_invalidates_old_editor() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    for token in [
        SecretUpdate::Keep,
        SecretUpdate::Clear,
        SecretUpdate::Set(" \t".into()),
    ] {
        handle
            .save_discord(DiscordEdit {
                token,
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(settings_blob(&directory, DiscordSettings::KEY).is_none());
    }
    let (settings, old) = handle.discord_snapshot().await.unwrap();
    runtime.shutdown().await.unwrap();
    let reopened = open_profile(&directory).await;
    let handle = reopened.handle();
    let (current, _) = handle.discord_snapshot().await.unwrap();
    assert_eq!(current, settings);
    assert!(matches!(
        handle
            .save_discord_if_current(
                old,
                DiscordEdit {
                    settings,
                    token: SecretUpdate::Set(SECRET.into()),
                },
            )
            .await,
        Err(IntegrationError::Stale)
    ));
    assert!(settings_blob(&directory, DiscordSettings::KEY).is_none());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_save_rejects_unknown_modes_without_persisting() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut settings = DiscordSettings::default().public_view();
    settings.chat_mode = "not-a-mode".into();
    let error = handle
        .save_discord(DiscordEdit {
            settings,
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap_err();
    assert!(matches!(error, IntegrationError::Invalid));
    assert!(settings_blob(&directory, DiscordSettings::KEY).is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_status_is_token_free_and_never_reports_running() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_discord(DiscordEdit {
            settings: DiscordSettings::default().public_view(),
            token: SecretUpdate::Set(SECRET.into()),
        })
        .await
        .unwrap();
    let status = handle.discord_status().await.unwrap();
    assert!(!status.running);
    assert!(!status.available);
    assert!(status.has_token);
    let text = format!("{status:?}");
    assert!(!text.contains(SECRET));
    assert!(!text.contains("token: Some"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_peers_list_only_saved_servers_with_enabled_flags() {
    let (directory, runtime) = profile().await;
    write_mcp(
        &directory,
        json!({
            "on": {"transport": "stdio", "command": "a", "enabled": true},
            "off": {"transport": "stdio", "command": "b", "enabled": false},
        }),
    );
    let handle = runtime.handle();
    let peers = handle.mcp_peers().await.unwrap();
    let names: Vec<_> = peers
        .iter()
        .map(|peer| (peer.name.as_str(), peer.enabled))
        .collect();
    assert_eq!(names, [("off", false), ("on", true)]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_config_edit_preserves_sibling_server_and_masks_nothing_in_projection() {
    let (directory, runtime) = profile().await;
    write_mcp(
        &directory,
        json!({
            "filesystem": {
                "transport": "stdio", "command": "npx",
                "args": ["-y", "srv"],
                "env": {"API_KEY": "ENV-SECRET"},
                "headers": {"Authorization": "HEADER-SECRET"},
                "token": "TOKEN-SECRET",
            },
        }),
    );
    let handle = runtime.handle();
    let peers = handle.mcp_peers().await.unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "filesystem");
    assert!(peers[0].enabled);
    assert!(peers[0].has_secrets);
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert_eq!(peers[0].transport, Some(McpTransport::Stdio));
    let text = format!("{peers:?}");
    for secret in ["npx", "srv", "ENV-SECRET", "HEADER-SECRET", "TOKEN-SECRET"] {
        assert!(!text.contains(secret), "leaked {secret}: {text}");
    }
    handle
        .save_mcp(McpEdit {
            name: "filesystem".into(),
            enabled: true,
            command: SecretUpdate::Set("node".into()),
            ..McpEdit::default()
        })
        .await
        .unwrap();
    let stored = settings_blob(&directory, "settings/mcp").unwrap();
    assert_eq!(stored["filesystem"]["command"], "node");
    assert_eq!(stored["filesystem"]["token"], "TOKEN-SECRET");
    assert_eq!(stored["filesystem"]["env"]["API_KEY"], "ENV-SECRET");
    assert_eq!(
        stored["filesystem"]["headers"]["Authorization"],
        "HEADER-SECRET"
    );
    assert_eq!(stored["filesystem"]["args"][1], "srv");
    let peers = handle.mcp_peers().await.unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "filesystem");
    assert!(peers[0].enabled && peers[0].has_secrets);
    assert_eq!(peers[0].state, PeerState::Stopped);
    let text = format!("{peers:?}");
    for secret in ["node", "srv", "ENV-SECRET", "HEADER-SECRET", "TOKEN-SECRET"] {
        assert!(!text.contains(secret), "leaked {secret}: {text}");
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_peer_states_never_expose_stored_arguments() {
    let (directory, runtime) = profile().await;
    write_mcp(
        &directory,
        json!({
            "proxy": {
                "transport": "stdio", "command": "node",
                "args": [
                    "server.js",
                    "--token=CLI-TOKEN-SECRET",
                    "--api-key=CLI-KEY-SECRET",
                    "--port=8080",
                    "--verbose",
                    "--token", "TWO-TOKEN-SECRET",
                    "--api-key", "TWO-KEY-SECRET",
                    "--authorization", "AUTH-SECRET",
                    "--port", "8080",
                ],
            },
        }),
    );
    let handle = runtime.handle();
    let peers = handle.mcp_peers().await.unwrap();
    let text = format!("{peers:?}");
    for secret in [
        "CLI-TOKEN-SECRET",
        "CLI-KEY-SECRET",
        "TWO-TOKEN-SECRET",
        "TWO-KEY-SECRET",
        "AUTH-SECRET",
    ] {
        assert!(!text.contains(secret), "leaked {secret}: {text}");
    }
    let stored = settings_blob(&directory, "settings/mcp").unwrap();
    assert_eq!(stored["proxy"]["args"][1], "--token=CLI-TOKEN-SECRET");
    assert_eq!(stored["proxy"]["args"][6], "TWO-TOKEN-SECRET");
    assert_eq!(stored["proxy"]["args"][8], "TWO-KEY-SECRET");
    assert_eq!(stored["proxy"]["args"][10], "AUTH-SECRET");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_peer_states_never_expose_bearer_or_space_separated_secrets() {
    let (directory, runtime) = profile().await;
    write_mcp(
        &directory,
        json!({
            "proxy": {
                "transport": "stdio", "command": "node",
                "args": ["server.js", "Authorization: Bearer ABC.def.ghi", "--auth SUPER-SECRET", "--port=8080"],
            },
        }),
    );
    let handle = runtime.handle();
    let peers = handle.mcp_peers().await.unwrap();
    let text = format!("{peers:?}");
    assert!(!text.contains("ABC.def.ghi"), "{text}");
    assert!(!text.contains("SUPER-SECRET"), "{text}");
    let stored = settings_blob(&directory, "settings/mcp").unwrap();
    assert_eq!(
        stored["proxy"]["args"][1],
        "Authorization: Bearer ABC.def.ghi"
    );
    assert_eq!(stored["proxy"]["args"][2], "--auth SUPER-SECRET");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_save_rejects_malformed_stored_configuration() {
    let (directory, runtime) = profile().await;
    write_mcp(&directory, json!(["not", "a", "map"]));
    let handle = runtime.handle();
    assert!(matches!(
        handle.mcp_peers().await,
        Err(IntegrationError::Storage)
    ));
    assert!(matches!(
        handle.save_mcp(mcp_edit("x", true)).await,
        Err(IntegrationError::Storage)
    ));

    write_mcp(
        &directory,
        json!({
            "filesystem": {
                "transport": "stdio", "command": "npx", "enabled": true,
                "env": ["API_KEY"],
                "headers": {"Authorization": "HEADER-SECRET"},
                "token": SECRET,
            },
        }),
    );
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let before: String = connection
        .query_row(
            "SELECT value FROM settings WHERE key='settings/mcp'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let read_error = handle.mcp_peers().await.unwrap_err();
    assert!(matches!(read_error, IntegrationError::Storage));
    assert!(!format!("{read_error:?} {read_error}").contains(SECRET));
    let save_error = handle
        .save_mcp(McpEdit {
            name: "filesystem".into(),
            enabled: true,
            command: SecretUpdate::Set("node".into()),
            ..McpEdit::default()
        })
        .await
        .unwrap_err();
    assert!(matches!(save_error, IntegrationError::Invalid));
    assert!(!format!("{save_error:?} {save_error}").contains(SECRET));
    let after: String = connection
        .query_row(
            "SELECT value FROM settings WHERE key='settings/mcp'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        after == before,
        "a rejected command edit changed the malformed MCP row"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_save_rejects_missing_command_or_url_for_its_transport() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    assert!(matches!(
        handle
            .save_mcp(McpEdit {
                name: "stdio".into(),
                enabled: true,
                transport: McpTransport::Stdio,
                ..McpEdit::default()
            })
            .await,
        Err(IntegrationError::Invalid)
    ));
    assert!(matches!(
        handle
            .save_mcp(McpEdit {
                name: "http".into(),
                enabled: true,
                transport: McpTransport::Http,
                url: SecretUpdate::Set(" ".into()),
                ..McpEdit::default()
            })
            .await,
        Err(IntegrationError::Invalid)
    ));
    assert!(handle.mcp_peers().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_save_clears_lists_with_empty_values_and_preserves_when_omitted() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut edit = mcp_edit("filesystem", true);
    edit.command = SecretUpdate::Set("node".into());
    edit.args = Some(vec!["--token=AAAA".into(), "--other".into(), "x".into()]);
    edit.env = Some(BTreeMap::from([("A".into(), "1".into())]));
    edit.headers = Some(BTreeMap::from([(
        "Authorization".into(),
        "Bearer TOK".into(),
    )]));
    handle.save_mcp(edit).await.unwrap();
    // Omitted lists keep what was stored.
    handle.save_mcp(mcp_edit("filesystem", true)).await.unwrap();
    let stored = settings_blob(&directory, "settings/mcp").unwrap();
    assert_eq!(stored["filesystem"]["args"][0], "--token=AAAA");
    assert_eq!(stored["filesystem"]["env"]["A"], "1");
    assert_eq!(
        stored["filesystem"]["headers"]["Authorization"],
        "Bearer TOK"
    );
    // Empty lists clear.
    handle
        .save_mcp(McpEdit {
            name: "filesystem".into(),
            enabled: true,
            args: Some(vec![]),
            env: Some(BTreeMap::new()),
            ..McpEdit::default()
        })
        .await
        .unwrap();
    let stored = settings_blob(&directory, "settings/mcp").unwrap();
    assert_eq!(stored["filesystem"]["args"], json!([]));
    assert_eq!(stored["filesystem"]["env"], json!({}));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_save_stores_http_headers_and_url() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut edit = mcp_edit("remote", true);
    edit.transport = McpTransport::Http;
    edit.url = SecretUpdate::Set("https://example.invalid/mcp".into());
    edit.headers = Some(BTreeMap::from([(
        "X-Gateway-Hdr".into(),
        "gw-hdr-val".into(),
    )]));
    edit.token = SecretUpdate::Set("bearer-token".into());
    handle.save_mcp(edit).await.unwrap();
    let stored = settings_blob(&directory, "settings/mcp").unwrap();
    assert_eq!(stored["remote"]["transport"], "http");
    assert_eq!(stored["remote"]["url"], "https://example.invalid/mcp");
    assert_eq!(stored["remote"]["headers"]["X-Gateway-Hdr"], "gw-hdr-val");
    assert_eq!(stored["remote"]["token"], "bearer-token");
    let peers = handle.mcp_peers().await.unwrap();
    assert_eq!(peers[0].transport, Some(McpTransport::Http));
    assert!(peers[0].has_secrets);
    assert!(!format!("{peers:?}").contains("bearer-token"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_peers_empty_when_no_registry_exists() {
    let (_directory, runtime) = profile().await;
    let peers = runtime.handle().acp_peers().await.unwrap();
    assert!(peers.is_empty());
    assert!(runtime.handle().acp_sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_peers_project_registry_without_secrets_or_launch_fields() {
    let (directory, runtime) = profile().await;
    let registry = json!({"agents": {
        "codex": {
            "command": "codex",
            "args": ["--token=CLI-SECRET", "--token", "SECRET", "--api-key", "SECOND", "--port", "8080"],
            "env": {"API_KEY": "ENV-SECRET"},
            "cwd": "/tmp/work",
            "enabled": false,
            "permissionPolicy": "auto-read",
        },
    }});
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::write(paths.data.join("acp.json"), registry.to_string()).unwrap();
    let handle = runtime.handle();
    let peers = handle.acp_peers().await.unwrap();
    let text = format!("{peers:?}");
    for secret in ["CLI-SECRET", "SECOND", "ENV-SECRET"] {
        assert!(!text.contains(secret), "leaked {secret}: {text}");
    }
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "codex");
    assert!(!peers[0].enabled);
    assert!(peers[0].has_secrets);
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert_eq!(
        std::fs::read_to_string(paths.data.join("acp.json")).unwrap(),
        registry.to_string()
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_peers_skip_entries_without_a_command() {
    let (directory, runtime) = profile().await;
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::write(
        paths.data.join("acp.json"),
        json!({"agents": {
            "broken": {"args": ["--flag"]},
            "non-map": "not an agent",
            "empty": {"command": ""},
            "ok": {"command": "true"},
        }})
        .to_string(),
    )
    .unwrap();
    let peers = runtime.handle().acp_peers().await.unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "ok");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_malformed_registry_fails_without_mutating_the_file() {
    let (directory, runtime) = profile().await;
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let path = paths.data.join("acp.json");
    std::fs::write(&path, "{not json").unwrap();
    assert!(matches!(
        runtime.handle().acp_peers().await,
        Err(IntegrationError::Storage)
    ));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{not json");
    std::fs::write(&path, json!({"nope": {}}).to_string()).unwrap();
    assert!(matches!(
        runtime.handle().acp_peers().await,
        Err(IntegrationError::Storage)
    ));
    std::fs::write(&path, json!({"agents": "nope"}).to_string()).unwrap();
    assert!(matches!(
        runtime.handle().acp_peers().await,
        Err(IntegrationError::Storage)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_save_forces_prompt_permission_policy_and_defaults() {
    let (directory, runtime) = profile().await;
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::write(paths.data.join("acp.json"), json!({"agents": {
        "agent1": {"command": "run", "permissionPolicy": "auto-read", "args": ["--token=SEKRET", "--verbose"], "env": {"K": "v"}},
        "b": {"command": "go", "enabled": false, "permissionPolicy": "auto-read", "cwd": "/tmp/x"},
    }}).to_string()).unwrap();
    let handle = runtime.handle();
    let peers = handle.acp_peers().await.unwrap();
    assert_eq!(
        peers.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["agent1", "b"]
    );
    handle
        .save_acp(AcpEdit {
            name: "agent1".into(),
            enabled: true,
            cwd: SecretUpdate::Set("/tmp/work".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let stored: Value =
        serde_json::from_str(&std::fs::read_to_string(paths.data.join("acp.json")).unwrap())
            .unwrap();
    assert_eq!(stored["agents"]["agent1"]["permissionPolicy"], "prompt");
    assert_eq!(stored["agents"]["agent1"]["command"], "run");
    assert_eq!(stored["agents"]["agent1"]["cwd"], "/tmp/work");
    assert_eq!(stored["agents"]["agent1"]["args"][0], "--token=SEKRET");
    // An empty command cannot be saved as a new ACP peer.
    assert!(matches!(
        handle
            .save_acp(AcpEdit {
                name: "empty".into(),
                enabled: true,
                ..Default::default()
            })
            .await,
        Err(IntegrationError::Invalid)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_save_replaces_and_preserves_masked_style_edits() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_acp(AcpEdit {
            name: "editor".into(),
            enabled: true,
            command: SecretUpdate::Set("codex".into()),
            args: Some(vec!["--token=AAAA".into(), "--token=BBBB".into()]),
            env: Some(BTreeMap::from([("API_KEY".into(), "ENV".into())])),
            ..Default::default()
        })
        .await
        .unwrap();
    handle
        .save_acp(AcpEdit {
            name: "editor".into(),
            enabled: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let stored: Value =
        serde_json::from_str(&std::fs::read_to_string(paths.data.join("acp.json")).unwrap())
            .unwrap();
    assert_eq!(stored["agents"]["editor"]["args"][0], "--token=AAAA");
    assert_eq!(stored["agents"]["editor"]["args"][1], "--token=BBBB");
    assert_eq!(stored["agents"]["editor"]["env"]["API_KEY"], "ENV");
    assert_eq!(stored["agents"]["editor"]["command"], "codex");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_stdio_start_lists_tools_and_calls_sum_42() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle.save_mcp(mock_mcp_edit("observatory")).await.unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Mcp, "observatory")
        .unwrap();
    handle.mcp_start("observatory", consent).await.unwrap();
    let tools = handle.mcp_tools("observatory").await.unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "observatory_add");
    let call = handle
        .mcp_call("observatory", "observatory_add", json!({"a": 19, "b": 23}))
        .await
        .unwrap();
    assert_eq!(call.text, "sum=42\n{\"sum\":42}");
    assert!(!call.is_error);
    handle.mcp_stop("observatory").await.unwrap();
    assert_eq!(
        handle.mcp_peers().await.unwrap()[0].state,
        PeerState::Stopped
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_stdio_call_rejects_unknown_tool_and_non_object_arguments() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle.save_mcp(mock_mcp_edit("observatory")).await.unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Mcp, "observatory")
        .unwrap();
    handle.mcp_start("observatory", consent).await.unwrap();
    handle.mcp_tools("observatory").await.unwrap();
    assert!(matches!(
        handle
            .mcp_call("observatory", "missing_tool", json!({}))
            .await,
        Err(IntegrationError::Invalid)
    ));
    assert!(matches!(
        handle
            .mcp_call("observatory", "observatory_add", json!([1, 2]))
            .await,
        Err(IntegrationError::Invalid)
    ));
    handle.mcp_stop("observatory").await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_start_prompt_reuses_session_and_rejects_unknown_handle() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_acp(mock_acp_edit("mock", "plain"))
        .await
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Acp, "mock")
        .unwrap();
    let session = handle.acp_start("mock", consent).await.unwrap();
    assert_eq!(session.peer, "mock");
    assert!(!session.busy);
    let first = handle
        .acp_prompt(&session.id, "hello world".into())
        .await
        .unwrap();
    assert_eq!(first.trim(), "echo:hello echo:world");
    let second = handle
        .acp_prompt(&session.id, "again".into())
        .await
        .unwrap();
    assert_eq!(second.trim(), "echo:again");
    assert!(matches!(
        handle.acp_prompt("no-such-session", "x".into()).await,
        Err(IntegrationError::NotFound)
    ));
    assert!(matches!(
        handle.acp_cancel("no-such-session").await,
        Err(IntegrationError::NotFound)
    ));
    handle.acp_stop(&session.id).await.unwrap();
    assert!(handle.acp_sessions().await.unwrap().is_empty());
    assert!(matches!(
        handle.acp_prompt(&session.id, "after stop".into()).await,
        Err(IntegrationError::NotFound)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_prompt_requires_explicit_single_use_permission_answer() {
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
    let handle_clone = handle.clone();
    let session_id = session.id.clone();
    let prompt =
        tokio::spawn(async move { handle_clone.acp_prompt(&session_id, "read it".into()).await });
    let permissions = loop {
        let found = handle.acp_permissions().await.unwrap();
        if !found.is_empty() {
            break found;
        }
        assert!(
            !prompt.is_finished(),
            "prompt ended before asking permission"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(permissions.len(), 1);
    let permission = &permissions[0];
    assert_eq!(permission.tool, "Read file");
    assert!(permission.can_allow_once);
    handle
        .acp_answer(&permission.id, PermissionDecision::AllowOnce)
        .await
        .unwrap();
    let text = prompt.await.unwrap().unwrap();
    assert_eq!(text, "choice:allow-1");
    // Replaying the same single-use approval is rejected.
    assert!(matches!(
        handle
            .acp_answer(&permission.id, PermissionDecision::AllowOnce)
            .await,
        Err(IntegrationError::Expired)
    ));
    assert!(handle.acp_permissions().await.unwrap().is_empty());
    handle.acp_stop(&session.id).await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_start_without_confirmation_launches_nothing() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_acp(mock_acp_edit("mock", "plain"))
        .await
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Acp, "mock")
        .unwrap();
    let edited = handle
        .confirm_integration_start(IntegrationKind::Acp, "mock")
        .unwrap();
    drop(consent);
    handle
        .save_acp(AcpEdit {
            name: "mock".into(),
            enabled: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(matches!(
        handle.acp_start("mock", edited).await,
        Err(IntegrationError::ConsentExpired)
    ));
    assert!(handle.acp_sessions().await.unwrap().is_empty());
    let disabled = handle
        .confirm_integration_start(IntegrationKind::Acp, "mock")
        .unwrap();
    handle
        .save_acp(AcpEdit {
            name: "mock".into(),
            enabled: false,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(matches!(
        handle.acp_start("mock", disabled).await,
        Err(IntegrationError::ConsentExpired)
    ));
    let _ = directory;
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_tools_and_call_are_only_available_while_running() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle.save_mcp(mock_mcp_edit("observatory")).await.unwrap();
    assert!(matches!(
        handle.mcp_tools("observatory").await,
        Err(IntegrationError::NotFound)
    ));
    let consent = handle
        .confirm_integration_start(IntegrationKind::Mcp, "observatory")
        .unwrap();
    handle.mcp_start("observatory", consent).await.unwrap();
    handle.mcp_stop("observatory").await.unwrap();
    assert!(matches!(
        handle.mcp_tools("observatory").await,
        Err(IntegrationError::NotFound)
    ));
    assert!(matches!(
        handle
            .mcp_call("observatory", "observatory_add", json!({"a": 1, "b": 2}))
            .await,
        Err(IntegrationError::NotFound)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_mcp_launch_reports_failure_without_hanging() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_mcp(McpEdit {
            name: "missing".into(),
            enabled: true,
            command: SecretUpdate::Set("/never-execute/missing-binary".into()),
            ..McpEdit::default()
        })
        .await
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Mcp, "missing")
        .unwrap();
    assert!(matches!(
        handle.mcp_start("missing", consent).await,
        Err(IntegrationError::Failed)
    ));
    assert_eq!(
        handle.mcp_peers().await.unwrap()[0].state,
        PeerState::Stopped
    );
    // The failed target can be retried with a fresh local confirmation.
    let retry = handle
        .confirm_integration_start(IntegrationKind::Mcp, "missing")
        .unwrap();
    assert!(matches!(
        handle.mcp_start("missing", retry).await,
        Err(IntegrationError::Failed)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_acp_launch_reports_failure_without_a_session() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_acp(AcpEdit {
            name: "missing".into(),
            enabled: true,
            command: SecretUpdate::Set("/never-execute/missing-agent".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Acp, "missing")
        .unwrap();
    assert!(matches!(
        handle.acp_start("missing", consent).await,
        Err(IntegrationError::Failed)
    ));
    assert!(handle.acp_sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}
