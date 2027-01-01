//! Deterministic integration tests for `anima_core`'s grounding assembly,
//! scene hint, datetime injection, persona join, and recent-topics formatting.
//!
//! Exercises public exports across `grounding`, `recent_topics`, `prompt`,
//! `settings`, and `chat` (via `send_message_with_attachments` with a
//! recording mock provider), plus `anima-store` for temp SQLite sessions.

use anima_core::chat::ChatService;
use anima_core::grounding::{
    assemble, build_grounding_messages, budget_grounding_messages, format_recent_topics_block,
    GroundingBlock, GroundingBudget, RecentTopicItem, SemanticMemoryItem,
};
use anima_core::prompt::PromptBuilder;
use anima_core::recent_topics::{clean_phrase, extract_text_topics, score_recent_topics};
use anima_core::recent_topics::RecentTopicsInput;
use anima_core::settings::UserProfileSettings;
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_store::Database;
use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use std::sync::atomic::AtomicBool;
use tempfile::tempdir;

fn test_db() -> (tempfile::TempDir, Database) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join("int_115.sqlite")).expect("open db");
    (dir, db)
}

/// Recording mock provider that captures every `ChatRequest` reaching it and
/// terminates the stream immediately with a single finish chunk.
struct RecordingMockClient {
    requests: Arc<Mutex<Vec<ChatRequest>>>,
}

impl RecordingMockClient {
    fn new() -> (Self, Arc<Mutex<Vec<ChatRequest>>>) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                requests: requests.clone(),
            },
            requests,
        )
    }

    fn system_of(requests: &Arc<Mutex<Vec<ChatRequest>>>, text: &str) -> Option<String> {
        requests
            .lock()
            .unwrap()
            .iter()
            .find(|req| req.messages.iter().any(|m| m.content == text))
            .and_then(|req| req.system.clone())
    }
}

#[async_trait]
impl ChatProvider for RecordingMockClient {
    fn id(&self) -> &str {
        "mock"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(vec![ModelInfo {
            id: "mock-model".to_string(),
            owned_by: None,
        }])
    }

    async fn stream(&self, req: ChatRequest) -> Result<ChatStream, LlmError> {
        self.requests.lock().unwrap().push(req);
        Ok(Box::pin(futures_util::stream::iter(vec![
            Ok(ChatChunk::text("ok")),
            Ok(ChatChunk::finish("stop")),
        ])))
    }
}

async fn send_and_capture(
    service: &ChatService,
    requests: &Arc<Mutex<Vec<ChatRequest>>>,
    session_id: &str,
    probe_text: &str,
    persona: &str,
    scene_hint: Option<&str>,
) -> String {
    let outcome = service
        .send_message_with_attachments(
            Some(session_id),
            "mock",
            anima_llm::ProviderConfig::default(),
            "mock-model",
            probe_text,
            persona,
            None,
            Arc::new(AtomicBool::new(false)),
            false,
            None,
            &[],
            false,
            scene_hint,
            false,
        )
        .await
        .expect("send must succeed");
    let _ = outcome;
    RecordingMockClient::system_of(requests, probe_text)
        .expect("probe request must reach the provider")
}

// ---- grounding assembly ----

#[test]
fn grounding_assembly_preserves_insertion_order_across_all_block_types() {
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
    assert!(
        out.find("[IMAGE ANALYSIS]").unwrap()
            < out.find("[ENVIRONMENTAL AWARENESS]").unwrap()
    );
    assert!(
        out.find("[ENVIRONMENTAL AWARENESS]").unwrap()
            < out.find("stmm continuity").unwrap()
    );
    assert!(
        out.find("stmm continuity").unwrap() < out.find("lifetime artifact").unwrap()
    );
    assert!(
        out.find("lifetime artifact").unwrap() < out.find("[VISUAL STATE BOARD]").unwrap()
    );
    assert!(
        out.find("[VISUAL STATE BOARD]").unwrap() < out.find("[RECENT TOPICS]").unwrap()
    );
    assert!(
        out.find("[RECENT TOPICS]").unwrap()
            < out.find("[DATING SIM CLIMAX RESOLUTION]").unwrap()
    );

    assert!(out.contains("a cat"));
    assert!(out.contains("temp=20"));
    assert!(out.contains("stmm continuity"));
    assert!(out.contains("lifetime artifact"));
    assert!(out.contains("scene state"));
    assert!(out.contains("gardening (weight: 0.50)"));
    assert!(out.contains("[DATING SIM CLIMAX RESOLUTION]\nclimax"));
}

