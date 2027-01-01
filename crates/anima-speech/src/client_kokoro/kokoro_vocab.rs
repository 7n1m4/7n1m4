// SPDX-License-Identifier: MIT
//! Kokoro-82M phoneme→id vocab.
//!
//! Exact 177-entry table copied from `onnx-community/Kokoro-82M-v1.0-ONNX`'s
//! `tokenizer.json` (identical to `hexgrad/Kokoro-82M`'s `config.json` vocab).
//! `$` (U+0024) is the sentence boundary id 0. Verified byte-for-byte identical
//! to the shipped tokenizer.json via script.

/// Phoneme glyph → token id, sorted by id.
pub(crate) const PHONEME_VOCAB: &[(char, i64)] = &[
    ('\u{0024}', 0),
    ('\u{003B}', 1),
    ('\u{003A}', 2),
    ('\u{002C}', 3),
    ('\u{002E}', 4),
    ('\u{0021}', 5),
    ('\u{003F}', 6),
    ('\u{00A1}', 7),
    ('\u{00BF}', 8),
    ('\u{2014}', 9),
    ('\u{2026}', 10),
    ('\u{0022}', 11),
    ('\u{00AB}', 12),
    ('\u{00BB}', 13),
    ('\u{201C}', 14),
    ('\u{201D}', 15),
    ('\u{0020}', 16),
    ('\u{0041}', 17),
    ('\u{0042}', 18),
    ('\u{0043}', 19),
    ('\u{0044}', 20),
    ('\u{0045}', 21),
    ('\u{0046}', 22),
    ('\u{0047}', 23),
    ('\u{0048}', 24),
    ('\u{0049}', 25),
    ('\u{004A}', 26),
    ('\u{004B}', 27),
    ('\u{004C}', 28),
    ('\u{004D}', 29),
    ('\u{004E}', 30),
    ('\u{004F}', 31),
    ('\u{0050}', 32),
    ('\u{0051}', 33),
    ('\u{0052}', 34),
    ('\u{0053}', 35),
    ('\u{0054}', 36),
    ('\u{0055}', 37),
    ('\u{0056}', 38),
    ('\u{0057}', 39),
    ('\u{0058}', 40),
    ('\u{0059}', 41),
    ('\u{005A}', 42),
    ('\u{0061}', 43),
    ('\u{0062}', 44),
    ('\u{0063}', 45),
    ('\u{0064}', 46),
    ('\u{0065}', 47),
    ('\u{0066}', 48),
    ('\u{0067}', 49),
    ('\u{0068}', 50),
    ('\u{0069}', 51),
    ('\u{006A}', 52),
    ('\u{006B}', 53),
    ('\u{006C}', 54),
    ('\u{006D}', 55),
    ('\u{006E}', 56),
    ('\u{006F}', 57),
    ('\u{0070}', 58),
    ('\u{0071}', 59),
    ('\u{0072}', 60),
    ('\u{0073}', 61),
    ('\u{0074}', 62),
    ('\u{0075}', 63),
    ('\u{0076}', 64),
    ('\u{0077}', 65),
    ('\u{0078}', 66),
    ('\u{0079}', 67),
    ('\u{007A}', 68),
    ('\u{0251}', 69),
    ('\u{0250}', 70),
    ('\u{0252}', 71),
    ('\u{00E6}', 72),
    ('\u{0253}', 73),
    ('\u{0299}', 74),
    ('\u{03B2}', 75),
    ('\u{0254}', 76),
    ('\u{0255}', 77),
    ('\u{00E7}', 78),
    ('\u{0257}', 79),
    ('\u{0256}', 80),
    ('\u{00F0}', 81),
    ('\u{02A4}', 82),
    ('\u{0259}', 83),
    ('\u{0258}', 84),
    ('\u{025A}', 85),
    ('\u{025B}', 86),
    ('\u{025C}', 87),
    ('\u{025D}', 88),
    ('\u{025E}', 89),
    ('\u{025F}', 90),
    ('\u{0284}', 91),
    ('\u{0261}', 92),
    ('\u{0260}', 93),
    ('\u{0262}', 94),
    ('\u{029B}', 95),
    ('\u{0266}', 96),
    ('\u{0267}', 97),
    ('\u{0127}', 98),
    ('\u{0265}', 99),
    ('\u{029C}', 100),
    ('\u{0268}', 101),
    ('\u{026A}', 102),
    ('\u{029D}', 103),
    ('\u{026D}', 104),
    ('\u{026C}', 105),
    ('\u{026B}', 106),
    ('\u{026E}', 107),
    ('\u{029F}', 108),
    ('\u{0271}', 109),
    ('\u{026F}', 110),
    ('\u{0270}', 111),
    ('\u{014B}', 112),
    ('\u{0273}', 113),
    ('\u{0272}', 114),
    ('\u{0274}', 115),
    ('\u{00F8}', 116),
    ('\u{0275}', 117),
    ('\u{0278}', 118),
    ('\u{03B8}', 119),
    ('\u{0153}', 120),
    ('\u{0276}', 121),
    ('\u{0298}', 122),
    ('\u{0279}', 123),
    ('\u{027A}', 124),
    ('\u{027E}', 125),
    ('\u{027B}', 126),
    ('\u{0280}', 127),
    ('\u{0281}', 128),
    ('\u{027D}', 129),
    ('\u{0282}', 130),
    ('\u{0283}', 131),
    ('\u{0288}', 132),
    ('\u{02A7}', 133),
    ('\u{0289}', 134),
    ('\u{028A}', 135),
    ('\u{028B}', 136),
    ('\u{2C71}', 137),
    ('\u{028C}', 138),
    ('\u{0263}', 139),
    ('\u{0264}', 140),
    ('\u{028D}', 141),
    ('\u{03C7}', 142),
    ('\u{028E}', 143),
    ('\u{028F}', 144),
    ('\u{0291}', 145),
    ('\u{0290}', 146),
    ('\u{0292}', 147),
    ('\u{0294}', 148),
    ('\u{02A1}', 149),
    ('\u{0295}', 150),
    ('\u{02A2}', 151),
    ('\u{01C0}', 152),
    ('\u{01C1}', 153),
    ('\u{01C2}', 154),
    ('\u{01C3}', 155),
    ('\u{02C8}', 156),
    ('\u{02CC}', 157),
    ('\u{02D0}', 158),
    ('\u{02D1}', 159),
    ('\u{02BC}', 160),
    ('\u{02B4}', 161),
    ('\u{02B0}', 162),
    ('\u{02B1}', 163),
    ('\u{02B2}', 164),
    ('\u{02B7}', 165),
    ('\u{02E0}', 166),
    ('\u{02E4}', 167),
    ('\u{02DE}', 168),
    ('\u{2193}', 169),
    ('\u{2191}', 170),
    ('\u{2192}', 171),
    ('\u{2197}', 172),
    ('\u{2198}', 173),
    ('\u{0329}', 175),
    ('\u{0027}', 176),
    ('\u{1D7B}', 177),
];

