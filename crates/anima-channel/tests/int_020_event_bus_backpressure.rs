//! Deterministic integration tests for `anima_channel`'s EventBus:
//! multi-subscriber fan-out, topic filtering, monotonic `seq`/`ts_ms`,
//! slow-consumer overflow/lag without blocking fast subscribers, and
//! unsubscribe/drop cleanup.
//!
//! Uses only `anima_channel` public exports (re-exported wire types included).
//! No `#[allow(...)]` annotations.

use anima_channel::{
    EventBus, EventLane, EventPayload, EventTopic, GatewayEvent, LipSyncRmsData,
    PresenceChangedData, StatusChangedData,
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

fn status(core_available: bool) -> GatewayEvent {
    GatewayEvent::new(
        EventTopic::StatusChanged,
        EventPayload::StatusChanged(StatusChangedData {
            core_available,
            store_available: true,
            store_health: "ok".to_string(),
            seq: 0,
            ts_ms: 0,
        }),
    )
}

fn seq_of(event: &GatewayEvent) -> u64 {
    match &event.data {
        EventPayload::LipSyncRms(d) => d.seq,
        EventPayload::PresenceChanged(d) => d.seq,
        EventPayload::StatusChanged(d) => d.seq,
        _ => unreachable!(),
    }
}

fn ts_of(event: &GatewayEvent) -> u64 {
    match &event.data {
        EventPayload::LipSyncRms(d) => d.ts_ms,
        EventPayload::PresenceChanged(d) => d.ts_ms,
        EventPayload::StatusChanged(d) => d.ts_ms,
        _ => unreachable!(),
    }
}

#[test]
fn multi_subscriber_overlapping_topics_receives_only_matching_events() {
    let bus = EventBus::with_defaults();
    let a = EventLane::new(bus.lane_capacity());
    a.subscribe(&[EventTopic::LipSyncRms, EventTopic::PresenceChanged]);
    let b = EventLane::new(bus.lane_capacity());
    b.subscribe(&[EventTopic::LipSyncRms, EventTopic::StatusChanged]);
    let c = EventLane::new(bus.lane_capacity());
    c.subscribe(EventTopic::ALL);
    bus.register_lane(&a);
    bus.register_lane(&b);
    bus.register_lane(&c);
    assert_eq!(bus.subscriber_count(), 3);

    bus.publish(rms("x", 0.1));
    bus.publish(presence("s1"));
    bus.publish(status(true));
    bus.publish(rms("y", 0.2));

    let a_topics: Vec<EventTopic> = a.drain().into_iter().map(|e| e.topic).collect();
    let b_topics: Vec<EventTopic> = b.drain().into_iter().map(|e| e.topic).collect();
    let c_topics: Vec<EventTopic> = c.drain().into_iter().map(|e| e.topic).collect();
    assert_eq!(
        a_topics,
        vec![
            EventTopic::LipSyncRms,
            EventTopic::PresenceChanged,
            EventTopic::LipSyncRms
        ],
        "lane a receives only its subscribed topics"
    );
    assert_eq!(
        b_topics,
        vec![
            EventTopic::LipSyncRms,
            EventTopic::StatusChanged,
            EventTopic::LipSyncRms
        ],
        "lane b receives only its subscribed topics"
    );
    assert_eq!(
        c_topics,
        vec![
            EventTopic::LipSyncRms,
            EventTopic::PresenceChanged,
            EventTopic::StatusChanged,
            EventTopic::LipSyncRms
        ],
        "lane c subscribed to ALL receives every event"
    );
}

#[test]
fn seq_is_monotonic_unique_and_contiguous_under_concurrent_publishers() {
    let bus = EventBus::new(256);
    let lane = EventLane::new(256);
    lane.subscribe(EventTopic::ALL);
    bus.register_lane(&lane);
    assert_eq!(bus.next_seq(), 0);

    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let bus = bus.clone();
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                for _ in 0..64 {
                    bus.publish(rms("a", 0.1));
                }
            });
        }
    });

    let events = lane.drain();
    assert_eq!(
        events.len(),
        256,
        "every published event reaches the ALL lane"
    );
    let seqs: Vec<u64> = events.iter().map(seq_of).collect();
    assert_eq!(
        seqs,
        (0..256).collect::<Vec<_>>(),
        "concurrent publishes stamped under one bus lock yield a contiguous monotonic seq range"
    );
    assert_eq!(bus.next_seq(), 256);
}

