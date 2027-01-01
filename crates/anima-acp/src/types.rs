// SPDX-License-Identifier: MIT

//! Public value types exchanged with an ACP agent.
//!
//! These mirror the stable v1 schema in `@agentclientprotocol/sdk`
//! (`schema/v1/schema.json`, types in `dist/v1/schema/types.gen.d.ts`).
//! Parsing is deliberately lenient: unknown update kinds and unknown enum
//! values are preserved verbatim instead of failing the whole parse, because
//! agents in the wild ship ahead of the schema.

use std::fmt;

use serde_json::Value;

/// ACP protocol version this client sends in `initialize` (`PROTOCOL_VERSION`
/// in the SDK schema).
pub const ACP_PROTOCOL_VERSION: u64 = 1;

/// Identity of the client sent in the `initialize` handshake.
pub const CLIENT_NAME: &str = "airi-acp";

/// Default per-request timeout for short RPCs (`initialize`, `session/new`,
/// `session/close`, …). The Electron implementation relied on the SDK's
/// defaults (no explicit timeout — waits forever); this client bounds short
/// RPCs instead. Override with [`crate::AcpAgentClient::set_timeout`].
pub const DEFAULT_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Default timeout for a `session/prompt` turn. Prompt turns run an LLM and
/// can take minutes; the Electron implementation waited indefinitely. This
/// client bounds a turn to 5 minutes by default.
/// Override with [`crate::AcpAgentClient::set_prompt_timeout`].
pub const DEFAULT_PROMPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// A session identifier as returned by `session/new`.
///
/// Wire format is a plain JSON string; this alias keeps the public API
/// self-describing.
pub type SessionId = String;

/// Permission policy applied when the agent sends `session/request_permission`.
///
/// Mirrors the Electron `permissionPolicy` setting (`prompt` / `auto-read` /
/// `auto-all`), with one deliberate reinterpretation: the Electron `auto-read`
/// branch never actually inspected the tool call (it allowed anything, like
/// `auto-all`). This crate implements the documented intent — see the phase
/// note (`docs/phase-notes/p9-lane-acp-agents.md`) for the exact heuristic.
/// The `prompt` policy enqueues the request for the embedding application
/// (see [`crate::AcpAgentClient::permission_requests`] and
/// [`crate::AcpAgentClient::answer_permission`]) instead of answering it
/// itself; the Electron app round-tripped to the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PermissionPolicy {
    /// Enqueue the permission request for the human (via
    /// [`crate::AcpAgentClient::permission_requests`]) and wait for
    /// [`crate::AcpAgentClient::answer_permission`]. The agent is blocked
    /// (its `session/request_permission` stays unanswered) until the user
    /// decides or the turn is cancelled. When the embedding application
    /// answers [`PromptDecision::AllowSession`], subsequent requests from the
    /// same session are auto-allowed without prompting — see
    /// [`PromptDecision::AllowSession`] for the caveats. If the enqueue queue
    /// is full or disconnected, the request fails closed: the single-use
    /// `reject_once` option when offered, otherwise protocol-level
    /// `cancelled` (never a permanent or allow option), so the agent is
    /// never left hanging silently.
    #[default]
    Prompt,
    /// Allow only read-like tool calls; everything else is rejected. A tool
    /// call is read-like when its `kind` is `read` or its `title` contains
    /// `read` (case-insensitive). Allows resolve only to the single-use
    /// `allow_once` option (never a permanent approval such as
    /// `allow_always`) and denials only to `reject_once`; when the suitable
    /// single-use option is not offered, the answer is `cancelled`.
    AutoRead,
    /// Allow every permission request (first `allow_*` option wins, falling
    /// back to the first option when the agent offers none).
    AutoAll,
}

impl PermissionPolicy {
    /// Lowercase string form matching the Electron config values.
    pub fn as_str(&self) -> &'static str {
        match self {
            PermissionPolicy::Prompt => "prompt",
            PermissionPolicy::AutoRead => "auto-read",
            PermissionPolicy::AutoAll => "auto-all",
        }
    }
}

