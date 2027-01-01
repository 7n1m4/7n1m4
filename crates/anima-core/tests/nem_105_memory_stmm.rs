// Integration tests for `crates/anima-core/src/memory/short_term.rs`.
// Exercises only the public exports: `ShortTermMemoryService`,
// `ShortTermMemoryConfig`, `RebuildResult`, `format_local_day_key`,
// `local_day_key`, `session_scope`, `session_matches_scope`,
// `bucket_sessions_by_day`, `DayKey`, `SessionBucket`, plus
// `anima_core::memory::short_term::estimate_tokens_by_words` and
// `MAX_SOURCE_CHARS_PER_DAY`, and `anima_store` types.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anima_core::memory::short_term::{estimate_tokens_by_words, MAX_SOURCE_CHARS_PER_DAY};
use anima_core::memory::{
    bucket_sessions_by_day, format_local_day_key, local_day_key, session_matches_scope,
    session_scope, DayKey, RebuildResult, SessionBucket, ShortTermMemoryConfig,
    ShortTermMemoryService,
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

    // Upsert then reopen through a fresh repo in the same scope.
    repo.upsert(&row).unwrap();
    let reopened = SummaryRepo::new(db.clone());
    let listed = reopened.list_by_day("2026-11-10").unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0], row);

    // Same-id upsert replaces rather than duplicating.
    let updated = StoredSummary {
        content: "revised summary".to_string(),
        ..row.clone()
    };
    repo.upsert(&updated).unwrap();
    let listed = reopened.list_by_day("2026-11-10").unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].content, "revised summary");

    // Delete removes the row; deleting again is a no-op false.
    assert!(repo.delete("s1").unwrap());
    assert!(reopened.list_by_day("2026-11-10").unwrap().is_empty());
    assert!(!repo.delete("s1").unwrap());
    assert_eq!(reopened.count().unwrap(), 0);
}

#[tokio::test]
async fn token_budget_trims_persisted_summary() {
    let (_dir, db) = test_db("budget");
    let svc = ShortTermMemoryService::with_shared_providers(
        db.clone(),
        Arc::new(Mutex::new(HashMap::new())),
        ShortTermMemoryConfig {
            window_size: 3,
            token_budget_per_day: 5,
            max_days: 365,
        },
    );
    svc.register_client(
        "mock",
        Arc::new(MockProvider::new("one two three four five six seven")),
    );

    let session = seed_session(
        &db,
        "s1",
        &[("user", "some content here", 1_700_000_000_000)],
    );

    let summary = svc
        .summarize_day_scoped(
            "2026-11-10",
            &[session],
            "mock",
            ProviderConfig::default(),
            "mock-model",
            &SummaryScope::all(),
        )
        .await
        .unwrap();

    assert!(estimate_tokens_by_words(&summary.content) <= 5);
    assert_eq!(
        summary.token_estimate,
        i64::try_from(estimate_tokens_by_words(&summary.content)).unwrap()
    );

    let stored = SummaryRepo::new(db).list_by_day("2026-11-10").unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].content, summary.content);

    // Constant and max-source-chars are valid public exports.
    assert_eq!(MAX_SOURCE_CHARS_PER_DAY, 24_000);
}

