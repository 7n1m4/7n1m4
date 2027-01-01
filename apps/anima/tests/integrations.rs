// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{DiscordSettings, SettingsSection};
#[cfg(target_os = "linux")]
use anima_runtime::integrations::SessionConfigValue;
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

/// Wait for a child-owned lock file to be released.
///
/// A stop publishes UI state before the child process finishes exiting, so an
/// immediate `try_lock` can still see its OS lock.
fn released(path: &std::path::Path) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        match lock.try_lock() {
            Ok(()) => return,
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::yield_now();
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                panic!("child retained its owned lock at {path:?}")
            }
            Err(error) => panic!("could not observe {path:?} release: {error:?}"),
        }
    }
}

/// Drop the probe and reopen the profile, retrying until its owner releases it.
///
/// The UI drops its profile guard on a worker thread, so observing the lock
/// free does not prove `Profile::open` succeeds: its own open can still race
/// the release and report `InUse`.
fn reopen_profile(paths: &ProfilePaths, ownership: std::fs::File) -> Profile {
    drop(ownership);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match Profile::open(paths.clone()) {
            Ok(profile) => return profile,
            Err(anima_runtime::OpenError::InUse) if Instant::now() < deadline => {
                std::thread::yield_now();
            }
            Err(error) => panic!("profile did not reopen after shutdown: {error:?}"),
        }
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
    rpc: std::sync::Arc<std::sync::Mutex<Vec<Json>>>,
    respond: std::sync::mpsc::Sender<(u16, String)>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl RegistryHttp {
    fn new() -> Self {
        Self::start(false, None)
    }

    fn mcp() -> Self {
        Self::start(true, None)
    }

    fn invocation(tools: Json) -> Self {
        Self::start(true, Some(tools))
    }

    fn start(mcp: bool, tools: Option<Json>) -> Self {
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
        let rpc = Arc::new(Mutex::new(Vec::new()));
        let recorded_rpc = Arc::clone(&rpc);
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
                    recorded_rpc.lock().unwrap().push(call.clone());
                    let mut response = match call["method"].as_str().unwrap() {
                        "initialize" => {
                            json!({"result":{"protocolVersion":"2024-11-05","capabilities":{},"serverInfo":{"name":"loopback-tools","version":"1"}}})
                        }
                        "notifications/initialized" => {
                            let _ = socket.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                            continue;
                        }
                        "tools/list" => {
                            json!({"result":{"tools":tools.as_ref().cloned().unwrap_or_else(|| json!([]))}})
                        }
                        "tools/call" if tools.is_some() => {
                            let (status, body) =
                                responses.recv_timeout(Duration::from_secs(3)).unwrap();
                            if done.load(Ordering::Acquire) {
                                break;
                            }
                            assert_eq!(status, 200);
                            serde_json::from_str::<Json>(&body).unwrap()
                        }
                        other => panic!("unexpected MCP request: {other}"),
                    };
                    response["jsonrpc"] = json!("2.0");
                    response["id"] = call["id"].clone();
                    let body = response.to_string();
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
            rpc,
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

    fn tool_calls(&self) -> Vec<Json> {
        self.rpc
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request["method"] == "tools/call")
            .cloned()
            .collect()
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
    const SAFE_ERROR: &str = "The registry could not be read. Retry when you are ready.";
    const PRIVATE_BODY: &str = "tc82-private-response-canary-73186";

    fn readable(rt: &mut Runtime<State>, key: &str, expected: &str) {
        manual_feedback_geometry(rt, expected, SIZE);
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, key)
                .unwrap()
                .to_string()
                .contains(&json!(expected).to_string())
        );
        let elements = rt.elements();
        let line = elements
            .iter()
            .find(|element| {
                !element.exiting && !element.flying && element.key.as_deref() == Some(key)
            })
            .unwrap();
        assert_eq!(line.text.as_deref(), Some(expected));
        assert!((line.scale - 1.0).abs() < 0.001 && !line.text_cut && !line.truncate);
        let [width, height] = line.text_size.unwrap();
        let x = line.rect[0] + line.inset[0];
        let y = line.rect[1] + line.inset[1];
        assert!(width > 0.0 && height > 0.0);
        assert!(x >= line.visible[0].max(0.0) - 0.5);
        assert!(y >= line.visible[1].max(0.0) - 0.5);
        assert!(x + width <= (line.visible[0] + line.visible[2]).min(SIZE.0) + 0.5);
        assert!(y + height <= (line.visible[1] + line.visible[3]).min(SIZE.1) + 0.5);
    }

    fn card_key(key: &str) -> bool {
        key.strip_prefix("mcp-registry-entry-")
            .is_some_and(|index| {
                !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())
            })
    }

    fn card_count(tree: &Value) -> usize {
        usize::from(
            tree.get("key")
                .and_then(Value::as_str)
                .is_some_and(card_key),
        ) + tree
            .get("children")
            .and_then(Value::as_array)
            .map_or(0, |children| children.iter().map(card_count).sum::<usize>())
    }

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

    // Preserve the populated first result above, then prove a failed new read
    // can recover to a different, nonempty result only after explicit Retry.
    manual_action(&mut rt, "mcp-registry-search");
    until(&mut rt, |_| server.count() == 2);
    server.reply(503, &format!("registry offline; {PRIVATE_BODY}"));
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-registry-error").is_some()
    });
    readable(&mut rt, "mcp-registry-error", SAFE_ERROR);
    let tree = rt.accessibility_json();
    let accessible = tree.to_string();
    let elements = rt.elements();
    assert_eq!(card_count(&tree), 0);
    assert!(!elements.iter().any(|element| {
        !element.exiting && !element.flying && element.key.as_deref().is_some_and(card_key)
    }));
    for absent in [
        "mcp-registry-results",
        "mcp-registry-pending",
        "mcp-registry-empty",
        "mcp-registry-not-requested",
        "integration-confirmation",
    ] {
        assert!(node(&tree, absent).is_none());
        assert!(!elements.iter().any(|element| {
            !element.exiting && !element.flying && element.key.as_deref() == Some(absent)
        }));
    }
    for forbidden in [
        PRIVATE_BODY,
        "registry-private-command-canary",
        "io.example/real-listing",
        "Canonical registry description",
        "https://example.invalid/plain-text-only",
        "io.example/optional-fields-absent",
    ] {
        assert!(!accessible.contains(forbidden));
        assert!(
            !elements
                .iter()
                .filter(|element| !element.exiting && !element.flying)
                .filter_map(|element| element.text.as_deref())
                .any(|text| text.contains(forbidden))
        );
    }
    manual_action_geometry(&mut rt, "mcp-registry-retry", "Retry", SIZE);
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.0);
    assert_eq!(
        server.count(),
        2,
        "failed registry read retried automatically"
    );
    let peers = run(handle.mcp_peers()).unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "registry-saved-peer");
    assert!(!peers[0].enabled);
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert_eq!(peers[0].discovered_tools, None);

    manual_action(&mut rt, "mcp-registry-retry");
    until(&mut rt, |_| server.count() == 3);
    {
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        for recovery_request in &requests[1..] {
            assert_eq!(
                recovery_request.lines().next(),
                Some("GET /v0.1/servers?version=latest&limit=50 HTTP/1.1")
            );
            assert!(!recovery_request.to_lowercase().contains("authorization:"));
        }
    }
    server.reply(200, r#"{"servers":[{"id":"fs","name":"filesystem"}]}"#);
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-registry-entry-0-name").is_some()
    });
    readable(&mut rt, "mcp-registry-entry-0-name", "filesystem");
    let tree = rt.accessibility_json();
    let accessible = tree.to_string();
    let elements = rt.elements();
    assert!(node(&tree, "mcp-registry-results").is_some());
    assert!(node(&tree, "mcp-registry-entry-0").is_some());
    assert_eq!(card_count(&tree), 1);
    assert_eq!(
        elements
            .iter()
            .filter(|element| {
                !element.exiting && !element.flying && element.key.as_deref().is_some_and(card_key)
            })
            .count(),
        1
    );
    for absent in [
        "mcp-registry-entry-1",
        "mcp-registry-entry-0-description",
        "mcp-registry-entry-0-url",
        "mcp-registry-entry-0-version",
        "mcp-registry-error",
        "mcp-registry-pending",
        "mcp-registry-empty",
        "mcp-registry-not-requested",
        "integration-confirmation",
    ] {
        assert!(node(&tree, absent).is_none());
        assert!(!elements.iter().any(|element| {
            !element.exiting && !element.flying && element.key.as_deref() == Some(absent)
        }));
    }
    for forbidden in [
        SAFE_ERROR,
        PRIVATE_BODY,
        "registry-private-command-canary",
        "io.example/real-listing",
        "Canonical registry description",
        "https://example.invalid/plain-text-only",
        "io.example/optional-fields-absent",
    ] {
        assert!(!accessible.contains(forbidden));
        assert!(
            !elements
                .iter()
                .filter(|element| !element.exiting && !element.flying)
                .filter_map(|element| element.text.as_deref())
                .any(|text| text.contains(forbidden))
        );
    }
    manual_action_geometry(&mut rt, "mcp-registry-search", "Search", SIZE);
    let peers = run(handle.mcp_peers()).unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "registry-saved-peer");
    assert!(!peers[0].enabled);
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert_eq!(peers[0].discovered_tools, None);
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
    assert!(run(handle.acp_permissions()).unwrap().is_empty());
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.0);
    assert_eq!(
        server.count(),
        3,
        "registry recovery issued an unsolicited request"
    );
    let records = server.requests.lock().unwrap().clone();
    assert_eq!(records.len(), 3);

    let paths = ProfilePaths::preview(root.path()).unwrap();
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert!(matches!(
        ownership.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(handle);
    rt.request_quit(rune::QuitReason::User);
    until(&mut rt, |rt| {
        assert!(
            rt.find("retry-close").is_none(),
            "registry-recovery profile shutdown failed"
        );
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(error) => panic!("registry-recovery profile release failed: {error:?}"),
        }
    });
    assert_eq!(server.count(), 3);
    assert_eq!(&*server.requests.lock().unwrap(), &records);
    let reopened = reopen_profile(&paths, ownership);
    drop(rt);
    let reopened_handle = reopened.handle();
    let peers = run(reopened_handle.mcp_peers());
    let sessions = run(reopened_handle.acp_sessions());
    let permissions = run(reopened_handle.acp_permissions());
    drop(reopened_handle);
    let shutdown = run(reopened.shutdown());
    shutdown.unwrap();
    let peers = peers.unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "registry-saved-peer");
    assert!(!peers[0].enabled);
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert_eq!(peers[0].discovered_tools, None);
    assert!(sessions.unwrap().is_empty());
    assert!(permissions.unwrap().is_empty());
    assert_eq!(server.count(), 3);
    assert_eq!(&*server.requests.lock().unwrap(), &records);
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
    const EMPTY: &str = "The registry returned no listings.";

    let server = RegistryHttp::new();
    let (root, mut rt) = registry_app(&server);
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
    {
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[1].lines().next(),
            Some("GET /v0.1/servers?version=latest&limit=50 HTTP/1.1")
        );
    }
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
    manual_feedback_geometry(&mut rt, EMPTY, SIZE);
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "mcp-registry-empty")
            .unwrap()
            .to_string()
            .contains(&json!(EMPTY).to_string())
    );
    let elements = rt.elements();
    let empty = elements
        .iter()
        .find(|element| {
            !element.exiting
                && !element.flying
                && element.key.as_deref() == Some("mcp-registry-empty")
        })
        .unwrap();
    assert_eq!(empty.text.as_deref(), Some(EMPTY));
    assert!((empty.scale - 1.0).abs() < 0.001 && !empty.text_cut && !empty.truncate);
    let [width, height] = empty.text_size.unwrap();
    let x = empty.rect[0] + empty.inset[0];
    let y = empty.rect[1] + empty.inset[1];
    assert!(width > 0.0 && height > 0.0);
    assert!(x >= empty.visible[0].max(0.0) - 0.5);
    assert!(y >= empty.visible[1].max(0.0) - 0.5);
    assert!(x + width <= (empty.visible[0] + empty.visible[2]).min(SIZE.0) + 0.5);
    assert!(y + height <= (empty.visible[1] + empty.visible[3]).min(SIZE.1) + 0.5);
    for absent in [
        "mcp-registry-results",
        "mcp-registry-pending",
        "mcp-registry-error",
        "mcp-registry-not-requested",
    ] {
        assert!(node(&tree, absent).is_none());
        assert!(!elements.iter().any(|element| {
            !element.exiting && !element.flying && element.key.as_deref() == Some(absent)
        }));
    }
    assert!(!tree.to_string().contains("mcp-registry-entry-"));
    assert!(!elements.iter().any(|element| {
        !element.exiting
            && !element.flying
            && element
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("mcp-registry-entry-"))
    }));
    manual_action_geometry(&mut rt, "mcp-registry-search", "Search", SIZE);
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.0);
    assert_eq!(
        server.count(),
        2,
        "empty success issued an unsolicited request"
    );
    let records = server.requests.lock().unwrap().clone();
    assert_eq!(records.len(), 2);

    let paths = ProfilePaths::preview(root.path()).unwrap();
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert!(matches!(
        ownership.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    // Do not retain a runtime owner across Quit. The original UI stays alive
    // until its profile lock, not merely its visible handle, is released.
    rt.request_quit(rune::QuitReason::User);
    until(&mut rt, |rt| {
        assert!(
            rt.find("retry-close").is_none(),
            "empty-registry profile shutdown failed"
        );
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(error) => panic!("empty-registry profile release failed: {error:?}"),
        }
    });
    assert_eq!(server.count(), 2);
    assert_eq!(&*server.requests.lock().unwrap(), &records);
    let reopened = reopen_profile(&paths, ownership);
    drop(rt);
    let handle = reopened.handle();
    let peers = run(handle.mcp_peers());
    let sessions = run(handle.acp_sessions());
    let permissions = run(handle.acp_permissions());
    drop(handle);
    let shutdown = run(reopened.shutdown());
    shutdown.unwrap();
    assert!(peers.unwrap().is_empty());
    assert!(sessions.unwrap().is_empty());
    assert!(permissions.unwrap().is_empty());
    assert_eq!(server.count(), 2);
    assert_eq!(&*server.requests.lock().unwrap(), &records);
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

const MANUAL_TOKEN: &str = "tc39-private-token-never-display-7842";
const MANUAL_HEADER: &str = "tc39-private-header-never-display-9217";
const MANUAL_ARGUMENT: &str = "tc39-concealed-user-argument-5381";

fn manual_tools() -> Json {
    json!([
        {"name":"write_file", "description":"Write a file after review", "inputSchema":{"type":"object"}},
        {"name":"read_file", "description":"Read a selected file", "inputSchema":{"type":"object"}}
    ])
}

fn manual_action(rt: &mut Runtime<State>, key: &str) {
    until(rt, |rt| {
        rt.elements().iter().any(|element| {
            !element.exiting
                && !element.flying
                && !element.disabled
                && element.key.as_deref() == Some(key)
        })
    });
    rt.update(|_, tx| {
        tx.scroll_into_view(key);
        tx.focus(key, true);
    });
    rt.frame(DT);
    rt.key(Key::Enter.into());
    rt.frame(DT);
}

fn manual_app(server: &RegistryHttp, size: (f32, f32)) -> (tempfile::TempDir, Runtime<State>) {
    let root = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    run(handle.save_mcp(McpEdit {
        name: "filesystem".into(),
        enabled: true,
        transport: McpTransport::Http,
        url: SecretUpdate::Set(format!("http://{}/mcp", server.address)),
        token: SecretUpdate::Set(MANUAL_TOKEN.into()),
        headers: Some([("X-Private".into(), MANUAL_HEADER.into())].into()),
        ..McpEdit::default()
    }))
    .unwrap();
    let mut rt = test_app_with_runtime("integrations", size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| {
        rt.state.runtime_handle().is_some()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    manual_action(&mut rt, "mcp-start-filesystem");
    manual_action(&mut rt, "integration-confirm-accept");
    manual_action(&mut rt, "mcp-tools-filesystem");
    until(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "integration-tools").is_some()
            && !tree.to_string().contains("Reading available tools…")
    });
    assert!(server.tool_calls().is_empty());
    (root, rt)
}

fn manual_finished(rt: &mut Runtime<State>) {
    until(rt, |rt| {
        node(&rt.accessibility_json(), "integration-confirmation").is_none()
            && rt.elements().iter().any(|element| {
                !element.exiting
                    && !element.flying
                    && !element.disabled
                    && element.key.as_deref() == Some("mcp-tool-run")
            })
    });
}

fn manual_private(rt: &Runtime<State>) {
    let tree = rt.accessibility_json().to_string();
    let elements = rt.elements();
    for private in [MANUAL_TOKEN, MANUAL_HEADER, MANUAL_ARGUMENT] {
        assert!(
            !tree.contains(private),
            "private material reached accessibility"
        );
        assert!(
            !elements.iter().any(|element| {
                element
                    .text
                    .as_deref()
                    .is_some_and(|text| text.contains(private))
            }),
            "private material reached rendered text"
        );
    }
}

#[test]
fn mcp_manual_call_requires_confirmation_and_renders_the_selected_tools_actual_result() {
    let server = RegistryHttp::invocation(manual_tools());
    let (_root, mut rt) = manual_app(&server, SIZE);
    manual_action(&mut rt, "mcp-tool-1");
    manual_action(&mut rt, "mcp-tool-0");
    let arguments = json!({"path":"/x", "overwrite":false, "note":MANUAL_ARGUMENT, "tags":["α",2]});
    type_into(&mut rt, "mcp-tool-arguments", &arguments.to_string());
    manual_private(&rt);
    manual_action(&mut rt, "mcp-tool-run");
    let tree = rt.accessibility_json();
    let review = node(&tree, "integration-confirmation").unwrap().to_string();
    assert!(review.contains("Run write_file on filesystem"));
    manual_private(&rt);
    assert!(server.tool_calls().is_empty());
    server.reply(200, &json!({"result":{"content":[{"type":"text","text":"wrote /x; external receipt 39"}],"isError":false}}).to_string());
    manual_action(&mut rt, "integration-confirm-accept");
    manual_finished(&mut rt);
    let calls = server.tool_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"],
        json!({"name":"write_file", "arguments":arguments})
    );
    assert!(rt.elements().iter().any(|element| {
        !element.exiting
            && element.key.as_deref() == Some("mcp-tool-result")
            && element.text.as_deref() == Some("wrote /x; external receipt 39")
    }));
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Tool result"));
    assert!(!tree.contains("The tool reported an error."));
    manual_private(&rt);
}

#[test]
fn mcp_cancelled_tool_review_preserves_discovery_and_never_invokes() {
    let server = RegistryHttp::invocation(manual_tools());
    let (_root, mut rt) = manual_app(&server, SIZE);
    manual_action(&mut rt, "mcp-tool-0");
    let arguments = json!({"path":"/kept-draft", "note":MANUAL_ARGUMENT});
    type_into(&mut rt, "mcp-tool-arguments", &arguments.to_string());
    manual_action(&mut rt, "mcp-tool-run");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
    rt.update(|_, tx| tx.scroll_into_view("integration-confirm-cancel"));
    rt.frame(DT);
    rt.settle_all();
    rt.click("integration-confirm-cancel");
    rt.frame(DT);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "integration-confirmation").is_none());
    for key in [
        "integration-tools",
        "mcp-tool-0",
        "mcp-tool-1",
        "mcp-tool-arguments",
        "mcp-tool-run",
    ] {
        assert!(node(&tree, key).is_some(), "Cancel discarded {key}");
    }
    assert!(tree.to_string().contains("Selected tool: write_file"));
    assert!(server.tool_calls().is_empty());
    manual_private(&rt);
    manual_action(&mut rt, "mcp-tool-run");
    assert!(server.tool_calls().is_empty());
    server.reply(
        200,
        &json!({"result":{"content":[{"type":"text","text":"retained draft committed"}]}})
            .to_string(),
    );
    manual_action(&mut rt, "integration-confirm-accept");
    manual_finished(&mut rt);
    let calls = server.tool_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"],
        json!({"name":"write_file", "arguments":arguments})
    );
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("retained draft committed")
    );
    manual_private(&rt);
}

#[test]
fn mcp_array_arguments_are_rejected_without_invocation_and_can_be_corrected() {
    let server = RegistryHttp::invocation(manual_tools());
    let (_root, mut rt) = manual_app(&server, SIZE);
    manual_action(&mut rt, "mcp-tool-0");
    type_into(&mut rt, "mcp-tool-arguments", "[]");
    manual_action(&mut rt, "mcp-tool-run");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "integration-confirmation").is_none());
    assert!(node(&tree, "mcp-tool-arguments").is_some());
    assert!(
        tree.to_string()
            .contains("Tool arguments must be a JSON object, not an array or a single value.")
    );
    assert!(server.tool_calls().is_empty());
    let corrected = json!({"path":"/corrected", "create":true});
    type_into(&mut rt, "mcp-tool-arguments", &corrected.to_string());
    manual_action(&mut rt, "mcp-tool-run");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
    assert!(server.tool_calls().is_empty());
    server.reply(
        200,
        &json!({"result":{"content":[{"type":"text","text":"corrected request completed"}]}})
            .to_string(),
    );
    manual_action(&mut rt, "integration-confirm-accept");
    manual_finished(&mut rt);
    let calls = server.tool_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"],
        json!({"name":"write_file", "arguments":corrected})
    );
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("corrected request completed"));
    assert!(!tree.contains("Tool arguments must be a JSON object"));
}

#[test]
fn mcp_nameless_discovery_records_never_become_actionable_tools() {
    let server = RegistryHttp::invocation(json!([
        {"name":"", "description":"nameless record", "inputSchema":{"type":"object"}},
        {"name":" \t", "description":"whitespace record", "inputSchema":{"type":"object"}},
        {"name":"write_file", "description":"Named sibling", "inputSchema":{"type":"object"}}
    ]));
    let (_root, mut rt) = manual_app(&server, SIZE);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "integration-tools").is_some());
    assert!(tree.to_string().contains("filesystem tools"));
    assert!(tree.to_string().contains("Named sibling"));
    assert!(!tree.to_string().contains("nameless record"));
    assert!(!tree.to_string().contains("whitespace record"));
    assert!(node(&tree, "mcp-tool-0").is_some());
    for key in [
        "mcp-tool-1",
        "mcp-tool-2",
        "mcp-tool-run",
        "integration-confirmation",
    ] {
        assert!(
            node(&tree, key).is_none(),
            "nameless discovery exposed {key}"
        );
    }
    assert!(server.tool_calls().is_empty());
    manual_action(&mut rt, "mcp-tool-0");
    manual_action(&mut rt, "mcp-tool-run");
    assert!(server.tool_calls().is_empty());
    server.reply(
        200,
        &json!({"result":{"content":[{"type":"text","text":"named sibling ran"}]}}).to_string(),
    );
    manual_action(&mut rt, "integration-confirm-accept");
    manual_finished(&mut rt);
    let calls = server.tool_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"],
        json!({"name":"write_file", "arguments":{}})
    );
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("named sibling ran")
    );
}

#[test]
fn mcp_nontext_results_report_exact_content_count_without_losing_tool_failure() {
    let server = RegistryHttp::invocation(manual_tools());
    let (_root, mut rt) = manual_app(&server, SIZE);
    manual_action(&mut rt, "mcp-tool-0");
    let structured = json!({"nested":{"answer":42,"credential":"[private]"}});
    let cases = [
        // Preserve the original unknown-object blocks: the real parser admits both.
        (
            json!({"content":[{},{}],"isError":true}),
            "2 content item(s)".to_owned(),
            true,
        ),
        (
            json!({"content":[{"type":"image","mimeType":"image/png","data":MANUAL_TOKEN}],"isError":false}),
            "1 content item(s)".to_owned(),
            false,
        ),
        (
            json!({"content":[],"isError":false}),
            "0 content item(s)".to_owned(),
            false,
        ),
        (
            json!({"content":[{"type":"text","text":"  \n\t "}],"isError":false}),
            "  \n\t ".to_owned(),
            false,
        ),
        (
            json!({"content":[{"type":"text","text":"keep exact text"},{}],"isError":false}),
            "keep exact text".to_owned(),
            false,
        ),
        (
            json!({"content":[],"structuredContent":{"nested":{"answer":42,"credential":MANUAL_HEADER}},"isError":false}),
            structured.to_string(),
            false,
        ),
        (
            json!({"content":[{"type":"text","text":format!("Text {MANUAL_TOKEN}")}],"structuredContent":{"nested":{"answer":42,"credential":MANUAL_HEADER}},"isError":true}),
            format!("Text [private]\n{structured}"),
            true,
        ),
    ];
    for (index, (result, expected, is_error)) in cases.into_iter().enumerate() {
        type_into(&mut rt, "mcp-tool-arguments", "{}");
        manual_action(&mut rt, "mcp-tool-run");
        server.reply(200, &json!({"result":result}).to_string());
        manual_action(&mut rt, "integration-confirm-accept");
        manual_finished(&mut rt);
        let elements = rt.elements();
        let displayed = elements
            .iter()
            .find(|element| !element.exiting && element.key.as_deref() == Some("mcp-tool-result"))
            .and_then(|element| element.text.as_deref());
        assert_eq!(
            displayed,
            Some(expected.as_str()),
            "empty projected results must report the exact original content cardinality"
        );
        let tree = rt.accessibility_json().to_string();
        assert_eq!(tree.contains("The tool reported an error."), is_error);
        assert_eq!(tree.contains("Tool result"), !is_error);
        let calls = server.tool_calls();
        assert_eq!(calls.len(), index + 1);
        assert_eq!(
            calls[index]["params"],
            json!({"name":"write_file", "arguments":{}})
        );
        manual_private(&rt);
    }
}

#[test]
fn mcp_rejected_tool_call_reports_one_safe_failure_without_private_or_ipc_advice() {
    let server = RegistryHttp::invocation(manual_tools());
    let (_root, mut rt) = manual_app(&server, SIZE);
    manual_action(&mut rt, "mcp-tool-0");
    manual_action(&mut rt, "mcp-tool-run");
    assert!(server.tool_calls().is_empty());
    server.reply(200, &json!({"error":{"code":-32000,"message":format!("bad token={MANUAL_TOKEN}; header={MANUAL_HEADER}"),"data":{"token":MANUAL_TOKEN}}}).to_string());
    manual_action(&mut rt, "integration-confirm-accept");
    manual_finished(&mut rt);
    let safe = "The integration failed. Check that the program is installed or the service is accessible, then try again.";
    let elements = rt.elements();
    assert_eq!(
        elements
            .iter()
            .filter(|element| { !element.exiting && element.text.as_deref() == Some(safe) })
            .count(),
        1
    );
    assert!(
        !elements.iter().any(|element| {
            !element.exiting && element.key.as_deref() == Some("mcp-tool-result")
        })
    );
    let tree = rt.accessibility_json().to_string();
    assert!(!tree.contains("Tool result"));
    assert!(!tree.contains("The tool reported an error."));
    for forbidden in ["daemon", "auth token", "bad token=", "-32000"] {
        assert!(!tree.to_lowercase().contains(forbidden));
    }
    manual_private(&rt);
    rt.frame(DT);
    rt.frame(DT);
    let calls = server.tool_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"],
        json!({"name":"write_file", "arguments":{}})
    );
    assert!(node(&rt.accessibility_json(), "integration-tools").is_some());
}

#[test]
fn mcp_transport_loss_during_confirmed_call_reports_safe_failure_without_retry() {
    let server = RegistryHttp::invocation(manual_tools());
    let (_root, mut rt) = manual_app(&server, SIZE);
    manual_action(&mut rt, "mcp-tool-0");
    let arguments = json!({"path":"/interrupted", "note":MANUAL_ARGUMENT});
    type_into(&mut rt, "mcp-tool-arguments", &arguments.to_string());
    manual_action(&mut rt, "mcp-tool-run");
    assert!(server.tool_calls().is_empty());
    manual_action(&mut rt, "integration-confirm-accept");
    until(&mut rt, |_| server.tool_calls().len() == 1);
    assert!(rt.elements().iter().any(|element| {
        !element.exiting && element.key.as_deref() == Some("mcp-tool-run") && element.disabled
    }));
    let recorded = std::sync::Arc::clone(&server.rpc);
    // Close the actual external connection while its confirmed call has no reply.
    drop(server);
    manual_finished(&mut rt);
    let safe = "The integration failed. Check that the program is installed or the service is accessible, then try again.";
    assert_eq!(
        rt.elements()
            .iter()
            .filter(|element| { !element.exiting && element.text.as_deref() == Some(safe) })
            .count(),
        1
    );
    assert!(
        !rt.elements().iter().any(|element| {
            !element.exiting && element.key.as_deref() == Some("mcp-tool-result")
        })
    );
    let tree = rt.accessibility_json().to_string();
    for forbidden in [
        "Tool result",
        "The tool reported an error.",
        "fixture closed",
        "daemon",
        "auth token",
    ] {
        assert!(!tree.contains(forbidden));
    }
    assert!(tree.contains("Selected tool: write_file"));
    manual_private(&rt);
    // Failure leaves the selected editor usable, but editing and reviewing never retry.
    type_into(
        &mut rt,
        "mcp-tool-arguments",
        &json!({"path":"/corrected-after-loss","note":MANUAL_ARGUMENT}).to_string(),
    );
    manual_action(&mut rt, "mcp-tool-run");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
    manual_private(&rt);
    rt.update(|_, tx| tx.scroll_into_view("integration-confirm-cancel"));
    rt.frame(DT);
    rt.settle_all();
    rt.click("integration-confirm-cancel");
    rt.frame(DT);
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
    assert!(node(&rt.accessibility_json(), "mcp-tool-arguments").is_some());
    let requests = recorded.lock().unwrap();
    let calls: Vec<_> = requests
        .iter()
        .filter(|request| request["method"] == "tools/call")
        .collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["params"],
        json!({"name":"write_file", "arguments":arguments})
    );
}

#[test]
fn held_tool_confirmation_cannot_run_a_replacement_or_reopened_review() {
    for replacement in ["mcp-tool-1", "mcp-tool-0"] {
        let server = RegistryHttp::invocation(manual_tools());
        let (_root, mut rt) = manual_app(&server, SIZE);
        manual_action(&mut rt, "mcp-tool-0");
        type_into(&mut rt, "mcp-tool-arguments", r#"{"path":"/old-review"}"#);
        manual_action(&mut rt, "mcp-tool-run");
        rt.settle_all();
        rt.frame(0.0);
        let (x, y) = rt.find("integration-confirm-accept").unwrap();
        rt.pointer_down(x, y);
        rt.frame(DT);
        assert!(rt.pressing());
        rt.key(Key::Escape.into());
        rt.frame(DT);
        assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
        // Preserve the hardware Down through every replacement interaction.
        manual_action(&mut rt, replacement);
        let arguments = json!({"path":"/new-review", "revision":39});
        type_into(&mut rt, "mcp-tool-arguments", &arguments.to_string());
        manual_action(&mut rt, "mcp-tool-run");
        server.reply(
            200,
            &json!({"result":{"content":[{"type":"text","text":"fresh review ran"}]}}).to_string(),
        );
        rt.settle_all();
        rt.frame(0.0);
        rt.pointer_up(x, y);
        rt.frame(DT);
        assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
        assert!(server.tool_calls().is_empty());
        manual_action(&mut rt, "integration-confirm-accept");
        manual_finished(&mut rt);
        let calls = server.tool_calls();
        assert_eq!(calls.len(), 1);
        let name = if replacement == "mcp-tool-1" {
            "read_file"
        } else {
            "write_file"
        };
        assert_eq!(
            calls[0]["params"],
            json!({"name":name,"arguments":arguments})
        );
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("fresh review ran")
        );
    }
}

fn manual_action_geometry(rt: &mut Runtime<State>, key: &str, label: &str, size: (f32, f32)) {
    rt.update(|_, tx| tx.scroll_into_view(key));
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.0);
    let elements = rt.elements();
    let (index, action) = elements
        .iter()
        .enumerate()
        .find(|(_, element)| {
            !element.exiting && !element.flying && element.key.as_deref() == Some(key)
        })
        .unwrap();
    assert!(!action.disabled && (action.scale - 1.0).abs() < 0.001);
    assert!(
        action.visible[2] >= 48.0 && action.visible[3] >= 48.0,
        "{key} has a clipped touch target"
    );
    for (visible, raw) in action.visible.into_iter().zip(action.rect) {
        assert!((visible - raw).abs() < 0.5, "{key} is ancestor-clipped");
    }
    let [x, y, width, height] = action.visible;
    assert!(x >= 0.0 && y >= 0.0 && x + width <= size.0 + 0.5 && y + height <= size.1 + 0.5);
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
    assert!((text.scale - 1.0).abs() < 0.001 && !text.text_cut && !text.truncate);
    assert!(text_width > 0.0 && text_height > 0.0);
    assert!(text_width <= text.visible[2] + 0.5 && text_height <= text.visible[3] + 0.5);
}

fn manual_feedback_geometry(rt: &mut Runtime<State>, expected: &str, size: (f32, f32)) -> f32 {
    rt.update(|_, tx| tx.scroll_to_y("integrations-scroll", 0.0));
    rt.frame(DT);
    rt.settle_all();
    rt.frame(0.0);
    let elements = rt.elements();
    let line = elements
        .iter()
        .find(|element| {
            !element.exiting && !element.flying && element.text.as_deref() == Some(expected)
        })
        .unwrap();
    let viewport = elements
        .iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some("integrations-scroll"))
        .unwrap();
    let top = line.rect[1] + line.inset[1];
    let bottom = top + line.text_size.unwrap()[1];
    let offsets = [
        (top - viewport.visible[1].max(0.0)).max(0.0),
        (bottom - (viewport.visible[1] + viewport.visible[3]).min(size.1)).max(0.0),
    ];
    let font_size = line.text_style.as_ref().unwrap().size;
    assert!(
        font_size.is_finite() && font_size > 0.0,
        "feedback must have a positive finite font measurement"
    );
    for (edge, offset) in offsets.into_iter().enumerate() {
        rt.update(|_, tx| tx.scroll_to_y("integrations-scroll", offset));
        rt.frame(DT);
        rt.settle_all();
        rt.frame(0.0);
        let elements = rt.elements();
        let line = elements
            .iter()
            .find(|element| {
                !element.exiting && !element.flying && element.text.as_deref() == Some(expected)
            })
            .unwrap();
        let viewport = elements
            .iter()
            .find(|element| {
                !element.exiting && element.key.as_deref() == Some("integrations-scroll")
            })
            .unwrap();
        assert_eq!(
            line.text.as_deref(),
            Some(expected),
            "output was changed to fit"
        );
        assert!((line.scale - 1.0).abs() < 0.001 && !line.text_cut && !line.truncate);
        assert_eq!(line.text_style.as_ref().unwrap().size, font_size);
        let [width, height] = line.text_size.unwrap();
        assert!(width > 0.0 && height > 0.0 && line.visible[2] > 0.0 && line.visible[3] > 0.0);
        assert!(
            width <= line.visible[2] + 0.5,
            "unbroken result escapes its available width"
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
                "first result line cannot be reached"
            );
        } else {
            assert!(
                bottom - line_height >= visible_top - 0.5 && bottom <= visible_bottom + 0.5,
                "last result line cannot be reached"
            );
        }
    }
    font_size
}

fn manual_capture(rt: &mut Runtime<State>, name: &str) {
    let Some(directory) = std::env::var_os("ANIMA_TC39_CAPTURE_DIR") else {
        return;
    };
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
    let serialized = tree.to_string();
    for private in [MANUAL_TOKEN, MANUAL_HEADER, MANUAL_ARGUMENT] {
        assert!(
            !serialized.contains(private),
            "private material reached captured tree"
        );
    }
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
    std::fs::write(directory.join(format!("{name}.json")), serialized).unwrap();
}

