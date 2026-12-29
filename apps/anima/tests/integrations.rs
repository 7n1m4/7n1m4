// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{DiscordSettings, SettingsSection};
use anima_runtime::integrations::{
    AcpEdit, DiscordEdit, IntegrationError, IntegrationKind, McpEdit, McpTransport, PeerState,
    SecretUpdate,
};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Runtime};
use rusqlite::Connection;
use serde_json::{Value as Json, json};

const SIZE: (f32, f32) = (960.0, 2200.0);
const DT: f64 = 1.0 / 60.0;

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn until(rt: &mut Runtime<State>, predicate: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !predicate(rt) {
        assert!(
            Instant::now() < deadline,
            "integration operation did not settle"
        );
        std::thread::yield_now();
        rt.frame(DT);
    }
}

fn app() -> Runtime<State> {
    let mut rt =
        test_app("integrations", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| {
        rt.state.runtime_handle().is_some()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    rt
}

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn type_into(rt: &mut Runtime<State>, key: &str, value: &str) {
    rt.update(|_, tx| tx.focus(key, true));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Command('a')));
    rt.key(KeyEvent::from(Key::Text(value.to_owned())));
    rt.frame(DT);
}

fn value(rt: &Runtime<State>, key: &str) -> String {
    fn walk(tree: &Value) -> Option<String> {
        if let Some(v) = tree.get("value").and_then(Value::as_str) {
            return Some(v.to_owned());
        }
        tree.get("children")?.as_array()?.iter().find_map(walk)
    }
    node(&rt.accessibility_json(), key)
        .and_then(walk)
        .unwrap_or_default()
}

fn reload(rt: &mut Runtime<State>) {
    rt.click("integrations-refresh");
    until(rt, |rt| {
        node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
}

struct RegistryHttp {
    address: std::net::SocketAddr,
    requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    respond: std::sync::mpsc::Sender<(u16, String)>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl RegistryHttp {
    fn new() -> Self {
        Self::start(false)
    }

    fn mcp() -> Self {
        Self::start(true)
    }

    fn start(mcp: bool) -> Self {
        use std::io::{Read, Write};
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
            mpsc,
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&stop);
        let (respond, responses) = mpsc::channel::<(u16, String)>();
        let worker = std::thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                let (mut socket, _) = match listener.accept() {
                    Ok(socket) => socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::park_timeout(Duration::from_millis(1));
                        continue;
                    }
                    Err(error) => panic!("registry listener: {error}"),
                };
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).unwrap() == 0 {
                        break;
                    }
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap();
                seen.lock().unwrap().push(request.clone());
                if mcp {
                    if request.starts_with("DELETE ") {
                        let _ = socket
                            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
                        continue;
                    }
                    let length = request
                        .lines()
                        .find_map(|line| {
                            let (key, value) = line.split_once(':')?;
                            key.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap();
                    let mut body = vec![0; length];
                    socket.read_exact(&mut body).unwrap();
                    let call: Json = serde_json::from_slice(&body).unwrap();
                    let result = match call["method"].as_str().unwrap() {
                        "initialize" => {
                            json!({"protocolVersion":"2024-11-05","capabilities":{},"serverInfo":{"name":"loopback-tools","version":"1"}})
                        }
                        "notifications/initialized" => {
                            let _ = socket.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                            continue;
                        }
                        "tools/list" => json!({"tools":[]}),
                        other => panic!("unexpected MCP request: {other}"),
                    };
                    let body = json!({"jsonrpc":"2.0","id":call["id"],"result":result}).to_string();
                    let _ = write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: registry-tools-session\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    continue;
                }
                let (status, body) = responses.recv_timeout(Duration::from_secs(3)).unwrap();
                let _ = write!(
                    socket,
                    "HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self {
            address,
            requests,
            respond,
            stop,
            worker: Some(worker),
        }
    }

    fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn reply(&self, status: u16, body: &str) {
        self.respond.send((status, body.into())).unwrap();
    }
}

impl Drop for RegistryHttp {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = self.respond.send((503, "fixture closed".into()));
        self.worker.take().unwrap().join().unwrap();
    }
}

fn registry_app(server: &RegistryHttp) -> (tempfile::TempDir, Runtime<State>) {
    registry_app_at(server, SIZE)
}

fn registry_app_at(server: &RegistryHttp, size: (f32, f32)) -> (tempfile::TempDir, Runtime<State>) {
    let root = tempfile::tempdir().unwrap();
    let mut profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    assert!(profile.bind_mcp_registry_source(
        anima_runtime::integrations::McpRegistrySource::isolated(server.address).unwrap()
    ));
    run(profile.handle().skip_onboarding()).unwrap();
    let mut rt = test_app_with_runtime("integrations", size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    (root, rt)
}

#[test]
fn mcp_registry_search_is_explicit_and_does_not_grant_peer_authority() {
    let server = RegistryHttp::new();
    let root = tempfile::tempdir().unwrap();
    let mut profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    assert!(profile.bind_mcp_registry_source(
        anima_runtime::integrations::McpRegistrySource::isolated(server.address).unwrap()
    ));
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    run(handle.save_mcp(McpEdit {
        name: "registry-saved-peer".into(),
        enabled: false,
        command: SecretUpdate::Set("registry-private-command-canary".into()),
        ..McpEdit::default()
    }))
    .unwrap();
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| {
        rt.state.runtime_handle().is_some()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    for refresh in [false, true] {
        if refresh {
            reload(&mut rt);
        }
        let peers = run(handle.mcp_peers()).unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].name, "registry-saved-peer");
        assert!(!peers[0].enabled);
        assert_eq!(peers[0].state, PeerState::Stopped);
        assert_eq!(peers[0].discovered_tools, None);
        let tree = rt.accessibility_json();
        assert!(!tree.to_string().contains("registry-private-command-canary"));
        assert!(node(&tree, "mcp-registry-not-requested").is_some());
        assert!(node(&tree, "mcp-registry-pending").is_none());
        assert!(node(&tree, "mcp-registry-results").is_none());
        assert_eq!(server.count(), 0);
    }
    assert!(
        rt.find("mcp-registry-search").is_some(),
        "MCP Registry must offer an explicit Search action after saved peers"
    );
    rt.click("mcp-registry-search");
    until(&mut rt, |_| server.count() == 1);
    assert!(node(&rt.accessibility_json(), "mcp-registry-pending").is_some());
    assert!(rt.elements().iter().any(|element| element.key.as_deref()
        == Some("mcp-registry-search")
        && element.disabled
        && !element.exiting));
    rt.click("mcp-registry-search");
    rt.frame(DT);
    assert_eq!(server.count(), 1);
    let request = server.requests.lock().unwrap()[0].clone();
    assert_eq!(
        request.lines().next(),
        Some("GET /v0.1/servers?version=latest&limit=50 HTTP/1.1")
    );
    assert!(!request.to_lowercase().contains("authorization:"));
    server.reply(200, r#"{"servers":[{"server":{"name":"io.example/real-listing","description":"Canonical registry description","websiteUrl":"https://example.invalid/plain-text-only","version":"2.3"}},{"server":{"name":7}},{"server":{"name":"io.example/optional-fields-absent"}}]}"#);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-registry-results").is_some()
    });
    let tree = rt.accessibility_json().to_string();
    for metadata in [
        "io.example/real-listing",
        "Canonical registry description",
        "https://example.invalid/plain-text-only",
        "2.3",
        "io.example/optional-fields-absent",
    ] {
        assert!(
            tree.contains(metadata),
            "missing registry metadata: {metadata}"
        );
    }
    assert!(node(&rt.accessibility_json(), "mcp-registry-entry-2").is_none());
    assert!(node(&rt.accessibility_json(), "mcp-registry-pending").is_none());
    let peers = run(handle.mcp_peers()).unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "registry-saved-peer");
    assert!(!peers[0].enabled);
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert_eq!(peers[0].discovered_tools, None);
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
}

#[test]
fn mcp_registry_unbroken_metadata_remains_readable_at_narrow_width() {
    let size = (390.0, 844.0);
    let server = RegistryHttp::new();
    let (_root, mut rt) = registry_app_at(&server, size);
    rt.update(|_, tx| tx.scroll_into_view("mcp-registry-search"));
    rt.frame(DT);
    rt.settle_all();
    let elements = rt.elements();
    let (action_index, action) = elements
        .iter()
        .enumerate()
        .find(|(_, el)| {
            !el.exiting && !el.flying && el.key.as_deref() == Some("mcp-registry-search")
        })
        .unwrap();
    assert!(!action.disabled && action.visible[2] >= 48.0 && action.visible[3] >= 48.0);
    for (visible, raw) in action.visible.into_iter().zip(action.rect) {
        assert!((visible - raw).abs() < 0.5, "Search is ancestor-clipped");
    }
    let label = elements
        .iter()
        .find(|el| {
            el.text.as_deref() == Some("Search")
                && std::iter::successors(el.parent, |parent| elements[*parent].parent)
                    .any(|parent| parent == action_index)
        })
        .unwrap();
    let [width, height] = label.text_size.unwrap();
    assert!(
        width > 0.0
            && height > 0.0
            && !label.text_cut
            && width <= label.visible[2] + 0.5
            && height <= label.visible[3] + 0.5
    );
    rt.click("mcp-registry-search");
    until(&mut rt, |_| server.count() == 1);
    let name = "RegistryNameWithoutBreaks".repeat(12);
    let description = "DescriptionWithoutBreaks".repeat(80);
    let url = format!("https://example.invalid/{}", "UnbrokenPath".repeat(24));
    let version = "VersionWithoutBreaks".repeat(12);
    server.reply(
        200,
        &json!({"servers":[{"server":{
            "name":name, "description":description, "websiteUrl":url, "version":version,
        }}]})
        .to_string(),
    );
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-registry-results").is_some()
    });
    for (field, expected) in [
        ("name", &name),
        ("description", &description),
        ("url", &url),
        ("version", &version),
    ] {
        let key = format!("mcp-registry-entry-0-{field}");
        rt.update(|_, tx| tx.scroll_into_view(key.clone()));
        rt.frame(DT);
        rt.settle_all();
        let elements = rt.elements();
        let line = elements
            .iter()
            .find(|el| !el.exiting && !el.flying && el.key.as_deref() == Some(key.as_str()))
            .unwrap();
        assert_eq!(line.text.as_deref(), Some(expected.as_str()));
        let [width, height] = line.text_size.unwrap();
        assert!(width > 0.0 && height > 0.0 && !line.text_cut && !line.truncate);
        assert!(
            line.visible[2] > 0.0 && line.visible[3] > 0.0,
            "{field} cannot be reached by scrolling"
        );
        assert!(
            width <= line.visible[2] + 0.5,
            "{field} ink width {width} escapes ancestor-clipped width {:?}",
            line.visible
        );
        let [x, y, w, h] = line.visible;
        assert!(x >= 0.0 && y >= 0.0 && x + w <= size.0 + 0.5 && y + h <= size.1 + 0.5);
        let card = elements
            .iter()
            .find(|el| {
                !el.exiting && !el.flying && el.key.as_deref() == Some("mcp-registry-entry-0")
            })
            .unwrap();
        assert!(
            line.rect[0] >= card.rect[0] + 15.5
                && line.rect[0] + width <= card.rect[0] + card.rect[2] - 15.5,
            "{field} escapes the card's reading area"
        );
        let selection_y = y + (h * 0.5).min(10.0);
        rt.pointer_move(x + w.min(100.0) - 1.0, selection_y);
        rt.pointer_down(x + w.min(100.0) - 1.0, selection_y);
        rt.pointer_move(x + 1.0, selection_y);
        rt.frame(DT);
        rt.pointer_up(x + 1.0, selection_y);
        rt.frame(DT);
        assert!(
            rt.selected_text()
                .is_some_and(|selected| !selected.is_empty() && expected.contains(&selected)),
            "{field} must retain selectable original text without inserted breaks"
        );
        let warnings = rt.overflow_warnings();
        assert!(
            warnings.is_empty(),
            "{field} has overflowing content: {warnings:?}"
        );
    }
    assert_eq!(server.count(), 1);
}

#[test]
fn held_registry_search_cannot_activate_a_reopened_registry() {
    for coalesced in [false, true] {
        let server = RegistryHttp::new();
        let (_root, mut rt) = registry_app(&server);
        rt.settle_all();
        let (x, y) = rt.find("mcp-registry-search").unwrap();
        rt.pointer_down(x, y);
        rt.frame(DT);
        assert!(rt.pressing());
        assert_eq!(server.count(), 0);
        rt.update(|s, _| s.navigate(Screen::Settings));
        if !coalesced {
            rt.frame(DT);
        }
        rt.update(|s, _| s.navigate(Screen::Integrations));
        until(&mut rt, |rt| {
            node(&rt.accessibility_json(), "mcp-registry-not-requested").is_some()
                && node(&rt.accessibility_json(), "integrations-loading").is_none()
        });
        rt.settle_all();
        assert_eq!(rt.find("mcp-registry-search"), Some((x, y)));
        rt.pointer_up(x, y);
        rt.frame(DT);
        assert_eq!(server.count(), 0);
        let tree = rt.accessibility_json();
        assert!(node(&tree, "mcp-registry-not-requested").is_some());
        for absent in [
            "mcp-registry-pending",
            "mcp-registry-results",
            "mcp-registry-error",
        ] {
            assert!(node(&tree, absent).is_none());
        }
        rt.click("mcp-registry-search");
        until(&mut rt, |_| server.count() == 1);
        server.reply(
            200,
            r#"{"servers":[{"server":{"name":"io.example/deliberate-search"}}]}"#,
        );
        until(&mut rt, |rt| {
            rt.accessibility_json()
                .to_string()
                .contains("io.example/deliberate-search")
        });
        assert_eq!(server.count(), 1);
    }
}

