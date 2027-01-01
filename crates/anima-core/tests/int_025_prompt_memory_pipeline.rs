// SPDX-License-Identifier: MIT
//! Deterministic cross-module integration tests for `anima_core`'s prompt
//! builder combined with memory retrieval, STMM, echo chips, grounding,
//! and history winnow compaction.
//!
//! Exercises only public exports across `prompt`, `grounding`, `memory`,
//! `memory::retrieval`, `compaction`, `recent_topics`, `settings`, and
//! `anima-store` types.

use anima_core::compaction::WINNOW_TARGET_BUDGET_RATIO;
use anima_core::grounding::{
    assemble, GroundingBlock, GroundingBudget, RecentTopicItem, SemanticMemoryItem,
};
use anima_core::memory::embedding::{Embedder, EmbeddingError};
use anima_core::memory::retrieval::MemoryRetrieval;
use anima_core::memory::{
    EchoChip, EchoService, JournalKind, ShortTermMemoryConfig, ShortTermMemoryService,
    TextJournalService,
};
use anima_core::prompt::PromptBuilder;
use anima_core::recent_topics::{score_recent_topics, RecentTopicsInput};
use anima_core::settings::UserProfileSettings;
use anima_store::{Database, JournalScope, StoredSummary};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tempfile::tempdir;

fn test_db(name: &str) -> (tempfile::TempDir, Database) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join(format!("{name}.sqlite"))).expect("open db");
    (dir, db)
}

/// Fixed embedder returning the same vector for every input text.
struct FixedEmbedder(Vec<f32>);

#[async_trait]
impl Embedder for FixedEmbedder {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        Ok(texts.iter().map(|_| self.0.clone()).collect())
    }
}

/// Failing embedder — forces the lexical-only degradation path.
struct FailingEmbedder;

#[async_trait]
impl Embedder for FailingEmbedder {
    async fn embed(&self, _: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        Err(EmbeddingError::Empty)
    }
}

/// Index a journal entry with an embedding so retrieval can find it.
fn index_journal_entry(
    db: &Database,
    content: &str,
    vector: Vec<f32>,
    character: Option<&str>,
    universe: Option<&str>,
) -> String {
    let scope = JournalScope {
        character_id: character.map(str::to_string),
        universe_id: universe.map(str::to_string),
    };
    let service = TextJournalService::new(db.clone());
    service
        .append_with_embedding_scoped(JournalKind::Note, content, vector, &scope)
        .unwrap()
}

#[test]
fn persona_with_user_profile_opt_in_section() {
    // No profile → persona byte-identical.
    let persona = PromptBuilder::new("You are a helpful assistant.".to_string()).build();
    assert_eq!(persona, "You are a helpful assistant.");

    // All-empty profile → no [User Profile] section added.
    let empty = UserProfileSettings {
        name: String::new(),
        description: String::new(),
        prompt: String::new(),
        voice_profile_id: String::new(),
    };
    let out = PromptBuilder::new("You are a helpful assistant.".to_string())
        .user_profile(Some(&empty))
        .build();
    assert_eq!(out, "You are a helpful assistant.");

    // Name only → [User Profile] section added after the persona.
    let named = UserProfileSettings {
        name: "Alex".to_string(),
        ..UserProfileSettings::default()
    };
    let out = PromptBuilder::new("You are a helpful assistant.".to_string())
        .user_profile(Some(&named))
        .build();
    assert!(out.contains("[User Profile]"));
    assert!(out.contains("Name: Alex"));
    assert!(out.contains("You are a helpful assistant."));
    let persona_idx = out.find("You are a helpful assistant.").unwrap();
    let profile_idx = out.find("[User Profile]").unwrap();
    assert!(
        persona_idx < profile_idx,
        "persona must precede profile section"
    );
}

#[test]
fn grounding_blocks_assemble_in_insertion_order() {
    let stmm = GroundingBlock::ShortTermMemory {
        context: "STMM continuity block".to_string(),
    };
    let semantic = GroundingBlock::SemanticMemories {
        memories: vec![SemanticMemoryItem {
            content: "retrieved fact about miso".to_string(),
            ..SemanticMemoryItem::default()
        }],
    };
    let topics = GroundingBlock::RecentTopics {
        topics: vec![RecentTopicItem {
            topic: "cooking".to_string(),
            weight: 1.0,
        }],
    };

    let assembled = assemble(vec![stmm, semantic, topics], 10000usize);

    let stmm_idx = assembled.find("STMM continuity block").unwrap();
    let semantic_idx = assembled.find("retrieved fact about miso").unwrap();
    let topics_idx = assembled.find("[RECENT TOPICS]").unwrap();
    assert!(stmm_idx < semantic_idx, "STMM before semantic memories");
    assert!(
        semantic_idx < topics_idx,
        "semantic memories before recent topics"
    );
}

