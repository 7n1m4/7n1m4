// SPDX-License-Identifier: MIT
//! Legacy voice, speech-pipeline and audio-settings edge cases against the
//! surviving runtime owner. Each case keeps the original input and asserts the
//! observable outcome through typed runtime APIs.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use anima_core::settings::{
    AudioDeviceSettings, ConsciousnessSettings, HearingSettings, SpeechSettings,
};
use anima_runtime::chat::TurnError;
use anima_runtime::voice::{
    IntentBehavior, IntentOptions, Pcm, SpeechInput, SpeechPriority, Voice, VoiceBackend,
    VoiceError, VoiceEvent, VoiceSettings,
};
use anima_runtime::{ProfilePaths, Runtime};
use anima_types::{AttachmentDescriptor, ChatSendRequest};
use async_trait::async_trait;
use tokio::sync::{mpsc, oneshot};

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

fn seed(paths: &ProfilePaths, key: &str, value: &str) {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, 0)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![key, value],
        )
        .unwrap();
}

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

#[tokio::test]
async fn audio_attachment_rejection_keeps_the_draft_and_writes_no_turn() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    handle.set_draft("s1", "hi".into()).await.unwrap();

    let mut send = request("s1", "hi");
    send.attachments = vec![AttachmentDescriptor {
        mime_type: "audio/mpeg".into(),
        data: vec![1, 2, 3].into(),
        file_name: Some("x.mp3".into()),
        url: Some("asset://x.mp3".into()),
    }];
    match handle.send(send).await {
        Err(TurnError::Invalid(error)) => assert!(error.contains("attachment"), "{error}"),
        result => panic!("audio attachment must be rejected, got {result:?}"),
    }

    // The original text and attachment selection survive and nothing persisted.
    assert_eq!(handle.draft("s1").await.unwrap(), "hi");
    assert!(handle.history("s1").await.unwrap().is_empty());
    assert!(handle.turn("s1").await.unwrap().is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn unavailable_local_llm_section_does_not_block_audio_or_consciousness_settings() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();

    // A broken unrelated section must not abort the independent audio or
    // consciousness loads.
    seed(&paths, "settings/local-llm", "{broken");
    handle
        .update::<AudioDeviceSettings>(|audio| {
            audio.selected_input_device = "USB-Mic-1".into();
            audio.selected_output_device = "Studio-Out".into();
        })
        .await
        .unwrap();
    handle
        .update::<ConsciousnessSettings>(|selection| {
            selection.active_provider = "openai".into();
            selection.active_model = "gpt-4o".into();
        })
        .await
        .unwrap();

    let audio = handle.settings::<AudioDeviceSettings>().await.unwrap();
    assert_eq!(audio.selected_input_device, "USB-Mic-1");
    assert_eq!(audio.selected_output_device, "Studio-Out");
    let consciousness = handle.settings::<ConsciousnessSettings>().await.unwrap();
    assert_eq!(consciousness.active_provider, "openai");
    assert_eq!(consciousness.active_model, "gpt-4o");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn empty_zero_input_settings_serve_openai_defaults_without_writing() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();

    // No stored audio-device, speech, hearing or consciousness rows: defaults
    // apply in memory and storage stays untouched.
    let audio = handle.settings::<AudioDeviceSettings>().await.unwrap();
    assert_eq!(audio.selected_input_device, "");
    assert_eq!(audio.selected_output_device, "");
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert_eq!(speech.voice, "");
    let hearing = handle.settings::<HearingSettings>().await.unwrap();
    assert_eq!(hearing.active_provider, "");
    let consciousness = handle.settings::<ConsciousnessSettings>().await.unwrap();
    assert_eq!(consciousness.active_provider, "");
    assert_eq!(consciousness.active_model, "");

    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let stored: i64 = connection
        .query_row(
            "select count(*) from settings where key in ('settings/audio-device','settings/speech','settings/hearing','settings/consciousness')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        stored, 0,
        "reading defaults must never create settings rows"
    );
    runtime.shutdown().await.unwrap();
}

