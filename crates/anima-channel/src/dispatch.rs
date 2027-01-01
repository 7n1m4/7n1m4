// SPDX-License-Identifier: MIT

//! Typed RPC dispatch for the `rpc` message family.
//!
//! This is a deliberately small, fully local slice of the AIRI gateway
//! protocol — no network calls, no filesystem, no GUI bridge. It replaces
//! the old `rpc` payload-echo placeholder with a real registry of handlers,
//! while keeping the wire envelope the channel server has always spoken:
//!
//! ```text
//! client → { "type": "rpc", "action": "<method>", "payload": {…}, "id": "<optional client id>" }
//! server → { "type": "rpc", "action": "<method>", "ok": true,  "data": …,                     "id": "<echoed>" }
//! server → { "type": "rpc", "action": "<method>", "ok": false, "error": { "code": "…", … },   "id": "<echoed>" }
//! ```
//!
//! `id` is echoed verbatim when the client sent one and omitted otherwise.
//! Success replies carry `data`; failure replies carry `error` with a
//! stable `code` string (see [`RpcError::code`]).
//!
//! ## Handler table
//!
//! | Method             | Result `data` shape                                                              | Notes |
//! |--------------------|----------------------------------------------------------------------------------|-------|
//! | `runtime.ping`     | `{ "pong": true, "time": <unix secs>, "uptimeSeconds": <secs> }`                 | Liveness probe |
//! | `runtime.status`   | `{ "app": "anima-daemon", "version": <CARGO_PKG_VERSION>, "pid": <u32>, … }`        | Build/process info |
//! | `gateway.config`   | `{ "hostname": <str>, "port": <number> }`                                        | **Never** includes `authToken` |
//! | `gateway.auth`     | `{ "authenticated": true, "sessionStartedMs": <ms> }`                            | Relies on the prior handshake |
//! | `event.subscribe`  | `{ "topics": ["lip_sync.rms", …] }` (resulting topic set)                         | Opt in to server-initiated event frames |
//! | `event.unsubscribe`| `{ "topics": ["lip_sync.rms", …] }` (resulting topic set)                         | Opt out; no events are sent by default |
//! | `renderer.*`       | handler-defined | Embedder-registered read-only handlers; unregistered methods are `rpc_not_implemented` |
//! | anything else      | —                                                                                | `rpc_unknown_method` |
//!
//! ## Payload rules
//!
//! A missing payload is treated as an empty object (`{}`). A present payload
//! must be a JSON object; anything else (number, string, boolean, array) is
//! rejected with `rpc_bad_payload` before a handler runs — including for
//! `renderer.*`.
//!
//! ## Error codes (stable)
//!
//! - `rpc_unknown_method` — no handler is registered for the top-level method.
//! - `rpc_not_implemented` — a `renderer.<method>` with no embedder-registered
//!   handler for `<method>`.
//! - `rpc_bad_payload` — the `payload` field is not a JSON object.
//! - `rpc_bad_topics` — an `event.subscribe` / `event.unsubscribe` payload has
//!   no `topics` array, or it is empty / non-string.
//! - `rpc_bad_topic` — a subscribe/unsubscribe topic string is not in the
//!   five-topic [`EventTopic`] vocabulary.
//! - `rpc_handler_error` — a registered renderer handler returned `Err(msg)`
//!   (message truncated to 512 chars).
//! - `rpc_handler_timeout` — a renderer handler exceeded the server-side
//!   deadline; the reader thread stays free while its worker finishes.
//! - `rpc_handler_panic` — a registered renderer handler panicked; the client
//!   gets a generic message, the payload is logged server-side only.
//! - `rpc_actions_disabled` — a registered renderer handler refused because
//!   the gateway GUI-dispatch actions flag (`allowActions` in
//!   `server-channel/config.json`) is off. Off by default; opt-in only.
//!
//! `gateway.config` never serializes the auth token into its reply; the
//! config token is the session's only authenticator and stays server-side.
//!
//! ## Renderer handlers
//!
//! Embedders register read-only handlers for `renderer.*` methods via
//! [`RendererHandlers`]; the map travels behind an `Arc` and is consulted
//! only under the `renderer.` prefix. Handlers receive the sub-method name
//! (e.g. `info` for `renderer.info`) and the already-validated JSON object
//! payload. They receive and return plain JSON (never the token or the
//! config). Registered handlers run off the connection's reader thread under
//! a server-side deadline; built-ins stay on the reader. A panicking handler
//! does not take the connection down — see [`RpcError::renderer_handler_panic`].

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::event_bus::EventLane;
use crate::wire::{
    EventSubscriptionReply, EventTopic, GatewayAuthReply, GatewayConfigReply, RuntimePingReply,
    RuntimeStatusReply,
};

/// Protocol identifier reported by `runtime.status`.
pub const PROTOCOL: &str = "airi-channel/1";

/// Application name reported by `runtime.status`.
pub const APP_NAME: &str = "anima-daemon";

/// RPC action that adds topics to the session's event-lane subscription.
pub const EVENT_SUBSCRIBE: &str = "event.subscribe";
/// RPC action that removes topics from the session's event-lane subscription.
pub const EVENT_UNSUBSCRIBE: &str = "event.unsubscribe";

/// A JSON payload as it arrived on the wire (or an empty object when absent).
pub type Payload = Value;
/// A handler's successful result, serialized into the reply's `data` field.
pub type RpcValue = Value;

/// A renderer-bridge handler: maps the `renderer.<method>` sub-method and
/// validated JSON object payload to a JSON value (sent verbatim as `data`)
/// or a plain error message.
///
/// Handlers never receive the auth token, the config, or any credential —
/// only the method name and the payload object. They run on the connection
/// thread, so they must be quick, must never block the GUI event loop, and
/// must not touch toolkit objects directly. Return plain JSON in, plain JSON
/// out.
///
/// NOTE (deliberate deviation from the initial lane brief, which asked for
/// `Send + 'static` only): the registry is shared by reference across all
/// connection threads behind an `Arc`, which also requires `Sync` on the
/// boxed trait object — so the bound is `Send + Sync + 'static`. Callers
/// implementing handlers with non-`Sync` captures will not compile, which
/// is the desired property here.
pub type RendererHandler =
    dyn Fn(&str, &serde_json::Value) -> Result<serde_json::Value, String> + Send + Sync + 'static;
/// The renderer handler registry: `renderer.<method>` → handler.
///
/// An empty map is the default — `renderer.*` then replies with
/// `rpc_not_implemented`, exactly as before the registry existed.
pub type RendererHandlers = std::collections::HashMap<String, Box<RendererHandler>>;

