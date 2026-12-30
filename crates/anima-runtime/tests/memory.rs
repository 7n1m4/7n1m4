// SPDX-License-Identifier: MIT

use anima_core::memory::embedding::{Embedder, EmbeddingError};
use anima_core::memory::JournalKind;
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::memory::{
    MemoryCancellation, MemoryError, MemoryScope, MemorySource, RetrievalResult,
};
use anima_runtime::{AppEvent, ProfilePaths, Runtime, RuntimeError};
use anima_store::{
    Database, MemoryEmbeddingRecord, MemoryEmbeddingRepo, StoredEchoChip, StoredSummary,
};
use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn scope(character: &str, universe: Option<&str>) -> MemoryScope {
    MemoryScope::new(Some(character), universe).unwrap()
}

fn summary(id: &str, content: &str, scope: &MemoryScope) -> StoredSummary {
    StoredSummary {
        id: id.into(),
        day: "2026-11-26".into(),
        content: content.into(),
        source_session_ids: vec!["source-session".into()],
        token_estimate: 12,
        created_at: 1_700_000_000_123,
        character_id: scope.character_id().map(str::to_owned),
        universe_id: scope.universe_id().map(str::to_owned),
    }
}

fn chip(id: &str, payload: &str, scope: &MemoryScope, created_at: i64) -> StoredEchoChip {
    StoredEchoChip {
        id: id.into(),
        character_id: scope.character_id().unwrap().into(),
        universe_id: scope.universe_id().map(str::to_owned),
        chip_json: payload.into(),
        created_at,
    }
}

fn ids(rows: &[anima_store::StoredJournalEntry]) -> Vec<&str> {
    rows.iter().map(|row| row.id.as_str()).collect()
}

fn available(result: RetrievalResult) -> Vec<anima_core::memory::retrieval::RetrievedMemory> {
    match result {
        RetrievalResult::Available(rows) => rows,
        RetrievalResult::Unavailable => panic!("configured retrieval must not become unavailable"),
    }
}

#[derive(Default)]
struct RecordingEmbedder {
    calls: Mutex<Vec<Vec<String>>>,
    fail: bool,
}

#[async_trait]
impl Embedder for RecordingEmbedder {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        self.calls.lock().unwrap().push(texts.to_vec());
        if self.fail {
            Err(EmbeddingError::InvalidConfig(
                "fixture provider unavailable".into(),
            ))
        } else {
            Ok(texts.iter().map(|_| vec![1.0, 0.0]).collect())
        }
    }
}

