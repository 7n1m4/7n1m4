// SPDX-License-Identifier: MIT
//! Shared real-binary WebSocket E2E harness for `anima-daemon` integration tests.
//!
//! Spawns an isolated private `dbus-daemon --session` and the real compiled
//! `anima-daemon` binary inside a per-test `TempDir`, with zero host state,
//! zero port collisions, zero internet calls, and deterministic cleanup on Drop.

#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::TcpStream as TokioTcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// Deterministic valid UUIDv4 default auth token for test daemons.
pub const DEFAULT_TEST_TOKEN: &str = "11111111-2222-4333-8444-555555555555";

/// Configuration for [`TestDaemon::start_with_config`].
#[derive(Debug, Clone)]
pub struct TestDaemonConfig {
    pub allow_actions: bool,
    pub auth_token: String,
    pub extra_env: Vec<(String, String)>,
}

impl Default for TestDaemonConfig {
    fn default() -> Self {
        Self {
            allow_actions: true,
            auth_token: DEFAULT_TEST_TOKEN.to_string(),
            extra_env: Vec::new(),
        }
    }
}

/// Live isolated `anima-daemon` binary paired with its own private session D-Bus.
pub struct TestDaemon {
    temp_dir: TempDir,
    data_dir: PathBuf,
    config_path: PathBuf,
    stderr_path: PathBuf,
    dbus_address: String,
    port: u16,
    auth_token: String,
    daemon: Child,
    dbus_daemon: Child,
}

impl TestDaemon {
    /// Start an isolated daemon with `allowActions: true`.
    pub fn start() -> Self {
        Self::start_with_config(TestDaemonConfig::default())
    }

    /// Start an isolated daemon with explicit `allowActions`.
    pub fn start_with_actions(allow_actions: bool) -> Self {
        Self::start_with_config(TestDaemonConfig {
            allow_actions,
            ..Default::default()
        })
    }

