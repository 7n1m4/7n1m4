// SPDX-License-Identifier: MIT

//! The stdio MCP client: spawns the server, speaks newline-delimited
//! JSON-RPC 2.0, routes responses to their requests by id.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anima_jsonrpc::stdio::{PeerChild, Reader, Writer};

use serde_json::Value;

use crate::error::McpError;
use anima_jsonrpc::{
    encode_line, map_method_not_found, normalize_response_id, response_to_result,
    JsonRpcNotification, JsonRpcRequest,
};

use crate::jsonrpc::{
    initialize_params, parse_initialize_result, parse_tool_result, parse_tools_list,
};
use crate::types::{
    McpInitializeResult, McpToolDescriptor, McpToolResult, CLIENT_NAME, DEFAULT_REQUEST_TIMEOUT,
};

type PendingMap = HashMap<u64, mpsc::Sender<Result<Value, McpError>>>;

/// A JSON-RPC client for a single MCP server reached over its stdio pipes.
///
/// Spawns `command` as a child process, wires its stdin/stdout, and runs a
/// background reader thread that parses newline-delimited JSON-RPC messages
/// from the child's stdout and routes responses back to the request that was
/// waiting for them (matched by id). stderr is discarded without logging.
///
/// The wire protocol is JSON-RPC 2.0 as specified by the MCP spec for stdio
/// transports: one JSON object per line, requests carry a numeric id,
/// notifications do not.
///
/// Behaviour notes vs the deleted Electron implementation
/// (`apps/stage-tamagotchi/src/main/services/airi/mcp-servers/index.ts`,
/// deleted with `apps/stage-tamagotchi`, T3-5a `7c945b5d4`, which used
/// `@modelcontextprotocol/sdk`):
///
/// * **Environment**: provided `env` entries are layered on top of the
///   inherited parent environment (`Command::env` semantics). The SDK merged
///   its own safe-default environment plus the provided map; inheriting the
///   parent env is the closest std-only equivalent and is generally what you
///   want for `npx`-style launchers.
/// * **Timeout**: a single per-request timeout of 5 s by default, raisable
///   via [`McpStdioClient::set_timeout`]. The Electron code used a 10 s
///   request timeout with a 15 s `maxTotalTimeout` for retries; there is no
///   retry in this client — one request, one response, one timeout.
/// * **Timeouts/errors are typed**: spawn failure, transport loss, JSON-RPC
///   error object, timeout, and protocol violations are distinct
///   [`McpError`] variants.
/// * **Server-initiated requests** (e.g. `roots/list`, `sampling/…`) are
///   answered with a `-32601` (method not found) error so the server does not
///   block forever; notifications from the server are ignored.
/// * **Streamable HTTP** lives in [`crate::McpHttpClient`].
pub struct McpStdioClient {
    child: Option<PeerChild>,
    stdin: Arc<Writer>,
    pending: Arc<Mutex<PendingMap>>,
    reader: Option<Reader>,
    next_id: AtomicU64,
    timeout: Duration,
    closed: Arc<AtomicBool>,
}

impl McpStdioClient {
    /// Spawns `command` with `args` and optional extra environment entries.
    ///
    /// `env` is layered on top of the inherited process environment; pass
    /// `None` to inherit the environment unchanged.
    ///
    /// The server is not initialised by this call — use
    /// [`McpStdioClient::initialize`] to complete the MCP handshake before
    /// listing or calling tools.
    pub fn spawn(
        command: &str,
        args: &[&str],
        env: Option<&[(String, String)]>,
    ) -> Result<Self, McpError> {
        Self::spawn_with_cwd(command, args, env, None)
    }

    /// Spawns `command` like [`McpStdioClient::spawn`], additionally running
    /// the child in `cwd` when it names a non-empty directory.
    ///
    /// An empty or missing `cwd` keeps the inherited working directory; a
    /// non-empty `cwd` is applied via [`Command::current_dir`], so a spawn
    /// failure surfaces the bad directory as [`McpError::Spawn`] without
    /// echoing any credential material.
    pub fn spawn_with_cwd(
        command: &str,
        args: &[&str],
        env: Option<&[(String, String)]>,
        cwd: Option<&std::path::Path>,
    ) -> Result<Self, McpError> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(entries) = env {
            for (key, value) in entries {
                cmd.env(key, value);
            }
        }
        if let Some(dir) = cwd.filter(|dir| !dir.as_os_str().is_empty()) {
            cmd.current_dir(dir);
        }

