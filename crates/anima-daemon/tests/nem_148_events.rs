// SPDX-License-Identifier: MIT
//! Deterministic integration tests for edge cases of `src/events.rs`.
//!
//! Driven exclusively through the public `EventPublisher` API and observed on
//! a real bounded event lane. `events` is a private module of `main.rs`, so
//! it is pulled in via `#[path]`. No `src/` file is modified.

#[path = "../src/events.rs"]
mod events;

use anima_channel::{EmotionTagData, EventBus, EventLane, EventPayload, EventTopic};
use anima_types::CueKind;
use events::EventPublisher;

fn make_publisher() -> (EventPublisher, EventLane) {
    let bus = EventBus::with_defaults();
    let lane = EventLane::new(bus.lane_capacity());
    lane.subscribe(&[EventTopic::EmotionTag]);
    bus.register_lane(&lane);
    (EventPublisher::new(bus), lane)
}

fn cues(lane: &EventLane) -> Vec<EmotionTagData> {
    lane.drain()
        .into_iter()
        .map(|event| match event.data {
            EventPayload::EmotionTag(cue) => cue,
            other => panic!("unexpected payload: {other:?}"),
        })
        .collect()
}

/// Malformed markers never emit executable cues.
#[test]
fn nem_148_malformed_markers_never_emit_cues() {
    let (pub_, lane) = make_publisher();
    for marker in [
        "<|ACT>",
        "<|ACT:>",
        "<|ACT:not-json",
        "<|ACT:[1,2,3]",
        "<|ACT:{\"emotion\":\"happy\"",
        "<|ACT:12345",
    ] {
        pub_.token_delta("s", "m", marker, 0, true, None, None);
    }
    assert!(
        cues(&lane).is_empty(),
        "malformed markers must not emit cues"
    );

    // A final unterminated tail also yields nothing.
    let (pub_, lane) = make_publisher();
    pub_.token_delta("s", "m", "<|ACT:emotion=happy", 0, false, None, None);
    pub_.token_delta("s", "m", "", 1, true, None, None);
    assert!(cues(&lane).is_empty());
}

/// The JSON `call` field and arbitrary unknown keys never become cues.
#[test]
fn nem_148_call_field_never_becomes_a_cue() {
    let (pub_, lane) = make_publisher();
    pub_.token_delta(
        "s",
        "m",
        r#"<|ACT:{"call":{"name":"exec","args":[]},"emotion":"happy","motion":"wave"}|>"#,
        0,
        true,
        None,
        None,
    );
    let got = cues(&lane);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].tag, "happy");
    assert_eq!(got[0].kind, CueKind::Emotion);
    assert_eq!(got[1].tag, "wave");
    assert_eq!(got[1].kind, CueKind::Motion);

    // Short form: `call` is an unknown key, skipped; emotion still executes.
    let (pub_, lane) = make_publisher();
    pub_.token_delta(
        "s",
        "m",
        "<|ACT:call=exec,emotion=calm|>",
        0,
        true,
        None,
        None,
    );
    let got = cues(&lane);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].tag, "calm");
}

/// A marker split exactly at the `|` / `>` terminator boundary still parses.
#[test]
fn nem_148_split_marker_at_pipe_gt_boundary() {
    // `<|` split across deltas.
    let (pub_, lane) = make_publisher();
    pub_.token_delta("s", "m", "<", 0, false, None, None);
    pub_.token_delta("s", "m", "|ACT:emotion=happy|>", 1, true, None, None);
    let got = cues(&lane);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].tag, "happy");

    // `|` / `>` split across deltas; no cue until terminator completes.
    let (pub_, lane) = make_publisher();
    pub_.token_delta("s", "m", "<|ACT:emotion=calm|", 0, false, None, None);
    assert!(cues(&lane).is_empty());
    pub_.token_delta("s", "m", ">", 1, true, None, None);
    let got = cues(&lane);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].tag, "calm");
}