enum Event {
    Synth(String, oneshot::Sender<Result<Pcm, VoiceError>>),
    Play(f32, oneshot::Sender<Result<(), VoiceError>>),
}

struct Concurrent {
    events: mpsc::UnboundedSender<Event>,
}

#[async_trait]
impl VoiceBackend for Concurrent {
    async fn settings(&self) -> Result<VoiceSettings, VoiceError> {
        Ok(VoiceSettings::default())
    }

    async fn synthesize(&self, text: &str) -> Result<Pcm, VoiceError> {
        let (done, result) = oneshot::channel();
        self.events.send(Event::Synth(text.into(), done)).unwrap();
        result.await.unwrap_or(Err(VoiceError::Failed))
    }

    async fn play(
        &self,
        pcm: Pcm,
        _settings: &VoiceSettings,
        _cancel: Arc<AtomicBool>,
        _meter: anima_runtime::voice::Meter,
    ) -> Result<(), VoiceError> {
        let (done, result) = oneshot::channel();
        self.events.send(Event::Play(pcm.samples[0], done)).unwrap();
        result.await.unwrap_or(Err(VoiceError::Failed))
    }

    fn event(&self, _event: VoiceEvent) {}
}

async fn next_event(events: &mut mpsc::UnboundedReceiver<Event>) -> Event {
    tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .expect("queue must make progress")
        .unwrap()
}

#[tokio::test]
async fn prepared_speech_plays_in_enqueue_order_after_out_of_order_synthesis() {
    let voice = Voice::default();
    let (events, mut stream) = mpsc::unbounded_channel();
    let backend: Arc<dyn VoiceBackend> = Arc::new(Concurrent { events });
    let a = voice
        .enqueue(
            backend.clone(),
            SpeechInput::Text("a.".into()),
            IntentOptions {
                id: Some("a".into()),
                ..IntentOptions::default()
            },
        )
        .unwrap();
    let b = voice
        .enqueue(
            backend.clone(),
            SpeechInput::Text("b.".into()),
            IntentOptions {
                id: Some("b".into()),
                ..IntentOptions::default()
            },
        )
        .unwrap();
    let c = voice
        .enqueue(
            backend,
            SpeechInput::Text("c.".into()),
            IntentOptions {
                id: Some("c".into()),
                ..IntentOptions::default()
            },
        )
        .unwrap();

    // Only the head is synthesized first; out-of-order completion cannot
    // jump ahead of it.
    let Event::Synth(first, first_done) = next_event(&mut stream).await else {
        panic!("a must prepare first")
    };
    assert_eq!(first, "a.");
    first_done
        .send(Ok(Pcm {
            samples: vec![0.1, -0.1],
            rate: 16_000,
            channels: 1,
        }))
        .unwrap();
    let Event::Play(value, played) = next_event(&mut stream).await else {
        panic!("a must play next")
    };
    assert_eq!(value, 0.1);
    assert!(stream.try_recv().is_err(), "b and c wait while a plays");
    played.send(Ok(())).unwrap();

    for (text, level) in [("b.", 0.2_f32), ("c.", 0.3)] {
        let Event::Synth(next, done) = next_event(&mut stream).await else {
            panic!("expected {text}")
        };
        assert_eq!(next, text);
        done.send(Ok(Pcm {
            samples: vec![level, -level],
            rate: 16_000,
            channels: 1,
        }))
        .unwrap();
        let Event::Play(actual, finished) = next_event(&mut stream).await else {
            panic!("expected playback")
        };
        assert_eq!(actual, level);
        finished.send(Ok(())).unwrap();
    }
    for (intent, id) in [(a, "a"), (b, "b"), (c, "c")] {
        let receipt = intent.wait().await.unwrap();
        assert_eq!(receipt.id, id);
        assert!(!receipt.aborted);
    }
    assert_eq!(voice.pending(), 0);
    assert!(!voice.is_playing());
}

