// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Streaming chat service.
//!
//! [`ChatService`] turns user input into a persisted conversation: it appends
//! the user message to the store, streams the assistant reply through an
//! `airi-llm` provider (a registered [`anima_llm::ChatClient`] looked up by
//! provider id; the native `llama-cpp-local` id is intercepted before the
//! registry and served by `airi-local-llm`; anything else falls back to
//! `anima_llm::build_client` against the static registry), persists the
//! assistant message, and broadcasts typed
//! [`ChatEvent`]s for the UI layer to pump into the UI.
//!
//! Flow is one-way: core → broadcast → the UI pump. Events carry the session and
//! message ids so subscribers can correlate deltas to a rendered bubble.
//!
//! Tool calling is opt-in per turn (the `tools_enabled` argument of
//! [`ChatService::send_message_with_attachments`], default
//! `false`). When enabled, the turn advertises the tools of the daemon's
//! enabled MCP servers ([`crate::settings::McpSettings`]) and runs a bounded
//! loop: a model tool call is executed through `anima-mcp`, the result is
//! appended as a `tool` message, and the request is re-issued.
//! [`ChatStatus::WaitingOnTool`] marks that round trip; a turn is capped at
//! [`MAX_TOOL_ROUNDS`] tool rounds and still honours the cancel flag.
//!
//! Current limitations (later phases):
//!
//! - Assistant text is written once, when the stream ends. Failed prefixes
//!   remain visible in history but never become answers in the next prompt.
//! - On stop, the partially accumulated text is persisted when non-empty;
//!   no assistant row or `MessageDone` exists when stopped before any text.
//!   Failed and empty answers finish with `ChatStatus::Error`.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anima_llm::{
    build_client, ChatMessage, ChatProvider, ChatRequest, ProviderConfig, ProviderRegistry, Role,
    ToolSpec,
};
use anima_store::{
    CardRepo, Database, MessageRepo, ProviderRepo, SessionRepo, SettingsRepo, StoredMessage,
    StoredSession, StoredSummary, SummaryRepo, SummaryScope,
};
use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::cards::{parse_card_json, AiriEternalRecord, AiriExtension};
use crate::compaction::{estimate_tokens, WINNOW_TARGET_BUDGET_RATIO};
use crate::grounding::{assemble, GroundingBlock, GroundingBudget, SemanticMemoryItem};
use crate::intrusions::{
    format_artistry_prompt, format_dream_prompt, format_journal_prompt, ArtistryIntrusionInput,
    DreamIntrusionInput, JournalIntrusionInput,
};
use crate::memory::embedding::{Embedder, EmbeddingClient};
use crate::memory::retrieval::MemoryRetrieval;
use crate::memory::short_term::{prompt_summary_matches, session_scope};
use crate::memory::EchoService;
use crate::memory::ShortTermMemoryService;
use crate::providers::{is_retired_provider_id, selected_account, selection_parts};
use crate::recent_topics::{score_recent_topics, RecentTopicsInput};
#[cfg(feature = "local-llm")]
use crate::settings::LocalLlmSettings;
use crate::settings::{CardsSettings, McpSettings, SettingsSection};
use crate::{new_id, now_ms};

/// Hosted OpenRouter web-search tool name.
///
/// A `ToolSpec` with this name serializes to the OpenAI-wire hosted shape
/// `{type: "openrouter:web_search"}` in `anima-llm` and is executed
/// provider-side: a returned call for it must never reach `run_tool_call`.
pub const OPENROUTER_WEB_SEARCH_TOOL: &str = "openrouter:web_search";

/// Daemon `model-favorites` settings key (`settings/model-favorites`).
const MODEL_FAVORITES_KEY: &str = "settings/model-favorites";

/// Lifecycle status of a chat session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChatStatus {
    /// No generation in flight.
    Idle,
    /// A completion is streaming.
    Streaming,
    /// The model requested a tool call that has not completed yet.
    WaitingOnTool,
    /// The last generation failed; see the preceding [`ChatEvent::Error`].
    Error,
}

/// Typed chat events broadcast to subscribers (e.g. the UI pump).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ChatEvent {
    /// A text delta of the assistant reply arrived.
    Delta {
        /// session id
        session: String,
        /// assistant message id (stable for the whole generation)
        message: String,
        /// delta text to append
        delta: String,
    },
    /// The assistant message was finalized and persisted.
    MessageDone {
        /// session id
        session: String,
        /// assistant message id
        message: String,
    },
    /// Session status changed.
    StatusChanged {
        /// session id
        session: String,
        /// new status
        status: ChatStatus,
    },
    /// Generation failed.
    Error {
        /// session id
        session: String,
        /// human-readable error message
        message: String,
    },
}

/// Outcome of one streamed generation.
#[derive(Debug, Clone)]
pub struct StreamOutcome {
    /// Session the generation ran in (created on demand when the caller
    /// passed an empty or unknown id).
    pub session_id: String,
    /// Id of the persisted assistant message; `None` when the stream was
    /// stopped before any delta arrived.
    pub assistant_message_id: Option<String>,
    /// Full assistant text accumulated from deltas.
    pub content: String,
    /// Whether the generation was cancelled via [`ChatService::stop`].
    pub stopped: bool,
}

/// Authoritative accumulated text for one generation, shared with its local host.
///
/// Producers append before notifying observers. Readers recover the complete
/// ordered text even when an invalidation channel lags or has no subscribers.
#[derive(Default)]
pub struct TurnBuffer {
    state: Mutex<TurnBufferState>,
}

#[derive(Default)]
struct TurnBufferState {
    text: String,
    revision: u64,
}

impl TurnBuffer {
    /// Copy the current text and its monotonic producer revision atomically.
    pub fn snapshot(&self) -> (String, u64) {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (state.text.clone(), state.revision)
    }

    /// Read the producer revision without copying the accumulated text.
    pub fn revision(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .revision
    }

    fn append(&self, delta: &str) -> u64 {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.text.push_str(delta);
        state.revision += 1;
        state.revision
    }

    fn len(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .text
            .len()
    }

    fn since(&self, start: usize) -> String {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .text[start..]
            .to_string()
    }
}

/// Synchronous producer notification, called after the authoritative append.
///
/// The arguments are the new delta and the buffer revision. Hosts should use
/// this for invalidation and ordered cue parsing, not accumulate another copy.
pub type TurnObserver = Arc<dyn Fn(&str, u64) + Send + Sync>;

#[derive(Clone, Default)]
struct TurnProgress {
    buffer: Arc<TurnBuffer>,
    observer: Option<TurnObserver>,
}

struct AcceptedTurn {
    user_id: Option<String>,
    progress: TurnProgress,
}

struct TurnContext {
    card: Option<(String, AiriExtension)>,
    scope: SummaryScope,
    stream_idle: Option<Duration>,
}

/// Retrieval authority belongs to the accepted turn, never to a later
/// selection made while waiting for an image caption or a tool.
struct TurnRetrieval<'a> {
    query: &'a str,
    embedder: Arc<dyn Embedder>,
}

/// How often a running stream checks its stop flag while idle.
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Hard cap on tool-call round trips in one turn.
///
/// One round is a model completion that asked for a tool plus the `tools/call`
/// that satisfied it. Once the cap is reached the turn stops: the assistant
/// text collected so far is persisted and no further model call is made, so a
/// model that keeps asking for tools can never spin forever.
const MAX_TOOL_ROUNDS: usize = 8;

/// Estimated-token ceiling for a turn's prompt copy. Above it the newest
/// messages that fit [`WINNOW_TARGET_BUDGET_RATIO`] of this threshold are kept.
/// This bounds only the request sent to the provider: persisted messages and
/// sessions are never trimmed, deleted, or rewritten.
const HISTORY_PROMPT_TOKEN_THRESHOLD: usize = 12_000;

/// Top-k bound for semantic-memory evidence injected into a turn. Mirrors the
/// TS `searchEngine.evidenceLimit` default (`chat.ts:820`). The relevance
/// floor is resolved per card by [`retrieval_min_score`] and applied to the
/// search hits before they become grounding items (`chat.ts:825-828`).
const RETRIEVAL_TOP_K: usize = 6;

/// Fallback relevance floor when neither card path sets one (`chat.ts:827`).
const DEFAULT_RETRIEVAL_MIN_SCORE: f64 = 0.25;

/// Server-side instruction for the A2UI subset Flutter GenUI can render.
///
/// Applied only through the A2UI-capable turn methods, never on ordinary
/// chat turns or one-shot calls such as auto-titling. It never touches the
/// user's prompt text or persisted message content.
const A2UI_SYSTEM_PROMPT: &str = r#"Dynamic UI format (A2UI v0.9, Flutter GenUI basic catalog): when the user asks for a dynamic widget/UI, reply with A2UI JSON only (JSON lines or one fenced ```json block), no prose. Otherwise reply with plain text as usual.
Emit a createSurface message followed by an updateComponents message, both using the same surfaceId:
{"version":"v0.9","createSurface":{"surfaceId":"weather-card","catalogId":"https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json","sendDataModel":true}}
{"version":"v0.9","updateComponents":{"surfaceId":"weather-card","components":[{"id":"root","component":"Column","children":["headerText"]},{"id":"headerText","component":"Text","text":"..."}]}}
Rules: mint a new unique, stable, slug-like surfaceId per widget (e.g. "weather-card-2026-11-25"); reuse that exact surfaceId only when updating that same widget, never for a new one; never use a fixed id like "main". The root component id must be "root"; define each component once in updateComponents and connect them by id via children (never nest component objects); use only the no-asset basic catalog: Text, Column, Row, Button, Card, CheckBox, Divider, Icon, List, Modal, ChoicePicker, Slider, Tabs, TextField. No image, audio, or video."#;

/// A journal moment staged for intrusion into a future chat turn.
///
/// Mirrors the historical in-memory staging slot (`entryText` +
/// `timestamp`); producers stage through
/// [`ChatService::stage_journal_intrusion`]. The card's legacy
/// `pendingJournalMoment` field is a schema mirror only and is never
/// read as the live staging source.
#[derive(Debug, Clone, PartialEq)]
pub struct StagedJournalMoment {
    /// The journal entry text to reflect on.
    pub entry_text: String,
    /// Moment timestamp (unix ms).
    pub timestamp: i64,
}

/// An artistry moment staged for intrusion into a future chat turn.
///
/// Mirrors the historical in-memory staging slot (`prompt` +
/// `timestamp`); producers stage through
/// [`ChatService::stage_artistry_intrusion`]. The card's legacy
/// `pendingArtistryMoment` field is a schema mirror only and is never
/// read as the live staging source.
#[derive(Debug, Clone, PartialEq)]
pub struct StagedArtistryMoment {
    /// The image prompt that was just created.
    pub prompt: String,
    /// Moment timestamp (unix ms).
    pub timestamp: i64,
}

/// In-memory intrusion staging slots plus active per-turn leases,
/// mirroring the historical `pendingIntrusionStaging` /
/// `activeIntrusionLeases` pair (`intrusion-staging.ts` at `2382e6787`).
#[derive(Debug, Default)]
struct IntrusionStaging {
    /// Journal moment awaiting lease into a turn.
    journal: Option<StagedJournalMoment>,
    /// Artistry moment awaiting lease into a turn.
    artistry: Option<StagedArtistryMoment>,
    /// Leases keyed by turn lease id.
    leases: HashMap<String, IntrusionLease>,
}

/// Pending values that produced this turn's dream block. A replacement on
/// the same card belongs to a later turn, even if its text is identical.
#[derive(Debug)]
struct LeasedDream {
    card_id: String,
    chips: Option<Vec<String>>,
    timestamp: Option<f64>,
}

/// One turn's leased journal/artistry moments and injected dream, if any.
#[derive(Debug, Clone)]
struct IntrusionLease {
    /// Leased journal moment, when journal injection was enabled.
    journal: Option<StagedJournalMoment>,
    /// Leased artistry moment, when artistry injection was enabled.
    artistry: Option<StagedArtistryMoment>,
    dream: Option<Arc<LeasedDream>>,
}

/// Rollback guard for a turn's intrusion lease.
///
/// Armed immediately after leasing in `send_message_inner`; if the
/// turn returns (or errors) before `run_stream_for_turn` has resolved
/// the lease, dropping the guard rolls the lease back so staged
/// moments survive for the next turn. Once `run_stream_for_turn` owns
/// the lifecycle, commit/rollback there removes the lease, making
/// this guard's rollback a no-op — so a committed turn is never
/// resurrected and a rolled-back turn is never double-restored.
struct IntrusionRollbackGuard<'a> {
    /// Service holding the staging area.
    service: &'a ChatService,
    /// Leased turn key.
    turn_id: &'a str,
    /// Set once the handoff to `run_stream_for_turn` is complete.
    resolved: bool,
}

impl<'a> IntrusionRollbackGuard<'a> {
    /// Arm a guard for `turn_id` on `service`.
    fn arm(service: &'a ChatService, turn_id: &'a str) -> Self {
        Self {
            service,
            turn_id,
            resolved: false,
        }
    }

    /// Disarm after the run handoff has taken over lease resolution.
    fn resolve(&mut self) {
        self.resolved = true;
    }
}

impl Drop for IntrusionRollbackGuard<'_> {
    fn drop(&mut self) {
        if !self.resolved {
            self.service.rollback_turn_intrusions(self.turn_id);
        }
    }
}

/// Streaming chat service.
///
/// Cheap to clone; clones share the database, provider table, status table,
/// and event bus.
#[derive(Clone)]
pub struct ChatService {
    /// Shared database handle, used to read stored daily-summary context.
    db: Database,
    sessions: SessionRepo,
    messages: MessageRepo,
    /// Read access to `settings/local-llm` for the native llama.cpp provider.
    settings: SettingsRepo,
    /// LLM clients by provider id; checked before the static registry.
    pub providers: Arc<Mutex<HashMap<String, Arc<dyn ChatProvider>>>>,
    registry: ProviderRegistry,
    statuses: Arc<Mutex<HashMap<String, ChatStatus>>>,
    cancels: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    bus: broadcast::Sender<ChatEvent>,
    #[cfg(test)]
    retrieval_embedder: Option<Arc<dyn Embedder>>,
    /// Shared scratch tree for one-shot MCP stdio servers, removed on drop.
    mcp_scratch: Arc<Mutex<Option<std::path::PathBuf>>>,
    /// In-memory intrusion staging (journal/artistry) and active leases.
    /// Clones of the service share one staging area, like the historical
    /// module-level staging store.
    intrusions: Arc<Mutex<IntrusionStaging>>,
    /// Local hosts pin context once at admission instead of changing global selection.
    context: Option<Arc<TurnContext>>,
}

/// One MCP server connection opened for a turn.
///
/// The blocking `anima-mcp` clients are only ever used on a blocking thread;
/// this enum keeps the two transports behind one uniform surface.
enum ToolClient {
    /// A stdio server.
    Stdio(anima_mcp::McpStdioClient),
    /// A streamable-HTTP server.
    Http(anima_mcp::McpHttpClient),
}

impl ToolClient {
    /// Run the MCP `initialize` handshake.
    fn initialize(&mut self) -> std::result::Result<(), String> {
        match self {
            ToolClient::Stdio(client) => client.initialize().map(|_| ()).map_err(|e| e.to_string()),
            ToolClient::Http(client) => client.initialize().map(|_| ()).map_err(|e| e.to_string()),
        }
    }

    /// List the tools this server advertises.
    fn tools_list(&self) -> std::result::Result<Vec<anima_mcp::McpToolDescriptor>, String> {
        match self {
            ToolClient::Stdio(client) => client.tools_list().map_err(|e| e.to_string()),
            ToolClient::Http(client) => client.tools_list().map_err(|e| e.to_string()),
        }
    }

    /// Invoke one tool and return its structured result.
    fn tools_call(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> std::result::Result<anima_mcp::McpToolResult, String> {
        match self {
            ToolClient::Stdio(client) => client
                .tools_call(name, arguments)
                .map_err(|e| e.to_string()),
            ToolClient::Http(client) => client
                .tools_call(name, arguments)
                .map_err(|e| e.to_string()),
        }
    }

    /// Run the handshake, then list this server's tools.
    fn initialize_and_list(
        &mut self,
    ) -> std::result::Result<Vec<anima_mcp::McpToolDescriptor>, String> {
        self.initialize()?;
        self.tools_list()
    }

    /// Run the handshake, then invoke one tool.
    fn initialize_and_call(
        &mut self,
        name: &str,
        arguments: serde_json::Value,
    ) -> std::result::Result<anima_mcp::McpToolResult, String> {
        self.initialize()?;
        self.tools_call(name, arguments)
    }

    /// Shut the server down, consuming the client.
    fn close(self) {
        match self {
            ToolClient::Stdio(client) => client.close(),
            ToolClient::Http(client) => client.close(),
        }
    }
}

/// Owns a `ToolClient` so the server is shut down when the guard drops.
///
/// `anima-mcp`'s `close` takes `self`, which a `Drop` impl cannot do; the
/// guard moves the client out in `drop` and closes it there.
struct ToolClientGuard(Option<ToolClient>);

impl ToolClientGuard {
    fn new(client: ToolClient) -> Self {
        Self(Some(client))
    }

    fn with_mut<R>(&mut self, run: impl FnOnce(&mut ToolClient) -> R) -> R {
        run(self.0.as_mut().expect("tool client already closed"))
    }
}

impl Drop for ToolClientGuard {
    fn drop(&mut self) {
        if let Some(client) = self.0.take() {
            client.close();
        }
    }
}

impl Drop for ChatService {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.mcp_scratch.lock() {
            if let Some(dir) = guard.take() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }
}

/// One model completion that asked for a tool.
struct ToolRound {
    /// Assistant content produced before the calls (usually empty).
    content: String,
    /// The calls the model asked for.
    calls: Vec<anima_llm::ToolCall>,
}

// Remove only the leased fields from the selected envelope. SQLite copies
// untouched JSON tokens (including opaque integers beyond the u64 range).
fn clear_pending_dream_fields(
    connection: &rusqlite::Connection,
    card_id: &str,
    document: &str,
    wrapped: bool,
) -> Result<()> {
    let (chips, timestamp) = if wrapped {
        (
            "$.data.extensions.airi.dreamState.pendingDreamChips",
            "$.data.extensions.airi.dreamState.pendingDreamTimestamp",
        )
    } else {
        (
            "$.extensions.airi.dreamState.pendingDreamChips",
            "$.extensions.airi.dreamState.pendingDreamTimestamp",
        )
    };
    connection.execute(
        "update cards set document = json_remove(document, ?1, ?2), updated_at = ?3
         where id = ?4 and document = ?5",
        rusqlite::params![chips, timestamp, now_ms(), card_id, document],
    )?;
    Ok(())
}

/// Map one MCP tool descriptor onto the LLM-facing [`ToolSpec`].
///
/// MCP tool names are bare on the wire, but one turn can span several servers,
/// so the spec name is qualified as `server::tool` (the `TOOL_NAME_SEPARATOR`
/// convention) and split back apart on dispatch.
fn tool_spec_for(server: &str, tool: &anima_mcp::McpToolDescriptor) -> ToolSpec {
    ToolSpec::new(
        format!("{server}{}{}", anima_mcp::TOOL_NAME_SEPARATOR, tool.name),
        tool.description.clone().unwrap_or_default(),
        serde_json::Value::Object(tool.input_schema.clone()).to_string(),
    )
}

/// Split a qualified `server::tool` name back into its parts.
///
/// A name that was never qualified (a model echoing a bare name) keeps the
/// whole string as the tool and reports no server.
fn split_tool_name(name: &str) -> (Option<&str>, &str) {
    match name.split_once(anima_mcp::TOOL_NAME_SEPARATOR) {
        Some((server, tool)) if !server.is_empty() && !tool.is_empty() => (Some(server), tool),
        _ => (None, name),
    }
}

/// Render a `tools/call` result as the text of a `tool` message.
///
/// Text blocks are joined; a structured result is appended as compact JSON so
/// non-text tools stay usable. A tool-level failure is prefixed so the model
/// sees it instead of the turn silently dropping the call.
fn tool_result_text(result: &anima_mcp::McpToolResult) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    if result.is_error {
        out.push_str("tool error: ");
    }
    for (index, block) in result.content.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        match block {
            anima_mcp::McpToolContent::Text(text) => out.push_str(text),
            anima_mcp::McpToolContent::Other { content_type, raw } => {
                write!(out, "[{content_type}] {raw}").unwrap();
            }
        }
    }
    if let Some(structured) = &result.structured_content {
        if !result.content.is_empty() {
            out.push('\n');
        }
        write!(out, "{structured}").unwrap();
    }
    out
}

/// Parse a model-produced argument string into the object `tools/call` needs.
///
/// An empty or blank string means "no arguments" (`{}`). A non-object or
/// unparsable payload is returned as an error string rather than aborting the
/// turn, so the model can correct itself on the next round.
fn parse_tool_arguments(arguments: &str) -> std::result::Result<serde_json::Value, String> {
    let trimmed = arguments.trim();
    if trimmed.is_empty() {
        return Ok(serde_json::json!({}));
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(value @ serde_json::Value::Object(_)) => Ok(value),
        Ok(other) => Err(format!(
            "tool arguments must be a JSON object, got {}",
            match other {
                serde_json::Value::Array(_) => "an array",
                serde_json::Value::String(_) => "a string",
                serde_json::Value::Number(_) => "a number",
                serde_json::Value::Bool(_) => "a boolean",
                serde_json::Value::Null => "null",
                _ => "an unknown value",
            }
        )),
        Err(err) => Err(format!("tool arguments are not valid JSON: {err}")),
    }
}

/// Open one MCP server connection from its stored settings.
///
/// `scratch` is the service-wide scratch tree; it is created (and later
/// removed with the service) so stdio launchers that assume a writable working
/// directory have somewhere to land. HTTP servers use the stored bearer token
/// when one is configured.
fn open_tool_client(
    name: &str,
    server: &crate::settings::McpServerSettings,
    scratch: Option<&std::path::Path>,
) -> std::result::Result<ToolClient, String> {
    let transport = server.transport.trim().to_ascii_lowercase();
    match transport.as_str() {
        "http" | "https" | "streamable-http" | "streamable_http" | "remote" => {
            if server.url.trim().is_empty() {
                return Err(format!("MCP server `{name}` has no url"));
            }
            let token = (!server.token.is_empty()).then_some(server.token.as_str());
            let headers: Vec<(String, String)> = server
                .headers
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let headers = (!headers.is_empty()).then_some(headers);
            let client = anima_mcp::McpHttpClient::connect_with_auth_and_headers(
                &server.url,
                token,
                headers.as_deref(),
            )
            .map_err(|e| format!("MCP server `{name}`: {e}"))?;
            Ok(ToolClient::Http(client))
        }
        _ => {
            if server.command.trim().is_empty() {
                return Err(format!("MCP server `{name}` has no command"));
            }
            let configured_cwd = server.cwd.trim();
            let cwd_buf = if !configured_cwd.is_empty() {
                Some(std::path::PathBuf::from(configured_cwd))
            } else if let Some(root) = scratch {
                let dir = root.join(name);
                if let Err(err) = std::fs::create_dir_all(&dir) {
                    tracing::warn!("MCP server `{name}` cwd unavailable ({dir:?}): {err:#}");
                    None
                } else {
                    Some(dir)
                }
            } else {
                None
            };
            let args: Vec<&str> = server.args.iter().map(String::as_str).collect();
            let env: Vec<(String, String)> = server
                .env
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let env = (!env.is_empty()).then_some(env);
            let client = anima_mcp::McpStdioClient::spawn_with_cwd(
                &server.command,
                &args,
                env.as_deref(),
                cwd_buf.as_deref(),
            )
            .map_err(|e| format!("MCP server `{name}`: {e}"))?;
            Ok(ToolClient::Stdio(client))
        }
    }
}

/// Recover tool calls from a model that emitted them as text.
///
/// Some providers (and the native llama.cpp bridge) do not parse the
/// `tool_calls` wire shape and instead write the call as a JSON object in the
/// content, e.g. `{"name":"server::tool","arguments":{"city":"Kyoto"}}` or an
/// OpenAI-style `{"tool_calls":[{"id":…,"function":{"name":…,"arguments":…}}]}`.
/// This pulls those out so the loop still runs; anything unrecognized yields an
/// empty list, i.e. the text is treated as the final answer.
fn drain_tool_calls(content: &str) -> Vec<anima_llm::ToolCall> {
    let mut calls = Vec::new();
    for (start, _) in content.match_indices('{') {
        let tail = &content[start..];
        let Some(end) = matching_brace(tail) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&tail[..=end]) else {
            continue;
        };
        if let Some(call) = tool_call_from_value(&value) {
            calls.push(call);
            continue;
        }
        if let Some(nested) = value.get("tool_calls").and_then(|v| v.as_array()) {
            for item in nested {
                if let Some(call) = tool_call_from_value(item) {
                    calls.push(call);
                }
            }
        }
    }
    calls
}

