// SPDX-License-Identifier: MIT

//! Deterministic integration tests for the VRM expression + gaze + idle +
//! morph + springbone multi-frame tick pipeline.
//!
//! Drives [`GazeController`], [`IdleController`], [`ExpressionEngine`] and
//! [`SpringChain`] together over repeated `tick` calls, verifying boundedness,
//! determinism, dt=0 freeze, large-dt stability, blink-as-external-morph
//! preservation, expression ease-in/out, clear-to-neutral, cross-emotion
//! switching, springbone settling under gravity, gaze smoothing without
//! overshoot, collider surface deflection, idle blink/breath variation, and
//! cross-instance determinism.

use std::collections::HashMap;

use anima_render::vrm::expression::{EmotionMap, ExpressionEngine};
use anima_render::vrm::gaze::GazeController;
use anima_render::vrm::idle::IdleController;
use anima_render::vrm::springbone::SpringChain;

const DT: f32 = 1.0 / 60.0;
const PIPE_FRAMES: u32 = 600; // 10 s at 60 Hz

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

fn spring_chain() -> SpringChain {
    SpringChain::new(
        vec!["h1".into(), "h2".into(), "h3".into()],
        &[[0.0, 0.0, 0.0], [0.0, -0.05, 0.0], [0.0, -0.1, 0.0]],
        0.1,
        1.0,
        [0.0, -1.0, 0.0],
        0.05,
    )
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

#[derive(Debug, PartialEq)]
struct PipelineSnapshot {
    gaze_yaw: f32,
    gaze_pitch: f32,
    breath_scale: f32,
    sway_yaw: f32,
    blink_weight: f32,
    arm_relax: f32,
    expr_weights: HashMap<String, f32>,
    spring_positions: Vec<[f32; 3]>,
}

fn run_frame(
    gaze: &mut GazeController,
    idle: &mut IdleController,
    expr: &mut ExpressionEngine,
    spring: &mut SpringChain,
) -> PipelineSnapshot {
    let (gaze_yaw, gaze_pitch) = gaze.tick(DT);
    idle.tick(DT);
    let expr_weights = expr.tick(DT).clone();
    spring.tick(DT, None);
    let blink_weight = idle.blink_weight();
    // Idle blink is an unmanaged morph preset: merge it alongside expression weights.
    expr.apply_external("blink", blink_weight);
    PipelineSnapshot {
        gaze_yaw,
        gaze_pitch,
        breath_scale: idle.breath_scale(),
        sway_yaw: idle.sway_yaw(),
        blink_weight,
        arm_relax: idle.arm_relax(),
        expr_weights,
        spring_positions: spring.points.iter().map(|p| p.pos).collect(),
    }
}

fn run_pipeline() -> Vec<PipelineSnapshot> {
    let mut gaze = GazeController::new();
    let mut idle = IdleController::default();
    let mut expr = ExpressionEngine::new(make_emotions());
    let mut spring = spring_chain();
    expr.set_emotion("happy", 1.0, Some(500));
    let mut snapshots = Vec::new();
    for _ in 0..PIPE_FRAMES {
        snapshots.push(run_frame(&mut gaze, &mut idle, &mut expr, &mut spring));
    }
    snapshots
}

/// The full pipeline is deterministic: identical inputs yield identical
/// per-frame snapshots across independent runs.
#[test]
fn pipeline_multi_frame_is_deterministic() {
    let a = run_pipeline();
    let b = run_pipeline();
    assert_eq!(a.len(), PIPE_FRAMES as usize);
    assert_eq!(a, b);

    // At 60 Hz the 500 ms expression transition spans 30 frames.
    for (preset, target) in [("happy", 0.8), ("mouth_smile", 0.7)] {
        let first = a[0].expr_weights[preset];
        let halfway = a[14].expr_weights[preset];
        assert!(first < halfway && halfway < target, "{preset} did not rise");
        assert!(
            a[30..]
                .iter()
                .all(|frame| (frame.expr_weights[preset] - target).abs() < 1e-3),
            "{preset} did not settle at {target}"
        );
    }
    assert!(a
        .iter()
        .any(|frame| frame.breath_scale - a[0].breath_scale > 0.01));
    assert!(a.iter().any(|frame| frame.sway_yaw > 1.0));
    assert!(a.iter().any(|frame| frame.sway_yaw < -1.0));
    let mut frames = a.iter();
    assert!(frames.any(|frame| frame.blink_weight > 0.9), "no blink");
    assert!(
        frames.any(|frame| frame.blink_weight < 0.1),
        "eyes stayed closed"
    );
}

/// All observable outputs stay within their documented bounds over the
/// entire multi-frame run.
#[test]
fn pipeline_outputs_stay_bounded() {
    let mut gaze = GazeController::new();
    let mut idle = IdleController::default();
    let mut expr = ExpressionEngine::new(make_emotions());
    let mut spring = spring_chain();
    expr.set_emotion("happy", 1.0, Some(500));
    for _ in 0..PIPE_FRAMES {
        let (gy, gp) = gaze.tick(DT);
        assert!(gy.is_finite() && gp.is_finite());
        assert!(gy.abs() <= 30.0 && gp.abs() <= 30.0);

        idle.tick(DT);
        assert!(idle.breath_scale().is_finite());
        assert!((0.98..=1.02).contains(&idle.breath_scale()));
        assert!(idle.blink_weight().is_finite());
        assert!((0.0..=1.0).contains(&idle.blink_weight()));
        assert_eq!(idle.arm_relax(), 0.15);

        let w = expr.tick(DT);
        for (&_, &v) in w.iter() {
            assert!(v.is_finite());
            assert!((0.0..=1.0).contains(&v));
        }

        spring.tick(DT, None);
        for p in &spring.points {
            assert!(p.pos.iter().all(|v| v.is_finite()));
        }
    }
}

/// A dt of 0 freezes every subsystem exactly: no state drifts.
#[test]
fn pipeline_zero_dt_freezes_all_subsystems() {
    let mut gaze = GazeController::new();
    let mut idle = IdleController::default();
    let mut expr = ExpressionEngine::new(make_emotions());
    let mut spring = spring_chain();
    expr.set_emotion("happy", 1.0, Some(500));
    for _ in 0..60 {
        gaze.tick(DT);
        idle.tick(DT);
        expr.tick(DT);
        spring.tick(DT, None);
    }

    let (gy_before, gp_before) = gaze.tick(0.0);
    let idle_before = (
        idle.breath_scale(),
        idle.sway_yaw(),
        idle.blink_weight(),
        idle.arm_relax(),
    );
    let expr_before = expr.tick(0.0).clone();
    let spring_before: Vec<[f32; 3]> = spring.points.iter().map(|p| p.pos).collect();

    for _ in 0..100 {
        let (gy, gp) = gaze.tick(0.0);
        assert_eq!((gy, gp), (gy_before, gp_before));
        idle.tick(0.0);
        assert_eq!(
            (
                idle.breath_scale(),
                idle.sway_yaw(),
                idle.blink_weight(),
                idle.arm_relax(),
            ),
            idle_before
        );
        let w = expr.tick(0.0).clone();
        assert_eq!(w, expr_before);
        spring.tick(0.0, None);
        let sp: Vec<[f32; 3]> = spring.points.iter().map(|p| p.pos).collect();
        assert_eq!(sp, spring_before);
    }
}

/// Very large dt values keep every subsystem finite and bounded; nothing
/// explodes to NaN or Inf.
#[test]
fn pipeline_large_dt_remains_stable_and_finite() {
    let mut gaze = GazeController::new();
    let mut idle = IdleController::default();
    let mut expr = ExpressionEngine::new(make_emotions());
    let mut spring = spring_chain();

    expr.set_emotion("happy", 1.0, Some(500));

    for _ in 0..10 {
        let (gy, gp) = gaze.tick(1_000_000.0);
        assert!(gy.is_finite() && gp.is_finite());
        assert!(gy.abs() <= 30.0 && gp.abs() <= 30.0);

        idle.tick(1_000_000.0);
        assert!(idle.breath_scale().is_finite());
        assert!((0.0..=1.0).contains(&idle.blink_weight()));

        let w = expr.tick(1_000_000.0);
        for (&_, &v) in w.iter() {
            assert!(v.is_finite());
            assert!((0.0..=1.0).contains(&v));
        }

        spring.tick(100.0, None);
        for p in &spring.points {
            assert!(p.pos.iter().all(|v| v.is_finite()));
        }
    }
}

/// The idle blink weight, registered as an external (unmanaged) morph
/// preset, survives an emotion switch and is never zeroed by the engine.
#[test]
fn blink_external_morph_survives_expression_switch() {
    let mut expr = ExpressionEngine::new(make_emotions());
    expr.apply_external("blink", 0.5);
    assert!((expr.weight("blink") - 0.5).abs() < 1e-6);
    expr.set_emotion("happy", 1.0, Some(500));
    for _ in 0..60 {
        expr.tick(DT);
    }
    // Unmanaged morphs are never zeroed by the expression engine.
    assert!((expr.weight("blink") - 0.5).abs() < 1e-6);
    // Managed presets reach their intensity-scaled targets.
    assert!((expr.weight("happy") - 0.8).abs() < 1e-3);
    assert!((expr.weight("mouth_smile") - 0.7).abs() < 1e-3);
}

/// An emotion transition eases in over its duration and reaches the
/// intensity-scaled target weights.
#[test]
fn expression_ease_in_out_reaches_targets_across_frames() {
    let mut expr = ExpressionEngine::new(make_emotions());
    expr.set_emotion("happy", 1.0, Some(500));
    for _ in 0..60 {
        expr.tick(DT);
    }
    assert!((expr.weight("happy") - 0.8).abs() < 1e-3);
    assert!((expr.weight("mouth_smile") - 0.7).abs() < 1e-3);
}

/// `clear_managed` fades all managed presets back to neutral over the
/// default fade duration.
#[test]
fn expression_clear_managed_fades_to_neutral() {
    let mut expr = ExpressionEngine::new(make_emotions());
    expr.set_emotion("happy", 1.0, Some(200));
    for _ in 0..40 {
        expr.tick(DT);
    }
    assert!((expr.weight("happy") - 0.8).abs() < 1e-3);
    expr.clear_managed();
    for _ in 0..60 {
        expr.tick(DT);
    }
    assert!(expr.weight("happy").abs() < 1e-3);
    assert!(expr.weight("mouth_smile").abs() < 1e-3);
}

/// Switching emotions fades the previous emotion out while blending the
/// next emotion in, reaching its target by the end of the transition.
#[test]
fn expression_switch_fades_previous_and_blends_next() {
    let mut expr = ExpressionEngine::new(make_emotions());
    expr.set_emotion("happy", 1.0, Some(200));
    for _ in 0..30 {
        expr.tick(DT);
    }
    assert!((expr.weight("happy") - 0.8).abs() < 1e-3);
    expr.set_emotion("angry", 1.0, Some(200));
    for _ in 0..60 {
        expr.tick(DT);
    }
    assert!(
        expr.weight("happy").abs() < 1e-3,
        "happy={}",
        expr.weight("happy")
    );
    assert!(
        (expr.weight("angry") - 0.9).abs() < 1e-3,
        "angry={}",
        expr.weight("angry")
    );
}

/// A springbone chain under gravity settles: per-frame movement becomes
/// arbitrarily small after enough frames.
#[test]
fn springbone_settles_under_gravity_over_frames() {
    let mut spring = spring_chain();
    spring.stiffness = 2.0;
    spring.gravity_power = 2.0;
    // Sideways gravity starts the vertical chain away from equilibrium.
    spring.gravity_dir = [1.0, 0.0, 0.0];
    let root = spring.points[0].pos;
    let initial_tip = spring.points[2].pos;
    let mut early_displacement = 0.0_f32;
    let mut prev: Vec<[f32; 3]> = spring.points.iter().map(|p| p.pos).collect();
    let mut last_delta = 0.0_f32;
    for i in 0..600 {
        spring.tick(DT, None);
        let curr: Vec<[f32; 3]> = spring.points.iter().map(|p| p.pos).collect();
        assert_eq!(curr[0], root, "root moved at frame {i}");
        assert!(curr.iter().flatten().all(|value| value.is_finite()));
        if i < 60 {
            early_displacement = early_displacement.max(dist(initial_tip, curr[2]));
        }
        let mut delta = 0.0_f32;
        for (a, b) in prev.iter().zip(curr.iter()) {
            delta = delta.max(dist(*a, *b));
        }
        if i >= 590 {
            last_delta = last_delta.max(delta);
        }
        prev = curr;
    }
    assert!(
        early_displacement > 0.01,
        "gravity did not displace the tip: {early_displacement}"
    );
    assert!(last_delta.is_finite());
    assert!(
        last_delta < 1e-2,
        "chain did not settle: last per-frame delta {last_delta}"
    );
}

/// Gaze smoothly approaches its default forward target without diverging.
#[test]
fn gaze_stays_at_default_forward_target() {
    let mut gaze = GazeController::new();
    let mut yaw = 0.0_f32;
    let mut pitch = 0.0_f32;
    for _ in 0..600 {
        (yaw, pitch) = gaze.tick(DT);
        assert!(yaw.is_finite() && pitch.is_finite());
        assert!(yaw.abs() <= 30.0 && pitch.abs() <= 30.0);
    }
    assert!(yaw.abs() < 1e-3, "yaw={yaw}");
    assert!(pitch.abs() < 1e-3, "pitch={pitch}");
}

/// A head-sphere collider pushes springbone points that start inside the
/// sphere out to (approximately) its surface.
#[test]
fn springbone_collider_pushes_points_to_surface() {
    let mut spring = SpringChain::new(
        vec!["head".into(), "hair1".into()],
        &[[0.0, 0.0, 0.0], [0.0, -0.05, 0.0]],
        0.1,
        1.0,
        [0.0, -1.0, 0.0],
        0.05,
    );
    spring.tick(DT, Some(([0.0, 0.0, 0.0], 0.1)));
    let p = spring.points[1].pos;
    let d = dist([0.0, 0.0, 0.0], p);
    assert!(
        (d - 0.1).abs() < 1e-3,
        "point at distance {d} from collider center"
    );
}

/// Idle breath varies and the blink cycle closes at least once over 12 s.
#[test]
fn idle_blink_cycle_and_breath_vary_over_time() {
    let mut idle = IdleController::default();
    let mut saw_closed = false;
    let mut breath_min = f32::INFINITY;
    let mut breath_max = f32::NEG_INFINITY;
    for _ in 0..720 {
        idle.tick(DT);
        breath_min = breath_min.min(idle.breath_scale());
        breath_max = breath_max.max(idle.breath_scale());
        if idle.blink_weight() > 0.9 {
            saw_closed = true;
        }
    }
    assert!(saw_closed, "blink should close at least once in 12 s");
    assert!(breath_max - breath_min > 0.01, "breathing should vary");
}