#[test]
fn mcp_manual_tool_actions_reviews_and_results_remain_readable_at_desktop_and_phone() {
    let mut desktop_fonts = std::collections::BTreeMap::new();
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        for outcome in ["success", "nontext-failure", "execution-failure"] {
            let server = RegistryHttp::invocation(manual_tools());
            let (_root, mut rt) = manual_app(&server, size);
            for (key, text) in [
                ("mcp-tool-0", "write_file"),
                ("mcp-tool-1", "read_file"),
                ("mcp-tools-back", "Back to servers"),
            ] {
                manual_action_geometry(&mut rt, key, text, size);
            }
            manual_action(&mut rt, "mcp-tool-0");
            type_into(
                &mut rt,
                "mcp-tool-arguments",
                &json!({"path":"/layout","note":MANUAL_ARGUMENT}).to_string(),
            );
            manual_action_geometry(&mut rt, "mcp-tool-run", "Review and run…", size);
            manual_action(&mut rt, "mcp-tool-run");
            for (key, text) in [
                ("integration-confirm-cancel", "Cancel"),
                ("integration-confirm-accept", "Run tool"),
            ] {
                manual_action_geometry(&mut rt, key, text, size);
            }
            let review = node(&rt.accessibility_json(), "integration-confirmation")
                .unwrap()
                .to_string();
            assert!(review.contains("Run write_file on filesystem"));
            manual_private(&rt);
            if outcome == "success" {
                manual_capture(&mut rt, &format!("tc39-{label}-confirmation"));
            }
            let (response, expected) = match outcome {
                "success" => {
                    let text = format!("{}\n{MANUAL_TOKEN}\nFinal line", "UnbrokenToolResult".repeat(100));
                    let expected = text.replace(MANUAL_TOKEN, "[private]");
                    (json!({"result":{"content":[{"type":"text","text":text}],"isError":false}}), expected)
                }
                "nontext-failure" => (json!({"result":{"content":[{},{}],"isError":true}}), "2 content item(s)".to_owned()),
                _ => (json!({"error":{"code":-32000,"message":format!("bad token={MANUAL_TOKEN}; header={MANUAL_HEADER}")}}), "The integration failed. Check that the program is installed or the service is accessible, then try again.".to_owned()),
            };
            assert!(server.tool_calls().is_empty());
            server.reply(200, &response.to_string());
            manual_action(&mut rt, "integration-confirm-accept");
            manual_finished(&mut rt);
            let font_size = manual_feedback_geometry(&mut rt, &expected, size);
            if label == "desktop" {
                desktop_fonts.insert(outcome, font_size);
            } else {
                assert_eq!(
                    font_size, desktop_fonts[outcome],
                    "phone output was shrunk to fit"
                );
            }
            let tree = rt.accessibility_json().to_string();
            assert_eq!(
                tree.contains("The tool reported an error."),
                outcome == "nontext-failure"
            );
            assert_eq!(tree.contains("Tool result"), outcome == "success");
            manual_private(&rt);
            let calls = server.tool_calls();
            assert_eq!(calls.len(), 1);
            assert_eq!(
                calls[0]["params"],
                json!({"name":"write_file","arguments":{"path":"/layout","note":MANUAL_ARGUMENT}})
            );
            manual_capture(&mut rt, &format!("tc39-{label}-{outcome}"));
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

    // A temporary HTTP test must use the saved endpoint and bearer token,
    // accept an empty inventory, and close without admitting a running peer.
    {
        const TOKEN: &str = "tc83-http-probe-token-never-display-685";
        const RESULT: &str = "OK · 0 tool(s)";
        const RESULT_KEY: &str = "mcp-test-result-http-empty-probe";
        let server = RegistryHttp::mcp();
        let requests = std::sync::Arc::clone(&server.requests);
        let rpc = std::sync::Arc::clone(&server.rpc);
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let profile = Profile::open(paths.clone()).unwrap();
        let setup = profile.handle();
        run(setup.skip_onboarding()).unwrap();
        run(setup.save_mcp(McpEdit {
            name: "http-empty-probe".into(),
            enabled: false,
            transport: McpTransport::Http,
            url: SecretUpdate::Set(format!("http://{}/mcp", server.address)),
            token: SecretUpdate::Set(TOKEN.into()),
            ..McpEdit::default()
        }))
        .unwrap();
        assert_eq!(server.count(), 0);
        assert!(rpc.lock().unwrap().is_empty());
        drop(setup);
        let mut http_rt = test_app_with_runtime("integrations", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
        http_rt.frame(0.0);
        until(&mut http_rt, |rt| {
            rt.state.runtime_handle().is_some()
                && node(&rt.accessibility_json(), "integrations-loading").is_none()
        });
        http_rt.frame(DT);
        http_rt.settle_all();
        http_rt.frame(0.0);
        let assert_private = |rt: &Runtime<State>| {
            assert!(!rt.accessibility_json().to_string().contains(TOKEN));
            assert!(!rt.elements().iter().any(|element| {
                !element.exiting
                    && !element.flying
                    && element
                        .text
                        .as_deref()
                        .is_some_and(|text| text.contains(TOKEN))
            }));
        };
        assert_private(&http_rt);
        assert_eq!(server.count(), 0);
        assert!(rpc.lock().unwrap().is_empty());
        manual_action(&mut http_rt, "mcp-test-http-empty-probe");
        http_rt.settle_all();
        http_rt.frame(0.0);
        assert!(
            node(&http_rt.accessibility_json(), "integration-confirmation")
                .unwrap()
                .to_string()
                .contains("http-empty-probe")
        );
        assert_private(&http_rt);
        assert_eq!(server.count(), 0);
        assert!(rpc.lock().unwrap().is_empty());

        manual_action(&mut http_rt, "integration-confirm-accept");
        until(&mut http_rt, |rt| {
            node(&rt.accessibility_json(), RESULT_KEY).is_some()
        });
        manual_feedback_geometry(&mut http_rt, RESULT, SIZE);
        let tree = http_rt.accessibility_json();
        assert!(
            node(&tree, RESULT_KEY)
                .unwrap()
                .to_string()
                .contains(&json!(RESULT).to_string())
        );
        let elements = http_rt.elements();
        let mut result_lines = elements.iter().filter(|element| {
            !element.exiting && !element.flying && element.text.as_deref() == Some(RESULT)
        });
        assert_eq!(
            result_lines.next().unwrap().key.as_deref(),
            Some(RESULT_KEY)
        );
        assert!(result_lines.next().is_none());
        for absent in [
            "integration-confirmation",
            "integration-error",
            "integration-tools",
            "mcp-tool-run",
            "mcp-tools-http-empty-probe",
            "mcp-stop-http-empty-probe",
            "mcp-testing-http-empty-probe",
            "mcp-test-cancel-http-empty-probe",
        ] {
            assert!(node(&tree, absent).is_none());
            assert!(!elements.iter().any(|element| {
                !element.exiting && !element.flying && element.key.as_deref() == Some(absent)
            }));
        }
        assert_private(&http_rt);
        let peers = run(http_rt.state.runtime_handle().unwrap().mcp_peers()).unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].name, "http-empty-probe");
        assert!(!peers[0].enabled);
        assert_eq!(peers[0].state, PeerState::Stopped);
        assert_eq!(peers[0].discovered_tools, None);
        http_rt.frame(DT);
        http_rt.settle_all();
        http_rt.frame(0.0);
        let request_records = requests.lock().unwrap().clone();
        let rpc_records = rpc.lock().unwrap().clone();
        assert_eq!(request_records.len(), 4);
        assert_eq!(rpc_records.len(), 3);
        let expected_host = server.address.to_string();
        let expected_bearer = format!("Bearer {TOKEN}");
        for (index, request) in request_records.iter().enumerate() {
            assert!(request.ends_with("\r\n\r\n"));
            assert_eq!(
                request.lines().next(),
                Some(if index == 3 {
                    "DELETE /mcp HTTP/1.1"
                } else {
                    "POST /mcp HTTP/1.1"
                })
            );
            let mut authorization = None;
            let mut host = None;
            for line in request.lines().skip(1) {
                let Some((name, value)) = line.split_once(':') else {
                    continue;
                };
                if name.eq_ignore_ascii_case("authorization") {
                    assert!(
                        authorization.replace(value.trim()).is_none(),
                        "HTTP test sent duplicate Authorization headers"
                    );
                } else if name.eq_ignore_ascii_case("host") {
                    assert!(
                        host.replace(value.trim()).is_none(),
                        "HTTP test sent duplicate Host headers"
                    );
                }
            }
            assert_eq!(authorization, Some(expected_bearer.as_str()));
            assert_eq!(host, Some(expected_host.as_str()));
        }
        for (call, method) in
            rpc_records
                .iter()
                .zip(["initialize", "notifications/initialized", "tools/list"])
        {
            assert_eq!(call.get("method").and_then(Json::as_str), Some(method));
            let params = call.get("params").and_then(Json::as_object).unwrap();
            for forbidden in [
                "command",
                "args",
                "env",
                "cwd",
                "url",
                "token",
                "headers",
                "transport",
            ] {
                assert!(call.get(forbidden).is_none());
                assert!(!params.contains_key(forbidden));
            }
        }
        assert_eq!(rpc_records[2]["params"], json!({}));
        assert!(!serde_json::to_string(&rpc_records).unwrap().contains(TOKEN));

        let ownership = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(paths.data.join("anima.lock"))
            .unwrap();
        assert!(matches!(
            ownership.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        http_rt.request_quit(rune::QuitReason::User);
        until(&mut http_rt, |rt| {
            assert!(
                rt.find("retry-close").is_none(),
                "HTTP test profile shutdown failed"
            );
            if rt.state.runtime_handle().is_some() {
                return false;
            }
            match ownership.try_lock() {
                Ok(()) => true,
                Err(std::fs::TryLockError::WouldBlock) => false,
                Err(error) => panic!("HTTP test profile release failed: {error:?}"),
            }
        });
        assert_eq!(&*requests.lock().unwrap(), &request_records);
        assert_eq!(&*rpc.lock().unwrap(), &rpc_records);
        let reopened = reopen_profile(&paths, ownership);
        drop(http_rt);
        let reopened_handle = reopened.handle();
        let peers = run(reopened_handle.mcp_peers());
        drop(reopened_handle);
        let shutdown = run(reopened.shutdown());
        let peers = peers.unwrap();
        shutdown.unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].name, "http-empty-probe");
        assert!(!peers[0].enabled);
        assert_eq!(peers[0].state, PeerState::Stopped);
        assert_eq!(peers[0].discovered_tools, None);
        drop(server);
        assert_eq!(&*requests.lock().unwrap(), &request_records);
        assert_eq!(&*rpc.lock().unwrap(), &rpc_records);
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
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    for name in ["alpha", "beta"] {
        run(handle.save_mcp(McpEdit {
            name: name.into(),
            enabled: true,
            command: SecretUpdate::Set(format!("private-{name}-target")),
            args: Some(vec![format!("private-{name}-argument")]),
            env: Some([("API_KEY".into(), format!("private-{name}-environment"))].into()),
            headers: Some([("Authorization".into(), format!("private-{name}-header"))].into()),
            token: SecretUpdate::Set(format!("private-{name}-token")),
            ..McpEdit::default()
        }))
        .unwrap();
    }
    let connection = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let before: String = connection
        .query_row(
            "SELECT value FROM settings WHERE key='settings/mcp'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let mut expected: Json = serde_json::from_str(&before).unwrap();
    for name in ["alpha", "beta"] {
        assert!(expected[name]["command"] == format!("private-{name}-target"));
        assert!(expected[name]["args"][0] == format!("private-{name}-argument"));
        assert!(expected[name]["env"]["API_KEY"] == format!("private-{name}-environment"));
        assert!(expected[name]["headers"]["Authorization"] == format!("private-{name}-header"));
        assert!(expected[name]["token"] == format!("private-{name}-token"));
    }
    expected["alpha"]["command"] = json!("private-replacement-target");
    expected["alpha"]["enabled"] = json!(false);
    let private_values = [
        "private-alpha-target",
        "private-alpha-argument",
        "private-alpha-environment",
        "private-alpha-header",
        "private-alpha-token",
        "private-beta-target",
        "private-beta-argument",
        "private-beta-environment",
        "private-beta-header",
        "private-beta-token",
        "private-replacement-target",
    ];
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| {
        rt.state.runtime_handle().is_some()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    reload(&mut rt);
    rt.click("mcp-edit-alpha");
    assert_eq!(value(&rt, "integration-name"), "alpha");
    assert!(node(&rt.accessibility_json(), "integration-command").is_some());
    type_into(&mut rt, "integration-command", "private-replacement-target");
    let tree = rt.accessibility_json().to_string();
    for secret in private_values {
        assert!(
            !tree.contains(secret),
            "the MCP editor exposed a private value"
        );
    }
    rt.click("integration-enabled");
    rt.click("integration-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "integration-editor").is_none()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    let after: String = connection
        .query_row(
            "SELECT value FROM settings WHERE key='settings/mcp'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let stored: Json = serde_json::from_str(&after).unwrap();
    assert!(
        stored == expected,
        "the MCP command edit changed credentials or its sibling"
    );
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
    let tree = rt.accessibility_json().to_string();
    for secret in private_values {
        assert!(
            !tree.contains(secret),
            "the MCP peer list exposed a private value"
        );
    }
    rt.click("mcp-edit-alpha");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "integration-editor").is_some());
    assert_eq!(value(&rt, "integration-name"), "alpha");
    assert!(node(&tree, "integration-command").is_some());
    assert!(node(&tree, "integration-token").is_some());
    let text = tree.to_string();
    for secret in private_values {
        assert!(
            !text.contains(secret),
            "the reopened MCP editor exposed a private value"
        );
    }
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
    manual_action(&mut rt, "acp-prompt");
    assert_eq!(
        rt.elements()
            .into_iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some("integration-error")
            })
            .expect("active integration-error is rendered")
            .text
            .as_deref(),
        Some("Enter a session id first.")
    );
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn acp_new_agent_blank_command_is_local_and_correctable_without_launching() {
    const PEER: &str = "tc47-editor-agent";
    const FEEDBACK: &str = "Enter the external program to run first.";
    const PRIVATE_ARGUMENT: &str = "tc47-private-argument-68312";
    const PRIVATE_ENVIRONMENT: &str = "tc47-private-environment-92746";

    fn capture(rt: &mut Runtime<State>, name: &str, size: (f32, f32), visible_text: &[&str]) {
        let elements = rt.elements();
        for expected in visible_text {
            let line = elements
                .iter()
                .find(|element| {
                    !element.exiting
                        && !element.flying
                        && element.text.as_deref() == Some(*expected)
                })
                .unwrap();
            assert!((line.scale - 1.0).abs() < 0.001 && !line.text_cut && !line.truncate);
            let [width, height] = line.text_size.unwrap();
            assert!(width > 0.0 && height > 0.0);
            assert!(width <= line.visible[2] + 0.5 && height <= line.visible[3] + 0.5);
            let [x, y, visible_width, visible_height] = line.visible;
            assert!(x >= 0.0 && y >= 0.0);
            assert!(x + visible_width <= size.0 + 0.5 && y + visible_height <= size.1 + 0.5);
        }
        manual_capture(rt, name);
    }

    let mut feedback_font = None;
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let root = tempfile::tempdir().unwrap();
        let profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let handle = profile.handle();
        run(handle.skip_onboarding()).unwrap();
        let program = std::env::current_exe().unwrap();
        let command = program.to_str().unwrap();
        let fixture = root.path().join(PEER);
        let alive = fixture.with_extension("alive");
        let arguments = format!(
            "--exact\nsession_selection_agent\n--nocapture\n--quiet\n--skip\n{PRIVATE_ARGUMENT}"
        );
        let environment = format!(
            "{REPLY_FIXTURE}=mode-apply\nANIMA_RUNE_ACP_MODE_LOG={}\nANIMA_RUNE_TC47_PRIVATE_ENV={PRIVATE_ENVIRONMENT}",
            fixture.display()
        );
        let mut rt = test_app_with_runtime("integrations", size, profile)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
        rt.frame(0.0);
        until(&mut rt, |rt| {
            rt.state.runtime_handle().is_some() && rt.find("integrations-loading").is_none()
        });
        manual_action(&mut rt, "integrations-acp");
        until(&mut rt, |rt| {
            rt.find("acp-empty").is_some() && rt.find("integrations-loading").is_none()
        });
        assert!(run(handle.acp_peers()).unwrap().is_empty());
        assert!(!alive.exists());
        manual_action(&mut rt, "acp-add");
        for (key, text) in [
            ("integration-name", PEER),
            ("integration-command", command),
            ("integration-args", arguments.as_str()),
            ("integration-env", environment.as_str()),
        ] {
            rt.update(|_, tx| tx.scroll_into_view(key));
            rt.frame(DT);
            type_into(&mut rt, key, text);
            let tree = rt.accessibility_json();
            let focused = if key == "integration-name" {
                discord_flag(node(&tree, key).unwrap(), "input", "focused")
            } else {
                discord_flag(&tree, key, "focused")
            };
            assert!(focused, "{label}: {key} is not focused");
        }
        manual_action(&mut rt, "integration-enabled");
        rt.update(|_, tx| tx.scroll_into_view("integration-command"));
        rt.frame(DT);
        rt.update(|_, tx| tx.focus("integration-command", true));
        rt.frame(DT);
        let tree = rt.accessibility_json();
        assert!(
            discord_flag(&tree, "integration-command", "focused"),
            "{label}: external-program input is not focused before clearing"
        );
        // Clear with real keys: accessibility's default empty value is not evidence.
        // The exact Save feedback below proves the entered command is now blank.
        rt.key(KeyEvent::from(Key::Command('a')));
        rt.frame(DT);
        rt.key(KeyEvent::from(Key::Backspace));
        rt.frame(DT);
        manual_action(&mut rt, "integration-save");
        until(&mut rt, |rt| rt.find("integration-error").is_some());
        let tree = rt.accessibility_json();
        let feedback = node(&tree, "integration-error").unwrap().to_string();
        assert!(feedback.contains(FEEDBACK));
        assert!(node(&tree, "integration-editor").is_some());
        assert_eq!(value(&rt, "integration-name"), PEER);
        assert!(discord_flag(&tree, "integration-enabled", "checked"));
        for key in [
            "integration-name",
            "integration-command",
            "integration-args",
            "integration-env",
        ] {
            assert!(rt.elements().iter().any(|element| {
                !element.exiting
                    && !element.flying
                    && !element.disabled
                    && element.key.as_deref() == Some(key)
            }));
        }
        // Authored drafts remain in their inputs; feedback must not repeat them.
        for private in [
            PRIVATE_ARGUMENT,
            PRIVATE_ENVIRONMENT,
            REPLY_FIXTURE,
            "ANIMA_RUNE_ACP_MODE_LOG",
            command,
            fixture.to_str().unwrap(),
        ] {
            assert!(
                !feedback.contains(private),
                "local feedback echoed private agent configuration"
            );
        }
        let start = format!("acp-start-{PEER}");
        assert!(node(&tree, &start).is_none());
        assert!(node(&tree, "integration-confirmation").is_none());
        assert!(run(handle.acp_peers()).unwrap().is_empty());
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(!alive.exists(), "blank-command save launched the fixture");
        let font = manual_feedback_geometry(&mut rt, FEEDBACK, size);
        if label == "desktop" {
            feedback_font = Some(font);
        } else {
            assert_eq!(feedback_font, Some(font), "phone feedback was shrunk");
        }
        manual_action_geometry(&mut rt, "integration-save", "Save integration", size);
        capture(
            &mut rt,
            &format!("tc47-{label}-blank-command-feedback"),
            size,
            &[FEEDBACK],
        );
        assert!(!alive.exists());

        // Repair only the command: the original name, availability, args and env survive.
        rt.update(|_, tx| tx.scroll_into_view("integration-command"));
        rt.frame(DT);
        type_into(&mut rt, "integration-command", command);
        manual_action(&mut rt, "integration-save");
        let peer = format!("acp-peer-{PEER}");
        until(&mut rt, |rt| {
            rt.find("integration-editor").is_none()
                && rt.find(&peer).is_some()
                && rt.find("integrations-loading").is_none()
        });
        let peers = run(handle.acp_peers()).unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].name, PEER);
        assert!(peers[0].enabled && peers[0].has_secrets);
        assert_eq!(peers[0].state, PeerState::Stopped);
        assert!(rt.find("integration-error").is_none());
        assert!(rt.find("integration-confirmation").is_none());
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(
            !alive.exists(),
            "saving repaired settings launched the fixture"
        );
        manual_action_geometry(&mut rt, &start, "Start agent session…", size);
        capture(
            &mut rt,
            &format!("tc47-{label}-saved-stopped"),
            size,
            &[PEER, "Stopped · Available to start"],
        );
        assert!(!alive.exists());

        manual_action(&mut rt, &start);
        let tree = rt.accessibility_json();
        let confirmation = node(&tree, "integration-confirmation").unwrap();
        assert!(confirmation.to_string().contains(PEER));
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(!alive.exists(), "Start review alone launched the fixture");
        manual_action_geometry(
            &mut rt,
            "integration-confirm-accept",
            "Start integration",
            size,
        );
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            rt.find("integrations-loading").is_none()
                && run(handle.acp_sessions()).unwrap().len() == 1
                && alive.exists()
        });
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].peer, PEER);
        let marker = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&alive)
            .unwrap();
        assert!(matches!(
            marker.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(marker);
        let launched = std::fs::read(&alive).unwrap();
        let ids: Vec<String> = sessions.into_iter().map(|session| session.id).collect();
        finish_config_test(&root, handle, rt, &ids, &[PEER], label);
        // The fixture never unlinks its entry marker, including on transient exit.
        assert_eq!(std::fs::read(&alive).unwrap(), launched);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_new_agent_whitespace_command_is_rejected_before_saving_or_launching() {
    use std::io::Read;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::path::Path;

    const PEER: &str = "whitespace-command-agent";
    const FEEDBACK: &str = "Enter the external program to run first.";
    const PRIVATE_ARGUMENT: &str = "tc80-private-argument-49217";
    const PRIVATE_ENVIRONMENT: &str = "tc80-private-environment-83641";

    fn registry_snapshot(path: &Path) -> Option<Vec<u8>> {
        match std::fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => panic!("could not read disposable ACP registry: {error}"),
        }
    }

    fn complete_log(path: &Path) -> Option<String> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => panic!("could not read owned whitespace-command log: {error}"),
        };
        let mut text = String::new();
        file.take(16 * 1024 + 1).read_to_string(&mut text).unwrap();
        assert!(
            text.len() <= 16 * 1024,
            "owned launch log exceeded its bound"
        );
        text.ends_with('\n').then_some(text)
    }

    fn events(path: &Path) -> Option<Vec<Json>> {
        complete_log(path).map(|text| {
            text.lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        })
    }

    fn private(rt: &Runtime<State>, root: &Path, program: &Path) {
        let accessible = rt.accessibility_json().to_string();
        let elements = rt.elements();
        for forbidden in [
            PRIVATE_ARGUMENT,
            PRIVATE_ENVIRONMENT,
            root.to_str().unwrap(),
            program.to_str().unwrap(),
            REPLY_FIXTURE,
            "ANIMA_RUNE_ACP_COMPLETION_LOG",
            "ANIMA_RUNE_TC80_PRIVATE_ENV",
            "external-id",
        ] {
            assert!(
                !accessible.contains(forbidden),
                "private launch draft reached accessibility"
            );
            assert!(
                !elements
                    .iter()
                    .filter(|element| !element.exiting && !element.flying)
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(forbidden)),
                "private launch draft reached rendered text"
            );
        }
    }

    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let registry = paths.data.join("acp.json");
    let wire = root.path().join("tc80-private-completion.jsonl");
    let alive_path = wire.with_extension("alive");
    let profile = Profile::open(paths.clone()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    let initial_registry = registry_snapshot(&registry);
    assert!(
        initial_registry.is_none(),
        "disposable registry must begin absent"
    );
    let program = std::env::current_exe().unwrap();
    let command = program.to_str().unwrap();
    let arguments = format!(
        "--exact\nsession_selection_agent\n--nocapture\n--quiet\n--skip\n{PRIVATE_ARGUMENT}"
    );
    let environment = format!(
        "{REPLY_FIXTURE}=active\nANIMA_RUNE_ACP_COMPLETION_LOG={}\nANIMA_RUNE_TC80_PRIVATE_ENV={PRIVATE_ENVIRONMENT}",
        wire.to_str().unwrap()
    );
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert!(matches!(
        ownership.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    let mut child = None;
    let mut saved_registry = None;
    let mut startup_frames = None;
    let exercised = catch_unwind(AssertUnwindSafe(|| {
        rt.frame(0.0);
        until(&mut rt, |rt| {
            rt.state.runtime_handle().is_some() && rt.find("integrations-loading").is_none()
        });
        manual_action(&mut rt, "integrations-acp");
        until(&mut rt, |rt| {
            rt.find("acp-empty").is_some() && rt.find("integrations-loading").is_none()
        });
        assert!(run(handle.acp_peers()).unwrap().is_empty());
        assert_eq!(registry_snapshot(&registry), initial_registry);
        manual_action(&mut rt, "acp-add");
        for (key, text) in [
            ("integration-name", PEER),
            ("integration-command", command),
            ("integration-args", arguments.as_str()),
            ("integration-env", environment.as_str()),
        ] {
            rt.update(|_, tx| tx.scroll_into_view(key));
            rt.frame(DT);
            type_into(&mut rt, key, text);
            let tree = rt.accessibility_json();
            let focused = if key == "integration-name" {
                discord_flag(node(&tree, key).unwrap(), "input", "focused")
            } else {
                discord_flag(&tree, key, "focused")
            };
            assert!(focused, "launch editor input is not focused");
        }
        manual_action(&mut rt, "integration-enabled");
        rt.update(|_, tx| {
            tx.scroll_into_view("integration-command");
            tx.focus("integration-command", true);
        });
        rt.frame(DT);
        assert!(discord_flag(
            &rt.accessibility_json(),
            "integration-command",
            "focused"
        ));
        // Replace the valid command with exactly three ASCII spaces, matching
        // the Flutter source (the ledger's normalized input shows one space).
        // This is a secure field: never infer its contents from a11y readback.
        rt.key(KeyEvent::from(Key::Command('a')));
        rt.frame(DT);
        rt.key(KeyEvent::from(Key::Text("   ".to_owned())));
        rt.frame(DT);
        assert!(discord_flag(
            &rt.accessibility_json(),
            "integration-command",
            "focused"
        ));
        manual_action(&mut rt, "integration-save");
        until(&mut rt, |rt| rt.find("integration-error").is_some());
        let tree = rt.accessibility_json();
        assert!(node(&tree, "integration-editor").is_some());
        assert!(
            node(&tree, "integration-error")
                .unwrap()
                .to_string()
                .contains(&json!(FEEDBACK).to_string())
        );
        assert_eq!(value(&rt, "integration-name"), PEER);
        assert!(discord_flag(&tree, "integration-enabled", "checked"));
        for key in [
            "integration-name",
            "integration-command",
            "integration-args",
            "integration-env",
        ] {
            assert!(rt.elements().iter().any(|element| {
                !element.exiting
                    && !element.flying
                    && !element.disabled
                    && element.key.as_deref() == Some(key)
            }));
        }
        let start = format!("acp-start-{PEER}");
        assert!(node(&tree, &start).is_none());
        assert!(node(&tree, &format!("acp-peer-{PEER}")).is_none());
        assert!(node(&tree, "integration-confirmation").is_none());
        assert!(run(handle.acp_peers()).unwrap().is_empty());
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert_eq!(registry_snapshot(&registry), initial_registry);
        assert!(
            !wire.exists() && !alive_path.exists(),
            "whitespace Save launched the fixture"
        );
        manual_feedback_geometry(&mut rt, FEEDBACK, SIZE);
        let feedback = rt
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some("integration-error")
            })
            .unwrap();
        assert_eq!(feedback.text.as_deref(), Some(FEEDBACK));
        manual_action_geometry(&mut rt, "integration-save", "Save integration", SIZE);
        private(&rt, root.path(), &program);
        assert_eq!(registry_snapshot(&registry), initial_registry);
        assert!(!wire.exists() && !alive_path.exists());

        // Repair only the command. The saved args/env below prove the other
        // secure drafts survived rejection without plaintext input readback.
        rt.update(|_, tx| tx.scroll_into_view("integration-command"));
        rt.frame(DT);
        type_into(&mut rt, "integration-command", command);
        assert!(discord_flag(
            &rt.accessibility_json(),
            "integration-command",
            "focused"
        ));
        manual_action(&mut rt, "integration-save");
        let peer = format!("acp-peer-{PEER}");
        until(&mut rt, |rt| {
            rt.find("integration-editor").is_none()
                && rt.find(&peer).is_some()
                && rt.find("integrations-loading").is_none()
        });
        let stored = registry_snapshot(&registry).expect("repaired command was not saved");
        let document: Json = serde_json::from_slice(&stored).unwrap();
        let configuration = &document["agents"][PEER];
        assert_eq!(configuration["command"], command);
        assert_eq!(configuration["enabled"], true);
        assert_eq!(
            configuration["args"],
            json!([
                "--exact",
                "session_selection_agent",
                "--nocapture",
                "--quiet",
                "--skip",
                PRIVATE_ARGUMENT
            ])
        );
        assert_eq!(
            configuration["env"],
            json!({
                (REPLY_FIXTURE):"active",
                "ANIMA_RUNE_ACP_COMPLETION_LOG":wire.to_str().unwrap(),
                "ANIMA_RUNE_TC80_PRIVATE_ENV":PRIVATE_ENVIRONMENT
            })
        );
        let peers = run(handle.acp_peers()).unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].name, PEER);
        assert!(peers[0].enabled && peers[0].has_secrets);
        assert_eq!(peers[0].state, PeerState::Stopped);
        let tree = rt.accessibility_json();
        assert!(node(&tree, "integration-error").is_none());
        assert!(node(&tree, "integration-confirmation").is_none());
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(
            !wire.exists() && !alive_path.exists(),
            "repaired Save launched the fixture"
        );
        private(&rt, root.path(), &program);
        saved_registry = Some(stored);
        manual_action_geometry(&mut rt, &start, "Start agent session…", SIZE);
        manual_action(&mut rt, &start);
        assert!(
            node(&rt.accessibility_json(), "integration-confirmation")
                .unwrap()
                .to_string()
                .contains(PEER)
        );
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert_eq!(registry_snapshot(&registry), saved_registry);
        assert!(
            !wire.exists() && !alive_path.exists(),
            "Start review alone launched the fixture"
        );
        private(&rt, root.path(), &program);
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            !value(rt, "acp-session-id").is_empty()
                && rt.find("integrations-loading").is_none()
                && complete_log(&alive_path).is_some()
                && events(&wire).is_some_and(|frames| frames.len() == 3)
        });
        let session = value(&rt, "acp-session-id");
        assert_ne!(session, "external-id");
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, PEER);
        assert!(!sessions[0].busy);
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        let lifetime = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&alive_path)
            .unwrap();
        assert!(matches!(
            lifetime.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        let pid = complete_log(&alive_path)
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        assert_ne!(pid, std::process::id());
        child = Some((lifetime, pid));
        let frames = events(&wire).unwrap();
        assert_eq!(frames[0], json!({"event":"startup", "pid":pid}));
        assert_eq!(frames[1]["method"], "initialize");
        assert_eq!(frames[2]["method"], "session/new");
        assert_eq!(registry_snapshot(&registry), saved_registry);
        private(&rt, root.path(), &program);
        startup_frames = Some(frames);
        assert!(Path::new(&format!("/proc/{pid}")).exists());
    }));
    let cleaned = catch_unwind(AssertUnwindSafe(|| {
        if exercised.is_err() {
            for session in run(handle.acp_sessions()).unwrap() {
                run(handle.acp_stop(&session.id)).unwrap();
            }
        }
    }));
    drop(handle);
    rt.request_quit(rune::QuitReason::User);
    until(&mut rt, |rt| {
        assert!(
            rt.find("retry-close").is_none(),
            "whitespace-command profile shutdown failed"
        );
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(error) => panic!("whitespace-command profile release failed: {error:?}"),
        }
    });
    let reaped = catch_unwind(AssertUnwindSafe(|| {
        if let Some((lifetime, pid)) = &child {
            lifetime
                .try_lock()
                .expect("Quit retained the whitespace-command child");
            assert!(
                !Path::new(&format!("/proc/{pid}")).exists(),
                "Quit did not reap the whitespace-command child"
            );
        }
    }));
    let reopened = reopen_profile(&paths, ownership);
    let reopened_registry = registry_snapshot(&registry);
    drop(rt);
    let reopened_handle = reopened.handle();
    let peers = run(reopened_handle.acp_peers());
    let sessions = run(reopened_handle.acp_sessions());
    let permissions = run(reopened_handle.acp_permissions());
    drop(reopened_handle);
    let shutdown = run(reopened.shutdown());
    // Preserve a failure before launch instead of requiring absent child logs.
    for result in [exercised, cleaned, reaped] {
        if let Err(error) = result {
            resume_unwind(error);
        }
    }
    shutdown.unwrap();
    let peers = peers.unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, PEER);
    assert!(peers[0].enabled && peers[0].has_secrets);
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert!(sessions.unwrap().is_empty());
    assert!(permissions.unwrap().is_empty());
    assert_eq!(reopened_registry, saved_registry);
    let (_, pid) = child.expect("completed whitespace-command exercise has no child identity");
    assert_eq!(complete_log(&alive_path).unwrap(), format!("{pid}\n"));
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    assert_eq!(events(&wire).as_ref(), startup_frames.as_ref());
}

