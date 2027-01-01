// SPDX-License-Identifier: MIT

//! Protocol session: a pure, testable state machine for the connection
//! lifecycle after the WebSocket upgrade completes.
//!
//! ```text
//!   connect ──► AwaitingAuth ──auth ok──► Authenticated ──► …messages…
//!                  │                          │
//!                  └─ any failure ──► close 1008 (policy violation)
//! ```
//!
//! The machine never touches sockets — [`Session::handle_text`] maps an
//! inbound text payload to a [`SessionOutcome`] (reply frames + optional
//! close), which makes the handshake and message handling unit-testable with
//! raw strings.
//!
//! ## Accepted auth shapes (first message only)
//!
//! 1. Simple: `{"type": "auth", "authToken": "<token>"}` → replies
//!    `{"type": "auth", "ok": true}`.
//! 2. Former server-runtime mirror shape (`packages/server-runtime`,
//!    deleted; the shape and behavior are still live here):
//!    `{"type": "module:authenticate", "data": {"token": "<token>"}}` → replies
//!    `{"type": "module:authenticated", "data": {"authenticated": true}}`.
//!
//! Any other first message, a missing token field, or a token mismatch →
//! typed `error` frame followed by a close frame (code 1008). Nothing else is
//! ever sent to an unauthenticated peer.
//!
//! ## Authenticated messages
//!
//! - `{"type": "ping"}` → `{"type": "pong"}`.
//! - `{"type": "transport:connection:heartbeat", "data": {"kind": "ping", …}}`
//!   → mirrors the former server-runtime (deleted package; behavior live here):
//!   `{"type": "transport:connection:heartbeat", "data": {"kind": "pong", "message": "💛", "at": <ms>}}`.
//!   A heartbeat with a non-`ping` kind is acknowledged silently (as in the
//!   former server-runtime, only pings get pongs; that behavior is live here).
//! - `{"type": "rpc", "action": "…", "payload": …, "id": "<optional>"}` →
//!   dispatched through the typed [`crate::dispatch`] registry. Success
//!   replies: `{"type":"rpc","action":"…","ok":true,"data":…}`; failure
//!   replies: `{"type":"rpc","action":"…","ok":false,"error":{"code":"…","message":"…"}}`.
//!   A client-supplied `id` is echoed verbatim. `renderer.*` methods are
//!   dispatched to embedder-registered renderer handlers (`rpc_not_implemented`
//!   when unregistered; `rpc_handler_error` / `rpc_handler_panic` when a
//!   registered handler fails, `rpc_handler_timeout` when the server-side
//!   deadline expires); unknown methods get `rpc_unknown_method`; non-object
//!   payloads get `rpc_bad_payload`.
//! - Anything else → typed `error` frame with code `unsupported_type`;
//!   the connection stays open.
//!
//! ## Server-initiated events (Wave 0)
//!
//! After auth, [`Session::drain_events`] turns events buffered on this
//! connection's lane into `event` frames. These are carried in
//! [`SessionOutcome::events`] and are NOT replies to any client message — the
//! connection thread emits them on its read-loop poll as well as alongside a
//! reply. `replies_only` now means "no server-initiated events in *this*
//! outcome", not "no event frame can ever be sent". Before auth the lane is
//! never drained and anything queued is discarded on successful auth, so an
//! unauthenticated peer still receives nothing except the auth reply/error.
//!
//! ## Error frame shape
//!
//! `{"type": "error", "error": {"code": "<code>", "message": "<message>"}}`
//!
//! Codes: `auth_required`, `bad_message`, `bad_auth_message`, `invalid_token`,
//! `invalid_rpc`, `unsupported_type`. RPC failures inside `rpc` replies use
//! the stable `rpc_*` codes documented in [`crate::dispatch`].

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::dispatch::{
    is_deferred_action, DeferredRpc, RendererHandlers, RpcContext, RpcError, RpcRegistry, RpcValue,
    MAX_DEFERRED_PER_CONNECTION,
};
use crate::event_bus::EventLane;
use crate::wire::{
    AuthenticatedData, GatewayServerFrame, HeartbeatData, HeartbeatKind, RpcErrorObject,
};

/// Close code used when the policy (auth handshake) is violated: 1008.
pub const CLOSE_POLICY_VIOLATION: u16 = 1008;
/// Close code when the server goes away (e.g. dead-peer reap): 1001.
pub const CLOSE_GOING_AWAY: u16 = 1001;
/// Close code for malformed frames: 1002.
pub const CLOSE_PROTOCOL_ERROR: u16 = 1002;
/// Close code for wrong-opcode binary frames: 1003.
pub const CLOSE_UNSUPPORTED_DATA: u16 = 1003;
/// Close code when the 1 MiB message cap is exceeded: 1009.
pub const CLOSE_MESSAGE_TOO_BIG: u16 = 1009;

/// Instruction to send a WebSocket close frame after queued replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseInfo {
    /// RFC 6455 close status code.
    pub code: u16,
    /// Human-readable reason, sent inside the close payload.
    pub reason: String,
}

/// What the transport should do after one read-loop iteration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOutcome {
    /// JSON text payloads answering an inbound client message, in order.
    pub replies: Vec<String>,
    /// Server-initiated `event` frames drained from this connection's lane.
    /// Unlike `replies`, these do not answer a client frame and may be emitted
    /// on a timed poll with no inbound message at all (post-auth only).
    pub events: Vec<String>,
    /// When set, send a close frame after the queued frames and drop the
    /// connection.
    pub close: Option<CloseInfo>,
}

