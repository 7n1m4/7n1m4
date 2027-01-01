// SPDX-License-Identifier: MIT

//! Procedural idle motion: breathing, torso sway, autonomous blink,
//! arm A-pose relaxation.
//!
//! VRM binaries ship no animation clips; the Unity sidecar uses motion files
//! for expressive idle, but v1 here is purely procedural (deterministic,
//! `dt`-integrated, no allocations in `tick`).

/// Idle engine state.
#[derive(Debug)]
pub struct IdleController {
    /// Elapsed time (seconds).
    t: f32,
    /// Time until next blink.
    blink_timer: f32,
    /// Current blink weight [0,1] (1 = fully closed).
    blink_weight: f32,
    /// Blink velocity phase.
    blink_phase: BlinkPhase,
    /// Phase accumulator for breathing.
    breath_phase: f32,
}

/// Blink state-machine phase.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BlinkPhase {
    /// Eyes open, waiting for next blink.
    Open,
    /// Closing (fast).
    Closing,
    /// Closed dwell.
    Closed,
    /// Opening.
    Opening,
}

impl Default for IdleController {
    fn default() -> Self {
        Self {
            t: 0.0,
            blink_timer: 2.5,
            blink_weight: 0.0,
            blink_phase: BlinkPhase::Open,
            breath_phase: 0.0,
        }
    }
}

impl IdleController {
    /// Advance the simulation by `dt` seconds.
    pub fn tick(&mut self, dt: f32) {
        self.t += dt;
        self.breath_phase += dt * (2.0 * std::f32::consts::PI / 4.0); // ~4 s breath
        self.update_blink(dt);
    }

    /// Blink state machine (random 2–6 s interval, ~150 ms close/open).
    fn update_blink(&mut self, dt: f32) {
        match self.blink_phase {
            BlinkPhase::Open => {
                self.blink_weight = 0.0;
                self.blink_timer -= dt;
                if self.blink_timer <= 0.0 {
                    self.blink_phase = BlinkPhase::Closing;
                }
            }
            BlinkPhase::Closing => {
                self.blink_weight = (self.blink_weight + dt / 0.075).min(1.0);
                if self.blink_weight >= 1.0 {
                    self.blink_phase = BlinkPhase::Closed;
                }
            }
            BlinkPhase::Closed => {
                self.blink_weight = 1.0;
                self.blink_phase = BlinkPhase::Opening;
            }
            BlinkPhase::Opening => {
                self.blink_weight = (self.blink_weight - dt / 0.075).max(0.0);
                if self.blink_weight <= 0.0 {
                    self.blink_phase = BlinkPhase::Open;
                    // Random 2–6 s until the next blink.
                    self.blink_timer = 2.0 + (self.t.fract() * 4.0);
                }
            }
        }
    }

    /// Chest breathing scale factor (subtle, ±2%).
    pub fn breath_scale(&self) -> f32 {
        1.0 + 0.02 * (self.breath_phase / 2.0).sin().abs()
    }

    /// Torso sway yaw in degrees (slow, small).
    pub fn sway_yaw(&self) -> f32 {
        2.0 * (self.breath_phase * 0.5).sin()
    }

    /// Current eyelid weight (drives the `blink` morph preset).
    pub fn blink_weight(&self) -> f32 {
        self.blink_weight
    }

