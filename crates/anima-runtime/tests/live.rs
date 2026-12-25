// SPDX-License-Identifier: MIT
//! Live-provider admission without network, devices, or ambient credentials.

use std::sync::{atomic::AtomicBool, Arc};

use anima_runtime::{live::LiveInput, voice::VoiceError, ProfilePaths, Runtime, RuntimeError};
use tokio::sync::mpsc;

fn profile() -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
    (directory, runtime)
}

#[tokio::test]
async fn absent_keys_reject_both_sessions_before_ready_or_transcripts() {
    let (_directory, runtime) = profile();
    let handle = runtime.handle();
    let (input, receiver) = mpsc::channel(1);
    let (events, mut received) = mpsc::channel(8);
    let cancel = Arc::new(AtomicBool::new(false));
    assert!(matches!(
        handle
            .run_live(receiver, events, cancel.clone(), false)
            .await,
        Err(VoiceError::Unavailable)
    ));
    assert!(received.recv().await.is_none());
    assert!(input.send(LiveInput::Text("hi".into())).await.is_err());
    assert!(cancel.load(std::sync::atomic::Ordering::Acquire));

    handle
        .update::<anima_core::settings::HearingSettings>(|settings| {
            settings.active_provider = "deepgram-transcription".into();
        })
        .await
        .unwrap();
    let (_input, receiver) = mpsc::channel(1);
    let (events, mut received) = mpsc::channel(8);
    assert!(matches!(
        handle
            .run_dictation(receiver, events, Arc::new(AtomicBool::new(false)))
            .await,
        Err(VoiceError::Unavailable)
    ));
    assert!(received.recv().await.is_none());
}

#[tokio::test]
async fn stop_all_fences_deferred_recording_dictation_and_live_but_not_a_fresh_request() {
    let (_directory, runtime) = profile();
    let handle = runtime.handle();
    handle
        .update::<anima_core::settings::HearingSettings>(|s| {
            s.active_provider = "deepgram-transcription:missing".into();
        })
        .await
        .unwrap();
    let route = handle.voice_route().unwrap();
    handle.stop_speech().unwrap();
    assert!(matches!(
        route.transcribe(vec![1]).await,
        Err(VoiceError::Unavailable)
    ));
    let route = handle.voice_route().unwrap();
    let (input, receiver) = mpsc::channel(1);
    let (events, mut received) = mpsc::channel(1);
    input.send(LiveInput::Audio(vec![1, -2])).await.unwrap();
    let deferred = route.run_live(receiver, events, Arc::new(AtomicBool::new(false)), false);
    handle.stop_audio().unwrap();
    assert!(matches!(deferred.await, Err(VoiceError::Cancelled)));
    assert!(received.recv().await.is_none());
    assert!(matches!(
        route.transcribe(vec![1]).await,
        Err(VoiceError::Cancelled)
    ));
    let (input, receiver) = mpsc::channel(1);
    let (events, mut received) = mpsc::channel(1);
    input.send(vec![1, -2]).await.unwrap();
    assert!(matches!(
        route
            .run_dictation(receiver, events, Arc::new(AtomicBool::new(false)))
            .await,
        Err(VoiceError::Cancelled)
    ));
    assert!(received.recv().await.is_none());
    assert!(matches!(
        handle.transcribe(vec![1]).await,
        Err(VoiceError::Unavailable)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancel_and_closed_input_cannot_start_a_provider_session() {
    let (_directory, runtime) = profile();
    let handle = runtime.handle();
    let (_input, receiver) = mpsc::channel(1);
    let (events, mut received) = mpsc::channel(1);
    assert!(matches!(
        handle
            .run_live(receiver, events, Arc::new(AtomicBool::new(true)), true)
            .await,
        Err(VoiceError::Cancelled)
    ));
    assert!(received.recv().await.is_none());

    let (input, receiver) = mpsc::channel::<LiveInput>(1);
    drop(input);
    let (events, mut received) = mpsc::channel(1);
    handle
        .run_live(receiver, events, Arc::new(AtomicBool::new(false)), false)
        .await
        .unwrap();
    assert!(received.recv().await.is_none());

    let (input, receiver) = mpsc::channel(1);
    drop(input);
    let (events, mut received) = mpsc::channel(1);
    handle
        .run_dictation(receiver, events, Arc::new(AtomicBool::new(false)))
        .await
        .unwrap();
    assert!(received.recv().await.is_none());
}

#[tokio::test]
async fn a_closed_runtime_rejects_before_waiting_for_the_first_frame() {
    let (_directory, runtime) = profile();
    let handle = runtime.handle();
    runtime.shutdown().await.unwrap();
    let (_input, receiver) = mpsc::channel(1);
    let (events, mut received) = mpsc::channel(1);
    assert!(matches!(
        handle
            .run_live(receiver, events, Arc::new(AtomicBool::new(false)), false)
            .await,
        Err(VoiceError::Runtime(RuntimeError::Closed))
    ));
    assert!(received.recv().await.is_none());
    let (_input, receiver) = mpsc::channel(1);
    let (events, mut received) = mpsc::channel(1);
    assert!(matches!(
        handle
            .run_dictation(receiver, events, Arc::new(AtomicBool::new(false)))
            .await,
        Err(VoiceError::Runtime(RuntimeError::Closed))
    ));
    assert!(received.recv().await.is_none());
}