/// Per-server / per-session context handed to RPC handlers.
///
/// `RpcContext::new` captures the server start instant; clones handed to
/// individual sessions via [`RpcContext::for_session`] keep the shared
/// server-start instant (so `uptimeSeconds` is server uptime) while stamping
/// their own `session_started_ms`.
#[derive(Debug, Clone)]
pub struct RpcContext {
    hostname: String,
    port: u16,
    server_started: Instant,
    session_started_ms: u64,
    /// This connection's bounded event lane; mutated by the subscribe RPCs
    /// and drained by the connection's reader thread.
    event_lane: EventLane,
}

impl RpcContext {
    /// Capture a fresh context: server uptime starts now.
    pub fn new(hostname: impl Into<String>, port: u16) -> Self {
        Self {
            hostname: hostname.into(),
            port,
            server_started: Instant::now(),
            session_started_ms: now_ms(),
            event_lane: EventLane::with_defaults(),
        }
    }

    /// Clone this context for a new session, keeping the server-start instant
    /// and stamping a fresh `session_started_ms`. Each session gets its own
    /// event lane so subscriptions never leak between connections.
    pub(crate) fn for_session(&self) -> Self {
        Self {
            hostname: self.hostname.clone(),
            port: self.port,
            server_started: self.server_started,
            session_started_ms: now_ms(),
            event_lane: EventLane::with_defaults(),
        }
    }

    /// This session's event lane. The server registers it with the shared
    /// [`EventBus`](crate::EventBus) when the connection is accepted.
    pub fn event_lane(&self) -> &EventLane {
        &self.event_lane
    }

    /// Hostname the server is bound to.
    pub fn hostname(&self) -> &str {
        &self.hostname
    }

    /// Port the server is bound to (or the port the OS assigned for `0`).
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Whole seconds since the server context was created.
    pub fn uptime_seconds(&self) -> u64 {
        self.server_started.elapsed().as_secs()
    }

    /// Milliseconds since the Unix epoch when this session's context was created.
    pub fn session_started_ms(&self) -> u64 {
        self.session_started_ms
    }
}

/// A typed RPC failure. `code` is a stable string clients may match on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    code: &'static str,
    message: String,
}

impl RpcError {
    /// `rpc_unknown_method` — no handler registered for `action`.
    pub fn unknown_method(action: &str) -> Self {
        Self {
            code: "rpc_unknown_method",
            message: format!("unknown rpc method: '{action}'"),
        }
    }

    /// `rpc_not_implemented` — no embedder-registered handler exists for
    /// `renderer.<method>`.
    pub fn renderer_not_implemented(method: &str) -> Self {
        Self {
            code: "rpc_not_implemented",
            message: format!(
                "renderer.{method} is not wired in this build — see docs/phase-notes/p9-lane-channel-rpc.md"
            ),
        }
    }

    /// `rpc_actions_disabled` — a registered renderer handler refused because
    /// the gateway GUI-dispatch actions flag (`allowActions` in
    /// `server-channel/config.json`) is off. Off by default; opt-in only.
    /// The message never includes the config contents.
    pub fn actions_disabled() -> Self {
        Self {
            code: "rpc_actions_disabled",
            message: "gateway actions are disabled (set allowActions=true to enable)".to_string(),
        }
    }

    /// `rpc_handler_error` — a registered renderer handler returned `Err`.
    /// The message is truncated to 512 chars.
    pub fn renderer_handler_error(message: &str) -> Self {
        Self {
            code: "rpc_handler_error",
            message: message.chars().take(512).collect(),
        }
    }

    /// `rpc_handler_panic` — a registered renderer handler panicked. The
    /// client gets a fixed generic message; the panic payload is logged
    /// server-side and never reaches the wire.
    pub fn renderer_handler_panic() -> Self {
        Self {
            code: "rpc_handler_panic",
            message: "renderer handler panicked — see server log".to_string(),
        }
    }

    /// `rpc_handler_timeout` — a handler did not reply within the server-side
    /// deadline. The message never includes handler internals or payload data.
    pub fn handler_timeout(deadline: Duration) -> Self {
        Self {
            code: "rpc_handler_timeout",
            message: format!("renderer handler exceeded server deadline of {deadline:?}"),
        }
    }

    /// `rpc_bad_payload` — `payload` was present but not a JSON object.
    pub fn bad_payload(message: &str) -> Self {
        Self {
            code: "rpc_bad_payload",
            message: message.to_string(),
        }
    }

    /// `rpc_bad_topics` — an event subscribe/unsubscribe payload had a missing,
    /// empty or non-array `topics` field (or a non-string entry).
    pub fn bad_topics(message: &str) -> Self {
        Self {
            code: "rpc_bad_topics",
            message: message.to_string(),
        }
    }

    /// `rpc_bad_topic` — a topic string outside the five-topic vocabulary.
    pub fn bad_topic(topic: &str) -> Self {
        Self {
            code: "rpc_bad_topic",
            message: format!("unknown event topic: '{topic}'"),
        }
    }

    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// Human-readable error message.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for RpcError {}

/// The dispatch registry. Stateless — handlers are pure functions over
/// [`RpcContext`] and the payload; dispatch is a plain `match`.
pub struct RpcRegistry;

impl RpcRegistry {
    /// Every method this registry implements, for docs and tests.
    pub const METHODS: &'static [&'static str] = &[
        "runtime.ping",
        "runtime.status",
        "gateway.config",
        "gateway.auth",
        EVENT_SUBSCRIBE,
        EVENT_UNSUBSCRIBE,
    ];

    /// Dispatch `action` with `payload` to its handler.
    ///
    /// `renderer.<method>` is looked up in `renderer_handlers` (the map is
    /// consulted only under the `renderer.` prefix); anything else is the
    /// built-in `match` above. The caller has already authenticated the
    /// session by this point — handlers rely on that and perform no further
    /// authentication.
    ///
    /// Renderer handler failures surface as typed errors: `Err(msg)` from a
    /// handler becomes `rpc_handler_error` (truncated), a panic becomes
    /// `rpc_handler_panic` (generic message; the panic is logged server-side),
    /// and a handler that outlives the supplied deadline becomes
    /// `rpc_handler_timeout` while the reader thread carries on.
    pub fn dispatch(
        ctx: &RpcContext,
        action: &str,
        payload: &Payload,
        renderer_handlers: &Arc<RendererHandlers>,
    ) -> Result<RpcValue, RpcError> {
        Self::dispatch_with_deadline(ctx, action, payload, renderer_handlers, None)
    }

