// SPDX-License-Identifier: GPL-3.0-or-later

//! Mock-TTS-server end-to-end test.
//!
//! Spins up a local `mockito` HTTP server that answers `POST /audio/speech` with a
//! canned WAV (~500 ms of a 440 Hz sine). The request body is checked against the
//! expected OpenAI-compatible shape. The pipeline feeds the bytes through a capture
//! sink; the test asserts:
//!
//! 1. synthesis happened exactly once across two speaks (second was served from cache),
//! 2. playback committed to the sink and every sample landed in the capture buffer,
//! 3. ≥ 3 lip-sync amplitude events fired,
//! 4. Started/Done lifecycle events fired,
//! 5. the cache directory holds the WAV on disk.

use std::sync::Arc;

use anima_speech::{
    build_tts_client, CaptureSinkFactory, SpeechAudioCache, SpeechEvent, SpeechPipeline,
    SynthesizeOptions, TtsProviderConfig,
};

fn sine_wav(seconds: f32) -> Vec<u8> {
    let sample_rate = 24_000u32;
    let channels = 1u16;
    let n = (seconds * sample_rate as f32) as usize;
    let mut pcm = Vec::with_capacity(n * 2);
    for i in 0..n {
        let t = i as f32 / sample_rate as f32;
        let sample = (t * 440.0 * 2.0 * std::f32::consts::PI).sin() * 0.6;
        let value = (sample * i16::MAX as f32) as i16;
        pcm.extend_from_slice(&value.to_le_bytes());
    }
    anima_speech::wav_from_pcm16(&pcm, sample_rate, channels)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_tts_server_end_to_end() {
    let wav_bytes = sine_wav(0.5);
    assert!(wav_bytes.len() > 44);

    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("POST", "/v1/audio/speech")
        .match_header(
            "authorization",
            mockito::Matcher::Exact("Bearer test-key".to_string()),
        )
        .match_body(mockito::Matcher::PartialJsonString(
            r#"{"model":"tts-1","input":"hello world","voice":"alloy"}"#.to_string(),
        ))
        .with_status(200)
        .with_header("content-type", "audio/wav")
        .with_body(wav_bytes)
        .expect(1)
        .create_async()
        .await;

    let client = build_tts_client(TtsProviderConfig {
        id: "openai-audio-speech".to_string(),
        kind: None,
        api_key: Some("test-key".to_string()),
        base_url: Some(format!("{}/v1/", server.url())),
        model: Some("tts-1".to_string()),
        voice: Some("alloy".to_string()),
        extra: Default::default(),
    })
    .expect("client builds");

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let cache = SpeechAudioCache::open(temp_dir.path().join("speech-cache"));
    let sink = Arc::new(CaptureSinkFactory::new());
    let pipeline = SpeechPipeline::new(client, cache, sink.clone(), "e2e");

    let mut events = pipeline.subscribe();

    // First speak: hits the network.
    let sentence_id = pipeline
        .speak("hello world", "alloy", &SynthesizeOptions::default())
        .await
        .expect("speak succeeds");

    // Drain the event bus until Done for our sentence (bounded).
    let mut amplitudes = 0usize;
    let mut saw_started = false;
    let mut saw_done = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while !saw_done {
        let next = tokio::time::timeout_at(deadline, events.recv());
        match next.await {
            Ok(Ok(SpeechEvent::Started { sentence_id: id })) => {
                assert_eq!(id, sentence_id);
                saw_started = true;
            }
            Ok(Ok(SpeechEvent::Amplitude { level })) => {
                assert!((0.0..=1.0).contains(&level));
                amplitudes += 1;
            }
            Ok(Ok(SpeechEvent::Done {})) => saw_done = true,
            Ok(Ok(SpeechEvent::Error { message })) => panic!("unexpected error event: {message}"),
            Ok(Ok(SpeechEvent::Aborted {})) => panic!("unexpected abort"),
            Ok(Err(_)) | Err(_) => panic!("event bus closed or timed out before Done"),
        }
    }

    assert!(saw_started, "Started must fire");
    assert!(saw_done, "Done must fire");
    assert!(
        amplitudes >= 3,
        "expected ≥ 3 amplitude events, got {amplitudes}"
    );

    // Capture sink received the decoded samples. 500 ms @ 24 kHz ≈ 12_000.
    let sample_count = sink.sample_count();
    assert!(
        (10_000..=14_000).contains(&sample_count),
        "capture sink should hold ~12_000 samples, got {sample_count}"
    );

    // Second speak with identical input: must be served from cache (mock still expects 1 hit).
    let _sentence_id_2 = pipeline
        .speak("hello world", "alloy", &SynthesizeOptions::default())
        .await
        .expect("cached speak succeeds");
    let mut saw_done_2 = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while !saw_done_2 {
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Ok(SpeechEvent::Done {})) => saw_done_2 = true,
            Ok(Ok(_)) => {}
            Ok(Err(_)) | Err(_) => panic!("event bus closed or timed out before cached Done"),
        }
    }
    assert!(saw_done_2);

    mock.assert_async().await; // exactly one HTTP call across both speaks (expect(1))

    // Cache landed on disk with one entry.
    let stats = pipeline.cache_stats().await;
    assert_eq!(stats.entries, 1, "cache must hold exactly one entry");
    assert!(stats.bytes > 0);
    let on_disk = temp_dir
        .path()
        .join("speech-cache")
        .read_dir()
        .expect("cache dir exists")
        .count();
    assert_eq!(on_disk, 1, "cache dir must contain the WAV entry");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_error_surfaces_as_error_event() {
    let mut server = mockito::Server::new_async().await;
    let _mock = server
        .mock("POST", "/v1/audio/speech")
        .match_body(mockito::Matcher::Any)
        .with_status(500)
        .with_body("upstream exploded")
        .expect(1)
        .create_async()
        .await;

    let client = build_tts_client(TtsProviderConfig {
        id: "openai-audio-speech".to_string(),
        kind: None,
        api_key: Some("test-key".to_string()),
        base_url: Some(format!("{}/v1/", server.url())),
        model: Some("tts-1".to_string()),
        voice: Some("alloy".to_string()),
        extra: Default::default(),
    })
    .expect("client builds");

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let cache = SpeechAudioCache::open(temp_dir.path().join("speech-cache"));
    let sink = Arc::new(CaptureSinkFactory::new());
    let pipeline = SpeechPipeline::new(client, cache, sink, "e2e-err");

    let mut events = pipeline.subscribe();
    let err = pipeline
        .speak("hi", "alloy", &SynthesizeOptions::default())
        .await
        .expect_err("speak must fail");
    assert!(
        err.to_string().contains("500"),
        "error must carry status: {err}"
    );

    let saw_error = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let mut found = false;
        while !found {
            if let Ok(SpeechEvent::Error { message }) = events.recv().await {
                assert!(message.contains("500"));
                found = true;
            }
        }
        found
    })
    .await
    .unwrap_or(false);
    assert!(saw_error, "an Error event must fire");
}

