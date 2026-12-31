// SPDX-License-Identifier: MIT

//! Incremental parser for renderer-neutral ACT cues in streamed text.
//!
//! Plain text is not accumulated. Only an open `<|...|>` marker is buffered,
//! and its size is bounded so malformed model output cannot grow turn state.

use anima_types::{CueKind, CANONICAL_EMOTION_KEYS};
use serde_json::Value;

/// Neutral actor used when a cue has no explicit `actor=` field.
const DEFAULT_ACTOR_ID: &str = "default";
/// Maximum buffered marker size. Oversized unterminated markers are dropped.
const MAX_PENDING_CUE_LEN: usize = 1024;

/// One renderer-neutral acting cue extracted from a streamed ACT marker.
#[derive(Debug, Clone, PartialEq)]
pub struct ActCue {
    /// Opaque actor routing key; it is not a renderer command or morph name.
    pub actor_id: String,
    /// Cue category, kept distinct so motion and VFX cannot become morphs.
    pub kind: CueKind,
    /// Bounded identifier-shaped cue tag.
    pub tag: String,
    /// Cue intensity clamped to the inclusive range 0–1.
    pub intensity: f32,
    /// Optional duration in milliseconds, capped at 60 seconds.
    pub duration_ms: Option<u64>,
}

/// Bounded incremental ACT/ACTOR parser for one assistant turn.
#[derive(Debug, Default)]
pub struct CueParser {
    pending: String,
    actor_id: Option<String>,
    quote: Option<char>,
    escaped: bool,
    last_pipe: bool,
    dropping: bool,
}

impl CueParser {
    /// Feed one text delta and return cues whose complete marker ended in it.
    ///
    /// Markers can span multiple calls, but a cue is not returned before its
    /// closing `|>` arrives. Passing `final_ = true` discards any incomplete
    /// marker and resets actor scope for the next turn.
    pub fn feed(&mut self, delta: &str, final_: bool) -> Vec<ActCue> {
        let mut cues = Vec::new();
        for ch in delta.chars() {
            if self.pending.is_empty() && !self.dropping {
                if ch == '<' {
                    self.pending.push(ch);
                }
                continue;
            }
            if self.pending == "<" && ch != '|' {
                self.pending.clear();
                if ch == '<' {
                    self.pending.push(ch);
                }
                continue;
            }
            let closed = self.quote.is_none() && (ch == '>' || (ch == '}' && self.last_pipe));
            if closed {
                if !self.dropping {
                    // The pipe in a literal `<|>` or `<|}` belongs to the
                    // opener, not a second, overlapping terminator.
                    let body = &self.pending[2..];
                    let marker = body.strip_suffix('|').unwrap_or(body);
                    if let Some(separator) =
                        marker.find(|c: char| c == ':' || c.is_ascii_whitespace())
                    {
                        let (name, body) = marker.split_at(separator);
                        let body = body[1..].trim();
                        if name.eq_ignore_ascii_case("ACTOR") && is_safe_tag(body) {
                            self.actor_id = Some(body.to_string());
                        } else if name.eq_ignore_ascii_case("ACT") {
                            cues.extend(parse_act_body_for_actor(
                                body,
                                self.actor_id.as_deref().unwrap_or(DEFAULT_ACTOR_ID),
                            ));
                        }
                    }
                }
                self.pending.clear();
                self.dropping = false;
                self.last_pipe = false;
                continue;
            }
            // Discard oversized bytes, not lexical state: an apparent closer
            // inside a quoted value must not expose nested markers as cues.
            if self.escaped {
                self.escaped = false;
            } else if let Some(quote) = self.quote {
                if ch == '\\' {
                    self.escaped = true;
                } else if ch == quote {
                    self.quote = None;
                }
            } else if ch == '"' || ch == '\'' {
                self.quote = Some(ch);
            }
            self.last_pipe = ch == '|';
            if !self.dropping {
                if self.pending.len() + ch.len_utf8() > MAX_PENDING_CUE_LEN {
                    self.pending.clear();
                    self.dropping = true;
                } else {
                    self.pending.push(ch);
                }
            }
        }
        if final_ {
            self.pending.clear();
            self.actor_id = None;
            self.quote = None;
            self.escaped = false;
            self.last_pipe = false;
            self.dropping = false;
        }
        cues
    }
}

