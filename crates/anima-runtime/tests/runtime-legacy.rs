// SPDX-License-Identifier: MIT
//! Profile-open health behavior carried over from the legacy daemon service.

use anima_runtime::{OpenError, ProfilePaths, Runtime};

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
