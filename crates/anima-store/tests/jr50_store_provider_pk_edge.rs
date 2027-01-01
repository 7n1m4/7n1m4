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

    // The v15 composite primary key is what makes two instances of one
    // provider id storable, so the migrated table must accept both.
    let repo = ProviderRepo::new(db);
    repo.upsert(&provider("prov-a", "", "default", 1000))
        .unwrap();
    repo.upsert(&provider("prov-a", "second", "second", 1001))
        .unwrap();
    let listed = repo.list().unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed
        .iter()
        .any(|p| p.instance_id.is_empty() && p.label == "default"));
    assert!(listed
        .iter()
        .any(|p| p.instance_id == "second" && p.label == "second"));
}

#[test]
fn v14_store_migrates_to_composite_provider_key() {
    // A v14 store has a single-column `providers` primary key and no instance
    // columns. Reopening migrates it in place: the legacy row survives and
    // gains the composite `(id, instance_id)` key.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-v14.sqlite");
    {
        let db = Database::open(&path).expect("open db");
        db.with_connection(|conn| {
            conn.execute_batch(
                "alter table providers rename to providers_v15;
                 create table providers (
                     id text primary key,
                     kind text not null,
                     config text not null,
                     enabled integer not null default 1,
                     updated_at integer not null
                 );
                 insert into providers (id, kind, config, enabled, updated_at)
                 values ('legacy', 'open-ai-compatible', '{\"api_key\":\"sk-legacy\"}', 1, 7);
                 drop table providers_v15;",
            )?;
            conn.pragma_update(None, "user_version", 14_i32)?;
            Ok(())
        })
        .expect("downgrade to v14");
    }

    let migrated = Database::open(&path).expect("reopen and migrate");
    let version: i32 = migrated
        .with_connection(|conn| {
            conn.query_row("PRAGMA user_version", [], |row| row.get(0))
                .map_err(Into::into)
        })
        .expect("read migrated user_version");
    assert_eq!(version, 15, "v14 must migrate to v15");

    let repo = ProviderRepo::new(migrated.clone());
    let row = repo
        .get_instance("legacy", "")
        .unwrap()
        .expect("legacy provider row survived the migration");
    assert_eq!(row.updated_at, 7);
    assert_eq!(row.instance_id, "");
    assert_eq!(row.label, "");
    assert!(!row.is_primary);
    assert_eq!(row.config["api_key"], json!("sk-legacy"));

    // The composite key now allows a sibling instance beside the migrated row.
    repo.upsert_instance(&provider("legacy", "inst-2", "Second", 8))
        .unwrap();
    assert!(repo.get_instance("legacy", "inst-2").unwrap().is_some());
    assert_eq!(repo.list().unwrap().len(), 2);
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

    repo.upsert(&provider("prov-a", "inst-1", "alpha", 1000))
        .unwrap();
    repo.upsert(&provider("prov-a", "inst-2", "beta", 1001))
        .unwrap();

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

    repo.upsert(&provider("prov-a", "inst-1", "alpha", 1000))
        .unwrap();
    repo.upsert(&provider("prov-a", "inst-2", "beta", 1001))
        .unwrap();

    let deleted = repo.delete_instance("prov-a", "inst-1").unwrap();
    assert!(
        deleted,
        "delete_instance should report true for an existing row"
    );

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

    repo.upsert(&provider("prov-a", "inst-1", "alpha", 1000))
        .unwrap();
    repo.upsert(&provider("prov-a", "inst-2", "beta", 2000))
        .unwrap();

    let all = repo.list().unwrap();
    assert_eq!(all.len(), 2);
    // newest first (order by updated_at desc): inst-2 (2000) before inst-1 (1000)
    assert_eq!(all[0].instance_id, "inst-2");
    assert_eq!(all[1].instance_id, "inst-1");
}
