// SPDX-License-Identifier: MIT

//! Daemon-side façade over the `anima-channel` Wave 0 event bus.
//!
//! Every daemon service publishes through [`EventPublisher`] instead of
//! importing channel wire types directly. The wrapper builds the typed
//! payloads (with `seq`/`ts_ms` left at `0` — [`EventBus::publish`] stamps the
//! process-wide monotonic sequence and unix-millisecond timestamp) and fans
//! out to subscribed connection lanes. Publishing never touches a socket.
//!
//! One publisher is owned by [`crate::gateway::Gateway`] and cloned into each
//! bind and each D-Bus handler, so every clone shares the same bus and the
//! same coarse-health dedupe state. This is what keeps rebinds from emitting
//! stale events and stops `core.status` RPCs from echoing an unchanged health
//! snapshot as a fresh "change".

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anima_channel::{EventBus, EventPayload, EventTopic, GatewayEvent, CANONICAL_EMOTION_KEYS};
use serde_json::Value;

/// Neutral actor used when a cue arrives without an explicit `actor=` field.
/// The daemon has no card/actor registry on this path yet; renderers treat the
/// id as an opaque routing key, never as a morph name or DSL command.
const DEFAULT_ACTOR_ID: &str = "default";
/// Bound the incremental marker buffer so an unterminated model marker cannot
/// grow publisher state without limit. Markers longer than this are dropped.
const MAX_PENDING_CUE_LEN: usize = 1024;

/// Broad class of an `emotion.tag` cue, mirrored from the channel wire
/// vocabulary so a future audio/expression service never imports
/// `anima_channel::CueKind` (or any channel type) to publish a cue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonCueKind {
    /// Facial expression / emotion key.
    Emotion,
    /// Body motion — must not be dispatched to a facial morph.
    Motion,
    /// Visual effect — must not be dispatched to a facial morph.
    Vfx,
}

impl From<DaemonCueKind> for anima_channel::CueKind {
    fn from(value: DaemonCueKind) -> Self {
        match value {
            DaemonCueKind::Emotion => Self::Emotion,
            DaemonCueKind::Motion => Self::Motion,
            DaemonCueKind::Vfx => Self::Vfx,
        }
    }
}

/// Last published coarse-health snapshot: `(core_available, store_available,
/// store_health)`. Compared by value so a repeated, unchanged health reading
/// is not reported as a new `status.changed` event.
type StatusKey = (bool, bool, String);

/// Cloneable publisher handle shared by all daemon services.
///
/// Clones share both the underlying [`EventBus`] and the dedupe state (via
/// `Arc`), so publishing from one clone is visible to every subscriber lane
/// registered on the server's bus.
#[derive(Clone)]
pub struct EventPublisher {
    bus: EventBus,
    last_status: Arc<Mutex<Option<StatusKey>>>,
    /// Incremental ACT-marker state shared by all clones, keyed by the
    /// publishing turn so concurrent turns of one session cannot parse into
    /// one another's `<|ACT:…|>` buffer. Entries are removed on a terminal
    /// delta or when the turn is cancelled/errored.
    cue_parsers: Arc<Mutex<HashMap<TurnKey, CueParser>>>,
}

/// Identity of one assistant turn. `message_id` comes from the token stream;
/// a terminal cancel/error before the first delta carries an empty id, so
/// `(session_id, message_id)` identifies that terminal notification.
type TurnKey = (String, String);

/// One renderer-neutral acting cue extracted from a streamed ACT marker.
#[derive(Debug, Clone, PartialEq)]
struct ActCue {
    actor_id: String,
    kind: DaemonCueKind,
    tag: String,
    intensity: f32,
    duration_ms: Option<u64>,
}

/// Bounded, per-turn ACT/ACTOR tokenizer. Plain text is never accumulated.
#[derive(Debug, Default)]
struct CueParser {
    pending: String,
    actor_id: Option<String>,
    quote: Option<char>,
    escaped: bool,
    last_pipe: bool,
    dropping: bool,
}

impl CueParser {
    fn feed(&mut self, delta: &str, final_: bool) -> Vec<ActCue> {
        let mut cues = Vec::new();
        for ch in delta.chars() {
            if self.pending.is_empty() && !self.dropping {
                if ch == '<' {
                    self.pending.push(ch);
                }
                continue;
            }
            if self.pending == "<" && ch != '|' {
                self.pending.clear();
                if ch == '<' {
                    self.pending.push(ch);
                }
                continue;
            }
            let closed = self.quote.is_none() && (ch == '>' || (ch == '}' && self.last_pipe));
            if closed {
                if !self.dropping {
                    let end = self.pending.len() - usize::from(self.last_pipe);
                    let marker = &self.pending[2..end];
                    if let Some(separator) = marker.find(|c: char| c == ':' || c.is_ascii_whitespace()) {
                        let (name, body) = marker.split_at(separator);
                        let body = body[1..].trim();
                        if name.eq_ignore_ascii_case("ACTOR") && is_safe_tag(body) {
                            self.actor_id = Some(body.to_string());
                        } else if name.eq_ignore_ascii_case("ACT") {
                            cues.extend(parse_act_body_for_actor(
                                body,
                                self.actor_id.as_deref().unwrap_or(DEFAULT_ACTOR_ID),
                            ));
                        }
                    }
                }
                self.pending.clear();
                self.dropping = false;
                self.last_pipe = false;
                continue;
            }
            if self.escaped {
                self.escaped = false;
            } else if let Some(quote) = self.quote {
                if ch == '\\' {
                    self.escaped = true;
                } else if ch == quote {
                    self.quote = None;
                }
            } else if ch == '"' || ch == '\'' {
                self.quote = Some(ch);
            }
            self.last_pipe = ch == '|';
            if !self.dropping {
                if self.pending.len() + ch.len_utf8() > MAX_PENDING_CUE_LEN {
                    self.pending.clear();
                    self.dropping = true;
                } else {
                    self.pending.push(ch);
                }
            }
        }
        if final_ {
            self.pending.clear();
            self.actor_id = None;
            self.quote = None;
            self.escaped = false;
            self.last_pipe = false;
            self.dropping = false;
        }
        cues
    }
}

#[cfg(test)]
fn parse_act_body(body: &str) -> Vec<ActCue> {
    parse_act_body_for_actor(body, DEFAULT_ACTOR_ID)
}

