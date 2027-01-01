// Integration tests for `ShortTermMemoryService` (STMM): daily summary
// upsert/list/delete, token-budget capping, scope isolation, stale-row
// pruning, and rebuild-today counters against a real temp SQLite
// `Database`. Exercises only public exports plus `anima_store` types.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anima_core::memory::short_term::{
    format_local_day_key, prompt_summary_matches, session_matches_scope, session_scope,
    ShortTermMemoryConfig, ShortTermMemoryService,
};
use anima_llm::{
    ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo, ProviderConfig,
};
use anima_store::{
    Database, MessageRepo, SessionRepo, StoredMessage, StoredSession, StoredSummary, SummaryRepo,
    SummaryScope,
};
use anyhow::Result;
use async_trait::async_trait;
use tempfile::tempdir;

/// Scripted mock chat provider returning a fixed completion.
struct MockProvider {
    response: String,
}

impl MockProvider {
    fn new(response: &str) -> Self {
        Self {
            response: response.to_string(),
        }
    }
}

#[async_trait]
impl ChatProvider for MockProvider {
    fn id(&self) -> &str {
        "mock"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(vec![ModelInfo {
            id: "mock-model".to_string(),
            owned_by: None,
        }])
    }

    async fn stream(&self, _req: ChatRequest) -> Result<ChatStream, LlmError> {
        let events: Vec<Result<ChatChunk, LlmError>> = vec![
            Ok(ChatChunk::text(self.response.clone())),
            Ok(ChatChunk::finish("stop")),
        ];
        Ok(Box::pin(futures_util::stream::iter(events)))
    }
}

fn test_db(name: &str) -> (tempfile::TempDir, Database) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join(format!("{name}.sqlite"))).expect("open db");
    (dir, db)
}

fn seed_session(db: &Database, id: &str, messages: &[(&str, &str, i64)]) -> StoredSession {
    let session = SessionRepo::new(db.clone())
        .create(id, id)
        .expect("create session");
    let repo = MessageRepo::new(db.clone());
    for (i, (role, content, ts)) in messages.iter().enumerate() {
        repo.insert(&StoredMessage {
            id: format!("{id}-m{i}"),
            session_id: id.to_string(),
            role: (*role).to_string(),
            content: (*content).to_string(),
            created_at: *ts,
            metadata: serde_json::json!({}),
        })
        .expect("insert message");
    }
    session
}

fn scoped_session(
    db: &Database,
    id: &str,
    character: &str,
    universe: &str,
    ts: i64,
) -> StoredSession {
    let mut session = seed_session(db, id, &[("user", "scoped chat", ts)]);
    session.metadata = serde_json::json!({"characterId": character, "universeId": universe});
    SessionRepo::new(db.clone())
        .update(&session.id, None, Some(&session.metadata))
        .unwrap();
    session
}

fn today_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_millis() as i64
}

#[test]
fn summary_upsert_list_delete_round_trip() {
    let (_dir, db) = test_db("upsert");
    let repo = SummaryRepo::new(db.clone());

    let row = StoredSummary {
        id: "s1".to_string(),
        day: "2026-11-10".to_string(),
        content: "daily summary".to_string(),
        source_session_ids: vec!["sess-1".to_string()],
        token_estimate: 5,
        created_at: 1_700_000_000_000,
        character_id: Some("hero".to_string()),
        universe_id: Some("u1".to_string()),
    };

    // Upsert then list.
    repo.upsert(&row).unwrap();
    let listed = repo.list_by_day("2026-11-10").unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0], row);

    // Same-id upsert replaces rather than duplicating.
    let updated = StoredSummary {
        content: "revised summary".to_string(),
        ..row.clone()
    };
    repo.upsert(&updated).unwrap();
    let listed = repo.list_by_day("2026-11-10").unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].content, "revised summary");

    // Delete removes the row; deleting again is a no-op false.
    assert!(repo.delete("s1").unwrap());
    assert!(repo.list_by_day("2026-11-10").unwrap().is_empty());
    assert!(!repo.delete("s1").unwrap());
    assert_eq!(repo.count().unwrap(), 0);
}

