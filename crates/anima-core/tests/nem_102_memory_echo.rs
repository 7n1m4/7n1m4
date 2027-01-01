// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the public API of
//! `anima_core::memory::{EchoChip, EchoService}`. Uses only exported items and
//! isolated temp dirs under the system temp dir.

use anima_core::memory::{EchoChip, EchoService};
use anima_store::Database;
use tempfile::Builder;

fn new_db(label: &str) -> (tempfile::TempDir, Database) {
    let dir = Builder::new()
        .prefix(label)
        .tempdir()
        .expect("failed to create isolated temp dir");
    let db = Database::open(&dir.path().join("echo.sqlite")).expect("open db");
    (dir, db)
}

fn chip(id: &str, character_id: &str, chip_json: &str, universe_id: Option<&str>) -> EchoChip {
    EchoChip {
        id: id.into(),
        character_id: character_id.into(),
        chip_json: chip_json.into(),
        universe_id: universe_id.map(Into::into),
        created_at: 0,
    }
}

#[test]
fn chip_json_is_opaque_round_trips_verbatim() {
    let (_dir, db) = new_db("nem102-opaque");
    let svc = EchoService::new(db);

    let cases = [
        chip("empty", "char1", "", None),
        chip("ws", "char1", "   \t\n  ", None),
        chip("not-json", "char1", "{not valid json", None),
        chip("plain-text", "char1", "just a string payload", None),
        chip(
            "unicode",
            "char1",
            "{\"note\":\"héllo ✦ 日本語 \u{1F600}\"}",
            Some("uni"),
        ),
        chip("long", "char1", &"x".repeat(4096), None),
        EchoChip {
            id: "timestamped".into(),
            character_id: "char1".into(),
            chip_json: "{\"t\":1}".into(),
            universe_id: None,
            created_at: 1_700_000_000_000_i64,
        },
    ];

    for c in &cases {
        svc.upsert(c).unwrap();
    }

    for c in &cases {
        let listed = svc.list(&c.character_id).unwrap();
        let got = listed.iter().find(|x| x.id == c.id).unwrap();
        // chip_json is opaque: it round-trips verbatim regardless of content.
        assert_eq!(
            got.chip_json, c.chip_json,
            "chip_json must be opaque: {}",
            c.id
        );
        // Non-created_at fields round-trip verbatim.
        assert_eq!(got.id, c.id);
        assert_eq!(got.character_id, c.character_id);
        assert_eq!(got.universe_id, c.universe_id);
        // created_at: 0 asks the store to stamp it on write; positive input
        // is preserved verbatim.
        if c.created_at > 0 {
            assert_eq!(got.created_at, c.created_at);
        } else {
            assert!(got.created_at > 0);
        }
    }
}

#[test]
fn upsert_list_delete_lifecycle() {
    let (_dir, db) = new_db("nem102-lifecycle");
    let svc = EchoService::new(db);

    let c = chip("c1", "char1", "{\"v\":1}", Some("uni-1"));
    svc.upsert(&c).unwrap();

    let list = svc.list("char1").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].chip_json, "{\"v\":1}");

    // Upsert replaces every field in place.
    let replaced = EchoChip {
        id: "c1".into(),
        character_id: "char1".into(),
        chip_json: "{\"v\":99}".into(),
        universe_id: Some("uni-2".into()),
        created_at: 7,
    };
    svc.upsert(&replaced).unwrap();
    let list = svc.list("char1").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0], replaced);

    // Delete returns true when a row was removed.
    assert!(svc.delete("c1").unwrap());
    assert!(svc.list("char1").unwrap().is_empty());

    // Repeated delete of a gone id returns false.
    assert!(!svc.delete("c1").unwrap());
    assert!(!svc.delete("absent").unwrap());
}