impl fmt::Display for PermissionPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why the agent stopped processing a prompt turn (`StopReason` in the schema).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    /// The agent finished naturally (`end_turn`).
    EndTurn,
    /// The agent hit the model's token limit (`max_tokens`).
    MaxTokens,
    /// The agent hit its internal cap on turn requests (`max_turn_requests`).
    MaxTurnRequests,
    /// The agent refused to continue (`refusal`).
    Refusal,
    /// The turn was cancelled by the client (`cancelled`).
    Cancelled,
    /// A stop reason added by a newer protocol revision, preserved verbatim.
    Other(String),
}

impl StopReason {
    /// The wire string for this stop reason.
    pub fn as_str(&self) -> &str {
        match self {
            StopReason::EndTurn => "end_turn",
            StopReason::MaxTokens => "max_tokens",
            StopReason::MaxTurnRequests => "max_turn_requests",
            StopReason::Refusal => "refusal",
            StopReason::Cancelled => "cancelled",
            StopReason::Other(s) => s.as_str(),
        }
    }

    pub(crate) fn from_wire(value: &str) -> Self {
        match value {
            "end_turn" => StopReason::EndTurn,
            "max_tokens" => StopReason::MaxTokens,
            "max_turn_requests" => StopReason::MaxTurnRequests,
            "refusal" => StopReason::Refusal,
            "cancelled" => StopReason::Cancelled,
            other => StopReason::Other(other.to_string()),
        }
    }
}

impl fmt::Display for StopReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Categories of tools an agent may invoke (`ToolKind` in the schema).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Read-only file/resource access.
    Read,
    /// File modification.
    Edit,
    /// File deletion.
    Delete,
    /// File/directory move.
    Move,
    /// Search operations.
    Search,
    /// Command execution.
    Execute,
    /// Internal reasoning.
    Think,
    /// Network fetch.
    Fetch,
    /// Mode switch.
    SwitchMode,
    /// Any kind added by a newer protocol revision.
    #[serde(other)]
    Other,
}

impl ToolKind {
    /// The wire string for this kind.
    pub fn as_str(&self) -> &'static str {
        match self {
            ToolKind::Read => "read",
            ToolKind::Edit => "edit",
            ToolKind::Delete => "delete",
            ToolKind::Move => "move",
            ToolKind::Search => "search",
            ToolKind::Execute => "execute",
            ToolKind::Think => "think",
            ToolKind::Fetch => "fetch",
            ToolKind::SwitchMode => "switch_mode",
            ToolKind::Other => "other",
        }
    }
}

/// Execution status of a tool call (`ToolCallStatus` in the schema).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    /// Queued, not started.
    Pending,
    /// Currently executing.
    InProgress,
    /// Finished successfully.
    Completed,
    /// Finished with an error.
    Failed,
    /// Any status added by a newer protocol revision.
    #[serde(other)]
    Other,
}

/// A content block from the agent (`ContentBlock` in the schema).
///
/// Only text blocks are modelled structurally (they carry the LLM output the
/// AIRI UI renders); every other block type is preserved verbatim so nothing
/// the agent sent is dropped silently.
#[derive(Debug, Clone, PartialEq)]
pub enum ContentBlock {
    /// A `{ "type": "text", "text": … }` block.
    Text {
        /// The text payload.
        text: String,
    },
    /// Any other block type (`image`, `audio`, `resource`, `resource_link`, …).
    Other {
        /// The value of the block's `type` field, or `"unknown"` when absent.
        block_type: String,
        /// The full content block object.
        raw: Value,
    },
}

impl ContentBlock {
    pub(crate) fn from_value(value: &Value) -> Self {
        let block_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        if block_type == "text" {
            return ContentBlock::Text {
                text: value
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            };
        }
        ContentBlock::Other {
            block_type: block_type.to_string(),
            raw: value.clone(),
        }
    }
}

/// A streamed chunk of content (`ContentChunk` in the schema).
#[derive(Debug, Clone, PartialEq)]
pub struct ContentChunk {
    /// The content block carried by this chunk.
    pub content: ContentBlock,
    /// Identifier of the message this chunk belongs to (`messageId` in the
    /// schema). All chunks of one message share it.
    pub message_id: Option<String>,
}

