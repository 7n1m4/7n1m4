// SPDX-License-Identifier: MIT
//! Deterministic SQLite-backed integration tests for `anima_core`'s journal
//! service (`memory::journal`) as a scoped pipeline:
//!
//! - kind whitelist enforcement on the wire (`note|dream|milestone|summary`),
//! - immutable append (`created_at == updated_at`, content stored verbatim),
//! - scope-filtered search via the repository (`JournalRepo::search_scoped`)
//!   and via the retrieval pipeline (`MemoryRetrieval::search_scoped`),
//! - legacy NULL-scope rows coexisting with scoped rows,
//! - explicit delete removing both the entry and its lexical index row.
//!
//! Exercises only public exports.

use anima_core::memory::embedding::{Embedder, EmbeddingError};
use anima_core::memory::retrieval::MemoryRetrieval;
use anima_core::memory::{JournalKind, TextJournalService};
use anima_store::{
    retag_universe, Database, JournalRepo, JournalScope, MemoryEmbeddingRepo, StoredJournalEntry,
    SummaryScope,
};
use async_trait::async_trait;
use std::sync::Arc;
use tempfile::tempdir;

fn journal() -> (tempfile::TempDir, TextJournalService) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join("journal.sqlite")).expect("open db");
    (dir, TextJournalService::new(db))
}

fn journal_with_db() -> (tempfile::TempDir, Database) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join("journal.sqlite")).expect("open db");
    (dir, db)
}

fn scope(character: Option<&str>, universe: Option<&str>) -> JournalScope {
    JournalScope {
        character_id: character.map(str::to_string),
        universe_id: universe.map(str::to_string),
    }
}

fn content_of(entries: &[StoredJournalEntry]) -> Vec<&str> {
    entries.iter().map(|e| e.content.as_str()).collect()
}

fn content_of_hits(hits: &[anima_core::memory::retrieval::RetrievedMemory]) -> Vec<&str> {
    hits.iter().map(|h| h.content.as_str()).collect()
}

/// Deterministic embedder: the query and every indexed vector are identical,
/// so any retrieved hit scores 1.0 and ties resolve by recency.
struct ConstantEmbedder;

#[async_trait]
impl Embedder for ConstantEmbedder {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        Ok(texts.iter().map(|_| vec![1.0_f32, 0.0]).collect())
    }
}

// ---------------------------------------------------------------------------
// Kind whitelist
// ---------------------------------------------------------------------------

#[test]
fn append_rejects_every_kind_outside_the_whitelist() {
    // The whitelist is enforced at the repository wire layer, which is where
    // arbitrary kind strings could arrive; drive the repo directly.
    let (_dir, db) = journal_with_db();
    let repo = JournalRepo::new(db);
    for kind in ["Note", "note ", "notes", "", "DREAM", "sum mary", "journal"] {
        let err = repo
            .append(kind, "body", None)
            .expect_err("non-whitelisted kind must be rejected");
        assert!(
            err.to_string().contains("invalid journal entry kind"),
            "unexpected error for {kind:?}: {err}"
        );
    }
    assert_eq!(repo.count().unwrap(), 0);
}

#[test]
fn every_whitelisted_kind_round_trips_verbatim() {
    let (_dir, service) = journal();
    let kinds = [
        (JournalKind::Note, "note"),
        (JournalKind::Dream, "dream"),
        (JournalKind::Milestone, "milestone"),
        (JournalKind::Summary, "summary"),
    ];
    for (kind, wire) in kinds {
        assert_eq!(kind.as_str(), wire);
        let content = format!("body for {wire}");
        service
            .append_scoped(kind, &content, &JournalScope::all())
            .unwrap();
    }
    let rows = service.list_recent(10).unwrap();
    assert_eq!(rows.len(), 4);
    let mut wires: Vec<&str> = rows.iter().map(|r| r.kind.as_str()).collect();
    wires.sort_unstable();
    assert_eq!(wires, ["dream", "milestone", "note", "summary"]);
    for wire in ["dream", "milestone", "note", "summary"] {
        let row = rows.iter().find(|r| r.kind == wire).unwrap();
        assert_eq!(row.content, format!("body for {wire}"));
    }
}

