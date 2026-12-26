// SPDX-License-Identifier: MIT

//! Pure parsing/evaluation of LLM-generated dating-sim payloads, ported from
//! the deleted Vue reference
//! `packages/stage-ui/src/stores/dating-sim.ts:297-310,423-439,476-490`
//! (web-death C3, `f40c2d277`).
//!
//! Like [`crate::dating_sim`], this module owns no store, verb, wire type,
//! event, clock, inference call, or consumer. Every entry point takes raw text
//! plus current values and returns a value or an error.

use serde_json::Value;

/// Why a generated payload could not be interpreted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    /// The response had no `{ ... }` span (TS: `No JSON object found in response`).
    #[error("No JSON object found in response")]
    NoJsonObject,
    /// The extracted span was not valid JSON.
    #[error("Invalid JSON object: {0}")]
    InvalidJson(String),
    /// The object did not contain a `topics` array.
    #[error("Missing `topics` array in response")]
    MissingTopics,
}

/// Return the first `{` through the last `}` of `raw`, matching the TS regex
/// `/\{[\s\S]*\}/` (greedy, so nested objects stay whole). Preamble and
/// postamble outside that span are ignored.
pub fn extract_json_object(raw: &str) -> Result<&str, ParseError> {
    let first = raw.find('{').ok_or(ParseError::NoJsonObject)?;
    let last = raw.rfind('}').ok_or(ParseError::NoJsonObject)?;
    if last < first {
        return Err(ParseError::NoJsonObject);
    }
    Ok(&raw[first..=last])
}

/// One generated choice option (the TS `Choice` fields the LLM path fills).
#[derive(Debug, Clone, PartialEq)]
pub struct LiveChoice {
    /// Stable id derived from the option's index (`t0`..`t3`).
    pub id: String,
    /// Option text; empty when an object topic has no string `text`.
    pub text: String,
    /// `positiveScoreChange`; zero for a plain-string topic.
    pub positive_score_change: f64,
    /// `negativeScoreChange`; zero for a plain-string topic.
    pub negative_score_change: f64,
}

/// The parsed initial/live choice payload.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveChoiceSet {
    /// Scene subtitle; empty string when the response omits it.
    pub subtitle: String,
    /// At most four options, ids `t0`..`t3`.
    pub choices: Vec<LiveChoice>,
}

/// Parse an initial/live choice generation response.
///
/// Mirrors TS `topics.slice(0, 4).map(...)`: string topics carry zero weights,
/// object topics read `text`/`positive`/`negative` with zero defaults, and ids
/// are `t{index}`. Only pure text-to-value conversion happens here.
pub fn parse_choices(raw: &str) -> Result<LiveChoiceSet, ParseError> {
    let object: Value = serde_json::from_str(extract_json_object(raw)?)
        .map_err(|err| ParseError::InvalidJson(err.to_string()))?;
    let topics = object
        .get("topics")
        .and_then(Value::as_array)
        .ok_or(ParseError::MissingTopics)?;
    let subtitle = object
        .get("subtitle")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    let choices = topics
        .iter()
        .take(4)
        .enumerate()
        .map(|(index, topic)| {
            let (text, positive, negative) = match topic {
                Value::String(text) => (text.clone(), 0.0, 0.0),
                Value::Object(_) => (
                    topic
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    topic.get("positive").and_then(Value::as_f64).unwrap_or(0.0),
                    topic.get("negative").and_then(Value::as_f64).unwrap_or(0.0),
                ),
                _ => (String::new(), 0.0, 0.0),
            };
            LiveChoice {
                id: format!("t{index}"),
                text,
                positive_score_change: positive,
                negative_score_change: negative,
            }
        })
        .collect();

    Ok(LiveChoiceSet { subtitle, choices })
}