        let child = cmd.spawn().map_err(McpError::Spawn)?;
        let (child, stdout, stdin) = PeerChild::attach(child).map_err(McpError::Spawn)?;
        let pending: Arc<Mutex<PendingMap>> = Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(AtomicBool::new(false));

        let reader = {
            let pending = Arc::clone(&pending);
            let closed = Arc::clone(&closed);
            let stdin = Arc::clone(&stdin);
            Reader::spawn("airi-mcp-reader", move || {
                reader_loop(stdout, pending, closed, stdin)
            })
            .map_err(|e| McpError::Transport(format!("failed to spawn reader thread: {e}")))?
        };

        Ok(Self {
            child: Some(child),
            stdin,
            pending,
            reader: Some(reader),
            next_id: AtomicU64::new(1),
            timeout: DEFAULT_REQUEST_TIMEOUT,
            closed,
        })
    }

    /// Interrupt both pipe and response waits on owner shutdown, including initialization.
    pub fn set_stop_signal(&mut self, stop: Arc<AtomicBool>) {
        self.stdin.set_stop(stop);
    }

    /// Overrides the per-request timeout. Defaults to 5 s (see
    /// [`DEFAULT_REQUEST_TIMEOUT`]).
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// Returns the current per-request timeout.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Returns the OS process id of the server, when it is running.
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(PeerChild::id)
    }

    /// Returns `true` once the server has closed its output stream or the
    /// client has been shut down.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst) || self.stdin.closed()
    }

    /// Performs the MCP `initialize` handshake and then sends the
    /// `notifications/initialized` notification.
    ///
    /// Negotiates protocol version `"2024-11-05"` with empty client
    /// capabilities and clientInfo `{ name: "airi-mcp", version: <crate
    /// version> }`. The server's reported protocol version is surfaced in
    /// [`McpInitializeResult::protocol_version`] but is not validated.
    pub fn initialize(&mut self) -> Result<McpInitializeResult, McpError> {
        let params = initialize_params(CLIENT_NAME, env!("CARGO_PKG_VERSION"));
        let result = self.send_request("initialize", params)?;
        let parsed = parse_initialize_result(&result);
        self.send_notification(
            "notifications/initialized",
            Value::Object(Default::default()),
        )?;
        Ok(parsed)
    }

    /// Lists the tools the server exposes via `tools/list`.
    ///
    /// Entries without a string `name` are skipped. `inputSchema` (spec) and
    /// `input_schema` (non-standard alias) are both accepted.
    pub fn tools_list(&self) -> Result<Vec<McpToolDescriptor>, McpError> {
        let result = self.send_request("tools/list", Value::Object(Default::default()))?;
        Ok(parse_tools_list(&result))
    }

    /// Calls `tools/call` and returns the structured result.
    ///
    /// `arguments` is sent verbatim as the `arguments` member (the MCP spec
    /// requires an object; servers may reject non-object arguments with a
    /// JSON-RPC error, which surfaces as [`McpError::JsonRpc`]).
    pub fn tools_call(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> Result<McpToolResult, McpError> {
        let params = serde_json::json!({
            "name": name,
            "arguments": arguments,
        });
        let result = self.send_request("tools/call", params)?;
        Ok(parse_tool_result(&result))
    }

    /// Reaps the server process and bounds cleanup of inherited pipe handles.
    ///
    /// Idempotent: dropping the client after `close` is a no-op. Pending
    /// requests are failed with [`McpError::Closed`].
    pub fn close(mut self) {
        self.shutdown();
    }

    /// Sends a request and waits for the response routed by id.
    fn send_request(&self, method: &str, params: Value) -> Result<Value, McpError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(McpError::Closed);
        }

        let started = Instant::now();
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel();
        self.pending_insert(id, tx)?;

        let request = JsonRpcRequest::new(id, method, params);
        let line = match encode_line::<McpError>(&request) {
            Ok(line) => line,
            Err(e) => {
                self.pending_remove(id);
                return Err(e);
            }
        };

        if let Err(e) = self.write_line(line, method, started) {
            self.pending_remove(id);
            return Err(e);
        }

        match self
            .stdin
            .receive(&rx, self.timeout.saturating_sub(started.elapsed()), None)
        {
            Ok(result) => {
                map_method_not_found(result, method, |m| McpError::Unsupported { method: m })
            }
            Err(RecvTimeoutError::Timeout) => {
                self.pending_remove(id);
                Err(McpError::Timeout {
                    method: method.to_string(),
                    timeout: self.timeout,
                })
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.pending_remove(id);
                Err(McpError::Closed)
            }
        }
    }

    /// Sends a notification (no id, no response expected).
    fn send_notification(&self, method: &str, params: Value) -> Result<(), McpError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(McpError::Closed);
        }
        let notification = JsonRpcNotification::new(method, params);
        let line = encode_line::<McpError>(&notification)?;
        self.write_line(line, method, Instant::now())
    }

    fn write_line(&self, line: String, method: &str, started: Instant) -> Result<(), McpError> {
        self.stdin
            .write(line, self.timeout.saturating_sub(started.elapsed()), None)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => McpError::Timeout {
                    method: method.into(),
                    timeout: self.timeout,
                },
                RecvTimeoutError::Disconnected => McpError::Closed,
            })
    }

    fn pending_insert(
        &self,
        id: u64,
        tx: mpsc::Sender<Result<Value, McpError>>,
    ) -> Result<(), McpError> {
        // Fail fast on a poisoned lock (same as anima-acp): silently
        // dropping the pending entry would leave the caller waiting out
        // the full timeout for a response that can never be routed.
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| McpError::Transport("pending-requests lock poisoned".into()))?;
        // EOF may have drained the map since send_request's fast-path check.
        if self.closed.load(Ordering::SeqCst) {
            return Err(McpError::Closed);
        }
        pending.insert(id, tx);
        Ok(())
    }

    fn pending_remove(&self, id: u64) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&id);
        }
    }

    /// Shared shutdown path for `close` and `Drop`.
    fn shutdown(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        // Fail all in-flight requests instead of letting callers wait out the timeout.
        if let Ok(mut pending) = self.pending.lock() {
            for (_, tx) in pending.drain() {
                let _ = tx.send(Err(McpError::Closed));
            }
        }
        self.stdin.close();
        drop(self.child.take());
        if let Some(reader) = self.reader.take() {
            let _ = reader.finish(Duration::from_millis(100));
        }
    }
}

