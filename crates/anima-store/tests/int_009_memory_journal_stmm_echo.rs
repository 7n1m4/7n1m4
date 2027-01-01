//! Deterministic cross-pillar integration tests for SQLite memory persistence
//! in `crates/anima-store`: the append-only journal, STMM daily summaries,
//! echo chips, and the `memory_embeddings` retrieval index must share the
//! same character/universe scoping semantics and survive a reopen together.
//!
//! Each test opens a fresh database inside a `tempdir` (removed on drop), so
//! tests are independent and order-independent. Timestamps are explicit where
//! ordering is asserted, and journal appends rely on the `rowid` tie-break
//! rather than wall-clock ordering.

use anima_store::{
    retag_universe, Database, EchoChipRepo, JournalRepo, JournalScope, MemoryEmbeddingRecord,
    MemoryEmbeddingRepo, RetaggedArtifacts, StoredEchoChip, StoredSummary, SummaryRepo,
    SummaryScope,
};
use tempfile::tempdir;

fn db_in_tmp(name: &str) -> (tempfile::TempDir, Database) {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join(format!("int_009_{name}.sqlite"));
    let db = Database::open(&path).expect("open db");
    (dir, db)
}

fn journal_scope(character_id: &str, universe_id: &str) -> JournalScope {
    JournalScope {
        character_id: Some(character_id.to_string()),
        universe_id: Some(universe_id.to_string()),
    }
}

fn summary_scope(character_id: &str, universe_id: &str) -> SummaryScope {
    SummaryScope {
        character_id: Some(character_id.to_string()),
        universe_id: Some(universe_id.to_string()),
    }
}

fn summary_row(
    id: &str,
    day: &str,
    content: &str,
    character_id: Option<&str>,
    universe_id: Option<&str>,
    created_at: i64,
) -> StoredSummary {
    StoredSummary {
        id: id.to_string(),
        day: day.to_string(),
        content: content.to_string(),
        source_session_ids: Vec::new(),
        token_estimate: 1,
        created_at,
        character_id: character_id.map(str::to_string),
        universe_id: universe_id.map(str::to_string),
    }
}

fn chip_row(
    id: &str,
    character_id: &str,
    universe_id: Option<&str>,
    chip_json: &str,
    created_at: i64,
) -> StoredEchoChip {
    StoredEchoChip {
        id: id.to_string(),
        character_id: character_id.to_string(),
        universe_id: universe_id.map(str::to_string),
        chip_json: chip_json.to_string(),
        created_at,
    }
}

// ---------------------------------------------------------------------------
// Scope isolation across pillars
// ---------------------------------------------------------------------------