/// Only grounded kind/tag fields are executable. JSON `call`, camera, outfit,
/// and other arbitrary keys never become tools or renderer commands.
fn parse_act_body_for_actor(body: &str, active_actor: &str) -> Vec<ActCue> {
    let json = serde_json::from_str::<Value>(body)
        .or_else(|_| serde_json::from_str::<Value>(&format!("{{{body}}}")));
    if let Ok(Value::Object(object)) = json {
        let actor = object
            .get("actor")
            .and_then(Value::as_str)
            .filter(|actor| is_safe_tag(actor))
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| active_actor.to_string());
        let duration_ms = json_duration(&object);
        let mut cues = Vec::new();
        for (key, kind) in [
            ("emotion", CueKind::Emotion),
            ("motion", CueKind::Motion),
            ("vfx", CueKind::Vfx),
            ("aura", CueKind::Vfx),
        ] {
            let Some(value) = object.get(key) else {
                continue;
            };
            let name = value.as_str().or_else(|| value.get("name")?.as_str());
            let Some(name) = name.filter(|name| is_safe_cue_tag(name, kind)) else {
                continue;
            };
            // Canonical emotions fold to their lowercase keys; custom JSON
            // motion/VFX asset names keep their authored case.
            let tag = match kind {
                CueKind::Emotion => name.to_ascii_lowercase(),
                _ => name.to_string(),
            };
            let intensity = value
                .get("intensity")
                .and_then(finite_json_number)
                // Flat `intensity` applies to every cue in the JSON body,
                // matching the legacy marker grammar.
                .or_else(|| object.get("intensity").and_then(finite_json_number))
                .unwrap_or(1.0)
                .clamp(0.0, 1.0) as f32;
            if cues
                .iter()
                .any(|cue: &ActCue| cue.kind == kind && cue.tag == tag)
            {
                continue;
            }
            cues.push(ActCue {
                actor_id: actor.clone(),
                kind,
                tag,
                intensity,
                duration_ms: value.as_object().and_then(json_duration).or(duration_ms),
            });
        }
        return cues;
    }
    // Malformed JSON is not short-form text: never fish executable fields out
    // of a broken object or an arbitrary nested `call` body.
    if body.trim_start().starts_with(['{', '[', '"']) {
        return Vec::new();
    }
    let mut kind_and_tag: Vec<(CueKind, String)> = Vec::new();
    let mut actor_id = active_actor.to_string();
    let mut intensity = 0.7_f32;
    let mut duration_ms = None;
    let mut explicit_ms = None;
    for (key, value) in short_act_fields(body) {
        match key.to_ascii_lowercase().as_str() {
            "emotion" | "motion" | "vfx" | "aura" => {
                let kind = match key.to_ascii_lowercase().as_str() {
                    "motion" => CueKind::Motion,
                    "vfx" | "aura" => CueKind::Vfx,
                    _ => CueKind::Emotion,
                };
                if let Some(tag) = normalize_cue_tag(value, kind) {
                    if !kind_and_tag.contains(&(kind, tag.clone())) {
                        kind_and_tag.push((kind, tag));
                    }
                }
            }
            "actor" if is_safe_tag(value) => actor_id = value.to_ascii_lowercase(),
            "intensity" => {
                if let Ok(parsed) = value.parse::<f32>() {
                    if parsed.is_finite() {
                        intensity = parsed.clamp(0.0, 1.0);
                    }
                }
            }
            "duration" => duration_ms = value.parse::<f64>().ok().and_then(seconds_to_ms),
            "duration_ms" => explicit_ms = value.parse::<u64>().ok().map(|ms| ms.min(60_000)),
            _ => {}
        }
    }
    kind_and_tag
        .into_iter()
        .map(|(kind, tag)| ActCue {
            actor_id: actor_id.clone(),
            kind,
            tag,
            intensity,
            duration_ms: explicit_ms.or(duration_ms),
        })
        .collect()
}

