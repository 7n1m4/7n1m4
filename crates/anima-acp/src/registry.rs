// SPDX-License-Identifier: MIT

//! Daemon-held ACP client registry: agents are spawned **once** and reused
//! across prompts/cancels instead of being respawned (initialize +
//! `session/new`) on every verb call.
//!
//! The registry is keyed by session handle — the agent-assigned
//! `sessionId` returned by [`AcpAgentClient::new_session`]. One spawned
//! client may own several sessions; [`AcpClientRegistry::prompt`] /
//! [`AcpClientRegistry::cancel`] route to the owning live client, so the
//! caller never re-supplies `command`/`args` after creation.
//!
//! ## Event push
//!
//! Permission requests are forwarded from each client's
//! [`AcpAgentClient::permission_requests`] channel into one registry-wide
//! receiver ([`AcpClientRegistry::take_permission_events`], created in
//! [`AcpClientRegistry::new`]) that the embedder (daemon) drains on a
//! worker thread and pushes to its clients as events. The client mints a
//! unique opaque id per pending request (its raw JSON-RPC id stays
//! internal); the registry forwards it prefixed with the agent's
//! never-reused index (`acp-agent<seq>:<client-id>`), so process-local
//! ids colliding across agents — or repeating on one agent's later
//! turns — can never cross-route, and stale ids stay unknown at the
//! client. Answers go through [`AcpClientRegistry::answer_permission`]
//! with the full forwarded id verbatim.
//! Streamed prompt turns use [`AcpClientRegistry::prompt_stream`], whose
//! receiver the embedder drains the same way.
//!
//! ## Lifecycle
//!
//! `load`/`resume`/`delete`/`close` session verbs and
//! `set_mode`/`set_config_option` delegate to the owning client by
//! session handle; `close`/`delete` also drop the handle mapping once
//! the client reports an outcome.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::client::{AcpAgentClient, SessionEvent};
use crate::error::AcpError;
use crate::types::{
    CloseSessionResult, DeleteSessionResult, PermissionPolicy, PermissionRequest, PromptDecision,
    PromptResult, SessionConfigValue, SessionSetupResult, SetSessionConfigOptionResult,
};

/// What to spawn: the agent command line plus ACP knobs.
#[derive(Debug, Clone)]
pub struct AcpAgentSpec {
    /// Agent executable (e.g. `"codex-acp"`).
    pub command: String,
    /// Agent argv.
    pub args: Vec<String>,
    /// Extra environment layered on the inherited environment.
    pub env: Option<Vec<(String, String)>>,
    /// Permission policy for `session/request_permission`.
    pub permission_policy: PermissionPolicy,
    /// Per-request timeout for short RPCs.
    pub request_timeout: Duration,
    /// Per-turn timeout for `session/prompt`.
    pub prompt_timeout: Duration,
}

impl AcpAgentSpec {
    /// Spec with the crate-default timeouts and `Prompt` permission policy.
    pub fn new(command: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            command: command.into(),
            args,
            env: None,
            permission_policy: PermissionPolicy::Prompt,
            request_timeout: crate::DEFAULT_REQUEST_TIMEOUT,
            prompt_timeout: crate::DEFAULT_PROMPT_TIMEOUT,
        }
    }
}

/// Registry error: the session handle is unknown (never created through
/// this registry, or its client has closed).
#[derive(Debug)]
pub enum RegistryErrorOrAcp {
    /// No live client owns the session.
    UnknownSession(String),
    /// The owning client returned an error.
    Acp(AcpError),
}

