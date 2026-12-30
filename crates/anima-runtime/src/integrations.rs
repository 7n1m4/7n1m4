// SPDX-License-Identifier: MIT

//! Explicitly authorized, profile-owned external integrations.
//!
//! Saving a peer is not permission to run it. Every start consumes a short-lived,
//! profile- and target-bound local confirmation. These methods are deliberately
//! absent from the model tool registry. External ACP agents always ask for each
//! permission; neither their configuration nor their output can grant authority.

use crate::{RuntimeError, RuntimeHandle};
pub use anima_acp::SessionConfigValue;
use anima_core::providers::MCP_SECRET_MASK;
use anima_core::settings::{
    DiscordSettings, DiscordSettingsView, McpServerSettings, SettingsSection,
};
use anima_mcp::McpClient;
pub use anima_mcp::RegistryEntry;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, watch};
use zeroize::Zeroize;

const START_TTL: Duration = Duration::from_secs(30);
const PERMISSION_TTL: Duration = Duration::from_secs(60);
const PROMPT_TTL: Duration = Duration::from_secs(300);
const CANCEL_DRAIN: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(25);

/// Fixed, credential-free integration failures safe for user interfaces.
#[derive(Debug, thiserror::Error)]
pub enum IntegrationError {
    /// The profile is closed or a runtime worker failed.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    /// Private configuration could not be read or saved.
    #[error("Integration settings could not be read or saved.")]
    Storage,
    /// A required value or supported choice is invalid.
    #[error("Check the integration settings and required fields.")]
    Invalid,
    /// Another edit committed after the editor read its settings.
    #[error("These settings changed. Review the latest values before saving.")]
    Stale,
    /// An Add request cannot replace an existing peer or inherit its credentials.
    #[error("An integration with this name already exists.")]
    AlreadyExists,
    /// A masked entry must refer to a saved value on this exact peer.
    #[error("A masked entry has no matching saved value.")]
    UnmatchedMask,
    /// No running peer or session matches the supplied handle.
    #[error("That integration or session is not running.")]
    NotFound,
    /// The saved peer is disabled.
    #[error("Enable this integration before starting it.")]
    Disabled,
    /// A fresh local confirmation for this exact peer is required.
    #[error("Confirm this integration start on this device.")]
    ConsentRequired,
    /// Confirmation expired or configuration changed after confirmation.
    #[error("The start confirmation expired. Review the settings and confirm again.")]
    ConsentExpired,
    /// Another request is active or the bounded command queue is full.
    #[error("This integration is busy. Wait for its current action or stop it.")]
    Busy,
    /// This build has no implementation of the requested external capability.
    #[error("This integration is unavailable in this build.")]
    Unavailable,
    /// The external peer failed without exposing its error or configuration.
    #[error("The integration failed. Check its private settings and try again.")]
    Failed,
    /// The operation or one-time permission is no longer valid.
    #[error("That request was already answered, stopped, or timed out.")]
    Expired,
}

/// Kind of third-party integration named by a local confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntegrationKind {
    /// A configured MCP tool server.
    Mcp,
    /// A configured external ACP agent.
    Acp,
    /// The retained Discord settings surface; connectivity is unavailable.
    Discord,
}

/// Whether an explicitly started external peer is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerState {
    /// Saved only, stopped, or exited.
    Stopped,
    /// An explicitly confirmed start is still negotiating.
    Starting,
    /// Initialization completed and the peer has not been stopped.
    Running,
}

/// Supported MCP transport. Neither variant connects merely by being saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum McpTransport {
    /// A user-selected third-party executable.
    #[default]
    Stdio,
    /// A user-configured outbound HTTP endpoint.
    Http,
}

/// Secret-free configuration and process status. No launch material is returned.
#[derive(Clone, Debug)]
pub struct PeerView {
    /// User-assigned local name.
    pub name: String,
    /// Whether a future explicitly confirmed start is permitted.
    pub enabled: bool,
    /// Actual profile-local process state, never restored from disk.
    pub state: PeerState,
    /// Whether any private launch fields or credentials are configured.
    pub has_secrets: bool,
    /// MCP transport, absent for ACP agents.
    pub transport: Option<McpTransport>,
    /// Admitted tools from this running MCP peer's last successful discovery.
    /// An empty list is distinct from no current discovery.
    pub discovered_tools: Option<usize>,
}

/// Write-only replacement of a private string; Debug never prints its value.
#[derive(Default)]
pub enum SecretUpdate {
    /// Preserve the currently stored value.
    #[default]
    Keep,
    /// Replace with a freshly entered value. A blank or masked input keeps the saved value.
    Set(String),
    /// Explicitly remove the stored value.
    Clear,
}

impl std::fmt::Debug for SecretUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Keep => "Keep",
            Self::Set(_) => "Set([private])",
            Self::Clear => "Clear",
        })
    }
}

impl SecretUpdate {
    fn apply(self, object: &mut Map<String, Value>, field: &str) {
        match self {
            Self::Keep => {}
            Self::Set(mut value) if matches!(value.trim(), "" | MCP_SECRET_MASK) => value.zeroize(),
            Self::Set(value) => {
                object.insert(field.into(), Value::String(value));
            }
            Self::Clear => {
                object.insert(field.into(), Value::String(String::new()));
            }
        }
    }
}

/// Local MCP edit. Omitted lists/maps preserve private stored values; empty ones clear.
#[derive(Default)]
pub struct McpEdit {
    /// Local server name.
    pub name: String,
    /// Require a new name when adding, even if another editor saved it since the list loaded.
    pub create_only: bool,
    /// Permit explicit starts; never launch on save or startup.
    pub enabled: bool,
    /// Transport for the saved configuration.
    pub transport: McpTransport,
    /// Write-only executable.
    pub command: SecretUpdate,
    /// Write-only working directory.
    pub cwd: SecretUpdate,
    /// Write-only endpoint, which may contain credentials.
    pub url: SecretUpdate,
    /// Write-only bearer token.
    pub token: SecretUpdate,
    /// Write-only argv, with omission preserving the previous argv.
    pub args: Option<Vec<String>>,
    /// Write-only environment overrides.
    pub env: Option<BTreeMap<String, String>>,
    /// Write-only HTTP headers.
    pub headers: Option<BTreeMap<String, String>>,
}

impl std::fmt::Debug for McpEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("McpEdit([private])")
    }
}

/// Saved ACP launch edit. Permission policy is always human approval, never imported.
#[derive(Default)]
pub struct AcpEdit {
    /// Local agent name.
    pub name: String,
    /// Require a new name when adding, including unlisted registry entries.
    pub create_only: bool,
    /// Permit explicit starts, without launching on save.
    pub enabled: bool,
    /// Write-only executable.
    pub command: SecretUpdate,
    /// Write-only session working directory.
    pub cwd: SecretUpdate,
    /// Write-only argv; omission preserves the previous argv.
    pub args: Option<Vec<String>>,
    /// Write-only environment overrides.
    pub env: Option<BTreeMap<String, String>>,
}

impl std::fmt::Debug for AcpEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AcpEdit([private])")
    }
}

/// Discord preferences and a separately entered write-only token.
pub struct DiscordEdit {
    /// Public preferences. `has_token` is ignored on writes.
    pub settings: DiscordSettingsView,
    /// Explicit token change, never inferred from a public projection.
    pub token: SecretUpdate,
}

impl DiscordEdit {
    /// Saved execution choices, not a grant to start the integration.
    pub const EXECUTION_MODES: &'static [&'static str] = &["local", "remote"];
    /// Inbound chat policies.
    pub const CHAT_MODES: &'static [&'static str] = &["followup", "steer", "collect"];
    /// Voice response policies.
    pub const VOICE_MODES: &'static [&'static str] = &["puppet", "voicenote", "none"];
    /// Voice call policies.
    pub const VOICE_CALLS: &'static [&'static str] = &["classic", "off"];

    /// All four selections must match the editor's exact, field-specific values.
    pub fn choices_valid(settings: &DiscordSettingsView) -> bool {
        Self::EXECUTION_MODES.contains(&settings.execution_mode.as_str())
            && Self::CHAT_MODES.contains(&settings.chat_mode.as_str())
            && Self::VOICE_MODES.contains(&settings.voice_mode.as_str())
            && Self::VOICE_CALLS.contains(&settings.voice_call.as_str())
    }
}

impl Default for DiscordEdit {
    fn default() -> Self {
        Self {
            settings: DiscordSettings::default().public_view(),
            token: SecretUpdate::Keep,
        }
    }
}

impl std::fmt::Debug for DiscordEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DiscordEdit([private])")
    }
}

/// Actual Discord availability; a stored enabled flag is not a live connection.
#[derive(Clone, PartialEq)]
pub struct DiscordStatus {
    /// Always false: this build has no Discord connectivity library.
    pub running: bool,
    /// Whether a token has been configured, without exposing it.
    pub has_token: bool,
    /// Always false until a real connectivity implementation exists.
    pub available: bool,
    // The revision detects private-only changes. The public base also detects
    // imported preferences without retaining a credential or its fingerprint.
    revision: uuid::Uuid,
    base: DiscordSettingsView,
}

impl DiscordStatus {
    fn for_settings(
        services: &crate::Services,
        base: DiscordSettingsView,
    ) -> Result<Self, IntegrationError> {
        let revision = *services
            .integrations
            .lock()?
            .discord_revision
            .get_or_insert_with(uuid::Uuid::new_v4);
        Ok(Self {
            running: false,
            has_token: base.has_token,
            available: false,
            revision,
            base,
        })
    }
}

impl std::fmt::Debug for DiscordStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscordStatus")
            .field("running", &self.running)
            .field("has_token", &self.has_token)
            .field("available", &self.available)
            .finish_non_exhaustive()
    }
}

/// Sanitized MCP discovery result.
#[derive(Clone, Debug)]
pub struct McpToolView {
    /// Bare tool name advertised by the running server.
    pub name: String,
    /// Description with configured private values removed.
    pub description: String,
}

/// Sanitized outcome of an explicitly requested tool invocation.
#[derive(Clone, Debug)]
pub struct McpCallView {
    /// Text and structured content with configured private values removed.
    pub text: String,
    /// Exact number of returned content blocks, including non-text and unknown blocks.
    pub content_items: usize,
    /// The tool's own error flag, distinct from transport failure.
    pub is_error: bool,
}

/// Opaque, profile-local handle for a live ACP session.
#[derive(Clone, Debug)]
pub struct AcpSessionView {
    /// App-assigned handle; agent-supplied identifiers remain private.
    pub id: String,
    /// Saved local peer name.
    pub peer: String,
    /// Whether a prompt or session lifecycle operation is awaiting completion.
    pub busy: bool,
}

/// A remote close acknowledgement, distinct from forcibly stopping an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcpCloseOutcome {
    /// The agent acknowledged closure and its owned child has been released.
    Closed,
    /// The agent refused; the same local session remains available for prompts.
    Refused {
        /// Credential- and remote-ID-scrubbed explanation, at most 512 characters.
        reason: String,
    },
}

/// A one-time permission requiring an explicit local decision.
#[derive(Clone, Debug)]
pub struct PermissionView {
    /// App-assigned opaque request handle.
    pub id: String,
    /// App-assigned owning session handle.
    pub session_id: String,
    /// Sanitized action title; raw tool inputs and options are never exposed.
    pub tool: String,
    /// True only when the agent offers a genuine single-use approval.
    pub can_allow_once: bool,
}

/// Local permission decisions. No model, session-wide or permanent grants exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionDecision {
    /// Select only the agent's `allow_once` option.
    AllowOnce,
    /// Select `reject_once`, or protocol cancellation when none is offered.
    Reject,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Target {
    kind: IntegrationKind,
    name: String,
}

/// Single-use confirmation minted only by an explicit local user action.
///
/// This value cannot be cloned, serialized, imported, or reused across profiles,
/// targets, settings edits, stops, or its thirty-second confirmation deadline.
pub struct StartConsent {
    authority: Weak<Mutex<IntegrationState>>,
    target: Target,
    revision: u64,
    epoch: u64,
    expires: Instant,
}

impl std::fmt::Debug for StartConsent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StartConsent([local, single-use])")
    }
}

/// An ephemeral, credential-free source for public registry listings.
/// Production uses the fixed official directory; hosts may bind a literal
/// loopback service before first use for an isolated runtime.
pub struct McpRegistrySource {
    endpoint: String,
}

impl Default for McpRegistrySource {
    fn default() -> Self {
        Self {
            endpoint: anima_mcp::DEFAULT_REGISTRY_BASE_URL.into(),
        }
    }
}

impl McpRegistrySource {
    /// Restrict isolated registry services to a literal loopback address.
    pub fn isolated(address: std::net::SocketAddr) -> Result<Self, IntegrationError> {
        if !address.ip().is_loopback() || address.port() == 0 {
            return Err(IntegrationError::Invalid);
        }
        Ok(Self {
            endpoint: format!("http://{address}/v0.1/servers"),
        })
    }
}

impl crate::Runtime {
    /// Bind this profile's registry source once, before its first request.
    /// Construction and binding never contact the directory.
    pub fn bind_mcp_registry_source(&mut self, source: McpRegistrySource) -> bool {
        let Ok(permit) = self.handle().acquire() else {
            return false;
        };
        permit.integrations.registry_source.set(source).is_ok()
    }
}

struct RegistryRequest(Arc<AtomicBool>);

impl Drop for RegistryRequest {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Profile-owned integration lifecycle. Construction does not read files or launch peers.
#[derive(Default)]
pub struct Integrations {
    state: Arc<Mutex<IntegrationState>>,
    registry_source: OnceLock<McpRegistrySource>,
    registry_pending: Arc<AtomicBool>,
}

#[derive(Default)]
struct IntegrationState {
    epoch: u64,
    revisions: HashMap<Target, u64>,
    // Independent of start consent: stopping or re-saving unchanged preferences
    // must not invalidate another editor's base.
    discord_revision: Option<uuid::Uuid>,
    mcp: HashMap<String, Arc<McpHandle>>,
    probes: Vec<(String, Arc<Control>)>,
    acp: HashMap<String, Arc<AgentHandle>>,
}

impl Integrations {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, IntegrationState>, IntegrationError> {
        self.state
            .lock()
            .map_err(|_| IntegrationError::Runtime(RuntimeError::Worker))
    }

    fn consent(&self, kind: IntegrationKind, name: &str) -> Result<StartConsent, IntegrationError> {
        valid_name(name)?;
        let target = Target {
            kind,
            name: name.into(),
        };
        let state = self.lock()?;
        Ok(StartConsent {
            authority: Arc::downgrade(&self.state),
            revision: *state.revisions.get(&target).unwrap_or(&0),
            target,
            epoch: state.epoch,
            expires: Instant::now() + START_TTL,
        })
    }

    fn consume(
        &self,
        consent: StartConsent,
        kind: IntegrationKind,
        name: &str,
    ) -> Result<(), IntegrationError> {
        self.check(&consent, kind, name)
    }