    /// Dispatch with a mandatory server-side deadline for registered handlers.
    ///
    /// The handler runs on a dedicated worker thread; the calling reader
    /// thread waits at most `deadline` for its reply. Built-in RPCs stay on
    /// the caller because they never touch external systems. A timeout is
    /// reported as [`RpcError::handler_timeout`]; the worker keeps running
    /// (handlers own their client lifecycle and cleanup), so no handler state
    /// is cancelled behind its back.
    pub fn dispatch_with_deadline(
        ctx: &RpcContext,
        action: &str,
        payload: &Payload,
        renderer_handlers: &Arc<RendererHandlers>,
        deadline: Option<Duration>,
    ) -> Result<RpcValue, RpcError> {
        match action {
            "runtime.ping" => runtime_ping(ctx, payload),
            "runtime.status" => runtime_status(ctx, payload),
            "gateway.config" => gateway_config(ctx, payload),
            "gateway.auth" => gateway_auth(ctx, payload),
            EVENT_SUBSCRIBE => event_subscribe(ctx, payload, true),
            EVENT_UNSUBSCRIBE => event_subscribe(ctx, payload, false),
            _ => {
                // Embedders (e.g. the daemon) may register handlers under their
                // full action name (such as "core.status") in addition to the
                // "renderer.<method>" namespace. Consult the registry for an
                // exact match before reporting an unknown method.
                let method = if renderer_handlers.contains_key(action) {
                    Some(action)
                } else {
                    action.strip_prefix("renderer.")
                };
                match method {
                    Some(method) => match deadline {
                        Some(deadline) => dispatch_renderer_with_deadline(
                            renderer_handlers,
                            method,
                            payload,
                            deadline,
                        ),
                        None => dispatch_renderer(renderer_handlers, method, payload),
                    },
                    None => Err(RpcError::unknown_method(action)),
                }
            }
        }
    }
}

/// Actions dispatched without blocking the connection reader. Only the ACP
/// prompt verbs qualify: a turn can wait minutes for a human
/// `acp.answer_permission` reply on the same socket, so the connection loop
/// must stay free to read that reply (and drain events / heartbeats) while
/// the turn runs. Every other registered verb keeps the existing
/// reader-blocking deadline semantics.
const DEFERRED_ACTIONS: [&str; 2] = ["acp.run", "acp.prompt"];

/// Maximum deferred (non-blocking) RPCs outstanding on one connection.
/// Bounds the extra worker threads a single authenticated client can pin;
/// excess calls fail immediately with `rpc_handler_error` instead of
/// spawning another worker.
pub(crate) const MAX_DEFERRED_PER_CONNECTION: usize = 4;

/// Outcome of one deferred handler invocation, delivered exactly once by
/// its worker thread (panic already converted to the typed error).
type DeferredOutcome = Result<RpcValue, RpcError>;

/// Raw outcome sent by a handler worker thread: the `catch_unwind` result
/// of `Ok(handler_result)` / `Err(panic_payload)`, converted to a typed
/// [`DeferredOutcome`] by [`renderer_worker_outcome`].
type WorkerOutcome = std::thread::Result<Result<RpcValue, String>>;

/// A deferred RPC in flight on this connection: its worker's reply channel
/// plus the wire identity needed to frame the eventual reply. Lives in
/// `Session`, never in the lossy event lane.
#[derive(Debug)]
pub(crate) struct DeferredRpc {
    pub(crate) action: String,
    pub(crate) id: Option<Value>,
    deadline: Instant,
    handler_deadline: Duration,
    receiver: std::sync::mpsc::Receiver<WorkerOutcome>,
}

impl DeferredRpc {
    /// Start `action` on its own worker thread without waiting for it.
    ///
    /// Payload validation and handler lookup happen on the calling thread
    /// first, so `rpc_bad_payload` / `rpc_not_implemented` still fail
    /// synchronously. The worker runs the handler behind the same
    /// `catch_unwind` + error conversion as [`dispatch_renderer`]; handler
    /// `Err` mapping (`actions-disabled` prefix etc.) is unchanged. No
    /// nested timer thread is spawned: expiry is enforced by the
    /// connection loop when it polls [`Self::poll`].
    pub(crate) fn start(
        renderer_handlers: &Arc<RendererHandlers>,
        method: &str,
        payload: Payload,
        handler_deadline: Duration,
    ) -> Result<Self, RpcError> {
        require_object_payload(&payload)?;
        if !renderer_handlers.contains_key(method) {
            return Err(RpcError::renderer_not_implemented(method));
        }
        let receiver =
            spawn_renderer_worker(renderer_handlers, method, payload, "airi-channel-deferred-")?;
        Ok(Self {
            action: method.to_string(),
            // Wire id is stamped by the caller (`Session`) once started;
            // keeping it out of `start` lets the error arm reuse it.
            id: None,
            deadline: Instant::now() + handler_deadline,
            handler_deadline,
            receiver,
        })
    }

    /// Non-blocking poll: `Some(outcome)` once the worker finished or the
    /// deadline expired (typed `rpc_handler_timeout`, same message as the
    /// blocking path). On timeout the receiver is dropped; the detached
    /// worker's late send then fails harmlessly and its state drops alone.
    pub(crate) fn poll(&mut self) -> Option<DeferredOutcome> {
        // Deadline first: a worker result that landed after the deadline
        // (but before this poll) must not bypass the typed timeout.
        if Instant::now() >= self.deadline {
            tracing::warn!(method = %self.action, deadline = ?self.handler_deadline, "deferred handler exceeded deadline");
            return Some(Err(RpcError::handler_timeout(self.handler_deadline)));
        }
        match self.receiver.try_recv() {
            Ok(raw) => {
                // Re-check: the worker may have landed just past expiry.
                if Instant::now() >= self.deadline {
                    tracing::warn!(method = %self.action, deadline = ?self.handler_deadline, "deferred handler exceeded deadline");
                    return Some(Err(RpcError::handler_timeout(self.handler_deadline)));
                }
                Some(renderer_worker_outcome(&self.action, raw))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err(
                RpcError::renderer_handler_error("renderer handler worker died"),
            )),
        }
    }
}

/// Whether `action` dispatches on the deferred (non-blocking) path. Only
/// consulted for actions with a registered handler (exact-match lookup,
/// mirroring [`RpcRegistry::dispatch_with_deadline`]).
pub(crate) fn is_deferred_action(action: &str) -> bool {
    DEFERRED_ACTIONS.contains(&action)
}