impl SessionOutcome {
    /// Inbound-message replies only. This no longer suppresses the event
    /// lane: callers merge [`Session::drain_events`] into `events`, and
    /// [`SessionOutcome::events_only`] covers poll-driven emission.
    fn replies_only(replies: Vec<String>) -> Self {
        Self {
            replies,
            events: Vec::new(),
            close: None,
        }
    }

    /// Server-initiated frames only — no inbound message to reply to.
    pub fn events_only(events: Vec<String>) -> Self {
        Self {
            replies: Vec::new(),
            events,
            close: None,
        }
    }
}

/// Authentication state of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// No valid auth message received yet; nothing else is accepted.
    AwaitingAuth,
    /// Handshake completed; normal message handling applies.
    Authenticated,
}

/// One WebSocket connection's protocol state.
pub struct Session {
    expected_token: String,
    state: SessionState,
    rpc_ctx: RpcContext,
    renderer_handlers: Arc<RendererHandlers>,
    /// Mandatory deadline for registered handlers; `None` only in the pure
    /// session state machine tests, which drive quick local handlers.
    handler_deadline: Option<Duration>,
    /// Deferred (`acp.run`/`acp.prompt`) RPCs in flight on this connection,
    /// in start order. Replies are framed from here on poll — never routed
    /// through the lossy event lane. Bounded by
    /// [`MAX_DEFERRED_PER_CONNECTION`]; dropped wholesale on disconnect
    /// (workers are detached, their late sends fail harmlessly).
    deferred: Vec<DeferredRpc>,
}

impl Session {
    /// Create a session expecting `expected_token` for the handshake.
    ///
    /// The RPC context defaults to loopback/`DEFAULT_PORT` with the uptime
    /// clock starting now; servers should prefer [`Session::with_context`]
    /// so handlers observe the real bind address and shared server uptime.
    /// No renderer handlers are registered; `renderer.*` replies with
    /// `rpc_not_implemented`.
    pub fn new(expected_token: String) -> Self {
        Self::with_context(
            expected_token,
            RpcContext::new(crate::config::DEFAULT_HOSTNAME, crate::DEFAULT_PORT),
        )
    }

    /// Create a session with an explicit RPC context (server bind address,
    /// uptime origin shared with other connections). No renderer handlers
    /// are registered.
    pub fn with_context(expected_token: String, rpc_ctx: RpcContext) -> Self {
        Self::with_renderer(expected_token, rpc_ctx, Arc::new(RendererHandlers::new()))
    }

    /// Create a session with an explicit RPC context and a shared renderer
    /// handler registry (as built by
    /// [`crate::ChannelServer::bind_with_renderer`]). The map travels
    /// behind an `Arc`; sessions (and connections) all see the same
    /// registrations.
    pub fn with_renderer(
        expected_token: String,
        rpc_ctx: RpcContext,
        renderer_handlers: Arc<RendererHandlers>,
    ) -> Self {
        Self {
            expected_token,
            state: SessionState::AwaitingAuth,
            rpc_ctx,
            renderer_handlers,
            handler_deadline: None,
            deferred: Vec::new(),
        }
    }

    /// Configure the mandatory handler deadline for this connection.
    pub(crate) fn with_handler_deadline(mut self, deadline: Duration) -> Self {
        self.handler_deadline = Some(deadline);
        self
    }

    /// Current authentication state.
    pub fn state(&self) -> SessionState {
        self.state
    }

    /// True once the handshake has completed.
    pub fn is_authenticated(&self) -> bool {
        self.state == SessionState::Authenticated
    }

    /// This connection's event lane, registered with the shared
    /// [`EventBus`](crate::EventBus) by the server at accept time.
    pub fn event_lane(&self) -> &EventLane {
        self.rpc_ctx.event_lane()
    }

    /// Turn buffered events into wire frames for the transport to send.
    ///
    /// Returns nothing and clears the lane while unauthenticated — an
    /// unauthenticated peer never receives a server-initiated frame. After
    /// auth the lane is drained in publication order and encoded as
    /// `{"type":"event", …}` frames.
    pub fn drain_events(&self) -> Vec<String> {
        let lane = self.event_lane();
        if !self.is_authenticated() {
            lane.clear();
            return Vec::new();
        }
        lane.drain()
            .into_iter()
            .map(|event| encode_frame(&GatewayServerFrame::event(event)))
            .collect()
    }

    /// Frame replies for every deferred RPC that finished (or hit its
    /// deadline) since the last poll, in start order. Non-blocking: polls
    /// each worker channel with `try_recv` and expires overdue entries
    /// with the typed `rpc_handler_timeout`. Empty before auth (deferred
    /// RPCs can only start post-auth).
    pub fn poll_replies(&mut self) -> Vec<String> {
        if !self.is_authenticated() || self.deferred.is_empty() {
            return Vec::new();
        }
        // `retain_mut` (stable since 1.61) keeps idle polls allocation-free:
        // untouched entries stay put, and the output Vec is only allocated
        // when a reply actually completes (via `get_or_insert_with`).
        let mut finished: Option<Vec<String>> = None;
        self.deferred.retain_mut(|deferred| match deferred.poll() {
            Some(outcome) => {
                let reply = encode_rpc_reply(&deferred.action, deferred.id.take(), outcome);
                finished.get_or_insert_with(Vec::new).push(reply);
                false
            }
            None => true,
        });
        finished.unwrap_or_default()
    }

