// SPDX-License-Identifier: MIT
//! Legacy UST transform and ACT marker behaviors against the runtime owners.
#![cfg(feature = "ui-test")]

use anima_core::acting::CueParser;
use anima_runtime::voice::{
    BracketAction, LegacyMode, LinkMode, ReplacementKind, ReplacementRule, UstOptions, apply_ust,
};
use anima_types::CueKind;

fn rule(kind: ReplacementKind, pattern: &str, replacement: &str) -> ReplacementRule {
    ReplacementRule {
        kind,
        pattern: pattern.into(),
        replacement: replacement.into(),
        case_sensitive: false,
        whole_word: false,
    }
}

#[test]
fn ust_raw_link_keeps_markdown_syntax_verbatim() {
    let options = UstOptions {
        asterisks: Some(BracketAction::PassThrough),
        links: LinkMode::Raw,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust("[label](https://x.test/p) hello", Some(&options)),
        "[label](https://x.test/p) hello"
    );
}

#[test]
fn ust_link_mute_and_raw_differ_from_extract_text() {
    let input = "a [lbl](https://x.test) b";
    let base = UstOptions {
        asterisks: Some(BracketAction::PassThrough),
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(apply_ust(input, Some(&base)), "a lbl b");
    let mute = UstOptions {
        links: LinkMode::Mute,
        ..base.clone()
    };
    assert_eq!(apply_ust(input, Some(&mute)), "a b");
    let raw = UstOptions {
        links: LinkMode::Raw,
        ..base
    };
    assert_eq!(apply_ust(input, Some(&raw)), input);
}

#[test]
fn ust_legacy_mode_flatten_custom_and_strip_characters() {
    let bracketed = "*hi* [there] (you) <pal>";
    let flatten = UstOptions {
        legacy_mode: Some(LegacyMode::Flatten),
        strip_html: false,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(apply_ust(bracketed, Some(&flatten)), "hi there you pal");

    let custom = UstOptions {
        legacy_mode: Some(LegacyMode::Custom),
        strip_html: false,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(apply_ust(bracketed, Some(&custom)), bracketed);

    let strip = UstOptions {
        legacy_custom_strip_chars: "#%@§".into(),
        ..custom.clone()
    };
    assert_eq!(
        apply_ust("keep*this #gone @all %done §end", Some(&strip)),
        "keep*this gone all done end"
    );
    assert_eq!(apply_ust("§§a#b%c@d§", Some(&strip)), "abcd");

    let empty = UstOptions {
        legacy_custom_strip_chars: String::new(),
        ..custom
    };
    assert_eq!(apply_ust("a#b @c", Some(&empty)), "a#b @c");

    let ignore_strip = UstOptions {
        legacy_mode: Some(LegacyMode::Flatten),
        legacy_custom_strip_chars: "#".into(),
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("*a#b*", Some(&ignore_strip)), "a#b");
}

#[test]
fn ust_custom_bracket_actions_are_independent() {
    let opts = |action: BracketAction| UstOptions {
        custom_bracket_enabled: true,
        custom_bracket_start: "{".into(),
        custom_bracket_end: "}".into(),
        custom_bracket_action: action,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust("keep {gone} end", Some(&opts(BracketAction::Mute))),
        "keep end"
    );
    assert_eq!(
        apply_ust("say {softly} now", Some(&opts(BracketAction::Flatten))),
        "say softly now"
    );
    assert_eq!(
        apply_ust("say {softly} now", Some(&opts(BracketAction::Token))),
        "say <|softly|> now"
    );
    assert_eq!(
        apply_ust("say {softly} now", Some(&opts(BracketAction::PassThrough))),
        "say {softly} now"
    );
    assert_eq!(
        apply_ust("say {softly} now", Some(&opts(BracketAction::Ignore))),
        "say {softly} now"
    );

    let disabled = UstOptions {
        custom_bracket_enabled: false,
        custom_bracket_start: "{".into(),
        custom_bracket_end: "}".into(),
        custom_bracket_action: BracketAction::Mute,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust("say {softly} now", Some(&disabled)),
        "say {softly} now"
    );

    let empty = UstOptions {
        custom_bracket_enabled: true,
        custom_bracket_start: String::new(),
        custom_bracket_end: String::new(),
        custom_bracket_action: BracketAction::Mute,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust("say {softly} now", Some(&empty)),
        "say {softly} now"
    );

    let per_bracket = UstOptions {
        asterisks: Some(BracketAction::Ignore),
        square_brackets: Some(BracketAction::PassThrough),
        parentheses: Some(BracketAction::Ignore),
        angle_brackets: Some(BracketAction::PassThrough),
        strip_html: false,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust("*a* [b] (c) <d>", Some(&per_bracket)),
        "*a* [b] (c) <d>"
    );
}

#[test]
fn ust_strip_symbols_keeps_letters_digits_and_spoken_punctuation() {
    let symbols = UstOptions {
        strip_symbols: true,
        strip_emojis: false,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust("café $5 @50% off; don't pay #now!", Some(&symbols)),
        "café 5 50 off; don't pay now!"
    );
    let default_symbols = UstOptions {
        strip_emojis: false,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust("pay $5 @ 50% #now", Some(&default_symbols)),
        "pay $5 @ 50% #now"
    );
}

#[test]
fn ust_replacement_backreferences_expand_js_style_groups() {
    let literal = UstOptions {
        tilde_replacement: None,
        custom_replacements: vec![rule(ReplacementKind::Text, "ab", "$0-$x-$9-end")],
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("ab cd", Some(&literal)), "$0-$x--end cd");

    let twelve = UstOptions {
        tilde_replacement: None,
        custom_replacements: vec![rule(
            ReplacementKind::Regex,
            "(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)",
            "$12|$11|$1|$1x|$$",
        )],
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust("abcdefghijkl end", Some(&twelve)),
        "l|k|a|ax|$ end"
    );

    let out_of_range = UstOptions {
        tilde_replacement: None,
        custom_replacements: vec![rule(ReplacementKind::Regex, "(a)(b)", "$19/$29/$3")],
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("ab", Some(&out_of_range)), "a9/b9/");

    let trailing = UstOptions {
        tilde_replacement: None,
        custom_replacements: vec![rule(ReplacementKind::Regex, "(x)(y)", "[$2][$1]")],
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("xy", Some(&trailing)), "[y][x]");
    let terminal = UstOptions {
        custom_replacements: vec![rule(ReplacementKind::Regex, "(x)(y)", "$2$1")],
        ..trailing
    };
    assert_eq!(apply_ust("xy", Some(&terminal)), "yx");
}

#[test]
fn act_json_object_uses_outer_duration_and_per_object_ms() {
    let mut parser = CueParser::default();
    let cues = parser.feed(
        "<|ACT:\"emotion\":\"happy\",\"aura\":{\"name\":\"Magic\",\"duration_ms\":120},\"duration\":\"4\"|>",
        false,
    );
    assert_eq!(cues.len(), 2);
    assert_eq!(cues[0].kind, CueKind::Emotion);
    assert_eq!(cues[0].tag, "happy");
    assert_eq!(cues[0].actor_id, "default");
    assert_eq!(cues[0].intensity, 1.0);
    assert_eq!(cues[0].duration_ms, Some(4000));
    assert_eq!(cues[1].kind, CueKind::Vfx);
    assert_eq!(cues[1].tag, "Magic");
    assert_eq!(cues[1].duration_ms, Some(120));
}

#[test]
fn act_short_defaults_and_local_actor_override() {
    let mut parser = CueParser::default();
    let cues = parser.feed(
        "<|ACTOR:Hero_1|><|ACT:emotion=HAPPY,actor=Other,duration=3,duration_ms=10|><|ACT motion:Wave><|ACTOR:bad/id|><|ACT:vfx=fire|>",
        false,
    );
    assert_eq!(cues.len(), 3);
    assert_eq!(
        (
            cues[0].kind,
            cues[0].tag.as_str(),
            cues[0].actor_id.as_str()
        ),
        (CueKind::Emotion, "happy", "other")
    );
    assert_eq!((cues[0].intensity, cues[0].duration_ms), (0.7, Some(10)));
    assert_eq!(
        (
            cues[1].kind,
            cues[1].tag.as_str(),
            cues[1].actor_id.as_str()
        ),
        (CueKind::Motion, "wave", "Hero_1")
    );
    assert_eq!((cues[1].intensity, cues[1].duration_ms), (0.7, None));
    assert_eq!(
        (
            cues[2].kind,
            cues[2].tag.as_str(),
            cues[2].actor_id.as_str()
        ),
        (CueKind::Vfx, "fire", "Hero_1")
    );
    assert_eq!((cues[2].intensity, cues[2].duration_ms), (0.7, None));
}

#[test]
fn act_delay_markers_never_emit_cues_or_spoken_text() {
    let mut parser = CueParser::default();
    let text = "before<|DELAY:0.5|><|DELAY:49|><|DELAY:50|><|DELAY:10001|><|DELAY:-1|><|DELAY:0|><|DELAY:NaN|><|DELAY:nope|><|DELAY:Infinity|>after";
    assert!(parser.feed(text, false).is_empty());
    assert_eq!(
        anima_runtime::display::message_preview(anima_runtime::display::strip_markers(text)),
        "beforeafter"
    );
}

#[test]
fn act_unfinished_and_unknown_markers_stay_unspoken() {
    let mut parser = CueParser::default();
    assert!(parser.feed("hello<|ACT:emotion=happy", false).is_empty());
    assert!(parser.feed("", true).is_empty());
    assert!(parser.feed("new turn", true).is_empty());
    assert_eq!(
        anima_runtime::display::strip_markers("a<|unknown:private|>b").as_ref(),
        "ab"
    );
    assert_eq!(
        anima_runtime::display::strip_markers("a < b > c").as_ref(),
        "a < b > c"
    );
    let cues = parser.feed("a<|ACT:emotion=happy|>b", false);
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].kind, CueKind::Emotion);
    assert_eq!(cues[0].tag, "happy");
}

#[test]
fn act_bounded_markers_recover_without_nested_execution() {
    let prefix = format!(
        "<|ACT:{{\"emotion\":\"happy\",\"padding\":\"{}\"",
        "雪".repeat(2000)
    );
    let mut tokenizer = CueParser::default();
    assert!(tokenizer.feed(&prefix, false).is_empty());
    // The padding string is already closed. An extra quote opens a new,
    // unterminated string, so neither apparent terminator nor cue is active.
    assert!(tokenizer.feed("\"}|><|ACT:motion=wave|>", true).is_empty());

    assert!(tokenizer.feed(&prefix, false).is_empty());
    let cues = tokenizer.feed("}|><|ACT:motion=wave|>", true);
    assert_eq!(cues.len(), 1);
    assert_eq!(
        (cues[0].kind, cues[0].tag.as_str()),
        (CueKind::Motion, "wave")
    );

    let mut parser = CueParser::default();
    assert!(parser
        .feed(
            &format!(
                "<|ACT:{{\"call\":{{\"name\":\"exec\"}},\"emotion\":\"bad/tag\",\"motion\":\"{}\"}}|>",
                "a".repeat(33)
            ),
            false,
        )
        .is_empty());
    let deduped = CueParser::default().feed(
        "<|ACT:emotion=happy,emotion=happy,aura=fire,vfx=fire|>",
        false,
    );
    assert_eq!(
        deduped
            .iter()
            .map(|cue| cue.tag.as_str())
            .collect::<Vec<_>>(),
        ["happy", "fire"]
    );
}

#[test]
fn act_quoted_delimiters_do_not_cut_json_or_execute_arbitrary_keys() {
    let cues = CueParser::default().feed(
        "<|ACT:{\"padding\":\"x > |} y\",\"emotion\":\"happy\",\"call\":\"exec\"}|>",
        false,
    );
    assert_eq!(cues.len(), 1);
    assert_eq!(
        (cues[0].kind, cues[0].tag.as_str(), cues[0].duration_ms),
        (CueKind::Emotion, "happy", None)
    );
    assert_eq!(cues[0].intensity, 1.0);

    let nested = CueParser::default().feed(
        "<|ACT:{\"emotion\":{\"name\":\"happy\",\"intensity\":\"NaN\",\"duration\":-1},\"duration\":2}|>",
        false,
    );
    assert_eq!(nested.len(), 1);
    assert_eq!(nested[0].duration_ms, Some(2000));

    let nan = CueParser::default().feed("<|ACT:emotion=happy,intensity=NaN,duration=90|>", false);
    assert_eq!(nan.len(), 1);
    assert_eq!(nan[0].intensity, 0.7);
    assert_eq!(nan[0].duration_ms, None);

    assert!(
        CueParser::default()
            .feed(
                "<|ACT:{\"emotion\":42,\"motion\":{},\"vfx\":\"bad tag\"}|>",
                false
            )
            .is_empty()
    );

    let zero = CueParser::default().feed("<|ACT:emotion=happy,intensity=-1,duration=0|>", false);
    assert_eq!(zero.len(), 1);
    assert_eq!((zero[0].intensity, zero[0].duration_ms), (0.0, Some(0)));
}