/// Reject a present-but-not-object payload. Missing (`null`) is accepted.
fn require_object_payload(payload: &Payload) -> Result<(), RpcError> {
    match payload {
        Value::Null | Value::Object(_) => Ok(()),
        _ => Err(RpcError::bad_payload("rpc payload must be a JSON object")),
    }
}

/// Map a renderer handler's `Err(msg)` onto the typed error for the reply.
///
/// Messages starting with `actions-disabled` (the GUI-dispatch core's
/// opt-in refusal, produced when `allowActions` is not enabled in
/// `server-channel/config.json`) map to `rpc_actions_disabled` so clients can
/// match on the stable code. Everything else keeps the historical
/// `rpc_handler_error` mapping — the prefix check is the only special case.
fn renderer_handler_error_from(message: &str) -> RpcError {
    if message.starts_with("actions-disabled") {
        RpcError::actions_disabled()
    } else {
        RpcError::renderer_handler_error(message)
    }
}

/// Dispatch a `renderer.<method>` action. The map is consulted only under
/// the `renderer.` prefix; built-in methods are never shadowed by it.
/// The payload is validated (object or null) before any handler runs, and
/// handlers are invoked behind `catch_unwind` so a panicking renderer
/// handler cannot take the connection — or the server — down with it.
fn dispatch_renderer(
    renderer_handlers: &Arc<RendererHandlers>,
    method: &str,
    payload: &Payload,
) -> Result<RpcValue, RpcError> {
    require_object_payload(payload)?;
    let Some(handler) = renderer_handlers.get(method) else {
        return Err(RpcError::renderer_not_implemented(method));
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(method, payload))) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(message)) => Err(renderer_handler_error_from(&message)),
        Err(panic) => {
            // NOTICE: log the payload server-side; never serialize it into
            // the client reply (it can hold arbitrary handler internals).
            let detail = panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "<non-string panic payload>".to_string());
            tracing::warn!(%detail, %method, "renderer handler panicked");
            Err(RpcError::renderer_handler_panic())
        }
    }
}

/// Spawn the detached worker thread shared by the blocking deadline path
/// and the deferred path. The worker keeps the `Arc<RendererHandlers>`
/// alive even after the caller stops waiting (deadline/disconnect); its
/// late send then fails harmlessly. Returns the raw-outcome receiver.
fn spawn_renderer_worker(
    renderer_handlers: &Arc<RendererHandlers>,
    method: &str,
    payload: Payload,
    name_prefix: &str,
) -> Result<std::sync::mpsc::Receiver<WorkerOutcome>, RpcError> {
    let handlers = Arc::clone(renderer_handlers);
    let owned_method = method.to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name(format!("{name_prefix}{method}"))
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handlers[owned_method.as_str()](&owned_method, &payload)
            }));
            let _ = tx.send(outcome);
        })
        .map_err(|e| RpcError::renderer_handler_error(&format!("failed to start handler: {e}")))?;
    Ok(rx)
}

/// Convert one worker's raw outcome to the typed error/value result:
/// handler `Err` via [`renderer_handler_error_from`], panic logged
/// server-side and mapped to the generic `rpc_handler_panic`.
fn renderer_worker_outcome(method: &str, raw: WorkerOutcome) -> DeferredOutcome {
    match raw {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(message)) => Err(renderer_handler_error_from(&message)),
        Err(panic) => {
            let detail = panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "<non-string panic payload>".to_string());
            tracing::warn!(%detail, method, "renderer handler panicked");
            Err(RpcError::renderer_handler_panic())
        }
    }
}

/// Run a registered renderer handler off the connection's reader thread,
/// with a hard deadline on how long the reader may wait for its reply.
fn dispatch_renderer_with_deadline(
    renderer_handlers: &Arc<RendererHandlers>,
    method: &str,
    payload: &Payload,
    deadline: Duration,
) -> Result<RpcValue, RpcError> {
    require_object_payload(payload)?;
    if !renderer_handlers.contains_key(method) {
        return Err(RpcError::renderer_not_implemented(method));
    }
    let log_method = method.to_string();
    // The payload clone is unavoidable here: the blocking path borrows the
    // session's payload while the worker needs an owned copy.
    let rx = spawn_renderer_worker(
        renderer_handlers,
        method,
        payload.clone(),
        "airi-channel-rpc-",
    )?;
    match rx.recv_timeout(deadline) {
        Ok(raw) => renderer_worker_outcome(&log_method, raw),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            tracing::warn!(method = %method, ?deadline, "renderer handler exceeded deadline");
            Err(RpcError::handler_timeout(deadline))
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(
            RpcError::renderer_handler_error("renderer handler worker died"),
        ),
    }
}

fn runtime_ping(ctx: &RpcContext, payload: &Payload) -> Result<RpcValue, RpcError> {
    require_object_payload(payload)?;
    Ok(serde_json::to_value(RuntimePingReply {
        pong: true,
        time: unix_secs(),
        uptime_seconds: ctx.uptime_seconds(),
    })
    .expect("wire payload serializes"))
}

fn runtime_status(ctx: &RpcContext, payload: &Payload) -> Result<RpcValue, RpcError> {
    require_object_payload(payload)?;
    Ok(serde_json::to_value(RuntimeStatusReply {
        app: APP_NAME.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        pid: std::process::id(),
        uptime_seconds: ctx.uptime_seconds(),
        protocol: PROTOCOL.to_string(),
    })
    .expect("wire payload serializes"))
}

fn gateway_config(ctx: &RpcContext, payload: &Payload) -> Result<RpcValue, RpcError> {
    require_object_payload(payload)?;
    // NOTICE: Never include `authToken` (or any credential) here. The token
    // stays server-side; clients that need it read the config file or the
    // pairing UX, never this reply.
    Ok(serde_json::to_value(GatewayConfigReply {
        hostname: ctx.hostname().to_string(),
        port: ctx.port(),
    })
    .expect("wire payload serializes"))
}

fn gateway_auth(ctx: &RpcContext, payload: &Payload) -> Result<RpcValue, RpcError> {
    require_object_payload(payload)?;
    Ok(serde_json::to_value(GatewayAuthReply {
        authenticated: true,
        session_started_ms: ctx.session_started_ms(),
    })
    .expect("wire payload serializes"))
}