    /// One poll tick for the connection loop: finished deferred replies
    /// plus drained lane events, without any inbound frame. This is what
    /// lets `acp.answer_permission`, `acp.event` frames and heartbeats
    /// pass on the same socket while an `acp.run` turn is still pending.
    pub fn poll_outcome(&mut self) -> SessionOutcome {
        let mut outcome = SessionOutcome::events_only(self.drain_events());
        outcome.replies = self.poll_replies();
        outcome
    }

    /// Handle one inbound text message.
    pub fn handle_text(&mut self, raw: &str) -> SessionOutcome {
        let value: Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(e) => {
                return self.bad_message(&format!("invalid JSON: {e}"));
            }
        };
        if !value.is_object() {
            return self.bad_message("expected a JSON object");
        }

        match self.state {
            SessionState::AwaitingAuth => self.handle_auth(&value),
            SessionState::Authenticated => self.handle_authenticated(&value),
        }
    }

    /// JSON-level failure: closes the connection before auth, typed error otherwise.
    fn bad_message(&self, message: &str) -> SessionOutcome {
        let frame = error_frame("bad_message", message);
        match self.state {
            SessionState::AwaitingAuth => self.fail(&frame),
            SessionState::Authenticated => SessionOutcome::replies_only(vec![frame]),
        }
    }

    /// Pre-auth path: only the auth handshake is accepted.
    fn handle_auth(&mut self, value: &Value) -> SessionOutcome {
        let msg_type = value.get("type").and_then(Value::as_str);

        enum AuthShape {
            Simple,
            ServerRuntime,
        }

        let (token, shape) = match msg_type {
            Some("auth") => (
                value.get("authToken").and_then(Value::as_str),
                AuthShape::Simple,
            ),
            Some("module:authenticate") => (
                value
                    .get("data")
                    .and_then(|d| d.get("token"))
                    .and_then(Value::as_str),
                AuthShape::ServerRuntime,
            ),
            Some(other) => {
                return self.fail(&error_frame(
                    "auth_required",
                    &format!("first message must authenticate, got type '{other}'"),
                ));
            }
            None => {
                return self.fail(&error_frame(
                    "bad_auth_message",
                    "missing 'type' field; expected an auth message",
                ));
            }
        };

        let Some(token) = token else {
            return self.fail(&error_frame(
                "bad_auth_message",
                "missing or non-string token field",
            ));
        };

        if !tokens_equal(token, &self.expected_token) {
            return self.fail(&error_frame("invalid_token", "invalid token"));
        }

        self.state = SessionState::Authenticated;
        // Discard anything that was queued before the handshake so a client
        // never receives events that predate its authentication. Fresh events
        // can only be queued after an `event.subscribe` RPC, which is post-auth.
        self.event_lane().clear();
        let reply = match shape {
            AuthShape::Simple => GatewayServerFrame::Auth { ok: true },
            AuthShape::ServerRuntime => GatewayServerFrame::Authenticated {
                data: AuthenticatedData {
                    authenticated: true,
                },
            },
        };
        SessionOutcome::replies_only(vec![encode_frame(&reply)])
    }

    /// Post-auth path: ping/pong, typed RPC dispatch, typed errors.
    fn handle_authenticated(&mut self, value: &Value) -> SessionOutcome {
        match value.get("type").and_then(Value::as_str) {
            Some("ping") => {
                SessionOutcome::replies_only(vec![encode_frame(&GatewayServerFrame::Pong)])
            }

            Some("transport:connection:heartbeat") => {
                let kind = value
                    .get("data")
                    .and_then(|d| d.get("kind"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if kind == "ping" {
                    let pong = GatewayServerFrame::Heartbeat {
                        data: HeartbeatData {
                            kind: HeartbeatKind::Pong,
                            message: Some("💛".to_string()),
                            at: Some(now_ms()),
                        },
                    };
                    SessionOutcome::replies_only(vec![encode_frame(&pong)])
                } else {
                    // Mirror the former server-runtime (deleted): only ping heartbeats get pongs.
                    SessionOutcome::replies_only(Vec::new())
                }
            }

            Some("rpc") => {
                let action = value.get("action").and_then(Value::as_str);
                match action {
                    Some(action) if !action.trim().is_empty() => {
                        // Deferred path: `acp.run`/`acp.prompt` with a
                        // registered handler and a configured deadline run
                        // on a detached worker; this reader returns at once
                        // and the reply is framed later by `poll_replies`.
                        // Synchronous validation failures (bad payload,
                        // worker spawn failure) still reply immediately.
                        // The payload is moved (no extra clone on this
                        // path); the blocking path below clones it once
                        // for its worker, as before.
                        if let Some(deadline) = self.handler_deadline {
                            if is_deferred_action(action)
                                && self.renderer_handlers.contains_key(action)
                            {
                                let id = value.get("id").cloned();
                                if self.deferred.len() >= MAX_DEFERRED_PER_CONNECTION {
                                    let err = RpcError::renderer_handler_error(
                                        "too many deferred acp prompts outstanding on this connection",
                                    );
                                    return SessionOutcome::replies_only(vec![encode_rpc_reply(
                                        action,
                                        id,
                                        Err(err),
                                    )]);
                                }
                                let payload = value.get("payload").cloned().unwrap_or(Value::Null);
                                return match DeferredRpc::start(
                                    &self.renderer_handlers,
                                    action,
                                    payload,
                                    deadline,
                                ) {
                                    Ok(mut deferred) => {
                                        deferred.id = id;
                                        self.deferred.push(deferred);
                                        SessionOutcome::replies_only(Vec::new())
                                    }
                                    Err(err) => {
                                        SessionOutcome::replies_only(vec![encode_rpc_reply(
                                            action,
                                            id,
                                            Err(err),
                                        )])
                                    }
                                };
                            }
                        }
                        let payload = value.get("payload").cloned().unwrap_or(Value::Null);
                        let id = value.get("id").cloned();
                        let result = RpcRegistry::dispatch_with_deadline(
                            &self.rpc_ctx,
                            action,
                            &payload,
                            &self.renderer_handlers,
                            self.handler_deadline,
                        );
                        SessionOutcome::replies_only(vec![encode_rpc_reply(action, id, result)])
                    }
                    _ => SessionOutcome::replies_only(vec![error_frame(
                        "invalid_rpc",
                        "rpc message requires a non-empty string 'action'",
                    )]),
                }
            }

            Some(other) => SessionOutcome::replies_only(vec![error_frame(
                "unsupported_type",
                &format!("unsupported message type: '{other}'"),
            )]),

            None => SessionOutcome::replies_only(vec![error_frame(
                "bad_message",
                "missing 'type' field",
            )]),
        }
    }

    /// Pre-auth failure: error frame + close 1008.
    fn fail(&self, reply: &str) -> SessionOutcome {
        SessionOutcome {
            replies: vec![reply.to_string()],
            events: Vec::new(),
            close: Some(CloseInfo {
                code: CLOSE_POLICY_VIOLATION,
                reason: "authentication failed".to_string(),
            }),
        }
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The expected token is deliberately never printed.
        f.debug_struct("Session")
            .field("state", &self.state)
            .field("rpc_ctx", &self.rpc_ctx)
            .field("renderer_handlers_len", &self.renderer_handlers.len())
            .finish_non_exhaustive()
    }
}

/// Frame one RPC reply (success `data` or typed `error`), echoing `id`
/// verbatim. Shared by the blocking dispatch path and deferred replies so
/// both produce byte-identical envelopes.
fn encode_rpc_reply(action: &str, id: Option<Value>, result: Result<RpcValue, RpcError>) -> String {
    let frame = match result {
        Ok(data) => GatewayServerFrame::Rpc {
            action: action.to_string(),
            ok: true,
            data: Some(data),
            error: None,
            id,
        },
        Err(err) => GatewayServerFrame::Rpc {
            action: action.to_string(),
            ok: false,
            data: None,
            error: Some(RpcErrorObject {
                code: err.code().to_string(),
                message: err.message().to_string(),
            }),
            id,
        },
    };
    encode_frame(&frame)
}

/// Serialize a server frame. Serialization cannot fail for this schema
/// (all map keys are static strings), so a failure here is a bug.
fn encode_frame(frame: &GatewayServerFrame) -> String {
    serde_json::to_string(frame).expect("wire frame serializes")
}

/// Typed error frame as a JSON string.
fn error_frame(code: &str, message: &str) -> String {
    encode_frame(&GatewayServerFrame::Error {
        error: RpcErrorObject {
            code: code.to_string(),
            message: message.to_string(),
        },
    })
}

/// Constant-time-ish token comparison.
///
/// Lengths are compared first (this leaks token length, which is acceptable —
/// tokens are UUIDs of known shape). Contents are compared without early
/// exit so matching prefixes don't short-circuit the scan.
fn tokens_equal(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TOKEN: &str = "test-token-123";

    fn session() -> Session {
        Session::new(TOKEN.to_string())
    }

    fn outcome_replies(outcome: &SessionOutcome) -> Vec<serde_json::Value> {
        outcome
            .replies
            .iter()
            .map(|r| serde_json::from_str(r).unwrap())
            .collect()
    }

    #[test]
    fn simple_auth_accepts_and_replies() {
        let mut s = session();
        let out = s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        assert!(s.is_authenticated());
        assert!(out.close.is_none());
        let replies = outcome_replies(&out);
        assert_eq!(replies, vec![json!({"type":"auth","ok":true})]);
    }

    #[test]
    fn second_auth_after_authentication_is_unsupported_and_stays_open() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out = s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        assert!(s.is_authenticated());
        assert!(out.close.is_none());
        let replies = outcome_replies(&out);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["error"]["code"], "unsupported_type");
    }

    #[test]
    fn server_runtime_auth_shape_accepts() {
        let mut s = session();
        let out = s.handle_text(
            r#"{"type":"module:authenticate","data":{"token":"test-token-123","caller":"test","purpose":"test"}}"#,
        );
        assert!(s.is_authenticated());
        assert!(out.close.is_none());
        let replies = outcome_replies(&out);
        assert_eq!(
            replies,
            vec![json!({"type":"module:authenticated","data":{"authenticated":true}})]
        );
    }

    #[test]
    fn wrong_token_closes_connection() {
        let mut s = session();
        let out = s.handle_text(r#"{"type":"auth","authToken":"nope"}"#);
        assert!(!s.is_authenticated());
        assert_eq!(
            out.close,
            Some(CloseInfo {
                code: CLOSE_POLICY_VIOLATION,
                reason: "authentication failed".to_string(),
            })
        );
        let replies = outcome_replies(&out);
        assert_eq!(replies[0]["error"]["code"], "invalid_token");
    }

    #[test]
    fn non_auth_first_message_closes_connection() {
        let mut s = session();
        let out = s.handle_text(r#"{"type":"ping"}"#);
        assert_eq!(
            out.close.as_ref().map(|c| c.code),
            Some(CLOSE_POLICY_VIOLATION)
        );
        let replies = outcome_replies(&out);
        assert_eq!(replies[0]["error"]["code"], "auth_required");
    }

    #[test]
    fn invalid_json_first_message_closes_connection() {
        let mut s = session();
        let out = s.handle_text("not json at all");
        assert_eq!(
            out.close.as_ref().map(|c| c.code),
            Some(CLOSE_POLICY_VIOLATION)
        );
        assert_eq!(outcome_replies(&out)[0]["error"]["code"], "bad_message");
    }

    #[test]
    fn missing_token_field_closes_connection() {
        let mut s = session();
        let out = s.handle_text(r#"{"type":"auth"}"#);
        assert_eq!(
            out.close.as_ref().map(|c| c.code),
            Some(CLOSE_POLICY_VIOLATION)
        );
        assert_eq!(
            outcome_replies(&out)[0]["error"]["code"],
            "bad_auth_message"
        );
    }

    #[test]
    fn unauthenticated_socket_receives_nothing_else() {
        // Every pre-auth failure path must produce exactly one reply (the
        // error frame) and a close — no state, no leaks.
        let mut s = session();
        for raw in [
            r#"{"type":"rpc","action":"x"}"#,
            r#"{"type":"module:announce"}"#,
            r#"{"type":"transport:connection:heartbeat","data":{"kind":"ping"}}"#,
        ] {
            let out = s.handle_text(raw);
            assert_eq!(out.replies.len(), 1);
            assert!(out.close.is_some());
            assert!(!s.is_authenticated());
        }
    }

    #[test]
    fn ping_pong_after_auth() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out = s.handle_text(r#"{"type":"ping"}"#);
        assert_eq!(out.replies, vec![r#"{"type":"pong"}"#]);
        assert!(out.close.is_none());
    }

    #[test]
    fn heartbeat_ping_echoes_pong() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out = s.handle_text(
            r#"{"type":"transport:connection:heartbeat","data":{"kind":"ping","message":"🩵"}}"#,
        );
        let replies = outcome_replies(&out);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["type"], "transport:connection:heartbeat");
        assert_eq!(replies[0]["data"]["kind"], "pong");
        assert_eq!(replies[0]["data"]["message"], "💛");
        assert!(replies[0]["data"]["at"].as_u64().unwrap() > 0);
    }

    #[test]
    fn heartbeat_non_ping_is_silent() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out = s.handle_text(
            r#"{"type":"transport:connection:heartbeat","data":{"kind":"pong","message":"💛"}}"#,
        );
        assert!(out.replies.is_empty());
        assert!(out.close.is_none());
    }

    #[test]
    fn rpc_runtime_ping_is_dispatched_and_echoes_id() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out =
            s.handle_text(r#"{"type":"rpc","action":"runtime.ping","payload":{},"id":"req-42"}"#);
        let replies = outcome_replies(&out);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["type"], "rpc");
        assert_eq!(replies[0]["action"], "runtime.ping");
        assert_eq!(replies[0]["ok"], true);
        assert_eq!(replies[0]["data"]["pong"], true);
        assert_eq!(replies[0]["id"], "req-42");
        assert!(out.close.is_none());
    }

    #[test]
    fn rpc_unknown_method_is_typed_error_with_id_echo() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out = s.handle_text(r#"{"type":"rpc","action":"stage.move","payload":{"x":1},"id":7}"#);
        let replies = outcome_replies(&out);
        assert_eq!(replies[0]["ok"], false);
        assert_eq!(replies[0]["error"]["code"], "rpc_unknown_method");
        assert_eq!(replies[0]["id"], 7);
        assert!(out.close.is_none());
    }

    #[test]
    fn rpc_renderer_namespace_is_not_implemented() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out = s.handle_text(r#"{"type":"rpc","action":"renderer.getModels","payload":{}}"#);
        let replies = outcome_replies(&out);
        assert_eq!(replies[0]["ok"], false);
        assert_eq!(replies[0]["error"]["code"], "rpc_not_implemented");
        assert!(replies[0].get("id").is_none());
    }

    #[test]
    fn rpc_renderer_registered_handler_round_trips() {
        use crate::dispatch::RendererHandlers;
        use std::sync::Arc;
        let mut handlers = RendererHandlers::new();
        handlers.insert(
            "info".to_string(),
            Box::new(|_method: &str, _payload: &serde_json::Value| {
                Ok(serde_json::json!({ "app": "test", "n": 42 }))
            }),
        );
        let mut s = Session::with_renderer(
            TOKEN.to_string(),
            RpcContext::new("127.0.0.1", 6121),
            Arc::new(handlers),
        );
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out =
            s.handle_text(r#"{"type":"rpc","action":"renderer.info","payload":{},"id":"ri-1"}"#);
        let replies = outcome_replies(&out);
        assert_eq!(replies[0]["ok"], true);
        assert_eq!(
            replies[0]["data"],
            serde_json::json!({ "app": "test", "n": 42 })
        );
        assert_eq!(replies[0]["id"], "ri-1");
    }

    #[test]
    fn rpc_non_object_payload_is_bad_payload() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out = s.handle_text(r#"{"type":"rpc","action":"runtime.ping","payload":[1,2]}"#);
        let replies = outcome_replies(&out);
        assert_eq!(replies[0]["ok"], false);
        assert_eq!(replies[0]["error"]["code"], "rpc_bad_payload");
    }

    #[test]
    fn rpc_runtime_status_reports_build_info() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out = s.handle_text(r#"{"type":"rpc","action":"runtime.status"}"#);
        let replies = outcome_replies(&out);
        assert_eq!(replies[0]["ok"], true);
        assert_eq!(replies[0]["data"]["app"], "anima-daemon");
        assert_eq!(replies[0]["data"]["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(replies[0]["data"]["protocol"], "airi-channel/1");
    }

    #[test]
    fn rpc_without_action_is_typed_error() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out = s.handle_text(r#"{"type":"rpc","payload":null}"#);
        assert_eq!(outcome_replies(&out)[0]["error"]["code"], "invalid_rpc");
        assert!(out.close.is_none());
    }

    #[test]
    fn unknown_type_is_typed_error_and_stays_open() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out = s.handle_text(r#"{"type":"spark:command","data":{}}"#);
        let replies = outcome_replies(&out);
        assert_eq!(replies[0]["error"]["code"], "unsupported_type");
        assert!(out.close.is_none());
        // Session stays usable afterwards.
        let out = s.handle_text(r#"{"type":"ping"}"#);
        assert_eq!(out.replies, vec![r#"{"type":"pong"}"#]);
    }

    #[test]
    fn malformed_json_after_auth_is_typed_error_and_stays_open() {
        let mut s = session();
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out = s.handle_text("{ broken");
        assert_eq!(outcome_replies(&out)[0]["error"]["code"], "bad_message");
        assert!(out.close.is_none());
    }

    #[test]
    fn tokens_equal_constant_time_shape() {
        assert!(tokens_equal("abc", "abc"));
        assert!(!tokens_equal("abc", "abd"));
        assert!(!tokens_equal("abc", "abcd"));
        assert!(!tokens_equal("", "a"));
    }

    fn publish_rms(bus: &crate::EventBus, actor: &str) {
        use crate::wire::{EventPayload, EventTopic, GatewayEvent, LipSyncRmsData};
        bus.publish(GatewayEvent::new(
            EventTopic::LipSyncRms,
            EventPayload::LipSyncRms(LipSyncRmsData {
                actor_id: actor.to_string(),
                level: 0.5,
                seq: 0,
                ts_ms: 0,
            }),
        ));
    }

    #[test]
    fn no_events_before_auth() {
        let mut s = session();
        let bus = crate::EventBus::with_defaults();
        bus.register_lane(s.event_lane());
        s.event_lane().subscribe(&[crate::EventTopic::LipSyncRms]);
        publish_rms(&bus, "actor-1");

        // An unauthenticated peer gets nothing and the queued event is
        // discarded, even though the lane was explicitly subscribed.
        assert!(s.drain_events().is_empty());
        assert!(!s.is_authenticated());
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        assert!(s.drain_events().is_empty());

        // After auth, new events flow as event frames with no inbound frame.
        publish_rms(&bus, "actor-2");
        let events = s.drain_events();
        assert_eq!(events.len(), 1);
        let frame: serde_json::Value = serde_json::from_str(&events[0]).unwrap();
        assert_eq!(frame["type"], "event");
        assert_eq!(frame["topic"], "lip_sync.rms");
    }

    #[test]
    fn unsubscribed_session_receives_no_events() {
        let mut s = session();
        let bus = crate::EventBus::with_defaults();
        bus.register_lane(s.event_lane());
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        publish_rms(&bus, "actor-1");
        assert!(s.drain_events().is_empty());
    }

    fn deferred_session(
        handlers: crate::dispatch::RendererHandlers,
        deadline: Duration,
    ) -> Session {
        Session::with_renderer(
            TOKEN.to_string(),
            RpcContext::new("127.0.0.1", 6121),
            Arc::new(handlers),
        )
        .with_handler_deadline(deadline)
    }

    /// Poll `poll_replies` (bounded) until at least `want` replies framed.
    fn poll_until_replies(s: &mut Session, want: usize) -> Vec<serde_json::Value> {
        let mut out: Vec<serde_json::Value> = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while out.len() < want {
            for frame in s.poll_replies() {
                out.push(serde_json::from_str(&frame).unwrap());
            }
            if out.len() >= want {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "deferred replies never arrived ({} of {want})",
                out.len()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        out
    }

    #[test]
    fn deferred_acp_run_does_not_block_ping_or_answer_permission() {
        use std::sync::atomic::{AtomicBool, Ordering};
        // The acp.run worker blocks until the answer_permission handler on
        // the same session releases it (bounded spin so a failed assert
        // cannot leak a spinning thread).
        let released = Arc::new(AtomicBool::new(false));
        let released_in_run = Arc::clone(&released);
        let released_in_answer = Arc::clone(&released);
        let mut handlers = crate::dispatch::RendererHandlers::new();
        handlers.insert(
            "acp.run".to_string(),
            Box::new(move |_method: &str, _payload: &serde_json::Value| {
                let start = std::time::Instant::now();
                while !released_in_run.load(Ordering::SeqCst)
                    && start.elapsed() < Duration::from_secs(10)
                {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(json!({ "done": true }))
            }),
        );
        handlers.insert(
            "acp.answer_permission".to_string(),
            Box::new(move |_method: &str, _payload: &serde_json::Value| {
                released_in_answer.store(true, Ordering::SeqCst);
                Ok(json!({ "ok": true }))
            }),
        );
        let mut s = deferred_session(handlers, Duration::from_secs(5));
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);

        // acp.run starts deferred: no reply yet, one outstanding.
        let out =
            s.handle_text(r#"{"type":"rpc","action":"acp.run","payload":{"prompt":"hi"},"id":1}"#);
        assert!(out.replies.is_empty(), "deferred start must not reply yet");
        assert_eq!(s.deferred.len(), 1);

        // Heartbeat/ping passes while the turn is still pending.
        let out = s.handle_text(r#"{"type":"ping"}"#);
        assert_eq!(out.replies, vec![r#"{"type":"pong"}"#]);
        assert_eq!(s.deferred.len(), 1);

        // A second RPC (the permission answer) is dispatched and replied
        // synchronously on the same session while acp.run is pending.
        let out = s.handle_text(
            r#"{"type":"rpc","action":"acp.answer_permission","payload":{"requestId":"r-1","decision":"allow_once"},"id":2}"#,
        );
        let replies = outcome_replies(&out);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["action"], "acp.answer_permission");
        assert_eq!(replies[0]["ok"], true);
        assert_eq!(replies[0]["id"], 2);

        // The deferred reply is framed by polling, id intact.
        let replies = poll_until_replies(&mut s, 1);
        assert_eq!(replies[0]["type"], "rpc");
        assert_eq!(replies[0]["action"], "acp.run");
        assert_eq!(replies[0]["ok"], true);
        assert_eq!(replies[0]["data"], json!({ "done": true }));
        assert_eq!(replies[0]["id"], 1);
        assert_eq!(s.deferred.len(), 0);
    }

    #[test]
    fn deferred_backpressure_then_deadline_timeout_replies() {
        let mut handlers = crate::dispatch::RendererHandlers::new();
        handlers.insert(
            "acp.run".to_string(),
            Box::new(|_method: &str, _payload: &serde_json::Value| {
                // Outlives the 50 ms session deadline; bounded so the
                // detached worker always exits on its own.
                std::thread::sleep(Duration::from_secs(3));
                Ok(json!({ "late": true }))
            }),
        );
        let mut s = deferred_session(handlers, Duration::from_millis(50));
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);

        for id in 1..=MAX_DEFERRED_PER_CONNECTION {
            let out = s.handle_text(&format!(
                r#"{{"type":"rpc","action":"acp.run","payload":{{}},"id":{id}}}"#
            ));
            assert!(out.replies.is_empty(), "id {id} must defer");
        }
        assert_eq!(s.deferred.len(), MAX_DEFERRED_PER_CONNECTION);

        // One past the bound: immediate typed error, no worker spawned.
        let out = s.handle_text(r#"{"type":"rpc","action":"acp.run","payload":{},"id":99}"#);
        let replies = outcome_replies(&out);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["ok"], false);
        assert_eq!(replies[0]["error"]["code"], "rpc_handler_error");
        assert!(replies[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("too many deferred"));
        assert_eq!(replies[0]["id"], 99);
        assert_eq!(s.deferred.len(), MAX_DEFERRED_PER_CONNECTION);

        // The outstanding four expire via polling with the typed timeout,
        // in start order, ids intact. Replies never touch the event lane.
        let replies = poll_until_replies(&mut s, MAX_DEFERRED_PER_CONNECTION);
        assert_eq!(s.deferred.len(), 0);
        for (index, reply) in replies.iter().enumerate() {
            assert_eq!(reply["action"], "acp.run");
            assert_eq!(reply["ok"], false);
            assert_eq!(reply["error"]["code"], "rpc_handler_timeout");
            assert_eq!(reply["id"].as_u64().unwrap(), (index + 1) as u64);
        }
    }

    #[test]
    fn deferred_path_requires_a_handler_deadline() {
        // Pure state-machine sessions (no deadline) keep the historical
        // blocking dispatch: quick handlers reply inline, nothing defers.
        let mut handlers = crate::dispatch::RendererHandlers::new();
        handlers.insert(
            "acp.run".to_string(),
            Box::new(|_method: &str, _payload: &serde_json::Value| Ok(json!({ "inline": true }))),
        );
        let mut s = Session::with_renderer(
            TOKEN.to_string(),
            RpcContext::new("127.0.0.1", 6121),
            Arc::new(handlers),
        );
        s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
        let out =
            s.handle_text(r#"{"type":"rpc","action":"acp.run","payload":{},"id":"inline-1"}"#);
        let replies = outcome_replies(&out);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["ok"], true);
        assert_eq!(replies[0]["data"], json!({ "inline": true }));
        assert_eq!(replies[0]["id"], "inline-1");
        assert_eq!(s.deferred.len(), 0);
    }

    #[test]
    fn events_only_outcome_has_no_replies() {
        use crate::EventTopic;
        let outcome = SessionOutcome::events_only(vec![r#"{"type":"event"}"#.to_string()]);
        assert!(outcome.replies.is_empty());
        assert_eq!(outcome.events.len(), 1);
        assert!(outcome.close.is_none());
        assert_eq!(EventTopic::ALL.len(), 9);
    }
}

#[cfg(test)]
mod tdd_w095_tests {
    use super::*;
    use serde_json::json;

    const TOK: &str = "w095-secret-token";

    fn auth_session() -> Session {
        let mut s = Session::new(TOK.to_string());
        let out = s.handle_text(&format!(r#"{{"type":"auth","authToken":"{TOK}"}}"#));
        assert!(out.close.is_none());
        assert!(s.is_authenticated());
        s
    }
    fn parse(out: &SessionOutcome) -> Vec<Value> {
        out.replies
            .iter()
            .map(|r| serde_json::from_str(r).unwrap())
            .collect()
    }

    #[test]
    fn tokens_equal_covers_equal_unequal_and_length_mismatch() {
        assert!(tokens_equal("abc", "abc"));
        assert!(tokens_equal("", ""));
        assert!(!tokens_equal("abc", "abd"));
        assert!(!tokens_equal("abc", "ab"));
        assert!(!tokens_equal("ab", "abc"));
    }

    #[test]
    fn bad_json_pre_auth_closes_1008_but_post_auth_stays_open() {
        let mut s = Session::new(TOK.to_string());
        let out = s.handle_text("{not json");
        assert_eq!(out.close.as_ref().unwrap().code, CLOSE_POLICY_VIOLATION);
        assert_eq!(parse(&out)[0]["error"]["code"], "bad_message");
        assert!(!s.is_authenticated());

        let mut s2 = auth_session();
        let out2 = s2.handle_text("{not json");
        assert!(out2.close.is_none());
        assert!(s2.is_authenticated());
        assert_eq!(parse(&out2)[0]["error"]["code"], "bad_message");
    }

    #[test]
    fn non_object_and_missing_type_pre_auth_fail_with_close() {
        for raw in ["[1,2,3]", "\"hello\"", "42", "{}"] {
            let mut s = Session::new(TOK.to_string());
            let out = s.handle_text(raw);
            let close = out.close.as_ref().expect("pre-auth failure must close");
            assert_eq!(close.code, 1008);
            assert_eq!(close.reason, "authentication failed");
            assert!(!s.is_authenticated());
            let v = parse(&out);
            let code = v[0]["error"]["code"].as_str().unwrap();
            assert!(
                code == "bad_message" || code == "bad_auth_message",
                "raw={raw} code={code}"
            );
        }
    }

    #[test]
    fn post_auth_missing_type_and_nonobject_are_typed_errors_staying_open() {
        let mut s = auth_session();
        for raw in ["{}", "[1]"] {
            let out = s.handle_text(raw);
            assert!(out.close.is_none(), "raw={raw}");
            let v = parse(&out);
            assert_eq!(v[0]["error"]["code"], "bad_message", "raw={raw}");
        }
        // handle_authenticated missing-type branch specifically
        let out = s.handle_text(r#"{"noType":true}"#);
        assert!(out.close.is_none());
        assert_eq!(parse(&out)[0]["error"]["code"], "bad_message");
        assert!(parse(&out)[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("missing 'type'"));
    }

    #[test]
    fn heartbeat_non_ping_is_silent_and_ping_shape_pongs() {
        let mut s = auth_session();
        let out =
            s.handle_text(r#"{"type":"transport:connection:heartbeat","data":{"kind":"pong"}}"#);
        assert!(out.replies.is_empty() && out.close.is_none());
        let out = s.handle_text(r#"{"type":"transport:connection:heartbeat","data":{}}"#);
        assert!(out.replies.is_empty());
        let out =
            s.handle_text(r#"{"type":"transport:connection:heartbeat","data":{"kind":"ping"}}"#);
        let v = parse(&out);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0]["type"], "transport:connection:heartbeat");
        assert_eq!(v[0]["data"]["kind"], "pong");
        assert_eq!(v[0]["data"]["message"], "💛");
        assert!(v[0]["data"]["at"].as_u64().is_some());
    }

    #[test]
    fn rpc_missing_or_blank_action_is_invalid_rpc_and_stays_open() {
        let mut s = auth_session();
        for raw in [
            r#"{"type":"rpc"}"#,
            r#"{"type":"rpc","action":"  "}"#,
            r#"{"type":"rpc","action":7}"#,
        ] {
            let out = s.handle_text(raw);
            assert!(out.close.is_none());
            assert_eq!(parse(&out)[0]["error"]["code"], "invalid_rpc", "raw={raw}");
        }
    }

    #[test]
    fn wrong_token_same_and_different_length_both_invalid_token_close() {
        for bad in ["w095-secret-tokeX", "short", "w095-secret-token-extra"] {
            let mut s = Session::new(TOK.to_string());
            let out = s.handle_text(&format!(r#"{{"type":"auth","authToken":"{bad}"}}"#));
            assert_eq!(out.close.unwrap().code, 1008);
            assert!(!s.is_authenticated());
        }
        // wrong token via server-runtime shape also rejected
        let mut s = Session::new(TOK.to_string());
        let out = s.handle_text(r#"{"type":"module:authenticate","data":{"token":"nope"}}"#);
        assert!(out.close.is_some());
        assert!(!s.is_authenticated());
    }

    #[test]
    fn initial_state_poll_and_debug_never_leak_token() {
        let mut s = Session::new(TOK.to_string());
        assert_eq!(s.state(), SessionState::AwaitingAuth);
        assert!(!s.is_authenticated());
        assert!(s.poll_replies().is_empty());
        let polled = s.poll_outcome();
        assert!(polled.replies.is_empty() && polled.events.is_empty() && polled.close.is_none());
        let dbg = format!("{s:?}");
        assert!(!dbg.contains(TOK), "Debug must not leak token: {dbg}");
        assert!(dbg.contains("AwaitingAuth"));
        // with_context also starts awaiting auth
        let s2 = Session::with_context(TOK.to_string(), RpcContext::new("127.0.0.1", 6121));
        assert_eq!(s2.state(), SessionState::AwaitingAuth);
    }

    #[test]
    fn close_code_constants_have_wire_values() {
        assert_eq!(CLOSE_POLICY_VIOLATION, 1008);
        assert_eq!(CLOSE_GOING_AWAY, 1001);
        assert_eq!(CLOSE_PROTOCOL_ERROR, 1002);
        assert_eq!(CLOSE_UNSUPPORTED_DATA, 1003);
        assert_eq!(CLOSE_MESSAGE_TOO_BIG, 1009);
        let _ = json!(null); // keep json import used in all cfgs
    }
}
