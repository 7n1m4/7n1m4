// SPDX-License-Identifier: MIT

use anima_core::settings::SpeechSettings;
use anima_runtime::voice::{
    apply_ust, BracketAction, CodeBlockAction, IntentBehavior, IntentOptions, LinkMode, Meter, Pcm,
    ReplacementKind, ReplacementRule, SpeechInput, SpeechIntent, SpeechPriority, TtsChunker,
    UstOptions, Voice, VoiceBackend, VoiceError, VoiceEvent, VoiceSettings,
};
use async_trait::async_trait;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

fn pcm(value: f32) -> Pcm {
    Pcm {
        samples: vec![value, -value, 0.0, value],
        rate: 16_000,
        channels: 2,
    }
}

enum Call {
    Synthesize(String, oneshot::Sender<Result<Pcm, VoiceError>>),
    Play {
        pcm: Pcm,
        output: String,
        volume: f32,
        cancel: Arc<AtomicBool>,
        meter: Meter,
        done: oneshot::Sender<Result<(), VoiceError>>,
    },
}

struct Backend {
    calls: mpsc::UnboundedSender<Call>,
    events: mpsc::UnboundedSender<VoiceEvent>,
    settings: VoiceSettings,
}

#[async_trait]
impl VoiceBackend for Backend {
    async fn settings(&self) -> Result<VoiceSettings, VoiceError> {
        Ok(self.settings.clone())
    }

    async fn synthesize(&self, text: &str) -> Result<Pcm, VoiceError> {
        let (done, result) = oneshot::channel();
        self.calls
            .send(Call::Synthesize(text.to_owned(), done))
            .unwrap();
        result.await.unwrap_or(Err(VoiceError::Failed))
    }

    async fn play(
        &self,
        pcm: Pcm,
        settings: &VoiceSettings,
        cancel: Arc<AtomicBool>,
        meter: Meter,
    ) -> Result<(), VoiceError> {
        let (done, result) = oneshot::channel();
        self.calls
            .send(Call::Play {
                pcm,
                output: settings.output.clone(),
                volume: settings.volume,
                cancel,
                meter,
                done,
            })
            .unwrap();
        result.await.unwrap_or(Err(VoiceError::Failed))
    }

    fn event(&self, event: VoiceEvent) {
        self.events.send(event).unwrap();
    }
}

fn make_backend(
    settings: VoiceSettings,
) -> (
    Arc<dyn VoiceBackend>,
    mpsc::UnboundedReceiver<Call>,
    mpsc::UnboundedReceiver<VoiceEvent>,
) {
    let (calls, receiver) = mpsc::unbounded_channel();
    let (events, notifications) = mpsc::unbounded_channel();
    (
        Arc::new(Backend {
            calls,
            events,
            settings,
        }),
        receiver,
        notifications,
    )
}

async fn next(calls: &mut mpsc::UnboundedReceiver<Call>) -> Call {
    tokio::time::timeout(std::time::Duration::from_secs(2), calls.recv())
        .await
        .unwrap()
        .unwrap()
}

fn audio(
    voice: &Voice,
    backend: &Arc<dyn VoiceBackend>,
    id: &str,
    value: f32,
    priority: SpeechPriority,
    behavior: IntentBehavior,
) -> SpeechIntent {
    voice
        .enqueue(
            Arc::clone(backend),
            SpeechInput::Pcm(pcm(value)),
            IntentOptions {
                id: Some(id.to_owned()),
                priority,
                behavior,
            },
        )
        .unwrap()
}

async fn finish(calls: &mut mpsc::UnboundedReceiver<Call>, value: f32) {
    match next(calls).await {
        Call::Play {
            pcm: actual, done, ..
        } => {
            assert_eq!(actual, pcm(value));
            done.send(Ok(())).unwrap();
        }
        Call::Synthesize(..) => panic!("raw PCM must not be synthesized"),
    }
}

