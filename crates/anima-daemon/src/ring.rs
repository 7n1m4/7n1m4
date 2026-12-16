// SPDX-License-Identifier: MIT
//! In-memory awareness ring. Cap 200 (spec §F rail: memory-only metadata
//! verbs), oldest evicted first. Never persisted; lockdown purges via
//! `Ring::clear`.

use std::collections::VecDeque;

pub const RING_CAP: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RingEvent {
    pub ts_ms: u64,
    pub source: String,
    pub event: String,
}

pub struct Ring {
    cap: usize,
    events: VecDeque<RingEvent>,
}

impl Ring {
    pub fn new(cap: usize) -> Self {
        Ring {
            cap: cap.max(1),
            events: VecDeque::with_capacity(cap.min(RING_CAP)),
        }
    }

    pub fn with_default_cap() -> Self {
        Self::new(RING_CAP)
    }

    /// Push one event; evicts the oldest when full.
    pub fn push(&mut self, event: RingEvent) {
        while self.events.len() >= self.cap {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    pub fn len(&self) -> u64 {
        self.events.len() as u64
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }

    #[cfg(test)]
    pub fn events(&self) -> Vec<RingEvent> {
        self.events.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(ts_ms: u64, source: &str, event: &str) -> RingEvent {
        RingEvent {
            ts_ms,
            source: source.to_string(),
            event: event.to_string(),
        }
    }

    #[test]
    fn cap_eviction_evicts_oldest_first() {
        let mut r = Ring::new(3);
        for i in 0..5 {
            r.push(ev(i, "media", &format!("media: {i}")));
        }
        let got = r.events();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].event, "media: 2");
        assert_eq!(got[1].event, "media: 3");
        assert_eq!(got[2].event, "media: 4");
    }

    #[test]
    fn count_and_clear() {
        let mut r = Ring::with_default_cap();
        assert_eq!(r.len(), 0);
        for i in 0..201 {
            r.push(ev(i, "power", "power: on AC"));
        }
        assert_eq!(r.len(), 200);
        assert_eq!(r.events()[0].ts_ms, 1); // 0 was evicted
        r.clear();
        assert_eq!(r.len(), 0);
    }

    #[test]
    fn order_is_fifo() {
        let mut r = Ring::new(10);
        r.push(ev(1, "network", "network: online"));
        r.push(ev(2, "sleep", "sleep: suspending"));
        let got = r.events();
        assert_eq!(got[0].ts_ms, 1);
        assert_eq!(got[1].ts_ms, 2);
    }

    #[test]
    fn clear_then_overflow_reused_ring_evicts_only_post_clear() {
        let mut r = Ring::new(3);
        r.push(ev(0, "power", "power: stale"));
        r.clear();
        r.push(ev(1, "network", "network: 1"));
        let only = r.events();
        assert_eq!(r.len(), 1);
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].ts_ms, 1);
        assert_eq!(only[0].event, "network: 1");
        for i in 2..=5 {
            r.push(ev(i, "network", &format!("network: {i}")));
        }
        let got = r.events();
        assert_eq!(r.len(), 3);
        assert_eq!(got.len(), 3);
        assert_eq!(
            got.iter().map(|e| e.ts_ms).collect::<Vec<_>>(),
            vec![3, 4, 5]
        );
        assert_eq!(got[0].event, "network: 3");
        assert_eq!(got[2].event, "network: 5");
        assert!(got.iter().all(|e| e.event != "power: stale"));
    }
}

#[cfg(test)]
mod tdd_w059_tests {
    use super::*;

    fn ev(ts_ms: u64, event: &str) -> RingEvent {
        RingEvent {
            ts_ms,
            source: "tdd-w059".to_string(),
            event: event.to_string(),
        }
    }

    #[test]
    fn w059_push_beyond_cap_evicts_oldest_first_and_caps_len() {
        let mut ring = Ring::new(3);
        for i in 1..=5u64 {
            ring.push(ev(i, &format!("s{i}")));
        }
        assert_eq!(ring.len(), 3);
        let got = ring.events();
        assert_eq!(
            got.iter().map(|e| e.ts_ms).collect::<Vec<_>>(),
            vec![3, 4, 5]
        );
        assert_eq!(got[0].event, "s3");
        assert_eq!(got[2].event, "s5");
        assert!(got.iter().all(|e| e.source == "tdd-w059"));
    }

    #[test]
    fn w059_clear_resets_len_and_allows_repush() {
        let mut ring = Ring::new(4);
        ring.push(ev(10, "a"));
        ring.push(ev(11, "b"));
        assert_eq!(ring.len(), 2);
        ring.clear();
        assert_eq!(ring.len(), 0);
        assert!(ring.events().is_empty());
        ring.push(ev(12, "c"));
        assert_eq!(ring.len(), 1);
        assert_eq!(ring.events()[0].event, "c");
        assert_eq!(ring.events()[0].ts_ms, 12);
    }

    #[test]
    fn w059_with_default_cap_evicts_beyond_ring_cap() {
        let mut ring = Ring::with_default_cap();
        assert_eq!(ring.len(), 0);
        for i in 0..=(RING_CAP as u64 + 4) {
            ring.push(ev(i, &format!("e{i}")));
        }
        assert_eq!(ring.len(), RING_CAP as u64);
        let got = ring.events();
        assert_eq!(got.len(), RING_CAP);
        assert_eq!(got[0].ts_ms, 5);
        assert_eq!(got[0].event, "e5");
        assert_eq!(got[RING_CAP - 1].ts_ms, RING_CAP as u64 + 4);
    }

    #[test]
    fn w059_push_preserves_insertion_order_not_timestamp_order() {
        let mut ring = Ring::new(10);
        ring.push(ev(30, "third-ts"));
        ring.push(ev(10, "first-ts"));
        ring.push(ev(20, "second-ts"));
        assert_eq!(ring.len(), 3);
        let got = ring.events();
        assert_eq!(
            got.iter().map(|e| e.ts_ms).collect::<Vec<_>>(),
            vec![30, 10, 20]
        );
        assert_eq!(got[1].event, "first-ts");
    }

    #[test]
    fn w059_zero_cap_is_clamped_to_one() {
        let mut ring = Ring::new(0);
        ring.push(ev(1, "old"));
        ring.push(ev(2, "new"));
        assert_eq!(ring.len(), 1);
        let got = ring.events();
        assert_eq!(got[0].event, "new");
        assert_eq!(got[0].ts_ms, 2);
    }
}