#[test]
fn mcp_registry_failure_is_safe_and_empty_requires_an_explicit_retry() {
    let server = RegistryHttp::new();
    let (_root, mut rt) = registry_app(&server);
    rt.click("mcp-registry-search");
    until(&mut rt, |_| server.count() == 1);
    server.reply(503, "registry-private-response-secret-canary");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-registry-error").is_some()
    });
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("registry-private-response-secret-canary")
    );
    reload(&mut rt);
    assert_eq!(server.count(), 1);
    assert!(node(&rt.accessibility_json(), "mcp-registry-error").is_some());
    rt.click("mcp-registry-retry");
    until(&mut rt, |_| server.count() == 2);
    server.reply(200, r#"{"servers":[]}"#);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-registry-empty").is_some()
    });
    assert!(node(&rt.accessibility_json(), "mcp-registry-not-requested").is_none());
    assert!(node(&rt.accessibility_json(), "mcp-registry-error").is_none());
    assert!(rt.elements().iter().any(|element| element.key.as_deref()
        == Some("mcp-registry-search")
        && !element.disabled
        && !element.exiting));
}

#[test]
fn mcp_registry_route_departure_discards_late_receipts_and_preserves_new_requests() {
    for departure in ["outer", "editor", "tab", "tools"] {
        let server = RegistryHttp::new();
        let tools = RegistryHttp::mcp();
        let (_root, mut rt) = registry_app(&server);
        if departure == "tools" {
            let handle = rt.state.runtime_handle().unwrap();
            run(handle.save_mcp(McpEdit {
                name: "route-tools".into(),
                enabled: true,
                transport: McpTransport::Http,
                url: SecretUpdate::Set(format!("http://{}/mcp", tools.address)),
                ..McpEdit::default()
            }))
            .unwrap();
            reload(&mut rt);
            rt.click("mcp-start-route-tools");
            rt.click("integration-confirm-accept");
            until(&mut rt, |rt| rt.find("mcp-tools-route-tools").is_some());
        }
        rt.click("mcp-registry-search");
        until(&mut rt, |_| server.count() == 1);
        match departure {
            "outer" => {
                rt.update(|s, _| s.navigate(Screen::Settings));
                rt.frame(DT);
                rt.update(|s, _| s.navigate(Screen::Integrations));
            }
            "editor" => {
                rt.click("mcp-add");
                rt.click("integration-editor-cancel");
            }
            "tab" => {
                rt.click("integrations-acp");
                rt.click("integrations-mcp");
            }
            "tools" => {
                rt.click("mcp-tools-route-tools");
                assert!(node(&rt.accessibility_json(), "integration-tools").is_some());
                rt.click("mcp-tools-back");
            }
            _ => unreachable!(),
        }
        until(&mut rt, |rt| {
            node(&rt.accessibility_json(), "mcp-registry-not-requested").is_some()
                && node(&rt.accessibility_json(), "integrations-loading").is_none()
        });
        rt.click("mcp-registry-search");
        until(&mut rt, |rt| {
            node(&rt.accessibility_json(), "mcp-registry-error").is_some()
        });
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("still finishing")
        );
        assert_eq!(server.count(), 1);
        server.reply(
            200,
            r#"{"servers":[{"server":{"name":"io.example/obsolete-A"}}]}"#,
        );
        // Every retry is explicit. The worker, not its discarded waiter, owns
        // admission until real HTTP parsing and cleanup have actually finished.
        let deadline = Instant::now() + Duration::from_secs(3);
        while server.count() == 1 {
            assert!(Instant::now() < deadline);
            if rt.find("mcp-registry-retry").is_some() {
                rt.click("mcp-registry-retry");
            }
            rt.frame(DT);
            std::thread::yield_now();
        }
        assert!(node(&rt.accessibility_json(), "mcp-registry-pending").is_some());
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("io.example/obsolete-A")
        );
        server.reply(
            200,
            r#"{"servers":[{"server":{"name":"io.example/current-B"}}]}"#,
        );
        until(&mut rt, |rt| {
            rt.accessibility_json()
                .to_string()
                .contains("io.example/current-B")
        });
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("io.example/obsolete-A")
        );
        assert!(node(&rt.accessibility_json(), "mcp-registry-pending").is_none());
        if departure == "tools" {
            run(rt.state.runtime_handle().unwrap().mcp_stop("route-tools")).unwrap();
        }
    }
}

#[test]
fn saved_peers_never_start_on_refresh_or_cancelled_confirmation_and_targets_stay_private() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.save_mcp(McpEdit {
        name: "filesystem".into(),
        enabled: true,
        command: SecretUpdate::Set("private-command-canary".into()),
        args: Some(vec!["private-argument-canary".into()]),
        env: Some([("API_KEY".into(), "private-env-canary".into())].into()),
        token: SecretUpdate::Set("private-token-canary".into()),
        ..McpEdit::default()
    }))
    .unwrap();
    run(handle.save_acp(AcpEdit {
        name: "writer".into(),
        enabled: true,
        command: SecretUpdate::Set("private-agent-canary".into()),
        ..AcpEdit::default()
    }))
    .unwrap();
    reload(&mut rt);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("filesystem"));
    for secret in [
        "private-command-canary",
        "private-argument-canary",
        "private-env-canary",
        "private-token-canary",
    ] {
        assert!(!tree.contains(secret));
    }
    rt.click("mcp-start-filesystem");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
    rt.click("integration-confirm-cancel");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
    assert!(matches!(
        run(handle.mcp_peers()).unwrap()[0].state,
        PeerState::Stopped
    ));
    rt.click("integrations-acp");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private-agent-canary")
    );
    rt.click("acp-start-writer");
    rt.click("integration-confirm-cancel");
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
    assert!(matches!(
        run(handle.acp_peers()).unwrap()[0].state,
        PeerState::Stopped
    ));
}

// Like the isolated setup-tools fixture, this test re-executes only itself as
// the external stdio peer; no installed server or network is involved.
#[cfg(target_os = "linux")]
#[test]
fn saved_stopped_mcp_test_reports_exact_count_and_reaps_without_tool_authority() {
    use std::io::{BufRead, Write};

    const CHILD: &str = "ANIMA_RUNE_MCP_TEST_CHILD_PID";
    const TEST: &str =
        "saved_stopped_mcp_test_reports_exact_count_and_reaps_without_tool_authority";
    if let Some(pid_file) = std::env::var_os(CHILD) {
        let pid_file = std::path::PathBuf::from(pid_file);
        std::fs::write(&pid_file, std::process::id().to_string()).unwrap();
        let mode = std::env::var("ANIMA_RUNE_MCP_TEST_MODE").unwrap_or_default();
        let mut out = std::io::stdout().lock();
        writeln!(out).unwrap();
        for line in std::io::stdin().lock().lines() {
            let request: Json = serde_json::from_str(&line.unwrap()).unwrap();
            let Some(id) = request.get("id") else {
                continue;
            };
            if mode == "hold" && request["method"] == "initialize" {
                std::fs::write(pid_file.with_extension("request"), b"initialize").unwrap();
                loop {
                    std::thread::park();
                }
            }
            if (mode == "init-fail" && request["method"] == "initialize")
                || (mode == "list-fail" && request["method"] == "tools/list")
            {
                writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc":"2.0", "id": id,
                    "error": {"code": -32000, "message": "private-probe-failure"}})
                )
                .unwrap();
                out.flush().unwrap();
                continue;
            }
            let result = match request["method"].as_str() {
                Some("initialize") => json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "private-probe-server", "version": "1"}
                }),
                Some("tools/list") if mode == "zero" => json!({"tools": []}),
                Some("tools/list") => json!({"tools": [
                    {"name": "private-probe-one", "inputSchema": {"type": "object"}},
                    {"name": "private-probe-two", "inputSchema": {"type": "object"}}
                ]}),
                _ => panic!("a connection test must not call tools"),
            };
            writeln!(
                out,
                "{}",
                json!({"jsonrpc": "2.0", "id": id, "result": result})
            )
            .unwrap();
            out.flush().unwrap();
        }
        return;
    }

    let directory = tempfile::tempdir().unwrap();
    let pid_file = directory.path().join("probe.pid");
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.save_mcp(McpEdit {
        name: "probe-only".into(),
        enabled: false,
        command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
        args: Some(vec![
            "--exact".into(),
            TEST.into(),
            "--quiet".into(),
            "--nocapture".into(),
        ]),
        env: Some([(CHILD.into(), pid_file.to_str().unwrap().into())].into()),
        ..McpEdit::default()
    }))
    .unwrap();
    reload(&mut rt);
    assert!(
        node(&rt.accessibility_json(), "mcp-test-probe-only").is_some(),
        "a saved stopped peer must offer Test connection… without enabling or starting it"
    );
    rt.click("mcp-test-probe-only");
    let review = rt.accessibility_json();
    assert!(
        node(&review, "integration-confirmation")
            .unwrap()
            .to_string()
            .contains("probe-only"),
        "connection testing must review the exact saved peer before consent"
    );
    assert!(!pid_file.exists(), "review alone must not launch the peer");
    assert_eq!(
        run(handle.mcp_peers()).unwrap()[0].state,
        PeerState::Stopped
    );
    rt.click("integration-confirm-accept");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-test-result-probe-only").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "mcp-test-result-probe-only")
            .unwrap()
            .to_string()
            .contains("OK · 2 tool(s)")
    );
    assert!(!tree.to_string().contains("private-probe-"));
    let peers = run(handle.mcp_peers()).unwrap();
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert!(!peers[0].enabled, "testing must not enable saved settings");
    assert_eq!(peers[0].discovered_tools, None);
    assert!(matches!(
        run(handle.mcp_tools("probe-only")),
        Err(IntegrationError::NotFound)
    ));
    assert!(matches!(
        run(handle.mcp_call("probe-only", "private-probe-one", json!({}))),
        Err(IntegrationError::NotFound)
    ));
    let pid: u32 = std::fs::read_to_string(pid_file).unwrap().parse().unwrap();
    assert!(
        !std::path::Path::new(&format!("/proc/{pid}")).exists(),
        "a successful connection test must reap its temporary child before publishing success"
    );
}

#[cfg(target_os = "linux")]
fn test_peer(name: &str, pid_file: &std::path::Path, mode: &str) -> McpEdit {
    McpEdit {
        name: name.into(),
        enabled: false,
        command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
        args: Some(vec![
            "--exact".into(),
            "saved_stopped_mcp_test_reports_exact_count_and_reaps_without_tool_authority".into(),
            "--quiet".into(),
            "--nocapture".into(),
        ]),
        env: Some(
            [
                (
                    "ANIMA_RUNE_MCP_TEST_CHILD_PID".into(),
                    pid_file.to_str().unwrap().into(),
                ),
                ("ANIMA_RUNE_MCP_TEST_MODE".into(), mode.into()),
            ]
            .into(),
        ),
        ..McpEdit::default()
    }
}

#[cfg(target_os = "linux")]
#[test]
fn mcp_test_zero_failures_and_retry_keep_private_details_and_authority_out_of_view() {
    let directory = tempfile::tempdir().unwrap();
    let mut rt = app();
    let h = rt.state.runtime_handle().unwrap();
    for (index, (mode, count)) in [
        ("zero", Some(0)),
        ("init-fail", None),
        ("list-fail", None),
        ("success", Some(2)),
    ]
    .into_iter()
    .enumerate()
    {
        let pid_file = directory.path().join(format!("{index}.pid"));
        run(h.save_mcp(test_peer("probe", &pid_file, mode))).unwrap();
        reload(&mut rt);
        rt.click("mcp-test-probe");
        assert!(!pid_file.exists());
        rt.click("integration-confirm-accept");
        until(&mut rt, |rt| {
            node(&rt.accessibility_json(), "mcp-test-result-probe").is_some()
        });
        let tree = rt.accessibility_json();
        let result = node(&tree, "mcp-test-result-probe").unwrap().to_string();
        match count {
            Some(count) => assert!(result.contains(&format!("OK · {count} tool(s)"))),
            None => {
                assert!(result.contains("Connection test failed"));
                assert!(
                    node(&tree, "mcp-test-probe")
                        .unwrap()
                        .to_string()
                        .contains("Retry test")
                );
                rt.click("mcp-test-probe");
                assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
                rt.click("integration-confirm-cancel");
            }
        }
        assert!(!tree.to_string().contains("private-probe-"));
        assert!(node(&tree, "mcp-tools-probe").is_none());
        let pid: u32 = std::fs::read_to_string(pid_file).unwrap().parse().unwrap();
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    }
}

