// SPDX-License-Identifier: MIT
//! Deterministic edge-case integration tests for the public `event_log` API,
//! exercised only through `anima_core`'s public exports.

use anima_core::{AiriSystemEvent, EventCategory, EventLogService};

fn event(id: &str, ts: i64, summary: &str) -> AiriSystemEvent {
    AiriSystemEvent {
        id: id.to_owned(),
        timestamp: ts,
        iso_time: String::new(),
        category: EventCategory::Chat,
        event_type: "edge".to_owned(),
        source: "edge".to_owned(),
        text_summary: summary.to_owned(),
        autonomous: None,
        payload: None,
        inspectable: None,
    }
}

fn ids(events: &[AiriSystemEvent]) -> Vec<String> {
    events.iter().map(|e| e.id.clone()).collect()
}

#[test]
fn recent_returns_newest_first_by_append_order() {
    let svc = EventLogService::new();
    svc.append(event("a", 1_700_000_000_000, "a"));
    svc.append(event("b", 1_700_000_001_000, "b"));
    svc.append(event("c", 1_700_000_002_000, "c"));
    assert_eq!(ids(&svc.recent(10)), vec!["c", "b", "a"]);
}

#[test]
fn recent_honours_zero_one_and_overflow_limits() {
    let svc = EventLogService::new();
    svc.append(event("a", 1_700_000_000_000, "a"));
    svc.append(event("b", 1_700_000_001_000, "b"));
    svc.append(event("c", 1_700_000_002_000, "c"));
    assert!(svc.recent(0).is_empty());
    assert_eq!(ids(&svc.recent(1)), vec!["c"]);
    assert_eq!(ids(&svc.recent(2)), vec!["c", "b"]);
    assert_eq!(ids(&svc.recent(3)), vec!["c", "b", "a"]);
    assert_eq!(ids(&svc.recent(4)), vec!["c", "b", "a"]);
    assert_eq!(ids(&svc.recent(usize::MAX)), vec!["c", "b", "a"]);
}

#[test]
fn recent_text_honours_limits_and_bullets_newest_first() {
    let svc = EventLogService::new();
    svc.append(event("a", 1_700_000_000_000, "older"));
    svc.append(event("b", 1_700_000_001_000, "newer"));
    assert_eq!(svc.recent_text(0), "");
    let one = svc.recent_text(1);
    assert_eq!(one.lines().count(), 1);
    assert!(one.ends_with("] newer"));
    assert!(one.starts_with("• ["));
    let all = svc.recent_text(usize::MAX);
    assert_eq!(all.lines().count(), 2);
    assert!(!all.ends_with('\n'));
    assert!(all.lines().next().unwrap().contains("newer"));
    assert!(all.lines().nth(1).unwrap().contains("older"));
}

#[test]
fn eviction_keeps_exactly_last_500_newest_first() {
    let svc = EventLogService::new();
    for i in 0..505 {
        svc.append(event(&format!("ev-{i}"), 1_700_000_000_000 + i64::from(i), "bulk"));
    }
    let all = svc.recent(usize::MAX);
    assert_eq!(all.len(), 500);
    assert_eq!(all.first().map(|e| e.id.as_str()), Some("ev-504"));
    assert_eq!(all.last().map(|e| e.id.as_str()), Some("ev-5"));
    assert_eq!(ids(&svc.recent(3)), vec!["ev-504", "ev-503", "ev-502"]);
}

#[test]
fn clear_empties_populated_log_and_is_idempotent() {
    let svc = EventLogService::new();
    svc.append(event("a", 1_700_000_000_000, "a"));
    svc.append(event("b", 1_700_000_001_000, "b"));
    assert!(!svc.recent(10).is_empty());
    svc.clear();
    assert!(svc.recent(10).is_empty());
    assert_eq!(svc.recent_text(10), "");
    svc.clear();
    svc.clear();
    assert!(svc.recent(10).is_empty());
    svc.append(event("fresh", 1_700_000_002_000, "fresh"));
    assert_eq!(ids(&svc.recent(10)), vec!["fresh"]);
}

#[test]
fn empty_and_unicode_summaries_round_trip() {
    let svc = EventLogService::new();
    svc.append(event("blank", 1_700_000_000_000, ""));
    svc.append(event("uni", 1_700_000_001_000, "héllo wörld 🎉 日本語"));
    let text = svc.recent_text(usize::MAX);
    assert!(text.contains("héllo wörld 🎉 日本語"));
    let blank_text = svc.recent_text(2);
    let blank_line = blank_text.lines().nth(1).unwrap();
    assert!(blank_line.ends_with("] "), "blank line = {blank_line:?}");
}

#[test]
fn clone_shares_state_while_new_instance_is_independent() {
    let svc = EventLogService::new();
    let clone = svc.clone();
    svc.append(event("a", 1_700_000_000_000, "a"));
    assert_eq!(ids(&clone.recent(10)), vec!["a"]);
    let other = EventLogService::new();
    other.append(event("b", 1_700_000_001_000, "b"));
    assert_eq!(ids(&svc.recent(10)), vec!["a"]);
    assert_eq!(ids(&other.recent(10)), vec!["b"]);
}

#[test]
fn explicit_id_timestamp_and_iso_are_preserved_verbatim() {
    let svc = EventLogService::new();
    let mut e = event("kept-id", 1_700_000_000_000, "kept");
    e.iso_time = "CUSTOM-ISO".to_owned();
    let stored = svc.append(e);
    assert_eq!(stored.id, "kept-id");
    assert_eq!(stored.timestamp, 1_700_000_000_000);
    assert_eq!(stored.iso_time, "CUSTOM-ISO");
    assert_eq!(svc.recent(1)[0].id, "kept-id");
}