#[cfg(target_os = "linux")]
#[test]
fn acp_start_failure_is_safe_and_retry_requires_fresh_confirmation() {
    use std::io::{BufRead, Write};
    use std::path::Path;

    const TEST: &str = "acp_start_failure_is_safe_and_retry_requires_fresh_confirmation";
    const FIXTURE: &str = "ANIMA_RUNE_TC45_FIXTURE_ROOT";
    const PRIVATE_ARGUMENT: &str = "tc45-private-argument-63741";
    const PRIVATE_ENVIRONMENT: &str = "tc45-private-environment-82916";
    const PRIVATE_ERROR: &str = "tc45-private-initialization-error-54823";
    const REMOTE: &str = "tc45-private-remote-session-79264";
    const PEER: &str = "tc45-start-agent";
    const FEEDBACK: &str = "The integration failed. Check that the program is installed or the service is accessible, then try again.";
    const PROMPT: &str = "Keep this unsent Start-recovery message.";
    const SESSION: &str = "tc45-unsent-session-input";

    if let Some(root) = std::env::var_os(FIXTURE) {
        let root = std::path::PathBuf::from(root);
        let missing_session_id = root.join("missing-session-id").exists();
        let pid = std::process::id();
        let mut alive = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(format!("agent-{pid}.alive")))
            .unwrap();
        alive.try_lock().unwrap();
        writeln!(alive, "{pid}").unwrap();
        alive.flush().unwrap();
        let mut wire = std::fs::OpenOptions::new()
            .append(true)
            .open(root.join("agent-events.jsonl"))
            .unwrap();
        writeln!(
            wire,
            "{}",
            json!({"event":"launch", "pid":pid, "repaired":root.join("repaired").exists()})
        )
        .unwrap();
        wire.flush().unwrap();
        let command = std::env::args().next().unwrap();
        assert!(command.contains("tc45-private-command-"));
        assert!(std::env::args().any(|argument| argument == PRIVATE_ARGUMENT));
        let environment = std::env::var("ANIMA_RUNE_TC45_PRIVATE_ENV").unwrap();
        assert_eq!(environment, PRIVATE_ENVIRONMENT);
        let mut out = std::io::stdout().lock();
        writeln!(out).unwrap();
        for line in std::io::stdin().lock().lines() {
            let request: Json = serde_json::from_str(&line.unwrap()).unwrap();
            writeln!(
                wire,
                "{}",
                json!({"event":"request", "method":request["method"], "params":request["params"]})
            )
            .unwrap();
            wire.flush().unwrap();
            let result = match request["method"].as_str() {
                Some("initialize") if !root.join("repaired").exists() && !missing_session_id => {
                    writeln!(
                        out,
                        "{}",
                        json!({"jsonrpc":"2.0", "id":request["id"], "error":{
                            "code":-32603,
                            "message":format!("{PRIVATE_ERROR}: {command}; {PRIVATE_ARGUMENT}; {environment}")
                        }})
                    )
                    .unwrap();
                    out.flush().unwrap();
                    continue;
                }
                Some("initialize") => json!({"protocolVersion":1}),
                Some("session/new") if missing_session_id && !root.join("repaired").exists() => {
                    json!({"ok":true})
                }
                Some("session/new") => {
                    assert!(root.join("repaired").exists());
                    json!({"sessionId":REMOTE})
                }
                _ => panic!("unexpected ACP Start fixture request"),
            };
            writeln!(
                out,
                "{}",
                json!({"jsonrpc":"2.0", "id":request["id"], "result":result})
            )
            .unwrap();
            out.flush().unwrap();
        }
        return;
    }

    fn events(path: &Path) -> Vec<Json> {
        let text = std::fs::read_to_string(path).unwrap();
        text.split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn reaped(rt: &mut Runtime<State>, root: &Path, pid: u64) {
        let process = std::path::PathBuf::from(format!("/proc/{pid}"));
        until(rt, |_| !process.exists());
        let alive = std::fs::OpenOptions::new()
            .write(true)
            .open(root.join(format!("agent-{pid}.alive")))
            .unwrap();
        alive
            .try_lock()
            .expect("Start test retained an owned agent child");
        assert!(!process.exists(), "Start test child was not reaped");
    }

    fn capture(rt: &mut Runtime<State>, root: &Path, name: &str) {
        let private = ["tc45-private-", root.to_str().unwrap()];
        let accessible = rt.accessibility_json().to_string();
        let elements = rt.elements();
        for value in private {
            assert!(
                !accessible.contains(value),
                "private Start data reached accessibility"
            );
            assert!(
                !elements
                    .iter()
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(value)),
                "private Start data reached rendered text"
            );
        }
        manual_capture(rt, name);
        if let Some(directory) = std::env::var_os("ANIMA_TC39_CAPTURE_DIR") {
            let captured = std::fs::read_to_string(
                std::path::PathBuf::from(directory).join(format!("{name}.json")),
            )
            .unwrap();
            for value in private {
                assert!(
                    !captured.contains(value),
                    "private Start data reached the captured frame"
                );
            }
        }
    }

    let mut failure_font = None;
    let mut session_font = None;
    for (missing_session_id, label, size) in [
        (false, "desktop", (900.0, 700.0)),
        (false, "phone", (390.0, 844.0)),
        (true, "desktop", (900.0, 700.0)),
        (true, "phone", (390.0, 844.0)),
    ] {
        let capture_prefix = if missing_session_id { "tc56" } else { "tc45" };
        let root = tempfile::tempdir().unwrap();
        if missing_session_id {
            std::fs::write(root.path().join("missing-session-id"), b"").unwrap();
        }
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let profile = Profile::open(paths.clone()).unwrap();
        let handle = profile.handle();
        run(handle.skip_onboarding()).unwrap();
        let command = root.path().join("tc45-private-command-31687");
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &command).unwrap();
        let wire = root.path().join("agent-events.jsonl");
        std::fs::write(&wire, b"").unwrap();
        run(handle.save_acp(AcpEdit {
            name: PEER.into(),
            enabled: true,
            command: SecretUpdate::Set(command.to_str().unwrap().into()),
            args: Some(vec![
                "--exact".into(),
                TEST.into(),
                "--nocapture".into(),
                "--quiet".into(),
                "--skip".into(),
                PRIVATE_ARGUMENT.into(),
            ]),
            env: Some(
                [
                    (FIXTURE.into(), root.path().to_str().unwrap().into()),
                    (
                        "ANIMA_RUNE_TC45_PRIVATE_ENV".into(),
                        PRIVATE_ENVIRONMENT.into(),
                    ),
                ]
                .into(),
            ),
            ..AcpEdit::default()
        }))
        .unwrap();
        let registry = paths.data.join("acp.json");
        let saved = std::fs::read(&registry).unwrap();
        let mut rt = test_app_with_runtime("integrations", size, profile)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
        rt.frame(0.0);
        until(&mut rt, |rt| {
            rt.state.runtime_handle().is_some() && rt.find("integrations-loading").is_none()
        });
        manual_action(&mut rt, "integrations-acp");
        let start = format!("acp-start-{PEER}");
        until(&mut rt, |rt| {
            rt.find(&start).is_some() && rt.find("integrations-loading").is_none()
        });
        for (key, text) in [("acp-session-id", SESSION), ("acp-prompt-text", PROMPT)] {
            rt.update(|_, tx| tx.scroll_into_view(key));
            rt.frame(DT);
            type_into(&mut rt, key, text);
            assert_eq!(value(&rt, key), text);
        }
        assert!(events(&wire).is_empty());
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        manual_action_geometry(&mut rt, &start, "Start agent session…", size);
        manual_action(&mut rt, &start);
        assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
        assert!(events(&wire).is_empty(), "review alone launched the agent");
        manual_action_geometry(
            &mut rt,
            "integration-confirm-accept",
            "Start integration",
            size,
        );
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            node(&rt.accessibility_json(), "integration-error")
                .is_some_and(|error| error.to_string().contains(FEEDBACK))
                && rt.find("integrations-loading").is_none()
        });
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert!(matches!(
            run(handle.acp_peers()).unwrap()[0].state,
            PeerState::Stopped
        ));
        assert_eq!(value(&rt, "acp-session-id"), SESSION);
        assert_eq!(value(&rt, "acp-prompt-text"), PROMPT);
        assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Integration started for this app session.")
        );
        let failed_events = events(&wire);
        assert_eq!(failed_events.len(), if missing_session_id { 3 } else { 2 });
        assert_eq!(failed_events[0]["event"], "launch");
        assert_eq!(failed_events[0]["repaired"], false);
        assert_eq!(failed_events[1]["event"], "request");
        assert_eq!(failed_events[1]["method"], "initialize");
        if missing_session_id {
            assert_eq!(failed_events[2]["event"], "request");
            assert_eq!(failed_events[2]["method"], "session/new");
        }
        reaped(
            &mut rt,
            root.path(),
            failed_events[0]["pid"].as_u64().unwrap(),
        );
        let font = manual_feedback_geometry(&mut rt, FEEDBACK, size);
        if label == "desktop" {
            failure_font = Some(font);
        } else {
            assert_eq!(Some(font), failure_font, "phone failure text was shrunk");
        }
        let elements = rt.elements();
        let feedback = elements
            .iter()
            .find(|element| {
                !element.exiting && !element.flying && element.text.as_deref() == Some(FEEDBACK)
            })
            .unwrap();
        let [width, height] = feedback.text_size.unwrap();
        assert!(width <= feedback.visible[2] + 0.5 && height <= feedback.visible[3] + 0.5);
        if missing_session_id {
            let mut errors = elements.iter().filter(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some("integration-error")
            });
            assert_eq!(
                errors
                    .next()
                    .expect("active integration-error is rendered")
                    .text
                    .as_deref(),
                Some(FEEDBACK)
            );
            assert!(
                errors.next().is_none(),
                "missing session id rendered duplicate failure alerts"
            );
            let accessible = rt.accessibility_json().to_string();
            for (raw, escaped) in [
                ("{ok: true}", "{ok: true}"),
                ("{\"ok\":true}", "{\\\"ok\\\":true}"),
            ] {
                assert!(
                    !accessible.contains(escaped),
                    "raw session creation result reached accessibility"
                );
                assert!(
                    !elements
                        .iter()
                        .filter(|element| !element.exiting && !element.flying)
                        .filter_map(|element| element.text.as_deref())
                        .any(|text| text.contains(raw)),
                    "raw session creation result reached rendered text"
                );
            }
        }
        capture(
            &mut rt,
            root.path(),
            &format!("{capture_prefix}-{label}-start-failure"),
        );
        manual_action_geometry(&mut rt, &start, "Start agent session…", size);
        capture(
            &mut rt,
            root.path(),
            &format!("{capture_prefix}-{label}-start-restored"),
        );
        rt.frame(DT);
        rt.settle_all();
        rt.frame(0.0);
        assert_eq!(events(&wire), failed_events, "rendering retried Start");
        manual_action(&mut rt, "integrations-refresh");
        until(&mut rt, |rt| rt.find("integrations-loading").is_none());
        assert_eq!(events(&wire), failed_events, "refresh retried Start");
        manual_action(&mut rt, &start);
        assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
        manual_action_geometry(&mut rt, "integration-confirm-cancel", "Cancel", size);
        assert_eq!(
            events(&wire),
            failed_events,
            "a new review launched the agent"
        );
        manual_action(&mut rt, "integration-confirm-cancel");
        until(&mut rt, |rt| {
            node(&rt.accessibility_json(), "integration-confirmation").is_none()
                && rt.find("integrations-loading").is_none()
        });
        assert_eq!(
            events(&wire),
            failed_events,
            "cancelled review launched the agent"
        );
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert_eq!(value(&rt, "acp-session-id"), SESSION);
        assert_eq!(value(&rt, "acp-prompt-text"), PROMPT);
        assert_eq!(std::fs::read(&registry).unwrap(), saved);

        // Repair only this disposable peer, never its saved settings or authority.
        std::fs::write(root.path().join("repaired"), b"test fixture ready").unwrap();
        manual_action(&mut rt, "integrations-refresh");
        until(&mut rt, |rt| rt.find("integrations-loading").is_none());
        assert_eq!(events(&wire), failed_events, "fixture repair retried Start");
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        manual_action_geometry(&mut rt, &start, "Start agent session…", size);
        manual_action(&mut rt, &start);
        assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
        assert_eq!(
            events(&wire),
            failed_events,
            "retry review launched the agent"
        );
        manual_action_geometry(
            &mut rt,
            "integration-confirm-accept",
            "Start integration",
            size,
        );
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            rt.find("integrations-loading").is_none()
                && run(handle.acp_sessions()).unwrap().iter().any(|session| {
                    session.peer == PEER && value(rt, "acp-session-id") == session.id
                })
        });
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        let id = &sessions[0].id;
        assert_eq!(sessions[0].peer, PEER);
        assert_ne!(
            id, REMOTE,
            "remote identity replaced the local session handle"
        );
        assert_ne!(id, SESSION);
        assert_eq!(value(&rt, "acp-session-id"), *id);
        assert_eq!(value(&rt, "acp-prompt-text"), PROMPT);
        assert!(node(&rt.accessibility_json(), "integration-error").is_none());
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Integration started for this app session.")
        );
        assert_eq!(std::fs::read(&registry).unwrap(), saved);
        let successful_events = events(&wire);
        let retry = failed_events.len();
        assert_eq!(successful_events.len(), retry + 3);
        assert_eq!(&successful_events[..retry], failed_events.as_slice());
        assert_eq!(successful_events[retry]["event"], "launch");
        assert_eq!(successful_events[retry]["repaired"], true);
        assert_eq!(successful_events[retry + 1]["event"], "request");
        assert_eq!(successful_events[retry + 1]["method"], "initialize");
        assert_eq!(successful_events[retry + 2]["event"], "request");
        assert_eq!(successful_events[retry + 2]["method"], "session/new");
        assert_ne!(successful_events[0]["pid"], successful_events[retry]["pid"]);
        let select = format!("acp-select-{id}");
        let stop = format!("acp-stop-{id}");
        let card = rt
            .elements()
            .iter()
            .find_map(|element| {
                element.key.as_ref().filter(|key| {
                    !element.exiting
                        && !element.flying
                        && key.starts_with("acp-session-")
                        && key.ends_with(id.as_str())
                })
            })
            .unwrap()
            .clone();
        rt.update(|_, tx| tx.scroll_into_view(&card));
        rt.frame(DT);
        manual_action_geometry(&mut rt, &select, "Use this session", size);
        manual_action_geometry(&mut rt, &stop, "Force stop agent", size);
        let session_label = format!("{PEER} · {id}");
        let elements = rt.elements();
        let line = elements
            .iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.text.as_deref() == Some(session_label.as_str())
            })
            .unwrap();
        assert!((line.scale - 1.0).abs() < 0.001 && !line.text_cut && !line.truncate);
        let [width, height] = line.text_size.unwrap();
        assert!(width > 0.0 && height > 0.0);
        assert!(width <= line.visible[2] + 0.5 && height <= line.visible[3] + 0.5);
        let [x, y, visible_width, visible_height] = line.visible;
        assert!(x >= 0.0 && y >= 0.0);
        assert!(x + visible_width <= size.0 + 0.5 && y + visible_height <= size.1 + 0.5);
        let font = line.text_style.as_ref().unwrap().size;
        assert!(font.is_finite() && font > 0.0);
        if label == "desktop" {
            session_font = Some(font);
        } else {
            assert_eq!(Some(font), session_font, "phone session text was shrunk");
        }
        capture(
            &mut rt,
            root.path(),
            &format!("{capture_prefix}-{label}-retry-success"),
        );

        manual_action(&mut rt, &stop);
        until(&mut rt, |rt| {
            rt.find("integrations-loading").is_none()
                && run(handle.acp_sessions()).unwrap().is_empty()
        });
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        for event in successful_events
            .iter()
            .filter(|event| event["event"] == "launch")
        {
            reaped(&mut rt, root.path(), event["pid"].as_u64().unwrap());
        }
        assert_eq!(events(&wire), successful_events);
        if let Some(directory) = std::env::var_os("ANIMA_TC39_CAPTURE_DIR") {
            std::fs::create_dir_all(&directory).unwrap();
            // Wire records are potentially private fixture artifacts, never UI data.
            std::fs::copy(
                &wire,
                std::path::PathBuf::from(directory).join(format!(
                    "{capture_prefix}-{label}-private-agent-events.jsonl"
                )),
            )
            .unwrap();
        }
        let ownership = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(paths.data.join("anima.lock"))
            .unwrap();
        assert!(matches!(
            ownership.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(handle);
        rt.request_quit(rune::QuitReason::User);
        until(&mut rt, |rt| {
            assert!(
                rt.find("retry-close").is_none(),
                "Start test could not finish profile shutdown"
            );
            if rt.state.runtime_handle().is_some() {
                return false;
            }
            match ownership.try_lock() {
                Ok(()) => true,
                Err(std::fs::TryLockError::WouldBlock) => false,
                Err(error) => panic!("Start test could not observe profile release: {error:?}"),
            }
        });
        let reopened = reopen_profile(&paths, ownership);
        drop(rt);
        assert!(run(reopened.handle().acp_sessions()).unwrap().is_empty());
        assert!(run(reopened.handle().acp_permissions()).unwrap().is_empty());
        run(reopened.shutdown()).unwrap();
    }
}

const REPLY_FIXTURE: &str = "ANIMA_RUNE_ACP_REPLY_FIXTURE";

// Re-executed by ACP UI tests. Selection mode holds a permission; completion
// mode emits real streamed chunks and successful terminal result variants.
#[test]
fn session_selection_agent() {
    use serde_json::{Value as Json, json};
    use std::io::{BufRead, Write};

    let Ok(mode) = std::env::var(REPLY_FIXTURE) else {
        return;
    };
    let permission_log = if matches!(
        mode.as_str(),
        "null-options"
            | "name-fallback"
            | "scalar-fallback"
            | "long-string-input"
            | "two-permissions"
            | "once-then-reask"
            | "null-empty-wire-ids"
    ) {
        Some(std::path::PathBuf::from(
            std::env::var_os("ANIMA_RUNE_ACP_PERMISSION_LOG").unwrap(),
        ))
    } else {
        None
    };
    let _permission_alive = permission_log.as_ref().map(|path| {
        let mut alive = std::fs::File::create(path.with_extension("alive")).unwrap();
        alive.try_lock().unwrap();
        writeln!(alive, "{}", std::process::id()).unwrap();
        alive.flush().unwrap();
        alive
    });
    let mode_log = if mode == "mode-apply" {
        Some(std::path::PathBuf::from(
            std::env::var_os("ANIMA_RUNE_ACP_MODE_LOG").unwrap(),
        ))
    } else {
        None
    };
    let _mode_alive = mode_log.as_ref().map(|path| {
        let mut alive = std::fs::File::create(path.with_extension("alive")).unwrap();
        alive.try_lock().unwrap();
        writeln!(alive, "{}", std::process::id()).unwrap();
        alive.flush().unwrap();
        alive
    });
    let completion_log = if matches!(mode.as_str(), "completion" | "active") {
        std::env::var_os("ANIMA_RUNE_ACP_COMPLETION_LOG").map(std::path::PathBuf::from)
    } else {
        None
    };
    let _completion_alive = completion_log.as_ref().map(|path| {
        let mut alive = std::fs::File::create(path.with_extension("alive")).unwrap();
        alive.try_lock().unwrap();
        writeln!(alive, "{}", std::process::id()).unwrap();
        alive.flush().unwrap();
        alive
    });
    let mut completion_requests = completion_log.as_ref().map(|path| {
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(
            log,
            "{}",
            json!({"event":"startup", "pid":std::process::id()})
        )
        .unwrap();
        log.flush().unwrap();
        log
    });
    let mut out = std::io::stdout().lock();
    writeln!(out).unwrap();
    let mut lines = std::io::stdin().lock().lines();
    while let Some(Ok(line)) = lines.next() {
        let request: Json = serde_json::from_str(&line).unwrap();
        if let Some(log) = completion_requests.as_mut() {
            writeln!(log, "{request}").unwrap();
            log.flush().unwrap();
        }
        let result = match request["method"].as_str() {
            Some("initialize") => json!({"protocolVersion": 1}),
            Some("session/new") if mode == "mode-apply" => {
                json!({"sessionId":"tc43-private-remote-session-71836"})
            }
            Some("session/set_mode") if mode == "mode-apply" => {
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(mode_log.as_ref().unwrap())
                    .unwrap();
                writeln!(log, "{request}").unwrap();
                log.flush().unwrap();
                let gate = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(std::env::var_os("ANIMA_RUNE_ACP_MODE_GATE").unwrap())
                    .unwrap();
                gate.lock().unwrap();
                json!({"untrusted":"tc43-private-result-field-62718"})
            }
            Some("session/prompt") if mode == "mode-apply" => {
                let ask = json!({"jsonrpc":"2.0", "id":943, "method":"session/request_permission", "params":{
                    "sessionId":request["params"]["sessionId"],
                    "toolCall":{"title":"After mode change", "rawInput":{
                        "body":"tc43-private-tool-input-82946",
                        "configuration":std::env::var("ANIMA_RUNE_ACP_MODE_PRIVATE").unwrap()
                    }},
                    "options":[
                        {"optionId":"tc43-allow-once", "kind":"allow_once", "name":"Allow once"},
                        {"optionId":"tc43-reject-once", "kind":"reject_once", "name":"Reject"}
                    ]
                }});
                writeln!(out, "{ask}").unwrap();
                out.flush().unwrap();
                let Some(Ok(answer)) = lines.next() else {
                    return;
                };
                let answer: Json = serde_json::from_str(&answer).unwrap();
                let mut log = std::fs::OpenOptions::new()
                    .append(true)
                    .open(mode_log.as_ref().unwrap())
                    .unwrap();
                writeln!(log, "{answer}").unwrap();
                log.flush().unwrap();
                let update = json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                    "sessionId":request["params"]["sessionId"],
                    "update":{"sessionUpdate":"agent_message_chunk", "content":{
                        "type":"text", "text":"The same session remains usable after its mode change."
                    }}
                }});
                writeln!(out, "{update}").unwrap();
                json!({"stopReason":"end_turn"})
            }
            Some("session/new") if mode == "null-options" => {
                json!({"sessionId": "tc42-private-remote-session-canary-76129"})
            }
            Some("session/new") if mode == "name-fallback" => {
                json!({"sessionId":"tc68-private-remote-session-38162"})
            }
            Some("session/new") if mode == "scalar-fallback" => {
                json!({"sessionId":"tc69-private-remote-session-48173"})
            }
            Some("session/new") if mode == "two-permissions" => {
                json!({"sessionId":"tc70-private-session"})
            }
            Some("session/prompt") if mode == "null-empty-wire-ids" => {
                let configuration = std::env::var("ANIMA_RUNE_ACP_PRIVATE_CANARY").unwrap();
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(permission_log.as_ref().unwrap())
                    .unwrap();
                for (id, title, prefix, input) in [
                    (
                        Json::Null,
                        "Null-id tool",
                        "tc79-null",
                        "tc79-private-input-null",
                    ),
                    (
                        json!(""),
                        "Empty-id tool",
                        "tc79-empty",
                        "tc79-private-input-empty",
                    ),
                ] {
                    let reject = format!("{prefix}-reject-once");
                    let ask = json!({"jsonrpc":"2.0", "id":id, "method":"session/request_permission", "params":{
                        "sessionId":request["params"]["sessionId"],
                        "toolCall":{"title":title, "rawInput":{
                            "body":input, "configuration":configuration
                        }},
                        "options":[
                            {"optionId":format!("{prefix}-allow-once"), "kind":"allow_once", "name":"Allow once"},
                            {"optionId":reject, "kind":"reject_once", "name":"Reject"}
                        ]
                    }});
                    writeln!(log, "{ask}").unwrap();
                    log.flush().unwrap();
                    writeln!(out, "{ask}").unwrap();
                    out.flush().unwrap();
                    let Some(Ok(answer)) = lines.next() else {
                        return;
                    };
                    let answer: Json = serde_json::from_str(&answer).unwrap();
                    writeln!(log, "{answer}").unwrap();
                    log.flush().unwrap();
                    // Whole-object equality requires the id member to be
                    // present with its original JSON type, including null.
                    // Validate before sending the next request or completion.
                    assert_eq!(
                        answer,
                        json!({"jsonrpc":"2.0", "id":id, "result":{
                            "outcome":{"outcome":"selected", "optionId":reject}
                        }})
                    );
                }
                writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                        "sessionId":request["params"]["sessionId"],
                        "update":{"sessionUpdate":"agent_message_chunk", "content":{
                            "type":"text", "text":"Both wire-id permission requests were rejected."
                        }}
                    }})
                )
                .unwrap();
                json!({"stopReason":"end_turn"})
            }
            Some("session/prompt") if mode == "once-then-reask" => {
                let configuration = std::env::var("ANIMA_RUNE_ACP_PRIVATE_CANARY").unwrap();
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(permission_log.as_ref().unwrap())
                    .unwrap();
                for (id, input, selected) in [
                    (
                        "tc78-first",
                        "tc78-private-input-first",
                        "tc78-first-allow-once",
                    ),
                    (
                        "tc78-second",
                        "tc78-private-input-second",
                        "tc78-second-reject-once",
                    ),
                ] {
                    let ask = json!({"jsonrpc":"2.0", "id":id, "method":"session/request_permission", "params":{
                        "sessionId":request["params"]["sessionId"],
                        "toolCall":{"title":"edit_file", "rawInput":{
                            "body":input, "configuration":configuration
                        }},
                        "options":[
                            {"optionId":format!("{id}-allow-once"), "kind":"allow_once", "name":"Allow once"},
                            {"optionId":format!("{id}-reject-once"), "kind":"reject_once", "name":"Reject"}
                        ]
                    }});
                    writeln!(log, "{ask}").unwrap();
                    log.flush().unwrap();
                    writeln!(out, "{ask}").unwrap();
                    out.flush().unwrap();
                    let Some(Ok(answer)) = lines.next() else {
                        return;
                    };
                    let answer: Json = serde_json::from_str(&answer).unwrap();
                    writeln!(log, "{answer}").unwrap();
                    log.flush().unwrap();
                    // Validate the first approval before emitting the re-ask,
                    // and the second denial before terminal completion.
                    assert_eq!(
                        answer,
                        json!({"jsonrpc":"2.0", "id":id, "result":{
                            "outcome":{"outcome":"selected", "optionId":selected}
                        }})
                    );
                }
                writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                        "sessionId":request["params"]["sessionId"],
                        "update":{"sessionUpdate":"agent_message_chunk", "content":{
                            "type":"text", "text":"Same-session permission decisions completed."
                        }}
                    }})
                )
                .unwrap();
                json!({"stopReason":"end_turn"})
            }
            Some("session/prompt") if mode == "two-permissions" => {
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(permission_log.as_ref().unwrap())
                    .unwrap();
                for (id, tool) in [
                    ("r1", "First reviewed tool"),
                    ("r2", "Second reviewed tool"),
                ] {
                    let ask = json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{
                        "sessionId":request["params"]["sessionId"],
                        "toolCall":{"title":tool,"rawInput":format!("tc70-private-input-{id}")},
                        "options":[{"optionId":format!("{id}-allow"),"kind":"allow_once","name":"Allow once"},
                                   {"optionId":format!("{id}-reject"),"kind":"reject_once","name":"Reject"}]
                    }});
                    writeln!(log, "{ask}").unwrap();
                    writeln!(out, "{ask}").unwrap();
                }
                log.flush().unwrap();
                out.flush().unwrap();
                for (id, option) in [("r2", "r2-reject"), ("r1", "r1-allow")] {
                    let answer: Json =
                        serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                    writeln!(log, "{answer}").unwrap();
                    log.flush().unwrap();
                    assert_eq!(
                        answer,
                        json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"selected","optionId":option}}})
                    );
                }
                writeln!(out,"{}",json!({"jsonrpc":"2.0","method":"session/update","params":{
                    "sessionId":request["params"]["sessionId"],"update":{"sessionUpdate":"agent_message_chunk",
                    "content":{"type":"text","text":"Both owned decisions completed."}}
                }})).unwrap();
                json!({"stopReason":"end_turn"})
            }
            Some("session/new") => json!({"sessionId": "external-id"}),
            Some("session/prompt")
                if matches!(
                    mode.as_str(),
                    "name-fallback" | "scalar-fallback" | "long-string-input"
                ) =>
            {
                let scalar = mode == "scalar-fallback";
                let long = mode == "long-string-input";
                let request_id = if scalar {
                    969
                } else if long {
                    976
                } else {
                    968
                };
                let reject = if scalar {
                    "tc69-reject-once"
                } else if long {
                    "tc76-reject-once"
                } else {
                    "tc68-reject-once"
                };
                let allow = if scalar {
                    "tc69-allow-once"
                } else if long {
                    "tc76-allow-once"
                } else {
                    "tc68-allow-once"
                };
                let completion = if scalar {
                    "Owned scalar permission request rejected."
                } else if long {
                    "Owned long-string permission request rejected."
                } else {
                    "Owned permission request rejected."
                };
                let tool_call = if scalar {
                    json!("weird")
                } else if long {
                    json!({"title":"t", "rawInput":"a".repeat(600)})
                } else {
                    json!({"title":"", "name":"run_cmd", "kind":"", "rawInput":{
                        "body":"tc68-private-raw-input-canary",
                        "configuration":std::env::var("ANIMA_RUNE_ACP_PRIVATE_CANARY").unwrap()
                    }})
                };
                let mut responses = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(permission_log.as_ref().unwrap())
                    .unwrap();
                if long {
                    writeln!(
                        responses,
                        "{}",
                        json!({
                            "event":"configuration",
                            "value":std::env::var("ANIMA_RUNE_ACP_PRIVATE_CANARY").unwrap()
                        })
                    )
                    .unwrap();
                }
                let ask = json!({"jsonrpc":"2.0", "id":request_id, "method":"session/request_permission", "params":{
                    "sessionId":request["params"]["sessionId"],
                    "toolCall":tool_call,
                    "options":[
                        {"optionId":allow, "kind":"allow_once", "name":"Allow once"},
                        {"optionId":reject, "kind":"reject_once", "name":"Reject"}
                    ]
                }});
                writeln!(responses, "{ask}").unwrap();
                responses.flush().unwrap();
                writeln!(out, "{ask}").unwrap();
                out.flush().unwrap();
                let Some(Ok(answer)) = lines.next() else {
                    return;
                };
                let answer: Json = serde_json::from_str(&answer).unwrap();
                writeln!(responses, "{answer}").unwrap();
                responses.flush().unwrap();
                assert_eq!(
                    answer,
                    json!({"jsonrpc":"2.0", "id":request_id, "result":{
                        "outcome":{"outcome":"selected", "optionId":reject}
                    }})
                );
                let update = json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                    "sessionId":request["params"]["sessionId"],
                    "update":{"sessionUpdate":"agent_message_chunk", "content":{
                        "type":"text", "text":completion
                    }}
                }});
                writeln!(out, "{update}").unwrap();
                json!({"stopReason":"end_turn"})
            }
            Some("session/prompt") if mode == "null-options" => {
                let mut responses = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(permission_log.as_ref().unwrap())
                    .unwrap();
                for (id, title, options) in [
                    (409, "edit_file", json!(null)),
                    (
                        410,
                        "next_edit",
                        json!([
                            {"optionId":"tc42-permanent-option", "kind":"allow_always", "name":"Allow always"},
                            {"optionId":"tc42-once-option", "kind":"allow_once", "name":"Allow once"},
                            {"optionId":"tc42-reject-option", "kind":"reject_once", "name":"Reject"}
                        ]),
                    ),
                ] {
                    let ask = json!({"jsonrpc":"2.0", "id":id, "method":"session/request_permission", "params":{
                        "sessionId":request["params"]["sessionId"],
                        "toolCall":{"title":title, "kind":"edit", "rawInput":{
                            "path":"tc42-private-raw-input-canary-50438",
                            "configuration":std::env::var("ANIMA_RUNE_ACP_PRIVATE_CANARY").unwrap()
                        }},
                        "options":options
                    }});
                    writeln!(out, "{ask}").unwrap();
                    out.flush().unwrap();
                    let Some(Ok(answer)) = lines.next() else {
                        return;
                    };
                    let answer: Json = serde_json::from_str(&answer).unwrap();
                    writeln!(responses, "{answer}").unwrap();
                    responses.flush().unwrap();
                }
                let update = json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                    "sessionId":request["params"]["sessionId"],
                    "update":{"sessionUpdate":"agent_message_chunk",
                        "content":{"type":"text", "text":"Permission choices completed."}}
                }});
                writeln!(out, "{update}").unwrap();
                json!({"stopReason":"end_turn"})
            }
            Some("session/prompt") if mode == "completion" => {
                let variant = request["params"]["prompt"][0]["text"].as_str().unwrap();
                if variant == "tc55-prompt-error" {
                    writeln!(
                        out,
                        "{}",
                        json!({"jsonrpc":"2.0", "id":request["id"], "error":{
                            "code":-32000,
                            "message":"tc55-private-prompt-error-message-58137",
                            "data":{"detail":"tc55-private-prompt-error-data-69428"}
                        }})
                    )
                    .unwrap();
                    out.flush().unwrap();
                    continue;
                }
                let streamed = match variant {
                    "text" => "Actual answer wins.".to_owned(),
                    "long-text" => prompt_long_output(),
                    _ => String::new(),
                };
                if !streamed.is_empty() {
                    writeln!(out, "{}", json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                        "sessionId":"external-id", "update":{"sessionUpdate":"agent_message_chunk",
                            "content":{"type":"text", "text":streamed}}
                    }})).unwrap();
                }
                match variant {
                    "reason-only" => json!({"stopReason":"cancelled"}),
                    "max_turns" => json!({"stopReason":"max_turns"}),
                    "text" | "long-text" => {
                        json!({"stopReason":"tc40-unselected-stop-reason-62419", "untrusted":"tc40-untrusted-terminal-field-83726"})
                    }
                    "long-reason" => json!({"stopReason":prompt_long_output()}),
                    _ => json!({}),
                }
            }
            Some("session/prompt") => {
                let ask = json!({"jsonrpc":"2.0", "id":409, "method":"session/request_permission", "params":{
                    "sessionId":"external-id", "toolCall":{"title":"Edit"},
                    "options":[{"optionId":"no", "kind":"reject_once"}]
                }});
                writeln!(out, "{ask}").unwrap();
                out.flush().unwrap();
                let answer = lines.next().expect("permission response").unwrap();
                let mut choice: Json = serde_json::from_str(&answer).unwrap();
                if let Some(log) = completion_requests.as_mut() {
                    writeln!(log, "{choice}").unwrap();
                    log.flush().unwrap();
                }
                let cancelled = choice["method"] == "session/cancel";
                if cancelled {
                    assert_eq!(
                        choice,
                        json!({"jsonrpc":"2.0", "method":"session/cancel",
                        "params":{"sessionId":"external-id"}})
                    );
                    let answer = lines
                        .next()
                        .expect("cancelled permission response")
                        .unwrap();
                    choice = serde_json::from_str(&answer).unwrap();
                    if let Some(log) = completion_requests.as_mut() {
                        writeln!(log, "{choice}").unwrap();
                        log.flush().unwrap();
                    }
                }
                assert_eq!(
                    choice,
                    json!({"jsonrpc":"2.0", "id":409, "result":{
                        "outcome":{"outcome":"selected", "optionId":"no"}
                    }})
                );
                if cancelled {
                    json!({"stopReason":"cancelled"})
                } else {
                    let update = json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                        "sessionId":"external-id", "update":{"sessionUpdate":"agent_message_chunk",
                            "content":{"type":"text", "text":"Private reply for the first agent only."}}
                    }});
                    writeln!(out, "{update}").unwrap();
                    json!({"stopReason":"end_turn"})
                }
            }
            _ => continue,
        };
        let reply = json!({"jsonrpc":"2.0", "id":request["id"], "result":result});
        writeln!(out, "{reply}").unwrap();
        out.flush().unwrap();
    }
}

fn prompt_long_output() -> String {
    format!("{}END-OF-ANSWER", "UnbrokenAgentResult".repeat(100))
}

fn prompt_result_app(size: (f32, f32)) -> (tempfile::TempDir, Runtime<State>, Vec<String>) {
    let root = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    for name in ["result-agent", "other-agent"] {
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
            env: Some([(REPLY_FIXTURE.into(), "completion".into())].into()),
            ..AcpEdit::default()
        }))
        .unwrap();
    }
    let mut rt = test_app_with_runtime("integrations", size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    rt.frame(0.0);
    manual_action(&mut rt, "integrations-acp");
    until(&mut rt, |rt| {
        rt.find("acp-start-result-agent").is_some() && rt.find("integrations-loading").is_none()
    });
    let mut ids = Vec::new();
    for name in ["result-agent", "other-agent"] {
        let key = format!("acp-start-{name}");
        manual_action_geometry(&mut rt, &key, "Start agent session…", size);
        manual_action(&mut rt, &key);
        assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
        manual_action_geometry(
            &mut rt,
            "integration-confirm-accept",
            "Start integration",
            size,
        );
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            rt.find("integrations-loading").is_none()
                && !value(rt, "acp-session-id").is_empty()
                && !ids.contains(&value(rt, "acp-session-id"))
                && rt
                    .find(&format!("acp-select-{}", value(rt, "acp-session-id")))
                    .is_some()
        });
        ids.push(value(&rt, "acp-session-id"));
    }
    assert_ne!(
        ids[0], ids[1],
        "colliding remote IDs must retain distinct local owners"
    );
    manual_action(&mut rt, &format!("acp-select-{}", ids[0]));
    (root, rt, ids)
}

fn prompt_result_finished(rt: &mut Runtime<State>) {
    until(rt, |rt| {
        rt.find("acp-cancel").is_none()
            && rt.find("integrations-loading").is_none()
            && rt.elements().iter().any(|element| {
                !element.exiting
                    && !element.flying
                    && !element.disabled
                    && element.key.as_deref() == Some("acp-prompt")
            })
    });
}