#[test]
fn grounding_budget_truncates_per_block_and_total() {
    let long_block = GroundingBlock::ShortTermMemory {
        context: "x".repeat(5000),
    };
    let short_block = GroundingBlock::ShortTermMemory {
        context: "short".to_string(),
    };

    let assembled = assemble(
        vec![long_block, short_block],
        GroundingBudget {
            max_total_chars: 100,
            max_per_block_chars: 50,
        },
    );

    // Total length must respect the character budget.
    assert!(
        assembled.len() <= 100,
        "assembled length: {}",
        assembled.len()
    );
    // Per-block truncation marker present for the over-long block.
    assert!(assembled.contains("[...truncated to fit budget]"));
    // The short block still survives.
    assert!(assembled.contains("short"));
}

#[tokio::test]
async fn retrieval_hits_feed_semantic_memories_grounding_block() {
    let (_dir, db) = test_db("retrieval_semantic");

    // Index two journal entries with distinct vectors.
    index_journal_entry(&db, "the user loves miso soup", vec![1.0, 0.0], None, None);
    index_journal_entry(
        &db,
        "weekly hiking trip planned",
        vec![0.0, 1.0],
        None,
        None,
    );

    let retrieval = MemoryRetrieval::new(db, Arc::new(FixedEmbedder(vec![1.0, 0.0])));
    let hits = retrieval.search("miso", None, 10).await.unwrap();

    assert!(!hits.is_empty(), "expected at least one retrieval hit");
    // The miso entry shares the query vector direction → top semantic match.
    assert_eq!(hits[0].kind, "journal");
    assert!(hits[0].content.contains("miso"));

    // Map hits into grounding items and format as a grounding block.
    let memories: Vec<SemanticMemoryItem> = hits
        .into_iter()
        .map(|h| SemanticMemoryItem {
            kind: Some(h.kind.clone()),
            title: Some("Memory".to_string()),
            content: h.content,
            id: Some(h.source_id),
            ..SemanticMemoryItem::default()
        })
        .collect();
    let block = GroundingBlock::SemanticMemories { memories };
    let assembled = assemble(vec![block], 10000usize);
    assert!(assembled.contains("[GROUNDED LONG-TERM MEMORIES]"));
    assert!(assembled.contains("miso soup"));
}

#[tokio::test]
async fn retrieval_embedding_failure_degrades_to_lexical_only() {
    let (_dir, db) = test_db("retrieval_lexical");
    index_journal_entry(&db, "garden herbs", vec![1.0, 0.0], None, None);

    let retrieval = MemoryRetrieval::new(db, Arc::new(FailingEmbedder));
    let hits = retrieval.search("garden", None, 5).await.unwrap();
    assert_eq!(hits.len(), 1);
    // Lexical-only: {garden} vs {garden, herbs} = 1/2.
    assert!(
        (hits[0].score - 0.5).abs() < 1e-6,
        "score was {}",
        hits[0].score
    );
}

#[test]
fn echo_chips_scoped_by_character_and_feed_topics() {
    let (_dir, db) = test_db("echo_chips");
    let echoes = EchoService::new(db.clone());

    echoes
        .upsert(&EchoChip {
            id: "chip-1".to_string(),
            character_id: "char-a".to_string(),
            chip_json: "{\"phrase\": \"loves tea\"}".to_string(),
            universe_id: None,
            created_at: 0,
        })
        .unwrap();
    echoes
        .upsert(&EchoChip {
            id: "chip-2".to_string(),
            character_id: "char-b".to_string(),
            chip_json: "{\"phrase\": \"prefers coffee\"}".to_string(),
            universe_id: None,
            created_at: 0,
        })
        .unwrap();

    // Character-scoped listing.
    let a_chips = echoes.list("char-a").unwrap();
    assert_eq!(a_chips.len(), 1);
    assert_eq!(a_chips[0].chip_json, "{\"phrase\": \"loves tea\"}");
    assert!(echoes
        .list("char-a")
        .unwrap()
        .iter()
        .all(|c| c.character_id == "char-a"));

    let b_chips = echoes.list("char-b").unwrap();
    assert_eq!(b_chips.len(), 1);
    assert_eq!(b_chips[0].chip_json, "{\"phrase\": \"prefers coffee\"}");

    // Echo-chip phrases feed recent-topics scoring.
    let input = RecentTopicsInput {
        turns: Vec::new(),
        summaries: Vec::new(),
        echo_chips: vec!["loves tea".to_string(), "prefers coffee".to_string()],
    };
    let topics = score_recent_topics(&input);
    assert!(!topics.is_empty());
    assert!(topics.iter().any(|t| t.topic == "loves tea"));
    assert!(topics.iter().any(|t| t.topic == "prefers coffee"));
}

