// SPDX-License-Identifier: MIT

use anima_runtime::device::{playback_clock, InputProcessor, OutputProcessor};
use anima_runtime::voice::{Pcm, VoiceError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn pcm(samples: &[f32], rate: u32, channels: u16) -> Pcm {
    Pcm {
        samples: samples.to_vec(),
        rate,
        channels,
    }
}

fn near(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert!(
            (actual - expected).abs() < 0.00001,
            "{actual} != {expected}"
        );
    }
}

#[test]
fn stereo_output_resamples_at_the_hardware_rate_without_reordering_callbacks() {
    let mut output = OutputProcessor::new(
        pcm(&[0.25, -0.75, 0.5, -0.5, 1.0, 0.0], 24_000, 2),
        48_000,
        2,
        1.0,
    )
    .unwrap();
    let cancel = AtomicBool::new(false);
    let mut first = [0.0_f32; 4];
    let first_progress = output.render(&mut first, &cancel);
    near(&first, &[0.25, -0.75, 0.375, -0.625]);
    assert_eq!(first_progress.frames, 2);
    assert!(!first_progress.finished);
    let mut rest = [9.0_f32; 10];
    let last = output.render(&mut rest, &cancel);
    near(
        &rest,
        &[0.5, -0.5, 0.75, -0.25, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0],
    );
    assert_eq!(last.frames, 4);
    assert!(last.finished);
}

#[test]
fn standard_pcm_formats_drive_output_content_instead_of_being_unused_metadata() {
    for (rate, channels) in [(16_000, 1), (44_100, 2), (48_000, 1), (48_000, 2)] {
        let samples = if channels == 1 {
            vec![0.25, -0.5]
        } else {
            vec![0.25, -0.5, 0.75, -1.0]
        };
        let mut processor =
            OutputProcessor::new(pcm(&samples, rate, channels), rate, channels, 1.0).unwrap();
        let mut rendered = vec![9.0_f32; samples.len()];
        let played = processor.render(&mut rendered, &AtomicBool::new(false));
        near(&rendered, &samples);
        assert_eq!(played.frames, 2);
        assert!(played.finished);
    }
}

#[test]
fn output_integer_conversion_clips_rounds_and_applies_volume_before_the_meter() {
    let cancel = AtomicBool::new(false);
    let mut clipped = OutputProcessor::new(
        pcm(&[2.0, -2.0, 0.5, -0.5, 1.0, 0.49999], 16_000, 1),
        16_000,
        1,
        1.0,
    )
    .unwrap();
    let mut integers = [0_i16; 6];
    clipped.render(&mut integers, &cancel);
    assert_eq!(integers, [32767, -32768, 16384, -16384, 32767, 16384]);

    let mut quiet = OutputProcessor::new(pcm(&[1.0, -1.0], 48_000, 1), 48_000, 1, 0.25).unwrap();
    let mut integers = [0_i16; 2];
    let played = quiet.render(&mut integers, &cancel);
    assert_eq!(integers, [8192, -8192]);
    assert!((played.level - 0.25).abs() < 0.00001);

    let mut unsigned =
        OutputProcessor::new(pcm(&[-1.0, 0.0, 1.0], 48_000, 1), 48_000, 1, 1.0).unwrap();
    let mut bytes = [0_u8; 4];
    unsigned.render(&mut bytes, &cancel);
    assert_eq!(bytes, [0, 128, 255, 128]);
}

#[test]
fn output_maps_channels_and_downsamples_all_source_frames_not_just_channel_zero() {
    let cancel = AtomicBool::new(false);
    let mut mono = OutputProcessor::new(pcm(&[0.25, -0.5], 16_000, 1), 16_000, 2, 1.0).unwrap();
    let mut stereo = [0.0_f32; 4];
    mono.render(&mut stereo, &cancel);
    near(&stereo, &[0.25, 0.25, -0.5, -0.5]);

    let mut stereo = OutputProcessor::new(
        pcm(
            &[
                0.0, 1.0, 0.5, 1.0, 1.0, 1.0, -1.0, 0.0, -1.0, -0.5, -1.0, -1.0,
            ],
            48_000,
            2,
        ),
        16_000,
        1,
        1.0,
    )
    .unwrap();
    let mut mono = [0.0_f32; 2];
    stereo.render(&mut mono, &cancel);
    near(&mono, &[0.75, -0.75]);
}

