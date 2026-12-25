// SPDX-License-Identifier: MIT

//! Local replacements for retired daemon control/gateway transport cases:
//! typed stage-window toggling, bounded paging limits, permission refusal for
//! tool opt-in, vision metadata validation, and secret argument masking.

use anima_core::providers::mask_secret_arg;
use anima_core::settings::StageWindowSettings;
use anima_runtime::chat::TurnError;
use anima_runtime::sessions::PageSize;
use anima_runtime::{ProfilePaths, Runtime, RuntimeHandle};
use anima_types::{validate_vision_metadata, ChatSendRequest};
use serde_json::json;

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

async fn open(paths: &ProfilePaths) -> Runtime {
    Runtime::open(paths.clone()).unwrap()
}

fn request(session: &str, content: &str) -> ChatSendRequest {
    ChatSendRequest {
        session_id: session.into(),
        content: content.into(),
        gen_ui: false,
        persona: None,
        attachments: Vec::new(),
        tools_enabled: false,
        trigger_only: false,
        scene_hint: None,
    }
}

fn seed(paths: &ProfilePaths, key: &str, value: &str) {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, 0)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![key, value],
        )
        .unwrap();
}

#[tokio::test]
async fn stage_toggle_persists_visibility_in_stage_window_settings() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    assert!(
        handle
            .settings::<StageWindowSettings>()
            .await
            .unwrap()
            .visible
    );
    handle
        .update::<StageWindowSettings>(|window| window.visible = false)
        .await
        .unwrap();
    assert!(
        !handle
            .settings::<StageWindowSettings>()
            .await
            .unwrap()
            .visible
    );
    assert_eq!(json!(false), {
        let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        let raw: String = connection
            .query_row(
                "select value from settings where key = 'settings/stage-window'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str::<serde_json::Value>(&raw).unwrap()["visible"].clone()
    });
    handle
        .update::<StageWindowSettings>(|window| window.visible = true)
        .await
        .unwrap();
    assert!(
        handle
            .settings::<StageWindowSettings>()
            .await
            .unwrap()
            .visible
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_stage_visibility_is_rejected_without_writing() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    runtime.shutdown().await.unwrap();
    seed(&paths, "settings/stage-window", r#"{"visible":"yes"}"#);
    let reopened = open(&paths).await;
    let handle = reopened.handle();
    assert!(handle.settings::<StageWindowSettings>().await.is_err());
    assert!(handle.update::<StageWindowSettings>(|_| {}).await.is_err());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn page_limits_reject_zero_and_over_max_and_accept_exact_max() {
    assert!(PageSize::new(0).is_none());
    assert!(PageSize::new(anima_runtime::sessions::MAX_PAGE_SIZE).is_some());
    assert!(PageSize::new(anima_runtime::sessions::MAX_PAGE_SIZE + 1).is_none());
}

#[tokio::test]
async fn tool_opt_in_requires_explicit_permission_before_inference() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle: RuntimeHandle = runtime.handle();
    let mut denied = request("tools", "run a tool");
    denied.tools_enabled = true;
    assert!(matches!(
        handle.send(denied).await,
        Err(TurnError::PermissionRequired)
    ));
    assert!(handle.history("tools").await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[test]
fn vision_metadata_rejects_bad_mime_missing_image_and_oversized_prompt() {
    assert_eq!(validate_vision_metadata("image/png", true, None), Ok(()));
    assert!(validate_vision_metadata("image/tiff", true, None)
        .unwrap_err()
        .contains("unsupported image MIME"));
    assert!(validate_vision_metadata("image/png", false, None)
        .unwrap_err()
        .contains("missing image"));
    let big = "x".repeat(2 * 1024 + 1);
    assert!(validate_vision_metadata("image/png", true, Some(&big))
        .unwrap_err()
        .contains("prompt too large"));
    assert!(validate_vision_metadata("image/png", true, Some(&"x".repeat(2 * 1024))).is_ok());
}

#[test]
fn secret_argv_values_are_masked_and_non_secret_paths_survive() {
    let masked = mask_secret_arg("--token=hunter2");
    assert!(masked.starts_with("--token="));
    assert!(!masked.contains("hunter2"));
    assert_eq!(mask_secret_arg("just-a-path"), "just-a-path");
    assert_eq!(
        mask_secret_arg("--token=${MY_TOKEN}"),
        "--token=${MY_TOKEN}"
    );
}