    /// Start an isolated daemon with custom configuration.
    pub fn start_with_config(cfg: TestDaemonConfig) -> Self {
        let temp_dir = tempfile::tempdir().expect("create test daemon tempdir");
        let root = temp_dir.path();

        let data_dir = root.join("data");
        let config_dir = root.join("config");
        let cache_dir = root.join("cache");
        let runtime_dir = root.join("runtime");
        let home_dir = root.join("home");
        let channel_dir = root.join("server-channel");
        for dir in [
            &data_dir,
            &config_dir,
            &cache_dir,
            &runtime_dir,
            &home_dir,
            &channel_dir,
        ] {
            fs::create_dir_all(dir).expect("create isolated xdg dir");
        }

        let config_path = channel_dir.join("config.json");
        write_channel_config(&config_path, &cfg.auth_token, cfg.allow_actions);

        // 1. Start a private session D-Bus daemon inside the tempdir so the
        //    real `anima-daemon` binary can own `org.moeru.airi.Daemon1` with
        //    zero interference with the host session or sibling tests.
        let dbus_sock = root.join("dbus.sock");
        let dbus_address = format!("unix:path={}", dbus_sock.display());
        let mut dbus_daemon = Command::new("dbus-daemon")
            .args([
                "--session",
                "--nofork",
                "--nopidfile",
                &format!("--address={dbus_address}"),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn private dbus-daemon (required for real anima-daemon binary E2E)");

        wait_for_unix_socket(&dbus_sock, &mut dbus_daemon, Duration::from_secs(5));

        // 2. Probe a free loopback port and spawn the real compiled binary.
        //    Retry once if another process grabbed the probed port in the brief
        //    window between probe and bind.
        let mut last_err = String::new();
        for attempt in 0..3 {
            let port = pick_free_port();
            let stderr_path = root.join(format!("daemon-{attempt}.stderr.log"));
            let stderr_file = fs::File::create(&stderr_path).expect("create stderr log");

            let mut cmd = Command::new(env!("CARGO_BIN_EXE_anima-daemon"));
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::from(stderr_file))
                .env("DBUS_SESSION_BUS_ADDRESS", &dbus_address)
                .env(
                    "DBUS_SYSTEM_BUS_ADDRESS",
                    format!("unix:path={}", root.join("no-system-bus.sock").display()),
                )
                .env("XDG_DATA_HOME", &data_dir)
                .env("XDG_CONFIG_HOME", &config_dir)
                .env("XDG_CACHE_HOME", &cache_dir)
                .env("XDG_RUNTIME_DIR", &runtime_dir)
                .env("HOME", &home_dir)
                .env("AIRI_SERVER_CHANNEL_CONFIG", &config_path)
                .env("SERVER_CHANNEL_PORT", port.to_string());

            for key in [
                "AIRI_SLINT_PROVIDER",
                "AIRI_SLINT_API_KEY",
                "AIRI_SLINT_BASE_URL",
                "AIRI_SLINT_MODEL",
                "AIRI_QT_BASE_URL",
                "AIRI_QT_API_KEY",
                "AIRI_QT_LLAMA_MODEL",
                "AIRI_QT_KOKORO_MODEL",
                "AIRI_QT_KOKORO_VOICES_DIR",
                "OPENAI_API_KEY",
                "ANTHROPIC_API_KEY",
                "GEMINI_API_KEY",
            ] {
                cmd.env_remove(key);
            }
            for (k, v) in &cfg.extra_env {
                cmd.env(k, v);
            }

            let mut daemon = cmd.spawn().expect("spawn anima-daemon binary");
            match wait_for_tcp_port(port, &mut daemon, &stderr_path, Duration::from_secs(15)) {
                Ok(()) => {
                    return Self {
                        temp_dir,
                        data_dir,
                        config_path,
                        stderr_path,
                        dbus_address,
                        port,
                        auth_token: cfg.auth_token,
                        daemon,
                        dbus_daemon,
                    };
                }
                Err(err) => {
                    let _ = daemon.kill();
                    let _ = daemon.wait();
                    last_err = err;
                }
            }
        }

        let _ = dbus_daemon.kill();
        let _ = dbus_daemon.wait();
        panic!("anima-daemon failed to start after 3 attempts: {last_err}");
    }

    pub fn ws_url(&self) -> String {
        format!("ws://127.0.0.1:{}/ws", self.port)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn auth_token(&self) -> &str {
        &self.auth_token
    }

    pub fn dbus_address(&self) -> &str {
        &self.dbus_address
    }

    pub fn temp_dir(&self) -> &Path {
        self.temp_dir.path()
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    pub fn stderr_log(&self) -> String {
        fs::read_to_string(&self.stderr_path).unwrap_or_default()
    }

    /// Rewrite `server-channel/config.json` live (actions gate is checked per call).
    pub fn set_allow_actions(&self, allow_actions: bool) {
        write_channel_config(&self.config_path, &self.auth_token, allow_actions);
    }

    /// Connect and authenticate using the standard `auth` frame.
    pub async fn connect(&self) -> WsClient {
        WsClient::connect_and_auth(&self.ws_url(), &self.auth_token).await
    }
}

impl Drop for TestDaemon {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = self.dbus_daemon.kill();
        let _ = self.dbus_daemon.wait();
    }
}

fn write_channel_config(path: &Path, auth_token: &str, allow_actions: bool) {
    let payload = json!({
        "hostname": "127.0.0.1",
        "authToken": auth_token,
        "allowActions": allow_actions,
    });
    let raw = serde_json::to_string_pretty(&payload).expect("serialize channel config");
    fs::write(path, raw).expect("write server-channel/config.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
}

fn pick_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port probe");
    listener.local_addr().expect("probe local_addr").port()
}

fn wait_for_unix_socket(sock: &Path, child: &mut Child, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().expect("check dbus-daemon status") {
            panic!("private dbus-daemon exited early with {status}");
        }
        if sock.exists() && UnixStream::connect(sock).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!(
        "timed out waiting for private dbus-daemon at {}",
        sock.display()
    );
}

fn wait_for_tcp_port(
    port: u16,
    child: &mut Child,
    stderr_path: &Path,
    timeout: Duration,
) -> Result<(), String> {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            let stderr = fs::read_to_string(stderr_path).unwrap_or_default();
            return Err(format!(
                "anima-daemon exited early with {status}; stderr:\n{stderr}"
            ));
        }
        if TcpStream::connect_timeout(&addr, Duration::from_millis(100)).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let stderr = fs::read_to_string(stderr_path).unwrap_or_default();
    Err(format!(
        "timed out waiting for anima-daemon on 127.0.0.1:{port}; stderr:\n{stderr}"
    ))
}

/// Decoded WebSocket frame returned by [`WsClient::recv_frame`].
#[derive(Debug, Clone)]
pub enum WsFrame {
    Json(Value),
    Close(Option<u16>, String),
}

/// Real `tokio-tungstenite` WebSocket test client for `anima-daemon`.
pub struct WsClient {
    ws: WebSocketStream<MaybeTlsStream<TokioTcpStream>>,
    next_id: AtomicU64,
    buffered_events: VecDeque<Value>,
}

impl WsClient {
    /// Open a raw WebSocket connection without sending any auth frame.
    pub async fn connect_raw(ws_url: &str) -> Self {
        let (ws, _resp) = tokio::time::timeout(
            Duration::from_secs(10),
            tokio_tungstenite::connect_async(ws_url),
        )
        .await
        .expect("ws connect timeout")
        .expect("ws connect failed");
        Self {
            ws,
            next_id: AtomicU64::new(1),
            buffered_events: VecDeque::new(),
        }
    }

