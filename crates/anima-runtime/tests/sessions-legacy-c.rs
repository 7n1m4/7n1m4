// SPDX-License-Identifier: MIT
//! Session lifecycle, cue parsing, and unavailable-dictation behaviors carried over from the legacy suite.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use anima_runtime::events::CueParser;
use anima_runtime::voice::VoiceError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, MessageRepo, SessionRepo, StoredMessage};
use anima_types::CueKind;
use serde_json::json;
use tokio::sync::mpsc;

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

#[tokio::test]
async fn dictation_without_an_admitted_provider_is_unavailable_and_emits_nothing() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let (input, receiver) = mpsc::channel(1);
    let (events, mut received) = mpsc::channel(4);
    let result = handle
        .run_dictation(receiver, events, Arc::new(AtomicBool::new(false)))
        .await;
    assert!(matches!(result, Err(VoiceError::Unavailable)));
    assert!(
        received.recv().await.is_none(),
        "no transcript or error event is invented"
    );
    assert!(
        input.send(Vec::<i16>::new()).await.is_err(),
        "the input side is closed"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancelled_dictation_never_opens_a_provider_session_or_emits_transcripts() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let (input, receiver) = mpsc::channel(1);
    let (events, mut received) = mpsc::channel(4);
    let result = handle
        .run_dictation(receiver, events, Arc::new(AtomicBool::new(true)))
        .await;
    assert!(matches!(result, Err(VoiceError::Cancelled)));
    assert!(received.recv().await.is_none());
    assert!(input.send(Vec::<i16>::new()).await.is_err());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn stored_session_and_message_counts_survive_runtime_reopen() {
    let (_directory, paths) = profile();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    let sessions = SessionRepo::new(database.clone());
    let messages = MessageRepo::new(database.clone());
    sessions.create("s1", "One").unwrap();
    sessions.create("s2", "Two").unwrap();
    for (id, session, text) in [("m1", "s1", "first"), ("m2", "s2", "second")] {
        messages
            .insert(&StoredMessage {
                id: id.into(),
                session_id: session.into(),
                role: "user".into(),
                content: text.into(),
                created_at: 1,
                metadata: json!({}),
            })
            .unwrap();
    }
    drop(database);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_eq!(handle.sessions().await.unwrap().len(), 2);
    assert_eq!(handle.history("s1").await.unwrap().len(), 1);
    assert_eq!(handle.history("s2").await.unwrap().len(), 1);
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = Runtime::open(paths).unwrap();
    assert_eq!(reopened.handle().sessions().await.unwrap().len(), 2);
    assert_eq!(reopened.handle().history("s1").await.unwrap().len(), 1);
    assert_eq!(reopened.handle().history("s2").await.unwrap().len(), 1);
    reopened.shutdown().await.unwrap();
}

#[test]
fn cue_durations_are_bounded_and_invalid_values_never_manufacture_a_deadline() {
    let mut parser = CueParser::default();
    let cues = parser.feed("<|ACT:emotion=happy,duration_ms=3000|>", false);
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].duration_ms, Some(3000));
    assert_eq!(
        cues[0].actor_id, "default",
        "no session or actor identity is invented"
    );
    for body in [
        "emotion=happy,duration_ms=-1",
        "emotion=happy,duration_ms=1.5",
        "emotion=happy,duration=abc",
        "emotion=happy,duration=NaN",
    ] {
        let cues = parser.feed(&format!("<|ACT:{body}|>"), false);
        assert_eq!(cues.len(), 1, "{body}");
        assert_eq!(cues[0].duration_ms, None, "{body} must not create a timer");
    }
    // Oversized but valid durations clamp to the runtime's 60s cap.
    let clamped = parser.feed("<|ACT:emotion=happy,duration_ms=100000|>", false);
    assert_eq!(clamped.len(), 1);
    assert_eq!(
        clamped[0].duration_ms,
        Some(60_000),
        "oversized durations clamp to the 60s cap"
    );
}

#[test]
fn interleaved_split_markers_keep_separate_turn_state() {
    let mut first = CueParser::default();
    let mut second = CueParser::default();
    assert!(first.feed("<|ACT:emotion=\"calm\"", false).is_empty());
    assert!(second.feed("<|ACT:motion=\"wave\"", false).is_empty());
    let first_cue = first.feed("|>", false);
    assert_eq!(first_cue.len(), 1);
    assert_eq!(
        (first_cue[0].kind, first_cue[0].tag.as_str()),
        (CueKind::Emotion, "calm")
    );
    let second_cue = second.feed("|>", false);
    assert_eq!(second_cue.len(), 1);
    assert_eq!(
        (second_cue[0].kind, second_cue[0].tag.as_str()),
        (CueKind::Motion, "wave")
    );
}

#[test]
fn cancelled_turn_markers_cannot_leak_into_another_session_turn() {
    let mut cancelled = CueParser::default();
    let mut other = CueParser::default();
    assert!(cancelled.feed("<|ACT:emotion=\"calm\"", false).is_empty());
    assert!(other.feed("<|ACT:vfx=\"fire\"", false).is_empty());
    assert!(
        cancelled.feed("", true).is_empty(),
        "finalization discards the abandoned partial"
    );
    assert!(
        cancelled.feed("|>", false).is_empty(),
        "no cue from the cancelled turn tail"
    );
    let cues = other.feed("|>", false);
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].tag, "fire");
}