/// Only grounded kind/tag fields are executable. JSON `call`, camera, outfit,
/// and other arbitrary keys never become tools or renderer commands.
fn parse_act_body_for_actor(body: &str, active_actor: &str) -> Vec<ActCue> {
    let json = serde_json::from_str::<Value>(body)
        .or_else(|_| serde_json::from_str::<Value>(&format!("{{{body}}}")));
    if let Ok(Value::Object(object)) = json {
        let actor = object
            .get("actor")
            .and_then(Value::as_str)
            .filter(|actor| is_safe_tag(actor))
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| active_actor.to_string());
        let duration_ms = json_duration(&object);
        let mut cues = Vec::new();
        for (key, kind) in [
            ("emotion", DaemonCueKind::Emotion),
            ("motion", DaemonCueKind::Motion),
            ("vfx", DaemonCueKind::Vfx),
            ("aura", DaemonCueKind::Vfx),
        ] {
            let Some(value) = object.get(key) else { continue };
            let name = value.as_str().or_else(|| value.get("name")?.as_str());
            let Some(name) = name.filter(|name| is_safe_tag(name)) else { continue };
            let lower = name.to_ascii_lowercase();
            let tag = if kind == DaemonCueKind::Emotion && CANONICAL_EMOTION_KEYS.contains(&lower.as_str()) {
                lower
            } else {
                name.to_string()
            };
            if cues.iter().any(|cue: &ActCue| cue.kind == kind && cue.tag == tag) {
                continue;
            }
            cues.push(ActCue {
                actor_id: actor.clone(),
                kind,
                tag,
                intensity: value
                    .get("intensity")
                    .and_then(finite_json_number)
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0) as f32,
                duration_ms: value.as_object().and_then(json_duration).or(duration_ms),
            });
        }
        return cues;
    }
    // Malformed JSON is not short-form text: never fish executable fields out
    // of a broken object or an arbitrary nested `call` body.
    if body.trim_start().starts_with(['{', '[', '"']) {
        return Vec::new();
    }
    let mut kind_and_tag: Vec<(DaemonCueKind, String)> = Vec::new();
    let mut actor_id = active_actor.to_string();
    let mut intensity = 0.7_f32;
    let mut duration_ms = None;
    let mut explicit_ms = None;
    for (key, value) in short_act_fields(body) {
        match key.to_ascii_lowercase().as_str() {
            "emotion" | "motion" | "vfx" | "aura" => {
                let kind = match key.to_ascii_lowercase().as_str() {
                    "motion" => DaemonCueKind::Motion,
                    "vfx" | "aura" => DaemonCueKind::Vfx,
                    _ => DaemonCueKind::Emotion,
                };
                if let Some(tag) = normalize_cue_tag(value, kind) {
                    if !kind_and_tag.contains(&(kind, tag.clone())) {
                        kind_and_tag.push((kind, tag));
                    }
                }
            }
            "actor" if is_safe_tag(value) => actor_id = value.to_ascii_lowercase(),
            "intensity" => {
                if let Ok(parsed) = value.parse::<f32>() {
                    if parsed.is_finite() {
                        intensity = parsed.clamp(0.0, 1.0);
                    }
                }
            }
            "duration" => duration_ms = value.parse::<f64>().ok().and_then(seconds_to_ms),
            "duration_ms" => explicit_ms = value.parse::<u64>().ok().map(|ms| ms.min(60_000)),
            _ => {}
        }
    }
    kind_and_tag.into_iter().map(|(kind, tag)| ActCue {
        actor_id: actor_id.clone(), kind, tag, intensity,
        duration_ms: explicit_ms.or(duration_ms),
    }).collect()
}

fn finite_json_number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str()?.parse().ok()).filter(|number| number.is_finite())
}

fn seconds_to_ms(seconds: f64) -> Option<u64> {
    (seconds.is_finite() && (0.0..=60.0).contains(&seconds))
        .then(|| (seconds * 1000.0).round() as u64)
}

fn json_duration(object: &serde_json::Map<String, Value>) -> Option<u64> {
    object.get("duration_ms").and_then(finite_json_number)
        .filter(|ms| *ms >= 0.0).map(|ms| ms.min(60_000.0).round() as u64)
        .or_else(|| object.get("duration").and_then(finite_json_number).and_then(seconds_to_ms))
}

/// Quoted/unquoted short attributes with `:` or `=`, comma or whitespace
/// separators. Borrow slices from the bounded body instead of copying values.
fn short_act_fields(mut body: &str) -> Vec<(&str, &str)> {
    let mut fields = Vec::new();
    while !body.is_empty() {
        body = body.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
        let key_end = body.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(body.len());
        let key = &body[..key_end];
        body = body[key_end..].trim_start();
        if key.is_empty() || !body.starts_with(['=', ':']) {
            break;
        }
        body = body[1..].trim_start();
        let (value, rest) = if body.starts_with(['"', '\'']) {
            let quote = body.as_bytes()[0] as char;
            let end = body[1..].find(quote).map(|end| end + 1).unwrap_or(body.len());
            (&body[1..end], &body[(end + 1).min(body.len())..])
        } else {
            let end = body.find(|c: char| c == ',' || c.is_ascii_whitespace()).unwrap_or(body.len());
            (&body[..end], &body[end..])
        };
        fields.push((key, value.trim()));
        body = rest;
    }
    fields
}

fn is_safe_tag(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn normalize_cue_tag(value: &str, kind: DaemonCueKind) -> Option<String> {
    if !is_safe_tag(value) {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    if kind == DaemonCueKind::Emotion {
        if let Some(canonical) = CANONICAL_EMOTION_KEYS.iter().find(|key| **key == lower) {
            return Some((*canonical).to_string());
        }
    }
    Some(lower)
}

impl std::fmt::Debug for EventPublisher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventPublisher")
            .field("subscribers", &self.bus.subscriber_count())
            .field("last_status", &self.last_status)
            .finish_non_exhaustive()
    }
}

