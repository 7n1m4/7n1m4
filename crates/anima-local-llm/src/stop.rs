// SPDX-License-Identifier: MIT

//! Streaming stop-pattern matcher.
//!
//! llama.cpp marks most end-of-turn tokens (`<|eot_id|>`, `<|im_end|>`, ...)
//! as EOG, which the generation loop catches via `vocab.is_eog`. This
//! matcher is the rudimentary backstop: a plain-text pattern list applied to
//! the decoded text stream, for models whose turn terminators are not
//! (reliably) marked EOG, and for the generic fallback chat template's
//! `### User` turn marker.
//!
//! A stop pattern may straddle a token boundary, so matching works on a
//! bounded holdback string rather than per-token scans. The holdback never
//! exceeds the longest pattern length plus the largest piece.

/// Stop patterns recognized by the rudimentary backstop matcher.
///
/// - `<|eot_id|>`, `<|eom_id|>`: Llama-3 style turn end.
/// - `<|end|>`: Granite/others.
/// - `<|im_end|>`: ChatML turn end.
/// - `<|endoftext|>`: GPT-2 style document end.
/// - `<|endofturn|>`: Gemma turn end.
/// - `<|end_of_turn|>`: Gemma-3 spelling.
/// - `### User`: next-turn marker emitted by the fallback chat template.
pub const DEFAULT_STOP_PATTERNS: &[&str] = &[
    "<|eot_id|>",
    "<|eom_id|>",
    "<|end|>",
    "<|im_end|>",
    "<|endoftext|>",
    "<|endofturn|>",
    "<|end_of_turn|>",
    "### User",
];

/// Longest prefix of any pattern that `text` ends with (byte length).
fn longest_trailing_prefix(text: &str, patterns: &[String]) -> usize {
    let mut keep = 0;
    for pattern in patterns {
        // Only ASCII patterns are used; iterating char boundaries keeps the
        // cut point valid even for non-ASCII pattern content.
        for (idx, _) in pattern.char_indices() {
            if idx <= keep {
                continue;
            }
            if text.ends_with(&pattern[..idx]) {
                keep = idx;
            }
        }
        // Full pattern? (Shouldn't reach here — a full match is caught by
        // `feed` first — but treat it as keepable too.)
        if text.ends_with(pattern.as_str()) {
            keep = keep.max(pattern.len());
        }
    }
    keep
}

/// Streaming stop matcher over decoded text pieces.
pub(crate) struct StopMatcher {
    patterns: Vec<String>,
    holdback: String,
}

impl StopMatcher {
    /// Create a matcher for the given patterns.
    pub(crate) fn new(patterns: &[&str]) -> Self {
        Self {
            patterns: patterns.iter().map(|p| (*p).to_string()).collect(),
            holdback: String::new(),
        }
    }

    /// Match against [`DEFAULT_STOP_PATTERNS`].
    pub(crate) fn with_defaults() -> Self {
        Self::new(DEFAULT_STOP_PATTERNS)
    }

    /// Feed one decoded text piece. Returns the text that is safe to emit
    /// now, and whether a stop pattern was hit (the stream should end and
    /// the returned text excludes the pattern).
    pub(crate) fn feed(&mut self, piece: &str) -> (String, bool) {
        self.holdback.push_str(piece);

        // Full match anywhere in the holdback: emit up to the first one.
        let mut earliest: Option<usize> = None;
        for pattern in &self.patterns {
            if let Some(idx) = self.holdback.find(pattern.as_str()) {
                earliest = Some(earliest.map_or(idx, |e: usize| e.min(idx)));
            }
        }
        if let Some(idx) = earliest {
            let emit = self.holdback[..idx].to_string();
            self.holdback.clear();
            return (emit, true);
        }

        // No full match: emit everything except the longest suffix that
        // could still grow into a pattern.
        let keep = longest_trailing_prefix(&self.holdback, &self.patterns);
        let emit_len = self.holdback.len() - keep;
        let emit = self.holdback[..emit_len].to_string();
        self.holdback.drain(..emit_len);
        (emit, false)
    }

