// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Append-only text journal.
//!
//! Thin facade over [`JournalRepo`] (`airi-store`), ported from the deleted Electron-era
//! store `packages/stage-ui/src/stores/memory-text-journal.ts`. Entries are
//! immutable once written: this module deliberately exposes no update or
//! delete operations.
//!
//! The repository indexes every append atomically for lexical recall. A
//! precomputed vector supplied via
//! [`TextJournalService::append_with_embedding_scoped`] also enables semantic
//! matching without a provider call on write.

use anima_store::{Database, JournalRepo, JournalScope, StoredJournalEntry};
use anyhow::Result;

/// Kind of text journal entry.
///
/// Wire values match the `kind` column whitelist in `airi-store`
/// (`note` | `dream` | `milestone` | `summary`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalKind {
    /// A freeform note.
    Note,
    /// A dreaming/"dream gate" outcome worth recording.
    Dream,
    /// A project milestone.
    Milestone,
    /// A roll-up summary of other journal material.
    Summary,
}

impl JournalKind {
    /// Wire string stored in the `kind` column.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Dream => "dream",
            Self::Milestone => "milestone",
            Self::Summary => "summary",
        }
    }
}

/// Append-only text journal service.
///
/// Cheap to clone; clones share the repository handle (and therefore the
/// database connection pool inside [`Database`]).
#[derive(Clone)]
pub struct TextJournalService {
    repo: JournalRepo,
}

impl TextJournalService {
    /// Create a journal service over the given database.
    pub fn new(db: Database) -> Self {
        Self {
            repo: JournalRepo::new(db),
        }
    }

    /// Append an entry of the given kind, without an embedding.
    pub fn append(&self, kind: JournalKind, content: &str) -> Result<String> {
        self.append_scoped(kind, content, &JournalScope::all())
    }

    /// Append an entry of the given kind with an explicit scope, without an
    /// embedding.
    pub fn append_scoped(
        &self,
        kind: JournalKind,
        content: &str,
        scope: &JournalScope,
    ) -> Result<String> {
        self.repo.append_scoped(kind.as_str(), content, None, scope)
    }

    /// Append an entry with a precomputed embedding vector and explicit
    /// scope; returns the entry id.
    ///
    /// This is the admission seam for lane ② (retrieval): the vector is
    /// stored as a JSON array in the `embedding` column. No embedding is
    /// computed here — callers supply their own.
    pub fn append_with_embedding_scoped(
        &self,
        kind: JournalKind,
        content: &str,
        embedding: Vec<f32>,
        scope: &JournalScope,
    ) -> Result<String> {
        self.repo
            .append_scoped(kind.as_str(), content, Some(&embedding), scope)
    }

    /// List the most recent entries, newest first.
    pub fn list_recent(&self, limit: usize) -> Result<Vec<StoredJournalEntry>> {
        self.repo.list_recent(limit)
    }

    /// List entries created within `[from_ms, to_ms]` (inclusive), oldest first.
    pub fn list_between(
        &self,
        from_ms: i64,
        to_ms: i64,
        limit: usize,
    ) -> Result<Vec<StoredJournalEntry>> {
        self.repo.list_between(from_ms, to_ms, limit)
    }

    /// Total number of entries.
    pub fn count(&self) -> Result<u64> {
        self.repo.count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn journal() -> (tempfile::TempDir, TextJournalService) {
        let dir = tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("journal.sqlite")).expect("open db");
        (dir, TextJournalService::new(db))
    }

