// SPDX-License-Identifier: MIT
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
        let svc =
            EchoService::new(Database::open(&dir.path().join("echo.sqlite")).expect("reopen db"));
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

#[cfg(test)]
mod tdd_w072_tests {
    use super::*;
    use tempfile::tempdir;

    fn setup_w072() -> (tempfile::TempDir, EchoService) {
        let dir = tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("echo-w072.sqlite")).expect("open db");
        (dir, EchoService::new(db))
    }

    fn chip_w072(
        id: &str,
        character_id: &str,
        chip_json: &str,
        universe_id: Option<&str>,
        created_at: i64,
    ) -> EchoChip {
        EchoChip {
            id: id.into(),
            character_id: character_id.into(),
            chip_json: chip_json.into(),
            universe_id: universe_id.map(Into::into),
            created_at,
        }
    }

    #[test]
    fn list_unknown_and_empty_character_is_empty() {
        let (_dir, svc) = setup_w072();
        assert!(svc.list("never-inserted").unwrap().is_empty());
        assert!(svc.list("").unwrap().is_empty());
        svc.upsert(&chip_w072("c1", "char1", "{}", None, 1))
            .unwrap();
        assert!(svc.list("other").unwrap().is_empty());
        assert_eq!(svc.list("char1").unwrap().len(), 1);
    }

    #[test]
    fn delete_absent_rows_false_and_repeated_delete_flips() {
        let (_dir, svc) = setup_w072();
        assert!(!svc.delete("missing").unwrap());
        assert!(!svc.delete("").unwrap());
        svc.upsert(&chip_w072("c1", "char1", "{}", None, 1))
            .unwrap();
        assert!(svc.delete("c1").unwrap());
        assert!(!svc.delete("c1").unwrap());
        assert!(svc.list("char1").unwrap().is_empty());
    }

    #[test]
    fn upsert_moves_chip_and_replaces_every_field() {
        let (_dir, svc) = setup_w072();
        svc.upsert(&chip_w072("c1", "char1", "{\"v\":1}", Some("uni-1"), 1))
            .unwrap();
        svc.upsert(&chip_w072("c1", "char2", "{\"v\":99}", None, 999))
            .unwrap();
        assert!(
            svc.list("char1").unwrap().is_empty(),
            "old owner must lose chip"
        );
        let moved = svc.list("char2").unwrap();
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0], chip_w072("c1", "char2", "{\"v\":99}", None, 999));
    }

    #[test]
    fn list_orders_by_created_at_desc_update_reorders_equal_ts_all_present() {
        let (_dir, svc) = setup_w072();
        for (id, ts) in [("a", 10_i64), ("b", 20), ("c", 30)] {
            svc.upsert(&chip_w072(id, "char1", "{}", None, ts)).unwrap();
        }
        let ids: Vec<String> = svc
            .list("char1")
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, ["c", "b", "a"]);
        svc.upsert(&chip_w072("a", "char1", "{\"v\":2}", None, 40))
            .unwrap();
        let ids: Vec<String> = svc
            .list("char1")
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, ["a", "c", "b"]);
        // Equal timestamps: membership is pinned, order is not (SQL leaves it open).
        svc.upsert(&chip_w072("d", "char1", "{}", None, 40))
            .unwrap();
        let mut ids: Vec<String> = svc
            .list("char1")
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["a", "b", "c", "d"]);
    }

    #[test]
    fn non_positive_created_at_is_stamped_positive_on_write() {
        let (_dir, svc) = setup_w072();
        svc.upsert(&chip_w072("zero", "char1", "{}", None, 0))
            .unwrap();
        svc.upsert(&chip_w072("neg", "char1", "{}", None, -5))
            .unwrap();
        let list = svc.list("char1").unwrap();
        assert_eq!(list.len(), 2);
        assert!(
            list.iter().all(|c| c.created_at > 0),
            "non-positive created_at must be replaced by a stamp: {list:?}"
        );
        // Explicit positive timestamps are preserved verbatim.
        svc.upsert(&chip_w072("pos", "char1", "{}", None, 42))
            .unwrap();
        assert_eq!(
            svc.list("char1")
                .unwrap()
                .iter()
                .find(|c| c.id == "pos")
                .unwrap()
                .created_at,
            42
        );
    }

    #[test]
    fn empty_and_unicode_payloads_and_ids_round_trip_verbatim() {
        let (_dir, svc) = setup_w072();
        let cases = [
            chip_w072("empty-payload", "char1", "", None, 1),
            chip_w072(
                "chip-\u{2728}",
                "\u{30ad}\u{30e3}\u{30e9}1",
                "{\"note\":\"h\u{e9}llo \u{2728} \u{65e5}\u{672c}\u{8a9e}\"}",
                Some("\u{30e6}\u{30cb}\u{30d0}\u{30fc}\u{30b9}"),
                2,
            ),
            chip_w072("ws", "char1", "  not json  ", None, 3),
        ];
        for c in &cases {
            svc.upsert(c).unwrap();
        }
        for c in &cases {
            let listed = svc.list(&c.character_id).unwrap();
            assert_eq!(
                listed.iter().find(|x| x.id == c.id),
                Some(c),
                "chip {} must survive verbatim",
                c.id
            );
        }
    }

    #[test]
    fn character_matching_is_exact_not_prefix_or_case_insensitive() {
        let (_dir, svc) = setup_w072();
        svc.upsert(&chip_w072("c1", "char1", "{}", None, 1))
            .unwrap();
        svc.upsert(&chip_w072("c2", "char10", "{}", None, 1))
            .unwrap();
        svc.upsert(&chip_w072("c3", "Char1", "{}", None, 1))
            .unwrap();
        let exact = svc.list("char1").unwrap();
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].id, "c1");
        assert!(svc.list("char").unwrap().is_empty());
        assert!(svc.list("CHAR1").unwrap().is_empty());
        assert_eq!(svc.list("char10").unwrap()[0].id, "c2");
        assert_eq!(svc.list("Char1").unwrap()[0].id, "c3");
    }

    #[test]
    fn none_and_empty_universe_id_survive_distinctly() {
        let (_dir, svc) = setup_w072();
        svc.upsert(&chip_w072("none", "char1", "{}", None, 1))
            .unwrap();
        svc.upsert(&chip_w072("empty", "char1", "{}", Some(""), 2))
            .unwrap();
        svc.upsert(&chip_w072("some", "char1", "{}", Some("u1"), 3))
            .unwrap();
        let list = svc.list("char1").unwrap();
        let by_id = |id: &str| {
            list.iter()
                .find(|c| c.id == id)
                .unwrap()
                .universe_id
                .clone()
        };
        assert_eq!(by_id("none"), None);
        assert_eq!(by_id("empty"), Some(String::new()));
        assert_eq!(by_id("some"), Some("u1".to_string()));
    }

    #[test]
    fn delete_then_reupsert_same_id_resurrects_with_new_payload() {
        let (_dir, svc) = setup_w072();
        svc.upsert(&chip_w072("c1", "char1", "{\"v\":1}", None, 1))
            .unwrap();
        assert!(svc.delete("c1").unwrap());
        svc.upsert(&chip_w072("c1", "char1", "{\"v\":2}", Some("uni"), 2))
            .unwrap();
        assert_eq!(
            svc.list("char1").unwrap(),
            [chip_w072("c1", "char1", "{\"v\":2}", Some("uni"), 2)]
        );
    }

    #[test]
    fn serde_uses_snake_case_names_defaults_and_round_trips() {
        let full = chip_w072("c1", "char1", "{\"v\":1}", Some("uni-1"), 42);
        let value = serde_json::to_value(&full).unwrap();
        assert_eq!(value["id"], "c1");
        assert_eq!(value["character_id"], "char1");
        assert_eq!(value["chip_json"], "{\"v\":1}");
        assert_eq!(value["universe_id"], "uni-1");
        assert_eq!(value["created_at"], 42);
        assert!(value.get("characterId").is_none());
        assert!(value.get("chipJson").is_none());
        let back: EchoChip = serde_json::from_value(value).unwrap();
        assert_eq!(back, full);

        let global = chip_w072("c2", "char1", "{}", None, 7);
        let text = serde_json::to_string(&global).unwrap();
        assert!(
            !text.contains("universe_id"),
            "None universe omitted: {text}"
        );
        assert_eq!(serde_json::from_str::<EchoChip>(&text).unwrap(), global);

        // Legacy payloads without the additive fields still decode.
        let legacy: EchoChip =
            serde_json::from_str("{\"id\":\"c3\",\"character_id\":\"char1\",\"chip_json\":\"{}\"}")
                .unwrap();
        assert_eq!(legacy, chip_w072("c3", "char1", "{}", None, 0));
    }
}