    /// Flush any remaining holdback at natural end-of-stream (no match hit).
    pub(crate) fn flush(&mut self) -> String {
        std::mem::take(&mut self.holdback)
    }
}

#[cfg(test)]
mod tests {
    use super::{StopMatcher, DEFAULT_STOP_PATTERNS};

    fn collect(matcher: &mut StopMatcher, pieces: &[&str]) -> (String, bool) {
        let mut out = String::new();
        for piece in pieces {
            let (emit, hit) = matcher.feed(piece);
            out.push_str(&emit);
            if hit {
                return (out, true);
            }
        }
        out.push_str(&matcher.flush());
        (out, false)
    }

    #[test]
    fn passthrough_without_match() {
        let mut m = StopMatcher::new(&["<|eot_id|>"]);
        let (text, hit) = collect(&mut m, &["hello, ", "world"]);
        assert_eq!(text, "hello, world");
        assert!(!hit);
    }

    #[test]
    fn match_within_single_piece() {
        let mut m = StopMatcher::new(&["<|eot_id|>"]);
        let (text, hit) = collect(&mut m, &["answer<|eot_id|>trailing"]);
        assert_eq!(text, "answer");
        assert!(hit);
    }

    #[test]
    fn match_split_across_pieces() {
        let mut m = StopMatcher::new(&["<|eot_id|>"]);
        let (text, hit) = collect(&mut m, &["answer<|eot", "_id|>more"]);
        assert_eq!(text, "answer");
        assert!(hit);
    }

    #[test]
    fn match_split_after_first_byte() {
        let mut m = StopMatcher::new(&["<|eot_id|>"]);
        let (text, hit) = collect(&mut m, &["ok<", "|e", "ot_i", "d|>"]);
        assert_eq!(text, "ok");
        assert!(hit);
    }

    #[test]
    fn partial_prefix_is_held_back_until_resolved() {
        let mut m = StopMatcher::new(&["### User"]);
        let (emit1, hit1) = m.feed("hello ###");
        assert!(!hit1);
        assert_eq!(emit1, "hello ");
        // The `###` prefix is held back; next piece disambiguates.
        let (emit2, hit2) = m.feed(" User");
        assert!(hit2);
        assert_eq!(emit2, "");
    }

    #[test]
    fn held_back_prefix_released_when_not_a_match() {
        let mut m = StopMatcher::new(&["### User"]);
        let (_, hit) = m.feed("###");
        assert!(!hit);
        let (emit, hit) = m.feed(" Bot");
        assert!(!hit);
        assert_eq!(emit, "### Bot");
    }

    #[test]
    fn earliest_of_multiple_patterns_wins() {
        let mut m = StopMatcher::new(&["### User", "<|eot_id|>"]);
        let (text, hit) = collect(&mut m, &["x<|eot_id|> then ### User"]);
        assert_eq!(text, "x");
        assert!(hit);
    }

    #[test]
    fn default_patterns_cover_documented_markers() {
        for expected in ["<|eot_id|>", "<|end|>", "<|im_end|>", "<|endoftext|>"] {
            assert!(
                DEFAULT_STOP_PATTERNS.contains(&expected),
                "missing {expected}"
            );
        }
    }

    #[test]
    fn non_ascii_piece_before_pattern_split() {
        let mut m = StopMatcher::new(&["<|eot_id|>"]);
        let (text, hit) = collect(&mut m, &["中<|eot", "_id|>"]);
        assert_eq!(text, "中");
        assert!(hit);
    }