impl Drop for McpStdioClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(all(test, unix))]
#[test]
fn registration_after_stdout_eof_fails_even_with_writable_stdin() {
    use std::os::unix::process::CommandExt;

    const ROLE: &str = "ANIMA_MCP_TEST_WRITABLE_STDIN";
    let exe = std::env::current_exe().unwrap();
    let args = [
        "--quiet",
        "--exact",
        "client::registration_after_stdout_eof_fails_even_with_writable_stdin",
        "--nocapture",
    ];
    match std::env::var(ROLE).as_deref() {
        Ok("redirect") => {
            // Replace the pipe writer without closing stdin or changing the child PID.
            let err = Command::new(exe)
                .args(args)
                .env(ROLE, "read")
                .stdout(Stdio::null())
                .exec();
            panic!("failed to redirect child stdout: {err}");
        }
        Ok("read") => {
            assert_eq!(std::io::stdin().read_line(&mut String::new()).unwrap(), 1);
            return;
        }
        _ => {}
    }
    let mut client = McpStdioClient::spawn(
        exe.to_str().unwrap(),
        &args,
        Some(&[(ROLE.into(), "redirect".into())]),
    )
    .unwrap();
    client
        .reader
        .take()
        .unwrap()
        .finish(Duration::from_secs(2))
        .unwrap();
    let (tx, _) = mpsc::channel();
    assert!(matches!(
        client.pending_insert(1, tx),
        Err(McpError::Closed)
    ));
    assert!(client.pending.lock().unwrap().is_empty());
    client
        .write_line("\n".into(), "test", Instant::now())
        .unwrap();
    assert!(client.child.as_mut().unwrap().wait().unwrap().success());
}

