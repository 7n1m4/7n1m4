// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Memory services: short-term daily summaries and the append-only text
//! journal.
//!
//! Ported from the deleted Electron stage-ui stores
//! (`packages/stage-ui/src/stores/memory-short-term.ts` and
//! `memory-text-journal.ts`, web-death C3, `f40c2d277`) to typed Rust on top
//! of `airi-store`.
//!
//! Lane ownership (P7):
//!
//! - [`short_term`] / [`journal`]: **lane ①** (`p7-memory-journal`) —
//!   persistence for daily summaries and the text journal (tables `summaries`
//!   and `journal_entries`, migration v2).
//! - [`embedding`] / [`retrieval`]: **lane ②** (`p7-retrieval`) — the
//!   embeddings client, the hybrid retrieval index (table `memory_embeddings`,
//!   migration v3), the 5W query hooks, the indexing pipeline, and the
//!   chat-context prompt-block builder.
//!
//! Boundary between the lanes: lane ① owns the `summaries` / `journal_entries`
//! tables (including `journal_entries.embedding`, which lane ① writes as a
//! NULL-by-default JSON-array column). Lane ② keeps its own retrieval index
//! in `memory_embeddings` and never writes lane ① tables. Journal append
//! indexes text and supplied vectors atomically in
//! `journal_entries.embedding`; prompt retrieval reads that live index.
//!
//! Not in scope (P9): lifetime artifacts, echo chips, event-log/ledger, and
//! LLM-powered 5W analysis (the 5W hook is an extractive placeholder).

pub mod echo;
pub mod embedding;
pub mod journal;
pub mod retrieval;
pub mod short_term;

pub use echo::{EchoChip, EchoService};
pub use journal::{JournalKind, TextJournalService};
pub use short_term::{
    bucket_sessions_by_day, format_local_day_key, local_day_key, session_matches_scope,
    session_scope, DayKey, SessionBucket,
};
pub use short_term::{RebuildResult, ShortTermMemoryConfig, ShortTermMemoryService};

#[cfg(test)]
mod tdd_w071_tests {
    use super::*;
    use anima_store::{
        Database, StoredMessage, StoredSession, StoredSummary, SummaryRepo, SummaryScope,
    };