fn prompt_result_stop(rt: &mut Runtime<State>, ids: &[String]) {
    for id in ids {
        manual_action(rt, &format!("acp-stop-{id}"));
        until(rt, |rt| {
            rt.find("integrations-loading").is_none()
                && rt.find(&format!("acp-select-{id}")).is_none()
        });
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_saved_arguments_and_prompt_policy_preserve_reply_text_precedence() {
    use std::io::Read;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::path::Path;

    const PEER: &str = "run-contract-agent";
    const ANSWER: &str = "Private reply for the first agent only.";
    const PRIVATE_ENVIRONMENT: &str = "tc75-private-environment-85319";

    fn complete_log(path: &Path) -> Option<String> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => panic!("could not read owned ACP log: {error}"),
        };
        let mut text = String::new();
        file.take(16 * 1024 + 1).read_to_string(&mut text).unwrap();
        assert!(text.len() <= 16 * 1024, "owned ACP log exceeded its bound");
        text.ends_with('\n').then_some(text)
    }

    fn events(path: &Path) -> Option<Vec<Json>> {
        complete_log(path).map(|text| {
            text.lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        })
    }

    fn private(rt: &Runtime<State>, root: &Path, program: &Path) {
        let accessible = rt.accessibility_json().to_string();
        let elements = rt.elements();
        for forbidden in [
            root.to_str().unwrap(),
            program.to_str().unwrap(),
            "/bin/sh",
            "external-id",
            REPLY_FIXTURE,
            "ANIMA_RUNE_ACP_COMPLETION_LOG",
            "ANIMA_RUNE_TC75_",
            PRIVATE_ENVIRONMENT,
        ] {
            assert!(
                !accessible.contains(forbidden),
                "private launch configuration reached accessibility"
            );
            assert!(
                !elements
                    .iter()
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(forbidden)),
                "private launch configuration reached rendered text"
            );
        }
    }

    fn readable(rt: &mut Runtime<State>, key: &str, expected: &str) {
        rt.update(|_, tx| tx.scroll_into_view(key));
        rt.frame(DT);
        rt.settle_all();
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, key)
                .unwrap()
                .to_string()
                .contains(&json!(expected).to_string())
        );
        let elements = rt.elements();
        let index = elements
            .iter()
            .position(|element| {
                !element.exiting && !element.flying && element.key.as_deref() == Some(key)
            })
            .unwrap();
        let line = elements
            .iter()
            .enumerate()
            .find(|(position, element)| {
                !element.exiting
                    && !element.flying
                    && element.text.as_deref() == Some(expected)
                    && (*position == index
                        || std::iter::successors(element.parent, |parent| elements[*parent].parent)
                            .any(|parent| parent == index))
            })
            .unwrap()
            .1;
        assert!((line.scale - 1.0).abs() < 0.001 && !line.text_cut && !line.truncate);
        let [width, height] = line.text_size.unwrap();
        let x = line.rect[0] + line.inset[0];
        let y = line.rect[1] + line.inset[1];
        assert!(width > 0.0 && height > 0.0);
        assert!(x >= line.visible[0].max(0.0) - 0.5);
        assert!(y >= line.visible[1].max(0.0) - 0.5);
        assert!(x + width <= (line.visible[0] + line.visible[2]).min(SIZE.0) + 0.5);
        assert!(y + height <= (line.visible[1] + line.visible[3]).min(SIZE.1) + 0.5);
    }

    fn reaped(alive: &Path) {
        let lifetime = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(alive)
            .unwrap();
        lifetime
            .try_lock()
            .expect("Run-contract test retained its owned child");
        let pid = complete_log(alive).unwrap().trim().parse::<u32>().unwrap();
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "Run-contract child was not reaped"
        );
    }

    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    let program = std::env::current_exe().unwrap();
    let launcher = root.path().join("tc75-private launcher's script.sh");
    let argv = root.path().join("tc75-private launcher's argv.log");
    let wire = root.path().join("tc75-private-requests.jsonl");
    let alive = wire.with_extension("alive");
    // The script is a separate /bin/sh bootstrap argument, not shell source or
    // part of the authored argument pair. Quoting also preserves its own path.
    std::fs::write(
        &launcher,
        r#"#!/bin/sh
set -eu
printf '%s\n' "$0" "$#" "$@" "$$" "$ANIMA_RUNE_TC75_PRIVATE" > "$ANIMA_RUNE_TC75_ARGV_LOG"
exec "$ANIMA_RUNE_TC75_PROGRAM" --exact session_selection_agent --nocapture --quiet
"#,
    )
    .unwrap();
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert!(matches!(
        ownership.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    let mut terminal_frames = None;
    let exercised = catch_unwind(AssertUnwindSafe(|| {
        rt.frame(0.0);
        until(&mut rt, |rt| {
            rt.state.runtime_handle().is_some() && rt.find("integrations-loading").is_none()
        });
        manual_action(&mut rt, "integrations-acp");
        until(&mut rt, |rt| {
            rt.find("acp-empty").is_some() && rt.find("integrations-loading").is_none()
        });
        manual_action(&mut rt, "acp-add");
        let arguments = format!("{}\n--a\nb", launcher.to_str().unwrap());
        let environment = format!(
            "{REPLY_FIXTURE}=active\nANIMA_RUNE_ACP_COMPLETION_LOG={}\nANIMA_RUNE_TC75_PROGRAM={}\nANIMA_RUNE_TC75_ARGV_LOG={}\nANIMA_RUNE_TC75_PRIVATE={PRIVATE_ENVIRONMENT}",
            wire.to_str().unwrap(),
            program.to_str().unwrap(),
            argv.to_str().unwrap(),
        );
        for (key, text) in [
            ("integration-name", PEER),
            ("integration-command", "/bin/sh"),
            ("integration-args", arguments.as_str()),
            ("integration-env", environment.as_str()),
        ] {
            rt.update(|_, tx| tx.scroll_into_view(key));
            rt.frame(DT);
            type_into(&mut rt, key, text);
            if key == "integration-name" {
                assert_eq!(value(&rt, key), text);
            } else {
                // Secure inputs conceal their accessible value. Save and the
                // child-observed records below prove the authored contents.
                assert!(discord_flag(&rt.accessibility_json(), key, "focused"));
            }
        }
        manual_action(&mut rt, "integration-enabled");
        manual_action(&mut rt, "integration-save");
        let start = format!("acp-start-{PEER}");
        until(&mut rt, |rt| {
            rt.find("integration-editor").is_none()
                && rt.find(&start).is_some()
                && rt.find("integrations-loading").is_none()
        });
        rt.settle_all();
        rt.frame(0.0);
        let saved: Json =
            serde_json::from_slice(&std::fs::read(paths.data.join("acp.json")).unwrap()).unwrap();
        let configuration = &saved["agents"][PEER];
        assert_eq!(configuration["command"], "/bin/sh");
        assert_eq!(
            configuration["args"],
            json!([launcher.to_str().unwrap(), "--a", "b"])
        );
        assert_eq!(configuration["permissionPolicy"], "prompt");
        assert_eq!(
            configuration["env"]["ANIMA_RUNE_TC75_PRIVATE"],
            PRIVATE_ENVIRONMENT
        );
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(!argv.exists() && !wire.exists() && !alive.exists());
        private(&rt, root.path(), &program);
        manual_action(&mut rt, &start);
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, "integration-confirmation")
                .unwrap()
                .to_string()
                .contains(PEER)
        );
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(!argv.exists() && !wire.exists() && !alive.exists());
        private(&rt, root.path(), &program);
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            !value(rt, "acp-session-id").is_empty()
                && rt.find("integrations-loading").is_none()
                && complete_log(&argv).is_some()
                && events(&wire).is_some_and(|frames| frames.len() == 3)
        });
        let id = value(&rt, "acp-session-id");
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, id);
        assert_eq!(sessions[0].peer, PEER);
        assert!(!sessions[0].busy);
        assert_ne!(id, "external-id");
        assert!(rt.find(&format!("acp-select-{id}")).is_some());
        let initial = events(&wire).unwrap();
        assert_eq!(initial[0]["event"], "startup");
        assert_eq!(initial[1]["method"], "initialize");
        assert_eq!(initial[2]["method"], "session/new");
        let launched = complete_log(&argv).unwrap();
        let recorded: Vec<_> = launched.lines().collect();
        assert_eq!(recorded.len(), 6);
        assert_eq!(recorded[0], launcher.to_str().unwrap());
        assert_eq!(recorded[1], "2");
        assert_eq!(&recorded[2..4], &["--a", "b"]);
        let pid = recorded[4].parse::<u32>().unwrap();
        assert_eq!(initial[0]["pid"].as_u64(), Some(u64::from(pid)));
        assert_eq!(recorded[5], PRIVATE_ENVIRONMENT);
        assert_eq!(complete_log(&alive).unwrap(), format!("{pid}\n"));
        let lifetime = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&alive)
            .unwrap();
        assert!(matches!(
            lifetime.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(lifetime);

        rt.update(|_, tx| tx.scroll_into_view("acp-prompt-text"));
        rt.frame(DT);
        type_into(&mut rt, "acp-prompt-text", "hi");
        assert_eq!(value(&rt, "acp-prompt-text"), "hi");
        manual_action(&mut rt, "acp-prompt");
        until(&mut rt, |rt| {
            let permissions = run(handle.acp_permissions()).unwrap();
            permissions.len() == 1
                && rt
                    .find(&format!("permission-{}", permissions[0].id))
                    .is_some()
                && events(&wire).is_some_and(|frames| frames.len() >= 4)
        });
        let permissions = run(handle.acp_permissions()).unwrap();
        assert_eq!(permissions.len(), 1);
        let permission = &permissions[0];
        assert_eq!(permission.session_id, id);
        assert_eq!(permission.tool, "Edit");
        assert!(!permission.can_allow_once);
        let card = format!("permission-{}", permission.id);
        let reject = format!("permission-reject-{}", permission.id);
        readable(&mut rt, &card, &format!("Agent: {PEER}"));
        readable(&mut rt, &card, &format!("Session {id} · Edit"));
        let tree = rt.accessibility_json();
        assert_eq!(value(&rt, "acp-session-id"), id);
        assert!(node(&tree, "acp-answer").is_none());
        assert!(discord_flag(
            &tree,
            &format!("permission-allow-{}", permission.id),
            "disabled"
        ));
        assert!(!discord_flag(&tree, &reject, "disabled"));
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, id);
        assert!(sessions[0].busy);
        let pending = events(&wire).unwrap();
        assert_eq!(
            pending.len(),
            4,
            "permission was answered before public Reject"
        );
        assert_eq!(pending[3]["method"], "session/prompt");
        assert_eq!(
            pending[3]["params"],
            json!({"sessionId":"external-id", "prompt":[{"type":"text", "text":"hi"}]})
        );
        assert_eq!(&pending[..3], initial.as_slice());
        private(&rt, root.path(), &program);
        manual_action(&mut rt, &reject);
        until(&mut rt, |rt| {
            rt.find("acp-answer").is_some()
                && rt.find(&card).is_none()
                && run(handle.acp_permissions()).unwrap().is_empty()
                && events(&wire).is_some_and(|frames| frames.len() >= 5)
        });
        prompt_result_finished(&mut rt);
        let finished = events(&wire).unwrap();
        assert_eq!(finished.len(), 5);
        assert_eq!(&finished[..4], pending.as_slice());
        // The unchanged active fixture validates this denial before streaming
        // ANSWER and ending with stopReason=end_turn; Reject alone is not success.
        assert_eq!(
            finished[4],
            json!({"jsonrpc":"2.0", "id":409, "result":{
                "outcome":{"outcome":"selected", "optionId":"no"}
            }})
        );
        readable(&mut rt, "acp-answer", ANSWER);
        let tree = rt.accessibility_json();
        assert!(
            !node(&tree, "acp-answer")
                .unwrap()
                .to_string()
                .contains("end_turn")
        );
        assert!(node(&tree, "integration-error").is_none());
        assert!(node(&tree, &card).is_none());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert_eq!(value(&rt, "acp-session-id"), id);
        assert_eq!(value(&rt, "acp-prompt-text"), "hi");
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, id);
        assert_eq!(sessions[0].peer, PEER);
        assert!(!sessions[0].busy);
        assert_eq!(complete_log(&argv).unwrap(), launched);
        private(&rt, root.path(), &program);
        terminal_frames = Some(finished);
    }));

    let stopped = catch_unwind(AssertUnwindSafe(|| {
        for session in run(handle.acp_sessions()).unwrap() {
            run(handle.acp_stop(&session.id)).unwrap();
        }
        until(&mut rt, |rt| {
            run(handle.acp_sessions()).unwrap().is_empty()
                && run(handle.acp_permissions()).unwrap().is_empty()
                && rt.find("acp-cancel").is_none()
                && rt.find("integrations-loading").is_none()
        });
        if alive.exists() {
            reaped(&alive);
        }
    }));
    drop(handle);
    rt.request_quit(rune::QuitReason::User);
    until(&mut rt, |rt| {
        assert!(
            rt.find("retry-close").is_none(),
            "Run-contract test could not finish shutdown"
        );
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(error) => panic!("Run-contract test could not observe profile release: {error:?}"),
        }
    });
    let reopened = reopen_profile(&paths, ownership);
    drop(rt);
    let reopened_handle = reopened.handle();
    let sessions = run(reopened_handle.acp_sessions());
    let permissions = run(reopened_handle.acp_permissions());
    drop(reopened_handle);
    let shutdown = run(reopened.shutdown());
    // Cleanup still runs after an exercise failure, but no child markers are
    // required until the exercise has actually established a completed launch.
    for result in [exercised, stopped] {
        if let Err(error) = result {
            resume_unwind(error);
        }
    }
    shutdown.unwrap();
    assert!(sessions.unwrap().is_empty());
    assert!(permissions.unwrap().is_empty());
    reaped(&alive);
    let final_frames = events(&wire).unwrap();
    assert_eq!(Some(&final_frames), terminal_frames.as_ref());
    for (field, expected) in [
        ("event", "startup"),
        ("method", "initialize"),
        ("method", "session/new"),
        ("method", "session/prompt"),
    ] {
        assert_eq!(
            final_frames
                .iter()
                .filter(|frame| frame[field] == expected)
                .count(),
            1
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_selected_live_session_blank_prompt_is_local_and_correctable_on_desktop_and_phone() {
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::path::Path;

    const PEER: &str = "blank-prompt-agent";
    const ERROR: &str = "Enter a prompt first.";
    const ANSWER: &str = "Actual answer wins.";

    fn events(path: &Path) -> Vec<Json> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn write_prompt(rt: &mut Runtime<State>, raw: &str) {
        rt.update(|_, tx| {
            tx.scroll_into_view("acp-prompt-text");
            tx.focus("acp-prompt-text", true);
        });
        rt.frame(DT);
        let tree = rt.accessibility_json();
        assert!(discord_flag(
            node(&tree, "acp-prompt-text").expect("prompt editor is absent"),
            "input",
            "focused"
        ));
        rt.key(KeyEvent::from(Key::Command('a')));
        rt.frame(DT);
        rt.key(KeyEvent::from(Key::Backspace));
        rt.frame(DT);
        assert!(node(&rt.accessibility_json(), "acp-prompt-text").is_some());
        assert_eq!(value(rt, "acp-prompt-text"), "");
        if !raw.is_empty() {
            rt.key(KeyEvent::from(Key::Text(raw.to_owned())));
            rt.frame(DT);
        }
        assert!(node(&rt.accessibility_json(), "acp-prompt-text").is_some());
        assert_eq!(value(rt, "acp-prompt-text"), raw);
    }

    fn idle(rt: &Runtime<State>, handle: &anima_runtime::RuntimeHandle, id: &str, draft: &str) {
        let tree = rt.accessibility_json();
        assert!(node(&tree, "acp-session-id").is_some());
        assert!(node(&tree, "acp-prompt-text").is_some());
        assert_eq!(value(rt, "acp-session-id"), id);
        assert_eq!(value(rt, "acp-prompt-text"), draft);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, id);
        assert!(!sessions[0].busy);
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert!(rt.find("acp-cancel").is_none());
        assert!(rt.find("integrations-loading").is_none());
        assert!(!discord_flag(&tree, "acp-prompt", "disabled"));
        assert!(rt.find(&format!("acp-select-{id}")).is_some());
    }

    fn controls(rt: &mut Runtime<State>, size: (f32, f32)) {
        manual_action_geometry(rt, "acp-prompt", "Prompt session", size);
        let field = rt
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some("acp-prompt-text")
            })
            .unwrap();
        assert!(!field.disabled && (field.scale - 1.0).abs() < 0.001);
        assert!(field.visible[2] >= 48.0 && field.visible[3] >= 48.0);
        for (visible, raw) in field.visible.into_iter().zip(field.rect) {
            assert!((visible - raw).abs() < 0.5, "prompt editor is clipped");
        }
        let [x, y, width, height] = field.visible;
        assert!(x >= 0.0 && y >= 0.0 && x + width <= size.0 + 0.5 && y + height <= size.1 + 0.5);
    }

    fn readable(rt: &mut Runtime<State>, key: &str, expected: &str, size: (f32, f32)) -> f32 {
        let font = manual_feedback_geometry(rt, expected, size);
        rt.update(|_, tx| tx.scroll_into_view(key));
        rt.frame(DT);
        rt.settle_all();
        rt.frame(0.0);
        let line = rt
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting && !element.flying && element.key.as_deref() == Some(key)
            })
            .unwrap();
        assert_eq!(line.text.as_deref(), Some(expected));
        assert!((line.scale - 1.0).abs() < 0.001 && !line.text_cut && !line.truncate);
        let [width, height] = line.text_size.unwrap();
        let x = line.rect[0] + line.inset[0];
        let y = line.rect[1] + line.inset[1];
        assert!(width > 0.0 && height > 0.0);
        assert!(x >= line.visible[0].max(0.0) - 0.5);
        assert!(y >= line.visible[1].max(0.0) - 0.5);
        assert!(x + width <= (line.visible[0] + line.visible[2]).min(size.0) + 0.5);
        assert!(y + height <= (line.visible[1] + line.visible[3]).min(size.1) + 0.5);
        font
    }

    fn capture(rt: &mut Runtime<State>, root: &Path, command: &str, name: &str) {
        let private = [
            "tc51-private-",
            root.to_str().unwrap(),
            command,
            "external-id",
            "ANIMA_RUNE_ACP_COMPLETION_LOG",
            "ANIMA_RUNE_TC51_PRIVATE",
            "tc40-unselected-stop-reason-62419",
            "tc40-untrusted-terminal-field-83726",
        ];
        let accessible = rt.accessibility_json().to_string();
        let elements = rt.elements();
        for value in private {
            assert!(
                !accessible.contains(value),
                "private agent data reached accessibility"
            );
            assert!(
                !elements
                    .iter()
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(value)),
                "private agent data reached rendered text"
            );
        }
        manual_capture(rt, name);
        if let Some(directory) = std::env::var_os("ANIMA_TC39_CAPTURE_DIR") {
            let captured = std::fs::read_to_string(
                std::path::PathBuf::from(directory).join(format!("{name}.json")),
            )
            .unwrap();
            for value in private {
                assert!(
                    !captured.contains(value),
                    "private agent data reached capture"
                );
            }
        }
    }

    fn one_valid_prompt(frames: &[Json]) {
        let mut prompts = frames
            .iter()
            .filter(|frame| frame["method"] == "session/prompt");
        let prompt = prompts
            .next()
            .expect("corrected prompt did not reach the agent");
        assert!(
            prompts.next().is_none(),
            "a blank or duplicate prompt reached the agent"
        );
        assert_eq!(prompt["params"]["sessionId"], "external-id");
        assert_eq!(
            prompt["params"]["prompt"],
            serde_json::json!([{"type": "text", "text": "text"}])
        );
    }

    fn reaped(wire: &Path) {
        let alive_path = wire.with_extension("alive");
        let alive = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&alive_path)
            .unwrap();
        alive
            .try_lock()
            .expect("blank-prompt test retained its owned child");
        let pid = std::fs::read_to_string(alive_path)
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "blank-prompt child was not reaped"
        );
    }

    let mut desktop_fonts = std::collections::BTreeMap::new();
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let profile = Profile::open(paths.clone()).unwrap();
        let handle = profile.handle();
        run(handle.skip_onboarding()).unwrap();
        let wire = root.path().join("tc51-private-completion.jsonl");
        let command = std::env::current_exe()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        run(handle.save_acp(AcpEdit {
            name: PEER.into(),
            enabled: true,
            command: SecretUpdate::Set(command.clone()),
            args: Some(vec![
                "--exact".into(),
                "session_selection_agent".into(),
                "--nocapture".into(),
                "--quiet".into(),
            ]),
            env: Some(
                [
                    (REPLY_FIXTURE.into(), "completion".into()),
                    (
                        "ANIMA_RUNE_ACP_COMPLETION_LOG".into(),
                        wire.to_str().unwrap().into(),
                    ),
                    (
                        "ANIMA_RUNE_TC51_PRIVATE".into(),
                        "tc51-private-environment-83641".into(),
                    ),
                ]
                .into(),
            ),
            ..AcpEdit::default()
        }))
        .unwrap();
        let ownership = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(paths.data.join("anima.lock"))
            .unwrap();
        let mut rt = test_app_with_runtime("integrations", size, profile)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
        let exercised = catch_unwind(AssertUnwindSafe(|| {
            assert!(matches!(
                ownership.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            rt.frame(0.0);
            manual_action(&mut rt, "integrations-acp");
            let start = format!("acp-start-{PEER}");
            until(&mut rt, |rt| {
                rt.find(&start).is_some() && rt.find("integrations-loading").is_none()
            });
            manual_action_geometry(&mut rt, &start, "Start agent session…", size);
            manual_action(&mut rt, &start);
            assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
            manual_action_geometry(
                &mut rt,
                "integration-confirm-accept",
                "Start integration",
                size,
            );
            manual_action(&mut rt, "integration-confirm-accept");
            until(&mut rt, |rt| {
                rt.find("integrations-loading").is_none()
                    && !value(rt, "acp-session-id").is_empty()
                    && rt
                        .find(&format!("acp-select-{}", value(rt, "acp-session-id")))
                        .is_some()
            });
            let sessions = run(handle.acp_sessions()).unwrap();
            assert_eq!(sessions.len(), 1);
            let id = sessions[0].id.clone();
            assert_ne!(id, "external-id");
            let select = format!("acp-select-{id}");
            manual_action_geometry(&mut rt, &select, "Use this session", size);
            manual_action(&mut rt, &select);
            idle(&rt, &handle, &id, "");
            let connected = events(&wire);
            for (field, expected) in [
                ("event", "startup"),
                ("method", "initialize"),
                ("method", "session/new"),
            ] {
                assert_eq!(
                    connected
                        .iter()
                        .filter(|frame| frame[field] == expected)
                        .count(),
                    1
                );
            }
            assert!(
                !connected
                    .iter()
                    .any(|frame| frame["method"] == "session/prompt")
            );
            let alive_path = wire.with_extension("alive");
            let alive = std::fs::OpenOptions::new()
                .write(true)
                .open(&alive_path)
                .unwrap();
            assert!(matches!(
                alive.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            let pid = std::fs::read_to_string(alive_path)
                .unwrap()
                .trim()
                .parse::<u32>()
                .unwrap();
            assert_eq!(
                connected
                    .iter()
                    .find(|frame| frame["event"] == "startup")
                    .unwrap()["pid"],
                pid
            );
            assert!(Path::new(&format!("/proc/{pid}")).exists());
            drop(alive);

            write_prompt(&mut rt, "A draft that must really be cleared.");
            for (case, raw) in [
                ("empty", ""),
                ("ascii", "   "),
                ("unicode", "\u{2003}\u{3000}"),
            ] {
                write_prompt(&mut rt, raw);
                manual_action_geometry(&mut rt, "acp-prompt", "Prompt session", size);
                manual_action(&mut rt, "acp-prompt");
                let tree = rt.accessibility_json();
                assert_eq!(
                    node(&tree, "integration-error")
                        .unwrap()
                        .get("role")
                        .and_then(Value::as_str),
                    Some("alert")
                );
                idle(&rt, &handle, &id, raw);
                assert!(rt.find("acp-answer").is_none());
                assert!(
                    !events(&wire)
                        .iter()
                        .any(|frame| frame["method"] == "session/prompt")
                );
                let font = readable(&mut rt, "integration-error", ERROR, size);
                if label == "desktop" {
                    desktop_fonts.insert("blank", font);
                } else {
                    assert_eq!(font, desktop_fonts["blank"], "phone validation was shrunk");
                }
                if case == "empty" {
                    capture(
                        &mut rt,
                        root.path(),
                        &command,
                        &format!("tc51-{label}-blank-feedback"),
                    );
                }
                controls(&mut rt, size);
                assert!(node(&rt.accessibility_json(), "integration-error").is_some());
                if case == "empty" {
                    capture(
                        &mut rt,
                        root.path(),
                        &command,
                        &format!("tc51-{label}-blank-controls"),
                    );
                }
            }

            write_prompt(&mut rt, "text");
            manual_action(&mut rt, "acp-prompt");
            until(&mut rt, |rt| {
                rt.find("acp-answer").is_some() && rt.find("acp-cancel").is_none()
            });
            prompt_result_finished(&mut rt);
            idle(&rt, &handle, &id, "text");
            assert!(node(&rt.accessibility_json(), "integration-error").is_none());
            one_valid_prompt(&events(&wire));
            let font = readable(&mut rt, "acp-answer", ANSWER, size);
            if label == "desktop" {
                desktop_fonts.insert("answer", font);
            } else {
                assert_eq!(font, desktop_fonts["answer"], "phone answer was shrunk");
            }
            capture(
                &mut rt,
                root.path(),
                &command,
                &format!("tc51-{label}-corrected-result"),
            );
        }));

        // Keep the UI owner outside the caught exercise so assertion failures
        // still stop the owned child and take the real Quit/reopen barrier.
        let stopped = catch_unwind(AssertUnwindSafe(|| {
            for session in run(handle.acp_sessions()).unwrap() {
                run(handle.acp_stop(&session.id)).unwrap();
            }
            until(&mut rt, |rt| {
                run(handle.acp_sessions()).unwrap().is_empty()
                    && run(handle.acp_permissions()).unwrap().is_empty()
                    && rt.find("acp-cancel").is_none()
                    && rt.find("integrations-loading").is_none()
            });
            if wire.with_extension("alive").exists() {
                reaped(&wire);
            }
        }));
        drop(handle);
        rt.request_quit(rune::QuitReason::User);
        until(&mut rt, |rt| {
            assert!(
                rt.find("retry-close").is_none(),
                "blank-prompt test could not finish shutdown"
            );
            if rt.state.runtime_handle().is_some() {
                return false;
            }
            match ownership.try_lock() {
                Ok(()) => true,
                Err(std::fs::TryLockError::WouldBlock) => false,
                Err(error) => {
                    panic!("blank-prompt test could not observe profile release: {error:?}")
                }
            }
        });
        let reopened = reopen_profile(&paths, ownership);
        drop(rt);
        let reopened_handle = reopened.handle();
        let sessions = run(reopened_handle.acp_sessions());
        let permissions = run(reopened_handle.acp_permissions());
        drop(reopened_handle);
        let shutdown = run(reopened.shutdown());
        let final_proof = catch_unwind(AssertUnwindSafe(|| {
            shutdown.unwrap();
            assert!(sessions.unwrap().is_empty());
            assert!(permissions.unwrap().is_empty());
            reaped(&wire);
            // Read only after teardown: no unobserved late blank request may
            // hide behind the earlier connected-recorder observations.
            let final_frames = events(&wire);
            one_valid_prompt(&final_frames);
            for (field, expected) in [
                ("event", "startup"),
                ("method", "initialize"),
                ("method", "session/new"),
            ] {
                assert_eq!(
                    final_frames
                        .iter()
                        .filter(|frame| frame[field] == expected)
                        .count(),
                    1
                );
            }
        }));
        for result in [exercised, stopped, final_proof] {
            if let Err(error) = result {
                resume_unwind(error);
            }
        }
    }
}

#[test]
fn acp_prompt_session_shows_reason_or_honest_empty_completion() {
    let mut desktop_fonts = std::collections::BTreeMap::new();
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let (root, mut rt, ids) = prompt_result_app(size);
        let registry = ProfilePaths::preview(root.path())
            .unwrap()
            .data
            .join("acp.json");
        let saved = std::fs::read(&registry).unwrap();
        for (variant, expected) in [
            ("reason-only", "cancelled"),
            ("empty", ""),
            ("text", "Actual answer wins."),
            ("max_turns", "max_turns"),
        ] {
            if variant == "max_turns" {
                let tree = rt.accessibility_json();
                let previous = node(&tree, "acp-answer").unwrap().to_string();
                assert!(previous.contains("Actual answer wins."));
                assert!(!previous.contains("max_turns"));
            }
            type_into(&mut rt, "acp-prompt-text", variant);
            manual_action_geometry(&mut rt, "acp-prompt", "Prompt session", size);
            manual_action(&mut rt, "acp-prompt");
            prompt_result_finished(&mut rt);
            if !expected.is_empty() {
                let answer = rt
                    .elements()
                    .iter()
                    .find(|element| {
                        !element.exiting
                            && !element.flying
                            && element.key.as_deref() == Some("acp-answer")
                    })
                    .and_then(|element| element.text.clone());
                assert_eq!(
                    answer.as_deref(),
                    Some(expected),
                    "successful terminal output was lost for {variant}"
                );
                if variant == "max_turns" {
                    let tree = rt.accessibility_json();
                    let answer = node(&tree, "acp-answer").unwrap().to_string();
                    assert!(answer.contains(&serde_json::to_string("max_turns").unwrap()));
                    for stale in [
                        "Actual answer wins.",
                        "cancelled",
                        "Agent finished without reply text or a stop reason.",
                    ] {
                        assert!(!answer.contains(stale));
                    }
                    assert!(node(&tree, "integration-error").is_none());
                }
                let font = manual_feedback_geometry(&mut rt, expected, size);
                if label == "desktop" {
                    desktop_fonts.insert(variant.to_owned(), font);
                } else {
                    assert_eq!(
                        font, desktop_fonts[variant],
                        "phone answer was shrunk to fit"
                    );
                }
            } else {
                assert!(
                    rt.find("acp-answer").is_none(),
                    "empty output must not manufacture an answer"
                );
            }
            let notice = if expected.is_empty() {
                "Agent finished without reply text or a stop reason."
            } else {
                "Agent turn finished."
            };
            let font = manual_feedback_geometry(&mut rt, notice, size);
            let notice_key = format!("{variant}-notice");
            if label == "desktop" {
                desktop_fonts.insert(notice_key, font);
            } else {
                assert_eq!(
                    font,
                    desktop_fonts[notice_key.as_str()],
                    "phone notice was shrunk to fit"
                );
            }
            let public = rt.accessibility_json().to_string();
            assert!(
                !public.contains("Agent reply received."),
                "obsolete Agent reply received. status appeared for {variant}"
            );
            assert!(
                !public.contains("tc40-unselected-stop-reason-62419"),
                "unselected tc40-unselected-stop-reason-62419 appeared for {variant}"
            );
            assert!(
                !public.contains("tc40-untrusted-terminal-field-83726"),
                "untrusted tc40-untrusted-terminal-field-83726 appeared for {variant}"
            );
            assert!(!public.contains("The prompt was cancelled, stopped or timed out."));
            assert_eq!(value(&rt, "acp-session-id"), ids[0]);
            assert_eq!(value(&rt, "acp-prompt-text"), variant);
            assert!(rt.find(&format!("acp-select-{}", ids[1])).is_some());
            assert_eq!(std::fs::read(&registry).unwrap(), saved);
            manual_action_geometry(&mut rt, "acp-prompt", "Prompt session", size);
            manual_feedback_geometry(&mut rt, notice, size);
            manual_capture(&mut rt, &format!("tc40-{label}-{variant}"));
        }
        manual_action(&mut rt, &format!("acp-select-{}", ids[1]));
        assert!(
            rt.find("acp-answer").is_none(),
            "a completion must not relabel another session"
        );
        type_into(&mut rt, "acp-prompt-text", "tc55-prompt-error");
        manual_action(&mut rt, "acp-prompt");
        prompt_result_finished(&mut rt);
        let elements = rt.elements();
        let mut errors = elements.iter().filter(|element| {
            !element.exiting
                && !element.flying
                && element.key.as_deref() == Some("integration-error")
        });
        assert_eq!(
            errors
                .next()
                .expect("active integration-error is rendered")
                .text
                .as_deref(),
            Some(
                "The integration failed. Check that the program is installed or the service is accessible, then try again."
            )
        );
        assert!(
            errors.next().is_none(),
            "prompt failure rendered duplicate alerts"
        );
        let accessible = rt.accessibility_json().to_string();
        for value in [
            "tc55-private-prompt-error-message-58137",
            "tc55-private-prompt-error-data-69428",
        ] {
            assert!(
                !accessible.contains(value),
                "private prompt error data reached accessibility"
            );
            assert!(
                !elements
                    .iter()
                    .filter(|element| !element.exiting && !element.flying)
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(value)),
                "private prompt error data reached rendered text"
            );
        }
        prompt_result_stop(&mut rt, &ids);
    }
}

#[test]
fn acp_prompt_long_results_stay_readable_at_desktop_and_phone() {
    let expected = prompt_long_output();
    let mut desktop_fonts = std::collections::BTreeMap::new();
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let (_root, mut rt, ids) = prompt_result_app(size);
        for variant in ["long-text", "long-reason"] {
            type_into(&mut rt, "acp-prompt-text", variant);
            manual_action_geometry(&mut rt, "acp-prompt", "Prompt session", size);
            manual_action(&mut rt, "acp-prompt");
            prompt_result_finished(&mut rt);
            let font = manual_feedback_geometry(&mut rt, &expected, size);
            if label == "desktop" {
                desktop_fonts.insert(variant.to_owned(), font);
            } else {
                assert_eq!(
                    font, desktop_fonts[variant],
                    "phone answer was shrunk to fit"
                );
            }
            let notice_font = manual_feedback_geometry(&mut rt, "Agent turn finished.", size);
            let notice_key = format!("{variant}-notice");
            if label == "desktop" {
                desktop_fonts.insert(notice_key, notice_font);
            } else {
                assert_eq!(
                    notice_font,
                    desktop_fonts[notice_key.as_str()],
                    "phone notice was shrunk to fit"
                );
            }
            assert_eq!(value(&rt, "acp-session-id"), ids[0]);
            assert_eq!(value(&rt, "acp-prompt-text"), variant);
            assert!(rt.find(&format!("acp-select-{}", ids[1])).is_some());
            manual_action_geometry(&mut rt, "acp-prompt", "Prompt session", size);
            manual_feedback_geometry(&mut rt, &expected, size);
            manual_capture(&mut rt, &format!("tc40-{label}-{variant}"));
        }
        prompt_result_stop(&mut rt, &ids);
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
    released(&root.path().join("first.alive"));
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
    const CANCEL_PROMPT: &str = "Cancel this owned prompt.";

    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| {
        rt.state.runtime_handle().is_some()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    let first_wire = root.path().join("first-events.jsonl");
    let second_wire = root.path().join("second-events.jsonl");
    for (name, wire) in [("first", &first_wire), ("second", &second_wire)] {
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
            env: Some(
                [
                    (REPLY_FIXTURE.into(), "active".into()),
                    (
                        "ANIMA_RUNE_ACP_COMPLETION_LOG".into(),
                        wire.to_str().unwrap().into(),
                    ),
                ]
                .into(),
            ),
            ..AcpEdit::default()
        }))
        .unwrap();
    }
    rt.click("integrations-acp");
    until(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "acp-start-first").is_some() && node(&tree, "integrations-loading").is_none()
    });
    let tree = rt.accessibility_json();
    assert!(node(&tree, "acp-session-id").is_some());
    assert_eq!(value(&rt, "acp-session-id"), "");
    assert!(node(&tree, "integration-error").is_none());
    assert!(node(&tree, "acp-cancel").is_none());
    assert!(!rt.elements().iter().any(|element| {
        !element.exiting
            && !element.flying
            && matches!(
                element.key.as_deref(),
                Some("integration-error") | Some("acp-cancel")
            )
    }));
    rt.click("acp-start-first");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
    rt.click("integration-confirm-accept");
    until(&mut rt, |rt| {
        !value(rt, "acp-session-id").is_empty()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    let first = value(&rt, "acp-session-id");
    type_into(&mut rt, "acp-prompt-text", "Please check this.");
    manual_action(&mut rt, "acp-prompt");
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Permission requests")
    });
    rt.update(|_, tx| tx.scroll_into_view("acp-start-second"));
    rt.frame(DT);
    rt.click("acp-start-second");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
    assert_eq!(value(&rt, "acp-session-id"), first);
    let permission = run(handle.acp_permissions()).unwrap().remove(0);
    manual_action(&mut rt, &format!("permission-reject-{}", permission.id));
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Private reply for the first agent only.")
    });
    manual_action(&mut rt, "acp-start-second");
    rt.click("integration-confirm-accept");
    until(&mut rt, |rt| {
        value(rt, "acp-session-id") != first
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    let second = value(&rt, "acp-session-id");
    assert!(!second.is_empty());
    assert!(node(&rt.accessibility_json(), "acp-answer").is_none());
    manual_action(&mut rt, "acp-prompt");
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Permission requests")
    });
    let permission = run(handle.acp_permissions()).unwrap().remove(0);
    manual_action(&mut rt, &format!("permission-reject-{}", permission.id));
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "acp-answer").is_some()
    });
    type_into(&mut rt, "acp-session-id", &first);
    assert!(node(&rt.accessibility_json(), "acp-answer").is_none());
    prompt_result_finished(&mut rt);
    assert_eq!(value(&rt, "acp-session-id"), first);
    assert!(run(handle.acp_permissions()).unwrap().is_empty());
    let first_before = std::fs::read_to_string(&first_wire).unwrap();
    let second_before = std::fs::read_to_string(&second_wire).unwrap();
    type_into(&mut rt, "acp-prompt-text", CANCEL_PROMPT);
    manual_action(&mut rt, "acp-prompt");
    until(&mut rt, |rt| {
        run(handle.acp_permissions()).unwrap().len() == 1
            && rt
                .accessibility_json()
                .to_string()
                .contains("Permission requests")
            && rt.elements().iter().any(|element| {
                !element.exiting
                    && !element.flying
                    && !element.disabled
                    && element.key.as_deref() == Some("acp-cancel")
            })
    });
    assert!(
        run(handle.acp_sessions())
            .unwrap()
            .iter()
            .any(|session| { session.id == first && session.busy })
    );
    let tree = rt.accessibility_json();
    assert_eq!(value(&rt, "acp-session-id"), first);
    assert!(node(&tree, "integration-error").is_none());
    assert!(node(&tree, "acp-cancel").is_some());
    assert!(!rt.elements().iter().any(|element| {
        !element.exiting && !element.flying && element.key.as_deref() == Some("integration-error")
    }));
    manual_action(&mut rt, "acp-cancel");
    prompt_result_finished(&mut rt);
    let sessions = run(handle.acp_sessions()).unwrap();
    assert_eq!(sessions.len(), 2);
    for id in [&first, &second] {
        let session = sessions
            .iter()
            .find(|session| &session.id == id)
            .expect("owned session survived cancellation");
        assert!(!session.busy);
    }
    assert!(run(handle.acp_permissions()).unwrap().is_empty());
    assert_eq!(value(&rt, "acp-session-id"), first);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "integration-error").is_none());
    assert!(node(&tree, "acp-cancel").is_none());
    assert!(node(&tree, "acp-answer").is_none());
    assert!(!rt.elements().iter().any(|element| {
        !element.exiting
            && !element.flying
            && matches!(
                element.key.as_deref(),
                Some("integration-error") | Some("acp-cancel")
            )
    }));
    assert!(
        tree.to_string()
            .contains("\"The prompt was cancelled, stopped or timed out.\"")
    );
    manual_feedback_geometry(
        &mut rt,
        "The prompt was cancelled, stopped or timed out.",
        SIZE,
    );
    run(handle.acp_stop(&first)).unwrap();
    run(handle.acp_stop(&second)).unwrap();
    for (wire, before, cancelled) in [
        (&first_wire, first_before.as_str(), true),
        (&second_wire, second_before.as_str(), false),
    ] {
        let text = std::fs::read_to_string(wire).unwrap();
        let suffix = text
            .strip_prefix(before)
            .expect("earlier owned-agent requests changed");
        let frames: Vec<Json> = suffix
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        if cancelled {
            assert_eq!(frames.len(), 3);
            assert_eq!(frames[0]["method"], "session/prompt");
            assert_eq!(
                frames[0]["params"],
                json!({
                    "sessionId":"external-id",
                    "prompt":[{"type":"text", "text":CANCEL_PROMPT}]
                })
            );
            assert_eq!(
                frames[1],
                json!({"jsonrpc":"2.0", "method":"session/cancel",
                "params":{"sessionId":"external-id"}})
            );
            assert_eq!(
                frames[2],
                json!({"jsonrpc":"2.0", "id":409, "result":{
                    "outcome":{"outcome":"selected", "optionId":"no"}
                }})
            );
        } else {
            assert!(
                frames.is_empty(),
                "the other owned agent received cancellation input"
            );
        }
        let startup: Json = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(startup["event"], "startup");
        let alive = std::fs::OpenOptions::new()
            .write(true)
            .open(wire.with_extension("alive"))
            .unwrap();
        alive
            .try_lock()
            .expect("cancellation test retained an owned agent child");
        #[cfg(target_os = "linux")]
        {
            let pid = startup["pid"].as_u64().unwrap();
            assert!(
                !std::path::Path::new(&format!("/proc/{pid}")).exists(),
                "cancellation test child was not reaped"
            );
        }
    }
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert!(matches!(
        ownership.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(handle);
    rt.request_quit(rune::QuitReason::User);
    until(&mut rt, |rt| {
        assert!(
            rt.find("retry-close").is_none(),
            "cancellation test could not finish profile shutdown"
        );
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(error) => panic!("cancellation test could not observe profile release: {error:?}"),
        }
    });
    let reopened = reopen_profile(&paths, ownership);
    drop(rt);
    assert!(run(reopened.handle().acp_sessions()).unwrap().is_empty());
    assert!(run(reopened.handle().acp_permissions()).unwrap().is_empty());
    run(reopened.shutdown()).unwrap();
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

#[test]
fn acp_registry_read_failure_is_safe_and_retry_restores_saved_agents() {
    const FEEDBACK: &str = "Couldn’t read or save integration settings. Check the local profile and refresh to try again.";
    const PRIVATE_COMMAND: &str = "tc41-private-command-canary-62841";
    const PRIVATE_ARGUMENT: &str = "tc41-private-argument-canary-39725";
    const PRIVATE_ENVIRONMENT: &str = "tc41-private-environment-canary-84196";
    const PRIVATE_ERROR: &str = "tc41-private-registry-error-canary-75308";
    const PROMPT: &str = "Keep this unsent registry-recovery message.";
    const SESSION: &str = "tc41-unsent-session-input";

    let mut desktop_failure_font = None;
    let mut desktop_recovered_font = None;
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let registry = paths.data.join("acp.json");
        let profile = Profile::open(paths).unwrap();
        let handle = profile.handle();
        run(handle.skip_onboarding()).unwrap();
        let document = json!({"agents": {"tc41-recovered-agent": {
            "enabled": true,
            "permissionPolicy": "prompt",
            "command": PRIVATE_COMMAND,
            "args": [PRIVATE_ARGUMENT],
            "env": {"TC41_PRIVATE_TOKEN": PRIVATE_ENVIRONMENT}
        }}});
        std::fs::write(&registry, format!("{document}\n{PRIVATE_ERROR}")).unwrap();
        let mut rt = test_app_with_runtime("integrations", size, profile)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
        rt.frame(0.0);
        until(&mut rt, |rt| {
            rt.state.runtime_handle().is_some()
                && node(&rt.accessibility_json(), "integrations-loading").is_none()
        });
        manual_action(&mut rt, "integrations-acp");
        until(&mut rt, |rt| {
            let tree = rt.accessibility_json();
            node(&tree, "integration-error").is_some()
                && node(&tree, "integrations-loading").is_none()
        });
        assert!(matches!(
            run(handle.acp_peers()),
            Err(IntegrationError::Storage)
        ));
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, "integration-error")
                .unwrap()
                .to_string()
                .contains(FEEDBACK)
        );
        assert!(node(&tree, "acp-empty").is_none());
        assert!(node(&tree, "acp-peer-tc41-recovered-agent").is_none());
        type_into(&mut rt, "acp-session-id", SESSION);
        type_into(&mut rt, "acp-prompt-text", PROMPT);
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        manual_action_geometry(&mut rt, "integrations-refresh", "Refresh saved state", size);
        let font = manual_feedback_geometry(&mut rt, FEEDBACK, size);
        if label == "desktop" {
            desktop_failure_font = Some(font);
        } else {
            assert_eq!(
                Some(font),
                desktop_failure_font,
                "phone feedback was shrunk"
            );
        }
        let visible = rt.accessibility_json().to_string();
        let rendered = rt.elements();
        for private in [
            PRIVATE_COMMAND,
            PRIVATE_ARGUMENT,
            PRIVATE_ENVIRONMENT,
            PRIVATE_ERROR,
        ] {
            assert!(
                !visible.contains(private),
                "supplied private ACP registry material reached the failure view"
            );
            assert!(
                !rendered
                    .iter()
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(private)),
                "supplied private ACP registry material reached rendered failure text"
            );
        }
        manual_capture(&mut rt, &format!("tc41-{label}-read-failure"));

        // A file repair emits no app invalidation: the explicit Refresh must reread it.
        std::fs::write(&registry, serde_json::to_vec(&document).unwrap()).unwrap();
        manual_action(&mut rt, "integrations-refresh");
        until(&mut rt, |rt| {
            let tree = rt.accessibility_json();
            node(&tree, "acp-peer-tc41-recovered-agent").is_some()
                && node(&tree, "integration-error").is_none()
                && node(&tree, "integrations-loading").is_none()
        });
        assert_eq!(value(&rt, "acp-session-id"), SESSION);
        assert_eq!(value(&rt, "acp-prompt-text"), PROMPT);
        assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
        let peers = run(handle.acp_peers()).unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].name, "tc41-recovered-agent");
        assert!(peers[0].enabled);
        assert!(matches!(peers[0].state, PeerState::Stopped));
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        manual_action_geometry(&mut rt, "integrations-refresh", "Refresh saved state", size);
        manual_action_geometry(
            &mut rt,
            "acp-start-tc41-recovered-agent",
            "Start agent session…",
            size,
        );
        let font = manual_feedback_geometry(&mut rt, "tc41-recovered-agent", size);
        if label == "desktop" {
            desktop_recovered_font = Some(font);
        } else {
            assert_eq!(
                Some(font),
                desktop_recovered_font,
                "phone peer text was shrunk"
            );
        }
        let visible = rt.accessibility_json().to_string();
        let rendered = rt.elements();
        assert!(!visible.contains(FEEDBACK));
        for private in [PRIVATE_COMMAND, PRIVATE_ARGUMENT, PRIVATE_ENVIRONMENT] {
            assert!(
                !visible.contains(private),
                "supplied private ACP registry material reached the recovered view"
            );
            assert!(
                !rendered
                    .iter()
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(private)),
                "supplied private ACP registry material reached rendered recovery text"
            );
        }
        manual_capture(&mut rt, &format!("tc41-{label}-recovered"));
    }
}