    #[test]
    fn shared_stop_prefix_flushes_suffix() {
        let mut m = StopMatcher::new(&["END", "ENO"]);
        let (emit1, hit1) = m.feed("abcE");
        assert!(!hit1);
        assert_eq!(emit1, "abc");
        let (emit2, hit2) = m.feed("N");
        assert!(!hit2);
        assert_eq!(emit2, "");
        assert_eq!(m.flush(), "EN");
        assert_eq!(m.flush(), "");
    }

    #[test]
    fn stop_still_hits_after_false_partial_prefix_released() {
        let mut m = StopMatcher::new(&["<|eot_id|>"]);
        let (emit1, hit1) = m.feed("answer<|eo");
        assert!(!hit1);
        assert_eq!(emit1, "answer");
        let (emit2, hit2) = m.feed("x");
        assert!(!hit2);
        assert_eq!(emit2, "<|eox");
        let (emit3, hit3) = m.feed(" more<|eot_id|>trailing");
        assert!(hit3);
        assert_eq!(emit3, " more");
    }
}

#[cfg(test)]
mod tdd_w033_tests {
    use super::{longest_trailing_prefix, StopMatcher, DEFAULT_STOP_PATTERNS};

    fn owned(patterns: &[&str]) -> Vec<String> {
        patterns.iter().map(|p| (*p).to_string()).collect()
    }

    #[test]
    fn defaults_exact_list_in_order() {
        assert_eq!(
            DEFAULT_STOP_PATTERNS.to_vec(),
            vec![
                "<|eot_id|>",
                "<|eom_id|>",
                "<|end|>",
                "<|im_end|>",
                "<|endoftext|>",
                "<|endofturn|>",
                "<|end_of_turn|>",
                "### User",
            ]
        );
    }

    #[test]
    fn with_defaults_hits_every_documented_marker() {
        for pattern in DEFAULT_STOP_PATTERNS {
            let mut m = StopMatcher::with_defaults();
            let (emit, hit) = m.feed(&format!("answer{pattern}tail"));
            assert!(hit, "pattern {pattern} should hit");
            assert_eq!(emit, "answer", "pattern {pattern}");
            assert_eq!(m.flush(), "", "pattern {pattern}");
        }
    }

    #[test]
    fn with_defaults_split_end_of_turn_marker() {
        let mut m = StopMatcher::with_defaults();
        let (emit1, hit1) = m.feed("hi<|end_of_tu");
        assert!(!hit1);
        assert_eq!(emit1, "hi");
        let (emit2, hit2) = m.feed("rn|>tail");
        assert!(hit2);
        assert_eq!(emit2, "");
    }

    #[test]
    fn with_defaults_false_partial_then_real_im_end() {
        let mut m = StopMatcher::with_defaults();
        let (emit1, hit1) = m.feed("hi<|eo");
        assert!(!hit1);
        assert_eq!(emit1, "hi");
        let (emit2, hit2) = m.feed("x<|im_end|>tail");
        assert!(hit2);
        assert_eq!(emit2, "<|eox");
        assert_eq!(m.flush(), "");
    }

    #[test]
    fn longest_trailing_prefix_empty_pattern_list() {
        assert_eq!(longest_trailing_prefix("abcEND", &[]), 0);
        assert_eq!(longest_trailing_prefix("", &[]), 0);
    }

    #[test]
    fn longest_trailing_prefix_empty_text_and_empty_pattern() {
        let pats = owned(&["END"]);
        assert_eq!(longest_trailing_prefix("", &pats), 0);
        let with_empty = owned(&["", "END"]);
        // An empty pattern contributes no holdback (its length is 0), and
        // must not mask a real prefix from a later pattern.
        assert_eq!(longest_trailing_prefix("abc", &with_empty), 0);
        assert_eq!(longest_trailing_prefix("xEN", &with_empty), 2);
        assert_eq!(longest_trailing_prefix("", &with_empty), 0);
    }

