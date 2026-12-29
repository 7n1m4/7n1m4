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
    AcpCloseOutcome, AcpEdit, DiscordEdit, IntegrationError, IntegrationKind, McpEdit,
    McpTransport, PeerState, PermissionDecision, SecretUpdate,
};
use anima_runtime::transfer::{ArchiveSelection, ImportDecision, TransferError};
use anima_runtime::{ProfilePaths, Runtime};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::time::Duration;

#[tokio::test]
async fn registry_source_is_loopback_once_bound_and_dropped_waiters_hold_shutdown() {
    use anima_runtime::integrations::McpRegistrySource;
    for address in ["192.0.2.1:1234", "[2001:db8::1]:1234", "127.0.0.1:0"] {
        assert!(matches!(
            McpRegistrySource::isolated(address.parse().unwrap()),
            Err(IntegrationError::Invalid)
        ));
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let (seen, reached) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::park_timeout(Duration::from_millis(1));
                }
                Err(error) => panic!("registry listener: {error}"),
            }
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") {
            assert_eq!(socket.read(&mut byte).unwrap(), 1);
            request.push(byte[0]);
        }
        seen.send(String::from_utf8(request).unwrap()).unwrap();
        released.recv_timeout(Duration::from_secs(3)).unwrap();
        let body = r#"{"servers":[{"server":{"name":"io.example/shutdown-receipt"}}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let root = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    assert!(runtime.bind_mcp_registry_source(McpRegistrySource::isolated(address).unwrap()));
    assert!(!runtime.bind_mcp_registry_source(McpRegistrySource::default()));
    let handle = runtime.handle();
    let request_handle = handle.clone();
    let request = tokio::spawn(async move { request_handle.mcp_registry().await });
    let request_line = tokio::time::timeout(Duration::from_secs(2), reached)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        request_line.lines().next(),
        Some("GET /v0.1/servers?version=latest&limit=50 HTTP/1.1")
    );
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    assert!(matches!(
        handle.mcp_registry().await,
        Err(IntegrationError::Busy)
    ));
    assert!(!runtime.bind_mcp_registry_source(McpRegistrySource::isolated(address).unwrap()));
    {
        let shutdown = runtime.shutdown();
        tokio::pin!(shutdown);
        tokio::select! {
            biased;
            result = &mut shutdown => panic!("shutdown released a live registry worker: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        assert!(matches!(
            handle.mcp_registry().await,
            Err(IntegrationError::Runtime(
                anima_runtime::RuntimeError::Closed
            ))
        ));
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), shutdown)
            .await
            .unwrap()
            .unwrap();
    }
    worker.join().unwrap();
    assert!(!runtime.bind_mcp_registry_source(McpRegistrySource::isolated(address).unwrap()));
    assert!(matches!(
        handle.mcp_registry().await,
        Err(IntegrationError::Runtime(
            anima_runtime::RuntimeError::Closed
        ))
    ));
}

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