#[test]
fn scope_isolation_and_session_matching() {
    let (_dir, db) = test_db("scope");
    let repo = SummaryRepo::new(db.clone());

    let global_scope = SummaryScope::all();
    let hero_u1 = SummaryScope {
        character_id: Some("hero".to_string()),
        universe_id: Some("u1".to_string()),
    };
    let villain_u2 = SummaryScope {
        character_id: Some("villain".to_string()),
        universe_id: Some("u2".to_string()),
    };

    repo.insert(&StoredSummary {
        id: "g".to_string(),
        day: "2026-11-10".to_string(),
        content: "global fact".to_string(),
        source_session_ids: vec![],
        token_estimate: 1,
        created_at: 1,
        character_id: None,
        universe_id: None,
    })
    .unwrap();
    repo.insert(&StoredSummary {
        id: "h".to_string(),
        day: "2026-11-10".to_string(),
        content: "hero fact".to_string(),
        source_session_ids: vec![],
        token_estimate: 1,
        created_at: 1,
        character_id: Some("hero".to_string()),
        universe_id: Some("u1".to_string()),
    })
    .unwrap();
    repo.insert(&StoredSummary {
        id: "v".to_string(),
        day: "2026-11-10".to_string(),
        content: "villain fact".to_string(),
        source_session_ids: vec![],
        token_estimate: 1,
        created_at: 1,
        character_id: Some("villain".to_string()),
        universe_id: Some("u2".to_string()),
    })
    .unwrap();

    // Store semantics: all-None scope imposes no filter, sees every row.
    let g = repo.list_recent_scoped(10, &global_scope).unwrap();
    assert_eq!(g.len(), 3);

    // Hero scope sees global + hero/u1 rows, not villain/u2.
    let h = repo.list_recent_scoped(10, &hero_u1).unwrap();
    assert_eq!(h.len(), 2);
    assert!(h.iter().any(|r| r.content == "global fact"));
    assert!(h.iter().any(|r| r.content == "hero fact"));
    assert!(!h.iter().any(|r| r.content == "villain fact"));

    // Villain scope sees global + villain/u2 rows, not hero/u1.
    let v = repo.list_recent_scoped(10, &villain_u2).unwrap();
    assert_eq!(v.len(), 2);
    assert!(v.iter().any(|r| r.content == "global fact"));
    assert!(v.iter().any(|r| r.content == "villain fact"));
    assert!(!v.iter().any(|r| r.content == "hero fact"));

    // session_scope reads session metadata; session_matches_scope compares.
    let hero_session = seed_session(&db, "hero-s", &[("user", "chat", 1_700_000_000_000)]);
    let hero_session_meta = StoredSession {
        metadata: serde_json::json!({"characterId": "hero", "universeId": "u1"}),
        ..hero_session.clone()
    };
    SessionRepo::new(db.clone())
        .update(&hero_session.id, None, Some(&hero_session_meta.metadata))
        .unwrap();
    let scoped = session_scope(&hero_session_meta);
    assert_eq!(scoped.character_id, Some("hero".to_string()));
    assert_eq!(scoped.universe_id, Some("u1".to_string()));
    assert!(session_matches_scope(&hero_session_meta, &hero_u1));
    assert!(!session_matches_scope(&hero_session_meta, &villain_u2));

    // Unscoped session matches only the all-None scope.
    let plain = seed_session(&db, "plain", &[("user", "chat", 1_700_000_000_000)]);
    assert_eq!(session_scope(&plain), SummaryScope::all());
    assert!(session_matches_scope(&plain, &SummaryScope::all()));
    assert!(!session_matches_scope(&plain, &hero_u1));
}

#[test]
fn day_key_and_bucketing() {
    // Alias parity across timestamps including negatives.
    for ts in [0i64, 1_700_000_000_000, 86_400_000, -86_400_000] {
        assert_eq!(local_day_key(ts), format_local_day_key(ts), "ts={ts}");
    }

    // Deterministic UTC formatting.
    std::env::set_var("TZ", "UTC");
    assert_eq!(format_local_day_key(1_700_000_000_000), "2023-11-14");

    // Bucketing: roles/blanks filtered, messages merged per session, days sorted.
    let (_dir, db) = test_db("buckets");
    let s1 = seed_session(
        &db,
        "s1",
        &[
            ("user", "first", 1_700_000_000_000),
            ("assistant", "second", 1_700_000_000_000),
        ],
    );
    let s2 = seed_session(&db, "s2", &[("user", "third-day", 1_700_172_800_000)]);

    let buckets: Vec<(DayKey, Vec<SessionBucket>)> = bucket_sessions_by_day(&[s2, s1], &|id| {
        MessageRepo::new(db.clone()).list(id).unwrap_or_default()
    });
    assert_eq!(buckets.len(), 2);
    assert_eq!(buckets[0].0, "2023-11-14");
    assert_eq!(buckets[0].1.len(), 1);
    assert_eq!(buckets[0].1[0].session.id, "s1");
    assert_eq!(buckets[0].1[0].messages.len(), 2);
    assert_eq!(buckets[1].0, format_local_day_key(1_700_172_800_000));
    assert_eq!(buckets[1].1.len(), 1);
    assert_eq!(buckets[1].1[0].session.id, "s2");

    // Empty input yields empty.
    assert!(bucket_sessions_by_day(&[], &|_| Vec::new()).is_empty());

    std::env::remove_var("TZ");
}

#[tokio::test]
async fn summarize_day_errors_on_empty_and_invalid() {
    let (_dir, db) = test_db("errors");
    let svc = ShortTermMemoryService::new(db.clone());

    // Empty session slice: no provider call, error.
    svc.register_client("mock", Arc::new(MockProvider::new("unused")));
    let err = svc
        .summarize_day_scoped(
            "2026-11-10",
            &[],
            "mock",
            ProviderConfig::default(),
            "mock-model",
            &SummaryScope::all(),
        )
        .await
        .unwrap_err();
    assert!(format!("{err:#}").contains("no summarizable"));

    // Bad day key: error.
    let session = seed_session(&db, "s2", &[("user", "hi", 1_700_000_000_000)]);
    let err = svc
        .summarize_day_scoped(
            "not-a-day",
            std::slice::from_ref(&session),
            "mock",
            ProviderConfig::default(),
            "mock-model",
            &SummaryScope::all(),
        )
        .await
        .unwrap_err();
    assert!(format!("{err:#}").contains("day must be a YYYY-MM-DD key"));

    // Unknown provider: error.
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
async fn prune_and_rebuild_today_counters() {
    let (_dir, db) = test_db("prune");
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

    // RebuildResult shape is a valid public export.
    let _counts = RebuildResult {
        created: 1,
        updated: 0,
        skipped: 0,
        pruned: 2,
    };
}