#[cfg(all(test, unix))]
#[test]
fn pending_requests_end_on_stdout_eof() {
    use std::os::unix::process::CommandExt;

    const CHILD: &str = "ANIMA_MCP_TEST_PENDING_EOF";
    let exe = std::env::current_exe().unwrap();
    let args = [
        "--quiet",
        "--exact",
        "client::pending_requests_end_on_stdout_eof",
        "--nocapture",
    ];
    match std::env::var(CHILD).as_deref() {
        Ok("redirect") => {
            // Wait for both registrations before closing only the stdout pipe.
            assert_eq!(std::io::stdin().read_line(&mut String::new()).unwrap(), 1);
            let err = Command::new(exe)
                .args(args)
                .env(CHILD, "read")
                .stdout(Stdio::null())
                .exec();
            panic!("failed to redirect child stdout: {err}");
        }
        Ok("read") => {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).unwrap();
            assert_eq!(line, "settled\n");
            return;
        }
        _ => {}
    }
    let mut client = McpStdioClient::spawn(
        exe.to_str().unwrap(),
        &args,
        Some(&[(CHILD.into(), "redirect".into())]),
    )
    .unwrap();
    let (tx1, rx1) = mpsc::channel();
    let (tx2, rx2) = mpsc::channel();
    client.pending_insert(1, tx1).unwrap();
    client.pending_insert(2, tx2).unwrap();
    client
        .write_line("\n".into(), "test", Instant::now())
        .unwrap();
    client
        .reader
        .take()
        .unwrap()
        .finish(Duration::from_secs(2))
        .unwrap();
    for rx in [rx1, rx2] {
        let result = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(result, Err(McpError::Closed)));
    }
    assert!(client.pending.lock().unwrap().is_empty());
    client
        .write_line("settled\n".into(), "test", Instant::now())
        .unwrap();
    assert!(client.child.as_mut().unwrap().wait().unwrap().success());
}

/// Background reader: parses JSON-RPC lines from the child's stdout and routes
/// responses to pending requests by id.
fn reader_loop(
    stdout: std::process::ChildStdout,
    pending: Arc<Mutex<PendingMap>>,
    closed: Arc<AtomicBool>,
    stdin: Arc<Writer>,
) {
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(_) if closed.load(Ordering::Acquire) || stdin.closed() => break,
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(message) => handle_message(&message, &pending, &stdin),
                    Err(e) => {
                        tracing::debug!(target: "airi-mcp", "ignoring non-JSON line from server: {e}");
                    }
                }
            }
            Err(e) => {
                tracing::debug!(target: "airi-mcp", "stdout read error: {e}");
                break;
            }
        }
    }

    closed.store(true, Ordering::SeqCst);
    // EOF: fail every pending request so callers wake up with `Closed`.
    if let Ok(mut pending) = pending.lock() {
        for (_, tx) in pending.drain() {
            let _ = tx.send(Err(McpError::Closed));
        }
    }
}

/// Classifies one parsed message and dispatches it.
fn handle_message(message: &Value, pending: &Mutex<PendingMap>, stdin: &Writer) {
    let has_method = message.get("method").is_some();
    let id = message.get("id").cloned();

    match (has_method, id) {
        // Server-initiated request: answer with -32601 so the server does not hang.
        (true, Some(id_value)) => {
            let reply = serde_json::json!({
                "jsonrpc": "2.0",
                "id": id_value,
                "error": {
                    "code": -32601,
                    "message": "client does not support server-initiated requests"
                }
            });
            if let Ok(line) = encode_line::<McpError>(&reply) {
                stdin.notify(line);
            }
        }
        // Notification: nothing to route.
        (true, None) => {
            tracing::trace!(target: "airi-mcp", "ignoring server notification");
        }
        // Response: route by id.
        (false, Some(id_value)) => {
            let Some(key) = normalize_response_id(&id_value) else {
                tracing::debug!(target: "airi-mcp", "dropping response with unusable id");
                return;
            };
            let result = response_to_result(message);
            let tx = pending.lock().ok().and_then(|mut map| map.remove(&key));
            match tx {
                Some(tx) => {
                    let _ = tx.send(result);
                }
                None => {
                    tracing::debug!(target: "airi-mcp", "dropping response for unknown id {key}");
                }
            }
        }
        (false, None) => {
            tracing::debug!(target: "airi-mcp", "ignoring message with neither method nor id");
        }
    }
}

#[cfg(test)]
mod tdd_w111_tests {
    use super::*;

    fn cat_client() -> McpStdioClient {
        McpStdioClient::spawn("/bin/cat", &[], None).unwrap()
    }

    fn insert_pending(client: &McpStdioClient, id: u64) -> mpsc::Receiver<Result<Value, McpError>> {
        let (tx, rx) = mpsc::channel();
        client.pending_insert(id, tx).unwrap();
        rx
    }

    #[test]
    fn handle_message_routes_success_result_by_id() {
        let client = cat_client();
        let rx = insert_pending(&client, 7);
        let message = serde_json::json!({"jsonrpc": "2.0", "id": 7, "result": {"ok": true}});
        handle_message(&message, &client.pending, &client.stdin);
        let result = rx.recv().unwrap().unwrap();
        assert_eq!(result, serde_json::json!({"ok": true}));
        assert!(client.pending.lock().unwrap().is_empty());
    }

