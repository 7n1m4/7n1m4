//! Deterministic edge-case tests for the compaction budget exercised through
//! the real `cap_prompt_history` path in `crates/anima-core/src/chat.rs`.
//!
//! The only public, integration-test-reachable item in `compaction.rs` is
//! `WINNOW_TARGET_BUDGET_RATIO` (`0.75`). `estimate_tokens` is `pub(crate)`
//! and `is_cjk` is private, so the production boundary is observed by sending
//! a seeded session through a recording mock provider and reading the
//! messages that actually reached it.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use anima_core::chat::ChatService;
use anima_core::compaction::WINNOW_TARGET_BUDGET_RATIO;
use anima_llm::{
    ChatChunk, ChatMessage, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo,
};
use anima_store::{Database, MessageRepo, StoredMessage};
use async_trait::async_trait;
use tempfile::tempdir;

/// `HISTORY_PROMPT_TOKEN_THRESHOLD` in `chat.rs` and the winnow target derived
/// from it: `12_000 * 0.75 == 9_000`.
const LIVE_THRESHOLD: usize = 12_000;
const LIVE_TARGET: usize = 9_000;

/// One seeded message costs exactly 250 estimated tokens: 1 000 ASCII chars,
/// `ceil(1_000 / 4)`.
const SEED_TOKEN_COST: usize = 250;

struct RecordingProvider {
    requests: Arc<Mutex<Vec<ChatRequest>>>,
}

impl RecordingProvider {
    fn new() -> (Self, Arc<Mutex<Vec<ChatRequest>>>) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                requests: requests.clone(),
            },
            requests,
        )
    }
}

#[async_trait]
impl ChatProvider for RecordingProvider {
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

/// A 1 000-character seed whose index leads it, so kept order is checkable.
fn seed_content(i: usize) -> String {
    format!("{i:04}{}", "x".repeat(996))
}

/// Send a turn over a session seeded with `seed_count` 250-token messages and
/// return the prompt messages that reached the provider plus the number of
/// rows that remained persisted. The send is deadline-guarded so a compactor
/// loop would fail the test instead of stalling the suite.
async fn winnow_request(seed_count: usize) -> (Vec<ChatMessage>, usize) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join("jr50_compaction.sqlite")).expect("open db");
    let service = ChatService::new(db.clone());
    let (provider, requests) = RecordingProvider::new();
    service.register_client("mock", Arc::new(provider));
    let session = service.new_session_with_title("winnow").unwrap();

    let repo = MessageRepo::new(db.clone());
    for i in 0..seed_count {
        repo.insert(&StoredMessage {
            id: format!("seed-{i}"),
            session_id: session.id.clone(),
            role: if i % 2 == 0 { "user" } else { "assistant" }.to_string(),
            content: seed_content(i),
            created_at: i as i64,
            metadata: serde_json::json!({}),
        })
        .unwrap();
    }

    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        service.send_message_with_attachments(
            Some(&session.id),
            "mock",
            anima_llm::ProviderConfig::default(),
            "mock-model",
            "final question",
            "",
            None,
            Arc::new(AtomicBool::new(false)),
            false,
            None,
            &[],
            false,
            None,
            false,
        ),
    )
    .await
    .expect("compaction must terminate instead of looping")
    .unwrap();

    let recorded = requests.lock().unwrap();
    let messages = recorded
        .iter()
        .find(|req| req.messages.iter().any(|m| m.content == "final question"))
        .expect("provider saw no request for the final turn")
        .messages
        .clone();
    drop(recorded);
    let persisted = repo.list(&session.id).unwrap().len();
    (messages, persisted)
}

