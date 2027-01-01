//! Deterministic edge-case tests for `EventLogService`.
//! (covers: empty start, ordering/limit, 500-entry ring cap, recent(0),
//! recent_text formatting, clear)

use anima_core::event_log::{EventCategory, EventLogService};
use anima_core::AiriSystemEvent;

fn make_event(id: &str, ts: i64, summary: &str) -> AiriSystemEvent {
    AiriSystemEvent {
        id: id.to_owned(),
        timestamp: ts,
        iso_time: String::new(),
        category: EventCategory::Chat,
        event_type: "edge".to_owned(),
        source: "jr50".to_owned(),
        text_summary: summary.to_owned(),
        autonomous: None,
        payload: None,
        inspectable: None,
    }
}

#[test]
fn fresh_service_is_empty() {
    let log = EventLogService::new();
    assert!(log.recent(10).is_empty());
    assert!(log.recent_text(10).is_empty());

    // A newly constructed log stays empty even after another log receives
    // events: the ring is per instance, not shared process state.
    let other = EventLogService::new();
    other.append(make_event("e1", 1000, "elsewhere"));
    assert_eq!(other.recent(10).len(), 1);
    assert!(log.recent(10).is_empty());
    assert!(log.recent_text(10).is_empty());
}

#[test]
fn appending_preserves_order_and_respects_limit() {
    let log = EventLogService::new();
    let e1 = make_event("e1", 1000, "first");
    let e2 = make_event("e2", 2000, "second");
    let e3 = make_event("e3", 3000, "third");

    log.append(e1);
    log.append(e2);
    log.append(e3);

    // newest first
    let recent = log.recent(10);
    assert_eq!(recent.len(), 3);
    assert_eq!(recent[0].id, "e3");
    assert_eq!(recent[1].id, "e2");
    assert_eq!(recent[2].id, "e1");

    // limit N
    let two = log.recent(2);
    assert_eq!(two.len(), 2);
    assert_eq!(two[0].id, "e3");
    assert_eq!(two[1].id, "e2");
}

#[test]
fn over_500_events_evict_oldest_first() {
    let log = EventLogService::new();
    let mut ids = Vec::new();
    for i in 0..600 {
        ids.push(format!("ev-{i}"));
        log.append(make_event(
            &format!("ev-{i}"),
            i as i64,
            &format!("summary {i}"),
        ));
    }

    let recent = log.recent(600);
    assert_eq!(recent.len(), 500);
    // oldest evicted: ev-0 should be gone; newest present: ev-599
    let ids_recent: Vec<String> = recent.iter().map(|e| e.id.clone()).collect();
    assert!(!ids_recent.contains(&"ev-0".to_string()));
    assert_eq!(recent[0].id, "ev-599");
    assert_eq!(recent[499].id, "ev-100");
}

#[test]
fn recent_zero_returns_empty_without_panic() {
    let log = EventLogService::new();
    log.append(make_event("a", 1, "a"));
    log.append(make_event("b", 2, "b"));
    let empty = log.recent(0);
    assert!(empty.is_empty());
}

#[test]
fn recent_text_formats_stored_events() {
    let log = EventLogService::new();
    log.append(make_event("t1", 1_700_000_000_000, "alpha"));
    log.append(make_event("t2", 1_700_000_001_000, "beta"));

    let text = log.recent_text(10);
    assert!(!text.is_empty());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].contains("beta"),
        "newest first: got {:?}",
        lines[0]
    );
    assert!(lines[1].contains("alpha"));
    assert!(lines[0].starts_with("• ["));
    assert!(lines[1].starts_with("• ["));
}

#[test]
fn clear_empties_all_entries() {
    let log = EventLogService::new();
    for i in 0..10 {
        log.append(make_event(
            &format!("c-{i}"),
            i as i64,
            &format!("c-summary {i}"),
        ));
    }
    assert_eq!(log.recent(10).len(), 10);

    log.clear();
    assert!(log.recent(10).is_empty());
    assert!(log.recent_text(10).is_empty());
}
