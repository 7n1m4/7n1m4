// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Hybrid retrieval for memory context assembly (P7 lane ②).
//!
//! Semantic search over the `memory_embeddings` table (migration v3) with
//! cosine similarity computed in-process — no vector database or server.
//! Candidates are blended with a lexical token-overlap score:
//!
//! ```text
//! hybrid = 0.75 * semantic + 0.25 * lexical   (semantic unavailable → lexical)
//! ```
//!
//! When the embedder fails or returns nothing for a query, the semantic term
//! is skipped and ranking degrades gracefully to lexical-only; `search` does
//! not hard-fail on embedding provider outages. Database errors still
//! propagate as `Err`.
//!
//! # Chat context assembly
//!
//! `chat.rs` maps [`MemoryRetrieval::search`] hits straight into grounding
//! items, so the assembled prompt carries a single grounding header.
//!
//! # Notes
//!
//! - `search` is `async` and returns `Result<_>` (embedding goes over HTTP);
//!   the spec sketch (`fn search(...) -> Vec<RetrievedMemory>`) is a
//!   simplification.
//! - `kind` filter values: `'journal'` | `'summary'`. `None` searches both.
//! - At most [`MAX_EMBEDDINGS_SCANNED`] (2000) most-recent rows are scored
//!   per query.
//! - Journal append indexes text and supplied vectors atomically in
//!   `journal_entries.embedding`; prompt retrieval reads that live column.

use std::collections::HashSet;
use std::sync::Arc;

use anima_store::{Database, MemoryEmbeddingRepo, SummaryScope};
use anyhow::Result;

use crate::memory::embedding::Embedder;

/// Weight of the semantic (cosine) term in the hybrid score.
pub const SEMANTIC_WEIGHT: f32 = 0.75;
/// Weight of the lexical (token overlap) term in the hybrid score.
pub const LEXICAL_WEIGHT: f32 = 0.25;
/// Maximum number of most-recent embeddings scored per query.
pub const MAX_EMBEDDINGS_SCANNED: usize = 2000;

/// A retrieved memory row, with its hybrid score.
#[derive(Debug, Clone, PartialEq)]
pub struct RetrievedMemory {
    /// Source row id (`journal_entries.id`, or `'summary:' || summaries.id`).
    pub source_id: String,
    /// `'journal'` | `'summary'`.
    pub kind: String,
    /// Stored content (the embedded text).
    pub content: String,
    /// Hybrid score in `[0.0, 1.0]`; higher is more relevant.
    pub score: f32,
}

/// Tokenize for lexical matching: lowercase alphanumeric words.
pub(crate) fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.len() >= 2)
        .map(|s| s.to_lowercase())
        .collect()
}

/// Cosine similarity of two equal-length vectors. Returns 0.0 for
/// mismatched lengths or zero-norm vectors.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let norm_a: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let norm_b: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    dot / (norm_a * norm_b)
}

/// Jaccard token overlap between two pre-tokenized texts, in `[0.0, 1.0]`.
pub fn lexical_overlap(query_tokens: &[String], document_tokens: &[String]) -> f32 {
    if query_tokens.is_empty() || document_tokens.is_empty() {
        return 0.0;
    }
    let q: HashSet<&str> = query_tokens.iter().map(String::as_str).collect();
    let d: HashSet<&str> = document_tokens.iter().map(String::as_str).collect();
    let intersection = q.intersection(&d).count() as f32;
    let union = q.union(&d).count() as f32;
    if union == 0.0 {
        0.0
    } else {
        intersection / union
    }
}

/// Blend semantic and lexical scores. `semantic == None` (embedding
/// unavailable) yields the lexical score alone.
pub fn hybrid_score(semantic: Option<f32>, lexical: f32) -> f32 {
    match semantic {
        Some(s) => SEMANTIC_WEIGHT * s + LEXICAL_WEIGHT * lexical,
        None => lexical,
    }
}

/// Hybrid retrieval over the `memory_embeddings` index.
pub struct MemoryRetrieval {
    repo: MemoryEmbeddingRepo,
    embedder: Arc<dyn Embedder>,
}

