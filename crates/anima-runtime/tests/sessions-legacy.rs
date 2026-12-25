// SPDX-License-Identifier: MIT
//! Legacy session-management cases ported onto the profile-local runtime.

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
async fn fork_at_prefix_and_whole_history_return_distinct_targeted_sessions() {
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

    let activated = handle
        .activate_session(Some(&prefix.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(activated.id, prefix.id);
    let retagged = handle.set_session_universe(&source, "uni-7").await.unwrap();
    assert_eq!(retagged.metadata["universeId"], "uni-7");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn auto_title_and_character_assignment_return_stored_values() {
    let directory = tempfile::tempdir().unwrap();
    let (paths, source) = session_with_messages(directory.path(), 1);
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    let titled = handle.auto_title_session(&source).await.unwrap();
    assert_eq!(titled.title, "message 0");
    let assigned = handle
        .set_session_character(&source, "char-9")
        .await
        .unwrap();
    assert_eq!(assigned.metadata["characterId"], "char-9");

    assert!(matches!(
        handle.set_session_character("sess-2", "char-10").await,
        Err(SessionError::NotFound)
    ));
    assert!(matches!(
        handle.auto_title_session("sess-2").await,
        Err(SessionError::NotFound)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn created_sessions_keep_associations_and_default_absent_options() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    assert!(handle.sessions().await.unwrap().is_empty());

    let created = handle
        .create_session_with_metadata(
            "Hello",
            json!({"characterId": "char-1", "universeId": "uni-1", "mood": "curious", "turn": 3}),
        )
        .await
        .unwrap();
    assert!(!created.id.is_empty());
    assert_eq!(created.title, "Hello");
    assert!(created.created_at > 0);
    assert!(created.updated_at >= created.created_at);
    assert_eq!(
        created.metadata,
        json!({"characterId": "char-1", "universeId": "uni-1", "mood": "curious", "turn": 3})
    );
    assert_eq!(handle.sessions().await.unwrap(), vec![created.clone()]);

    let bare = handle.create_session("").await.unwrap();
    assert_eq!(bare.title, "New chat");
    assert_eq!(bare.metadata, json!({}));
    assert!(matches!(
        handle.create_session_with_metadata("Bad", json!([])).await,
        Err(SessionError::InvalidMetadata)
    ));
    assert!(handle.session("").await.is_err());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_send_draft_stays_with_its_originating_session() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let page = handle
        .sessions_page(PageSize::default(), None)
        .await
        .unwrap();
    assert!(page.sessions.is_empty());
    handle.set_draft("s1", "retry me".into()).await.unwrap();
    handle.set_draft("s2", String::new()).await.unwrap();
    handle.flush_drafts().await.unwrap();
    assert_eq!(handle.draft("s1").await.unwrap(), "retry me");
    assert_eq!(handle.draft("s2").await.unwrap(), "");
    runtime.shutdown().await.unwrap();

    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().draft("s1").await.unwrap(), "retry me");
    assert_eq!(reopened.handle().draft("s2").await.unwrap(), "");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn history_cursor_pagination_preserves_order_and_hides_complete_pages() {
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
async fn session_creation_activation_fork_and_delete_use_real_records() {
    let directory = tempfile::tempdir().unwrap();
    let (paths, source) = session_with_messages(directory.path(), 2);
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();

    let new = handle.create_session("Second session").await.unwrap();
    assert_ne!(new.id, source);
    assert_eq!(handle.sessions().await.unwrap().len(), 2);

    let active = handle
        .activate_session(Some(&new.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(active.id, new.id);
    assert_eq!(handle.active_session().await.unwrap().unwrap().id, new.id);

    let fork = handle.fork_session(&source, ForkPoint::All).await.unwrap();
    assert_ne!(fork.id, source);
    assert_eq!(handle.history(&fork.id).await.unwrap().len(), 2);

    assert!(handle.delete_session(&new.id).await.unwrap());
    assert!(!handle.delete_session(&new.id).await.unwrap());
    assert_eq!(
        handle.session(&source).await.unwrap().unwrap().title,
        "Source"
    );
    handle
        .rename_session(&fork.id, "To fork (renamed)")
        .await
        .unwrap();
    assert_eq!(
        handle.session(&fork.id).await.unwrap().unwrap().title,
        "To fork (renamed)"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_session_operations_fail_without_creating_rows() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    assert!(matches!(handle.delete_session("nope").await, Ok(false)));
    assert!(matches!(
        handle.activate_session(Some("nope")).await,
        Err(SessionError::NotFound)
    ));
    assert!(matches!(
        handle.set_session_universe("nope", "uni-1").await,
        Err(SessionError::NotFound)
    ));
    assert!(matches!(
        handle.fork_session("nope", ForkPoint::All).await,
        Err(SessionError::NotFound)
    ));
    assert!(handle.sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}
