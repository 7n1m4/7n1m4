// Integration tests for `crates/anima-core/src/memory/retrieval.rs`.
// Exercises only the public exports: `MemoryRetrieval`, `RetrievedMemory`,
// `SEMANTIC_WEIGHT`, `LEXICAL_WEIGHT`, `MAX_EMBEDDINGS_SCANNED`, `cosine`,
// `lexical_overlap`, `hybrid_score`, plus `Embedder`/`EmbeddingError` and
// `anima-store` types needed to build a test database.

use anima_core::memory::embedding::{Embedder, EmbeddingError};
use anima_core::memory::retrieval::{
    cosine, hybrid_score, lexical_overlap, MemoryRetrieval, RetrievedMemory, SEMANTIC_WEIGHT,
};
use anima_store::{
    Database, JournalRepo, JournalScope, MemoryEmbeddingRepo, StoredSummary, SummaryRepo,
    SummaryScope,
};
use async_trait::async_trait;
use std::collections::BTreeSet;
use std::sync::Arc;
use tempfile::tempdir;

fn test_db() -> (tempfile::TempDir, Database) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join("retrieval.sqlite")).expect("open db");
    (dir, db)
}

/// Returns the same fixed vector for every input text.
struct FixedEmbedder(Vec<f32>);

#[async_trait]
impl Embedder for FixedEmbedder {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        Ok(texts.iter().map(|_| self.0.clone()).collect())
    }
}

/// Always fails to embed — forces the lexical-only degradation path.
struct FailingEmbedder;

#[async_trait]
impl Embedder for FailingEmbedder {
    async fn embed(&self, _: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        Err(EmbeddingError::Empty)
    }
}

/// Panics if invoked — proves the embedder was not called on a given path.
struct PanicEmbedder;

#[async_trait]
impl Embedder for PanicEmbedder {
    async fn embed(&self, _: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        panic!("embedder must not be called on this path")
    }
}

fn hit_ids(hits: &[RetrievedMemory]) -> BTreeSet<String> {
    hits.iter().map(|h| h.source_id.clone()).collect()
}

fn seed_journal(
    db: &Database,
    _id: &str,
    content: &str,
    vector: Vec<f32>,
    character: Option<&str>,
    universe: Option<&str>,
) -> String {
    let scope = JournalScope {
        character_id: character.map(str::to_string),
        universe_id: universe.map(str::to_string),
    };
    JournalRepo::new(db.clone())
        .append_scoped("note", content, Some(&vector), &scope)
        .unwrap()
}

fn seed_summary(
    db: &Database,
    id: &str,
    content: &str,
    character: Option<&str>,
    universe: Option<&str>,
    created_at: i64,
) {
    SummaryRepo::new(db.clone())
        .upsert(&StoredSummary {
            id: id.to_string(),
            day: "2026-01-01".to_string(),
            content: content.to_string(),
            source_session_ids: Vec::new(),
            token_estimate: 1,
            created_at,
            character_id: character.map(str::to_string),
            universe_id: universe.map(str::to_string),
        })
        .unwrap();
    MemoryEmbeddingRepo::new(db.clone())
        .upsert(&anima_store::MemoryEmbeddingRecord {
            id: format!("summary:{id}"),
            kind: "summary".to_string(),
            content: content.to_string(),
            vector: Vec::new(),
            created_at,
        })
        .unwrap();
}