/// Byte offset of the `}` matching the `{` at the start of `text`, or `None`.
///
/// String literals are skipped so braces inside quoted arguments do not end the
/// object early.
fn matching_brace(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    debug_assert_eq!(bytes.first(), Some(&b'{'));
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for (index, byte) in bytes.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// Map one decoded JSON object onto a [`anima_llm::ToolCall`], if it looks like one.
fn tool_call_from_value(value: &serde_json::Value) -> Option<anima_llm::ToolCall> {
    let object = value.as_object()?;
    // OpenAI wire shape: {"id": …, "function": {"name": …, "arguments": "…"}}
    if let Some(function) = object.get("function").and_then(|f| f.as_object()) {
        let name = function.get("name").and_then(|n| n.as_str())?;
        return Some(anima_llm::ToolCall {
            id: object
                .get("id")
                .and_then(|id| id.as_str())
                .map(str::to_string),
            name: name.to_string(),
            arguments: arguments_to_string(function.get("arguments")?),
        });
    }
    // Flat shape: {"name": …, "arguments": {…}}
    let name = object.get("name").and_then(|n| n.as_str())?;
    let arguments = object.get("arguments")?;
    Some(anima_llm::ToolCall {
        id: object
            .get("id")
            .and_then(|id| id.as_str())
            .map(str::to_string),
        name: name.to_string(),
        arguments: arguments_to_string(arguments),
    })
}

/// Render a tool-call `arguments` member as the string `tools/call` expects.
///
/// A JSON string is passed through (the model already serialized it); any other
/// JSON value is serialized compactly.
fn arguments_to_string(arguments: &serde_json::Value) -> String {
    match arguments {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

impl ChatService {
    /// Create a service with its own provider table.
    ///
    /// Clients must be registered via [`ChatService::register_client`];
    /// provider ids not present in the table are resolved through the static
    /// `anima_llm` registry and [`anima_llm::build_client`].
    pub fn new(db: Database) -> Self {
        Self::build(db, Arc::new(Mutex::new(HashMap::new())))
    }

    /// Create a service sharing an existing provider table (used by
    /// [`crate::AppCore`]).
    pub fn with_shared_providers(
        db: Database,
        providers: Arc<Mutex<HashMap<String, Arc<dyn ChatProvider>>>>,
    ) -> Self {
        Self::build(db, providers)
    }

    fn build(db: Database, providers: Arc<Mutex<HashMap<String, Arc<dyn ChatProvider>>>>) -> Self {
        let (bus, _) = broadcast::channel(64);
        let settings = SettingsRepo::new(db.clone());
        // One shared scratch tree for the stdio MCP servers this service spawns.
        let scratch = std::env::temp_dir().join(format!("airi-mcp-{}", new_id()));
        if let Err(err) = std::fs::create_dir_all(&scratch) {
            tracing::warn!("MCP stdio scratch directory unavailable ({scratch:?}): {err:#}");
        }
        Self {
            db: db.clone(),
            sessions: SessionRepo::new(db.clone()),
            messages: MessageRepo::new(db),
            settings,
            providers,
            registry: ProviderRegistry::new(),
            statuses: Arc::new(Mutex::new(HashMap::new())),
            cancels: Arc::new(Mutex::new(HashMap::new())),
            bus,
            #[cfg(test)]
            retrieval_embedder: None,
            mcp_scratch: Arc::new(Mutex::new(Some(scratch))),
            intrusions: Arc::new(Mutex::new(IntrusionStaging::default())),
            context: None,
        }
    }

    /// Pin one accepted turn's character and memory scope without modifying
    /// the stage's saved active card or another concurrent session's context.
    /// The idle timeout covers provider silence only; zero disables it.
    ///
    /// `None` explicitly means no character, not permission to reread the
    /// global selection after inference has started. Legacy hosts that do not
    /// call this method retain their existing active-card lookup behavior.
    pub fn with_turn_context(
        &self,
        card: Option<(String, AiriExtension)>,
        scope: SummaryScope,
        stream_idle_timeout_ms: u64,
    ) -> Self {
        let mut service = self.clone();
        service.context = Some(Arc::new(TurnContext {
            card,
            scope,
            stream_idle: (stream_idle_timeout_ms != 0)
                .then(|| Duration::from_millis(stream_idle_timeout_ms)),
        }));
        service
    }

    /// Subscribe to chat events.
    pub fn subscribe(&self) -> broadcast::Receiver<ChatEvent> {
        self.bus.subscribe()
    }

    /// Current status of a session (defaults to [`ChatStatus::Idle`]).
    pub fn status(&self, session_id: &str) -> ChatStatus {
        self.statuses
            .lock()
            .expect("status mutex poisoned")
            .get(session_id)
            .copied()
            .unwrap_or(ChatStatus::Idle)
    }

    /// Register an LLM client under a provider id, replacing any previous one.
    pub fn register_client(&self, provider_id: impl Into<String>, client: Arc<dyn ChatProvider>) {
        self.providers
            .lock()
            .expect("providers mutex poisoned")
            .insert(provider_id.into(), client);
    }

    /// Stage a journal moment for intrusion into the next enabled chat
    /// turn, replacing any previously staged journal moment.
    ///
    /// The moment is consumed only when the active card sets
    /// `extensions.airi.textJournal.injectJournalContext`; with
    /// injection disabled it stays pending here (never on the card).
    pub fn stage_journal_intrusion(&self, entry_text: impl Into<String>, timestamp: i64) {
        let moment = StagedJournalMoment {
            entry_text: entry_text.into(),
            timestamp,
        };
        self.intrusions
            .lock()
            .expect("intrusion mutex poisoned")
            .journal = Some(moment);
    }

    /// Stage a journal entry for intrusion only when it belongs to the
    /// active card's scope and that card opts into journal injection
    /// (`extensions.airi.textJournal.injectJournalContext`).
    ///
    /// An unscoped (`character_id: None`) entry stages for the active
    /// card; a scoped entry stages only when its `character_id` equals
    /// the active card id. Every other case (no readable active card,
    /// injection disabled, or an entry scoped to a different character)
    /// leaves the pending staging slot untouched.
    pub fn maybe_stage_journal_intrusion(
        &self,
        character_id: Option<&str>,
        entry_text: &str,
        timestamp: i64,
    ) {
        let Some((active_card_id, airi)) = self.active_card_and_airi() else {
            return;
        };
        if character_id.is_some_and(|id| id != active_card_id) {
            return;
        }
        let inject = airi
            .text_journal
            .as_ref()
            .and_then(|journal| journal.inject_journal_context)
            .unwrap_or(false);
        if !inject {
            return;
        }
        self.stage_journal_intrusion(entry_text, timestamp);
    }

    /// Stage an artistry moment for intrusion into the next enabled
    /// chat turn, replacing any previously staged artistry moment.
    ///
    /// The moment is consumed only when the active card sets
    /// `extensions.airi.artistry.injectArtistryContext`; with
    /// injection disabled it stays pending here (never on the card).
    pub fn stage_artistry_intrusion(&self, prompt: impl Into<String>, timestamp: i64) {
        let moment = StagedArtistryMoment {
            prompt: prompt.into(),
            timestamp,
        };
        self.intrusions
            .lock()
            .expect("intrusion mutex poisoned")
            .artistry = Some(moment);
    }

    /// The currently staged (not yet leased) journal moment, if any.
    pub fn pending_journal_intrusion(&self) -> Option<StagedJournalMoment> {
        self.intrusions
            .lock()
            .expect("intrusion mutex poisoned")
            .journal
            .clone()
    }

    /// The currently staged (not yet leased) artistry moment, if any.
    pub fn pending_artistry_intrusion(&self) -> Option<StagedArtistryMoment> {
        self.intrusions
            .lock()
            .expect("intrusion mutex poisoned")
            .artistry
            .clone()
    }

    /// Lease this turn's intrusion inputs for prompt building.
    ///
    /// Atomically moves only the enabled journal/artistry staging slots
    /// into a lease keyed by `turn_id` (the stable per-send key: the
    /// user message id, or a freshly minted id for trigger-only turns)
    /// and reports whether the active card's pending dream is being
    /// injected this turn. A repeat call for the same turn reuses the
    /// existing lease instead of leasing (or injecting) twice; tool
    /// rounds never rebuild the system prompt, so the lease is taken
    /// exactly once per send. When nothing is enabled or available no
    /// lease is recorded and `None` is returned.
    ///
    /// Disabled kinds are never leased: their staging slots stay
    /// pending untouched, mirroring the historical selective leasing.
    fn lease_turn_intrusions(
        &self,
        turn_id: &str,
        airi: &AiriExtension,
        dream: Option<Arc<LeasedDream>>,
    ) -> Option<IntrusionLease> {
        let mut staging = self.intrusions.lock().expect("intrusion mutex poisoned");
        if let Some(existing) = staging.leases.get(turn_id) {
            return Some(existing.clone());
        }
        let lease_journal = airi
            .text_journal
            .as_ref()
            .and_then(|journal| journal.inject_journal_context)
            .unwrap_or(false);
        let lease_artistry = airi
            .artistry
            .as_ref()
            .and_then(|artistry| artistry.inject_artistry_context)
            .unwrap_or(false);
        let journal = if lease_journal {
            staging.journal.take()
        } else {
            None
        };
        let artistry = if lease_artistry {
            staging.artistry.take()
        } else {
            None
        };
        if journal.is_none() && artistry.is_none() && dream.is_none() {
            return None;
        }
        let lease = IntrusionLease {
            journal,
            artistry,
            dream,
        };
        staging.leases.insert(turn_id.to_string(), lease.clone());
        Some(lease)
    }

    /// Permanently consume a turn's lease: leased journal/artistry
    /// moments are dropped, and a leased dream clears the pending
    /// dream fields on its card. Exactly-once: committing an unknown
    /// or already-resolved lease is a no-op, so a late non-fatal
    /// failure (auto-title, hooks) can never roll a committed turn back.
    fn commit_turn_intrusions(&self, turn_id: &str) {
        let lease = {
            let mut staging = self.intrusions.lock().expect("intrusion mutex poisoned");
            staging.leases.remove(turn_id)
        };
        let Some(lease) = lease else {
            return;
        };
        if let Some(dream) = lease.dream {
            self.clear_pending_dream(&dream);
        }
    }

    /// Roll a turn's lease back for retry on the next turn: leased
    /// journal/artistry moments return to their staging slots only
    /// when the slot is still free (a newer staged moment wins).
    /// Dream card fields are untouched — the pending dream stays on
    /// the card. Exactly-once and no-op after commit.
    fn rollback_turn_intrusions(&self, turn_id: &str) {
        let mut staging = self.intrusions.lock().expect("intrusion mutex poisoned");
        let Some(lease) = staging.leases.remove(turn_id) else {
            return;
        };
        if staging.journal.is_none() {
            staging.journal = lease.journal;
        }
        if staging.artistry.is_none() {
            staging.artistry = lease.artistry;
        }
    }

    /// Consume only the dream that was actually injected. Resolve the current
    /// envelope and compare both fields under the same lock as the narrow edit;
    /// a late turn cannot erase new chips or overwrite a newer card edit.
    fn clear_pending_dream(&self, leased: &LeasedDream) {
        let cleared = self.db.with_connection(|connection| {
            let document: String = connection.query_row(
                "select document from cards where id = ?1",
                [&leased.card_id],
                |row| row.get(0),
            )?;
            // As in parse_card_json, try the typed wrapper first. A flat card
            // can also have a vendor-owned `data.extensions` subdocument.
            let (wrapped, data) = match serde_json::from_str::<crate::cards::WrappedCard>(&document)
            {
                Ok(card) => (true, card.data),
                Err(_) => (
                    false,
                    serde_json::from_str::<crate::cards::CardData>(&document)?,
                ),
            };
            let Some(current) = data.extensions.airi.and_then(|airi| airi.dream_state) else {
                return Ok(());
            };
            if current.pending_dream_chips != leased.chips
                || current.pending_dream_timestamp != leased.timestamp
            {
                return Ok(());
            }
            clear_pending_dream_fields(connection, &leased.card_id, &document, wrapped)
        });
        // An already-persisted answer must survive a best-effort cleanup failure.
        if cleared.is_err() {
            tracing::warn!("pending-dream clear failed");
        }
    }

    /// Inject an embedder for semantic-memory retrieval (tests only).
    ///
    /// Production uses only the turn's own HTTP chat endpoint.
    #[cfg(test)]
    pub(crate) fn set_retrieval_embedder(&mut self, embedder: Arc<dyn Embedder>) {
        self.retrieval_embedder = Some(embedder);
    }

    /// Clone an eligible registered client from the shared table.
    pub fn provider(&self, provider_id: &str) -> Option<Arc<dyn ChatProvider>> {
        let client = self
            .providers
            .lock()
            .expect("providers mutex poisoned")
            .get(provider_id)
            .cloned()?;
        let _ = self.client_account(provider_id, true).ok()?;
        Some(client)
    }

    fn client_account(
        &self,
        target: &str,
        registered: bool,
    ) -> Result<Option<anima_store::StoredProvider>> {
        let repo = ProviderRepo::new(self.db.clone());
        let account = selected_account(&repo, target)?;
        // A bare injected client may serve a named-only profile, but never
        // lend the default account's authority to a named primary.
        if registered
            && !target.contains(':')
            && account
                .as_ref()
                .is_some_and(|row| !row.instance_id.is_empty())
        {
            anyhow::ensure!(
                repo.get_instance(target, "")?.is_none(),
                "provider unavailable"
            );
        }
        Ok(account)
    }

    fn card_provider<'a>(&self, target: &'a str) -> Result<(&'a str, ProviderConfig)> {
        let (family, _) = selection_parts(target).context("card provider unavailable")?;
        let registered = {
            let clients = self.providers.lock().expect("providers mutex poisoned");
            let exact = clients.contains_key(target);
            // Dispatch through the registry only when the family key cannot
            // substitute a different injected client for the requested row.
            anyhow::ensure!(
                exact || target == family || !clients.contains_key(family),
                "card provider unavailable"
            );
            exact
        };
        let Some(account) = self.client_account(target, registered)? else {
            anyhow::ensure!(
                registered || target == "llama-cpp-local",
                "card provider unavailable"
            );
            return Ok((target, ProviderConfig::default()));
        };
        // A stored audio or arbitrary custom id isn't itself a chat adapter.
        // Native custom chat accounts arrive already resolved by the runtime.
        anyhow::ensure!(
            registered
                || family == "llama-cpp-local"
                || self.registry.get(family).is_some_and(|def| def.compat.chat),
            "card provider unavailable"
        );
        let config = serde_json::from_value(account.config)
            .map_err(|_| anyhow!("card provider unavailable"))?;
        Ok((if registered { target } else { family }, config))
    }

    /// Return a copy of the service's static registry.
    pub fn registry(&self) -> ProviderRegistry {
        self.registry
    }

    /// Create a new untitled session ("New chat") and return it.
    pub fn new_session(&self) -> Result<StoredSession> {
        self.new_session_with_title("New chat")
    }

    /// Create a new session with an explicit title and return it.
    pub fn new_session_with_title(&self, title: &str) -> Result<StoredSession> {
        let id = new_id();
        self.sessions.create(&id, title)
    }

    /// Delete a session and its messages; cancels any in-flight generation.
    /// Returns `true` when the session existed.
    pub async fn delete_session(&self, id: String) -> Result<bool> {
        let _ = self.stop(id.clone()).await;
        let removed = self.sessions.delete(&id)?;
        self.statuses
            .lock()
            .expect("status mutex poisoned")
            .remove(&id);
        Ok(removed)
    }

    /// Request cancellation of the in-flight generation for `session_id`.
    ///
    /// Returns `true` when a generation was flagged; `false` when the session
    /// had nothing streaming. Cancellation is cooperative and takes effect at
    /// the next stream poll (see [`STOP_POLL_INTERVAL`]).
    pub async fn stop(&self, session_id: String) -> Result<bool> {
        let flag = self
            .cancels
            .lock()
            .expect("cancel mutex poisoned")
            .get(&session_id)
            .cloned();
        match flag {
            Some(flag) => {
                flag.store(true, Ordering::SeqCst);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Persists bounded
    /// attachment descriptors in the user message's `attachments` metadata.
    /// `persona` is the client-supplied joined persona prompt; it precedes the
    /// daemon-owned A2UI and grounding suffixes. `a2ui` opts into the same GenUI
    /// system instruction as the `a2ui` argument of [`Self::send_message_with_attachments`]. Image
    /// attachments are described by the turn's provider before the primary
    /// completion and injected as a turn-scoped `[IMAGE ANALYSIS]` grounding
    /// block, mirroring the TS forward hop (`chat.ts`): the persisted user
    /// row keeps its raw text, and a failed description degrades to an
    /// explicit unavailable-analysis block instead of failing the turn.
    /// `tools` is the turn's explicitly reviewed allowlist of qualified
    /// `server::tool` names; `None` keeps the turn tool-free and an empty list
    /// grants nothing. A reviewed name that no enabled server advertises fails
    /// the turn rather than silently narrowing what the user approved.
    /// `trigger_only` skips the user-row insert so the turn re-triggers
    /// generation over existing history; persona, grounding, and events
    /// are unchanged. Callers that do not set it keep the insert.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_message_with_attachments(
        &self,
        session_id: Option<&str>,
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
        text: &str,
        persona: &str,
        assistant_message_id: Option<&str>,
        cancel: Arc<AtomicBool>,
        a2ui: bool,
        tools: Option<&[String]>,
        attachments: &[anima_types::AttachmentDescriptor],
        trigger_only: bool,
        scene_hint: Option<&str>,
        server_web_search: bool,
    ) -> Result<StreamOutcome> {
        self.send_message_inner(
            session_id,
            provider_id,
            config,
            model,
            text,
            persona,
            assistant_message_id,
            cancel,
            a2ui,
            tools,
            server_web_search,
            attachments,
            trigger_only,
            scene_hint,
            None,
            None,
        )
        .await
    }

    /// Generate the reply to a user row already persisted by the local host.
    ///
    /// `current_user_id` identifies that row for prompt budgeting and intrusion
    /// leases; it is absent only for a true trigger-only turn. Attachment
    /// description and all prompt/tool policies use the same path as ordinary
    /// sends. The host must keep the session reserved through completion and
    /// register the supplied cancellation flag before returning acceptance.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_accepted_message_with_attachments(
        &self,
        session_id: &str,
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
        text: &str,
        persona: &str,
        assistant_message_id: &str,
        current_user_id: Option<&str>,
        cancel: Arc<AtomicBool>,
        a2ui: bool,
        tools: Option<&[String]>,
        attachments: &[anima_types::AttachmentDescriptor],
        trigger_only: bool,
        scene_hint: Option<&str>,
        server_web_search: bool,
        buffer: Arc<TurnBuffer>,
        observer: TurnObserver,
    ) -> Result<StreamOutcome> {
        let result = self
            .send_message_inner(
                Some(session_id),
                provider_id,
                config,
                model,
                text,
                persona,
                Some(assistant_message_id),
                cancel.clone(),
                a2ui,
                tools,
                server_web_search,
                attachments,
                trigger_only,
                scene_hint,
                None,
                Some(AcceptedTurn {
                    user_id: current_user_id.map(str::to_owned),
                    progress: TurnProgress {
                        buffer,
                        observer: Some(observer),
                    },
                }),
            )
            .await;
        self.unregister_cancel(session_id, &cancel);
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_message_inner(
        &self,
        session_id: Option<&str>,
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
        text: &str,
        persona: &str,
        assistant_message_id: Option<&str>,
        cancel: Arc<AtomicBool>,
        a2ui: bool,
        tools: Option<&[String]>,
        server_web_search: bool,
        attachments: &[anima_types::AttachmentDescriptor],
        trigger_only: bool,
        scene_hint: Option<&str>,
        tools_override: Option<Vec<ToolSpec>>,
        accepted: Option<AcceptedTurn>,
    ) -> Result<StreamOutcome> {
        let session_id = self.ensure_session(session_id.unwrap_or(""), text).await?;
        self.register_cancel(&session_id, &cancel);
        let (accepted_user_id, progress, already_accepted) = match accepted {
            Some(accepted) => (accepted.user_id, accepted.progress, true),
            None => (None, TurnProgress::default(), false),
        };
        let current_user_id = if already_accepted {
            accepted_user_id
        } else if !trigger_only {
            let user_message = StoredMessage {
                id: new_id(),
                session_id: session_id.clone(),
                role: "user".to_string(),
                content: text.to_string(),
                created_at: now_ms(),
                metadata: if attachments.is_empty() {
                    serde_json::json!({})
                } else {
                    crate::attachments::persisted_metadata(attachments)?
                },
            };
            self.messages.insert(&user_message)?;
            Some(user_message.id)
        } else {
            None
        };

        let preset = self
            .active_airi_extension()
            .and_then(|card| card.generation)
            .filter(|generation| generation.enabled)
            .unwrap_or_default();
        let target = preset
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        // Reject before vision, retrieval or tools. Never forward credentials
        // or an endpoint from a different provider to a card override.
        if is_retired_provider_id(provider_id) {
            self.unregister_cancel(&session_id, &cancel);
            anyhow::bail!("provider unavailable");
        }
        // An adapter name is not an account identity. Even an identically
        // spelled, explicit card selector must resolve its own saved account.
        let (provider_id, config) = if let Some(target) = target {
            match self.card_provider(target) {
                Ok(route) => route,
                Err(error) => {
                    self.unregister_cancel(&session_id, &cancel);
                    return Err(error);
                }
            }
        } else {
            (provider_id, config)
        };
        let model = preset
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .or_else(|| {
                target
                    .and(config.model.as_deref())
                    .filter(|m| !m.trim().is_empty())
            })
            .unwrap_or(model);
        let known = preset.known.unwrap_or_default();
        let retrieval = self.turn_retrieval(text, Some((provider_id, &config)));

        // VLM forward hop (TS `chat.ts` forward mode): describe each image
        // attachment with the turn provider and inject the analysis as
        // turn-scoped grounding. Runs after the user-row insert above, so
        // the bubble persists instantly; the analysis never mutates the
        // stored message, and `cap_prompt_history` stays text-only (images
        // stripped), so retries cannot double-inject. Trigger-only turns
        // carry no new attachments and skip the hop.
        let vlm_analysis = if trigger_only {
            None
        } else {
            let Some(analysis) = cancellable(
                &cancel,
                self.describe_attachments(provider_id, &config, model, attachments),
            )
            .await
            else {
                self.unregister_cancel(&session_id, &cancel);
                return Ok(stopped_before_stream(session_id));
            };
            analysis
        };

        let history = self.prompt_history(&session_id, None)?;
        let messages = cap_prompt_history(&history, current_user_id.as_deref());
        // Stable per-send turn key for the intrusion lease: the
        // inserted user row id (trigger-only turns mint a fresh one).
        // The system prompt is built once here; tool rounds reuse it,
        // so the lease is taken exactly once per send.
        let turn_id = current_user_id.clone().unwrap_or_else(new_id);
        // Armed before the prompt build leases: any error from the
        // build or tool collection below rolls the lease back here;
        // after `run_stream_for_turn` takes over, commit/rollback
        // there removes the lease and the guard disarms.
        let mut rollback_guard = IntrusionRollbackGuard::arm(self, &turn_id);
        let Some(system) = cancellable(
            &cancel,
            self.build_system_prompt_with_persona_for_turn(
                &session_id,
                retrieval,
                a2ui,
                persona,
                scene_hint,
                vlm_analysis.as_deref(),
                history,
                &turn_id,
            ),
        )
        .await
        else {
            self.unregister_cancel(&session_id, &cancel);
            return Ok(stopped_before_stream(session_id));
        };
        let system = system?;
        let mut tools = match tools {
            Some(allowed) => {
                let discovered = match tools_override {
                    Some(specs) => specs,
                    None => {
                        let Some(specs) = cancellable(&cancel, self.collect_tool_specs()).await
                        else {
                            self.unregister_cancel(&session_id, &cancel);
                            return Ok(stopped_before_stream(session_id));
                        };
                        specs
                    }
                };
                if let Some(name) = allowed
                    .iter()
                    .find(|name| !discovered.iter().any(|spec| &&spec.name == name))
                {
                    self.unregister_cancel(&session_id, &cancel);
                    anyhow::bail!("permitted tool `{name}` is unavailable");
                }
                discovered
                    .into_iter()
                    .filter(|spec| allowed.iter().any(|name| name == &spec.name))
                    .collect()
            }
            None => Vec::new(),
        };
        if server_web_search
            && is_openrouter_provider(provider_id, config.base_url.as_deref())
            && self.web_search_tool_allowed()
        {
            // Hosted OpenRouter search: advertise the hosted spec even on a
            // tools-disabled turn (the provider executes it server-side).
            // Fail-soft: any gate miss above leaves a plain text-only turn.
            tools.retain(|spec| spec.name != OPENROUTER_WEB_SEARCH_TOOL);
            tools.push(openrouter_web_search_spec());
        }
        let model = model.to_string();
        let outcome = self
            .run_stream_for_turn(
                session_id,
                assistant_message_id.map(str::to_string),
                provider_id,
                config,
                ChatRequest {
                    model,
                    messages,
                    system,
                    temperature: known.temperature,
                    top_p: known.top_p,
                    max_tokens: known.token_limit(),
                    tools,
                },
                cancel,
                Some(&turn_id),
                progress,
            )
            .await;
        rollback_guard.resolve();
        outcome
    }

    /// Load the active card id plus its `extensions.airi`, normalized
    /// from either the editor envelope or a spec-wrapped CC v2/v3
    /// document (the [`Self::active_airi_extension`] seam, with the id).
    fn active_card_and_airi(&self) -> Option<(String, AiriExtension)> {
        if let Some(context) = &self.context {
            return context.card.clone();
        }
        let cards = self
            .settings
            .get::<CardsSettings>(CardsSettings::KEY)
            .map_err(|e| {
                tracing::warn!("intrusions disabled: cards settings unreadable ({e:#})");
                e
            })
            .ok()??;
        if cards.active_card_id.is_empty() {
            return None;
        }
        let card = CardRepo::new(self.db.clone())
            .get(&cards.active_card_id)
            .map_err(|e| {
                tracing::warn!(
                    "intrusions disabled: active card {} unreadable ({e:#})",
                    cards.active_card_id
                );
                e
            })
            .ok()??;
        parse_card_json(card.document.as_bytes())
            .ok()
            .and_then(|card| card.airi_extension().cloned())
            .map(|airi| (cards.active_card_id, airi))
    }

    /// Load the active card's `extensions.airi`, normalized from either the
    /// editor envelope or a spec-wrapped CC v2/v3 document. Cards are stored
    /// verbatim, so both grounding gates parse through the same seam.
    fn active_airi_extension(&self) -> Option<AiriExtension> {
        self.active_card_and_airi().map(|(_, airi)| airi)
    }

    /// Card ACL for hosted web search, mirroring TS
    /// (`llm.ts:611-616`): `generation.known.allowedTools` must include
    /// `web_search` or `mcp_web_search`.
    fn web_search_tool_allowed(&self) -> bool {
        let Some(airi) = self.active_airi_extension() else {
            return false;
        };
        let allowed = airi
            .generation
            .as_ref()
            .and_then(|generation| generation.known.as_ref())
            .and_then(|known| known.allowed_tools.as_ref());
        let Some(allowed) = allowed else {
            return false;
        };
        allowed
            .iter()
            .any(|tool| tool == "web_search" || tool == "mcp_web_search")
    }

    /// Resolve the daemon `model-favorites` flag for a provider+model pair.
    ///
    /// Reads the opaque `settings/model-favorites` blob the daemon owns and
    /// matches mirroring TS `llm.ts:331-344`: exact model string, fuzzy
    /// provider (`-ai` suffix stripped, substring either way). Only an
    /// explicit boolean `serverWebSearch` counts; anything else is `false`.
    /// Fail-soft: an unreadable or malformed blob resolves to `false`.
    pub fn server_web_search_enabled(&self, provider_id: &str, model: &str) -> bool {
        if is_retired_provider_id(provider_id) {
            return false;
        }
        let blob: Option<serde_json::Value> = match self.settings.get(MODEL_FAVORITES_KEY) {
            Ok(value) => value,
            Err(err) => {
                tracing::warn!("model-favorites unreadable for serverWebSearch resolve: {err:#}");
                None
            }
        };
        let Some(blob) = blob else {
            return false;
        };
        favorite_server_web_search(
            blob.get("favorites"),
            provider_id,
            model,
            &ProviderRepo::new(self.db.clone()),
        )
    }

    /// Recent-topic grounding is opt-in per card, mirroring the TS
    /// `extensions.airi.groundingTopicsEnabled` check in chat.ts:841.
    fn grounding_topics_enabled(&self) -> bool {
        self.active_airi_extension()
            .and_then(|airi| airi.grounding_topics_enabled)
            .unwrap_or(false)
    }

    /// Semantic-memory grounding is opt-in per card, mirroring the TS
    /// `extensions.airi.groundingMemoryEnabled` check in chat.ts:790.
    fn grounding_memory_enabled(&self) -> bool {
        let Some(airi) = self.active_airi_extension() else {
            return false;
        };
        if airi.grounding_memory_enabled.unwrap_or(false) {
            return true;
        }
        // TS also enables retrieval through these three card paths
        // (chat.ts:790-793); a card using one of them must not be ignored.
        if airi
            .universe_rag
            .as_ref()
            .and_then(|rag| rag.enabled)
            .unwrap_or(false)
        {
            return true;
        }
        if airi.first_hop_processor == Some(crate::cards::AiriFirstHopProcessor::UniverseRag) {
            return true;
        }
        airi.cognition
            .as_ref()
            .and_then(|cognition| cognition.search_engine.as_ref())
            .and_then(|engine| engine.universe_rag_enabled)
            .unwrap_or(false)
    }

    fn turn_retrieval<'a>(
        &self,
        query: &'a str,
        route: Option<(&str, &ProviderConfig)>,
    ) -> Option<TurnRetrieval<'a>> {
        if query.trim().is_empty() || !self.grounding_memory_enabled() {
            return None;
        }
        #[cfg(test)]
        if let Some(embedder) = &self.retrieval_embedder {
            return Some(TurnRetrieval {
                query,
                embedder: embedder.clone(),
            });
        }
        // Only a wired HTTP chat adapter can authorize its own /embeddings
        // endpoint. An injected client or native engine may have an unrelated
        // historical URL in its row. A prompt preview has no route at all.
        let (provider_id, config) = route?;
        let def = self.registry.get(provider_id)?;
        if !def.compat.chat
            || (def.credential.requires_api_key()
                && config
                    .api_key
                    .as_deref()
                    .is_none_or(|key| key.trim().is_empty()))
            || self
                .providers
                .lock()
                .expect("providers mutex poisoned")
                .contains_key(provider_id)
        {
            return None;
        }
        let client = EmbeddingClient::from_provider_config(config, "").ok()?;
        Some(TurnRetrieval {
            query,
            embedder: Arc::new(client),
        })
    }

    /// [`Self::build_system_prompt_with_persona`] plus the per-turn
    /// intrusion lease: the lease is taken here, exactly once per send,
    /// under the stable `turn_id` key, and the leased blocks are
    /// appended after recent topics (preserving the historical
    /// climax → dream → journal → artistry order). Tool rounds reuse
    /// the already-built system prompt, so nothing double-injects.
    #[allow(clippy::too_many_arguments)]
    async fn build_system_prompt_with_persona_for_turn(
        &self,
        session_id: &str,
        retrieval: Option<TurnRetrieval<'_>>,
        a2ui: bool,
        persona: &str,
        scene_hint: Option<&str>,
        vlm_analysis: Option<&str>,
        history: Vec<StoredMessage>,
        turn_id: &str,
    ) -> Result<Option<String>> {
        let (dream_card_id, airi) = self
            .active_card_and_airi()
            .map(|(id, airi)| (Some(id), airi))
            .unwrap_or_else(|| (None, AiriExtension::default()));
        // Commit (not lease) clears the injected pair on the captured card.
        let dream_state = airi.dream_state.as_ref();
        let input = DreamIntrusionInput {
            inject_dream_context: dream_state.and_then(|d| d.inject_dream_context),
            pending_dream_chips: dream_state.and_then(|d| d.pending_dream_chips.clone()),
            pending_dream_timestamp: dream_state.and_then(|d| d.pending_dream_timestamp),
            template: dream_state.and_then(|d| d.dream_intrusion_prompt.clone()),
            now_ms: now_ms(),
        };
        let dream_prompt = format_dream_prompt(&input);
        let dream_injected = !dream_prompt.is_empty();
        let dream = dream_card_id.filter(|_| dream_injected).map(|card_id| {
            Arc::new(LeasedDream {
                card_id,
                chips: input.pending_dream_chips,
                timestamp: input.pending_dream_timestamp,
            })
        });
        let lease = self.lease_turn_intrusions(turn_id, &airi, dream);
        let mut intrusion_blocks: Vec<GroundingBlock> = Vec::new();
        if dream_injected {
            intrusion_blocks.push(GroundingBlock::Intrusion {
                text: format!("[INSPECTIVE DREAM STATE]\n{dream_prompt}"),
            });
        }
        if let Some(lease) = &lease {
            if let Some(moment) = &lease.journal {
                let text = format_journal_prompt(&JournalIntrusionInput {
                    inject_journal_context: airi
                        .text_journal
                        .as_ref()
                        .and_then(|j| j.inject_journal_context),
                    has_entry: Some(true),
                    entry_text: Some(moment.entry_text.clone()),
                    timestamp: Some(moment.timestamp as f64),
                    template: airi
                        .text_journal
                        .as_ref()
                        .and_then(|j| j.journal_intrusion_prompt.clone()),
                    now_ms: now_ms(),
                });
                if !text.is_empty() {
                    intrusion_blocks.push(GroundingBlock::Intrusion {
                        text: format!("[INSPECTIVE JOURNAL REFLECTION]\n{text}"),
                    });
                }
            }
            if let Some(moment) = &lease.artistry {
                let text = format_artistry_prompt(&ArtistryIntrusionInput {
                    inject_artistry_context: airi
                        .artistry
                        .as_ref()
                        .and_then(|a| a.inject_artistry_context),
                    has_entry: Some(true),
                    prompt: Some(moment.prompt.clone()),
                    template: airi
                        .artistry
                        .as_ref()
                        .and_then(|a| a.artistry_intrusion_prompt.clone()),
                });
                if !text.is_empty() {
                    intrusion_blocks.push(GroundingBlock::Intrusion {
                        text: format!("[INSPECTIVE ARTWORK AWARENESS]\n{text}"),
                    });
                }
            }
        }
        let grounding = self
            .build_system_prompt_inner(
                session_id,
                retrieval,
                a2ui,
                vlm_analysis,
                history,
                &intrusion_blocks,
            )
            .await?;
        let base = join_system_sections(persona, grounding.as_deref());
        match format_scene_hint_block(scene_hint) {
            Some(scene) => Ok(Some(match base {
                Some(base) => format!("{base}\n\n{scene}"),
                None => scene,
            })),
            None => Ok(base),
        }
    }

    /// Keep the transcript intact for display, but never feed failed or
    /// unsealed prefixes back into a request or recent-topic grounding. The
    /// just-finished answer is still pending while its host awaits auto-title.
    fn prompt_history(
        &self,
        session_id: &str,
        current_answer: Option<&str>,
    ) -> Result<Vec<StoredMessage>> {
        let mut history = self.messages.list(session_id)?;
        history.retain(|message| {
            message.role != "assistant"
                || match message
                    .metadata
                    .get("turnOutcome")
                    .and_then(serde_json::Value::as_str)
                {
                    Some("failed") => false,
                    Some("pending") => current_answer == Some(message.id.as_str()),
                    _ => true,
                }
        });
        Ok(history)
    }

    /// Assemble the turn's system prompt: the A2UI instruction when requested,
    /// the current datetime, and grounding (stored continuity, the card's
    /// eternal record, opt-in semantic memories, and recent topics).
    /// `query` is the current user turn, used for retrieval. Datetime is
    /// unconditional (TS `createDatetimeContext`), so ordinary turns now
    /// always carry a prompt; persona still precedes it (see
    /// `build_system_prompt_with_persona`).
    #[cfg(test)]
    async fn build_system_prompt(
        &self,
        session_id: &str,
        query: &str,
        a2ui: bool,
    ) -> Result<Option<String>> {
        let history = self.prompt_history(session_id, None)?;
        let retrieval = self.turn_retrieval(query, None);
        self.build_system_prompt_inner(session_id, retrieval, a2ui, None, history, &[])
            .await
    }

    async fn build_system_prompt_inner(
        &self,
        session_id: &str,
        retrieval: Option<TurnRetrieval<'_>>,
        a2ui: bool,
        vlm_analysis: Option<&str>,
        history: Vec<StoredMessage>,
        intrusion_blocks: &[GroundingBlock],
    ) -> Result<Option<String>> {
        let now_ms = now_ms();
        let days = recent_utc_day_keys(now_ms / 1000);
        // Continuity is best-effort: a locked/busy summary store must never
        // abort a turn or discard the user's message. One session lookup
        // and one scoped summary load feed both continuity and recent
        // topics. A missing dimension (unknown/unscoped session) admits
        // only global (NULL) rows for that dimension — never every row.
        let scope = self
            .context
            .as_ref()
            .map(|context| context.scope.clone())
            .unwrap_or_else(|| {
                self.sessions
                    .get(session_id)
                    .ok()
                    .flatten()
                    .map(|session| session_scope(&session))
                    .unwrap_or_default()
            });
        let summaries = SummaryRepo::new(self.db.clone());
        let mut day_rows: Vec<Vec<StoredSummary>> = Vec::with_capacity(days.len());
        for day in &days {
            match summaries.list_by_day(day) {
                Ok(rows) => day_rows.push(
                    rows.into_iter()
                        .filter(|row| prompt_summary_matches(&scope, row))
                        .collect(),
                ),
                Err(err) => {
                    tracing::warn!(
                        "short-term memory grounding: summary read failed for {day}: {err:#}"
                    );
                    day_rows.push(Vec::new());
                }
            }
        }
        let stmm = ShortTermMemoryService::new(self.db.clone());
        let context = stmm.build_context_from_day_rows(&days, &day_rows);
        // VLM forward analysis leads the grounding blocks (TS grounding
        // order), ahead of continuity; `assemble` applies the budget to it
        // like any other block. Turn-scoped: never persisted.
        let mut blocks = Vec::new();
        if let Some(analysis) = vlm_analysis {
            if !analysis.trim().is_empty() {
                blocks.push(GroundingBlock::Vlm {
                    analysis: analysis.to_string(),
                });
            }
        }
        if !context.is_empty() {
            blocks.push(GroundingBlock::ShortTermMemory { context });
        }

        // Eternal record (TS `createEternalRecordContext`): the active
        // card's milestones/lore, formatted by the lifetime formatter and
        // used verbatim. No record or empty sections push nothing.
        if let Some(record) = self
            .active_airi_extension()
            .and_then(|airi| airi.eternal_record)
        {
            if let Some(text) = format_eternal_record_block(&record) {
                blocks.push(GroundingBlock::LifetimeMemory { context: text });
            }
        }

        // TS injects retrieved memories only for cards that opt in
        // (chat.ts:790). Best-effort throughout: no provider, an empty index,
        // or a locked DB just skips the block and never aborts the turn.
        // Retrieved text is untrusted; `assemble` applies the 7000-char budget.
        if let Some(TurnRetrieval { query, embedder }) = retrieval {
            let retrieval = MemoryRetrieval::new(self.db.clone(), embedder);
            let min_score = retrieval_min_score(self.active_airi_extension().as_ref());
            match retrieval
                .search_scoped(query, None, RETRIEVAL_TOP_K, &scope)
                .await
            {
                Ok(hits) => {
                    // Wrapping hits as prompt-block text would nest the header.
                    let memories: Vec<SemanticMemoryItem> = hits
                        .into_iter()
                        // Even if a card asks for 0, zero-score hits are not evidence.
                        .filter(|hit| hit.score > 0.0 && (hit.score as f64) >= min_score)
                        .map(|hit| SemanticMemoryItem {
                            kind: Some(hit.kind),
                            content: hit.content,
                            ..SemanticMemoryItem::default()
                        })
                        .collect();
                    if !memories.is_empty() {
                        blocks.push(GroundingBlock::SemanticMemories { memories });
                    }
                }
                Err(err) => tracing::debug!("semantic memory grounding skipped: {err:#}"),
            }
        }

        // TS injects topics only for cards that opt in (chat.ts:841). Both
        // topic sources are best-effort for the same reason as continuity.
        if self.grounding_topics_enabled() {
            let turns: Vec<String> = history
                .into_iter()
                .filter(|m| m.role == "user" || m.role == "assistant")
                .map(|m| m.content)
                .collect();
            let mut summary_texts = Vec::new();
            // `days` and TS's `stmBlocks` are newest-first: index 0 gets the
            // best distance, so the newest day must be scored first. Reuses
            // the scoped rows loaded for continuity above; additionally
            // keep only rows distilled from this session (or legacy rows
            // with no source list).
            for rows in day_rows {
                summary_texts.extend(
                    rows.into_iter()
                        .filter(|s| {
                            s.source_session_ids.is_empty()
                                || s.source_session_ids.iter().any(|id| id == session_id)
                        })
                        .map(|s| s.content),
                );
            }
            // Echo chips (R-047 §4): the daemon store exists, so feed the
            // session's character chips into recent-topics. Phrases come
            // from each chip's `content` field when present (the TS shape),
            // else the raw payload; failures degrade to no chips.
            let echo_chips = {
                let character_id = scope.character_id.clone().unwrap_or_default();
                if character_id.is_empty() {
                    Vec::new()
                } else {
                    EchoService::new(self.db.clone())
                        .list(&character_id)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|chip| match &scope.universe_id {
                            // No universe in scope: admit only global chips.
                            None => chip.universe_id.is_none(),
                            // Universe supplied: match it or a global chip.
                            Some(universe_id) => {
                                chip.universe_id.is_none()
                                    || chip.universe_id.as_deref() == Some(universe_id.as_str())
                            }
                        })
                        .filter_map(|chip| {
                            serde_json::from_str::<serde_json::Value>(&chip.chip_json)
                                .ok()
                                .and_then(|v| {
                                    v.get("content")
                                        .and_then(|c| c.as_str())
                                        .map(str::to_string)
                                })
                                .or_else(|| Some(chip.chip_json.clone()))
                        })
                        .filter(|phrase| !phrase.trim().is_empty())
                        .collect()
                }
            };
            let topics = score_recent_topics(&RecentTopicsInput {
                turns,
                summaries: summary_texts,
                echo_chips,
            });
            if !topics.is_empty() {
                blocks.push(GroundingBlock::RecentTopics { topics });
            }
        }

        // Intrusions (climax → dream → journal → artistry) follow recent
        // topics, preserving the historical relative order; the scene
        // hint still appends after all grounding.
        blocks.extend(intrusion_blocks.iter().cloned());

        let grounding = if blocks.is_empty() {
            String::new()
        } else {
            // STMM is a single block holding up to three daily summaries with
            // its own per-day budget; TS's generic 2500-char per-block cap
            // would discard the newest day, so let the whole total budget through.
            assemble(
                &blocks,
                GroundingBudget {
                    max_per_block_chars: 7000,
                    ..GroundingBudget::default()
                },
            )
        };
        // Datetime mirrors TS `createDatetimeContext` (unconditional,
        // 24-line provider): ISO-8601 UTC plus the locale rendering as
        // `YYYY-MM-DD HH:MM:SS UTC`. Sits after the A2UI instruction and
        // before grounding, so persona → A2UI → grounding order is kept.
        let datetime = format_datetime_block(now_ms);
        let mut system = if a2ui {
            A2UI_SYSTEM_PROMPT.to_string()
        } else {
            String::new()
        };
        if !system.is_empty() {
            system.push_str("\n\n");
        }
        system.push_str(&datetime);
        if !grounding.is_empty() {
            system.push_str("\n\n");
            system.push_str(&grounding);
        }
        Ok(Some(system))
    }

    /// Stream a completion over an explicit message list.
    ///
    /// Unlike [`ChatService::send_message_with_attachments`], this does **not** persist any
    /// user message; the caller owns the history. The session is created on
    /// demand when `session` is empty or unknown. The assistant reply is
    /// persisted and events are broadcast exactly as in `send_message_with_attachments`.
    pub async fn stream(
        &self,
        session: String,
        provider_id: String,
        config: ProviderConfig,
        model: String,
        messages: Vec<ChatMessage>,
        cancel: Arc<AtomicBool>,
    ) -> Result<StreamOutcome> {
        let request = ChatRequest {
            model,
            messages,
            system: None,
            temperature: None,
            top_p: None,
            max_tokens: None,
            tools: Vec::new(),
        };
        self.stream_inner(session, provider_id, config, request, cancel)
            .await
    }

    async fn stream_inner(
        &self,
        session: String,
        provider_id: String,
        config: ProviderConfig,
        request: ChatRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<StreamOutcome> {
        let session_id = self.ensure_session(&session, "New chat").await?;
        self.register_cancel(&session_id, &cancel);
        self.run_stream(session_id, None, &provider_id, config, request, cancel)
            .await
    }

    /// Load the session or create it on demand. The session lookup/create
    /// is synchronous SQLite, so it runs on a blocking thread.
    async fn ensure_session(&self, session_id: &str, title_hint: &str) -> Result<String> {
        let sessions = self.sessions.clone();
        let session_id = session_id.to_string();
        let title_hint = title_hint.to_string();
        tokio::task::spawn_blocking(move || {
            if !session_id.is_empty() {
                if let Some(existing) = sessions.get(&session_id)? {
                    return Ok(existing.id);
                }
            }
            let title: String = title_hint.chars().take(48).collect();
            let title = title.trim();
            let id = new_id();
            let session =
                sessions.create(&id, if title.is_empty() { "New chat" } else { title })?;
            Ok(session.id)
        })
        .await?
    }

    fn set_status(&self, session_id: &str, status: ChatStatus) {
        self.statuses
            .lock()
            .expect("status mutex poisoned")
            .insert(session_id.to_string(), status);
        let _ = self.bus.send(ChatEvent::StatusChanged {
            session: session_id.to_string(),
            status,
        });
    }

    async fn resolve_client(
        &self,
        provider_id: &str,
        config: ProviderConfig,
    ) -> Result<Arc<dyn ChatProvider>> {
        resolve_provider(
            &self.providers,
            &self.registry,
            provider_id,
            config,
            Some(&self.settings),
        )
        .await
    }

    /// Install the caller's flag as this session's active turn cancel.
    ///
    /// Call this before spawning a background turn so a cancel arriving right
    /// after the send ack already reaches the generation. The same `Arc` must
    /// be passed into `send_message_with_attachments` / `stream`.
    pub fn register_cancel(&self, session_id: &str, cancel: &Arc<AtomicBool>) {
        self.cancels
            .lock()
            .expect("cancel mutex poisoned")
            .insert(session_id.to_string(), cancel.clone());
    }

    /// Remove `session_id`'s cancel flag only if it still points to `cancel`.
    ///
    /// Prevents an earlier turn's cleanup from clobbering a newer queued turn's
    /// cancel handle registered for the same session.
    pub fn unregister_cancel(&self, session_id: &str, cancel: &Arc<AtomicBool>) {
        let mut guard = self.cancels.lock().expect("cancel mutex poisoned");
        if guard
            .get(session_id)
            .is_some_and(|existing| Arc::ptr_eq(existing, cancel))
        {
            guard.remove(session_id);
        }
    }

    /// Build the turn's `ToolSpec` list from the daemon's MCP servers.
    ///
    /// Reads `settings/mcp` (`{ name: McpServerSettings }`) and keeps only
    /// servers with `enabled` set. Each server is connected once, initialised
    /// and asked for its tools on a blocking thread; the whole sweep is
    /// best-effort, so an unreachable server (or a locked settings row) only
    /// drops its own tools instead of failing the turn. Tool names are
    /// qualified as `server::tool` so several servers can coexist.
    async fn collect_tool_specs(&self) -> Vec<ToolSpec> {
        let servers: McpSettings = match self.settings.get(McpSettings::KEY) {
            Ok(Some(servers)) => servers,
            Ok(None) => return Vec::new(),
            Err(err) => {
                tracing::warn!(
                    "MCP tools disabled for this turn: settings/mcp unreadable ({err:#})"
                );
                return Vec::new();
            }
        };
        let enabled: Vec<(String, crate::settings::McpServerSettings)> = servers
            .into_iter()
            .filter(|(_, server)| server.enabled)
            .collect();
        if enabled.is_empty() {
            return Vec::new();
        }
        let scratch = self.mcp_scratch.lock().ok().and_then(|guard| guard.clone());
        let mut specs = Vec::new();
        for (name, server) in enabled {
            let scratch = scratch.clone();
            let owned_name = name.clone();
            let tools = tokio::task::spawn_blocking(move || {
                let mut guard = ToolClientGuard::new(open_tool_client(
                    &owned_name,
                    &server,
                    scratch.as_deref(),
                )?);
                guard.with_mut(ToolClient::initialize_and_list)
            })
            .await;
            match tools {
                Ok(Ok(descriptors)) => {
                    specs.extend(descriptors.iter().map(|tool| tool_spec_for(&name, tool)))
                }
                Ok(Err(err)) => {
                    tracing::warn!("MCP server `{name}` contributed no tools: {err}")
                }
                Err(err) => tracing::warn!("MCP server `{name}` tool listing failed: {err}"),
            }
        }
        specs
    }

    /// Execute one model tool call and render the `tool` message content.
    ///
    /// The lookup uses the advertised specs, so a model inventing a name is
    /// answered with an error message the model can react to instead of
    /// reaching a server. Blocking MCP I/O runs on a blocking thread.
    async fn run_tool_call(&self, name: &str, arguments: &str, specs: &[ToolSpec]) -> String {
        let Some(spec) = specs.iter().find(|spec| spec.name == name) else {
            let known: Vec<&str> = specs.iter().map(|spec| spec.name.as_str()).collect();
            return format!(
                "tool error: unknown tool `{name}`; available tools: {}",
                known.join(", ")
            );
        };
        let arguments = match parse_tool_arguments(arguments) {
            Ok(arguments) => arguments,
            Err(err) => return format!("tool error: {err}"),
        };
        let (server_name, bare_name) = split_tool_name(&spec.name);
        let server_name = server_name.unwrap_or_default().to_string();
        let settings = match self.settings.get::<McpSettings>(McpSettings::KEY) {
            Ok(Some(settings)) => settings,
            Ok(None) => return format!("tool error: no MCP server `{server_name}` configured"),
            Err(err) => return format!("tool error: settings/mcp unreadable ({err:#})"),
        };
        let Some(server) = settings.get(&server_name) else {
            return format!("tool error: no MCP server `{server_name}` configured");
        };
        if !server.enabled {
            return format!("tool error: MCP server `{server_name}` is disabled");
        }
        let tool = bare_name.to_string();
        let served = server.clone();
        let scratch = self.mcp_scratch.lock().ok().and_then(|guard| guard.clone());
        let attempt = tokio::task::spawn_blocking(move || {
            let mut guard =
                ToolClientGuard::new(open_tool_client(&server_name, &served, scratch.as_deref())?);
            guard.with_mut(|client| client.initialize_and_call(&tool, arguments))
        })
        .await;
        match attempt {
            Ok(Ok(result)) => tool_result_text(&result),
            Ok(Err(err)) => format!("tool error: {err}"),
            Err(err) => format!("tool error: tool call task failed: {err}"),
        }
    }

    /// Drain one model stream, returning its text, finish reason and tool calls.
    ///
    /// Returns `Ok(None)` when cancelled, retaining all already-produced text
    /// in the shared buffer. An empty `calls` list means a normal answer.
    #[allow(clippy::type_complexity)]
    async fn stream_completion(
        &self,
        session_id: &str,
        assistant_message_id: &str,
        client: Arc<dyn ChatProvider>,
        request: ChatRequest,
        cancel: &AtomicBool,
        progress: &TurnProgress,
    ) -> Result<Option<(ToolRound, Option<String>)>> {
        // Opening the stream and receiving its first useful chunk share one
        // idle window. A new tool round starts a new window, not a turn limit.
        let mut idle = self
            .context
            .as_ref()
            .and_then(|context| context.stream_idle)
            .map(|limit| (tokio::time::Instant::now(), limit));
        let Some(stream) = stream_wait(cancel, idle, client.stream(request)).await? else {
            return Ok(None);
        };
        let mut stream = stream?;
        let round_start = progress.buffer.len();
        let mut finish_reason: Option<String> = None;
        let mut calls: Vec<anima_llm::ToolCall> = Vec::new();

        loop {
            let Some(maybe) = stream_wait(cancel, idle, stream.next()).await? else {
                return Ok(None);
            };
            match maybe {
                Some(Ok(chunk)) => {
                    if let Some((last, _)) = &mut idle {
                        if !chunk.delta.is_empty() || !chunk.tool_calls.is_empty() {
                            *last = tokio::time::Instant::now();
                        }
                    }
                    // The chunk has already arrived: append it before honouring a
                    // cancellation so a stop can never discard text the provider
                    // delivered (the caller persists whatever the buffer holds).
                    if !chunk.delta.is_empty() {
                        let revision = progress.buffer.append(&chunk.delta);
                        if let Some(observer) = &progress.observer {
                            observer(&chunk.delta, revision);
                        }
                        let _ = self.bus.send(ChatEvent::Delta {
                            session: session_id.to_string(),
                            message: assistant_message_id.to_string(),
                            delta: chunk.delta,
                        });
                    }
                    for call in chunk.tool_calls {
                        match calls
                            .iter_mut()
                            .find(|pending| pending.id.is_some() && pending.id == call.id)
                        {
                            Some(pending) => pending.arguments.push_str(&call.arguments),
                            None => calls.push(call),
                        }
                    }
                    if let Some(reason) = chunk.finish_reason {
                        finish_reason = Some(reason);
                        // A terminal chunk seals the model turn; providers that
                        // never close their body must not hold the turn open.
                        break;
                    }
                }
                Some(Err(err)) => return Err(anyhow!(err).context("llm stream failed")),
                None => break,
            }
        }
        drop(stream);

        let asked_for_tools = finish_reason
            .as_deref()
            .is_some_and(|reason| reason.eq_ignore_ascii_case("tool_calls"));
        // Only tool history needs a per-round copy; the final answer is read
        // directly from the one authoritative buffer at persistence.
        let content = if asked_for_tools || !calls.is_empty() {
            progress.buffer.since(round_start)
        } else {
            String::new()
        };
        if asked_for_tools && calls.is_empty() {
            calls = drain_tool_calls(&content);
        }
        Ok(Some((ToolRound { content, calls }, finish_reason)))
    }

    /// The host reserves an ID, not a placeholder. Never rewrite a prior row
    /// if a caller supplies an ID already owned by any conversation.
    fn persist_assistant(
        &self,
        session_id: &str,
        assistant_message_id: &str,
        provider_id: &str,
        content: &str,
        finish_reason: Option<&str>,
        turn_outcome: &str,
    ) -> Result<()> {
        let message = StoredMessage {
            id: assistant_message_id.to_string(),
            session_id: session_id.to_string(),
            role: "assistant".to_string(),
            content: content.to_string(),
            created_at: now_ms(),
            metadata: serde_json::json!({
                "providerId": provider_id,
                "finishReason": finish_reason,
                "turnOutcome": turn_outcome,
            }),
        };
        self.messages.insert(&message)
    }

    async fn run_stream(
        &self,
        session_id: String,
        assistant_message_id: Option<String>,
        provider_id: &str,
        config: ProviderConfig,
        request: ChatRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<StreamOutcome> {
        self.run_stream_for_turn(
            session_id,
            assistant_message_id,
            provider_id,
            config,
            request,
            cancel,
            None,
            TurnProgress::default(),
        )
        .await
    }

    /// [`Self::run_stream`] with the turn's intrusion lease id: any
    /// error escaping `run_stream_inner` rolls the lease back for the
    /// next turn (commit inside the inner function is final, so this
    /// rollback is a no-op for turns that already persisted a reply).
    #[allow(clippy::too_many_arguments)]
    async fn run_stream_for_turn(
        &self,
        session_id: String,
        assistant_message_id: Option<String>,
        provider_id: &str,
        config: ProviderConfig,
        request: ChatRequest,
        cancel: Arc<AtomicBool>,
        turn_id: Option<&str>,
        progress: TurnProgress,
    ) -> Result<StreamOutcome> {
        let assistant_message_id = assistant_message_id.unwrap_or_else(new_id);
        self.set_status(&session_id, ChatStatus::Streaming);

        let result = self
            .run_stream_inner_for_turn(
                &session_id,
                &assistant_message_id,
                provider_id,
                config,
                request,
                &cancel,
                turn_id,
                &progress,
            )
            .await;

        self.unregister_cancel(&session_id, &cancel);

        match result {
            Ok(outcome) => {
                self.set_status(&session_id, ChatStatus::Idle);
                Ok(outcome)
            }
            Err(err) => {
                if let Some(turn_id) = turn_id {
                    self.rollback_turn_intrusions(turn_id);
                }
                self.set_status(&session_id, ChatStatus::Error);
                let _ = self.bus.send(ChatEvent::Error {
                    session: session_id.clone(),
                    message: format!("{err:#}"),
                });
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_stream_inner_for_turn(
        &self,
        session_id: &str,
        assistant_message_id: &str,
        provider_id: &str,
        config: ProviderConfig,
        mut request: ChatRequest,
        cancel: &AtomicBool,
        turn_id: Option<&str>,
        progress: &TurnProgress,
    ) -> Result<StreamOutcome> {
        // Captured before `resolve_client` consumes `config` and the loop
        // consumes `request` — needed for the post-reply auto-title call.
        let config_for_title = config.clone();
        let model_for_title = request.model.clone();
        let Some(client) = cancellable(cancel, self.resolve_client(provider_id, config)).await
        else {
            return Ok(stopped_before_stream(session_id.to_string()));
        };
        let client = client?;

        let mut finish_reason: Option<String> = None;
        let mut failure = None;
        let mut stopped = false;
        // Tool rounds already executed; the cap bounds both the model calls
        // and the `tools/call`s a single turn can make.
        let mut rounds = 0usize;

        loop {
            // Only the history grows between rounds; model, system and tools
            // are identical on every re-issue.
            let round_request = request.clone();
            let round = self
                .stream_completion(
                    session_id,
                    assistant_message_id,
                    client.clone(),
                    round_request,
                    cancel,
                    progress,
                )
                .await;
            let (mut round, reason) = match round {
                Ok(Some(round)) => round,
                Ok(None) => {
                    stopped = true;
                    break;
                }
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            };
            // A tool request may also contain a streamed text preamble.
            if round.calls.is_empty() {
                finish_reason = reason.or(Some("stop".to_string()));
                break;
            }
            if rounds >= MAX_TOOL_ROUNDS {
                // Cap reached: keep the text collected so far and stop instead
                // of re-issuing the request forever.
                finish_reason = Some("tool_calls".to_string());
                tracing::warn!(
                    "tool-call cap ({MAX_TOOL_ROUNDS}) reached in session {session_id}; ending turn"
                );
                break;
            }
            rounds += 1;
            self.set_status(session_id, ChatStatus::WaitingOnTool);
            // Hosted search has no client result and must not leave an orphan call.
            round
                .calls
                .retain(|call| call.name != OPENROUTER_WEB_SEARCH_TOOL);
            if !round.calls.is_empty() || !round.content.is_empty() {
                let mut assistant = ChatMessage::text(Role::Assistant, round.content);
                assistant.tool_calls = round.calls;
                request.messages.push(assistant);
                let index = request.messages.len() - 1;
                for i in 0..request.messages[index].tool_calls.len() {
                    if cancel.load(Ordering::SeqCst) {
                        stopped = true;
                        break;
                    }
                    let call = &request.messages[index].tool_calls[i];
                    let Some(result) = cancellable(
                        cancel,
                        self.run_tool_call(&call.name, &call.arguments, &request.tools),
                    )
                    .await
                    else {
                        stopped = true;
                        break;
                    };
                    let mut message = ChatMessage::text(Role::Tool, result);
                    message.tool_call_id = call.id.clone();
                    request.messages.push(message);
                }
            }
            if stopped {
                break;
            }
            self.set_status(session_id, ChatStatus::Streaming);
        }

        stopped |= cancel.load(Ordering::SeqCst);
        let (content, _) = progress.buffer.snapshot();
        if stopped {
            // Stop also wins if an in-flight provider poll returned an error.
            failure = None;
        } else if content.trim().is_empty() {
            return Err(failure.unwrap_or_else(|| anyhow!("provider returned an empty reply")));
        }
        let persisted_id = if content.is_empty() {
            None
        } else {
            self.persist_assistant(
                session_id,
                assistant_message_id,
                provider_id,
                &content,
                finish_reason.as_deref(),
                if progress.observer.is_some() {
                    "pending"
                } else if stopped {
                    "cancelled"
                } else if failure.is_some() {
                    "failed"
                } else {
                    "complete"
                },
            )?;
            // A failed prefix is durable, not a successful completion. The
            // caller reports the error and releases any leased intrusions.
            if let Some(error) = failure {
                return Err(error);
            }
            let _ = self.bus.send(ChatEvent::MessageDone {
                session: session_id.to_string(),
                message: assistant_message_id.to_string(),
            });
            Some(assistant_message_id.to_string())
        };

        // Intrusion lease resolution, exactly once, at the persistence
        // boundary: a persisted partial (including a user-stopped turn
        // with content) commits — leased moments are consumed and a
        // leased dream clears its card fields. An empty generation
        // (including stop-with-no-content) rolls back so the moments
        // intrude on the next turn instead. Errors past this point
        // (persist failure above, auto-title below) never roll a
        // committed lease back.
        if let Some(turn_id) = turn_id {
            if persisted_id.is_some() {
                self.commit_turn_intrusions(turn_id);
            } else {
                self.rollback_turn_intrusions(turn_id);
            }
        }

        // After the assistant's first reply completes, rename a default
        // "New chat" session via a bounded LLM call. Failure keeps the
        // existing title; an unconfigured provider skips silently.
        if persisted_id.is_some() && !stopped {
            match cancellable(
                cancel,
                self.maybe_auto_title(
                    session_id,
                    provider_id,
                    config_for_title,
                    &model_for_title,
                    persisted_id.as_deref(),
                ),
            )
            .await
            {
                Some(Ok(_)) => {}
                Some(Err(err)) => {
                    tracing::warn!("auto-title failed; keeping existing title: {err:#}")
                }
                None => stopped = true,
            }
        }

        Ok(StreamOutcome {
            session_id: session_id.to_string(),
            assistant_message_id: persisted_id,
            content,
            stopped,
        })
    }

    /// Auto-title a session whose title is still the empty/default
    /// "New chat" placeholder, using the same provider/model that produced
    /// the assistant reply.
    ///
    /// Renames only on the session's first assistant reply; a custom title,
    /// an assistant-count other than 1, an unresolvable provider, or any
    /// provider failure (including a 10s timeout) keeps the existing title.
    /// Returns `true` when the title was changed.
    async fn maybe_auto_title(
        &self,
        session_id: &str,
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
        current_answer: Option<&str>,
    ) -> Result<bool> {
        let session = self
            .sessions
            .get(session_id)?
            .with_context(|| format!("session vanished during auto-title: {session_id}"))?;
        if !is_default_title(&session.title) {
            return Ok(false);
        }

        let history = self.prompt_history(session_id, current_answer)?;
        let assistant_count = history.iter().filter(|m| m.role == "assistant").count();
        if assistant_count != 1 {
            return Ok(false);
        }

        let first_user = history
            .iter()
            .find(|m| m.role == "user")
            .map(|m| m.content.trim())
            .unwrap_or("");
        let first_assistant = history
            .iter()
            .find(|m| m.role == "assistant")
            .map(|m| m.content.trim())
            .unwrap_or("");
        let excerpt = |text: &str| text.chars().take(1000).collect::<String>();
        let transcript = format!(
            "User: {}\n\nAssistant: {}",
            excerpt(first_user),
            excerpt(first_assistant)
        );

        let messages = vec![
            ChatMessage {
                role: Role::System,
                content: "You write short, specific conversation titles. Reply with a 3-5 word title for this conversation. No quotes, no trailing punctuation, no preamble.".to_string(),
                tool_call_id: None,
                tool_calls: Vec::new(),
                images: Vec::new(),
            },
            ChatMessage {
                role: Role::User,
                content: format!("Reply with a 3-5 word title for this conversation.\n\n{transcript}"),
                tool_call_id: None,
                tool_calls: Vec::new(),
                images: Vec::new(),
            },
        ];
        let request = ChatRequest {
            model: model.to_string(),
            messages,
            system: None,
            temperature: None,
            top_p: None,
            max_tokens: Some(32),
            tools: Vec::new(),
        };

        // Provider unconfigured or missing credentials: skip silently and
        // keep the existing title.
        let client = match resolve_provider(
            &self.providers,
            &self.registry,
            provider_id,
            config,
            Some(&self.settings),
        )
        .await
        {
            Ok(client) => client,
            Err(err) => {
                tracing::debug!("auto-title skipped (provider unavailable): {err:#}");
                return Ok(false);
            }
        };
        let work = collect_completion(&*client, request);
        let raw = match tokio::time::timeout(AUTO_TITLE_TIMEOUT, work).await {
            Ok(result) => result?,
            Err(_) => {
                anyhow::bail!("title completion timed out after {AUTO_TITLE_TIMEOUT:?}")
            }
        };

        let title = sanitize_title(&raw);
        if title.is_empty() {
            return Ok(false);
        }

        // Even a different spelling of the placeholder may be a manual rename.
        self.sessions
            .update_title_if_unchanged(session_id, &session.title, &title)
    }

    /// Bounded one-shot completion (`llm.complete`): caller messages over the
    /// resolved provider, no session/persona/grounding/tools/persistence.
    ///
    /// On top of the auto-title primitive ([`resolve_provider`] +
    /// [`collect_completion`] under a timeout): structured mode appends a
    /// schema instruction, extracts the first balanced JSON object, and
    /// parses it; a parse failure errors without leaking the raw text.
    pub async fn complete(
        &self,
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
        request: anima_types::LlmCompleteRequest,
    ) -> Result<anima_types::LlmCompleteReply> {
        let format = request
            .response_format
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("text")
            .to_ascii_lowercase();
        let want_json = format == "json" || request.schema.is_some();
        let temperature = request.temperature.and_then(|t| {
            if t.is_finite() {
                Some(t.clamp(0.0, 2.0))
            } else {
                None
            }
        });
        let max_tokens = request
            .max_tokens
            .map(|n| n.clamp(1, 8192) as u32)
            .unwrap_or(1024);
        let timeout =
            Duration::from_millis(request.timeout_ms.map(|n| n.min(120_000)).unwrap_or(30_000));
        let timeout = if timeout.is_zero() {
            Duration::from_millis(1)
        } else {
            timeout
        };

        let mut messages: Vec<ChatMessage> = Vec::with_capacity(request.messages.len() + 1);
        for m in &request.messages {
            let role = match m.role.trim().to_ascii_lowercase().as_str() {
                "system" => Role::System,
                "assistant" => Role::Assistant,
                _ => Role::User,
            };
            messages.push(ChatMessage {
                role,
                content: m.content.clone(),
                tool_call_id: None,
                tool_calls: Vec::new(),
                images: Vec::new(),
            });
        }
        if want_json {
            let instruction = match &request.schema {
                Some(schema) => format!(
                    "Respond with JSON matching this schema: {schema}. Output a single JSON object only, no markdown fences, no preamble or postamble."
                ),
                None => "Respond with a single JSON object only, no markdown fences, no preamble or postamble.".to_string(),
            };
            messages.push(ChatMessage {
                role: Role::System,
                content: instruction,
                tool_call_id: None,
                tool_calls: Vec::new(),
                images: Vec::new(),
            });
        }

        let chat_request = ChatRequest {
            model: model.to_string(),
            messages,
            system: None,
            temperature,
            top_p: None,
            max_tokens: Some(max_tokens),
            tools: Vec::new(),
        };
        let client = resolve_provider(
            &self.providers,
            &self.registry,
            provider_id,
            config,
            Some(&self.settings),
        )
        .await?;
        let work = collect_completion(&*client, chat_request);
        let raw = match tokio::time::timeout(timeout, work).await {
            Ok(result) => result?,
            Err(_) => anyhow::bail!("llm.complete: completion timed out after {timeout:?}"),
        };
        let text = cap_text(&raw, 256 * 1024);
        let json = if want_json {
            Some(
                parse_json_object(&text)
                    .context("llm.complete: response did not contain valid JSON")?,
            )
        } else {
            None
        };
        Ok(anima_types::LlmCompleteReply {
            text,
            json,
            finish_reason: None,
            provider_id: provider_id.to_string(),
            model: model.to_string(),
        })
    }

    /// Dating-sim narrative (`dating_sim.generate_narrative`): daemon-owned
    /// prompt over the resolved provider, one-shot, timeout-bounded. The
    /// reply is prompt+parse validated (subtitle non-empty, 1..=4 choices);
    /// parse/validation failures never echo the raw completion.
    pub async fn generate_narrative(
        &self,
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
        request: anima_types::DatingSimGenerateNarrativeRequest,
    ) -> Result<anima_types::DatingSimGenerateNarrativeReply> {
        let timeout = Duration::from_millis(30_000);
        let settings = self
            .settings
            .get::<crate::settings::DatingSimSettings>(crate::settings::DatingSimSettings::KEY)?
            .unwrap_or_default();
        let (system, user) = crate::dating_sim::narrative_prompt_with_settings(
            &request.context,
            request.mood,
            request.intimacy,
            &settings,
        );
        let chat_request = ChatRequest {
            model: model.to_string(),
            messages: vec![
                ChatMessage {
                    role: Role::System,
                    content: system,
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    images: Vec::new(),
                },
                ChatMessage {
                    role: Role::User,
                    content: user,
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    images: Vec::new(),
                },
            ],
            system: None,
            temperature: None,
            top_p: None,
            max_tokens: Some(1024),
            tools: Vec::new(),
        };
        let client = resolve_provider(
            &self.providers,
            &self.registry,
            provider_id,
            config,
            Some(&self.settings),
        )
        .await?;
        let work = collect_completion(&*client, chat_request);
        let raw = match tokio::time::timeout(timeout, work).await {
            Ok(result) => result?,
            Err(_) => anyhow::bail!(
                "dating_sim.generate_narrative: completion timed out after {timeout:?}"
            ),
        };
        // Balanced-object extraction (string-aware, llm.complete precedent)
        // keeps braces inside choice text from ending the scan early.
        let value = parse_json_object(&raw)
            .context("dating_sim.generate_narrative: response did not contain valid JSON")?;
        let outcome = crate::dating_sim_choices::parse_narrative(&value.to_string())
            .map_err(|_| anyhow!("dating_sim.generate_narrative: response failed validation"))?;
        Ok(anima_types::DatingSimGenerateNarrativeReply {
            subtitle: outcome.subtitle,
            choices: outcome.choices,
            provider_id: provider_id.to_string(),
            model: model.to_string(),
        })
    }

    /// Vision description (`vision.describe`): one image + optional prompt
    /// over the resolved cloud provider, one-shot, timeout-bounded. The
    /// local `llama-cpp-local` engine has no vision input and is rejected
    /// before any model load (cloud providers only).
    pub async fn describe_vision(
        &self,
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
        request: anima_types::VisionDescribeRequest,
    ) -> Result<anima_types::VisionDescribeReply> {
        let timeout =
            Duration::from_millis(request.timeout_ms.map(|n| n.min(120_000)).unwrap_or(30_000));
        let timeout = if timeout.is_zero() {
            Duration::from_millis(1)
        } else {
            timeout
        };
        if provider_id == "llama-cpp-local" {
            anyhow::bail!(
                "vision.describe: llama-cpp-local has no vision input; a cloud provider is required"
            );
        }
        let prompt = request
            .prompt
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .unwrap_or("Describe this image in concise, objective detail.")
            .to_string();
        let chat_request = ChatRequest {
            model: model.to_string(),
            messages: vec![ChatMessage::with_images(
                Role::User,
                prompt,
                vec![anima_llm::ImagePart {
                    mime_type: request.mime_type.to_ascii_lowercase(),
                    data_b64: STANDARD.encode(request.image.as_ref()),
                }],
            )],
            system: None,
            temperature: None,
            top_p: None,
            max_tokens: Some(1024),
            tools: Vec::new(),
        };
        let client = resolve_provider(
            &self.providers,
            &self.registry,
            provider_id,
            config,
            Some(&self.settings),
        )
        .await?;
        let work = collect_completion(&*client, chat_request);
        let raw = match tokio::time::timeout(timeout, work).await {
            Ok(result) => result?,
            Err(_) => anyhow::bail!("vision.describe: completion timed out after {timeout:?}"),
        };
        Ok(anima_types::VisionDescribeReply {
            caption: cap_text(&raw, 4 * 1024),
            finish_reason: None,
            provider_id: provider_id.to_string(),
            model: model.to_string(),
        })
    }

    /// Describe this turn's image attachments through the turn provider
    /// (`vision.describe` core), one call per image, and join the captions
    /// into one analysis string for [`GroundingBlock::Vlm`]. Fail-soft per
    /// image (TS `chat.ts` Task 3): a failed or empty description contributes
    /// the unavailable-analysis placeholder instead of failing the turn;
    /// non-image attachments are skipped. Returns `None` when the turn
    /// carries no image attachment, so text-only turns pay nothing.
    async fn describe_attachments(
        &self,
        provider_id: &str,
        config: &ProviderConfig,
        model: &str,
        attachments: &[anima_types::AttachmentDescriptor],
    ) -> Option<String> {
        let images: Vec<&anima_types::AttachmentDescriptor> = attachments
            .iter()
            .filter(|a| {
                a.mime_type
                    .get(.."image/".len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("image/"))
            })
            .collect();
        if images.is_empty() {
            return None;
        }
        let mut parts: Vec<String> = Vec::with_capacity(images.len());
        for image in images {
            let request = anima_types::VisionDescribeRequest {
                provider_id: Some(provider_id.to_string()),
                model: Some(model.to_string()),
                image: Arc::clone(&image.data),
                mime_type: image.mime_type.clone(),
                prompt: None,
                timeout_ms: None,
            };
            match self
                .describe_vision(provider_id, config.clone(), model, request)
                .await
            {
                Ok(reply) if !reply.caption.trim().is_empty() => {
                    parts.push(reply.caption.trim().to_string())
                }
                Ok(_) => {
                    tracing::warn!("chat attachment VLM hop: empty description skipped");
                    parts.push("[Visual analysis unavailable due to provider error]".to_string())
                }
                Err(_) => {
                    tracing::warn!(
                        "chat attachment VLM hop failed, continuing without image context"
                    );
                    parts.push("[Visual analysis unavailable due to provider error]".to_string())
                }
            }
        }
        Some(parts.join("\n\n"))
    }

    /// Test seam: run a turn over an explicit tool list, bypassing MCP config.
    #[cfg(test)]
    pub(crate) async fn stream_inner_for_test(
        &self,
        session: String,
        tools: Vec<ToolSpec>,
        cancel: Arc<AtomicBool>,
    ) -> Result<StreamOutcome> {
        let request = ChatRequest {
            model: "mock-model".to_string(),
            messages: vec![ChatMessage {
                role: Role::User,
                content: "run the tool".to_string(),
                tool_call_id: None,
                tool_calls: Vec::new(),
                images: Vec::new(),
            }],
            system: None,
            temperature: None,
            top_p: None,
            max_tokens: None,
            tools,
        };
        self.stream_inner(
            session,
            "mock".to_string(),
            ProviderConfig::default(),
            request,
            cancel,
        )
        .await
    }

    /// Test seam: run a turn with an explicit tool list and, when opted in, an
    /// explicit reviewed allowlist, so the grant can be proven to advertise
    /// exactly the reviewed tools without spawning an MCP server.
    #[cfg(test)]
    pub(crate) async fn send_message_with_options_for_test(
        &self,
        session: Option<&str>,
        tools: Vec<ToolSpec>,
        allowed: Option<Vec<String>>,
    ) -> Result<StreamOutcome> {
        self.send_message_inner(
            session,
            "mock",
            ProviderConfig::default(),
            "mock-model",
            "hi",
            "",
            None,
            Arc::new(AtomicBool::new(false)),
            false,
            allowed.as_deref(),
            false,
            &[],
            false,
            None,
            Some(tools),
            None,
        )
        .await
    }
}

/// Bound provider silence without computing `Instant + u64::MAX` or
/// restarting the provider future when a timer window ends. Check elapsed
/// time before polling too: a stream of ready empty chunks is still idle.
async fn stream_wait<F: Future>(
    cancel: &AtomicBool,
    idle: Option<(tokio::time::Instant, Duration)>,
    future: F,
) -> Result<Option<F::Output>> {
    let wait = cancellable(cancel, future);
    let Some((last, limit)) = idle else {
        return Ok(wait.await);
    };
    let mut wait = std::pin::pin!(wait);
    loop {
        let remaining = limit.saturating_sub(last.elapsed());
        if remaining.is_zero() {
            return Err(anyhow!("chat provider idle timeout"));
        }
        let window = remaining.min(Duration::from_secs(86_400));
        tokio::select! {
            biased;
            _ = tokio::time::sleep(window) => {}
            value = &mut wait => return Ok(value),
        }
    }
}

/// Await `future` unless the user stops the turn first.
///
/// Check before every poll, even on provider wakeups between timer ticks.
/// A result returned by an in-flight poll still belongs to this turn.
async fn cancellable<F: Future>(cancel: &AtomicBool, future: F) -> Option<F::Output> {
    let mut future = std::pin::pin!(future);
    let mut guarded = std::future::poll_fn(|cx| {
        if cancel.load(Ordering::SeqCst) {
            std::task::Poll::Ready(None)
        } else {
            future.as_mut().poll(cx).map(Some)
        }
    });
    loop {
        tokio::select! {
            biased;
            value = &mut guarded => return value,
            _ = tokio::time::sleep(STOP_POLL_INTERVAL) => {}
        }
    }
}

fn stopped_before_stream(session_id: String) -> StreamOutcome {
    StreamOutcome {
        session_id,
        assistant_message_id: None,
        content: String::new(),
        stopped: true,
    }
}

/// Prepend the client's persona to the daemon-owned system tail (A2UI +
/// grounding), separated by one newline. An empty persona leaves the tail
/// byte-identical to the legacy prompt; an empty tail leaves just the persona.
fn join_system_sections(persona: &str, tail: Option<&str>) -> Option<String> {
    let mut system = String::new();
    if !persona.is_empty() {
        system.push_str(persona);
    }
    if let Some(tail) = tail.filter(|t| !t.is_empty()) {
        if !system.is_empty() {
            system.push('\n');
        }
        system.push_str(tail);
    }
    if system.is_empty() {
        None
    } else {
        Some(system)
    }
}

/// Whether a provider id / base URL resolves to OpenRouter (TS
/// `resolveServerSearchTool` gate: id or baseURL containing `openrouter`).
fn is_openrouter_provider(provider_id: &str, base_url: Option<&str>) -> bool {
    provider_id.to_ascii_lowercase().contains("openrouter")
        || base_url
            .map(|url| url.to_ascii_lowercase().contains("openrouter"))
            .unwrap_or(false)
}

/// Hosted OpenRouter web-search spec (provider-executed; see
/// [`OPENROUTER_WEB_SEARCH_TOOL`]). Mirrors the TS default search parameters.
fn openrouter_web_search_spec() -> ToolSpec {
    ToolSpec::new(
        OPENROUTER_WEB_SEARCH_TOOL,
        "Search the web using OpenRouter hosted search engine.",
        r#"{"type":"object","properties":{"query":{"type":"string","description":"The search query to look up on the web"}},"required":["query"]}"#,
    )
}

/// Match a `serverWebSearch` flag out of the daemon `model-favorites` blob
/// (`favorites` array), mirroring TS `llm.ts:331-344`: exact model match,
/// fuzzy provider (`-ai` suffix stripped, substring either way); only a
/// boolean `serverWebSearch` on the first matching record counts.
fn favorite_server_web_search(
    favorites: Option<&serde_json::Value>,
    provider_id: &str,
    model: &str,
    repo: &ProviderRepo,
) -> bool {
    let Some(favorites) = favorites.and_then(serde_json::Value::as_array) else {
        return false;
    };
    let provider = provider_id.to_ascii_lowercase();
    fn strip_ai(value: &str) -> &str {
        value.strip_suffix("-ai").unwrap_or(value)
    }
    for favorite in favorites {
        if favorite.get("model").and_then(serde_json::Value::as_str) != Some(model) {
            continue;
        }
        let fav_provider = favorite
            .get("provider")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .trim();
        // Legacy favorites may name a family without a saved account. If
        // there is one, its exact identity must still be eligible before its
        // same-model flag can authorize search on a different account.
        if !fav_provider.is_empty() && selected_account(repo, fav_provider).is_err() {
            continue;
        }
        let flag = favorite
            .get("serverWebSearch")
            .and_then(serde_json::Value::as_bool);
        if flag.is_some() {
            // TS precedence (`llm.ts:334-335`): a boolean flag on a
            // model-matching record is the match, regardless of provider.
            return flag.unwrap_or(false);
        }
        if provider.is_empty() {
            continue;
        }
        let fav_provider = fav_provider.to_ascii_lowercase();
        let matches = fav_provider == provider
            || strip_ai(&fav_provider) == strip_ai(&provider)
            || (!fav_provider.is_empty() && fav_provider.contains(&provider))
            || (!provider.is_empty()
                && !fav_provider.is_empty()
                && provider.contains(&fav_provider));
        if matches {
            // Matched the pair but carries no boolean flag: TS falls through
            // to provider-config/fallback resolution, which the daemon does
            // not mirror — resolve false.
            return false;
        }
    }
    false
}

/// Bounded scene-hint block: the client scene text verbatim, trimmed and
/// capped at the TS per-block budget (2500 chars). `None` when absent or
/// blank, so legacy turns stay byte-identical.
fn format_scene_hint_block(scene_hint: Option<&str>) -> Option<String> {
    let text = scene_hint?.trim();
    if text.is_empty() {
        return None;
    }
    let mut bounded: String = text.chars().take(2500).collect();
    if text.chars().count() > 2500 {
        bounded.push_str("\n[...truncated to fit budget]");
    }
    Some(bounded)
}

/// Render the TS datetime context block (`createDatetimeContext`):
/// `Current datetime: <ISO-8601 UTC> (<YYYY-MM-DD HH:MM:SS UTC>)`.
/// Pure std-only formatting via the same civil-date helpers as
/// [`recent_utc_day_keys`]; the parenthesised half mirrors JS
/// `toLocaleString()` in the daemon's UTC frame.
fn format_datetime_block(epoch_ms: i64) -> String {
    let secs = epoch_ms.div_euclid(1000);
    let millis = epoch_ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    format!(
        "Current datetime: {year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z ({year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC)"
    )
}

/// Render the TS eternal-record context (`createEternalRecordContext`):
/// `[ETERNAL RECORD]` plus optional milestone/lore sections. `None` when
/// both sections are absent or empty, matching the TS null return.
fn format_eternal_record_block(record: &AiriEternalRecord) -> Option<String> {
    let milestones: Vec<&str> = record
        .relational_milestones
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(String::as_str)
        .filter(|m| !m.is_empty())
        .collect();
    let lore: Vec<&str> = record
        .lore_bits
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(String::as_str)
        .filter(|l| !l.is_empty())
        .collect();
    if milestones.is_empty() && lore.is_empty() {
        return None;
    }
    let mut text = String::from("[ETERNAL RECORD]\n");
    if !milestones.is_empty() {
        text.push_str("Relational Milestones:\n");
        for milestone in milestones {
            text.push_str(&format!("- {milestone}\n"));
        }
    }
    if !lore.is_empty() {
        text.push_str("Lore Bits:\n");
        for bit in lore {
            text.push_str(&format!("- {bit}\n"));
        }
    }
    // TS returns `text.trim()`; the lifetime formatter is verbatim.
    Some(crate::grounding::format_lifetime_memory_block(text.trim()))
}

/// Resolve the semantic-memory relevance floor with the TypeScript precedence
/// (`chat.ts:825-827`): `relevanceThreshold ?? universeRag.minScore ?? 0.25`.
/// A missing card or extension falls back to [`DEFAULT_RETRIEVAL_MIN_SCORE`].
fn retrieval_min_score(airi: Option<&AiriExtension>) -> f64 {
    airi.and_then(|airi| airi.cognition.as_ref())
        .and_then(|cognition| cognition.search_engine.as_ref())
        .and_then(|engine| engine.relevance_threshold)
        .or_else(|| {
            airi.and_then(|airi| airi.universe_rag.as_ref())
                .and_then(|rag| rag.min_score)
        })
        .unwrap_or(DEFAULT_RETRIEVAL_MIN_SCORE)
}

/// How long auto-titling may take past the first reply completing.
/// The provider call is bounded with `tokio::time::timeout`; on expiry the
/// existing title is kept.
const AUTO_TITLE_TIMEOUT: Duration = Duration::from_secs(10);

/// Resolve a registered client or build one from the static registry.
///
/// The native `llama-cpp-local` provider id is intercepted *before* the
/// static registry: it is not an OpenAI-compatible HTTP endpoint and has
/// nowhere to point, so `airi-local-llm::LlamaChatProvider` is constructed
/// directly from `AIRI_QT_LLAMA_MODEL` / `settings/local-llm` instead.
pub async fn resolve_provider(
    providers: &Arc<Mutex<HashMap<String, Arc<dyn ChatProvider>>>>,
    registry: &ProviderRegistry,
    provider_id: &str,
    config: ProviderConfig,
    local_llm: Option<&SettingsRepo>,
) -> Result<Arc<dyn ChatProvider>> {
    anyhow::ensure!(!is_retired_provider_id(provider_id), "provider unavailable");
    #[cfg(not(feature = "local-llm"))]
    let _ = local_llm; // kept in the signature: stable call-site API across features
    if let Some(client) = providers
        .lock()
        .expect("providers mutex poisoned")
        .get(provider_id)
        .cloned()
    {
        return Ok(client);
    }
    #[cfg(feature = "local-llm")]
    if provider_id == anima_local_llm::PROVIDER_ID {
        return llama_cpp_provider(local_llm);
    }
    let def = registry.get(provider_id).with_context(|| {
        format!("provider not registered and unknown to registry: {provider_id}")
    })?;
    let client: Arc<dyn ChatProvider> = build_client(def, config)
        .with_context(|| format!("failed to build client for {provider_id}"))?;
    Ok(client)
}

/// Build the native llama.cpp GGUF provider from the environment and the
/// `settings/local-llm` section. `AIRI_QT_LLAMA_MODEL` wins over the stored
/// `modelPath`; the remaining fields always come from settings (spec
/// defaults apply when the section was never written).
#[cfg(feature = "local-llm")]
fn llama_cpp_provider(local_llm: Option<&SettingsRepo>) -> Result<Arc<dyn ChatProvider>> {
    let stored = local_llm
        .and_then(|repo| {
            repo.get::<LocalLlmSettings>(LocalLlmSettings::KEY)
                .map_err(|e| {
                    tracing::warn!("local-llm settings unreadable ({e:#}); using defaults");
                    e
                })
                .ok()
                .flatten()
        })
        .unwrap_or_default();
    let model_path = std::env::var("AIRI_QT_LLAMA_MODEL")
        .ok()
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty())
        .unwrap_or(stored.model_path);
    if model_path.trim().is_empty() {
        anyhow::bail!(
            "llama-cpp-local: no model configured; set AIRI_QT_LLAMA_MODEL or \
             settings/local-llm.modelPath"
        );
    }
    Ok(anima_local_llm::LlamaChatProvider::shared(
        anima_local_llm::LocalLlmConfig {
            model_path,
            context_size: stored.context_size,
            temperature: stored.temperature,
            max_tokens: stored.max_tokens,
            gpu_layers: stored.gpu_layers,
            seed: anima_local_llm::DEFAULT_SEED,
        },
    ))
}

/// Drain a streaming chat provider into a single completion string.
///
/// Used for non-streaming one-shot calls (auto-titling, summarization).
/// Reasoning-channel deltas are dropped; text deltas are concatenated.
pub(crate) async fn collect_completion(
    client: &dyn ChatProvider,
    request: ChatRequest,
) -> Result<String> {
    let mut stream = client.stream(request).await.map_err(anyhow::Error::from)?;
    let mut out = String::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|err| anyhow!(err).context("llm stream failed"))?;
        out.push_str(&chunk.delta);
    }
    Ok(out)
}

/// Extract the first balanced JSON object from `text` and parse it.
///
/// Brace counting honours string literals and backslash escapes, so nested
/// objects and braces inside strings do not end the scan early.
fn parse_json_object(text: &str) -> Result<serde_json::Value> {
    let bytes = text.as_bytes();
    let start = bytes
        .iter()
        .position(|&b| b == b'{')
        .with_context(|| "no JSON object found in response".to_string())?;
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return serde_json::from_slice::<serde_json::Value>(&bytes[start..=i])
                        .with_context(|| "invalid JSON object in response".to_string());
                }
            }
            _ => {}
        }
    }
    anyhow::bail!("unbalanced JSON object in response")
}