    #[test]
    fn longest_trailing_prefix_no_match_and_overshoot() {
        let pats = owned(&["END", "<|eot_id|>"]);
        assert_eq!(longest_trailing_prefix("hello", &pats), 0);
        // Trailing char breaks the would-be prefix: nothing is a suffix.
        assert_eq!(longest_trailing_prefix("xENDX", &pats), 0);
        assert_eq!(longest_trailing_prefix("xENX", &pats), 0);
        // Text shorter than every pattern, but itself a pattern prefix.
        assert_eq!(longest_trailing_prefix("<|e", &pats), 3);
        assert_eq!(longest_trailing_prefix("E", &pats), 1);
    }

    #[test]
    fn longest_trailing_prefix_full_match_returns_full_length() {
        let pats = owned(&["END"]);
        assert_eq!(longest_trailing_prefix("xEND", &pats), 3);
        assert_eq!(longest_trailing_prefix("END", &pats), 3);
    }

    #[test]
    fn longest_trailing_prefix_multibyte_pattern_byte_lengths() {
        // é = 2 bytes, → = 3 bytes, 🦀 = 4 bytes, '!' = 1 byte.
        let pats = owned(&["é→🦀!"]);
        assert_eq!(longest_trailing_prefix("xé", &pats), 2);
        assert_eq!(longest_trailing_prefix("xé→", &pats), 5);
        assert_eq!(longest_trailing_prefix("xé→🦀", &pats), 9);
        assert_eq!(longest_trailing_prefix("é→🦀!", &pats), 10);
        // First char alone is not a prefix of the pattern.
        assert_eq!(longest_trailing_prefix("x→", &pats), 0);
    }

    #[test]
    fn longest_trailing_prefix_multibyte_text_ascii_pattern() {
        let pats = owned(&["<|eot_id|>"]);
        // 中 = 3 bytes, but the held prefix is the ASCII suffix only.
        assert_eq!(longest_trailing_prefix("中<|eo", &pats), 4);
        assert_eq!(longest_trailing_prefix("中🦀<|eot_id|", &pats), 9);
        assert_eq!(longest_trailing_prefix("中🦀x", &pats), 0);
    }

    #[test]
    fn longest_trailing_prefix_overlapping_patterns_longest_wins() {
        // Later pattern supplies the longer prefix (3 > 2 from "BC").
        let pats = owned(&["BC", "ABCD"]);
        assert_eq!(longest_trailing_prefix("xABC", &pats), 3);
        // Earlier pattern supplies the longer prefix.
        let pats = owned(&["ABCD", "BC"]);
        assert_eq!(longest_trailing_prefix("xABC", &pats), 3);
        // Duplicate patterns do not change the result.
        let pats = owned(&["ABC", "ABC"]);
        assert_eq!(longest_trailing_prefix("xAB", &pats), 2);
    }

    #[test]
    fn longest_trailing_prefix_self_overlapping_pattern() {
        let pats = owned(&["ABAB"]);
        assert_eq!(longest_trailing_prefix("xABA", &pats), 3);
        assert_eq!(longest_trailing_prefix("xA", &pats), 1);
        assert_eq!(longest_trailing_prefix("xABAB", &pats), 4);
        assert_eq!(longest_trailing_prefix("xABAC", &pats), 0);
    }

    #[test]
    fn longest_trailing_prefix_shared_default_prefixes() {
        let pats = owned(DEFAULT_STOP_PATTERNS);
        // Shared by <|endoftext|> and <|endofturn|>.
        assert_eq!(longest_trailing_prefix("msg<|endo", &pats), 6);
        // Only <|end_of_turn|> continues with '_'.
        assert_eq!(longest_trailing_prefix("msg<|end_", &pats), 6);
        assert_eq!(longest_trailing_prefix("msg<|end", &pats), 5);
        assert_eq!(longest_trailing_prefix("msg###", &pats), 3);
        assert_eq!(longest_trailing_prefix("msg### Use", &pats), 7);
    }

