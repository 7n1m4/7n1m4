// SPDX-License-Identifier: MIT
//! Dictation lifecycle without an open session: input and close are refused, not queued.

use std::sync::{atomic::AtomicBool, Arc};

use anima_runtime::{voice::VoiceError, ProfilePaths, Runtime};
use tokio::sync::mpsc;

fn profile() -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
    (directory, runtime)
}

#[tokio::test]
async fn dictation_rejects_samples_when_no_session_is_open() {
    let (_directory, runtime) = profile();
    let handle = runtime.handle();
    let (input, receiver) = mpsc::channel(1);
    input.send(vec![1, 2, 3]).await.unwrap();
    let (events, mut received) = mpsc::channel(8);
    assert!(matches!(
        handle
            .run_dictation(receiver, events, Arc::new(AtomicBool::new(false)))
            .await,
        Err(VoiceError::Unavailable)
    ));
    assert!(received.recv().await.is_none());
    assert!(
        input.send(vec![4]).await.is_err(),
        "no session accepts samples after rejection"
    );
}

#[tokio::test]
async fn closing_a_never_opened_dictation_is_an_idempotent_noop() {
    let (_directory, runtime) = profile();
    let handle = runtime.handle();
    for _ in 0..2 {
        let (input, receiver) = mpsc::channel::<Vec<i16>>(1);
        drop(input);
        let (events, mut received) = mpsc::channel(1);
        handle
            .run_dictation(receiver, events, Arc::new(AtomicBool::new(false)))
            .await
            .unwrap();
        assert!(received.recv().await.is_none());
    }
}