    #[test]
    fn handle_message_routes_error_response_preserving_code_message_data() {
        let client = cat_client();
        let rx = insert_pending(&client, 3);
        let message = serde_json::json!({
            "jsonrpc": "2.0", "id": 3,
            "error": {"code": -32000, "message": "boom", "data": {"detail": 1}}
        });
        handle_message(&message, &client.pending, &client.stdin);
        match rx.recv().unwrap() {
            Err(McpError::JsonRpc {
                code,
                message,
                data,
            }) => {
                assert_eq!(code, -32000);
                assert_eq!(message, "boom");
                assert_eq!(data, Some(serde_json::json!({"detail": 1})));
            }
            other => panic!("expected JsonRpc error, got {other:?}"),
        }
        assert!(client.pending.lock().unwrap().is_empty());
    }

    #[test]
    fn handle_message_routes_missing_result_as_null() {
        let client = cat_client();
        let rx = insert_pending(&client, 4);
        let message = serde_json::json!({"jsonrpc": "2.0", "id": 4});
        handle_message(&message, &client.pending, &client.stdin);
        assert_eq!(rx.recv().unwrap().unwrap(), Value::Null);
    }

    #[test]
    fn handle_message_routes_numeric_string_id() {
        let client = cat_client();
        let rx = insert_pending(&client, 9);
        let message = serde_json::json!({"jsonrpc": "2.0", "id": "9", "result": "matched"});
        handle_message(&message, &client.pending, &client.stdin);
        assert_eq!(rx.recv().unwrap().unwrap(), serde_json::json!("matched"));
        assert!(client.pending.lock().unwrap().is_empty());
    }

    #[test]
    fn handle_message_drops_unknown_and_unusable_ids_without_touching_pending() {
        let client = cat_client();
        let rx = insert_pending(&client, 5);
        for message in [
            serde_json::json!({"jsonrpc": "2.0", "id": 99, "result": 1}),
            serde_json::json!({"jsonrpc": "2.0", "id": -1, "result": 1}),
            serde_json::json!({"jsonrpc": "2.0", "id": "not-a-number", "result": 1}),
        ] {
            handle_message(&message, &client.pending, &client.stdin);
        }
        assert!(rx.try_recv().is_err());
        let pending = client.pending.lock().unwrap();
        assert_eq!(pending.len(), 1);
        assert!(pending.contains_key(&5));
    }

