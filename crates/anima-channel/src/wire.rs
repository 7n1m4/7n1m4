// SPDX-License-Identifier: GPL-3.0-or-later

//! Rust-canonical wire types for the `anima-channel` gateway protocol
//! (D2: Rust owns the schema; TS imports the generated definitions).
//!
//! These types describe every frame the channel server speaks today. They
//! are load-bearing — [`crate::session`] serializes these instead of
//! hand-built `json!` values — and they are exported to TypeScript by the
//! `export-wire-types` example (`cargo run -p anima-channel --example export-wire-types`),
//! which writes `packages/server-shared/src/types/generated/anima-channel.ts`.
//! The generated file is checked in; CI fails if it drifts from these types
//! (`--check`).
//!
//! ## Scope
//!
//! This is the **Rust-spoken** slice of the protocol: the auth handshake,
//! ping/pong, heartbeat mirror, and the `rpc` request/reply family with the
//! stable `rpc_*` error codes. The plugin-protocol envelope
//! (`WebSocketBaseEvent` + `metadata`) used by module-protocol traffic is
//! **not** modelled here yet; when the gateway serves module-protocol events
//! the envelope becomes canonical in a follow-up slice and the generated
//! file grows with it.
//!
//! ## Field naming
//!
//! Wire names match the existing Electron/Bun gateway exactly (e.g.
//! `authToken`, `uptimeSeconds`, `sessionStartedMs`). Optional fields use
//! `skip_serializing_if = "Option::is_none"` so `None` omits the key rather
//! than emitting `null`, matching the hand-built frames this module
//! replaces.
//!
//! ## Wave 0 — server-initiated event lane (ADR-in-code: beads airi-22i.1/.2)
//!
//! The protocol gains ONE additive, server→client frame family. No existing
//! frame, RPC action, auth rule or error code changes, so the version string
//! stays `airi-channel/1` (see [`crate::dispatch::PROTOCOL`]). This section is
//! the recorded spike decision; implementation detail lives in
//! [`crate::event_bus`].
//!
//! - **Frame shape.** `{"type":"event","topic":"lip_sync.rms","data":{…},"id"?:…}`.
//!   `topic` is one of the stable dotted names in [`EventTopic`]; `data` is a
//!   typed, untagged [`EventPayload`] selected by `topic`; `id` is an optional
//!   publisher-supplied correlation token echoed verbatim (same rule as
//!   `rpc.id`). Clients never send `event` frames — the lane is one-way
//!   daemon→client (design contract invariant 3).
//! - **Subscription & correlation.** Clients opt in with the `event.subscribe`
//!   / `event.unsubscribe` RPC actions, payload `{"topics":["…","…"]}`. The
//!   default is NO subscriptions, so existing Vue/Electrobun clients see no
//!   new frames. The reply carries the resulting topic set. Per-event `id`
//!   correlates an event to a producer-side request (e.g. a chat turn); the
//!   gateway never invents one.
//! - **Ordering.** Each connection lane is FIFO in bus-publication order; the
//!   bus serializes publishers behind one lock. Event frames may interleave
//!   with RPC replies on the socket (each is a complete WS text frame), so the
//!   only promise is per-lane publication order — no cross-topic or
//!   cross-connection ordering guarantee.
//! - **Backpressure.** Every connection owns a bounded lane
//!   ([`crate::event_bus::DEFAULT_LANE_CAPACITY`]); overflow drops the oldest
//!   buffered event, preferring to evict high-rate `lip_sync.rms` /
//!   `token.delta` samples so low-rate control events survive. Publishing only
//!   touches in-memory queues and never blocks on a client socket; the
//!   connection thread drains its own lane. Memory is bounded by
//!   `lanes × capacity`.
//! - **Close / error.** Event frames are post-auth only: a lane is drained
//!   only after the handshake, and anything queued before auth is discarded on
//!   success. Unknown subscribe topics get `rpc_bad_topic`; a malformed
//!   `topics` field gets `rpc_bad_topics`. Events never close a connection —
//!   the existing close codes (1008 auth, 1001 dead peer, 1002/1003/1009
//!   frame errors) are unchanged.
//! - **Emotion cues are renderer-neutral.** `emotion.tag` carries `kind`
//!   (`emotion | motion | vfx`) and an optional `duration_ms`, plus a
//!   normalized `tag` (raw model-specific pass-through is allowed). No morph
//!   names, `.exp3` paths, blend modes or DSL opcodes cross the wire — each
//!   renderer derives those from card/model metadata. This also fixes the TS
//!   host bug where a motion cue was treated as a facial morph.
//! - **Why JSON / reuse.** MessagePack and UDS are parked (design decision 9):
//!   a second codec would force new bindings for three languages with no
//!   measurement to justify it. Reusing `anima-channel` keeps auth, TLS, the
//!   D-Bus control plane and the specta→TS drift check in one place — the
//!   event lane is simply another typed frame on the same WS connection.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Wire kind of a heartbeat frame's `data.kind` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum HeartbeatKind {
    /// Client heartbeats with kind `ping`; mirrored back as `pong`.
    Ping,
    /// Server reply to a `ping` heartbeat.
    Pong,
}

/// `data` payload of a `transport:connection:heartbeat` frame.
///
/// Client→server heartbeats carry only `kind`; server→client pongs carry
/// `kind`, `message` (the 💛 mirror) and `at` (unix millis). The fields are
/// optional so the one type covers both directions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct HeartbeatData {
    /// `ping` or `pong`.
    pub kind: HeartbeatKind,
    /// Present on server→client pongs only: the 💛 mirror marker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Present on server→client pongs only: unix epoch milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Number)]
    pub at: Option<u64>,
}

/// `data` payload of the `module:authenticate` handshake frame
/// (server-runtime mirror shape).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ModuleAuthData {
    /// The shared gateway auth token.
    pub token: String,
}

/// `data` payload of the `module:authenticated` reply frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct AuthenticatedData {
    /// Always `true` on success; only success is ever sent.
    pub authenticated: bool,
}

/// The `error` object carried by `error` frames and failing `rpc` replies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct RpcErrorObject {
    /// Stable machine-readable code (e.g. `rpc_unknown_method`,
    /// `invalid_token`). Never carries user or handler internals.
    pub code: String,
    /// Human-readable detail. For RPC failures this is a fixed or
    /// sanitized message; never stack data.
    pub message: String,
}

/// `data` payload of a `runtime.ping` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct RuntimePingReply {
    /// Always `true`.
    pub pong: bool,
    /// Server unix epoch seconds at ping time.
    #[specta(type = specta_typescript::Number)]
    pub time: u64,
    /// Seconds since the gateway server started.
    #[serde(rename = "uptimeSeconds")]
    #[specta(type = specta_typescript::Number)]
    pub uptime_seconds: u64,
}

/// `data` payload of a `runtime.status` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct RuntimeStatusReply {
    /// Application name (e.g. `airi-slint`).
    pub app: String,
    /// Crate version the gateway was built from.
    pub version: String,
    /// OS process id of the gateway server.
    pub pid: u32,
    /// Seconds since the gateway server started.
    #[serde(rename = "uptimeSeconds")]
    #[specta(type = specta_typescript::Number)]
    pub uptime_seconds: u64,
    /// Protocol identifier ([`crate::dispatch::PROTOCOL`]).
    pub protocol: String,
}

/// `data` payload of a `core.status` reply (read-only, additive).
///
/// Carries only coarse, secret-free health information. It MUST NOT contain
/// auth tokens, D-Bus tokens, provider configs, API keys, secrets, prompts,
/// secret-revealing paths, or raw memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CoreStatusReply {
    /// Application name (e.g. `airi-daemon`).
    pub app: String,
    /// Crate version the daemon was built from.
    pub version: String,
    /// Whether the core service is available.
    #[serde(rename = "coreAvailable")]
    pub core_available: bool,
    /// Whether the underlying store is available.
    #[serde(rename = "storeAvailable")]
    pub store_available: bool,
    /// Coarse store health (`"ok"` or `"unavailable"`).
    #[serde(rename = "storeHealth")]
    pub store_health: String,
    /// Protocol identifier.
    pub protocol: String,
    /// Coarse count of persisted sessions.
    #[serde(rename = "sessionCount")]
    #[specta(type = specta_typescript::Number)]
    pub session_count: u64,
    /// Coarse count of persisted messages.
    #[serde(rename = "messageCount")]
    #[specta(type = specta_typescript::Number)]
    pub message_count: u64,
}

/// `data` payload of a `providers.list` reply.
///
/// Lists configured LLM providers (metadata only, no secrets). The `apiKey`
/// field is NEVER included in this reply — it is write-only via `providers.set`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersListReply {
    /// List of provider metadata (no secrets).
    pub providers: Vec<ProviderInfo>,
}

/// Provider metadata (no secrets).
///
/// Never carries credential values. `config` is the secret-redacted stored
/// config (`strip_secret_config_keys`): secret-shaped keys are dropped,
/// matching `providers.get_instance` policy — see the W4 options-bag ruling.
/// The doc comment "never contains `config`" is retired by that ruling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    /// Provider identifier (e.g. `openai`, `llama-cpp-local`).
    pub id: String,
    /// Provider kind tag (`openai`, `llama-cpp`, etc.).
    pub kind: String,
    /// Model name (empty string if not configured).
    pub model: String,
    /// Base URL (empty string if using default).
    pub base_url: String,
    /// Whether this provider is active.
    pub enabled: bool,
    /// Unix milliseconds of last update.
    #[specta(type = specta_typescript::Number)]
    pub updated_at: i64,
    /// Instance id, if any (legacy rows project `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    /// Human-readable label, if any (legacy rows project `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Whether this instance is the primary one.
    #[serde(default)]
    pub is_primary: bool,
    /// Secret-redacted stored config. Credential-shaped keys are absent.
    #[serde(default)]
    #[specta(type = specta_typescript::Unknown)]
    pub config: Value,
}
/// `data` payload of a `providers.get_instance` reply (V-01).
///
/// Full metadata for one provider instance. `config` is the secret-redacted
/// stored config (`strip_secret_config_keys`): secret-shaped keys are dropped,
/// never masked, matching `providers.list` policy. `kind` here is the stored
/// row kind, not the registry definition kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInstanceInfo {
    /// Provider identifier (e.g. `openai`).
    pub id: String,
    /// Stored provider kind tag (`open-ai-compatible`, `anthropic`, ...).
    pub kind: String,
    /// Secret-redacted stored config. Secret-shaped keys are absent.
    #[specta(type = specta_typescript::Unknown)]
    pub config: Value,
    /// Whether this instance is enabled.
    pub enabled: bool,
    /// Unix milliseconds of last update.
    #[specta(type = specta_typescript::Number)]
    pub updated_at: i64,
    /// Instance id within the provider (empty string for the legacy row).
    pub instance_id: String,
    /// Human-readable label (empty string when unset).
    pub label: String,
    /// Whether this instance is the primary one for its provider id.
    #[serde(default)]
    pub is_primary: bool,
}

/// `data` payload of a `providers.validate` reply (V-02).
///
/// Secret-free by construction: the reply carries only the verdict, a
/// human-readable `reason`, and `hasCredentials` presence bits. No config
/// value, raw API key, or token ever reaches this struct. Gated like
/// `chat.send`: validation may issue a bounded network probe with the
/// daemon-held credential, so it requires the `allowActions` opt-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersValidateReply {
    /// Whether the effective config validates.
    pub valid: bool,
    /// Human-readable failure reason (empty when valid). Never contains a
    /// credential value; names the missing/invalid field instead.
    pub reason: String,
    /// Whether required credential fields are present (presence only).
    pub has_credentials: bool,
    /// Whether the verdict came from the config-hash cache (no re-probe).
    pub cached: bool,
}

/// One voice in a `providers.voices` reply (V-03).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProviderVoiceInfo {
    /// Voice identifier the TTS call expects.
    pub id: String,
    /// Human-readable voice name.
    pub name: String,
    /// Owning speech provider id.
    pub provider: String,
    /// Short description, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Gender label (`female`/`male`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gender: Option<String>,
    /// Compatible model ids, when the provider scopes voices to models.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compatible_models: Vec<String>,
    /// BCP-47-ish `{code,title}` language tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<ProviderVoiceLanguage>,
}

/// Language tag on a [`ProviderVoiceInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProviderVoiceLanguage {
    /// Language code (e.g. `en-US`).
    pub code: String,
    /// Human-readable language title.
    pub title: String,
}

/// `data` payload of a `providers.voices` reply (V-03).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersVoicesReply {
    /// Speech provider id the voices belong to.
    pub provider: String,
    /// Discovered voices (empty for providers with no daemon-side catalog;
    /// runtime discovery stays client-side there).
    pub voices: Vec<ProviderVoiceInfo>,
}

/// `data` payload of a `providers.capabilities` reply (V-03).
///
/// Static, live-read projection of the daemon's provider definition plus
/// speech catalog rows matching `providerId`. No config, no secret, no
/// network: a client learns what a definition can do without a probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersCapabilitiesReply {
    /// Provider definition id (`openai`, `kokoro-local`, ...).
    pub provider_id: String,
    /// Registry label, when the daemon knows this definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Category: `chat`, `speech`, `transcription`, ... (first match wins).
    pub category: String,
    /// Capability tasks (`chat`, `text-to-speech`, ...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<String>,
    /// Whether the provider can serve chat via a wired daemon client.
    #[serde(default)]
    pub chat: bool,
    /// Whether streaming (SSE) responses are supported.
    #[serde(default)]
    pub streaming: bool,
    /// Whether the wire accepts a `tools` parameter.
    #[serde(default)]
    pub tools: bool,
    /// Whether a models list endpoint exists.
    #[serde(default)]
    pub models_endpoint: bool,
    /// Whether `speech.synthesize` admits this provider id today.
    #[serde(default)]
    pub speech_synthesize: bool,
    /// Whether an API key is required (LLM credential schema / speech def).
    #[serde(default)]
    pub requires_api_key: bool,
    /// Default base URL from the definition, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Default model id from the definition, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
}

/// `data` payload of a `providers.load_model` reply (V-04).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersLoadModelReply {
    /// Composite `providerId:instanceId` (or bare provider id) that loaded.
    pub provider_id: String,
    /// Whether the daemon owns a live local-engine handle for this instance.
    pub loaded: bool,
    /// Honest note: client-side adapters (`loaded: false`) stay on-device.
    pub note: String,
}

/// `data` payload of a `providers.catalog` reply (V-08).
///
/// Curated free-AI catalog bundled into the daemon (`include_str!`).
/// R-019 merge: the daemon owns this catalog; clients keep their bundled
/// copy as fallback and merge by `platform`/`modelId`. `counts` and the
/// per-section arrays mirror the bundled JSON shape verbatim (opaque
/// `Value` passthrough, so a catalog refresh needs no wire change).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersCatalogReply {
    /// Catalog version string (e.g. `2026.11.07.3db98c`).
    pub version: String,
    /// Generation timestamp from the bundled catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<String>,
    /// Tier label (`monthly`, ...), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// Section counts object, verbatim.
    #[specta(type = specta_typescript::Unknown)]
    pub counts: Value,
    /// Platform rows, verbatim.
    #[specta(type = specta_typescript::Unknown)]
    pub platforms: Value,
    /// Model rows, verbatim.
    #[specta(type = specta_typescript::Unknown)]
    pub models: Value,
    /// Quirk rows, verbatim.
    #[specta(type = specta_typescript::Unknown)]
    pub quirks: Value,
    /// Embedding rows, verbatim (empty array when absent).
    #[specta(type = specta_typescript::Unknown)]
    pub embeddings: Value,
    /// Transcription model rows, verbatim (empty array when absent).
    #[specta(type = specta_typescript::Unknown)]
    pub transcription_models: Value,
    /// Video model rows, verbatim (empty array when absent).
    #[specta(type = specta_typescript::Unknown)]
    pub video_models: Value,
    /// Search engine rows, verbatim (empty array when absent).
    #[specta(type = specta_typescript::Unknown)]
    pub search_engines: Value,
    /// Decision model rows, verbatim (empty array when absent).
    #[specta(type = specta_typescript::Unknown)]
    pub decision_models: Value,
}

