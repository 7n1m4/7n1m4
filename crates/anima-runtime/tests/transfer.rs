// SPDX-License-Identifier: MIT
//! Manual transfer exercises against isolated, real profile databases.

use anima_core::sessions::{self, ImportStatus};
use anima_core::settings::{
    CardsSettings, ControlStripSettings, OnboardingSettings, SettingsSection, StageModelSettings,
};
use anima_core::vault;
use anima_runtime::cards::{CardImport, CardImportOutcome};
use anima_runtime::memory::MemoryScope;
use anima_runtime::sessions::{ForkPoint, PageSize};
use anima_runtime::stickers::StickerPut;
use anima_runtime::transfer::{
    ArchiveDomain, ArchiveSelection, ImportDecision, ScrubDecision, TransferError, JSONL_MAX_BYTES,
    VAULT_MAX_BYTES,
};
use anima_runtime::{AppEvent, ProfilePaths, Runtime, RuntimeHandle};
use anima_store::{
    CardMetadata, Database, StoredCard, StoredMessage, StoredSession, StoredSummary,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};

fn fixture(
    seed: impl FnOnce(&Database, &ProfilePaths),
) -> (tempfile::TempDir, ProfilePaths, Runtime) {
    let temp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(temp.path()).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    seed(&db, &paths);
    drop(db);
    let runtime = Runtime::open(paths.clone()).unwrap();
    (temp, paths, runtime)
}

fn session(id: &str, revision: i64) -> StoredSession {
    StoredSession {
        id: id.into(),
        title: "雪 — a conversation".into(),
        created_at: 1,
        updated_at: revision,
        metadata: json!({"characterId":"char-7", "universeId":"uni-3", "extra":{"a":1,"b":2}}),
    }
}

fn message(session_id: &str, id: &str, content: &str, index: i64) -> StoredMessage {
    StoredMessage {
        id: id.into(),
        session_id: session_id.into(),
        role: if index == 0 { "user" } else { "assistant" }.into(),
        content: content.into(),
        created_at: 100 + index,
        metadata: json!({"nested":{"a":1,"b":[true,null]},"index":index}),
    }
}

fn jsonl(header: &StoredSession, messages: &[StoredMessage]) -> Vec<u8> {
    let mut out = format!(
        "{{\"type\":\"session\",\"session\":{}}}\n",
        serde_json::to_string(header).unwrap()
    );
    for message in messages {
        out.push_str(&format!(
            "{{\"type\":\"message\",\"message\":{}}}\n",
            serde_json::to_string(message).unwrap()
        ));
    }
    out.into_bytes()
}

fn seed_chat(db: &Database) -> Vec<u8> {
    let bytes = jsonl(
        &session("provided-session", 20),
        &[
            message(
                "provided-session",
                "provided-user",
                "雪\ncafé \"quoted\" \\ end",
                0,
            ),
            message(
                "provided-session",
                "provided-assistant",
                "Bring a blanket.",
                1,
            ),
        ],
    );
    sessions::import_jsonl(db, std::str::from_utf8(&bytes).unwrap()).unwrap();
    bytes
}