    fn check(
        &self,
        consent: &StartConsent,
        kind: IntegrationKind,
        name: &str,
    ) -> Result<(), IntegrationError> {
        let state = self.lock()?;
        self.validate(consent, kind, name, &state)
    }

    fn validate(
        &self,
        consent: &StartConsent,
        kind: IntegrationKind,
        name: &str,
        state: &IntegrationState,
    ) -> Result<(), IntegrationError> {
        if !consent.authority.ptr_eq(&Arc::downgrade(&self.state))
            || consent.target.kind != kind
            || consent.target.name != name
        {
            return Err(IntegrationError::ConsentRequired);
        }
        if Instant::now() >= consent.expires
            || consent.epoch != state.epoch
            || consent.revision != *state.revisions.get(&consent.target).unwrap_or(&0)
        {
            return Err(IntegrationError::ConsentExpired);
        }
        Ok(())
    }

    fn invalidate(&self, kind: IntegrationKind, name: &str) -> Result<(), IntegrationError> {
        let mut state = self.lock()?;
        let revision = state
            .revisions
            .entry(Target {
                kind,
                name: name.into(),
            })
            .or_default();
        *revision = revision.wrapping_add(1);
        match kind {
            IntegrationKind::Mcp => {
                for (_, control) in state.probes.iter().filter(|(peer, _)| peer == name) {
                    control.stop.store(true, Ordering::Release);
                }
                if let Some(peer) = state.mcp.get(name) {
                    peer.control.stop.store(true, Ordering::Release);
                }
            }
            IntegrationKind::Acp => {
                for agent in state.acp.values().filter(|agent| agent.peer == name) {
                    agent.control.stop.store(true, Ordering::Release);
                }
            }
            IntegrationKind::Discord => {}
        }
        Ok(())
    }

    /// Signal every profile-owned peer to stop without blocking a UI or lifecycle callback.
    pub fn stop(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.epoch = state.epoch.wrapping_add(1);
            for peer in state.mcp.values() {
                peer.control.stop.store(true, Ordering::Release);
            }
            for (_, control) in &state.probes {
                control.stop.store(true, Ordering::Release);
            }
            for agent in state.acp.values() {
                agent.control.stop.store(true, Ordering::Release);
            }
        }
    }
}

fn valid_name(name: &str) -> Result<(), IntegrationError> {
    if name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        Err(IntegrationError::Invalid)
    } else {
        Ok(())
    }
}

fn store_error<T>(result: anyhow::Result<T>) -> Result<T, IntegrationError> {
    result.map_err(|_| IntegrationError::Storage)
}

fn discord_document(services: &crate::Services) -> Result<Value, IntegrationError> {
    let stored = store_error(
        services
            .core
            .settings()
            .load_opt::<Map<String, Value>>(DiscordSettings::KEY),
    )?;
    Ok(Value::Object(stored.unwrap_or_default()))
}

fn discord_view(services: &crate::Services) -> Result<DiscordSettingsView, IntegrationError> {
    let settings: DiscordSettings = serde_json::from_value(discord_document(services)?)
        .map_err(|_| IntegrationError::Storage)?;
    Ok(settings.public_view())
}

fn mcp_document(services: &crate::Services) -> Result<Map<String, Value>, IntegrationError> {
    let value = store_error(services.core.settings().load_opt::<Value>("settings/mcp"))?
        .unwrap_or_else(|| Value::Object(Map::new()));
    match value {
        Value::Object(document) => Ok(document),
        _ => Err(IntegrationError::Storage),
    }
}

fn acp_document(services: &crate::Services) -> Result<Map<String, Value>, IntegrationError> {
    let path = services.paths.data.join("acp.json");
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Map::from_iter([(
                "agents".into(),
                Value::Object(Map::new()),
            )]));
        }
        Err(_) => return Err(IntegrationError::Storage),
    };
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| IntegrationError::Storage)?;
    let object = match value {
        Value::Object(object) => object,
        _ => return Err(IntegrationError::Storage),
    };
    if !object.get("agents").is_some_and(Value::is_object) {
        return Err(IntegrationError::Storage);
    }
    Ok(object)
}

fn decode_config(value: Value) -> Result<McpServerSettings, IntegrationError> {
    if !value.is_object() {
        return Err(IntegrationError::Storage);
    }
    serde_json::from_value(value).map_err(|_| IntegrationError::Storage)
}

fn acp_config(value: Value) -> Result<McpServerSettings, IntegrationError> {
    let config = decode_config(value)?;
    if config.command.trim().is_empty() {
        return Err(IntegrationError::Invalid);
    }
    Ok(config)
}

// The view's duplicate check is only early feedback. Check the authoritative
// entry under the write gate before applying any private-field replacements.
fn editable_peer<'a>(
    peers: &'a mut Map<String, Value>,
    name: &str,
    create_only: bool,
) -> Result<&'a mut Value, IntegrationError> {
    match peers.entry(name) {
        serde_json::map::Entry::Occupied(_) if create_only => Err(IntegrationError::AlreadyExists),
        entry => Ok(entry.or_insert_with(|| Value::Object(Map::new()))),
    }
}

fn patch_private_map(
    object: &mut Map<String, Value>,
    field: &str,
    entries: Option<BTreeMap<String, String>>,
) -> Result<(), IntegrationError> {
    let Some(entries) = entries else {
        return Ok(());
    };
    let mut replacement = Map::new();
    for (key, value) in entries {
        // A named mask keeps only its exact old entry, never a positional
        // match, a differently named header or another peer's credential.
        let value = if value.trim() == MCP_SECRET_MASK {
            object
                .get_mut(field)
                .and_then(Value::as_object_mut)
                .and_then(|stored| stored.remove(&key))
                .filter(Value::is_string)
                .ok_or(IntegrationError::UnmatchedMask)?
        } else {
            Value::String(value)
        };
        replacement.insert(key, value);
    }
    object.insert(field.into(), Value::Object(replacement));
    Ok(())
}

fn patch_lists(
    object: &mut Map<String, Value>,
    args: Option<Vec<String>>,
    env: Option<BTreeMap<String, String>>,
) -> Result<(), IntegrationError> {
    if let Some(args) = args {
        object.insert(
            "args".into(),
            serde_json::to_value(args).map_err(|_| IntegrationError::Invalid)?,
        );
    }
    patch_private_map(object, "env", env)
}

fn transport(config: &McpServerSettings) -> Result<McpTransport, IntegrationError> {
    match config.transport.as_str() {
        "stdio" | "" => Ok(McpTransport::Stdio),
        "http" => Ok(McpTransport::Http),
        _ => Err(IntegrationError::Invalid),
    }
}

// Reading a legacy entry must still allow repair. Enforce the same policy on
// new writes and again before starting anything from stored configuration.
fn validate_mcp_target(config: &McpServerSettings) -> Result<(), IntegrationError> {
    match transport(config)? {
        McpTransport::Stdio if config.command.trim().is_empty() => Err(IntegrationError::Invalid),
        McpTransport::Stdio => Ok(()),
        McpTransport::Http => {
            let url = reqwest::Url::parse(&config.url).map_err(|_| IntegrationError::Invalid)?;
            match (url.scheme(), url.host_str()) {
                ("https", Some(_)) | ("http", Some("localhost" | "127.0.0.1" | "[::1]")) => Ok(()),
                _ => Err(IntegrationError::Invalid),
            }
        }
    }
}

impl RuntimeHandle {
    /// Mint a single-use start confirmation from an explicit local user action only.
    /// Never call this from imported data, startup, a model tool, or a saved enabled flag.
    pub fn confirm_integration_start(
        &self,
        kind: IntegrationKind,
        name: &str,
    ) -> Result<StartConsent, IntegrationError> {
        self.acquire()?.integrations.consent(kind, name)
    }

    /// Read saved MCP names and status, without exposing any launch or credential fields.
    pub async fn mcp_peers(&self) -> Result<Vec<PeerView>, IntegrationError> {
        self.read(|services| {
            let document = mcp_document(services)?;
            let state = services.integrations.lock()?;
            let mut peers = Vec::with_capacity(document.len());
            for (name, value) in document {
                let config = decode_config(value)?;
                let peer = state.mcp.get(&name);
                let status = peer.map_or(PeerState::Stopped, |peer| peer.control.state());
                let discovered_tools = peer
                    .filter(|_| status == PeerState::Running)
                    .map(|peer| peer.discovered_tools.load(Ordering::Acquire))
                    .filter(|count| *count != UNLISTED);
                peers.push(PeerView {
                    name,
                    enabled: config.enabled,
                    state: status,
                    has_secrets: has_private_config(&config),
                    transport: Some(transport(&config)?),
                    discovered_tools,
                });
            }
            peers.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(peers)
        })
        .await
    }

    /// Persist an explicit write-only MCP edit and revoke old start confirmations.
    pub async fn save_mcp(&self, edit: McpEdit) -> Result<(), IntegrationError> {
        valid_name(&edit.name)?;
        self.write(move |services| {
            let mut document = mcp_document(services)?;
            let value = editable_peer(&mut document, &edit.name, edit.create_only)?;
            let object = value.as_object_mut().ok_or(IntegrationError::Storage)?;
            object.insert("enabled".into(), edit.enabled.into());
            object.insert(
                "transport".into(),
                match edit.transport {
                    McpTransport::Stdio => "stdio",
                    McpTransport::Http => "http",
                }
                .into(),
            );
            edit.command.apply(object, "command");
            edit.cwd.apply(object, "cwd");
            edit.url.apply(object, "url");
            edit.token.apply(object, "token");
            patch_lists(object, edit.args, edit.env)?;
            patch_private_map(object, "headers", edit.headers)?;
            let config: McpServerSettings =
                serde_json::from_value(value.clone()).map_err(|_| IntegrationError::Invalid)?;
            validate_mcp_target(&config)?;
            store_error(services.core.settings().save("settings/mcp", &document))?;
            services
                .integrations
                .invalidate(IntegrationKind::Mcp, &edit.name)
        })
        .await
    }

    /// Remove one saved MCP server and stop its current process, without affecting siblings.
    pub async fn remove_mcp(&self, name: &str) -> Result<(), IntegrationError> {
        let name = name.to_owned();
        self.write(move |services| {
            let mut document = mcp_document(services)?;
            document.remove(&name);
            store_error(services.core.settings().save("settings/mcp", &document))?;
            services
                .integrations
                .invalidate(IntegrationKind::Mcp, &name)
        })
        .await
    }

    /// Read ACP peer names without launching or returning registry launch fields.
    pub async fn acp_peers(&self) -> Result<Vec<PeerView>, IntegrationError> {
        self.read(|services| {
            let document = acp_document(services)?;
            let agents = document["agents"]
                .as_object()
                .ok_or(IntegrationError::Storage)?;
            let state = services.integrations.lock()?;
            let mut peers = Vec::new();
            for (name, value) in agents {
                if !value.is_object() {
                    continue;
                }
                let config = match acp_config(value.clone()) {
                    Ok(config) => config,
                    Err(IntegrationError::Invalid) => continue,
                    Err(error) => return Err(error),
                };
                let status = state
                    .acp
                    .values()
                    .find(|agent| {
                        agent.peer == *name && !agent.control.stop.load(Ordering::Acquire)
                    })
                    .map(|agent| agent.control.state())
                    .unwrap_or(PeerState::Stopped);
                peers.push(PeerView {
                    name: name.clone(),
                    enabled: config.enabled,
                    state: status,
                    has_secrets: has_private_config(&config),
                    transport: None,
                    discovered_tools: None,
                });
            }
            peers.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(peers)
        })
        .await
    }

    /// Save ACP launch details locally. Imported permission policies are never honored.
    pub async fn save_acp(&self, edit: AcpEdit) -> Result<(), IntegrationError> {
        valid_name(&edit.name)?;
        self.write(move |services| {
            let mut document = acp_document(services)?;
            let agents = document
                .get_mut("agents")
                .and_then(Value::as_object_mut)
                .ok_or(IntegrationError::Storage)?;
            let value = editable_peer(agents, &edit.name, edit.create_only)?;
            let object = value.as_object_mut().ok_or(IntegrationError::Storage)?;
            object.insert("enabled".into(), edit.enabled.into());
            object.insert("permissionPolicy".into(), "prompt".into());
            edit.command.apply(object, "command");
            edit.cwd.apply(object, "cwd");
            patch_lists(object, edit.args, edit.env)?;
            acp_config(value.clone())?;
            let bytes = serde_json::to_vec(&document).map_err(|_| IntegrationError::Storage)?;
            crate::atomic_write(&services.paths.data.join("acp.json"), &bytes)
                .map_err(|_| IntegrationError::Storage)?;
            services.core.settings().notify_changed("acp");
            services
                .integrations
                .invalidate(IntegrationKind::Acp, &edit.name)
        })
        .await
    }

    /// Remove a saved ACP peer and revoke its current and pending authority.
    pub async fn remove_acp(&self, name: &str) -> Result<(), IntegrationError> {
        let name = name.to_owned();
        self.write(move |services| {
            let mut document = acp_document(services)?;
            document
                .get_mut("agents")
                .and_then(Value::as_object_mut)
                .ok_or(IntegrationError::Storage)?
                .remove(&name);
            let bytes = serde_json::to_vec(&document).map_err(|_| IntegrationError::Storage)?;
            crate::atomic_write(&services.paths.data.join("acp.json"), &bytes)
                .map_err(|_| IntegrationError::Storage)?;
            services.core.settings().notify_changed("acp");
            services
                .integrations
                .invalidate(IntegrationKind::Acp, &name)
        })
        .await
    }

    /// Read the established, token-free Discord settings projection.
    pub async fn discord_settings(&self) -> Result<DiscordSettingsView, IntegrationError> {
        self.read(discord_view).await
    }

    /// Read preferences and the corresponding status from a single committed row.
    pub async fn discord_snapshot(
        &self,
    ) -> Result<(DiscordSettingsView, DiscordStatus), IntegrationError> {
        let status = self.discord_status().await?;
        Ok((status.base.clone(), status))
    }

    /// Save Discord settings without changing unspecified credentials or initiating connectivity.
    pub async fn save_discord(&self, edit: DiscordEdit) -> Result<(), IntegrationError> {
        self.commit_discord(None, edit).await.map(drop)
    }

    /// Commit only against the same profile and preferences the editor observed.
    /// The receipt identifies this commit even if another save precedes readback.
    pub async fn save_discord_if_current(
        &self,
        base: DiscordStatus,
        edit: DiscordEdit,
    ) -> Result<DiscordStatus, IntegrationError> {
        self.commit_discord(Some(base), edit).await
    }