#[test]
fn stmm_daily_context_respects_token_budget_compaction() {
    let (_dir, db) = test_db("stmm_compaction");
    let svc = ShortTermMemoryService::with_shared_providers(
        db.clone(),
        Arc::new(Mutex::new(HashMap::new())),
        ShortTermMemoryConfig {
            token_budget_per_day: 5,
            ..ShortTermMemoryConfig::default()
        },
    );

    // Bulky summary whose block cost exceeds the tiny per-day budget.
    let bulky = StoredSummary {
        id: "sum-bulky".to_string(),
        day: "2026-01-01".to_string(),
        content: "one two three four five six seven eight nine ten eleven twelve".to_string(),
        source_session_ids: Vec::new(),
        token_estimate: 1,
        created_at: 1,
        character_id: None,
        universe_id: None,
    };
    let ctx = svc.build_context_from_day_rows(&["2026-01-01".to_string()], &[vec![bulky]]);
    assert_eq!(ctx, "", "over-budget block must be compacted away");

    // Small summary fits within the budget.
    let small = StoredSummary {
        id: "sum-small".to_string(),
        day: "2026-01-01".to_string(),
        content: "hello".to_string(),
        source_session_ids: Vec::new(),
        token_estimate: 1,
        created_at: 1,
        character_id: None,
        universe_id: None,
    };
    let ctx = svc.build_context_from_day_rows(&["2026-01-01".to_string()], &[vec![small]]);
    assert!(ctx.contains("[PAST CONTINUITY / DAILY SUMMARIES]"));
    assert!(ctx.contains("hello"));
}