/// Result of applying an `evaluateParameters` payload to current metrics.
#[derive(Debug, Clone, PartialEq)]
pub struct ParameterOutcome {
    /// New `Intimacy` value.
    pub intimacy: f64,
    /// New `Tension` value.
    pub tension: f64,
    /// Broadcast mood, when the response supplied a non-empty string.
    pub mood: Option<String>,
    /// A numeric intimacy delta was supplied, even if zero, clamped or gated.
    pub has_intimacy_change: bool,
    /// A numeric tension delta was supplied, even if zero or clamped.
    pub has_tension_change: bool,
}

/// Parse an `evaluateParameters` response and compute the new metric values.
///
/// TS clamps with `Math.max(0, Math.min(100, current + change))`. The prompt's
/// suggested `-20..20` window is advisory only: any magnitude is accepted and
/// only the resulting value is clamped. Missing/non-numeric changes leave the
/// corresponding current value untouched.
pub fn evaluate_parameters(
    raw: &str,
    intimacy: f64,
    tension: f64,
) -> Result<ParameterOutcome, ParseError> {
    let object: Value = serde_json::from_str(extract_json_object(raw)?)
        .map_err(|err| ParseError::InvalidJson(err.to_string()))?;
    let intimacy_change = object.get("intimacyChange").and_then(Value::as_f64);
    let tension_change = object.get("tensionChange").and_then(Value::as_f64);
    let changed = |current: f64, change: Option<f64>| {
        change.map_or(current, |delta| (current + delta).clamp(0.0, 100.0))
    };
    Ok(ParameterOutcome {
        intimacy: changed(intimacy, intimacy_change),
        tension: changed(tension, tension_change),
        has_intimacy_change: intimacy_change.is_some(),
        has_tension_change: tension_change.is_some(),
        mood: object
            .get("mood")
            .and_then(Value::as_str)
            .filter(|mood| !mood.is_empty())
            .map(str::to_owned),
    })
}

/// Max subtitle bytes in a `dating_sim.generate_narrative` reply (wire contract).
pub const NARRATIVE_MAX_SUBTITLE_BYTES: usize = 4 * 1024;
/// Max per-choice bytes in a `dating_sim.generate_narrative` reply.
pub const NARRATIVE_MAX_CHOICE_BYTES: usize = 512;
/// Max choice count in a `dating_sim.generate_narrative` reply.
pub const NARRATIVE_MAX_CHOICES: usize = 4;

fn cap_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn fmt_metric(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value:.1}")
    }
}

/// Daemon-owned narrative prompt (ported from TS `dating-sim.ts` ~374-413).
/// `context` is the caller conversation text; mood/intimacy are interpolated
/// only when finite.
pub fn narrative_prompt(
    context: &str,
    mood: Option<f64>,
    intimacy: Option<f64>,
) -> (String, String) {
    let mut system = String::from(
        "You are a dialogue writing assistant for a Dating Sim.\n\
Your job is to suggest exactly 4 things the USER could say next, written in the user's natural, personal voice, please ensure you follow their style of capitalization and punctuation and the way they say things including action brackets and asterisks to imitate the user as closely as possible.\n\
You also MUST generate the subtitle for the scene (the character's dialogue spoken in this turn, or a narrative subtitle if they didn't speak).\n\n\
Rules:\n\
- Each suggestion must sound like something the user would naturally say, not a formal prompt\n\
- Keep each message under 2 sentences\n\
- No meta-commentary, no \"(OOC)\" notes, no quotation marks around the message text\n\
- Output exactly 4 options matching the requested voice style.\n",
    );
    if let Some(mood) = mood.filter(|v| v.is_finite()) {
        system.push_str(&format!("- Current mood: {}\n", fmt_metric(mood)));
    }
    if let Some(intimacy) = intimacy.filter(|v| v.is_finite()) {
        system.push_str(&format!("- Current intimacy: {}\n", fmt_metric(intimacy)));
    }
    system.push_str(
        "\nYour output MUST be EXACTLY in this JSON format:\n{\n  \"subtitle\": \"Character's subtitle/dialogue text for this turn\",\n  \"topics\": [\n    \"First choice option in user's style\", \"Second choice option in user's style\", \"Third choice option in user's style\", \"Fourth choice option in user's style\"\n  ]\n}",
    );
    let user = format!(
        "Here is the conversation history so far:\n{context}\n\nGenerate 4 options for what the User could say next and the subtitle."
    );
    (system, user)
}