impl EventPublisher {
    /// Wrap an externally owned bus.
    pub fn new(bus: EventBus) -> Self {
        Self {
            bus,
            last_status: Arc::new(Mutex::new(None)),
            cue_parsers: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Borrow the underlying bus (for diagnostics and server injection).
    pub fn bus(&self) -> &EventBus {
        &self.bus
    }

    fn publish(&self, topic: EventTopic, data: EventPayload, id: Option<Value>) {
        let event = GatewayEvent::new(topic, data);
        let event = match id {
            Some(id) => event.with_id(id),
            None => event,
        };
        self.bus.publish(event);
    }

    /// Publish a coarse, secret-free core-health snapshot.
    ///
    /// Returns `true` when the snapshot was actually published and `false`
    /// when it matched the last published value (a misleading repeat). The
    /// payload mirrors `CoreStatusReply`: no tokens, paths, prompts or config.
    pub fn status_changed(
        &self,
        core_available: bool,
        store_available: bool,
        store_health: impl Into<String>,
        id: Option<Value>,
    ) -> bool {
        let store_health = store_health.into();
        let key: StatusKey = (core_available, store_available, store_health.clone());
        {
            let mut last = self
                .last_status
                .lock()
                .expect("event publisher status lock poisoned");
            if last.as_ref() == Some(&key) {
                return false;
            }
            *last = Some(key);
        }
        self.publish(
            EventTopic::StatusChanged,
            EventPayload::StatusChanged(anima_channel::StatusChangedData {
                core_available,
                store_available,
                store_health,
                seq: 0,
                ts_ms: 0,
            }),
            id,
        );
        true
    }

    /// Publish a notice that a settings section changed on the daemon side.
    ///
    /// Carries only the section name: clients must re-read through
    /// `settings.get` rather than trusting values in the event.
    pub fn settings_changed(&self, section: impl Into<String>) {
        self.publish(
            EventTopic::SettingsChanged,
            EventPayload::SettingsChanged(anima_channel::SettingsChangedData {
                section: section.into(),
                seq: 0,
                ts_ms: 0,
            }),
            None,
        );
    }

    /// Publish a connectivity/availability transition for `subject`.
    pub fn presence_changed(
        &self,
        subject: impl Into<String>,
        state: impl Into<String>,
        id: Option<Value>,
    ) {
        self.publish(
            EventTopic::PresenceChanged,
            EventPayload::PresenceChanged(anima_channel::PresenceChangedData {
                subject: subject.into(),
                state: state.into(),
                seq: 0,
                ts_ms: 0,
            }),
            id,
        );
    }

    /// Publish one streamed chat token and any renderer-neutral ACT cues that
    /// the token completes. The gateway's `chat.send` pump already calls this
    /// on every real LLM delta, so ACT markers in production model output
    /// become `emotion.tag` events without the gateway importing wire types.
    ///
    /// The raw token is still published verbatim; only the derived cue is
    /// normalized, bounded and secret-free (identifier-shaped tag, no text,
    /// no provider data). A marker split across deltas is buffered until its
    /// `|>` terminator arrives; an unterminated marker is dropped at `final_`
    /// or on an explicit `cancelled`/`error` terminal reason.
    #[allow(clippy::too_many_arguments)] // event fields mirror the wire payload schema
    pub fn token_delta(
        &self,
        session_id: impl Into<String>,
        message_id: impl Into<String>,
        delta: impl Into<String>,
        index: u64,
        final_: bool,
        reason: Option<String>,
        id: Option<Value>,
    ) {
        let session_id = session_id.into();
        let message_id = message_id.into();
        let delta = delta.into();
        self.publish(
            EventTopic::TokenDelta,
            EventPayload::TokenDelta(anima_channel::TokenDeltaData {
                session_id: session_id.clone(),
                message_id: message_id.clone(),
                delta: delta.clone(),
                index,
                final_,
                seq: 0,
                ts_ms: 0,
                reason: reason.clone(),
            }),
            id.clone(),
        );

        // Explicit error/cancel deltas are terminal too: they may arrive
        // without `final_`, and must not strand a half-parsed marker.
        let terminal = final_ || matches!(reason.as_deref(), Some("cancelled" | "error"));
        let turn: TurnKey = (session_id.clone(), message_id);
        let cues = {
            let mut parsers = self
                .cue_parsers
                .lock()
                .expect("event publisher cue parser lock poisoned");
            let cues = parsers
                .entry(turn.clone())
                .or_default()
                .feed(&delta, terminal);
            if terminal {
                if reason.as_deref() == Some("cancelled") && turn.1.is_empty() {
                    // `chat.cancel` publishes a session-level terminal with no
                    // message id: clear every turn of that session.
                    parsers.retain(|(session, _), _| session != &turn.0);
                } else {
                    parsers.remove(&turn);
                }
            }
            cues
        };
        for cue in cues {
            self.emotion_tag(
                Some(session_id.clone()),
                cue.actor_id,
                cue.tag,
                cue.kind,
                cue.intensity,
                cue.duration_ms,
                id.clone(),
            );
        }
    }

    /// Publish one discrete expression cue for an actor.
    ///
    /// `session_id` is `Some` for cues derived from a chat turn; renderers use
    /// it to ignore cues from sessions other than the active one.
    #[allow(clippy::too_many_arguments)] // event fields mirror the wire payload schema
    pub fn emotion_tag(
        &self,
        session_id: Option<String>,
        actor_id: impl Into<String>,
        tag: impl Into<String>,
        kind: DaemonCueKind,
        intensity: f32,
        duration_ms: Option<u64>,
        id: Option<Value>,
    ) {
        self.publish(
            EventTopic::EmotionTag,
            EventPayload::EmotionTag(anima_channel::EmotionTagData {
                session_id,
                actor_id: actor_id.into(),
                tag: tag.into(),
                kind: kind.into(),
                intensity,
                duration_ms,
                seq: 0,
                ts_ms: 0,
            }),
            id,
        );
    }

    /// Publish one verbatim `live_session.*` relay frame (daemon→client).
    ///
    /// The payload is one upstream Gemini Bidi message, forwarded
    /// unchanged; upstream socket errors travel here too as
    /// `{"error": "..."}` text so clients see one uniform shape.
    pub fn live_session_frame(&self, session_id: impl Into<String>, message: impl Into<String>) {
        self.publish(
            EventTopic::LiveSessionFrame,
            EventPayload::LiveSessionFrame(anima_channel::LiveSessionFrameData {
                session_id: session_id.into(),
                message: message.into(),
                seq: 0,
                ts_ms: 0,
            }),
            None,
        );
    }

    /// Publish one ACP permission request for the gateway (wave61 F2
    /// wiring) on the dedicated `acp.event` topic. Clients answer with the
    /// gated `acp.answer_permission` verb.
    pub fn acp_permission(&self, request: anima_acp::PermissionRequest) {
        self.publish(
            EventTopic::AcpEvent,
            EventPayload::AcpEvent(anima_channel::AcpEventData {
                kind: anima_channel::AcpEventKind::Permission,
                session_id: request.session_id,
                request_id: Some(request.request_id),
                tool_call: Some(request.tool_call),
                options: Some(
                    request
                        .options
                        .into_iter()
                        .map(|o| anima_channel::AcpPermissionOption {
                            option_id: o.option_id,
                            name: o.name,
                            kind: o.kind,
                        })
                        .collect(),
                ),
                update_kind: None,
                text: None,
                seq: 0,
                ts_ms: 0,
            }),
            None,
        );
    }

    /// Publish one ACP streamed prompt update (wave61 F2 wiring) on the
    /// same `acp.event` topic as [`Self::acp_permission`].
    pub fn acp_update(&self, session_id: impl Into<String>, kind: &str, text: Option<&str>) {
        self.publish(
            EventTopic::AcpEvent,
            EventPayload::AcpEvent(anima_channel::AcpEventData {
                kind: anima_channel::AcpEventKind::Update,
                session_id: session_id.into(),
                request_id: None,
                tool_call: None,
                options: None,
                update_kind: Some(kind.to_string()),
                text: text.map(str::to_string),
                seq: 0,
                ts_ms: 0,
            }),
            None,
        );
    }

    /// Publish one `stt_session.*` transcript frame (daemon→client).
    ///
    /// Interim/final frames carry provider text (already byte-capped by
    /// the session registry); error frames carry a scrubbed message and
    /// empty text, so clients see one uniform shape.
    pub fn stt_session_frame(
        &self,
        session_id: impl Into<String>,
        kind: anima_channel::wire::SttSessionFrameKind,
        text: impl Into<String>,
        error: Option<String>,
    ) {
        self.publish(
            EventTopic::SttSessionFrame,
            EventPayload::SttSessionFrame(anima_channel::wire::SttSessionFrameData {
                session_id: session_id.into(),
                kind,
                text: text.into(),
                error,
                seq: 0,
                ts_ms: 0,
            }),
            None,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_channel::EventLane;

    #[test]
    fn settings_changed_publishes_section_without_values() {
        let (publisher, lane) = subscribed_publisher();
        publisher.settings_changed("captions");
        let event = lane.drain().into_iter().next().expect("settings event");
        assert_eq!(event.topic, EventTopic::SettingsChanged);
        let json = serde_json::to_value(&event.data).unwrap();
        assert_eq!(json["section"], "captions");
        assert!(json.get("settings").is_none());
    }

    fn subscribed_publisher() -> (EventPublisher, EventLane) {
        let bus = EventBus::with_defaults();
        let lane = EventLane::new(bus.lane_capacity());
        lane.subscribe(EventTopic::ALL);
        bus.register_lane(&lane);
        (EventPublisher::new(bus), lane)
    }

    #[test]
    fn acp_permission_and_update_map_to_acp_events() {
        let (publisher, lane) = subscribed_publisher();
        publisher.acp_permission(anima_acp::PermissionRequest {
            request_id: "9001".to_string(),
            session_id: "sess-1".to_string(),
            tool_call: serde_json::json!({ "toolCallId": "tc-1", "kind": "read" }),
            options: vec![anima_acp::PermissionOption {
                option_id: "allow-1".to_string(),
                name: "Allow once".to_string(),
                kind: "allow_once".to_string(),
            }],
        });
        publisher.acp_update("sess-1", "agent_message_chunk", Some("hi"));
        let drained = lane.drain();
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].topic, EventTopic::AcpEvent);
        assert_eq!(drained[1].topic, EventTopic::AcpEvent);
        let EventPayload::AcpEvent(permission) = &drained[0].data else {
            panic!("expected AcpEvent payload, got {:?}", drained[0].data);
        };
        assert_eq!(permission.kind, anima_channel::AcpEventKind::Permission);
        assert_eq!(permission.request_id.as_deref(), Some("9001"));
        assert_eq!(permission.session_id, "sess-1");
        let options = permission.options.as_ref().expect("permission options");
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].option_id, "allow-1");
        assert_eq!(options[0].name, "Allow once");
        assert_eq!(options[0].kind, "allow_once");
        assert_eq!(
            permission.tool_call,
            Some(serde_json::json!({ "toolCallId": "tc-1", "kind": "read" }))
        );
        assert!(permission.update_kind.is_none() && permission.text.is_none());
        let EventPayload::AcpEvent(update) = &drained[1].data else {
            panic!("expected AcpEvent payload, got {:?}", drained[1].data);
        };
        assert_eq!(update.kind, anima_channel::AcpEventKind::Update);
        assert_eq!(update.session_id, "sess-1");
        assert_eq!(update.update_kind.as_deref(), Some("agent_message_chunk"));
        assert_eq!(update.text.as_deref(), Some("hi"));
        assert!(update.request_id.is_none() && update.options.is_none());
    }