impl MemoryRetrieval {
    /// Bind retrieval to a database handle and an embedder.
    pub fn new(db: Database, embedder: Arc<dyn Embedder>) -> Self {
        Self {
            repo: MemoryEmbeddingRepo::new(db),
            embedder,
        }
    }

    /// Search only global sources when a session scope is unavailable.
    pub async fn search(
        &self,
        query: &str,
        kind: Option<&str>,
        top_k: usize,
    ) -> Result<Vec<RetrievedMemory>> {
        self.search_scoped(query, kind, top_k, &SummaryScope::default())
            .await
    }

    /// Search prompt-visible sources, filtering both dimensions before ranking.
    pub async fn search_scoped(
        &self,
        query: &str,
        kind: Option<&str>,
        top_k: usize,
        scope: &SummaryScope,
    ) -> Result<Vec<RetrievedMemory>> {
        if top_k == 0 || query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let repo = self.repo.clone();
        let kind = kind.map(str::to_string);
        let scope = scope.clone();
        let candidates = tokio::task::spawn_blocking(move || {
            repo.list_for_prompt(MAX_EMBEDDINGS_SCANNED, kind.as_deref(), &scope)
        })
        .await??;
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let query_tokens = tokenize(query);
        // Embedding outages degrade to lexical-only; they are not fatal.
        let query_vector = if candidates.iter().any(|row| !row.vector.is_empty()) {
            match self.embedder.embed(&[query.to_string()]).await {
                Ok(mut vectors) => vectors.pop().filter(|v| !v.is_empty()),
                Err(_) => {
                    tracing::warn!(
                        "memory retrieval: query embedding failed, using lexical-only ranking"
                    );
                    None
                }
            }
        } else {
            None
        };
        let mut scored: Vec<RetrievedMemory> = candidates
            .into_iter()
            .map(|row| {
                let semantic = query_vector
                    .as_deref()
                    .and_then(|qv| cosine_opt(qv, &row.vector));
                let lexical = lexical_overlap(&query_tokens, &tokenize(&row.content));
                RetrievedMemory {
                    source_id: row.id,
                    kind: row.kind,
                    content: row.content,
                    score: hybrid_score(semantic, lexical),
                }
            })
            .collect();
        scored.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.source_id.cmp(&b.source_id))
        });
        scored.truncate(top_k);
        Ok(scored)
    }
}