    /// Arm relaxation: static A-pose pull-in factor (0.15 rad).
    pub fn arm_relax(&self) -> f32 {
        0.15
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blink_cycles() {
        let mut idle = IdleController::default();
        let mut saw_closed = false;
        for _ in 0..(60 * 12) {
            idle.tick(1.0 / 60.0);
            if idle.blink_weight() > 0.9 {
                saw_closed = true;
                break;
            }
        }
        assert!(saw_closed, "blink should close at least once in 12 s");
    }

    #[test]
    fn breath_stays_bounded() {
        let mut idle = IdleController::default();
        for _ in 0..(60 * 10) {
            idle.tick(1.0 / 60.0);
            let b = idle.breath_scale();
            assert!((0.97..=1.03).contains(&b));
        }
    }

    #[test]
    fn uneven_steps_drive_blink_and_breathing() {
        let mut idle = IdleController::default();
        let mut saw_closed = false;
        let mut saw_reopened = false;
        let (mut breath_min, mut breath_max) = (f32::INFINITY, f32::NEG_INFINITY);
        for i in 0..600 {
            idle.tick(if i % 2 == 0 { 0.01 } else { 0.03 });
            let b = idle.breath_scale();
            assert!((0.97..=1.03).contains(&b), "breath out of bounds: {b}");
            breath_min = breath_min.min(b);
            breath_max = breath_max.max(b);
            if idle.blink_weight() > 0.9 {
                saw_closed = true;
            } else if saw_closed && idle.blink_weight() == 0.0 {
                saw_reopened = true;
            }
        }
        assert!(saw_closed, "blink should close under uneven steps");
        assert!(saw_reopened, "blink should reopen under uneven steps");
        assert!(
            breath_max - breath_min > 0.01,
            "breathing should vary: [{breath_min}, {breath_max}]"
        );
    }

    #[test]
    fn large_step_advances_blink_phase_without_skipping_close() {
        let mut idle = IdleController::default();
        // One huge step only leaves Open (timer expires), one phase per tick.
        idle.tick(10.0);
        assert_eq!(idle.blink_weight(), 0.0);
        // Next huge step saturates Closing at fully closed.
        idle.tick(10.0);
        assert_eq!(idle.blink_weight(), 1.0);
        // Dwell/Opening steps saturate back to open.
        idle.tick(10.0);
        idle.tick(10.0);
        assert_eq!(idle.blink_weight(), 0.0);
    }
}

#[cfg(test)]
mod tdd_w137_tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn default_getters_at_t_zero_exact() {
        let idle = IdleController::default();
        assert_eq!(idle.t, 0.0);
        assert_eq!(idle.blink_timer, 2.5);
        assert_eq!(idle.blink_phase, BlinkPhase::Open);
        assert_eq!(idle.breath_phase, 0.0);
        assert_eq!(idle.breath_scale(), 1.0);
        assert_eq!(idle.sway_yaw(), 0.0);
        assert_eq!(idle.blink_weight(), 0.0);
        assert_eq!(idle.arm_relax(), 0.15);
    }

    #[test]
    fn tick_zero_leaves_state_exactly_unchanged() {
        let mut idle = IdleController::default();
        idle.tick(1.25);
        let (t, bp, bw, bt) = (
            idle.t,
            idle.breath_phase,
            idle.blink_weight(),
            idle.blink_timer,
        );
        let (bs, sy, phase) = (idle.breath_scale(), idle.sway_yaw(), idle.blink_phase);
        idle.tick(0.0);
        assert_eq!(idle.t, t);
        assert_eq!(idle.breath_phase, bp);
        assert_eq!(idle.blink_weight(), bw);
        assert_eq!(idle.blink_timer, bt);
        assert_eq!(idle.breath_scale(), bs);
        assert_eq!(idle.sway_yaw(), sy);
        assert_eq!(idle.blink_phase, phase);
        assert_eq!(idle.arm_relax(), 0.15);
    }

