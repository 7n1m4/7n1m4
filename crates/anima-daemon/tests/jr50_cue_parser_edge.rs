// SPDX-License-Identifier: MIT
//! Edge-case coverage for the public ACT/ACTOR parsing surface
//! (`EventPublisher::token_delta` → bounded `CueParser` in `src/events.rs`).
//!
//! `CueParser` and `feed` are private, so every case is driven through the
//! public `token_delta` entry point and observed on the `EmotionTag` lane,
//! mirroring `tests/tdd_b4_act_markers.rs`.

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

/// Project cues onto a comparable row set (avoids relying on
/// `EmotionTagData` deriving `PartialEq`).
fn rows(got: &[EmotionTagData]) -> Vec<(String, String, CueKind, f32, Option<u64>)> {
    got.iter()
        .map(|cue| {
            (
                cue.actor_id.clone(),
                cue.tag.clone(),
                cue.kind,
                cue.intensity,
                cue.duration_ms,
            )
        })
        .collect()
}

// 1. JSON `<|ACT:{"emotion":{"name":"happy","intensity":0.8,"duration":3}}|>`
//    parses emotion, intensity, and duration.
#[test]
fn jr50_cue_parser_json_emotion_intensity_duration() {
    let (publisher, lane) = publisher();
    publisher.token_delta(
        "session-1",
        "message-1",
        r#"<|ACT:{"emotion":{"name":"happy","intensity":0.8,"duration":3}}|>"#,
        0,
        true,
        None,
        None,
    );
    let got = cues(&lane);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].tag, "happy");
    assert_eq!(got[0].kind, CueKind::Emotion);
    assert_eq!(got[0].intensity, 0.8);
    assert_eq!(got[0].duration_ms, Some(3000));
    assert_eq!(got[0].session_id.as_deref(), Some("session-1"));
}

// 2. Short-form `<|ACT:emotion="sad",motion="wave"|>` parses both cues cleanly.
#[test]
fn jr50_cue_parser_short_form_emotion_and_motion() {
    let (publisher, lane) = publisher();
    publisher.token_delta(
        "s",
        "m",
        r#"<|ACT:emotion="sad",motion="wave"|>"#,
        0,
        true,
        None,
        None,
    );
    let got = cues(&lane);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].tag, "sad");
    assert_eq!(got[0].kind, CueKind::Emotion);
    assert_eq!(got[1].tag, "wave");
    assert_eq!(got[1].kind, CueKind::Motion);
    assert_eq!(got[0].intensity, 0.7);
    assert_eq!(got[1].intensity, 0.7);
}

// 3. `aura` aliases to `vfx` kind.
#[test]
fn jr50_cue_parser_aura_aliases_to_vfx() {
    let (publisher, lane) = publisher();
    publisher.token_delta("s", "m", r#"<|ACT:aura="fire"|>"#, 0, true, None, None);
    let got = cues(&lane);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].tag, "fire");
    assert_eq!(got[0].kind, CueKind::Vfx);
}

// 4. `<|ACTOR:hero_1|>` updates sticky actor for subsequent cues in the same turn.
#[test]
fn jr50_cue_parser_actor_sticky_within_turn() {
    let (publisher, lane) = publisher();
    publisher.token_delta("s", "m", "<|ACTOR:hero_1|>", 0, false, None, None);
    publisher.token_delta("s", "m", "<|ACT:emotion=happy|>", 1, true, None, None);
    let got = cues(&lane);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].actor_id, "hero_1");
    assert_eq!(got[0].tag, "happy");
}

// 5. Splitting a marker byte-by-byte across `token_delta` calls produces
//    identical cues to single-chunk input.
#[test]
fn jr50_cue_parser_byte_splitting_matches_single_chunk() {
    let input = r#"<|ACT:{"emotion":{"name":"happy","intensity":0.8,"duration":3}}|><|ACT:emotion="sad",motion="wave"|>"#;

    let (p_single, lane_single) = publisher();
    p_single.token_delta("s", "m", input, 0, true, None, None);
    let single = rows(&cues(&lane_single));

    let (p_split, lane_split) = publisher();
    let mut index: u64 = 0;
    for ch in input.chars() {
        let mut buf = [0u8; 4];
        let s: &str = ch.encode_utf8(&mut buf);
        index += s.len() as u64;
        p_split.token_delta("s", "m", s, index, false, None, None);
    }
    p_split.token_delta("s", "m", "", index, true, None, None);
    let split = rows(&cues(&lane_split));

    assert_eq!(split, single);
    assert!(!split.is_empty());
}

// 6. Oversized unclosed `<|ACT:` tail (>256 bytes) resets safely without
//    unbounded buffer growth: no cue leaks from the tail, and a fresh turn
//    still parses after a terminal flush.
#[test]
fn jr50_cue_parser_oversized_unclosed_tail_resets() {
    let (publisher, lane) = publisher();
    let padding = "x".repeat(300);
    let unclosed = format!("<|ACT:{{\"emotion\":\"happy\",\"padding\":\"{padding}\"");
    assert!(unclosed.len() > 256);

    publisher.token_delta("s", "m", &unclosed, 0, false, None, None);
    let after_tail = cues(&lane);
    assert!(after_tail.is_empty(), "unclosed tail must emit no cue");

    // Terminal flush resets the bounded parser state.
    publisher.token_delta("s", "m", "", 1, true, None, None);
    publisher.token_delta(
        "s",
        "m2",
        r#"<|ACT:{"emotion":"calm"}|>"#,
        0,
        true,
        None,
        None,
    );
    let got = cues(&lane);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].tag, "calm");
}
