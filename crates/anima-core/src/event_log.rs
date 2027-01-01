// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! In-memory event log (system event ledger).
//!
//! Ported from the deleted `packages/stage-ui/src/stores/event-log.ts`
//! (web-death C3, `f40c2d277`). Persistence is in-memory for this first
//! slice; file/SQLite persistence can follow.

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
        let autonomous = event.autonomous.unwrap_or_else(|| {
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

#[cfg(test)]
mod tdd_w079_tests {
    use super::{format_time, iso_time, AiriSystemEvent, EventCategory, EventLogService};

    fn event(id: &str, ts: i64, summary: &str) -> AiriSystemEvent {
        AiriSystemEvent {
            id: id.to_owned(),
            timestamp: ts,
            iso_time: String::new(),
            category: EventCategory::Chat,
            event_type: "tdd".to_owned(),
            source: "tdd_w079".to_owned(),
            text_summary: summary.to_owned(),
            autonomous: None,
            payload: None,
            inspectable: None,
        }
    }

    fn ids(events: &[AiriSystemEvent]) -> Vec<String> {
        events.iter().map(|e| e.id.clone()).collect()
    }

    fn assert_event_fields_eq(a: &AiriSystemEvent, b: &AiriSystemEvent) {
        assert_eq!(a.id, b.id);
        assert_eq!(a.timestamp, b.timestamp);
        assert_eq!(a.iso_time, b.iso_time);
        assert_eq!(a.category, b.category);
        assert_eq!(a.event_type, b.event_type);
        assert_eq!(a.source, b.source);
        assert_eq!(a.text_summary, b.text_summary);
        assert_eq!(a.autonomous, b.autonomous);
        assert_eq!(a.payload, b.payload);
        assert_eq!(a.inspectable, b.inspectable);
    }

    #[test]
    fn new_service_is_empty_for_any_limit() {
        let svc = EventLogService::new();
        assert!(svc.recent(0).is_empty());
        assert!(svc.recent(1).is_empty());
        assert!(svc.recent(usize::MAX).is_empty());
        assert_eq!(svc.recent_text(0), "");
        assert_eq!(svc.recent_text(10), "");
        assert_eq!(svc.recent_text(usize::MAX), "");
    }

    #[test]
    fn default_service_is_empty_and_usable_independently_of_new() {
        let svc = EventLogService::default();
        assert!(svc.recent(10).is_empty());
        let stored = svc.append(event("d1", 1_700_000_000_000, "via default"));
        assert_eq!(stored.id, "d1");
        assert_eq!(svc.recent(10).len(), 1);
        let other = EventLogService::new();
        assert!(other.recent(10).is_empty());
        assert_eq!(other.recent_text(10), "");
    }

    #[test]
    fn instances_do_not_share_events_but_clones_do() {
        let svc = EventLogService::new();
        let clone = svc.clone();
        svc.append(event("a", 1_700_000_000_000, "first"));
        assert_eq!(ids(&clone.recent(10)), vec!["a"]);
        let other = EventLogService::new();
        assert!(other.recent(10).is_empty());
        other.append(event("b", 1_700_000_000_000, "elsewhere"));
        assert_eq!(ids(&svc.recent(10)), vec!["a"]);
    }

    #[test]
    fn append_assigns_unique_nonempty_ids_when_missing() {
        let svc = EventLogService::new();
        let first = svc.append(event("", 1_700_000_000_000, "one"));
        let second = svc.append(event("", 1_700_000_000_000, "two"));
        assert!(!first.id.is_empty());
        assert!(!second.id.is_empty());
        assert_ne!(first.id, second.id);
        assert_eq!(
            ids(&svc.recent(10)),
            vec![second.id.clone(), first.id.clone()]
        );
    }

    #[test]
    fn append_preserves_explicit_id_including_whitespace() {
        let svc = EventLogService::new();
        let stored = svc.append(event("  ", 1_700_000_000_000, "spaces"));
        assert_eq!(stored.id, "  ");
        assert_eq!(svc.recent(1)[0].id, "  ");
    }

    #[test]
    fn append_assigns_current_timestamp_and_iso_when_both_missing() {
        let svc = EventLogService::new();
        let stored = svc.append(event("ts-auto", 0, "now-ish"));
        assert_ne!(stored.timestamp, 0);
        assert!(stored.timestamp > 0);
        assert!(!stored.iso_time.is_empty());
        assert_eq!(svc.recent(1)[0].timestamp, stored.timestamp);
        assert_eq!(svc.recent(1)[0].iso_time, stored.iso_time);
    }

    #[test]
    fn append_replaces_zero_timestamp_but_preserves_explicit_iso() {
        let mut e = event("ts0", 0, "zero ts");
        e.iso_time = "CUSTOM".to_owned();
        let svc = EventLogService::new();
        let stored = svc.append(e);
        assert_ne!(stored.timestamp, 0);
        assert!(stored.timestamp > 0);
        assert_eq!(stored.iso_time, "CUSTOM");
    }

    #[test]
    fn append_preserves_explicit_timestamp_and_derives_iso_from_it() {
        let svc = EventLogService::new();
        let stored = svc.append(event("ts-explicit", 1_700_000_000_000, "2023"));
        assert_eq!(stored.timestamp, 1_700_000_000_000);
        assert!(
            stored.iso_time.contains("2023-11-14"),
            "iso={}",
            stored.iso_time
        );
        assert!(
            stored.iso_time.contains("22:13:20"),
            "iso={}",
            stored.iso_time
        );
    }

    #[test]
    fn append_preserves_negative_and_extreme_timestamps() {
        let svc = EventLogService::new();
        let neg = svc.append(event("neg", -61_000, "before epoch"));
        assert_eq!(neg.timestamp, -61_000);
        assert!(neg.iso_time.contains("1969-12-31"), "iso={}", neg.iso_time);
        assert!(neg.iso_time.contains("23:58:59"), "iso={}", neg.iso_time);
        let far = svc.append(event("far", i64::MAX, "far future"));
        assert_eq!(far.timestamp, i64::MAX);
        assert_eq!(far.iso_time, "");
    }

    #[test]
    fn append_preserves_explicit_iso_time_verbatim() {
        let mut e = event("iso-custom", 1_700_000_000_000, "custom iso");
        e.iso_time = "not-a-real-timestamp".to_owned();
        let svc = EventLogService::new();
        let stored = svc.append(e);
        assert_eq!(stored.iso_time, "not-a-real-timestamp");
        assert_eq!(svc.recent(1)[0].iso_time, "not-a-real-timestamp");
    }

    #[test]
    fn append_returns_the_stored_event() {
        let svc = EventLogService::new();
        let returned = svc.append(event("ret", 1_700_000_000_000, "returned"));
        let stored = svc.recent(1);
        assert_eq!(stored.len(), 1);
        assert_event_fields_eq(&returned, &stored[0]);
    }

    #[test]
    fn append_derives_autonomous_and_inspectable_defaults_without_payload() {
        let svc = EventLogService::new();
        let stored = svc.append(event("no-payload", 1_700_000_000_000, "plain"));
        assert_eq!(stored.autonomous, Some(false));
        assert_eq!(stored.inspectable, Some(false));
    }

    #[test]
    fn append_derives_autonomous_true_from_payload() {
        let mut e = event("auto-true", 1_700_000_000_000, "auto");
        e.payload = Some(serde_json::json!({"autonomous": true, "k": 1}));
        let svc = EventLogService::new();
        let stored = svc.append(e);
        assert_eq!(stored.autonomous, Some(true));
        assert_eq!(stored.inspectable, Some(true));
    }

    #[test]
    fn append_derives_autonomous_false_from_payload_false_and_from_non_bool() {
        let svc = EventLogService::new();
        let mut e = event("auto-false", 1_700_000_000_000, "not auto");
        e.payload = Some(serde_json::json!({"autonomous": false}));
        assert_eq!(svc.append(e).autonomous, Some(false));

        let mut e = event("auto-str", 1_700_000_000_000, "string auto");
        e.payload = Some(serde_json::json!({"autonomous": "yes"}));
        assert_eq!(svc.append(e).autonomous, Some(false));

        let mut e = event("auto-missing", 1_700_000_000_000, "no key");
        e.payload = Some(serde_json::json!({"unrelated": true}));
        assert_eq!(svc.append(e).autonomous, Some(false));
    }

    #[test]
    fn append_derives_false_flags_from_non_object_payloads() {
        let svc = EventLogService::new();
        for (id, payload) in [
            ("scalar-str", serde_json::json!("autonomous")),
            ("scalar-num", serde_json::json!(42)),
            ("array", serde_json::json!([true])),
            ("null-payload", serde_json::json!(null)),
        ] {
            let mut e = event(id, 1_700_000_000_000, "scalar");
            e.payload = Some(payload);
            let stored = svc.append(e);
            assert_eq!(stored.autonomous, Some(false), "id={id}");
            assert_eq!(stored.inspectable, Some(false), "id={id}");
        }
    }

    #[test]
    fn append_derives_inspectable_from_nonempty_object_only() {
        let svc = EventLogService::new();
        let mut e = event("insp-empty-obj", 1_700_000_000_000, "empty obj");
        e.payload = Some(serde_json::json!({}));
        assert_eq!(svc.append(e).inspectable, Some(false));

        let mut e = event("insp-nonempty", 1_700_000_000_000, "nonempty obj");
        e.payload = Some(serde_json::json!({"a": null}));
        assert_eq!(svc.append(e).inspectable, Some(true));
    }

    #[test]
    fn append_preserves_explicit_flags_even_when_payload_disagrees() {
        let svc = EventLogService::new();
        let mut e = event("explicit-flags", 1_700_000_000_000, "explicit");
        e.autonomous = Some(false);
        e.inspectable = Some(false);
        e.payload = Some(serde_json::json!({"autonomous": true, "a": 1}));
        let stored = svc.append(e);
        assert_eq!(stored.autonomous, Some(false));
        assert_eq!(stored.inspectable, Some(false));

        let mut e = event("explicit-flags-2", 1_700_000_000_000, "explicit two");
        e.autonomous = Some(true);
        e.inspectable = Some(true);
        let stored = svc.append(e);
        assert_eq!(stored.autonomous, Some(true));
        assert_eq!(stored.inspectable, Some(true));
    }

    #[test]
    fn recent_is_newest_first() {
        let svc = EventLogService::new();
        svc.append(event("a", 1_700_000_000_000, "a"));
        svc.append(event("b", 1_700_000_000_000, "b"));
        svc.append(event("c", 1_700_000_000_000, "c"));
        assert_eq!(ids(&svc.recent(10)), vec!["c", "b", "a"]);
    }

    #[test]
    fn recent_honours_limit_zero_one_and_overflow_limits() {
        let svc = EventLogService::new();
        svc.append(event("a", 1_700_000_000_000, "a"));
        svc.append(event("b", 1_700_000_000_000, "b"));
        svc.append(event("c", 1_700_000_000_000, "c"));
        assert!(svc.recent(0).is_empty());
        assert_eq!(ids(&svc.recent(1)), vec!["c"]);
        assert_eq!(ids(&svc.recent(2)), vec!["c", "b"]);
        assert_eq!(ids(&svc.recent(3)), vec!["c", "b", "a"]);
        assert_eq!(ids(&svc.recent(4)), vec!["c", "b", "a"]);
        assert_eq!(ids(&svc.recent(usize::MAX)), vec!["c", "b", "a"]);
    }

    #[test]
    fn append_evicts_oldest_beyond_500_cap() {
        let svc = EventLogService::new();
        for i in 0..505 {
            svc.append(event(
                &format!("ev-{i}"),
                1_700_000_000_000 + i64::from(i),
                "bulk",
            ));
        }
        let all = svc.recent(usize::MAX);
        assert_eq!(all.len(), 500);
        assert_eq!(all.first().map(|e| e.id.as_str()), Some("ev-504"));
        assert_eq!(all.last().map(|e| e.id.as_str()), Some("ev-5"));
        assert_eq!(ids(&svc.recent(3)), vec!["ev-504", "ev-503", "ev-502"]);
    }

    #[test]
    fn append_keeps_exactly_500_without_evicting_first() {
        let svc = EventLogService::new();
        for i in 0..500 {
            svc.append(event(&format!("ev-{i}"), 1_700_000_000_000, "bulk"));
        }
        let all = svc.recent(10_000);
        assert_eq!(all.len(), 500);
        assert_eq!(all.first().map(|e| e.id.as_str()), Some("ev-499"));
        assert_eq!(all.last().map(|e| e.id.as_str()), Some("ev-0"));
    }

    #[test]
    fn clear_empties_populated_log_and_is_idempotent_on_empty() {
        let svc = EventLogService::new();
        svc.clear();
        assert!(svc.recent(10).is_empty());
        svc.append(event("a", 1_700_000_000_000, "a"));
        svc.append(event("b", 1_700_000_000_000, "b"));
        svc.clear();
        assert!(svc.recent(10).is_empty());
        assert_eq!(svc.recent_text(10), "");
        svc.clear();
        assert!(svc.recent(10).is_empty());
    }

    #[test]
    fn clear_then_append_starts_fresh_and_clone_clear_affects_original() {
        let svc = EventLogService::new();
        svc.append(event("old", 1_700_000_000_000, "old"));
        svc.clone().clear();
        assert!(svc.recent(10).is_empty());
        svc.append(event("new", 1_700_000_000_000, "new"));
        assert_eq!(ids(&svc.recent(10)), vec!["new"]);
    }

    #[test]
    fn recent_text_formats_bulleted_time_and_summary_newest_first() {
        let svc = EventLogService::new();
        svc.append(event("a", 1_700_000_000_000, "hello older"));
        svc.append(event("b", 86_400_000, "hello newer"));
        let text = svc.recent_text(10);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("• ["), "line={}", lines[0]);
        assert!(lines[0].ends_with("] hello newer"), "line={}", lines[0]);
        assert!(lines[0].contains("0:00:00.0"), "line={}", lines[0]);
        assert!(lines[1].ends_with("] hello older"), "line={}", lines[1]);
        assert!(lines[1].contains("22:13:20"), "line={}", lines[1]);
        assert!(!text.ends_with('\n'));
    }

    #[test]
    fn recent_text_honours_limit_zero_one_and_overflow() {
        let svc = EventLogService::new();
        svc.append(event("a", 1_700_000_000_000, "a"));
        svc.append(event("b", 1_700_000_000_000, "b"));
        svc.append(event("c", 1_700_000_000_000, "c"));
        assert_eq!(svc.recent_text(0), "");
        let one = svc.recent_text(1);
        assert_eq!(one.lines().count(), 1);
        assert!(one.ends_with("] c"));
        assert_eq!(svc.recent_text(usize::MAX).lines().count(), 3);
        assert_eq!(svc.recent_text(99).lines().count(), 3);
    }

    #[test]
    fn recent_text_with_empty_summary_keeps_trailing_separator_space() {
        let svc = EventLogService::new();
        svc.append(event("blank", 1_700_000_000_000, ""));
        let text = svc.recent_text(1);
        assert!(text.starts_with("• ["), "text={text:?}");
        assert!(text.ends_with("] "), "text={text:?}");
        assert!(text.contains("22:13:20"), "text={text:?}");
    }

    #[test]
    fn recent_text_uses_empty_time_for_out_of_range_timestamp() {
        let svc = EventLogService::new();
        svc.append(event("far", i64::MAX, "far future"));
        assert_eq!(svc.recent_text(1), "• [] far future");
        let svc = EventLogService::new();
        svc.append(event("neg", -61_000, "before epoch"));
        let text = svc.recent_text(1);
        assert!(text.contains("23:58:59"), "text={text:?}");
        assert!(text.ends_with("] before epoch"), "text={text:?}");
    }

    #[test]
    fn iso_time_covers_epoch_positive_and_next_day() {
        assert!(iso_time(0).contains("1970-01-01"), "{}", iso_time(0));
        assert!(iso_time(0).contains("00:00:00"), "{}", iso_time(0));
        assert!(iso_time(86_400_000).contains("1970-01-02"));
        assert!(iso_time(86_400_000).contains("00:00:00"));
        assert!(iso_time(1_700_000_000_000).contains("2023-11-14"));
        assert!(iso_time(1_700_000_000_000).contains("22:13:20"));
        assert!(iso_time(4_102_444_800_000).contains("2100-01-01"));
    }

    #[test]
    fn format_time_covers_epoch_positive_and_next_day() {
        assert_eq!(format_time(0), "0:00:00.0");
        assert_eq!(format_time(86_400_000), format_time(0));
        assert!(format_time(1_700_000_000_000).contains("22:13:20"));
        assert_eq!(format_time(4_102_444_800_000), format_time(0));
        assert!(!format_time(0).contains("1970"));
    }

    #[test]
    fn time_helpers_truncate_milliseconds_toward_epoch_second() {
        assert_eq!(iso_time(1_700_000_000_999), iso_time(1_700_000_000_000));
        assert_eq!(
            format_time(1_700_000_000_999),
            format_time(1_700_000_000_000)
        );
        assert_eq!(iso_time(-999), iso_time(0));
        assert_eq!(format_time(-999), format_time(0));
        assert_eq!(format_time(-1_500), format_time(-1_000));
        assert_eq!(iso_time(-1_500), iso_time(-1_000));
    }

    #[test]
    fn time_helpers_cover_negative_timestamps_before_epoch() {
        assert!(
            iso_time(-1_000).contains("1969-12-31"),
            "{}",
            iso_time(-1_000)
        );
        assert!(
            iso_time(-1_000).contains("23:59:59"),
            "{}",
            iso_time(-1_000)
        );
        assert!(format_time(-1_000).contains("23:59:59"));
        assert!(iso_time(-61_000).contains("1969-12-31"));
        assert!(format_time(-61_000).contains("23:58:59"));
        assert!(format_time(-3_661_000).contains("22:58:59"));
    }

    #[test]
    fn time_helpers_return_empty_for_out_of_range_timestamps() {
        assert_eq!(iso_time(i64::MAX), "");
        assert_eq!(format_time(i64::MAX), "");
        assert_eq!(iso_time(i64::MIN), "");
        assert_eq!(format_time(i64::MIN), "");
        assert_eq!(iso_time(253_402_300_800_000), "");
        assert_eq!(format_time(253_402_300_800_000), "");
    }

    #[test]
    fn serde_round_trip_preserves_every_field() {
        let mut original = event("id-1", 1_700_000_000_000, "summary");
        original.iso_time = "2023-11-14".to_owned();
        original.category = EventCategory::Memory;
        original.event_type = "journal.write".to_owned();
        original.source = "daemon".to_owned();
        original.autonomous = Some(false);
        original.payload =
            Some(serde_json::json!({"nested": {"list": [1, true, null]}, "n": -2.5}));
        original.inspectable = Some(true);
        let json = serde_json::to_string(&original).expect("serialize event");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap(),
            serde_json::json!({
                "id": "id-1",
                "timestamp": 1_700_000_000_000i64,
                "isoTime": "2023-11-14",
                "category": "memory",
                "type": "journal.write",
                "source": "daemon",
                "textSummary": "summary",
                "autonomous": false,
                "payload": {"nested": {"list": [1, true, null]}, "n": -2.5},
                "inspectable": true
            })
        );
        let fixture: AiriSystemEvent = serde_json::from_str(
            r#"{
            "id": "fixture-id", "timestamp": 1700000000123,
            "isoTime": "2023-11-14T22:13:20.123Z", "category": "memory",
            "type": "journal.import", "source": "fixture", "textSummary": "decoded summary",
            "autonomous": true, "payload": {"entries": ["one", 2], "ok": false},
            "inspectable": false
        }"#,
        )
        .expect("decode literal event");
        assert_eq!(fixture.id, "fixture-id");
        assert_eq!(fixture.timestamp, 1_700_000_000_123);
        assert_eq!(fixture.iso_time, "2023-11-14T22:13:20.123Z");
        assert_eq!(fixture.category, EventCategory::Memory);
        assert_eq!(fixture.event_type, "journal.import");
        assert_eq!(fixture.source, "fixture");
        assert_eq!(fixture.text_summary, "decoded summary");
        assert_eq!(fixture.autonomous, Some(true));
        assert_eq!(
            fixture.payload,
            Some(serde_json::json!({"entries": ["one", 2], "ok": false}))
        );
        assert_eq!(fixture.inspectable, Some(false));
        let back: AiriSystemEvent = serde_json::from_str(&json).expect("deserialize event");
        assert_event_fields_eq(&original, &back);
        let json2 = serde_json::to_string(&back).expect("re-serialize event");
        assert_eq!(json, json2);
    }

    #[test]
    fn serde_uses_camel_case_and_type_field_names() {
        let e = event("id-1", 42, "hello");
        let value = serde_json::to_value(&e).expect("event to value");
        let obj = value.as_object().expect("event object");
        for key in [
            "id",
            "timestamp",
            "isoTime",
            "category",
            "type",
            "source",
            "textSummary",
            "autonomous",
            "payload",
            "inspectable",
        ] {
            assert!(obj.contains_key(key), "missing {key} in {obj:?}");
        }
        assert_eq!(obj.get("isoTime"), Some(&serde_json::json!("")));
        assert_eq!(obj.get("type"), Some(&serde_json::json!("tdd")));
        assert_eq!(obj.get("textSummary"), Some(&serde_json::json!("hello")));
        assert_eq!(obj.get("category"), Some(&serde_json::json!("chat")));
    }

    #[test]
    fn serde_event_categories_are_lowercase_and_round_trip() {
        for (category, wire) in [
            (EventCategory::Vision, "vision"),
            (EventCategory::Tools, "tools"),
            (EventCategory::Chat, "chat"),
            (EventCategory::Proactivity, "proactivity"),
            (EventCategory::Memory, "memory"),
            (EventCategory::Stage, "stage"),
            (EventCategory::Discord, "discord"),
            (EventCategory::Agentic, "agentic"),
        ] {
            let json = serde_json::to_string(&category).expect("serialize category");
            assert_eq!(json, format!("\"{wire}\""));
            let back: EventCategory = serde_json::from_str(&json).expect("deserialize category");
            assert_eq!(back, category);
        }
    }

    #[test]
    fn serde_minimal_event_only_requires_category() {
        let e: AiriSystemEvent =
            serde_json::from_str(r#"{"category":"chat"}"#).expect("minimal event");
        assert_eq!(e.id, "");
        assert_eq!(e.timestamp, 0);
        assert_eq!(e.iso_time, "");
        assert_eq!(e.category, EventCategory::Chat);
        assert_eq!(e.event_type, "");
        assert_eq!(e.source, "");
        assert_eq!(e.text_summary, "");
        assert_eq!(e.autonomous, None);
        assert_eq!(e.payload, None);
        assert_eq!(e.inspectable, None);
    }

    #[test]
    fn serde_explicit_null_option_fields_deserialize_as_none() {
        let e: AiriSystemEvent = serde_json::from_str(
            r#"{"category":"memory","autonomous":null,"payload":null,"inspectable":null}"#,
        )
        .expect("null option fields");
        assert_eq!(e.category, EventCategory::Memory);
        assert_eq!(e.autonomous, None);
        assert_eq!(e.payload, None);
        assert_eq!(e.inspectable, None);
    }

    #[test]
    fn serde_distinguishes_some_false_from_none() {
        let mut e = event("flags", -61_000, "flags");
        e.autonomous = Some(false);
        e.inspectable = Some(false);
        let json = serde_json::to_string(&e).expect("serialize flags");
        assert!(json.contains(r#""autonomous":false"#), "{json}");
        assert!(json.contains(r#""inspectable":false"#), "{json}");
        let back: AiriSystemEvent = serde_json::from_str(&json).expect("deserialize flags");
        assert_eq!(back.autonomous, Some(false));
        assert_eq!(back.inspectable, Some(false));
        assert_eq!(back.timestamp, -61_000);
    }

    #[test]
    fn serde_rejects_unknown_or_missing_category_and_bad_timestamp_type() {
        assert!(serde_json::from_str::<AiriSystemEvent>(r#"{"category":"nope"}"#).is_err());
        assert!(serde_json::from_str::<AiriSystemEvent>(r#"{"id":"x"}"#).is_err());
        assert!(serde_json::from_str::<AiriSystemEvent>(
            r#"{"category":"chat","timestamp":"soon"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<EventCategory>(r#""Chat""#).is_err());
    }

    #[test]
    fn serde_preserves_payload_values_verbatim() {
        for payload in [
            serde_json::json!({"a": [1, 2, {"b": null}]}),
            serde_json::json!("plain"),
            serde_json::json!(42),
            serde_json::json!([true, false]),
        ] {
            let mut e = event("payload", 7, "p");
            e.payload = Some(payload.clone());
            let json = serde_json::to_string(&e).expect("serialize payload");
            let back: AiriSystemEvent = serde_json::from_str(&json).expect("deserialize payload");
            assert_eq!(back.payload, Some(payload));
        }
        // Standard serde Option<Value> maps JSON null back to None.
        let mut null_evt = event("payload-null", 7, "p");
        null_evt.payload = Some(serde_json::Value::Null);
        let null_json = serde_json::to_string(&null_evt).expect("serialize null payload");
        let null_back: AiriSystemEvent =
            serde_json::from_str(&null_json).expect("deserialize null payload");
        assert_eq!(null_back.payload, None);
    }
}
