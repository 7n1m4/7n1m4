use anima_store::{Database, JournalRepo, JournalScope, StoredJournalEntry};
use tempfile::tempdir;

#[test]
fn scoped_insert_search_filtered_and_unfiltered() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("scoped.sqlite");
    let db = Database::open(&path).expect("open db");
    let repo = JournalRepo::new(db);

    let scope = JournalScope {
        character_id: Some("char-1".to_string()),
        universe_id: Some("uni-1".to_string()),
    };
    let id = repo
        .append_scoped("note", "scoped hello", None, &scope)
        .expect("append scoped");

    // Unfiltered scope returns the row.
    let unfiltered = repo
        .search_scoped(&JournalScope::all(), 10)
        .expect("search all");
    assert_eq!(unfiltered.len(), 1);
    assert_eq!(unfiltered[0].id, id);
    assert_eq!(unfiltered[0].character_id.as_deref(), Some("char-1"));
    assert_eq!(unfiltered[0].universe_id.as_deref(), Some("uni-1"));

    // Filtered scope returns the row.
    let filtered = repo.search_scoped(&scope, 10).expect("search filtered");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, id);

    // Non-matching filter returns nothing.
    let other = JournalScope {
        character_id: Some("char-2".to_string()),
        universe_id: Some("uni-1".to_string()),
    };
    let none = repo.search_scoped(&other, 10).expect("search other");
    assert!(none.is_empty());
}

#[test]
fn legacy_null_rows_returned_by_unfiltered_search() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("legacy.sqlite");
    let db = Database::open(&path).expect("open db");
    let repo = JournalRepo::new(db);
    // append (unscoped) => NULL scope columns
    let id = repo.append("note", "legacy row", None).expect("append");
    let rows = repo
        .search_scoped(&JournalScope::all(), 10)
        .expect("search all");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert!(rows[0].character_id.is_none());
    assert!(rows[0].universe_id.is_none());

    // Filtered search excludes legacy NULL rows.
    let scope = JournalScope {
        character_id: Some("char-1".to_string()),
        universe_id: None,
    };
    let filtered = repo.search_scoped(&scope, 10).expect("search filtered");
    assert!(filtered.is_empty());
}

#[test]
fn legacy_and_scoped_filters_apply_before_limit() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("limit-order.sqlite");
    let db = Database::open(&path).expect("open db");
    let repo = JournalRepo::new(db);

    let legacy_id = repo.append("note", "legacy row", None).expect("append legacy");
    let scope_a = JournalScope {
        character_id: Some("char-1".to_string()),
        universe_id: Some("uni-1".to_string()),
    };
    let scope_b = JournalScope {
        character_id: Some("char-2".to_string()),
        universe_id: Some("uni-1".to_string()),
    };
    let id_a = repo
        .append_scoped("note", "row a", None, &scope_a)
        .expect("append a");
    let id_b = repo
        .append_scoped("note", "row b", None, &scope_b)
        .expect("append b");

    // Unfiltered, limit 1 takes the newest row (B). A limit-then-filter
    // implementation would then test only B against scope A and return
    // nothing; filtering first must instead surface A.
    let unfiltered = repo
        .search_scoped(&JournalScope::all(), 1)
        .expect("search all limit 1");
    assert_eq!(unfiltered.len(), 1);
    assert_eq!(unfiltered[0].id, id_b);

    let filtered_a = repo.search_scoped(&scope_a, 1).expect("search a limit 1");
    assert_eq!(filtered_a.len(), 1);
    assert_eq!(filtered_a[0].id, id_a);

    // Legacy NULL row is excluded by the Some filter, included unfiltered.
    assert_ne!(legacy_id, id_a);
    let all = repo
        .search_scoped(&JournalScope::all(), 10)
        .expect("search all");
    assert_eq!(all.len(), 3);
    assert!(all.iter().any(|row| row.id == legacy_id));
    assert!(filtered_a.iter().all(|row| row.id == id_a));
}

#[test]
fn migration_preserves_rows_with_none_scopes() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("migrate.sqlite");
    {
        let db = Database::open(&path).expect("open db");
        // Simulate a pre-v8 database: old table shape without scope columns.
        db.with_connection(|c| {
            c.execute_batch(
                "drop table if exists journal_entries;
                 create table journal_entries (
                    id text primary key,
                    kind text not null default 'note',
                    content text not null,
                    embedding text,
                    created_at integer not null,
                    updated_at integer not null
                 );
                 insert into journal_entries (id, kind, content, embedding, created_at, updated_at)
                 values ('legacy-id', 'note', 'preserved', null, 1, 1);
                 pragma user_version = 7;",
            )?;
            Ok(())
        })
        .expect("seed legacy");
    }
    let db = Database::open(&path).expect("reopen and migrate");
    let version: i32 = db
        .with_connection(|c| Ok(c.query_row("PRAGMA user_version", [], |row| row.get(0))?))
        .expect("read user_version");
    assert_eq!(version, 13);
    let repo = JournalRepo::new(db);
    let rows = repo
        .search_scoped(&JournalScope::all(), 10)
        .expect("search");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "legacy-id");
    assert_eq!(rows[0].content, "preserved");
    assert!(rows[0].character_id.is_none());
    assert!(rows[0].universe_id.is_none());
}

#[test]
fn stored_journal_entry_constructible() {
    let _ = StoredJournalEntry {
        id: "x".to_string(),
        kind: "note".to_string(),
        content: "c".to_string(),
        embedding: None,
        created_at: 1,
        updated_at: 1,
        character_id: None,
        universe_id: None,
    };
}
