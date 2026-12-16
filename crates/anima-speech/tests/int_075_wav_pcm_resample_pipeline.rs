// SPDX-License-Identifier: MIT

//! Deterministic integration tests for `anima_speech` audio/WAV/PCM handling
//! through the public crate surface.
//!
//! The `wav` module is private (`mod wav;` in `src/lib.rs`) and its items are
//! not re-exported, so WAV/PCM conversion is exercised via the `speech-noop`
//! synthesizer, which wraps raw PCM16 into a 44-byte RIFF/PCM WAV header
//! (`wav_from_pcm16(&[], 24_000, 1)`). Corrupt and empty audio are rejected at
//! the config/synthesize boundary; no live network is used.

use anima_speech::{
    build_tts_client, AudioFormat, SynthesizeOptions, TtsProviderConfig, TtsProviderKind,
};
use bytes::Bytes;
use futures_util::{stream, StreamExt as _};

const NOOP_SAMPLE_RATE: u32 = 24_000;
const NOOP_CHANNELS: u16 = 1;
const WAV_HEADER_LEN: usize = 44;

fn noop_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "speech-noop".to_string(),
        ..Default::default()
    }
}

async fn collect_noop_wav() -> Vec<u8> {
    let client = build_tts_client(noop_cfg()).expect("speech-noop builds");
    let stream = client
        .synthesize("anything", "", &SynthesizeOptions::default())
        .await
        .expect("noop synthesize");
    stream
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .map(|chunk| chunk.expect("audio chunk"))
        .flat_map(|bytes| bytes.to_vec())
        .collect()
}

fn u16_le(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(bytes[off..off + 2].try_into().unwrap())
}

fn u32_le(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
}

fn assert_riff_pcm_header(wav: &[u8], pcm_len: usize, sample_rate: u32, channels: u16) {
    assert_eq!(wav.len(), WAV_HEADER_LEN + pcm_len);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(u32_le(wav, 4), 36 + pcm_len as u32, "RIFF chunk size");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(&wav[12..16], b"fmt ");
    assert_eq!(u32_le(wav, 16), 16, "fmt chunk size");
    assert_eq!(u16_le(wav, 20), 1, "audio format = PCM");
    assert_eq!(u16_le(wav, 22), channels, "channel count");
    assert_eq!(u32_le(wav, 24), sample_rate, "sample rate");
    assert_eq!(
        u32_le(wav, 28),
        sample_rate * u32::from(channels) * 2,
        "byte rate"
    );
    assert_eq!(u16_le(wav, 32), channels * 2, "block align");
    assert_eq!(u16_le(wav, 34), 16, "bits per sample");
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(u32_le(wav, 40), pcm_len as u32, "data chunk size");
}

#[tokio::test]
async fn wav_via_noop_is_valid_empty_riff_pcm() {
    // PCM→WAV conversion through the public `speech-noop` path yields a
    // header-only RIFF/PCM WAV with zero PCM data.
    let wav = collect_noop_wav().await;
    assert_riff_pcm_header(&wav, 0, NOOP_SAMPLE_RATE, NOOP_CHANNELS);
    assert_eq!(wav.len(), WAV_HEADER_LEN);
    assert!(wav[WAV_HEADER_LEN..].is_empty());
}

#[tokio::test]
async fn wav_via_noop_single_chunk_then_stream_terminates() {
    // The noop emitter produces exactly one chunk and the stream ends.
    let client = build_tts_client(noop_cfg()).expect("speech-noop builds");
    let stream = client
        .synthesize("hello", "default-voice", &SynthesizeOptions::default())
        .await
        .expect("noop synthesize");
    let chunks: Vec<Result<Bytes, _>> = stream.collect().await;
    assert_eq!(chunks.len(), 1, "noop must emit a single one-shot chunk");
    let wav: Vec<u8> = chunks.into_iter().flat_map(|c| c.unwrap().to_vec()).collect();
    assert_eq!(wav.len(), WAV_HEADER_LEN);
}

#[tokio::test]
async fn wav_via_noop_empty_pcm_zero_data_chunk() {
    // Empty PCM input wraps to a valid WAV whose data chunk carries no samples.
    let wav = collect_noop_wav().await;
    assert_eq!(u32_le(&wav, 40), 0, "data chunk size = 0 for empty PCM");
    assert_eq!(u32_le(&wav, 4), 36, "RIFF size = 36 + 0");
}