impl std::fmt::Display for RegistryErrorOrAcp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownSession(id) => write!(f, "no live ACP client owns session `{id}`"),
            Self::Acp(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RegistryErrorOrAcp {}

#[derive(Default)]
struct RegistryInner {
    /// sessionId → owning client.
    sessions: HashMap<String, Arc<AcpAgentClient>>,
    /// Agent sequence → client. Sequences are monotonic and never
    /// reused (not reset by `clear`), so a stale forwarded id can
    /// never land on a later agent; `clear` drops the entries.
    agents: HashMap<u64, Arc<AcpAgentClient>>,
    /// Next agent sequence (1-based); monotonic for the registry's life.
    next_agent_seq: u64,
}

/// Session-handle → owning-client registry.
pub struct AcpClientRegistry {
    inner: Mutex<RegistryInner>,
    /// Registry-lifetime forward sink: the sender is cloned into every
    /// client's forwarder thread; the receiver is taken once by the
    /// embedder ([`Self::take_permission_events`]).
    permission_tx: mpsc::Sender<PermissionRequest>,
    permission_rx: Mutex<Option<mpsc::Receiver<PermissionRequest>>>,
}

impl Default for AcpClientRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl AcpClientRegistry {
    /// Empty registry. The permission event channel is created here, so
    /// the embedder can take the receiver before the first spawn; events
    /// queue in the channel until a receiver is drained.
    pub fn new() -> Self {
        let (permission_tx, permission_rx) = mpsc::channel::<PermissionRequest>();
        Self {
            inner: Mutex::new(RegistryInner::default()),
            permission_tx,
            permission_rx: Mutex::new(Some(permission_rx)),
        }
    }

    fn lock_inner(&self) -> Result<std::sync::MutexGuard<'_, RegistryInner>, AcpError> {
        self.inner
            .lock()
            .map_err(|_| AcpError::Transport("acp registry lock poisoned".into()))
    }

    /// Spawn + initialize an agent from `spec`, create a session, register
    /// `sessionId → client`, and return the session handle. The client
    /// stays alive in the registry for later prompt/cancel calls.
    pub fn create_session(
        &self,
        spec: &AcpAgentSpec,
        cwd: Option<&Path>,
    ) -> Result<String, AcpError> {
        let client = self.spawn(spec)?;
        let session_id = client.new_session(cwd)?;
        self.lock_inner()?
            .sessions
            .insert(session_id.clone(), Arc::clone(&client));
        Ok(session_id)
    }

    /// Spawn + initialize an agent and register it (no session yet).
    /// Returns the shared client; callers register sessions against it.
    pub fn spawn(&self, spec: &AcpAgentSpec) -> Result<Arc<AcpAgentClient>, AcpError> {
        let args: Vec<&str> = spec.args.iter().map(String::as_str).collect();
        let mut client = AcpAgentClient::spawn(&spec.command, &args, spec.env.as_deref())?;
        client.set_timeout(spec.request_timeout);
        client.set_prompt_timeout(spec.prompt_timeout);
        client.set_permission_policy(spec.permission_policy);
        client.initialize()?;
        let client = Arc::new(client);
        self.register(Arc::clone(&client));
        Ok(client)
    }

    fn register(&self, client: Arc<AcpAgentClient>) {
        let seq = match self.inner.lock() {
            Ok(mut inner) => {
                inner.next_agent_seq += 1;
                let seq = inner.next_agent_seq;
                inner.agents.insert(seq, Arc::clone(&client));
                seq
            }
            Err(_) => return,
        };
        self.start_permission_forwarder(seq, client);
    }

    /// Start the forwarder thread for one agent: drain its permission
    /// channel (handed in from `register`, so no second lookup/lock)
    /// and forward into the registry-wide channel, prefixing the
    /// client's opaque id with the agent's sequence.
    fn start_permission_forwarder(&self, seq: u64, client: Arc<AcpAgentClient>) {
        let source = client.permission_requests();
        let tx = self.permission_tx.clone();
        let _ = std::thread::Builder::new()
            .name("airi-acp-permission-forward".into())
            .spawn(move || loop {
                let next = {
                    let guard = match source.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    guard.recv()
                };
                match next {
                    Ok(mut req) => {
                        req.request_id = format!("acp-agent{seq}:{}", req.request_id);
                        if tx.send(req).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            });
    }

    /// Owning client for a session handle.
    pub fn client_for(&self, session_id: &str) -> Result<Arc<AcpAgentClient>, RegistryErrorOrAcp> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| RegistryErrorOrAcp::UnknownSession(session_id.to_string()))?;
        let client = inner
            .sessions
            .get(session_id)
            .ok_or_else(|| RegistryErrorOrAcp::UnknownSession(session_id.to_string()))?;
        if client.is_closed() {
            return Err(RegistryErrorOrAcp::UnknownSession(session_id.to_string()));
        }
        Ok(Arc::clone(client))
    }

    /// Prompt a registered session on its already-running client.
    pub fn prompt(&self, session_id: &str, text: &str) -> Result<PromptResult, RegistryErrorOrAcp> {
        self.client_for(session_id)?
            .prompt(session_id, text)
            .map_err(RegistryErrorOrAcp::Acp)
    }

    /// Start a streamed prompt turn on the owning client. The embedder
    /// drains the returned receiver and pushes updates as events.
    pub fn prompt_stream(
        &self,
        session_id: &str,
        text: &str,
    ) -> Result<mpsc::Receiver<SessionEvent>, RegistryErrorOrAcp> {
        self.client_for(session_id)?
            .prompt_stream(session_id, text)
            .map_err(RegistryErrorOrAcp::Acp)
    }

    /// Cancel the in-flight turn of a registered session.
    pub fn cancel(&self, session_id: &str) -> Result<(), RegistryErrorOrAcp> {
        self.client_for(session_id)?
            .cancel(session_id)
            .map_err(RegistryErrorOrAcp::Acp)
    }

    /// Re-attach to a registered session (`session/load`) on its owning
    /// client. Replayed `session/update` notifications are returned in
    /// wire order inside [`SessionSetupResult::updates`].
    pub fn load_session(
        &self,
        session_id: &str,
        cwd: Option<&Path>,
    ) -> Result<SessionSetupResult, RegistryErrorOrAcp> {
        self.client_for(session_id)?
            .load_session(session_id, cwd)
            .map_err(RegistryErrorOrAcp::Acp)
    }

    /// Resume a registered session (`session/resume`) on its owning
    /// client, without replaying its history.
    pub fn resume_session(
        &self,
        session_id: &str,
        cwd: Option<&Path>,
    ) -> Result<SessionSetupResult, RegistryErrorOrAcp> {
        self.client_for(session_id)?
            .resume_session(session_id, cwd)
            .map_err(RegistryErrorOrAcp::Acp)
    }

    /// Close a registered session (`session/close`) and drop its handle.
    /// The mapping is removed whenever the client reports an outcome
    /// (acknowledged or refused — local routing is already gone either
    /// way); transport errors keep the handle so the caller can retry.
    pub fn close_session(
        &self,
        session_id: &str,
    ) -> Result<CloseSessionResult, RegistryErrorOrAcp> {
        let result = self.client_for(session_id)?.close_session(session_id);
        if result.is_ok() {
            self.unregister(session_id);
        }
        result.map_err(RegistryErrorOrAcp::Acp)
    }

    /// Delete a registered session (`session/delete`) and drop its
    /// handle. The mapping is removed on an acknowledged/refused
    /// outcome, and on `Unsupported`/`SessionNotFound` (the session
    /// cannot be deleted or does not exist agent-side; the client has
    /// already dropped local routing). Other errors keep the handle.
    pub fn delete_session(
        &self,
        session_id: &str,
    ) -> Result<DeleteSessionResult, RegistryErrorOrAcp> {
        let result = self.client_for(session_id)?.delete_session(session_id);
        if matches!(
            result,
            Ok(_) | Err(AcpError::Unsupported { .. } | AcpError::SessionNotFound(_))
        ) {
            self.unregister(session_id);
        }
        result.map_err(RegistryErrorOrAcp::Acp)
    }

    /// Set the mode of a registered session (`session/set_mode`) on its
    /// owning client.
    pub fn set_mode(&self, session_id: &str, mode_id: &str) -> Result<(), RegistryErrorOrAcp> {
        self.client_for(session_id)?
            .set_mode(session_id, mode_id)
            .map_err(RegistryErrorOrAcp::Acp)
    }

    /// Set a configuration option of a registered session
    /// (`session/set_config_option`) on its owning client.
    pub fn set_config_option(
        &self,
        session_id: &str,
        config_id: &str,
        value: &SessionConfigValue,
    ) -> Result<SetSessionConfigOptionResult, RegistryErrorOrAcp> {
        self.client_for(session_id)?
            .set_config_option(session_id, config_id, value)
            .map_err(RegistryErrorOrAcp::Acp)
    }

    /// Drop the session-handle mapping (the owning client itself stays
    /// registered: it may own other sessions).
    fn unregister(&self, session_id: &str) {
        if let Ok(mut inner) = self.lock_inner() {
            inner.sessions.remove(session_id);
        }
    }

    /// Answer a queued permission request by its forwarded id
    /// (`acp-agent<seq>:<client opaque id>`): direct map lookup by
    /// sequence of the owning agent, then delegate with the opaque
    /// remainder unchanged. The client owns per-request
    /// uniqueness/staleness — an abandoned or already-answered id is
    /// unknown there and never matches a later request. Malformed ids,
    /// unknown sequences, and closed agents fail
    /// `UnknownPermissionRequest` with the reported id verbatim;
    /// sequences are never scanned or reused. Ids are opaque: the
    /// remainder is never parsed.
    pub fn answer_permission(
        &self,
        request_id: &str,
        decision: PromptDecision,
    ) -> Result<(), AcpError> {
        let unknown = || AcpError::UnknownPermissionRequest(request_id.to_string());
        let Some((seq_str, client_id)) = request_id
            .strip_prefix("acp-agent")
            .and_then(|rest| rest.split_once(':'))
        else {
            return Err(unknown());
        };
        let Ok(seq) = seq_str.parse::<u64>() else {
            return Err(unknown());
        };
        if seq == 0 || client_id.is_empty() {
            return Err(unknown());
        }
        let client = {
            let inner = self.lock_inner()?;
            let Some(client) = inner.agents.get(&seq) else {
                return Err(unknown());
            };
            Arc::clone(client)
        };
        if client.is_closed() {
            return Err(unknown());
        }
        client
            .answer_permission(client_id, decision)
            .map_err(|e| match e {
                // The client knows only its opaque id; surface the full
                // forwarded id the caller actually reported.
                AcpError::UnknownPermissionRequest(_) => unknown(),
                other => other,
            })
    }

    /// Take the registry-wide permission-request receiver (event push).
    /// The channel exists from [`Self::new`], so the first take returns
    /// `Some` even before any agent is registered (events queue until
    /// drained); `None` after it has been taken once — the embedder owns
    /// it from then on.
    pub fn take_permission_events(&self) -> Option<mpsc::Receiver<PermissionRequest>> {
        self.permission_rx.lock().ok().and_then(|mut g| g.take())
    }

    /// Drop every registered session mapping and agent entry. The
    /// sequence counter is kept (never reset), so agents registered
    /// after a clear get fresh sequences and stale forwarded ids stay
    /// unknown forever. Clients close when their last `Arc` drops.
    pub fn clear(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.sessions.clear();
            inner.agents.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_permission_events_before_first_registration() {
        let registry = AcpClientRegistry::new();
        let events = registry
            .take_permission_events()
            .expect("receiver exists from new(), before any spawn");
        assert!(registry.take_permission_events().is_none());
        drop(events);
    }

    #[test]
    fn malformed_and_unknown_forwarded_ids_are_unknown() {
        let registry = AcpClientRegistry::new();
        // Unprefixed raw/client ids, wrong prefixes, and unknown agent
        // sequences are never accepted; the reported id is preserved.
        for reported in [
            "9001",
            "acp-perm-7",
            "1",
            "1:acp-perm-7",
            ":acp-perm-7",
            "acp-agent0:acp-perm-7",
            "acp-agentx:acp-perm-7",
            "acp-agent9:acp-perm-7",
            "acp-agent1:",
        ] {
            let err = registry
                .answer_permission(reported, PromptDecision::Reject)
                .expect_err("malformed/unknown forwarded id must be rejected");
            assert!(
                matches!(&err, AcpError::UnknownPermissionRequest(id) if id == reported),
                "reported={reported} err={err:?}"
            );
        }
    }

    /// Regression: two registered agents both use raw wire id 9001, so
    /// only the registry-forwarded ids differ. Prompts run concurrently;
    /// forwarded requests are answered in reverse arrival order, each
    /// with the decision intended for its session. Correct correlation
    /// means A (AllowOnce) echoes its own `allow-a` and B (Reject)
    /// echoes its own `reject-b`, despite the reversed answering order.
    #[test]
    fn forwarded_responses_stay_with_agents() {
        const SUFFIX: &str = "ANIMA_ACP_REGISTRY_MOCK_SUFFIX";
        if let Ok(suffix) = std::env::var(SUFFIX) {
            use serde_json::{json, Value};
            use std::io::{self, BufRead, Write};

            // Separate libtest's preamble from the first JSON record.
            println!();
            let mut out = io::stdout().lock();
            let mut send = |message: Value| {
                writeln!(out, "{message}").unwrap();
                out.flush().unwrap();
            };
            let mut messages = io::stdin()
                .lock()
                .lines()
                .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap());
            while let Some(msg) = messages.next() {
                let id = &msg["id"];
                let result = match msg["method"].as_str() {
                    Some("initialize") => json!({
                        "protocolVersion": 1, "agentCapabilities": {}, "authMethods": [],
                    }),
                    Some("session/new") => json!({"sessionId": format!("sess-{suffix}")}),
                    Some("session/prompt") => {
                        let sid = &msg["params"]["sessionId"];
                        send(json!({
                            "jsonrpc": "2.0", "id": 9001, "method": "session/request_permission",
                            "params": {"sessionId": sid, "toolCall": {"kind": "read"}, "options": [
                                {"optionId": format!("allow-{suffix}"), "name": "Allow", "kind": "allow_once"},
                                {"optionId": format!("reject-{suffix}"), "name": "Reject", "kind": "reject_once"},
                            ]},
                        }));
                        let Some(reply) = messages.next() else {
                            return;
                        };
                        let chosen = reply["result"]["outcome"]["optionId"]
                            .as_str()
                            .unwrap_or("cancelled");
                        send(json!({
                            "jsonrpc": "2.0", "method": "session/update",
                            "params": {"sessionId": sid, "update": {
                                "sessionUpdate": "agent_message_chunk",
                                "content": {"type": "text", "text": chosen},
                            }},
                        }));
                        json!({"stopReason": "end_turn"})
                    }
                    _ => {
                        if !id.is_null() {
                            send(json!({"jsonrpc": "2.0", "id": id,
                                "error": {"code": -32601, "message": "unsupported"}}));
                        }
                        continue;
                    }
                };
                send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
            }
            return;
        }

        let registry = Arc::new(AcpClientRegistry::new());
        let spec_for = |suffix: &str| {
            let mut spec = AcpAgentSpec::new(
                std::env::current_exe().unwrap().to_str().unwrap(),
                vec![
                    "--exact".into(),
                    "registry::tests::forwarded_responses_stay_with_agents".into(),
                    "--quiet".into(),
                    "--nocapture".into(),
                ],
            );
            spec.env = Some(vec![(SUFFIX.into(), suffix.into())]);
            spec.request_timeout = Duration::from_secs(5);
            spec.prompt_timeout = Duration::from_secs(5);
            spec
        };
        // Register A, then B (agent seqs 1 and 2).
        let client_a = registry.spawn(&spec_for("a")).expect("spawn A");
        let client_b = registry.spawn(&spec_for("b")).expect("spawn B");
        let session_a = client_a.new_session(None).expect("session A");
        registry
            .lock_inner()
            .expect("lock")
            .sessions
            .insert(session_a.clone(), Arc::clone(&client_a));
        let session_b = client_b.new_session(None).expect("session B");
        registry
            .lock_inner()
            .expect("lock")
            .sessions
            .insert(session_b.clone(), Arc::clone(&client_b));
        assert_eq!(
            (session_a.as_str(), session_b.as_str()),
            ("sess-a", "sess-b")
        );

        let events = registry
            .take_permission_events()
            .expect("permission receiver");

        let prompt_on = |session: &str| {
            let registry = Arc::clone(&registry);
            let session = session.to_string();
            std::thread::spawn(move || registry.prompt(&session, "please read"))
        };
        let pa = prompt_on(&session_a);
        let pb = prompt_on(&session_b);

        // Collect both forwarded requests, then answer in reverse arrival
        // order, deciding by session (A allows, B rejects).
        let mut forwarded = Vec::new();
        for _ in 0..2 {
            forwarded.push(
                events
                    .recv_timeout(Duration::from_secs(5))
                    .expect("timed out waiting for forwarded permission request"),
            );
        }
        assert_ne!(
            forwarded[0].request_id, forwarded[1].request_id,
            "forwarded ids must not collide across agents: {forwarded:?}"
        );
        assert!(
            forwarded.iter().any(|r| r.session_id == session_a)
                && forwarded.iter().any(|r| r.session_id == session_b),
            "one forwarded request per agent: {forwarded:?}"
        );
        for request in forwarded.iter().rev() {
            let decision = if request.session_id == session_a {
                PromptDecision::AllowOnce
            } else {
                assert_eq!(request.session_id, session_b);
                PromptDecision::Reject
            };
            registry
                .answer_permission(&request.request_id, decision)
                .expect("forwarded answer failed");
        }

        let ra = pa
            .join()
            .expect("prompt A panicked")
            .expect("prompt A failed");
        let rb = pb
            .join()
            .expect("prompt B panicked")
            .expect("prompt B failed");
        assert_eq!(ra.final_text, "allow-a", "A got its own forwarded reply");
        assert_eq!(rb.final_text, "reject-b", "B got its own forwarded reply");
        registry.clear();
    }

    /// A malformed forwarded id answered before the real one on the
    /// same registry is rejected verbatim and does not poison routing:
    /// the subsequent valid forwarded response still reaches its agent.
    /// Uses the existing fake-agent fixture
    /// (`forwarded_responses_stay_with_agents` child) — not duplicated.
    #[test]
    fn malformed_forwarded_id_before_valid_response_on_same_registry() {
        let registry = Arc::new(AcpClientRegistry::new());
        let mut spec = AcpAgentSpec::new(
            std::env::current_exe().unwrap().to_str().unwrap(),
            vec![
                "--exact".into(),
                "registry::tests::forwarded_responses_stay_with_agents".into(),
                "--quiet".into(),
                "--nocapture".into(),
            ],
        );
        spec.env = Some(vec![("ANIMA_ACP_REGISTRY_MOCK_SUFFIX".into(), "a".into())]);
        spec.request_timeout = Duration::from_secs(5);
        spec.prompt_timeout = Duration::from_secs(5);
        let client = registry.spawn(&spec).expect("spawn agent");
        let session = client.new_session(None).expect("session");
        registry
            .lock_inner()
            .expect("lock")
            .sessions
            .insert(session.clone(), Arc::clone(&client));
        let events = registry
            .take_permission_events()
            .expect("permission receiver");
        let prompt_registry = Arc::clone(&registry);
        let prompt_session = session.clone();
        let prompt =
            std::thread::spawn(move || prompt_registry.prompt(&prompt_session, "please read"));
        let forwarded = events
            .recv_timeout(Duration::from_secs(5))
            .expect("timed out waiting for forwarded permission request");

        for reported in ["9001", "acp-agentx:acp-perm-7", "acp-agent1:"] {
            let err = registry
                .answer_permission(reported, PromptDecision::Reject)
                .expect_err("malformed forwarded id must be rejected before valid");
            assert!(
                matches!(&err, AcpError::UnknownPermissionRequest(id) if id == reported),
                "reported={reported} err={err:?}"
            );
        }
        registry
            .answer_permission(&forwarded.request_id, PromptDecision::AllowOnce)
            .expect("valid forwarded answer after malformed ids failed");
        let result = prompt
            .join()
            .expect("prompt panicked")
            .expect("prompt failed");
        assert_eq!(result.final_text, "allow-a");
        registry.clear();
    }
}