    #[test]
    fn status_changed_maps_fields_bus_stamps_seq_ts_and_has_no_secrets() {
        let (publisher, lane) = subscribed_publisher();
        assert!(publisher.status_changed(true, true, "ok", None));
        assert_eq!(publisher.bus().subscriber_count(), 1);

        let drained = lane.drain();
        assert_eq!(drained.len(), 1);
        let event = &drained[0];
        assert_eq!(event.topic, EventTopic::StatusChanged);
        assert!(event.id.is_none());
        let EventPayload::StatusChanged(data) = &event.data else {
            panic!("expected StatusChanged payload, got {:?}", event.data);
        };
        assert!(data.core_available);
        assert!(data.store_available);
        assert_eq!(data.store_health, "ok");
        assert_eq!(data.seq, 0, "first event starts at sequence zero");
        assert!(data.ts_ms > 0, "bus must stamp a unix-millisecond ts");

        let obj = serde_json::to_value(&event.data).unwrap();
        let obj = obj.as_object().unwrap();
        for forbidden in [
            "authToken",
            "auth_token",
            "dbusToken",
            "apiKey",
            "api_key",
            "secret",
            "prompt",
            "config",
            "token",
            "path",
        ] {
            assert!(!obj.contains_key(forbidden), "forbidden field: {forbidden}");
        }
    }