#[tokio::test]
async fn hybrid_ranking_semantic_outranks_lexical_and_weights() {
    // Direct public function checks.
    assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
    assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
    assert_eq!(cosine(&[1.0, 0.0], &[1.0, 0.0]), 1.0);

    assert!((hybrid_score(Some(1.0), 0.0) - SEMANTIC_WEIGHT).abs() < 1e-6);
    assert_eq!(hybrid_score(None, 0.4), 0.4);
    assert_eq!(
        hybrid_score(Some(0.0), 1.0),
        hybrid_score(None, 1.0) * 0.0 + 0.25
    );

    // Integration: a strong semantic match outranks a pure lexical match.
    let (_dir, db) = test_db();
    let sem_hit = seed_journal(
        &db,
        "sem-hit",
        "unrelated words here",
        vec![1.0, 0.0],
        None,
        None,
    );
    let lex_hit = seed_journal(&db, "lex-hit", "garden", vec![0.0, 1.0], None, None);
    let retrieval = MemoryRetrieval::new(db, Arc::new(FixedEmbedder(vec![1.0, 0.0])));
    let hits = retrieval.search("garden", None, 10).await.unwrap();
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert_eq!(hits[0].source_id, sem_hit);
    assert!(
        (hits[0].score - 0.75).abs() < 1e-6,
        "score was {}",
        hits[0].score
    );
    assert_eq!(hits[1].source_id, lex_hit);
    assert!(
        (hits[1].score - 0.25).abs() < 1e-6,
        "score was {}",
        hits[1].score
    );
}

#[tokio::test]
async fn empty_query_and_empty_corpus_short_circuit() {
    let (_dir, db) = test_db();
    let retrieval = MemoryRetrieval::new(db.clone(), Arc::new(PanicEmbedder));

    // Blank / whitespace-only queries short-circuit without touching the embedder.
    assert!(retrieval.search("", None, 5).await.unwrap().is_empty());
    assert!(retrieval
        .search("   \t\n ", None, 5)
        .await
        .unwrap()
        .is_empty());
    assert!(retrieval
        .search("garden", None, 0)
        .await
        .unwrap()
        .is_empty());
    assert!(retrieval
        .search_scoped("garden", None, 0, &SummaryScope::all())
        .await
        .unwrap()
        .is_empty());

    // Empty corpus returns nothing even with a valid query.
    assert!(retrieval
        .search("garden", None, 5)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn top_k_limit_clamping() {
    let (_dir, db) = test_db();
    // All entries have empty vectors so the embedder is never invoked.
    seed_journal(&db, "a", "garden herbs", Vec::new(), None, None);
    seed_journal(&db, "b", "garden herbs", Vec::new(), None, None);
    seed_journal(&db, "c", "garden herbs", Vec::new(), None, None);
    let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));

    let two = retrieval.search("garden", None, 2).await.unwrap();
    assert_eq!(two.len(), 2);

    let all = retrieval.search("garden", None, usize::MAX).await.unwrap();
    assert_eq!(all.len(), 3);

    let none = retrieval.search("garden", None, 0).await.unwrap();
    assert!(none.is_empty());
}

#[tokio::test]
async fn kind_scope_isolation_journal_summary_and_unknown() {
    let (_dir, db) = test_db();
    let journal_id = seed_journal(&db, "j1", "garden journal note", Vec::new(), None, None);
    seed_summary(&db, "s1", "garden summary plan", None, None, 1);
    let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));

    let journals = retrieval
        .search("garden", Some("journal"), 10)
        .await
        .unwrap();
    assert_eq!(hit_ids(&journals), BTreeSet::from([journal_id]));
    assert!(journals.iter().all(|h| h.kind == "journal"));

    let summaries = retrieval
        .search("garden", Some("summary"), 10)
        .await
        .unwrap();
    assert_eq!(
        hit_ids(&summaries),
        BTreeSet::from(["summary:s1".to_string()])
    );
    assert!(summaries.iter().all(|h| h.kind == "summary"));

    let both = retrieval.search("garden", None, 10).await.unwrap();
    assert_eq!(both.len(), 2, "{both:?}");

    let unknown = retrieval
        .search("garden", Some("bogus-kind"), 10)
        .await
        .unwrap();
    assert!(unknown.is_empty());
}