// ---------------------------------------------------------------------------
// Immutable append
// ---------------------------------------------------------------------------

#[test]
fn append_is_immutable_with_updated_at_pinned_to_created_at() {
    let (_dir, service) = journal();
    let id = service
        .append_scoped(JournalKind::Note, "first", &JournalScope::all())
        .unwrap();
    let before = service.list_recent(10).unwrap().remove(0);
    assert_eq!(before.id, id);
    assert_eq!(before.created_at, before.updated_at);
    assert_eq!(before.embedding, None);

    // A later append must not touch the existing row.
    service
        .append_scoped(JournalKind::Dream, "second", &JournalScope::all())
        .unwrap();
    let after = service.list_recent(10).unwrap();
    let pinned = after.iter().find(|e| e.id == id).unwrap();
    assert_eq!(pinned.content, "first");
    assert_eq!(pinned.created_at, before.created_at);
    assert_eq!(pinned.updated_at, before.updated_at);

    // The id is stable across reads and content never changes on its own.
    let reread = service.list_recent(10).unwrap();
    let pinned2 = reread.iter().find(|e| e.id == id).unwrap();
    assert_eq!(pinned2.content, "first");
    assert_eq!(pinned2.updated_at, pinned.updated_at);
}

#[test]
fn empty_and_whitespace_content_is_rejected_without_persisting() {
    let (_dir, service) = journal();
    for bad in ["", " ", "\t\n ", "  \u{a0} "] {
        let err = service
            .append_scoped(JournalKind::Note, bad, &JournalScope::all())
            .expect_err("blank content must be rejected");
        assert!(
            err.to_string().contains("must not be empty"),
            "unexpected error: {err}"
        );
    }
    assert_eq!(service.count().unwrap(), 0);

    // Content with real characters is stored verbatim, including padding.
    let padded = "  keep me verbatim  ";
    service
        .append_scoped(JournalKind::Note, padded, &JournalScope::all())
        .unwrap();
    let rows = service.list_recent(1).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].content, padded);
    assert_eq!(service.count().unwrap(), 1);
}

// ---------------------------------------------------------------------------
// Scoped search (repository layer)
// ---------------------------------------------------------------------------

#[test]
fn search_scoped_filters_exact_scope_and_orders_newest_first() {
    let (_dir, db) = journal_with_db();
    let repo = JournalRepo::new(db);
    let global = repo
        .append_scoped("note", "global", None, &JournalScope::all())
        .unwrap();
    let char_only = repo
        .append_scoped("dream", "char", None, &scope(Some("char-x"), None))
        .unwrap();
    let uni_only = repo
        .append_scoped("milestone", "universe", None, &scope(None, Some("uni-x")))
        .unwrap();
    let both = repo
        .append_scoped(
            "summary",
            "both",
            None,
            &scope(Some("char-x"), Some("uni-x")),
        )
        .unwrap();

    let all = repo.search_scoped(&JournalScope::all(), 10).unwrap();
    assert_eq!(content_of(&all), ["both", "universe", "char", "global"]);
    assert_eq!(
        all[0].id, both,
        "newest-first ordering must hold across appends"
    );
    // Every append returned its own id.
    let ids: Vec<&str> = all.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            both.as_str(),
            uni_only.as_str(),
            char_only.as_str(),
            global.as_str()
        ]
    );

    let by_char = repo
        .search_scoped(&scope(Some("char-x"), None), 10)
        .unwrap();
    assert_eq!(content_of(&by_char), ["both", "char"]);

    let by_universe = repo.search_scoped(&scope(None, Some("uni-x")), 10).unwrap();
    assert_eq!(content_of(&by_universe), ["both", "universe"]);

    let by_both = repo
        .search_scoped(&scope(Some("char-x"), Some("uni-x")), 10)
        .unwrap();
    assert_eq!(content_of(&by_both), ["both"]);

    let by_other = repo
        .search_scoped(&scope(Some("char-y"), None), 10)
        .unwrap();
    assert!(by_other.is_empty());
}

