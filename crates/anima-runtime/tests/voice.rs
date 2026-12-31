// SPDX-License-Identifier: MIT

use anima_core::settings::SpeechSettings;
use anima_runtime::device::{playback_clock, OutputProcessor};
use anima_runtime::voice::{
    apply_ust, caption_chunks, caption_sentences, caption_text, BracketAction, CaptionMode,
    CodeBlockAction, IntentBehavior, IntentOptions, LegacyMode, LinkMode, Meter, Pcm,
    ReplacementKind, ReplacementRule, SpeechInput, SpeechIntent, SpeechPriority, TtsChunker,
    UstOptions, Voice, VoiceBackend, VoiceError, VoiceEvent, VoiceSettings, CAPTION_CHUNK_CHARS,
};
use anima_runtime::{ProfilePaths, Runtime};
use async_trait::async_trait;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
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

#[test]
fn caption_source_hides_quoted_and_partial_controls_before_splitting_visible_prose() {
    let marker = r#"<|ACT:{"note":"hidden > question? \" |> |} here","motion":"wave"}|>"#;
    for end in 1..=marker.len() {
        let prefix = format!("Visible. {}", &marker[..end]);
        assert_eq!(caption_text(&prefix), "Visible. ");
    }
    let source = format!(
        "Dr. Smith measured 3.14. {marker}“Good night?!”<|STICKER:star><|DELAY:0.3|}} \
        ```rust\nhidden!\n```こんにちは。今日は！~~~also hidden?~~~尾<|llm_result:skip> <|unfinished"
    );
    assert_eq!(
        caption_sentences(&caption_text(&source)).collect::<Vec<_>>(),
        [
            "Dr. Smith measured 3.14.",
            "“Good night?!”",
            "こんにちは。",
            "今日は！",
            "尾"
        ]
    );
    let mut streaming = TtsChunker::new(1, 240);
    let mut spoken = Vec::new();
    for ch in format!("Before {marker} after!").chars() {
        spoken.extend(streaming.push(&ch.to_string()));
    }
    spoken.extend(streaming.flush());
    assert_eq!(spoken, ["Before after!"]);
}

