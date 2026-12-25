// SPDX-License-Identifier: MIT

use std::path::Path;
use std::time::Duration;

use anima_runtime::{ProfilePaths, Runtime, RuntimeError};
use serde_json::{json, Value};

const FILE_NAME: &str = "composer_drafts.json";

fn profile(root: &Path) -> ProfilePaths {
    ProfilePaths::preview(root).unwrap()
}

fn stored_drafts(paths: &ProfilePaths) -> Value {
    serde_json::from_slice(&std::fs::read(paths.support.join(FILE_NAME)).unwrap()).unwrap()
}

#[tokio::test]
async fn shared_handles_keep_latest_drafts_and_reopen_exact_text() {
    let root = tempfile::tempdir().unwrap();
    let paths = profile(root.path());
    let runtime = Runtime::open(paths.clone()).unwrap();
    let older_view = runtime.handle();
    let newer_view = runtime.handle();
    let metadata = r#"{"attachments":{"image-1":{"mime":"image/png","size":12345}}}"#;

    older_view.set_draft("a", "old".into()).await.unwrap();
    newer_view
        .set_draft("a", "  latest\nひとこと  ".into())
        .await
        .unwrap();
    newer_view.set_draft("b", metadata.into()).await.unwrap();
    older_view
        .set_draft("", "no session yet".into())
        .await
        .unwrap();
    older_view.flush_drafts().await.unwrap();

    assert_eq!(older_view.draft("a").await.unwrap(), "  latest\nひとこと  ");
    assert_eq!(newer_view.draft("b").await.unwrap(), metadata);
    assert_eq!(
        stored_drafts(&paths),
        json!({"version": 1, "drafts": {
            "a": "  latest\nひとこと  ", "b": metadata, "": "no session yet"
        }})
    );
    runtime.shutdown().await.unwrap();

    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert_eq!(handle.draft("a").await.unwrap(), "  latest\nひとこと  ");
    assert_eq!(handle.draft("b").await.unwrap(), metadata);
    assert_eq!(handle.draft("").await.unwrap(), "no session yet");
    assert_eq!(handle.draft("unknown").await.unwrap(), "");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn initial_edits_and_clears_do_not_revive_loaded_text_or_touch_other_sessions() {
    let root = tempfile::tempdir().unwrap();
    let paths = profile(root.path());
    std::fs::create_dir_all(&paths.support).unwrap();
    std::fs::write(
        paths.support.join(FILE_NAME),
        br#"{"version":1,"drafts":{"s1":"stale","s2":"keep","":"before"}}"#,
    )
    .unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let first_view = runtime.handle();
    let second_view = runtime.handle();

    first_view.set_draft("s1", String::new()).await.unwrap();
    second_view
        .set_draft("", "typed before session exists".into())
        .await
        .unwrap();
    first_view.flush_drafts().await.unwrap();
    assert_eq!(second_view.draft("s1").await.unwrap(), "");
    assert_eq!(first_view.draft("s2").await.unwrap(), "keep");
    assert_eq!(
        stored_drafts(&paths),
        json!({"version":1,"drafts":{"s2":"keep","":"typed before session exists"}})
    );
    runtime.shutdown().await.unwrap();

    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert_eq!(handle.draft("s1").await.unwrap(), "");
    assert_eq!(handle.draft("s2").await.unwrap(), "keep");
    assert_eq!(
        handle.draft("").await.unwrap(),
        "typed before session exists"
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn valid_v1_drafts_restore_all_session_keys_without_read_side_effects() {
    let root = tempfile::tempdir().unwrap();
    let paths = profile(root.path());
    std::fs::create_dir_all(&paths.support).unwrap();
    let file = paths.support.join(FILE_NAME);
    let original = br#"{"version":1,"drafts":{"s1":"alpha","s2":"beta","":"pre-session"}}"#;
    std::fs::write(&file, original).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let first_view = runtime.handle();
    let second_view = runtime.handle();
    assert_eq!(first_view.draft("s1").await.unwrap(), "alpha");
    assert_eq!(first_view.draft("s2").await.unwrap(), "beta");
    assert_eq!(second_view.draft("").await.unwrap(), "pre-session");
    assert_eq!(second_view.draft("s1").await.unwrap(), "alpha");
    assert_eq!(second_view.draft("unknown").await.unwrap(), "");
    first_view.flush_drafts().await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), original);
    runtime.shutdown().await.unwrap();

    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    assert_eq!(handle.draft("s1").await.unwrap(), "alpha");
    assert_eq!(handle.draft("s2").await.unwrap(), "beta");
    assert_eq!(handle.draft("").await.unwrap(), "pre-session");
    assert_eq!(std::fs::read(&file).unwrap(), original);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_file_is_empty_without_creating_a_draft_file() {
    let root = tempfile::tempdir().unwrap();
    let paths = profile(root.path());
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();

    assert_eq!(handle.draft("never-written").await.unwrap(), "");
    assert_eq!(handle.draft("").await.unwrap(), "");
    handle
        .set_draft("never-written", String::new())
        .await
        .unwrap();
    handle.flush_drafts().await.unwrap();
    assert!(!paths.support.join(FILE_NAME).exists());
    runtime.shutdown().await.unwrap();
    assert!(!paths.support.join(FILE_NAME).exists());
}

#[tokio::test]
async fn debounced_edits_persist_latest_text_and_independent_sessions_without_flush() {
    let root = tempfile::tempdir().unwrap();
    let paths = profile(root.path());
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    handle.set_draft("a", "alpha".into()).await.unwrap();
    handle.set_draft("b", "beta".into()).await.unwrap();
    handle.set_draft("a", "alpha-latest".into()).await.unwrap();

    let expected = json!({"version":1,"drafts":{"a":"alpha-latest","b":"beta"}});
    let file = paths.support.join(FILE_NAME);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Ok(bytes) = std::fs::read(&file) {
                let actual: Value = serde_json::from_slice(&bytes).unwrap();
                if actual == expected {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("debounce must persist the latest shared drafts without an explicit flush");
    assert_eq!(handle.draft("a").await.unwrap(), "alpha-latest");
    assert_eq!(handle.draft("b").await.unwrap(), "beta");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_flushes_a_trailing_edit_before_the_debounce() {
    let root = tempfile::tempdir().unwrap();
    let paths = profile(root.path());
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime
        .handle()
        .set_draft("s1", "last keystroke".into())
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();

    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(
        reopened.handle().draft("s1").await.unwrap(),
        "last keystroke"
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_and_future_files_fail_open_without_changing_original_bytes() {
    let samples: &[&[u8]] = &[
        b"this is not json {{{",
        b"",
        br#"{"version":1,"drafts":{"s1":"half"#,
        br#"[{"s1":"text"}]"#,
        br#""just a string""#,
        b"42",
        br#"{"version":1,"other":{"s1":"text"}}"#,
        br#"{"version":1,"drafts":[{"s1":"text"}]}"#,
        br#"{"version":1,"drafts":"s1=text"}"#,
        br#"{"version":1,"drafts":null}"#,
        br#"{"drafts":{"s1":"missing version"}}"#,
        br#"{"version":"1","drafts":{"s1":"wrong type"}}"#,
        br#"{"version":2,"drafts":{"s1":"future draft"},"future":true}"#,
        br#"{"version":0,"drafts":{"s1":"unsupported old format"}}"#,
        br#"{"version":1,"drafts":{"good":"kept","num":7}}"#,
        br#"{"version":1,"drafts":{"good":"kept","bool":true}}"#,
        br#"{"version":1,"drafts":{"good":"kept","nested":{"x":"y"}}}"#,
        br#"{"version":1,"drafts":{"good":"kept","list":["z"]}}"#,
        br#"{"version":1,"drafts":{"good":"kept","nothing":null}}"#,
        b"\xff\xfe",
    ];

    for &original in samples {
        let root = tempfile::tempdir().unwrap();
        let paths = profile(root.path());
        std::fs::create_dir_all(&paths.support).unwrap();
        let file = paths.support.join(FILE_NAME);
        std::fs::write(&file, original).unwrap();

        assert!(
            Runtime::open(paths).is_err(),
            "invalid draft document was accepted"
        );
        assert_eq!(std::fs::read(&file).unwrap(), original);
    }
}

#[tokio::test]
async fn unreadable_draft_path_does_not_become_an_empty_profile() {
    let root = tempfile::tempdir().unwrap();
    let paths = profile(root.path());
    let file = paths.support.join(FILE_NAME);
    std::fs::create_dir_all(&file).unwrap();
    std::fs::write(file.join("sentinel"), b"must stay").unwrap();

    assert!(Runtime::open(paths).is_err());
    assert_eq!(std::fs::read(file.join("sentinel")).unwrap(), b"must stay");
}

#[tokio::test]
async fn explicit_flush_error_retains_dirty_edits_and_clear_for_retry() {
    let root = tempfile::tempdir().unwrap();
    let paths = profile(root.path());
    std::fs::create_dir_all(&paths.support).unwrap();
    let file = paths.support.join(FILE_NAME);
    let original = br#"{"version":1,"drafts":{"s1":"saved","s2":"clear me"}}"#;
    std::fs::write(&file, original).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    handle.set_draft("s1", "retry me".into()).await.unwrap();
    handle.set_draft("s2", String::new()).await.unwrap();
    handle
        .set_draft("", "pending pre-session".into())
        .await
        .unwrap();

    let saved = paths.support.join("original-drafts.json");
    std::fs::rename(&file, &saved).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(matches!(
        handle.flush_drafts().await,
        Err(RuntimeError::Store)
    ));
    assert_eq!(handle.draft("s1").await.unwrap(), "retry me");
    assert_eq!(handle.draft("s2").await.unwrap(), "");
    assert_eq!(handle.draft("").await.unwrap(), "pending pre-session");
    assert_eq!(std::fs::read(&saved).unwrap(), original);

    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&saved, &file).unwrap();
    handle.flush_drafts().await.unwrap();
    assert_eq!(
        stored_drafts(&paths),
        json!({"version":1,"drafts":{"s1":"retry me","":"pending pre-session"}})
    );
    runtime.shutdown().await.unwrap();

    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().draft("s1").await.unwrap(), "retry me");
    assert_eq!(reopened.handle().draft("s2").await.unwrap(), "");
    assert_eq!(
        reopened.handle().draft("").await.unwrap(),
        "pending pre-session"
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn retry_after_missing_file_retains_loaded_unedited_sessions() {
    let root = tempfile::tempdir().unwrap();
    let paths = profile(root.path());
    std::fs::create_dir_all(&paths.support).unwrap();
    let file = paths.support.join(FILE_NAME);
    std::fs::write(
        &file,
        br#"{"version":1,"drafts":{"s1":"saved","s2":"keep"}}"#,
    )
    .unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    handle.set_draft("s1", "edit".into()).await.unwrap();
    std::fs::remove_file(&file).unwrap();
    handle.flush_drafts().await.unwrap();
    assert_eq!(
        stored_drafts(&paths),
        json!({"version":1,"drafts":{"s1":"edit","s2":"keep"}})
    );
    runtime.shutdown().await.unwrap();

    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().draft("s1").await.unwrap(), "edit");
    assert_eq!(reopened.handle().draft("s2").await.unwrap(), "keep");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn damaged_file_after_open_blocks_flush_without_losing_dirty_text() {
    for replacement in [
        br#"{"version":1,"drafts":{"s1":"broken"#.as_slice(),
        br#"{"version":2,"drafts":{"s1":"future"}}"#.as_slice(),
    ] {
        let root = tempfile::tempdir().unwrap();
        let paths = profile(root.path());
        std::fs::create_dir_all(&paths.support).unwrap();
        let file = paths.support.join(FILE_NAME);
        let original = br#"{"version":1,"drafts":{"s1":"saved","s2":"keep"}}"#;
        std::fs::write(&file, original).unwrap();
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        handle.set_draft("s1", "unsaved edit".into()).await.unwrap();
        std::fs::write(&file, replacement).unwrap();

        assert!(matches!(
            handle.flush_drafts().await,
            Err(RuntimeError::Store)
        ));
        assert_eq!(std::fs::read(&file).unwrap(), replacement);
        assert_eq!(handle.draft("s1").await.unwrap(), "unsaved edit");
        assert_eq!(handle.draft("s2").await.unwrap(), "keep");

        std::fs::write(&file, original).unwrap();
        handle.flush_drafts().await.unwrap();
        assert_eq!(
            stored_drafts(&paths),
            json!({"version":1,"drafts":{"s1":"unsaved edit","s2":"keep"}})
        );
        runtime.shutdown().await.unwrap();
    }
}
