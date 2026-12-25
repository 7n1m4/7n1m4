// SPDX-License-Identifier: MIT

use anima_runtime::device::{OutputProcessor, PlaybackClock};
use anima_runtime::engines::decode_audio;
use anima_runtime::voice::{
    apply_ust, IntentOptions, Meter, Pcm, ReplacementKind, ReplacementRule, SpeechInput,
    SpeechPriority, TtsChunker, UstOptions, Voice, VoiceBackend, VoiceError, VoiceSettings,
};
use async_trait::async_trait;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

fn pcm(samples: &[f32], rate: u32, channels: u16) -> Pcm {
    Pcm {
        samples: samples.to_vec(),
        rate,
        channels,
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

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8 + data.len() + data.len() % 2);
    bytes.extend_from_slice(id);
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(data);
    if data.len() % 2 != 0 {
        bytes.push(0);
    }
    bytes
}

fn riff(body: &[u8]) -> Vec<u8> {
    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
    bytes.extend_from_slice(body);
    bytes
}

fn fmt_chunk(format: u16, bits: u16, rate: u32, channels: u16) -> Vec<u8> {
    let align = channels * bits / 8;
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&format.to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&rate.to_le_bytes());
    fmt.extend_from_slice(&(rate * u32::from(align)).to_le_bytes());
    fmt.extend_from_slice(&align.to_le_bytes());
    fmt.extend_from_slice(&bits.to_le_bytes());
    chunk(b"fmt ", &fmt)
}

fn wave(format: u16, bits: u16, rate: u32, channels: u16, data: &[u8]) -> Vec<u8> {
    let mut body = b"WAVE".to_vec();
    body.extend_from_slice(&fmt_chunk(format, bits, rate, channels));
    body.extend_from_slice(&chunk(b"data", data));
    riff(&body)
}

fn s16(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn declared(id: &[u8; 4], data: &[u8], declared: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8 + data.len());
    bytes.extend_from_slice(id);
    bytes.extend_from_slice(&declared.to_le_bytes());
    bytes.extend_from_slice(data);
    bytes
}

#[tokio::test]
async fn blocked_speech_items_serialize_and_start_strictly_in_order() {
    enum Step {
        Play(f32, oneshot::Sender<Result<(), VoiceError>>),
    }
    struct Serial {
        calls: mpsc::UnboundedSender<Step>,
    }
    #[async_trait]
    impl VoiceBackend for Serial {
        async fn settings(&self) -> Result<VoiceSettings, VoiceError> {
            Ok(VoiceSettings::default())
        }
        async fn synthesize(&self, _text: &str) -> Result<Pcm, VoiceError> {
            Err(VoiceError::Unavailable)
        }
        async fn play(
            &self,
            pcm: Pcm,
            _settings: &VoiceSettings,
            _cancel: Arc<AtomicBool>,
            _meter: Meter,
        ) -> Result<(), VoiceError> {
            let (done, result) = oneshot::channel();
            self.calls.send(Step::Play(pcm.samples[0], done)).unwrap();
            result.await.unwrap_or(Err(VoiceError::Failed))
        }
        fn event(&self, _event: anima_runtime::voice::VoiceEvent) {}
    }

    let voice = Voice::default();
    let (calls, mut steps) = mpsc::unbounded_channel();
    let backend: Arc<dyn VoiceBackend> = Arc::new(Serial { calls });

    let mut intents = Vec::new();
    for (id, value) in [("a", 0.1_f32), ("b", 0.2), ("c", 0.3)] {
        intents.push(
            voice
                .enqueue(
                    Arc::clone(&backend),
                    SpeechInput::Pcm(pcm(&[value, -value], 16_000, 1)),
                    IntentOptions {
                        id: Some(id.into()),
                        priority: SpeechPriority::Normal,
                        ..IntentOptions::default()
                    },
                )
                .unwrap(),
        );
    }

    async fn next(steps: &mut mpsc::UnboundedReceiver<Step>) -> Step {
        tokio::time::timeout(std::time::Duration::from_secs(2), steps.recv())
            .await
            .unwrap()
            .unwrap()
    }

    let Step::Play(first, done) = next(&mut steps).await;
    assert_eq!(first, 0.1);
    // While the first item is blocked, nothing else may start.
    tokio::task::yield_now().await;
    assert!(steps.try_recv().is_err());
    done.send(Ok(())).unwrap();

    let Step::Play(second, done) = next(&mut steps).await;
    assert_eq!(second, 0.2);
    tokio::task::yield_now().await;
    assert!(steps.try_recv().is_err());
    done.send(Ok(())).unwrap();

    let Step::Play(third, done) = next(&mut steps).await;
    assert_eq!(third, 0.3);
    done.send(Ok(())).unwrap();
    tokio::task::yield_now().await;

    assert!(steps.try_recv().is_err());
    for intent in intents {
        assert!(!intent.wait().await.unwrap().aborted);
    }
    assert_eq!(voice.pending(), 0);
    assert!(!voice.is_playing());
}