    async fn commit_discord(
        &self,
        base: Option<DiscordStatus>,
        edit: DiscordEdit,
    ) -> Result<DiscordStatus, IntegrationError> {
        self.write(move |services| {
            let mut view = edit.settings;
            if !DiscordEdit::choices_valid(&view) {
                return Err(IntegrationError::Invalid);
            }
            // Validate before overlaying edits. A malformed stored field must
            // not be silently repaired (or a malformed credential overwritten).
            let mut document = discord_document(services)?;
            let stored: DiscordSettings = serde::Deserialize::deserialize(&document)
                .map_err(|_| IntegrationError::Storage)?;
            let current = stored.public_view();
            if let Some(base) = base {
                if base.base != current
                    || Some(base.revision) != services.integrations.lock()?.discord_revision
                {
                    return Err(IntegrationError::Stale);
                }
            }
            let row = document.as_object_mut().ok_or(IntegrationError::Storage)?;
            let mut changed = row.remove("hasToken").is_some();
            view.has_token = current.has_token;
            if view != current {
                // Only changed public fields belong in the stored row. A
                // partial record keeps both its omissions and its extensions.
                let before =
                    serde_json::to_value(current).map_err(|_| IntegrationError::Invalid)?;
                let Value::Object(fields) =
                    serde_json::to_value(&view).map_err(|_| IntegrationError::Invalid)?
                else {
                    return Err(IntegrationError::Invalid);
                };
                for (key, value) in fields {
                    if before.get(&key) != Some(&value) {
                        row.insert(key, value);
                    }
                }
                changed = true;
            }
            if !matches!(edit.token, SecretUpdate::Clear) || !stored.token.is_empty() {
                edit.token.apply(row, "token");
            }
            let token = row.get("token").and_then(Value::as_str).unwrap_or_default();
            if token != stored.token {
                // Only a nonblank Set or an explicit Clear changes the token.
                view.has_token = !token.is_empty();
                changed = true;
            }
            if changed {
                // Re-encoding an oversized opaque ID as a float can silently
                // change it, even when only the private token is being saved.
                if crate::models::ambiguous_number(&document) {
                    return Err(IntegrationError::Storage);
                }
                store_error(
                    services
                        .core
                        .settings()
                        .save(DiscordSettings::KEY, &document),
                )?;
                services.integrations.lock()?.discord_revision = None;
            }
            services
                .integrations
                .invalidate(IntegrationKind::Discord, "discord")?;
            DiscordStatus::for_settings(services, view)
        })
        .await
    }

    /// Report actual Discord availability without treating a persisted flag as a connection.
    pub async fn discord_status(&self) -> Result<DiscordStatus, IntegrationError> {
        // Serialize the read with commits so a projection cannot receive the
        // revision of a different row, including a private-only rotation.
        self.write(|services| DiscordStatus::for_settings(services, discord_view(services)?))
            .await
    }

    /// Consume explicit confirmation and report that no Discord engine is compiled.
    pub async fn discord_start(&self, consent: StartConsent) -> Result<(), IntegrationError> {
        let permit = self.acquire()?;
        permit
            .integrations
            .consume(consent, IntegrationKind::Discord, "discord")?;
        Err(IntegrationError::Unavailable)
    }

    /// Revoke pending Discord confirmations; no connection is fabricated.
    pub async fn discord_stop(&self) -> Result<(), IntegrationError> {
        self.acquire()?
            .integrations
            .invalidate(IntegrationKind::Discord, "discord")
    }
}

fn has_private_config(config: &McpServerSettings) -> bool {
    !config.command.is_empty()
        || !config.cwd.is_empty()
        || !config.url.is_empty()
        || !config.token.is_empty()
        || !config.args.is_empty()
        || !config.env.is_empty()
        || !config.headers.is_empty()
}

#[derive(Default)]
struct Sensitive(Vec<String>);

impl Sensitive {
    fn from_config(config: &McpServerSettings) -> Self {
        let mut values = vec![
            config.command.clone(),
            config.cwd.clone(),
            config.url.clone(),
            config.token.clone(),
        ];
        values.extend(config.env.values().cloned());
        for header in config.headers.values() {
            values.push(header.clone());
            if let Some(token) = header
                .strip_prefix("Bearer ")
                .or_else(|| header.strip_prefix("bearer "))
            {
                values.push(token.into());
            }
        }
        for arg in &config.args {
            values.push(arg.clone());
            values.extend(arg.split_whitespace().map(str::to_owned));
            if let Some((_, value)) = arg.split_once('=') {
                values.push(value.into());
            }
        }
        if let Ok(url) = reqwest::Url::parse(&config.url) {
            values.push(url.username().into());
            if let Some(password) = url.password() {
                values.push(password.into());
            }
            values.extend(url.query_pairs().map(|(_, value)| value.into_owned()));
        }
        values.retain(|value| !value.is_empty());
        values.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        values.dedup();
        Self(values)
    }

    fn scrub(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for private in &self.0 {
            if text.contains(private.as_str()) {
                text = text.replace(private.as_str(), "[private]");
            }
        }
        text
    }

    fn scrub_with(&self, text: &str, additional: &str) -> String {
        // Match the original input, not a previously replaced string: private
        // values and the extra protocol identifier can partially overlap.
        let mut ranges = Vec::new();
        for needle in self
            .0
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(additional))
            .filter(|needle| !needle.is_empty())
        {
            let step = needle.chars().next().unwrap().len_utf8();
            let mut offset = 0;
            while let Some(start) = text[offset..].find(needle) {
                let start = offset + start;
                ranges.push((start, start + needle.len()));
                // Include self-overlapping matches as well as distinct needles.
                offset = start + step;
            }
        }
        if ranges.is_empty() {
            return text.to_owned();
        }
        ranges.sort_unstable();
        let mut merged = 0;
        for index in 0..ranges.len() {
            let (start, end) = ranges[index];
            if merged > 0 && start <= ranges[merged - 1].1 {
                ranges[merged - 1].1 = ranges[merged - 1].1.max(end);
            } else {
                ranges[merged] = (start, end);
                merged += 1;
            }
        }
        let mut output = String::with_capacity(text.len());
        let mut cursor = 0;
        for &(start, end) in &ranges[..merged] {
            output.push_str(&text[cursor..start]);
            output.push_str("[private]");
            cursor = end;
        }
        output.push_str(&text[cursor..]);
        output
    }

    fn scrub_json(&self, value: &mut Value) {
        match value {
            Value::String(text) => {
                if self.0.iter().any(|private| text.contains(private.as_str())) {
                    *text = self.scrub(text);
                }
            }
            Value::Array(values) => {
                for value in values {
                    self.scrub_json(value);
                }
            }
            Value::Object(object) => {
                for (key, mut value) in std::mem::take(object) {
                    self.scrub_json(&mut value);
                    object.insert(self.scrub(&key), value);
                }
            }
            _ => {}
        }
    }
}

impl Drop for Sensitive {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

struct Control {
    stop: Arc<AtomicBool>,
    ready: AtomicBool,
    cancel: Arc<AtomicBool>,
    done: watch::Sender<bool>,
}

impl Control {
    fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            ready: AtomicBool::new(false),
            cancel: Arc::new(AtomicBool::new(false)),
            done: watch::channel(false).0,
        }
    }
    fn state(&self) -> PeerState {
        if self.stop.load(Ordering::Acquire) || *self.done.borrow() {
            PeerState::Stopped
        } else if self.ready.load(Ordering::Acquire) {
            PeerState::Running
        } else {
            PeerState::Starting
        }
    }
    fn complete(&self) {
        self.stop.store(true, Ordering::Release);
        self.done.send_replace(true);
    }
    async fn wait(&self) {
        let mut done = self.done.subscribe();
        while !*done.borrow_and_update() {
            if done.changed().await.is_err() {
                break;
            }
        }
    }
}

// No in-memory tool collection can have this many entries. Zero is a
// successful empty discovery, not an unknown count.
const UNLISTED: usize = usize::MAX;

struct McpHandle {
    control: Arc<Control>,
    commands: mpsc::SyncSender<McpCommand>,
    discovered_tools: AtomicUsize,
}
struct AgentHandle {
    control: Arc<Control>,
    id: String,
    peer: String,
    busy: AtomicBool,
    commands: mpsc::SyncSender<AgentCommand>,
    permissions: Mutex<PermissionInbox>,
    private: Sensitive,
}

struct PendingPermission {
    local_session: String,
    request: anima_acp::PermissionRequest,
    created: Instant,
}

impl PendingPermission {
    fn can_allow_once(&self) -> bool {
        // The ACP client selects the first matching option, not the first valid id.
        self.request
            .options
            .iter()
            .find(|option| option.kind == "allow_once")
            .is_some_and(|option| !option.option_id.trim().is_empty())
    }

    fn title(&self) -> &str {
        ["title", "name"]
            .into_iter()
            .find_map(|field| {
                self.request
                    .tool_call
                    .get(field)?
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
            })
            .unwrap_or("Tool call")
    }
}

#[derive(Default)]
struct PermissionInbox {
    pending: BTreeMap<String, PendingPermission>,
}

impl PermissionInbox {
    fn insert(
        &mut self,
        session: &str,
        request: anima_acp::PermissionRequest,
        now: Instant,
    ) -> String {
        if let Some((id, _)) = self.pending.iter().find(|(_, pending)| {
            pending.local_session == session && pending.request.request_id == request.request_id
        }) {
            return id.clone();
        }
        let id = uuid::Uuid::new_v4().to_string();
        self.pending.insert(
            id.clone(),
            PendingPermission {
                local_session: session.into(),
                request,
                created: now,
            },
        );
        id
    }

    fn views(&self, private: &Sensitive) -> Vec<PermissionView> {
        self.pending
            .iter()
            .map(|(id, pending)| PermissionView {
                id: id.clone(),
                session_id: pending.local_session.clone(),
                tool: private.scrub(pending.title()),
                can_allow_once: pending.can_allow_once(),
            })
            .collect()
    }

    fn resolve(
        &mut self,
        id: &str,
        decision: PermissionDecision,
        now: Instant,
    ) -> Result<(String, anima_acp::PromptDecision), IntegrationError> {
        let pending = self.pending.get(id).ok_or(IntegrationError::Expired)?;
        // Only expire() may remove a timed-out request: the worker needs its
        // original id to send a rejection and unblock the external agent.
        if now.duration_since(pending.created) >= PERMISSION_TTL {
            return Err(IntegrationError::Expired);
        }
        if decision == PermissionDecision::AllowOnce && !pending.can_allow_once() {
            return Err(IntegrationError::Invalid);
        }
        let pending = self.pending.remove(id).ok_or(IntegrationError::Expired)?;
        Ok((
            pending.request.request_id,
            match decision {
                PermissionDecision::AllowOnce => anima_acp::PromptDecision::AllowOnce,
                PermissionDecision::Reject => anima_acp::PromptDecision::Reject,
            },
        ))
    }

    fn expire(&mut self, now: Instant) -> Vec<String> {
        let mut expired = Vec::new();
        self.pending.retain(|_, pending| {
            if now.duration_since(pending.created) >= PERMISSION_TTL {
                expired.push(pending.request.request_id.clone());
                false
            } else {
                true
            }
        });
        expired
    }
}

struct Completion(Arc<Control>, Weak<Mutex<IntegrationState>>);
impl Drop for Completion {
    fn drop(&mut self) {
        if let Some(state) = self.1.upgrade() {
            if let Ok(mut state) = state.lock() {
                state
                    .mcp
                    .retain(|_, peer| !Arc::ptr_eq(&peer.control, &self.0));
                state
                    .probes
                    .retain(|(_, control)| !Arc::ptr_eq(control, &self.0));
                state
                    .acp
                    .retain(|_, agent| !Arc::ptr_eq(&agent.control, &self.0));
            }
        }
        self.0.complete();
    }
}

struct StartWatch(Arc<Control>, bool);
impl Drop for StartWatch {
    fn drop(&mut self) {
        if !self.1 {
            self.0.stop.store(true, Ordering::Release);
        }
    }
}

type Reply<T> = oneshot::Sender<Result<T, IntegrationError>>;
enum McpCommand {
    Tools(Reply<Vec<McpToolView>>),
    Call {
        tool: String,
        arguments: Value,
        reply: Reply<McpCallView>,
    },
}

enum SessionSetting {
    Mode(String),
    Config {
        config_id: String,
        value: SessionConfigValue,
    },
}

impl SessionSetting {
    fn request(
        &self,
        client: &anima_acp::AcpAgentClient,
        remote: &str,
    ) -> Result<(), anima_acp::AcpError> {
        match self {
            Self::Mode(mode) => client.set_mode(remote, mode),
            Self::Config { config_id, value } => client
                .set_config_option(remote, config_id, value)
                .map(|_| ()),
        }
    }
}

fn trim_setting_text(value: &mut String) -> Result<(), IntegrationError> {
    value.truncate(value.trim_end().len());
    let leading = value.len() - value.trim_start().len();
    if leading != 0 {
        drop(value.drain(..leading));
    }
    if value.is_empty() {
        return Err(IntegrationError::Invalid);
    }
    Ok(())
}

enum AgentCommand {
    Prompt {
        text: String,
        reply: Reply<String>,
    },
    Answer {
        id: String,
        decision: PermissionDecision,
        reply: Reply<()>,
    },
    Close(Reply<AcpCloseOutcome>),
    SetSetting {
        setting: SessionSetting,
        reply: Reply<()>,
    },
}

enum LifecycleCompletion {
    Close(
        Reply<AcpCloseOutcome>,
        Result<AcpCloseOutcome, IntegrationError>,
    ),
    Setting(Reply<()>, Result<(), IntegrationError>),
}

// Return ownership before initialize: HTTP may acquire a session even when its
// handshake fails, so every caller must close the owned client on that path.
fn open_mcp(
    config: &McpServerSettings,
    stop: &Arc<AtomicBool>,
) -> Result<McpClient, IntegrationError> {
    match transport(config)? {
        McpTransport::Stdio => {
            #[cfg(any(target_os = "android", target_os = "ios"))]
            {
                Err(IntegrationError::Unavailable)
            }
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                let args: Vec<&str> = config.args.iter().map(String::as_str).collect();
                let env: Vec<_> = config
                    .env
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                let cwd = (!config.cwd.is_empty()).then(|| Path::new(&config.cwd));
                let mut client = anima_mcp::McpStdioClient::spawn_with_cwd(
                    &config.command,
                    &args,
                    Some(&env),
                    cwd,
                )
                .map_err(mcp_failure)?;
                client.set_stop_signal(Arc::clone(stop));
                Ok(McpClient::Stdio(client))
            }
        }
        McpTransport::Http => {
            let headers: Vec<_> = config
                .headers
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let token = (!config.token.is_empty()).then_some(config.token.as_str());
            let client = anima_mcp::McpHttpClient::connect_with_auth_and_headers(
                &config.url,
                token,
                Some(&headers),
            )
            .map_err(mcp_failure)?;
            Ok(McpClient::Http(client))
        }
    }
}