#[tokio::test]
async fn failed_preparation_reports_an_error_and_later_items_still_play() {
    let voice = Voice::default();
    let (events, mut stream) = mpsc::unbounded_channel();
    let backend: Arc<dyn VoiceBackend> = Arc::new(Concurrent { events });
    let a = voice
        .enqueue(
            backend.clone(),
            SpeechInput::Text("a.".into()),
            IntentOptions {
                id: Some("a".into()),
                ..IntentOptions::default()
            },
        )
        .unwrap();
    let b = voice
        .enqueue(
            backend.clone(),
            SpeechInput::Text("b.".into()),
            IntentOptions {
                id: Some("b".into()),
                ..IntentOptions::default()
            },
        )
        .unwrap();
    let c = voice
        .enqueue(
            backend,
            SpeechInput::Text("c.".into()),
            IntentOptions {
                id: Some("c".into()),
                ..IntentOptions::default()
            },
        )
        .unwrap();

    let Event::Synth(text, first) = next_event(&mut stream).await else {
        panic!()
    };
    assert_eq!(text, "a.");
    first
        .send(Ok(Pcm {
            samples: vec![0.1, -0.1],
            rate: 16_000,
            channels: 1,
        }))
        .unwrap();
    let Event::Play(_, played) = next_event(&mut stream).await else {
        panic!()
    };
    played.send(Ok(())).unwrap();

    let Event::Synth(text, second) = next_event(&mut stream).await else {
        panic!()
    };
    assert_eq!(text, "b.");
    second.send(Err(VoiceError::Unavailable)).unwrap();

    let Event::Synth(text, third) = next_event(&mut stream).await else {
        panic!("c must still prepare")
    };
    assert_eq!(text, "c.");
    third
        .send(Ok(Pcm {
            samples: vec![0.3, -0.3],
            rate: 16_000,
            channels: 1,
        }))
        .unwrap();
    let Event::Play(_, third_played) = next_event(&mut stream).await else {
        panic!()
    };
    third_played.send(Ok(())).unwrap();

    assert!(!a.wait().await.unwrap().aborted);
    assert!(matches!(b.wait().await, Err(VoiceError::Unavailable)));
    assert!(!c.wait().await.unwrap().aborted);
    assert_eq!(voice.pending(), 0);
}

#[tokio::test]
async fn cancel_before_playback_aborts_without_playing_and_cancel_during_playback_receipt_keeps_text(
) {
    // cancelIntent: preparation is canceled before any playback starts.
    let voice = Voice::default();
    let (events, mut stream) = mpsc::unbounded_channel();
    let backend: Arc<dyn VoiceBackend> = Arc::new(Concurrent { events });
    let preparing = voice
        .enqueue(
            backend.clone(),
            SpeechInput::Text("quiet turn".into()),
            IntentOptions {
                id: Some("prep".into()),
                ..IntentOptions::default()
            },
        )
        .unwrap();
    let Event::Synth(text, delayed) = next_event(&mut stream).await else {
        panic!()
    };
    assert_eq!(text, "quiet turn");
    preparing.cancel();
    assert!(matches!(preparing.wait().await, Err(VoiceError::Cancelled)));
    let _ = delayed.send(Ok(Pcm {
        samples: vec![0.1, -0.1],
        rate: 16_000,
        channels: 1,
    }));
    assert!(
        stream.try_recv().is_err(),
        "canceled preparation must never play"
    );

    // cancel during playback: one aborted receipt that still carries identity/text.
    let active = voice
        .enqueue(
            backend.clone(),
            SpeechInput::Text("quiet turn".into()),
            IntentOptions {
                id: Some("active".into()),
                ..IntentOptions::default()
            },
        )
        .unwrap();
    let Event::Synth(_, ready) = next_event(&mut stream).await else {
        panic!()
    };
    ready
        .send(Ok(Pcm {
            samples: vec![0.2, -0.2],
            rate: 16_000,
            channels: 1,
        }))
        .unwrap();
    let Event::Play(_, _playing) = next_event(&mut stream).await else {
        panic!()
    };
    assert!(voice.cancel("active"));
    let receipt = active.wait().await.unwrap();
    assert_eq!(receipt.id, "active");
    assert!(receipt.aborted);
    assert_eq!(receipt.text.as_deref(), Some("quiet turn"));
    assert!(stream.try_recv().is_err());
}