// Re-executed as a stdio MCP server. `read_file` returns the supplied path or
// selected content variants, `bad_tool` refuses and `explode` rejects with a secret.
#[test]
fn mcp_child_mock_server() {
    let Ok(mode) = std::env::var(MCP_CHILD_ENV) else {
        return;
    };
    if let Some(path) = std::env::var_os("ANIMA_RUNTIME_MCP_PROBE_PID") {
        std::fs::write(path, std::process::id().to_string()).unwrap();
    }
    let mut listed = false;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out);
    let mut input = std::io::stdin().lock();
    while let Some(Ok(line)) = (&mut input).lines().next() {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = msg.get("id") else { continue };
        if mode == "probe-hold" && msg["method"] == "initialize" {
            hold_child();
        }
        let mut reply = match msg["method"].as_str().unwrap_or_default() {
            "initialize" if mode == "probe-init-fail" => json!({"error": {
                "code": -32000, "message": SECRET,
            }}),
            "initialize" => json!({"result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "legacy-b", "version": "0.1.0"},
            }}),
            "tools/list" if mode == "probe-zero" => json!({"result": {"tools": []}}),
            "tools/list" if mode == "probe-list-fail" => json!({"error": {
                "code": -32000, "message": SECRET,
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
                "read_file" if msg["params"]["arguments"]["variant"] == "unknown-error" => {
                    json!({"result": {
                        "content": [{}, {}], "isError": true,
                    }})
                }
                "read_file" if msg["params"]["arguments"]["variant"] == "nontext" => {
                    json!({"result": {
                        "content": [{"type": "image", "mimeType": "image/png", "data": SECRET}],
                        "isError": false,
                    }})
                }
                "read_file" if msg["params"]["arguments"]["variant"] == "empty" => {
                    json!({"result": {
                        "content": [], "isError": false,
                    }})
                }
                "read_file" if msg["params"]["arguments"]["variant"] == "structured" => {
                    json!({"result": {
                        "content": [], "structuredContent": {"nested": {"answer": 42, "credential": SECRET}},
                        "isError": false,
                    }})
                }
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
                "explode" => {
                    json!({"error": {"code": -32000, "message": format!("bad token={SECRET}")}})
                }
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

#[cfg(target_os = "linux")]
#[tokio::test]
async fn mcp_connection_probe_counts_failures_and_running_authority_are_isolated() {
    let (directory, runtime) = profile().await;
    let h = runtime.handle();
    for (index, (mode, expected)) in [
        ("1", Some(3)),
        ("probe-zero", Some(0)),
        ("probe-init-fail", None),
        ("probe-list-fail", None),
        ("1", Some(3)),
    ]
    .into_iter()
    .enumerate()
    {
        let pid_file = directory.path().join(format!("probe-{index}.pid"));
        let mut edit = mock_edit("probe");
        edit.enabled = false;
        edit.env = Some(BTreeMap::from([
            (MCP_CHILD_ENV.into(), mode.into()),
            (
                "ANIMA_RUNTIME_MCP_PROBE_PID".into(),
                pid_file.to_str().unwrap().into(),
            ),
        ]));
        h.save_mcp(edit).await.unwrap();
        let consent = h
            .confirm_integration_start(IntegrationKind::Mcp, "probe")
            .unwrap();
        let result = h.mcp_test("probe", consent).await;
        match expected {
            Some(count) => assert_eq!(result.unwrap(), count),
            None => {
                let error = result.unwrap_err();
                assert!(matches!(error, IntegrationError::Failed));
                assert!(!error.to_string().contains(SECRET));
            }
        }
        let pid: u32 = std::fs::read_to_string(pid_file).unwrap().parse().unwrap();
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        let peers = h.mcp_peers().await.unwrap();
        assert_eq!(peers[0].state, PeerState::Stopped);
        assert!(!peers[0].enabled);
        assert_eq!(peers[0].discovered_tools, None);
        assert!(matches!(
            h.mcp_tools("probe").await,
            Err(IntegrationError::NotFound)
        ));
        assert!(matches!(
            h.mcp_call("probe", "read_file", json!({})).await,
            Err(IntegrationError::NotFound)
        ));
    }
    h.save_mcp(mock_edit("running")).await.unwrap();
    let consent = h
        .confirm_integration_start(IntegrationKind::Mcp, "running")
        .unwrap();
    h.mcp_start("running", consent).await.unwrap();
    assert_eq!(h.mcp_tools("running").await.unwrap().len(), 3);
    let consent = h
        .confirm_integration_start(IntegrationKind::Mcp, "running")
        .unwrap();
    assert_eq!(h.mcp_test("running", consent).await.unwrap(), 3);
    let peers = h.mcp_peers().await.unwrap();
    let running = peers.iter().find(|peer| peer.name == "running").unwrap();
    assert_eq!(running.state, PeerState::Running);
    assert_eq!(running.discovered_tools, Some(3));
    assert!(h
        .mcp_call("running", "read_file", json!({"path": "still admitted"}))
        .await
        .unwrap()
        .text
        .contains("still admitted"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn mcp_connection_probe_rejects_foreign_target_and_stale_approval_before_launch() {
    let (directory, runtime) = profile().await;
    let (_other_directory, other) = profile().await;
    let h = runtime.handle();
    let foreign = other.handle();
    let pid_file = directory.path().join("must-not-launch.pid");
    let mut edit = mock_edit("probe");
    edit.env.as_mut().unwrap().insert(
        "ANIMA_RUNTIME_MCP_PROBE_PID".into(),
        pid_file.to_str().unwrap().into(),
    );
    h.save_mcp(edit).await.unwrap();
    foreign.save_mcp(mock_edit("probe")).await.unwrap();
    let consent = foreign
        .confirm_integration_start(IntegrationKind::Mcp, "probe")
        .unwrap();
    assert!(matches!(
        h.mcp_test("probe", consent).await,
        Err(IntegrationError::ConsentRequired)
    ));
    let consent = h
        .confirm_integration_start(IntegrationKind::Mcp, "probe")
        .unwrap();
    assert!(matches!(
        h.mcp_test("different", consent).await,
        Err(IntegrationError::ConsentRequired)
    ));
    let consent = h
        .confirm_integration_start(IntegrationKind::Mcp, "probe")
        .unwrap();
    h.save_mcp(McpEdit {
        name: "probe".into(),
        enabled: false,
        ..McpEdit::default()
    })
    .await
    .unwrap();
    assert!(matches!(
        h.mcp_test("probe", consent).await,
        Err(IntegrationError::ConsentExpired)
    ));
    assert!(!pid_file.exists());
    runtime.shutdown().await.unwrap();
    other.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn mcp_connection_probe_drop_edit_and_shutdown_reap_blocked_children() {
    for action in ["drop", "edit", "shutdown"] {
        let (directory, runtime) = profile().await;
        let h = runtime.handle();
        let barrier = directory.path().join("held");
        let _gate = gate(&barrier);
        let pid_file = directory.path().join("child.pid");
        let mut edit = mock_edit("probe");
        edit.env = Some(BTreeMap::from([
            (MCP_CHILD_ENV.into(), "probe-hold".into()),
            (BARRIER.into(), barrier.to_str().unwrap().into()),
            (
                "ANIMA_RUNTIME_MCP_PROBE_PID".into(),
                pid_file.to_str().unwrap().into(),
            ),
        ]));
        h.save_mcp(edit).await.unwrap();
        let consent = h
            .confirm_integration_start(IntegrationKind::Mcp, "probe")
            .unwrap();
        let handle = h.clone();
        let task = tokio::spawn(async move { handle.mcp_test("probe", consent).await });
        wait_for(&barrier).await;
        let pid: u32 = std::fs::read_to_string(pid_file).unwrap().parse().unwrap();
        if action == "drop" {
            task.abort();
        } else if action == "edit" {
            h.save_mcp(McpEdit {
                name: "probe".into(),
                enabled: false,
                ..McpEdit::default()
            })
            .await
            .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(3), runtime.shutdown())
            .await
            .unwrap()
            .unwrap();
        let result = task.await;
        if action == "drop" {
            assert!(result.unwrap_err().is_cancelled());
        } else {
            assert!(matches!(
                result.unwrap(),
                Err(IntegrationError::Expired | IntegrationError::ConsentExpired)
            ));
        }
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "{action} left a temporary child behind"
        );
    }
}

// Real loopback HTTP transport: every response closes its connection, making
// the exact initialize/notification/list/DELETE sequence observable.
fn probe_http_server(
    mode: &'static str,
) -> (
    String,
    std::sync::Arc<tokio::sync::Notify>,
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<Vec<String>>,
) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let listed = std::sync::Arc::new(tokio::sync::Notify::new());
    let reached = listed.clone();
    let (release, released) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let mut methods = Vec::new();
        loop {
            assert!(
                std::time::Instant::now() < deadline,
                "missing HTTP probe cleanup: {methods:?}"
            );
            let (mut socket, _) = match listener.accept() {
                Ok(socket) => socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::park_timeout(Duration::from_millis(1));
                    continue;
                }
                Err(error) => panic!("HTTP fixture accept failed: {error}"),
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                header.push(byte[0]);
            }
            let header = String::from_utf8(header).unwrap();
            if header.starts_with("DELETE ") {
                assert!(header
                    .to_ascii_lowercase()
                    .contains("mcp-session-id: fixture-session"));
                methods.push("DELETE".into());
                if mode == "delete-timeout" {
                    let start = std::time::Instant::now();
                    let mut byte = [0];
                    assert_eq!(
                        socket.read(&mut byte).unwrap(),
                        0,
                        "DELETE must time out independently of the work budget"
                    );
                    assert!(start.elapsed() < Duration::from_secs(2));
                } else {
                    socket
                        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                        .unwrap();
                }
                return methods;
            }
            let length: usize = header
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap();
            let mut body = vec![0; length];
            socket.read_exact(&mut body).unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap();
            let method = request["method"].as_str().unwrap();
            methods.push(method.into());
            let result = match method {
                "initialize" if mode == "init-fail" => {
                    json!({"error": {"code": -32000, "message": SECRET}})
                }
                "initialize" => json!({"result": {
                    "protocolVersion": "2024-11-05", "capabilities": {},
                    "serverInfo": {"name": "fixture", "version": "1"},
                }}),
                "notifications/initialized" => {
                    let status = if mode == "notification-fail" {
                        "500 Internal Server Error"
                    } else {
                        "202 Accepted"
                    };
                    write!(
                        socket,
                        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap();
                    continue;
                }
                "tools/list" => {
                    reached.notify_one();
                    if mode == "cancel" {
                        released.recv_timeout(Duration::from_secs(2)).unwrap();
                    }
                    if mode == "list-fail" {
                        json!({"error": {"code": -32000, "message": SECRET}})
                    } else {
                        json!({"result": {"tools": []}})
                    }
                }
                _ => panic!("probe must never execute a tool: {method}"),
            };
            let mut result = result;
            result["jsonrpc"] = json!("2.0");
            result["id"] = request["id"].clone();
            let body = result.to_string();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: fixture-session\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    (url, listed, release, worker)
}

#[tokio::test]
async fn mcp_connection_probe_http_closes_failed_and_cancelled_sessions_with_finite_delete() {
    for mode in [
        "init-fail",
        "notification-fail",
        "list-fail",
        "cancel",
        "delete-timeout",
    ] {
        let (_directory, runtime) = profile().await;
        let h = runtime.handle();
        let (url, listed, release, server) = probe_http_server(mode);
        h.save_mcp(McpEdit {
            name: "http-probe".into(),
            enabled: false,
            transport: McpTransport::Http,
            url: SecretUpdate::Set(url),
            token: SecretUpdate::Set(SECRET.into()),
            ..McpEdit::default()
        })
        .await
        .unwrap();
        let consent = h
            .confirm_integration_start(IntegrationKind::Mcp, "http-probe")
            .unwrap();
        let handle = h.clone();
        let task = tokio::spawn(async move { handle.mcp_test("http-probe", consent).await });
        if mode == "cancel" {
            tokio::time::timeout(Duration::from_secs(3), listed.notified())
                .await
                .unwrap();
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            release.send(()).unwrap();
        } else {
            let result = task.await.unwrap();
            if mode == "delete-timeout" {
                assert_eq!(result.unwrap(), 0);
            } else {
                let error = result.unwrap_err();
                assert!(matches!(error, IntegrationError::Failed));
                assert!(!error.to_string().contains(SECRET));
            }
        }
        tokio::time::timeout(Duration::from_secs(3), runtime.shutdown())
            .await
            .unwrap()
            .unwrap();
        let methods = server.join().unwrap();
        let expected: &[&str] = match mode {
            "init-fail" => &["initialize", "DELETE"],
            "notification-fail" => &["initialize", "notifications/initialized", "DELETE"],
            _ => &[
                "initialize",
                "notifications/initialized",
                "tools/list",
                "DELETE",
            ],
        };
        assert_eq!(methods.as_slice(), expected, "{mode}");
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
            "session/new" => {
                json!({"result": {"sessionId": if mode == "completion-overlap" { "defghi" } else { "remote-session-b" }}})
            }
            "session/prompt" if mode == "completion" || mode == "completion-overlap" => {
                let variant = msg["params"]["prompt"][0]["text"].as_str().unwrap();
                let chunks: &[&str] = match variant {
                    "text" => &["Actual ", "answer\r\n終わり"],
                    "whitespace" => &[" \t", "\r\n\u{2003}"],
                    "overlap-text" => &["before abc", "defghi after"],
                    "followup" => &["still here"],
                    _ => &[],
                };
                for part in chunks {
                    send(
                        json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                            "sessionId":sid, "update":{"sessionUpdate":"agent_message_chunk",
                                "content":{"type":"text", "text":part}}
                        }}),
                    );
                }
                let terminal = match variant {
                    "cancelled" => json!({"stopReason":"cancelled"}),
                    "max_turns" => json!({"stopReason":"max_turns"}),
                    "missing" => json!({"untrusted":"do not display this object"}),
                    "null" => json!({"stopReason":null}),
                    "number" => json!({"stopReason":42}),
                    "empty" => json!({"stopReason":""}),
                    "object" => json!({"stopReason":{"text":"not a reason"}}),
                    "overlap-reason" => json!({"stopReason":"before abcdefghi after"}),
                    "text" | "whitespace" => {
                        json!({"stopReason":"tc40-unselected-stop-reason-62419", "untrusted":"tc40-untrusted-terminal-field-83726"})
                    }
                    _ => json!({}),
                };
                json!({"result":terminal})
            }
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
    assert_eq!(handle.mcp_peers().await.unwrap()[0].discovered_tools, None);
    let tools = handle.mcp_tools("filesystem").await.unwrap();
    assert_eq!(tools.len(), 3);
    assert_eq!(
        handle.mcp_peers().await.unwrap()[0].discovered_tools,
        Some(3)
    );
    let read = tools.iter().find(|tool| tool.name == "read_file").unwrap();
    assert_eq!(read.description, "Read a file from disk");
    handle.mcp_stop("filesystem").await.unwrap();
    assert_eq!(handle.mcp_peers().await.unwrap()[0].discovered_tools, None);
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
    assert_eq!(
        handle.mcp_peers().await.unwrap()[0].discovered_tools,
        Some(3)
    );
    assert!(matches!(
        handle.mcp_tools("filesystem").await,
        Err(IntegrationError::Unavailable)
    ));
    let peer = handle.mcp_peers().await.unwrap().remove(0);
    assert_eq!(peer.state, PeerState::Running);
    assert_eq!(peer.discovered_tools, None);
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
    assert_eq!(call.content_items, 1);
    assert!(!call.is_error);
    let refused = handle
        .mcp_call("filesystem", "bad_tool", json!({}))
        .await
        .unwrap();
    assert!(refused.is_error);
    assert_eq!(refused.text, "refused");
    assert_eq!(refused.content_items, 1);
    let structured = json!({"nested": {"answer": 42, "credential": "[private]"}}).to_string();
    for (variant, count, expected, is_error) in [
        ("unknown-error", 2, "", true),
        ("nontext", 1, "", false),
        ("empty", 0, "", false),
        ("structured", 0, structured.as_str(), false),
    ] {
        let result = handle
            .mcp_call("filesystem", "read_file", json!({"variant": variant}))
            .await
            .unwrap();
        assert_eq!(
            result.content_items, count,
            "wrong original content count for {variant}"
        );
        assert_eq!(result.text, expected);
        assert_eq!(result.is_error, is_error);
        assert!(!format!("{result:?}").contains(SECRET));
    }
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
async fn acp_prompt_completion_falls_back_to_safe_reason_without_text() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_acp(mock_acp_edit("result-agent", "completion"))
        .await
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Acp, "result-agent")
        .unwrap();
    let session = handle.acp_start("result-agent", consent).await.unwrap();
    for (variant, expected) in [
        ("cancelled", "cancelled"),
        ("max_turns", "max_turns"),
        ("bare", ""),
        ("missing", ""),
        ("null", ""),
        ("number", ""),
        ("empty", ""),
        ("object", ""),
    ] {
        let result = handle
            .acp_prompt(&session.id, variant.into())
            .await
            .unwrap();
        assert_eq!(
            result, expected,
            "wrong successful terminal output for {variant}"
        );
        let live = handle.acp_sessions().await.unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].id, session.id);
        assert!(
            !live[0].busy,
            "an agent-reported reason must not trigger local cancellation"
        );
    }
    handle.acp_stop(&session.id).await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_prompt_completion_preserves_actual_text_including_whitespace() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_acp(mock_acp_edit("result-agent", "completion"))
        .await
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Acp, "result-agent")
        .unwrap();
    let session = handle.acp_start("result-agent", consent).await.unwrap();
    for (variant, expected) in [
        ("text", "Actual answer\r\n終わり"),
        ("whitespace", " \t\r\n\u{2003}"),
    ] {
        let result = handle
            .acp_prompt(&session.id, variant.into())
            .await
            .unwrap();
        assert_eq!(
            result.as_bytes(),
            expected.as_bytes(),
            "stream bytes lost precedence for {variant}"
        );
        assert!(
            !result.contains("tc40-unselected-stop-reason-62419"),
            "unselected tc40-unselected-stop-reason-62419 appeared for {variant}"
        );
        assert!(
            !result.contains("tc40-untrusted-terminal-field-83726"),
            "untrusted tc40-untrusted-terminal-field-83726 appeared for {variant}"
        );
    }
    assert_eq!(
        handle
            .acp_prompt(&session.id, "followup".into())
            .await
            .unwrap(),
        "still here"
    );
    handle.acp_stop(&session.id).await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_prompt_completion_scrubs_overlapping_private_values_and_remote_id() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut edit = mock_acp_edit("result-agent", "completion-overlap");
    edit.env
        .as_mut()
        .unwrap()
        .insert("PRIVATE_TOKEN".into(), "abcdef".into());
    handle.save_acp(edit).await.unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Acp, "result-agent")
        .unwrap();
    let session = handle.acp_start("result-agent", consent).await.unwrap();
    assert_ne!(session.id, "defghi");
    for variant in ["overlap-text", "overlap-reason"] {
        let result = handle
            .acp_prompt(&session.id, variant.into())
            .await
            .unwrap();
        assert_eq!(
            result, "before [private] after",
            "original overlapping ranges escaped for {variant}"
        );
        for fragment in ["abcdef", "defghi", "abc", "ghi"] {
            assert!(
                !result.contains(fragment),
                "private fragment escaped for {variant}"
            );
        }
        let live = handle.acp_sessions().await.unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].id, session.id);
        assert!(!live[0].busy);
    }
    assert_eq!(
        handle
            .acp_prompt(&session.id, "followup".into())
            .await
            .unwrap(),
        "still here"
    );
    handle.acp_stop(&session.id).await.unwrap();
    runtime.shutdown().await.unwrap();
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

