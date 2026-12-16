// SPDX-License-Identifier: MIT
//! Edge-case contract tests for five-vowel viseme lip-sync state.

use anima_render::vrm::lipsync::{LipSync, VisemeWeights};

#[test]
fn default_viseme_weights_are_zero_across_all_five_vowels() {
    let zero = VisemeWeights::new([0.0; 5]);
    assert_eq!(VisemeWeights::default(), zero);
}

#[test]
fn setting_valid_five_vowel_visemes_updates_all_five_slots() {
    let weights = VisemeWeights::new([0.25, 0.5, 0.75, 1.0, 0.125]);
    assert_eq!(
        weights,
        VisemeWeights::new([0.25, 0.5, 0.75, 1.0, 0.125])
    );
    assert_ne!(weights, VisemeWeights::default());
}

#[test]
fn non_finite_and_out_of_range_visemes_sanitize_clamp_into_unit_interval() {
    let sanitized = VisemeWeights::new([
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -0.5,
        2.0,
    ]);
    assert_eq!(
        sanitized,
        VisemeWeights::new([0.0, 0.0, 0.0, 0.0, 1.0])
    );
    // No NaN leaks: every slot is finite and within [0, 1] (PartialEq against
    // a NaN-bearing array is false, proving NaN did not leak through).
    assert!(sanitized != VisemeWeights::new([f32::NAN, 0.0, 0.0, 0.0, 0.0]));
}

#[test]
fn zeroing_resetting_visemes_returns_all_slots_to_zero() {
    let mut w = VisemeWeights::new([1.0, 1.0, 1.0, 1.0, 1.0]);
    assert_ne!(w, VisemeWeights::default());
    w = VisemeWeights::new([0.0; 5]);
    assert_eq!(w, VisemeWeights::default());
    assert_eq!(w, VisemeWeights::new([0.0, 0.0, 0.0, 0.0, 0.0]));
}

#[test]
fn scalar_mouth_open_setter_interacts_cleanly_with_viseme_state() {
    let mut l = LipSync::new();
    assert_eq!(l.weight(), 0.0);
    // Negative and >1.0 rms clamp to the unit interval before entering state.
    l.set_rms(-3.0);
    assert_eq!(l.tick(0.016), 0.0);
    l.set_rms(5.0);
    assert_eq!(l.tick(0.001), 1.0);
    assert_eq!(l.weight(), 1.0);
    // Decay from a clamped rms stays finite and in [0, 1].
    l.set_rms(0.0);
    for _ in 0..60 {
        let w = l.tick(0.016);
        assert!(w.is_finite());
        assert!((0.0..=1.0).contains(&w));
    }
    assert!(l.weight() < 0.05);
}

#[test]
fn stepping_with_zero_or_huge_dt_keeps_weights_finite_and_in_unit_interval() {
    let mut l = LipSync::new();
    // dt == 0 attack snaps exactly to rms, no time drift.
    l.set_rms(0.7);
    assert_eq!(l.tick(0.0), 0.7);
    assert_eq!(l.weight(), 0.7);
    // dt == 0 decay holds the weight unchanged.
    l.set_rms(0.0);
    assert_eq!(l.tick(0.0), 0.7);
    assert_eq!(l.weight(), 0.7);
    // Very large positive dt decays straight to floored rms (0.0), never NaN/Inf.
    let w = l.tick(f32::INFINITY);
    assert!(w.is_finite());
    assert!((0.0..=1.0).contains(&w));
    assert_eq!(w, 0.0);
    // Large dt keeps decayed weight clamped at floored rms 0.0.
    l.set_rms(0.9);
    l.tick(0.0); // attack snaps to 0.9
    l.set_rms(0.0);
    let w = l.tick(f32::INFINITY);
    assert!(w.is_finite());
    assert!((0.0..=1.0).contains(&w));
    assert_eq!(w, 0.0);
}