#[test]
fn caption_chunks_prefer_clauses_then_words_and_keep_unicode_scalars_intact() {
    let chunks = |text: &str, max| {
        caption_chunks(text, max)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert!(chunks("", 80).is_empty());
    assert_eq!(chunks("  hello world  ", 80), ["hello world"]);
    assert_eq!(chunks("abcdefgh", 3), ["abc", "def", "gh"]);
    assert_eq!(chunks("雪𠮷人", 0), ["雪", "𠮷", "人"]);
    assert_eq!(chunks("one two three", 8), ["one two", "three"]);
    let long = "Alpha bravo charlie delta. Echo foxtrot golf hotel india juliet kilo lima mike november oscar.";
    let pieces = chunks(long, CAPTION_CHUNK_CHARS);
    assert_eq!(
        pieces,
        [
            "Alpha bravo charlie delta.",
            "Echo foxtrot golf hotel india juliet kilo lima mike november oscar."
        ]
    );
    assert!(pieces.iter().all(|chunk| chunk.chars().count() <= 80));
    assert_eq!(pieces.join(" "), long);
}

#[tokio::test]
async fn caption_meter_follows_only_consumed_output_and_keeps_one_noninterleaved_reply() {
    let voice = Voice::default();
    let (backend, mut calls, mut events) = make_backend(VoiceSettings::default());
    let (report, mut progress) = mpsc::unbounded_channel();
    let raw = "Hello world. Good night.";
    let reply = voice
        .enqueue_captioned(
            backend.clone(),
            raw.into(),
            IntentOptions::default(),
            CaptionMode::Sentences,
            move |sentence, chunk, pose| report.send((sentence, chunk, pose.level)).unwrap(),
        )
        .unwrap();
    let pending = audio(
        &voice,
        &backend,
        "pcm",
        0.7,
        SpeechPriority::Critical,
        IntentBehavior::Queue,
    );
    let mut previous: Option<Meter> = None;
    for (index, expected) in ["Hello world.", "Good night."].into_iter().enumerate() {
        let Call::Synthesize(text, prepared) = next(&mut calls).await else {
            panic!("reply was interleaved")
        };
        assert_eq!(text, expected);
        assert!(progress.try_recv().is_err());
        prepared.send(Ok(pcm(0.4))).unwrap();
        let Call::Play {
            pcm,
            volume,
            meter,
            cancel,
            done,
            ..
        } = next(&mut calls).await
        else {
            panic!()
        };
        if let Some(stale) = previous.take() {
            stale(0.95.into());
        }
        meter(f32::NAN.into());
        let mut output = OutputProcessor::new(pcm, 16_000, 2, volume).unwrap();
        let mut frame = [0.0_f32; 2];
        let written = output.render(&mut frame, &cancel);
        assert_eq!(frame, [0.4, -0.4]);
        let (mut clock, mut levels) = playback_clock();
        let due = Duration::from_millis(5);
        clock.record(Duration::ZERO, due, written, 16_000).unwrap();
        assert!(levels.next_level(Duration::ZERO).is_none());
        assert!(progress.try_recv().is_err());
        meter(levels.next_level(due).unwrap().into());
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), progress.recv())
                .await
                .unwrap(),
            Some((index, 0, 0.4))
        );
        assert!(
            events.try_recv().is_err(),
            "owned meter must not leak as an unbound level"
        );
        previous = Some(meter);
        done.send(Ok(())).unwrap();
    }
    let receipt = reply.wait().await.unwrap();
    assert_eq!(receipt.text.as_deref(), Some(raw));
    assert_eq!(receipt.chunks, 2);
    assert!(!receipt.aborted);
    let Call::Play { meter, done, .. } = next(&mut calls).await else {
        panic!()
    };
    previous.unwrap()(0.95.into());
    meter(0.7.into());
    done.send(Ok(())).unwrap();
    assert_eq!(pending.wait().await.unwrap().chunks, 1);
    assert!(progress.try_recv().is_err());
    assert!(matches!(events.try_recv(), Ok(VoiceEvent::Stopped)));
    assert!(matches!(events.try_recv(), Ok(VoiceEvent::Level(pose)) if pose.level == 0.7));
}

async fn spoken_clips(
    raw: &str,
    mode: CaptionMode,
    ust: UstOptions,
    expected: &[(&str, usize, usize)],
) {
    let voice = Voice::default();
    let (backend, mut calls, _events) = make_backend(VoiceSettings {
        ust,
        ..VoiceSettings::default()
    });
    let (report, mut progress) = mpsc::unbounded_channel();
    let reply = voice
        .enqueue_captioned(
            backend,
            raw.into(),
            IntentOptions::default(),
            mode,
            move |sentence, chunk, pose| report.send((sentence, chunk, pose.level)).unwrap(),
        )
        .unwrap();
    for &(text, _, _) in expected {
        let Call::Synthesize(actual, ready) = next(&mut calls).await else {
            panic!()
        };
        assert_eq!(actual, text);
        ready.send(Ok(pcm(0.1))).unwrap();
        let Call::Play { meter, done, .. } = next(&mut calls).await else {
            panic!()
        };
        // Even zero RMS is a consumed frame. Completing in the same poll must
        // drain that meter, not infer progress from a successful play result.
        meter(0.0.into());
        done.send(Ok(())).unwrap();
    }
    let receipt = tokio::time::timeout(Duration::from_secs(2), reply.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipt.text.as_deref(), Some(raw));
    assert_eq!(receipt.chunks, expected.len());
    for &(_, sentence, chunk) in expected {
        assert_eq!(progress.try_recv().unwrap(), (sentence, chunk, 0.0));
    }
    assert!(progress.try_recv().is_err());
}