/// An unsafe `ACTOR` tag keeps the previous (or default) actor id.
#[test]
fn nem_148_unsafe_actor_keeps_previous_or_default() {
    // Unsafe actor is ignored: the cue falls back to the default actor.
    let (pub_, lane) = make_publisher();
    pub_.token_delta(
        "s",
        "m",
        "<|ACTOR:bad/actor|><|ACT:emotion=happy|>",
        0,
        true,
        None,
        None,
    );
    let got = cues(&lane);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].actor_id, "default");
    assert_eq!(got[0].tag, "happy");

    // A safe actor switches; a later unsafe actor does not roll back.
    let (pub_, lane) = make_publisher();
    pub_.token_delta("s", "m", "<|ACTOR:hero_1|>", 0, false, None, None);
    pub_.token_delta("s", "m", "<|ACTOR:bad tag|>", 1, false, None, None);
    pub_.token_delta("s", "m", "<|ACT:emotion=calm|>", 2, true, None, None);
    let got = cues(&lane);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].actor_id, "hero_1");
    assert_eq!(got[0].tag, "calm");
}

/// `duration_ms` wins over `duration` when both are present.
#[test]
fn nem_148_duration_ms_wins_over_duration() {
    let (pub_, lane) = make_publisher();
    pub_.token_delta(
        "s",
        "m",
        "<|ACT:emotion=happy,duration=5,duration_ms=250|>",
        0,
        true,
        None,
        None,
    );
    let got = cues(&lane);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].duration_ms, Some(250));
}

/// Daemon events round-trip through the bus: topic matches, seq/ts stamped,
/// and no secret-bearing keys leak into serialization.
#[test]
fn nem_148_event_serialization_sweep() {
    use anima_channel::GatewayEvent;

    let (pub_, lane) = {
        let bus = EventBus::with_defaults();
        let lane = EventLane::new(bus.lane_capacity());
        lane.subscribe(EventTopic::ALL);
        bus.register_lane(&lane);
        (EventPublisher::new(bus), lane)
    };

    pub_.token_delta("s1", "m1", "hi", 0, true, None, None);
    pub_.emotion_tag(
        Some("s1".into()),
        "actor",
        "happy",
        CueKind::Emotion,
        0.8,
        Some(500),
        None,
    );
    pub_.status_changed(true, true, "ok", None);
    pub_.settings_changed("captions");
    pub_.presence_changed("gateway", "online", None);
    pub_.acp_update("s1", "agent_message_chunk", Some("hello"));

    let drained = lane.drain();
    assert!(drained.iter().map(|event| event.topic).eq([
        EventTopic::TokenDelta,
        EventTopic::EmotionTag,
        EventTopic::StatusChanged,
        EventTopic::SettingsChanged,
        EventTopic::PresenceChanged,
        EventTopic::AcpEvent,
    ]));
    let forbidden = [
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
    ];
    for (seq, event) in drained.iter().enumerate() {
        let seq = seq as u64;
        assert_eq!(event.data.topic(), event.topic, "topic mismatch: {event:?}");
        let data = serde_json::to_value(&event.data).unwrap();
        let obj = data.as_object().expect("payload serializes to an object");
        assert_eq!(obj["seq"], seq, "bus stamps monotonic seq");
        assert!(obj["ts_ms"].as_u64().unwrap_or(0) > 0, "bus stamps ts_ms");
        for key in &forbidden {
            assert!(
                !obj.contains_key(*key),
                "forbidden field {key} leaked in {data}"
            );
        }
    }

    // Correlation ids are preserved verbatim.
    let corr_id = serde_json::json!({ "rpc": 7 });
    let (pub_, lane) = {
        let bus = EventBus::with_defaults();
        let lane = EventLane::new(bus.lane_capacity());
        lane.subscribe(&[EventTopic::PresenceChanged, EventTopic::TokenDelta]);
        bus.register_lane(&lane);
        (EventPublisher::new(bus), lane)
    };
    pub_.presence_changed("screen", "offline", Some(corr_id.clone()));
    pub_.token_delta("s", "m", "x", 0, true, None, Some(corr_id.clone()));
    let drained = lane.drain();
    assert_eq!(drained.len(), 2);
    for event in &drained {
        assert_eq!(
            event.id.as_ref(),
            Some(&corr_id),
            "correlation id preserved: {event:?}"
        );
    }
    let GatewayEvent { topic, id, .. } = &drained[0];
    assert_eq!(*topic, EventTopic::PresenceChanged);
    assert_eq!(id.as_ref(), Some(&corr_id));
}