fn finite_json_number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|number| number.is_finite())
}

fn seconds_to_ms(seconds: f64) -> Option<u64> {
    (seconds.is_finite() && (0.0..=60.0).contains(&seconds))
        .then(|| (seconds * 1000.0).round() as u64)
}

fn json_duration(object: &serde_json::Map<String, Value>) -> Option<u64> {
    object
        .get("duration_ms")
        .and_then(finite_json_number)
        .filter(|ms| *ms >= 0.0)
        .map(|ms| ms.min(60_000.0).round() as u64)
        .or_else(|| {
            object
                .get("duration")
                .and_then(finite_json_number)
                .and_then(seconds_to_ms)
        })
}

/// Quoted/unquoted short attributes with `:` or `=`, comma or whitespace
/// separators. Borrow slices from the bounded body instead of copying values.
fn short_act_fields(mut body: &str) -> Vec<(&str, &str)> {
    let mut fields = Vec::new();
    while !body.is_empty() {
        body = body.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
        let key_end = body
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(body.len());
        let key = &body[..key_end];
        body = body[key_end..].trim_start();
        if key.is_empty() || !body.starts_with(['=', ':']) {
            break;
        }
        body = body[1..].trim_start();
        let (value, rest) = if body.starts_with(['"', '\'']) {
            let quote = body.as_bytes()[0] as char;
            let end = body[1..]
                .find(quote)
                .map(|end| end + 1)
                .unwrap_or(body.len());
            (&body[1..end], &body[(end + 1).min(body.len())..])
        } else {
            let end = body
                .find(|c: char| c == ',' || c.is_ascii_whitespace())
                .unwrap_or(body.len());
            (&body[..end], &body[end..])
        };
        fields.push((key, value.trim()));
        body = rest;
    }
    fields
}

const MAX_TAG_LEN: usize = 32;

fn is_safe_tag(value: &str) -> bool {
    // NOTICE: legacy ACT tag grammar requires a leading ASCII letter
    // (`[A-Za-z][A-Za-z0-9_-]*`), so numeric-only names like `emotion=7`
    // never become executable cues.
    let mut chars = value.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphabetic())
        && value.len() <= MAX_TAG_LEN
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn is_safe_cue_tag(value: &str, kind: CueKind) -> bool {
    if kind != CueKind::Motion {
        return is_safe_tag(value);
    }
    // Quoted motion labels may contain words separated by ASCII spaces.
    // Keep the entire label within the ACT limit, including the modifier.
    if value.len() > MAX_TAG_LEN {
        return false;
    }
    let name = match value.split_once('#') {
        None => value,
        Some((name, suffix)) if suffix.eq_ignore_ascii_case("loop") => name,
        Some(_) => return false,
    };
    name.split(' ').all(is_safe_tag)
}

