// SPDX-License-Identifier: MIT
//! Integration tests for `anima-daemon` awareness ring edge cases.
//!
//! `ring` is declared privately in the daemon binary (`src/main.rs`) and is
//! not re-exported from the library, so its source is included directly to
//! exercise its exact public API: `RING_CAP`, `RingEvent`, `Ring::new`,
//! `Ring::with_default_cap`, `Ring::push`, `Ring::len`, `Ring::clear`, and
//! the test-gated `Ring::events`.

#[path = "../src/ring.rs"]
mod ring;

use ring::{Ring, RingEvent, RING_CAP};

fn ev(ts_ms: u64, source: &str, event: &str) -> RingEvent {
    RingEvent {
        ts_ms,
        source: source.to_string(),
        event: event.to_string(),
    }
}

// Bounded ring eviction: exceeding the cap evicts the oldest first.
#[test]
fn bounded_eviction_evicts_oldest_first() {
    let mut ring = Ring::new(3);
    ring.push(ev(1, "media", "m1"));
    ring.push(ev(2, "media", "m2"));
    ring.push(ev(3, "media", "m3"));
    ring.push(ev(4, "media", "m4"));
    ring.push(ev(5, "media", "m5"));

    assert_eq!(ring.len(), 3);
    let got: Vec<_> = ring.events().iter().map(|e| e.event.clone()).collect();
    assert_eq!(got, vec!["m3", "m4", "m5"]);
}

// Zero capacity is clamped to one: only the latest event survives.
#[test]
fn zero_capacity_clamped_to_one() {
    let mut ring = Ring::new(0);
    ring.push(ev(1, "power", "stale"));
    ring.push(ev(2, "power", "latest"));

    assert_eq!(ring.len(), 1);
    let got = ring.events();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].ts_ms, 2);
    assert_eq!(got[0].event, "latest");
}

// Capacity one keeps only the most recent event, evicting each predecessor.
#[test]
fn one_capacity_keeps_only_latest() {
    let mut ring = Ring::new(1);
    ring.push(ev(1, "network", "online"));
    ring.push(ev(2, "network", "suspending"));
    ring.push(ev(3, "network", "asleep"));

    assert_eq!(ring.len(), 1);
    let got = ring.events();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].ts_ms, 3);
    assert_eq!(got[0].event, "asleep");
}

// FIFO order is preserved after wrap-around: old events are evicted as new
// ones arrive, and the remaining slice stays in insertion order.
#[test]
fn fifo_order_after_wrap_around() {
    let mut ring = Ring::new(4);
    for i in 1..=4u64 {
        ring.push(ev(i, "media", &format!("m{i}")));
    } // ring == [m1, m2, m3, m4]
    for i in 5..=7u64 {
        ring.push(ev(i, "media", &format!("m{i}")));
    } // ring == [m4, m5, m6, m7]

    assert_eq!(ring.len(), 4);
    let got: Vec<_> = ring.events().iter().map(|e| e.event.clone()).collect();
    assert_eq!(got, vec!["m4", "m5", "m6", "m7"]);
}

// Clear drains the ring; subsequent pushes start fresh and never resurrect
// cleared entries, even after re-overflow.
#[test]
fn clear_drains_and_reuse_evicts_only_post_clear() {
    let mut ring = Ring::new(3);
    ring.push(ev(0, "power", "stale"));
    ring.clear();
    assert_eq!(ring.len(), 0);
    assert!(ring.events().is_empty());

    ring.push(ev(1, "network", "n1"));
    ring.push(ev(2, "network", "n2"));
    assert_eq!(ring.len(), 2);

    for i in 3..=6u64 {
        ring.push(ev(i, "network", &format!("n{i}")));
    }
    assert_eq!(ring.len(), 3);
    let got: Vec<_> = ring.events().iter().map(|e| e.event.clone()).collect();
    assert_eq!(got, vec!["n4", "n5", "n6"]);
    assert!(!got.iter().any(|e| e == "stale"));
}

// Default capacity honors RING_CAP: pushing RING_CAP + 1 evicts exactly the
// oldest, leaving the cap-sized window of the most recent events.
#[test]
fn default_cap_respects_ring_cap_boundary() {
    let mut ring = Ring::with_default_cap();
    assert_eq!(ring.len(), 0);

    for i in 0..=(RING_CAP as u64 + 1) {
        ring.push(ev(i, "media", &format!("e{i}")));
    }

    assert_eq!(ring.len(), RING_CAP as u64);
    let got = ring.events();
    assert_eq!(got.len(), RING_CAP);
    assert_eq!(got[0].ts_ms, 2);
    assert_eq!(got[0].event, "e2");
    assert_eq!(got[RING_CAP - 1].ts_ms, RING_CAP as u64 + 1);
    let last = RING_CAP as u64 + 1;
    assert_eq!(got[RING_CAP - 1].event, format!("e{last}"));
}