#[tokio::test]
async fn token_budget_caps_persisted_summary() {
    let (_dir, db) = test_db("budget");
    let svc = ShortTermMemoryService::with_shared_providers(
        db.clone(),
        Arc::new(Mutex::new(HashMap::new())),
        ShortTermMemoryConfig {
            window_size: 3,
            token_budget_per_day: 10,
            max_days: 365,
        },
    );
    svc.register_client(
        "mock",
        Arc::new(MockProvider::new(
            "apple banana cherry date elderberry fig grape",
        )),
    );

    // 7 words * 1.33 = 10 tokens, exactly at budget -> kept verbatim.
    let session = seed_session(
        &db,
        "s1",
        &[("user", "some content here", 1_700_000_000_000)],
    );

    let summary = svc
        .summarize_day_scoped(
            "2026-11-10",
            std::slice::from_ref(&session),
            "mock",
            ProviderConfig::default(),
            "mock-model",
            &SummaryScope::all(),
        )
        .await
        .unwrap();

    assert_eq!(
        summary.content,
        "apple banana cherry date elderberry fig grape"
    );
    assert!(estimate_tokens_by_words(&summary.content) <= 10);
    assert_eq!(
        summary.token_estimate,
        i64::try_from(estimate_tokens_by_words(&summary.content)).unwrap()
    );
    assert_eq!(summary.token_estimate, 10);

    let stored = SummaryRepo::new(db.clone())
        .list_by_day("2026-11-10")
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].content, summary.content);
    assert_eq!(
        stored[0].content,
        "apple banana cherry date elderberry fig grape"
    );
    assert_eq!(stored[0].token_estimate, 10);

    svc.register_client(
        "mock",
        Arc::new(MockProvider::new(
            "honeydew kiwi lemon mango nectarine orange papaya quince raspberry strawberry",
        )),
    );
    let truncated = svc
        .summarize_day_scoped(
            "2026-11-11",
            &[session],
            "mock",
            ProviderConfig::default(),
            "mock-model",
            &SummaryScope::all(),
        )
        .await
        .unwrap();
    assert_eq!(
        truncated.content,
        "honeydew kiwi lemon mango nectarine orange papaya…"
    );
    assert_eq!(estimate_tokens_by_words(&truncated.content), 10);
    assert_eq!(truncated.token_estimate, 10);

    let stored = SummaryRepo::new(db).list_by_day("2026-11-11").unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(
        stored[0].content,
        "honeydew kiwi lemon mango nectarine orange papaya…"
    );
    assert_eq!(estimate_tokens_by_words(&stored[0].content), 10);
    assert_eq!(stored[0].token_estimate, 10);
}

#[test]
fn estimate_tokens_by_words_budget_boundary() {
    // `estimate_tokens_by_words` rounds up: 4 words -> ceil(5.32) = 6,
    // 3 words -> ceil(3.99) = 4. Empty text charges zero.
    assert_eq!(estimate_tokens_by_words("one two three four"), 6);
    assert_eq!(estimate_tokens_by_words("one two three"), 4);
    assert_eq!(estimate_tokens_by_words(""), 0);
    assert_eq!(estimate_tokens_by_words("   "), 0);
    assert_eq!(estimate_tokens_by_words("hello"), 2); // ceil(1.33) = 2
}

#[tokio::test]
async fn scoped_rebuild_writes_scoped_row_and_ignores_unscoped() {
    let (_dir, db) = test_db("scope-rebuild");
    let today = format_local_day_key(today_ms());

    let hero_u1 = SummaryScope {
        character_id: Some("hero".to_string()),
        universe_id: Some("u1".to_string()),
    };

    // Scoped session whose message falls on today.
    let _scoped = scoped_session(&db, "scoped-1", "hero", "u1", today_ms());
    // Unscoped session with a message on the same day.
    let _plain = seed_session(&db, "plain-1", &[("user", "unscoped chat", today_ms())]);

    let svc = ShortTermMemoryService::new(db.clone());
    svc.register_client("mock", Arc::new(MockProvider::new("hero daily notes")));

    let result = svc
        .rebuild_today_scoped("mock", ProviderConfig::default(), "mock-model", &hero_u1)
        .await
        .unwrap();

    assert_eq!(result.created, 1);
    assert_eq!(result.updated, 0);
    assert_eq!(result.skipped, 0);

    // The persisted row carries the hero/u1 scope.
    let rows = SummaryRepo::new(db.clone())
        .list_by_day(&today)
        .unwrap()
        .into_iter()
        .filter(|row| hero_u1.matches(row))
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].character_id.as_deref(), Some("hero"));
    assert_eq!(rows[0].universe_id.as_deref(), Some("u1"));

    // Re-running replaces the existing block (updated, not created).
    let result = svc
        .rebuild_today_scoped("mock", ProviderConfig::default(), "mock-model", &hero_u1)
        .await
        .unwrap();
    assert_eq!(result.created, 0);
    assert_eq!(result.updated, 1);

    // The unscoped session was never swept into the hero/u1 summary.
    let all_rows = SummaryRepo::new(db).list_by_day(&today).unwrap();
    assert!(all_rows.iter().all(|row| row.character_id.is_some()));
}