/// A tool call reported by the agent (`ToolCall` in the schema).
///
/// `content` is kept as raw JSON blocks; everything else is typed. Unknown
/// fields are ignored rather than rejected.
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize)]
#[serde(default)]
pub struct ToolCall {
    /// Unique identifier of the tool call within the session (`toolCallId`).
    #[serde(rename = "toolCallId")]
    pub tool_call_id: String,
    /// Human-readable title of what the tool is doing.
    pub title: String,
    /// Programmatic name of the tool, when the agent provides one.
    pub name: Option<String>,
    /// The category of tool being invoked.
    pub kind: Option<ToolKind>,
    /// Current execution status.
    pub status: Option<ToolCallStatus>,
    /// Content produced by the tool call, kept verbatim.
    pub content: Vec<Value>,
    /// Raw input parameters sent to the tool, verbatim.
    #[serde(rename = "rawInput")]
    pub raw_input: Option<Value>,
    /// Raw output returned by the tool, verbatim.
    #[serde(rename = "rawOutput")]
    pub raw_output: Option<Value>,
}

/// An update to an existing tool call (`ToolCallUpdate` in the schema).
///
/// All fields except `tool_call_id` are optional; only changed fields are sent.
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize)]
#[serde(default)]
pub struct ToolCallUpdate {
    /// The id of the tool call being updated (`toolCallId`).
    #[serde(rename = "toolCallId")]
    pub tool_call_id: String,
    /// Updated execution status, when changed.
    pub status: Option<ToolCallStatus>,
    /// Updated human-readable title, when changed.
    pub title: Option<String>,
    /// Programmatic name of the tool, when changed.
    pub name: Option<String>,
    /// Updated tool kind, when changed.
    pub kind: Option<ToolKind>,
    /// Replacement content collection, when changed.
    pub content: Option<Vec<Value>>,
    /// Raw input parameters, when changed.
    #[serde(rename = "rawInput")]
    pub raw_input: Option<Value>,
    /// Raw output parameters, when changed.
    #[serde(rename = "rawOutput")]
    pub raw_output: Option<Value>,
}

/// One update from a `session/update` notification (`SessionUpdate` in the
/// schema).
#[derive(Debug, Clone, PartialEq)]
pub enum SessionUpdate {
    /// A chunk of the user's own message, echoed by the agent
    /// (`user_message_chunk`).
    UserMessageChunk(ContentChunk),
    /// A chunk of the agent's reply (`agent_message_chunk`).
    AgentMessageChunk(ContentChunk),
    /// A chunk of the agent's reasoning (`agent_thought_chunk`).
    AgentThoughtChunk(ContentChunk),
    /// The agent started a tool call (`tool_call`).
    ToolCall(ToolCall),
    /// An existing tool call changed status/title/content
    /// (`tool_call_update`).
    ToolCallUpdate(ToolCallUpdate),
    /// The agent updated its task plan (`plan`). Kept as raw JSON — the plan
    /// schema is still churning and AIRI does not render plans yet.
    Plan(Value),
    /// Any update kind added by a newer protocol revision, preserved verbatim.
    Other {
        /// The value of the update's `sessionUpdate` field.
        update: String,
        /// The full update object.
        raw: Value,
    },
}

impl SessionUpdate {
    /// The `sessionUpdate` wire tag for this update.
    pub fn update_kind(&self) -> &str {
        match self {
            SessionUpdate::UserMessageChunk(_) => "user_message_chunk",
            SessionUpdate::AgentMessageChunk(_) => "agent_message_chunk",
            SessionUpdate::AgentThoughtChunk(_) => "agent_thought_chunk",
            SessionUpdate::ToolCall(_) => "tool_call",
            SessionUpdate::ToolCallUpdate(_) => "tool_call_update",
            SessionUpdate::Plan(_) => "plan",
            SessionUpdate::Other { update, .. } => update.as_str(),
        }
    }

