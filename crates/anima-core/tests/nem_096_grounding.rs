//! Deterministic edge-case tests for `grounding`.
//! Covers: empty grounding sources, character/universe scope isolation,
//! echo-chips opt-in gating, and token-budget truncation (per-block + total).

use anima_core::grounding::{
    assemble, budget_grounding_messages, build_grounding_messages, format_semantic_memories_block,
    GroundingBlock, GroundingBudget, RecentTopicItem, SemanticMemoryItem,
};

fn kg_claim(subject: &str, predicate: &str, object: &str) -> SemanticMemoryItem {
    SemanticMemoryItem {
        is_kg_claim: true,
        subject: Some(subject.into()),
        predicate: Some(predicate.into()),
        object: Some(object.into()),
        ..SemanticMemoryItem::default()
    }
}

fn episodic(kind: &str, title: &str, content: &str) -> SemanticMemoryItem {
    SemanticMemoryItem {
        kind: Some(kind.into()),
        title: Some(title.into()),
        content: content.into(),
        ..SemanticMemoryItem::default()
    }
}

#[test]
fn empty_grounding_sources_yield_empty_output() {
    // No blocks at all.
    assert_eq!(assemble(&[], GroundingBudget::default()), "");
    assert_eq!(assemble(Vec::<GroundingBlock>::new(), 7000usize), "");

    // Opt-in blocks with no payload still render only their shell; nothing
    // leaks from an absent source.
    assert_eq!(
        assemble(
            &[GroundingBlock::SemanticMemories { memories: vec![] }],
            GroundingBudget::default()
        ),
        "[GROUNDED LONG-TERM MEMORIES]\nThe following long-term memory records from your history were retrieved based on the user's latest query. Use these memories to inform your response and maintain context continuity. Keep references to them natural and contextual:\n---\n"
    );
    assert_eq!(
        assemble(&[GroundingBlock::RecentTopics { topics: vec![] }], GroundingBudget::default()),
        "[RECENT TOPICS]\nYou have the following topics and conceptual threads active in your recent memory. Use them to maintain awareness of what has been discussed lately:\n---\n"
    );
    // Intrusion with empty text is the identity.
    assert_eq!(
        format_semantic_memories_block(&[]),
        "[GROUNDED LONG-TERM MEMORIES]\nThe following long-term memory records from your history were retrieved based on the user's latest query. Use these memories to inform your response and maintain context continuity. Keep references to them natural and contextual:\n---\n"
    );
    assert_eq!(build_grounding_messages(&[]), Vec::<String>::new());
}

#[test]
fn character_universe_scope_isolation_keeps_sections_separate() {
    // Universe facts (KG claims) and character memory (episodic/dialogue)
    // must render in separate sections, KG first, with no cross-leakage.
    let blocks = vec![GroundingBlock::SemanticMemories {
        memories: vec![
            kg_claim("Ada", "likes", "tea"),
            episodic("user_turn", "Yesterday", "We planted roses"),
            kg_claim("Ada", "dislikes", "coffee"),
            episodic("assistant_turn", "Reply", "Indeed we did"),
        ],
    }];
    let out = assemble(&blocks, GroundingBudget::default());

    let kg_at = out.find("[CONFIRMED KNOWLEDGE GRAPH FACTS]").unwrap();
    let verbatim_at = out.find("[VERBATIM DIALOGUE MEMORIES]").unwrap();
    assert!(
        kg_at < verbatim_at,
        "KG section must precede dialogue: {out}"
    );

    // KG facts stay in the KG section.
    assert!(out.contains("• Ada ➔ likes ➔ tea"));
    assert!(out.contains("• Ada ➔ dislikes ➔ coffee"));
    // Dialogue stays in the verbatim section.
    assert!(out.contains("[USER_TURN] Yesterday\nWe planted roses"));
    assert!(out.contains("[ASSISTANT_TURN] Reply\nIndeed we did"));
    // No KG marker bleeds into dialogue and vice versa.
    let dialogue_slice = &out[verbatim_at..];
    assert!(
        !dialogue_slice.contains("➔"),
        "no KG triple in dialogue: {out}"
    );
    let kg_slice = &out[..verbatim_at];
    assert!(
        !kg_slice.contains("[USER_TURN]"),
        "no dialogue in KG section: {out}"
    );
    assert_eq!(out.matches("[CONFIRMED KNOWLEDGE GRAPH FACTS]").count(), 1);
    assert_eq!(out.matches("[VERBATIM DIALOGUE MEMORIES]").count(), 1);
}

