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

use anima_speech::{KokoroConfig, KokoroSynthesizer, SpeechSynthesizer, SynthesizeOptions};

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
    let err = KokoroSynthesizer::with_config(kokoro_config(dir.path(), "af_heart")).unwrap_err();
    let display = err.to_string();
    let debug = format!("{err:?}");
    assert!(
        display.contains("not found") || display.contains("auto-download disabled"),
        "expected missing-model error, got {display:?}"
    );
    assert!(
        debug.starts_with("Provider("),
        "Debug must name the Provider variant, got: {debug}"
    );
    assert!(!display.is_empty());
}

#[tokio::test]
async fn kokoro_async_missing_model_loud_failure() {
    let dir = tempfile::tempdir().expect("tempdir");
    let err = KokoroSynthesizer::with_config_async(kokoro_config(dir.path(), "af_heart"))
        .await
        .unwrap_err();
    let display = err.to_string();
    let debug = format!("{err:?}");
    assert!(
        display.contains("not found") || display.contains("auto-download disabled"),
        "expected missing-model error, got {display:?}"
    );
    assert!(
        debug.starts_with("Provider("),
        "Debug must name the Provider variant, got: {debug}"
    );
    assert!(!display.is_empty());
}

#[tokio::test]
async fn kokoro_dummy_model_degraded_mode() {
    let dir = tempfile::tempdir().expect("tempdir");
    let model_path = kokoro_config(dir.path(), "af_heart").model_path;
    std::fs::write(&model_path, b"dummy").expect("write dummy model");
    let synth = KokoroSynthesizer::with_config(kokoro_config(dir.path(), "af_heart"))
        .expect("builds with dummy model present");
    assert!(
        synth.is_degraded(),
        "expected degraded mode without espeak-ng"
    );
    assert!(
        synth.degraded_reason().is_some(),
        "degraded mode must surface a reason to callers"
    );
    let debug = format!("{synth:?}");
    assert!(debug.contains("kokoro-v1.0.onnx"), "{debug}");
    assert!(debug.contains("af_heart"), "{debug}");
    // Diagnostics keep the model identity but never the cache directory.
    let dir_text = dir.path().display().to_string();
    assert!(!debug.contains(&dir_text), "path leaked: {debug}");
    // Degraded mode must not hand back fake PCM: a dummy model plus a missing
    // voice embedding fails loudly instead of yielding audio.
    let err = synth
        .synthesize("hello", "af_heart", &Default::default())
        .await
        .err()
        .expect("dummy model must not produce audio");
    assert!(
        err.to_string().contains("af_heart.bin"),
        "expected missing voice embedding, got {err}"
    );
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

#[tokio::test]
async fn kokoro_config_voice_and_speed_bounds() {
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

    // Voice validation is deferred to synthesize: invalid ids are rejected
    // before any model work, valid ids proceed to the voice lookup.
    let dir = tempfile::tempdir().expect("tempdir");
    let model_path = kokoro_config(dir.path(), "af_heart").model_path;
    std::fs::write(&model_path, b"dummy").expect("write dummy model");
    let synth = KokoroSynthesizer::with_config(kokoro_config(dir.path(), "af_heart"))
        .expect("builds with dummy model present");
    for bad in ["AM_MICHAEL", "a b", "../bad"] {
        let err = synth
            .synthesize("hello", bad, &Default::default())
            .await
            .err()
            .expect("invalid voice must be rejected");
        assert!(
            err.to_string().contains("invalid voice id"),
            "expected invalid voice error for {bad:?}, got {err}"
        );
    }
    // Boundary speeds are clamped rather than rejected: synthesis proceeds to
    // the same voice-embedding lookup for every out-of-range speed.
    for speed in [0.0, 10.0, -3.0] {
        let opts = SynthesizeOptions {
            speed: Some(speed),
            ..Default::default()
        };
        let err = synth
            .synthesize("hello", "af_heart", &opts)
            .await
            .err()
            .expect("missing voice embedding must fail");
        assert!(
            err.to_string().contains("af_heart.bin"),
            "expected voice lookup after clamping speed {speed}, got {err}"
        );
    }
}

#[test]
fn kokoro_debug_representation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cfg = kokoro_config(dir.path(), "af_heart");
    let debug = format!("{cfg:?}");
    assert!(debug.contains("af_heart"), "{debug}");
    assert!(debug.contains("kokoro-v1.0.onnx"), "{debug}");

    // The synthesizer's diagnostics keep the model identity and voice but
    // never expose the cache directory.
    let model_path = cfg.model_path.clone();
    std::fs::write(&model_path, b"dummy").expect("write dummy model");
    let synth = KokoroSynthesizer::with_config(kokoro_config(dir.path(), "af_heart"))
        .expect("builds with dummy model present");
    let synth_debug = format!("{synth:?}");
    assert!(synth_debug.contains("KokoroSynthesizer"), "{synth_debug}");
    assert!(synth_debug.contains("kokoro-v1.0.onnx"), "{synth_debug}");
    assert!(synth_debug.contains("af_heart"), "{synth_debug}");
    assert!(
        !synth_debug.contains(&dir.path().display().to_string()),
        "diagnostics leaked the cache directory: {synth_debug}"
    );
}