fn cosine_opt(a: &[f32], b: &[f32]) -> Option<f32> {
    if a.len() != b.len() {
        return None;
    }
    Some(cosine(a, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::embedding::EmbeddingError;
    use anima_store::Database;
    use async_trait::async_trait;

    /// Deterministic mock embedder: maps known synonym classes onto shared
    /// dimensions so paraphrases cosine-match. Unknown tokens land in a
    /// per-token hash bucket, which keeps unrelated texts near-orthogonal.
    struct MockEmbedder;

    const SYNONYM_CLASSES: &[&[&str]] = &[
        &["cat", "feline", "kitten"],
        &["miso"],
        &["user", "my"],
        &["hiking", "hike", "trail"],
        &["wifi", "password"],
        &["named", "called", "name"],
        &["likes", "like", "loves"],
    ];
    const DIM: usize = 16;

    fn mock_vector(text: &str) -> Vec<f32> {
        let mut v = vec![0.0f32; DIM];
        for token in tokenize(text) {
            let mut placed = false;
            for (slot, class) in SYNONYM_CLASSES.iter().enumerate() {
                if class.contains(&token.as_str()) {
                    v[slot] += 1.0;
                    placed = true;
                    break;
                }
            }
            if !placed {
                // Spread unknown tokens across the trailing hash buckets.
                let mut hash: u32 = 5381;
                for b in token.bytes() {
                    hash = hash.wrapping_mul(33).wrapping_add(b as u32);
                }
                v[8 + (hash as usize % (DIM - 8))] += 1.0;
            }
        }
        v
    }

    #[async_trait]
    impl Embedder for MockEmbedder {
        async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
            Ok(texts.iter().map(|t| mock_vector(t)).collect())
        }
    }

    fn seeded_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("test.sqlite")).expect("open db");
        (dir, db)
    }

    fn seed_journal(db: &Database, id: &str, content: &str) {
        db.with_connection(|conn| {
            conn.execute(
                "insert into journal_entries (id, content, created_at, updated_at)
                          values (?1, ?2, 1, 1)",
                [id, content],
            )?;
            Ok(())
        })
        .unwrap();
    }

    #[tokio::test]
    async fn lexical_search_skips_unneeded_embedding_and_mismatched_vectors() {
        struct UnexpectedCall;
        #[async_trait]
        impl Embedder for UnexpectedCall {
            async fn embed(&self, _: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
                panic!("lexical-only candidates must not send a query")
            }
        }
        let (_dir, db) = seeded_db();
        let journal = anima_store::JournalRepo::new(db.clone());
        journal.append("note", "garden herbs", None).unwrap();
        let retrieval = MemoryRetrieval::new(db.clone(), Arc::new(UnexpectedCall));
        assert_eq!(
            retrieval.search("garden", None, 1).await.unwrap()[0].score,
            0.5
        );
        journal.append("note", "garden", Some(&[1.0])).unwrap();
        let retrieval = MemoryRetrieval::new(db, Arc::new(MockEmbedder));
        assert_eq!(
            retrieval.search("garden", None, 1).await.unwrap()[0].score,
            1.0
        );
    }

    #[test]
    fn cosine_basic_properties() {
        let a = vec![1.0, 0.0, 0.0];
        let b = vec![1.0, 0.0, 0.0];
        let c = vec![0.0, 1.0, 0.0];
        assert!((cosine(&a, &b) - 1.0).abs() < 1e-6);
        assert!(cosine(&a, &c).abs() < 1e-6);
        assert_eq!(cosine(&a, &[1.0, 0.0]), 0.0);
        assert_eq!(cosine(&[0.0, 0.0], &[1.0, 0.0]), 0.0);
    }

    #[test]
    fn lexical_overlap_jaccard() {
        let q = tokenize("user feline called");
        let d = tokenize("the user's feline is named miso");
        let overlap = lexical_overlap(&q, &d);
        // intersection = {user, feline} = 2; union = {user, feline, called, the, is, named, miso} = 7
        assert!((overlap - 2.0 / 7.0).abs() < 1e-6, "overlap was {overlap}");
        assert_eq!(lexical_overlap(&[], &d), 0.0);
    }

    #[test]
    fn hybrid_score_weights_and_semantic_absence() {
        assert!((hybrid_score(Some(1.0), 1.0) - 1.0).abs() < 1e-6);
        assert!((hybrid_score(Some(1.0), 0.0) - SEMANTIC_WEIGHT).abs() < 1e-6);
        assert!((hybrid_score(Some(0.0), 1.0) - LEXICAL_WEIGHT).abs() < 1e-6);
        // Semantic unavailable → lexical only.
        assert_eq!(hybrid_score(None, 0.4), 0.4);
    }

    #[tokio::test]
    async fn lexical_tie_with_unusable_vectors_orders_by_source_id() {
        let (_dir, db) = seeded_db();
        let embedder: Arc<dyn Embedder> = Arc::new(MockEmbedder);
        seed_journal(&db, "a-tie", "garden herbs");
        seed_journal(&db, "b-tie", "garden herbs");
        let repo = MemoryEmbeddingRepo::new(db.clone());
        // Inverse recency vs lexicographic order: b-tie is newer, so
        // list_for_prompt yields b-tie first. Length-1 vectors are unusable
        // against the 16-dim query vector (cosine_opt -> None -> lexical),
        // giving both rows the same lexical score for "garden herbs".
        repo.upsert(&anima_store::MemoryEmbeddingRecord {
            id: "a-tie".to_string(),
            kind: "journal".to_string(),
            content: "garden herbs".to_string(),
            vector: vec![1.0],
            created_at: 1,
        })
        .unwrap();
        repo.upsert(&anima_store::MemoryEmbeddingRecord {
            id: "b-tie".to_string(),
            kind: "journal".to_string(),
            content: "garden herbs".to_string(),
            vector: vec![1.0],
            created_at: 2,
        })
        .unwrap();
        let retrieval = MemoryRetrieval::new(db, embedder);
        let hits = retrieval.search("garden herbs", None, 10).await.unwrap();
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!(hits[0].score, hits[1].score, "{hits:?}");
        let ids: Vec<&str> = hits.iter().map(|m| m.source_id.as_str()).collect();
        assert_eq!(ids, vec!["a-tie", "b-tie"], "{ids:?}");
    }
}

