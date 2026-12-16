// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Pure recent-topic extraction and scoring.
//!
//! Rust port of the pure logic in the deleted
//! `packages/stage-ui/src/stores/chat/recent-topics.ts` (web-death C3,
//! `f40c2d277`): stopword filtering,
//! unigram/bigram extraction (minimum token length three), recency decay,
//! echo-chip triple weighting, and the top-ten selection. The caller supplies
//! the three text sources in the same order as the TypeScript store; this
//! module owns no store, async, or UI dependencies and returns
//! [`RecentTopicItem`] values ready for the grounding block formatter.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::grounding::RecentTopicItem;

/// Stopwords skipped by both extraction and echo-chip phrase scoring.
///
/// Same membership as the TypeScript `STOPWORDS` set (which lists duplicates).
static STOPWORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "the",
        "and",
        "but",
        "for",
        "not",
        "you",
        "was",
        "this",
        "that",
        "with",
        "have",
        "your",
        "about",
        "from",
        "they",
        "what",
        "then",
        "them",
        "some",
        "there",
        "their",
        "would",
        "could",
        "should",
        "will",
        "are",
        "were",
        "been",
        "has",
        "had",
        "its",
        "into",
        "just",
        "more",
        "only",
        "other",
        "than",
        "these",
        "those",
        "upon",
        "very",
        "when",
        "where",
        "which",
        "who",
        "why",
        "how",
        "here",
        "now",
        "any",
        "each",
        "few",
        "many",
        "same",
        "such",
        "too",
        "out",
        "off",
        "our",
        "his",
        "her",
        "she",
        "him",
        "itself",
        "ours",
        "yours",
        "hers",
        "themselves",
        "am",
        "is",
        "be",
        "being",
        "having",
        "do",
        "does",
        "did",
        "doing",
        "a",
        "an",
        "if",
        "or",
        "because",
        "as",
        "until",
        "while",
        "of",
        "at",
        "by",
        "against",
        "between",
        "through",
        "during",
        "before",
        "after",
        "above",
        "below",
        "to",
        "up",
        "down",
        "in",
        "on",
        "over",
        "under",
        "again",
        "further",
        "once",
        "all",
        "both",
        "most",
        "no",
        "nor",
        "own",
        "so",
        "s",
        "t",
        "can",
        "don",
        "d",
        "ll",
        "m",
        "o",
        "re",
        "ve",
        "y",
        "ain",
        "aren",
        "couldn",
        "didn",
        "doesn",
        "hadn",
        "hasn",
        "haven",
        "isn",
        "ma",
        "mightn",
        "mustn",
        "needn",
        "shan",
        "shouldn",
        "wasn",
        "weren",
        "won",
        "wouldn",
        "like",
        "going",
        "think",
        "know",
        "want",
        "make",
        "good",
        "well",
        "much",
        "people",
        "time",
        "still",
        "one",
        "get",
        "got",
        "look",
        "see",
        "come",
        "take",
        "say",
        "tell",
        "give",
        "find",
        "use",
        "way",
        "day",
        "thing",
        "back",
        "also",
        "even",
        "really",
        "something",
        "anything",
        "everything",
        "someone",
        "anyone",
        "everyone",
        "somewhere",
        "anywhere",
        "everywhere",
        "little",
        "yes",
        "yeah",
        "okay",
        "right",
        "please",
        "thanks",
        "thank",
        "sorry",
        "hello",
        "hi",
        "hey",
        "gurl",
        "kitty",
        "dude",
        "bro",
        "man",
        "guy",
        "girl",
        "boy",
        "woman",
        "men",
        "women",
        "gonna",
        "wanna",
        "gotta",
        "let",
        "us",
        "me",
        "my",
        "myself",
        "we",
        "ourselves",
        "yourself",
        "yourselves",
        "himself",
        "herself",
    ]
    .into_iter()
    .collect()
});

/// A candidate produced by [`extract_text_topics`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedTopic {
    /// Lowercased, cleaned topic label.
    pub topic: String,
    /// Whether the label is a two-word phrase rather than a single word.
    pub is_bigram: bool,
}