#[test]
fn search_scoped_excludes_legacy_null_scope_from_any_some_filter() {
    let (_dir, db) = journal_with_db();
    let repo = JournalRepo::new(db.clone());
    // Simulate pre-v8 rows: NULL scoping columns (no service path produces
    // these; they predate the v8 scoping migration).
    db.with_connection(|conn| {
        conn.execute(
            "insert into journal_entries (id, kind, content, embedding, created_at, updated_at)
             values ('legacy-1', 'note', 'legacy row', NULL, 1, 1)",
            [],
        )?;
        Ok(())
    })
    .expect("insert legacy row");
    let legacy_id = "legacy-1".to_string();

    // An all-None scope still sees legacy rows.
    let all = repo.search_scoped(&JournalScope::all(), 10).unwrap();
    assert_eq!(content_of(&all), ["legacy row"]);
    assert_eq!(all[0].id, legacy_id);
    assert_eq!(all[0].character_id, None);
    assert_eq!(all[0].universe_id, None);

    // Any Some filter excludes NULL-scope legacy rows entirely.
    let by_char = repo
        .search_scoped(&scope(Some("char-x"), None), 10)
        .unwrap();
    assert!(by_char.is_empty());
    let by_uni = repo.search_scoped(&scope(None, Some("uni-x")), 10).unwrap();
    assert!(by_uni.is_empty());

    // Scoped and legacy rows coexist; the all-None scope spans both.
    repo.append_scoped("note", "scoped", None, &scope(Some("char-x"), None))
        .unwrap();
    let mixed = repo.search_scoped(&JournalScope::all(), 10).unwrap();
    assert_eq!(content_of(&mixed), ["scoped", "legacy row"]);
}