/// `data` payload of a `providers.registry` reply (V-08).
///
/// Live projection of the daemon's static LLM [`crate::PROVIDER_DEFS`]-mirror
/// is intentionally NOT modelled here as typed defs; instead the reply carries
/// the merged metadata verbatim as `Value` so the TS registry merge (R-019:
/// daemon owns curated rows, client keeps local-engine entries) never needs a
/// wire change when a definition is added. Struct shape stays typed at the
/// envelope (`version`/`providers`) for forward compatibility.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersRegistryReply {
    /// Registry schema version (bumped on envelope changes only).
    pub version: u32,
    /// One entry per daemon-known LLM definition, plus speech/transcription
    /// catalog rows. Each entry is `{id,label,kind,baseUrl,compat,...}` JSON.
    #[specta(type = specta_typescript::Unknown)]
    pub providers: Value,
}

/// Model metadata returned by a provider's model listing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelInfo {
    /// Model identifier (e.g. `gpt-4o`).
    pub id: String,
    /// Owning organization, if reported by the provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
    /// Human-readable name (TS `ModelInfo.name`), when the upstream reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Description, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Capability tags (e.g. `vision`, `tools`), when known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// Context window length in tokens, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Number)]
    pub context_length: Option<i64>,
}

/// `data` payload of a `providers.models` request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersModelsRequest {
    /// Optional provider id filter; omitted or unknown ids fail closed with `provider not found`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// Optional registry definition id (`openai`, ...) for unsaved-config
    /// discovery. Takes precedence over the stored-row lookup when both are
    /// present; unknown definitions fail with a remedy naming the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition_id: Option<String>,
    /// Optional unsaved config (may carry `apiKey`/`baseUrl`/`model`).
    /// Secrets are used for discovery only and never echoed in the reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Unknown)]
    pub config: Option<Value>,
}

/// `data` payload of a `providers.models` reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersModelsReply {
    /// Provider identifier the models belong to.
    pub provider_id: String,
    /// Available models.
    pub models: Vec<ProviderModelInfo>,
}

/// `data` payload of a `settings.get` reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingsGetReply {
    /// Settings section name.
    pub section: String,
    /// Settings data as JSON string.
    pub settings: String,
}

/// `data` payload of a `settings.set` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SettingsSetReply {
    /// Whether the save succeeded.
    pub ok: bool,
}

/// `data` payload of a `discord.status` reply.
///
/// Lifecycle state plus a readiness bit only. No bot token or config echo:
/// the `MT...` credential is not matched by the audit redactor, so it must
/// never appear on this wire at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiscordStatusReply {
    /// Whether the daemon-local Discord lifecycle is started.
    pub running: bool,
    /// Whether a non-empty bot token is stored, without revealing its value.
    pub has_token: bool,
}

/// `data` payload of a `capabilities.get` reply.
///
/// Model-capability discovery: readiness bits and bounded vocabulary counts
/// only. The daemon reads uploaded model bytes and reports what it can drive;
/// no file paths, prompts, raw config, tokens or other secret material ever
/// cross the gateway wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CapabilitiesReply {
    /// Whether expression vocabulary discovery is available.
    pub has_expressions: bool,
    /// Whether motion vocabulary discovery is available.
    pub has_motions: bool,
    /// Discovered expression tags, after the size cap.
    #[specta(type = specta_typescript::Number)]
    pub expression_count: u32,
    /// Discovered motion tags, after the size cap.
    #[specta(type = specta_typescript::Number)]
    pub motion_count: u32,
    /// Maximum vocabulary entries the daemon will report per kind.
    #[specta(type = specta_typescript::Number)]
    pub vocab_limit: u32,
    /// Whether either vocabulary was truncated to `vocab_limit`.
    pub truncated: bool,
}

/// `data` payload of a `vault.status` reply.
///
/// Vault statistics (counts and byte sizes only, no secret material).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatusReply {
    /// Whether the vault is available.
    pub available: bool,
    /// Vault statistics.
    pub stats: Option<VaultStatsData>,
}

/// Request payload for `vault.archive.collect`.
///
/// `domains` accepts `characters`, `chats`, `memory` and `backgrounds`.
/// `providers` is rejected: provider configuration contains API credentials
/// and must never cross the gateway wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VaultArchiveCollectRequest {
    /// Data domains to include in the archive.
    pub domains: Vec<String>,
}

/// Reply payload for `vault.archive.collect`.
///
/// The archive is a base64-encoded ZIP. The daemon refuses to include the
/// providers domain, so no credentials are present in `archive`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VaultArchiveReply {
    /// Base64-encoded stored ZIP archive.
    pub archive: String,
    /// Decoded archive byte size.
    #[specta(type = specta_typescript::Number)]
    pub bytes: u64,
    /// Data domains actually included (`characters|chats|memory|backgrounds`).
    pub domains: Vec<String>,
}

/// Request payload for `vault.archive.inspect` and `vault.archive.apply`.
///
/// The archive is a base64-encoded ZIP previously returned by
/// `vault.archive.collect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VaultArchiveRequest {
    /// Base64-encoded vault archive.
    pub archive: String,
}

/// Reply payload for `vault.archive.inspect` (metadata only, never contents).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VaultArchiveInspectReply {
    /// Format marker (`airi-vault`).
    pub format: String,
    /// Format version.
    pub version: u8,
    /// Archive creation time in epoch milliseconds, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Number)]
    pub created_at: Option<i64>,
    /// Whether the archive advertises provider credentials.
    ///
    /// Such archives are rejected by `vault.archive.apply`; the flag exists so
    /// callers can explain the rejection without receiving the credentials.
    pub includes_secrets: bool,
    /// Per-domain counts and byte sizes (no payload bytes).
    #[specta(type = Vec<specta_typescript::Unknown>)]
    pub domains: Vec<Value>,
    /// Session count inside the archive.
    #[specta(type = specta_typescript::Number)]
    pub session_count: u64,
    /// Message count inside the archive.
    #[specta(type = specta_typescript::Number)]
    pub message_count: u64,
    /// Companion names found in the archive.
    pub companion_names: Vec<String>,
}

/// Reply payload for `vault.archive.apply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VaultArchiveApplyReply {
    /// Sessions inserted.
    #[specta(type = specta_typescript::Number)]
    pub sessions_inserted: u64,
    /// Sessions skipped because the id already exists.
    #[specta(type = specta_typescript::Number)]
    pub sessions_skipped: u64,
    /// Messages inserted.
    #[specta(type = specta_typescript::Number)]
    pub messages_inserted: u64,
    /// Messages skipped because the id already exists.
    #[specta(type = specta_typescript::Number)]
    pub messages_skipped: u64,
    /// Summaries inserted.
    #[specta(type = specta_typescript::Number)]
    pub summaries_inserted: u64,
    /// Journal entries inserted.
    #[specta(type = specta_typescript::Number)]
    pub journal_entries_inserted: u64,
    /// Domains applied (`chats`, `memory`).
    pub applied: Vec<String>,
    /// Domains present but intentionally not applied.
    pub not_applied: Vec<String>,
}

/// Request payload for `sessions.media.scrub`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SessionMediaScrubRequest {
    /// Write a pre-scrub vault archive before rewriting messages.
    pub create_backup: bool,
}

/// Reply payload for `sessions.media.scrub`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SessionMediaScrubReply {
    /// Inline images found and extracted.
    #[specta(type = specta_typescript::Number)]
    pub images_found: u64,
    /// Total decoded bytes written to the local backgrounds store.
    #[specta(type = specta_typescript::Number)]
    pub bytes_extracted: u64,
    /// Sessions that contained at least one extracted image.
    #[specta(type = specta_typescript::Number)]
    pub sessions_scanned: u64,
    /// Local path of the pre-scrub backup, when one was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
}

/// A bounded media attachment carried by a `chat.send` request.
///
/// The payload is base64 so it fits the JSON wire frame. The daemon validates
/// the MIME type and decoded byte size before persisting the descriptor in the
/// user message metadata; this slice stores it but does not forward it to an
/// inference provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentDescriptor {
    /// MIME type of the decoded payload (allowlisted by the daemon).
    pub mime_type: String,
    /// Base64-encoded payload bytes.
    pub data: String,
    /// Original file name, when the client has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// Source URL, when the client captured the attachment from one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Deserialize `attachments`, treating an explicit `null` the same as omission.
fn deserialize_attachments<'de, D>(deserializer: D) -> Result<Vec<AttachmentDescriptor>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<Vec<AttachmentDescriptor>>::deserialize(deserializer)?.unwrap_or_default())
}

/// Ordered persona sections for a `chat.send` turn, mirroring the TS
/// `buildSystemPrompt` composition (`airi-card.ts`).
///
/// Every field is optional and omitted when absent, so a client can send only
/// the sections it has. `deny_unknown_fields` makes prompt injection by extra
/// keys fail at the wire boundary: the daemon owns `system`, `a2ui` and all
/// grounding/A2UI instruction text, and only these declared sections cross.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonaPrompt {
    /// Character card's own system prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// Nickname, emitted as the `Nickname: …` prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    /// Character description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Personality description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personality: Option<String>,
    /// Scenario (the dating-sim storyline disables this in TS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<String>,
    /// Greeting/dialog starters, emitted as `- …` bullets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greetings: Option<Vec<String>>,
    /// Acting directives (`modelExpression`, `speechExpression`, …) in order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acting_directives: Option<Vec<String>>,
    /// Artistry widget-spawning instruction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artistry_instruction: Option<String>,
    /// Text-journal widget instruction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_journal_instruction: Option<String>,
    /// Sandbox workstation instruction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_instruction: Option<String>,
    /// Dating-sim customized premise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dating_sim_premise: Option<String>,
    /// Dating-sim character appearance for this story.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dating_sim_appearances: Option<String>,
    /// Dating-sim setting/location for this encounter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dating_sim_scene: Option<String>,
}

impl PersonaPrompt {
    /// Join the declared sections with `\n`, skipping empty ones, in the same
    /// fixed order as the TS `buildSystemPrompt`. Nicknames get their prefix
    /// and greetings their bullet header here so the wire stays section-shaped.
    pub fn join(&self) -> String {
        let mut sections: Vec<String> = Vec::new();
        push_section(&mut sections, self.system_prompt.as_deref());
        if let Some(nickname) = self.nickname.as_deref().filter(|s| !s.is_empty()) {
            sections.push(format!("Nickname: {nickname}"));
        }
        push_section(&mut sections, self.description.as_deref());
        push_section(&mut sections, self.personality.as_deref());
        push_section(&mut sections, self.scenario.as_deref());
        // TS emits the section whenever the vector is non-empty and does not
        // filter individual entries, so an empty entry becomes a `- ` bullet.
        if let Some(greetings) = self.greetings.as_ref().filter(|g| !g.is_empty()) {
            let bullets = greetings
                .iter()
                .map(|g| format!("- {g}"))
                .collect::<Vec<_>>()
                .join("\n");
            sections.push(format!("Greetings / Dialog Starters:\n{bullets}"));
        }
        if let Some(directives) = &self.acting_directives {
            for directive in directives.iter().filter(|d| !d.is_empty()) {
                sections.push(directive.clone());
            }
        }
        push_section(&mut sections, self.artistry_instruction.as_deref());
        push_section(&mut sections, self.text_journal_instruction.as_deref());
        push_section(&mut sections, self.sandbox_instruction.as_deref());
        // Dating-sim sections carry the exact TS buildSystemPrompt prefixes.
        if let Some(premise) = self.dating_sim_premise.as_deref().filter(|s| !s.is_empty()) {
            sections.push(format!("The user wants to customize or tweak the premise of this encounter, please adjust to the text below: {premise}"));
        }
        if let Some(appearances) = self
            .dating_sim_appearances
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            sections.push(format!("This is what your appearance is for this story. Try to make it work with your known appearance; you're free to modify or adjust as needed: {appearances}"));
        }
        if let Some(scene) = self.dating_sim_scene.as_deref().filter(|s| !s.is_empty()) {
            sections.push(format!(
                "The setting and location for this encounter is: {scene}"
            ));
        }
        sections.join("\n")
    }
}

fn push_section(sections: &mut Vec<String>, section: Option<&str>) {
    if let Some(section) = section.filter(|s| !s.is_empty()) {
        sections.push(section.to_string());
    }
}

/// Request payload for `chat.send`.
///
/// Unknown top-level keys stay ignored (clients historically send selection
/// hints the daemon deliberately drops); the gateway rejects daemon-owned
/// prompt keys explicitly, while [`PersonaPrompt`] denies nested injection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatSendRequest {
    /// Session id (created on demand when empty/unknown).
    pub session_id: String,
    /// User message content.
    pub content: String,
    /// Whether the caller can render Flutter GenUI surfaces.
    ///
    /// Defaults to `false` so older clients keep plain-text turns.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gen_ui: bool,
    /// Ordered character-persona sections supplied by the client. The daemon
    /// still owns the A2UI and grounding suffixes; this is additive and
    /// absent on legacy requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<PersonaPrompt>,
    /// Bounded media attachments persisted with the user turn.
    ///
    /// Defaults to empty and is omitted when empty so the legacy text-only
    /// request stays byte-identical on the wire.
    #[serde(
        default,
        deserialize_with = "deserialize_attachments",
        skip_serializing_if = "Vec::is_empty"
    )]
    #[specta(type = Vec<AttachmentDescriptor>)]
    pub attachments: Vec<AttachmentDescriptor>,
    /// Opt this turn into the daemon's bounded tool-call loop.
    ///
    /// Defaults to `false` (absent or explicit `false`) so legacy clients keep
    /// plain text-only turns; only a request that sets `true` advertises the
    /// daemon's enabled MCP tools and runs tool calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools_enabled: Option<bool>,
    /// Run this turn without persisting a user message.
    ///
    /// Defaults to `false` so legacy requests keep the user-row insert.
    /// When `true`, the gateway accepts empty `content` and the core skips
    /// the user-turn insert; persona, grounding, and events are unchanged,
    /// so the turn re-triggers generation over existing history.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trigger_only: bool,
    /// Client-supplied scene hint for this turn: the renderer's current
    /// scene text (`Current Scene: …`), computed locally because the daemon
    /// owns no background store. The daemon renders it verbatim as a
    /// grounding block after datetime; absent/empty keeps the legacy turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_hint: Option<String>,
}

/// Reply payload for `providers.dispose_instance` (V-04).
///
/// Success means the daemon-held handle for the instance was released:
/// `disposed: true` when a daemon-owned handle existed (the Kokoro
/// synthesizer per-call build), `false` when there was nothing daemon-held
/// to release (client-side adapters dispose in the renderer; remote
/// providers hold no handle). Mirrors [`ProvidersLoadModelReply`] minus
/// the `loaded` field, which belongs to load semantics only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersDisposeReply {
    /// Composite `providerId:instanceId` (or bare provider id) disposed.
    pub provider_id: String,
    /// Whether a daemon-held handle was actually released.
    pub disposed: bool,
    /// Honest note: client-side adapters (`disposed: false`) stay on-device.
    pub note: String,
}

/// Reply payload for `chat.send` (initial ack; deltas stream as events).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatSendReply {
    /// Effective session id.
    pub session_id: String,
    /// Assistant message id for the turn.
    pub message_id: String,
    /// Whether the turn was accepted.
    pub accepted: bool,
}

/// Request payload for `llm.complete`: a bounded one-shot completion with
/// caller-supplied messages. No session, persona, grounding, tools, or
/// persistence. Provider/model are optional hints resolved daemon-side
/// against stored provider rows + the static registry; client-supplied
/// credentials (`apiKey`/`baseUrl` and twins) are rejected by the gateway.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LlmCompleteRequest {
    /// Optional provider id hint; absent = daemon chat-provider selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// Optional model hint; absent = selection/row default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Caller messages (roles `system`/`user`/`assistant`), ≤64, ≤256 KiB total.
    pub messages: Vec<LlmCompleteMessage>,
    /// Optional JSON Schema object (structured mode), object only, ≤16 KiB serialized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Unknown)]
    pub schema: Option<Value>,
    /// `text` (default) or `json`; `json` implies prompt+parse structured mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_format: Option<String>,
    /// Sample temperature; daemon clamps to 0..2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Max output tokens; daemon defaults 1024, clamps ≤8192.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Number)]
    pub max_tokens: Option<u64>,
    /// Overall timeout ms; daemon defaults 30s, clamps ≤120s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Number)]
    pub timeout_ms: Option<u64>,
}