#[test]
fn echo_chips_opt_in_gating_by_kg_claim_flag() {
    // Only items opted in as KG claims (is_kg_claim or kind == "kg_claim")
    // appear under the KG facts header; everything else is episodic.
    let out = format_semantic_memories_block(&[
        SemanticMemoryItem {
            is_kg_claim: false,
            kind: Some("note".into()),
            content: "plain note".into(),
            ..SemanticMemoryItem::default()
        },
        kg_claim("Ada", "owns", "cat"),
        SemanticMemoryItem {
            kind: Some("kg_claim".into()),
            content: "kind-claim-body".into(),
            ..SemanticMemoryItem::default()
        },
        episodic("journal", "Rain", "Rain fell"),
    ]);

    assert!(out.contains("[CONFIRMED KNOWLEDGE GRAPH FACTS]"));
    assert!(out.contains("• Ada ➔ owns ➔ cat"));
    assert!(out.contains("• kind-claim-body"));
    // Plain note and journal are episodic, not KG facts.
    assert!(!out[..out.find("[CONFIRMED KNOWLEDGE GRAPH FACTS]").unwrap()].contains("plain note"));
    assert!(out.contains("[EPISODIC & JOURNAL MEMORIES]\n[NOTE] Memory\nplain note"));
    assert!(out.contains("[JOURNAL] Rain\nRain fell"));
    // Incomplete triple (empty predicate) falls back to content, not a triple.
    let partial = format_semantic_memories_block(&[SemanticMemoryItem {
        is_kg_claim: true,
        subject: Some("Ada".into()),
        predicate: Some(String::new()),
        object: Some("tea".into()),
        content: "partial-body".into(),
        ..SemanticMemoryItem::default()
    }]);
    assert!(partial.contains("• partial-body"));
    assert!(!partial.contains("➔"));
}

#[test]
fn token_budget_truncation_per_block_and_total_boundaries() {
    // Per-block cap: block longer than the cap is truncated with the block
    // marker; exactly at the cap is left whole.
    let exact = assemble(
        &[GroundingBlock::ShortTermMemory {
            context: "é".repeat(11),
        }],
        GroundingBudget {
            max_total_chars: 7000,
            max_per_block_chars: 11,
        },
    );
    assert_eq!(exact, "é".repeat(11));

    let over = assemble(
        &[GroundingBlock::ShortTermMemory {
            context: "é".repeat(100),
        }],
        GroundingBudget {
            max_total_chars: 7000,
            max_per_block_chars: 10,
        },
    );
    assert!(over.starts_with(&"é".repeat(10)));
    assert!(over.contains("\n[...truncated to fit budget]"));
    assert!(!over.starts_with(&"é".repeat(11)));

    // Total budget: 200 cannot fit the total marker, block dropped entirely.
    assert_eq!(
        assemble(
            &[GroundingBlock::ShortTermMemory {
                context: "x".repeat(500),
            }],
            200usize,
        ),
        ""
    );
    // 201 fits exactly with the total marker.
    let at_201 = assemble(
        &[GroundingBlock::ShortTermMemory {
            context: "x".repeat(500),
        }],
        201usize,
    );
    assert_eq!(at_201.chars().count(), 201);
    assert!(at_201.ends_with("\n[...truncated to fit total budget]"));
    let kept = at_201.chars().take_while(|c| *c == 'x').count();
    assert_eq!(
        kept + "\n[...truncated to fit total budget]".chars().count(),
        201
    );
    // Zero total drops everything.
    assert_eq!(
        assemble(
            &[GroundingBlock::ShortTermMemory {
                context: "abc".into(),
            }],
            0usize,
        ),
        ""
    );
}