#[test]
fn tts_chunker_splits_on_terminal_punctuation_when_fed_character_by_character() {
    let mut chunker = TtsChunker::default();
    let mut chunks = Vec::new();
    for ch in "Hello world. How are you? I am doing fine!".chars() {
        chunks.extend(chunker.push(&ch.to_string()));
    }
    assert_eq!(chunks, ["Hello world.", "How are you?", "I am doing fine!"]);
    assert!(chunker.flush().is_empty());
}

#[test]
fn tts_chunker_cjk_sentence_punctuation_emits_long_chunk_and_flushes_short_tail() {
    let mut chunker = TtsChunker::default();
    assert_eq!(
        chunker.push("こんにちはこんにちはこんにちは。今日は！"),
        ["こんにちはこんにちはこんにちは。"]
    );
    assert_eq!(chunker.flush(), ["今日は！"]);
}

#[test]
fn tts_chunker_flush_emits_remaining_unpunctuated_text() {
    let mut chunker = TtsChunker::default();
    assert!(chunker.push("Hello").is_empty());
    assert_eq!(chunker.flush(), ["Hello"]);
}

#[test]
fn custom_empty_text_stays_empty_with_default_and_active_rules() {
    assert_eq!(apply_ust("", None), "");
    assert_eq!(apply_ust("", Some(&UstOptions::default())), "");
    let options = UstOptions {
        custom_replacements: vec![rule(ReplacementKind::Text, "a", "b")],
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("", Some(&options)), "");
}

#[test]
fn literal_replacements_substitute_in_rule_order_preserving_other_text() {
    let options = UstOptions {
        custom_replacements: vec![
            rule(ReplacementKind::Text, "quick", "slow"),
            rule(ReplacementKind::Text, "fox", "dog"),
        ],
        ..UstOptions::default()
    };
    assert_eq!(
        apply_ust("the quick fox jumps", Some(&options)),
        "the slow dog jumps"
    );
}

#[test]
fn regex_global_rule_applies_captures_to_both_matches() {
    let options = UstOptions {
        custom_replacements: vec![rule(ReplacementKind::Regex, r"/cat(s)?/g", "dog$1")],
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("cat and cats", Some(&options)), "dog and dogs");
}

#[test]
fn disabled_transform_skips_configured_replacements() {
    let options = UstOptions {
        enabled: false,
        custom_replacements: vec![rule(ReplacementKind::Text, "quick", "slow")],
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("the quick fox", Some(&options)), "the quick fox");
    assert_eq!(
        apply_ust("the quick fox", Some(&UstOptions::default())),
        "the quick fox"
    );
}

#[test]
fn invalid_regex_rule_is_skipped_and_later_rules_still_apply() {
    let options = UstOptions {
        custom_replacements: vec![
            rule(ReplacementKind::Regex, "(", "X"),
            rule(ReplacementKind::Text, "a", "b"),
        ],
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("aa", Some(&options)), "bb");
    let only_bad = UstOptions {
        custom_replacements: vec![rule(ReplacementKind::Regex, "(", "X")],
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("aa", Some(&only_bad)), "aa");
}

#[test]
fn multiple_chained_rules_run_sequentially_in_declared_order() {
    let options = UstOptions {
        custom_replacements: vec![
            rule(ReplacementKind::Text, "x", "y"),
            rule(ReplacementKind::Text, "y", "z"),
            rule(ReplacementKind::Text, "z", "w"),
        ],
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("x", Some(&options)), "w");
    assert_eq!(apply_ust("xyz", Some(&options)), "www");
}

