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

    let legacy_id = repo
        .append("note", "legacy row", None)
        .expect("append legacy");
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
    // SCHEMA_VERSION is 15 (v15: composite providers primary key (id, instance_id)).
    assert_eq!(version, 15);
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
fn same_character_two_universes_isolated_after_reopen() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("reopen-scope.sqlite");
    let scope_u1 = JournalScope {
        character_id: Some("char-1".to_string()),
        universe_id: Some("uni-1".to_string()),
    };
    let scope_u2 = JournalScope {
        character_id: Some("char-1".to_string()),
        universe_id: Some("uni-2".to_string()),
    };
    let (id_u1, id_u2) = {
        let db = Database::open(&path).expect("open db");
        let repo = JournalRepo::new(db);
        let id_u1 = repo
            .append_scoped("note", "uni1 entry", None, &scope_u1)
            .expect("append uni1");
        let id_u2 = repo
            .append_scoped("note", "uni2 entry", None, &scope_u2)
            .expect("append uni2");
        (id_u1, id_u2)
    };
    let db = Database::open(&path).expect("reopen db");
    let repo = JournalRepo::new(db);
    let rows_u1 = repo.search_scoped(&scope_u1, 10).expect("search uni1");
    assert_eq!(rows_u1.len(), 1);
    assert_eq!(rows_u1[0].id, id_u1);
    assert_eq!(rows_u1[0].universe_id.as_deref(), Some("uni-1"));
    assert_eq!(rows_u1[0].character_id.as_deref(), Some("char-1"));
    let rows_u2 = repo.search_scoped(&scope_u2, 10).expect("search uni2");
    assert_eq!(rows_u2.len(), 1);
    assert_eq!(rows_u2[0].id, id_u2);
    assert_eq!(rows_u2[0].universe_id.as_deref(), Some("uni-2"));
    assert_eq!(rows_u2[0].character_id.as_deref(), Some("char-1"));
}

#[test]
fn delete_one_universe_entry_stays_absent_after_reopen() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("delete-reopen-scope.sqlite");
    let scope_u1 = JournalScope {
        character_id: Some("char-1".to_string()),
        universe_id: Some("uni-1".to_string()),
    };
    let scope_u2 = JournalScope {
        character_id: Some("char-1".to_string()),
        universe_id: Some("uni-2".to_string()),
    };
    let (id_u1, id_u2) = {
        let db = Database::open(&path).expect("open db");
        let repo = JournalRepo::new(db);
        let id_u1 = repo
            .append_scoped("note", "matching searchable text", None, &scope_u1)
            .expect("append uni1");
        let id_u2 = repo
            .append_scoped("note", "matching searchable text", None, &scope_u2)
            .expect("append uni2");
        assert!(repo.delete(&id_u1).expect("delete uni1"));
        (id_u1, id_u2)
    };
    let db = Database::open(&path).expect("reopen db");
    let repo = JournalRepo::new(db);
    assert!(!repo.delete(&id_u1).expect("repeated delete uni1"));
    let rows_u1 = repo.search_scoped(&scope_u1, 10).expect("search uni1");
    assert!(rows_u1.is_empty());
    let rows_u2 = repo.search_scoped(&scope_u2, 10).expect("search uni2");
    assert_eq!(rows_u2.len(), 1);
    assert_eq!(rows_u2[0].id, id_u2);
    assert_eq!(rows_u2[0].content, "matching searchable text");
    assert_eq!(rows_u2[0].character_id.as_deref(), Some("char-1"));
    assert_eq!(rows_u2[0].universe_id.as_deref(), Some("uni-2"));
    let rows_all = repo
        .search_scoped(&JournalScope::all(), 10)
        .expect("search all");
    assert_eq!(rows_all.len(), 1);
    assert_eq!(rows_all[0].id, id_u2);
    assert_eq!(rows_all[0].content, "matching searchable text");
    assert_eq!(rows_all[0].character_id.as_deref(), Some("char-1"));
    assert_eq!(rows_all[0].universe_id.as_deref(), Some("uni-2"));
}

