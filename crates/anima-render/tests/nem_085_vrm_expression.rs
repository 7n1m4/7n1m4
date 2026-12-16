// SPDX-License-Identifier: MIT
//! Deterministic integration tests for edge cases of
//! `anima_render::vrm::expression::ExpressionEngine`.
//!
//! Covers preset mapping, intensity clamping, NaN/Inf handling, unknown
//! expression tag handling, and reset to neutral.

use anima_render::vrm::expression::ExpressionEngine;

type EmotionMap = anima_render::vrm::expression::EmotionMap;

fn test_emotions() -> EmotionMap {
    let mut emotions = EmotionMap::new();
    emotions.insert(
        "happy".into(),
        [("happy".to_string(), 0.8), ("mouth_smile".to_string(), 0.7)]
            .into_iter()
            .collect(),
    );
    emotions.insert(
        "angry".into(),
        [("angry".to_string(), 0.9)].into_iter().collect(),
    );
    emotions
}

/// Tick long enough to drive any transition to completion (default duration
/// is 500 ms; 2000 steps of 1 ms = 2 s, well beyond any transition used).
fn run_to_completion(e: &mut ExpressionEngine) {
    for _ in 0..2000 {
        e.tick(0.001);
    }
}

#[test]
fn preset_maps_to_weight_times_intensity() {
    let mut e = ExpressionEngine::new(test_emotions());
    e.set_emotion("happy", 1.0, Some(100));
    run_to_completion(&mut e);
    assert!((e.weight("happy") - 0.8).abs() < 1e-6);
    assert!((e.weight("mouth_smile") - 0.7).abs() < 1e-6);
    assert_eq!(e.weight("angry"), 0.0);
}

#[test]
fn intensity_above_one_clamps_to_unity() {
    let mut e = ExpressionEngine::new(test_emotions());
    e.set_emotion("happy", 2.0, Some(100));
    run_to_completion(&mut e);
    assert!((e.weight("happy") - 0.8).abs() < 1e-6);
    assert!((e.weight("mouth_smile") - 0.7).abs() < 1e-6);
}

#[test]
fn negative_intensity_clamps_to_zero() {
    let mut e = ExpressionEngine::new(test_emotions());
    e.set_emotion("happy", -1.0, Some(100));
    run_to_completion(&mut e);
    assert_eq!(e.weight("happy"), 0.0);
    assert_eq!(e.weight("mouth_smile"), 0.0);
}

#[test]
fn infinite_and_nan_intensity() {
    // +Infinity clamps to 1.0.
    let mut e_inf = ExpressionEngine::new(test_emotions());
    e_inf.set_emotion("happy", f32::INFINITY, Some(100));
    run_to_completion(&mut e_inf);
    assert!((e_inf.weight("happy") - 0.8).abs() < 1e-6);

    // -Infinity clamps to 0.0.
    let mut e_neg_inf = ExpressionEngine::new(test_emotions());
    e_neg_inf.set_emotion("happy", f32::NEG_INFINITY, Some(100));
    run_to_completion(&mut e_neg_inf);
    assert_eq!(e_neg_inf.weight("happy"), 0.0);

    // NaN intensity yields NaN weights (clamp passes NaN through).
    let mut e_nan = ExpressionEngine::new(test_emotions());
    e_nan.set_emotion("happy", f32::NAN, Some(100));
    run_to_completion(&mut e_nan);
    assert!(e_nan.weight("happy").is_nan());
}

#[test]
fn unknown_emotion_tag_clears_managed_preserves_external() {
    let mut e = ExpressionEngine::new(test_emotions());
    e.apply_external("blink", 0.5);
    e.set_emotion("happy", 1.0, Some(100));
    run_to_completion(&mut e);
    assert!((e.weight("happy") - 0.8).abs() < 1e-6);
    assert_eq!(e.weight("blink"), 0.5);

    // Unknown tag takes the clear_managed path.
    e.set_emotion("does_not_exist", 1.0, None);
    run_to_completion(&mut e);
    assert_eq!(e.weight("happy"), 0.0);
    assert_eq!(e.weight("mouth_smile"), 0.0);
    assert_eq!(e.weight("blink"), 0.5);
}

#[test]
fn clear_managed_resets_all_managed_to_neutral() {
    let mut e = ExpressionEngine::new(test_emotions());
    e.set_emotion("happy", 1.0, Some(100));
    run_to_completion(&mut e);
    assert!((e.weight("happy") - 0.8).abs() < 1e-6);

    e.clear_managed();
    run_to_completion(&mut e);
    assert_eq!(e.weight("happy"), 0.0);
    assert_eq!(e.weight("mouth_smile"), 0.0);
}