#[tokio::test]
async fn caption_indices_survive_whole_reply_ust_muting_and_inserted_punctuation() {
    let raw =
        "*This stays quiet. Not a word!* [voice](x) shines. ~~~Never say this!~~~ Good night.";
    let ust = UstOptions {
        custom_replacements: vec![rule(
            ReplacementKind::Text,
            "voice",
            "Hear this first. Then it",
        )],
        ..UstOptions::default()
    };
    spoken_clips(
        raw,
        CaptionMode::Sentences,
        ust,
        &[
            ("Hear this first.", 2, 0),
            ("Then it shines.", 2, 0),
            ("Good night.", 3, 0),
        ],
    )
    .await;
    spoken_clips(
        r#"Hi! <|ACT:{"note":"x > HIDDEN. \" |> |} ?","motion":"wave"}|> Hello. <|unfinished"#,
        CaptionMode::Sentences,
        UstOptions {
            custom_replacements: vec![rule(ReplacementKind::Text, "<|", "open")],
            ..UstOptions::default()
        },
        &[("Hi!", 0, 0), ("Hello.", 1, 0)],
    )
    .await;
    spoken_clips(
        "[Hello there. Goodbye!](https://example.com)",
        CaptionMode::Sentences,
        UstOptions::default(),
        &[("Hello there.", 0, 0), ("Goodbye!", 1, 0)],
    )
    .await;
    let long = "a".repeat(300);
    let head = "a".repeat(240);
    let tail = "a".repeat(60);
    spoken_clips(
        &long,
        CaptionMode::Sentences,
        UstOptions::default(),
        &[(&head, 0, 0), (&tail, 0, 0)],
    )
    .await;
}

#[tokio::test]
async fn only_visible_plank_splits_subchunks_and_tiny_sentence_bursts_stay_grouped() {
    let word = "雪".repeat(79);
    let sentence = format!("{word} Moon.");
    let raw = format!("Hi! {sentence}");
    let disabled = UstOptions {
        enabled: false,
        ..UstOptions::default()
    };
    spoken_clips(&raw, CaptionMode::Off, disabled.clone(), &[(&raw, 0, 0)]).await;
    spoken_clips(
        &raw,
        CaptionMode::Sentences,
        disabled.clone(),
        &[("Hi!", 0, 0), (&sentence, 1, 0)],
    )
    .await;
    spoken_clips(
        &raw,
        CaptionMode::Plank,
        disabled.clone(),
        &[("Hi!", 0, 0), (&word, 1, 0), ("Moon.", 1, 1)],
    )
    .await;
    spoken_clips(
        "Hello. 世界！How?",
        CaptionMode::Sentences,
        disabled.clone(),
        &[("Hello.", 0, 0), ("世界！", 1, 0), ("How?", 2, 0)],
    )
    .await;
    spoken_clips(
        &"Go! ".repeat(12),
        CaptionMode::Sentences,
        disabled,
        &[
            ("Go!", 0, 0),
            ("Go!", 1, 0),
            ("Go!", 2, 0),
            ("Go!", 3, 0),
            ("Go! Go! Go! Go!", 4, 0),
            ("Go! Go! Go! Go!", 8, 0),
        ],
    )
    .await;
}

#[tokio::test]
async fn successful_play_without_a_consumed_callback_cannot_advance_a_caption() {
    let voice = Voice::default();
    let (backend, mut calls, _events) = make_backend(VoiceSettings::default());
    let (report, mut progress) = mpsc::unbounded_channel();
    let reply = voice
        .enqueue_captioned(
            backend,
            "First. Next.".into(),
            IntentOptions::default(),
            CaptionMode::Sentences,
            move |sentence, chunk, pose| report.send((sentence, chunk, pose.level)).unwrap(),
        )
        .unwrap();
    let mut previous: Option<Meter> = None;
    for value in [0.1, 0.2] {
        let Call::Synthesize(_, ready) = next(&mut calls).await else {
            panic!()
        };
        ready.send(Ok(pcm(value))).unwrap();
        let Call::Play { meter, done, .. } = next(&mut calls).await else {
            panic!()
        };
        // A late delivery from clip one while clip two owns the same job
        // must not stand in for a callback from clip two.
        if let Some(stale) = previous.replace(meter) {
            stale(0.9.into());
        }
        done.send(Ok(())).unwrap();
    }
    assert_eq!(reply.wait().await.unwrap().chunks, 2);
    assert!(progress.try_recv().is_err());
}