    /// Text payload when this update is an agent message chunk, else `None`.
    pub fn agent_text(&self) -> Option<&str> {
        match self {
            SessionUpdate::AgentMessageChunk(chunk) => match &chunk.content {
                ContentBlock::Text { text } => Some(text.as_str()),
                ContentBlock::Other { .. } => None,
            },
            _ => None,
        }
    }
}

/// Result of a completed `session/prompt` turn.
#[derive(Debug, Clone, PartialEq)]
pub struct PromptResult {
    /// The session the prompt was sent to.
    pub session_id: SessionId,
    /// Why the agent stopped (`stopReason` in the prompt response).
    pub stop_reason: StopReason,
    /// Concatenated text of all `agent_message_chunk` updates in the turn.
    pub final_text: String,
    /// All `session/update` notifications received during the turn, in wire
    /// order.
    pub updates: Vec<SessionUpdate>,
}

/// Identity block from the `initialize` response (`Implementation` in the
/// schema).
#[derive(Debug, Clone, PartialEq)]
pub struct Implementation {
    /// Programmatic name of the agent.
    pub name: String,
    /// Human-readable title, when provided.
    pub title: Option<String>,
    /// Version of the agent.
    pub version: String,
}

/// Prompt capabilities advertised by the agent (`PromptCapabilities`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PromptCapabilities {
    /// Agent accepts image content blocks in prompts.
    pub image: Option<bool>,
    /// Agent accepts audio content blocks in prompts.
    pub audio: Option<bool>,
    /// Agent accepts embedded resource content blocks in prompts
    /// (`embeddedContext`).
    pub embedded_context: Option<bool>,
}

/// MCP capabilities advertised by the agent (`McpCapabilities`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct McpCapabilities {
    /// Agent can connect to HTTP MCP servers.
    pub http: Option<bool>,
    /// Agent can connect to SSE MCP servers.
    pub sse: Option<bool>,
}

/// Session-lifecycle capabilities advertised by the agent
/// (`SessionCapabilities`). Presence of a `Some({})` key means supported;
/// booleans here are decoded as "present and not null".
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SessionCapabilities {
    /// Agent supports `session/list`.
    pub list: bool,
    /// Agent supports `session/delete`.
    pub delete: bool,
    /// Agent supports `session/resume`.
    pub resume: bool,
    /// Agent supports `session/close`.
    pub close: bool,
    /// Agent supports `additionalDirectories` on session lifecycle requests.
    pub additional_directories: bool,
}

/// Capabilities advertised by the agent in `initialize` (`AgentCapabilities`).
///
/// The raw object is always available in [`AgentCapabilities::raw`]; the typed
/// fields cover the areas AIRI cares about. Unknown keys are ignored.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AgentCapabilities {
    /// Whether the agent supports `session/load` (`loadSession`).
    pub load_session: Option<bool>,
    /// Prompt content-type capabilities, when advertised.
    pub prompt: Option<PromptCapabilities>,
    /// MCP server connection capabilities, when advertised.
    pub mcp: Option<McpCapabilities>,
    /// Session-lifecycle capabilities, when advertised.
    pub session: Option<SessionCapabilities>,
    /// The raw `agentCapabilities` object, verbatim.
    pub raw: Value,
}

/// Result of the `initialize` handshake.
#[derive(Debug, Clone, PartialEq)]
pub struct InitializeResult {
    /// The protocol version the agent wants to speak, surfaced but not
    /// validated (the client disconnects by choice, not automatically, when it
    /// is newer than supported).
    pub protocol_version: u64,
    /// Agent capabilities, typed where meaningful.
    pub agent_capabilities: AgentCapabilities,
    /// Authentication methods offered by the agent, kept verbatim.
    pub auth_methods: Vec<Value>,
    /// Agent identity, when provided.
    pub agent_info: Option<Implementation>,
    /// The raw `result` object, for fields this struct does not model.
    pub raw: Value,
}

