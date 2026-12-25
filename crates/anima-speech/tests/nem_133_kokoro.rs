// SPDX-License-Identifier: MIT

//! Deterministic integration tests for the public Kokoro TTS API.
//!
//! Exercises only the publicly re-exported surface: `KokoroConfig`,
//! `KokoroSynthesizer`, `SynthesizeOptions`. `SpeechError` and
//! `SpeechSynthesizer` are not publicly re-exported, so errors are asserted
//! through their `Display` representation. No real ONNX model file is
//! needed; dummy files stand in where a model path is required. No network,
//! no clock, no randomness.

#![cfg(feature = "kokoro")]

use anima_speech::{KokoroConfig, KokoroSynthesizer, SynthesizeOptions};

fn kokoro_config(dir: &std::path::Path, voice: &str) -> KokoroConfig {
    KokoroConfig {
        model_path: dir.join("kokoro-v1.0.onnx"),
        voices_dir: dir.join("voices"),
        voice: voice.to_string(),
        auto_download: false,
        espeak_path: None,
        download_timeout_secs: 0,
    }
}

#[test]
fn kokoro_missing_model_loud_failure_no_fake_pcm() {
    let dir = tempfile::tempdir().expect("tempdir");
    // No model file, auto-download disabled: construction must fail loudly.
    let err = KokoroSynthesizer::with_config(kokoro_config(dir.path(), "af_heart"))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("not found") || err.contains("auto-download disabled"),
        "expected missing-model error, got {err:?}"
    );
}

#[tokio::test]
async fn kokoro_async_missing_model_loud_failure() {
    let dir = tempfile::tempdir().expect("tempdir");
    let err = KokoroSynthesizer::with_config_async(kokoro_config(dir.path(), "af_heart"))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("not found") || err.contains("auto-download disabled"),
        "expected missing-model error, got {err:?}"
    );
}

#[test]
fn kokoro_dummy_model_degraded_mode() {
    let dir = tempfile::tempdir().expect("tempdir");
    let model_path = kokoro_config(dir.path(), "af_heart").model_path;
    std::fs::write(&model_path, b"dummy").expect("write dummy model");
    let synth = KokoroSynthesizer::with_config(kokoro_config(dir.path(), "af_heart"))
        .expect("builds with dummy model present");
    assert!(
        synth.is_degraded(),
        "expected degraded mode without espeak-ng"
    );
    let debug = format!("{synth:?}");
    assert!(debug.contains("kokoro-v1.0.onnx"), "{debug}");
    assert!(debug.contains("af_heart"), "{debug}");
}

#[tokio::test]
async fn kokoro_ensure_model_ok_when_model_exists() {
    let dir = tempfile::tempdir().expect("tempdir");
    let model_path = kokoro_config(dir.path(), "af_heart").model_path;
    std::fs::write(&model_path, b"dummy").expect("write dummy model");
    let synth = KokoroSynthesizer::with_config(kokoro_config(dir.path(), "af_heart"))
        .expect("builds with dummy model present");
    synth
        .ensure_model()
        .await
        .expect("ensure_model ok when model file exists");
}

#[test]
fn kokoro_config_voice_and_speed_bounds() {
    // KokoroConfig stores any voice string; validation is deferred to synthesize.
    for voice in ["af_heart", "af_bella", "", "AM_MICHAEL", "a_b_c", "x"] {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg = kokoro_config(dir.path(), voice);
        assert_eq!(cfg.voice, voice);
        assert!(!cfg.auto_download);
        assert_eq!(cfg.download_timeout_secs, 0);
    }

    // SynthesizeOptions stores any speed value; clamping is deferred to synthesize.
    for speed in [0.0, 0.5, 1.0, 2.0, 10.0, -3.0] {
        let opts = SynthesizeOptions {
            speed: Some(speed),
            ..Default::default()
        };
        assert_eq!(opts.speed, Some(speed));
    }

    let defaults = SynthesizeOptions::default();
    assert_eq!(defaults.speed, None);
}

#[test]
fn kokoro_debug_representation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cfg = kokoro_config(dir.path(), "af_heart");
    let debug = format!("{cfg:?}");
    assert!(debug.contains("af_heart"), "{debug}");
    assert!(debug.contains("kokoro-v1.0.onnx"), "{debug}");
}