#[test]
fn scoped_pillars_are_isolated_per_character_and_universe() {
    let (_dir, db) = db_in_tmp("scope-isolation");
    let journal = JournalRepo::new(db.clone());
    let summaries = SummaryRepo::new(db.clone());
    let chips = EchoChipRepo::new(db.clone());
    let index = MemoryEmbeddingRepo::new(db.clone());

    let char_a_u1 = journal_scope("char-a", "uni-1");
    let char_a_u2 = journal_scope("char-a", "uni-2");
    let char_b_u1 = journal_scope("char-b", "uni-1");

    let j_a_u1 = journal
        .append_scoped("note", "alpha uni1", None, &char_a_u1)
        .expect("append journal uni1");
    let j_a_u2 = journal
        .append_scoped("note", "alpha uni2", None, &char_a_u2)
        .expect("append journal uni2");
    let j_b_u1 = journal
        .append_scoped("dream", "beta uni1", None, &char_b_u1)
        .expect("append journal uni1");

    summaries
        .upsert(&summary_row(
            "sum-a-u1",
            "2026-03-01",
            "summary alpha",
            Some("char-a"),
            Some("uni-1"),
            1000,
        ))
        .expect("insert summary uni1");
    summaries
        .upsert(&summary_row(
            "sum-a-u2",
            "2026-03-02",
            "summary alpha",
            Some("char-a"),
            Some("uni-2"),
            2000,
        ))
        .expect("insert summary uni2");
    summaries
        .upsert(&summary_row(
            "sum-b-u1",
            "2026-03-01",
            "summary beta",
            Some("char-b"),
            Some("uni-1"),
            3000,
        ))
        .expect("insert summary uni1");

    chips
        .insert_chip(&chip_row(
            "chip-a-u1",
            "char-a",
            Some("uni-1"),
            r#"{"emotion":"happy"}"#,
            4000,
        ))
        .expect("insert chip uni1");
    chips
        .insert_chip(&chip_row(
            "chip-a-u2",
            "char-a",
            Some("uni-2"),
            r#"{"emotion":"calm"}"#,
            5000,
        ))
        .expect("insert chip uni2");

    // Journal: exact-match scoping, no NULL leakage.
    let rows_a_u1 = journal
        .search_scoped(&char_a_u1, 10)
        .expect("search journal uni1");
    assert_eq!(rows_a_u1.len(), 1);
    assert_eq!(rows_a_u1[0].id, j_a_u1);
    assert_eq!(rows_a_u1[0].content, "alpha uni1");
    assert_eq!(rows_a_u1[0].character_id.as_deref(), Some("char-a"));
    assert_eq!(rows_a_u1[0].universe_id.as_deref(), Some("uni-1"));

    let rows_a_u2 = journal
        .search_scoped(&char_a_u2, 10)
        .expect("search journal uni2");
    assert_eq!(rows_a_u2.len(), 1);
    assert_eq!(rows_a_u2[0].id, j_a_u2);
    assert_eq!(rows_a_u2[0].content, "alpha uni2");

    let rows_b_u1 = journal
        .search_scoped(&char_b_u1, 10)
        .expect("search journal char-b");
    assert_eq!(rows_b_u1.len(), 1);
    assert_eq!(rows_b_u1[0].id, j_b_u1);

    // The unfiltered view sees every scoped row, newest first.
    let all = journal
        .search_scoped(&JournalScope::all(), 10)
        .expect("search journal all");
    assert_eq!(all.len(), 3);
    assert_eq!(
        all.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec![j_b_u1.as_str(), j_a_u2.as_str(), j_a_u1.as_str()]
    );
    assert!(all
        .iter()
        .all(|e| e.character_id.is_some() && e.universe_id.is_some()));

    // Summaries: scoped listing and counting per character/universe.
    let s_rows_a_u1 = summaries
        .list_recent_scoped(10, &summary_scope("char-a", "uni-1"))
        .expect("list summaries char-a uni-1");
    assert_eq!(s_rows_a_u1.len(), 1);
    assert_eq!(s_rows_a_u1[0].id, "sum-a-u1");
    assert_eq!(s_rows_a_u1[0].content, "summary alpha");
    assert_eq!(s_rows_a_u1[0].source_session_ids, Vec::<String>::new());

    let s_rows_a_u2 = summaries
        .list_recent_scoped(10, &summary_scope("char-a", "uni-2"))
        .expect("list summaries char-a uni-2");
    assert_eq!(s_rows_a_u2.len(), 1);
    assert_eq!(s_rows_a_u2[0].id, "sum-a-u2");

    let s_rows_b_u1 = summaries
        .list_recent_scoped(10, &summary_scope("char-b", "uni-1"))
        .expect("list summaries char-b uni-1");
    assert_eq!(s_rows_b_u1.len(), 1);
    assert_eq!(s_rows_b_u1[0].id, "sum-b-u1");

    assert_eq!(summaries.count().unwrap(), 3);
    let all_summaries = summaries.list_recent(10).expect("list all summaries");
    assert_eq!(all_summaries.len(), 3);
    // list_recent orders newest day first, then newest created_at.
    assert_eq!(all_summaries[0].id, "sum-a-u2");

    // Echo chips: scoped listing isolates universes but keeps the character.
    let c_rows_a_u1 = chips
        .list_by_character_scoped("char-a", Some("uni-1"))
        .expect("list chips char-a uni-1");
    assert_eq!(c_rows_a_u1.len(), 1);
    assert_eq!(c_rows_a_u1[0].id, "chip-a-u1");
    assert_eq!(c_rows_a_u1[0].universe_id.as_deref(), Some("uni-1"));
    assert_eq!(c_rows_a_u1[0].chip_json, r#"{"emotion":"happy"}"#);

    let c_rows_a_u2 = chips
        .list_by_character_scoped("char-a", Some("uni-2"))
        .expect("list chips char-a uni-2");
    assert_eq!(c_rows_a_u2.len(), 1);
    assert_eq!(c_rows_a_u2[0].id, "chip-a-u2");

    // Unscoped per-character listing sees both universes for that character
    // and nothing for another character.
    assert_eq!(chips.list_by_character("char-a").unwrap().len(), 2);
    assert!(chips.list_by_character("char-b").unwrap().is_empty());

    // The retrieval index indexes every journal entry (plain notes carry an
    // empty vector and stay lexical candidates) and scopes by the live row.
    assert_eq!(index.count().unwrap(), 3);
    let candidates = index
        .list_for_prompt(10, Some("journal"), &summary_scope("char-a", "uni-1"))
        .expect("list journal candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].id, j_a_u1);
    assert_eq!(candidates[0].kind, "journal");
    assert_eq!(candidates[0].vector, Vec::<f32>::new());
    assert_eq!(candidates[0].content, "alpha uni1");
    // The opposite universe does not leak into the candidate list.
    assert!(index
        .list_for_prompt(10, Some("journal"), &summary_scope("char-a", "uni-2"))
        .unwrap()
        .iter()
        .all(|r| r.id == j_a_u2));
}

// ---------------------------------------------------------------------------
// Legacy NULL-scope behavior (R-047)
// ---------------------------------------------------------------------------

#[test]
fn legacy_null_scope_rows_are_global_for_summaries_and_chips_but_hidden_from_scoped_journal_search()
{
    let (_dir, db) = db_in_tmp("legacy-scope");
    let journal = JournalRepo::new(db.clone());
    let summaries = SummaryRepo::new(db.clone());
    let chips = EchoChipRepo::new(db.clone());

    let legacy_journal = journal
        .append("note", "legacy journal note", None)
        .expect("append legacy journal");
    summaries
        .insert(&summary_row(
            "sum-legacy",
            "2026-03-02",
            "legacy summary",
            None,
            None,
            1500,
        ))
        .expect("insert legacy summary");
    chips
        .insert_chip(&chip_row("chip-legacy", "char-a", None, "{}", 2500))
        .expect("insert legacy chip");

    // Journal search uses exact match: a `Some` filter excludes NULL rows.
    let scoped = journal_scope("char-a", "uni-1");
    assert!(journal
        .search_scoped(&scoped, 10)
        .expect("search scoped journal")
        .is_empty());
    let all_journal = journal
        .search_scoped(&JournalScope::all(), 10)
        .expect("search all journal");
    assert_eq!(all_journal.len(), 1);
    assert_eq!(all_journal[0].id, legacy_journal);
    assert!(all_journal[0].character_id.is_none());
    assert!(all_journal[0].universe_id.is_none());

    // Summaries treat NULL as global: a `Some` scope still reads the row.
    let s_rows = summaries
        .list_recent_scoped(10, &summary_scope("char-a", "uni-1"))
        .expect("list legacy summary under scope");
    assert_eq!(s_rows.len(), 1);
    assert_eq!(s_rows[0].id, "sum-legacy");
    assert!(s_rows[0].character_id.is_none());
    assert!(s_rows[0].universe_id.is_none());
    assert_eq!(summaries.count().unwrap(), 1);

    // Echo chips follow the same NULL-is-global rule, scoped by character.
    let c_rows = chips
        .list_by_character_scoped("char-a", Some("uni-1"))
        .expect("list legacy chip under scope");
    assert_eq!(c_rows.len(), 1);
    assert_eq!(c_rows[0].id, "chip-legacy");
    assert!(c_rows[0].universe_id.is_none());
    assert!(chips
        .list_by_character_scoped("char-b", Some("uni-1"))
        .expect("list chip for other character")
        .is_empty());
}

// ---------------------------------------------------------------------------
// Echo chip upsert/delete idempotency
// ---------------------------------------------------------------------------

#[test]
fn echo_chip_upsert_and_delete_are_idempotent_and_can_promote_to_scope() {
    let (_dir, db) = db_in_tmp("echo-idempotent");
    let chips = EchoChipRepo::new(db.clone());

    let scoped = chip_row("chip-1", "char-a", Some("uni-1"), r#"{"v":1}"#, 1000);
    chips.insert_chip(&scoped).expect("insert chip first time");
    // Re-sending the same id replaces the payload in place: one row, new JSON,
    // and the caller-provided created_at is preserved.
    let replaced = StoredEchoChip {
        chip_json: r#"{"v":2}"#.to_string(),
        ..scoped.clone()
    };
    chips.insert_chip(&replaced).expect("reinsert same chip id");
    assert_eq!(chips.list_by_character("char-a").unwrap().len(), 1);
    let rows = chips.list_by_character("char-a").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].chip_json, r#"{"v":2}"#);
    assert_eq!(rows[0].created_at, 1000);
    assert_eq!(rows[0].universe_id.as_deref(), Some("uni-1"));

    // Deleting twice: the second delete is a no-op that returns false.
    assert!(chips.delete("chip-1").expect("delete chip"));
    assert!(chips.list_by_character("char-a").unwrap().is_empty());
    assert!(!chips.delete("chip-1").expect("delete chip again"));
    assert_eq!(chips.list_by_character("char-a").unwrap().len(), 0);

    // A legacy (NULL-scope) chip inserted through `insert` is promoted to an
    // explicit universe when the same id is inserted via `insert_chip`.
    chips
        .insert("chip-2", "char-a", r#"{"legacy":true}"#)
        .expect("insert legacy chip");
    let promoted = chip_row(
        "chip-2",
        "char-a",
        Some("uni-2"),
        r#"{"legacy":false}"#,
        2000,
    );
    chips.insert_chip(&promoted).expect("promote legacy chip");
    assert_eq!(chips.list_by_character("char-a").unwrap().len(), 1);
    let rows = chips.list_by_character("char-a").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "chip-2");
    assert_eq!(rows[0].universe_id.as_deref(), Some("uni-2"));
    assert_eq!(rows[0].chip_json, r#"{"legacy":false}"#);
    assert_eq!(rows[0].created_at, 2000);

    // The promotion is visible under the new universe and no longer under the
    // old one.
    assert_eq!(
        chips
            .list_by_character_scoped("char-a", Some("uni-2"))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        chips
            .list_by_character_scoped("char-a", Some("uni-1"))
            .unwrap()
            .len(),
        0
    );
}

// ---------------------------------------------------------------------------
// Summary upsert/delete idempotency
// ---------------------------------------------------------------------------

#[test]
fn summary_upsert_and_delete_are_idempotent() {
    let (_dir, db) = db_in_tmp("summary-upsert");
    let summaries = SummaryRepo::new(db.clone());

    let summary = summary_row(
        "sum-1",
        "2026-03-01",
        "first content",
        Some("char-a"),
        Some("uni-1"),
        1000,
    );
    summaries.insert(&summary).expect("insert summary");
    assert_eq!(summaries.count().unwrap(), 1);

    let listed = summaries.list_by_day("2026-03-01").expect("list day");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].content, "first content");

    // Upsert with the same id but a new day/content replaces the row instead
    // of failing on the primary key, so a re-sent block is idempotent.
    let mut updated = summary.clone();
    updated.content = "second content".to_string();
    updated.day = "2026-03-02".to_string();
    updated.created_at = 2000;
    summaries.upsert(&updated).expect("upsert updated summary");
    assert_eq!(summaries.count().unwrap(), 1);
    assert!(summaries
        .list_by_day("2026-03-01")
        .expect("list old day")
        .is_empty());
    let new_day = summaries.list_by_day("2026-03-02").expect("list new day");
    assert_eq!(new_day.len(), 1);
    assert_eq!(new_day[0].id, "sum-1");
    assert_eq!(new_day[0].content, "second content");
    assert_eq!(new_day[0].created_at, 2000);

    // Upserting the identical snapshot again changes nothing.
    summaries
        .upsert(&updated)
        .expect("upsert identical snapshot");
    assert_eq!(summaries.count().unwrap(), 1);
    assert_eq!(summaries.list_by_day("2026-03-02").unwrap().len(), 1);

    // Delete returns true once and false on repeat; the row is gone for good.
    assert!(summaries.delete("sum-1").expect("delete summary"));
    assert!(!summaries.delete("sum-1").expect("delete summary again"));
    assert_eq!(summaries.count().unwrap(), 0);
    assert!(summaries
        .list_recent(10)
        .expect("list recent after delete")
        .is_empty());
    assert!(summaries
        .list_recent_scoped(10, &summary_scope("char-a", "uni-1"))
        .expect("list scoped after delete")
        .is_empty());
}

// ---------------------------------------------------------------------------
// Journal embedding lifecycle and delete cascade
// ---------------------------------------------------------------------------

#[test]
fn journal_embedding_index_tracks_entries_and_is_removed_on_delete() {
    let (_dir, db) = db_in_tmp("journal-embedding");
    let journal = JournalRepo::new(db.clone());
    let index = MemoryEmbeddingRepo::new(db.clone());
    let scope = journal_scope("char-a", "uni-1");

    let vector = [0.5_f32, -1.0, 2.0];
    let with_vector = journal
        .append_scoped("note", "embedded journal text", Some(&vector), &scope)
        .expect("append journal with embedding");
    let plain = journal
        .append_scoped("note", "plain journal text", None, &scope)
        .expect("append journal without embedding");

    let entries = journal.search_scoped(&scope, 10).expect("search journal");
    assert_eq!(entries.len(), 2);
    let with_entry = entries
        .iter()
        .find(|e| e.id == with_vector)
        .expect("vector entry");
    assert_eq!(with_entry.embedding, Some(vec![0.5, -1.0, 2.0]));
    assert_eq!(with_entry.created_at, with_entry.updated_at);
    let plain_entry = entries.iter().find(|e| e.id == plain).expect("plain entry");
    assert_eq!(plain_entry.embedding, None);
    assert_eq!(plain_entry.created_at, plain_entry.updated_at);
    assert_eq!(with_entry.kind, "note");

    // Both entries have an index row: a supplied vector, or an empty vector
    // for lexical-only notes.
    assert_eq!(index.count().unwrap(), 2);
    let candidates = index
        .list_for_prompt(10, Some("journal"), &summary_scope("char-a", "uni-1"))
        .expect("list journal candidates");
    assert_eq!(candidates.len(), 2);
    let indexed = candidates
        .iter()
        .find(|r| r.id == with_vector)
        .expect("indexed vector row");
    assert_eq!(indexed.vector, vec![0.5, -1.0, 2.0]);
    assert_eq!(indexed.content, "embedded journal text");
    assert_eq!(indexed.kind, "journal");
    assert!(index
        .list_for_prompt(10, Some("summary"), &summary_scope("char-a", "uni-1"))
        .expect("list summary candidates")
        .is_empty());

    // Deleting the journal entry removes its index row in the same transaction.
    assert!(journal.delete(&with_vector).expect("delete journal entry"));
    assert_eq!(index.count().unwrap(), 1);
    assert!(!journal.delete(&with_vector).expect("delete again"));
    let candidates_after = index
        .list_for_prompt(10, Some("journal"), &summary_scope("char-a", "uni-1"))
        .expect("list candidates after delete");
    assert_eq!(candidates_after.len(), 1);
    assert_eq!(candidates_after[0].id, plain);
    assert_eq!(candidates_after[0].vector, Vec::<f32>::new());
}

// ---------------------------------------------------------------------------
// Summary embedding lifecycle: live source, current text, scope
// ---------------------------------------------------------------------------

#[test]
fn summary_embedding_index_requires_live_source_and_current_text() {
    let (_dir, db) = db_in_tmp("summary-embedding");
    let summaries = SummaryRepo::new(db.clone());
    let index = MemoryEmbeddingRepo::new(db.clone());
    let scope = summary_scope("char-a", "uni-1");

    let summary = summary_row(
        "sum-1",
        "2026-03-03",
        "current summary text",
        Some("char-a"),
        Some("uni-1"),
        3000,
    );
    summaries.upsert(&summary).expect("insert summary");
    index
        .upsert(&MemoryEmbeddingRecord {
            id: "summary:sum-1".to_string(),
            kind: "summary".to_string(),
            content: summary.content.clone(),
            vector: vec![0.25, 0.5],
            created_at: 3001,
        })
        .expect("upsert summary embedding");
    assert_eq!(index.count().unwrap(), 1);

    let candidates = index
        .list_for_prompt(10, Some("summary"), &scope)
        .expect("list summary candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].id, "summary:sum-1");
    assert_eq!(candidates[0].vector, vec![0.25, 0.5]);
    assert_eq!(candidates[0].content, "current summary text");

    // A scope that excludes the summary's universe cannot see it.
    let other_scope = summary_scope("char-a", "uni-2");
    assert!(index
        .list_for_prompt(10, Some("summary"), &other_scope)
        .expect("list out-of-scope summaries")
        .is_empty());

    // Obsolete text cannot qualify: the summary was updated, the index was
    // not refreshed, so the row must be filtered out.
    let mut stale = summary.clone();
    stale.content = "superseded summary text".to_string();
    stale.created_at = 3100;
    summaries.upsert(&stale).expect("upsert updated summary");
    assert!(index
        .list_for_prompt(10, Some("summary"), &scope)
        .expect("list stale summary candidates")
        .is_empty());

    // Refreshing the index restores the row with the new vector.
    index
        .upsert(&MemoryEmbeddingRecord {
            id: "summary:sum-1".to_string(),
            kind: "summary".to_string(),
            content: stale.content.clone(),
            vector: vec![0.75],
            created_at: 3200,
        })
        .expect("upsert refreshed summary embedding");
    let candidates = index
        .list_for_prompt(10, Some("summary"), &scope)
        .expect("list refreshed summary candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].content, "superseded summary text");
    assert_eq!(candidates[0].vector, vec![0.75]);

    // Deleting the summary removes its source, so the index row can no longer
    // qualify even though it is still stored.
    assert!(summaries.delete("sum-1").expect("delete summary"));
    assert!(index
        .list_for_prompt(10, Some("summary"), &scope)
        .expect("list candidates after summary delete")
        .is_empty());
    assert_eq!(index.count().unwrap(), 1);
    assert!(index
        .delete("summary:sum-1")
        .expect("delete orphan index row"));
    assert_eq!(index.count().unwrap(), 0);
}

// ---------------------------------------------------------------------------
// MemoryEmbeddingRepo standalone semantics
// ---------------------------------------------------------------------------

#[test]
fn memory_embedding_upsert_delete_and_scope_gate() {
    let (_dir, db) = db_in_tmp("index-repo");
    let journal = JournalRepo::new(db.clone());
    let index = MemoryEmbeddingRepo::new(db.clone());

    // An index row with no live source cannot qualify for prompt retrieval.
    index
        .upsert(&MemoryEmbeddingRecord {
            id: "orphan".to_string(),
            kind: "journal".to_string(),
            content: "no source".to_string(),
            vector: vec![1.0],
            created_at: 1,
        })
        .expect("upsert orphan index row");
    assert_eq!(index.count().unwrap(), 1);
    assert!(index
        .list_for_prompt(10, Some("journal"), &SummaryScope::all())
        .expect("list orphan candidates")
        .is_empty());

    let journal_scope = journal_scope("char-a", "uni-1");
    let live = journal
        .append_scoped("note", "live journal text", None, &journal_scope)
        .expect("append live journal entry");
    // The journal write path already created an index row for `live`.
    assert_eq!(index.count().unwrap(), 2);

    // Upserting by the source id replaces the row (new text/vector) rather
    // than adding a duplicate.
    index
        .upsert(&MemoryEmbeddingRecord {
            id: live.clone(),
            kind: "journal".to_string(),
            content: "replaced text".to_string(),
            vector: vec![9.0, 8.0],
            created_at: 2,
        })
        .expect("upsert replaced index row");
    assert_eq!(index.count().unwrap(), 2);
    // The live journal row owns the text: an index row carrying different
    // text does not qualify until it is refreshed.
    let candidates = index
        .list_for_prompt(10, Some("journal"), &summary_scope("char-a", "uni-1"))
        .expect("list replaced candidates");
    assert!(candidates.is_empty());
    index
        .upsert(&MemoryEmbeddingRecord {
            id: live.clone(),
            kind: "journal".to_string(),
            content: "live journal text".to_string(),
            vector: vec![9.0, 8.0],
            created_at: 2,
        })
        .expect("upsert refreshed index row");
    let candidates = index
        .list_for_prompt(10, Some("journal"), &summary_scope("char-a", "uni-1"))
        .expect("list refreshed candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].id, live);
    assert_eq!(candidates[0].content, "live journal text");
    assert_eq!(candidates[0].vector, vec![9.0, 8.0]);

    // Stale content cannot qualify.
    let mut stale = MemoryEmbeddingRecord {
        id: live.clone(),
        kind: "journal".to_string(),
        content: "stale text".to_string(),
        vector: vec![0.0],
        created_at: 3,
    };
    index.upsert(&stale).expect("upsert stale index row");
    assert!(index
        .list_for_prompt(10, Some("journal"), &summary_scope("char-a", "uni-1"))
        .expect("list stale candidates")
        .is_empty());

    // Restoring the current text makes the row qualify again.
    stale.content = "live journal text".to_string();
    index.upsert(&stale).expect("upsert restored index row");
    let candidates = index
        .list_for_prompt(10, Some("journal"), &summary_scope("char-a", "uni-1"))
        .expect("list restored candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].id, live);
    assert_eq!(candidates[0].vector, vec![0.0]);

    // A scope that excludes the row's universe sees nothing.
    let other_scope = summary_scope("char-a", "uni-2");
    assert!(index
        .list_for_prompt(10, Some("journal"), &other_scope)
        .expect("list out-of-scope journal candidates")
        .is_empty());

    // Delete is idempotent and removes the row for good.
    assert!(index.delete(&live).expect("delete index row"));
    assert!(!index.delete(&live).expect("delete index row again"));
    assert_eq!(index.count().unwrap(), 1);
    assert_eq!(
        index
            .list_for_prompt(10, Some("journal"), &summary_scope("char-a", "uni-1"))
            .unwrap()
            .len(),
        0,
    );
}

// ---------------------------------------------------------------------------
// retag_universe across pillars
// ---------------------------------------------------------------------------

#[test]
fn retag_universe_moves_journal_summary_and_echo_rows_and_leaves_legacy_alone() {
    let (_dir, db) = db_in_tmp("retag");
    let journal = JournalRepo::new(db.clone());
    let summaries = SummaryRepo::new(db.clone());
    let chips = EchoChipRepo::new(db.clone());

    let scope_u1 = journal_scope("char-a", "uni-1");
    let scope_u2 = journal_scope("char-a", "uni-2");
    let j_u1 = journal
        .append_scoped("note", "move me journal", None, &scope_u1)
        .expect("append journal uni1");
    let j_legacy = journal
        .append("note", "legacy journal", None)
        .expect("append legacy journal");

    summaries
        .upsert(&summary_row(
            "sum-u1",
            "2026-03-04",
            "move me summary",
            Some("char-a"),
            Some("uni-1"),
            4000,
        ))
        .expect("insert summary uni1");
    summaries
        .insert(&summary_row(
            "sum-legacy",
            "2026-03-05",
            "legacy summary",
            None,
            None,
            4100,
        ))
        .expect("insert legacy summary");

    chips
        .insert_chip(&chip_row("chip-u1", "char-a", Some("uni-1"), "{}", 5000))
        .expect("insert chip uni1");
    chips
        .insert_chip(&chip_row("chip-legacy", "char-a", None, "{}", 5100))
        .expect("insert legacy chip");

    let moved = db
        .with_connection(|conn| retag_universe(conn, "uni-1", "uni-2"))
        .expect("retag uni-1 to uni-2");
    let RetaggedArtifacts {
        journal_entries,
        summaries: summary_rows,
        echo_chips,
    } = moved;
    assert_eq!(journal_entries, 1);
    assert_eq!(summary_rows, 1);
    assert_eq!(echo_chips, 1);

    // A re-run matches nothing and is a successful no-op; a no-op source is
    // also a no-op.
    assert_eq!(
        db.with_connection(|conn| retag_universe(conn, "uni-1", "uni-2"))
            .expect("retag again"),
        RetaggedArtifacts::default()
    );
    assert_eq!(
        db.with_connection(|conn| retag_universe(conn, "uni-2", "uni-2"))
            .expect("retag same universe"),
        RetaggedArtifacts::default()
    );

    // Journal: the retagged row moved and kept its content; the legacy row
    // stayed NULL-scoped.
    let rows_u2 = journal
        .search_scoped(&scope_u2, 10)
        .expect("search journal uni2 after retag");
    assert_eq!(rows_u2.len(), 1);
    assert_eq!(rows_u2[0].id, j_u1);
    assert_eq!(rows_u2[0].universe_id.as_deref(), Some("uni-2"));
    assert_eq!(rows_u2[0].content, "move me journal");
    let rows_u1 = journal
        .search_scoped(&scope_u1, 10)
        .expect("search journal uni1 after retag");
    assert!(rows_u1.is_empty());
    let all = journal
        .search_scoped(&JournalScope::all(), 10)
        .expect("search journal all after retag");
    assert_eq!(all.len(), 2);
    assert!(all
        .iter()
        .any(|e| e.id == j_legacy && e.universe_id.is_none()));

    // Summaries: the scoped row moved with the universe, the legacy row stayed
    // global and therefore remains visible under every scope.
    let s_rows_u2 = summaries
        .list_recent_scoped(10, &summary_scope("char-a", "uni-2"))
        .expect("list summary uni2 after retag");
    assert_eq!(s_rows_u2.len(), 2);
    assert!(s_rows_u2
        .iter()
        .any(|s| s.id == "sum-u1" && s.universe_id.as_deref() == Some("uni-2")));
    assert!(s_rows_u2
        .iter()
        .any(|s| s.id == "sum-legacy" && s.universe_id.is_none()));

    let s_rows_u1 = summaries
        .list_recent_scoped(10, &summary_scope("char-a", "uni-1"))
        .expect("list summary uni1 after retag");
    assert_eq!(s_rows_u1.len(), 1);
    assert_eq!(s_rows_u1[0].id, "sum-legacy");
    assert!(s_rows_u1[0].universe_id.is_none());

    // Echo chips: the scoped chip moved; the NULL-scoped chip stays visible
    // under the old universe scope because NULL is global.
    let c_rows_u2 = chips
        .list_by_character_scoped("char-a", Some("uni-2"))
        .expect("list chips uni2 after retag");
    assert_eq!(c_rows_u2.len(), 2);
    assert!(c_rows_u2.iter().any(|c| c.id == "chip-u1"));
    assert!(c_rows_u2.iter().any(|c| c.id == "chip-legacy"));

    let c_rows_u1 = chips
        .list_by_character_scoped("char-a", Some("uni-1"))
        .expect("list chips uni1 after retag");
    assert_eq!(c_rows_u1.len(), 1);
    assert_eq!(c_rows_u1[0].id, "chip-legacy");
    assert_eq!(chips.list_by_character("char-a").unwrap().len(), 2);
}

// ---------------------------------------------------------------------------
// Reopen durability across pillars
// ---------------------------------------------------------------------------

#[test]
fn reopen_preserves_journal_summary_echo_and_embedding_state() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("reopen.sqlite");
    let journal_scope = journal_scope("char-a", "uni-1");
    let summary_scope = summary_scope("char-a", "uni-1");
    let expected_summary = summary_row(
        "sum-durable",
        "2026-03-06",
        "durable summary",
        Some("char-a"),
        Some("uni-1"),
        6000,
    );
    let journal_id: String;

    {
        let db = Database::open(&path).expect("open db");
        let journal = JournalRepo::new(db.clone());
        let summaries = SummaryRepo::new(db.clone());
        let chips = EchoChipRepo::new(db.clone());
        let index = MemoryEmbeddingRepo::new(db.clone());

        journal_id = journal
            .append_scoped(
                "milestone",
                "durable journal entry",
                Some(&[1.5_f32, -2.5]),
                &journal_scope,
            )
            .expect("append durable journal entry");
        summaries
            .upsert(&expected_summary)
            .expect("insert durable summary");
        chips
            .insert_chip(&chip_row(
                "chip-durable",
                "char-a",
                Some("uni-1"),
                r#"{"mood":"calm"}"#,
                7000,
            ))
            .expect("insert durable chip");
        index
            .upsert(&MemoryEmbeddingRecord {
                id: "summary:sum-durable".to_string(),
                kind: "summary".to_string(),
                content: "durable summary".to_string(),
                vector: vec![0.125],
                created_at: 8000,
            })
            .expect("upsert durable summary embedding");
        assert_eq!(journal.count().unwrap(), 1);
        assert_eq!(summaries.count().unwrap(), 1);
    }

    // Reopen: every pillar must still read its own rows with the same values,
    // and the retrieval index must still connect to the live sources.
    let db = Database::open(&path).expect("reopen db");
    let journal = JournalRepo::new(db.clone());
    let summaries = SummaryRepo::new(db.clone());
    let chips = EchoChipRepo::new(db.clone());
    let index = MemoryEmbeddingRepo::new(db.clone());

    let entries = journal
        .search_scoped(&journal_scope, 10)
        .expect("search journal after reopen");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, journal_id);
    assert_eq!(entries[0].kind, "milestone");
    assert_eq!(entries[0].content, "durable journal entry");
    assert_eq!(entries[0].embedding, Some(vec![1.5, -2.5]));
    assert_eq!(entries[0].created_at, entries[0].updated_at);
    assert_eq!(entries[0].character_id.as_deref(), Some("char-a"));
    assert_eq!(entries[0].universe_id.as_deref(), Some("uni-1"));

    let summaries_after = summaries
        .list_recent_scoped(10, &summary_scope)
        .expect("list summaries after reopen");
    assert_eq!(summaries_after.len(), 1);
    assert_eq!(summaries_after[0], expected_summary);

    let chips_after = chips
        .list_by_character_scoped("char-a", Some("uni-1"))
        .expect("list chips after reopen");
    assert_eq!(chips_after.len(), 1);
    assert_eq!(chips_after[0].id, "chip-durable");
    assert_eq!(chips_after[0].chip_json, r#"{"mood":"calm"}"#);
    assert_eq!(chips_after[0].universe_id.as_deref(), Some("uni-1"));

    let summary_candidates = index
        .list_for_prompt(10, Some("summary"), &summary_scope)
        .expect("list summary candidates after reopen");
    assert_eq!(summary_candidates.len(), 1);
    assert_eq!(summary_candidates[0].id, "summary:sum-durable");
    assert_eq!(summary_candidates[0].vector, vec![0.125]);
    assert_eq!(summary_candidates[0].content, "durable summary");

    let journal_candidates = index
        .list_for_prompt(10, Some("journal"), &summary_scope)
        .expect("list journal candidates after reopen");
    assert_eq!(journal_candidates.len(), 1);
    assert_eq!(journal_candidates[0].id, journal_id);
    assert_eq!(journal_candidates[0].vector, vec![1.5, -2.5]);
    assert_eq!(index.count().unwrap(), 2);
}

// ---------------------------------------------------------------------------
// Validation and summary day pruning
// ---------------------------------------------------------------------------

#[test]
fn journal_rejects_unknown_kinds_and_blank_content_without_writing() {
    let (_dir, db) = db_in_tmp("journal-validation");
    let journal = JournalRepo::new(db.clone());
    let scope = journal_scope("char-a", "uni-1");

    for blank in ["", "   ", "\n\t ", " \r\n"] {
        let err = journal
            .append("note", blank, None)
            .expect_err("blank content must be rejected");
        assert!(!err.to_string().is_empty());
    }
    for kind in ["", "journal", "Note", "summary\n", "note "] {
        let err = journal
            .append(kind, "content", None)
            .expect_err("invalid kind must be rejected");
        assert!(!err.to_string().is_empty());
    }
    assert_eq!(journal.count().unwrap(), 0);
    assert_eq!(index_count(&db), 0);

    // Whitespace padding is not trimmed: the content is stored verbatim.
    let id = journal
        .append_scoped("note", "  padded  ", None, &scope)
        .expect("append padded content");
    let rows = journal.search_scoped(&scope, 10).expect("search padded");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].content, "  padded  ");
    assert_eq!(index_count(&db), 1);
}

fn index_count(db: &Database) -> u64 {
    MemoryEmbeddingRepo::new(db.clone())
        .count()
        .expect("count index rows")
}

#[test]
fn summary_prune_keeps_newest_days_and_list_by_day_is_oldest_first() {
    let (_dir, db) = db_in_tmp("summary-prune");
    let summaries = SummaryRepo::new(db.clone());

    let make = |id: &str, day: &str, created_at: i64| {
        summary_row(
            id,
            day,
            &format!("content of {id}"),
            Some("char-a"),
            Some("uni-1"),
            created_at,
        )
    };
    summaries
        .upsert(&make("sum-1", "2026-01-01", 1000))
        .expect("insert sum-1");
    summaries
        .upsert(&make("sum-2", "2026-01-02", 2000))
        .expect("insert sum-2");
    summaries
        .upsert(&make("sum-3", "2026-01-03", 3000))
        .expect("insert sum-3");
    // A second summary on the newest day, inserted later.
    summaries
        .upsert(&make("sum-4", "2026-01-03", 3500))
        .expect("insert sum-4");

    let day3 = summaries
        .list_by_day("2026-01-03")
        .expect("list newest day");
    assert_eq!(
        day3.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["sum-3", "sum-4"]
    );
    let day1 = summaries
        .list_by_day("2026-01-01")
        .expect("list oldest day");
    assert_eq!(day1.len(), 1);
    assert_eq!(day1[0].id, "sum-1");

    // list_recent orders newest day first, then newest created_at.
    let recent = summaries.list_recent(10).expect("list recent");
    assert_eq!(
        recent.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["sum-4", "sum-3", "sum-2", "sum-1"]
    );
    // A smaller limit is respected without changing the ordering.
    let recent_limited = summaries.list_recent(2).expect("list recent limit 2");
    assert_eq!(
        recent_limited
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>(),
        vec!["sum-4", "sum-3"]
    );

    // Pruning keeps the newest two distinct days (01-02 and 01-03) and
    // deletes only the older day's row.
    assert_eq!(summaries.prune_over_days(2).expect("prune to 2 days"), 1);
    assert_eq!(summaries.count().unwrap(), 3);
    assert!(summaries
        .list_by_day("2026-01-01")
        .expect("list day 1 after prune")
        .is_empty());
    assert_eq!(summaries.list_by_day("2026-01-02").unwrap().len(), 1);
    assert_eq!(summaries.list_by_day("2026-01-03").unwrap().len(), 2);
    assert_eq!(summaries.list_recent(10).unwrap().len(), 3);

    // Pruning to zero days removes everything.
    assert_eq!(summaries.prune_over_days(0).expect("prune all"), 3);
    assert_eq!(summaries.count().unwrap(), 0);
    assert!(summaries
        .list_recent(10)
        .expect("list recent after prune all")
        .is_empty());
}
