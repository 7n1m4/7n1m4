//! Deterministic integration tests for the public `event_bus` API.
//!
//! Uses only `anima_channel` public exports (re-exported wire types included).
//! No `#[allow(...)]` annotations.

use anima_channel::{
    EventBus, EventLane, EventPayload, EventTopic, GatewayEvent, LipSyncRmsData,
    PresenceChangedData,
};

fn rms(actor: &str, level: f32) -> GatewayEvent {
    GatewayEvent::new(
        EventTopic::LipSyncRms,
        EventPayload::LipSyncRms(LipSyncRmsData {
            actor_id: actor.to_string(),
            level,
            seq: 0,
            ts_ms: 0,
        }),
    )
}

fn presence(subject: &str) -> GatewayEvent {
    GatewayEvent::new(
        EventTopic::PresenceChanged,
        EventPayload::PresenceChanged(PresenceChangedData {
            subject: subject.to_string(),
            state: "online".to_string(),
            seq: 0,
            ts_ms: 0,
        }),
    )
}

fn levels(events: &[GatewayEvent]) -> Vec<f32> {
    events
        .iter()
        .map(|e| match &e.data {
            EventPayload::LipSyncRms(d) => d.level,
            _ => unreachable!(),
        })
        .collect()
}

fn seqs(events: &[GatewayEvent]) -> Vec<u64> {
    events
        .iter()
        .map(|e| match &e.data {
            EventPayload::LipSyncRms(d) => d.seq,
            EventPayload::PresenceChanged(d) => d.seq,
            _ => unreachable!(),
        })
        .collect()
}

#[test]
fn subscribe_unsubscribe_filters_topics() {
    let bus = EventBus::with_defaults();
    let lane = EventLane::new(bus.lane_capacity());
    lane.subscribe(&[EventTopic::LipSyncRms]);
    bus.register_lane(&lane);

    bus.publish(rms("a", 0.1));
    bus.publish(presence("p"));
    assert_eq!(lane.len(), 1);
    assert_eq!(levels(&lane.drain()), vec![0.1]);

    lane.unsubscribe(&[EventTopic::LipSyncRms]);
    bus.publish(rms("b", 0.2));
    assert!(lane.is_empty(), "unsubscribed lane receives nothing");
}

#[test]
fn bus_stamps_monotonic_seq_and_non_decreasing_ts() {
    let bus = EventBus::with_defaults();
    let lane = EventLane::new(bus.lane_capacity());
    lane.subscribe(EventTopic::ALL);
    bus.register_lane(&lane);

    bus.publish(rms("a", 0.1));
    bus.publish(rms("a", 0.2));
    bus.publish(presence("p"));

    let drained = lane.drain();
    assert_eq!(
        seqs(&drained),
        vec![0, 1, 2],
        "seq must be monotonic per publication"
    );

    let ts: Vec<u64> = drained
        .iter()
        .map(|e| match &e.data {
            EventPayload::LipSyncRms(d) => d.ts_ms,
            EventPayload::PresenceChanged(d) => d.ts_ms,
            _ => unreachable!(),
        })
        .collect();
    assert!(
        ts.iter().all(|t| *t > 0),
        "ts_ms must be a real unix millisecond stamp"
    );
    let mut prev = 0u64;
    for t in &ts {
        assert!(*t >= prev, "ts_ms must be non-decreasing");
        prev = *t;
    }
    assert_eq!(bus.next_seq(), 3);
}

#[test]
fn bounded_lane_drops_oldest_on_overflow() {
    let bus = EventBus::new(3);
    let lane = EventLane::new(3);
    lane.subscribe(&[EventTopic::LipSyncRms, EventTopic::PresenceChanged]);
    bus.register_lane(&lane);

    for i in 0..5 {
        bus.publish(rms("a", i as f32));
    }
    assert_eq!(lane.len(), 3, "bounded lane keeps at most capacity events");
    assert_eq!(levels(&lane.drain()), vec![2.0, 3.0, 4.0]);
}

#[test]
fn multiple_subscribers_get_independent_copies() {
    let bus = EventBus::with_defaults();
    let mut lanes: Vec<EventLane> = (0..3)
        .map(|_| {
            let l = EventLane::new(bus.lane_capacity());
            l.subscribe(&[EventTopic::LipSyncRms]);
            l
        })
        .collect();
    for lane in lanes.iter() {
        bus.register_lane(lane);
    }
    assert_eq!(bus.subscriber_count(), 3);

    bus.publish(rms("a", 0.5));
    bus.publish(rms("a", 0.6));

    for lane in &lanes {
        assert_eq!(lane.len(), 2, "each subscriber gets its own copy");
    }
    let first = lanes.remove(0).drain();
    assert_eq!(levels(&first), vec![0.5, 0.6]);
    // Other lanes unaffected by the first lane's drain.
    assert_eq!(lanes[0].len(), 2);
    assert_eq!(lanes[1].len(), 2);
}

#[test]
fn lane_registered_after_publish_gets_current_seq_no_replay() {
    let bus = EventBus::new(4);
    bus.publish(rms("a", 0.1));
    bus.publish(rms("a", 0.2));
    assert_eq!(bus.next_seq(), 2);

    let lane = EventLane::new(4);
    lane.subscribe(&[EventTopic::LipSyncRms]);
    bus.register_lane(&lane);

    bus.publish(rms("a", 0.3));
    let drained = lane.drain();
    assert_eq!(drained.len(), 1, "no replay of pre-registration events");
    assert_eq!(
        seqs(&drained),
        vec![2],
        "new lane starts at current seq counter"
    );
    assert_eq!(bus.next_seq(), 3);
}

#[test]
fn unsubscribe_then_resubscribe_keeps_queued_events_skips_missed() {
    let bus = EventBus::with_defaults();
    let lane = EventLane::new(bus.lane_capacity());
    lane.subscribe(&[EventTopic::LipSyncRms]);
    bus.register_lane(&lane);

    bus.publish(rms("a", 0.1));
    lane.unsubscribe(&[EventTopic::LipSyncRms]);
    bus.publish(rms("a", 0.2)); // published while unsubscribed: not delivered
    lane.subscribe(&[EventTopic::LipSyncRms]);
    bus.publish(rms("a", 0.3));

    let drained = lane.drain();
    assert_eq!(levels(&drained), vec![0.1, 0.3]);
}