#[test]
fn prompt_filter_admits_null_only_for_missing_scope_dimension() {
    let repo = SummaryRepo::new(Database::open(Path::new(":memory:")).unwrap());

    let base = |id: &str, content: &str| StoredSummary {
        id: id.to_string(),
        day: "2026-11-10".to_string(),
        content: content.to_string(),
        source_session_ids: vec![],
        token_estimate: 1,
        created_at: 1,
        character_id: None,
        universe_id: None,
    };
    let global = base("g", "global fact");
    let hero = StoredSummary {
        character_id: Some("hero".to_string()),
        universe_id: Some("u1".to_string()),
        ..base("h", "hero fact")
    };
    let hero_only_char = StoredSummary {
        character_id: Some("hero".to_string()),
        universe_id: None,
        ..base("c", "hero char only")
    };
    let uni_only = StoredSummary {
        character_id: None,
        universe_id: Some("u1".to_string()),
        ..base("u", "uni only")
    };
    for row in [&global, &hero, &hero_only_char, &uni_only] {
        repo.insert(row).unwrap();
    }

    let all_scope = SummaryScope::all();
    let hero_char_only = SummaryScope {
        character_id: Some("hero".to_string()),
        universe_id: None,
    };

    // SummaryScope::all() sees every row (store semantics, no filter).
    let g: Vec<_> = repo
        .list_by_day("2026-11-10")
        .unwrap()
        .into_iter()
        .filter(|row| all_scope.matches(row))
        .collect();
    assert_eq!(g.len(), 4);

    // Prompt semantics: a missing scope dimension admits only NULL rows for
    // that dimension, so hero/u1 is excluded when universe is unrestricted.
    let rows = repo
        .list_by_day("2026-11-10")
        .unwrap()
        .into_iter()
        .filter(|row| prompt_summary_matches(&hero_char_only, row))
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|r| r.id == "g"));
    assert!(rows.iter().any(|r| r.id == "c"));
    assert!(!rows.iter().any(|r| r.id == "h"));
    assert!(!rows.iter().any(|r| r.id == "u"));

    // Explicit per-row checks for prompt_summary_matches.
    assert!(prompt_summary_matches(&hero_char_only, &global));
    assert!(prompt_summary_matches(&hero_char_only, &hero_only_char));
    assert!(!prompt_summary_matches(&hero_char_only, &hero));
    assert!(!prompt_summary_matches(&hero_char_only, &uni_only));
}