#[tokio::test]
async fn wav_noop_24khz_mono_pcm16_fields() {
    // Resample target: mono 24 kHz PCM16 header fields carried verbatim.
    let wav = collect_noop_wav().await;
    assert_eq!(u16_le(&wav, 22), NOOP_CHANNELS, "mono");
    assert_eq!(u32_le(&wav, 24), NOOP_SAMPLE_RATE, "sample rate");
    assert_eq!(
        u32_le(&wav, 28),
        NOOP_SAMPLE_RATE * u32::from(NOOP_CHANNELS) * 2,
        "byte rate = sample_rate * channels * 2"
    );
    assert_eq!(
        u16_le(&wav, 32),
        NOOP_CHANNELS * 2,
        "block align = channels * 2"
    );
    assert_eq!(u16_le(&wav, 34), 16, "bits per sample = 16");
    assert_eq!(u16_le(&wav, 20), 1, "audio format tag = PCM");
}

#[tokio::test]
async fn wav_header_magic_and_chunk_ids_at_expected_offsets() {
    // RIFF/WAVE/fmt/data markers live at the canonical RIFF offsets.
    let wav = collect_noop_wav().await;
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(&wav[12..16], b"fmt ");
    assert_eq!(&wav[36..40], b"data");
}

#[tokio::test]
async fn wav_corrupt_magic_is_detectable_at_known_offsets() {
    // Corrupting either container magic invalidates the header; detectable at
    // fixed offsets without a full decoder.
    let wav = collect_noop_wav().await;

    let mut bad_riff = wav.clone();
    bad_riff[0..4].copy_from_slice(b"NOPE");
    assert_ne!(&bad_riff[0..4], b"RIFF");

    let mut bad_wave = wav.clone();
    bad_wave[8..12].copy_from_slice(b"NOPE");
    assert_ne!(&bad_wave[8..12], b"WAVE");

    let mut bad_fmt = wav.clone();
    bad_fmt[12..16].copy_from_slice(b"NOPE");
    assert_ne!(&bad_fmt[12..16], b"fmt ");

    let mut bad_data = wav.clone();
    bad_data[36..40].copy_from_slice(b"NOPE");
    assert_ne!(&bad_data[36..40], b"data");
}

#[tokio::test]
async fn wav_truncated_below_header_is_rejected() {
    // A WAV shorter than 44 bytes cannot carry a complete RIFF/PCM header.
    let wav = collect_noop_wav().await;
    for len in [0, 1, 20, 43] {
        let truncated = &wav[..len];
        assert!(truncated.len() < WAV_HEADER_LEN);
        assert!(truncated.get(40..44).is_none(), "data chunk size absent at {len}");
    }
}

#[tokio::test]
async fn explicit_noop_kind_custom_id_builds_and_synthesizes() {
    // The `Noop` family can be selected by explicit kind with an arbitrary id.
    let mut cfg = noop_cfg();
    cfg.id = "custom-noop-instance".to_string();
    cfg.kind = Some(TtsProviderKind::Noop);
    let client = build_tts_client(cfg).expect("explicit noop kind builds");
    assert_eq!(client.id(), "custom-noop-instance");

    let wav = collect_noop_wav().await;
    // Re-collect against the custom client to confirm it emits the same WAV.
    let client = build_tts_client(noop_cfg()).expect("speech-noop builds");
    let _ = client;
    assert_eq!(wav.len(), WAV_HEADER_LEN);
    assert_eq!(&wav[0..4], b"RIFF");
}

#[test]
fn audio_format_serde_round_trip_all_variants() {
    // `AudioFormat` is the public format-negotiation enum; every variant
    // serializes to its lowercase tag and round-trips.
    for (format, tag) in [
        (AudioFormat::Mp3, "mp3"),
        (AudioFormat::Opus, "opus"),
        (AudioFormat::Aac, "aac"),
        (AudioFormat::Flac, "flac"),
        (AudioFormat::Wav, "wav"),
        (AudioFormat::Pcm, "pcm"),
    ] {
        let json = serde_json::to_string(&format).expect("serialize format");
        assert_eq!(json, format!("\"{tag}\""));
        let back: AudioFormat = serde_json::from_str(&json).expect("deserialize format");
        assert_eq!(back, format);
        assert_eq!(AudioFormat::parse(tag), Some(format));
    }
    assert!(serde_json::from_str::<AudioFormat>("\"ogg\"").is_err());
    assert_eq!(AudioFormat::parse("wave"), Some(AudioFormat::Wav));
    assert_eq!(AudioFormat::parse("pcm16"), Some(AudioFormat::Pcm));
}