    #[test]
    fn status_changed_dedupes_until_the_snapshot_changes() {
        let (publisher, lane) = subscribed_publisher();
        assert!(publisher.status_changed(true, true, "ok", None));
        assert!(
            !publisher.status_changed(true, true, "ok", None),
            "unchanged health must not be re-emitted"
        );
        assert_eq!(lane.len(), 1);

        assert!(publisher.status_changed(false, false, "unavailable", None));
        let drained = lane.drain();
        assert_eq!(drained.len(), 2);
        let EventPayload::StatusChanged(data) = &drained[1].data else {
            panic!("expected StatusChanged payload");
        };
        assert!(!data.core_available);
        assert_eq!(data.store_health, "unavailable");
        assert_eq!(data.seq, 1, "sequence advances across distinct events");
    }

    #[test]
    fn presence_changed_maps_subject_and_state_with_correlation_id() {
        let (publisher, lane) = subscribed_publisher();
        let id = serde_json::json!({ "turn": 7 });
        publisher.presence_changed("gateway", "online", Some(id.clone()));
        let drained = lane.drain();
        assert_eq!(drained.len(), 1);
        let event = &drained[0];
        assert_eq!(event.topic, EventTopic::PresenceChanged);
        assert_eq!(event.id, Some(id));
        let EventPayload::PresenceChanged(data) = &event.data else {
            panic!("expected PresenceChanged payload");
        };
        assert_eq!(data.subject, "gateway");
        assert_eq!(data.state, "online");
        assert_eq!(data.seq, 0);
        assert!(data.ts_ms > 0);
    }

