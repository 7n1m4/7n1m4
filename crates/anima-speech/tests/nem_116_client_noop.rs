//! Deterministic integration tests for the `speech-noop` synthesizer.
//!
//! Exercises only the publicly re-exported surface:
//! `build_tts_client`, `TtsProviderConfig`, `AudioFormat`, `SynthesizeOptions`,
//! and the `SpeechSynthesizer` trait methods on the resulting client. The noop
//! client never touches the network: every `synthesize` call returns a 44-byte
//! silent WAV header regardless of text, voice, or options, and never errors.

use anima_speech::{build_tts_client, AudioFormat, SynthesizeOptions, TtsProviderConfig};
use futures_util::StreamExt as _;

fn noop_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "speech-noop".into(),
        kind: None,
        api_key: None,
        base_url: None,
        model: None,
        voice: None,
        extra: serde_json::Map::new(),
    }
}

#[tokio::test]
async fn noop_client_builds_from_public_config() {
    let client = build_tts_client(noop_cfg()).expect("noop client must build");
    assert_eq!(client.id(), "speech-noop");
    assert_eq!(client.degraded_reason(), None);

    // Construction alone proves nothing about output: the built client must
    // really return a valid silent 24 kHz mono WAV.
    let stream = client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
        .expect("noop synthesize must succeed");
    let wav = drain_stream(stream).await;
    assert_eq!(wav.len(), 44, "noop emits a header-only WAV");
    let decoded = rune_audio::wav::decode_wav(&wav).expect("noop WAV must decode");
    assert_eq!(decoded.info.sample_rate, 24_000);
    assert_eq!(decoded.info.channels, 1);
    assert!(decoded.samples.is_empty(), "noop carries no PCM samples");
}

#[tokio::test]
async fn noop_synthesize_never_errors_and_is_text_voice_agnostic() {
    let client = build_tts_client(noop_cfg()).expect("noop client must build");
    let cases = [
        ("", ""),
        ("hello", ""),
        ("", "af_heart"),
        ("hello", "af_heart"),
        ("\n\tunicode 🎧 newline\t", "weird/voice_42"),
        (
            "a very long sentence that should not change anything at all",
            "anything",
        ),
    ];
    let mut baseline: Option<Vec<u8>> = None;
    for (text, voice) in cases {
        let stream = client
            .synthesize(text, voice, &SynthesizeOptions::default())
            .await
            .expect("noop synthesize must never error");
        let bytes = drain_stream(stream).await;
        assert_eq!(bytes.len(), 44, "noop output is always header-only WAV");
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        let got = baseline.get_or_insert(bytes.clone());
        assert_eq!(bytes, *got, "text and voice must not affect noop output");
    }
}

#[tokio::test]
async fn noop_synthesize_ignores_all_options() {
    let client = build_tts_client(noop_cfg()).expect("noop client must build");
    let mut extra = serde_json::Map::new();
    extra.insert("whatever".into(), serde_json::Value::Bool(true));
    let noisy = SynthesizeOptions {
        model: Some("some-model".into()),
        speed: Some(2.5),
        pitch: Some(-0.5),
        response_format: Some(AudioFormat::Mp3),
        intonation: Some(1.5),
        volume: Some(0.25),
        extra,
    };
    let plain = drain_stream(
        client
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .expect("ok"),
    )
    .await;
    let with_options = drain_stream(client.synthesize("hi", "v", &noisy).await.expect("ok")).await;
    assert_eq!(with_options, plain);
    assert_eq!(with_options.len(), 44);
}

#[tokio::test]
async fn noop_synthesize_is_deterministic_across_calls() {
    let client = build_tts_client(noop_cfg()).expect("noop client must build");
    let first = drain_stream(
        client
            .synthesize("a", "b", &SynthesizeOptions::default())
            .await
            .expect("ok"),
    )
    .await;
    let second = drain_stream(
        client
            .synthesize("a", "b", &SynthesizeOptions::default())
            .await
            .expect("ok"),
    )
    .await;
    assert_eq!(first, second);
    assert_eq!(client.id(), "speech-noop");
    assert_eq!(client.degraded_reason(), None);
}

#[tokio::test]
async fn noop_stream_emits_one_chunk_then_terminates() {
    let client = build_tts_client(noop_cfg()).expect("noop client must build");
    let mut stream = client
        .synthesize("hi", "", &SynthesizeOptions::default())
        .await
        .expect("noop synthesize must succeed");
    let first = stream
        .next()
        .await
        .expect("exactly one chunk expected")
        .expect("chunk ok");
    assert_eq!(first.len(), 44);
    assert!(stream.next().await.is_none(), "stream must terminate");
    assert!(
        stream.next().await.is_none(),
        "terminated stream stays ended"
    );
}

#[tokio::test]
async fn noop_synthesize_through_trait_object_keeps_id() {
    // SpeechSynthesizer is not publicly re-exported, so the trait object type
    // cannot be named here; trait methods are still callable through dyn.
    let client = build_tts_client(noop_cfg()).expect("noop client must build");
    assert_eq!(client.id(), "speech-noop");
    assert_eq!(client.degraded_reason(), None);
    let stream = client
        .synthesize("hello", "", &SynthesizeOptions::default())
        .await
        .expect("noop synthesize must succeed");
    let chunks: Vec<bytes::Bytes> = stream
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .map(|r| r.expect("chunk ok"))
        .collect();
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].len(), 44);
    assert_eq!(&chunks[0][0..4], b"RIFF");
}

// Helper: collect an AudioStream into bytes. The stream's error type is inferred.
async fn drain_stream<S, E>(mut stream: S) -> Vec<u8>
where
    S: futures_util::Stream<Item = Result<bytes::Bytes, E>> + Unpin,
    E: std::fmt::Debug,
{
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        out.extend_from_slice(&chunk.expect("chunk must not be an error"));
    }
    out
}