#[test]
fn acp_registry_refresh_replaces_saved_peers_without_starting_agents() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let registry = paths.data.join("acp.json");
    let profile = Profile::open(paths).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    let private = [
        "tc41-private-old-command-canary-68147",
        "tc41-private-old-argument-canary-91532",
        "tc41-private-old-environment-canary-24780",
        "tc41-private-new-command-canary-43016",
        "tc41-private-new-argument-canary-86295",
        "tc41-private-new-environment-canary-57923",
    ];
    let original = json!({"agents": {"tc41-original-agent": {
        "enabled": true,
        "permissionPolicy": "prompt",
        "command": private[0],
        "args": [private[1]],
        "env": {"TC41_PRIVATE_TOKEN": private[2]}
    }}});
    std::fs::write(&registry, serde_json::to_vec(&original).unwrap()).unwrap();
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| {
        rt.state.runtime_handle().is_some()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    manual_action(&mut rt, "integrations-acp");
    until(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "acp-peer-tc41-original-agent").is_some()
            && node(&tree, "integrations-loading").is_none()
    });
    let peers = run(handle.acp_peers()).unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "tc41-original-agent");
    assert!(matches!(peers[0].state, PeerState::Stopped));
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
    assert!(run(handle.acp_permissions()).unwrap().is_empty());
    let visible = rt.accessibility_json().to_string();
    let rendered = rt.elements();
    for &marker in &private[..3] {
        assert!(
            !visible.contains(marker),
            "supplied private ACP registry material reached the original peer view"
        );
        assert!(
            !rendered
                .iter()
                .filter_map(|element| element.text.as_deref())
                .any(|text| text.contains(marker)),
            "supplied private ACP registry material reached rendered original peer text"
        );
    }

    let replacement = json!({"agents": {"tc41-replacement-agent": {
        "enabled": true,
        "permissionPolicy": "prompt",
        "command": private[3],
        "args": [private[4]],
        "env": {"TC41_PRIVATE_TOKEN": private[5]}
    }}});
    // Deliberately bypass notify_changed so no event can mask a cached Refresh result.
    std::fs::write(&registry, serde_json::to_vec(&replacement).unwrap()).unwrap();
    rt.frame(DT);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "acp-peer-tc41-original-agent").is_some());
    assert!(node(&tree, "acp-peer-tc41-replacement-agent").is_none());
    manual_action(&mut rt, "integrations-refresh");
    until(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "acp-peer-tc41-replacement-agent").is_some()
            && node(&tree, "acp-peer-tc41-original-agent").is_none()
            && node(&tree, "integrations-loading").is_none()
    });
    let tree = rt.accessibility_json();
    assert!(node(&tree, "integration-error").is_none());
    assert!(node(&tree, "integration-confirmation").is_none());
    assert!(node(&tree, "acp-start-tc41-replacement-agent").is_some());
    let visible = tree.to_string();
    let rendered = rt.elements();
    for marker in private {
        assert!(
            !visible.contains(marker),
            "supplied private ACP registry material reached the replacement peer view"
        );
        assert!(
            !rendered
                .iter()
                .filter_map(|element| element.text.as_deref())
                .any(|text| text.contains(marker)),
            "supplied private ACP registry material reached rendered replacement peer text"
        );
    }
    let peers = run(handle.acp_peers()).unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].name, "tc41-replacement-agent");
    assert!(peers[0].enabled);
    assert!(matches!(peers[0].state, PeerState::Stopped));
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
    assert!(run(handle.acp_permissions()).unwrap().is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn acp_permission_empty_title_uses_name_before_rejecting_the_owned_request() {
    permission_fallback(PermissionFallbackCase::EmptyTitle);
}

#[cfg(target_os = "linux")]
#[test]
fn acp_scalar_tool_call_uses_fallback_and_keeps_the_owned_request_rejectable() {
    permission_fallback(PermissionFallbackCase::Scalar);
}

#[cfg(target_os = "linux")]
#[test]
fn acp_long_string_raw_input_is_omitted_not_truncated_while_request_remains_rejectable() {
    permission_fallback(PermissionFallbackCase::LongString);
}

#[cfg(target_os = "linux")]
#[test]
fn acp_imported_auto_all_policy_still_requires_explicit_permission() {
    use std::io::Read;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::path::Path;

    const PEER: &str = "imported-auto-all-agent";
    const REMOTE: &str = "tc68-private-remote-session-38162";
    const PRIVATE_INPUT: &str = "tc68-private-raw-input-canary";
    const PRIVATE_CONFIG: &str = "tc77-private-configuration-48261";
    const COMPLETION: &str = "Owned permission request rejected.";

    fn complete_log(path: &Path) -> Option<String> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => panic!("could not read owned imported-policy log: {error}"),
        };
        let mut text = String::new();
        file.take(16 * 1024 + 1).read_to_string(&mut text).unwrap();
        assert!(
            text.len() <= 16 * 1024,
            "owned imported-policy log exceeded its bound"
        );
        text.ends_with('\n').then_some(text)
    }

    fn events(path: &Path) -> Option<Vec<Json>> {
        complete_log(path).map(|text| {
            text.lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        })
    }

    fn private(rt: &Runtime<State>, root: &Path, program: &Path) {
        let accessible = rt.accessibility_json().to_string();
        let elements = rt.elements();
        for forbidden in [
            PRIVATE_INPUT,
            PRIVATE_CONFIG,
            REMOTE,
            root.to_str().unwrap(),
            program.to_str().unwrap(),
            REPLY_FIXTURE,
            "ANIMA_RUNE_ACP_PERMISSION_LOG",
            "ANIMA_RUNE_ACP_PRIVATE_CANARY",
        ] {
            assert!(
                !accessible.contains(forbidden),
                "private imported-policy data reached accessibility"
            );
            assert!(
                !elements
                    .iter()
                    .filter(|element| !element.exiting && !element.flying)
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(forbidden)),
                "private imported-policy data reached rendered text"
            );
        }
    }

    fn readable(rt: &mut Runtime<State>, key: &str, expected: &str) {
        rt.update(|_, tx| tx.scroll_into_view(key));
        rt.frame(DT);
        rt.settle_all();
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, key)
                .unwrap()
                .to_string()
                .contains(&json!(expected).to_string())
        );
        let elements = rt.elements();
        let index = elements
            .iter()
            .position(|element| {
                !element.exiting && !element.flying && element.key.as_deref() == Some(key)
            })
            .unwrap();
        let line = elements
            .iter()
            .enumerate()
            .find(|(position, element)| {
                !element.exiting
                    && !element.flying
                    && element.text.as_deref() == Some(expected)
                    && (*position == index
                        || std::iter::successors(element.parent, |parent| elements[*parent].parent)
                            .any(|parent| parent == index))
            })
            .unwrap()
            .1;
        assert!((line.scale - 1.0).abs() < 0.001 && !line.text_cut && !line.truncate);
        let font = line.text_style.as_ref().unwrap().size;
        assert!(font.is_finite() && font > 0.0);
        let [width, height] = line.text_size.unwrap();
        let x = line.rect[0] + line.inset[0];
        let y = line.rect[1] + line.inset[1];
        assert!(width > 0.0 && height > 0.0);
        assert!(x >= line.visible[0].max(0.0) - 0.5);
        assert!(y >= line.visible[1].max(0.0) - 0.5);
        assert!(x + width <= (line.visible[0] + line.visible[2]).min(SIZE.0) + 0.5);
        assert!(y + height <= (line.visible[1] + line.visible[3]).min(SIZE.1) + 0.5);
    }

    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let registry = paths.data.join("acp.json");
    let responses = root.path().join("tc77-private-permission-responses.jsonl");
    let alive_path = responses.with_extension("alive");
    let program = std::env::current_exe().unwrap();
    // Seed the imported field before opening the profile. Never Save ACP
    // settings here: normalization to prompt would erase the tested input.
    let registry_bytes = serde_json::to_vec(&json!({"agents":{
        (PEER):{
            "command":program.to_str().unwrap(),
            "enabled":true,
            "permissionPolicy":"auto-all",
            "args":["--exact", "session_selection_agent", "--nocapture", "--quiet"],
            "env":{
                (REPLY_FIXTURE):"name-fallback",
                "ANIMA_RUNE_ACP_PERMISSION_LOG":responses.to_str().unwrap(),
                "ANIMA_RUNE_ACP_PRIVATE_CANARY":PRIVATE_CONFIG
            }
        }
    }}))
    .unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    std::fs::write(&registry, &registry_bytes).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert!(matches!(
        ownership.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    let mut child = None;
    let mut terminal_frames = None;
    let exercised = catch_unwind(AssertUnwindSafe(|| {
        rt.frame(0.0);
        until(&mut rt, |rt| {
            rt.state.runtime_handle().is_some() && rt.find("integrations-loading").is_none()
        });
        manual_action(&mut rt, "integrations-acp");
        let start = format!("acp-start-{PEER}");
        until(&mut rt, |rt| {
            rt.find(&start).is_some() && rt.find("integrations-loading").is_none()
        });
        let imported = std::fs::read(&registry).unwrap();
        assert_eq!(imported, registry_bytes);
        let document: Json = serde_json::from_slice(&imported).unwrap();
        assert_eq!(document["agents"][PEER]["permissionPolicy"], "auto-all");
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert!(!responses.exists() && !alive_path.exists());
        private(&rt, root.path(), &program);
        manual_action(&mut rt, &start);
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, "integration-confirmation")
                .unwrap()
                .to_string()
                .contains(PEER)
        );
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(!responses.exists() && !alive_path.exists());
        assert_eq!(std::fs::read(&registry).unwrap(), registry_bytes);
        private(&rt, root.path(), &program);
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            !value(rt, "acp-session-id").is_empty()
                && rt.find("integrations-loading").is_none()
                && complete_log(&alive_path).is_some()
        });
        let session = value(&rt, "acp-session-id");
        assert_ne!(session, REMOTE);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, PEER);
        assert!(!sessions[0].busy);
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        let lifetime = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&alive_path)
            .unwrap();
        assert!(matches!(
            lifetime.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        let pid = complete_log(&alive_path)
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        assert_ne!(pid, std::process::id());
        child = Some((lifetime, pid));
        assert_eq!(std::fs::read(&registry).unwrap(), registry_bytes);
        rt.update(|_, tx| tx.scroll_into_view("acp-prompt-text"));
        rt.frame(DT);
        type_into(&mut rt, "acp-prompt-text", "hi");
        assert_eq!(value(&rt, "acp-prompt-text"), "hi");
        manual_action(&mut rt, "acp-prompt");
        until(&mut rt, |rt| {
            let permissions = run(handle.acp_permissions()).unwrap();
            permissions.len() == 1
                && rt
                    .find(&format!("permission-{}", permissions[0].id))
                    .is_some()
                && events(&responses).is_some_and(|frames| !frames.is_empty())
        });
        let permissions = run(handle.acp_permissions()).unwrap();
        assert_eq!(permissions.len(), 1);
        let permission = &permissions[0];
        assert_eq!(permission.session_id, session);
        assert_eq!(permission.tool, "run_cmd");
        assert!(permission.can_allow_once);
        let card = format!("permission-{}", permission.id);
        let allow = format!("permission-allow-{}", permission.id);
        let reject = format!("permission-reject-{}", permission.id);
        readable(&mut rt, &card, &format!("Agent: {PEER}"));
        readable(&mut rt, &card, &format!("Session {session} · run_cmd"));
        let tree = rt.accessibility_json();
        assert!(!discord_flag(&tree, &allow, "disabled"));
        assert!(!discord_flag(&tree, &reject, "disabled"));
        assert_eq!(value(&rt, "acp-session-id"), session);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, PEER);
        assert!(sessions[0].busy);
        let sent = events(&responses).unwrap();
        assert_eq!(
            sent.len(),
            1,
            "imported policy answered without a public decision"
        );
        assert_eq!(
            sent[0],
            json!({"jsonrpc":"2.0", "id":968, "method":"session/request_permission", "params":{
                "sessionId":REMOTE,
                "toolCall":{"title":"", "name":"run_cmd", "kind":"", "rawInput":{
                    "body":PRIVATE_INPUT, "configuration":PRIVATE_CONFIG
                }},
                "options":[
                    {"optionId":"tc68-allow-once", "kind":"allow_once", "name":"Allow once"},
                    {"optionId":"tc68-reject-once", "kind":"reject_once", "name":"Reject"}
                ]
            }})
        );
        manual_action_geometry(&mut rt, &reject, "Reject", SIZE);
        assert_eq!(events(&responses).unwrap(), sent);
        assert_eq!(std::fs::read(&registry).unwrap(), registry_bytes);
        let tree = rt.accessibility_json();
        assert!(node(&tree, "acp-answer").is_none());
        assert!(!tree.to_string().contains(COMPLETION));
        assert!(!rt.elements().iter().any(|element| {
            !element.exiting && !element.flying && element.text.as_deref() == Some(COMPLETION)
        }));
        private(&rt, root.path(), &program);
        manual_action(&mut rt, &reject);
        until(&mut rt, |rt| {
            rt.find("acp-answer").is_some()
                && rt.find(&card).is_none()
                && run(handle.acp_permissions()).unwrap().is_empty()
                && events(&responses).is_some_and(|frames| frames.len() >= 2)
        });
        prompt_result_finished(&mut rt);
        let received = events(&responses).unwrap();
        assert_eq!(received.len(), 2);
        assert_eq!(received[0], sent[0]);
        assert_eq!(
            received[1],
            json!({"jsonrpc":"2.0", "id":968, "result":{
                "outcome":{"outcome":"selected", "optionId":"tc68-reject-once"}
            }})
        );
        // The unchanged fixture validates this offered denial before completion.
        readable(&mut rt, "acp-answer", COMPLETION);
        let tree = rt.accessibility_json();
        assert!(node(&tree, &card).is_none());
        assert!(node(&tree, "integration-error").is_none());
        assert!(!rt.elements().iter().any(|element| {
            !element.exiting && !element.flying && element.key.as_deref() == Some(card.as_str())
        }));
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert_eq!(value(&rt, "acp-session-id"), session);
        assert_eq!(value(&rt, "acp-prompt-text"), "hi");
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, PEER);
        assert!(!sessions[0].busy);
        assert_eq!(std::fs::read(&registry).unwrap(), registry_bytes);
        private(&rt, root.path(), &program);
        terminal_frames = Some(received);
        // Keep the child alive so Quit, not an earlier Stop or UI drop, reaps it.
        let (lifetime, pid) = child.as_ref().unwrap();
        assert!(matches!(
            lifetime.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        assert!(Path::new(&format!("/proc/{pid}")).exists());
    }));
    let cleaned = catch_unwind(AssertUnwindSafe(|| {
        if exercised.is_err() {
            for session in run(handle.acp_sessions()).unwrap() {
                run(handle.acp_stop(&session.id)).unwrap();
            }
        }
    }));
    drop(handle);
    rt.request_quit(rune::QuitReason::User);
    until(&mut rt, |rt| {
        assert!(
            rt.find("retry-close").is_none(),
            "imported-policy profile shutdown failed"
        );
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(error) => panic!("imported-policy profile release failed: {error:?}"),
        }
    });
    let reaped = catch_unwind(AssertUnwindSafe(|| {
        if let Some((lifetime, pid)) = &child {
            lifetime
                .try_lock()
                .expect("Quit retained the imported-policy child");
            assert!(
                !Path::new(&format!("/proc/{pid}")).exists(),
                "Quit did not reap the imported-policy child"
            );
        }
    }));
    let closed_registry = std::fs::read(&registry);
    let reopened = reopen_profile(&paths, ownership);
    let reopened_registry = std::fs::read(&registry);
    drop(rt);
    let reopened_handle = reopened.handle();
    let sessions = run(reopened_handle.acp_sessions());
    let permissions = run(reopened_handle.acp_permissions());
    drop(reopened_handle);
    let shutdown = run(reopened.shutdown());
    // Preserve the original assertion if setup failed before any child started.
    for result in [exercised, cleaned, reaped] {
        if let Err(error) = result {
            resume_unwind(error);
        }
    }
    shutdown.unwrap();
    assert!(sessions.unwrap().is_empty());
    assert!(permissions.unwrap().is_empty());
    assert_eq!(closed_registry.unwrap(), registry_bytes);
    assert_eq!(reopened_registry.unwrap(), registry_bytes);
    let (_, pid) = child.expect("completed imported-policy exercise has no child identity");
    assert_eq!(complete_log(&alive_path).unwrap(), format!("{pid}\n"));
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    assert_eq!(events(&responses).as_ref(), terminal_frames.as_ref());
}

#[cfg(target_os = "linux")]
#[test]
fn acp_allow_once_does_not_authorize_a_fresh_request_in_the_same_session() {
    use std::io::Read;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::path::Path;

    const PEER: &str = "same-session-permission-agent";
    const REMOTE: &str = "external-id";
    const PRIVATE_FIRST: &str = "tc78-private-input-first";
    const PRIVATE_SECOND: &str = "tc78-private-input-second";
    const PRIVATE_CONFIG: &str = "tc78-private-configuration-51628";
    const PROMPT: &str = "Review both same-session requests.";
    const COMPLETION: &str = "Same-session permission decisions completed.";

    fn complete_log(path: &Path) -> Option<String> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => panic!("could not read owned re-ask log: {error}"),
        };
        let mut text = String::new();
        file.take(16 * 1024 + 1).read_to_string(&mut text).unwrap();
        assert!(
            text.len() <= 16 * 1024,
            "owned re-ask log exceeded its bound"
        );
        text.ends_with('\n').then_some(text)
    }

    fn events(path: &Path) -> Option<Vec<Json>> {
        complete_log(path).map(|text| {
            text.lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        })
    }

    fn private(rt: &Runtime<State>, root: &Path, program: &Path) {
        let accessible = rt.accessibility_json().to_string();
        let elements = rt.elements();
        for forbidden in [
            PRIVATE_FIRST,
            PRIVATE_SECOND,
            PRIVATE_CONFIG,
            REMOTE,
            "tc78-first",
            "tc78-second",
            root.to_str().unwrap(),
            program.to_str().unwrap(),
            REPLY_FIXTURE,
            "ANIMA_RUNE_ACP_PERMISSION_LOG",
            "ANIMA_RUNE_ACP_PRIVATE_CANARY",
        ] {
            assert!(
                !accessible.contains(forbidden),
                "private re-ask data reached accessibility"
            );
            assert!(
                !elements
                    .iter()
                    .filter(|element| !element.exiting && !element.flying)
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(forbidden)),
                "private re-ask data reached rendered text"
            );
        }
    }

    fn readable(rt: &mut Runtime<State>, key: &str, expected: &str) {
        rt.update(|_, tx| tx.scroll_into_view(key));
        rt.frame(DT);
        rt.settle_all();
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, key)
                .unwrap()
                .to_string()
                .contains(&json!(expected).to_string())
        );
        let elements = rt.elements();
        let index = elements
            .iter()
            .position(|element| {
                !element.exiting && !element.flying && element.key.as_deref() == Some(key)
            })
            .unwrap();
        let line = elements
            .iter()
            .enumerate()
            .find(|(position, element)| {
                !element.exiting
                    && !element.flying
                    && element.text.as_deref() == Some(expected)
                    && (*position == index
                        || std::iter::successors(element.parent, |parent| elements[*parent].parent)
                            .any(|parent| parent == index))
            })
            .unwrap()
            .1;
        assert!((line.scale - 1.0).abs() < 0.001 && !line.text_cut && !line.truncate);
        let font = line.text_style.as_ref().unwrap().size;
        assert!(font.is_finite() && font > 0.0);
        let [width, height] = line.text_size.unwrap();
        let x = line.rect[0] + line.inset[0];
        let y = line.rect[1] + line.inset[1];
        assert!(width > 0.0 && height > 0.0);
        assert!(x >= line.visible[0].max(0.0) - 0.5);
        assert!(y >= line.visible[1].max(0.0) - 0.5);
        assert!(x + width <= (line.visible[0] + line.visible[2]).min(SIZE.0) + 0.5);
        assert!(y + height <= (line.visible[1] + line.visible[3]).min(SIZE.1) + 0.5);
    }

    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let responses = root.path().join("tc78-private-permission-responses.jsonl");
    let alive_path = responses.with_extension("alive");
    let program = std::env::current_exe().unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    run(handle.save_acp(AcpEdit {
        name: PEER.into(),
        enabled: true,
        command: SecretUpdate::Set(program.to_str().unwrap().into()),
        args: Some(vec![
            "--exact".into(),
            "session_selection_agent".into(),
            "--nocapture".into(),
            "--quiet".into(),
        ]),
        env: Some(
            [
                (REPLY_FIXTURE.into(), "once-then-reask".into()),
                (
                    "ANIMA_RUNE_ACP_PERMISSION_LOG".into(),
                    responses.to_str().unwrap().into(),
                ),
                (
                    "ANIMA_RUNE_ACP_PRIVATE_CANARY".into(),
                    PRIVATE_CONFIG.into(),
                ),
            ]
            .into(),
        ),
        ..AcpEdit::default()
    }))
    .unwrap();
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert!(matches!(
        ownership.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    let mut child = None;
    let mut terminal_frames = None;
    let exercised = catch_unwind(AssertUnwindSafe(|| {
        rt.frame(0.0);
        until(&mut rt, |rt| {
            rt.state.runtime_handle().is_some() && rt.find("integrations-loading").is_none()
        });
        manual_action(&mut rt, "integrations-acp");
        let start = format!("acp-start-{PEER}");
        until(&mut rt, |rt| {
            rt.find(&start).is_some() && rt.find("integrations-loading").is_none()
        });
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert!(!responses.exists() && !alive_path.exists());
        manual_action(&mut rt, &start);
        assert!(
            node(&rt.accessibility_json(), "integration-confirmation")
                .unwrap()
                .to_string()
                .contains(PEER)
        );
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(!responses.exists() && !alive_path.exists());
        private(&rt, root.path(), &program);
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            !value(rt, "acp-session-id").is_empty()
                && rt.find("integrations-loading").is_none()
                && complete_log(&alive_path).is_some()
        });
        let session = value(&rt, "acp-session-id");
        assert_ne!(session, REMOTE);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, PEER);
        assert!(!sessions[0].busy);
        let lifetime = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&alive_path)
            .unwrap();
        assert!(matches!(
            lifetime.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        let pid = complete_log(&alive_path)
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        assert_ne!(pid, std::process::id());
        child = Some((lifetime, pid));
        rt.update(|_, tx| tx.scroll_into_view("acp-prompt-text"));
        rt.frame(DT);
        type_into(&mut rt, "acp-prompt-text", PROMPT);
        assert_eq!(value(&rt, "acp-prompt-text"), PROMPT);
        manual_action(&mut rt, "acp-prompt");
        until(&mut rt, |rt| {
            let permissions = run(handle.acp_permissions()).unwrap();
            permissions.len() == 1
                && rt
                    .find(&format!("permission-{}", permissions[0].id))
                    .is_some()
                && events(&responses).is_some_and(|frames| !frames.is_empty())
        });
        let permissions = run(handle.acp_permissions()).unwrap();
        assert_eq!(permissions.len(), 1);
        let first = &permissions[0];
        assert_eq!(first.session_id, session);
        assert_eq!(first.tool, "edit_file");
        assert!(first.can_allow_once);
        let first_card = format!("permission-{}", first.id);
        let first_allow = format!("permission-allow-{}", first.id);
        let first_reject = format!("permission-reject-{}", first.id);
        readable(&mut rt, &first_card, &format!("Agent: {PEER}"));
        readable(
            &mut rt,
            &first_card,
            &format!("Session {session} · edit_file"),
        );
        let tree = rt.accessibility_json();
        assert!(!discord_flag(&tree, &first_allow, "disabled"));
        assert!(!discord_flag(&tree, &first_reject, "disabled"));
        assert!(node(&tree, "acp-answer").is_none());
        let sent = events(&responses).unwrap();
        assert_eq!(
            sent.len(),
            1,
            "first request was answered without public approval"
        );
        assert_eq!(
            sent[0],
            json!({"jsonrpc":"2.0", "id":"tc78-first", "method":"session/request_permission", "params":{
                "sessionId":REMOTE,
                "toolCall":{"title":"edit_file", "rawInput":{"body":PRIVATE_FIRST, "configuration":PRIVATE_CONFIG}},
                "options":[
                    {"optionId":"tc78-first-allow-once", "kind":"allow_once", "name":"Allow once"},
                    {"optionId":"tc78-first-reject-once", "kind":"reject_once", "name":"Reject"}
                ]
            }})
        );
        private(&rt, root.path(), &program);
        manual_action_geometry(&mut rt, &first_allow, "Allow once", SIZE);
        assert_eq!(events(&responses).unwrap(), sent);
        manual_action(&mut rt, &first_allow);
        // A new request may already exist when the first callback removes its
        // card. Require that fresh request, never an intervening empty queue.
        until(&mut rt, |rt| {
            let permissions = run(handle.acp_permissions()).unwrap();
            permissions.len() == 1
                && permissions[0].id != first.id
                && rt.find(&first_card).is_none()
                && rt
                    .find(&format!("permission-{}", permissions[0].id))
                    .is_some()
                && node(&rt.accessibility_json(), "permission-notice").is_some()
                && events(&responses).is_some_and(|frames| frames.len() >= 3)
        });
        let next = run(handle.acp_permissions()).unwrap();
        assert_eq!(next.len(), 1);
        let second = &next[0];
        assert_ne!(second.id, first.id);
        assert_eq!(second.session_id, session);
        assert_eq!(second.tool, "edit_file");
        assert!(second.can_allow_once);
        let second_card = format!("permission-{}", second.id);
        let second_allow = format!("permission-allow-{}", second.id);
        let second_reject = format!("permission-reject-{}", second.id);
        readable(&mut rt, "permission-notice", "Request allowed once.");
        readable(&mut rt, &second_card, &format!("Agent: {PEER}"));
        readable(
            &mut rt,
            &second_card,
            &format!("Session {session} · edit_file"),
        );
        let tree = rt.accessibility_json();
        assert!(node(&tree, &first_card).is_none());
        assert!(!discord_flag(&tree, &second_allow, "disabled"));
        assert!(!discord_flag(&tree, &second_reject, "disabled"));
        assert!(!rt.elements().iter().any(|element| {
            !element.exiting
                && !element.flying
                && element.key.as_deref() == Some(first_card.as_str())
        }));
        let awaiting = events(&responses).unwrap();
        assert_eq!(
            awaiting.len(),
            3,
            "a fresh request inherited the first approval"
        );
        assert_eq!(awaiting[0], sent[0]);
        assert_eq!(
            awaiting[1],
            json!({"jsonrpc":"2.0", "id":"tc78-first", "result":{
                "outcome":{"outcome":"selected", "optionId":"tc78-first-allow-once"}
            }})
        );
        assert_eq!(
            awaiting[2],
            json!({"jsonrpc":"2.0", "id":"tc78-second", "method":"session/request_permission", "params":{
                "sessionId":REMOTE,
                "toolCall":{"title":"edit_file", "rawInput":{"body":PRIVATE_SECOND, "configuration":PRIVATE_CONFIG}},
                "options":[
                    {"optionId":"tc78-second-allow-once", "kind":"allow_once", "name":"Allow once"},
                    {"optionId":"tc78-second-reject-once", "kind":"reject_once", "name":"Reject"}
                ]
            }})
        );
        assert_eq!(value(&rt, "acp-session-id"), session);
        assert_eq!(value(&rt, "acp-prompt-text"), PROMPT);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, PEER);
        assert!(sessions[0].busy);
        manual_action_geometry(&mut rt, &second_reject, "Reject", SIZE);
        assert_eq!(events(&responses).unwrap(), awaiting);
        let tree = rt.accessibility_json();
        assert!(node(&tree, "acp-answer").is_none());
        assert!(!tree.to_string().contains(COMPLETION));
        assert!(!rt.elements().iter().any(|element| {
            !element.exiting && !element.flying && element.text.as_deref() == Some(COMPLETION)
        }));
        private(&rt, root.path(), &program);
        manual_action(&mut rt, &second_reject);
        until(&mut rt, |rt| {
            rt.find("acp-answer").is_some()
                && rt.find(&second_card).is_none()
                && run(handle.acp_permissions()).unwrap().is_empty()
                && events(&responses).is_some_and(|frames| frames.len() >= 4)
        });
        prompt_result_finished(&mut rt);
        let received = events(&responses).unwrap();
        assert_eq!(received.len(), 4);
        assert_eq!(&received[..3], awaiting.as_slice());
        assert_eq!(
            received[3],
            json!({"jsonrpc":"2.0", "id":"tc78-second", "result":{
                "outcome":{"outcome":"selected", "optionId":"tc78-second-reject-once"}
            }})
        );
        readable(&mut rt, "acp-answer", COMPLETION);
        let tree = rt.accessibility_json();
        assert!(node(&tree, &first_card).is_none());
        assert!(node(&tree, &second_card).is_none());
        assert!(node(&tree, "integration-error").is_none());
        assert!(!rt.elements().iter().any(|element| {
            !element.exiting && !element.flying
                && matches!(element.key.as_deref(), Some(key) if key == first_card || key == second_card)
        }));
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert_eq!(value(&rt, "acp-session-id"), session);
        assert_eq!(value(&rt, "acp-prompt-text"), PROMPT);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, PEER);
        assert!(!sessions[0].busy);
        private(&rt, root.path(), &program);
        terminal_frames = Some(received);
        let (lifetime, pid) = child.as_ref().unwrap();
        assert!(matches!(
            lifetime.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        assert!(Path::new(&format!("/proc/{pid}")).exists());
    }));
    let cleaned = catch_unwind(AssertUnwindSafe(|| {
        if exercised.is_err() {
            for session in run(handle.acp_sessions()).unwrap() {
                run(handle.acp_stop(&session.id)).unwrap();
            }
        }
    }));
    drop(handle);
    rt.request_quit(rune::QuitReason::User);
    until(&mut rt, |rt| {
        assert!(
            rt.find("retry-close").is_none(),
            "re-ask profile shutdown failed"
        );
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(error) => panic!("re-ask profile release failed: {error:?}"),
        }
    });
    let reaped = catch_unwind(AssertUnwindSafe(|| {
        if let Some((lifetime, pid)) = &child {
            lifetime.try_lock().expect("Quit retained the re-ask child");
            assert!(
                !Path::new(&format!("/proc/{pid}")).exists(),
                "Quit did not reap the re-ask child"
            );
        }
    }));
    let reopened = reopen_profile(&paths, ownership);
    drop(rt);
    let reopened_handle = reopened.handle();
    let sessions = run(reopened_handle.acp_sessions());
    let permissions = run(reopened_handle.acp_permissions());
    drop(reopened_handle);
    let shutdown = run(reopened.shutdown());
    // Do not replace an earlier exercise failure with absent child/log markers.
    for result in [exercised, cleaned, reaped] {
        if let Err(error) = result {
            resume_unwind(error);
        }
    }
    shutdown.unwrap();
    assert!(sessions.unwrap().is_empty());
    assert!(permissions.unwrap().is_empty());
    let (_, pid) = child.expect("completed re-ask exercise has no child identity");
    assert_eq!(complete_log(&alive_path).unwrap(), format!("{pid}\n"));
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    assert_eq!(events(&responses).as_ref(), terminal_frames.as_ref());
}

#[cfg(target_os = "linux")]
#[test]
fn acp_null_and_empty_wire_permission_ids_keep_distinct_owned_requests() {
    use std::io::Read;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::path::Path;

    const PEER: &str = "unusual-wire-id-agent";
    const REMOTE: &str = "external-id";
    const PRIVATE_NULL: &str = "tc79-private-input-null";
    const PRIVATE_EMPTY: &str = "tc79-private-input-empty";
    const PRIVATE_CONFIG: &str = "tc79-private-configuration-63742";
    const PROMPT: &str = "Review both wire-id requests.";
    const COMPLETION: &str = "Both wire-id permission requests were rejected.";

    fn complete_log(path: &Path) -> Option<String> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => panic!("could not read owned wire-id log: {error}"),
        };
        let mut text = String::new();
        file.take(16 * 1024 + 1).read_to_string(&mut text).unwrap();
        assert!(
            text.len() <= 16 * 1024,
            "owned wire-id log exceeded its bound"
        );
        text.ends_with('\n').then_some(text)
    }

    fn events(path: &Path) -> Option<Vec<Json>> {
        complete_log(path).map(|text| {
            text.lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        })
    }

    fn private(rt: &Runtime<State>, root: &Path, program: &Path) {
        let accessible = rt.accessibility_json().to_string();
        let elements = rt.elements();
        for forbidden in [
            PRIVATE_NULL,
            PRIVATE_EMPTY,
            PRIVATE_CONFIG,
            REMOTE,
            "tc79-null",
            "tc79-empty",
            root.to_str().unwrap(),
            program.to_str().unwrap(),
            REPLY_FIXTURE,
            "ANIMA_RUNE_ACP_PERMISSION_LOG",
            "ANIMA_RUNE_ACP_PRIVATE_CANARY",
        ] {
            assert!(
                !accessible.contains(forbidden),
                "private wire-id data reached accessibility"
            );
            assert!(
                !elements
                    .iter()
                    .filter(|element| !element.exiting && !element.flying)
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(forbidden)),
                "private wire-id data reached rendered text"
            );
        }
    }

    fn readable(rt: &mut Runtime<State>, key: &str, expected: &str) {
        rt.update(|_, tx| tx.scroll_into_view(key));
        rt.frame(DT);
        rt.settle_all();
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, key)
                .unwrap()
                .to_string()
                .contains(&json!(expected).to_string())
        );
        let elements = rt.elements();
        let index = elements
            .iter()
            .position(|element| {
                !element.exiting && !element.flying && element.key.as_deref() == Some(key)
            })
            .unwrap();
        let line = elements
            .iter()
            .enumerate()
            .find(|(position, element)| {
                !element.exiting
                    && !element.flying
                    && element.text.as_deref() == Some(expected)
                    && (*position == index
                        || std::iter::successors(element.parent, |parent| elements[*parent].parent)
                            .any(|parent| parent == index))
            })
            .unwrap()
            .1;
        assert!((line.scale - 1.0).abs() < 0.001 && !line.text_cut && !line.truncate);
        let font = line.text_style.as_ref().unwrap().size;
        assert!(font.is_finite() && font > 0.0);
        let [width, height] = line.text_size.unwrap();
        let x = line.rect[0] + line.inset[0];
        let y = line.rect[1] + line.inset[1];
        assert!(width > 0.0 && height > 0.0);
        assert!(x >= line.visible[0].max(0.0) - 0.5);
        assert!(y >= line.visible[1].max(0.0) - 0.5);
        assert!(x + width <= (line.visible[0] + line.visible[2]).min(SIZE.0) + 0.5);
        assert!(y + height <= (line.visible[1] + line.visible[3]).min(SIZE.1) + 0.5);
    }

    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let responses = root.path().join("tc79-private-permission-responses.jsonl");
    let alive_path = responses.with_extension("alive");
    let program = std::env::current_exe().unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    run(handle.save_acp(AcpEdit {
        name: PEER.into(),
        enabled: true,
        command: SecretUpdate::Set(program.to_str().unwrap().into()),
        args: Some(vec![
            "--exact".into(),
            "session_selection_agent".into(),
            "--nocapture".into(),
            "--quiet".into(),
        ]),
        env: Some(
            [
                (REPLY_FIXTURE.into(), "null-empty-wire-ids".into()),
                (
                    "ANIMA_RUNE_ACP_PERMISSION_LOG".into(),
                    responses.to_str().unwrap().into(),
                ),
                (
                    "ANIMA_RUNE_ACP_PRIVATE_CANARY".into(),
                    PRIVATE_CONFIG.into(),
                ),
            ]
            .into(),
        ),
        ..AcpEdit::default()
    }))
    .unwrap();
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert!(matches!(
        ownership.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    let mut child = None;
    let mut terminal_frames = None;
    let exercised = catch_unwind(AssertUnwindSafe(|| {
        rt.frame(0.0);
        until(&mut rt, |rt| {
            rt.state.runtime_handle().is_some() && rt.find("integrations-loading").is_none()
        });
        manual_action(&mut rt, "integrations-acp");
        let start = format!("acp-start-{PEER}");
        until(&mut rt, |rt| {
            rt.find(&start).is_some() && rt.find("integrations-loading").is_none()
        });
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert!(!responses.exists() && !alive_path.exists());
        manual_action(&mut rt, &start);
        assert!(
            node(&rt.accessibility_json(), "integration-confirmation")
                .unwrap()
                .to_string()
                .contains(PEER)
        );
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(!responses.exists() && !alive_path.exists());
        private(&rt, root.path(), &program);
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            !value(rt, "acp-session-id").is_empty()
                && rt.find("integrations-loading").is_none()
                && complete_log(&alive_path).is_some()
        });
        let session = value(&rt, "acp-session-id");
        assert_ne!(session, REMOTE);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, PEER);
        assert!(!sessions[0].busy);
        let lifetime = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&alive_path)
            .unwrap();
        assert!(matches!(
            lifetime.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        let pid = complete_log(&alive_path)
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        assert_ne!(pid, std::process::id());
        child = Some((lifetime, pid));
        rt.update(|_, tx| tx.scroll_into_view("acp-prompt-text"));
        rt.frame(DT);
        type_into(&mut rt, "acp-prompt-text", PROMPT);
        assert_eq!(value(&rt, "acp-prompt-text"), PROMPT);
        manual_action(&mut rt, "acp-prompt");
        until(&mut rt, |rt| {
            let permissions = run(handle.acp_permissions()).unwrap();
            permissions.len() == 1
                && rt
                    .find(&format!("permission-{}", permissions[0].id))
                    .is_some()
                && events(&responses).is_some_and(|frames| !frames.is_empty())
        });
        let permissions = run(handle.acp_permissions()).unwrap();
        assert_eq!(permissions.len(), 1);
        let first = &permissions[0];
        assert!(!first.id.is_empty());
        assert_eq!(first.session_id, session);
        assert_eq!(first.tool, "Null-id tool");
        assert!(first.can_allow_once);
        let first_card = format!("permission-{}", first.id);
        let first_allow = format!("permission-allow-{}", first.id);
        let first_reject = format!("permission-reject-{}", first.id);
        readable(&mut rt, &first_card, &format!("Agent: {PEER}"));
        readable(
            &mut rt,
            &first_card,
            &format!("Session {session} · Null-id tool"),
        );
        let tree = rt.accessibility_json();
        assert!(!discord_flag(&tree, &first_allow, "disabled"));
        assert!(!discord_flag(&tree, &first_reject, "disabled"));
        assert!(node(&tree, "acp-answer").is_none());
        assert!(!tree.to_string().contains(COMPLETION));
        let sent = events(&responses).unwrap();
        assert_eq!(
            sent.len(),
            1,
            "null-id request was answered before public Reject"
        );
        assert_eq!(sent[0].get("id"), Some(&Json::Null));
        assert_eq!(
            sent[0],
            json!({"jsonrpc":"2.0", "id":null, "method":"session/request_permission", "params":{
                "sessionId":REMOTE,
                "toolCall":{"title":"Null-id tool", "rawInput":{"body":PRIVATE_NULL, "configuration":PRIVATE_CONFIG}},
                "options":[
                    {"optionId":"tc79-null-allow-once", "kind":"allow_once", "name":"Allow once"},
                    {"optionId":"tc79-null-reject-once", "kind":"reject_once", "name":"Reject"}
                ]
            }})
        );
        private(&rt, root.path(), &program);
        manual_action_geometry(&mut rt, &first_reject, "Reject", SIZE);
        assert_eq!(events(&responses).unwrap(), sent);
        manual_action(&mut rt, &first_reject);
        until(&mut rt, |rt| {
            let permissions = run(handle.acp_permissions()).unwrap();
            permissions.len() == 1
                && permissions[0].id != first.id
                && rt.find(&first_card).is_none()
                && rt
                    .find(&format!("permission-{}", permissions[0].id))
                    .is_some()
                && events(&responses).is_some_and(|frames| frames.len() >= 3)
        });
        let next = run(handle.acp_permissions()).unwrap();
        assert_eq!(next.len(), 1);
        let second = &next[0];
        assert!(!second.id.is_empty());
        assert_ne!(second.id, first.id);
        assert_eq!(second.session_id, session);
        assert_eq!(second.tool, "Empty-id tool");
        assert!(second.can_allow_once);
        let second_card = format!("permission-{}", second.id);
        let second_allow = format!("permission-allow-{}", second.id);
        let second_reject = format!("permission-reject-{}", second.id);
        readable(&mut rt, &second_card, &format!("Agent: {PEER}"));
        readable(
            &mut rt,
            &second_card,
            &format!("Session {session} · Empty-id tool"),
        );
        let tree = rt.accessibility_json();
        assert!(node(&tree, &first_card).is_none());
        assert!(!discord_flag(&tree, &second_allow, "disabled"));
        assert!(!discord_flag(&tree, &second_reject, "disabled"));
        assert!(!rt.elements().iter().any(|element| {
            !element.exiting
                && !element.flying
                && element.key.as_deref() == Some(first_card.as_str())
        }));
        let awaiting = events(&responses).unwrap();
        assert_eq!(
            awaiting.len(),
            3,
            "empty-id request was answered before public Reject"
        );
        assert_eq!(awaiting[0], sent[0]);
        assert_eq!(awaiting[1].get("id"), Some(&Json::Null));
        assert_eq!(
            awaiting[1],
            json!({"jsonrpc":"2.0", "id":null, "result":{
                "outcome":{"outcome":"selected", "optionId":"tc79-null-reject-once"}
            }})
        );
        assert_eq!(awaiting[2].get("id").and_then(Json::as_str), Some(""));
        assert_eq!(
            awaiting[2],
            json!({"jsonrpc":"2.0", "id":"", "method":"session/request_permission", "params":{
                "sessionId":REMOTE,
                "toolCall":{"title":"Empty-id tool", "rawInput":{"body":PRIVATE_EMPTY, "configuration":PRIVATE_CONFIG}},
                "options":[
                    {"optionId":"tc79-empty-allow-once", "kind":"allow_once", "name":"Allow once"},
                    {"optionId":"tc79-empty-reject-once", "kind":"reject_once", "name":"Reject"}
                ]
            }})
        );
        assert_eq!(value(&rt, "acp-session-id"), session);
        assert_eq!(value(&rt, "acp-prompt-text"), PROMPT);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, PEER);
        assert!(sessions[0].busy);
        manual_action_geometry(&mut rt, &second_reject, "Reject", SIZE);
        assert_eq!(events(&responses).unwrap(), awaiting);
        let tree = rt.accessibility_json();
        assert!(node(&tree, "acp-answer").is_none());
        assert!(!tree.to_string().contains(COMPLETION));
        assert!(!rt.elements().iter().any(|element| {
            !element.exiting && !element.flying && element.text.as_deref() == Some(COMPLETION)
        }));
        private(&rt, root.path(), &program);
        manual_action(&mut rt, &second_reject);
        until(&mut rt, |rt| {
            rt.find("acp-answer").is_some()
                && rt.find(&second_card).is_none()
                && run(handle.acp_permissions()).unwrap().is_empty()
                && events(&responses).is_some_and(|frames| frames.len() >= 4)
        });
        prompt_result_finished(&mut rt);
        let received = events(&responses).unwrap();
        assert_eq!(received.len(), 4);
        assert_eq!(&received[..3], awaiting.as_slice());
        assert_eq!(received[3].get("id").and_then(Json::as_str), Some(""));
        assert_eq!(
            received[3],
            json!({"jsonrpc":"2.0", "id":"", "result":{
                "outcome":{"outcome":"selected", "optionId":"tc79-empty-reject-once"}
            }})
        );
        // The fixture validates each exact id-bearing denial before proceeding.
        readable(&mut rt, "acp-answer", COMPLETION);
        let tree = rt.accessibility_json();
        assert!(node(&tree, &first_card).is_none());
        assert!(node(&tree, &second_card).is_none());
        assert!(node(&tree, "integration-error").is_none());
        assert!(!rt.elements().iter().any(|element| {
            !element.exiting && !element.flying
                && matches!(element.key.as_deref(), Some(key) if key == first_card || key == second_card)
        }));
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert_eq!(value(&rt, "acp-session-id"), session);
        assert_eq!(value(&rt, "acp-prompt-text"), PROMPT);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, PEER);
        assert!(!sessions[0].busy);
        private(&rt, root.path(), &program);
        terminal_frames = Some(received);
        let (lifetime, pid) = child.as_ref().unwrap();
        assert!(matches!(
            lifetime.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        assert!(Path::new(&format!("/proc/{pid}")).exists());
    }));
    let cleaned = catch_unwind(AssertUnwindSafe(|| {
        if exercised.is_err() {
            for session in run(handle.acp_sessions()).unwrap() {
                run(handle.acp_stop(&session.id)).unwrap();
            }
        }
    }));
    drop(handle);
    rt.request_quit(rune::QuitReason::User);
    until(&mut rt, |rt| {
        assert!(
            rt.find("retry-close").is_none(),
            "wire-id profile shutdown failed"
        );
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(error) => panic!("wire-id profile release failed: {error:?}"),
        }
    });
    let reaped = catch_unwind(AssertUnwindSafe(|| {
        if let Some((lifetime, pid)) = &child {
            lifetime
                .try_lock()
                .expect("Quit retained the wire-id child");
            assert!(
                !Path::new(&format!("/proc/{pid}")).exists(),
                "Quit did not reap the wire-id child"
            );
        }
    }));
    let reopened = reopen_profile(&paths, ownership);
    drop(rt);
    let reopened_handle = reopened.handle();
    let sessions = run(reopened_handle.acp_sessions());
    let permissions = run(reopened_handle.acp_permissions());
    drop(reopened_handle);
    let shutdown = run(reopened.shutdown());
    // Preserve a pre-launch failure instead of requiring absent child markers.
    for result in [exercised, cleaned, reaped] {
        if let Err(error) = result {
            resume_unwind(error);
        }
    }
    shutdown.unwrap();
    assert!(sessions.unwrap().is_empty());
    assert!(permissions.unwrap().is_empty());
    let (_, pid) = child.expect("completed wire-id exercise has no child identity");
    assert_eq!(complete_log(&alive_path).unwrap(), format!("{pid}\n"));
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    assert_eq!(events(&responses).as_ref(), terminal_frames.as_ref());
}

