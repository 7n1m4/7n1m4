// SPDX-License-Identifier: MIT
//! Deterministic integration tests for [`IdleController`] idle-motion edge cases.
//!
//! Covers breathing/blink cycle progression, dt=0 and negative/NaN dt,
//! bounded weights `[0, 1]`, and determinism. Tests only the public exports:
//! [`IdleController`] and [`BlinkPhase`], through their public getters.

use anima_render::vrm::idle::IdleController;

const DT: f32 = 1.0 / 60.0;

/// Breathing and blinking both progress over multiple cycles.
#[test]
fn breath_and_blink_cycle_progress() {
    let mut idle = IdleController::default();
    let mut saw_closed = false;
    let mut breath_min = f32::INFINITY;
    let mut breath_max = f32::NEG_INFINITY;
    for _ in 0..(60 * 12) {
        idle.tick(DT);
        let b = idle.breath_scale();
        breath_min = breath_min.min(b);
        breath_max = breath_max.max(b);
        if idle.blink_weight() > 0.9 {
            saw_closed = true;
            break;
        }
    }
    assert!(saw_closed, "blink should close at least once in 12 s");
    assert!(breath_max - breath_min > 0.01, "breathing should vary");
}

/// `tick(0.0)` leaves every observable getter exactly unchanged.
#[test]
fn tick_zero_is_a_noop() {
    let mut idle = IdleController::default();
    idle.tick(1.25); // advance into Open phase with timer still > 0
    let before = (idle.breath_scale(), idle.sway_yaw(), idle.blink_weight());
    idle.tick(0.0);
    let after = (idle.breath_scale(), idle.sway_yaw(), idle.blink_weight());
    assert_eq!(before, after);
    assert_eq!(idle.arm_relax(), 0.15);
}

/// Negative dt subtracts from state (rewinds) rather than being clamped.
#[test]
fn negative_dt_rewinds_state_exactly() {
    let mut idle = IdleController::default();
    let original = (idle.breath_scale(), idle.sway_yaw(), idle.blink_weight());
    idle.tick(1.0);
    assert!(
        idle.breath_scale() > 1.0,
        "positive dt should advance breathing"
    );
    idle.tick(-1.0);
    let after = (idle.breath_scale(), idle.sway_yaw(), idle.blink_weight());
    assert_eq!(
        after, original,
        "negative dt of -1.0 should exactly undo +1.0"
    );
    assert!((0.0..=1.0).contains(&idle.blink_weight()));
}

/// NaN dt must not panic; in Open phase blink weight stays pinned at 0.0.
#[test]
fn nan_dt_does_not_panic() {
    let mut idle = IdleController::default();
    idle.tick(0.5);
    idle.tick(f32::NAN);
    assert_eq!(idle.blink_weight(), 0.0);
    assert!((0.0..=1.0).contains(&idle.blink_weight()));
}

/// Blink weight stays bounded in `[0, 1]` and breath scale stays near `1.0`.
#[test]
fn weights_stay_bounded() {
    let mut idle = IdleController::default();
    for _ in 0..(60 * 30) {
        idle.tick(DT);
        assert!(
            (0.0..=1.0).contains(&idle.blink_weight()),
            "blink_weight out of bounds: {}",
            idle.blink_weight()
        );
        assert!(
            (0.97..=1.03).contains(&idle.breath_scale()),
            "breath_scale out of bounds: {}",
            idle.breath_scale()
        );
        assert!(
            idle.sway_yaw().abs() <= 2.0 + 1e-6,
            "sway_yaw out of bounds"
        );
    }
    assert_eq!(idle.arm_relax(), 0.15);
}

/// Same ticks produce identical observable results (determinism).
#[test]
fn deterministic_across_runs() {
    let mut a = IdleController::default();
    let mut b = IdleController::default();
    for _ in 0..(60 * 10) {
        a.tick(DT);
        b.tick(DT);
    }
    assert_eq!(a.breath_scale(), b.breath_scale());
    assert_eq!(a.sway_yaw(), b.sway_yaw());
    assert_eq!(a.blink_weight(), b.blink_weight());
    assert_eq!(a.arm_relax(), b.arm_relax());
}
