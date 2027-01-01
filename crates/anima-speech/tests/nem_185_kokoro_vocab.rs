// SPDX-License-Identifier: MIT
//! Deterministic edge-case integration tests for the Kokoro-82M phoneme vocab.
//!
//! `PHONEME_VOCAB` is `pub(crate)` and not re-exported publicly, so the source
//! module is pulled in directly via `#[path]`. It is `pub(crate)` within this
//! test crate, which is sufficient.

#[path = "../src/client_kokoro/kokoro_vocab.rs"]
mod kokoro_vocab;

use kokoro_vocab::PHONEME_VOCAB;
use std::collections::HashSet;

fn lookup(ch: char) -> Option<i64> {
    PHONEME_VOCAB
        .iter()
        .find(|&&(c, _)| c == ch)
        .map(|&(_, id)| id)
}

fn char_at_id(id: i64) -> Option<char> {
    PHONEME_VOCAB
        .iter()
        .find(|&&(_, i)| i == id)
        .map(|&(c, _)| c)
}

#[test]
fn vocab_entry_count_and_id_bounds() {
    assert_eq!(PHONEME_VOCAB.len(), 177);
    let min_id = PHONEME_VOCAB.first().expect("non-empty vocab").1;
    let max_id = PHONEME_VOCAB.last().expect("non-empty vocab").1;
    assert_eq!(min_id, 0);
    assert_eq!(max_id, 177);
    for &(_, id) in PHONEME_VOCAB {
        assert!((0..=177).contains(&id), "id {id} outside 0..=177");
    }
}

#[test]
fn ids_strictly_increasing_with_single_gap_at_174() {
    for window in PHONEME_VOCAB.windows(2) {
        assert!(
            window[1].1 > window[0].1,
            "ids not strictly increasing: {} then {}",
            window[0].1,
            window[1].1
        );
    }
    // Upstream ids 0..=173, then 175..=177; 174 is the sole gap.
    for id in 0..=177 {
        if id == 174 {
            assert_eq!(char_at_id(id), None, "id 174 must remain the sole gap");
        } else {
            assert!(char_at_id(id).is_some(), "id {id} missing from vocab");
        }
    }
    assert_eq!(PHONEME_VOCAB[173].1, 173);
    assert_eq!(PHONEME_VOCAB[174].1, 175);
}

#[test]
fn chars_and_ids_unique_and_round_trip() {
    let chars: HashSet<char> = PHONEME_VOCAB.iter().map(|&(c, _)| c).collect();
    let ids: HashSet<i64> = PHONEME_VOCAB.iter().map(|&(_, id)| id).collect();
    assert_eq!(chars.len(), PHONEME_VOCAB.len(), "duplicate phoneme glyph");
    assert_eq!(ids.len(), PHONEME_VOCAB.len(), "duplicate token id");
    for &(ch, id) in PHONEME_VOCAB {
        assert_eq!(lookup(ch), Some(id), "lookup round-trip for {ch:?}");
        assert_eq!(
            char_at_id(id),
            Some(ch),
            "char_at_id round-trip for id {id}"
        );
    }

    // Known words encode to the model's expected token ids, wrapped by the
    // sentence boundary id 0 exactly like the production encoder.
    let encode = |ipa: &str| -> Vec<i64> {
        std::iter::once(0)
            .chain(ipa.chars().map(|ch| {
                lookup(ch).unwrap_or_else(|| panic!("glyph {ch:?} not encodable for {ipa:?}"))
            }))
            .chain(std::iter::once(0))
            .collect()
    };
    // "hello" through the degraded rule-based G2P: h ɛ l l o.
    assert_eq!(encode("h\u{025B}llo"), vec![0, 50, 86, 54, 54, 57, 0]);
    // "ship" through the degraded rule-based G2P: ʃ ɪ p.
    assert_eq!(encode("\u{0283}\u{026A}p"), vec![0, 131, 102, 58, 0]);
}

#[test]
fn boundary_apostrophe_and_space_ids() {
    // `$` (U+0024) is the sentence boundary, id 0.
    assert_eq!(lookup('$'), Some(0));
    assert_eq!(char_at_id(0), Some('$'));
    // ASCII apostrophe is encodable at the top id.
    assert_eq!(lookup('\''), Some(176));
    assert_eq!(char_at_id(176), Some('\''));
    // Space is a regular entry.
    assert_eq!(lookup(' '), Some(16));
    assert_eq!(char_at_id(16), Some(' '));
}

