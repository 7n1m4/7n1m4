// SPDX-License-Identifier: MIT
//! Speech-intent queue behavior retained from the Dart SpeechIntentQueue pilots,
//! owned by the in-process voice output queue in anima-runtime.
//!
//! The runtime queue is a single output slot: an explicit preemption
//! (Replace / Interrupt at equal-or-higher priority) cancels the active clip;
//! pending survivors are then ordered by priority descending, then FIFO.

use anima_runtime::voice::{
    IntentBehavior, IntentOptions, Pcm, SpeechInput, SpeechIntent, SpeechPriority, Voice,
    VoiceBackend, VoiceError, VoiceEvent, VoiceSettings,
};
use async_trait::async_trait;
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
    Play {
        pcm: Pcm,
        output: String,
        volume: f32,
        cancel: Arc<AtomicBool>,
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

    async fn synthesize(&self, _text: &str) -> Result<Pcm, VoiceError> {
        Err(VoiceError::Failed)
    }

    async fn play(
        &self,
        pcm: Pcm,
        settings: &VoiceSettings,
        cancel: Arc<AtomicBool>,
        _meter: anima_runtime::voice::Meter,
    ) -> Result<(), VoiceError> {
        let (done, result) = oneshot::channel();
        self.calls
            .send(Call::Play {
                pcm,
                output: settings.output.clone(),
                volume: settings.volume,
                cancel,
                done,
            })
            .unwrap();
        result.await.unwrap_or(Err(VoiceError::Failed))
    }

    fn event(&self, event: VoiceEvent) {
        let _ = self.events.send(event);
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

async fn next_call(calls: &mut mpsc::UnboundedReceiver<Call>) -> Call {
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

async fn finish_play(calls: &mut mpsc::UnboundedReceiver<Call>, value: f32) {
    match next_call(calls).await {
        Call::Play {
            pcm: actual,
            output,
            volume,
            done,
            ..
        } => {
            assert_eq!(actual, pcm(value));
            assert!(
                output.is_empty(),
                "default device is current system default"
            );
            assert_eq!(volume, 1.0, "default gain is unity");
            done.send(Ok(())).unwrap();
        }
    }
}

#[tokio::test]
async fn intent_queue_orders_by_priority_then_fifo() {
    let voice = Voice::default();
    let (backend, mut calls, _events) = make_backend(VoiceSettings::default());
    voice.stop();
    voice.stop();
    let low = audio(
        &voice,
        &backend,
        "low",
        0.1,
        SpeechPriority::Low,
        IntentBehavior::Queue,
    );
    let Call::Play { done, .. } = next_call(&mut calls).await;
    let normal = audio(
        &voice,
        &backend,
        "normal",
        0.2,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    let high_first = audio(
        &voice,
        &backend,
        "high-first",
        0.3,
        SpeechPriority::High,
        IntentBehavior::Queue,
    );
    let high_second = audio(
        &voice,
        &backend,
        "high-second",
        0.4,
        SpeechPriority::High,
        IntentBehavior::Queue,
    );
    done.send(Ok(())).unwrap();
    finish_play(&mut calls, 0.3).await;
    finish_play(&mut calls, 0.4).await;
    finish_play(&mut calls, 0.2).await;
    for (intent, id) in [
        (low, "low"),
        (high_first, "high-first"),
        (high_second, "high-second"),
        (normal, "normal"),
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
async fn intent_queue_replace_cancels_active_and_runs_replacement_next() {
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
    let Call::Play {
        cancel,
        done: active_done,
        ..
    } = next_call(&mut calls).await;
    let replacement = audio(
        &voice,
        &backend,
        "replacement",
        0.3,
        SpeechPriority::Normal,
        IntentBehavior::Replace,
    );
    assert!(
        cancel.load(Ordering::Acquire),
        "replace cancels the active clip"
    );
    active_done.send(Ok(())).unwrap();
    finish_play(&mut calls, 0.3).await;
    assert!(active.wait().await.unwrap().aborted);
    assert!(!replacement.wait().await.unwrap().aborted);
    assert_eq!(voice.pending(), 0);
}

#[tokio::test]
async fn intent_queue_replace_runs_next_before_equal_priority_pending() {
    let voice = Voice::default();
    let (backend, mut calls, _events) = make_backend(VoiceSettings::default());
    let active = audio(
        &voice,
        &backend,
        "active",
        0.1,
        SpeechPriority::High,
        IntentBehavior::Queue,
    );
    let Call::Play {
        cancel,
        done: active_done,
        ..
    } = next_call(&mut calls).await;
    let queued = audio(
        &voice,
        &backend,
        "queued",
        0.2,
        SpeechPriority::High,
        IntentBehavior::Queue,
    );
    let replacement = audio(
        &voice,
        &backend,
        "replacement",
        0.3,
        SpeechPriority::High,
        IntentBehavior::Replace,
    );
    assert!(cancel.load(Ordering::Acquire));
    active_done.send(Ok(())).unwrap();
    // Replace preempts the active clip and runs this intent next, ahead of
    // equal-priority pending work.
    finish_play(&mut calls, 0.3).await;
    finish_play(&mut calls, 0.2).await;
    let active_receipt = active.wait().await.unwrap();
    assert!(active_receipt.aborted);
    assert_eq!(active_receipt.chunks, 0);
    let replacement_receipt = replacement.wait().await.unwrap();
    assert!(!replacement_receipt.aborted);
    assert_eq!(replacement_receipt.id, "replacement");
    assert_eq!(replacement_receipt.chunks, 1);
    assert!(replacement_receipt.completed_at >= replacement_receipt.started_at);
    let queued_receipt = queued.wait().await.unwrap();
    assert!(!queued_receipt.aborted);
    assert_eq!(queued_receipt.id, "queued");
    assert_eq!(queued_receipt.chunks, 1);
    assert!(replacement_receipt.completed_at <= queued_receipt.started_at);
    assert_eq!(voice.pending(), 0);
}

#[tokio::test]
async fn intent_queue_interrupt_cancels_active_at_least_equal_priority() {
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
    let Call::Play {
        cancel,
        done: active_done,
        ..
    } = next_call(&mut calls).await;
    let incoming = audio(
        &voice,
        &backend,
        "incoming",
        0.9,
        SpeechPriority::Normal,
        IntentBehavior::Interrupt,
    );
    assert!(cancel.load(Ordering::Acquire));
    active_done.send(Ok(())).unwrap();
    finish_play(&mut calls, 0.9).await;
    assert!(active.wait().await.unwrap().aborted);
    assert!(!incoming.wait().await.unwrap().aborted);
}

#[tokio::test]
async fn intent_queue_stop_aborts_every_intent_and_drops_pending() {
    let voice = Voice::default();
    let (backend, mut calls, mut events) = make_backend(VoiceSettings::default());
    let active = audio(
        &voice,
        &backend,
        "active",
        0.1,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    let Call::Play {
        done: active_done, ..
    } = next_call(&mut calls).await;
    let queued = audio(
        &voice,
        &backend,
        "queued",
        0.2,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    let later = audio(
        &voice,
        &backend,
        "later",
        0.3,
        SpeechPriority::Normal,
        IntentBehavior::Queue,
    );
    voice.stop();
    active_done.send(Ok(())).unwrap();
    assert!(active.wait().await.unwrap().aborted);
    assert!(matches!(queued.wait().await, Err(VoiceError::Cancelled)));
    assert!(matches!(later.wait().await, Err(VoiceError::Cancelled)));
    assert_eq!(voice.pending(), 0);
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, VoiceEvent::Error(_)));
    }
}

#[tokio::test]
async fn intent_queue_duplicate_id_keeps_newer_cancellable() {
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
    let Call::Play { done, .. } = next_call(&mut calls).await;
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
    assert!(first.is_cancelled());
    assert!(matches!(first.wait().await, Err(VoiceError::Cancelled)));
    done.send(Ok(())).unwrap();
    let Call::Play {
        pcm: actual,
        cancel,
        ..
    } = next_call(&mut calls).await;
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
    finish_play(&mut calls, 0.4).await;
    assert!(second.wait().await.unwrap().aborted);
    assert!(!blocker.wait().await.unwrap().aborted);
    assert!(!survivor.wait().await.unwrap().aborted);
    assert_eq!(voice.pending(), 0);
}

#[test]
fn speech_priority_levels_resolve_to_numeric_weights() {
    assert_eq!(SpeechPriority::Low.weight(), 0);
    assert_eq!(SpeechPriority::Normal.weight(), 100);
    assert_eq!(SpeechPriority::High.weight(), 200);
    assert_eq!(SpeechPriority::Critical.weight(), 300);
    assert_eq!(SpeechPriority::named("critical").weight(), 300);
    assert_eq!(SpeechPriority::named("urgent").weight(), 100);
    assert_eq!(SpeechPriority::Weight(150.5).weight(), 151);
    assert_eq!(SpeechPriority::Weight(f64::NAN).weight(), 100);
}