    #[test]
    fn token_delta_emotion_tag_map_to_their_topics() {
        let (publisher, lane) = subscribed_publisher();
        publisher.token_delta("session", "message", "hi", 2, true, None, None);
        publisher.emotion_tag(
            None,
            "actor",
            "happy",
            DaemonCueKind::Motion,
            0.5,
            Some(120),
            None,
        );

        let drained = lane.drain();
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].topic, EventTopic::TokenDelta);
        let EventPayload::TokenDelta(token) = &drained[0].data else {
            panic!("expected TokenDelta");
        };
        assert_eq!(token.session_id, "session");
        assert_eq!(token.message_id, "message");
        assert_eq!(token.delta, "hi");
        assert_eq!(token.index, 2);
        assert!(token.final_);
        let obj = serde_json::to_value(&drained[0].data).unwrap();
        assert_eq!(obj["final"], true, "wire name is `final`");

        assert_eq!(drained[1].topic, EventTopic::EmotionTag);
        let EventPayload::EmotionTag(tag) = &drained[1].data else {
            panic!("expected EmotionTag");
        };
        assert_eq!(tag.actor_id, "actor");
        assert_eq!(tag.tag, "happy");
        assert_eq!(tag.kind, anima_channel::CueKind::Motion);
        assert_eq!(tag.intensity, 0.5);
        assert_eq!(tag.duration_ms, Some(120));
        assert!(tag.session_id.is_none());

        for (i, event) in drained.iter().enumerate() {
            assert_eq!(event.data.topic(), event.topic);
            let (seq, ts_ms) = match &event.data {
                EventPayload::TokenDelta(d) => (d.seq, d.ts_ms),
                EventPayload::EmotionTag(d) => (d.seq, d.ts_ms),
                EventPayload::LipSyncRms(d) => (d.seq, d.ts_ms),
                EventPayload::PresenceChanged(d) => (d.seq, d.ts_ms),
                EventPayload::SettingsChanged(d) => (d.seq, d.ts_ms),
                EventPayload::StatusChanged(d) => (d.seq, d.ts_ms),
                EventPayload::LiveSessionFrame(d) => (d.seq, d.ts_ms),
                EventPayload::SttSessionFrame(d) => (d.seq, d.ts_ms),
                EventPayload::AcpEvent(d) => (d.seq, d.ts_ms),
            };
            assert_eq!(seq, i as u64);
            assert!(ts_ms > 0);
        }
    }

    #[test]
    fn token_delta_carries_terminal_reason_and_omits_it_for_streaming() {
        let (publisher, lane) = subscribed_publisher();
        publisher.token_delta("s1", "m1", "partial", 0, false, None, None);
        for reason in ["complete", "cancelled", "error"] {
            publisher.token_delta("s1", "m1", "", 1, true, Some(reason.into()), None);
        }

        let drained = lane.drain();
        let reasons: Vec<Option<String>> = drained
            .iter()
            .map(|event| match &event.data {
                EventPayload::TokenDelta(data) => data.reason.clone(),
                other => panic!("expected TokenDelta, got {:?}", other),
            })
            .collect();
        assert_eq!(
            reasons,
            vec![
                None,
                Some("complete".into()),
                Some("cancelled".into()),
                Some("error".into())
            ]
        );
        let wire = serde_json::to_value(&drained[1].data).unwrap();
        assert_eq!(wire["reason"], "complete");
        let wire = serde_json::to_value(&drained[0].data).unwrap();
        assert!(!wire.as_object().unwrap().contains_key("reason"));
    }

    #[test]
    fn concurrent_turns_of_one_session_keep_split_act_markers_separate() {
        let (publisher, lane) = subscribed_publisher();
        // Two turns of the same session interleave while each marker is split
        // across deltas. A session-keyed parser concatenates the tails and
        // emits nothing; a turn-keyed parser emits both cues in completion
        // order.
        publisher.token_delta("s1", "m1", "<|ACT:emotion=\"calm\"", 0, false, None, None);
        publisher.token_delta("s1", "m2", "<|ACT:motion=\"wave\"", 0, false, None, None);
        publisher.token_delta("s1", "m1", "|>", 1, false, None, None);
        publisher.token_delta("s1", "m2", "|>", 1, true, None, None);

        let drained = lane.drain();
        let cues: Vec<_> = drained
            .iter()
            .filter_map(|event| match &event.data {
                EventPayload::EmotionTag(data) => Some(data.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(cues.len(), 2, "each turn must parse its own marker");
        assert_eq!(cues[0].tag, "calm");
        assert_eq!(cues[1].tag, "wave");
        let order: Vec<_> = drained
            .iter()
            .map(|event| match &event.data {
                EventPayload::TokenDelta(data) => {
                    format!("token:{}:{}", data.message_id, data.delta)
                }
                EventPayload::EmotionTag(data) => format!("cue:{}", data.tag),
                other => panic!("unexpected event: {other:?}"),
            })
            .collect();
        assert_eq!(
            order,
            vec![
                "token:m1:<|ACT:emotion=\"calm\"",
                "token:m2:<|ACT:motion=\"wave\"",
                "token:m1:|>",
                "cue:calm",
                "token:m2:|>",
                "cue:wave",
            ],
            "token events keep their order; a cue follows the delta that completes it"
        );
    }

    #[test]
    fn explicit_error_and_cancel_clear_the_turns_parser_state() {
        let publisher = {
            let bus = EventBus::with_defaults();
            EventPublisher::new(bus)
        };
        // An unterminated marker is buffered by the error turn; a later turn
        // with the same session and message id must not inherit that tail.
        publisher.token_delta("s1", "m1", "<|ACT:emotion=\"angry\"", 0, false, None, None);
        publisher.token_delta("s1", "m1", "", 1, false, Some("error".into()), None);
        publisher.token_delta("s1", "m1", "<|ACT:motion=\"wave\"|>", 0, false, None, None);
        publisher.token_delta("s1", "m1", "", 1, false, Some("cancelled".into()), None);
        assert!(
            publisher
                .cue_parsers
                .lock()
                .expect("cue parser lock poisoned")
                .is_empty(),
            "error/cancel terminal paths must not strand parser state"
        );
    }

    #[test]
    fn session_cancel_clears_all_inflight_turns_of_that_session() {
        let publisher = EventPublisher::new(EventBus::with_defaults());
        publisher.token_delta("s1", "m1", "<|ACT:emotion=\"calm\"", 0, false, None, None);
        publisher.token_delta("s1", "m2", "<|ACT:motion=\"wave\"", 0, false, None, None);
        publisher.token_delta("other", "m3", "<|ACT:vfx=\"fire\"", 0, false, None, None);
        // `chat.cancel` has no message id: it must clear the buffered turns
        // of s1 without touching another session.
        publisher.token_delta("s1", "", "", 0, true, Some("cancelled".into()), None);
        let parsers = publisher
            .cue_parsers
            .lock()
            .expect("cue parser lock poisoned");
        assert_eq!(parsers.len(), 1, "only the other session may remain");
        assert!(parsers.keys().all(|(session, _)| session == "other"));
    }

    #[test]
    fn act_cues_route_by_kind_and_unterminated_markers_are_dropped() {
        let (publisher, lane) = subscribed_publisher();
        publisher.token_delta(
            "s1",
            "m1",
            "<|ACT:motion=\"wave\",duration=\"2\"|>",
            0,
            false,
            None,
            None,
        );
        publisher.token_delta("s1", "m1", "<|ACT:vfx=\"fire\"|>", 1, false, None, None);
        // A complete marker from a second session proves the cue inherits the
        // emitting turn's id rather than a hardcoded first-session value.
        publisher.token_delta("s2", "m2", "<|ACT:emotion=\"calm\"|>", 0, false, None, None);
        publisher.token_delta("s2", "m2", "<|ACT:emotion=\"angry\"", 1, false, None, None);
        publisher.token_delta("s2", "m2", "", 2, true, None, None);

        let drained = lane.drain();
        let cues: Vec<_> = drained
            .iter()
            .filter_map(|event| match &event.data {
                EventPayload::EmotionTag(data) => Some(data),
                _ => None,
            })
            .collect();
        assert_eq!(cues.len(), 3, "unterminated marker must not emit a cue");
        assert_eq!(cues[0].tag, "wave");
        assert_eq!(cues[0].session_id.as_deref(), Some("s1"));
        assert_eq!(cues[0].kind, anima_channel::CueKind::Motion);
        assert_eq!(cues[0].duration_ms, Some(2000));
        assert_eq!(cues[1].tag, "fire");
        assert_eq!(cues[1].session_id.as_deref(), Some("s1"));
        assert_eq!(cues[1].kind, anima_channel::CueKind::Vfx);
        assert_eq!(cues[2].tag, "calm");
        assert_eq!(cues[2].session_id.as_deref(), Some("s2"));
        assert_eq!(cues[2].kind, anima_channel::CueKind::Emotion);
    }

    #[test]
    fn partial_act_cue_split_inside_terminator_emits_on_completion() {
        let (publisher, lane) = subscribed_publisher();
        // The marker is split mid-body and between `|` and `>` of its
        // terminator; existing split-marker coverage only breaks before the
        // whole `|>`. No cue may surface until the terminator completes,
        // and a complete cue sharing the completion chunk must still parse.
        publisher.token_delta("s1", "m1", "hi <|ACT:emo", 0, false, None, None);
        publisher.token_delta(
            "s1",
            "m1",
            "tion=\"calm\",intensity=\"0.5\"|",
            1,
            false,
            None,
            None,
        );
        assert_eq!(lane.len(), 2, "only the two token deltas, no cue yet");
        publisher.token_delta(
            "s1",
            "m1",
            "> bye <|ACT:motion=\"wave\"|>",
            2,
            true,
            None,
            None,
        );

        let drained = lane.drain();
        let cues: Vec<_> = drained
            .iter()
            .filter_map(|event| match &event.data {
                EventPayload::EmotionTag(data) => Some(data),
                _ => None,
            })
            .collect();
        assert_eq!(cues.len(), 2, "split cue and trailing cue must both emit");
        assert_eq!(cues[0].tag, "calm");
        assert_eq!(cues[0].kind, anima_channel::CueKind::Emotion);
        assert_eq!(cues[0].intensity, 0.5);
        assert_eq!(cues[0].actor_id, "default");
        assert_eq!(cues[0].session_id.as_deref(), Some("s1"));
        assert_eq!(cues[1].tag, "wave");
        assert_eq!(cues[1].kind, anima_channel::CueKind::Motion);
        assert_eq!(cues[1].intensity, 0.7);
        assert_eq!(cues[1].session_id.as_deref(), Some("s1"));
    }

    #[test]
    fn from_server_publishes_onto_the_servers_bus() {
        let config = anima_channel::ChannelConfig::healed();
        let server = anima_channel::ChannelServer::bind("127.0.0.1", 0, &config).unwrap();
        let publisher = EventPublisher::new(server.event_bus());
        let lane = EventLane::new(server.event_bus().lane_capacity());
        lane.subscribe(EventTopic::ALL);
        server.event_bus().register_lane(&lane);

        publisher.presence_changed("screen", "offline", None);
        let drained = lane.drain();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].topic, EventTopic::PresenceChanged);
    }

    #[test]
    fn all_cue_kinds_map_without_importing_wire_types_at_call_sites() {
        assert_eq!(
            anima_channel::CueKind::from(DaemonCueKind::Emotion),
            anima_channel::CueKind::Emotion
        );
        assert_eq!(
            anima_channel::CueKind::from(DaemonCueKind::Motion),
            anima_channel::CueKind::Motion
        );
        assert_eq!(
            anima_channel::CueKind::from(DaemonCueKind::Vfx),
            anima_channel::CueKind::Vfx
        );
    }
}

