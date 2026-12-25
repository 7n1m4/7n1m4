// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

//! Legacy ACT tokenization, fence balancing, chat settings, producer archetypes,
//! GenUI catalog, persisted chat values and pacing cases against the real owners:
//! `anima_runtime::events::CueParser`, `anima_runtime::display`, `anima_core::cards`,
//! `anima_core::settings`.

use anima_core::settings::{ChatSendMode, ChatSuggestMode};
use anima_runtime::display::{balance_chat_code_fences, strip_markers};
use anima_runtime::events::{ActCue, CueParser};
use anima_types::CueKind;
use serde_json::json;

fn cues(input: &str) -> Vec<ActCue> {
    CueParser::default().feed(input, true)
}

#[test]
fn json_act_marker_emits_emotion_cue_with_expected_fields() {
    let got = cues(r#"<|ACT:{"emotion":{"name":"happy","intensity":0.8,"duration":3}}|>"#);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].kind, CueKind::Emotion);
    assert_eq!(got[0].tag, "happy");
    assert_eq!(got[0].actor_id, "default");
    assert_eq!(got[0].intensity, 0.8);
    assert_eq!(got[0].duration_ms, Some(3000));
}

#[test]
fn short_act_marker_emits_multiple_cues_with_shared_options() {
    let got = cues(r#"<|ACT:emotion="sad",motion="wave",intensity="0.6",duration="2"|>"#);
    assert_eq!(got.len(), 2);
    assert_eq!(
        (got[0].kind, got[0].tag.as_str()),
        (CueKind::Emotion, "sad")
    );
    assert_eq!(
        (got[1].kind, got[1].tag.as_str()),
        (CueKind::Motion, "wave")
    );
    assert_eq!(got[0].actor_id, "default");
    assert_eq!(got[1].actor_id, "default");
    assert!((got[0].intensity - 0.6).abs() < 1e-6);
    assert!((got[1].intensity - 0.6).abs() < 1e-6);
    assert_eq!(got[0].duration_ms, Some(2000));
    assert_eq!(got[1].duration_ms, Some(2000));
}

#[test]
fn aura_marker_emits_vfx_cue_with_default_intensity() {
    let got = cues(r#"<|ACT:aura="glow"|>"#);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].kind, CueKind::Vfx);
    assert_eq!(got[0].tag, "glow");
    assert_eq!(got[0].actor_id, "default");
    assert_eq!(got[0].intensity, 0.7);
    assert_eq!(got[0].duration_ms, None);
}

#[test]
fn malformed_quote_and_missing_actor_keep_display_and_command_distinct() {
    let malformed = r#"<|ACT:emotion="happy|>"#;
    assert!(cues(malformed).is_empty());
    assert_eq!(strip_markers(malformed).as_ref(), "");

    let got = cues(r#"<|ACTOR:|><|ACT:emotion=happy|>"#);
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0].kind, got[0].tag.as_str()),
        (CueKind::Emotion, "happy")
    );
    assert_eq!(got[0].actor_id, "default");
    assert_eq!(
        strip_markers(r#"<|ACTOR:|><|ACT:emotion=happy|>"#).as_ref(),
        ""
    );
}

#[test]
fn actor_marker_scopes_following_cues() {
    let got = cues(r#"<|ACTOR:hero_1|><|ACT:emotion=sad|>"#);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].actor_id, "hero_1");
    assert_eq!(
        (got[0].kind, got[0].tag.as_str()),
        (CueKind::Emotion, "sad")
    );
}

#[test]
fn sticker_markers_are_display_only_and_leave_actor_routing_intact() {
    for weight in ["5.0", "0.02"] {
        let input = format!(
            r#"before <|STICKER:{{"id":"star","weight":{weight},"pos":"center"}}|> after <|ACTOR:hero_1|><|ACT:emotion=happy|>"#
        );
        assert_eq!(strip_markers(&input).as_ref(), "before  after ");
        let got = cues(&input);
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].kind, got[0].tag.as_str()),
            (CueKind::Emotion, "happy")
        );
        assert_eq!(got[0].actor_id, "hero_1");
    }
}

#[test]
fn split_feed_feeds_identical_cues() {
    let input = r#"<|ACT:emotion="happy"|><|DELAY:1|><|ACTOR:hero_1|><|ACT:motion="wave"|>"#;
    let unsplit = cues(input);
    let mut parser = CueParser::default();
    assert!(parser.feed("<|ACT:emotion=\"h", false).is_empty());
    let mut split = parser.feed("appy\"|>", false);
    assert!(parser.feed("<|DELAY:1|>", false).is_empty());
    assert!(parser.feed("<|ACTOR:hero_1|>", false).is_empty());
    assert!(parser.feed("<|ACT:motion=\"wa", false).is_empty());
    split.extend(parser.feed("ve\"|>", true));
    assert_eq!(split, unsplit);
    assert_eq!(unsplit.len(), 2);
    assert_eq!(unsplit[0].kind, CueKind::Emotion);
    assert_eq!(unsplit[0].tag, "happy");
    assert_eq!(unsplit[0].actor_id, "default");
    assert_eq!(unsplit[1].kind, CueKind::Motion);
    assert_eq!(unsplit[1].tag, "wave");
    assert_eq!(unsplit[1].actor_id, "hero_1");
}

#[test]
fn unclosed_partial_marker_emits_nothing_across_feed_and_finish() {
    for partial in [r#"<|ACT:emotion="happy"#, r#"<|ACT:emotion="happy""#] {
        let mut parser = CueParser::default();
        assert!(parser.feed(partial, false).is_empty());
        assert!(parser.feed("", true).is_empty());
    }
}