    /// Connect and complete the standard `{"type":"auth","authToken":...}` handshake.
    pub async fn connect_and_auth(ws_url: &str, token: &str) -> Self {
        let mut client = Self::connect_raw(ws_url).await;
        client
            .send_raw(json!({ "type": "auth", "authToken": token }))
            .await;
        match client.recv_frame(Duration::from_secs(5)).await {
            Ok(WsFrame::Json(v)) => {
                assert_eq!(v["type"], "auth", "expected auth ack, got {v}");
                assert_eq!(v["ok"], true, "expected ok:true auth ack, got {v}");
            }
            other => panic!("expected auth ack frame, got {other:?}"),
        }
        client
    }

    /// Connect and complete the `module:authenticate` handshake mirror.
    pub async fn connect_and_module_auth(ws_url: &str, token: &str) -> Self {
        let mut client = Self::connect_raw(ws_url).await;
        client
            .send_raw(json!({
                "type": "module:authenticate",
                "data": { "token": token }
            }))
            .await;
        match client.recv_frame(Duration::from_secs(5)).await {
            Ok(WsFrame::Json(v)) => {
                assert_eq!(
                    v["type"], "module:authenticated",
                    "expected module:authenticated, got {v}"
                );
                assert_eq!(
                    v["data"]["authenticated"], true,
                    "expected authenticated:true, got {v}"
                );
            }
            other => panic!("expected module:authenticated frame, got {other:?}"),
        }
        client
    }

    /// Send a raw JSON value as a WebSocket text frame.
    pub async fn send_raw(&mut self, value: Value) {
        let text = serde_json::to_string(&value).expect("serialize ws json frame");
        self.send_text(&text).await;
    }

    /// Send a raw UTF-8 string as a WebSocket text frame.
    pub async fn send_text(&mut self, text: &str) {
        self.ws
            .send(Message::Text(text.to_string()))
            .await
            .expect("send ws text frame");
    }