#[cfg(target_os = "linux")]
#[test]
fn acp_two_pending_permissions_keep_independent_cards_and_route_each_decision() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let log = root.path().join("tc70-private-responses");
    let profile = Profile::open(paths.clone()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    run(handle.save_acp(AcpEdit {
        name: "two-permissions-agent".into(),
        enabled: true,
        command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
        args: Some(vec![
            "--exact".into(),
            "session_selection_agent".into(),
            "--nocapture".into(),
            "--quiet".into(),
        ]),
        env: Some(
            [
                (REPLY_FIXTURE.into(), "two-permissions".into()),
                (
                    "ANIMA_RUNE_ACP_PERMISSION_LOG".into(),
                    log.to_str().unwrap().into(),
                ),
            ]
            .into(),
        ),
        ..AcpEdit::default()
    }))
    .unwrap();
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    manual_action(&mut rt, "integrations-acp");
    manual_action(&mut rt, "acp-start-two-permissions-agent");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
    assert!(!log.with_extension("alive").exists());
    manual_action(&mut rt, "integration-confirm-accept");
    until(&mut rt, |rt| {
        !value(rt, "acp-session-id").is_empty() && rt.find("integrations-loading").is_none()
    });
    let session = value(&rt, "acp-session-id");
    assert_ne!(session, "tc70-private-session");
    let alive = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(log.with_extension("alive"))
        .unwrap();
    assert!(matches!(
        alive.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    let pid: u32 = std::fs::read_to_string(log.with_extension("alive"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    type_into(
        &mut rt,
        "acp-prompt-text",
        "Review both requests independently.",
    );
    manual_action(&mut rt, "acp-prompt");
    until(&mut rt, |rt| {
        run(handle.acp_permissions()).unwrap().len() == 2
            && rt
                .accessibility_json()
                .to_string()
                .contains("Second reviewed tool")
    });
    let pending = run(handle.acp_permissions()).unwrap();
    let first = pending
        .iter()
        .find(|p| p.tool == "First reviewed tool")
        .unwrap();
    let second = pending
        .iter()
        .find(|p| p.tool == "Second reviewed tool")
        .unwrap();
    assert_ne!(first.id, second.id);
    for p in [first, second] {
        assert_eq!(p.session_id, session);
        assert!(p.can_allow_once);
        let key = format!("permission-{}", p.id);
        let label = format!("Session {session} · {}", p.tool);
        manual_feedback_geometry(&mut rt, &label, SIZE);
        let tree = rt.accessibility_json();
        let card = node(&tree, &key).unwrap().to_string();
        for text in [&label, "Agent: two-permissions-agent"] {
            assert!(card.contains(text));
        }
        let elements = rt.elements();
        let index = elements
            .iter()
            .position(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(key.as_str()))
            .unwrap();
        for text in [&label, "Agent: two-permissions-agent"] {
            assert!(elements.iter().any(|e| !e.exiting
                && !e.flying
                && e.text.as_deref() == Some(text)
                && std::iter::successors(e.parent, |i| elements[*i].parent).any(|i| i == index)));
        }
        for (action, label) in [("allow", "Allow once"), ("reject", "Reject")] {
            let action = format!("permission-{action}-{}", p.id);
            assert!(!discord_flag(&tree, &action, "disabled"));
            manual_action_geometry(&mut rt, &action, label, SIZE);
        }
    }
    let sent: Vec<Json> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(sent.len(), 2);
    for (i, id) in ["r1", "r2"].iter().enumerate() {
        assert_eq!(sent[i]["id"], *id);
        assert_eq!(sent[i]["method"], "session/request_permission");
        assert_eq!(sent[i]["params"]["sessionId"], "tc70-private-session");
        assert_eq!(
            sent[i]["params"]["options"],
            json!([
                {"optionId":format!("{id}-allow"),"kind":"allow_once","name":"Allow once"},
                {"optionId":format!("{id}-reject"),"kind":"reject_once","name":"Reject"}
            ])
        );
        let expected_tool = ["First reviewed tool", "Second reviewed tool"][i];
        assert_eq!(
            sent[i]["params"]["toolCall"],
            json!({
                "title":expected_tool,
                "rawInput":format!("tc70-private-input-{id}")
            })
        );
    }
    for private in [
        "tc70-private-session",
        "tc70-private-input-r1",
        "tc70-private-input-r2",
        log.to_str().unwrap(),
    ] {
        assert!(!rt.accessibility_json().to_string().contains(private));
        assert!(
            !rt.elements()
                .iter()
                .filter(|e| !e.exiting && !e.flying)
                .filter_map(|e| e.text.as_deref())
                .any(|s| s.contains(private))
        );
    }
    manual_action(&mut rt, &format!("permission-reject-{}", second.id));
    until(&mut rt, |rt| {
        run(handle.acp_permissions()).unwrap().len() == 1
            && node(
                &rt.accessibility_json(),
                &format!("permission-{}", second.id),
            )
            .is_none()
    });
    let remaining = run(handle.acp_permissions()).unwrap();
    assert_eq!(remaining[0].id, first.id);
    assert_eq!(remaining[0].session_id, session);
    assert!(remaining[0].can_allow_once);
    assert!(!discord_flag(
        &rt.accessibility_json(),
        &format!("permission-reject-{}", first.id),
        "disabled"
    ));
    assert!(!rt.elements().iter().any(|e| !e.exiting
        && !e.flying
        && e.key.as_deref() == Some(format!("permission-{}", second.id).as_str())));
    assert!(
        node(
            &rt.accessibility_json(),
            &format!("permission-{}", first.id)
        )
        .is_some()
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Both owned decisions completed.")
    );
    // Removing the local card precedes the child receiving and recording its answer.
    // Wait for the newline so a partially written JSON record is never parsed.
    until(&mut rt, |_| {
        std::fs::read_to_string(&log)
            .unwrap()
            .bytes()
            .filter(|byte| *byte == b'\n')
            .count()
            >= 3
    });
    let answers: Vec<Json> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(answers.len(), 3);
    assert_eq!(
        answers[2],
        json!({"jsonrpc":"2.0","id":"r2","result":{"outcome":{"outcome":"selected","optionId":"r2-reject"}}})
    );
    manual_action_geometry(
        &mut rt,
        &format!("permission-allow-{}", first.id),
        "Allow once",
        SIZE,
    );
    manual_action(&mut rt, &format!("permission-allow-{}", first.id));
    prompt_result_finished(&mut rt);
    let answers: Vec<Json> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(answers.len(), 4);
    assert_eq!(
        answers[3],
        json!({"jsonrpc":"2.0","id":"r1","result":{"outcome":{"outcome":"selected","optionId":"r1-allow"}}})
    );
    assert!(
        node(&rt.accessibility_json(), "acp-answer")
            .unwrap()
            .to_string()
            .contains("Both owned decisions completed.")
    );
    assert!(run(handle.acp_permissions()).unwrap().is_empty());
    for p in [first, second] {
        let key = format!("permission-{}", p.id);
        assert!(node(&rt.accessibility_json(), &key).is_none());
        assert!(
            !rt.elements()
                .iter()
                .any(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(key.as_str()))
        );
    }
    let sessions = run(handle.acp_sessions()).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, session);
    assert_eq!(sessions[0].peer, "two-permissions-agent");
    assert!(!sessions[0].busy);
    assert_eq!(value(&rt, "acp-session-id"), session);
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert!(matches!(
        ownership.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(handle);
    rt.request_quit(rune::QuitReason::User);
    until(&mut rt, |rt| {
        assert!(rt.find("retry-close").is_none());
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(e) => panic!("profile release: {e:?}"),
        }
    });
    alive
        .try_lock()
        .expect("Quit retained two-permission child");
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    let reopened = reopen_profile(&paths, ownership);
    drop(rt);
    assert!(run(reopened.handle().acp_sessions()).unwrap().is_empty());
    assert!(run(reopened.handle().acp_permissions()).unwrap().is_empty());
    run(reopened.shutdown()).unwrap();
}

#[cfg(target_os = "linux")]
enum PermissionFallbackCase {
    EmptyTitle,
    Scalar,
    LongString,
}

#[cfg(target_os = "linux")]
fn permission_fallback(case: PermissionFallbackCase) {
    use std::io::Read;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::path::Path;

    const PEER: &str = "name-fallback-agent";
    const REMOTE: &str = "tc68-private-remote-session-38162";
    const PRIVATE_INPUT: &str = "tc68-private-raw-input-canary";
    const PRIVATE_CONFIG: &str = "tc68-private-configuration-59273";

    fn complete_log(path: &Path) -> Option<String> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => panic!("could not read owned permission log: {error}"),
        };
        let mut text = String::new();
        file.take(16 * 1024 + 1).read_to_string(&mut text).unwrap();
        assert!(
            text.len() <= 16 * 1024,
            "owned permission log exceeded its bound"
        );
        text.ends_with('\n').then_some(text)
    }

    fn events(path: &Path) -> Option<Vec<Json>> {
        complete_log(path).map(|text| {
            text.lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        })
    }

    let long = matches!(case, PermissionFallbackCase::LongString);
    let peer = if long {
        "long-string-input-agent"
    } else {
        PEER
    };
    let raw = long.then(|| {
        [
            "a".repeat(600),
            format!("{}…", "a".repeat(500)),
            "a".repeat(64),
        ]
    });
    let (mode, remote, tool, request_id, allow, reject, completion) = match case {
        PermissionFallbackCase::EmptyTitle => (
            "name-fallback",
            REMOTE,
            "run_cmd",
            968,
            "tc68-allow-once",
            "tc68-reject-once",
            "Owned permission request rejected.",
        ),
        PermissionFallbackCase::Scalar => (
            "scalar-fallback",
            "tc69-private-remote-session-48173",
            "Tool call",
            969,
            "tc69-allow-once",
            "tc69-reject-once",
            "Owned scalar permission request rejected.",
        ),
        PermissionFallbackCase::LongString => (
            "long-string-input",
            "external-id",
            "t",
            976,
            "tc76-allow-once",
            "tc76-reject-once",
            "Owned long-string permission request rejected.",
        ),
    };

    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let responses = root.path().join("tc68-private-permission-responses.jsonl");
    let alive_path = responses.with_extension("alive");
    let program = std::env::current_exe().unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    run(handle.save_acp(AcpEdit {
        name: peer.into(),
        enabled: true,
        command: SecretUpdate::Set(program.to_str().unwrap().into()),
        args: Some(vec![
            "--exact".into(),
            "session_selection_agent".into(),
            "--nocapture".into(),
            "--quiet".into(),
        ]),
        env: Some(
            [
                (REPLY_FIXTURE.into(), mode.into()),
                (
                    "ANIMA_RUNE_ACP_PERMISSION_LOG".into(),
                    responses.to_str().unwrap().into(),
                ),
                (
                    "ANIMA_RUNE_ACP_PRIVATE_CANARY".into(),
                    PRIVATE_CONFIG.into(),
                ),
            ]
            .into(),
        ),
        ..AcpEdit::default()
    }))
    .unwrap();
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert!(matches!(
        ownership.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    let check_private = |rt: &Runtime<State>| {
        let accessible = rt.accessibility_json().to_string();
        let elements = rt.elements();
        for private in [
            "kind:",
            PRIVATE_INPUT,
            PRIVATE_CONFIG,
            remote,
            "weird",
            root.path().to_str().unwrap(),
            program.to_str().unwrap(),
            "ANIMA_RUNE_ACP_PERMISSION_LOG",
            "ANIMA_RUNE_ACP_PRIVATE_CANARY",
        ] {
            assert!(
                !accessible.contains(private),
                "private permission data reached accessibility"
            );
            assert!(
                !elements
                    .iter()
                    .filter(|element| !element.exiting && !element.flying)
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(private)),
                "private permission data reached rendered text"
            );
        }
        if let Some(raw) = &raw {
            for private in raw {
                assert!(
                    !accessible.contains(private.as_str()),
                    "raw input or a truncated prefix reached accessibility"
                );
                assert!(
                    !elements
                        .iter()
                        .filter(|element| !element.exiting && !element.flying)
                        .filter_map(|element| element.text.as_deref())
                        .any(|text| text.contains(private.as_str())),
                    "raw input or a truncated prefix reached rendered text"
                );
            }
        }
    };
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    let mut child = None;
    let mut terminal_frames = None;
    let exercised = catch_unwind(AssertUnwindSafe(|| {
        rt.frame(0.0);
        until(&mut rt, |rt| {
            rt.state.runtime_handle().is_some() && rt.find("integrations-loading").is_none()
        });
        manual_action(&mut rt, "integrations-acp");
        let start = format!("acp-start-{peer}");
        until(&mut rt, |rt| {
            rt.find(&start).is_some() && rt.find("integrations-loading").is_none()
        });
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert!(!responses.exists() && !alive_path.exists());
        manual_action(&mut rt, &start);
        assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert!(!responses.exists() && !alive_path.exists());
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            !value(rt, "acp-session-id").is_empty()
                && rt.find("integrations-loading").is_none()
                && complete_log(&alive_path).is_some()
        });
        let session = value(&rt, "acp-session-id");
        assert_ne!(session, remote);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, peer);
        assert!(!sessions[0].busy);
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        let alive = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&alive_path)
            .unwrap();
        assert!(matches!(
            alive.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        let pid = complete_log(&alive_path)
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        child = Some((alive, pid));
        check_private(&rt);
        type_into(
            &mut rt,
            "acp-prompt-text",
            "Review the named request without granting access.",
        );
        manual_action(&mut rt, "acp-prompt");
        let pending_records = usize::from(long) + 1;
        until(&mut rt, |rt| {
            let permissions = run(handle.acp_permissions()).unwrap();
            permissions.len() == 1
                && rt
                    .find(&format!("permission-{}", permissions[0].id))
                    .is_some()
                && events(&responses).is_some_and(|frames| frames.len() >= pending_records)
        });
        let permissions = run(handle.acp_permissions()).unwrap();
        assert_eq!(permissions.len(), 1);
        let permission = &permissions[0];
        assert_eq!(permission.session_id, session);
        assert_eq!(permission.tool, tool);
        assert!(permission.can_allow_once);
        let card_key = format!("permission-{}", permission.id);
        let reject_key = format!("permission-reject-{}", permission.id);
        let label = format!("Session {session} · {tool}");
        let owner = format!("Agent: {peer}");
        for expected in [&label, &owner] {
            manual_feedback_geometry(&mut rt, expected, SIZE);
        }
        let tree = rt.accessibility_json();
        let card = node(&tree, &card_key).unwrap().to_string();
        assert!(card.contains(&serde_json::to_string(&label).unwrap()));
        assert!(card.contains(&serde_json::to_string(&owner).unwrap()));
        assert!(!discord_flag(&tree, &reject_key, "disabled"));
        assert!(node(&tree, "acp-answer").is_none());
        let elements = rt.elements();
        let card_index = elements
            .iter()
            .position(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some(card_key.as_str())
            })
            .unwrap();
        for expected in [&label, &owner] {
            assert!(elements.iter().any(|element| {
                !element.exiting
                    && !element.flying
                    && element.text.as_deref() == Some(expected.as_str())
                    && std::iter::successors(element.parent, |parent| elements[*parent].parent)
                        .any(|parent| parent == card_index)
            }));
        }
        check_private(&rt);
        let sent = events(&responses).unwrap();
        assert_eq!(
            sent.len(),
            pending_records,
            "permission was answered before public Reject"
        );
        if long {
            assert_eq!(
                sent[0],
                json!({"event":"configuration", "value":PRIVATE_CONFIG})
            );
        }
        let expected_tool = match case {
            PermissionFallbackCase::EmptyTitle => json!({
                "title":"", "name":"run_cmd", "kind":"", "rawInput":{
                    "body":PRIVATE_INPUT, "configuration":PRIVATE_CONFIG
                }
            }),
            PermissionFallbackCase::Scalar => json!("weird"),
            PermissionFallbackCase::LongString => json!({
                "title":"t", "rawInput":raw.as_ref().unwrap()[0]
            }),
        };
        assert_eq!(
            sent[pending_records - 1],
            json!({"jsonrpc":"2.0", "id":request_id, "method":"session/request_permission", "params":{
                "sessionId":remote,
                "toolCall":expected_tool,
                "options":[
                    {"optionId":allow, "kind":"allow_once", "name":"Allow once"},
                    {"optionId":reject, "kind":"reject_once", "name":"Reject"}
                ]
            }})
        );
        assert_eq!(value(&rt, "acp-session-id"), session);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert!(sessions[0].busy);
        manual_action_geometry(&mut rt, &reject_key, "Reject", SIZE);
        assert_eq!(events(&responses).unwrap(), sent);
        manual_action(&mut rt, &reject_key);
        until(&mut rt, |rt| {
            rt.find("acp-answer").is_some()
                && rt.find(&card_key).is_none()
                && run(handle.acp_permissions()).unwrap().is_empty()
                && events(&responses).is_some_and(|frames| frames.len() > pending_records)
        });
        prompt_result_finished(&mut rt);
        let received = events(&responses).unwrap();
        assert_eq!(received.len(), pending_records + 1);
        assert_eq!(&received[..pending_records], sent.as_slice());
        assert_eq!(
            received[pending_records],
            json!({"jsonrpc":"2.0", "id":request_id, "result":{
                "outcome":{"outcome":"selected", "optionId":reject}
            }})
        );
        // The fixture validates that exact denial before emitting completion.
        manual_feedback_geometry(&mut rt, completion, SIZE);
        let tree = rt.accessibility_json();
        assert!(node(&tree, &card_key).is_none());
        assert!(node(&tree, "integration-error").is_none());
        assert!(
            node(&tree, "acp-answer")
                .unwrap()
                .to_string()
                .contains(&serde_json::to_string(completion).unwrap())
        );
        assert!(!rt.elements().iter().any(|element| {
            !element.exiting && !element.flying && element.key.as_deref() == Some(card_key.as_str())
        }));
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert_eq!(value(&rt, "acp-session-id"), session);
        assert_eq!(
            value(&rt, "acp-prompt-text"),
            "Review the named request without granting access."
        );
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, peer);
        assert!(!sessions[0].busy);
        check_private(&rt);
        terminal_frames = Some(received);
        if long {
            prompt_result_stop(&mut rt, std::slice::from_ref(&session));
        }
    }));
    let cleaned = catch_unwind(AssertUnwindSafe(|| {
        if long || exercised.is_err() {
            for session in run(handle.acp_sessions()).unwrap() {
                run(handle.acp_stop(&session.id)).unwrap();
            }
            until(&mut rt, |rt| {
                run(handle.acp_sessions()).unwrap().is_empty()
                    && run(handle.acp_permissions()).unwrap().is_empty()
                    && rt.find("acp-cancel").is_none()
                    && rt.find("integrations-loading").is_none()
            });
            if let Some((alive, pid)) = &child {
                alive
                    .try_lock()
                    .expect("Stop retained the owned permission child");
                assert!(
                    !Path::new(&format!("/proc/{pid}")).exists(),
                    "Stop did not reap the owned permission child"
                );
            }
        } else {
            // The existing name/scalar witnesses must leave their child live
            // for Quit itself, not an earlier Stop or app drop, to retire it.
            let (alive, pid) = child
                .as_ref()
                .expect("completed permission exercise has no child identity");
            assert!(matches!(
                alive.try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            assert!(
                Path::new(&format!("/proc/{pid}")).exists(),
                "owned permission child exited before Quit"
            );
        }
    }));
    drop(handle);
    rt.request_quit(rune::QuitReason::User);
    until(&mut rt, |rt| {
        assert!(
            rt.find("retry-close").is_none(),
            "permission profile shutdown failed"
        );
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(error) => panic!("permission profile release failed: {error:?}"),
        }
    });
    let quit_child = catch_unwind(AssertUnwindSafe(|| {
        if !long && exercised.is_ok() && cleaned.is_ok() {
            let (alive, pid) = child
                .as_ref()
                .expect("completed permission exercise has no child identity");
            alive
                .try_lock()
                .expect("Quit retained the owned permission child");
            assert!(
                !Path::new(&format!("/proc/{pid}")).exists(),
                "Quit did not reap the owned permission child"
            );
        }
    }));
    let reopened = reopen_profile(&paths, ownership);
    drop(rt);
    let reopened_handle = reopened.handle();
    let sessions = run(reopened_handle.acp_sessions());
    let permissions = run(reopened_handle.acp_permissions());
    drop(reopened_handle);
    let shutdown = run(reopened.shutdown());
    // A pre-launch failure must survive cleanup without missing-marker panics.
    for result in [exercised, cleaned, quit_child] {
        if let Err(error) = result {
            resume_unwind(error);
        }
    }
    shutdown.unwrap();
    assert!(sessions.unwrap().is_empty());
    assert!(permissions.unwrap().is_empty());
    let (_, pid) = child.expect("completed permission exercise has no child identity");
    assert_eq!(complete_log(&alive_path).unwrap(), format!("{pid}\n"));
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    assert_eq!(events(&responses).as_ref(), terminal_frames.as_ref());
}