/// One caller-supplied message for `llm.complete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LlmCompleteMessage {
    /// Role: `system` | `user` | `assistant`.
    pub role: String,
    /// Message content.
    pub content: String,
}

/// Reply payload for `llm.complete`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LlmCompleteReply {
    /// Raw completion text, capped at 256 KiB by the daemon.
    pub text: String,
    /// Parsed JSON value, present iff `responseFormat` was `json` and parsing succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Unknown)]
    pub json: Option<Value>,
    /// Provider finish reason (`stop`, `length`, ...), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    /// Resolved provider id echo (non-secret).
    pub provider_id: String,
    /// Resolved model echo (non-secret).
    pub model: String,
}

/// Request payload for `vision.describe`: a bounded one-shot image
/// description over a daemon-resolved provider. No session, persona,
/// grounding, tools, or persistence. The image is forwarded as a content
/// part to a cloud provider selected daemon-side (stored rows + registry);
/// client-supplied credentials (`apiKey`/`baseUrl` and twins) are rejected
/// by the gateway. The local `llama-cpp-local` engine has no vision input
/// and always errors scrubbed for image requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisionDescribeRequest {
    /// Optional provider id hint; absent = daemon chat-provider selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// Optional model hint; absent = selection/row default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Base64-encoded image bytes (no data-URL prefix), ≤384 KiB decoded total.
    pub image_b64: String,
    /// Image media type; allowlisted (`image/png`, `image/jpeg`, `image/webp`, `image/gif`).
    pub mime_type: String,
    /// Optional description instruction, ≤2 KiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Overall timeout ms; daemon defaults 30s, clamps ≤120s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Number)]
    pub timeout_ms: Option<u64>,
}

/// Reply payload for `vision.describe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisionDescribeReply {
    /// Image caption, capped at 4 KiB by the daemon.
    pub caption: String,
    /// Provider finish reason (`stop`, `length`, ...), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    /// Resolved provider id echo (non-secret).
    pub provider_id: String,
    /// Resolved model echo (non-secret).
    pub model: String,
}

/// Request payload for `dating_sim.generate_narrative`: a bounded one-shot
/// narrative generation over a caller-supplied context. Provider/model are
/// daemon-resolved (chat-provider selection like `chat.send`); client-supplied
/// credentials are rejected by the gateway. The prompt template lives
/// daemon-side in `anima-core`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DatingSimGenerateNarrativeRequest {
    /// Optional character id hint (routing/logging only; no persistence).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character_id: Option<String>,
    /// Optional universe id hint (routing/logging only; no persistence).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe_id: Option<String>,
    /// Conversation context fed into the daemon prompt template (required, ≤8 KiB).
    pub context: String,
    /// Optional mood metric (0..=100 preferred); daemon only interpolates finite values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mood: Option<f64>,
    /// Optional intimacy metric (0..=100 preferred); daemon only interpolates finite values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intimacy: Option<f64>,
}

/// Reply payload for `dating_sim.generate_narrative`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DatingSimGenerateNarrativeReply {
    /// Scene subtitle / character dialogue for this turn (≤4 KiB).
    pub subtitle: String,
    /// Player choice texts (1..=4, each ≤512 B).
    pub choices: Vec<String>,
    /// Resolved provider id echo (non-secret).
    pub provider_id: String,
    /// Resolved model echo (non-secret).
    pub model: String,
}

/// Stream cursor for daemon-authoritative gap detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StreamCursor {
    /// Epoch; increments on server restart / session reset.
    #[specta(type = specta_typescript::Number)]
    pub epoch: u64,
    /// Strictly monotonic seq within an epoch.
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
}

/// A streamed chat delta (transport-level, distinct from token.delta event).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatDelta {
    /// Session id.
    pub session_id: String,
    /// Assistant message id.
    pub message_id: String,
    /// Delta text.
    pub delta: String,
    /// Zero-based token index.
    #[specta(type = specta_typescript::Number)]
    pub index: u64,
    /// True on final.
    #[serde(rename = "final")]
    pub final_: bool,
    /// Optional stream cursor (daemon-authoritative).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<StreamCursor>,
}

/// Request payload for `chat.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatCancelRequest {
    /// Session id.
    ///
    /// Canonical wire spelling is `sessionId` (camelCase struct rename);
    /// `session_id` is accepted as a one-release alias for the shipped
    /// Flutter `cancelChat` wrapper, which sends snake_case.
    #[serde(alias = "session_id")]
    pub session_id: String,
    /// Request/turn id (optional correlation).
    pub request_id: Option<String>,
}

/// Reply payload for `chat.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatCancelReply {
    /// Whether a generation was cancelled.
    pub cancelled: bool,
}

/// A stored chat message surfaced to thin clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    /// Message id.
    pub id: String,
    /// Session id.
    pub session_id: String,
    /// Role.
    pub role: String,
    /// Content.
    pub content: String,
    /// Created timestamp (ms).
    #[specta(type = specta_typescript::Number)]
    pub created_at: i64,
    #[specta(type = specta_typescript::Unknown)]
    /// Metadata JSON.
    pub metadata: Value,
    /// Optional stream cursor (daemon-authoritative).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<StreamCursor>,
}

/// A short-term-memory daily summary surfaced to thin clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct StmmSummary {
    /// Summary id.
    pub id: String,
    /// Day key.
    pub day: String,
    /// Body.
    pub content: String,
    /// Source session ids.
    pub source_session_ids: Vec<String>,
    /// Token estimate.
    #[specta(type = specta_typescript::Number)]
    pub token_estimate: i64,
    /// Created timestamp.
    #[specta(type = specta_typescript::Number)]
    pub created_at: i64,
    /// Owning character id (R-047); omitted for legacy/global rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character_id: Option<String>,
    /// Owning universe id (R-047); omitted for legacy/global rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe_id: Option<String>,
}

/// A stored journal entry surfaced to thin clients.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct JournalEntry {
    /// Entry id.
    pub id: String,
    /// Entry kind.
    pub kind: String,
    /// Entry body.
    pub content: String,
    /// Embedding.
    pub embedding: Option<Vec<f32>>,
    /// Created timestamp.
    #[specta(type = specta_typescript::Number)]
    pub created_at: i64,
    /// Updated timestamp.
    #[specta(type = specta_typescript::Number)]
    pub updated_at: i64,
}

/// Opaque dating-sim state reply (state stays JSON-opaque).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct DatingSimStateReply {
    /// JSON-encoded state blob.
    pub state_json: String,
}

/// A stored echo chip surfaced to thin clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct EchoChip {
    /// Chip id.
    pub id: String,
    /// Character id.
    pub character_id: String,
    /// Chip JSON payload.
    pub chip_json: String,
}

/// A stored chat session surfaced to thin clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SessionInfo {
    /// Session id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Created timestamp.
    #[specta(type = specta_typescript::Number)]
    pub created_at: i64,
    /// Updated timestamp.
    #[specta(type = specta_typescript::Number)]
    pub updated_at: i64,
    #[specta(type = specta_typescript::Unknown)]
    /// Metadata JSON.
    pub metadata: Value,
}

/// A minimal character-card reference surfaced to thin clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CardInfo {
    /// Card id.
    pub id: String,
    /// Card name.
    pub name: String,
}

/// Reply of `cards.list`: full list of available cards (id + name).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CardListReply {
    /// Cards available locally.
    pub cards: Vec<CardInfo>,
    /// Whether the list was truncated.
    pub truncated: bool,
    /// Keyset cursor of the last row, present on any non-empty page.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Unknown)]
    pub cursor: Option<Value>,
}

/// Reply of `cards.get`: full-fidelity card document (opaque JSON).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct CardGetReply {
    /// Card document, if found.
    #[specta(type = specta_typescript::Unknown)]
    pub card: Option<Value>,
}

/// Request of `cards.import`: import a card from JSON or base64 PNG.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CardImportRequest {
    /// Card document (optional when importing from PNG).
    #[specta(type = specta_typescript::Unknown)]
    pub card: Option<Value>,
    /// Base64-encoded PNG with embedded card (optional).
    pub png_base64: Option<String>,
}

/// Reply of `cards.import`: id, name, whether renamed for uniqueness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CardImportReply {
    /// Imported card id.
    pub id: String,
    /// Imported card name.
    pub name: String,
    /// Whether the name was renamed to avoid a collision.
    pub renamed: bool,
}

/// Request of `cards.create`: create a new card from a document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct CardCreateRequest {
    /// Card name.
    pub name: String,
    /// Card document.
    #[specta(type = specta_typescript::Unknown)]
    pub document: Value,
}

/// Reply of `cards.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CardCreateReply {
    /// Created card id.
    pub id: String,
    /// Created card name.
    pub name: String,
}

/// Request of `cards.update`: update an existing card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CardUpdateRequest {
    /// Card id.
    pub id: String,
    /// New name (optional).
    pub name: Option<String>,
    /// New document.
    #[specta(type = specta_typescript::Unknown)]
    pub document: Value,
}

/// Reply of `cards.update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CardUpdateReply {
    /// Whether the update succeeded.
    pub updated: bool,
}

/// Request of `cards.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CardDeleteRequest {
    /// Card id.
    pub id: String,
}

/// Reply of `cards.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CardDeleteReply {
    /// Whether the deletion succeeded.
    pub deleted: bool,
}

/// Format of a catalog asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "kebab-case")]
pub enum CatalogFormat {
    /// VRM model.
    Vrm,
    /// Live2D zip archive.
    Live2dZip,
    /// Live2D directory.
    Live2dDirectory,
    /// Spine zip archive.
    SpineZip,
    /// PMX zip archive.
    PmxZip,
    /// PMX directory.
    PmxDirectory,
    /// PMD model.
    Pmd,
}

/// Descriptor of a catalog entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDescriptor {
    /// Stable catalog identifier.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Format of the catalog entry.
    pub format: CatalogFormat,
    /// Source of the entry.
    pub source: String,
    /// File path.
    pub file: String,
    /// URL.
    pub url: String,
    /// Preview image URL, when the entry carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_image: Option<String>,
    /// Tags assigned to the entry, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    /// Groups the entry belongs to, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<String>>,
    /// Whether the entry is marked NSFW, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nsfw: Option<bool>,
    /// External catalog identifier, when the entry came from one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_catalog_id: Option<String>,
    /// Expression capabilities (`ModelCapabilityItem` rows) as verbatim JSON, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Vec<specta_typescript::Unknown>>)]
    pub expression_capabilities: Option<Vec<Value>>,
    /// Motion capabilities (`ModelCapabilityItem` rows) as verbatim JSON, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Vec<specta_typescript::Unknown>>)]
    pub motion_capabilities: Option<Vec<Value>>,
    /// Outfits (`AiriOutfit` rows) as verbatim JSON, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Vec<specta_typescript::Unknown>>)]
    pub outfits: Option<Vec<Value>>,
    /// VFX mappings as verbatim JSON, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Unknown)]
    pub vfx_mappings: Option<Value>,
}

/// Reply of `display-model.list`.
///
/// Merge precedence (R-019): the daemon catalog wins on id conflict,
/// client presets fill gaps; IndexedDB binaries never cross the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DisplayModelListReply {
    /// All catalog descriptors known to the daemon.
    pub models: Vec<CatalogDescriptor>,
}

/// Request of `gaming.ping`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GamingPingRequest {
    /// Host to probe (name or IP).
    pub host: String,
    /// TCP port to probe.
    pub port: u16,
}

/// Reply of `gaming.ping`: a single TCP connect probe result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GamingPingReply {
    /// Whether the TCP connect succeeded within the probe timeout.
    pub reachable: bool,
    /// Round-trip latency in milliseconds; `null` when unreachable.
    #[specta(type = specta_typescript::Number)]
    pub latency_ms: Option<u64>,
}

/// Request of `control_strip.dispatch`: apply one control-strip action's
/// daemon-owned effect. `visible`, when present, sets the requested
/// visibility explicitly; when absent the daemon toggles the current value.
/// Only `stage` and `caption` carry a daemon-owned effect today; any other
/// action id is rejected with a typed error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ControlStripDispatchRequest {
    /// Control-strip button id (`stage`, `caption`).
    pub action: String,
    /// Explicit visibility target; `None` toggles the persisted value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
}

/// Reply of `control_strip.dispatch`: the persisted visibility now in
/// effect for the dispatched action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ControlStripDispatchReply {
    /// Dispatched button id, echoed back.
    pub action: String,
    /// Persisted visibility after the dispatch.
    pub visible: bool,
}

/// Sticker descriptor returned by `stickers.list` / `stickers.put`
/// (metadata only; bytes cross the wire as base64 on `stickers.get`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StickerInfo {
    /// Sticker id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Byte length of the stored payload.
    #[specta(type = specta_typescript::Number)]
    pub size: u64,
    /// Created timestamp (ms).
    #[specta(type = specta_typescript::Number)]
    pub created_at: i64,
    /// Updated timestamp (ms).
    #[specta(type = specta_typescript::Number)]
    pub updated_at: i64,
    /// Optional display label; mirrors the TS `StickerMetadata.label`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Owning character id, when the sticker is bound to a character.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character_id: Option<String>,
    /// MIME type of the stored payload (e.g. `image/png`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

/// Reply of `stickers.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StickerListReply {
    /// All stickers, newest first.
    pub stickers: Vec<StickerInfo>,
}

/// Request of `stickers.put`. Base64 at the boundary only; the daemon
/// decodes and owns the bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StickerPutRequest {
    /// Sticker id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Standard base64 payload.
    pub data_b64: String,
    /// Optional display label; defaults to `name` when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Owning character id, when the sticker is bound to a character.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character_id: Option<String>,
    /// MIME type of the payload (e.g. `image/png`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

/// Reply of `stickers.put`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StickerPutReply {
    /// Whether the write succeeded.
    pub ok: bool,
    /// The stored sticker descriptor.
    pub sticker: StickerInfo,
}

/// Request of `stickers.get` / `stickers.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StickerRequest {
    /// Sticker id.
    pub id: String,
}

/// Reply of `stickers.get`: base64 payload at the boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StickerGetReply {
    /// Sticker id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Standard base64 payload.
    pub data_b64: String,
}

/// Reply of `stickers.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StickerDeleteReply {
    /// Whether a row was removed.
    pub deleted: bool,
}

/// Reply of `cards.metadata` and `cards.metadata.set`.
///
/// Local, daemon-owned flags for one card. No user identity, social graph,
/// hosted community count, or secret material crosses the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CardMetadataReply {
    /// Stable card identifier.
    pub id: String,
    /// Whether the local user has liked this card.
    pub liked: bool,
    /// Whether the local user has bookmarked this card.
    pub bookmarked: bool,
}

/// Request of `cards.metadata.set`.
///
/// Both flags are explicit booleans: a read-modify-write on the client must
/// never turn a stale toggle into an unintended flip on the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CardMetadataSetRequest {
    /// Stable card identifier.
    pub id: String,
    /// Desired liked state.
    pub liked: bool,
    /// Desired bookmarked state.
    pub bookmarked: bool,
}

/// Reply payload for `sessions.export`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SessionExportReply {
    /// JSONL export.
    pub jsonl: String,
}

/// Request payload for `sessions.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SessionDeleteRequest {
    /// Session id to delete.
    pub session_id: String,
}

/// Reply payload for `sessions.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SessionDeleteReply {
    /// Whether the session was deleted.
    pub deleted: bool,
}

/// Wire-level status of a `sessions.import` reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum SessionImportStatus {
    /// Snapshot applied (new session or newer revision).
    Applied,
    /// Local session already has the same revision and content.
    Duplicate,
    /// Incoming revision is older than the local session.
    Older,
    /// Same revision but divergent content; local stays canonical.
    Conflict,
}

