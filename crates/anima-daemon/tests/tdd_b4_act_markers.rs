// SPDX-License-Identifier: MIT
//! ACT grammar through the production publisher and real bounded event lane.

#[path = "../src/events.rs"]
mod events;

use anima_channel::{EmotionTagData, EventBus, EventLane, EventPayload, EventTopic};
use anima_types::CueKind;
use events::EventPublisher;

fn publisher() -> (EventPublisher, EventLane) {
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

#[test]
fn tdd_b4_act_markers_json_duration_alias_and_identity() {
    let (publisher, lane) = publisher();
    publisher.token_delta("session-b4", "m", r#"<|aCt {"emotion":{"name":"HAPPY","intensity":0.8,"duration":3},"motion":"Peace_Sign","vfx":"magic","aura":"fire","duration":4}|>"#, 0, true, None, None);
    let got = cues(&lane);
    assert_eq!(got.len(), 4);
    assert_eq!(got[0].tag, "happy");
    assert_eq!(got[0].intensity, 0.8);
    assert_eq!(got[0].duration_ms, Some(3000));
    assert_eq!(
        got[1].tag, "Peace_Sign",
        "JSON custom asset names retain case"
    );
    assert_eq!(got[1].kind, CueKind::Motion);
    assert_eq!(got[1].duration_ms, Some(4000));
    assert_eq!(got[2].kind, CueKind::Vfx);
    assert_eq!(got[3].tag, "fire");
    assert!(got
        .iter()
        .all(|cue| cue.session_id.as_deref() == Some("session-b4")));
}

#[test]
fn tdd_b4_act_markers_brace_wrapped_json_defaults_and_dedup() {
    let (publisher, lane) = publisher();
    publisher.token_delta(
        "s",
        "m",
        r#"<|ACT:"emotion":"happy","vfx":"fire","aura":"fire"|}"#,
        0,
        true,
        None,
        None,
    );
    let got = cues(&lane);
    assert_eq!(got.len(), 2, "aura and vfx must not execute twice");
    assert_eq!(got[0].intensity, 1.0);
    assert_eq!(got[0].duration_ms, None);
}

#[test]
fn tdd_b4_act_markers_short_colon_legacy_and_ms_override() {
    let (publisher, lane) = publisher();
    publisher.token_delta("s", "m", r#"<|act:emotion:'HAPPY',motion=wave,intensity:'0.8',duration:3,duration_ms=125,actor=Hero_1><|ACT:emotion=calm|>"#, 0, true, None, None);
    let got = cues(&lane);
    assert_eq!(got.len(), 3);
    assert_eq!(got[0].intensity, 0.8);
    assert_eq!(got[0].duration_ms, Some(125));
    assert_eq!(
        got[0].actor_id, "hero_1",
        "keep legacy explicit actor normalization"
    );
    assert_eq!(
        got[2].intensity, 0.7,
        "short form keeps the historical default"
    );
    assert_eq!(
        got[2].actor_id, "default",
        "explicit actor does not switch the turn"
    );
}

#[test]
fn tdd_b4_act_markers_every_delta_boundary_preserves_actor_and_cues() {
    let input = r#"雪<|ACTOR:hero_1|><|ACT:{"emotion":"HAPPY"}|}<|ACT motion=wave>"#;
    for split in input
        .char_indices()
        .map(|(index, _)| index)
        .chain([input.len()])
    {
        let (publisher, lane) = publisher();
        publisher.token_delta("s", "m", &input[..split], 0, false, None, None);
        publisher.token_delta("s", "m", &input[split..], 1, true, None, None);
        let got = cues(&lane);
        assert_eq!(got.len(), 2, "split at byte {split}");
        assert!(got.iter().all(|cue| cue.actor_id == "hero_1"));
    }
}

#[test]
fn tdd_b4_act_markers_actor_is_turn_scoped_and_explicit_actor_wins() {
    let (publisher, lane) = publisher();
    publisher.token_delta(
        "s",
        "m",
        "<|ACTOR:Hero_1|><|ACT:emotion=happy|>",
        0,
        false,
        None,
        None,
    );
    publisher.token_delta("s", "other", "<|ACT:emotion=happy|>", 0, true, None, None);
    publisher.token_delta(
        "s",
        "m",
        "<|ACT:emotion=calm,actor=other|><|ACTOR:bad/actor|><|ACT:motion=wave|>",
        1,
        true,
        None,
        None,
    );
    publisher.token_delta("s", "m", "<|ACT:emotion=happy|>", 0, true, None, None);
    let got = cues(&lane);
    assert_eq!(
        got.iter()
            .map(|cue| cue.actor_id.as_str())
            .collect::<Vec<_>>(),
        ["Hero_1", "default", "other", "Hero_1", "default"]
    );
}

#[test]
fn tdd_b4_act_markers_bounds_recovery_and_unsupported_calls() {
    let (publisher, lane) = publisher();
    let oversized = format!(
        r#"<|ACT:{{"emotion":"happy","padding":"{}"}}|>"#,
        "雪".repeat(1100)
    );
    publisher.token_delta("s", "m", oversized, 0, false, None, None);
    publisher.token_delta("s", "m", r#"<|ACT:{"call":{"name":"exec"},"emotion":"bad/tag","motion":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}|><|ACT:{"emotion":"happy"}|>"#, 1, true, None, None);
    let got = cues(&lane);
    assert_eq!(
        got.len(),
        1,
        "unsafe, oversized, and arbitrary calls must not dispatch"
    );
    assert_eq!(got[0].tag, "happy");
}

#[test]
fn tdd_b4_act_markers_json_finite_numbers_and_object_duration() {
    let (publisher, lane) = publisher();
    publisher.token_delta("s", "m", r#"<|ACT:{"emotion":{"name":"happy","intensity":9,"duration":"0"},"motion":{"name":"wave","duration":"2.5"},"duration":"4","duration_ms":900}|>"#, 0, true, None, None);
    let got = cues(&lane);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].intensity, 1.0);
    assert_eq!(got[0].duration_ms, Some(0));
    assert_eq!(got[1].duration_ms, Some(2500));
}
