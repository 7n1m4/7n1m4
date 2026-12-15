// SPDX-License-Identifier: MIT

//! Verlet-integrated springbone chains (hair/skirt).
//!
//! Semi-implicit Euler (position-Verlet) per the VRM 0.x/1.0 springbone
//! specs: gravity + stiffness + drag, head-sphere collider in v1. Operates in
//! the parent bone's local space so it composes with the skinning tree.

/// One spring joint's pin position (parent-space offset from rest).
#[derive(Debug, Clone, Copy)]
pub struct SpringPoint {
    /// Current position.
    pub pos: [f32; 3],
    /// Previous position (for Verlet velocity).
    pub prev: [f32; 3],
}

/// One spring chain (converted from VRM 0.x `SpringGroup0` or 1.0 `Spring1`).
#[derive(Debug)]
pub struct SpringChain {
    /// Bone names in chain order (root → tip).
    pub bone_names: Vec<String>,
    /// Per-joint simulation points.
    pub points: Vec<SpringPoint>,
    /// Rest segment length reference.
    pub rest_lengths: Vec<f32>,
    /// Stiffness.
    pub stiffness: f32,
    /// Gravity power.
    pub gravity_power: f32,
    /// Gravity direction.
    pub gravity_dir: [f32; 3],
    /// Drag (velocity damping) [0,1].
    pub drag: f32,
}

impl SpringChain {
    /// Create a chain with `points` pinned at the given offsets.
    pub fn new(
        bone_names: Vec<String>,
        rest_offsets: &[[f32; 3]],
        stiffness: f32,
        gravity_power: f32,
        gravity_dir: [f32; 3],
        drag: f32,
    ) -> Self {
        let points = rest_offsets
            .iter()
            .map(|o| SpringPoint { pos: *o, prev: *o })
            .collect::<Vec<_>>();
        let rest_lengths = rest_offsets.windows(2).map(|w| dist(w[0], w[1])).collect();
        Self {
            bone_names,
            points,
            rest_lengths,
            stiffness,
            gravity_power,
            gravity_dir,
            drag,
        }
    }

    /// Advance the chain by `dt` seconds (parent-local space).
    ///
    /// `head_sphere`: `(center, radius)` collider in the same space; `None`
    /// disables collision.
    pub fn tick(&mut self, dt: f32, head_sphere: Option<([f32; 3], f32)>) {
        if self.points.len() < 2 {
            return;
        }
        let dt2 = dt * dt;
        let root_pos = self.points[0].pos;
        for pt in self.points.iter_mut().skip(1) {
            // Verlet: pos += (pos - prev) * (1 - drag) + accel * dt²
            let vel = sub(pt.pos, pt.prev);
            let damped = scale(vel, (1.0 - self.drag).max(0.0));
            let gravity = scale(self.gravity_dir, -9.81 * self.gravity_power);
            let spring = scale(sub(root_pos, pt.pos), self.stiffness * 0.01);
            let accel = add(gravity, spring);
            pt.prev = pt.pos;
            pt.pos = add(add(pt.pos, damped), scale(accel, dt2));
        }
        // Distance constraints (two passes).
        for _ in 0..2 {
            for i in 1..self.points.len() {
                let rest = self.rest_lengths.get(i - 1).copied().unwrap_or(0.05);
                let a = self.points[i - 1].pos;
                let b = self.points[i].pos;
                let d = sub(b, a);
                let l = len(d).max(1e-6);
                let diff = (l - rest) / l;
                // Move only the child (root is pinned).
                self.points[i].pos = sub(b, scale(d, diff));
            }
        }
        // Head-sphere collider: push points out of the sphere surface.
        if let Some((center, radius)) = head_sphere {
            for i in 1..self.points.len() {
                let parent_pos = self.points[i - 1].pos;
                let pos = self.points[i].pos;
                let prev = self.points[i].prev;
                let d = sub(pos, center);
                let l = len(d);
                if l < radius {
                    // Radial direction is undefined at the center: fall back to
                    // the pre-step position, then away-from-parent, then +X.
                    self.points[i].pos = if l > 1e-6 {
                        add(center, scale(d, radius / l))
                    } else {
                        let dir = normalized_or_none(sub(prev, center))
                            .or_else(|| normalized_or_none(sub(pos, parent_pos)))
                            .unwrap_or([1.0, 0.0, 0.0]);
                        add(center, scale(dir, radius))
                    };
                }
            }
        }
    }
}