#[test]
fn output_silence_reports_finite_zero_level() {
    let mut output = OutputProcessor::new(pcm(&[0.0; 6], 1_000, 1), 1_000, 1, 1.0).unwrap();
    let mut rendered = [9.0_f32; 6];
    let progress = output.render(&mut rendered, &AtomicBool::new(false));
    assert_eq!(progress.frames, 6);
    assert!(progress.level.is_finite());
    assert_eq!(progress.level, 0.0);
    assert_eq!(rendered, [0.0; 6]);
}

#[test]
fn output_rms_clamps_full_scale_and_ignores_sample_sign() {
    let mut full = OutputProcessor::new(pcm(&[1.0, -1.0], 1_000, 1), 1_000, 1, 1.0).unwrap();
    let mut rendered = [0.0_f32; 2];
    let progress = full.render(&mut rendered, &AtomicBool::new(false));
    assert_eq!(round_trip(&rendered), [1.0, -1.0]);
    assert_eq!(progress.level, 1.0);
    assert!(progress.level.is_finite());
    assert!((0.0..=1.0).contains(&progress.level));

    let value = 1.0 / std::f32::consts::SQRT_2;
    let mut mixed = OutputProcessor::new(pcm(&[value, -value], 1_000, 1), 1_000, 1, 1.0).unwrap();
    let mut rendered = [0.0_f32; 2];
    let progress = mixed.render(&mut rendered, &AtomicBool::new(false));
    assert!(
        (progress.level - value).abs() < 1e-6,
        "mixed polarity must use RMS, got {}",
        progress.level
    );
    assert!(progress.level.is_finite());
    assert!((0.0..=1.0).contains(&progress.level));
}

fn round_trip(rendered: &[f32]) -> Vec<f32> {
    rendered.to_vec()
}

#[test]
fn output_final_partial_window_uses_real_frame_count_and_zero_fills_the_tail() {
    let mut output = OutputProcessor::new(pcm(&[0.5, 0.5, 0.5], 1_000, 1), 1_000, 1, 1.0).unwrap();
    let mut rendered = [9.0_f32; 8];
    let progress = output.render(&mut rendered, &AtomicBool::new(false));
    assert_eq!(progress.frames, 3);
    assert!((progress.level - 0.5).abs() < 1e-6);
    assert!(progress.finished);
    assert_eq!(rendered[3..], [0.0; 5]);
    let tail = output.render(&mut rendered, &AtomicBool::new(false));
    assert_eq!(tail.frames, 0);
    assert!(tail.finished);
}

#[test]
fn output_level_is_finite_and_within_unit_range_over_a_deterministic_sweep() {
    let mut state: u64 = 0x1234_5678;
    let mut samples = vec![1.0_f32, -1.0, 1.0, -1.0];
    for _ in 0..37 {
        state = (state.wrapping_mul(1_103_515_245).wrapping_add(12_345)) & 0x7fff_ffff;
        samples.push((state % 2_001) as f32 / 1_000.0 - 1.0);
    }
    let mut output = OutputProcessor::new(pcm(&samples, 1_000, 1), 1_000, 1, 1.0).unwrap();
    let mut rendered = [0.0_f32; 4];
    let cancel = AtomicBool::new(false);
    let mut first = true;
    let mut total_frames = 0;
    loop {
        let progress = output.render(&mut rendered, &cancel);
        if progress.frames == 0 {
            assert!(progress.finished);
            break;
        }
        assert!(progress.level.is_finite());
        assert!((0.0..=1.0).contains(&progress.level));
        if first {
            assert!((progress.level - 1.0).abs() < 1e-6);
            first = false;
        }
        total_frames += progress.frames;
    }
    assert_eq!(total_frames, samples.len());
}

fn wave_16k_five_half_scale_samples() -> Pcm {
    let bytes = wave(1, 16, 100, 1, &s16(&[16_384; 5]));
    decode_audio(&bytes).unwrap()
}