#[test]
fn a_closed_recipient_cancels_capture_before_device_access() {
    use futures_util::FutureExt;
    use std::sync::Arc;

    let (sender, receiver) = tokio::sync::mpsc::channel(1);
    drop(receiver);
    // No executor: a withdrawn request must finish before scheduling any CPAL work.
    let result = anima_runtime::device::capture("unused", Arc::new(AtomicBool::new(false)), sender)
        .now_or_never();
    assert!(matches!(result, Some(Err(VoiceError::Cancelled))));
}

#[test]
fn capture_mixes_stereo_and_resamples_across_split_frames_without_losing_samples() {
    let mut capture = InputProcessor::new(48_000, 2).unwrap();
    let mut recorded = Vec::new();
    capture
        .process(&[0.0_f32, 1.0, 0.5], |sample| {
            recorded.push(sample);
            true
        })
        .unwrap();
    assert!(recorded.is_empty());
    capture
        .process(
            &[1.0_f32, 1.0, 1.0, -1.0, 0.0, -1.0, -0.5, -1.0, -1.0],
            |sample| {
                recorded.push(sample);
                true
            },
        )
        .unwrap();
    assert_eq!(recorded, [24576, -24576]);
}

#[test]
fn capture_fractional_rate_keeps_phase_across_callbacks_and_constant_content() {
    let input: Vec<f32> = (0..882)
        .map(|frame| if frame < 441 { 0.5 } else { -0.25 })
        .collect();
    let mut whole = InputProcessor::new(44_100, 1).unwrap();
    let mut expected = Vec::new();
    whole
        .process(&input, |sample| {
            expected.push(sample);
            true
        })
        .unwrap();
    assert_eq!(expected, [vec![16384; 160], vec![-8192; 160]].concat());

    let mut split = InputProcessor::new(44_100, 1).unwrap();
    let mut received = Vec::new();
    for chunk in input.chunks(37) {
        split
            .process(chunk, |sample| {
                received.push(sample);
                true
            })
            .unwrap();
    }
    assert_eq!(received, expected);
}

#[test]
fn capture_preserves_native_pcm16_and_upsamples_signed_content() {
    let mut capture = InputProcessor::new(16_000, 1).unwrap();
    let mut received = Vec::new();
    capture
        .process(&[1_i16, 2, -32768, 32767], |sample| {
            received.push(sample);
            true
        })
        .unwrap();
    assert_eq!(received, [1, 2, -32768, 32767]);

    let mut capture = InputProcessor::new(8_000, 1).unwrap();
    let mut received = Vec::new();
    capture
        .process(&[0.25_f32, -0.5], |sample| {
            received.push(sample);
            true
        })
        .unwrap();
    assert_eq!(received, [8192, 8192, -16384, -16384]);
}

#[test]
fn capture_backpressure_and_nonfinite_audio_fail_instead_of_dropping_audio_silently() {
    let mut capture = InputProcessor::new(16_000, 1).unwrap();
    let mut received = Vec::new();
    let result = capture.process(&[1_i16, 2, 3, 4], |sample| {
        if received.len() == 2 {
            return false;
        }
        received.push(sample);
        true
    });
    assert!(matches!(result, Err(VoiceError::Failed)));
    assert_eq!(received, [1, 2]);
    let mut capture = InputProcessor::new(16_000, 1).unwrap();
    let mut received = Vec::new();
    let result = capture.process(&[f32::NAN], |sample| {
        received.push(sample);
        true
    });
    assert!(matches!(result, Err(VoiceError::InvalidAudio)));
    assert!(received.is_empty());
}