/// Engine holding all chains of the avatar.
#[derive(Debug, Default)]
pub struct SpringBoneSim {
    /// Active chains.
    pub chains: Vec<SpringChain>,
}

impl SpringBoneSim {
    /// Create an empty sim.
    pub fn new() -> Self {
        Self::default()
    }

    /// Advance all chains by `dt` seconds.
    pub fn tick(&mut self, dt: f32, head_sphere: Option<([f32; 3], f32)>) {
        for c in &mut self.chains {
            c.tick(dt, head_sphere);
        }
    }

    /// Current offsets of chain `i` (for head/tip rendering).
    pub fn chain_offsets(&self, i: usize) -> Option<[[f32; 3]; 4]> {
        let c = self.chains.get(i)?;
        let p = |k: usize| c.points.get(k).map(|pt| pt.pos).unwrap_or([0.0; 3]);
        Some([p(0), p(1), p(2), p(3)])
    }
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn len(a: [f32; 3]) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    len(sub(b, a))
}
fn normalized_or_none(v: [f32; 3]) -> Option<[f32; 3]> {
    let l = len(v);
    if l > 1e-6 {
        Some(scale(v, 1.0 / l))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_does_not_explode() {
        let mut sim = SpringBoneSim::new();
        sim.chains.push(SpringChain::new(
            vec!["h1".into(), "h2".into(), "h3".into()],
            &[[0.0, 0.0, 0.0], [0.0, -0.05, 0.0], [0.0, -0.1, 0.0]],
            0.1,
            1.0,
            [0.0, -1.0, 0.0],
            0.05,
        ));
        for _ in 0..(60 * 5) {
            sim.tick(1.0 / 60.0, Some(([0.0, 0.02, 0.0], 0.06)));
        }
        let tip = sim.chain_offsets(0).unwrap()[2];
        assert!(tip.iter().all(|v| v.is_finite()));
        assert!(tip[1] < 0.0, "tip should hang below the root");
    }

    #[test]
    fn chain_recovers_after_collider_release() {
        let mut chain = SpringChain::new(
            vec!["h1".into(), "h2".into(), "h3".into()],
            &[[0.0, 0.0, 0.0], [0.0, -0.05, 0.0], [0.0, -0.1, 0.0]],
            0.0,
            1.0,
            [0.0, 1.0, 0.0],
            0.1,
        );
        // Start inside the sphere with a downward contact normal.
        let contact = ([0.0, -0.04, 0.0], 0.03);
        let rest_mid = chain.points[1].pos;
        assert!(dist(rest_mid, contact.0) < contact.1);
        chain.tick(1.0 / 60.0, Some(contact));
        let mid = chain.points[1].pos;
        assert!(mid[1] < rest_mid[1]);
        assert!(
            (dist(mid, contact.0) - contact.1).abs() < 1e-6,
            "mid joint should reach the sphere surface: {mid:?}"
        );
        // Move the collider far away and tick: the chain hangs freely again
        // with rest segment lengths preserved.
        let released = ([10.0, 10.0, 10.0], 0.03);
        for _ in 0..60 {
            chain.tick(1.0 / 60.0, Some(released));
        }
        assert!(dist(chain.points[1].pos, rest_mid) < 1e-6);
        for pt in chain.points.iter().skip(1) {
            assert!(dist(pt.pos, released.0) > released.1);
        }
        for i in 1..chain.points.len() {
            let seg = dist(chain.points[i - 1].pos, chain.points[i].pos);
            assert!(
                (seg - chain.rest_lengths[i - 1]).abs() < 1e-4,
                "segment {i} length {seg} != rest {}",
                chain.rest_lengths[i - 1]
            );
        }
        let tip = chain.points[2].pos;
        assert!(
            tip[1] < -0.05,
            "tip should hang below root after release: {tip:?}"
        );
    }

    fn sim_with(rest: &[[f32; 3]]) -> SpringBoneSim {
        let mut sim = SpringBoneSim::new();
        let names = (0..rest.len()).map(|i| format!("j{i}")).collect();
        sim.chains.push(SpringChain::new(
            names,
            rest,
            0.0,
            0.0,
            [0.0, 1.0, 0.0],
            0.0,
        ));
        sim
    }

    fn assert_on_surface(pos: [f32; 3], center: [f32; 3], radius: f32) {
        assert!(pos.iter().all(|v| v.is_finite()), "{pos:?} not finite");
        assert!(
            (dist(pos, center) - radius).abs() < 1e-6,
            "{pos:?} off surface"
        );
    }

    #[test]
    fn exact_center_at_rest_is_pushed_to_surface_and_recovers() {
        let rest = [[0.0, 0.0, 0.0], [0.0, -0.05, 0.0], [0.0, -0.1, 0.0]];
        let center = [0.0, -0.05, 0.0];
        let mut sim = sim_with(&rest);
        let mut twin = sim_with(&rest);
        sim.tick(1.0 / 60.0, Some((center, 0.02)));
        twin.tick(1.0 / 60.0, Some((center, 0.02)));
        // Root pinned; mid at the exact center (prev == pos) falls back away from parent.
        assert_eq!(sim.chains[0].points[0].pos, rest[0]);
        let mid = sim.chains[0].points[1].pos;
        assert_on_surface(mid, center, 0.02);
        assert!(
            mid[0].abs() < 1e-6 && mid[2].abs() < 1e-6 && mid[1] < center[1],
            "{mid:?}"
        );
        assert_eq!(
            mid, twin.chains[0].points[1].pos,
            "fallback must be deterministic"
        );
        sim.chains[0].gravity_power = 1.0;
        sim.chains[0].drag = 0.1;
        for _ in 0..60 {
            sim.tick(1.0 / 60.0, None);
        }
        let chain = &sim.chains[0];
        assert!(chain
            .points
            .iter()
            .all(|p| p.pos.iter().all(|v| v.is_finite())));
        assert!(
            dist(chain.points[1].pos, rest[1]) < 1e-4,
            "mid should recover to rest"
        );
        for (i, w) in chain.points.windows(2).enumerate() {
            let seg = dist(w[0].pos, w[1].pos);
            assert!(
                (seg - chain.rest_lengths[i]).abs() < 1e-4,
                "segment {i} {seg}"
            );
        }
    }

    #[test]
    fn near_center_uses_previous_position_direction() {
        let mut sim = sim_with(&[[0.0, 0.05, 0.0], [0.0, 0.0, 0.0]]);
        // Verlet lands mid at [5e-7, 0, 0] (degenerate radial offset, +X),
        // while its pre-step position is offset in +Y from the center.
        sim.chains[0].points[1].pos = [5e-7, 0.01, 0.0];
        sim.chains[0].points[1].prev = [5e-7, 0.02, 0.0];
        sim.tick(1.0 / 60.0, Some(([0.0, 0.0, 0.0], 0.03)));
        let mid = sim.chains[0].points[1].pos;
        assert_on_surface(mid, [0.0, 0.0, 0.0], 0.03);
        assert!(mid[1] > 0.029 && mid[0].abs() < 1e-4, "{mid:?}");
    }

    #[test]
    fn coincident_parent_and_child_at_center_uses_fixed_axis() {
        let rest = [[0.0, 0.0, 0.0]; 2];
        let mut sim = sim_with(&rest);
        let mut twin = sim_with(&rest);
        sim.tick(1.0 / 60.0, Some(([0.0, 0.0, 0.0], 0.03)));
        twin.tick(1.0 / 60.0, Some(([0.0, 0.0, 0.0], 0.03)));
        assert_eq!(sim.chains[0].points[0].pos, rest[0]);
        let mid = sim.chains[0].points[1].pos;
        assert_on_surface(mid, [0.0, 0.0, 0.0], 0.03);
        assert!(
            mid[0] > 0.029 && mid[1].abs() < 1e-6 && mid[2].abs() < 1e-6,
            "{mid:?}"
        );
        assert_eq!(
            mid, twin.chains[0].points[1].pos,
            "fallback must be deterministic"
        );
    }

    #[test]
    fn coincident_endpoints_stay_finite_and_on_surface_on_successive_ticks() {
        let rest = [[0.0, 0.0, 0.0]; 2];
        let mut sim = sim_with(&rest);
        for tick in 0..3 {
            sim.tick(1.0 / 60.0, Some(([0.0, 0.0, 0.0], 0.03)));
            assert_eq!(
                sim.chains[0].points[0].pos, rest[0],
                "tick {tick}: root pinned"
            );
            let mid = sim.chains[0].points[1].pos;
            assert_on_surface(mid, [0.0, 0.0, 0.0], 0.03);
            assert!(
                mid[0] > 0.029 && mid[1].abs() < 1e-6 && mid[2].abs() < 1e-6,
                "tick {tick}: {mid:?}"
            );
        }
    }
}