/// Outcome of applying a `sessions.import` snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SessionImportReply {
    /// Outcome classification.
    pub status: SessionImportStatus,
    /// Revision (`sessions.updated_at`, ms) stored after the import.
    #[specta(type = specta_typescript::Number)]
    pub revision: i64,
}

/// Request payload for `sessions.create`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SessionCreateRequest {
    /// Session title; defaults to "New chat" when absent or blank.
    #[serde(default)]
    pub title: Option<String>,
    /// Character the session belongs to; stamped as `characterId` in metadata.
    #[serde(default, alias = "character_id")]
    pub character_id: Option<String>,
    /// Universe the session belongs to; stamped as `universeId` in metadata.
    #[serde(default, alias = "universe_id")]
    pub universe_id: Option<String>,
    /// Extra session metadata object, merged under the stamps above.
    #[serde(default)]
    #[specta(type = specta_typescript::Unknown)]
    pub metadata: Option<Value>,
}

/// Reply payload for `sessions.create`: the new session id plus its row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SessionCreateReply {
    /// New session id.
    pub session_id: String,
    /// Session title.
    pub title: String,
    /// Created timestamp (ms).
    #[specta(type = specta_typescript::Number)]
    pub created_at: i64,
    /// Updated timestamp (ms).
    #[specta(type = specta_typescript::Number)]
    pub updated_at: i64,
    /// Stored metadata object (includes character/universe stamps).
    #[specta(type = specta_typescript::Unknown)]
    pub metadata: Value,
}

/// Vault statistics data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatsData {
    /// Chat domain statistics.
    pub chats: DomainStatsData,
    /// Memory domain statistics.
    pub memory: MemoryStatsData,
    /// Provider domain statistics.
    pub providers: ProviderStatsData,
    /// Character domain statistics.
    pub characters: CharacterStatsData,
}

/// Chat domain statistics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DomainStatsData {
    /// Number of sessions.
    pub sessions: u32,
    /// Number of messages.
    pub messages: u32,
    /// Total bytes.
    pub bytes: u32,
}

/// Memory domain statistics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryStatsData {
    /// Number of summaries.
    pub summaries: u32,
    /// Number of journal entries.
    pub journal_entries: u32,
    /// Total bytes.
    pub bytes: u32,
}

/// Provider domain statistics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatsData {
    /// Number of providers.
    pub count: u32,
    /// Total bytes.
    pub bytes: u32,
}

/// Character domain statistics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CharacterStatsData {
    /// Number of characters.
    pub count: u32,
    /// Total bytes.
    pub bytes: u32,
}

/// `data` payload of a `gateway.config` reply.
///
/// Never includes the auth token — the token stays server-side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct GatewayConfigReply {
    /// Hostname or address the gateway is bound to.
    pub hostname: String,
    /// Port the gateway is listening on.
    pub port: u16,
}

/// `data` payload of a `gateway.auth` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct GatewayAuthReply {
    /// Always `true` (only authenticated sessions can ask).
    pub authenticated: bool,
    /// Session start time, unix epoch milliseconds.
    #[serde(rename = "sessionStartedMs")]
    #[specta(type = specta_typescript::Number)]
    pub session_started_ms: u64,
}

/// Stable topic name carried by a server-initiated `event` frame.
///
/// The dotted wire names are fixed in protocol version 1; adding a variant is
/// additive. Subscribe/unsubscribe RPC actions send these strings verbatim.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, specta::Type,
)]
pub enum EventTopic {
    /// One RMS amplitude sample for a speaking actor (~15–40 Hz in-tree).
    #[serde(rename = "lip_sync.rms")]
    LipSyncRms,
    /// A discrete emotion label for an actor.
    #[serde(rename = "emotion.tag")]
    EmotionTag,
    /// One streamed assistant token (or the final marker) for a chat turn.
    #[serde(rename = "token.delta")]
    TokenDelta,
    /// A presence/connectivity transition.
    #[serde(rename = "presence.changed")]
    PresenceChanged,
    /// Coarse, secret-free core health change.
    #[serde(rename = "status.changed")]
    StatusChanged,
    /// A settings section changed (client should reload that section).
    #[serde(rename = "settings.changed")]
    SettingsChanged,
    /// One verbatim Gemini Bidi frame for a `live_session.*` relay.
    /// Daemon→client only; see [`LiveSessionFrameData`].
    #[serde(rename = "live_session.frame")]
    LiveSessionFrame,
    /// One interim/final transcript frame for a `stt_session.*` stream.
    /// Daemon→client only; see [`SttSessionFrameData`].
    #[serde(rename = "stt_session.frame")]
    SttSessionFrame,
    /// One ACP (Agent Client Protocol) event for a running agent session:
    /// a streamed `session/update` or a pending permission request.
    /// Daemon→client only; see [`AcpEventData`]. Replaces the wave61
    /// stopgap that rode `presence.changed` with `acp.*` subjects.
    #[serde(rename = "acp.event")]
    AcpEvent,
}

impl EventTopic {
    /// Every topic in the initial vocabulary, in wire order.
    pub const ALL: &'static [EventTopic] = &[
        EventTopic::LipSyncRms,
        EventTopic::EmotionTag,
        EventTopic::TokenDelta,
        EventTopic::PresenceChanged,
        EventTopic::StatusChanged,
        EventTopic::SettingsChanged,
        EventTopic::LiveSessionFrame,
        EventTopic::SttSessionFrame,
        EventTopic::AcpEvent,
    ];

    /// Stable dotted wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            EventTopic::LipSyncRms => "lip_sync.rms",
            EventTopic::EmotionTag => "emotion.tag",
            EventTopic::TokenDelta => "token.delta",
            EventTopic::PresenceChanged => "presence.changed",
            EventTopic::StatusChanged => "status.changed",
            EventTopic::SettingsChanged => "settings.changed",
            EventTopic::LiveSessionFrame => "live_session.frame",
            EventTopic::SttSessionFrame => "stt_session.frame",
            EventTopic::AcpEvent => "acp.event",
        }
    }

    /// True for high-rate sample topics that may be coalesced/dropped first.
    pub fn is_realtime(self) -> bool {
        matches!(
            self,
            EventTopic::LipSyncRms
                | EventTopic::TokenDelta
                | EventTopic::LiveSessionFrame
                | EventTopic::SttSessionFrame
        )
    }

    /// True for low-rate control topics that are queued in preference to
    /// realtime samples when a bounded lane fills up.
    pub fn is_control(self) -> bool {
        !self.is_realtime()
    }
}

impl std::fmt::Display for EventTopic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for EventTopic {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "lip_sync.rms" => Ok(EventTopic::LipSyncRms),
            "emotion.tag" => Ok(EventTopic::EmotionTag),
            "token.delta" => Ok(EventTopic::TokenDelta),
            "presence.changed" => Ok(EventTopic::PresenceChanged),
            "status.changed" => Ok(EventTopic::StatusChanged),
            "settings.changed" => Ok(EventTopic::SettingsChanged),
            "live_session.frame" => Ok(EventTopic::LiveSessionFrame),
            "stt_session.frame" => Ok(EventTopic::SttSessionFrame),
            "acp.event" => Ok(EventTopic::AcpEvent),
            _ => Err(()),
        }
    }
}

/// Broad class of an `emotion.tag` cue.
///
/// The TS host historically mis-routed a *motion* cue into a facial morph.
/// Carrying the class on the wire lets every renderer (Vue, Flutter)
/// dispatch correctly without embedding morph names, `.exp3` paths, blend
/// modes or DSL opcodes in the daemon protocol — those stay in card/model
/// metadata. `motion` and `vfx` MUST NOT be treated as facial expressions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum CueKind {
    /// Facial expression / emotion key (the common case).
    Emotion,
    /// Body motion cue — not a facial morph.
    Motion,
    /// Visual effect cue — not a facial morph.
    Vfx,
}

/// Normalized emotion keys used by `emotion.tag` when `kind` is
/// [`CueKind::Emotion`]. Renderers share the first nine; `cool` is in the
/// canonical union but is not implemented by every renderer. Raw,
/// model-specific pass-through tags are allowed for card-specific cues.
pub const CANONICAL_EMOTION_KEYS: &[&str] = &[
    "happy",
    "sad",
    "angry",
    "surprised",
    "think",
    "awkward",
    "question",
    "curious",
    "neutral",
    "cool",
];

/// Payload of a `lip_sync.rms` event: one amplitude sample in `[0, 1]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct LipSyncRmsData {
    /// Character/actor id the sample belongs to.
    pub actor_id: String,
    /// RMS level, clamped to `[0, 1]` by the producer.
    #[specta(type = specta_typescript::Number)]
    pub level: f32,
    /// Monotonic publication sequence (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    /// Producer timestamp, unix epoch milliseconds (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub ts_ms: u64,
}

/// Payload of an `emotion.tag` event: a discrete emotion for an actor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct EmotionTagData {
    /// Chat session id that produced the cue. Absent for cues published
    /// outside a chat session; old daemons omit it entirely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Character/actor id the tag belongs to.
    pub actor_id: String,
    /// Normalized emotion key (see [`CANONICAL_EMOTION_KEYS`]) or a raw,
    /// model-specific pass-through tag. Never a morph name or DSL command.
    pub tag: String,
    /// Broad cue class; `motion`/`vfx` must not be mapped to facial morphs.
    pub kind: CueKind,
    /// Strength of the cue in `[0, 1]`.
    #[specta(type = specta_typescript::Number)]
    pub intensity: f32,
    /// Optional return-to-neutral duration in milliseconds; `None` lets the
    /// renderer use its own default decay.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: Option<u64>,
    /// Monotonic publication sequence (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    /// Producer timestamp, unix epoch milliseconds (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub ts_ms: u64,
}

/// Payload of a `token.delta` event: one streamed LLM token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct TokenDeltaData {
    /// Chat session id the turn belongs to.
    pub session_id: String,
    /// Message id the token stream belongs to.
    pub message_id: String,
    /// Raw token text (may be empty only on the terminal event).
    pub delta: String,
    /// Zero-based token index within the turn.
    #[specta(type = specta_typescript::Number)]
    pub index: u64,
    /// `true` on the final token of the turn. Wire name is `final`; Rust
    /// cannot use the reserved keyword as a field name.
    #[serde(rename = "final")]
    pub final_: bool,
    /// Monotonic publication sequence (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    /// Producer timestamp, unix epoch milliseconds (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub ts_ms: u64,
    /// Terminal reason of the turn: `complete`, `cancelled` or `error`.
    /// Absent on non-final deltas; absent on a final frame from an old daemon
    /// means `complete`. Clients must not speak `cancelled`/`error` turns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Payload of a `presence.changed` event: a connectivity/availability change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct PresenceChangedData {
    /// Subject whose presence changed (actor id, service name, …).
    pub subject: String,
    /// New coarse state (e.g. `online`, `away`, `offline`).
    pub state: String,
    /// Monotonic publication sequence (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    /// Producer timestamp, unix epoch milliseconds (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub ts_ms: u64,
}

/// Payload of a `status.changed` event: coarse, secret-free core health.
///
/// Mirrors the [`CoreStatusReply`] discipline: it MUST NOT carry auth tokens,
/// D-Bus tokens, provider configs, API keys, prompts, secret-revealing paths or
/// raw memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct StatusChangedData {
    /// Whether the core service is available.
    pub core_available: bool,
    /// Whether the underlying store is available.
    pub store_available: bool,
    /// Coarse store health (`"ok"` or `"unavailable"`).
    pub store_health: String,
    /// Monotonic publication sequence (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    /// Producer timestamp, unix epoch milliseconds (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub ts_ms: u64,
}

/// Payload of a `settings.changed` event: the section whose blob changed.
///
/// Carries no values — a client must re-read the section through
/// `settings.get` so it cannot cache a stale snapshot from the event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SettingsChangedData {
    /// Settings section name accepted by `settings.get`/`settings.set`.
    pub section: String,
    /// Monotonic publication sequence (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    /// Producer timestamp, unix epoch milliseconds (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub ts_ms: u64,
}

/// Request payload of `live_session.connect`.
///
/// Deliberately carries NO credential: the daemon reads the Google key from
/// its own provider store (`google-generative-ai`) and never accepts or
/// echoes a client-supplied key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct LiveSessionConnectRequest {
    /// Client-chosen relay session id; keys daemon-side relay state.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Optional Bidi `setup` object forwarded verbatim to Google as the
    /// first upstream frame (the TS client owns its shape; the daemon only
    /// requires a JSON object).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Unknown)]
    pub setup: Option<Value>,
}

/// Selection hints for `stt.transcribe`, carried alongside the
/// legacy blob fields (`path`/`audio`/`data`/`sample_rate`/`language`),
/// which remain plain-JSON handled by the daemon core. Both fields are
/// optional and omitted when absent, so a hint-free request stays
/// byte-identical to the historical whisper-local shape. Credentials
/// (`apiKey`/`baseUrl` and twins) are never part of this payload: the
/// gateway rejects them and the daemon resolves secrets only from its
/// own `ProviderRepo` rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SttTranscribeRequest {
    /// Optional provider id hint; absent = whisper-local (today's path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// Optional model hint; absent = row default / client default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Reply payload of `live_session.connect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct LiveSessionConnectReply {
    /// Relay session id from the request, echoed back.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Always `true` on success.
    pub connected: bool,
}

/// Request payload of `live_session.send`: one Bidi message forwarded
/// verbatim upstream (JSON text, or base64 PCM inside `inlineData`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct LiveSessionSendRequest {
    /// Relay session id opened by `live_session.connect`.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// One Bidi message as raw JSON text.
    pub message: String,
}

/// Reply payload of `live_session.send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct LiveSessionSendReply {
    /// Relay session id the frame was sent to.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Always `true` on success.
    pub sent: bool,
}

/// Request payload of `live_session.close`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct LiveSessionCloseRequest {
    /// Relay session id to tear down.
    #[serde(rename = "sessionId")]
    pub session_id: String,
}

/// Reply payload of `live_session.close`. Closing an unknown session is a
/// success with `existed: false` (close is idempotent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct LiveSessionCloseReply {
    /// Relay session id from the request, echoed back.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Whether a live session was actually removed.
    pub existed: bool,
}

/// Payload of a `live_session.frame` event: one upstream Bidi frame,
/// verbatim, plus the relay session it belongs to. Errors caused by the
/// upstream socket itself travel as a frame whose `message` is
/// `{"error": "..."}` so clients see one uniform shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct LiveSessionFrameData {
    /// Relay session id from `live_session.connect`.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Upstream frame, verbatim JSON text.
    pub message: String,
    /// Monotonic publication sequence (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    /// Producer timestamp, unix epoch milliseconds (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub ts_ms: u64,
}

/// Request payload of `stt_session.connect`.
///
/// Deliberately carries NO credential and NO client-chosen session id: the
/// daemon mints the session id server-side and reads the Deepgram key from
/// its own provider store (`deepgram-transcription` row). `providerId` and
/// `model` are resolution hints only, applied daemon-side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SttSessionConnectRequest {
    /// Optional provider-row id hint (resolved daemon-side; absent = the
    /// `deepgram-transcription` row). Only the Deepgram streaming client is
    /// wired in this slice.
    #[serde(
        rename = "providerId",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub provider_id: Option<String>,
    /// Optional Deepgram model hint (default `nova-3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional BCP-47 language hint forwarded to Deepgram.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

/// Reply payload of `stt_session.connect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SttSessionConnectReply {
    /// Server-minted session id; the client passes it back on every
    /// `stt_session.send`/`stt_session.close`.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Always `true` on success.
    pub connected: bool,
    /// Resolved provider id echoed for caller logging (non-secret).
    #[serde(rename = "providerId")]
    pub provider_id: String,
    /// Resolved model echoed for caller logging (non-secret).
    pub model: String,
}

/// Request payload of `stt_session.send`: one base64-encoded chunk of
/// 16 kHz mono s16le PCM forwarded to the streaming provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct SttSessionSendRequest {
    /// Server-minted session id from `stt_session.connect`.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Base64 (standard alphabet) 16 kHz mono s16le PCM. Decoded length is
    /// capped daemon-side (64 KiB); odd trailing bytes are ignored.
    pub audio: String,
}

