// SPDX-License-Identifier: MIT

//! Deterministic integration tests for the lip-sync RMS / viseme driver
//! feeding VRM expression weight blending and decay.
//!
//! These exercise the same composition the VRM engine performs each frame:
//! a scalar speech amplitude is pushed through [`LipSync`] (fast attack,
//! ~120 ms exponential decay, clamped to [0,1]) *or* five vowel viseme weights
//! are pushed through [`VisemeWeights`], and the resulting `aa` / five-vowel
//! weights are injected into an [`ExpressionEngine`] as *unmanaged* external
//! morphs via `apply_external`. Because unmanaged morphs are never managed by
//! an emotion transition, they must survive emotion switching, `clear_managed`,
//! and ease-in/out interpolation untouched — the "never zero unmanaged morphs"
//! invariant. Each test drives the pipeline over many frames at a fixed dt and
//! asserts exact, deterministic weights.

use std::collections::HashMap;

use anima_render::vrm::expression::{ease_in_out_cubic, EmotionMap, ExpressionEngine};
use anima_render::vrm::idle::IdleController;
use anima_render::vrm::lipsync::{LipSync, VisemeWeights};

/// The decay time constant baked into `LipSync::tick` (seconds).
const DECAY_TAU: f32 = 0.120;
const DT: f32 = 1.0 / 60.0;