/// Truncate `text` to at most `max_bytes` bytes on a char boundary.
fn cap_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Whether a session title is empty or the default "New chat" placeholder.
fn is_default_title(title: &str) -> bool {
    let trimmed = title.trim();
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case("new chat")
}

/// Sanitize a raw model-produced title: first non-empty line, no wrapping
/// quotes, single-spaced, trailing punctuation stripped, capped at 6 words
/// and 64 characters. Returns an empty string when nothing usable remains.
fn sanitize_title(raw: &str) -> String {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let unquoted = first_line
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim();
    let mut stripped = unquoted.trim_end_matches(['.', '!', '?', ',', ';', ':']);
    while stripped.ends_with(char::is_whitespace) {
        stripped = stripped.trim_end();
        stripped = stripped.trim_end_matches(['.', '!', '?', ',', ';', ':']);
    }
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    let capped = collapsed.split(' ').take(6).collect::<Vec<_>>().join(" ");
    if capped.chars().count() > 64 {
        return capped
            .chars()
            .take(64)
            .collect::<String>()
            .trim_end()
            .to_string();
    }
    capped
}

/// Day keys for today and the previous two days in UTC (`YYYY-MM-DD`).
fn recent_utc_day_keys(now_unix_secs: i64) -> Vec<String> {
    let today = now_unix_secs.div_euclid(86_400);
    (0..3)
        .map(|back| {
            let (year, month, day) = civil_from_days(today - back);
            format!("{year:04}-{month:02}-{day:02}")
        })
        .collect()
}