#[test]
fn grounding_budget_truncates_per_block_then_total() {
    // Exactly at the per-block cap (chars) is kept whole.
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

    // Over the per-block cap -> truncated with the block marker.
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

    // Total of 200 cannot fit the total marker; block dropped entirely.
    assert_eq!(
        assemble(
            &[GroundingBlock::ShortTermMemory {
                context: "x".repeat(500),
            }],
            200usize,
        ),
        ""
    );

    // Total of 201 fits exactly with the total marker.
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
}

#[test]
fn grounding_empty_blocks_render_shells_only() {
    assert_eq!(assemble(&[], GroundingBudget::default()), "");
    assert_eq!(assemble(Vec::<GroundingBlock>::new(), 7000), "");

    assert_eq!(
        assemble(
            &[GroundingBlock::SemanticMemories {
                memories: vec![],
            }],
            GroundingBudget::default()
        ),
        "[GROUNDED LONG-TERM MEMORIES]\nThe following long-term memory records from your history were retrieved based on the user's latest query. Use these memories to inform your response and maintain context continuity. Keep references to them natural and contextual:\n---\n"
    );

    assert_eq!(
        assemble(&[GroundingBlock::RecentTopics { topics: vec![] }], GroundingBudget::default()),
        "[RECENT TOPICS]\nYou have the following topics and conceptual threads active in your recent memory. Use them to maintain awareness of what has been discussed lately:\n---\n"
    );

    assert_eq!(build_grounding_messages(&[]), Vec::<String>::new());
    assert!(budget_grounding_messages(&[], 0, 0).is_empty());
    assert!(budget_grounding_messages(&[], 7000, 2500).is_empty());
}

#[test]
fn grounding_semantic_memories_render_kg_and_episodic_sections() {
    let kg = SemanticMemoryItem {
        is_kg_claim: true,
        subject: Some("Ada".into()),
        predicate: Some("likes".into()),
        object: Some("tea".into()),
        timestamp: Some("2026-11-25T09:30:00Z".into()),
        ..SemanticMemoryItem::default()
    };
    let dialogue = SemanticMemoryItem {
        kind: Some("user_turn".into()),
        title: Some("Yesterday".into()),
        content: "We planted roses".into(),
        timestamp: Some("2026-11-25T09:30:00Z".into()),
        sub_goal: Some("garden".into()),
        ..SemanticMemoryItem::default()
    };
    let out = assemble(
        &[GroundingBlock::SemanticMemories {
            memories: vec![kg, dialogue],
        }],
        GroundingBudget::default(),
    );

    assert!(out.starts_with("[GROUNDED LONG-TERM MEMORIES]"));
    assert!(out.contains("[CONFIRMED KNOWLEDGE GRAPH FACTS]\n• Ada ➔ likes ➔ tea [2026-11-25]"));
    assert!(out.contains("\n\n---\n\n[VERBATIM DIALOGUE MEMORIES]\n"));
    assert!(out.contains(
        "[USER_TURN] Yesterday [2026-11-25 09:30] (Sub-goal: \"garden\")\nWe planted roses"
    ));
}

