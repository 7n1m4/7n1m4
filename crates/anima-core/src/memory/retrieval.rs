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
//! items, so the assembled prompt carries a single grounding header. This
//! module also exposes [`MemoryRetrieval::build_prompt_block`], a convenience
//! formatter for callers that want a self-contained text block; it filters at
//! `min_score` and returns an empty string when nothing qualifies, so callers
//! can `push_str` unconditionally.
//!
//! # Notes
//!
//! - `search`/`build_prompt_block` are `async` and return
//!   `Result<_>` (embedding goes over HTTP); the spec sketch
//!   (`fn search(...) -> Vec<RetrievedMemory>`) is a simplification.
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

    /// Build a self-contained prompt block for callers outside `chat.rs`.
    ///
    /// `chat.rs` maps [`Self::search`] hits into grounding items instead, so
    /// the formatter adds only one header. Returns an empty string when no
    /// memory scores at or above `min_score`, so callers can append it
    /// unconditionally.
    pub async fn build_prompt_block(
        &self,
        query: &str,
        top_k: usize,
        min_score: f32,
    ) -> Result<String> {
        let memories = self.search(query, None, top_k).await?;
        let lines: Vec<String> = memories
            .into_iter()
            .filter(|m| m.score >= min_score)
            .map(|m| format!("- [{}] {}", m.kind, m.content))
            .collect();
        if lines.is_empty() {
            return Ok(String::new());
        }
        Ok(format!(
            "Relevant memories (retrieved automatically, may be outdated):\n{}\n",
            lines.join("\n")
        ))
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
