// SPDX-License-Identifier: MIT

//! Lip-sync driver: speech `rms` → `aa` vowel morph weight.
//!
//! Mirrors the Unity sidecar's lip-sync smoothing: fast attack, exponential
//! decay (~120 ms), clamped [0,1]. The `aa` weight is fed into the expression
//! engine as an unmanaged preset (see [`super::expression`]).

/// Native mouth weights in VRM/MMD order: aa, ih, ou, ee, oh.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct VisemeWeights(pub(crate) [f32; 5]);

impl VisemeWeights {
    /// Sanitize wire weights before they reach morph mixing.
    pub fn new(weights: [f32; 5]) -> Self {
        Self(weights.map(|v| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        }))
    }
}

/// Lip-sync state.
#[derive(Debug, Default)]
pub struct LipSync {
    /// Current smoothed weight.
    weight: f32,
    /// Latest incoming rms.
    rms: f32,
}

impl LipSync {
    /// Start with zero weight.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a new rms sample (from `stage:vrm:lip-sync`).
    pub fn set_rms(&mut self, rms: f32) {
        self.rms = rms.clamp(0.0, 1.0);
    }

    /// Advance by `dt` seconds → current `aa` weight.
    pub fn tick(&mut self, dt: f32) -> f32 {
        // Attack: snap up quickly toward rms; decay: exponential ~120 ms.
        if self.rms > self.weight {
            self.weight = self.rms;
        } else {
            self.weight = (self.weight - dt / 0.120).max(self.rms);
        }
        self.weight.clamp(0.0, 1.0)
    }

    /// Current weight (no tick).
    pub fn weight(&self) -> f32 {
        self.weight
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_decays_to_zero() {
        let mut l = LipSync::new();
        l.set_rms(1.0);
        l.tick(0.016);
        assert!(l.weight() > 0.9);
        l.set_rms(0.0);
        for _ in 0..60 {
            l.tick(0.016);
        }
        assert!(l.weight() < 0.05);
    }

    #[test]
    fn attack_is_fast() {
        let mut l = LipSync::new();
        l.set_rms(0.8);
        l.tick(0.016);
        assert!(l.weight() > 0.7);
    }

    #[test]
    fn repeated_pulses_recover_in_silence() {
        let mut l = LipSync::new();
        // Two 0.8 pulses separated by silence: tick returns rebound weight.
        for _ in 0..2 {
            l.set_rms(0.8);
            assert!((l.tick(0.016) - 0.8).abs() < 0.05);
            l.set_rms(0.0);
            let decayed = l.tick(0.016);
            assert!((0.0..0.8).contains(&decayed));
        }
        let mut prev = l.weight();
        for _ in 0..60 {
            let w = l.tick(0.016);
            assert!(w <= prev, "weight must recover toward zero monotonically");
            prev = w;
        }
        assert!(l.weight() < 0.05);
    }

    #[test]
    fn two_pulses_separated_by_partial_silence_floor_at_gap_rms() {
        let mut l = LipSync::new();
        l.set_rms(1.0);
        l.tick(0.016);
        assert!(l.weight() > 0.9);
        // Partial (non-zero) silence: decay floors at the gap rms, not zero.
        l.set_rms(0.4);
        for _ in 0..30 {
            let w = l.tick(0.016);
            assert!(
                (0.4..=1.0).contains(&w),
                "weight {w} must not fall below gap rms 0.4"
            );
        }
        assert!((l.weight() - 0.4).abs() < 0.05);
        // Second pulse after partial silence rebounds from the floored weight.
        l.set_rms(0.9);
        assert!((l.tick(0.016) - 0.9).abs() < 0.05);
    }
}
#[cfg(test)]
mod tdd_w138_tests {
    use super::*;

    #[test]
    fn initial_weight_is_zero_and_tick_zero_dt_unchanged() {
        let mut l = LipSync::new();
        assert_eq!(l.weight(), 0.0);
        assert_eq!(l.tick(0.0), 0.0);
        assert_eq!(l.weight(), 0.0);
        // Attack branch assignment is dt-independent: even dt=0 snaps.
        l.set_rms(0.7);
        assert_eq!(l.tick(0.0), 0.7);
        // Decay branch with dt=0: max(weight - 0, rms) == weight, unchanged.
        l.set_rms(0.0);
        assert_eq!(l.tick(0.0), 0.7);
        assert_eq!(l.weight(), 0.7);
    }

    #[test]
    fn set_rms_clamps_negative_and_huge() {
        let mut l = LipSync::new();
        l.set_rms(-3.0);
        // Clamped rms is 0.0; tick from 0 stays exactly 0.
        assert_eq!(l.tick(0.016), 0.0);
        l.set_rms(5.0);
        // Clamped rms is 1.0; attack branch assigns it exactly.
        assert_eq!(l.tick(0.001), 1.0);
        assert_eq!(l.weight(), 1.0);
    }

    #[test]
    fn decay_steps_exact_with_dt_0012() {
        // dt/0.120 = 0.012/0.120 = 0.1 per tick in the decay branch.
        let mut l = LipSync::new();
        l.set_rms(1.0);
        assert_eq!(l.tick(0.016), 1.0);
        l.set_rms(0.0);
        for (i, expected) in [0.9_f32, 0.8, 0.7, 0.6, 0.5].iter().enumerate() {
            let w = l.tick(0.012);
            assert!((w - expected).abs() < 1e-6, "tick {i}: {w} != {expected}");
        }
        // Five more 0.1 steps reach (and floor at) exact zero.
        for _ in 0..5 {
            l.tick(0.012);
        }
        assert!(l.weight().abs() < 1e-6, "floored weight {}", l.weight());
        // Floor holds: max(0 - 0.1, 0) == 0 exactly thereafter.
        assert_eq!(l.tick(0.012), 0.0);
    }

    #[test]
    fn attack_snaps_but_release_moves_slowly() {
        let mut l = LipSync::new();
        l.set_rms(0.25);
        // Tiny dt still attacks instantly to full rms.
        assert_eq!(l.tick(0.0001), 0.25);
        l.set_rms(0.0);
        // dt=0.0012 => decay 0.01, so 0.25 -> 0.24 (not instant to zero).
        let w = l.tick(0.0012);
        assert!((w - 0.24).abs() < 1e-6, "release weight {w}");
        // Attack again from decayed value is instant too.
        l.set_rms(0.9);
        assert_eq!(l.tick(0.0001), 0.9);
    }

    #[test]
    fn decay_floors_exactly_at_rms_and_equal_branch_holds() {
        let mut l = LipSync::new();
        l.set_rms(1.0);
        assert_eq!(l.tick(0.016), 1.0);
        l.set_rms(0.4);
        // 10 steps of 0.1 (dt=0.012) overshoot 0.4 but max() floors there.
        for _ in 0..10 {
            l.tick(0.012);
        }
        assert_eq!(l.weight(), 0.4);
        // rms == weight takes decay branch: max(0.4 - 0.1, 0.4) == 0.4.
        assert_eq!(l.tick(0.012), 0.4);
        assert_eq!(l.weight(), 0.4);
    }
}
