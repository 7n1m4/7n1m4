// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Pure helpers for bounded chat-history compaction.
//!
//! Ported from the deleted TypeScript store
//! `packages/stage-ui/src/stores/chat/compaction.ts` (web-death C3, `f40c2d277`).
//! Nothing here touches the database, the provider registry, or the event bus:
//! these functions only inspect message-shaped values and return new values.

/// Post-compaction target ceiling as a fraction of the context threshold.
///
/// Mirrors `WINNOW_TARGET_BUDGET_RATIO` in the TS store: winnowed sessions
/// keep 75% of the budget so later turns still have headroom.
pub const WINNOW_TARGET_BUDGET_RATIO: f64 = 0.75;

/// Estimate the token cost of a piece of text (CJK/char-aware heuristic).
///
/// Deliberately distinct from `memory::short_term::estimate_tokens_by_words`
/// (words × 1.33, empty = 0): this counter prices CJK code points at one
/// token each and charges blank text one token.
///
/// This is the Rust stand-in for `estimateTokens` from the deleted
/// `@proj-anima/stage-shared` (web-death C3), which the TS store imported as a
/// dependency. It reproduces the TS heuristic exactly: CJK code points cost one token each,
/// the remainder is costed at `ceil(utf16_units / 4)`, and even blank text
/// costs one token. JS string length is UTF-16 code units, so astral code
/// points (emoji, CJK Ext-B) count as two units in the total while being
/// counted once by the CJK code-point loop; the TS helper subtracts that
/// code-point count from the UTF-16 length, and so do we.
pub(crate) fn estimate_tokens(text: &str) -> usize {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 1;
    }
    let mut cjk = 0usize;
    for ch in trimmed.chars() {
        if is_cjk(ch as u32) {
            cjk += 1;
        }
    }
    // TS `trimmed.length` counts UTF-16 code units, not Unicode scalars.
    let total = trimmed.encode_utf16().count();
    let non_cjk = total - cjk;
    (cjk + non_cjk.div_ceil(4)).max(1)
}

/// CJK ranges used by the TS `estimateTokens` helper.
fn is_cjk(cp: u32) -> bool {
    (0x4E00..=0x9FFF).contains(&cp) // CJK Unified Ideographs
        || (0x3400..=0x4DBF).contains(&cp) // CJK Ext-A
        || (0x20000..=0x2A6DF).contains(&cp) // CJK Ext-B
        || (0xF900..=0xFAFF).contains(&cp) // CJK Compatibility Ideographs
        || (0x3000..=0x303F).contains(&cp) // CJK Symbols and Punctuation
        || (0x3040..=0x309F).contains(&cp) // Hiragana
        || (0x30A0..=0x30FF).contains(&cp) // Katakana
        || (0xAC00..=0xD7AF).contains(&cp) // Hangul Syllables
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_tokens_uses_chars_over_four_with_cjk_at_one_to_one() {
        assert_eq!(estimate_tokens(""), 1);
        assert_eq!(estimate_tokens("   \n"), 1);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        assert_eq!(estimate_tokens("hello world"), 3);
        assert_eq!(estimate_tokens("こんにちは"), 5);
        assert_eq!(estimate_tokens("你好世界hello"), 6);
        assert_eq!(estimate_tokens("  padded  "), 2);
    }

    #[test]
    fn estimate_tokens_counts_utf16_units_like_ts() {
        // Five emoji are five surrogate pairs: 10 UTF-16 units, no CJK
        // code points -> ceil(10 / 4) = 3.
        assert_eq!(estimate_tokens("🎉🎉🎉🎉🎉"), 3);
        // Five CJK Ext-B scalars are five CJK points but ten UTF-16 units:
        // 5 + ceil((10 - 5) / 4) = 7.
        assert_eq!(estimate_tokens("𠀀𠀁𠀂𠀃𠀄"), 7);
        // One astral non-CJK scalar still costs one rounded-up token.
        assert_eq!(estimate_tokens("🎉"), 1);
    }
}

#[cfg(test)]
mod tdd_w066_tests {
    use super::*;

    fn s(cp: u32) -> char {
        char::from_u32(cp).expect("valid test codepoint")
    }