    #[test]
    fn feed_with_no_patterns_passes_everything_through() {
        let mut m = StopMatcher::new(&[]);
        let (emit, hit) = m.feed("anything <|eot_id|> ### User");
        assert!(!hit);
        assert_eq!(emit, "anything <|eot_id|> ### User");
        assert_eq!(m.flush(), "");
    }

    #[test]
    fn feed_empty_piece_is_noop_and_preserves_holdback() {
        let mut m = StopMatcher::new(&["END"]);
        let (emit, hit) = m.feed("");
        assert!(!hit);
        assert_eq!(emit, "");
        let (emit, hit) = m.feed("abcE");
        assert!(!hit);
        assert_eq!(emit, "abc");
        let (emit, hit) = m.feed("");
        assert!(!hit);
        assert_eq!(emit, "");
        let (emit, hit) = m.feed("ND!");
        assert!(hit);
        assert_eq!(emit, "");
    }

    #[test]
    fn post_stop_flush_is_empty_and_matcher_is_reusable() {
        let mut m = StopMatcher::new(&["END"]);
        let (emit, hit) = m.feed("aENDb");
        assert!(hit);
        assert_eq!(emit, "a");
        // Text after the pattern in the hitting piece was discarded.
        assert_eq!(m.flush(), "");
        // The same matcher cleanly matches again on later input.
        let (emit, hit) = m.feed("cE");
        assert!(!hit);
        assert_eq!(emit, "c");
        let (emit, hit) = m.feed("NDx");
        assert!(hit);
        assert_eq!(emit, "");
        assert_eq!(m.flush(), "");
    }

    #[test]
    fn flush_on_fresh_matcher_and_feed_after_flush() {
        let mut m = StopMatcher::new(&["<|eot_id|>"]);
        assert_eq!(m.flush(), "");
        let (emit, hit) = m.feed("hold<|eo");
        assert!(!hit);
        assert_eq!(emit, "hold");
        assert_eq!(m.flush(), "<|eo");
        assert_eq!(m.flush(), "");
        // After a flush the released prefix is gone, not re-matched.
        let (emit, hit) = m.feed("plain");
        assert!(!hit);
        assert_eq!(emit, "plain");
        assert_eq!(m.flush(), "");
    }

    #[test]
    fn pattern_at_start_emits_empty_and_hits() {
        let mut m = StopMatcher::new(&["END"]);
        let (emit, hit) = m.feed("ENDtail");
        assert!(hit);
        assert_eq!(emit, "");
    }

    #[test]
    fn repeated_pattern_in_one_piece_emits_before_first_and_drops_rest() {
        let mut m = StopMatcher::new(&["END"]);
        let (emit, hit) = m.feed("aENDbENDc");
        assert!(hit);
        assert_eq!(emit, "a");
        assert_eq!(m.flush(), "");
    }

    #[test]
    fn shorter_pattern_hits_before_longer_extension_completes() {
        // "END" is a prefix of "ENDNOW"; the full shorter match fires as
        // soon as it appears, without waiting for the longer one.
        let mut m = StopMatcher::new(&["ENDNOW", "END"]);
        let (emit1, hit1) = m.feed("xEN");
        assert!(!hit1);
        assert_eq!(emit1, "x");
        let (emit2, hit2) = m.feed("D");
        assert!(hit2);
        assert_eq!(emit2, "");
    }

    #[test]
    fn earliest_position_wins_regardless_of_pattern_list_order() {
        let mut m = StopMatcher::new(&["ZZZ", "END"]);
        let (emit, hit) = m.feed("aENDZZZ");
        assert!(hit);
        assert_eq!(emit, "a");
    }

    #[test]
    fn overlapping_abab_bab_completes_via_longer_pattern() {
        let mut m = StopMatcher::new(&["ABAB", "BAB"]);
        let (emit1, hit1) = m.feed("xABA");
        assert!(!hit1);
        assert_eq!(emit1, "x");
        let (emit2, hit2) = m.feed("Btail");
        assert!(hit2);
        assert_eq!(emit2, "");
    }