#[tokio::test]
async fn rebuild_today_counts_created_updated_skipped_pruned() {
    let (_dir, db) = test_db("rebuild-counts");
    let ts = today_ms();
    let today = format_local_day_key(ts);
    let _session = seed_session(&db, "s1", &[("user", "rebuild chat", ts)]);

    let svc = ShortTermMemoryService::new(db.clone());
    svc.register_client("mock", Arc::new(MockProvider::new("today summary")));

    // First pass: no existing block -> created.
    let r1 = svc
        .rebuild_today("mock", ProviderConfig::default(), "mock-model")
        .await
        .unwrap();
    assert_eq!(r1.created, 1);
    assert_eq!(r1.updated, 0);
    assert_eq!(r1.skipped, 0);

    // Second pass: existing block -> updated.
    let r2 = svc
        .rebuild_today("mock", ProviderConfig::default(), "mock-model")
        .await
        .unwrap();
    assert_eq!(r2.created, 0);
    assert_eq!(r2.updated, 1);
    assert_eq!(r2.skipped, 0);

    // Empty provider id -> today bucket skipped, nothing created.
    let r3 = svc
        .rebuild_today("", ProviderConfig::default(), "mock-model")
        .await
        .unwrap();
    assert_eq!(r3.created, 0);
    assert_eq!(r3.updated, 0);
    assert_eq!(r3.skipped, 1);

    let row = SummaryRepo::new(db.clone()).list_by_day(&today).unwrap();
    // Each pass inserts a fresh id row (summarize_day_scoped does not
    // replace by id), so two passes leave 2 blocks on today's day.
    assert_eq!(row.len(), 2);
    assert!(row.iter().any(|r| r.content == "today summary"));

    // A changed provider completion must be what the next rebuild stores,
    // not a re-read of the previous block.
    svc.register_client("mock", Arc::new(MockProvider::new("revised summary")));
    let r4 = svc
        .rebuild_today("mock", ProviderConfig::default(), "mock-model")
        .await
        .unwrap();
    assert_eq!(r4.created, 0);
    assert_eq!(r4.updated, 1);
    assert_eq!(r4.skipped, 0);
    let row = SummaryRepo::new(db.clone()).list_by_day(&today).unwrap();
    assert_eq!(row.len(), 3);
    assert_eq!(
        row.iter()
            .filter(|r| r.content == "revised summary")
            .count(),
        1
    );
    assert_eq!(
        row.iter().filter(|r| r.content == "today summary").count(),
        2
    );
}

#[test]
fn prune_deletes_oldest_days_beyond_max_days() {
    let (_dir, db) = test_db("prune-stale");
    let repo = SummaryRepo::new(db.clone());

    for (i, day) in ["2026-11-10", "2026-11-11", "2026-11-12", "2026-11-13"]
        .iter()
        .enumerate()
    {
        repo.insert(&StoredSummary {
            id: format!("s{i}"),
            day: day.to_string(),
            content: format!("day {i}"),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: i as i64,
            character_id: None,
            universe_id: None,
        })
        .unwrap();
    }

    let svc = ShortTermMemoryService::with_shared_providers(
        db.clone(),
        Arc::new(Mutex::new(HashMap::new())),
        ShortTermMemoryConfig {
            window_size: 3,
            token_budget_per_day: 1000,
            max_days: 2,
        },
    );

    // Pruning to the newest 2 distinct days deletes rows on the 2 oldest days.
    assert_eq!(svc.prune().unwrap(), 2);
    assert_eq!(repo.count().unwrap(), 2);

    let remaining: Vec<_> = repo.list_recent(10).unwrap();
    assert_eq!(remaining.len(), 2);
    assert!(remaining.iter().any(|r| r.day == "2026-11-12"));
    assert!(remaining.iter().any(|r| r.day == "2026-11-13"));
    assert!(!remaining.iter().any(|r| r.day == "2026-11-10"));
    assert!(!remaining.iter().any(|r| r.day == "2026-11-11"));
}

