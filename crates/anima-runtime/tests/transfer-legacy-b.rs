// SPDX-License-Identifier: MIT
//! Legacy transfer/session export and archive behaviors through the local runtime API.

use anima_core::{sessions, vault};
use anima_runtime::sessions::{ForkPoint, SessionError};
use anima_runtime::transfer::{TransferError, VAULT_MAX_BYTES};
use anima_runtime::{ProfilePaths, Runtime, RuntimeHandle};
use anima_store::{StoredMessage, StoredSession};
use serde_json::{json, Value};

fn fixture() -> (tempfile::TempDir, ProfilePaths, Runtime, RuntimeHandle) {
    let temp = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(temp.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    (temp, paths, runtime, handle)
}

fn jsonl(session: &StoredSession, messages: &[StoredMessage]) -> Vec<u8> {
    let mut out = format!(
        "{{\"type\":\"session\",\"session\":{}}}\n",
        serde_json::to_string(session).unwrap()
    );
    for message in messages {
        out.push_str(&format!(
            "{{\"type\":\"message\",\"message\":{}}}\n",
            serde_json::to_string(message).unwrap()
        ));
    }
    out.into_bytes()
}

fn message(session: &str, id: &str, role: &str, content: &str, at: i64) -> StoredMessage {
    StoredMessage {
        id: id.into(),
        session_id: session.into(),
        role: role.into(),
        content: content.into(),
        created_at: at,
        metadata: json!({"index": at}),
    }
}

fn session(id: &str, revision: i64) -> StoredSession {
    StoredSession {
        id: id.into(),
        title: "Title".into(),
        created_at: 1,
        updated_at: revision,
        metadata: json!({"characterId":"char-1","universeId":"uni-1","extra":"keep"}),
    }
}

#[tokio::test]
async fn inspection_ignores_malformed_companion_names_and_nonnumeric_created_at() {
    let (_temp, _paths, runtime, h) = fixture();
    let bad_manifest = serde_json::to_vec(&json!({"format":"airi-vault","version":1,"created_at":"not-a-number","includes_secrets":false,"domains":["chats"]})).unwrap();
    let files = vec![("characters/manifest.json", b"\"not an array\"".to_vec())];
    let mut refs: Vec<(&str, &[u8])> = vec![("manifest.json", &bad_manifest)];
    for (name, data) in &files {
        refs.push((name, data));
    }
    let bytes = vault::zip_stored(&refs).unwrap();
    let report = h.inspect_vault(bytes).await.unwrap().report().clone();
    assert_eq!(report.format, "airi-vault");
    assert_eq!(report.created_at, None);
    assert!(report.companion_names.is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn export_rejects_blank_or_missing_sessions_and_never_returns_empty_jsonl() {
    let (_temp, _paths, runtime, h) = fixture();
    for id in ["", "  ", "\n\t", "missing"] {
        assert!(
            matches!(
                h.export_session(id).await,
                Err(TransferError::InvalidSession)
            ),
            "{id:?}"
        );
    }
    h.import_session(jsonl(
        &session("s1", 5),
        &[message("s1", "m1", "user", "hello", 1)],
    ))
    .await
    .unwrap();
    let bytes = h.export_session("s1").await.unwrap();
    assert!(!bytes.is_empty());
    assert!(std::str::from_utf8(&bytes)
        .unwrap()
        .trim()
        .contains("hello"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_save_leaves_no_destination_and_retry_saves_exact_bytes_once() {
    let (temp, _paths, runtime, h) = fixture();
    h.import_session(jsonl(
        &session("s1", 5),
        &[message("s1", "m1", "user", "hello", 1)],
    ))
    .await
    .unwrap();
    let expected = h.export_session("s1").await.unwrap();
    let missing_parent = temp.path().join("absent/export.jsonl");
    assert!(matches!(
        h.save_session("s1", missing_parent.clone()).await,
        Err(TransferError::Save)
    ));
    assert!(!missing_parent.exists());
    let destination = temp.path().join("s1.jsonl");
    assert_eq!(
        h.save_session("s1", destination.clone()).await.unwrap(),
        expected.len()
    );
    assert_eq!(std::fs::read(&destination).unwrap(), expected);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn exported_jsonl_records_parse_identity_messages_and_import_statuses() {
    let (_temp, _paths, runtime, h) = fixture();
    let header = session("sess-1", 9);
    let messages = vec![
        message("sess-1", "m1", "user", "alpha", 10),
        message("sess-1", "m2", "assistant", "beta", 20),
        message("sess-1", "m3", "user", "gamma", 30),
    ];
    let bytes = jsonl(&header, &messages);
    let first = h.import_session(bytes.clone()).await.unwrap();
    assert_eq!(first.status, sessions::ImportStatus::Applied);
    assert_eq!(first.status.as_str(), "applied");
    assert_eq!(first.revision, 9);
    assert_eq!(first.status, sessions::ImportStatus::Applied);
    // Duplicate status string and revision round trip.
    let duplicate = h.import_session(bytes.clone()).await.unwrap();
    assert_eq!(duplicate.status, sessions::ImportStatus::Duplicate);
    assert_eq!(duplicate.status.as_str(), "duplicate");
    assert_eq!(duplicate.revision, 9);
    assert_eq!(sessions::ImportStatus::Older.as_str(), "older");
    assert_eq!(sessions::ImportStatus::Conflict.as_str(), "conflict");

    let exported = h.export_session("sess-1").await.unwrap();
    assert!(matches!(
        h.import_session(b"not jsonl".to_vec()).await,
        Err(TransferError::InvalidJsonl)
    ));
    assert_eq!(h.export_session("sess-1").await.unwrap(), exported);
    let lines: Vec<Value> = std::str::from_utf8(&exported)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["type"], "session");
    assert_eq!(lines[0]["session"]["id"], "sess-1");
    assert_eq!(lines[0]["session"]["title"], "Title");
    assert_eq!(lines[0]["session"]["metadata"]["extra"], "keep");
    assert_eq!(lines[1]["type"], "message");
    assert_eq!(
        (
            lines[1]["message"]["role"].as_str(),
            lines[1]["message"]["content"].as_str(),
            lines[1]["message"]["created_at"].as_i64()
        ),
        (Some("user"), Some("alpha"), Some(10))
    );
    assert_eq!(lines[2]["message"]["content"], "beta");
    assert_eq!(lines[3]["message"]["content"], "gamma");
    let history = h.history("sess-1").await.unwrap();
    assert_eq!(
        history
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "beta", "gamma"]
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn forks_zero_all_and_beyond_bounds_copy_expected_messages_and_unknown_fails() {
    let (_temp, _paths, runtime, h) = fixture();
    let header = session("sess-edge", 5);
    let messages = vec![
        message("sess-edge", "m1", "user", "one", 10),
        message("sess-edge", "m2", "assistant", "two", 20),
    ];
    h.import_session(jsonl(&header, &messages)).await.unwrap();
    let zero = h
        .fork_session("sess-edge", ForkPoint::Prefix(0))
        .await
        .unwrap();
    assert_ne!(zero.id, "sess-edge");
    assert!(h.history(&zero.id).await.unwrap().is_empty());
    let full = h.fork_session("sess-edge", ForkPoint::All).await.unwrap();
    assert_ne!(full.id, "sess-edge");
    assert_eq!(h.history(&full.id).await.unwrap().len(), 2);
    let beyond = h
        .fork_session("sess-edge", ForkPoint::Prefix(999))
        .await
        .unwrap();
    assert_ne!(beyond.id, "sess-edge");
    assert_eq!(h.history(&beyond.id).await.unwrap().len(), 2);
    assert!(matches!(
        h.fork_session("unknown-session", ForkPoint::All).await,
        Err(SessionError::NotFound)
    ));
    assert!(matches!(
        h.export_session("unknown-session").await,
        Err(TransferError::InvalidSession)
    ));
    for id in [zero.id, full.id, beyond.id, "sess-edge".to_string()] {
        assert!(h.delete_session(&id).await.unwrap());
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn archive_payload_bounds_reject_blank_malformed_and_oversized_bytes() {
    let (_temp, _paths, runtime, h) = fixture();
    assert!(matches!(
        h.inspect_vault(Vec::new()).await,
        Err(TransferError::EmptyDocument)
    ));
    assert!(matches!(
        h.inspect_vault(b"not a zip".to_vec()).await,
        Err(TransferError::InvalidArchive)
    ));
    let oversized = vec![b'A'; VAULT_MAX_BYTES + 1];
    assert!(matches!(
        h.inspect_vault(oversized).await,
        Err(TransferError::TooLarge {
            limit: VAULT_MAX_BYTES
        })
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_import_export_keeps_verbatim_document_without_metadata_flags() {
    let (_temp, _paths, runtime, h) = fixture();
    let document = json!({
        "spec":"chara_card_v2","spec_version":"2.0",
        "data":{"name":"Hiyori","description":"Companion test card","extensions":{"vendor":{"liked":"vendor-value","nested":[true,7]}}}
    });
    let anima_runtime::cards::CardImportOutcome::Imported(first) = h
        .import_card(anima_runtime::cards::CardImport::Json(document.to_string()))
        .await
        .unwrap()
    else {
        panic!("first import must not rename")
    };
    let anima_runtime::cards::CardImportOutcome::Renamed(second) = h
        .import_card(anima_runtime::cards::CardImport::Json(document.to_string()))
        .await
        .unwrap()
    else {
        panic!("collision must rename")
    };
    assert_eq!(
        (first.name.as_str(), second.name.as_str()),
        ("Hiyori", "Hiyori (2)")
    );
    assert_ne!(first.id, second.id);
    h.set_card_metadata(
        &first.id,
        anima_store::CardMetadata {
            liked: true,
            bookmarked: true,
        },
    )
    .await
    .unwrap();
    let exported = h.export_card(&first.id).await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&exported).unwrap(), document);
    assert!(exported.contains("Companion test card"));
    assert_eq!(
        h.card_document(&second.id).await.unwrap().unwrap().name(),
        "Hiyori (2)"
    );
    let listed = h.cards().await.unwrap();
    assert!(listed
        .iter()
        .any(|c| c.id == first.id && c.name == "Hiyori"));
    assert!(listed
        .iter()
        .any(|c| c.id == second.id && c.name == "Hiyori (2)"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn typed_session_retag_and_delete_round_trip() {
    let (_temp, _paths, runtime, h) = fixture();
    let created = h
        .create_session_with_metadata(
            "Alpha",
            json!({"characterId":"char-orig","universeId":"univ-orig","extra":"keep"}),
        )
        .await
        .unwrap();
    assert_eq!(created.title, "Alpha");
    assert_eq!(created.metadata["characterId"], "char-orig");
    assert_eq!(created.metadata["universeId"], "univ-orig");
    assert_eq!(created.metadata["extra"], "keep");
    let retagged = h
        .set_session_universe(&created.id, "univ-new")
        .await
        .unwrap();
    assert_eq!(retagged.metadata["universeId"], "univ-new");
    assert_eq!(retagged.metadata["extra"], "keep");
    let char = h
        .set_session_character(&created.id, "char-new")
        .await
        .unwrap();
    assert_eq!(char.metadata["characterId"], "char-new");
    assert!(matches!(
        h.set_session_character("nope", "char-x").await,
        Err(SessionError::NotFound)
    ));
    assert!(h.delete_session(&created.id).await.unwrap());
    assert!(!h.delete_session(&created.id).await.unwrap());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn vault_status_reports_bounded_secret_free_counts_and_keeps_rows() {
    let (_temp, paths, runtime, h) = fixture();
    drop(paths);
    let status = h.vault_status().await.unwrap();
    assert!(status
        .stats
        .domains
        .iter()
        .all(|d| matches!(d.id.as_str(), "characters" | "chats" | "memory")));
    let text = serde_json::to_string(&status.stats.domains).unwrap();
    assert!(!text.contains("providers"));
    assert!(!text.contains("provider-secret"));
    runtime.shutdown().await.unwrap();
}