fn seed_vault(db: &Database, paths: &ProfilePaths) {
    seed_chat(db);
    db.with_connection(|conn| {
        conn.execute_batch(
            "insert into summaries (id,day,content,source_session_ids,token_estimate,created_at,character_id,universe_id)
             values ('summary-1','2026-12-20','Tea at dusk','[\"provided-session\"]',4,10,'char-7','uni-3');
             insert into journal_entries (id,kind,content,embedding,created_at,updated_at,character_id,universe_id)
             values ('journal-1','note','Remember jasmine tea','[0.25,-0.5]',11,11,'char-7','uni-3');
             insert into memory_embeddings (id,kind,content,vector,created_at)
             values ('journal-1','journal','Remember jasmine tea','[0.25,-0.5]',11);
             insert into echo_chips (id,character_id,chip_json,created_at,universe_id)
             values ('echo-1','char-7','{\"text\":\"tea\"}',12,'uni-3');
             insert into cards (id,name,document,created_at,updated_at)
             values ('card-1','SQLite Hana','{\"spec\":\"chara_card_v3\",\"data\":{\"name\":\"SQLite Hana\",\"description\":\"café\"}}',13,13);
             insert into settings (key,value,updated_at) values
             ('settings/general','{\"language\":\"fr\",\"nested\":{\"token\":\"nested-secret-marker\",\"safe\":42}}',14),
             ('settings/discord','{\"enabled\":true,\"token\":\"discord-secret-marker\"}',14),
             ('settings/credentials/openai','{\"apiKey\":\"credential-secret-marker\"}',14),
             ('settings/mcp','{\"private-server-marker\":{\"env\":{\"ANY_NAME\":\"mcp-secret-marker\"}}}',14);
             insert into providers (id,kind,config,enabled,updated_at,instance_id,label,is_primary)
             values ('private-provider-marker','open-ai-compatible','{\"api_key\":\"provider-secret-marker\"}',1,15,'','Private',1);",
        )?;
        Ok(())
    }).unwrap();
    std::fs::create_dir_all(paths.data.join("cards")).unwrap();
    std::fs::write(
        paths.data.join("cards/Hana.JSON"),
        br#"{"spec":"chara_card_v3","spec_version":"3.0","data":{"name":"File Hana"}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(paths.data.join("rollback/private")).unwrap();
    std::fs::write(
        paths.data.join("rollback/private/never-export.json"),
        b"rollback-secret-marker",
    )
    .unwrap();
}

fn read_connection(paths: &ProfilePaths) -> Connection {
    Connection::open_with_flags(
        paths.data.join("airi.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
}

fn database_rows(paths: &ProfilePaths) -> BTreeMap<String, Vec<[u8; 32]>> {
    let conn = read_connection(paths);
    let tables = conn.prepare("select name from sqlite_schema where type='table' and name not like 'sqlite_%' order by name")
        .unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap()
        .collect::<Result<Vec<_>, _>>().unwrap();
    tables
        .into_iter()
        .map(|table| {
            let mut stmt = conn
                .prepare(&format!("select * from \"{table}\" order by rowid"))
                .unwrap();
            let width = stmt.column_count();
            let data = stmt
                .query_map([], |r| {
                    use rusqlite::types::ValueRef;
                    let mut digest = Sha256::new();
                    for index in 0..width {
                        match r.get_ref(index)? {
                            ValueRef::Null => digest.update([0]),
                            ValueRef::Integer(value) => {
                                digest.update([1]);
                                digest.update(value.to_le_bytes());
                            }
                            ValueRef::Real(value) => {
                                digest.update([2]);
                                digest.update(value.to_bits().to_le_bytes());
                            }
                            ValueRef::Text(bytes) => {
                                digest.update([3]);
                                digest.update((bytes.len() as u64).to_le_bytes());
                                digest.update(bytes);
                            }
                            ValueRef::Blob(bytes) => {
                                digest.update([4]);
                                digest.update((bytes.len() as u64).to_le_bytes());
                                digest.update(bytes);
                            }
                        }
                    }
                    Ok(digest.finalize().into())
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            (table, data)
        })
        .collect()
}

fn zip_files(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut files = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        files.insert(entry.name().unwrap().into(), data);
    }
    files
}

fn manifest() -> Value {
    json!({"format":"airi-vault","version":1,"created_at":12345,"includes_secrets":false,"domains":["chats","memory","characters"],"counts":{}})
}

fn pack(manifest: Value, files: Vec<(&str, Vec<u8>)>) -> Vec<u8> {
    let manifest = serde_json::to_vec(&manifest).unwrap();
    let mut refs = vec![("manifest.json", manifest.as_slice())];
    refs.extend(files.iter().map(|(name, data)| (*name, data.as_slice())));
    vault::zip_stored(&refs).unwrap()
}

fn one_session_files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "chats/sessions.json",
            serde_json::to_vec(&[session("incoming", 50)]).unwrap(),
        ),
        (
            "chats/messages.json",
            serde_json::to_vec(&[message("incoming", "incoming-message", "archive text", 0)])
                .unwrap(),
        ),
    ]
}

#[tokio::test]
async fn session_bytes_ids_metadata_and_durability_are_preserved() {
    let (_temp, paths, runtime) = fixture(|_, _| {});
    let h = runtime.handle();
    let bytes = jsonl(
        &session("chosen-id", 7),
        &[
            message("chosen-id", "user-id", "雪\ncafé \"quoted\" \\ end", 0),
            message("chosen-id", "assistant-id", "Exact response", 1),
        ],
    );
    let result = h.import_session(bytes.clone()).await.unwrap();
    assert_eq!(result.status, ImportStatus::Applied);
    assert_eq!(result.revision, 7);
    assert_eq!(h.export_session("chosen-id").await.unwrap(), bytes);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(
        reopened.handle().export_session("chosen-id").await.unwrap(),
        bytes
    );
    reopened.shutdown().await.unwrap();
}

fn imported_chat(
    id: &str,
    title: &str,
    turns: &[(&str, &str, &str, i64)],
) -> (StoredSession, Vec<StoredMessage>) {
    let header = StoredSession {
        id: id.into(),
        title: title.into(),
        created_at: 1_700_000_100_000,
        updated_at: 1_700_000_200_000,
        metadata: json!({}),
    };
    let messages = turns
        .iter()
        .map(|&(key, role, content, created_at)| StoredMessage {
            id: key.into(),
            session_id: id.into(),
            role: role.into(),
            content: content.into(),
            created_at,
            metadata: json!({}),
        })
        .collect();
    (header, messages)
}

#[tokio::test]
async fn duplicate_import_and_prefix_fork_keep_the_complete_source_export() {
    let (_temp, _, runtime) = fixture(|_, _| {});
    let h = runtime.handle();
    let (header, turns) = imported_chat(
        "sess-ief-1",
        "IEF Chat",
        &[
            ("m1", "user", "Hello there", 1_700_000_101_000),
            ("m2", "assistant", "Hi back at you", 1_700_000_102_000),
            ("m3", "user", "What is the plan?", 1_700_000_103_000),
        ],
    );
    let bytes = jsonl(&header, &turns);
    for status in [ImportStatus::Applied, ImportStatus::Duplicate] {
        assert_eq!(
            h.import_session(bytes.clone()).await.unwrap().status,
            status
        );
    }
    let page = h
        .history_page(&header.id, PageSize::new(3).unwrap(), None)
        .await
        .unwrap();
    assert_eq!(page.messages, turns);
    assert!(page.next.is_none());
    assert_eq!(h.export_session(&header.id).await.unwrap(), bytes);
    let fork = h
        .fork_session(&header.id, ForkPoint::Prefix(2))
        .await
        .unwrap();
    assert_ne!(fork.id, header.id);
    let copies = h.history(&fork.id).await.unwrap();
    assert_eq!(copies.len(), 2);
    for (copy, original) in copies.iter().zip(&turns[..2]) {
        assert_eq!(copy.session_id, fork.id);
        assert_ne!(copy.id, original.id);
        assert_eq!(copy.role, original.role);
        assert_eq!(copy.content, original.content);
        assert_eq!(copy.created_at, original.created_at);
        assert_eq!(copy.metadata, original.metadata);
    }
    assert_eq!(h.history(&header.id).await.unwrap(), turns);
    assert_eq!(h.export_session(&header.id).await.unwrap(), bytes);
    assert!(h.delete_session(&fork.id).await.unwrap());
    assert!(h.delete_session(&header.id).await.unwrap());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn fresh_profile_restores_the_exact_exported_header_and_ordered_turns() {
    let (_source, _, source) = fixture(|_, _| {});
    let (_target, _, target) = fixture(|_, _| {});
    let (mut header, mut turns) = imported_chat(
        "sess-bound",
        "Bounded Export",
        &[
            ("b1", "user", "alpha", 1_700_000_301_000),
            ("b2", "assistant", "beta", 1_700_000_302_000),
            ("b3", "user", "gamma", 1_700_000_303_000),
        ],
    );
    header.metadata = json!({"characterId":"char-7","extra":{"nested":[true,null]}});
    turns[1].metadata = json!({"source":"reply"});
    let bytes = jsonl(&header, &turns);
    let h = source.handle();
    assert_eq!(
        h.import_session(bytes.clone()).await.unwrap().status,
        ImportStatus::Applied
    );
    let exported = h.export_session(&header.id).await.unwrap();
    assert_eq!(exported, bytes);
    let fresh = target.handle();
    assert_eq!(
        fresh.import_session(exported).await.unwrap().status,
        ImportStatus::Applied
    );
    assert_eq!(
        fresh.session(&header.id).await.unwrap().as_ref(),
        Some(&header)
    );
    assert_eq!(fresh.history(&header.id).await.unwrap(), turns);
    assert_eq!(fresh.export_session(&header.id).await.unwrap(), bytes);
    assert!(fresh.delete_session(&header.id).await.unwrap());
    assert_eq!(h.export_session(&header.id).await.unwrap(), bytes);
    source.shutdown().await.unwrap();
    target.shutdown().await.unwrap();
}

#[tokio::test]
async fn deleting_an_import_removes_only_its_listing_and_history() {
    let (_temp, _, runtime) = fixture(|_, _| {});
    let h = runtime.handle();
    let other = h.create_session("Keep me").await.unwrap();
    let (header, turns) = imported_chat(
        "sess-del-list",
        "To Be Deleted",
        &[("d1", "user", "bye", 1_700_000_401_000)],
    );
    assert_eq!(
        h.import_session(jsonl(&header, &turns))
            .await
            .unwrap()
            .status,
        ImportStatus::Applied
    );
    assert!(h.sessions().await.unwrap().contains(&header));
    assert_eq!(h.history(&header.id).await.unwrap(), turns);
    assert!(h.delete_session(&header.id).await.unwrap());
    assert_eq!(h.sessions().await.unwrap(), [other]);
    assert!(h.history(&header.id).await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_revisions_keep_canonical_rows_except_for_newer_snapshots() {
    let (_temp, paths, runtime) = fixture(|_, _| {});
    let h = runtime.handle();
    let canonical = jsonl(&session("s", 20), &[message("s", "m", "canonical", 0)]);
    assert_eq!(
        h.import_session(canonical.clone()).await.unwrap().status,
        ImportStatus::Applied
    );
    for (revision, text, expected) in [
        (20, "canonical", ImportStatus::Duplicate),
        (19, "older", ImportStatus::Older),
        (20, "conflict", ImportStatus::Conflict),
    ] {
        let before = database_rows(&paths);
        let outcome = h
            .import_session(jsonl(
                &session("s", revision),
                &[message("s", "m", text, 0)],
            ))
            .await
            .unwrap();
        assert_eq!(outcome.status, expected);
        assert_eq!(outcome.revision, 20);
        assert_eq!(database_rows(&paths), before);
        assert_eq!(h.export_session("s").await.unwrap(), canonical);
    }
    let mut newer_header = session("s", 21);
    newer_header.title = "Newer title".into();
    let newer = jsonl(&newer_header, &[message("s", "replacement", "newer", 0)]);
    let outcome = h.import_session(newer.clone()).await.unwrap();
    assert_eq!(outcome.status, ImportStatus::Applied);
    assert_eq!(outcome.revision, 21);
    assert_eq!(h.export_session("s").await.unwrap(), newer);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn repeated_message_ids_use_last_value_for_apply_duplicate_and_conflict() {
    let (_temp, _, runtime) = fixture(|_, _| {});
    let h = runtime.handle();
    let first = message("s", "m", "first", 0);
    let last = message("s", "m", "second", 0);
    let canonical = jsonl(&session("s", 10), std::slice::from_ref(&last));
    assert_eq!(
        h.import_session(jsonl(&session("s", 10), &[first.clone(), last.clone()]))
            .await
            .unwrap()
            .status,
        ImportStatus::Applied
    );
    assert_eq!(h.export_session("s").await.unwrap(), canonical);
    assert_eq!(
        h.import_session(jsonl(&session("s", 10), &[first.clone(), last.clone()]))
            .await
            .unwrap()
            .status,
        ImportStatus::Duplicate
    );
    assert_eq!(
        h.import_session(jsonl(&session("s", 10), &[last, first]))
            .await
            .unwrap()
            .status,
        ImportStatus::Conflict
    );
    assert_eq!(h.export_session("s").await.unwrap(), canonical);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn reordered_snapshot_and_nested_keys_do_not_hide_late_conflicts() {
    let (_temp, _, runtime) = fixture(|_, _| {});
    let h = runtime.handle();
    let mut messages = (0..5)
        .map(|i| message("s", &format!("m{i}"), &format!("text-{i}"), i))
        .collect::<Vec<_>>();
    let original = jsonl(&session("s", 20), &messages);
    h.import_session(original.clone()).await.unwrap();
    messages.reverse();
    let reordered = String::from_utf8(jsonl(&session("s", 20), &messages))
        .unwrap()
        .replace("{\"a\":1,\"b\":[true,null]}", "{\"b\":[true,null],\"a\":1}")
        .lines()
        .map(|line| format!("  {line}\t\r\n"))
        .collect::<String>();
    assert_eq!(
        h.import_session(reordered.into_bytes())
            .await
            .unwrap()
            .status,
        ImportStatus::Duplicate
    );
    messages[4].metadata["late"] = json!("changed");
    assert_eq!(
        h.import_session(jsonl(&session("s", 20), &messages))
            .await
            .unwrap()
            .status,
        ImportStatus::Conflict
    );
    assert_eq!(h.export_session("s").await.unwrap(), original);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_session_input_and_global_id_collisions_roll_back_and_retry() {
    for existing_target in [false, true] {
        let (_temp, paths, runtime) = fixture(|db, _| {
            sessions::import_jsonl(
                db,
                std::str::from_utf8(&jsonl(
                    &session("other", 10),
                    &[message("other", "collision", "foreign", 0)],
                ))
                .unwrap(),
            )
            .unwrap();
            if existing_target {
                sessions::import_jsonl(
                    db,
                    std::str::from_utf8(&jsonl(
                        &session("target", 10),
                        &[message("target", "old", "must remain", 0)],
                    ))
                    .unwrap(),
                )
                .unwrap();
            }
        });
        let h = runtime.handle();
        let before = database_rows(&paths);
        let mismatch = jsonl(
            &session("target", 20),
            &[message("wrong-session", "bad", "bad", 0)],
        );
        for bytes in [
            Vec::new(),
            b" \n".to_vec(),
            b"not json\n".to_vec(),
            br#"{"type":"message","message":{}}"#.to_vec(),
            vec![0xff],
            mismatch,
        ] {
            assert!(h.import_session(bytes).await.is_err());
            assert_eq!(database_rows(&paths), before);
        }
        let bad = jsonl(
            &session("target", 20),
            &[
                message("target", "new-before-collision", "not committed", 0),
                message("target", "collision", "cannot steal another session", 1),
            ],
        );
        assert!(h.import_session(bad).await.is_err());
        assert_eq!(database_rows(&paths), before);
        let retry = jsonl(
            &session("target", 20),
            &[message(
                "target",
                "new-before-collision",
                "retry succeeds",
                0,
            )],
        );
        assert_eq!(
            h.import_session(retry.clone()).await.unwrap().status,
            ImportStatus::Applied
        );
        assert_eq!(h.export_session("target").await.unwrap(), retry);
        assert!(String::from_utf8(h.export_session("other").await.unwrap())
            .unwrap()
            .contains("foreign"));
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn session_limit_counts_serialized_utf8_and_escapes_exactly() {
    let base = jsonl(&session("s", 20), &[message("s", "m", "\n茶", 0)]);
    let content = format!("{}\n茶", "a".repeat(JSONL_MAX_BYTES - base.len()));
    let exact = jsonl(&session("s", 20), &[message("s", "m", &content, 0)]);
    assert_eq!(exact.len(), JSONL_MAX_BYTES);
    let (_temp, paths, runtime) = fixture(|_, _| {});
    let h = runtime.handle();
    assert_eq!(
        h.import_session(exact.clone()).await.unwrap().status,
        ImportStatus::Applied
    );
    assert_eq!(h.export_session("s").await.unwrap(), exact);
    let before = database_rows(&paths);
    let mut oversized = exact;
    oversized.push(b' ');
    assert!(matches!(
        h.import_session(oversized).await,
        Err(TransferError::TooLarge {
            limit: JSONL_MAX_BYTES
        })
    ));
    assert_eq!(database_rows(&paths), before);
    runtime.shutdown().await.unwrap();

    let (_other, _, large) = fixture(|db, _| {
        let bytes = jsonl(&session("s", 20), &[message("s", "m", &(content + "a"), 0)]);
        sessions::import_jsonl(db, std::str::from_utf8(&bytes).unwrap()).unwrap();
    });
    assert!(matches!(
        large.handle().export_session("s").await,
        Err(TransferError::TooLarge {
            limit: JSONL_MAX_BYTES
        })
    ));
    large.shutdown().await.unwrap();
}

#[tokio::test]
async fn explicit_document_paths_preserve_bytes_and_failed_saves_do_not_claim_success() {
    let (temp, paths, runtime) = fixture(|db, _| {
        seed_chat(db);
    });
    let h = runtime.handle();
    let expected = h.export_session("provided-session").await.unwrap();
    let output = temp.path().join("selected.jsonl");
    assert_eq!(
        h.save_session("provided-session", output.clone())
            .await
            .unwrap(),
        expected.len()
    );
    assert_eq!(std::fs::read(&output).unwrap(), expected);
    assert_eq!(
        h.import_session_file(output).await.unwrap().status,
        ImportStatus::Duplicate
    );
    assert!(h
        .save_session("missing", temp.path().join("must-not-exist"))
        .await
        .is_err());
    assert!(!temp.path().join("must-not-exist").exists());
    assert!(h
        .save_session("provided-session", temp.path().to_path_buf())
        .await
        .is_err());
    for id in ["", " \n", "missing"] {
        assert!(h.export_session(id).await.is_err());
    }
    let sparse = temp.path().join("too-large.jsonl");
    std::fs::File::create(&sparse)
        .unwrap()
        .set_len(JSONL_MAX_BYTES as u64 + 1)
        .unwrap();
    let before = database_rows(&paths);
    assert!(matches!(
        h.import_session_file(sparse).await,
        Err(TransferError::TooLarge {
            limit: JSONL_MAX_BYTES
        })
    ));
    assert_eq!(database_rows(&paths), before);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_document_save_preserves_verbatim_bytes_and_never_overwrites_profile_files() {
    let document = "{\n  \"name\": \"雪 café\", \"unknown\": {\"nested\": [true, null, 42]}\n}\n";
    let (temp, paths, runtime) = fixture(|db, paths| {
        anima_store::CardRepo::new(db.clone())
            .insert("chosen-card", document, "雪 café")
            .unwrap();
        for root in [&paths.data, &paths.support, &paths.cache] {
            std::fs::create_dir_all(root).unwrap();
            std::fs::write(root.join("protected.json"), b"must remain untouched").unwrap();
        }
    });
    let h = runtime.handle();
    let before = database_rows(&paths);
    let destination = temp.path().join("chosen-card.json");
    assert_eq!(
        h.save_card("chosen-card", destination.clone())
            .await
            .unwrap(),
        document.len()
    );
    assert_eq!(std::fs::read(&destination).unwrap(), document.as_bytes());
    for root in [&paths.data, &paths.support, &paths.cache] {
        let protected = root.join("protected.json");
        assert!(matches!(
            h.save_card("chosen-card", protected.clone()).await,
            Err(TransferError::Save)
        ));
        assert_eq!(std::fs::read(protected).unwrap(), b"must remain untouched");
    }
    assert!(matches!(
        h.save_card("chosen-card", paths.data.join("airi.sqlite"))
            .await,
        Err(TransferError::Save)
    ));
    let missing_output = temp.path().join("missing-card.json");
    assert!(h
        .save_card("missing", missing_output.clone())
        .await
        .is_err());
    assert!(!missing_output.exists());
    assert!(matches!(
        h.save_card("chosen-card", temp.path().to_path_buf()).await,
        Err(TransferError::Save)
    ));
    #[cfg(unix)]
    {
        let redirected = temp.path().join("redirected-destination");
        std::os::unix::fs::symlink(&paths.support, &redirected).unwrap();
        assert!(matches!(
            h.save_card("chosen-card", redirected.join("protected.json"))
                .await,
            Err(TransferError::Save)
        ));
        assert_eq!(
            std::fs::read(paths.support.join("protected.json")).unwrap(),
            b"must remain untouched"
        );
    }
    assert_eq!(database_rows(&paths), before);
    assert_eq!(h.export_card("chosen-card").await.unwrap(), document);
    runtime.shutdown().await.unwrap();
}

async fn companion_after_reimport(h: &RuntimeHandle) -> StoredCard {
    let mut document = json!({
        "spec":"chara_card_v2", "spec_version":"2.0",
        "data":{"name":"Hiyori", "description":"Companion test card",
            "extensions":{"airi":{"version":"1", "outfits":[]}}}
    });
    let created = h.create_card("Hiyori", document.to_string()).await.unwrap();
    assert_eq!(created.name, "Hiyori");
    assert_eq!(
        h.cards().await.unwrap().as_slice(),
        std::slice::from_ref(&created)
    );
    let original = h.card(&created.id).await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&original.document).unwrap(),
        document
    );
    document["data"]["name"] = json!("Hiyori Updated");
    document["data"]["description"] = json!("Updated description");
    document["data"]["extensions"]["airi"]["outfits"] = json!([{
        "id":"winter-coat", "name":"Winter Coat", "defaultEnabled":false,
        "meshes":["coat_mesh"], "expressions":{"warm_smile":0.8}
    }]);
    let edited = h
        .update_card_if_unchanged(original, "Hiyori Updated", document.to_string())
        .await
        .unwrap();
    assert_eq!(edited.id, created.id);
    assert_eq!(
        h.card_metadata(&edited.id).await.unwrap(),
        CardMetadata::default()
    );
    let flags = CardMetadata {
        liked: true,
        bookmarked: true,
    };
    assert_eq!(h.set_card_metadata(&edited.id, flags).await.unwrap(), flags);
    let saved = h
        .set_card_outfit_if_unchanged(edited, "winter-coat")
        .await
        .unwrap();
    assert_eq!(saved.id, created.id);
    document["data"]["extensions"]["airi"]["outfits"][0]["defaultEnabled"] = json!(true);
    let exported = h.export_card(&saved.id).await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&exported).unwrap(), document);
    let import = CardImport::from_json_input(exported).unwrap();
    let CardImportOutcome::Renamed(copy) = h.import_card(import).await.unwrap() else {
        panic!("importing the edited document must resolve the name collision");
    };
    assert_ne!(copy.id, saved.id);
    assert_eq!(copy.name, "Hiyori Updated (2)");
    document["data"]["name"] = json!("Hiyori Updated (2)");
    assert_eq!(
        serde_json::from_str::<Value>(&copy.document).unwrap(),
        document
    );
    assert_eq!(
        h.card_metadata(&copy.id).await.unwrap(),
        CardMetadata::default()
    );

    let first = h.cards_page(1, None).await.unwrap();
    assert!(first.next.is_some());
    let second = h.cards_page(1, first.next).await.unwrap();
    assert!(second.next.is_none());
    assert_eq!(first.records.len(), 1);
    assert_eq!(second.records.len(), 1);
    let pages = [&first.records[0], &second.records[0]];
    assert!(pages == [&copy, &saved] || pages == [&saved, &copy]);
    assert!(h.delete_card(&copy.id).await.unwrap());
    assert!(!h.delete_card(&copy.id).await.unwrap());
    assert_eq!(h.card_metadata(&saved.id).await.unwrap(), flags);
    saved
}

async fn launch_with_existing_library(h: &RuntimeHandle) -> String {
    let mut events = h.subscribe();
    let id = h.commit_starter("default", "Starter Anima").await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !matches!(
            events.recv().await.unwrap(),
            AppEvent::Core(anima_core::CoreEvent::SettingsChanged { key }) if key == OnboardingSettings::KEY
        ) {}
    }).await.expect("setup completion must invalidate the saved wizard state");
    let flags = h.settings::<OnboardingSettings>().await.unwrap();
    assert!(flags.completed && !flags.skipped);
    assert_eq!(
        h.settings::<CardsSettings>().await.unwrap().active_card_id,
        id
    );
    assert_eq!(
        h.card_document(&id).await.unwrap().unwrap().name(),
        "Starter Anima"
    );

    assert!(h.model_catalog(None).await.unwrap().choices.is_empty());
    let descriptor = serde_json::from_value(json!({
        "id":"vrm-hiyori", "name":"Hiyori VRM", "format":"vrm",
        "source":"local", "file":"hiyori.vrm", "url":""
    }))
    .unwrap();
    h.update::<StageModelSettings>(move |s| s.catalog.push(descriptor))
        .await
        .unwrap();
    let missing = h
        .model_catalog(Some("does-not-exist".into()))
        .await
        .unwrap();
    assert_eq!(missing.selected_id, "does-not-exist");
    assert!(missing.selected.is_none());
    let catalog = h.model_catalog(Some("vrm-hiyori".into())).await.unwrap();
    assert_eq!(
        catalog.choices,
        [(
            String::from("vrm-hiyori"),
            String::from("Hiyori VRM"),
            anima_types::CatalogFormat::Vrm,
        )]
    );
    let resolved = catalog.selected.unwrap();
    assert_eq!(resolved.name, "Hiyori VRM");
    assert!(resolved.target.supports_outfits());
    id
}

async fn png_from_character_sticker(h: &RuntimeHandle, character: &str) -> Vec<u8> {
    let mut file = Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 1, image::Rgba([80, 120, 255, 192]))
        .write_to(&mut file, image::ImageFormat::Png)
        .unwrap();
    let png = file.into_inner();
    let sticker = h
        .put_sticker(StickerPut {
            id: "stk-wave".into(),
            name: "Wave".into(),
            label: Some("Friendly Wave".into()),
            character_id: Some(character.into()),
            mime_type: Some("image/png".into()),
            expected_updated_at: None,
            data: png.clone(),
        })
        .await
        .unwrap();
    assert_eq!(sticker.id, "stk-wave");
    assert_eq!(sticker.size, png.len() as u64);
    assert_eq!(sticker.label.as_deref(), Some("Friendly Wave"));
    assert_eq!(
        h.list_stickers().await.unwrap().as_slice(),
        std::slice::from_ref(&sticker)
    );
    let stored = h.get_sticker(&sticker.id).await.unwrap().unwrap();
    assert_eq!(stored.character_id.as_deref(), Some(character));
    assert_eq!(stored.data, png);
    assert!(h
        .delete_sticker(&sticker.id, sticker.updated_at)
        .await
        .unwrap());
    assert!(!h
        .delete_sticker(&sticker.id, sticker.updated_at)
        .await
        .unwrap());
    assert!(h.list_stickers().await.unwrap().is_empty());
    stored.data
}

#[tokio::test]
async fn card_reimport_setup_and_vault_replay_keep_companions_and_inline_media_distinct() {
    use base64::Engine;
    const PRIVATE: &str = "private-setup-marker";
    let sparse_strip = json!({"buttons":[{"id":"caption", "enabled":true}]});
    let (_root, paths, source) = fixture(|db, _| {
        let settings = anima_store::SettingsRepo::new(db.clone());
        settings
            .set(
                OnboardingSettings::KEY,
                &json!({
                    "onboarding/v3-skipped":true,
                    "vendor":{"apiKey":PRIVATE, "model":"portable-model"}
                }),
            )
            .unwrap();
        settings
            .set(ControlStripSettings::KEY, &sparse_strip)
            .unwrap();
    });
    let stored_setting = |paths: &ProfilePaths, key: &str| -> Value {
        let raw: String = read_connection(paths)
            .query_row("select value from settings where key=?1", [key], |row| {
                row.get(0)
            })
            .unwrap();
        serde_json::from_str(&raw).unwrap()
    };
    let h = source.handle();
    let card = companion_after_reimport(&h).await;
    assert!(h.settings::<OnboardingSettings>().await.unwrap().skipped);
    let starter = launch_with_existing_library(&h).await;
    assert_ne!(card.id, starter);

    // The original character, not the newly active starter, owns this conversation.
    let png = png_from_character_sticker(&h, &card.id).await;
    let content = format!(
        "Look at this pic: data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&png)
    );
    let mut chat = session("sess-vault", 101);
    chat.metadata = json!({"characterId":card.id, "universeId":"winter"});
    let picture = message(&chat.id, "picture", &content, 0);
    let snapshot = jsonl(&chat, std::slice::from_ref(&picture));
    assert_eq!(
        h.import_session(snapshot.clone()).await.unwrap().status,
        ImportStatus::Applied
    );
    let scope = MemoryScope::new(Some(&card.id), Some("winter")).unwrap();
    let summary = StoredSummary {
        id: "snow-day".into(),
        day: "2026-12-16".into(),
        content: "First snow".into(),
        source_session_ids: vec![chat.id.clone()],
        token_estimate: 12,
        created_at: 102,
        character_id: Some(card.id.clone()),
        universe_id: Some("winter".into()),
    };
    h.upsert_summaries(scope.clone(), vec![summary.clone()])
        .await
        .unwrap();
    let journal = h
        .append_journal(
            scope.clone(),
            anima_core::memory::JournalKind::Milestone,
            "First snow together".into(),
            None,
        )
        .await
        .unwrap();
    let status = h.vault_status().await.unwrap();
    let count = |id: &str| {
        status
            .stats
            .domains
            .iter()
            .find(|row| row.id == id)
            .unwrap()
            .count
    };
    assert_eq!(
        (
            count("characters"),
            count("chats"),
            status.rows.messages,
            status.rows.summaries,
            status.rows.journal_entries
        ),
        (2, 1, 1, 1, 1)
    );
    assert!(matches!(
        ArchiveSelection::try_from_domains(&["providers"]),
        Err(TransferError::UnsupportedDomain)
    ));
    let archive = h.collect_vault(ArchiveSelection::default()).await.unwrap();
    assert!(stored_setting(&paths, OnboardingSettings::KEY)["vendor"]["apiKey"] == PRIVATE);
    assert!(!archive
        .windows(PRIVATE.len())
        .any(|bytes| bytes == PRIVATE.as_bytes()));
    let review = h.inspect_vault(archive.clone()).await.unwrap();
    let report = review.report();
    assert_eq!(report.format, "airi-vault");
    assert!(!report.includes_secrets);
    assert_eq!((report.session_count, report.message_count), (1, 1));

    // A stage selection made while reviewing a backup wins over the saved snapshot.
    let selected_id = card.id.clone();
    h.update::<CardsSettings>(move |s| s.active_card_id = selected_id)
        .await
        .unwrap();
    let local = h.select_card_model(&card.id, "vrm-hiyori").await.unwrap();
    let selection: Value = serde_json::from_str(&local.document).unwrap();
    assert_eq!(
        selection["data"]["extensions"]["airi"]["active_state"]["displayModelId"],
        "vrm-hiyori"
    );
    let kept = h
        .apply_vault(review, ImportDecision::Confirm)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            kept.sessions_inserted,
            kept.sessions_skipped,
            kept.messages_inserted,
            kept.messages_skipped
        ),
        (0, 1, 0, 1)
    );
    assert_eq!(
        (kept.summaries_inserted, kept.journal_entries_inserted),
        (0, 0)
    );
    assert_eq!(
        h.settings::<CardsSettings>().await.unwrap().active_card_id,
        card.id
    );
    assert_eq!(h.card(&card.id).await.unwrap(), Some(local));

    let scrub = h.scrub_media(ScrubDecision::Backup).await.unwrap().unwrap();
    assert_eq!(
        (
            scrub.images_found,
            scrub.bytes_extracted,
            scrub.sessions_scanned
        ),
        (1, png.len() as u64, 1)
    );
    let backup = std::path::Path::new(scrub.backup_path.as_deref().unwrap());
    assert!(backup.is_file());
    assert_eq!(backup.parent().unwrap(), paths.data.join("scrub-backups"));
    let bytes = std::fs::read(backup).unwrap();
    assert!(!bytes
        .windows(PRIVATE.len())
        .any(|b| b == PRIVATE.as_bytes()));
    let messages: Vec<StoredMessage> =
        serde_json::from_slice(&zip_files(&bytes)["chats/messages.json"]).unwrap();
    assert_eq!(messages, [picture]);
    let image = std::fs::read_dir(paths.data.join("scrubbed"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(std::fs::read(image.path()).unwrap(), png);
    let rewritten = h.history(&chat.id).await.unwrap();
    assert_eq!(
        rewritten[0].content,
        format!(
            "Look at this pic: ![image](airi-asset://{})",
            image.file_name().to_str().unwrap()
        )
    );
    let repeat = h
        .scrub_media(ScrubDecision::WithoutBackup)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            repeat.images_found,
            repeat.bytes_extracted,
            repeat.backup_path
        ),
        (0, 0, None)
    );
    assert_eq!(h.history(&chat.id).await.unwrap(), rewritten);
    source.shutdown().await.unwrap();

    // The same bytes, independently reviewed in an empty profile, restore the
    // original selection and message rather than the later edit or local link.
    let (_fresh, paths, destination) = fixture(|_, _| {});
    let target = destination.handle();
    let review = target.inspect_vault(archive).await.unwrap();
    let applied = target
        .apply_vault(review, ImportDecision::Confirm)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            applied.sessions_inserted,
            applied.messages_inserted,
            applied.summaries_inserted,
            applied.journal_entries_inserted
        ),
        (1, 1, 1, 1)
    );
    destination.shutdown().await.unwrap();
    let reopened = Runtime::open(paths.clone()).unwrap();
    let h = reopened.handle();
    // A sparse legacy button is editable without rewriting its stored metadata.
    let strip = h.control_strip_for_edit().await.unwrap();
    assert_eq!(strip.buttons.len(), 1);
    assert_eq!(strip.buttons[0].id, "caption");
    assert!(strip.buttons[0].enabled);
    assert_eq!(
        stored_setting(&paths, ControlStripSettings::KEY),
        sparse_strip
    );
    let setup = stored_setting(&paths, OnboardingSettings::KEY);
    assert_eq!(setup["vendor"]["model"], "portable-model");
    assert!(setup["vendor"].get("apiKey").is_none());
    assert_eq!(
        h.settings::<CardsSettings>().await.unwrap().active_card_id,
        starter
    );
    assert_eq!(
        h.commit_starter("default", "Do not duplicate")
            .await
            .unwrap(),
        starter
    );
    assert_eq!(
        h.card_document(&starter).await.unwrap().unwrap().name(),
        "Starter Anima"
    );
    assert_eq!(h.card(&card.id).await.unwrap().as_ref(), Some(&card));
    assert_eq!(
        h.settings::<StageModelSettings>().await.unwrap().catalog[0].format,
        anima_types::CatalogFormat::Vrm
    );
    assert_eq!(h.export_session(&chat.id).await.unwrap(), snapshot);
    assert_eq!(h.summaries(scope.clone(), None).await.unwrap(), [summary]);
    let entries = h
        .search_journal(scope, "", None, Default::default())
        .await
        .unwrap()
        .entries;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, journal);
    assert_eq!(entries[0].content, "First snow together");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn typed_selection_exports_only_requested_domains_with_sanitized_settings() {
    let (temp, paths, runtime) = fixture(seed_vault);
    let h = runtime.handle();
    let mut selection = ArchiveSelection::default();
    selection.set(ArchiveDomain::Memory, false);
    selection.set(ArchiveDomain::Characters, false);
    let bytes = h.collect_vault(selection).await.unwrap();
    let entries = zip_files(&bytes);
    assert_eq!(
        entries.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "chats/messages.json",
            "chats/sessions.json",
            "manifest.json",
            "settings/settings.json"
        ]
    );
    let manifest: Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
    assert_eq!(manifest["domains"], json!(["chats"]));
    assert_eq!(manifest["includes_secrets"], false);
    let settings: Value = serde_json::from_slice(&entries["settings/settings.json"]).unwrap();
    let general = settings
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "settings/general")
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(general["value"].as_str().unwrap()).unwrap(),
        json!({"language":"fr","nested":{"safe":42}})
    );
    for marker in [
        "provider-secret-marker",
        "private-provider-marker",
        "credential-secret-marker",
        "discord-secret-marker",
        "nested-secret-marker",
        "private-server-marker",
        "mcp-secret-marker",
        "rollback-secret-marker",
    ] {
        assert!(
            !bytes.windows(marker.len()).any(|b| b == marker.as_bytes()),
            "leaked {marker}"
        );
    }
    let source_before = database_rows(&paths);
    let output = temp.path().join("chosen.zip");
    h.save_vault(selection, output.clone()).await.unwrap();
    let saved = std::fs::read(&output).unwrap();
    let imported = h.inspect_vault_file(output).await.unwrap();
    assert_eq!(imported.bytes(), saved.as_slice());
    assert_eq!(database_rows(&paths), source_before);
    runtime.shutdown().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn profile_card_symlinks_do_not_export_files_outside_the_profile() {
    let (temp, paths, runtime) = fixture(|_, paths| {
        std::fs::create_dir_all(paths.data.join("cards")).unwrap();
    });
    let external = temp.path().join("not-profile-cards");
    std::fs::create_dir(&external).unwrap();
    std::fs::write(
        external.join("private.json"),
        br#"{"name":"outside-profile-marker"}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(&external, paths.data.join("cards/redirected")).unwrap();
    let bytes = runtime
        .handle()
        .collect_vault(ArchiveSelection::default())
        .await
        .unwrap();
    assert!(!bytes
        .windows("outside-profile-marker".len())
        .any(|b| b == b"outside-profile-marker"));
    assert!(!zip_files(&bytes).contains_key("characters/cards/private.json"));
    std::fs::remove_file(paths.data.join("cards/redirected")).unwrap();
    std::fs::remove_dir(paths.data.join("cards")).unwrap();
    std::os::unix::fs::symlink(&external, paths.data.join("cards")).unwrap();
    let bytes = runtime
        .handle()
        .collect_vault(ArchiveSelection::default())
        .await
        .unwrap();
    assert!(!zip_files(&bytes).contains_key("characters/cards/private.json"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn selection_rejects_empty_unknown_and_secret_domains_and_preserves_order() {
    let (_temp, paths, runtime) = fixture(seed_vault);
    let h = runtime.handle();
    for domains in [
        vec![],
        vec!["providers"],
        vec!["chats", "providers"],
        vec!["backgrounds"],
        vec!["chats", "unknown"],
        vec!["Chats"],
        vec!["backup"],
        vec!["credentials"],
    ] {
        assert!(ArchiveSelection::try_from_domains(&domains).is_err());
    }
    let mut selection = ArchiveSelection::default();
    selection.set(ArchiveDomain::Memory, false);
    selection.set(ArchiveDomain::Characters, false);
    selection.set(ArchiveDomain::Memory, true);
    selection.set(ArchiveDomain::Characters, true);
    assert_eq!(
        selection.domains(),
        vec![
            ArchiveDomain::Characters,
            ArchiveDomain::Chats,
            ArchiveDomain::Memory
        ]
    );
    let files = zip_files(&h.collect_vault(selection).await.unwrap());
    assert!(files.contains_key("characters/sqlite_cards.json"));
    assert!(files.contains_key("chats/messages.json"));
    assert!(files.contains_key("memory/journal_entries.json"));
    for domain in [
        ArchiveDomain::Characters,
        ArchiveDomain::Chats,
        ArchiveDomain::Memory,
    ] {
        selection.set(domain, false);
    }
    let before = database_rows(&paths);
    assert!(matches!(
        h.collect_vault(selection).await,
        Err(TransferError::EmptySelection)
    ));
    assert_eq!(database_rows(&paths), before);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn inspection_is_read_only_cancel_is_noop_and_confirmation_restores_actual_rows() {
    let (_source_temp, source_paths, source) = fixture(seed_vault);
    let source_rows = database_rows(&source_paths);
    let bytes = source
        .handle()
        .collect_vault(ArchiveSelection::default())
        .await
        .unwrap();
    let original_jsonl = source
        .handle()
        .export_session("provided-session")
        .await
        .unwrap();
    let (_dest_temp, paths, dest) = fixture(|db, _| {
        db.with_connection(|conn| {
            conn.execute("insert into cards (id,name,document,created_at,updated_at) values ('foreign-card','Foreign','{}',1,1)", [])?;
            Ok(())
        }).unwrap();
    });
    let h = dest.handle();
    let before = database_rows(&paths);
    let inspection = h.inspect_vault(bytes.clone()).await.unwrap();
    assert_eq!(inspection.report().format, "airi-vault");
    assert_eq!(inspection.report().version, 1);
    assert_eq!(inspection.report().session_count, 1);
    assert_eq!(inspection.report().message_count, 2);
    assert!(!inspection.report().includes_secrets);
    assert_eq!(
        inspection.report().companion_names,
        ["File Hana", "SQLite Hana"]
    );
    assert_eq!(inspection.bytes(), bytes.as_slice());
    assert_eq!(database_rows(&paths), before);
    assert!(h
        .apply_vault(inspection, ImportDecision::Cancel)
        .await
        .unwrap()
        .is_none());
    assert_eq!(database_rows(&paths), before);
    let inspection = h.inspect_vault(bytes).await.unwrap();
    let report = h
        .apply_vault(inspection, ImportDecision::Confirm)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            report.sessions_inserted,
            report.messages_inserted,
            report.summaries_inserted,
            report.journal_entries_inserted
        ),
        (1, 2, 1, 1)
    );
    assert_eq!(
        report.applied,
        ["chats", "memory", "settings", "characters"]
    );
    assert_eq!(report.not_applied, ["characters"]);
    assert_eq!(
        h.export_session("provided-session").await.unwrap(),
        original_jsonl
    );
    let conn = read_connection(&paths);
    let scopes: (String,String,String,String) = conn.query_row("select s.character_id,s.universe_id,j.character_id,j.universe_id from summaries s,journal_entries j where s.id='summary-1' and j.id='journal-1'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(
        scopes,
        (
            "char-7".into(),
            "uni-3".into(),
            "char-7".into(),
            "uni-3".into()
        )
    );
    assert_eq!(
        conn.query_row("select count(*) from cards", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    let card: (String, String) = conn
        .query_row(
            "select name,document from cards where id='card-1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(card.0, "SQLite Hana");
    assert_eq!(
        serde_json::from_str::<Value>(&card.1).unwrap()["data"]["description"],
        "café"
    );
    let embedding: (String, String) = conn
        .query_row(
            "select content,vector from memory_embeddings where id='journal-1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(embedding.0, "Remember jasmine tea");
    assert_eq!(
        serde_json::from_str::<Vec<f32>>(&embedding.1).unwrap(),
        [0.25, -0.5]
    );
    assert_eq!(
        conn.query_row(
            "select chip_json from echo_chips where id='echo-1'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "{\"text\":\"tea\"}"
    );
    assert_eq!(
        conn.query_row("select count(*) from providers", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(conn.query_row("select count(*) from settings where key in ('settings/mcp','settings/credentials/openai')", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    let general: String = conn
        .query_row(
            "select value from settings where key='settings/general'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&general).unwrap(),
        json!({"language":"fr","nested":{"safe":42}})
    );
    assert_eq!(database_rows(&source_paths), source_rows);
    dest.shutdown().await.unwrap();
    source.shutdown().await.unwrap();
}

#[tokio::test]
async fn duplicate_vault_restore_keeps_existing_rows_and_unrelated_data() {
    let (_source_temp, _, source) = fixture(seed_vault);
    let bytes = source
        .handle()
        .collect_vault(ArchiveSelection::default())
        .await
        .unwrap();
    let (_dest_temp, paths, dest) = fixture(|db, _| {
        let local = jsonl(
            &session("provided-session", 999),
            &[message(
                "provided-session",
                "provided-user",
                "local wins",
                0,
            )],
        );
        sessions::import_jsonl(db, std::str::from_utf8(&local).unwrap()).unwrap();
        db.with_connection(|conn| {
            conn.execute_batch("insert into settings (key,value,updated_at) values ('settings/general','{\"language\":\"ja\"}',999);
                insert into summaries (id,day,content,created_at) values ('summary-1','2026-12-20','local summary',999);
                insert into cards (id,name,document,created_at,updated_at) values ('card-1','Local','{\"name\":\"Local\"}',999,999);")?;
            Ok(())
        }).unwrap();
    });
    let h = dest.handle();
    let first = h
        .apply_vault(
            h.inspect_vault(bytes.clone()).await.unwrap(),
            ImportDecision::Confirm,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            first.sessions_inserted,
            first.sessions_skipped,
            first.messages_inserted,
            first.messages_skipped
        ),
        (0, 1, 1, 1)
    );
    assert_eq!(first.summaries_inserted, 0);
    let after_first = database_rows(&paths);
    let second = h
        .apply_vault(
            h.inspect_vault(bytes).await.unwrap(),
            ImportDecision::Confirm,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            second.sessions_inserted,
            second.sessions_skipped,
            second.messages_inserted,
            second.messages_skipped
        ),
        (0, 1, 0, 2)
    );
    assert_eq!(
        (second.summaries_inserted, second.journal_entries_inserted),
        (0, 0)
    );
    assert_eq!(database_rows(&paths), after_first);
    let conn = read_connection(&paths);
    assert_eq!(
        conn.query_row(
            "select content from messages where id='provided-user'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "local wins"
    );
    assert_eq!(
        conn.query_row(
            "select content from summaries where id='summary-1'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "local summary"
    );
    assert_eq!(
        conn.query_row("select name from cards where id='card-1'", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "Local"
    );
    assert_eq!(
        conn.query_row(
            "select value from settings where key='settings/general'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "{\"language\":\"ja\"}"
    );
    dest.shutdown().await.unwrap();
    source.shutdown().await.unwrap();
}

#[tokio::test]
async fn provider_entries_are_rejected_even_when_the_manifest_denies_secrets() {
    let (_temp, paths, runtime) = fixture(seed_vault);
    let h = runtime.handle();
    let before = database_rows(&paths);
    let assert_private = |text: &str| {
        for marker in [
            "apiKey",
            "api_key",
            "hidden-provider",
            "do-not-leak",
            "private-provider-marker",
            "provider-secret-marker",
            "credential-secret-marker",
        ] {
            assert!(
                !text.contains(marker),
                "vault feedback exposed a credential field or value"
            );
        }
    };
    let export_error = ArchiveSelection::try_from_domains(&["providers"]).unwrap_err();
    assert!(matches!(export_error, TransferError::UnsupportedDomain));
    assert!(export_error.to_string().contains("providers"));
    assert_private(&format!("{export_error:?} {export_error}"));

    // A supported export from this same profile remains inspectable, not applied.
    let bytes = h.collect_vault(ArchiveSelection::default()).await.unwrap();
    let inspection = h.inspect_vault(bytes).await.unwrap();
    let report = inspection.report();
    assert_eq!((report.session_count, report.message_count), (1, 2));
    assert!(!report.includes_secrets);
    assert!(!report
        .domains
        .iter()
        .any(|domain| domain["id"] == "providers"));
    assert_private(&format!("{inspection:?} {report:?}"));
    assert!(h
        .apply_vault(inspection, ImportDecision::Cancel)
        .await
        .unwrap()
        .is_none());
    assert_eq!(database_rows(&paths), before);

    // Any credential signal must withhold the confirmation token, even if
    // valid new chat rows precede the hidden provider in the ZIP.
    let mut advertised = manifest();
    advertised["includes_secrets"] = json!(true);
    let mut marked_only = advertised.clone();
    marked_only["domains"] = json!([]);
    let mut provider_domain = manifest();
    provider_domain["domains"] = json!(["chats", "providers"]);
    let mut provider_count = manifest();
    provider_count["counts"] = json!({"providers":1});
    let providers = serde_json::to_vec(&json!([{
        "id":"hidden-provider", "kind":"open-ai-compatible", "enabled":true, "updated_at":1,
        "config":{"api_key":"do-not-leak", "apiKey":"do-not-leak"}
    }]))
    .unwrap();
    let mut mixed = one_session_files();
    mixed.push(("providers/providers.json", providers.clone()));
    for bytes in [
        pack(marked_only, vec![]),
        pack(advertised, one_session_files()),
        pack(provider_domain, one_session_files()),
        pack(provider_count, one_session_files()),
        pack(manifest(), mixed),
    ] {
        let error = h.inspect_vault(bytes).await.unwrap_err();
        assert!(matches!(error, TransferError::ContainsCredentials));
        assert_private(&format!("{error:?} {error}"));
        assert_eq!(database_rows(&paths), before);
    }
    for entry in ["backup/providers.json", "credentials/providers.json"] {
        let bytes = pack(manifest(), vec![(entry, providers.clone())]);
        let error = h.inspect_vault(bytes).await.unwrap_err();
        assert!(matches!(error, TransferError::InvalidArchive));
        assert_private(&format!("{error:?} {error}"));
        assert_eq!(database_rows(&paths), before);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn inspection_rejects_unsupported_versions_and_ambiguous_credential_markers() {
    let (_temp, paths, runtime) = fixture(seed_vault);
    let before = database_rows(&paths);
    for (field, value) in [
        ("format", json!(null)),
        ("format", json!(42)),
        ("format", json!("  ")),
        ("version", json!(2)),
        ("version", json!(257)),
        ("version", json!("1")),
        ("includes_secrets", json!("true")),
        ("includes_secrets", json!(null)),
        ("counts", json!({"providers":"1"})),
    ] {
        let mut header = manifest();
        header[field] = value;
        let bytes = pack(header, one_session_files());
        let error = runtime.handle().inspect_vault(bytes).await.unwrap_err();
        assert!(matches!(error, TransferError::InvalidArchive));
        assert!(error.to_string().contains("airi-vault"));
    }
    let mut clear = manifest();
    clear["counts"] = json!({"providers":0});
    let allowed = runtime
        .handle()
        .inspect_vault(pack(clear, one_session_files()))
        .await
        .unwrap();
    assert_eq!(allowed.report().session_count, 1);
    assert!(!allowed.report().includes_secrets);
    assert_eq!(database_rows(&paths), before);
    runtime.shutdown().await.unwrap();
}
#[tokio::test]
async fn corrupt_archives_and_late_domain_failures_leave_every_table_unchanged() {
    let (_temp, paths, runtime) = fixture(seed_vault);
    let h = runtime.handle();
    let before = database_rows(&paths);
    for short in [vec![0], vec![0, 1], vec![0, 1, 2]] {
        assert!(matches!(
            h.inspect_vault(short).await,
            Err(TransferError::InvalidArchive)
        ));
    }
    let good = pack(manifest(), one_session_files());
    let mut tampered = good.clone();
    tampered[0] ^= 0xff;
    let mut wrong_format = manifest();
    wrong_format["format"] = json!("another-format");
    for bytes in [
        Vec::new(),
        b"not a zip".to_vec(),
        good[..good.len() - 5].to_vec(),
        tampered,
        pack(wrong_format, one_session_files()),
        vault::zip_stored(&[("chats/sessions.json", b"[]")]).unwrap(),
        vault::zip_stored(&[("manifest.json", b"{not json")]).unwrap(),
        pack(json!({"version":1}), one_session_files()),
    ] {
        assert!(h.inspect_vault(bytes).await.is_err());
        assert_eq!(database_rows(&paths), before);
    }
    for (entry, invalid) in [
        ("chats/sessions.json", b"bad".to_vec()),
        ("memory/summaries.json", b"[{}]".to_vec()),
        (
            "settings/settings.json",
            br#"[{"key":"settings/theme","value":"{not json"}]"#.to_vec(),
        ),
        ("characters/sqlite_cards.json", b"[{}]".to_vec()),
    ] {
        let mut files = one_session_files();
        if let Some(existing) = files.iter_mut().find(|(name, _)| *name == entry) {
            existing.1 = invalid;
        } else {
            files.push((entry, invalid));
        }
        let bytes = pack(manifest(), files);
        if let Ok(inspection) = h.inspect_vault(bytes).await {
            assert!(h
                .apply_vault(inspection, ImportDecision::Confirm)
                .await
                .is_err());
        }
        assert_eq!(
            database_rows(&paths),
            before,
            "partial apply before invalid {entry}"
        );
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_typed_settings_roll_back_confirmed_archive_and_leave_profile_readable() {
    use anima_core::settings::{ThemeSettings, UserProfileSettings};

    let (_temp, paths, runtime) = fixture(|db, _| {
        seed_chat(db);
    });
    let h = runtime.handle();
    let before = database_rows(&paths);
    let mut events = h.subscribe();
    for (key, value) in [
        ("settings/theme", json!({"dark": "off"})),
        ("settings/theme", json!([])),
        ("settings/captions", json!({"layoutMode":{"single":null}})),
        (
            ControlStripSettings::KEY,
            json!({"buttons":[{"id":"caption","enabled":"true"}]}),
        ),
        (
            ControlStripSettings::KEY,
            json!({"buttons":[{"id":"caption","label":42}]}),
        ),
        (
            ControlStripSettings::KEY,
            json!({"buttons":[{"enabled":true}]}),
        ),
        (
            "settings/user-profile",
            json!(r#"{"voiceProfileId":"private:voice"}"#),
        ),
    ] {
        let mut files = one_session_files();
        files.push((
            "settings/settings.json",
            serde_json::to_vec(&json!([
                {"key":"settings/general","value":{"language":"fr"}},
                {"key":key,"value":value}
            ]))
            .unwrap(),
        ));
        let inspection = h.inspect_vault(pack(manifest(), files)).await.unwrap();
        let error = h
            .apply_vault(inspection, ImportDecision::Confirm)
            .await
            .unwrap_err();
        assert!(matches!(error, TransferError::InvalidArchive));
        assert!(!format!("{error:?} {error}").contains("private:voice"));
        assert_eq!(database_rows(&paths), before);
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
    }
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    let h = reopened.handle();
    assert!(h.saved_settings::<ThemeSettings>().await.unwrap().is_none());
    assert!(h
        .saved_settings::<UserProfileSettings>()
        .await
        .unwrap()
        .is_none());
    assert!(h.session("incoming").await.unwrap().is_none());
    assert_eq!(
        h.history("provided-session").await.unwrap()[1].content,
        "Bring a blanket."
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn restore_validates_only_inserted_settings_and_preserves_unknown_extension_data() {
    use anima_core::settings::ThemeSettings;

    let (_temp, paths, runtime) = fixture(|_, _| {});
    let h = runtime.handle();
    let mut files = one_session_files();
    files.push(("settings/settings.json", serde_json::to_vec(&json!([
        {"key":"settings/theme","value":{"dark":"off"}},
        {"key":"settings/general","value":{"language":"fr","extension":{"visible":42,"token":"private"}}}
    ])).unwrap()));
    let inspection = h.inspect_vault(pack(manifest(), files)).await.unwrap();
    // Another editor saves a valid local theme between inspection and confirmation.
    h.update::<ThemeSettings>(|theme| theme.dark = false)
        .await
        .unwrap();
    let report = h
        .apply_vault(inspection, ImportDecision::Confirm)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(report.sessions_inserted, 1);
    assert!(!h.settings::<ThemeSettings>().await.unwrap().dark);
    let raw: String = read_connection(&paths)
        .query_row(
            "select value from settings where key='settings/general'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&raw).unwrap(),
        json!({"language":"fr","extension":{"visible":42}})
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn sql_failure_after_valid_domains_rolls_back_the_entire_vault() {
    let (_temp, paths, runtime) = fixture(|db, _| {
        db.with_connection(|conn| {
            conn.execute_batch("create trigger deny_card before insert on cards begin select raise(abort,'fixture rejection'); end;")?;
            Ok(())
        }).unwrap();
    });
    let h = runtime.handle();
    let mut files = one_session_files();
    files.push((
        "settings/settings.json",
        serde_json::to_vec(
            &json!([{"key":"settings/general","value":{"language":"fr"},"updated_at":1}]),
        )
        .unwrap(),
    ));
    files.push((
        "characters/sqlite_cards.json",
        serde_json::to_vec(
            &json!([{"id":"card","name":"Card","document":"{}","created_at":1,"updated_at":1}]),
        )
        .unwrap(),
    ));
    let inspection = h.inspect_vault(pack(manifest(), files)).await.unwrap();
    let before = database_rows(&paths);
    assert!(h
        .apply_vault(inspection, ImportDecision::Confirm)
        .await
        .is_err());
    assert_eq!(database_rows(&paths), before);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn vault_byte_limit_is_inclusive_for_inspect_files_and_collect() {
    let mut header = manifest();
    header["padding"] = json!("");
    let base = pack(header.clone(), one_session_files());
    header["padding"] = json!("x".repeat(VAULT_MAX_BYTES - base.len()));
    let exact = pack(header, one_session_files());
    assert_eq!(exact.len(), VAULT_MAX_BYTES);
    let (temp, paths, runtime) = fixture(|_, _| {});
    let h = runtime.handle();
    let inspection = h.inspect_vault(exact.clone()).await.unwrap();
    assert_eq!(inspection.bytes(), exact);
    assert_eq!(
        h.apply_vault(inspection, ImportDecision::Confirm)
            .await
            .unwrap()
            .unwrap()
            .sessions_inserted,
        1
    );
    let path = temp.path().join("exact.zip");
    std::fs::write(&path, &exact).unwrap();
    assert_eq!(
        h.inspect_vault_file(path.clone()).await.unwrap().bytes(),
        exact
    );
    let before = database_rows(&paths);
    let mut too_large = exact;
    too_large.push(0);
    assert!(matches!(
        h.inspect_vault(too_large).await,
        Err(TransferError::TooLarge {
            limit: VAULT_MAX_BYTES
        })
    ));
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(VAULT_MAX_BYTES as u64 + 1)
        .unwrap();
    assert!(matches!(
        h.inspect_vault_file(path).await,
        Err(TransferError::TooLarge {
            limit: VAULT_MAX_BYTES
        })
    ));
    assert_eq!(database_rows(&paths), before);
    runtime.shutdown().await.unwrap();

    for overflow in [0, 1] {
        let (large_temp, _, large) = fixture(|db, _| {
            sessions::import_jsonl(
                db,
                std::str::from_utf8(&jsonl(
                    &session("large", 1),
                    &[message("large", "large-message", "", 0)],
                ))
                .unwrap(),
            )
            .unwrap();
            let base = vault::collect_archive(
                db,
                &[],
                vault::VaultSelection {
                    characters: false,
                    chats: true,
                    memory: false,
                    providers: false,
                },
            )
            .unwrap()
            .len();
            db.with_connection(|conn| {
                conn.execute(
                    "update messages set content=?1 where id='large-message'",
                    ["x".repeat(VAULT_MAX_BYTES - base + overflow)],
                )?;
                Ok(())
            })
            .unwrap();
        });
        let selection = ArchiveSelection::try_from_domains(&["chats"]).unwrap();
        let result = large.handle().collect_vault(selection).await;
        if overflow == 0 {
            assert_eq!(result.unwrap().len(), VAULT_MAX_BYTES);
        } else {
            assert!(matches!(
                result,
                Err(TransferError::TooLarge {
                    limit: VAULT_MAX_BYTES
                })
            ));
            let output = large_temp.path().join("must-not-save.zip");
            assert!(large
                .handle()
                .save_vault(selection, output.clone())
                .await
                .is_err());
            assert!(!output.exists());
        }
        large.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn vault_status_hides_provider_rows_and_preserves_component_counts() {
    let (_temp, _, runtime) = fixture(seed_vault);
    let status = runtime.handle().vault_status().await.unwrap();
    let domain = |id: &str| {
        status
            .stats
            .domains
            .iter()
            .find(|domain| domain.id == id)
            .unwrap()
    };
    assert_eq!(domain("characters").count, 2);
    assert_eq!(domain("chats").count, 1);
    assert_eq!(domain("memory").count, 3);
    assert_eq!(
        (
            status.rows.messages,
            status.rows.summaries,
            status.rows.journal_entries
        ),
        (2, 1, 1)
    );
    assert_eq!(status.stats.domains.len(), 3);
    assert!(!status
        .stats
        .domains
        .iter()
        .any(|domain| domain.id == "providers"));
    assert_eq!(status.stats.total_count, 6);
    assert_eq!(
        status.stats.total_bytes,
        status
            .stats
            .domains
            .iter()
            .map(|domain| domain.bytes)
            .sum::<u64>()
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn scrub_cancel_backup_and_repeat_preserve_real_image_bytes_and_ledger() {
    use base64::Engine;
    let first: Vec<u8> = (0..128).collect();
    let second = vec![255; 96];
    let original = format!(
        "prefix data:image/png;base64,{} between data:image/webp;base64,{} suffix",
        base64::engine::general_purpose::STANDARD.encode(&first),
        base64::engine::general_purpose::STANDARD.encode(&second)
    );
    let (_temp, paths, runtime) = fixture(|db, paths| {
        seed_vault(db, paths);
        db.with_connection(|conn| {
            conn.execute(
                "update messages set content=?1 where id='provided-user'",
                [&original],
            )?;
            Ok(())
        })
        .unwrap();
    });
    let h = runtime.handle();
    let before = database_rows(&paths);
    assert!(h
        .scrub_media(ScrubDecision::Cancel)
        .await
        .unwrap()
        .is_none());
    assert_eq!(database_rows(&paths), before);
    assert!(!paths.data.join("scrubbed").exists());
    let report = h.scrub_media(ScrubDecision::Backup).await.unwrap().unwrap();
    assert_eq!(
        (
            report.images_found,
            report.bytes_extracted,
            report.sessions_scanned
        ),
        (2, 224, 1)
    );
    let backup_path = report.backup_path.as_ref().unwrap();
    let backup = std::fs::read(backup_path).unwrap();
    assert!(!backup
        .windows("provider-secret-marker".len())
        .any(|b| b == b"provider-secret-marker"));
    let files = zip_files(&backup);
    assert!(!files.keys().any(|name| name.starts_with("providers/")));
    let messages: Vec<StoredMessage> =
        serde_json::from_slice(&files["chats/messages.json"]).unwrap();
    assert_eq!(
        messages
            .iter()
            .find(|message| message.id == "provided-user")
            .unwrap()
            .content,
        original
    );
    let conn = read_connection(&paths);
    let content: String = conn
        .query_row(
            "select content from messages where id='provided-user'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let names: Vec<&str> = content
        .split("airi-asset://")
        .skip(1)
        .map(|part| part.split(')').next().unwrap())
        .collect();
    assert_eq!(names.len(), 2);
    assert_eq!(
        content,
        format!(
            "prefix ![image](airi-asset://{}) between ![image](airi-asset://{}) suffix",
            names[0], names[1]
        )
    );
    assert_eq!(
        std::fs::read(paths.data.join("scrubbed").join(names[0])).unwrap(),
        first
    );
    assert_eq!(
        std::fs::read(paths.data.join("scrubbed").join(names[1])).unwrap(),
        second
    );
    let saved_backup: String = conn
        .query_row("select backup_path from scrub_runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(&saved_backup, backup_path);
    let repeated = h
        .scrub_media(ScrubDecision::WithoutBackup)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            repeated.images_found,
            repeated.bytes_extracted,
            repeated.sessions_scanned,
            repeated.backup_path
        ),
        (0, 0, 0, None)
    );
    assert_eq!(
        conn.query_row("select count(*) from scrub_runs", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        std::fs::read_dir(paths.data.join("scrub-backups"))
            .unwrap()
            .count(),
        1
    );
    runtime.shutdown().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn redirected_scrub_destinations_leave_history_and_external_files_untouched() {
    let (temp, paths, runtime) = fixture(|_, _| {});
    let h = runtime.handle();
    let image = format!("data:image/png;base64,{}", "A".repeat(128));
    let messages = [message("s", "m", &image, 0)];
    h.import_session(jsonl(&session("s", 1), &messages))
        .await
        .unwrap();
    let before = database_rows(&paths);
    let external = temp.path().join("external");
    std::fs::create_dir(&external).unwrap();
    for name in ["scrubbed", "scrub-backups"] {
        let link = paths.data.join(name);
        std::os::unix::fs::symlink(&external, &link).unwrap();
        assert!(matches!(
            h.scrub_media(ScrubDecision::Backup).await,
            Err(TransferError::Scrub)
        ));
        assert!(std::fs::read_dir(&external).unwrap().next().is_none());
        assert_eq!(database_rows(&paths), before);
        std::fs::remove_file(link).unwrap();
    }

    // Use the real content-addressed filename that a later extraction will reuse.
    h.scrub_media(ScrubDecision::WithoutBackup).await.unwrap();
    let asset = std::fs::read_dir(paths.data.join("scrubbed"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::remove_file(&asset).unwrap();
    let other = external.join("untouched.png");
    std::fs::write(&other, b"existing image").unwrap();
    std::os::unix::fs::symlink(&other, &asset).unwrap();
    let original = jsonl(&session("s", 2), &messages);
    h.import_session(original.clone()).await.unwrap();
    assert!(matches!(
        h.scrub_media(ScrubDecision::WithoutBackup).await,
        Err(TransferError::Scrub)
    ));
    assert_eq!(std::fs::read(other).unwrap(), b"existing image");
    assert_eq!(h.export_session("s").await.unwrap(), original);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_scrub_keeps_original_history_and_reports_completed_backup_privately() {
    let image = format!("before data:image/png;base64,{} after", "A".repeat(128));
    let original = jsonl(
        &session("media", 7),
        &[message("media", "image", &image, 0)],
    );
    let (_temp, paths, runtime) = fixture(|db, _| {
        sessions::import_jsonl(db, std::str::from_utf8(&original).unwrap()).unwrap();
        db.with_connection(|conn| {
            conn.execute_batch("create trigger deny_scrub before insert on scrub_runs begin select raise(abort,'private storage diagnostic'); end;")?;
            Ok(())
        }).unwrap();
    });
    let h = runtime.handle();
    let before = database_rows(&paths);
    let error = h.scrub_media(ScrubDecision::Backup).await.unwrap_err();
    let diagnostic = format!("{error:?} {error}");
    assert!(!diagnostic.contains("private storage diagnostic"));
    assert!(!diagnostic.contains(paths.data.to_str().unwrap()));
    let TransferError::ScrubAfterBackup { backup_path } = error else {
        panic!("the completed backup must remain locatable after a failed scrub");
    };
    assert_eq!(
        backup_path.parent().unwrap(),
        paths.data.join("scrub-backups")
    );
    let backup = h.inspect_vault_file(backup_path).await.unwrap();
    let files = zip_files(backup.bytes());
    let saved: Vec<StoredMessage> = serde_json::from_slice(&files["chats/messages.json"]).unwrap();
    assert_eq!(saved[0].content, image);
    assert_eq!(database_rows(&paths), before);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(
        reopened.handle().export_session("media").await.unwrap(),
        original
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn oversized_scrub_backup_and_failed_asset_directory_never_claim_success() {
    let (_temp, paths, runtime) = fixture(|db, _| {
        let bytes = jsonl(
            &session("large", 1),
            &[message("large", "m", &"x".repeat(VAULT_MAX_BYTES), 0)],
        );
        sessions::import_jsonl(db, std::str::from_utf8(&bytes).unwrap()).unwrap();
    });
    let before = database_rows(&paths);
    assert!(matches!(
        runtime.handle().scrub_media(ScrubDecision::Backup).await,
        Err(TransferError::TooLarge {
            limit: VAULT_MAX_BYTES
        })
    ));
    assert_eq!(database_rows(&paths), before);
    assert!(!paths.data.join("scrubbed").exists());
    assert!(!paths.data.join("scrub-backups").exists());
    runtime.shutdown().await.unwrap();
    let (_other, paths, runtime) = fixture(|_, paths| {
        std::fs::write(paths.data.join("scrubbed"), b"not a directory").unwrap();
    });
    let before = database_rows(&paths);
    assert!(matches!(
        runtime
            .handle()
            .scrub_media(ScrubDecision::WithoutBackup)
            .await,
        Err(TransferError::Scrub)
    ));
    assert_eq!(database_rows(&paths), before);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn vault_masks_opaque_arguments_and_preserves_safe_structured_arguments() {
    for (input, expected) in [
        (
            json!("runner --token opaque-argv-secret --port 9000"),
            json!("********"),
        ),
        (
            json!([
                "runner",
                "--token",
                "structured-argv-secret",
                "--port",
                "9000",
                "--api-key=${KEEP}"
            ]),
            json!([
                "runner",
                "--token",
                "********",
                "--port",
                "9000",
                "--api-key=${KEEP}"
            ]),
        ),
        (
            json!({"one":["--auth=map-argv-secret","--path","/safe/path"]}),
            json!({"one":["--auth=********","--path","/safe/path"]}),
        ),
        (
            json!(r#"["--token","json-argv-secret","--port","7000"]"#),
            json!(r#"["--token","********","--port","7000"]"#),
        ),
    ] {
        let (_temp, paths, runtime) = fixture(|db, _| {
            let settings = anima_store::SettingsRepo::new(db.clone());
            settings.set("settings/mcp/server-args", &input).unwrap();
            settings
                .set("settings/general", &json!({"language":"it","safe":42}))
                .unwrap();
        });
        let h = runtime.handle();
        let before = database_rows(&paths);
        let bytes = h
            .collect_vault(ArchiveSelection::try_from_domains(&["chats"]).unwrap())
            .await
            .unwrap();
        for marker in [
            "opaque-argv-secret",
            "structured-argv-secret",
            "map-argv-secret",
            "json-argv-secret",
        ] {
            assert!(!bytes.windows(marker.len()).any(|b| b == marker.as_bytes()));
        }
        let files = zip_files(&bytes);
        let settings: Vec<Value> =
            serde_json::from_slice(&files["settings/settings.json"]).unwrap();
        let arguments = settings
            .iter()
            .find(|row| row["key"] == "settings/mcp/server-args")
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(arguments["value"].as_str().unwrap()).unwrap(),
            expected
        );
        let general = settings
            .iter()
            .find(|row| row["key"] == "settings/general")
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(general["value"].as_str().unwrap()).unwrap(),
            json!({"language":"it","safe":42})
        );
        assert_eq!(database_rows(&paths), before);
        let (_dest_temp, dest_paths, dest) = fixture(|_, _| {});
        let dest_handle = dest.handle();
        dest_handle
            .apply_vault(
                dest_handle.inspect_vault(bytes).await.unwrap(),
                ImportDecision::Confirm,
            )
            .await
            .unwrap()
            .unwrap();
        let stored: String = read_connection(&dest_paths)
            .query_row(
                "select value from settings where key='settings/mcp/server-args'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&stored).unwrap(), expected);
        dest.shutdown().await.unwrap();
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn handcrafted_settings_are_sanitized_and_inspection_cannot_target_another_profile() {
    let (_a_temp, _, a) = fixture(|_, _| {});
    let (_b_temp, b_paths, b) = fixture(|_, _| {});
    let mut files = one_session_files();
    files.push(("settings/settings.json", serde_json::to_vec(&json!([
        {"key":"settings/credentials/openai","value":{"apiKey":"bad-key"}},
        {"key":"settings/mcp","value":{"server":{"env":{"ARBITRARY":"bad-env"}}}},
        {"key":"settings/general","value":{"language":"de","nested":{"safe":1,"authToken":"bad-token"}}},
        {"key":"settings/discord","value":"{\"enabled\":true,\"token\":\"bad-discord\"}"}
    ])).unwrap()));
    let bytes = pack(manifest(), files);
    let token = a.handle().inspect_vault(bytes.clone()).await.unwrap();
    let before = database_rows(&b_paths);
    assert!(matches!(
        b.handle().apply_vault(token, ImportDecision::Confirm).await,
        Err(TransferError::WrongProfile)
    ));
    assert_eq!(database_rows(&b_paths), before);
    let h = b.handle();
    h.apply_vault(
        h.inspect_vault(bytes).await.unwrap(),
        ImportDecision::Confirm,
    )
    .await
    .unwrap()
    .unwrap();
    let conn = read_connection(&b_paths);
    let settings = conn
        .prepare("select key,value from settings order by key")
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .collect::<Result<BTreeMap<_, _>, _>>()
        .unwrap();
    assert_eq!(settings.len(), 2);
    assert_eq!(
        serde_json::from_str::<Value>(&settings["settings/general"]).unwrap(),
        json!({"language":"de","nested":{"safe":1}})
    );
    assert_eq!(
        serde_json::from_str::<Value>(&settings["settings/discord"]).unwrap(),
        json!({"enabled":true})
    );
    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
}