/// Reply payload of `stt_session.send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SttSessionSendReply {
    /// Session id the chunk was sent to.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Always `true` on success.
    pub sent: bool,
}

/// Request payload of `stt_session.close`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SttSessionCloseRequest {
    /// Server-minted session id to tear down.
    #[serde(rename = "sessionId")]
    pub session_id: String,
}

/// Reply payload of `stt_session.close`. Closing an unknown session is a
/// success with `existed: false` (close is idempotent), mirroring
/// `LiveSessionCloseReply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SttSessionCloseReply {
    /// Session id from the request, echoed back.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Whether a live session was actually removed.
    pub existed: bool,
}

/// Kind of one `stt_session.frame` transcript update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum SttSessionFrameKind {
    /// Provisional transcript; may be revised by the next frame.
    Interim,
    /// Final transcript for the segment.
    Final,
    /// Terminal session error (scrubbed; never carries provider secrets).
    Error,
}

/// Payload of a `stt_session.frame` event: one interim/final transcript
/// frame plus the server-minted session it belongs to. `text` is empty on
/// error frames; the message then rides in `error` (scrubbed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct SttSessionFrameData {
    /// Server-minted session id from `stt_session.connect`.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Transcript kind for this frame.
    pub kind: SttSessionFrameKind,
    /// Transcript text for interim/final frames (byte-capped daemon-side).
    pub text: String,
    /// Scrubbed terminal error message; present only on error frames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Monotonic publication sequence (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    /// Producer timestamp, unix epoch milliseconds (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub ts_ms: u64,
}

/// Kind of one `acp.event` frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum AcpEventKind {
    /// A permission request awaiting an `acp.answer_permission` reply.
    Permission,
    /// One streamed `session/update` from a running agent turn.
    Update,
}

/// One permission option offered on an `acp.event` permission request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct AcpPermissionOption {
    /// Stable option id echoed back when answering the request.
    #[serde(rename = "optionId")]
    pub option_id: String,
    /// Human-readable option label.
    pub name: String,
    /// Machine kind (`allow_once`, `allow_always`, `reject_once`, …).
    pub kind: String,
}

/// Payload of an `acp.event` event: one ACP session event.
///
/// `kind` discriminates the two shapes on the single topic: `permission`
/// carries `requestId`/`options`; `update` carries `updateKind`/`text`.
/// Absent fields are omitted, so each shape stays flat. Replaces the
/// wave61 stopgap carrier (`presence.changed`, subject `acp.permission` /
/// `acp.update`, `state` a JSON string).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct AcpEventData {
    /// Which ACP event this frame carries.
    pub kind: AcpEventKind,
    /// ACP session the event belongs to.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Pending permission request id (`permission` frames only).
    #[serde(rename = "requestId", default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Tool-call payload for the permission request (`permission` frames
    /// only), forwarded verbatim from the agent.
    #[serde(rename = "toolCall", default, skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Unknown)]
    pub tool_call: Option<Value>,
    /// Answer options offered with the request (`permission` frames only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<AcpPermissionOption>>,
    /// Streamed update kind (`update` frames only), e.g.
    /// `agent_message_chunk`.
    #[serde(
        rename = "updateKind",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub update_kind: Option<String>,
    /// Agent text chunk for the update (`update` frames only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Monotonic publication sequence (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    /// Producer timestamp, unix epoch milliseconds (stamped by the bus).
    #[specta(type = specta_typescript::Number)]
    pub ts_ms: u64,
}

/// Typed payload of a `event` frame. Variants are `serde(untagged)` so the
/// payload serializes as a flat JSON object; each payload struct has at least
/// one unique required field, making deserialization unambiguous by shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(untagged)]
pub enum EventPayload {
    /// A `lip_sync.rms` sample.
    LipSyncRms(LipSyncRmsData),
    /// An `emotion.tag` label.
    EmotionTag(EmotionTagData),
    /// A `token.delta` stream token.
    TokenDelta(TokenDeltaData),
    /// A `presence.changed` transition.
    PresenceChanged(PresenceChangedData),
    /// A `status.changed` health update.
    StatusChanged(StatusChangedData),
    /// A `settings.changed` section update.
    SettingsChanged(SettingsChangedData),
    /// A verbatim `live_session.*` relay frame.
    LiveSessionFrame(LiveSessionFrameData),
    /// One transcript frame for a `stt_session.*` stream.
    SttSessionFrame(SttSessionFrameData),
    /// One ACP session event (update or permission request).
    AcpEvent(AcpEventData),
}

impl EventPayload {
    /// Topic this payload belongs to.
    pub fn topic(&self) -> EventTopic {
        match self {
            EventPayload::LipSyncRms(_) => EventTopic::LipSyncRms,
            EventPayload::EmotionTag(_) => EventTopic::EmotionTag,
            EventPayload::TokenDelta(_) => EventTopic::TokenDelta,
            EventPayload::PresenceChanged(_) => EventTopic::PresenceChanged,
            EventPayload::StatusChanged(_) => EventTopic::StatusChanged,
            EventPayload::SettingsChanged(_) => EventTopic::SettingsChanged,
            EventPayload::LiveSessionFrame(_) => EventTopic::LiveSessionFrame,
            EventPayload::SttSessionFrame(_) => EventTopic::SttSessionFrame,
            EventPayload::AcpEvent(_) => EventTopic::AcpEvent,
        }
    }

    /// Overwrite the payload's monotonic sequence (used by the bus).
    pub fn set_seq(&mut self, seq: u64) {
        match self {
            EventPayload::LipSyncRms(d) => d.seq = seq,
            EventPayload::EmotionTag(d) => d.seq = seq,
            EventPayload::TokenDelta(d) => d.seq = seq,
            EventPayload::PresenceChanged(d) => d.seq = seq,
            EventPayload::StatusChanged(d) => d.seq = seq,
            EventPayload::SettingsChanged(d) => d.seq = seq,
            EventPayload::LiveSessionFrame(d) => d.seq = seq,
            EventPayload::SttSessionFrame(d) => d.seq = seq,
            EventPayload::AcpEvent(d) => d.seq = seq,
        }
    }

    /// Overwrite the payload's source timestamp (used by the bus).
    pub fn set_ts_ms(&mut self, ts_ms: u64) {
        match self {
            EventPayload::LipSyncRms(d) => d.ts_ms = ts_ms,
            EventPayload::EmotionTag(d) => d.ts_ms = ts_ms,
            EventPayload::TokenDelta(d) => d.ts_ms = ts_ms,
            EventPayload::PresenceChanged(d) => d.ts_ms = ts_ms,
            EventPayload::StatusChanged(d) => d.ts_ms = ts_ms,
            EventPayload::SettingsChanged(d) => d.ts_ms = ts_ms,
            EventPayload::LiveSessionFrame(d) => d.ts_ms = ts_ms,
            EventPayload::SttSessionFrame(d) => d.ts_ms = ts_ms,
            EventPayload::AcpEvent(d) => d.ts_ms = ts_ms,
        }
    }
}

/// A server-initiated event value: topic, typed payload and optional
/// correlation id. The bus stamps `seq`/`ts_ms` into the payload on publish.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct GatewayEvent {
    /// Stable topic selecting the payload shape.
    pub topic: EventTopic,
    /// Typed payload matching `topic`.
    pub data: EventPayload,
    /// Optional producer correlation id, echoed verbatim to clients.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = specta_typescript::Unknown)]
    pub id: Option<Value>,
}

impl GatewayEvent {
    /// Build an event from a topic and matching payload (no correlation id).
    pub fn new(topic: EventTopic, data: EventPayload) -> Self {
        Self {
            topic,
            data,
            id: None,
        }
    }

    /// Attach a producer correlation id, echoed verbatim to clients.
    pub fn with_id(mut self, id: Value) -> Self {
        self.id = Some(id);
        self
    }
}

/// Reply of `event.subscribe` / `event.unsubscribe`: the resulting topic set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct EventSubscriptionReply {
    /// Topics the session is subscribed to after the action, in wire order.
    pub topics: Vec<EventTopic>,
}

/// A client→server text frame. Internally tagged on `type`, exactly as the
/// gateway has always spoken.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type")]
pub enum GatewayClientFrame {
    /// Simple auth shape: `{ "type": "auth", "authToken": "…" }`.
    #[serde(rename = "auth")]
    Auth {
        /// The shared gateway auth token.
        #[serde(rename = "authToken")]
        auth_token: String,
    },
    /// Server-runtime mirror shape:
    /// `{ "type": "module:authenticate", "data": { "token": "…" } }`.
    #[serde(rename = "module:authenticate")]
    ModuleAuthenticate {
        /// Handshake payload carrying the token.
        data: ModuleAuthData,
    },
    /// Liveness probe: `{ "type": "ping" }` → server replies `pong`.
    #[serde(rename = "ping")]
    Ping,
    /// Gateway heartbeat mirror. Only kind `ping` receives a reply.
    #[serde(rename = "transport:connection:heartbeat")]
    Heartbeat {
        /// Heartbeat payload; kind is `ping` on the wire from clients.
        data: HeartbeatData,
    },
    /// Typed RPC request. `id`, when present, is echoed verbatim in the
    /// reply; `payload`, when absent, is treated as `{}` by dispatch.
    #[serde(rename = "rpc")]
    Rpc {
        /// RPC method, e.g. `runtime.status` or `renderer.info`.
        action: String,
        /// Arbitrary JSON payload; must be an object (or absent) to pass
        /// dispatch validation.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[specta(type = specta_typescript::Unknown)]
        payload: Option<Value>,
        /// Client-chosen echo identifier; any JSON value, verbatim.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[specta(type = specta_typescript::Unknown)]
        id: Option<Value>,
    },
}

/// A server→client text frame. Internally tagged on `type`, exactly as the
/// gateway has always spoken.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type")]
pub enum GatewayServerFrame {
    /// Reply to the simple auth shape: `{ "type": "auth", "ok": true }`.
    /// Only success is ever sent.
    #[serde(rename = "auth")]
    Auth {
        /// Always `true` on success.
        ok: bool,
    },
    /// Reply to the server-runtime mirror auth shape.
    #[serde(rename = "module:authenticated")]
    Authenticated {
        /// Always `authenticated: true` on success.
        data: AuthenticatedData,
    },
    /// Reply to `ping`.
    #[serde(rename = "pong")]
    Pong,
    /// Heartbeat pong mirror: kind `pong`, `message` 💛, `at` unix ms.
    #[serde(rename = "transport:connection:heartbeat")]
    Heartbeat {
        /// Pong payload.
        data: HeartbeatData,
    },
    /// RPC reply frame. `ok: true` + `data` (and no `error`) on success;
    /// `ok: false` + `error` (and no `data`) on failure. A client-supplied
    /// `id` from the request is echoed verbatim.
    #[serde(rename = "rpc")]
    Rpc {
        /// RPC method this reply answers.
        action: String,
        /// `true` on success, `false` on failure.
        ok: bool,
        /// Handler result, present on success only.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[specta(type = specta_typescript::Unknown)]
        data: Option<Value>,
        /// Stable code + sanitized message, present on failure only.
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<RpcErrorObject>,
        /// Echoed from the request when the client sent one.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[specta(type = specta_typescript::Unknown)]
        id: Option<Value>,
    },
    /// Typed error frame; the connection stays open (post-auth) or closes
    /// with 1008 (pre-auth).
    #[serde(rename = "error")]
    Error {
        /// Stable code + message.
        error: RpcErrorObject,
    },
    /// Server-initiated event frame — the Wave 0 event lane. Post-auth only;
    /// delivered without a preceding client frame. See the module-level ADR.
    #[serde(rename = "event")]
    Event {
        /// Stable topic selecting the payload shape.
        topic: EventTopic,
        /// Typed payload matching `topic`.
        data: EventPayload,
        /// Optional producer correlation id, echoed verbatim.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[specta(type = specta_typescript::Unknown)]
        id: Option<Value>,
    },
}

impl GatewayServerFrame {
    /// Wrap a [`GatewayEvent`] in the server `event` frame. Centralizes the
    /// mapping so the bus and direct senders cannot drift on field names.
    pub fn event(event: GatewayEvent) -> Self {
        GatewayServerFrame::Event {
            topic: event.topic,
            data: event.data,
            id: event.id,
        }
    }
}

