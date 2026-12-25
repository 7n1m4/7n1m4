// SPDX-License-Identifier: MIT
//! Cue tokenizer, ordering, and duration behaviors carried over from the old lifecycle cases.
#![cfg(feature = "ui-test")]

use anima_runtime::display::strip_markers;
use anima_runtime::events::CueParser;
use anima_types::CueKind;

#[test]
fn act_final_resets_sticky_actor_and_partial_is_abandoned() {
    let mut parser = CueParser::default();
    assert!(parser.feed("<|ACTOR:hero_1|>", false).is_empty());
    let explicit = parser.feed("<|ACT:emotion=happy|>", true);
    assert_eq!(explicit.len(), 1);
    assert_eq!(explicit[0].actor_id, "hero_1");
    let next = parser.feed("<|ACT:emotion=happy|>", true);
    assert_eq!(
        next[0].actor_id, "default",
        "finalization resets the sticky actor"
    );
    assert!(parser.feed("<|ACTOR:hero_1|><|ACT:emo", false).is_empty());
    assert!(
        parser.feed("", true).is_empty(),
        "final discards the partial marker"
    );
    assert!(
        parser.feed("tion=happy|>", true).is_empty(),
        "abandoned suffix cannot complete a command"
    );
    assert!(
        parser
            .feed("<|ACTOR:hero_1|><|ACT:emotion=caf\u{e9}", false)
            .is_empty()
    );
    assert!(
        parser.feed("", true).is_empty(),
        "final discards a split UTF-8 partial marker"
    );
    let next_turn = parser.feed("<|ACT:motion=wave|>", true);
    assert_eq!(
        next_turn.len(),
        1,
        "next turn emits a cue after aborted markers"
    );
    assert_eq!(
        next_turn[0].actor_id, "default",
        "aborted actor scope does not leak into the next turn"
    );
    assert_eq!(next_turn[0].kind, CueKind::Motion);
    assert_eq!(next_turn[0].tag, "wave");
    assert_eq!(
        strip_markers("visible caf\u{e9} <|ACT:motion=wave|>text").as_ref(),
        "visible caf\u{e9} text"
    );
}

#[test]
fn cue_durations_missing_is_indefinite_and_zero_is_explicit() {
    let mut parser = CueParser::default();
    let cues = parser.feed(
        "<|ACT:emotion=happy|><|ACT:motion=wave,duration_ms=0|>",
        false,
    );
    assert_eq!(cues.len(), 2);
    assert_eq!(cues[0].kind, CueKind::Emotion);
    assert_eq!(
        cues[0].duration_ms, None,
        "missing duration leaves no deadline"
    );
    assert_eq!(
        cues[1].duration_ms,
        Some(0),
        "zero is an explicit immediate deadline"
    );
}

#[test]
fn ordered_cues_follow_source_actor_order_while_display_drops_delay_and_sticker() {
    let mut parser = CueParser::default();
    let cues = parser.feed(
        "a<|ACTOR:hero_1|><|ACT:emotion=happy|><|DELAY:0.5|>b<|ACT:motion=wave|><|STICKER:x|>",
        true,
    );
    assert_eq!(
        cues.iter()
            .map(|cue| (cue.actor_id.as_str(), cue.kind, cue.tag.as_str()))
            .collect::<Vec<_>>(),
        [
            ("hero_1", CueKind::Emotion, "happy"),
            ("hero_1", CueKind::Motion, "wave")
        ]
    );
    assert_eq!(strip_markers("a<|STICKER:x|>b<|DELAY:0.5|>").as_ref(), "ab");
}
