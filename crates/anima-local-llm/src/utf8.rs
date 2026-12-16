// SPDX-License-Identifier: MIT

//! Partial UTF-8 decoding across token boundaries.
//!
//! `token_to_piece` returns raw bytes that may split a multi-byte UTF-8
//! sequence anywhere (byte-level BPE makes this common for non-ASCII). A
//! naive `String::from_utf8_lossy` per token would corrupt split sequences,
//! so this accumulator holds incomplete tails until the next piece arrives.

/// Accumulates raw token bytes and yields only complete UTF-8 text.
#[derive(Debug, Default)]
pub(crate) struct PartialUtf8 {
    pending: Vec<u8>,
}

impl PartialUtf8 {
    /// Create an empty accumulator.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Append raw bytes from one detokenized token; returns the bytes that
    /// form complete UTF-8 text (possibly empty).
    pub(crate) fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(s) => {
                    out.push_str(s);
                    self.pending.clear();
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    // SAFETY: `valid_up_to` is a checked boundary from the UTF-8 validator.
                    out.push_str(
                        std::str::from_utf8(&self.pending[..valid_up_to]).expect("valid prefix"),
                    );
                    match err.error_len() {
                        // Incomplete sequence at the tail: keep it for the next piece.
                        None => {
                            self.pending.drain(..valid_up_to);
                            break;
                        }
                        // Genuinely invalid bytes: replace and continue.
                        Some(invalid_len) => {
                            out.push('\u{FFFD}');
                            self.pending.drain(..valid_up_to + invalid_len);
                        }
                    }
                }
            }
        }
        out
    }

    /// Flush remaining pending bytes at end-of-stream, lossily.
    pub(crate) fn finish(&mut self) -> String {
        String::from_utf8_lossy(&self.pending).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::PartialUtf8;

    #[test]
    fn ascii_passthrough() {
        let mut acc = PartialUtf8::new();
        assert_eq!(acc.push(b"hello "), "hello ");
        assert_eq!(acc.push(b"world"), "world");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn multibyte_split_across_pieces() {
        let mut acc = PartialUtf8::new();
        // U+1F980 CRAB is F0 9F A6 80; split after byte 2.
        assert_eq!(acc.push(&[0xF0, 0x9F]), "");
        let out = acc.push(&[0xA6, 0x80]);
        assert_eq!(out, "\u{1F980}");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn three_byte_split_across_three_pieces() {
        let mut acc = PartialUtf8::new();
        // U+4E2D (中) is E4 B8 AD.
        assert_eq!(acc.push(&[0xE4]), "");
        assert_eq!(acc.push(&[0xB8]), "");
        assert_eq!(acc.push(&[0xAD]), "中");
    }

    #[test]
    fn split_scalar_ascii_and_incomplete_tail() {
        let mut acc = PartialUtf8::new();
        // U+20AC (€) is E2 82 AC; split after byte 1, then complete it,
        // append ASCII X and a dangling first byte of 中 (E4 B8 AD).
        assert_eq!(acc.push(&[0xE2]), "");
        assert_eq!(acc.push(&[0x82, 0xAC, b'X', 0xE4]), "\u{20AC}X");
        assert_eq!(acc.finish(), "\u{FFFD}");
    }

    #[test]
    fn finish_lossy_replaces_dangling_bytes() {
        let mut acc = PartialUtf8::new();
        assert_eq!(acc.push(&[0xF0, 0x9F]), "");
        assert_eq!(acc.finish(), "\u{FFFD}");
    }

    #[test]
    fn invalid_continuation_after_split_four_byte_then_ascii() {
        let mut acc = PartialUtf8::new();
        // Split U+1F980 (F0 9F A6 80) after byte 2, then supply ASCII
        // 0x41 ('A') where a continuation byte was required.
        assert_eq!(acc.push(&[0xF0, 0x9F]), "");
        assert_eq!(acc.push(&[0x41, 0x42]), "\u{FFFD}AB");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn invalid_bytes_become_replacement_char() {
        let mut acc = PartialUtf8::new();
        let out = acc.push(&[0x61, 0xFF, 0x62]);
        assert_eq!(out, "a\u{FFFD}b");
    }
}

#[cfg(test)]
mod tdd_w034_tests {
    use super::PartialUtf8;

    #[test]
    fn two_byte_split_with_ascii_neighbors() {
        let mut acc = PartialUtf8::new();
        // U+00E9 (é) is C3 A9; ASCII before the lead and after the tail.
        assert_eq!(acc.push(&[b'a', 0xC3]), "a");
        assert_eq!(acc.push(&[0xA9, b'b']), "\u{00E9}b");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn four_byte_split_byte_by_byte() {
        let mut acc = PartialUtf8::new();
        // U+1F980 CRAB is F0 9F A6 80, fed one byte per push.
        assert_eq!(acc.push(&[0xF0]), "");
        assert_eq!(acc.push(&[0x9F]), "");
        assert_eq!(acc.push(&[0xA6]), "");
        assert_eq!(acc.push(&[0x80]), "\u{1F980}");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn scalar_boundary_values_are_accepted() {
        // Smallest/largest scalar of each width, plus the values flanking
        // the surrogate range ED 80..9F (U+D800..U+DFFF excluded).
        let cases: &[(&[u8], &str)] = &[
            (&[0xC2, 0x80], "\u{0080}"),
            (&[0xE0, 0xA0, 0x80], "\u{0800}"),
            (&[0xED, 0x9F, 0xBF], "\u{D7FF}"),
            (&[0xEE, 0x80, 0x80], "\u{E000}"),
            (&[0xF0, 0x90, 0x80, 0x80], "\u{10000}"),
            (&[0xF4, 0x8F, 0xBF, 0xBF], "\u{10FFFF}"),
        ];
        for (bytes, expected) in cases {
            let mut acc = PartialUtf8::new();
            assert_eq!(acc.push(bytes), *expected);
            assert_eq!(acc.finish(), "");
        }
    }

    #[test]
    fn byte_by_byte_mixed_width_string_roundtrips() {
        let mut acc = PartialUtf8::new();
        let original = "a\u{00E9}\u{20AC}\u{1F980}z";
        let mut collected = String::new();
        for byte in original.as_bytes() {
            collected.push_str(&acc.push(&[*byte]));
        }
        assert_eq!(collected, original);
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn empty_pushes_emit_nothing_and_preserve_pending() {
        let mut acc = PartialUtf8::new();
        assert_eq!(acc.push(b""), "");
        assert_eq!(acc.push(&[0xC3]), "");
        assert_eq!(acc.push(b""), "");
        assert_eq!(acc.push(b""), "");
        assert_eq!(acc.push(&[0xA9]), "\u{00E9}");
        assert_eq!(acc.push(b""), "");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn finish_on_new_accumulator_is_empty_and_repeatable() {
        let mut acc = PartialUtf8::new();
        assert_eq!(acc.finish(), "");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn repeated_finish_after_complete_push_stays_empty() {
        let mut acc = PartialUtf8::new();
        assert_eq!(acc.push(b"done"), "done");
        assert_eq!(acc.finish(), "");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn push_after_finish_on_drained_accumulator_reusable() {
        let mut acc = PartialUtf8::new();
        assert_eq!(acc.push(b"a"), "a");
        assert_eq!(acc.finish(), "");
        assert_eq!(acc.push(b"b"), "b");
        assert_eq!(acc.push(&[0xE4, 0xB8]), "");
        assert_eq!(acc.push(&[0xAD]), "\u{4E2D}");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn finish_does_not_drain_pending_current_behavior() {
        // Characterization of current finish(): it lossily renders pending
        // without clearing it, so a second finish repeats the flush and a
        // later push can still complete the retained bytes.
        let mut acc = PartialUtf8::new();
        assert_eq!(acc.push(&[0xF0, 0x9F]), "");
        assert_eq!(acc.finish(), "\u{FFFD}");
        assert_eq!(acc.finish(), "\u{FFFD}");
        assert_eq!(acc.push(&[0xA6, 0x80]), "\u{1F980}");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn finish_lossy_single_replacement_for_dangling_tails() {
        let mut two_byte = PartialUtf8::new();
        assert_eq!(two_byte.push(&[0xC3]), "");
        assert_eq!(two_byte.finish(), "\u{FFFD}");

        let mut four_byte = PartialUtf8::new();
        assert_eq!(four_byte.push(&[0xF0, 0x9F, 0xA6]), "");
        assert_eq!(four_byte.finish(), "\u{FFFD}");
    }

    #[test]
    fn multiple_invalid_bytes_interleaved_with_ascii() {
        let mut acc = PartialUtf8::new();
        let out = acc.push(&[b'a', 0xFF, b'b', 0xFE, b'c']);
        assert_eq!(out, "a\u{FFFD}b\u{FFFD}c");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn stray_continuation_bytes_each_become_replacement() {
        let mut acc = PartialUtf8::new();
        assert_eq!(acc.push(&[0x80, 0x80, b'b']), "\u{FFFD}\u{FFFD}b");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn overlong_sequences_are_rejected_byte_by_byte() {
        let mut acc = PartialUtf8::new();
        // C0 80 and C1 BF are overlong 2-byte forms; E0 80 80 is an
        // overlong 3-byte form. None is a valid lead+continuation pair.
        assert_eq!(acc.push(&[0xC0, 0x80]), "\u{FFFD}\u{FFFD}");
        assert_eq!(acc.push(&[0xC1, 0xBF]), "\u{FFFD}\u{FFFD}");
        assert_eq!(acc.push(&[0xE0, 0x80, 0x80]), "\u{FFFD}\u{FFFD}\u{FFFD}");
        assert_eq!(acc.push(b"ok"), "ok");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn surrogate_encoding_is_rejected() {
        let mut acc = PartialUtf8::new();
        // ED A0 80 would encode U+D800, which UTF-8 forbids.
        assert_eq!(acc.push(&[0xED, 0xA0, 0x80]), "\u{FFFD}\u{FFFD}\u{FFFD}");
        assert_eq!(acc.push(b"ok"), "ok");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn above_max_scalar_and_invalid_lead_are_rejected() {
        let mut acc = PartialUtf8::new();
        // F4 90 80 80 would encode U+110000, past the Unicode maximum.
        assert_eq!(
            acc.push(&[0xF4, 0x90, 0x80, 0x80]),
            "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"
        );
        // F5 was a lead byte only in the pre-2003 5-byte form.
        assert_eq!(acc.push(&[0xF5, 0x88]), "\u{FFFD}\u{FFFD}");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn invalid_continuation_in_three_byte_sequence_split_across_pushes() {
        let mut acc = PartialUtf8::new();
        // E4 B8 starts U+4E2D, but 'A' cannot continue the sequence.
        assert_eq!(acc.push(&[0xE4]), "");
        assert_eq!(acc.push(&[0xB8]), "");
        assert_eq!(acc.push(b"ABC"), "\u{FFFD}ABC");
        assert_eq!(acc.finish(), "");
    }

    #[test]
    fn invalid_byte_then_incomplete_tail_held_for_next_push() {
        let mut acc = PartialUtf8::new();
        // Exercises the invalid branch looping into the incomplete-tail
        // branch within a single push.
        assert_eq!(acc.push(&[0xFF, 0xE4]), "\u{FFFD}");
        assert_eq!(acc.push(&[0xB8, 0xAD]), "\u{4E2D}");
        assert_eq!(acc.finish(), "");
    }
}