/// Parse the `{"topics": ["…"]}` payload shared by subscribe/unsubscribe.
fn parse_topics(payload: &Payload) -> Result<Vec<EventTopic>, RpcError> {
    let Some(value) = payload.get("topics") else {
        return Err(RpcError::bad_topics(
            "event subscribe/unsubscribe requires a 'topics' array",
        ));
    };
    let array = value
        .as_array()
        .ok_or_else(|| RpcError::bad_topics("'topics' must be an array of topic strings"))?;
    if array.is_empty() {
        return Err(RpcError::bad_topics("'topics' must not be empty"));
    }
    let mut topics = Vec::with_capacity(array.len());
    for value in array {
        let name = value
            .as_str()
            .ok_or_else(|| RpcError::bad_topics("every entry in 'topics' must be a string"))?;
        let topic = name
            .parse::<EventTopic>()
            .map_err(|_| RpcError::bad_topic(name))?;
        if !topics.contains(&topic) {
            topics.push(topic);
        }
    }
    Ok(topics)
}

/// Add or remove topics on this session's event lane and reply with the
/// resulting topic set. No global state is touched: the connection thread
/// drains only this lane and the bus fans out only to subscribed lanes.
fn event_subscribe(
    ctx: &RpcContext,
    payload: &Payload,
    subscribe: bool,
) -> Result<RpcValue, RpcError> {
    require_object_payload(payload)?;
    let topics = parse_topics(payload)?;
    if subscribe {
        ctx.event_lane().subscribe(&topics);
    } else {
        ctx.event_lane().unsubscribe(&topics);
    }
    Ok(serde_json::to_value(EventSubscriptionReply {
        topics: ctx.event_lane().subscribed_topics(),
    })
    .expect("wire payload serializes"))
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx() -> RpcContext {
        RpcContext::new("127.0.0.1", 6121)
    }

    fn empty_handlers() -> Arc<RendererHandlers> {
        Arc::new(RendererHandlers::new())
    }

    /// Dispatch with the default (empty) renderer registry.
    fn dispatch_no_renderers(
        ctx: &RpcContext,
        action: &str,
        payload: &Value,
    ) -> Result<RpcValue, RpcError> {
        RpcRegistry::dispatch(ctx, action, payload, &empty_handlers())
    }

    #[test]
    fn runtime_ping_shape() {
        let out = dispatch_no_renderers(&ctx(), "runtime.ping", &Value::Null).unwrap();
        assert_eq!(out["pong"], json!(true));
        assert!(out["time"].as_u64().unwrap() > 0);
        assert!(out["uptimeSeconds"].as_u64().unwrap() < 60);
    }

    #[test]
    fn runtime_status_shape() {
        let out = dispatch_no_renderers(&ctx(), "runtime.status", &json!({})).unwrap();
        assert_eq!(out["app"], json!("anima-daemon"));
        assert_eq!(out["version"], json!(env!("CARGO_PKG_VERSION")));
        assert!(out["pid"].as_u64().unwrap() > 0);
        assert!(out["uptimeSeconds"].as_u64().is_some());
        assert_eq!(out["protocol"], json!("airi-channel/1"));
    }

    #[test]
    fn gateway_config_never_leaks_token() {
        let out = dispatch_no_renderers(&ctx(), "gateway.config", &Value::Null).unwrap();
        assert_eq!(out["hostname"], json!("127.0.0.1"));
        assert_eq!(out["port"], json!(6121));
        let obj = out.as_object().unwrap();
        assert!(!obj.contains_key("authToken"));
        assert!(!obj.contains_key("auth_token"));
        assert_eq!(obj.len(), 2);
    }

    #[test]
    fn gateway_auth_shape() {
        let out = dispatch_no_renderers(&ctx(), "gateway.auth", &Value::Null).unwrap();
        assert_eq!(out["authenticated"], json!(true));
        assert!(out["sessionStartedMs"].as_u64().unwrap() > 0);
    }

    #[test]
    fn unknown_method_is_typed_error() {
        let err = dispatch_no_renderers(&ctx(), "stage.move", &json!({})).unwrap_err();
        assert_eq!(err.code(), "rpc_unknown_method");
        assert!(err.message().contains("stage.move"));
    }

    #[test]
    fn unknown_method_alongside_valid_runtime_request() {
        let context = ctx();
        let err = dispatch_no_renderers(&context, "stage.move", &json!({})).unwrap_err();
        assert_eq!(err.code(), "rpc_unknown_method");
        assert!(err.message().contains("stage.move"));
        let out = dispatch_no_renderers(&context, "runtime.ping", &Value::Null).unwrap();
        assert_eq!(out["pong"], json!(true));
    }

    #[test]
    fn renderer_namespace_is_not_implemented() {
        for action in ["renderer.getModels", "renderer.dispatch", "renderer.x"] {
            let err = dispatch_no_renderers(&ctx(), action, &json!({})).unwrap_err();
            assert_eq!(err.code(), "rpc_not_implemented", "action {action}");
            assert!(err
                .message()
                .contains("docs/phase-notes/p9-lane-channel-rpc.md"));
        }
    }

    #[test]
    fn bare_renderer_prefix_is_unknown_method() {
        let err = dispatch_no_renderers(&ctx(), "renderer", &json!({})).unwrap_err();
        assert_eq!(err.code(), "rpc_unknown_method");
    }

    fn info_handlers() -> Arc<RendererHandlers> {
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "info".to_string(),
            Box::new(|method: &str, payload: &Value| {
                assert_eq!(method, "info");
                Ok(json!({ "echoMethod": method, "echoPayload": payload }))
            }),
        );
        Arc::new(handlers)
    }

    #[test]
    fn registered_renderer_handler_returns_data_verbatim() {
        let out = RpcRegistry::dispatch(
            &ctx(),
            "renderer.info",
            &json!({ "q": "status" }),
            &info_handlers(),
        )
        .unwrap();
        assert_eq!(
            out,
            json!({ "echoMethod": "info", "echoPayload": { "q": "status" } })
        );
    }

    #[test]
    fn renderer_handler_receives_method_and_payload() {
        use std::sync::{Arc, Mutex};
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_in_handler = Arc::clone(&seen);
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "getModels".to_string(),
            Box::new(move |method: &str, payload: &Value| {
                seen_in_handler
                    .lock()
                    .unwrap()
                    .push((method.to_string(), payload.clone()));
                Ok(json!({ "ok": true }))
            }),
        );
        let out = RpcRegistry::dispatch(
            &ctx(),
            "renderer.getModels",
            &json!({ "limit": 3 }),
            &Arc::new(handlers),
        )
        .unwrap();
        assert_eq!(out, json!({ "ok": true }));
        let seen = seen.lock().unwrap();
        assert_eq!(
            seen.as_slice(),
            [("getModels".to_string(), json!({ "limit": 3 }))]
        );
    }

    #[test]
    fn renderer_handler_error_is_typed_and_truncated() {
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "explode".to_string(),
            Box::new(|_method: &str, _payload: &Value| Err("boom".repeat(200))),
        );
        let err = RpcRegistry::dispatch(
            &ctx(),
            "renderer.explode",
            &Value::Null,
            &Arc::new(handlers),
        )
        .unwrap_err();
        assert_eq!(err.code(), "rpc_handler_error");
        assert_eq!(err.message().len(), 512);
        assert!(err.message().starts_with("boomboom"));
    }

    #[test]
    fn renderer_handler_short_error_is_not_truncated() {
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "explode".to_string(),
            Box::new(|_method: &str, _payload: &Value| Err("nope".to_string())),
        );
        let err = RpcRegistry::dispatch(
            &ctx(),
            "renderer.explode",
            &Value::Null,
            &Arc::new(handlers),
        )
        .unwrap_err();
        assert_eq!(err.code(), "rpc_handler_error");
        assert_eq!(err.message(), "nope");
    }

    #[test]
    fn handler_error_then_success() {
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "echo".to_string(),
            Box::new(|_method: &str, payload: &Value| {
                if payload.get("mode") == Some(&json!("bad")) {
                    Err("bad mode".to_string())
                } else {
                    Ok(payload.clone())
                }
            }),
        );
        let handlers = Arc::new(handlers);
        let err = RpcRegistry::dispatch(
            &ctx(),
            "renderer.echo",
            &json!({ "id": "req-1", "mode": "bad" }),
            &handlers,
        )
        .unwrap_err();
        assert_eq!(err.code(), "rpc_handler_error");
        assert_eq!(err.message(), "bad mode");
        let out = RpcRegistry::dispatch(
            &ctx(),
            "renderer.echo",
            &json!({ "id": "req-1", "mode": "good" }),
            &handlers,
        )
        .unwrap();
        assert_eq!(out, json!({ "id": "req-1", "mode": "good" }));
    }

    #[test]
    fn renderer_handler_actions_disabled_maps_to_actions_disabled() {
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "notify".to_string(),
            Box::new(|_method: &str, _payload: &Value| {
                Err("actions-disabled: gateway actions are off; set \"allowActions\": true in /tmp/example/server-channel/config.json".to_string())
            }),
        );
        let err = RpcRegistry::dispatch(&ctx(), "renderer.notify", &json!({}), &Arc::new(handlers))
            .unwrap_err();
        assert_eq!(err.code(), "rpc_actions_disabled");
        assert_eq!(
            err.message(),
            "gateway actions are disabled (set allowActions=true to enable)"
        );
        // Other handler errors keep the historical mapping.
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "explode".to_string(),
            Box::new(|_method: &str, _payload: &Value| {
                Err("boom actions-disabled (not a prefix)".to_string())
            }),
        );
        let err =
            RpcRegistry::dispatch(&ctx(), "renderer.explode", &json!({}), &Arc::new(handlers))
                .unwrap_err();
        assert_eq!(err.code(), "rpc_handler_error");
    }

    #[test]
    fn renderer_handler_panic_is_caught_and_generic() {
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "boom".to_string(),
            Box::new(|_method: &str, _payload: &Value| -> Result<Value, String> { panic!("boom") }),
        );
        let err = RpcRegistry::dispatch(&ctx(), "renderer.boom", &Value::Null, &Arc::new(handlers))
            .unwrap_err();
        assert_eq!(err.code(), "rpc_handler_panic");
        assert_eq!(err.message(), "renderer handler panicked — see server log");
        // The test itself survives; the connection would stay open.
    }

    #[test]
    fn unregistered_renderer_method_is_not_implemented_with_docs_path() {
        let err = dispatch_no_renderers(&ctx(), "renderer.whatever", &json!({})).unwrap_err();
        assert_eq!(err.code(), "rpc_not_implemented");
        assert!(err.message().contains("renderer.whatever"));
        assert!(err
            .message()
            .contains("docs/phase-notes/p9-lane-channel-rpc.md"));
    }

    #[test]
    fn renderer_registry_cannot_shadow_builtin_methods() {
        let mut handlers = RendererHandlers::new();
        for key in [
            "runtime.ping",
            "gateway.config",
            "gateway.auth",
            "runtime.status",
        ] {
            handlers.insert(
                key.to_string(),
                Box::new(|_method: &str, _payload: &Value| Ok(json!({ "shadowed": true }))),
            );
        }
        let out = dispatch_no_renderers(&ctx(), "runtime.ping", &Value::Null).unwrap();
        assert_eq!(out["pong"], json!(true));
        let out = dispatch_no_renderers(&ctx(), "gateway.auth", &Value::Null).unwrap();
        assert_eq!(out["authenticated"], json!(true));
        // And the same map is consulted (only) under the renderer. prefix —
        // "renderer.runtime.ping" looks up the sub-method "runtime.ping".
        let out = RpcRegistry::dispatch(
            &ctx(),
            "renderer.runtime.ping",
            &Value::Null,
            &Arc::new(handlers),
        )
        .unwrap();
        assert_eq!(out, json!({ "shadowed": true }));
    }

    #[test]
    fn renderer_handler_rejects_non_object_payload() {
        let err = RpcRegistry::dispatch(&ctx(), "renderer.info", &json!([1, 2]), &info_handlers())
            .unwrap_err();
        assert_eq!(err.code(), "rpc_bad_payload");
    }

    #[test]
    fn bare_renderer_dot_is_not_implemented() {
        // "renderer." with an empty sub-method has no registered handler.
        let err = dispatch_no_renderers(&ctx(), "renderer.", &json!({})).unwrap_err();
        assert_eq!(err.code(), "rpc_not_implemented");
    }

    #[test]
    fn non_object_payloads_are_bad_payload() {
        for payload in [json!(5), json!("text"), json!(true), json!([1, 2])] {
            let err = dispatch_no_renderers(&ctx(), "runtime.ping", &payload).unwrap_err();
            assert_eq!(err.code(), "rpc_bad_payload", "payload {payload}");
        }
    }

    #[test]
    fn null_and_object_payloads_are_accepted() {
        for payload in [Value::Null, json!({}), json!({"verbose": true})] {
            assert!(dispatch_no_renderers(&ctx(), "runtime.ping", &payload).is_ok());
        }
    }

    #[test]
    fn registry_methods_are_documented_table() {
        assert_eq!(
            RpcRegistry::METHODS,
            &[
                "runtime.ping",
                "runtime.status",
                "gateway.config",
                "gateway.auth",
                EVENT_SUBSCRIBE,
                EVENT_UNSUBSCRIBE,
            ]
        );
    }

    #[test]
    fn event_subscribe_and_unsubscribe_update_lane() {
        let ctx = ctx();
        let out = dispatch_no_renderers(
            &ctx,
            EVENT_SUBSCRIBE,
            &json!({"topics": ["lip_sync.rms", "emotion.tag"]}),
        )
        .unwrap();
        assert_eq!(
            out["topics"],
            json!(["lip_sync.rms", "emotion.tag"]),
            "reply carries the resulting topic set"
        );
        assert!(ctx
            .event_lane()
            .subscribed_topics()
            .contains(&EventTopic::LipSyncRms));
        assert!(ctx
            .event_lane()
            .subscribed_topics()
            .contains(&EventTopic::EmotionTag));

        // Idempotent add, then an unsubscribe that leaves one topic.
        let out =
            dispatch_no_renderers(&ctx, EVENT_SUBSCRIBE, &json!({"topics": ["lip_sync.rms"]}))
                .unwrap();
        assert_eq!(out["topics"], json!(["lip_sync.rms", "emotion.tag"]));
        let out = dispatch_no_renderers(
            &ctx,
            EVENT_UNSUBSCRIBE,
            &json!({"topics": ["lip_sync.rms"]}),
        )
        .unwrap();
        assert_eq!(out["topics"], json!(["emotion.tag"]));
        assert!(!ctx
            .event_lane()
            .subscribed_topics()
            .contains(&EventTopic::LipSyncRms));
    }

    #[test]
    fn event_subscribe_rejects_bad_topic_and_bad_payload() {
        let ctx = ctx();
        let err = dispatch_no_renderers(&ctx, EVENT_SUBSCRIBE, &json!({"topics": ["noise"]}))
            .unwrap_err();
        assert_eq!(err.code(), "rpc_bad_topic");
        assert!(err.message().contains("noise"));
        assert!(
            ctx.event_lane().subscribed_topics().is_empty(),
            "a rejected subscribe must not mutate the set"
        );

        for payload in [
            json!({}),
            json!({"topics": []}),
            json!({"topics": "lip_sync.rms"}),
            json!({"topics": [7]}),
        ] {
            let err = dispatch_no_renderers(&ctx, EVENT_SUBSCRIBE, &payload).unwrap_err();
            assert_eq!(err.code(), "rpc_bad_topics", "payload {payload}");
        }
        let err = dispatch_no_renderers(&ctx, EVENT_UNSUBSCRIBE, &json!([1])).unwrap_err();
        assert_eq!(err.code(), "rpc_bad_payload");
    }

    #[test]
    fn deferred_rpc_returns_outcome_without_needing_a_reader() {
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "acp.run".to_string(),
            Box::new(|method: &str, payload: &Value| {
                Ok(json!({ "echoMethod": method, "echoPayload": payload }))
            }),
        );
        let mut deferred = DeferredRpc::start(
            &Arc::new(handlers),
            "acp.run",
            json!({ "prompt": "hi" }),
            Duration::from_secs(5),
        )
        .unwrap();
        // Poll (never block) until the worker lands; a generous bound keeps
        // the test deterministic on loaded machines.
        let deadline = Instant::now() + Duration::from_secs(5);
        let outcome = loop {
            if let Some(outcome) = deferred.poll() {
                break outcome;
            }
            assert!(Instant::now() < deadline, "deferred outcome never arrived");
            std::thread::sleep(Duration::from_millis(1));
        };
        let out = outcome.unwrap();
        assert_eq!(out["echoMethod"], json!("acp.run"));
        assert_eq!(out["echoPayload"], json!({ "prompt": "hi" }));
    }

    #[test]
    fn deferred_rpc_expires_with_typed_timeout() {
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "acp.prompt".to_string(),
            Box::new(|_method: &str, _payload: &Value| {
                std::thread::sleep(Duration::from_secs(30));
                Ok(json!({}))
            }),
        );
        let mut deferred = DeferredRpc::start(
            &Arc::new(handlers),
            "acp.prompt",
            json!({}),
            Duration::from_millis(10),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let outcome = loop {
            if let Some(outcome) = deferred.poll() {
                break outcome;
            }
            assert!(Instant::now() < deadline, "deferred deadline never expired");
            std::thread::sleep(Duration::from_millis(1));
        };
        let err = outcome.unwrap_err();
        assert_eq!(err.code(), "rpc_handler_timeout");
        assert!(err.message().contains("10ms"), "{}", err.message());
    }

    #[test]
    fn deferred_rpc_error_and_panic_conversion_matches_blocking_path() {
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "acp.run".to_string(),
            Box::new(|_method: &str, _payload: &Value| {
                Err("actions-disabled: gateway actions are off".to_string())
            }),
        );
        let mut deferred = DeferredRpc::start(
            &Arc::new(handlers),
            "acp.run",
            json!({}),
            Duration::from_secs(5),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let err = loop {
            if let Some(outcome) = deferred.poll() {
                break outcome.unwrap_err();
            }
            assert!(Instant::now() < deadline, "deferred error never arrived");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(err.code(), "rpc_actions_disabled");

        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "acp.prompt".to_string(),
            Box::new(|_method: &str, _payload: &Value| -> Result<Value, String> { panic!("boom") }),
        );
        let mut deferred = DeferredRpc::start(
            &Arc::new(handlers),
            "acp.prompt",
            Value::Null,
            Duration::from_secs(5),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let err = loop {
            if let Some(outcome) = deferred.poll() {
                break outcome.unwrap_err();
            }
            assert!(Instant::now() < deadline, "deferred panic never arrived");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(err.code(), "rpc_handler_panic");
    }

    #[test]
    fn deferred_rpc_validates_payload_and_handler_synchronously() {
        let handlers: Arc<RendererHandlers> = Arc::new(RendererHandlers::new());
        let err = DeferredRpc::start(&handlers, "acp.run", json!({}), Duration::from_secs(5))
            .unwrap_err();
        assert_eq!(err.code(), "rpc_not_implemented");
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "acp.run".to_string(),
            Box::new(|_method: &str, _payload: &Value| Ok(json!({}))),
        );
        let err = DeferredRpc::start(
            &Arc::new(handlers),
            "acp.run",
            json!([1, 2]),
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(err.code(), "rpc_bad_payload");
    }

    #[test]
    fn deferred_rpc_late_result_after_deadline_still_times_out() {
        // Worker finishes at ~30 ms but nothing polls until after the
        // 10 ms deadline: the landed result must not bypass the timeout.
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "acp.run".to_string(),
            Box::new(|_method: &str, _payload: &Value| {
                std::thread::sleep(Duration::from_millis(30));
                Ok(json!({ "late": true }))
            }),
        );
        let mut deferred = DeferredRpc::start(
            &Arc::new(handlers),
            "acp.run",
            json!({}),
            Duration::from_millis(10),
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(60));
        let err = deferred.poll().expect("past deadline").unwrap_err();
        assert_eq!(err.code(), "rpc_handler_timeout");
    }

    #[test]
    fn deferred_action_set_is_exactly_the_acp_prompt_verbs() {
        assert!(is_deferred_action("acp.run"));
        assert!(is_deferred_action("acp.prompt"));
        assert!(!is_deferred_action("acp.cancel"));
        assert!(!is_deferred_action("acp.answer_permission"));
        assert!(!is_deferred_action("renderer.acp.run"));
        assert!(!is_deferred_action("core.status"));
    }

    #[test]
    fn each_session_gets_an_independent_event_lane() {
        let server_ctx = ctx();
        let a = server_ctx.for_session();
        let b = server_ctx.for_session();
        dispatch_no_renderers(&a, EVENT_SUBSCRIBE, &json!({"topics": ["lip_sync.rms"]})).unwrap();
        assert!(a
            .event_lane()
            .subscribed_topics()
            .contains(&EventTopic::LipSyncRms));
        assert!(
            b.event_lane().subscribed_topics().is_empty(),
            "subscriptions must not leak between connections"
        );
    }
}

