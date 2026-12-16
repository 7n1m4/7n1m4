// SPDX-License-Identifier: MIT

//! Integration tests for `anima_render`'s motion mixer combined with VRMA clip
//! blending: crossfade transitions, loop/clamp boundaries, and reset behavior.


use anima_render::motion_mixer::{
    MotionPlayOptions, MotionRegistry, NamedMotionMixer,
    STOP_CROSSFADE_SECS,
};
use anima_render::vrm::vrma::{build_test_vrma_glb, VrmaAnimation, VrmaClip};

const REST_DUR: f32 = 2.0;
const SWEEP_DUR: f32 = 2.0;

fn near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 1e-4,
        "{actual} != {expected}"
    );
}

fn unit_quat(q: [f32; 4]) {
    let len: f32 = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    near(len, 1.0);
    assert!(q.iter().all(|v| v.is_finite()), "nonfinite quaternion {q:?}");
}

/// Build a VRMA clip whose `spine` bone rotates through the given Euler keyframes.
fn spine_clip(name: &str, duration: f32, keys: &[(f32, [f32; 3])]) -> VrmaClip {
    let animation: VrmaAnimation = serde_json::from_value(serde_json::json!({
        "name": name,
        "duration": duration,
        "loop": false,
        "tracks": {
            "spine": keys
                .iter()
                .map(|(t, r)| serde_json::json!({"t": t, "r": r}))
                .collect::<Vec<_>>()
        },
        "hips": [],
        "expressions": {}
    }))
    .unwrap();
    let bytes = build_test_vrma_glb(&animation).unwrap();
    VrmaClip::from_glb(&bytes, [0.0, 1.0, 0.0]).unwrap()
}

/// Spine holds the identity rotation for the whole clip.
fn rest_clip() -> VrmaClip {
    spine_clip(
        "rest",
        REST_DUR,
        &[(0.0, [0.0, 0.0, 0.0]), (REST_DUR, [0.0, 0.0, 0.0])],
    )
}

/// Spine sweeps from identity to a 90-degree Z rotation over the clip.
fn sweep_clip() -> VrmaClip {
    spine_clip(
        "sweep",
        SWEEP_DUR,
        &[(0.0, [0.0, 0.0, 0.0]), (SWEEP_DUR, [0.0, 0.0, 90.0])],
    )
}

/// Spine holds a constant 90-degree Z rotation for the whole clip.
fn turn_clip() -> VrmaClip {
    spine_clip(
        "turn",
        SWEEP_DUR,
        &[(0.0, [0.0, 0.0, 90.0]), (SWEEP_DUR, [0.0, 0.0, 90.0])],
    )
}

fn mixer_with_rest_idle() -> NamedMotionMixer {
    let mut registry = MotionRegistry::default();
    registry.register("rest", rest_clip()).unwrap();
    let mut mixer = NamedMotionMixer::new(registry);
    mixer.set_idle("rest").unwrap();
    mixer
}

fn mixer_with_turn() -> NamedMotionMixer {
    let mut registry = MotionRegistry::default();
    registry.register("turn", turn_clip()).unwrap();
    NamedMotionMixer::new(registry)
}

#[test]
fn vrma_crossfade_blends_outgoing_to_incoming() {
    let mut mixer = mixer_with_rest_idle();
    mixer
        .registry_mut()
        .register("turn", turn_clip())
        .unwrap();

    mixer
        .play_motion(
            "turn",
            MotionPlayOptions {
                crossfade_secs: 1.0,
                ..MotionPlayOptions::default()
            },
        )
        .unwrap();
    assert_eq!(mixer.active_motion(), Some("turn"));

    // Start of the fade: outgoing (rest identity), weight 0.
    let start = mixer.sample();
    let q = start.rotations.get("spine").expect("spine");
    unit_quat(*q);
    near(q[3], 1.0);
    near(q[2], 0.0);

    // Halfway through the 1.0s fade: slerp midpoint between identity and 90° Z.
    mixer.update(0.5);
    let mid = mixer.sample();
    let q = mid.rotations.get("spine").expect("spine");
    unit_quat(*q);
    near(q[2], 0.382683);
    near(q[3], 0.923880);

    // Fade complete: fully turned.
    mixer.update(0.5);
    let end = mixer.sample();
    let q = end.rotations.get("spine").expect("spine");
    near(q[2], std::f32::consts::FRAC_1_SQRT_2);
    near(q[3], std::f32::consts::FRAC_1_SQRT_2);
}