/// A validated narrative payload: subtitle plus 1..=4 choice texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeOutcome {
    /// Scene subtitle / dialogue text, capped at 4 KiB.
    pub subtitle: String,
    /// Player choice texts, 1..=4 entries, each capped at 512 B.
    pub choices: Vec<String>,
}

/// Parse + validate a narrative completion. Choices beyond 4 are trimmed
/// (mirrors TS `topics.slice(0, 4)`). Empty choices and an empty subtitle
/// are validation failures. Neither error echoes raw model text.
pub fn parse_narrative(raw: &str) -> Result<NarrativeOutcome, ParseError> {
    let set = parse_choices(raw)?;
    let subtitle = cap_bytes(set.subtitle.trim(), NARRATIVE_MAX_SUBTITLE_BYTES);
    if subtitle.trim().is_empty() {
        return Err(ParseError::InvalidJson(
            "narrative subtitle missing or empty".to_string(),
        ));
    }
    let choices: Vec<String> = set
        .choices
        .into_iter()
        .map(|c| c.text)
        .take(NARRATIVE_MAX_CHOICES)
        .map(|t| cap_bytes(t.trim(), NARRATIVE_MAX_CHOICE_BYTES))
        .filter(|t| !t.trim().is_empty())
        .collect();
    if choices.is_empty() {
        return Err(ParseError::InvalidJson(
            "narrative choices missing or empty".to_string(),
        ));
    }
    Ok(NarrativeOutcome { subtitle, choices })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_json_object_ignores_preamble_and_postamble() {
        let raw = r#"Let me think...
{"subtitle":"Hi","topics":[{"text":"a","positive":1,"negative":0}]}
That's my answer."#;
        let extracted = extract_json_object(raw).unwrap();
        assert_eq!(
            extracted,
            r#"{"subtitle":"Hi","topics":[{"text":"a","positive":1,"negative":0}]}"#
        );
        // Nested braces: greedy first-{ to last-} keeps the whole object.
        assert_eq!(parse_choices(raw).unwrap().choices.len(), 1);
    }

    #[test]
    fn extract_json_object_handles_quoted_braces_inside_narrative_strings() {
        let raw = r#"pre {"subtitle":"Use {curly} braces } here","topics":["{go}"]} post"#;
        let extracted = extract_json_object(raw).unwrap();
        assert_eq!(
            extracted,
            r#"{"subtitle":"Use {curly} braces } here","topics":["{go}"]}"#
        );
        let out = parse_narrative(raw).unwrap();
        assert_eq!(out.subtitle, "Use {curly} braces } here");
        assert_eq!(out.choices, ["{go}"]);
    }

    #[test]
    fn parse_choices_keeps_only_first_four_with_t_ids() {
        let raw = r#"{"subtitle":"Hello","topics":["one","two","three","four","five","six"]}"#;
        let parsed = parse_choices(raw).unwrap();
        assert_eq!(parsed.subtitle, "Hello");
        let ids: Vec<_> = parsed.choices.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["t0", "t1", "t2", "t3"]);
        let texts: Vec<_> = parsed.choices.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["one", "two", "three", "four"]);
    }

    #[test]
    fn parse_choices_distinguishes_plain_strings_from_weighted_objects() {
        let raw =
            r#"{"subtitle":"Hi","topics":["plain",{"text":"weighted","positive":2,"negative":0}]}"#;
        let parsed = parse_choices(raw).unwrap();
        assert_eq!(parsed.choices[0].text, "plain");
        assert_eq!(
            (
                parsed.choices[0].positive_score_change,
                parsed.choices[0].negative_score_change,
            ),
            (0.0, 0.0)
        );
        assert_eq!(parsed.choices[1].text, "weighted");
        assert_eq!(
            (
                parsed.choices[1].positive_score_change,
                parsed.choices[1].negative_score_change,
            ),
            (2.0, 0.0)
        );
    }

    #[test]
    fn malformed_middle_choice_preserves_valid_order() {
        let raw = r#"{"subtitle":"Hi","topics":["Stay",42,"Go"]}"#;
        let out = parse_narrative(raw).unwrap();
        assert_eq!(out.choices, ["Stay", "Go"]);
    }

    #[test]
    fn parse_choices_without_braces_returns_explicit_error() {
        let err = parse_choices("Here are four great options, no JSON at all.").unwrap_err();
        assert_eq!(err.to_string(), "No JSON object found in response");
    }

    #[test]
    fn evaluate_parameters_clamps_only_to_zero_and_one_hundred() {
        // The prompt advertises -20..20, but -999 must reach 0, not -20.
        let low = evaluate_parameters(
            r#"{"intimacyChange":-999,"tensionChange":-999,"mood":"sad"}"#,
            30.0,
            40.0,
        )
        .unwrap();
        assert_eq!(low.intimacy, 0.0);
        assert_eq!(low.tension, 0.0);
        assert_eq!(low.mood.as_deref(), Some("sad"));

        let high = evaluate_parameters(r#"{"intimacyChange":999,"tensionChange":999}"#, 30.0, 40.0)
            .unwrap();
        assert_eq!(high.intimacy, 100.0);
        assert_eq!(high.tension, 100.0);
        assert_eq!(high.mood, None);

        // Absent/non-numeric changes leave the current values untouched.
        let none = evaluate_parameters(r#"{"mood":"happy"}"#, 30.0, 40.0).unwrap();
        assert_eq!((none.intimacy, none.tension), (30.0, 40.0));
        assert_eq!(none.mood.as_deref(), Some("happy"));
    }
    #[test]
    fn narrative_prompt_interpolates_context_and_metrics() {
        let (system, user) = narrative_prompt("User: hi", Some(42.0), Some(10.5));
        assert!(system.contains("Current mood: 42"), "{system}");
        assert!(system.contains("Current intimacy: 10.5"), "{system}");
        assert!(system.contains("\"topics\""), "{system}");
        assert!(user.contains("User: hi"), "{user}");
        let (system, _) = narrative_prompt("ctx", None, Some(f64::NAN));
        assert!(!system.contains("Current mood"), "{system}");
        assert!(!system.contains("Current intimacy"), "{system}");
    }

    #[test]
    fn parse_narrative_validates_trims_and_caps() {
        let raw = r#"{"subtitle":"Hello","topics":["one","two","three","four","five"]}"#;
        let out = parse_narrative(raw).unwrap();
        assert_eq!(out.subtitle, "Hello");
        assert_eq!(out.choices, ["one", "two", "three", "four"]);

        let no_sub = parse_narrative(r#"{"topics":["one"]}"#).unwrap_err();
        assert!(no_sub.to_string().contains("subtitle"), "{no_sub}");

        let no_choices = parse_narrative(r#"{"subtitle":"Hi","topics":[]}"#).unwrap_err();
        assert!(no_choices.to_string().contains("choices"), "{no_choices}");

        let blank = parse_narrative(r#"{"subtitle":"Hi","topics":["  ",""]}"#).unwrap_err();
        assert!(blank.to_string().contains("choices"), "{blank}");

        let long_choice = format!(
            "{{\"subtitle\":\"Hi\",\"topics\":[\"{}\"]}}",
            "x".repeat(600)
        );
        let capped = parse_narrative(&long_choice).unwrap();
        assert_eq!(capped.choices[0].len(), NARRATIVE_MAX_CHOICE_BYTES);

        let long_sub = format!(
            "{{\"subtitle\":\"{}\",\"topics\":[\"ok\"]}}",
            "y".repeat(5000)
        );
        let capped = parse_narrative(&long_sub).unwrap();
        assert_eq!(capped.subtitle.len(), NARRATIVE_MAX_SUBTITLE_BYTES);
    }

    #[test]
    fn parse_narrative_failure_never_echoes_raw_text() {
        let err = parse_narrative("SECRET-RAW-TEXT not json").unwrap_err();
        assert!(!err.to_string().contains("SECRET-RAW-TEXT"), "{err}");
        let err = parse_narrative(r#"{"subtitle":"Hi","topics":["ok"],"extra":"SECRET-RAW-TEXT"}"#)
            .unwrap();
        assert_eq!(err.choices, ["ok"]);
    }
}

#[cfg(test)]
mod tdd_w082_tests {
    use super::*;

    #[test]
    fn extract_rejects_missing_and_reversed_brace_spans() {
        for raw in ["", "no braces here", "{", "}", "} {"] {
            assert!(
                matches!(extract_json_object(raw), Err(ParseError::NoJsonObject)),
                "raw={raw:?}"
            );
        }
        assert_eq!(extract_json_object("a{}b").unwrap(), "{}");
        assert_eq!(extract_json_object("{}").unwrap(), "{}");
    }

    #[test]
    fn parse_choices_reports_missing_topics_and_invalid_json() {
        assert!(matches!(
            parse_choices("{}"),
            Err(ParseError::MissingTopics)
        ));
        assert!(matches!(
            parse_choices(r#"{"topics":"not-an-array"}"#),
            Err(ParseError::MissingTopics)
        ));
        assert!(matches!(
            parse_choices(r#"{"topics":42}"#),
            Err(ParseError::MissingTopics)
        ));
        match parse_choices(r#"{"topics":}"#) {
            Err(ParseError::InvalidJson(msg)) => assert!(!msg.is_empty()),
            other => panic!("expected InvalidJson, got {other:?}"),
        }
        // Non-string subtitle falls back to empty; empty topics is valid here.
        let parsed = parse_choices(r#"{"subtitle":123,"topics":[]}"#).unwrap();
        assert_eq!(parsed.subtitle, "");
        assert!(parsed.choices.is_empty());
    }

    #[test]
    fn parse_choices_applies_zero_defaults_to_odd_topic_shapes() {
        let raw = r#"{"subtitle":"S","topics":[{"positive":"x","negative":null},null,true,{"text":123,"positive":1.5,"negative":-2.5}]}"#;
        let parsed = parse_choices(raw).unwrap();
        assert_eq!(parsed.choices.len(), 4);
        for (index, choice) in parsed.choices.iter().take(3).enumerate() {
            assert_eq!(choice.id, format!("t{index}"));
            assert_eq!(choice.text, "");
            assert_eq!(
                (choice.positive_score_change, choice.negative_score_change),
                (0.0, 0.0)
            );
        }
        assert_eq!(parsed.choices[3].id, "t3");
        assert_eq!(parsed.choices[3].text, "");
        assert_eq!(
            (
                parsed.choices[3].positive_score_change,
                parsed.choices[3].negative_score_change
            ),
            (1.5, -2.5)
        );
        // Array topic also yields an empty, zero-weighted placeholder.
        let parsed = parse_choices(r#"{"topics":[[1,2]]}"#).unwrap();
        assert_eq!(parsed.choices[0].text, "");
        assert_eq!(parsed.choices[0].id, "t0");
    }

    #[test]
    fn evaluate_parameters_ignores_non_numeric_and_empty_mood() {
        let out = evaluate_parameters(
            r#"{"intimacyChange":"10","tensionChange":true,"mood":""}"#,
            10.25,
            50.0,
        )
        .unwrap();
        assert_eq!((out.intimacy, out.tension, out.mood), (10.25, 50.0, None));

        let out = evaluate_parameters(
            r#"{"intimacyChange":2.5,"tensionChange":-0.5,"mood":42}"#,
            10.25,
            50.0,
        )
        .unwrap();
        assert_eq!(out.intimacy, 12.75);
        assert_eq!(out.tension, 49.5);
        assert_eq!(out.mood, None);

        // Whitespace-only mood is non-empty as a string and is preserved verbatim.
        let out = evaluate_parameters(r#"{"mood":" calm "}"#, 1.0, 2.0).unwrap();
        assert_eq!(out.mood.as_deref(), Some(" calm "));

        assert!(matches!(
            evaluate_parameters("no json", 1.0, 1.0),
            Err(ParseError::NoJsonObject)
        ));
        assert!(matches!(
            evaluate_parameters(r#"{"intimacyChange":}"#, 1.0, 1.0),
            Err(ParseError::InvalidJson(_))
        ));
    }

    #[test]
    fn narrative_prompt_filters_non_finite_metrics() {
        for (mood, intimacy) in [
            (Some(f64::INFINITY), Some(f64::NEG_INFINITY)),
            (Some(f64::NAN), None),
            (None, Some(f64::INFINITY)),
        ] {
            let (system, _) = narrative_prompt("ctx", mood, intimacy);
            assert!(!system.contains("Current mood"), "{mood:?} {system}");
            assert!(!system.contains("Current intimacy"), "{system}");
        }
        let (system, user) = narrative_prompt("line1\nline2", Some(-3.0), Some(0.0));
        assert!(system.contains("- Current mood: -3\n"), "{system}");
        assert!(system.contains("- Current intimacy: 0\n"), "{system}");
        assert!(user.contains("line1\nline2"), "{user}");
        assert!(
            user.ends_with("Generate 4 options for what the User could say next and the subtitle.")
        );

        let (system, _) = narrative_prompt("ctx", Some(10.26), Some(7.24));
        assert!(system.contains("Current mood: 10.3"), "{system}");
        assert!(system.contains("Current intimacy: 7.2"), "{system}");
    }

    #[test]
    fn parse_narrative_trims_and_rejects_whitespace_subtitle() {
        let out =
            parse_narrative(r#"{"subtitle":"  hi  ","topics":["  go  ",{"text":"  stay  "}]}"#)
                .unwrap();
        assert_eq!(out.subtitle, "hi");
        assert_eq!(out.choices, ["go", "stay"]);

        let err = parse_narrative(r#"{"subtitle":"   ","topics":["go"]}"#).unwrap_err();
        assert!(matches!(&err, ParseError::InvalidJson(_)));
        assert!(err.to_string().contains("subtitle"), "{err}");
    }

    #[test]
    fn parse_narrative_caps_choice_on_char_boundary() {
        // 'a' (1 byte) + 300 x 'é' (2 bytes each): byte 512 falls inside a
        // 2-byte char, so capping must back off to 511 bytes, not panic/split.
        let choice = format!("a{}", "é".repeat(300));
        let raw = format!(r#"{{"subtitle":"Hi","topics":["{choice}"]}}"#);
        let out = parse_narrative(&raw).unwrap();
        assert_eq!(out.choices[0].len(), 511);
        assert!(out.choices[0].starts_with('a'));
        assert!(out.choices[0].ends_with('é'));
        assert_eq!(out.choices[0].chars().count(), 256);

        // Exactly at the cap is left untouched.
        let exact = "x".repeat(NARRATIVE_MAX_CHOICE_BYTES);
        let raw = format!(r#"{{"subtitle":"Hi","topics":["{exact}"]}}"#);
        let out = parse_narrative(&raw).unwrap();
        assert_eq!(out.choices[0], exact);
    }

    #[test]
    fn parse_narrative_blank_and_placeholder_slots_consume_first_four() {
        // parse_choices takes the first 4 before blank filtering, so the
        // 5th entry never gets promoted into a vacated slot.
        let out = parse_narrative(r#"{"subtitle":"Hi","topics":["  ","A","B","C","D"]}"#).unwrap();
        assert_eq!(out.choices, ["A", "B", "C"]);

        let out = parse_narrative(r#"{"subtitle":"Hi","topics":["Stay",42,"Go","Stop","Extra"]}"#)
            .unwrap();
        assert_eq!(out.choices, ["Stay", "Go", "Stop"]);
    }
}