#[tokio::test]
async fn character_universe_scope_isolation() {
    let (_dir, db) = test_db();
    let repo = JournalRepo::new(db.clone());
    let all = JournalScope::all();
    let cj = |character: Option<&str>, universe: Option<&str>| JournalScope {
        character_id: character.map(str::to_string),
        universe_id: universe.map(str::to_string),
    };
    let sj = |character: Option<&str>, universe: Option<&str>| SummaryScope {
        character_id: character.map(str::to_string),
        universe_id: universe.map(str::to_string),
    };

    let global = repo
        .append_scoped("note", "garden global", Some(&Vec::new()), &all)
        .unwrap();
    let c1u1 = repo
        .append_scoped(
            "note",
            "garden c1u1",
            Some(&Vec::new()),
            &cj(Some("c1"), Some("u1")),
        )
        .unwrap();
    let c1null = repo
        .append_scoped(
            "note",
            "garden c1null",
            Some(&Vec::new()),
            &cj(Some("c1"), None),
        )
        .unwrap();
    let c2u1 = repo
        .append_scoped(
            "note",
            "garden c2u1",
            Some(&Vec::new()),
            &cj(Some("c2"), Some("u1")),
        )
        .unwrap();
    let _c1u2 = repo
        .append_scoped(
            "note",
            "garden c1u2",
            Some(&Vec::new()),
            &cj(Some("c1"), Some("u2")),
        )
        .unwrap();

    let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));

    // Default scope (None/None): only fully-global rows.
    let default_hits = retrieval
        .search("garden", Some("journal"), 10)
        .await
        .unwrap();
    assert_eq!(hit_ids(&default_hits), BTreeSet::from([global.clone()]));

    // c1/u1: global + c1/u1 + c1/NULL.
    let c1u1_hits = retrieval
        .search_scoped("garden", Some("journal"), 10, &sj(Some("c1"), Some("u1")))
        .await
        .unwrap();
    assert_eq!(
        hit_ids(&c1u1_hits),
        BTreeSet::from([global.clone(), c1u1.clone(), c1null.clone()])
    );

    // c1 with no universe: global + c1/NULL only (rows carrying a universe are excluded).
    let c1_hits = retrieval
        .search_scoped("garden", Some("journal"), 10, &sj(Some("c1"), None))
        .await
        .unwrap();
    assert_eq!(
        hit_ids(&c1_hits),
        BTreeSet::from([global.clone(), c1null.clone()])
    );

    // c2/u1: global + c2/u1 only.
    let c2u1_hits = retrieval
        .search_scoped("garden", Some("journal"), 10, &sj(Some("c2"), Some("u1")))
        .await
        .unwrap();
    assert_eq!(
        hit_ids(&c2u1_hits),
        BTreeSet::from([global.clone(), c2u1.clone()])
    );
}

#[tokio::test]
async fn embedding_failure_degrades_to_lexical_only() {
    let (_dir, db) = test_db();
    // Non-empty vector forces the embedder to be called; it fails → lexical only.
    seed_journal(&db, "entry", "garden herbs", vec![1.0, 0.0], None, None);
    let retrieval = MemoryRetrieval::new(db, Arc::new(FailingEmbedder));
    let hits = retrieval.search("garden", None, 5).await.unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].kind, "journal");
    // Lexical-only: {garden} vs {garden, herbs} = 1/2.
    assert!(
        (hits[0].score - 0.5).abs() < 1e-6,
        "score was {}",
        hits[0].score
    );
}

#[test]
fn lexical_overlap_public_edge_cases() {
    let cat = vec!["cat".to_string()];
    assert_eq!(lexical_overlap(&[], &[]), 0.0);
    assert_eq!(lexical_overlap(&cat, &[]), 0.0);
    assert_eq!(lexical_overlap(&[], &cat), 0.0);
    assert_eq!(lexical_overlap(&cat, &["dog".to_string()]), 0.0);
    // Identical sets regardless of order or duplication score 1.0.
    assert!(
        (lexical_overlap(
            &["dog".to_string(), "cat".to_string(), "dog".to_string()],
            &["cat".to_string(), "dog".to_string()],
        ) - 1.0)
            .abs()
            < 1e-6
    );
    // Proper subset: {cat} vs {cat, dog, bird} = 1/3.
    assert!(
        (lexical_overlap(
            &cat,
            &["cat".to_string(), "dog".to_string(), "bird".to_string()],
        ) - 1.0 / 3.0)
            .abs()
            < 1e-6
    );
}
