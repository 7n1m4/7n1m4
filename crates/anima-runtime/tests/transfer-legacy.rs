// SPDX-License-Identifier: MIT
//! Legacy Flutter/daemon transfer cases ported onto the profile-local runtime.

use anima_core::sessions::ImportStatus;
use anima_runtime::cards::{CardError, CardImport, CardImportOutcome};
use anima_runtime::scenes::SceneLibrary;
use anima_runtime::transfer::{ArchiveSelection, ImportDecision, TransferError};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, StoredMessage, StoredSession};
use serde_json::{json, Value};

fn probe() -> (tempfile::TempDir, ProfilePaths, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    drop(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    let runtime = Runtime::open(paths.clone()).unwrap();
    (directory, paths, runtime)
}

fn snapshot(session_id: &str, revision: i64, content: &str) -> Vec<u8> {
    let session = StoredSession {
        id: session_id.into(),
        title: "Tea at dusk".into(),
        created_at: 1,
        updated_at: revision,
        metadata: json!({"characterId": "card-1"}),
    };
    let message = StoredMessage {
        id: format!("{session_id}-message"),
        session_id: session_id.into(),
        role: "user".into(),
        content: content.into(),
        created_at: 2,
        metadata: json!({}),
    };
    format!(
        "{{\"type\":\"session\",\"session\":{}}}\n{{\"type\":\"message\",\"message\":{}}}\n",
        serde_json::to_string(&session).unwrap(),
        serde_json::to_string(&message).unwrap()
    )
    .into_bytes()
}

#[tokio::test]
async fn card_import_preserves_json_and_rejects_malformed_or_empty_inputs() {
    let (_directory, _paths, runtime) = probe();
    let handle = runtime.handle();
    let document = json!({
        "spec": "chara_card_v2",
        "data": {"name": "Imported One", "description": "café 桜 \"quoted\" \\ end"}
    })
    .to_string();
    let CardImportOutcome::Imported(first) = handle
        .import_card(CardImport::Json(document.clone()))
        .await
        .unwrap()
    else {
        panic!("a free listing name must not be reported as renamed");
    };
    assert_eq!(first.name, "Imported One");
    assert_eq!(handle.export_card(&first.id).await.unwrap(), document);
    let renamed_document = document;
    let CardImportOutcome::Renamed(second) = handle
        .import_card(CardImport::Json(renamed_document.clone()))
        .await
        .unwrap()
    else {
        panic!("the second document must receive a collision suffix");
    };
    assert_eq!(second.name, "Imported One (2)");
    assert_ne!(second.id, first.id);
    assert_eq!(
        serde_json::from_str::<Value>(&handle.export_card(&second.id).await.unwrap()).unwrap()
            ["data"]["name"],
        "Imported One (2)"
    );
    assert_eq!(
        handle.export_card(&first.id).await.unwrap(),
        renamed_document
    );
    assert_eq!(handle.cards().await.unwrap().len(), 2);

    let before_failures = handle.cards().await.unwrap();
    for (input, expected) in [
        ("", "missing"),
        ("not json", "json"),
        ("{broken", "json"),
        ("[1,2,3]", "object"),
        ("{}", "document"),
        (
            r#"{"spec":"chara_card_v4","data":{"name":"Bad"}}"#,
            "document",
        ),
    ] {
        let error = handle
            .import_card(CardImport::Json(input.into()))
            .await
            .unwrap_err();
        assert!(match expected {
            "missing" => matches!(error, CardError::MissingDocument),
            "json" => matches!(error, CardError::InvalidJson),
            "object" => matches!(error, CardError::ObjectRequired),
            "document" => matches!(error, CardError::InvalidDocument),
            _ => unreachable!(),
        });
    }
    assert_eq!(handle.cards().await.unwrap(), before_failures);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn card_import_png_bytes_are_preserved_and_invalid_png_never_creates_card() {
    let (_directory, _paths, runtime) = probe();
    let handle = runtime.handle();
    for bytes in [
        Vec::new(),
        vec![0x89, 0x50, 0x4e, 0x47, 0x01, 0x02],
        vec![0, 1, 255, 10, 13],
    ] {
        assert!(matches!(
            handle.import_card(CardImport::Png(bytes)).await,
            Err(CardError::InvalidPng)
        ));
    }
    assert!(handle.cards().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn imported_card_is_listed_selected_and_readable_by_id() {
    let (_directory, _paths, runtime) = probe();
    let handle = runtime.handle();
    let document = json!({
        "spec": "chara_card_v2",
        "data": {"name": "Imported One", "description": "first", "extensions": {"vendor": {"keep": [true, null, 42]}}}
    })
    .to_string();
    let CardImportOutcome::Imported(stored) = handle
        .import_card(CardImport::Json(document.clone()))
        .await
        .unwrap()
    else {
        panic!("fresh import must keep the name");
    };
    let cards = handle.cards().await.unwrap();
    assert_eq!(cards, [stored.clone()]);
    assert_eq!(handle.card(&stored.id).await.unwrap(), Some(stored.clone()));
    // The stored document keeps unknown extension keys verbatim; the typed
    // view is a projection, not the persistence format.
    let raw: serde_json::Value =
        serde_json::from_str(&handle.card(&stored.id).await.unwrap().unwrap().document).unwrap();
    assert_eq!(
        raw["data"]["extensions"]["vendor"]["keep"],
        json!([true, null, 42])
    );
    let typed = handle.card_document(&stored.id).await.unwrap().unwrap();
    assert_eq!(typed.name(), "Imported One");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_import_reports_conflict_duplicate_and_applied() {
    let (_directory, _paths, runtime) = probe();
    let handle = runtime.handle();
    let canonical = snapshot("s", 7, "Hello");
    assert_eq!(
        handle
            .import_session(canonical.clone())
            .await
            .unwrap()
            .status,
        ImportStatus::Applied
    );
    assert_eq!(
        handle
            .import_session(canonical.clone())
            .await
            .unwrap()
            .status,
        ImportStatus::Duplicate
    );
    let conflict = handle
        .import_session(snapshot("s", 7, "Different"))
        .await
        .unwrap();
    assert_eq!(conflict.status, ImportStatus::Conflict);
    assert_eq!(conflict.revision, 7);
    assert_eq!(handle.export_session("s").await.unwrap(), canonical);
    let older = handle
        .import_session(snapshot("s", 6, "Old"))
        .await
        .unwrap();
    assert_eq!(older.status, ImportStatus::Older);
    assert_eq!(older.revision, 7);
    let newer = handle
        .import_session(snapshot("s", 8, "Fresh"))
        .await
        .unwrap();
    assert_eq!(newer.status, ImportStatus::Applied);
    assert_eq!(newer.revision, 8);
    assert_eq!(
        handle.export_session("s").await.unwrap(),
        snapshot("s", 8, "Fresh")
    );
    assert_eq!(handle.sessions().await.unwrap().len(), 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_import_failure_leaves_existing_conversation_unchanged() {
    let (_directory, _paths, runtime) = probe();
    let handle = runtime.handle();
    let canonical = snapshot("s", 7, "Keep this conversation");
    handle.import_session(canonical.clone()).await.unwrap();
    for invalid in [
        b"not json".to_vec(),
        b"{\"a\":1}".to_vec(),
        b" \n".to_vec(),
        vec![0xff, 0xfe],
    ] {
        assert!(matches!(
            handle.import_session(invalid).await,
            Err(TransferError::InvalidJsonl)
        ));
        assert_eq!(handle.export_session("s").await.unwrap(), canonical);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_export_and_retry_write_fresh_jsonl_with_selected_turn() {
    let (directory, _paths, runtime) = probe();
    let handle = runtime.handle();
    let original = snapshot("s1", 1, "Exportable turn");
    handle.import_session(original.clone()).await.unwrap();
    let output = directory.path().join("airi-session-tea.jsonl");
    assert_eq!(
        handle.save_session("s1", output.clone()).await.unwrap(),
        original.len()
    );
    let saved = std::fs::read(&output).unwrap();
    let text = std::str::from_utf8(&saved).unwrap();
    assert!(text.contains("Exportable turn"));
    let decoded: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(decoded[0]["session"]["id"], "s1");
    assert_eq!(decoded[1]["message"]["content"], "Exportable turn");

    let fresh = snapshot("s1", 2, "Revision two");
    handle.import_session(fresh.clone()).await.unwrap();
    assert_eq!(
        handle.save_session("s1", output.clone()).await.unwrap(),
        fresh.len()
    );
    assert_eq!(std::fs::read(&output).unwrap(), fresh);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn vault_collect_inspect_apply_and_scrub_round_trip() {
    let (_directory, _paths, runtime) = probe();
    let handle = runtime.handle();
    let source = snapshot("provided-session", 7, "Exportable turn");
    handle.import_session(source.clone()).await.unwrap();
    let selection = ArchiveSelection::try_from_domains(&["chats", "memory"]).unwrap();
    let bytes = handle.collect_vault(selection).await.unwrap();
    let inspection = handle.inspect_vault(bytes.clone()).await.unwrap();
    assert_eq!(inspection.report().format, "airi-vault");
    assert_eq!(inspection.report().version, 1);
    assert!(!inspection.report().includes_secrets);
    assert_eq!(inspection.report().session_count, 1);
    assert_eq!(inspection.report().message_count, 1);
    assert_eq!(inspection.bytes(), bytes.as_slice());
    let report = handle
        .apply_vault(inspection, ImportDecision::Confirm)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(report.sessions_inserted, 0);
    assert_eq!(report.sessions_skipped, 1);
    assert_eq!(report.messages_inserted, 0);
    assert_eq!(report.messages_skipped, 1);
    let scrub = handle
        .scrub_media(anima_runtime::transfer::ScrubDecision::Cancel)
        .await
        .unwrap();
    assert!(scrub.is_none());
    let status = handle.vault_status().await.unwrap();
    assert!(status
        .stats
        .domains
        .iter()
        .all(|domain| matches!(domain.id.as_str(), "characters" | "chats" | "memory")));
    assert_eq!(
        handle.export_session("provided-session").await.unwrap(),
        source
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn vault_inspect_rejects_empty_corrupt_foreign_and_credential_archives() {
    let (_directory, _paths, runtime) = probe();
    let handle = runtime.handle();
    let valid = handle
        .collect_vault(ArchiveSelection::default())
        .await
        .unwrap();
    assert!(matches!(
        handle.inspect_vault(Vec::new()).await,
        Err(TransferError::EmptyDocument)
    ));
    assert!(matches!(
        handle
            .inspect_vault(b"not a real vault archive at all".to_vec())
            .await,
        Err(TransferError::InvalidArchive)
    ));
    let mut tampered = valid.clone();
    tampered[0] ^= 0xff;
    assert!(matches!(
        handle.inspect_vault(tampered).await,
        Err(TransferError::InvalidArchive)
    ));
    let foreign = anima_core::vault::zip_stored(&[(
        "manifest.json",
        br#"{"format":"anima-vault-zip","version":1,"includes_secrets":false,"domains":[]}"#,
    )])
    .unwrap();
    let error = handle.inspect_vault(foreign).await.unwrap_err();
    assert!(matches!(error, TransferError::ForeignArchive));
    assert!(error.to_string().contains("is not an airi-vault archive"));
    assert!(!format!("{error:?} {error}").contains("anima-vault-zip"));
    let providers =
        serde_json::to_vec(&json!([{"id": "p", "config": {"api_key": "secret"}}])).unwrap();
    let manifest = serde_json::to_vec(&json!({
        "format": "airi-vault", "version": 1, "created_at": 1, "includes_secrets": false,
        "domains": ["chats"], "counts": {}
    }))
    .unwrap();
    let credential_archive = anima_core::vault::zip_stored(&[
        ("manifest.json", manifest.as_slice()),
        ("providers/providers.json", providers.as_slice()),
    ])
    .unwrap();
    assert!(matches!(
        handle.inspect_vault(credential_archive).await,
        Err(TransferError::ContainsCredentials)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn document_paths_fail_closed_and_keep_bytes_on_success() {
    let (directory, _paths, runtime) = probe();
    let handle = runtime.handle();
    let original = snapshot("s1", 3, "Path bytes");
    let input = directory.path().join("selected.jsonl");
    std::fs::write(&input, &original).unwrap();
    let outcome = handle.import_session_file(input.clone()).await.unwrap();
    assert_eq!(outcome.status, ImportStatus::Applied);
    assert_eq!(handle.export_session("s1").await.unwrap(), original);

    let archive_path = directory.path().join("vault.zip");
    handle
        .save_vault(ArchiveSelection::default(), archive_path.clone())
        .await
        .unwrap();
    let inspection = handle
        .inspect_vault_file(archive_path.clone())
        .await
        .unwrap();
    assert_eq!(
        inspection.bytes(),
        std::fs::read(&archive_path).unwrap().as_slice()
    );

    assert!(matches!(
        handle
            .import_session_file(directory.path().join("missing.jsonl"))
            .await,
        Err(TransferError::Read)
    ));
    assert!(handle
        .save_session("s1", directory.path().join("no-such-dir/out.jsonl"))
        .await
        .is_err());
    assert!(matches!(
        handle.export_session("missing").await,
        Err(TransferError::InvalidSession)
    ));
    assert!(matches!(
        handle
            .import_session_file(directory.path().to_path_buf())
            .await,
        Err(TransferError::Read)
    ));
    runtime.shutdown().await.unwrap();
}

#[test]
fn imported_scene_sharing_builtin_label_keeps_distinct_ids() {
    let directory = tempfile::tempdir().unwrap();
    let support = directory.path();
    let mut library = SceneLibrary::open(support).unwrap();
    let custom = library.add_tint("#654321").unwrap();
    let builtin = library
        .entries()
        .iter()
        .find(|entry| entry.id == "builtin:cozy-tea-corner")
        .unwrap()
        .clone();
    let file = support.join("scenes.json");
    let saved = std::fs::read_to_string(&file).unwrap();
    let updated = saved.replace(
        &format!("\"label\":\"{}\"", custom.label),
        &format!("\"label\":\"{}\"", builtin.label),
    );
    std::fs::write(&file, updated).unwrap();
    let reloaded = SceneLibrary::open(support).unwrap();
    let shared: Vec<String> = reloaded
        .entries()
        .iter()
        .filter(|entry| entry.label == builtin.label)
        .map(|entry| entry.id.clone())
        .collect();
    assert_eq!(shared.len(), 2);
    assert!(shared.contains(&custom.id));
    assert!(shared.contains(&"builtin:cozy-tea-corner".to_owned()));
}