#[test]
fn token_budget_priority_and_exhaustion_drop_later_blocks() {
    // First block keeps priority and fills the budget; the second block is
    // dropped once remaining is exhausted.
    let out = assemble(
        &[
            GroundingBlock::ShortTermMemory {
                context: "a".repeat(10),
            },
            GroundingBlock::ShortTermMemory {
                context: "b".repeat(1000),
            },
        ],
        GroundingBudget {
            max_total_chars: 300,
            max_per_block_chars: 7000,
        },
    );
    assert_eq!(out.chars().count(), 300);
    assert!(out.starts_with(&"a".repeat(10)));
    assert!(out.ends_with("\n[...truncated to fit total budget]"));

    // Direct budget_grounding_messages: budget 3 fits "a" + join, drops "b".
    assert_eq!(
        budget_grounding_messages(&["a".into(), "b".into()], 3, 7000),
        vec!["a".to_string()]
    );
    // Budget 4 fits both 1-char blocks plus their join.
    assert_eq!(
        budget_grounding_messages(&["a".into(), "b".into()], 4, 7000),
        vec!["a".to_string(), "b".to_string()]
    );
    // Empty input is empty regardless of budget.
    assert!(budget_grounding_messages(&[], 0, 0).is_empty());
    assert!(budget_grounding_messages(&[], 7000, 2500).is_empty());
}

#[test]
fn block_type_isolation_and_insertion_order() {
    // Different block types render their own headers and keep insertion
    // order; no block type leaks into another.
    let blocks = vec![
        GroundingBlock::Vlm {
            analysis: "a cat".into(),
        },
        GroundingBlock::Environmental {
            sensor_payload: "temp=20".into(),
        },
        GroundingBlock::ShortTermMemory {
            context: "stmm continuity".into(),
        },
        GroundingBlock::LifetimeMemory {
            context: "lifetime artifact".into(),
        },
        GroundingBlock::DirectorScratchpad {
            scratchpad: "scene state".into(),
        },
        GroundingBlock::RecentTopics {
            topics: vec![RecentTopicItem {
                topic: "gardening".into(),
                weight: 0.5,
            }],
        },
        GroundingBlock::Intrusion {
            text: "[DATING SIM CLIMAX RESOLUTION]\nclimax".into(),
        },
    ];
    let out = assemble(&blocks, GroundingBudget::default());

    assert!(out.starts_with("[IMAGE ANALYSIS]"));
    assert!(out.find("[IMAGE ANALYSIS]").unwrap() < out.find("[ENVIRONMENTAL AWARENESS]").unwrap());
    assert!(out.find("[ENVIRONMENTAL AWARENESS]").unwrap() < out.find("stmm continuity").unwrap());
    assert!(out.find("stmm continuity").unwrap() < out.find("lifetime artifact").unwrap());
    assert!(out.find("lifetime artifact").unwrap() < out.find("[VISUAL STATE BOARD]").unwrap());
    assert!(out.find("[VISUAL STATE BOARD]").unwrap() < out.find("[RECENT TOPICS]").unwrap());
    assert!(
        out.find("[RECENT TOPICS]").unwrap() < out.find("[DATING SIM CLIMAX RESOLUTION]").unwrap()
    );

    // Each block type renders exactly its own payload, verbatim where applicable.
    assert!(out.contains("a cat"));
    assert!(out.contains("temp=20"));
    assert!(out.contains("stmm continuity"));
    assert!(out.contains("lifetime artifact"));
    assert!(out.contains("scene state"));
    assert!(out.contains("gardening (weight: 0.50)"));
    assert!(out.contains("[DATING SIM CLIMAX RESOLUTION]\nclimax"));
}
