// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `anima-core::recent_topics` public
//! exports: `clean_phrase`, `extract_text_topics`, `score_recent_topics`,
//! `ExtractedTopic`, `RecentTopicsInput`, and `RecentTopicItem`.

use anima_core::grounding::RecentTopicItem;
use anima_core::recent_topics::RecentTopicsInput;
use anima_core::recent_topics::{clean_phrase, extract_text_topics, score_recent_topics};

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
fn empty_input_returns_nothing_across_all_sources() {
    // clean_phrase on empty / whitespace-only text.
    assert_eq!(clean_phrase(""), "");
    assert_eq!(clean_phrase("   "), "");
    assert_eq!(clean_phrase("\t\n  "), "");

    // Extraction on empty / punctuation-only text yields no candidates.
    assert!(extract_text_topics("").is_empty());
    assert!(extract_text_topics("!! ?? ,,,").is_empty());
    assert!(extract_text_topics("   \t\n").is_empty());

    // Scoring an entirely empty input yields no topics.
    assert!(score_recent_topics(&RecentTopicsInput::default()).is_empty());

    // Scoring with only empty / whitespace sources yields nothing.
    let scored = score_recent_topics(&RecentTopicsInput {
        turns: vec!["".into(), "   ".into()],
        summaries: vec!["\t\n".into()],
        echo_chips: vec!["   ".into()],
    });
    assert!(scored.is_empty());
}

#[test]
fn extraction_filters_short_tokens_stopwords_and_punctuation() {
    // Tokens shorter than three characters are dropped before bigram pairing,
    // so neighbours join across the gap.
    let extracted = extract_text_topics("a ab abc abcd");
    assert_eq!(
        extracted
            .iter()
            .map(|t| t.topic.as_str())
            .collect::<Vec<_>>(),
        ["abc", "abcd", "abc abcd"]
    );
    assert_eq!(
        extracted.iter().map(|t| t.is_bigram).collect::<Vec<_>>(),
        [false, false, true]
    );

    // Stopwords break bigrams but survive as nothing themselves.
    assert_eq!(
        extract_text_topics("garden the roses")
            .iter()
            .map(|t| t.topic.as_str())
            .collect::<Vec<_>>(),
        ["garden", "roses"]
    );
    assert_eq!(
        extract_text_topics("the garden roses")
            .iter()
            .map(|t| t.topic.as_str())
            .collect::<Vec<_>>(),
        ["garden", "roses", "garden roses"]
    );

    // Punctuation / emoji / hyphen / underscore are replaced by spaces.
    assert_eq!(
        extract_text_topics("garden🌸roses")
            .iter()
            .map(|t| t.topic.as_str())
            .collect::<Vec<_>>(),
        ["garden", "roses", "garden roses"]
    );
    assert_eq!(
        extract_text_topics("well-known_garden-path")
            .iter()
            .map(|t| t.topic.as_str())
            .collect::<Vec<_>>(),
        ["known", "garden", "path", "known garden", "garden path"]
    );

    // Uppercase is lowercased; stopwords are matched case-insensitively.
    assert_eq!(
        extract_text_topics("THE Garden AND Roses")
            .iter()
            .map(|t| t.topic.as_str())
            .collect::<Vec<_>>(),
        ["garden", "roses"]
    );
}

#[test]
fn scoring_applies_multipliers_decay_and_first_seen_tie_order() {
    let scored = score_recent_topics(&RecentTopicsInput {
        turns: vec!["garden roses lilies tulips".into()],
        ..Default::default()
    });

    // Distance 0 -> decay 1.0: unigrams score 0.5, bigrams score 1.5.
    close(weight(&scored, "garden").expect("garden missing"), 0.5);
    close(weight(&scored, "roses").expect("roses missing"), 0.5);
    close(
        weight(&scored, "garden roses").expect("bigram missing"),
        1.5,
    );

    // Stable sort: all bigrams tie at 1.5 then all unigrams tie at 0.5,
    // each group keeps first-seen extraction order.
    let topics: Vec<&str> = scored.iter().map(|item| item.topic.as_str()).collect();
    assert_eq!(
        topics,
        [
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
fn top_ten_cap_drops_lowest_topics() {
    // Twelve distinct unigram tokens produce eleven bigrams (all tie at 1.5)
    // plus twelve unigrams (all tie at 0.5) in a single turn at distance 0.
    let turn = (0..12)
        .map(|i| format!("topic{i:02}"))
        .collect::<Vec<_>>()
        .join(" ");
    let scored = score_recent_topics(&RecentTopicsInput {
        turns: vec![turn],
        ..Default::default()
    });
    assert_eq!(scored.len(), 10);
    assert_eq!(scored[0].topic, "topic00 topic01");
    assert_eq!(scored[9].topic, "topic09 topic10");
    assert!(scored.iter().all(|item| item.topic.contains(' ')));
    assert!(scored
        .windows(2)
        .all(|pair| pair[0].weight >= pair[1].weight));
}

#[test]
fn echo_chip_index_decay_floor_and_skip_advance_index() {
    // Echo chips are newest first: index 0 -> distance 0, index 1 -> distance 5.
    // 3.0 * 1.5 * decay(0) = 4.5; 4.5 * decay(5) = 4.5 * 0.95 = 4.275.
    let scored = score_recent_topics(&RecentTopicsInput {
        echo_chips: vec!["gardening".into(), "farming".into()],
        ..Default::default()
    });
    close(
        weight(&scored, "gardening").expect("gardening missing"),
        4.5,
    );
    close(weight(&scored, "farming").expect("farming missing"), 4.275);
    assert_eq!(scored[0].topic, "gardening");
    assert_eq!(scored[1].topic, "farming");

    // A skipped echo chip (whole-phrase stopword / empty) still advances the
    // index, shifting subsequent chips' distances.
    let scored = score_recent_topics(&RecentTopicsInput {
        echo_chips: vec!["the".into(), "gardening".into()],
        ..Default::default()
    });
    assert_eq!(scored.len(), 1);
    close(scored[0].weight, 4.5 * 0.95);

    // Decay floor: index 19 -> distance 95 -> floor 0.1 -> 4.5 * 0.1 = 0.45.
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
fn duplicate_topics_merge_across_sources_with_summed_decay() {
    // Same bigram in all three sources: turn at distance 0 (1.5), summary at
    // distance 20 (1.5 * 0.8 = 1.2), echo chip at index 0 (4.5). Merges to 7.2.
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
    // Unigrams merge across turn and summary buckets (0.5 + 0.5 * 0.8 = 0.9);
    // echo chips do not produce unigrams.
    close(
        weight(&scored, "garden").expect("garden missing"),
        0.5 + 0.4,
    );
    assert_eq!(
        scored.iter().filter(|item| item.topic == "garden").count(),
        1
    );
    assert_eq!(scored.first().expect("no topics").topic, "garden roses");
}
