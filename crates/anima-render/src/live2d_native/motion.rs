// SPDX-License-Identifier: MIT
//! Cubism `.motion3.json` curves, Live2D options, and the parameter
//! evaluator (idle motion, auto-blink, gaze smoothing, expression
//! blending, lip-sync) shared by the C ABI in [`super`].

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::model3::{ExpressionBlend, Live2dModel};

/// One animated parameter curve: `Segments` decoded into keyframes.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionCurve {
    /// Curve target (`Parameter` for parameter curves).
    pub target: String,
    /// Parameter id this curve drives.
    pub id: String,
    /// Raw decoded segments: the initial point followed by segment
    /// payloads (type tag first for each segment), as authored.
    pub segments: Vec<f32>,
}

/// One parsed `.motion3.json` motion.
#[derive(Debug, Clone, PartialEq)]
pub struct Motion {
    /// Motion length in seconds (`Meta.Duration`).
    pub duration: f32,
    /// Whether the motion loops (`Meta.Loop`).
    pub is_loop: bool,
    /// Frames per second (`Meta.Fps`); informational for evaluation.
    pub fps: f32,
    /// Parameter curves keyed by (target, id).
    pub curves: BTreeMap<(String, String), MotionCurve>,
}

impl Motion {
    /// Evaluate curve `(target, id)` at `time_seconds`, if authored.
    pub fn evaluate(&self, target: &str, id: &str, time_seconds: f32) -> Option<f32> {
        let curve = self.curves.get(&(target.to_string(), id.to_string()))?;
        evaluate_curve(&curve.segments, time_seconds)
    }
}

/// Parse one `.motion3.json` document.
pub fn parse_motion_json(bytes: &[u8]) -> Result<Motion> {
    let doc: serde_json::Value = serde_json::from_slice(bytes).context("parse .motion3.json")?;
    let meta = doc.get("Meta").cloned().unwrap_or(serde_json::Value::Null);
    let duration = meta.get("Duration").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let is_loop = meta.get("Loop").and_then(|v| v.as_bool()).unwrap_or(false);
    let fps = meta.get("Fps").and_then(|v| v.as_f64()).unwrap_or(30.0) as f32;

    let mut curves = BTreeMap::new();
    if let Some(list) = doc.get("Curves").and_then(|v| v.as_array()) {
        for entry in list {
            let target = entry
                .get("Target")
                .and_then(|v| v.as_str())
                .unwrap_or("Parameter")
                .to_string();
            let Some(id) = entry.get("Id").and_then(|v| v.as_str()) else {
                continue;
            };
            let segments: Vec<f32> = entry
                .get("Segments")
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|v| v.as_f64().map(|n| n as f32))
                        .collect()
                })
                .unwrap_or_default();
            if segments.len() >= 2 {
                curves.insert(
                    (target.clone(), id.to_string()),
                    MotionCurve {
                        target,
                        id: id.to_string(),
                        segments,
                    },
                );
            }
        }
    }
    Ok(Motion {
        duration,
        is_loop,
        fps,
        curves,
    })
}

/// Evaluate one Cubism curve segment stream at time `t`.
///
/// Layout: the initial point `(t0, v0)`, then segments each opening
/// with a type tag — `0` Linear `(t1, v1)`, `1` Bezier
/// `(c1t, c1v, c2t, c2v, t1, v1)`, `2` Stepped `(t1, v1)` holding the
/// previous value until `t1`, `3` InverseStepped `(t1, v1)` jumping to
/// `v1` immediately. Times before the first point clamp to `v0`; times
/// past the last point clamp to the last value.
pub fn evaluate_curve(segments: &[f32], t: f32) -> Option<f32> {
    if segments.len() < 2 {
        return None;
    }
    let mut prev_t = segments[0];
    let mut prev_v = segments[1];
    if t <= prev_t {
        return Some(prev_v);
    }
    let mut i = 2usize;
    while i < segments.len() {
        let kind = segments[i] as i32;
        i += 1;
        match kind {
            0 => {
                // Linear: (t1, v1)
                if i + 1 >= segments.len() {
                    break;
                }
                let (t1, v1) = (segments[i], segments[i + 1]);
                if t <= t1 {
                    let span = (t1 - prev_t).max(f32::EPSILON);
                    let k = ((t - prev_t) / span).clamp(0.0, 1.0);
                    return Some(prev_v + (v1 - prev_v) * k);
                }
                prev_t = t1;
                prev_v = v1;
                i += 2;
            }
            1 => {
                // Bezier: (c1t, c1v, c2t, c2v, t1, v1) — cubic Bezier in (t, v).
                if i + 5 > segments.len().saturating_sub(1) {
                    break;
                }
                let (c1t, c1v, c2t, c2v, t1, v1) = (
                    segments[i],
                    segments[i + 1],
                    segments[i + 2],
                    segments[i + 3],
                    segments[i + 4],
                    segments[i + 5],
                );
                if t <= t1 {
                    return Some(bezier_value(prev_t, prev_v, c1t, c1v, c2t, c2v, t1, v1, t));
                }
                prev_t = t1;
                prev_v = v1;
                i += 6;
            }
            2 => {
                // Stepped: hold prev_v until t1, then v1.
                if i + 1 >= segments.len() {
                    break;
                }
                let (t1, v1) = (segments[i], segments[i + 1]);
                if t < t1 {
                    return Some(prev_v);
                }
                prev_t = t1;
                prev_v = v1;
                i += 2;
            }
            3 => {
                // InverseStepped: v1 from the segment start.
                if i + 1 >= segments.len() {
                    break;
                }
                let (t1, v1) = (segments[i], segments[i + 1]);
                if t <= t1 {
                    return Some(v1);
                }
                prev_t = t1;
                prev_v = v1;
                i += 2;
            }
            _ => break,
        }
    }
    Some(prev_v)
}

/// Solve the cubic Bezier `(p0, c1, c2, p1)` parameter `u` for time `t`,
/// then evaluate its value component.
#[allow(clippy::too_many_arguments)]
fn bezier_value(
    t0: f32,
    v0: f32,
    c1t: f32,
    c1v: f32,
    c2t: f32,
    c2v: f32,
    t1: f32,
    v1: f32,
    t: f32,
) -> f32 {
    // Bisection: u in [0,1] with B_t(u) monotonic for authored curves.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        let bt = cubic(t0, c1t, c2t, t1, mid);
        if bt < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    cubic(v0, c1v, c2v, v1, 0.5 * (lo + hi))
}

/// Cubic Bezier component `B(u) = (1-u)^3*a + 3(1-u)^2 u*b + 3(1-u) u^2*c + u^3*d`.
fn cubic(a: f32, b: f32, c: f32, d: f32, u: f32) -> f32 {
    let w = 1.0 - u;
    w * w * w * a + 3.0 * w * w * u * b + 3.0 * w * u * u * c + u * u * u * d
}

// ---------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------

fn default_follow_speed() -> f32 {
    0.5
}

fn default_true() -> bool {
    true
}