fn make_emotions() -> EmotionMap {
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

/// Feed an rms amplitude into the driver, advance by `dt`, inject the result
/// into `expr` as the unmanaged `aa` morph, then tick the expression engine.
fn drive_and_merge(lip: &mut LipSync, expr: &mut ExpressionEngine, rms: f32, dt: f32) -> f32 {
    lip.set_rms(rms);
    let aa = lip.tick(dt);
    expr.apply_external("aa", aa);
    expr.tick(dt);
    aa
}

/// A held amplitude drives `weight()` straight to the clamped rms on the first
/// tick (attack snaps up), and stays pinned while the rms is held.
#[test]
fn lipsync_held_amplitude_snaps_to_rms_then_pins() {
    let mut lip = LipSync::new();
    lip.set_rms(0.6);
    let aa = lip.tick(0.0);
    assert_eq!(aa, 0.6);
    assert_eq!(lip.weight(), 0.6);
    // Attack branch keeps pinning at the rms for as long as it is held.
    for _ in 0..30 {
        assert_eq!(lip.tick(DT), 0.6);
    }
    assert_eq!(lip.weight(), 0.6);
}

/// Out-of-range and non-finite amplitudes are clamped into [0,1] before they
/// reach state, so the driver never leaks NaN/Inf and never exceeds the range.
#[test]
fn lipsync_rms_is_clamped_into_unit_interval() {
    let mut lip = LipSync::new();
    lip.set_rms(f32::NAN);
    assert_eq!(lip.tick(0.0), 0.0);
    lip.set_rms(f32::INFINITY);
    assert_eq!(lip.tick(0.0), 1.0);
    // NEG_INFINITY clamps the floor to 0.0; from a weight of 1.0 the decay step
    // at dt=0 holds the weight (it never exceeds the clamped floor, never NaN).
    lip.set_rms(f32::NEG_INFINITY);
    let w = lip.tick(0.0);
    assert!(w.is_finite() && (0.0..=1.0).contains(&w));
    assert_eq!(w, 1.0);
    lip.set_rms(2.5);
    assert_eq!(lip.tick(0.0), 1.0);
    lip.set_rms(-1.5);
    let w = lip.tick(0.0);
    assert!(w.is_finite() && (0.0..=1.0).contains(&w));
    assert_eq!(w, 1.0);
}

/// After an attack to peak, silence decays the weight one exponential-decay
/// step per frame: `w -= dt / 0.120`, floored at the (zero) rms.
#[test]
fn lipsync_decay_follows_one_step_per_frame() {
    let mut lip = LipSync::new();
    lip.set_rms(1.0);
    lip.tick(DT);
    assert_eq!(lip.weight(), 1.0);
    lip.set_rms(0.0);
    let first = lip.tick(DT);
    let expected = (1.0 - DT / DECAY_TAU).max(0.0);
    assert!(
        (first - expected).abs() < 1e-6,
        "first={first} expected={expected}"
    );
    // Each subsequent frame subtracts the same fixed step.
    let second = lip.tick(DT);
    let expected2 = (expected - DT / DECAY_TAU).max(0.0);
    assert!((second - expected2).abs() < 1e-6, "second={second}");
    assert!(
        second < first,
        "weight should decay monotonically toward zero"
    );
}

/// A sustained silence eventually drives the weight to (and holds at) zero.
#[test]
fn lipsync_silence_decays_to_zero_and_holds() {
    let mut lip = LipSync::new();
    lip.set_rms(1.0);
    lip.tick(DT);
    assert!(lip.weight() > 0.9);
    lip.set_rms(0.0);
    // Enough frames to exhaust the ~120 ms decay several times over.
    for _ in 0..60 {
        lip.tick(DT);
    }
    assert_eq!(lip.weight(), 0.0);
    assert_eq!(lip.tick(DT), 0.0);
    assert_eq!(lip.weight(), 0.0);
}

/// The scalar driver is deterministic: identical input sequences produce
/// identical per-frame weights across independent runs.
#[test]
fn lipsync_pipeline_is_deterministic() {
    let run = || {
        let mut lip = LipSync::new();
        let mut seq = Vec::with_capacity(120);
        for frame in 0..120 {
            let rms = if frame < 60 { 0.8 } else { 0.0 };
            lip.set_rms(rms);
            seq.push(lip.tick(DT));
        }
        seq
    };
    let a = run();
    let b = run();
    assert_eq!(a, b);
    assert_eq!(a.len(), 120);
    // First half pinned at the held rms, second half decaying to zero.
    assert_eq!(a[0], 0.8);
    assert!(a[59] >= a[60]);
    assert_eq!(a[119], 0.0);
}

/// The `aa` morph injected from the driver survives an emotion switch and is
/// never zeroed by the expression engine (unmanaged-morph invariant).
#[test]
fn aa_morph_survives_emotion_switch() {
    let mut lip = LipSync::new();
    let mut expr = ExpressionEngine::new(make_emotions());
    drive_and_merge(&mut lip, &mut expr, 0.6, DT);
    assert!((expr.weight("aa") - 0.6).abs() < 1e-6);

    expr.set_emotion("happy", 1.0, Some(200));
    for frame in 0..40 {
        expr.tick(DT);
        // Check before the held RMS can restore a clobbered `aa`.
        let aa = expr.weight("aa");
        assert!(
            (aa - 0.6).abs() < 1e-6,
            "frame {frame} before reinjection: aa={aa}"
        );
        drive_and_merge(&mut lip, &mut expr, 0.6, DT);
        let aa = expr.weight("aa");
        assert!(
            (aa - 0.6).abs() < 1e-6,
            "frame {frame} after driver tick: aa={aa}"
        );
    }
    assert!(
        (expr.weight("aa") - 0.6).abs() < 1e-6,
        "aa={}",
        expr.weight("aa")
    );
    // Managed presets reach their intensity-scaled targets alongside `aa`.
    assert!((expr.weight("happy") - 0.8).abs() < 1e-3);
    assert!((expr.weight("mouth_smile") - 0.7).abs() < 1e-3);
}

/// `clear_managed` fades managed presets to neutral but leaves the externally
/// injected `aa` morph untouched.
#[test]
fn aa_morph_survives_clear_managed() {
    let mut lip = LipSync::new();
    let mut expr = ExpressionEngine::new(make_emotions());
    expr.set_emotion("happy", 1.0, Some(200));
    for _ in 0..40 {
        expr.tick(DT);
    }
    drive_and_merge(&mut lip, &mut expr, 0.6, DT);
    assert!((expr.weight("aa") - 0.6).abs() < 1e-6);
    assert!((expr.weight("happy") - 0.8).abs() < 1e-3);

    expr.clear_managed();
    for _ in 0..40 {
        drive_and_merge(&mut lip, &mut expr, 0.6, DT);
    }
    // Managed preset faded to neutral; the unmanaged `aa` morph persists.
    assert!(
        expr.weight("happy").abs() < 1e-3,
        "happy={}",
        expr.weight("happy")
    );
    assert!(
        (expr.weight("aa") - 0.6).abs() < 1e-6,
        "aa={}",
        expr.weight("aa")
    );
}

/// A mid-transition `apply_external` of the `aa` morph is not clobbered by the
/// in-flight ease: the injected value is returned unchanged by `tick`.
#[test]
fn aa_morph_injected_mid_transition_is_not_clobbered() {
    let mut expr = ExpressionEngine::new(make_emotions());
    expr.set_emotion("happy", 1.0, Some(500));
    // Advance a few frames so a transition is in flight.
    for _ in 0..5 {
        expr.tick(DT);
    }
    expr.apply_external("aa", 0.42);
    let weights = expr.tick(DT);
    let aa = weights.get("aa").copied().unwrap_or(f32::NAN);
    assert!((aa - 0.42).abs() < 1e-6, "aa was clobbered: {aa}");
    // The managed preset is still mid-ease (not yet at its target).
    assert!(expr.weight("happy") < 0.8);
    assert!(expr.weight("happy") > 0.0);
}

/// Viseme weights are sanitized (finite → clamped to [0,1], non-finite → 0)
/// before they reach morph mixing.
#[test]
fn viseme_weights_are_sanitized_before_morph_mixing() {
    let sanitized = VisemeWeights::new([f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.5, 2.0]);
    assert_eq!(sanitized, VisemeWeights::new([0.0, 0.0, 0.0, 0.0, 1.0]));
    assert_eq!(VisemeWeights::default(), VisemeWeights::new([0.0; 5]));
}

/// Each of the five vowel slots drives its own preset pair independently when
/// injected as external morphs, with no cross-talk between channels.
#[test]
fn five_vowel_visemes_drive_distinct_presets_independently() {
    let mut expr = ExpressionEngine::new(make_emotions());
    // VRM/MMD slot order: aa, ih, ou, ee, oh. Each slot maps to a preset pair.
    let values = [1.0, 0.8, 0.6, 0.4, 0.2];
    let presets: [(&str, &str); 5] = [
        ("aa", "a"),
        ("ih", "i"),
        ("ou", "u"),
        ("ee", "e"),
        ("oh", "o"),
    ];
    for (index, pair) in presets.iter().enumerate() {
        for preset in [pair.0, pair.1] {
            expr.apply_external(preset, values[index]);
        }
    }
    expr.tick(DT);
    for (index, pair) in presets.iter().enumerate() {
        for preset in [pair.0, pair.1] {
            let w = expr.weight(preset);
            assert!((w - values[index]).abs() < 1e-6, "{preset}={w}");
        }
    }
    // The emotion map is untouched by the viseme injection.
    assert_eq!(expr.weight("happy"), 0.0);
    assert_eq!(expr.weight("angry"), 0.0);
}

/// Injecting the five-vowel set alongside an active emotion keeps the emotion's
/// managed presets easing toward target while the viseme channels stay exact.
#[test]
fn five_vowel_visemes_coexist_with_emotion_blend() {
    let mut expr = ExpressionEngine::new(make_emotions());
    expr.set_emotion("happy", 1.0, Some(200));
    let values = [0.5, 0.0, 0.0, 0.0, 0.0];
    let presets: [(&str, &str); 5] = [
        ("aa", "a"),
        ("ih", "i"),
        ("ou", "u"),
        ("ee", "e"),
        ("oh", "o"),
    ];
    for _ in 0..40 {
        for (index, pair) in presets.iter().enumerate() {
            for preset in [pair.0, pair.1] {
                expr.apply_external(preset, values[index]);
            }
        }
        expr.tick(DT);
    }
    assert!((expr.weight("aa") - 0.5).abs() < 1e-6);
    assert_eq!(expr.weight("ih"), 0.0);
    assert_eq!(expr.weight("oh"), 0.0);
    assert!((expr.weight("happy") - 0.8).abs() < 1e-3);
    assert!((expr.weight("mouth_smile") - 0.7).abs() < 1e-3);
}

/// The scalar driver and a full blink+viseme morph set stay bounded over a long
/// run: every injected weight is finite and within [0,1].
#[test]
fn full_pipeline_stays_bounded_over_long_run() {
    let mut lip = LipSync::new();
    let mut idle = IdleController::default();
    let mut expr = ExpressionEngine::new(make_emotions());
    expr.set_emotion("happy", 1.0, Some(500));

    for frame in 0..600 {
        idle.tick(DT);
        // Alternate speech bursts and silence; amplitude stays in range.
        let rms = if (frame / 30) % 2 == 0 { 0.9 } else { 0.0 };
        let aa = drive_and_merge(&mut lip, &mut expr, rms, DT);
        expr.apply_external("blink", idle.blink_weight());
        // Five vowel slots derived from the scalar `aa` weight, each mapped onto
        // its preset pair (VRM/MMD order: aa, ih, ou, ee, oh).
        let values = [aa, aa * 0.5, aa * 0.25, aa * 0.75, aa * 0.125];
        let presets: [(&str, &str); 5] = [
            ("aa", "a"),
            ("ih", "i"),
            ("ou", "u"),
            ("ee", "e"),
            ("oh", "o"),
        ];
        for (index, pair) in presets.iter().enumerate() {
            for preset in [pair.0, pair.1] {
                expr.apply_external(preset, values[index]);
            }
        }
        let weights = expr.tick(DT);
        for (preset, &w) in weights.iter() {
            assert!(w.is_finite(), "{preset} went non-finite");
            assert!((0.0..=1.0).contains(&w), "{preset} out of range: {w}");
        }
        assert!((0.0..=1.0).contains(&lip.weight()));
    }
}

/// The ease curve is a fixed, deterministic function of `t` used by the
/// expression transition that blends the managed presets around the morphs.
#[test]
fn ease_curve_is_deterministic_and_monotonic() {
    assert_eq!(ease_in_out_cubic(0.0), 0.0);
    assert_eq!(ease_in_out_cubic(1.0), 1.0);
    let mut prev = -1.0;
    let mut t = 0.0;
    while t <= 1.0 {
        let e = ease_in_out_cubic(t);
        assert!(e >= prev, "ease not monotonic at t={t}: {e} < {prev}");
        assert!((0.0..=1.0).contains(&e), "ease out of range at t={t}: {e}");
        prev = e;
        t += 0.05;
    }
}

/// A HashMap-backed weight projection is deterministic for a fixed merge order:
/// the same driver+viseme inputs yield an identical weight map across runs.
#[test]
fn weight_map_projection_is_deterministic() {
    let run = || {
        let mut lip = LipSync::new();
        let mut expr = ExpressionEngine::new(make_emotions());
        expr.set_emotion("angry", 1.0, Some(100));
        let mut map: HashMap<String, f32> = HashMap::new();
        for frame in 0..90 {
            let rms = if frame < 45 { 0.7 } else { 0.0 };
            let aa = drive_and_merge(&mut lip, &mut expr, rms, DT);
            expr.apply_external("aa", aa);
            expr.apply_external("blink", 0.3);
            for preset in ["happy", "angry", "aa", "blink", "mouth_smile"] {
                map.insert(preset.to_string(), expr.weight(preset));
            }
        }
        map
    };
    let a = run();
    let b = run();
    assert_eq!(a, b);
    assert!(a.contains_key("aa"));
    assert!(a.contains_key("blink"));
    // Blink is a static external morph; it must read back exactly.
    assert!((a["blink"] - 0.3).abs() < 1e-6);
}
