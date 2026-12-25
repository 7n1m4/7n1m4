// SPDX-License-Identifier: MIT

use anima_core::settings::DiscordSettings;
use anima_runtime::integrations::{
    AcpEdit, DiscordEdit, IntegrationError, IntegrationKind, McpEdit, PeerState,
    PermissionDecision, SecretUpdate,
};
use anima_runtime::{ProfilePaths, Runtime};
use std::collections::BTreeMap;

const SECRET: &str = "MT-integration-secret-never-public-7481";

async fn profile() -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap();
    (directory, runtime)
}

fn private_mcp(directory: &tempfile::TempDir) -> serde_json::Value {
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let raw: String = connection
        .query_row(
            "select value from settings where key = 'settings/mcp'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn mcp(name: &str) -> McpEdit {
    McpEdit {
        name: name.into(),
        enabled: true,
        command: SecretUpdate::Set(format!("/never-execute/{SECRET}")),
        args: Some(vec!["--token".into(), SECRET.into()]),
        env: Some(BTreeMap::from([("API_KEY".into(), SECRET.into())])),
        token: SecretUpdate::Set(SECRET.into()),
        ..McpEdit::default()
    }
}

#[tokio::test]
async fn saved_credentials_remain_write_only_and_do_not_authorize_a_start() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle.save_mcp(mcp("local-tools")).await.unwrap();
    handle
        .save_mcp(McpEdit {
            name: "local-tools".into(),
            enabled: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let peers = handle.mcp_peers().await.unwrap();
    assert_eq!(
        peers
            .iter()
            .map(|peer| peer.name.as_str())
            .collect::<Vec<_>>(),
        ["local-tools"]
    );
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert!(peers[0].has_secrets);
    assert!(!format!("{peers:?}").contains(SECRET));
    let saved = private_mcp(&directory);
    assert_eq!(saved["local-tools"]["token"], SECRET);
    assert_eq!(saved["local-tools"]["env"]["API_KEY"], SECRET);
    assert_eq!(saved["local-tools"]["args"][1], SECRET);
    assert!(matches!(
        handle.mcp_tools("local-tools").await,
        Err(IntegrationError::NotFound)
    ));
    let edit = mcp("another");
    assert!(!format!("{edit:?}").contains(SECRET));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn local_start_consent_is_profile_and_target_bound_before_any_launch() {
    let (_left_dir, left) = profile().await;
    let (_right_dir, right) = profile().await;
    left.handle().save_mcp(mcp("left")).await.unwrap();
    right.handle().save_mcp(mcp("left")).await.unwrap();
    let consent = left
        .handle()
        .confirm_integration_start(IntegrationKind::Mcp, "left")
        .unwrap();
    assert!(matches!(
        right.handle().mcp_start("left", consent).await,
        Err(IntegrationError::ConsentRequired)
    ));
    let consent = left
        .handle()
        .confirm_integration_start(IntegrationKind::Mcp, "left")
        .unwrap();
    assert!(matches!(
        left.handle().mcp_start("other", consent).await,
        Err(IntegrationError::ConsentRequired)
    ));
    assert_eq!(
        left.handle().mcp_peers().await.unwrap()[0].state,
        PeerState::Stopped
    );
    assert_eq!(
        right.handle().mcp_peers().await.unwrap()[0].state,
        PeerState::Stopped
    );
    left.shutdown().await.unwrap();
    right.shutdown().await.unwrap();
}

#[tokio::test]
async fn editing_disabling_or_stopping_revokes_unconsumed_start_authority() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle.save_mcp(mcp("tools")).await.unwrap();
    let stale = handle
        .confirm_integration_start(IntegrationKind::Mcp, "tools")
        .unwrap();
    handle
        .save_mcp(McpEdit {
            name: "tools".into(),
            enabled: false,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(matches!(
        handle.mcp_start("tools", stale).await,
        Err(IntegrationError::ConsentExpired)
    ));
    let disabled = handle
        .confirm_integration_start(IntegrationKind::Mcp, "tools")
        .unwrap();
    assert!(matches!(
        handle.mcp_start("tools", disabled).await,
        Err(IntegrationError::Disabled)
    ));
    let stopped = handle
        .confirm_integration_start(IntegrationKind::Mcp, "tools")
        .unwrap();
    handle.mcp_stop("tools").await.unwrap();
    assert!(matches!(
        handle.mcp_start("tools", stopped).await,
        Err(IntegrationError::ConsentExpired)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_registry_preserves_secrets_without_restoring_process_authority() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_acp(AcpEdit {
            name: "editor".into(),
            enabled: true,
            command: SecretUpdate::Set(format!("/never-execute/{SECRET}")),
            args: Some(vec![SECRET.into()]),
            env: Some(BTreeMap::from([("KEY".into(), SECRET.into())])),
            ..Default::default()
        })
        .await
        .unwrap();
    handle
        .save_acp(AcpEdit {
            name: "editor".into(),
            enabled: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let peers = handle.acp_peers().await.unwrap();
    assert!(peers[0].has_secrets);
    assert!(!format!("{peers:?}").contains(SECRET));
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let reopened = tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap();
    let peers = reopened.handle().acp_peers().await.unwrap();
    assert_eq!(peers[0].name, "editor");
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert!(reopened.handle().acp_sessions().await.unwrap().is_empty());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn removing_one_saved_peer_preserves_siblings_and_reopening_preserves_only_configuration() {
    let (directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle.save_mcp(mcp("remove")).await.unwrap();
    handle.save_mcp(mcp("keep")).await.unwrap();
    handle.remove_mcp("remove").await.unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let reopened = tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap();
    let peers = reopened.handle().mcp_peers().await.unwrap();
    assert_eq!(
        peers
            .iter()
            .map(|peer| peer.name.as_str())
            .collect::<Vec<_>>(),
        ["keep"]
    );
    let saved = private_mcp(&directory);
    assert!(saved.get("remove").is_none());
    assert_eq!(saved["keep"]["command"], format!("/never-execute/{SECRET}"));
    assert_eq!(saved["keep"]["token"], SECRET);
    assert_eq!(peers[0].state, PeerState::Stopped);
    assert!(peers[0].has_secrets);
    assert!(!format!("{peers:?}").contains(SECRET));
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_start_cannot_borrow_another_profiles_local_confirmation() {
    let (_left_dir, left) = profile().await;
    let (_right_dir, right) = profile().await;
    let edit = || AcpEdit {
        name: "agent".into(),
        enabled: true,
        command: SecretUpdate::Set(format!("/never-execute/{SECRET}")),
        ..Default::default()
    };
    left.handle().save_acp(edit()).await.unwrap();
    right.handle().save_acp(edit()).await.unwrap();
    let consent = left
        .handle()
        .confirm_integration_start(IntegrationKind::Acp, "agent")
        .unwrap();
    assert!(matches!(
        right.handle().acp_start("agent", consent).await,
        Err(IntegrationError::ConsentRequired)
    ));
    assert!(right.handle().acp_sessions().await.unwrap().is_empty());
    let paths = ProfilePaths::preview(_left_dir.path()).unwrap();
    std::fs::write(paths.data.join("acp.json"), SECRET).unwrap();
    let error = left.handle().acp_peers().await.unwrap_err();
    assert!(matches!(error, IntegrationError::Storage));
    assert!(!format!("{error:?} {error}").contains(SECRET));
    left.shutdown().await.unwrap();
    right.shutdown().await.unwrap();
}

#[tokio::test]
async fn stale_session_and_permission_identifiers_never_spawn_or_echo_secrets() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    assert!(matches!(
        handle
            .mcp_call("not-running", "  ", serde_json::json!({}))
            .await,
        Err(IntegrationError::Invalid)
    ));
    assert!(matches!(
        handle
            .acp_answer("no-such-request", PermissionDecision::AllowOnce)
            .await,
        Err(IntegrationError::Expired)
    ));
    let errors = [
        handle.acp_prompt(SECRET, "hello".into()).await.unwrap_err(),
        handle.acp_cancel(SECRET).await.unwrap_err(),
        handle
            .acp_answer(SECRET, PermissionDecision::AllowOnce)
            .await
            .unwrap_err(),
        handle.acp_stop(SECRET).await.unwrap_err(),
    ];
    for error in errors {
        assert!(matches!(
            error,
            IntegrationError::NotFound | IntegrationError::Expired
        ));
        assert!(!format!("{error:?} {error}").contains(SECRET));
    }
    assert!(handle.acp_sessions().await.unwrap().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn discord_credentials_do_not_create_a_connection_or_a_false_running_state() {
    let (_directory, runtime) = profile().await;
    let handle = runtime.handle();
    handle
        .save_discord(DiscordEdit {
            settings: DiscordSettings::default().public_view(),
            token: SecretUpdate::Set(SECRET.into()),
        })
        .await
        .unwrap();
    let mut settings = handle.discord_settings().await.unwrap();
    assert!(settings.has_token);
    settings.enabled = true;
    settings.dms_enabled = true;
    handle
        .save_discord(DiscordEdit {
            settings,
            token: SecretUpdate::Keep,
        })
        .await
        .unwrap();
    let settings = handle.discord_settings().await.unwrap();
    assert!(settings.has_token && settings.dms_enabled);
    assert!(!format!("{settings:?}").contains(SECRET));
    let consent = handle
        .confirm_integration_start(IntegrationKind::Discord, "discord")
        .unwrap();
    assert!(matches!(
        handle.discord_start(consent).await,
        Err(IntegrationError::Unavailable)
    ));
    let status = handle.discord_status().await.unwrap();
    assert!(!status.available && !status.running && status.has_token);
    handle.discord_stop().await.unwrap();
    handle
        .save_discord(DiscordEdit {
            settings,
            token: SecretUpdate::Clear,
        })
        .await
        .unwrap();
    assert!(!handle.discord_status().await.unwrap().has_token);
    runtime.shutdown().await.unwrap();
}