/// Howard Hinnant's civil-from-days conversion (std-only, UTC).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Build the prompt copy of a persisted history.
///
/// Short histories are converted unchanged. Long ones are winnowed with the
/// pure helpers so the request stays under [`HISTORY_PROMPT_TOKEN_THRESHOLD`];
/// only the returned vector is affected, never `history` or its store rows.
///
/// Only the newly inserted user id may bypass the budget. Trigger-only turns
/// have no such id, so even their last assistant message is costed normally.
fn cap_prompt_history(
    history: &[StoredMessage],
    current_user_id: Option<&str>,
) -> Vec<ChatMessage> {
    let mut current = None;
    let mut total = 0;
    let mut candidates = Vec::new();
    for msg in history {
        let Some(role) = chat_role(&msg.role) else {
            continue;
        };
        if current_user_id == Some(msg.id.as_str()) {
            current = Some((role, msg.content.as_str()));
            continue;
        }
        let cost = estimate_tokens(&msg.content);
        total += cost;
        candidates.push((role, msg.content.as_str(), cost));
    }
    let mut remaining = if total > HISTORY_PROMPT_TOKEN_THRESHOLD {
        (HISTORY_PROMPT_TOKEN_THRESHOLD as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize
    } else {
        total
    };
    let mut messages = Vec::new();
    for (role, content, cost) in candidates.into_iter().rev() {
        if cost <= remaining {
            messages.push(history_message(role, content));
            remaining -= cost;
        }
        if remaining == 0 {
            break;
        }
    }
    messages.reverse();
    if let Some((role, content)) = current {
        messages.push(history_message(role, content));
    }
    messages
}

/// Recognized persisted role labels. Unknown roles (e.g. app-internal rows
/// from imported sessions) are skipped; `tool` maps to [`Role::Tool`].
fn chat_role(role: &str) -> Option<Role> {
    match role {
        "system" => Some(Role::System),
        "user" => Some(Role::User),
        "assistant" => Some(Role::Assistant),
        "tool" => Some(Role::Tool),
        _ => None,
    }
}

fn history_message(role: Role, content: &str) -> ChatMessage {
    ChatMessage {
        role,
        content: content.to_owned(),
        tool_call_id: None,
        tool_calls: Vec::new(),
        images: Vec::new(),
    }
}

#[cfg(test)]
fn clear_stored_dream_fixture(document: &mut serde_json::Value, wrapped: bool) {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(&directory.path().join("cards.sqlite")).unwrap();
    let repo = CardRepo::new(db.clone());
    let raw = document.to_string();
    repo.insert("card", &raw, "Card").unwrap();
    db.with_connection(|conn| clear_pending_dream_fields(conn, "card", &raw, wrapped))
        .unwrap();
    *document = serde_json::from_str(&repo.get("card").unwrap().unwrap().document).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::{AiriCard, AiriCardExtensions};
    use crate::memory::embedding::EmbeddingError;
    use crate::settings::ChatProviderSettings;
    use anima_llm::{ChatChunk, ChatStream, ModelInfo};
    use anima_store::{JournalRepo, JournalScope, ProviderKind, StoredProvider};
    use anima_store::{StoredSummary, SummaryRepo};
    use async_trait::async_trait;
    use std::sync::atomic::AtomicUsize;
    use tempfile::tempdir;

    /// Scripted mock provider: emits the given deltas, or pends forever
    /// (for stop testing), or fails the stream on first poll.
    struct MockChatClient {
        deltas: Vec<String>,
        pace: Duration,
        fail_on_stream: bool,
        requests: Option<Arc<Mutex<Vec<ChatRequest>>>>,
        /// One scripted completion per call, consumed in order.
        rounds: Option<Arc<Mutex<Vec<Round>>>>,
    }

    /// One scripted provider completion.
    #[derive(Clone)]
    struct Round {
        text: String,
        calls: Vec<anima_llm::ToolCall>,
        fail: bool,
    }

    /// Seed one scoped summary row for today (prompt-window day [0]).
    fn seed_scoped_summary(
        db: &Database,
        content: &str,
        character_id: Option<&str>,
        universe_id: Option<&str>,
        source_session_ids: Vec<String>,
    ) {
        SummaryRepo::new(db.clone())
            .insert(&StoredSummary {
                id: new_id(),
                day: recent_utc_day_keys(now_ms() / 1000)[0].clone(),
                content: content.to_string(),
                source_session_ids,
                token_estimate: 4,
                created_at: now_ms(),
                character_id: character_id.map(str::to_string),
                universe_id: universe_id.map(str::to_string),
            })
            .unwrap();
    }

    impl Round {
        fn text(text: &str) -> Self {
            Self {
                text: text.to_string(),
                calls: Vec::new(),
                fail: false,
            }
        }

        fn tool(name: &str, arguments: &str) -> Self {
            Self {
                text: String::new(),
                calls: vec![anima_llm::ToolCall {
                    id: Some("call-1".to_string()),
                    name: name.to_string(),
                    arguments: arguments.to_string(),
                }],
                fail: false,
            }
        }

        /// One provider call that fails at stream construction, so
        /// `collect_completion` (the `describe_vision` path) errors.
        fn fail() -> Self {
            Self {
                text: String::new(),
                calls: Vec::new(),
                fail: true,
            }
        }
    }

    impl MockChatClient {
        fn scripted(deltas: &[&str]) -> Self {
            Self {
                deltas: deltas.iter().map(|d| d.to_string()).collect(),
                pace: Duration::ZERO,
                fail_on_stream: false,
                requests: None,
                rounds: None,
            }
        }

        /// Script one completion per provider call, recording each request.
        fn scripting(rounds: Vec<Round>) -> (Self, Arc<Mutex<Vec<ChatRequest>>>) {
            let requests = Arc::new(Mutex::new(Vec::new()));
            let client = Self {
                deltas: Vec::new(),
                pace: Duration::ZERO,
                fail_on_stream: false,
                requests: Some(requests.clone()),
                rounds: Some(Arc::new(Mutex::new(rounds))),
            };
            (client, requests)
        }

        /// Record every request reaching the provider so tests can inspect
        /// the exact `ChatRequest` that would be sent to the LLM.
        fn recording(deltas: &[&str]) -> (Self, Arc<Mutex<Vec<ChatRequest>>>) {
            let requests = Arc::new(Mutex::new(Vec::new()));
            let client = Self {
                deltas: deltas.iter().map(|d| d.to_string()).collect(),
                pace: Duration::ZERO,
                fail_on_stream: false,
                requests: Some(requests.clone()),
                rounds: None,
            };
            (client, requests)
        }

        fn pending() -> Self {
            Self {
                deltas: Vec::new(),
                pace: Duration::MAX,
                fail_on_stream: false,
                requests: None,
                rounds: None,
            }
        }

        fn failing() -> Self {
            Self {
                deltas: Vec::new(),
                pace: Duration::ZERO,
                fail_on_stream: true,
                requests: None,
                rounds: None,
            }
        }
    }

    #[async_trait]
    impl ChatProvider for MockChatClient {
        fn id(&self) -> &str {
            "mock"
        }

        async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
            Ok(vec![ModelInfo {
                id: "mock-model".to_string(),
                owned_by: None,
            }])
        }

        async fn stream(&self, req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
            if let Some(requests) = &self.requests {
                requests.lock().unwrap().push(req.clone());
            }
            if self.fail_on_stream {
                return Err(anima_llm::LlmError::Provider(
                    "mock provider boom".to_string(),
                ));
            }
            if self.pace == Duration::MAX {
                // Never yields; the stop flag is exercised via the poll ticker.
                return Ok(Box::pin(futures_util::stream::pending()));
            }
            let mut events: Vec<Result<ChatChunk, anima_llm::LlmError>> = Vec::new();
            if let Some(rounds) = &self.rounds {
                let round = {
                    let mut guard = rounds.lock().unwrap();
                    if guard.is_empty() {
                        // Exhaustion models EOF without a terminal chunk.
                        return Ok(Box::pin(futures_util::stream::empty()));
                    }
                    guard.remove(0)
                };
                if !round.text.is_empty() {
                    events.push(Ok(ChatChunk::text(round.text)));
                }
                if round.fail {
                    let error = anima_llm::LlmError::Provider("mock provider boom".to_string());
                    if events.is_empty() {
                        return Err(error);
                    }
                    events.push(Err(error));
                } else if round.calls.is_empty() {
                    events.push(Ok(ChatChunk::finish("stop")));
                } else {
                    events.push(Ok(ChatChunk::tool_calls(round.calls)));
                }
                return Ok(Box::pin(futures_util::stream::iter(events)));
            }
            for delta in &self.deltas {
                events.push(Ok(ChatChunk::text(delta.clone())));
            }
            events.push(Ok(ChatChunk::finish("stop")));
            let _ = req;
            Ok(Box::pin(futures_util::stream::iter(events)))
        }
    }

    fn test_db() -> (tempfile::TempDir, Database) {
        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("chat.sqlite")).unwrap();
        (dir, db)
    }

    /// Opt the active card into recent-topic grounding, as the TS card flag does.
    fn enable_grounding_topics(db: &Database) {
        SettingsRepo::new(db.clone())
            .set(
                CardsSettings::KEY,
                &CardsSettings {
                    active_card_id: "card-1".to_string(),
                },
            )
            .unwrap();
        let card = AiriCard {
            extensions: Some(AiriCardExtensions {
                airi: Some(AiriExtension {
                    grounding_topics_enabled: Some(true),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        CardRepo::new(db.clone())
            .insert(
                "card-1",
                &serde_json::to_string(&card).unwrap(),
                "Test card",
            )
            .unwrap();
    }

    /// Install an active card carrying the given AIRI extension.
    fn set_active_airi(db: &Database, airi: AiriExtension) {
        SettingsRepo::new(db.clone())
            .set(
                CardsSettings::KEY,
                &CardsSettings {
                    active_card_id: "card-1".to_string(),
                },
            )
            .unwrap();
        let card = AiriCard {
            extensions: Some(AiriCardExtensions {
                airi: Some(airi),
                ..Default::default()
            }),
            ..Default::default()
        };
        CardRepo::new(db.clone())
            .insert(
                "card-1",
                &serde_json::to_string(&card).unwrap(),
                "Test card",
            )
            .unwrap();
    }

    /// Opt the active card into both semantic-memory and recent-topic grounding.
    fn enable_grounding_memory(db: &Database) {
        set_active_airi(
            db,
            AiriExtension {
                grounding_memory_enabled: Some(true),
                grounding_topics_enabled: Some(true),
                ..Default::default()
            },
        );
    }

    /// Every text maps to the same unit vector, so indexed rows score above
    /// the retrieval formatter's positive-score cutoff.
    struct ConstantEmbedder;

    #[async_trait]
    impl Embedder for ConstantEmbedder {
        async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
            Ok(texts.iter().map(|_| vec![1.0, 0.0]).collect())
        }
    }

    struct BrokenEmbedder;

    #[async_trait]
    impl Embedder for BrokenEmbedder {
        async fn embed(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
            Err(EmbeddingError::Empty)
        }
    }

    /// "Miso" texts land on one axis, everything else on the orthogonal one,
    /// so a Miso query scores one hit high and the other at 0.0.
    struct SplitEmbedder;

    #[async_trait]
    impl Embedder for SplitEmbedder {
        async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
            Ok(texts
                .iter()
                .map(|text| {
                    if text.contains("Miso") {
                        vec![1.0, 0.0]
                    } else {
                        vec![0.0, 1.0]
                    }
                })
                .collect())
        }
    }

    fn seed_semantic_memory(db: &Database) {
        JournalRepo::new(db.clone())
            .append("note", "The user's cat is named Miso", Some(&[1.0, 0.0]))
            .unwrap();
    }

    fn drain_events(rx: &mut broadcast::Receiver<ChatEvent>) -> Vec<ChatEvent> {
        let mut events = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(ev) => events.push(ev),
                Err(broadcast::error::TryRecvError::Empty) => break,
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(broadcast::error::TryRecvError::Closed) => break,
            }
        }
        events
    }

    #[tokio::test]
    async fn send_message_streams_persists_and_broadcasts() {
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        let service = ChatService::new(db);
        let mut rx = service.subscribe();
        service.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&["Hello", ", ", "world"])),
        );

        let outcome = service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi there",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        assert_eq!(outcome.content, "Hello, world");
        assert!(!outcome.stopped);
        assert!(outcome.assistant_message_id.is_some());

        // User + assistant messages persisted in order.
        let messages = anima_store::MessageRepo::new(verify_db)
            .list(&outcome.session_id)
            .unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, "user");
        assert_eq!(messages[0].content, "hi there");
        assert_eq!(messages[1].role, "assistant");
        assert_eq!(messages[1].content, "Hello, world");
        assert_eq!(
            Some(messages[1].id.as_str()),
            outcome.assistant_message_id.as_deref()
        );

        // Broadcast sequence: Streaming → Delta*3 → MessageDone → Idle.
        let events = drain_events(&mut rx);
        let deltas: Vec<&str> = events
            .iter()
            .filter_map(|ev| match ev {
                ChatEvent::Delta { delta, .. } => Some(delta.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(deltas, vec!["Hello", ", ", "world"]);

        let status_flow: Vec<ChatStatus> = events
            .iter()
            .filter_map(|ev| match ev {
                ChatEvent::StatusChanged { status, .. } => Some(*status),
                _ => None,
            })
            .collect();
        assert_eq!(status_flow, vec![ChatStatus::Streaming, ChatStatus::Idle]);

        let done = events.iter().find_map(|ev| match ev {
            ChatEvent::MessageDone { session, message } => Some((session.clone(), message.clone())),
            _ => None,
        });
        assert_eq!(
            done,
            Some((
                outcome.session_id.clone(),
                outcome.assistant_message_id.unwrap()
            ))
        );

        assert_eq!(service.status(&outcome.session_id), ChatStatus::Idle);
    }

    #[tokio::test]
    async fn register_client_replaces_previous_client_for_provider() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        service.register_client("mock", Arc::new(MockChatClient::scripted(&["old"])));
        service.register_client("mock", Arc::new(MockChatClient::scripted(&["new"])));

        let outcome = service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        assert_eq!(outcome.content, "new");
    }

    #[tokio::test]
    async fn stream_uses_explicit_messages_and_persists_assistant() {
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        let service = ChatService::new(db);
        service.register_client("mock", Arc::new(MockChatClient::scripted(&["pong"])));

        let outcome = service
            .stream(
                String::new(),
                "mock".to_string(),
                ProviderConfig::default(),
                "mock-model".to_string(),
                vec![ChatMessage {
                    role: Role::User,
                    content: "ping".to_string(),
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    images: Vec::new(),
                }],
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .unwrap();

        // Session was auto-created; only the assistant reply is persisted.
        let messages = anima_store::MessageRepo::new(verify_db.clone())
            .list(&outcome.session_id)
            .unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, "assistant");
        assert_eq!(messages[0].content, "pong");

        // `stream` owns its history, so it creates a separate session and
        // persists only the assistant reply (no user row).
        let plain_service = ChatService::new(verify_db.clone());
        plain_service.register_client(
            "mock",
            Arc::new(MockChatClient::recording(&["plain reply"]).0),
        );
        let streamed = plain_service
            .stream(
                String::new(),
                "mock".to_string(),
                ProviderConfig::default(),
                "mock-model".to_string(),
                vec![ChatMessage {
                    role: Role::User,
                    content: "another question".to_string(),
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    images: Vec::new(),
                }],
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .unwrap();
        assert_ne!(streamed.session_id, outcome.session_id);
        let streamed_messages = anima_store::MessageRepo::new(verify_db)
            .list(&streamed.session_id)
            .unwrap();
        assert_eq!(streamed_messages.len(), 1);
        assert_eq!(streamed_messages[0].content, "plain reply");
    }

    #[tokio::test]
    async fn split_stream_reconciles_persisted_text() {
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        let service = ChatService::new(db);
        let mut rx = service.subscribe();
        service.register_client("mock", Arc::new(MockChatClient::scripted(&["hel", "lo"])));

        let outcome = service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        assert_eq!(outcome.content, "hello");
        let messages = anima_store::MessageRepo::new(verify_db)
            .list(&outcome.session_id)
            .unwrap();
        let assistant: Vec<_> = messages.iter().filter(|m| m.role == "assistant").collect();
        assert_eq!(assistant.len(), 1);
        assert_eq!(assistant[0].content, "hello");
        let deltas: Vec<String> = drain_events(&mut rx)
            .iter()
            .filter_map(|ev| match ev {
                ChatEvent::Delta { delta, .. } => Some(delta.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(deltas.concat(), "hello");
    }

    #[tokio::test]
    async fn a2ui_turns_inject_unique_surface_prompt_without_changing_user_messages() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        let (client, requests) = MockChatClient::recording(&["plain reply"]);
        service.register_client("mock", Arc::new(client));

        // The two `send_message*` turns share one session.
        let session = service.new_session_with_title("Custom title").unwrap();
        // An ordinary turn must not receive the widget instruction.
        let plain = service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "ordinary question",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(plain.content, "plain reply");

        let outcome = service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi there",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                true,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(outcome.content, "plain reply");

        let recorded = requests.lock().unwrap();
        // The assistant's first reply may trigger a separate bounded
        // auto-title call; select only the two chat turns by prompt text.
        let turn_for = |text: &str| {
            recorded
                .iter()
                .find(|req| req.messages.iter().any(|m| m.content == text))
                .unwrap_or_else(|| panic!("no provider request for {text:?}"))
        };
        let plain_request = turn_for("ordinary question");
        assert!(
            !plain_request
                .system
                .as_deref()
                .unwrap_or_default()
                .contains("v0.9"),
            "ordinary turns must not get the A2UI instruction"
        );

        let sent_request = turn_for("hi there");
        {
            let request = sent_request;
            let system = request
                .system
                .as_deref()
                .expect("A2UI-capable turn needs a system prompt");
            assert!(system.contains("v0.9"));
            assert!(
                system.contains("https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json")
            );
            assert!(system.contains(r#""id":"root""#));
            assert!(system.contains("createSurface"));
            assert!(system.contains("updateComponents"));
            assert!(system.contains("unique, stable, slug-like surfaceId"));
            assert!(!system.contains(r#""surfaceId":"main""#));
            assert!(
                request.messages.iter().all(|m| m.role != Role::System),
                "system instruction must stay in ChatRequest.system"
            );
        }
        assert_eq!(plain_request.messages.len(), 1);
        assert_eq!(plain_request.messages[0].role, Role::User);
        assert_eq!(sent_request.messages.len(), 3);
        assert_eq!(sent_request.messages[0].content, "ordinary question");
        assert_eq!(sent_request.messages[1].content, "plain reply");
        assert_eq!(sent_request.messages[2].content, "hi there");
        assert!(sent_request
            .messages
            .iter()
            .all(|m| m.role == Role::User || m.role == Role::Assistant));

        let repo = MessageRepo::new(db);
        let sent = repo.list(&session.id).unwrap();
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[0].role, "user");
        assert_eq!(sent[0].content, "ordinary question");
        assert_eq!(sent[1].role, "assistant");
        assert_eq!(sent[2].content, "hi there");
        assert_eq!(sent[3].role, "assistant");
        assert_eq!(sent[3].content, "plain reply");
        assert!(
            sent.iter().all(|m| !m.content.contains("a2ui.org")),
            "system prompt must never leak into persisted/user-visible messages"
        );
    }

    #[tokio::test]
    async fn send_message_injects_stored_daily_summaries_into_system() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        let (client, requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));

        let summaries = SummaryRepo::new(db);
        for day in recent_utc_day_keys(now_ms() / 1000) {
            summaries
                .insert(&StoredSummary {
                    id: new_id(),
                    day,
                    content: "Daily note: rebuild the deck on Saturday".to_string(),
                    source_session_ids: vec![],
                    token_estimate: 9,
                    created_at: now_ms(),
                    character_id: None,
                    universe_id: None,
                })
                .unwrap();
        }

        // A custom title avoids an auto-title request in the recording.
        let session = service.new_session_with_title("Custom title").unwrap();
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "plain continuity check",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "widget continuity check",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                true,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        let recorded = requests.lock().unwrap();
        let system_for = |text: &str| {
            recorded
                .iter()
                .find(|req| req.messages.iter().any(|m| m.content == text))
                .and_then(|req| req.system.clone())
                .unwrap_or_else(|| panic!("no provider request for {text:?}"))
        };
        let plain = system_for("plain continuity check");
        assert!(plain.contains("[PAST CONTINUITY / DAILY SUMMARIES]"));
        assert!(plain.contains("Daily note: rebuild the deck on Saturday"));
        assert!(!plain.contains("v0.9"));

        let a2ui = system_for("widget continuity check");
        assert!(a2ui.contains("[PAST CONTINUITY / DAILY SUMMARIES]"));
        assert!(a2ui.contains("Daily note: rebuild the deck on Saturday"));
        // The A2UI instruction survives the merge.
        assert!(a2ui.contains("v0.9"));
        assert!(a2ui.contains("createSurface"));
        assert!(a2ui.contains("https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json"));
    }

    #[tokio::test]
    async fn build_system_prompt_routes_continuity_through_grounding_assembler() {
        let (_dir, db) = test_db();
        enable_grounding_topics(&db);
        let service = ChatService::new(db.clone());
        let session = service.new_session_with_title("Custom title").unwrap();
        MessageRepo::new(db.clone())
            .insert(&StoredMessage {
                id: new_id(),
                session_id: session.id.clone(),
                role: "user".to_string(),
                content: "garden roses bloom".to_string(),
                created_at: now_ms(),
                metadata: serde_json::json!({}),
            })
            .unwrap();
        let summaries = SummaryRepo::new(db);
        summaries
            .insert(&StoredSummary {
                id: new_id(),
                day: recent_utc_day_keys(now_ms() / 1000)[0].clone(),
                content: "Daily note: assemble via grounding".to_string(),
                source_session_ids: vec![],
                token_estimate: 6,
                created_at: now_ms(),
                character_id: None,
                universe_id: None,
            })
            .unwrap();

        let plain = service
            .build_system_prompt(&session.id, "garden roses bloom", false)
            .await
            .unwrap()
            .expect("continuity and topics must produce a system prompt");
        assert!(plain.starts_with("Current datetime: "));
        assert!(plain.contains("\n\n[PAST CONTINUITY / DAILY SUMMARIES]"));
        assert!(plain.contains("Daily note: assemble via grounding"));
        assert!(plain.contains("[RECENT TOPICS]\n"));
        // One turn at distance 0 gives bigrams their full 1.5 weight.
        assert!(plain.contains("garden roses (weight: 1.50)"));
        assert!(!plain.contains("v0.9"));

        let a2ui = service
            .build_system_prompt(&session.id, "garden roses bloom", true)
            .await
            .unwrap()
            .expect("A2UI turn must keep both blocks");
        assert!(a2ui.starts_with(A2UI_SYSTEM_PROMPT));
        assert!(a2ui.contains("\n\n[PAST CONTINUITY / DAILY SUMMARIES]"));
        assert!(a2ui.contains("garden roses (weight: 1.50)"));
    }

    #[tokio::test]
    async fn build_system_prompt_with_empty_session_carries_only_datetime() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let plain = service
            .build_system_prompt("", "anything", false)
            .await
            .unwrap()
            .expect("datetime is unconditional");
        assert!(plain.starts_with("Current datetime: "), "{plain}");
        assert!(!plain.contains("[PAST CONTINUITY"), "{plain}");
        let a2ui = service
            .build_system_prompt("", "anything", true)
            .await
            .unwrap()
            .expect("A2UI turn must keep its instruction");
        assert!(a2ui.starts_with(A2UI_SYSTEM_PROMPT), "{a2ui}");
        assert!(
            a2ui.contains("\n\nCurrent datetime: "),
            "datetime follows A2UI: {a2ui}"
        );
    }

    #[tokio::test]
    async fn build_system_prompt_respects_card_topics_opt_in() {
        let (_dir, db) = test_db();
        let session = ChatService::new(db.clone())
            .new_session_with_title("Topics gate")
            .unwrap();
        MessageRepo::new(db.clone())
            .insert(&StoredMessage {
                id: new_id(),
                session_id: session.id.clone(),
                role: "user".to_string(),
                content: "garden roses bloom".to_string(),
                created_at: now_ms(),
                metadata: serde_json::json!({}),
            })
            .unwrap();
        let service = ChatService::new(db.clone());
        let without_flag = service
            .build_system_prompt(&session.id, "anything", false)
            .await
            .unwrap()
            .unwrap_or_default();
        assert!(
            !without_flag.contains("[RECENT TOPICS]"),
            "topics must stay off until the card opts in"
        );

        enable_grounding_topics(&db);
        let with_flag = service
            .build_system_prompt(&session.id, "anything", false)
            .await
            .unwrap()
            .expect("opted-in card must emit topics");
        assert!(with_flag.contains("[RECENT TOPICS]"));
    }

    #[tokio::test]
    async fn build_system_prompt_includes_active_card_eternal_record() {
        let (_dir, db) = test_db();
        set_active_airi(
            &db,
            AiriExtension {
                eternal_record: Some(crate::cards::AiriEternalRecord {
                    relational_milestones: Some(vec!["met at the cafe".to_string()]),
                    lore_bits: Some(vec!["likes tea".to_string()]),
                }),
                ..Default::default()
            },
        );
        let service = ChatService::new(db);
        let plain = service
            .build_system_prompt("", "anything", false)
            .await
            .unwrap()
            .expect("eternal record must produce a system prompt");
        assert!(plain.contains("[ETERNAL RECORD]"), "{plain}");
        assert!(
            plain.contains("Relational Milestones:\n- met at the cafe"),
            "{plain}"
        );
        assert!(plain.contains("Lore Bits:\n- likes tea"), "{plain}");
        // Datetime precedes grounding; eternal rides inside grounding.
        let dt_at = plain.find("Current datetime: ").expect("datetime block");
        let eternal_at = plain.find("[ETERNAL RECORD]").expect("eternal block");
        assert!(
            dt_at < eternal_at,
            "datetime must precede grounding: {plain}"
        );
    }

    #[tokio::test]
    async fn build_system_prompt_omits_empty_eternal_record() {
        let (_dir, db) = test_db();
        set_active_airi(
            &db,
            AiriExtension {
                eternal_record: Some(crate::cards::AiriEternalRecord::default()),
                ..Default::default()
            },
        );
        let service = ChatService::new(db);
        let plain = service
            .build_system_prompt("", "anything", false)
            .await
            .unwrap()
            .expect("datetime is unconditional");
        assert!(!plain.contains("[ETERNAL RECORD]"), "{plain}");
        assert!(!plain.contains("Relational Milestones:"), "{plain}");
    }

    #[test]
    fn datetime_block_formats_iso_and_locale_halves() {
        // 2026-12-11T10:05:03.042Z
        let epoch_ms = 1_796_983_503_042;
        assert_eq!(
            format_datetime_block(epoch_ms),
            "Current datetime: 2026-12-11T10:05:03.042Z (2026-12-11 10:05:03 UTC)"
        );
        assert_eq!(
            format_datetime_block(0),
            "Current datetime: 1970-01-01T00:00:00.000Z (1970-01-01 00:00:00 UTC)"
        );
    }

    // R-047 §4: chips stored for the session's character feed recent-topics
    // (content field of chip_json, triple weight) at zero verb cost.
    #[tokio::test]
    async fn build_system_prompt_feeds_echo_chips_into_recent_topics() {
        let (_dir, db) = test_db();
        enable_grounding_topics(&db);
        let session = ChatService::new(db.clone())
            .new_session_with_title("Echo topics")
            .unwrap();
        SessionRepo::new(db.clone())
            .update(
                &session.id,
                None,
                Some(&serde_json::json!({ "characterId": "hero" })),
            )
            .unwrap();
        EchoService::new(db.clone())
            .upsert(&crate::memory::EchoChip {
                id: "chip-1".to_string(),
                character_id: "hero".to_string(),
                chip_json: serde_json::json!({ "content": "orchard lanterns" }).to_string(),
                universe_id: None,
                created_at: 0,
            })
            .unwrap();
        let service = ChatService::new(db.clone());
        let prompt = service
            .build_system_prompt(&session.id, "anything", false)
            .await
            .unwrap()
            .expect("echo chips must emit topics");
        assert!(
            prompt.contains("orchard lanterns (weight: 4.50)"),
            "prompt: {prompt}"
        );
    }

    // Wave63 slices 19/22: the prompt must scope continuity AND recent
    // topics by the session's character/universe (NULL/global rows pass;
    // a scoped row needs each dimension equal or NULL; an unknown session
    // admits only fully-global rows), preserving the source-session
    // filter for topics.
    #[tokio::test]
    async fn build_system_prompt_scopes_summaries_by_character_and_universe() {
        let (_dir, db) = test_db();
        enable_grounding_topics(&db);
        let service = ChatService::new(db.clone());
        let session = service.new_session_with_title("Scoped prompt").unwrap();
        SessionRepo::new(db.clone())
            .update(
                &session.id,
                None,
                Some(&serde_json::json!({
                    "characterId": "hero",
                    "universeId": "u1",
                })),
            )
            .unwrap();
        // Distinctive bigrams so each row would surface as a topic if leaked.
        seed_scoped_summary(
            &db,
            "alphaorchid heroalpha",
            Some("hero"),
            Some("u1"),
            vec![],
        );
        seed_scoped_summary(&db, "globalwillow sharedglobal", None, None, vec![]);
        seed_scoped_summary(
            &db,
            "bravomirror herobravo",
            Some("hero"),
            Some("u2"),
            vec![],
        );
        seed_scoped_summary(
            &db,
            "charlieharbor villaincharlie",
            Some("villain"),
            Some("u1"),
            vec![],
        );
        seed_scoped_summary(
            &db,
            "deltaforeign otherdelta",
            Some("hero"),
            Some("u1"),
            vec!["someone-else".to_string()],
        );
        let prompt = service
            .build_system_prompt(&session.id, "anything", false)
            .await
            .unwrap()
            .expect("scoped prompt");
        assert!(
            prompt.contains("alphaorchid heroalpha"),
            "A present: {prompt}"
        );
        assert!(
            prompt.contains("globalwillow sharedglobal"),
            "global present: {prompt}"
        );
        assert!(
            prompt.contains("[RECENT TOPICS]"),
            "topics enabled: {prompt}"
        );
        assert!(prompt.contains("alphaorchid"), "A topics present: {prompt}");
        assert!(
            prompt.contains("globalwillow"),
            "global topics present: {prompt}"
        );
        assert!(
            !prompt.contains("bravomirror"),
            "same character/other universe absent: {prompt}"
        );
        assert!(
            !prompt.contains("charlieharbor"),
            "other character/same universe absent: {prompt}"
        );
        // Continuity still carries the scoped row (source filter is topics-only)...
        assert!(
            prompt.contains("deltaforeign otherdelta"),
            "continuity keeps scoped row: {prompt}"
        );
        // ...but its bigram must not surface as a recent topic.
        let topics_section = prompt
            .split("[RECENT TOPICS]")
            .nth(1)
            .expect("topics section present");
        assert!(
            !topics_section.contains("deltaforeign"),
            "foreign-source row excluded from topics: {prompt}"
        );

        let unknown = service
            .build_system_prompt("no-such-session", "anything", false)
            .await
            .unwrap()
            .expect("unknown-session prompt");
        assert!(
            unknown.contains("globalwillow sharedglobal"),
            "unknown: global present: {unknown}"
        );
        assert!(
            unknown.contains("globalwillow"),
            "unknown: global topics present: {unknown}"
        );
        assert!(
            !unknown.contains("alphaorchid"),
            "unknown: scoped A absent: {unknown}"
        );
        assert!(
            !unknown.contains("bravomirror"),
            "unknown: B absent: {unknown}"
        );
        assert!(
            !unknown.contains("charlieharbor"),
            "unknown: C absent: {unknown}"
        );
        assert!(
            !unknown.contains("deltaforeign"),
            "unknown: foreign row absent: {unknown}"
        );
    }

    #[tokio::test]
    async fn build_system_prompt_echo_chips_scoped_to_session_universe() {
        let (_dir, db) = test_db();
        enable_grounding_topics(&db);
        let service = ChatService::new(db.clone());
        let session = service.new_session_with_title("Echo universe").unwrap();
        SessionRepo::new(db.clone())
            .update(
                &session.id,
                None,
                Some(&serde_json::json!({
                    "characterId": "hero",
                    "universeId": "u1",
                })),
            )
            .unwrap();
        for (id, content, universe_id) in [
            ("chip-a", "kiwilanterns", Some("u1")),
            ("chip-g", "mangotimbres", None),
            ("chip-b", "papayashoals", Some("u2")),
        ] {
            EchoService::new(db.clone())
                .upsert(&crate::memory::EchoChip {
                    id: id.to_string(),
                    character_id: "hero".to_string(),
                    chip_json: serde_json::json!({ "content": content }).to_string(),
                    universe_id: universe_id.map(str::to_string),
                    created_at: 0,
                })
                .unwrap();
        }
        let prompt = service
            .build_system_prompt(&session.id, "anything", false)
            .await
            .unwrap()
            .expect("echo universe prompt");
        assert!(
            prompt.contains("kiwilanterns"),
            "same-universe chip present: {prompt}"
        );
        assert!(
            prompt.contains("mangotimbres"),
            "global chip present: {prompt}"
        );
        assert!(
            !prompt.contains("papayashoals"),
            "other-universe chip absent: {prompt}"
        );
    }

    #[tokio::test]
    async fn continuity_read_is_best_effort_when_summary_store_fails() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        let summaries = SummaryRepo::new(db.clone());
        summaries
            .insert(&StoredSummary {
                id: new_id(),
                day: recent_utc_day_keys(now_ms() / 1000)[0].clone(),
                content: "stored before the failure".to_string(),
                source_session_ids: vec![],
                token_estimate: 4,
                created_at: now_ms(),
                character_id: None,
                universe_id: None,
            })
            .unwrap();
        // Simulate the locked/busy summary DB that previously aborted 13 chat
        // tests after the user turn had already been persisted.
        db.with_connection(|conn| Ok(conn.execute_batch("DROP TABLE summaries")?))
            .unwrap();

        let degraded = service
            .build_system_prompt("", "anything", false)
            .await
            .unwrap()
            .expect("datetime still rides along");
        assert!(
            degraded.starts_with("Current datetime: ") && !degraded.contains("PAST CONTINUITY"),
            "a failed continuity read must degrade to datetime only: {degraded}"
        );

        let (client, _requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));
        let session = service.new_session_with_title("Custom title").unwrap();
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "turn survives a broken summary store",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .expect("the user turn must still be accepted");
    }

    #[tokio::test]
    async fn build_system_prompt_honors_wrapped_card_topics_opt_in() {
        let (_dir, db) = test_db();
        let session = ChatService::new(db.clone())
            .new_session_with_title("Wrapped card")
            .unwrap();
        MessageRepo::new(db.clone())
            .insert(&StoredMessage {
                id: new_id(),
                session_id: session.id.clone(),
                role: "user".to_string(),
                content: "garden roses bloom".to_string(),
                created_at: now_ms(),
                metadata: serde_json::json!({}),
            })
            .unwrap();
        SettingsRepo::new(db.clone())
            .set(
                CardsSettings::KEY,
                &CardsSettings {
                    active_card_id: "wrapped".to_string(),
                },
            )
            .unwrap();
        let card = serde_json::json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": {
                "name": "Wrapped",
                "extensions": { "airi": { "groundingTopicsEnabled": true } },
            },
        });
        CardRepo::new(db.clone())
            .insert("wrapped", &card.to_string(), "Wrapped")
            .unwrap();

        let service = ChatService::new(db);
        let system = service
            .build_system_prompt(&session.id, "anything", false)
            .await
            .unwrap()
            .expect("a spec-wrapped card must still opt in");
        assert!(system.contains("[RECENT TOPICS]"));
    }

    fn account(id: &str, kind: ProviderKind, instance: &str) -> StoredProvider {
        StoredProvider {
            id: id.into(),
            kind,
            config: serde_json::json!({"baseUrl":"https://unused.invalid/v1", "model":"google/gemini"}),
            enabled: true,
            updated_at: 0,
            instance_id: instance.into(),
            label: String::new(),
            is_primary: !instance.is_empty(),
        }
    }

    #[test]
    fn retrieval_never_borrows_a_sibling_for_an_unavailable_selection() {
        let (_dir, db) = test_db();
        enable_grounding_memory(&db);
        let rows = ProviderRepo::new(db.clone());
        rows.upsert_instance(&account("ollama", ProviderKind::LocalServer, ""))
            .unwrap();
        rows.upsert_instance(&account("ollama", ProviderKind::GoogleGemini, "work"))
            .unwrap();
        rows.upsert_instance(&account(
            "deepgram-transcription",
            ProviderKind::OpenAiCompatible,
            "",
        ))
        .unwrap();
        let service = ChatService::new(db);
        let can_embed = |selector: &str| {
            let Ok((id, config)) = service.card_provider(selector) else {
                return false;
            };
            service
                .turn_retrieval("query", Some((id, &config)))
                .is_some()
        };
        for selector in [
            "",
            "ollama",
            "ollama:work",
            "ollama:missing",
            "deepgram-transcription",
        ] {
            assert!(
                !can_embed(selector),
                "unexpected embedding route for {selector}"
            );
        }
        assert!(can_embed("ollama:*"));
    }

    #[tokio::test]
    async fn accepted_turn_keeps_its_embedding_account_when_caption_changes_selection() {
        use mockito::{Matcher, Server};
        const SSE: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"reply\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        let (_dir, db) = test_db();
        seed_semantic_memory(&db);
        let mut server = Server::new_async().await;
        let settings = SettingsRepo::new(db.clone());
        let rows = ProviderRepo::new(db.clone());
        for id in ["first", "other"] {
            let mut row = account(id, ProviderKind::OpenAiCompatible, "work");
            row.config =
                serde_json::json!({"apiKey":id, "baseUrl":format!("{}/{id}",server.url())});
            rows.upsert_instance(&row).unwrap();
        }
        let select = move |id: &str| {
            settings
                .set(
                    ChatProviderSettings::KEY,
                    &ChatProviderSettings {
                        active_provider: format!("{id}:work"),
                        active_model: "google/gemini".into(),
                    },
                )
                .unwrap()
        };
        select("first");
        let caption = server
            .mock("POST", "/first/chat/completions")
            .match_header("authorization", "Bearer first")
            .match_body(Matcher::Regex("image_url".into()))
            .with_header("content-type", "text/event-stream")
            .with_body_from_request(move |_| {
                select("other");
                SSE.as_bytes().to_vec()
            })
            .create_async()
            .await;
        let embed = server
            .mock("POST", "/first/embeddings")
            .match_header("authorization", "Bearer first")
            .match_body(Matcher::PartialJson(
                serde_json::json!({"input":["indigo quartz"]}),
            ))
            .with_body(r#"{"data":[{"index":0,"embedding":[1.0,0.0]}]}"#)
            .create_async()
            .await;
        let other = server
            .mock("POST", "/other/embeddings")
            .expect(0)
            .create_async()
            .await;
        let answer = server
            .mock("POST", "/first/chat/completions")
            .match_header("authorization", "Bearer first")
            .match_body(Matcher::Regex("The user's cat is named Miso".into()))
            .with_header("content-type", "text/event-stream")
            .with_body(SSE)
            .create_async()
            .await;
        let service = ChatService::new(db.clone()).with_turn_context(
            Some((
                "hero".into(),
                AiriExtension {
                    grounding_memory_enabled: Some(true),
                    ..Default::default()
                },
            )),
            SummaryScope::default(),
            0,
        );
        let session = service.new_session_with_title("Pinned account").unwrap();
        let user = StoredMessage {
            id: new_id(),
            session_id: session.id.clone(),
            role: "user".into(),
            content: "indigo quartz".into(),
            created_at: now_ms(),
            metadata: serde_json::json!({}),
        };
        MessageRepo::new(db).insert(&user).unwrap();
        let admitted = rows.get_instance("first", "work").unwrap().unwrap();
        let outcome = service
            .send_accepted_message_with_attachments(
                &session.id,
                "openai-compatible",
                serde_json::from_value(admitted.config).unwrap(),
                "google/gemini",
                &user.content,
                "",
                "answer",
                Some(&user.id),
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[image_attachment()],
                false,
                None,
                false,
                Arc::new(TurnBuffer::default()),
                Arc::new(|_, _| {}),
            )
            .await
            .unwrap();
        assert_eq!(outcome.content, "reply");
        assert_eq!(
            service
                .settings
                .get::<ChatProviderSettings>(ChatProviderSettings::KEY)
                .unwrap()
                .unwrap()
                .active_provider,
            "other:work"
        );
        caption.assert_async().await;
        embed.assert_async().await;
        other.assert_async().await;
        answer.assert_async().await;
    }

    #[tokio::test]
    async fn injected_chat_and_native_engines_do_not_acquire_embedding_authority() {
        let (_dir, db) = test_db();
        enable_grounding_memory(&db);
        seed_semantic_memory(&db);
        let mut server = mockito::Server::new_async().await;
        let blocked = server
            .mock("POST", "/embeddings")
            .expect(0)
            .create_async()
            .await;
        let config = ProviderConfig {
            base_url: Some(server.url()),
            api_key: Some("old-key".into()),
            ..Default::default()
        };
        let mut stale = account("openai-compatible", ProviderKind::OpenAiCompatible, "");
        stale.config = serde_json::to_value(&config).unwrap();
        ProviderRepo::new(db.clone())
            .upsert_instance(&stale)
            .unwrap();
        let service = ChatService::new(db);
        service
            .settings
            .set(
                ChatProviderSettings::KEY,
                &ChatProviderSettings {
                    active_provider: "openai-compatible".into(),
                    active_model: "custom".into(),
                },
            )
            .unwrap();
        let preview = service
            .build_system_prompt("", "private preview", false)
            .await
            .unwrap()
            .unwrap();
        assert!(!preview.contains("The user's cat is named Miso"));
        for id in [
            "llama-cpp-local",
            "kokoro-local",
            "openai-audio-transcription",
            "openai-compatible:work",
        ] {
            assert!(
                service
                    .turn_retrieval("query", Some((id, &config)))
                    .is_none(),
                "unexpected HTTP authority for {id}"
            );
        }
        let (client, requests) = MockChatClient::recording(&["injected reply"]);
        service.register_client("openai-compatible", Arc::new(client));
        let outcome = service
            .send_message_with_attachments(
                None,
                "openai-compatible",
                config,
                "custom",
                "private query",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(outcome.content, "injected reply");
        assert!(requests.lock().unwrap()[0]
            .messages
            .iter()
            .any(|m| m.content == "private query"));
        blocked.assert_async().await;
    }

    #[tokio::test]
    async fn all_universe_rag_card_paths_enable_retrieval() {
        use crate::cards::{AiriCognition, AiriCognitionSearchEngine, AiriUniverseRag};

        let cases: [(&str, AiriExtension); 3] = [
            (
                "universeRag.enabled",
                AiriExtension {
                    universe_rag: Some(AiriUniverseRag {
                        enabled: Some(true),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ),
            (
                "firstHopProcessor",
                AiriExtension {
                    first_hop_processor: Some(crate::cards::AiriFirstHopProcessor::UniverseRag),
                    ..Default::default()
                },
            ),
            (
                "cognition.searchEngine.universeRagEnabled",
                AiriExtension {
                    cognition: Some(AiriCognition {
                        search_engine: Some(AiriCognitionSearchEngine {
                            universe_rag_enabled: Some(true),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ),
        ];
        for (name, extension) in cases {
            let (_dir, db) = test_db();
            set_active_airi(&db, extension);
            seed_semantic_memory(&db);
            let mut service = ChatService::new(db);
            service.set_retrieval_embedder(Arc::new(ConstantEmbedder));
            let system = service
                .build_system_prompt("", "cat", false)
                .await
                .unwrap()
                .unwrap_or_default();
            assert!(
                system.contains("[GROUNDED LONG-TERM MEMORIES]"),
                "{name} must enable retrieval: {system}"
            );
        }
    }

    #[tokio::test]
    async fn semantic_grounding_with_no_hits_leaves_prompt_shape_unchanged() {
        let (_dir, db) = test_db();
        enable_grounding_memory(&db);
        let mut service = ChatService::new(db);
        service.set_retrieval_embedder(Arc::new(ConstantEmbedder));

        let no_hits = service
            .build_system_prompt("", "what is my cat's name", false)
            .await
            .unwrap()
            .expect("datetime still rides along");
        assert!(
            no_hits.starts_with("Current datetime: ")
                && !no_hits.contains("[GROUNDED LONG-TERM MEMORIES]"),
            "no retrieval hits must leave datetime only: {no_hits}"
        );
        let no_hits_a2ui = service
            .build_system_prompt("", "what is my cat's name", true)
            .await
            .unwrap()
            .expect("A2UI turn must keep its instruction");
        assert!(
            no_hits_a2ui.starts_with(A2UI_SYSTEM_PROMPT)
                && no_hits_a2ui.contains("\n\nCurrent datetime: "),
            "no retrieval hits must leave A2UI + datetime: {no_hits_a2ui}"
        );
    }

    #[tokio::test]
    async fn opted_in_card_injects_semantic_block_before_recent_topics() {
        let (_dir, db) = test_db();
        enable_grounding_memory(&db);
        seed_semantic_memory(&db);
        let embedder: Arc<dyn Embedder> = Arc::new(ConstantEmbedder);
        let mut service = ChatService::new(db.clone());
        service.set_retrieval_embedder(embedder);
        let session = service.new_session_with_title("Custom title").unwrap();
        MessageRepo::new(db.clone())
            .insert(&StoredMessage {
                id: new_id(),
                session_id: session.id.clone(),
                role: "user".to_string(),
                content: "garden roses bloom".to_string(),
                created_at: now_ms(),
                metadata: serde_json::json!({}),
            })
            .unwrap();

        let plain = service
            .build_system_prompt(&session.id, "tell me about the cat", false)
            .await
            .unwrap()
            .expect("semantic memory must produce a system prompt");
        assert!(plain.contains("[GROUNDED LONG-TERM MEMORIES]"), "{plain}");
        assert!(plain.contains("The user's cat is named Miso"), "{plain}");
        assert!(plain.contains("[RECENT TOPICS]"), "{plain}");
        let semantic = plain.find("[GROUNDED LONG-TERM MEMORIES]").unwrap();
        let topics = plain.find("[RECENT TOPICS]").unwrap();
        assert!(
            semantic < topics,
            "semantic memories must precede recent topics"
        );
    }

    #[tokio::test]
    async fn card_gate_off_emits_no_semantic_block() {
        let (_dir, db) = test_db();
        // Topics opt in; memory does not.
        enable_grounding_topics(&db);
        seed_semantic_memory(&db);
        let embedder: Arc<dyn Embedder> = Arc::new(ConstantEmbedder);
        let mut service = ChatService::new(db.clone());
        service.set_retrieval_embedder(embedder);
        let session = service.new_session_with_title("Custom title").unwrap();
        MessageRepo::new(db.clone())
            .insert(&StoredMessage {
                id: new_id(),
                session_id: session.id.clone(),
                role: "user".to_string(),
                content: "garden roses bloom".to_string(),
                created_at: now_ms(),
                metadata: serde_json::json!({}),
            })
            .unwrap();

        let plain = service
            .build_system_prompt(&session.id, "tell me about the cat", false)
            .await
            .unwrap()
            .expect("topics still produce a system prompt");
        assert!(plain.contains("[RECENT TOPICS]"));
        assert!(!plain.contains("[GROUNDED LONG-TERM MEMORIES]"), "{plain}");
        assert!(!plain.contains("The user's cat is named Miso"), "{plain}");
    }

    #[test]
    fn retrieval_min_score_uses_ts_precedence_and_default() {
        use crate::cards::{AiriCognition, AiriCognitionSearchEngine, AiriUniverseRag};

        let engine = |threshold| AiriCognition {
            search_engine: Some(AiriCognitionSearchEngine {
                relevance_threshold: Some(threshold),
                ..Default::default()
            }),
            ..Default::default()
        };
        let rag = |min_score| AiriUniverseRag {
            min_score: Some(min_score),
            ..Default::default()
        };

        // relevanceThreshold wins when both card paths set a floor.
        assert_eq!(
            retrieval_min_score(Some(&AiriExtension {
                cognition: Some(engine(0.7)),
                universe_rag: Some(rag(0.4)),
                ..Default::default()
            })),
            0.7
        );
        // 0.0 wins over the fallback: TS uses ??, not truthiness.
        assert_eq!(
            retrieval_min_score(Some(&AiriExtension {
                cognition: Some(engine(0.0)),
                universe_rag: Some(rag(0.4)),
                ..Default::default()
            })),
            0.0
        );
        // universeRag.minScore is the fallback when relevanceThreshold is absent.
        assert_eq!(
            retrieval_min_score(Some(&AiriExtension {
                universe_rag: Some(rag(0.4)),
                ..Default::default()
            })),
            0.4
        );
        assert_eq!(
            retrieval_min_score(Some(&AiriExtension {
                cognition: Some(engine(0.6)),
                ..Default::default()
            })),
            0.6
        );
        // 0.25 survives when neither path sets a floor, or there is no card.
        assert_eq!(retrieval_min_score(Some(&AiriExtension::default())), 0.25);
        assert_eq!(retrieval_min_score(None), 0.25);
    }

    #[tokio::test]
    async fn min_score_filters_low_scoring_memories_from_system_prompt() {
        let (_dir, db) = test_db();
        // A 0.5 floor keeps the ~0.79 Miso hit but drops the 0.0 one.
        set_active_airi(
            &db,
            AiriExtension {
                grounding_memory_enabled: Some(true),
                cognition: Some(crate::cards::AiriCognition {
                    search_engine: Some(crate::cards::AiriCognitionSearchEngine {
                        relevance_threshold: Some(0.5),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let embedder: Arc<dyn Embedder> = Arc::new(SplitEmbedder);
        JournalRepo::new(db.clone())
            .append("note", "The cat is named Miso", Some(&[1.0, 0.0]))
            .unwrap();
        JournalRepo::new(db.clone())
            .append("note", "utterly unrelated zephyr", Some(&[0.0, 1.0]))
            .unwrap();
        let mut service = ChatService::new(db);
        service.set_retrieval_embedder(embedder);

        let kept = service
            .build_system_prompt("", "tell me about Miso", false)
            .await
            .unwrap()
            .expect("a hit above the floor must still be injected");
        assert!(kept.contains("The cat is named Miso"), "{kept}");
        assert!(!kept.contains("utterly unrelated zephyr"), "{kept}");
    }

    #[tokio::test]
    async fn zero_score_memories_are_not_evidence_even_at_a_zero_threshold() {
        let (_dir, db) = test_db();
        // TS parity: a card asking for 0.0 wins the precedence chain, but a
        // zero-score hit is not evidence and must still be filtered.
        set_active_airi(
            &db,
            AiriExtension {
                grounding_memory_enabled: Some(true),
                cognition: Some(crate::cards::AiriCognition {
                    search_engine: Some(crate::cards::AiriCognitionSearchEngine {
                        relevance_threshold: Some(0.0),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let embedder: Arc<dyn Embedder> = Arc::new(SplitEmbedder);
        JournalRepo::new(db.clone())
            .append("note", "The cat is named Miso", Some(&[1.0, 0.0]))
            .unwrap();
        let mut service = ChatService::new(db);
        service.set_retrieval_embedder(embedder);

        let prompt = service
            .build_system_prompt("", "quartz notebook", false)
            .await
            .unwrap();
        let prompt = prompt.expect("datetime still rides along");
        assert!(
            !prompt.contains("[GROUNDED LONG-TERM MEMORIES]") && !prompt.contains("Miso"),
            "zero-score hits must never become grounding: {prompt:?}"
        );
    }

    #[tokio::test]
    async fn scoped_journal_grounding_survives_full_continuity_budget() {
        let (_dir, db) = test_db();
        enable_grounding_memory(&db);
        let mut service = ChatService::new(db.clone());
        service.set_retrieval_embedder(Arc::new(ConstantEmbedder));
        let session = service.new_session_with_title("Scoped journal").unwrap();
        SessionRepo::new(db.clone())
            .update(
                &session.id,
                None,
                Some(&serde_json::json!({
                    "characterId":"b", "universeId":"story"
                })),
            )
            .unwrap();
        let journal = JournalRepo::new(db.clone());
        let scope = JournalScope {
            character_id: Some("b".into()),
            universe_id: Some("story".into()),
        };
        journal
            .append_scoped("note", "sunflower pact", Some(&[1.0, 0.0]), &scope)
            .unwrap();
        journal
            .append_scoped("note", "garden herbs", None, &scope)
            .unwrap();
        for (character, universe, text) in [
            ("a", "story", "garden secret"),
            ("b", "other", "garden private"),
        ] {
            journal
                .append_scoped(
                    "note",
                    text,
                    Some(&[1.0, 0.0]),
                    &JournalScope {
                        character_id: Some(character.into()),
                        universe_id: Some(universe.into()),
                    },
                )
                .unwrap();
        }
        anima_store::MemoryEmbeddingRepo::new(db.clone())
            .upsert(&anima_store::MemoryEmbeddingRecord {
                id: "orphan".into(),
                kind: "journal".into(),
                content: "garden orphan".into(),
                vector: vec![1.0, 0.0],
                created_at: now_ms(),
            })
            .unwrap();
        for day in recent_utc_day_keys(now_ms() / 1000) {
            SummaryRepo::new(db.clone())
                .insert(&StoredSummary {
                    id: new_id(),
                    day,
                    content: "continuity ".repeat(320),
                    source_session_ids: vec![],
                    token_estimate: 900,
                    created_at: now_ms(),
                    character_id: None,
                    universe_id: None,
                })
                .unwrap();
        }
        let prompt = service
            .build_system_prompt(&session.id, "garden", false)
            .await
            .unwrap()
            .unwrap();
        assert!(prompt.contains("continuity"));
        assert!(prompt.contains("sunflower pact"));
        assert!(prompt.contains("garden herbs"));
        assert!(!prompt.contains("garden private"));
        assert!(!prompt.contains("garden secret"));
        assert!(!prompt.contains("garden orphan"));
    }

    #[tokio::test]
    async fn semantic_grounding_emits_a_single_header() {
        let (_dir, db) = test_db();
        enable_grounding_memory(&db);
        seed_semantic_memory(&db);
        let mut service = ChatService::new(db);
        service.set_retrieval_embedder(Arc::new(ConstantEmbedder));

        let system = service
            .build_system_prompt("", "tell me about the cat", false)
            .await
            .unwrap()
            .expect("semantic memory must produce a system prompt");
        assert_eq!(
            system.matches("[GROUNDED LONG-TERM MEMORIES]").count(),
            1,
            "the retrieval header must not be nested in the grounding header: {system}"
        );
        assert!(
            !system.contains("Relevant memories (retrieved automatically"),
            "build_prompt_block's header must not reach the prompt: {system}"
        );
    }

    #[tokio::test]
    async fn embedding_failure_does_not_abort_the_turn() {
        let (_dir, db) = test_db();
        enable_grounding_memory(&db);
        seed_semantic_memory(&db);
        let mut service = ChatService::new(db);
        service.set_retrieval_embedder(Arc::new(BrokenEmbedder));
        let (client, requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));
        let session = service.new_session_with_title("Custom title").unwrap();

        let outcome = service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "totally unrelated qqq",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .expect("embedding failure must not abort the turn");
        assert_eq!(outcome.content, "reply");

        let recorded = requests.lock().unwrap();
        let request = recorded
            .iter()
            .find(|req| {
                req.messages
                    .iter()
                    .any(|m| m.content == "totally unrelated qqq")
            })
            .expect("no provider request for the user turn");
        assert!(
            !request
                .system
                .as_deref()
                .unwrap_or_default()
                .contains("[GROUNDED LONG-TERM MEMORIES]"),
            "a failed embedder with no lexical overlap must not inject memories"
        );
    }

    #[tokio::test]
    async fn send_message_without_summaries_adds_only_recent_topics() {
        let (_dir, db) = test_db();
        enable_grounding_topics(&db);
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));

        let session = service.new_session_with_title("Custom title").unwrap();
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "plain no memory",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "widget no memory",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                true,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        let recorded = requests.lock().unwrap();
        let request_for = |text: &str| {
            recorded
                .iter()
                .find(|req| req.messages.iter().any(|m| m.content == text))
                .unwrap_or_else(|| panic!("no provider request for {text:?}"))
        };
        let plain = request_for("plain no memory")
            .system
            .as_deref()
            .expect("recent topics ground even a turn with no summaries");
        assert!(plain.contains("[RECENT TOPICS]"));
        assert!(plain.contains("plain memory (weight: 1.50)"));
        assert!(!plain.contains("[PAST CONTINUITY / DAILY SUMMARIES]"));
        assert!(!plain.contains("v0.9"));

        let a2ui = request_for("widget no memory")
            .system
            .as_deref()
            .expect("A2UI turn still needs its system prompt");
        assert!(a2ui.starts_with(A2UI_SYSTEM_PROMPT));
        assert!(a2ui.contains("\n\n[RECENT TOPICS]"));
        assert!(!a2ui.contains("[PAST CONTINUITY / DAILY SUMMARIES]"));
    }

    #[test]
    fn recent_utc_day_keys_cover_today_and_previous_two_days() {
        // 2026-11-26T00:00:00Z
        let midnight = 1_795_651_200;
        assert_eq!(
            recent_utc_day_keys(midnight),
            vec!["2026-11-26", "2026-11-25", "2026-11-24"]
        );
        // Late in the same UTC day must not roll over.
        assert_eq!(recent_utc_day_keys(midnight + 86_399)[0], "2026-11-26");
    }

    #[tokio::test]
    async fn stop_during_ready_chunk_keeps_only_that_prefix_and_never_polls_the_tail() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        let session = service.new_session_with_title("Ready stream").unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let polls = Arc::new(AtomicUsize::new(0));
        let mut rx = service.subscribe();
        service.register_client(
            "mock",
            Arc::new(StopOnFirstChunk {
                cancel: cancel.clone(),
                polls: polls.clone(),
            }),
        );
        let result = service
            .stream_inner_for_test(session.id.clone(), vec![], cancel)
            .await
            .unwrap();
        assert!(result.stopped);
        assert_eq!(result.content, "kept ");
        assert_eq!(polls.load(Ordering::SeqCst), 1);
        let row = MessageRepo::new(db)
            .get(&result.assistant_message_id.unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(row.session_id, session.id);
        assert_eq!(row.content, "kept ");
        assert_eq!(row.metadata["turnOutcome"], "cancelled");
        let deltas: Vec<_> = drain_events(&mut rx)
            .into_iter()
            .filter_map(|event| match event {
                ChatEvent::Delta { delta, .. } => Some(delta),
                _ => None,
            })
            .collect();
        assert_eq!(deltas, ["kept "]);
    }

    #[tokio::test]
    async fn stopping_from_the_native_observer_blocks_ready_cues() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        let session = service.new_session_with_title("Native stop").unwrap();
        service.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&[
                "hello <|ACT:emotion=happy|>",
                "<|ACT:emotion=sad|>later",
            ])),
        );
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let tags = Arc::new(Mutex::new(Vec::new()));
        let observed = tags.clone();
        let parser = Mutex::new(crate::acting::CueParser::default());
        let buffer = Arc::new(TurnBuffer::default());
        let result = service
            .send_accepted_message_with_attachments(
                &session.id,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "",
                "",
                "accepted-id",
                None,
                cancel,
                false,
                None,
                &[],
                true,
                None,
                false,
                buffer.clone(),
                Arc::new(move |delta, _| {
                    let cues = parser.lock().unwrap().feed(delta, false);
                    observed
                        .lock()
                        .unwrap()
                        .extend(cues.into_iter().map(|cue| cue.tag));
                    stop.store(true, Ordering::SeqCst);
                }),
            )
            .await
            .unwrap();
        assert!(result.stopped);
        assert_eq!(result.content, "hello <|ACT:emotion=happy|>");
        assert_eq!(buffer.revision(), 1);
        assert_eq!(tags.lock().unwrap().as_slice(), ["happy"]);
        let row = MessageRepo::new(db).get("accepted-id").unwrap().unwrap();
        assert_eq!(row.content, result.content);
        assert_eq!(row.metadata["turnOutcome"], "pending");
    }

    // A Stop concurrent with the first successful poll must not discard its
    // result, nor deliver the next (already-ready) cue to observers.
    struct StopOnFirstChunk {
        cancel: Arc<AtomicBool>,
        polls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl ChatProvider for StopOnFirstChunk {
        fn id(&self) -> &str {
            "mock"
        }

        async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
            Ok(vec![])
        }

        async fn stream(&self, _: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
            let cancel = self.cancel.clone();
            let polls = self.polls.clone();
            let chunks = ["kept ", "<|ACT:emotion=happy|>", "tail"];
            Ok(Box::pin(futures_util::stream::iter(chunks).map(
                move |text| {
                    polls.fetch_add(1, Ordering::SeqCst);
                    cancel.store(true, Ordering::SeqCst);
                    Ok(ChatChunk::text(text.to_string()))
                },
            )))
        }
    }

    #[tokio::test]
    async fn stop_cancels_a_pending_stream() {
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        let service = ChatService::new(db);
        let mut rx = service.subscribe();
        service.register_client("mock", Arc::new(MockChatClient::pending()));

        let svc = service.clone();
        let handle = tokio::spawn(async move {
            svc.send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
        });

        // Wait until the generation registered its stop flag.
        let mut session_id = None;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let guard = service.cancels.lock().unwrap();
            if let Some(id) = guard.keys().next() {
                session_id = Some(id.clone());
                break;
            }
        }
        let session_id = session_id.expect("stream never registered a stop flag");
        assert!(service.stop(session_id.clone()).await.unwrap());

        let outcome = handle.await.unwrap().unwrap();
        assert!(outcome.stopped);
        assert_eq!(outcome.session_id, session_id);
        assert_eq!(outcome.content, "");
        assert!(outcome.assistant_message_id.is_none());
        assert_eq!(service.status(&session_id), ChatStatus::Idle);

        // Stopping again reports nothing in flight.
        assert!(!service.stop(session_id).await.unwrap());

        // Only the user message was persisted.
        let messages = anima_store::MessageRepo::new(verify_db)
            .list(&outcome.session_id)
            .unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, "user");

        let events = drain_events(&mut rx);
        assert!(events.iter().any(|ev| matches!(
            ev,
            ChatEvent::StatusChanged {
                status: ChatStatus::Idle,
                ..
            }
        )));
    }

    #[tokio::test]
    async fn earlier_turn_finish_does_not_clobber_newer_cancel_handle() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        service.register_client("mock", Arc::new(MockChatClient::pending()));

        let session = service.new_session().unwrap();
        let cancel_1 = Arc::new(AtomicBool::new(false));
        let cancel_2 = Arc::new(AtomicBool::new(false));

        service.register_cancel(&session.id, &cancel_1);
        let svc = service.clone();
        let sid = session.id.clone();
        let c1 = cancel_1.clone();
        let handle = tokio::spawn(async move {
            svc.send_message_with_attachments(
                Some(&sid),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "turn 1",
                "",
                None,
                c1,
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
        });

        // Wait until Turn 1 enters streaming with cancel_1 registered.
        for _ in 0..100 {
            if service.status(&session.id) == ChatStatus::Streaming {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(service.status(&session.id), ChatStatus::Streaming);

        // Simulate a newer queued turn registering cancel_2 for the same session.
        service.register_cancel(&session.id, &cancel_2);

        // Finish Turn 1 by flipping only cancel_1.
        cancel_1.store(true, Ordering::SeqCst);
        let outcome = handle.await.unwrap().unwrap();
        assert!(outcome.stopped);

        // Turn 1's cleanup MUST NOT have removed cancel_2 from the map.
        {
            let guard = service.cancels.lock().unwrap();
            let current = guard
                .get(&session.id)
                .expect("newer cancel handle must still be registered");
            assert!(
                Arc::ptr_eq(current, &cancel_2),
                "registered cancel handle must still be cancel_2"
            );
        }
        assert!(
            service.stop(session.id.clone()).await.unwrap(),
            "stop must still reach cancel_2"
        );
        assert!(cancel_2.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn preregistered_cancel_stops_a_stream_before_it_registers() {
        // The daemon arms this flag in its chat.send handler, before the
        // background turn starts. A cancel immediately after the ack can
        // arrive before the stream polls its flag; the generation must still
        // stop and must not persist an assistant message.
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        let service = ChatService::new(db);
        let (provider, requests) = MockChatClient::recording(&["must not run"]);
        service.register_client("mock", Arc::new(provider));
        let cancel = Arc::new(AtomicBool::new(false));
        let session = service.new_session().unwrap();
        cancel.store(true, Ordering::SeqCst);
        service.register_cancel(&session.id, &cancel);

        assert!(service.stop(session.id.clone()).await.unwrap());
        let outcome = service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "stop me",
                "",
                None,
                cancel,
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        assert!(outcome.stopped);
        assert_eq!(outcome.content, "");
        assert!(outcome.assistant_message_id.is_none());
        assert_eq!(service.status(&session.id), ChatStatus::Idle);
        assert!(requests.lock().unwrap().is_empty());
        let messages = MessageRepo::new(verify_db).list(&session.id).unwrap();
        assert_eq!(
            messages.len(),
            1,
            "cancelled turn must not persist an assistant message"
        );
        assert_eq!(messages[0].role, "user");
    }

    #[tokio::test]
    async fn trigger_only_budgets_the_assistant_tail() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        let (client, requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));
        let session = service.new_session_with_title("Trigger budget").unwrap();
        let repo = MessageRepo::new(db);
        for (role, tokens, created_at) in [("user", 11900, 1), ("assistant", 5000, 2)] {
            repo.insert(&StoredMessage {
                id: new_id(),
                session_id: session.id.clone(),
                role: role.into(),
                content: "x".repeat(4 * tokens),
                created_at,
                metadata: serde_json::json!({}),
            })
            .unwrap();
        }
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                true,
                None,
                false,
            )
            .await
            .unwrap();
        let recorded = requests.lock().unwrap();
        let messages = &recorded[0].messages;
        assert_eq!(messages.last().unwrap().role, Role::Assistant);
        assert!(
            messages
                .iter()
                .map(|m| estimate_tokens(&m.content))
                .sum::<usize>()
                <= HISTORY_PROMPT_TOKEN_THRESHOLD
        );
    }

    #[tokio::test]
    async fn trigger_only_skips_user_insert_and_still_generates() {
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::recording(&["trigger reply"]);
        service.register_client("mock", Arc::new(client));
        let session = service.new_session_with_title("Trigger only").unwrap();
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "seed turn",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        let outcome = service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "",
                "PERSONA-TRIGGER",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                true,
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(outcome.content, "trigger reply");
        let messages = anima_store::MessageRepo::new(verify_db)
            .list(&session.id)
            .unwrap();
        let user_messages: Vec<_> = messages.iter().filter(|m| m.role == "user").collect();
        assert_eq!(
            user_messages.len(),
            1,
            "trigger-only turn must not insert a second user row"
        );
        assert_eq!(user_messages[0].content, "seed turn");
        let recorded = requests.lock().unwrap();
        assert!(recorded.iter().any(|req| req
            .system
            .as_deref()
            .is_some_and(|s| s.starts_with("PERSONA-TRIGGER"))));
    }

    #[tokio::test]
    async fn attachments_are_persisted_in_user_metadata_only() {
        use base64::Engine as _;

        let (_dir, db) = test_db();
        let verify_db = db.clone();
        let service = ChatService::new(db);
        service.register_client("mock", Arc::new(MockChatClient::scripted(&["ok"])));
        let raw = [0x00, 0x80, 0xff];
        let attachments = vec![anima_types::AttachmentDescriptor {
            mime_type: "Image/PNG".into(),
            data: Arc::from(&raw[..]),
            file_name: Some("猫.png".into()),
            url: None,
        }];

        let outcome = service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "look",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &attachments,
                false,
                None,
                false,
            )
            .await
            .unwrap();

        let messages = anima_store::MessageRepo::new(verify_db)
            .list(&outcome.session_id)
            .unwrap();
        let user = messages.iter().find(|m| m.role == "user").unwrap();
        assert_eq!(
            user.content, "look",
            "attachment data must not leak into text"
        );
        assert_eq!(user.metadata["attachments"][0]["mimeType"], "Image/PNG");
        assert_eq!(user.metadata["attachments"][0]["data"], "AID/");
        assert_eq!(user.metadata["attachments"][0]["fileName"], "猫.png");
        assert!(user.metadata["attachments"][0].get("url").is_none());
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(user.metadata["attachments"][0]["data"].as_str().unwrap())
                .unwrap(),
            raw.to_vec()
        );

        let assistant = messages.iter().find(|m| m.role == "assistant").unwrap();
        assert!(
            assistant.metadata.get("attachments").is_none(),
            "attachments belong to the user turn only"
        );
    }

    #[tokio::test]
    async fn send_message_with_attachments_prepends_persona_before_a2ui() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));
        let session = service.new_session_with_title("Custom title").unwrap();
        let persona = "PERSONA-ONE\nNickname: Ari";
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "persona check",
                persona,
                None,
                Arc::new(AtomicBool::new(false)),
                true,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        let recorded = requests.lock().unwrap();
        let system = recorded
            .iter()
            .find(|req| req.messages.iter().any(|m| m.content == "persona check"))
            .and_then(|req| req.system.clone())
            .expect("persona turn must reach the provider");
        assert!(
            system.starts_with(&format!("{persona}\n")),
            "persona must be the first system section: {system:?}"
        );
        assert!(
            system.find("v0.9").is_some_and(|i| i > persona.len()),
            "daemon A2UI suffix must follow the persona: {system:?}"
        );
    }

    #[tokio::test]
    async fn scene_hint_is_appended_verbatim_after_grounding_and_bounded() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));
        let session = service.new_session_with_title("Scene hint").unwrap();
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "scene check",
                "PERSONA-SCENE",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                Some("Current Scene: Cyber Cafe (Vibe: Neon lights and rain outside)"),
                false,
            )
            .await
            .unwrap();
        let system = {
            let recorded = requests.lock().unwrap();
            recorded
                .iter()
                .find(|req| req.messages.iter().any(|m| m.content == "scene check"))
                .and_then(|req| req.system.clone())
                .expect("scene-hint turn must reach the provider")
        };
        assert!(
            system.ends_with("Current Scene: Cyber Cafe (Vibe: Neon lights and rain outside)"),
            "hint must land verbatim at the tail: {system:?}"
        );
        assert!(
            system
                .find("Current datetime:")
                .is_some_and(|i| i < system.len() - 60),
            "hint must follow daemon grounding: {system:?}"
        );
        let long_hint = "x".repeat(3000);
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "long scene check",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                Some(&long_hint),
                false,
            )
            .await
            .unwrap();
        let system = {
            let recorded = requests.lock().unwrap();
            recorded
                .iter()
                .find(|req| req.messages.iter().any(|m| m.content == "long scene check"))
                .and_then(|req| req.system.clone())
                .unwrap()
        };
        assert!(
            system.contains("[...truncated to fit budget]"),
            "overlong hint must be bounded: {system:?}"
        );
        assert!(
            system.matches('x').count() <= 2500,
            "hint chars must cap at 2500: {system:?}"
        );
    }

    #[tokio::test]
    async fn failed_prefix_survives_reopen_without_becoming_retry_context() {
        let (dir, db) = test_db();
        let session = SessionRepo::new(db.clone())
            .create("retry", "Retry")
            .unwrap();
        let repo = MessageRepo::new(db.clone());
        for (id, outcome) in [("earlier", "complete"), ("unsealed", "pending")] {
            repo.insert(&StoredMessage {
                id: id.into(),
                session_id: session.id.clone(),
                role: "assistant".into(),
                content: id.into(),
                created_at: 1,
                metadata: serde_json::json!({"turnOutcome": outcome}),
            })
            .unwrap();
        }
        let service = ChatService::new(db);
        let mut rx = service.subscribe();
        let (provider, _) = MockChatClient::scripting(vec![Round {
            text: "unfinished reply".into(),
            ..Round::fail()
        }]);
        service.register_client("mock", Arc::new(provider));
        let error = service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "question",
                "",
                Some("failed-id"),
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("mock provider boom"));
        let events = drain_events(&mut rx);
        assert!(events
            .iter()
            .any(|event| matches!(event, ChatEvent::Error { .. })));
        assert!(!events
            .iter()
            .any(|event| matches!(event, ChatEvent::MessageDone { .. })));
        drop(service);
        drop(repo);

        let reopened = Database::open(&dir.path().join("chat.sqlite")).unwrap();
        let repo = MessageRepo::new(reopened.clone());
        let partial = repo.get("failed-id").unwrap().unwrap();
        assert_eq!(partial.session_id, session.id);
        assert_eq!(partial.role, "assistant");
        assert_eq!(partial.content, "unfinished reply");
        assert_eq!(partial.metadata["turnOutcome"], "failed");
        let service = ChatService::new(reopened);
        let (client, requests) = MockChatClient::recording(&["answer"]);
        service.register_client("mock", Arc::new(client));
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "",
                "",
                Some("answer-id"),
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                true,
                None,
                false,
            )
            .await
            .unwrap();
        let requests = requests.lock().unwrap();
        let transcript: Vec<_> = requests[0]
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect();
        assert_eq!(transcript, ["earlier", "question"]);
        assert_eq!(repo.get("failed-id").unwrap().unwrap(), partial);
        assert_eq!(repo.get("answer-id").unwrap().unwrap().content, "answer");
    }

    #[tokio::test]
    async fn assistant_id_collision_cannot_overwrite_or_touch_either_conversation() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        let first = service.new_session_with_title("First").unwrap();
        let second = service.new_session_with_title("Second").unwrap();
        let repo = MessageRepo::new(db.clone());
        let sessions = SessionRepo::new(db);
        service.register_client("mock", Arc::new(MockChatClient::scripted(&["replacement"])));
        let original = StoredMessage {
            id: "taken".into(),
            session_id: first.id.clone(),
            role: "user".into(),
            content: "keep me".into(),
            created_at: first.created_at,
            metadata: serde_json::json!({"source":"original"}),
        };
        repo.insert(&original).unwrap();
        for target in [&first, &second] {
            service
                .send_message_with_attachments(
                    Some(&target.id),
                    "mock",
                    ProviderConfig::default(),
                    "mock-model",
                    "",
                    "",
                    Some(&original.id),
                    Arc::new(AtomicBool::new(false)),
                    false,
                    None,
                    &[],
                    true,
                    None,
                    false,
                )
                .await
                .expect_err("an existing message ID must not be repurposed");
            assert_eq!(service.status(&target.id), ChatStatus::Error);
            assert_eq!(repo.get(&original.id).unwrap().unwrap(), original);
            assert_eq!(sessions.get(&target.id).unwrap().as_ref(), Some(target));
        }
        assert!(repo.list(&second.id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn provider_error_sets_error_status_and_broadcasts() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let mut rx = service.subscribe();
        service.register_client("mock", Arc::new(MockChatClient::failing()));

        let err = service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("mock provider boom"));

        let events = drain_events(&mut rx);
        assert!(events
            .iter()
            .any(|ev| matches!(ev, ChatEvent::Error { .. })));
        assert_eq!(service.status(&drain_session(&events)), ChatStatus::Error);
    }

    fn drain_session(events: &[ChatEvent]) -> String {
        events
            .iter()
            .find_map(|ev| match ev {
                ChatEvent::StatusChanged { session, .. } => Some(session.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn unknown_provider_without_registration_errors() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let err = service
            .send_message_with_attachments(
                None,
                "no-such-provider",
                ProviderConfig::default(),
                "m",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("no-such-provider"));
    }

    #[tokio::test]
    async fn delete_session_removes_messages() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        service.register_client("mock", Arc::new(MockChatClient::scripted(&["done"])));

        let outcome = service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        assert!(service
            .delete_session(outcome.session_id.clone())
            .await
            .unwrap());
        let messages = anima_store::MessageRepo::new(db)
            .list(&outcome.session_id)
            .unwrap();
        assert!(messages.is_empty());
        assert_eq!(service.status(&outcome.session_id), ChatStatus::Idle);
    }

    #[test]
    fn is_default_title_recognizes_placeholder() {
        assert!(is_default_title("New chat"));
        assert!(is_default_title("  "));
        assert!(is_default_title("NEW CHAT"));
        assert!(is_default_title(""));
        assert!(!is_default_title("My chat"));
        assert!(!is_default_title("new chatbot"));
    }

    #[test]
    fn sanitize_title_strips_quotes_punctuation_and_caps() {
        assert_eq!(sanitize_title("\"My Weekend Plans.\""), "My Weekend Plans");
        assert_eq!(sanitize_title("hello world"), "hello world");
        assert_eq!(sanitize_title(""), "");
        assert_eq!(sanitize_title("   \n  "), "");
        assert_eq!(
            sanitize_title("one two three four five six seven eight nine"),
            "one two three four five six"
        );
        let long = format!("{} {} {}", "a".repeat(30), "b".repeat(30), "c".repeat(30));
        assert!(sanitize_title(&long).chars().count() <= 64);
    }

    #[tokio::test]
    async fn auto_title_renames_default_title_after_first_reply() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        service.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&["Mock Title Here"])),
        );

        let session = service.new_session().unwrap();
        assert_eq!(session.title, "New chat");
        let outcome = service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hello",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        assert!(outcome.assistant_message_id.is_some());

        let stored = anima_store::SessionRepo::new(db)
            .get(&session.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.title, "Mock Title Here");
    }

    #[tokio::test]
    async fn auto_title_preserves_manual_rename_during_completion() {
        struct RenameDuringCompletion(SessionRepo);

        #[async_trait]
        impl ChatProvider for RenameDuringCompletion {
            fn id(&self) -> &str {
                "mock"
            }

            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }

            async fn stream(
                &self,
                request: ChatRequest,
            ) -> Result<ChatStream, anima_llm::LlmError> {
                // This still qualifies as a placeholder, but it is not the one
                // the title request was based on.
                assert!(self.0.update("chat", Some("NEW CHAT"), None).unwrap());
                MockChatClient::scripted(&["Generated title"])
                    .stream(request)
                    .await
            }
        }

        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        service
            .messages
            .insert_with_session(
                "New chat",
                &StoredMessage {
                    id: "reply".into(),
                    session_id: "chat".into(),
                    role: "assistant".into(),
                    content: "Hello!".into(),
                    created_at: 1,
                    metadata: serde_json::json!({}),
                },
            )
            .unwrap();
        service.register_client(
            "mock",
            Arc::new(RenameDuringCompletion(SessionRepo::new(db))),
        );

        let renamed = service
            .maybe_auto_title(
                "chat",
                "mock",
                ProviderConfig::default(),
                "mock-model",
                None,
            )
            .await
            .unwrap();
        assert!(!renamed);
        assert_eq!(
            service.sessions.get("chat").unwrap().unwrap().title,
            "NEW CHAT"
        );
    }

    #[tokio::test]
    async fn auto_title_keeps_custom_title() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        service.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&["Mock Title Here"])),
        );

        let session = service.new_session_with_title("My custom title").unwrap();
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hello",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        let stored = anima_store::SessionRepo::new(db)
            .get(&session.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.title, "My custom title");
    }

    #[tokio::test]
    async fn maybe_auto_title_skips_unconfigured_provider_and_multi_reply_sessions() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());

        // No provider registered and none in the static registry: silent skip.
        let session = service.new_session().unwrap();
        let renamed = service
            .maybe_auto_title(
                &session.id,
                "no-such-provider",
                ProviderConfig::default(),
                "m",
                None,
            )
            .await
            .unwrap();
        assert!(!renamed);
        assert_eq!(
            anima_store::SessionRepo::new(db.clone())
                .get(&session.id)
                .unwrap()
                .unwrap()
                .title,
            "New chat"
        );

        // Two assistant messages already: not the first reply, no rename.
        service.register_client("mock", Arc::new(MockChatClient::scripted(&["Some Title"])));
        let session2 = service.new_session().unwrap();
        for role in ["user", "assistant", "user", "assistant"] {
            anima_store::MessageRepo::new(db.clone())
                .insert(&anima_store::StoredMessage {
                    id: new_id(),
                    session_id: session2.id.clone(),
                    role: role.to_string(),
                    content: format!("{role} content"),
                    created_at: now_ms(),
                    metadata: serde_json::json!({}),
                })
                .unwrap();
        }
        let renamed = service
            .maybe_auto_title(
                &session2.id,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                None,
            )
            .await
            .unwrap();
        assert!(!renamed);
        assert_eq!(
            anima_store::SessionRepo::new(db)
                .get(&session2.id)
                .unwrap()
                .unwrap()
                .title,
            "New chat"
        );
    }

    fn llm_complete_request(messages: Vec<(&str, &str)>) -> anima_types::LlmCompleteRequest {
        anima_types::LlmCompleteRequest {
            provider_id: None,
            model: None,
            messages: messages
                .into_iter()
                .map(|(role, content)| anima_types::LlmCompleteMessage {
                    role: role.to_string(),
                    content: content.to_string(),
                })
                .collect(),
            schema: None,
            response_format: None,
            temperature: None,
            max_tokens: None,
            timeout_ms: None,
        }
    }

    #[tokio::test]
    async fn complete_returns_text_and_clamps_caps() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::recording(&["hello", " world"]);
        service.register_client("mock", Arc::new(client));
        let mut req = llm_complete_request(vec![("user", "hi")]);
        req.temperature = Some(99.0);
        req.max_tokens = Some(999_999);
        let reply = service
            .complete("mock", ProviderConfig::default(), "mock-model", req)
            .await
            .unwrap();
        assert_eq!(reply.text, "hello world");
        assert!(reply.json.is_none());
        assert_eq!(reply.provider_id, "mock");
        assert_eq!(reply.model, "mock-model");
        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].temperature, Some(2.0));
        assert_eq!(recorded[0].max_tokens, Some(8192));
        assert!(recorded[0].system.is_none());
        assert!(recorded[0].tools.is_empty());
    }

    #[tokio::test]
    async fn complete_json_mode_parses_first_balanced_object() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        service.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&[
                "pre {\"a\":{\"b\":1},\"s\":\"}brace\"} post",
            ])),
        );
        let mut req = llm_complete_request(vec![("user", "give json")]);
        req.response_format = Some("json".into());
        let reply = service
            .complete("mock", ProviderConfig::default(), "mock-model", req)
            .await
            .unwrap();
        assert_eq!(
            reply.json,
            Some(serde_json::json!({ "a": { "b": 1 }, "s": "}brace" }))
        );
    }

    #[tokio::test]
    async fn complete_json_parse_failure_is_scrubbed() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        service.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&["not json at all"])),
        );
        let mut req = llm_complete_request(vec![("user", "give json")]);
        req.response_format = Some("json".into());
        let err = service
            .complete("mock", ProviderConfig::default(), "mock-model", req)
            .await
            .expect_err("non-JSON in json mode must fail");
        let msg = format!("{err:#}");
        assert!(msg.contains("llm.complete"), "unexpected: {msg}");
        assert!(!msg.contains("not json at all"), "raw text leaked: {msg}");
    }

    #[tokio::test]
    async fn complete_json_mode_appends_schema_instruction() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::recording(&["{\"ok\":true}"]);
        service.register_client("mock", Arc::new(client));
        let mut req = llm_complete_request(vec![("user", "hi")]);
        req.schema = Some(serde_json::json!({ "type": "object" }));
        let reply = service
            .complete("mock", ProviderConfig::default(), "mock-model", req)
            .await
            .unwrap();
        assert_eq!(reply.json, Some(serde_json::json!({ "ok": true })));
        let recorded = requests.lock().unwrap();
        let last = recorded[0].messages.last().unwrap();
        assert_eq!(last.role, Role::System);
        assert!(
            last.content.contains("\"type\":\"object\"")
                || last.content.contains("\"type\": \"object\""),
            "schema instruction missing: {}",
            last.content
        );
    }

    fn narrative_request(context: &str) -> anima_types::DatingSimGenerateNarrativeRequest {
        anima_types::DatingSimGenerateNarrativeRequest {
            character_id: None,
            universe_id: None,
            context: context.to_string(),
            mood: Some(42.0),
            intimacy: Some(10.0),
        }
    }

    #[tokio::test]
    async fn generate_narrative_returns_validated_payload_and_prompt() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::recording(&[
            "{\"subtitle\":\"She smiles.\",\"topics\":[\"one\",\"two\",\"three\",\"four\",\"five\"]}",
        ]);
        service.register_client("mock", Arc::new(client));
        let reply = service
            .generate_narrative(
                "mock",
                ProviderConfig::default(),
                "mock-model",
                narrative_request("User: hi"),
            )
            .await
            .unwrap();
        assert_eq!(reply.subtitle, "She smiles.");
        // >4 trimmed to 4 (TS slice precedent).
        assert_eq!(reply.choices, ["one", "two", "three", "four"]);
        assert_eq!(reply.provider_id, "mock");
        assert_eq!(reply.model, "mock-model");
        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert!(recorded[0].tools.is_empty());
        assert!(recorded[0].system.is_none());
        let sys = &recorded[0].messages[0].content;
        assert!(sys.contains("Current mood: 42"), "{sys}");
        assert!(sys.contains("Current intimacy: 10"), "{sys}");
        assert!(recorded[0].messages[1].content.contains("User: hi"));
    }

    #[tokio::test]
    async fn generate_narrative_parse_failure_is_scrubbed() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        service.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&["SECRET-RAW not json"])),
        );
        let err = service
            .generate_narrative(
                "mock",
                ProviderConfig::default(),
                "mock-model",
                narrative_request("User: hi"),
            )
            .await
            .expect_err("non-JSON must fail");
        let msg = format!("{err:#}");
        assert!(msg.contains("dating_sim.generate_narrative"), "{msg}");
        assert!(!msg.contains("SECRET-RAW"), "raw text leaked: {msg}");
    }

    #[tokio::test]
    async fn generate_narrative_validation_failure_is_scrubbed() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        service.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&["{\"topics\":[\"one\"]}"])),
        );
        let err = service
            .generate_narrative(
                "mock",
                ProviderConfig::default(),
                "mock-model",
                narrative_request("User: hi"),
            )
            .await
            .expect_err("missing subtitle must fail validation");
        let msg = format!("{err:#}");
        assert!(msg.contains("failed validation"), "{msg}");
    }

    fn vision_describe_request(prompt: Option<&str>) -> anima_types::VisionDescribeRequest {
        anima_types::VisionDescribeRequest {
            provider_id: None,
            model: None,
            image: Arc::from(&b"hello"[..]),
            mime_type: "Image/PNG".to_string(),
            prompt: prompt.map(str::to_string),
            timeout_ms: None,
        }
    }

    #[tokio::test]
    async fn describe_vision_sends_image_part_and_caps_caption() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let long_caption = "x".repeat(5 * 1024);
        let (client, requests) = MockChatClient::recording(&[&long_caption]);
        service.register_client("mock", Arc::new(client));
        let reply = service
            .describe_vision(
                "mock",
                ProviderConfig::default(),
                "mock-model",
                vision_describe_request(Some("What is this?")),
            )
            .await
            .unwrap();
        assert_eq!(reply.caption.len(), 4 * 1024);
        assert_eq!(reply.provider_id, "mock");
        assert_eq!(reply.model, "mock-model");
        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert!(recorded[0].tools.is_empty());
        assert!(recorded[0].system.is_none());
        let msg = &recorded[0].messages[0];
        assert_eq!(msg.role, Role::User);
        assert_eq!(msg.content, "What is this?");
        assert_eq!(msg.images.len(), 1);
        assert_eq!(msg.images[0].mime_type, "image/png");
        assert_eq!(msg.images[0].data_b64, "aGVsbG8=");
    }

    #[tokio::test]
    async fn describe_vision_rejects_llama_cpp_local_before_load() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let err = service
            .describe_vision(
                "llama-cpp-local",
                ProviderConfig::default(),
                "mock-model",
                vision_describe_request(None),
            )
            .await
            .expect_err("local engine must be rejected for vision");
        let msg = format!("{err:#}");
        assert!(msg.contains("vision.describe"), "unexpected: {msg}");
        assert!(msg.contains("cloud provider"), "unexpected: {msg}");
    }

    #[tokio::test]
    #[cfg(feature = "local-llm")]
    async fn llama_cpp_local_resolves_from_settings() {
        let (_dir, db) = test_db();
        let settings = SettingsRepo::new(db);
        settings
            .set(
                LocalLlmSettings::KEY,
                &LocalLlmSettings {
                    model_path: "/models/test-model.gguf".to_string(),
                    context_size: 1024,
                    temperature: 0.4,
                    max_tokens: 64,
                    gpu_layers: -1,
                },
            )
            .unwrap();
        let providers = Arc::new(Mutex::new(HashMap::new()));
        let registry = ProviderRegistry::new();
        let client = resolve_provider(
            &providers,
            &registry,
            "llama-cpp-local",
            ProviderConfig::default(),
            Some(&settings),
        )
        .await
        .expect("llama-cpp-local resolves from settings");
        assert_eq!(client.id(), "llama-cpp-local");
        let resolve = || {
            resolve_provider(
                &providers,
                &registry,
                "llama-cpp-local",
                ProviderConfig::default(),
                Some(&settings),
            )
        };
        let same = resolve().await.unwrap();
        assert!(Arc::ptr_eq(&client, &same));
        let mut updated = settings
            .get::<LocalLlmSettings>(LocalLlmSettings::KEY)
            .unwrap()
            .unwrap();
        updated.context_size *= 2;
        settings.set(LocalLlmSettings::KEY, &updated).unwrap();
        let rebuilt = resolve().await.unwrap();
        assert!(!Arc::ptr_eq(&client, &rebuilt));

        // The stored model, not a registry default, is what the resolved
        // provider advertises, and the same settings keep sharing one provider.
        let models = rebuilt.models().await.expect("local provider models");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "test-model");
        assert!(Arc::ptr_eq(&rebuilt, &resolve().await.unwrap()));
    }

    #[tokio::test]
    #[cfg(feature = "local-llm")]
    async fn llama_cpp_local_without_model_configured_is_an_error() {
        let (_dir, db) = test_db();
        let settings = SettingsRepo::new(db);
        // Deterministic regardless of the developer's shell.
        std::env::remove_var("AIRI_QT_LLAMA_MODEL");
        let providers = Arc::new(Mutex::new(HashMap::new()));
        let registry = ProviderRegistry::new();
        let err = resolve_provider(
            &providers,
            &registry,
            "llama-cpp-local",
            ProviderConfig::default(),
            Some(&settings),
        )
        .await
        .err()
        .expect("must fail without a configured model");
        let message = format!("{err:#}");
        assert!(
            message.contains("AIRI_QT_LLAMA_MODEL") && message.contains("settings/local-llm"),
            "unexpected error: {message}"
        );
    }

    #[tokio::test]
    async fn long_history_is_capped_in_the_prompt_but_persisted_rows_survive() {
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        let service = ChatService::new(db.clone());
        let (client, requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));

        let session = service.new_session_with_title("Custom title").unwrap();
        let repo = MessageRepo::new(db);
        // 20 × ~753 estimated tokens ≈ 15 050, above the 12 000 threshold.
        // The 75% target (9 000 tokens) fits only the newest 12 messages.
        for i in 0..20 {
            repo.insert(&StoredMessage {
                id: format!("seed-{i}"),
                session_id: session.id.clone(),
                role: if i % 2 == 0 { "user" } else { "assistant" }.to_string(),
                content: format!("seed {i}: {}", "x".repeat(3000)),
                created_at: now_ms(),
                metadata: serde_json::json!({}),
            })
            .unwrap();
        }
        assert_eq!(repo.list(&session.id).unwrap().len(), 20);

        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "final question",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        let recorded = requests.lock().unwrap();
        let request = recorded
            .iter()
            .find(|req| req.messages.iter().any(|m| m.content == "final question"))
            .expect("no provider request for the final user turn");
        // Uncapped, the request would carry all 20 seeded rows plus this turn.
        // The exact cut point depends on the estimator heuristic; assert the
        // real invariant: a contiguous newest suffix, with the current turn
        // pinned after it.
        assert!(
            request.messages.len() > 1 && request.messages.len() <= 20,
            "prompt was not capped to a suffix plus the current turn"
        );
        assert_eq!(
            request.messages.last().unwrap().content,
            "final question",
            "the current turn must be pinned last"
        );
        let prefix = &request.messages[..request.messages.len() - 1];
        let first_index: usize = prefix[0]
            .content
            .strip_prefix("seed ")
            .and_then(|rest| rest.split(':').next())
            .and_then(|n| n.parse().ok())
            .expect("capped prefix must start with a seeded message");
        assert!(
            first_index > 0,
            "reverse selection should drop the oldest messages first"
        );
        let expected_prefix: Vec<String> = (first_index..20)
            .map(|i| format!("seed {i}: {}", "x".repeat(3000)))
            .collect();
        assert_eq!(
            prefix
                .iter()
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>(),
            expected_prefix
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            "kept history must be a contiguous newest-first suffix"
        );
        assert!(
            request
                .messages
                .iter()
                .all(|m| !m.content.starts_with("seed 0:")),
            "the oldest seeded message must not reach the provider"
        );
        drop(recorded);

        // The cap touched only the prompt copy: every persisted row remains,
        // including the oldest ones that fell out of the request.
        let persisted = MessageRepo::new(verify_db).list(&session.id).unwrap();
        assert_eq!(
            persisted.len(),
            22,
            "20 seeded + user turn + assistant reply"
        );
        assert_eq!(persisted[0].id, "seed-0");
        assert_eq!(
            persisted[0].content,
            format!("seed 0: {}", "x".repeat(3000))
        );
        assert_eq!(persisted[19].id, "seed-19");
        assert_eq!(persisted[20].content, "final question");
        assert_eq!(persisted[21].content, "reply");
    }

    #[tokio::test]
    async fn oversized_current_turn_is_pinned_even_when_it_exceeds_the_budget() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        let (client, requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));

        let session = service.new_session_with_title("Custom title").unwrap();
        // One ordinary seeded row: if the current turn were winnowed out,
        // this would be the provider's last message (the regression).
        let repo = MessageRepo::new(db);
        repo.insert(&StoredMessage {
            id: "seed-old".to_string(),
            session_id: session.id.clone(),
            role: "user".to_string(),
            content: "seed question".to_string(),
            created_at: now_ms(),
            metadata: serde_json::json!({}),
        })
        .unwrap();

        // 50 000 ASCII chars -> ~12 500 tokens, above the 12 000 threshold
        // and far above the 9 000 winnow target.
        let current_turn = format!("final question: {}", "z".repeat(50_000));
        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &current_turn,
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        let recorded = requests.lock().unwrap();
        let request = recorded
            .iter()
            .find(|req| req.messages.iter().any(|m| m.content == "seed question"))
            .expect("no provider request for the seeded session");
        assert_eq!(
            request.messages.last().unwrap().content,
            current_turn,
            "the current user turn must never be winnowed out"
        );
        assert_eq!(request.messages.first().unwrap().content, "seed question");
    }

    #[tokio::test]
    async fn unknown_roles_do_not_consume_the_prompt_budget() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        let (client, requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));

        let session = service.new_session_with_title("Custom title").unwrap();
        let repo = MessageRepo::new(db);
        repo.insert(&StoredMessage {
            id: "old-real".to_string(),
            session_id: session.id.clone(),
            role: "user".to_string(),
            content: "keep me: older question".to_string(),
            created_at: now_ms(),
            metadata: serde_json::json!({}),
        })
        .unwrap();
        // 30 imported rows at ~750 tokens each (~22 500 total) with an
        // unsupported role. Before filtering they fill the 9 000-token
        // target and evict the real message, then get dropped by the mapper.
        for i in 0..30 {
            repo.insert(&StoredMessage {
                id: format!("unknown-{i}"),
                session_id: session.id.clone(),
                role: "imported-role".to_string(),
                content: format!("junk {i}: {}", "y".repeat(3000)),
                created_at: now_ms(),
                metadata: serde_json::json!({}),
            })
            .unwrap();
        }

        service
            .send_message_with_attachments(
                Some(&session.id),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "final question",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        let recorded = requests.lock().unwrap();
        let request = recorded
            .iter()
            .find(|req| req.messages.iter().any(|m| m.content == "final question"))
            .expect("no provider request for the final user turn");
        assert!(
            request
                .messages
                .iter()
                .any(|m| m.content == "keep me: older question"),
            "older real history must survive the cap"
        );
        assert!(
            request
                .messages
                .iter()
                .all(|m| !m.content.starts_with("junk ")),
            "unknown-role rows must not reach the provider"
        );
        assert_eq!(request.messages.last().unwrap().content, "final question");
    }

    #[test]
    fn mixed_mcp_result_retains_every_block() {
        use anima_mcp::McpToolContent::{Other, Text};
        let result = anima_mcp::McpToolResult {
            content: vec![
                Text("photo".into()),
                Other {
                    content_type: "image".into(),
                    raw: serde_json::json!({"type":"image","data":"YWJj","mimeType":"image/png"}),
                },
                Other {
                    content_type: "resource".into(),
                    raw: serde_json::json!({"type":"resource","uri":"file:///photo"}),
                },
            ],
            structured_content: Some(serde_json::json!({"score":42})),
            is_error: false,
        };
        let rendered = tool_result_text(&result);
        assert!(rendered.starts_with("photo\n[image] "));
        assert!(rendered.contains("YWJj"));
        assert!(rendered.contains("file:///photo"));
        assert!(rendered.ends_with(r#"{"score":42}"#));
    }

    #[tokio::test]
    async fn explicit_card_selector_never_inherits_an_identical_dispatch_adapter() {
        let (_dir, db) = test_db();
        let rows = ProviderRepo::new(db.clone());
        rows.upsert_instance(&account(
            "openai-compatible",
            ProviderKind::GoogleGemini,
            "old",
        ))
        .unwrap();
        rows.upsert_instance(&account(
            "openai-compatible",
            ProviderKind::OpenAiCompatible,
            "",
        ))
        .unwrap();
        set_active_airi(
            &db,
            serde_json::from_value(serde_json::json!({
                "generation":{"enabled":true,"provider":"openai-compatible"}
            }))
            .unwrap(),
        );
        let mut server = mockito::Server::new_async().await;
        let blocked = server
            .mock("POST", "/chat/completions")
            .expect(0)
            .create_async()
            .await;
        let mut custom = account("custom", ProviderKind::OpenAiCompatible, "work");
        custom.config = serde_json::json!({"baseUrl":server.url(),"apiKey":"other-account"});
        rows.upsert_instance(&custom).unwrap();
        let service = ChatService::new(db);
        let result = service
            .send_message_with_attachments(
                None,
                "openai-compatible",
                serde_json::from_value(custom.config).unwrap(),
                "custom-model",
                "private query",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[image_attachment()],
                false,
                None,
                false,
            )
            .await;
        assert!(result.is_err());
        blocked.assert_async().await;
    }

    #[tokio::test]
    async fn card_override_cannot_route_through_a_retired_or_mistagged_account() {
        for (id, kind) in [
            ("elevenlabs-native", ProviderKind::OpenAiCompatible),
            ("openai", ProviderKind::Anthropic),
        ] {
            let (_dir, db) = test_db();
            ProviderRepo::new(db.clone())
                .upsert_instance(&account(id, kind, ""))
                .unwrap();
            set_active_airi(
                &db,
                serde_json::from_value(serde_json::json!({
                    "generation": {"enabled": true, "provider": id, "model": "arbitrary"}
                }))
                .unwrap(),
            );
            let service = ChatService::new(db);
            let (client, requests) = MockChatClient::recording(&["wrong account"]);
            let client = Arc::new(client);
            service.register_client("caller", client.clone());
            service.register_client(id, client);
            let result = service
                .send_message_with_attachments(
                    None,
                    "caller",
                    ProviderConfig::default(),
                    "model",
                    "private prompt",
                    "",
                    None,
                    Arc::new(AtomicBool::new(false)),
                    false,
                    None,
                    &[image_attachment()],
                    false,
                    None,
                    false,
                )
                .await;
            assert!(result.is_err());
            assert!(
                requests.lock().unwrap().is_empty(),
                "forwarded image or prompt to {id}"
            );
        }
    }

    #[tokio::test]
    async fn card_preset_routes_and_samples_only_when_enabled() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        let (client, requests) = MockChatClient::scripting(vec![Round::text("reply")]);
        service.register_client("target", Arc::new(client));
        let (caller, original) = MockChatClient::scripting(vec![Round::text("reply")]);
        service.register_client("caller", Arc::new(caller));
        let session = service.new_session_with_title("Preset").unwrap();
        set_active_airi(
            &db,
            serde_json::from_value(serde_json::json!({
                "generation": {"enabled":true,"provider":"target","model":"custom",
                    "known":{"temperature":0.2,"topP":0.7,"maxTokens":512}}
            }))
            .unwrap(),
        );
        let send = || {
            service.send_message_with_attachments(
                Some(&session.id),
                "caller",
                ProviderConfig::default(),
                "base",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
        };
        send().await.unwrap();
        assert_eq!(requests.lock().unwrap().len(), 1);
        assert!(original.lock().unwrap().is_empty());

        let cards = CardRepo::new(db);
        let card = cards.get("card-1").unwrap().unwrap();
        let mut document: serde_json::Value = serde_json::from_str(&card.document).unwrap();
        document["extensions"]["airi"]["generation"]["enabled"] = false.into();
        assert!(cards
            .update("card-1", &document.to_string(), "Test card")
            .unwrap());
        send().await.unwrap();
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].model, "custom");
        assert_eq!(requests[0].temperature, Some(0.2));
        assert_eq!(requests[0].top_p, Some(0.7));
        assert_eq!(requests[0].max_tokens, Some(512));
        let original = original.lock().unwrap();
        assert_eq!(original.len(), 1);
        assert_eq!(original[0].model, "base");
        assert_eq!(original[0].temperature, None);
        assert_eq!(original[0].top_p, None);
        assert_eq!(original[0].max_tokens, None);
    }

    fn tool_specs() -> Vec<ToolSpec> {
        vec![ToolSpec::new(
            "srv::echo",
            "echo the text back",
            r#"{"type":"object","properties":{"text":{"type":"string"}}}"#,
        )]
    }

    async fn tool_turn(
        service: &ChatService,
        session: &str,
        tools: Vec<ToolSpec>,
    ) -> Result<StreamOutcome> {
        service
            .stream_inner_for_test(session.to_string(), tools, Arc::new(AtomicBool::new(false)))
            .await
    }

    #[tokio::test]
    async fn tools_are_not_advertised_by_default() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::scripting(vec![Round::text("plain")]);
        service.register_client("mock", Arc::new(client));

        service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();

        let recorded = requests.lock().unwrap();
        assert!(
            recorded.iter().all(|request| request.tools.is_empty()),
            "a turn that did not opt in must not advertise tools"
        );
        assert_eq!(recorded.len(), 1, "the default path is a single request");
    }

    #[tokio::test]
    async fn tools_enabled_flag_controls_tool_advertisement() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);

        // Opt-in: only the explicitly allowed name is advertised.
        let (client, requests) = MockChatClient::scripting(vec![Round::text("plain")]);
        service.register_client("mock", Arc::new(client));
        service
            .send_message_with_options_for_test(
                None,
                tool_specs(),
                Some(vec!["srv::echo".to_string()]),
            )
            .await
            .unwrap();
        {
            let recorded = requests.lock().unwrap();
            assert_eq!(recorded.len(), 1, "expected one opted-in request");
            let tools = &recorded[0].tools;
            assert_eq!(
                tools.len(),
                1,
                "only the supplied tool should be advertised"
            );
            assert_eq!(tools[0].name, "srv::echo");
            assert_eq!(tools[0].description, "echo the text back");
            assert_eq!(
                tools[0].parameters_schema,
                r#"{"type":"object","properties":{"text":{"type":"string"}}}"#
            );
        }

        // Default-off: the same explicit tools are withheld when the flag is
        // false, so the request stays tool-free.
        let (_dir2, db2) = test_db();
        let service2 = ChatService::new(db2);
        let (client2, requests2) = MockChatClient::scripting(vec![Round::text("plain")]);
        service2.register_client("mock", Arc::new(client2));
        service2
            .send_message_with_options_for_test(None, tool_specs(), None)
            .await
            .unwrap();
        let recorded = requests2.lock().unwrap();
        assert_eq!(recorded.len(), 1, "expected one opted-out request");
        assert!(
            recorded[0].tools.is_empty(),
            "the default-off path must not advertise tools"
        );
    }

    #[tokio::test]
    async fn only_reviewed_tool_names_are_advertised_and_a_missing_one_fails_the_turn() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let mut supplied = tool_specs();
        supplied.push(ToolSpec::new(
            "srv::secret",
            "must stay hidden",
            r#"{"type":"object"}"#,
        ));

        // A reviewed name absent from the discovered list fails the turn
        // instead of silently advertising a narrower tool set.
        let (client, requests) = MockChatClient::scripting(vec![Round::text("plain")]);
        service.register_client("mock", Arc::new(client));
        let error = service
            .send_message_with_options_for_test(
                None,
                supplied.clone(),
                Some(vec!["srv::absent".to_string()]),
            )
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("srv::absent"),
            "unexpected error: {error}"
        );
        assert!(
            requests.lock().unwrap().is_empty(),
            "an unavailable grant never reaches the provider"
        );

        // Only the reviewed name is advertised, even though the server offers
        // more; a model calling the hidden one is answered with an error.
        let (client, requests) = MockChatClient::scripting(vec![
            Round::tool("srv::secret", r#"{"text":"hi"}"#),
            Round::text("done"),
        ]);
        service.register_client("mock", Arc::new(client));
        let outcome = service
            .send_message_with_options_for_test(None, supplied, Some(vec!["srv::echo".to_string()]))
            .await
            .unwrap();
        assert_eq!(outcome.content, "done");
        let recorded = requests.lock().unwrap();
        let advertised = &recorded[0].tools;
        assert_eq!(
            advertised
                .iter()
                .map(|spec| spec.name.as_str())
                .collect::<Vec<_>>(),
            ["srv::echo"],
            "only reviewed names may be advertised"
        );
        let tool = recorded[1]
            .messages
            .iter()
            .find(|message| message.role == Role::Tool)
            .expect("a tool result must answer the rejected call");
        assert!(
            tool.content
                .starts_with("tool error: unknown tool `srv::secret`"),
            "an unlisted call must never execute, got {:?}",
            tool.content
        );
    }

    #[tokio::test]
    async fn tool_result_is_appended_and_request_reissued() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        // No MCP server is configured, so the call resolves to an error string
        // the model can see; the loop shape is what this test pins.
        let (client, requests) = MockChatClient::scripting(vec![
            Round {
                text: "Checking. ".into(),
                ..Round::tool("srv::echo", r#"{"text":"hi"}"#)
            },
            Round::text("done"),
        ]);
        service.register_client("mock", Arc::new(client));

        let session = service.new_session_with_title("Custom title").unwrap();
        let outcome = tool_turn(&service, &session.id, tool_specs())
            .await
            .unwrap();

        assert_eq!(outcome.content, "Checking. done");
        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 2, "the request must be re-issued once");
        let second = &recorded[1];
        // Assistant turn first, then the tool result answering it.
        let assistant = second
            .messages
            .iter()
            .find(|m| m.role == Role::Assistant)
            .expect("assistant tool-call turn missing");
        assert_eq!(assistant.content, "Checking. ");
        let call = &assistant.tool_calls[0];
        assert_eq!(call.id.as_deref(), Some("call-1"));
        assert_eq!(call.name, "srv::echo");
        assert_eq!(call.arguments, r#"{"text":"hi"}"#);
        let tool = second
            .messages
            .iter()
            .find(|m| m.role == Role::Tool)
            .expect("tool result message missing");
        assert_eq!(tool.tool_call_id.as_deref(), Some("call-1"));
        assert!(
            tool.content.starts_with("tool error:"),
            "an unconfigured server must surface as a tool error, got {:?}",
            tool.content
        );
        assert_eq!(
            second.messages.last().unwrap().role,
            Role::Tool,
            "the re-issued request ends with the tool result"
        );
        assert!(
            second.tools.iter().any(|spec| spec.name == "srv::echo"),
            "re-issued requests keep advertising the tools"
        );
        // The tool round trip is visible to the UI pump.
        let _ = db;
    }

    #[tokio::test]
    async fn tool_loop_stops_at_the_round_cap() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        // The model asks for a tool on every completion, forever.
        let rounds: Vec<Round> = (0..MAX_TOOL_ROUNDS + 4)
            .map(|_| Round::tool("srv::echo", r#"{"text":"again"}"#))
            .collect();
        let (client, requests) = MockChatClient::scripting(rounds);
        service.register_client("mock", Arc::new(client));

        let session = service.new_session_with_title("Custom title").unwrap();
        let error = tool_turn(&service, &session.id, tool_specs())
            .await
            .unwrap_err();

        assert_eq!(
            requests.lock().unwrap().len(),
            MAX_TOOL_ROUNDS + 1,
            "the cap bounds both the tool calls and the re-issued requests"
        );
        assert!(error.to_string().contains("empty"));
        assert_eq!(service.status(&session.id), ChatStatus::Error);
        assert!(service.messages.list(&session.id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn run_tool_call_rejects_disabled_mcp_server() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db.clone());
        // Server advertised its spec earlier in the turn, then was disabled.
        // Its bogus command must never be spawned: post-fix the call returns
        // the is-disabled error before any execution is attempted.
        let mut disabled = std::collections::HashMap::new();
        disabled.insert(
            "srv".to_string(),
            crate::settings::McpServerSettings {
                transport: "stdio".to_string(),
                command: "/nonexistent/mcp-server-that-must-not-run".to_string(),
                enabled: false,
                ..Default::default()
            },
        );
        SettingsRepo::new(db)
            .set(McpSettings::KEY, &disabled)
            .unwrap();

        let result = service
            .run_tool_call("srv::echo", r#"{"text":"hi"}"#, &tool_specs())
            .await;

        assert_eq!(result, "tool error: MCP server `srv` is disabled");
    }

    fn set_model_favorites(db: &Database, favorites: serde_json::Value) {
        SettingsRepo::new(db.clone())
            .set(
                MODEL_FAVORITES_KEY,
                &serde_json::json!({ "favorites": favorites, "deletedKeys": [] }),
            )
            .unwrap();
    }

    /// Install an active card whose `generation.known.allowedTools` carries
    /// the given names (the TS hosted-search ACL).
    fn set_web_search_acl(db: &Database, allowed: &[&str]) {
        set_active_airi(
            db,
            AiriExtension {
                generation: Some(crate::cards::AiriGeneration {
                    known: Some(crate::cards::AiriGenerationKnown {
                        allowed_tools: Some(allowed.iter().map(|tool| tool.to_string()).collect()),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
    }

    #[test]
    fn favorite_flag_resolution_matches_ts_semantics() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        set_model_favorites(
            &service.db,
            serde_json::json!([
                { "provider": "openrouter-ai", "model": "openai/gpt-4o", "serverWebSearch": true },
                { "provider": "deepseek", "model": "deepseek-chat", "serverWebSearch": false },
            ]),
        );
        // Exact model + exact provider.
        assert!(service.server_web_search_enabled("openrouter-ai", "openai/gpt-4o"));
        // Fuzzy provider: `-ai` suffix stripped either side.
        assert!(service.server_web_search_enabled("openrouter", "openai/gpt-4o"));
        // Substring provider match.
        assert!(service.server_web_search_enabled("openrouter-custom", "openai/gpt-4o"));
        // Explicit false stays false.
        assert!(!service.server_web_search_enabled("deepseek", "deepseek-chat"));
        // Model miss resolves false; empty model resolves false.
        assert!(!service.server_web_search_enabled("openrouter-ai", "other/model"));
        assert!(!service.server_web_search_enabled("openrouter-ai", ""));
        // TS precedence (`llm.ts:334-335`): a boolean flag on a
        // model-matching record wins regardless of provider spelling.
        assert!(service.server_web_search_enabled("openai", "openai/gpt-4o"));
    }

    #[tokio::test]
    async fn retired_client_cannot_receive_vision_or_authorize_search() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::recording(&["not authorized"]);
        let id = " Google-Generative-AI :work";
        service.register_client(id, Arc::new(client));
        let result = service
            .describe_vision(
                id,
                ProviderConfig::default(),
                "m",
                vision_describe_request(None),
            )
            .await;
        assert!(result.is_err());
        assert!(requests.lock().unwrap().is_empty());
        set_model_favorites(
            &service.db,
            serde_json::json!([
                {"provider":id,"model":"google/gemini", "serverWebSearch":true},
                {"provider":"openrouter-ai", "model":"other", "serverWebSearch":true}
            ]),
        );
        assert!(!service.server_web_search_enabled("openrouter-ai", "google/gemini"));
        assert!(!service.server_web_search_enabled(id, "other"));
    }

    #[test]
    fn hidden_favorite_cannot_enable_search_for_another_account() {
        let (_dir, db) = test_db();
        let rows = ProviderRepo::new(db.clone());
        rows.upsert_instance(&account("custom", ProviderKind::OpenAiCompatible, ""))
            .unwrap();
        rows.upsert_instance(&account("custom", ProviderKind::GoogleGemini, "work"))
            .unwrap();
        set_model_favorites(
            &db,
            serde_json::json!([
                {"provider":"custom", "model":"google/gemini", "serverWebSearch":true},
                {"provider":"custom:work", "model":"google/gemini", "serverWebSearch":true},
                {"provider":"custom:*", "model":"allowed", "serverWebSearch":true}
            ]),
        );
        let service = ChatService::new(db);
        assert!(!service.server_web_search_enabled("openrouter-ai", "google/gemini"));
        assert!(service.server_web_search_enabled("openrouter-ai", "allowed"));
    }

    #[test]
    fn favorite_without_boolean_flag_resolves_false() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        set_model_favorites(
            &service.db,
            serde_json::json!([
                { "provider": "openrouter-ai", "model": "m1" },
                { "provider": "openrouter-ai", "model": "m2", "serverWebSearch": "yes" },
            ]),
        );
        assert!(!service.server_web_search_enabled("openrouter-ai", "m1"));
        assert!(!service.server_web_search_enabled("openrouter-ai", "m2"));
        // No favorites section at all.
        let (_dir2, db2) = test_db();
        let service2 = ChatService::new(db2);
        assert!(!service2.server_web_search_enabled("openrouter-ai", "m1"));
    }

    #[tokio::test]
    async fn hosted_spec_injected_only_for_openrouter_with_acl() {
        // Happy path: flag true + OpenRouter id + ACL allows web_search.
        let (_dir, db) = test_db();
        set_web_search_acl(&db, &["web_search"]);
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::scripting(vec![Round::text("plain")]);
        service.register_client("openrouter-ai", Arc::new(client));
        service
            .send_message_with_attachments(
                None,
                "openrouter-ai",
                ProviderConfig::default(),
                "openai/gpt-4o",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                true,
            )
            .await
            .unwrap();
        assert!(
            requests.lock().unwrap()[0]
                .tools
                .iter()
                .any(|spec| spec.name == OPENROUTER_WEB_SEARCH_TOOL),
            "OpenRouter + flag + ACL must advertise the hosted spec even with tools disabled"
        );

        // Non-OpenRouter provider: resolved-true flag injects nothing.
        let (_dir2, db2) = test_db();
        set_web_search_acl(&db2, &["web_search", "mcp_web_search"]);
        let service2 = ChatService::new(db2);
        let (client2, requests2) = MockChatClient::scripting(vec![Round::text("plain")]);
        service2.register_client("deepseek", Arc::new(client2));
        service2
            .send_message_with_attachments(
                None,
                "deepseek",
                ProviderConfig {
                    base_url: Some("https://api.deepseek.com/v1".to_string()),
                    ..Default::default()
                },
                "deepseek-chat",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                true,
            )
            .await
            .unwrap();
        assert!(
            requests2.lock().unwrap()[0].tools.is_empty(),
            "non-OpenRouter providers get no hosted spec (executor ports are out of scope)"
        );

        // OpenRouter via baseURL only (id does not name it).
        let (_dir3, db3) = test_db();
        set_web_search_acl(&db3, &["mcp_web_search"]);
        let service3 = ChatService::new(db3);
        let (client3, requests3) = MockChatClient::scripting(vec![Round::text("plain")]);
        service3.register_client("openai-compatible", Arc::new(client3));
        service3
            .send_message_with_attachments(
                None,
                "openai-compatible",
                ProviderConfig {
                    base_url: Some("https://openrouter.ai/api/v1".to_string()),
                    ..Default::default()
                },
                "openai/gpt-4o",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                true,
            )
            .await
            .unwrap();
        assert!(
            requests3.lock().unwrap()[0]
                .tools
                .iter()
                .any(|spec| spec.name == OPENROUTER_WEB_SEARCH_TOOL),
            "baseURL naming openrouter must also inject, and mcp_web_search satisfies the ACL"
        );
    }

    #[tokio::test]
    async fn hosted_spec_absent_without_acl_or_flag() {
        // ACL missing the search names: no spec, turn still completes.
        let (_dir, db) = test_db();
        set_web_search_acl(&db, &["text_journal"]);
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::scripting(vec![Round::text("plain")]);
        service.register_client("openrouter-ai", Arc::new(client));
        let outcome = service
            .send_message_with_attachments(
                None,
                "openrouter-ai",
                ProviderConfig::default(),
                "openai/gpt-4o",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                true,
            )
            .await
            .unwrap();
        assert_eq!(outcome.content, "plain", "ACL miss must not fail the turn");
        assert!(
            requests.lock().unwrap()[0].tools.is_empty(),
            "card ACL without web_search/mcp_web_search blocks the hosted spec"
        );

        // Flag false: no spec even with ACL + OpenRouter.
        let (_dir2, db2) = test_db();
        set_web_search_acl(&db2, &["web_search"]);
        let service2 = ChatService::new(db2);
        let (client2, requests2) = MockChatClient::scripting(vec![Round::text("plain")]);
        service2.register_client("openrouter-ai", Arc::new(client2));
        service2
            .send_message_with_attachments(
                None,
                "openrouter-ai",
                ProviderConfig::default(),
                "openai/gpt-4o",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        assert!(
            requests2.lock().unwrap()[0].tools.is_empty(),
            "flag false must not inject the hosted spec"
        );
    }

    #[tokio::test]
    async fn hosted_call_is_not_routed_to_tool_executor() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        // Provider returns a hosted call, then the final answer. The hosted
        // call must be skipped client-side: no tool-error message is built
        // for it and no Role::Tool row answers it.
        let (client, requests) = MockChatClient::scripting(vec![
            Round::tool(OPENROUTER_WEB_SEARCH_TOOL, r#"{"query":"latest news"}"#),
            Round::text("grounded answer"),
        ]);
        service.register_client("mock", Arc::new(client));
        let specs = vec![openrouter_web_search_spec()];
        let session = service.new_session_with_title("Hosted").unwrap();
        let outcome = tool_turn(&service, &session.id, specs).await.unwrap();
        assert_eq!(outcome.content, "grounded answer");
        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 2, "the request must be re-issued once");
        assert!(
            recorded[1]
                .messages
                .iter()
                .all(|message| message.role != Role::Tool),
            "hosted call must not produce a client tool-result message"
        );
        assert!(
            recorded[1]
                .tools
                .iter()
                .any(|spec| spec.name == OPENROUTER_WEB_SEARCH_TOOL),
            "re-issued requests keep advertising the hosted spec"
        );
    }
    fn image_attachment() -> anima_types::AttachmentDescriptor {
        anima_types::AttachmentDescriptor {
            mime_type: "Image/PNG".into(),
            data: Arc::from(&[0x00, 0x80, 0xff][..]),
            file_name: Some("shot.png".into()),
            url: None,
        }
    }

    #[tokio::test]
    async fn image_attachment_turn_injects_vlm_grounding_block() {
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        let service = ChatService::new(db);
        // First provider call is the `describe_vision` hop (image part,
        // no system); the second is the primary turn.
        let (client, requests) = MockChatClient::scripting(vec![
            Round::text("A small calico kitten asleep on a rug."),
            Round::text("What a cute kitten!"),
        ]);
        service.register_client("mock", Arc::new(client));
        let outcome = service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "look at my pet",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[image_attachment()],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(outcome.content, "What a cute kitten!");

        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 2, "describe hop, then the primary turn");
        assert!(
            recorded[0].system.is_none(),
            "describe call carries no system"
        );
        assert_eq!(recorded[0].messages[0].images.len(), 1);
        assert_eq!(recorded[0].messages[0].images[0].mime_type, "image/png");
        assert_eq!(recorded[0].messages[0].images[0].data_b64, "AID/");
        let primary = recorded
            .iter()
            .find(|req| req.messages.iter().any(|m| m.content == "look at my pet"))
            .expect("primary turn must reach the provider");
        let system = primary
            .system
            .as_deref()
            .expect("primary turn has a system prompt");
        assert!(
            system.contains("[IMAGE ANALYSIS]"),
            "missing VLM block: {system:?}"
        );
        assert!(
            system.contains("A small calico kitten asleep on a rug."),
            "caption must land in the block: {system:?}"
        );
        assert!(
            primary.messages.iter().all(|m| m.images.is_empty()),
            "images are stripped from the primary turn (text-only)"
        );
        drop(recorded);

        // Turn-scoped: the persisted user row keeps its raw text.
        let messages = anima_store::MessageRepo::new(verify_db)
            .list(&outcome.session_id)
            .unwrap();
        let user = messages.iter().find(|m| m.role == "user").unwrap();
        assert_eq!(user.content, "look at my pet");
    }

    #[tokio::test]
    async fn image_attachment_vlm_failure_still_completes_turn() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::scripting(vec![
            Round::fail(),
            Round::text("Sorry, I had trouble processing that image."),
        ]);
        service.register_client("mock", Arc::new(client));
        let outcome = service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "check this out",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[image_attachment()],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(
            outcome.content,
            "Sorry, I had trouble processing that image."
        );

        let recorded = requests.lock().unwrap();
        assert_eq!(
            recorded.len(),
            2,
            "failed describe hop, then the primary turn"
        );
        let primary = recorded
            .iter()
            .find(|req| req.messages.iter().any(|m| m.content == "check this out"))
            .expect("primary turn must reach the provider");
        let system = primary
            .system
            .as_deref()
            .expect("primary turn has a system prompt");
        assert!(
            system.contains("[IMAGE ANALYSIS]"),
            "missing VLM block: {system:?}"
        );
        assert!(
            system.contains("[Visual analysis unavailable due to provider error]"),
            "failure must degrade to the unavailable placeholder: {system:?}"
        );
    }

    // ==================== intrusion staging / leasing ====================

    /// Active-card fixture with all three intrusion kinds enabled and a
    /// pending dream on the card.
    fn intrusion_airi(
        inject_dream: bool,
        inject_journal: bool,
        inject_artistry: bool,
    ) -> AiriExtension {
        AiriExtension {
            dream_state: Some(crate::cards::AiriDreamState {
                inject_dream_context: Some(inject_dream),
                pending_dream_chips: Some(vec!["paper moon".to_string()]),
                pending_dream_timestamp: Some((now_ms() - 300_000) as f64),
                ..Default::default()
            }),
            text_journal: Some(crate::cards::AiriTextJournal {
                inject_journal_context: Some(inject_journal),
                ..Default::default()
            }),
            artistry: Some(crate::cards::AiriArtistry {
                inject_artistry_context: Some(inject_artistry),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn stored_document(db: &Database) -> serde_json::Value {
        let card = CardRepo::new(db.clone()).get("card-1").unwrap().unwrap();
        serde_json::from_str(&card.document).unwrap()
    }

    fn dream_state_of(document: &serde_json::Value) -> &serde_json::Value {
        &document["extensions"]["airi"]["dreamState"]
    }

    /// One plain send through the mock provider (no tools).
    async fn intrusion_send(service: &ChatService) -> Result<StreamOutcome> {
        service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
    }

    #[tokio::test]
    async fn intrusions_injected_in_order_committed_and_dream_cleared() {
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        set_active_airi(&db, intrusion_airi(true, true, true));
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));
        let now = now_ms();
        service.stage_journal_intrusion("quiet thoughts", now - 600_000);
        service.stage_artistry_intrusion("neon alley", now - 120_000);

        let outcome = intrusion_send(&service).await.unwrap();
        assert_eq!(outcome.content, "reply");

        let system = {
            let recorded = requests.lock().unwrap();
            recorded[0].system.clone().expect("system prompt")
        };
        let dream_at = system
            .find("[INSPECTIVE DREAM STATE]")
            .expect("dream block");
        let journal_at = system
            .find("[INSPECTIVE JOURNAL REFLECTION]")
            .expect("journal block");
        let artistry_at = system
            .find("[INSPECTIVE ARTWORK AWARENESS]")
            .expect("artistry block");
        assert!(
            dream_at < journal_at && journal_at < artistry_at,
            "order: {system:?}"
        );
        assert!(system.contains("paper moon"), "dream chips: {system:?}");
        assert!(
            system.contains("quiet thoughts"),
            "journal text: {system:?}"
        );
        assert!(system.contains("neon alley"), "artistry prompt: {system:?}");

        // Commit consumed the staged moments.
        assert!(service.pending_journal_intrusion().is_none());
        assert!(service.pending_artistry_intrusion().is_none());

        // Commit cleared the pending dream on the stored card while
        // preserving an unrelated sibling field.
        let doc = stored_document(&verify_db);
        let dream = dream_state_of(&doc);
        assert!(
            dream.get("pendingDreamChips").is_none(),
            "chips cleared: {doc}"
        );
        assert!(
            dream.get("pendingDreamTimestamp").is_none(),
            "ts cleared: {doc}"
        );
        assert_eq!(dream["injectDreamContext"], serde_json::json!(true));

        // Second turn injects nothing (moments consumed, dream cleared).
        let outcome2 = intrusion_send(&service).await.unwrap();
        assert_eq!(outcome2.content, "reply");
        let recorded = requests.lock().unwrap();
        let system2 = recorded[1].system.clone().expect("system prompt");
        assert!(!system2.contains("paper moon"));
        assert!(!system2.contains("quiet thoughts"));
        assert!(!system2.contains("neon alley"));
    }

    #[tokio::test]
    async fn intrusions_disabled_leave_pending_and_card_untouched() {
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        set_active_airi(&db, intrusion_airi(false, false, false));
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::recording(&["reply"]);
        service.register_client("mock", Arc::new(client));
        let now = now_ms();
        service.stage_journal_intrusion("still pending", now - 60_000);
        service.stage_artistry_intrusion("still pending art", now - 60_000);

        intrusion_send(&service).await.unwrap();

        let recorded = requests.lock().unwrap();
        let system = recorded[0].system.clone().expect("system prompt");
        assert!(!system.contains("[INSPECTIVE DREAM STATE]"));
        assert!(!system.contains("[INSPECTIVE JOURNAL REFLECTION]"));
        assert!(!system.contains("[INSPECTIVE ARTWORK AWARENESS]"));
        assert!(!system.contains("still pending"));

        // Disabled kinds were never leased: staging survives the commit,
        // and the card's pending dream is untouched.
        assert_eq!(
            service.pending_journal_intrusion().unwrap().entry_text,
            "still pending"
        );
        assert_eq!(
            service.pending_artistry_intrusion().unwrap().prompt,
            "still pending art"
        );
        let doc = stored_document(&verify_db);
        assert_eq!(
            dream_state_of(&doc)["pendingDreamChips"],
            serde_json::json!(["paper moon"])
        );
    }

    #[tokio::test]
    async fn intrusion_rollbacks_restore_pending_for_next_turn() {
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        set_active_airi(&db, intrusion_airi(true, true, true));
        let service = ChatService::new(db);
        let now = now_ms();
        service.stage_journal_intrusion("retry me", now - 60_000);
        service.stage_artistry_intrusion("retry art", now - 60_000);

        // Provider error: the error escapes run_stream_inner before any
        // persist, so the outer wrapper rolls the lease back.
        service.register_client("mock", Arc::new(MockChatClient::failing()));
        assert!(intrusion_send(&service).await.is_err());
        assert_eq!(
            service.pending_journal_intrusion().unwrap().entry_text,
            "retry me"
        );
        assert_eq!(
            service.pending_artistry_intrusion().unwrap().prompt,
            "retry art"
        );
        // Dream untouched on rollback.
        let doc = stored_document(&verify_db);
        assert_eq!(
            dream_state_of(&doc)["pendingDreamChips"],
            serde_json::json!(["paper moon"])
        );

        // A finish without an answer is a retryable failure, not a completion.
        for provider in [
            MockChatClient::scripting(vec![]).0,
            MockChatClient::scripted(&[]),
            MockChatClient::scripted(&[" \n "]),
        ] {
            service.register_client("mock", Arc::new(provider));
            let mut rx = service.subscribe();
            let error = intrusion_send(&service).await.unwrap_err();
            assert!(error.to_string().contains("empty"));
            let events = drain_events(&mut rx);
            let session = drain_session(&events);
            assert_eq!(service.status(&session), ChatStatus::Error);
            assert!(!events
                .iter()
                .any(|event| matches!(event, ChatEvent::MessageDone { .. })));
            let rows = service.messages.list(&session).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].role, "user");
        }
        assert_eq!(
            service.pending_journal_intrusion().unwrap().entry_text,
            "retry me"
        );
        assert_eq!(
            service.pending_artistry_intrusion().unwrap().prompt,
            "retry art"
        );

        // Next successful turn injects the restored moments and commits.
        let (client, requests) = MockChatClient::recording(&["finally"]);
        service.register_client("mock", Arc::new(client));
        intrusion_send(&service).await.unwrap();
        let recorded = requests.lock().unwrap();
        let system = recorded[0].system.clone().expect("system prompt");
        assert!(system.contains("retry me"), "restored journal: {system:?}");
        assert!(
            system.contains("retry art"),
            "restored artistry: {system:?}"
        );
        assert!(service.pending_journal_intrusion().is_none());
        assert!(service.pending_artistry_intrusion().is_none());
    }

    fn rollback_newer_staging_wins_sync(service: &ChatService) {
        // Lease, refill the slot, roll back: the newer moment must win.
        let airi = service.active_airi_extension().unwrap();
        service.stage_journal_intrusion("old", 1000);
        assert!(service
            .lease_turn_intrusions("turn-x", &airi, None)
            .is_some());
        service.stage_journal_intrusion("newer", 2000);
        service.rollback_turn_intrusions("turn-x");
        assert_eq!(
            service.pending_journal_intrusion().unwrap().entry_text,
            "newer"
        );
    }

    #[tokio::test]
    async fn intrusion_rollback_newer_staging_wins() {
        let (_dir, db) = test_db();
        set_active_airi(&db, intrusion_airi(false, true, false));
        let service = ChatService::new(db);
        rollback_newer_staging_wins_sync(&service);
    }

    #[tokio::test]
    async fn intrusion_injected_exactly_once_across_tool_rounds() {
        let (_dir, db) = test_db();
        set_active_airi(&db, intrusion_airi(true, true, true));
        let service = ChatService::new(db);
        let (client, requests) =
            MockChatClient::scripting(vec![Round::tool("echo", "{}"), Round::text("done")]);
        service.register_client("mock", Arc::new(client));
        let now = now_ms();
        service.stage_journal_intrusion("once only", now - 60_000);

        let outcome = service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(outcome.content, "done");

        // Both provider rounds carry the same already-built system
        // prompt: the journal block appears exactly once per request
        // and the moment was leased (consumed) exactly once.
        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        for request in recorded.iter() {
            let system = request.system.clone().expect("system prompt");
            // Historical parity (chat.ts at 2382e6787): the wrapper and
            // the default journal template both emit the header, so
            // the composed block carries it twice — once per request,
            // never duplicated across tool rounds.
            assert_eq!(
                system.matches("[INSPECTIVE JOURNAL REFLECTION]").count(),
                2,
                "historical wrapper + template header once per request: {system:?}"
            );
            assert_eq!(system.matches("once only").count(), 1);
        }
        assert!(service.pending_journal_intrusion().is_none());
    }

    #[tokio::test]
    async fn intrusion_stopped_with_partial_content_commits() {
        let (_dir, db) = test_db();
        let verify_db = db.clone();
        set_active_airi(&db, intrusion_airi(true, true, false));
        let service = ChatService::new(db);
        let cancel = Arc::new(AtomicBool::new(false));
        let polls = Arc::new(AtomicUsize::new(0));
        service.register_client(
            "mock",
            Arc::new(StopOnFirstChunk {
                cancel: cancel.clone(),
                polls: polls.clone(),
            }),
        );
        let now = now_ms();
        service.stage_journal_intrusion("partial journal", now - 60_000);
        let outcome = service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi",
                "",
                None,
                cancel,
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        assert!(outcome.stopped);
        assert_eq!(outcome.content, "kept ");
        assert!(outcome.assistant_message_id.is_some());

        // Stopped-with-content commits: staged journal consumed, dream cleared.
        assert!(service.pending_journal_intrusion().is_none());
        let doc = stored_document(&verify_db);
        assert!(dream_state_of(&doc).get("pendingDreamChips").is_none());
        assert_eq!(polls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn intrusion_stopped_empty_rolls_back() {
        let (_dir, db) = test_db();
        set_active_airi(&db, intrusion_airi(false, true, false));
        let service = ChatService::new(db);
        service.register_client("mock", Arc::new(MockChatClient::pending()));
        let now = now_ms();
        service.stage_journal_intrusion("keep me", now - 60_000);

        let cancel = Arc::new(AtomicBool::new(false));
        let svc = service.clone();
        let handle = tokio::spawn(async move {
            svc.send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "hi",
                "",
                None,
                cancel,
                false,
                None,
                &[],
                false,
                None,
                false,
            )
            .await
        });
        // Wait for the stop flag registration, then stop the turn.
        let mut session_id = None;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let guard = service.cancels.lock().unwrap();
            if let Some(id) = guard.keys().next() {
                session_id = Some(id.clone());
                break;
            }
        }
        let session_id = session_id.expect("stream never registered a stop flag");
        assert!(service.stop(session_id).await.unwrap());
        let outcome = handle.await.unwrap().unwrap();
        assert!(outcome.stopped);
        assert!(outcome.assistant_message_id.is_none());
        assert_eq!(
            service.pending_journal_intrusion().unwrap().entry_text,
            "keep me"
        );
    }

    #[test]
    fn intrusion_guard_rolls_back_on_early_drop_and_is_noop_after_commit() {
        let (_dir, db) = test_db();
        set_active_airi(&db, intrusion_airi(false, true, false));
        let service = ChatService::new(db);
        let airi = service.active_airi_extension().unwrap();
        service.stage_journal_intrusion("guarded", 1000);

        // Lease, then drop the guard unresolved (the prompt-build error
        // path): the moment returns to staging.
        let guard = IntrusionRollbackGuard::arm(&service, "turn-guard");
        assert!(service
            .lease_turn_intrusions("turn-guard", &airi, None)
            .is_some());
        assert!(service.pending_journal_intrusion().is_none());
        drop(guard);
        assert_eq!(
            service.pending_journal_intrusion().unwrap().entry_text,
            "guarded"
        );

        // Lease again, commit through the run-side resolver, then drop
        // the guard: commit already removed the lease, so the guard
        // must not resurrect the moment.
        let mut guard = IntrusionRollbackGuard::arm(&service, "turn-guard-2");
        assert!(service
            .lease_turn_intrusions("turn-guard-2", &airi, None)
            .is_some());
        service.commit_turn_intrusions("turn-guard-2");
        guard.resolve();
        drop(guard);
        assert!(service.pending_journal_intrusion().is_none());
    }

    #[tokio::test]
    async fn pending_dream_commit_consumes_only_the_leased_pair_on_the_latest_document() {
        let (_dir, db) = test_db();
        let mut airi = intrusion_airi(true, false, false);
        let timestamp = now_ms() - 300_000;
        airi.dream_state.as_mut().unwrap().pending_dream_timestamp = Some(timestamp as f64);
        set_active_airi(&db, airi);
        let service = ChatService::new(db.clone());
        let repo = CardRepo::new(db);
        let original = repo.get("card-1").unwrap().unwrap().document;
        for (chips, time, consumed) in [
            ("replacement", timestamp, false),
            ("paper moon", timestamp + 1, false),
            ("paper moon", timestamp, true),
        ] {
            repo.update("card-1", &original, "Before").unwrap();
            let prompt = service
                .build_system_prompt_with_persona_for_turn(
                    "session",
                    None,
                    false,
                    "",
                    None,
                    None,
                    vec![],
                    "turn",
                )
                .await
                .unwrap()
                .unwrap();
            assert!(prompt.contains("paper moon"));
            let latest = serde_json::json!({
                "name": "Card",
                "data": {"extensions": {"airi": {"dreamState": {"pendingDreamChips": ["vendor"]}}}},
                "opaque": "vendor-token",
                "extensions": {"airi": {"dreamState": {
                    "strictAfkGating": true, "pendingDreamChips": [chips], "pendingDreamTimestamp": time
                }}}
            })
            .to_string()
            .replace("\"vendor-token\"", "184467440737095516199");
            repo.update("card-1", &latest, "After").unwrap();
            service.commit_turn_intrusions("turn");
            let saved = repo.get("card-1").unwrap().unwrap();
            assert_eq!(saved.name, "After");
            assert!(saved.document.contains("184467440737095516199"));
            if !consumed {
                assert_eq!(saved.document, latest);
            } else {
                let doc: serde_json::Value = serde_json::from_str(&saved.document).unwrap();
                assert_eq!(
                    dream_state_of(&doc),
                    &serde_json::json!({"strictAfkGating":true})
                );
                assert_eq!(
                    dream_state_of(&doc["data"])["pendingDreamChips"][0],
                    "vendor"
                );
            }
        }
    }

    #[tokio::test]
    async fn pending_dream_commit_after_card_switch_consumes_only_the_original_wrapped_pair() {
        let (_dir, db) = test_db();
        set_active_airi(&db, intrusion_airi(true, false, false));
        let mut data = stored_document(&db);
        data["name"] = serde_json::json!("First");
        let document = serde_json::json!({
            "spec": "chara_card_v3", "data": data, "vendor": "opaque-integer",
            "extensions": {"airi": {"dreamState": {"pendingDreamChips": ["shadow"]}}}
        })
        .to_string()
        .replace("\"opaque-integer\"", "184467440737095516199")
        .replace("\"dreamState\"", r#""dream\u0053tate""#);
        let cards = CardRepo::new(db.clone());
        cards.update("card-1", &document, "Listing").unwrap();
        let other = cards.insert("card-2", &document, "Other").unwrap();
        let service = ChatService::new(db.clone());
        let prompt = service
            .build_system_prompt_with_persona_for_turn(
                "session",
                None,
                false,
                "",
                None,
                None,
                vec![],
                "turn",
            )
            .await
            .unwrap()
            .unwrap();
        assert!(prompt.contains("paper moon"));
        SettingsRepo::new(db.clone())
            .set(
                CardsSettings::KEY,
                &CardsSettings {
                    active_card_id: "card-2".to_string(),
                },
            )
            .unwrap();
        service.commit_turn_intrusions("turn");
        assert_eq!(cards.get("card-2").unwrap(), Some(other));
        let original = cards.get("card-1").unwrap().unwrap();
        assert_eq!(original.name, "Listing");
        assert!(original.document.contains("184467440737095516199"));
        let saved: serde_json::Value = serde_json::from_str(&original.document).unwrap();
        assert_eq!(dream_state_of(&saved)["pendingDreamChips"][0], "shadow");
        let dream = dream_state_of(&saved["data"]);
        assert!(dream.get("pendingDreamChips").is_none());
        assert!(dream.get("pendingDreamTimestamp").is_none());
        assert_eq!(dream["injectDreamContext"], true);
    }

    #[test]
    fn clear_pending_dream_preserves_envelope_and_siblings() {
        // Editor envelope shape.
        let mut doc: serde_json::Value = serde_json::json!({
            "name": "Card",
            "extensions": {"airi": {"dreamState": {
                "pendingDreamChips": ["a"], "pendingDreamTimestamp": 12.0,
                "pendingDreamMood": "calm", "injectDreamContext": true
            }, "other": 1}, "otherExt": true}
        });
        clear_stored_dream_fixture(&mut doc, false);
        let dream = &doc["extensions"]["airi"]["dreamState"];
        assert!(dream.get("pendingDreamChips").is_none());
        assert!(dream.get("pendingDreamTimestamp").is_none());
        assert_eq!(dream["pendingDreamMood"], serde_json::json!("calm"));
        assert_eq!(doc["extensions"]["airi"]["other"], serde_json::json!(1));
        assert_eq!(doc["name"], serde_json::json!("Card"));

        // CC v3 spec-wrapped shape: wrapper untouched, data edited.
        let mut doc: serde_json::Value = serde_json::json!({
            "spec": "chara_card_v3", "spec_version": "3.0",
            "data": {"name": "Card", "extensions": {"airi": {"dreamState": {
                "pendingDreamChips": ["a"], "pendingDreamTimestamp": 12.0,
                "pendingDreamMood": "calm"
            }}}}
        });
        clear_stored_dream_fixture(&mut doc, true);
        assert_eq!(doc["spec"], serde_json::json!("chara_card_v3"));
        let dream = &doc["data"]["extensions"]["airi"]["dreamState"];
        assert!(dream.get("pendingDreamChips").is_none());
        assert!(dream.get("pendingDreamTimestamp").is_none());
        assert_eq!(dream["pendingDreamMood"], serde_json::json!("calm"));

        // Missing paths are a no-op.
        let mut doc: serde_json::Value = serde_json::json!({"name": "x"});
        clear_stored_dream_fixture(&mut doc, false);
        assert_eq!(doc, serde_json::json!({"name": "x"}));

        // A `data` object without `extensions` must not shadow a
        // top-level `extensions` key: the flat fallback still applies.
        let mut doc: serde_json::Value = serde_json::json!({
            "data": {"name": "Card"},
            "extensions": {"airi": {"dreamState": {
                "pendingDreamChips": ["a"], "pendingDreamTimestamp": 12.0
            }}}
        });
        clear_stored_dream_fixture(&mut doc, false);
        let dream = &doc["extensions"]["airi"]["dreamState"];
        assert!(dream.get("pendingDreamChips").is_none());
        assert!(dream.get("pendingDreamTimestamp").is_none());

        // Wrapped card with extensions only under `data` (no top-level
        // `extensions` key): the parser's `Wrapped` branch is the one
        // that accepts it, and the clear must edit `data.*` only.
        let mut doc: serde_json::Value = serde_json::json!({
            "spec": "chara_card_v2",
            "data": {"name": "Card", "extensions": {"airi": {"dreamState": {
                "pendingDreamChips": ["a"], "pendingDreamTimestamp": 12.0,
                "pendingDreamMood": "calm"
            }}}}
        });
        clear_stored_dream_fixture(&mut doc, true);
        assert!(
            doc.get("extensions").is_none(),
            "no top-level extensions invented: {doc}"
        );
        assert_eq!(doc["spec"], serde_json::json!("chara_card_v2"));
        let dream = &doc["data"]["extensions"]["airi"]["dreamState"];
        assert!(dream.get("pendingDreamChips").is_none());
        assert!(dream.get("pendingDreamTimestamp").is_none());
        assert_eq!(dream["pendingDreamMood"], serde_json::json!("calm"));

        // Unknown top-level fields on a wrapped card survive untouched.
        let mut doc: serde_json::Value = serde_json::json!({
            "spec": "chara_card_v2", "spec_version": "2.0", "extraTop": [1, 2],
            "data": {"name": "Card", "unknownDataField": {"x": 1},
                "extensions": {"airi": {"dreamState": {
                    "pendingDreamChips": ["a"], "pendingDreamTimestamp": 12.0,
                    "unknownDreamField": true
                }}}}
        });
        clear_stored_dream_fixture(&mut doc, true);
        assert_eq!(doc["extraTop"], serde_json::json!([1, 2]));
        assert_eq!(doc["data"]["unknownDataField"], serde_json::json!({"x": 1}));
        let dream = &doc["data"]["extensions"]["airi"]["dreamState"];
        assert!(dream.get("pendingDreamChips").is_none());
        assert_eq!(dream["unknownDreamField"], serde_json::json!(true));
    }

    #[tokio::test]
    async fn non_image_attachment_skips_vlm_hop() {
        let (_dir, db) = test_db();
        let service = ChatService::new(db);
        let (client, requests) = MockChatClient::recording(&["ok"]);
        service.register_client("mock", Arc::new(client));
        let attachment = anima_types::AttachmentDescriptor {
            mime_type: "application/pdf".into(),
            data: Arc::from(&b"hello"[..]),
            file_name: Some("doc.pdf".into()),
            url: None,
        };
        let outcome = service
            .send_message_with_attachments(
                None,
                "mock",
                ProviderConfig::default(),
                "mock-model",
                "read this",
                "",
                None,
                Arc::new(AtomicBool::new(false)),
                false,
                None,
                &[attachment],
                false,
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(outcome.content, "ok");
        let recorded = requests.lock().unwrap();
        assert_eq!(
            recorded.len(),
            1,
            "no describe hop for non-image attachments"
        );
        let system = recorded[0].system.as_deref().unwrap_or("");
        assert!(
            !system.contains("[IMAGE ANALYSIS]"),
            "no VLM block: {system:?}"
        );
    }
}

#[cfg(test)]
mod tdd_w065_tests {
    use super::*;

    #[test]
    fn split_tool_name_qualified_bare_and_malformed() {
        assert_eq!(split_tool_name("srv::tool"), (Some("srv"), "tool"));
        assert_eq!(split_tool_name("tool"), (None, "tool"));
        assert_eq!(split_tool_name("::tool"), (None, "::tool"));
        assert_eq!(split_tool_name("srv::"), (None, "srv::"));
        assert_eq!(split_tool_name(""), (None, ""));
        // Only first separator splits.
        assert_eq!(split_tool_name("a::b::c"), (Some("a"), "b::c"));
    }

    #[test]
    fn parse_tool_arguments_empty_and_valid_object() {
        assert_eq!(parse_tool_arguments("").unwrap(), serde_json::json!({}));
        assert_eq!(
            parse_tool_arguments("  \n ").unwrap(),
            serde_json::json!({})
        );
        assert_eq!(
            parse_tool_arguments(r#" {"city":"Kyoto","n":2} "#).unwrap(),
            serde_json::json!({"city":"Kyoto","n":2})
        );
    }

    #[test]
    fn parse_tool_arguments_rejects_non_objects_and_invalid_json() {
        for (input, kind) in [
            ("[1,2]", "an array"),
            (r#""hi""#, "a string"),
            ("42", "a number"),
            ("true", "a boolean"),
            ("null", "null"),
        ] {
            let err = parse_tool_arguments(input).unwrap_err();
            assert!(err.contains("must be a JSON object"), "{input}: {err}");
            assert!(err.contains(kind), "{input}: {err}");
        }
        let err = parse_tool_arguments("{not json").unwrap_err();
        assert!(err.contains("not valid JSON"), "{err}");
        let err = parse_tool_arguments(r#"{"a":}"#).unwrap_err();
        assert!(err.contains("not valid JSON"), "{err}");
    }

    #[test]
    fn tool_result_text_joins_blocks_structured_and_error() {
        use anima_mcp::{McpToolContent, McpToolResult};
        let r = McpToolResult {
            content: vec![
                McpToolContent::Text("line1".into()),
                McpToolContent::Text("line2".into()),
            ],
            structured_content: None,
            is_error: false,
        };
        assert_eq!(tool_result_text(&r), "line1\nline2");

        let r2 = McpToolResult {
            content: vec![McpToolContent::Other {
                content_type: "image".into(),
                raw: serde_json::json!({"data":"abc"}),
            }],
            structured_content: Some(serde_json::json!({"ok":true})),
            is_error: true,
        };
        let out = tool_result_text(&r2);
        assert!(out.starts_with("tool error: [image] "), "{out}");
        assert!(out.contains(r#"{"data":"abc"}"#), "{out}");
        assert!(out.ends_with(r#"{"ok":true}"#), "{out}");

        // Structured with no content: no leading newline.
        let r3 = McpToolResult {
            content: vec![],
            structured_content: Some(serde_json::json!([1, 2])),
            is_error: false,
        };
        assert_eq!(tool_result_text(&r3), "[1,2]");
        let r4 = McpToolResult {
            content: vec![],
            structured_content: None,
            is_error: false,
        };
        assert_eq!(tool_result_text(&r4), "");
    }

    #[test]
    fn tool_spec_for_qualifies_name_and_defaults_description() {
        let mut schema = serde_json::Map::new();
        schema.insert("type".into(), serde_json::Value::String("object".into()));
        let tool = anima_mcp::McpToolDescriptor {
            name: "lookup".into(),
            description: None,
            input_schema: schema,
        };
        let spec = tool_spec_for("srv", &tool);
        assert_eq!(
            spec.name,
            format!("srv{}lookup", anima_mcp::TOOL_NAME_SEPARATOR)
        );
        assert_eq!(spec.description, "");
        assert_eq!(spec.parameters_schema, r#"{"type":"object"}"#);

        let tool2 = anima_mcp::McpToolDescriptor {
            description: Some("Looks up".into()),
            ..tool.clone()
        };
        assert_eq!(tool_spec_for("s2", &tool2).description, "Looks up");
    }

    #[test]
    fn clear_pending_dream_fields_wrapped_flat_and_noop() {
        // Wrapped: data.extensions.airi.dreamState, sibling preserved.
        let mut doc = serde_json::json!({
            "spec":"chara","data":{"extensions":{"airi":{"dreamState":{
                "pendingDreamChips":[1],"pendingDreamTimestamp":9,"keep":true}}}}
        });
        clear_stored_dream_fixture(&mut doc, true);
        let ds = &doc["data"]["extensions"]["airi"]["dreamState"];
        assert!(ds.get("pendingDreamChips").is_none());
        assert!(ds.get("pendingDreamTimestamp").is_none());
        assert_eq!(ds["keep"], serde_json::json!(true));

        // Flat top-level extensions.
        let mut flat = serde_json::json!({"name":"x","extensions":{"airi":{"dreamState":{
            "pendingDreamChips":[],"pendingDreamTimestamp":1}}}});
        clear_stored_dream_fixture(&mut flat, false);
        assert!(flat["extensions"]["airi"]["dreamState"]
            .as_object()
            .unwrap()
            .is_empty());

        // Missing paths / non-object are silent no-ops.
        let mut empty = serde_json::json!({"data":{}});
        clear_stored_dream_fixture(&mut empty, false);
        assert_eq!(empty, serde_json::json!({"data":{}}));
        let mut nonobj = serde_json::json!([1, 2]);
        clear_stored_dream_fixture(&mut nonobj, false);
        assert_eq!(nonobj, serde_json::json!([1, 2]));
    }

    #[test]
    fn open_tool_client_error_branches_without_spawning() {
        // HTTP transport with blank url -> error before any connect.
        let srv = crate::settings::McpServerSettings {
            transport: "http".into(),
            url: "  ".into(),
            ..Default::default()
        };
        let err = open_tool_client("mysrv", &srv, None)
            .err()
            .expect("http blank url");
        assert_eq!(err, "MCP server `mysrv` has no url");

        // Default/stdio with blank command -> error before spawn.
        let srv2 = crate::settings::McpServerSettings {
            transport: "stdio".into(),
            command: " ".into(),
            ..Default::default()
        };
        let err = open_tool_client("mysrv", &srv2, None)
            .err()
            .expect("stdio blank cmd");
        assert_eq!(err, "MCP server `mysrv` has no command");
    }

    #[test]
    fn arguments_to_string_passthrough_and_compact() {
        assert_eq!(
            arguments_to_string(&serde_json::Value::String("raw".into())),
            "raw"
        );
        assert_eq!(
            arguments_to_string(&serde_json::json!({"a":1})),
            r#"{"a":1}"#
        );
    }

    #[test]
    fn open_tool_client_forwards_configured_cwd_and_http_headers() {
        // 1. Stdio transport forwards `cwd`.
        let dir = tempfile::tempdir().unwrap();
        let srv = crate::settings::McpServerSettings {
            transport: "stdio".into(),
            command: "sleep".into(),
            args: vec!["30".into()],
            cwd: dir.path().display().to_string(),
            ..Default::default()
        };
        let client = open_tool_client("cwd-test", &srv, None).expect("stdio client must spawn");
        let ToolClient::Stdio(stdio) = client else {
            panic!("expected stdio tool client");
        };
        let pid = stdio.pid().expect("spawned stdio client must have a pid");
        let actual_cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap();
        let expected_cwd = dir.path().canonicalize().unwrap();
        stdio.close();
        assert_eq!(
            actual_cwd, expected_cwd,
            "stdio MCP client must honor configured cwd"
        );

        // 2. HTTP transport forwards configured `headers`.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (hdr_tx, hdr_rx) = std::sync::mpsc::channel::<String>();
        let server_thread = std::thread::spawn(move || {
            use std::io::{Read, Write};
            for idx in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                if idx == 0 {
                    let _ = hdr_tx.send(req);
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

        let mut headers = std::collections::HashMap::new();
        headers.insert("X-Custom-Secret".into(), "hdr-val-123".into());
        let http_srv = crate::settings::McpServerSettings {
            transport: "http".into(),
            url: format!("http://{addr}/mcp"),
            headers,
            ..Default::default()
        };
        let mut client =
            open_tool_client("http-hdr-test", &http_srv, None).expect("http client must connect");
        client.initialize().expect("initialize must succeed");
        let captured = hdr_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let _ = server_thread.join();
        assert!(
            captured
                .to_ascii_lowercase()
                .contains("x-custom-secret: hdr-val-123"),
            "HTTP MCP client must forward configured headers, got:\n{captured}"
        );
    }
}