/// A permission option offered by the agent in `session/request_permission`
/// (`PermissionOption` in the schema).
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionOption {
    /// Unique identifier of the option (`optionId`).
    pub option_id: String,
    /// Human-readable label.
    pub name: String,
    /// The option kind as sent on the wire (`allow_once` | `allow_always` |
    /// `reject_once` | `reject_always`). Unknown values are preserved
    /// verbatim. Fail-closed paths (human answers, `auto-read`, and the
    /// `prompt` enqueue-failure fallback) match `allow_once` / `reject_once`
    /// exactly; only `auto-all` matches any `allow_*` kind.
    pub kind: String,
}

/// How the human answered a pending permission request
/// (see [`crate::AcpAgentClient::answer_permission`]).
///
/// Wire mapping: `AllowOnce` and `AllowSession` select only the
/// `allow_once` option; `Reject` selects only the `reject_once` option.
/// When that single-use option is not offered (including when the agent
/// offered no options at all), the decision maps to the protocol-level
/// `outcome: "cancelled"` — a human choice is never silently mapped to a
/// permanent (`allow_always`/`reject_always`) or opposite-kind option, nor
/// to the first/last option by position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptDecision {
    /// Allow this one tool call only (the `allow_once` option; `cancelled`
    /// when none is offered).
    AllowOnce,
    /// Allow this tool call (the `allow_once` option; `cancelled` when none
    /// is offered) and remember the session: subsequent
    /// `session/request_permission` requests from the same session are
    /// auto-allowed without prompting.
    ///
    /// **Approximation, not protocol.** ACP has no "allow for session"
    /// grant message. This variant never selects the permanent
    /// `allow_always` option, so no agent-side permanent grant is obtained
    /// through it; the session memory is client-side only. The agent will
    /// re-ask for future requests, and this client answers without asking
    /// the human again.
    AllowSession,
    /// Reject the tool call (the `reject_once` option; `cancelled` when
    /// none is offered).
    Reject,
}

/// A `session/request_permission` request enqueued for the human when the
/// [`PermissionPolicy::Prompt`] policy is active (or when a `Prompt`-policy
/// session was not auto-allowed). Delivered through the channel returned by
/// [`crate::AcpAgentClient::permission_requests`]; answered with
/// [`crate::AcpAgentClient::answer_permission`].
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    /// Identifier of the server-initiated JSON-RPC request. Treat it as
    /// opaque: pass it back unchanged as `request_id` — to
    /// [`crate::AcpClientRegistry::answer_permission`] when the request was
    /// emitted by the registry, or to
    /// [`crate::AcpAgentClient::answer_permission`] when received directly
    /// from a client. Do not parse, normalize, or reconstruct it. It is
    /// **not** the tool-call id.
    pub request_id: String,
    /// The session the tool call belongs to (`sessionId` in the request).
    pub session_id: String,
    /// The raw `toolCall` object from the request (a `ToolCallUpdate` on
    /// the wire), verbatim.
    pub tool_call: Value,
    /// The options the agent offered, in wire order.
    pub options: Vec<PermissionOption>,
}

/// Outcome of [`crate::AcpAgentClient::close_session`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseSessionResult {
    /// The agent acknowledged `session/close` with a normal response.
    AgentAcknowledged,
    /// The agent rejected `session/close` (e.g. older agents without the
    /// `sessionCapabilities.close` capability, answering with a JSON-RPC
    /// error). Local state was still cleaned up; the session may leak on the
    /// agent side until it exits.
    AgentRefused(String),
}

/// Outcome of [`crate::AcpAgentClient::delete_session`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteSessionResult {
    /// The agent acknowledged `session/delete` with a normal response.
    AgentAcknowledged,
    /// The agent rejected `session/delete` with a JSON-RPC error other than
    /// `-32601` (method not found, which maps to [`crate::AcpError::Unsupported`])
    /// or `-32002` (resource not found, which maps to
    /// [`crate::AcpError::SessionNotFound`]). Local routing for the session
    /// was still cleaned up; the session may leak on the agent side.
    AgentRefused(String),
}

