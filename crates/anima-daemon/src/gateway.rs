// SPDX-License-Identifier: MIT

//! Gateway hosting: the `airi-channel` WebSocket gateway, served from the
//! always-on daemon instead of the desktop app.
//!
//! ## Topology (see `docs/design-daemon-gateway.md`)
//!
//! ```text
//!   external clients ─── ws(s)://[hostname]:6121 ───▶ airi-daemon
//!                                                       │  org.moeru.airi.Daemon1 (control)
//!                                                       ▼
//!                                               D-Bus methods GetGatewayConfig /
//!                                               ApplyGatewayConfig / RegenerateGatewayToken
//! ```
//!
//! The gateway binds `<hostname>:<port>` (default loopback, port from
//! `SERVER_CHANNEL_PORT`, falling back to 6121). With a `tlsConfig` flag in
//! the config it serves `wss://` using a locally minted CA + SAN-covered
//! certificate (see [`anima_channel::certs`]) — required for anything beyond
//! loopback (LAN/VPN/tailnet). A public-internet relay with per-client
//! tokens does not exist yet; do not expose this to the open internet.
//!
//! ## Config adoption (upgrading from the in-app server)
//!
//! The Electrobun/Electron desktop app kept its gateway config at
//! `<userData>/server-channel-config.json`. On first start the daemon adopts
//! the newest matching file into its own daemon-owned path
//! (`<data>/airi-slint/server-channel/config.json`), preserving the
//! `authToken` so previously paired devices keep working. The daemon-owned
//! copy is authoritative from then on; the app's settings UI is expected to
//! talk to the daemon via D-Bus (`ApplyGatewayConfig`) instead of editing
//! files directly.
//!
//! `AIRI_SERVER_CHANNEL_CONFIG=<path>` overrides everything and is used
//! write-through (the daemon edits the file in place), so app and daemon
//! never diverge when both are pointed at it.
//!
//! ## Port contention during transition
//!
//! Until the desktop app stops hosting its own in-app server (it will once
//! the renderer is re-backed to D-Bus), exactly one of them can bind 6121.
//! The daemon retries every 15 s and reports `bound: false` + `lastError`
//! through `GetGatewayConfig` in the meantime; awareness functions are
//! unaffected either way.

use crate::core::CoreService;
use crate::events::EventPublisher;
use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Boxed RPC handler shared by every registered method in `RendererHandlers`.
type RpcHandler =
    Box<dyn Fn(&str, &serde_json::Value) -> Result<serde_json::Value, String> + Send + Sync>;

use anima_channel::{
    get_or_create_certs, load_or_heal, san_domains, uuid::uuid_v4, ChannelConfig, ChannelServer,
    GatewayControlApply, GatewayControlStatus, ServerHandle,
};

/// How often the daemon re-tries a failed bind (e.g. while the desktop app
/// still holds the port).
const RETRY_INTERVAL: Duration = Duration::from_secs(15);

/// Hard ceiling for client-supplied `limit` in list/search RPCs. Without it a
/// single RPC can ask the store for `usize::MAX` rows (the store converts with
/// `i64::try_from(limit).unwrap_or(i64::MAX)`), i.e. an unbounded table scan.
const RPC_MAX_LIMIT: usize = 500;
/// Hard ceiling on rows the in-daemon journal search is willing to scan.
/// `JournalRepo` has no query pushdown yet; see the store-side follow-up.
const JOURNAL_SEARCH_SCAN_CAP: usize = 100_000;
/// Hard cap on the dimensionality of a client-supplied embedding vector
/// (journal.append embedding / journal.search queryEmbedding). Anything
/// beyond this is truncated; non-numeric entries are dropped. Prevents an
/// unbounded allocation from a hostile or buggy client.
const JOURNAL_EMBEDDING_MAX_DIM: usize = 4096;
/// Hard ceiling on the total `content` bytes one in-daemon journal search
/// pulls into memory. The scan is row-bounded by
/// [`JOURNAL_SEARCH_SCAN_CAP`] and byte-bounded here, so a handful of huge
/// entries cannot turn the search into an unbounded allocation.
const JOURNAL_SEARCH_MAX_SCAN_BYTES: u64 = 8 * 1024 * 1024;
/// Default page size for list RPCs that take a client `limit`
/// (`sessions.list` today), clamped by [`RPC_MAX_LIMIT`].
const DEFAULT_LIST_LIMIT: usize = 50;
/// Hard cap on the number of blocks a single `stmm.upsert` RPC may carry.
const STMM_UPSERT_MAX_BLOCKS: usize = 100;
/// Hard cap on the byte size of a single block's `content` field.
const STMM_UPSERT_MAX_CONTENT_BYTES: usize = 64 * 1024;
/// Hard cap on the byte size of a block's `id` field.
const STMM_UPSERT_MAX_ID_BYTES: usize = 256;
/// Hard cap on the number of source session ids a single block may carry.
const STMM_UPSERT_MAX_SOURCE_SESSION_IDS: usize = 32;

/// Strip inline base64 payloads from message metadata before it goes out on
/// the wire. `chat.history` returns whole turns; two capped attachments make
/// the reply exceed the 1 MiB WS frame cap and break the Rust client decoder.
/// Only `attachments[].data` is removed — mime type, file name, URL and every
/// sibling metadata field are preserved. Stored messages are untouched.
fn history_metadata_without_attachment_data(metadata: &serde_json::Value) -> serde_json::Value {
    let mut metadata = metadata.clone();
    if let Some(attachments) = metadata
        .get_mut("attachments")
        .and_then(|attachments| attachments.as_array_mut())
    {
        for attachment in attachments {
            if let Some(attachment) = attachment.as_object_mut() {
                attachment.remove("data");
            }
        }
    }
    metadata
}

/// Room reserved inside one WebSocket frame for the `GatewayServerFrame::Rpc`
/// envelope (`type`, `action`, `ok`, and an optional echoed client `id`).
/// Mirrors the vault archive guard: the `data` field plus its wrapper must fit
/// the transport's single-frame cap.
const SESSION_EXPORT_ENVELOPE_BYTES: u64 = 8192;
/// Max serialized size of the `data` field of a `sessions.export` reply. The
/// handler's value is wrapped in an RPC envelope before being written as a
/// frame, so the frame cap minus the envelope is the real data budget; the
/// store's 8 MiB export bound is much larger.
const SESSION_EXPORT_MAX_DATA_BYTES: u64 =
    anima_channel::ws::MAX_WS_PAYLOAD_BYTES - SESSION_EXPORT_ENVELOPE_BYTES;

/// Reject an export reply whose serialized `data` cannot fit in one WS frame
/// together with its RPC envelope. Callers must never hand an over-limit frame
/// to the transport, so return a typed, user-safe error instead.
fn session_export_reply(value: serde_json::Value) -> Result<serde_json::Value, String> {
    let serialized = serde_json::to_string(&value).map_err(|e| e.to_string())?;
    if serialized.len() as u64 > SESSION_EXPORT_MAX_DATA_BYTES {
        return Err(format!(
            "session export exceeds the {} byte transport limit ({} byte data budget)",
            anima_channel::ws::MAX_WS_PAYLOAD_BYTES,
            SESSION_EXPORT_MAX_DATA_BYTES
        ));
    }
    Ok(value)
}

/// Prefix recognized by `anima-channel`'s RPC dispatch as `rpc_actions_disabled`.
pub(crate) const ACTIONS_DISABLED_PREFIX: &str = "actions-disabled";

/// Hard cap on a single MCP tool call or short ACP RPC, independent of any
/// client-supplied `timeout`. Keeps a hung tool server from holding an RPC
/// handler thread. ACP prompts use `ACP_PROMPT_DEADLINE` instead: a real LLM
/// turn can take minutes (client default 300 s).
const MCP_ACP_DEADLINE: Duration = Duration::from_secs(30);
const ACP_PROMPT_DEADLINE: Duration = Duration::from_secs(320);

/// Shared cancellation flag for one deadline-bound MCP/ACP call. The caller
/// sets it on timeout; the worker checks it between RPCs and stops early.
#[derive(Clone)]
struct McpAcpDeadline {
    expired_flag: Arc<AtomicBool>,
    start: Instant,
    deadline: Duration,
}

impl McpAcpDeadline {
    fn new(deadline: Duration) -> Self {
        Self {
            expired_flag: Arc::new(AtomicBool::new(false)),
            start: Instant::now(),
            deadline,
        }
    }

    fn expired(&self) -> bool {
        self.expired_flag.load(Ordering::SeqCst)
    }

    /// Time left before the caller's deadline, minus a safety margin so the
    /// blocked RPC unwinds before the observer gives up.
    fn remaining(&self, margin: Duration) -> Duration {
        self.deadline
            .saturating_sub(self.start.elapsed())
            .saturating_sub(margin)
            .max(Duration::from_millis(1))
    }

    /// Check after an RPC so the worker stops as soon as the caller times out.
    fn check<T>(&self, result: Result<T, String>) -> Result<T, String> {
        if self.expired() {
            Err("MCP/ACP handler exceeded server deadline".to_string())
        } else {
            result
        }
    }
}

/// Run an MCP/ACP handler under a mandatory server-side deadline.
/// `anima-channel` already runs every registered handler off the connection
/// reader; this second bound ensures direct callers cannot wait forever.
/// Client calls are bounded strictly below this deadline, and the token stops
/// the worker between calls if the caller gives up anyway.
fn with_mcp_acp_deadline<F>(deadline: Duration, f: F) -> Result<serde_json::Value, String>
where
    F: FnOnce(McpAcpDeadline) -> Result<serde_json::Value, String> + Send + 'static,
{
    let token = McpAcpDeadline::new(deadline);
    let worker_token = token.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("airi-daemon-mcp-acp".to_string())
        .spawn(move || {
            let _ = tx.send(f(worker_token));
        })
        .map_err(|e| format!("failed to start MCP/ACP handler: {e}"))?;
    match rx.recv_timeout(deadline) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            token.expired_flag.store(true, Ordering::SeqCst);
            Err(format!(
                "MCP/ACP handler exceeded {deadline:?} server deadline"
            ))
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err("MCP/ACP handler worker died".to_string())
        }
    }
}

/// Keep each client-side timeout strictly inside the worker's remaining budget,
/// so a blocked RPC unwinds and drops its client before the observer times out.
fn bounded_client_timeout(
    value: &serde_json::Value,
    deadline: &McpAcpDeadline,
    margin: Duration,
) -> Duration {
    value
        .get("timeout")
        .and_then(|v| v.as_u64())
        .map(Duration::from_secs)
        .unwrap_or(Duration::from_secs(5))
        .min(deadline.remaining(margin))
}

/// Client-supplied ACP prompt timeout, bounded by the worker's remaining budget.
fn acp_prompt_deadline(value: &serde_json::Value, deadline: &McpAcpDeadline) -> Duration {
    value
        .get("prompt_timeout")
        .and_then(|v| v.as_u64())
        .map(Duration::from_secs)
        .unwrap_or(anima_acp::DEFAULT_PROMPT_TIMEOUT)
        .min(deadline.remaining(Duration::from_secs(10)))
}

/// Build the registry spawn spec from an ACP verb payload (wave61 F2
/// wiring): command/args/env plus the bounded timeouts and the permission
/// policy. `permission_policy: "prompt"` keeps the human in the loop
/// (requests are published as gateway events and answered via
/// `acp.answer_permission`); anything else keeps the historical
/// `auto-all` default (with `auto-read` narrowing to read-like calls).
fn acp_agent_spec(value: &serde_json::Value, deadline: &McpAcpDeadline) -> anima_acp::AcpAgentSpec {
    let command = value
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let args: Vec<String> = value
        .get("args")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let policy = match value
        .get("permission_policy")
        .and_then(|v| v.as_str())
        .unwrap_or("auto-all")
    {
        "auto-read" => anima_acp::PermissionPolicy::AutoRead,
        "prompt" => anima_acp::PermissionPolicy::Prompt,
        _ => anima_acp::PermissionPolicy::AutoAll,
    };
    let mut spec = anima_acp::AcpAgentSpec::new(command, args);
    spec.env = parse_env(value);
    spec.permission_policy = policy;
    spec.request_timeout = bounded_client_timeout(value, deadline, Duration::from_secs(10));
    spec.prompt_timeout = acp_prompt_deadline(value, deadline);
    spec
}

/// Run one streamed prompt turn on a registered session (wave61 F2 wiring).
///
/// Delegates to the client's callback-based streamed prompt, which reuses
/// `prompt`'s bounded drain (client prompt timeout, cancel on timeout,
/// pending removed) and publishes every `session/update` as a gateway
/// event (`acp.update`) while collecting it for the reply. Turn cleanup
/// is local-only (subscription + unanswered permission requests); the
/// agent session and registry handle stay live for follow-up prompts.
/// The worker deadline still bounds the call from the outside.
fn prompt_via_stream(
    registry: &Arc<anima_acp::AcpClientRegistry>,
    session_id: &str,
    prompt_text: &str,
    deadline: &McpAcpDeadline,
    publisher: &EventPublisher,
) -> Result<(anima_acp::PromptResult, Vec<serde_json::Value>), String> {
    let client = registry.client_for(session_id).map_err(|e| e.to_string())?;
    let mut wire_updates: Vec<serde_json::Value> = Vec::new();
    let result = client.prompt_with_updates(session_id, prompt_text, |update| {
        let kind = update.update_kind();
        let text = update.agent_text();
        publisher.acp_update(session_id, kind, text);
        wire_updates.push(serde_json::json!({ "kind": kind, "text": text }));
    });
    if deadline.expired() {
        return Err("MCP/ACP handler exceeded server deadline".to_string());
    }
    let result = result.map_err(|e| e.to_string())?;
    Ok((result, wire_updates))
}

/// Wire shape for a `session/update` collected during load/resume setup:
/// the same `{kind, text}` pair `prompt_via_stream` publishes.
fn acp_wire_update(update: &anima_acp::SessionUpdate) -> serde_json::Value {
    serde_json::json!({
        "kind": update.update_kind(),
        "text": update.agent_text(),
    })
}

/// Wire shape for a [`anima_acp::SessionSetupResult`] (load/resume reply):
/// session handle, replayed updates (also published as `acp.update`
/// events), initial mode state, and config options verbatim.
fn acp_setup_reply(result: &anima_acp::SessionSetupResult) -> serde_json::Value {
    let modes = result.modes.as_ref().map(|state| {
        serde_json::json!({
            "currentModeId": state.current_mode_id,
            "availableModes": state
                .available_modes
                .iter()
                .map(|m| serde_json::json!({
                    "id": m.id,
                    "name": m.name,
                    "description": m.description,
                }))
                .collect::<Vec<_>>(),
        })
    });
    serde_json::json!({
        "sessionId": result.session_id,
        "updateCount": result.updates.len(),
        "updates": result.updates.iter().map(acp_wire_update).collect::<Vec<_>>(),
        "modes": modes,
        "configOptions": result.config_options,
    })
}

/// Session handle from an ACP verb payload (`session_id`/`sessionId`),
/// the same dual-key convention as `acp.cancel`/`acp.prompt`.
fn acp_session_id(value: &serde_json::Value) -> String {
    value
        .get("session_id")
        .or_else(|| value.get("sessionId"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// Working directory from a load/resume payload (`cwd`, optional).
fn acp_cwd(value: &serde_json::Value) -> Option<std::path::PathBuf> {
    value
        .get("cwd")
        .and_then(|v| v.as_str())
        .map(std::path::PathBuf::from)
}

/// Per-call check for mutating-verb opt-ins in `config.json`.
///
/// Reads the file on every call so a live disable takes effect immediately.
/// Requires literal JSON `true` for `allowActions`; missing file/key, wrong
/// type, and invalid JSON all fail closed. Loopback binds need no second
/// flag. Non-loopback binds (LAN/VPN/tailnet) additionally require literal
/// JSON `true` for `allowRemoteActions`: a remote client is trusted for
/// mutating verbs only when a local operator has explicitly opted in on that
/// bind. Authentication is separate — the shared `authToken` still gates the
/// connection — and this flag alone does not authorize internet exposure
/// (see `docs/decision-remote-client-trust.md`). Error text names flags and
/// the config path, never credentials.
fn require_actions(config_path: &Path, hostname: &str) -> Result<(), String> {
    let value = fs::read_to_string(config_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
    let enabled = value
        .as_ref()
        .and_then(|v| v.get("allowActions"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if !enabled {
        return Err(format!(
            "{ACTIONS_DISABLED_PREFIX}: gateway actions are off; set \"allowActions\": true in {}",
            config_path.display()
        ));
    }
    if !is_loopback_hostname(hostname) {
        let remote_enabled = value
            .as_ref()
            .and_then(|v| v.get("allowRemoteActions"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if !remote_enabled {
            return Err(format!(
                "{ACTIONS_DISABLED_PREFIX}: gateway actions require \"allowRemoteActions\": true for a non-loopback hostname in {}",
                config_path.display()
            ));
        }
    }
    Ok(())
}

/// Receive the next chat event, transparently recovering from a lagged
/// broadcast receiver. `Lagged` means the bounded bus dropped events while we
/// were behind — not that the stream ended. Only `Closed` terminates it.
async fn recv_chat_event(
    rx: &mut tokio::sync::broadcast::Receiver<anima_core::chat::ChatEvent>,
) -> Option<anima_core::chat::ChatEvent> {
    loop {
        match rx.recv().await {
            Ok(ev) => return Some(ev),
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
        }
    }
}

/// Session id carried by a chat event. The `ChatService` bus is shared by
/// every turn, so each pump must drop events that belong to another session.
fn chat_event_session(ev: &anima_core::chat::ChatEvent) -> &str {
    use anima_core::chat::ChatEvent;
    match ev {
        ChatEvent::Delta { session, .. }
        | ChatEvent::MessageDone { session, .. }
        | ChatEvent::StatusChanged { session, .. }
        | ChatEvent::Error { session, .. } => session,
    }
}

const SERVER_CHANNEL_DIR: &str = "server-channel";
const CERTS_DIR: &str = "certs";
const CONFIG_FILE: &str = "config.json";

/// A D-Bus caller's request (kept pure so tests can drive it without a bus).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayRequest {
    /// Read the effective config + listener state. Never logs credentials.
    Get,
    /// Apply a config patch (raw JSON object string, Electron handler shape:
    /// `{ websocketTlsConfig?: {} | null, authToken?, hostname? }`; the legacy
    /// `tlsConfig` spelling for the TLS flag is also accepted).
    Apply(String),
    /// Rotate the shared auth token; affects new connections (existing
    /// sessions are not force-closed, matching the in-app server).
    RegenerateToken,
}

struct Inner {
    hostname: String,
    auth_token: String,
    /// The persisted/user-configured TLS flag (`tlsConfig` in the file).
    tls_flag: bool,
    /// The transport actually bound: `tls_flag || !loopback(hostname)`.
    bound_tls: bool,
    bound: bool,
    last_error: Option<String>,
    adopted_from: Option<PathBuf>,
    server: Option<ServerHandle>,
    last_attempt: Instant,
}

/// The daemon's gateway state. Owns the listener handle (if any) and the
/// effective config; D-Bus handlers read/mutate it under a mutex.
pub struct Gateway {
    config_path: PathBuf,
    cert_dir: PathBuf,
    /// Explicit bind port, or `None` to use `SERVER_CHANNEL_PORT`/6121.
    /// Tests pass `Some(0)` for an ephemeral port.
    port_override: Option<u16>,
    inner: Mutex<Inner>,
    core: CoreService,
    /// The one bus shared by every bind (including retries/rebinds) and every
    /// D-Bus handler. Created once here so captures never go stale on rebind.
    publisher: EventPublisher,
    /// Spawn-once ACP agents keyed by session handle (wave61 F2 wiring):
    /// `acp.create_session`/`acp.prompt`/`acp.cancel` reuse the live client
    /// instead of respawning per verb. One registry per `Gateway`; every
    /// `renderer_handlers` bind clones the same `Arc`, mirroring the bus.
    acp_registry: Arc<anima_acp::AcpClientRegistry>,
}

impl Gateway {
    pub fn start_with_core(
        port_override: Option<u16>,
        adopt_from: Option<PathBuf>,
        core: CoreService,
    ) -> Self {
        let Some(data_dir) = dirs::data_dir() else {
            return Self::disabled_with_core(
                port_override,
                "no data dir for this platform; gateway disabled",
                core,
            );
        };
        Self::start_in(
            data_dir.join("airi-slint").join(SERVER_CHANNEL_DIR),
            port_override,
            adopt_from,
            core,
        )
    }

    fn start_in(
        config_dir: PathBuf,
        port_override: Option<u16>,
        adopt_from: Option<PathBuf>,
        core: CoreService,
    ) -> Self {
        let config_path = config_dir.join(CONFIG_FILE);
        let cert_dir = config_dir.join(CERTS_DIR);

        // 1. Explicit override path: write through, never copy.
        let explicit = std::env::var("AIRI_SERVER_CHANNEL_CONFIG")
            .ok()
            .map(PathBuf::from);
        let (config_path, adopted_from) = match explicit {
            Some(path) => (path, None),
            None => match adopt_from {
                Some(source) => adopt(&source, &config_path).map_or_else(
                    |err| {
                        eprintln!("airi-daemon: gateway config adoption from {} failed: {err}; minting fresh", source.display());
                        (config_path.clone(), None)
                    },
                    |source| (config_path.clone(), Some(source)),
                ),
                None => {
                    if config_path.exists() {
                        (config_path.clone(), None)
                    } else {
                        match find_adoptable() {
                            Some(source) => adopt(&source, &config_path).map_or_else(
                                |err| {
                                    eprintln!("airi-daemon: gateway config adoption from {} failed: {err}; minting fresh", source.display());
                                    (config_path.clone(), None)
                                },
                                |source| (config_path.clone(), Some(source)),
                            ),
                            None => (config_path.clone(), None),
                        }
                    }
                }
            },
        };

        let gateway = Self {
            config_path,
            cert_dir,
            port_override,
            core: core.clone(),
            publisher: EventPublisher::new(anima_channel::EventBus::with_defaults()),
            acp_registry: Arc::new(anima_acp::AcpClientRegistry::new()),
            inner: Mutex::new(Inner {
                hostname: DEFAULT_HOSTNAME_PLACEHOLDER.to_string(),
                auth_token: String::new(),
                tls_flag: false,
                bound_tls: false,
                bound: false,
                last_error: None,
                adopted_from,
                server: None,
                last_attempt: Instant::now() - RETRY_INTERVAL,
            }),
        };

        // Publish the initial, secret-free health snapshot once. Nothing
        // mutates core health at runtime today; the publisher dedupes further
        // repeats so `core.status` RPCs never echo an unchanged reading as a
        // fresh event. Publishing before any bind is harmless (no lanes yet).
        if let Ok(reply) = gateway.core.status_reply() {
            gateway.publisher().status_changed(
                reply.core_available,
                reply.store_available,
                reply.store_health,
                None,
            );
        } else {
            gateway
                .publisher()
                .status_changed(false, false, "unavailable", None);
        }

        // 2. Load/heal the persisted config, then bind.
        match load_or_heal(&gateway.config_path) {
            Ok(config) => {
                if let Err(err) = validate_hostname(&config.hostname) {
                    gateway.set_error(format!("config load/heal failed: {err}"));
                    return gateway;
                }
                gateway.bind_once(&config);
                let inner = gateway.inner.lock().unwrap_or_else(|e| e.into_inner());
                if inner.bound {
                    eprintln!(
                        "airi-daemon: gateway listening on {}:{} (TLS: {})",
                        inner.hostname,
                        gateway.port(),
                        inner.bound_tls
                    );
                } else {
                    eprintln!(
                        "airi-daemon: gateway not bound ({}); will retry",
                        inner.last_error.as_deref().unwrap_or("unknown error")
                    );
                }
            }
            Err(err) => {
                gateway.set_error(format!("config load/heal failed: {err}"));
            }
        }
        gateway
    }

    pub fn start_disabled_with_core(reason: &str, core: CoreService) -> Self {
        Self::disabled(port_from_env(), reason, core)
    }

    fn disabled_with_core(port_override: Option<u16>, reason: &str, core: CoreService) -> Self {
        Self::disabled(port_override, reason, core)
    }

    fn disabled(port_override: Option<u16>, reason: &str, core: CoreService) -> Self {
        Self {
            config_path: PathBuf::new(),
            cert_dir: PathBuf::new(),
            port_override,
            core,
            publisher: EventPublisher::new(anima_channel::EventBus::with_defaults()),
            acp_registry: Arc::new(anima_acp::AcpClientRegistry::new()),
            inner: Mutex::new(Inner {
                hostname: String::new(),
                auth_token: String::new(),
                tls_flag: false,
                bound_tls: false,
                bound: false,
                last_error: Some(reason.to_string()),
                adopted_from: None,
                server: None,
                last_attempt: Instant::now() - RETRY_INTERVAL,
            }),
        }
    }

    /// Re-attempt binding if the listener is down and the cooldown elapsed.
    /// Called from the daemon's poll loop; internally rate-limited. No-op
    /// when the gateway was never configured (`--no-gateway`).
    pub fn maybe_retry(&self) {
        if self.config_path.as_os_str().is_empty() {
            return; // disabled via --no-gateway
        }
        let do_retry = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            !inner.bound && inner.last_attempt.elapsed() >= RETRY_INTERVAL
        };
        if do_retry {
            match load_or_heal(&self.config_path) {
                Ok(config) => {
                    if let Err(err) = validate_hostname(&config.hostname) {
                        // Consume the cooldown like any other failed attempt so
                        // the poll loop does not hammer the config file.
                        self.set_error(format!("config load/heal failed: {err}"));
                    } else {
                        self.bind_once(&config);
                    }
                }
                Err(err) => {
                    // Failure must also consume the cooldown, otherwise the
                    // poll loop hammers the config file at ~50 reads/s.
                    self.set_error(format!("config load/heal failed: {err}"));
                }
            }
        }
    }

    /// Handle one D-Bus gateway request. Returns the reply payload string.
    pub fn handle(&self, request: &GatewayRequest) -> String {
        match request {
            GatewayRequest::Get => self.get_json(),
            GatewayRequest::Apply(raw) => self.apply(raw),
            GatewayRequest::RegenerateToken => self.regenerate_token(),
        }
    }

    fn get_json(&self) -> String {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let ca_cert = self.cert_dir.join(anima_channel::certs::CA_CERT_FILE);
        serde_json::to_string(&GatewayControlStatus {
            hostname: inner.hostname.clone(),
            port: self.port(),
            tls_enabled: inner.bound_tls,
            bound: inner.bound,
            last_error: inner.last_error.clone(),
            adopted_from: inner.adopted_from.as_ref().map(|p| p.display().to_string()),
            ca_cert_path: ca_cert.is_file().then(|| ca_cert.display().to_string()),
            auth_token: inner.auth_token.clone(),
        })
        .expect("GatewayControlStatus serialization cannot fail")
    }

    fn apply(&self, raw: &str) -> String {
        let patch: GatewayControlApply = match serde_json::from_str(raw) {
            Ok(patch) => patch,
            Err(_) => {
                return serde_json::json!({ "ok": false, "error": "expected a JSON object payload" })
                    .to_string();
            }
        };

        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut hostname = inner.hostname.clone();
        if let Some(h) = patch.hostname.as_deref() {
            let h = h.trim();
            if !h.is_empty() {
                hostname = h.to_string();
            }
        }

        // Reject wildcard binds before persisting: a wildcard is not a DNS
        // name and would force TLS with a cert that covers no dialable address.
        if let Err(err) = validate_hostname(&hostname) {
            let message = format!("invalid gateway hostname: {err}");
            inner.last_error = Some(message.clone());
            return serde_json::json!({ "ok": false, "error": message }).to_string();
        }

        let auth_token = match patch.auth_token.as_deref() {
            Some(t) if !t.trim().is_empty() => t.trim().to_string(),
            _ => inner.auth_token.clone(),
        };

        // `tlsConfig`/`websocketTlsConfig` are opaque flags: undefined =
        // keep, null = disable, anything else = enable (always `{}`).
        // The legacy `tlsConfig` spelling wins, as before.
        let tls_flag = patch
            .tls_config
            .as_ref()
            .or(patch.websocket_tls_config.as_ref());
        let mut tls = inner.tls_flag;
        match tls_flag {
            None => {}                                    // key absent: keep the current flag
            Some(serde_json::Value::Null) => tls = false, // explicit `null`: disable
            Some(_) => tls = true,                        // any other value: enable
        }

        // `allow_actions: None` — `persist` re-injects the live `allowActions`
        // value from the existing file, so D-Bus rewrites preserve the opt-in.
        let config = ChannelConfig {
            hostname: hostname.clone(),
            auth_token: auth_token.clone(),
            tls_config: tls.then(|| serde_json::json!({})),
            allow_actions: None,
        };
        if let Err(err) = Self::persist(&self.config_path, &config) {
            let message = format!("failed to persist gateway config: {err}");
            inner.last_error = Some(message.clone());
            return serde_json::json!({ "ok": false, "error": message }).to_string();
        }

        // Rebind with the new effective config (bind_once syncs Inner).
        drop(inner);
        self.bind_once(&config);

        // A persisted-but-unbound apply must not look like a success:
        // report ok:false with the bind error (Get's last_error unchanged).
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !inner.bound {
            let message = inner
                .last_error
                .clone()
                .unwrap_or_else(|| "gateway did not bind with the new config".to_string());
            return serde_json::json!({ "ok": false, "error": message }).to_string();
        }

        // Reply with the transport actually bound, not the persisted flag: a
        // non-loopback hostname forces TLS on even when `tlsConfig` is unset,
        // and clients must not be pointed at `ws://` in that case.
        let bound_tls = inner.bound_tls;
        serde_json::json!({
            "websocketTlsConfig": if bound_tls { serde_json::json!({}) } else { serde_json::Value::Null },
            "authToken": auth_token,
            "hostname": hostname,
        })
        .to_string()
    }

    fn regenerate_token(&self) -> String {
        let config = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            ChannelConfig {
                hostname: inner.hostname.clone(),
                auth_token: uuid_v4(),
                tls_config: inner.tls_flag.then(|| serde_json::json!({})),
                allow_actions: None,
            }
        };
        if let Err(err) = Self::persist(&self.config_path, &config) {
            // Keep listening with the old token on write failure; the
            // rotation did not happen and the caller gets the plain truth.
            let message = format!("failed to persist rotated token: {err}");
            self.set_error(message.clone());
            return serde_json::json!({ "ok": false, "error": message }).to_string();
        }
        // `bind_once` stops the old listener before attempting the new bind.
        // A failed rebind would otherwise leave a valid-looking token with
        // nothing listening on the port — the same trap `apply` already avoids.
        self.bind_once(&config);
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !inner.bound {
            let message = inner
                .last_error
                .clone()
                .unwrap_or_else(|| "gateway did not bind with the rotated token".to_string());
            return serde_json::json!({ "ok": false, "error": message }).to_string();
        }
        serde_json::json!({ "authToken": config.auth_token }).to_string()
    }

    /// Clone of the process-wide gateway bus handle. Use
    /// [`Self::publisher`] for publishing; this is for diagnostics and for
    /// injecting the same bus into a bind.
    pub fn event_bus(&self) -> anima_channel::EventBus {
        self.publisher.bus().clone()
    }

    /// Clone of the publisher sharing this gateway's bus and dedupe state.
    pub fn publisher(&self) -> EventPublisher {
        self.publisher.clone()
    }

    /// Clone of the spawn-once ACP registry handle (used by sibling test
    /// modules that build handler maps directly; production binds pass
    /// `&self.acp_registry`).
    #[cfg(test)]
    pub(crate) fn acp_registry(&self) -> Arc<anima_acp::AcpClientRegistry> {
        Arc::clone(&self.acp_registry)
    }

    fn port(&self) -> u16 {
        self.port_override
            .or_else(|| {
                std::env::var("SERVER_CHANNEL_PORT")
                    .ok()
                    .and_then(|v| v.parse().ok())
            })
            .unwrap_or(anima_channel::DEFAULT_PORT)
    }

    fn set_error(&self, message: String) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.last_error = Some(message);
        inner.bound = false;
        inner.last_attempt = Instant::now();
    }

    /// Persist config atomically (tmp file + rename in the same directory).
    /// Written `0600`: the file carries the auth token.
    fn persist(path: &Path, config: &ChannelConfig) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        // D-Bus config rewrites must preserve the live action opt-ins:
        // `apply`/`regenerate_token` pass `allow_actions: None`, so carry the
        // current file's values forward (fail-closed if the file is gone).
        // `allowRemoteActions` is outside ChannelConfig (it is a gateway-side
        // trust flag), so it is carried here too; otherwise a token rotation
        // would silently revoke remote actions.
        let mut value = serde_json::to_value(config)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if config.allow_actions.is_none() {
            let previous = fs::read_to_string(path)
                .ok()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
            if let Some(previous) = previous {
                for key in ["allowActions", "allowRemoteActions"] {
                    if let Some(flag) = previous.get(key).cloned() {
                        value[key] = flag;
                    }
                }
            }
        }
        let json = serde_json::to_string_pretty(&value)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        #[cfg(unix)]
        {
            use std::io::Write as _;
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            // mode(0o600) only applies at creation; a pre-existing 0644
            // tmp would survive otherwise, and rename() would then hand
            // the daemon a 0644 config.
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            file.write_all(json.as_bytes())?;
        }
        #[cfg(not(unix))]
        {
            fs::write(&tmp, json)?;
        }
        fs::rename(&tmp, path)
    }

    /// Stop the current listener (if any) and bind a fresh one with `config`.
    pub(crate) fn renderer_handlers(
        core: &CoreService,
        publisher: &EventPublisher,
        acp_registry: &Arc<anima_acp::AcpClientRegistry>,
        config_path: &Path,
        hostname: &str,
    ) -> anima_channel::RendererHandlers {
        // Wave61 F2 wiring: permission requests enqueued by `Prompt`-policy
        // agents land on the registry fan-out receiver; drain it (one-time
        // take — the registry creates the receiver eagerly in `new()`, so
        // the first take is always `Some` even before any spawn and events
        // queue until the first bind) into gateway events so a client can
        // answer via `acp.answer_permission` with the delivered opaque id.
        // The publisher captures this bind's clone; rebinds share the same
        // bus, and the take-once receiver means later binds spawn no extra
        // thread.
        if let Some(events) = acp_registry.take_permission_events() {
            let publisher = publisher.clone();
            let _ = std::thread::Builder::new()
                .name("airi-acp-permission-events".into())
                .spawn(move || {
                    for request in events {
                        publisher.acp_permission(request);
                    }
                });
        }
        // Single coercion point from a concrete `move` closure to the boxed RPC
        // handler type. Captures and handler behavior are defined entirely by
        // the closure; this only removes the repeated `as Box<dyn Fn…>` casts.
        fn handler<F>(f: F) -> RpcHandler
        where
            F: Fn(&str, &serde_json::Value) -> Result<serde_json::Value, String>
                + Send
                + Sync
                + 'static,
        {
            Box::new(f)
        }

        // Wrap a mutating/executing handler in a strict, live `allowActions`
        // check (plus `allowRemoteActions` on a non-loopback bind). The verb
        // stays registered so clients get a typed `rpc_actions_disabled` reply
        // instead of `rpc_unknown_method`. `hostname` is the effective bind
        // hostname captured at bind time.
        fn gated<F>(config_path: &Path, hostname: &str, f: F) -> RpcHandler
        where
            F: Fn(&str, &serde_json::Value) -> Result<serde_json::Value, String>
                + Send
                + Sync
                + 'static,
        {
            let config_path = config_path.to_path_buf();
            let hostname = hostname.to_string();
            handler(move |method, value| {
                require_actions(&config_path, &hostname)?;
                f(method, value)
            })
        }

        fn decode_request<T>(value: &serde_json::Value) -> Result<T, String>
        where
            T: for<'de> serde::Deserialize<'de>,
        {
            T::deserialize(value).map_err(|_| "invalid request".to_string())
        }

        // Shared decode + dispatch for `providers.models`. Every path
        // (saved row and unsaved-config probe alike) may issue an outbound
        // discovery call, so the verb is gated unconditionally (H1).
        fn providers_models_dispatch(
            core: &crate::core::CoreService,
            value: &serde_json::Value,
        ) -> Result<serde_json::Value, String> {
            let req: anima_channel::wire::ProvidersModelsRequest =
                serde_json::from_value(value.clone()).map_err(|_| "invalid request".to_string())?;
            let reply = core.providers_models(&req)?;
            serde_json::to_value(reply).map_err(|e| e.to_string())
        }

        // NOTICE: mutating and process-spawning verbs are gated on the strict
        // `allowActions: true` opt-in in `config.json` (fail-closed per call),
        // plus `allowRemoteActions: true` when bound beyond loopback.
        // This covers thin-client user-data writes and the MCP/ACP execution
        // surfaces. Read-only verbs stay ungated; gateway control verbs stay
        // on D-Bus only.
        let mut m = std::collections::HashMap::new();
        {
            let core = core.clone();
            let publisher = publisher.clone();
            m.insert(
                "core.status".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    if !core.available() {
                        let reason = core
                            .snapshot()
                            .map(|s| s.reason.unwrap_or_else(|| "unavailable".to_string()))
                            .unwrap_or_else(|e| e);
                        return Err(format!("core unavailable: {reason}"));
                    }
                    let reply = core.status_reply()?;
                    publisher.status_changed(
                        reply.core_available,
                        reply.store_available,
                        reply.store_health.clone(),
                        None,
                    );
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.list".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    let reply = core.providers_list()?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.save".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let id = core.providers_save(value).map_err(|e| e.to_string())?;
                        // Secret-free: the apiKey is written through ProviderRepo
                        // but never echoed back on the wire.
                        Ok(serde_json::json!({ "ok": true, "id": id }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.delete".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let id = value
                            .get("id")
                            .or_else(|| value.get("providerId"))
                            .or_else(|| value.get("provider_id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if id.is_empty() {
                            return Err("missing id".to_string());
                        }
                        // Present-but-empty scopes to the primary row
                        // (stored as instance_id ''); absent keeps the
                        // whole-family delete for back-compat.
                        let instance_id = value
                            .get("instanceId")
                            .or_else(|| value.get("instance_id"))
                            .and_then(|v| v.as_str())
                            .map(str::trim);
                        let deleted = core
                            .providers_delete(id, instance_id)
                            .map_err(|e| e.to_string())?;
                        Ok(serde_json::json!({ "ok": true, "deleted": deleted }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.get_instance".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let provider_id = value
                        .get("providerId")
                        .or_else(|| value.get("provider_id"))
                        .or_else(|| value.get("id"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let instance_id = value
                        .get("instanceId")
                        .or_else(|| value.get("instance_id"))
                        .and_then(|v| v.as_str());
                    let reply = core.providers_get_instance(provider_id, instance_id)?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.validate".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let reply = core.providers_validate(value)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.voices".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let provider_id = value
                        .get("providerId")
                        .or_else(|| value.get("provider_id"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let reply = core.providers_voices(provider_id)?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.capabilities".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let provider_id = value
                        .get("providerId")
                        .or_else(|| value.get("provider_id"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let reply = core.providers_capabilities(provider_id)?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.load_model".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let provider_id = value
                            .get("providerId")
                            .or_else(|| value.get("provider_id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let reply = core.providers_load_model(provider_id)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.dispose_instance".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let provider_id = value
                            .get("providerId")
                            .or_else(|| value.get("provider_id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let reply = core.providers_dispose_instance(provider_id)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.voice_designs.list".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let provider_id = value
                        .get("providerId")
                        .or_else(|| value.get("provider_id"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let designs = core.voice_designs_list(provider_id)?;
                    Ok(serde_json::json!({ "designs": designs }))
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.voice_designs.save".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let provider_id = value
                            .get("providerId")
                            .or_else(|| value.get("provider_id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let design = value
                            .get("design")
                            .cloned()
                            .ok_or_else(|| {
                                "providers.voice_designs.save: missing design; send {providerId, design:{id,name,designPrompt}} and retry".to_string()
                            })?;
                        let saved = core.voice_designs_save(provider_id, design)?;
                        Ok(serde_json::json!({ "ok": true, "design": saved }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.voice_designs.delete".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let provider_id = value
                            .get("providerId")
                            .or_else(|| value.get("provider_id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let id = value.get("id").and_then(|v| v.as_str()).unwrap_or("");
                        let deleted = core.voice_designs_delete(provider_id, id)?;
                        Ok(serde_json::json!({ "ok": true, "deleted": deleted }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.catalog".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    let reply = core.providers_catalog()?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "providers.registry".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    let reply = core.providers_registry()?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            // H4: secret-bearing sections are gated on `allowActions` even
            // though the reply is the masked/token-free projection (the
            // data layer owns the projection table; this gate only adds the
            // opt-in). Public sections stay ungated reads.
            let gate_path = config_path.to_path_buf();
            let gate_host = hostname.to_string();
            m.insert(
                "settings.get".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let section = value
                        .get("section")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| "missing section".to_string())?;
                    if crate::core::settings_section_requires_actions(section) {
                        require_actions(&gate_path, &gate_host)?;
                    }
                    // MCP config holds env/headers/token secrets. settings.get
                    // is deliberately ungated, so route that section through
                    // the masked projection instead of echoing raw secrets.
                    if section == "mcp" {
                        let masked = core.mcp_config_get()?;
                        return Ok(serde_json::json!({
                            "section": section,
                            "settings": serde_json::to_string(&masked)
                                .map_err(|e| e.to_string())?,
                        }));
                    }
                    // Discord's bot token is a credential the redactor cannot
                    // match (`MT...`), and this read is ungated. Route it through
                    // the token-free projection instead of the generic loader.
                    if section == "discord" {
                        let projected = core.discord_settings_get()?;
                        return Ok(serde_json::json!({
                            "section": section,
                            "settings": serde_json::to_string(&projected)
                                .map_err(|e| e.to_string())?,
                        }));
                    }
                    // Twitter credentials are write-only; same token-free
                    // projection through the dedicated (data-layer) read.
                    if section == "twitter" {
                        let projected = core.twitter_settings_get()?;
                        return Ok(serde_json::json!({
                            "section": section,
                            "settings": serde_json::to_string(&projected)
                                .map_err(|e| e.to_string())?,
                        }));
                    }
                    let mut reply = core.settings_get(section)?;
                    if let Ok(settings) = serde_json::from_str::<serde_json::Value>(&reply.settings)
                    {
                        let normalized = normalize_settings_shape(section, settings);
                        if let Ok(encoded) = serde_json::to_string(&normalized) {
                            reply.settings = encoded;
                        }
                    }
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "settings.set".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let section = value
                            .get("section")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| "missing section".to_string())?;
                        let settings = value
                            .get("settings")
                            .cloned()
                            .ok_or_else(|| "missing settings".to_string())?;
                        // Thin clients send partial sections. Opaque object fields
                        // must arrive as `{}` (the Vue default), not as `null`,
                        // which serde would persist for an omitted JSON `Value`.
                        let settings = normalize_settings_shape(section, settings);
                        let reply = core.settings_set(section, settings)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            // wave60 (i18n retire): the `anima-i18n` crate is retired —
            // its locale data was deleted, so `tr_locale` echoed keys.
            // The verb stays REGISTERED (not unknown-verb) so clients get
            // one clean, explicit error. Workspace membership + daemon dep
            // removal are sequenced on the coordinator's git-rm of the
            // three crate files; this handler no longer references the
            // crate, so the build stays green either way.
            m.insert(
                "i18n.translate".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    Err("i18n.translate: not implemented (anima-i18n retired; \
                         locale resolution is not available in the daemon)"
                        .to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "display-model.resolve".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let id = value
                        .get("id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| "missing id".to_string())?;
                    let reply = core.resolve_display_model(id)?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "display-model.list".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    let reply = core.list_display_models()?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "gaming.ping".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::GamingPingRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let reply = core.gaming_ping(&req)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            // Control-strip action dispatch: apply one catalog action's
            // daemon-owned effect. `stage` flips `settings/stage-window.visible`
            // and `caption` flips `settings/control-strip.captionOpen`; an
            // explicit `visible` sets the field, otherwise the persisted value
            // toggles. Any other action id is a typed error, never a silent
            // ok. The reply carries the persisted visibility so the client
            // applies the daemon-confirmed state locally.
            let core = core.clone();
            m.insert(
                "control_strip.dispatch".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::ControlStripDispatchRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let (section, field): (&str, &str) = match req.action.as_str() {
                            "stage" => ("stage-window", "visible"),
                            "caption" => ("control-strip", "captionOpen"),
                            other => {
                                return Err(format!(
                                    "control_strip.dispatch: unknown action: {other}"
                                ));
                            }
                        };
                        // Read the persisted section through the canonical
                        // settings path, then PATCH only the one field so
                        // sibling keys survive (`settings_set` merges).
                        // Errors scrubbed per the verb-landing precedent.
                        let current = core
                            .settings_get(section)
                            .map_err(|e| crate::core::sanitize_provider_error(&e))?;
                        let stored: serde_json::Value = serde_json::from_str(&current.settings)
                            .map_err(|e| crate::core::sanitize_provider_error(&e.to_string()))?;
                        let persisted = stored
                            .get(field)
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false);
                        let visible = req.visible.unwrap_or(!persisted);
                        core.settings_set(section, serde_json::json!({ field: visible }))
                            .map_err(|e| crate::core::sanitize_provider_error(&e))?;
                        serde_json::to_value(anima_channel::wire::ControlStripDispatchReply {
                            action: req.action,
                            visible,
                        })
                        .map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "stickers.list".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    let reply = core.stickers_list()?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "stickers.put".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::StickerPutRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let reply = core.stickers_put(&req)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "stickers.get".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let req: anima_channel::wire::StickerRequest =
                        serde_json::from_value(value.clone())
                            .map_err(|_| "invalid request".to_string())?;
                    let reply = core.stickers_get(&req.id)?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "stickers.delete".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::StickerRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let reply = core.stickers_delete(&req.id)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "vault.status".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    let reply = core.vault_status()?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            // Read-only and ungated: the policy is public constant data, so
            // backup/sync paths can drop their hand-maintained key lists
            // without an `allowActions` opt-in. Covers config-key shapes and
            // storage-key shapes. Never reports stored keys or values — only
            // matching patterns and synthetic example checks.
            m.insert(
                "vault.secret_key_policy".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    use anima_core::providers::{
                        is_secret_argv_flag, is_secret_key, SECRET_ARGV_FLAG_SUBSTRINGS,
                        SECRET_CONFIG_KEY_SUBSTRINGS, SECRET_CONFIG_KEY_SUFFIXES,
                        SECRET_STORAGE_KEY_PREFIXES, SECRET_STORAGE_KEY_SUBSTRINGS,
                    };
                    // Synthetic shapes only: the reply never enumerates stored
                    // keys, values or config blobs.
                    let examples = [
                        "apiKey",
                        "api_key",
                        "X-New-Token",
                        "customBearer",
                        "settings/<provider>/oauth-token",
                        "settings/<provider>/<id>-key-id",
                        "settings/<provider>/account-id",
                        "local:peers/device-keypair",
                        "local:providers",
                        "settings/mcp/config",
                        "settings/credentials/<provider>",
                        "cf_<flow>_verifier",
                        "settings/free-hub/<provider>/key",
                        "settings/<provider>/tls-config",
                        "endpoint",
                        "model",
                        "settings/providers/added",
                        "local:peers/roster",
                    ]
                    .iter()
                    .map(|key| {
                        serde_json::json!({
                            "key": key,
                            "is_secret": is_secret_key(key),
                        })
                    })
                    .collect::<Vec<_>>();
                    let argv_examples = [
                        "--token",
                        "--api-key",
                        "--auth",
                        "--authorization",
                        "--bearer",
                        "--port",
                        "--verbose",
                    ]
                    .iter()
                    .map(|flag| {
                        serde_json::json!({
                            "flag": flag,
                            "is_secret": is_secret_argv_flag(flag),
                        })
                    })
                    .collect::<Vec<_>>();
                    Ok(serde_json::json!({
                        "substrings": SECRET_CONFIG_KEY_SUBSTRINGS,
                        "suffixes": SECRET_CONFIG_KEY_SUFFIXES,
                        "storage_substrings": SECRET_STORAGE_KEY_SUBSTRINGS,
                        "storage_prefixes": SECRET_STORAGE_KEY_PREFIXES,
                        "argv_secret_flags": {
                            "substrings": SECRET_ARGV_FLAG_SUBSTRINGS,
                            "examples": argv_examples,
                            "rule": "An argv flag is secret when is_secret_config_key(flag) matches or its normalized form contains an argv substring. The flag value is scrubbed value-aware at export (mask_argv); settings/mcp/server-args stays a syncable key. A value that is exactly ${VAR} passes through unmasked.",
                        },
                        "rule": "Normalize by keeping ASCII alphanumerics and lowercasing; a key is secret when its normalized form contains a config or storage substring or ends with a config suffix, or its lowercase form starts with a storage prefix. Patterns and example keys are synthetic shapes, never stored keys.",
                        "examples": examples,
                    }))
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "vault.archive.collect".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::VaultArchiveCollectRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let selection = vault_archive_selection(&req.domains)?;
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        let bytes = anima_core::vault::collect_archive(&db, &[], selection)
                            .map_err(|_| "archive collection failed".to_string())?;
                        let reply = anima_channel::wire::VaultArchiveReply {
                            archive: base64::Engine::encode(
                                &base64::engine::general_purpose::STANDARD,
                                &bytes,
                            ),
                            bytes: bytes.len() as u64,
                            domains: req.domains,
                        };
                        vault_archive_reply(
                            &serde_json::to_value(reply).map_err(|e| e.to_string())?,
                        )
                    },
                ),
            );
        }
        {
            m.insert(
                "vault.archive.inspect".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let req: anima_channel::wire::VaultArchiveRequest =
                        serde_json::from_value(value.clone())
                            .map_err(|_| "invalid request".to_string())?;
                    let bytes = vault_archive_bytes(&req.archive)?;
                    let report = anima_core::vault::inspect_archive(&bytes)
                        .map_err(|_| "invalid vault archive".to_string())?;
                    let reply = anima_channel::wire::VaultArchiveInspectReply {
                        format: report.format,
                        version: report.version,
                        created_at: report.created_at,
                        includes_secrets: report.includes_secrets,
                        domains: report.domains,
                        session_count: report.session_count,
                        message_count: report.message_count,
                        companion_names: report.companion_names,
                    };
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "vault.archive.apply".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::VaultArchiveRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let bytes = vault_archive_bytes(&req.archive)?;
                        let inspection = anima_core::vault::inspect_archive(&bytes)
                            .map_err(|_| "invalid vault archive".to_string())?;
                        if inspection.includes_secrets {
                            return Err("archive contains provider credentials".to_string());
                        }
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        let report = anima_core::vault::commit_archive(&db, &bytes)
                            .map_err(|_| "archive apply failed".to_string())?;
                        let reply = anima_channel::wire::VaultArchiveApplyReply {
                            sessions_inserted: report.sessions_inserted,
                            sessions_skipped: report.sessions_skipped,
                            messages_inserted: report.messages_inserted,
                            messages_skipped: report.messages_skipped,
                            summaries_inserted: report.summaries_inserted,
                            journal_entries_inserted: report.journal_entries_inserted,
                            applied: report.applied,
                            not_applied: report.not_applied,
                        };
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "sessions.media.scrub".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::SessionMediaScrubRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        let Some(media_dir) = profile_media_dir(&db) else {
                            return Err("core unavailable".to_string());
                        };
                        let report = anima_core::vault::scrub_session_media(
                            &db,
                            &media_dir,
                            &[],
                            req.create_backup,
                        )
                        .map_err(|_| "media scrub failed".to_string())?;
                        let reply = anima_channel::wire::SessionMediaScrubReply {
                            images_found: report.images_found,
                            bytes_extracted: report.bytes_extracted,
                            sessions_scanned: report.sessions_scanned,
                            backup_path: report.backup_path,
                        };
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            let publisher = publisher.clone();
            m.insert(
                "chat.send".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        // Fail closed on daemon-owned prompt keys before any
                        // provider call or user-turn write. Other unknown keys
                        // stay ignored (clients send selection hints here).
                        for forbidden in ["system", "a2ui"] {
                            if value.get(forbidden).is_some() {
                                return Err(format!("chat.send: `{forbidden}` is daemon-owned"));
                            }
                        }
                        let wire_req: anima_channel::wire::ChatSendRequest =
                            serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
                        let req: anima_types::ChatSendRequest =
                            wire_req.try_into().map_err(str::to_string)?;
                        if req.content.trim().is_empty()
                            && !req.trigger_only
                            && req.attachments.is_empty()
                        {
                            return Err("empty content".to_string());
                        }
                        let session_id = if req.session_id.is_empty() {
                            anima_channel::uuid::uuid_v4()
                        } else {
                            req.session_id.clone()
                        };
                        let content = req.content.clone();
                        let gen_ui = req.gen_ui;
                        // Per-request opt-in for the bounded tool-call loop;
                        // absent/false keeps the default text-only turn.
                        let tools_enabled = req.tools_enabled;
                        let trigger_only = req.trigger_only;
                        // Client-supplied persona sections are joined here, at
                        // the daemon boundary. A2UI and grounding remain
                        // daemon-owned; `ChatService` places them after this.
                        let persona = req
                            .persona
                            .as_ref()
                            .map(anima_types::PersonaPrompt::join)
                            .unwrap_or_default();
                        let profile =
                            core.saved_settings::<anima_core::settings::UserProfileSettings>()?;
                        let persona = anima_core::prompt::PromptBuilder::new(persona)
                            .user_profile(profile.as_ref())
                            .build();
                        let scene_hint = req.scene_hint.clone();
                        let attachments = req.attachments;
                        let svc = core.chat_service();
                        let Some(svc) = svc else {
                            return Err("core unavailable".to_string());
                        };
                        // Create the session row (no user-turn insert) so
                        // `send_message(Some(&sid), …)` honours that exact id.
                        // Previously the user turn was inserted here with a
                        // *different* session id while the generator ran with
                        // `None`, splitting the ack from the stream and making
                        // `chat.cancel` flag a session with no generation.
                        // `send_message` writes the single user turn itself.
                        core.ensure_chat_session(&session_id)?;
                        // One flag per turn, registered before the background
                        // turn starts. A cancel arriving right after the ack
                        // flags the exact Arc the generation will poll.
                        let cancel_flag =
                            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        svc.register_cancel(&session_id, &cancel_flag);
                        let pub_clone = publisher.clone();
                        let err_pub = publisher.clone();
                        let sid = session_id.clone();
                        let content_clone = content.clone();
                        let assistant_message_id = anima_channel::uuid::uuid_v4();
                        let assistant_message_id_for_reply = assistant_message_id.clone();
                        let rows = core.provider_rows().unwrap_or_default();
                        // The daemon owns selection: load the same section the
                        // settings.get/set verbs expose, never trust a client
                        // field on chat.send. An empty selection preserves the
                        // env / first-enabled behavior.
                        let selection = core.chat_provider_selection().unwrap_or_default();
                        let core_for_send = core.clone();
                        // Bounded concurrency: queued turns are async tasks,
                        // so a burst costs no extra OS threads and the RPC
                        // handler is never blocked waiting for a slot. The
                        // ack still returns before the stream completes.
                        chat_runtime().spawn(async move {
                            let _permit = CHAT_TURNS
                                .acquire()
                                .await
                                .expect("chat semaphore never closed");
                            {
                                let resolution = anima_core::providers::resolve_provider_selection(
                                    |k| std::env::var(k).ok(),
                                    &rows,
                                    &selection.active_provider,
                                    &selection.active_model,
                                )
                                .map(|mut resolution| {
                                    if selection.active_provider.trim().is_empty()
                                        && !selection.active_model.trim().is_empty()
                                    {
                                        resolution.model =
                                            selection.active_model.trim().to_string();
                                    }
                                    resolution
                                });
                                let Some(resolution) = resolution else {
                                    // No provider configured: do not silently drop
                                    // the user's turn. Persist it so a reload can
                                    // show it, then end the stream honestly.
                                    // The terminal marker carries the real
                                    // assistant message id from the ack: an empty
                                    // id makes clients key the bubble on a
                                    // stream-active flag instead of the turn.
                                    // The ack already validated the attachments;
                                    // persist them with the turn instead of
                                    // writing metadata `{}` and losing them.
                                    // Persist through the gateway's CoreService so
                                    // MessageAppended reaches the SHARED core bus,
                                    // not a throwaway AppCore's private bus.
                                    if !trigger_only
                                        && !cancel_flag.load(std::sync::atomic::Ordering::SeqCst)
                                    {
                                        if core_for_send.db().is_some() {
                                            let _ = core_for_send.chat_send_with_attachments(
                                                &sid,
                                                &content_clone,
                                                &attachments,
                                            );
                                        } else {
                                            let _ = core_for_send.chat_send(&sid, &content_clone);
                                        }
                                    }
                                    svc.unregister_cancel(&sid, &cancel_flag);
                                    pub_clone.token_delta(
                                        sid.clone(),
                                        assistant_message_id.clone(),
                                        String::new(),
                                        0,
                                        true,
                                        Some("error".into()),
                                        None,
                                    );
                                    return;
                                };
                                let mut rx = svc.subscribe();
                                let pump_sid = sid.clone();
                                let pump_message_id = assistant_message_id.clone();
                                let pump_cancel = cancel_flag.clone();
                                let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
                                let (done_tx, mut done_rx) = tokio::sync::oneshot::channel::<()>();
                                let pump = tokio::spawn(async move {
                                    // Real zero-based token index per assistant
                                    // message (wire: `token.delta.index`). A `0`
                                    // on every delta makes clients de-duplicate or
                                    // overwrite earlier tokens of the same turn.
                                    let mut indices: std::collections::HashMap<String, u64> =
                                        std::collections::HashMap::new();
                                    let mut draining = false;
                                    while let Some(ev) = if draining {
                                        // Same handler path as live events;
                                        // try_recv ends the drain when empty.
                                        rx.try_recv().ok()
                                    } else {
                                        tokio::select! {
                                            ev = recv_chat_event(&mut rx) => ev,
                                            _ = &mut stop_rx => None,
                                            _ = &mut done_rx => {
                                                draining = true;
                                                rx.try_recv().ok()
                                            }
                                        }
                                    } {
                                        if pump_cancel.load(std::sync::atomic::Ordering::SeqCst) {
                                            break;
                                        }
                                        // The bus is shared by every in-flight turn;
                                        // never relay another session's tokens.
                                        if chat_event_session(&ev) != pump_sid.as_str() {
                                            continue;
                                        }
                                        match ev {
                                            anima_core::chat::ChatEvent::Delta {
                                                session,
                                                message,
                                                delta,
                                            } => {
                                                let slot =
                                                    indices.entry(message.clone()).or_insert(0);
                                                let index = *slot;
                                                *slot += 1;
                                                pub_clone.token_delta(
                                                    session, message, delta, index, false, None,
                                                    None,
                                                );
                                            }
                                            anima_core::chat::ChatEvent::MessageDone {
                                                session,
                                                message,
                                            } => {
                                                // The terminal marker follows the
                                                // last token; carry its next index.
                                                let index = indices.remove(&message).unwrap_or(0);
                                                pub_clone.token_delta(
                                                    session,
                                                    message.clone(),
                                                    String::new(),
                                                    index,
                                                    true,
                                                    Some("complete".into()),
                                                    None,
                                                );
                                                // This turn's own terminal event ends the pump;
                                                // other sessions share the bus and are ignored.
                                                if message == pump_message_id {
                                                    break;
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                });
                                // Daemon-resolved hosted web search: no wire
                                // field — match the daemon-owned
                                // `model-favorites` record for this resolved
                                // pair (core still gates on OpenRouter +
                                // card ACL, fail-soft).
                                let server_web_search = svc
                                    .server_web_search_enabled(&resolution.id, &resolution.model);
                                let result = svc
                                    .send_message_with_attachments(
                                        Some(&sid),
                                        &resolution.id,
                                        resolution.config,
                                        &resolution.model,
                                        &content_clone,
                                        &persona,
                                        Some(&assistant_message_id),
                                        cancel_flag.clone(),
                                        gen_ui,
                                        tools_enabled,
                                        &attachments,
                                        trigger_only,
                                        scene_hint.as_deref(),
                                        server_web_search,
                                    )
                                    .await;
                                // Only removes `sid` if `Arc::ptr_eq` matches `cancel_flag`,
                                // cleaning up early-error turns without clobbering newer turns.
                                svc.unregister_cancel(&sid, &cancel_flag);
                                match result {
                                    Ok(outcome) => {
                                        // A persisted reply emits MessageDone
                                        // before returning; the done signal
                                        // lets the pump drain it even if the
                                        // bus lagged. A stopped turn with no
                                        // content emits none: stop the pump.
                                        if outcome.assistant_message_id.is_none() {
                                            let _ = stop_tx.send(());
                                        } else {
                                            let _ = done_tx.send(());
                                        }
                                        let _ = pump.await;
                                    }
                                    Err(_err) => {
                                        // No MessageDone for a failed turn: stop
                                        // the pump, then publish the single
                                        // terminal marker with the ack's id.
                                        let _ = stop_tx.send(());
                                        let _ = pump.await;
                                        err_pub.token_delta(
                                            sid.clone(),
                                            assistant_message_id.clone(),
                                            String::new(),
                                            0,
                                            true,
                                            Some("error".into()),
                                            None,
                                        );
                                    }
                                }
                                // Disconnect behavior: this handler returns the chat.send ack before the
                                // stream completes, and the turn runs on a bounded async task, not tied
                                // to the WebSocket connection lifetime. If a client disconnects
                                // mid-stream, deltas continue to be published on the event bus; with no
                                // subscriber they are dropped by the bus, and the persisted user turn
                                // remains honest. The supported way to stop an in-flight turn is
                                // chat.cancel, which sets cancel_flag so the pump breaks and ChatService
                                // stops the generation; late events do not resurrect a cancelled turn.
                                let _ = sid;
                            }
                        });
                        let reply = anima_types::ChatSendReply {
                            session_id: session_id.clone(),
                            message_id: assistant_message_id_for_reply,
                            accepted: true,
                        };
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            let publisher = publisher.clone();
            m.insert(
                "chat.cancel".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        // H2: typed decode only. `ChatCancelRequest` carries
                        // `#[serde(alias = "session_id")]`, so both the
                        // canonical `sessionId` and the legacy Flutter
                        // snake_case spelling decode here; a malformed
                        // payload is an error, never a silent empty cancel.
                        let req: anima_channel::wire::ChatCancelRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let session_id = req.session_id;
                        let cancelled = core.chat_cancel(&session_id);
                        if cancelled {
                            publisher.token_delta(
                                session_id.clone(),
                                String::new(),
                                String::new(),
                                0,
                                true,
                                Some("cancelled".into()),
                                None,
                            );
                        }
                        let reply = anima_channel::wire::ChatCancelReply { cancelled };
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "chat.history".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let session_id = value
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if session_id.is_empty() {
                        return Err("missing session_id".to_string());
                    }
                    let limit = rpc_limit(value, DEFAULT_LIST_LIMIT);
                    // The cursor is the composite `(createdAt, rowId)` of the
                    // oldest turn already shown, so ties can be partitioned.
                    // A legacy numeric cursor only carries a timestamp and
                    // stays exclusive at that timestamp: every row sharing it
                    // is dropped, exactly as before.
                    let before = match value.get("cursor") {
                        Some(v) if v.is_number() => v
                            .as_i64()
                            .or_else(|| v.as_u64().and_then(|n| i64::try_from(n).ok()))
                            .map(|created_at| (created_at, 0)),
                        Some(v) => {
                            let created_at = v
                                .get("createdAt")
                                .or_else(|| v.get("created_at"))
                                .and_then(|v| v.as_i64());
                            let rowid = v
                                .get("rowId")
                                .or_else(|| v.get("rowid"))
                                .and_then(|v| v.as_i64());
                            match (created_at, rowid) {
                                (Some(created_at), Some(rowid)) => Some((created_at, rowid)),
                                // Object without a rowId degrades to the legacy
                                // whole-timestamp cursor.
                                (Some(created_at), None) => Some((created_at, 0)),
                                _ => None,
                            }
                        }
                        None => None,
                    };
                    let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                    let repo = anima_store::MessageRepo::new(db);
                    // `list_page` only walks forward, so paging backwards means
                    // walking bounded pages from the start and keeping the
                    // newest rows strictly before the composite cursor.
                    let mut rows: Vec<(anima_store::StoredMessage, i64)> = Vec::new();
                    let mut page_cursor: Option<(i64, i64)> = None;
                    const MAX_HISTORY_PAGE_ITERATIONS: usize = 10;
                    let mut iterations = 0;
                    let mut hit_cap = false;
                    while iterations < MAX_HISTORY_PAGE_ITERATIONS {
                        iterations += 1;
                        let page = repo
                            .list_page(session_id, limit + 1, page_cursor)
                            .map_err(|e| e.to_string())?;
                        let short = page.len() < limit + 1;
                        let mut reached_cursor = false;
                        for (m, rowid) in page {
                            if before.is_some_and(|cutoff| (m.created_at, rowid) >= cutoff) {
                                reached_cursor = true;
                                break;
                            }
                            rows.push((m, rowid));
                        }
                        if reached_cursor || short {
                            break;
                        }
                        let Some(next) = rows.last().map(|(m, rowid)| (m.created_at, *rowid))
                        else {
                            break;
                        };
                        page_cursor = Some(next);
                        if iterations == MAX_HISTORY_PAGE_ITERATIONS {
                            hit_cap = true;
                        }
                    }
                    let truncated = hit_cap || rows.len() > limit;
                    // Keep the newest `limit` rows, then restore the oldest-first
                    // order the reply has always used.
                    rows.reverse();
                    rows.truncate(limit);
                    rows.reverse();
                    let next_cursor = rows.first().map(|(m, rowid)| {
                        serde_json::json!({ "createdAt": m.created_at, "rowId": rowid })
                    });
                    let messages: Vec<serde_json::Value> = rows
                        .into_iter()
                        .map(|(m, rowid)| {
                            serde_json::json!({
                                "id": m.id,
                                "sessionId": m.session_id,
                                "role": m.role,
                                "content": m.content,
                                "createdAt": m.created_at,
                                "rowId": rowid,
                                "metadata": history_metadata_without_attachment_data(&m.metadata),
                            })
                        })
                        .collect();
                    Ok(serde_json::json!({
                        "sessionId": session_id,
                        "messages": messages,
                        "limit": limit,
                        "truncated": truncated,
                        "cursor": next_cursor,
                    }))
                }),
            );
        }
        // --- new handlers ---
        {
            let core = core.clone();
            m.insert(
                "stmm.list".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let scope = stmm_scope(value)?;
                    let limit = rpc_limit(value, 50);
                    let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                    let repo = anima_store::SummaryRepo::new(db);
                    let summaries = repo
                        .list_recent_scoped(limit, &scope)
                        .map_err(|e| e.to_string())?;
                    Ok(serde_json::json!({ "summaries": summaries }))
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "stmm.upsert".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let blocks = value
                            .get("blocks")
                            .and_then(|v| v.as_array())
                            .ok_or_else(|| "missing blocks".to_string())?;
                        if blocks.is_empty() {
                            return Err("empty blocks".to_string());
                        }
                        if blocks.len() > STMM_UPSERT_MAX_BLOCKS {
                            return Err(format!(
                                "too many blocks: {} exceeds cap of {}",
                                blocks.len(),
                                STMM_UPSERT_MAX_BLOCKS
                            ));
                        }
                        // Validate every block before opening a write transaction:
                        // a late malformed block must not leave earlier rows committed.
                        let summaries = blocks
                            .iter()
                            .enumerate()
                            .map(|(index, block)| {
                                stmm_upsert_block(block)
                                    .map_err(|err| format!("invalid block {index}: {err}"))
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        with_summary_transaction(db, &summaries)
                            .map_err(|_| "summary write failed".to_string())?;
                        Ok(serde_json::json!({ "upserted": summaries.len() }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "stmm.rebuild".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let scope = stmm_scope(value)?;
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        let provider_hint = value
                            .get("provider_id")
                            .or_else(|| value.get("providerId"))
                            .and_then(|v| v.as_str());
                        let model_hint = value.get("model").and_then(|v| v.as_str());
                        let resolved = resolve_enabled_provider_for_rpc(
                            &core,
                            "stmm.rebuild",
                            provider_hint,
                            model_hint,
                        )?;
                        let sessions = anima_store::SessionRepo::new(db.clone())
                            .list()
                            .map_err(|e| crate::core::sanitize_provider_error(&e.to_string()))?;
                        let sessions: Vec<anima_store::StoredSession> = sessions
                            .into_iter()
                            .filter(|s| {
                                anima_core::memory::short_term::session_matches_scope(s, &scope)
                            })
                            .collect();
                        let messages_repo = anima_store::MessageRepo::new(db.clone());
                        // Bucket sessions by local day via the core helper.
                        let buckets =
                            anima_core::memory::bucket_sessions_by_day(&sessions, &|id| {
                                messages_repo.list(id).unwrap_or_default()
                            });

                        let svc = core
                            .stmm_service()
                            .ok_or_else(|| "core unavailable".to_string())?;
                        let summary_repo = anima_store::SummaryRepo::new(db.clone());

                        let mut created: u32 = 0;
                        let mut updated: u32 = 0;
                        let mut skipped: u32 = 0;

                        let Some(resolved) = resolved else {
                            skipped = buckets.len() as u32;
                            let pruned = svc.prune().unwrap_or(0) as u32;
                            return Ok(serde_json::json!({
                                "created": created,
                                "updated": updated,
                                "skipped": skipped,
                                "pruned": pruned,
                            }));
                        };
                        {
                            for (day, bucket) in &buckets {
                                let had_existing = summary_repo
                                    .list_by_day(day)
                                    .map(|v| v.iter().any(|row| scope.matches(row)))
                                    .unwrap_or(false);
                                let day_sessions: Vec<anima_store::StoredSession> =
                                    bucket.iter().map(|b| b.session.clone()).collect();
                                let result = chat_runtime().block_on(svc.summarize_day_scoped(
                                    day,
                                    &day_sessions,
                                    &resolved.provider_id,
                                    resolved.config.clone(),
                                    &resolved.model,
                                    &scope,
                                ));
                                match result {
                                    Ok(_) => {
                                        if had_existing {
                                            updated += 1;
                                        } else {
                                            created += 1;
                                        }
                                    }
                                    Err(_) => skipped += 1,
                                }
                            }
                        }

                        let pruned = svc.prune().unwrap_or(0) as u32;
                        Ok(serde_json::json!({
                            "created": created,
                            "updated": updated,
                            "skipped": skipped,
                            "pruned": pruned,
                        }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "journal.append".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let content = value
                            .get("content")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if content.trim().is_empty() {
                            return Err("empty content".to_string());
                        }
                        let kind = value.get("kind").and_then(|v| v.as_str()).unwrap_or("note");
                        let parsed_scope = stmm_scope(value)?;
                        let scope = anima_store::JournalScope {
                            character_id: parsed_scope.character_id,
                            universe_id: parsed_scope.universe_id,
                        };
                        // Optional precomputed embedding. Accept both camelCase
                        // and snake_case keys; non-numeric entries are dropped
                        // rather than failing the whole append.
                        let embedding: Option<Vec<f32>> = value
                            .get("embedding")
                            .or_else(|| value.get("embeddingVector"))
                            .and_then(|v| v.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|x| {
                                        x.as_f64().map(|n| n as f32).filter(|n| n.is_finite())
                                    })
                                    .take(JOURNAL_EMBEDDING_MAX_DIM)
                                    .collect()
                            });
                        let svc = core
                            .journal_service()
                            .ok_or_else(|| "core unavailable".to_string())?;
                        let kind_enum = match kind {
                            "milestone" => anima_core::memory::JournalKind::Milestone,
                            "dream" => anima_core::memory::JournalKind::Dream,
                            "summary" => anima_core::memory::JournalKind::Summary,
                            _ => anima_core::memory::JournalKind::Note,
                        };
                        let id = match embedding.filter(|v| !v.is_empty()) {
                            Some(vector) => svc
                                .append_with_embedding_scoped(kind_enum, &content, vector, &scope),
                            None => svc.append_scoped(kind_enum, &content, &scope),
                        }
                        .map_err(|e| e.to_string())?;
                        // Best-effort: stage the new entry for journal
                        // intrusion when the active card opts in and the
                        // entry is unscoped or scoped to that card. Never
                        // fail the append on staging.
                        if let Some(chat) = core.chat_service() {
                            chat.maybe_stage_journal_intrusion(
                                scope.character_id.as_deref(),
                                &content,
                                crate::audit::now_ms() as i64,
                            );
                        }
                        Ok(serde_json::json!({
                            "id": id,
                            "character_id": scope.character_id,
                            "universe_id": scope.universe_id,
                        }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "event_log.append".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let svc = core
                            .event_log_service()
                            .ok_or_else(|| "core unavailable".to_string())?;
                        let category = value
                            .get("category")
                            .and_then(|v| v.as_str())
                            .unwrap_or("chat");
                        let cat: anima_core::EventCategory =
                            serde_json::from_value(serde_json::json!(category))
                                .unwrap_or(anima_core::EventCategory::Chat);
                        let event = anima_core::AiriSystemEvent {
                            id: value
                                .get("id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            timestamp: value.get("timestamp").and_then(|v| v.as_i64()).unwrap_or(0),
                            iso_time: value
                                .get("isoTime")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            category: cat,
                            event_type: value
                                .get("type")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            source: value
                                .get("source")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            text_summary: value
                                .get("textSummary")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            autonomous: value.get("autonomous").and_then(|v| v.as_bool()),
                            payload: value.get("payload").cloned(),
                            inspectable: value.get("inspectable").and_then(|v| v.as_bool()),
                        };
                        let out = svc.append(event);
                        serde_json::to_value(out).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "event_log.recent".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let svc = core
                        .event_log_service()
                        .ok_or_else(|| "core unavailable".to_string())?;
                    let limit = rpc_limit(value, 6);
                    let events = svc.recent(limit);
                    let text = svc.recent_text(limit);
                    Ok(serde_json::json!({ "events": events, "text": text }))
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "event_log.clear".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, _value: &serde_json::Value| {
                        let svc = core
                            .event_log_service()
                            .ok_or_else(|| "core unavailable".to_string())?;
                        svc.clear();
                        Ok(serde_json::json!({ "ok": true }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "journal.search".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let query = value
                        .get("query")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let limit = rpc_limit(value, 50);
                    let parsed_scope = stmm_scope(value)?;
                    let scope_char: Option<String> = parsed_scope.character_id;
                    let scope_univ: Option<String> = parsed_scope.universe_id;
                    // Optional query embedding for semantic (cosine) ranking.
                    // Accept camelCase and snake_case keys.
                    let query_embedding: Option<Vec<f32>> = value
                        .get("queryEmbedding")
                        .or_else(|| value.get("query_embedding"))
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| x.as_f64().map(|n| n as f32))
                                .take(JOURNAL_EMBEDDING_MAX_DIM)
                                .collect()
                        });
                    let has_query_embedding = query_embedding
                        .as_ref()
                        .map(|v| !v.is_empty())
                        .unwrap_or(false);
                    let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                    let scan_cap = i64::try_from(JOURNAL_SEARCH_SCAN_CAP).unwrap_or(i64::MAX);
                    let (rows, truncated) = db
                        .with_connection(|conn| {
                            let total: i64 = conn.query_row(
                                "select count(*) from journal_entries where (?1 is null or character_id = ?1) and (?2 is null or universe_id = ?2)",
                                anima_store::params![scope_char, scope_univ],
                                |row| row.get(0),
                            )?;
                            let truncated =
                                total > i64::try_from(JOURNAL_SEARCH_SCAN_CAP).unwrap_or(i64::MAX);
                            // When a query embedding is supplied we also need
                            // the stored embedding column for cosine ranking;
                            // otherwise stay content-only (cheap + bounded).
                            let sql = if has_query_embedding {
                                "select id, kind, content, embedding, created_at, updated_at, character_id, universe_id \
                                 from journal_entries \
                                 where (?2 is null or character_id = ?2) \
                                   and (?3 is null or universe_id = ?3) \
                                 order by created_at desc, rowid desc \
                                 limit ?1"
                            } else {
                                "select id, kind, content, created_at, updated_at, character_id, universe_id \
                                 from journal_entries \
                                 where (?2 is null or character_id = ?2) \
                                   and (?3 is null or universe_id = ?3) \
                                 order by created_at desc, rowid desc \
                                 limit ?1"
                            };
                            let mut stmt = conn.prepare(sql)?;
                            let mut out = Vec::new();
                            let mut scanned_bytes = 0u64;
                            if has_query_embedding {
                                let rows = stmt.query_map(anima_store::params![scan_cap, scope_char, scope_univ], |row| {
                                    Ok((
                                        row.get::<_, String>(0)?,
                                        row.get::<_, String>(1)?,
                                        row.get::<_, String>(2)?,
                                        row.get::<_, Option<String>>(3)?,
                                        row.get::<_, i64>(4)?,
                                        row.get::<_, i64>(5)?,
                                        row.get::<_, Option<String>>(6)?,
                                        row.get::<_, Option<String>>(7)?,
                                    ))
                                })?;
                                for row in rows {
                                    let (id, kind, content, embedding_raw, created_at, updated_at, char_id, univ_id) =
                                        row?;
                                    scanned_bytes = scanned_bytes.saturating_add(
                                        u64::try_from(content.len()).unwrap_or(u64::MAX),
                                    );
                                    if scanned_bytes > JOURNAL_SEARCH_MAX_SCAN_BYTES {
                                        return Ok((out, true));
                                    }
                                    let score = embedding_raw
                                        .as_deref()
                                        .and_then(|raw| serde_json::from_str::<Vec<f32>>(raw).ok())
                                        .map(|v| {
                                            anima_core::memory::retrieval::cosine(
                                                query_embedding.as_deref().unwrap_or(&[]),
                                                &v,
                                            )
                                        })
                                        .unwrap_or(0.0);
                                    out.push((
                                        serde_json::json!({
                                            "id": id,
                                            "kind": kind,
                                            "content": content,
                                            "created_at": created_at,
                                            "updated_at": updated_at,
                                            "character_id": char_id,
                                            "universe_id": univ_id,
                                        }),
                                        score,
                                        created_at,
                                    ));
                                }
                            } else {
                                let rows = stmt.query_map(anima_store::params![scan_cap, scope_char, scope_univ], |row| {
                                    Ok((
                                        row.get::<_, String>(0)?,
                                        row.get::<_, String>(1)?,
                                        row.get::<_, String>(2)?,
                                        row.get::<_, i64>(3)?,
                                        row.get::<_, i64>(4)?,
                                        row.get::<_, Option<String>>(5)?,
                                        row.get::<_, Option<String>>(6)?,
                                    ))
                                })?;
                                for row in rows {
                                    let (id, kind, content, created_at, updated_at, char_id, univ_id) = row?;
                                    scanned_bytes = scanned_bytes.saturating_add(
                                        u64::try_from(content.len()).unwrap_or(u64::MAX),
                                    );
                                    if scanned_bytes > JOURNAL_SEARCH_MAX_SCAN_BYTES {
                                        return Ok((out, true));
                                    }
                                    out.push((
                                        serde_json::json!({
                                            "id": id,
                                            "kind": kind,
                                            "content": content,
                                            "created_at": created_at,
                                            "updated_at": updated_at,
                                            "character_id": char_id,
                                            "universe_id": univ_id,
                                        }),
                                        0.0f32,
                                        created_at,
                                    ));
                                }
                            }
                            // Sort: cosine score desc when query embedding present,
                            // otherwise preserve scan order (created_at desc).
                            if has_query_embedding {
                                out.sort_by(|a, b| {
                                    b.1.partial_cmp(&a.1)
                                        .unwrap_or(std::cmp::Ordering::Equal)
                                        .then_with(|| b.2.cmp(&a.2))
                                });
                            }
                            Ok((out, truncated))
                        })
                        .map_err(|e| e.to_string())?;
                    let q = query.to_lowercase();
                    let filtered: Vec<_> = rows
                        .into_iter()
                        .filter(|(v, _, _)| {
                            q.is_empty()
                                || v.get("content")
                                    .and_then(|c| c.as_str())
                                    .map(|c| c.to_lowercase().contains(&q))
                                    .unwrap_or(false)
                        })
                        .map(|(v, _, _)| v)
                        .take(limit)
                        .collect();
                    Ok(serde_json::json!({
                        "entries": filtered,
                        "truncated": truncated,
                    }))
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "stmm.delete".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let id = value
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim();
                        if id.is_empty() {
                            return Err("missing id".to_string());
                        }
                        if id.len() > STMM_UPSERT_MAX_ID_BYTES {
                            return Err(format!(
                                "id exceeds cap of {} bytes",
                                STMM_UPSERT_MAX_ID_BYTES
                            ));
                        }
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        let deleted = anima_store::SummaryRepo::new(db)
                            .delete(id)
                            .map_err(|_| "summary delete failed".to_string())?;
                        Ok(serde_json::json!({ "deleted": deleted }))
                    },
                ),
            );
        }
        // --- STMM today/yesterday rebuild (wave-2) ---
        {
            let core = core.clone();
            m.insert(
                "stmm.rebuild_today".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let scope = stmm_scope(value)?;
                        let provider_hint = value
                            .get("provider_id")
                            .or_else(|| value.get("providerId"))
                            .and_then(|v| v.as_str());
                        let model_hint = value.get("model").and_then(|v| v.as_str());
                        let (provider_id, resolved_config, model) =
                            match resolve_enabled_provider_for_rpc(
                                &core,
                                "stmm.rebuild_today",
                                provider_hint,
                                model_hint,
                            )? {
                                Some(r) => (r.provider_id, r.config, r.model),
                                None => (
                                    String::new(),
                                    anima_llm::ProviderConfig::default(),
                                    String::new(),
                                ),
                            };
                        let svc = core
                            .stmm_service()
                            .ok_or_else(|| "core unavailable".to_string())?;
                        let result = chat_runtime()
                            .block_on(svc.rebuild_today_scoped(
                                &provider_id,
                                resolved_config,
                                &model,
                                &scope,
                            ))
                            .map_err(|e| {
                                crate::core::sanitize_provider_error(&format!(
                                    "stmm.rebuild_today: {e:#}"
                                ))
                            })?;
                        Ok(serde_json::json!({
                            "created": result.created,
                            "updated": result.updated,
                            "skipped": result.skipped,
                            "pruned": result.pruned,
                        }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "stmm.ensure_yesterday".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let scope = stmm_scope(value)?;
                        let provider_hint = value
                            .get("provider_id")
                            .or_else(|| value.get("providerId"))
                            .and_then(|v| v.as_str());
                        let model_hint = value.get("model").and_then(|v| v.as_str());
                        let (provider_id, resolved_config, model) =
                            match resolve_enabled_provider_for_rpc(
                                &core,
                                "stmm.ensure_yesterday",
                                provider_hint,
                                model_hint,
                            )? {
                                Some(r) => (r.provider_id, r.config, r.model),
                                None => (
                                    String::new(),
                                    anima_llm::ProviderConfig::default(),
                                    String::new(),
                                ),
                            };
                        let svc = core
                            .stmm_service()
                            .ok_or_else(|| "core unavailable".to_string())?;
                        let created = chat_runtime().block_on(svc.ensure_yesterday_scoped(
                            &provider_id,
                            resolved_config,
                            &model,
                            &scope,
                        ));
                        Ok(serde_json::json!({ "created": created }))
                    },
                ),
            );
        }
        // --- Dating sim (wave-2) ---
        {
            let core = core.clone();
            m.insert(
                "dating_sim.get".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let character_id = value
                        .get("character_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                    let svc = anima_core::DatingSimService::new(db);
                    let state = svc.get_state(character_id).map_err(|e| e.to_string())?;
                    serde_json::to_value(anima_channel::wire::DatingSimStateReply {
                        state_json: state.unwrap_or_default(),
                    })
                    .map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "dating_sim.set".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let character_id = value
                            .get("character_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let state_json = value
                            .get("state_json")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if character_id.is_empty() {
                            return Err("missing character_id".to_string());
                        }
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        let svc = anima_core::DatingSimService::new(db);
                        svc.set_state(&character_id, &state_json)
                            .map_err(|e| e.to_string())?;
                        Ok(serde_json::json!({ "ok": true }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "dating_sim.evaluate".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let input = value
                        .get("input")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let intimacy = value
                        .get("intimacy")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    let tension = value.get("tension").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let settings = core
                        .saved_settings::<anima_core::settings::DatingSimSettings>()?
                        .unwrap_or_default();
                    let outcome = anima_core::dating_sim::evaluate_with_settings(
                        &input, intimacy, tension, &settings,
                    )
                    .map_err(|e| e.to_string())?;
                    Ok(serde_json::json!({
                        "intimacy": outcome.intimacy,
                        "tension": outcome.tension,
                        "mood": outcome.mood,
                    }))
                }),
            );
        }
        {
            // `dating_sim.generate_narrative`: daemon-owned prompt over a
            // daemon-resolved provider (chat-provider selection — no hints on
            // the wire, so resolution mirrors `llm.complete` minus the
            // request-hint branch). Client credentials rejected outright
            // (live_session precedent).
            let core = core.clone();
            m.insert(
                "dating_sim.generate_narrative".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        for key in ["apiKey", "api_key", "baseUrl", "base_url"] {
                            if value.get(key).is_some() {
                                return Err(
                                    "dating_sim.generate_narrative: client-supplied credentials are not accepted; the daemon-held provider configuration is used"
                                        .to_string(),
                                );
                            }
                        }
                        let req: anima_types::DatingSimGenerateNarrativeRequest =
                            serde_json::from_value(value.clone()).map_err(|_| {
                                "dating_sim.generate_narrative: invalid request".to_string()
                            })?;
                        if req.context.trim().is_empty() {
                            return Err(
                                "dating_sim.generate_narrative: missing context".to_string()
                            );
                        }
                        if req.context.len() > 8 * 1024 {
                            return Err(
                                "dating_sim.generate_narrative: context too large (max 8 KiB)"
                                    .to_string(),
                            );
                        }
                        let resolved = resolve_enabled_provider_for_rpc(
                            &core,
                            "dating_sim.generate_narrative",
                            None,
                            None,
                        )?
                        .ok_or_else(|| {
                            "dating_sim.generate_narrative: no provider configured".to_string()
                        })?;
                        let svc = core
                            .chat_service()
                            .ok_or_else(|| "core unavailable".to_string())?;
                        let result = chat_runtime()
                            .block_on(svc.generate_narrative(
                                &resolved.provider_id,
                                resolved.config,
                                &resolved.model,
                                req,
                            ))
                            .map_err(|e| {
                                crate::core::sanitize_provider_error(&format!(
                                    "dating_sim.generate_narrative: {e:#}"
                                ))
                            })?;
                        serde_json::to_value(result).map_err(|e| {
                            crate::core::sanitize_provider_error(&e.to_string())
                        })
                    },
                ),
            );
        }
        // --- Echo chips (wave-2) ---
        {
            let core = core.clone();
            m.insert(
                "echo.upsert".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let id = value
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let character_id = value
                            .get("character_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let chip_json = value
                            .get("chip_json")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if id.is_empty() {
                            return Err("missing id".to_string());
                        }
                        if character_id.is_empty() {
                            return Err("missing character_id".to_string());
                        }
                        // B-H3 (wave60): route through the store repo so
                        // `universe_id`/`created_at` survive the round trip.
                        // The anima-core `EchoChip` facade still hardcodes
                        // `universe_id: None, created_at: 0` (core lane owns
                        // that type change); using `StoredEchoChip` here
                        // keeps the daemon correct under either core shape.
                        let universe_id = value
                            .get("universe_id")
                            .or_else(|| value.get("universeId"))
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let created_at = value
                            .get("created_at")
                            .or_else(|| value.get("createdAt"))
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        anima_store::EchoChipRepo::new(db)
                            .insert_chip(&anima_store::StoredEchoChip {
                                id,
                                character_id,
                                universe_id,
                                chip_json,
                                created_at,
                            })
                            .map_err(|e| e.to_string())?;
                        Ok(serde_json::json!({ "ok": true }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "echo.list".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let character_id = value
                        .get("character_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let universe_id = value
                        .get("universe_id")
                        .or_else(|| value.get("universeId"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                    // B-H3: scoped store read preserves universe/created_at
                    // fields the core facade type currently drops.
                    let chips = anima_store::EchoChipRepo::new(db)
                        .list_by_character_scoped(character_id, universe_id.as_deref())
                        .map_err(|e| e.to_string())?;
                    let chips =
                        serde_json::to_value(chips).unwrap_or_else(|_| serde_json::json!([]));
                    Ok(serde_json::json!({ "chips": chips }))
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "echo.delete".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let id = value
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim();
                        if id.is_empty() {
                            return Err("missing id".to_string());
                        }
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        let ok = anima_store::EchoChipRepo::new(db)
                            .delete(id)
                            .map_err(|e| e.to_string())?;
                        Ok(serde_json::json!({ "ok": ok }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "journal.delete".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let id = value
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim();
                        if id.is_empty() {
                            return Err("missing id".to_string());
                        }
                        if id.len() > 256 {
                            return Err("id exceeds cap of 256 bytes".to_string());
                        }
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        let deleted = anima_store::JournalRepo::new(db)
                            .delete(id)
                            .map_err(|_| "journal delete failed".to_string())?;
                        Ok(serde_json::json!({ "deleted": deleted }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "retrieval.status".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    Ok(serde_json::json!({ "available": core.available() }))
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "retrieval.search".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let Some(db) = core.db() else {
                        return Ok(serde_json::json!({
                            "available": false,
                            "entries": [],
                            "results": [],
                        }));
                    };
                    let query = value
                        .get("query")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let limit = rpc_limit(value, 20);
                    let scope = stmm_scope(value)?;
                    let kind = value
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let embedder = retrieval_embedder_for_rpc(&core);
                    let retrieval =
                        anima_core::memory::retrieval::MemoryRetrieval::new(db, embedder);
                    let hits = chat_runtime()
                        .block_on(retrieval.search_scoped(&query, kind.as_deref(), limit, &scope))
                        .map_err(|e| {
                            crate::core::sanitize_provider_error(&format!(
                                "retrieval.search: {e:#}"
                            ))
                        })?;
                    let items: Vec<serde_json::Value> = hits
                        .into_iter()
                        .filter(|hit| hit.score > 0.0)
                        .map(|hit| {
                            serde_json::json!({
                                "source_id": hit.source_id,
                                "kind": hit.kind,
                                "content": hit.content,
                                "score": hit.score,
                            })
                        })
                        .collect();
                    Ok(serde_json::json!({
                        "available": true,
                        "entries": &items,
                        "results": items,
                    }))
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "cards.list".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let limit = rpc_limit(value, DEFAULT_LIST_LIMIT);
                    let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                    let cursor = list_cursor(value);
                    // Read one extra row from SQL: the page is `limit` rows and
                    // the remainder proves more rows exist. Keyset paging keeps
                    // its position when a card is created or updated mid-walk;
                    // a legacy numeric cursor still means an offset.
                    let mut rows: Vec<(anima_channel::wire::CardInfo, i64, i64)> = db
                        .with_connection(|conn| {
                            // The SQL always binds three parameters: offset
                            // cursors use sentinel values that make the extra
                            // predicates no-ops.
                            let where_sql = match cursor {
                                ListCursor::Keyset(..) => {
                                    "and (updated_at < ?2 or (updated_at = ?2 and rowid < ?3))"
                                }
                                ListCursor::Offset(_) => "and (?2 = ?2 and ?3 = ?3)",
                            };
                            let sql = format!(
                                "select id, name, updated_at, rowid from cards \
                                 where 1 = 1 {where_sql} \
                                 order by updated_at desc, rowid desc limit ?1"
                            );
                            let fetch_limit = match cursor {
                                ListCursor::Offset(offset) => {
                                    offset.saturating_add(limit).saturating_add(1)
                                }
                                ListCursor::Keyset(..) => limit + 1,
                            };
                            let limit_i64 = limit_i64(fetch_limit);
                            let (updated_at, rowid) = match cursor {
                                ListCursor::Keyset(updated_at, rowid) => (updated_at, rowid),
                                ListCursor::Offset(_) => (0, 0),
                            };
                            let mut stmt = conn.prepare(&sql)?;
                            let rows = stmt.query_map(
                                anima_store::params![limit_i64, updated_at, rowid],
                                |row| {
                                    Ok((
                                        anima_channel::wire::CardInfo {
                                            id: row.get(0)?,
                                            name: row.get(1)?,
                                        },
                                        row.get(2)?,
                                        row.get(3)?,
                                    ))
                                },
                            )?;
                            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
                        })
                        .map_err(|e| e.to_string())?;
                    let (rows, truncated) = match cursor {
                        ListCursor::Offset(offset) => {
                            let truncated =
                                rows.len() > offset + limit || rows.is_empty() && offset > 0;
                            let rows = rows.into_iter().skip(offset).take(limit).collect();
                            (rows, truncated)
                        }
                        ListCursor::Keyset(..) => {
                            let truncated = rows.len() > limit;
                            rows.truncate(limit);
                            (rows, truncated)
                        }
                    };
                    let reply = anima_channel::wire::CardListReply {
                        cards: rows.iter().map(|(card, _, _)| card.clone()).collect(),
                        truncated,
                        cursor: list_next_cursor(&rows),
                    };
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "cards.get".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let id = value
                        .get("id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| "missing id".to_string())?;
                    let card = core.card_get(id)?;
                    let reply = anima_channel::wire::CardGetReply { card };
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "cards.export".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let id = value
                        .get("id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| "missing id".to_string())?;
                    let json = core.card_export(id)?;
                    let card: serde_json::Value =
                        serde_json::from_str(&json).unwrap_or(serde_json::Value::Null);
                    Ok(serde_json::json!({ "card": card, "json": json, "pngBase64": null }))
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "cards.import".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::CardImportRequest = decode_request(value)?;
                        let reply = core.card_import(&req)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "cards.create".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::CardCreateRequest = decode_request(value)?;
                        let reply = core.card_create(&req)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "onboarding.commit_starter".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::OnboardingCommitStarterRequest =
                            decode_request(value)?;
                        let reply = core.onboarding_commit_starter(&req)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "cards.update".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::CardUpdateRequest = decode_request(value)?;
                        let reply = core.card_update(&req)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "cards.delete".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::CardDeleteRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let reply = core.card_delete(&req)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "cards.metadata".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let id = value
                        .get("id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| "missing id".to_string())?;
                    let reply = core.card_metadata(id)?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "cards.metadata.set".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        // Decode the wire DTO at the RPC boundary. The core setter
                        // consumes the typed DTO, so a flag of the wrong type is a
                        // boundary failure instead of a per-field `as_bool` that
                        // cannot tell a missing key from a misspelled one.
                        let req: anima_channel::wire::CardMetadataSetRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let reply = core.card_metadata_set(&req)?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "cards.outfits.set".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| core.card_outfits_set(value),
                ),
            );
        }
        {
            let core = core.clone();
            // H1: gated unconditionally. Both the unsaved-config probe and
            // the saved-row path resolve a daemon-held credential and issue
            // a live outbound model-discovery call (`core.providers_models`),
            // so the whole verb requires the `allowActions` opt-in like
            // `providers.validate`. There is no plain-read path.
            m.insert(
                "providers.models".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        providers_models_dispatch(&core, value)
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "sessions.list".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                    // `SessionRepo::list()` is unbounded; page it here so one
                    // RPC cannot materialize the whole sessions table.
                    let limit = rpc_limit(value, DEFAULT_LIST_LIMIT);
                    let cursor = list_cursor(value);
                    // Keyset paging holds its `(updated_at, rowid)` position
                    // even if a session is created or updated between pages.
                    // Legacy numeric cursors keep working as offsets.
                    let mut rows: Vec<(anima_store::StoredSession, i64, i64)> = db
                        .with_connection(|conn| {
                            // The SQL always binds three parameters: offset
                            // cursors use sentinel values that make the extra
                            // predicates no-ops.
                            let where_sql = match cursor {
                                ListCursor::Keyset(..) => {
                                    "and (updated_at < ?2 or (updated_at = ?2 and rowid < ?3))"
                                }
                                ListCursor::Offset(_) => "and (?2 = ?2 and ?3 = ?3)",
                            };
                            let sql = format!(
                                "select id, title, created_at, updated_at, metadata, rowid \
                                 from sessions where 1 = 1 {where_sql} \
                                 order by updated_at desc, rowid desc limit ?1"
                            );
                            let fetch_limit = match cursor {
                                ListCursor::Offset(offset) => {
                                    offset.saturating_add(limit).saturating_add(1)
                                }
                                ListCursor::Keyset(..) => limit + 1,
                            };
                            let limit_i64 = limit_i64(fetch_limit);
                            let (updated_at, rowid) = match cursor {
                                ListCursor::Keyset(updated_at, rowid) => (updated_at, rowid),
                                ListCursor::Offset(_) => (0, 0),
                            };
                            let mut stmt = conn.prepare(&sql)?;
                            let rows = stmt.query_map(
                                anima_store::params![limit_i64, updated_at, rowid],
                                |row| {
                                    Ok((
                                        anima_store::StoredSession {
                                            id: row.get(0)?,
                                            title: row.get(1)?,
                                            created_at: row.get(2)?,
                                            updated_at: row.get(3)?,
                                            metadata: serde_json::from_str::<serde_json::Value>(
                                                &row.get::<_, String>(4)?,
                                            )
                                            .unwrap_or_else(|_| serde_json::json!({})),
                                        },
                                        row.get::<_, i64>(3)?,
                                        row.get(5)?,
                                    ))
                                },
                            )?;
                            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
                        })
                        .map_err(|e| e.to_string())?;
                    let (rows, truncated) = match cursor {
                        ListCursor::Offset(offset) => {
                            let truncated =
                                rows.len() > offset + limit || rows.is_empty() && offset > 0;
                            let rows = rows.into_iter().skip(offset).take(limit).collect();
                            (rows, truncated)
                        }
                        ListCursor::Keyset(..) => {
                            let truncated = rows.len() > limit;
                            rows.truncate(limit);
                            (rows, truncated)
                        }
                    };
                    let mut reply = serde_json::json!({
                        "sessions": rows.iter().map(|(s, _, _)| s).collect::<Vec<_>>(),
                        "truncated": truncated,
                    });
                    if let Some(next) = list_next_cursor(&rows) {
                        reply["cursor"] = next;
                    }
                    Ok(reply)
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "sessions.export".to_string(),
                handler(move |_method: &str, value: &serde_json::Value| {
                    let session_id = value
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| "missing session_id".to_string())?;
                    // Never report success with a partial snapshot: an oversized
                    // session is an explicit error naming the bound.
                    let jsonl = core
                        .session_export_bounded_jsonl(session_id)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| {
                            format!(
                                "session export exceeds the {} byte limit",
                                anima_core::sessions::EXPORT_MAX_BYTES
                            )
                        })?;
                    session_export_reply(serde_json::json!({ "jsonl": jsonl }))
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "sessions.import".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let jsonl = value
                            .get("jsonl")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| "missing jsonl".to_string())?;
                        let reply = core
                            .session_import_jsonl(jsonl)
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(reply).map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "sessions.delete".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        // Decode the wire DTO at the RPC boundary so a missing
                        // or misspelled session id is a typed failure instead of
                        // an empty-string delete that always reports `false`.
                        let req: anima_channel::wire::SessionDeleteRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let deleted = core.session_delete(&req.session_id)?;
                        serde_json::to_value(anima_channel::wire::SessionDeleteReply { deleted })
                            .map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "sessions.fork".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        // Read the session ID and optional fork index from raw JSON,
                        // accepting both snake_case and camelCase keys.
                        let session_id = value
                            .get("session_id")
                            .or_else(|| value.get("sessionId"))
                            .and_then(serde_json::Value::as_str)
                            .ok_or_else(|| "missing session_id".to_string())?;
                        // The TS reference treats `atIndex` as optional and
                        // forks the whole history when it is absent.
                        let at_index = value
                            .get("at_index")
                            .or_else(|| value.get("atIndex"))
                            .map(|v| {
                                v.as_u64()
                                    .and_then(|n| usize::try_from(n).ok())
                                    .ok_or_else(|| "invalid at_index".to_string())
                            })
                            .transpose()?
                            .unwrap_or(usize::MAX);
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        let new_id = fork_session(&db, session_id, at_index)?;
                        Ok(serde_json::json!({ "session_id": new_id }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "sessions.activate".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        let sessions = anima_store::SessionRepo::new(db);
                        let requested = value
                            .get("session_id")
                            .or_else(|| value.get("sessionId"))
                            .and_then(serde_json::Value::as_str);
                        let active_id = match requested {
                            Some(id) => {
                                // Validate before any write: a bogus id must not
                                // clobber the stored choice.
                                if sessions.get(id).map_err(|e| e.to_string())?.is_none() {
                                    return Err(format!("unknown session: {id}"));
                                }
                                id.to_string()
                            }
                            // No id requested: keep a valid stored choice, or
                            // heal a missing/orphaned one to the busiest session.
                            None => resolve_active_session(&core)?,
                        };
                        persist_active_session_id(&core, &active_id)?;
                        Ok(serde_json::json!({ "ok": true, "session_id": active_id }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "sessions.universe.set".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        // Read both IDs from raw JSON, accepting snake_case and
                        // camelCase keys for each.
                        let session_id = value
                            .get("session_id")
                            .or_else(|| value.get("sessionId"))
                            .and_then(serde_json::Value::as_str)
                            .ok_or_else(|| "missing session_id".to_string())?;
                        let universe_id = value
                            .get("universe_id")
                            .or_else(|| value.get("universeId"))
                            .and_then(serde_json::Value::as_str)
                            .ok_or_else(|| "missing universe_id".to_string())?
                            .trim();
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        set_session_universe(&db, session_id, universe_id)?;
                        Ok(serde_json::json!({
                            "ok": true,
                            "session_id": session_id,
                            "universe_id": universe_id,
                        }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "sessions.character.set".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        // Read both IDs from raw JSON, accepting snake_case and
                        // camelCase keys for each.
                        let session_id = value
                            .get("session_id")
                            .or_else(|| value.get("sessionId"))
                            .and_then(serde_json::Value::as_str)
                            .ok_or_else(|| "missing session_id".to_string())?;
                        let character_id = value
                            .get("character_id")
                            .or_else(|| value.get("characterId"))
                            .and_then(serde_json::Value::as_str)
                            .ok_or_else(|| "missing character_id".to_string())?
                            .trim();
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        set_session_character(&db, session_id, character_id)?;
                        Ok(serde_json::json!({
                            "ok": true,
                            "session_id": session_id,
                            "character_id": character_id,
                        }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "sessions.auto_title".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let session_id = value
                            .get("session_id")
                            .or_else(|| value.get("sessionId"))
                            .and_then(serde_json::Value::as_str)
                            .ok_or_else(|| "missing session_id".to_string())?;
                        let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
                        let sessions = anima_store::SessionRepo::new(db.clone());
                        let messages = anima_store::MessageRepo::new(db);
                        let session = sessions
                            .get(session_id)
                            .map_err(|e| e.to_string())?
                            .ok_or_else(|| format!("unknown session: {session_id}"))?;

                        // Heuristic title: first ~40 characters of the first user
                        // message (falling back to the first assistant reply).
                        let mut title = String::new();
                        if let Ok(history) = messages.list(session_id) {
                            for role in ["user", "assistant"] {
                                if !title.is_empty() {
                                    break;
                                }
                                if let Some(msg) = history.iter().find(|m| m.role == role) {
                                    title = msg
                                        .content
                                        .trim()
                                        .chars()
                                        .take(40)
                                        .collect::<String>()
                                        .trim_end()
                                        .to_string();
                                }
                            }
                        }
                        if title.is_empty() {
                            title = if session.title.trim().is_empty() {
                                "New chat".to_string()
                            } else {
                                session.title.clone()
                            };
                        }

                        let _ = sessions.update(session_id, Some(&title), None);
                        Ok(serde_json::json!({
                            "ok": true,
                            "session_id": session_id,
                            "title": title,
                        }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "sessions.create".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        // Typed wire DTO at the boundary (like sessions.delete):
                        // optional title/character/universe/metadata stamped
                        // into the new session's metadata object. The stamps
                        // win over caller-supplied metadata keys.
                        let req: anima_channel::wire::SessionCreateRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let mut metadata = match req.metadata {
                            Some(v) if v.is_object() => v,
                            Some(_) => return Err("invalid metadata".to_string()),
                            None => serde_json::json!({}),
                        };
                        if let Some(character_id) = req
                            .character_id
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                        {
                            metadata["characterId"] = serde_json::Value::String(character_id);
                        }
                        if let Some(universe_id) = req
                            .universe_id
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                        {
                            // Same bound as `set_session_universe`.
                            if universe_id.chars().count() > 128 {
                                return Err("invalid universe_id".to_string());
                            }
                            metadata["universeId"] = serde_json::Value::String(universe_id);
                        }
                        let title = req
                            .title
                            .map(|t| t.trim().to_string())
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| "New chat".to_string());
                        let row = core.session_create(&uuid_v4(), &title, metadata)?;
                        serde_json::to_value(anima_channel::wire::SessionCreateReply {
                            session_id: row.id,
                            title: row.title,
                            created_at: row.created_at,
                            updated_at: row.updated_at,
                            metadata: row.metadata,
                        })
                        .map_err(|e| e.to_string())
                    },
                ),
            );
        }
        // --- MCP bridge (daemon-RPC; see docs/decision-bridge-scope.md) ---
        {
            m.insert(
                "mcp.list_servers".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let base_url = value
                            .get("base_url")
                            .and_then(|v| v.as_str())
                            .unwrap_or(anima_mcp::DEFAULT_REGISTRY_BASE_URL);
                        let query = value.get("query").and_then(|v| v.as_str()).unwrap_or("");
                        let limit = rpc_limit(value, 50);
                        let entries = anima_mcp::list_registry_servers(base_url, query, limit)
                            .map_err(|e| e.to_string())?;
                        let servers: Vec<serde_json::Value> = entries
                            .into_iter()
                            .map(|e| {
                                serde_json::json!({
                                    "name": e.name,
                                    "description": e.description,
                                    "url": e.url,
                                    "version": e.version,
                                })
                            })
                            .collect();
                        Ok(serde_json::json!({ "servers": servers }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "mcp.tools_list".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = resolve_mcp_masked_secrets(&core, value, false);
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let transport = value
                                .get("transport")
                                .and_then(|v| v.as_str())
                                .unwrap_or("stdio");
                            let mut client = build_mcp_client(value, transport)?;
                            client.set_timeout(bounded_client_timeout(
                                value,
                                &deadline,
                                Duration::from_secs(3),
                            ));
                            deadline.check(client.initialize())?;
                            client.set_timeout(bounded_client_timeout(
                                value,
                                &deadline,
                                Duration::from_secs(3),
                            ));
                            let tools = deadline.check(client.tools_list())?;
                            let tools: Vec<serde_json::Value> = tools
                                .into_iter()
                                .map(|t| {
                                    serde_json::json!({
                                        "name": t.name,
                                        "description": t.description,
                                        "inputSchema": t.input_schema,
                                    })
                                })
                                .collect();
                            client.close();
                            Ok(serde_json::json!({ "tools": tools }))
                        })
                    },
                ),
            );
        }
        // `mcp.tools_call` is the single registered name (historical
        // `mcp.call_tool` alias removed).
        {
            let core = core.clone();
            m.insert(
                "mcp.tools_call".to_string(),
                gated(config_path, hostname, move |_method: &str, value: &serde_json::Value| {
                    let value = resolve_mcp_masked_secrets(&core, value, true);
                    with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                        let value = &value;
                        let transport = value
                            .get("transport")
                            .and_then(|v| v.as_str())
                            .unwrap_or("stdio");
                        let tool_name = value
                            .get("tool")
                            .or_else(|| value.get("name"))
                            .or_else(|| value.get("tool_name"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if tool_name.is_empty() {
                            return Err("missing tool name (tool/name/tool_name)".to_string());
                        }
                        let arguments = value
                            .get("arguments")
                            .or_else(|| value.get("args"))
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!({}));
                        let mut client = build_mcp_client(value, transport)?;
                    client.set_timeout(bounded_client_timeout(value, &deadline, Duration::from_secs(3)));
                    deadline.check(client.initialize())?;
                    client.set_timeout(bounded_client_timeout(value, &deadline, Duration::from_secs(3)));
                    let result = deadline.check(client.tools_call(tool_name, arguments))?;
                    let text = result.text();
                    let content: Vec<serde_json::Value> = result
                        .content
                        .into_iter()
                        .map(|c| match c {
                            anima_mcp::McpToolContent::Text(t) => {
                                serde_json::json!({ "type": "text", "text": t })
                            }
                            anima_mcp::McpToolContent::Other { content_type, raw } => {
                                serde_json::json!({ "type": content_type, "raw": raw })
                            }
                        })
                        .collect();
                    client.close();
                        Ok(serde_json::json!({
                            "text": text,
                            "content": content,
                            "structuredContent": result.structured_content.unwrap_or(serde_json::Value::Null),
                            "isError": result.is_error,
                        }))
                    })
                }),
            );
        }
        // Config/status verbs for `settings/mcp`. The daemon owns the section;
        // H4 gates `mcp.config.get` alongside `settings.get("mcp")` and writes.
        {
            let core = core.clone();
            m.insert(
                "mcp.config.get".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, _value: &serde_json::Value| {
                        core.mcp_config_get().map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "mcp.config.set".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        core.settings_set("mcp", value.clone())
                            .map_err(|e| e.to_string())?;
                        // Never echo the config: env/header/token values stay on disk.
                        Ok(serde_json::json!({ "ok": true }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "mcp.status".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    core.mcp_status().map_err(|e| e.to_string())
                }),
            );
        }
        // Discord lifecycle is daemon-local: start/stop flip a flag owned by
        // `CoreService` (handlers are rebuilt per bind, so closures cannot hold
        // state). No token argument, no login and no config echo; the status
        // read reuses the token-free projection and stays ungated.
        {
            let core = core.clone();
            m.insert(
                "discord.status".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| {
                    let reply = core.discord_status().map_err(|e| e.to_string())?;
                    serde_json::to_value(reply).map_err(|e| e.to_string())
                }),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "discord.start".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, _value: &serde_json::Value| {
                        core.discord_set_running(true).map_err(|e| e.to_string())?;
                        // F1 (wave60-d): honest additive reply — this verb
                        // flips a persisted flag only; no Discord login is
                        // attempted and no token is read.
                        Ok(serde_json::json!({
                            "ok": true, "connected": false, "stub": true
                        }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "discord.stop".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, _value: &serde_json::Value| {
                        core.discord_set_running(false).map_err(|e| e.to_string())?;
                        // F1 (wave60-d): see discord.start — flag only,
                        // no live session exists to disconnect.
                        Ok(serde_json::json!({
                            "ok": true, "connected": false, "stub": true
                        }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "mcp.test".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = resolve_mcp_masked_secrets(&core, value, false);
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let transport = value
                                .get("transport")
                                .and_then(|v| v.as_str())
                                .unwrap_or("stdio");
                            let mut client = build_mcp_client(value, transport).map_err(|_| {
                                "mcp test failed: invalid server config".to_string()
                            })?;
                            client.set_timeout(bounded_client_timeout(
                                value,
                                &deadline,
                                Duration::from_secs(3),
                            ));
                            // Errors from the transport can embed the URL/command, so
                            // translate them into fixed strings instead of echoing.
                            deadline
                                .check(client.initialize())
                                .map_err(|_| "mcp test failed at initialize".to_string())?;
                            client.set_timeout(bounded_client_timeout(
                                value,
                                &deadline,
                                Duration::from_secs(3),
                            ));
                            let tool_count = deadline
                                .check(client.tools_list())
                                .map_err(|_| "mcp test failed at tools_list".to_string())?
                                .len();
                            client.close();
                            // Count only: neither tool payloads nor credentials leave
                            // the daemon through this verb.
                            Ok(serde_json::json!({ "ok": true, "toolCount": tool_count }))
                        })
                    },
                ),
            );
        }
        // --- ACP bridge (daemon-RPC) ---
        // Wave61 F2 wiring: `acp.run`/`acp.prompt`/`acp.create_session`/
        // `acp.cancel` go through the spawn-once `AcpClientRegistry` (one
        // per `Gateway`, threaded through `renderer_handlers`): sessions
        // stay live after creation and later verbs reuse the owning client
        // instead of respawning per call. `acp.run` remains the one-shot
        // convenience (create + streamed prompt) but no longer closes the
        // agent. Lifecycle verbs (`acp.load_session`/`resume_session`/
        // `close_session`/`delete_session`/`set_mode`/`set_config_option`)
        // delegate by session handle to the owning live client; load/
        // resume replayed updates ride the same `acp.update` event path.
        {
            let acp_registry = Arc::clone(acp_registry);
            let publisher = publisher.clone();
            m.insert(
                "acp.run".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        let acp_registry = Arc::clone(&acp_registry);
                        let publisher = publisher.clone();
                        with_mcp_acp_deadline(ACP_PROMPT_DEADLINE, move |deadline| {
                            let value = &value;
                            let spec = acp_agent_spec(value, &deadline);
                            let prompt_text = value
                                .get("prompt")
                                .or_else(|| value.get("text"))
                                .or_else(|| value.get("content"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if prompt_text.is_empty() {
                                return Err("missing prompt/text/content".to_string());
                            }
                            let cwd_path = value
                                .get("cwd")
                                .and_then(|v| v.as_str())
                                .map(std::path::PathBuf::from);
                            let session_id = deadline.check(
                                acp_registry
                                    .create_session(&spec, cwd_path.as_deref())
                                    .map_err(|e| e.to_string()),
                            )?;
                            let (result, updates) = prompt_via_stream(
                                &acp_registry,
                                &session_id,
                                prompt_text,
                                &deadline,
                                &publisher,
                            )?;
                            Ok(serde_json::json!({
                                "sessionId": session_id,
                                "stopReason": result.stop_reason.as_str(),
                                "finalText": result.final_text,
                                "updateCount": updates.len(),
                                "updates": updates,
                            }))
                        })
                    },
                ),
            );
        }
        {
            let acp_registry = Arc::clone(acp_registry);
            let publisher = publisher.clone();
            m.insert(
                "acp.prompt".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        let acp_registry = Arc::clone(&acp_registry);
                        let publisher = publisher.clone();
                        with_mcp_acp_deadline(ACP_PROMPT_DEADLINE, move |deadline| {
                            let value = &value;
                            let prompt_text = value
                                .get("prompt")
                                .or_else(|| value.get("text"))
                                .or_else(|| value.get("content"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if prompt_text.is_empty() {
                                return Err("missing prompt/text/content".to_string());
                            }
                            // Reuse path: a `session_id`/`sessionId` handle
                            // from `acp.create_session` routes to the owning
                            // live client — no respawn, no `command` needed.
                            // Without one, the legacy one-shot shape spawns
                            // (and now registers) a fresh session.
                            let existing = value
                                .get("session_id")
                                .or_else(|| value.get("sessionId"))
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .map(str::to_string);
                            let session_id = match existing {
                                Some(id) => deadline.check(
                                    acp_registry
                                        .client_for(&id)
                                        .map(|_| id)
                                        .map_err(|e| e.to_string()),
                                )?,
                                None => {
                                    let spec = acp_agent_spec(value, &deadline);
                                    let cwd_path = value
                                        .get("cwd")
                                        .and_then(|v| v.as_str())
                                        .map(std::path::PathBuf::from);
                                    deadline.check(
                                        acp_registry
                                            .create_session(&spec, cwd_path.as_deref())
                                            .map_err(|e| e.to_string()),
                                    )?
                                }
                            };
                            let (result, updates) = prompt_via_stream(
                                &acp_registry,
                                &session_id,
                                prompt_text,
                                &deadline,
                                &publisher,
                            )?;
                            Ok(serde_json::json!({
                                "sessionId": session_id,
                                "stopReason": result.stop_reason.as_str(),
                                "finalText": result.final_text,
                                "updateCount": updates.len(),
                            }))
                        })
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "acp.list_agents".to_string(),
                handler(move |_method: &str, _value: &serde_json::Value| core.acp_list_agents()),
            );
        }
        {
            m.insert(
                "acp.list_sessions".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let command =
                                value.get("command").and_then(|v| v.as_str()).unwrap_or("");
                            if command.is_empty() {
                                return Err("missing command".to_string());
                            }
                            let args: Vec<String> = value
                                .get("args")
                                .and_then(|v| v.as_array())
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|v| v.as_str().map(str::to_string))
                                        .collect()
                                })
                                .unwrap_or_default();
                            let args_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
                            let env = parse_env(value);
                            let client = anima_acp::AcpAgentClient::spawn(
                                command,
                                &args_refs,
                                env.as_deref(),
                            )
                            .map_err(|e| e.to_string())?;
                            let mut client = client;
                            client.set_timeout(bounded_client_timeout(
                                value,
                                &deadline,
                                Duration::from_secs(10),
                            ));
                            deadline.check(client.initialize().map_err(|e| e.to_string()))?;
                            client.set_timeout(bounded_client_timeout(
                                value,
                                &deadline,
                                Duration::from_secs(10),
                            ));
                            let sessions = deadline
                                .check(client.list_sessions().map_err(|e| e.to_string()))?;
                            client.close();
                            let sessions: Vec<serde_json::Value> = sessions
                                .into_iter()
                                .map(|s| {
                                    serde_json::json!({
                                        "sessionId": s.session_id,
                                        "cwd": s.cwd,
                                        "title": s.title,
                                        "updatedAt": s.updated_at,
                                    })
                                })
                                .collect();
                            Ok(serde_json::json!({ "sessions": sessions }))
                        })
                    },
                ),
            );
        }
        {
            let acp_registry = Arc::clone(acp_registry);
            m.insert(
                "acp.cancel".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        let acp_registry = Arc::clone(&acp_registry);
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let session_id = value
                                .get("session_id")
                                .or_else(|| value.get("sessionId"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            if session_id.is_empty() {
                                return Err("missing session_id".to_string());
                            }
                            // Registry handle only: cancel routes to the
                            // owning live client, so any `command`/`args` in
                            // the payload is ignored. An unknown handle is a
                            // typed error, never a respawned fake success.
                            deadline.check(
                                acp_registry.cancel(&session_id).map_err(|e| e.to_string()),
                            )?;
                            Ok(serde_json::json!({ "ok": true, "sessionId": session_id }))
                        })
                    },
                ),
            );
        }
        {
            let acp_registry = Arc::clone(acp_registry);
            m.insert(
                "acp.answer_permission".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        let acp_registry = Arc::clone(&acp_registry);
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let request_id = value
                                .get("request_id")
                                .or_else(|| value.get("requestId"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            if request_id.is_empty() {
                                return Err("missing request_id".to_string());
                            }
                            let decision_str = value
                                .get("decision")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let decision = match decision_str {
                                "allow_once" | "allow" => anima_acp::PromptDecision::AllowOnce,
                                "allow_session" | "allow-session" => {
                                    anima_acp::PromptDecision::AllowSession
                                }
                                "reject" | "reject_once" | "deny" => {
                                    anima_acp::PromptDecision::Reject
                                }
                                _ => {
                                    return Err(
                                        "invalid decision: expected allow_once, allow_session or reject"
                                            .to_string(),
                                    )
                                }
                            };
                            deadline.check(
                                acp_registry
                                    .answer_permission(&request_id, decision)
                                    .map_err(|e| e.to_string()),
                            )?;
                            Ok(serde_json::json!({
                                "ok": true,
                                "requestId": request_id,
                                "decision": decision_str,
                            }))
                        })
                    },
                ),
            );
        }
        {
            let acp_registry = Arc::clone(acp_registry);
            m.insert(
                "acp.create_session".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        let acp_registry = Arc::clone(&acp_registry);
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let spec = acp_agent_spec(value, &deadline);
                            let cwd_path = value
                                .get("cwd")
                                .and_then(|v| v.as_str())
                                .map(std::path::PathBuf::from);
                            // Spawn-once through the registry: the returned
                            // handle stays live for `acp.prompt`/`acp.cancel`
                            // (the previous spawn-per-verb wiring closed the
                            // agent right after `session/new`).
                            let session_id = deadline.check(
                                acp_registry
                                    .create_session(&spec, cwd_path.as_deref())
                                    .map_err(|e| e.to_string()),
                            )?;
                            Ok(serde_json::json!({
                                "sessionId": session_id,
                            }))
                        })
                    },
                ),
            );
        }
        {
            let acp_registry = Arc::clone(acp_registry);
            let publisher = publisher.clone();
            m.insert(
                "acp.load_session".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        let acp_registry = Arc::clone(&acp_registry);
                        let publisher = publisher.clone();
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let session_id = acp_session_id(value);
                            if session_id.is_empty() {
                                return Err("missing session_id".to_string());
                            }
                            let cwd_path = acp_cwd(value);
                            let result = deadline.check(
                                acp_registry
                                    .load_session(&session_id, cwd_path.as_deref())
                                    .map_err(|e| e.to_string()),
                            )?;
                            // Replayed history rides the EXISTING update
                            // path (no new topic): publish each update
                            // exactly like a prompt turn does.
                            for update in &result.updates {
                                publisher.acp_update(
                                    &session_id,
                                    update.update_kind(),
                                    update.agent_text(),
                                );
                            }
                            Ok(acp_setup_reply(&result))
                        })
                    },
                ),
            );
        }
        {
            let acp_registry = Arc::clone(acp_registry);
            let publisher = publisher.clone();
            m.insert(
                "acp.resume_session".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        let acp_registry = Arc::clone(&acp_registry);
                        let publisher = publisher.clone();
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let session_id = acp_session_id(value);
                            if session_id.is_empty() {
                                return Err("missing session_id".to_string());
                            }
                            let cwd_path = acp_cwd(value);
                            let result = deadline.check(
                                acp_registry
                                    .resume_session(&session_id, cwd_path.as_deref())
                                    .map_err(|e| e.to_string()),
                            )?;
                            for update in &result.updates {
                                publisher.acp_update(
                                    &session_id,
                                    update.update_kind(),
                                    update.agent_text(),
                                );
                            }
                            Ok(acp_setup_reply(&result))
                        })
                    },
                ),
            );
        }
        {
            let acp_registry = Arc::clone(acp_registry);
            m.insert(
                "acp.close_session".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        let acp_registry = Arc::clone(&acp_registry);
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let session_id = acp_session_id(value);
                            if session_id.is_empty() {
                                return Err("missing session_id".to_string());
                            }
                            // Handle only: unknown handle is a typed
                            // error; `command` is ignored (never respawn).
                            // The registry drops the handle once the
                            // client reports an outcome.
                            let outcome = deadline.check(
                                acp_registry
                                    .close_session(&session_id)
                                    .map_err(|e| e.to_string()),
                            )?;
                            let (acknowledged, refusal) = match &outcome {
                                anima_acp::CloseSessionResult::AgentAcknowledged => (true, None),
                                anima_acp::CloseSessionResult::AgentRefused(reason) => {
                                    (false, Some(reason.clone()))
                                }
                            };
                            Ok(serde_json::json!({
                                "ok": true,
                                "sessionId": session_id,
                                "acknowledged": acknowledged,
                                "refusal": refusal,
                            }))
                        })
                    },
                ),
            );
        }
        {
            let acp_registry = Arc::clone(acp_registry);
            m.insert(
                "acp.delete_session".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        let acp_registry = Arc::clone(&acp_registry);
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let session_id = acp_session_id(value);
                            if session_id.is_empty() {
                                return Err("missing session_id".to_string());
                            }
                            let outcome = deadline.check(
                                acp_registry
                                    .delete_session(&session_id)
                                    .map_err(|e| e.to_string()),
                            )?;
                            let (acknowledged, refusal) = match &outcome {
                                anima_acp::DeleteSessionResult::AgentAcknowledged => (true, None),
                                anima_acp::DeleteSessionResult::AgentRefused(reason) => {
                                    (false, Some(reason.clone()))
                                }
                            };
                            Ok(serde_json::json!({
                                "ok": true,
                                "sessionId": session_id,
                                "acknowledged": acknowledged,
                                "refusal": refusal,
                            }))
                        })
                    },
                ),
            );
        }
        {
            let acp_registry = Arc::clone(acp_registry);
            m.insert(
                "acp.set_mode".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        let acp_registry = Arc::clone(&acp_registry);
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let session_id = acp_session_id(value);
                            if session_id.is_empty() {
                                return Err("missing session_id".to_string());
                            }
                            let mode_id = value
                                .get("mode_id")
                                .or_else(|| value.get("modeId"))
                                .or_else(|| value.get("mode"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            if mode_id.is_empty() {
                                return Err("missing mode_id".to_string());
                            }
                            deadline.check(
                                acp_registry
                                    .set_mode(&session_id, &mode_id)
                                    .map_err(|e| e.to_string()),
                            )?;
                            Ok(serde_json::json!({
                                "ok": true,
                                "sessionId": session_id,
                                "modeId": mode_id,
                            }))
                        })
                    },
                ),
            );
        }
        {
            let acp_registry = Arc::clone(acp_registry);
            m.insert(
                "acp.set_config_option".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let value = value.clone();
                        let acp_registry = Arc::clone(&acp_registry);
                        with_mcp_acp_deadline(MCP_ACP_DEADLINE, move |deadline| {
                            let value = &value;
                            let session_id = acp_session_id(value);
                            if session_id.is_empty() {
                                return Err("missing session_id".to_string());
                            }
                            let config_id = value
                                .get("config_id")
                                .or_else(|| value.get("configId"))
                                .or_else(|| value.get("config"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            if config_id.is_empty() {
                                return Err("missing config_id".to_string());
                            }
                            // `value` is the config value: string id by
                            // default, booleans as toggles; an explicit
                            // `{"type":"boolean","value":bool}` object is
                            // also accepted verbatim. Absent value errors
                            // instead of silently sending "".
                            let config_value = match value.get("value") {
                                Some(v) if v.is_string() => anima_acp::SessionConfigValue::ValueId(
                                    v.as_str().unwrap_or("").to_string(),
                                ),
                                Some(v) if v.is_boolean() => {
                                    anima_acp::SessionConfigValue::Boolean(
                                        v.as_bool().unwrap_or(false),
                                    )
                                }
                                Some(v) if v.is_object() => anima_acp::SessionConfigValue::ValueId(
                                    serde_json::to_string(v).unwrap_or_default(),
                                ),
                                _ => return Err("missing value".to_string()),
                            };
                            let result = deadline.check(
                                acp_registry
                                    .set_config_option(&session_id, &config_id, &config_value)
                                    .map_err(|e| e.to_string()),
                            )?;
                            Ok(serde_json::json!({
                                "ok": true,
                                "sessionId": session_id,
                                "configId": config_id,
                                "configOptions": result.config_options,
                            }))
                        })
                    },
                ),
            );
        }
        {
            m.insert(
                "speech.synthesize".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        // V-05: admission table lives in core
                        // (`SPEECH_SYNTHESIZE_ALLOWED`) so validate /
                        // capabilities / synthesize cannot drift. TS aliases
                        // (`kokoro`, `elevenlabs-native`, `moss`, `pocket`,
                        // `ming3`) normalize to Rust catalog ids first; the
                        // local-engine trio then fails honestly in
                        // `build_tts_client` as UnsupportedProvider.
                        let requested_id = value
                            .get("provider_id")
                            .or_else(|| value.get("providerId"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if requested_id.is_empty() {
                            return Err("missing provider_id".to_string());
                        }
                        let provider_id =
                            crate::core::normalize_speech_provider_id(&requested_id);
                        if !crate::core::SPEECH_SYNTHESIZE_ALLOWED.contains(&provider_id.as_str()) {
                            return Err(format!(
                                "speech.synthesize: provider `{requested_id}` is not admitted; admitted ids are listed in providers.capabilities (speechSynthesize) — check providers.registry and retry"
                            ));
                        }
                        let text = value
                            .get("text")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if text.is_empty() {
                            return Err("missing text".to_string());
                        }
                        if text.len() > 100_000 {
                            return Err("text too large".to_string());
                        }
                        let voice = value
                            .get("voice")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let api_key = value
                            .get("api_key")
                            .or_else(|| value.get("apiKey"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        let base_url = value
                            .get("base_url")
                            .or_else(|| value.get("baseUrl"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        // Fail-closed SSRF guard, scoped by family (V-05):
                        // loopback-family providers may keep a client
                        // base_url only on loopback; remote-family providers
                        // ignore a client base_url entirely (their catalog
                        // default wins) so extending ALLOWED cannot turn this
                        // verb into an SSRF oracle against attacker hosts.
                        let is_loopback_family = anima_speech::find_tts_provider(&provider_id)
                            .is_some_and(|d| {
                                matches!(
                                    d.kind,
                                    anima_speech::TtsProviderKind::OpenAiCompatible
                                        | anima_speech::TtsProviderKind::VoicevoxFamily
                                        | anima_speech::TtsProviderKind::Player2
                                ) && (d.default_base_url.contains("localhost")
                                    || d.default_base_url.contains("127.0.0.1")
                                    || d.default_base_url.contains("[::1]"))
                            });
                        let effective_base_url = if is_loopback_family {
                            if let Some(url) = &base_url {
                                let trimmed = url.trim();
                                let without_scheme =
                                    trimmed.split("://").nth(1).unwrap_or(trimmed);
                                let authority = without_scheme.split('/').next().unwrap_or("");
                                let host_part = authority.rsplit('@').next().unwrap_or(authority);
                                let host = if host_part.starts_with('[') {
                                    host_part
                                        .split(']')
                                        .next()
                                        .unwrap_or("")
                                        .trim_start_matches('[')
                                } else {
                                    host_part.split(':').next().unwrap_or("")
                                };
                                let host_lower = host.to_lowercase();
                                let loopback = matches!(
                                    host_lower.as_str(),
                                    "localhost" | "127.0.0.1" | "::1"
                                );
                                if !loopback {
                                    return Err(
                                        "speech.synthesize: base_url must target loopback for this provider; omit base_url to use the provider default and retry"
                                            .to_string(),
                                    );
                                }
                            }
                            base_url.clone()
                        } else {
                            // Remote family: drop the client base_url.
                            None
                        };
                        let model = value
                            .get("model")
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        let mut opts = anima_speech::SynthesizeOptions::default();
                        if let Some(s) = value.get("speed").and_then(|v| v.as_f64()) {
                            opts.speed = Some(s as f32);
                        }
                        if let Some(p) = value.get("pitch").and_then(|v| v.as_f64()) {
                            opts.pitch = Some(p as f32);
                        }
                        if let Some(rf) = value
                            .get("response_format")
                            .or_else(|| value.get("responseFormat"))
                            .and_then(|v| v.as_str())
                        {
                            opts.response_format = anima_speech::AudioFormat::parse(rf);
                        }
                        if let Some(extra) = value.get("extra").and_then(|v| v.as_object()) {
                            opts.extra = extra.clone();
                        }
                        if let Some(m) = model.clone() {
                            opts.model = Some(m);
                        }

                        let cfg = anima_speech::TtsProviderConfig {
                            id: provider_id.clone(),
                            kind: None,
                            api_key,
                            base_url: effective_base_url,
                            model: model.clone(),
                            voice: if voice.is_empty() {
                                None
                            } else {
                                Some(voice.clone())
                            },
                            extra: opts.extra.clone(),
                        };
                        let client =
                            anima_speech::build_tts_client(cfg).map_err(|e| e.to_string())?;
                        let rt = chat_runtime();
                        let audio_bytes = rt.block_on(async {
                            use futures_util::StreamExt;
                            // Wave61 H5 adoption: for kokoro-local the sync
                            // build no longer fetches the model, so ensure
                            // it here inside the existing async block (the
                            // trait exposes no `ensure_model`, hence the
                            // concrete handle). Other providers: no-op.
                            if provider_id == "kokoro-local" {
                                anima_speech::KokoroSynthesizer::with_config(
                                    anima_speech::KokoroConfig::default(),
                                )
                                .map_err(|e| e.to_string())?
                                .ensure_model()
                                .await
                                .map_err(|e| e.to_string())?;
                            }
                            let mut stream = client
                                .synthesize(&text, &voice, &opts)
                                .await
                                .map_err(|e| e.to_string())?;
                            let mut buf = Vec::new();
                            while let Some(chunk) = stream.next().await {
                                let b = chunk.map_err(|e| e.to_string())?;
                                buf.extend_from_slice(&b);
                            }
                            Ok::<Vec<u8>, String>(buf)
                        })?;

                        use base64::Engine as _;
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&audio_bytes);
                        Ok(serde_json::json!({
                            "audio": b64,
                            "bytes": audio_bytes.len(),
                        }))
                    },
                ),
            );
        }
        {
            let core = core.clone();
            m.insert(
                "stt.transcribe".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        // Live-session precedent: the daemon resolves
                        // credentials from its own ProviderRepo rows.
                        // A client-supplied key or base URL is rejected
                        // outright so this verb cannot become an SSRF
                        // oracle; provider/model hints only select a row.
                        if value.get("apiKey").is_some()
                            || value.get("api_key").is_some()
                            || value.get("baseUrl").is_some()
                            || value.get("base_url").is_some()
                        {
                            return Err(
                                "stt.transcribe: client-supplied credentials are not accepted; save the provider with its apiKey/baseUrl (providers.save) and pass only providerId/model hints"
                                    .to_string(),
                            );
                        }
                        let text = core.stt_transcribe(value)?;
                        Ok(serde_json::json!({ "text": text }))
                    },
                ),
            );
        }
        {
            // T-final T3-6 leg-1: daemon Gemini Live Bidi relay. One
            // registry per handler map (scoped: rebind recreates it), keyed
            // by the client-chosen sessionId — renderer handlers receive no
            // connection identity (dispatch.rs), so true per-connection
            // state is not available at this layer. The Google key is read
            // from the daemon provider store on every connect; any
            // client-supplied apiKey/api_key field is rejected outright.
            let relay = crate::live_relay::LiveRelayRegistry::default();
            let core = core.clone();
            let publisher = publisher.clone();
            let relay_connect = relay.clone();
            m.insert(
                "live_session.connect".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        if value.get("apiKey").is_some() || value.get("api_key").is_some() {
                            return Err(
                                "live_session: client-supplied API keys are not accepted; the daemon-held google-generative-ai key is used"
                                    .to_string(),
                            );
                        }
                        let req: anima_channel::wire::LiveSessionConnectRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        if req.session_id.trim().is_empty() {
                            return Err("live_session: missing sessionId".to_string());
                        }
                        let setup = match &req.setup {
                            Some(v) if v.is_object() => Some(v.to_string()),
                            Some(_) => {
                                return Err(
                                    "live_session: setup must be a JSON object".to_string()
                                )
                            }
                            None => None,
                        };
                        let api_key = core.google_live_api_key()?;
                        let publisher = publisher.clone();
                        let relay = relay_connect.clone();
                        let session_id = req.session_id.clone();
                        crate::core::chat_runtime().block_on(async move {
                            relay
                                .connect(&session_id, &api_key, setup, &publisher)
                                .await
                        })?;
                        serde_json::to_value(
                            anima_channel::wire::LiveSessionConnectReply {
                                session_id: req.session_id,
                                connected: true,
                            },
                        ).map_err(|e| e.to_string())
                    },
                ),
            );
            let relay_send = relay.clone();
            m.insert(
                "live_session.send".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::LiveSessionSendRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        if req.session_id.trim().is_empty() {
                            return Err("live_session: missing sessionId".to_string());
                        }
                        if req.message.trim().is_empty() {
                            return Err("live_session: missing message".to_string());
                        }
                        if req.message.len() > 1024 * 1024 {
                            return Err("live_session: message too large".to_string());
                        }
                        let relay = relay_send.clone();
                        let session_id = req.session_id.clone();
                        let message = req.message.clone();
                        crate::core::chat_runtime()
                            .block_on(async move { relay.send(&session_id, &message).await })?;
                        serde_json::to_value(anima_channel::wire::LiveSessionSendReply {
                            session_id: req.session_id,
                            sent: true,
                        })
                        .map_err(|e| e.to_string())
                    },
                ),
            );
            let relay_close = relay.clone();
            m.insert(
                "live_session.close".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::LiveSessionCloseRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        if req.session_id.trim().is_empty() {
                            return Err("live_session: missing sessionId".to_string());
                        }
                        let relay = relay_close.clone();
                        let session_id = req.session_id.clone();
                        let existed = crate::core::chat_runtime()
                            .block_on(async move { relay.close(&session_id).await });
                        serde_json::to_value(anima_channel::wire::LiveSessionCloseReply {
                            session_id: req.session_id,
                            existed,
                        })
                        .map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            // Streaming STT sessions (`stt_session.*`): daemon Deepgram
            // streams keyed by a server-minted session id, mirroring the
            // `live_session.*` relay above. The Deepgram key is read from
            // the daemon provider store on every connect; any
            // client-supplied apiKey/api_key/baseUrl field is rejected
            // outright. providerId/model/language are resolution hints
            // only. Interim/final frames ride the `stt_session.frame`
            // event (see `stt_session.rs`).
            let stt_registry = crate::stt_session::SttSessionRegistry::default();
            let core = core.clone();
            let publisher = publisher.clone();
            let stt_connect = stt_registry.clone();
            m.insert(
                "stt_session.connect".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        for key in ["apiKey", "api_key", "baseUrl", "base_url"] {
                            if value.get(key).is_some() {
                                return Err(
                                    "stt_session: client-supplied credentials are not accepted; the daemon-held transcription provider configuration is used"
                                        .to_string(),
                                );
                            }
                        }
                        let req: anima_channel::wire::SttSessionConnectRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let provider_id = req
                            .provider_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(crate::stt_session::DEFAULT_PROVIDER_ID)
                            .to_string();
                        if provider_id != crate::stt_session::DEFAULT_PROVIDER_ID {
                            return Err(format!(
                                "stt_session: unsupported streaming provider `{provider_id}`; only `{}` is wired (whole-blob providers use stt.transcribe)",
                                crate::stt_session::DEFAULT_PROVIDER_ID
                            ));
                        }
                        let rows = core.provider_rows().unwrap_or_default();
                        let row = rows.iter().find(|r| r.id == provider_id);
                        let api_key = row
                            .and_then(|r| {
                                r.config
                                    .get("api_key")
                                    .or_else(|| r.config.get("apiKey"))
                                    .and_then(|v| v.as_str())
                            })
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| {
                                format!(
                                    "stt_session: no Deepgram API key configured; save a `{provider_id}` provider with an apiKey (providers.save) and retry"
                                )
                            })?
                            .to_string();
                        let base_url = row
                            .and_then(|r| {
                                r.config
                                    .get("base_url")
                                    .or_else(|| r.config.get("baseUrl"))
                                    .and_then(|v| v.as_str())
                            })
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let row_model = row
                            .and_then(|r| {
                                r.config
                                    .get("model")
                                    .and_then(|v| v.as_str())
                            })
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let model = req
                            .model
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .or(row_model)
                            .unwrap_or_else(|| {
                                anima_stt::stt::DEEPGRAM_DEFAULT_MODEL.to_string()
                            });
                        let language = req
                            .language
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let publisher = publisher.clone();
                        let registry = stt_connect.clone();
                        let connect_model = model.clone();
                        let session_id = crate::core::chat_runtime().block_on(async move {
                            registry
                                .connect(
                                    &api_key,
                                    base_url.as_deref(),
                                    Some(&connect_model),
                                    language.as_deref(),
                                    &publisher,
                                )
                                .await
                        })?;
                        serde_json::to_value(
                            anima_channel::wire::SttSessionConnectReply {
                                session_id,
                                connected: true,
                                provider_id,
                                model,
                            },
                        ).map_err(|e| e.to_string())
                    },
                ),
            );
            let stt_send = stt_registry.clone();
            m.insert(
                "stt_session.send".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::SttSessionSendRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        if req.session_id.trim().is_empty() {
                            return Err("stt_session: missing sessionId".to_string());
                        }
                        if req.audio.trim().is_empty() {
                            return Err("stt_session: missing audio".to_string());
                        }
                        let samples = crate::stt_session::decode_chunk(&req.audio)?;
                        let registry = stt_send.clone();
                        let session_id = req.session_id.clone();
                        crate::core::chat_runtime()
                            .block_on(async move { registry.send(&session_id, &samples).await })?;
                        serde_json::to_value(anima_channel::wire::SttSessionSendReply {
                            session_id: req.session_id,
                            sent: true,
                        })
                        .map_err(|e| e.to_string())
                    },
                ),
            );
            let stt_close = stt_registry.clone();
            m.insert(
                "stt_session.close".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        let req: anima_channel::wire::SttSessionCloseRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        if req.session_id.trim().is_empty() {
                            return Err("stt_session: missing sessionId".to_string());
                        }
                        let registry = stt_close.clone();
                        let session_id = req.session_id.clone();
                        let existed = crate::core::chat_runtime()
                            .block_on(async move { registry.close(&session_id).await });
                        serde_json::to_value(anima_channel::wire::SttSessionCloseReply {
                            session_id: req.session_id,
                            existed,
                        })
                        .map_err(|e| e.to_string())
                    },
                ),
            );
        }
        {
            // Bounded one-shot `llm.complete`: caller messages over a
            // daemon-resolved provider (hints only — client secrets rejected
            // outright, live_session precedent). Target resolution duplicates
            // the stmm blocks above (settings `chat-provider` → env/first
            // enabled row → named row) because a clean shared helper would
            // touch three existing gated handlers; extract when stmm blocks
            // are next revisited.
            let core = core.clone();
            m.insert(
                "llm.complete".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        for key in ["apiKey", "api_key", "baseUrl", "base_url"] {
                            if value.get(key).is_some() {
                                return Err(
                                    "llm.complete: client-supplied credentials are not accepted; the daemon-held provider configuration is used"
                                        .to_string(),
                                );
                            }
                        }
                        let mut req: anima_types::LlmCompleteRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        if req.messages.is_empty() {
                            return Err("llm.complete: missing messages".to_string());
                        }
                        if req.messages.len() > 64 {
                            return Err("llm.complete: too many messages (max 64)".to_string());
                        }
                        let total_bytes: usize =
                            req.messages.iter().map(|m| m.content.len()).sum();
                        if total_bytes > 256 * 1024 {
                            return Err(
                                "llm.complete: messages too large (max 256 KiB total)"
                                    .to_string(),
                            );
                        }
                        for m in &req.messages {
                            match m.role.trim().to_ascii_lowercase().as_str() {
                                "system" | "user" | "assistant" => {}
                                _ => {
                                    return Err(
                                        "llm.complete: message role must be system, user, or assistant"
                                            .to_string(),
                                    )
                                }
                            }
                        }
                        if let Some(schema) = &req.schema {
                            if !schema.is_object() {
                                return Err(
                                    "llm.complete: schema must be a JSON object".to_string()
                                );
                            }
                            if serde_json::to_string(schema)
                                .map(|s| s.len())
                                .unwrap_or(usize::MAX)
                                > 16 * 1024
                            {
                                return Err(
                                    "llm.complete: schema too large (max 16 KiB)".to_string()
                                );
                            }
                        }
                        if let Some(fmt) = &req.response_format {
                            match fmt.trim().to_ascii_lowercase().as_str() {
                                "text" | "json" => {}
                                _ => {
                                    return Err(
                                        "llm.complete: responseFormat must be text or json"
                                            .to_string(),
                                    )
                                }
                            }
                        }
                        req.temperature = req.temperature.and_then(|t| {
                            if t.is_finite() {
                                Some(t.clamp(0.0, 2.0))
                            } else {
                                None
                            }
                        });
                        req.max_tokens = Some(
                            req.max_tokens
                                .map(|n| n.clamp(1, 8192))
                                .unwrap_or(1024),
                        );
                        req.timeout_ms = Some(
                            req.timeout_ms
                                .map(|n| n.min(120_000))
                                .unwrap_or(30_000),
                        );

                        let resolved = resolve_enabled_provider_for_rpc(
                            &core,
                            "llm.complete",
                            req.provider_id.as_deref(),
                            req.model.as_deref(),
                        )?
                        .ok_or_else(|| "llm.complete: no provider configured".to_string())?;
                        let svc = core
                            .chat_service()
                            .ok_or_else(|| "core unavailable".to_string())?;
                        let result = chat_runtime().block_on(svc.complete(
                            &resolved.provider_id,
                            resolved.config,
                            &resolved.model,
                            req,
                        ))
                            .map_err(|e| {
                                crate::core::sanitize_provider_error(&format!("llm.complete: {e:#}"))
                            })?;
                        serde_json::to_value(result).map_err(|e| {
                            crate::core::sanitize_provider_error(&e.to_string())
                        })
                    },
                ),
            );
        }
        {
            // Bounded one-shot `vision.describe`: one image over a
            // daemon-resolved cloud provider (hints only — client secrets
            // rejected outright, live_session/`llm.complete` precedent).
            // Bounds are decoded and validated once by anima-channel's TryFrom
            // adapter before provider resolution; the local `llama-cpp-local`
            // engine is still rejected in core because it has no vision input.
            let core = core.clone();
            m.insert(
                "vision.describe".to_string(),
                gated(
                    config_path,
                    hostname,
                    move |_method: &str, value: &serde_json::Value| {
                        for key in ["apiKey", "api_key", "baseUrl", "base_url"] {
                            if value.get(key).is_some() {
                                return Err(
                                    "vision.describe: client-supplied credentials are not accepted; the daemon-held provider configuration is used"
                                        .to_string(),
                                );
                            }
                        }
                        let wire_req: anima_channel::wire::VisionDescribeRequest =
                            serde_json::from_value(value.clone())
                                .map_err(|_| "invalid request".to_string())?;
                        let mut req: anima_types::VisionDescribeRequest =
                            wire_req.try_into().map_err(str::to_string)?;
                        req.mime_type = req.mime_type.trim().to_ascii_lowercase();
                        let settings = core
                            .saved_settings::<anima_core::settings::VisionSettings>()?
                            .unwrap_or_default();
                        if req
                            .provider_id
                            .as_deref()
                            .is_none_or(|p| p.trim().is_empty())
                        {
                            req.provider_id = Some(settings.active_provider);
                        }
                        if req.model.as_deref().is_none_or(|m| m.trim().is_empty()) {
                            req.model = Some(settings.active_model);
                        }
                        if req.prompt.is_none() {
                            req.prompt = Some(match settings.strategy {
                                anima_core::settings::VisionStrategy::Direct => settings.prompt_shim,
                                anima_core::settings::VisionStrategy::Forward => {
                                    settings.prompt_shim_forward
                                }
                            });
                        }
                        if req
                            .prompt
                            .as_deref()
                            .is_some_and(|p| p.len() > 2 * 1024)
                        {
                            return Err(
                                "vision.describe: prompt too large (max 2 KiB)".to_string()
                            );
                        }
                        req.timeout_ms = Some(
                            req.timeout_ms
                                .map(|n| n.min(120_000))
                                .unwrap_or(30_000),
                        );
                        let resolved = resolve_enabled_provider_for_rpc(
                            &core,
                            "vision.describe",
                            req.provider_id.as_deref(),
                            req.model.as_deref(),
                        )?
                        .ok_or_else(|| "vision.describe: no provider configured".to_string())?;
                        let svc = core
                            .chat_service()
                            .ok_or_else(|| "core unavailable".to_string())?;
                        let result = chat_runtime().block_on(svc.describe_vision(
                            &resolved.provider_id,
                            resolved.config,
                            &resolved.model,
                            req,
                        ))
                            .map_err(|e| {
                                crate::core::sanitize_provider_error(&format!(
                                    "vision.describe: {e:#}"
                                ))
                            })?;
                        serde_json::to_value(result).map_err(|e| {
                            crate::core::sanitize_provider_error(&e.to_string())
                        })
                    },
                ),
            );
        }
        m
    }

    fn bind_once(&self, config: &ChannelConfig) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        // Edge-triggered presence: only emit when the bind state really flips.
        let was_bound = inner.bound;
        let publisher = &self.publisher;
        let emit_presence = |bound: bool| {
            if bound != was_bound {
                publisher.presence_changed(
                    "gateway",
                    if bound { "online" } else { "offline" },
                    None,
                );
            }
        };

        inner.last_attempt = Instant::now();
        // Single sync point: the effective config lives in Inner, kept in
        // lockstep with whatever was persisted/loaded.
        inner.hostname = config.hostname.clone();
        inner.auth_token = config.auth_token.clone();
        // Transport policy: loopback may run plaintext (`ws://`); anything
        // beyond loopback is wss-only, enforced regardless of the flag.
        // The forced value is deliberately NOT written back to the stored
        // flag, so switching back to loopback restores plaintext.
        inner.tls_flag = config.tls_config.is_some();
        let loopback = is_loopback_hostname(&config.hostname);
        let effective_tls = inner.tls_flag || !loopback;
        if !inner.tls_flag && !loopback {
            eprintln!(
                "airi-daemon: gateway hostname '{}' is not loopback; TLS is enforced (wss) even though tlsConfig is unset",
                config.hostname
            );
        }
        inner.bound_tls = effective_tls;
        // Detach first so the old server is told to stop even when the new
        // bind fails; existing sessions are NOT force-closed, matching the
        // in-app server (token rotation affects new connections only).
        let old = inner.server.take();
        if let Some(old) = old {
            old.stop();
        }

        let port = self.port();
        let result = if effective_tls {
            let domains = san_domains(&hostname_sans(&config.hostname));
            match get_or_create_certs(&self.cert_dir, &domains) {
                Ok(bundle) => {
                    let tls_config =
                        match anima_channel::tls_server_config(&bundle.cert_pem, &bundle.key_pem) {
                            Ok(cfg) => std::sync::Arc::new(cfg),
                            Err(err) => {
                                inner.last_error =
                                    Some(format!("TLS configuration unusable: {err}"));
                                inner.bound = false;
                                emit_presence(false);
                                return;
                            }
                        };
                    ChannelServer::bind_with_renderer_tls(
                        &config.hostname,
                        port,
                        config,
                        Self::renderer_handlers(
                            &self.core,
                            &self.publisher,
                            &self.acp_registry,
                            &self.config_path,
                            &config.hostname,
                        ),
                        tls_config,
                    )
                }
                Err(err) => {
                    inner.last_error = Some(format!("certificate management failed: {err}"));
                    inner.bound = false;
                    emit_presence(false);
                    return;
                }
            }
        } else {
            ChannelServer::bind_with_renderer(
                &config.hostname,
                port,
                config,
                Self::renderer_handlers(
                    &self.core,
                    &self.publisher,
                    &self.acp_registry,
                    &self.config_path,
                    &config.hostname,
                ),
            )
        };

        match result {
            Ok(server) => match server.with_event_bus(self.event_bus()).spawn() {
                Ok(handle) => {
                    inner.bound = true;
                    inner.last_error = None;
                    inner.server = Some(handle);
                }
                Err(err) => {
                    inner.last_error = Some(format!("failed to spawn gateway listener: {err}"));
                    inner.bound = false;
                }
            },
            Err(err) => {
                inner.last_error = Some(format!(
                    "failed to bind {}:{} — {err}",
                    config.hostname, port
                ));
                inner.bound = false;
            }
        }
        emit_presence(inner.bound);
    }
}

/// Reject wildcard bind hostnames (`0.0.0.0`, `::`).
///
/// A wildcard is not a DNS name: [`hostname_sans`] deliberately drops it from
/// the certificate SAN list, so a wildcard bind would force TLS (non-loopback)
/// with a certificate that covers none of the addresses a client actually
/// dials. There is no legitimate use — the daemon already forces wss for any
/// non-loopback hostname — so refuse it with a clear error at both config
/// `apply` and config `load` instead of silently minting an unusable cert.
fn validate_hostname(hostname: &str) -> Result<(), String> {
    let trimmed = hostname.trim();
    if trimmed == "0.0.0.0" || trimmed == "::" {
        return Err(format!(
            "hostname '{trimmed}' is a wildcard bind address and is not allowed; \
             use a concrete loopback or LAN/tailnet hostname"
        ));
    }
    Ok(())
}

fn hostname_sans(hostname: &str) -> Vec<String> {
    // Wildcard binds are not DNS names; never put them in a cert.
    if hostname == "0.0.0.0" || hostname == "::" {
        Vec::new()
    } else {
        vec![hostname.to_string()]
    }
}

/// Whether `hostname` resolves to this machine. IPs classify by loopback
/// bit; anything unparseable that is not the literal `localhost` is treated
/// as remote (e.g. mDNS / tailnet DNS names) — i.e. TLS-enforced.
fn is_loopback_hostname(hostname: &str) -> bool {
    let trimmed = hostname.trim().trim_end_matches('.');
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match trimmed.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => false,
    }
}

fn port_from_env() -> Option<u16> {
    // `0` is accepted (ephemeral, tests); empty/garbage falls back to 6121.
    std::env::var("SERVER_CHANNEL_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
}

/// Clamp a client-supplied `limit` so one RPC cannot request an unbounded
/// table scan. Missing/garbage limits fall back to `default`.
/// One-shot MCP client handle used by the daemon RPC handlers. Wraps either
/// transport behind a uniform, string-error surface.
enum McpClient {
    Stdio(anima_mcp::McpStdioClient),
    Http(anima_mcp::McpHttpClient),
}

impl McpClient {
    fn initialize(&mut self) -> Result<(), String> {
        match self {
            McpClient::Stdio(c) => c.initialize().map(|_| ()).map_err(|e| e.to_string()),
            McpClient::Http(c) => c.initialize().map(|_| ()).map_err(|e| e.to_string()),
        }
    }

    fn tools_list(&self) -> Result<Vec<anima_mcp::McpToolDescriptor>, String> {
        match self {
            McpClient::Stdio(c) => c.tools_list().map_err(|e| e.to_string()),
            McpClient::Http(c) => c.tools_list().map_err(|e| e.to_string()),
        }
    }

    fn tools_call(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> Result<anima_mcp::McpToolResult, String> {
        match self {
            McpClient::Stdio(c) => c.tools_call(name, arguments).map_err(|e| e.to_string()),
            McpClient::Http(c) => c.tools_call(name, arguments).map_err(|e| e.to_string()),
        }
    }

    fn set_timeout(&mut self, timeout: std::time::Duration) {
        match self {
            McpClient::Stdio(c) => c.set_timeout(timeout),
            McpClient::Http(c) => c.set_timeout(timeout),
        }
    }

    fn close(self) {
        match self {
            McpClient::Stdio(c) => c.close(),
            McpClient::Http(c) => c.close(),
        }
    }
}

/// Resolve `MCP_SECRET_MASK` (`"********"`) placeholders echoed by a client
/// back into the real stored values from `settings/mcp` when the payload names
/// a stored server (`server`/`serverName`/`server_name`/`id`, or `name` when
/// `name` is not acting as the tool name in `mcp.tools_call`).
fn resolve_mcp_masked_secrets(
    core: &CoreService,
    value: &serde_json::Value,
    name_is_tool: bool,
) -> serde_json::Value {
    let Some(obj) = value.as_object() else {
        return value.clone();
    };
    let server_name = obj
        .get("server")
        .or_else(|| obj.get("serverName"))
        .or_else(|| obj.get("server_name"))
        .or_else(|| obj.get("id"))
        .or_else(|| {
            if !name_is_tool || obj.contains_key("tool") || obj.contains_key("tool_name") {
                obj.get("name")
            } else {
                None
            }
        })
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(server_name) = server_name else {
        return value.clone();
    };
    let Some(stored) = core
        .mcp_settings_raw()
        .and_then(|mut map| map.remove(server_name))
    else {
        return value.clone();
    };

    let mask = crate::core::MCP_SECRET_MASK;
    let mut resolved = obj.clone();

    for token_key in ["bearer_token", "token", "auth_token"] {
        if resolved
            .get(token_key)
            .and_then(|v| v.as_str())
            .is_some_and(|s| s == mask)
        {
            if stored.token.is_empty() {
                resolved.remove(token_key);
            } else {
                resolved.insert(
                    token_key.to_string(),
                    serde_json::Value::String(stored.token.clone()),
                );
            }
        }
    }

    let resolve_map_field = |resolved: &mut serde_json::Map<String, serde_json::Value>,
                             field: &str,
                             stored_map: &std::collections::HashMap<String, String>,
                             case_insensitive: bool| {
        let lookup = |k: &str| -> Option<&String> {
            stored_map.get(k).or_else(|| {
                if case_insensitive {
                    stored_map
                        .iter()
                        .find(|(sk, _)| sk.eq_ignore_ascii_case(k))
                        .map(|(_, v)| v)
                } else {
                    None
                }
            })
        };
        if let Some(map_obj) = resolved.get_mut(field).and_then(|v| v.as_object_mut()) {
            for (k, v) in map_obj.iter_mut() {
                if v.as_str() == Some(mask) {
                    if let Some(real) = lookup(k) {
                        *v = serde_json::Value::String(real.clone());
                    }
                }
            }
        } else if let Some(arr) = resolved.get_mut(field).and_then(|v| v.as_array_mut()) {
            for item in arr.iter_mut() {
                if let Some(pair) = item.as_array_mut() {
                    if pair.len() == 2 && pair[1].as_str() == Some(mask) {
                        if let Some(k) = pair[0].as_str() {
                            if let Some(real) = lookup(k) {
                                pair[1] = serde_json::Value::String(real.clone());
                            }
                        }
                    }
                } else if let Some(entry) = item.as_object_mut() {
                    for (k, v) in entry.iter_mut() {
                        if v.as_str() == Some(mask) {
                            if let Some(real) = lookup(k) {
                                *v = serde_json::Value::String(real.clone());
                            }
                        }
                    }
                }
            }
        }
    };

    resolve_map_field(&mut resolved, "env", &stored.env, false);
    resolve_map_field(&mut resolved, "headers", &stored.headers, true);
    serde_json::Value::Object(resolved)
}

fn build_mcp_client(value: &serde_json::Value, transport: &str) -> Result<McpClient, String> {
    match transport {
        "http" | "https" | "streamable-http" | "streamable_http" | "remote" => {
            let url = value
                .get("url")
                .or_else(|| value.get("endpoint"))
                .or_else(|| value.get("server_url"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if url.is_empty() {
                return Err("missing url (url/endpoint/server_url)".to_string());
            }
            let token = value
                .get("bearer_token")
                .or_else(|| value.get("token"))
                .or_else(|| value.get("auth_token"))
                .and_then(|v| v.as_str());
            let headers = parse_string_pairs(value, "headers");
            let client = anima_mcp::McpHttpClient::connect_with_auth_and_headers(
                url,
                token,
                headers.as_deref(),
            )
            .map_err(|e| e.to_string())?;
            Ok(McpClient::Http(client))
        }
        _ => {
            let command = value
                .get("command")
                .or_else(|| value.get("cmd"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if command.is_empty() {
                return Err("missing command (command/cmd)".to_string());
            }
            let args: Vec<String> = value
                .get("args")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let args_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let env = parse_env(value);
            let cwd = value
                .get("cwd")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(Path::new);
            let client =
                anima_mcp::McpStdioClient::spawn_with_cwd(command, &args_refs, env.as_deref(), cwd)
                    .map_err(|e| e.to_string())?;
            Ok(McpClient::Stdio(client))
        }
    }
}

fn parse_env(value: &serde_json::Value) -> Option<Vec<(String, String)>> {
    parse_string_pairs(value, "env")
}

fn parse_string_pairs(value: &serde_json::Value, key: &str) -> Option<Vec<(String, String)>> {
    if let Some(obj) = value.get(key).and_then(|v| v.as_object()) {
        let mut out = Vec::new();
        for (k, val) in obj {
            if let Some(s) = val.as_str() {
                out.push((k.clone(), s.to_string()));
            }
        }
        if out.is_empty() {
            None
        } else {
            Some(out)
        }
    } else if let Some(arr) = value.get(key).and_then(|v| v.as_array()) {
        let mut out = Vec::new();
        for item in arr {
            if let Some(pair) = item.as_array() {
                if pair.len() == 2 {
                    if let (Some(k), Some(val)) = (pair[0].as_str(), pair[1].as_str()) {
                        out.push((k.to_string(), val.to_string()));
                    }
                }
            } else if let Some(obj) = item.as_object() {
                for (k, val) in obj {
                    if let Some(s) = val.as_str() {
                        out.push((k.clone(), s.to_string()));
                    }
                }
            }
        }
        if out.is_empty() {
            None
        } else {
            Some(out)
        }
    } else {
        None
    }
}

/// The process-wide Tokio runtime every background chat turn runs on.
///
/// A multi-thread runtime is a whole reactor (worker threads, I/O driver,
/// timer wheel); building one per `chat.send` turn made every message pay
/// for it twice (create + tear down). One lazily built runtime is shared by
/// all turns; `block_on` is callable from many threads at once.
fn chat_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("daemon chat runtime")
    })
}

/// Maximum number of chat turns generating at once. Further sends queue as
/// async tasks instead of creating an OS thread each or blocking the RPC
/// handler waiting for a worker slot.
const CHAT_MAX_CONCURRENT_TURNS: usize = 4;
static CHAT_TURNS: std::sync::LazyLock<tokio::sync::Semaphore> =
    std::sync::LazyLock::new(|| tokio::sync::Semaphore::const_new(CHAT_MAX_CONCURRENT_TURNS));

#[cfg(test)]
pub(super) static CHAT_TURN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(super) fn lock_chat_turns() -> std::sync::MutexGuard<'static, ()> {
    CHAT_TURN_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn stmm_clamp_i64(value: Option<&serde_json::Value>) -> i64 {
    match value {
        Some(v) => {
            if let Some(n) = v.as_i64() {
                n
            } else if let Some(n) = v.as_u64() {
                n.min(i64::MAX as u64) as i64
            } else {
                0
            }
        }
        None => 0,
    }
}

struct ResolvedRpcProvider {
    provider_id: String,
    config: anima_llm::ProviderConfig,
    model: String,
}

/// Resolve an enabled provider + config + model for non-chat daemon RPCs
/// (`llm.complete`, `vision.describe`, `dating_sim.generate_narrative`,
/// `stmm.rebuild`, `stmm.rebuild_today`, `stmm.ensure_yesterday`, and
/// `retrieval.search` embeddings).
///
/// Precedence: explicit RPC hint > `chat-provider` settings > env / first
/// enabled row. Composite `providerId:instanceId` keys are parsed with
/// [`crate::core::split_instance_key`] and resolved via
/// [`crate::core::lookup_instance`]. Disabled rows are rejected with a
/// sanitized error instead of being invoked; missing explicit named instances
/// also fail closed.
fn resolve_enabled_provider_for_rpc(
    core: &CoreService,
    verb: &str,
    explicit_provider_id: Option<&str>,
    explicit_model: Option<&str>,
) -> Result<Option<ResolvedRpcProvider>, String> {
    let mut requested = explicit_provider_id.unwrap_or("").trim().to_string();
    let mut model = explicit_model.unwrap_or("").trim().to_string();

    if requested.is_empty() {
        if let Ok(selection) = core.chat_provider_selection() {
            requested = selection.active_provider.trim().to_string();
            if model.is_empty() {
                model = selection.active_model.trim().to_string();
            }
        }
    }

    if requested.is_empty() {
        let rows = core.provider_rows().unwrap_or_default();
        return Ok(
            anima_core::providers::resolve_provider(|k| std::env::var(k).ok(), &rows).map(|res| {
                let resolved_model = if model.is_empty() { res.model } else { model };
                ResolvedRpcProvider {
                    provider_id: res.id,
                    config: res.config,
                    model: resolved_model,
                }
            }),
        );
    }

    let (base_id, instance_id) = crate::core::split_instance_key(&requested, None);
    if base_id.is_empty() {
        return Err(crate::core::sanitize_provider_error(&format!(
            "{verb}: invalid provider `{requested}`"
        )));
    }

    let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
    let repo = anima_store::ProviderRepo::new(db);
    let row = crate::core::lookup_instance(&repo, &base_id, instance_id.as_deref())
        .map_err(|e| crate::core::sanitize_provider_error(&format!("{verb}: {e}")))?;

    match row {
        Some(row) => {
            if !row.enabled {
                return Err(crate::core::sanitize_provider_error(&format!(
                    "{verb}: provider `{requested}` is disabled"
                )));
            }
            let config: anima_llm::ProviderConfig =
                serde_json::from_value(row.config).unwrap_or_default();
            if model.is_empty() {
                model = config.model.clone().unwrap_or_default();
            }
            Ok(Some(ResolvedRpcProvider {
                provider_id: row.id,
                config,
                model,
            }))
        }
        None => {
            if instance_id.is_some() {
                return Err(crate::core::sanitize_provider_error(&format!(
                    "{verb}: provider instance `{requested}` not found"
                )));
            }
            // No stored row for a bare provider id (e.g. test-registered mock
            // client or env-only provider): pass base id with default config.
            Ok(Some(ResolvedRpcProvider {
                provider_id: base_id,
                config: anima_llm::ProviderConfig::default(),
                model,
            }))
        }
    }
}

/// Lexical-only fallback embedder used by `retrieval.search` when no enabled
/// embedding-capable provider is configured, so `MemoryRetrieval` runs pure
/// lexical ranking over SQLite without network calls or warning spam.
struct LexicalOnlyEmbedder;

impl anima_core::memory::embedding::Embedder for LexicalOnlyEmbedder {
    fn embed<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _texts: &'life1 [String],
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<Vec<Vec<f32>>, anima_core::memory::embedding::EmbeddingError>,
                > + Send
                + 'async_trait,
        >,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(Vec::new()) })
    }
}

fn retrieval_embedder_for_rpc(
    core: &CoreService,
) -> Arc<dyn anima_core::memory::embedding::Embedder> {
    if let Ok(Some(resolved)) =
        resolve_enabled_provider_for_rpc(core, "retrieval.search", None, None)
    {
        if let Ok(client) = anima_core::memory::embedding::EmbeddingClient::from_provider_config(
            &resolved.config,
            "",
        ) {
            return Arc::new(client);
        }
    }
    Arc::new(LexicalOnlyEmbedder)
}

/// Hard cap on one scope id (`character_id`/`universe_id`) from a client.
const STMM_SCOPE_MAX_CHARS: usize = 128;

/// One optional scope dimension from an RPC value (both spellings, trimmed;
/// `None` when absent/empty). Mirrors `sessions.universe.set`.
fn stmm_scope_field(value: &serde_json::Value, snake: &str, camel: &str) -> Option<String> {
    value
        .get(snake)
        .or_else(|| value.get(camel))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Parse the optional `character_id`/`universe_id` scope on `stmm.list`,
/// `stmm.rebuild`, `stmm.rebuild_today`, and `stmm.ensure_yesterday`
/// (R-047). Absent = all-`None` scope (legacy/global). Scope ids are
/// capped at [`STMM_SCOPE_MAX_CHARS`] chars, matching `set_session_universe`.
fn stmm_scope(value: &serde_json::Value) -> Result<anima_store::SummaryScope, String> {
    let scope = anima_store::SummaryScope {
        character_id: stmm_scope_field(value, "character_id", "characterId"),
        universe_id: stmm_scope_field(value, "universe_id", "universeId"),
    };
    if scope
        .character_id
        .as_deref()
        .is_some_and(|s| s.chars().count() > STMM_SCOPE_MAX_CHARS)
    {
        return Err("invalid character_id".to_string());
    }
    if scope
        .universe_id
        .as_deref()
        .is_some_and(|s| s.chars().count() > STMM_SCOPE_MAX_CHARS)
    {
        return Err("invalid universe_id".to_string());
    }
    Ok(scope)
}
/// Opaque settings objects that Vue keeps as `{}` rather than `null`.
/// Kept here so `settings.rs` stays owned by the provider-selection lane.
const SETTINGS_OBJECT_FIELDS: &[&str] = &[
    "speechProviderSettings",
    "transcriptionProviderSettings",
    "activeAdvanced",
];

/// Normalize JSON-object settings fields for partial writes and reads.
///
/// `serde_json::Value` deserializes an omitted field as `null`; the Vue stores
/// default those opaque maps to `{}`. Normalizing at the gateway boundary keeps
/// first reads, partial writes and post-write reads consistent without changing
/// the shared core settings type.
fn normalize_settings_shape(section: &str, mut settings: serde_json::Value) -> serde_json::Value {
    if !matches!(section, "hearing" | "vision") {
        return settings;
    }
    let Some(map) = settings.as_object_mut() else {
        return settings;
    };
    for field in SETTINGS_OBJECT_FIELDS {
        if map.get(*field).is_none_or(|v| v.is_null()) {
            map.insert(
                (*field).to_string(),
                serde_json::Value::Object(serde_json::Map::new()),
            );
        }
    }
    settings
}

/// Commit a validated batch in one SQLite transaction. A failure anywhere in
/// the batch rolls back every row, so retrying a rejected upsert cannot leave
/// a half-written day behind.
fn with_summary_transaction(
    db: anima_store::Database,
    summaries: &[anima_store::StoredSummary],
) -> Result<(), String> {
    db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        for summary in summaries {
            conn.execute(
                "insert into summaries (id, day, content, source_session_ids, token_estimate, created_at, character_id, universe_id)
                 values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 on conflict(id) do update set day = excluded.day, content = excluded.content,
                 source_session_ids = excluded.source_session_ids,
                 token_estimate = excluded.token_estimate, created_at = excluded.created_at,
                 character_id = excluded.character_id, universe_id = excluded.universe_id",
                anima_store::params![
                    summary.id,
                    summary.day,
                    summary.content,
                    serde_json::to_string(&summary.source_session_ids)?,
                    summary.token_estimate,
                    summary.created_at,
                    summary.character_id,
                    summary.universe_id,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    })
    .map_err(|e| e.to_string())
}

/// A keyset cursor for newest-first list RPCs: `(updated_at, rowid)` of the
/// last row already returned. A plain number is the legacy offset cursor and
/// is kept working for older clients.
enum ListCursor {
    Keyset(i64, i64),
    Offset(usize),
}

fn list_cursor(value: &serde_json::Value) -> ListCursor {
    match value.get("cursor") {
        Some(v) => {
            let i64_field = |object: &serde_json::Value, names: &[&str]| {
                names
                    .iter()
                    .find_map(|name| object.get(*name))
                    .and_then(|v| v.as_i64())
            };
            match (
                i64_field(v, &["updatedAt", "updated_at"]),
                i64_field(v, &["rowId", "rowid"]),
            ) {
                (Some(updated_at), Some(rowid)) => ListCursor::Keyset(updated_at, rowid),
                _ => ListCursor::Offset(
                    v.as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .unwrap_or(0),
                ),
            }
        }
        None => ListCursor::Offset(0),
    }
}

/// Return the keyset cursor of the last row in `rows`, if any.
fn list_next_cursor<T>(rows: &[(T, i64, i64)]) -> Option<serde_json::Value> {
    rows.last().map(
        |(_, updated_at, rowid)| serde_json::json!({ "updatedAt": updated_at, "rowId": rowid }),
    )
}

fn stmm_upsert_block(value: &serde_json::Value) -> Result<anima_store::StoredSummary, String> {
    let id = value
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if id.is_empty() {
        return Err("missing id".to_string());
    }
    if id.len() > STMM_UPSERT_MAX_ID_BYTES {
        return Err(format!(
            "id exceeds cap of {} bytes",
            STMM_UPSERT_MAX_ID_BYTES
        ));
    }

    let day = value
        .get("day")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if day.len() != 10
        || day.chars().nth(4) != Some('-')
        || day.chars().nth(7) != Some('-')
        || !day
            .chars()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return Err("invalid day format, expected YYYY-MM-DD".to_string());
    }

    let content = value
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if content.trim().is_empty() {
        return Err("missing content".to_string());
    }
    if content.len() > STMM_UPSERT_MAX_CONTENT_BYTES {
        return Err(format!(
            "content exceeds cap of {} bytes",
            STMM_UPSERT_MAX_CONTENT_BYTES
        ));
    }

    let token_estimate = stmm_clamp_i64(value.get("tokenEstimate")).max(0);

    let source_session_ids: Vec<String> = value
        .get("sourceSessionIds")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .take(STMM_UPSERT_MAX_SOURCE_SESSION_IDS)
                .collect()
        })
        .unwrap_or_default();

    let created_at = stmm_clamp_i64(value.get("createdAt"));

    // R-047: per-block scope (both spellings, trimmed). Absent = NULL
    // (legacy/global). Over-long ids are rejected like the other bounds.
    let character_id = stmm_scope_field(value, "character_id", "characterId");
    if character_id
        .as_deref()
        .is_some_and(|s| s.chars().count() > STMM_SCOPE_MAX_CHARS)
    {
        return Err("invalid character_id".to_string());
    }
    let universe_id = stmm_scope_field(value, "universe_id", "universeId");
    if universe_id
        .as_deref()
        .is_some_and(|s| s.chars().count() > STMM_SCOPE_MAX_CHARS)
    {
        return Err("invalid universe_id".to_string());
    }

    Ok(anima_store::StoredSummary {
        id,
        day,
        content,
        token_estimate,
        source_session_ids,
        created_at,
        character_id,
        universe_id,
    })
}

fn rpc_limit(value: &serde_json::Value, default: usize) -> usize {
    value
        .get("limit")
        .and_then(|v| v.as_u64())
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(default)
        .clamp(1, RPC_MAX_LIMIT)
}

fn limit_i64(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

/// Fork a session by copying its first `at_index` messages into a new session.
///
/// Everything happens in one SQLite transaction, so a failure leaves neither a
/// new session nor a partial message prefix behind. Copied messages keep their
/// role/content/timestamp/metadata but get fresh ids; the new session inherits
/// the source title and metadata (which carries `universeId`). A missing source
/// is an error rather than an empty fork.
fn fork_session(
    db: &anima_store::Database,
    source_id: &str,
    at_index: usize,
) -> Result<String, String> {
    db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        let mut source = conn.prepare("select title, metadata from sessions where id = ?1")?;
        let found = source
            .query_map(anima_store::params![source_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let Some((title, metadata)) = found.into_iter().next() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("unknown session: {source_id}"),
            )
            .into());
        };
        drop(source);

        let new_id = uuid_v4();
        let ts = crate::audit::now_ms() as i64;
        conn.execute(
            "insert into sessions (id, title, created_at, updated_at, metadata)
             values (?1, ?2, ?3, ?4, ?5)",
            anima_store::params![new_id, title, ts, ts, metadata],
        )?;

        let mut rows = conn.prepare(
            "select role, content, created_at, metadata from messages
             where session_id = ?1 order by created_at asc, rowid asc limit ?2",
        )?;
        let copied = rows
            .query_map(
                anima_store::params![source_id, limit_i64(at_index)],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(rows);

        for (role, content, created_at, metadata) in copied {
            conn.execute(
                "insert into messages (id, session_id, role, content, created_at, metadata)
                 values (?1, ?2, ?3, ?4, ?5, ?6)",
                anima_store::params![uuid_v4(), new_id, role, content, created_at, metadata],
            )?;
        }
        tx.commit()?;
        Ok(new_id)
    })
    .map_err(|e| e.to_string())
}

/// Set only the `universeId` key in a session's metadata blob, preserving
/// every other key, then retag this session's universe-scoped artifacts
/// (`journal_entries`, `summaries`, `echo_chips`) from the session's
/// previous universe to the new one — the daemon counterpart of the TS
/// `migrateSessionUniverse` artifact rewrite (T3-5b :56). Validation
/// happens before any write so a bad universe id or an unknown session
/// leaves the stored metadata untouched; the metadata write and the
/// retagging are one transaction, mirroring [`fork_session`], so a
/// failure anywhere rolls every write back. A session with no previous
/// `universeId` has nothing to retag from and moves no rows; artifacts
/// in other universes and NULL-scoped (global) rows are untouched, and
/// re-running with the same universe is a no-op.
fn set_session_universe(
    db: &anima_store::Database,
    session_id: &str,
    universe_id: &str,
) -> Result<(), String> {
    const MAX_UNIVERSE_ID_LEN: usize = 128;
    let universe_id = universe_id.trim();
    if universe_id.is_empty() || universe_id.chars().count() > MAX_UNIVERSE_ID_LEN {
        return Err("invalid universe_id".to_string());
    }
    db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        let mut source = conn.prepare("select metadata from sessions where id = ?1")?;
        let found = source
            .query_map(anima_store::params![session_id], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let Some(metadata) = found.into_iter().next() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("unknown session: {session_id}"),
            )
            .into());
        };
        drop(source);

        let mut value: serde_json::Value = serde_json::from_str(&metadata)?;
        if !value.is_object() {
            // Never coerce malformed stored metadata to {}: that would discard
            // whatever was there before the universe-id write.
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "session metadata is not an object",
            )
            .into());
        }
        let previous_universe_id = value
            .get("universeId")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        value
            .as_object_mut()
            .expect("metadata coerced to object above")
            .insert(
                "universeId".to_string(),
                serde_json::Value::String(universe_id.to_string()),
            );
        conn.execute(
            "update sessions set metadata = ?1, updated_at = ?2 where id = ?3",
            anima_store::params![
                serde_json::to_string(&value)?,
                crate::audit::now_ms() as i64,
                session_id
            ],
        )?;
        if let Some(previous) = &previous_universe_id {
            anima_store::retag_universe(conn, previous, universe_id)?;
        }
        tx.commit()?;
        Ok(())
    })
    .map_err(|e| e.to_string())
}

/// Set only the `characterId` key in a session's metadata blob, preserving
/// every other key. Validation happens before any write so a bad character
/// id or an unknown session leaves the stored metadata untouched; the
/// read-modify-write is one transaction, mirroring [`set_session_universe`].
/// Only the metadata column is touched — the message body is not rewritten
/// and the session is not re-keyed; sibling artifacts are not retagged.
fn set_session_character(
    db: &anima_store::Database,
    session_id: &str,
    character_id: &str,
) -> Result<(), String> {
    const MAX_CHARACTER_ID_LEN: usize = 128;
    let character_id = character_id.trim();
    if character_id.is_empty() || character_id.chars().count() > MAX_CHARACTER_ID_LEN {
        return Err("invalid character_id".to_string());
    }
    db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        let mut source = conn.prepare("select metadata from sessions where id = ?1")?;
        let found = source
            .query_map(anima_store::params![session_id], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let Some(metadata) = found.into_iter().next() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("unknown session: {session_id}"),
            )
            .into());
        };
        drop(source);

        let mut value: serde_json::Value = serde_json::from_str(&metadata)?;
        if !value.is_object() {
            // Never coerce malformed stored metadata to {}: that would discard
            // whatever was there before the character-id write.
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "session metadata is not an object",
            )
            .into());
        }
        value
            .as_object_mut()
            .expect("metadata coerced to object above")
            .insert(
                "characterId".to_string(),
                serde_json::Value::String(character_id.to_string()),
            );
        conn.execute(
            "update sessions set metadata = ?1, updated_at = ?2 where id = ?3",
            anima_store::params![
                serde_json::to_string(&value)?,
                crate::audit::now_ms() as i64,
                session_id
            ],
        )?;
        tx.commit()?;
        Ok(())
    })
    .map_err(|e| e.to_string())
}

/// Active session id stored in the `settings/chat` blob.
///
/// NOTICE: `ChatSettings` is a typed section, so `core.settings_get` would drop
/// a key it does not declare. Read the same blob directly so the choice can
/// live beside the existing chat settings without a new section or wire type.
fn stored_active_session_id(core: &CoreService) -> Result<Option<String>, String> {
    let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
    let blob: Option<serde_json::Value> = anima_store::SettingsRepo::new(db)
        .get("settings/chat")
        .map_err(|e| e.to_string())?;
    Ok(blob
        .as_ref()
        .and_then(|value| value.get("activeSessionId"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string))
}

/// Keep the `settings/chat` blob's `activeSessionId` in sync with the choice.
///
/// NOTICE: this writes the raw blob in one read-modify-write. The typed
/// `settings.set` path deserializes into `ChatSettings`, which does not declare
/// `activeSessionId` (or any future client-only key), so a typed round-trip
/// would silently drop every undeclared key. A single raw write preserves them
/// and emits no premature `SettingsChanged` event for a half-applied value.
fn persist_active_session_id(core: &CoreService, session_id: &str) -> Result<(), String> {
    let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
    let repo = anima_store::SettingsRepo::new(db);
    let mut blob: serde_json::Value = repo
        .get("settings/chat")
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| serde_json::json!({}));
    let map = blob
        .as_object_mut()
        .ok_or_else(|| "invalid chat settings".to_string())?;
    map.insert(
        "activeSessionId".to_string(),
        serde_json::Value::String(session_id.to_string()),
    );
    repo.set("settings/chat", &blob).map_err(|e| e.to_string())
}

/// Resolve the active session, mirroring the Vue recovery bridge: an absent or
/// orphaned stored id heals to the session with the most messages (ties break
/// on `updated_at`). With no sessions at all there is nothing to activate.
fn resolve_active_session(core: &CoreService) -> Result<String, String> {
    let db = core.db().ok_or_else(|| "core unavailable".to_string())?;
    let sessions = anima_store::SessionRepo::new(db.clone());
    let messages = anima_store::MessageRepo::new(db);
    if let Some(id) = stored_active_session_id(core)? {
        if sessions.get(&id).map_err(|e| e.to_string())?.is_some() {
            return Ok(id);
        }
    }
    let mut best: Option<(String, usize, i64)> = None;
    for session in sessions.list().map_err(|e| e.to_string())? {
        let count = messages.list(&session.id).map_err(|e| e.to_string())?.len();
        if best
            .as_ref()
            .is_none_or(|(_, c, u)| (count, session.updated_at) > (*c, *u))
        {
            best = Some((session.id, count, session.updated_at));
        }
    }
    best.map(|(id, _, _)| id)
        .ok_or_else(|| "no sessions available".to_string())
}

/// Domains accepted from clients for a vault archive. `backgrounds` is
/// deliberately excluded: backgrounds are Flutter client-local state with no
/// daemon store, so accepting the domain could only produce a silently empty
/// archive. `providers` is also excluded: its rows carry API credentials
/// that must not cross the gateway wire (the read-only `vault.status` only
/// reports byte counts).
const VAULT_ARCHIVE_DOMAINS: [&str; 3] = ["characters", "chats", "memory"];
/// Upper bound on a vault archive's base64 text, including the RPC envelope.
/// Both directions share the channel's single-frame limit: a larger reply
/// cannot be written to the socket, so the daemon must reject the request
/// instead of building a reply that dies at the transport boundary.
const VAULT_ARCHIVE_FRAME_LIMIT_BYTES: u64 = anima_channel::ws::MAX_WS_PAYLOAD_BYTES;
/// Base64 expands by 4/3; leave room for the JSON envelope so the encoded
/// archive plus its wrapper still fit in one WebSocket frame.
const VAULT_ARCHIVE_ENVELOPE_BYTES: u64 = 8192;
/// Upper bound on the decoded size of a client-supplied vault archive. Bounds
/// both the base64 allocation and ZIP parsing done on the RPC thread, and
/// matches the size of an archive that can be returned on this channel.
const VAULT_ARCHIVE_MAX_BYTES: u64 =
    ((VAULT_ARCHIVE_FRAME_LIMIT_BYTES - VAULT_ARCHIVE_ENVELOPE_BYTES) * 3) / 4;

/// Validate and normalize a client domain list, rejecting unknown and
/// credential-bearing domains rather than silently dropping them.
fn vault_archive_selection(
    domains: &[String],
) -> Result<anima_core::vault::VaultSelection, String> {
    for domain in domains {
        if !VAULT_ARCHIVE_DOMAINS.contains(&domain.as_str()) {
            return Err(format!("unsupported vault archive domain: {domain}"));
        }
    }
    if domains.is_empty() {
        return Err("empty vault archive domains".to_string());
    }
    let refs: Vec<&str> = domains.iter().map(String::as_str).collect();
    Ok(anima_core::vault::VaultSelection::parse(&refs))
}

/// Decode a base64 vault archive with a hard size cap; reject padding tricks
/// and malformed input before handing bytes to ZIP parsing.
fn vault_archive_bytes(archive: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    let encoded = archive.trim();
    if encoded.is_empty() {
        return Err("missing archive".to_string());
    }
    // base64 expands by 4/3; cap before allocating the decoded buffer.
    let max_encoded = VAULT_ARCHIVE_MAX_BYTES.saturating_mul(4) / 3 + 4;
    if encoded.len() as u64 > max_encoded {
        return Err(format!(
            "archive exceeds the {} byte limit",
            VAULT_ARCHIVE_MAX_BYTES
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "invalid base64 archive".to_string())?;
    if bytes.len() as u64 > VAULT_ARCHIVE_MAX_BYTES {
        return Err(format!(
            "archive exceeds the {} byte limit",
            VAULT_ARCHIVE_MAX_BYTES
        ));
    }
    Ok(bytes)
}

/// Serialize a vault archive reply only when the whole RPC frame fits the
/// channel limit. Returns a typed, user-safe error otherwise; callers must
/// never hand an over-limit frame to the transport.
fn vault_archive_reply(value: &serde_json::Value) -> Result<serde_json::Value, String> {
    let serialized = serde_json::to_string(value).map_err(|e| e.to_string())?;
    if serialized.len() as u64 > VAULT_ARCHIVE_FRAME_LIMIT_BYTES {
        return Err(format!(
            "vault archive exceeds the {} byte transport limit; narrow the archive domains",
            VAULT_ARCHIVE_FRAME_LIMIT_BYTES
        ));
    }
    Ok(value.clone())
}

/// Per-profile media directory used by `scrub_session_media` for extracted
/// assets and pre-scrub backups (mirrors the SQLite parent directory).
fn profile_media_dir(db: &anima_store::Database) -> Option<PathBuf> {
    db.with_connection(|conn| Ok(conn.path().map(PathBuf::from)))
        .ok()
        .flatten()
        .and_then(|path| path.parent().map(Path::to_path_buf))
}

const DEFAULT_HOSTNAME_PLACEHOLDER: &str = "127.0.0.1";

/// Copy `source` into the daemon-owned config path (atomic), preserving
/// everything including `tlsConfig`. Returns the source path on success.
fn adopt(source: &Path, dest: &Path) -> io::Result<PathBuf> {
    adopt_with(source, dest, |_| {})
}

/// `before_rename` lets tests inspect the temp file while it still holds the
/// token (production passes a no-op).
fn adopt_with(
    source: &Path,
    dest: &Path,
    before_rename: impl FnOnce(&Path),
) -> io::Result<PathBuf> {
    let raw = fs::read_to_string(source)?;
    // Basic validity check: it must parse as a JSON object. We deliberately
    // do not require a token here — load_or_heal decides freshness.
    let value: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if !value.is_object() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "adoptable config is not a JSON object",
        ));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dest.with_extension("json.tmp");
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // mode(0o600) only applies at creation; a pre-existing 0644 tmp
        // would otherwise be written and renamed with world-readable data.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(raw.as_bytes())?;
    }
    #[cfg(not(unix))]
    {
        fs::write(&tmp, raw)?;
    }
    before_rename(&tmp);
    fs::rename(&tmp, dest)?;
    Ok(source.to_path_buf())
}

/// Scan for the Electrobun/Electron desktop app's gateway config
/// (`<userData>/server-channel-config.json`) and return the newest match by
/// modification time. Best-effort: directories that fail to read are skipped.
fn find_adoptable() -> Option<PathBuf> {
    let config_home = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        });

    let mut best: Option<(PathBuf, std::time::SystemTime)> = None;
    let matches = match fs::read_dir(&config_home) {
        Ok(entries) => entries,
        Err(_) => return None,
    };
    for entry in matches.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("ai.moeru.airi") {
            continue;
        }
        let candidate = entry.path().join("server-channel-config.json");
        if let Ok(meta) = fs::metadata(&candidate) {
            let modified = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            match &best {
                Some((_, current)) if *current >= modified => {}
                _ => best = Some((candidate, modified)),
            }
        }
    }
    best.map(|(path, _)| path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_archive_selection_rejects_backgrounds_explicitly() {
        let err = vault_archive_selection(&["backgrounds".to_string()])
            .expect_err("backgrounds must be rejected, not silently archived empty");
        assert_eq!(err, "unsupported vault archive domain: backgrounds");
        // Mixed selections are rejected too: never drop the domain silently.
        let err = vault_archive_selection(&["chats".to_string(), "backgrounds".to_string()])
            .expect_err("mixed selection with backgrounds must be rejected");
        assert_eq!(err, "unsupported vault archive domain: backgrounds");
        let ok = vault_archive_selection(&["chats".to_string(), "memory".to_string()])
            .expect("supported domains parse");
        assert!(ok.chats && ok.memory && !ok.characters && !ok.providers);
    }

    /// Replay persisted messages via the live paged read (the `chat.history`
    /// handler surface), uncapped so assertions see the whole session.
    fn history_rows(core: &CoreService, session_id: &str) -> Vec<anima_store::StoredMessage> {
        let db = core.db().expect("core db handle");
        anima_store::MessageRepo::new(db)
            .list_page(session_id, usize::MAX, None)
            .expect("message list")
            .into_iter()
            .map(|(m, _)| m)
            .collect()
    }

    fn test_gateway(dir: PathBuf, cert_dir: PathBuf) -> Gateway {
        Gateway {
            config_path: dir.join(CONFIG_FILE),
            cert_dir,
            port_override: Some(0),
            // Never the real data directory: these tests run concurrently and
            // must not contend on the user's `airi.sqlite` (a locked store
            // would make an unrelated test see "store unavailable").
            core: CoreService::open(Some(dir.join("core"))),
            publisher: EventPublisher::new(anima_channel::EventBus::with_defaults()),
            acp_registry: Arc::new(anima_acp::AcpClientRegistry::new()),
            inner: Mutex::new(Inner {
                hostname: DEFAULT_HOSTNAME_PLACEHOLDER.to_string(),
                auth_token: String::new(),
                tls_flag: false,
                bound_tls: false,
                bound: false,
                last_error: None,
                adopted_from: None,
                server: None,
                last_attempt: Instant::now() - RETRY_INTERVAL,
            }),
        }
    }

    fn fresh_gateway() -> (Gateway, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("server-channel");
        let gateway = test_gateway(dir.clone(), dir.join(CERTS_DIR));
        // Bind a freshly healed config (fail-closed: `allow_actions: None`).
        // Tests that need mutating verbs opt in via `allow_actions = Some(true)`.
        let config = ChannelConfig::healed();
        fs::create_dir_all(&dir).unwrap();
        let json = serde_json::to_string_pretty(&config).unwrap();
        fs::write(&gateway.config_path, json).unwrap();
        gateway.bind_once(&config);
        (gateway, tmp)
    }

    fn get_json(gateway: &Gateway) -> serde_json::Value {
        serde_json::from_str(&gateway.handle(&GatewayRequest::Get)).unwrap()
    }

    /// Test-only alias that includes the gateway's own config path, which
    /// gates the mutating verbs (see `require_actions`).
    fn handlers(gateway: &Gateway) -> anima_channel::RendererHandlers {
        Gateway::renderer_handlers(
            &gateway.core,
            &gateway.publisher(),
            &gateway.acp_registry,
            &gateway.config_path,
            &gateway.inner.lock().unwrap().hostname.clone(),
        )
    }

    /// Like `handlers`, but with an explicit effective hostname (for LAN
    /// gate tests). Does not consult the gateway's bound state.
    fn handlers_with_hostname(
        gateway: &Gateway,
        hostname: &str,
    ) -> anima_channel::RendererHandlers {
        Gateway::renderer_handlers(
            &gateway.core,
            &gateway.publisher(),
            &gateway.acp_registry,
            &gateway.config_path,
            hostname,
        )
    }

    /// Write `config.json` so the `allowActions` gate permits mutating verbs.
    fn enable_actions(gateway: &Gateway) {
        enable_actions_with_remote(gateway, None);
    }

    /// Write `config.json` with a chosen `allowRemoteActions` value. `None`
    /// omits the key entirely (the fail-closed default for non-loopback).
    fn enable_actions_with_remote(gateway: &Gateway, remote: Option<serde_json::Value>) {
        let mut value = serde_json::to_value(ChannelConfig::healed()).unwrap();
        value["allowActions"] = serde_json::json!(true);
        match remote {
            Some(remote) => {
                value["allowRemoteActions"] = remote;
            }
            None => {
                value.as_object_mut().unwrap().remove("allowRemoteActions");
            }
        }
        fs::create_dir_all(gateway.config_path.parent().unwrap()).unwrap();
        fs::write(
            &gateway.config_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();
    }

    /// Gateway with an isolated on-disk core, for tests that write data.
    fn isolated_gateway() -> (Gateway, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("server-channel");
        let gateway = Gateway {
            config_path: dir.join(CONFIG_FILE),
            cert_dir: dir.join(CERTS_DIR),
            port_override: Some(0),
            core: CoreService::open(Some(tmp.path().to_path_buf())),
            publisher: EventPublisher::new(anima_channel::EventBus::with_defaults()),
            acp_registry: Arc::new(anima_acp::AcpClientRegistry::new()),
            inner: Mutex::new(Inner {
                hostname: DEFAULT_HOSTNAME_PLACEHOLDER.to_string(),
                auth_token: String::new(),
                tls_flag: false,
                bound_tls: false,
                bound: false,
                last_error: None,
                adopted_from: None,
                server: None,
                last_attempt: Instant::now() - RETRY_INTERVAL,
            }),
        };
        let config = ChannelConfig::healed(); // fail-closed: no `allow_actions`
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &gateway.config_path,
            serde_json::to_string_pretty(&config).unwrap(),
        )
        .unwrap();
        gateway.bind_once(&config);
        (gateway, tmp)
    }

    #[tokio::test]
    async fn recv_chat_event_recovers_from_lagged_receiver() {
        // Capacity 2, six sends: a plain `recv().await` returns `Err(Lagged)`
        // first. The pump must treat that as "missed events", not end-of-stream.
        let (tx, mut rx) = tokio::sync::broadcast::channel::<anima_core::chat::ChatEvent>(2);
        for i in 0..6 {
            let _ = tx.send(anima_core::chat::ChatEvent::Delta {
                session: "s".into(),
                message: format!("m{i}"),
                delta: "x".into(),
            });
        }
        let first = recv_chat_event(&mut rx)
            .await
            .expect("Lagged must not end the pump");
        assert!(matches!(first, anima_core::chat::ChatEvent::Delta { .. }));
        assert!(
            recv_chat_event(&mut rx).await.is_some(),
            "pump must keep draining after a Lagged error"
        );
    }

    #[test]
    fn chat_send_bounds_concurrent_generations() {
        let _turn_guard = lock_chat_turns();
        use anima_llm::{ChatChunk, ChatRequest, ChatStream, ModelInfo};
        use async_trait::async_trait;
        use futures_util::stream;
        use std::sync::atomic::{AtomicUsize, Ordering};

        /// Records peak live `stream()` calls; each arrival releases the
        /// waiting test so queued turns cannot outlive the fixture.
        struct CountingMock {
            live: Arc<AtomicUsize>,
            peak: Arc<AtomicUsize>,
            arrived: std::sync::mpsc::Sender<()>,
        }
        #[async_trait]
        impl anima_llm::ChatProvider for CountingMock {
            fn id(&self) -> &str {
                "concurrency-cap"
            }
            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(&self, _req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
                let now = self.live.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(now, Ordering::SeqCst);
                let _ = self.arrived.send(());
                tokio::time::sleep(Duration::from_millis(10)).await;
                self.live.fetch_sub(1, Ordering::SeqCst);
                Ok(Box::pin(stream::iter(vec![Ok(ChatChunk::finish("stop"))])))
            }
        }

        let (gateway, _tmp) = isolated_gateway();
        let live = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
        let svc = gateway.core.chat_service().unwrap();
        svc.providers.lock().unwrap().insert(
            "concurrency-cap".to_string(),
            Arc::new(CountingMock {
                live: live.clone(),
                peak: peak.clone(),
                arrived: arrived_tx,
            }),
        );
        anima_store::ProviderRepo::new(gateway.core.db().unwrap())
            .upsert(&anima_store::StoredProvider {
                id: "concurrency-cap".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let send = handlers.get("chat.send").unwrap();
        let turns = CHAT_MAX_CONCURRENT_TURNS + 4;
        for i in 0..turns {
            let reply = send(
                "chat.send",
                &serde_json::json!({ "sessionId": format!("cap-{i}"), "content": "go" }),
            )
            .expect("chat.send must ack immediately even when turns are queued");
            assert_eq!(reply["accepted"], true);
        }
        // Wait for every generation to start; queued turns cannot outlive the
        // fixture (and its store) after this test returns.
        for _ in 0..turns {
            arrived_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("every acked turn must eventually generate");
        }
        for _ in 0..200 {
            if live.load(Ordering::SeqCst) == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        for _ in 0..500 {
            if CHAT_TURNS.available_permits() == CHAT_MAX_CONCURRENT_TURNS {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            CHAT_TURNS.available_permits(),
            CHAT_MAX_CONCURRENT_TURNS,
            "all bounded turns must release their permits"
        );
        assert!(
            peak.load(Ordering::SeqCst) <= CHAT_MAX_CONCURRENT_TURNS,
            "no more than {} generations may run at once",
            CHAT_MAX_CONCURRENT_TURNS
        );
    }

    #[test]
    fn chat_send_nth_turn_waits_for_a_slot() {
        let _turn_guard = lock_chat_turns();
        use anima_llm::{ChatChunk, ChatRequest, ChatStream, ModelInfo};
        use async_trait::async_trait;
        use futures_util::stream;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        /// First `CHAT_MAX_CONCURRENT_TURNS` streams park on `gate`; the
        /// arrivals channel records when `stream()` is actually entered.
        struct GatedMock {
            live: Arc<AtomicUsize>,
            arrived: std::sync::mpsc::Sender<()>,
            gate: Arc<tokio::sync::Semaphore>,
        }
        #[async_trait]
        impl anima_llm::ChatProvider for GatedMock {
            fn id(&self) -> &str {
                "backpressure-gate"
            }
            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(&self, _req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
                let _ = self.live.fetch_add(1, Ordering::SeqCst);
                let _ = self.arrived.send(());
                let _gate = self.gate.acquire().await.expect("gate never closed");
                tokio::time::sleep(Duration::from_millis(5)).await;
                self.live.fetch_sub(1, Ordering::SeqCst);
                Ok(Box::pin(stream::iter(vec![Ok(ChatChunk::finish("stop"))])))
            }
        }
        let (gateway, _tmp) = isolated_gateway();
        let live = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
        let svc = gateway.core.chat_service().unwrap();
        svc.providers.lock().unwrap().insert(
            "backpressure-gate".to_string(),
            Arc::new(GatedMock {
                live: live.clone(),
                arrived: arrived_tx,
                gate: gate.clone(),
            }),
        );
        anima_store::ProviderRepo::new(gateway.core.db().unwrap())
            .upsert(&anima_store::StoredProvider {
                id: "backpressure-gate".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let send = handlers.get("chat.send").unwrap();
        let turns = CHAT_MAX_CONCURRENT_TURNS + 1;
        for i in 0..turns {
            let reply = send(
                "chat.send",
                &serde_json::json!({ "sessionId": format!("gate-{i}"), "content": "go" }),
            )
            .expect("chat.send must ack even with turns queued");
            assert_eq!(reply["accepted"], true);
        }

        // Every slot holder has entered the provider; the Nth turn has not.
        for _ in 0..CHAT_MAX_CONCURRENT_TURNS {
            arrived_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("all slot holders must start generating");
        }
        assert_eq!(
            live.load(Ordering::SeqCst),
            CHAT_MAX_CONCURRENT_TURNS,
            "slot holders must stay parked until released"
        );
        assert!(
            arrived_rx.try_recv().is_err(),
            "the Nth turn must wait for a slot to free"
        );

        // Freeing a slot deterministically unblocks the queued turn.
        gate.add_permits(turns);
        arrived_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the Nth turn must start once a slot frees");
        for _ in 0..200 {
            if live.load(Ordering::SeqCst) == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(live.load(Ordering::SeqCst), 0, "all turns must finish");
    }

    #[test]
    fn chat_send_pumps_only_forward_their_own_session() {
        let _turn_guard = lock_chat_turns();
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use std::time::Duration;

        struct GatedMock {
            arrived: Arc<AtomicUsize>,
        }
        #[async_trait::async_trait]
        impl anima_llm::ChatProvider for GatedMock {
            fn id(&self) -> &str {
                "pump-session-gate"
            }
            async fn models(&self) -> Result<Vec<anima_llm::ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(
                &self,
                _req: anima_llm::ChatRequest,
            ) -> Result<anima_llm::ChatStream, anima_llm::LlmError> {
                self.arrived.fetch_add(1, Ordering::SeqCst);
                // Hold both streams at the gate until both pumps have
                // subscribed, so a cross-session leak is deterministic.
                while self.arrived.load(Ordering::SeqCst) < 2 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Ok(Box::pin(futures_util::stream::iter(vec![
                    Ok(anima_llm::ChatChunk::text("X")),
                    Ok(anima_llm::ChatChunk::finish("stop")),
                ])))
            }
        }

        let (gateway, _tmp) = isolated_gateway();
        let arrived = Arc::new(AtomicUsize::new(0));
        let svc = gateway.core.chat_service().unwrap();
        svc.providers.lock().unwrap().insert(
            "pump-session-gate".to_string(),
            Arc::new(GatedMock {
                arrived: arrived.clone(),
            }),
        );
        let db = gateway.core.db().unwrap();
        anima_store::ProviderRepo::new(db)
            .upsert(&anima_store::StoredProvider {
                id: "pump-session-gate".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        let lane = anima_channel::EventLane::new(gateway.publisher().bus().lane_capacity());
        lane.subscribe(anima_channel::EventTopic::ALL);
        gateway.publisher().bus().register_lane(&lane);

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let send = handlers.get("chat.send").unwrap();
        send(
            "chat.send",
            &serde_json::json!({ "sessionId": "A", "content": "a" }),
        )
        .unwrap();
        send(
            "chat.send",
            &serde_json::json!({ "sessionId": "B", "content": "b" }),
        )
        .unwrap();

        for _ in 0..200 {
            if arrived.load(Ordering::SeqCst) >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(arrived.load(Ordering::SeqCst), 2, "both streams must start");

        let mut a_deltas = 0usize;
        let mut b_deltas = 0usize;
        for _ in 0..100 {
            for event in lane.drain() {
                if let anima_channel::EventPayload::TokenDelta(d) = event.data {
                    if !d.final_ && d.delta == "X" {
                        if d.session_id == "A" {
                            a_deltas += 1;
                        }
                        if d.session_id == "B" {
                            b_deltas += 1;
                        }
                    }
                }
            }
            if a_deltas == 1 && b_deltas == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(a_deltas, 1, "A's pump must not relay B's delta");
        assert_eq!(b_deltas, 1, "B's pump must not relay A's delta");
    }

    #[test]
    fn cancelled_generation_does_not_leak_deltas() {
        let _turn_guard = lock_chat_turns();
        use anima_channel::wire::ChatCancelReply;
        use anima_types::ChatSendReply;
        use std::sync::{mpsc, Arc};
        use std::time::Duration;

        struct CancelThenLeakMock {
            arrived: mpsc::Sender<()>,
            gate: Arc<tokio::sync::Semaphore>,
        }
        #[async_trait::async_trait]
        impl anima_llm::ChatProvider for CancelThenLeakMock {
            fn id(&self) -> &str {
                "cancel-leak-gate"
            }
            async fn models(&self) -> Result<Vec<anima_llm::ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(
                &self,
                _req: anima_llm::ChatRequest,
            ) -> Result<anima_llm::ChatStream, anima_llm::LlmError> {
                // Capture the turn before signalling the test, which can
                // immediately cancel A and close its gate.
                let first_turn = !self.gate.is_closed();
                self.arrived.send(()).expect("test is waiting for the turn");
                if first_turn {
                    self.gate
                        .acquire()
                        .await
                        .expect_err("gate closed after cancellation");
                    Ok(Box::pin(futures_util::stream::iter(vec![
                        Ok(anima_llm::ChatChunk::text("A-LEAK")),
                        Ok(anima_llm::ChatChunk::finish("stop")),
                    ])))
                } else {
                    Ok(Box::pin(futures_util::stream::iter(vec![
                        Ok(anima_llm::ChatChunk::text("B-ONLY")),
                        Ok(anima_llm::ChatChunk::finish("stop")),
                    ])))
                }
            }
        }

        let (gateway, _tmp) = isolated_gateway();
        let (arrived, started) = mpsc::channel();
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let svc = gateway.core.chat_service().unwrap();
        svc.providers.lock().unwrap().insert(
            "cancel-leak-gate".to_string(),
            Arc::new(CancelThenLeakMock {
                arrived,
                gate: gate.clone(),
            }),
        );
        anima_store::ProviderRepo::new(gateway.core.db().unwrap())
            .upsert(&anima_store::StoredProvider {
                id: "cancel-leak-gate".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        let lane = anima_channel::EventLane::new(gateway.publisher().bus().lane_capacity());
        lane.subscribe(anima_channel::EventTopic::ALL);
        gateway.publisher().bus().register_lane(&lane);

        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let send = handlers.get("chat.send").unwrap();
        let cancel = handlers.get("chat.cancel").unwrap();

        let start_turn = |session: &str, content: &str| {
            let reply = send(
                "chat.send",
                &serde_json::json!({ "sessionId": session, "content": content }),
            )
            .expect("send turn");
            let ack: ChatSendReply = serde_json::from_value(reply).expect("chat.send ack");
            assert!(ack.accepted);
            assert_eq!(ack.session_id, session);
            assert!(!ack.message_id.is_empty());
            started
                .recv_timeout(Duration::from_secs(5))
                .expect("provider started");
            ack.message_id
        };
        let a_id = start_turn("A", "a");
        let reply = cancel("chat.cancel", &serde_json::json!({ "sessionId": "A" }))
            .expect("cancel running A");
        let ack: ChatCancelReply = serde_json::from_value(reply).expect("chat.cancel ack");
        assert!(ack.cancelled);
        gate.close();
        let b_id = start_turn("B", "b");
        assert_ne!(a_id, b_id);

        // Both providers have started. Each turn holds its permit until its
        // event pump exits, so draining now includes even the last late delta.
        chat_runtime().block_on(async {
            let _permits = tokio::time::timeout(
                Duration::from_secs(5),
                CHAT_TURNS.acquire_many(CHAT_MAX_CONCURRENT_TURNS as u32),
            )
            .await
            .expect("both turns finished")
            .expect("turn semaphore open");
        });
        let deltas: Vec<_> = lane
            .drain()
            .into_iter()
            .filter_map(|event| match event.data {
                anima_channel::EventPayload::TokenDelta(d) => Some(d),
                _ => None,
            })
            .collect();
        assert_eq!(deltas.len(), 3, "unexpected or missing deltas: {deltas:?}");
        let cancelled = &deltas[0];
        assert_eq!(cancelled.session_id, "A");
        assert!(cancelled.final_ && cancelled.delta.is_empty());
        assert_eq!(cancelled.reason.as_deref(), Some("cancelled"));
        for d in &deltas[1..] {
            assert_eq!(d.session_id, "B");
            assert_eq!(d.message_id, b_id);
        }
        assert!(!deltas[1].final_);
        assert_eq!(deltas[1].delta, "B-ONLY");
        assert!(deltas[2].final_ && deltas[2].delta.is_empty());
        assert_eq!(deltas[2].reason.as_deref(), Some("complete"));
    }

    /// Turn the shared codec fixture into an execution proof: replay its
    /// request through the REAL `chat.send` handler and compare the handler's
    /// reply plus the REAL published token deltas against the golden frames.
    /// Only process-minted fields (uuid message id, bus seq, wall-clock ts)
    /// and the handler's separate terminal marker are projected onto the
    /// fixture sentinels; every semantic field is asserted on live frames.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn chat_send_golden_trace_executes_real_handler() {
        // Serialize with every other chat-turn test: this turn takes a permit
        // from the process-global CHAT_TURNS semaphore. The std lock is held
        // across awaits here on purpose: every other holder is a blocking
        // test that never awaits, so no lock-order cycle exists.
        let _turn_guard = lock_chat_turns();

        use anima_channel::wire::{
            ChatSendRequest, EventPayload, EventTopic, GatewayClientFrame, TokenDeltaData,
        };
        use anima_types::ChatSendReply;

        let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../anima-channel/fixtures/golden/trace.chat.send.token_delta.json");
        let fixture: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(&fixture_path).expect("read golden chat trace fixture"),
        )
        .expect("golden chat trace is JSON");
        assert_eq!(fixture["schema"], "airi-channel-trace-v1");
        assert_eq!(fixture["path"], "chat.send");
        let frames = fixture["frames"].as_array().expect("frames array");
        assert_eq!(
            frames.len(),
            5,
            "request + ack + two text deltas + terminal"
        );

        // Frame 0 is dispatched verbatim, not a hand-written stand-in.
        let GatewayClientFrame::Rpc {
            action,
            payload,
            id,
        } = serde_json::from_value::<GatewayClientFrame>(frames[0].clone()).expect("frame 0")
        else {
            panic!("frame 0 must be an rpc request");
        };
        assert_eq!(action, "chat.send");
        assert_eq!(id, Some(serde_json::json!("t1")));
        let payload = payload.expect("frame 0 payload");
        let request: ChatSendRequest = serde_json::from_value(payload.clone()).unwrap();
        assert_eq!(request.session_id, "sess-abc");
        assert_eq!(request.content, "Hello, Anima!");

        // Chunks travel through a channel: no sleeps, no timing assumptions.
        struct TraceProvider {
            chunks: Vec<anima_llm::ChatChunk>,
        }
        #[async_trait::async_trait]
        impl anima_llm::ChatProvider for TraceProvider {
            fn id(&self) -> &str {
                "golden-trace"
            }
            async fn models(&self) -> Result<Vec<anima_llm::ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(
                &self,
                _req: anima_llm::ChatRequest,
            ) -> Result<anima_llm::ChatStream, anima_llm::LlmError> {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                for chunk in self.chunks.clone() {
                    let _ = tx.send(chunk);
                }
                drop(tx);
                Ok(Box::pin(futures_util::stream::unfold(
                    rx,
                    |mut rx| async move { rx.recv().await.map(|chunk| (Ok(chunk), rx)) },
                )))
            }
        }

        let (gateway, _tmp) = isolated_gateway();
        // Seed the exact session id so the handler cannot mint a different one.
        gateway
            .core
            .ensure_chat_session(&request.session_id)
            .unwrap();
        let svc = gateway.core.chat_service().unwrap();
        svc.providers.lock().unwrap().insert(
            "golden-trace".to_string(),
            Arc::new(TraceProvider {
                chunks: vec![
                    anima_llm::ChatChunk::text("Hello"),
                    anima_llm::ChatChunk::text(" world"),
                    anima_llm::ChatChunk::finish("stop"),
                ],
            }),
        );
        anima_store::ProviderRepo::new(gateway.core.db().unwrap())
            .upsert(&anima_store::StoredProvider {
                id: "golden-trace".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "trace-model" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        // Subscribe before sending: no delta may race past the lane.
        let lane = anima_channel::EventLane::new(gateway.publisher().bus().lane_capacity());
        lane.subscribe(EventTopic::ALL);
        gateway.publisher().bus().register_lane(&lane);

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let send = handlers.get(action.as_str()).unwrap();
        let reply_value = send(&action, &payload).expect("real chat.send must ack");

        // Bounded event barrier: drain until the real terminal marker lands.
        let mut captured: Vec<TokenDeltaData> = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                for event in lane.drain() {
                    if event.topic == EventTopic::TokenDelta {
                        if let EventPayload::TokenDelta(d) = event.data {
                            captured.push(d);
                        }
                    }
                }
                if captured.iter().any(|d| d.final_) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("real handler must publish a terminal token.delta within 2s");

        let reply: ChatSendReply = serde_json::from_value(reply_value.clone()).unwrap();
        assert!(reply.accepted);
        assert_eq!(reply.session_id, "sess-abc");
        assert!(
            !reply.message_id.is_empty(),
            "handler must mint a message id"
        );

        // Assert the REAL frames before projecting anything.
        assert_eq!(captured.len(), 3, "two text deltas + one terminal marker");
        for (i, d) in captured.iter().enumerate() {
            assert_eq!(d.session_id, "sess-abc", "real delta {i}");
            assert_eq!(d.message_id, reply.message_id, "real delta {i}");
            assert!(d.ts_ms > 0, "real delta {i}");
        }
        let tss: Vec<u64> = captured.iter().map(|d| d.ts_ms).collect();
        assert!(
            tss.windows(2).all(|p| p[0] <= p[1]),
            "real ts_ms must be non-decreasing: {tss:?}"
        );
        assert_eq!(captured[0].delta, "Hello");
        assert_eq!(captured[1].delta, " world");
        assert_eq!(captured[2].delta, "");
        assert_eq!(
            captured.iter().map(|d| d.index).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert_eq!(
            captured.iter().map(|d| d.final_).collect::<Vec<_>>(),
            vec![false, false, true]
        );
        assert_eq!(captured[0].reason, None);
        assert_eq!(captured[1].reason, None);
        assert_eq!(captured[2].reason.as_deref(), Some("complete"));
        let seqs: Vec<u64> = captured.iter().map(|d| d.seq).collect();
        assert!(
            seqs.windows(2).all(|p| p[0] < p[1]),
            "bus seq must be monotonic: {seqs:?}"
        );

        // Normalize PROCESS-MINTED fields only (message id, bus seq, wall
        // clock). The real handler already emits all three semantic frames —
        // including the empty-delta final:true terminal — so nothing is
        // projected or folded across frames here.
        let mut ack = reply_value.clone();
        ack["messageId"] = serde_json::json!("msg-1");
        let mut first = captured[0].clone();
        first.message_id = "msg-1".into();
        first.seq = 5;
        first.ts_ms = 1700000000900;
        let mut middle = captured[1].clone();
        middle.message_id = "msg-1".into();
        middle.seq = 6;
        middle.ts_ms = 1700000000950;
        let mut terminal = captured[2].clone();
        terminal.message_id = "msg-1".into();
        terminal.seq = 7;
        terminal.ts_ms = 1700000001000;

        let event_frame = |data: &TokenDeltaData| serde_json::json!({ "type": "event", "topic": "token.delta", "data": data });
        assert_eq!(
            frames[0],
            serde_json::json!({
                "type": "rpc", "action": "chat.send", "id": "t1", "payload": payload,
            }),
            "the real request is replayed verbatim from frame 0"
        );
        assert_eq!(
            frames[1],
            serde_json::json!({
                "type": "rpc", "reply": true, "action": "chat.send", "ok": true,
                "id": "t1", "data": ack,
            }),
            "real handler ack matches the golden reply"
        );
        // All three event frames map 1:1 to the real handler's output. Only
        // message_id/seq/ts_ms were normalized above; delta/index/final/reason
        // are asserted verbatim by this full-frame equality.
        assert_eq!(
            event_frame(&first),
            frames[2],
            "first real delta matches golden frame 2"
        );
        assert_eq!(
            event_frame(&middle),
            frames[3],
            "middle real delta matches golden frame 3"
        );
        assert_eq!(
            event_frame(&terminal),
            frames[4],
            "empty-delta terminal matches golden frame 4"
        );

        // Post-terminal discriminator (Rust leg): the real handler must not
        // publish any token.delta after its terminal marker. The stronger
        // replay check — a forged higher-seq/index non-final frame with the
        // same message id must not reopen a finalized UI bubble — is a
        // ChatScreen concern and lives in chat_golden_trace_test.dart.
        for event in lane.drain() {
            if event.topic == EventTopic::TokenDelta {
                if let EventPayload::TokenDelta(d) = event.data {
                    panic!("handler published a post-terminal delta: {d:?}");
                }
            }
        }
    }

    #[test]
    fn chat_cancel_accepts_camel_case_request_ids() {
        let _turn_guard = lock_chat_turns();
        // H2: `ChatCancelRequest` serializes `sessionId`/`requestId`; the
        // typed decode (with the `session_id` serde alias for the shipped
        // Flutter wrapper) is the only path — no hand-rolled fallback.
        // Here we prove the canonical session id reaches the handler.
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);

        use anima_llm::{ChatChunk, ChatRequest, ChatStream, ModelInfo};
        use async_trait::async_trait;
        use futures_util::stream;
        use std::sync::Arc;
        struct PendingMock;
        #[async_trait]
        impl anima_llm::ChatProvider for PendingMock {
            fn id(&self) -> &str {
                "cancel-test"
            }
            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(&self, _req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
                Ok(Box::pin(stream::pending::<
                    Result<ChatChunk, anima_llm::LlmError>,
                >()))
            }
        }
        let svc = gateway.core.chat_service().expect("chat service");
        svc.register_client("cancel-test", Arc::new(PendingMock));
        anima_store::ProviderRepo::new(gateway.core.db().unwrap())
            .upsert(&anima_store::StoredProvider {
                id: "cancel-test".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();
        let send_handlers = handlers(&gateway);
        let send = send_handlers.get("chat.send").unwrap();
        send(
            "chat.send",
            &serde_json::json!({"sessionId":"cancel-session","content":"stop me"}),
        )
        .expect("chat.send Ok");
        std::thread::sleep(std::time::Duration::from_millis(50));

        let handlers = std::sync::Arc::new(handlers(&gateway));
        let reply = anima_channel::dispatch::RpcRegistry::dispatch(
            &anima_channel::RpcContext::new("127.0.0.1", 6121),
            "chat.cancel",
            &serde_json::json!({ "sessionId": "cancel-session", "requestId": "req-1" }),
            &handlers,
        )
        .expect("dispatch must succeed for canonical camelCase payload");
        assert_eq!(
            reply["cancelled"], true,
            "canonical camelCase cancel must reach the in-flight session"
        );
    }

    #[test]
    fn chat_send_gen_ui_capability_routes_to_a2ui_only_when_requested() {
        let _turn_guard = lock_chat_turns();
        use std::sync::{mpsc, Arc};

        struct RecordingMock {
            systems: mpsc::Sender<Option<String>>,
        }
        #[async_trait::async_trait]
        impl anima_llm::ChatProvider for RecordingMock {
            fn id(&self) -> &str {
                "gen-ui-capture"
            }
            async fn models(&self) -> Result<Vec<anima_llm::ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(
                &self,
                req: anima_llm::ChatRequest,
            ) -> Result<anima_llm::ChatStream, anima_llm::LlmError> {
                let _ = self.systems.send(req.system.clone());
                Ok(Box::pin(futures_util::stream::iter(vec![Ok(
                    anima_llm::ChatChunk::finish("stop"),
                )])))
            }
        }

        let (gateway, _tmp) = isolated_gateway();
        let (tx, rx) = mpsc::channel();
        let svc = gateway.core.chat_service().unwrap();
        svc.providers.lock().unwrap().insert(
            "gen-ui-capture".to_string(),
            Arc::new(RecordingMock { systems: tx }),
        );
        let db = gateway.core.db().unwrap();
        anima_store::ProviderRepo::new(db)
            .upsert(&anima_store::StoredProvider {
                id: "gen-ui-capture".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let send = handlers.get("chat.send").unwrap();
        send(
            "chat.send",
            &serde_json::json!({ "sessionId": "plain", "content": "plain" }),
        )
        .unwrap();
        let plain_system = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // Ordinary turns now carry a recent-topics grounding block, so assert
        // the actual contract: the A2UI instruction is opt-in only.
        assert!(
            !plain_system.as_deref().unwrap_or_default().contains("v0.9"),
            "default chat.send must not opt into the A2UI system prompt"
        );

        // Only start the second generation after the provider has recorded the
        // first; concurrent background turns can otherwise arrive in either
        // order and make a fixed-index assertion flake.
        send(
            "chat.send",
            &serde_json::json!({ "sessionId": "widget", "content": "widget", "genUi": true }),
        )
        .unwrap();
        let a2ui = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .expect("genUi: true must opt into the A2UI system prompt");
        assert!(a2ui.contains("v0.9"));
        assert!(a2ui.contains("unique, stable, slug-like surfaceId"));
        for _ in 0..500 {
            if CHAT_TURNS.available_permits() == CHAT_MAX_CONCURRENT_TURNS {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            CHAT_TURNS.available_permits(),
            CHAT_MAX_CONCURRENT_TURNS,
            "gen_ui turns must release their permits"
        );
    }

    /// Persona sections arrive first, in the wire struct's fixed order; the
    /// daemon-owned A2UI suffix follows them and grounding comes last.
    #[test]
    fn chat_send_persona_sections_precede_a2ui_and_grounding() {
        let _turn_guard = lock_chat_turns();
        use std::sync::mpsc;

        struct RecordingMock {
            systems: mpsc::Sender<Option<String>>,
        }
        #[async_trait::async_trait]
        impl anima_llm::ChatProvider for RecordingMock {
            fn id(&self) -> &str {
                "persona-capture"
            }
            async fn models(&self) -> Result<Vec<anima_llm::ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(
                &self,
                req: anima_llm::ChatRequest,
            ) -> Result<anima_llm::ChatStream, anima_llm::LlmError> {
                let _ = self.systems.send(req.system.clone());
                Ok(Box::pin(futures_util::stream::iter(vec![Ok(
                    anima_llm::ChatChunk::finish("stop"),
                )])))
            }
        }

        let (gateway, _tmp) = isolated_gateway();
        let (tx, rx) = mpsc::channel();
        let svc = gateway.core.chat_service().unwrap();
        svc.providers.lock().unwrap().insert(
            "persona-capture".to_string(),
            Arc::new(RecordingMock { systems: tx }),
        );
        let db = gateway.core.db().unwrap();
        anima_store::ProviderRepo::new(db)
            .upsert(&anima_store::StoredProvider {
                id: "persona-capture".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let send = handlers.get("chat.send").unwrap();
        let expected = [
            "SYS",
            "Nickname: Ari",
            "DESC",
            "PLAY",
            "SCENE",
            "Greetings / Dialog Starters:\n- Hi!\n- Hello!",
            "ACT1",
            "ACT2",
            "ART",
            "JOURNAL",
            "SANDBOX",
            "The user wants to customize or tweak the premise of this encounter, please adjust to the text below: PREMISE",
            "This is what your appearance is for this story. Try to make it work with your known appearance; you're free to modify or adjust as needed: LOOKS",
            "The setting and location for this encounter is: PLACE",
        ]
        .join("\n");
        send(
            "chat.send",
            &serde_json::json!({
                "sessionId": "persona-widget",
                "content": "make a widget",
                "genUi": true,
                "persona": {
                    "systemPrompt": "SYS",
                    "nickname": "Ari",
                    "description": "DESC",
                    "personality": "PLAY",
                    "scenario": "SCENE",
                    "greetings": ["Hi!", "Hello!"],
                    "actingDirectives": ["ACT1", "ACT2"],
                    "artistryInstruction": "ART",
                    "textJournalInstruction": "JOURNAL",
                    "sandboxInstruction": "SANDBOX",
                    "datingSimPremise": "PREMISE",
                    "datingSimAppearances": "LOOKS",
                    "datingSimScene": "PLACE"
                }
            }),
        )
        .unwrap();
        let system = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .expect("persona turn must carry a system prompt");
        assert!(
            system.starts_with(expected.as_str()),
            "persona sections must cross in fixed order: {system:?}"
        );
        assert!(
            system.contains("The setting and location for this encounter is: PLACE"),
            "dating-sim scene prefix must reach the provider system"
        );
        let a2ui_at = system.find("v0.9").expect("genUi: true must opt into A2UI");
        assert!(
            a2ui_at >= expected.len(),
            "A2UI is daemon-owned and must stay after the persona: {system:?}"
        );

        // A2UI stays opt-in: the same persona on an ordinary turn carries no
        // GenUI instruction. Wait for the first capture so turns stay ordered.
        send(
            "chat.send",
            &serde_json::json!({
                "sessionId": "persona-plain",
                "content": "just talk",
                "persona": { "systemPrompt": "SYS" }
            }),
        )
        .unwrap();
        let plain = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            !plain.as_deref().unwrap_or_default().contains("v0.9"),
            "A2UI must remain opt-in on persona turns"
        );

        // The global turn semaphore is shared with every other chat test:
        // release our permits before returning so queued turns can start.
        for _ in 0..500 {
            if CHAT_TURNS.available_permits() == CHAT_MAX_CONCURRENT_TURNS {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            CHAT_TURNS.available_permits(),
            CHAT_MAX_CONCURRENT_TURNS,
            "persona turns must release their permits"
        );
    }

    /// Seeded bypass attempts (daemon-owned or unknown keys, including nested
    /// injection) must be rejected synchronously: no provider call and no
    /// persisted user turn. The wire boundary is the fail-closed seam.
    #[test]
    fn chat_send_seeded_bypass_is_fail_closed() {
        let _turn_guard = lock_chat_turns();
        use std::sync::mpsc;

        struct Recorder(mpsc::Sender<()>);
        #[async_trait::async_trait]
        impl anima_llm::ChatProvider for Recorder {
            fn id(&self) -> &str {
                "bypass-capture"
            }
            async fn models(&self) -> Result<Vec<anima_llm::ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(
                &self,
                _req: anima_llm::ChatRequest,
            ) -> Result<anima_llm::ChatStream, anima_llm::LlmError> {
                let _ = self.0.send(());
                Ok(Box::pin(futures_util::stream::iter(vec![Ok(
                    anima_llm::ChatChunk::finish("stop"),
                )])))
            }
        }

        let (gateway, _tmp) = isolated_gateway();
        let (tx, rx) = mpsc::channel();
        let svc = gateway.core.chat_service().unwrap();
        svc.providers
            .lock()
            .unwrap()
            .insert("bypass-capture".to_string(), Arc::new(Recorder(tx)));
        let db = gateway.core.db().unwrap();
        anima_store::ProviderRepo::new(db)
            .upsert(&anima_store::StoredProvider {
                id: "bypass-capture".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let send = handlers.get("chat.send").unwrap();
        let payloads = [
            serde_json::json!({ "sessionId": "bypass-system", "content": "hi", "system": "override" }),
            serde_json::json!({ "sessionId": "bypass-a2ui", "content": "hi", "a2ui": true }),
            serde_json::json!({ "sessionId": "bypass-nested-system", "content": "hi", "persona": { "system": "override" } }),
            serde_json::json!({ "sessionId": "bypass-nested-genui", "content": "hi", "genUi": true, "persona": { "genUi": true } }),
            serde_json::json!({ "sessionId": "bypass-nested-object", "content": "hi", "persona": { "systemPrompt": { "nested": "injection" } } }),
        ];
        for payload in &payloads {
            let sid = payload["sessionId"].as_str().unwrap();
            assert!(
                send("chat.send", payload).is_err(),
                "bypass {sid} must be rejected by the wire boundary"
            );
            assert!(
                rx.recv_timeout(std::time::Duration::from_millis(50))
                    .is_err(),
                "bypass {sid} must not reach the provider"
            );
            assert!(
                history_rows(&gateway.core, sid).is_empty(),
                "bypass {sid} must not persist a user turn"
            );
        }
    }

    #[test]
    fn chat_send_without_provider_persists_user_turn() {
        let _turn_guard = lock_chat_turns();
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let send = handlers.get("chat.send").unwrap();
        let reply = send(
            "chat.send",
            &serde_json::json!({ "sessionId": "no-provider", "content": "remember me" }),
        )
        .unwrap();
        assert_eq!(reply["accepted"], true);

        let mut persisted = false;
        for _ in 0..100 {
            let history = history_rows(&gateway.core, "no-provider");
            if history
                .iter()
                .any(|m| m.role == "user" && m.content == "remember me")
            {
                persisted = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(persisted, "no provider must not discard the user turn");
    }

    #[test]
    fn chat_send_without_provider_persists_attachments() {
        let _turn_guard = lock_chat_turns();
        let (gateway, _tmp) = isolated_gateway();
        // Subscribe before send: the no-provider fallback must emit on the
        // gateway CoreService's SHARED bus, not a throwaway AppCore's private
        // bus that is dropped as soon as the fallback returns.
        let mut core_events = gateway
            .core
            .subscribe_core_events()
            .expect("isolated core must expose its event bus");
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let send = handlers.get("chat.send").unwrap();
        let reply = send(
            "chat.send",
            &serde_json::json!({
                "sessionId": "no-provider-attachments",
                "content": "look",
                "attachments": [{
                    "mimeType": "image/png",
                    "data": "aGVsbG8=",
                    "fileName": "shot.png",
                    "url": "file:///shot.png"
                }],
            }),
        )
        .unwrap();
        assert_eq!(reply["accepted"], true);

        let mut persisted = None;
        for _ in 0..100 {
            let msg = history_rows(&gateway.core, "no-provider-attachments")
                .into_iter()
                .find(|m| m.role == "user" && m.content == "look");
            if msg.is_some() {
                persisted = msg;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let msg = persisted.expect("no provider must not discard attachments");
        assert_eq!(msg.metadata["attachments"][0]["mimeType"], "image/png");
        assert_eq!(msg.metadata["attachments"][0]["data"], "aGVsbG8=");
        assert_eq!(msg.metadata["attachments"][0]["fileName"], "shot.png");
        assert_eq!(msg.metadata["attachments"][0]["url"], "file:///shot.png");

        // Shared-bus contract: the append that wrote the attachment-bearing
        // turn must be visible to subscribers of the daemon-owned core.
        // (`append_user_turn_with_attachments` emits `MessageAppended` only;
        // `SessionCreated` comes from `AppCore::create_session`, a different
        // path, so it is not expected for this turn.)
        let mut appended_id = None;
        for _ in 0..100 {
            while let Ok(event) = core_events.try_recv() {
                if let anima_core::CoreEvent::MessageAppended { session_id, id } = event {
                    if session_id == "no-provider-attachments" {
                        appended_id = Some(id);
                    }
                }
            }
            if appended_id.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let appended_id =
            appended_id.expect("no-provider append must reach the shared core event bus");
        // The shared-bus event's message id names the persisted turn whose
        // metadata carries the validated attachment descriptors.
        let persisted_by_event = history_rows(&gateway.core, "no-provider-attachments")
            .into_iter()
            .find(|m| m.id == appended_id)
            .expect("shared-bus MessageAppended id must name the persisted turn");
        assert_eq!(persisted_by_event.role, "user");
        assert_eq!(persisted_by_event.content, "look");
        assert_eq!(
            persisted_by_event.metadata["attachments"][0]["mimeType"],
            "image/png"
        );
        assert_eq!(
            persisted_by_event.metadata["attachments"][0]["data"],
            "aGVsbG8="
        );
    }

    #[test]
    fn chat_send_over_ws_returns_deltas() {
        let _turn_guard = lock_chat_turns();
        let (gateway, _tmp) = fresh_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let h = handlers.get("chat.send").expect("chat.send registered");
        let reply = h(
            "chat.send",
            &serde_json::json!({"sessionId":"s1","content":"hi"}),
        )
        .expect("ok");
        assert_eq!(reply["accepted"], true);
    }

    #[test]
    fn chat_send_rejects_empty_content() {
        let (gateway, _tmp) = fresh_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let h = handlers.get("chat.send").expect("chat.send registered");
        let err = h(
            "chat.send",
            &serde_json::json!({"sessionId":"s1","content":""}),
        )
        .expect_err("empty content must fail");
        assert!(!err.is_empty());
    }

    #[test]
    fn chat_send_trigger_only_accepts_empty_content() {
        let _turn_guard = lock_chat_turns();
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let h = handlers.get("chat.send").expect("chat.send registered");
        let reply = h(
            "chat.send",
            &serde_json::json!({"sessionId":"trigger-session","content":"","triggerOnly":true}),
        )
        .expect("trigger-only empty content must be accepted");
        assert_eq!(reply["accepted"], true);
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(
            history_rows(&gateway.core, "trigger-session").len(),
            0,
            "trigger-only turn must not persist a user row"
        );
    }

    fn decode_chat_request(
        value: serde_json::Value,
    ) -> Result<anima_types::ChatSendRequest, String> {
        let wire: anima_channel::wire::ChatSendRequest =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        wire.try_into().map_err(str::to_string)
    }

    fn decode_vision_request(
        value: serde_json::Value,
    ) -> Result<anima_types::VisionDescribeRequest, String> {
        let wire: anima_channel::wire::VisionDescribeRequest =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        wire.try_into().map_err(str::to_string)
    }

    #[test]
    fn chat_attachment_decode_accepts_legacy_and_bounded_input() {
        // Older clients omit attachments; serde defaults this wire field to empty.
        let legacy = decode_chat_request(serde_json::json!({
            "sessionId": "legacy",
            "content": "hi"
        }))
        .unwrap();
        assert!(legacy.attachments.is_empty());

        let bytes = vec![7u8; anima_types::CHAT_ATTACHMENT_MAX_BYTES];
        let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes);
        let bounded = decode_chat_request(serde_json::json!({
            "sessionId": "bounded",
            "content": "look",
            "attachments": [{"mimeType": "image/png", "data": data.clone(), "fileName": "shot.png"}]
        }))
        .unwrap();
        assert_eq!(bounded.attachments[0].data.as_ref(), bytes.as_slice());

        let at_total_limit: Vec<_> = (0..anima_types::CHAT_ATTACHMENT_MAX_TOTAL_BYTES
            / anima_types::CHAT_ATTACHMENT_MAX_BYTES)
            .map(|_| {
                serde_json::json!({
                    "mimeType": "image/png",
                    "data": data.clone(),
                    "fileName": "shot.png"
                })
            })
            .collect();
        let request = decode_chat_request(serde_json::json!({
            "sessionId": "total-limit",
            "content": "look",
            "attachments": at_total_limit
        }))
        .unwrap();
        assert_eq!(
            request
                .attachments
                .iter()
                .map(|attachment| attachment.data.len())
                .sum::<usize>(),
            anima_types::CHAT_ATTACHMENT_MAX_TOTAL_BYTES
        );
    }

    #[test]
    fn chat_attachment_decode_rejects_count_mime_and_byte_limits() {
        let too_many: Vec<_> = (0..anima_types::CHAT_ATTACHMENT_MAX_COUNT + 1)
            .map(|_| serde_json::json!({"mimeType": "image/png", "data": "AA=="}))
            .collect();
        assert_eq!(
            decode_chat_request(serde_json::json!({
                "sessionId": "too-many",
                "content": "look",
                "attachments": too_many
            }))
            .unwrap_err(),
            "too many attachments"
        );
        assert_eq!(
            decode_chat_request(serde_json::json!({
                "sessionId": "bad-mime",
                "content": "look",
                "attachments": [{"mimeType": "application/pdf", "data": "AA=="}]
            }))
            .unwrap_err(),
            "unsupported attachment MIME type"
        );

        let oversized = vec![0u8; anima_types::CHAT_ATTACHMENT_MAX_BYTES + 1];
        let oversized_data =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, oversized);
        assert_eq!(
            decode_chat_request(serde_json::json!({
                "sessionId": "too-large",
                "content": "look",
                "attachments": [{"mimeType": "image/png", "data": oversized_data}]
            }))
            .unwrap_err(),
            "attachment too large"
        );

        let full_data = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            vec![0u8; anima_types::CHAT_ATTACHMENT_MAX_BYTES],
        );
        let over_total: Vec<_> = (0..anima_types::CHAT_ATTACHMENT_MAX_COUNT)
            .map(|_| serde_json::json!({"mimeType": "image/webp", "data": full_data.clone()}))
            .collect();
        assert_eq!(
            decode_chat_request(serde_json::json!({
                "sessionId": "over-total",
                "content": "look",
                "attachments": over_total
            }))
            .unwrap_err(),
            "attachments too large"
        );
        assert_eq!(
            decode_chat_request(serde_json::json!({
                "sessionId": "bad-base64",
                "content": "look",
                "attachments": [{"mimeType": "image/png", "data": "!!!not-base64"}]
            }))
            .unwrap_err(),
            "invalid attachment data"
        );
    }

    #[test]
    fn chat_attachment_decode_preserves_mime_case_and_checks_text_byte_limits() {
        let exact_name = "x".repeat(anima_types::CHAT_ATTACHMENT_MAX_FILE_NAME_BYTES);
        let exact_url = "x".repeat(anima_types::CHAT_ATTACHMENT_MAX_URL_BYTES);
        let accepted = decode_chat_request(serde_json::json!({
            "sessionId": "field-limits",
            "content": "look",
            "attachments": [{
                "mimeType": "IMAGE/PNG",
                "data": "AQ==",
                "fileName": exact_name,
                "url": exact_url
            }]
        }))
        .unwrap();
        assert_eq!(accepted.attachments[0].mime_type, "IMAGE/PNG");
        assert_eq!(
            accepted.attachments[0].file_name.as_deref(),
            Some(exact_name.as_str())
        );
        assert_eq!(
            accepted.attachments[0].url.as_deref(),
            Some(exact_url.as_str())
        );

        assert_eq!(
            decode_chat_request(serde_json::json!({
                "sessionId": "long-name",
                "content": "look",
                "attachments": [{
                    "mimeType": "image/png",
                    "data": "AQ==",
                    "fileName": "x".repeat(anima_types::CHAT_ATTACHMENT_MAX_FILE_NAME_BYTES + 1)
                }]
            }))
            .unwrap_err(),
            "attachment file name too long"
        );
        assert_eq!(
            decode_chat_request(serde_json::json!({
                "sessionId": "long-url",
                "content": "look",
                "attachments": [{
                    "mimeType": "image/png",
                    "data": "AQ==",
                    "url": "x".repeat(anima_types::CHAT_ATTACHMENT_MAX_URL_BYTES + 1)
                }]
            }))
            .unwrap_err(),
            "attachment URL too long"
        );
    }

    #[test]
    fn vision_media_decode_accepts_exact_byte_and_prompt_limits() {
        let image = vec![3u8; anima_types::CHAT_ATTACHMENT_MAX_TOTAL_BYTES];
        let image_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, image);
        let prompt = "p".repeat(2 * 1024);
        let request = decode_vision_request(serde_json::json!({
            "imageB64": image_b64,
            "mimeType": "IMAGE/PNG",
            "providerId": "Provider-ID-Case",
            "model": "Model-Case",
            "prompt": prompt
        }))
        .unwrap();
        assert_eq!(
            request.image.len(),
            anima_types::CHAT_ATTACHMENT_MAX_TOTAL_BYTES
        );
        assert_eq!(request.mime_type, "IMAGE/PNG");
        assert_eq!(request.provider_id.as_deref(), Some("Provider-ID-Case"));
        assert_eq!(request.model.as_deref(), Some("Model-Case"));
        assert_eq!(request.prompt.as_deref(), Some(prompt.as_str()));
    }

    #[test]
    fn vision_media_decode_rejects_one_over_byte_and_prompt_limits() {
        let image = vec![3u8; anima_types::CHAT_ATTACHMENT_MAX_TOTAL_BYTES + 1];
        let image_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, image);
        assert_eq!(
            decode_vision_request(serde_json::json!({
                "imageB64": image_b64,
                "mimeType": "image/png"
            }))
            .unwrap_err(),
            "vision.describe: image too large (max 384 KiB decoded)"
        );

        assert_eq!(
            decode_vision_request(serde_json::json!({
                "imageB64": "AQ==",
                "mimeType": "image/png",
                "prompt": "p".repeat(2 * 1024 + 1)
            }))
            .unwrap_err(),
            "vision.describe: prompt too large (max 2 KiB)"
        );
    }

    #[test]
    fn chat_send_validates_attachments_before_acking() {
        let _turn_guard = lock_chat_turns();
        let (gateway, _tmp) = fresh_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let h = handlers.get("chat.send").expect("chat.send registered");

        let legacy = h(
            "chat.send",
            &serde_json::json!({"sessionId": "legacy", "content": "hi"}),
        )
        .expect("legacy request must still ack");
        assert_eq!(legacy["accepted"], true);

        let bounded = h(
            "chat.send",
            &serde_json::json!({
                "sessionId": "bounded",
                "content": "hi",
                "attachments": [{
                    "mimeType": "image/png",
                    "data": "aGVsbG8=",
                    "fileName": "shot.png"
                }],
            }),
        )
        .expect("bounded request must ack");
        assert_eq!(bounded["accepted"], true);

        let bad_base64 = h(
            "chat.send",
            &serde_json::json!({
                "sessionId": "bad-base64",
                "content": "hi",
                "attachments": [{"mimeType": "image/png", "data": "!!!not-base64"}],
            }),
        )
        .expect_err("malformed base64 must be rejected before ack");
        assert_eq!(bad_base64, "invalid attachment data");

        let bad_mime = h(
            "chat.send",
            &serde_json::json!({
                "sessionId": "bad-mime",
                "content": "hi",
                "attachments": [{"mimeType": "application/pdf", "data": "aGVsbG8="}],
            }),
        )
        .expect_err("disallowed MIME must be rejected");
        assert_eq!(bad_mime, "unsupported attachment MIME type");

        let many: Vec<_> = (0..anima_types::CHAT_ATTACHMENT_MAX_COUNT + 1)
            .map(|_| serde_json::json!({"mimeType": "image/png", "data": "aGVsbG8="}))
            .collect();
        let too_many = h(
            "chat.send",
            &serde_json::json!({
                "sessionId": "too-many",
                "content": "hi",
                "attachments": many,
            }),
        )
        .expect_err("oversize count must be rejected");
        assert_eq!(too_many, "too many attachments");
    }

    #[test]
    fn chat_cancel_stops_stream() {
        let _turn_guard = lock_chat_turns();
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);

        // A cancel is honest only when a generation is actually in flight:
        // register a never-yielding provider and start a turn through the
        // public chat.send handler before cancelling it.
        use anima_llm::{ChatChunk, ChatRequest, ChatStream, ModelInfo};
        use async_trait::async_trait;
        use futures_util::stream;
        use std::sync::Arc;

        struct PendingMock;
        #[async_trait]
        impl anima_llm::ChatProvider for PendingMock {
            fn id(&self) -> &str {
                "cancel-test"
            }
            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(&self, _req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
                Ok(Box::pin(stream::pending::<
                    Result<ChatChunk, anima_llm::LlmError>,
                >()))
            }
        }
        let svc = gateway.core.chat_service().expect("chat service");
        svc.register_client("cancel-test", Arc::new(PendingMock));
        anima_store::ProviderRepo::new(gateway.core.db().unwrap())
            .upsert(&anima_store::StoredProvider {
                id: "cancel-test".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();
        let send = handlers.get("chat.send").expect("chat.send registered");
        send(
            "chat.send",
            &serde_json::json!({"sessionId":"cancel-session","content":"stop me"}),
        )
        .expect("chat.send Ok");
        // Give the spawned pump time to register the generation's cancel flag.
        std::thread::sleep(std::time::Duration::from_millis(50));

        let h = handlers.get("chat.cancel").expect("chat.cancel registered");
        let reply = h(
            "chat.cancel",
            &serde_json::json!({"session_id":"cancel-session"}),
        )
        .expect("ok");
        assert_eq!(
            reply["cancelled"], true,
            "an accepted cancel must report cancelled=true"
        );
    }

    #[test]
    fn fresh_gateway_binds_and_reports() {
        let (gateway, _tmp) = fresh_gateway();
        let v = get_json(&gateway);
        assert_eq!(v["bound"], true);
        assert_eq!(v["tlsEnabled"], false);
        assert!(v["authToken"].as_str().map(|t| t.len()) == Some(36));
        assert!(v["lastError"].is_null());
    }

    #[test]
    fn apply_changes_hostname_and_keeps_token() {
        anima_channel::install_default_crypto_provider();
        let (gateway, _tmp) = fresh_gateway();
        let before = get_json(&gateway)["authToken"]
            .as_str()
            .unwrap()
            .to_string();
        // Enable TLS explicitly on a loopback host: deterministic across
        // hosts (a concrete non-loopback IP is not always bindable).
        let reply = gateway.handle(&GatewayRequest::Apply(
            r#"{"hostname": "127.0.0.1", "tlsConfig": {}}"#.to_string(),
        ));
        let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(v["hostname"], "127.0.0.1");
        assert_eq!(v["authToken"], before);

        let after = get_json(&gateway);
        assert_eq!(after["hostname"], "127.0.0.1");
        assert_eq!(after["tlsEnabled"], true);
        assert_eq!(after["bound"], true, "TLS must bind after minting certs");

        // Disable TLS: plaintext is restored on loopback.
        gateway.handle(&GatewayRequest::Apply(
            r#"{"websocketTlsConfig": null}"#.to_string(),
        ));
        let after = get_json(&gateway);
        assert_eq!(after["tlsEnabled"], false);
        assert_eq!(after["bound"], true);
    }

    #[test]
    fn apply_rejects_wildcard_hostname() {
        let (gateway, _tmp) = fresh_gateway();
        let before = get_json(&gateway);
        let before_hostname = before["hostname"].as_str().unwrap().to_string();
        for raw in [
            r#"{"hostname": "0.0.0.0"}"#,
            r#"{"hostname": "::"}"#,
            r#"{"hostname": "  0.0.0.0  "}"#,
        ] {
            let reply = gateway.handle(&GatewayRequest::Apply(raw.to_string()));
            let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(v["ok"], false, "wildcard {raw} must be rejected");
            let err = v["error"].as_str().unwrap();
            assert!(err.contains("wildcard"), "clear error expected, got {err}");
        }
        // The live config is unchanged: no wildcard was persisted or bound.
        let after = get_json(&gateway);
        assert_eq!(after["hostname"], before_hostname);
        assert!(!after["lastError"].as_str().unwrap().is_empty());
    }

    #[test]
    fn load_rejects_wildcard_hostname_config() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("server-channel");
        fs::create_dir_all(&dir).unwrap();
        let gateway = test_gateway(dir.clone(), dir.join(CERTS_DIR));
        // A persisted config with a wildcard hostname must not bind. The
        // gateway starts unbound with a stale last_attempt (see test_gateway),
        // so `maybe_retry` exercises the public load/heal path.
        let mut config = ChannelConfig::healed();
        config.hostname = "0.0.0.0".to_string();
        let json = serde_json::to_string_pretty(&config).unwrap();
        fs::write(&gateway.config_path, json).unwrap();

        gateway.maybe_retry();

        let after = get_json(&gateway);
        assert_eq!(after["bound"], false, "wildcard config must not bind");
        let err = after["lastError"].as_str().unwrap();
        assert!(
            err.contains("wildcard"),
            "clear load error expected, got {err}"
        );
    }

    #[test]
    fn validate_hostname_rejects_only_wildcards() {
        assert!(validate_hostname("0.0.0.0").is_err());
        assert!(validate_hostname("::").is_err());
        assert!(validate_hostname("  0.0.0.0  ").is_err());
        assert!(validate_hostname("127.0.0.1").is_ok());
        assert!(validate_hostname("::1").is_ok());
        assert!(validate_hostname("localhost").is_ok());
        assert!(validate_hostname("host.tailnet.ts.net").is_ok());
        assert!(validate_hostname("192.168.1.10").is_ok());
    }

    #[test]
    fn apply_reports_ok_false_when_rebind_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("server-channel");
        // cert_dir is a *file*, so the TLS rebind forced by a non-loopback
        // hostname fails certificate management deterministically.
        let cert_dir = tmp.path().join("certs-blocker");
        fs::write(&cert_dir, "not a dir").unwrap();
        let gateway = test_gateway(dir.clone(), cert_dir);
        let config = ChannelConfig::healed();
        fs::create_dir_all(&dir).unwrap();
        let json = serde_json::to_string_pretty(&config).unwrap();
        fs::write(&gateway.config_path, json).unwrap();
        gateway.bind_once(&config);
        assert_eq!(get_json(&gateway)["bound"], true);

        // Explicit tlsConfig forces a TLS rebind, which hits the cert blocker.
        let reply = gateway.handle(&GatewayRequest::Apply(r#"{"tlsConfig": {}}"#.to_string()));
        let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(v["ok"], false, "failed rebind must surface ok:false");
        assert!(v["error"].as_str().is_some_and(|e| !e.is_empty()));
        // The persisted config is honest about the state via Get.
        assert!(!get_json(&gateway)["lastError"].is_null());
        assert_eq!(get_json(&gateway)["bound"], false);
    }

    #[test]
    fn apply_rejects_garbage() {
        let (gateway, _tmp) = fresh_gateway();
        for raw in ["not json", "[1,2]", "5", "\"string\""] {
            let reply = gateway.handle(&GatewayRequest::Apply(raw.to_string()));
            let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(v["ok"], false, "input {raw} must be rejected");
        }
    }

    #[test]
    fn regenerate_token_rotates_and_persists() {
        let (gateway, _tmp) = fresh_gateway();
        let before = get_json(&gateway)["authToken"]
            .as_str()
            .unwrap()
            .to_string();
        let reply = gateway.handle(&GatewayRequest::RegenerateToken);
        let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
        let after = v["authToken"].as_str().unwrap();
        assert_ne!(after, before);
        assert_eq!(get_json(&gateway)["authToken"], after);
        // Persisted: a fresh load sees the rotated token.
        let reloaded = load_or_heal(&gateway.config_path).unwrap();
        assert_eq!(reloaded.auth_token, after);
    }

    #[test]
    fn loopback_classification() {
        assert!(is_loopback_hostname("127.0.0.1"));
        assert!(is_loopback_hostname("127.0.1.17")); // loopback range
        assert!(is_loopback_hostname("::1"));
        assert!(is_loopback_hostname("localhost"));
        assert!(is_loopback_hostname("LOCALHOST"));
        assert!(!is_loopback_hostname("0.0.0.0"));
        assert!(!is_loopback_hostname("192.168.1.10"));
        assert!(!is_loopback_hostname("my-host.tailnet.ts.net"));
        assert!(!is_loopback_hostname("::"));
    }

    #[test]
    fn tls_config_round_trips_through_apply() {
        let (gateway, _tmp) = fresh_gateway();
        // Enable TLS.
        gateway.handle(&GatewayRequest::Apply(
            r#"{"websocketTlsConfig": {}}"#.to_string(),
        ));
        let v = get_json(&gateway);
        assert_eq!(v["tlsEnabled"], true);
        assert_eq!(v["bound"], true, "TLS must bind with freshly minted certs");
        let reloaded = load_or_heal(&gateway.config_path).unwrap();
        assert!(reloaded.tls_config.is_some());
        // Disable TLS.
        gateway.handle(&GatewayRequest::Apply(
            r#"{"websocketTlsConfig": null}"#.to_string(),
        ));
        let v = get_json(&gateway);
        assert_eq!(v["tlsEnabled"], false);
        assert_eq!(v["bound"], true);
    }

    #[test]
    fn tls_flag_three_state_and_legacy_alias_precedence() {
        let (gateway, _tmp) = fresh_gateway();
        // Any non-null value (not just objects) enables TLS.
        gateway.handle(&GatewayRequest::Apply(
            r#"{"websocketTlsConfig": 0}"#.to_string(),
        ));
        assert_eq!(get_json(&gateway)["tlsEnabled"], true);

        // The legacy `tlsConfig` spelling wins over `websocketTlsConfig`
        // when both are present, including an explicit `null`.
        gateway.handle(&GatewayRequest::Apply(
            r#"{"tlsConfig": null, "websocketTlsConfig": {}}"#.to_string(),
        ));
        assert_eq!(get_json(&gateway)["tlsEnabled"], false);

        // Explicit `null` on the canonical key disables TLS.
        gateway.handle(&GatewayRequest::Apply(
            r#"{"websocketTlsConfig": {}}"#.to_string(),
        ));
        assert_eq!(get_json(&gateway)["tlsEnabled"], true);
        gateway.handle(&GatewayRequest::Apply(
            r#"{"websocketTlsConfig": null}"#.to_string(),
        ));
        assert_eq!(get_json(&gateway)["tlsEnabled"], false);

        // Absent key keeps the current flag.
        gateway.handle(&GatewayRequest::Apply(
            r#"{"websocketTlsConfig": {}}"#.to_string(),
        ));
        gateway.handle(&GatewayRequest::Apply(
            r#"{"hostname": "127.0.0.1"}"#.to_string(),
        ));
        assert_eq!(get_json(&gateway)["tlsEnabled"], true);
    }

    #[test]
    fn persist_tightens_preexisting_0644_tmp() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.json");
        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, "stale").unwrap();
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

        Gateway::persist(&path, &ChannelConfig::healed()).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "persisted config must be owner-only");
    }

    #[test]
    fn adoption_tightens_preexisting_0644_dest() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let source_dir = tmp.path().join("ai.moeru.airi.test");
        fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join("server-channel-config.json");
        fs::write(
            &source,
            r#"{ "hostname": "127.0.0.1", "authToken": "keep-me-123" }"#,
        )
        .unwrap();
        let dest = tmp.path().join("daemon").join(CONFIG_FILE);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, "old").unwrap();
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o644)).unwrap();
        // A stale 0644 tmp must not survive either.
        fs::write(dest.with_extension("json.tmp"), "stale").unwrap();
        fs::set_permissions(
            dest.with_extension("json.tmp"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();

        adopt(&source, &dest).expect("adopt");
        let mode = fs::metadata(&dest).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "adopted config must be owner-only");
    }

    #[test]
    #[cfg(unix)]
    fn adoption_temp_is_0600_while_holding_token() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.json");
        let token = "keep-me-123";
        fs::write(&source, format!(r#"{{"authToken":"{token}"}}"#)).unwrap();
        let dest = dir.path().join("daemon").join(CONFIG_FILE);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        let tmp_path = dest.with_extension("json.tmp");
        fs::write(&tmp_path, "stale").unwrap();
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o644)).unwrap();

        adopt_with(&source, &dest, |tmp_path| {
            let mode = fs::metadata(tmp_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "adoption tmp must be owner-only before rename");
            let raw = fs::read_to_string(tmp_path).unwrap();
            assert!(
                raw.contains(token),
                "adoption tmp must hold the token before rename"
            );
        })
        .expect("adopt");

        assert!(!tmp_path.exists(), "tmp must be renamed away");
        let mode = fs::metadata(&dest).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "adopted config must be owner-only");
    }

    #[test]
    fn adoption_preserves_token_and_tls() {
        let tmp = tempfile::tempdir().unwrap();
        let source_dir = tmp.path().join("ai.moeru.airi.test");
        fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join("server-channel-config.json");
        fs::write(
            &source,
            r#"{ "hostname": "0.0.0.0", "authToken": "keep-me-123", "tlsConfig": {} }"#,
        )
        .unwrap();
        let dest = tmp
            .path()
            .join("daemon")
            .join("server-channel")
            .join(CONFIG_FILE);
        let adopted = adopt(&source, &dest).expect("adopt");
        assert_eq!(adopted, source);
        let raw = fs::read_to_string(&dest).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["authToken"], "keep-me-123");
        assert_eq!(v["tlsConfig"], serde_json::json!({}));
    }

    #[test]
    fn core_status_handler_reports_health_and_no_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("server-channel");
        let gateway = test_gateway(dir.clone(), dir.join(CERTS_DIR));

        // Observe the same bus the injected publisher writes to.
        let lane = anima_channel::EventLane::new(gateway.publisher().bus().lane_capacity());
        lane.subscribe(anima_channel::EventTopic::ALL);
        gateway.publisher().bus().register_lane(&lane);

        let handlers = handlers(&gateway);
        let h = handlers
            .get("core.status")
            .expect("core.status handler registered");
        let reply =
            h("core.status", &serde_json::json!({})).expect("healthy core.status returns Ok");
        let v: serde_json::Value = reply;
        assert_eq!(v["coreAvailable"], true);
        assert_eq!(v["storeAvailable"], true);
        assert_eq!(v["storeHealth"], "ok");
        assert_eq!(v["protocol"], "airi-channel/1");
        assert!(v.get("authToken").is_none());
        assert!(v.get("token").is_none());
        assert!(v.get("path").is_none());

        // The handler emitted exactly one status.changed event with the same
        // health fields as the reply, and no secret-bearing payload.
        let events = lane.drain();
        assert_eq!(events.len(), 1, "one health snapshot per change");
        let event = &events[0];
        assert_eq!(event.topic, anima_channel::EventTopic::StatusChanged);
        let anima_channel::EventPayload::StatusChanged(data) = &event.data else {
            panic!("expected StatusChanged payload, got {:?}", event.data);
        };
        assert!(data.core_available && data.store_available);
        assert_eq!(data.store_health, "ok");
        assert_eq!(data.seq, 0);
        assert!(data.ts_ms > 0);

        // A second, unchanged RPC must not echo a fresh change event.
        let _ = h("core.status", &serde_json::json!({})).expect("healthy status");
        assert_eq!(lane.len(), 0, "unchanged health must be deduped");

        let dir2 = tempfile::tempdir().unwrap();
        let db = dir2.path().join("airi.sqlite");
        std::fs::create_dir_all(&db).unwrap();
        let core = CoreService::open(Some(dir2.path().to_path_buf()));
        assert!(!core.available());
        let handlers = Gateway::renderer_handlers(
            &core,
            &gateway.publisher,
            &gateway.acp_registry,
            &gateway.config_path,
            &gateway.inner.lock().unwrap().hostname.clone(),
        );
        let h = handlers.get("core.status").unwrap();
        let err = h("core.status", &serde_json::json!({})).expect_err("unavailable must Err");
        assert!(err.starts_with("core unavailable:"), "got: {err}");
        assert!(!err.contains('/'));
        assert!(!err.contains("tmp"));
        assert!(!err.contains(".sqlite"));
        assert_eq!(lane.len(), 0, "an unavailable core emits no status.changed");
    }

    #[test]
    fn settings_roundtrip_via_rpc() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("server-channel");
        let gateway = test_gateway(dir.clone(), dir.join(CERTS_DIR));

        let handlers = handlers(&gateway);
        enable_actions(&gateway);

        // Set a setting
        let set_handler = handlers
            .get("settings.set")
            .expect("settings.set registered");
        let set_payload = serde_json::json!({
            "section": "chat",
            "settings": {
                "sendMode": "enter",
                "suggestMode": "ctrl-enter",
                "streamIdleTimeoutMs": 600000
            }
        });
        let set_reply = set_handler("settings.set", &set_payload).expect("settings.set Ok");
        let set_v: serde_json::Value = set_reply;
        assert_eq!(set_v["ok"], true);

        // Get it back
        let get_handler = handlers
            .get("settings.get")
            .expect("settings.get registered");
        let get_payload = serde_json::json!({ "section": "chat" });
        let get_reply = get_handler("settings.get", &get_payload).expect("settings.get Ok");
        let get_v: serde_json::Value = get_reply;
        assert_eq!(get_v["section"], "chat");
        let settings_str = get_v["settings"].as_str().unwrap();
        let settings: serde_json::Value = serde_json::from_str(settings_str).unwrap();
        assert_eq!(settings.get("sendMode").unwrap(), "enter");
        assert_eq!(settings.get("suggestMode").unwrap(), "ctrl-enter");
    }

    #[test]
    fn control_strip_dispatch_gated_blocks_until_allow_actions() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let dispatch = handlers
            .get("control_strip.dispatch")
            .expect("control_strip.dispatch registered");
        let err = dispatch(
            "control_strip.dispatch",
            &serde_json::json!({ "action": "stage" }),
        )
        .expect_err("gate must block without allowActions");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "got: {err}");
    }

    #[test]
    fn control_strip_dispatch_stage_toggles_stage_window_visible() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let dispatch = handlers
            .get("control_strip.dispatch")
            .expect("control_strip.dispatch registered");
        // Default `stage-window.visible` is true; a bare dispatch toggles it.
        let reply = dispatch(
            "control_strip.dispatch",
            &serde_json::json!({ "action": "stage" }),
        )
        .expect("stage dispatch Ok");
        assert_eq!(
            reply,
            serde_json::json!({ "action": "stage", "visible": false })
        );
        // Round-trips through the canonical settings section.
        let get_handler = handlers
            .get("settings.get")
            .expect("settings.get registered");
        let get_reply = get_handler(
            "settings.get",
            &serde_json::json!({ "section": "stage-window" }),
        )
        .expect("settings.get Ok");
        let stored: serde_json::Value =
            serde_json::from_str(get_reply["settings"].as_str().unwrap()).unwrap();
        assert_eq!(stored["visible"], serde_json::json!(false));
        // Toggle back.
        let reply = dispatch(
            "control_strip.dispatch",
            &serde_json::json!({ "action": "stage" }),
        )
        .expect("stage dispatch Ok");
        assert_eq!(
            reply,
            serde_json::json!({ "action": "stage", "visible": true })
        );
    }

    #[test]
    fn control_strip_dispatch_explicit_visible_sets_caption_open() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let dispatch = handlers
            .get("control_strip.dispatch")
            .expect("control_strip.dispatch registered");
        // Default `captionOpen` is false; explicit visible:true sets it.
        let reply = dispatch(
            "control_strip.dispatch",
            &serde_json::json!({ "action": "caption", "visible": true }),
        )
        .expect("caption dispatch Ok");
        assert_eq!(
            reply,
            serde_json::json!({ "action": "caption", "visible": true })
        );
        let get_handler = handlers
            .get("settings.get")
            .expect("settings.get registered");
        let get_reply = get_handler(
            "settings.get",
            &serde_json::json!({ "section": "control-strip" }),
        )
        .expect("settings.get Ok");
        let stored: serde_json::Value =
            serde_json::from_str(get_reply["settings"].as_str().unwrap()).unwrap();
        assert_eq!(stored["captionOpen"], serde_json::json!(true));
        // Explicit set is idempotent, not a toggle.
        let reply = dispatch(
            "control_strip.dispatch",
            &serde_json::json!({ "action": "caption", "visible": true }),
        )
        .expect("caption dispatch Ok");
        assert_eq!(
            reply,
            serde_json::json!({ "action": "caption", "visible": true })
        );
    }

    #[test]
    fn control_strip_dispatch_unknown_action_is_typed_error() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let dispatch = handlers
            .get("control_strip.dispatch")
            .expect("control_strip.dispatch registered");
        // Catalog ids without a daemon-owned effect are rejected, never
        // silently ok.
        for action in ["chat", "mic", "actor", "atmosphere", "nope", ""] {
            let err = dispatch(
                "control_strip.dispatch",
                &serde_json::json!({ "action": action }),
            )
            .expect_err("unknown action must Err");
            assert_eq!(
                err,
                format!("control_strip.dispatch: unknown action: {action}"),
                "action {action:?}"
            );
        }
        // Malformed payloads fail closed too.
        let err = dispatch("control_strip.dispatch", &serde_json::json!({}))
            .expect_err("missing action must Err");
        assert_eq!(err, "invalid request");
        let err = dispatch(
            "control_strip.dispatch",
            &serde_json::json!({ "action": "stage", "visible": "yes" }),
        )
        .expect_err("non-bool visible must Err");
        assert_eq!(err, "invalid request");
    }

    #[test]
    fn chat_send_uses_stored_provider_and_model() {
        let _turn_guard = lock_chat_turns();
        use std::sync::{mpsc, Arc};

        struct SelectionCapture {
            seen: mpsc::Sender<(String, String)>,
        }
        #[async_trait::async_trait]
        impl anima_llm::ChatProvider for SelectionCapture {
            fn id(&self) -> &str {
                "chosen"
            }
            async fn models(&self) -> Result<Vec<anima_llm::ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(
                &self,
                req: anima_llm::ChatRequest,
            ) -> Result<anima_llm::ChatStream, anima_llm::LlmError> {
                let _ = self.seen.send((self.id().to_string(), req.model.clone()));
                Ok(Box::pin(futures_util::stream::iter(vec![Ok(
                    anima_llm::ChatChunk::finish("stop"),
                )])))
            }
        }

        let (gateway, _tmp) = isolated_gateway();
        let (tx, rx) = mpsc::channel();
        let svc = gateway.core.chat_service().unwrap();
        svc.providers.lock().unwrap().insert(
            "chosen".to_string(),
            Arc::new(SelectionCapture { seen: tx }),
        );
        let db = gateway.core.db().unwrap();
        anima_store::ProviderRepo::new(db)
            .upsert(&anima_store::StoredProvider {
                id: "chosen".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "stored-model" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        handlers.get("chat.send").unwrap()(
            "chat.send",
            &serde_json::json!({ "sessionId": "selection-session", "content": "hello" }),
        )
        .expect("chat.send Ok");
        let (provider_id, model) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(provider_id, "chosen");
        assert_eq!(model, "stored-model");
    }

    #[test]
    fn providers_list_never_contains_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("server-channel");
        let gateway = test_gateway(dir.clone(), dir.join(CERTS_DIR));

        let handlers = handlers(&gateway);
        let handler = handlers
            .get("providers.list")
            .expect("providers.list registered");
        let reply = handler("providers.list", &serde_json::json!({})).expect("providers.list Ok");
        let v: serde_json::Value = reply;

        // Check the serialized reply has no secret-bearing fields
        let obj = v.as_object().unwrap();
        let providers = obj.get("providers").and_then(|p| p.as_array());
        if let Some(providers) = providers {
            for provider in providers {
                let p = provider.as_object().unwrap();
                assert!(
                    !p.contains_key("apiKey"),
                    "apiKey must not be in provider list"
                );
                assert!(
                    !p.contains_key("api_key"),
                    "api_key must not be in provider list"
                );
                assert!(
                    !p.contains_key("secret"),
                    "secret must not be in provider list"
                );
                assert!(
                    !p.contains_key("token"),
                    "token must not be in provider list"
                );
                assert!(
                    !p.contains_key("config"),
                    "config must not be in provider list"
                );
            }
        }
    }

    #[test]
    fn vault_status_never_contains_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("server-channel");
        let gateway = test_gateway(dir.clone(), dir.join(CERTS_DIR));

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let handler = handlers
            .get("vault.status")
            .expect("vault.status registered");
        let reply = handler("vault.status", &serde_json::json!({})).expect("vault.status Ok");
        let v: serde_json::Value = reply;

        // Check the serialized reply has no secret-bearing fields
        let obj = v.as_object().unwrap();
        assert!(!obj.contains_key("apiKey"));
        assert!(!obj.contains_key("secret"));
        assert!(!obj.contains_key("token"));
        assert!(!obj.contains_key("config"));
        assert!(!obj.contains_key("keys"));
        assert!(!obj.contains_key("ciphertext"));
    }

    #[test]
    fn vault_secret_key_policy_matches_rust_constants() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let h = handlers
            .get("vault.secret_key_policy")
            .expect("vault.secret_key_policy registered");
        let reply = h("vault.secret_key_policy", &serde_json::json!({})).expect("policy Ok");

        use anima_core::providers::{
            is_secret_argv_flag, SECRET_ARGV_FLAG_SUBSTRINGS, SECRET_CONFIG_KEY_SUBSTRINGS,
            SECRET_CONFIG_KEY_SUFFIXES, SECRET_STORAGE_KEY_PREFIXES, SECRET_STORAGE_KEY_SUBSTRINGS,
        };
        assert_eq!(
            reply["substrings"],
            serde_json::json!(SECRET_CONFIG_KEY_SUBSTRINGS)
        );
        assert_eq!(
            reply["suffixes"],
            serde_json::json!(SECRET_CONFIG_KEY_SUFFIXES)
        );
        assert_eq!(
            reply["storage_substrings"],
            serde_json::json!(SECRET_STORAGE_KEY_SUBSTRINGS)
        );
        assert_eq!(
            reply["storage_prefixes"],
            serde_json::json!(SECRET_STORAGE_KEY_PREFIXES)
        );
        // The argv flag rule is published from the same constants the
        // masker uses; its examples agree with the live predicate.
        assert_eq!(
            reply["argv_secret_flags"]["substrings"],
            serde_json::json!(SECRET_ARGV_FLAG_SUBSTRINGS)
        );
        for example in reply["argv_secret_flags"]["examples"].as_array().unwrap() {
            let flag = example["flag"].as_str().unwrap();
            assert_eq!(
                example["is_secret"].as_bool().unwrap(),
                is_secret_argv_flag(flag),
                "argv example check for {flag}"
            );
        }
        assert!(reply["argv_secret_flags"]["examples"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["flag"] == "--token" && e["is_secret"] == true));
        assert!(reply["argv_secret_flags"]["examples"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["flag"] == "--port" && e["is_secret"] == false));

        // Only the policy itself: no stored key names, values or config blobs.
        let obj = reply.as_object().unwrap();
        let mut fields: Vec<_> = obj.keys().cloned().collect();
        fields.sort();
        assert_eq!(
            fields,
            [
                "argv_secret_flags",
                "examples",
                "rule",
                "storage_prefixes",
                "storage_substrings",
                "substrings",
                "suffixes"
            ]
        );
        assert!(obj["rule"].as_str().unwrap().contains("Normalize"));
    }

    #[test]
    fn vault_secret_key_policy_classifies_unknown_secret_shapes() {
        use anima_core::providers::{is_secret_config_key, is_secret_key};

        // Renamed/unknown spellings are caught by the shared policy, including
        // wire (camelCase) and stored (snake_case) forms of the same key.
        for (key, expected) in [
            ("hf_token", true),
            ("x-new-api-key", true),
            ("X-New-Token", true),
            ("customBearerHeader", true),
            ("AUTHORIZATION", true),
            ("client_secret", true),
            ("apiKey", true),
            ("api_key", true),
            // Each row pins one published substring pattern: deleting it from
            // the reported policy must fail this test.
            ("dbPassword", true),
            ("awsCredentialChain", true),
            ("authHeader", true),
            ("s3Endpoint", false),
            ("model", false),
        ] {
            assert_eq!(
                is_secret_config_key(key),
                expected,
                "classification of {key}"
            );
        }

        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let reply = handlers.get("vault.secret_key_policy").unwrap()(
            "vault.secret_key_policy",
            &serde_json::json!({}),
        )
        .expect("policy Ok");
        // Storage-key shapes: credential-bearing leaves are excluded, ordinary
        // neighbours in the same branch stay syncable.
        for (key, expected) in [
            ("local:peers/device-keypair", true),
            ("local:peers/renamed-identity", false),
            ("local:providers", true),
            ("settings/mcp/config", true),
            ("settings/mcp/server-args", false),
            ("settings/providers/added", false),
            ("cf_newflow_verifier", true),
            ("settings/sync/s3-new-key-id", true),
            ("settings/cloudflare/cfNewAccountId", true),
            ("settings/region", false),
            ("settings/cloudflare/cfSubdomain", false),
        ] {
            assert_eq!(is_secret_key(key), expected, "storage shape of {key}");
        }

        // The documented example checks agree with the Rust classifier.
        for example in reply["examples"].as_array().unwrap() {
            let key = example["key"].as_str().unwrap();
            assert_eq!(
                example["is_secret"].as_bool().unwrap(),
                is_secret_key(key),
                "example check for {key}"
            );
        }
        assert!(reply["examples"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["key"] == "X-New-Token" && e["is_secret"] == true));
        assert!(reply["examples"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["key"] == "settings/mcp/config" && e["is_secret"] == true));
    }

    #[test]
    fn vault_secret_key_policy_needs_no_actions_gate() {
        let (gateway, _tmp) = isolated_gateway();
        // No allowActions key: mutating verbs fail closed in this fixture.
        let handlers = handlers(&gateway);
        let set = handlers.get("settings.set").unwrap();
        let err = set(
            "settings.set",
            &serde_json::json!({ "section": "chat", "settings": {} }),
        )
        .expect_err("mutating verb denied without opt-in");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "got: {err}");

        // The read-only policy verb works without the opt-in, loopback or not.
        let h = handlers.get("vault.secret_key_policy").unwrap();
        h("vault.secret_key_policy", &serde_json::json!({}))
            .expect("read-only policy verb must work without opt-in");
        let remote = handlers_with_hostname(&gateway, "0.0.0.0");
        remote.get("vault.secret_key_policy").unwrap()(
            "vault.secret_key_policy",
            &serde_json::json!({}),
        )
        .expect("read-only policy verb must work on a non-loopback bind");
    }

    #[test]
    fn chat_send_stop_end_to_end() {
        let _turn_guard = lock_chat_turns();
        use anima_llm::{ChatChunk, ChatRequest, ChatStream, ModelInfo};
        use async_trait::async_trait;
        use futures_util::stream;
        use std::sync::Arc;

        /// Provider that never yields a delta (pends forever) — exercises
        /// cancellation via the poll ticker rather than stream completion.
        struct PendingMock;
        #[async_trait]
        impl anima_llm::ChatProvider for PendingMock {
            fn id(&self) -> &str {
                "e2e-stop"
            }
            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(&self, _req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
                Ok(Box::pin(stream::pending::<
                    Result<ChatChunk, anima_llm::LlmError>,
                >()))
            }
        }

        let (gateway, _tmp) = isolated_gateway();

        // Register the never-yielding provider on the daemon-owned ChatService
        // and persist a row so `chat.send` actually starts a generation — a
        // cancel is only honest when something is in flight.
        let svc = gateway.core.chat_service().expect("chat service");
        svc.providers
            .lock()
            .unwrap()
            .insert("e2e-stop".to_string(), Arc::new(PendingMock));
        let db = gateway.core.db().unwrap();
        anima_store::ProviderRepo::new(db)
            .upsert(&anima_store::StoredProvider {
                id: "e2e-stop".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        // The gate reads config.json per call, so opt in before invoking
        // chat.cancel in this fixture (isolated_gateway starts fail-closed).
        enable_actions(&gateway);
        let handlers = handlers(&gateway);

        // Start the stream (pends forever).
        let send = handlers.get("chat.send").expect("chat.send registered");
        let reply = send(
            "chat.send",
            &serde_json::json!({"sessionId":"stop-session","content":"stop me"}),
        )
        .expect("chat.send Ok");
        assert_eq!(reply["accepted"], true);

        // Give the pump a moment to register its cancel flag.
        std::thread::sleep(std::time::Duration::from_millis(50));

        // Cancel -> pump breaks on cancel flag, ChatService::stop halts generation.
        let cancel = handlers.get("chat.cancel").expect("chat.cancel registered");
        let creply = cancel(
            "chat.cancel",
            &serde_json::json!({"session_id":"stop-session"}),
        )
        .expect("chat.cancel Ok");
        assert_eq!(creply["cancelled"], true);
    }

    #[test]
    fn chat_send_stopped_success_emits_no_complete_marker() {
        let _turn_guard = lock_chat_turns();
        use anima_llm::{ChatChunk, ChatRequest, ChatStream, ModelInfo};
        use async_trait::async_trait;
        use futures_util::stream;
        use std::sync::Arc;

        /// Pending stream: cancelling before the first delta yields an Ok
        /// outcome with `assistant_message_id: None` and no MessageDone.
        struct PendingMock;
        #[async_trait]
        impl anima_llm::ChatProvider for PendingMock {
            fn id(&self) -> &str {
                "no-complete-stop"
            }
            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(&self, _req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
                Ok(Box::pin(stream::pending::<
                    Result<ChatChunk, anima_llm::LlmError>,
                >()))
            }
        }

        let (gateway, _tmp) = isolated_gateway();
        let bus = gateway.event_bus();
        let lane = anima_channel::EventLane::new(bus.lane_capacity());
        lane.subscribe(&[anima_channel::EventTopic::TokenDelta]);
        bus.register_lane(&lane);

        let svc = gateway.core.chat_service().unwrap();
        svc.providers
            .lock()
            .unwrap()
            .insert("no-complete-stop".to_string(), Arc::new(PendingMock));
        anima_store::ProviderRepo::new(gateway.core.db().unwrap())
            .upsert(&anima_store::StoredProvider {
                id: "no-complete-stop".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let send = handlers.get("chat.send").unwrap();
        assert_eq!(
            send(
                "chat.send",
                &serde_json::json!({"sessionId":"no-complete-session","content":"stop me"}),
            )
            .unwrap()["accepted"],
            true
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
        let cancel = handlers.get("chat.cancel").unwrap();
        assert_eq!(
            cancel(
                "chat.cancel",
                &serde_json::json!({"session_id":"no-complete-session"}),
            )
            .unwrap()["cancelled"],
            true
        );

        // Let the detached turn unwind; its stop signal must end the pump
        // without publishing a `complete` terminal marker.
        std::thread::sleep(std::time::Duration::from_millis(200));
        let markers: Vec<_> = lane
            .drain()
            .into_iter()
            .filter_map(|ev| match ev.data {
                anima_channel::EventPayload::TokenDelta(d) if d.final_ => Some(d.reason),
                _ => None,
            })
            .collect();
        assert_eq!(markers, vec![Some("cancelled".to_string())]);
    }

    #[test]
    fn mcp_acp_handler_enforces_server_deadline() {
        let start = Instant::now();
        let err = with_mcp_acp_deadline(Duration::from_millis(200), |deadline| {
            while !deadline.expired() {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(serde_json::json!({}))
        })
        .expect_err("handler must be bounded by the server deadline");
        assert!(err.contains("server deadline"));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn mcp_acp_deadline_signals_worker_to_stop() {
        let (exit_tx, exit_rx) = std::sync::mpsc::channel();
        let err = with_mcp_acp_deadline(Duration::from_millis(100), move |deadline| {
            while !deadline.expired() {
                std::thread::sleep(Duration::from_millis(1));
            }
            let result = deadline.check(Ok(serde_json::json!({"finished": true})));
            let _ = exit_tx.send(result.is_err());
            result
        })
        .expect_err("handler must be bounded by the server deadline");
        assert!(err.contains("server deadline"));
        // The worker must unwind on cancellation, not stay live holding its
        // MCP/ACP client; a result rejected by `check` proves it exited
        // through the cancellation path.
        assert_eq!(
            exit_rx.recv_timeout(Duration::from_secs(2)),
            Ok(true),
            "worker did not exit after deadline cancellation"
        );
    }

    #[test]
    fn apply_reply_reports_bound_tls_not_persisted_flag() {
        anima_channel::install_default_crypto_provider();
        let (gateway, _tmp) = fresh_gateway();
        // TLS enabled: the reply must say `{}`, not `null`, or clients fall
        // back to ws://. Use an explicit flag on loopback so the test is
        // deterministic across hosts (no reliance on a bindable LAN IP).
        let reply = gateway.handle(&GatewayRequest::Apply(r#"{"tlsConfig":{}}"#.into()));
        let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(v["websocketTlsConfig"], serde_json::json!({}));
        assert_eq!(get_json(&gateway)["tlsEnabled"], true);
        // Disable TLS: plaintext is restored and reported as null.
        let reply = gateway.handle(&GatewayRequest::Apply(
            r#"{"websocketTlsConfig":null}"#.into(),
        ));
        let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert!(v["websocketTlsConfig"].is_null());
        assert_eq!(get_json(&gateway)["tlsEnabled"], false);
    }

    #[test]
    fn execution_verbs_are_denied_by_default() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        for method in [
            "chat.cancel",
            "sessions.import",
            "mcp.list_servers",
            "mcp.tools_list",
            "mcp.tools_call",
            "mcp.config.set",
            "mcp.test",
            "discord.start",
            "discord.stop",
            "acp.run",
            "acp.prompt",
            "acp.list_sessions",
            "acp.cancel",
            "acp.answer_permission",
            "acp.create_session",
            "acp.load_session",
            "acp.resume_session",
            "acp.close_session",
            "acp.delete_session",
            "acp.set_mode",
            "acp.set_config_option",
        ] {
            let h = handlers
                .get(method)
                .unwrap_or_else(|| panic!("{method} must stay registered"));
            let err = h(method, &serde_json::json!({}))
                .expect_err("execution verb must be denied by default");
            assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{method}: {err}");
        }
    }

    #[test]
    fn sessions_export_requires_explicit_session_id() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let import = handlers
            .get("sessions.import")
            .expect("sessions.import registered");
        let export = handlers
            .get("sessions.export")
            .expect("sessions.export registered");

        fn snapshot(id: &str, title: &str, message_id: &str, content: &str) -> String {
            format!(
                "{}\n{}\n",
                serde_json::json!({
                    "type": "session",
                    "session": {
                        "id": id,
                        "title": title,
                        "created_at": 1,
                        "updated_at": 10,
                        "metadata": {},
                    },
                }),
                serde_json::json!({
                    "type": "message",
                    "message": {
                        "id": message_id,
                        "session_id": id,
                        "role": "user",
                        "content": content,
                        "created_at": 10,
                        "metadata": {},
                    },
                }),
            )
        }

        for (id, title, message_id, content) in [
            ("", "Empty", "m-empty", "empty-body"),
            (" padded ", "Padded", "m-padded", "padded-body"),
        ] {
            let reply = import(
                "sessions.import",
                &serde_json::json!({ "jsonl": snapshot(id, title, message_id, content) }),
            )
            .expect("import snapshot");
            assert_eq!(reply["status"], "applied");
        }

        for params in [
            serde_json::json!({}),
            serde_json::json!({ "session_id": 42 }),
            serde_json::json!({ "sessionId": "" }),
            serde_json::json!({ "sessionId": " padded " }),
        ] {
            let err = export("sessions.export", &params)
                .expect_err("missing, non-string, or camelCase session_id must fail");
            assert_eq!(err, "missing session_id");
        }

        let empty = export("sessions.export", &serde_json::json!({ "session_id": "" }))
            .expect("explicit empty session_id");
        let empty_jsonl = empty["jsonl"].as_str().expect("jsonl payload");
        let empty_header: serde_json::Value =
            serde_json::from_str(empty_jsonl.lines().next().unwrap()).unwrap();
        assert_eq!(empty_header["session"]["id"], "");
        assert_eq!(empty_header["session"]["title"], "Empty");
        assert!(empty_jsonl.contains("empty-body"));
        assert!(!empty_jsonl.contains("padded-body"));

        let padded = export(
            "sessions.export",
            &serde_json::json!({ "session_id": " padded " }),
        )
        .expect("padded session_id");
        let padded_jsonl = padded["jsonl"].as_str().expect("jsonl payload");
        let padded_header: serde_json::Value =
            serde_json::from_str(padded_jsonl.lines().next().unwrap()).unwrap();
        assert_eq!(padded_header["session"]["id"], " padded ");
        assert_eq!(padded_header["session"]["title"], "Padded");
        assert!(padded_jsonl.contains("padded-body"));
        assert!(!padded_jsonl.contains("empty-body"));
    }

    #[test]
    fn read_only_acp_list_agents_bypasses_actions_gate() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let h = handlers.get("acp.list_agents").expect("registered");
        // Read-only verb: callable without the actions opt-in, and a
        // missing registry reads as an empty list rather than an error.
        let reply = h("acp.list_agents", &serde_json::json!({})).expect("empty registry read");
        assert_eq!(reply, serde_json::json!({ "agents": [] }));
    }

    // Re-enter the round-trip test as an ACP agent only in the spawned process.
    const ACP_AGENT_ARGS: [&str; 4] = [
        "--exact",
        "gateway::tests::acp_registry_reuse_create_prompt_cancel_round_trip",
        "--nocapture",
        "--quiet",
    ];

    fn run_acp_agent(mode: &str) {
        use serde_json::{json, Value};
        use std::io::{BufRead, Write};

        fn send(frame: Value) {
            let mut stdout = std::io::stdout().lock();
            // Keep libtest output on a separate line from each JSON record.
            writeln!(stdout, "\n{frame}").unwrap();
            stdout.flush().unwrap();
        }

        fn chunk(session_id: &Value, text: &str) {
            send(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"sessionId": session_id, "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": text},
                }},
            }));
        }

        // Each agent has a distinct session but reuses permission wire ID 9001.
        let suffix = std::env::var("ANIMA_GATEWAY_ACP_SUFFIX").unwrap_or_else(|_| "1".into());
        let session_id = format!("sess-mock-{suffix}");
        let mut closed_sessions = std::collections::HashSet::new();
        let mut messages = std::io::stdin()
            .lock()
            .lines()
            .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap());
        while let Some(msg) = messages.next() {
            let id = &msg["id"];
            let params = &msg["params"];
            let sid = &params["sessionId"];
            let result = match msg["method"].as_str() {
                Some("initialize") => json!({
                    "protocolVersion": 1,
                    "agentCapabilities": {"loadSession": true},
                    "authMethods": [],
                    "agentInfo": {"name": "mock-agent", "version": "0.0.1"},
                }),
                Some("session/new") => json!({"sessionId": session_id}),
                Some("session/prompt") => {
                    if closed_sessions.contains(sid.as_str().unwrap()) {
                        send(json!({
                            "jsonrpc": "2.0", "id": id,
                            "error": {"code": -32002, "message": "session closed"},
                        }));
                        continue;
                    }
                    if mode == "perm_read" {
                        send(json!({
                            "jsonrpc": "2.0", "id": 9001,
                            "method": "session/request_permission",
                            "params": {
                                "sessionId": sid,
                                "toolCall": {
                                    "toolCallId": "tc-1", "title": "Read file",
                                    "kind": "read", "status": "pending",
                                },
                                "options": [
                                    {"optionId": "allow-1", "name": "Allow once", "kind": "allow_once"},
                                    {"optionId": "reject-1", "name": "Reject once", "kind": "reject_once"},
                                ],
                            },
                        }));
                        let Some(reply) = messages.next() else {
                            return;
                        };
                        let chosen = reply["result"]["outcome"]["optionId"]
                            .as_str()
                            .unwrap_or("cancelled");
                        chunk(sid, chosen);
                    } else {
                        chunk(sid, "echo:");
                        chunk(sid, params["prompt"][0]["text"].as_str().unwrap());
                    }
                    json!({"stopReason": "end_turn"})
                }
                Some(method @ ("session/load" | "session/resume")) => {
                    let load = method == "session/load";
                    if load {
                        chunk(sid, "replayed-history");
                    }
                    let mut result = json!({"modes": {
                        "currentModeId": if load { "agent" } else { "plan" },
                        "availableModes": [
                            {"id": "agent", "name": "Agent"},
                            {"id": "plan", "name": "Plan"},
                        ],
                    }});
                    if load {
                        result["configOptions"] = json!([{"id": "model", "value": "m1"}]);
                    }
                    result
                }
                Some("session/close") => {
                    closed_sessions.insert(sid.as_str().unwrap().to_owned());
                    json!({})
                }
                Some("session/delete") => json!({}),
                Some("session/set_mode") => {
                    assert_eq!(params["modeId"], "plan", "{msg}");
                    json!({})
                }
                Some("session/set_config_option") => json!({
                    "configOptions": [{"id": "model", "value": params["value"]}],
                }),
                Some("session/cancel") => continue,
                _ if id.is_null() => continue,
                _ => {
                    send(json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": {"code": -32601, "message": "mock: unsupported method"},
                    }));
                    continue;
                }
            };
            send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
        }
    }

    #[test]
    fn acp_registry_reuse_create_prompt_cancel_round_trip() {
        if let Ok(mode) = std::env::var("ANIMA_GATEWAY_ACP_FIXTURE") {
            return run_acp_agent(&mode);
        }
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let create = handlers.get("acp.create_session").expect("registered");
        let created = create(
            "acp.create_session",
            &serde_json::json!({
                "command": std::env::current_exe().unwrap(),
                "args": ACP_AGENT_ARGS,
                "env": {"ANIMA_GATEWAY_ACP_FIXTURE": "basic"},
                "timeout": 5,
            }),
        )
        .expect("create_session via registry");
        assert_eq!(created["sessionId"], "sess-mock-1");

        let prompt = handlers.get("acp.prompt").expect("registered");
        let reply = prompt(
            "acp.prompt",
            &serde_json::json!({
                "sessionId": "sess-mock-1",
                "prompt": "hello registry",
                "prompt_timeout": 10,
            }),
        )
        .expect("prompt reuses the live session");
        assert_eq!(reply["sessionId"], "sess-mock-1");
        assert_eq!(reply["stopReason"], "end_turn");
        assert_eq!(reply["finalText"], "echo:hello registry");
        assert_eq!(reply["updateCount"], 2);

        // Second turn on the same handle: still the same live agent.
        let reply = prompt(
            "acp.prompt",
            &serde_json::json!({
                "session_id": "sess-mock-1",
                "prompt": "again",
                "prompt_timeout": 10,
            }),
        )
        .expect("second prompt reuses the live session");
        assert_eq!(reply["finalText"], "echo:again");

        let cancel = handlers.get("acp.cancel").expect("registered");
        let cancelled = cancel(
            "acp.cancel",
            &serde_json::json!({ "sessionId": "sess-mock-1" }),
        )
        .expect("cancel via registry handle");
        assert_eq!(cancelled["ok"], true);

        // Unknown handles fail typed instead of respawning a fake success.
        let err = prompt(
            "acp.prompt",
            &serde_json::json!({ "sessionId": "no-such-session", "prompt": "x" }),
        )
        .expect_err("unknown session must error");
        assert!(err.contains("no-such-session"), "{err}");
        let err = cancel(
            "acp.cancel",
            &serde_json::json!({ "sessionId": "no-such-session" }),
        )
        .expect_err("unknown session cancel must error");
        assert!(err.contains("no-such-session"), "{err}");
    }

    /// Same-connection regression over the production channel socket: ONE
    /// WebSocket authenticates, subscribes `acp.event`, sends `acp.run`
    /// (prompt policy) without blocking, receives the permission event
    /// BEFORE the run reply, answers `allow_session` by the opaque
    /// delivered id on that same socket, and matches both replies by
    /// client `id` in either order. The session then stays live for a
    /// second prompt with no second question, a second distinct agent
    /// (same local wire permission id) routes its reject correctly, and
    /// the mock rejects prompts after an explicit close.
    #[test]
    fn acp_permission_flow_same_connection_survives_turns_and_routes_agents() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let status = get_json(&gateway);
        assert_eq!(
            status["bound"], true,
            "production bind must be live: {status}"
        );
        let port = gateway
            .inner
            .lock()
            .unwrap()
            .server
            .as_ref()
            .expect("bound server handle")
            .port();
        assert_ne!(port, 0, "ephemeral bind must report a real port");
        let token = status["authToken"]
            .as_str()
            .expect("auth token")
            .to_string();
        // Raw-socket client on the surviving pub primitives (TcpStream +
        // anima_channel::{ws,base64,wire}); mirrors the retired
        // GatewayClient semantics: masked client frames, OP_PING->OP_PONG,
        // events buffered while awaiting an RPC reply (read_frame pops
        // them first), rpc() errors carry the server message.
        struct RawWs {
            stream: std::net::TcpStream,
            decoder: anima_channel::ws::FrameDecoder,
            pending: std::collections::VecDeque<anima_channel::GatewayEvent>,
            masks: u32,
            closed: bool,
        }
        impl RawWs {
            fn connect(port: u16) -> Self {
                use std::io::{Read as _, Write as _};
                let addr: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
                let stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(10))
                    .expect("connect to production channel socket");
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .expect("set read timeout");
                stream
                    .set_write_timeout(Some(Duration::from_secs(10)))
                    .expect("set write timeout");
                let mut client = Self {
                    stream,
                    decoder: anima_channel::ws::FrameDecoder::new(
                        anima_channel::ws::MAX_WS_PAYLOAD_BYTES,
                    ),
                    pending: std::collections::VecDeque::new(),
                    masks: 0,
                    closed: false,
                };
                let key = anima_channel::base64::base64_encode(&[
                    0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x18, 0x29, 0x3a, 0x4b, 0x5c, 0x6d,
                    0x7e, 0x0f, 0x10,
                ]);
                let authority = format!("127.0.0.1:{port}");
                let request = format!(
                    "GET /ws HTTP/1.1\r\nHost: {authority}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
                );
                client
                    .stream
                    .write_all(request.as_bytes())
                    .expect("write upgrade request");
                client.stream.flush().expect("flush upgrade request");
                let mut headers = Vec::new();
                let mut byte = [0u8; 1];
                while !headers.windows(4).any(|w| w == b"\r\n\r\n") {
                    client
                        .stream
                        .read_exact(&mut byte)
                        .expect("read upgrade response");
                    headers.push(byte[0]);
                    assert!(
                        headers.len() <= anima_channel::ws::MAX_HTTP_HEADER_BYTES,
                        "upgrade header block too large"
                    );
                }
                let text = String::from_utf8(headers).expect("upgrade headers must be UTF-8");
                let mut lines = text.lines();
                let status_line = lines.next().expect("upgrade status line");
                assert!(
                    status_line
                        .split_whitespace()
                        .nth(1)
                        .is_some_and(|code| code == "101"),
                    "expected 101 upgrade, got {status_line:?}"
                );
                let expected = anima_channel::ws::accept_key(&key);
                let actual = lines
                    .filter_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.trim()
                            .eq_ignore_ascii_case("sec-websocket-accept")
                            .then(|| value.trim().to_string())
                    })
                    .next()
                    .expect("missing Sec-WebSocket-Accept header");
                assert_eq!(actual, expected, "Sec-WebSocket-Accept mismatch");
                client
            }
            fn next_mask(&mut self) -> [u8; 4] {
                self.masks = self.masks.wrapping_add(1);
                self.masks.to_be_bytes()
            }
            fn send_ws(&mut self, opcode: u8, payload: &[u8]) {
                use std::io::Write as _;
                assert!(!self.closed, "client already closed");
                let mask = self.next_mask();
                let frame = anima_channel::ws::encode_frame(opcode, payload, Some(mask));
                self.stream
                    .write_all(&frame)
                    .expect("write ws frame on the one socket");
                self.stream.flush().expect("flush ws frame");
            }
            fn send_json(&mut self, frame: &anima_channel::GatewayClientFrame) {
                let payload = serde_json::to_vec(frame).expect("serialize client frame");
                self.send_ws(anima_channel::ws::OP_TEXT, &payload);
            }
            fn read_ws_frame(&mut self) -> anima_channel::ws::Frame {
                use std::io::Read as _;
                loop {
                    while let Some(frame) = self
                        .decoder
                        .next_frame()
                        .expect("decode ws frame on the one socket")
                    {
                        match frame.opcode {
                            anima_channel::ws::OP_PING => {
                                self.send_ws(anima_channel::ws::OP_PONG, &frame.payload);
                            }
                            anima_channel::ws::OP_PONG => {}
                            anima_channel::ws::OP_CLOSE => {
                                panic!("server sent close frame: {:?}", frame.payload)
                            }
                            anima_channel::ws::OP_TEXT => {
                                assert!(frame.fin, "fragmented frames unsupported");
                                return frame;
                            }
                            opcode => {
                                panic!("unsupported opcode 0x{opcode:x}")
                            }
                        }
                    }
                    let mut buf = [0u8; 4096];
                    let read = self
                        .stream
                        .read(&mut buf)
                        .expect("read ws frame on the one socket");
                    assert!(read > 0, "connection closed without a close frame");
                    self.decoder.push(&buf[..read]);
                }
            }
            fn read_json(&mut self) -> anima_channel::GatewayServerFrame {
                let frame = self.read_ws_frame();
                let text =
                    String::from_utf8(frame.payload).expect("server text frame was not UTF-8");
                serde_json::from_str(&text).expect("invalid server frame JSON")
            }
            fn read_frame(&mut self) -> anima_channel::GatewayServerFrame {
                if let Some(event) = self.pending.pop_front() {
                    return anima_channel::GatewayServerFrame::Event {
                        topic: event.topic,
                        data: event.data,
                        id: event.id,
                    };
                }
                self.read_json()
            }
            fn read_non_event(&mut self) -> anima_channel::GatewayServerFrame {
                loop {
                    match self.read_json() {
                        anima_channel::GatewayServerFrame::Event { topic, data, id } => self
                            .pending
                            .push_back(anima_channel::GatewayEvent { topic, data, id }),
                        frame => return frame,
                    }
                }
            }
            fn authenticate(&mut self, token: &str) {
                self.send_json(&anima_channel::GatewayClientFrame::Auth {
                    auth_token: token.to_string(),
                });
                match self.read_non_event() {
                    anima_channel::GatewayServerFrame::Auth { ok: true } => {}
                    anima_channel::GatewayServerFrame::Error { error } => {
                        panic!("auth failed {}: {}", error.code, error.message)
                    }
                    frame => panic!(
                        "expected auth reply, got {:?}",
                        std::mem::discriminant(&frame)
                    ),
                }
            }
            fn rpc(
                &mut self,
                action: &str,
                payload: Option<serde_json::Value>,
            ) -> Result<serde_json::Value, String> {
                if self.closed {
                    return Err("client already closed".to_string());
                }
                self.send_json(&anima_channel::GatewayClientFrame::Rpc {
                    action: action.to_string(),
                    payload: Some(payload.unwrap_or_else(|| serde_json::json!({}))),
                    id: None,
                });
                match self.read_non_event() {
                    anima_channel::GatewayServerFrame::Rpc {
                        action: reply_action,
                        ok: true,
                        data,
                        error: None,
                        ..
                    } if reply_action == action => Ok(data.unwrap_or(serde_json::Value::Null)),
                    anima_channel::GatewayServerFrame::Rpc {
                        action: reply_action,
                        ok: false,
                        error: Some(error),
                        ..
                    } if reply_action == action => Err(error.message),
                    anima_channel::GatewayServerFrame::Error { error } => Err(error.message),
                    frame => Err(format!(
                        "expected RPC reply for {action}, got {:?}",
                        std::mem::discriminant(&frame)
                    )),
                }
            }
            fn subscribe(
                &mut self,
                topics: &[anima_channel::EventTopic],
            ) -> anima_channel::EventSubscriptionReply {
                let payload = serde_json::json!({
                    "topics": topics.iter().map(|t| t.as_str()).collect::<Vec<_>>()
                });
                let value = self
                    .rpc("event.subscribe", Some(payload))
                    .expect("subscribe acp.event");
                serde_json::from_value(value).expect("invalid event.subscribe reply")
            }
            fn close(&mut self) {
                if self.closed {
                    return;
                }
                let payload = 1000u16.to_be_bytes();
                self.send_ws(anima_channel::ws::OP_CLOSE, &payload);
                self.closed = true;
            }
        }
        let mut client = RawWs::connect(port);
        client.authenticate(&token);
        let subscribed = client.subscribe(&[anima_channel::EventTopic::AcpEvent]);
        assert!(subscribed
            .topics
            .contains(&anima_channel::EventTopic::AcpEvent));

        // Multiplexed single-socket expect: send run tagged id=1, read
        // frames until the permission event arrives, send answer tagged
        // id=2, then collect both replies by id in whichever order the
        // server emits them (run finishes only after the answer lands,
        // so answer-ack normally lands first, but neither is assumed).
        fn send_rpc(client: &mut RawWs, action: &str, payload: serde_json::Value, id: u64) {
            client.send_json(&anima_channel::GatewayClientFrame::Rpc {
                action: action.to_string(),
                payload: Some(payload),
                id: Some(serde_json::json!(id)),
            });
        }
        fn run_and_answer(
            client: &mut RawWs,
            agent_suffix: &str,
            decision: &str,
            expected_session: &str,
            expected_final: &str,
        ) -> String {
            send_rpc(
                client,
                "acp.run",
                serde_json::json!({
                    "command": std::env::current_exe().unwrap(),
                    "args": ACP_AGENT_ARGS,
                    "env": {
                        "ANIMA_GATEWAY_ACP_FIXTURE": "perm_read",
                        "ANIMA_GATEWAY_ACP_SUFFIX": agent_suffix,
                    },
                    "prompt": "please read",
                    "permission_policy": "prompt",
                    "prompt_timeout": 10,
                    "timeout": 5,
                }),
                1,
            );
            let (session_id, request_id) = loop {
                match client.read_frame() {
                    anima_channel::GatewayServerFrame::Event { data, .. } => {
                        let anima_channel::EventPayload::AcpEvent(data) = data else {
                            continue;
                        };
                        if data.kind == anima_channel::AcpEventKind::Permission {
                            break (
                                data.session_id,
                                data.request_id.expect("permission request id"),
                            );
                        }
                    }
                    anima_channel::GatewayServerFrame::Rpc { id, .. } => {
                        panic!("run reply (id={id:?}) arrived before its permission event")
                    }
                    other => panic!("unexpected frame before permission: {other:?}"),
                }
            };
            assert_eq!(session_id, expected_session);
            assert_ne!(
                request_id, "9001",
                "delivered id must be opaque, never the raw wire id"
            );
            send_rpc(
                client,
                "acp.answer_permission",
                serde_json::json!({ "requestId": request_id, "decision": decision }),
                2,
            );
            let mut run_reply = None;
            let mut ack_reply = None;
            while run_reply.is_none() || ack_reply.is_none() {
                match client.read_frame() {
                    anima_channel::GatewayServerFrame::Rpc {
                        action,
                        ok,
                        data,
                        error,
                        id: Some(echo),
                    } if echo == serde_json::json!(1) => {
                        assert_eq!(action, "acp.run");
                        assert!(ok, "run failed: {error:?}");
                        run_reply = data;
                    }
                    anima_channel::GatewayServerFrame::Rpc {
                        action,
                        ok,
                        data,
                        error,
                        id: Some(echo),
                    } if echo == serde_json::json!(2) => {
                        assert_eq!(action, "acp.answer_permission");
                        assert!(ok, "answer failed: {error:?}");
                        ack_reply = data;
                    }
                    anima_channel::GatewayServerFrame::Event { .. } => continue,
                    other => panic!("unexpected frame while collecting replies: {other:?}"),
                }
            }
            let ack = ack_reply.expect("answer ack collected by id");
            assert_eq!(ack["ok"], true);
            assert_eq!(ack["requestId"], request_id);
            let result = run_reply.expect("run reply collected by id");
            assert_eq!(result["sessionId"], expected_session);
            assert_eq!(result["finalText"], expected_final);
            request_id
        }

        let request_id1 =
            run_and_answer(&mut client, "1", "allow_session", "sess-mock-1", "allow-1");

        // Second prompt on the same handle/socket: the allowlist grant
        // survives turn cleanup, so no second permission question arrives;
        // a stray permission event here would desync the rpc() below.
        let second = client
            .rpc(
                "acp.prompt",
                Some(serde_json::json!({
                    "sessionId": "sess-mock-1",
                    "prompt": "please read again",
                    "prompt_timeout": 10,
                })),
            )
            .expect("second prompt on same connection");
        assert_eq!(second["finalText"], "allow-1");

        // Agent 2: distinct session, same local wire permission id.
        let request_id2 = run_and_answer(&mut client, "2", "reject", "sess-mock-2", "reject-1");
        assert_ne!(
            request_id2, request_id1,
            "route keys must be unique per delivery"
        );

        // Already-answered id is unknown now (no stale grants).
        let err = client
            .rpc(
                "acp.answer_permission",
                Some(serde_json::json!({ "requestId": request_id1, "decision": "allow_once" })),
            )
            .expect_err("replayed permission id must error");
        assert!(err.contains("pending"), "{err}");

        // Explicit close drops the handle; the mock also rejects any
        // further prompt on the closed session.
        let closed = client
            .rpc(
                "acp.close_session",
                Some(serde_json::json!({ "sessionId": "sess-mock-1" })),
            )
            .expect("explicit close");
        assert_eq!(closed["acknowledged"], true);
        let err = client
            .rpc(
                "acp.prompt",
                Some(serde_json::json!({
                    "sessionId": "sess-mock-1",
                    "prompt": "after close",
                    "prompt_timeout": 10,
                })),
            )
            .expect_err("prompt after close must error");
        assert!(err.contains("sess-mock-1"), "{err}");
        client.close();
    }

    #[test]
    fn acp_answer_permission_gate_and_typed_errors() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let answer = handlers
            .get("acp.answer_permission")
            .expect("acp.answer_permission registered");
        let err = answer("acp.answer_permission", &serde_json::json!({}))
            .expect_err("missing request id must error");
        assert!(err.contains("missing request_id"), "{err}");
        let err = answer(
            "acp.answer_permission",
            &serde_json::json!({ "requestId": "r-1", "decision": "maybe" }),
        )
        .expect_err("invalid decision must error");
        assert!(err.contains("invalid decision"), "{err}");
        let err = answer(
            "acp.answer_permission",
            &serde_json::json!({ "requestId": "no-such-request", "decision": "allow_once" }),
        )
        .expect_err("unknown permission request must error");
        assert!(err.contains("no pending permission request"), "{err}");
    }

    #[test]
    fn acp_lifecycle_verbs_round_trip_and_drop_handles() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let create = handlers.get("acp.create_session").expect("registered");
        let created = create(
            "acp.create_session",
            &serde_json::json!({
                "command": std::env::current_exe().unwrap(),
                "args": ACP_AGENT_ARGS,
                "env": {"ANIMA_GATEWAY_ACP_FIXTURE": "basic"},
                "timeout": 5,
            }),
        )
        .expect("create_session via registry");
        assert_eq!(created["sessionId"], "sess-mock-1");

        let load = handlers.get("acp.load_session").expect("registered");
        let reply = load(
            "acp.load_session",
            &serde_json::json!({ "sessionId": "sess-mock-1", "cwd": "/tmp" }),
        )
        .expect("load_session via registry handle");
        assert_eq!(reply["sessionId"], "sess-mock-1");
        assert_eq!(reply["updateCount"], 1);
        assert_eq!(reply["updates"][0]["text"], "replayed-history");
        assert_eq!(reply["modes"]["currentModeId"], "agent");
        assert_eq!(reply["configOptions"][0]["value"], "m1");

        let resume = handlers.get("acp.resume_session").expect("registered");
        let reply = resume(
            "acp.resume_session",
            &serde_json::json!({ "session_id": "sess-mock-1" }),
        )
        .expect("resume_session via registry handle");
        assert_eq!(reply["modes"]["currentModeId"], "plan");

        let set_mode = handlers.get("acp.set_mode").expect("registered");
        let reply = set_mode(
            "acp.set_mode",
            &serde_json::json!({ "sessionId": "sess-mock-1", "mode_id": "plan" }),
        )
        .expect("set_mode via registry handle");
        assert_eq!(reply["modeId"], "plan");
        assert_eq!(reply["ok"], true);

        let set_config = handlers.get("acp.set_config_option").expect("registered");
        let reply = set_config(
            "acp.set_config_option",
            &serde_json::json!({
                "sessionId": "sess-mock-1",
                "configId": "model",
                "value": "m2",
            }),
        )
        .expect("set_config_option via registry handle");
        assert_eq!(reply["configId"], "model");
        assert_eq!(reply["configOptions"][0]["value"], "m2");

        // Missing-argument errors are typed before any RPC.
        let err = set_mode(
            "acp.set_mode",
            &serde_json::json!({ "sessionId": "sess-mock-1" }),
        )
        .expect_err("missing mode must error");
        assert!(err.contains("missing mode_id"), "{err}");

        let close = handlers.get("acp.close_session").expect("registered");
        let reply = close(
            "acp.close_session",
            &serde_json::json!({ "sessionId": "sess-mock-1" }),
        )
        .expect("close_session via registry handle");
        assert_eq!(reply["acknowledged"], true);
        assert_eq!(reply["ok"], true);
        // The handle is dropped: further lifecycle calls fail typed.
        let err = set_mode(
            "acp.set_mode",
            &serde_json::json!({ "sessionId": "sess-mock-1", "mode_id": "plan" }),
        )
        .expect_err("closed handle must error");
        assert!(err.contains("no live ACP client owns session"), "{err}");
        let err = close(
            "acp.close_session",
            &serde_json::json!({ "sessionId": "sess-mock-1" }),
        )
        .expect_err("double close must error");
        assert!(err.contains("no live ACP client owns session"), "{err}");

        // delete_session on an unknown handle errors typed (no respawn).
        let delete = handlers.get("acp.delete_session").expect("registered");
        let err = delete(
            "acp.delete_session",
            &serde_json::json!({ "sessionId": "sess-mock-1" }),
        )
        .expect_err("deleted/closed handle must error");
        assert!(err.contains("no live ACP client owns session"), "{err}");
    }

    #[test]
    fn regenerate_token_reports_ok_false_when_rebind_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("server-channel");
        // cert_dir is a *file*, so a TLS bind fails deterministically.
        let cert_dir = tmp.path().join("certs-blocker");
        fs::write(&cert_dir, "not a dir").unwrap();
        let gateway = test_gateway(dir.clone(), cert_dir);
        let mut config = ChannelConfig::healed();
        config.tls_config = Some(serde_json::json!({}));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &gateway.config_path,
            serde_json::to_string_pretty(&config).unwrap(),
        )
        .unwrap();
        gateway.bind_once(&config);
        assert_eq!(get_json(&gateway)["bound"], false);

        let reply = gateway.handle(&GatewayRequest::RegenerateToken);
        let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(
            v["ok"], false,
            "unbound rotation must not look like success"
        );
        assert!(v["error"].as_str().is_some_and(|e| !e.is_empty()));
        assert!(
            v["authToken"].is_null(),
            "never return a token that nothing is listening for"
        );
    }

    #[test]
    fn card_metadata_rpc_persists_explicit_flags() {
        // Isolated store: `fresh_gateway()` intentionally uses the real
        // data dir, which another test run may have already written to.
        let (gateway, _tmp) = isolated_gateway();

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let defaults = handlers
            .get("cards.metadata")
            .expect("cards.metadata registered");
        let reply = defaults("cards.metadata", &serde_json::json!({ "id": "card-1" }))
            .expect("default metadata read");
        assert_eq!(
            reply,
            serde_json::json!({ "id": "card-1", "liked": false, "bookmarked": false })
        );

        let set = handlers
            .get("cards.metadata.set")
            .expect("cards.metadata.set registered");
        let reply = set(
            "cards.metadata.set",
            &serde_json::json!({ "id": "card-1", "liked": true, "bookmarked": true }),
        )
        .expect("metadata write");
        assert_eq!(
            reply,
            serde_json::json!({ "id": "card-1", "liked": true, "bookmarked": true })
        );

        // Explicit booleans, not flips: writing `false` for liked keeps the
        // bookmarked flag intact.
        let reply = set(
            "cards.metadata.set",
            &serde_json::json!({ "id": "card-1", "liked": false, "bookmarked": true }),
        )
        .expect("second metadata write");
        assert_eq!(
            reply,
            serde_json::json!({ "id": "card-1", "liked": false, "bookmarked": true })
        );

        let reply = defaults("cards.metadata", &serde_json::json!({ "id": "card-1" }))
            .expect("metadata read-back");
        assert_eq!(
            reply,
            serde_json::json!({ "id": "card-1", "liked": false, "bookmarked": true })
        );

        assert!(
            set(
                "cards.metadata.set",
                &serde_json::json!({ "id": "card-1", "liked": "yes", "bookmarked": true }),
            )
            .is_err(),
            "non-boolean flags must be rejected"
        );
    }

    #[test]
    fn cards_list_get_roundtrip_full_fidelity() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let create = handlers
            .get("cards.create")
            .expect("cards.create registered");
        let doc = serde_json::json!({
            "spec": "chara_card_v2",
            "data": {
                "name": "Aria",
                "description": "test",
                "extensions": { "airi": { "model": "vrm" } },
                "x_unknown": 42
            }
        });
        let created = create(
            "cards.create",
            &serde_json::json!({ "name": "Aria", "document": doc }),
        )
        .unwrap();
        let id = created["id"].as_str().unwrap();
        let list = handlers.get("cards.list").unwrap();
        let listed = list("cards.list", &serde_json::json!({})).unwrap();
        assert_eq!(listed["cards"][0]["id"], id);
        assert_eq!(listed["cards"][0]["name"], "Aria");
        let get = handlers.get("cards.get").unwrap();
        let got = get("cards.get", &serde_json::json!({ "id": id })).unwrap();
        assert_eq!(got["card"]["data"]["extensions"]["airi"]["model"], "vrm");
        assert_eq!(got["card"]["data"]["x_unknown"], 42);
    }

    // Contract: cards.list uses a keyset cursor so an insertion between pages
    // neither repeats nor skips cards.
    #[test]
    fn cards_list_keyset_cursor_survives_interleaved_create() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let create = handlers.get("cards.create").unwrap();
        let mut created_ids = Vec::new();
        for i in 0..3 {
            let created = create(
                "cards.create",
                &serde_json::json!({
                    "name": format!("Card {i}"),
                    "document": serde_json::json!({ "name": format!("Card {i}") }),
                }),
            )
            .unwrap();
            created_ids.push(created["id"].as_str().unwrap().to_string());
        }
        let list = handlers.get("cards.list").unwrap();
        let first = list("cards.list", &serde_json::json!({ "limit": 2 })).unwrap();
        assert_eq!(first["cards"].as_array().unwrap().len(), 2);
        assert_eq!(first["truncated"], true);
        let cursor = first["cursor"].clone();
        assert!(cursor["updatedAt"].is_i64() && cursor["rowId"].is_i64());

        // A newer card inserted between pages is newer than the cursor, so
        // keyset paging skips it and continues with the older cards.
        create(
            "cards.create",
            &serde_json::json!({
                "name": "Late card",
                "document": serde_json::json!({ "name": "Late card" }),
            }),
        )
        .unwrap();

        let second = list(
            "cards.list",
            &serde_json::json!({ "limit": 2, "cursor": cursor }),
        )
        .unwrap();

        let second_ids: Vec<_> = second["cards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert_eq!(second_ids, vec![created_ids[0].as_str()]);
        assert_eq!(second["truncated"], false);

        // Legacy numeric cursors still mean an offset into the list.
        let legacy = list(
            "cards.list",
            &serde_json::json!({ "limit": 2, "cursor": 2 }),
        )
        .unwrap();
        assert_eq!(legacy["cards"].as_array().unwrap().len(), 2);
    }

    // Legacy numeric cursors must fetch past the offset in SQL: an offset
    // larger than limit+1 used to return an empty page despite more rows.
    #[test]
    fn cards_list_legacy_offset_beyond_fetch_page_returns_rows() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let create = handlers.get("cards.create").unwrap();
        for i in 0..120 {
            create(
                "cards.create",
                &serde_json::json!({
                    "name": format!("Card {i}"),
                    "document": serde_json::json!({ "name": format!("Card {i}") }),
                }),
            )
            .unwrap();
        }
        let list = handlers.get("cards.list").unwrap();
        let reply = list(
            "cards.list",
            &serde_json::json!({ "limit": 50, "cursor": 50 }),
        )
        .unwrap();
        assert_eq!(reply["cards"].as_array().unwrap().len(), 50);
        assert_eq!(reply["truncated"], true);
    }

    #[test]
    fn cards_import_renames_on_collision() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let import = handlers
            .get("cards.import")
            .expect("cards.import registered");
        let doc = serde_json::json!({ "spec": "chara_card_v2", "data": { "name": "Bob" } });
        let first = import("cards.import", &serde_json::json!({ "card": doc })).unwrap();
        assert_eq!(first["renamed"], false);
        let second = import("cards.import", &serde_json::json!({ "card": doc })).unwrap();
        assert_eq!(second["renamed"], true);
        assert_ne!(first["id"], second["id"]);
    }

    #[test]
    fn cards_update_replaces_document() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let create = handlers.get("cards.create").unwrap();
        let created = create("cards.create", &serde_json::json!({ "name": "Old", "document": { "spec": "chara_card_v2", "data": { "name": "Old" } } })).unwrap();
        let id = created["id"].as_str().unwrap();
        let update = handlers.get("cards.update").unwrap();
        let new_doc = serde_json::json!({ "spec": "chara_card_v2", "data": { "name": "New" } });
        let updated = update(
            "cards.update",
            &serde_json::json!({ "id": id, "document": new_doc }),
        )
        .unwrap();
        assert_eq!(updated["updated"], true);
        let get = handlers.get("cards.get").unwrap();
        let got = get("cards.get", &serde_json::json!({ "id": id })).unwrap();
        assert_eq!(got["card"]["data"]["name"], "New");
    }

    #[test]
    fn cards_delete_is_idempotent() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let create = handlers.get("cards.create").unwrap();
        let created = create("cards.create", &serde_json::json!({ "name": "Temp", "document": { "spec": "chara_card_v2", "data": { "name": "Temp" } } })).unwrap();
        let id = created["id"].as_str().unwrap();
        let delete = handlers.get("cards.delete").unwrap();
        let first = delete("cards.delete", &serde_json::json!({ "id": id })).unwrap();
        assert_eq!(first["deleted"], true);
        let second = delete("cards.delete", &serde_json::json!({ "id": id })).unwrap();
        assert_eq!(second["deleted"], false);
    }

    #[test]
    fn card_write_verbs_are_gated() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        for verb in &[
            "cards.create",
            "cards.update",
            "cards.delete",
            "cards.import",
            "cards.outfits.set",
            "onboarding.commit_starter",
        ] {
            let h = handlers
                .get(*verb)
                .unwrap_or_else(|| panic!("{verb} registered"));
            let err = h(verb, &serde_json::json!({})).expect_err("gated verb must deny");
            assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{verb}: {err}");
        }
    }

    #[test]
    fn onboarding_commit_starter_gateway_creates_card_and_flags_atomically() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let set = handlers.get("settings.set").unwrap();
        set(
            "settings.set",
            &serde_json::json!({
                "section": "onboarding",
                "settings": {
                    "onboarding/v3-draft": { "userName": "Ada", "modules": { "speech": false } }
                }
            }),
        )
        .unwrap();

        let commit = handlers
            .get("onboarding.commit_starter")
            .expect("onboarding.commit_starter registered");
        let doc = serde_json::json!({
            "spec": "chara_card_v3",
            "data": { "name": "Aria" }
        });
        let created = commit(
            "onboarding.commit_starter",
            &serde_json::json!({ "name": "Aria", "document": doc }),
        )
        .unwrap();
        assert_eq!(created["name"], "Aria");
        let id = created["id"].as_str().unwrap();

        let get = handlers.get("cards.get").unwrap();
        let got = get("cards.get", &serde_json::json!({ "id": id })).unwrap();
        assert_eq!(got["card"]["data"]["name"], "Aria");

        let settings_get = handlers.get("settings.get").unwrap();
        let reply = settings_get(
            "settings.get",
            &serde_json::json!({ "section": "onboarding" }),
        )
        .unwrap();
        let settings: serde_json::Value =
            serde_json::from_str(reply["settings"].as_str().unwrap()).unwrap();
        assert_eq!(settings["onboarding/v3-completed"], true);
        assert_eq!(settings["onboarding/v3-skipped"], false);
        assert_eq!(settings["onboarding/v3-draft"]["userName"], "Ada");
        assert_eq!(settings["onboarding/v3-draft"]["modules"]["speech"], false);
    }

    #[test]
    fn onboarding_commit_starter_gateway_validation_leaves_store_unchanged() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let commit = handlers
            .get("onboarding.commit_starter")
            .expect("onboarding.commit_starter registered");
        let doc = serde_json::json!({ "spec": "chara_card_v3", "data": { "name": "Aria" } });

        // Blank name and malformed payloads are boundary/core errors: no card
        // row and no completion flag may appear.
        let blank = commit(
            "onboarding.commit_starter",
            &serde_json::json!({ "name": "   ", "document": doc }),
        )
        .unwrap_err();
        assert_eq!(blank, "missing name");
        let malformed = commit(
            "onboarding.commit_starter",
            &serde_json::json!({ "name": "Aria" }),
        )
        .unwrap_err();
        assert_eq!(malformed, "invalid request");

        let list = handlers.get("cards.list").unwrap();
        let listed = list("cards.list", &serde_json::json!({})).unwrap();
        assert_eq!(
            listed["cards"].as_array().unwrap().len(),
            0,
            "failed commits must not create cards"
        );
        let settings_get = handlers.get("settings.get").unwrap();
        let reply = settings_get(
            "settings.get",
            &serde_json::json!({ "section": "onboarding" }),
        )
        .unwrap();
        let settings: serde_json::Value =
            serde_json::from_str(reply["settings"].as_str().unwrap()).unwrap();
        assert_eq!(settings["onboarding/v3-completed"], false);
        assert_eq!(settings["onboarding/v3-skipped"], false);
    }

    #[test]
    fn chat_history_replays_persisted_turns() {
        let (gateway, _tmp) = isolated_gateway();
        gateway.core.chat_send("h1", "first").unwrap();
        gateway.core.chat_send("h1", "second").unwrap();
        gateway.core.chat_send("h2", "other").unwrap();
        let handlers = handlers(&gateway);
        let h = handlers
            .get("chat.history")
            .expect("chat.history registered");
        let reply = h("chat.history", &serde_json::json!({ "session_id": "h1" })).unwrap();
        assert_eq!(reply["sessionId"], "h1");
        let messages = reply["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["content"], "first");
        assert_eq!(messages[1]["content"], "second");
        assert_eq!(messages[0]["sessionId"], "h1");
        h("chat.history", &serde_json::json!({ "session_id": "" }))
            .expect_err("missing session_id must fail");
    }

    #[test]
    fn chat_history_strips_inline_attachment_payloads() {
        let (gateway, _tmp) = isolated_gateway();
        let db = gateway.core.db().expect("isolated core has a db");
        let app = anima_core::AppCore::new(db);
        // Two turns with a ~600 KiB base64 payload each: the unprojected reply
        // would exceed the 1 MiB outgoing WS frame cap.
        let big_data = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            vec![7u8; 600 * 1024],
        );
        let attachments = vec![anima_types::AttachmentDescriptor {
            mime_type: "image/png".into(),
            data: std::sync::Arc::from(vec![7u8; 600 * 1024]),
            file_name: Some("big.png".into()),
            url: Some("file:///big.png".into()),
        }];
        for _ in 0..2 {
            app.append_user_turn_with_attachments("history-b64", "look", &attachments)
                .unwrap();
        }
        // The projection is reply-only: stored messages keep their payload.
        let stored = history_rows(&gateway.core, "history-b64");
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].metadata["attachments"][0]["data"], big_data);

        let handlers = handlers(&gateway);
        let h = handlers
            .get("chat.history")
            .expect("chat.history registered");
        let reply = h(
            "chat.history",
            &serde_json::json!({ "session_id": "history-b64" }),
        )
        .unwrap();
        let wire = serde_json::to_vec(&reply).unwrap();
        assert!(
            (wire.len() as u64) < anima_channel::ws::MAX_WS_PAYLOAD_BYTES,
            "history reply must fit a WS frame"
        );
        let messages = reply["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        for message in messages {
            let attachment = &message["metadata"]["attachments"][0];
            assert_eq!(attachment["mimeType"], "image/png");
            assert_eq!(attachment["fileName"], "big.png");
            assert_eq!(attachment["url"], "file:///big.png");
            assert!(
                attachment.get("data").is_none(),
                "history must not echo base64 payloads"
            );
        }
        assert!(
            !String::from_utf8(wire).unwrap().contains(&big_data),
            "reply still contains the stored base64 payload"
        );
    }

    // Contract: chat.history returns a composite cursor so a truncated newest
    // page can be continued backwards in time.
    #[test]
    fn chat_history_cursor_returns_older_turns() {
        let (gateway, _tmp) = isolated_gateway();
        for content in ["first", "second", "third"] {
            gateway.core.chat_send("hc", content).unwrap();
        }
        let handlers = handlers(&gateway);
        let h = handlers.get("chat.history").unwrap();
        let first = h(
            "chat.history",
            &serde_json::json!({ "session_id": "hc", "limit": 2 }),
        )
        .unwrap();
        assert_eq!(first["truncated"], true);
        let messages = first["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1]["content"], "third");
        let cursor = first["cursor"].clone();
        assert_eq!(cursor["createdAt"], messages[0]["createdAt"]);
        assert_eq!(cursor["rowId"], messages[0]["rowId"]);
        let second = h(
            "chat.history",
            &serde_json::json!({ "session_id": "hc", "limit": 2, "cursor": cursor }),
        )
        .unwrap();
        let older = second["messages"].as_array().unwrap();
        assert_eq!(older.len(), 1);
        assert_eq!(older[0]["content"], "first");
        assert_eq!(second["truncated"], false);
    }

    // Contract: a composite cursor partitions rows that share a timestamp;
    // legacy numeric cursors remain exclusive at that timestamp.
    #[test]
    fn chat_history_composite_cursor_does_not_drop_timestamp_ties() {
        let (gateway, _tmp) = isolated_gateway();
        let db = gateway.core.db().unwrap();
        let seed = gateway.core.chat_send("ties", "seed").unwrap();
        let shared_ts = seed.created_at;
        let repo = anima_store::MessageRepo::new(db);
        for i in 0..4 {
            repo.insert(&anima_store::StoredMessage {
                id: format!("tie-{i}"),
                session_id: "ties".to_string(),
                role: "user".to_string(),
                content: format!("turn-{i}"),
                created_at: shared_ts,
                metadata: serde_json::Value::Null,
            })
            .unwrap();
        }
        let h = handlers(&gateway);
        let h = h.get("chat.history").unwrap();
        let mut collected: Vec<String> = Vec::new();
        let mut cursor = serde_json::Value::Null;
        loop {
            let mut payload = serde_json::json!({ "session_id": "ties", "limit": 2 });
            if !cursor.is_null() {
                payload["cursor"] = cursor.clone();
            }
            let reply = h("chat.history", &payload).unwrap();
            for message in reply["messages"].as_array().unwrap() {
                collected.push(message["content"].as_str().unwrap().to_string());
            }
            cursor = reply["cursor"].clone();
            if !reply["truncated"].as_bool().unwrap() {
                break;
            }
        }
        // Pages walk oldest-first in (createdAt, rowId) order.
        assert_eq!(collected, ["turn-2", "turn-3", "turn-0", "turn-1", "seed"]);

        // A legacy numeric cursor at the shared timestamp skips the whole tie
        // group, as it did before composite cursors existed.
        let legacy = h(
            "chat.history",
            &serde_json::json!({
                "session_id": "ties",
                "limit": 2,
                "cursor": shared_ts,
            }),
        )
        .unwrap();
        assert!(legacy["messages"].as_array().unwrap().is_empty());
    }

    // A crafted cursor that matches many rows must not pin chat.history in
    // its paging loop; the iteration cap reports truncation instead.
    #[test]
    fn chat_history_bounds_paging_when_a_cursor_repeats_created_at() {
        let (gateway, _tmp) = isolated_gateway();
        let db = gateway.core.db().unwrap();
        // chat_send creates the session row (satisfying the FK) and gives us a
        // real timestamp to repeat across the crafted rows.
        let seed = gateway.core.chat_send("pinned", "seed").unwrap();
        let shared_ts = seed.created_at;
        let repo = anima_store::MessageRepo::new(db);
        for i in 0..40 {
            repo.insert(&anima_store::StoredMessage {
                id: format!("pin-{i:02}"),
                session_id: "pinned".to_string(),
                role: "user".to_string(),
                content: format!("turn-{i:02}"),
                created_at: shared_ts,
                metadata: serde_json::Value::Null,
            })
            .unwrap();
        }
        let handlers = handlers(&gateway);
        let h = handlers.get("chat.history").unwrap();
        let reply = h(
            "chat.history",
            &serde_json::json!({
                "session_id": "pinned",
                "limit": 2,
                "cursor": shared_ts + 1,
            }),
        )
        .unwrap();
        assert_eq!(reply["truncated"], true);
        let messages = reply["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        // 10 iterations x (limit + 1) rows = 30 read: the seed plus
        // turn-00..turn-28. Without the cap all 41 rows would be walked and
        // the newest would instead be turn-39/turn-38.
        assert_eq!(messages.last().unwrap()["content"], "turn-28");
    }

    #[test]
    fn providers_save_delete_roundtrip_without_secrets() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let save = handlers.get("providers.save").unwrap();
        let reply = save(
            "providers.save",
            &serde_json::json!({
                "id": "p1",
                "kind": "open-ai-compatible",
                "model": "gpt-x",
                "baseUrl": "https://example.test/v1",
                "apiKey": "TOP-SECRET",
                "enabled": true,
            }),
        )
        .unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["id"], "p1");
        assert!(
            !reply.to_string().contains("TOP-SECRET"),
            "reply must not echo the key"
        );

        let list = handlers.get("providers.list").unwrap();
        let listed = list("providers.list", &serde_json::json!({})).unwrap();
        assert_eq!(listed["providers"][0]["baseUrl"], "https://example.test/v1");
        assert_eq!(listed["providers"][0]["model"], "gpt-x");
        assert!(!listed.to_string().contains("TOP-SECRET"));

        // A partial update must not drop the stored secret.
        save(
            "providers.save",
            &serde_json::json!({ "id": "p1", "kind": "open-ai-compatible", "enabled": false }),
        )
        .unwrap();
        let db = gateway.core.db().unwrap();
        let stored = anima_store::ProviderRepo::new(db)
            .get("p1")
            .unwrap()
            .unwrap();
        assert_eq!(stored.config["api_key"], "TOP-SECRET");
        assert!(!stored.enabled);

        let delete = handlers.get("providers.delete").unwrap();
        let reply = delete("providers.delete", &serde_json::json!({ "id": "p1" })).unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["deleted"], true);
        let listed = list("providers.list", &serde_json::json!({})).unwrap();
        assert_eq!(listed["providers"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn providers_save_patch_cannot_rotate_a_nested_secret() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let save = handlers.get("providers.save").unwrap();
        save(
            "providers.save",
            &serde_json::json!({
                "id": "p2",
                "kind": "open-ai-compatible",
                "model": "gpt-x",
                "enabled": true,
            }),
        )
        .unwrap();

        // Seed a nested secret-shaped key via the store, then PATCH only a
        // non-secret field and confirm the stored secret survives.
        let db = gateway.core.db().unwrap();
        let repo = anima_store::ProviderRepo::new(db);
        let mut stored = repo.get("p2").unwrap().unwrap();
        stored.config["access_token"] = serde_json::json!("STORED-TOKEN");
        repo.upsert(&stored).unwrap();

        save(
            "providers.save",
            &serde_json::json!({ "id": "p2", "kind": "open-ai-compatible", "model": "gpt-y" }),
        )
        .unwrap();
        let after = repo.get("p2").unwrap().unwrap();
        assert_eq!(after.config["access_token"], "STORED-TOKEN");
        assert_eq!(after.config["model"], "gpt-y");
    }

    // Contract: a PATCH that names only a non-secret field must leave every
    // unmentioned stored config entry alone, and must not disturb `enabled`
    // when the payload omits it.
    #[test]
    fn providers_save_partial_update_preserves_unrelated_config_and_enabled() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let save = handlers.get("providers.save").unwrap();
        save(
            "providers.save",
            &serde_json::json!({
                "id": "partial",
                "kind": "open-ai-compatible",
                "model": "gpt-initial",
                "baseUrl": "https://initial.test/v1",
                "enabled": false,
            }),
        )
        .unwrap();

        let db = gateway.core.db().unwrap();
        let repo = anima_store::ProviderRepo::new(db);
        let mut seeded = repo.get("partial").unwrap().unwrap();
        seeded.config["account_id"] = serde_json::json!("acct-7");
        repo.upsert(&seeded).unwrap();

        let reply = save(
            "providers.save",
            &serde_json::json!({
                "id": "partial",
                "kind": "open-ai-compatible",
                "model": "gpt-patched",
            }),
        )
        .unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["id"], "partial");

        let stored = repo.get("partial").unwrap().unwrap();
        assert_eq!(stored.config["model"], "gpt-patched");
        assert_eq!(stored.config["base_url"], "https://initial.test/v1");
        assert_eq!(stored.config["account_id"], "acct-7");
        assert!(
            !stored.enabled,
            "an omitted `enabled` must keep the stored flag, not default to true"
        );

        // The projection reports the same state on the wire.
        let list = handlers.get("providers.list").unwrap();
        let listed = list("providers.list", &serde_json::json!({})).unwrap();
        let row = listed["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "partial")
            .expect("saved provider must be listed");
        assert_eq!(row["model"], "gpt-patched");
        assert_eq!(row["baseUrl"], "https://initial.test/v1");
        assert_eq!(row["enabled"], false);
    }

    // Contract: the same PATCH+rotate sequence over one stored credential —
    // a client-sent apiKey is inert without the opt-in, and replaces the
    // stored secret only with literal `rotateSecrets: true`.
    #[test]
    fn providers_save_secret_rotation_contract() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let save = handlers.get("providers.save").unwrap();
        save(
            "providers.save",
            &serde_json::json!({
                "id": "creds",
                "kind": "open-ai-compatible",
                "model": "gpt-v1",
                "apiKey": "STORED-KEY",
            }),
        )
        .unwrap();

        let db = gateway.core.db().unwrap();
        let repo = anima_store::ProviderRepo::new(db);

        // No opt-in: the stored credential wins over the incoming one.
        save(
            "providers.save",
            &serde_json::json!({
                "id": "creds",
                "kind": "open-ai-compatible",
                "apiKey": "CLIENT-KEY",
            }),
        )
        .unwrap();
        assert_eq!(
            repo.get("creds").unwrap().unwrap().config["api_key"],
            "STORED-KEY"
        );

        // Explicit opt-in: the incoming credential replaces it, keeping the
        // stored key spelling so no second secret field appears.
        save(
            "providers.save",
            &serde_json::json!({
                "id": "creds",
                "kind": "open-ai-compatible",
                "model": "gpt-v2",
                "apiKey": "ROTATED-KEY",
                "rotateSecrets": true,
            }),
        )
        .unwrap();
        let stored = repo.get("creds").unwrap().unwrap();
        assert_eq!(stored.config["api_key"], "ROTATED-KEY");
        assert_eq!(stored.config["model"], "gpt-v2");
        assert!(
            stored.config.get("apiKey").is_none(),
            "rotation must not leave a camelCase duplicate"
        );
        assert!(!stored.config.to_string().contains("CLIENT-KEY"));

        // Neither the stored nor the rotated credential reaches the wire.
        let list = handlers.get("providers.list").unwrap();
        let listed = list("providers.list", &serde_json::json!({})).unwrap();
        let text = listed.to_string();
        assert!(!text.contains("ROTATED-KEY"), "{text}");
        assert!(!text.contains("STORED-KEY"), "{text}");
    }

    // Contract: delete reports whether a row was actually removed, and a
    // second delete of the same id reports `false` instead of failing.
    #[test]
    fn providers_delete_reports_whether_a_row_was_removed() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let save = handlers.get("providers.save").unwrap();
        save(
            "providers.save",
            &serde_json::json!({
                "id": "gone",
                "kind": "open-ai-compatible",
                "model": "gpt-x",
            }),
        )
        .unwrap();

        let delete = handlers.get("providers.delete").unwrap();
        let reply = delete("providers.delete", &serde_json::json!({ "id": "gone" })).unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["deleted"], true);

        let db = gateway.core.db().unwrap();
        let repo = anima_store::ProviderRepo::new(db);
        assert!(repo.get("gone").unwrap().is_none(), "row must be gone");

        let reply = delete("providers.delete", &serde_json::json!({ "id": "gone" })).unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(
            reply["deleted"], false,
            "deleting an unknown id must report false, not fail"
        );

        let list = handlers.get("providers.list").unwrap();
        let listed = list("providers.list", &serde_json::json!({})).unwrap();
        assert_eq!(listed["providers"].as_array().unwrap().len(), 0);
        assert!(
            delete("providers.delete", &serde_json::json!({})).is_err(),
            "a delete without an id must fail"
        );
    }
    // Contract (R-053 residual): an instance-scoped delete removes only the
    // row whose instance_id matches; a mismatch is a no-op report, never a
    // family wipe. Absent instanceId keeps the whole-family behavior above.
    #[test]
    fn providers_delete_instance_scoped_removes_only_matching_instance() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let save = handlers.get("providers.save").unwrap();
        save(
            "providers.save",
            &serde_json::json!({
                "id": "multi",
                "kind": "open-ai-compatible",
                "model": "gpt-x",
                "instanceId": "work",
            }),
        )
        .unwrap();

        let delete = handlers.get("providers.delete").unwrap();
        let miss = delete(
            "providers.delete",
            &serde_json::json!({ "id": "multi", "instanceId": "personal" }),
        )
        .unwrap();
        assert_eq!(miss["ok"], true);
        assert_eq!(
            miss["deleted"], false,
            "non-matching instance must not delete"
        );

        let db = gateway.core.db().unwrap();
        let repo = anima_store::ProviderRepo::new(db);
        assert!(
            repo.get_instance("multi", "work").unwrap().is_some(),
            "sibling instance row must survive an instance-scoped miss"
        );

        let hit = delete(
            "providers.delete",
            &serde_json::json!({ "providerId": "multi", "instance_id": "work" }),
        )
        .unwrap();
        assert_eq!(hit["ok"], true);
        assert_eq!(hit["deleted"], true);
        assert!(
            repo.get_instance("multi", "work").unwrap().is_none(),
            "matching instance row must be removed"
        );

        // Present-but-empty instanceId scopes to the primary row (''):
        // it removes only a primary row, never a named-instance row.
        save(
            "providers.save",
            &serde_json::json!({
                "id": "multi",
                "kind": "open-ai-compatible",
                "model": "gpt-x",
                "instanceId": "",
                "setPrimary": true,
            }),
        )
        .unwrap();
        let primary_hit = delete(
            "providers.delete",
            &serde_json::json!({ "id": "multi", "instanceId": "" }),
        )
        .unwrap();
        assert_eq!(primary_hit["deleted"], true);
        assert!(repo.get("multi").unwrap().is_none());
    }

    #[test]
    fn general_settings_roundtrip_via_rpc() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let set = handlers.get("settings.set").unwrap();
        set(
            "settings.set",
            &serde_json::json!({
                "section": "general",
                "settings": { "language": "de", "disableTransitions": false },
            }),
        )
        .unwrap();
        let get = handlers.get("settings.get").unwrap();
        let reply = get("settings.get", &serde_json::json!({ "section": "general" })).unwrap();
        assert_eq!(reply["section"], "general");
        let settings: serde_json::Value =
            serde_json::from_str(reply["settings"].as_str().unwrap()).unwrap();
        assert_eq!(settings["language"], "de");
        assert_eq!(settings["disableTransitions"], false);
    }

    #[test]
    fn i18n_translate_reports_retired_unimplemented() {
        // wave60 (i18n retire): the verb stays registered but always
        // errors explicitly — clients must not get unknown-verb, and must
        // not silently receive the key echoed back as a "translation".
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let translate = handlers
            .get("i18n.translate")
            .expect("i18n.translate registered");

        let err = translate(
            "i18n.translate",
            &serde_json::json!({ "locale": "en", "key": "settings.title" }),
        )
        .expect_err("retired i18n.translate must error explicitly");
        assert!(
            err.contains("not implemented"),
            "error must name the retirement, got: {err}"
        );
    }

    #[test]
    fn chat_send_uses_requested_session_and_indexes_deltas() {
        let _turn_guard = lock_chat_turns();
        use anima_llm::{ChatChunk, ChatRequest, ChatStream, ModelInfo};
        use async_trait::async_trait;
        use futures_util::stream;
        use std::sync::Arc;

        struct MultiDeltaMock;
        #[async_trait]
        impl anima_llm::ChatProvider for MultiDeltaMock {
            fn id(&self) -> &str {
                "e2e-index"
            }
            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(&self, _req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ChatChunk::text("a")),
                    Ok(ChatChunk::text("b")),
                    Ok(ChatChunk::text("c")),
                ])))
            }
        }

        let (gateway, _tmp) = isolated_gateway();
        let lane = anima_channel::EventLane::new(gateway.publisher().bus().lane_capacity());
        lane.subscribe(anima_channel::EventTopic::ALL);
        gateway.publisher().bus().register_lane(&lane);

        let svc = gateway.core.chat_service().unwrap();
        svc.providers
            .lock()
            .unwrap()
            .insert("e2e-index".to_string(), Arc::new(MultiDeltaMock));
        let db = gateway.core.db().unwrap();
        anima_store::ProviderRepo::new(db)
            .upsert(&anima_store::StoredProvider {
                id: "e2e-index".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "test-model" }),
                enabled: true,
                updated_at: 0,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let send = handlers.get("chat.send").unwrap();
        let reply = send(
            "chat.send",
            &serde_json::json!({ "sessionId": "idx-session", "content": "hi" }),
        )
        .unwrap();
        assert_eq!(reply["sessionId"], "idx-session");
        assert_eq!(reply["accepted"], true);

        let mut indices = Vec::new();
        let mut final_index = None;
        // The turn runs on a background thread with its own Tokio runtime;
        // under parallel test load its terminal event can exceed 1s.
        for _ in 0..2000 {
            for event in lane.drain() {
                if let anima_channel::EventPayload::TokenDelta(d) = event.data {
                    if d.session_id == "idx-session" {
                        if d.final_ {
                            final_index = Some(d.index);
                        } else {
                            indices.push(d.index);
                        }
                    }
                }
            }
            if final_index.is_some() && indices.len() >= 3 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            indices,
            vec![0, 1, 2],
            "per-message token indices must advance"
        );
        assert_eq!(
            final_index,
            Some(3),
            "terminal marker follows the last token"
        );

        // F1: exactly one user turn, in the session id returned by the ack.
        let history = history_rows(&gateway.core, "idx-session");
        let user_turns: Vec<_> = history.iter().filter(|m| m.role == "user").collect();
        assert_eq!(
            user_turns.len(),
            1,
            "send_message persists the user turn once"
        );
        assert_eq!(user_turns[0].content, "hi");
        let sessions = anima_store::SessionRepo::new(gateway.core.db().unwrap())
            .list()
            .unwrap();
        assert_eq!(sessions.len(), 1, "no phantom second session");
    }

    #[test]
    fn rpc_limit_is_clamped() {
        assert_eq!(rpc_limit(&serde_json::json!({}), 50), 50);
        assert_eq!(rpc_limit(&serde_json::json!({ "limit": 3 }), 50), 3);
        assert_eq!(
            rpc_limit(&serde_json::json!({ "limit": u64::MAX }), 50),
            RPC_MAX_LIMIT
        );
        assert_eq!(rpc_limit(&serde_json::json!({ "limit": 0 }), 50), 1);
        assert_eq!(rpc_limit(&serde_json::json!({ "limit": "x" }), 50), 50);
    }

    #[test]
    fn journal_search_finds_matches_beyond_the_oldest_1000_rows() {
        let (gateway, _tmp) = isolated_gateway();
        let repo = anima_store::JournalRepo::new(gateway.core.db().unwrap());
        // Needle is the *oldest* entry, far outside the old 1000-row window.
        repo.append("note", "needle-in-the-oldest-entry", None)
            .unwrap();
        for i in 0..1005 {
            repo.append("note", &format!("filler entry {i}"), None)
                .unwrap();
        }
        let handlers = handlers(&gateway);
        let search = handlers.get("journal.search").unwrap();
        let reply = search(
            "journal.search",
            &serde_json::json!({ "query": "needle-in-the-oldest-entry", "limit": 5 }),
        )
        .unwrap();
        let entries = reply["entries"].as_array().unwrap();
        assert_eq!(
            entries.len(),
            1,
            "matches outside the newest 1000 must be found"
        );
        assert_eq!(entries[0]["content"], "needle-in-the-oldest-entry");
        assert_eq!(reply["truncated"], false);
    }

    // Contract: the no-provider terminal marker carries the assistant message
    // id minted for the turn (the same id the `chat.send` ack returns), so a
    // client keys the error bubble on the turn instead of an anonymous
    // stream-active flag.
    #[test]
    fn chat_send_without_provider_finalizes_with_the_ack_message_id() {
        let _turn_guard = lock_chat_turns();
        let (gateway, _tmp) = isolated_gateway();
        let lane = anima_channel::EventLane::new(gateway.publisher().bus().lane_capacity());
        lane.subscribe(anima_channel::EventTopic::ALL);
        gateway.publisher().bus().register_lane(&lane);

        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let send = handlers.get("chat.send").unwrap();
        let reply = send(
            "chat.send",
            &serde_json::json!({ "sessionId": "no-provider", "content": "hi" }),
        )
        .unwrap();
        let ack_id = reply["messageId"].as_str().unwrap().to_string();
        assert!(!ack_id.is_empty(), "ack must carry an assistant id");

        let mut terminal = None;
        for _ in 0..400 {
            for event in lane.drain() {
                if let anima_channel::EventPayload::TokenDelta(d) = event.data {
                    if d.session_id == "no-provider" && d.final_ {
                        terminal = Some(d);
                    }
                }
            }
            if terminal.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let terminal = terminal.expect("no-provider turn must end with a terminal delta");
        assert_eq!(terminal.message_id, ack_id);
        assert!(terminal.delta.is_empty());
    }

    // Contract: both MCP tool-call spellings run one implementation, so a
    // missing tool name is the same boundary error on either verb.
    #[test]
    fn mcp_tool_call_verbs_share_one_implementation() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        enable_actions(&gateway);
        let method = "mcp.tools_call";
        let handler = handlers
            .get(method)
            .unwrap_or_else(|| panic!("{method} must stay registered"));
        let err = handler(method, &serde_json::json!({ "transport": "stdio" }))
            .expect_err("a call without a tool name must fail");
        assert_eq!(err, "missing tool name (tool/name/tool_name)");
    }

    // Contract: `sessions.list` pages with a default of 50 and clamps a
    // client-supplied limit to `RPC_MAX_LIMIT`.
    #[test]
    fn sessions_list_is_bounded_by_default_and_clamped_limit() {
        let (gateway, _tmp) = isolated_gateway();
        let repo = anima_store::SessionRepo::new(gateway.core.db().unwrap());
        for i in 0..(DEFAULT_LIST_LIMIT + 5) {
            repo.create(&format!("s{i}"), "title").unwrap();
        }
        let handlers = handlers(&gateway);
        let list = handlers.get("sessions.list").unwrap();

        let default = list("sessions.list", &serde_json::json!({})).unwrap();
        assert_eq!(
            default["sessions"].as_array().unwrap().len(),
            DEFAULT_LIST_LIMIT
        );
        assert_eq!(default["truncated"], true);

        let clamped = list("sessions.list", &serde_json::json!({ "limit": u64::MAX })).unwrap();
        assert_eq!(
            clamped["sessions"].as_array().unwrap().len(),
            DEFAULT_LIST_LIMIT + 5,
            "a huge limit clamps to RPC_MAX_LIMIT, above the row count here"
        );
        assert_eq!(clamped["truncated"], false);
    }

    // Contract: sessions.list uses a keyset cursor so an update between pages
    // neither repeats nor skips sessions.
    #[test]
    fn sessions_list_keyset_cursor_survives_interleaved_update() {
        let (gateway, _tmp) = isolated_gateway();
        let repo = anima_store::SessionRepo::new(gateway.core.db().unwrap());
        for i in 0..3 {
            repo.create(&format!("s{i}"), "title").unwrap();
        }
        let handlers = handlers(&gateway);
        let list = handlers.get("sessions.list").unwrap();
        let first = list("sessions.list", &serde_json::json!({ "limit": 2 })).unwrap();
        assert_eq!(first["sessions"].as_array().unwrap().len(), 2);
        assert_eq!(first["truncated"], true);
        let cursor = first["cursor"].clone();
        assert!(cursor["updatedAt"].is_i64() && cursor["rowId"].is_i64());

        // A session updated between pages moves ahead of the cursor; keyset
        // paging skips it instead of repeating an already returned row.
        repo.update("s0", Some("bumped"), None).unwrap();
        let second = list(
            "sessions.list",
            &serde_json::json!({ "limit": 2, "cursor": cursor }),
        )
        .unwrap();
        let first_ids: Vec<_> = first["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        let second_ids: Vec<_> = second["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        assert!(!second_ids.iter().any(|id| first_ids.contains(id)));
        assert_eq!(second["truncated"], false);

        // Legacy numeric cursors still mean an offset into the list.
        let legacy = list(
            "sessions.list",
            &serde_json::json!({ "limit": 2, "cursor": 2 }),
        )
        .unwrap();
        assert_eq!(legacy["sessions"].as_array().unwrap().len(), 1);
    }

    // Legacy numeric cursors must fetch past the offset in SQL: an offset
    // larger than limit+1 used to return an empty page despite more rows.
    #[test]
    fn sessions_list_legacy_offset_beyond_fetch_page_returns_rows() {
        let (gateway, _tmp) = isolated_gateway();
        let repo = anima_store::SessionRepo::new(gateway.core.db().unwrap());
        for i in 0..120 {
            repo.create(&format!("s{i}"), "title").unwrap();
        }
        let handlers = handlers(&gateway);
        let list = handlers.get("sessions.list").unwrap();
        let reply = list(
            "sessions.list",
            &serde_json::json!({ "limit": 50, "cursor": 50 }),
        )
        .unwrap();
        assert_eq!(reply["sessions"].as_array().unwrap().len(), 50);
        assert_eq!(reply["truncated"], true);
    }

    // Contract: `sessions.delete` removes the session and its messages through
    // the daemon-owned store, and reports `false` (not an error) when the
    // session is already gone.
    #[test]
    fn sessions_delete_removes_session_and_messages_and_reports_missing() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        let messages = anima_store::MessageRepo::new(db);
        sessions.create("del-1", "delete me").unwrap();
        messages
            .insert(&anima_store::StoredMessage {
                id: "del-msg-1".into(),
                session_id: "del-1".into(),
                role: "user".into(),
                content: "hi".into(),
                created_at: 1,
                metadata: serde_json::json!({}),
            })
            .unwrap();

        let handlers = handlers(&gateway);
        let delete = handlers.get("sessions.delete").unwrap();

        let reply = delete(
            "sessions.delete",
            &serde_json::json!({ "sessionId": "del-1" }),
        )
        .unwrap();
        assert_eq!(reply["deleted"], true);
        assert!(sessions.get("del-1").unwrap().is_none());
        assert!(messages.list("del-1").unwrap().is_empty());

        // Deleting again is an idempotent success, never an error: the client
        // must be able to clear a stale row without a special case.
        let again = delete(
            "sessions.delete",
            &serde_json::json!({ "sessionId": "del-1" }),
        )
        .unwrap();
        assert_eq!(again["deleted"], false);

        // A malformed request is a typed boundary failure, not an empty-id
        // delete that silently reports `false`.
        let err = delete("sessions.delete", &serde_json::json!({}))
            .expect_err("a request without a session id must fail");
        assert_eq!(err, "invalid request");
    }

    // Contract: `sessions.delete` is a write, so it stays denied until the
    // operator opts in with `allowActions`.
    #[test]
    fn sessions_delete_is_denied_without_actions_opt_in() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let delete = handlers
            .get("sessions.delete")
            .expect("sessions.delete must stay registered");
        let err = delete(
            "sessions.delete",
            &serde_json::json!({ "session_id": "s1" }),
        )
        .expect_err("delete must be denied by default");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{err}");
    }

    // Contract: `sessions.fork` copies only the requested prefix into a new
    // session with fresh message ids and the source's universe metadata.
    #[test]
    fn sessions_fork_copies_message_prefix_with_fresh_ids() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        let messages = anima_store::MessageRepo::new(db);
        sessions.create("fork-src", "source title").unwrap();
        sessions
            .update(
                "fork-src",
                None,
                Some(&serde_json::json!({ "universeId": "u-1" })),
            )
            .unwrap();
        let source_ids = ["fork-m0", "fork-m1", "fork-m2", "fork-m3"];
        for (i, id) in source_ids.iter().enumerate() {
            messages
                .insert(&anima_store::StoredMessage {
                    id: (*id).into(),
                    session_id: "fork-src".into(),
                    role: if i % 2 == 0 { "user" } else { "assistant" }.into(),
                    content: format!("msg-{i}"),
                    created_at: i as i64 + 1,
                    metadata: serde_json::json!({ "i": i }),
                })
                .unwrap();
        }

        let handlers = handlers(&gateway);
        let fork = handlers.get("sessions.fork").unwrap();
        let reply = fork(
            "sessions.fork",
            &serde_json::json!({ "session_id": "fork-src", "at_index": 2 }),
        )
        .unwrap();
        let new_id = reply["session_id"]
            .as_str()
            .expect("fork must return the new session id")
            .to_string();
        assert_ne!(new_id, "fork-src");

        let copied = messages.list(&new_id).unwrap();
        assert_eq!(copied.len(), 2, "only the prefix is copied");
        assert_eq!(copied[0].content, "msg-0");
        assert_eq!(copied[1].content, "msg-1");
        assert_eq!(copied[0].role, "user");
        assert_eq!(copied[1].role, "assistant");
        assert_eq!(copied[0].created_at, 1);
        assert_eq!(copied[1].metadata, serde_json::json!({ "i": 1 }));
        for msg in &copied {
            assert!(!source_ids.contains(&msg.id.as_str()), "fresh message id");
        }
        assert_ne!(copied[0].id, copied[1].id);

        let new_session = sessions.get(&new_id).unwrap().unwrap();
        assert_eq!(new_session.title, "source title");
        assert_eq!(
            new_session.metadata,
            serde_json::json!({ "universeId": "u-1" })
        );
        assert_eq!(messages.list("fork-src").unwrap().len(), 4, "source intact");
    }

    // Contract: `sessions.universe.set` rewrites only `universeId` in the
    // session metadata blob; every sibling key survives and an existing value
    // is overwritten. Snake_case argument spellings are accepted.
    #[test]
    fn sessions_universe_set_overwrites_only_universe_key() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db);
        sessions.create("uni-1", "universe session").unwrap();
        sessions
            .update(
                "uni-1",
                None,
                Some(&serde_json::json!({
                    "universeId": "old-u",
                    "pinned": true,
                    "tags": ["a", "b"],
                })),
            )
            .unwrap();

        let handlers = handlers(&gateway);
        let set = handlers.get("sessions.universe.set").unwrap();
        let reply = set(
            "sessions.universe.set",
            &serde_json::json!({ "session_id": "uni-1", "universe_id": "new-u" }),
        )
        .unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["session_id"], "uni-1");
        assert_eq!(reply["universe_id"], "new-u");

        assert_eq!(
            sessions.get("uni-1").unwrap().unwrap().metadata,
            serde_json::json!({
                "universeId": "new-u",
                "pinned": true,
                "tags": ["a", "b"],
            })
        );
    }

    // Contract: camelCase argument spellings work too, including when the
    // session opened with an empty metadata object.
    #[test]
    fn sessions_universe_set_accepts_camel_case_arguments() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db);
        sessions.create("uni-2", "camel session").unwrap();

        let handlers = handlers(&gateway);
        let set = handlers.get("sessions.universe.set").unwrap();
        let reply = set(
            "sessions.universe.set",
            &serde_json::json!({ "sessionId": "uni-2", "universeId": "camel-u" }),
        )
        .unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["universe_id"], "camel-u");
        assert_eq!(
            sessions.get("uni-2").unwrap().unwrap().metadata,
            serde_json::json!({ "universeId": "camel-u" })
        );
    }

    // Contract: an unknown session (or a bad universe id) fails before any
    // write, so metadata is left untouched.
    #[test]
    fn sessions_universe_set_rejects_unknown_session_and_invalid_id() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db);
        sessions.create("uni-3", "guarded session").unwrap();
        sessions
            .update("uni-3", None, Some(&serde_json::json!({ "keep": "me" })))
            .unwrap();

        let handlers = handlers(&gateway);
        let set = handlers.get("sessions.universe.set").unwrap();
        let err = set(
            "sessions.universe.set",
            &serde_json::json!({ "session_id": "missing", "universe_id": "u" }),
        )
        .expect_err("unknown session must be rejected");
        assert!(err.contains("unknown session"), "{err}");

        for bad in ["", "   ", &"x".repeat(129)] {
            set(
                "sessions.universe.set",
                &serde_json::json!({ "session_id": "uni-3", "universe_id": bad }),
            )
            .expect_err("empty or over-long universe id must be rejected");
        }
        assert_eq!(
            sessions.get("uni-3").unwrap().unwrap().metadata,
            serde_json::json!({ "keep": "me" })
        );
    }

    // Contract: a universe write bumps updated_at (list ordering uses it),
    // trims the id, and never coerces malformed stored metadata to an object.
    #[test]
    fn sessions_universe_set_stamps_updated_at_and_guards_metadata() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        sessions.create("uni-5", "stamped session").unwrap();
        sessions.create("uni-6", "malformed session").unwrap();
        sessions
            .update("uni-6", None, Some(&serde_json::json!([])))
            .unwrap();
        // A fresh row has created_at == updated_at, so >= would prove nothing.
        // Force a stale stamp and require the universe write to bump it.
        db.with_connection(|conn| {
            conn.execute(
                "update sessions set updated_at = 1 where id = 'uni-5'",
                anima_store::params![],
            )?;
            Ok(())
        })
        .unwrap();

        let handlers = handlers(&gateway);
        let set = handlers.get("sessions.universe.set").unwrap();
        let reply = set(
            "sessions.universe.set",
            &serde_json::json!({ "session_id": "uni-5", "universe_id": "  spaced-u  " }),
        )
        .unwrap();
        assert_eq!(reply["universe_id"], "spaced-u");
        let row = sessions.get("uni-5").unwrap().unwrap();
        assert_eq!(row.metadata["universeId"], "spaced-u");
        assert!(row.updated_at > 1, "universe write must stamp updated_at");

        let err = set(
            "sessions.universe.set",
            &serde_json::json!({ "session_id": "uni-6", "universe_id": "u" }),
        )
        .expect_err("non-object metadata must not be coerced away");
        assert!(err.contains("not an object"), "{err}");
        assert_eq!(
            sessions.get("uni-6").unwrap().unwrap().metadata,
            serde_json::json!([])
        );
    }

    // Contract (T3-5b :56): `sessions.universe.set` retags artifacts from
    // the session's previous universe in the same call; other-universe and
    // NULL-scoped rows stay put, and a session with no previous universe
    // moves nothing.
    #[test]
    fn sessions_universe_set_retags_artifacts_from_previous_universe() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        sessions.create("uni-move", "moving session").unwrap();
        sessions
            .update(
                "uni-move",
                None,
                Some(&serde_json::json!({ "universeId": "u-old" })),
            )
            .unwrap();
        sessions.create("uni-fresh", "fresh session").unwrap();

        let journal = anima_store::JournalRepo::new(db.clone());
        let scope = |universe_id: &str| anima_store::JournalScope {
            character_id: Some("hero".to_string()),
            universe_id: Some(universe_id.to_string()),
        };
        journal
            .append_scoped("note", "old entry", None, &scope("u-old"))
            .unwrap();
        journal
            .append_scoped("note", "other entry", None, &scope("u-other"))
            .unwrap();
        journal.append("note", "global entry", None).unwrap();

        let summaries = anima_store::SummaryRepo::new(db.clone());
        let mk = |id: &str, universe_id: Option<&str>| anima_store::StoredSummary {
            id: id.to_string(),
            day: "2026-11-10".to_string(),
            content: format!("body {id}"),
            source_session_ids: vec!["uni-move".to_string()],
            token_estimate: 1,
            created_at: 1,
            character_id: Some("hero".to_string()),
            universe_id: universe_id.map(str::to_string),
        };
        summaries.insert(&mk("sum-old", Some("u-old"))).unwrap();
        summaries.insert(&mk("sum-other", Some("u-other"))).unwrap();
        summaries.insert(&mk("sum-global", None)).unwrap();

        let echoes = anima_store::EchoChipRepo::new(db.clone());
        let mk_chip = |id: &str, universe_id: Option<&str>| anima_store::StoredEchoChip {
            id: id.to_string(),
            character_id: "hero".to_string(),
            universe_id: universe_id.map(str::to_string),
            chip_json: format!("{{\"id\":\"{id}\"}}"),
            created_at: 1,
        };
        echoes
            .insert_chip(&mk_chip("chip-old", Some("u-old")))
            .unwrap();
        echoes
            .insert_chip(&mk_chip("chip-other", Some("u-other")))
            .unwrap();
        echoes.insert_chip(&mk_chip("chip-global", None)).unwrap();

        let handlers = handlers(&gateway);
        let set = handlers.get("sessions.universe.set").unwrap();
        set(
            "sessions.universe.set",
            &serde_json::json!({ "session_id": "uni-move", "universe_id": "u-new" }),
        )
        .unwrap();
        // No previous universeId on uni-fresh: must move nothing.
        set(
            "sessions.universe.set",
            &serde_json::json!({ "session_id": "uni-fresh", "universe_id": "u-fresh" }),
        )
        .unwrap();

        let entries = journal.list_recent(10).unwrap();
        let by_content: Vec<(&str, Option<&str>)> = entries
            .iter()
            .map(|e| (e.content.as_str(), e.universe_id.as_deref()))
            .collect();
        assert!(
            by_content.contains(&("old entry", Some("u-new"))),
            "{by_content:?}"
        );
        assert!(by_content.contains(&("other entry", Some("u-other"))));
        assert!(by_content.contains(&("global entry", None)));

        let rows = summaries.list_by_day("2026-11-10").unwrap();
        let by_id: Vec<(&str, Option<&str>)> = rows
            .iter()
            .map(|r| (r.id.as_str(), r.universe_id.as_deref()))
            .collect();
        assert!(by_id.contains(&("sum-old", Some("u-new"))));
        assert!(by_id.contains(&("sum-other", Some("u-other"))));
        assert!(by_id.contains(&("sum-global", None)));

        let chips = echoes.list_by_character("hero").unwrap();
        let by_id: Vec<(&str, Option<&str>)> = chips
            .iter()
            .map(|c| (c.id.as_str(), c.universe_id.as_deref()))
            .collect();
        assert!(by_id.contains(&("chip-old", Some("u-new"))));
        assert!(by_id.contains(&("chip-other", Some("u-other"))));
        assert!(by_id.contains(&("chip-global", None)));
    }

    // Contract: `sessions.universe.set` is a write, so it stays denied until
    // the operator opts in with `allowActions`.
    #[test]
    fn sessions_universe_set_is_denied_without_actions_opt_in() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let set = handlers
            .get("sessions.universe.set")
            .expect("sessions.universe.set must stay registered");
        let err = set(
            "sessions.universe.set",
            &serde_json::json!({ "session_id": "uni-4", "universe_id": "u" }),
        )
        .expect_err("universe set must be denied by default");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{err}");
    }

    // Contract: `sessions.character.set` rewrites only `characterId` in the
    // session metadata blob; every sibling key survives and an existing value
    // is overwritten. Snake_case argument spellings are accepted.
    #[test]
    fn sessions_character_set_overwrites_only_character_key() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db);
        sessions.create("char-1", "character session").unwrap();
        sessions
            .update(
                "char-1",
                None,
                Some(&serde_json::json!({
                    "characterId": "old-c",
                    "pinned": true,
                    "tags": ["a", "b"],
                })),
            )
            .unwrap();

        let handlers = handlers(&gateway);
        let set = handlers.get("sessions.character.set").unwrap();
        let reply = set(
            "sessions.character.set",
            &serde_json::json!({ "session_id": "char-1", "character_id": "new-c" }),
        )
        .unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["session_id"], "char-1");
        assert_eq!(reply["character_id"], "new-c");

        assert_eq!(
            sessions.get("char-1").unwrap().unwrap().metadata,
            serde_json::json!({
                "characterId": "new-c",
                "pinned": true,
                "tags": ["a", "b"],
            })
        );
    }

    // Contract: camelCase argument spellings work too, including when the
    // session opened with an empty metadata object.
    #[test]
    fn sessions_character_set_accepts_camel_case_arguments() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db);
        sessions.create("char-2", "camel session").unwrap();

        let handlers = handlers(&gateway);
        let set = handlers.get("sessions.character.set").unwrap();
        let reply = set(
            "sessions.character.set",
            &serde_json::json!({ "sessionId": "char-2", "characterId": "camel-c" }),
        )
        .unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["character_id"], "camel-c");
        assert_eq!(
            sessions.get("char-2").unwrap().unwrap().metadata,
            serde_json::json!({ "characterId": "camel-c" })
        );
    }

    // Contract: an unknown session (or a bad character id) fails before any
    // write, so metadata is left untouched.
    #[test]
    fn sessions_character_set_rejects_unknown_session_and_invalid_id() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db);
        sessions.create("char-3", "guarded session").unwrap();
        sessions
            .update("char-3", None, Some(&serde_json::json!({ "keep": "me" })))
            .unwrap();

        let handlers = handlers(&gateway);
        let set = handlers.get("sessions.character.set").unwrap();
        let err = set(
            "sessions.character.set",
            &serde_json::json!({ "session_id": "missing", "character_id": "c" }),
        )
        .expect_err("unknown session must be rejected");
        assert!(err.contains("unknown session"), "{err}");

        for bad in ["", "   ", &"x".repeat(129)] {
            set(
                "sessions.character.set",
                &serde_json::json!({ "session_id": "char-3", "character_id": bad }),
            )
            .expect_err("empty or over-long character id must be rejected");
        }
        assert_eq!(
            sessions.get("char-3").unwrap().unwrap().metadata,
            serde_json::json!({ "keep": "me" })
        );
    }

    // Contract: a character write bumps updated_at (list ordering uses it),
    // trims the id, and never coerces malformed stored metadata to an object.
    #[test]
    fn sessions_character_set_stamps_updated_at_and_guards_metadata() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        sessions.create("char-5", "stamped session").unwrap();
        sessions.create("char-6", "malformed session").unwrap();
        sessions
            .update("char-6", None, Some(&serde_json::json!([])))
            .unwrap();
        // A fresh row has created_at == updated_at, so >= would prove nothing.
        // Force a stale stamp and require the character write to bump it.
        db.with_connection(|conn| {
            conn.execute(
                "update sessions set updated_at = 1 where id = 'char-5'",
                anima_store::params![],
            )?;
            Ok(())
        })
        .unwrap();

        let handlers = handlers(&gateway);
        let set = handlers.get("sessions.character.set").unwrap();
        let reply = set(
            "sessions.character.set",
            &serde_json::json!({ "session_id": "char-5", "character_id": "  spaced-c  " }),
        )
        .unwrap();
        assert_eq!(reply["character_id"], "spaced-c");
        let row = sessions.get("char-5").unwrap().unwrap();
        assert_eq!(row.metadata["characterId"], "spaced-c");
        assert!(row.updated_at > 1, "character write must stamp updated_at");

        let err = set(
            "sessions.character.set",
            &serde_json::json!({ "session_id": "char-6", "character_id": "c" }),
        )
        .expect_err("non-object metadata must not be coerced away");
        assert!(err.contains("not an object"), "{err}");
        assert_eq!(
            sessions.get("char-6").unwrap().unwrap().metadata,
            serde_json::json!([])
        );
    }

    // Contract: `sessions.character.set` is a write, so it stays denied until
    // the operator opts in with `allowActions`.
    #[test]
    fn sessions_character_set_is_denied_without_actions_opt_in() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let set = handlers
            .get("sessions.character.set")
            .expect("sessions.character.set must stay registered");
        let err = set(
            "sessions.character.set",
            &serde_json::json!({ "session_id": "char-4", "character_id": "c" }),
        )
        .expect_err("character set must be denied by default");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{err}");
    }

    #[test]
    fn sessions_fork_empty_prefix_creates_empty_session() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        let messages = anima_store::MessageRepo::new(db);
        sessions.create("empty-src", "source").unwrap();
        messages
            .insert(&anima_store::StoredMessage {
                id: "empty-m0".into(),
                session_id: "empty-src".into(),
                role: "user".into(),
                content: "keep me".into(),
                created_at: 1,
                metadata: serde_json::json!({}),
            })
            .unwrap();

        let handlers = handlers(&gateway);
        let fork = handlers.get("sessions.fork").unwrap();
        let reply = fork(
            "sessions.fork",
            &serde_json::json!({ "session_id": "empty-src", "at_index": 0 }),
        )
        .unwrap();
        let new_id = reply["session_id"].as_str().unwrap();
        assert_ne!(new_id, "empty-src");
        assert!(sessions.get(new_id).unwrap().is_some());
        assert!(messages.list(new_id).unwrap().is_empty());
        assert_eq!(messages.list("empty-src").unwrap().len(), 1);
    }

    #[test]
    fn sessions_fork_without_at_index_copies_whole_history() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        let messages = anima_store::MessageRepo::new(db);
        sessions.create("full-src", "source").unwrap();
        for i in 0..3 {
            messages
                .insert(&anima_store::StoredMessage {
                    id: format!("full-m{i}"),
                    session_id: "full-src".into(),
                    role: "user".into(),
                    content: format!("msg-{i}"),
                    created_at: i,
                    metadata: serde_json::json!({}),
                })
                .unwrap();
        }

        let handlers = handlers(&gateway);
        let fork = handlers.get("sessions.fork").unwrap();
        let reply = fork(
            "sessions.fork",
            &serde_json::json!({ "session_id": "full-src" }),
        )
        .unwrap();
        let new_id = reply["session_id"].as_str().unwrap();
        assert_eq!(messages.list(new_id).unwrap().len(), 3, "full history fork");
    }

    #[test]
    fn sessions_fork_rejects_invalid_at_index() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let sessions = anima_store::SessionRepo::new(gateway.core.db().unwrap());
        sessions.create("invalid-src", "source").unwrap();
        let handlers = handlers(&gateway);
        let fork = handlers.get("sessions.fork").unwrap();
        for bad in [serde_json::json!(-1), serde_json::json!("x")] {
            let err = fork(
                "sessions.fork",
                &serde_json::json!({ "session_id": "invalid-src", "at_index": bad }),
            )
            .expect_err("invalid at_index must be rejected");
            assert!(err.contains("invalid at_index"), "{err}");
        }
    }

    #[test]
    fn sessions_fork_rejects_unknown_source() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let sessions = anima_store::SessionRepo::new(gateway.core.db().unwrap());
        sessions.create("known", "source").unwrap();
        let before = sessions.list().unwrap().len();

        let handlers = handlers(&gateway);
        let fork = handlers.get("sessions.fork").unwrap();
        let err = fork(
            "sessions.fork",
            &serde_json::json!({ "session_id": "missing", "at_index": 2 }),
        )
        .expect_err("an unknown source must be rejected");
        assert!(err.contains("unknown session"), "{err}");
        assert_eq!(sessions.list().unwrap().len(), before, "no phantom session");
    }

    // Contract: forking writes data, so it stays denied without `allowActions`.
    #[test]
    fn sessions_fork_is_denied_without_actions_opt_in() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let fork = handlers
            .get("sessions.fork")
            .expect("sessions.fork must stay registered");
        let err = fork(
            "sessions.fork",
            &serde_json::json!({ "session_id": "s1", "at_index": 0 }),
        )
        .expect_err("fork must be denied by default");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{err}");
    }

    // Contract: `sessions.activate` stores the choice in the `settings/chat`
    // blob, merging it with the settings already there.
    #[test]
    fn sessions_activate_persists_active_session_id() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        sessions.create("act-1", "one").unwrap();
        sessions.create("act-2", "two").unwrap();
        // Seed a declared setting plus an undeclared client-only key. The raw
        // write path must preserve both; a typed `settings.set` round-trip
        // would silently drop `customFlag`.
        anima_store::SettingsRepo::new(db.clone())
            .set(
                "settings/chat",
                &serde_json::json!({ "sendMode": "ctrl-enter", "customFlag": true }),
            )
            .unwrap();

        let handlers = handlers(&gateway);
        let activate = handlers.get("sessions.activate").unwrap();
        let reply = activate(
            "sessions.activate",
            &serde_json::json!({ "sessionId": "act-2" }),
        )
        .unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["session_id"], "act-2");

        let blob: serde_json::Value = anima_store::SettingsRepo::new(db)
            .get("settings/chat")
            .unwrap()
            .unwrap();
        assert_eq!(blob["activeSessionId"], "act-2");
        assert_eq!(blob["sendMode"], "ctrl-enter", "partial merge keeps keys");
        assert_eq!(
            blob["customFlag"], true,
            "undeclared key survives the write"
        );
    }

    // Contract: an unknown id is an error and never overwrites the stored
    // choice (the client keeps talking to the previous session).
    #[test]
    fn sessions_activate_rejects_unknown_id_without_clobbering() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        sessions.create("act-known", "known").unwrap();
        let handlers = handlers(&gateway);
        let activate = handlers.get("sessions.activate").unwrap();
        activate(
            "sessions.activate",
            &serde_json::json!({ "session_id": "act-known" }),
        )
        .unwrap();

        let err = activate(
            "sessions.activate",
            &serde_json::json!({ "session_id": "act-gone" }),
        )
        .expect_err("an unknown session must be rejected");
        assert!(err.contains("unknown session"), "{err}");
        let blob: serde_json::Value = anima_store::SettingsRepo::new(db)
            .get("settings/chat")
            .unwrap()
            .unwrap();
        assert_eq!(blob["activeSessionId"], "act-known", "stored id unchanged");
    }

    // Contract: an orphaned stored id heals to the most-populated session, as
    // the Vue recovery bridge does when the active session no longer exists.
    #[test]
    fn sessions_activate_heals_orphaned_stored_id_to_most_populated() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let db = gateway.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        let messages = anima_store::MessageRepo::new(db.clone());
        sessions.create("act-small", "small").unwrap();
        sessions.create("act-big", "big").unwrap();
        for (i, session_id) in ["act-small", "act-big", "act-big", "act-big"]
            .iter()
            .enumerate()
        {
            messages
                .insert(&anima_store::StoredMessage {
                    id: format!("act-msg-{i}"),
                    session_id: (*session_id).into(),
                    role: "user".into(),
                    content: format!("m{i}"),
                    created_at: i as i64 + 1,
                    metadata: serde_json::json!({}),
                })
                .unwrap();
        }
        anima_store::SettingsRepo::new(db.clone())
            .set(
                "settings/chat",
                &serde_json::json!({ "activeSessionId": "act-orphan" }),
            )
            .unwrap();

        let handlers = handlers(&gateway);
        let reply =
            handlers.get("sessions.activate").unwrap()("sessions.activate", &serde_json::json!({}))
                .unwrap();
        assert_eq!(reply["session_id"], "act-big");
        let blob: serde_json::Value = anima_store::SettingsRepo::new(db)
            .get("settings/chat")
            .unwrap()
            .unwrap();
        assert_eq!(blob["activeSessionId"], "act-big", "healed id persisted");
    }

    // Contract: activation writes state, so it stays denied without opt-in.
    #[test]
    fn sessions_activate_is_denied_without_actions_opt_in() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let activate = handlers
            .get("sessions.activate")
            .expect("sessions.activate must stay registered");
        let err = activate("sessions.activate", &serde_json::json!({}))
            .expect_err("activate must be denied by default");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{err}");
    }

    // Contract: the journal scan reads content-only columns, so a large
    // embedding blob is never pulled into memory or deserialized on a search.
    #[test]
    fn journal_search_ignores_embedding_payloads() {
        let (gateway, _tmp) = isolated_gateway();
        let repo = anima_store::JournalRepo::new(gateway.core.db().unwrap());
        let embedding = vec![0.25f32; 4096];
        repo.append("note", "needle-with-embedding", Some(&embedding))
            .unwrap();
        repo.append("note", "plain filler", None).unwrap();

        let handlers = handlers(&gateway);
        let search = handlers.get("journal.search").unwrap();
        let reply = search(
            "journal.search",
            &serde_json::json!({ "query": "needle-with-embedding", "limit": 5 }),
        )
        .unwrap();
        let entries = reply["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["content"], "needle-with-embedding");
        assert_eq!(entries[0]["kind"], "note");
        assert!(
            entries[0]["created_at"].is_i64(),
            "stored timestamp field names are unchanged"
        );
        assert!(
            entries[0].get("embedding").is_none(),
            "search rows are content-only"
        );
        assert_eq!(reply["truncated"], false);
    }

    #[tokio::test]
    async fn journal_append_reaches_prompt_with_one_query_embedding() {
        use anima_core::memory::embedding::{Embedder, EmbeddingError};
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct QueryOnly(AtomicUsize);
        #[async_trait::async_trait]
        impl Embedder for QueryOnly {
            async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
                assert_eq!(texts, &["garden"]);
                self.0.fetch_add(1, Ordering::Relaxed);
                Ok(vec![vec![1.0, 0.0]])
            }
        }
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let append = handlers.get("journal.append").unwrap();
        append(
            "journal.append",
            &serde_json::json!({"content":"garden herbs"}),
        )
        .unwrap();
        let embedder = Arc::new(QueryOnly(AtomicUsize::new(0)));
        let retrieval = anima_core::memory::retrieval::MemoryRetrieval::new(
            gateway.core.db().unwrap(),
            embedder.clone(),
        );
        let scope = anima_store::SummaryScope::default();
        // Live chat path (chat.rs): search_scoped hits filtered at the
        // 0.25 floor; no hit carries the old wrapper's header.
        let lexical = retrieval
            .search_scoped("garden", None, 6, &scope)
            .await
            .unwrap();
        let lexical: Vec<_> = lexical
            .into_iter()
            .filter(|hit| hit.score >= 0.25)
            .collect();
        assert_eq!(lexical.len(), 1);
        assert_eq!(lexical[0].content, "garden herbs");
        assert_eq!(embedder.0.load(Ordering::Relaxed), 0);
        append(
            "journal.append",
            &serde_json::json!({"content":"sunflower pact", "embedding":[1.0, 0.0]}),
        )
        .unwrap();
        let prompt = retrieval
            .search_scoped("garden", None, 6, &scope)
            .await
            .unwrap();
        let prompt: Vec<_> = prompt.into_iter().filter(|hit| hit.score >= 0.25).collect();
        let contents: Vec<&str> = prompt.iter().map(|hit| hit.content.as_str()).collect();
        assert!(contents.contains(&"sunflower pact"), "{contents:?}");
        assert!(contents.contains(&"garden herbs"), "{contents:?}");
        assert_eq!(prompt.len(), 2);
        assert_eq!(embedder.0.load(Ordering::Relaxed), 1);
    }

    /// Seed `card-1` as the active card with
    /// `textJournal.injectJournalContext` set to `inject`, for
    /// journal-intrusion staging tests.
    fn seed_journal_intrusion_card(gateway: &Gateway, inject: bool) {
        let db = gateway.core.db().unwrap();
        anima_store::SettingsRepo::new(db.clone())
            .set(
                "settings/cards",
                &serde_json::json!({ "activeCardId": "card-1" }),
            )
            .unwrap();
        let document = serde_json::json!({
            "spec": "chara_card_v2",
            "data": {
                "name": "Aria",
                "extensions": {
                    "airi": {
                        "textJournal": { "injectJournalContext": inject }
                    }
                }
            }
        });
        anima_store::CardRepo::new(db)
            .insert("card-1", &document.to_string(), "Aria")
            .unwrap();
    }

    fn pending_journal_intrusion(
        gateway: &Gateway,
    ) -> Option<anima_core::chat::StagedJournalMoment> {
        gateway
            .core
            .chat_service()
            .expect("chat service available")
            .pending_journal_intrusion()
    }

    // Contract: with the active card opted into journal injection, an
    // unscoped append stages the entry, a matching-scope append restages
    // it, a different-character append leaves staging untouched, and a
    // blank append fails without staging.
    #[test]
    fn journal_append_stages_intrusion_for_unscoped_and_matching_scope() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        seed_journal_intrusion_card(&gateway, true);
        let handlers = handlers(&gateway);
        let append = handlers.get("journal.append").unwrap();

        let reply = append(
            "journal.append",
            &serde_json::json!({"content": "quiet garden thought"}),
        )
        .unwrap();
        assert!(
            reply["id"].as_str().is_some_and(|id| !id.is_empty()),
            "{reply}"
        );
        let staged = pending_journal_intrusion(&gateway).expect("unscoped append stages");
        assert_eq!(staged.entry_text, "quiet garden thought");
        assert!(staged.timestamp > 0, "staged timestamp: {staged:?}");

        append(
            "journal.append",
            &serde_json::json!({
                "content": "matching scoped thought",
                "character_id": "card-1"
            }),
        )
        .unwrap();
        let staged = pending_journal_intrusion(&gateway).expect("matching scope stages");
        assert_eq!(staged.entry_text, "matching scoped thought");
        assert!(staged.timestamp > 0, "staged timestamp: {staged:?}");

        append(
            "journal.append",
            &serde_json::json!({
                "content": "other character thought",
                "character_id": "other-card"
            }),
        )
        .unwrap();
        assert_eq!(
            pending_journal_intrusion(&gateway),
            Some(staged.clone()),
            "a different-character entry must not stage or clear staging"
        );

        let err = append("journal.append", &serde_json::json!({"content": "  "}))
            .expect_err("blank content must fail the append");
        assert!(err.contains("empty content"), "{err}");
        assert_eq!(
            pending_journal_intrusion(&gateway),
            Some(staged),
            "a failed append must stage nothing"
        );
    }

    // Contract: with journal injection disabled on the active card, no
    // append (unscoped or matching) stages an intrusion.
    #[test]
    fn journal_append_does_not_stage_when_injection_disabled() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        seed_journal_intrusion_card(&gateway, false);
        let handlers = handlers(&gateway);
        let append = handlers.get("journal.append").unwrap();

        append(
            "journal.append",
            &serde_json::json!({"content": "unscoped thought"}),
        )
        .unwrap();
        assert!(pending_journal_intrusion(&gateway).is_none());

        append(
            "journal.append",
            &serde_json::json!({
                "content": "matching scoped thought",
                "character_id": "card-1"
            }),
        )
        .unwrap();
        assert!(pending_journal_intrusion(&gateway).is_none());
    }

    #[test]
    fn journal_append_indexes_scoped_text_and_precomputed_vectors() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let append = handlers.get("journal.append").unwrap();
        let db = gateway.core.db().unwrap();
        let index = anima_store::MemoryEmbeddingRepo::new(db.clone());
        let scope = anima_store::SummaryScope {
            character_id: Some("hero".into()),
            universe_id: Some("story".into()),
        };
        for (text, vector) in [("Miso", vec![0.5_f32, 0.25]), ("garden", vec![])] {
            let mut payload =
                serde_json::json!({"content":text, "character_id":"hero", "universe_id":"story"});
            if !vector.is_empty() {
                payload["embedding"] = serde_json::json!(vector);
            }
            let reply = append("journal.append", &payload).unwrap();
            let rows = index.list_for_prompt(1, None, &scope).unwrap();
            assert_eq!(rows[0].id, reply["id"].as_str().unwrap());
            assert_eq!(rows[0].vector, vector);
            assert_eq!(rows[0].content, text);
        }
        assert_eq!(index.count().unwrap(), 2);
        assert!(index
            .list_for_prompt(2, None, &Default::default())
            .unwrap()
            .is_empty());
        let orphan = db
            .with_connection(|conn| {
                let mut stmt = conn.prepare(
                    "select content, vector from memory_embeddings where kind = ?1 order by created_at desc, rowid desc limit ?2",
                )?;
                let rows = stmt.query_map(anima_store::params!["journal", 2_i64], |row| {
                    let content: String = row.get(0)?;
                    let vector_raw: String = row.get(1)?;
                    let vector: Vec<f32> = serde_json::from_str(&vector_raw).unwrap_or_default();
                    Ok((content, vector))
                })?;
                let mut out = Vec::new();
                for row in rows {
                    out.push(row?);
                }
                Ok(out)
            })
            .unwrap();
        assert_eq!(
            orphan
                .iter()
                .find(|(_, vector)| vector.is_empty())
                .map(|(content, _)| content.as_str()),
            Some("garden")
        );
    }

    #[test]
    fn journal_append_camelcase_scope_stores_scoped_row() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let append = handlers.get("journal.append").unwrap();
        let reply = append(
            "journal.append",
            &serde_json::json!({
                "content": "camel scoped note",
                "characterId": "hero",
                "universeId": "story"
            }),
        )
        .unwrap();
        assert_eq!(reply["character_id"], "hero");
        assert_eq!(reply["universe_id"], "story");

        let search = handlers.get("journal.search").unwrap();
        let scoped = search(
            "journal.search",
            &serde_json::json!({
                "query": "camel scoped note",
                "characterId": "hero",
                "universeId": "story"
            }),
        )
        .unwrap();
        let entries = scoped["entries"].as_array().unwrap();
        assert_eq!(
            entries.len(),
            1,
            "camelCase scope must be searchable: {scoped}"
        );
        assert_eq!(entries[0]["character_id"], "hero");
        assert_eq!(entries[0]["universe_id"], "story");

        let other = search(
            "journal.search",
            &serde_json::json!({
                "query": "camel scoped note",
                "character_id": "other"
            }),
        )
        .unwrap();
        assert_eq!(
            other["entries"].as_array().unwrap().len(),
            0,
            "scoped row must not match a different scope: {other}"
        );
    }

    #[test]
    fn journal_empty_scope_behaves_as_absent() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let append = handlers.get("journal.append").unwrap();
        let reply = append(
            "journal.append",
            &serde_json::json!({
                "content": "empty scope note",
                "character_id": "",
                "universe_id": "   "
            }),
        )
        .unwrap();
        assert!(
            reply["character_id"].is_null(),
            "empty character_id must store NULL-global, got: {reply}"
        );
        assert!(
            reply["universe_id"].is_null(),
            "whitespace universe_id must store NULL-global, got: {reply}"
        );

        let search = handlers.get("journal.search").unwrap();
        let empty_scoped = search(
            "journal.search",
            &serde_json::json!({
                "query": "empty scope note",
                "character_id": "",
                "universeId": "   "
            }),
        )
        .unwrap();
        let entries = empty_scoped["entries"].as_array().unwrap();
        assert_eq!(
            entries.len(),
            1,
            "empty search scope must behave as absent: {empty_scoped}"
        );
        assert!(
            entries[0]["character_id"].is_null(),
            "row must be NULL-global: {entries:?}"
        );
        assert!(
            entries[0]["universe_id"].is_null(),
            "row must be NULL-global: {entries:?}"
        );
    }

    #[test]
    fn journal_whitespace_scope_is_trimmed_for_append_and_search() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let append = handlers.get("journal.append").unwrap();
        let reply = append(
            "journal.append",
            &serde_json::json!({
                "content": "trimmed scope note",
                "character_id": "  hero  ",
                "universe_id": "\tstory "
            }),
        )
        .unwrap();
        assert_eq!(reply["character_id"], "hero");
        assert_eq!(reply["universe_id"], "story");

        let search = handlers.get("journal.search").unwrap();
        let trimmed = search(
            "journal.search",
            &serde_json::json!({
                "query": "trimmed scope note",
                "character_id": " hero ",
                "universeId": " story"
            }),
        )
        .unwrap();
        let entries = trimmed["entries"].as_array().unwrap();
        assert_eq!(
            entries.len(),
            1,
            "trimmed search scope must match trimmed row: {trimmed}"
        );
        assert_eq!(entries[0]["character_id"], "hero");
        assert_eq!(entries[0]["universe_id"], "story");
    }

    #[test]
    fn mutating_verbs_are_denied_without_actions_opt_in() {
        let (gateway, _tmp) = isolated_gateway();
        // No allowActions key: mutating verbs must fail with the actions-
        // disabled prefix, and read-only verbs must still work.
        let handlers = handlers(&gateway);
        for method in [
            "settings.set",
            "journal.append",
            "journal.delete",
            "stmm.rebuild",
            "stmm.upsert",
            "stmm.delete",
            "chat.send",
            "discord.start",
            "discord.stop",
        ] {
            let h = handlers
                .get(method)
                .unwrap_or_else(|| panic!("{method} must stay registered"));
            let err = h(method, &serde_json::json!({}))
                .expect_err("mutating verb must be denied by default");
            assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{method}: {err}");
        }
        let read = handlers.get("core.status").unwrap();
        read("core.status", &serde_json::json!({}))
            .expect("read-only verb must work without opt-in");
    }

    #[test]
    fn actions_gate_maps_to_typed_rpc_error_and_allows_when_opted_in() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = std::sync::Arc::new(handlers(&gateway));

        // Disabled: the daemon returns the actions-disabled prefix, and the
        // channel dispatch maps it to the stable `rpc_actions_disabled` code.
        let set = handlers.get("settings.set").unwrap();
        let err = set(
            "settings.set",
            &serde_json::json!({ "section": "chat", "settings": {} }),
        )
        .expect_err("denied by default");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "got: {err}");
        let rpc_err = anima_channel::dispatch::RpcRegistry::dispatch(
            &anima_channel::RpcContext::new("127.0.0.1", 6121),
            "settings.set",
            &serde_json::json!({ "section": "chat", "settings": {} }),
            &handlers,
        )
        .expect_err("dispatch must surface the refusal");
        assert_eq!(rpc_err.code(), "rpc_actions_disabled");

        // Opt in: the same verb now succeeds.
        enable_actions(&gateway);
        let reply = set(
            "settings.set",
            &serde_json::json!({ "section": "chat", "settings": {} }),
        )
        .expect("allowed when opted in");
        assert_eq!(reply["ok"], true);
    }

    #[test]
    fn actions_gate_rejects_non_boolean_opt_in() {
        let (gateway, _tmp) = isolated_gateway();
        let mut value = serde_json::to_value(ChannelConfig::healed()).unwrap();
        value["allowActions"] = serde_json::json!("true");
        fs::create_dir_all(gateway.config_path.parent().unwrap()).unwrap();
        fs::write(
            &gateway.config_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();
        let handlers = handlers(&gateway);
        let err = handlers.get("journal.append").unwrap()(
            "journal.append",
            &serde_json::json!({ "content": "hi" }),
        )
        .expect_err("string \"true\" must not enable actions");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "got: {err}");
    }

    #[test]
    fn persist_preserves_allow_actions_flag() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions_with_remote(&gateway, Some(serde_json::json!(true)));
        let raw = fs::read_to_string(&gateway.config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["allowActions"], serde_json::json!(true));
        assert_eq!(value["allowRemoteActions"], serde_json::json!(true));
        // A D-Bus-style rewrite (e.g. token rotation) must not drop either flag.
        // ChannelConfig rewrites pass `allow_actions: None`, like `apply` and
        // `regenerate_token` do.
        let mut config = ChannelConfig::healed();
        config.allow_actions = None;
        Gateway::persist(&gateway.config_path, &config).unwrap();
        let raw = fs::read_to_string(&gateway.config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["allowActions"], serde_json::json!(true));
        assert_eq!(value["allowRemoteActions"], serde_json::json!(true));
        // After the rewrite, a non-loopback bind still permits mutating verbs.
        let handlers = handlers_with_hostname(&gateway, "192.168.1.10");
        handlers.get("journal.append").unwrap()(
            "journal.append",
            &serde_json::json!({ "content": "after rotation" }),
        )
        .expect("persist must keep the remote actions opt-in");
    }

    #[test]
    fn actions_gate_denies_mutating_verbs_on_non_loopback_host_without_remote_opt_in() {
        // A LAN/non-loopback bind must NOT keep mutating verbs enabled just
        // because allowActions is true: the bind-specific trust opt-in is
        // required too.
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers_with_hostname(&gateway, "192.168.1.10");
        let err = handlers.get("settings.set").unwrap()(
            "settings.set",
            &serde_json::json!({ "section": "chat", "settings": {} }),
        )
        .expect_err("LAN hostname must deny mutating verbs");
        assert!(
            err.starts_with(ACTIONS_DISABLED_PREFIX),
            "LAN denial must use the actions-disabled prefix: {err}"
        );
        assert!(
            err.contains("allowRemoteActions"),
            "error should name the missing opt-in: {err}"
        );
        assert!(
            !err.contains("authToken"),
            "error must never expose a credential"
        );
    }

    #[test]
    fn actions_gate_allows_mutating_verbs_on_non_loopback_host_with_remote_opt_in() {
        // An authenticated non-loopback client can mutate once the operator
        // has explicitly opted in to actions on that bind.
        let (gateway, _tmp) = isolated_gateway();
        enable_actions_with_remote(&gateway, Some(serde_json::json!(true)));
        let handlers = handlers_with_hostname(&gateway, "192.168.1.10");
        handlers.get("journal.append").unwrap()(
            "journal.append",
            &serde_json::json!({ "content": "remote hi" }),
        )
        .expect("non-loopback + both opt-ins must allow mutating verbs");
    }

    #[test]
    fn actions_gate_rejects_non_boolean_remote_opt_in() {
        // Only literal JSON true enables remote actions: false, a string, a
        // number, and null all fail closed.
        for remote in [
            serde_json::json!(false),
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::Value::Null,
        ] {
            let (gateway, _tmp) = isolated_gateway();
            enable_actions_with_remote(&gateway, Some(remote.clone()));
            let handlers = handlers_with_hostname(&gateway, "192.168.1.10");
            let err = handlers.get("journal.append").unwrap()(
                "journal.append",
                &serde_json::json!({ "content": "hi" }),
            )
            .expect_err("non-boolean remote opt-in must deny mutating verbs");
            assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "got: {err}");
        }
    }

    #[test]
    fn remote_actions_opt_in_never_enables_actions_without_allow_actions() {
        let (gateway, _tmp) = isolated_gateway();
        let mut value = serde_json::to_value(ChannelConfig::healed()).unwrap();
        value["allowActions"] = serde_json::json!(false);
        value["allowRemoteActions"] = serde_json::json!(true);
        fs::write(
            &gateway.config_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();
        for hostname in ["127.0.0.1", "192.168.1.10"] {
            let handlers = handlers_with_hostname(&gateway, hostname);
            let err = handlers.get("journal.append").unwrap()(
                "journal.append",
                &serde_json::json!({ "content": "hi" }),
            )
            .expect_err("remote opt-in must not override allowActions");
            assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "got: {err}");
        }
    }

    #[test]
    fn actions_gate_allows_mutating_verbs_on_loopback_host() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers_with_hostname(&gateway, "127.0.0.1");
        handlers.get("journal.append").unwrap()(
            "journal.append",
            &serde_json::json!({ "content": "hi" }),
        )
        .expect("loopback + opt-in must allow mutating verbs");
    }

    #[test]
    fn live_session_verbs_registered_and_gated() {
        let (gateway, _tmp) = isolated_gateway();
        // Fresh config is fail-closed (`allow_actions` off).
        let handlers = handlers(&gateway);
        for verb in [
            "live_session.connect",
            "live_session.send",
            "live_session.close",
        ] {
            let err = handlers.get(verb).unwrap()(verb, &serde_json::json!({ "sessionId": "s1" }))
                .expect_err("mutating relay verbs must stay gated");
            assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{verb}: {err}");
        }
    }

    #[test]
    fn live_session_connect_without_key_and_with_client_key_fail_cleanly() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let connect = handlers.get("live_session.connect").unwrap();
        // No google-generative-ai row in the isolated store: typed error,
        // no panic, no network attempt.
        let err = connect(
            "live_session.connect",
            &serde_json::json!({ "sessionId": "s1" }),
        )
        .expect_err("absent key must fail cleanly");
        assert!(err.contains("live_session:"), "unexpected error: {err}");
        // A client-supplied key is never accepted.
        let err = connect(
            "live_session.connect",
            &serde_json::json!({ "sessionId": "s1", "apiKey": "CLIENT-KEY" }),
        )
        .expect_err("client-supplied key must be rejected");
        assert!(err.contains("not accepted"), "unexpected error: {err}");
        assert!(
            !err.contains("CLIENT-KEY"),
            "client key must not echo: {err}"
        );
    }

    #[test]
    fn live_session_send_before_connect_and_close_idempotent() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let send_err = handlers.get("live_session.send").unwrap()(
            "live_session.send",
            &serde_json::json!({ "sessionId": "ghost", "message": "{}" }),
        )
        .expect_err("send before connect must be rejected");
        assert!(
            send_err.contains("unknown session"),
            "unexpected: {send_err}"
        );
        let close = handlers.get("live_session.close").unwrap();
        let reply = close(
            "live_session.close",
            &serde_json::json!({ "sessionId": "ghost" }),
        )
        .expect("close must be idempotent");
        assert_eq!(reply["existed"], serde_json::json!(false));
        let reply = close(
            "live_session.close",
            &serde_json::json!({ "sessionId": "ghost" }),
        )
        .expect("second close must stay idempotent");
        assert_eq!(reply["existed"], serde_json::json!(false));
    }

    #[test]
    fn stt_session_verbs_registered_and_gated() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        for verb in [
            "stt_session.connect",
            "stt_session.send",
            "stt_session.close",
        ] {
            let err = handlers.get(verb).unwrap()(verb, &serde_json::json!({}))
                .expect_err("mutating streaming verbs must stay gated");
            assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{verb}: {err}");
        }
    }

    #[test]
    fn stt_session_connect_without_key_and_with_client_key_fail_cleanly() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let connect = handlers.get("stt_session.connect").unwrap();
        // No deepgram-transcription row in the isolated store: typed
        // error, no panic, no network attempt.
        let err = connect("stt_session.connect", &serde_json::json!({}))
            .expect_err("absent key must fail cleanly");
        assert!(err.contains("stt_session:"), "unexpected error: {err}");
        assert!(
            err.contains("no Deepgram API key"),
            "unexpected error: {err}"
        );
        // Client-supplied credentials are never accepted.
        for key in ["apiKey", "api_key", "baseUrl", "base_url"] {
            let mut payload = serde_json::json!({});
            payload[key] = serde_json::json!("CLIENT-SECRET");
            let err = connect("stt_session.connect", &payload)
                .expect_err("client-supplied credential must be rejected");
            assert!(err.contains("not accepted"), "{key}: {err}");
            assert!(!err.contains("CLIENT-SECRET"), "{key} leaked: {err}");
        }
        // Only the Deepgram streaming provider is wired in this slice.
        let err = connect(
            "stt_session.connect",
            &serde_json::json!({ "providerId": "openai-audio-transcription" }),
        )
        .expect_err("unsupported streaming provider must fail");
        assert!(err.contains("unsupported streaming provider"), "{err}");
    }

    #[test]
    fn stt_session_send_bounds_and_close_idempotent() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let send = handlers.get("stt_session.send").unwrap();
        // Valid base64, unknown session: registry rejection.
        let err = send(
            "stt_session.send",
            &serde_json::json!({ "sessionId": "ghost", "audio": "AAE=" }),
        )
        .expect_err("send before connect must be rejected");
        assert!(err.contains("unknown session"), "unexpected: {err}");
        // Invalid base64 rejected before any session lookup matters.
        let err = send(
            "stt_session.send",
            &serde_json::json!({ "sessionId": "ghost", "audio": "!!!nope!!!" }),
        )
        .expect_err("invalid base64 must fail");
        assert!(err.contains("base64"), "unexpected: {err}");
        // Oversized chunk (65 KiB decoded) rejected by the bound.
        use base64::Engine;
        let big = base64::engine::general_purpose::STANDARD.encode(vec![
            0u8;
            crate::stt_session::MAX_CHUNK_BYTES
                + 2
        ]);
        let err = send(
            "stt_session.send",
            &serde_json::json!({ "sessionId": "ghost", "audio": big }),
        )
        .expect_err("oversized chunk must fail");
        assert!(err.contains("too large"), "unexpected: {err}");
        let err = send(
            "stt_session.send",
            &serde_json::json!({ "sessionId": " ", "audio": "AAE=" }),
        )
        .expect_err("missing sessionId must fail");
        assert!(err.contains("missing sessionId"), "unexpected: {err}");
        let close = handlers.get("stt_session.close").unwrap();
        let reply = close(
            "stt_session.close",
            &serde_json::json!({ "sessionId": "ghost" }),
        )
        .expect("close must be idempotent");
        assert_eq!(reply["existed"], serde_json::json!(false));
        let reply = close(
            "stt_session.close",
            &serde_json::json!({ "sessionId": "ghost" }),
        )
        .expect("second close must stay idempotent");
        assert_eq!(reply["existed"], serde_json::json!(false));
    }

    #[test]
    fn llm_complete_is_registered_and_gated() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let err = handlers.get("llm.complete").unwrap()(
            "llm.complete",
            &serde_json::json!({ "messages": [{ "role": "user", "content": "hi" }] }),
        )
        .expect_err("llm.complete must stay gated");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{err}");
    }

    #[test]
    fn llm_complete_rejects_client_credentials_and_bad_shapes() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let complete = handlers.get("llm.complete").unwrap();
        for key in ["apiKey", "api_key", "baseUrl", "base_url"] {
            let mut payload = serde_json::json!({
                "messages": [{ "role": "user", "content": "hi" }],
            });
            payload[key] = serde_json::json!("CLIENT-SECRET");
            let err =
                complete("llm.complete", &payload).expect_err("client credential must be rejected");
            assert!(err.contains("not accepted"), "{key}: {err}");
            assert!(!err.contains("CLIENT-SECRET"), "{key} leaked: {err}");
        }
        let err = complete("llm.complete", &serde_json::json!({ "messages": [] }))
            .expect_err("empty messages must fail");
        assert!(err.contains("missing messages"), "{err}");
        let err = complete(
            "llm.complete",
            &serde_json::json!({
                "messages": [{ "role": "tool", "content": "hi" }],
            }),
        )
        .expect_err("tool role must fail");
        assert!(err.contains("role must be"), "{err}");
        let err = complete(
            "llm.complete",
            &serde_json::json!({
                "messages": [{ "role": "user", "content": "hi" }],
                "schema": [1, 2],
            }),
        )
        .expect_err("non-object schema must fail");
        assert!(err.contains("schema must be a JSON object"), "{err}");
        let err = complete(
            "llm.complete",
            &serde_json::json!({
                "messages": [{ "role": "user", "content": "hi" }],
                "responseFormat": "xml",
            }),
        )
        .expect_err("unknown responseFormat must fail");
        assert!(err.contains("responseFormat must be"), "{err}");
    }
    #[test]
    fn vision_describe_is_registered_and_gated() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let err = handlers.get("vision.describe").unwrap()(
            "vision.describe",
            &serde_json::json!({ "imageB64": "aGVsbG8=", "mimeType": "image/png" }),
        )
        .expect_err("vision.describe must stay gated");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{err}");
    }

    #[test]
    fn vision_describe_rejects_credentials_and_bad_shapes() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let describe = handlers.get("vision.describe").unwrap();
        for key in ["apiKey", "api_key", "baseUrl", "base_url"] {
            let mut payload = serde_json::json!({
                "imageB64": "aGVsbG8=",
                "mimeType": "image/png",
            });
            payload[key] = serde_json::json!("CLIENT-SECRET");
            let err = describe("vision.describe", &payload)
                .expect_err("client credential must be rejected");
            assert!(err.contains("not accepted"), "{key}: {err}");
            assert!(!err.contains("CLIENT-SECRET"), "{key} leaked: {err}");
        }
        let err = describe(
            "vision.describe",
            &serde_json::json!({ "imageB64": "aGVsbG8=", "mimeType": "image/tiff" }),
        )
        .expect_err("unsupported MIME must fail");
        assert!(err.contains("unsupported image MIME"), "{err}");
        let err = describe(
            "vision.describe",
            &serde_json::json!({ "imageB64": "  ", "mimeType": "image/png" }),
        )
        .expect_err("blank image must fail");
        assert!(err.contains("missing image"), "{err}");
        let err = describe(
            "vision.describe",
            &serde_json::json!({ "imageB64": "!!!not-base64!!!", "mimeType": "image/png" }),
        )
        .expect_err("invalid base64 must fail");
        assert!(err.contains("invalid image data"), "{err}");
        let big_prompt = "x".repeat(2 * 1024 + 1);
        let err = describe(
            "vision.describe",
            &serde_json::json!({
                "imageB64": "aGVsbG8=",
                "mimeType": "image/png",
                "prompt": big_prompt,
            }),
        )
        .expect_err("oversized prompt must fail");
        assert!(err.contains("prompt too large"), "{err}");
        let err = describe(
            "vision.describe",
            &serde_json::json!({ "mimeType": "image/png" }),
        )
        .expect_err("missing image key must fail");
        assert!(err.contains("invalid request"), "{err}");
    }
    #[test]
    fn dating_generate_narrative_is_registered_and_gated() {
        let (gateway, _tmp) = isolated_gateway();
        let handlers = handlers(&gateway);
        let err = handlers.get("dating_sim.generate_narrative").unwrap()(
            "dating_sim.generate_narrative",
            &serde_json::json!({ "context": "User: hi" }),
        )
        .expect_err("dating_sim.generate_narrative must stay gated");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{err}");
    }

    #[test]
    fn dating_generate_narrative_rejects_credentials_and_bad_context() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let generate = handlers.get("dating_sim.generate_narrative").unwrap();
        for key in ["apiKey", "api_key", "baseUrl", "base_url"] {
            let mut payload = serde_json::json!({ "context": "User: hi" });
            payload[key] = serde_json::json!("CLIENT-SECRET");
            let err = generate("dating_sim.generate_narrative", &payload)
                .expect_err("client credential must be rejected");
            assert!(err.contains("not accepted"), "{key}: {err}");
            assert!(!err.contains("CLIENT-SECRET"), "{key} leaked: {err}");
        }
        let err = generate(
            "dating_sim.generate_narrative",
            &serde_json::json!({ "context": "   " }),
        )
        .expect_err("blank context must fail");
        assert!(err.contains("missing context"), "{err}");
        let err = generate("dating_sim.generate_narrative", &serde_json::json!({}))
            .expect_err("missing context key must fail");
        assert!(err.contains("invalid request"), "{err}");
        let big = "x".repeat(8 * 1024 + 1);
        let err = generate(
            "dating_sim.generate_narrative",
            &serde_json::json!({ "context": big }),
        )
        .expect_err("oversized context must fail");
        assert!(err.contains("too large"), "{err}");
    }

    #[test]
    fn chat_send_accepts_image_only_turn_with_empty_content() {
        let _turn_lock = lock_chat_turns();
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);
        let send = handlers.get("chat.send").unwrap();

        // Empty content with NO attachments still fails.
        let err = send(
            "chat.send",
            &serde_json::json!({
                "sessionId": "img-only-empty",
                "content": "   ",
            }),
        )
        .expect_err("blank content without attachments or triggerOnly must be rejected");
        assert_eq!(err, "empty content");

        // Empty/whitespace content WITH a valid image attachment must be accepted.
        let tiny_png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let reply = send(
            "chat.send",
            &serde_json::json!({
                "sessionId": "img-only-ok",
                "content": "   ",
                "attachments": [{
                    "mimeType": "image/png",
                    "data": tiny_png_b64,
                    "fileName": "pixel.png"
                }]
            }),
        )
        .expect("image-only chat.send with blank content must succeed");
        assert_eq!(reply["accepted"], true);
        assert_eq!(reply["sessionId"], "img-only-ok");
    }

    #[test]
    fn mcp_build_client_forwards_cwd_and_http_headers() {
        // 1. Stdio forwards `cwd`.
        let dir = tempfile::tempdir().unwrap();
        let val = serde_json::json!({
            "transport": "stdio",
            "command": "sleep",
            "args": ["30"],
            "cwd": dir.path().display().to_string(),
        });
        let client = build_mcp_client(&val, "stdio").expect("stdio build_mcp_client must succeed");
        let McpClient::Stdio(stdio) = client else {
            panic!("expected stdio client");
        };
        let pid = stdio.pid().expect("stdio child pid");
        let actual = std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap();
        let expected = dir.path().canonicalize().unwrap();
        stdio.close();
        assert_eq!(
            actual, expected,
            "gateway build_mcp_client must forward cwd"
        );

        // 2. HTTP forwards `headers`.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            for idx in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                if idx == 0 {
                    let _ = tx.send(req);
                    let body = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{},"serverInfo":{"name":"t","version":"1"}}}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let http_val = serde_json::json!({
            "transport": "http",
            "url": format!("http://{addr}/mcp"),
            "headers": { "X-Gateway-Hdr": "gw-hdr-val" },
        });
        let mut client = build_mcp_client(&http_val, "http").expect("http client must connect");
        client.initialize().expect("initialize must succeed");
        client.close();
        let captured = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let _ = server.join();
        assert!(
            captured
                .to_ascii_lowercase()
                .contains("x-gateway-hdr: gw-hdr-val"),
            "gateway build_mcp_client must forward HTTP headers, got:\n{captured}"
        );
    }

    #[test]
    fn mcp_verbs_resolve_masked_secrets_from_stored_settings() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicBool, Ordering};

        // Minimal loopback HTTP MCP server that enforces the REAL token + header.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            while !stop_srv.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 8192];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]).to_string();
                        if req.starts_with("DELETE ") {
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                            continue;
                        }
                        let lower = req.to_ascii_lowercase();
                        let auth_ok = lower.contains("authorization: bearer real-tok-99")
                            && lower.contains("x-api-key: real-hdr-77");
                        if !auth_ok {
                            let body = r#"{"error":"unauthorized"}"#;
                            let resp = format!(
                                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            continue;
                        }
                        let body_part = req.split("\r\n\r\n").nth(1).unwrap_or("");
                        let json_req: serde_json::Value =
                            serde_json::from_str(body_part).unwrap_or_default();
                        let method = json_req["method"].as_str().unwrap_or("");
                        let id = json_req.get("id").cloned();
                        let resp_body = match method {
                            "initialize" => serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "protocolVersion": "2024-11-05",
                                    "capabilities": {},
                                    "serverInfo": { "name": "stub", "version": "1" }
                                }
                            })
                            .to_string(),
                            "notifications/initialized" => {
                                let _ = stream.write_all(
                                    b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                );
                                continue;
                            }
                            "tools/list" => serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "tools": [{
                                        "name": "ping",
                                        "description": "Ping tool",
                                        "inputSchema": { "type": "object" }
                                    }]
                                }
                            })
                            .to_string(),
                            "tools/call" => serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{ "type": "text", "text": "pong-secret-ok" }],
                                    "isError": false
                                }
                            })
                            .to_string(),
                            _ => serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": { "code": -32601, "message": "not found" }
                            })
                            .to_string(),
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            resp_body.len(),
                            resp_body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);

        // Save server with real secrets via mcp.config.set.
        handlers.get("mcp.config.set").unwrap()(
            "mcp.config.set",
            &serde_json::json!({
                "my-http": {
                    "transport": "http",
                    "url": format!("http://{addr}/mcp"),
                    "token": "REAL-TOK-99",
                    "headers": { "X-Api-Key": "REAL-HDR-77" }
                }
            }),
        )
        .unwrap();

        // Read masked config back from mcp.config.get.
        let masked_cfg =
            handlers.get("mcp.config.get").unwrap()("mcp.config.get", &serde_json::json!({}))
                .unwrap();
        assert_eq!(masked_cfg["my-http"]["token"], crate::core::MCP_SECRET_MASK);
        assert_eq!(
            masked_cfg["my-http"]["headers"]["X-Api-Key"],
            crate::core::MCP_SECRET_MASK
        );

        // Echo masked config back to mcp.test, mcp.tools_list, and mcp.tools_call.
        let mut req = masked_cfg["my-http"].clone();
        req["server"] = serde_json::json!("my-http");

        let tested = handlers.get("mcp.test").unwrap()("mcp.test", &req)
            .expect("mcp.test must resolve masked token and headers from stored settings");
        assert_eq!(tested["ok"], true);
        assert_eq!(tested["toolCount"], 1);

        let listed = handlers.get("mcp.tools_list").unwrap()("mcp.tools_list", &req)
            .expect("mcp.tools_list must resolve masked token and headers");
        assert_eq!(listed["tools"][0]["name"], "ping");

        let mut call_req = req.clone();
        call_req["tool"] = serde_json::json!("ping");
        let called = handlers.get("mcp.tools_call").unwrap()("mcp.tools_call", &call_req)
            .expect("mcp.tools_call must resolve masked token and headers");
        assert_eq!(called["text"], "pong-secret-ok");

        // Also verify stdio `env` masked-secret resolution directly.
        handlers.get("mcp.config.set").unwrap()(
            "mcp.config.set",
            &serde_json::json!({
                "my-stdio": {
                    "transport": "stdio",
                    "command": "/bin/true",
                    "env": { "SECRET_API_KEY": "REAL-ENV-42" }
                }
            }),
        )
        .unwrap();
        let resolved_stdio = resolve_mcp_masked_secrets(
            &gateway.core,
            &serde_json::json!({
                "name": "my-stdio",
                "transport": "stdio",
                "command": "/bin/true",
                "env": { "SECRET_API_KEY": crate::core::MCP_SECRET_MASK }
            }),
            false,
        );
        assert_eq!(resolved_stdio["env"]["SECRET_API_KEY"], "REAL-ENV-42");

        stop.store(true, Ordering::SeqCst);
        let _ = server.join();
    }

    struct TinyOpenAiMock {
        base_url: String,
        captured: Arc<Mutex<Vec<(String, String)>>>,
        handle: std::thread::JoinHandle<()>,
    }

    fn spawn_tiny_openai_mock(reply_content: &str, expected_requests: usize) -> TinyOpenAiMock {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock listener");
        let port = listener.local_addr().unwrap().port();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_bg = captured.clone();
        let reply_content = reply_content.to_string();

        let handle = std::thread::spawn(move || {
            for _ in 0..expected_requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    match stream.read(&mut tmp) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&tmp[..n]);
                            if header_end.is_none() {
                                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                    header_end = Some(pos + 4);
                                    let head = String::from_utf8_lossy(&buf[..pos]);
                                    for line in head.lines() {
                                        if let Some((k, v)) = line.split_once(':') {
                                            if k.trim().eq_ignore_ascii_case("content-length") {
                                                content_len = v.trim().parse().unwrap_or(0);
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(end) = header_end {
                                if buf.len() >= end + content_len {
                                    break;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
                let head = header_end
                    .map(|e| String::from_utf8_lossy(&buf[..e]).to_string())
                    .unwrap_or_default();
                let body = header_end
                    .map(|e| String::from_utf8_lossy(&buf[e..]).to_string())
                    .unwrap_or_default();
                captured_bg.lock().unwrap().push((head, body));

                let chunk = serde_json::json!({
                    "id": "chatcmpl-mock",
                    "object": "chat.completion.chunk",
                    "choices": [{
                        "index": 0,
                        "delta": { "role": "assistant", "content": reply_content },
                        "finish_reason": serde_json::Value::Null
                    }]
                });
                let done = serde_json::json!({
                    "id": "chatcmpl-mock",
                    "object": "chat.completion.chunk",
                    "choices": [{
                        "index": 0,
                        "delta": {},
                        "finish_reason": "stop"
                    }]
                });
                let sse = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                    chunk, done
                );
                let _ = stream.write_all(sse.as_bytes());
                let _ = stream.flush();
            }
        });

        TinyOpenAiMock {
            base_url: format!("http://127.0.0.1:{port}/v1"),
            captured,
            handle,
        }
    }

    #[test]
    fn a11_disabled_provider_rejected_on_all_six_non_chat_rpcs() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);

        // Save a disabled OpenAI provider and set it as active chat-provider.
        handlers.get("providers.save").unwrap()(
            "providers.save",
            &serde_json::json!({
                "id": "openai",
                "kind": "open-ai-compatible",
                "enabled": false,
                "apiKey": "sk-disabled-secret-value",
                "baseUrl": "http://127.0.0.1:1/v1",
                "model": "gpt-4o-disabled"
            }),
        )
        .unwrap();
        handlers.get("settings.set").unwrap()(
            "settings.set",
            &serde_json::json!({
                "section": "chat-provider",
                "settings": { "activeProvider": "openai", "activeModel": "gpt-4o-disabled" }
            }),
        )
        .unwrap();

        // 1. llm.complete (both active setting and explicit hint)
        for payload in [
            serde_json::json!({ "messages": [{ "role": "user", "content": "hi" }] }),
            serde_json::json!({ "providerId": "openai", "messages": [{ "role": "user", "content": "hi" }] }),
        ] {
            let err = handlers.get("llm.complete").unwrap()("llm.complete", &payload)
                .expect_err("disabled provider must be rejected on llm.complete");
            assert!(
                err.to_ascii_lowercase().contains("disabled"),
                "llm.complete expected disabled error, got: {err}"
            );
            assert!(!err.contains("sk-disabled-secret-value"), "{err}");
        }

        // 2. vision.describe
        for payload in [
            serde_json::json!({ "imageB64": "aGVsbG8=", "mimeType": "image/png" }),
            serde_json::json!({ "providerId": "openai", "imageB64": "aGVsbG8=", "mimeType": "image/png" }),
        ] {
            let err = handlers.get("vision.describe").unwrap()("vision.describe", &payload)
                .expect_err("disabled provider must be rejected on vision.describe");
            assert!(
                err.to_ascii_lowercase().contains("disabled"),
                "vision.describe expected disabled error, got: {err}"
            );
            assert!(!err.contains("sk-disabled-secret-value"), "{err}");
        }

        // 3. dating_sim.generate_narrative
        let err = handlers.get("dating_sim.generate_narrative").unwrap()(
            "dating_sim.generate_narrative",
            &serde_json::json!({ "context": "User: Hello!" }),
        )
        .expect_err("disabled provider must be rejected on dating_sim.generate_narrative");
        assert!(
            err.to_ascii_lowercase().contains("disabled"),
            "dating_sim.generate_narrative expected disabled error, got: {err}"
        );
        assert!(!err.contains("sk-disabled-secret-value"), "{err}");

        // 4, 5, 6. stmm.rebuild, stmm.rebuild_today, stmm.ensure_yesterday
        for verb in [
            "stmm.rebuild",
            "stmm.rebuild_today",
            "stmm.ensure_yesterday",
        ] {
            for payload in [
                serde_json::json!({}),
                serde_json::json!({ "provider_id": "openai" }),
            ] {
                let err = handlers.get(verb).unwrap()(verb, &payload)
                    .expect_err(&format!("disabled provider must be rejected on {verb}"));
                assert!(
                    err.to_ascii_lowercase().contains("disabled"),
                    "{verb} expected disabled error, got: {err}"
                );
                assert!(!err.contains("sk-disabled-secret-value"), "{err}");
            }
        }
    }

    #[test]
    fn a11_composite_provider_instance_resolves_specific_named_instance() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);

        let narrative =
            r#"{"subtitle":"Stargazing under clear skies.","topics":["Look north","Pour tea"]}"#;
        let TinyOpenAiMock {
            base_url,
            captured,
            handle,
        } = spawn_tiny_openai_mock(narrative, 7);

        // Default instance is disabled; named "prod" instance is enabled and points at our mock.
        handlers.get("providers.save").unwrap()(
            "providers.save",
            &serde_json::json!({
                "id": "openai",
                "instanceId": "",
                "kind": "open-ai-compatible",
                "enabled": false,
                "apiKey": "sk-default-disabled",
                "baseUrl": "http://127.0.0.1:1/v1",
                "model": "disabled-model"
            }),
        )
        .unwrap();
        handlers.get("providers.save").unwrap()(
            "providers.save",
            &serde_json::json!({
                "id": "openai",
                "instanceId": "prod",
                "kind": "open-ai-compatible",
                "enabled": true,
                "apiKey": "sk-prod-instance-key",
                "baseUrl": base_url,
                "model": "prod-model"
            }),
        )
        .unwrap();

        // Missing composite instance must fail cleanly instead of falling back.
        let missing_err = handlers.get("llm.complete").unwrap()(
            "llm.complete",
            &serde_json::json!({
                "providerId": "openai:missing",
                "messages": [{ "role": "user", "content": "hi" }]
            }),
        )
        .expect_err("missing named instance must error");
        assert!(
            missing_err.to_ascii_lowercase().contains("not found"),
            "expected not found error, got: {missing_err}"
        );

        // 1. llm.complete with explicit composite providerId:instanceId
        let comp = handlers.get("llm.complete").unwrap()(
            "llm.complete",
            &serde_json::json!({
                "providerId": "openai:prod",
                "messages": [{ "role": "user", "content": "hi" }]
            }),
        )
        .expect("composite openai:prod must resolve on llm.complete");
        assert_eq!(comp["providerId"], "openai");
        assert_eq!(comp["model"], "prod-model");

        // 2. vision.describe with explicit composite providerId:instanceId
        let vis = handlers.get("vision.describe").unwrap()(
            "vision.describe",
            &serde_json::json!({
                "providerId": "openai:prod",
                "imageB64": "aGVsbG8=",
                "mimeType": "image/png"
            }),
        )
        .expect("composite openai:prod must resolve on vision.describe");
        assert_eq!(vis["providerId"], "openai");
        assert_eq!(vis["model"], "prod-model");

        // 3. dating_sim.generate_narrative via composite activeProvider in settings
        handlers.get("settings.set").unwrap()(
            "settings.set",
            &serde_json::json!({
                "section": "chat-provider",
                "settings": { "activeProvider": "openai:prod", "activeModel": "" }
            }),
        )
        .unwrap();
        let narr = handlers.get("dating_sim.generate_narrative").unwrap()(
            "dating_sim.generate_narrative",
            &serde_json::json!({ "context": "User: Shall we stargaze?" }),
        )
        .expect("composite openai:prod must resolve on dating_sim.generate_narrative");
        assert_eq!(narr["providerId"], "openai");
        assert_eq!(narr["subtitle"], "Stargazing under clear skies.");

        // 4, 5, 6. stmm.rebuild_today, stmm.ensure_yesterday, stmm.rebuild with composite openai:prod
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let yesterday_ms = now_ms - 24 * 60 * 60 * 1000;
        for (sid, ts) in [
            ("sess-comp-today", now_ms),
            ("sess-comp-yday", yesterday_ms),
        ] {
            let jsonl = format!(
                "{}\n{}\n",
                serde_json::json!({
                    "type": "session",
                    "session": { "id": sid, "title": sid, "created_at": ts, "updated_at": ts + 1000, "metadata": {} }
                }),
                serde_json::json!({
                    "type": "message",
                    "message": { "id": format!("{sid}-m1"), "session_id": sid, "role": "user", "content": "Watched the stars.", "created_at": ts + 500, "metadata": {} }
                }),
            );
            handlers.get("sessions.import").unwrap()(
                "sessions.import",
                &serde_json::json!({ "jsonl": jsonl }),
            )
            .unwrap();
        }
        let today_res = handlers.get("stmm.rebuild_today").unwrap()(
            "stmm.rebuild_today",
            &serde_json::json!({ "provider_id": "openai:prod" }),
        )
        .expect("composite openai:prod must resolve on stmm.rebuild_today");
        assert_eq!(today_res["created"], serde_json::json!(1));

        let yday_res = handlers.get("stmm.ensure_yesterday").unwrap()(
            "stmm.ensure_yesterday",
            &serde_json::json!({ "provider_id": "openai:prod" }),
        )
        .expect("composite openai:prod must resolve on stmm.ensure_yesterday");
        assert_eq!(yday_res["created"], serde_json::json!(true));

        let rebuild_res = handlers.get("stmm.rebuild").unwrap()(
            "stmm.rebuild",
            &serde_json::json!({ "provider_id": "openai:prod" }),
        )
        .expect("composite openai:prod must resolve on stmm.rebuild");
        assert_eq!(rebuild_res["updated"], serde_json::json!(2));

        handle.join().unwrap();
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 7);
        for (head, body) in reqs.iter() {
            assert!(
                head.contains("sk-prod-instance-key"),
                "expected prod instance key header, got: {head}"
            );
            assert!(
                body.contains("prod-model"),
                "expected prod-model in request body, got: {body}"
            );
        }
    }

    #[test]
    fn a11_stmm_rebuild_today_sanitizes_secret_bearing_errors() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);

        // Multi-secret error string must have every secret scrubbed without offset corruption.
        let scrubbed = crate::core::sanitize_provider_error(
            "POST https://api.example.com/v1?key=sk-super-secret-one&token=tok-secret-two Authorization: Bearer sk-bearer-three",
        );
        assert!(!scrubbed.contains("sk-super-secret-one"), "{scrubbed}");
        assert!(!scrubbed.contains("tok-secret-two"), "{scrubbed}");
        assert!(!scrubbed.contains("sk-bearer-three"), "{scrubbed}");
        assert!(scrubbed.contains("key=***"), "{scrubbed}");
        assert!(scrubbed.contains("token=***"), "{scrubbed}");
        assert!(scrubbed.contains("Bearer ***"), "{scrubbed}");

        // stmm.rebuild_today error path must sanitize secrets in returned error strings.
        let err = handlers.get("stmm.rebuild_today").unwrap()(
            "stmm.rebuild_today",
            &serde_json::json!({
                "provider_id": "openai:key=sk-rebuild-secret-1&token=tok-rebuild-secret-2"
            }),
        )
        .expect_err("missing composite instance on stmm.rebuild_today must fail");
        assert!(!err.contains("sk-rebuild-secret-1"), "secret leaked: {err}");
        assert!(!err.contains("tok-rebuild-secret-2"), "token leaked: {err}");
    }

    #[test]
    fn a12_retrieval_search_returns_live_scoped_journal_hits_matching_retrieval_status() {
        let (gateway, _tmp) = isolated_gateway();
        enable_actions(&gateway);
        let handlers = handlers(&gateway);

        let status =
            handlers.get("retrieval.status").unwrap()("retrieval.status", &serde_json::json!({}))
                .unwrap();
        assert_eq!(status["available"], serde_json::json!(true));

        let append = handlers.get("journal.append").unwrap();
        append(
            "journal.append",
            &serde_json::json!({
                "content": "Miso the cat napped near the warm radiator",
                "kind": "note"
            }),
        )
        .unwrap();
        append(
            "journal.append",
            &serde_json::json!({
                "content": "Orion nebula sketching session on the rooftop",
                "kind": "milestone",
                "characterId": "char-hiyori",
                "universeId": "univ-tokyo"
            }),
        )
        .unwrap();
        append(
            "journal.append",
            &serde_json::json!({
                "content": "Orion constellation notes for another universe",
                "kind": "note",
                "characterId": "char-other",
                "universeId": "univ-mars"
            }),
        )
        .unwrap();

        let search = handlers.get("retrieval.search").unwrap();

        // 1. Global lexical retrieval matches unscoped journal entry.
        let global_res = search(
            "retrieval.search",
            &serde_json::json!({ "query": "Miso cat", "limit": 5 }),
        )
        .unwrap();
        assert_eq!(global_res["available"], serde_json::json!(true));
        let entries = global_res["entries"].as_array().expect("entries array");
        let results = global_res["results"].as_array().expect("results array");
        assert_eq!(entries.len(), 1, "expected 1 global hit, got: {entries:?}");
        assert_eq!(entries, results);
        assert_eq!(
            entries[0]["content"],
            "Miso the cat napped near the warm radiator"
        );
        assert_eq!(entries[0]["kind"], "journal");
        assert!(entries[0]["source_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty()));
        assert!(entries[0]["score"].as_f64().is_some_and(|s| s > 0.0));

        // 2. Scoped retrieval isolates characterId/universeId and drops zero-score rows.
        let scoped_res = search(
            "retrieval.search",
            &serde_json::json!({
                "query": "Orion",
                "limit": 5,
                "characterId": "char-hiyori",
                "universeId": "univ-tokyo"
            }),
        )
        .unwrap();
        assert_eq!(scoped_res["available"], serde_json::json!(true));
        let scoped_entries = scoped_res["entries"].as_array().expect("entries array");
        assert_eq!(
            scoped_entries.len(),
            1,
            "expected only char-hiyori/univ-tokyo Orion hit, got: {scoped_entries:?}"
        );
        assert_eq!(
            scoped_entries[0]["content"],
            "Orion nebula sketching session on the rooftop"
        );

        // 3. Unmatched query returns available: true with empty arrays.
        let miss = search(
            "retrieval.search",
            &serde_json::json!({ "query": "nonexistentxyz", "limit": 5 }),
        )
        .unwrap();
        assert_eq!(miss["available"], serde_json::json!(true));
        assert!(miss["entries"].as_array().unwrap().is_empty());
        assert!(miss["results"].as_array().unwrap().is_empty());

        // 4. Unavailable core keeps retrieval.status and retrieval.search aligned at false.
        let bad_tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(bad_tmp.path().join("airi.sqlite")).unwrap();
        let bad_dir = bad_tmp.path().join("server-channel");
        let bad_gateway = Gateway {
            config_path: bad_dir.join(CONFIG_FILE),
            cert_dir: bad_dir.join(CERTS_DIR),
            port_override: Some(0),
            core: CoreService::open(Some(bad_tmp.path().to_path_buf())),
            publisher: EventPublisher::new(anima_channel::EventBus::with_defaults()),
            acp_registry: Arc::new(anima_acp::AcpClientRegistry::new()),
            inner: Mutex::new(Inner {
                hostname: DEFAULT_HOSTNAME_PLACEHOLDER.to_string(),
                auth_token: String::new(),
                tls_flag: false,
                bound_tls: false,
                bound: false,
                last_error: None,
                adopted_from: None,
                server: None,
                last_attempt: Instant::now() - RETRY_INTERVAL,
            }),
        };
        let bad_handlers = self::handlers(&bad_gateway);
        assert_eq!(
            bad_handlers.get("retrieval.status").unwrap()(
                "retrieval.status",
                &serde_json::json!({})
            )
            .unwrap()["available"],
            serde_json::json!(false)
        );
        let bad_search = bad_handlers.get("retrieval.search").unwrap()(
            "retrieval.search",
            &serde_json::json!({ "query": "Miso" }),
        )
        .unwrap();
        assert_eq!(bad_search["available"], serde_json::json!(false));
        assert!(bad_search["entries"].as_array().unwrap().is_empty());
        assert!(bad_search["results"].as_array().unwrap().is_empty());
    }
}

#[cfg(test)]
mod tdd_w044_tests {
    use super::*;

    fn cursor_offset(value: &serde_json::Value) -> usize {
        match list_cursor(value) {
            ListCursor::Offset(n) => n,
            ListCursor::Keyset(..) => usize::MAX,
        }
    }

    #[test]
    fn history_metadata_strips_only_attachment_data() {
        let metadata = serde_json::json!({
            "attachments": [
                {"data": "aGVsbG8=", "mimeType": "image/png", "fileName": "a.png"},
                {"data": "d29ybGQ=", "mimeType": "image/jpeg"},
                "not-an-object"
            ],
            "other": {"data": "keep-me"},
            "count": 2
        });
        let stripped = history_metadata_without_attachment_data(&metadata);
        assert_eq!(
            stripped,
            serde_json::json!({
                "attachments": [
                    {"mimeType": "image/png", "fileName": "a.png"},
                    {"mimeType": "image/jpeg"},
                    "not-an-object"
                ],
                "other": {"data": "keep-me"},
                "count": 2
            })
        );
        // Input is cloned, never mutated in place.
        assert_eq!(metadata["attachments"][0]["data"], "aGVsbG8=");
        // Non-array `attachments` and non-object metadata pass through untouched.
        let odd = serde_json::json!({"attachments": {"data": "x"}});
        assert_eq!(history_metadata_without_attachment_data(&odd), odd);
        let scalar = serde_json::json!("plain");
        assert_eq!(history_metadata_without_attachment_data(&scalar), scalar);
    }

    #[test]
    fn session_export_reply_boundary_and_over_limit() {
        let budget = SESSION_EXPORT_MAX_DATA_BYTES as usize;
        // Serialized form of a bare string is the payload plus two quotes:
        // exactly at the budget fits, one byte over is rejected.
        let at_budget = serde_json::Value::String("x".repeat(budget - 2));
        assert_eq!(session_export_reply(at_budget.clone()), Ok(at_budget));
        let over = serde_json::Value::String("x".repeat(budget - 1));
        let err = session_export_reply(over).expect_err("over-budget export must be rejected");
        assert!(err.contains("transport limit"), "{err}");
        assert!(
            err.contains(&SESSION_EXPORT_MAX_DATA_BYTES.to_string()),
            "{err}"
        );
        let small = serde_json::json!({"jsonl": "{}\n"});
        assert_eq!(session_export_reply(small.clone()), Ok(small));
    }

    #[test]
    fn vault_archive_bytes_and_reply_caps() {
        assert_eq!(vault_archive_bytes("  aGVsbG8=\n").unwrap(), b"hello");
        let err = vault_archive_bytes("   ").expect_err("blank archive must fail");
        assert_eq!(err, "missing archive");
        let err = vault_archive_bytes("!!!not-base64!!!").expect_err("bad base64 must fail");
        assert_eq!(err, "invalid base64 archive");
        // Pre-decode length cap fires before any huge allocation is attempted.
        let max_encoded = (VAULT_ARCHIVE_MAX_BYTES.saturating_mul(4) / 3 + 4) as usize;
        let err = vault_archive_bytes(&"A".repeat(max_encoded + 1))
            .expect_err("oversized encoded archive must fail");
        assert!(err.contains("exceeds"), "{err}");
        // Reply guard: whole serialized frame must fit the transport cap.
        let small = serde_json::json!({"archive": "aGVsbG8="});
        assert_eq!(vault_archive_reply(&small).unwrap(), small);
        let big = serde_json::Value::String("x".repeat(VAULT_ARCHIVE_FRAME_LIMIT_BYTES as usize));
        let err = vault_archive_reply(&big).expect_err("over-limit reply must fail");
        assert!(err.contains("transport limit"), "{err}");
    }

    #[test]
    fn require_actions_and_hostname_classification_edges() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        // Missing file fails closed with the typed actions-disabled prefix.
        let err = require_actions(&config, "127.0.0.1").expect_err("missing config must deny");
        assert!(err.starts_with(ACTIONS_DISABLED_PREFIX), "{err}");
        assert!(err.contains("allowActions"), "{err}");
        let write = |contents: &str| std::fs::write(&config, contents).unwrap();
        write("not json");
        assert!(require_actions(&config, "127.0.0.1")
            .expect_err("invalid JSON must deny")
            .starts_with(ACTIONS_DISABLED_PREFIX));
        // String "true" is not literal JSON true.
        write(r#"{"allowActions": "true"}"#);
        assert!(require_actions(&config, "127.0.0.1").is_err());
        write(r#"{"allowActions": true}"#);
        assert!(require_actions(&config, "127.0.0.1").is_ok());
        assert!(require_actions(&config, "localhost.").is_ok());
        // Non-loopback needs the second opt-in, also literal true only.
        let err = require_actions(&config, "host.tailnet.ts.net")
            .expect_err("remote without opt-in must deny");
        assert!(err.contains("allowRemoteActions"), "{err}");
        write(r#"{"allowActions": true, "allowRemoteActions": "yes"}"#);
        assert!(require_actions(&config, "host.tailnet.ts.net").is_err());
        write(r#"{"allowActions": true, "allowRemoteActions": true}"#);
        assert!(require_actions(&config, "host.tailnet.ts.net").is_ok());
        // Hostname helpers: wildcards never become cert SANs; trailing-dot and
        // padded loopback names still classify as loopback, empty does not.
        assert!(hostname_sans("0.0.0.0").is_empty());
        assert!(hostname_sans("::").is_empty());
        assert_eq!(
            hostname_sans("host.example"),
            vec!["host.example".to_string()]
        );
        assert!(is_loopback_hostname("localhost."));
        assert!(is_loopback_hostname("  127.0.0.1  "));
        assert!(!is_loopback_hostname(""));
        assert!(!is_loopback_hostname("256.256.256.256"));
    }

    #[test]
    fn mcp_acp_deadline_check_success_and_worker_death() {
        let deadline = McpAcpDeadline::new(Duration::from_secs(60));
        assert!(!deadline.expired());
        assert_eq!(deadline.check(Ok(7)), Ok(7));
        assert_eq!(
            deadline.check(Err::<i32, String>("boom".to_string())),
            Err("boom".to_string())
        );
        deadline.expired_flag.store(true, Ordering::SeqCst);
        assert!(deadline.expired());
        // Once expired, even a successful result is replaced by the deadline error.
        assert_eq!(
            deadline.check(Ok(7)),
            Err("MCP/ACP handler exceeded server deadline".to_string())
        );
        // Fast worker results pass through the deadline wrapper untouched.
        let ok = with_mcp_acp_deadline(Duration::from_secs(10), |d| {
            assert!(!d.expired());
            Ok(serde_json::json!({"ran": true}))
        })
        .unwrap();
        assert_eq!(ok, serde_json::json!({"ran": true}));
        // A panicking worker closes the channel and is reported, not hung on.
        let err = with_mcp_acp_deadline(Duration::from_secs(10), |_| panic!("worker boom"))
            .expect_err("dead worker must fail");
        assert_eq!(err, "MCP/ACP handler worker died");
    }

    #[test]
    fn bounded_timeouts_clamp_client_values() {
        let deadline = McpAcpDeadline::new(Duration::from_secs(3600));
        let margin = Duration::from_secs(10);
        // Explicit client timeout inside budget is honored exactly.
        assert_eq!(
            bounded_client_timeout(&serde_json::json!({"timeout": 7}), &deadline, margin),
            Duration::from_secs(7)
        );
        // Missing or garbage timeout falls back to the 5s default.
        assert_eq!(
            bounded_client_timeout(&serde_json::json!({}), &deadline, margin),
            Duration::from_secs(5)
        );
        assert_eq!(
            bounded_client_timeout(&serde_json::json!({"timeout": "x"}), &deadline, margin),
            Duration::from_secs(5)
        );
        // Oversized timeout is clamped to the remaining budget minus margin.
        let clamped =
            bounded_client_timeout(&serde_json::json!({"timeout": u64::MAX}), &deadline, margin);
        assert!(clamped <= Duration::from_secs(3590), "{clamped:?}");
        assert!(clamped > Duration::from_secs(3500), "{clamped:?}");
        // ACP prompt timeout: explicit wins, absent uses the crate default.
        assert_eq!(
            acp_prompt_deadline(&serde_json::json!({"prompt_timeout": 12}), &deadline),
            Duration::from_secs(12)
        );
        assert_eq!(
            acp_prompt_deadline(&serde_json::json!({}), &deadline),
            anima_acp::DEFAULT_PROMPT_TIMEOUT
        );
    }

    #[test]
    fn acp_session_id_and_cwd_precedence() {
        // Snake key wins when both spellings are present.
        let both = serde_json::json!({"session_id": "snake", "sessionId": "camel"});
        assert_eq!(acp_session_id(&both), "snake");
        assert_eq!(
            acp_session_id(&serde_json::json!({"sessionId": "camel"})),
            "camel"
        );
        assert_eq!(acp_session_id(&serde_json::json!({})), "");
        assert_eq!(acp_session_id(&serde_json::json!({"session_id": 42})), "");
        assert_eq!(
            acp_cwd(&serde_json::json!({"cwd": "/tmp/work"})),
            Some(PathBuf::from("/tmp/work"))
        );
        assert_eq!(acp_cwd(&serde_json::json!({"cwd": 42})), None);
        assert_eq!(acp_cwd(&serde_json::json!({})), None);
        let deadline = McpAcpDeadline::new(Duration::from_secs(3600));
        let value = serde_json::json!({
            "command": "codex-acp",
            "args": ["--flag", 3, "value"],
            "permission_policy": "prompt",
            "env": {"TOKEN": "secret", "COUNT": 1},
            "timeout": 9,
        });
        let spec = acp_agent_spec(&value, &deadline);
        assert_eq!(spec.command, "codex-acp");
        assert_eq!(spec.args, vec!["--flag".to_string(), "value".to_string()]);
        assert_eq!(spec.permission_policy, anima_acp::PermissionPolicy::Prompt);
        assert_eq!(
            spec.env,
            Some(vec![("TOKEN".to_string(), "secret".to_string())])
        );
        assert_eq!(spec.request_timeout, Duration::from_secs(9));
        assert_eq!(spec.prompt_timeout, anima_acp::DEFAULT_PROMPT_TIMEOUT);
        // Policy mapping: auto-read narrows, anything else (incl. missing) is auto-all.
        for (raw, expected) in [
            ("auto-read", anima_acp::PermissionPolicy::AutoRead),
            ("auto-all", anima_acp::PermissionPolicy::AutoAll),
            ("bogus", anima_acp::PermissionPolicy::AutoAll),
        ] {
            let v = serde_json::json!({"command": "x", "permission_policy": raw});
            assert_eq!(
                acp_agent_spec(&v, &deadline).permission_policy,
                expected,
                "{raw}"
            );
        }
        let bare = serde_json::json!({});
        let spec = acp_agent_spec(&bare, &deadline);
        assert_eq!(spec.permission_policy, anima_acp::PermissionPolicy::AutoAll);
        assert_eq!(spec.command, "");
        assert_eq!(spec.env, None);
    }

    #[test]
    fn parse_env_forms_and_mcp_client_missing_locators() {
        // Object form drops non-string values.
        let mut pairs = parse_env(&serde_json::json!({"env": {"B": "2", "A": 1, "C": "3"}}))
            .expect("object env");
        pairs.sort();
        assert_eq!(
            pairs,
            vec![
                ("B".to_string(), "2".to_string()),
                ("C".to_string(), "3".to_string())
            ]
        );
        // Array form: only 2-tuples and object entries contribute.
        let pairs = parse_env(&serde_json::json!({
            "env": [["K", "V"], ["only"], ["A", "B", "extra"], {"X": "Y"}, 42]
        }))
        .expect("array env");
        assert_eq!(
            pairs,
            vec![
                ("K".to_string(), "V".to_string()),
                ("X".to_string(), "Y".to_string())
            ]
        );
        // Empty / all-invalid / absent env is None, never Some(empty).
        assert_eq!(parse_env(&serde_json::json!({"env": {}})), None);
        assert_eq!(parse_env(&serde_json::json!({"env": {"A": 1}})), None);
        assert_eq!(parse_env(&serde_json::json!({})), None);
        assert_eq!(parse_env(&serde_json::json!({"env": "nope"})), None);
        // Missing locators fail before any process/network spawn.
        let err = build_mcp_client(&serde_json::json!({}), "http")
            .err()
            .expect("http without url must fail");
        assert!(err.contains("missing url"), "{err}");
        let err = build_mcp_client(&serde_json::json!({"url": ""}), "streamable-http")
            .err()
            .expect("empty url must fail");
        assert!(err.contains("missing url"), "{err}");
        let err = build_mcp_client(&serde_json::json!({}), "stdio")
            .err()
            .expect("stdio without command must fail");
        assert!(err.contains("missing command"), "{err}");
    }

    #[test]
    fn stmm_clamp_and_scope_edges() {
        assert_eq!(stmm_clamp_i64(None), 0);
        assert_eq!(stmm_clamp_i64(Some(&serde_json::json!(-5))), -5);
        assert_eq!(stmm_clamp_i64(Some(&serde_json::json!(u64::MAX))), i64::MAX);
        assert_eq!(stmm_clamp_i64(Some(&serde_json::json!(1.5))), 0);
        assert_eq!(stmm_clamp_i64(Some(&serde_json::json!("7"))), 0);
        assert_eq!(stmm_clamp_i64(Some(&serde_json::json!(true))), 0);
        // Both spellings accepted; snake wins over camel.
        let scope =
            stmm_scope(&serde_json::json!({"characterId": "c1", "universe_id": "u1"})).unwrap();
        assert_eq!(scope.character_id.as_deref(), Some("c1"));
        assert_eq!(scope.universe_id.as_deref(), Some("u1"));
        // Blank snake key trims to absent and does NOT fall back to camel.
        let scope =
            stmm_scope(&serde_json::json!({"character_id": "  ", "characterId": "c1"})).unwrap();
        assert_eq!(scope.character_id, None);
        // Cap counts chars, not bytes: 128 multibyte chars fit, 129 do not.
        let ok128 = "é".repeat(128);
        let scope = stmm_scope(&serde_json::json!({"character_id": ok128})).unwrap();
        assert_eq!(scope.character_id.as_deref().map(str::len), Some(256));
        let err = stmm_scope(&serde_json::json!({"character_id": "é".repeat(129)}))
            .expect_err("129-char scope must fail");
        assert_eq!(err, "invalid character_id");
        let err = stmm_scope(&serde_json::json!({"universeId": "u".repeat(129)}))
            .expect_err("129-char universe must fail");
        assert_eq!(err, "invalid universe_id");
    }

    #[test]
    fn stmm_upsert_block_validates_and_clamps() {
        let ids: Vec<serde_json::Value> = (0..40)
            .map(|n| serde_json::json!(format!("s{n}")))
            .collect();
        let block = stmm_upsert_block(&serde_json::json!({
            "id": "  day1  ",
            "day": "2026-01-02",
            "content": "summary body",
            "tokenEstimate": u64::MAX,
            "createdAt": -3,
            "sourceSessionIds": ids,
            "characterId": "c1",
        }))
        .unwrap();
        assert_eq!(block.id, "day1");
        assert_eq!(block.token_estimate, i64::MAX);
        assert_eq!(block.created_at, -3);
        assert_eq!(
            block.source_session_ids.len(),
            STMM_UPSERT_MAX_SOURCE_SESSION_IDS
        );
        assert_eq!(block.source_session_ids[0], "s0");
        assert_eq!(block.character_id.as_deref(), Some("c1"));
        assert_eq!(block.universe_id, None);
        // Negative token estimate clamps to zero; non-string ids are dropped.
        let block = stmm_upsert_block(&serde_json::json!({
            "id": "d", "day": "2026-01-02", "content": "x",
            "tokenEstimate": -9, "sourceSessionIds": ["a", 7, "b"]
        }))
        .unwrap();
        assert_eq!(block.token_estimate, 0);
        assert_eq!(
            block.source_session_ids,
            vec!["a".to_string(), "b".to_string()]
        );
        let base = |patch: serde_json::Value| {
            let mut v = serde_json::json!({"id": "d", "day": "2026-01-02", "content": "x"});
            for (key, value) in patch.as_object().unwrap() {
                v.as_object_mut()
                    .unwrap()
                    .insert(key.clone(), value.clone());
            }
            stmm_upsert_block(&v)
        };
        assert_eq!(
            base(serde_json::json!({"id": "  "})).unwrap_err(),
            "missing id"
        );
        assert!(
            base(serde_json::json!({"id": "i".repeat(STMM_UPSERT_MAX_ID_BYTES + 1)}))
                .unwrap_err()
                .contains("id exceeds cap")
        );
        for bad_day in ["2026-1-02", "2026/01/02", "202a-01-02", "2026-01-0a"] {
            assert_eq!(
                base(serde_json::json!({"day": bad_day})).unwrap_err(),
                "invalid day format, expected YYYY-MM-DD",
                "{bad_day}"
            );
        }
        assert_eq!(
            base(serde_json::json!({"content": "   "})).unwrap_err(),
            "missing content"
        );
        assert!(base(
            serde_json::json!({"content": "x".repeat(STMM_UPSERT_MAX_CONTENT_BYTES + 1)})
        )
        .unwrap_err()
        .contains("content exceeds cap"));
        assert_eq!(
            base(serde_json::json!({"character_id": "c".repeat(129)})).unwrap_err(),
            "invalid character_id"
        );
    }

    #[test]
    fn list_cursor_shapes_and_limit_i64() {
        assert_eq!(cursor_offset(&serde_json::json!({})), 0);
        assert_eq!(cursor_offset(&serde_json::json!({"cursor": 3})), 3);
        assert_eq!(cursor_offset(&serde_json::json!({"cursor": -1})), 0);
        assert_eq!(cursor_offset(&serde_json::json!({"cursor": "3"})), 0);
        // Partial keyset object is not a keyset cursor: falls back to offset 0.
        assert_eq!(
            cursor_offset(&serde_json::json!({"cursor": {"updatedAt": 9}})),
            0
        );
        match list_cursor(&serde_json::json!({"cursor": {"updatedAt": 9, "rowId": 4}})) {
            ListCursor::Keyset(updated_at, rowid) => assert_eq!((updated_at, rowid), (9, 4)),
            ListCursor::Offset(_) => panic!("expected keyset cursor"),
        }
        match list_cursor(&serde_json::json!({"cursor": {"updated_at": 9, "rowid": 4}})) {
            ListCursor::Keyset(updated_at, rowid) => assert_eq!((updated_at, rowid), (9, 4)),
            ListCursor::Offset(_) => panic!("expected keyset cursor for snake keys"),
        }
        // Negative keyset fields are preserved (as_i64, not as_u64).
        match list_cursor(&serde_json::json!({"cursor": {"updatedAt": -5, "rowId": -1}})) {
            ListCursor::Keyset(updated_at, rowid) => assert_eq!((updated_at, rowid), (-5, -1)),
            ListCursor::Offset(_) => panic!("expected keyset cursor with negative fields"),
        }
        let rows = vec![("a", 10_i64, 1_i64), ("b", 20_i64, 2_i64)];
        assert_eq!(
            list_next_cursor(&rows),
            Some(serde_json::json!({"updatedAt": 20, "rowId": 2}))
        );
        assert_eq!(list_next_cursor::<&str>(&[]), None);
        assert_eq!(limit_i64(5), 5);
        assert_eq!(limit_i64(usize::MAX), i64::MAX);
    }

    #[test]
    fn normalize_settings_shape_only_for_hearing_vision() {
        let hearing = normalize_settings_shape(
            "hearing",
            serde_json::json!({
                "speechProviderSettings": null,
                "transcriptionProviderSettings": {"engine": "whisper"},
                "activeAdvanced": "keep",
                "other": null
            }),
        );
        assert_eq!(hearing["speechProviderSettings"], serde_json::json!({}));
        assert_eq!(
            hearing["transcriptionProviderSettings"],
            serde_json::json!({"engine": "whisper"})
        );
        assert_eq!(hearing["activeAdvanced"], serde_json::json!("keep"));
        assert_eq!(hearing["other"], serde_json::Value::Null);
        let vision = normalize_settings_shape("vision", serde_json::json!({}));
        for field in SETTINGS_OBJECT_FIELDS {
            assert_eq!(vision[*field], serde_json::json!({}), "{field}");
        }
        // Other sections and non-object payloads are returned untouched.
        let chat = serde_json::json!({"speechProviderSettings": null});
        assert_eq!(normalize_settings_shape("chat", chat.clone()), chat);
        let scalar = serde_json::json!("text");
        assert_eq!(normalize_settings_shape("hearing", scalar.clone()), scalar);
    }
}