#[cfg(test)]
mod tdd_w075_tests {
    use super::*;
    use crate::memory::embedding::{Embedder, EmbeddingError};
    use anima_store::{JournalRepo, JournalScope, MemoryEmbeddingRepo, StoredSummary, SummaryRepo};
    use async_trait::async_trait;
    use std::collections::BTreeSet;

    fn approx(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-6,
            "expected {expected}, got {actual}"
        );
    }

    struct PanicEmbedder;
    #[async_trait]
    impl Embedder for PanicEmbedder {
        async fn embed(&self, _: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
            panic!("embedder must not be called on this path")
        }
    }

    struct FixedEmbedder(Vec<f32>);
    #[async_trait]
    impl Embedder for FixedEmbedder {
        async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
            Ok(texts.iter().map(|_| self.0.clone()).collect())
        }
    }

    struct FailingEmbedder;
    #[async_trait]
    impl Embedder for FailingEmbedder {
        async fn embed(&self, _: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
            Err(EmbeddingError::Empty)
        }
    }

    struct EmptyOuterEmbedder;
    #[async_trait]
    impl Embedder for EmptyOuterEmbedder {
        async fn embed(&self, _: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
            Ok(Vec::new())
        }
    }

    struct EmptyInnerEmbedder;
    #[async_trait]
    impl Embedder for EmptyInnerEmbedder {
        async fn embed(&self, _: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
            Ok(vec![Vec::new()])
        }
    }

    fn seeded_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("test.sqlite")).expect("open db");
        (dir, db)
    }

    fn seed_journal_with_embedding(
        db: &Database,
        id: &str,
        content: &str,
        vector: Vec<f32>,
        created_at: i64,
    ) {
        db.with_connection(|conn| {
            conn.execute(
                "insert into journal_entries (id, content, created_at, updated_at)
                 values (?1, ?2, 1, 1)",
                [id, content],
            )?;
            Ok(())
        })
        .unwrap();
        MemoryEmbeddingRepo::new(db.clone())
            .upsert(&anima_store::MemoryEmbeddingRecord {
                id: id.to_string(),
                kind: "journal".to_string(),
                content: content.to_string(),
                vector,
                created_at,
            })
            .unwrap();
    }

    fn seed_summary(
        db: &Database,
        id: &str,
        content: &str,
        embedding_content: &str,
        created_at: i64,
        character_id: Option<&str>,
        universe_id: Option<&str>,
    ) {
        SummaryRepo::new(db.clone())
            .upsert(&StoredSummary {
                id: id.to_string(),
                day: "2026-01-01".to_string(),
                content: content.to_string(),
                source_session_ids: Vec::new(),
                token_estimate: 1,
                created_at,
                character_id: character_id.map(str::to_string),
                universe_id: universe_id.map(str::to_string),
            })
            .unwrap();
        MemoryEmbeddingRepo::new(db.clone())
            .upsert(&anima_store::MemoryEmbeddingRecord {
                id: format!("summary:{id}"),
                kind: "summary".to_string(),
                content: embedding_content.to_string(),
                vector: Vec::new(),
                created_at,
            })
            .unwrap();
    }

    fn hit_ids(hits: &[RetrievedMemory]) -> BTreeSet<String> {
        hits.iter().map(|h| h.source_id.clone()).collect()
    }

    #[test]
    fn tokenize_edge_cases() {
        assert!(tokenize("").is_empty());
        assert!(tokenize("!!! --- ___").is_empty());
        assert_eq!(
            tokenize("Hello, WORLD! foo-bar_baz 42 x"),
            vec!["hello", "world", "foo", "bar", "baz", "42"]
        );
        // Apostrophe splits and the lone trailing "t" is dropped (<2 chars).
        assert_eq!(tokenize("don't stop"), vec!["don", "stop"]);
        // Duplicates are preserved by tokenize (dedup is lexical_overlap's job).
        assert_eq!(tokenize("aa AA aa"), vec!["aa", "aa", "aa"]);
        assert_eq!(tokenize("a bb c dd"), vec!["bb", "dd"]);
    }

    #[test]
    fn cosine_edge_cases() {
        assert_eq!(cosine(&[], &[]), 0.0);
        assert_eq!(cosine(&[], &[1.0]), 0.0);
        assert_eq!(cosine(&[1.0], &[]), 0.0);
        assert_eq!(cosine(&[1.0, 0.0], &[0.0, 0.0]), 0.0);
        approx(cosine(&[1.0, 0.0], &[-1.0, 0.0]), -1.0);
        approx(cosine(&[2.0, 0.0], &[5.0, 0.0]), 1.0);
        approx(
            cosine(&[1.0, 1.0], &[1.0, 0.0]),
            std::f32::consts::FRAC_1_SQRT_2,
        );
        assert!(cosine(&[f32::NAN, 0.0], &[1.0, 0.0]).is_nan());
    }

    #[test]
    fn cosine_opt_distinguishes_mismatch_from_zero() {
        assert_eq!(cosine_opt(&[1.0, 0.0], &[1.0]), None);
        assert_eq!(cosine_opt(&[1.0], &[1.0, 0.0]), None);
        // Equal-but-empty lengths are a match whose cosine is defined as 0.0.
        assert_eq!(cosine_opt(&[], &[]), Some(0.0));
        assert_eq!(cosine_opt(&[0.0, 0.0], &[1.0, 0.0]), Some(0.0));
        let v = cosine_opt(&[1.0, 0.0], &[1.0, 0.0]).expect("matching dims");
        approx(v, 1.0);
    }

    #[test]
    fn lexical_overlap_edge_cases() {
        let cat = vec!["cat".to_string()];
        assert_eq!(lexical_overlap(&[], &[]), 0.0);
        assert_eq!(lexical_overlap(&cat, &[]), 0.0);
        assert_eq!(lexical_overlap(&[], &cat), 0.0);
        // Disjoint vocabularies score exactly zero.
        assert_eq!(lexical_overlap(&cat, &["dog".to_string()]), 0.0);
        // Duplicate tokens collapse to sets: {cat} vs {cat, dog} = 1/2.
        approx(
            lexical_overlap(
                &["cat".to_string(), "cat".to_string()],
                &["cat".to_string(), "dog".to_string()],
            ),
            0.5,
        );
        // Same set in different order/duplication is a perfect match.
        approx(
            lexical_overlap(
                &["dog".to_string(), "cat".to_string(), "dog".to_string()],
                &["cat".to_string(), "dog".to_string()],
            ),
            1.0,
        );
        // Proper subset: {cat} vs {cat, dog, bird} = 1/3.
        approx(
            lexical_overlap(
                &cat,
                &["cat".to_string(), "dog".to_string(), "bird".to_string()],
            ),
            1.0 / 3.0,
        );
    }

    #[test]
    fn hybrid_score_edge_cases() {
        approx(hybrid_score(Some(0.0), 1.0), LEXICAL_WEIGHT);
        approx(hybrid_score(Some(0.0), 0.0), 0.0);
        // Negative semantic scores are passed through the blend, not clamped.
        approx(hybrid_score(Some(-1.0), 0.0), -SEMANTIC_WEIGHT);
        approx(hybrid_score(Some(0.5), 0.5), 0.5);
        approx(
            hybrid_score(Some(1.0), 0.0) + hybrid_score(Some(0.0), 1.0),
            1.0,
        );
        assert_eq!(hybrid_score(None, 0.0), 0.0);
    }

    #[tokio::test]
    async fn zero_topk_and_blank_query_short_circuit_without_embedding() {
        let (_dir, db) = seeded_db();
        JournalRepo::new(db.clone())
            .append("note", "garden herbs", None)
            .unwrap();
        let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));
        assert!(retrieval
            .search("garden", None, 0)
            .await
            .unwrap()
            .is_empty());
        assert!(retrieval.search("", None, 5).await.unwrap().is_empty());
        assert!(retrieval
            .search("  \t\n ", None, 5)
            .await
            .unwrap()
            .is_empty());
        assert!(retrieval
            .search_scoped("garden", None, 0, &SummaryScope::all())
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn empty_index_returns_empty_without_embedding() {
        let (_dir, db) = seeded_db();
        let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));
        let hits = retrieval.search("garden", None, 5).await.unwrap();
        assert!(hits.is_empty());
    }

    #[tokio::test]
    async fn single_char_query_has_no_tokens_and_ties_break_by_source_id() {
        let (_dir, db) = seeded_db();
        seed_journal_with_embedding(&db, "b-row", "garden herbs", Vec::new(), 2);
        seed_journal_with_embedding(&db, "a-row", "garden herbs", Vec::new(), 1);
        let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));
        // "x" trims non-empty so the early return does not fire, but tokenize
        // drops it: every lexical score is 0 and ids break the tie.
        let hits = retrieval.search("x", None, 10).await.unwrap();
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert!(hits.iter().all(|h| h.score == 0.0), "{hits:?}");
        let ids: Vec<&str> = hits.iter().map(|h| h.source_id.as_str()).collect();
        assert_eq!(ids, vec!["a-row", "b-row"]);
    }

    #[tokio::test]
    async fn failing_embedder_degrades_to_lexical_only() {
        let (_dir, db) = seeded_db();
        JournalRepo::new(db.clone())
            .append("note", "garden herbs", Some(&[1.0, 0.0]))
            .unwrap();
        let retrieval = MemoryRetrieval::new(db, Arc::new(FailingEmbedder));
        let hits = retrieval.search("garden", None, 5).await.unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        // Lexical-only: {garden} vs {garden, herbs} = 1/2, no semantic term.
        approx(hits[0].score, 0.5);
        assert_eq!(hits[0].kind, "journal");
    }

    #[tokio::test]
    async fn empty_embedding_responses_degrade_to_lexical_only() {
        let (_dir, db) = seeded_db();
        JournalRepo::new(db.clone())
            .append("note", "garden herbs", Some(&[1.0, 0.0]))
            .unwrap();
        for embedder in [
            Arc::new(EmptyOuterEmbedder) as Arc<dyn Embedder>,
            Arc::new(EmptyInnerEmbedder) as Arc<dyn Embedder>,
        ] {
            let retrieval = MemoryRetrieval::new(db.clone(), embedder);
            let hits = retrieval.search("garden", None, 5).await.unwrap();
            assert_eq!(hits.len(), 1, "{hits:?}");
            approx(hits[0].score, 0.5);
        }
    }

    #[tokio::test]
    async fn mismatched_dims_fall_back_to_lexical_but_zero_vector_scores_zero_semantic() {
        let (_dir, db) = seeded_db();
        seed_journal_with_embedding(&db, "mismatch", "garden herbs", vec![1.0], 1);
        seed_journal_with_embedding(&db, "zero-norm", "garden flowers blooms", vec![0.0, 0.0], 2);
        let retrieval = MemoryRetrieval::new(db, Arc::new(FixedEmbedder(vec![1.0, 0.0])));
        let hits = retrieval.search("garden", None, 10).await.unwrap();
        assert_eq!(hits.len(), 2, "{hits:?}");
        let by_id: std::collections::HashMap<&str, f32> = hits
            .iter()
            .map(|h| (h.source_id.as_str(), h.score))
            .collect();
        // Dim mismatch -> cosine_opt None -> score is lexical alone (1/2).
        approx(by_id["mismatch"], 0.5);
        // Matching dims but zero norm -> semantic Some(0.0) -> 0.25 * (1/3).
        approx(by_id["zero-norm"], LEXICAL_WEIGHT / 3.0);
        // Therefore the lexical-only fallback outranks the zero-semantic row.
        assert_eq!(hits[0].source_id, "mismatch");
    }

    #[tokio::test]
    async fn semantic_hit_outranks_lexical_only_and_topk_bounds_apply() {
        let (_dir, db) = seeded_db();
        seed_journal_with_embedding(&db, "sem-hit", "unrelated words here", vec![1.0, 0.0], 1);
        seed_journal_with_embedding(&db, "lex-hit", "garden", vec![0.0, 1.0], 2);
        seed_journal_with_embedding(&db, "weak-hit", "garden herbs extra", vec![0.0, 1.0], 3);
        let retrieval = MemoryRetrieval::new(db, Arc::new(FixedEmbedder(vec![1.0, 0.0])));
        // sem-hit: 0.75*1 + 0.25*0 = 0.75. lex-hit: 0.25*1 = 0.25.
        // weak-hit: semantic 0, lexical {garden}/{garden,herbs,extra} = 1/3.
        let hits = retrieval.search("garden", None, 10).await.unwrap();
        assert_eq!(hits.len(), 3, "{hits:?}");
        assert_eq!(hits[0].source_id, "sem-hit");
        approx(hits[0].score, 0.75);
        assert_eq!(hits[1].source_id, "lex-hit");
        approx(hits[1].score, 0.25);
        assert_eq!(hits[2].source_id, "weak-hit");
        approx(hits[2].score, LEXICAL_WEIGHT / 3.0);

        let top2 = retrieval.search("garden", None, 2).await.unwrap();
        assert_eq!(
            hit_ids(&top2),
            BTreeSet::from(["lex-hit".to_string(), "sem-hit".to_string()])
        );
        assert_eq!(top2.len(), 2);
        let top1 = retrieval.search("garden", None, 1).await.unwrap();
        assert_eq!(top1.len(), 1);
        assert_eq!(top1[0].source_id, "sem-hit");
        // Oversized top_k (including usize::MAX) simply returns everything.
        let all = retrieval.search("garden", None, usize::MAX).await.unwrap();
        assert_eq!(all.len(), 3);
    }

    #[tokio::test]
    async fn kind_filter_separates_journal_summary_and_unknown() {
        let (_dir, db) = seeded_db();
        let journal_id = JournalRepo::new(db.clone())
            .append("note", "garden journal note", None)
            .unwrap();
        seed_summary(
            &db,
            "s1",
            "garden summary plan",
            "garden summary plan",
            1,
            None,
            None,
        );
        let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));

        let journals = retrieval
            .search("garden", Some("journal"), 10)
            .await
            .unwrap();
        assert_eq!(hit_ids(&journals), BTreeSet::from([journal_id.clone()]));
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
    async fn scoped_journal_search_isolates_scope_but_global_and_null_dimension_rows_match() {
        let (_dir, db) = seeded_db();
        let repo = JournalRepo::new(db.clone());
        let global = repo.append("note", "garden global", None).unwrap();
        let scoped = |character: Option<&str>, universe: Option<&str>| SummaryScope {
            character_id: character.map(str::to_string),
            universe_id: universe.map(str::to_string),
        };
        let cj = |character: Option<&str>, universe: Option<&str>| JournalScope {
            character_id: character.map(str::to_string),
            universe_id: universe.map(str::to_string),
        };
        let c1u1 = repo
            .append_scoped("note", "garden c1u1", None, &cj(Some("c1"), Some("u1")))
            .unwrap();
        let c1null = repo
            .append_scoped("note", "garden c1null", None, &cj(Some("c1"), None))
            .unwrap();
        repo.append_scoped("note", "garden c2u1", None, &cj(Some("c2"), Some("u1")))
            .unwrap();
        repo.append_scoped("note", "garden c1u2", None, &cj(Some("c1"), Some("u2")))
            .unwrap();

        let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));

        // Default search (scope None/None) admits only fully-global rows.
        let default_hits = retrieval
            .search("garden", Some("journal"), 10)
            .await
            .unwrap();
        assert_eq!(hit_ids(&default_hits), BTreeSet::from([global.clone()]));

        // c1/u1 admits global, c1/u1, and c1 with NULL universe.
        let c1u1_hits = retrieval
            .search_scoped(
                "garden",
                Some("journal"),
                10,
                &scoped(Some("c1"), Some("u1")),
            )
            .await
            .unwrap();
        assert_eq!(
            hit_ids(&c1u1_hits),
            BTreeSet::from([global.clone(), c1u1.clone(), c1null.clone()])
        );

        // c1 with no universe dimension admits global + c1/NULL only: rows
        // carrying a universe are excluded when that dimension is NULL-bound.
        let c1_hits = retrieval
            .search_scoped("garden", Some("journal"), 10, &scoped(Some("c1"), None))
            .await
            .unwrap();
        assert_eq!(
            hit_ids(&c1_hits),
            BTreeSet::from([global.clone(), c1null.clone()])
        );

        // A different character sees only global rows for a c2/u1 query.
        let c2_hits = retrieval
            .search_scoped(
                "garden",
                Some("journal"),
                10,
                &scoped(Some("c2"), Some("u1")),
            )
            .await
            .unwrap();
        assert!(hit_ids(&c2_hits).contains(&global));
        assert!(!hit_ids(&c2_hits).contains(&c1u1));
        assert!(!hit_ids(&c2_hits).contains(&c1null));
    }

    #[tokio::test]
    async fn summary_scope_filtering_and_stale_or_orphan_embeddings_are_excluded() {
        let (_dir, db) = seeded_db();
        seed_summary(
            &db,
            "glob",
            "garden summary",
            "garden summary",
            1,
            None,
            None,
        );
        seed_summary(
            &db,
            "scoped",
            "garden scoped",
            "garden scoped",
            2,
            Some("c1"),
            Some("u1"),
        );
        // Embedding text no longer matches the live summary: must not surface.
        seed_summary(
            &db,
            "stale",
            "garden summary",
            "completely different",
            3,
            None,
            None,
        );
        // Orphan embedding with no live summary row at all.
        MemoryEmbeddingRepo::new(db.clone())
            .upsert(&anima_store::MemoryEmbeddingRecord {
                id: "summary:ghost".to_string(),
                kind: "summary".to_string(),
                content: "garden ghost".to_string(),
                vector: Vec::new(),
                created_at: 4,
            })
            .unwrap();

        let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));
        let default_hits = retrieval
            .search("garden", Some("summary"), 10)
            .await
            .unwrap();
        assert_eq!(
            hit_ids(&default_hits),
            BTreeSet::from(["summary:glob".to_string()])
        );

        let scope = SummaryScope {
            character_id: Some("c1".to_string()),
            universe_id: Some("u1".to_string()),
        };
        let scoped_hits = retrieval
            .search_scoped("garden", Some("summary"), 10, &scope)
            .await
            .unwrap();
        assert_eq!(
            hit_ids(&scoped_hits),
            BTreeSet::from(["summary:glob".to_string(), "summary:scoped".to_string()])
        );
    }

    #[tokio::test]
    async fn corrupted_stored_vector_propagates_as_error() {
        let (_dir, db) = seeded_db();
        let id = JournalRepo::new(db.clone())
            .append("note", "garden herbs", None)
            .unwrap();
        db.with_connection(|conn| {
            conn.execute(
                "update memory_embeddings set vector = 'not-json' where id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .unwrap();
        let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));
        let err = retrieval.search("garden", None, 5).await.unwrap_err();
        assert!(
            format!("{err:#}").contains("invalid vector"),
            "unexpected error: {err:#}"
        );
    }

    #[tokio::test]
    async fn content_is_preserved_verbatim_and_lexical_score_is_exact() {
        let (_dir, db) = seeded_db();
        let content = "Garden,\nHERBS! fresh-basil";
        JournalRepo::new(db.clone())
            .append("note", content, None)
            .unwrap();
        let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));
        let hits = retrieval.search("garden herbs", None, 5).await.unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].content, content);
        assert_eq!(hits[0].kind, "journal");
        // {garden, herbs} vs {garden, herbs, fresh, basil} = 2/4.
        approx(hits[0].score, 0.5);
    }

    #[tokio::test]
    async fn expanded_5w_style_query_still_surfaces_match_despite_dilution() {
        let (_dir, db) = seeded_db();
        JournalRepo::new(db.clone())
            .append("note", "Miso the cat likes hiking trails", None)
            .unwrap();
        let retrieval = MemoryRetrieval::new(db, Arc::new(PanicEmbedder));
        // Caller-expanded query: 5W probes dilute the Jaccard denominator but
        // the shared tokens (miso, cat, likes, hiking) still score the hit.
        // Note "trail" != "trails", so it contributes only to the union.
        let hits = retrieval
            .search("who miso what likes cat when hiking where trail", None, 5)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        // intersection 4, union 9 + 6 - 4 = 11.
        approx(hits[0].score, 4.0 / 11.0);
    }
}
