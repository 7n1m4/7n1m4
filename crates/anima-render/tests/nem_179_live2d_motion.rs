// SPDX-License-Identifier: MIT
//! Deterministic edge-case integration tests for the public exports of
//! `crates/anima-render/src/live2d_native/motion.rs`, reached only through
//! `anima_render`'s public exports. No `src/` file is touched.

use anima_render::live2d_native::model3::Live2dModel;
use anima_render::live2d_native::motion::{
    evaluate_curve, motion_time, parse_motion_json, Live2dOptions, Motion, MotionCurve,
    ParamEvaluator,
};

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn row(id: &str, min: f32, max: f32, def: f32) -> (String, f32, f32, f32, f32) {
    (id.to_string(), min, max, def, def)
}

fn empty_model() -> Live2dModel {
    Live2dModel {
        moc_bytes: Vec::new(),
        textures: Vec::new(),
        expressions: std::collections::HashMap::new(),
        idle_motion: None,
        lip_sync_params: Vec::new(),
        eye_blink_params: Vec::new(),
    }
}

#[test]
fn evaluate_curve_empty_short_nan_and_clamp_edges() {
    // Empty / single-point streams have no segment to evaluate.
    assert!(evaluate_curve(&[], 1.0).is_none());
    assert!(evaluate_curve(&[2.0], 1.0).is_none());
    // A lone initial point holds its value at every time.
    let point_only = [1.0, 4.0];
    assert!(close(evaluate_curve(&point_only, -10.0).unwrap(), 4.0));
    assert!(close(evaluate_curve(&point_only, 0.0).unwrap(), 4.0));
    assert!(close(evaluate_curve(&point_only, 99.0).unwrap(), 4.0));
    // NaN time: all comparisons are false, so evaluation falls through to
    // the last complete value rather than erroring.
    let segs = [0.0, 3.0, 0.0, 1.0, 9.0];
    assert!(close(evaluate_curve(&segs, f32::NAN).unwrap(), 9.0));
    // Negative time clamps to the initial value v0.
    assert!(close(evaluate_curve(&segs, -1.0).unwrap(), 3.0));
    // Time past the last point clamps to the last value.
    assert!(close(evaluate_curve(&segs, 100.0).unwrap(), 9.0));
}

#[test]
fn parse_motion_json_malformed_missing_id_and_case_sensitive() {
    assert!(parse_motion_json(b"").is_err());
    assert!(parse_motion_json(b"not json").is_err());
    assert!(parse_motion_json(b"{").is_err());
    // Missing meta defaults: duration 0, not looping, fps 30, no curves.
    let motion = parse_motion_json(b"{}").unwrap();
    assert_eq!(motion.duration, 0.0);
    assert!(!motion.is_loop);
    assert_eq!(motion.fps, 30.0);
    assert!(motion.curves.is_empty());
    // Curves without an Id are skipped; missing Target defaults to "Parameter".
    let bytes = br#"{
        "Curves": [
            {"Target":"Parameter","Segments":[0,0,0,1,1]},
            {"Target":"Parameter","Id":"ParamX","Segments":[0,5,0,1,9]},
            {"Id":"ParamNoTarget","Segments":[0,1,0,1,3]}
        ]
    }"#;
    let motion = parse_motion_json(bytes).unwrap();
    assert_eq!(motion.curves.len(), 2);
    assert!(motion.evaluate("Parameter", "ParamX", 0.0).is_some());
    // Missing Target defaults to "Parameter", so ParamNoTarget lives under
    // ("Parameter", "ParamNoTarget") and is found.
    assert!(motion.evaluate("Parameter", "ParamNoTarget", 0.0).is_some());
    // Keys are case-sensitive.
    assert!(motion.evaluate("parameter", "ParamX", 0.0).is_none());
    assert!(motion.evaluate("Parameter", "paramx", 0.0).is_none());
    // Duplicate Id: last one wins.
    let bytes = br#"{
        "Curves": [
            {"Target":"Parameter","Id":"ParamX","Segments":[0,0,0,1,1]},
            {"Target":"Parameter","Id":"ParamX","Segments":[0,5,0,1,9]}
        ]
    }"#;
    let motion = parse_motion_json(bytes).unwrap();
    assert_eq!(motion.curves.len(), 1);
    assert!(close(
        motion.evaluate("Parameter", "ParamX", 0.0).unwrap(),
        5.0
    ));
}