fn mcp_failure(error: anima_mcp::McpError) -> IntegrationError {
    match error {
        anima_mcp::McpError::Timeout { .. } => IntegrationError::Expired,
        anima_mcp::McpError::Unsupported { .. } => IntegrationError::Unavailable,
        _ => IntegrationError::Failed,
    }
}

fn acp_failure(error: anima_acp::AcpError) -> IntegrationError {
    match error {
        anima_acp::AcpError::Timeout { .. } | anima_acp::AcpError::UnknownPermissionRequest(_) => {
            IntegrationError::Expired
        }
        anima_acp::AcpError::Unsupported { .. } => IntegrationError::Unavailable,
        anima_acp::AcpError::SessionNotFound(_) => IntegrationError::NotFound,
        anima_acp::AcpError::PromptInProgress(_) => IntegrationError::Busy,
        _ => IntegrationError::Failed,
    }
}

fn enqueue<T>(sender: &mpsc::SyncSender<T>, value: T) -> Result<(), IntegrationError> {
    sender.try_send(value).map_err(|error| match error {
        mpsc::TrySendError::Full(_) => IntegrationError::Busy,
        mpsc::TrySendError::Disconnected(_) => IntegrationError::NotFound,
    })
}

async fn receive<T>(
    receiver: oneshot::Receiver<Result<T, IntegrationError>>,
) -> Result<T, IntegrationError> {
    receiver.await.map_err(|_| IntegrationError::Failed)?
}

impl RuntimeHandle {
    /// Read the public directory without changing peers or granting authority.
    /// Dropping the waiter discards its receipt, not the blocking HTTP request:
    /// admission and profile lifetime remain held until bounded work completes.
    pub async fn mcp_registry(&self) -> Result<Vec<anima_mcp::RegistryEntry>, IntegrationError> {
        let permit = self.acquire()?;
        permit
            .integrations
            .registry_pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| IntegrationError::Busy)?;
        let pending = RegistryRequest(Arc::clone(&permit.integrations.registry_pending));
        permit
            .integrations
            .registry_source
            .get_or_init(McpRegistrySource::default);
        tokio::task::spawn_blocking(move || {
            let _pending = pending;
            let source = permit
                .integrations
                .registry_source
                .get_or_init(McpRegistrySource::default);
            anima_mcp::list_registry_servers(&source.endpoint, "", 50).map_err(mcp_failure)
        })
        .await
        .map_err(|_| IntegrationError::Runtime(RuntimeError::Worker))?
    }

    /// Test a saved peer with fresh local approval, without starting a persistent
    /// session or admitting any discovered tools. Dropping this future revokes
    /// the temporary worker; profile shutdown still waits for its actual cleanup.
    pub async fn mcp_test(
        &self,
        name: &str,
        consent: StartConsent,
    ) -> Result<usize, IntegrationError> {
        let permit = self.acquire()?;
        let name = name.to_owned();
        let control = Arc::new(Control::new());
        let _watch = StartWatch(Arc::clone(&control), false);
        let (reply, receiver) = oneshot::channel();
        tokio::task::spawn_blocking(move || {
            let completion = Completion(
                Arc::clone(&control),
                Arc::downgrade(&permit.integrations.state),
            );
            let result = (|| {
                let config = {
                    let _write = permit
                        .write_gate
                        .lock()
                        .map_err(|_| IntegrationError::Runtime(RuntimeError::Worker))?;
                    permit
                        .integrations
                        .check(&consent, IntegrationKind::Mcp, &name)?;
                    if control.stop.load(Ordering::Acquire) || reply.is_closed() {
                        return Err(IntegrationError::Expired);
                    }
                    let config = decode_config(
                        mcp_document(&permit)?
                            .get(&name)
                            .cloned()
                            .ok_or(IntegrationError::NotFound)?,
                    )?;
                    validate_mcp_target(&config)?;
                    let mut state = permit.integrations.lock()?;
                    permit
                        .integrations
                        .validate(&consent, IntegrationKind::Mcp, &name, &state)?;
                    state.probes.push((name.clone(), Arc::clone(&control)));
                    config
                };
                let deadline = Instant::now() + Duration::from_secs(10);
                let client = open_mcp(&config, &control.stop)?;
                let count = client
                    .probe(|_| {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        if control.stop.load(Ordering::Acquire)
                            || reply.is_closed()
                            || remaining.is_zero()
                        {
                            return Err(anima_mcp::McpError::Timeout {
                                method: "connection test".into(),
                                timeout: Duration::from_secs(10),
                            });
                        }
                        Ok(remaining.min(Duration::from_secs(3)))
                    })
                    .map_err(|error| {
                        if control.stop.load(Ordering::Acquire) || reply.is_closed() {
                            IntegrationError::Expired
                        } else {
                            mcp_failure(error.source)
                        }
                    })?;
                // Recheck after bounded cleanup too: an edit/cancel during DELETE
                // cannot publish a successful result for an obsolete target.
                let _write = permit
                    .write_gate
                    .lock()
                    .map_err(|_| IntegrationError::Runtime(RuntimeError::Worker))?;
                permit
                    .integrations
                    .check(&consent, IntegrationKind::Mcp, &name)?;
                if control.stop.load(Ordering::Acquire) || reply.is_closed() {
                    return Err(IntegrationError::Expired);
                }
                Ok(count)
            })();
            drop(completion);
            let _ = reply.send(result);
        });
        receive(receiver).await
    }
}

impl RuntimeHandle {
    /// Start exactly one saved MCP peer after consuming fresh local confirmation.
    /// The operation owns the child until stop, exit, or profile shutdown.
    pub async fn mcp_start(
        &self,
        name: &str,
        consent: StartConsent,
    ) -> Result<(), IntegrationError> {
        let permit = self.acquire()?;
        let name = name.to_owned();
        let control = Arc::new(Control::new());
        let mut watch = StartWatch(Arc::clone(&control), false);
        let (ready, receiver) = oneshot::channel();
        let (commands, source) = mpsc::sync_channel(8);
        let peer = Arc::new(McpHandle {
            control: Arc::clone(&control),
            commands,
            discovered_tools: AtomicUsize::new(UNLISTED),
        });
        tokio::task::spawn_blocking(move || {
            let _completion = Completion(control, Arc::downgrade(&permit.integrations.state));
            let setup = (|| {
                let _write = permit
                    .write_gate
                    .lock()
                    .map_err(|_| IntegrationError::Runtime(RuntimeError::Worker))?;
                permit
                    .integrations
                    .check(&consent, IntegrationKind::Mcp, &name)?;
                let document = mcp_document(&permit)?;
                let config = decode_config(
                    document
                        .get(&name)
                        .cloned()
                        .ok_or(IntegrationError::NotFound)?,
                )?;
                if !config.enabled {
                    return Err(IntegrationError::Disabled);
                }
                validate_mcp_target(&config)?;
                let mut state = permit.integrations.lock()?;
                permit
                    .integrations
                    .validate(&consent, IntegrationKind::Mcp, &name, &state)?;
                if state
                    .mcp
                    .get(&name)
                    .is_some_and(|existing| !*existing.control.done.borrow())
                {
                    return Err(IntegrationError::Busy);
                }
                state.mcp.insert(name, Arc::clone(&peer));
                Ok(config)
            })();
            match setup {
                Ok(config) => run_mcp(peer, source, config, ready),
                Err(error) => {
                    let _ = ready.send(Err(error));
                }
            }
        });
        let result = receive(receiver).await;
        watch.1 = result.is_ok();
        result
    }

    /// Stop one peer and await actual client teardown, revoking unconsumed confirmations.
    pub async fn mcp_stop(&self, name: &str) -> Result<(), IntegrationError> {
        let permit = self.acquire()?;
        permit.integrations.invalidate(IntegrationKind::Mcp, name)?;
        let peer = permit.integrations.lock()?.mcp.get(name).cloned();
        if let Some(peer) = peer {
            peer.control.wait().await;
        }
        Ok(())
    }

    /// Discover tools only on an explicitly started peer; never launches from settings.
    pub async fn mcp_tools(&self, name: &str) -> Result<Vec<McpToolView>, IntegrationError> {
        let permit = self.acquire()?;
        let peer = permit
            .integrations
            .lock()?
            .mcp
            .get(name)
            .cloned()
            .ok_or(IntegrationError::NotFound)?;
        if peer.control.state() != PeerState::Running {
            return Err(IntegrationError::NotFound);
        }
        let (reply, receiver) = oneshot::channel();
        enqueue(&peer.commands, McpCommand::Tools(reply))?;
        receive(receiver).await
    }

    /// Invoke a tool previously discovered on this running peer, from a local user action.
    /// This method is not registered as a model tool and cannot grant start authority.
    pub async fn mcp_call(
        &self,
        name: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<McpCallView, IntegrationError> {
        if tool.trim().is_empty() || !arguments.is_object() {
            return Err(IntegrationError::Invalid);
        }
        let permit = self.acquire()?;
        let peer = permit
            .integrations
            .lock()?
            .mcp
            .get(name)
            .cloned()
            .ok_or(IntegrationError::NotFound)?;
        if peer.control.state() != PeerState::Running {
            return Err(IntegrationError::NotFound);
        }
        let (reply, receiver) = oneshot::channel();
        enqueue(
            &peer.commands,
            McpCommand::Call {
                tool: tool.into(),
                arguments,
                reply,
            },
        )?;
        receive(receiver).await
    }

    /// Start an external ACP agent with human approval policy after local confirmation.
    pub async fn acp_start(
        &self,
        name: &str,
        consent: StartConsent,
    ) -> Result<AcpSessionView, IntegrationError> {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let permit = self.acquire()?;
            permit
                .integrations
                .consume(consent, IntegrationKind::Acp, name)?;
            return Err(IntegrationError::Unavailable);
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let permit = self.acquire()?;
            let name = name.to_owned();
            let control = Arc::new(Control::new());
            let mut watch = StartWatch(Arc::clone(&control), false);
            let (ready, receiver) = oneshot::channel();
            tokio::task::spawn_blocking(move || {
                let _completion = Completion(
                    Arc::clone(&control),
                    Arc::downgrade(&permit.integrations.state),
                );
                let setup = (|| {
                    let _write = permit
                        .write_gate
                        .lock()
                        .map_err(|_| IntegrationError::Runtime(RuntimeError::Worker))?;
                    permit
                        .integrations
                        .check(&consent, IntegrationKind::Acp, &name)?;
                    let document = acp_document(&permit)?;
                    let config = acp_config(
                        document["agents"]
                            .get(&name)
                            .cloned()
                            .ok_or(IntegrationError::NotFound)?,
                    )?;
                    if !config.enabled {
                        return Err(IntegrationError::Disabled);
                    }
                    let mut state = permit.integrations.lock()?;
                    permit
                        .integrations
                        .validate(&consent, IntegrationKind::Acp, &name, &state)?;
                    if state
                        .acp
                        .values()
                        .any(|existing| existing.peer == name && !*existing.control.done.borrow())
                    {
                        return Err(IntegrationError::Busy);
                    }
                    let id = uuid::Uuid::new_v4().to_string();
                    let (commands, source) = mpsc::sync_channel(8);
                    let agent = Arc::new(AgentHandle {
                        control: Arc::clone(&control),
                        id: id.clone(),
                        peer: name,
                        busy: AtomicBool::new(false),
                        commands,
                        permissions: Mutex::new(PermissionInbox::default()),
                        private: Sensitive::from_config(&config),
                    });
                    state.acp.insert(id, Arc::clone(&agent));
                    Ok((config, agent, source))
                })();
                let closed = match setup {
                    Ok((config, agent, source)) => run_acp(
                        agent,
                        source,
                        config,
                        ready,
                        &permit.integrations.state,
                        anima_acp::DEFAULT_REQUEST_TIMEOUT,
                    ),
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        None
                    }
                };
                complete_acp(closed, _completion);
            });
            let result = receive(receiver).await;
            watch.1 = result.is_ok();
            result
        }
    }

    /// Read only live, profile-owned ACP session handles, never agent process details.
    pub async fn acp_sessions(&self) -> Result<Vec<AcpSessionView>, IntegrationError> {
        let permit = self.acquire()?;
        let state = permit.integrations.lock()?;
        let mut sessions: Vec<_> = state
            .acp
            .values()
            .filter(|agent| agent.control.state() == PeerState::Running)
            .map(|agent| agent.view())
            .collect();
        sessions.sort_by(|a, b| a.peer.cmp(&b.peer).then(a.id.cmp(&b.id)));
        Ok(sessions)
    }

    /// Send one prompt to an existing session, preserving its approval queue and deadline.
    /// A stale handle never respawns an agent or changes its permission policy.
    pub async fn acp_prompt(&self, id: &str, text: String) -> Result<String, IntegrationError> {
        if text.trim().is_empty() {
            return Err(IntegrationError::Invalid);
        }
        let permit = self.acquire()?;
        let (reply, receiver) = oneshot::channel();
        {
            // Admission and cancel must agree on which prompt owns the signal.
            let state = permit.integrations.lock()?;
            let agent = state.acp.get(id).ok_or(IntegrationError::NotFound)?;
            if agent.control.state() != PeerState::Running {
                return Err(IntegrationError::NotFound);
            }
            if agent.busy.swap(true, Ordering::AcqRel) {
                return Err(IntegrationError::Busy);
            }
            agent.control.cancel.store(false, Ordering::Release);
            if let Err(error) = enqueue(&agent.commands, AgentCommand::Prompt { text, reply }) {
                agent.busy.store(false, Ordering::Release);
                return Err(error);
            }
        }
        receive(receiver).await
    }

    /// Cancel the current prompt. Reuse is safe only after its terminal response;
    /// a peer which ignores cancellation is stopped instead.
    pub async fn acp_cancel(&self, id: &str) -> Result<(), IntegrationError> {
        let permit = self.acquire()?;
        let state = permit.integrations.lock()?;
        let agent = state.acp.get(id).ok_or(IntegrationError::NotFound)?;
        if agent.control.state() != PeerState::Running {
            return Err(IntegrationError::NotFound);
        }
        if agent.busy.load(Ordering::Acquire) {
            agent.control.cancel.store(true, Ordering::Release);
        }
        Ok(())
    }

    /// Ask an existing agent to close its session, without deleting its history.
    ///
    /// Refusal preserves the same handle and approval policy. An acknowledged
    /// close or uncertain transport outcome retires the owned child. Dropping
    /// this waiter skips an unsent request; a dispatched RPC still drains under
    /// the worker's profile permit. Force stop and shutdown bypass this queue.
    pub async fn acp_close_session(&self, id: &str) -> Result<AcpCloseOutcome, IntegrationError> {
        let permit = self.acquire()?;
        let (reply, receiver) = oneshot::channel();
        {
            let state = permit.integrations.lock()?;
            let agent = state.acp.get(id).ok_or(IntegrationError::NotFound)?;
            if agent.control.state() != PeerState::Running {
                return Err(IntegrationError::NotFound);
            }
            if agent.busy.swap(true, Ordering::AcqRel) {
                return Err(IntegrationError::Busy);
            }
            // A previous cancelled prompt can have drained successfully. This
            // admission owns a new operation, not that prompt's cancel signal.
            agent.control.cancel.store(false, Ordering::Release);
            if let Err(error) = enqueue(&agent.commands, AgentCommand::Close(reply)) {
                agent.busy.store(false, Ordering::Release);
                return Err(error);
            }
        }
        receive(receiver).await
    }

    /// Ask an existing session to change mode. Success acknowledges the RPC only;
    /// it is not a current-mode snapshot or a grant of tool permissions.
    /// An abandoned dispatched request drains while the session remains busy.
    pub async fn acp_set_mode(
        &self,
        id: &str,
        mut mode_id: String,
    ) -> Result<(), IntegrationError> {
        trim_setting_text(&mut mode_id)?;
        self.acp_set_setting(id, SessionSetting::Mode(mode_id))
            .await
    }

    /// Change one option on an existing session using the domain's typed value union.
    /// Success acknowledges the RPC only; returned configuration is not a trusted
    /// snapshot or a permission grant. Abandoned dispatched work drains while busy.
    pub async fn acp_set_config_option(
        &self,
        id: &str,
        mut config_id: String,
        mut value: SessionConfigValue,
    ) -> Result<(), IntegrationError> {
        trim_setting_text(&mut config_id)?;
        if let SessionConfigValue::ValueId(value) = &mut value {
            trim_setting_text(value)?;
        }
        self.acp_set_setting(id, SessionSetting::Config { config_id, value })
            .await
    }

    async fn acp_set_setting(
        &self,
        id: &str,
        setting: SessionSetting,
    ) -> Result<(), IntegrationError> {
        let permit = self.acquire()?;
        let (reply, receiver) = oneshot::channel();
        {
            let state = permit.integrations.lock()?;
            let agent = state.acp.get(id).ok_or(IntegrationError::NotFound)?;
            if agent.control.state() != PeerState::Running {
                return Err(IntegrationError::NotFound);
            }
            if agent.busy.swap(true, Ordering::AcqRel) {
                return Err(IntegrationError::Busy);
            }
            agent.control.cancel.store(false, Ordering::Release);
            if let Err(error) =
                enqueue(&agent.commands, AgentCommand::SetSetting { setting, reply })
            {
                agent.busy.store(false, Ordering::Release);
                return Err(error);
            }
        }
        receive(receiver).await
    }

    /// Stop the external agent and wait until its child and reader are released.
    pub async fn acp_stop(&self, id: &str) -> Result<(), IntegrationError> {
        let permit = self.acquire()?;
        let agent = permit
            .integrations
            .lock()?
            .acp
            .get(id)
            .cloned()
            .ok_or(IntegrationError::NotFound)?;
        permit
            .integrations
            .invalidate(IntegrationKind::Acp, &agent.peer)?;
        agent.control.wait().await;
        Ok(())
    }

    /// Snapshot the one-time approval queue without exposing raw peer payloads or credentials.
    pub async fn acp_permissions(&self) -> Result<Vec<PermissionView>, IntegrationError> {
        let permit = self.acquire()?;
        let state = permit.integrations.lock()?;
        let mut permissions = Vec::new();
        for agent in state.acp.values().filter(|agent| {
            agent.control.state() == PeerState::Running
                && !agent.control.cancel.load(Ordering::Acquire)
        }) {
            permissions.extend(
                agent
                    .permissions
                    .lock()
                    .map_err(|_| IntegrationError::Runtime(RuntimeError::Worker))?
                    .views(&agent.private),
            );
        }
        Ok(permissions)
    }

    /// Resolve one exact request once. No decision can approve a different session or peer.
    pub async fn acp_answer(
        &self,
        id: &str,
        decision: PermissionDecision,
    ) -> Result<(), IntegrationError> {
        let permit = self.acquire()?;
        let agent = {
            let state = permit.integrations.lock()?;
            let mut found = None;
            for agent in state.acp.values() {
                if agent
                    .permissions
                    .lock()
                    .map_err(|_| IntegrationError::Runtime(RuntimeError::Worker))?
                    .pending
                    .contains_key(id)
                {
                    found = Some(Arc::clone(agent));
                    break;
                }
            }
            found.ok_or(IntegrationError::Expired)?
        };
        let (reply, receiver) = oneshot::channel();
        enqueue(
            &agent.commands,
            AgentCommand::Answer {
                id: id.into(),
                decision,
                reply,
            },
        )?;
        receive(receiver).await
    }
}