    /// Receive the next JSON text frame or Close frame within `timeout`.
    /// Transparently answers RFC6455 Ping frames.
    pub async fn recv_frame(&mut self, timeout: Duration) -> Result<WsFrame, String> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err("timed out waiting for ws frame".to_string());
            }
            let next = tokio::time::timeout(remaining, self.ws.next())
                .await
                .map_err(|_| "timed out waiting for ws frame".to_string())?;
            match next {
                Some(Ok(Message::Text(text))) => {
                    let v: Value = serde_json::from_str(&text)
                        .map_err(|e| format!("invalid json text frame {text:?}: {e}"))?;
                    return Ok(WsFrame::Json(v));
                }
                Some(Ok(Message::Ping(payload))) => {
                    let _ = self.ws.send(Message::Pong(payload)).await;
                }
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(frame))) => {
                    let (code, reason) = match frame {
                        Some(cf) => (Some(u16::from(cf.code)), cf.reason.to_string()),
                        None => (None, String::new()),
                    };
                    return Ok(WsFrame::Close(code, reason));
                }
                Some(Ok(Message::Binary(b))) => {
                    return Err(format!("unexpected binary frame ({} bytes)", b.len()));
                }
                Some(Ok(Message::Frame(_))) => {}
                Some(Err(e)) => return Err(format!("ws recv error: {e}")),
                None => return Ok(WsFrame::Close(None, "eof".to_string())),
            }
        }
    }

    /// Send an RPC envelope with optional payload and optional id, returning the raw reply.
    /// Any server `event` frames received while awaiting the reply are buffered for [`Self::next_event`].
    pub async fn rpc_with_id(
        &mut self,
        action: &str,
        payload: Option<Value>,
        id: Option<Value>,
    ) -> Value {
        let mut frame = serde_json::Map::new();
        frame.insert("type".to_string(), json!("rpc"));
        frame.insert("action".to_string(), json!(action));
        if let Some(p) = payload {
            frame.insert("payload".to_string(), p);
        }
        if let Some(req_id) = &id {
            frame.insert("id".to_string(), req_id.clone());
        }
        self.send_raw(Value::Object(frame)).await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let ws_frame = self
                .recv_frame(remaining)
                .await
                .unwrap_or_else(|e| panic!("waiting for rpc reply to '{action}': {e}"));
            match ws_frame {
                WsFrame::Json(v) => {
                    if v.get("type").and_then(Value::as_str) == Some("event") {
                        self.buffered_events.push_back(v);
                        continue;
                    }
                    if v.get("type").and_then(Value::as_str) == Some("rpc") {
                        if let Some(expected_id) = &id {
                            if v.get("id") != Some(expected_id) {
                                panic!(
                                    "mismatched rpc reply id for '{action}': expected {expected_id}, got {v}"
                                );
                            }
                        }
                        return v;
                    }
                    panic!("unexpected frame while waiting for rpc '{action}': {v}");
                }
                WsFrame::Close(code, reason) => {
                    panic!("socket closed ({code:?}, {reason:?}) while waiting for rpc '{action}'");
                }
            }
        }
    }

    /// Send an RPC request with auto-incrementing integer id and return the raw reply frame.
    pub async fn rpc(&mut self, action: &str, payload: Value) -> Value {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.rpc_with_id(action, Some(payload), Some(json!(id)))
            .await
    }

    /// Send an RPC request, assert `ok == true`, and return `reply["data"]`.
    pub async fn rpc_expect_ok(&mut self, action: &str, payload: Value) -> Value {
        let reply = self.rpc(action, payload).await;
        assert_eq!(
            reply["ok"], true,
            "expected ok:true for '{action}', got reply: {reply}"
        );
        assert!(
            reply.get("error").is_none(),
            "ok:true reply for '{action}' must not carry error: {reply}"
        );
        reply["data"].clone()
    }

    /// Send an RPC request, assert `ok == false` and `error.code == expected_code`,
    /// returning `(code, message)`.
    pub async fn rpc_expect_err(
        &mut self,
        action: &str,
        payload: Value,
        expected_code: &str,
    ) -> (String, String) {
        let reply = self.rpc(action, payload).await;
        assert_eq!(
            reply["ok"], false,
            "expected ok:false ({expected_code}) for '{action}', got reply: {reply}"
        );
        assert!(
            reply.get("data").is_none(),
            "ok:false reply for '{action}' must not carry data: {reply}"
        );
        let code = reply["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("missing error.code in {reply}"))
            .to_string();
        let message = reply["error"]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("missing error.message in {reply}"))
            .to_string();
        assert_eq!(
            code, expected_code,
            "unexpected error.code for '{action}': got '{code}' ({message}), expected '{expected_code}'"
        );
        (code, message)
    }

    /// Subscribe to server push topics via `event.subscribe`.
    pub async fn subscribe(&mut self, topics: &[&str]) -> Value {
        self.rpc_expect_ok("event.subscribe", json!({ "topics": topics }))
            .await
    }

    /// Unsubscribe from server push topics via `event.unsubscribe`.
    pub async fn unsubscribe(&mut self, topics: &[&str]) -> Value {
        self.rpc_expect_ok("event.unsubscribe", json!({ "topics": topics }))
            .await
    }

    /// Receive the next server event for `topic` within `timeout`.
    /// Checks buffered events first; non-matching events remain buffered.
    pub async fn next_event(&mut self, topic: &str, timeout: Duration) -> Value {
        self.next_event_matching(topic, |_| true, timeout).await
    }

    /// Receive the next server event for `topic` satisfying `predicate` within `timeout`.
    pub async fn next_event_matching<F>(
        &mut self,
        topic: &str,
        mut predicate: F,
        timeout: Duration,
    ) -> Value
    where
        F: FnMut(&Value) -> bool,
    {
        if let Some(pos) = self
            .buffered_events
            .iter()
            .position(|ev| ev.get("topic").and_then(Value::as_str) == Some(topic) && predicate(ev))
        {
            return self.buffered_events.remove(pos).unwrap();
        }

        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let frame = self
                .recv_frame(remaining)
                .await
                .unwrap_or_else(|e| panic!("timed out waiting for event '{topic}': {e}"));
            match frame {
                WsFrame::Json(v) => {
                    if v.get("type").and_then(Value::as_str) == Some("event") {
                        if v.get("topic").and_then(Value::as_str) == Some(topic) && predicate(&v) {
                            return v;
                        }
                        self.buffered_events.push_back(v);
                    } else {
                        panic!("unexpected non-event frame while awaiting event '{topic}': {v}");
                    }
                }
                WsFrame::Close(code, reason) => {
                    panic!("socket closed ({code:?}, {reason:?}) while awaiting event '{topic}'");
                }
            }
        }
    }

    /// Drain all currently buffered events.
    pub fn drain_buffered_events(&mut self) -> Vec<Value> {
        self.buffered_events.drain(..).collect()
    }

    /// Cleanly close the WebSocket connection.
    pub async fn close(mut self) {
        let _ = self.ws.close(None).await;
    }
}