#[test]
fn crossfade_zero_seconds_snaps_immediately() {
    let mut mixer = mixer_with_rest_idle();
    mixer
        .registry_mut()
        .register("turn", turn_clip())
        .unwrap();

    mixer
        .play_motion(
            "turn",
            MotionPlayOptions {
                crossfade_secs: 0.0,
                ..MotionPlayOptions::default()
            },
        )
        .unwrap();
    assert_eq!(mixer.active_motion(), Some("turn"));

    // No fade: the incoming pose is sampled at once.
    let pose = mixer.sample();
    let q = pose.rotations.get("spine").expect("spine");
    near(q[2], std::f32::consts::FRAC_1_SQRT_2);
    near(q[3], std::f32::consts::FRAC_1_SQRT_2);
}

#[test]
fn vrma_looping_wraps_at_duration() {
    let mut mixer = mixer_with_rest_idle();
    mixer
        .registry_mut()
        .register("sweep", sweep_clip())
        .unwrap();

    mixer
        .play_motion(
            "sweep",
            MotionPlayOptions {
                loop_clip: Some(true),
                crossfade_secs: 0.0,
                ..MotionPlayOptions::default()
            },
        )
        .unwrap();
    assert!(mixer.active_state().unwrap().1.loop_clip.unwrap());

    // One full loop (2.0s) wraps elapsed back to 0: identity, not the end pose.
    mixer.update(SWEEP_DUR);
    let wrapped = mixer.sample();
    let q = wrapped.rotations.get("spine").expect("spine");
    near(q[3], 1.0);
    near(q[2], 0.0);

    // 0.5s into the next lap: 25% of the sweep.
    mixer.update(0.5);
    let mid = mixer.sample();
    let q = mid.rotations.get("spine").expect("spine");
    unit_quat(*q);
    near(q[2], 0.195090);
    near(q[3], 0.980785);
}

#[test]
fn vrma_non_looping_clamps_at_end_and_returns_to_idle() {
    let clip = sweep_clip();

    // Direct clip sampling: beyond duration clamps to the end key (90° Z).
    let clamped = clip.sample(99.0, false);
    let q = clamped.rotations.get("spine").expect("spine");
    near(q[2], std::f32::consts::FRAC_1_SQRT_2);
    near(q[3], std::f32::consts::FRAC_1_SQRT_2);

    // Mixer: the one-shot sweep runs to its end and falls back to the idle pose.
    let mut mixer = mixer_with_rest_idle();
    mixer.registry_mut().register("sweep", clip).unwrap();
    mixer
        .play_motion(
            "sweep",
            MotionPlayOptions {
                crossfade_secs: 0.0,
                ..MotionPlayOptions::default()
            },
        )
        .unwrap();
    mixer.update(3.0);
    assert_eq!(mixer.current_idle(), Some("rest"));
    let pose = mixer.sample();
    let q = pose.rotations.get("spine").expect("spine");
    near(q[3], 1.0);
    near(q[2], 0.0);
}

#[test]
fn stop_then_update_clears_playback() {
    let mut mixer = mixer_with_turn();
    mixer
        .play_motion("turn", MotionPlayOptions::default())
        .unwrap();
    assert_eq!(mixer.active_motion(), Some("turn"));
    assert!(mixer.has_playback());

    mixer.stop_motion(STOP_CROSSFADE_SECS);
    assert_eq!(mixer.active_motion(), None);
    assert!(mixer.has_playback()); // fade still running

    mixer.update(STOP_CROSSFADE_SECS / 2.0);
    assert!(mixer.has_playback());

    mixer.update(STOP_CROSSFADE_SECS);
    assert!(!mixer.has_playback());
    assert_eq!(mixer.active_motion(), None);
}

#[test]
fn zero_fade_play_replaces_mid_blend() {
    let mut mixer = mixer_with_rest_idle();
    mixer
        .registry_mut()
        .register("turn", turn_clip())
        .unwrap();

    // Begin a slow crossfade into turn, then interrupt it mid-blend.
    mixer
        .play_motion(
            "turn",
            MotionPlayOptions {
                crossfade_secs: 2.0,
                ..MotionPlayOptions::default()
            },
        )
        .unwrap();
    mixer.update(0.5);

    // Zero-fade reset onto rest replaces the active motion and clears the fade.
    mixer
        .play_motion(
            "rest",
            MotionPlayOptions {
                crossfade_secs: 0.0,
                ..MotionPlayOptions::default()
            },
        )
        .unwrap();
    assert_eq!(mixer.active_motion(), Some("rest"));
    let pose = mixer.sample();
    let q = pose.rotations.get("spine").expect("spine");
    near(q[3], 1.0);
    near(q[2], 0.0);
}