/// Live2D options parsed from the camelCase JSON the settings layer
/// sends (`live2dDisableFocus`, ...). Defaults mirror `Live2dSettings`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Live2dOptions {
    /// Disable focus/gaze tracking entirely.
    pub live2d_disable_focus: bool,
    /// Gaze damping factor, clamped to `0.0..=1.0` on evaluation.
    #[serde(default = "default_follow_speed")]
    pub live2d_follow_speed: f32,
    /// Whether the idle animation loop runs.
    #[serde(default = "default_true")]
    pub live2d_idle_animation_enabled: bool,
    /// Whether natural auto-blink runs.
    #[serde(default = "default_true")]
    pub live2d_auto_blink_enabled: bool,
    /// Force auto-blink even over an authored blink motion.
    pub live2d_force_auto_blink_enabled: bool,
    /// Whether a soft drop shadow is composited.
    #[serde(default = "default_true")]
    pub live2d_shadow_enabled: bool,
    /// Maximum render frames per second; 0 means unlimited.
    pub live2d_max_fps: u32,
}

impl Default for Live2dOptions {
    fn default() -> Self {
        Self {
            live2d_disable_focus: false,
            live2d_follow_speed: 0.5,
            live2d_idle_animation_enabled: true,
            live2d_auto_blink_enabled: true,
            live2d_force_auto_blink_enabled: false,
            live2d_shadow_enabled: true,
            live2d_max_fps: 0,
        }
    }
}

impl Live2dOptions {
    /// Parse options JSON; `None`/empty yields the defaults.
    pub fn from_json(options_json: Option<&str>) -> Result<Self> {
        let Some(raw) = options_json else {
            return Ok(Self::default());
        };
        let raw = raw.trim();
        if raw.is_empty() {
            return Ok(Self::default());
        }
        let mut options: Self = serde_json::from_str(raw).context("parse live2d options json")?;
        options.live2d_follow_speed = options.live2d_follow_speed.clamp(0.0, 1.0);
        Ok(options)
    }

    /// Whether the drop shadow pass should composite.
    pub fn shadow_enabled(&self) -> bool {
        self.live2d_shadow_enabled
    }
}

// ---------------------------------------------------------------------------
// Parameter evaluation
// ---------------------------------------------------------------------------

/// Mutable evaluator state carried across `eval_params` calls.
#[derive(Debug, Clone)]
pub struct ParamEvaluator {
    /// Elapsed evaluation time in seconds.
    pub time_seconds: f32,
    /// Seconds since the last blink started.
    pub time_since_blink: f32,
    /// Current blink dip multiplier in `0.0..=1.0` (1 = eyes open).
    pub blink_factor: f32,
    /// Seconds since the current expression started fading back to neutral.
    pub expression_fade_out_elapsed: f32,
    /// `true` while an expression is fading out.
    pub expression_fading_out: bool,
    /// Smoothed gaze targets `(AngleX, AngleY, EyeBallX, EyeBallY, BodyAngleX)`.
    pub gaze_smoothed: [f32; 5],
    /// Lip-sync weight in `0.0..=large` (`set_lip_sync`).
    pub lip_sync_weight: f32,
    /// Active emotion tag (lower-cased; `"neutral"`/empty = none).
    pub emotion_tag: String,
    /// Emotion intensity in `0.0..=1.0`.
    pub emotion_intensity: f32,
    /// Ambient phase in `0.0..=1.0` cycles (`set_ambient_phase`).
    pub ambient_phase: f32,
    /// Expression fade weight toward the active expression.
    pub expression_weight: f32,
}

impl Default for ParamEvaluator {
    fn default() -> Self {
        Self {
            time_seconds: 0.0,
            time_since_blink: 0.0,
            blink_factor: 1.0,
            expression_fade_out_elapsed: 0.0,
            expression_fading_out: false,
            gaze_smoothed: [0.0; 5],
            lip_sync_weight: 0.0,
            emotion_tag: String::new(),
            emotion_intensity: 0.0,
            ambient_phase: 0.0,
            expression_weight: 0.0,
        }
    }
}

impl ParamEvaluator {
    /// Record a continuous mouth-open weight.
    pub fn set_lip_sync(&mut self, weight: f32) {
        self.lip_sync_weight = if weight.is_finite() {
            weight.max(0.0)
        } else {
            0.0
        };
    }