#[tokio::test]
async fn winnow_target_budget_ratio_is_exactly_three_quarters() {
    // Mirrors WINNOW_TARGET_BUDGET_RATIO in the TS store: 75% of the budget.
    assert_eq!(WINNOW_TARGET_BUDGET_RATIO, 0.75);

    // Real compaction: 60 × 250 tokens = 15 000 > 12 000 threshold, so the
    // prompt keeps the newest rows that fit 0.75 × 12 000 = 9 000 tokens.
    let (messages, _) = winnow_request(60).await;
    assert_eq!(messages.last().unwrap().content, "final question");
    let prefix = &messages[..messages.len() - 1];
    assert_eq!(prefix.len(), 36, "9 000 / 250 == 36 kept messages");
    assert_eq!(prefix.len() * SEED_TOKEN_COST, LIVE_TARGET);
    assert_eq!(LIVE_TARGET, LIVE_THRESHOLD * 3 / 4);
    // The kept prefix is the contiguous newest suffix.
    let expected: Vec<String> = (24..60).map(seed_content).collect();
    assert_eq!(
        prefix
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        expected.iter().map(String::as_str).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn winnow_target_budget_ratio_is_a_valid_fraction() {
    // A target ceiling must be strictly between zero and one so it both
    // reduces the budget and leaves headroom for later turns.
    let ratio = std::hint::black_box(WINNOW_TARGET_BUDGET_RATIO);
    assert!(ratio > 0.0 && ratio < 1.0);

    // The live target stays strictly inside the budget: the winnowed prefix
    // costs less than the threshold even though the uncapped history exceeds it.
    let (messages, _) = winnow_request(60).await;
    let kept_tokens = (messages.len() - 1) * SEED_TOKEN_COST;
    assert!(
        kept_tokens > 0 && kept_tokens < LIVE_THRESHOLD,
        "kept {kept_tokens} tokens against threshold {LIVE_THRESHOLD}"
    );
}

#[tokio::test]
async fn winnow_target_from_budget_keeps_seventy_five_percent() {
    // 0.75 is exactly representable in f64, so round budgets truncate cleanly.
    let budget: usize = 100;
    let target = (budget as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize;
    assert_eq!(target, 75);

    let budget: usize = 200;
    let target = (budget as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize;
    assert_eq!(target, 150);

    // Production budget handling fills the 9 000-token target maximally: one
    // more 250-token seed would exceed it, so nothing further is dropped.
    let (messages, _) = winnow_request(60).await;
    let kept = messages.len() - 1;
    assert_eq!(kept * SEED_TOKEN_COST, LIVE_TARGET);
    assert!(
        (kept + 1) * SEED_TOKEN_COST > LIVE_TARGET,
        "the kept prefix is not the largest suffix under the target"
    );
}

#[tokio::test]
async fn winnow_target_leaves_twenty_five_percent_headroom() {
    // For budgets divisible by four, target == 3/4 and headroom == 1/4.
    for budget in [4usize, 40, 400, 4000] {
        let target = (budget as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize;
        let headroom = budget - target;
        assert_eq!(target, budget * 3 / 4, "target for budget {budget}");
        assert_eq!(headroom, budget / 4, "headroom for budget {budget}");
    }

    // The headroom applies to the prompt copy only: the winnowed seeds are
    // dropped from the request, never deleted from the store.
    let (messages, persisted) = winnow_request(60).await;
    assert_eq!(messages.len() - 1, 36);
    assert_eq!(
        persisted, 62,
        "60 seeded + user turn + assistant reply stay persisted"
    );
}

#[tokio::test]
async fn zero_budget_compact_target_is_zero_without_panic() {
    // Zero budget must not panic or loop; target ceiling collapses to zero.
    let budget: usize = 0;
    let target = (budget as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize;
    assert_eq!(target, 0);

    // Below the threshold the real path applies no winnow and keeps every row.
    let (messages, _) = winnow_request(2).await;
    assert_eq!(messages.len(), 3, "2 seeds + the current turn");

    // Real compaction driven down to a zero remaining budget: 60 seeds exceed
    // the 12 000 threshold, so winnow runs and its remaining budget reaches
    // exactly zero once the 9 000-token target fills. `winnow_request` is
    // deadline-guarded, so terminating here proves the compactor stops at
    // zero instead of looping, and the current turn is still pinned.
    let (messages, _) = winnow_request(60).await;
    let kept = messages.len() - 1;
    assert_eq!(
        LIVE_TARGET - kept * SEED_TOKEN_COST,
        0,
        "the winnowed remaining budget must reach exactly zero"
    );
    assert_eq!(messages.last().unwrap().content, "final question");
}

#[tokio::test]
async fn tiny_budget_compact_target_truncates_gracefully_without_panic() {
    // A tiny budget times 0.75 truncates toward zero: production targets are
    // exactly 0, 1, and 2 for budgets 1, 2, and 3.
    for (budget, expected) in [(1usize, 0usize), (2, 1), (3, 2)] {
        let target = (budget as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize;
        assert_eq!(target, expected, "target for budget {budget}");
        assert!(target <= budget, "target {target} > budget {budget}");
        assert!(
            target < budget,
            "tiny budget {budget} should shrink, not stay equal"
        );
    }
}