    #[test]
    fn overlapping_abab_mismatch_releases_held_text_intact() {
        let mut m = StopMatcher::new(&["ABAB", "BAB"]);
        let (emit1, hit1) = m.feed("xABA");
        assert!(!hit1);
        assert_eq!(emit1, "x");
        let (emit2, hit2) = m.feed("C");
        assert!(!hit2);
        assert_eq!(emit2, "ABAC");
        assert_eq!(m.flush(), "");
    }

    #[test]
    fn multibyte_pattern_split_across_pieces_completes() {
        let mut m = StopMatcher::new(&["→STOP"]);
        let (emit1, hit1) = m.feed("a→ST");
        assert!(!hit1);
        assert_eq!(emit1, "a");
        let (emit2, hit2) = m.feed("OPtail");
        assert!(hit2);
        assert_eq!(emit2, "");
    }

    #[test]
    fn multibyte_pattern_mismatch_releases_bytes_intact() {
        let mut m = StopMatcher::new(&["→STOP"]);
        let (emit1, hit1) = m.feed("a→ST");
        assert!(!hit1);
        assert_eq!(emit1, "a");
        let (emit2, hit2) = m.feed("X");
        assert!(!hit2);
        assert_eq!(emit2, "→STX");
        assert_eq!(m.flush(), "");
    }

    #[test]
    fn multibyte_text_before_ascii_partial_is_not_split() {
        let mut m = StopMatcher::new(&["END"]);
        let (emit1, hit1) = m.feed("héllo🦀EN");
        assert!(!hit1);
        assert_eq!(emit1, "héllo🦀");
        let (emit2, hit2) = m.feed("D!");
        assert!(hit2);
        assert_eq!(emit2, "");
    }

    #[test]
    fn partial_prefix_mismatch_at_last_char_releases_everything() {
        let mut m = StopMatcher::new(&["### User"]);
        let (emit1, hit1) = m.feed("q### Use");
        assert!(!hit1);
        assert_eq!(emit1, "q");
        let (emit2, hit2) = m.feed("Xrest");
        assert!(!hit2);
        assert_eq!(emit2, "### UseXrest");
    }

    #[test]
    fn flush_returns_held_multibyte_partial_then_empty() {
        let mut m = StopMatcher::new(&["→STOP"]);
        let (emit, hit) = m.feed("a→S");
        assert!(!hit);
        assert_eq!(emit, "a");
        assert_eq!(m.flush(), "→S");
        assert_eq!(m.flush(), "");
    }

    #[test]
    fn char_by_char_feed_hits_exactly_at_completion() {
        let mut m = StopMatcher::new(&["<|eot_id|>"]);
        let mut out = String::new();
        let mut hit_seen = false;
        for ch in "go<|eot_id|>x".chars() {
            let piece = ch.to_string();
            let (emit, hit) = m.feed(&piece);
            out.push_str(&emit);
            if hit {
                hit_seen = true;
                break;
            }
        }
        assert!(hit_seen);
        assert_eq!(out, "go");
        // The 'x' after the pattern was never fed; nothing is pending.
        assert_eq!(m.flush(), "");
    }

    #[test]
    fn holdback_holds_only_the_partial_suffix() {
        let mut m = StopMatcher::new(&["<|eot_id|>"]);
        let (emit, hit) = m.feed("answer<|eo");
        assert!(!hit);
        assert_eq!(emit, "answer");
        assert_eq!(m.holdback, "<|eo");
        assert_eq!(m.patterns.len(), 1);
        assert_eq!(m.patterns[0], "<|eot_id|>");
    }

    #[test]
    fn duplicate_patterns_still_hit_once() {
        let mut m = StopMatcher::new(&["END", "END"]);
        let (emit, hit) = m.feed("xENDy");
        assert!(hit);
        assert_eq!(emit, "x");
        assert_eq!(m.flush(), "");
    }
}