const CLOSE_CHILD: &str = "ANIMA_RUNTIME_CLOSE_CHILD";
const CLOSE_PATH: &str = "ANIMA_RUNTIME_CLOSE_PATH";
const CLOSE_REMOTE: &str = "private-remote-session-4471";

#[test]
fn acp_close_owned_agent() {
    let Ok(mode) = std::env::var(CLOSE_CHILD) else {
        return;
    };
    let path = std::path::PathBuf::from(std::env::var_os(CLOSE_PATH).unwrap());
    let remote = match mode.as_str() {
        "contains-remote" => "token",
        "remote-contains" => "prefix-token-suffix",
        "overlap" => "defghi",
        "self-overlap" | "empty-remote" | "empty-blank" => "",
        _ => CLOSE_REMOTE,
    };
    let mut alive = std::fs::File::create(path.with_extension("alive")).unwrap();
    alive.try_lock().unwrap();
    writeln!(alive, "{}", std::process::id()).unwrap();
    let mut transcript = std::fs::File::create(path.with_extension("requests")).unwrap();
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    writeln!(out).unwrap();
    while let Some(Ok(line)) = (&mut input).lines().next() {
        let request: Value = serde_json::from_str(&line).unwrap();
        writeln!(transcript, "{request}").unwrap();
        transcript.flush().unwrap();
        let mut send = |value| {
            writeln!(out, "{value}").unwrap();
            out.flush().unwrap();
        };
        let result = match request["method"].as_str().unwrap() {
            "initialize" => json!({"protocolVersion":1}),
            "session/new" => json!({"sessionId":remote}),
            "session/close" => {
                assert_eq!(request["params"]["sessionId"], remote);
                std::fs::write(path.with_extension("closing"), b"closing").unwrap();
                if mode == "eof" {
                    return;
                }
                if mode == "hold" {
                    await_release(&path);
                }
                if mode == "refuse"
                    || mode == "blank"
                    || mode == "unsupported"
                    || mode == "boundary"
                    || matches!(
                        mode.as_str(),
                        "contains-remote"
                            | "remote-contains"
                            | "overlap"
                            | "self-overlap"
                            | "empty-remote"
                            | "empty-blank"
                    )
                {
                    let reason = match mode.as_str() {
                        "blank" | "empty-blank" => " \n\t".into(),
                        "contains-remote" | "remote-contains" => {
                            "agent is busy prefix-token-suffix".into()
                        }
                        "overlap" => "agent is busy abcdefghi".into(),
                        "self-overlap" => "agent is busy ababa".into(),
                        "empty-remote" => "agent is busy".into(),
                        "boundary" => "界".repeat(512),
                        _ => format!(
                            "agent is busy {remote} {SECRET} {}{SECRET}",
                            "界".repeat(470)
                        ),
                    };
                    send(json!({"jsonrpc":"2.0", "id":request["id"], "error":{
                        "code":if mode == "unsupported" { -32601 } else { -32000 }, "message":reason
                    }}));
                    continue;
                }
                json!({})
            }
            "session/prompt" => {
                send(
                    json!({"jsonrpc":"2.0", "id":9901, "method":"session/request_permission", "params":{
                        "sessionId":remote, "toolCall":{"title":"Read a test file"},
                        "options":[{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]
                    }}),
                );
                let choice: Value =
                    serde_json::from_str(&(&mut input).lines().next().unwrap().unwrap()).unwrap();
                let choice = choice["result"]["outcome"]["optionId"].as_str().unwrap();
                send(json!({"jsonrpc":"2.0","method":"session/update","params":{
                    "sessionId":remote,"update":{"sessionUpdate":"agent_message_chunk", "content":{
                        "type":"text","text":format!("choice:{choice}")
                    }}
                }}));
                json!({"stopReason":"end_turn"})
            }
            method => panic!("unexpected lifecycle method {method}"),
        };
        send(json!({"jsonrpc":"2.0","id":request["id"],"result":result}));
    }
}

async fn close_agent(
    handle: &anima_runtime::RuntimeHandle,
    path: &std::path::Path,
    mode: &str,
) -> String {
    let name = path.file_name().unwrap().to_str().unwrap();
    handle
        .save_acp(AcpEdit {
            name: name.into(),
            enabled: true,
            command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
            args: Some(vec![
                "--exact".into(),
                "acp_close_owned_agent".into(),
                "--nocapture".into(),
                "--quiet".into(),
            ]),
            env: Some(BTreeMap::from([
                (CLOSE_CHILD.into(), mode.into()),
                (CLOSE_PATH.into(), path.to_str().unwrap().into()),
                (
                    "PRIVATE_TOKEN".into(),
                    match mode {
                        "contains-remote" => "prefix-token-suffix",
                        "remote-contains" => "token",
                        "overlap" => "abcdef",
                        "self-overlap" => "aba",
                        _ => SECRET,
                    }
                    .into(),
                ),
            ])),
            ..AcpEdit::default()
        })
        .await
        .unwrap();
    let consent = handle
        .confirm_integration_start(IntegrationKind::Acp, name)
        .unwrap();
    handle.acp_start(name, consent).await.unwrap().id
}

fn assert_close_reaped(path: &std::path::Path) {
    let alive = std::fs::OpenOptions::new()
        .write(true)
        .open(path.with_extension("alive"))
        .unwrap();
    alive.try_lock().expect("terminal close retained its child");
    #[cfg(target_os = "linux")]
    {
        let pid = std::fs::read_to_string(path.with_extension("alive")).unwrap();
        assert!(
            !std::path::Path::new(&format!("/proc/{}", pid.trim())).exists(),
            "terminal close did not reap its child"
        );
    }
}

async fn close_permission(
    handle: &anima_runtime::RuntimeHandle,
) -> anima_runtime::integrations::PermissionView {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(permission) = handle.acp_permissions().await.unwrap().into_iter().next() {
                return permission;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn acp_close_refusal_scrubs_before_bounding_and_preserves_same_child_permission_policy() {
    for mode in ["refuse", "blank", "unsupported", "boundary"] {
        let (directory, runtime) = profile().await;
        let handle = runtime.handle();
        let path = directory.path().join("refusing");
        let id = close_agent(&handle, &path, mode).await;
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let saved = std::fs::read(paths.data.join("acp.json")).unwrap();
        let pid = std::fs::read(path.with_extension("alive")).unwrap();
        let pending_approval = handle
            .confirm_integration_start(IntegrationKind::Acp, "refusing")
            .unwrap();
        let AcpCloseOutcome::Refused { reason } = handle.acp_close_session(&id).await.unwrap()
        else {
            panic!("refusal became success");
        };
        assert!(!reason.contains(SECRET) && !reason.contains(CLOSE_REMOTE));
        assert!(
            !reason.contains("MT-legacy-b-secret"),
            "truncation exposed a partial secret"
        );
        assert!(reason.chars().count() <= 512);
        match mode {
            "refuse" => {
                assert!(reason.starts_with("agent is busy [private] [private]"));
                assert_eq!(reason.chars().count(), 512);
                assert_eq!(
                    reason,
                    format!(
                        "agent is busy [private] [private] {}[privat…",
                        "界".repeat(470)
                    )
                );
            }
            "blank" => assert_eq!(reason, "The agent did not provide a reason."),
            "unsupported" => assert!(reason.contains("does not support")),
            _ => assert_eq!(
                reason,
                "界".repeat(512),
                "an exactly bounded reason must not be truncated"
            ),
        }
        assert_eq!(std::fs::read(paths.data.join("acp.json")).unwrap(), saved);
        let sessions = handle.acp_sessions().await.unwrap();
        assert_eq!(sessions[0].id, id);
        assert!(!sessions[0].busy);
        for _ in 0..2 {
            let task = {
                let handle = handle.clone();
                let id = id.clone();
                tokio::spawn(async move { handle.acp_prompt(&id, "Test permission".into()).await })
            };
            let permission = close_permission(&handle).await;
            assert!(matches!(
                handle.acp_close_session(&id).await,
                Err(IntegrationError::Busy)
            ));
            handle
                .acp_answer(&permission.id, PermissionDecision::AllowOnce)
                .await
                .unwrap();
            assert_eq!(task.await.unwrap().unwrap(), "choice:yes");
        }
        assert_eq!(std::fs::read(path.with_extension("alive")).unwrap(), pid);
        // A close never revokes a separate saved start approval.
        assert!(matches!(
            handle.acp_start("refusing", pending_approval).await,
            Err(IntegrationError::Busy)
        ));
        let methods = std::fs::read_to_string(path.with_extension("requests")).unwrap();
        assert!(!methods.contains("session/delete"));
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn acp_close_refusal_masks_original_overlaps_and_preserves_empty_remote_semantics() {
    for (mode, expected, fragments) in [
        (
            "contains-remote",
            "agent is busy [private]",
            &["prefix", "suffix", "token"][..],
        ),
        (
            "remote-contains",
            "agent is busy [private]",
            &["prefix", "suffix", "token"][..],
        ),
        (
            "overlap",
            "agent is busy [private]",
            &["abc", "def", "ghi"][..],
        ),
        (
            "self-overlap",
            "agent is busy [private]",
            &["aba", "ba"][..],
        ),
        ("empty-remote", "agent is busy", &[][..]),
        (
            "empty-blank",
            "The agent did not provide a reason.",
            &[][..],
        ),
    ] {
        let (directory, runtime) = profile().await;
        let handle = runtime.handle();
        let path = directory.path().join("private-refusal");
        let id = close_agent(&handle, &path, mode).await;
        let AcpCloseOutcome::Refused { reason } = handle.acp_close_session(&id).await.unwrap()
        else {
            panic!("a refusal became close success");
        };
        assert_eq!(reason, expected, "wrong visible reason for {mode}");
        for fragment in fragments {
            assert!(
                !reason.contains(fragment),
                "private fragment escaped for {mode}: {fragment}"
            );
        }
        assert_eq!(handle.acp_sessions().await.unwrap()[0].id, id);
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn acp_close_admission_is_per_session_foreign_safe_and_drop_drains_owned_child() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let path = directory.path().join("closing");
    let barrier = gate(&path);
    let id = close_agent(&handle, &path, "hold").await;
    let sibling = directory.path().join("sibling");
    let other = close_agent(&handle, &sibling, "ack").await;
    assert_ne!(id, other);
    let (_foreign, foreign) = profile().await;
    assert!(matches!(
        foreign.handle().acp_close_session(&id).await,
        Err(IntegrationError::NotFound)
    ));
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let saved = std::fs::read(paths.data.join("acp.json")).unwrap();
    let approval = handle
        .confirm_integration_start(IntegrationKind::Acp, "closing")
        .unwrap();
    let abandoned = handle.acp_close_session(&id);
    drop(abandoned);
    assert!(
        !path.with_extension("closing").exists(),
        "an unpolled close executed"
    );
    let task = {
        let handle = handle.clone();
        let id = id.clone();
        tokio::spawn(async move { handle.acp_close_session(&id).await })
    };
    wait_for(&path.with_extension("closing")).await;
    assert!(matches!(
        handle.acp_close_session(&id).await,
        Err(IntegrationError::Busy)
    ));
    assert!(matches!(
        handle.acp_prompt(&id, "must not execute".into()).await,
        Err(IntegrationError::Busy)
    ));
    assert_eq!(
        handle.acp_close_session(&other).await.unwrap(),
        AcpCloseOutcome::Closed
    );
    assert_close_reaped(&sibling);
    task.abort();
    let _ = task.await;
    assert_eq!(
        handle
            .acp_peers()
            .await
            .unwrap()
            .iter()
            .find(|peer| peer.name == "closing")
            .unwrap()
            .state,
        PeerState::Running
    );
    drop(barrier);
    tokio::time::timeout(Duration::from_secs(3), async {
        while !handle.acp_sessions().await.unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_close_reaped(&path);
    assert_eq!(std::fs::read(paths.data.join("acp.json")).unwrap(), saved);
    assert!(matches!(
        handle.acp_close_session(&id).await,
        Err(IntegrationError::NotFound)
    ));
    let methods = std::fs::read_to_string(path.with_extension("requests")).unwrap();
    assert_eq!(methods.matches("session/close").count(), 1);
    assert!(!methods.contains("session/delete") && !methods.contains("session/prompt"));
    handle.acp_start("closing", approval).await.unwrap();
    runtime.shutdown().await.unwrap();
    foreign.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_close_after_a_cancelled_prompt_uses_a_fresh_admission() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let path = directory.path().join("cancelled");
    let release = gate(&path);
    let mut edit = mock_acp_edit("cancelled", "drain");
    edit.env
        .as_mut()
        .unwrap()
        .insert(BARRIER.into(), path.to_str().unwrap().into());
    handle.save_acp(edit).await.unwrap();
    let approval = handle
        .confirm_integration_start(IntegrationKind::Acp, "cancelled")
        .unwrap();
    let session = handle.acp_start("cancelled", approval).await.unwrap();
    let task = {
        let handle = handle.clone();
        let id = session.id.clone();
        tokio::spawn(async move { handle.acp_prompt(&id, "first".into()).await })
    };
    close_permission(&handle).await;
    handle.acp_cancel(&session.id).await.unwrap();
    assert!(matches!(
        task.await.unwrap(),
        Err(IntegrationError::Expired)
    ));
    wait_for(&path.with_extension("denied")).await;
    assert!(matches!(
        handle.acp_close_session(&session.id).await,
        Err(IntegrationError::Busy)
    ));
    drop(release);
    tokio::time::timeout(Duration::from_secs(3), async {
        while handle.acp_sessions().await.unwrap()[0].busy {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        handle.acp_close_session(&session.id).await.unwrap(),
        AcpCloseOutcome::Closed
    );
    assert!(handle.acp_sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_close_uncertain_eof_retires_without_success_or_saved_registry_mutation() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let path = directory.path().join("eof");
    let id = close_agent(&handle, &path, "eof").await;
    let approval = handle
        .confirm_integration_start(IntegrationKind::Acp, "eof")
        .unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let saved = std::fs::read(paths.data.join("acp.json")).unwrap();
    assert!(handle.acp_close_session(&id).await.is_err());
    assert_close_reaped(&path);
    assert!(handle.acp_sessions().await.unwrap().is_empty());
    assert_eq!(std::fs::read(paths.data.join("acp.json")).unwrap(), saved);
    handle.acp_start("eof", approval).await.unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_close_force_stop_edit_and_shutdown_preempt_pending_acknowledgement() {
    for action in ["stop", "edit", "shutdown"] {
        let (directory, runtime) = profile().await;
        let handle = runtime.handle();
        let path = directory.path().join("blocked");
        let _barrier = gate(&path);
        let id = close_agent(&handle, &path, "hold").await;
        let task = {
            let handle = handle.clone();
            let id = id.clone();
            tokio::spawn(async move { handle.acp_close_session(&id).await })
        };
        wait_for(&path.with_extension("closing")).await;
        match action {
            "shutdown" => tokio::time::timeout(Duration::from_secs(3), runtime.shutdown())
                .await
                .unwrap()
                .unwrap(),
            "edit" => tokio::time::timeout(
                Duration::from_secs(3),
                handle.save_acp(AcpEdit {
                    name: "blocked".into(),
                    enabled: false,
                    ..AcpEdit::default()
                }),
            )
            .await
            .unwrap()
            .unwrap(),
            _ => tokio::time::timeout(Duration::from_secs(3), handle.acp_stop(&id))
                .await
                .unwrap()
                .unwrap(),
        }
        assert!(matches!(
            task.await.unwrap(),
            Err(IntegrationError::Expired)
        ));
        assert_close_reaped(&path);
        let methods = std::fs::read_to_string(path.with_extension("requests")).unwrap();
        assert!(!methods.contains("session/delete"));
        if action != "shutdown" {
            runtime.shutdown().await.unwrap();
        }
    }
}

fn discord_base() -> Value {
    json!({
        "enabled": true, "ownerUsername": "alice", "ownerUserId": "12345",
        "executionMode": "local", "chatMode": "followup", "voiceMode": "puppet",
        "voiceCall": "off",
    })
}

#[tokio::test]
async fn discord_sparse_rows_keep_opaque_extensions_and_exact_text_when_clearing_owner() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    for text in ["   ", ""] {
        let mut original = json!({
            "executionMode": "remote", "ownerUsername": "alice", "hasToken": true,
            "futureSiblingKey": ["a", "b"], "someNumber": 42, "someBool": false,
            "someString": text, "futureFlag": 42, "nested": {"a": 1},
            "list": [1, "two", true], "privateExtension": {"hasToken": false, "token": SECRET},
            "a": false, "b": 0, "c": 3.5, "d": null, "e": "",
        });
        write_setting(&directory, DiscordSettings::KEY, original.clone());
        let (mut settings, base) = handle.discord_snapshot().await.unwrap();
        assert!(!settings.has_token && !base.has_token);
        assert!(!format!("{settings:?} {base:?}").contains(SECRET));
        settings.owner_username = text.into();
        settings.has_token = true;
        handle
            .save_discord_if_current(
                base,
                DiscordEdit {
                    settings,
                    token: SecretUpdate::Keep,
                },
            )
            .await
            .unwrap();
        original.as_object_mut().unwrap().remove("hasToken");
        original["ownerUsername"] = json!(text);
        assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap() == original);
        let saved = handle.discord_settings().await.unwrap();
        assert_eq!(saved.owner_username, text);
        assert_eq!(saved.execution_mode, "remote");
        assert!(!saved.has_token);
    }
    write_setting(&directory, DiscordSettings::KEY, json!({"hasToken": false}));
    handle.save_discord(DiscordEdit::default()).await.unwrap();
    assert_eq!(
        stored_setting(&directory, DiscordSettings::KEY),
        Some(json!({}))
    );
    let mut masked = discord_base();
    masked["hasToken"] = json!(true);
    write_setting(&directory, DiscordSettings::KEY, masked);
    let view = handle.discord_settings().await.unwrap();
    assert!(!view.has_token);
    handle
        .save_discord(DiscordEdit {
            settings: view.clone(),
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    assert_eq!(
        stored_setting(&directory, DiscordSettings::KEY),
        Some(discord_base())
    );
    let mut other: DiscordSettings = serde_json::from_value(discord_base()).unwrap();
    other.token = "X".into();
    let mut ordinary = other.public_view();
    ordinary.has_token = false;
    handle
        .save_discord(DiscordEdit {
            settings: ordinary,
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    assert_eq!(handle.discord_settings().await.unwrap(), view);
    assert_eq!(
        stored_setting(&directory, DiscordSettings::KEY),
        Some(discord_base())
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_only_fresh_token_input_can_rotate_a_credential() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut remote = json!({"executionMode": "remote"});
    write_setting(&directory, DiscordSettings::KEY, remote.clone());
    let (view, base) = handle.discord_snapshot().await.unwrap();
    for token in [
        SecretUpdate::Keep,
        SecretUpdate::Set("".into()),
        SecretUpdate::Set(" ".into()),
    ] {
        let unchanged = handle
            .save_discord_if_current(
                base.clone(),
                DiscordEdit {
                    settings: view.clone(),
                    token,
                },
            )
            .await
            .unwrap();
        assert_eq!(unchanged, base);
        assert_eq!(
            stored_setting(&directory, DiscordSettings::KEY).unwrap(),
            remote
        );
    }
    let set = handle
        .save_discord_if_current(
            base,
            DiscordEdit {
                settings: view,
                token: SecretUpdate::Set("my-secret-token".into()),
            },
        )
        .await
        .unwrap();
    assert!(set.has_token);
    assert_eq!(set, handle.discord_status().await.unwrap());
    remote["token"] = json!("my-secret-token");
    assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap() == remote);
    for (saved, ordinary, fresh) in [
        (
            "stale-masked-value",
            "MT-EDIT-SHOULD-BE-IGNORED",
            "MT-FRESH-TOKEN",
        ),
        ("old", "editval", "new"),
        ("SECRET", "SECRET2", "my-secret-token"),
    ] {
        let mut original = discord_base();
        original["token"] = json!(saved);
        original["hasToken"] = json!(true);
        write_setting(&directory, DiscordSettings::KEY, original.clone());
        let stale = handle.discord_settings().await.unwrap();
        assert!(stale.has_token);
        assert!(serde_json::to_value(&stale).unwrap().get("token").is_none());
        let mut other: DiscordSettings = serde_json::from_value(discord_base()).unwrap();
        other.token = ordinary.into();
        let mut public_edit = other.public_view();
        public_edit.has_token = false;
        let edit = DiscordEdit {
            settings: public_edit.clone(),
            token: SecretUpdate::Keep,
        };
        let debug = format!("{stale:?} {public_edit:?} {edit:?}");
        assert!(!debug.contains(saved) && !debug.contains(ordinary));
        handle.save_discord(edit).await.unwrap();
        original.as_object_mut().unwrap().remove("hasToken");
        assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap() == original);
        assert_eq!(handle.discord_settings().await.unwrap(), stale);
        handle
            .save_discord(DiscordEdit {
                settings: public_edit,
                token: SecretUpdate::Set(fresh.into()),
            })
            .await
            .unwrap();
        original["token"] = json!(fresh);
        assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap() == original);
        // Replaying the old view with blank or masked input cannot bring the old token back.
        let padded_mask = format!(" {MCP_SECRET_MASK} ");
        for token in ["", " ", " \t\n ", MCP_SECRET_MASK, padded_mask.as_str()] {
            handle
                .save_discord(DiscordEdit {
                    settings: stale.clone(),
                    token: SecretUpdate::Set(token.into()),
                })
                .await
                .unwrap();
            assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap() == original);
        }
        let (view, status) = handle.discord_snapshot().await.unwrap();
        assert_eq!(view, stale);
        assert!(status.has_token && !status.available && !status.running);
        let projection = serde_json::to_value(&view).unwrap();
        assert!(projection.get("token").is_none());
        for private in [saved, ordinary, fresh] {
            assert!(!projection.to_string().contains(private));
        }
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_guarded_edit_preserves_new_extensions_but_conflicts_on_visible_changes() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut document = discord_base();
    document.as_object_mut().unwrap().remove("ownerUsername");
    write_setting(&directory, DiscordSettings::KEY, document.clone());
    let original_view = handle.discord_settings().await.unwrap();
    let (mut draft, base) = handle.discord_snapshot().await.unwrap();
    assert!(draft.owner_username.is_empty());
    draft.owner_username = "alice".into();
    draft.last_registered_version = 7;
    draft.enabled = false;
    document["newKey"] = json!(7);
    document["nested"] = json!({"later": [1, true]});
    write_setting(&directory, DiscordSettings::KEY, document.clone());
    assert!(handle.discord_settings().await.unwrap().enabled);
    let committed = handle
        .save_discord_if_current(
            base,
            DiscordEdit {
                settings: draft.clone(),
                token: SecretUpdate::Keep,
            },
        )
        .await
        .unwrap();
    document["enabled"] = json!(false);
    document["ownerUsername"] = json!("alice");
    document["lastRegisteredVersion"] = json!(7);
    assert_eq!(
        stored_setting(&directory, DiscordSettings::KEY).unwrap(),
        document
    );
    assert!(original_view.enabled && original_view.owner_username.is_empty());
    let (mut later, base) = handle.discord_snapshot().await.unwrap();
    assert_eq!(committed, base);
    later.enabled = true;
    document["ownerUsername"] = json!("bob");
    write_setting(&directory, DiscordSettings::KEY, document.clone());
    assert_ne!(handle.discord_status().await.unwrap(), committed);
    assert!(matches!(
        handle
            .save_discord_if_current(
                base,
                DiscordEdit {
                    settings: later,
                    token: SecretUpdate::Set(SECRET.into()),
                },
            )
            .await,
        Err(IntegrationError::Stale)
    ));
    assert_eq!(
        stored_setting(&directory, DiscordSettings::KEY).unwrap(),
        document
    );
    assert_eq!(draft.owner_username, "alice");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_valid_choices_and_repeated_token_edits_preserve_exact_ordinary_fields() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut expected = discord_base();
    write_setting(&directory, DiscordSettings::KEY, expected.clone());
    for (execution, chat, voice, call, token) in [
        ("remote", "steer", "none", "classic", "tok"),
        ("local", "collect", "voicenote", "off", "  tok  "),
        ("local", "followup", "puppet", "classic", "abc123"),
        ("local", "followup", "puppet", "off", "t"),
    ] {
        let original = handle.discord_settings().await.unwrap();
        let mut ordinary: DiscordSettings = serde_json::from_value(expected.clone()).unwrap();
        ordinary.token = "x".into();
        let mut draft = ordinary.public_view();
        draft.has_token = original.has_token;
        draft.execution_mode = execution.into();
        draft.chat_mode = chat.into();
        draft.voice_mode = voice.into();
        draft.voice_call = call.into();
        let draft_before = draft.clone();
        let original_before = original.clone();
        assert_eq!(handle.discord_settings().await.unwrap(), original);
        expected["executionMode"] = json!(execution);
        expected["chatMode"] = json!(chat);
        expected["voiceMode"] = json!(voice);
        expected["voiceCall"] = json!(call);
        expected["token"] = json!(token);
        for _ in 0..2 {
            handle
                .save_discord(DiscordEdit {
                    settings: draft.clone(),
                    token: SecretUpdate::Set(token.into()),
                })
                .await
                .unwrap();
            assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap() == expected);
            let saved = handle.discord_settings().await.unwrap();
            assert_eq!(
                saved,
                serde_json::from_value::<DiscordSettings>(expected.clone())
                    .unwrap()
                    .public_view()
            );
        }
        assert_eq!(draft, draft_before);
        assert_eq!(original, original_before);
        assert_eq!(ordinary.token, "x");
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_bad_selections_cannot_commit_valid_siblings_or_rotate_a_token() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    let mut original = discord_base();
    original["token"] = json!("MT-READ-ECHO-LEAK");
    original["nested"] = json!({"rules": [1, {"label": "kept"}]});
    write_setting(&directory, DiscordSettings::KEY, original.clone());
    let (view, status) = handle.discord_snapshot().await.unwrap();
    for (execution, chat, voice, call) in [
        ("magic", "steer", "sideways", "classic"),
        ("local", "followup", "puppet", "gemini"),
        ("magic", "followup", "puppet", "off"),
        ("not-a-mode", "steer", "puppet", "classic"),
        ("local", "nope", "puppet", "off"),
        ("local", "remote", "puppet", "off"),
        ("steer", "followup", "puppet", "off"),
        ("LOCAL", "followup", "puppet", "off"),
        ("Local", "followup", "puppet", "off"),
        (" local", "followup", "puppet", "off"),
        ("local ", "followup", "puppet", "off"),
        ("", "followup", "puppet", "off"),
    ] {
        let mut draft = view.clone();
        draft.enabled = false;
        draft.execution_mode = execution.into();
        draft.chat_mode = chat.into();
        draft.voice_mode = voice.into();
        draft.voice_call = call.into();
        let error = handle
            .save_discord_if_current(
                status.clone(),
                DiscordEdit {
                    settings: draft.clone(),
                    token: SecretUpdate::Set("MT-FRESH-TOKEN".into()),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(error, IntegrationError::Invalid));
        assert!(!format!("{error:?} {error}").contains("MT-"));
        assert!(!draft.enabled && view.enabled);
        assert_eq!(draft.execution_mode, execution);
        assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap() == original);
    }
    assert_eq!(
        handle.discord_snapshot().await.unwrap(),
        (view.clone(), status.clone())
    );
    let mut repaired = view;
    repaired.voice_call = "classic".into();
    let receipt = handle
        .save_discord_if_current(
            status,
            DiscordEdit {
                settings: repaired.clone(),
                token: SecretUpdate::Keep,
            },
        )
        .await
        .unwrap();
    assert_eq!(handle.discord_settings().await.unwrap(), repaired);
    repaired.chat_mode = "steer".into();
    repaired.voice_call = "off".into();
    handle
        .save_discord_if_current(
            receipt,
            DiscordEdit {
                settings: repaired.clone(),
                token: SecretUpdate::Keep,
            },
        )
        .await
        .unwrap();
    assert_eq!(handle.discord_settings().await.unwrap(), repaired);
    original["chatMode"] = json!("steer");
    original["voiceCall"] = json!("off");
    assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap() == original);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_unknown_stored_choices_require_explicit_repair_before_clear() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    for (key, value) in [
        ("executionMode", "bogus"),
        ("chatMode", "bogus"),
        ("voiceMode", "bogus"),
        ("voiceCall", "bogus"),
        ("voiceCall", "gemini"),
    ] {
        let mut broken = discord_base();
        broken[key] = json!(value);
        broken["token"] = json!(SECRET);
        write_setting(&directory, DiscordSettings::KEY, broken.clone());
        let (settings, base) = handle.discord_snapshot().await.unwrap();
        assert_eq!(serde_json::to_value(&settings).unwrap()[key], value);
        assert!(matches!(
            handle
                .save_discord_if_current(
                    base.clone(),
                    DiscordEdit {
                        settings,
                        token: SecretUpdate::Clear,
                    },
                )
                .await,
            Err(IntegrationError::Invalid)
        ));
        assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap() == broken);
        let repaired: DiscordSettings = serde_json::from_value(discord_base()).unwrap();
        let receipt = handle
            .save_discord_if_current(
                base,
                DiscordEdit {
                    settings: repaired.public_view(),
                    token: SecretUpdate::Clear,
                },
            )
            .await
            .unwrap();
        assert!(!receipt.has_token);
        assert_eq!(handle.discord_status().await.unwrap(), receipt);
        let mut expected = discord_base();
        expected["token"] = json!("");
        assert_eq!(
            stored_setting(&directory, DiscordSettings::KEY).unwrap(),
            expected
        );
        assert!(!handle.discord_status().await.unwrap().has_token);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_unreadable_rows_cannot_be_overwritten_by_an_already_open_editor() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    write_setting(&directory, DiscordSettings::KEY, discord_base());
    let (settings, base) = handle.discord_snapshot().await.unwrap();
    for (key, malformed) in [
        ("voiceCall", json!(1)),
        ("voiceCall", json!(0)),
        ("voiceCall", json!(true)),
        ("voiceCall", json!(false)),
        ("voiceCall", Value::Null),
        ("voiceCall", json!(["local"])),
        ("voiceCall", json!({"x": 1})),
        ("voiceMode", json!(3)),
        ("ownerUsername", Value::Null),
        ("token", json!({"private": SECRET})),
    ] {
        let mut document = discord_base();
        document["token"] = json!(SECRET);
        document[key] = malformed;
        write_setting(&directory, DiscordSettings::KEY, document.clone());
        assert!(matches!(
            handle.discord_snapshot().await,
            Err(IntegrationError::Storage)
        ));
        let error = handle
            .save_discord_if_current(
                base.clone(),
                DiscordEdit {
                    settings: settings.clone(),
                    token: SecretUpdate::Set("replacement".into()),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(error, IntegrationError::Storage));
        assert!(!format!("{error:?} {error}").contains(SECRET));
        assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap() == document);
    }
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
    view.voice_call = "off".into();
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
    assert_eq!(saved.voice_call, "off");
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
    let original = stored_setting(&directory, DiscordSettings::KEY).unwrap();
    let mut expected = original.clone();
    view.enabled = false;
    handle
        .save_discord(DiscordEdit {
            settings: view.clone(),
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    expected["enabled"] = json!(false);
    assert!(stored_setting(&directory, DiscordSettings::KEY).unwrap() == expected);
    write_setting(&directory, DiscordSettings::KEY, original);
    view.owner_username = "bob".into();
    handle
        .save_discord(DiscordEdit {
            settings: view,
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    let stored = stored_setting(&directory, DiscordSettings::KEY).unwrap();
    expected["ownerUsername"] = json!("bob");
    assert!(stored == expected);
    assert_eq!(stored["enabled"], false);
    assert_eq!(stored["ownerUsername"], "bob");
    assert_eq!(stored["ownerUserId"], "12345");
    assert_eq!(stored["lastRegisteredVersion"], 7);
    assert_eq!(stored["customOptions"], json!({"nested": ["a", "b"]}));
    assert_eq!(stored["token"], SECRET);
    assert!(!stored.to_string().contains("hasToken"));
    runtime.shutdown().await.unwrap();
}