#[test]
fn held_confirmation_cannot_approve_replacement_or_reopened_mcp_test_review() {
    let mut rt = app();
    let h = rt.state.runtime_handle().unwrap();
    for name in ["first", "second"] {
        run(h.save_mcp(McpEdit {
            name: name.into(),
            enabled: false,
            command: SecretUpdate::Set("private-never-launched-peer".into()),
            ..McpEdit::default()
        }))
        .unwrap();
    }
    reload(&mut rt);
    for replacement in ["second", "first"] {
        rt.click("mcp-test-first");
        rt.settle_all();
        rt.frame(0.0);
        let (x, y) = rt.find("integration-confirm-accept").unwrap();
        rt.pointer_down(x, y);
        rt.frame(DT);
        assert!(rt.pressing());
        rt.key(Key::Escape.into());
        rt.frame(DT);
        assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
        let target = format!("mcp-test-{replacement}");
        rt.update(|_, tx| tx.focus(target.clone(), true));
        rt.frame(DT);
        rt.key(Key::Enter.into());
        rt.settle_all();
        rt.frame(0.0);
        rt.pointer_up(x, y);
        rt.frame(DT);
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, "integration-confirmation")
                .unwrap()
                .to_string()
                .contains(replacement)
        );
        assert!(node(&tree, "integration-confirm-accept").is_some());
        assert!(node(&tree, &format!("mcp-testing-{replacement}")).is_none());
        assert!(node(&tree, &format!("mcp-test-result-{replacement}")).is_none());
        rt.click("integration-confirm-accept");
        until(&mut rt, |rt| {
            node(
                &rt.accessibility_json(),
                &format!("mcp-test-result-{replacement}"),
            )
            .is_some()
        });
    }
}

#[cfg(target_os = "linux")]
#[test]
fn mcp_test_dismiss_stale_edit_cancel_and_navigation_never_leave_temporary_children() {
    let directory = tempfile::tempdir().unwrap();
    let mut rt = app();
    let h = rt.state.runtime_handle().unwrap();
    let pid_file = directory.path().join("not-approved.pid");
    run(h.save_mcp(test_peer("probe", &pid_file, "success"))).unwrap();
    reload(&mut rt);
    for dismissal in [None, Some(Key::Escape), Some(Key::BrowserBack)] {
        rt.click("mcp-test-probe");
        if let Some(key) = dismissal {
            rt.key(key.into());
            rt.frame(DT);
        } else {
            rt.click("integration-confirm-cancel");
        }
        assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
        assert!(!pid_file.exists());
        assert_eq!(rt.state.screen, Screen::Integrations);
    }
    rt.click("mcp-test-probe");
    // A private-only change still invalidates the exact revision reviewed.
    run(h.save_mcp(test_peer("probe", &pid_file, "zero"))).unwrap();
    rt.click("integration-confirm-accept");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-test-result-probe").is_some()
    });
    assert!(!pid_file.exists());
    assert!(
        node(&rt.accessibility_json(), "mcp-test-result-probe")
            .unwrap()
            .to_string()
            .contains("approval expired")
    );
    for (index, action) in ["cancel", "edit", "navigate"].into_iter().enumerate() {
        let pid_file = directory.path().join(format!("held-{index}.pid"));
        run(h.save_mcp(test_peer("probe", &pid_file, "hold"))).unwrap();
        reload(&mut rt);
        rt.click("mcp-test-probe");
        rt.click("integration-confirm-accept");
        until(&mut rt, |_| pid_file.with_extension("request").exists());
        let pid: u32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
        match action {
            "cancel" => {
                rt.click("mcp-test-cancel-probe");
            }
            "edit" => {
                rt.click("mcp-edit-probe");
            }
            _ => {
                rt.update(|s, _| s.navigate(Screen::Settings));
            }
        }
        rt.frame(DT);
        until(&mut rt, |_| {
            !std::path::Path::new(&format!("/proc/{pid}")).exists()
        });
        assert!(node(&rt.accessibility_json(), "mcp-test-result-probe").is_none());
        if action == "edit" {
            rt.click("integration-editor-cancel");
        }
        if action == "navigate" {
            rt.update(|s, _| s.navigate(Screen::Integrations));
            rt.frame(DT);
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn held_cancel_cannot_cancel_a_replacement_same_peer_connection_test() {
    let directory = tempfile::tempdir().unwrap();
    let mut rt = app();
    let h = rt.state.runtime_handle().unwrap();
    let first = directory.path().join("first.pid");
    run(h.save_mcp(test_peer("probe", &first, "hold"))).unwrap();
    reload(&mut rt);
    rt.click("mcp-test-probe");
    rt.click("integration-confirm-accept");
    until(&mut rt, |_| first.with_extension("request").exists());
    let first_pid: u32 = std::fs::read_to_string(&first).unwrap().parse().unwrap();
    rt.settle_all();
    rt.frame(0.0);
    let (x, y) = rt.find("mcp-test-cancel-probe").unwrap();
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());

    let second = directory.path().join("second.pid");
    run(h.save_mcp(test_peer("probe", &second, "hold"))).unwrap();
    // Refresh and approve the replacement only through the keyboard, retaining
    // the original hardware Down until the replacement occupies the same slot.
    let keyboard_activate = |rt: &mut Runtime<State>, key: &'static str| {
        until(rt, |rt| {
            rt.elements().iter().any(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some(key)
                    && !element.disabled
            })
        });
        rt.update(|_, tx| tx.focus(key, true));
        rt.frame(DT);
        let tree = rt.accessibility_json();
        let action = node(&tree, key).unwrap();
        let states = action.get("states").and_then(Value::as_array).unwrap();
        assert!(states.iter().any(|state| state.as_str() == Some("focused")));
        assert!(
            !states
                .iter()
                .any(|state| state.as_str() == Some("disabled"))
        );
        rt.key(Key::Enter.into());
        // Drain this stroke before a readiness predicate can return immediately
        // and move focus underneath the still-queued key.
        rt.frame(DT);
    };
    rt.frame(DT);
    keyboard_activate(&mut rt, "integrations-refresh");
    until(&mut rt, |rt| {
        rt.elements().iter().any(|element| {
            !element.exiting
                && element.key.as_deref() == Some("integrations-refresh")
                && !element.disabled
        }) && node(&rt.accessibility_json(), "mcp-testing-probe").is_none()
    });
    until(&mut rt, |_| {
        !std::path::Path::new(&format!("/proc/{first_pid}")).exists()
    });
    keyboard_activate(&mut rt, "mcp-test-probe");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
    keyboard_activate(&mut rt, "integration-confirm-accept");
    until(&mut rt, |_| second.with_extension("request").exists());
    let second_pid: u32 = std::fs::read_to_string(&second).unwrap().parse().unwrap();
    rt.settle_all();
    rt.frame(0.0);
    assert_eq!(rt.find("mcp-test-cancel-probe"), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(node(&rt.accessibility_json(), "mcp-testing-probe").is_some());
    assert!(node(&rt.accessibility_json(), "mcp-test-result-probe").is_none());
    assert!(std::path::Path::new(&format!("/proc/{second_pid}")).exists());
    rt.click("mcp-test-cancel-probe");
    until(&mut rt, |_| {
        !std::path::Path::new(&format!("/proc/{second_pid}")).exists()
    });
}

#[test]
fn saved_mcp_test_actions_and_review_remain_reachable_at_desktop_and_narrow_widths() {
    for size in [(900.0, 700.0), (390.0, 844.0)] {
        for scene in ["mcp-peers", "mcp-test-review"] {
            let mut rt =
                test_app(scene, size).headless_runtime_with_on_ready(size, Env::new(true, 1.0));
            rt.frame(0.0);
            until(&mut rt, |rt| {
                let tree = rt.accessibility_json();
                if scene == "mcp-peers" {
                    node(&tree, "mcp-test-Local tools").is_some()
                        && node(&tree, "integrations-loading").is_none()
                        && node(&tree, "integration-confirmation").is_none()
                } else {
                    // Modal accessibility deliberately excludes background rows.
                    node(&tree, "integration-confirmation").is_some()
                        && node(&tree, "integration-confirm-accept").is_some()
                }
            });
            let actions: &[(&str, &str)] = if scene == "mcp-peers" {
                &[
                    ("mcp-edit-Local tools", "Edit settings"),
                    ("mcp-remove-Local tools", "Remove…"),
                    ("mcp-test-Local tools", "Test connection…"),
                ]
            } else {
                &[
                    ("integration-confirm-cancel", "Cancel"),
                    ("integration-confirm-accept", "Test connection"),
                ]
            };
            for &(key, label) in actions {
                rt.update(|_, tx| tx.scroll_into_view(key));
                rt.frame(DT);
                rt.settle_all();
                rt.frame(0.0);
                let elements = rt.elements();
                let (index, element) = elements
                    .iter()
                    .enumerate()
                    .find(|(_, el)| !el.exiting && !el.flying && el.key.as_deref() == Some(key))
                    .unwrap();
                assert!(!element.disabled, "{key} is disabled");
                assert!(
                    element.visible[2] >= 48.0 && element.visible[3] >= 48.0,
                    "{key} has a clipped touch target: {:?}",
                    element.visible
                );
                for (visible, raw) in element.visible.into_iter().zip(element.rect) {
                    assert!((visible - raw).abs() < 0.5, "{key} is ancestor-clipped");
                }
                let [x, y, w, h] = element.visible;
                assert!(
                    x >= 0.0 && x + w <= size.0 + 1.0 && y >= 0.0 && y + h <= size.1 + 1.0,
                    "{key} is outside the viewport: {:?}",
                    element.visible
                );
                let text = elements
                    .iter()
                    .find(|el| {
                        !el.exiting
                            && !el.flying
                            && el.text.as_deref() == Some(label)
                            && std::iter::successors(el.parent, |parent| elements[*parent].parent)
                                .any(|parent| parent == index)
                    })
                    .unwrap_or_else(|| panic!("missing {key} descendant label {label}"));
                let [width, height] = text.text_size.unwrap();
                assert!(
                    width > 0.0
                        && height > 0.0
                        && !text.text_cut
                        && width <= text.visible[2] + 0.5
                        && height <= text.visible[3] + 0.5,
                    "{key} label is clipped: {:?} within {:?}",
                    text.text_size,
                    text.visible
                );
            }
        }
    }
}

#[test]
fn cancelled_mcp_editor_leaves_configuration_unchanged_and_never_echoes_typed_targets() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    assert!(node(&rt.accessibility_json(), "mcp-empty").is_some());
    let empty = rt.accessibility_json().to_string();
    assert!(!empty.contains("Edit settings"));
    assert!(!empty.contains("Browse tools"));
    rt.click("mcp-add");
    type_into(&mut rt, "integration-name", "discard-me");
    type_into(&mut rt, "integration-command", "private-draft-command");
    type_into(&mut rt, "integration-token", "private-draft-token");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private-draft-command")
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private-draft-token")
    );
    rt.click("integration-editor-cancel");
    assert!(run(handle.mcp_peers()).unwrap().is_empty());
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-empty").is_some()
    });
    rt.click("mcp-add");
    assert!(node(&rt.accessibility_json(), "integration-editor").is_some());
    assert_eq!(value(&rt, "integration-command"), "");
    assert_eq!(value(&rt, "integration-token"), "");
}

#[test]
fn adding_a_duplicate_name_cannot_retarget_a_saved_peer_or_reuse_its_credentials() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.save_mcp(McpEdit {
        name: "existing".into(),
        enabled: true,
        command: SecretUpdate::Set("private-original-program".into()),
        token: SecretUpdate::Set("private-original-token".into()),
        ..Default::default()
    }))
    .unwrap();
    reload(&mut rt);
    rt.click("mcp-add");
    type_into(&mut rt, "integration-name", " existing ");
    rt.click("integration-http");
    type_into(
        &mut rt,
        "integration-url",
        "https://replacement.invalid/private-target",
    );
    rt.click("integration-save");
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("already exists"));
    assert!(!tree.contains("private-target"));
    assert!(!tree.contains("private-original-token"));
    let peers = run(handle.mcp_peers()).unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].transport, Some(McpTransport::Stdio));
    assert!(peers[0].enabled);
    type_into(&mut rt, "integration-name", "new-server");
    rt.click("integration-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-peer-new-server").is_some()
    });
    let peers = run(handle.mcp_peers()).unwrap();
    assert_eq!(peers[1].transport, Some(McpTransport::Http));
    assert_eq!(peers[1].state, PeerState::Stopped);
}