    #[test]
    fn empty_and_ascii_scaling() {
        assert_eq!(estimate_tokens(""), 1);
        assert_eq!(estimate_tokens(" \t\r\n"), 1);
        assert_eq!(estimate_tokens("a"), 1);
        assert_eq!(estimate_tokens("abcd"), 1); // ceil(4/4)
        assert_eq!(estimate_tokens("abcde"), 2); // ceil(5/4)
        assert_eq!(estimate_tokens("abcdefgh"), 2);
        assert_eq!(estimate_tokens("abcdefghi"), 3);
        assert_eq!(estimate_tokens("  abcdefghi  "), 3);
        assert_eq!(estimate_tokens("a b c d e"), 3); // 9 units incl spaces
    }

    #[test]
    fn cjk_boundary_codepoints_are_classified() {
        // (just below, first, last, just above) per is_cjk range; None-edge
        // values still may fall in a neighbouring range, so +/-1 checks use
        // values verified outside all ranges.
        let inside = [
            0x4E00u32, 0x9FFF, 0x3400, 0x4DBF, 0x20000, 0x2A6DF, 0xF900, 0xFAFF, 0x3000, 0x303F,
            0x3040, 0x309F, 0x30A0, 0x30FF, 0xAC00, 0xD7AF,
        ];
        for cp in inside {
            assert!(is_cjk(cp), "{cp:#X} should be CJK");
        }
        let outside = [
            0x33FFu32, // below 0x3400 / 0x3000 block (0x33FF < 0x3400)
            0x4DC0,    // gap between Ext-A end and Unified start.. wait 0x4DC0 <0x4E00
            0xA000,    // above 0x9FFF, below Hangul
            0xABFF,    // below Hangul 0xAC00
            0xD7B0,    // above Hangul (0xFB00? no, D7B0 < F900)
            0xFB00,    // above Compatibility end
            0x3100,    // above Katakana 0x30FF
            0x2FFF,    // below CJK symbols 0x3000
            0x0041, 0x0020, 0x00E9,
        ];
        for cp in outside {
            assert!(!is_cjk(cp), "{cp:#X} should not be CJK");
        }
        assert!(!is_cjk(0x1F389)); // emoji astral, non-CJK
        assert!(!is_cjk(0x2A6E0)); // just above Ext-B
        assert!(!is_cjk(0x1FFFF)); // just below Ext-B
    }

    #[test]
    fn cjk_chars_cost_one_token_each_via_estimate() {
        // 4 BMP CJK chars: 4 + ceil(0/4) = 4, vs 4 ascii = 1
        let four_cjk: String = [0x4E00, 0x9FFF, 0x3400, 0xAC00]
            .iter()
            .map(|&c| s(c))
            .collect();
        assert_eq!(estimate_tokens(&four_cjk), 4);
        // 8 hiragana (0x3040 block) = 8
        assert_eq!(estimate_tokens("あいうえおかきく"), 8);
        // 8 hangul syllables = 8
        assert_eq!(estimate_tokens("가나다라마바사아"), 8);
        // Boundary just-outside chars cost ascii rate: 4 chars -> 1 token
        let four_out: String = [0xA000, 0xABFF, 0xFB00, 0x3100]
            .iter()
            .map(|&c| s(c))
            .collect();
        assert_eq!(estimate_tokens(&four_out), 1);
        // Single Ext-B char: utf16=2, cjk=1 -> 1 + ceil(1/4) = 2
        assert_eq!(estimate_tokens(&s(0x20000).to_string()), 2);
        assert_eq!(estimate_tokens(&s(0x2A6DF).to_string()), 2);
        // Single just-below Ext-B astral non-CJK: utf16=2, cjk=0 -> ceil(2/4)=1
        assert_eq!(estimate_tokens(&s(0x1FFFF).to_string()), 1);
    }

    #[test]
    fn mixed_cjk_ascii_and_trimming() {
        // 2 CJK + 8 ascii: total utf16=10, cjk=2 -> 2 + ceil(8/4) = 4
        assert_eq!(estimate_tokens("你好abcdefgh"), 4);
        // 1 CJK + whitespace padding trimmed away
        assert_eq!(estimate_tokens("  你  "), 1);
        // U+3001/U+3002 are CJK-range; U+FF1F/U+FF01 fullwidth are not,
        // so 2 CJK + ceil(2/4) = 3.
        assert_eq!(estimate_tokens("、。？！"), 3);
        // Four codepoints inside 0x3000..=0x303F cost one token each.
        let cjk_punct: String = [0x3001u32, 0x3002, 0x3003, 0x3005]
            .iter()
            .map(|&c| char::from_u32(c).unwrap())
            .collect();
        assert_eq!(estimate_tokens(&cjk_punct), 4);
        assert_eq!(estimate_tokens(&"　".repeat(4)), 1); // ideographic space trimmed -> blank = 1
    }
}
