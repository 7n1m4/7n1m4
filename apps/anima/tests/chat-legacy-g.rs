// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

//! Legacy chat composer/marker/cue cases against the real runtime owners.

use anima_core::acting::CueParser;
use anima_runtime::display::strip_markers;
use anima_runtime::{ProfilePaths, Runtime as Companion, RuntimeHandle};
use anima_types::{ChatSendRequest, CueKind};
use std::time::{Duration, Instant};
use tempfile::TempDir;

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

fn open() -> (
    TempDir,
    tokio::runtime::Runtime,
    Companion,
    RuntimeHandle,
    String,
) {
    let directory = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async {
        Companion::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap()
    });
    let handle = runtime.handle();
    let session = executor.block_on(async {
        handle
            .create_session_with_metadata("First conversation", serde_json::json!({}))
            .await
            .unwrap()
            .id
    });
    (directory, executor, runtime, handle, session)
}

#[test]
fn closed_runtime_rejects_send_without_recording_and_preserves_draft() {
    let directory = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let (session, sent) = {
        let runtime = executor.block_on(async { Companion::open(paths.clone()).unwrap() });
        let handle = runtime.handle();
        let session = executor.block_on(async {
            handle
                .create_session_with_metadata("First conversation", serde_json::json!({}))
                .await
                .unwrap()
                .id
        });
        executor.block_on(async {
            handle.set_draft(&session, "hi".into()).await.unwrap();
            runtime.shutdown().await.unwrap();
        });
        let sent = executor.block_on(async { handle.send(request(&session, "hi")).await });
        (session, sent)
    };
    assert!(sent.is_err(), "a closed runtime must reject sends");
    let reopened = executor.block_on(async { Companion::open(paths).unwrap() });
    let handle = reopened.handle();
    executor.block_on(async {
        assert!(handle.history(&session).await.unwrap().is_empty());
        assert_eq!(handle.draft(&session).await.unwrap(), "hi");
        reopened.shutdown().await.unwrap();
    });
}

fn wait_turn_terminal(executor: &tokio::runtime::Runtime, handle: &RuntimeHandle, session: &str) {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        let turn = executor.block_on(async { handle.turn(session).await.unwrap() });
        if let Some(turn) = turn {
            if turn.outcome.is_some() {
                return;
            }
        }
        assert!(Instant::now() < end, "turn did not settle");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn refused_stop_returns_false_and_keeps_history() {
    let (_directory, executor, _runtime, handle, session) = open();
    executor.block_on(async { handle.send(request(&session, "hi")).await.unwrap() });
    wait_turn_terminal(&executor, &handle, &session);
    let before = executor.block_on(async { handle.history(&session).await.unwrap() });
    assert_eq!(before.len(), 1, "the accepted user turn stays recorded");
    assert_eq!(before[0].content, "hi");
    let refused = executor.block_on(async { handle.stop(&session, "missing-id").await.unwrap() });
    assert!(
        !refused,
        "stopping a message that is not the active turn is refused"
    );
    let rows = executor.block_on(async { handle.history(&session).await.unwrap() });
    assert_eq!(
        rows, before,
        "refused stop keeps exactly the pre-stop history"
    );
    executor.block_on(async { _runtime.shutdown().await.unwrap() });
}

#[test]
fn strip_markers_is_idempotent_on_mixed_input() {
    let raw = "a<|ACT|>b<|ACTOR x>c<|oops\nd<|DELAY 5>e";
    assert_eq!(strip_markers(raw).as_ref(), "abc<|oops\nde");
    let once = strip_markers(raw).into_owned();
    assert_eq!(strip_markers(&once).as_ref(), once);

    assert_eq!(
        strip_markers("Sure<|ACT:emotion=happy|>, opening<|ACTOR\tLead> the scene.").as_ref(),
        "Sure, opening the scene.",
    );
}

#[test]
fn cue_clamps_intensity_and_drops_malformed_markers() {
    let mut parser = CueParser::default();
    let motion = parser.feed("<|ACT:motion=wave,intensity=1.7|>", true);
    assert_eq!(motion.len(), 1);
    assert_eq!(motion[0].kind, CueKind::Motion);
    assert_eq!(motion[0].tag, "wave");
    assert_eq!(motion[0].intensity, 1.0);

    let vfx = parser.feed("<|ACT:vfx=sparkle,intensity=0.25|>", true);
    assert_eq!(vfx.len(), 1);
    assert_eq!(vfx[0].kind, CueKind::Vfx);
    assert_eq!(vfx[0].intensity, 0.25);

    let malformed = parser.feed("<|ACT:|><|ACT:emotion=\"   \"|>", true);
    assert!(malformed.is_empty(), "blank cue tags are dropped");
}