#[test]
fn stale_add_cannot_replace_a_peer_saved_while_the_editor_was_open() {
    for kind in ["mcp", "acp"] {
        let mut rt = app();
        let handle = rt.state.runtime_handle().unwrap();
        if kind == "acp" {
            rt.click("integrations-acp");
            until(&mut rt, |rt| {
                node(&rt.accessibility_json(), "acp-empty").is_some()
            });
        }
        rt.click(&format!("{kind}-add"));
        type_into(&mut rt, "integration-name", "shared");
        type_into(
            &mut rt,
            "integration-command",
            "private-replacement-command",
        );
        let command = SecretUpdate::Set("private-original-command".into());
        let env = Some([("KEY".into(), "private-original-key".into())].into());
        if kind == "mcp" {
            run(handle.save_mcp(McpEdit {
                name: "shared".into(),
                enabled: true,
                command,
                env,
                ..Default::default()
            }))
            .unwrap();
        } else {
            run(handle.save_acp(AcpEdit {
                name: "shared".into(),
                enabled: true,
                command,
                env,
                ..Default::default()
            }))
            .unwrap();
        }
        rt.click("integration-save");
        until(&mut rt, |rt| {
            let tree = rt.accessibility_json();
            node(&tree, "integration-error").is_some()
                || node(&tree, "integration-editor").is_none()
        });
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("already exists"));
        assert!(!tree.contains("private-original") && !tree.contains("private-replacement"));
        rt.click("integration-editor-cancel");
        until(&mut rt, |rt| {
            node(&rt.accessibility_json(), &format!("{kind}-peer-shared")).is_some()
        });
        let peers = if kind == "mcp" {
            run(handle.mcp_peers())
        } else {
            run(handle.acp_peers())
        }
        .unwrap();
        assert_eq!(peers.len(), 1);
        assert!(peers[0].enabled && peers[0].has_secrets);
        assert_eq!(peers[0].state, PeerState::Stopped);
    }
}

#[test]
fn remote_plaintext_mcp_save_explains_https_without_echoing_the_target() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("mcp-add");
    type_into(&mut rt, "integration-name", "remote");
    rt.click("integration-http");
    type_into(
        &mut rt,
        "integration-url",
        "http://remote.invalid/?token=private-endpoint",
    );
    rt.click("integration-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "integration-error").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "integration-error")
            .unwrap()
            .to_string()
            .contains("HTTPS")
    );
    assert!(node(&tree, "integration-editor").is_some());
    assert!(!tree.to_string().contains("private-endpoint"));
    assert!(run(handle.mcp_peers()).unwrap().is_empty());
}

#[test]
fn mcp_save_updates_only_the_selected_peer_and_reopens_with_write_only_fields_empty() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    for name in ["alpha", "beta"] {
        run(handle.save_mcp(McpEdit {
            name: name.into(),
            enabled: true,
            command: SecretUpdate::Set(format!("private-{name}-target")),
            ..McpEdit::default()
        }))
        .unwrap();
    }
    reload(&mut rt);
    rt.click("mcp-edit-alpha");
    assert_eq!(value(&rt, "integration-command"), "");
    type_into(&mut rt, "integration-command", "private-replacement-target");
    rt.click("integration-enabled");
    rt.click("integration-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "integration-editor").is_none()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    let peers = run(handle.mcp_peers()).unwrap();
    assert_eq!(peers.len(), 2);
    assert!(
        !peers
            .iter()
            .find(|peer| peer.name == "alpha")
            .unwrap()
            .enabled
    );
    assert!(
        peers
            .iter()
            .find(|peer| peer.name == "beta")
            .unwrap()
            .enabled
    );
    assert!(
        peers
            .iter()
            .all(|peer| matches!(peer.state, PeerState::Stopped))
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private-replacement-target")
    );
    rt.click("mcp-edit-alpha");
    assert_eq!(value(&rt, "integration-command"), "");
    assert_eq!(value(&rt, "integration-token"), "");
}

#[test]
fn empty_acp_registry_is_not_an_agent_and_blank_prompts_do_not_start_a_session() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("integrations-acp");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "acp-empty").is_some()
    });
    type_into(&mut rt, "acp-session-id", "sess-9");
    rt.click("acp-prompt");
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Enter a prompt first.")
    );
    rt.update(|_, tx| tx.focus("acp-session-id", true));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Command('a')));
    rt.key(KeyEvent {
        key: Key::Backspace,
        mods: Default::default(),
    });
    rt.frame(DT);
    type_into(&mut rt, "acp-prompt-text", "hello session");
    rt.click("acp-prompt");
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Enter a session id first.")
    );
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
}

const REPLY_FIXTURE: &str = "ANIMA_RUNE_ACP_REPLY_FIXTURE";

// Re-executed only by the selection test. Hold the reply until the test answers
// the permission so a second start attempt occurs during a real prompt.
#[test]
fn session_selection_agent() {
    use serde_json::{Value as Json, json};
    use std::io::{BufRead, Write};

    if std::env::var_os(REPLY_FIXTURE).is_none() {
        return;
    }
    let mut out = std::io::stdout().lock();
    writeln!(out).unwrap();
    let mut lines = std::io::stdin().lock().lines();
    while let Some(Ok(line)) = lines.next() {
        let request: Json = serde_json::from_str(&line).unwrap();
        let result = match request["method"].as_str() {
            Some("initialize") => json!({"protocolVersion": 1}),
            Some("session/new") => json!({"sessionId": "external-id"}),
            Some("session/prompt") => {
                let ask = json!({"jsonrpc":"2.0", "id":409, "method":"session/request_permission", "params":{
                    "sessionId":"external-id", "toolCall":{"title":"Edit"},
                    "options":[{"optionId":"no", "kind":"reject_once"}]
                }});
                writeln!(out, "{ask}").unwrap();
                out.flush().unwrap();
                let Some(Ok(answer)) = lines.next() else {
                    return;
                };
                let choice: Json = serde_json::from_str(&answer).unwrap();
                assert_eq!(choice["result"]["outcome"]["optionId"], "no");
                let update = json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                    "sessionId":"external-id", "update":{"sessionUpdate":"agent_message_chunk",
                        "content":{"type":"text", "text":"Private reply for the first agent only."}}
                }});
                writeln!(out, "{update}").unwrap();
                json!({"stopReason":"end_turn"})
            }
            _ => continue,
        };
        let reply = json!({"jsonrpc":"2.0", "id":request["id"], "result":result});
        writeln!(out, "{reply}").unwrap();
        out.flush().unwrap();
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_close_acknowledged_removes_only_its_live_session_after_remote_ack() {
    use std::io::{BufRead, Write};

    const CHILD: &str = "ANIMA_RUNE_ACP_CLOSE_CHILD";
    const TEST: &str = "acp_close_acknowledged_removes_only_its_live_session_after_remote_ack";
    if let Some(path) = std::env::var_os(CHILD) {
        let path = std::path::PathBuf::from(path);
        let mut alive = std::fs::File::create(path.with_extension("alive")).unwrap();
        alive.try_lock().unwrap();
        writeln!(alive, "{}", std::process::id()).unwrap();
        let mut requests = std::fs::File::create(path.with_extension("requests")).unwrap();
        let mut out = std::io::stdout().lock();
        writeln!(out).unwrap();
        for line in std::io::stdin().lock().lines() {
            let request: Json = serde_json::from_str(&line.unwrap()).unwrap();
            writeln!(requests, "{request}").unwrap();
            requests.flush().unwrap();
            let result = match request["method"].as_str() {
                Some("initialize") => json!({
                    "protocolVersion": 1,
                    "agentCapabilities": {"sessionCapabilities": {"close": {}}}
                }),
                Some("session/new") => json!({"sessionId": "sess-9"}),
                Some("session/close") => {
                    assert_eq!(request["params"]["sessionId"], "sess-9");
                    std::fs::write(
                        path.with_extension("closing"),
                        b"waiting for acknowledgement",
                    )
                    .unwrap();
                    let gate = std::fs::OpenOptions::new()
                        .write(true)
                        .open(path.with_extension("gate"))
                        .unwrap();
                    gate.lock().unwrap();
                    if std::env::var("ANIMA_RUNE_CLOSE_MODE").as_deref() == Ok("refuse") {
                        writeln!(out,"{}",json!({"jsonrpc":"2.0","id":request["id"],"error":{
                            "code":-32000,"message":format!("agent is busy sess-9 TC38-private-credential {}END-OF-REASON{}", "界".repeat(460), "界".repeat(100))
                        }})).unwrap();
                        out.flush().unwrap();
                        continue;
                    }
                    json!({})
                }
                Some("session/prompt") => {
                    assert_eq!(request["params"]["sessionId"], "sess-9");
                    writeln!(out, "{}", json!({
                        "jsonrpc": "2.0", "method": "session/update", "params": {
                            "sessionId": "sess-9", "update": {
                                "sessionUpdate": "agent_message_chunk",
                                "content": {"type": "text", "text": "Other session remains usable."}
                            }
                        }
                    })).unwrap();
                    json!({"stopReason": "end_turn"})
                }
                _ => panic!("unexpected ACP lifecycle action"),
            };
            writeln!(
                out,
                "{}",
                json!({
                    "jsonrpc": "2.0", "id": request["id"], "result": result
                })
            )
            .unwrap();
            out.flush().unwrap();
        }
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    for name in ["first", "second"] {
        let path = root.path().join(name);
        run(handle.save_acp(AcpEdit {
            name: name.into(),
            enabled: true,
            command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
            args: Some(vec![
                "--exact".into(),
                TEST.into(),
                "--nocapture".into(),
                "--quiet".into(),
            ]),
            env: Some([(CHILD.into(), path.to_str().unwrap().into())].into()),
            ..AcpEdit::default()
        }))
        .unwrap();
    }
    let saved_registry = std::fs::read(paths.data.join("acp.json")).unwrap();
    let gate = std::fs::File::create(root.path().join("first.gate")).unwrap();
    gate.try_lock().unwrap();
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| rt.find("integrations-acp").is_some());
    rt.click("integrations-acp");
    until(&mut rt, |rt| {
        rt.find("acp-start-first").is_some() && rt.find("integrations-loading").is_none()
    });
    let mut sessions = Vec::new();
    for name in ["first", "second"] {
        rt.click(&format!("acp-start-{name}"));
        assert!(rt.find("integration-confirm-accept").is_some());
        rt.click("integration-confirm-accept");
        until(&mut rt, |rt| {
            rt.find("integrations-loading").is_none()
                && run(handle.acp_sessions()).unwrap().iter().any(|session| {
                    session.peer == name
                        && value(rt, "acp-session-id") == session.id
                        && rt.find(&format!("acp-select-{}", session.id)).is_some()
                })
        });
        let session = run(handle.acp_sessions())
            .unwrap()
            .into_iter()
            .find(|session| session.peer == name)
            .unwrap();
        assert_eq!(value(&rt, "acp-session-id"), session.id);
        sessions.push(session);
    }
    let first = &sessions[0].id;
    let second = &sessions[1].id;
    assert_ne!(
        first, second,
        "remote IDs must not define local session identity"
    );
    rt.click(&format!("acp-select-{first}"));
    type_into(&mut rt, "acp-prompt-text", "Keep this unsent message");
    let close = format!("acp-close-{first}");
    assert!(
        rt.find(&close).is_some(),
        "a live ACP session must offer Close session separately from Force stop agent"
    );
    rt.click(&close);
    until(&mut rt, |_| root.path().join("first.closing").exists());
    let pending = rt.accessibility_json().to_string();
    assert!(
        !pending.contains("Closed session"),
        "sending close is not acknowledgement"
    );
    assert!(rt.find(&format!("acp-stop-{first}")).is_some());
    let live = run(handle.acp_sessions()).unwrap();
    assert!(live.iter().any(|session| &session.id == first));
    assert!(
        live.iter()
            .any(|session| &session.id == second && !session.busy)
    );
    let alive = std::fs::OpenOptions::new()
        .write(true)
        .open(root.path().join("first.alive"))
        .unwrap();
    assert!(
        alive.try_lock().is_err(),
        "pending close must retain its owned child"
    );
    assert_eq!(value(&rt, "acp-prompt-text"), "Keep this unsent message");
    drop(gate);
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Closed session")
    });
    let remaining = run(handle.acp_sessions()).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, *second);
    assert_eq!(remaining[0].peer, "second");
    assert!(rt.find(&format!("acp-select-{first}")).is_none());
    assert!(rt.find(&format!("acp-select-{second}")).is_some());
    alive
        .try_lock()
        .expect("a close success must release its child before publishing success");
    let pid = std::fs::read_to_string(root.path().join("first.alive")).unwrap();
    assert!(
        !std::path::Path::new(&format!("/proc/{}", pid.trim())).exists(),
        "a close success must reap its child before publishing success"
    );
    assert_eq!(
        std::fs::read(paths.data.join("acp.json")).unwrap(),
        saved_registry
    );
    assert_eq!(
        run(handle.acp_prompt(second, "Still here?".into())).unwrap(),
        "Other session remains usable."
    );
    let first_requests = std::fs::read_to_string(root.path().join("first.requests")).unwrap();
    let methods: Vec<_> = first_requests
        .lines()
        .map(|line| serde_json::from_str::<Json>(line).unwrap())
        .collect();
    assert_eq!(
        methods
            .iter()
            .filter(|request| request["method"] == "session/close")
            .count(),
        1
    );
    assert!(
        methods
            .iter()
            .all(|request| request["method"] != "session/delete")
    );
    let second_requests = std::fs::read_to_string(root.path().join("second.requests")).unwrap();
    assert!(!second_requests.contains("session/close"));
    assert!(!second_requests.contains("session/delete"));
    run(handle.acp_stop(second)).unwrap();
}

#[cfg(target_os = "linux")]
fn close_keyboard_activate(rt: &mut Runtime<State>, key: &str) {
    until(rt, |rt| {
        rt.elements().iter().any(|element| {
            !element.exiting
                && !element.flying
                && element.key.as_deref() == Some(key)
                && !element.disabled
        })
    });
    rt.update(|_, tx| tx.focus(key, true));
    rt.frame(DT);
    assert!(discord_flag(&rt.accessibility_json(), key, "focused"));
    rt.key(Key::Enter.into());
    // Commit this activation before moving focus or consulting readiness.
    rt.frame(DT);
}