#[tokio::test]
async fn journal_hits_surface_in_grounding_block() {
    let (_dir, db) = test_db("journal_grounding");
    let journal = TextJournalService::new(db.clone());

    journal
        .append(
            JournalKind::Dream,
            "dream gate: the user found a silver key",
        )
        .unwrap();
    journal
        .append(JournalKind::Milestone, "milestone: reached the tower")
        .unwrap();
    index_journal_entry(
        &db,
        "the user found a silver key in the dream",
        vec![1.0, 0.0],
        None,
        None,
    );

    let retrieval = MemoryRetrieval::new(db, Arc::new(FixedEmbedder(vec![1.0, 0.0])));
    let hits = retrieval.search("key", None, 10).await.unwrap();
    assert!(!hits.is_empty());
    assert!(hits.iter().any(|h| h.content.contains("key")));

    // Surface journal hits as a lifetime-memory grounding block.
    let context: String = hits
        .iter()
        .map(|h| h.content.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let block = GroundingBlock::LifetimeMemory { context };
    let assembled = assemble(vec![block], 10000usize);
    assert!(assembled.contains("silver key"));
}

#[test]
fn winnow_target_budget_ratio_is_seventy_five_percent() {
    assert!((WINNOW_TARGET_BUDGET_RATIO - 0.75).abs() < 1e-9);
    // cap_prompt_history winnows to threshold * 0.75 when history exceeds the
    // HISTORY_PROMPT_TOKEN_THRESHOLD.
    let threshold: usize = 12_000;
    assert_eq!(
        (threshold as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize,
        9_000
    );
    // The published target shrinks, and never exceeds, any over-threshold
    // history budget; the winnowed request keeps less than the threshold.
    for budget in [12_001usize, 20_000, 128_000] {
        let target = (budget as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize;
        assert!(
            target < budget,
            "target {target} must shrink budget {budget}"
        );
        assert!(
            (target as f64) <= budget as f64 * WINNOW_TARGET_BUDGET_RATIO + 1.0,
            "target {target} overshoots the ratio for budget {budget}"
        );
    }
}

#[tokio::test]
async fn full_pipeline_deterministic_section_ordering() {
    let (_dir, db) = test_db("full_pipeline");
    let echoes = EchoService::new(db.clone());

    // 1. Persona via PromptBuilder (with opt-in user profile).
    let persona = PromptBuilder::new("You are a helpful assistant.".to_string())
        .user_profile(Some(&UserProfileSettings {
            name: "Alex".to_string(),
            ..UserProfileSettings::default()
        }))
        .build();
    assert!(persona.contains("[User Profile]"));

    // 2. Journal entry indexed for retrieval.
    index_journal_entry(&db, "the user loves miso soup", vec![1.0, 0.0], None, None);

    // 3. Echo chip for the character.
    echoes
        .upsert(&EchoChip {
            id: "chip-1".to_string(),
            character_id: "char-a".to_string(),
            chip_json: "{\"phrase\": \"loves tea\"}".to_string(),
            universe_id: None,
            created_at: 0,
        })
        .unwrap();

    // 4. Retrieval hits → semantic memories block.
    let retrieval = MemoryRetrieval::new(db.clone(), Arc::new(FixedEmbedder(vec![1.0, 0.0])));
    let hits = retrieval.search("miso", None, 10).await.unwrap();
    assert!(!hits.is_empty());

    // 5. STMM continuity block (empty when no summaries).
    let stmm_context =
        ShortTermMemoryService::new(db.clone()).build_context_from_day_rows(&[], &[]);

    // 6. Recent topics from echo-chip phrases.
    let input = RecentTopicsInput {
        turns: Vec::new(),
        summaries: Vec::new(),
        echo_chips: vec!["loves tea".to_string()],
    };
    let topics = score_recent_topics(&input);

    // Assemble grounding blocks in a fixed, deterministic order: STMM →
    // semantic memories → recent topics.
    let mut blocks: Vec<GroundingBlock> = Vec::new();
    if !stmm_context.is_empty() {
        blocks.push(GroundingBlock::ShortTermMemory {
            context: stmm_context,
        });
    }
    let memories: Vec<SemanticMemoryItem> = hits
        .into_iter()
        .map(|h| SemanticMemoryItem {
            kind: Some(h.kind.clone()),
            title: Some("Memory".to_string()),
            content: h.content,
            ..SemanticMemoryItem::default()
        })
        .collect();
    if !memories.is_empty() {
        blocks.push(GroundingBlock::SemanticMemories { memories });
    }
    if !topics.is_empty() {
        blocks.push(GroundingBlock::RecentTopics { topics });
    }

    let assembled = assemble(blocks, 10000usize);
    let full_prompt = format!("{}\n\n{}", persona, assembled);

    // Persona precedes all grounding sections.
    let sep = full_prompt.find("\n\n").unwrap_or(full_prompt.len());
    assert!(full_prompt[..sep].contains("You are a helpful assistant"));
    assert!(full_prompt.contains("[GROUNDED LONG-TERM MEMORIES]"));
    assert!(full_prompt.contains("miso soup"));
    // Deterministic ordering: persona → semantic memories → recent topics.
    let persona_end = full_prompt.find("You are a helpful assistant").unwrap();
    let semantic_idx = full_prompt.find("[GROUNDED LONG-TERM MEMORIES]").unwrap();
    let topics_idx = full_prompt.find("[RECENT TOPICS]").unwrap();
    assert!(persona_end < semantic_idx);
    assert!(semantic_idx < topics_idx);

    // The same ordering holds through the production assembler when a
    // continuity block leads: STMM → semantic memories → recent topics.
    let ordered = assemble(
        vec![
            GroundingBlock::ShortTermMemory {
                context: "continuity block".to_string(),
            },
            GroundingBlock::SemanticMemories {
                memories: vec![SemanticMemoryItem {
                    kind: Some("journal".to_string()),
                    title: Some("Memory".to_string()),
                    content: "miso soup".to_string(),
                    ..SemanticMemoryItem::default()
                }],
            },
            GroundingBlock::RecentTopics {
                topics: vec![RecentTopicItem {
                    topic: "loves tea".to_string(),
                    weight: 1.0,
                }],
            },
        ],
        10000usize,
    );
    let stmm_idx = ordered.find("continuity block").unwrap();
    let ordered_semantic = ordered.find("[GROUNDED LONG-TERM MEMORIES]").unwrap();
    let ordered_topics = ordered.find("[RECENT TOPICS]").unwrap();
    assert!(stmm_idx < ordered_semantic);
    assert!(ordered_semantic < ordered_topics);
}

#[test]
fn opt_in_flags_control_section_presence() {
    // No blocks → empty assembled string.
    let empty = assemble(Vec::<GroundingBlock>::new(), 10000usize);
    assert_eq!(empty, "");

    // Only STMM → only STMM content present.
    let stmm_only = assemble(
        vec![GroundingBlock::ShortTermMemory {
            context: "continuity block".to_string(),
        }],
        10000usize,
    );
    assert!(stmm_only.contains("continuity block"));
    assert!(!stmm_only.contains("[GROUNDED LONG-TERM MEMORIES]"));
    assert!(!stmm_only.contains("[RECENT TOPICS]"));

    // Only semantic memories → only that section present.
    let semantic_only = assemble(
        vec![GroundingBlock::SemanticMemories {
            memories: vec![SemanticMemoryItem {
                content: "kg fact".to_string(),
                ..SemanticMemoryItem::default()
            }],
        }],
        10000usize,
    );
    assert!(semantic_only.contains("[GROUNDED LONG-TERM MEMORIES]"));
    assert!(semantic_only.contains("kg fact"));
    assert!(!semantic_only.contains("[RECENT TOPICS]"));
    assert!(!semantic_only.contains("continuity block"));
}