#[tokio::test]
async fn empty_provider_id_skips_today_bucket() {
    let (_dir, db) = test_db("skip-empty");
    let ts = today_ms();
    let _session = seed_session(&db, "s1", &[("user", "skip chat", ts)]);

    let svc = ShortTermMemoryService::new(db.clone());
    svc.register_client("mock", Arc::new(MockProvider::new("unused")));

    let result = svc
        .rebuild_today("", ProviderConfig::default(), "mock-model")
        .await
        .unwrap();
    assert_eq!(result.created, 0);
    assert_eq!(result.updated, 0);
    assert_eq!(result.skipped, 1);
    assert_eq!(result.pruned, 0);

    assert!(SummaryRepo::new(db)
        .list_by_day(&format_local_day_key(ts))
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn unknown_provider_returns_error() {
    let (_dir, db) = test_db("unknown-provider");
    let svc = ShortTermMemoryService::new(db.clone());
    let session = seed_session(&db, "s1", &[("user", "hi", 1_700_000_000_000)]);

    let err = svc
        .summarize_day_scoped(
            "2026-11-10",
            std::slice::from_ref(&session),
            "no-such-provider",
            ProviderConfig::default(),
            "mock-model",
            &SummaryScope::all(),
        )
        .await
        .unwrap_err();
    assert!(format!("{err:#}").contains("no-such-provider"));
}

#[tokio::test]
async fn build_context_from_day_rows_applies_combined_budget() {
    let (_dir, db) = test_db("context-budget");
    let repo = SummaryRepo::new(db.clone());

    let make = |day: &str, content: &str| StoredSummary {
        id: format!("c-{day}"),
        day: day.to_string(),
        content: content.to_string(),
        source_session_ids: vec![],
        token_estimate: 1,
        created_at: 1,
        character_id: None,
        universe_id: None,
    };
    repo.insert(&make("2026-11-10", "hi")).unwrap();
    repo.insert(&make("2026-11-11", "hi")).unwrap();

    let svc = ShortTermMemoryService::with_shared_providers(
        db.clone(),
        Arc::new(Mutex::new(HashMap::new())),
        ShortTermMemoryConfig {
            window_size: 3,
            token_budget_per_day: 10,
            max_days: 365,
        },
    );

    let days = vec!["2026-11-10".to_string(), "2026-11-11".to_string()];
    let rows_by_day: Vec<Vec<StoredSummary>> = days
        .iter()
        .map(|day| repo.list_by_day(day).unwrap())
        .collect();

    // Combined budget = 2 days * 10 tokens; each block "Date: ...\nhi" is 3
    // words -> 4 tokens, so both fit within 20.
    let ctx = svc.build_context_from_day_rows(&days, &rows_by_day);
    assert!(ctx.contains("Date: 2026-11-10"));
    assert!(ctx.contains("Date: 2026-11-11"));
    assert!(ctx.contains("[PAST CONTINUITY / DAILY SUMMARIES]"));

    // Tiny per-day budget: each block (4 tokens) exceeds its day's budget (1
    // token), so nothing is emitted.
    let svc_tiny = ShortTermMemoryService::with_shared_providers(
        db.clone(),
        Arc::new(Mutex::new(HashMap::new())),
        ShortTermMemoryConfig {
            window_size: 3,
            token_budget_per_day: 1,
            max_days: 365,
        },
    );
    let ctx_tiny = svc_tiny.build_context_from_day_rows(&days, &rows_by_day);
    assert_eq!(ctx_tiny, "");
}

#[test]
fn session_scope_and_matching_across_dimensions() {
    let hero_u1 = SummaryScope {
        character_id: Some("hero".to_string()),
        universe_id: Some("u1".to_string()),
    };
    let villain_u2 = SummaryScope {
        character_id: Some("villain".to_string()),
        universe_id: Some("u2".to_string()),
    };
    let char_only = SummaryScope {
        character_id: Some("hero".to_string()),
        universe_id: None,
    };
    let uni_only = SummaryScope {
        character_id: None,
        universe_id: Some("u1".to_string()),
    };

    let scoped = StoredSession {
        id: "scoped".to_string(),
        metadata: serde_json::json!({"characterId": "hero", "universeId": "u1"}),
        ..StoredSession {
            id: "x".to_string(),
            title: "t".to_string(),
            created_at: 1,
            updated_at: 1,
            metadata: serde_json::json!({}),
        }
    };
    assert_eq!(session_scope(&scoped), hero_u1);
    assert!(session_matches_scope(&scoped, &hero_u1));
    assert!(!session_matches_scope(&scoped, &villain_u2));
    assert!(!session_matches_scope(&scoped, &SummaryScope::all()));

    // Universe-only session matches universe-only filter, not char-only.
    let uni_session = StoredSession {
        id: "uni".to_string(),
        metadata: serde_json::json!({"universeId": "u1"}),
        ..scoped.clone()
    };
    assert_eq!(session_scope(&uni_session), uni_only);
    assert!(session_matches_scope(&uni_session, &uni_only));
    assert!(!session_matches_scope(&uni_session, &char_only));

    // Unscoped session matches only the all-None scope.
    let plain = StoredSession {
        id: "plain".to_string(),
        metadata: serde_json::json!({}),
        ..scoped.clone()
    };
    assert_eq!(session_scope(&plain), SummaryScope::all());
    assert!(session_matches_scope(&plain, &SummaryScope::all()));
    assert!(!session_matches_scope(&plain, &hero_u1));
}

fn estimate_tokens_by_words(text: &str) -> u64 {
    anima_core::memory::short_term::estimate_tokens_by_words(text)
}
