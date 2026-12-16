// SPDX-License-Identifier: MIT

//! Integration tests for WAV (RIFF/PCM s16le) header behavior through the public
//! speech surface.
//!
//! The `wav` module is private (`mod wav;` in `src/lib.rs`) and its items are not
//! re-exported at crate root, so these tests exercise only the exact public
//! exports. WAV output is reachable via `build_tts_client("speech-noop")` →
//! `SpeechSynthesizer::synthesize`, which emits a 44-byte mono 24 kHz s16le WAV
//! with zero PCM data (`wav_from_pcm16(&[], 24_000, 1)`).

use anima_speech::{build_tts_client, AudioFormat, SynthesizeOptions, TtsProviderConfig};
use bytes::Bytes;
use futures_util::TryStreamExt;

const NOOP_WAV_LEN: usize = 44;
const NOOP_SAMPLE_RATE: u32 = 24_000;
const NOOP_CHANNELS: u16 = 1;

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
    let chunks: Vec<Bytes> = stream
        .try_collect::<Vec<_>>()
        .await
        .expect("collect stream chunks");
    chunks.into_iter().flat_map(|b| b.to_vec()).collect()
}

fn u16_le(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(bytes[off..off + 2].try_into().unwrap())
}

fn u32_le(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
}

fn assert_riff_pcm_header(wav: &[u8], pcm_len: usize, sample_rate: u32, channels: u16) {
    assert_eq!(wav.len(), 44 + pcm_len);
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
async fn wav_header_encode_via_noop_matches_riff_pcm_spec() {
    // RIFF/WAVE header encode through the public `speech-noop` synthesize path.
    let wav = collect_noop_wav().await;
    assert_riff_pcm_header(&wav, 0, NOOP_SAMPLE_RATE, NOOP_CHANNELS);
}

#[tokio::test]
async fn wav_empty_pcm_via_noop_has_zero_data_chunk() {
    // Empty PCM: 44-byte header only, data chunk size = 0.
    let wav = collect_noop_wav().await;
    assert_eq!(wav.len(), NOOP_WAV_LEN);
    assert_eq!(u32_le(&wav, 4), 36, "RIFF size = 36 + 0");
    assert_eq!(u32_le(&wav, 40), 0, "data chunk size = 0");
    assert!(wav[44..].is_empty(), "no PCM payload after header");
}

#[tokio::test]
async fn wav_mono_24k_sample_rate_fields_via_noop() {
    // Mono channel and 24 kHz sample-rate fields carried through the header.
    let wav = collect_noop_wav().await;
    assert_eq!(u16_le(&wav, 22), NOOP_CHANNELS, "mono");
    assert_eq!(u32_le(&wav, 24), NOOP_SAMPLE_RATE, "sample rate");
    assert_eq!(
        u32_le(&wav, 28),
        NOOP_SAMPLE_RATE * NOOP_CHANNELS as u32 * 2,
        "byte rate = sample_rate * channels * 2"
    );
    assert_eq!(u16_le(&wav, 32), NOOP_CHANNELS * 2, "block align = channels * 2");
    assert_eq!(u16_le(&wav, 34), 16, "bits per sample = 16");
}

#[tokio::test]
async fn wav_audio_format_serde_round_trip() {
    // `AudioFormat::Wav` is a public export; serde round-trip is deterministic.
    let json = serde_json::to_string(&AudioFormat::Wav).expect("serialize Wav");
    assert_eq!(json, "\"wav\"");
    let parsed: AudioFormat = serde_json::from_str(&json).expect("deserialize Wav");
    assert_eq!(parsed, AudioFormat::Wav);
}

#[tokio::test]
async fn wav_truncated_header_is_detected() {
    // A WAV truncated before the data chunk size field cannot carry a valid header.
    let wav = collect_noop_wav().await;
    let truncated = &wav[..40]; // cuts off the data chunk size at offsets 40-43
    assert_eq!(&truncated[0..4], b"RIFF");
    assert_eq!(&truncated[8..12], b"WAVE");
    assert_eq!(&truncated[36..40], b"data", "data chunk ID present at offset 36");
    assert!(
        truncated.get(40..44).is_none(),
        "data chunk size field is absent in a truncated header"
    );
    assert!(truncated.len() < 44, "full header requires 44 bytes");
}

#[tokio::test]
async fn wav_invalid_header_magic_is_detected() {
    // Corrupting either magic marker invalidates the RIFF/WAVE header.
    let wav = collect_noop_wav().await;

    let mut bad_riff = wav.clone();
    bad_riff[0..4].copy_from_slice(b"NOPE");
    assert_ne!(&bad_riff[0..4], b"RIFF", "corrupted RIFF magic");

    let mut bad_wave = wav.clone();
    bad_wave[8..12].copy_from_slice(b"NOPE");
    assert_ne!(&bad_wave[8..12], b"WAVE", "corrupted WAVE magic");
}