#[tokio::test]
async fn caption_callback_can_interrupt_its_own_clip_without_admitting_the_tail() {
    let voice = Voice::default();
    let (backend, mut calls, _events) = make_backend(VoiceSettings::default());
    let stop = voice.clone();
    let reply = voice
        .enqueue_captioned(
            backend.clone(),
            "First. Next.".into(),
            IntentOptions::default(),
            CaptionMode::Sentences,
            move |_, _, _| stop.interrupt(),
        )
        .unwrap();
    let Call::Synthesize(_, ready) = next(&mut calls).await else {
        panic!()
    };
    ready.send(Ok(pcm(0.1))).unwrap();
    let Call::Play {
        meter,
        cancel,
        done,
        ..
    } = next(&mut calls).await
    else {
        panic!()
    };
    let survivor = audio(
        &voice,
        &backend,
        "still pending",
        0.4,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    meter(0.1.into());
    let outcome = reply.wait().await.unwrap();
    assert!(outcome.aborted && cancel.load(Ordering::Acquire));
    assert_eq!(outcome.chunks, 0);
    finish(&mut calls, 0.4).await;
    assert!(done.send(Ok(())).is_err());
    assert!(!survivor.wait().await.unwrap().aborted);
}

#[tokio::test]
async fn exact_caption_revocation_interrupt_and_duplicate_id_ignore_late_output() {
    for action in ["cancel", "interrupt", "duplicate"] {
        let voice = Voice::default();
        let (backend, mut calls, _events) = make_backend(VoiceSettings::default());
        let (report, mut progress) = mpsc::unbounded_channel();
        let submit = |source: &'static str| {
            let report = report.clone();
            voice
                .enqueue_captioned(
                    backend.clone(),
                    source.into(),
                    IntentOptions {
                        id: Some("shared".into()),
                        ..Default::default()
                    },
                    CaptionMode::Sentences,
                    move |i, part, pose| report.send((source, i, part, pose.level)).unwrap(),
                )
                .unwrap()
        };
        let old = submit("Old reply. Never speak this.");
        let revoke = old.canceller();
        let waiting = old.wait();
        let Call::Synthesize(_, ready) = next(&mut calls).await else {
            panic!()
        };
        ready.send(Ok(pcm(0.1))).unwrap();
        let Call::Play {
            meter: late,
            cancel,
            done: old_done,
            ..
        } = next(&mut calls).await
        else {
            panic!()
        };
        match action {
            "cancel" => revoke(),
            "interrupt" => voice.interrupt(),
            _ => {}
        }
        let fresh = submit("Fresh reply.");
        assert!(cancel.load(Ordering::Acquire));
        let Call::Synthesize(text, ready) = next(&mut calls).await else {
            panic!()
        };
        assert_eq!(text, "Fresh reply.");
        ready.send(Ok(pcm(0.2))).unwrap();
        let Call::Play {
            meter,
            done,
            cancel,
            ..
        } = next(&mut calls).await
        else {
            panic!()
        };
        revoke();
        late(0.99.into());
        assert!(old_done.send(Ok(())).is_err());
        assert!(!cancel.load(Ordering::Acquire));
        meter(0.2.into());
        done.send(Ok(())).unwrap();
        let receipt = waiting.await.unwrap();
        assert!(receipt.aborted);
        assert_eq!(receipt.chunks, 0);
        assert!(!fresh.wait().await.unwrap().aborted);
        assert_eq!(progress.try_recv().unwrap(), ("Fresh reply.", 0, 0, 0.2));
        assert!(progress.try_recv().is_err());
    }
}