struct StashSink {
    stashed: std::sync::Mutex<Option<anima_speech::BoxedSource>>,
}

impl StashSink {
    fn new() -> Self {
        Self {
            stashed: std::sync::Mutex::new(None),
        }
    }
}

impl anima_speech::SpeechSinkFactory for StashSink {
    fn play(
        &self,
        source: anima_speech::BoxedSource,
        _sentence_id: &str,
    ) -> Result<(), anima_speech::SpeechError> {
        *self.stashed.lock().unwrap() = Some(source);
        Ok(())
    }

    fn stop(&self) {
        // Drop the stashed source: the sentence never completes naturally.
        let _ = self.stashed.lock().unwrap().take();
    }

    fn is_available(&self) -> bool {
        true
    }
}

/// Synthesizer whose first call blocks on a test-controlled gate; later
/// calls return immediately. Used to hold synthesis A pending while B
/// starts, then release A and observe which turn reaches the sink.
struct GatedSynth {
    wav: Vec<u8>,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    calls: std::sync::atomic::AtomicUsize,
}

impl GatedSynth {
    fn new(wav: Vec<u8>) -> Self {
        Self {
            wav,
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

#[async_trait::async_trait]
impl anima_speech::SpeechSynthesizer for GatedSynth {
    fn id(&self) -> &str {
        "gated"
    }

    async fn synthesize(
        &self,
        _text: &str,
        _voice: &str,
        _options: &SynthesizeOptions,
    ) -> Result<anima_speech::AudioStream, anima_speech::SpeechError> {
        let first = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
        if first {
            self.entered.notify_waiters();
            self.release.notified().await;
        }
        let wav = self.wav.clone();
        Ok(Box::pin(futures_util::stream::once(async move {
            Ok(bytes::Bytes::from(wav))
        })))
    }
}

/// Test-local recording sink: drains samples like the capture sink and
/// remembers committed sentence ids, in append order. (Production
/// `CaptureSinkFactory` keeps no history.)
struct RecorderSink {
    sink: CaptureSinkFactory,
    played: std::sync::Mutex<Vec<String>>,
}

impl RecorderSink {
    fn new() -> Self {
        Self {
            sink: CaptureSinkFactory::new(),
            played: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn played_sentences(&self) -> Vec<String> {
        self.played.lock().unwrap().clone()
    }

    fn sample_count(&self) -> usize {
        self.sink.sample_count()
    }
}

impl anima_speech::SpeechSinkFactory for RecorderSink {
    fn play(
        &self,
        source: anima_speech::BoxedSource,
        sentence_id: &str,
    ) -> Result<(), anima_speech::SpeechError> {
        self.played.lock().unwrap().push(sentence_id.to_string());
        self.sink.play(source, sentence_id)
    }

    fn stop(&self) {
        self.sink.stop();
    }

    fn is_available(&self) -> bool {
        true
    }
}

fn gated_pipeline(
    wav: Vec<u8>,
) -> (
    SpeechPipeline,
    Arc<RecorderSink>,
    Arc<GatedSynth>,
    tempfile::TempDir,
) {
    let synth = Arc::new(GatedSynth::new(wav));
    let sink = Arc::new(RecorderSink::new());
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let cache = SpeechAudioCache::open(temp_dir.path().join("speech-cache"));
    let pipeline = SpeechPipeline::new(synth.clone(), cache, sink.clone(), "e2e-gated");
    pipeline.set_cache_enabled(false);
    (pipeline, sink, synth, temp_dir)
}

async fn drain_events_timeout(
    events: &mut tokio::sync::broadcast::Receiver<SpeechEvent>,
    dur: std::time::Duration,
) -> Vec<SpeechEvent> {
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + dur;
    let recv = async {
        loop {
            match events.recv().await {
                Ok(event) => out.push(event),
                Err(_) => break,
            }
        }
    };
    let _ = tokio::time::timeout_at(deadline, recv).await;
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn newer_speak_supersedes_held_synthesis_only_newer_reaches_sink() {
    let (pipeline, sink, synth, _dir) = gated_pipeline(sine_wav(0.2));
    let pipeline = Arc::new(pipeline);
    let mut events = pipeline.subscribe();

    // A: starts synthesis and blocks on the gate (pending).
    let pipeline_a = Arc::clone(&pipeline);
    let a = tokio::spawn(async move {
        pipeline_a
            .speak("aaaa", "alloy", &SynthesizeOptions::default())
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), synth.entered.notified())
        .await
        .expect("synthesis A entered");

    // B: newer speak while A is still synthesizing.
    let b_id = pipeline
        .speak("bbbb", "alloy", &SynthesizeOptions::default())
        .await
        .expect("speak B succeeds");

    // Release A: its guarded commit must fail; only B may reach the sink.
    synth.release.notify_waiters();
    let a_result = tokio::time::timeout(std::time::Duration::from_secs(5), a)
        .await
        .expect("speak A settles")
        .expect("speak A task panicked");
    assert!(
        a_result.is_ok(),
        "superseded A settles without error: {a_result:?}"
    );
    let a_id = a_result.unwrap();
    assert_ne!(a_id, b_id);

    assert_eq!(
        sink.played_sentences(),
        vec![b_id.clone()],
        "only the newer turn may be appended to the sink"
    );
    assert!(sink.sample_count() > 0, "B audio reached the sink");

    let seen = drain_events_timeout(&mut events, std::time::Duration::from_millis(300)).await;
    let started: Vec<String> = seen
        .iter()
        .filter_map(|event| match event {
            SpeechEvent::Started { sentence_id } => Some(sentence_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(started, vec![b_id], "Started only for the committed turn");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_pending_synthesis_never_plays_or_starts() {
    let (pipeline, sink, synth, _dir) = gated_pipeline(sine_wav(0.2));
    let pipeline = Arc::new(pipeline);
    let mut events = pipeline.subscribe();

    let pipeline_a = Arc::clone(&pipeline);
    let a = tokio::spawn(async move {
        pipeline_a
            .speak("aaaa", "alloy", &SynthesizeOptions::default())
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), synth.entered.notified())
        .await
        .expect("synthesis A entered");

    // Cancel while A is still synthesizing (pending, not yet current-playing).
    let cancelled = pipeline.cancel_current();
    assert!(cancelled.is_some(), "pending turn is cancellable");

    synth.release.notify_waiters();
    let a_result = tokio::time::timeout(std::time::Duration::from_secs(5), a)
        .await
        .expect("speak A settles")
        .expect("speak A task panicked");
    assert!(
        a_result.is_ok(),
        "cancelled A settles without error: {a_result:?}"
    );

    assert_eq!(
        sink.played_sentences(),
        Vec::<String>::new(),
        "cancelled pending turn must never reach the sink"
    );
    assert_eq!(sink.sample_count(), 0, "no audio may be committed");

    let seen = drain_events_timeout(&mut events, std::time::Duration::from_millis(300)).await;
    assert!(
        !seen
            .iter()
            .any(|event| matches!(event, SpeechEvent::Started { .. })),
        "no Started may fire for a cancelled pending turn: {seen:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_current_aborts_playback() {
    let mut server = mockito::Server::new_async().await;
    let _mock = server
        .mock("POST", "/v1/audio/speech")
        .match_body(mockito::Matcher::Any)
        .with_status(200)
        .with_header("content-type", "audio/wav")
        .with_body(sine_wav(1.0))
        .create_async()
        .await;

    let client = build_tts_client(TtsProviderConfig {
        id: "openai-audio-speech".to_string(),
        kind: None,
        api_key: Some("test-key".to_string()),
        base_url: Some(format!("{}/v1/", server.url())),
        model: Some("tts-1".to_string()),
        voice: Some("alloy".to_string()),
        extra: Default::default(),
    })
    .expect("client builds");

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let cache = SpeechAudioCache::open(temp_dir.path().join("speech-cache"));
    let sink = Arc::new(StashSink::new());
    let pipeline = SpeechPipeline::new(client, cache, sink, "e2e-abort");

    let mut events = pipeline.subscribe();
    let sentence_id = pipeline
        .speak("hello world", "alloy", &SynthesizeOptions::default())
        .await
        .expect("speak succeeds");

    let aborted = pipeline
        .cancel_current()
        .expect("in-flight sentence is aborted");
    assert_eq!(aborted, sentence_id);

    let saw_started = std::sync::Mutex::new(false);
    let saw_aborted = std::sync::Mutex::new(false);
    let saw_done = std::sync::Mutex::new(false);
    let drain = async {
        loop {
            match events.recv().await {
                Ok(SpeechEvent::Started { .. }) => *saw_started.lock().unwrap() = true,
                Ok(SpeechEvent::Aborted {}) => *saw_aborted.lock().unwrap() = true,
                Ok(SpeechEvent::Done {}) => *saw_done.lock().unwrap() = true,
                Ok(_) => {}
                Err(_) => break,
            }
            if *saw_aborted.lock().unwrap() && *saw_started.lock().unwrap() {
                break;
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), drain)
        .await
        .expect("Aborted fires in time");
    assert!(*saw_started.lock().unwrap(), "Started fired");
    assert!(
        *saw_aborted.lock().unwrap(),
        "Aborted fired after cancel_current"
    );
    assert!(
        !*saw_done.lock().unwrap(),
        "Done must NOT fire for an aborted sentence"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_error_does_not_poison_next_utterance() {
    let mut server = mockito::Server::new_async().await;
    let _bad = server
        .mock("POST", "/v1/audio/speech")
        .match_body(mockito::Matcher::PartialJsonString(
            r#"{"input":"bad-utterance","model":"tts-1"}"#.to_string(),
        ))
        .with_status(500)
        .with_body("upstream exploded")
        .expect(1)
        .create_async()
        .await;
    let _good = server
        .mock("POST", "/v1/audio/speech")
        .match_body(mockito::Matcher::PartialJsonString(
            r#"{"input":"good-utterance","model":"tts-1"}"#.to_string(),
        ))
        .with_status(200)
        .with_header("content-type", "audio/wav")
        .with_body(sine_wav(0.2))
        .expect(1)
        .create_async()
        .await;

    let client = build_tts_client(TtsProviderConfig {
        id: "openai-audio-speech".to_string(),
        kind: None,
        api_key: Some("test-key".to_string()),
        base_url: Some(format!("{}/v1/", server.url())),
        model: Some("tts-1".to_string()),
        voice: Some("alloy".to_string()),
        extra: Default::default(),
    })
    .expect("client builds");

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let cache = SpeechAudioCache::open(temp_dir.path().join("speech-cache"));
    let sink = Arc::new(CaptureSinkFactory::new());
    let pipeline = SpeechPipeline::new(client, cache, sink.clone(), "e2e-queued-error");
    pipeline.set_cache_enabled(false);
    let mut events = pipeline.subscribe();

    // Bad first: synthesis/provider error surfaces, no playback.
    let err = pipeline
        .speak("bad-utterance", "alloy", &SynthesizeOptions::default())
        .await
        .expect_err("bad utterance must fail");
    assert!(err.to_string().contains("500"), "bad error carries status: {err}");
    assert_eq!(sink.sample_count(), 0, "bad utterance must not reach the sink");

    // Good second: completes independently despite the earlier error.
    let good_id = pipeline
        .speak("good-utterance", "alloy", &SynthesizeOptions::default())
        .await
        .expect("good utterance succeeds after queued error");
    assert!(sink.sample_count() > 0, "good utterance audio reached the sink");

    // Events in order: Error for bad, then Started(good)/Done for good.
    let seen = drain_events_timeout(&mut events, std::time::Duration::from_millis(300)).await;
    let error_at = seen
        .iter()
        .position(|e| matches!(e, SpeechEvent::Error { .. }))
        .expect("Error event for bad utterance");
    let started_at = seen
        .iter()
        .position(|e| matches!(e, SpeechEvent::Started { sentence_id } if *sentence_id == good_id))
        .expect("Started event for good utterance");
    let done_at = seen
        .iter()
        .position(|e| matches!(e, SpeechEvent::Done {}))
        .expect("Done event for good utterance");
    assert!(error_at < started_at, "Error precedes good Started: {seen:?}");
    assert!(started_at < done_at, "Started precedes Done: {seen:?}");
    assert_eq!(
        seen.iter()
            .filter(|e| matches!(e, SpeechEvent::Error { .. }))
            .count(),
        1,
        "exactly one Error event: {seen:?}"
    );
}

struct CountingSynth {
    wav: Vec<u8>,
    calls: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl anima_speech::SpeechSynthesizer for CountingSynth {
    fn id(&self) -> &str {
        "counting"
    }

    async fn synthesize(
        &self,
        _text: &str,
        _voice: &str,
        _options: &SynthesizeOptions,
    ) -> Result<anima_speech::AudioStream, anima_speech::SpeechError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let wav = self.wav.clone();
        Ok(Box::pin(futures_util::stream::once(async move {
            Ok(bytes::Bytes::from(wav))
        })))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cache_disabled_refetches_every_speak() {
    let synth = Arc::new(CountingSynth {
        wav: sine_wav(0.2),
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let sink = Arc::new(RecorderSink::new());
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let cache = SpeechAudioCache::open(temp_dir.path().join("speech-cache"));
    let pipeline = SpeechPipeline::new(synth.clone(), cache, sink.clone(), "e2e-nocache");
    pipeline.set_cache_enabled(false);

    let first = pipeline
        .speak("same text", "alloy", &SynthesizeOptions::default())
        .await
        .expect("first speak succeeds");
    let second = pipeline
        .speak("same text", "alloy", &SynthesizeOptions::default())
        .await
        .expect("second speak succeeds");

    assert_ne!(first, second, "each speak gets a distinct sentence id");
    assert_eq!(
        synth.calls.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "cache-disabled speak must resynthesize identical text"
    );
    assert_eq!(
        sink.played_sentences(),
        vec![first, second],
        "both cache-disabled turns reach the sink in order"
    );
    let stats = pipeline.cache_stats().await;
    assert_eq!(stats.entries, 0, "disabled cache stores no entries");
    assert_eq!(stats.bytes, 0, "disabled cache stores no bytes");
}