    #[test]
    fn append_helpers_write_expected_kinds() {
        let (_dir, service) = journal();
        service.append(JournalKind::Note, "a note").unwrap();
        service
            .append(JournalKind::Milestone, "shipped P6")
            .unwrap();
        service
            .append(JournalKind::Dream, "dream gate: 2 threads")
            .unwrap();
        service
            .append(JournalKind::Summary, "weekly roll-up")
            .unwrap();

        let all = service.list_between(0, i64::MAX, 10).unwrap();
        assert_eq!(all.len(), 4);
        let kinds: Vec<&str> = all.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, vec!["note", "milestone", "dream", "summary"]);
        assert_eq!(service.count().unwrap(), 4);
    }

    #[test]
    fn empty_content_is_rejected_for_every_entrypoint() {
        let (_dir, service) = journal();
        assert!(service.append(JournalKind::Note, "  ").is_err());
        assert!(service.append(JournalKind::Milestone, "").is_err());
        assert!(service.append(JournalKind::Dream, "\n\t").is_err());
        assert!(service.append(JournalKind::Note, "   ").is_err());
        assert!(service
            .append_with_embedding_scoped(JournalKind::Note, "", vec![1.0], &JournalScope::all())
            .is_err());
        assert_eq!(service.count().unwrap(), 0);
    }

    #[test]
    fn embedding_write_path_round_trips() {
        let (_dir, service) = journal();
        let id = service
            .append_with_embedding_scoped(
                JournalKind::Note,
                "embedded",
                vec![0.125_f32, -2.5, 1024.0],
                &JournalScope::all(),
            )
            .unwrap();
        let entries = service.list_recent(1).unwrap();
        assert_eq!(entries[0].id, id);
        assert_eq!(entries[0].embedding, Some(vec![0.125_f32, -2.5, 1024.0]));

        // Default append leaves the embedding NULL.
        service.append(JournalKind::Note, "not embedded").unwrap();
        let entries = service.list_recent(1).unwrap();
        assert_eq!(entries[0].embedding, None);
    }

    #[test]
    fn list_between_is_chronological_and_limited() {
        let (_dir, service) = journal();
        for i in 0..5 {
            service
                .append(JournalKind::Note, &format!("note {i}"))
                .unwrap();
        }
        let all = service.list_between(0, i64::MAX, 10).unwrap();
        assert_eq!(all.len(), 5);
        for pair in all.windows(2) {
            assert!(pair[0].created_at <= pair[1].created_at);
        }
        assert_eq!(service.list_between(0, i64::MAX, 3).unwrap().len(), 3);

        let recent: Vec<String> = service
            .list_recent(2)
            .unwrap()
            .into_iter()
            .map(|e| e.content)
            .collect();
        assert_eq!(recent, vec!["note 4".to_string(), "note 3".to_string()]);
    }

    #[test]
    fn mixed_journal_kinds_filter_by_scope() {
        let (_dir, service) = journal();
        let scope_a = JournalScope {
            character_id: Some("char-a".to_string()),
            universe_id: Some("uni-a".to_string()),
        };
        let scope_b = JournalScope {
            character_id: Some("char-b".to_string()),
            universe_id: Some("uni-b".to_string()),
        };
        service
            .append_scoped(JournalKind::Note, "a note", &scope_a)
            .unwrap();
        service
            .append_scoped(JournalKind::Milestone, "a milestone", &scope_a)
            .unwrap();
        service
            .append_scoped(JournalKind::Note, "b distractor", &scope_b)
            .unwrap();

        let entries = service.repo.search_scoped(&scope_a, 10).unwrap();
        assert_eq!(entries.len(), 2);
        let mut kinds: Vec<&str> = entries.iter().map(|e| e.kind.as_str()).collect();
        kinds.sort_unstable();
        assert_eq!(kinds, vec!["milestone", "note"]);
        let mut contents: Vec<&str> = entries.iter().map(|e| e.content.as_str()).collect();
        contents.sort_unstable();
        assert_eq!(contents, vec!["a milestone", "a note"]);
    }

    #[test]
    fn scoped_note_append_is_found_only_in_its_scope() {
        let (_dir, service) = journal();
        let scope_a = JournalScope {
            character_id: Some("char-a".to_string()),
            universe_id: Some("uni-a".to_string()),
        };
        let scope_b = JournalScope {
            character_id: Some("char-b".to_string()),
            universe_id: Some("uni-b".to_string()),
        };
        let id = service
            .append_scoped(JournalKind::Note, "scoped quasar note", &scope_a)
            .unwrap();

        let in_scope = service.repo.search_scoped(&scope_a, 10).unwrap();
        assert_eq!(in_scope.len(), 1);
        assert_eq!(in_scope[0].id, id);
        assert_eq!(in_scope[0].kind, "note");
        assert_eq!(in_scope[0].content, "scoped quasar note");

        let cross_scope = service.repo.search_scoped(&scope_b, 10).unwrap();
        assert!(cross_scope.is_empty());
    }
}

