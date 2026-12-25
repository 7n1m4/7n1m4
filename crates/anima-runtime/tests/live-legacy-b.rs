// SPDX-License-Identifier: MIT
//! Legacy live-relay admission behaviors against the local runtime API.

use std::sync::{atomic::AtomicBool, Arc};

use anima_runtime::{live::LiveInput, voice::VoiceError, ProfilePaths, Runtime};
use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider};
use serde_json::json;
use tokio::sync::mpsc;

fn runtime_with_google_key(key: &str) -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    ProviderRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap())
        .upsert_instance(&StoredProvider {
            id: "google-generative-ai".into(),
            instance_id: String::new(),
            kind: ProviderKind::GoogleGemini,
            config: json!({"api_key": key}),
            enabled: true,
            updated_at: 0,
            label: String::new(),
            is_primary: true,
        })
        .unwrap();
    (directory, Runtime::open(paths).unwrap())
}

#[tokio::test]
async fn blank_google_key_variants_are_rejected_without_a_live_session() {
    for key in ["", " ", " \t\n ", "********"] {
        let (_directory, runtime) = runtime_with_google_key(key);
        let handle = runtime.handle();
        for _ in 0..2 {
            let (input, receiver) = mpsc::channel(1);
            let (events, mut received) = mpsc::channel(8);
            assert!(
                matches!(
                    handle
                        .run_live(receiver, events, Arc::new(AtomicBool::new(false)), false)
                        .await,
                    Err(VoiceError::Unavailable)
                ),
                "key {key:?} must be rejected"
            );
            assert!(received.recv().await.is_none(), "no events for key {key:?}");
            assert!(
                input.send(LiveInput::Text("hi".into())).await.is_err(),
                "no session accepts input for key {key:?}"
            );
        }
        runtime.shutdown().await.unwrap();
    }
}