#[cfg(test)]
mod tdd_w046_tests {
    use super::*;
    use anima_channel::EventLane;

    fn subscribed_publisher(topics: &[EventTopic]) -> (EventPublisher, EventLane) {
        let bus = EventBus::with_defaults();
        let lane = EventLane::new(bus.lane_capacity());
        lane.subscribe(topics);
        bus.register_lane(&lane);
        (EventPublisher::new(bus), lane)
    }

    #[test]
    fn live_session_frame_is_verbatim_and_bus_sequenced() {
        let (publisher, lane) = subscribed_publisher(&[EventTopic::LiveSessionFrame]);
        let message = r#"{"serverContent":{"modelTurn":{"parts":[{"text":"hi"}]}}}"#;
        publisher.live_session_frame("sess-9", message);
        let drained = lane.drain();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].topic, EventTopic::LiveSessionFrame);
        assert!(drained[0].id.is_none());
        let EventPayload::LiveSessionFrame(data) = &drained[0].data else {
            panic!("expected LiveSessionFrame, got {:?}", drained[0].data);
        };
        assert_eq!(data.session_id, "sess-9");
        assert_eq!(data.message, message, "upstream frame must pass verbatim");
        assert_eq!(data.seq, 0);
        assert!(data.ts_ms > 0);
    }

    #[test]
    fn stt_session_frame_kinds_and_error_presence() {
        let (publisher, lane) = subscribed_publisher(&[EventTopic::SttSessionFrame]);
        use anima_channel::wire::SttSessionFrameKind;
        publisher.stt_session_frame("s1", SttSessionFrameKind::Interim, "hel", None);
        publisher.stt_session_frame("s1", SttSessionFrameKind::Final, "hello", None);
        publisher.stt_session_frame(
            "s1",
            SttSessionFrameKind::Error,
            "",
            Some("upstream closed".into()),
        );
        let drained = lane.drain();
        assert_eq!(drained.len(), 3);
        let kinds: Vec<_> = drained
            .iter()
            .map(|e| match &e.data {
                EventPayload::SttSessionFrame(d) => (d.kind, d.text.clone(), d.error.clone(), d.seq),
                other => panic!("expected SttSessionFrame, got {other:?}"),
            })
            .collect();
        assert_eq!(kinds[0], (SttSessionFrameKind::Interim, "hel".into(), None, 0));
        assert_eq!(kinds[1], (SttSessionFrameKind::Final, "hello".into(), None, 1));
        assert_eq!(
            kinds[2],
            (
                SttSessionFrameKind::Error,
                String::new(),
                Some("upstream closed".into()),
                2
            )
        );
        // Error frame carries the scrubbed message; interim omits the key.
        let wire = serde_json::to_value(&drained[2].data).unwrap();
        assert_eq!(wire["error"], "upstream closed");
        assert_eq!(wire["kind"], "error");
        let wire0 = serde_json::to_value(&drained[0].data).unwrap();
        assert!(!wire0.as_object().unwrap().contains_key("error"));
    }

    #[test]
    fn topic_filtered_lane_receives_only_subscribed_topics() {
        let (publisher, lane) = subscribed_publisher(&[EventTopic::SettingsChanged]);
        publisher.presence_changed("gateway", "online", None);
        publisher.settings_changed("captions");
        assert!(publisher.status_changed(true, true, "ok", None));
        let drained = lane.drain();
        assert_eq!(drained.len(), 1, "only the subscribed topic may arrive");
        assert_eq!(drained[0].topic, EventTopic::SettingsChanged);
        // Seq is process-wide: filtered-out events still consumed 0 and 2.
        let EventPayload::SettingsChanged(data) = &drained[0].data else {
            panic!("expected SettingsChanged, got {:?}", drained[0].data);
        };
        assert_eq!(data.seq, 1);
    }

    #[test]
    fn publisher_clones_share_status_dedupe_and_bus_sequence() {
        let (publisher, lane) = subscribed_publisher(EventTopic::ALL);
        let clone = publisher.clone();
        assert!(publisher.status_changed(true, false, "degraded", None));
        assert!(
            !clone.status_changed(true, false, "degraded", None),
            "clone must share the dedupe snapshot"
        );
        assert!(clone.status_changed(true, true, "ok", None));
        let drained = lane.drain();
        assert_eq!(drained.len(), 2);
        let seqs: Vec<u64> = drained
            .iter()
            .map(|e| match &e.data {
                EventPayload::StatusChanged(d) => d.seq,
                other => panic!("expected StatusChanged, got {other:?}"),
            })
            .collect();
        assert_eq!(seqs, vec![0, 1], "deduped repeat must not consume a seq");
    }

    #[test]
    fn act_body_clamps_intensity_and_bounds_durations() {
        let cues = parse_act_body("emotion=\"happy\",intensity=\"2.5\",duration=\"90\"");
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].intensity, 1.0);
        assert_eq!(cues[0].duration_ms, None, "duration over 60s is ignored");

        let cues = parse_act_body("motion=\"wave\",intensity=\"-1\",duration_ms=\"999999\"");
        assert_eq!(cues[0].intensity, 0.0);
        assert_eq!(cues[0].duration_ms, Some(60_000), "duration_ms capped at 60s");

        let cues = parse_act_body("vfx=\"fire\",intensity=\"NaN\",duration=\"abc\",duration_ms=\"-5\"");
        assert_eq!(cues[0].intensity, 0.7, "non-finite intensity keeps the default");
        assert_eq!(cues[0].duration_ms, None, "unparsable durations are ignored");

        let cues = parse_act_body("emotion=\"calm\",duration=\"0\"");
        assert_eq!(cues[0].duration_ms, Some(0), "zero duration is in bounds");

        // One marker may carry several grounded fields; all share the
        // marker-wide actor/intensity/duration.
        let cues = parse_act_body("emotion=\"happy\",motion=\"wave\",actor=\"Hero_1\",intensity=\"0.25\"");
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].kind, DaemonCueKind::Emotion);
        assert_eq!(cues[1].kind, DaemonCueKind::Motion);
        assert!(cues.iter().all(|c| c.actor_id == "hero_1" && c.intensity == 0.25));
    }

    #[test]
    fn act_body_rejects_unsafe_tags_and_keeps_default_actor() {
        assert!(parse_act_body("emotion=\"\"").is_empty());
        assert!(parse_act_body("emotion=\"bad tag\"").is_empty());
        assert!(parse_act_body("emotion=\"bad/tag\"").is_empty());
        let long = "a".repeat(33);
        assert!(parse_act_body(&format!("emotion=\"{long}\"")).is_empty());
        // A field without '=' and unknown keys never create a cue.
        assert!(parse_act_body("emotion,happy,name=\"x\"").is_empty());
        // Unsafe actor values are ignored, not sanitized into a new id.
        let cues = parse_act_body("emotion=\"happy\",actor=\"bad/actor\"");
        assert_eq!(cues[0].actor_id, "default");
        let cues = parse_act_body(&format!("emotion=\"happy\",actor=\"{long}\""));
        assert_eq!(cues[0].actor_id, "default");
    }

    #[test]
    fn safe_tag_and_normalize_boundaries() {
        assert!(is_safe_tag(&"a".repeat(32)));
        assert!(!is_safe_tag(&"a".repeat(33)));
        assert!(!is_safe_tag(""));
        assert!(is_safe_tag("wave-2_X"));
        assert!(!is_safe_tag("wave.hand"));
        assert!(!is_safe_tag("wave\u{2603}"));
        // Canonical emotion keys resolve case-insensitively.
        assert_eq!(
            normalize_cue_tag("HAPPY", DaemonCueKind::Emotion).as_deref(),
            Some("happy")
        );
        // Non-canonical emotions pass through lowercased.
        assert_eq!(
            normalize_cue_tag("Ecstatic", DaemonCueKind::Emotion).as_deref(),
            Some("ecstatic")
        );
        // Motion tags are lowercased but never canonical-emotion rewritten.
        assert_eq!(
            normalize_cue_tag("Wave-At", DaemonCueKind::Motion).as_deref(),
            Some("wave-at")
        );
        assert_eq!(normalize_cue_tag("bad tag", DaemonCueKind::Vfx), None);
    }

    #[test]
    fn cue_parser_drops_oversized_and_final_unterminated_tails() {
        let mut parser = CueParser::default();
        let oversized = format!("<|ACT:emotion=\"{}\"", "a".repeat(MAX_PENDING_CUE_LEN + 1));
        assert!(parser.feed(&oversized, false).is_empty());
        assert!(
            parser.pending.is_empty(),
            "tail over MAX_PENDING_CUE_LEN must not be buffered"
        );
        assert!(
            parser.feed("|>", false).is_empty(),
            "dropped oversized marker must not resurrect on terminator"
        );

        let mut parser = CueParser::default();
        assert!(parser.feed("<|ACT:emotion=\"calm\"", true).is_empty());
        assert!(parser.pending.is_empty(), "final unterminated tail is dropped");
    }

    #[test]
    fn bounded_lane_drops_oldest_through_publisher() {
        let bus = EventBus::new(2);
        let lane = EventLane::new(2);
        lane.subscribe(&[EventTopic::SettingsChanged]);
        bus.register_lane(&lane);
        let publisher = EventPublisher::new(bus);
        publisher.settings_changed("one");
        publisher.settings_changed("two");
        publisher.settings_changed("three");
        let drained = lane.drain();
        assert_eq!(drained.len(), 2);
        let got: Vec<(String, u64)> = drained
            .iter()
            .map(|e| match &e.data {
                EventPayload::SettingsChanged(d) => (d.section.clone(), d.seq),
                other => panic!("expected SettingsChanged, got {other:?}"),
            })
            .collect();
        assert_eq!(
            got,
            vec![("two".to_string(), 1), ("three".to_string(), 2)],
            "full lane evicts the oldest event, keeping bus seq"
        );
    }

    #[test]
    fn token_and_derived_cue_share_correlation_id_and_direct_tag_passes_through() {
        let (publisher, lane) = subscribed_publisher(EventTopic::ALL);
        let id = serde_json::json!({ "rpc": 42 });
        publisher.token_delta(
            "s1",
            "m1",
            "<|ACT:emotion=\"happy\"|>",
            0,
            false,
            None,
            Some(id.clone()),
        );
        publisher.emotion_tag(
            Some("s1".into()),
            "actor",
            "happy",
            DaemonCueKind::Emotion,
            2.0,
            None,
            None,
        );
        let drained = lane.drain();
        assert_eq!(drained.len(), 3);
        assert_eq!(drained[0].id, Some(id.clone()));
        assert_eq!(drained[1].topic, EventTopic::EmotionTag);
        assert_eq!(drained[1].id, Some(id), "derived cue inherits the token's id");
        let EventPayload::EmotionTag(direct) = &drained[2].data else {
            panic!("expected EmotionTag, got {:?}", drained[2].data);
        };
        assert_eq!(
            direct.intensity, 2.0,
            "direct emotion_tag does not clamp; only ACT parsing does"
        );
        assert_eq!(direct.session_id.as_deref(), Some("s1"));
    }
}