#[cfg(test)]
mod tdd_w074_tests {
    use super::*;
    use tempfile::tempdir;

    fn tdd_journal() -> (tempfile::TempDir, TextJournalService) {
        let dir = tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("journal-w074.sqlite")).expect("open db");
        (dir, TextJournalService::new(db))
    }

    fn by_content<'a>(entries: &'a [StoredJournalEntry], content: &str) -> &'a StoredJournalEntry {
        entries
            .iter()
            .find(|e| e.content == content)
            .expect("entry present")
    }

    #[test]
    fn journal_kind_as_str_covers_every_variant() {
        assert_eq!(JournalKind::Note.as_str(), "note");
        assert_eq!(JournalKind::Dream.as_str(), "dream");
        assert_eq!(JournalKind::Milestone.as_str(), "milestone");
        assert_eq!(JournalKind::Summary.as_str(), "summary");

        let kinds = [
            JournalKind::Note,
            JournalKind::Dream,
            JournalKind::Milestone,
            JournalKind::Summary,
        ];
        for (i, a) in kinds.iter().enumerate() {
            for b in kinds.iter().skip(i + 1) {
                assert_ne!(a.as_str(), b.as_str());
                assert_ne!(a, b);
            }
        }
        // Copy semantics: as_str consumes by value but the binding stays usable.
        let kind = JournalKind::Dream;
        let copied = kind;
        assert_eq!(kind.as_str(), copied.as_str());
        assert_eq!(kind.clone(), JournalKind::Dream);
    }

    #[test]
    fn append_scoped_preserves_every_none_some_combination() {
        let (_dir, service) = tdd_journal();
        assert_eq!(JournalScope::default(), JournalScope::all());

        let char_only = JournalScope {
            character_id: Some("char-x".to_string()),
            universe_id: None,
        };
        let universe_only = JournalScope {
            character_id: None,
            universe_id: Some("uni-x".to_string()),
        };
        let both = JournalScope {
            character_id: Some("char-x".to_string()),
            universe_id: Some("uni-x".to_string()),
        };
        let empty_char = JournalScope {
            character_id: Some(String::new()),
            universe_id: None,
        };

        let global_id = service
            .append_scoped(JournalKind::Note, "global row", &JournalScope::all())
            .unwrap();
        service
            .append_scoped(JournalKind::Dream, "char row", &char_only)
            .unwrap();
        service
            .append_scoped(JournalKind::Milestone, "universe row", &universe_only)
            .unwrap();
        service
            .append_scoped(JournalKind::Summary, "both row", &both)
            .unwrap();
        service
            .append_scoped(JournalKind::Note, "empty char row", &empty_char)
            .unwrap();

        let all = service.list_between(0, i64::MAX, 10).unwrap();
        assert_eq!(all.len(), 5);

        let global = by_content(&all, "global row");
        assert_eq!(global.id, global_id);
        assert_eq!(global.kind, "note");
        assert_eq!(global.character_id, None);
        assert_eq!(global.universe_id, None);

        let char_row = by_content(&all, "char row");
        assert_eq!(char_row.kind, "dream");
        assert_eq!(char_row.character_id.as_deref(), Some("char-x"));
        assert_eq!(char_row.universe_id, None);

        let universe_row = by_content(&all, "universe row");
        assert_eq!(universe_row.kind, "milestone");
        assert_eq!(universe_row.character_id, None);
        assert_eq!(universe_row.universe_id.as_deref(), Some("uni-x"));

        let both_row = by_content(&all, "both row");
        assert_eq!(both_row.kind, "summary");
        assert_eq!(both_row.character_id.as_deref(), Some("char-x"));
        assert_eq!(both_row.universe_id.as_deref(), Some("uni-x"));

        // Some("") is stored verbatim and stays distinct from None.
        let empty_row = by_content(&all, "empty char row");
        assert_eq!(empty_row.character_id, Some(String::new()));
        assert_eq!(empty_row.universe_id, None);

        // Scope filtering: a Some field matches exactly, None matches all.
        let mut char_hits: Vec<String> = service
            .repo
            .search_scoped(&char_only, 10)
            .unwrap()
            .into_iter()
            .map(|e| e.content)
            .collect();
        char_hits.sort_unstable();
        assert_eq!(char_hits, vec!["both row", "char row"]);

        let mut universe_hits: Vec<String> = service
            .repo
            .search_scoped(&universe_only, 10)
            .unwrap()
            .into_iter()
            .map(|e| e.content)
            .collect();
        universe_hits.sort_unstable();
        assert_eq!(universe_hits, vec!["both row", "universe row"]);

        let empty_hits = service.repo.search_scoped(&empty_char, 10).unwrap();
        assert_eq!(empty_hits.len(), 1);
        assert_eq!(empty_hits[0].content, "empty char row");

        assert_eq!(
            service
                .repo
                .search_scoped(&JournalScope::all(), 10)
                .unwrap()
                .len(),
            5
        );
        assert_eq!(service.count().unwrap(), 5);
    }

    #[test]
    fn append_with_embedding_empty_vec_is_distinct_from_none() {
        let (_dir, service) = tdd_journal();
        let empty_id = service
            .append_with_embedding_scoped(
                JournalKind::Note,
                "empty vec",
                vec![],
                &JournalScope::all(),
            )
            .unwrap();
        let none_id = service.append(JournalKind::Note, "no vec").unwrap();
        let single_id = service
            .append_with_embedding_scoped(
                JournalKind::Note,
                "single vec",
                vec![42.5],
                &JournalScope::all(),
            )
            .unwrap();

        let entries = service.list_recent(10).unwrap();
        assert_eq!(entries.len(), 3);
        let find = |id: &str| {
            entries
                .iter()
                .find(|e| e.id == id)
                .expect("entry")
                .embedding
                .clone()
        };
        assert_eq!(find(&empty_id), Some(vec![]));
        assert_eq!(find(&none_id), None);
        assert_eq!(find(&single_id), Some(vec![42.5]));
    }

    #[test]
    fn append_with_embedding_round_trips_edge_floats() {
        let (_dir, service) = tdd_journal();
        let vector = vec![0.0_f32, -1.5, f32::MAX, f32::MIN_POSITIVE, 1_000_000.0];
        let id = service
            .append_with_embedding_scoped(
                JournalKind::Summary,
                "edge floats",
                vector.clone(),
                &JournalScope::all(),
            )
            .unwrap();
        let entries = service.list_recent(1).unwrap();
        assert_eq!(entries[0].id, id);
        assert_eq!(entries[0].embedding, Some(vector));
        assert_eq!(entries[0].updated_at, entries[0].created_at);
    }

    #[test]
    fn list_recent_zero_and_oversized_limits() {
        let (_dir, service) = tdd_journal();
        assert!(service.list_recent(0).unwrap().is_empty());
        assert!(service.list_recent(10).unwrap().is_empty());

        for i in 0..4 {
            service
                .append(JournalKind::Note, &format!("recent {i}"))
                .unwrap();
        }

        assert!(service.list_recent(0).unwrap().is_empty());
        assert_eq!(service.count().unwrap(), 4);

        let one = service.list_recent(1).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].content, "recent 3");

        let exact = service.list_recent(4).unwrap();
        assert_eq!(exact.len(), 4);
        assert_eq!(exact[0].content, "recent 3");
        assert_eq!(exact[3].content, "recent 0");

        assert_eq!(service.list_recent(100).unwrap().len(), 4);
        assert_eq!(service.list_recent(usize::MAX).unwrap().len(), 4);
    }

    #[test]
    fn list_between_inclusive_bounds_and_empty_ranges() {
        let (_dir, service) = tdd_journal();
        assert!(service.list_between(0, i64::MAX, 10).unwrap().is_empty());

        for i in 0..3 {
            service
                .append(JournalKind::Note, &format!("bound {i}"))
                .unwrap();
        }
        let all = service.list_between(0, i64::MAX, 10).unwrap();
        assert_eq!(all.len(), 3);
        let min_ts = all[0].created_at;
        let max_ts = all[2].created_at;
        assert!(min_ts <= max_ts);
        assert!(min_ts > 0);

        // Both endpoints are inclusive.
        assert_eq!(service.list_between(min_ts, max_ts, 10).unwrap().len(), 3);
        let at_min = service.list_between(min_ts, min_ts, 10).unwrap();
        assert!(!at_min.is_empty());
        assert!(at_min.iter().all(|e| e.created_at == min_ts));
        assert_eq!(at_min[0].id, all[0].id);
        let at_max = service.list_between(max_ts, max_ts, 10).unwrap();
        assert!(!at_max.is_empty());
        assert!(at_max.iter().all(|e| e.created_at == max_ts));
        assert_eq!(at_max.last().expect("last").id, all[2].id);

        // Just outside the populated window is empty.
        assert!(service
            .list_between(min_ts - 1, min_ts - 1, 10)
            .unwrap()
            .is_empty());
        assert!(service
            .list_between(max_ts + 1, max_ts + 1000, 10)
            .unwrap()
            .is_empty());
        assert!(service.list_between(0, 0, 10).unwrap().is_empty());

        // Inverted ranges cannot match any row.
        assert!(service
            .list_between(max_ts + 1000, min_ts, 10)
            .unwrap()
            .is_empty());
        assert!(service.list_between(1, 0, 10).unwrap().is_empty());

        // Limit 0, truncation to the oldest row, and an oversized limit.
        assert!(service.list_between(0, i64::MAX, 0).unwrap().is_empty());
        let one = service.list_between(0, i64::MAX, 1).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].id, all[0].id);
        assert_eq!(
            service.list_between(0, i64::MAX, usize::MAX).unwrap().len(),
            3
        );
    }

    #[test]
    fn count_tracks_successful_appends_only() {
        let (_dir, service) = tdd_journal();
        assert_eq!(service.count().unwrap(), 0);

        service.append(JournalKind::Note, "one").unwrap();
        assert_eq!(service.count().unwrap(), 1);

        let scoped = JournalScope {
            character_id: Some("char-count".to_string()),
            universe_id: None,
        };
        service
            .append_scoped(JournalKind::Dream, "two", &scoped)
            .unwrap();
        service
            .append_with_embedding_scoped(
                JournalKind::Summary,
                "three",
                vec![1.0],
                &JournalScope::all(),
            )
            .unwrap();
        assert_eq!(service.count().unwrap(), 3);

        // Rejected appends must not move the count.
        assert!(service.append(JournalKind::Note, "   ").is_err());
        assert!(service
            .append_scoped(JournalKind::Note, "", &scoped)
            .is_err());
        assert!(service
            .append_with_embedding_scoped(JournalKind::Note, "\t\n", vec![], &JournalScope::all())
            .is_err());
        assert_eq!(service.count().unwrap(), 3);
    }

    #[test]
    fn clone_shares_underlying_journal() {
        let (_dir, service) = tdd_journal();
        let clone = service.clone();

        let id = clone.append(JournalKind::Milestone, "via clone").unwrap();
        assert_eq!(service.count().unwrap(), 1);
        let seen = service.list_recent(1).unwrap();
        assert_eq!(seen[0].id, id);
        assert_eq!(seen[0].content, "via clone");

        service.append(JournalKind::Note, "via original").unwrap();
        assert_eq!(clone.count().unwrap(), 2);
        assert_eq!(clone.list_recent(1).unwrap()[0].content, "via original");
    }

    #[test]
    fn padded_and_unicode_content_stored_verbatim() {
        let (_dir, service) = tdd_journal();
        let padded = "  padded\tcontent\nwith lines  ";
        let unicode = "héllo ünïcode ✓ journal";
        service.append(JournalKind::Note, padded).unwrap();
        service.append(JournalKind::Note, unicode).unwrap();

        let all = service.list_between(0, i64::MAX, 10).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(by_content(&all, padded).content, padded);
        assert_eq!(by_content(&all, unicode).content, unicode);

        // Returned ids are non-empty and unique per entry.
        let mut ids: Vec<&str> = all.iter().map(|e| e.id.as_str()).collect();
        assert!(ids.iter().all(|id| !id.is_empty()));
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 2);
    }
}