#[cfg(target_os = "linux")]
#[test]
fn acp_null_permission_options_are_reject_only_and_do_not_authorize_the_next_request() {
    const EXPLANATION: &str = "No one-time approval offered. Only Reject is available.";
    const PRIVATE_CONFIG: &str = "tc42-private-configuration-canary-89246";
    const PRIVATE_INPUT: &str = "tc42-private-raw-input-canary-50438";
    const REMOTE_SESSION: &str = "tc42-private-remote-session-canary-76129";

    let mut desktop_first_fonts = None;
    let mut desktop_next_fonts = None;
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let root = tempfile::tempdir().unwrap();
        let responses = root.path().join("permission.responses");
        let profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let handle = profile.handle();
        run(handle.skip_onboarding()).unwrap();
        run(handle.save_acp(AcpEdit {
            name: "permission-agent".into(),
            enabled: true,
            command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
            args: Some(vec![
                "--exact".into(),
                "session_selection_agent".into(),
                "--nocapture".into(),
                "--quiet".into(),
            ]),
            env: Some(
                [
                    (REPLY_FIXTURE.into(), "null-options".into()),
                    (
                        "ANIMA_RUNE_ACP_PERMISSION_LOG".into(),
                        responses.to_str().unwrap().into(),
                    ),
                    (
                        "ANIMA_RUNE_ACP_PRIVATE_CANARY".into(),
                        PRIVATE_CONFIG.into(),
                    ),
                ]
                .into(),
            ),
            ..AcpEdit::default()
        }))
        .unwrap();
        let mut rt = test_app_with_runtime("integrations", size, profile)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
        rt.frame(0.0);
        manual_action(&mut rt, "integrations-acp");
        until(&mut rt, |rt| {
            rt.find("acp-start-permission-agent").is_some()
                && rt.find("integrations-loading").is_none()
        });
        manual_action_geometry(
            &mut rt,
            "acp-start-permission-agent",
            "Start agent session…",
            size,
        );
        manual_action(&mut rt, "acp-start-permission-agent");
        manual_action_geometry(
            &mut rt,
            "integration-confirm-accept",
            "Start integration",
            size,
        );
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            !value(rt, "acp-session-id").is_empty() && rt.find("integrations-loading").is_none()
        });
        let session = value(&rt, "acp-session-id");
        assert_ne!(session, REMOTE_SESSION);
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, "permission-agent");
        let alive = std::fs::OpenOptions::new()
            .write(true)
            .open(responses.with_extension("alive"))
            .unwrap();
        assert!(
            alive.try_lock().is_err(),
            "the started fixture must own its child lock"
        );
        let pid: u32 = std::fs::read_to_string(responses.with_extension("alive"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        type_into(
            &mut rt,
            "acp-prompt-text",
            "Check permissions without remembering approval.",
        );
        manual_action(&mut rt, "acp-prompt");
        until(&mut rt, |rt| {
            rt.accessibility_json().to_string().contains(EXPLANATION)
        });
        let permissions = run(handle.acp_permissions()).unwrap();
        assert_eq!(permissions.len(), 1);
        let first = &permissions[0];
        assert_eq!(first.session_id, session);
        assert_eq!(first.tool, "edit_file");
        assert!(!first.can_allow_once);
        let first_card = format!("permission-{}", first.id);
        let first_allow = format!("permission-allow-{}", first.id);
        let first_reject = format!("permission-reject-{}", first.id);
        let tree = rt.accessibility_json();
        assert!(node(&tree, &first_card).is_some());
        assert!(discord_flag(&tree, &first_allow, "disabled"));
        assert!(!discord_flag(&tree, &first_reject, "disabled"));
        manual_action_geometry(&mut rt, &first_reject, "Reject", size);
        rt.update(|_, tx| tx.scroll_into_view(first_allow.clone()));
        rt.frame(DT);
        rt.settle_all();
        rt.frame(0.0);
        let elements = rt.elements();
        let (index, allow) = elements
            .iter()
            .enumerate()
            .find(|(_, element)| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some(first_allow.as_str())
            })
            .unwrap();
        assert!(allow.disabled && (allow.scale - 1.0).abs() < 0.001);
        assert!(allow.visible[2] >= 48.0 && allow.visible[3] >= 48.0);
        for (visible, raw) in allow.visible.into_iter().zip(allow.rect) {
            assert!(
                (visible - raw).abs() < 0.5,
                "disabled Allow once is ancestor-clipped"
            );
        }
        let [x, y, width, height] = allow.visible;
        assert!(x >= 0.0 && y >= 0.0 && x + width <= size.0 + 0.5 && y + height <= size.1 + 0.5);
        let allow_text = elements
            .iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.text.as_deref() == Some("Allow once")
                    && std::iter::successors(element.parent, |parent| elements[*parent].parent)
                        .any(|parent| parent == index)
            })
            .unwrap();
        let [width, height] = allow_text.text_size.unwrap();
        assert!(width > 0.0 && height > 0.0 && !allow_text.text_cut && !allow_text.truncate);
        assert!((allow_text.scale - 1.0).abs() < 0.001);
        assert!(width <= allow_text.visible[2] + 0.5 && height <= allow_text.visible[3] + 0.5);
        let allow_font = allow_text.text_style.as_ref().unwrap().size;
        let reject_font = elements
            .iter()
            .find(|element| {
                !element.exiting && !element.flying && element.text.as_deref() == Some("Reject")
            })
            .unwrap()
            .text_style
            .as_ref()
            .unwrap()
            .size;
        let explanation_font = manual_feedback_geometry(&mut rt, EXPLANATION, size);
        let fonts = [allow_font, reject_font, explanation_font];
        assert!(fonts.iter().all(|font| font.is_finite() && *font > 0.0));
        if label == "desktop" {
            desktop_first_fonts = Some(fonts);
        } else {
            assert_eq!(
                Some(fonts),
                desktop_first_fonts,
                "phone permission text was shrunk"
            );
        }
        rt.update(|_, tx| tx.scroll_into_view(first_allow.clone()));
        rt.frame(DT);
        rt.click(&first_allow);
        rt.frame(DT);
        assert!(node(&rt.accessibility_json(), &first_card).is_some());
        let pending = run(handle.acp_permissions()).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, first.id);
        assert!(std::fs::read_to_string(&responses).unwrap().is_empty());
        let visible = rt.accessibility_json().to_string();
        let rendered = rt.elements();
        for private in [
            PRIVATE_CONFIG,
            PRIVATE_INPUT,
            REMOTE_SESSION,
            responses.to_str().unwrap(),
        ] {
            assert!(
                !visible.contains(private),
                "supplied private permission material reached accessibility"
            );
            assert!(
                !rendered
                    .iter()
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(private)),
                "supplied private permission material reached rendered text"
            );
        }
        for unsupported in ["Allow for session", "Allow always"] {
            assert!(!visible.contains(unsupported));
        }
        rt.update(|_, tx| tx.scroll_into_view(first_card.clone()));
        rt.frame(DT);
        manual_capture(&mut rt, &format!("tc42-{label}-null-options"));
        manual_action(&mut rt, &first_reject);
        until(&mut rt, |rt| {
            let tree = rt.accessibility_json();
            node(&tree, &first_card).is_none() && tree.to_string().contains("next_edit")
        });
        let permissions = run(handle.acp_permissions()).unwrap();
        assert_eq!(permissions.len(), 1);
        let next = &permissions[0];
        assert_ne!(next.id, first.id);
        assert_eq!(next.session_id, session);
        assert_eq!(next.tool, "next_edit");
        assert!(next.can_allow_once);
        let next_card = format!("permission-{}", next.id);
        let next_allow = format!("permission-allow-{}", next.id);
        let next_reject = format!("permission-reject-{}", next.id);
        let received: Vec<Json> = std::fs::read_to_string(&responses)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            received,
            [json!({"jsonrpc":"2.0", "id":409, "result":{"outcome":{"outcome":"cancelled"}}})]
        );
        let tree = rt.accessibility_json();
        assert!(node(&tree, &next_card).is_some());
        assert!(!discord_flag(&tree, &next_allow, "disabled"));
        assert!(!discord_flag(&tree, &next_reject, "disabled"));
        assert!(!tree.to_string().contains(EXPLANATION));
        manual_action_geometry(&mut rt, &next_allow, "Allow once", size);
        manual_action_geometry(&mut rt, &next_reject, "Reject", size);
        let elements = rt.elements();
        let fonts = ["Allow once", "Reject"].map(|label| {
            elements
                .iter()
                .find(|element| {
                    !element.exiting && !element.flying && element.text.as_deref() == Some(label)
                })
                .unwrap()
                .text_style
                .as_ref()
                .unwrap()
                .size
        });
        assert!(fonts.iter().all(|font| font.is_finite() && *font > 0.0));
        if label == "desktop" {
            desktop_next_fonts = Some(fonts);
        } else {
            assert_eq!(
                Some(fonts),
                desktop_next_fonts,
                "phone next-permission text was shrunk"
            );
        }
        let visible = rt.accessibility_json().to_string();
        for unsupported in ["Allow for session", "Allow always"] {
            assert!(!visible.contains(unsupported));
        }
        for private in [
            PRIVATE_CONFIG,
            PRIVATE_INPUT,
            REMOTE_SESSION,
            responses.to_str().unwrap(),
        ] {
            assert!(
                !visible.contains(private),
                "supplied private next-permission material reached accessibility"
            );
            assert!(
                !elements
                    .iter()
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(private)),
                "supplied private next-permission material reached rendered text"
            );
        }
        rt.update(|_, tx| tx.scroll_into_view(next_card.clone()));
        rt.frame(DT);
        manual_capture(&mut rt, &format!("tc42-{label}-next-permission"));
        manual_action(&mut rt, &next_allow);
        prompt_result_finished(&mut rt);
        let received: Vec<Json> = std::fs::read_to_string(&responses)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            received,
            [
                json!({"jsonrpc":"2.0", "id":409, "result":{"outcome":{"outcome":"cancelled"}}}),
                json!({"jsonrpc":"2.0", "id":410, "result":{"outcome":{"outcome":"selected", "optionId":"tc42-once-option"}}})
            ]
        );
        assert!(node(&rt.accessibility_json(), &next_card).is_none());
        assert!(node(&rt.accessibility_json(), "integration-error").is_none());
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Permission choices completed.")
        );
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert_eq!(value(&rt, "acp-session-id"), session);
        prompt_result_stop(&mut rt, std::slice::from_ref(&session));
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        alive
            .try_lock()
            .expect("Force stop must release the owned child lock before completing");
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "Force stop must reap the owned child before completing"
        );
        if let Some(directory) = std::env::var_os("ANIMA_TC39_CAPTURE_DIR") {
            std::fs::copy(
                &responses,
                std::path::PathBuf::from(directory)
                    .join(format!("tc42-{label}-permission-responses.jsonl")),
            )
            .unwrap();
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_mode_apply_is_bound_to_the_selected_session_and_waits_for_acknowledgement() {
    const ACK: &str = "Mode change acknowledged.";
    const REMOTE: &str = "tc43-private-remote-session-71836";
    const PRIVATE_CONFIG: &str = "tc43-private-configuration-59327";
    const PRIVATE_RESULT: &str = "tc43-private-result-field-62718";
    const PRIVATE_INPUT: &str = "tc43-private-tool-input-82946";
    let mut desktop_font = None;
    let mut desktop_pending_font = None;
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let root = tempfile::tempdir().unwrap();
        let log = root.path().join("mode.jsonl");
        let gate_path = root.path().join("mode.gate");
        let gate = std::fs::File::create(&gate_path).unwrap();
        gate.try_lock().unwrap();
        let profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let handle = profile.handle();
        run(handle.skip_onboarding()).unwrap();
        run(handle.save_acp(AcpEdit {
            name: "mode-agent".into(),
            enabled: true,
            command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
            args: Some(vec![
                "--exact".into(),
                "session_selection_agent".into(),
                "--nocapture".into(),
                "--quiet".into(),
            ]),
            env: Some(
                [
                    (REPLY_FIXTURE.into(), "mode-apply".into()),
                    (
                        "ANIMA_RUNE_ACP_MODE_LOG".into(),
                        log.to_str().unwrap().into(),
                    ),
                    (
                        "ANIMA_RUNE_ACP_MODE_GATE".into(),
                        gate_path.to_str().unwrap().into(),
                    ),
                    ("ANIMA_RUNE_ACP_MODE_PRIVATE".into(), PRIVATE_CONFIG.into()),
                ]
                .into(),
            ),
            ..AcpEdit::default()
        }))
        .unwrap();
        let mut rt = test_app_with_runtime("integrations", size, profile)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
        rt.frame(0.0);
        manual_action(&mut rt, "integrations-acp");
        until(&mut rt, |rt| {
            rt.find("acp-start-mode-agent").is_some() && rt.find("integrations-loading").is_none()
        });
        manual_action(&mut rt, "acp-start-mode-agent");
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            !value(rt, "acp-session-id").is_empty() && rt.find("integrations-loading").is_none()
        });
        let session = value(&rt, "acp-session-id");
        assert_ne!(session, REMOTE);
        assert!(
            rt.find("acp-mode-id").is_some() && rt.find("acp-set-mode").is_some(),
            "retained ACP Mode id / Apply mode user action is missing from the native view"
        );
        let alive = std::fs::OpenOptions::new()
            .write(true)
            .open(log.with_extension("alive"))
            .unwrap();
        assert!(
            alive.try_lock().is_err(),
            "the fixture must own its child lock"
        );
        let pid: u32 = std::fs::read_to_string(log.with_extension("alive"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let receipt = format!("acp-mode-receipt-{session}");
        rt.update(|_, tx| tx.scroll_into_view("acp-mode-id"));
        rt.frame(DT);
        type_into(&mut rt, "acp-mode-id", "  plan  ");
        manual_action_geometry(&mut rt, "acp-set-mode", "Apply mode", size);
        manual_action(&mut rt, "acp-set-mode");
        until(&mut rt, |_| {
            std::fs::read_to_string(&log).is_ok_and(|text| text.ends_with('\n'))
        });
        let requests: Vec<Json> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["jsonrpc"], "2.0");
        assert!(requests[0]["id"].as_u64().is_some());
        assert_eq!(requests[0]["method"], "session/set_mode");
        assert_eq!(
            requests[0]["params"],
            json!({"sessionId":REMOTE, "modeId":"plan"})
        );
        assert_eq!(value(&rt, "acp-session-id"), session);
        assert_eq!(value(&rt, "acp-mode-id"), "  plan  ");
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert_eq!(sessions[0].peer, "mode-agent");
        assert!(
            sessions[0].busy,
            "a mode request must own the existing session until its reply"
        );
        let pending = rt.accessibility_json().to_string();
        assert!(
            !pending.contains(ACK),
            "the view reported success before the agent replied"
        );
        assert!(
            !pending.contains("Current mode:"),
            "no current-mode snapshot was returned"
        );
        let pending_text =
            "Waiting for the agent to acknowledge the mode change. Force stop remains available.";
        assert!(discord_flag(
            &rt.accessibility_json(),
            "acp-set-mode",
            "disabled"
        ));
        assert!(discord_flag(
            &rt.accessibility_json(),
            "acp-prompt",
            "disabled"
        ));
        assert!(discord_flag(
            &rt.accessibility_json(),
            &format!("acp-close-{session}"),
            "disabled"
        ));
        let pending_font = manual_feedback_geometry(&mut rt, pending_text, size);
        assert!(pending_font.is_finite() && pending_font > 0.0);
        if label == "desktop" {
            desktop_pending_font = Some(pending_font);
        } else {
            assert_eq!(
                desktop_pending_font,
                Some(pending_font),
                "phone pending-mode text shrank"
            );
        }
        mode_capture(&mut rt, &format!("tc43-{label}-mode-pending"), &root);
        manual_action_geometry(
            &mut rt,
            &format!("acp-stop-{session}"),
            "Force stop agent",
            size,
        );
        mode_capture(
            &mut rt,
            &format!("tc43-{label}-mode-pending-force-stop"),
            &root,
        );
        drop(gate);
        until(&mut rt, |rt| {
            node(&rt.accessibility_json(), &receipt)
                .is_some_and(|node| node.to_string().contains(ACK))
                && rt.find("integrations-loading").is_none()
        });
        assert_eq!(value(&rt, "acp-session-id"), session);
        assert_eq!(value(&rt, "acp-mode-id"), "  plan  ");
        let sessions = run(handle.acp_sessions()).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session);
        assert!(!sessions[0].busy);
        let font = manual_feedback_geometry(&mut rt, ACK, size);
        assert!(font.is_finite() && font > 0.0);
        mode_capture(&mut rt, &format!("tc43-{label}-mode-success"), &root);
        if label == "desktop" {
            desktop_font = Some(font);
        } else {
            assert_eq!(
                Some(font),
                desktop_font,
                "phone acknowledgement text was shrunk"
            );
        }
        manual_action_geometry(&mut rt, "acp-set-mode", "Apply mode", size);
        let visible = rt.accessibility_json().to_string();
        let elements = rt.elements();
        assert!(!visible.contains("Current mode:"));
        for private in [
            REMOTE,
            PRIVATE_CONFIG,
            PRIVATE_RESULT,
            log.to_str().unwrap(),
            gate_path.to_str().unwrap(),
        ] {
            assert!(
                !visible.contains(private),
                "private mode material reached accessibility"
            );
            assert!(
                !elements
                    .iter()
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(private)),
                "private mode material reached rendered text"
            );
        }
        type_into(&mut rt, "acp-prompt-text", "Continue in this same session.");
        manual_action(&mut rt, "acp-prompt");
        until(&mut rt, |rt| {
            rt.accessibility_json()
                .to_string()
                .contains("After mode change")
        });
        let permissions = run(handle.acp_permissions()).unwrap();
        assert_eq!(
            permissions.len(),
            1,
            "mode selection must not grant session permission"
        );
        assert_eq!(permissions[0].session_id, session);
        assert!(permissions[0].can_allow_once);
        let visible = rt.accessibility_json().to_string();
        let elements = rt.elements();
        for private in [REMOTE, PRIVATE_CONFIG, PRIVATE_RESULT, PRIVATE_INPUT] {
            assert!(!visible.contains(private));
            assert!(
                !elements
                    .iter()
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains(private))
            );
        }
        manual_action(&mut rt, &format!("permission-reject-{}", permissions[0].id));
        prompt_result_finished(&mut rt);
        let received: Vec<Json> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(received.len(), 2);
        assert_eq!(received[0], requests[0]);
        assert_eq!(
            received[1],
            json!({"jsonrpc":"2.0", "id":943,
            "result":{"outcome":{"outcome":"selected", "optionId":"tc43-reject-once"}}})
        );
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("The same session remains usable after its mode change.")
        );
        assert!(node(&rt.accessibility_json(), "integration-error").is_none());
        assert_eq!(value(&rt, "acp-session-id"), session);
        prompt_result_stop(&mut rt, std::slice::from_ref(&session));
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        alive
            .try_lock()
            .expect("Force stop must release the mode agent child lock");
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "Force stop must reap the mode agent before temporary files are removed"
        );
        if let Some(directory) = std::env::var_os("ANIMA_TC39_CAPTURE_DIR") {
            std::fs::copy(
                &log,
                std::path::PathBuf::from(directory)
                    .join(format!("tc43-{label}-mode-success-wire.jsonl")),
            )
            .unwrap();
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_mode_control_agent() {
    use std::io::{BufRead, Write};
    let Some(path) = std::env::var_os("ANIMA_RUNE_ACP_MODE_CONTROL") else {
        return;
    };
    let path = std::path::PathBuf::from(path);
    let mut alive = std::fs::File::create(path.with_extension("alive")).unwrap();
    alive.try_lock().unwrap();
    writeln!(alive, "{}", std::process::id()).unwrap();
    alive.flush().unwrap();
    let mut out = std::io::stdout().lock();
    writeln!(out).unwrap();
    let mut lines = std::io::stdin().lock().lines();
    while let Some(Ok(line)) = lines.next() {
        let request: Json = serde_json::from_str(&line).unwrap();
        let method = request["method"].as_str().unwrap();
        let result = match method {
            "initialize" => json!({"protocolVersion":1}),
            "session/new" => json!({"sessionId":"tc43-private-mode-remote-90218"}),
            "session/set_config_option" => {
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path.with_extension("requests"))
                    .unwrap();
                writeln!(log, "{request}").unwrap();
                log.flush().unwrap();
                let config_id = request["params"]["configId"].as_str().unwrap();
                if matches!(config_id, "unsupported" | "rejected" | "missing") {
                    let code = match config_id {
                        "unsupported" => -32601,
                        "missing" => -32002,
                        _ => -32000,
                    };
                    writeln!(
                        out,
                        "{}",
                        json!({"jsonrpc":"2.0","id":request["id"],
                        "error":{"code":code,"message":"tc44-private-config-agent-error-17493"}})
                    )
                    .unwrap();
                    out.flush().unwrap();
                    continue;
                }
                if config_id == "exit" {
                    return;
                }
                if config_id == "permission" {
                    writeln!(out, "{}", json!({"jsonrpc":"2.0","id":946,
                        "method":"session/request_permission","params":{
                            "sessionId":request["params"]["sessionId"],
                            "toolCall":{"title":"Outside config prompt must never be offered",
                                "rawInput":{"body":"tc44-private-config-permission-input-17493"}},
                            "options":[
                                {"optionId":"tc44-control-allow","kind":"allow_once","name":"Allow once"},
                                {"optionId":"tc44-control-reject","kind":"reject_once","name":"Reject"}
                            ]
                        }})).unwrap();
                    out.flush().unwrap();
                    let Some(Ok(answer)) = lines.next() else {
                        return;
                    };
                    let answer: Json = serde_json::from_str(&answer).unwrap();
                    assert_eq!(answer["id"], 946);
                    assert_eq!(
                        answer["result"]["outcome"]["optionId"],
                        "tc44-control-reject"
                    );
                    writeln!(log, "{answer}").unwrap();
                    log.flush().unwrap();
                }
                if path.with_extension("gate").exists() {
                    let gate = std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(path.with_extension("gate"))
                        .unwrap();
                    gate.lock().unwrap();
                }
                json!({
                    "configOptions":[{
                        "id":"tc44-private-returned-config-id-81247",
                        "name":"tc44-private-returned-config-name-81247",
                        "type":"select",
                        "currentValue":"tc44-private-returned-config-value-81247",
                        "options":[{"value":"tc44-private-returned-option-81247"}]
                    }],
                    "untrusted":"tc44-private-config-result-81247"
                })
            }
            "session/close"
                if path.file_name().and_then(|name| name.to_str())
                    == Some("tc44-config-rejections") =>
            {
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path.with_extension("requests"))
                    .unwrap();
                writeln!(log, "{request}").unwrap();
                log.flush().unwrap();
                let gate = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(path.with_extension("gate"))
                    .unwrap();
                gate.lock().unwrap();
                writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc":"2.0","id":request["id"],
                    "error":{"code":-32000,"message":"Config close fixture refusal."}})
                )
                .unwrap();
                out.flush().unwrap();
                continue;
            }
            "session/prompt"
                if path.file_name().and_then(|name| name.to_str())
                    == Some("tc44-config-permission") =>
            {
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path.with_extension("requests"))
                    .unwrap();
                writeln!(log, "{request}").unwrap();
                log.flush().unwrap();
                writeln!(out, "{}", json!({"jsonrpc":"2.0","id":947,
                    "method":"session/request_permission","params":{
                        "sessionId":request["params"]["sessionId"],
                        "toolCall":{"title":"After config policy check",
                            "rawInput":{"body":"tc44-private-next-prompt-input-17493"}},
                        "options":[
                            {"optionId":"tc44-control-allow","kind":"allow_once","name":"Allow once"},
                            {"optionId":"tc44-control-reject","kind":"reject_once","name":"Reject"}
                        ]
                    }})).unwrap();
                out.flush().unwrap();
                let Some(Ok(answer)) = lines.next() else {
                    return;
                };
                let answer: Json = serde_json::from_str(&answer).unwrap();
                assert_eq!(answer["id"], 947);
                assert!(matches!(
                    answer["result"]["outcome"]["optionId"].as_str(),
                    Some("tc44-control-allow" | "tc44-control-reject")
                ));
                writeln!(log, "{answer}").unwrap();
                log.flush().unwrap();
                writeln!(out, "{}", json!({"jsonrpc":"2.0","method":"session/update","params":{
                    "sessionId":request["params"]["sessionId"],"update":{
                        "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Config prompt permission remains explicit."}
                    }}})).unwrap();
                json!({"stopReason":"end_turn"})
            }
            "session/set_mode" | "session/prompt" => {
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path.with_extension("requests"))
                    .unwrap();
                writeln!(log, "{request}").unwrap();
                log.flush().unwrap();
                let mode = request["params"]["modeId"].as_str().unwrap_or("");
                if matches!(mode, "unsupported" | "rejected") {
                    let code = if mode == "unsupported" {
                        -32601
                    } else {
                        -32000
                    };
                    writeln!(
                        out,
                        "{}",
                        json!({"jsonrpc":"2.0", "id":request["id"],
                        "error":{"code":code,"message":"tc43-private-agent-error-49127"}})
                    )
                    .unwrap();
                    out.flush().unwrap();
                    continue;
                }
                if mode == "exit" {
                    return;
                }
                if mode == "permission" || method == "session/prompt" {
                    let (id, title) = if method == "session/prompt" {
                        (945, "After mode policy check")
                    } else {
                        (944, "Outside prompt must never be offered")
                    };
                    writeln!(out, "{}", json!({"jsonrpc":"2.0","id":id,
                        "method":"session/request_permission","params":{
                            "sessionId":request["params"]["sessionId"],
                            "toolCall":{"title":title,"rawInput":{"body":"tc43-private-mode-input-39124"}},
                            "options":[
                                {"optionId":"tc43-control-allow","kind":"allow_once","name":"Allow once"},
                                {"optionId":"tc43-control-reject","kind":"reject_once","name":"Reject"}
                            ]
                        }})).unwrap();
                    out.flush().unwrap();
                    let Some(Ok(answer)) = lines.next() else {
                        return;
                    };
                    let answer: Json = serde_json::from_str(&answer).unwrap();
                    assert_eq!(answer["id"], id);
                    assert_eq!(
                        answer["result"]["outcome"]["optionId"],
                        "tc43-control-reject"
                    );
                    writeln!(log, "{answer}").unwrap();
                    log.flush().unwrap();
                }
                if method == "session/prompt" {
                    writeln!(out, "{}", json!({"jsonrpc":"2.0","method":"session/update","params":{
                        "sessionId":request["params"]["sessionId"],"update":{
                            "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Prompt policy remains explicit."}
                        }}})).unwrap();
                    json!({"stopReason":"end_turn"})
                } else {
                    if path.with_extension("gate").exists() {
                        let gate = std::fs::OpenOptions::new()
                            .read(true)
                            .write(true)
                            .open(path.with_extension("gate"))
                            .unwrap();
                        gate.lock().unwrap();
                    }
                    json!({"untrusted":"tc43-private-mode-result-74518"})
                }
            }
            _ => continue,
        };
        writeln!(
            out,
            "{}",
            json!({"jsonrpc":"2.0","id":request["id"],"result":result})
        )
        .unwrap();
        out.flush().unwrap();
    }
}

#[cfg(target_os = "linux")]
fn mode_ui_app(
    size: (f32, f32),
    names: &[&str],
) -> (
    tempfile::TempDir,
    anima_runtime::RuntimeHandle,
    Runtime<State>,
    Vec<String>,
) {
    let root = tempfile::tempdir().unwrap();
    let profile = Profile::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    for name in names {
        run(handle.save_acp(AcpEdit {
            name: (*name).into(),
            enabled: true,
            command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
            args: Some(vec![
                "--exact".into(),
                "acp_mode_control_agent".into(),
                "--nocapture".into(),
                "--quiet".into(),
            ]),
            env: Some(
                [(
                    "ANIMA_RUNE_ACP_MODE_CONTROL".into(),
                    root.path().join(name).to_str().unwrap().into(),
                )]
                .into(),
            ),
            ..AcpEdit::default()
        }))
        .unwrap();
    }
    let mut rt = test_app_with_runtime("integrations", size, profile)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    rt.frame(0.0);
    manual_action(&mut rt, "integrations-acp");
    let mut ids = Vec::new();
    for name in names {
        until(&mut rt, |rt| {
            rt.find(&format!("acp-start-{name}")).is_some()
                && rt.find("integrations-loading").is_none()
        });
        manual_action(&mut rt, &format!("acp-start-{name}"));
        manual_action(&mut rt, "integration-confirm-accept");
        until(&mut rt, |rt| {
            rt.find("integrations-loading").is_none()
                && !value(rt, "acp-session-id").is_empty()
                && !ids.contains(&value(rt, "acp-session-id"))
        });
        ids.push(value(&rt, "acp-session-id"));
    }
    (root, handle, rt, ids)
}

#[cfg(target_os = "linux")]
fn mode_capture(rt: &mut Runtime<State>, name: &str, root: &tempfile::TempDir) {
    let private = ["tc43-private-", root.path().to_str().unwrap()];
    let accessible = rt.accessibility_json().to_string();
    let elements = rt.elements();
    for value in private {
        assert!(
            !accessible.contains(value),
            "private mode data reached accessibility"
        );
        assert!(
            !elements
                .iter()
                .filter_map(|element| element.text.as_deref())
                .any(|text| text.contains(value)),
            "private mode data reached rendered text"
        );
    }
    manual_capture(rt, name);
    if let Some(directory) = std::env::var_os("ANIMA_TC39_CAPTURE_DIR") {
        let captured = std::fs::read_to_string(
            std::path::PathBuf::from(directory).join(format!("{name}.json")),
        )
        .unwrap();
        for value in private {
            assert!(
                !captured.contains(value),
                "private mode data reached the captured frame"
            );
        }
    }
}

#[cfg(target_os = "linux")]
fn mode_requests(root: &tempfile::TempDir, name: &str) -> Vec<Json> {
    let path = root.path().join(name).with_extension("requests");
    if !path.exists() {
        return Vec::new();
    }
    let text = std::fs::read_to_string(path).unwrap();
    // The child can be between write_fmt calls; only newline-committed records
    // are observable wire events. Malformed complete records still fail loudly.
    text.split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[cfg(target_os = "linux")]
fn finish_mode_test(
    root: &tempfile::TempDir,
    handle: &anima_runtime::RuntimeHandle,
    rt: &mut Runtime<State>,
    ids: &[String],
    names: &[&str],
    label: &str,
    namespace: &str,
) {
    let live = run(handle.acp_sessions()).unwrap();
    let remaining: Vec<String> = ids
        .iter()
        .filter(|id| live.iter().any(|session| &session.id == *id))
        .cloned()
        .collect();
    prompt_result_stop(rt, &remaining);
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
    assert!(run(handle.acp_permissions()).unwrap().is_empty());
    for name in names {
        let path = root.path().join(name);
        released(&path.with_extension("alive"));
        let pid = std::fs::read_to_string(path.with_extension("alive")).unwrap();
        assert!(!std::path::Path::new(&format!("/proc/{}", pid.trim())).exists());
        if let Some(directory) = std::env::var_os("ANIMA_TC39_CAPTURE_DIR")
            && path.with_extension("requests").exists()
        {
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::copy(
                path.with_extension("requests"),
                std::path::PathBuf::from(directory)
                    .join(format!("{namespace}-{label}-{name}-wire.jsonl")),
            )
            .unwrap();
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_mode_blank_and_safe_rejections_preserve_the_live_session_and_allow_retry() {
    let mut desktop_font = None;
    let mut desktop_result_fonts = std::collections::BTreeMap::new();
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let (root, handle, mut rt, ids) = mode_ui_app(size, &["first"]);
        let registry = ProfilePaths::preview(root.path())
            .unwrap()
            .data
            .join("acp.json");
        let before = std::fs::read(&registry).unwrap();
        for blank in ["", " \t "] {
            if !blank.is_empty() {
                type_into(&mut rt, "acp-mode-id", blank);
            }
            manual_action(&mut rt, "acp-set-mode");
            assert!(
                rt.accessibility_json()
                    .to_string()
                    .contains("Enter a mode id first.")
            );
            assert!(mode_requests(&root, "first").is_empty());
            assert!(!run(handle.acp_sessions()).unwrap()[0].busy);
        }
        let font = manual_feedback_geometry(&mut rt, "Enter a mode id first.", size);
        if label == "desktop" {
            desktop_font = Some(font);
        } else {
            assert_eq!(desktop_font, Some(font), "phone blank-mode feedback shrank");
        }
        mode_capture(&mut rt, &format!("tc43-{label}-mode-blank"), &root);
        assert!(matches!(
            run(handle.acp_set_mode(&ids[0], " \n ".into())),
            Err(IntegrationError::Invalid)
        ));
        assert!(matches!(
            run(handle.acp_set_mode("missing-handle", "plan".into())),
            Err(IntegrationError::NotFound)
        ));
        for (mode, expected) in [
            (
                "unsupported",
                "This agent does not support session mode changes.",
            ),
            (
                "rejected",
                "The integration failed. Check that the program is installed or the service is accessible, then try again.",
            ),
            ("plan", "Mode change acknowledged."),
        ] {
            type_into(&mut rt, "acp-mode-id", mode);
            manual_action(&mut rt, "acp-set-mode");
            until(&mut rt, |rt| {
                rt.accessibility_json().to_string().contains(expected)
                    && rt.find("integrations-loading").is_none()
            });
            assert_eq!(value(&rt, "acp-session-id"), ids[0]);
            let sessions = run(handle.acp_sessions()).unwrap();
            assert_eq!(sessions.len(), 1);
            assert_eq!(sessions[0].id, ids[0]);
            assert!(!sessions[0].busy);
            assert_eq!(std::fs::read(&registry).unwrap(), before);
            manual_action_geometry(&mut rt, "acp-set-mode", "Apply mode", size);
            let font = manual_feedback_geometry(&mut rt, expected, size);
            assert!(font.is_finite() && font > 0.0);
            if label == "desktop" {
                desktop_result_fonts.insert(mode, font);
            } else {
                assert_eq!(
                    desktop_result_fonts.get(mode),
                    Some(&font),
                    "phone {mode} feedback shrank"
                );
            }
            let visible = rt.accessibility_json().to_string();
            assert!(!visible.contains("tc43-private-"));
            assert!(!visible.contains("Current mode:"));
            assert!(
                !rt.elements()
                    .iter()
                    .filter_map(|element| element.text.as_deref())
                    .any(|text| text.contains("tc43-private-"))
            );
            if mode == "unsupported" {
                mode_capture(&mut rt, &format!("tc43-{label}-mode-safe-rejection"), &root);
            }
        }
        let requests = mode_requests(&root, "first");
        assert_eq!(requests.len(), 3);
        for (request, mode) in requests.iter().zip(["unsupported", "rejected", "plan"]) {
            assert_eq!(request["method"], "session/set_mode");
            assert_eq!(
                request["params"],
                json!({"sessionId":"tc43-private-mode-remote-90218","modeId":mode})
            );
        }
        finish_mode_test(
            &root,
            &handle,
            &mut rt,
            &ids,
            &["first"],
            &format!("{label}-mode-rejections"),
            "tc43",
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_mode_denies_permission_during_rpc_without_changing_the_next_prompt_policy() {
    let (root, handle, mut rt, ids) = mode_ui_app(SIZE, &["first"]);
    type_into(&mut rt, "acp-mode-id", "permission");
    manual_action(&mut rt, "acp-set-mode");
    until(&mut rt, |rt| {
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Outside prompt must never be offered")
        );
        rt.accessibility_json()
            .to_string()
            .contains("Mode change acknowledged.")
            && rt.find("integrations-loading").is_none()
    });
    let requests = mode_requests(&root, "first");
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1],
        json!({"jsonrpc":"2.0","id":944,
        "result":{"outcome":{"outcome":"selected","optionId":"tc43-control-reject"}}})
    );
    type_into(
        &mut rt,
        "acp-prompt-text",
        "Check explicit permission after the mode acknowledgement.",
    );
    manual_action(&mut rt, "acp-prompt");
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("After mode policy check")
    });
    let permissions = run(handle.acp_permissions()).unwrap();
    assert_eq!(permissions.len(), 1);
    assert_eq!(permissions[0].session_id, ids[0]);
    assert!(
        permissions[0].can_allow_once,
        "mode RPC silently changed Prompt policy"
    );
    assert!(
        matches!(
            run(handle.acp_set_mode(&ids[0], "review".into())),
            Err(IntegrationError::Busy)
        ),
        "a prompt's permission wait did not retain shared admission"
    );
    assert_eq!(
        mode_requests(&root, "first")
            .iter()
            .filter(|request| request["method"] == "session/set_mode")
            .count(),
        1
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("tc43-private-")
    );
    manual_action(&mut rt, &format!("permission-reject-{}", permissions[0].id));
    prompt_result_finished(&mut rt);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Prompt policy remains explicit.")
    );
    let requests = mode_requests(&root, "first");
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[2]["method"], "session/prompt");
    assert_eq!(requests[3]["id"], 945);
    assert_eq!(
        requests[3]["result"]["outcome"]["optionId"],
        "tc43-control-reject"
    );
    finish_mode_test(
        &root,
        &handle,
        &mut rt,
        &ids,
        &["first"],
        "mode-permission",
        "tc43",
    );
}

#[cfg(target_os = "linux")]
#[test]
fn held_acp_mode_apply_cannot_follow_a_replaced_draft_target_or_visit() {
    for route in [
        "draft",
        "selection",
        "manual",
        "visit",
        "coalesced-visit",
        "tab",
        "editor",
    ] {
        let (root, handle, mut rt, ids) = mode_ui_app(SIZE, &["first", "second"]);
        manual_action(&mut rt, &format!("acp-select-{}", ids[0]));
        type_into(&mut rt, "acp-mode-id", "plan");
        let gate = close_gate(&root, "first");
        rt.update(|_, tx| tx.scroll_to_y("integrations-scroll", 0.0));
        rt.frame(DT);
        rt.update(|_, tx| tx.scroll_into_view("acp-set-mode"));
        rt.frame(DT);
        rt.settle_all();
        let (x, y) = rt.find("acp-set-mode").unwrap();
        let original = rt
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some("acp-set-mode")
            })
            .unwrap();
        assert!(
            !original.disabled && original.visible[2] >= 48.0 && original.visible[3] >= 48.0,
            "held Down needs an enabled, visible touch target on {route}"
        );
        assert!(
            x >= original.visible[0]
                && x <= original.visible[0] + original.visible[2]
                && y >= original.visible[1]
                && y <= original.visible[1] + original.visible[3],
            "held Down is outside the ancestor-clipped target on {route}"
        );
        rt.pointer_down(x, y);
        rt.frame(DT);
        assert!(rt.pressing());
        match route {
            "draft" => {
                type_into(&mut rt, "acp-mode-id", "review");
                type_into(&mut rt, "acp-mode-id", "plan");
            }
            "selection" => {
                close_keyboard_activate(&mut rt, &format!("acp-select-{}", ids[1]));
                close_keyboard_activate(&mut rt, &format!("acp-select-{}", ids[0]));
            }
            "manual" => {
                type_into(&mut rt, "acp-session-id", &ids[1]);
                type_into(&mut rt, "acp-session-id", &ids[0]);
            }
            "tab" => {
                close_keyboard_activate(&mut rt, "integrations-mcp");
                close_keyboard_activate(&mut rt, "integrations-acp");
            }
            "editor" => {
                close_keyboard_activate(&mut rt, "acp-edit-first");
                close_keyboard_activate(&mut rt, "integration-editor-cancel");
            }
            _ => {
                rt.update(|s, _| s.navigate(Screen::Settings));
                if route == "visit" {
                    rt.frame(DT);
                }
                rt.update(|s, _| s.navigate(Screen::Integrations));
                rt.frame(DT);
            }
        }
        until(&mut rt, |rt| {
            rt.find("acp-set-mode").is_some() && rt.find("integrations-loading").is_none()
        });
        rt.update(|_, tx| tx.scroll_to_y("integrations-scroll", 0.0));
        rt.frame(DT);
        rt.update(|_, tx| tx.scroll_into_view("acp-set-mode"));
        rt.frame(DT);
        rt.settle_all();
        let button = rt
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some("acp-set-mode")
            })
            .unwrap();
        assert!(
            !button.disabled && button.visible[2] >= 48.0 && button.visible[3] >= 48.0,
            "held replacement needs an enabled, visible touch target on {route}"
        );
        assert!(
            x >= button.rect[0]
                && x <= button.rect[0] + button.rect[2]
                && y >= button.rect[1]
                && y <= button.rect[1] + button.rect[3]
                && x >= button.visible[0]
                && x <= button.visible[0] + button.visible[2]
                && y >= button.visible[1]
                && y <= button.visible[1] + button.visible[3],
            "held replacement moved outside the original point or ancestor clip on {route}"
        );
        rt.pointer_up(x, y);
        rt.frame(DT);
        assert!(
            mode_requests(&root, "first").is_empty(),
            "stale held Up dispatched on {route}"
        );
        assert!(mode_requests(&root, "second").is_empty());
        assert!(
            !run(handle.acp_sessions())
                .unwrap()
                .iter()
                .any(|session| session.busy)
        );
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Mode change acknowledged.")
        );
        assert!(!discord_flag(
            &rt.accessibility_json(),
            "acp-set-mode",
            "disabled"
        ));
        manual_action(&mut rt, "acp-set-mode");
        until(&mut rt, |_| !mode_requests(&root, "first").is_empty());
        assert_eq!(mode_requests(&root, "first").len(), 1);
        drop(gate);
        until(&mut rt, |rt| {
            rt.accessibility_json()
                .to_string()
                .contains("Mode change acknowledged.")
                && rt.find("integrations-loading").is_none()
        });
        finish_mode_test(
            &root,
            &handle,
            &mut rt,
            &ids,
            &["first", "second"],
            &format!("mode-held-{route}"),
            "tc43",
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_mode_abandoned_target_drains_without_relabeling_or_clearing_a_new_operation() {
    let (root, handle, mut rt, ids) = mode_ui_app(SIZE, &["first", "second"]);
    let first = close_gate(&root, "first");
    let second = close_gate(&root, "second");
    manual_action(&mut rt, &format!("acp-select-{}", ids[0]));
    type_into(&mut rt, "acp-mode-id", "plan");
    manual_action(&mut rt, "acp-set-mode");
    assert!(discord_flag(
        &rt.accessibility_json(),
        "acp-set-mode",
        "disabled"
    ));
    until(&mut rt, |_| !mode_requests(&root, "first").is_empty());
    for busy in [
        run(handle.acp_set_config_option(
            &ids[0],
            "model".into(),
            SessionConfigValue::Boolean(false),
        )),
        run(handle.acp_set_mode(&ids[0], "review".into())).map(|_| ()),
        run(handle.acp_prompt(&ids[0], "must not dispatch".into())).map(|_| ()),
        run(handle.acp_close_session(&ids[0])).map(|_| ()),
    ] {
        assert!(matches!(busy, Err(IntegrationError::Busy)));
    }
    let foreign =
        Profile::open(ProfilePaths::preview(&root.path().join("foreign")).unwrap()).unwrap();
    assert!(matches!(
        run(foreign.handle().acp_set_mode(&ids[0], "plan".into())),
        Err(IntegrationError::NotFound)
    ));
    run(foreign.shutdown()).unwrap();
    drop(foreign);
    type_into(&mut rt, "acp-mode-id", "new draft");
    let select_second_key = format!("acp-select-{}", ids[1]);
    until(&mut rt, |rt| {
        rt.elements().iter().any(|element| {
            !element.exiting
                && !element.flying
                && !element.disabled
                && element.key.as_deref() == Some(select_second_key.as_str())
        })
    });
    rt.update(|_, tx| {
        tx.scroll_into_view(select_second_key.as_str());
        tx.focus(select_second_key.as_str(), true);
    });
    rt.frame(DT);
    assert!(
        discord_flag(&rt.accessibility_json(), &select_second_key, "focused"),
        "target B must own the sole Enter: expected={select_second_key:?}",
    );
    rt.key(Key::Enter.into());
    rt.frame(DT);
    assert_eq!(
        value(&rt, "acp-session-id"),
        ids[1],
        "selecting target B did not update the selected session before mode Apply"
    );
    type_into(&mut rt, "acp-mode-id", "plan");
    let deadline = Instant::now() + Duration::from_secs(3);
    while !rt.elements().iter().any(|element| {
        !element.exiting
            && !element.flying
            && !element.disabled
            && element.key.as_deref() == Some("acp-set-mode")
    }) {
        assert!(
            Instant::now() < deadline,
            "target B Apply did not become ready: selected={:?}; expected={:?}; apply(disabled, exiting, flying, visible, rect)={:?}; runtime_sessions(id, busy)={:?}; public_view={}",
            value(&rt, "acp-session-id"),
            ids[1],
            rt.elements()
                .into_iter()
                .filter(|element| element.key.as_deref() == Some("acp-set-mode"))
                .map(|element| (
                    element.disabled,
                    element.exiting,
                    element.flying,
                    element.visible,
                    element.rect,
                ))
                .collect::<Vec<_>>(),
            run(handle.acp_sessions()).map(|sessions| sessions
                .into_iter()
                .map(|session| (session.id, session.busy))
                .collect::<Vec<_>>()),
            rt.accessibility_json(),
        );
        std::thread::yield_now();
        rt.frame(DT);
    }
    manual_action(&mut rt, "acp-set-mode");
    until(&mut rt, |_| !mode_requests(&root, "second").is_empty());
    assert_eq!(value(&rt, "acp-session-id"), ids[1]);
    drop(first);
    until(&mut rt, |_| {
        !run(handle.acp_sessions())
            .unwrap()
            .iter()
            .find(|session| session.id == ids[0])
            .unwrap()
            .busy
    });
    assert!(
        run(handle.acp_sessions())
            .unwrap()
            .iter()
            .find(|session| session.id == ids[1])
            .unwrap()
            .busy
    );
    assert!(discord_flag(
        &rt.accessibility_json(),
        "acp-set-mode",
        "disabled"
    ));
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Mode change acknowledged.")
    );
    assert!(
        node(
            &rt.accessibility_json(),
            &format!("acp-mode-receipt-{}", ids[0])
        )
        .is_none()
    );
    assert_eq!(mode_requests(&root, "first").len(), 1);
    drop(second);
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Mode change acknowledged.")
            && rt.find("integrations-loading").is_none()
    });
    assert_eq!(value(&rt, "acp-session-id"), ids[1]);
    assert_eq!(value(&rt, "acp-mode-id"), "plan");
    finish_mode_test(
        &root,
        &handle,
        &mut rt,
        &ids,
        &["first", "second"],
        "mode-stale-target",
        "tc43",
    );
}