#[tokio::test]
async fn replace_preempts_active_playback_and_delivers_receipts_in_order() {
    let voice = Voice::default();
    let (events, mut stream) = mpsc::unbounded_channel();
    let backend: Arc<dyn VoiceBackend> = Arc::new(Concurrent { events });
    let old = voice
        .enqueue(
            backend.clone(),
            SpeechInput::Pcm(Pcm {
                samples: vec![0.1, -0.1],
                rate: 16_000,
                channels: 1,
            }),
            IntentOptions {
                id: Some("old".into()),
                ..IntentOptions::default()
            },
        )
        .unwrap();
    let Event::Play(_, old_played) = next_event(&mut stream).await else {
        panic!()
    };
    let next = voice
        .enqueue(
            backend.clone(),
            SpeechInput::Text("replacement".into()),
            IntentOptions {
                id: Some("new".into()),
                priority: SpeechPriority::Normal,
                behavior: IntentBehavior::Replace,
            },
        )
        .unwrap();
    let Event::Synth(text, ready) = next_event(&mut stream).await else {
        panic!()
    };
    assert_eq!(text, "replacement");
    ready
        .send(Ok(Pcm {
            samples: vec![0.3, -0.3],
            rate: 16_000,
            channels: 1,
        }))
        .unwrap();
    let Event::Play(value, played) = next_event(&mut stream).await else {
        panic!()
    };
    assert_eq!(value, 0.3);
    played.send(Ok(())).unwrap();
    let receipt = next.wait().await.unwrap();
    assert!(!receipt.aborted);
    assert_eq!(receipt.text.as_deref(), Some("replacement"));
    // The superseded playback attempt can only fail to complete later.
    let _ = old_played.send(Ok(()));
    assert!(old.wait().await.unwrap().aborted);
}

#[tokio::test]
async fn receipts_carry_text_and_intent_identity_in_playback_order() {
    let voice = Voice::default();
    let (events, mut stream) = mpsc::unbounded_channel();
    let backend: Arc<dyn VoiceBackend> = Arc::new(Concurrent { events });
    let mut intents = Vec::new();
    for (id, text) in [("first", "first"), ("second", "second"), ("third", "third")] {
        intents.push((
            voice
                .enqueue(
                    backend.clone(),
                    SpeechInput::Text(format!("{text}.")),
                    IntentOptions {
                        id: Some(id.into()),
                        ..IntentOptions::default()
                    },
                )
                .unwrap(),
            id,
            text,
        ));
    }
    for _ in 0..3 {
        let Event::Synth(_, ready) = next_event(&mut stream).await else {
            panic!()
        };
        ready
            .send(Ok(Pcm {
                samples: vec![0.1, -0.1],
                rate: 16_000,
                channels: 1,
            }))
            .unwrap();
        let Event::Play(_, played) = next_event(&mut stream).await else {
            panic!()
        };
        played.send(Ok(())).unwrap();
    }
    let mut order = Vec::new();
    for (intent, id, text) in intents {
        let receipt = intent.wait().await.unwrap();
        let receipt_id = receipt.id.clone();
        order.push((
            receipt_id.clone(),
            receipt.text.as_deref().map(str::to_owned),
            receipt.aborted,
        ));
        assert_eq!(receipt_id, id);
        assert_eq!(receipt.text.as_deref(), Some(format!("{text}.").as_str()));
        assert!(!receipt.aborted);
    }
    assert_eq!(
        order
            .iter()
            .map(|(id, _, _)| id.as_str())
            .collect::<Vec<_>>(),
        ["first", "second", "third"]
    );
}