#[cfg(target_os = "linux")]
fn close_action_geometry(
    rt: &mut Runtime<State>,
    key: &str,
    label: &str,
    size: (f32, f32),
    disabled: bool,
) {
    rt.update(|_, tx| tx.scroll_into_view(key));
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.0);
    let elements = rt.elements();
    let (index, button) = elements
        .iter()
        .enumerate()
        .find(|(_, element)| {
            !element.exiting && !element.flying && element.key.as_deref() == Some(key)
        })
        .unwrap();
    assert_eq!(button.disabled, disabled, "wrong {key} admission state");
    assert!((button.scale - 1.0).abs() < 0.001);
    assert!(
        button.visible[2] >= 48.0 && button.visible[3] >= 48.0,
        "{key} has a clipped target: {:?}",
        button.visible
    );
    for (visible, raw) in button.visible.into_iter().zip(button.rect) {
        assert!((visible - raw).abs() < 0.5, "{key} is ancestor-clipped");
    }
    let [x, y, width, height] = button.visible;
    assert!(x >= 0.0 && y >= 0.0 && x + width <= size.0 + 0.5 && y + height <= size.1 + 0.5);
    let card = std::iter::successors(button.parent, |parent| elements[*parent].parent)
        .map(|parent| &elements[parent])
        .find(|parent| {
            parent
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("acp-session-"))
        })
        .unwrap();
    assert!(x >= card.rect[0] + 15.5 && x + width <= card.rect[0] + card.rect[2] - 15.5);
    let text = elements
        .iter()
        .find(|element| {
            !element.exiting
                && !element.flying
                && element.text.as_deref() == Some(label)
                && std::iter::successors(element.parent, |parent| elements[*parent].parent)
                    .any(|parent| parent == index)
        })
        .unwrap();
    let [text_width, text_height] = text.text_size.unwrap();
    assert!((text.scale - 1.0).abs() < 0.001);
    assert!(text_width > 0.0 && text_height > 0.0 && !text.text_cut && !text.truncate);
    assert!(text_width <= text.visible[2] + 0.5 && text_height <= text.visible[3] + 0.5);
    assert!(
        text.visible[0] >= x
            && text.visible[1] >= y
            && text.visible[0] + text_width <= x + width + 0.5
            && text.visible[1] + text_height <= y + height + 0.5
    );
}

#[cfg(target_os = "linux")]
fn close_feedback_geometry(rt: &mut Runtime<State>, expected: &str, size: (f32, f32)) {
    // Derive both receipt-edge offsets from an actual, unclipped scroll origin.
    rt.update(|_, tx| tx.scroll_to_y("integrations-scroll", 0.0));
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.0);
    let elements = rt.elements();
    let line = elements
        .iter()
        .find(|element| {
            !element.exiting
                && !element.flying
                && element.key.as_deref() == Some("acp-close-result")
        })
        .unwrap();
    let viewport = elements
        .iter()
        .find(|element| {
            !element.exiting
                && !element.flying
                && element.key.as_deref() == Some("integrations-scroll")
        })
        .unwrap();
    let viewport_top = viewport.visible[1].max(0.0);
    let viewport_bottom = (viewport.visible[1] + viewport.visible[3]).min(size.1);
    let text_top = line.rect[1] + line.inset[1];
    let text_bottom = text_top + line.text_size.unwrap()[1];
    let offsets = [
        (text_top - viewport_top).max(0.0),
        (text_bottom - viewport_bottom).max(0.0),
    ];
    for (edge, offset) in offsets.into_iter().enumerate() {
        rt.update(|_, tx| tx.scroll_to_y("integrations-scroll", offset));
        rt.frame(DT);
        rt.settle_all();
        rt.frame(0.0);
        let elements = rt.elements();
        let line = elements
            .iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some("acp-close-result")
            })
            .unwrap();
        let card = elements
            .iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some("acp-close-receipt")
            })
            .unwrap();
        let viewport = elements
            .iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some("integrations-scroll")
            })
            .unwrap();
        assert_eq!(
            line.text.as_deref(),
            Some(expected),
            "feedback text was changed to fit"
        );
        assert!((line.scale - 1.0).abs() < 0.001);
        let [width, height] = line.text_size.unwrap();
        assert!(width > 0.0 && height > 0.0 && !line.text_cut && !line.truncate);
        assert!(width <= line.visible[2] + 0.5 && line.visible[2] > 0.0 && line.visible[3] > 0.0);
        assert!(
            line.rect[0] >= card.rect[0] + 15.5
                && line.rect[0] + width <= card.rect[0] + card.rect[2] - 15.5
        );
        assert!(line.visible[0] >= 0.0 && line.visible[0] + width <= size.0 + 0.5);
        let visible_top = line.visible[1].max(viewport.visible[1]).max(0.0);
        let visible_bottom = (line.visible[1] + line.visible[3])
            .min(viewport.visible[1] + viewport.visible[3])
            .min(size.1);
        let top = line.rect[1] + line.inset[1];
        let bottom = top + height;
        let line_height = line.text_style.as_ref().unwrap().line_height.min(height);
        assert!(line_height > 0.0);
        if edge == 0 {
            assert!(
                top >= visible_top - 0.5 && top + line_height <= visible_bottom + 0.5,
                "first feedback line cannot be reached"
            );
        } else {
            assert!(
                bottom - line_height >= visible_top - 0.5 && bottom <= visible_bottom + 0.5,
                "last feedback line cannot be reached"
            );
        }
        if height <= viewport.visible[3] {
            assert!(
                top >= visible_top - 0.5 && bottom <= visible_bottom + 0.5,
                "short feedback is vertically clipped"
            );
        }
    }
}

#[cfg(target_os = "linux")]
fn close_ui_app(
    size: (f32, f32),
    mode: &str,
) -> (
    tempfile::TempDir,
    anima_runtime::RuntimeHandle,
    Runtime<State>,
    Vec<String>,
) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    for name in ["first", "second"] {
        run(handle.save_acp(AcpEdit {
            name: name.into(),
            enabled: true,
            command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
            args: Some(vec![
                "--exact".into(),
                "acp_close_acknowledged_removes_only_its_live_session_after_remote_ack".into(),
                "--nocapture".into(),
                "--quiet".into(),
            ]),
            env: Some(
                [
                    (
                        "ANIMA_RUNE_ACP_CLOSE_CHILD".into(),
                        root.path().join(name).to_str().unwrap().into(),
                    ),
                    ("ANIMA_RUNE_CLOSE_MODE".into(), mode.into()),
                    (
                        "PRIVATE_CREDENTIAL".into(),
                        "TC38-private-credential".into(),
                    ),
                ]
                .into(),
            ),
            ..AcpEdit::default()
        }))
        .unwrap();
    }
    let mut rt = test_app_with_runtime("integrations", size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| rt.find("integrations-acp").is_some());
    close_keyboard_activate(&mut rt, "integrations-acp");
    until(&mut rt, |rt| {
        rt.find("acp-start-first").is_some() && rt.find("integrations-loading").is_none()
    });
    let mut ids = Vec::new();
    for name in ["first", "second"] {
        close_keyboard_activate(&mut rt, &format!("acp-start-{name}"));
        close_keyboard_activate(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            rt.find("integrations-loading").is_none()
                && run(handle.acp_sessions()).unwrap().iter().any(|session| {
                    session.peer == name
                        && value(rt, "acp-session-id") == session.id
                        && rt.find(&format!("acp-select-{}", session.id)).is_some()
                })
        });
        ids.push(value(&rt, "acp-session-id"));
    }
    (root, handle, rt, ids)
}

#[cfg(target_os = "linux")]
fn close_gate(root: &tempfile::TempDir, name: &str) -> std::fs::File {
    let gate = std::fs::File::create(root.path().join(name).with_extension("gate")).unwrap();
    gate.try_lock().unwrap();
    gate
}

