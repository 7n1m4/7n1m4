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
            })
            .collect())
    }

    /// Upsert a chip.
    pub fn upsert(&self, chip: &EchoChip) -> Result<()> {
        self.repo.insert_chip(&StoredEchoChip {
            id: chip.id.clone(),
            character_id: chip.character_id.clone(),
            universe_id: None,
            chip_json: chip.chip_json.clone(),
            created_at: 0,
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
        })
        .unwrap();
        let list = svc.list("char1").unwrap();
        assert_eq!(list.len(), 1);
        assert!(svc.delete("c1").unwrap());
        assert!(svc.list("char1").unwrap().is_empty());
    }
}