#[test]
fn playback_levels_wait_for_the_actual_playback_clock_and_reset_at_the_last_frame() {
    let mut output =
        OutputProcessor::new(pcm(&[1.0, -1.0, 0.0, 0.0], 1_000, 1), 1_000, 1, 1.0).unwrap();
    let mut samples = [0.0_f32; 8];
    let progress = output.render(&mut samples, &AtomicBool::new(false));
    let (mut clock, mut levels) = playback_clock();
    clock
        .record(
            Duration::from_millis(50),
            Duration::from_millis(30),
            progress,
            1_000,
        )
        .unwrap();
    assert_eq!(levels.next_level(Duration::from_millis(79)), None);
    let level = levels.next_level(Duration::from_millis(80)).unwrap();
    assert!((level - 0.5_f32.sqrt()).abs() < 0.00001);
    assert!(!levels.finished(Duration::from_millis(83)));
    assert_eq!(levels.next_level(Duration::from_millis(83)), None);
    assert_eq!(levels.next_level(Duration::from_millis(84)), Some(0.0));
    assert!(levels.finished(Duration::from_millis(84)));
    assert_eq!(levels.next_level(Duration::from_secs(1)), None);
}

#[test]
fn playback_clock_is_bounded_and_rejects_backwards_device_timing() {
    let mut processor = OutputProcessor::new(pcm(&[0.5; 300], 1_000, 1), 1_000, 1, 1.0).unwrap();
    let cancel = AtomicBool::new(false);
    let (mut clock, _) = playback_clock();
    let mut sample = [0.0_f32; 1];
    let mut accepted = 0;
    while accepted < 300 {
        let progress = processor.render(&mut sample, &cancel);
        match clock.record(
            Duration::from_millis(accepted),
            Duration::ZERO,
            progress,
            1_000,
        ) {
            Ok(()) => accepted += 1,
            Err(VoiceError::Failed) => break,
            other => panic!("unexpected schedule outcome: {other:?}"),
        }
    }
    assert!(accepted < 300);
    let (mut clock, _) = playback_clock();
    let mut processor = OutputProcessor::new(pcm(&[0.25; 3], 1_000, 1), 1_000, 1, 1.0).unwrap();
    let first = processor.render(&mut sample, &cancel);
    clock
        .record(Duration::from_millis(20), Duration::ZERO, first, 1_000)
        .unwrap();
    let next = processor.render(&mut sample, &cancel);
    assert!(matches!(
        clock.record(Duration::from_millis(19), Duration::ZERO, next, 1_000),
        Err(VoiceError::Failed)
    ));
}

#[test]
fn interruption_silences_the_active_callback_and_never_replays_its_pending_tail() {
    let cancel = AtomicBool::new(false);
    let mut output =
        OutputProcessor::new(pcm(&[0.5, 0.75, 1.0], 16_000, 1), 16_000, 1, 1.0).unwrap();
    let mut first = [0.0_f32; 1];
    output.render(&mut first, &cancel);
    near(&first, &[0.5]);
    cancel.store(true, Ordering::Release);
    let mut tail = [9.0_f32; 4];
    let stopped = output.render(&mut tail, &cancel);
    assert_eq!(tail, [0.0; 4]);
    assert_eq!(stopped.frames, 0);
    assert!(stopped.finished);

    let fresh_cancel = AtomicBool::new(false);
    let mut old = [9.0_f32; 1];
    output.render(&mut old, &fresh_cancel);
    assert_eq!(old, [0.0]);
    let mut fresh = OutputProcessor::new(pcm(&[-0.25], 16_000, 1), 16_000, 1, 1.0).unwrap();
    fresh.render(&mut old, &fresh_cancel);
    near(&old, &[-0.25]);
}

#[test]
fn invalid_audio_and_format_are_rejected_before_a_device_can_be_opened() {
    for invalid in [
        pcm(&[], 24_000, 1),
        pcm(&[], 8_000, 1),
        pcm(&[0.5], 0, 1),
        pcm(&[0.5], 24_000, 0),
        pcm(&[0.5], 24_000, 2),
        pcm(&[f32::INFINITY], 24_000, 1),
    ] {
        assert!(matches!(
            OutputProcessor::new(invalid, 48_000, 2, 1.0),
            Err(VoiceError::InvalidAudio)
        ));
    }
    assert!(matches!(
        InputProcessor::new(0, 1),
        Err(VoiceError::InvalidAudio)
    ));
    assert!(matches!(
        OutputProcessor::new(pcm(&[0.5], 24_000, 1), 0, 1, 1.0),
        Err(VoiceError::InvalidAudio)
    ));
    assert!(matches!(
        OutputProcessor::new(pcm(&[0.5], 24_000, 1), 48_000, 1, f32::NAN),
        Err(VoiceError::InvalidAudio)
    ));
}