#[cfg(target_os = "linux")]
fn close_capture(rt: &mut Runtime<State>, name: &str) {
    let Some(directory) = std::env::var_os("ANIMA_TC38_CAPTURE_DIR") else {
        return;
    };
    rt.update(|_, tx| tx.scroll_into_view("acp-close-result"));
    rt.frame(DT);
    rt.settle_all();
    let directory = std::path::PathBuf::from(directory);
    std::fs::create_dir_all(&directory).unwrap();
    let frame_time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    let tree = rune::tooling::tree_json_core(rt.core(), frame_time);
    let pixels = rt.capture_subtree_pixels("integrations-page").unwrap();
    pixels
        .with_rgba(|width, height, bytes| {
            image::save_buffer(
                directory.join(format!("{name}.png")),
                bytes,
                width,
                height,
                image::ColorType::Rgba8,
            )
            .unwrap();
        })
        .expect("captured page must be CPU readable");
    std::fs::write(directory.join(format!("{name}.json")), tree.to_string()).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn acp_close_receipts_are_readable_and_preserve_other_session_at_desktop_and_phone() {
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        for mode in ["ack", "refuse"] {
            let (root, handle, mut rt, ids) = close_ui_app(size, mode);
            let gate = close_gate(&root, "first");
            close_keyboard_activate(&mut rt, &format!("acp-select-{}", ids[0]));
            type_into(&mut rt, "acp-prompt-text", "Keep the unsent draft");
            close_action_geometry(
                &mut rt,
                &format!("acp-close-{}", ids[0]),
                "Close session",
                size,
                false,
            );
            close_action_geometry(
                &mut rt,
                &format!("acp-stop-{}", ids[0]),
                "Force stop agent",
                size,
                false,
            );
            close_keyboard_activate(&mut rt, &format!("acp-close-{}", ids[0]));
            until(&mut rt, |_| root.path().join("first.closing").exists());
            assert!(!discord_flag(
                &rt.accessibility_json(),
                &format!("acp-stop-{}", ids[0]),
                "disabled"
            ));
            close_action_geometry(
                &mut rt,
                &format!("acp-close-{}", ids[0]),
                "Closing session…",
                size,
                true,
            );
            close_action_geometry(
                &mut rt,
                &format!("acp-stop-{}", ids[0]),
                "Force stop agent",
                size,
                false,
            );
            close_feedback_geometry(
                &mut rt,
                "Waiting for first to acknowledge session closure. Force stop remains available.",
                size,
            );
            close_capture(&mut rt, &format!("{label}-{mode}-pending"));
            drop(gate);
            until(&mut rt, |rt| {
                rt.find("integrations-loading").is_none()
                    && rt
                        .accessibility_json()
                        .to_string()
                        .contains(if mode == "ack" {
                            "Closed session for first."
                        } else {
                            "agent is busy"
                        })
            });
            assert_eq!(value(&rt, "acp-prompt-text"), "Keep the unsent draft");
            assert_eq!(value(&rt, "acp-session-id"), ids[0]);
            assert!(rt.find(&format!("acp-select-{}", ids[1])).is_some());
            let public = rt.accessibility_json().to_string();
            assert!(!public.contains("sess-9") && !public.contains("TC38-private-credential"));
            let expected = if mode == "ack" {
                "Closed session for first.".to_owned()
            } else {
                format!(
                    "The agent first refused to close its session: agent is busy [private] [private] {}END-OF-REASON{}…",
                    "界".repeat(460),
                    "界".repeat(4)
                )
            };
            close_feedback_geometry(&mut rt, &expected, size);
            close_capture(
                &mut rt,
                &format!(
                    "{label}-{mode}-{}",
                    if mode == "ack" { "closed" } else { "refused" }
                ),
            );
            if mode == "refuse" {
                run(handle.acp_stop(&ids[0])).unwrap();
            }
            run(handle.acp_stop(&ids[1])).unwrap();
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn held_acp_close_cannot_execute_after_leaving_and_reopening_the_visit() {
    for route in [
        "outer",
        "tab",
        "editor",
        "coalesced-outer",
        "selection",
        "manual",
    ] {
        let (root, handle, mut rt, ids) = close_ui_app(SIZE, "ack");
        let gate = close_gate(&root, "first");
        close_keyboard_activate(&mut rt, &format!("acp-select-{}", ids[0]));
        let key = format!("acp-close-{}", ids[0]);
        rt.update(|_, tx| tx.scroll_to_y("integrations-scroll", 0.0));
        rt.frame(DT);
        rt.update(|_, tx| tx.scroll_into_view(key.clone()));
        rt.frame(DT);
        rt.settle_all();
        let original = rt
            .elements()
            .into_iter()
            .find(|element| !element.exiting && element.key.as_deref() == Some(key.as_str()))
            .unwrap()
            .rect;
        let (x, y) = rt.find(&key).unwrap();
        rt.pointer_down(x, y);
        rt.frame(DT);
        assert!(rt.pressing());
        match route {
            "tab" => {
                close_keyboard_activate(&mut rt, "integrations-mcp");
                close_keyboard_activate(&mut rt, "integrations-acp");
            }
            "editor" => {
                close_keyboard_activate(&mut rt, "acp-edit-first");
                close_keyboard_activate(&mut rt, "integration-editor-cancel");
            }
            "selection" => {
                close_keyboard_activate(&mut rt, &format!("acp-select-{}", ids[1]));
                close_keyboard_activate(&mut rt, &format!("acp-select-{}", ids[0]));
            }
            "manual" => {
                type_into(&mut rt, "acp-session-id", &ids[1]);
                type_into(&mut rt, "acp-session-id", &ids[0]);
            }
            _ => {
                rt.update(|s, _| s.navigate(Screen::Settings));
                if route != "coalesced-outer" {
                    rt.frame(DT);
                }
                rt.update(|s, _| s.navigate(Screen::Integrations));
            }
        }
        until(&mut rt, |rt| {
            rt.find(&key).is_some() && rt.find("integrations-loading").is_none()
        });
        rt.update(|_, tx| tx.scroll_to_y("integrations-scroll", 0.0));
        rt.frame(DT);
        rt.update(|_, tx| tx.scroll_into_view(key.clone()));
        rt.frame(DT);
        rt.settle_all();
        let replacement = rt
            .elements()
            .into_iter()
            .find(|element| !element.exiting && element.key.as_deref() == Some(key.as_str()))
            .unwrap()
            .rect;
        for (before, after) in original.into_iter().zip(replacement) {
            assert!(
                (before - after).abs() < 0.5,
                "replacement moved away from the held release on {route}"
            );
        }
        assert!(
            x >= replacement[0]
                && x <= replacement[0] + replacement[2]
                && y >= replacement[1]
                && y <= replacement[1] + replacement[3]
        );
        rt.pointer_up(x, y);
        rt.frame(DT);
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, "acp-close-result").is_none(),
            "stale Up mutated close UI on {route}"
        );
        assert!(
            !tree.to_string().contains("Working"),
            "stale Up admitted work on {route}"
        );
        assert!(!discord_flag(&tree, &key, "disabled"));
        assert!(
            !root.path().join("first.closing").exists(),
            "stale held press dispatched on {route}"
        );
        close_keyboard_activate(&mut rt, &key);
        until(&mut rt, |_| root.path().join("first.closing").exists());
        assert_eq!(
            std::fs::read_to_string(root.path().join("first.requests"))
                .unwrap()
                .matches("session/close")
                .count(),
            1
        );
        drop(gate);
        until(&mut rt, |rt| {
            rt.accessibility_json()
                .to_string()
                .contains("Closed session for first.")
        });
        run(handle.acp_stop(&ids[1])).unwrap();
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_close_selection_and_manual_edit_discard_receipt_while_owned_worker_drains() {
    for target_change in ["selection", "manual"] {
        let (root, handle, mut rt, ids) = close_ui_app(SIZE, "ack");
        let first = close_gate(&root, "first");
        let registry = ProfilePaths::preview(root.path())
            .unwrap()
            .data
            .join("acp.json");
        let saved_registry = std::fs::read(&registry).unwrap();
        close_keyboard_activate(&mut rt, &format!("acp-select-{}", ids[0]));
        type_into(&mut rt, "acp-prompt-text", "Keep the target-change draft");
        close_keyboard_activate(&mut rt, &format!("acp-close-{}", ids[0]));
        until(&mut rt, |_| root.path().join("first.closing").exists());
        if target_change == "selection" {
            close_keyboard_activate(&mut rt, &format!("acp-select-{}", ids[1]));
        } else {
            type_into(&mut rt, "acp-session-id", &ids[1]);
        }
        assert_eq!(value(&rt, "acp-session-id"), ids[1]);
        assert!(node(&rt.accessibility_json(), "acp-close-result").is_none());
        let sessions = run(handle.acp_sessions()).unwrap();
        assert!(
            sessions
                .iter()
                .any(|session| session.id == ids[0] && session.busy)
        );
        assert!(
            sessions
                .iter()
                .any(|session| session.id == ids[1] && !session.busy)
        );
        drop(first);
        until(&mut rt, |_| {
            run(handle.acp_sessions())
                .unwrap()
                .iter()
                .all(|session| session.id != ids[0])
        });
        rt.frame(DT);
        rt.settle_all();
        rt.frame(DT);
        assert_eq!(value(&rt, "acp-session-id"), ids[1]);
        assert_eq!(
            value(&rt, "acp-prompt-text"),
            "Keep the target-change draft"
        );
        let tree = rt.accessibility_json();
        assert!(node(&tree, "acp-close-result").is_none());
        assert!(!tree.to_string().contains("Closed session for first"));
        assert!(!discord_flag(
            &tree,
            &format!("acp-close-{}", ids[1]),
            "disabled"
        ));
        assert!(
            !std::fs::read_to_string(root.path().join("second.requests"))
                .unwrap()
                .contains("session/close")
        );
        assert_eq!(std::fs::read(&registry).unwrap(), saved_registry);
        run(handle.acp_stop(&ids[1])).unwrap();
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_close_pending_force_stop_remains_live_and_cannot_publish_closed() {
    let (root, handle, mut rt, ids) = close_ui_app(SIZE, "ack");
    let _gate = close_gate(&root, "first");
    rt.click(&format!("acp-close-{}", ids[0]));
    until(&mut rt, |_| root.path().join("first.closing").exists());
    rt.click(&format!("acp-stop-{}", ids[0]));
    until(&mut rt, |rt| {
        rt.find("integrations-loading").is_none()
            && rt.find(&format!("acp-select-{}", ids[0])).is_none()
    });
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Closed session")
    );
    assert!(node(&rt.accessibility_json(), "acp-close-result").is_none());
    assert!(rt.find(&format!("acp-select-{}", ids[1])).is_some());
    let alive = std::fs::OpenOptions::new()
        .write(true)
        .open(root.path().join("first.alive"))
        .unwrap();
    alive
        .try_lock()
        .expect("Force stop did not release the pending-close child");
    run(handle.acp_stop(&ids[1])).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn acp_close_replaced_waiter_drains_without_replacing_new_target_or_reopened_visit() {
    let (root, handle, mut rt, ids) = close_ui_app(SIZE, "ack");
    let first = close_gate(&root, "first");
    let second = close_gate(&root, "second");
    rt.click(&format!("acp-close-{}", ids[0]));
    until(&mut rt, |_| root.path().join("first.closing").exists());
    rt.click(&format!("acp-close-{}", ids[1]));
    until(&mut rt, |_| root.path().join("second.closing").exists());
    drop(first);
    until(&mut rt, |_| {
        run(handle.acp_sessions())
            .unwrap()
            .iter()
            .all(|session| session.id != ids[0])
    });
    // The first waiter was discarded; this witnesses owned drain, not delivery
    // of a stale Closed callback. Consume UI work before inspecting target B.
    rt.frame(DT);
    rt.settle_all();
    rt.frame(DT);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Waiting for second"));
    assert!(!tree.contains("Closed session for first"));
    rt.update(|s, _| s.navigate(Screen::Settings));
    rt.frame(DT);
    rt.update(|s, _| s.navigate(Screen::Integrations));
    until(&mut rt, |rt| {
        rt.find("integrations-loading").is_none()
            && rt.find(&format!("acp-stop-{}", ids[1])).is_some()
    });
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Working") && !tree.contains("Prompting"));
    assert!(node(&rt.accessibility_json(), "acp-close-result").is_none());
    assert!(!discord_flag(
        &rt.accessibility_json(),
        &format!("acp-stop-{}", ids[1]),
        "disabled"
    ));
    drop(second);
    until(&mut rt, |_| run(handle.acp_sessions()).unwrap().is_empty());
    rt.frame(DT);
    assert!(node(&rt.accessibility_json(), "acp-close-result").is_none());
}

#[test]
fn agent_start_and_manual_selection_never_relabel_another_sessions_reply() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    for name in ["first", "second"] {
        run(handle.save_acp(AcpEdit {
            name: name.into(),
            enabled: true,
            command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
            args: Some(vec![
                "--exact".into(),
                "session_selection_agent".into(),
                "--nocapture".into(),
                "--quiet".into(),
            ]),
            env: Some([(REPLY_FIXTURE.into(), "active".into())].into()),
            ..AcpEdit::default()
        }))
        .unwrap();
    }
    rt.click("integrations-acp");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "acp-start-first").is_some()
    });
    rt.click("acp-start-first");
    rt.click("integration-confirm-accept");
    until(&mut rt, |rt| {
        !value(rt, "acp-session-id").is_empty()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    let first = value(&rt, "acp-session-id");
    type_into(&mut rt, "acp-prompt-text", "Please check this.");
    rt.click("acp-prompt");
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Permission requests")
    });
    rt.click("acp-start-second");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
    assert_eq!(value(&rt, "acp-session-id"), first);
    let permission = run(handle.acp_permissions()).unwrap().remove(0);
    rt.click(&format!("permission-reject-{}", permission.id));
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Private reply for the first agent only.")
    });
    rt.click("acp-start-second");
    rt.click("integration-confirm-accept");
    until(&mut rt, |rt| {
        value(rt, "acp-session-id") != first
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    let second = value(&rt, "acp-session-id");
    assert!(!second.is_empty());
    assert!(node(&rt.accessibility_json(), "acp-answer").is_none());
    rt.click("acp-prompt");
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Permission requests")
    });
    let permission = run(handle.acp_permissions()).unwrap().remove(0);
    rt.click(&format!("permission-reject-{}", permission.id));
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "acp-answer").is_some()
    });
    type_into(&mut rt, "acp-session-id", &first);
    assert!(node(&rt.accessibility_json(), "acp-answer").is_none());
    run(handle.acp_stop(&first)).unwrap();
    run(handle.acp_stop(&second)).unwrap();
}

#[test]
fn stale_agent_session_fails_without_respawn_and_keeps_the_prompt_retryable() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("integrations-acp");
    type_into(&mut rt, "acp-session-id", "not-running");
    type_into(&mut rt, "acp-prompt-text", "Keep this unsent message");
    rt.click("acp-prompt");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "integration-error").is_some()
    });
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("no longer available")
    );
    assert_eq!(value(&rt, "acp-prompt-text"), "Keep this unsent message");
    let tree = rt.accessibility_json();
    let button = node(&tree, "acp-prompt").unwrap();
    assert!(
        !button
            .get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| states
                .iter()
                .any(|state| state.as_str() == Some("disabled")))
    );
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
}

fn seeded_discord(source: &Json) -> (tempfile::TempDir, Connection, Runtime<State>) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let file = paths.data.join("airi.sqlite");
    SettingsRepo::new(Database::open(&file).unwrap())
        .set(DiscordSettings::KEY, source)
        .unwrap();
    let profile = Profile::open(paths).unwrap();
    run(profile.handle().skip_onboarding()).unwrap();
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    rt.frame(0.);
    until(&mut rt, |rt| {
        rt.find("integrations-discord").is_some() && rt.find("integrations-loading").is_none()
    });
    (root, Connection::open(file).unwrap(), rt)
}

fn discord_row(db: &Connection) -> Json {
    let text: String = db
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [DiscordSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn replace_discord_row(db: &Connection, row: &Json) {
    db.execute(
        "UPDATE settings SET value=?1 WHERE key=?2",
        [row.to_string(), DiscordSettings::KEY.to_owned()],
    )
    .unwrap();
}

fn discord_flag(tree: &Value, key: &str, state: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|flag| flag.as_str() == Some(state)))
}

fn open_discord(rt: &mut Runtime<State>) {
    rt.click("integrations-discord");
    until(rt, |rt| rt.find("discord-save").is_some());
}

fn save_discord(rt: &mut Runtime<State>) {
    rt.click("discord-save");
    until(rt, |rt| rt.find("discord-saved").is_some());
    assert!(rt.find("discord-dirty").is_none());
}

#[test]
fn discord_loads_on_selection_and_offers_the_exact_ordered_local_choices() {
    fn choices<'a>(node: &'a Value, radios: &mut Vec<(&'a str, &'a str)>) {
        if node.get("role").and_then(Value::as_str) == Some("radio-button") {
            radios.push((
                node.get("key").and_then(Value::as_str).unwrap(),
                node.get("name").and_then(Value::as_str).unwrap(),
            ));
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            for child in children {
                choices(child, radios);
            }
        }
    }

    let (_root, _, mut rt) = seeded_discord(&json!({
        "enabled": false, "token": "stored-bot-token", "executionMode": "remote"
    }));
    let before = rt.accessibility_json();
    assert!(node(&before, "integrations-discord").is_some());
    for key in ["discord-execution-remote", "discord-token", "discord-save"] {
        assert!(node(&before, key).is_none());
    }
    assert!(!before.to_string().contains("Bot token configured."));
    open_discord(&mut rt);
    let tree = rt.accessibility_json();
    assert!(tree.to_string().contains("Bot token configured."));
    assert!(!tree.to_string().contains("stored-bot-token"));
    assert!(!discord_flag(&tree, "discord-enabled", "checked"));
    for key in [
        "discord-execution-remote",
        "discord-chat-followup",
        "discord-voice-puppet",
        "discord-call-off",
    ] {
        assert!(discord_flag(&tree, key, "checked"));
    }
    let mut radios = Vec::new();
    choices(&tree, &mut radios);
    assert_eq!(
        radios,
        [
            ("discord-execution-local", "local"),
            ("discord-execution-remote", "remote"),
            ("discord-chat-followup", "followup"),
            ("discord-chat-steer", "steer"),
            ("discord-chat-collect", "collect"),
            ("discord-voice-puppet", "puppet"),
            ("discord-voice-voicenote", "voicenote"),
            ("discord-voice-none", "none"),
            ("discord-call-classic", "classic"),
            ("discord-call-off", "off"),
        ]
    );
}

