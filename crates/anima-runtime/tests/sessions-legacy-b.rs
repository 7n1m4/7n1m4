// SPDX-License-Identifier: MIT
//! Legacy session/composer cases ported onto the profile-local runtime.

use anima_runtime::{ProfilePaths, Runtime};
use anima_store::Database;
use tempfile::TempDir;

fn probe() -> (TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    drop(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    (directory, paths)
}

#[tokio::test]
async fn empty_session_key_holds_a_pre_session_draft() {
    let (_directory, paths) = probe();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    handle
        .set_draft("", "typed before session exists".into())
        .await
        .unwrap();
    handle.flush_drafts().await.unwrap();
    assert_eq!(
        handle.draft("").await.unwrap(),
        "typed before session exists"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn attachment_metadata_draft_is_preserved_verbatim() {
    let (_directory, paths) = probe();
    let runtime = Runtime::open(paths).unwrap();
    let metadata = r#"{"attachments":{"image-1":{"mime":"image/png","size":12345}}}"#;
    let handle = runtime.handle();
    handle
        .set_draft("session-a", metadata.into())
        .await
        .unwrap();
    handle.flush_drafts().await.unwrap();
    let stored = handle.draft("session-a").await.unwrap();
    assert_eq!(stored, metadata);
    let decoded: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(decoded["attachments"]["image-1"]["mime"], "image/png");
    assert_eq!(decoded["attachments"]["image-1"]["size"], 12345);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn draft_persists_across_runtime_instances_sharing_a_profile() {
    let (_directory, paths) = probe();
    let first = Runtime::open(paths.clone()).unwrap();
    first
        .handle()
        .set_draft("session-a", "survives restart".into())
        .await
        .unwrap();
    first.handle().flush_drafts().await.unwrap();
    first.shutdown().await.unwrap();
    drop(first);

    let second = Runtime::open(paths).unwrap();
    assert_eq!(
        second.handle().draft("session-a").await.unwrap(),
        "survives restart"
    );
    second.shutdown().await.unwrap();
}

#[tokio::test]
async fn pre_session_and_named_drafts_coexist_and_clear_independently() {
    let (_directory, paths) = probe();
    let first = Runtime::open(paths.clone()).unwrap();
    let handle = first.handle();
    handle
        .set_draft("", "pre session text".into())
        .await
        .unwrap();
    handle
        .set_draft("session-a", "named draft".into())
        .await
        .unwrap();
    handle.flush_drafts().await.unwrap();
    first.shutdown().await.unwrap();
    drop(first);

    let second = Runtime::open(paths.clone()).unwrap();
    assert_eq!(second.handle().draft("").await.unwrap(), "pre session text");
    assert_eq!(
        second.handle().draft("session-a").await.unwrap(),
        "named draft"
    );
    second.handle().set_draft("", String::new()).await.unwrap();
    second.handle().flush_drafts().await.unwrap();
    second.shutdown().await.unwrap();
    drop(second);

    let third = Runtime::open(paths).unwrap();
    assert_eq!(third.handle().draft("").await.unwrap(), "");
    assert_eq!(
        third.handle().draft("session-a").await.unwrap(),
        "named draft"
    );
    third.shutdown().await.unwrap();
}

#[tokio::test]
async fn deleting_a_missing_session_reports_it_was_already_gone() {
    let (_directory, paths) = probe();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let kept = handle.create_session("first").await.unwrap();
    let removed = handle.create_session("second").await.unwrap();
    assert!(handle.delete_session(&removed.id).await.unwrap());
    assert!(!handle.delete_session(&removed.id).await.unwrap());
    assert_eq!(handle.session(&removed.id).await.unwrap(), None);
    assert_eq!(handle.session(&kept.id).await.unwrap(), Some(kept));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn session_rename_refreshes_the_stored_title() {
    let (_directory, paths) = probe();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let session = handle.create_session("Alpha session").await.unwrap();
    let renamed = handle
        .rename_session(&session.id, "Renamed session")
        .await
        .unwrap();
    assert_eq!(renamed.id, session.id);
    assert_eq!(
        handle.session(&session.id).await.unwrap().unwrap().title,
        "Renamed session"
    );
    runtime.shutdown().await.unwrap();
}