    fn test_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("facade.sqlite")).expect("open db");
        (dir, db)
    }

    fn session(id: &str, metadata: serde_json::Value) -> StoredSession {
        StoredSession {
            id: id.to_string(),
            title: format!("title-{id}"),
            created_at: 0,
            updated_at: 0,
            metadata,
        }
    }

    fn message(
        id: &str,
        session_id: &str,
        role: &str,
        content: &str,
        created_at: i64,
    ) -> StoredMessage {
        StoredMessage {
            id: id.to_string(),
            session_id: session_id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            created_at,
            metadata: serde_json::json!({}),
        }
    }

    fn summary(id: &str, day: &str, content: &str) -> StoredSummary {
        StoredSummary {
            id: id.to_string(),
            day: day.to_string(),
            content: content.to_string(),
            source_session_ids: Vec::new(),
            token_estimate: 1,
            created_at: 1,
            character_id: None,
            universe_id: None,
        }
    }

    fn chip(id: &str, character_id: &str, chip_json: &str, universe_id: Option<&str>) -> EchoChip {
        EchoChip {
            id: id.to_string(),
            character_id: character_id.to_string(),
            chip_json: chip_json.to_string(),
            universe_id: universe_id.map(str::to_string),
            created_at: 7,
        }
    }

    #[test]
    fn journal_kind_wire_strings_match_store_whitelist() {
        assert_eq!(JournalKind::Note.as_str(), "note");
        assert_eq!(JournalKind::Dream.as_str(), "dream");
        assert_eq!(JournalKind::Milestone.as_str(), "milestone");
        assert_eq!(JournalKind::Summary.as_str(), "summary");

        // The same strings are what the store accepts; a kind outside the
        // whitelist is rejected, so the two sides cannot drift silently.
        let (_dir, db) = test_db();
        let journal = TextJournalService::new(db);
        for kind in [
            JournalKind::Note,
            JournalKind::Dream,
            JournalKind::Milestone,
            JournalKind::Summary,
        ] {
            journal
                .append(kind, &format!("entry for {}", kind.as_str()))
                .expect("store accepts every journal kind");
        }
        assert_eq!(journal.count().expect("journal count"), 4);
    }

    #[test]
    fn three_facade_services_share_one_db_without_cross_table_interference() {
        let (_dir, db) = test_db();
        let journal = TextJournalService::new(db.clone());
        let echoes = EchoService::new(db.clone());
        let stmm = ShortTermMemoryService::with_shared_providers(
            db.clone(),
            std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ShortTermMemoryConfig {
                window_size: 1,
                token_budget_per_day: 42,
                max_days: 9,
            },
        );
        assert_eq!(
            stmm.config(),
            ShortTermMemoryConfig {
                window_size: 1,
                token_budget_per_day: 42,
                max_days: 9,
            }
        );

        journal
            .append(JournalKind::Note, "facade note")
            .expect("journal append");
        echoes
            .upsert(&chip("c1", "char-a", "{\"k\":1}", Some("uni-1")))
            .expect("echo upsert");
        SummaryRepo::new(db.clone())
            .insert(&summary("sum1", "2024-01-01", "global summary"))
            .expect("summary insert");

        assert_eq!(journal.count().expect("journal count"), 1);
        assert_eq!(
            journal.list_recent(10).expect("journal list")[0].content,
            "facade note"
        );
        let listed = echoes.list("char-a").expect("echo list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].chip_json, "{\"k\":1}");
        assert_eq!(listed[0].created_at, 7);
        let rows = SummaryRepo::new(db.clone())
            .list_by_day("2024-01-01")
            .expect("summary list");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].content, "global summary");

        // Deleting from one facade service must leave the other tables intact.
        assert!(echoes.delete("c1").expect("echo delete"));
        assert!(!echoes.delete("c1").expect("echo delete again"));
        assert_eq!(journal.count().expect("journal count after delete"), 1);
        assert_eq!(
            SummaryRepo::new(db.clone())
                .list_by_day("2024-01-01")
                .expect("summary list after delete")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn rebuild_today_on_empty_db_with_blank_provider_returns_zero_counts() {
        // rebuild_today computes a local day key; hold the shared TZ lock so
        // a concurrent TZ mutator cannot shift the local day mid-test.
        let _tz = super::short_term::tz::TzGuard::hold();
        let (_dir, db) = test_db();
        let stmm = ShortTermMemoryService::new(db);
        let result = stmm
            .rebuild_today("", anima_llm::ProviderConfig::default(), "unused-model")
            .await
            .expect("rebuild empty db");
        assert_eq!(
            result,
            RebuildResult {
                created: 0,
                updated: 0,
                skipped: 0,
                pruned: 0,
            }
        );
    }

    #[test]
    fn day_key_alias_agrees_and_bucketing_filters_and_sorts() {
        // Day-key assertions depend on the process timezone; hold the shared
        // TZ lock so a concurrent TZ mutator cannot shift keys mid-test.
        let _tz = super::short_term::tz::TzGuard::hold();
        let t0 = 1_700_000_000_000_i64;
        let alias: DayKey = local_day_key(t0);
        assert_eq!(alias, format_local_day_key(t0));
        assert_eq!(alias.len(), 10);
        assert_eq!(&alias[4..5], "-");
        assert_eq!(&alias[7..8], "-");

        let s1 = session("s1", serde_json::json!({}));
        let s2 = session("s2", serde_json::json!({}));
        let by_session = |id: &str| -> Vec<StoredMessage> {
            match id {
                "s1" => vec![
                    message("s1-m0", "s1", "user", "hello", t0),
                    message("s1-m1", "s1", "system", "noise", t0),
                    message("s1-m2", "s1", "assistant", "   ", t0),
                    message("s1-m3", "s1", "user", "a week later", t0 + 7 * 86_400_000),
                ],
                "s2" => vec![message("s2-m0", "s2", "assistant", "other", t0)],
                _ => Vec::new(),
            }
        };

        let buckets: Vec<(DayKey, Vec<SessionBucket>)> =
            bucket_sessions_by_day(&[s1, s2], &by_session);
        assert_eq!(buckets.len(), 2);
        assert!(buckets[0].0 < buckets[1].0, "days are sorted ascending");
        // System and blank messages are dropped; both sessions share day one.
        assert_eq!(buckets[0].1.len(), 2);
        assert!(buckets[0].1.iter().all(|b| b.messages.len() == 1));
        assert_eq!(buckets[1].1.len(), 1);
        assert_eq!(buckets[1].1[0].session.id, "s1");
        assert_eq!(buckets[1].1[0].messages[0].content, "a week later");

        assert!(bucket_sessions_by_day(&[], &by_session).is_empty());
    }

    #[test]
    fn session_scope_trims_ignores_non_strings_and_matches() {
        let scoped = session(
            "scoped",
            serde_json::json!({"characterId": "  ch-1 ", "universeId": " uni-9 "}),
        );
        let scope = session_scope(&scoped);
        assert_eq!(scope.character_id.as_deref(), Some("ch-1"));
        assert_eq!(scope.universe_id.as_deref(), Some("uni-9"));

        let junk = session(
            "junk",
            serde_json::json!({"characterId": 42, "universeId": "   "}),
        );
        assert_eq!(session_scope(&junk), SummaryScope::all());

        let exact = SummaryScope {
            character_id: Some("ch-1".to_string()),
            universe_id: Some("uni-9".to_string()),
        };
        assert!(session_matches_scope(&scoped, &exact));
        assert!(!session_matches_scope(&scoped, &SummaryScope::all()));

        let other_uni = SummaryScope {
            character_id: Some("ch-1".to_string()),
            universe_id: Some("uni-other".to_string()),
        };
        assert!(!session_matches_scope(&scoped, &other_uni));

        let unscoped = session("legacy", serde_json::json!({}));
        assert!(session_matches_scope(&unscoped, &SummaryScope::all()));
        assert!(!session_matches_scope(&unscoped, &exact));
    }

    #[test]
    fn stmm_context_via_facade_respects_budget_and_empty_input() {
        let (_dir, db) = test_db();
        let svc = ShortTermMemoryService::new(db.clone());
        assert_eq!(svc.build_context_from_day_rows(&[], &[]), "");

        let row = summary("sum1", "2024-01-01", "global summary");
        let ctx = svc.build_context_from_day_rows(&["2024-01-01".to_string()], &[vec![row]]);
        assert!(ctx.contains("[PAST CONTINUITY / DAILY SUMMARIES]"));
        assert!(ctx.contains("Date: 2024-01-01"));
        assert!(ctx.contains("global summary"));

        let tight = ShortTermMemoryService::with_shared_providers(
            db,
            std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ShortTermMemoryConfig {
                token_budget_per_day: 5,
                ..ShortTermMemoryConfig::default()
            },
        );
        let bulky = summary(
            "sum2",
            "2024-01-01",
            "one two three four five six seven eight nine ten",
        );
        assert_eq!(
            tight.build_context_from_day_rows(&["2024-01-01".to_string()], &[vec![bulky]]),
            ""
        );
    }
}