#[test]
fn decoded_wave_samples_drive_typed_rate_channels_and_audio_level() {
    let decoded = wave_16k_five_half_scale_samples();
    assert_eq!(decoded.rate, 100);
    assert_eq!(decoded.channels, 1);
    assert_eq!(decoded.samples, vec![0.5; 5]);

    let mut output = OutputProcessor::new(decoded, 100, 1, 1.0).unwrap();
    let mut rendered = [0.0_f32; 5];
    let progress = output.render(&mut rendered, &AtomicBool::new(false));
    assert_eq!(progress.frames, 5);
    assert!(
        (progress.level - 0.5).abs() < 1e-6,
        "expected level 0.50, got {}",
        progress.level
    );
}

#[test]
fn malformed_wave_headers_and_formats_are_rejected() {
    let mut bad_riff = wave(1, 16, 16_000, 1, &s16(&[1]));
    bad_riff[..4].copy_from_slice(b"RIFX");
    let mut bad_wave = wave(1, 16, 16_000, 1, &s16(&[1]));
    bad_wave[8..12].copy_from_slice(b"WAVX");
    let mut truncated_fmt_body = b"WAVE".to_vec();
    truncated_fmt_body.extend_from_slice(&declared(b"fmt ", &[1, 2, 3, 4], 100));
    let mut truncated_data_body = b"WAVE".to_vec();
    truncated_data_body.extend_from_slice(&fmt_chunk(1, 16, 16_000, 1));
    truncated_data_body.extend_from_slice(&declared(b"data", &s16(&[1]), 100));
    let mut unknown_long_body = b"WAVE".to_vec();
    unknown_long_body.extend_from_slice(&declared(b"JUNK", &[1, 2], 50));
    unknown_long_body.extend_from_slice(&fmt_chunk(1, 16, 16_000, 1));
    unknown_long_body.extend_from_slice(&chunk(b"data", &s16(&[0])));
    let unsupported_adpcm = wave(2, 16, 16_000, 1, &s16(&[1, 2]));
    let unsupported_float_width = wave(3, 16, 16_000, 1, &s16(&[1, 2]));
    for (case, bytes) in [
        ("short_riff", b"RIF".to_vec()),
        ("foreign_riff_id", bad_riff),
        ("foreign_wave_id", bad_wave),
        ("truncated_fmt_body", riff(&truncated_fmt_body)),
        ("truncated_data_body", riff(&truncated_data_body)),
        ("unknown_long_chunk", riff(&unknown_long_body)),
        ("unsupported_adpcm", unsupported_adpcm),
        ("unsupported_float_width", unsupported_float_width),
    ] {
        assert!(
            matches!(decode_audio(&bytes), Err(VoiceError::InvalidAudio)),
            "malformed or unsupported WAVE input must be rejected: {case}"
        );
    }
}

#[test]
fn companded_alaw_wave_decodes_to_typed_pcm() {
    let bytes = wave(6, 8, 8_000, 2, &[0xD5, 0x00, 0xAA, 0x80]);
    let decoded = decode_audio(&bytes).unwrap();
    assert_eq!(decoded.rate, 8_000);
    assert_eq!(decoded.channels, 2);
    assert_eq!(
        decoded.samples,
        vec![
            8.0_f32 / 32_768.0,
            -5_504.0 / 32_768.0,
            32_256.0 / 32_768.0,
            5_504.0 / 32_768.0
        ]
    );
}

// Keep the unused import below meaningful: PlaybackClock is the typed producer
// for the playback-level stream consumed after rendering.
#[test]
fn playback_clock_accepts_typed_progress() {
    let mut output = OutputProcessor::new(pcm(&[0.5], 100, 1), 100, 1, 1.0).unwrap();
    let mut rendered = [0.0_f32; 1];
    let progress = output.render(&mut rendered, &AtomicBool::new(false));
    let (mut clock, mut levels): (PlaybackClock, _) = anima_runtime::device::playback_clock();
    clock
        .record(
            std::time::Duration::from_millis(10),
            std::time::Duration::ZERO,
            progress,
            100,
        )
        .unwrap();
    assert!(levels
        .next_level(std::time::Duration::from_millis(10))
        .is_some());
}