#[cfg(test)]
mod tdd_w105_tests {
    use super::*;

    #[test]
    fn spec_new_applies_defaults_and_preserves_command_args() {
        let spec = AcpAgentSpec::new("codex-acp", vec!["--model".into(), "x".into()]);
        assert_eq!(spec.command, "codex-acp");
        assert_eq!(spec.args, vec!["--model".to_string(), "x".to_string()]);
        assert!(spec.env.is_none());
        assert!(matches!(spec.permission_policy, PermissionPolicy::Prompt));
        assert_eq!(spec.request_timeout, crate::DEFAULT_REQUEST_TIMEOUT);
        assert_eq!(spec.prompt_timeout, crate::DEFAULT_PROMPT_TIMEOUT);
    }

    #[test]
    fn unknown_session_routing_preserves_handle_and_display() {
        let registry = AcpClientRegistry::new();
        for err in [
            registry.client_for("missing-1").err().expect("unknown"),
            registry
                .prompt("missing-prompt", "hi")
                .expect_err("unknown"),
            registry.cancel("missing-cancel").expect_err("unknown"),
            registry
                .set_mode("missing-mode", "plan")
                .expect_err("unknown"),
        ] {
            assert!(
                matches!(&err, RegistryErrorOrAcp::UnknownSession(_)),
                "{err:?}"
            );
        }
        let err = registry.client_for("missing-1").err().expect("unknown");

        match &err {
            RegistryErrorOrAcp::UnknownSession(id) => assert_eq!(id, "missing-1"),
            other => panic!("expected UnknownSession, got {other:?}"),
        }
        assert_eq!(
            err.to_string(),
            "no live ACP client owns session `missing-1`"
        );
        assert!(std::error::Error::source(&err).is_none());
    }