#[test]
fn discord_retired_call_mode_is_preserved_until_an_explicit_choice() {
    let legacy = json!({"voiceCall":"gemini", "extra":{"keep":true}});
    let (_root, db, mut rt) = seeded_discord(&legacy);
    open_discord(&mut rt);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "discord-call-invalid").is_some());
    assert!(node(&tree, "discord-call-gemini").is_none());
    for key in ["discord-call-off", "discord-call-classic"] {
        assert!(!discord_flag(&tree, key, "checked"));
    }
    assert!(discord_flag(&tree, "discord-save", "disabled"));
    assert_eq!(discord_row(&db), legacy);
    rt.click("discord-call-off");
    assert_eq!(discord_row(&db), legacy);
    save_discord(&mut rt);
    let saved = discord_row(&db);
    assert_eq!(saved["voiceCall"], "off");
    assert_eq!(saved["extra"], legacy["extra"]);
}

#[test]
fn discord_blank_keeps_the_local_token_then_replacement_clears_the_private_editor() {
    let initial = json!({"enabled": false, "executionMode": "local", "token": "stored-bot-token"});
    let (_root, db, mut rt) = seeded_discord(&initial);
    open_discord(&mut rt);
    save_discord(&mut rt);
    assert_eq!(discord_row(&db), initial);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Bot token configured.")
    );
    type_into(&mut rt, "discord-token", "new-bot-token-123");
    assert!(rt.find("discord-saved").is_none());
    assert!(discord_flag(
        &rt.accessibility_json(),
        "discord-clear-token",
        "disabled"
    ));
    save_discord(&mut rt);
    assert!(discord_row(&db)["token"] == "new-bot-token-123");
    let tree = rt.accessibility_json();
    assert!(!tree.to_string().contains("new-bot-token-123"));
    assert!(tree.to_string().contains("Bot token configured."));
    assert!(node(&tree, "discord-token").is_some());
    assert_eq!(value(&rt, "discord-token"), "");
    rt.click("discord-execution-remote");
    rt.click("discord-call-classic");
    save_discord(&mut rt);
    let saved = run(rt.state.runtime_handle().unwrap().discord_settings()).unwrap();
    assert_eq!(saved.execution_mode, "remote");
    assert_eq!(saved.voice_call, "classic");
    assert_eq!(saved.chat_mode, "followup");
    assert_eq!(saved.voice_mode, "puppet");
}

#[test]
fn discord_edits_preserve_extensions_without_replaying_a_projected_credential() {
    let original = json!({
        "enabled": true, "ownerUsername": "alice", "token": "MT-READ-ECHO-LEAK",
        "customOptions": {
            "announceChannel": {"mention": true, "targets": ["general", "bots"], "threshold": 3},
            "legacyFlag": "keep-me"
        }
    });
    let (_root, db, mut rt) = seeded_discord(&original);
    open_discord(&mut rt);
    let handle = rt.state.runtime_handle().unwrap();
    let view = run(handle.discord_settings()).unwrap();
    assert!(view.has_token && view.enabled);
    assert_eq!(view.owner_username, "alice");
    let projection = serde_json::to_value(&view).unwrap();
    assert!(projection.get("token").is_none());
    assert!(!projection.to_string().contains("MT-READ-ECHO-LEAK"));
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("MT-READ-ECHO-LEAK")
    );
    save_discord(&mut rt);
    assert_eq!(discord_row(&db), original);
    rt.click("discord-enabled");
    type_into(&mut rt, "discord-owner-name", "bob");
    assert_eq!(discord_row(&db), original);
    run(handle.save_discord(DiscordEdit {
        settings: view,
        token: SecretUpdate::Set("MT-REPLACEMENT".into()),
    }))
    .unwrap();
    reload(&mut rt);
    save_discord(&mut rt);
    let saved = discord_row(&db);
    assert_eq!(saved["enabled"], false);
    assert_eq!(saved["ownerUsername"], "bob");
    assert_eq!(saved["customOptions"], original["customOptions"]);
    assert!(saved["token"] == "MT-REPLACEMENT");
    assert!(!saved.to_string().contains("MT-READ-ECHO-LEAK"));
    assert!(saved.get("hasToken").is_none());
}

#[test]
fn discord_replacements_preserve_significant_spaces_and_blank_input_keeps_the_whole_row() {
    let mut expected = json!({
        "enabled": true, "ownerUsername": "alice", "ownerUserId": "12345",
        "executionMode": "local", "chatMode": "followup", "voiceMode": "puppet",
        "voiceCall": "off", "token": "fixture-original"
    });
    let (_root, db, mut rt) = seeded_discord(&expected);
    open_discord(&mut rt);
    type_into(&mut rt, "discord-token", "abc123");
    save_discord(&mut rt);
    expected["token"] = json!("abc123");
    assert!(discord_row(&db) == expected);
    assert!(!rt.accessibility_json().to_string().contains("abc123"));
    for blank in ["", " ", "   ", "\t", "\n", " \t\n ", "********"] {
        type_into(&mut rt, "discord-token", blank);
        save_discord(&mut rt);
        assert!(
            discord_row(&db) == expected,
            "blank or masked input changed the row"
        );
    }
    replace_discord_row(&db, &json!({}));
    reload(&mut rt);
    type_into(&mut rt, "discord-token", "  tok  ");
    save_discord(&mut rt);
    assert!(discord_row(&db) == json!({"token": "  tok  "}));
}

#[test]
fn discord_external_changes_rebase_clean_fields_without_losing_a_token_draft() {
    let (_root, db, mut rt) = seeded_discord(&json!({"token": "fixture-old"}));
    open_discord(&mut rt);
    let handle = rt.state.runtime_handle().unwrap();
    let tree = rt.accessibility_json();
    assert!(discord_flag(&tree, "discord-execution-local", "checked"));
    assert!(discord_flag(&tree, "discord-chat-followup", "checked"));
    let mut edit = DiscordEdit::default();
    edit.settings.execution_mode = "remote".into();
    edit.settings.chat_mode = "collect".into();
    edit.token = SecretUpdate::Clear;
    run(handle.save_discord(edit)).unwrap();
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("No bot token configured.")
    });
    let tree = rt.accessibility_json();
    assert!(discord_flag(&tree, "discord-execution-remote", "checked"));
    assert!(discord_flag(&tree, "discord-chat-collect", "checked"));
    let clean = discord_row(&db);
    assert!(clean["token"] == "" && clean.get("hasToken").is_none());
    assert_eq!(clean["executionMode"], "remote");
    assert_eq!(clean["chatMode"], "collect");
    save_discord(&mut rt);
    assert_eq!(discord_row(&db), clean);

    type_into(&mut rt, "discord-token", "MT-LOCAL-DRAFT");
    let mut next = DiscordEdit::default();
    next.settings.owner_username = "external owner".into();
    next.settings.enabled = true;
    next.settings.last_registered_version = 41;
    next.settings.voice_mode = "voicenote".into();
    run(handle.save_discord(next)).unwrap();
    until(&mut rt, |rt| {
        value(rt, "discord-owner-name") == "external owner"
    });
    let tree = rt.accessibility_json();
    assert!(discord_flag(&tree, "discord-enabled", "checked"));
    assert!(discord_flag(&tree, "discord-voice-voicenote", "checked"));
    assert!(!tree.to_string().contains("MT-LOCAL-DRAFT"));
    save_discord(&mut rt);
    let saved = discord_row(&db);
    assert!(saved["token"] == "MT-LOCAL-DRAFT");
    assert_eq!(saved["ownerUsername"], "external owner");
    assert_eq!(saved["lastRegisteredVersion"], 41);
    assert_eq!(saved["chatMode"], "followup");
    assert_eq!(saved["enabled"], true);
}

#[test]
fn discord_forget_does_not_follow_a_token_that_was_rotated_elsewhere() {
    let (_root, db, mut rt) = seeded_discord(&json!({"token": "fixture-first"}));
    open_discord(&mut rt);
    rt.click("discord-clear-token");
    assert!(discord_flag(
        &rt.accessibility_json(),
        "discord-clear-token",
        "checked"
    ));
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.save_discord(DiscordEdit {
        token: SecretUpdate::Set("fixture-replacement".into()),
        ..Default::default()
    }))
    .unwrap();
    until(&mut rt, |rt| rt.find("discord-token-choice").is_some());
    let tree = rt.accessibility_json();
    assert!(!discord_flag(&tree, "discord-clear-token", "checked"));
    assert!(discord_flag(&tree, "discord-save", "disabled"));
    rt.click("discord-keep-token");
    save_discord(&mut rt);
    assert!(discord_row(&db)["token"] == "fixture-replacement");
    rt.click("discord-clear-token");
    save_discord(&mut rt);
    assert!(discord_row(&db)["token"] == "");
}

#[test]
fn discord_a_stale_save_requires_review_and_discard_returns_to_the_new_snapshot() {
    let (_root, db, mut rt) = seeded_discord(&json!({"ownerUsername": "alice"}));
    open_discord(&mut rt);
    type_into(&mut rt, "discord-owner-name", "bob");
    rt.click("discord-vision");
    rt.click("discord-dms");
    type_into(&mut rt, "discord-token", "fixture-not-applied");
    let imported = json!({
        "ownerUsername": "fresh owner", "executionMode": "remote", "token": "fixture-imported"
    });
    replace_discord_row(&db, &imported);
    rt.click("discord-save");
    until(&mut rt, |rt| {
        rt.find("discord-save-error").is_some() && rt.find("integrations-loading").is_none()
    });
    let tree = rt.accessibility_json();
    assert!(
        tree.to_string()
            .contains("Discord preferences changed elsewhere")
    );
    assert_eq!(value(&rt, "discord-owner-name"), "bob");
    assert!(discord_flag(&tree, "discord-execution-remote", "checked"));
    assert!(!discord_flag(&tree, "discord-vision", "checked"));
    assert!(discord_flag(&tree, "discord-dms", "checked"));
    assert!(node(&tree, "discord-token-choice").is_some());
    assert!(discord_row(&db) == imported);
    rt.click("discord-discard");
    let tree = rt.accessibility_json();
    assert_eq!(value(&rt, "discord-owner-name"), "fresh owner");
    assert!(discord_flag(&tree, "discord-vision", "checked"));
    assert!(!discord_flag(&tree, "discord-dms", "checked"));
    assert!(node(&tree, "discord-save-error").is_none() && node(&tree, "discord-dirty").is_none());
    assert!(!discord_flag(&tree, "integrations-mcp", "disabled"));
    assert!(!discord_flag(&tree, "discord-save", "disabled"));
    assert!(discord_row(&db) == imported);
}

fn assert_local_discord_notice(tree: &Value) {
    let notice = node(tree, "discord-unavailable").unwrap().to_string();
    assert!(notice.contains("messaging and voice are not available"));
    assert!(notice.contains("stored locally; saving does not sign in or connect"));
    assert!(node(tree, "discord-start").is_none() && node(tree, "discord-stop").is_none());
}

#[test]
fn discord_unavailable_start_refreshes_stopped_status_and_stop_revokes_consent() {
    let (_root, _, mut rt) = seeded_discord(&json!({"enabled": true, "token": "fixture-token"}));
    open_discord(&mut rt);
    let handle = rt.state.runtime_handle().unwrap();
    let status = run(handle.discord_status()).unwrap();
    assert!(status.has_token && !status.available && !status.running);
    let consent = handle
        .confirm_integration_start(IntegrationKind::Discord, "discord")
        .unwrap();
    assert!(matches!(
        run(handle.discord_start(consent)),
        Err(IntegrationError::Unavailable)
    ));
    reload(&mut rt);
    let tree = rt.accessibility_json();
    assert_local_discord_notice(&tree);
    assert!(!tree.to_string().contains("Discord flag on"));
    assert!(!run(handle.discord_status()).unwrap().running);
    let pending = handle
        .confirm_integration_start(IntegrationKind::Discord, "discord")
        .unwrap();
    run(handle.discord_stop()).unwrap();
    assert!(matches!(
        run(handle.discord_start(pending)),
        Err(IntegrationError::ConsentExpired)
    ));
    assert!(!run(handle.discord_status()).unwrap().running);
    assert!(run(handle.discord_settings()).unwrap().enabled);
}

fn watch_discord_writes(db: &Connection) {
    db.execute_batch(
        "CREATE TABLE discord_writes (owner TEXT);
         CREATE TRIGGER count_discord AFTER UPDATE ON settings WHEN NEW.key='settings/discord'
         BEGIN INSERT INTO discord_writes VALUES(json_extract(NEW.value,'$.ownerUsername')); END;",
    )
    .unwrap();
}

fn reject_discord_writes(db: &Connection) {
    db.execute_batch(
        "CREATE TRIGGER refuse_discord BEFORE UPDATE ON settings WHEN NEW.key='settings/discord'
         BEGIN SELECT RAISE(ABORT, 'private write diagnostic: token=MT-SECRET-IN-ERROR'); END;
         BEGIN IMMEDIATE;",
    )
    .unwrap();
}

