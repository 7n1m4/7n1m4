// SPDX-License-Identifier: GPL-3.0-or-later
#![deny(missing_docs)]

//! In-memory event log (system event ledger).
//!
//! Ported from `packages/stage-ui/src/stores/event-log.ts`. Persistence is
//! in-memory for this first slice; file/SQLite persistence can follow.

use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

/// Event categories for the ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventCategory {
    /// Vision/salience events.
    Vision,
    /// Tool invocation events.
    Tools,
    /// Chat events.
    Chat,
    /// Proactivity/heartbeat events.
    Proactivity,
    /// Memory subsystem events.
    Memory,
    /// Stage/UI events.
    Stage,
    /// Discord events.
    Discord,
    /// Autonomous-cycle events.
    Agentic,
}

/// A single system event entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiriSystemEvent {
    /// Unique id.
    #[serde(default)]
    pub id: String,
    /// Unix millis timestamp.
    #[serde(default)]
    pub timestamp: i64,
    /// ISO-8601 timestamp string.
    #[serde(rename = "isoTime", default)]
    pub iso_time: String,
    /// Category.
    pub category: EventCategory,
    /// Event type label.
    #[serde(rename = "type", default)]
    pub event_type: String,
    /// Originating source.
    #[serde(default)]
    pub source: String,
    /// Human-readable summary.
    #[serde(rename = "textSummary", default)]
    pub text_summary: String,
    /// Whether produced by the autonomous cycle.
    #[serde(default)]
    pub autonomous: Option<bool>,
    /// Optional payload.
    #[serde(default)]
    pub payload: Option<serde_json::Value>,
    /// Whether the payload is inspectable.
    #[serde(default)]
    pub inspectable: Option<bool>,
}

struct Inner {
    events: Vec<AiriSystemEvent>,
    max_capacity: usize,
}

/// In-memory event log service.
#[derive(Clone)]
pub struct EventLogService {
    inner: Arc<Mutex<Inner>>,
}

impl EventLogService {
    /// Create a new empty event log.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                events: Vec::new(),
                max_capacity: 500,
            })),
        }
    }

    /// Append an event, assigning id/timestamp when missing. Returns the stored event.
    pub fn append(&self, mut event: AiriSystemEvent) -> AiriSystemEvent {
        if event.id.is_empty() {
            event.id = crate::new_id();
        }
        if event.timestamp == 0 {
            event.timestamp = crate::now_ms();
        }
        if event.iso_time.is_empty() {
            event.iso_time = iso_time(event.timestamp);
        }
        let autonomous = event
            .autonomous
            .unwrap_or_else(|| {
                event
                    .payload
                    .as_ref()
                    .and_then(|p| p.get("autonomous"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            });
        event.autonomous = Some(autonomous);
        let inspectable = event.inspectable.unwrap_or_else(|| {
            event
                .payload
                .as_ref()
                .and_then(|p| p.as_object())
                .map(|o| !o.is_empty())
                .unwrap_or(false)
        });
        event.inspectable = Some(inspectable);

        let mut guard = self.inner.lock().expect("event log mutex poisoned");
        let cap = guard.max_capacity;
        guard.events.insert(0, event.clone());
        if guard.events.len() > cap {
            guard.events.truncate(cap);
        }
        event
    }

    /// Clear all events.
    pub fn clear(&self) {
        let mut guard = self.inner.lock().expect("event log mutex poisoned");
        guard.events.clear();
    }

    /// Most recent events, newest first.
    pub fn recent(&self, limit: usize) -> Vec<AiriSystemEvent> {
        let guard = self.inner.lock().expect("event log mutex poisoned");
        guard.events.iter().take(limit).cloned().collect()
    }

    /// Human-readable recent events text.
    pub fn recent_text(&self, limit: usize) -> String {
        let guard = self.inner.lock().expect("event log mutex poisoned");
        let recent = &guard.events[..limit.min(guard.events.len())];
        if recent.is_empty() {
            return String::new();
        }
        let lines: Vec<String> = recent
            .iter()
            .map(|e| {
                let time_str = format_time(e.timestamp);
                format!("• [{}] {}", time_str, e.text_summary)
            })
            .collect();
        lines.join("\n")
    }
}

impl Default for EventLogService {
    fn default() -> Self {
        Self::new()
    }
}

fn iso_time(ts_ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(ts_ms / 1000)
        .map(|dt| dt.to_string())
        .unwrap_or_default()
}

fn format_time(ts_ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(ts_ms / 1000)
        .map(|dt| dt.time().to_string())
        .unwrap_or_default()
}