    #[test]
    fn default_registry_is_empty_and_take_is_once_only() {
        let registry = AcpClientRegistry::default();
        assert!(registry.client_for("").is_err());
        let inner = registry.lock_inner().expect("lock");
        assert!(inner.sessions.is_empty());
        assert!(inner.agents.is_empty());
        assert_eq!(inner.next_agent_seq, 0);
        drop(inner);
        assert!(registry.take_permission_events().is_some());
        assert!(registry.take_permission_events().is_none());
    }

    #[test]
    fn unregister_and_clear_on_empty_are_idempotent_noops() {
        let registry = AcpClientRegistry::new();
        registry.unregister("never-registered");
        registry.clear();
        registry.clear();
        let inner = registry.lock_inner().expect("lock");
        assert!(inner.sessions.is_empty() && inner.agents.is_empty());
        // Sequence counter must not reset/be consumed by empty clears:
        // first real agent would be seq 1, so seq-1 ids stay unknown for now.
        assert_eq!(inner.next_agent_seq, 0);
        drop(inner);
        let err = registry
            .answer_permission("acp-agent1:opaque", PromptDecision::Reject)
            .expect_err("seq 1 not yet registered");
        assert!(
            matches!(&err, AcpError::UnknownPermissionRequest(id) if id == "acp-agent1:opaque")
        );
    }

    #[test]
    fn answer_permission_rejects_overflow_empty_and_signed_seqs_verbatim() {
        let registry = AcpClientRegistry::new();
        for reported in [
            "acp-agent:opaque",
            "acp-agent-1:opaque",
            "acp-agent+1:opaque",
            "acp-agent99999999999999999999999999:opaque",
            "acp-agent 1:opaque",
            "acp-agent1",
            "",
        ] {
            let err = registry
                .answer_permission(reported, PromptDecision::AllowOnce)
                .expect_err("malformed seq must be rejected");
            assert!(
                matches!(&err, AcpError::UnknownPermissionRequest(id) if id == reported),
                "reported={reported:?} err={err:?}"
            );
        }
    }

    #[test]
    fn acp_variant_display_delegates_to_inner_error() {
        // AcpError::Transport display is owned by error module; registry
        // wrapper must not add its own prefix for the Acp variant.
        let inner = AcpError::Transport("boom".into());
        let expected = inner.to_string();
        let wrapped = RegistryErrorOrAcp::Acp(inner);
        assert_eq!(wrapped.to_string(), expected);
        assert!(!expected.is_empty());
    }
}