/// Recorded HTTP request captured by [`MockOpenAiServer`].
#[derive(Debug, Clone)]
pub struct RecordedHttpRequest {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

/// Only the first streaming request claims this receiver. Sharing the slot
/// across script snapshots lets later requests run without another release.
#[derive(Debug)]
struct FirstChunkGate {
    resume: Mutex<Option<mpsc::Receiver<()>>>,
}

/// Mutable response script for [`MockOpenAiServer`].
#[derive(Debug, Clone)]
pub struct MockOpenAiConfig {
    pub models: Vec<String>,
    pub chat_chunks: Vec<String>,
    pub chat_chunk_delay: Duration,
    first_chunk_gate: Option<Arc<FirstChunkGate>>,
    pub chat_response: String,
    pub stt_text: String,
    pub tts_bytes: Vec<u8>,
    pub status_override: Option<(u16, String)>,
}

impl Default for MockOpenAiConfig {
    fn default() -> Self {
        Self {
            models: vec!["mock-gpt-4o".to_string(), "mock-mini".to_string()],
            chat_chunks: vec!["Hello ".to_string(), "world!".to_string()],
            chat_chunk_delay: Duration::ZERO,
            first_chunk_gate: None,
            chat_response: "Hello from mock OpenAI".to_string(),
            stt_text: "hello from mock stt".to_string(),
            tts_bytes: minimal_wav_pcm_bytes(),
            status_override: None,
        }
    }
}

/// Loopback OpenAI-compatible HTTP mock server for E2E LLM/TTS/STT tests.
///
/// Serves:
/// - `GET /v1/models` (and `/models`)
/// - `POST /v1/chat/completions` (and `/chat/completions`, both SSE streaming & JSON)
/// - `POST /v1/audio/speech` (and `/audio/speech`)
/// - `POST /v1/audio/transcriptions` (and `/audio/transcriptions`)
pub struct MockOpenAiServer {
    port: u16,
    shutdown: Arc<AtomicBool>,
    config: Arc<Mutex<MockOpenAiConfig>>,
    requests: Arc<Mutex<Vec<RecordedHttpRequest>>>,
    thread: Option<JoinHandle<()>>,
}

impl MockOpenAiServer {
    pub fn start() -> Self {
        Self::start_with_config(MockOpenAiConfig::default())
    }