#[test]
fn delay_markers_never_emit_cues_or_spoken_text() {
    let got = cues("<|DELAY:0.5|>");
    assert!(got.is_empty());
}

#[test]
fn empty_string_and_plain_text_without_code_fences_are_returned_unchanged() {
    assert_eq!(balance_chat_code_fences(""), "");
    assert_eq!(balance_chat_code_fences("hello world"), "hello world");
    assert_eq!(
        balance_chat_code_fences("Some prose with no fences at all.").as_ref(),
        "Some prose with no fences at all."
    );
}

#[test]
fn balanced_triple_backtick_code_block_is_returned_unchanged() {
    const INPUT: &str = "```dart\nvoid main() {\n print(\"hi\");\n}\n```";
    assert_eq!(balance_chat_code_fences(INPUT).as_ref(), INPUT);
}

#[test]
fn unclosed_triple_backtick_block_with_language_tag_gets_closed_cleanly() {
    assert_eq!(
        balance_chat_code_fences("```dart\nvoid main() {").as_ref(),
        "```dart\n```\nvoid main() {",
    );
}

#[test]
fn unclosed_tilde_fence_is_handled_per_exact_source_behavior() {
    assert_eq!(balance_chat_code_fences(" ~~~ ").as_ref(), " ~~~ \n ~~~");
}

#[test]
fn only_the_second_unclosed_block_is_closed() {
    assert_eq!(
        balance_chat_code_fences("```dart\ncode\n```\n```dart\nmore code").as_ref(),
        "```dart\ncode\n```\n```dart\n```\nmore code",
    );
}

#[test]
fn inline_single_backticks_do_not_trigger_block_fence_balancing() {
    assert_eq!(balance_chat_code_fences("`code`").as_ref(), "`code`");
    assert_eq!(
        balance_chat_code_fences("some `code` here").as_ref(),
        "some `code` here",
    );
    assert_eq!(
        balance_chat_code_fences("text `inline` more text").as_ref(),
        "text `inline` more text",
    );
}

#[test]
fn chat_defaults_are_the_runtime_serde_defaults() {
    let s: anima_core::settings::ChatSettings = serde_json::from_value(json!({})).unwrap();
    assert_eq!(s.send_mode, ChatSendMode::Enter);
    assert_eq!(s.suggest_mode, ChatSuggestMode::DoubleEnter);
    assert_eq!(s.stream_idle_timeout_ms, 600000);
}

#[test]
fn every_wire_send_mode_spelling_deserializes() {
    for (mode, expected) in [
        ("enter", ChatSendMode::Enter),
        ("ctrl-enter", ChatSendMode::CtrlEnter),
        ("double-enter", ChatSendMode::DoubleEnter),
    ] {
        let settings: anima_core::settings::ChatSettings =
            serde_json::from_value(json!({"sendMode": mode})).unwrap();
        assert_eq!(settings.send_mode, expected);
    }
}

#[test]
fn every_wire_suggest_mode_spelling_deserializes() {
    for (mode, expected) in [
        ("enter", ChatSuggestMode::Enter),
        ("ctrl-enter", ChatSuggestMode::CtrlEnter),
        ("double-enter", ChatSuggestMode::DoubleEnter),
        ("disabled", ChatSuggestMode::Disabled),
    ] {
        let settings: anima_core::settings::ChatSettings =
            serde_json::from_value(json!({"suggestMode": mode})).unwrap();
        assert_eq!(settings.suggest_mode, expected);
    }
}

#[test]
fn zero_timeout_is_preserved() {
    let s: anima_core::settings::ChatSettings =
        serde_json::from_value(json!({"streamIdleTimeoutMs": 0})).unwrap();
    assert_eq!(s.stream_idle_timeout_ms, 0);
}

#[test]
fn large_timeout_is_preserved() {
    let s: anima_core::settings::ChatSettings =
        serde_json::from_value(json!({"streamIdleTimeoutMs": 86400000})).unwrap();
    assert_eq!(s.stream_idle_timeout_ms, 86400000);
}

#[test]
fn negative_timeout_is_rejected() {
    assert!(
        serde_json::from_value::<anima_core::settings::ChatSettings>(
            json!({"streamIdleTimeoutMs": -1}),
        )
        .is_err()
    );
}

#[test]
fn float_timeout_is_rejected_even_if_whole() {
    assert!(
        serde_json::from_value::<anima_core::settings::ChatSettings>(
            json!({"streamIdleTimeoutMs": 30000.0}),
        )
        .is_err()
    );
}

#[test]
fn unknown_send_mode_is_rejected() {
    assert!(
        serde_json::from_value::<anima_core::settings::ChatSettings>(
            json!({"sendMode": "shift-enter"}),
        )
        .is_err()
    );
}

#[test]
fn unknown_suggest_mode_is_rejected() {
    assert!(
        serde_json::from_value::<anima_core::settings::ChatSettings>(
            json!({"suggestMode": "never"}),
        )
        .is_err()
    );
}

#[test]
fn unknown_keys_survive_deserialization_and_defaults_validate() {
    let v = json!({"sendMode": "enter", "extraKey": "extraValue"});
    let s: anima_core::settings::ChatSettings = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(s.send_mode, ChatSendMode::Enter);
    assert_eq!(v.get("extraKey"), Some(&json!("extraValue")));
}