#[cfg(test)]
mod tdd_w096_tests {
    use super::*;
    use serde_json::json;

    fn tctx() -> RpcContext {
        RpcContext::new("127.0.0.1", 6121)
    }

    fn empty() -> Arc<RendererHandlers> {
        Arc::new(RendererHandlers::new())
    }

    #[test]
    fn exact_match_non_renderer_handler_dispatches_and_unknown_core_action_errors() {
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "core.status".to_string(),
            Box::new(|method: &str, payload: &Value| {
                Ok(json!({ "method": method, "payload": payload }))
            }),
        );
        let handlers = Arc::new(handlers);
        let out =
            RpcRegistry::dispatch(&tctx(), "core.status", &json!({"verbose": true}), &handlers)
                .unwrap();
        assert_eq!(out["method"], json!("core.status"));
        assert_eq!(out["payload"], json!({"verbose": true}));

        let err = RpcRegistry::dispatch(&tctx(), "core.other", &json!({}), &handlers).unwrap_err();
        assert_eq!(err.code(), "rpc_unknown_method");
        assert!(err.message().contains("core.other"));
    }

    #[test]
    fn blocking_handler_past_deadline_is_typed_timeout() {
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "renderer.".to_string(),
            Box::new(|_: &str, _: &Value| {
                let (_tx, rx) = std::sync::mpsc::channel::<()>();
                let _ = rx.recv();
                unreachable!()
            }),
        );
        // Registered under the sub-method "" used by "renderer." dispatch.
        let handlers = Arc::new(handlers);
        let err = RpcRegistry::dispatch_with_deadline(
            &tctx(),
            "renderer.",
            &json!({}),
            &handlers,
            Some(Duration::from_millis(50)),
        )
        .unwrap_err();
        assert_eq!(err.code(), "rpc_handler_timeout");
        assert!(
            err.message().contains("50ms"),
            "message was: {}",
            err.message()
        );
    }

    #[test]
    fn bad_topic_in_mixed_unsubscribe_list_leaves_lane_unchanged() {
        let c = tctx();
        RpcRegistry::dispatch(
            &c,
            EVENT_SUBSCRIBE,
            &json!({"topics": ["lip_sync.rms", "emotion.tag"]}),
            &empty(),
        )
        .unwrap();
        let err = RpcRegistry::dispatch(
            &c,
            EVENT_UNSUBSCRIBE,
            &json!({"topics": ["lip_sync.rms", "bogus.topic"]}),
            &empty(),
        )
        .unwrap_err();
        assert_eq!(err.code(), "rpc_bad_topic");
        assert!(err.message().contains("bogus.topic"));
        assert_eq!(
            c.event_lane().subscribed_topics(),
            vec![EventTopic::LipSyncRms, EventTopic::EmotionTag],
            "parse failure must be atomic: valid prefix topic not removed"
        );
    }

    #[test]
    fn duplicate_topics_collapse_and_full_vocabulary_subscribes() {
        let c = tctx();
        let out = RpcRegistry::dispatch(
            &c,
            EVENT_SUBSCRIBE,
            &json!({"topics": ["token.delta", "token.delta", "status.changed"]}),
            &empty(),
        )
        .unwrap();
        assert_eq!(out["topics"], json!(["token.delta", "status.changed"]));

        let all: Vec<Value> = EventTopic::ALL.iter().map(|t| json!(t.as_str())).collect();
        let out =
            RpcRegistry::dispatch(&c, EVENT_SUBSCRIBE, &json!({"topics": all}), &empty()).unwrap();
        let arr = out["topics"].as_array().unwrap();
        assert_eq!(arr.len(), EventTopic::ALL.len());
        for t in EventTopic::ALL {
            assert!(arr.contains(&json!(t.as_str())), "missing {}", t.as_str());
        }
    }

    #[test]
    fn rpc_error_display_and_error_trait_carry_code_prefix() {
        let err = RpcError::handler_timeout(Duration::from_millis(250));
        let rendered = err.to_string();
        assert_eq!(rendered, format!("{}: {}", err.code(), err.message()));
        assert!(rendered.starts_with("rpc_handler_timeout: "));
        let boxed: Box<dyn std::error::Error> = Box::new(err.clone());
        assert!(boxed.to_string().contains("250ms"));
        assert_eq!(err, RpcError::handler_timeout(Duration::from_millis(250)));
    }

    #[test]
    fn for_session_preserves_identity_and_starts_non_decreasing_clock() {
        let parent = RpcContext::new("db.local", 6122);
        let child = parent.for_session();
        assert_eq!(child.hostname(), "db.local");
        assert_eq!(child.port(), 6122);
        assert!(child.session_started_ms() >= parent.session_started_ms());
        assert!(child.event_lane().subscribed_topics().is_empty());

        let cfg = RpcRegistry::dispatch(&child, "gateway.config", &Value::Null, &empty()).unwrap();
        assert_eq!(cfg["hostname"], json!("db.local"));
        assert_eq!(cfg["port"], json!(6122));
        assert!(
            cfg.get("authToken").is_none(),
            "config reply must never leak token"
        );
    }
}