#[test]
fn grounding_recent_topics_formatter_two_decimal_weights() {
    let out = format_recent_topics_block(&[
        RecentTopicItem {
            topic: "gardening".into(),
            weight: 0.999,
        },
        RecentTopicItem {
            topic: "music".into(),
            weight: -0.5,
        },
        RecentTopicItem {
            topic: "code".into(),
            weight: 123.456,
        },
    ]);
    assert!(out.ends_with(
        "gardening (weight: 1.00), music (weight: -0.50), code (weight: 123.46)"
    ));
    let empty = format_recent_topics_block(&[]);
    assert!(empty.ends_with("\n---\n"));
    assert!(!empty.contains("(weight:"));
}

// ---- recent topics ----

#[test]
fn recent_topics_scoring_decay_bigram_and_top_ten_cap() {
    // Single turn at distance 0: bigram 1.5 outweighs unigrams 0.5.
    let scored = score_recent_topics(&RecentTopicsInput {
        turns: vec!["garden roses".into()],
        ..Default::default()
    });
    assert_eq!(scored[0].topic, "garden roses");
    assert!((scored[0].weight - 1.5).abs() < 1e-9);

    // Echo chip 19 sits at distance 95, decay floored at 0.1: 4.5 * 0.1 = 0.45.
    let mut chips = vec![String::new(); 19];
    chips.push("gardening".into());
    let scored = score_recent_topics(&RecentTopicsInput {
        echo_chips: chips,
        ..Default::default()
    });
    assert_eq!(scored.len(), 1);
    assert!((scored[0].weight - 0.45).abs() < 1e-9);

    // Fifteen echo chips -> top ten cap, first-seen order preserved.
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
fn recent_topics_clean_phrase_and_extraction() {
    assert_eq!(clean_phrase("  Hello,   WORLD! 123 "), "hello world 123");
    assert_eq!(clean_phrase("a-b_c/d\\e"), "a b c d e");
    assert_eq!(clean_phrase("don't stop"), "don t stop");
    assert_eq!(clean_phrase("   \t\n  "), "");

    let extracted = extract_text_topics("a ab abc abcd");
    assert_eq!(
        extracted
            .iter()
            .map(|t| t.topic.as_str())
            .collect::<Vec<_>>(),
        ["abc", "abcd", "abc abcd"]
    );
    assert_eq!(
        extracted
            .iter()
            .map(|t| t.is_bigram)
            .collect::<Vec<_>>(),
        [false, false, true]
    );

    // Short tokens are removed before bigram pairing; neighbours join.
    assert_eq!(
        extract_text_topics("ab garden roses")
            .iter()
            .map(|t| t.topic.as_str())
            .collect::<Vec<_>>(),
        ["garden", "roses", "garden roses"]
    );

    // Stopwords break bigrams but are not emitted themselves.
    assert_eq!(
        extract_text_topics("garden the roses")
            .iter()
            .map(|t| t.topic.as_str())
            .collect::<Vec<_>>(),
        ["garden", "roses"]
    );
}

// ---- persona join ----

#[test]
fn persona_join_no_profile_byte_identical() {
    let persona = "You are a helpful assistant.";
    assert_eq!(
        PromptBuilder::new(persona.to_string()).build(),
        persona
    );
    assert_eq!(
        PromptBuilder::new(persona.to_string())
            .user_profile(None)
            .build(),
        persona
    );
    assert_eq!(PromptBuilder::new(String::new()).build(), "");
}

#[test]
fn persona_join_name_only_profile_section() {
    let profile = UserProfileSettings {
        name: "Ada".to_string(),
        description: String::new(),
        ..UserProfileSettings::default()
    };
    let out = PromptBuilder::new("You are a helpful assistant.".to_string())
        .user_profile(Some(&profile))
        .build();
    assert_eq!(
        out,
        "You are a helpful assistant.\n\n[User Profile]\nName: Ada"
    );

    // Whitespace-only fields are treated as empty.
    let blank = UserProfileSettings {
        name: "   ".to_string(),
        description: "\t\n  ".to_string(),
        prompt: " ".to_string(),
        ..UserProfileSettings::default()
    };
    assert_eq!(
        PromptBuilder::new("You are a helpful assistant.".to_string())
            .user_profile(Some(&blank))
            .build(),
        "You are a helpful assistant."
    );
}

// ---- scene hint, datetime, persona via the chat pipeline ----

#[tokio::test]
async fn scene_hint_appended_verbatim_after_grounding_and_bounded() {
    let (_dir, db) = test_db();
    let service = ChatService::new(db);
    let (client, requests) = RecordingMockClient::new();
    service.register_client("mock", Arc::new(client));
    let session = service.new_session_with_title("Scene hint").unwrap();
    let persona = "PERSONA-SCENE";

    let hint = "Current Scene: Cyber Cafe (Vibe: Neon lights and rain outside)";
    let system = send_and_capture(
        &service,
        &requests,
        &session.id,
        "scene hint probe",
        persona,
        Some(hint),
    )
    .await;

    assert!(system.starts_with(persona), "persona must lead: {system:?}");
    assert!(
        system.contains("Current datetime:"),
        "datetime must be present: {system:?}"
    );
    assert!(
        system.ends_with(hint),
        "hint must land verbatim at the tail: {system:?}"
    );
    assert!(
        system.find("Current datetime:").unwrap() < system.len() - hint.len() - 2,
        "hint must follow daemon grounding: {system:?}"
    );

    // Overlong hint is bounded at 2500 chars with a truncation marker.
    let long_hint = "x".repeat(3000);
    let system = send_and_capture(
        &service,
        &requests,
        &session.id,
        "long scene probe",
        "",
        Some(&long_hint),
    )
    .await;
    assert!(
        system.contains("[...truncated to fit budget]"),
        "overlong hint must be bounded: {system:?}"
    );
    assert!(
        system.matches('x').count() <= 2500,
        "hint chars must cap at 2500: {system:?}"
    );
}

#[tokio::test]
async fn datetime_injection_is_unconditional_and_precedes_grounding() {
    let (_dir, db) = test_db();
    let service = ChatService::new(db);
    let (client, requests) = RecordingMockClient::new();
    service.register_client("mock", Arc::new(client));
    let session = service.new_session_with_title("Datetime").unwrap();

    // Empty session: no grounding blocks, but datetime is unconditional.
    let system = send_and_capture(
        &service,
        &requests,
        &session.id,
        "datetime probe",
        "",
        None,
    )
    .await;
    assert!(
        system.starts_with("Current datetime: "),
        "datetime must lead an empty-turn system prompt: {system:?}"
    );
    assert!(!system.contains("[PAST CONTINUITY"), "{system}");
    assert!(!system.contains("[RECENT TOPICS"), "{system}");

    // The datetime carries both ISO-8601 and locale halves.
    assert!(system.contains("Z ("), "{system}");
    assert!(system.contains(" UTC)"), "{system}");
}

#[tokio::test]
async fn persona_prepended_before_datetime_grounding_and_scene_hint() {
    let (_dir, db) = test_db();
    let service = ChatService::new(db);
    let (client, requests) = RecordingMockClient::new();
    service.register_client("mock", Arc::new(client));
    let session = service.new_session_with_title("Ordering").unwrap();
    let persona = "PERSONA-ORDER";

    let hint = "scene: midnight bazaar";
    let system = send_and_capture(
        &service,
        &requests,
        &session.id,
        "ordering probe",
        persona,
        Some(hint),
    )
    .await;

    assert!(system.starts_with(persona), "persona must be first: {system:?}");
    assert!(
        system.find("\nCurrent datetime:").is_some(),
        "datetime must follow persona: {system:?}"
    );
    let dt_at = system.find("Current datetime:").unwrap();
    let hint_at = system.find(hint).unwrap();
    assert!(dt_at < hint_at, "datetime must precede scene hint: {system:?}");
    assert!(system.ends_with(hint), "scene hint must be last: {system:?}");
}