    pub fn start_with_config(initial: MockOpenAiConfig) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock openai listener");
        let port = listener
            .local_addr()
            .expect("mock openai local_addr")
            .port();
        let shutdown = Arc::new(AtomicBool::new(false));
        let config = Arc::new(Mutex::new(initial));
        let requests = Arc::new(Mutex::new(Vec::new()));

        let shutdown_bg = Arc::clone(&shutdown);
        let config_bg = Arc::clone(&config);
        let requests_bg = Arc::clone(&requests);

        let thread = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if shutdown_bg.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = incoming else { continue };
                if shutdown_bg.load(Ordering::Relaxed) {
                    break;
                }
                let cfg_ref = Arc::clone(&config_bg);
                let reqs_ref = Arc::clone(&requests_bg);
                std::thread::spawn(move || {
                    let _ = handle_mock_http_connection(stream, &cfg_ref, &reqs_ref);
                });
            }
        });

        Self {
            port,
            shutdown,
            config,
            requests,
            thread: Some(thread),
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// OpenAI-style base URL ending in `/v1`.
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    /// Root URL without `/v1`.
    pub fn root_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn requests(&self) -> Vec<RecordedHttpRequest> {
        self.requests.lock().unwrap().clone()
    }

    pub fn clear_requests(&self) {
        self.requests.lock().unwrap().clear();
    }

    pub fn update_config<F: FnOnce(&mut MockOpenAiConfig)>(&self, f: F) {
        let mut guard = self.config.lock().unwrap();
        f(&mut guard);
    }

    pub fn set_chat_chunks(&self, chunks: Vec<String>) {
        self.update_config(|c| c.chat_chunks = chunks);
    }

    /// Hold the next streaming response after flushing its first chunk.
    /// Sending `()` resumes it; dropping the sender aborts the response.
    pub fn pause_after_first_chat_chunk(&self) -> mpsc::Sender<()> {
        let (resume, receiver) = mpsc::channel();
        let gate = Arc::new(FirstChunkGate {
            resume: Mutex::new(Some(receiver)),
        });
        self.update_config(|c| c.first_chunk_gate = Some(gate));
        resume
    }

    pub fn set_chat_chunk_delay(&self, delay: Duration) {
        self.update_config(|c| c.chat_chunk_delay = delay);
    }

    pub fn set_chat_response(&self, response: impl Into<String>) {
        self.update_config(|c| c.chat_response = response.into());
    }

    pub fn set_stt_text(&self, text: impl Into<String>) {
        self.update_config(|c| c.stt_text = text.into());
    }

    pub fn set_tts_bytes(&self, bytes: Vec<u8>) {
        self.update_config(|c| c.tts_bytes = bytes);
    }

    pub fn set_status_override(&self, override_status: Option<(u16, String)>) {
        self.update_config(|c| c.status_override = override_status);
    }
}

