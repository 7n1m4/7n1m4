// SPDX-License-Identifier: MIT
//! Typed speech-priority and output-queue behavior retained from the Dart pilots.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use anima_runtime::voice::{
    IntentBehavior, IntentOptions, Pcm, SpeechInput, SpeechPriority, Voice, VoiceBackend,
    VoiceError, VoiceEvent, VoiceSettings,
};
use async_trait::async_trait;

fn pcm(value: f32) -> Pcm {
    Pcm {
        samples: vec![value, -value],
        rate: 16_000,
        channels: 1,
    }
}

struct Immediate {
    plays: Arc<AtomicUsize>,
}

#[async_trait]
impl VoiceBackend for Immediate {
    async fn settings(&self) -> Result<VoiceSettings, VoiceError> {
        Ok(VoiceSettings::default())
    }

    async fn synthesize(&self, text: &str) -> Result<Pcm, VoiceError> {
        if text == "Empty" {
            Ok(Pcm {
                samples: Vec::new(),
                rate: 16_000,
                channels: 1,
            })
        } else {
            Ok(pcm(0.2))
        }
    }

    async fn play(
        &self,
        _: Pcm,
        _: &VoiceSettings,
        _: Arc<std::sync::atomic::AtomicBool>,
        _: anima_runtime::voice::Meter,
    ) -> Result<(), VoiceError> {
        self.plays.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    fn event(&self, _: VoiceEvent) {}
}

fn backend() -> (Arc<dyn VoiceBackend>, Arc<AtomicUsize>) {
    let plays = Arc::new(AtomicUsize::new(0));
    (
        Arc::new(Immediate {
            plays: Arc::clone(&plays),
        }),
        plays,
    )
}

#[test]
fn speech_priority_named_levels_and_numeric_weights_round_and_default() {
    assert_eq!(SpeechPriority::named("critical").weight(), 300);
    assert_eq!(SpeechPriority::named("high").weight(), 200);
    assert_eq!(SpeechPriority::named("normal").weight(), 100);
    assert_eq!(SpeechPriority::named("low").weight(), 0);
    for unknown in ["urgent", "", "HIGH", " high"] {
        assert_eq!(SpeechPriority::named(unknown), SpeechPriority::Normal);
        assert_eq!(SpeechPriority::named(unknown).weight(), 100);
    }
    for (value, expected) in [
        (42.0, 42),
        (0.0, 0),
        (-7.0, -7),
        (150.4, 150),
        (150.5, 151),
        (99.6, 100),
    ] {
        assert_eq!(SpeechPriority::Weight(value).weight(), expected);
    }
    assert_eq!(SpeechPriority::Weight(f64::NAN).weight(), 100);
    assert_eq!(SpeechPriority::Weight(f64::INFINITY).weight(), 100);
}

#[tokio::test]
async fn default_intent_options_generate_ids_and_explicit_ids_are_kept() {
    let voice = Voice::default();
    let (backend, _) = backend();
    let first = voice
        .enqueue(
            Arc::clone(&backend),
            SpeechInput::Pcm(pcm(0.1)),
            IntentOptions::default(),
        )
        .unwrap();
    let second = voice
        .enqueue(
            Arc::clone(&backend),
            SpeechInput::Pcm(pcm(0.2)),
            IntentOptions::default(),
        )
        .unwrap();
    assert!(first.id().starts_with("speech-"));
    assert!(second.id().starts_with("speech-"));
    assert_ne!(first.id(), second.id());
    let (first_id, second_id) = (first.id().to_owned(), second.id().to_owned());
    assert_eq!(first.wait().await.unwrap().id, first_id);
    assert_eq!(second.wait().await.unwrap().id, second_id);

    let explicit = voice
        .enqueue(
            backend,
            SpeechInput::Pcm(pcm(0.3)),
            IntentOptions {
                id: Some("i-1".into()),
                priority: SpeechPriority::Low,
                behavior: IntentBehavior::Queue,
            },
        )
        .unwrap();
    assert_eq!(explicit.id(), "i-1");
    let receipt = explicit.wait().await.unwrap();
    assert_eq!(receipt.id, "i-1");
    assert_eq!(receipt.chunks, 1);
    assert!(!receipt.aborted);
}

#[tokio::test]
async fn cancel_unknown_interrupt_and_stop_on_idle_queue_keep_fresh_speech_playable() {
    let voice = Voice::default();
    let (backend, _) = backend();
    assert!(!voice.cancel("unknown"));
    voice.interrupt();
    voice.stop();
    let intent = voice
        .enqueue(
            backend,
            SpeechInput::Pcm(pcm(0.1)),
            IntentOptions::default(),
        )
        .unwrap();
    assert!(!intent.is_cancelled());
    let receipt = intent.wait().await.unwrap();
    assert!(!receipt.aborted);
    assert_eq!(voice.pending(), 0);
    assert!(!voice.is_playing());
}

#[tokio::test]
async fn replace_with_nothing_active_starts_immediately() {
    let voice = Voice::default();
    let (backend, _) = backend();
    let intent = voice
        .enqueue(
            backend,
            SpeechInput::Pcm(pcm(0.1)),
            IntentOptions {
                id: Some("solo".into()),
                behavior: IntentBehavior::Replace,
                ..IntentOptions::default()
            },
        )
        .unwrap();
    let receipt = intent.wait().await.unwrap();
    assert_eq!(receipt.id, "solo");
    assert!(!receipt.aborted);
}

#[tokio::test]
async fn synthesized_empty_audio_fails_without_playback_and_allows_next_intent() {
    let voice = Voice::default();
    let (backend, plays) = backend();
    let empty = voice
        .enqueue(
            Arc::clone(&backend),
            SpeechInput::Text("Empty".into()),
            IntentOptions::default(),
        )
        .unwrap();
    assert!(matches!(empty.wait().await, Err(VoiceError::InvalidAudio)));
    assert_eq!(
        plays.load(Ordering::Acquire),
        0,
        "empty synthesis must never start playback"
    );

    let next = voice
        .enqueue(
            backend,
            SpeechInput::Text("Next".into()),
            IntentOptions::default(),
        )
        .unwrap();
    let receipt = next.wait().await.unwrap();
    assert!(!receipt.aborted);
    assert_eq!(plays.load(Ordering::Acquire), 1);
}
