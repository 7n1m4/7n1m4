// SPDX-License-Identifier: MIT

//! Lip-sync driver: speech `rms` → `aa` vowel morph weight.
//!
//! Mirrors the Unity sidecar's lip-sync smoothing: fast attack, exponential
//! decay (~120 ms), clamped [0,1]. The `aa` weight is fed into the expression
//! engine as an unmanaged preset (see [`super::expression`]).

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