/// Text sources scored by [`score_recent_topics`].
///
/// Each source is kept in the order used by the TypeScript store so distances
/// can be derived from the index exactly as before. Role/metadata filtering is
/// the caller's responsibility; only eligible texts belong here.
#[derive(Debug, Clone, Default)]
pub struct RecentTopicsInput {
    /// User/assistant turn texts, oldest first (`distance = len - 1 - index`).
    pub turns: Vec<String>,
    /// Short-term-memory daily summaries (`distance = 20 + index * 10`).
    pub summaries: Vec<String>,
    /// Echo-chip phrases, newest first (`distance = index * 5`).
    pub echo_chips: Vec<String>,
}

/// Lowercase a phrase and drop everything except letters, numbers and spaces,
/// then collapse whitespace. Rust port of `cleanPhrase`.
pub fn clean_phrase(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    normalized(&text.to_lowercase())
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Extract unigram and bigram candidates from a text. Rust port of
/// `extractTextTopics`: tokens shorter than three characters and stopwords are
/// skipped, and bigrams join two consecutive non-stopword tokens.
pub fn extract_text_topics(text: &str) -> Vec<ExtractedTopic> {
    if text.is_empty() {
        return Vec::new();
    }
    let clean = normalized(&text.to_lowercase());
    let words: Vec<&str> = clean
        .split_whitespace()
        .filter(|word| word.chars().count() >= 3)
        .collect();

    let mut topics = Vec::new();
    for word in &words {
        if !is_stopword(word) {
            topics.push(ExtractedTopic {
                topic: (*word).to_string(),
                is_bigram: false,
            });
        }
    }
    for pair in words.windows(2) {
        if !is_stopword(pair[0]) && !is_stopword(pair[1]) {
            topics.push(ExtractedTopic {
                topic: format!("{} {}", pair[0], pair[1]),
                is_bigram: true,
            });
        }
    }
    topics
}

/// Score the supplied sources and return the ten highest-weight topics.
///
/// Text sources use base weight `1.0` with a `0.5` unigram / `1.5` bigram
/// multiplier; echo chips keep their full phrase at `3.0 * 1.5`. All scores are
/// scaled by `max(0.1, 1 - distance * 0.01)`. Ties keep first-seen order,
/// matching JavaScript's stable `Array#sort`.
pub fn score_recent_topics(input: &RecentTopicsInput) -> Vec<RecentTopicItem> {
    let mut scores = ScoreBoard::default();

    let total_turns = input.turns.len();
    for (index, content) in input.turns.iter().enumerate() {
        let distance = total_turns - 1 - index;
        add_topics(&mut scores, &extract_text_topics(content), 1.0, distance);
    }

    for (index, summary) in input.summaries.iter().enumerate() {
        let distance = 20 + index * 10;
        add_topics(&mut scores, &extract_text_topics(summary), 1.0, distance);
    }

    for (index, chip) in input.echo_chips.iter().enumerate() {
        let phrase = clean_phrase(chip);
        if phrase.is_empty() || is_stopword(&phrase) {
            continue;
        }
        scores.add(&phrase, 3.0 * 1.5 * decay(index * 5));
    }

    let mut topics: Vec<RecentTopicItem> = scores
        .entries
        .into_iter()
        .map(|(topic, weight)| RecentTopicItem { topic, weight })
        .collect();
    topics.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    topics.truncate(10);
    topics
}

/// Replace non-letter/number/space characters with spaces, as the TS regex
/// `[^\p{L}\p{N}\s]+` does.
fn normalized(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect()
}

fn is_stopword(word: &str) -> bool {
    STOPWORDS.contains(word)
}

fn decay(distance: usize) -> f64 {
    (1.0 - distance as f64 * 0.01).max(0.1)
}

fn add_topics(
    scores: &mut ScoreBoard,
    extracted: &[ExtractedTopic],
    base_weight: f64,
    distance: usize,
) {
    let decayed = decay(distance);
    for item in extracted {
        // Bigrams outweigh single words to prioritise multi-word topics.
        let multiplier = if item.is_bigram { 1.5 } else { 0.5 };
        scores.add(&item.topic, base_weight * multiplier * decayed);
    }
}

/// Weighted topics plus a topic -> slot index, preserving first-seen order.
#[derive(Default)]
struct ScoreBoard {
    entries: Vec<(String, f64)>,
    index: HashMap<String, usize>,
}

impl ScoreBoard {
    fn add(&mut self, topic: &str, score: f64) {
        if let Some(&slot) = self.index.get(topic) {
            self.entries[slot].1 += score;
        } else {
            let slot = self.entries.len();
            self.index.insert(topic.to_string(), slot);
            self.entries.push((topic.to_string(), score));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {expected}, got {actual}"
        );
    }

    fn weight(topics: &[RecentTopicItem], topic: &str) -> Option<f64> {
        topics
            .iter()
            .find(|item| item.topic == topic)
            .map(|item| item.weight)
    }

    #[test]
    fn stopword_filtering() {
        let extracted = extract_text_topics("The garden and the roses");
        let labels: Vec<&str> = extracted.iter().map(|item| item.topic.as_str()).collect();
        assert_eq!(labels, ["garden", "roses"]);
        assert!(labels.iter().all(|label| !is_stopword(label)));

        // Echo-chip phrases that are a single stopword are skipped too.
        let scored = score_recent_topics(&RecentTopicsInput {
            echo_chips: vec!["the".into(), "gardening".into()],
            ..Default::default()
        });
        assert_eq!(scored.len(), 1);
        assert_eq!(scored[0].topic, "gardening");
    }

    #[test]
    fn bigram_weighting() {
        // A single turn at distance 0 has decay 1.0: unigrams score 0.5 and
        // the bigram scores 1.5 (three times a unigram).
        let scored = score_recent_topics(&RecentTopicsInput {
            turns: vec!["garden roses".into()],
            ..Default::default()
        });
        close(weight(&scored, "garden").expect("garden missing"), 0.5);
        close(weight(&scored, "roses").expect("roses missing"), 0.5);
        close(
            weight(&scored, "garden roses").expect("bigram missing"),
            1.5,
        );
        assert_eq!(scored.first().expect("no topics").topic, "garden roses");
    }

    #[test]
    fn punctuation_and_stopwords_keep_repeated_bigram_first() {
        // "the" is a stopword and "!" is stripped, so "the blue moon!" still
        // yields the "blue moon" bigram; its repetition outweighs "red sun"
        // despite "red sun" being the most recent (distance-0) turn.
        let scored = score_recent_topics(&RecentTopicsInput {
            turns: vec![
                "blue moon".into(),
                "the blue moon!".into(),
                "red sun".into(),
            ],
            ..Default::default()
        });
        let blue_moon = weight(&scored, "blue moon").expect("blue moon missing");
        let red_sun = weight(&scored, "red sun").expect("red sun missing");
        assert!(
            blue_moon > red_sun,
            "blue moon ({blue_moon}) should outrank red sun ({red_sun})"
        );
        let blue_pos = scored
            .iter()
            .position(|item| item.topic == "blue moon")
            .expect("blue moon missing");
        let red_pos = scored
            .iter()
            .position(|item| item.topic == "red sun")
            .expect("red sun missing");
        assert!(blue_pos < red_pos);
    }

    #[test]
    fn decay_floor_is_point_one() {
        close(decay(90), 0.1);
        close(decay(500), 0.1);
        close(decay(50), 0.5);
        assert!(decay(0) > decay(10));

        // Echo chip 19 sits at distance 19 * 5 = 95, below the floor:
        // 3.0 * 1.5 * 0.1 = 0.45. Earlier empty chips are skipped but still
        // advance the index.
        let mut chips = vec![String::new(); 19];
        chips.push("gardening".into());
        let scored = score_recent_topics(&RecentTopicsInput {
            echo_chips: chips,
            ..Default::default()
        });
        assert_eq!(scored.len(), 1);
        close(scored[0].weight, 0.45);
    }

    #[test]
    fn empty_input() {
        assert_eq!(clean_phrase(""), "");
        assert_eq!(clean_phrase("   "), "");
        assert!(extract_text_topics("").is_empty());
        assert!(extract_text_topics("!! ??").is_empty());
        assert!(score_recent_topics(&RecentTopicsInput::default()).is_empty());
    }

    #[test]
    fn top_ten_cap() {
        let chips: Vec<String> = (0..15).map(|i| format!("phrase{i:02}")).collect();
        let scored = score_recent_topics(&RecentTopicsInput {
            echo_chips: chips,
            ..Default::default()
        });
        assert_eq!(scored.len(), 10);
        assert_eq!(scored[0].topic, "phrase00");
        assert_eq!(scored[9].topic, "phrase09");
        assert!(scored
            .windows(2)
            .all(|pair| pair[0].weight >= pair[1].weight));
    }

    #[test]
    fn duplicate_topic_across_adjacent_buckets_merges_with_summed_decay() {
        // The same bigram appears in all three sources: as the sole (most
        // recent) turn at distance 0 (1.5 * 1.0), as the first summary at
        // distance 20 (1.5 * 0.8), and as the newest echo chip
        // (3.0 * 1.5 * 1.0). ScoreBoard must merge them into one entry.
        let scored = score_recent_topics(&RecentTopicsInput {
            turns: vec!["garden roses".into()],
            summaries: vec!["garden roses".into()],
            echo_chips: vec!["Garden Roses!".into()],
        });
        assert_eq!(
            scored
                .iter()
                .filter(|item| item.topic == "garden roses")
                .count(),
            1
        );
        close(
            weight(&scored, "garden roses").expect("garden roses missing"),
            1.5 + 1.2 + 4.5,
        );
        // Unigrams merge across the two text buckets (0.5 + 0.5 * 0.8) but
        // are not produced by the echo-chip phrase.
        assert_eq!(
            scored.iter().filter(|item| item.topic == "garden").count(),
            1
        );
        close(
            weight(&scored, "garden").expect("garden missing"),
            0.5 + 0.4,
        );
        assert_eq!(scored.first().expect("no topics").topic, "garden roses");
    }
}

#[cfg(test)]
mod tdd_w078_tests {
    use super::*;

    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {expected}, got {actual}"
        );
    }

    fn weight(topics: &[RecentTopicItem], topic: &str) -> Option<f64> {
        topics
            .iter()
            .find(|item| item.topic == topic)
            .map(|item| item.weight)
    }

    fn labels(topics: &[ExtractedTopic]) -> Vec<&str> {
        topics.iter().map(|item| item.topic.as_str()).collect()
    }

    fn entry_weight(board: &ScoreBoard, topic: &str) -> f64 {
        board
            .entries
            .iter()
            .find(|(label, _)| label == topic)
            .map(|(_, value)| *value)
            .unwrap_or_else(|| panic!("{topic} missing from ScoreBoard"))
    }

    #[test]
    fn clean_phrase_strips_punctuation_collapses_space_and_lowercases() {
        assert_eq!(clean_phrase("  Hello,   WORLD! 123 "), "hello world 123");
        assert_eq!(clean_phrase("a-b_c/d\\e"), "a b c d e");
        assert_eq!(clean_phrase("don't stop"), "don t stop");
        assert_eq!(clean_phrase("!!!...garden???"), "garden");
        assert_eq!(clean_phrase("garden\troses\nsun"), "garden roses sun");
        assert_eq!(clean_phrase("   \t\n  "), "");
    }

    #[test]
    fn clean_phrase_preserves_unicode_letters_and_drops_emoji() {
        assert_eq!(clean_phrase("Café Über 你好世界"), "café über 你好世界");
        assert_eq!(clean_phrase("hello 🌸 world 🚀!"), "hello world");
        assert_eq!(clean_phrase("naïve2024 façade"), "naïve2024 façade");
    }

    #[test]
    fn normalized_replaces_only_non_alphanumeric_non_whitespace() {
        assert_eq!(normalized(""), "");
        assert_eq!(normalized("a,b_c!d"), "a b c d");
        assert_eq!(normalized("a\tb\nc d"), "a\tb\nc d");
        assert_eq!(normalized("é!1"), "é 1");
        assert_eq!(normalized("你好a1"), "你好a1");
        assert_eq!(normalized("a🌸b"), "a b");
    }

    #[test]
    fn is_stopword_is_exact_match_on_lowercased_token() {
        assert!(is_stopword("the"));
        assert!(is_stopword("because"));
        assert!(is_stopword("aren"));
        assert!(is_stopword("gurl"));
        assert!(!is_stopword("garden"));
        assert!(!is_stopword(""));
        // Callers lowercase before checking; the raw helper is case-sensitive
        // and matches whole phrases only when the phrase itself is a stopword.
        assert!(!is_stopword("The"));
        assert!(!is_stopword("the garden"));
        assert!(!is_stopword("xyzunknown"));
    }

    #[test]
    fn decay_boundary_and_floor() {
        close(decay(0), 1.0);
        close(decay(10), 0.9);
        close(decay(89), 0.11);
        close(decay(90), 0.1);
        close(decay(91), 0.1);
        close(decay(1000), 0.1);
        for distance in 0..89 {
            assert!(
                decay(distance) > decay(distance + 1),
                "decay should strictly fall before the floor at {distance}"
            );
        }
        for distance in 90..120 {
            close(decay(distance), 0.1);
        }
    }

    #[test]
    fn extract_filters_tokens_shorter_than_three_chars() {
        let extracted = extract_text_topics("a ab abc abcd");
        assert_eq!(labels(&extracted), ["abc", "abcd", "abc abcd"]);
        assert_eq!(
            extracted
                .iter()
                .map(|item| item.is_bigram)
                .collect::<Vec<_>>(),
            [false, false, true]
        );
        // Short tokens are removed before bigram pairing, so neighbours join.
        assert_eq!(
            labels(&extract_text_topics("ab garden roses")),
            ["garden", "roses", "garden roses"]
        );
        assert!(extract_text_topics("a an if to of").is_empty());
    }

    #[test]
    fn extract_counts_unicode_chars_not_bytes_for_min_length() {
        // Two CJK chars are dropped; three are kept.
        assert_eq!(
            labels(&extract_text_topics("你好 世界人")),
            ["世界人"]
        );
        assert_eq!(
            labels(&extract_text_topics("café thé")),
            ["café", "thé", "café thé"]
        );
        // Digits are alphanumeric and count toward token length.
        assert_eq!(
            labels(&extract_text_topics("abc123 def456")),
            ["abc123", "def456", "abc123 def456"]
        );
    }

    #[test]
    fn extract_stopword_breaks_bigram_but_not_surrounding_unigrams() {
        assert_eq!(
            labels(&extract_text_topics("garden the roses")),
            ["garden", "roses"]
        );
        assert_eq!(
            labels(&extract_text_topics("the garden roses")),
            ["garden", "roses", "garden roses"]
        );
        assert_eq!(
            labels(&extract_text_topics("garden roses the")),
            ["garden", "roses", "garden roses"]
        );
        assert_eq!(
            labels(&extract_text_topics("THE Garden AND Roses")),
            ["garden", "roses"]
        );
    }

    #[test]
    fn extract_orders_all_unigrams_before_bigrams_and_keeps_duplicates() {
        let extracted = extract_text_topics("roses garden roses");
        assert_eq!(
            labels(&extracted),
            ["roses", "garden", "roses", "roses garden", "garden roses"]
        );
        assert_eq!(
            extracted
                .iter()
                .map(|item| item.is_bigram)
                .collect::<Vec<_>>(),
            [false, false, false, true, true]
        );
    }

    #[test]
    fn extract_splits_on_punctuation_emoji_hyphen_and_underscore() {
        assert_eq!(
            labels(&extract_text_topics("garden🌸roses")),
            ["garden", "roses", "garden roses"]
        );
        // "well" is a stopword so only the later pairs form bigrams.
        assert_eq!(
            labels(&extract_text_topics("well-known_garden-path")),
            ["known", "garden", "path", "known garden", "garden path"]
        );
    }

    #[test]
    fn whitespace_and_punctuation_only_inputs_yield_no_topics_anywhere() {
        assert!(extract_text_topics("   \t\n").is_empty());
        assert!(extract_text_topics("!!!???,,,").is_empty());
        let scored = score_recent_topics(&RecentTopicsInput {
            turns: vec!["".into(), "   ".into(), "!!!".into()],
            summaries: vec!["\t\n".into()],
            echo_chips: vec!["   ".into(), "!!!".into()],
        });
        assert!(scored.is_empty());
    }

    #[test]
    fn scoreboard_add_merges_duplicates_preserving_first_seen_order() {
        let mut board = ScoreBoard::default();
        board.add("beta", 1.0);
        board.add("alpha", 2.0);
        board.add("beta", 0.5);
        board.add("beta", 0.25);
        assert_eq!(
            board.entries,
            vec![
                ("beta".to_string(), 1.75),
                ("alpha".to_string(), 2.0)
            ]
        );
        assert_eq!(board.index.len(), 2);
    }

    #[test]
    fn add_topics_applies_multiplier_base_weight_and_decay() {
        let mut board = ScoreBoard::default();
        let extracted = extract_text_topics("garden roses");
        // Base 2.0 at distance 10 (decay 0.9): unigrams 0.9, bigram 2.7.
        add_topics(&mut board, &extracted, 2.0, 10);
        close(entry_weight(&board, "garden"), 0.9);
        close(entry_weight(&board, "roses"), 0.9);
        close(entry_weight(&board, "garden roses"), 2.7);

        // Empty extraction is a no-op.
        let before = board.entries.len();
        add_topics(&mut board, &[], 1.0, 0);
        assert_eq!(board.entries.len(), before);

        // Past the decay floor a unigram adds base * 0.5 * 0.1.
        add_topics(
            &mut board,
            &[ExtractedTopic {
                topic: "garden".into(),
                is_bigram: false,
            }],
            1.0,
            500,
        );
        close(entry_weight(&board, "garden"), 0.9 + 0.05);
    }

    #[test]
    fn score_turn_distance_decays_oldest_first() {
        let scored = score_recent_topics(&RecentTopicsInput {
            turns: vec![
                "alphaone".into(),
                "alphatwo".into(),
                "alphathree".into(),
            ],
            ..Default::default()
        });
        // Distances 2, 1, 0 -> decays 0.98, 0.99, 1.0 on the 0.5 unigram.
        close(weight(&scored, "alphaone").expect("alphaone missing"), 0.49);
        close(weight(&scored, "alphatwo").expect("alphatwo missing"), 0.495);
        close(
            weight(&scored, "alphathree").expect("alphathree missing"),
            0.5,
        );
        assert_eq!(scored[0].topic, "alphathree");
        assert_eq!(scored[2].topic, "alphaone");
    }

    #[test]
    fn score_summary_distance_starts_at_twenty_and_steps_by_ten() {
        let scored = score_recent_topics(&RecentTopicsInput {
            summaries: vec!["alphaone".into(), "alphatwo".into()],
            ..Default::default()
        });
        // Distances 20 and 30 -> decays 0.8 and 0.7 on the 0.5 unigram.
        close(weight(&scored, "alphaone").expect("alphaone missing"), 0.4);
        close(weight(&scored, "alphatwo").expect("alphatwo missing"), 0.35);
        assert_eq!(scored[0].topic, "alphaone");
    }

    #[test]
    fn score_echo_chip_phrase_cleaning_and_whole_phrase_stopword_rule() {
        let scored = score_recent_topics(&RecentTopicsInput {
            echo_chips: vec![
                "  Garden,   ROSES!  ".into(),
                "the".into(),
                "the garden".into(),
                "!!!".into(),
                "   ".into(),
            ],
            ..Default::default()
        });
        // Only exact whole-phrase stopwords (and empties) are skipped, so the
        // two-word "the garden" chip survives at index 2 (decay 0.9).
        assert_eq!(scored.len(), 2);
        close(
            weight(&scored, "garden roses").expect("garden roses missing"),
            4.5,
        );
        close(
            weight(&scored, "the garden").expect("the garden missing"),
            4.5 * 0.9,
        );
        assert_eq!(scored[0].topic, "garden roses");
    }

    #[test]
    fn score_skipped_echo_chip_still_advances_its_index() {
        let scored = score_recent_topics(&RecentTopicsInput {
            echo_chips: vec!["the".into(), "gardening".into()],
            ..Default::default()
        });
        assert_eq!(scored.len(), 1);
        // Index 1 -> distance 5 -> decay 0.95 -> 4.5 * 0.95.
        close(scored[0].weight, 4.275);
    }

    #[test]
    fn score_duplicate_echo_chips_aggregate_with_per_index_decay() {
        let scored = score_recent_topics(&RecentTopicsInput {
            echo_chips: vec![
                "gardening".into(),
                "Gardening!".into(),
                "gardening".into(),
            ],
            ..Default::default()
        });
        assert_eq!(
            scored.iter().filter(|item| item.topic == "gardening").count(),
            1
        );
        // 4.5 * (1.0 + 0.95 + 0.9).
        close(scored[0].weight, 4.5 * 2.85);
    }

    #[test]
    fn score_duplicate_tokens_within_one_turn_aggregate() {
        let scored = score_recent_topics(&RecentTopicsInput {
            turns: vec!["garden garden garden".into()],
            ..Default::default()
        });
        assert_eq!(scored.len(), 2);
        close(weight(&scored, "garden").expect("garden missing"), 1.5);
        close(
            weight(&scored, "garden garden").expect("bigram missing"),
            3.0,
        );
        assert_eq!(scored[0].topic, "garden garden");
    }

    #[test]
    fn score_ties_keep_first_seen_order_stably() {
        let scored = score_recent_topics(&RecentTopicsInput {
            turns: vec!["garden roses lilies tulips".into()],
            ..Default::default()
        });
        let topics: Vec<&str> = scored.iter().map(|item| item.topic.as_str()).collect();
        assert_eq!(
            topics,
            [
                // All bigrams tie at 1.5, all unigrams tie at 0.5; each
                // group keeps its first-seen (extraction) order.
                "garden roses",
                "roses lilies",
                "lilies tulips",
                "garden",
                "roses",
                "lilies",
                "tulips",
            ]
        );
    }

    #[test]
    fn score_cap_of_ten_drops_lowest_and_bigrams_fill_it_from_one_turn() {
        let turn = (0..12)
            .map(|i| format!("topic{i:02}"))
            .collect::<Vec<_>>()
            .join(" ");
        let scored = score_recent_topics(&RecentTopicsInput {
            turns: vec![turn],
            ..Default::default()
        });
        assert_eq!(scored.len(), 10);
        // Eleven tied bigrams at 1.5 outrank every 0.5 unigram, so the cap
        // keeps the first ten bigrams in first-seen order.
        assert_eq!(scored[0].topic, "topic00 topic01");
        assert_eq!(scored[9].topic, "topic09 topic10");
        assert!(scored
            .iter()
            .all(|item| item.topic.contains(' ') && (item.weight - 1.5).abs() < 1e-9));
    }

    #[test]
    fn score_relative_ordering_echo_above_merged_bigram_above_unigram() {
        let scored = score_recent_topics(&RecentTopicsInput {
            turns: vec!["garden roses".into()],
            summaries: vec!["garden roses".into()],
            echo_chips: vec!["wildflowers".into()],
        });
        assert_eq!(scored[0].topic, "wildflowers");
        close(scored[0].weight, 4.5);
        assert_eq!(scored[1].topic, "garden roses");
        close(scored[1].weight, 2.7);
        close(weight(&scored, "garden").expect("garden missing"), 0.9);
        assert!(scored
            .windows(2)
            .all(|pair| pair[0].weight >= pair[1].weight));

        // The same text scores strictly lower from decayed sources alone.
        let turn_only = score_recent_topics(&RecentTopicsInput {
            turns: vec!["garden roses".into()],
            ..Default::default()
        });
        let summary_only = score_recent_topics(&RecentTopicsInput {
            summaries: vec!["garden roses".into()],
            ..Default::default()
        });
        let turn_bigram = weight(&turn_only, "garden roses").expect("turn bigram missing");
        let summary_bigram =
            weight(&summary_only, "garden roses").expect("summary bigram missing");
        assert!(turn_bigram > summary_bigram);
        close(turn_bigram, 1.5);
        close(summary_bigram, 1.2);
    }
}
