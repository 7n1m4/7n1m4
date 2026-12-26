// SPDX-License-Identifier: MIT
//! Profile opening and event delivery during application startup.

use anima_core::settings::{ChatSendMode, ChatSettings, SettingsSection};
use anima_core::CoreEvent;
use anima_runtime::{AppEvent, OpenError, ProfilePaths, Runtime};
use tokio::sync::broadcast::error::TryRecvError;

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

async fn open(paths: ProfilePaths) -> Runtime {
    tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap()
}

#[test]
fn chat_saved_between_registration_and_first_relay_poll_is_not_lost() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let executor = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    };
    let relay = executor();
    // Enter registers the application listener but cannot poll the worker.
    // Complete the edit on a separate setup executor before starting it.
    let mut early = {
        let _entered = relay.enter();
        handle.subscribe()
    };
    executor()
        .block_on(handle.update::<ChatSettings>(|s| s.send_mode = ChatSendMode::CtrlEnter))
        .unwrap();
    assert!(matches!(early.try_recv(), Err(TryRecvError::Empty)));

    relay.block_on(async {
        let event = tokio::time::timeout(std::time::Duration::from_secs(2), early.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(event, AppEvent::Core(CoreEvent::SettingsChanged { key }) if key == ChatSettings::KEY));
        assert!(matches!(early.try_recv(), Err(TryRecvError::Empty)));

        // A genuinely late subscriber starts with the saved shortcut, not
        // a replayed notification for a change preceding its own cursor.
        let mut late = handle.subscribe();
        assert_eq!(handle.settings::<ChatSettings>().await.unwrap().send_mode, ChatSendMode::CtrlEnter);
        assert!(matches!(late.try_recv(), Err(TryRecvError::Empty)));
        runtime.shutdown().await.unwrap();
    });
}

#[tokio::test]
async fn healthy_profile_open_supports_persisted_session_write_and_read() {
    let (_directory, paths) = profile();
    let runtime = open(paths.clone()).await;
    let handle = runtime.handle();
    let created = handle.create_session("Persisted session").await.unwrap();
    let sessions = handle.sessions().await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, created.id);
    assert_eq!(sessions[0].title, "Persisted session");
    runtime.shutdown().await.unwrap();

    let reopened = open(paths).await;
    let sessions = reopened.handle().sessions().await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, created.id);
    assert_eq!(sessions[0].title, "Persisted session");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn outbound_tls_can_offer_a_client_hello_after_profile_open() {
    let (_directory, paths) = profile();
    let runtime = open(paths).await;
    // Use the implicit provider path used by outbound clients. With ring and
    // aws-lc-rs unified in a workspace build the builder cannot infer a default.
    let config = rustls::ClientConfig::builder()
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
    let mut client = rustls::ClientConnection::new(
        std::sync::Arc::new(config),
        "provider.invalid".try_into().unwrap(),
    )
    .unwrap();
    let mut hello = Vec::new();
    client.write_tls(&mut hello).unwrap();
    assert_eq!(
        hello.first().copied(),
        Some(u8::from(rustls::ContentType::Handshake))
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn directory_occupying_database_path_fails_open_without_panicking() {
    let (_directory, paths) = profile();
    std::fs::create_dir_all(paths.data.join("airi.sqlite")).unwrap();
    let result = tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap();
    assert!(matches!(
        result,
        Err(OpenError::InvalidPath | OpenError::Storage)
    ));
}
