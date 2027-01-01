//! Deterministic integration tests for `anima_core::dating_sim_choices`
//! public exports: choice parsing/validation, weight bounds, malformed/empty
//! JSON choices, and deterministic ordering.

use anima_core::dating_sim_choices::ParseError;
use anima_core::dating_sim_choices::{
    evaluate_parameters, extract_json_object, parse_choices, parse_narrative,
    NARRATIVE_MAX_CHOICES, NARRATIVE_MAX_CHOICE_BYTES, NARRATIVE_MAX_SUBTITLE_BYTES,
};

#[test]
fn choice_ids_and_order_are_deterministic_t0_to_t3() {
    let raw = r#"{"subtitle":"S","topics":["one","two","three","four","five","six"]}"#;
    let parsed = parse_choices(raw).unwrap();
    assert_eq!(parsed.subtitle, "S");
    assert_eq!(parsed.choices.len(), NARRATIVE_MAX_CHOICES);
    let ids: Vec<_> = parsed.choices.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["t0", "t1", "t2", "t3"]);
    let texts: Vec<_> = parsed.choices.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts, ["one", "two", "three", "four"]);
    // Weights carry zero defaults for plain-string topics.
    for c in &parsed.choices {
        assert_eq!(c.positive_score_change, 0.0);
        assert_eq!(c.negative_score_change, 0.0);
    }
}

#[test]
fn deterministic_order_preserved_with_malformed_middle_topics() {
    // Non-string/non-object topics become empty zero-weighted placeholders
    // but keep their index; blank text is filtered only in parse_narrative.
    let raw = r#"{"subtitle":"S","topics":["Stay",42,null,"Go",{"text":"Extra"}]}"#;
    let parsed = parse_choices(raw).unwrap();
    assert_eq!(parsed.choices.len(), NARRATIVE_MAX_CHOICES);
    let texts: Vec<_> = parsed.choices.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts, ["Stay", "", "", "Go"]);
    let ids: Vec<_> = parsed.choices.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["t0", "t1", "t2", "t3"]);
}

#[test]
fn weight_bounds_any_magnitude_pass_through_unclamped() {
    // The prompt's -20..20 window is advisory; any magnitude passes through
    // parse_choices unchanged. Clamping happens in evaluate_parameters.
    let raw = r#"{"subtitle":"S","topics":[{"text":"a","positive":1e308,"negative":-1e308}]}"#;
    let parsed = parse_choices(raw).unwrap();
    assert_eq!(parsed.choices[0].positive_score_change, 1e308);
    assert_eq!(parsed.choices[0].negative_score_change, -1e308);
}

#[test]
fn evaluate_parameters_clamps_weight_changes_to_zero_and_one_hundred() {
    // Extreme deltas clamp only to 0 and 100; missing/non-numeric untouched.
    let low = evaluate_parameters(
        r#"{"intimacyChange":-999,"tensionChange":-999}"#,
        30.0,
        40.0,
    )
    .unwrap();
    assert_eq!(low.intimacy, 0.0);
    assert_eq!(low.tension, 0.0);

    let high =
        evaluate_parameters(r#"{"intimacyChange":999,"tensionChange":999}"#, 30.0, 40.0).unwrap();
    assert_eq!(high.intimacy, 100.0);
    assert_eq!(high.tension, 100.0);

    let none = evaluate_parameters(
        r#"{"intimacyChange":"10","tensionChange":true}"#,
        30.0,
        40.0,
    )
    .unwrap();
    assert_eq!((none.intimacy, none.tension), (30.0, 40.0));
}

#[test]
fn malformed_and_empty_json_choices_return_explicit_errors() {
    // No braces at all.
    let err = parse_choices("no json here").unwrap_err();
    assert_eq!(err.to_string(), "No JSON object found in response");

    // Truncated JSON.
    assert!(matches!(
        parse_choices(r#"{"topics":}"#).unwrap_err(),
        ParseError::InvalidJson(_)
    ));

    // Missing topics array.
    assert!(matches!(
        parse_choices("{}"),
        Err(ParseError::MissingTopics)
    ));
    assert!(matches!(
        parse_choices(r#"{"topics":"not-array"}"#),
        Err(ParseError::MissingTopics)
    ));
    assert!(matches!(
        parse_choices(r#"{"topics":42}"#),
        Err(ParseError::MissingTopics)
    ));
}

#[test]
fn parse_narrative_empty_subtitle_and_choice_caps_are_deterministic() {
    // Empty subtitle is a validation failure; error must not echo raw text.
    let err = parse_narrative(r#"{"topics":["ok"]}"#).unwrap_err();
    assert!(err.to_string().contains("subtitle"), "{err}");
    assert!(!err.to_string().contains("SECRET"));

    // All-blank choices is a validation failure.
    let err = parse_narrative(r#"{"subtitle":"Hi","topics":["  ",""]}"#).unwrap_err();
    assert!(err.to_string().contains("choices"), "{err}");

    // Choices beyond 4 are trimmed; each choice capped at 512 bytes.
    let long = "x".repeat(600);
    let raw = format!(r#"{{"subtitle":"Hi","topics":["{long}","a","b","c","d","e"]}}"#);
    let out = parse_narrative(&raw).unwrap();
    assert_eq!(out.choices.len(), NARRATIVE_MAX_CHOICES);
    assert_eq!(out.choices[0].len(), NARRATIVE_MAX_CHOICE_BYTES);
    assert_eq!(out.choices[1..], ["a", "b", "c"]);

    // Subtitle capped at 4 KiB.
    let long_sub = "y".repeat(5000);
    let raw = format!(r#"{{"subtitle":"{long_sub}","topics":["ok"]}}"#);
    let out = parse_narrative(&raw).unwrap();
    assert_eq!(out.subtitle.len(), NARRATIVE_MAX_SUBTITLE_BYTES);
}

#[test]
fn extract_json_object_deterministic_first_to_last_brace_span() {
    let raw = r#"preamble {"a":1} middle {"b":2} postamble"#;
    let span = extract_json_object(raw).unwrap();
    assert_eq!(span, r#"{"a":1} middle {"b":2}"#);
    // Reversed braces: last '}' before first '{' => NoJsonObject.
    assert!(matches!(
        extract_json_object("} {"),
        Err(ParseError::NoJsonObject)
    ));
    // Missing either brace => NoJsonObject.
    assert!(matches!(
        extract_json_object("{"),
        Err(ParseError::NoJsonObject)
    ));
    assert!(matches!(
        extract_json_object("}"),
        Err(ParseError::NoJsonObject)
    ));
    assert!(matches!(
        extract_json_object("no braces"),
        Err(ParseError::NoJsonObject)
    ));
}