impl Drop for MockOpenAiServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Valid 16-bit mono 16kHz WAV file with 320 samples (20ms) of a quiet sine-like wave.
pub fn minimal_wav_pcm_bytes() -> Vec<u8> {
    let sample_rate: u32 = 16_000;
    let num_samples: u32 = 320;
    let data_len: u32 = num_samples * 2;
    let riff_len: u32 = 36 + data_len;
    let mut out = Vec::with_capacity((44 + data_len) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..num_samples {
        let sample: i16 = if (i / 16) % 2 == 0 { 1000 } else { -1000 };
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

fn handle_mock_http_connection(
    stream: TcpStream,
    config: &Arc<Mutex<MockOpenAiConfig>>,
    requests: &Arc<Mutex<Vec<RecordedHttpRequest>>>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut write_stream = stream.try_clone()?;
    let mut reader = BufReader::new(stream);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let raw_path = parts.next().unwrap_or("/").to_string();
    let path = raw_path.split('?').next().unwrap_or("/").to_string();

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let body = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        read_chunked_body(&mut reader)?
    } else if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf)?;
        buf
    } else {
        Vec::new()
    };

    requests.lock().unwrap().push(RecordedHttpRequest {
        method: method.clone(),
        path: path.clone(),
        headers,
        body: body.clone(),
    });

    let cfg = config.lock().unwrap().clone();
    if let Some((status, err_body)) = cfg.status_override {
        return write_http_response(
            &mut write_stream,
            status,
            "application/json",
            err_body.as_bytes(),
        );
    }

    match (method.as_str(), path.as_str()) {
        ("GET", "/v1/models" | "/models") => {
            let data: Vec<Value> = cfg
                .models
                .iter()
                .map(|id| json!({ "id": id, "object": "model", "owned_by": "mock" }))
                .collect();
            let payload = serde_json::to_vec(&json!({ "object": "list", "data": data })).unwrap();
            write_http_response(&mut write_stream, 200, "application/json", &payload)
        }
        ("POST", "/v1/chat/completions" | "/chat/completions") => {
            let req_json: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
            let is_stream = req_json
                .get("stream")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if is_stream {
                write_stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
                )?;
                write_stream.flush()?;
                let mut gate = cfg
                    .first_chunk_gate
                    .as_ref()
                    .and_then(|gate| gate.resume.lock().unwrap().take());
                for chunk in &cfg.chat_chunks {
                    if !cfg.chat_chunk_delay.is_zero() {
                        std::thread::sleep(cfg.chat_chunk_delay);
                    }
                    let ev = json!({
                        "id": "chatcmpl-mock",
                        "object": "chat.completion.chunk",
                        "choices": [{
                            "index": 0,
                            "delta": { "role": "assistant", "content": chunk },
                            "finish_reason": Value::Null
                        }]
                    });
                    let line = format!("data: {}\n\n", serde_json::to_string(&ev).unwrap());
                    if write_stream.write_all(line.as_bytes()).is_err() {
                        return Ok(());
                    }
                    let _ = write_stream.flush();
                    if let Some(resume) = gate.take() {
                        if resume.recv_timeout(Duration::from_secs(15)).is_err() {
                            return Ok(());
                        }
                    }
                }
                let final_ev = json!({
                    "id": "chatcmpl-mock",
                    "object": "chat.completion.chunk",
                    "choices": [{
                        "index": 0,
                        "delta": {},
                        "finish_reason": "stop"
                    }]
                });
                let _ = write_stream.write_all(
                    format!(
                        "data: {}\n\ndata: [DONE]\n\n",
                        serde_json::to_string(&final_ev).unwrap()
                    )
                    .as_bytes(),
                );
                let _ = write_stream.flush();
                Ok(())
            } else {
                let payload = serde_json::to_vec(&json!({
                    "id": "chatcmpl-mock",
                    "object": "chat.completion",
                    "choices": [{
                        "index": 0,
                        "message": { "role": "assistant", "content": cfg.chat_response },
                        "finish_reason": "stop"
                    }]
                }))
                .unwrap();
                write_http_response(&mut write_stream, 200, "application/json", &payload)
            }
        }
        ("POST", "/v1/audio/speech" | "/audio/speech") => {
            write_http_response(&mut write_stream, 200, "audio/wav", &cfg.tts_bytes)
        }
        ("POST", "/v1/audio/transcriptions" | "/audio/transcriptions") => {
            let payload = serde_json::to_vec(&json!({ "text": cfg.stt_text })).unwrap();
            write_http_response(&mut write_stream, 200, "application/json", &payload)
        }
        _ => {
            let payload = serde_json::to_vec(&json!({
                "error": { "message": format!("unhandled mock route {method} {path}") }
            }))
            .unwrap();
            write_http_response(&mut write_stream, 404, "application/json", &payload)
        }
    }
}

fn read_chunked_body<R: BufRead>(reader: &mut R) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line)? == 0 {
            break;
        }
        let hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex, 16).unwrap_or(0);
        if size == 0 {
            let mut trailer = String::new();
            let _ = reader.read_line(&mut trailer);
            break;
        }
        let mut chunk = vec![0u8; size];
        reader.read_exact(&mut chunk)?;
        out.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
    }
    Ok(out)
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}
