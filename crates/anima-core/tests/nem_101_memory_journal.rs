// Integration tests for `crates/anima-core/src/memory/journal.rs`.
// Exercises only the public exports: `JournalKind`, `TextJournalService`,
// plus `JournalScope`/`StoredJournalEntry`/`Database` from `anima-store`.

use anima_core::memory::{JournalKind, TextJournalService};
use anima_store::{Database, JournalScope, StoredJournalEntry};
use tempfile::tempdir;

fn journal() -> (tempfile::TempDir, TextJournalService) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join("journal.sqlite")).expect("open db");
    (dir, TextJournalService::new(db))
}

#[test]
fn journal_kind_wire_values_cover_whitelist() {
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
}

#[test]
fn scoped_append_stores_character_and_universe_scope() {
    let (_dir, service) = journal();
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

    service
        .append_scoped(JournalKind::Note, "global", &JournalScope::all())
        .unwrap();
    service
        .append_scoped(JournalKind::Dream, "char", &char_only)
        .unwrap();
    service
        .append_scoped(JournalKind::Milestone, "universe", &universe_only)
        .unwrap();
    service
        .append_scoped(JournalKind::Summary, "both", &both)
        .unwrap();
    service
        .append_scoped(JournalKind::Note, "empty-char", &empty_char)
        .unwrap();

    let all = service.list_between(0, i64::MAX, 10).unwrap();
    assert_eq!(all.len(), 5);

    let by_content = |content: &str| -> &StoredJournalEntry {
        all.iter()
            .find(|e| e.content == content)
            .expect("entry present")
    };

    let g = by_content("global");
    // Legacy/global rows carry NULL scope columns.
    assert_eq!(g.character_id, None);
    assert_eq!(g.universe_id, None);

    let c = by_content("char");
    assert_eq!(c.character_id.as_deref(), Some("char-x"));
    assert_eq!(c.universe_id, None);

    let u = by_content("universe");
    assert_eq!(u.character_id, None);
    assert_eq!(u.universe_id.as_deref(), Some("uni-x"));

    let b = by_content("both");
    assert_eq!(b.character_id.as_deref(), Some("char-x"));
    assert_eq!(b.universe_id.as_deref(), Some("uni-x"));

    // Some("") is stored verbatim and stays distinct from None.
    let e = by_content("empty-char");
    assert_eq!(e.character_id, Some(String::new()));
    assert_eq!(e.universe_id, None);
}

#[test]
fn empty_and_whitespace_content_rejected_on_all_entry_points() {
    let (_dir, service) = journal();
    let scoped = JournalScope {
        character_id: Some("char-x".to_string()),
        universe_id: None,
    };

    assert!(service.append(JournalKind::Note, "").is_err());
    assert!(service.append(JournalKind::Note, "   ").is_err());
    assert!(service.append(JournalKind::Note, "\t\n").is_err());
    assert!(service
        .append_scoped(JournalKind::Dream, "", &scoped)
        .is_err());
    assert!(service
        .append_scoped(JournalKind::Milestone, "  ", &scoped)
        .is_err());
    assert!(service
        .append_with_embedding_scoped(JournalKind::Summary, "", vec![1.0], &JournalScope::all())
        .is_err());
    assert!(service
        .append_with_embedding_scoped(JournalKind::Note, "\n", vec![], &scoped)
        .is_err());

    // Rejected appends must not move the count.
    assert_eq!(service.count().unwrap(), 0);
}

#[test]
fn embedding_round_trip_empty_vec_distinct_from_none() {
    let (_dir, service) = journal();
    let empty_id = service
        .append_with_embedding_scoped(JournalKind::Note, "empty vec", vec![], &JournalScope::all())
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
fn list_recent_and_list_between_are_ordered_and_limited() {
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
    assert!(service.list_between(0, i64::MAX, 0).unwrap().is_empty());

    // Newest first.
    let recent: Vec<String> = service
        .list_recent(2)
        .unwrap()
        .into_iter()
        .map(|e| e.content)
        .collect();
    assert_eq!(recent, vec!["note 4", "note 3"]);
    assert!(service.list_recent(0).unwrap().is_empty());
    assert_eq!(service.list_recent(usize::MAX).unwrap().len(), 5);
}

#[test]
fn count_tracks_successful_appends_only() {
    let (_dir, service) = journal();
    assert_eq!(service.count().unwrap(), 0);

    service.append(JournalKind::Note, "one").unwrap();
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
