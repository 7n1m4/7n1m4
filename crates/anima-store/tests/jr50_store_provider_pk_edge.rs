// SPDX-License-Identifier: MIT
//! Edge-case tests for the provider composite primary key `(id, instance_id)`.

use std::path::Path;

use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider};
use serde_json::json;

fn mem_db() -> Database {
    Database::open(Path::new(":memory:")).expect("open in-memory db")
}

fn provider(id: &str, instance_id: &str, label: &str, updated_at: i64) -> StoredProvider {
    StoredProvider {
        id: id.to_string(),
        kind: ProviderKind::OpenAiCompatible,
        config: json!({"base_url": "https://example.local/v1", "api_key": "sk-test"}),
        enabled: true,
        updated_at,
        instance_id: instance_id.to_string(),
        label: label.to_string(),
        is_primary: false,
    }
}

#[test]
fn opening_fresh_in_memory_store_applies_all_migrations() {
    let db = mem_db();
    let version: i32 = db
        .with_connection(|conn| {
            conn.query_row("PRAGMA user_version", [], |row| row.get(0))
                .map_err(Into::into)
        })
        .expect("read user_version");
    assert_eq!(version, 15, "expected all v1..v15 migrations to apply");
}

#[test]
fn saving_two_instances_same_id_different_instance_id_stores_both() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("providers.sqlite");
    {
        let repo = ProviderRepo::new(Database::open(&path).unwrap());
        repo.upsert(&provider("prov-a", "inst-1", "alpha", 1000))
            .unwrap();
        repo.upsert(&provider("prov-a", "inst-2", "beta", 1001))
            .unwrap();

        let all = repo.list().unwrap();
        assert_eq!(all.len(), 2, "expected both composite-PK rows to coexist");
        let inst1 = repo.get_instance("prov-a", "inst-1").unwrap().unwrap();
        let inst2 = repo.get_instance("prov-a", "inst-2").unwrap().unwrap();
        assert_eq!(inst1.label, "alpha");
        assert_eq!(inst2.label, "beta");

        repo.upsert(&provider("prov-b", "inst-1", "gamma", 1002))
            .unwrap();
    }

    let repo = ProviderRepo::new(Database::open(&path).expect("reopen provider store"));
    let expected = [
        ("prov-a", "inst-1", "alpha", 1000),
        ("prov-a", "inst-2", "beta", 1001),
        ("prov-b", "inst-1", "gamma", 1002),
    ];
    let all = repo.list().unwrap();
    assert_eq!(all.len(), expected.len());
    for (id, instance_id, label, updated_at) in expected {
        let row = repo.get_instance(id, instance_id).unwrap().unwrap();
        assert_eq!(row.id, id);
        assert_eq!(row.instance_id, instance_id);
        assert_eq!(row.label, label);
        assert_eq!(row.updated_at, updated_at);
        assert!(
            all.iter().any(|listed| listed.id == id
                && listed.instance_id == instance_id
                && listed.label == label),
            "missing {id}/{instance_id} with label {label}"
        );
    }
    assert!(repo.get_instance("prov-b", "inst-2").unwrap().is_none());
}

#[test]
fn updating_one_instance_leaves_sibling_untouched() {
    let db = mem_db();
    let repo = ProviderRepo::new(db.clone());

    repo.upsert(&provider("prov-a", "inst-1", "alpha", 1000)).unwrap();
    repo.upsert(&provider("prov-a", "inst-2", "beta", 1001)).unwrap();

    let mut updated = repo.get_instance("prov-a", "inst-1").unwrap().unwrap();
    updated.label = "alpha-prime".to_string();
    repo.upsert(&updated).unwrap();

    let inst1 = repo.get_instance("prov-a", "inst-1").unwrap().unwrap();
    assert_eq!(inst1.label, "alpha-prime");

    let inst2 = repo.get_instance("prov-a", "inst-2").unwrap().unwrap();
    assert_eq!(inst2.label, "beta", "sibling instance must be untouched");
}

#[test]
fn deleting_one_instance_deletes_only_that_instance() {
    let db = mem_db();
    let repo = ProviderRepo::new(db.clone());

    repo.upsert(&provider("prov-a", "inst-1", "alpha", 1000)).unwrap();
    repo.upsert(&provider("prov-a", "inst-2", "beta", 1001)).unwrap();

    let deleted = repo.delete_instance("prov-a", "inst-1").unwrap();
    assert!(deleted, "delete_instance should report true for an existing row");

    assert!(repo.get_instance("prov-a", "inst-1").unwrap().is_none());

    let inst2 = repo.get_instance("prov-a", "inst-2").unwrap().unwrap();
    assert_eq!(inst2.label, "beta", "sibling instance must survive");

    let all = repo.list().unwrap();
    assert_eq!(all.len(), 1);
}

#[test]
fn extra_json_account_metadata_round_trips_losslessly() {
    let db = mem_db();
    let repo = ProviderRepo::new(db.clone());

    let config = json!({
        "base_url": "https://example.local/v1",
        "api_key": "sk-test",
        "extra": {
            "account_id": "acct_123",
            "metadata": {"region": "us-east", "tier": "pro"}
        },
        "array": [1, 2, 3]
    });
    let mut p = provider("prov-a", "inst-1", "alpha", 1000);
    p.config = config.clone();

    repo.upsert(&p).unwrap();

    let loaded = repo.get_instance("prov-a", "inst-1").unwrap().unwrap();
    assert_eq!(
        loaded.config, config,
        "extra JSON metadata must round-trip losslessly"
    );
}

#[test]
fn listing_providers_returns_both_instances_deterministically() {
    let db = mem_db();
    let repo = ProviderRepo::new(db.clone());

    repo.upsert(&provider("prov-a", "inst-1", "alpha", 1000)).unwrap();
    repo.upsert(&provider("prov-a", "inst-2", "beta", 2000)).unwrap();

    let all = repo.list().unwrap();
    assert_eq!(all.len(), 2);
    // newest first (order by updated_at desc): inst-2 (2000) before inst-1 (1000)
    assert_eq!(all[0].instance_id, "inst-2");
    assert_eq!(all[1].instance_id, "inst-1");
}