fn assert_discord_locked(rt: &Runtime<State>, pending: bool) {
    let tree = rt.accessibility_json();
    for key in ["discord-save", "discord-token", "discord-execution-remote"] {
        assert_eq!(discord_flag(&tree, key, "disabled"), pending, "{key}");
    }
    assert_eq!(node(&tree, "discord-saving").is_some(), pending);
    if pending {
        assert!(node(&tree, "discord-saved").is_none());
    }
}

#[test]
fn discord_pending_save_locks_edits_and_double_activation_commits_only_once() {
    let (_root, db, mut rt) = seeded_discord(&json!({"ownerUsername":"alice"}));
    open_discord(&mut rt);
    type_into(&mut rt, "discord-owner-name", "bob");
    watch_discord_writes(&db);
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    rt.click("discord-save");
    assert_discord_locked(&rt, true);
    rt.click("discord-save");
    rt.click("discord-execution-remote");
    assert_discord_locked(&rt, true);
    assert_eq!(discord_row(&db)["ownerUsername"], "alice");
    db.execute_batch("COMMIT").unwrap();
    until(&mut rt, |rt| rt.find("discord-saved").is_some());
    assert_discord_locked(&rt, false);
    let owners: String = db
        .query_row(
            "SELECT group_concat(owner) FROM discord_writes",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(owners, "bob");
    let saved = run(rt.state.runtime_handle().unwrap().discord_settings()).unwrap();
    assert_eq!(saved.owner_username, "bob");
    assert_eq!(saved.execution_mode, "local");
}

#[test]
fn discord_denied_save_unlocks_the_draft_without_leaking_storage_errors() {
    let initial = json!({"ownerUsername":"alice", "token":"fixture-original"});
    let (_root, db, mut rt) = seeded_discord(&initial);
    open_discord(&mut rt);
    type_into(&mut rt, "discord-owner-name", "bob");
    reject_discord_writes(&db);
    rt.click("discord-save");
    assert_discord_locked(&rt, true);
    db.execute_batch("COMMIT").unwrap();
    until(&mut rt, |rt| rt.find("discord-save-error").is_some());
    assert_discord_locked(&rt, false);
    let tree = rt.accessibility_json();
    assert!(
        tree.to_string()
            .contains("Couldn’t save Discord preferences")
    );
    assert!(!tree.to_string().contains("private write diagnostic"));
    assert!(node(&tree, "discord-saved").is_none());
    assert_eq!(value(&rt, "discord-owner-name"), "bob");
    assert_eq!(discord_row(&db), initial);
    assert!(discord_flag(&tree, "integrations-mcp", "disabled"));
    assert!(discord_flag(&tree, "integrations-acp", "disabled"));
    type_into(&mut rt, "discord-owner-name", "carol");
    db.execute_batch("DROP TRIGGER refuse_discord").unwrap();
    save_discord(&mut rt);
    assert!(rt.find("discord-save-error").is_none());
    assert_eq!(discord_row(&db)["ownerUsername"], "carol");
    assert!(discord_row(&db)["token"] == "fixture-original");
}

#[test]
fn discord_rejected_private_save_survives_back_and_quit_and_requires_a_new_token_choice() {
    let initial = json!({"ownerUsername":"alice", "token":"fixture-original"});
    let (_root, db, mut rt) = seeded_discord(&initial);
    open_discord(&mut rt);
    type_into(&mut rt, "discord-owner-name", "bob");
    type_into(&mut rt, "discord-token", "MT-SECRET-IN-ERROR");
    reject_discord_writes(&db);
    rt.click("discord-save");
    assert_discord_locked(&rt, true);
    rt.click("back");
    assert_ne!(rt.state.screen, Screen::Integrations);
    rt.request_quit(rune::QuitReason::User);
    rt.frame(0.);
    assert!(rt.state.runtime_handle().is_some());
    db.execute_batch("COMMIT").unwrap();
    until(&mut rt, |rt| {
        rt.state.screen == Screen::Integrations && rt.find("discord-save-error").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(discord_flag(&tree, "integrations-discord", "selected"));
    assert!(
        tree.to_string()
            .contains("Couldn’t save Discord preferences")
    );
    assert!(!tree.to_string().contains("MT-SECRET-IN-ERROR"));
    assert!(!tree.to_string().contains("private write diagnostic"));
    assert!(node(&tree, "discord-token-choice").is_some());
    assert!(node(&tree, "discord-saved").is_none());
    assert_eq!(value(&rt, "discord-owner-name"), "bob");
    assert_eq!(value(&rt, "discord-token"), "");
    assert!(!discord_flag(&tree, "discord-token", "disabled"));
    assert!(discord_flag(&tree, "discord-save", "disabled"));
    assert_eq!(discord_row(&db), initial);
    db.execute_batch("DROP TRIGGER refuse_discord").unwrap();
    type_into(&mut rt, "discord-token", "  ");
    assert!(discord_flag(
        &rt.accessibility_json(),
        "discord-save",
        "disabled"
    ));
    type_into(&mut rt, "discord-token", "fixture-retry");
    save_discord(&mut rt);
    assert!(rt.find("discord-save-error").is_none());
    let saved = discord_row(&db);
    assert!(saved["token"] == "fixture-retry");
    assert_eq!(saved["ownerUsername"], "bob");
}

#[test]
fn discord_unreadable_rows_and_invalid_saved_choices_require_explicit_repair() {
    let malformed = json!({"ownerUsername":false, "token":"fixture-private"});
    let (_root, db, mut rt) = seeded_discord(&malformed);
    rt.click("integrations-discord");
    until(&mut rt, |rt| rt.find("discord-read-error").is_some());
    assert!(rt.find("discord-save").is_none());
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("fixture-private")
    );
    assert_eq!(discord_row(&db), malformed);
    let choices = json!({
        "executionMode":"future-private-mode", "chatMode":"", "voiceMode":"unknown",
        "voiceCall":"OFF", "token":"fixture-private", "extra":{"custom":1}
    });
    replace_discord_row(&db, &choices);
    rt.click("discord-retry");
    until(&mut rt, |rt| rt.find("discord-execution-invalid").is_some());
    assert!(rt.find("discord-read-error").is_none());
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("future-private-mode")
    );
    for (key, choice) in [
        ("execution", "local"),
        ("chat", "steer"),
        ("voice", "none"),
        ("call", "classic"),
    ] {
        assert!(rt.find(&format!("discord-{key}-invalid")).is_some());
        assert!(discord_flag(
            &rt.accessibility_json(),
            "discord-save",
            "disabled"
        ));
        rt.click(&format!("discord-{key}-{choice}"));
    }
    assert_eq!(discord_row(&db), choices);
    save_discord(&mut rt);
    let saved = discord_row(&db);
    assert_eq!(saved["executionMode"], "local");
    assert_eq!(saved["chatMode"], "steer");
    assert_eq!(saved["voiceMode"], "none");
    assert_eq!(saved["voiceCall"], "classic");
    assert_eq!(saved["extra"], choices["extra"]);
    assert!(saved["token"] == "fixture-private");
}

#[test]
fn discord_does_not_show_a_success_receipt_on_a_superseding_saved_value() {
    let (_root, db, mut rt) = seeded_discord(&json!({"ownerUsername":"alice"}));
    open_discord(&mut rt);
    type_into(&mut rt, "discord-owner-name", "bob");
    db.execute_batch(
        "CREATE TRIGGER replace_discord AFTER UPDATE ON settings
         WHEN NEW.key='settings/discord' AND json_extract(NEW.value,'$.ownerUsername')='bob'
         BEGIN UPDATE settings SET value=json_set(NEW.value,'$.ownerUsername','carol')
         WHERE key=NEW.key; END;",
    )
    .unwrap();
    rt.click("discord-save");
    until(&mut rt, |rt| value(rt, "discord-owner-name") == "carol");
    assert_eq!(discord_row(&db)["ownerUsername"], "carol");
    assert!(rt.find("discord-saved").is_none() && rt.find("discord-save-error").is_none());
    assert!(!discord_flag(
        &rt.accessibility_json(),
        "discord-save",
        "disabled"
    ));
}

#[test]
fn discord_retry_after_a_committed_clear_reads_only_and_cannot_erase_a_later_token() {
    let (_root, db, mut rt) = seeded_discord(&json!({"token":"fixture-first"}));
    open_discord(&mut rt);
    db.execute_batch(
        "CREATE TRIGGER unreadable_discord AFTER UPDATE ON settings
         WHEN NEW.key='settings/discord' AND json_type(NEW.value)='object'
         BEGIN UPDATE settings SET value='[]' WHERE key=NEW.key; END;",
    )
    .unwrap();
    rt.click("discord-clear-token");
    rt.click("discord-save");
    until(&mut rt, |rt| rt.find("discord-read-error").is_some());
    let tree = rt.accessibility_json();
    assert!(tree.to_string().contains("Your changes were written"));
    assert!(node(&tree, "discord-save-error").is_none());
    assert!(node(&tree, "discord-saved").is_none());
    assert!(node(&tree, "discord-save").is_none());
    db.execute_batch("DROP TRIGGER unreadable_discord").unwrap();
    let repaired = json!({"token":"fixture-replacement", "ownerUsername":"new owner"});
    replace_discord_row(&db, &repaired);
    rt.click("discord-retry");
    until(&mut rt, |rt| value(rt, "discord-owner-name") == "new owner");
    let tree = rt.accessibility_json();
    assert!(!discord_flag(&tree, "discord-clear-token", "checked"));
    assert!(tree.to_string().contains("Bot token configured."));
    assert!(node(&tree, "discord-saved").is_none());
    assert_eq!(discord_row(&db), repaired);
}

#[test]
fn discord_refreshes_local_changes_without_discarding_an_unsaved_edit() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("integrations-discord");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-owner-name").is_some()
    });
    let mut edit = DiscordEdit::default();
    edit.settings.owner_username = "new owner".into();
    run(handle.save_discord(edit)).unwrap();
    until(&mut rt, |rt| value(rt, "discord-owner-name") == "new owner");
    type_into(&mut rt, "discord-owner-name", "my unsaved edit");
    let mut edit = DiscordEdit::default();
    edit.settings.owner_username = "external change".into();
    edit.token = SecretUpdate::Set("private-discord-replacement".into());
    run(handle.save_discord(edit)).unwrap();
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Bot token configured.")
    });
    assert_eq!(value(&rt, "discord-owner-name"), "my unsaved edit");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private-discord-replacement")
    );
    rt.click("discord-execution-remote");
    rt.click("discord-call-classic");
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saved").is_some()
    });
    let saved = run(handle.discord_settings()).unwrap();
    assert_eq!(saved.owner_username, "my unsaved edit");
    assert_eq!(saved.execution_mode, "remote");
    assert_eq!(saved.voice_call, "classic");
    assert!(saved.has_token);
    assert!(!run(handle.discord_status()).unwrap().running);
}

#[test]
fn discord_credentials_are_write_only_blank_keeps_them_and_unavailable_is_not_connected() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("integrations-discord");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-token").is_some()
    });
    type_into(&mut rt, "discord-token", "********");
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saved").is_some()
    });
    assert!(!run(handle.discord_settings()).unwrap().has_token);
    rt.click("discord-enabled");
    type_into(&mut rt, "discord-owner-name", "alice");
    type_into(&mut rt, "discord-owner-id", "123456");
    type_into(&mut rt, "discord-token", "MT-private-discord-canary");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("MT-private-discord-canary")
    );
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saved").is_some()
    });
    let saved = run(handle.discord_settings()).unwrap();
    assert_eq!(saved.owner_username, "alice");
    assert_eq!(saved.owner_user_id, "123456");
    assert!(saved.enabled && saved.has_token);
    let status = run(handle.discord_status()).unwrap();
    assert!(status.has_token && !status.available && !status.running);
    let tree = rt.accessibility_json();
    assert!(discord_flag(&tree, "discord-enabled", "checked"));
    assert_local_discord_notice(&tree);
    let visible = tree.to_string();
    assert!(visible.contains("Bot token configured."));
    assert!(!visible.contains("MT-private-discord-canary"));
    assert_eq!(value(&rt, "discord-token"), "");
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saving").is_none()
    });
    let unchanged = run(handle.discord_settings()).unwrap();
    assert!(unchanged.has_token);
    assert_eq!(unchanged.owner_username, "alice");
    assert_eq!(unchanged.owner_user_id, "123456");
    assert_eq!(unchanged.execution_mode, saved.execution_mode);
    assert!(unchanged.enabled);
    type_into(&mut rt, "discord-token", "********");
    rt.click("discord-enabled");
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saved").is_some()
    });
    let masked = run(handle.discord_settings()).unwrap();
    assert!(!masked.enabled && masked.has_token);
    assert_eq!(masked.owner_username, "alice");
    assert_eq!(masked.execution_mode, "local");
    rt.click("discord-clear-token");
    assert!(run(handle.discord_status()).unwrap().has_token);
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saved").is_some()
    });
    let status = run(handle.discord_status()).unwrap();
    assert!(!status.has_token);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("No bot token configured.")
    );
    assert!(!status.available);
    assert!(!status.running);
    assert!(node(&rt.accessibility_json(), "discord-unavailable").is_some());
    assert!(node(&rt.accessibility_json(), "discord-start").is_none());
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("MT-private-discord-canary")
    );
}
