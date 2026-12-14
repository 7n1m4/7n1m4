// SPDX-License-Identifier: GPL-3.0-or-later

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
//! receiver ([`AcpClientRegistry::permission_events`]) that the embedder
//! (daemon) drains on a worker thread and pushes to its clients as events.
//! Streamed prompt turns use [`AcpClientRegistry::prompt_stream`], whose
//! receiver the embedder drains the same way.
//!
//! ## Deferred lifecycle
//!
//! `load`/`resume`/`delete`/`close` session verbs and
//! `set_mode`/`set_config_option` are intentionally **not** wrapped here
//! yet — they remain available on [`AcpAgentClient`] directly. The registry
//! covers spawn-once reuse + prompt/cancel/create + permission answering.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::client::{AcpAgentClient, SessionEvent};
use crate::error::AcpError;
use crate::types::{PermissionPolicy, PermissionRequest, PromptDecision, PromptResult};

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

struct AgentEntry {
    client: Arc<AcpAgentClient>,
}

#[derive(Default)]
struct RegistryInner {
    /// sessionId → owning client.
    sessions: HashMap<String, Arc<AcpAgentClient>>,
    agents: Vec<AgentEntry>,
}

/// Session-handle → owning-client registry.
pub struct AcpClientRegistry {
    inner: Mutex<RegistryInner>,
    permission_events: Mutex<Option<(mpsc::Sender<PermissionRequest>, mpsc::Receiver<PermissionRequest>)>>,
}

impl Default for AcpClientRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl AcpClientRegistry {
    /// Empty registry with no event channel yet (created on first spawn).
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(RegistryInner::default()),
            permission_events: Mutex::new(None),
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
    /// Returns the shared client; later [`create_session_on`](Self::create_session_on)
    /// calls register their sessions against it.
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

    /// Create a session on an already-spawned client and register it.
    pub fn create_session_on(
        &self,
        client: &Arc<AcpAgentClient>,
        cwd: Option<&Path>,
    ) -> Result<String, AcpError> {
        let session_id = client.new_session(cwd)?;
        self.lock_inner()?
            .sessions
            .insert(session_id.clone(), Arc::clone(client));
        Ok(session_id)
    }

    fn register(&self, client: Arc<AcpAgentClient>) {
        self.ensure_permission_forwarder(&client);
        if let Ok(mut inner) = self.inner.lock() {
            inner.agents.push(AgentEntry { client });
        }
    }

    /// One forwarder thread per client: drain its permission channel into
    /// the registry-wide receiver (created on first registration).
    fn ensure_permission_forwarder(&self, client: &Arc<AcpAgentClient>) {
        let tx = {
            let mut slot = match self.permission_events.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            if slot.is_none() {
                let (tx, rx) = mpsc::channel::<PermissionRequest>();
                *slot = Some((tx.clone(), rx));
                tx
            } else {
                slot.as_ref().unwrap().0.clone()
            }
        };
        let source = client.permission_requests();
        let _ = std::thread::Builder::new()
            .name("airi-acp-permission-forward".into())
            .spawn(move || {
                loop {
                    let next = {
                        let guard = match source.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        guard.recv()
                    };
                    match next {
                        Ok(req) => {
                            if tx.send(req).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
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
    pub fn prompt(
        &self,
        session_id: &str,
        text: &str,
    ) -> Result<PromptResult, RegistryErrorOrAcp> {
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

    /// Answer a queued permission request on whichever registered client
    /// owns it (tries each live agent; only the owner accepts the id).
    pub fn answer_permission(
        &self,
        request_id: &str,
        decision: PromptDecision,
    ) -> Result<(), AcpError> {
        let agents: Vec<Arc<AcpAgentClient>> = {
            let inner = self.lock_inner()?;
            inner
                .agents
                .iter()
                .filter(|a| !a.client.is_closed())
                .map(|a| Arc::clone(&a.client))
                .collect()
        };
        let mut last_unknown: Option<AcpError> = None;
        for agent in agents {
            match agent.answer_permission(request_id, decision) {
                Ok(()) => return Ok(()),
                Err(e @ AcpError::UnknownPermissionRequest(_)) => last_unknown = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last_unknown
            .unwrap_or_else(|| AcpError::UnknownPermissionRequest(request_id.to_string())))
    }

    /// Take the registry-wide permission-request receiver (event push).
    /// Returns `None` until the first agent is registered, and `None`
    /// after it has been taken once — the embedder owns it from then on.
    pub fn take_permission_events(&self) -> Option<mpsc::Receiver<PermissionRequest>> {
        self.permission_events
            .lock()
            .ok()
            .and_then(|mut g| g.take().map(|(_, rx)| rx))
    }

    /// Drop every registered session mapping and agent entry. Clients are
    /// closed when their last `Arc` drops.
    pub fn clear(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.sessions.clear();
            inner.agents.clear();
        }
    }
}