/// Types collected for the TypeScript export. Extracted into a function so
/// the exporter example and any future drift test agree on the schema
/// without duplicating the list. `specta::Types` auto-registers transitive
/// named dependencies, so the frame roots plus the gateway control-plane
/// DTOs (`control.rs`, `config.rs`) are needed here.
pub fn type_collection() -> specta::Types {
    specta::Types::default()
        .register::<GatewayClientFrame>()
        .register::<GatewayServerFrame>()
        .register::<EventTopic>()
        .register::<CueKind>()
        .register::<EventPayload>()
        .register::<GatewayEvent>()
        .register::<EventSubscriptionReply>()
        .register::<LipSyncRmsData>()
        .register::<EmotionTagData>()
        .register::<TokenDeltaData>()
        .register::<PresenceChangedData>()
        .register::<StatusChangedData>()
        .register::<SettingsChangedData>()
        .register::<LiveSessionConnectRequest>()
        .register::<SttTranscribeRequest>()
        .register::<LiveSessionConnectReply>()
        .register::<LiveSessionSendRequest>()
        .register::<LiveSessionSendReply>()
        .register::<LiveSessionCloseRequest>()
        .register::<LiveSessionCloseReply>()
        .register::<LiveSessionFrameData>()
        .register::<SttSessionConnectRequest>()
        .register::<SttSessionConnectReply>()
        .register::<SttSessionSendRequest>()
        .register::<SttSessionSendReply>()
        .register::<SttSessionCloseRequest>()
        .register::<SttSessionCloseReply>()
        .register::<SttSessionFrameData>()
        .register::<SttSessionFrameKind>()
        .register::<AcpEventData>()
        .register::<AcpEventKind>()
        .register::<AcpPermissionOption>()
        .register::<RuntimePingReply>()
        .register::<RuntimeStatusReply>()
        .register::<CoreStatusReply>()
        .register::<GatewayConfigReply>()
        .register::<GatewayAuthReply>()
        .register::<ProvidersListReply>()
        .register::<ProviderInfo>()
        .register::<ProviderInstanceInfo>()
        .register::<ProvidersValidateReply>()
        .register::<ProviderVoiceInfo>()
        .register::<ProvidersCapabilitiesReply>()
        .register::<ProvidersLoadModelReply>()
        .register::<ProvidersDisposeReply>()
        .register::<ProvidersCatalogReply>()
        .register::<ProvidersRegistryReply>()
        .register::<ProviderModelInfo>()
        .register::<ProvidersModelsRequest>()
        .register::<ProvidersModelsReply>()
        .register::<ChatSendReply>()
        .register::<ChatCancelRequest>()
        .register::<ChatCancelReply>()
        .register::<SettingsGetReply>()
        .register::<SettingsSetReply>()
        .register::<DiscordStatusReply>()
        .register::<CapabilitiesReply>()
        .register::<VaultStatusReply>()
        .register::<VaultArchiveCollectRequest>()
        .register::<VaultArchiveReply>()
        .register::<VaultArchiveRequest>()
        .register::<VaultArchiveInspectReply>()
        .register::<VaultArchiveApplyReply>()
        .register::<SessionMediaScrubRequest>()
        .register::<SessionMediaScrubReply>()
        .register::<ChatSendRequest>()
        .register::<LlmCompleteRequest>()
        .register::<LlmCompleteMessage>()
        .register::<LlmCompleteReply>()
        .register::<VisionDescribeRequest>()
        .register::<VisionDescribeReply>()
        .register::<DatingSimGenerateNarrativeRequest>()
        .register::<DatingSimGenerateNarrativeReply>()
        .register::<PersonaPrompt>()
        .register::<AttachmentDescriptor>()
        .register::<ChatMessage>()
        .register::<StmmSummary>()
        .register::<JournalEntry>()
        .register::<DatingSimStateReply>()
        .register::<EchoChip>()
        .register::<SessionInfo>()
        .register::<CardInfo>()
        .register::<CardListReply>()
        .register::<CardGetReply>()
        .register::<CardImportRequest>()
        .register::<CardImportReply>()
        .register::<CardCreateRequest>()
        .register::<CardCreateReply>()
        .register::<CardUpdateRequest>()
        .register::<CardUpdateReply>()
        .register::<CardDeleteRequest>()
        .register::<CardDeleteReply>()
        .register::<CatalogFormat>()
        .register::<CatalogDescriptor>()
        .register::<DisplayModelListReply>()
        .register::<GamingPingRequest>()
        .register::<GamingPingReply>()
        .register::<ControlStripDispatchRequest>()
        .register::<ControlStripDispatchReply>()
        .register::<StickerInfo>()
        .register::<StickerListReply>()
        .register::<StickerPutRequest>()
        .register::<StickerPutReply>()
        .register::<StickerRequest>()
        .register::<StickerGetReply>()
        .register::<StickerDeleteReply>()
        .register::<CardMetadataReply>()
        .register::<CardMetadataSetRequest>()
        .register::<SessionExportReply>()
        .register::<SessionDeleteRequest>()
        .register::<SessionDeleteReply>()
        .register::<SessionImportReply>()
        .register::<SessionCreateRequest>()
        .register::<SessionCreateReply>()
        .register::<VaultStatsData>()
        .register::<DomainStatsData>()
        .register::<MemoryStatsData>()
        .register::<ProviderStatsData>()
        .register::<CharacterStatsData>()
        .register::<crate::config::ChannelConfig>()
        .register::<crate::control::GatewayControlStatus>()
        .register::<crate::control::GatewayControlApply>()
        .register::<crate::provider::ProviderValidationState>()
        .register::<crate::provider::ProviderValidationHash>()
        .register::<crate::asset::AssetCatalogManifest>()
        .register::<crate::asset::AssetCatalogEntry>()
        .register::<crate::asset::AssetDownloadMetadata>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn to_value(frame: &GatewayServerFrame) -> Value {
        serde_json::to_value(frame).unwrap()
    }

    #[test]
    fn server_frames_serialize_to_expected_wire_shapes() {
        assert_eq!(
            to_value(&GatewayServerFrame::Auth { ok: true }),
            json!({ "type": "auth", "ok": true })
        );
        assert_eq!(
            to_value(&GatewayServerFrame::Authenticated {
                data: AuthenticatedData {
                    authenticated: true
                },
            }),
            json!({ "type": "module:authenticated", "data": { "authenticated": true } })
        );
        assert_eq!(
            to_value(&GatewayServerFrame::Pong),
            json!({ "type": "pong" })
        );
        assert_eq!(
            to_value(&GatewayServerFrame::Heartbeat {
                data: HeartbeatData {
                    kind: HeartbeatKind::Pong,
                    message: Some("💛".to_string()),
                    at: Some(42),
                },
            }),
            json!({ "type": "transport:connection:heartbeat", "data": { "kind": "pong", "message": "💛", "at": 42 } })
        );
        assert_eq!(
            to_value(&GatewayServerFrame::Rpc {
                action: "runtime.ping".to_string(),
                ok: true,
                data: Some(json!({ "pong": true })),
                error: None,
                id: Some(json!("abc")),
            }),
            json!({ "type": "rpc", "action": "runtime.ping", "ok": true, "data": { "pong": true }, "id": "abc" })
        );
        assert_eq!(
            to_value(&GatewayServerFrame::Rpc {
                action: "renderer.nope".to_string(),
                ok: false,
                data: None,
                error: Some(RpcErrorObject {
                    code: "rpc_not_implemented".to_string(),
                    message: "no handler".to_string(),
                }),
                id: None,
            }),
            json!({ "type": "rpc", "action": "renderer.nope", "ok": false,
                    "error": { "code": "rpc_not_implemented", "message": "no handler" } })
        );
        assert_eq!(
            to_value(&GatewayServerFrame::Error {
                error: RpcErrorObject {
                    code: "invalid_token".to_string(),
                    message: "invalid token".to_string(),
                },
            }),
            json!({ "type": "error", "error": { "code": "invalid_token", "message": "invalid token" } })
        );
    }

    #[test]
    fn sticker_metadata_is_optional_and_omitted_when_none() {
        let info = StickerInfo {
            id: "a".to_string(),
            name: "A".to_string(),
            size: 3,
            created_at: 1,
            updated_at: 2,
            label: None,
            character_id: None,
            mime_type: None,
        };
        assert_eq!(
            serde_json::to_value(&info).unwrap(),
            json!({"id":"a","name":"A","size":3,"createdAt":1,"updatedAt":2})
        );
        let put: StickerPutRequest =
            serde_json::from_value(json!({"id":"a","name":"A","dataB64":"AAA="})).unwrap();
        assert_eq!(put.label, None);
        assert_eq!(put.character_id, None);
        assert_eq!(put.mime_type, None);
        let put: StickerPutRequest = serde_json::from_value(json!({
            "id":"a","name":"A","dataB64":"AAA=",
            "label":"smug","characterId":"lupin","mimeType":"image/png"
        }))
        .unwrap();
        assert_eq!(put.label.as_deref(), Some("smug"));
        assert_eq!(put.character_id.as_deref(), Some("lupin"));
        assert_eq!(put.mime_type.as_deref(), Some("image/png"));
    }

    #[test]
    fn catalog_descriptor_metadata_is_optional_and_omitted_when_none() {
        let bare = CatalogDescriptor {
            id: "a".to_string(),
            name: "A".to_string(),
            format: CatalogFormat::Vrm,
            source: "daemon".to_string(),
            file: "a.vrm".to_string(),
            url: String::new(),
            preview_image: None,
            tags: None,
            groups: None,
            nsfw: None,
            external_catalog_id: None,
            expression_capabilities: None,
            motion_capabilities: None,
            outfits: None,
            vfx_mappings: None,
        };
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            json!({"id":"a","name":"A","format":"vrm","source":"daemon","file":"a.vrm","url":""})
        );
        let legacy: CatalogDescriptor = serde_json::from_value(json!({
            "id":"a","name":"A","format":"vrm","source":"daemon","file":"a.vrm","url":""
        }))
        .unwrap();
        assert_eq!(legacy.preview_image, None);
        assert_eq!(legacy.tags, None);
        assert_eq!(legacy.groups, None);
        assert_eq!(legacy.nsfw, None);
        assert_eq!(legacy.external_catalog_id, None);
        assert_eq!(legacy.expression_capabilities, None);
        assert_eq!(legacy.motion_capabilities, None);
        assert_eq!(legacy.outfits, None);
        assert_eq!(legacy.vfx_mappings, None);
        let full: CatalogDescriptor = serde_json::from_value(json!({
            "id":"a","name":"A","format":"vrm","source":"daemon","file":"a.vrm","url":"",
            "previewImage":"https://example.invalid/a.png",
            "tags":["humanoid"],"groups":["main"],"nsfw":false,
            "externalCatalogId":"ext-1",
            "expressionCapabilities":[{"rawKey":"Joy","label":"Joy","usable":true}],
            "motionCapabilities":[{"rawKey":"Wave","label":"Wave","usable":true}],
            "outfits":[{"id":"o1","name":"Casual"}],
            "vfxMappings":{"sparkle":["star"]}
        }))
        .unwrap();
        assert_eq!(
            full.preview_image.as_deref(),
            Some("https://example.invalid/a.png")
        );
        assert_eq!(
            full.tags.as_deref(),
            Some(["humanoid".to_string()].as_slice())
        );
        assert_eq!(
            full.groups.as_deref(),
            Some(["main".to_string()].as_slice())
        );
        assert_eq!(full.nsfw, Some(false));
        assert_eq!(full.external_catalog_id.as_deref(), Some("ext-1"));
        assert_eq!(
            serde_json::to_value(&full.expression_capabilities).unwrap(),
            json!([{"rawKey":"Joy","label":"Joy","usable":true}])
        );
        assert_eq!(
            serde_json::to_value(&full.motion_capabilities).unwrap(),
            json!([{"rawKey":"Wave","label":"Wave","usable":true}])
        );
        assert_eq!(
            serde_json::to_value(&full.outfits).unwrap(),
            json!([{"id":"o1","name":"Casual"}])
        );
        assert_eq!(
            serde_json::to_value(&full.vfx_mappings).unwrap(),
            json!({"sparkle":["star"]})
        );
        assert_eq!(
            serde_json::from_value::<CatalogDescriptor>(serde_json::to_value(&full).unwrap())
                .unwrap(),
            full
        );
    }

    #[test]
    fn client_frames_deserialize_from_expected_wire_shapes() {
        let auth: GatewayClientFrame =
            serde_json::from_str(r#"{"type":"auth","authToken":"tok"}"#).unwrap();
        assert!(matches!(auth, GatewayClientFrame::Auth { ref auth_token } if auth_token == "tok"));

        let module_auth: GatewayClientFrame =
            serde_json::from_str(r#"{"type":"module:authenticate","data":{"token":"tok"}}"#)
                .unwrap();
        assert!(matches!(
            module_auth,
            GatewayClientFrame::ModuleAuthenticate { ref data } if data.token == "tok"
        ));

        let ping: GatewayClientFrame = serde_json::from_str(r#"{"type":"ping"}"#).unwrap();
        assert!(matches!(ping, GatewayClientFrame::Ping));

        let heartbeat: GatewayClientFrame = serde_json::from_str(
            r#"{"type":"transport:connection:heartbeat","data":{"kind":"ping"}}"#,
        )
        .unwrap();
        assert!(matches!(
            heartbeat,
            GatewayClientFrame::Heartbeat { ref data } if data.kind == HeartbeatKind::Ping
        ));

        let rpc: GatewayClientFrame =
            serde_json::from_str(r#"{"type":"rpc","action":"runtime.ping","payload":{},"id":7}"#)
                .unwrap();
        assert!(matches!(
            rpc,
            GatewayClientFrame::Rpc { ref action, ref id, .. }
                if action == "runtime.ping" && id.as_ref() == Some(&json!(7))
        ));
    }

    #[test]
    fn optional_fields_omit_when_none() {
        let value = serde_json::to_value(GatewayServerFrame::Rpc {
            action: "a".to_string(),
            ok: false,
            data: None,
            error: Some(RpcErrorObject {
                code: "c".to_string(),
                message: "m".to_string(),
            }),
            id: None,
        })
        .unwrap();
        assert!(value.get("id").is_none());
        assert!(value.get("data").is_none());

        let value = serde_json::to_value(HeartbeatData {
            kind: HeartbeatKind::Ping,
            message: None,
            at: None,
        })
        .unwrap();
        assert_eq!(value, json!({ "kind": "ping" }));
    }

    #[test]
    fn rpc_reply_payloads_match_dispatch() {
        assert_eq!(
            serde_json::to_value(RuntimePingReply {
                pong: true,
                time: 1,
                uptime_seconds: 2
            })
            .unwrap(),
            json!({ "pong": true, "time": 1, "uptimeSeconds": 2 })
        );
        assert_eq!(
            serde_json::to_value(RuntimeStatusReply {
                app: "airi-slint".to_string(),
                version: "0.1.0".to_string(),
                pid: 99,
                uptime_seconds: 7,
                protocol: "airi-channel/1".to_string(),
            })
            .unwrap(),
            json!({ "app": "airi-slint", "version": "0.1.0", "pid": 99, "uptimeSeconds": 7, "protocol": "airi-channel/1" })
        );
        assert_eq!(
            serde_json::to_value(GatewayConfigReply {
                hostname: "127.0.0.1".to_string(),
                port: 6121
            })
            .unwrap(),
            json!({ "hostname": "127.0.0.1", "port": 6121 })
        );
        assert_eq!(
            serde_json::to_value(GatewayAuthReply {
                authenticated: true,
                session_started_ms: 5
            })
            .unwrap(),
            json!({ "authenticated": true, "sessionStartedMs": 5 })
        );
    }

    #[test]
    fn providers_models_request_omission_and_reply_shape() {
        assert_eq!(
            serde_json::to_value(ProvidersModelsRequest {
                provider_id: None,
                definition_id: None,
                config: None
            })
            .unwrap(),
            json!({})
        );
        assert_eq!(
            serde_json::to_value(ProviderModelInfo {
                id: "gpt-4o".to_string(),
                owned_by: Some("openai".to_string()),
                name: None,
                description: None,
                capabilities: Vec::new(),
                context_length: None,
            })
            .unwrap(),
            json!({ "id": "gpt-4o", "ownedBy": "openai" })
        );
        assert_eq!(
            serde_json::to_value(ProvidersModelsReply {
                provider_id: "openai".to_string(),
                models: vec![ProviderModelInfo {
                    id: "gpt-4o".to_string(),
                    owned_by: None,
                    name: None,
                    description: None,
                    capabilities: Vec::new(),
                    context_length: None,
                }],
            })
            .unwrap(),
            json!({ "providerId": "openai", "models": [{ "id": "gpt-4o" }] })
        );
    }

    fn sample_events() -> Vec<GatewayEvent> {
        vec![
            GatewayEvent::new(
                EventTopic::LipSyncRms,
                EventPayload::LipSyncRms(LipSyncRmsData {
                    actor_id: "actor-1".to_string(),
                    level: 0.42,
                    seq: 1,
                    ts_ms: 100,
                }),
            ),
            GatewayEvent::new(
                EventTopic::EmotionTag,
                EventPayload::EmotionTag(EmotionTagData {
                    session_id: Some("s-1".to_string()),
                    actor_id: "actor-1".to_string(),
                    tag: "happy".to_string(),
                    kind: CueKind::Emotion,
                    intensity: 0.9,
                    duration_ms: Some(700),
                    seq: 2,
                    ts_ms: 200,
                }),
            ),
            GatewayEvent::new(
                EventTopic::TokenDelta,
                EventPayload::TokenDelta(TokenDeltaData {
                    session_id: "s-1".to_string(),
                    message_id: "m-1".to_string(),
                    delta: "hel".to_string(),
                    index: 0,
                    final_: false,
                    seq: 3,
                    ts_ms: 300,
                    reason: None,
                }),
            ),
            GatewayEvent::new(
                EventTopic::PresenceChanged,
                EventPayload::PresenceChanged(PresenceChangedData {
                    subject: "actor-1".to_string(),
                    state: "online".to_string(),
                    seq: 4,
                    ts_ms: 400,
                }),
            ),
            GatewayEvent::new(
                EventTopic::StatusChanged,
                EventPayload::StatusChanged(StatusChangedData {
                    core_available: true,
                    store_available: true,
                    store_health: "ok".to_string(),
                    seq: 5,
                    ts_ms: 500,
                }),
            ),
            GatewayEvent::new(
                EventTopic::SettingsChanged,
                EventPayload::SettingsChanged(SettingsChangedData {
                    section: "captions".to_string(),
                    seq: 6,
                    ts_ms: 600,
                }),
            ),
        ]
    }

    #[test]
    fn event_frames_round_trip_for_every_topic() {
        for event in sample_events() {
            let frame = GatewayServerFrame::event(event.clone());
            let value = serde_json::to_value(&frame).unwrap();
            assert_eq!(value["type"], "event");
            assert_eq!(value["topic"], serde_json::json!(event.topic.as_str()));

            let json = serde_json::to_string(&frame).unwrap();
            let decoded: GatewayServerFrame = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, frame, "round trip failed for {}", event.topic);
        }
    }

    #[test]
    fn event_frame_shape_matches_wire_contract() {
        let frame = GatewayServerFrame::event(GatewayEvent::new(
            EventTopic::LipSyncRms,
            EventPayload::LipSyncRms(LipSyncRmsData {
                actor_id: "a".to_string(),
                level: 0.5,
                seq: 7,
                ts_ms: 9,
            }),
        ));
        assert_eq!(
            to_value(&frame),
            json!({
                "type": "event",
                "topic": "lip_sync.rms",
                "data": { "actor_id": "a", "level": 0.5, "seq": 7, "ts_ms": 9 }
            })
        );
        // Optional `id` is omitted when absent and echoed verbatim when present.
        let with_id = GatewayServerFrame::event(
            GatewayEvent::new(
                EventTopic::StatusChanged,
                EventPayload::StatusChanged(StatusChangedData {
                    core_available: true,
                    store_available: false,
                    store_health: "unavailable".to_string(),
                    seq: 1,
                    ts_ms: 2,
                }),
            )
            .with_id(json!("turn-42")),
        );
        assert_eq!(to_value(&with_id)["id"], json!("turn-42"));
    }

    #[test]
    fn interleaved_media_frames_decode() {
        // event (with media metadata) / reply (with media metadata) / event (without)
        let frames = [
            r#"{"type":"event","topic":"token.delta","id":"evt-1","data":{"session_id":"s-1","message_id":"m-1","delta":"hi","index":0,"final":false,"seq":1,"ts_ms":10,"media":{"mimeType":"image/png","url":"file:///a.png","fileName":"a.png"}}}"#,
            r#"{"type":"rpc","action":"chat.send","ok":true,"id":"turn-9","data":{"sessionId":"s-1","messageId":"m-1","media":{"mimeType":"audio/wav","url":"file:///b.wav"}}}"#,
            r#"{"type":"event","topic":"lip_sync.rms","data":{"actor_id":"actor-1","level":0.5,"seq":2,"ts_ms":20}}"#,
            r#"{"type":"rpc","action":"runtime.ping","ok":true,"id":7,"data":{"pong":true,"time":10,"uptimeSeconds":2}}"#,
        ];
        let decoded: Vec<GatewayServerFrame> = frames
            .iter()
            .map(|raw| serde_json::from_str(raw).unwrap())
            .collect();
        // Frame 0: event with id + media metadata in data.
        match &decoded[0] {
            GatewayServerFrame::Event { topic, id, data } => {
                assert_eq!(*topic, EventTopic::TokenDelta);
                assert_eq!(id.as_ref(), Some(&json!("evt-1")));
                let value = serde_json::to_value(data).unwrap();
                // EventPayload is untagged/typed, so unknown `media` is dropped on
                // decode; the caller-visible metadata on this frame is id+seq.
                assert_eq!(value["seq"], json!(1));
                assert_eq!(value["session_id"], json!("s-1"));
            }
            other => panic!("frame 0: expected event, got {other:?}"),
        }
        // Frame 1: rpc reply with id + media metadata preserved verbatim in data.
        match &decoded[1] {
            GatewayServerFrame::Rpc { action, ok, data, error, id } => {
                assert_eq!(action, "chat.send");
                assert!(*ok && error.is_none());
                assert_eq!(id.as_ref(), Some(&json!("turn-9")));
                let data = data.as_ref().unwrap();
                assert_eq!(data["media"]["mimeType"], json!("audio/wav"));
                assert_eq!(data["media"]["url"], json!("file:///b.wav"));
                assert_eq!(data["sessionId"], json!("s-1"));
            }
            other => panic!("frame 1: expected rpc, got {other:?}"),
        }
        // Frame 2: event without id / media metadata.
        match &decoded[2] {
            GatewayServerFrame::Event { topic, id, data } => {
                assert_eq!(*topic, EventTopic::LipSyncRms);
                assert_eq!(*id, None);
                let value = serde_json::to_value(data).unwrap();
                assert_eq!(value["actor_id"], json!("actor-1"));
                assert_eq!(value["level"], json!(0.5));
                assert!(value.get("media").is_none());
            }
            other => panic!("frame 2: expected event, got {other:?}"),
        }
        // Frame 3: rpc reply with numeric id, no media metadata.
        match &decoded[3] {
            GatewayServerFrame::Rpc { action, ok, data, error, id } => {
                assert_eq!(action, "runtime.ping");
                assert!(*ok && error.is_none());
                assert_eq!(id.as_ref(), Some(&json!(7)));
                let data = data.as_ref().unwrap();
                assert_eq!(data["pong"], json!(true));
                assert!(data.get("media").is_none());
            }
            other => panic!("frame 3: expected rpc, got {other:?}"),
        }
    }

    #[test]
    fn emotion_tag_carries_kind_and_optional_duration() {
        for (kind, wire) in [
            (CueKind::Emotion, "emotion"),
            (CueKind::Motion, "motion"),
            (CueKind::Vfx, "vfx"),
        ] {
            let payload = EventPayload::EmotionTag(EmotionTagData {
                session_id: None,
                actor_id: "a".to_string(),
                tag: "wave".to_string(),
                kind,
                intensity: 0.6,
                duration_ms: None,
                seq: 1,
                ts_ms: 2,
            });
            let value = serde_json::to_value(&payload).unwrap();
            assert_eq!(value["kind"], json!(wire));
            assert!(value.get("duration_ms").is_none(), "None must be omitted");
            assert!(
                value.get("session_id").is_none(),
                "absent session must be omitted"
            );
            let decoded: EventPayload = serde_json::from_value(value).unwrap();
            assert_eq!(decoded, payload);
        }
        // Normalized keys are documented for renderers; `cool` is in the
        // union but not shared by all renderers.
        assert!(CANONICAL_EMOTION_KEYS.contains(&"think"));
        assert!(CANONICAL_EMOTION_KEYS.contains(&"cool"));
        assert_eq!(CANONICAL_EMOTION_KEYS.len(), 10);
    }

    #[test]
    fn event_topic_parses_and_displays_dotted_names() {
        for topic in EventTopic::ALL {
            assert_eq!(topic.as_str().parse::<EventTopic>(), Ok(*topic));
        }
        assert!("noise".parse::<EventTopic>().is_err());
    }

    #[test]
    fn settings_changed_topic_carries_section_name() {
        let topic: EventTopic = "settings.changed".parse().unwrap();
        assert_eq!(topic.as_str(), "settings.changed");
        let payload = EventPayload::SettingsChanged(SettingsChangedData {
            section: "captions".to_string(),
            seq: 9,
            ts_ms: 10,
        });
        assert_eq!(payload.topic(), topic);
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value["section"], "captions");
        assert!(value.get("settings").is_none());
    }

    #[test]
    fn status_changed_payload_has_no_secret_bearing_fields() {
        let payload = EventPayload::StatusChanged(StatusChangedData {
            core_available: true,
            store_available: true,
            store_health: "ok".to_string(),
            seq: 1,
            ts_ms: 2,
        });
        let obj = serde_json::to_value(&payload).unwrap();
        let obj = obj.as_object().unwrap();
        for forbidden in [
            "authToken",
            "auth_token",
            "dbusToken",
            "dbus_token",
            "apiKey",
            "api_key",
            "secret",
            "prompt",
            "config",
            "token",
            "path",
        ] {
            assert!(
                !obj.contains_key(forbidden),
                "forbidden field present: {forbidden}"
            );
        }
    }

    #[test]
    fn specta_type_collection_includes_event_types() {
        let types = type_collection();
        let ts = specta_typescript::Typescript::default()
            .export(&types, specta_serde::Format)
            .unwrap();
        for name in [
            "EventTopic",
            "CueKind",
            "EventPayload",
            "GatewayEvent",
            "EventSubscriptionReply",
            "LipSyncRmsData",
            "EmotionTagData",
            "TokenDeltaData",
            "PresenceChangedData",
            "StatusChangedData",
            // wave60 M5: previously client-used reply/request types that
            // `client.rs` decodes but the TS export silently omitted.
            "ProviderInstanceInfo",
            "ProvidersValidateReply",
            "ProviderVoiceInfo",
            "ProvidersCapabilitiesReply",
            "ProvidersLoadModelReply",
            "ProvidersDisposeReply",
            "ProvidersCatalogReply",
            "ProvidersRegistryReply",
            "ChatSendReply",
            "ChatCancelRequest",
            "ChatCancelReply",
        ] {
            assert!(
                ts.contains(&format!("export type {name}")),
                "{name} not exported"
            );
        }
    }

    #[test]
    fn core_status_reply_has_no_secret_bearing_fields() {
        let value = serde_json::to_value(CoreStatusReply {
            app: "airi-daemon".to_string(),
            version: "0.1.0".to_string(),
            core_available: true,
            store_available: true,
            store_health: "ok".to_string(),
            protocol: "airi-channel/1".to_string(),
            session_count: 0,
            message_count: 0,
        })
        .unwrap();
        let obj = value.as_object().unwrap();
        for forbidden in [
            "authToken",
            "auth_token",
            "dbusToken",
            "dbus_token",
            "apiKey",
            "api_key",
            "secret",
            "prompt",
            "config",
            "token",
            "path",
        ] {
            assert!(
                !obj.contains_key(forbidden),
                "forbidden field present: {forbidden}"
            );
        }
    }

    #[test]
    fn providers_list_reply_has_no_secret_bearing_fields() {
        let reply = ProvidersListReply {
            providers: vec![ProviderInfo {
                id: "openai".to_string(),
                kind: "openai".to_string(),
                model: "gpt-4o".to_string(),
                base_url: "https://api.openai.com/v1".to_string(),
                enabled: true,
                updated_at: 1234567890,
                instance_id: None,
                label: None,
                is_primary: false,
                config: serde_json::json!({ "base_url": "https://api.openai.com/v1", "model": "gpt-4o" }),
            }],
        };
        let value = serde_json::to_value(&reply).unwrap();
        let obj = value.as_object().unwrap();
        let providers = obj.get("providers").unwrap().as_array().unwrap();
        let provider = providers[0].as_object().unwrap();
        for forbidden in ["apiKey", "api_key", "secret", "token", "authToken"] {
            assert!(
                !provider.contains_key(forbidden),
                "forbidden field present in provider: {forbidden}"
            );
        }
    }

    #[test]
    fn provider_info_updated_at_accepts_epoch_milliseconds() {
        // Epoch milliseconds (~1.7e12) do not fit in an i32; the wire DTO must
        // keep full precision. This literal would not compile with i32.
        let ms: i64 = 1_700_000_000_000;
        let provider = ProviderInfo {
            id: "openai".to_string(),
            kind: "openai".to_string(),
            model: "gpt-4o".to_string(),
            base_url: String::new(),
            enabled: true,
            updated_at: ms,
            instance_id: None,
            label: None,
            is_primary: false,
            config: serde_json::Value::Object(serde_json::Map::new()),
        };
        let value = serde_json::to_value(&provider).unwrap();
        assert_eq!(value["updatedAt"], serde_json::json!(ms));
        let round_trip: ProviderInfo = serde_json::from_value(value).unwrap();
        assert_eq!(round_trip.updated_at, ms);
    }

    #[test]
    fn vault_status_reply_has_no_secret_bearing_fields() {
        let reply = VaultStatusReply {
            available: true,
            stats: Some(VaultStatsData {
                chats: DomainStatsData {
                    sessions: 10,
                    messages: 42,
                    bytes: 123456,
                },
                memory: MemoryStatsData {
                    summaries: 5,
                    journal_entries: 12,
                    bytes: 67890,
                },
                providers: ProviderStatsData {
                    count: 3,
                    bytes: 1024,
                },
                characters: CharacterStatsData {
                    count: 8,
                    bytes: 2048000,
                },
            }),
        };
        let value = serde_json::to_value(&reply).unwrap();
        let obj = value.as_object().unwrap();
        for forbidden in [
            "apiKey",
            "api_key",
            "secret",
            "token",
            "authToken",
            "config",
            "keys",
            "ciphertext",
        ] {
            assert!(
                !obj.contains_key(forbidden),
                "forbidden field present: {forbidden}"
            );
        }
        // Stats contain only counts and byte sizes
        let stats = obj.get("stats").unwrap().as_object().unwrap();
        let providers = stats.get("providers").unwrap().as_object().unwrap();
        assert!(providers.contains_key("count"));
        assert!(providers.contains_key("bytes"));
        assert!(!providers.contains_key("config"));
        assert!(!providers.contains_key("keys"));
    }

    #[test]
    fn session_import_status_uses_known_lowercase_strings() {
        for (status, wire) in [
            (SessionImportStatus::Applied, "applied"),
            (SessionImportStatus::Duplicate, "duplicate"),
            (SessionImportStatus::Older, "older"),
            (SessionImportStatus::Conflict, "conflict"),
        ] {
            let reply = SessionImportReply {
                status,
                revision: 1_700_000_000_123,
            };
            let value = serde_json::to_value(&reply).unwrap();
            assert_eq!(value["status"], json!(wire));
            let decoded: SessionImportReply = serde_json::from_value(value).unwrap();
            assert_eq!(decoded, reply);
        }
        // Unknown statuses are rejected at the wire boundary; no catch-all.
        let unknown = json!({ "status": "unknown", "revision": 1 });
        assert!(serde_json::from_value::<SessionImportReply>(unknown).is_err());
    }

    #[test]
    fn chat_send_legacy_request_defaults_to_no_attachments() {
        let decoded: ChatSendRequest =
            serde_json::from_value(json!({ "sessionId": "s1", "content": "hi" })).unwrap();
        assert_eq!(decoded.session_id, "s1");
        assert_eq!(decoded.content, "hi");
        assert!(!decoded.gen_ui);
        assert!(decoded.persona.is_none());
        assert!(decoded.scene_hint.is_none());
        assert!(decoded.attachments.is_empty());
        // Legacy text-only requests stay byte-identical on the wire.
        let value = serde_json::to_value(&decoded).unwrap();
        assert!(value.get("attachments").is_none());
        assert!(value.get("persona").is_none());
        assert!(value.get("sceneHint").is_none());
        assert!(!decoded.trigger_only);
        assert!(value.get("triggerOnly").is_none());
    }

    #[test]
    fn chat_send_explicit_null_attachments_default_to_empty() {
        let decoded: ChatSendRequest = serde_json::from_value(json!({
            "sessionId": "s1",
            "content": "hi",
            "attachments": null,
        }))
        .unwrap();
        assert!(decoded.attachments.is_empty());
        // Both omission and explicit null serialize without the key.
        assert!(serde_json::to_value(&decoded)
            .unwrap()
            .get("attachments")
            .is_none());
    }

    #[test]
    fn chat_send_scene_hint_round_trips_and_omits_when_absent() {
        let decoded: ChatSendRequest = serde_json::from_value(json!({
            "sessionId": "s1",
            "content": "hi",
            "sceneHint": "Current Scene: Cyber Cafe (Vibe: Neon lights)",
        }))
        .unwrap();
        assert_eq!(
            decoded.scene_hint.as_deref(),
            Some("Current Scene: Cyber Cafe (Vibe: Neon lights)")
        );
        let value = serde_json::to_value(&decoded).unwrap();
        assert_eq!(
            value["sceneHint"],
            json!("Current Scene: Cyber Cafe (Vibe: Neon lights)")
        );
    }

    #[test]
    fn chat_send_trigger_only_round_trips() {
        let decoded: ChatSendRequest = serde_json::from_value(json!({
            "sessionId": "s1",
            "content": "",
            "triggerOnly": true,
        }))
        .unwrap();
        assert!(decoded.trigger_only);
        let value = serde_json::to_value(&decoded).unwrap();
        assert_eq!(value["triggerOnly"], json!(true));
    }

    #[test]
    fn stt_transcribe_request_defaults_omit_optional_keys() {
        let blank: SttTranscribeRequest = serde_json::from_value(json!({})).unwrap();
        assert!(blank.provider_id.is_none());
        assert!(blank.model.is_none());
        let value = serde_json::to_value(&blank).unwrap();
        assert!(value.get("providerId").is_none());
        assert!(value.get("model").is_none());
    }

    #[test]
    fn stt_transcribe_request_hints_use_camel_case() {
        let full: SttTranscribeRequest = serde_json::from_value(json!({
            "providerId": "openai-audio-transcription",
            "model": "whisper-1",
        }))
        .unwrap();
        assert_eq!(
            full.provider_id.as_deref(),
            Some("openai-audio-transcription")
        );
        assert_eq!(full.model.as_deref(), Some("whisper-1"));
        let value = serde_json::to_value(&full).unwrap();
        assert_eq!(value["providerId"], json!("openai-audio-transcription"));
        assert_eq!(value["model"], json!("whisper-1"));
        let round: SttTranscribeRequest = serde_json::from_value(value).unwrap();
        assert_eq!(round, full);
    }

    #[test]
    fn control_strip_dispatch_request_defaults_omit_optional_keys() {
        let decoded: ControlStripDispatchRequest =
            serde_json::from_value(json!({ "action": "stage" })).unwrap();
        assert_eq!(decoded.action, "stage");
        assert!(decoded.visible.is_none());
        let value = serde_json::to_value(&decoded).unwrap();
        assert_eq!(value, json!({ "action": "stage" }));
        assert!(value.get("visible").is_none());
    }

    #[test]
    fn control_strip_dispatch_round_trip_uses_camel_case() {
        let request: ControlStripDispatchRequest = serde_json::from_value(json!({
            "action": "caption",
            "visible": false,
        }))
        .unwrap();
        assert_eq!(request.action, "caption");
        assert_eq!(request.visible, Some(false));
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["action"], json!("caption"));
        assert_eq!(value["visible"], json!(false));
        let round: ControlStripDispatchRequest = serde_json::from_value(value).unwrap();
        assert_eq!(round, request);

        let reply = ControlStripDispatchReply {
            action: "stage".to_string(),
            visible: true,
        };
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            json!({ "action": "stage", "visible": true })
        );
    }

    #[test]
    fn chat_send_attachment_descriptors_use_camel_case_keys() {
        let request = ChatSendRequest {
            session_id: "s1".into(),
            content: "look".into(),
            gen_ui: false,
            persona: None,
            attachments: vec![AttachmentDescriptor {
                mime_type: "image/png".into(),
                data: "aGVsbG8=".into(),
                file_name: Some("shot.png".into()),
                url: Some("file:///shot.png".into()),
            }],
            tools_enabled: None,
            trigger_only: false,
            scene_hint: None,
        };
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(
            value["attachments"][0],
            json!({
                "mimeType": "image/png",
                "data": "aGVsbG8=",
                "fileName": "shot.png",
                "url": "file:///shot.png",
            })
        );
        let decoded: ChatSendRequest = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, request);
    }

    #[test]
    fn llm_complete_request_defaults_omit_optional_keys() {
        let decoded: LlmCompleteRequest = serde_json::from_value(json!({
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .unwrap();
        assert_eq!(decoded.messages.len(), 1);
        assert_eq!(decoded.messages[0].role, "user");
        assert_eq!(decoded.messages[0].content, "hi");
        assert!(decoded.provider_id.is_none());
        assert!(decoded.model.is_none());
        assert!(decoded.schema.is_none());
        assert!(decoded.response_format.is_none());
        assert!(decoded.temperature.is_none());
        assert!(decoded.max_tokens.is_none());
        assert!(decoded.timeout_ms.is_none());
        let value = serde_json::to_value(&decoded).unwrap();
        assert!(value.get("providerId").is_none());
        assert!(value.get("responseFormat").is_none());
        assert!(value.get("maxTokens").is_none());
        assert!(value.get("timeoutMs").is_none());
    }

    #[test]
    fn llm_complete_request_full_round_trip() {
        let decoded: LlmCompleteRequest = serde_json::from_value(json!({
            "providerId": "openai",
            "model": "gpt-4o-mini",
            "messages": [
                { "role": "system", "content": "Be terse." },
                { "role": "user", "content": "Hi" },
            ],
            "schema": { "type": "object", "properties": { "ok": { "type": "boolean" } } },
            "responseFormat": "json",
            "temperature": 0.2,
            "maxTokens": 512,
            "timeoutMs": 15000,
        }))
        .unwrap();
        assert_eq!(decoded.provider_id.as_deref(), Some("openai"));
        assert_eq!(decoded.model.as_deref(), Some("gpt-4o-mini"));
        assert_eq!(decoded.messages.len(), 2);
        assert!(decoded.schema.is_some());
        assert_eq!(decoded.response_format.as_deref(), Some("json"));
        assert_eq!(decoded.temperature, Some(0.2));
        assert_eq!(decoded.max_tokens, Some(512));
        assert_eq!(decoded.timeout_ms, Some(15000));
        let value = serde_json::to_value(&decoded).unwrap();
        assert_eq!(value["providerId"], json!("openai"));
        assert_eq!(value["responseFormat"], json!("json"));
        assert_eq!(value["maxTokens"], json!(512));
        assert_eq!(value["timeoutMs"], json!(15000));
        let round: LlmCompleteRequest = serde_json::from_value(value).unwrap();
        assert_eq!(round, decoded);
    }

    #[test]
    fn llm_complete_reply_omits_json_when_absent() {
        let reply = LlmCompleteReply {
            text: "hello".into(),
            json: None,
            finish_reason: Some("stop".into()),
            provider_id: "openai".into(),
            model: "gpt-4o-mini".into(),
        };
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["text"], json!("hello"));
        assert!(value.get("json").is_none());
        assert_eq!(value["finishReason"], json!("stop"));
        assert_eq!(value["providerId"], json!("openai"));
        assert_eq!(value["model"], json!("gpt-4o-mini"));
        let decoded: LlmCompleteReply = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, reply);

        let with_json = LlmCompleteReply {
            text: "{\"ok\":true}".into(),
            json: Some(json!({ "ok": true })),
            finish_reason: None,
            provider_id: "openai".into(),
            model: "gpt-4o-mini".into(),
        };
        let value = serde_json::to_value(&with_json).unwrap();
        assert_eq!(value["json"], json!({ "ok": true }));
        assert!(value.get("finishReason").is_none());
    }

    #[test]
    fn vision_describe_wire_shapes_use_camel_case() {
        let req: VisionDescribeRequest = serde_json::from_value(json!({
            "imageB64": "aGVsbG8=",
            "mimeType": "image/png",
        }))
        .unwrap();
        assert_eq!(req.image_b64, "aGVsbG8=");
        assert_eq!(req.mime_type, "image/png");
        assert!(req.provider_id.is_none());
        assert!(req.model.is_none());
        assert!(req.prompt.is_none());
        assert!(req.timeout_ms.is_none());
        let value = serde_json::to_value(&req).unwrap();
        assert_eq!(value["imageB64"], json!("aGVsbG8="));
        assert_eq!(value["mimeType"], json!("image/png"));
        assert!(value.get("providerId").is_none());
        assert!(value.get("prompt").is_none());
        assert!(value.get("timeoutMs").is_none());

        let full: VisionDescribeRequest = serde_json::from_value(json!({
            "providerId": "openai",
            "model": "gpt-4o-mini",
            "imageB64": "aGVsbG8=",
            "mimeType": "image/jpeg",
            "prompt": "Describe it",
            "timeoutMs": 45000,
        }))
        .unwrap();
        let value = serde_json::to_value(&full).unwrap();
        assert_eq!(value["providerId"], json!("openai"));
        assert_eq!(value["mimeType"], json!("image/jpeg"));
        assert_eq!(value["prompt"], json!("Describe it"));
        assert_eq!(value["timeoutMs"], json!(45000));
        let round: VisionDescribeRequest = serde_json::from_value(value).unwrap();
        assert_eq!(round, full);

        let reply = VisionDescribeReply {
            caption: "a cat".into(),
            finish_reason: None,
            provider_id: "openai".into(),
            model: "gpt-4o-mini".into(),
        };
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["caption"], json!("a cat"));
        assert!(value.get("finishReason").is_none());
        assert_eq!(value["providerId"], json!("openai"));
        let decoded: VisionDescribeReply = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, reply);
    }

    #[test]
    fn persona_prompt_join_uses_fixed_section_order() {
        let persona = PersonaPrompt {
            system_prompt: Some("SYS".into()),
            nickname: Some("Ari".into()),
            description: Some("DESC".into()),
            personality: Some("PLAY".into()),
            scenario: Some("SCENE".into()),
            greetings: Some(vec!["Hi!".into(), "Hello!".into()]),
            acting_directives: Some(vec!["ACT1".into(), "ACT2".into()]),
            artistry_instruction: Some("ART".into()),
            text_journal_instruction: Some("JOURNAL".into()),
            sandbox_instruction: Some("SANDBOX".into()),
            dating_sim_premise: Some("PREMISE".into()),
            dating_sim_appearances: Some("LOOKS".into()),
            dating_sim_scene: Some("PLACE".into()),
        };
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
        assert_eq!(persona.join(), expected);
        assert!(
            expected.contains("The setting and location for this encounter is: PLACE"),
            "scene prefix must mirror TS buildSystemPrompt"
        );

        // Empty and absent sections are skipped; the order never changes.
        let blank = PersonaPrompt {
            system_prompt: None,
            nickname: None,
            description: None,
            personality: None,
            scenario: None,
            greetings: None,
            acting_directives: None,
            artistry_instruction: None,
            text_journal_instruction: None,
            sandbox_instruction: None,
            dating_sim_premise: None,
            dating_sim_appearances: None,
            dating_sim_scene: None,
        };
        assert_eq!(blank.join(), "");
        let sparse = PersonaPrompt {
            nickname: Some("".into()),
            greetings: Some(vec![String::new(), "Hey".into()]),
            acting_directives: Some(vec![String::new(), "DIRECTIVE".into()]),
            dating_sim_scene: Some("ONLY".into()),
            ..blank
        };
        assert_eq!(
            sparse.join(),
            "Greetings / Dialog Starters:\n- \n- Hey\nDIRECTIVE\nThe setting and location for this encounter is: ONLY"
        );
    }

    #[test]
    fn persona_prompt_denies_unknown_fields_at_the_wire_boundary() {
        for payload in [
            json!({ "system": "override" }),
            json!({ "a2ui": true }),
            json!({ "genUi": true }),
            json!({ "systemPrompt": { "nested": "injection" } }),
        ] {
            assert!(
                serde_json::from_value::<PersonaPrompt>(payload.clone()).is_err(),
                "persona must reject unknown/mistyped key: {payload}"
            );
        }
    }

    #[test]
    fn stream_cursor_roundtrip_and_none_omission() {
        let c = StreamCursor { epoch: 7, seq: 42 };
        let v = serde_json::to_value(c).unwrap();
        let dec: StreamCursor = serde_json::from_value(v).unwrap();
        assert_eq!(dec, c);
        let d = ChatDelta {
            session_id: "s".into(),
            message_id: "m".into(),
            delta: "hi".into(),
            index: 0,
            final_: false,
            cursor: None,
        };
        let dv = serde_json::to_value(&d).unwrap();
        assert!(dv.get("cursor").is_none());
        let dd: ChatDelta = serde_json::from_value(dv).unwrap();
        assert_eq!(dd, d);
        let d2 = ChatDelta {
            cursor: Some(c),
            ..d
        };
        let dv2 = serde_json::to_value(&d2).unwrap();
        assert_eq!(dv2["cursor"], json!({"epoch": 7, "seq": 42}));
        let dd2: ChatDelta = serde_json::from_value(dv2).unwrap();
        assert_eq!(dd2, d2);
    }
    #[test]
    fn dating_sim_generate_narrative_request_camel_case_and_defaults() {
        let decoded: DatingSimGenerateNarrativeRequest =
            serde_json::from_value(json!({ "context": "A quiet cafe." })).unwrap();
        assert_eq!(decoded.context, "A quiet cafe.");
        assert!(decoded.character_id.is_none());
        assert!(decoded.universe_id.is_none());
        assert!(decoded.mood.is_none());
        assert!(decoded.intimacy.is_none());
        let value = serde_json::to_value(&decoded).unwrap();
        assert!(value.get("characterId").is_none());
        assert!(value.get("universeId").is_none());
        assert!(value.get("mood").is_none());
        assert!(value.get("intimacy").is_none());
        assert_eq!(value["context"], json!("A quiet cafe."));

        let full: DatingSimGenerateNarrativeRequest = serde_json::from_value(json!({
            "characterId": "c1",
            "universeId": "u1",
            "context": "ctx",
            "mood": 42.5,
            "intimacy": 10.0,
        }))
        .unwrap();
        assert_eq!(full.character_id.as_deref(), Some("c1"));
        assert_eq!(full.universe_id.as_deref(), Some("u1"));
        assert_eq!(full.mood, Some(42.5));
        assert_eq!(full.intimacy, Some(10.0));
        let value = serde_json::to_value(&full).unwrap();
        assert_eq!(value["characterId"], json!("c1"));
        assert_eq!(value["universeId"], json!("u1"));
        assert_eq!(value["mood"], json!(42.5));
        let round: DatingSimGenerateNarrativeRequest = serde_json::from_value(value).unwrap();
        assert_eq!(round, full);
    }

    #[test]
    fn dating_sim_generate_narrative_reply_round_trip() {
        let reply = DatingSimGenerateNarrativeReply {
            subtitle: "She smiles.".into(),
            choices: vec!["Ask about her day".into(), "Offer tea".into()],
            provider_id: "openai".into(),
            model: "gpt-4o-mini".into(),
        };
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["subtitle"], json!("She smiles."));
        assert_eq!(value["choices"], json!(["Ask about her day", "Offer tea"]));
        assert_eq!(value["providerId"], json!("openai"));
        assert_eq!(value["model"], json!("gpt-4o-mini"));
        let decoded: DatingSimGenerateNarrativeReply = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, reply);
    }
    #[test]
    fn stt_session_connect_request_camel_case_and_defaults() {
        let blank: SttSessionConnectRequest = serde_json::from_value(json!({})).unwrap();
        assert!(blank.provider_id.is_none());
        assert!(blank.model.is_none());
        assert!(blank.language.is_none());
        let value = serde_json::to_value(&blank).unwrap();
        assert_eq!(value, json!({}));
        let full: SttSessionConnectRequest = serde_json::from_value(json!({
            "providerId": "deepgram-transcription",
            "model": "nova-3",
            "language": "en",
        }))
        .unwrap();
        assert_eq!(full.provider_id.as_deref(), Some("deepgram-transcription"));
        let value = serde_json::to_value(&full).unwrap();
        assert_eq!(value["providerId"], json!("deepgram-transcription"));
        assert_eq!(value["model"], json!("nova-3"));
        let round: SttSessionConnectRequest = serde_json::from_value(value).unwrap();
        assert_eq!(round, full);
    }

    #[test]
    fn stt_session_send_and_close_round_trip() {
        let send = SttSessionSendRequest {
            session_id: "s1".into(),
            audio: "AAE=".into(),
        };
        let value = serde_json::to_value(&send).unwrap();
        assert_eq!(value["sessionId"], json!("s1"));
        let decoded: SttSessionSendRequest = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, send);
        let reply = SttSessionConnectReply {
            session_id: "s1".into(),
            connected: true,
            provider_id: "deepgram-transcription".into(),
            model: "nova-3".into(),
        };
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["providerId"], json!("deepgram-transcription"));
        let decoded: SttSessionConnectReply = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, reply);
        assert_eq!(EventTopic::SttSessionFrame.as_str(), "stt_session.frame");
        assert!("stt_session.frame".parse::<EventTopic>().unwrap() == EventTopic::SttSessionFrame);
        assert!(EventTopic::SttSessionFrame.is_realtime());
        assert!(EventTopic::ALL.contains(&EventTopic::SttSessionFrame));
    }

    #[test]
    fn stt_session_frame_payload_round_trip_and_kind_names() {
        let data = SttSessionFrameData {
            session_id: "s1".into(),
            kind: SttSessionFrameKind::Interim,
            text: "hello".into(),
            error: None,
            seq: 0,
            ts_ms: 0,
        };
        let value = serde_json::to_value(&data).unwrap();
        assert_eq!(value["kind"], json!("interim"));
        assert_eq!(value["sessionId"], json!("s1"));
        assert!(value.get("error").is_none());
        let decoded: SttSessionFrameData = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, data);
        let err = SttSessionFrameData {
            kind: SttSessionFrameKind::Error,
            error: Some("boom".into()),
            ..data.clone()
        };
        let value = serde_json::to_value(&err).unwrap();
        assert_eq!(value["kind"], json!("error"));
        assert_eq!(value["error"], json!("boom"));
        let decoded: SttSessionFrameData = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, err);
        // Untagged dispatch: the frame must decode as its own variant, not
        // collapse into an earlier payload shape.
        let payload: EventPayload =
            serde_json::from_value(serde_json::to_value(&data).unwrap()).unwrap();
        assert_eq!(payload.topic(), EventTopic::SttSessionFrame);
    }
}