fn normalize_cue_tag(value: &str, kind: CueKind) -> Option<String> {
    if !is_safe_cue_tag(value, kind) {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    if kind == CueKind::Emotion {
        if let Some(canonical) = CANONICAL_EMOTION_KEYS.iter().find(|key| **key == lower) {
            return Some((*canonical).to_string());
        }
    }
    Some(lower)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_act_body(body: &str) -> Vec<ActCue> {
        parse_act_body_for_actor(body, DEFAULT_ACTOR_ID)
    }

    #[test]
    fn act_body_clamps_intensity_and_bounds_durations() {
        let cues = parse_act_body("emotion=\"happy\",intensity=\"2.5\",duration=\"90\"");
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].intensity, 1.0);
        assert_eq!(cues[0].duration_ms, None, "duration over 60s is ignored");

        let cues = parse_act_body("motion=\"wave\",intensity=\"-1\",duration_ms=\"999999\"");
        assert_eq!(cues[0].intensity, 0.0);
        assert_eq!(
            cues[0].duration_ms,
            Some(60_000),
            "duration_ms capped at 60s"
        );

        let cues =
            parse_act_body("vfx=\"fire\",intensity=\"NaN\",duration=\"abc\",duration_ms=\"-5\"");
        assert_eq!(
            cues[0].intensity, 0.7,
            "non-finite intensity keeps the default"
        );
        assert_eq!(
            cues[0].duration_ms, None,
            "unparsable durations are ignored"
        );

        let cues = parse_act_body("emotion=\"calm\",duration=\"0\"");
        assert_eq!(cues[0].duration_ms, Some(0), "zero duration is in bounds");

        let cues =
            parse_act_body("emotion=\"happy\",motion=\"wave\",actor=\"Hero_1\",intensity=\"0.25\"");
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].kind, CueKind::Emotion);
        assert_eq!(cues[1].kind, CueKind::Motion);
        assert!(cues
            .iter()
            .all(|cue| cue.actor_id == "hero_1" && cue.intensity == 0.25));
    }

    #[test]
    fn act_body_rejects_unsafe_tags_and_keeps_default_actor() {
        assert!(parse_act_body("emotion=\"\"").is_empty());
        assert!(parse_act_body("emotion=\"bad tag\"").is_empty());
        assert!(parse_act_body("emotion=\"bad/tag\"").is_empty());
        let long = "a".repeat(33);
        assert!(parse_act_body(&format!("emotion=\"{long}\"")).is_empty());
        assert!(parse_act_body("emotion,happy,name=\"x\"").is_empty());
        let cues = parse_act_body("emotion=\"happy\",actor=\"bad/actor\"");
        assert_eq!(cues[0].actor_id, "default");
        let cues = parse_act_body(&format!("emotion=\"happy\",actor=\"{long}\""));
        assert_eq!(cues[0].actor_id, "default");
    }

    #[test]
    fn safe_tag_and_normalize_boundaries() {
        assert!(is_safe_tag(&"a".repeat(32)));
        assert!(!is_safe_tag(&"a".repeat(33)));
        assert!(!is_safe_tag(""));
        assert!(is_safe_tag("wave-2_X"));
        assert!(!is_safe_tag("wave.hand"));
        assert!(!is_safe_tag("wave\u{2603}"));
        assert!(!is_safe_tag("7"), "leading digits are not tags");
        assert!(!is_safe_tag("2fast"), "leading digits are not tags");
        assert_eq!(
            normalize_cue_tag("HAPPY", CueKind::Emotion).as_deref(),
            Some("happy")
        );
        assert_eq!(
            normalize_cue_tag("Ecstatic", CueKind::Emotion).as_deref(),
            Some("ecstatic")
        );
        assert_eq!(
            normalize_cue_tag("Wave-At", CueKind::Motion).as_deref(),
            Some("wave-at")
        );
        assert_eq!(normalize_cue_tag("bad tag", CueKind::Vfx), None);
    }

    #[test]
    fn split_motion_loop_preserves_json_case_and_short_form_actor_scope() {
        let mut parser = CueParser::default();
        assert!(parser
            .feed("<|ACTOR:hero|><|ACT:motion=Wave#lo", false)
            .is_empty());
        let short = parser.feed(r#"op|><|ACT:{"motion":{"name":"ArmUp#L"#, false);
        assert_eq!(short.len(), 1);
        assert_eq!(short[0].kind, CueKind::Motion);
        assert_eq!(short[0].tag, "wave#loop");
        assert_eq!(short[0].actor_id, "hero");
        let json = parser.feed(r#"OOP"}}|>"#, true);
        assert_eq!(json.len(), 1);
        assert_eq!(json[0].kind, CueKind::Motion);
        assert_eq!(json[0].tag, "ArmUp#LOOP");
        assert_eq!(json[0].actor_id, "hero");
    }

    #[test]
    fn only_motion_accepts_bounded_multiword_labels() {
        let mut parser = CueParser::default();
        assert!(parser.feed(r#"<|ACT:motion="Big "#, false).is_empty());
        let cues = parser.feed(r#"Wave#loop"|><|ACT:{"motion":"Big Wave"}|>"#, true);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].tag, "big wave#loop");
        assert_eq!(cues[1].tag, "Big Wave");
        for body in [
            r#"emotion="Big Wave" aura="Big Wave" vfx="Big Wave""#,
            r#"{"motion":"Big  Wave"}"#,
            r#"{"motion":"Big\tWave"}"#,
            r#"motion="Big /Wave""#,
            r#"motion="Big Wave #loop""#,
            r#"motion="Big Wave Beyond The Limit Of Thirty Two""#,
        ] {
            assert!(parse_act_body(body).is_empty(), "{body}");
        }
    }

    #[test]
    fn loop_suffix_is_terminal_bounded_and_motion_only() {
        for body in [
            "emotion=happy#loop vfx=glow#loop aura=fire#loop",
            r#"{"emotion":"happy#loop","vfx":{"name":"glow#loop"},"aura":"fire#loop"}"#,
            "motion=#loop motion=3#loop motion=bad/tag#loop motion=wave#loop#loop",
            r#"{"motion":"wave#looping"}"#,
            "motion=wave# motion=wave#lo motion=wave#loop-2",
        ] {
            let mut parser = CueParser::default();
            let (first, tail) = body.split_once('#').unwrap();
            assert!(parser.feed(&format!("<|ACT:{first}#"), false).is_empty());
            assert!(parser.feed(&format!("{tail}|>"), true).is_empty(), "{body}");
        }
        assert!(parse_act_body(&format!("motion={}#loop", "x".repeat(28))).is_empty());
        let valid = parse_act_body(&format!("actor=hero#loop motion={}#loop", "x".repeat(27)));
        assert_eq!(valid.len(), 1);
        assert_eq!(valid[0].actor_id, DEFAULT_ACTOR_ID);
    }

    #[test]
    fn oversized_quoted_markers_ignore_embedded_cues_until_unquoted_close() {
        let mut parser = CueParser::default();
        let prefix = r#"<|ACT:{"padding":""#;
        let padding = "x".repeat(MAX_PENDING_CUE_LEN - prefix.len());
        // The escape is the first discarded byte, and the escaped quote
        // arrives in the next delta. Neither embedded closer ends the marker.
        assert!(parser
            .feed(&format!("{prefix}{padding}\\"), false)
            .is_empty());
        assert!(parser
            .feed(r#"" > <|ACT:emotion=happy|> |} <|ACTOR:other|>"#, false)
            .is_empty());
        let cues = parser.feed(r#""}|><|ACT:motion=wave|>"#, true);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].tag, "wave");
        assert_eq!(cues[0].actor_id, DEFAULT_ACTOR_ID);
    }

    #[test]
    fn oversized_marker_closes_when_the_first_discarded_byte_starts_its_terminator() {
        let mut parser = CueParser::default();
        let prefix = "<|ACT:motion=";
        let padding = "x".repeat(MAX_PENDING_CUE_LEN - prefix.len());
        assert!(parser
            .feed(&format!("{prefix}{padding}|"), false)
            .is_empty());
        let cues = parser.feed("}<|ACT:emotion=calm|>", true);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].tag, "calm");
    }

    #[test]
    fn cue_parser_drops_oversized_and_final_unterminated_tails() {
        let mut parser = CueParser::default();
        let oversized = format!("<|ACT:emotion=\"{}\"", "a".repeat(MAX_PENDING_CUE_LEN + 1));
        assert!(parser.feed(&oversized, false).is_empty());
        assert!(parser.feed("|>", false).is_empty());
        assert_eq!(parser.feed("<|ACT:emotion=happy|>", false).len(), 1);

        assert!(parser.feed("<|ACT:emotion=\"calm\"", true).is_empty());
        // A discarded incomplete marker must not be resurrected by a later
        // terminator or contribute a stale cue to the next marker.
        assert!(parser.feed("|>", false).is_empty());
        let cues = parser.feed("<|ACT:emotion=happy|>", false);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].tag, "happy");
    }
}