#[test]
fn stored_journal_entry_constructible() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("partial-reopen.sqlite");
    let global = JournalScope::all();
    let character = JournalScope {
        character_id: Some("shared".to_string()),
        universe_id: None,
    };
    let universe = JournalScope {
        character_id: None,
        universe_id: Some("shared".to_string()),
    };
    let both = JournalScope {
        character_id: Some("shared".to_string()),
        universe_id: Some("shared".to_string()),
    };
    let inputs = [
        (&global, "c"),
        (&character, "  character note\n"),
        (&universe, "\nuniverse note  "),
    ];
    let (ids, before) = {
        let repo = JournalRepo::new(Database::open(&path).expect("open db"));
        let ids = inputs.map(|(scope, content)| {
            repo.append_scoped("note", content, None, scope)
                .expect("append note")
        });
        let rows = repo.list_recent(10).expect("read persisted notes");
        (ids, rows)
    };
    assert_eq!(before.len(), inputs.len());

    let repo = JournalRepo::new(Database::open(&path).expect("reopen db"));
    let all = repo.search_scoped(&global, 10).expect("search all");
    assert_eq!(all.len(), inputs.len());
    for ((scope, content), id) in inputs.into_iter().zip(ids) {
        let original: &StoredJournalEntry = before
            .iter()
            .find(|row| row.id == id)
            .expect("persisted note by generated id");
        assert_eq!(original.kind, "note");
        assert_eq!(original.content, content);
        assert_eq!(original.character_id, scope.character_id);
        assert_eq!(original.universe_id, scope.universe_id);
        assert_eq!(original.updated_at, original.created_at);
        assert!(original.embedding.is_none());
        assert!(
            all.contains(original),
            "note {id} changed or missing after reopen"
        );
        if scope != &global {
            let filtered = repo.search_scoped(scope, 10).expect("search partial scope");
            assert_eq!(filtered.as_slice(), std::slice::from_ref(original));
        }
    }
    assert!(repo
        .search_scoped(&both, 10)
        .expect("search pair")
        .is_empty());
}

#[test]
fn journal_partial_scopes_match_independently() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("partial-scopes.sqlite");
    let db = Database::open(&path).expect("open db");
    let repo = JournalRepo::new(db);

    let scope_a_u = JournalScope {
        character_id: Some("A".to_string()),
        universe_id: Some("U".to_string()),
    };
    let scope_b_u = JournalScope {
        character_id: Some("B".to_string()),
        universe_id: Some("U".to_string()),
    };
    let scope_a_v = JournalScope {
        character_id: Some("A".to_string()),
        universe_id: Some("V".to_string()),
    };
    let scope_none_u = JournalScope {
        character_id: None,
        universe_id: Some("U".to_string()),
    };
    let scope_a_none = JournalScope {
        character_id: Some("A".to_string()),
        universe_id: None,
    };
    let scope_none_none = JournalScope {
        character_id: None,
        universe_id: None,
    };

    let id1 = repo
        .append_scoped("note", "note 1", None, &scope_a_u)
        .expect("append 1");
    let id2 = repo
        .append_scoped("note", "note 2", None, &scope_b_u)
        .expect("append 2");
    let id3 = repo
        .append_scoped("note", "note 3", None, &scope_a_v)
        .expect("append 3");
    let id4 = repo
        .append_scoped("note", "note 4", None, &scope_none_u)
        .expect("append 4");
    let id5 = repo
        .append_scoped("note", "note 5", None, &scope_a_none)
        .expect("append 5");
    let id6 = repo
        .append_scoped("note", "note 6", None, &scope_none_none)
        .expect("append 6");

    let ids_of = |rows: &[StoredJournalEntry]| {
        rows.iter()
            .map(|row| row.id.clone())
            .collect::<std::collections::BTreeSet<_>>()
    };

    let scope_universe_u = JournalScope {
        character_id: None,
        universe_id: Some("U".to_string()),
    };
    let rows_u = repo
        .search_scoped(&scope_universe_u, 10)
        .expect("search universe U");
    assert_eq!(
        ids_of(&rows_u),
        std::collections::BTreeSet::from([id1.clone(), id2.clone(), id4.clone()])
    );

    let scope_character_a = JournalScope {
        character_id: Some("A".to_string()),
        universe_id: None,
    };
    let rows_a = repo
        .search_scoped(&scope_character_a, 10)
        .expect("search character A");
    assert_eq!(
        ids_of(&rows_a),
        std::collections::BTreeSet::from([id1.clone(), id3.clone(), id5.clone()])
    );

    let rows_both = repo
        .search_scoped(&scope_a_u, 10)
        .expect("search character A and universe U");
    assert_eq!(
        ids_of(&rows_both),
        std::collections::BTreeSet::from([id1.clone()])
    );

    // id6 (none, none) matches no partial or paired filter above.
    assert!(!ids_of(&rows_u).contains(&id6));
    assert!(!ids_of(&rows_a).contains(&id6));
    assert!(!ids_of(&rows_both).contains(&id6));
}