#[test]
fn motion_time_loop_clamp_negative_and_zero_duration() {
    // Zero duration always yields 0.
    assert_eq!(motion_time(0.0, true, 5.0), 0.0);
    assert_eq!(motion_time(0.0, false, 5.0), 0.0);
    // Negative duration yields 0.
    assert_eq!(motion_time(-2.0, true, 5.0), 0.0);
    assert_eq!(motion_time(-2.0, false, 5.0), 0.0);
    // Looped: Euclidean modulo, so negative time wraps positively.
    assert_eq!(motion_time(2.0, true, -0.5), 1.5);
    assert_eq!(motion_time(2.0, true, 4.0), 0.0);
    assert_eq!(motion_time(2.0, true, 5.0), 1.0);
    // Non-looping: clamped to duration; negative time is not wrapped.
    assert_eq!(motion_time(2.0, false, 5.0), 2.0);
    assert_eq!(motion_time(2.0, false, -3.0), -3.0);
}

#[test]
fn live2d_options_defaults_clamp_and_reject() {
    let opts = Live2dOptions::from_json(None).unwrap();
    assert_eq!(opts, Live2dOptions::default());
    assert!(opts.shadow_enabled());
    // Empty / whitespace JSON yields defaults.
    assert_eq!(
        Live2dOptions::from_json(Some("")).unwrap(),
        Live2dOptions::default()
    );
    assert_eq!(
        Live2dOptions::from_json(Some("  \n\t ")).unwrap(),
        Live2dOptions::default()
    );
    // follow_speed clamps to 0..=1.
    let opts = Live2dOptions::from_json(Some(r#"{"live2dFollowSpeed": -3.0}"#)).unwrap();
    assert_eq!(opts.live2d_follow_speed, 0.0);
    let opts = Live2dOptions::from_json(Some(r#"{"live2dFollowSpeed": 7.0}"#)).unwrap();
    assert_eq!(opts.live2d_follow_speed, 1.0);
    // Invalid JSON and bad field types are rejected loudly.
    assert!(Live2dOptions::from_json(Some("{ not json")).is_err());
    assert!(Live2dOptions::from_json(Some(r#"{"live2dMaxFps": -1}"#)).is_err());
    assert!(Live2dOptions::from_json(Some(r#"{"live2dMaxFps": null}"#)).is_err());
    assert!(Live2dOptions::from_json(Some(r#"{"live2dShadowEnabled": "yes"}"#)).is_err());
    assert!(Live2dOptions::from_json(Some("5")).is_err());
    // shadow_enabled reflects the authored flag.
    assert!(
        !Live2dOptions::from_json(Some(r#"{"live2dShadowEnabled": false}"#))
            .unwrap()
            .shadow_enabled()
    );
    assert!(
        Live2dOptions::from_json(Some(r#"{"live2dShadowEnabled": true}"#))
            .unwrap()
            .shadow_enabled()
    );
}

#[test]
fn param_evaluator_setters_sanitize() {
    let mut ev = ParamEvaluator::default();
    // Lip-sync: negative / NaN / infinities become 0; large finite kept.
    ev.set_lip_sync(0.75);
    assert_eq!(ev.lip_sync_weight, 0.75);
    ev.set_lip_sync(-2.0);
    assert_eq!(ev.lip_sync_weight, 0.0);
    ev.set_lip_sync(f32::NAN);
    assert_eq!(ev.lip_sync_weight, 0.0);
    ev.set_lip_sync(f32::INFINITY);
    assert_eq!(ev.lip_sync_weight, 0.0);
    ev.set_lip_sync(f32::NEG_INFINITY);
    assert_eq!(ev.lip_sync_weight, 0.0);
    ev.set_lip_sync(5.0);
    assert_eq!(ev.lip_sync_weight, 5.0);
    // Emotion: trimmed, lower-cased; neutral/empty clears and starts fade-out.
    ev.set_emotion("  NEUTRAL ", f32::NAN);
    assert_eq!(ev.emotion_tag, "neutral");
    assert_eq!(ev.emotion_intensity, 0.0);
    assert!(ev.expression_fading_out);
    ev.set_emotion("  HaPpY ", 2.0);
    assert_eq!(ev.emotion_tag, "happy");
    assert_eq!(ev.emotion_intensity, 1.0);
    assert!(!ev.expression_fading_out);
    ev.set_emotion("Sad", -1.0);
    assert_eq!(ev.emotion_tag, "sad");
    assert_eq!(ev.emotion_intensity, 0.0);
    ev.set_emotion("   ", f32::INFINITY);
    assert_eq!(ev.emotion_tag, "");
    assert_eq!(ev.emotion_intensity, 0.0);
    assert!(ev.expression_fading_out);
    assert_eq!(ev.expression_fade_out_elapsed, 0.0);
    // Ambient phase clamps to 0..=1; non-finite becomes 0.
    ev.set_ambient_phase(0.25);
    assert_eq!(ev.ambient_phase, 0.25);
    ev.set_ambient_phase(2.0);
    assert_eq!(ev.ambient_phase, 1.0);
    ev.set_ambient_phase(-1.0);
    assert_eq!(ev.ambient_phase, 0.0);
    ev.set_ambient_phase(f32::NAN);
    assert_eq!(ev.ambient_phase, 0.0);
    ev.set_ambient_phase(f32::INFINITY);
    assert_eq!(ev.ambient_phase, 0.0);
    ev.set_ambient_phase(f32::NEG_INFINITY);
    assert_eq!(ev.ambient_phase, 0.0);
}

#[test]
fn blink_dip_boundaries_and_monotonic_close() {
    assert_eq!(ParamEvaluator::blink_dip(0.0), 1.0);
    assert_eq!(ParamEvaluator::blink_dip(-0.5), 1.0);
    assert_eq!(ParamEvaluator::blink_dip(0.18), 1.0);
    assert_eq!(ParamEvaluator::blink_dip(100.0), 1.0);
    // Smoothstep quarters land at 0.5 and the midpoint fully closes.
    assert!(close(ParamEvaluator::blink_dip(0.045), 0.5));
    assert!(close(ParamEvaluator::blink_dip(0.09), 0.0));
    assert!(close(ParamEvaluator::blink_dip(0.135), 0.5));
    let early = ParamEvaluator::blink_dip(0.02);
    let later = ParamEvaluator::blink_dip(0.06);
    assert!(early > later && later > ParamEvaluator::blink_dip(0.09));
}

#[test]
fn eval_params_nonfinite_delta_no_advance_and_range_clamp() {
    let model = empty_model();
    let options = Live2dOptions {
        live2d_disable_focus: true,
        live2d_idle_animation_enabled: false,
        live2d_auto_blink_enabled: false,
        ..Live2dOptions::default()
    };
    let mut ev = ParamEvaluator {
        time_seconds: 7.0,
        ..ParamEvaluator::default()
    };
    let mut params = vec![
        row("ParamAngleX", -30.0, 30.0, -99.0),
        row("ParamBreath", 0.0, 1.0, 0.25),
    ];
    // Non-finite / negative delta does not advance time; params reset to
    // defaults and are clamped to the authored range.
    ev.eval_params(&model, &options, f32::NAN, &mut params);
    assert_eq!(ev.time_seconds, 7.0);
    assert_eq!(params[0].4, -30.0); // default -99 clamps up to floor -30
    assert_eq!(params[1].4, 0.25); // breath default kept (no idle motion)
    ev.eval_params(&model, &options, -5.0, &mut params);
    assert_eq!(ev.time_seconds, 7.0);
    ev.eval_params(&model, &options, f32::INFINITY, &mut params);
    assert_eq!(ev.time_seconds, 7.0);
    // Ceiling clamp: a value above max clamps down.
    let mut params = vec![row("ParamAngleX", -30.0, 30.0, 99.0)];
    ev.eval_params(&model, &options, 0.016, &mut params);
    assert_eq!(params[0].4, 30.0);
}

#[test]
fn motion_evaluate_missing_curve_none_and_point_only_holds() {
    let mut motion = Motion {
        duration: 1.0,
        is_loop: false,
        fps: 30.0,
        curves: std::collections::BTreeMap::new(),
    };
    motion.curves.insert(
        ("Parameter".to_string(), "ParamAngleX".to_string()),
        MotionCurve {
            target: "Parameter".to_string(),
            id: "ParamAngleX".to_string(),
            segments: vec![1.0, 4.0],
        },
    );
    // Point-only curve holds its value at any time.
    assert!(close(
        motion.evaluate("Parameter", "ParamAngleX", 0.0).unwrap(),
        4.0
    ));
    assert!(close(
        motion.evaluate("Parameter", "ParamAngleX", 99.0).unwrap(),
        4.0
    ));
    // Missing curve, wrong target, wrong id all return None.
    assert!(motion.evaluate("Parameter", "ParamMissing", 1.0).is_none());
    assert!(motion.evaluate("parameter", "ParamAngleX", 1.0).is_none());
    assert!(motion.evaluate("Parameter", "paramanglex", 1.0).is_none());
}