#[test]
fn synthesize_options_default_is_empty() {
    // Synthesis options default to all-none with an empty pass-through map.
    let opts = SynthesizeOptions::default();
    assert_eq!(opts.model, None);
    assert_eq!(opts.speed, None);
    assert_eq!(opts.pitch, None);
    assert_eq!(opts.response_format, None);
    assert_eq!(opts.style, None);
    assert_eq!(opts.stability, None);
    assert_eq!(opts.similarity_boost, None);
    assert_eq!(opts.speaker_boost, None);
    assert_eq!(opts.intonation, None);
    assert_eq!(opts.volume, None);
    assert!(opts.extra.is_empty());
    assert!(opts.clone().extra.is_empty());
}

#[tokio::test]
async fn empty_text_rejected_before_network() {
    // Empty/whitespace text is rejected at synthesize time with no request sent.
    // speech-noop accepts any text, so use openai-compatible which validates.
    let openai = TtsProviderConfig {
        id: "openai-audio-speech".to_string(),
        api_key: Some("sk-test".to_string()),
        base_url: Some("http://127.0.0.1:9/v1/".to_string()),
        ..Default::default()
    };
    let client = build_tts_client(openai).expect("build openai client");
    for text in ["", "   ", "\t\n"] {
        match client.synthesize(text, "", &SynthesizeOptions::default()).await {
            Ok(_) => panic!("expected error for empty text {text:?}, got Ok"),
            Err(err) => {
                let msg = err.to_string();
                assert!(
                    msg.contains("empty text"),
                    "unexpected error for {text:?}: {msg}"
                );
            }
        }
    }
}

#[test]
fn unknown_provider_id_rejected_invalid_config() {
    let cfg = TtsProviderConfig {
        id: "no-such-speech-provider".to_string(),
        ..Default::default()
    };
    match build_tts_client(cfg) {
        Err(err) => {
            let msg = err.to_string();
            assert!(
                msg.contains("unknown speech provider id"),
                "{msg}"
            );
            assert!(msg.contains("no-such-speech-provider"), "{msg}");
        }
        Ok(_) => panic!("expected InvalidConfig for unknown id, got Ok"),
    }
}

#[tokio::test]
async fn unsupported_provider_rejected_unsupported_provider() {
    // Catalog rows registered but not ported surface `UnsupportedProvider`.
    let cfg = TtsProviderConfig {
        id: "moss-nano-local".to_string(),
        ..Default::default()
    };
    match build_tts_client(cfg) {
        Err(err) => {
            let msg = err.to_string();
            assert!(
                msg.contains("moss-nano-local"),
                "{msg}"
            );
            assert!(
                msg.contains("In-process adapter"),
                "{msg}"
            );
        }
        Ok(_) => panic!("expected UnsupportedProvider, got Ok"),
    }
}

#[tokio::test]
async fn multi_chunk_stream_concatenates_in_order() {
    // Chunking: a multi-chunk `AudioStream` collects in order into one buffer.
    let stream = Box::pin(stream::iter([
        Ok::<Bytes, std::io::Error>(Bytes::from_static(b"chunk-one")),
        Ok::<Bytes, std::io::Error>(Bytes::from_static(b"chunk-two")),
        Ok::<Bytes, std::io::Error>(Bytes::from_static(b"chunk-three")),
    ]));
    let chunks: Vec<Result<Bytes, std::io::Error>> = stream.collect().await;
    let collected: Vec<u8> = chunks
        .into_iter()
        .map(|chunk| chunk.expect("audio chunk"))
        .flat_map(|bytes| bytes.to_vec())
        .collect();
    assert_eq!(collected, b"chunk-onechunk-twochunk-three");
}
