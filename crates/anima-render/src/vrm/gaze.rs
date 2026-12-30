// SPDX-License-Identifier: MIT

//! Gaze controller: mouse telemetry → head/eye rotation.
//!
//! Mirrors the Unity tactile handler: maps screen-space mouse coordinates
//! (normalized by `monitorWidth`/`monitorHeight`) to a clamped head yaw/pitch
//! (±30°) plus eye offsets. v1 is saccade-free (smooth target).

/// Gaze state.
#[derive(Debug, Default)]
pub struct GazeController {
    /// Target yaw (degrees, + = right).
    target_yaw: f32,
    /// Target pitch (degrees, + = down).
    target_pitch: f32,
    /// Smoothed yaw.
    yaw: f32,
    /// Smoothed pitch.
    pitch: f32,
}

impl GazeController {
    /// Start looking forward.
    pub fn new() -> Self {
        Self::default()
    }

    /// Advance by `dt` seconds; returns (yaw, pitch) in degrees.
    pub fn tick(&mut self, dt: f32) -> (f32, f32) {
        // Critically-damped-ish smoothing (8 Hz bandwidth).
        let k = 1.0 - (-dt * 8.0).exp();
        self.yaw += (self.target_yaw - self.yaw) * k;
        self.pitch += (self.target_pitch - self.pitch) * k;
        (self.yaw, self.pitch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_is_forward() {
        let mut g = GazeController::new();
        let (y, p) = g.tick(1.0);
        assert!(y.abs() < 1e-3 && p.abs() < 1e-3);
    }

    #[test]
    fn reversed_gaze_converges_within_limits() {
        let mut g = GazeController::new();
        g.target_yaw = 30.0;
        let (y_right, _) = g.tick(1.0);
        assert!(y_right > 0.0 && y_right.abs() <= 30.0);
        g.target_yaw = -30.0;
        let (y_left, _) = g.tick(1.0);
        assert!(y_left < 0.0 && y_left.abs() <= 30.0);
    }

    #[test]
    fn extreme_mouse_then_center_returns_to_forward() {
        let mut g = GazeController::new();
        g.target_yaw = 30.0;
        g.target_pitch = -30.0;
        let (y_extreme, p_extreme) = g.tick(1.0);
        assert!(y_extreme > 25.0 && p_extreme < -25.0);
        assert!(y_extreme.abs() <= 30.0 && p_extreme.abs() <= 30.0);
        g.target_yaw = 0.0;
        g.target_pitch = 0.0;
        g.tick(1.0);
        let (y, p) = g.tick(1.0);
        assert!(y.abs() < 1e-3 && p.abs() < 1e-3);
    }

    #[test]
    fn corners_clamp() {
        let mut g = GazeController::new();
        g.target_yaw = -30.0;
        g.target_pitch = -30.0;
        let (y, p) = g.tick(1.0);
        assert!(y.abs() <= 30.0 && p.abs() <= 30.0);
        assert!(y < -25.0 && p < -25.0);

        g.target_yaw = 30.0;
        let (yaw, pitch) = g.tick(0.25);
        assert!(yaw > 20.0 && yaw < 25.0, "yaw={yaw}");
        assert!((-30.0..=-29.0).contains(&pitch), "pitch={pitch}");
        assert!(pitch <= p, "pitch drifted toward center: {p} -> {pitch}");
    }
}

#[cfg(test)]
mod tdd_w135_tests {
    use super::*;

    #[test]
    fn tick_zero_dt_returns_exact_initial_value() {
        let mut g = GazeController::new();
        // k = 1 - exp(0) = 0, so no movement even with a nonzero target.
        g.target_yaw = 30.0;
        g.target_pitch = -15.0;
        for _ in 0..10 {
            assert_eq!(g.tick(0.0), (0.0, 0.0));
        }
        // dt=0 also freezes a partially converged state exactly.
        let (y1, p1) = g.tick(0.1);
        assert!((y1 - 16.520132).abs() < 1e-3);
        assert!((p1 - -8.260066).abs() < 1e-3);
        assert_eq!(g.tick(0.0), (y1, p1));
        assert_eq!(g.tick(0.0), (y1, p1));
    }

    #[test]
    fn many_small_ticks_match_recurrence_exactly() {
        let mut g = GazeController::new();
        g.target_yaw = 30.0;
        g.target_pitch = -15.0;
        // k = 1 - exp(-0.8) = 0.5506710359...
        // yaw after n ticks = 30 * (1 - exp(-0.8)^n)
        let (y1, p1) = g.tick(0.1);
        assert!((y1 - 16.520132).abs() < 1e-3, "y1={y1}");
        assert!((p1 - -8.260066).abs() < 1e-3, "p1={p1}");
        let (y2, p2) = g.tick(0.1);
        assert!((y2 - 23.943104).abs() < 1e-3, "y2={y2}");
        assert!((p2 - -11.971552).abs() < 1e-3, "p2={p2}");
        g.tick(0.1);
        g.tick(0.1);
        let (y5, p5) = g.tick(0.1);
        assert!((y5 - 29.450531).abs() < 1e-3, "y5={y5}");
        assert!((p5 - -14.725265).abs() < 1e-3, "p5={p5}");
    }

    #[test]
    fn long_run_stays_bounded_and_converges_to_target() {
        let mut g = GazeController::new();
        g.target_yaw = -30.0;
        g.target_pitch = 20.0;
        let mut prev_y = 0.0f32;
        let mut last = (0.0f32, 0.0f32);
        // 100 ticks of dt=0.1: exp(-80) after total time, fully converged.
        for _ in 0..100 {
            last = g.tick(0.1);
            assert!(last.0.is_finite() && last.1.is_finite());
            assert!(last.0.abs() <= 30.0 && last.1.abs() <= 20.0 + 1e-4);
            assert!(last.0 <= prev_y && last.0 >= -30.0);
            prev_y = last.0;
        }
        assert!((last.0 - -30.0).abs() < 1e-3, "yaw={}", last.0);
        assert!((last.1 - 20.0).abs() < 1e-3, "pitch={}", last.1);
    }

    #[test]
    fn two_instances_are_independent() {
        let mut a = GazeController::new();
        let mut b = GazeController::new();
        a.target_yaw = 30.0;
        a.target_pitch = -15.0;
        b.target_yaw = -30.0;
        b.target_pitch = 20.0;
        // k(dt=0.25) = 1 - exp(-2) = 0.8646647168; 2 ticks -> 1-exp(-4)=0.9816843611 factor
        let (ay1, ap1) = a.tick(0.1);
        let (by1, bp1) = b.tick(0.1);
        assert!((ay1 - 16.520132).abs() < 1e-3, "ay1={ay1}");
        assert!((by1 - -16.520132).abs() < 1e-3, "by1={by1}");
        assert!((ap1 - -8.260066).abs() < 1e-3, "ap1={ap1}");
        assert!((bp1 - 11.013422).abs() < 1e-3, "bp1={bp1}");
        a.tick(0.1);
        b.tick(0.1);
        let (ay3, ap3) = a.tick(0.1);
        // b untouched: still at 2-tick values -> third tick matches 3-tick recurrence
        let (by3, bp3) = b.tick(0.1);
        assert!((ay3 - 27.278461).abs() < 1e-3, "ay3={ay3}");
        assert!((by3 - -27.278461).abs() < 1e-3, "by3={by3}");
        assert!((ap3 - -13.639231).abs() < 1e-3, "ap3={ap3}");
        assert!((bp3 - 18.185_64).abs() < 1e-3, "bp3={bp3}");
        // Fresh instance unaffected by both.
        let mut fresh = GazeController::new();
        assert_eq!(fresh.tick(0.1), (0.0, 0.0));
    }

    #[test]
    fn quarter_second_ticks_match_two_step_recurrence() {
        let mut g = GazeController::new();
        g.target_yaw = 30.0;
        // k = 1 - exp(-2); after 1 tick yaw = 30*k, after 2 = 30*(1-exp(-4))
        let (y1, p1) = g.tick(0.25);
        assert!((y1 - 25.939941).abs() < 1e-3, "y1={y1}");
        assert_eq!(p1, 0.0);
        let (y2, _) = g.tick(0.25);
        assert!((y2 - 29.450531).abs() < 1e-3, "y2={y2}");
    }
}
