// SPDX-License-Identifier: GPL-3.0-or-later
#![deny(missing_docs)]

//! Echo chips service: list/upsert/delete scoped by character.

use anima_store::{Database, EchoChipRepo, StoredEchoChip};
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// One echo chip row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EchoChip {
    /// Chip id.
    pub id: String,
    /// Owning character id.
    pub character_id: String,
    /// Serialized chip payload.
    pub chip_json: String,
    /// Owning universe id; `None` = global/legacy row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe_id: Option<String>,
    /// Created timestamp (ms); `0` asks the store to stamp it on write.
    #[serde(default)]
    pub created_at: i64,
}

/// Echo chip service over the `echo_chips` table.
#[derive(Clone)]
pub struct EchoService {
    repo: EchoChipRepo,
}

impl EchoService {
    /// Create a service over the given database.
    pub fn new(db: Database) -> Self {
        Self {
            repo: EchoChipRepo::new(db),
        }
    }

    /// List chips for `character_id`.
    pub fn list(&self, character_id: &str) -> Result<Vec<EchoChip>> {
        Ok(self
            .repo
            .list(character_id)?
            .into_iter()
            .map(|c| EchoChip {
                id: c.id,
                character_id: c.character_id,
                chip_json: c.chip_json,
                universe_id: c.universe_id,
                created_at: c.created_at,
            })
            .collect())
    }

    /// Upsert a chip.
    pub fn upsert(&self, chip: &EchoChip) -> Result<()> {
        self.repo.insert_chip(&StoredEchoChip {
            id: chip.id.clone(),
            character_id: chip.character_id.clone(),
            universe_id: chip.universe_id.clone(),
            chip_json: chip.chip_json.clone(),
            created_at: chip.created_at,
        })
    }

    /// Delete a chip by id. Returns whether a row was removed.
    pub fn delete(&self, id: &str) -> Result<bool> {
        self.repo.delete(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn setup() -> (tempfile::TempDir, EchoService) {
        let dir = tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("echo.sqlite")).expect("open db");
        db.with_connection(|conn| {
            conn.execute(
                "create table if not exists echo_chips (id text primary key, character_id text not null, chip_json text not null)",
                [],
            )?;
            Ok(())
        })
        .expect("create");
        (dir, EchoService::new(db))
    }

    #[test]
    fn upsert_list_delete() {
        let (_dir, svc) = setup();
        svc.upsert(&EchoChip {
            id: "c1".into(),
            character_id: "char1".into(),
            chip_json: "{}".into(),
            universe_id: Some("uni-1".into()),
            created_at: 42,
        })
        .unwrap();
        let list = svc.list("char1").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].universe_id.as_deref(), Some("uni-1"));
        assert_eq!(list[0].created_at, 42);
        assert!(svc.delete("c1").unwrap());
        assert!(svc.list("char1").unwrap().is_empty());
    }

    #[test]
    fn overwriting_echo_keeps_other_scope_independent() {
        let (_dir, svc) = setup();
        svc.upsert(&EchoChip {
            id: "c1".into(),
            character_id: "char1".into(),
            chip_json: "{\"v\":1}".into(),
            universe_id: Some("uni-1".into()),
            created_at: 1,
        })
        .unwrap();
        svc.upsert(&EchoChip {
            id: "c2".into(),
            character_id: "char2".into(),
            chip_json: "{\"v\":2}".into(),
            universe_id: Some("uni-2".into()),
            created_at: 2,
        })
        .unwrap();
        svc.upsert(&EchoChip {
            id: "c1".into(),
            character_id: "char1".into(),
            chip_json: "{\"v\":99}".into(),
            universe_id: Some("uni-1".into()),
            created_at: 3,
        })
        .unwrap();
        let a = svc.list("char1").unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].id, "c1");
        assert_eq!(a[0].chip_json, "{\"v\":99}");
        let b = svc.list("char2").unwrap();
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].id, "c2");
        assert_eq!(b[0].chip_json, "{\"v\":2}");
        assert_eq!(b[0].universe_id.as_deref(), Some("uni-2"));
    }

    #[test]
    fn delete_one_chip_leaves_other_scope_intact() {
        let (_dir, svc) = setup();
        svc.upsert(&EchoChip {
            id: "c1".into(),
            character_id: "char1".into(),
            chip_json: "{\"v\":1}".into(),
            universe_id: Some("uni-1".into()),
            created_at: 1,
        })
        .unwrap();
        svc.upsert(&EchoChip {
            id: "c2".into(),
            character_id: "char2".into(),
            chip_json: "{\"v\":2}".into(),
            universe_id: Some("uni-2".into()),
            created_at: 2,
        })
        .unwrap();
        assert!(svc.delete("c1").unwrap());
        assert!(svc.list("char1").unwrap().is_empty());
        let b = svc.list("char2").unwrap();
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].id, "c2");
        assert_eq!(b[0].chip_json, "{\"v\":2}");
        assert_eq!(b[0].universe_id.as_deref(), Some("uni-2"));
    }

    #[test]
    fn chips_survive_reopen_with_distinct_universe_scopes() {
        let (dir, svc) = setup();
        svc.upsert(&EchoChip {
            id: "c1".into(),
            character_id: "char1".into(),
            chip_json: "{\"v\":1}".into(),
            universe_id: Some("uni-1".into()),
            created_at: 1,
        })
        .unwrap();
        svc.upsert(&EchoChip {
            id: "c2".into(),
            character_id: "char1".into(),
            chip_json: "{\"v\":2}".into(),
            universe_id: Some("uni-2".into()),
            created_at: 2,
        })
        .unwrap();
        drop(svc);
        let svc = EchoService::new(Database::open(&dir.path().join("echo.sqlite")).expect("reopen db"));
        let mut list = svc.list("char1").unwrap();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "c1");
        assert_eq!(list[0].chip_json, "{\"v\":1}");
        assert_eq!(list[0].universe_id.as_deref(), Some("uni-1"));
        assert_eq!(list[1].id, "c2");
        assert_eq!(list[1].chip_json, "{\"v\":2}");
        assert_eq!(list[1].universe_id.as_deref(), Some("uni-2"));
    }
}