#[tokio::test]
async fn one_queue_preserves_pcm_preferences_priority_and_fifo_receipts() {
    let voice = Voice::default();
    let (backend, mut calls, _events) = make_backend(VoiceSettings {
        output: "chosen-output".into(),
        volume: 0.35,
        ..VoiceSettings::default()
    });
    voice.stop();
    voice.stop();
    let a = audio(
        &voice,
        &backend,
        "active",
        0.1,
        SpeechPriority::Low,
        IntentBehavior::Queue,
    );
    let first = next(&mut calls).await;
    let b = audio(
        &voice,
        &backend,
        "normal",
        0.2,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    let c = audio(
        &voice,
        &backend,
        "high-first",
        0.3,
        SpeechPriority::High,
        IntentBehavior::Queue,
    );
    let d = audio(
        &voice,
        &backend,
        "high-second",
        0.4,
        SpeechPriority::High,
        IntentBehavior::Queue,
    );
    if let Call::Play {
        pcm: actual,
        output,
        volume,
        cancel,
        done,
        ..
    } = first
    {
        assert_eq!(actual, pcm(0.1));
        assert_eq!(output, "chosen-output");
        assert_eq!(volume, 0.35);
        assert!(!cancel.load(Ordering::Acquire));
        done.send(Ok(())).unwrap();
    } else {
        panic!("expected playback");
    }
    finish(&mut calls, 0.3).await;
    finish(&mut calls, 0.4).await;
    finish(&mut calls, 0.2).await;
    for (intent, id) in [
        (a, "active"),
        (c, "high-first"),
        (d, "high-second"),
        (b, "normal"),
    ] {
        let receipt = intent.wait().await.unwrap();
        assert_eq!(receipt.id, id);
        assert!(!receipt.aborted);
        assert_eq!(receipt.chunks, 1);
        assert!(receipt.completed_at >= receipt.started_at);
    }
    assert_eq!(voice.pending(), 0);
    assert!(!voice.is_playing());
}

#[tokio::test]
async fn text_is_transformed_then_chunked_and_each_real_payload_plays_once() {
    let voice = Voice::default();
    let (backend, mut calls, _events) = make_backend(VoiceSettings {
        ust: UstOptions::default(),
        ..VoiceSettings::default()
    });
    let text = "*smiles* Hello world. How are you? I am fine!<|ACT:smile|>";
    let intent = voice
        .enqueue(
            backend,
            SpeechInput::Text(text.into()),
            IntentOptions::default(),
        )
        .unwrap();
    for (index, expected) in ["Hello world.", "How are you?", "I am fine!"]
        .into_iter()
        .enumerate()
    {
        if let Call::Synthesize(actual, done) = next(&mut calls).await {
            assert_eq!(actual, expected);
            done.send(Ok(pcm((index + 1) as f32 / 10.0))).unwrap();
        } else {
            panic!("synthesis must precede its playback");
        }
        finish(&mut calls, (index + 1) as f32 / 10.0).await;
    }
    let receipt = intent.wait().await.unwrap();
    assert_eq!(receipt.text.as_deref(), Some(text));
    assert_eq!(receipt.chunks, 3);
    assert!(!receipt.aborted);
}

#[tokio::test]
async fn interrupt_threshold_and_replace_preserve_pending_survivors() {
    for (active, incoming, behavior, interrupts) in [
        (
            SpeechPriority::High,
            SpeechPriority::Low,
            IntentBehavior::Interrupt,
            false,
        ),
        (
            SpeechPriority::High,
            SpeechPriority::High,
            IntentBehavior::Interrupt,
            true,
        ),
        (
            SpeechPriority::Critical,
            SpeechPriority::Low,
            IntentBehavior::Replace,
            true,
        ),
    ] {
        let voice = Voice::default();
        let (backend, mut calls, _events) = make_backend(VoiceSettings::default());
        let old = audio(&voice, &backend, "old", 0.1, active, IntentBehavior::Queue);
        let Call::Play { cancel, done, .. } = next(&mut calls).await else {
            panic!()
        };
        let survivor = audio(
            &voice,
            &backend,
            "survivor",
            0.2,
            SpeechPriority::Critical,
            IntentBehavior::Queue,
        );
        let incoming = audio(&voice, &backend, "incoming", 0.3, incoming, behavior);
        assert_eq!(cancel.load(Ordering::Acquire), interrupts);
        if interrupts {
            finish(&mut calls, 0.3).await;
            assert!(done.send(Err(VoiceError::Failed)).is_err());
            finish(&mut calls, 0.2).await;
        } else {
            done.send(Ok(())).unwrap();
            finish(&mut calls, 0.2).await;
            finish(&mut calls, 0.3).await;
        }
        assert_eq!(old.wait().await.unwrap().aborted, interrupts);
        assert!(!incoming.wait().await.unwrap().aborted);
        assert!(!survivor.wait().await.unwrap().aborted);
    }
}

#[tokio::test]
async fn stop_during_preparation_discards_late_media_and_queued_tail() {
    let voice = Voice::default();
    let (backend, mut calls, mut events) = make_backend(VoiceSettings::default());
    let old = voice
        .enqueue(
            Arc::clone(&backend),
            SpeechInput::Text("A pending synthesis.".into()),
            IntentOptions::default(),
        )
        .unwrap();
    let Call::Synthesize(_, delayed) = next(&mut calls).await else {
        panic!()
    };
    let tail = audio(
        &voice,
        &backend,
        "tail",
        0.2,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    let tail_two = audio(
        &voice,
        &backend,
        "tail-two",
        0.25,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    voice.stop();
    let fresh = audio(
        &voice,
        &backend,
        "fresh",
        0.3,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    finish(&mut calls, 0.3).await;
    assert!(matches!(old.wait().await, Err(VoiceError::Cancelled)));
    assert!(matches!(tail.wait().await, Err(VoiceError::Cancelled)));
    assert!(matches!(tail_two.wait().await, Err(VoiceError::Cancelled)));
    assert!(delayed.send(Err(VoiceError::Unavailable)).is_err());
    assert!(!fresh.wait().await.unwrap().aborted);
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(
            event,
            VoiceEvent::Error(_) | VoiceEvent::Level(_)
        ));
    }
    assert_eq!(voice.pending(), 0);
}

#[tokio::test]
async fn cancellation_suppresses_stale_rms_and_failures_without_poisoning_fresh_playback() {
    let voice = Voice::default();
    let (backend, mut calls, mut events) = make_backend(VoiceSettings::default());
    let old = audio(
        &voice,
        &backend,
        "old",
        0.1,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    let Call::Play {
        meter: old_meter,
        cancel,
        done: late,
        ..
    } = next(&mut calls).await
    else {
        panic!()
    };
    old_meter(0.25);
    old_meter(0.75);
    let level = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(level, VoiceEvent::Level(level) if level == 0.75));
    voice.stop();
    assert!(cancel.load(Ordering::Acquire));
    assert!(matches!(events.recv().await.unwrap(), VoiceEvent::Stopped));
    let fresh = audio(
        &voice,
        &backend,
        "fresh",
        0.2,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    let Call::Play { meter, done, .. } = next(&mut calls).await else {
        panic!()
    };
    old_meter(0.99);
    assert!(late.send(Err(VoiceError::Failed)).is_err());
    assert!(events.try_recv().is_err());
    meter(0.4);
    let level = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(level, VoiceEvent::Level(level) if level == 0.4));
    done.send(Ok(())).unwrap();
    assert!(old.wait().await.unwrap().aborted);
    assert!(!fresh.wait().await.unwrap().aborted);
    assert!(matches!(events.recv().await.unwrap(), VoiceEvent::Stopped));
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn pause_cancels_preparation_and_playback_and_requires_explicit_resume() {
    for preparing in [true, false] {
        let voice = Voice::default();
        let (backend, mut calls, _events) = make_backend(VoiceSettings::default());
        let intent = if preparing {
            voice
                .enqueue(
                    Arc::clone(&backend),
                    SpeechInput::Text("Do not resume me.".into()),
                    IntentOptions::default(),
                )
                .unwrap()
        } else {
            audio(
                &voice,
                &backend,
                "playing",
                0.1,
                SpeechPriority::Normal,
                IntentBehavior::Queue,
            )
        };
        let active = next(&mut calls).await;
        voice.pause();
        let result = voice.enqueue(
            Arc::clone(&backend),
            SpeechInput::Pcm(pcm(0.2)),
            IntentOptions::default(),
        );
        assert!(matches!(result, Err(VoiceError::Denied)));
        voice.resume();
        let fresh = audio(
            &voice,
            &backend,
            "fresh",
            0.3,
            SpeechPriority::Normal,
            IntentBehavior::Queue,
        );
        finish(&mut calls, 0.3).await;
        match active {
            Call::Synthesize(_, done) => assert!(done.send(Ok(pcm(0.9))).is_err()),
            Call::Play { cancel, done, .. } => {
                assert!(cancel.load(Ordering::Acquire));
                assert!(done.send(Ok(())).is_err());
            }
        }
        if preparing {
            assert!(matches!(intent.wait().await, Err(VoiceError::Cancelled)));
        } else {
            assert!(intent.wait().await.unwrap().aborted);
        }
        assert!(!fresh.wait().await.unwrap().aborted);
    }
}

#[tokio::test]
async fn duplicate_ids_and_stale_tickets_cannot_unregister_or_cancel_the_new_owner() {
    let voice = Voice::default();
    let (backend, mut calls, _events) = make_backend(VoiceSettings::default());
    let blocker = audio(
        &voice,
        &backend,
        "blocker",
        0.1,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    let Call::Play { done, .. } = next(&mut calls).await else {
        panic!()
    };
    let first = audio(
        &voice,
        &backend,
        "duplicate",
        0.2,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    let second = audio(
        &voice,
        &backend,
        "duplicate",
        0.3,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    first.cancel();
    assert!(matches!(first.wait().await, Err(VoiceError::Cancelled)));
    done.send(Ok(())).unwrap();
    let Call::Play {
        pcm: actual,
        cancel,
        ..
    } = next(&mut calls).await
    else {
        panic!()
    };
    assert_eq!(actual, pcm(0.3));
    assert!(voice.cancel("duplicate"));
    assert!(cancel.load(Ordering::Acquire));
    let survivor = audio(
        &voice,
        &backend,
        "survivor",
        0.4,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    finish(&mut calls, 0.4).await;
    assert!(second.wait().await.unwrap().aborted);
    assert!(!blocker.wait().await.unwrap().aborted);
    assert!(!survivor.wait().await.unwrap().aborted);
}

#[tokio::test]
async fn pending_cancel_and_active_interrupt_leave_survivors_once_in_fifo_order() {
    for interrupt in [false, true] {
        let voice = Voice::default();
        let (backend, mut calls, _events) = make_backend(VoiceSettings::default());
        let active = audio(
            &voice,
            &backend,
            "active",
            0.1,
            SpeechPriority::Normal,
            IntentBehavior::Queue,
        );
        let Call::Play { cancel, done, .. } = next(&mut calls).await else {
            panic!()
        };
        let removed = audio(
            &voice,
            &backend,
            "removed",
            0.2,
            SpeechPriority::High,
            IntentBehavior::Queue,
        );
        let b = audio(
            &voice,
            &backend,
            "b",
            0.3,
            SpeechPriority::Normal,
            IntentBehavior::Queue,
        );
        let c = audio(
            &voice,
            &backend,
            "c",
            0.4,
            SpeechPriority::Normal,
            IntentBehavior::Queue,
        );
        removed.cancel();
        if interrupt {
            voice.interrupt();
        } else {
            done.send(Ok(())).unwrap();
        }
        assert_eq!(cancel.load(Ordering::Acquire), interrupt);
        finish(&mut calls, 0.3).await;
        finish(&mut calls, 0.4).await;
        assert_eq!(active.wait().await.unwrap().aborted, interrupt);
        assert!(matches!(removed.wait().await, Err(VoiceError::Cancelled)));
        assert!(!b.wait().await.unwrap().aborted);
        assert!(!c.wait().await.unwrap().aborted);
        assert_eq!(voice.pending(), 0);
    }
}

#[tokio::test]
async fn synthesis_and_device_errors_are_visible_and_do_not_wedge_the_queue() {
    let voice = Voice::default();
    let (backend, mut calls, mut events) = make_backend(VoiceSettings::default());
    let bad = voice
        .enqueue(
            Arc::clone(&backend),
            SpeechInput::Text("Cannot synthesize this.".into()),
            IntentOptions::default(),
        )
        .unwrap();
    let Call::Synthesize(_, done) = next(&mut calls).await else {
        panic!()
    };
    let failed_play = audio(
        &voice,
        &backend,
        "device",
        0.2,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    let good = audio(
        &voice,
        &backend,
        "good",
        0.3,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    done.send(Err(VoiceError::Unavailable)).unwrap();
    let Call::Play { done, .. } = next(&mut calls).await else {
        panic!()
    };
    done.send(Err(VoiceError::Denied)).unwrap();
    finish(&mut calls, 0.3).await;
    assert!(matches!(bad.wait().await, Err(VoiceError::Unavailable)));
    assert!(matches!(failed_play.wait().await, Err(VoiceError::Denied)));
    assert!(!good.wait().await.unwrap().aborted);
    let mut failures = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let VoiceEvent::Error(error) = event {
            failures.push(error);
        }
    }
    assert!(matches!(
        failures.as_slice(),
        [VoiceError::Unavailable, VoiceError::Denied]
    ));
}

#[tokio::test]
async fn invalid_media_muting_and_disabled_speech_never_report_fake_playback_success() {
    let voice = Voice::default();
    let (backend, mut calls, _events) = make_backend(VoiceSettings::default());
    for invalid in [
        Pcm {
            samples: vec![],
            rate: 16_000,
            channels: 1,
        },
        Pcm {
            samples: vec![0.1],
            rate: 0,
            channels: 1,
        },
        Pcm {
            samples: vec![0.1],
            rate: 16_000,
            channels: 0,
        },
        Pcm {
            samples: vec![0.1],
            rate: 16_000,
            channels: 2,
        },
        Pcm {
            samples: vec![f32::NAN],
            rate: 16_000,
            channels: 1,
        },
    ] {
        assert!(matches!(
            voice.enqueue(
                Arc::clone(&backend),
                SpeechInput::Pcm(invalid),
                IntentOptions::default()
            ),
            Err(VoiceError::InvalidAudio)
        ));
    }
    assert!(calls.try_recv().is_err());
    let (muted, mut muted_calls, _events) = make_backend(VoiceSettings {
        volume: 0.0,
        ..VoiceSettings::default()
    });
    let silent = voice
        .enqueue(muted, SpeechInput::Pcm(pcm(0.1)), IntentOptions::default())
        .unwrap();
    assert!(matches!(silent.wait().await, Err(VoiceError::Denied)));
    assert!(muted_calls.try_recv().is_err());
    let (disabled, mut disabled_calls, _events) = make_backend(VoiceSettings {
        speech_enabled: false,
        ..VoiceSettings::default()
    });
    let automatic = voice
        .enqueue(
            Arc::clone(&disabled),
            SpeechInput::Text("Not opted in.".into()),
            IntentOptions::default(),
        )
        .unwrap();
    assert!(matches!(automatic.wait().await, Err(VoiceError::Denied)));
    let explicit = audio(
        &voice,
        &disabled,
        "playground",
        0.4,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    finish(&mut disabled_calls, 0.4).await;
    assert!(!explicit.wait().await.unwrap().aborted);
}

#[tokio::test]
async fn finished_clip_callbacks_cannot_drive_the_next_clip_in_the_same_utterance() {
    let voice = Voice::default();
    let (backend, mut calls, mut events) = make_backend(VoiceSettings::default());
    let intent = voice
        .enqueue(
            backend,
            SpeechInput::Text("First sentence. Second sentence.".into()),
            IntentOptions::default(),
        )
        .unwrap();
    let Call::Synthesize(text, done) = next(&mut calls).await else {
        panic!()
    };
    assert_eq!(text, "First sentence.");
    done.send(Ok(pcm(0.1))).unwrap();
    let Call::Play {
        meter: stale, done, ..
    } = next(&mut calls).await
    else {
        panic!()
    };
    done.send(Ok(())).unwrap();
    let Call::Synthesize(text, done) = next(&mut calls).await else {
        panic!()
    };
    assert_eq!(text, "Second sentence.");
    assert!(!voice.is_playing());
    stale(0.99);
    assert!(events.try_recv().is_err());
    done.send(Ok(pcm(0.2))).unwrap();
    let Call::Play { meter, done, .. } = next(&mut calls).await else {
        panic!()
    };
    stale(0.98);
    assert!(events.try_recv().is_err());
    meter(0.3);
    let event = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(event, VoiceEvent::Level(level) if level == 0.3));
    done.send(Ok(())).unwrap();
    assert_eq!(intent.wait().await.unwrap().chunks, 2);
    assert!(matches!(events.recv().await.unwrap(), VoiceEvent::Stopped));
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn ordinary_submissions_after_interruption_do_not_jump_higher_priority_survivors() {
    let voice = Voice::default();
    let (backend, mut calls, _events) = make_backend(VoiceSettings::default());
    let active = audio(
        &voice,
        &backend,
        "active",
        0.1,
        SpeechPriority::Low,
        IntentBehavior::Queue,
    );
    let Call::Play { .. } = next(&mut calls).await else {
        panic!()
    };
    let survivor = audio(
        &voice,
        &backend,
        "survivor",
        0.2,
        SpeechPriority::Critical,
        IntentBehavior::Queue,
    );
    voice.interrupt();
    // The interrupted turn's Play was already consumed above; the next call
    // is the Critical survivor's, which must be finished before the ordinary
    // submission may reach the output.
    finish(&mut calls, 0.2).await;
    let ordinary = audio(
        &voice,
        &backend,
        "ordinary",
        0.3,
        SpeechPriority::Low,
        IntentBehavior::Queue,
    );
    finish(&mut calls, 0.3).await;
    assert!(active.wait().await.unwrap().aborted);
    assert!(!survivor.wait().await.unwrap().aborted);
    assert!(!ordinary.wait().await.unwrap().aborted);
}

#[test]
fn ust_preserves_unicode_math_literal_placeholders_and_configured_bracket_policies() {
    let options = UstOptions {
        asterisks: Some(BracketAction::Mute),
        square_brackets: Some(BracketAction::Flatten),
        parentheses: Some(BracketAction::PassThrough),
        angle_brackets: Some(BracketAction::Token),
        strip_html: false,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust(
            "*giggles* [嬉しい] (whispers) <aside> 2 * 3 = 6 and x**2",
            Some(&options)
        ),
        "嬉しい (whispers) <|aside|> 2 * 3 = 6 and x**2"
    );
    assert_eq!(
        apply_ust(
            "<|ACTOR:pet|>Hello *warmly*<|ACT:smile|>",
            Some(&UstOptions::default())
        ),
        "<|ACTOR:pet|>Hello <|ACT:smile|>"
    );
    assert_eq!(
        apply_ust(
            "__UST_TOKEN_0__ __UST_MATH_0__ *muted* 2**10",
            Some(&UstOptions::default())
        ),
        "__UST_TOKEN_0__ __UST_MATH_0__ 2**10"
    );
    let raw = "  *smiles* $19.99 😊  ";
    assert_eq!(apply_ust(raw, None), raw);
    assert_eq!(
        apply_ust(
            raw,
            Some(&UstOptions {
                enabled: false,
                ..options
            })
        ),
        raw
    );
}

#[test]
fn ust_cleans_markdown_emoji_and_spacing_without_erasing_visible_link_text() {
    let text =
        "![alt](img.png) [label](https://x) <div>hi</div>\n# Head\n- item 👩\u{200d}💻\n\n\n\nDone";
    assert_eq!(
        apply_ust(text, Some(&UstOptions::default())),
        "label hi\nHead\nitem\n\nDone"
    );
    let code = "Start\n```bash\npnpm dev\n```\nDone";
    assert_eq!(
        apply_ust(code, Some(&UstOptions::default())),
        "Start\n\nDone"
    );
    let pass = UstOptions {
        code_blocks: CodeBlockAction::PassThrough,
        ..UstOptions::default()
    };
    assert_eq!(apply_ust(code, Some(&pass)), code);
    for (tilde, expected) in [(Some("nyan"), "a nyan b"), (Some(""), "ab"), (None, "a~b")] {
        let options = UstOptions {
            tilde_replacement: tilde.map(str::to_owned),
            ..UstOptions::default()
        };
        assert_eq!(apply_ust("a~b", Some(&options)), expected);
    }
}

fn rule(kind: ReplacementKind, pattern: &str, replacement: &str) -> ReplacementRule {
    ReplacementRule {
        kind,
        pattern: pattern.into(),
        replacement: replacement.into(),
        case_sensitive: false,
        whole_word: false,
    }
}

#[test]
fn custom_rules_are_ordered_bounded_and_expand_captures_after_math_restoration() {
    let options = UstOptions {
        custom_replacements: vec![
            rule(ReplacementKind::Regex, "(", "ignored"),
            rule(ReplacementKind::Text, "", "ignored"),
            rule(ReplacementKind::Text, "cat", "dog"),
            rule(ReplacementKind::Text, "dog", "bird"),
            rule(ReplacementKind::Regex, r"/2 \* 3/", "six"),
        ],
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust("*smiles* cat cat 2 * 3 = 6", Some(&options)),
        "bird bird six = 6"
    );
    for (pattern, replacement, input, expected) in [
        (r"/(\w+) (\w+)/g", "$2-$1", "cat dog", "dog-cat"),
        ("/(cat)/g", "$$$1", "cat", "$cat"),
        ("/cat/g", "$9", "cat", ""),
        ("/cat/g", "<$`|$&|$'>", "cat", "<|cat|>"),
        (
            "/world/gi",
            "earth",
            "World world World",
            "earth earth earth",
        ),
        (
            "/world/g",
            "earth",
            "World world World",
            "World earth World",
        ),
        ("/world/", "earth", "world world", "earth world"),
        ("/b$/m", "earth", "a\nb", "a\nearth"),
    ] {
        let options = UstOptions {
            custom_replacements: vec![rule(ReplacementKind::Regex, pattern, replacement)],
            ..UstOptions::default()
        };
        assert_eq!(apply_ust(input, Some(&options)), expected);
    }
    let options = UstOptions {
        custom_replacements: (0..40)
            .map(|i| {
                rule(
                    ReplacementKind::Text,
                    &format!("n{i}"),
                    &format!("n{}", i + 1),
                )
            })
            .collect(),
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("n0", Some(&options)), "n32");
    let options = UstOptions {
        custom_replacements: vec![
            rule(ReplacementKind::Regex, "/cat/g", "bad"),
            rule(ReplacementKind::Text, "cat", "dog"),
        ],
        ..UstOptions::default()
    };
    let long = format!("cat {}", "x".repeat(5000));
    assert_eq!(
        apply_ust(&long, Some(&options)),
        format!("dog {}", "x".repeat(5000))
    );
    let options = UstOptions {
        custom_replacements: vec![
            rule(
                ReplacementKind::Regex,
                &format!("/cat{}?/g", "a".repeat(200)),
                "bad",
            ),
            rule(ReplacementKind::Text, "cat", "dog"),
        ],
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("cat", Some(&options)), "dog");
}

#[test]
fn selected_voice_profile_drives_ust_and_unmatched_or_unreadable_profiles_pass_through() {
    let mut speech = SpeechSettings {
        active_provider: "piper".into(),
        voice: "pet-voice".into(),
        ..SpeechSettings::default()
    };
    let raw = "*smiles* a~b 😊";
    assert_eq!(
        apply_ust(raw, Some(&UstOptions::from_settings(&speech))),
        raw
    );
    for ust in [json!("bad"), json!({}), json!({"enabled": "true"})] {
        speech.voice_profiles =
            vec![json!({"baseProvider":"piper", "baseVoice":"pet-voice", "ust":ust})];
        assert_eq!(
            apply_ust(raw, Some(&UstOptions::from_settings(&speech))),
            raw
        );
    }
    speech.voice_profiles = vec![
        json!({"baseProvider":"piper", "baseVoice":"pet-voice", "ust": {
            "enabled":true, "asterisks":"flatten", "preserveMarkdownLinks":"mute",
            "customReplacements":[{"pattern":"cat","replacement":"dog"}, "bad", {"pattern":""}, {"type":"text"},
                {"type":"regex","pattern":"/world/gi","replacement":"earth"}]
        }}),
    ];
    assert_eq!(
        apply_ust(
            "*cat* World [link](https://x)",
            Some(&UstOptions::from_settings(&speech))
        ),
        "dog earth"
    );
    speech.voice = "unknown".into();
    assert_eq!(
        apply_ust(raw, Some(&UstOptions::from_settings(&speech))),
        raw
    );
    speech.active_provider = "virtual-audio-studio".into();
    speech.voice = "virtual-voice".into();
    speech.voice_profiles.push(json!({"id":"virtual-voice","ust":{"enabled":true,"asterisks":"flatten","customBracketEnabled":true,"customBracketStart":"{{","customBracketEnd":"}}","customBracketAction":"mute"}}));
    assert_eq!(
        apply_ust(
            "*hello* {{aside}}",
            Some(&UstOptions::from_settings(&speech))
        ),
        "hello"
    );
    speech.active_provider = "chatterbox".into();
    assert_eq!(
        apply_ust(raw, Some(&UstOptions::from_settings(&speech))),
        raw
    );
}

#[test]
fn link_modes_and_literal_replacements_affect_actual_spoken_text() {
    for (mode, expected) in [
        (LinkMode::ExtractText, "label"),
        (LinkMode::Mute, ""),
        (LinkMode::Raw, "[label](https://x)"),
    ] {
        let options = UstOptions {
            links: mode,
            square_brackets: Some(BracketAction::PassThrough),
            ..UstOptions::default()
        };
        assert_eq!(apply_ust("[label](https://x)", Some(&options)), expected);
    }
    let options = UstOptions {
        custom_replacements: vec![
            rule(ReplacementKind::Text, "a.b", "X"),
            ReplacementRule {
                whole_word: true,
                case_sensitive: true,
                ..rule(ReplacementKind::Text, "cat", "dog")
            },
        ],
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust("a.b axb cat Cat catalog", Some(&options)),
        "X axb dog Cat catalog"
    );
}

#[test]
fn incremental_chunking_hides_split_controls_and_preserves_decimals_abbreviations_and_unicode() {
    let mut sentences = TtsChunker::new(4, 240);
    assert_eq!(
        sentences.push("Hello world. How are you? I am fine!"),
        ["Hello world.", "How are you?", "I am fine!"]
    );
    assert!(sentences.flush().is_empty());
    assert_eq!(sentences.push("Hello world. How are you"), ["Hello world."]);
    assert_eq!(sentences.flush(), ["How are you"]);
    let mut decimals = TtsChunker::default();
    assert_eq!(
        decimals.push("The value is 3.14 and 2.71. Done."),
        ["The value is 3.14 and 2.71."]
    );
    assert_eq!(decimals.flush(), ["Done."]);
    let mut chunker = TtsChunker::new(4, 240);
    let mut actual = Vec::new();
    for ch in "Dr. Smith has 3.14 pies. Next? こんにちは。".chars() {
        actual.extend(chunker.push(&ch.to_string()));
    }
    actual.extend(chunker.flush());
    assert_eq!(
        actual,
        ["Dr. Smith has 3.14 pies.", "Next?", "こんにちは。"]
    );
    let mut chunker = TtsChunker::default();
    let mut actual = Vec::new();
    for delta in [
        "Actual prose <|ACT:emo",
        "tion|",
        ">before `",
        "``rust\nsecret();\n`",
        "`` after.\n~~~hidden~~~ More prose.",
    ] {
        actual.extend(chunker.push(delta));
    }
    actual.extend(chunker.flush());
    assert_eq!(actual.join(" "), "Actual prose before after. More prose.");
    assert!(chunker.push("stale <|ACT:unfinished").is_empty());
    chunker.reset();
    assert!(chunker.push("Fresh").is_empty());
    assert_eq!(chunker.flush(), ["Fresh"]);
}

#[test]
fn chunk_limits_split_at_clauses_and_never_cut_a_unicode_scalar_or_leak_tail_controls() {
    let mut chunker = TtsChunker::new(4, 8);
    assert_eq!(chunker.push("abc, defghijk"), ["abc,"]);
    assert_eq!(chunker.flush(), ["defghijk"]);
    let mut chunker = TtsChunker::new(1, 3);
    let mut chunks = chunker.push("ab😀c`");
    chunks.extend(chunker.flush());
    assert_eq!(chunks, ["ab😀", "c"]);
    let mut chunker = TtsChunker::new(0, 0);
    let mut chunks = chunker.push("你好xy");
    chunks.extend(chunker.flush());
    assert_eq!(chunks, ["你", "好", "x", "y"]);
    assert!(chunker.push("... \n\t").is_empty());
    assert!(chunker.flush().is_empty());
}