#[tokio::test]
async fn journal_scope_search_and_explicit_delete_survive_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let a = scope("aria", Some("observatory"));
    let other_universe = scope("aria", Some("market"));
    let b = scope("bea", Some("observatory"));
    let global = MemoryScope::default();
    let text = "  メモ: Met Aria at the observatory\n星を見る  ";
    let first = h
        .append_journal(
            a.clone(),
            JournalKind::Note,
            text.into(),
            Some(vec![1.0, 0.0]),
        )
        .await
        .unwrap();
    let survivor = h
        .append_journal(
            a.clone(),
            JournalKind::Milestone,
            "A quiet milestone".into(),
            None,
        )
        .await
        .unwrap();
    assert!(!first.is_empty());
    assert!(!survivor.is_empty());
    assert_ne!(first, survivor);
    let foreign = h
        .append_journal(
            b.clone(),
            JournalKind::Note,
            "Bea's observatory".into(),
            None,
        )
        .await
        .unwrap();
    let market = h
        .append_journal(
            other_universe.clone(),
            JournalKind::Dream,
            "Aria at the market".into(),
            None,
        )
        .await
        .unwrap();
    let legacy = h
        .append_journal(
            global.clone(),
            JournalKind::Summary,
            "legacy global record".into(),
            None,
        )
        .await
        .unwrap();

    let found = h
        .search_journal(a.clone(), "メモ", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert!(!found.truncated);
    assert_eq!(ids(&found.entries), vec![first.as_str()]);
    let row = &found.entries[0];
    assert_eq!(row.content, text);
    assert_eq!(row.kind, "note");
    assert_eq!(row.character_id.as_deref(), Some("aria"));
    assert_eq!(row.universe_id.as_deref(), Some("observatory"));
    assert_eq!(row.created_at, row.updated_at);
    assert!(row.created_at > 0);
    assert!(
        row.embedding.is_none(),
        "query results do not expose vectors"
    );
    assert!(h
        .search_journal(b.clone(), "メモ", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries
        .is_empty());
    assert!(!h.delete_journal(a.clone(), &foreign).await.unwrap());
    assert!(!h
        .delete_journal(other_universe.clone(), &first)
        .await
        .unwrap());
    assert!(h.delete_journal(a.clone(), &first).await.unwrap());
    assert!(!h.delete_journal(a.clone(), &first).await.unwrap());
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = Runtime::open(paths).unwrap();
    let h = reopened.handle();
    let rows = h
        .search_journal(a, "", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(ids(&rows.entries), vec![survivor.as_str()]);
    let rows = h
        .search_journal(b, "", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(ids(&rows.entries), vec![foreign.as_str()]);
    let rows = h
        .search_journal(other_universe, "", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(ids(&rows.entries), vec![market.as_str()]);
    assert_eq!(rows.entries[0].content, "Aria at the market");
    assert_eq!(rows.entries[0].kind, "dream");
    let rows = h
        .search_journal(global, "", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(ids(&rows.entries), vec![legacy.as_str()]);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn journal_queries_are_independent_and_blank_query_restores_scoped_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a1 = scope("A", Some("u1"));
    let a2 = scope("A", Some("u2"));
    let b = scope("c2", Some("u1"));
    let lantern = h
        .append_journal(
            a1.clone(),
            JournalKind::Note,
            "lantern at home".into(),
            None,
        )
        .await
        .unwrap();
    let tea = h
        .append_journal(a1.clone(), JournalKind::Note, "green tea".into(), None)
        .await
        .unwrap();
    let telescope = h
        .append_journal(a2, JournalKind::Note, "telescope".into(), None)
        .await
        .unwrap();
    let foreign = h
        .append_journal(b.clone(), JournalKind::Note, "foreign lantern".into(), None)
        .await
        .unwrap();
    let universe_only = MemoryScope::new(None, Some("u1")).unwrap();
    let legacy = h
        .append_journal(
            universe_only.clone(),
            JournalKind::Note,
            "legacy universe entry".into(),
            None,
        )
        .await
        .unwrap();
    let other_b_universe = h
        .append_journal(
            scope("c2", Some("u2")),
            JournalKind::Note,
            "foreign lantern in u2".into(),
            None,
        )
        .await
        .unwrap();
    let mut expected = vec![other_b_universe.clone()];
    for index in 0..49 {
        expected.push(
            h.append_journal(
                scope("c2", Some("u2")),
                JournalKind::Note,
                format!("independent entry {index}"),
                None,
            )
            .await
            .unwrap(),
        );
    }
    expected.reverse();
    let first = h
        .search_journal(universe_only, "", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(ids(&first.entries), [legacy.as_str()]);
    assert!(first.entries[0].character_id.is_none());
    assert_eq!(first.entries[0].universe_id.as_deref(), Some("u1"));
    let second = h
        .search_journal(scope("c2", None), "", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(second.entries.len(), 50);
    assert_eq!(
        ids(&second.entries),
        expected.iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert!(second
        .entries
        .iter()
        .all(|row| row.character_id.as_deref() == Some("c2")
            && row.universe_id.as_deref() == Some("u2")));
    let found = h
        .search_journal(a1.clone(), " LANTERN ", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(ids(&found.entries), vec![lantern.as_str()]);
    let found = h
        .search_journal(
            scope("c2", None),
            "lantern",
            None,
            MemoryCancellation::default(),
        )
        .await
        .unwrap();
    assert_eq!(
        ids(&found.entries),
        vec![other_b_universe.as_str(), foreign.as_str()]
    );
    assert!(found
        .entries
        .iter()
        .all(|row| row.character_id.as_deref() == Some("c2")));
    assert_eq!(found.entries[0].universe_id.as_deref(), Some("u2"));
    assert_eq!(found.entries[1].universe_id.as_deref(), Some("u1"));
    let found = h
        .search_journal(a1, " \t ", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(ids(&found.entries), vec![tea.as_str(), lantern.as_str()]);
    let found = h
        .search_journal(scope("A", None), "", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(
        ids(&found.entries),
        vec![telescope.as_str(), tea.as_str(), lantern.as_str()]
    );
    let missing = h
        .search_journal(
            scope("C", None),
            "lantern",
            None,
            MemoryCancellation::default(),
        )
        .await
        .unwrap();
    assert!(missing.entries.is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn journal_scan_finds_old_match_and_filters_scope_before_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        tx.execute("insert into journal_entries (id,kind,content,embedding,created_at,updated_at,character_id,universe_id) values ('needle','note','Old NEEDLE at the observatory','[1,0]',1,1,'A','u1')", [])?;
        tx.execute("with recursive n(x) as (values(1) union all select x+1 from n where x<1005) insert into journal_entries (id,kind,content,created_at,updated_at,character_id,universe_id) select 'new-'||x,'note','ordinary newer record',x+1,x+1,'A','u1' from n", [])?;
        tx.execute("insert into journal_entries (id,kind,content,created_at,updated_at,character_id,universe_id) values ('foreign','note','foreign needle',9999,9999,'B','u1')", [])?;
        tx.commit()?;
        Ok(())
    }).unwrap();
    drop(db);
    let runtime = Runtime::open(paths).unwrap();
    let found = runtime
        .handle()
        .search_journal(
            scope("A", Some("u1")),
            "needle",
            Some(1),
            MemoryCancellation::default(),
        )
        .await
        .unwrap();
    assert!(!found.truncated);
    assert_eq!(ids(&found.entries), vec!["needle"]);
    assert_eq!(found.entries[0].content, "Old NEEDLE at the observatory");
    assert!(found.entries[0].embedding.is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_batch_is_atomic_authoritative_and_durable() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let a = scope("aria", Some("u1"));
    let mut events = h.subscribe();
    let original = summary("m1", "Old summary", &a);
    let survivor = summary("keep", "Retained summary", &a);
    assert_eq!(
        h.upsert_summaries(a.clone(), vec![original.clone(), survivor.clone()])
            .await
            .unwrap(),
        2
    );
    assert!(matches!(
        events.try_recv().unwrap(),
        AppEvent::MemoryChanged
    ));
    let mut replacement = summary("m1", "New authoritative summary", &a);
    replacement.day = "2026-11-27".into();
    replacement.created_at = 1_700_000_000_456;
    replacement.source_session_ids = vec!["s2".into(), "s3".into()];
    replacement.token_estimate = 21;
    assert_eq!(
        h.upsert_summaries(a.clone(), vec![replacement.clone()])
            .await
            .unwrap(),
        1
    );
    assert!(matches!(
        events.try_recv().unwrap(),
        AppEvent::MemoryChanged
    ));
    let mut invalid = summary("bad", "private text must not appear in an error", &a);
    invalid.day = "27-11-2026".into();
    let error = h
        .upsert_summaries(a.clone(), vec![original, invalid])
        .await
        .unwrap_err();
    assert!(matches!(error, MemoryError::InvalidSummary { index: 1 }));
    assert!(!error.to_string().contains("private text"));
    assert!(!error.to_string().contains("27-11-2026"));
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert_eq!(
        h.summaries(a.clone(), None).await.unwrap(),
        vec![replacement.clone(), survivor]
    );
    assert!(!h
        .delete_summary(scope("bea", Some("u1")), "m1")
        .await
        .unwrap());
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert!(h.delete_summary(a.clone(), "keep").await.unwrap());
    assert!(!h.delete_summary(a.clone(), "keep").await.unwrap());
    assert!(matches!(
        events.try_recv().unwrap(),
        AppEvent::MemoryChanged
    ));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(
        reopened.handle().summaries(a, None).await.unwrap(),
        vec![replacement]
    );
    reopened.shutdown().await.unwrap();
}

fn day_one(content: &str, source: &str, token_estimate: i64, created_at: i64) -> StoredSummary {
    StoredSummary {
        id: "summary-1".into(),
        day: "2026-11-25".into(),
        content: content.into(),
        source_session_ids: vec![source.into()],
        token_estimate,
        created_at,
        character_id: None,
        universe_id: None,
    }
}

#[tokio::test]
async fn summary_edit_rejects_competing_text_and_metadata_without_disturbing_another_day() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = MemoryScope::default();
    let mut previous = day_one("Stale day one", "s1", 3, 1_764_000_000_000_000);
    let other = StoredSummary {
        id: "summary-2".into(),
        day: "2026-11-26".into(),
        content: "Distinct day two".into(),
        source_session_ids: vec!["s2".into()],
        token_estimate: 4,
        created_at: 1_764_086_400_000_000,
        character_id: None,
        universe_id: None,
    };
    h.upsert_summaries(owner.clone(), vec![previous.clone(), other.clone()])
        .await
        .unwrap();
    assert_eq!(
        h.summaries(owner.clone(), None).await.unwrap(),
        [other.clone(), previous.clone()]
    );
    // After the first refresh, each competing write changes just one field.
    for next in [
        day_one("Fresh day one", "s3", 3, 1_764_000_060_000_000),
        day_one("Updated text", "s3", 3, 1_764_000_060_000_000),
        day_one("Updated text", "s4", 3, 1_764_000_060_000_000),
        day_one("Updated text", "s4", 8, 1_764_000_060_000_000),
        day_one("Updated text", "s4", 8, 1_764_000_060_000_001),
    ] {
        assert_eq!(
            h.upsert_summaries(owner.clone(), vec![next.clone()])
                .await
                .unwrap(),
            1
        );
        let mut events = h.subscribe();
        assert_eq!(
            h.edit_summary(owner.clone(), previous, next.day.clone(), "my draft".into())
                .await
                .unwrap(),
            None
        );
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        assert_eq!(
            h.summaries(owner.clone(), None).await.unwrap(),
            [other.clone(), next.clone()]
        );
        previous = next;
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_edit_cannot_retarget_a_replaced_global_row_or_resurrect_a_deletion() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let owner = MemoryScope::default();
    let old = day_one("Old summary", "s1", 2, 1_764_000_000_000_000);
    let new = day_one("New summary", "s1", 3, 1_764_000_000_000_001);
    for row in [&old, &new] {
        assert_eq!(
            h.upsert_summaries(owner.clone(), vec![row.clone()])
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            h.summaries(owner.clone(), None).await.unwrap(),
            std::slice::from_ref(row)
        );
    }
    let other = scope("aria", Some("observatory"));
    let mut events = h.subscribe();
    assert!(matches!(
        h.edit_summary(other.clone(), new.clone(), new.day.clone(), "stolen".into())
            .await,
        Err(MemoryError::ForeignScope)
    ));
    for forged in [
        scope("aria", None),
        MemoryScope::new(None, Some("observatory")).unwrap(),
    ] {
        let relabeled = StoredSummary {
            character_id: forged.character_id().map(str::to_owned),
            universe_id: forged.universe_id().map(str::to_owned),
            ..new.clone()
        };
        assert_eq!(
            h.edit_summary(forged, relabeled, new.day.clone(), "stolen".into())
                .await
                .unwrap(),
            None
        );
    }
    assert_eq!(
        h.edit_summary(owner.clone(), old, new.day.clone(), "stale".into())
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        h.summaries(owner.clone(), None).await.unwrap(),
        std::slice::from_ref(&new)
    );
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert!(h.delete_summary(owner.clone(), &new.id).await.unwrap());
    assert!(matches!(
        events.try_recv().unwrap(),
        AppEvent::MemoryChanged
    ));
    assert_eq!(
        h.edit_summary(owner.clone(), new, "2026-11-25".into(), "late draft".into())
            .await
            .unwrap(),
        None
    );
    assert!(h.summaries(owner, None).await.unwrap().is_empty());
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_globals_are_visible_but_foreign_or_global_ids_cannot_be_overwritten() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let global = MemoryScope::default();
    let a1 = scope("A", Some("u1"));
    let a2 = scope("A", Some("u2"));
    let b = scope("B", Some("u1"));
    let global_row = summary("global", "global continuity", &global);
    let foreign = summary("b", "foreign continuity", &b);
    h.upsert_summaries(global.clone(), vec![global_row.clone()])
        .await
        .unwrap();
    h.upsert_summaries(a1.clone(), vec![summary("a1", "first universe", &a1)])
        .await
        .unwrap();
    h.upsert_summaries(a2.clone(), vec![summary("a2", "second universe", &a2)])
        .await
        .unwrap();
    h.upsert_summaries(b.clone(), vec![foreign.clone()])
        .await
        .unwrap();
    let visible = h.summaries(a1.clone(), None).await.unwrap();
    assert_eq!(
        visible.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        vec!["a1", "global"]
    );
    assert_eq!(
        h.summaries(global.clone(), None).await.unwrap(),
        vec![global_row.clone()]
    );
    for id in ["b", "global"] {
        let error = h
            .upsert_summaries(
                a1.clone(),
                vec![
                    summary("new", "must roll back", &a1),
                    summary(id, "stolen", &a1),
                ],
            )
            .await
            .unwrap_err();
        assert!(matches!(error, MemoryError::ForeignScope));
        assert!(!h.delete_summary(a1.clone(), id).await.unwrap());
    }
    let mismatched = summary("mismatch", "wrong requested scope", &b);
    assert!(matches!(
        h.upsert_summaries(a1.clone(), vec![mismatched]).await,
        Err(MemoryError::ForeignScope)
    ));
    assert!(!h
        .summaries(a1, None)
        .await
        .unwrap()
        .iter()
        .any(|r| r.id == "new"));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let h = reopened.handle();
    assert_eq!(
        h.summaries(b, None).await.unwrap(),
        vec![foreign, global_row]
    );
    let visible = h.summaries(a2, None).await.unwrap();
    assert_eq!(
        visible.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        vec!["a2", "global"]
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_validation_applies_before_writes_and_accepts_exact_boundaries() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope("A", Some("u"));
    let base = summary("valid", "summary", &a);
    let mut invalid = Vec::new();
    let mut row = base.clone();
    row.id.clear();
    invalid.push(row);
    let mut row = base.clone();
    row.id = "x".repeat(257);
    invalid.push(row);
    let mut row = base.clone();
    row.day = "2026/11/26".into();
    invalid.push(row);
    let mut row = base.clone();
    row.day = "25-11-2026".into();
    invalid.push(row);
    let mut row = base.clone();
    row.content = " \n\t".into();
    invalid.push(row);
    let mut row = base.clone();
    row.content = "x".repeat(64 * 1024 + 1);
    invalid.push(row);
    for bad in invalid {
        assert!(matches!(
            h.upsert_summaries(a.clone(), vec![base.clone(), bad]).await,
            Err(MemoryError::InvalidSummary { index: 1 })
        ));
        assert!(h.summaries(a.clone(), None).await.unwrap().is_empty());
    }
    assert!(matches!(
        h.upsert_summaries(a.clone(), Vec::new()).await,
        Err(MemoryError::InvalidBatch)
    ));
    assert!(matches!(
        h.upsert_summaries(a.clone(), vec![base; 101]).await,
        Err(MemoryError::InvalidBatch)
    ));
    let mut boundary = summary(&"x".repeat(256), &"é".repeat(32 * 1024), &a);
    boundary.token_estimate = -9;
    boundary.created_at = 0;
    boundary.source_session_ids = (0..40).map(|n| format!("s{n}")).collect();
    h.upsert_summaries(a.clone(), vec![boundary.clone()])
        .await
        .unwrap();
    boundary.token_estimate = 0;
    boundary.source_session_ids.truncate(32);
    assert_eq!(h.summaries(a, None).await.unwrap(), vec![boundary]);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn summary_listing_has_finite_defaults_and_scope_precedes_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        tx.execute("with recursive n(x) as (values(1) union all select x+1 from n where x<600) insert into summaries (id,day,content,source_session_ids,token_estimate,created_at,character_id,universe_id) select 's-'||x,'2026-11-26','summary '||x,'[]',2,x,'A','u1' from n", [])?;
        tx.execute("insert into summaries (id,day,content,source_session_ids,token_estimate,created_at,character_id,universe_id) values ('foreign','2026-11-27','other character','[]',2,9999,'B','u1')", [])?;
        tx.commit()?;
        Ok(())
    }).unwrap();
    drop(db);
    let runtime = Runtime::open(paths).unwrap();
    let h = runtime.handle();
    let a = scope("A", Some("u1"));
    let recent = h.summaries(a.clone(), None).await.unwrap();
    assert_eq!(recent.len(), 50);
    assert_eq!(recent.first().unwrap().id, "s-600");
    assert_eq!(recent.last().unwrap().id, "s-551");
    let maximum = h.summaries(a.clone(), Some(usize::MAX)).await.unwrap();
    assert_eq!(maximum.len(), 500);
    assert_eq!(maximum.last().unwrap().id, "s-101");
    assert!(maximum
        .iter()
        .all(|r| r.character_id.as_deref() == Some("A")));
    assert_eq!(h.summaries(a, Some(0)).await.unwrap()[0].id, "s-600");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn echo_chips_preserve_opaque_payload_and_scope_and_delete_durably() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let a1 = scope("A", Some("u1"));
    let a2 = scope("A", Some("u2"));
    let global = scope("A", None);
    let b = scope("B", Some("u1"));
    let raw = " {\"content\":\"lantern glow\",\"type\":\"mood\",\"vendor\":[1,2]} \n";
    h.upsert_echo_chip(
        global.clone(),
        chip("legacy", "opaque, not JSON", &global, 10),
    )
    .await
    .unwrap();
    h.upsert_echo_chip(a1.clone(), chip("c1", raw, &a1, 20))
        .await
        .unwrap();
    h.upsert_echo_chip(a2.clone(), chip("c2", "paper boats", &a2, 30))
        .await
        .unwrap();
    h.upsert_echo_chip(b.clone(), chip("b", "foreign chip", &b, 40))
        .await
        .unwrap();
    let rows = h.echo_chips(a1.clone()).await.unwrap();
    assert_eq!(
        rows,
        vec![
            chip("c1", raw, &a1, 20),
            chip("legacy", "opaque, not JSON", &global, 10)
        ]
    );
    assert!(!h.delete_echo_chip(a1.clone(), "b").await.unwrap());
    assert!(!h.delete_echo_chip(a1.clone(), "legacy").await.unwrap());
    assert!(matches!(
        h.upsert_echo_chip(a1.clone(), chip("b", "stolen", &a1, 99))
            .await,
        Err(MemoryError::ForeignScope)
    ));
    assert!(matches!(
        h.upsert_echo_chip(a1.clone(), chip("different", "mismatched", &b, 99))
            .await,
        Err(MemoryError::ForeignScope)
    ));
    let replacement = chip("c1", "replacement payload", &a1, 21);
    h.upsert_echo_chip(a1.clone(), replacement.clone())
        .await
        .unwrap();
    assert_eq!(
        h.echo_chips(a1.clone()).await.unwrap(),
        vec![replacement, chip("legacy", "opaque, not JSON", &global, 10)]
    );
    assert!(h.delete_echo_chip(a1.clone(), "c1").await.unwrap());
    assert!(!h.delete_echo_chip(a1.clone(), "c1").await.unwrap());
    h.upsert_echo_chip(a1.clone(), chip("stamped", "stamp me", &a1, 0))
        .await
        .unwrap();
    let stamped = h.echo_chips(a1.clone()).await.unwrap().remove(0);
    assert_eq!(stamped.id, "stamped");
    assert!(stamped.created_at > 0);
    assert!(matches!(
        h.echo_chips(MemoryScope::default()).await,
        Err(MemoryError::CharacterRequired)
    ));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let h = reopened.handle();
    assert_eq!(
        h.echo_chips(a1).await.unwrap(),
        vec![stamped, chip("legacy", "opaque, not JSON", &global, 10)]
    );
    assert_eq!(
        h.echo_chips(a2.clone()).await.unwrap(),
        vec![
            chip("c2", "paper boats", &a2, 30),
            chip("legacy", "opaque, not JSON", &global, 10)
        ]
    );
    assert_eq!(
        h.echo_chips(b.clone()).await.unwrap(),
        vec![chip("b", "foreign chip", &b, 40)]
    );
    reopened.shutdown().await.unwrap();
}

struct PromptRecorder(tokio::sync::mpsc::UnboundedSender<ChatRequest>);

#[async_trait]
impl ChatProvider for PromptRecorder {
    fn id(&self) -> &str {
        "memory-recorder"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Err(LlmError::Provider("unexpected model discovery".into()))
    }

    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        self.0
            .send(request)
            .map_err(|_| LlmError::Provider("request receiver closed".into()))?;
        Ok(Box::pin(futures_util::stream::iter([
            Ok(ChatChunk::text("Noted.")),
            Ok(ChatChunk::finish("stop")),
        ])))
    }
}

#[tokio::test]
async fn chat_prompt_scopes_manual_summaries_and_echoes_to_the_session_universe() {
    let tmp = tempfile::tempdir().unwrap();
    let (tx, mut requests) = tokio::sync::mpsc::unbounded_channel();
    let recorder: Arc<dyn ChatProvider> = Arc::new(PromptRecorder(tx));
    let runtime = Runtime::open_with_providers(
        ProfilePaths::preview(tmp.path()).unwrap(),
        std::collections::HashMap::from([("memory-recorder".into(), recorder)]),
    )
    .unwrap();
    let h = runtime.handle();
    h.select_provider("memory-recorder", "chat-model")
        .await
        .unwrap();
    let card = h
        .create_card(
            "Aria",
            serde_json::json!({
                "name": "Aria", "extensions": {"airi": {"groundingTopicsEnabled": true}},
            })
            .to_string(),
        )
        .await
        .unwrap();
    let session = h
        .create_session_with_metadata(
            "Observatory",
            serde_json::json!({
                "characterId": card.id, "universeId": "observatory",
            }),
        )
        .await
        .unwrap();
    // The chat continuity window uses UTC, not the workstation's local day.
    let today: String = rusqlite::Connection::open_in_memory()
        .unwrap()
        .query_row("select date('now')", [], |row| row.get(0))
        .unwrap();
    for (character, universe, marker, echo) in [
        (
            card.id.as_str(),
            "observatory",
            "Telescopes aligned",
            "silver lantern",
        ),
        (
            card.id.as_str(),
            "market",
            "Pears purchased",
            "violet umbrella",
        ),
        (
            "other-character",
            "observatory",
            "Comets catalogued",
            "crimson notebook",
        ),
    ] {
        let owner = scope(character, Some(universe));
        let mut row = summary(marker, marker, &owner);
        row.day = today.clone();
        row.source_session_ids.clear();
        h.upsert_summaries(owner.clone(), vec![row]).await.unwrap();
        let payload = serde_json::json!({"type": "mood", "content": echo}).to_string();
        h.upsert_echo_chip(owner.clone(), chip(echo, &payload, &owner, 1))
            .await
            .unwrap();
    }
    h.send(anima_types::ChatSendRequest {
        session_id: session.id.clone(),
        content: "How was yesterday?".into(),
        gen_ui: false,
        persona: None,
        attachments: Vec::new(),
        tools_enabled: false,
        trigger_only: false,
        scene_hint: None,
    })
    .await
    .unwrap();
    let request = tokio::time::timeout(Duration::from_secs(3), requests.recv())
        .await
        .unwrap()
        .unwrap();
    let system = request.system.unwrap();
    let (continuity, topics) = system.split_once("[RECENT TOPICS]").unwrap();
    assert!(continuity.contains(&format!("Date: {today}\nTelescopes aligned")));
    assert!(topics.contains("silver lantern"));
    let normalized = system.to_lowercase();
    for forbidden in [
        "pears purchased",
        "violet umbrella",
        "comets catalogued",
        "crimson notebook",
    ] {
        assert!(
            !normalized.contains(forbidden),
            "foreign memory reached the chat provider: {forbidden}"
        );
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn retrieval_distinguishes_unavailable_empty_and_scoped_semantic_hits() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope("A", Some("u1"));
    let semantic = h
        .append_journal(
            a.clone(),
            JournalKind::Note,
            "cat companion".into(),
            Some(vec![1.0, 0.0]),
        )
        .await
        .unwrap();
    let lexical = h
        .append_journal(
            a.clone(),
            JournalKind::Note,
            "feline".into(),
            Some(vec![0.0, 1.0]),
        )
        .await
        .unwrap();
    h.append_journal(
        scope("B", Some("u1")),
        JournalKind::Note,
        "feline foreign".into(),
        Some(vec![1.0, 0.0]),
    )
    .await
    .unwrap();
    h.append_journal(
        scope("A", Some("u2")),
        JournalKind::Note,
        "feline other universe".into(),
        Some(vec![1.0, 0.0]),
    )
    .await
    .unwrap();
    assert!(matches!(
        h.retrieve_memories(
            a.clone(),
            "feline",
            None,
            10,
            None,
            MemoryCancellation::default()
        )
        .await
        .unwrap(),
        RetrievalResult::Unavailable
    ));
    let backend = Arc::new(RecordingEmbedder::default());
    let hits = available(
        h.retrieve_memories(
            a.clone(),
            "feline",
            Some(MemorySource::Journal),
            2,
            Some(backend.clone()),
            MemoryCancellation::default(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(
        hits.iter()
            .map(|r| r.source_id.as_str())
            .collect::<Vec<_>>(),
        vec![semantic.as_str(), lexical.as_str()]
    );
    assert_eq!(hits[0].content, "cat companion");
    assert!((hits[0].score - 0.75).abs() < 0.00001);
    assert!((hits[1].score - 0.25).abs() < 0.00001);
    assert_eq!(
        *backend.calls.lock().unwrap(),
        vec![vec!["feline".to_owned()]]
    );
    let empty = available(
        h.retrieve_memories(
            scope("C", Some("u1")),
            "feline",
            None,
            10,
            Some(backend.clone()),
            MemoryCancellation::default(),
        )
        .await
        .unwrap(),
    );
    assert!(empty.is_empty());
    let summaries = available(
        h.retrieve_memories(
            a.clone(),
            "feline",
            Some(MemorySource::Summary),
            10,
            Some(backend.clone()),
            MemoryCancellation::default(),
        )
        .await
        .unwrap(),
    );
    assert!(summaries.is_empty());
    for query in ["", " \t"] {
        let blank = available(
            h.retrieve_memories(
                a.clone(),
                query,
                None,
                10,
                Some(backend.clone()),
                MemoryCancellation::default(),
            )
            .await
            .unwrap(),
        );
        assert!(blank.is_empty());
    }
    let zero = available(
        h.retrieve_memories(
            a,
            "feline",
            None,
            0,
            Some(backend.clone()),
            MemoryCancellation::default(),
        )
        .await
        .unwrap(),
    );
    assert!(zero.is_empty());
    assert_eq!(backend.calls.lock().unwrap().len(), 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn retrieval_lexical_fallback_skips_unneeded_provider_and_keeps_live_text() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope("A", Some("u"));
    let herbs = h
        .append_journal(a.clone(), JournalKind::Note, "garden herbs".into(), None)
        .await
        .unwrap();
    let backend = Arc::new(RecordingEmbedder {
        fail: true,
        ..Default::default()
    });
    let hits = available(
        h.retrieve_memories(
            a.clone(),
            "garden",
            None,
            10,
            Some(backend.clone()),
            MemoryCancellation::default(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(hits[0].source_id, herbs);
    assert_eq!(hits[0].score, 0.5);
    assert!(backend.calls.lock().unwrap().is_empty());
    let garden = h
        .append_journal(
            a.clone(),
            JournalKind::Note,
            "garden".into(),
            Some(vec![1.0, 0.0]),
        )
        .await
        .unwrap();
    let hits = available(
        h.retrieve_memories(
            a.clone(),
            "garden",
            None,
            10,
            Some(backend.clone()),
            MemoryCancellation::default(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(
        hits.iter()
            .map(|r| r.source_id.as_str())
            .collect::<Vec<_>>(),
        vec![garden.as_str(), herbs.as_str()]
    );
    assert_eq!(hits[0].score, 1.0);
    assert_eq!(hits[1].score, 0.5);
    assert_eq!(
        *backend.calls.lock().unwrap(),
        vec![vec!["garden".to_owned()]]
    );
    assert!(h.delete_journal(a.clone(), &garden).await.unwrap());
    let hits = available(
        h.retrieve_memories(
            a,
            "garden",
            None,
            10,
            Some(backend.clone()),
            MemoryCancellation::default(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(
        hits.iter()
            .map(|r| r.source_id.as_str())
            .collect::<Vec<_>>(),
        vec![herbs.as_str()]
    );
    assert_eq!(backend.calls.lock().unwrap().len(), 1);
    runtime.shutdown().await.unwrap();
}

struct HeldEmbedder {
    entered: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
}

#[async_trait]
impl Embedder for HeldEmbedder {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        self.entered.add_permits(1);
        self.release.acquire().await.unwrap().forget();
        Ok(texts.iter().map(|_| vec![1.0, 0.0]).collect())
    }
}

#[tokio::test]
async fn cancelled_query_cannot_publish_old_results_and_next_query_is_independent() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope("A", Some("u1"));
    let b = scope("B", Some("u1"));
    h.append_journal(
        a.clone(),
        JournalKind::Note,
        "entry A".into(),
        Some(vec![1.0, 0.0]),
    )
    .await
    .unwrap();
    let new_id = h
        .append_journal(
            b.clone(),
            JournalKind::Note,
            "entry B".into(),
            Some(vec![1.0, 0.0]),
        )
        .await
        .unwrap();
    let backend = Arc::new(HeldEmbedder {
        entered: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
    });
    let cancellation = MemoryCancellation::default();
    let pending = tokio::spawn({
        let h = h.clone();
        let a = a.clone();
        let backend = backend.clone();
        let cancellation = cancellation.clone();
        async move {
            h.retrieve_memories(a, "entry", None, 10, Some(backend), cancellation)
                .await
        }
    });
    tokio::time::timeout(Duration::from_secs(1), backend.entered.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    cancellation.cancel();
    let cancelled = tokio::time::timeout(Duration::from_secs(1), pending)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(cancelled, Err(MemoryError::Cancelled)));
    let backend = Arc::new(RecordingEmbedder::default());
    let hits = available(
        h.retrieve_memories(
            b,
            "entry",
            None,
            10,
            Some(backend),
            MemoryCancellation::default(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(
        hits.iter()
            .map(|r| r.source_id.as_str())
            .collect::<Vec<_>>(),
        vec![new_id.as_str()]
    );
    assert!(matches!(
        h.search_journal(a.clone(), "entry", None, cancellation)
            .await,
        Err(MemoryError::Cancelled)
    ));
    let preserved = h
        .search_journal(a, "", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(
        preserved
            .entries
            .iter()
            .map(|r| r.content.as_str())
            .collect::<Vec<_>>(),
        vec!["entry A"]
    );
    runtime.shutdown().await.unwrap();
}

fn insert_indexed_summary(db: &Database, row: &StoredSummary) -> MemoryEmbeddingRecord {
    anima_store::SummaryRepo::new(db.clone())
        .insert(row)
        .unwrap();
    let index = MemoryEmbeddingRecord {
        id: format!("summary:{}", row.id),
        kind: "summary".into(),
        content: row.content.clone(),
        vector: vec![1.0, 0.0],
        created_at: 1,
    };
    MemoryEmbeddingRepo::new(db.clone()).upsert(&index).unwrap();
    index
}

#[tokio::test]
async fn summary_edit_preserves_imported_provenance_and_same_day_siblings_after_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let file = paths.data.join("airi.sqlite");
    let db = Database::open(&file).unwrap();
    let owner = scope("aria", Some("observatory"));
    let sibling = summary("m1", "other summary", &owner);
    let mut original = summary(" m1 ", "old indexed text", &owner);
    original.created_at += 1;
    original.source_session_ids = (0..34).map(|n| format!("session-{n}")).collect();
    let old_index = insert_indexed_summary(&db, &original);
    let sibling_index = insert_indexed_summary(&db, &sibling);
    // An import need not use the batch writer's JSON spacing or provenance cap.
    db.with_connection(|conn| {
        conn.execute("update summaries set source_session_ids = ' ' || source_session_ids || ' ' where id = ' m1 '", [])?;
        Ok(())
    }).unwrap();
    drop(db);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let mut events = h.subscribe();
    let mut listed = h.summaries(owner.clone(), None).await.unwrap();
    assert_eq!(listed, [original.clone(), sibling.clone()]);
    let expected = StoredSummary {
        content: "星空を見た".into(),
        token_estimate: 1,
        ..original
    };
    let receipt = h
        .edit_summary(
            owner.clone(),
            listed.remove(0),
            expected.day.clone(),
            expected.content.clone(),
        )
        .await
        .unwrap();
    assert_eq!(receipt.as_ref(), Some(&expected));
    assert!(matches!(
        events.try_recv().unwrap(),
        AppEvent::MemoryChanged
    ));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    // A prompt query alone would also hide an obsolete, still-persisted vector.
    let embeddings = MemoryEmbeddingRepo::new(Database::open(&file).unwrap());
    assert_eq!(embeddings.count().unwrap(), 1);
    embeddings
        .upsert(&MemoryEmbeddingRecord {
            content: expected.content.clone(),
            ..old_index
        })
        .unwrap();
    drop(embeddings);
    let reopened = Runtime::open(paths).unwrap();
    let h = reopened.handle();
    let rows = h.summaries(owner.clone(), None).await.unwrap();
    assert_eq!(rows, [expected, sibling.clone()]);
    assert!(h.delete_summary(owner.clone(), &rows[0].id).await.unwrap());
    assert!(!h.delete_summary(owner.clone(), &rows[0].id).await.unwrap());
    assert_eq!(h.summaries(owner, None).await.unwrap(), [sibling]);
    reopened.shutdown().await.unwrap();
    drop(reopened);
    let embeddings = MemoryEmbeddingRepo::new(Database::open(&file).unwrap());
    assert_eq!(embeddings.count().unwrap(), 1);
    let scope = anima_store::SummaryScope {
        character_id: Some("aria".into()),
        universe_id: Some("observatory".into()),
    };
    assert_eq!(
        embeddings
            .list_for_prompt(2, Some("summary"), &scope)
            .unwrap(),
        [sibling_index]
    );
}

#[tokio::test]
async fn summary_edit_validates_calendar_days_and_rolls_back_on_index_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let file = paths.data.join("airi.sqlite");
    let db = Database::open(&file).unwrap();
    let owner = MemoryScope::default();
    let original = summary("m1", "  imported text  ", &owner);
    let index = insert_indexed_summary(&db, &original);
    db.with_connection(|conn| {
        conn.execute_batch(
            "create trigger keep_index before delete on memory_embeddings
             begin select raise(abort, 'private index error'); end;
             create trigger reject_reverted_update before update on summaries
             when new.day = old.day and new.content = old.content
             begin select raise(abort, 'unexpected write'); end;",
        )?;
        Ok(())
    })
    .unwrap();
    drop(db);
    let runtime = Runtime::open(paths).unwrap();
    let h = runtime.handle();
    let mut events = h.subscribe();
    for (day, content) in [
        ("1900-02-29", "repair".into()),
        ("2026-04-31", "repair".into()),
        ("0000-01-01", "repair".into()),
        ("2000-02-29", " \n ".into()),
        ("2000-02-29", "x".repeat(64 * 1024 + 1)),
    ] {
        assert!(matches!(
            h.edit_summary(owner.clone(), original.clone(), day.into(), content)
                .await,
            Err(MemoryError::InvalidSummary { index: 0 })
        ));
    }
    assert_eq!(
        h.edit_summary(
            owner.clone(),
            original.clone(),
            original.day.clone(),
            original.content.clone()
        )
        .await
        .unwrap()
        .as_ref(),
        Some(&original)
    );
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    let corrected = StoredSummary {
        day: "2000-02-29".into(),
        ..original.clone()
    };
    let receipt = h
        .edit_summary(
            owner.clone(),
            original.clone(),
            corrected.day.clone(),
            corrected.content.clone(),
        )
        .await
        .unwrap();
    assert_eq!(receipt.as_ref(), Some(&corrected));
    assert!(matches!(
        events.try_recv().unwrap(),
        AppEvent::MemoryChanged
    ));
    assert_eq!(
        h.edit_summary(
            owner.clone(),
            original.clone(),
            original.day,
            original.content
        )
        .await
        .unwrap(),
        None
    );
    let error = h
        .edit_summary(
            owner.clone(),
            receipt.unwrap(),
            "2000-03-01".into(),
            "changed".into(),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, MemoryError::Runtime(RuntimeError::Store)));
    assert!(!error.to_string().contains("private index error"));
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert_eq!(h.summaries(owner, None).await.unwrap(), [corrected]);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let embeddings = MemoryEmbeddingRepo::new(Database::open(&file).unwrap());
    assert_eq!(
        embeddings
            .list_for_prompt(1, Some("summary"), &anima_store::SummaryScope::all())
            .unwrap(),
        [index]
    );
}

#[tokio::test]
async fn editing_or_deleting_summary_invalidates_existing_retrieval_index_durably() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let a = scope("A", Some("u"));
    let old = summary("m1", "old indexed summary", &a);
    insert_indexed_summary(&db, &old);
    drop(db);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let backend = Arc::new(RecordingEmbedder::default());
    let hits = available(
        h.retrieve_memories(
            a.clone(),
            "old",
            Some(MemorySource::Summary),
            10,
            Some(backend.clone()),
            MemoryCancellation::default(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(hits[0].source_id, "summary:m1");
    assert!(!h.delete_summary(scope("B", Some("u")), "m1").await.unwrap());
    let replacement = summary("m1", "new current summary", &a);
    h.upsert_summaries(a.clone(), vec![replacement.clone()])
        .await
        .unwrap();
    assert!(available(
        h.retrieve_memories(
            a.clone(),
            "old",
            None,
            10,
            Some(backend.clone()),
            MemoryCancellation::default()
        )
        .await
        .unwrap()
    )
    .is_empty());
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let h = reopened.handle();
    assert_eq!(
        h.summaries(a.clone(), None).await.unwrap(),
        vec![replacement]
    );
    assert!(available(
        h.retrieve_memories(
            a.clone(),
            "old",
            None,
            10,
            Some(backend),
            MemoryCancellation::default()
        )
        .await
        .unwrap()
    )
    .is_empty());
    assert!(h.delete_summary(a.clone(), "m1").await.unwrap());
    assert!(h.summaries(a, None).await.unwrap().is_empty());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn normalized_unicode_scope_round_trips_without_prefix_or_case_matches() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(tmp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    let character = "界".repeat(128);
    let padded = format!(" \t{character} \n");
    let universe = " 宇宙-🌌 \t";
    let target = MemoryScope::new(Some(&padded), Some(universe)).unwrap();
    let id = h
        .append_journal(target, JournalKind::Note, "メモ".into(), None)
        .await
        .unwrap();
    let rows = h
        .search_journal(
            scope(&character, Some("宇宙-🌌")),
            "メモ",
            None,
            MemoryCancellation::default(),
        )
        .await
        .unwrap();
    assert_eq!(ids(&rows.entries), vec![id.as_str()]);
    assert_eq!(
        rows.entries[0].character_id.as_deref(),
        Some(character.as_str())
    );
    assert_eq!(rows.entries[0].universe_id.as_deref(), Some("宇宙-🌌"));
    assert!(matches!(
        MemoryScope::new(Some(&"界".repeat(129)), None),
        Err(MemoryError::InvalidScope)
    ));
    for character in ["char1", "char10", "Char1"] {
        let owner = scope(character, None);
        h.upsert_echo_chip(owner.clone(), chip(character, character, &owner, 1))
            .await
            .unwrap();
    }
    for character in ["char1", "char10", "Char1"] {
        let owner = scope(character, None);
        assert_eq!(
            h.echo_chips(owner.clone()).await.unwrap(),
            vec![chip(character, character, &owner, 1)]
        );
    }
    for character in ["char", "CHAR1"] {
        assert!(h
            .echo_chips(scope(character, None))
            .await
            .unwrap()
            .is_empty());
    }
    let exact_scope = scope("キャラ-é", Some("宇宙-ü"));
    let exact_id = h
        .append_journal(exact_scope.clone(), JournalKind::Note, "メモ".into(), None)
        .await
        .unwrap();
    let exact = h
        .search_journal(
            exact_scope.clone(),
            "メモ",
            None,
            MemoryCancellation::default(),
        )
        .await
        .unwrap();
    assert_eq!(ids(&exact.entries), [exact_id.as_str()]);
    assert_eq!(exact.entries[0].content, "メモ");
    assert_eq!(exact.entries[0].character_id.as_deref(), Some("キャラ-é"));
    assert_eq!(exact.entries[0].universe_id.as_deref(), Some("宇宙-ü"));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let exact = reopened
        .handle()
        .search_journal(exact_scope, "メモ", None, MemoryCancellation::default())
        .await
        .unwrap();
    assert_eq!(ids(&exact.entries), [exact_id.as_str()]);
    assert_eq!(exact.entries[0].content, "メモ");
    assert_eq!(exact.entries[0].character_id.as_deref(), Some("キャラ-é"));
    assert_eq!(exact.entries[0].universe_id.as_deref(), Some("宇宙-ü"));
    let boundary = reopened
        .handle()
        .search_journal(
            scope(&character, Some("宇宙-🌌")),
            "メモ",
            None,
            MemoryCancellation::default(),
        )
        .await
        .unwrap();
    assert_eq!(ids(&boundary.entries), [id.as_str()]);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn retrieval_null_dimensions_are_global_only_and_never_all_characters() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let global = MemoryScope::default();
    let partial = scope("A", None);
    let exact = scope("A", Some("u1"));
    let global_id = h
        .append_journal(
            global.clone(),
            JournalKind::Note,
            "shared global".into(),
            None,
        )
        .await
        .unwrap();
    let partial_id = h
        .append_journal(
            partial.clone(),
            JournalKind::Note,
            "shared partial".into(),
            None,
        )
        .await
        .unwrap();
    let exact_id = h
        .append_journal(
            exact.clone(),
            JournalKind::Note,
            "shared exact".into(),
            None,
        )
        .await
        .unwrap();
    h.append_journal(
        scope("A", Some("u2")),
        JournalKind::Note,
        "shared other universe".into(),
        None,
    )
    .await
    .unwrap();
    let foreign_id = h
        .append_journal(
            scope("B", Some("u1")),
            JournalKind::Note,
            "shared foreign".into(),
            None,
        )
        .await
        .unwrap();
    let backend = Arc::new(RecordingEmbedder::default());
    for (owner, mut expected) in [
        (global.clone(), vec![global_id.as_str()]),
        (partial, vec![global_id.as_str(), partial_id.as_str()]),
        (
            exact.clone(),
            vec![global_id.as_str(), partial_id.as_str(), exact_id.as_str()],
        ),
        (
            scope("B", Some("u1")),
            vec![global_id.as_str(), foreign_id.as_str()],
        ),
    ] {
        expected.sort_unstable();
        let hits = available(
            h.retrieve_memories(
                owner,
                "shared",
                None,
                usize::MAX,
                Some(backend.clone()),
                MemoryCancellation::default(),
            )
            .await
            .unwrap(),
        );
        assert_eq!(
            hits.iter()
                .map(|row| row.source_id.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        assert!(hits.iter().all(|row| row.score == 0.5));
    }
    assert!(!h.delete_journal(exact.clone(), &global_id).await.unwrap());
    assert!(h.delete_journal(global, &global_id).await.unwrap());
    let hits = available(
        h.retrieve_memories(
            exact,
            "shared",
            None,
            10,
            Some(backend.clone()),
            MemoryCancellation::default(),
        )
        .await
        .unwrap(),
    );
    assert!(!hits.iter().any(|row| row.source_id == global_id));
    assert!(backend.calls.lock().unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_append_and_closed_runtime_are_errors_not_empty_libraries() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(tmp.path()).unwrap()).unwrap();
    let h = runtime.handle();
    let a = scope("A", Some("u"));
    let mut events = h.subscribe();
    for (text, vector) in [
        (" \n ", None),
        ("content", Some(vec![f32::NAN])),
        ("content", Some(vec![0.0; 4097])),
    ] {
        assert!(matches!(
            h.append_journal(a.clone(), JournalKind::Note, text.into(), vector)
                .await,
            Err(MemoryError::InvalidJournal)
        ));
    }
    assert!(h
        .search_journal(a.clone(), "", None, MemoryCancellation::default())
        .await
        .unwrap()
        .entries
        .is_empty());
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    runtime.shutdown().await.unwrap();
    assert!(matches!(
        h.summaries(a.clone(), None).await,
        Err(MemoryError::Runtime(RuntimeError::Closed))
    ));
    assert!(matches!(
        h.search_journal(a.clone(), "", None, MemoryCancellation::default())
            .await,
        Err(MemoryError::Runtime(RuntimeError::Closed))
    ));
    assert!(matches!(
        h.retrieve_memories(a, "anything", None, 10, None, MemoryCancellation::default())
            .await,
        Err(MemoryError::Runtime(RuntimeError::Closed))
    ));
}
