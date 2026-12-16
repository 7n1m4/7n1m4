// SPDX-License-Identifier: MIT

//! Integration tests for [`GazeController`] through its exact public exports
//! (`new` and `tick` only). The gaze target fields are private, so these tests
//! exercise the controller via the default (forward) targets and the `dt`
//! parameter.

use anima_render::vrm::gaze::GazeController;

#[test]
fn fresh_controller_defaults_to_forward() {
    // Neutral reset: a new controller looks straight ahead and stays there.
    let mut g = GazeController::new();
    for _ in 0..10 {
        let (yaw, pitch): (f32, f32) = g.tick(0.5);
        assert_eq!((yaw, pitch), (0.0, 0.0));
        assert!(yaw.is_finite() && pitch.is_finite());
        assert!(yaw.abs() <= 30.0 && pitch.abs() <= 30.0);
    }
}

#[test]
fn tick_zero_dt_holds_exact_state() {
    // dt = 0 => k = 0 => no movement, state frozen exactly.
    let mut g = GazeController::new();
    assert_eq!(g.tick(0.0), (0.0, 0.0));
    assert_eq!(g.tick(0.0), (0.0, 0.0));
    assert_eq!(g.tick(0.0), (0.0, 0.0));
}

#[test]
fn tick_large_dt_snaps_without_overshoot() {
    // Very large dt => k = 1 => snap to target; output bounded, no overshoot.
    let mut g = GazeController::new();
    let (yaw, pitch): (f32, f32) = g.tick(1_000_000.0);
    assert_eq!((yaw, pitch), (0.0, 0.0));
    assert!(yaw.is_finite() && pitch.is_finite());
    assert!(yaw.abs() <= 30.0 && pitch.abs() <= 30.0);
}

#[test]
fn tick_infinite_dt_returns_finite_bounded() {
    // dt = +Inf => k = 1 => snap to target; stays finite and within bounds.
    let mut g = GazeController::new();
    let (yaw, pitch): (f32, f32) = g.tick(f32::INFINITY);
    assert_eq!((yaw, pitch), (0.0, 0.0));
    assert!(yaw.is_finite() && pitch.is_finite());
    assert!(yaw.abs() <= 30.0 && pitch.abs() <= 30.0);
}

#[test]
fn tick_nan_dt_propagates_non_finite() {
    // dt = NaN => no sanitization in v1; result is non-finite (NaN passes through).
    let mut g = GazeController::new();
    let (yaw, pitch): (f32, f32) = g.tick(f32::NAN);
    assert!(yaw.is_nan() && pitch.is_nan());
}

#[test]
fn tick_is_deterministic_across_instances() {
    // Same inputs yield identical outputs on independent instances.
    let mut a = GazeController::new();
    let mut b = GazeController::new();
    for dt in [0.0, 0.001, 1.0, 100.0, f32::INFINITY] {
        assert_eq!(a.tick(dt), b.tick(dt), "dt={dt}");
    }
}