/// A session summary returned by `session/list` (`SessionInfo` in the SDK
/// schema). Only the fields AIRI renders are typed; everything is also
/// available verbatim in [`SessionSummary::raw`].
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSummary {
    /// Unique identifier of the session (`sessionId`).
    pub session_id: SessionId,
    /// Working directory the session is bound to (`cwd`; the schema requires
    /// it). May be an empty string when the agent omits it despite the
    /// schema.
    pub cwd: String,
    /// Human-readable title, when the agent reports one.
    pub title: Option<String>,
    /// ISO 8601 timestamp of last activity, when the agent reports one
    /// (`updatedAt`).
    pub updated_at: Option<String>,
    /// Additional workspace roots reported for the session
    /// (`additionalDirectories`); empty when absent.
    pub additional_directories: Vec<String>,
    /// The raw `SessionInfo` object, verbatim.
    pub raw: Value,
}

/// A selectable mode advertised by the agent (`SessionMode` in the schema).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionMode {
    /// Stable identifier used to refer to the mode (`id`).
    pub id: String,
    /// Human-readable name shown to the user (`name`).
    pub name: String,
    /// Optional human-readable details (`description`).
    pub description: Option<String>,
}

/// The agent's mode state for a session (`SessionModeState` in the schema).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionModeState {
    /// The mode the agent is currently in (`currentModeId`).
    pub current_mode_id: String,
    /// The modes the agent can operate in (`availableModes`).
    pub available_modes: Vec<SessionMode>,
}

/// Result of the session re-attachment RPCs: `session/load` and
/// `session/resume` (both return the same wire shape — `modes` and
/// `configOptions`, both optional).
///
/// `updates` carries every `session/update` notification the agent sent
/// while answering the RPC, in wire order. `session/load` replays the
/// conversation history this way; `session/resume` does not (its `updates`
/// is normally empty, but an agent that emits updates anyway is not
/// silently dropped).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSetupResult {
    /// The session that was loaded or resumed.
    pub session_id: SessionId,
    /// Initial mode state, when the agent reports it.
    pub modes: Option<SessionModeState>,
    /// Initial session configuration options, kept verbatim (the schema is
    /// still churning); `None` when absent or explicitly `null`.
    pub config_options: Option<Vec<Value>>,
    /// `session/update` notifications received while the agent answered the
    /// RPC, in wire order.
    pub updates: Vec<SessionUpdate>,
    /// The raw `result` object, for fields this struct does not model.
    pub raw: Value,
}

/// Value for [`crate::AcpAgentClient::set_config_option`].
///
/// The schema (`SetSessionConfigOptionRequest`) is a union: string values
/// (a `SessionConfigValueId`, the default when `type` is absent on the
/// wire) or an explicit boolean toggle (`type: "boolean"`).
#[derive(Debug, Clone, PartialEq)]
pub enum SessionConfigValue {
    /// A string value id; serialised as `{ "value": "<id>" }`.
    ValueId(String),
    /// A boolean toggle; serialised as `{ "type": "boolean", "value": true }`.
    Boolean(bool),
}

/// Result of [`crate::AcpAgentClient::set_config_option`]
/// (`SetSessionConfigOptionResponse` in the schema).
#[derive(Debug, Clone, PartialEq)]
pub struct SetSessionConfigOptionResult {
    /// The full set of configuration options and their current values,
    /// kept verbatim (the schema is still churning).
    pub config_options: Vec<Value>,
    /// The raw `result` object, for fields this struct does not model.
    pub raw: Value,
}

