// SPDX-License-Identifier: MIT

use anima_core::acting::CueParser;
use anima_types::CueKind;

#[test]
fn split_cues_wait_for_complete_markers_and_ignore_other_markers() {
    let mut parser = CueParser::default();

    assert!(parser
        .feed("text <|MOOD:happy|> <|ACT:emotion=calm", false)
        .is_empty());
    let cues = parser.feed("|> tail", false);
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].kind, CueKind::Emotion);
    assert_eq!(cues[0].tag, "calm");
    assert!(parser
        .feed(" <|ACTOR:hero|><|META:emotion=angry|>", false)
        .is_empty());
}

#[test]
fn short_literal_operators_leave_the_following_cue_intact_at_every_split() {
    let input = "left <|> right <|} <|ACT:motion=wave|>";
    for split in 0..=input.len() {
        let mut parser = CueParser::default();
        let mut cues = parser.feed(&input[..split], false);
        cues.extend(parser.feed(&input[split..], true));
        assert_eq!(cues.len(), 1, "split at byte {split}");
        assert_eq!(cues[0].kind, CueKind::Motion);
        assert_eq!(cues[0].tag, "wave");
    }
}

#[test]
fn concurrent_parsers_scope_actors_and_terminal_input_resets_turn_state() {
    let mut first_turn = CueParser::default();
    let mut second_turn = CueParser::default();

    assert!(first_turn.feed("<|ACTOR:hero_1|>", false).is_empty());
    let second = second_turn.feed("<|ACT:emotion=calm|>", false);
    assert_eq!(second[0].actor_id, "default");

    let first = first_turn.feed("<|ACT:motion=wave|>", false);
    assert_eq!(first[0].actor_id, "hero_1");
    assert_eq!(first[0].kind, CueKind::Motion);

    assert!(first_turn
        .feed("<|ACT:emotion=unfinished", false)
        .is_empty());
    assert!(first_turn.feed("", true).is_empty());
    let after_terminal = first_turn.feed("<|ACT:emotion=happy|>", false);
    assert_eq!(after_terminal[0].actor_id, "default");
    assert_eq!(after_terminal[0].tag, "happy");
}