    #[test]
    fn breath_and_sway_at_quarter_and_half_period() {
        // breath_phase rate = 2pi/4 = pi/2 per second.
        // t=1: phase=pi/2, breath=1+0.02*sin(pi/4), sway=2*sin(pi/4)
        // t=2: phase=pi,   breath=1+0.02*sin(pi/2)=1.02, sway=2*sin(pi/2)=2
        let mut idle = IdleController::default();
        idle.tick(1.0);
        assert!(
            approx(idle.breath_phase, std::f32::consts::FRAC_PI_2),
            "phase={}",
            idle.breath_phase
        );
        assert!(
            approx(idle.breath_scale(), 1.014_142_1),
            "breath={}",
            idle.breath_scale()
        );
        assert!(
            approx(idle.sway_yaw(), std::f32::consts::SQRT_2),
            "sway={}",
            idle.sway_yaw()
        );
        idle.tick(1.0);
        assert!(
            approx(idle.breath_phase, std::f32::consts::PI),
            "phase={}",
            idle.breath_phase
        );
        assert!(
            approx(idle.breath_scale(), 1.02),
            "breath={}",
            idle.breath_scale()
        );
        assert!(approx(idle.sway_yaw(), 2.0), "sway={}", idle.sway_yaw());
        // t=4 total: phase=2pi, sin(pi)~0 for both formulas
        idle.tick(2.0);
        assert!(
            approx(idle.breath_scale(), 1.0),
            "breath={}",
            idle.breath_scale()
        );
        assert!(approx(idle.sway_yaw(), 0.0), "sway={}", idle.sway_yaw());
    }

    #[test]
    fn blink_phase_boundaries_exact_half_steps() {
        let mut idle = IdleController::default();
        // Open: timer 2.5 expires exactly on this tick; weight forced 0 in Open arm.
        idle.tick(2.5);
        assert_eq!(idle.blink_weight(), 0.0);
        assert_eq!(idle.blink_phase, BlinkPhase::Closing);
        // Closing: 0.0375/0.075 = 0.5 of the way.
        idle.tick(0.0375);
        assert!(
            approx(idle.blink_weight(), 0.5),
            "w={}",
            idle.blink_weight()
        );
        assert_eq!(idle.blink_phase, BlinkPhase::Closing);
        idle.tick(0.0375);
        assert_eq!(idle.blink_weight(), 1.0);
        assert_eq!(idle.blink_phase, BlinkPhase::Closed);
        // Closed dwell tick: weight pinned 1.0, transitions to Opening without decrement.
        idle.tick(0.01);
        assert_eq!(idle.blink_weight(), 1.0);
        assert_eq!(idle.blink_phase, BlinkPhase::Opening);
        // Opening halves.
        idle.tick(0.0375);
        assert!(
            approx(idle.blink_weight(), 0.5),
            "w={}",
            idle.blink_weight()
        );
        assert_eq!(idle.blink_phase, BlinkPhase::Opening);
        idle.tick(0.0375);
        assert_eq!(idle.blink_weight(), 0.0);
        assert_eq!(idle.blink_phase, BlinkPhase::Open);
        // Timer reset: t = 2.5+.0375+.0375+.01+.0375+.0375 = 2.66; 2+0.66*4=4.64
        assert!(approx(idle.t, 2.66), "t={}", idle.t);
        assert!(approx(idle.blink_timer, 4.64), "timer={}", idle.blink_timer);
    }

    #[test]
    fn sway_and_blink_bounds_over_dense_ticks() {
        let mut idle = IdleController::default();
        let mut max_sway = f32::MIN;
        let mut min_sway = f32::MAX;
        let mut saw_half_open = false;
        for _ in 0..(60 * 20) {
            idle.tick(1.0 / 60.0);
            let s = idle.sway_yaw();
            assert!(s.abs() <= 2.0 + 1e-6, "sway={s}");
            assert_eq!(idle.arm_relax(), 0.15);
            let w = idle.blink_weight();
            assert!((0.0..=1.0).contains(&w), "blink_weight={w}");
            if (0.2..0.8).contains(&w) {
                saw_half_open = true;
            }
            max_sway = max_sway.max(s);
            min_sway = min_sway.min(s);
        }
        // 20s covers multiple 4s breath cycles, so sway must reach near both extremes.
        assert!(max_sway > 1.9, "max_sway={max_sway}");
        assert!(min_sway < -1.9, "min_sway={min_sway}");
        assert!(
            saw_half_open,
            "transient mid-blink weight should be observed at 60Hz"
        );
    }
}