#[cfg(test)]
mod tdd_w106_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn permission_policy_as_str_display_and_default() {
        assert_eq!(PermissionPolicy::default(), PermissionPolicy::Prompt);
        assert_eq!(PermissionPolicy::Prompt.as_str(), "prompt");
        assert_eq!(PermissionPolicy::AutoRead.as_str(), "auto-read");
        assert_eq!(PermissionPolicy::AutoAll.as_str(), "auto-all");
        assert_eq!(format!("{}", PermissionPolicy::AutoRead), "auto-read");
        assert_eq!(format!("{}", PermissionPolicy::AutoAll), "auto-all");
    }

    #[test]
    fn stop_reason_from_wire_known_and_unknown_preserved() {
        assert_eq!(StopReason::from_wire("end_turn"), StopReason::EndTurn);
        assert_eq!(StopReason::from_wire("max_tokens"), StopReason::MaxTokens);
        assert_eq!(
            StopReason::from_wire("max_turn_requests"),
            StopReason::MaxTurnRequests
        );
        assert_eq!(StopReason::from_wire("refusal"), StopReason::Refusal);
        assert_eq!(StopReason::from_wire("cancelled"), StopReason::Cancelled);
        let future = StopReason::from_wire("some_future_reason");
        assert_eq!(future, StopReason::Other("some_future_reason".to_string()));
        assert_eq!(future.as_str(), "some_future_reason");
        assert_eq!(format!("{}", StopReason::Cancelled), "cancelled");
        assert_eq!(StopReason::EndTurn.as_str(), "end_turn");
    }

    #[test]
    fn tool_kind_and_status_deserialize_snake_case_and_unknown_other() {
        let read: ToolKind = serde_json::from_value(json!("read")).unwrap();
        assert_eq!(read, ToolKind::Read);
        assert_eq!(read.as_str(), "read");
        let switch: ToolKind = serde_json::from_value(json!("switch_mode")).unwrap();
        assert_eq!(switch, ToolKind::SwitchMode);
        assert_eq!(switch.as_str(), "switch_mode");
        let unknown: ToolKind = serde_json::from_value(json!("teleport")).unwrap();
        assert_eq!(unknown, ToolKind::Other);
        assert_eq!(unknown.as_str(), "other");
        let in_progress: ToolCallStatus = serde_json::from_value(json!("in_progress")).unwrap();
        assert_eq!(in_progress, ToolCallStatus::InProgress);
        let failed: ToolCallStatus = serde_json::from_value(json!("failed")).unwrap();
        assert_eq!(failed, ToolCallStatus::Failed);
        let unknown_status: ToolCallStatus = serde_json::from_value(json!("paused")).unwrap();
        assert_eq!(unknown_status, ToolCallStatus::Other);
    }

    #[test]
    fn tool_call_deserializes_camelcase_fields_and_tolerates_unknown() {
        let tc: ToolCall = serde_json::from_value(json!({
            "toolCallId": "call-1",
            "title": "Read file",
            "name": "read_file",
            "kind": "read",
            "status": "in_progress",
            "content": [{"type": "content", "content": {"type": "text", "text": "hi"}}],
            "rawInput": {"path": "/tmp/x"},
            "rawOutput": null,
            "brandNewField": [1, 2, 3]
        }))
        .unwrap();
        assert_eq!(tc.tool_call_id, "call-1");
        assert_eq!(tc.title, "Read file");
        assert_eq!(tc.name.as_deref(), Some("read_file"));
        assert_eq!(tc.kind, Some(ToolKind::Read));
        assert_eq!(tc.status, Some(ToolCallStatus::InProgress));
        assert_eq!(tc.content.len(), 1);
        assert_eq!(tc.content[0]["content"]["text"], "hi");
        assert_eq!(tc.raw_input, Some(json!({"path": "/tmp/x"})));
        assert_eq!(tc.raw_output, None);
    }

    #[test]
    fn tool_call_and_update_default_missing_fields() {
        let tc: ToolCall = serde_json::from_value(json!({})).unwrap();
        assert_eq!(tc, ToolCall::default());
        assert!(tc.tool_call_id.is_empty() && tc.content.is_empty());
        let upd: ToolCallUpdate =
            serde_json::from_value(json!({"toolCallId": "c9", "status": "completed"})).unwrap();
        assert_eq!(upd.tool_call_id, "c9");
        assert_eq!(upd.status, Some(ToolCallStatus::Completed));
        assert_eq!(upd.title, None);
        assert_eq!(upd.kind, None);
        assert_eq!(upd.content, None);
        // Unknown status within update also maps to Other, not an error.
        let upd2: ToolCallUpdate =
            serde_json::from_value(json!({"toolCallId": "c9", "status": "mystery"})).unwrap();
        assert_eq!(upd2.status, Some(ToolCallStatus::Other));
    }

    #[test]
    fn content_block_from_value_text_other_and_missing_type() {
        assert_eq!(
            ContentBlock::from_value(&json!({"type": "text", "text": "hello"})),
            ContentBlock::Text {
                text: "hello".to_string()
            }
        );
        // Missing text field defaults to empty string rather than panicking.
        assert_eq!(
            ContentBlock::from_value(&json!({"type": "text"})),
            ContentBlock::Text {
                text: String::new()
            }
        );
        let img = json!({"type": "image", "mimeType": "image/png", "data": "AA=="});
        assert_eq!(
            ContentBlock::from_value(&img),
            ContentBlock::Other {
                block_type: "image".to_string(),
                raw: img.clone()
            }
        );
        let no_type = json!({"data": 42});
        match ContentBlock::from_value(&no_type) {
            ContentBlock::Other { block_type, raw } => {
                assert_eq!(block_type, "unknown");
                assert_eq!(raw, no_type);
            }
            other => panic!("expected Other, got {other:?}"),
        }
    }

    #[test]
    fn session_update_kind_and_agent_text_branches() {
        let chunk = ContentChunk {
            content: ContentBlock::Text {
                text: "partial".to_string(),
            },
            message_id: Some("m1".to_string()),
        };
        let agent = SessionUpdate::AgentMessageChunk(chunk.clone());
        assert_eq!(agent.update_kind(), "agent_message_chunk");
        assert_eq!(agent.agent_text(), Some("partial"));
        assert_eq!(
            SessionUpdate::UserMessageChunk(chunk).update_kind(),
            "user_message_chunk"
        );
        assert_eq!(
            SessionUpdate::AgentThoughtChunk(ContentChunk {
                content: ContentBlock::Text { text: "t".into() },
                message_id: None,
            })
            .update_kind(),
            "agent_thought_chunk"
        );
        // Non-text agent chunk yields no text.
        let img_chunk = SessionUpdate::AgentMessageChunk(ContentChunk {
            content: ContentBlock::Other {
                block_type: "image".into(),
                raw: json!({"type": "image"}),
            },
            message_id: None,
        });
        assert_eq!(img_chunk.agent_text(), None);
        // Tool/plan/other updates have no agent text; Other preserves tag.
        assert_eq!(
            SessionUpdate::ToolCall(ToolCall::default()).update_kind(),
            "tool_call"
        );
        assert_eq!(
            SessionUpdate::ToolCallUpdate(ToolCallUpdate::default()).update_kind(),
            "tool_call_update"
        );
        assert_eq!(
            SessionUpdate::Plan(json!({"entries": []})).update_kind(),
            "plan"
        );
        assert_eq!(SessionUpdate::Plan(json!(null)).agent_text(), None);
        let other = SessionUpdate::Other {
            update: "future_kind".to_string(),
            raw: json!({"sessionUpdate": "future_kind", "x": 1}),
        };
        assert_eq!(other.update_kind(), "future_kind");
        assert_eq!(other.agent_text(), None);
    }

    #[test]
    fn constants_and_session_config_value_shapes() {
        assert_eq!(ACP_PROTOCOL_VERSION, 1);
        assert_eq!(CLIENT_NAME, "airi-acp");
        assert_eq!(DEFAULT_REQUEST_TIMEOUT, std::time::Duration::from_secs(10));
        assert_eq!(DEFAULT_PROMPT_TIMEOUT, std::time::Duration::from_secs(300));
        // SessionConfigValue is a plain Rust enum (no serde derive); pin its
        // distinct payloads so a variant swap would fail loudly.
        assert_ne!(
            SessionConfigValue::ValueId("model-x".to_string()),
            SessionConfigValue::Boolean(true)
        );
        assert_eq!(
            SessionConfigValue::ValueId("model-x".to_string()),
            SessionConfigValue::ValueId("model-x".to_string())
        );
        assert_eq!(
            SessionConfigValue::Boolean(false),
            SessionConfigValue::Boolean(false)
        );
        // SessionId is a plain String alias.
        let sid: SessionId = "s-123".to_string();
        assert_eq!(sid, "s-123");
    }
}
