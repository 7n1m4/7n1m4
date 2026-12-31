// SPDX-License-Identifier: MIT

//! Streaming formant analysis of quantized output, shared by VRM and MMD.
//! The filter history belongs to one clip, never to a character or device.

use super::MouthPose;

// Formant centers in Hz, with common centers measured just once. The pairs
// below use native aa, ih, ou, ee, oh order.
const CENTERS: [f32; 7] = [300., 500., 700., 800., 1200., 2000., 2500.];
const PAIRS: [(usize, usize); 5] = [(3, 4), (0, 6), (0, 2), (1, 5), (1, 3)];

struct Band {
    gain: f32,
    a: f32,
    b: f32,
    recent: f32,
    prior: f32,
    power: f32,
}

impl Band {
    // Constant-peak bandpass biquad. Wider upper bands accommodate changes
    // in speaker pitch. All rate-dependent coefficients are set before play.
    fn new(hz: f32, rate: f32) -> Self {
        let angle = std::f32::consts::TAU * hz / rate;
        let width = (hz * 0.17).max(100.);
        let alpha = angle.sin() * width / (2. * hz);
        Self {
            gain: alpha / (1. + alpha),
            a: 2. * angle.cos() / (1. + alpha),
            b: (alpha - 1.) / (1. + alpha),
            recent: 0.,
            prior: 0.,
            power: 0.,
        }
    }
}

pub(crate) struct Analyzer {
    bands: [Band; 7],
    history: [f32; 2],
    alpha: f32,
    rate: f32,
    weights: [f32; 5],
}

impl Analyzer {
    pub(crate) fn new(rate: u32) -> Self {
        let rate = rate as f32;
        Self {
            bands: CENTERS.map(|hz| Band::new(hz, rate)),
            history: [0.; 2],
            alpha: 1. - (-100. / rate).exp(),
            rate,
            weights: [0.; 5],
        }
    }

    pub(crate) fn sample(&mut self, mono: f32) {
        if self.rate <= 5000. {
            return;
        }
        let delta = mono - self.history[0];
        self.history = [self.history[1], mono];
        for band in &mut self.bands {
            let y = band.gain * delta + band.a * band.recent + band.b * band.prior;
            band.prior = band.recent;
            band.recent = y;
            band.power += self.alpha * (y * y - band.power);
        }
    }

    pub(crate) fn pose(&mut self, level: f32, frames: usize) -> MouthPose {
        if level < 0.004 {
            self.weights.fill(0.);
            self.history.fill(0.);
            for band in &mut self.bands {
                band.power = 0.;
                band.recent = 0.;
                band.prior = 0.;
            }
            return level.into();
        }
        // Score both formants together so a single common resonance cannot
        // dominate; keep only the strongest shape and its closest neighbor.
        let scores = PAIRS.map(|(a, b)| (self.bands[a].power * self.bands[b].power).sqrt());
        let mut best = 0.;
        let mut next = 0.;
        for score in scores {
            if score > best {
                next = best;
                best = score;
            } else if score > next {
                next = score;
            }
        }
        if best < level * level * 0.005 {
            self.weights.fill(0.);
            return level.into();
        }
        let dt = frames as f32 / self.rate;
        let attack = 1. - (-50. * dt).exp();
        let release = 1. - (-30. * dt).exp();
        let strength = (level * 2.).sqrt().min(0.7);
        for (weight, score) in self.weights.iter_mut().zip(scores) {
            let target = if score == best {
                strength
            } else if score == next {
                strength * 0.5 * score / best
            } else {
                0.
            };
            *weight += (target - *weight) * if target > *weight { attack } else { release };
        }
        MouthPose {
            level,
            vowels: Some(self.weights),
        }
    }
}