#[test]
fn character_scope_isolation() {
    let (_dir, db) = new_db("nem102-scope");
    let svc = EchoService::new(db);

    svc.upsert(&chip("a", "char1", "{\"v\":1}", None)).unwrap();
    svc.upsert(&chip("b", "char2", "{\"v\":2}", None)).unwrap();
    svc.upsert(&chip("c", "char10", "{\"v\":3}", None)).unwrap();
    svc.upsert(&chip("d", "Char1", "{\"v\":4}", None)).unwrap();

    let exact = svc.list("char1").unwrap();
    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0].id, "a");

    // No prefix, substring, or case-insensitive leakage.
    assert!(svc.list("char").unwrap().is_empty());
    assert!(svc.list("CHAR1").unwrap().is_empty());
    assert!(svc.list("char1 ").unwrap().is_empty());
    assert_eq!(svc.list("char2").unwrap()[0].id, "b");
    assert_eq!(svc.list("char10").unwrap()[0].id, "c");
    assert_eq!(svc.list("Char1").unwrap()[0].id, "d");

    // Empty character id lists nothing.
    assert!(svc.list("").unwrap().is_empty());
    assert!(svc.list("never-inserted").unwrap().is_empty());
}

#[test]
fn universe_id_scope_values_are_distinct() {
    let (_dir, db) = new_db("nem102-universe");
    let svc = EchoService::new(db);

    svc.upsert(&chip("none", "char1", "{}", None)).unwrap();
    svc.upsert(&chip("empty", "char1", "{}", Some(""))).unwrap();
    svc.upsert(&chip("some", "char1", "{}", Some("u1")))
        .unwrap();

    let list = svc.list("char1").unwrap();
    assert_eq!(list.len(), 3);

    let by_id = |id: &str| {
        list.iter()
            .find(|c| c.id == id)
            .unwrap()
            .universe_id
            .clone()
    };
    assert_eq!(by_id("none"), None);
    assert_eq!(by_id("empty"), Some(String::new()));
    assert_eq!(by_id("some"), Some("u1".into()));
}

#[test]
fn created_at_zero_is_stamped_positive_explicit_preserved() {
    let (_dir, db) = new_db("nem102-ts");
    let svc = EchoService::new(db);

    svc.upsert(&chip("zero", "char1", "{}", None)).unwrap();
    let neg = EchoChip {
        id: "neg".into(),
        character_id: "char1".into(),
        chip_json: "{}".into(),
        universe_id: None,
        created_at: -5,
    };
    svc.upsert(&neg).unwrap();
    // Negative created_at is passed through as stored; the store stamps
    // non-positive values on write, so both read back positive.
    let list = svc.list("char1").unwrap();
    assert_eq!(list.len(), 2);
    assert!(
        list.iter().all(|c| c.created_at > 0),
        "non-positive created_at must be stamped positive: {list:?}"
    );

    // Explicit positive timestamps are preserved verbatim.
    let explicit = EchoChip {
        id: "pos".into(),
        character_id: "char1".into(),
        chip_json: "{}".into(),
        universe_id: None,
        created_at: 1_700_000_000_000_i64,
    };
    svc.upsert(&explicit).unwrap();
    assert_eq!(
        svc.list("char1")
            .unwrap()
            .iter()
            .find(|c| c.id == "pos")
            .unwrap()
            .created_at,
        1_700_000_000_000_i64
    );
}

#[test]
fn chips_survive_reopen_across_distinct_universe_scopes() {
    let (dir, db) = new_db("nem102-reopen");
    {
        let svc = EchoService::new(db);
        svc.upsert(&chip("c1", "char1", "{\"v\":1}", Some("uni-1")))
            .unwrap();
        svc.upsert(&chip("c2", "char1", "{\"v\":2}", Some("uni-2")))
            .unwrap();
        svc.upsert(&chip("c3", "char2", "{\"v\":3}", None)).unwrap();
    }
    // Reopen the same database through a fresh service handle.
    let db = Database::open(&dir.path().join("echo.sqlite")).expect("reopen db");
    let svc = EchoService::new(db);

    let mut list = svc.list("char1").unwrap();
    list.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].chip_json, "{\"v\":1}");
    assert_eq!(list[0].universe_id.as_deref(), Some("uni-1"));
    assert_eq!(list[1].chip_json, "{\"v\":2}");
    assert_eq!(list[1].universe_id.as_deref(), Some("uni-2"));

    let b = svc.list("char2").unwrap();
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].chip_json, "{\"v\":3}");
    assert_eq!(b[0].universe_id, None);
}