#[test]
fn ascii_punctuation_ids() {
    let expected: [(char, i64); 8] = [
        (';', 1),
        (':', 2),
        (',', 3),
        ('.', 4),
        ('!', 5),
        ('?', 6),
        ('"', 11),
        ('\'', 176),
    ];
    for (ch, id) in expected {
        assert_eq!(lookup(ch), Some(id), "punctuation {ch:?}");
    }
}

#[test]
fn ascii_letters_sequential_ranges() {
    // Uppercase A..=Z at ids 17..=42.
    for (offset, ch) in ('A'..='Z').enumerate() {
        assert_eq!(lookup(ch), Some(17 + offset as i64), "uppercase {ch}");
    }
    // Lowercase a..=z at ids 43..=68.
    for (offset, ch) in ('a'..='z').enumerate() {
        assert_eq!(lookup(ch), Some(43 + offset as i64), "lowercase {ch}");
    }
}

#[test]
fn ipa_phoneme_lookup_table() {
    // schwa, ash, eng, theta, esh, ezh, turned-r, primary/secondary stress, length.
    assert_eq!(lookup('\u{0259}'), Some(83)); // ə schwa
    assert_eq!(lookup('\u{00E6}'), Some(72)); // æ ash
    assert_eq!(lookup('\u{014B}'), Some(112)); // ŋ eng
    assert_eq!(lookup('\u{03B8}'), Some(119)); // θ theta
    assert_eq!(lookup('\u{0283}'), Some(131)); // ʃ esh
    assert_eq!(lookup('\u{0292}'), Some(147)); // ʒ ezh
    assert_eq!(lookup('\u{0279}'), Some(123)); // ɹ turned-r
    assert_eq!(lookup('\u{02C8}'), Some(156)); // ˈ primary stress
    assert_eq!(lookup('\u{02CC}'), Some(157)); // ˌ secondary stress
    assert_eq!(lookup('\u{02D0}'), Some(158)); // ː length mark
}

#[test]
fn unicode_punctuation_and_prosody_marks() {
    assert_eq!(lookup('\u{00A1}'), Some(7)); // ¡
    assert_eq!(lookup('\u{00BF}'), Some(8)); // ¿
    assert_eq!(lookup('\u{2014}'), Some(9)); // — em dash
    assert_eq!(lookup('\u{2026}'), Some(10)); // … ellipsis
    assert_eq!(lookup('\u{00AB}'), Some(12)); // «
    assert_eq!(lookup('\u{00BB}'), Some(13)); // »
    assert_eq!(lookup('\u{201C}'), Some(14)); // “
    assert_eq!(lookup('\u{201D}'), Some(15)); // ”
    assert_eq!(lookup('\u{2193}'), Some(169)); // ↓
    assert_eq!(lookup('\u{2191}'), Some(170)); // ↑
    assert_eq!(lookup('\u{2192}'), Some(171)); // →
}

#[test]
fn tail_entries_after_gap_are_exact() {
    assert_eq!(PHONEME_VOCAB[174], ('\u{0329}', 175)); // combining hook above
    assert_eq!(PHONEME_VOCAB[175], ('\'', 176)); // apostrophe
    assert_eq!(PHONEME_VOCAB[176], ('\u{1D7B}', 177)); // mathematical bold small z
}

#[test]
fn absent_characters_and_gap() {
    // Digits and symbols outside the Kokoro set must be skippable by the encoder.
    for ch in [
        '0', '1', '9', '#', '@', '%', '&', '*', '(', ')', '-', '+', '=', '~', '`', '/', '\\', '|',
        '<', '>', '^',
    ] {
        assert_eq!(lookup(ch), None, "{ch:?} unexpectedly in vocab");
    }
    // Control and non-Latin characters are absent.
    for ch in [
        '\t',
        '\n',
        '\r',
        '\u{200D}',
        '\u{2603}',
        '\u{4E2D}',
        '\u{1F600}',
        '\u{0301}',
    ] {
        assert_eq!(lookup(ch), None, "{ch:?} unexpectedly in vocab");
    }
    // The reserved gap id is present in neither direction.
    assert_eq!(char_at_id(174), None);
    assert!(PHONEME_VOCAB
        .binary_search_by_key(&174, |&(_, i)| i)
        .is_err());
    // Out-of-range ids resolve to nothing.
    assert_eq!(char_at_id(-1), None);
    assert_eq!(char_at_id(178), None);
}