#[cfg(test)]
mod tdd_w010_tests {
    use super::PHONEME_VOCAB;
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
    fn vocab_has_exact_entry_count_and_id_bounds() {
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
    fn vocab_ids_are_strictly_increasing_with_single_gap_at_174() {
        for window in PHONEME_VOCAB.windows(2) {
            assert!(
                window[1].1 > window[0].1,
                "ids not strictly increasing: {} then {}",
                window[0].1,
                window[1].1
            );
        }
        // Upstream tokenizer ids 0..=173, then 175..=177; 174 is absent.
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
    fn vocab_chars_and_ids_are_unique() {
        let chars: HashSet<char> = PHONEME_VOCAB.iter().map(|&(c, _)| c).collect();
        let ids: HashSet<i64> = PHONEME_VOCAB.iter().map(|&(_, id)| id).collect();
        assert_eq!(chars.len(), PHONEME_VOCAB.len(), "duplicate phoneme glyph");
        assert_eq!(ids.len(), PHONEME_VOCAB.len(), "duplicate token id");
        // No (char, id) pair may conflict with another for the same char.
        for &(ch, id) in PHONEME_VOCAB {
            assert_eq!(lookup(ch), Some(id));
            assert_eq!(char_at_id(id), Some(ch));
        }
    }

    #[test]
    fn boundary_and_apostrophe_special_tokens() {
        assert_eq!(lookup('$'), Some(0), "$ is the sentence boundary");
        assert_eq!(char_at_id(0), Some('$'));
        assert_eq!(
            lookup('\''),
            Some(176),
            "ASCII apostrophe must be encodable"
        );
        assert_eq!(char_at_id(176), Some('\''));
        assert_eq!(lookup(' '), Some(16), "space must be encodable");
    }

    #[test]
    fn ascii_punctuation_ids_in_order() {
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
    fn uppercase_ascii_letters_are_sequential_from_17() {
        for (offset, ch) in ('A'..='Z').enumerate() {
            assert_eq!(lookup(ch), Some(17 + offset as i64), "letter {ch}");
        }
    }

    #[test]
    fn lowercase_ascii_letters_are_sequential_from_43() {
        for (offset, ch) in ('a'..='z').enumerate() {
            assert_eq!(lookup(ch), Some(43 + offset as i64), "letter {ch}");
        }
    }

    #[test]
    fn key_ipa_phoneme_lookups() {
        // schwa, ash, eng, theta, esh, ezh, turned-r, primary stress, length mark.
        assert_eq!(lookup('\u{0259}'), Some(83)); // ə
        assert_eq!(lookup('\u{00E6}'), Some(72)); // æ
        assert_eq!(lookup('\u{014B}'), Some(112)); // ŋ
        assert_eq!(lookup('\u{03B8}'), Some(119)); // θ
        assert_eq!(lookup('\u{0283}'), Some(131)); // ʃ
        assert_eq!(lookup('\u{0292}'), Some(147)); // ʒ
        assert_eq!(lookup('\u{0279}'), Some(123)); // ɹ
        assert_eq!(lookup('\u{02C8}'), Some(156)); // ˈ primary stress
        assert_eq!(lookup('\u{02CC}'), Some(157)); // ˌ secondary stress
        assert_eq!(lookup('\u{02D0}'), Some(158)); // ː length
        assert_eq!(lookup('\u{02A7}'), Some(133)); // ʧ affricate glyph
        assert_eq!(lookup('\u{02A4}'), Some(82)); // ɤ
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
        assert_eq!(PHONEME_VOCAB[174], ('\u{0329}', 175));
        assert_eq!(PHONEME_VOCAB[175], ('\'', 176));
        assert_eq!(PHONEME_VOCAB[176], ('\u{1D7B}', 177));
    }

    #[test]
    fn non_vocabulary_characters_are_absent() {
        // Digits are never spelled phonemically in this table, and symbols
        // outside the Kokoro set must be skippable by the encoder.
        for ch in [
            '0', '1', '9', '#', '@', '%', '&', '*', '(', ')', '-', '+', '=', '~', '`', '/', '\\',
            '|', '<', '>', '^',
        ] {
            assert_eq!(lookup(ch), None, "{ch:?} unexpectedly in vocab");
        }
    }

    #[test]
    fn control_and_non_latin_characters_are_absent() {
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
    }

    #[test]
    fn binary_search_by_id_finds_every_entry() {
        // Consumer-side invariant: table is sorted by id, so binary search works
        // and decodes each id back to its glyph.
        for &(ch, id) in PHONEME_VOCAB {
            let idx = PHONEME_VOCAB
                .binary_search_by_key(&id, |&(_, i)| i)
                .expect("id must be binary-searchable");
            assert_eq!(PHONEME_VOCAB[idx], (ch, id));
            assert_eq!(char_at_id(id), Some(ch), "id {id} decodes to its glyph");
        }
        assert!(PHONEME_VOCAB
            .binary_search_by_key(&174, |&(_, i)| i)
            .is_err());
        assert_eq!(char_at_id(174), None);
    }
}