fn run_mcp(
    peer: Arc<McpHandle>,
    source: mpsc::Receiver<McpCommand>,
    config: McpServerSettings,
    ready: Reply<()>,
) {
    if peer.control.stop.load(Ordering::Acquire) || ready.is_closed() {
        return;
    }
    let private = Sensitive::from_config(&config);
    let mut client = match open_mcp(&config, &peer.control.stop) {
        Ok(client) => client,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    if peer.control.stop.load(Ordering::Acquire) || ready.is_closed() {
        client.close();
        return;
    }
    if let Err(error) = client.initialize() {
        client.close();
        let _ = ready.send(Err(mcp_failure(error)));
        return;
    }
    if peer.control.stop.load(Ordering::Acquire) || ready.is_closed() {
        client.close();
        return;
    }
    peer.control.ready.store(true, Ordering::Release);
    if ready.send(Ok(())).is_err() {
        client.close();
        return;
    }
    let mut tools = HashMap::new();
    while !peer.control.stop.load(Ordering::Acquire) && !client.is_closed() {
        let command = match source.recv_timeout(POLL) {
            Ok(command) => command,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        };
        if peer.control.stop.load(Ordering::Acquire) {
            match command {
                McpCommand::Tools(reply) => {
                    let _ = reply.send(Err(IntegrationError::Expired));
                }
                McpCommand::Call { reply, .. } => {
                    let _ = reply.send(Err(IntegrationError::Expired));
                }
            }
            break;
        }
        match command {
            McpCommand::Tools(reply) => {
                if reply.is_closed() {
                    continue;
                }
                peer.discovered_tools.store(UNLISTED, Ordering::Release);
                tools.clear();
                let result = client.tools_list().map_err(mcp_failure).map(|descriptors| {
                    let mut views = Vec::with_capacity(descriptors.len());
                    for descriptor in descriptors {
                        let name = private.scrub(&descriptor.name);
                        if name.trim().is_empty() || tools.contains_key(&name) {
                            continue;
                        }
                        tools.insert(name.clone(), descriptor.name);
                        views.push(McpToolView {
                            name,
                            description: private
                                .scrub(descriptor.description.as_deref().unwrap_or("")),
                        });
                    }
                    views
                });
                let result = if peer.control.stop.load(Ordering::Acquire) {
                    Err(IntegrationError::Expired)
                } else {
                    if result.is_ok() {
                        peer.discovered_tools.store(tools.len(), Ordering::Release);
                    }
                    result
                };
                let teardown = matches!(
                    &result,
                    Err(IntegrationError::Expired | IntegrationError::Failed)
                );
                let _ = reply.send(result);
                if teardown {
                    break;
                }
            }
            McpCommand::Call {
                tool,
                arguments,
                reply,
            } => {
                if reply.is_closed() {
                    continue;
                }
                let result = tools
                    .get(&tool)
                    .ok_or(IntegrationError::Invalid)
                    .and_then(|raw| client.tools_call(raw, arguments).map_err(mcp_failure))
                    .map(|result| {
                        let content_items = result.content.len();
                        let mut text = result.text();
                        if let Some(mut structured) = result.structured_content {
                            private.scrub_json(&mut structured);
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(&structured.to_string());
                        }
                        McpCallView {
                            text: private.scrub(&text),
                            content_items,
                            is_error: result.is_error,
                        }
                    });
                let result = if peer.control.stop.load(Ordering::Acquire) {
                    Err(IntegrationError::Expired)
                } else {
                    result
                };
                let teardown = matches!(
                    &result,
                    Err(IntegrationError::Expired | IntegrationError::Failed)
                );
                let _ = reply.send(result);
                if teardown {
                    break;
                }
            }
        }
    }
    client.close();
}

impl AgentHandle {
    fn view(&self) -> AcpSessionView {
        AcpSessionView {
            id: self.id.clone(),
            peer: self.peer.clone(),
            busy: self.busy.load(Ordering::Acquire),
        }
    }
    fn clear_permissions(&self) {
        if let Ok(mut queue) = self.permissions.lock() {
            queue.pending.clear();
        }
    }
    fn answer(
        &self,
        client: &anima_acp::AcpAgentClient,
        id: &str,
        decision: PermissionDecision,
    ) -> Result<(), IntegrationError> {
        if self.control.stop.load(Ordering::Acquire) || self.control.cancel.load(Ordering::Acquire)
        {
            return Err(IntegrationError::Expired);
        }
        let (raw, decision) = self
            .permissions
            .lock()
            .map_err(|_| IntegrationError::Runtime(RuntimeError::Worker))?
            .resolve(id, decision, Instant::now())?;
        client.answer_permission(&raw, decision).map_err(|error| {
            // A response-write timeout is failed delivery, not permission expiry.
            match error {
                anima_acp::AcpError::Timeout { .. } => IntegrationError::Failed,
                other => acp_failure(other),
            }
        })
    }
    fn drain_permissions(&self, client: &anima_acp::AcpAgentClient, accepting: Option<&str>) {
        let requests = client.permission_requests();
        if let Ok(source) = requests.lock() {
            // Bound one pass by the channel capacity even if the peer floods it.
            for request in source.try_iter().take(8) {
                if accepting == Some(request.session_id.as_str())
                    && !self.control.cancel.load(Ordering::Acquire)
                {
                    if let Ok(mut queue) = self.permissions.lock() {
                        if queue.pending.len() < 8 {
                            queue.insert(&self.id, request, Instant::now());
                            continue;
                        }
                    }
                }
                let _ = client
                    .answer_permission(&request.request_id, anima_acp::PromptDecision::Reject);
            }
        }
        let expired = self
            .permissions
            .lock()
            .map(|mut queue| queue.expire(Instant::now()))
            .unwrap_or_default();
        for raw in expired {
            let _ = client.answer_permission(&raw, anima_acp::PromptDecision::Reject);
        }
    }
}

fn complete_acp(closed: Option<LifecycleCompletion>, completion: Completion) {
    // All retiring lifecycle receipts follow child teardown and ownership release.
    drop(completion);
    match closed {
        Some(LifecycleCompletion::Close(reply, result)) => {
            let _ = reply.send(result);
        }
        Some(LifecycleCompletion::Setting(reply, result)) => {
            let _ = reply.send(result);
        }
        None => {}
    }
}

fn run_acp(
    agent: Arc<AgentHandle>,
    source: mpsc::Receiver<AgentCommand>,
    config: McpServerSettings,
    ready: Reply<AcpSessionView>,
    state: &Mutex<IntegrationState>,
    lifecycle_timeout: Duration,
) -> Option<LifecycleCompletion> {
    if agent.control.stop.load(Ordering::Acquire) || ready.is_closed() {
        return None;
    }
    let args: Vec<&str> = config.args.iter().map(String::as_str).collect();
    let env: Vec<_> = config
        .env
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let mut client = match anima_acp::AcpAgentClient::spawn(&config.command, &args, Some(&env)) {
        Ok(client) => client,
        Err(error) => {
            let _ = ready.send(Err(acp_failure(error)));
            return None;
        }
    };
    client.set_interrupts(
        Arc::clone(&agent.control.stop),
        Arc::clone(&agent.control.cancel),
    );
    client.set_prompt_timeout(PROMPT_TTL);
    client.set_permission_policy(anima_acp::PermissionPolicy::Prompt);
    if let Err(error) = client.initialize() {
        let _ = ready.send(Err(acp_failure(error)));
        return None;
    }
    if agent.control.stop.load(Ordering::Acquire) || ready.is_closed() {
        return None;
    }
    let cwd = (!config.cwd.is_empty()).then(|| Path::new(&config.cwd));
    let remote = match client.new_session(cwd) {
        Ok(remote) => remote,
        Err(error) => {
            let _ = ready.send(Err(acp_failure(error)));
            return None;
        }
    };
    if agent.control.stop.load(Ordering::Acquire) || ready.is_closed() {
        return None;
    }
    agent.control.ready.store(true, Ordering::Release);
    if ready.send(Ok(agent.view())).is_err() {
        return None;
    }
    let mut closed = None;
    while !agent.control.stop.load(Ordering::Acquire) && !client.is_closed() {
        agent.drain_permissions(&client, None);
        let command = match source.recv_timeout(POLL) {
            Ok(command) => command,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        };
        match command {
            AgentCommand::Close(reply) => {
                if reply.is_closed() {
                    agent.busy.store(false, Ordering::Release);
                    continue;
                }
                client.set_timeout(lifecycle_timeout);
                let result = client.close_session(&remote);
                agent.clear_permissions();
                agent.drain_permissions(&client, None);
                match result {
                    Ok(anima_acp::CloseSessionResult::AgentRefused(reason)) => {
                        let reason = close_refusal(&agent.private, &remote, &reason);
                        let result = match state.lock() {
                            Ok(state)
                                if !agent.control.stop.load(Ordering::Acquire)
                                    && state
                                        .acp
                                        .get(&agent.id)
                                        .is_some_and(|current| Arc::ptr_eq(current, &agent)) =>
                            {
                                agent.busy.store(false, Ordering::Release);
                                Ok(AcpCloseOutcome::Refused { reason })
                            }
                            Ok(_) => Err(IntegrationError::Expired),
                            Err(_) => Err(IntegrationError::Runtime(RuntimeError::Worker)),
                        };
                        let retired = result.is_err();
                        if retired {
                            closed = Some(LifecycleCompletion::Close(reply, result));
                            break;
                        }
                        let _ = reply.send(result);
                    }
                    result => {
                        closed = Some(LifecycleCompletion::Close(
                            reply,
                            result.map(|_| AcpCloseOutcome::Closed).map_err(acp_failure),
                        ));
                        break;
                    }
                }
            }
            AgentCommand::SetSetting { setting, reply } => {
                if reply.is_closed() {
                    agent.busy.store(false, Ordering::Release);
                    continue;
                }
                client.set_timeout(lifecycle_timeout);
                // The synchronous RPC must not strand an out-of-turn permission.
                // Its borrowed thread is joined before the single client teardown.
                let result = std::thread::scope(|scope| {
                    let request = scope.spawn(|| setting.request(&client, &remote));
                    while !request.is_finished() {
                        agent.drain_permissions(&client, None);
                        std::thread::park_timeout(POLL);
                    }
                    request.join().unwrap()
                });
                agent.clear_permissions();
                agent.drain_permissions(&client, None);
                let retire = !matches!(
                    &result,
                    Ok(())
                        | Err(anima_acp::AcpError::Unsupported { .. }
                            | anima_acp::AcpError::JsonRpc { .. })
                );
                let result = result.map_err(acp_failure);
                if !retire {
                    match state.lock() {
                        Ok(state)
                            if !agent.control.stop.load(Ordering::Acquire)
                                && state
                                    .acp
                                    .get(&agent.id)
                                    .is_some_and(|current| Arc::ptr_eq(current, &agent)) =>
                        {
                            agent.busy.store(false, Ordering::Release);
                            let _ = reply.send(result);
                            continue;
                        }
                        Ok(_) => {
                            closed = Some(LifecycleCompletion::Setting(
                                reply,
                                Err(IntegrationError::Expired),
                            ));
                        }
                        Err(_) => {
                            closed = Some(LifecycleCompletion::Setting(
                                reply,
                                Err(IntegrationError::Runtime(RuntimeError::Worker)),
                            ));
                        }
                    }
                } else {
                    closed = Some(LifecycleCompletion::Setting(reply, result));
                }
                break;
            }
            AgentCommand::Answer {
                id,
                decision,
                reply,
            } => {
                let _ = reply.send(agent.answer(&client, &id, decision));
            }
            AgentCommand::Prompt { text, reply } => {
                let mut reply = Some(reply);
                let result = prompt_acp(&agent, &source, &client, &remote, &text, &mut reply);
                agent.clear_permissions();
                // The reader may have queued a request just before the terminal
                // event. Never deliver that queued item under a replacement turn.
                agent.drain_permissions(&client, None);
                if client.is_closed() {
                    agent.control.stop.store(true, Ordering::Release);
                }
                agent.busy.store(false, Ordering::Release);
                if let Some(reply) = reply {
                    let _ = reply.send(result);
                }
            }
        }
    }
    agent.clear_permissions();
    client.close();
    closed.map(|mut completion| {
        let error = match state.lock() {
            Ok(mut state) => {
                let current = state
                    .acp
                    .get(&agent.id)
                    .is_some_and(|current| Arc::ptr_eq(current, &agent));
                let stopped = agent.control.stop.load(Ordering::Acquire);
                if current {
                    state.acp.remove(&agent.id);
                }
                (stopped || !current).then_some(IntegrationError::Expired)
            }
            Err(_) => Some(IntegrationError::Runtime(RuntimeError::Worker)),
        };
        if let Some(error) = error {
            match &mut completion {
                LifecycleCompletion::Close(_, result) => *result = Err(error),
                LifecycleCompletion::Setting(_, result) => *result = Err(error),
            }
        }
        completion
    })
}

fn close_refusal(private: &Sensitive, remote: &str, reason: &str) -> String {
    // Scrub the complete input before bounding it: truncating a secret first
    // could leave an otherwise recognizable private prefix in the UI.
    let mut scrubbed = private.scrub_with(reason, remote);
    let end = scrubbed.trim_end().len();
    scrubbed.truncate(end);
    let leading = scrubbed.len() - scrubbed.trim_start().len();
    if leading > 0 {
        drop(scrubbed.drain(..leading));
    }
    if scrubbed.is_empty() {
        scrubbed.push_str("The agent did not provide a reason.");
        return scrubbed;
    }
    let truncate_at = {
        let mut characters = scrubbed.char_indices();
        match characters.nth(511) {
            Some((end, _)) if characters.next().is_some() => Some(end),
            _ => None,
        }
    };
    if let Some(end) = truncate_at {
        scrubbed.truncate(end);
        scrubbed.push('…');
    }
    scrubbed
}

fn prompt_acp(
    agent: &AgentHandle,
    source: &mpsc::Receiver<AgentCommand>,
    client: &anima_acp::AcpAgentClient,
    remote: &str,
    text: &str,
    reply: &mut Option<Reply<String>>,
) -> Result<String, IntegrationError> {
    let cancelled = || agent.control.cancel.load(Ordering::Acquire);
    let stopped = || agent.control.stop.load(Ordering::Acquire);
    if reply.as_ref().is_none_or(Reply::is_closed) || stopped() || cancelled() {
        return Err(IntegrationError::Expired);
    }
    let mut deadline = Instant::now() + PROMPT_TTL;
    let mut turn = client.prompt_turn(remote, text).map_err(|error| {
        if stopped() || cancelled() {
            IntegrationError::Expired
        } else {
            acp_failure(error)
        }
    })?;
    let mut text = String::new();
    loop {
        if stopped() || Instant::now() >= deadline {
            agent.control.stop.store(true, Ordering::Release);
            return Err(IntegrationError::Expired);
        }
        if reply
            .as_ref()
            .is_some_and(|reply| reply.is_closed() || cancelled())
        {
            // Return promptly to the caller, but keep this generation busy until
            // the agent acknowledges its end. Notifications carry no turn id.
            deadline = deadline.min(Instant::now() + CANCEL_DRAIN);
            turn.cancel();
            agent.clear_permissions();
            if let Some(reply) = reply.take() {
                let _ = reply.send(Err(IntegrationError::Expired));
            }
        }
        agent.drain_permissions(client, reply.is_some().then_some(remote));
        for command in source.try_iter().take(8) {
            match command {
                AgentCommand::Answer {
                    id,
                    decision,
                    reply,
                } => {
                    let _ = reply.send(agent.answer(client, &id, decision));
                }
                AgentCommand::Prompt { reply, .. } => {
                    let _ = reply.send(Err(IntegrationError::Busy));
                }
                AgentCommand::Close(reply) => {
                    let _ = reply.send(Err(IntegrationError::Busy));
                }
                AgentCommand::SetSetting { reply, .. } => {
                    let _ = reply.send(Err(IntegrationError::Busy));
                }
            }
        }
        match turn.recv_timeout(POLL) {
            Ok(anima_acp::SessionEvent::Update(update)) => {
                if reply.is_some() {
                    if let Some(chunk) = update.agent_text() {
                        text.push_str(chunk);
                    }
                }
            }
            Ok(anima_acp::SessionEvent::Finished(result)) => {
                if reply.is_none() || stopped() || cancelled() || Instant::now() >= deadline {
                    return Err(IntegrationError::Expired);
                }
                let terminal = result.map_err(acp_failure)?;
                let selected = if text.is_empty() {
                    terminal
                        .get("stopReason")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                } else {
                    &text
                };
                return Ok(agent.private.scrub_with(selected, remote));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let expired = stopped() || cancelled();
                agent.control.stop.store(true, Ordering::Release);
                return Err(if expired {
                    IntegrationError::Expired
                } else {
                    IntegrationError::Failed
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_acp::PermissionOption;
    use serde_json::json;

    fn request(id: &str, kinds: &[&str]) -> anima_acp::PermissionRequest {
        anima_acp::PermissionRequest {
            request_id: id.into(),
            session_id: "remote-session".into(),
            tool_call: json!({"title":"edit_file"}),
            options: kinds
                .iter()
                .enumerate()
                .map(|(index, kind)| PermissionOption {
                    option_id: format!("option-{index}"),
                    name: "choice".into(),
                    kind: (*kind).into(),
                })
                .collect(),
        }
    }

    #[test]
    fn consent_expires_and_cannot_cross_profile_target_or_stop_generation() {
        let first = Integrations::default();
        let second = Integrations::default();
        let mut old = first.consent(IntegrationKind::Mcp, "one").unwrap();
        old.expires = Instant::now() - Duration::from_secs(1);
        assert!(matches!(
            first.consume(old, IntegrationKind::Mcp, "one"),
            Err(IntegrationError::ConsentExpired)
        ));
        let wrong_profile = first.consent(IntegrationKind::Mcp, "one").unwrap();
        assert!(matches!(
            second.consume(wrong_profile, IntegrationKind::Mcp, "one"),
            Err(IntegrationError::ConsentRequired)
        ));
        let wrong_target = first.consent(IntegrationKind::Mcp, "one").unwrap();
        assert!(matches!(
            first.consume(wrong_target, IntegrationKind::Acp, "one"),
            Err(IntegrationError::ConsentRequired)
        ));
        let stopped = first.consent(IntegrationKind::Mcp, "one").unwrap();
        first.invalidate(IntegrationKind::Mcp, "one").unwrap();
        assert!(matches!(
            first.consume(stopped, IntegrationKind::Mcp, "one"),
            Err(IntegrationError::ConsentExpired)
        ));
    }

    #[test]
    fn permissions_are_single_use_and_isolated_even_when_remote_ids_collide() {
        let now = Instant::now();
        let mut first = PermissionInbox::default();
        let mut second = PermissionInbox::default();
        let first_id = first.insert(
            "local-a",
            request("same", &["allow_once", "reject_once"]),
            now,
        );
        let second_id = second.insert(
            "local-b",
            request("same", &["allow_once", "reject_once"]),
            now,
        );
        assert!(matches!(
            second.resolve(&first_id, PermissionDecision::AllowOnce, now),
            Err(IntegrationError::Expired)
        ));
        let (raw, answer) = first
            .resolve(&first_id, PermissionDecision::AllowOnce, now)
            .unwrap();
        assert_eq!(raw, "same");
        assert_eq!(answer, anima_acp::PromptDecision::AllowOnce);
        assert!(matches!(
            first.resolve(&first_id, PermissionDecision::Reject, now),
            Err(IntegrationError::Expired)
        ));
        let (_, answer) = second
            .resolve(&second_id, PermissionDecision::Reject, now)
            .unwrap();
        assert_eq!(answer, anima_acp::PromptDecision::Reject);
    }

    #[test]
    fn duplicate_permissions_do_not_refresh_expiry_or_grant_permanent_approval() {
        let now = Instant::now();
        let mut inbox = PermissionInbox::default();
        let id = inbox.insert(
            "session",
            request("remote", &["allow_always", "reject_once"]),
            now,
        );
        let duplicate = inbox.insert(
            "session",
            request("remote", &["allow_once"]),
            now + Duration::from_secs(10),
        );
        assert_eq!(id, duplicate);
        assert!(!inbox.views(&Sensitive::default())[0].can_allow_once);
        assert!(matches!(
            inbox.resolve(&id, PermissionDecision::AllowOnce, now),
            Err(IntegrationError::Invalid)
        ));
        let (_, answer) = inbox.resolve(&id, PermissionDecision::Reject, now).unwrap();
        assert_eq!(answer, anima_acp::PromptDecision::Reject);
        let expired = inbox.insert("session", request("later", &["allow_once"]), now);
        assert!(matches!(
            inbox.resolve(
                &expired,
                PermissionDecision::AllowOnce,
                now + PERMISSION_TTL
            ),
            Err(IntegrationError::Expired)
        ));
    }

    #[test]
    fn a_late_answer_still_delivers_one_denial_to_the_waiting_agent() {
        let now = Instant::now();
        let mut inbox = PermissionInbox::default();
        let id = inbox.insert(
            "session",
            request("waiting", &["allow_once", "reject_once"]),
            now,
        );
        let deadline = now + PERMISSION_TTL;
        assert!(matches!(
            inbox.resolve(&id, PermissionDecision::AllowOnce, deadline),
            Err(IntegrationError::Expired)
        ));
        assert_eq!(inbox.expire(deadline), ["waiting"]);
        assert!(inbox.expire(deadline).is_empty());
    }

    #[test]
    fn a_named_permission_is_scrubbed_and_cannot_approve_a_blank_first_option() {
        let now = Instant::now();
        let mut inbox = PermissionInbox::default();
        let mut raw = request("waiting", &["allow_once", "allow_once", "reject_once"]);
        raw.tool_call =
            json!({"title":" ", "name":"read secret-target", "rawInput":"not for display"});
        raw.options[0].option_id.clear();
        let id = inbox.insert("session", raw, now);
        let view = inbox
            .views(&Sensitive(vec!["secret-target".into()]))
            .remove(0);
        assert_eq!(view.tool, "read [private]");
        assert!(!view.can_allow_once);
        assert!(matches!(
            inbox.resolve(&id, PermissionDecision::AllowOnce, now),
            Err(IntegrationError::Invalid)
        ));
        assert_eq!(
            inbox
                .resolve(&id, PermissionDecision::Reject, now)
                .unwrap()
                .1,
            anima_acp::PromptDecision::Reject
        );
    }

    #[test]
    fn queued_permissions_resolve_independently_in_reverse_order() {
        let now = Instant::now();
        let mut inbox = PermissionInbox::default();
        let a = inbox.insert(
            "session",
            request("raw-a", &["allow_once", "reject_once"]),
            now,
        );
        let b = inbox.insert(
            "session",
            request("raw-b", &["allow_once", "reject_once"]),
            now,
        );
        assert_eq!(
            inbox
                .resolve(&b, PermissionDecision::Reject, now)
                .unwrap()
                .0,
            "raw-b"
        );
        assert_eq!(inbox.views(&Sensitive::default())[0].id, a);
        assert_eq!(
            inbox
                .resolve(&a, PermissionDecision::AllowOnce, now)
                .unwrap()
                .0,
            "raw-a"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reject_permission_write_timeout_is_delivery_failure_not_expiry() {
        use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

        const AGENT: &str = r#"import fcntl
import json
import os
from pathlib import Path
import signal
import sys

root = Path(sys.argv[1])
alive = (root / "alive").open("w")
fcntl.flock(alive.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
alive.write(str(os.getpid()))
alive.flush()

def send(value):
    sys.stdout.write(json.dumps(value) + "\n")
    sys.stdout.flush()

for line in sys.stdin.buffer:
    request = json.loads(line)
    method = request.get("method")
    if method == "initialize":
        result = {"protocolVersion": 1}
    elif method == "session/new":
        result = {"sessionId": "private-timeout-session"}
    elif method == "session/prompt":
        fcntl.fcntl(0, fcntl.F_SETPIPE_SZ, 4096)
        capacity = fcntl.fcntl(0, fcntl.F_GETPIPE_SZ)
        assert 0 < capacity <= 65536
        (root / "capacity").write_text(str(capacity))
        send({"jsonrpc": "2.0", "id": "private-permission", "method": "session/request_permission",
              "params": {"sessionId": "private-timeout-session", "toolCall": {"title": "Read document"},
                         "options": [{"optionId": "allow", "kind": "allow_once", "name": "Allow once"},
                                     {"optionId": "r" * (capacity * 2), "kind": "reject_once", "name": "Reject"}]}})
        # Keep both pipes open, but never read the oversized Reject response.
        while True:
            signal.pause()
    else:
        continue
    send({"jsonrpc": "2.0", "id": request["id"], "result": result})
"#;
        let directory = tempfile::tempdir().unwrap();
        let mut client = anima_acp::AcpAgentClient::spawn(
            "/usr/bin/python3",
            &[
                "-I",
                "-S",
                "-u",
                "-c",
                AGENT,
                directory.path().to_str().unwrap(),
            ],
            None,
        )
        .unwrap();
        let process = std::path::PathBuf::from(format!("/proc/{}", client.pid().unwrap()));
        let control = Arc::new(Control::new());
        client.set_interrupts(Arc::clone(&control.stop), Arc::clone(&control.cancel));
        let (commands, _source) = mpsc::sync_channel(8);
        let agent = AgentHandle {
            control,
            id: "local-timeout-session".into(),
            peer: "timeout fixture".into(),
            busy: AtomicBool::new(true),
            commands,
            permissions: Mutex::new(PermissionInbox::default()),
            private: Sensitive::default(),
        };
        let budget = Duration::from_millis(100);
        let mut lifetime = None;
        let exercise = catch_unwind(AssertUnwindSafe(|| {
            client.initialize().unwrap();
            let remote = client.new_session(None).unwrap();
            client.set_timeout(budget);
            let _turn = client.prompt_turn(&remote, "Read the document").unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            let id = loop {
                agent.drain_permissions(&client, Some(&remote));
                let inbox = agent.permissions.lock().unwrap();
                if let Some(id) = inbox.pending.keys().next() {
                    break id.clone();
                }
                assert!(
                    Instant::now() < deadline,
                    "fixture permission was not delivered"
                );
                drop(inbox);
                std::thread::yield_now();
            };
            let capacity = std::fs::read_to_string(directory.path().join("capacity"))
                .unwrap()
                .parse::<usize>()
                .unwrap();
            let created = {
                let inbox = agent.permissions.lock().unwrap();
                let pending = &inbox.pending[&id];
                assert_eq!(pending.request.session_id, remote);
                assert!(pending.can_allow_once());
                let reject = pending
                    .request
                    .options
                    .iter()
                    .find(|option| option.kind == "reject_once")
                    .unwrap();
                assert!((1..=65536).contains(&capacity));
                assert_eq!(reject.option_id.len(), capacity * 2);
                pending.created
            };
            lifetime = Some(
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(directory.path().join("alive"))
                    .unwrap(),
            );
            assert!(matches!(
                lifetime.as_ref().unwrap().try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            assert!(process.exists());
            assert!(created.elapsed() < PERMISSION_TTL);
            let started = Instant::now();
            let result = agent.answer(&client, &id, PermissionDecision::Reject);
            assert!(
                started.elapsed() >= budget,
                "answer failed before its actual write deadline"
            );
            assert!(
                created.elapsed() < PERMISSION_TTL,
                "permission TTL expired during the write"
            );
            assert!(
                client.is_closed(),
                "a timed-out partial stream must not be reusable"
            );
            assert!(
                process.exists(),
                "fixture exited instead of leaving stdin open and unread"
            );
            assert!(matches!(
                lifetime.as_ref().unwrap().try_lock(),
                Err(std::fs::TryLockError::WouldBlock)
            ));
            agent.drain_permissions(&client, Some(&remote));
            assert!(agent.permissions.lock().unwrap().pending.is_empty());
            assert!(matches!(
                agent.answer(&client, &id, PermissionDecision::Reject),
                Err(IntegrationError::Expired)
            ));
            result
        }));
        // Cleanup precedes even the intended RED assertion, and also runs if
        // any fixture or one-shot assertion inside the exercise panics.
        client.close();
        assert!(
            !process.exists(),
            "permission timeout fixture was not reaped"
        );
        if let Some(alive) = lifetime {
            alive
                .try_lock()
                .expect("permission timeout fixture retained its lifetime lock");
        }
        let actual = match exercise {
            Ok(result) => result,
            Err(error) => resume_unwind(error),
        };
        assert!(
            matches!(&actual, Err(IntegrationError::Failed)),
            "a real Reject permission write timeout must be a delivery failure, got {actual:?}"
        );
    }

    #[test]
    fn acp_close_timeout_child() {
        use std::io::{BufRead, Write};
        let Some(path) = std::env::var_os("ANIMA_CLOSE_TIMEOUT_CHILD") else {
            return;
        };
        let path = std::path::PathBuf::from(path);
        let mut alive = std::fs::File::create(path.with_extension("alive")).unwrap();
        alive.try_lock().unwrap();
        writeln!(alive, "{}", std::process::id()).unwrap();
        let mut out = std::io::stdout().lock();
        writeln!(out).unwrap();
        for line in std::io::stdin().lock().lines() {
            let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let result = match request["method"].as_str().unwrap() {
                "initialize" => json!({"protocolVersion":1}),
                "session/new" => json!({"sessionId":"private-timeout-session"}),
                "session/close" => {
                    assert_eq!(request["params"]["sessionId"], "private-timeout-session");
                    std::fs::write(path.with_extension("closing"), b"close received").unwrap();
                    loop {
                        std::thread::park();
                    }
                }
                method => panic!("unexpected close lifecycle method: {method}"),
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

    #[test]
    fn acp_close_timeout_reaps_before_expired_receipt_and_retires_exact_handle() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("timeout");
        let config = McpServerSettings {
            command: std::env::current_exe().unwrap().to_str().unwrap().into(),
            args: vec![
                "--exact".into(),
                "integrations::tests::acp_close_timeout_child".into(),
                "--nocapture".into(),
                "--quiet".into(),
            ],
            env: HashMap::from([(
                "ANIMA_CLOSE_TIMEOUT_CHILD".into(),
                path.to_str().unwrap().into(),
            )]),
            ..Default::default()
        };
        let state = Arc::new(Mutex::new(IntegrationState::default()));
        let control = Arc::new(Control::new());
        let (commands, source) = mpsc::sync_channel(8);
        let agent = Arc::new(AgentHandle {
            control: Arc::clone(&control),
            id: "local-timeout-handle".into(),
            peer: "test peer".into(),
            busy: AtomicBool::new(false),
            commands: commands.clone(),
            permissions: Mutex::new(PermissionInbox::default()),
            private: Sensitive::from_config(&config),
        });
        state
            .lock()
            .unwrap()
            .acp
            .insert(agent.id.clone(), Arc::clone(&agent));
        let (ready, receiver) = oneshot::channel();
        let owner = {
            let state = Arc::clone(&state);
            let control = Arc::clone(&control);
            std::thread::spawn(move || {
                let completion = Completion(control, Arc::downgrade(&state));
                let closed = run_acp(
                    agent,
                    source,
                    config,
                    ready,
                    &state,
                    Duration::from_millis(100),
                );
                complete_acp(closed, completion);
            })
        };
        let session = receiver.blocking_recv().unwrap().unwrap();
        // The receiver is gone before dispatch. A following command receipts
        // loop progress without ever asking the child to close its session.
        let (abandoned, waiter) = oneshot::channel();
        drop(waiter);
        assert!(commands.send(AgentCommand::Close(abandoned)).is_ok());
        let (barrier, processed) = oneshot::channel();
        assert!(commands
            .send(AgentCommand::Answer {
                id: "missing permission".into(),
                decision: PermissionDecision::Reject,
                reply: barrier
            })
            .is_ok());
        assert!(processed.blocking_recv().unwrap().is_err());
        assert!(!path.with_extension("closing").exists());
        assert!(state.lock().unwrap().acp.contains_key(&session.id));
        let (reply, receiver) = oneshot::channel();
        assert!(commands.send(AgentCommand::Close(reply)).is_ok());
        assert!(matches!(
            receiver.blocking_recv().unwrap(),
            Err(IntegrationError::Expired)
        ));
        assert!(
            path.with_extension("closing").exists(),
            "initialize failure masqueraded as close timeout"
        );
        assert!(!state.lock().unwrap().acp.contains_key(&session.id));
        assert!(*control.done.borrow(), "receipt preceded Completion");
        let alive = std::fs::OpenOptions::new()
            .write(true)
            .open(path.with_extension("alive"))
            .unwrap();
        alive.try_lock().expect("Expired receipt retained a child");
        #[cfg(target_os = "linux")]
        {
            let pid = std::fs::read_to_string(path.with_extension("alive")).unwrap();
            assert!(!std::path::Path::new(&format!("/proc/{}", pid.trim())).exists());
        }
        owner.join().unwrap();
    }

    #[test]
    fn acp_mode_lifecycle_child() {
        use std::io::{BufRead, Write};
        let Some(path) = std::env::var_os("ANIMA_MODE_LIFECYCLE_CHILD") else {
            return;
        };
        let path = std::path::PathBuf::from(path);
        let mut alive = std::fs::File::create(path.with_extension("alive")).unwrap();
        alive.try_lock().unwrap();
        writeln!(alive, "{}", std::process::id()).unwrap();
        alive.flush().unwrap();
        let mut out = std::io::stdout().lock();
        writeln!(out).unwrap();
        for line in std::io::stdin().lock().lines() {
            let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let result = match request["method"].as_str().unwrap() {
                "initialize" => json!({"protocolVersion":1}),
                "session/new" => json!({"sessionId":"private-mode-lifecycle-session"}),
                "session/set_mode" | "session/set_config_option" => {
                    assert_eq!(
                        request["params"]["sessionId"],
                        "private-mode-lifecycle-session"
                    );
                    let config = request["method"] == "session/set_config_option";
                    if config {
                        std::fs::write(path.with_extension("config-request"), request.to_string())
                            .unwrap();
                        std::fs::write(
                            path.with_extension("received"),
                            b"config request committed",
                        )
                        .unwrap();
                    } else {
                        std::fs::write(path.with_extension("received"), request.to_string())
                            .unwrap();
                    }
                    let setting = request["params"][if config { "configId" } else { "modeId" }]
                        .as_str()
                        .unwrap();
                    if config && setting == "missing" {
                        writeln!(
                            out,
                            "{}",
                            json!({"jsonrpc":"2.0","id":request["id"],
                            "error":{"code":-32002,"message":"private-config-missing-session"}})
                        )
                        .unwrap();
                        out.flush().unwrap();
                        continue;
                    }
                    match setting {
                        "exit" => return,
                        "malformed" => {
                            // The domain ignores non-JSON stdout. The short
                            // request deadline, not payload validation, retires it.
                            writeln!(out, "{{not a JSON response").unwrap();
                            out.flush().unwrap();
                            loop {
                                std::thread::park();
                            }
                        }
                        "silent" => loop {
                            std::thread::park();
                        },
                        _ => {}
                    }
                    if path.with_extension("gate").exists() {
                        let gate = std::fs::OpenOptions::new()
                            .read(true)
                            .write(true)
                            .open(path.with_extension("gate"))
                            .unwrap();
                        gate.lock().unwrap();
                    }
                    if config {
                        json!({"configOptions":[{"id":"private-config-returned-id","value":"private-config-returned-value"}],
                            "untrusted":"private-config-returned-result"})
                    } else {
                        json!({})
                    }
                }
                method => panic!("unexpected mode lifecycle method: {method}"),
            };
            writeln!(
                out,
                "{}",
                json!({"jsonrpc":"2.0","id":request["id"],"result":result})
            )
            .unwrap();
            out.flush().unwrap();
            if request["method"] == "session/set_mode"
                || request["method"] == "session/set_config_option"
            {
                std::fs::write(path.with_extension("acked"), b"mode ACK sent").unwrap();
            }
        }
    }

    struct ModeWorker {
        directory: tempfile::TempDir,
        state: Arc<Mutex<IntegrationState>>,
        agent: Arc<AgentHandle>,
        commands: mpsc::SyncSender<AgentCommand>,
        owner: Option<std::thread::JoinHandle<()>>,
    }

    impl ModeWorker {
        fn start() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let config = McpServerSettings {
                command: std::env::current_exe().unwrap().to_str().unwrap().into(),
                args: vec![
                    "--exact".into(),
                    "integrations::tests::acp_mode_lifecycle_child".into(),
                    "--nocapture".into(),
                    "--quiet".into(),
                ],
                env: HashMap::from([(
                    "ANIMA_MODE_LIFECYCLE_CHILD".into(),
                    directory.path().join("mode").to_str().unwrap().into(),
                )]),
                ..Default::default()
            };
            let state = Arc::new(Mutex::new(IntegrationState::default()));
            let control = Arc::new(Control::new());
            let (commands, source) = mpsc::sync_channel(8);
            let agent = Arc::new(AgentHandle {
                control: Arc::clone(&control),
                id: "local-mode-lifecycle-handle".into(),
                peer: "test mode peer".into(),
                busy: AtomicBool::new(false),
                commands: commands.clone(),
                permissions: Mutex::new(PermissionInbox::default()),
                private: Sensitive::from_config(&config),
            });
            state
                .lock()
                .unwrap()
                .acp
                .insert(agent.id.clone(), Arc::clone(&agent));
            let (ready, receiver) = oneshot::channel();
            let owner = {
                let state = Arc::clone(&state);
                let agent = Arc::clone(&agent);
                std::thread::spawn(move || {
                    let completion = Completion(control, Arc::downgrade(&state));
                    let retired = run_acp(
                        agent,
                        source,
                        config,
                        ready,
                        &state,
                        Duration::from_millis(100),
                    );
                    complete_acp(retired, completion);
                })
            };
            receiver.blocking_recv().unwrap().unwrap();
            Self {
                directory,
                state,
                agent,
                commands,
                owner: Some(owner),
            }
        }
        fn path(&self, extension: &str) -> std::path::PathBuf {
            self.directory.path().join("mode").with_extension(extension)
        }
        fn request(&self, mode: &str) -> oneshot::Receiver<Result<(), IntegrationError>> {
            self.setting_request(SessionSetting::Mode(mode.into()))
        }
        fn config_request(
            &self,
            config_id: &str,
            value: SessionConfigValue,
        ) -> oneshot::Receiver<Result<(), IntegrationError>> {
            self.setting_request(SessionSetting::Config {
                config_id: config_id.into(),
                value,
            })
        }
        fn setting_request(
            &self,
            setting: SessionSetting,
        ) -> oneshot::Receiver<Result<(), IntegrationError>> {
            self.agent.busy.store(true, Ordering::Release);
            let (reply, receiver) = oneshot::channel();
            assert!(self
                .commands
                .send(AgentCommand::SetSetting { setting, reply })
                .is_ok());
            receiver
        }
        fn wait_for(&self, extension: &str) {
            let deadline = Instant::now() + Duration::from_secs(1);
            while !self.path(extension).exists() {
                assert!(
                    Instant::now() < deadline,
                    "mode child never published {extension}"
                );
                std::thread::yield_now();
            }
        }
        fn barrier(&self) {
            let (reply, receiver) = oneshot::channel();
            assert!(self
                .commands
                .send(AgentCommand::Answer {
                    id: "missing permission".into(),
                    decision: PermissionDecision::Reject,
                    reply,
                })
                .is_ok());
            assert!(receiver.blocking_recv().unwrap().is_err());
        }
        fn assert_reaped(&mut self) {
            self.owner.take().unwrap().join().unwrap();
            assert!(
                *self.agent.control.done.borrow(),
                "receipt preceded owner completion"
            );
            assert!(!self.state.lock().unwrap().acp.contains_key(&self.agent.id));
            assert!(self.agent.permissions.lock().unwrap().pending.is_empty());
            let alive = std::fs::OpenOptions::new()
                .write(true)
                .open(self.path("alive"))
                .unwrap();
            alive.try_lock().expect("mode result retained the child");
            #[cfg(target_os = "linux")]
            {
                let pid = std::fs::read_to_string(self.path("alive")).unwrap();
                assert!(!std::path::Path::new(&format!("/proc/{}", pid.trim())).exists());
            }
        }
    }

    impl Drop for ModeWorker {
        fn drop(&mut self) {
            self.agent.control.stop.store(true, Ordering::Release);
            if let Some(owner) = self.owner.take() {
                let _ = owner.join();
            }
        }
    }

    #[test]
    fn acp_mode_abandoned_before_dispatch_never_reaches_the_agent() {
        let worker = ModeWorker::start();
        let (reply, receiver) = oneshot::channel();
        drop(receiver);
        worker.agent.busy.store(true, Ordering::Release);
        assert!(worker
            .commands
            .send(AgentCommand::SetSetting {
                setting: SessionSetting::Mode("plan".into()),
                reply
            })
            .is_ok());
        worker.barrier();
        assert!(!worker.path("received").exists());
        assert!(!worker.agent.busy.load(Ordering::Acquire));
        assert!(worker
            .state
            .lock()
            .unwrap()
            .acp
            .contains_key(&worker.agent.id));
    }

    #[test]
    fn acp_mode_abandoned_after_dispatch_drains_before_the_handle_is_reused() {
        let worker = ModeWorker::start();
        let gate = std::fs::File::create(worker.path("gate")).unwrap();
        gate.try_lock().unwrap();
        let receiver = worker.request("plan");
        worker.wait_for("received");
        drop(receiver);
        assert!(worker.agent.busy.load(Ordering::Acquire));
        assert!(worker
            .state
            .lock()
            .unwrap()
            .acp
            .contains_key(&worker.agent.id));
        drop(gate);
        worker.barrier();
        assert!(!worker.agent.busy.load(Ordering::Acquire));
        assert!(worker.request("plan").blocking_recv().unwrap().is_ok());
    }

    #[test]
    fn acp_mode_uncertain_completion_reaps_before_receipt_and_retires_the_handle() {
        for mode in ["silent", "exit", "malformed"] {
            let mut worker = ModeWorker::start();
            let receiver = worker.request(mode);
            let result = receiver.blocking_recv().unwrap();
            if mode == "exit" {
                assert!(matches!(result, Err(IntegrationError::Failed)));
            } else {
                assert!(matches!(result, Err(IntegrationError::Expired)));
            }
            assert!(
                worker.path("received").exists(),
                "initialization failure masqueraded as a mode failure"
            );
            worker.assert_reaped();
        }
    }

    #[test]
    fn acp_mode_stop_wins_before_acknowledgement_is_committed() {
        let mut worker = ModeWorker::start();
        let gate = std::fs::File::create(worker.path("gate")).unwrap();
        gate.try_lock().unwrap();
        let receiver = worker.request("plan");
        worker.wait_for("received");
        {
            let _state = worker.state.lock().unwrap();
            drop(gate);
            worker.wait_for("acked");
            worker.agent.control.stop.store(true, Ordering::Release);
        }
        assert!(matches!(
            receiver.blocking_recv().unwrap(),
            Err(IntegrationError::Expired)
        ));
        worker.assert_reaped();
    }

    #[test]
    fn acp_mode_old_owner_cannot_clear_or_remove_a_replacement() {
        let mut worker = ModeWorker::start();
        let gate = std::fs::File::create(worker.path("gate")).unwrap();
        gate.try_lock().unwrap();
        let receiver = worker.request("plan");
        worker.wait_for("received");
        let (commands, _source) = mpsc::sync_channel(8);
        let replacement = Arc::new(AgentHandle {
            control: Arc::new(Control::new()),
            id: worker.agent.id.clone(),
            peer: "replacement peer".into(),
            busy: AtomicBool::new(true),
            commands,
            permissions: Mutex::new(PermissionInbox::default()),
            private: Sensitive::default(),
        });
        {
            let mut state = worker.state.lock().unwrap();
            state
                .acp
                .insert(replacement.id.clone(), Arc::clone(&replacement));
            drop(gate);
            worker.wait_for("acked");
        }
        assert!(matches!(
            receiver.blocking_recv().unwrap(),
            Err(IntegrationError::Expired)
        ));
        worker.owner.take().unwrap().join().unwrap();
        let state = worker.state.lock().unwrap();
        assert!(Arc::ptr_eq(
            state.acp.get(&replacement.id).unwrap(),
            &replacement
        ));
        assert!(
            replacement.busy.load(Ordering::Acquire),
            "old completion released the replacement's admission"
        );
        assert!(*worker.agent.control.done.borrow());
        let alive = std::fs::OpenOptions::new()
            .write(true)
            .open(worker.path("alive"))
            .unwrap();
        alive.try_lock().expect("old completion retained its child");
        #[cfg(target_os = "linux")]
        {
            let pid = std::fs::read_to_string(worker.path("alive")).unwrap();
            assert!(!std::path::Path::new(&format!("/proc/{}", pid.trim())).exists());
        }
    }

    #[test]
    fn acp_config_abandonment_skips_unsent_work_and_keeps_dispatched_work_busy() {
        let mut worker = ModeWorker::start();
        let (reply, receiver) = oneshot::channel();
        drop(receiver);
        worker.agent.busy.store(true, Ordering::Release);
        assert!(worker
            .commands
            .send(AgentCommand::SetSetting {
                setting: SessionSetting::Config {
                    config_id: "unsent".into(),
                    value: SessionConfigValue::Boolean(false),
                },
                reply,
            })
            .is_ok());
        worker.barrier();
        assert!(!worker.path("received").exists());
        assert!(!worker.agent.busy.load(Ordering::Acquire));
        let gate = std::fs::File::create(worker.path("gate")).unwrap();
        gate.try_lock().unwrap();
        let receiver =
            worker.config_request("model", SessionConfigValue::ValueId("precise".into()));
        worker.wait_for("received");
        drop(receiver);
        assert!(worker.agent.busy.load(Ordering::Acquire));
        assert!(worker
            .state
            .lock()
            .unwrap()
            .acp
            .contains_key(&worker.agent.id));
        drop(gate);
        worker.barrier();
        assert!(!worker.agent.busy.load(Ordering::Acquire));
        worker
            .config_request("enabled", SessionConfigValue::Boolean(false))
            .blocking_recv()
            .unwrap()
            .unwrap();
        let request: Value =
            serde_json::from_slice(&std::fs::read(worker.path("config-request")).unwrap()).unwrap();
        assert_eq!(
            request["params"],
            json!({"sessionId":"private-mode-lifecycle-session",
            "configId":"enabled","type":"boolean","value":false})
        );
        worker.agent.control.stop.store(true, Ordering::Release);
        worker.assert_reaped();
    }

    #[test]
    fn acp_config_uncertain_or_missing_session_reaps_before_the_error_receipt() {
        for config_id in ["silent", "exit", "malformed", "missing"] {
            let mut worker = ModeWorker::start();
            let result = worker
                .config_request(config_id, SessionConfigValue::Boolean(false))
                .blocking_recv()
                .unwrap();
            match config_id {
                "exit" => assert!(matches!(result, Err(IntegrationError::Failed))),
                "missing" => assert!(matches!(result, Err(IntegrationError::NotFound))),
                _ => assert!(matches!(result, Err(IntegrationError::Expired))),
            }
            // Non-JSON protocol output is ignored by the existing reader; its
            // deadline, not new response-schema validation, retires that case.
            assert!(worker.path("config-request").exists());
            worker.assert_reaped();
        }
    }

    #[tokio::test]
    async fn acp_mode_stop_edit_and_shutdown_retire_dispatched_work_before_receipt() {
        setting_lifecycle_retirement(false).await;
    }

    #[tokio::test]
    async fn acp_config_runtime_validation_and_stop_edit_shutdown_retire_owned_work() {
        setting_lifecycle_retirement(true).await;
    }

    async fn setting_lifecycle_retirement(config: bool) {
        for action in ["stop", "edit", "shutdown"] {
            let directory = tempfile::tempdir().unwrap();
            let paths = crate::ProfilePaths::preview(directory.path()).unwrap();
            let profile = crate::Runtime::open(paths.clone()).unwrap();
            let handle = profile.handle();
            let path = directory.path().join("mode");
            let gate = std::fs::File::create(path.with_extension("gate")).unwrap();
            gate.try_lock().unwrap();
            handle
                .save_acp(AcpEdit {
                    name: "mode lifecycle".into(),
                    enabled: true,
                    command: SecretUpdate::Set(
                        std::env::current_exe().unwrap().to_str().unwrap().into(),
                    ),
                    args: Some(vec![
                        "--exact".into(),
                        "integrations::tests::acp_mode_lifecycle_child".into(),
                        "--nocapture".into(),
                        "--quiet".into(),
                    ]),
                    env: Some(BTreeMap::from([(
                        "ANIMA_MODE_LIFECYCLE_CHILD".into(),
                        path.to_str().unwrap().into(),
                    )])),
                    ..AcpEdit::default()
                })
                .await
                .unwrap();
            let consent = handle
                .confirm_integration_start(IntegrationKind::Acp, "mode lifecycle")
                .unwrap();
            let session = handle.acp_start("mode lifecycle", consent).await.unwrap();
            if config {
                for (config_id, value) in [
                    ("\u{2003}\t", SessionConfigValue::Boolean(false)),
                    ("model", SessionConfigValue::ValueId("\u{2003}\n".into())),
                    ("", SessionConfigValue::ValueId(String::new())),
                ] {
                    assert!(matches!(
                        handle
                            .acp_set_config_option(&session.id, config_id.into(), value)
                            .await,
                        Err(IntegrationError::Invalid)
                    ));
                }
                assert!(!path.with_extension("received").exists());
                assert!(!handle.acp_sessions().await.unwrap()[0].busy);
                assert!(matches!(
                    handle
                        .acp_set_config_option(
                            "missing-local-handle",
                            "model".into(),
                            SessionConfigValue::Boolean(false)
                        )
                        .await,
                    Err(IntegrationError::NotFound)
                ));
            }
            let boolean = action == "edit";
            let request = {
                let handle = handle.clone();
                let id = session.id.clone();
                tokio::spawn(async move {
                    if config {
                        let value = if boolean {
                            SessionConfigValue::Boolean(false)
                        } else {
                            SessionConfigValue::ValueId("\u{2003}precise\u{2003}".into())
                        };
                        handle
                            .acp_set_config_option(&id, "\u{2003}model\u{2003}".into(), value)
                            .await
                    } else {
                        handle.acp_set_mode(&id, "plan".into()).await
                    }
                })
            };
            let deadline = Instant::now() + Duration::from_secs(1);
            while !path.with_extension("received").exists() {
                assert!(
                    Instant::now() < deadline,
                    "mode was never dispatched before {action}"
                );
                tokio::task::yield_now().await;
            }
            if config {
                let request: Value = serde_json::from_slice(
                    &std::fs::read(path.with_extension("config-request")).unwrap(),
                )
                .unwrap();
                let expected = if boolean {
                    json!({"sessionId":"private-mode-lifecycle-session","configId":"model","type":"boolean","value":false})
                } else {
                    json!({"sessionId":"private-mode-lifecycle-session","configId":"model","value":"precise"})
                };
                assert_eq!(request["params"], expected);
            }
            let alive = std::fs::OpenOptions::new()
                .write(true)
                .open(path.with_extension("alive"))
                .unwrap();
            assert!(alive.try_lock().is_err());
            let pid = std::fs::read_to_string(path.with_extension("alive")).unwrap();
            match action {
                "stop" => handle.acp_stop(&session.id).await.unwrap(),
                "edit" => handle
                    .save_acp(AcpEdit {
                        name: "mode lifecycle".into(),
                        enabled: false,
                        ..AcpEdit::default()
                    })
                    .await
                    .unwrap(),
                _ => profile.shutdown().await.unwrap(),
            }
            assert!(
                matches!(request.await.unwrap(), Err(IntegrationError::Expired)),
                "{action} allowed an obsolete acknowledgement"
            );
            alive
                .try_lock()
                .expect("mode error receipt preceded child release");
            #[cfg(target_os = "linux")]
            assert!(!std::path::Path::new(&format!("/proc/{}", pid.trim())).exists());
            if action != "shutdown" {
                assert!(handle.acp_sessions().await.unwrap().is_empty());
                assert!(handle.acp_permissions().await.unwrap().is_empty());
                assert!(matches!(
                    handle.acp_set_mode(&session.id, "plan".into()).await,
                    Err(IntegrationError::NotFound)
                ));
            }
            profile.shutdown().await.unwrap();
            let reopened = crate::Runtime::open(paths)
                .expect("mode work retained profile ownership after shutdown");
            reopened.shutdown().await.unwrap();
            drop(gate);
        }
    }

    #[test]
    fn structured_tool_output_scrubs_raw_strings_before_json_escaping() {
        let private = Sensitive(vec!["secret\nwith\"quotes".into()]);
        let mut output = json!({"nested":["secret\nwith\"quotes"], "safe":"answer"});
        private.scrub_json(&mut output);
        assert_eq!(output, json!({"nested":["[private]"], "safe":"answer"}));
        assert!(!output.to_string().contains("secret"));
    }

    #[test]
    fn peer_text_cannot_echo_bearer_headers_embedded_args_or_url_credentials() {
        let config = McpServerSettings {
            headers: HashMap::from([("Authorization".into(), "Bearer header-secret".into())]),
            args: vec![
                "--token argument-secret".into(),
                "--key=equals-secret".into(),
            ],
            url: "https://private-user:password-secret@example.invalid/mcp?token=query-secret"
                .into(),
            ..Default::default()
        };
        let private = Sensitive::from_config(&config);
        assert_eq!(
            private
                .scrub("header-secret argument-secret equals-secret password-secret query-secret"),
            "[private] [private] [private] [private] [private]"
        );
    }

    #[test]
    fn permission_views_scrub_private_configuration_and_do_not_expose_raw_payloads() {
        let now = Instant::now();
        let mut inbox = PermissionInbox::default();
        let mut raw = request("private-request-token", &["allow_once"]);
        raw.tool_call = json!({"title":"edit private-config-token", "rawInput":{"token":"private-config-token"}});
        let id = inbox.insert("local-session", raw, now);
        let secrets = Sensitive(vec!["private-config-token".into()]);
        let view = inbox.views(&secrets).remove(0);
        assert_eq!(view.id, id);
        assert_eq!(view.session_id, "local-session");
        assert_eq!(view.tool, "edit [private]");
        assert!(!format!("{view:?}").contains("private-config-token"));
        assert!(!format!("{view:?}").contains("private-request-token"));
    }
}
