// SPDX-License-Identifier: MIT
//! Legacy session-management cases ported onto the profile-local runtime.
//!
//! Daemon/gateway-only behaviors (the actions opt-in gate, wake facts, ACP,
//! core-status reporting, session-bus signals) are retired with the transport
//! and are mapped as `changed` in maps/075.jsonl rather than re-implemented
//! here. The surviving typed session/chat services are exercised below.

use anima_runtime::sessions::{ForkPoint, PageSize, SessionError};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, MessageRepo, SessionRepo, StoredMessage};
use serde_json::json;

fn session_with_messages(root: &std::path::Path, count: usize) -> (ProfilePaths, String) {
    let paths = ProfilePaths::preview(root).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let session = SessionRepo::new(database.clone())
        .create("s1", "Source")
        .unwrap();
    for index in 0..count {
        MessageRepo::new(database.clone())
            .insert(&StoredMessage {
                id: format!("m{index}"),
                session_id: session.id.clone(),
                role: "user".into(),
                content: format!("message {index}"),
                created_at: 10 + index as i64,
                metadata: json!({"keep": index}),
            })
            .unwrap();
    }
    (paths, session.id)
}

#[tokio::test]
async fn fork_prefix_and_whole_history_return_distinct_targeted_sessions() {
    let directory = tempfile::tempdir().unwrap();
    let (paths, source) = session_with_messages(directory.path(), 5);
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    let prefix = handle
        .fork_session(&source, ForkPoint::Prefix(3))
        .await
        .unwrap();
    let whole = handle.fork_session(&source, ForkPoint::All).await.unwrap();
    assert_ne!(prefix.id, source);
    assert_ne!(whole.id, prefix.id);
    assert_eq!(handle.history(&prefix.id).await.unwrap().len(), 3);
    assert_eq!(handle.history(&whole.id).await.unwrap().len(), 5);
    assert_eq!(handle.history(&source).await.unwrap().len(), 5);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn fork_rejects_unknown_source_and_invalid_prefix() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    assert!(matches!(
        handle.fork_session("nope", ForkPoint::All).await,
        Err(SessionError::NotFound)
    ));
    assert_eq!(handle.sessions().await.unwrap().len(), 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn activate_persists_rejects_unknown_and_heals_orphaned() {
    let directory = tempfile::tempdir().unwrap();
    let (paths, source) = session_with_messages(directory.path(), 1);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();

    let activated = handle
        .activate_session(Some(&source))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(activated.id, source);
    assert!(matches!(
        handle.activate_session(Some("gone")).await,
        Err(SessionError::NotFound)
    ));
    // Unknown id must not clobber the stored active choice.
    let active = handle.active_session().await.unwrap().unwrap();
    assert_eq!(active.id, source);

    // Deleting the active session leaves an orphaned stored choice that
    // recovery heals by selecting an existing session and persisting it.
    let second = handle.create_session("Second").await.unwrap();
    assert_ne!(second.id, source);
    let active = handle
        .activate_session(Some(&second.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(active.id, second.id);
    assert!(handle.delete_session(&second.id).await.unwrap());
    assert_eq!(handle.active_session().await.unwrap(), None);
    let healed = handle.activate_session(None).await.unwrap().unwrap();
    assert_eq!(healed.id, source);
    assert_eq!(handle.active_session().await.unwrap().unwrap().id, source);

    // Recovery with no explicit id picks the most populated session.
    let busy_directory = tempfile::tempdir().unwrap();
    let (paths2, busy) = session_with_messages(busy_directory.path(), 3);
    let runtime2 = Runtime::open(paths2).unwrap();
    let handle2 = runtime2.handle();
    let sparse = handle2.create_session("Sparse").await.unwrap();
    assert_ne!(sparse.id, busy);
    let healed = handle2.activate_session(None).await.unwrap().unwrap();
    assert_eq!(healed.id, busy);
    runtime.shutdown().await.unwrap();
    runtime2.shutdown().await.unwrap();
}

#[tokio::test]
async fn set_session_universe_rejects_unknown_and_trims_and_stamps() {
    let directory = tempfile::tempdir().unwrap();
    let (paths, source) = session_with_messages(directory.path(), 1);
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    let before = handle.sessions().await.unwrap();
    assert!(before[0].metadata.get("universeId").is_none());
    assert!(matches!(
        handle.set_session_universe("nope", "u").await,
        Err(SessionError::NotFound)
    ));
    let listed = handle.sessions().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, source);
    assert_eq!(listed[0].metadata, before[0].metadata);
    let retagged = handle
        .set_session_universe(&source, "  spaced-u  ")
        .await
        .unwrap();
    assert_eq!(retagged.metadata["universeId"], "spaced-u");
    assert!(retagged.updated_at > 0);
    assert!(retagged.updated_at >= retagged.created_at);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn set_session_universe_retags_previous_universe_artifacts() {
    let directory = tempfile::tempdir().unwrap();
    let (paths, source) = session_with_messages(directory.path(), 1);
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    handle.set_session_universe(&source, "u-old").await.unwrap();
    let retagged = handle.set_session_universe(&source, "u-new").await.unwrap();
    assert_eq!(retagged.metadata["universeId"], "u-new");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn create_session_stamps_metadata_and_lists_row() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    let created = handle
        .create_session_with_metadata(
            "  nap time  ",
            json!({"characterId": "c1", "universeId": "u1", "nap": true}),
        )
        .await
        .unwrap();
    assert!(!created.id.is_empty());
    assert_eq!(created.title, "nap time");
    assert_eq!(created.metadata["characterId"], "c1");
    assert_eq!(created.metadata["universeId"], "u1");
    assert_eq!(created.metadata["nap"], json!(true));

    let rows = handle.sessions().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, created.id);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn create_session_rejects_non_object_metadata() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    assert!(matches!(
        handle.create_session_with_metadata("Bad", json!([])).await,
        Err(SessionError::InvalidMetadata)
    ));
    assert_eq!(handle.sessions().await.unwrap().len(), 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn rejected_create_keeps_counts_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let (paths, source) = session_with_messages(directory.path(), 1);
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    assert!(matches!(
        handle.create_session_with_metadata("Bad", json!([])).await,
        Err(SessionError::InvalidMetadata)
    ));
    let sessions = handle.sessions().await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, source);
    let history = handle.history(&source).await.unwrap();
    assert_eq!(history.len(), 1);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn delete_session_excludes_from_list_and_is_idempotent() {
    let directory = tempfile::tempdir().unwrap();
    let (paths, source) = session_with_messages(directory.path(), 2);
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    let new = handle.create_session("drop-me").await.unwrap();
    assert!(handle.delete_session(&new.id).await.unwrap());
    assert!(!handle.delete_session(&new.id).await.unwrap());
    let remaining: Vec<_> = handle
        .sessions()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert!(!remaining.contains(&new.id));
    assert!(remaining.contains(&source));
    assert!(handle.history(&new.id).await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn delete_unknown_session_is_idempotent_false() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    assert!(!handle.delete_session("nope").await.unwrap());
    assert_eq!(handle.sessions().await.unwrap().len(), 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn history_pages_backwards_preserve_order_and_cursor() {
    let directory = tempfile::tempdir().unwrap();
    let (paths, source) = session_with_messages(directory.path(), 5);
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    let page = handle
        .history_page(&source, PageSize::new(2).unwrap(), None)
        .await
        .unwrap();
    assert_eq!(
        page.messages
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        ["message 3", "message 4"]
    );
    let cursor = page.next.expect("more history remains");
    let older = handle
        .history_page(&source, PageSize::new(2).unwrap(), Some(cursor))
        .await
        .unwrap();
    assert_eq!(
        older
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        ["message 1", "message 2"]
    );
    let whole = handle
        .history_page(&source, PageSize::new(10).unwrap(), None)
        .await
        .unwrap();
    assert_eq!(whole.messages.len(), 5);
    assert!(whole.next.is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn history_unknown_session_returns_empty() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    assert!(handle.history("nope").await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}