    #[test]
    fn handle_message_ignores_notification_and_idless_message() {
        let client = cat_client();
        let rx = insert_pending(&client, 5);
        handle_message(
            &serde_json::json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {}}),
            &client.pending,
            &client.stdin,
        );
        handle_message(
            &serde_json::json!({"jsonrpc": "2.0", "result": 1}),
            &client.pending,
            &client.stdin,
        );
        assert!(rx.try_recv().is_err());
        assert!(client.pending.lock().unwrap().contains_key(&5));
    }

    #[test]
    fn handle_message_answers_server_request_with_method_not_found() {
        let out = std::env::temp_dir().join(format!("anima-w111-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let out_str = out.to_str().unwrap().to_string();
        let mut client = McpStdioClient::spawn(
            "/bin/sh",
            &[
                "-c",
                "IFS= read -r line; printf %s \"$line\" > \"$ANIMA_W111_OUT\"",
            ],
            Some(&[("ANIMA_W111_OUT".to_string(), out_str)]),
        )
        .unwrap();
        let message = serde_json::json!({"jsonrpc": "2.0", "id": "srv-1", "method": "roots/list", "params": {}});
        handle_message(&message, &client.pending, &client.stdin);
        // The shell script exits after writing the reply line to the file.
        assert!(client.child.as_mut().unwrap().wait().unwrap().success());
        let reply = std::fs::read_to_string(&out).unwrap();
        let _ = std::fs::remove_file(&out);
        let reply: Value = serde_json::from_str(reply.trim()).unwrap();
        assert_eq!(reply["id"], serde_json::json!("srv-1"));
        assert_eq!(reply["error"]["code"], serde_json::json!(-32601));
        assert!(reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("server-initiated"));
    }

    #[test]
    fn spawn_missing_binary_is_spawn_error() {
        let result = McpStdioClient::spawn("/nonexistent/anima-w111-missing-server", &[], None);
        assert!(matches!(result, Err(McpError::Spawn(_))));
    }

    #[test]
    fn timeout_setter_round_trips_and_client_starts_open_with_pid() {
        const CHILD: &str = "ANIMA_MCP_TOOLS_LIST_TIMEOUT_PEER";
        if std::env::var(CHILD).as_deref() == Ok("1") {
            use serde_json::json;
            use std::io::{self, Write};

            let mut lines = io::stdin().lock().lines();
            let mut read =
                || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
            let mut out = io::stdout().lock();
            writeln!(out).unwrap(); // Separate libtest output from the handshake.
            let mut reply = |request: &Value, result: Value| {
                let frame = json!({"jsonrpc":"2.0", "id":request["id"], "result":result});
                writeln!(out, "{frame}").unwrap();
                out.flush().unwrap();
            };
            let init = read();
            assert_eq!(init["method"], "initialize");
            reply(
                &init,
                json!({
                    "protocolVersion":"2024-11-05", "capabilities":{"tools":{}},
                    "serverInfo":{"name":"timeout-peer", "version":"1"}
                }),
            );
            assert_eq!(read()["method"], "notifications/initialized");
            let expired = read();
            assert_eq!(expired["method"], "tools/list");
            // Withhold the first reply until the next request is pending.
            let next = read();
            assert_eq!(next["method"], "tools/list");
            assert_ne!(expired["id"], next["id"]);
            reply(&expired, json!({"tools":[{"name":"stale"}]}));
            reply(&next, json!({"tools":[{"name":"current"}]}));
            return;
        }

        let exe = std::env::current_exe().unwrap();
        let args = [
            "--quiet",
            "--exact",
            "client::tdd_w111_tests::timeout_setter_round_trips_and_client_starts_open_with_pid",
            "--nocapture",
        ];
        let mut client = McpStdioClient::spawn(
            exe.to_str().unwrap(),
            &args,
            Some(&[(CHILD.into(), "1".into())]),
        )
        .unwrap();
        assert_eq!(client.timeout(), DEFAULT_REQUEST_TIMEOUT);
        client.initialize().expect("initialize timeout peer");
        client.set_timeout(Duration::from_millis(123));
        assert_eq!(client.timeout(), Duration::from_millis(123));
        assert!(!client.is_closed());
        assert!(client.pid().is_some_and(|pid| pid > 0));

        match client.tools_list().unwrap_err() {
            McpError::Timeout { method, timeout } => {
                assert_eq!(method, "tools/list");
                assert_eq!(timeout, Duration::from_millis(123));
            }
            other => panic!("expected tools/list timeout, got {other:?}"),
        }
        assert!(client.pending.lock().unwrap().is_empty());
        client.set_timeout(DEFAULT_REQUEST_TIMEOUT);
        let tools = client.tools_list().expect("second tools/list");
        client.close();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "current");
    }

    #[test]
    fn spawn_with_cwd_runs_child_in_configured_directory() {
        let dir = std::env::temp_dir().join(format!("anima-mcp-cwd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let client = McpStdioClient::spawn_with_cwd("sleep", &["30"], None, Some(dir.as_path()))
            .expect("spawn_with_cwd must accept a valid cwd");
        let pid = client.pid().expect("spawned child must have a pid");
        let actual =
            std::fs::read_link(format!("/proc/{pid}/cwd")).expect("child cwd must be readable");
        let expected = dir.canonicalize().unwrap_or(dir.clone());
        client.close();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(
            actual, expected,
            "stdio server must run in the configured cwd"
        );
    }

    #[test]
    fn spawn_with_empty_cwd_behaves_like_no_cwd() {
        let empty = std::path::Path::new("");
        let client = McpStdioClient::spawn_with_cwd("/bin/cat", &[], None, Some(empty))
            .expect("empty cwd must be treated as unset");
        let pid = client.pid().expect("empty-cwd child must have a pid");
        assert!(pid > 0);
        #[cfg(target_os = "linux")]
        let empty_cwd = std::fs::read_link(format!("/proc/{pid}/cwd"));
        client.close();

        #[cfg(target_os = "linux")]
        {
            let unset = cat_client();
            let pid = unset.pid().expect("unset-cwd child must have a pid");
            assert!(pid > 0);
            let unset_cwd = std::fs::read_link(format!("/proc/{pid}/cwd"));
            unset.close();

            let parent = std::env::current_dir().unwrap().canonicalize().unwrap();
            let actual = empty_cwd.expect("empty-cwd child directory must be readable");
            assert_eq!(
                actual,
                unset_cwd.expect("unset-cwd child directory must be readable")
            );
            assert_eq!(actual, parent);
        }
    }
}