#[tokio::test]
async fn captioned_route_revocation_and_mute_never_emit_progress() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(root.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    let before = handle.voice_route().unwrap();
    handle
        .update::<SpeechSettings>(|s| {
            s.enabled = true;
            s.output_volume = 0.0;
        })
        .await
        .unwrap();
    let submit = |route: &anima_runtime::voice::VoiceRoute| {
        route.speak_captioned(
            "Keep silent.".into(),
            IntentOptions::default(),
            CaptionMode::Plank,
            |_, _, _| panic!("a revoked or muted route cannot publish progress"),
        )
    };
    assert!(matches!(submit(&before), Err(VoiceError::Cancelled)));
    let muted = submit(&handle.voice_route().unwrap()).unwrap();
    assert!(matches!(muted.wait().await, Err(VoiceError::Denied)));
    runtime.shutdown().await.unwrap();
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
    for pending in [
        [SpeechInput::Pcm(pcm(0.2)), SpeechInput::Pcm(pcm(0.25))],
        [
            SpeechInput::Text("First queued synthesis must not start.".into()),
            SpeechInput::Text("Second queued synthesis must not start.".into()),
        ],
    ] {
        let voice = Voice::default();
        let (backend, mut calls, mut events) = make_backend(VoiceSettings::default());
        let old = voice
            .enqueue(
                Arc::clone(&backend),
                SpeechInput::Text("A pending synthesis.".into()),
                IntentOptions::default(),
            )
            .unwrap();
        let Call::Synthesize(text, delayed) = next(&mut calls).await else {
            panic!()
        };
        assert_eq!(text, "A pending synthesis.");
        let [tail_input, tail_two_input] = pending;
        let tail = voice
            .enqueue(
                Arc::clone(&backend),
                tail_input,
                IntentOptions {
                    id: Some("tail".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let tail_two = voice
            .enqueue(
                Arc::clone(&backend),
                tail_two_input,
                IntentOptions {
                    id: Some("tail-two".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        voice.stop();
        assert!(matches!(old.wait().await, Err(VoiceError::Cancelled)));
        assert!(matches!(tail.wait().await, Err(VoiceError::Cancelled)));
        assert!(matches!(tail_two.wait().await, Err(VoiceError::Cancelled)));

        let fresh = voice
            .enqueue(
                Arc::clone(&backend),
                SpeechInput::Text("Fresh synthesis after Stop.".into()),
                IntentOptions {
                    id: Some("fresh".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        // The sole queue must reach this exact fresh synthesis next. Either
        // cancelled text tail reaching the backend fails at this barrier.
        let Call::Synthesize(text, prepared) = next(&mut calls).await else {
            panic!("cancelled PCM reached playback before fresh synthesis")
        };
        assert_eq!(text, "Fresh synthesis after Stop.");
        assert!(delayed.send(Err(VoiceError::Unavailable)).is_err());
        prepared.send(Ok(pcm(0.3))).unwrap();
        finish(&mut calls, 0.3).await;
        assert!(!fresh.wait().await.unwrap().aborted);
        assert!(calls.try_recv().is_err());
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(
                event,
                VoiceEvent::Error(_) | VoiceEvent::Level(_)
            ));
        }
        assert_eq!(voice.pending(), 0);
    }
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
    old_meter(0.25.into());
    old_meter(0.75.into());
    let level = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(level, VoiceEvent::Level(pose) if pose.level == 0.75));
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
    old_meter(0.99.into());
    assert!(late.send(Err(VoiceError::Failed)).is_err());
    assert!(events.try_recv().is_err());
    meter(0.4.into());
    let level = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(level, VoiceEvent::Level(pose) if pose.level == 0.4));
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
    stale(0.99.into());
    assert!(events.try_recv().is_err());
    done.send(Ok(pcm(0.2))).unwrap();
    let Call::Play { meter, done, .. } = next(&mut calls).await else {
        panic!()
    };
    stale(0.98.into());
    assert!(events.try_recv().is_err());
    meter(0.3.into());
    let event = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(event, VoiceEvent::Level(pose) if pose.level == 0.3));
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

#[tokio::test]
async fn oversized_profile_substitutions_reject_the_whole_preview_and_captioned_utterance() {
    let ust = UstOptions {
        custom_replacements: vec![rule(ReplacementKind::Text, "x", &"x".repeat(1024)); 2],
        ..UstOptions::default()
    };
    let raw = "A first sentence. x in the next sentence.";
    assert_eq!(apply_ust(raw, Some(&ust)), "");
    let voice = Voice::default();
    let (backend, mut calls, _events) = make_backend(VoiceSettings {
        ust,
        ..VoiceSettings::default()
    });
    let job = voice
        .enqueue_captioned(
            backend,
            raw.into(),
            IntentOptions::default(),
            CaptionMode::Sentences,
            |_, _, _| panic!("rejected text cannot report caption progress"),
        )
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), job.wait())
        .await
        .unwrap();
    assert!(matches!(result, Err(VoiceError::InvalidAudio)));
    assert!(calls.try_recv().is_err());

    let tilde = UstOptions {
        tilde_replacement: Some("word".repeat(128)),
        ..UstOptions::default()
    };
    assert_eq!(apply_ust(&"a~b".repeat(512), Some(&tilde)), "");
}

#[test]
fn virtual_name_selects_its_own_flatten_policy_without_inheriting_another_profiles_tilde() {
    let mut speech = SpeechSettings {
        active_provider: "virtual-audio-studio".into(),
        voice: "Pet".into(),
        voice_profiles: vec![
            json!({"id":"pet-voice", "baseVoice":"pet-voice", "baseProvider":"piper",
                "ust":{"enabled":true, "asterisks":"mute", "tildeReplacement":"nyan"}}),
            json!({"id":"other", "name":"Pet", "ust":{"enabled":true, "asterisks":"flatten"}}),
        ],
        ..SpeechSettings::default()
    };
    let options = UstOptions::from_settings(&speech);
    assert_eq!(options.asterisks, Some(BracketAction::Flatten));
    assert_eq!(options.tilde_replacement, None);
    assert_eq!(apply_ust("*purr* a~b", Some(&options)), "purr a~b");

    // Ambiguous names do not choose a row by order. An exact ID still wins.
    speech.voice_profiles[0]["name"] = json!("Pet");
    assert!(!UstOptions::from_settings(&speech).enabled);
    speech.voice_profiles[1]["name"] = json!("pet-voice");
    speech.voice_profiles.reverse();
    speech.voice = "pet-voice".into();
    assert_eq!(
        apply_ust("*purr* a~b", Some(&UstOptions::from_settings(&speech))),
        "a nyan b"
    );
    speech.voice_profiles[0]["id"] = json!("pet-voice");
    assert!(!UstOptions::from_settings(&speech).enabled);
}

#[test]
fn piper_base_voice_decodes_brackets_links_code_legacy_mode_and_default_emoji_stripping() {
    let mut speech = SpeechSettings {
        active_provider: "piper".into(),
        voice: "pet-voice".into(),
        voice_profiles: vec![
            json!({"baseProvider":"piper:guest", "baseVoice":"pet-voice", "ust":{"enabled":true,"stripEmojis":false}}),
            json!({"id":"pet-voice", "baseVoice":"pet-voice", "baseProvider":"piper",
                "ust":{"enabled":true,"parentheses":"token", "preserveMarkdownLinks":"mute",
                    "codeBlocks":"passThrough", "mode":"flatten"}}),
        ],
        ..SpeechSettings::default()
    };
    let options = UstOptions::from_settings(&speech);
    assert_eq!(options.parentheses, Some(BracketAction::Token));
    assert_eq!(options.links, LinkMode::Mute);
    assert_eq!(options.code_blocks, CodeBlockAction::PassThrough);
    assert_eq!(options.legacy_mode, Some(LegacyMode::Flatten));
    assert_eq!(options.strip_emojis, UstOptions::default().strip_emojis);
    assert_eq!(
        apply_ust(
            "(quiet) [label](https://example.invalid) \u{1f408} ```sample```",
            Some(&options)
        ),
        "<|quiet|> ```sample```"
    );
    speech.active_provider = "piper:guest".into();
    assert_eq!(
        apply_ust("guest \u{1f408}", Some(&UstOptions::from_settings(&speech))),
        "guest \u{1f408}"
    );
    speech.voice_profiles.push(
        json!({"baseProvider":"piper:guest", "baseVoice":"pet-voice",
        "ust":{"enabled":true,"tildeReplacement":"not uniquely selected"}}),
    );
    assert!(!UstOptions::from_settings(&speech).enabled);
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
fn default_chunker_releases_complete_sentences_but_not_abbreviations_or_short_tails() {
    let mut chunks = TtsChunker::default();
    assert_eq!(
        chunks.push("Hello world. How are you? I am fine!"),
        ["Hello world.", "How are you?"]
    );
    assert_eq!(chunks.flush(), ["I am fine!"]);
    let line = "Dr. Smith Jr. went to St. Louis, etc. Inc. Then left.";
    assert_eq!(chunks.push(line), [line]);
    assert!(chunks.flush().is_empty());
    assert_eq!(
        chunks.push("The value is 3.14 and 2.71. Done."),
        ["The value is 3.14 and 2.71."]
    );
    assert_eq!(chunks.flush(), ["Done."]);
    let mut cjk = TtsChunker::new(4, 240);
    assert_eq!(
        cjk.push("こんにちは。今日は！さようなら。"),
        ["こんにちは。", "今日は！", "さようなら。"]
    );
    assert!(cjk.flush().is_empty());
}

#[test]
fn chunker_resets_open_controls_and_never_plays_whitespace_or_punctuation_tails() {
    let mut chunks = TtsChunker::default();
    for whitespace in ["", "   ", "\t\n "] {
        assert!(chunks.push(whitespace).is_empty());
    }
    assert!(chunks.flush().is_empty());
    for tail in ["Hi", "Bye"] {
        assert!(chunks.push(tail).is_empty());
        assert_eq!(chunks.flush(), [tail]);
    }
    assert!(chunks.push("!!!").is_empty());
    assert!(chunks.flush().is_empty());
    for (stale, fresh) in [
        ("Discard this <|ACT:hidden", "A clean next sentence."),
        ("```unfinished", "A second clean sentence!"),
    ] {
        assert!(chunks.push(stale).is_empty());
        chunks.reset();
        assert!(chunks.flush().is_empty());
        assert_eq!(chunks.push(fresh), [fresh]);
    }
}

#[test]
fn chunker_prefers_the_last_separator_and_hard_splits_even_with_inverted_bounds() {
    let mut chunks = TtsChunker::default();
    let line = "a".repeat(300);
    assert_eq!(chunks.push(&line), [&line[..240]]);
    assert_eq!(chunks.flush(), [&line[240..]]);
    let line = format!("{} {}", "a".repeat(200), "b".repeat(100));
    assert_eq!(chunks.push(&line), [&line[..200]]);
    assert_eq!(chunks.flush(), [&line[201..]]);
    let mut zero = TtsChunker::new(0, 0);
    assert_eq!(zero.push("雪ab"), ["雪", "a"]);
    assert_eq!(zero.flush(), ["b"]);
    assert!(zero.flush().is_empty());
    let mut inverted = TtsChunker::new(100, 50);
    assert_eq!(
        inverted.push(&"雪".repeat(101)),
        ["雪".repeat(50), "雪".repeat(50)]
    );
    assert_eq!(inverted.flush(), ["雪"]);
    let terminal = format!("{}!", "雪".repeat(49));
    assert_eq!(inverted.push(&terminal), [terminal]);
    assert!(inverted.flush().is_empty());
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