// ---------------------------------------------------------------------------
// Scoped search (retrieval pipeline layer)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn retrieval_search_scoped_honors_character_universe_filters() {
    let (_dir, db) = journal_with_db();
    let service = TextJournalService::new(db.clone());
    service
        .append_scoped(
            JournalKind::Note,
            "garden herbs",
            &scope(Some("char-x"), None),
        )
        .unwrap();
    service
        .append_with_embedding_scoped(
            JournalKind::Note,
            "ocean tide",
            vec![1.0, 0.0],
            &scope(None, Some("uni-x")),
        )
        .unwrap();

    let retrieval = MemoryRetrieval::new(db, Arc::new(ConstantEmbedder));

    // Retrieval's scope semantics (list_for_prompt): a None filter dimension
    // admits only NULL (global) rows on that dimension, so the char-scoped
    // row is invisible here and visible only through the char_x scope below.
    let all = retrieval
        .search_scoped("garden", None, 10, &SummaryScope::all())
        .await
        .unwrap();
    assert!(all.is_empty());

    let char_x = retrieval
        .search_scoped(
            "garden",
            None,
            10,
            &SummaryScope {
                character_id: Some("char-x".to_string()),
                universe_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(content_of_hits(&char_x), ["garden herbs"]);

    // Neither row carries character_id='char-y' or universe_id='char-y',
    // so a char-y search must return nothing regardless of query tokens.
    let other = retrieval
        .search_scoped(
            "garden",
            None,
            10,
            &SummaryScope {
                character_id: Some("char-y".to_string()),
                universe_id: None,
            },
        )
        .await
        .unwrap();
    assert!(
        other.is_empty(),
        "other-character scope must not leak rows, got {other:?}"
    );

    let uni = retrieval
        .search_scoped(
            "ocean",
            None,
            10,
            &SummaryScope {
                character_id: None,
                universe_id: Some("uni-x".to_string()),
            },
        )
        .await
        .unwrap();
    assert_eq!(content_of_hits(&uni), ["ocean tide"]);
}

// ---------------------------------------------------------------------------
// Explicit delete
// ---------------------------------------------------------------------------

#[test]
fn explicit_delete_removes_entry_and_its_lexical_index_row() {
    let (_dir, db) = journal_with_db();
    let service = TextJournalService::new(db.clone());
    let repo = JournalRepo::new(db.clone());
    let keep_id = repo
        .append_scoped("note", "keep", None, &JournalScope::all())
        .unwrap();
    let drop_id = repo
        .append_scoped("dream", "drop", None, &scope(Some("char-x"), None))
        .unwrap();

    // The lexical index carries a 'journal' row for every entry. Scope both
    // entries globally so list_for_prompt's None-dimension semantics
    // (NULL rows only) see them both.
    let indexed = MemoryEmbeddingRepo::new(db.clone())
        .list_for_prompt(10, Some("journal"), &SummaryScope::all())
        .unwrap();
    assert_eq!(
        indexed.len(),
        1,
        "scoped row is invisible to all-None scope"
    );
    // Drive the same index through the repo API for the scoped entry too.
    let scoped_index = db
        .with_connection(|conn| {
            let n: i64 = conn.query_row(
                "select count(*) from memory_embeddings where kind = 'journal' and id = ?1",
                [&drop_id],
                |row| row.get(0),
            )?;
            Ok(n)
        })
        .unwrap();
    assert_eq!(scoped_index, 1);

    assert!(repo.delete(&drop_id).unwrap(), "delete reports removal");
    assert!(
        !repo.delete(&drop_id).unwrap(),
        "second delete reports nothing"
    );
    assert!(
        !repo.delete("missing-id").unwrap(),
        "delete of an unknown id reports nothing"
    );

    assert_eq!(repo.count().unwrap(), 1);
    let remaining = repo.list_recent(10).unwrap();
    assert_eq!(content_of(&remaining), ["keep"]);
    assert_eq!(remaining[0].id, keep_id);

    // The index row for the deleted entry is gone as well.
    let indexed_after = MemoryEmbeddingRepo::new(db.clone())
        .list_for_prompt(10, Some("journal"), &SummaryScope::all())
        .unwrap();
    assert_eq!(indexed_after.len(), 1);
    assert_eq!(indexed_after[0].id, keep_id);
    assert_eq!(indexed_after[0].content, "keep");
    let scoped_index_after = db
        .with_connection(|conn| {
            let n: i64 = conn.query_row(
                "select count(*) from memory_embeddings where kind = 'journal' and id = ?1",
                [&drop_id],
                |row| row.get(0),
            )?;
            Ok(n)
        })
        .unwrap();
    assert_eq!(scoped_index_after, 0, "delete must remove the index row");

    // The service-level view agrees.
    assert_eq!(service.count().unwrap(), 1);
}

#[test]
fn delete_then_reappend_of_same_scope_yields_distinct_rows() {
    let (_dir, db) = journal_with_db();
    let repo = JournalRepo::new(db);
    let first = repo
        .append_scoped("note", "original", None, &scope(Some("char-x"), None))
        .unwrap();
    repo.delete(&first).unwrap();

    let second = repo
        .append_scoped("note", "original", None, &scope(Some("char-x"), None))
        .unwrap();
    assert_ne!(first, second, "deleting does not recycle ids");

    let rows = repo
        .search_scoped(&scope(Some("char-x"), None), 10)
        .unwrap();
    assert_eq!(content_of(&rows), ["original"]);
    assert_eq!(rows[0].id, second);
}

// ---------------------------------------------------------------------------
// Universe retag interacts with scoped search
// ---------------------------------------------------------------------------

#[test]
fn retag_universe_moves_journal_scope_with_the_content_intact() {
    let (_dir, db) = journal_with_db();
    let repo = JournalRepo::new(db.clone());
    repo.append_scoped(
        "note",
        "retag me",
        None,
        &scope(Some("char-x"), Some("u-old")),
    )
    .unwrap();
    repo.append_scoped("note", "stay", None, &scope(None, Some("u-other")))
        .unwrap();

    let counts = db
        .with_connection(|conn| retag_universe(conn, "u-old", "u-new"))
        .unwrap();
    assert_eq!(counts.journal_entries, 1_usize);

    let old = repo.search_scoped(&scope(None, Some("u-old")), 10).unwrap();
    assert!(old.is_empty());
    let new = repo.search_scoped(&scope(None, Some("u-new")), 10).unwrap();
    assert_eq!(content_of(&new), ["retag me"]);
    assert_eq!(new[0].character_id.as_deref(), Some("char-x"));
    assert_eq!(new[0].content, "retag me");

    let untouched = repo
        .search_scoped(&scope(None, Some("u-other")), 10)
        .unwrap();
    assert_eq!(content_of(&untouched), ["stay"]);
}