#[cfg(target_os = "linux")]
#[test]
fn acp_mode_abandoned_visit_keeps_its_draft_and_drains_before_a_fresh_apply() {
    for route in ["visit", "coalesced-visit"] {
        let (root, handle, mut rt, ids) = mode_ui_app(SIZE, &["first"]);
        let gate = close_gate(&root, "first");
        type_into(&mut rt, "acp-mode-id", "plan");
        type_into(
            &mut rt,
            "acp-prompt-text",
            "Keep this prompt draft across the mode visit.",
        );
        manual_action(&mut rt, "acp-set-mode");
        until(&mut rt, |_| !mode_requests(&root, "first").is_empty());
        rt.update(|s, _| s.navigate(Screen::Settings));
        if route == "visit" {
            rt.frame(DT);
        }
        rt.update(|s, _| s.navigate(Screen::Integrations));
        until(&mut rt, |rt| {
            rt.find("acp-set-mode").is_some() && rt.find("integrations-loading").is_none()
        });
        assert_eq!(value(&rt, "acp-mode-id"), "plan");
        assert_eq!(
            value(&rt, "acp-prompt-text"),
            "Keep this prompt draft across the mode visit."
        );
        assert!(run(handle.acp_sessions()).unwrap()[0].busy);
        assert!(discord_flag(
            &rt.accessibility_json(),
            "acp-set-mode",
            "disabled"
        ));
        assert!(
            node(
                &rt.accessibility_json(),
                &format!("acp-mode-receipt-{}", ids[0])
            )
            .is_none()
        );
        drop(gate);
        until(&mut rt, |rt| {
            !run(handle.acp_sessions()).unwrap()[0].busy
                && !discord_flag(&rt.accessibility_json(), "acp-set-mode", "disabled")
        });
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Mode change acknowledged.")
        );
        manual_action(&mut rt, "acp-set-mode");
        until(&mut rt, |rt| {
            rt.accessibility_json()
                .to_string()
                .contains("Mode change acknowledged.")
                && rt.find("integrations-loading").is_none()
        });
        assert_eq!(mode_requests(&root, "first").len(), 2);
        finish_mode_test(
            &root,
            &handle,
            &mut rt,
            &ids,
            &["first"],
            &format!("mode-abandoned-{route}"),
            "tc43",
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_mode_transport_failure_retires_the_session_before_safe_feedback() {
    let mut desktop_font = None;
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let (root, handle, mut rt, ids) = mode_ui_app(size, &["first"]);
        type_into(&mut rt, "acp-mode-id", "exit");
        manual_action(&mut rt, "acp-set-mode");
        let error = "The integration failed. Check that the program is installed or the service is accessible, then try again.";
        until(&mut rt, |rt| {
            node(
                &rt.accessibility_json(),
                &format!("acp-mode-receipt-{}", ids[0]),
            )
            .is_some_and(|receipt| receipt.to_string().contains(error))
                && rt.find("integrations-loading").is_none()
        });
        assert!(run(handle.acp_sessions()).unwrap().is_empty());
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        assert!(matches!(
            run(handle.acp_set_mode(&ids[0], "plan".into())),
            Err(IntegrationError::NotFound)
        ));
        assert!(discord_flag(
            &rt.accessibility_json(),
            "acp-set-mode",
            "disabled"
        ));
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Mode change acknowledged.")
        );
        assert_eq!(
            mode_requests(&root, "first").len(),
            1,
            "stale handle respawned the failed agent"
        );
        let font = manual_feedback_geometry(&mut rt, error, size);
        if label == "desktop" {
            desktop_font = Some(font);
        } else {
            assert_eq!(
                desktop_font,
                Some(font),
                "phone transport-failure feedback shrank"
            );
        }
        mode_capture(
            &mut rt,
            &format!("tc43-{label}-mode-transport-error"),
            &root,
        );
        finish_mode_test(
            &root,
            &handle,
            &mut rt,
            &ids,
            &["first"],
            &format!("{label}-mode-transport-error"),
            "tc43",
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_mode_force_stop_remains_available_while_the_agent_withholds_its_reply() {
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let (root, handle, mut rt, ids) = mode_ui_app(size, &["first"]);
        let gate = close_gate(&root, "first");
        type_into(&mut rt, "acp-mode-id", "plan");
        manual_action(&mut rt, "acp-set-mode");
        until(&mut rt, |_| !mode_requests(&root, "first").is_empty());
        manual_action_geometry(
            &mut rt,
            &format!("acp-stop-{}", ids[0]),
            "Force stop agent",
            size,
        );
        mode_capture(
            &mut rt,
            &format!("tc43-{label}-mode-force-stop-action"),
            &root,
        );
        manual_action(&mut rt, &format!("acp-stop-{}", ids[0]));
        until(&mut rt, |rt| {
            rt.find(&format!("acp-select-{}", ids[0])).is_none()
                && rt.find("integrations-loading").is_none()
        });
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Mode change acknowledged.")
        );
        assert_eq!(mode_requests(&root, "first").len(), 1);
        finish_mode_test(
            &root,
            &handle,
            &mut rt,
            &ids,
            &["first"],
            &format!("{label}-mode-force-stop"),
            "tc43",
        );
        drop(gate);
    }
}

#[cfg(target_os = "linux")]
fn finish_config_test(
    root: &tempfile::TempDir,
    handle: anima_runtime::RuntimeHandle,
    mut rt: Runtime<State>,
    ids: &[String],
    names: &[&str],
    label: &str,
) {
    finish_mode_test(root, &handle, &mut rt, ids, names, label, "tc44");
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    assert!(matches!(
        ownership.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(handle);
    rt.request_quit(rune::QuitReason::User);
    until(&mut rt, |rt| {
        assert!(
            rt.find("retry-close").is_none(),
            "config test could not finish profile shutdown"
        );
        if rt.state.runtime_handle().is_some() {
            return false;
        }
        match ownership.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(error) => panic!("config test could not observe profile release: {error:?}"),
        }
    });
    let reopened = reopen_profile(&paths, ownership);
    drop(rt);
    assert!(run(reopened.handle().acp_sessions()).unwrap().is_empty());
    run(reopened.shutdown()).unwrap();
}

#[cfg(target_os = "linux")]
fn config_wait(rt: &mut Runtime<State>, message: &str) {
    until(rt, |rt| {
        rt.accessibility_json().to_string().contains(message)
            && rt.find("integrations-loading").is_none()
    });
}

#[cfg(target_os = "linux")]
fn config_capture(rt: &mut Runtime<State>, root: &tempfile::TempDir, name: &str) {
    let private = [
        "tc43-private-",
        "tc44-private-",
        root.path().to_str().unwrap(),
    ];
    for value in private {
        assert!(
            !rt.accessibility_json().to_string().contains(value),
            "private config data reached accessibility"
        );
        assert!(
            !rt.elements()
                .iter()
                .filter_map(|element| element.text.as_deref())
                .any(|text| text.contains(value)),
            "private config data reached rendered text"
        );
    }
    manual_capture(rt, name);
    if let Some(directory) = std::env::var_os("ANIMA_TC39_CAPTURE_DIR") {
        let captured = std::fs::read_to_string(
            std::path::PathBuf::from(directory).join(format!("{name}.json")),
        )
        .unwrap();
        for value in private {
            assert!(
                !captured.contains(value),
                "private config data reached the captured frame"
            );
        }
    }
}

#[cfg(target_os = "linux")]
fn config_feedback(
    rt: &mut Runtime<State>,
    root: &tempfile::TempDir,
    frame: (&str, (f32, f32)),
    case: &str,
    message: &str,
    fonts: &mut std::collections::BTreeMap<String, f32>,
) {
    let (label, size) = frame;
    let font = manual_feedback_geometry(rt, message, size);
    if label == "desktop" {
        fonts.insert(case.to_owned(), font);
    } else {
        assert_eq!(
            fonts.get(case),
            Some(&font),
            "phone config feedback shrank for {case}"
        );
    }
    config_capture(rt, root, &format!("tc44-{label}-config-{case}"));
}

#[cfg(target_os = "linux")]
fn config_controls_geometry(rt: &mut Runtime<State>, size: (f32, f32)) {
    for key in ["acp-config-id", "acp-config-value"] {
        rt.update(|_, tx| tx.scroll_into_view(key));
        rt.frame(DT);
        rt.settle_all();
        rt.frame(0.0);
        let field = rt
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting && !element.flying && element.key.as_deref() == Some(key)
            })
            .unwrap();
        assert!(!field.disabled && (field.scale - 1.0).abs() < 0.001);
        assert!(field.visible[2] >= 48.0 && field.visible[3] >= 48.0);
        for (visible, raw) in field.visible.into_iter().zip(field.rect) {
            assert!(
                (visible - raw).abs() < 0.5,
                "config editor is ancestor-clipped"
            );
        }
        let [x, y, width, height] = field.visible;
        assert!(x >= 0.0 && y >= 0.0 && x + width <= size.0 + 0.5 && y + height <= size.1 + 0.5);
    }
    manual_action_geometry(rt, "acp-config-boolean", "Boolean value", size);
    manual_action_geometry(rt, "acp-set-config", "Apply config", size);
}

#[cfg(target_os = "linux")]
#[test]
fn acp_config_apply_is_bound_to_the_selected_session_and_waits_for_acknowledgement() {
    let mut fonts = std::collections::BTreeMap::new();
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let (root, handle, mut rt, ids) = mode_ui_app(size, &["tc44-config-first"]);
        let controls_present = [
            "acp-config-id",
            "acp-config-value",
            "acp-config-boolean",
            "acp-set-config",
        ]
        .iter()
        .all(|key| rt.find(key).is_some());
        if !controls_present {
            finish_config_test(
                &root,
                handle,
                rt,
                &ids,
                &["tc44-config-first"],
                &format!("{label}-config-missing-controls"),
            );
            assert!(
                controls_present,
                "retained ACP Config id / Config value / Apply config user action is missing from the native view"
            );
            return;
        }

        config_controls_geometry(&mut rt, size);
        let gate = close_gate(&root, "tc44-config-first");
        let mut gate = Some(gate);
        let config_id = "\u{2003}model\u{2003}";
        let config_value = "\u{2003}gpt-x\u{2003}";
        assert_eq!(value(&rt, "acp-session-id"), ids[0]);
        type_into(&mut rt, "acp-config-id", config_id);
        type_into(&mut rt, "acp-config-value", config_value);
        manual_action_geometry(&mut rt, "acp-set-config", "Apply config", size);
        manual_action(&mut rt, "acp-set-config");
        until(&mut rt, |_| {
            !mode_requests(&root, "tc44-config-first").is_empty()
        });
        let requests = mode_requests(&root, "tc44-config-first");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["method"], "session/set_config_option");
        assert_eq!(
            requests[0]["params"],
            json!({
                "sessionId":"tc43-private-mode-remote-90218",
                "configId":"model",
                "value":"gpt-x"
            })
        );

        for acknowledged in [false, true] {
            if !acknowledged {
                for busy in [
                    run(handle.acp_set_config_option(
                        &ids[0],
                        "model".into(),
                        SessionConfigValue::Boolean(false),
                    )),
                    run(handle.acp_set_mode(&ids[0], "review".into())),
                    run(handle.acp_prompt(&ids[0], "must not dispatch".into())).map(|_| ()),
                    run(handle.acp_close_session(&ids[0])).map(|_| ()),
                ] {
                    assert!(matches!(busy, Err(IntegrationError::Busy)));
                }
                for key in [
                    "acp-prompt".to_owned(),
                    "acp-set-mode".to_owned(),
                    format!("acp-close-{}", ids[0]),
                ] {
                    assert!(discord_flag(&rt.accessibility_json(), &key, "disabled"));
                }
            }
            if acknowledged {
                drop(gate.take());
                until(&mut rt, |rt| {
                    rt.accessibility_json()
                        .to_string()
                        .contains("Config change acknowledged.")
                        && rt.find("integrations-loading").is_none()
                });
            }
            let accessible = rt.accessibility_json().to_string();
            assert_eq!(
                accessible.contains("Config change acknowledged."),
                acknowledged,
                "config completion must wait for the agent acknowledgement"
            );
            assert_eq!(
                discord_flag(&rt.accessibility_json(), "acp-set-config", "disabled"),
                !acknowledged
            );
            assert!(!discord_flag(
                &rt.accessibility_json(),
                &format!("acp-stop-{}", ids[0]),
                "disabled"
            ));
            let sessions = run(handle.acp_sessions()).unwrap();
            assert_eq!(sessions.len(), 1);
            assert_eq!(sessions[0].id, ids[0]);
            assert_eq!(sessions[0].busy, !acknowledged);
            assert_eq!(value(&rt, "acp-session-id"), ids[0]);
            assert_eq!(value(&rt, "acp-config-id"), config_id);
            assert_eq!(value(&rt, "acp-config-value"), config_value);
            let (case, message) = if acknowledged {
                ("success", "Config change acknowledged.")
            } else {
                (
                    "pending",
                    "Waiting for the agent to acknowledge the config change. Force stop remains available.",
                )
            };
            config_feedback(&mut rt, &root, (label, size), case, message, &mut fonts);
        }
        assert_eq!(mode_requests(&root, "tc44-config-first").len(), 1);
        drop(gate);
        finish_config_test(
            &root,
            handle,
            rt,
            &ids,
            &["tc44-config-first"],
            &format!("{label}-config-apply"),
        );
    }
}

#[cfg(target_os = "linux")]
enum ConfigValidationCase {
    BlankId,
    BlankValue,
    InvalidBoolean,
}

#[cfg(target_os = "linux")]
fn config_validation(case: ConfigValidationCase) {
    let (name, message, inputs): (&str, &str, &[(&str, &str, bool)]) = match case {
        ConfigValidationCase::BlankId => (
            "blank-id",
            "Enter a config id first.",
            &[
                ("", "gpt-x", false),
                ("", "yes", true),
                ("\u{2003}\u{2002}", "yes", true),
                ("\u{2003}", "", true),
            ],
        ),
        ConfigValidationCase::BlankValue => (
            "blank-value",
            "Enter a config value first.",
            &[
                ("model", "", false),
                ("\u{2003}model\u{2003}", "\u{2003}\u{2002}", false),
            ],
        ),
        ConfigValidationCase::InvalidBoolean => (
            "invalid-boolean",
            "Enter true or false for a boolean config value.",
            &[
                ("telemetry", "yes", true),
                ("model", "yes", true),
                ("model", "1", true),
                ("model", "", true),
                ("model", "\u{2003}\u{2002}", true),
            ],
        ),
    };
    let mut fonts = std::collections::BTreeMap::new();
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let names = ["tc44-config-validation"];
        let (root, handle, mut rt, ids) = mode_ui_app(size, &names);
        let registry = ProfilePaths::preview(root.path())
            .unwrap()
            .data
            .join("acp.json");
        let before = std::fs::read(&registry).unwrap();
        config_controls_geometry(&mut rt, size);
        for &(id, value, boolean) in inputs {
            if discord_flag(&rt.accessibility_json(), "acp-config-boolean", "checked") != boolean {
                manual_action(&mut rt, "acp-config-boolean");
            }
            for (key, text) in [("acp-config-id", id), ("acp-config-value", value)] {
                if text.is_empty() {
                    rt.update(|_, tx| tx.scroll_into_view(key));
                    rt.frame(DT);
                    rt.update(|_, tx| tx.focus(key, true));
                    rt.frame(DT);
                    let tree = rt.accessibility_json();
                    assert!(
                        discord_flag(node(&tree, key).unwrap(), "input", "focused"),
                        "{label}/{name}: {key}/input is not focused"
                    );
                    rt.key(KeyEvent::from(Key::Command('a')));
                    rt.key(KeyEvent::from(Key::Backspace));
                    rt.frame(DT);
                } else {
                    type_into(&mut rt, key, text);
                }
            }
            manual_action(&mut rt, "acp-set-config");
            assert!(rt.accessibility_json().to_string().contains(message));
            assert!(mode_requests(&root, names[0]).is_empty());
            assert!(!run(handle.acp_sessions()).unwrap()[0].busy);
            assert_eq!(
                value_of_config_draft(&rt),
                (id.to_owned(), value.to_owned(), boolean)
            );
        }
        config_feedback(&mut rt, &root, (label, size), name, message, &mut fonts);
        type_into(&mut rt, "acp-config-id", "model");
        let boolean = inputs.last().unwrap().2;
        let corrected = if boolean { "FALSE" } else { "precise" };
        type_into(&mut rt, "acp-config-value", corrected);
        manual_action(&mut rt, "acp-set-config");
        config_wait(&mut rt, "Config change acknowledged.");
        let requests = mode_requests(&root, names[0]);
        assert_eq!(
            requests.len(),
            1,
            "local validation sent an RPC or prevented correction"
        );
        let expected = if boolean {
            json!({"sessionId":"tc43-private-mode-remote-90218","configId":"model","type":"boolean","value":false})
        } else {
            json!({"sessionId":"tc43-private-mode-remote-90218","configId":"model","value":"precise"})
        };
        assert_eq!(requests[0]["params"], expected);
        assert_eq!(value(&rt, "acp-session-id"), ids[0]);
        assert_eq!(std::fs::read(&registry).unwrap(), before);
        finish_config_test(
            &root,
            handle,
            rt,
            &ids,
            &names,
            &format!("{label}-config-{name}"),
        );
    }
}

#[cfg(target_os = "linux")]
fn value_of_config_draft(rt: &Runtime<State>) -> (String, String, bool) {
    (
        value(rt, "acp-config-id"),
        value(rt, "acp-config-value"),
        discord_flag(&rt.accessibility_json(), "acp-config-boolean", "checked"),
    )
}

#[cfg(target_os = "linux")]
#[test]
fn acp_config_unicode_blank_id_is_local_and_precedes_value_validation() {
    config_validation(ConfigValidationCase::BlankId);
}

#[cfg(target_os = "linux")]
#[test]
fn acp_config_unicode_blank_string_value_is_local_and_correctable() {
    config_validation(ConfigValidationCase::BlankValue);
}

#[cfg(target_os = "linux")]
#[test]
fn acp_config_invalid_boolean_is_local_and_correctable() {
    config_validation(ConfigValidationCase::InvalidBoolean);
}

#[cfg(target_os = "linux")]
#[test]
fn acp_config_boolean_values_are_explicit_and_string_values_are_not_coerced() {
    let mut fonts = std::collections::BTreeMap::new();
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let names = ["tc44-config-types"];
        let (root, handle, mut rt, ids) = mode_ui_app(size, &names);
        type_into(&mut rt, "acp-config-id", "telemetry");
        manual_action(&mut rt, "acp-config-boolean");
        for (index, (input, expected)) in [("TRUE", true), ("FALSE", false)].into_iter().enumerate()
        {
            type_into(&mut rt, "acp-config-value", input);
            manual_action(&mut rt, "acp-set-config");
            config_wait(&mut rt, "Config change acknowledged.");
            let requests = mode_requests(&root, names[0]);
            assert_eq!(requests.len(), index + 1);
            assert_eq!(
                requests[index]["params"],
                json!({"sessionId":"tc43-private-mode-remote-90218",
                "configId":"telemetry","type":"boolean","value":expected})
            );
            assert_eq!(
                value_of_config_draft(&rt),
                ("telemetry".to_owned(), input.to_owned(), true)
            );
            assert_eq!(value(&rt, "acp-session-id"), ids[0]);
            let font = manual_feedback_geometry(&mut rt, "Config change acknowledged.", size);
            if label == "desktop" {
                fonts.insert(input, font);
            } else {
                assert_eq!(fonts.get(input), Some(&font));
            }
            manual_action_geometry(&mut rt, "acp-config-boolean", "Boolean value", size);
            config_capture(
                &mut rt,
                &root,
                &format!("tc44-{label}-config-boolean-{expected}"),
            );
        }
        manual_action(&mut rt, "acp-config-boolean");
        for (index, input) in ["true", "123", r#"{"deep":true}"#].into_iter().enumerate() {
            type_into(&mut rt, "acp-config-value", input);
            manual_action(&mut rt, "acp-set-config");
            config_wait(&mut rt, "Config change acknowledged.");
            let requests = mode_requests(&root, names[0]);
            assert_eq!(requests.len(), index + 3);
            assert_eq!(
                requests[index + 2]["params"],
                json!({"sessionId":"tc43-private-mode-remote-90218",
                "configId":"telemetry","value":input})
            );
            assert!(!discord_flag(
                &rt.accessibility_json(),
                "acp-config-boolean",
                "checked"
            ));
            assert_eq!(value(&rt, "acp-config-value"), input);
        }
        finish_config_test(
            &root,
            handle,
            rt,
            &ids,
            &names,
            &format!("{label}-config-types"),
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_config_safe_refusals_preserve_the_session_and_allow_retry() {
    let mut fonts = std::collections::BTreeMap::new();
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        let names = ["tc44-config-rejections"];
        let (root, handle, mut rt, ids) = mode_ui_app(size, &names);
        let registry = ProfilePaths::preview(root.path())
            .unwrap()
            .data
            .join("acp.json");
        let before = std::fs::read(&registry).unwrap();
        let pid =
            std::fs::read_to_string(root.path().join(names[0]).with_extension("alive")).unwrap();
        let foreign =
            Profile::open(ProfilePaths::preview(&root.path().join("foreign")).unwrap()).unwrap();
        assert!(matches!(
            run(foreign.handle().acp_set_config_option(
                &ids[0],
                "model".into(),
                SessionConfigValue::Boolean(false)
            )),
            Err(IntegrationError::NotFound)
        ));
        run(foreign.shutdown()).unwrap();
        drop(foreign);
        type_into(&mut rt, "acp-config-value", "precise");
        for (id, message, capture) in [
            (
                "unsupported",
                "This agent does not support session config changes.",
                Some("unsupported"),
            ),
            (
                "rejected",
                "The integration failed. Check that the program is installed or the service is accessible, then try again.",
                Some("safe-refusal"),
            ),
            ("model", "Config change acknowledged.", None),
        ] {
            type_into(&mut rt, "acp-config-id", id);
            manual_action(&mut rt, "acp-set-config");
            config_wait(&mut rt, message);
            assert_eq!(value(&rt, "acp-config-id"), id);
            assert_eq!(value(&rt, "acp-config-value"), "precise");
            let sessions = run(handle.acp_sessions()).unwrap();
            assert_eq!(sessions.len(), 1);
            assert_eq!(sessions[0].id, ids[0]);
            assert!(!sessions[0].busy);
            assert_eq!(
                std::fs::read_to_string(root.path().join(names[0]).with_extension("alive"))
                    .unwrap(),
                pid
            );
            assert_eq!(std::fs::read(&registry).unwrap(), before);
            if let Some(case) = capture {
                config_controls_geometry(&mut rt, size);
                config_feedback(&mut rt, &root, (label, size), case, message, &mut fonts);
            }
        }
        assert_eq!(mode_requests(&root, names[0]).len(), 3);
        let gate = close_gate(&root, names[0]);
        manual_action(&mut rt, &format!("acp-close-{}", ids[0]));
        until(&mut rt, |_| mode_requests(&root, names[0]).len() == 4);
        assert_eq!(mode_requests(&root, names[0])[3]["method"], "session/close");
        assert!(matches!(
            run(handle.acp_set_config_option(
                &ids[0],
                "model".into(),
                SessionConfigValue::Boolean(false)
            )),
            Err(IntegrationError::Busy)
        ));
        assert!(discord_flag(
            &rt.accessibility_json(),
            "acp-set-config",
            "disabled"
        ));
        drop(gate);
        config_wait(&mut rt, "Config close fixture refusal.");
        manual_action(&mut rt, "acp-set-config");
        until(&mut rt, |_| mode_requests(&root, names[0]).len() == 5);
        config_wait(&mut rt, "Config change acknowledged.");
        assert_eq!(
            mode_requests(&root, names[0])[4]["method"],
            "session/set_config_option"
        );
        assert_eq!(std::fs::read(&registry).unwrap(), before);
        finish_config_test(
            &root,
            handle,
            rt,
            &ids,
            &names,
            &format!("{label}-config-refusals"),
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_config_denies_out_of_turn_permissions_without_granting_the_next_prompt() {
    let names = ["tc44-config-permission"];
    let (root, handle, mut rt, ids) = mode_ui_app(SIZE, &names);
    type_into(&mut rt, "acp-config-id", "permission");
    type_into(&mut rt, "acp-config-value", "precise");
    manual_action(&mut rt, "acp-set-config");
    until(&mut rt, |rt| {
        assert!(run(handle.acp_permissions()).unwrap().is_empty());
        let public = rt.accessibility_json().to_string();
        assert!(!public.contains("Outside config prompt must never be offered"));
        public.contains("Config change acknowledged.") && rt.find("integrations-loading").is_none()
    });
    let first = mode_requests(&root, names[0]);
    assert_eq!(first.len(), 2);
    assert_eq!(
        first[1],
        json!({"jsonrpc":"2.0","id":946,"result":{"outcome":{
        "outcome":"selected","optionId":"tc44-control-reject"}}})
    );
    let mut previous_permission: Option<String> = None;
    for (index, (choice, option)) in [
        ("allow", "tc44-control-allow"),
        ("reject", "tc44-control-reject"),
    ]
    .into_iter()
    .enumerate()
    {
        type_into(
            &mut rt,
            "acp-prompt-text",
            "Keep the next prompt explicitly approved.",
        );
        manual_action(&mut rt, "acp-prompt");
        until(&mut rt, |rt| {
            let permissions = run(handle.acp_permissions()).unwrap();
            permissions.len() == 1
                && permissions.first().is_some_and(|permission| {
                    previous_permission.as_deref() != Some(permission.id.as_str())
                        && rt
                            .find(&format!("permission-{choice}-{}", permission.id))
                            .is_some()
                })
        });
        let permissions = run(handle.acp_permissions()).unwrap();
        assert_eq!(permissions.len(), 1);
        assert_eq!(permissions[0].session_id, ids[0]);
        assert!(permissions[0].can_allow_once);
        previous_permission = Some(permissions[0].id.clone());
        for busy in [
            run(handle.acp_set_config_option(
                &ids[0],
                "model".into(),
                SessionConfigValue::Boolean(false),
            )),
            run(handle.acp_set_mode(&ids[0], "plan".into())),
            run(handle.acp_close_session(&ids[0])).map(|_| ()),
        ] {
            assert!(matches!(busy, Err(IntegrationError::Busy)));
        }
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("tc44-private-")
        );
        assert!(
            !rt.elements()
                .iter()
                .filter_map(|element| element.text.as_deref())
                .any(|text| text.contains("tc44-private-"))
        );
        manual_action(
            &mut rt,
            &format!("permission-{choice}-{}", permissions[0].id),
        );
        prompt_result_finished(&mut rt);
        let requests = mode_requests(&root, names[0]);
        assert_eq!(requests.len(), 4 + index * 2);
        assert_eq!(requests[3 + index * 2]["id"], 947);
        assert_eq!(
            requests[3 + index * 2]["result"]["outcome"]["optionId"],
            option
        );
    }
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Config prompt permission remains explicit.")
    );
    finish_config_test(&root, handle, rt, &ids, &names, "config-permission");
}

#[cfg(target_os = "linux")]
#[test]
fn held_acp_config_apply_cannot_follow_replaced_id_value_type_target_or_visit() {
    for route in [
        "id",
        "value",
        "type",
        "selection",
        "manual",
        "visit",
        "coalesced-visit",
        "tab",
        "editor",
    ] {
        let names = ["tc44-held-first", "tc44-held-second"];
        let (root, handle, mut rt, ids) = mode_ui_app(SIZE, &names);
        manual_action(&mut rt, &format!("acp-select-{}", ids[0]));
        type_into(&mut rt, "acp-mode-id", "Keep this unrelated mode draft.");
        type_into(&mut rt, "acp-config-id", "model");
        type_into(&mut rt, "acp-config-value", "true");
        let gate = close_gate(&root, names[0]);
        rt.update(|_, tx| tx.scroll_to_y("integrations-scroll", 0.0));
        rt.frame(DT);
        rt.update(|_, tx| tx.scroll_into_view("acp-set-config"));
        rt.frame(DT);
        rt.settle_all();
        let (x, y) = rt.find("acp-set-config").unwrap();
        let original = rt
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some("acp-set-config")
            })
            .unwrap();
        assert!(
            !original.disabled && original.visible[2] >= 48.0 && original.visible[3] >= 48.0,
            "held Down needs an enabled visible target on {route}"
        );
        assert!(
            x >= original.visible[0]
                && x <= original.visible[0] + original.visible[2]
                && y >= original.visible[1]
                && y <= original.visible[1] + original.visible[3],
            "held Down is outside the ancestor clip on {route}"
        );
        rt.pointer_down(x, y);
        rt.frame(DT);
        assert!(rt.pressing());
        match route {
            "id" => {
                type_into(&mut rt, "acp-config-id", "other");
                type_into(&mut rt, "acp-config-id", "model");
            }
            "value" => {
                type_into(&mut rt, "acp-config-value", "false");
                type_into(&mut rt, "acp-config-value", "true");
            }
            "type" => {
                close_keyboard_activate(&mut rt, "acp-config-boolean");
                assert!(discord_flag(
                    &rt.accessibility_json(),
                    "acp-config-boolean",
                    "checked"
                ));
                close_keyboard_activate(&mut rt, "acp-config-boolean");
                assert!(!discord_flag(
                    &rt.accessibility_json(),
                    "acp-config-boolean",
                    "checked"
                ));
            }
            "selection" => {
                close_keyboard_activate(&mut rt, &format!("acp-select-{}", ids[1]));
                close_keyboard_activate(&mut rt, &format!("acp-select-{}", ids[0]));
            }
            "manual" => {
                type_into(&mut rt, "acp-session-id", &ids[1]);
                type_into(&mut rt, "acp-session-id", &ids[0]);
            }
            "tab" => {
                close_keyboard_activate(&mut rt, "integrations-mcp");
                close_keyboard_activate(&mut rt, "integrations-acp");
            }
            "editor" => {
                close_keyboard_activate(&mut rt, "acp-edit-tc44-held-first");
                close_keyboard_activate(&mut rt, "integration-editor-cancel");
            }
            _ => {
                rt.update(|s, _| s.navigate(Screen::Settings));
                if route == "visit" {
                    rt.frame(DT);
                }
                rt.update(|s, _| s.navigate(Screen::Integrations));
                rt.frame(DT);
            }
        }
        until(&mut rt, |rt| {
            rt.find("acp-set-config").is_some() && rt.find("integrations-loading").is_none()
        });
        rt.update(|_, tx| tx.scroll_to_y("integrations-scroll", 0.0));
        rt.frame(DT);
        rt.update(|_, tx| tx.scroll_into_view("acp-set-config"));
        rt.frame(DT);
        rt.settle_all();
        let replacement = rt
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting
                    && !element.flying
                    && element.key.as_deref() == Some("acp-set-config")
            })
            .unwrap();
        assert!(
            !replacement.disabled
                && replacement.visible[2] >= 48.0
                && replacement.visible[3] >= 48.0
        );
        assert!(
            x >= replacement.rect[0]
                && x <= replacement.rect[0] + replacement.rect[2]
                && y >= replacement.rect[1]
                && y <= replacement.rect[1] + replacement.rect[3]
                && x >= replacement.visible[0]
                && x <= replacement.visible[0] + replacement.visible[2]
                && y >= replacement.visible[1]
                && y <= replacement.visible[1] + replacement.visible[3],
            "held replacement moved outside the original point or ancestor clip on {route}"
        );
        rt.pointer_up(x, y);
        rt.frame(DT);
        assert!(
            mode_requests(&root, names[0]).is_empty(),
            "held Up admitted replacement draft on {route}"
        );
        assert!(mode_requests(&root, names[1]).is_empty());
        assert!(
            !run(handle.acp_sessions())
                .unwrap()
                .iter()
                .any(|session| session.busy)
        );
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Config change acknowledged.")
        );
        assert_eq!(
            value_of_config_draft(&rt),
            ("model".to_owned(), "true".to_owned(), false)
        );
        assert_eq!(value(&rt, "acp-mode-id"), "Keep this unrelated mode draft.");
        manual_action(&mut rt, "acp-set-config");
        until(&mut rt, |_| !mode_requests(&root, names[0]).is_empty());
        assert_eq!(mode_requests(&root, names[0]).len(), 1);
        assert_eq!(
            mode_requests(&root, names[0])[0]["params"],
            json!({
            "sessionId":"tc43-private-mode-remote-90218","configId":"model","value":"true"})
        );
        drop(gate);
        config_wait(&mut rt, "Config change acknowledged.");
        assert!(mode_requests(&root, names[1]).is_empty());
        finish_config_test(
            &root,
            handle,
            rt,
            &ids,
            &names,
            &format!("config-held-{route}"),
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_config_abandoned_targets_and_visits_cannot_replace_new_setting_receipts() {
    for next_mode in [false, true] {
        let names = ["tc44-stale-first", "tc44-stale-second"];
        let (root, handle, mut rt, ids) = mode_ui_app(SIZE, &names);
        let first = close_gate(&root, names[0]);
        let second = close_gate(&root, names[1]);
        manual_action(&mut rt, &format!("acp-select-{}", ids[0]));
        type_into(&mut rt, "acp-config-id", "model");
        type_into(&mut rt, "acp-config-value", "precise");
        manual_action(&mut rt, "acp-set-config");
        until(&mut rt, |_| !mode_requests(&root, names[0]).is_empty());
        type_into(&mut rt, "acp-config-value", "fresh draft");
        close_keyboard_activate(&mut rt, &format!("acp-select-{}", ids[1]));
        assert_eq!(value(&rt, "acp-session-id"), ids[1]);
        let (key, ack) = if next_mode {
            type_into(&mut rt, "acp-mode-id", "review");
            ("acp-set-mode", "Mode change acknowledged.")
        } else {
            type_into(&mut rt, "acp-config-value", "precise");
            ("acp-set-config", "Config change acknowledged.")
        };
        until(&mut rt, |rt| {
            rt.elements().iter().any(|element| {
                !element.exiting
                    && !element.flying
                    && !element.disabled
                    && element.key.as_deref() == Some(key)
            })
        });
        manual_action(&mut rt, key);
        until(&mut rt, |_| !mode_requests(&root, names[1]).is_empty());
        assert!(
            run(handle.acp_sessions())
                .unwrap()
                .iter()
                .all(|session| session.busy)
        );
        drop(first);
        until(&mut rt, |_| {
            !run(handle.acp_sessions())
                .unwrap()
                .iter()
                .find(|session| session.id == ids[0])
                .unwrap()
                .busy
        });
        let sessions = run(handle.acp_sessions()).unwrap();
        assert!(
            sessions
                .iter()
                .find(|session| session.id == ids[1])
                .unwrap()
                .busy
        );
        assert!(discord_flag(&rt.accessibility_json(), key, "disabled"));
        assert!(discord_flag(
            &rt.accessibility_json(),
            "acp-prompt",
            "disabled"
        ));
        assert_eq!(value(&rt, "acp-session-id"), ids[1]);
        let public = rt.accessibility_json();
        assert!(!public.to_string().contains("Config change acknowledged."));
        assert!(!public.to_string().contains("Mode change acknowledged."));
        assert!(node(&public, &format!("acp-config-receipt-{}", ids[0])).is_none());
        assert_eq!(mode_requests(&root, names[0]).len(), 1);
        assert_eq!(mode_requests(&root, names[1]).len(), 1);
        drop(second);
        config_wait(&mut rt, ack);
        assert_eq!(value(&rt, "acp-session-id"), ids[1]);
        let public = rt.accessibility_json();
        let receipt_key = if next_mode {
            format!("acp-mode-receipt-{}", ids[1])
        } else {
            format!("acp-config-receipt-{}", ids[1])
        };
        assert!(
            node(&public, &receipt_key).is_some_and(|receipt| receipt.to_string().contains(ack))
        );
        assert!(node(&public, &format!("acp-config-receipt-{}", ids[0])).is_none());
        finish_config_test(
            &root,
            handle,
            rt,
            &ids,
            &names,
            if next_mode {
                "config-stale-target-mode"
            } else {
                "config-stale-target-config"
            },
        );
    }
    for route in ["visit", "coalesced-visit"] {
        let names = ["tc44-config-visit"];
        let (root, handle, mut rt, ids) = mode_ui_app(SIZE, &names);
        let gate = close_gate(&root, names[0]);
        type_into(&mut rt, "acp-config-id", "model");
        type_into(&mut rt, "acp-config-value", "true");
        manual_action(&mut rt, "acp-config-boolean");
        type_into(
            &mut rt,
            "acp-prompt-text",
            "Keep this prompt draft across the config visit.",
        );
        manual_action(&mut rt, "acp-set-config");
        until(&mut rt, |_| !mode_requests(&root, names[0]).is_empty());
        rt.update(|s, _| s.navigate(Screen::Settings));
        if route == "visit" {
            rt.frame(DT);
        }
        rt.update(|s, _| s.navigate(Screen::Integrations));
        rt.frame(DT);
        until(&mut rt, |rt| {
            rt.find("acp-set-config").is_some() && rt.find("integrations-loading").is_none()
        });
        assert_eq!(
            value_of_config_draft(&rt),
            ("model".to_owned(), "true".to_owned(), true)
        );
        assert_eq!(
            value(&rt, "acp-prompt-text"),
            "Keep this prompt draft across the config visit."
        );
        assert!(run(handle.acp_sessions()).unwrap()[0].busy);
        for key in ["acp-set-config", "acp-set-mode", "acp-prompt"] {
            assert!(discord_flag(&rt.accessibility_json(), key, "disabled"));
        }
        assert!(
            node(
                &rt.accessibility_json(),
                &format!("acp-config-receipt-{}", ids[0])
            )
            .is_none()
        );
        drop(gate);
        until(&mut rt, |rt| {
            !run(handle.acp_sessions()).unwrap()[0].busy
                && !discord_flag(&rt.accessibility_json(), "acp-set-config", "disabled")
        });
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Config change acknowledged.")
        );
        manual_action(&mut rt, "acp-set-config");
        config_wait(&mut rt, "Config change acknowledged.");
        assert_eq!(mode_requests(&root, names[0]).len(), 2);
        finish_config_test(
            &root,
            handle,
            rt,
            &ids,
            &names,
            &format!("config-abandoned-{route}"),
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn acp_config_uncertain_completion_and_force_stop_retire_the_owned_session() {
    let mut fonts = std::collections::BTreeMap::new();
    for (label, size) in [("desktop", (900.0, 700.0)), ("phone", (390.0, 844.0))] {
        for scenario in ["exit", "missing", "stop"] {
            let names = ["tc44-config-retirement"];
            let (root, handle, mut rt, ids) = mode_ui_app(size, &names);
            let gate = (scenario == "stop").then(|| close_gate(&root, names[0]));
            type_into(
                &mut rt,
                "acp-config-id",
                if scenario == "stop" {
                    "model"
                } else {
                    scenario
                },
            );
            type_into(&mut rt, "acp-config-value", "precise");
            manual_action(&mut rt, "acp-set-config");
            until(&mut rt, |_| !mode_requests(&root, names[0]).is_empty());
            if scenario == "stop" {
                manual_action_geometry(
                    &mut rt,
                    &format!("acp-stop-{}", ids[0]),
                    "Force stop agent",
                    size,
                );
                config_capture(
                    &mut rt,
                    &root,
                    &format!("tc44-{label}-config-force-stop-action"),
                );
                manual_action(&mut rt, &format!("acp-stop-{}", ids[0]));
                until(&mut rt, |rt| {
                    rt.find(&format!("acp-select-{}", ids[0])).is_none()
                        && rt.find("integrations-loading").is_none()
                });
            } else {
                let message = if scenario == "exit" {
                    "The integration failed. Check that the program is installed or the service is accessible, then try again."
                } else {
                    "That integration or session is no longer available. Refresh and choose it again."
                };
                config_wait(&mut rt, message);
                assert!(
                    node(
                        &rt.accessibility_json(),
                        &format!("acp-config-receipt-{}", ids[0])
                    )
                    .is_some_and(|receipt| receipt.to_string().contains(message))
                );
                let alive = std::fs::OpenOptions::new()
                    .write(true)
                    .open(root.path().join(names[0]).with_extension("alive"))
                    .unwrap();
                alive
                    .try_lock()
                    .expect("config error feedback preceded child teardown");
                let pid =
                    std::fs::read_to_string(root.path().join(names[0]).with_extension("alive"))
                        .unwrap();
                assert!(!std::path::Path::new(&format!("/proc/{}", pid.trim())).exists());
                config_feedback(
                    &mut rt,
                    &root,
                    (label, size),
                    if scenario == "exit" {
                        "transport-error"
                    } else {
                        "missing-session"
                    },
                    message,
                    &mut fonts,
                );
            }
            assert!(run(handle.acp_sessions()).unwrap().is_empty());
            assert!(run(handle.acp_permissions()).unwrap().is_empty());
            assert!(matches!(
                run(handle.acp_set_config_option(
                    &ids[0],
                    "model".into(),
                    SessionConfigValue::Boolean(false)
                )),
                Err(IntegrationError::NotFound)
            ));
            assert!(
                !rt.accessibility_json()
                    .to_string()
                    .contains("Config change acknowledged.")
            );
            assert!(discord_flag(
                &rt.accessibility_json(),
                "acp-set-config",
                "disabled"
            ));
            assert_eq!(value(&rt, "acp-config-value"), "precise");
            assert_eq!(
                mode_requests(&root, names[0]).len(),
                1,
                "retired config handle respawned an agent"
            );
            drop(gate);
            finish_config_test(
                &root,
                handle,
                rt,
                &ids,
                &names,
                &format!("{label}-config-{scenario}"),
            );
        }
    }
}