#[test]
fn time_scale_zero_pauses_clip() {
    let mut mixer = mixer_with_rest_idle();
    mixer
        .registry_mut()
        .register("sweep", sweep_clip())
        .unwrap();

    mixer
        .play_motion(
            "sweep",
            MotionPlayOptions {
                time_scale: 0.0,
                crossfade_secs: 0.0,
                ..MotionPlayOptions::default()
            },
        )
        .unwrap();
    assert_eq!(mixer.active_motion(), Some("sweep"));

    // With time_scale 0 the clip never advances, no matter how much time passes.
    mixer.update(5.0);
    let pose = mixer.sample();
    let q = pose.rotations.get("spine").expect("spine");
    near(q[3], 1.0);
    near(q[2], 0.0);
    assert_eq!(mixer.active_motion(), Some("sweep"));
}

#[test]
fn time_scale_two_shortens_playback() {
    let mut mixer = mixer_with_rest_idle();
    mixer
        .registry_mut()
        .register("sweep", sweep_clip())
        .unwrap();

    mixer
        .play_motion(
            "sweep",
            MotionPlayOptions {
                time_scale: 2.0,
                crossfade_secs: 0.0,
                ..MotionPlayOptions::default()
            },
        )
        .unwrap();

    // A 2s sweep at 2x speed finishes after 1s of real time and returns to idle.
    mixer.update(1.0);
    assert_eq!(mixer.current_idle(), Some("rest"));
    let pose = mixer.sample();
    let q = pose.rotations.get("spine").expect("spine");
    near(q[3], 1.0);
    near(q[2], 0.0);
}

#[test]
fn vrma_sample_clamp_and_loop_boundaries() {
    let clip = sweep_clip();

    // Negative time samples the start key (identity).
    let start = clip.sample(-1.0, false);
    let q = start.rotations.get("spine").expect("spine");
    near(q[3], 1.0);
    near(q[2], 0.0);

    // Positive infinity clamps to the end key (90° Z).
    let clamped = clip.sample(f32::INFINITY, false);
    let q = clamped.rotations.get("spine").expect("spine");
    near(q[2], std::f32::consts::FRAC_1_SQRT_2);
    near(q[3], std::f32::consts::FRAC_1_SQRT_2);

    // Looping at exactly two durations wraps to the start (identity).
    let wrapped = clip.sample(2.0 * SWEEP_DUR, true);
    let q = wrapped.rotations.get("spine").expect("spine");
    near(q[3], 1.0);
    near(q[2], 0.0);

    // Looping at 2.5s is 0.5s into the clip: 25% of the sweep.
    let mid = clip.sample(2.5, true);
    let q = mid.rotations.get("spine").expect("spine");
    unit_quat(*q);
    near(q[2], 0.195090);
    near(q[3], 0.980785);
}

#[test]
fn return_fade_blends_one_shot_back_to_idle() {
    let mut mixer = mixer_with_rest_idle();
    let wave = spine_clip(
        "wave",
        1.0,
        &[(0.0, [0.0, 0.0, 0.0]), (1.0, [0.0, 0.0, 90.0])],
    );
    mixer.registry_mut().register("wave", wave).unwrap();

    mixer
        .play_motion(
            "wave",
            MotionPlayOptions {
                crossfade_secs: 0.5,
                ..MotionPlayOptions::default()
            },
        )
        .unwrap();
    assert_eq!(mixer.active_motion(), Some("wave"));

    // The one-shot reaches its end (90° Z) and starts the return fade to idle.
    mixer.update(1.0);
    assert_eq!(mixer.active_motion(), None);
    let pose = mixer.sample();
    let q = pose.rotations.get("spine").expect("spine");
    near(q[2], std::f32::consts::FRAC_1_SQRT_2);
    near(q[3], std::f32::consts::FRAC_1_SQRT_2);

    // Halfway through the 0.5s return fade: slerp back toward identity.
    mixer.update(0.25);
    let pose = mixer.sample();
    let q = pose.rotations.get("spine").expect("spine");
    unit_quat(*q);
    near(q[2], 0.382683);
    near(q[3], 0.923880);

    // Fade complete: back to the idle pose.
    mixer.update(0.25);
    let pose = mixer.sample();
    let q = pose.rotations.get("spine").expect("spine");
    near(q[3], 1.0);
    near(q[2], 0.0);
}