    /// Record an emotion cue tag and intensity.
    pub fn set_emotion(&mut self, tag: &str, intensity: f32) {
        self.emotion_tag = tag.trim().to_lowercase();
        self.emotion_intensity = if intensity.is_finite() {
            intensity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if self.emotion_tag == "neutral" || self.emotion_tag.is_empty() {
            self.expression_fading_out = true;
            self.expression_fade_out_elapsed = 0.0;
        } else {
            self.expression_fading_out = false;
        }
    }

    /// Record the continuous ambient phase (`0.0..=1.0`).
    pub fn set_ambient_phase(&mut self, phase: f32) {
        self.ambient_phase = if phase.is_finite() {
            phase.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    /// Blink dip multiplier at `time_since_blink` seconds: 1 outside the
    /// blink, dipping to 0 mid-blink over a ~0.18s close/open cycle.
    pub fn blink_dip(time_since_blink: f32) -> f32 {
        const BLINK_DURATION: f32 = 0.18;
        if time_since_blink < 0.0 || time_since_blink >= BLINK_DURATION {
            return 1.0;
        }
        let half = BLINK_DURATION * 0.5;
        if time_since_blink < half {
            // Smooth close: 1 -> 0.
            let k = time_since_blink / half;
            let s = k * k * (3.0 - 2.0 * k);
            (1.0 - s).clamp(0.0, 1.0)
        } else {
            // Smooth open: 0 -> 1.
            let k = (time_since_blink - half) / half;
            let s = k * k * (3.0 - 2.0 * k);
            s.clamp(0.0, 1.0)
        }
    }

    /// Natural blink interval (~3.5s), shortened/jittered by time.
    const BLINK_INTERVAL: f32 = 3.5;

    /// Advance the evaluator by `delta_seconds` and write every
    /// parameter (reset to defaults first) into `params`.
    ///
    /// `params` holds `(id, min, max, default, out_value)` rows; the
    /// last element of each row is written in place.
    pub fn eval_params(
        &mut self,
        model: &Live2dModel,
        options: &Live2dOptions,
        delta_seconds: f32,
        params: &mut [(String, f32, f32, f32, f32)],
    ) {
        let delta = if delta_seconds.is_finite() && delta_seconds > 0.0 {
            delta_seconds
        } else {
            0.0
        };
        self.time_seconds += delta;

        // 1. Reset to defaults.
        for row in params.iter_mut() {
            row.4 = row.3;
        }

        // 2. Idle motion (looped) + breath.
        if options.live2d_idle_animation_enabled {
            if let Some(motion) = &model.idle_motion {
                let t = motion_time(motion.duration, motion.is_loop, self.time_seconds);
                for row in params.iter_mut() {
                    if let Some(value) = motion.evaluate("Parameter", &row.0.clone(), t) {
                        row.4 = value;
                    }
                }
            }
            self.apply_breath(params);
        }

        // 3. Focus/gaze smoothing (ambient gaze targets).
        if !options.live2d_disable_focus {
            self.apply_gaze(options, params);
        }

        // 4. Emotion expression blending.
        self.apply_expression(model, delta, params);

        // 5. Auto-blink (after expression so a blink reads over it,
        //    but force mode still respects an explicit emotion? No:
        //    force overrides, normal multiplies).
        self.apply_blink(model, options, delta, params);

        // 6. Lip-sync LAST: speech mouth-open is never zeroed by an
        //    expression or motion authored earlier in the chain.
        self.apply_lip_sync(model, params);

        // 7. Clamp every parameter to its authored range.
        for row in params.iter_mut() {
            row.4 = row.4.clamp(row.1, row.2);
        }
    }

    /// Subtle `ParamBreath` oscillation from the ambient phase (or time).
    fn apply_breath(&self, params: &mut [(String, f32, f32, f32, f32)]) {
        // Prefer ambient_phase (0..1 cycle) when set; fall back to time
        // so breath still moves without an external phase driver.
        let cycle_time = if self.ambient_phase > 0.0 {
            self.ambient_phase * 4.0
        } else {
            self.time_seconds
        };
        let breath = 0.5 + 0.5 * (cycle_time * std::f32::consts::TAU / 4.0).sin();
        for row in params.iter_mut() {
            if row.0 == "ParamBreath" {
                row.4 = breath.clamp(row.1, row.2);
            }
        }
    }

    /// Damp `AngleX/Y`, `EyeBallX/Y`, `BodyAngleX` toward a subtle
    /// ambient gaze wander at `follow_speed`.
    fn apply_gaze(&mut self, options: &Live2dOptions, params: &mut [(String, f32, f32, f32, f32)]) {
        let speed = options.live2d_follow_speed.clamp(0.0, 1.0);
        // Ambient wander: slow sines, different periods per axis.
        let t = self.time_seconds;
        let targets = [
            6.0 * (t * 0.35).sin(),
            4.0 * (t * 0.27 + 1.3).sin(),
            0.5 * (t * 0.35).sin(),
            0.35 * (t * 0.27 + 1.3).sin(),
            3.0 * (t * 0.21 + 0.6).sin(),
        ];
        let ids = [
            "ParamAngleX",
            "ParamAngleY",
            "ParamEyeBallX",
            "ParamEyeBallY",
            "ParamBodyAngleX",
        ];
        // Damping: follow_speed=0 keeps defaults (factor 0 except a
        // tiny drift so idle models still breathe subtly); 1 snaps.
        let factor = if speed <= 0.0 {
            0.0
        } else {
            // Frame-rate independent-ish exponential damp.
            1.0 - (-speed * 8.0).exp()
        };
        for (index, id) in ids.iter().enumerate() {
            self.gaze_smoothed[index] += (targets[index] - self.gaze_smoothed[index]) * factor;
            if let Some(row) = params.iter_mut().find(|row| row.0 == *id) {
                // Blend: keep any idle-motion value and nudge toward gaze.
                row.4 += self.gaze_smoothed[index] * (0.25 + 0.75 * speed);
            }
        }
    }

    /// Fade the active expression in/out and apply its parameters.
    fn apply_expression(
        &mut self,
        model: &Live2dModel,
        delta: f32,
        params: &mut [(String, f32, f32, f32, f32)],
    ) {
        let active = model.expression_for_tag(&self.emotion_tag);
        let has_active = active.is_some();
        if has_active {
            let expr = active.unwrap();
            let fade_in = if expr.fade_in_time > 0.0 {
                expr.fade_in_time
            } else {
                0.3
            };
            if delta > 0.0 {
                self.expression_weight = (self.expression_weight + delta / fade_in).clamp(0.0, 1.0);
            }
        } else if self.expression_weight > 0.0 {
            // Fading out toward neutral: use the outgoing expression's
            // fade-out if we still know it, else 0.3s.
            let fade_out = 0.3f32;
            if delta > 0.0 {
                self.expression_weight =
                    (self.expression_weight - delta / fade_out).clamp(0.0, 1.0);
            }
            self.expression_fade_out_elapsed += delta;
        }

        if self.expression_weight <= 0.0 {
            return;
        }
        let Some(expr) = active else {
            return;
        };
        let weight = self.expression_weight * self.emotion_intensity.max(0.0);
        if weight <= 0.0 {
            return;
        }
        for param in &expr.parameters {
            let Some(row) = params.iter_mut().find(|row| row.0 == param.id) else {
                continue;
            };
            match param.blend {
                ExpressionBlend::Add => {
                    row.4 += param.value * weight;
                }
                ExpressionBlend::Multiply => {
                    row.4 *= 1.0 + (param.value - 1.0) * weight;
                }
                ExpressionBlend::Overwrite => {
                    row.4 += (param.value - row.4) * weight;
                }
            }
        }
    }

    /// Natural blink: dip eye-open parameters on a ~3.5s cadence.
    fn apply_blink(
        &mut self,
        model: &Live2dModel,
        options: &Live2dOptions,
        delta: f32,
        params: &mut [(String, f32, f32, f32, f32)],
    ) {
        if !options.live2d_auto_blink_enabled && !options.live2d_force_auto_blink_enabled {
            self.blink_factor = 1.0;
            return;
        }
        // The blink dip occupies the first ~0.18s of each ~3.5s
        // cycle; subtract the interval when the cycle wraps so
        // `time_since_blink` also names the intra-blink offset.
        self.time_since_blink += delta;
        if self.time_since_blink >= Self::BLINK_INTERVAL {
            self.time_since_blink -= Self::BLINK_INTERVAL;
        }
        self.blink_factor = Self::blink_dip(self.time_since_blink);
        if self.blink_factor >= 1.0 {
            return;
        }
        let force = options.live2d_force_auto_blink_enabled;
        for row in params.iter_mut() {
            if model.eye_blink_params.iter().any(|id| id == &row.0) {
                if force {
                    row.4 = row.3 * self.blink_factor;
                } else {
                    row.4 *= self.blink_factor;
                }
            }
        }
    }

    /// Drive mouth-open parameters from the lip-sync weight.
    fn apply_lip_sync(&self, model: &Live2dModel, params: &mut [(String, f32, f32, f32, f32)]) {
        if self.lip_sync_weight <= 0.0 {
            return;
        }
        for row in params.iter_mut() {
            if model.lip_sync_params.iter().any(|id| id == &row.0) {
                row.4 = row.4.max(self.lip_sync_weight).clamp(row.1, row.2);
            }
        }
    }
}

/// Motion playhead: looped modulo `duration`, else clamped to the end.
pub fn motion_time(duration: f32, is_loop: bool, time_seconds: f32) -> f32 {
    if duration <= 0.0 {
        return 0.0;
    }
    if is_loop {
        time_seconds.rem_euclid(duration)
    } else {
        time_seconds.min(duration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live2d_native::model3::{Expression, ExpressionBlend, ExpressionParam};

    /// Build a model fixture with one expression and no idle motion.
    fn fixture_model() -> Live2dModel {
        let mut map = std::collections::HashMap::new();
        map.insert(
            "happy".to_string(),
            Expression {
                name: "Happy".to_string(),
                fade_in_time: 0.3,
                fade_out_time: 0.3,
                parameters: vec![
                    ExpressionParam {
                        id: "ParamMouthOpenY".into(),
                        value: 0.5,
                        blend: ExpressionBlend::Add,
                    },
                    ExpressionParam {
                        id: "ParamAngleX".into(),
                        value: 2.0,
                        blend: ExpressionBlend::Multiply,
                    },
                    ExpressionParam {
                        id: "ParamEyeLOpen".into(),
                        value: 0.25,
                        blend: ExpressionBlend::Overwrite,
                    },
                ],
            },
        );
        Live2dModel {
            moc_bytes: vec![1],
            textures: Vec::new(),
            expressions: map,
            idle_motion: None,
            lip_sync_params: vec!["ParamMouthOpenY".into()],
            eye_blink_params: vec!["ParamEyeLOpen".into(), "ParamEyeROpen".into()],
        }
    }

    /// One param row: (id, min, max, default, value).
    fn row(id: &str, min: f32, max: f32, def: f32) -> (String, f32, f32, f32, f32) {
        (id.to_string(), min, max, def, def)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn linear_segment_interpolates_and_clamps() {
        // (0,0) -> linear (2,10)
        let segs = vec![0.0, 0.0, 0.0, 2.0, 10.0];
        assert!(close(evaluate_curve(&segs, -1.0).unwrap(), 0.0));
        assert!(close(evaluate_curve(&segs, 0.0).unwrap(), 0.0));
        assert!(close(evaluate_curve(&segs, 1.0).unwrap(), 5.0));
        assert!(close(evaluate_curve(&segs, 2.0).unwrap(), 10.0));
        assert!(close(evaluate_curve(&segs, 9.0).unwrap(), 10.0));
    }

    #[test]
    fn bezier_segment_evaluates_cubic() {
        // Segments: type 1, then (c1t,c1v)=(1,0), (c2t,c2v)=(2,10),
        // (t1,v1)=(3,10). At t=1.5, u=0.5:
        // B_t(0.5)=0.375*0+0.375*1+0.375*2+0.125*3=1.5 exactly,
        // B_v(0.5)=0.375*0+0.375*0+0.375*10+0.125*10=5.0.
        let segs = vec![0.0, 0.0, 1.0, 1.0, 0.0, 2.0, 10.0, 3.0, 10.0];
        assert!(close(evaluate_curve(&segs, 0.0).unwrap(), 0.0));
        assert!(close(evaluate_curve(&segs, 1.5).unwrap(), 5.0));
        assert!(close(evaluate_curve(&segs, 3.0).unwrap(), 10.0));
    }

    #[test]
    fn stepped_holds_then_jumps() {
        // (0, 2) stepped -> (1, 8)
        let segs = vec![0.0, 2.0, 2.0, 1.0, 8.0];
        assert!(close(evaluate_curve(&segs, 0.5).unwrap(), 2.0));
        assert!(close(evaluate_curve(&segs, 1.0).unwrap(), 8.0));
        assert!(close(evaluate_curve(&segs, 2.0).unwrap(), 8.0));
    }

    #[test]
    fn inverse_stepped_jumps_immediately() {
        // (0, 2) inverse-stepped -> (1, 8): already 8 right after 0.
        let segs = vec![0.0, 2.0, 3.0, 1.0, 8.0];
        assert!(close(evaluate_curve(&segs, 0.001).unwrap(), 8.0));
        assert!(close(evaluate_curve(&segs, 0.5).unwrap(), 8.0));
        assert!(close(evaluate_curve(&segs, 1.0).unwrap(), 8.0));
    }

    #[test]
    fn chained_segments_continue_from_last_point() {
        // (0,0) linear (1,10) stepped (2,20): at 1.5 holds 10.
        let segs = vec![0.0, 0.0, 0.0, 1.0, 10.0, 2.0, 2.0, 20.0];
        assert!(close(evaluate_curve(&segs, 0.5).unwrap(), 5.0));
        assert!(close(evaluate_curve(&segs, 1.5).unwrap(), 10.0));
        assert!(close(evaluate_curve(&segs, 2.0).unwrap(), 20.0));
    }

    #[test]
    fn parse_motion_json_reads_meta_and_curves() {
        let bytes = br#"{
            "Version": 3,
            "Meta": {"Duration": 2.5, "Loop": true, "Fps": 60.0},
            "Curves": [
                {"Target":"Parameter","Id":"ParamAngleX","Segments":[0,0,0,2.5,10]}
            ]
        }"#;
        let motion = parse_motion_json(bytes).unwrap();
        assert_eq!(motion.duration, 2.5);
        assert!(motion.is_loop);
        assert_eq!(motion.fps, 60.0);
        assert!(close(
            motion.evaluate("Parameter", "ParamAngleX", 1.25).unwrap(),
            5.0
        ));
        assert!(motion.evaluate("Parameter", "Nope", 1.0).is_none());
    }

    #[test]
    fn options_defaults_and_clamped_follow_speed() {
        let opts = Live2dOptions::from_json(None).unwrap();
        assert!(!opts.live2d_disable_focus);
        assert_eq!(opts.live2d_follow_speed, 0.5);
        assert!(opts.live2d_idle_animation_enabled);
        assert!(opts.live2d_auto_blink_enabled);
        assert!(!opts.live2d_force_auto_blink_enabled);
        assert!(opts.live2d_shadow_enabled);
        assert_eq!(opts.live2d_max_fps, 0);

        let opts = Live2dOptions::from_json(Some(
            r#"{"live2dFollowSpeed": 7.0, "live2dDisableFocus": true, "live2dMaxFps": 60}"#,
        ))
        .unwrap();
        assert_eq!(opts.live2d_follow_speed, 1.0);
        assert!(opts.live2d_disable_focus);
        assert_eq!(opts.live2d_max_fps, 60);

        let opts = Live2dOptions::from_json(Some("{}")).unwrap();
        assert_eq!(opts.live2d_follow_speed, 0.5);
        assert!(opts.live2d_auto_blink_enabled);
    }

    #[test]
    fn expression_add_multiply_overwrite_blend() {
        let model = fixture_model();
        let mut ev = ParamEvaluator::default();
        ev.set_emotion("HAPPY", 1.0);
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        let mut params = vec![
            row("ParamMouthOpenY", 0.0, 1.0, 0.0),
            row("ParamAngleX", -30.0, 30.0, 10.0),
            row("ParamEyeLOpen", 0.0, 1.0, 1.0),
        ];
        // One 0.3s+ step saturates the fade-in.
        ev.eval_params(&model, &options, 1.0, &mut params);
        assert!(close(params[0].4, 0.5), "add: {}", params[0].4);
        assert!(close(params[1].4, 20.0), "multiply x2: {}", params[1].4);
        assert!(close(params[2].4, 0.25), "overwrite: {}", params[2].4);
    }

    #[test]
    fn neutral_clears_expression_after_fade_out() {
        let model = fixture_model();
        let mut ev = ParamEvaluator::default();
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        ev.set_emotion("happy", 1.0);
        let mut params = vec![row("ParamMouthOpenY", 0.0, 1.0, 0.0)];
        ev.eval_params(&model, &options, 1.0, &mut params);
        assert!(close(params[0].4, 0.5));
        ev.set_emotion("neutral", 0.0);
        ev.eval_params(&model, &options, 1.0, &mut params);
        // Weight faded to 0, back at default.
        assert!(close(params[0].4, 0.0), "neutral: {}", params[0].4);
    }

    #[test]
    fn lip_sync_wins_over_expression() {
        let model = fixture_model();
        let mut ev = ParamEvaluator::default();
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        ev.set_emotion("happy", 1.0);
        ev.set_lip_sync(0.9);
        let mut params = vec![row("ParamMouthOpenY", 0.0, 1.0, 0.0)];
        ev.eval_params(&model, &options, 1.0, &mut params);
        // Expression Add would give 0.5; lip-sync max() raises to 0.9.
        assert!(close(params[0].4, 0.9), "lip sync: {}", params[0].4);
        // And never below the expression result:
        ev.set_lip_sync(0.1);
        ev.eval_params(&model, &options, 1.0, &mut params);
        assert!(close(params[0].4, 0.5), "keeps expression: {}", params[0].4);
    }

    #[test]
    fn auto_blink_dips_eye_open_params() {
        let model = fixture_model();
        let mut ev = ParamEvaluator::default();
        let options = Live2dOptions {
            live2d_disable_focus: true,
            ..Live2dOptions::default()
        };
        let mut params = vec![
            row("ParamEyeLOpen", 0.0, 1.0, 1.0),
            row("ParamEyeROpen", 0.0, 1.0, 1.0),
        ];
        // Blink dips at 0.09s into each 3.5s cycle; advance to
        // 3.5 + 0.09 so the wrapped offset lands mid-blink.
        ev.time_since_blink = 3.5;
        ev.eval_params(&model, &options, 0.09, &mut params);
        assert!(params[0].4 < 0.5, "blink dips: {}", params[0].4);
        assert!(params[1].4 < 0.5);
        // Mid-blink the eyes are fully closed.
        assert!(ParamEvaluator::blink_dip(0.09) < 0.1);
        assert_eq!(ParamEvaluator::blink_dip(1.0), 1.0);
        assert_eq!(ParamEvaluator::blink_dip(0.18), 1.0);
    }

    #[test]
    fn force_blink_overrides_expression_eye_value() {
        let model = fixture_model();
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_force_auto_blink_enabled: true,
            ..Live2dOptions::default()
        };
        // Without a blink dip, the expression overwrite stands (0.25).
        let mut ev = ParamEvaluator::default();
        ev.set_emotion("happy", 1.0);
        let mut plain = vec![row("ParamEyeLOpen", 0.0, 1.0, 1.0)];
        ev.eval_params(&model, &options, 1.0, &mut plain);
        assert!(close(plain[0].4, 0.25), "expression: {}", plain[0].4);
        // Mid-blink (0.09s past the 3.5s mark), force mode replaces
        // the expression value with default * dip instead of
        // multiplying the expression result.
        let mut ev2 = ParamEvaluator::default();
        ev2.set_emotion("happy", 1.0);
        ev2.eval_params(&model, &options, 0.3, &mut plain);
        ev2.time_since_blink = 3.5;
        let dip = ParamEvaluator::blink_dip(0.09);
        let mut forced = vec![row("ParamEyeLOpen", 0.0, 1.0, 1.0)];
        ev2.eval_params(&model, &options, 0.09, &mut forced);
        assert!(
            close(forced[0].4, dip),
            "force uses default*dip: {}, dip {dip}",
            forced[0].4
        );
    }

    #[test]
    fn disable_focus_suppresses_gaze_drift() {
        let model = fixture_model();
        let mut ev = ParamEvaluator {
            time_seconds: 10.0,
            ..ParamEvaluator::default()
        };
        let opts_on = Live2dOptions::default();
        let opts_off = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };

        let mut p_on = vec![row("ParamAngleX", -30.0, 30.0, 0.0)];
        let mut p_off = vec![row("ParamAngleX", -30.0, 30.0, 0.0)];
        ev.eval_params(&model, &opts_on, 0.016, &mut p_on);
        let mut ev2 = ParamEvaluator {
            time_seconds: 10.0,
            ..ParamEvaluator::default()
        };
        ev2.eval_params(&model, &opts_off, 0.016, &mut p_off);
        assert_eq!(p_off[0].4, 0.0, "disabled focus holds default");
        assert_ne!(p_on[0].4, 0.0, "gaze drifts when focus enabled");
    }

    #[test]
    fn follow_speed_zero_holds_gaze_at_zero() {
        let model = fixture_model();
        let mut ev = ParamEvaluator {
            time_seconds: 5.0,
            ..ParamEvaluator::default()
        };
        let options = Live2dOptions {
            live2d_follow_speed: 0.0,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        let mut params = vec![row("ParamAngleX", -30.0, 30.0, 0.0)];
        ev.eval_params(&model, &options, 0.016, &mut params);
        assert!(close(params[0].4, 0.0));
    }

    #[test]
    fn idle_motion_loops_and_clamps() {
        let mut model = fixture_model();
        let bytes = br#"{"Meta":{"Duration":2.0,"Loop":true,"Fps":30},
            "Curves":[{"Target":"Parameter","Id":"ParamAngleX","Segments":[0,0,0,2,10]}]}"#;
        model.idle_motion = Some(parse_motion_json(bytes).unwrap());
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        let mut ev = ParamEvaluator::default();
        let mut params = vec![row("ParamAngleX", -30.0, 30.0, -99.0)];
        // t=1 -> 5.0; t=3 loops to t=1 -> 5.0 again.
        ev.eval_params(&model, &options, 1.0, &mut params);
        assert!(close(params[0].4, 5.0));
        ev.eval_params(&model, &options, 2.0, &mut params);
        assert!(close(params[0].4, 5.0), "looped: {}", params[0].4);
        // Idle disabled -> default (clamped to -30).
        let off = Live2dOptions {
            live2d_idle_animation_enabled: false,
            ..options.clone()
        };
        let mut ev2 = ParamEvaluator::default();
        ev2.eval_params(&model, &off, 1.0, &mut params);
        assert!(close(params[0].4, -30.0));
    }

    #[test]
    fn params_clamped_to_authored_range() {
        let model = fixture_model();
        let mut ev = ParamEvaluator::default();
        ev.set_lip_sync(5.0);
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        let mut params = vec![row("ParamMouthOpenY", 0.0, 1.0, 0.0)];
        ev.eval_params(&model, &options, 0.016, &mut params);
        assert_eq!(params[0].4, 1.0);
    }

    #[test]
    fn motion_time_loops_or_clamps() {
        assert_eq!(motion_time(2.0, true, 5.0), 1.0);
        assert_eq!(motion_time(2.0, false, 5.0), 2.0);
        assert_eq!(motion_time(0.0, true, 5.0), 0.0);
    }

    #[test]
    fn breath_driven_by_ambient_phase_when_idle_enabled() {
        let model = fixture_model();
        let mut ev = ParamEvaluator::default();
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        let mut params = vec![row("ParamBreath", 0.0, 1.0, 0.0)];
        ev.set_ambient_phase(0.25);
        ev.eval_params(&model, &options, 0.016, &mut params);
        // phase 0.25 -> cycle_time 1.0 -> sin(pi/2)=1 -> breath 1.0.
        assert!(close(params[0].4, 1.0), "breath: {}", params[0].4);
        // Idle disabled -> breath not applied, stays default.
        let off = Live2dOptions {
            live2d_idle_animation_enabled: false,
            ..options.clone()
        };
        let mut ev2 = ParamEvaluator::default();
        ev2.set_ambient_phase(0.25);
        ev2.eval_params(&model, &off, 0.016, &mut params);
        assert!(close(params[0].4, 0.0));
    }

    #[test]
    fn inverse_stepped_clamps_before_start_and_chained_segments() {
        // Non-zero start (t0=1, v0=2): before t0 clamps to v0.
        let segs = vec![1.0, 2.0, 3.0, 3.0, 8.0];
        assert!(close(evaluate_curve(&segs, 0.0).unwrap(), 2.0));
        assert!(close(evaluate_curve(&segs, 0.001).unwrap(), 2.0));
        // Chained across the inverse-step boundary: at t1 the value is
        // still v1, then the following linear segment continues from it.
        let chained = vec![0.0, 2.0, 3.0, 1.0, 8.0, 0.0, 2.0, 12.0];
        assert!(close(evaluate_curve(&chained, 0.5).unwrap(), 8.0));
        assert!(close(evaluate_curve(&chained, 1.5).unwrap(), 10.0));
        assert!(close(evaluate_curve(&chained, 5.0).unwrap(), 12.0));
    }

    #[test]
    fn non_looping_motion_clamps_at_duration() {
        let mut model = fixture_model();
        let bytes = br#"{"Meta":{"Duration":2.0,"Loop":false,"Fps":30},
            "Curves":[{"Target":"Parameter","Id":"ParamAngleX","Segments":[0,0,0,2,10]}]}"#;
        model.idle_motion = Some(parse_motion_json(bytes).unwrap());
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        let mut ev = ParamEvaluator::default();
        let mut params = vec![row("ParamAngleX", -30.0, 30.0, -99.0)];
        // t=3 past the 2s duration: a non-looping motion holds its end
        // value (10) instead of wrapping like the looping test above.
        ev.eval_params(&model, &options, 3.0, &mut params);
        assert!(close(params[0].4, 10.0), "clamped end: {}", params[0].4);
    }

    #[test]
    fn malformed_options_json_is_rejected_loudly() {
        // `from_json` propagates parse failures (the C ABI maps them to
        // a nonzero `set_options` result); it must never silently
        // substitute defaults for garbage input.
        assert!(Live2dOptions::from_json(Some("{ not json")).is_err());
        assert!(Live2dOptions::from_json(Some(r#"{"live2dFollowSpeed": "fast"}"#)).is_err());
        // Negative follow speed clamps to the 0 floor (the 7.0 ceiling
        // case is covered by `options_defaults_and_clamped_follow_speed`).
        let opts = Live2dOptions::from_json(Some(r#"{"live2dFollowSpeed": -3.0}"#)).unwrap();
        assert_eq!(opts.live2d_follow_speed, 0.0);
    }

    #[test]
    fn blink_disabled_holds_eye_open_through_blink_window() {
        let model = fixture_model();
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        let mut ev = ParamEvaluator {
            time_since_blink: 3.5,
            ..ParamEvaluator::default()
        };
        let mut params = vec![row("ParamEyeLOpen", 0.0, 1.0, 1.0)];
        ev.eval_params(&model, &options, 0.09, &mut params);
        assert!(close(params[0].4, 1.0), "no blink dip: {}", params[0].4);
        assert_eq!(ev.blink_factor, 1.0);
    }

    #[test]
    fn follow_speed_full_snaps_gaze_toward_target() {
        let model = fixture_model();
        // followSpeed 1.0: the damping factor is 1-exp(-8) ~ 1, so one
        // step lands the smoothed gaze essentially on the ambient
        // target (vs 0.0, covered by `follow_speed_zero_holds_gaze_at_zero`).
        let mut ev = ParamEvaluator {
            time_seconds: 5.0,
            ..ParamEvaluator::default()
        };
        let options = Live2dOptions {
            live2d_follow_speed: 1.0,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        let mut params = vec![row("ParamAngleX", -30.0, 30.0, 0.0)];
        ev.eval_params(&model, &options, 0.016, &mut params);
        let target = 6.0 * (5.016f32 * 0.35).sin();
        assert!(
            (ev.gaze_smoothed[0] - target).abs() < 0.01,
            "smoothed {} vs target {target}",
            ev.gaze_smoothed[0]
        );
        assert!(params[0].4.abs() > 0.1, "gaze moved: {}", params[0].4);
    }

    #[test]
    fn force_blink_overrides_motion_driven_eye_open() {
        let mut model = fixture_model();
        // Idle motion drives the eye fully open (1.0) for the whole
        // duration; mid-blink the force mode must replace that with
        // default * dip, proving the override beats motion too.
        let bytes = br#"{"Meta":{"Duration":5.0,"Loop":true,"Fps":30},
            "Curves":[{"Target":"Parameter","Id":"ParamEyeLOpen","Segments":[0,1,0,5,1]}]}"#;
        model.idle_motion = Some(parse_motion_json(bytes).unwrap());
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_force_auto_blink_enabled: true,
            ..Live2dOptions::default()
        };
        let mut ev = ParamEvaluator {
            time_since_blink: 3.5,
            ..ParamEvaluator::default()
        };
        let mut params = vec![row("ParamEyeLOpen", 0.0, 1.0, 0.8)];
        ev.eval_params(&model, &options, 0.09, &mut params);
        let dip = ParamEvaluator::blink_dip(0.09);
        assert!(
            close(params[0].4, 0.8 * dip),
            "force default*dip {} vs {}",
            params[0].4,
            0.8 * dip
        );
        assert!(params[0].4 < 0.5, "motion 1.0 overridden: {}", params[0].4);
    }

    #[test]
    fn expression_fades_in_partially_then_empty_tag_clears() {
        let model = fixture_model();
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        // Happy fade-in is 0.3s: a 0.15s step applies half weight, so
        // the Add mouth param lands at 0.25 (not the saturated 0.5).
        let mut ev = ParamEvaluator::default();
        ev.set_emotion("happy", 1.0);
        let mut params = vec![row("ParamMouthOpenY", 0.0, 1.0, 0.0)];
        ev.eval_params(&model, &options, 0.15, &mut params);
        assert!(close(params[0].4, 0.25), "half fade-in: {}", params[0].4);
        // An empty tag fades the expression out like `neutral`.
        ev.set_emotion("happy", 1.0);
        ev.eval_params(&model, &options, 0.3, &mut params);
        assert!(close(params[0].4, 0.5), "saturated: {}", params[0].4);
        ev.set_emotion("", 0.0);
        ev.eval_params(&model, &options, 1.0, &mut params);
        assert!(
            close(params[0].4, 0.0),
            "empty tag cleared: {}",
            params[0].4
        );
    }

    #[test]
    fn lip_sync_never_below_expression_when_expression_opens_more() {
        let model = fixture_model();
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        // Expression Add gives 0.5; a smaller lip-sync weight (0.1)
        // must not drag it down: lip-sync applies max(), after the
        // expression, so 0.5 stands (inverse of `lip_sync_wins...`).
        let mut ev = ParamEvaluator::default();
        ev.set_emotion("happy", 1.0);
        ev.set_lip_sync(0.1);
        let mut params = vec![row("ParamMouthOpenY", 0.0, 1.0, 0.0)];
        ev.eval_params(&model, &options, 1.0, &mut params);
        assert!(close(params[0].4, 0.5), "expression held: {}", params[0].4);
    }

    #[test]
    fn params_clamped_to_range_floor() {
        let model = fixture_model();
        let options = Live2dOptions {
            live2d_disable_focus: true,
            live2d_auto_blink_enabled: false,
            ..Live2dOptions::default()
        };
        // Default below the authored floor still clamps up on eval
        // (ceiling case: `params_clamped_to_authored_range`).
        let mut ev = ParamEvaluator::default();
        let mut params = vec![row("ParamAngleX", -30.0, 30.0, -99.0)];
        ev.eval_params(&model, &options, 0.016, &mut params);
        assert_eq!(params[0].4, -30.0);
    }

    #[test]
    fn empty_segments_and_truncated_curves_are_safe() {
        assert!(evaluate_curve(&[], 1.0).is_none());
        assert!(evaluate_curve(&[0.0], 1.0).is_none());
        // Truncated linear payload: falls back to last complete value.
        assert!(close(
            evaluate_curve(&[0.0, 3.0, 0.0, 1.0], 5.0).unwrap(),
            3.0
        ));
    }
}

#[cfg(test)]
mod tdd_w153_tests {
    use super::*;

    fn w153_close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn w153_evaluate_curve_empty_short_and_point_only() {
        assert!(evaluate_curve(&[], 0.0).is_none());
        assert!(evaluate_curve(&[2.0], 2.0).is_none());
        // A lone initial point holds its value at every time.
        let point_only = [2.0, 7.0];
        assert!(w153_close(evaluate_curve(&point_only, -10.0).unwrap(), 7.0));
        assert!(w153_close(evaluate_curve(&point_only, 2.0).unwrap(), 7.0));
        assert!(w153_close(evaluate_curve(&point_only, 99.0).unwrap(), 7.0));
    }

    #[test]
    fn w153_evaluate_curve_unknown_and_truncated_segments_fall_back() {
        // Unknown segment kind (99) terminates evaluation at the last point.
        assert!(w153_close(
            evaluate_curve(&[0.0, 4.0, 99.0, 1.0, 9.0], 0.5).unwrap(),
            4.0
        ));
        // Truncated Bezier payload (needs 6 floats after the tag).
        assert!(w153_close(
            evaluate_curve(&[0.0, 4.0, 1.0, 1.0, 9.0], 10.0).unwrap(),
            4.0
        ));
        // Truncated Stepped and InverseStepped payloads (need 2 after tag).
        assert!(w153_close(
            evaluate_curve(&[0.0, 4.0, 2.0, 1.0], 10.0).unwrap(),
            4.0
        ));
        assert!(w153_close(
            evaluate_curve(&[0.0, 4.0, 3.0, 1.0], 10.0).unwrap(),
            4.0
        ));
    }

    #[test]
    fn w153_evaluate_curve_descending_and_negative_linear_exact() {
        let falling = [0.0, 10.0, 0.0, 4.0, -6.0];
        assert!(w153_close(evaluate_curve(&falling, 1.0).unwrap(), 6.0));
        assert!(w153_close(evaluate_curve(&falling, 2.0).unwrap(), 2.0));
        assert!(w153_close(evaluate_curve(&falling, 3.0).unwrap(), -2.0));
        assert!(w153_close(evaluate_curve(&falling, 4.0).unwrap(), -6.0));
        assert!(w153_close(evaluate_curve(&falling, -1.0).unwrap(), 10.0));
        let crossing_zero = [1.0, -2.0, 0.0, 3.0, 6.0];
        assert!(w153_close(
            evaluate_curve(&crossing_zero, 1.5).unwrap(),
            0.0
        ));
        assert!(w153_close(
            evaluate_curve(&crossing_zero, 2.0).unwrap(),
            2.0
        ));
    }

    #[test]
    fn w153_evaluate_curve_bezier_after_linear_continues() {
        // Linear (0,0)->(1,10), then Bezier to (4,20): at t=2.5, u=0.5
        // gives B_t=2.5 and B_v=0.125*10+0.375*10+0.375*20+0.125*20=15.
        let segs = [
            0.0, 0.0, 0.0, 1.0, 10.0, 1.0, 2.0, 10.0, 3.0, 20.0, 4.0, 20.0,
        ];
        assert!(w153_close(evaluate_curve(&segs, 1.0).unwrap(), 10.0));
        assert!(w153_close(evaluate_curve(&segs, 2.5).unwrap(), 15.0));
        assert!(w153_close(evaluate_curve(&segs, 4.0).unwrap(), 20.0));
        assert!(w153_close(evaluate_curve(&segs, 9.0).unwrap(), 20.0));
    }

    #[test]
    fn w153_parse_motion_json_malformed_errors() {
        assert!(parse_motion_json(b"").is_err());
        assert!(parse_motion_json(b"not json").is_err());
        assert!(parse_motion_json(b"{").is_err());
        assert!(parse_motion_json(b"[1, 2").is_err());
    }

    #[test]
    fn w153_parse_motion_json_minimal_and_missing_meta_defaults() {
        for bytes in [b"{}".as_slice(), b"null".as_slice(), b"[]".as_slice()] {
            let motion = parse_motion_json(bytes).unwrap();
            assert_eq!(motion.duration, 0.0);
            assert!(!motion.is_loop);
            assert_eq!(motion.fps, 30.0);
            assert!(motion.curves.is_empty());
            assert!(motion.evaluate("Parameter", "ParamAngleX", 0.0).is_none());
        }
    }

    #[test]
    fn w153_parse_motion_json_skips_invalid_curves_and_filters_segments() {
        let bytes = br#"{
            "Curves": [
                {"Target":"Parameter","Segments":[0,0,0,1,1]},
                {"Target":"Parameter","Id":"ParamShort","Segments":[0]},
                {"Target":"Parameter","Id":"ParamNoSeg"},
                {"Id":"ParamMixed","Segments":[0,"x",0,0,2,null,10]},
                {"Target":"Model","Id":"ParamAngleX","Segments":[0,1,0,1,3]}
            ]
        }"#;
        let motion = parse_motion_json(bytes).unwrap();
        assert_eq!(motion.curves.len(), 2);
        // Missing Target defaults to "Parameter"; non-numbers are dropped,
        // leaving [0,0,0,2,10] so t=1 is the midpoint 5.
        assert!(w153_close(
            motion.evaluate("Parameter", "ParamMixed", 1.0).unwrap(),
            5.0
        ));
        assert!(motion.evaluate("Parameter", "ParamShort", 0.0).is_none());
        assert!(motion.evaluate("Parameter", "ParamNoSeg", 0.0).is_none());
        // A custom target is keyed verbatim, not under "Parameter".
        assert!(w153_close(
            motion.evaluate("Model", "ParamAngleX", 0.5).unwrap(),
            2.0
        ));
        assert!(motion.evaluate("Parameter", "ParamAngleX", 0.5).is_none());
    }

    #[test]
    fn w153_parse_motion_json_ignores_non_numeric_meta_and_last_duplicate_wins() {
        let bytes = br#"{
            "Meta": {"Duration": "2", "Loop": "yes", "Fps": "60"},
            "Curves": [
                {"Target":"Parameter","Id":"ParamX","Segments":[0,0,0,1,1]},
                {"Target":"Parameter","Id":"ParamX","Segments":[0,5,0,1,9]}
            ]
        }"#;
        let motion = parse_motion_json(bytes).unwrap();
        assert_eq!(motion.duration, 0.0);
        assert!(!motion.is_loop);
        assert_eq!(motion.fps, 30.0);
        assert_eq!(motion.curves.len(), 1);
        assert!(w153_close(
            motion.evaluate("Parameter", "ParamX", 0.0).unwrap(),
            5.0
        ));
    }

    #[test]
    fn w153_motion_evaluate_point_only_and_case_sensitive_keys() {
        let mut motion = Motion {
            duration: 1.0,
            is_loop: false,
            fps: 30.0,
            curves: BTreeMap::new(),
        };
        motion.curves.insert(
            ("Parameter".to_string(), "ParamAngleX".to_string()),
            MotionCurve {
                target: "Parameter".to_string(),
                id: "ParamAngleX".to_string(),
                segments: vec![1.0, 4.0],
            },
        );
        assert!(w153_close(
            motion.evaluate("Parameter", "ParamAngleX", 0.0).unwrap(),
            4.0
        ));
        assert!(w153_close(
            motion.evaluate("Parameter", "ParamAngleX", 99.0).unwrap(),
            4.0
        ));
        assert!(motion.evaluate("parameter", "ParamAngleX", 1.0).is_none());
        assert!(motion.evaluate("Parameter", "paramanglex", 1.0).is_none());
    }

    #[test]
    fn w153_options_empty_whitespace_shadow_and_explicit_flags() {
        assert_eq!(
            Live2dOptions::from_json(Some("")).unwrap(),
            Live2dOptions::default()
        );
        assert_eq!(
            Live2dOptions::from_json(Some("  \n\t ")).unwrap(),
            Live2dOptions::default()
        );
        assert!(Live2dOptions::default().shadow_enabled());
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

        let opts = Live2dOptions::from_json(Some(
            r#"{"live2dIdleAnimationEnabled": false, "live2dAutoBlinkEnabled": false,
                "live2dForceAutoBlinkEnabled": true, "live2dFollowSpeed": 0.0,
                "someUnknownField": 123}"#,
        ))
        .unwrap();
        assert!(!opts.live2d_idle_animation_enabled);
        assert!(!opts.live2d_auto_blink_enabled);
        assert!(opts.live2d_force_auto_blink_enabled);
        assert_eq!(opts.live2d_follow_speed, 0.0);

        let opts = Live2dOptions::from_json(Some(r#"{"live2dFollowSpeed": 1.0}"#)).unwrap();
        assert_eq!(opts.live2d_follow_speed, 1.0);
    }

    #[test]
    fn w153_options_from_json_rejects_bad_field_types() {
        assert!(Live2dOptions::from_json(Some(r#"{"live2dMaxFps": -1}"#)).is_err());
        assert!(Live2dOptions::from_json(Some(r#"{"live2dMaxFps": null}"#)).is_err());
        assert!(Live2dOptions::from_json(Some(r#"{"live2dShadowEnabled": "yes"}"#)).is_err());
        assert!(Live2dOptions::from_json(Some("5")).is_err());
    }

    #[test]
    fn w153_blink_dip_boundaries_quarters_and_midpoint() {
        assert_eq!(ParamEvaluator::blink_dip(0.0), 1.0);
        assert_eq!(ParamEvaluator::blink_dip(-0.5), 1.0);
        assert_eq!(ParamEvaluator::blink_dip(0.18), 1.0);
        assert_eq!(ParamEvaluator::blink_dip(100.0), 1.0);
        // Smoothstep quarters and the fully-closed midpoint.
        assert!(w153_close(ParamEvaluator::blink_dip(0.045), 0.5));
        assert!(w153_close(ParamEvaluator::blink_dip(0.09), 0.0));
        assert!(w153_close(ParamEvaluator::blink_dip(0.135), 0.5));
        let early = ParamEvaluator::blink_dip(0.02);
        let later = ParamEvaluator::blink_dip(0.06);
        assert!(early > later && later > ParamEvaluator::blink_dip(0.09));
    }

    #[test]
    fn w153_set_lip_sync_sanitizes_negative_and_non_finite() {
        let mut ev = ParamEvaluator::default();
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
        // Large finite weights are preserved; range clamping is eval_params' job.
        ev.set_lip_sync(5.0);
        assert_eq!(ev.lip_sync_weight, 5.0);
    }

    #[test]
    fn w153_set_emotion_trims_lowercases_and_sanitizes_intensity() {
        let mut ev = ParamEvaluator::default();
        ev.set_emotion("  NEUTRAL ", f32::NAN);
        assert_eq!(ev.emotion_tag, "neutral");
        assert_eq!(ev.emotion_intensity, 0.0);
        assert!(ev.expression_fading_out);

        ev.expression_fade_out_elapsed = 9.0;
        ev.set_emotion("  HaPpY ", 2.0);
        assert_eq!(ev.emotion_tag, "happy");
        assert_eq!(ev.emotion_intensity, 1.0);
        assert!(!ev.expression_fading_out);

        ev.set_emotion("Sad", -1.0);
        assert_eq!(ev.emotion_tag, "sad");
        assert_eq!(ev.emotion_intensity, 0.0);

        ev.expression_fade_out_elapsed = 9.0;
        ev.set_emotion("   ", f32::INFINITY);
        assert_eq!(ev.emotion_tag, "");
        assert_eq!(ev.emotion_intensity, 0.0);
        assert!(ev.expression_fading_out);
        assert_eq!(ev.expression_fade_out_elapsed, 0.0);
    }

    #[test]
    fn w153_set_ambient_phase_clamps_and_sanitizes() {
        let mut ev = ParamEvaluator::default();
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
    fn w153_motion_time_negative_duration_and_negative_time_wrap() {
        assert_eq!(motion_time(-2.0, true, 5.0), 0.0);
        assert_eq!(motion_time(-2.0, false, 5.0), 0.0);
        assert_eq!(motion_time(2.0, false, -3.0), -3.0);
        assert_eq!(motion_time(2.0, true, -0.5), 1.5);
        assert_eq!(motion_time(2.0, true, 4.0), 0.0);
    }

    #[test]
    fn w153_eval_params_nonfinite_and_negative_delta_do_not_advance_time() {
        let model = Live2dModel {
            moc_bytes: Vec::new(),
            textures: Vec::new(),
            expressions: std::collections::HashMap::new(),
            idle_motion: None,
            lip_sync_params: Vec::new(),
            eye_blink_params: Vec::new(),
        };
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
            ("ParamAngleX".to_string(), -30.0, 30.0, -99.0, 123.0),
            ("ParamBreath".to_string(), 0.0, 1.0, 0.25, 123.0),
        ];
        ev.eval_params(&model, &options, f32::NAN, &mut params);
        assert_eq!(ev.time_seconds, 7.0);
        assert_eq!(params[0].4, -30.0);
        assert_eq!(params[1].4, 0.25);
        ev.eval_params(&model, &options, -5.0, &mut params);
        assert_eq!(ev.time_seconds, 7.0);
        ev.eval_params(&model, &options, f32::INFINITY, &mut params);
        assert_eq!(ev.time_seconds, 7.0);
    }
}
