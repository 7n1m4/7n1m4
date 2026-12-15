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