#[test]
fn ts_ms_is_positive_and_non_decreasing_with_seq() {
    let bus = EventBus::with_defaults();
    let lane = EventLane::new(bus.lane_capacity());
    lane.subscribe(EventTopic::ALL);
    bus.register_lane(&lane);

    for i in 0..8u64 {
        bus.publish(rms("actor", i as f32 / 8.0));
    }
    let events = lane.drain();
    let mut prev_ts: Option<u64> = None;
    for (i, event) in events.iter().enumerate() {
        assert_eq!(seq_of(event), i as u64, "seq matches publication order");
        let ts = ts_of(event);
        assert!(ts > 0, "bus stamps a real unix millisecond timestamp");
        if let Some(prev) = prev_ts {
            assert!(ts >= prev, "ts_ms is non-decreasing with seq");
        }
        prev_ts = Some(ts);
    }
}

#[test]
fn slow_consumer_overflow_does_not_block_or_drop_fast_subscribers() {
    let capacity = 4;
    let bus = EventBus::new(capacity);
    let slow = EventLane::new(capacity);
    slow.subscribe(EventTopic::ALL);
    let fast = EventLane::new(capacity);
    fast.subscribe(EventTopic::ALL);
    bus.register_lane(&slow);
    bus.register_lane(&fast);

    // Publish more than capacity; both lanes bounded identically, each drops
    // oldest independently. The fast subscriber is never blocked and keeps
    // its own newest window; the slow subscriber's lag is isolated.
    for i in 0..(capacity + 6) {
        bus.publish(rms("a", i as f32));
    }

    let slow_events = slow.drain();
    let fast_events = fast.drain();
    assert_eq!(slow_events.len(), capacity, "slow lane bounded to capacity");
    assert_eq!(fast_events.len(), capacity, "fast lane bounded to capacity");
    let slow_levels: Vec<f32> = slow_events
        .iter()
        .map(|e| match &e.data {
            EventPayload::LipSyncRms(d) => d.level,
            _ => unreachable!(),
        })
        .collect();
    let fast_levels: Vec<f32> = fast_events
        .iter()
        .map(|e| match &e.data {
            EventPayload::LipSyncRms(d) => d.level,
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(
        slow_levels, fast_levels,
        "independent lanes converge on the same newest window"
    );
    assert_eq!(
        slow_levels,
        vec![6.0, 7.0, 8.0, 9.0],
        "each lane keeps the newest `capacity` events"
    );
    assert_eq!(
        bus.subscriber_count(),
        2,
        "overflow never ejects subscribers"
    );
}

#[test]
fn slow_control_subscriber_preserves_control_over_realtime_under_overflow() {
    // A slow lane subscribed to both realtime (rms) and control (status).
    // When full, a control event evicts a realtime sample first, so control
    // traffic survives a realtime burst even on the slow consumer.
    let capacity = 3;
    let bus = EventBus::new(capacity);
    let slow = EventLane::new(capacity);
    slow.subscribe(&[EventTopic::LipSyncRms, EventTopic::StatusChanged]);
    bus.register_lane(&slow);

    bus.publish(rms("a", 0.1));
    bus.publish(rms("a", 0.2));
    bus.publish(rms("a", 0.3)); // lane full: [0.1, 0.2, 0.3]
    bus.publish(status(true)); // control: evicts a realtime sample, keeps control

    let events = slow.drain();
    assert_eq!(events.len(), capacity);
    assert!(events.iter().any(|e| e.topic == EventTopic::StatusChanged));
    assert!(events.iter().any(|e| e.topic == EventTopic::LipSyncRms));
    let has_high_rate = events
        .iter()
        .any(|e| matches!(&e.data, EventPayload::LipSyncRms(d) if d.level == 0.3));
    assert!(
        has_high_rate,
        "the newest realtime sample survives alongside control"
    );
}

#[test]
fn unsubscribe_stops_new_delivery_while_queued_events_survive() {
    let bus = EventBus::with_defaults();
    let lane = EventLane::new(bus.lane_capacity());
    lane.subscribe(&[EventTopic::LipSyncRms]);
    bus.register_lane(&lane);

    bus.publish(rms("a", 0.1));
    lane.unsubscribe(&[EventTopic::LipSyncRms]);
    bus.publish(rms("a", 0.2));
    bus.publish(presence("s")); // not subscribed anyway
    lane.subscribe(&[EventTopic::LipSyncRms]);
    bus.publish(rms("a", 0.3));

    let drained = lane.drain();
    let levels: Vec<f32> = drained
        .iter()
        .map(|e| match &e.data {
            EventPayload::LipSyncRms(d) => d.level,
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(
        levels,
        vec![0.1, 0.3],
        "queued event survives unsubscribe; event published while unsubscribed is not delivered; resubscribe resumes delivery"
    );
    assert!(lane.subscribed_topics().contains(&EventTopic::LipSyncRms));
}

#[test]
fn dropped_lane_is_pruned_on_next_publish_and_subscriber_count_decays() {
    let bus = EventBus::with_defaults();
    let alive = EventLane::new(bus.lane_capacity());
    alive.subscribe(&[EventTopic::LipSyncRms]);
    bus.register_lane(&alive);
    assert_eq!(bus.subscriber_count(), 1);

    {
        let gone = EventLane::new(bus.lane_capacity());
        gone.subscribe(&[EventTopic::LipSyncRms]);
        bus.register_lane(&gone);
        assert_eq!(bus.subscriber_count(), 2);
    } // `gone` dropped; only a Weak is held by the bus

    bus.publish(rms("a", 0.1)); // publish triggers pruning of dead Weak entries
    assert_eq!(bus.subscriber_count(), 1, "dropped lane pruned from bus");
    assert_eq!(alive.len(), 1, "live lane still receives the event");
    alive.drain();
}

#[test]
fn lane_registered_after_publish_gets_no_replay_of_earlier_events() {
    let bus = EventBus::with_defaults();
    let early = EventLane::new(bus.lane_capacity());
    early.subscribe(EventTopic::ALL);
    bus.register_lane(&early);
    bus.publish(rms("a", 0.1));
    bus.publish(rms("a", 0.2));

    let late = EventLane::new(bus.lane_capacity());
    late.subscribe(EventTopic::ALL);
    bus.register_lane(&late);
    bus.publish(rms("a", 0.3));

    let early_events = early.drain();
    let late_events = late.drain();
    assert_eq!(
        early_events.len(),
        3,
        "early lane receives all events published after its registration"
    );
    assert_eq!(
        late_events.len(),
        1,
        "late lane receives nothing published before it registered"
    );
    assert_eq!(
        seq_of(&early_events[0]),
        0,
        "early lane's first event retains its original seq"
    );
    assert_eq!(
        seq_of(&late_events[0]),
        2,
        "late lane's event stamped with the bus's current seq, not reset"
    );
}

#[test]
fn publish_with_no_lanes_advances_seq_and_stamps_first_lane_from_current_counter() {
    let bus = EventBus::new(4);
    assert_eq!(bus.next_seq(), 0);
    assert_eq!(bus.subscriber_count(), 0);
    bus.publish(rms("a", 0.1));
    bus.publish(presence("s"));
    assert_eq!(
        bus.next_seq(),
        2,
        "seq is consumed even with no receiving lanes"
    );

    let lane = EventLane::new(4);
    lane.subscribe(&[EventTopic::LipSyncRms, EventTopic::PresenceChanged]);
    bus.register_lane(&lane);
    bus.publish(rms("b", 0.9));
    let drained = lane.drain();
    assert_eq!(drained.len(), 1);
    assert_eq!(
        seq_of(&drained[0]),
        2,
        "new lane stamped from current bus counter"
    );
    assert_eq!(bus.next_seq(), 3);
}

#[test]
fn independent_lane_queues_drain_separately_without_cross_talk() {
    let bus = EventBus::with_defaults();
    let a = EventLane::new(bus.lane_capacity());
    a.subscribe(&[EventTopic::LipSyncRms]);
    let b = EventLane::new(bus.lane_capacity());
    b.subscribe(&[EventTopic::PresenceChanged]);
    bus.register_lane(&a);
    bus.register_lane(&b);

    bus.publish(rms("a", 0.1));
    bus.publish(rms("a", 0.2));
    bus.publish(presence("s1"));
    bus.publish(rms("a", 0.3));

    assert_eq!(a.len(), 3, "lane a buffers only its matching events");
    assert_eq!(b.len(), 1, "lane b buffers only its matching events");
    let a_levels: Vec<f32> = a
        .drain()
        .into_iter()
        .map(|e| match &e.data {
            EventPayload::LipSyncRms(d) => d.level,
            _ => unreachable!(),
        })
        .collect();
    let b_subjects: Vec<String> = b
        .drain()
        .into_iter()
        .map(|e| match &e.data {
            EventPayload::PresenceChanged(d) => d.subject.clone(),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(a_levels, vec![0.1, 0.2, 0.3]);
    assert_eq!(b_subjects, vec!["s1"]);
    // Draining one lane leaves the other untouched until it is drained too.
    bus.publish(rms("a", 0.4));
    assert_eq!(a.len(), 1, "lane a receives new event after drain");
    assert_eq!(b.len(), 0, "lane b still empty after its earlier drain");
}

#[test]
fn enqueue_bypasses_subscription_while_bus_publish_respects_it() {
    let lane = EventLane::new(4); // no subscriptions at all
    lane.enqueue(rms("x", 0.5));
    assert_eq!(
        lane.len(),
        1,
        "direct enqueue is the low-level buffer op and does not filter"
    );
    let bus = EventBus::new(4);
    bus.register_lane(&lane);
    bus.publish(rms("x", 0.6));
    assert_eq!(
        lane.len(),
        1,
        "bus publish must not deliver to an unsubscribed lane"
    );
    lane.subscribe(&[EventTopic::LipSyncRms]);
    bus.publish(rms("x", 0.7));
    assert_eq!(lane.len(), 2, "after subscribing, bus publish delivers");
}
