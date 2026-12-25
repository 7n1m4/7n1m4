// SPDX-License-Identifier: MIT
//! Ported legacy Live-session cases that only exist as public runtime behavior:
//! an unauthenticated Live invocation refuses before any provider socket or
//! event, keeps its input channel closed, and leaves capacity reusable. The old
//! Flutter `LiveSessionRelayClient`/`LiveSessionController` RPC + MockDaemon
//! transport and its session identifiers are gone; the typed `run_live` /
//! `run_dictation` channels are the surviving surface.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anima_runtime::live::LiveInput;
use anima_runtime::voice::VoiceError;
use anima_runtime::{ProfilePaths, Runtime, RuntimeError, RuntimeHandle};
use tokio::sync::mpsc;

fn profile() -> (tempfile::TempDir, Runtime, RuntimeHandle) {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    (directory, runtime, handle)
}

/// Run one unauthenticated Live invocation and collect whatever it emitted.
async fn run_once(
    handle: &RuntimeHandle,
    grounding: bool,
) -> (Result<(), VoiceError>, Vec<anima_runtime::live::LiveEvent>) {
    let (_input, receiver) = mpsc::channel::<LiveInput>(1);
    let (events, mut received) = mpsc::channel(8);
    let result = handle
        .run_live(
            receiver,
            events,
            Arc::new(AtomicBool::new(false)),
            grounding,
        )
        .await;
    let mut collected = Vec::new();
    while let Ok(event) = received.try_recv() {
        collected.push(event);
    }
    (result, collected)
}

#[tokio::test]
async fn live_invocation_with_explicit_grounding_still_refuses_before_events_or_capture() {
    let (_directory, _runtime, handle) = profile();
    let (_input, receiver) = mpsc::channel::<LiveInput>(1);
    let (events, mut received) = mpsc::channel(8);
    let result = handle
        .run_live(receiver, events, Arc::new(AtomicBool::new(false)), true)
        .await;
    assert!(matches!(result, Err(VoiceError::Unavailable)));
    assert!(received.try_recv().is_err());
}

#[tokio::test]
async fn refused_live_invocation_leaves_its_input_channel_closed_for_late_text_and_audio() {
    let (_directory, _runtime, handle) = profile();
    let (input, receiver) = mpsc::channel::<LiveInput>(1);
    let (events, mut received) = mpsc::channel(8);
    let cancel = Arc::new(AtomicBool::new(false));
    let result = handle
        .run_live(receiver, events, Arc::clone(&cancel), false)
        .await;
    assert!(matches!(result, Err(VoiceError::Unavailable)));
    assert!(received.try_recv().is_err());
    assert!(input.send(LiveInput::Text("late".into())).await.is_err());
    assert!(input.send(LiveInput::Audio(vec![9, 0])).await.is_err());
    assert!(input.send(LiveInput::End).await.is_err());
    assert!(cancel.load(Ordering::Acquire));
}

#[tokio::test]
async fn repeated_unavailable_live_invocations_reuse_capacity_without_cross_session_events() {
    let (_directory, _runtime, handle) = profile();
    for _ in 0..4 {
        let (result, events) = run_once(&handle, false).await;
        assert!(matches!(result, Err(VoiceError::Unavailable)));
        assert!(events.is_empty());
    }
}

#[tokio::test]
async fn shutdown_rejects_live_and_dictation_before_any_event_with_the_closed_error() {
    let (_directory, runtime, handle) = profile();
    runtime.shutdown().await.unwrap();
    let (_input, receiver) = mpsc::channel::<LiveInput>(1);
    let (events, mut received) = mpsc::channel(8);
    let result = handle
        .run_live(receiver, events, Arc::new(AtomicBool::new(false)), false)
        .await;
    assert!(matches!(
        result,
        Err(VoiceError::Runtime(RuntimeError::Closed))
    ));
    assert!(received.try_recv().is_err());
    let (_input, receiver) = mpsc::channel::<Vec<i16>>(1);
    let (events, mut received) = mpsc::channel(8);
    let result = handle
        .run_dictation(receiver, events, Arc::new(AtomicBool::new(false)))
        .await;
    assert!(matches!(
        result,
        Err(VoiceError::Runtime(RuntimeError::Closed))
    ));
    assert!(received.try_recv().is_err());
}
