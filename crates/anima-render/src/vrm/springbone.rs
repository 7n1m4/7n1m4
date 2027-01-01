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
        let mut sim = SpringChain::new(
            vec!["h1".into(), "h2".into(), "h3".into()],
            &[[0.0, 0.0, 0.0], [0.0, -0.05, 0.0], [0.0, -0.1, 0.0]],
            0.1,
            1.0,
            [0.0, -1.0, 0.0],
            0.05,
        );
        for _ in 0..(60 * 5) {
            sim.tick(1.0 / 60.0, Some(([0.0, 0.02, 0.0], 0.06)));
        }
        let tip = sim.points[2].pos;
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

    fn sim_with(rest: &[[f32; 3]]) -> SpringChain {
        let names = (0..rest.len()).map(|i| format!("j{i}")).collect();
        SpringChain::new(names, rest, 0.0, 0.0, [0.0, 1.0, 0.0], 0.0)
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
        assert_eq!(sim.points[0].pos, rest[0]);
        let mid = sim.points[1].pos;
        assert_on_surface(mid, center, 0.02);
        assert!(
            mid[0].abs() < 1e-6 && mid[2].abs() < 1e-6 && mid[1] < center[1],
            "{mid:?}"
        );
        assert_eq!(mid, twin.points[1].pos, "fallback must be deterministic");
        sim.gravity_power = 1.0;
        sim.drag = 0.1;
        for _ in 0..60 {
            sim.tick(1.0 / 60.0, None);
        }
        let chain = &sim;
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
        sim.points[1].pos = [5e-7, 0.01, 0.0];
        sim.points[1].prev = [5e-7, 0.02, 0.0];
        sim.tick(1.0 / 60.0, Some(([0.0, 0.0, 0.0], 0.03)));
        let mid = sim.points[1].pos;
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
        assert_eq!(sim.points[0].pos, rest[0]);
        let mid = sim.points[1].pos;
        assert_on_surface(mid, [0.0, 0.0, 0.0], 0.03);
        assert!(
            mid[0] > 0.029 && mid[1].abs() < 1e-6 && mid[2].abs() < 1e-6,
            "{mid:?}"
        );
        assert_eq!(mid, twin.points[1].pos, "fallback must be deterministic");
    }

    #[test]
    fn coincident_endpoints_stay_finite_and_on_surface_on_successive_ticks() {
        let rest = [[0.0, 0.0, 0.0]; 2];
        let mut sim = sim_with(&rest);
        for tick in 0..3 {
            sim.tick(1.0 / 60.0, Some(([0.0, 0.0, 0.0], 0.03)));
            assert_eq!(sim.points[0].pos, rest[0], "tick {tick}: root pinned");
            let mid = sim.points[1].pos;
            assert_on_surface(mid, [0.0, 0.0, 0.0], 0.03);
            assert!(
                mid[0] > 0.029 && mid[1].abs() < 1e-6 && mid[2].abs() < 1e-6,
                "tick {tick}: {mid:?}"
            );
        }
    }
}

#[cfg(test)]
mod tdd_w143_tests {
    use super::*;

    fn assert_vec_close(actual: [f32; 3], expected: [f32; 3], ctx: &str) {
        for i in 0..3 {
            assert!(
                (actual[i] - expected[i]).abs() < 1e-6,
                "{ctx}: component {i} {} != {} (actual {actual:?}, expected {expected:?})",
                actual[i],
                expected[i]
            );
        }
    }

    #[test]
    fn vec_helpers_add_sub_scale_len_dist_exact() {
        assert_vec_close(
            add([1.0, -2.0, 0.5], [0.25, 2.0, -0.5]),
            [1.25, 0.0, 0.0],
            "add cancels",
        );
        assert_vec_close(
            sub([1.0, -2.0, 0.5], [0.25, 2.0, -0.5]),
            [0.75, -4.0, 1.0],
            "sub",
        );
        assert_vec_close(
            scale([1.0, -2.0, 3.0], 0.0),
            [0.0, 0.0, 0.0],
            "scale by zero",
        );
        assert_vec_close(
            scale([1.0, -2.0, 3.0], -2.0),
            [-2.0, 4.0, -6.0],
            "scale by negative",
        );
        assert!((len([3.0, 4.0, 0.0]) - 5.0).abs() < 1e-6, "3-4-5 triangle");
        assert!((len([0.0, 0.0, 0.0]) - 0.0).abs() < 1e-6, "zero length");
        // dist is argument-order symmetric and zero for coincident points.
        let a = [1.0, 2.0, 3.0];
        let b = [4.0, 6.0, 3.0];
        assert!((dist(a, b) - 5.0).abs() < 1e-6, "dist 3-4-5");
        assert!((dist(a, b) - dist(b, a)).abs() < 1e-6, "dist symmetric");
        assert!((dist(a, a)).abs() < 1e-6, "dist coincident");
    }

    #[test]
    fn normalized_or_none_threshold_and_unit_length() {
        assert_eq!(normalized_or_none([0.0, 0.0, 0.0]), None, "zero vector");
        assert_eq!(
            normalized_or_none([1e-7, 0.0, 0.0]),
            None,
            "below 1e-6 threshold"
        );
        assert_vec_close(
            normalized_or_none([3.0, 0.0, 0.0]).expect("above threshold"),
            [1.0, 0.0, 0.0],
            "+X axis",
        );
        assert_vec_close(
            normalized_or_none([0.0, -2.0, 0.0]).expect("above threshold"),
            [0.0, -1.0, 0.0],
            "-Y axis keeps sign",
        );
        let n = normalized_or_none([1.0, 1.0, 1.0]).expect("diagonal above threshold");
        assert!(
            (len(n) - 1.0).abs() < 1e-6,
            "normalized diagonal must be unit length, got {n:?} len {}",
            len(n)
        );
        // Just above threshold still normalizes (does not return None).
        assert!(
            normalized_or_none([2e-6, 0.0, 0.0]).is_some(),
            "2e-6 exceeds 1e-6 threshold"
        );
    }

    #[test]
    fn new_empty_single_and_multi_preserve_fields_and_rest_lengths() {
        // Empty chain: no points, no rest lengths, fields stored verbatim.
        let empty = SpringChain::new(vec![], &[], 1.5, 2.5, [0.0, -1.0, 0.0], 0.3);
        assert!(empty.bone_names.is_empty());
        assert!(empty.points.is_empty());
        assert!(empty.rest_lengths.is_empty());
        assert!((empty.stiffness - 1.5).abs() < 1e-6);
        assert!((empty.gravity_power - 2.5).abs() < 1e-6);
        assert_vec_close(empty.gravity_dir, [0.0, -1.0, 0.0], "empty gravity_dir");
        assert!((empty.drag - 0.3).abs() < 1e-6);

        // Single joint: one point at rest (pos == prev), zero segment lengths.
        let single = SpringChain::new(
            vec!["only".into()],
            &[[1.0, 2.0, 3.0]],
            0.0,
            0.0,
            [1.0, 0.0, 0.0],
            0.0,
        );
        assert_eq!(single.bone_names, vec!["only".to_string()]);
        assert_eq!(single.points.len(), 1);
        assert!(
            single.rest_lengths.is_empty(),
            "no segments in a single joint"
        );
        assert_vec_close(single.points[0].pos, [1.0, 2.0, 3.0], "single pos");
        assert_vec_close(single.points[0].prev, [1.0, 2.0, 3.0], "single prev == pos");

        // Multi joint: per-segment distances and pos == prev for every point.
        let rest = [[0.0, 0.0, 0.0], [3.0, 4.0, 0.0], [3.0, 4.0, 12.0]];
        let multi = SpringChain::new(
            vec!["a".into(), "b".into(), "c".into()],
            &rest,
            0.1,
            1.0,
            [0.0, -1.0, 0.0],
            0.05,
        );
        assert_eq!(multi.rest_lengths.len(), 2);
        assert!(
            (multi.rest_lengths[0] - 5.0).abs() < 1e-6,
            "segment 0 = 3-4-5"
        );
        assert!(
            (multi.rest_lengths[1] - 12.0).abs() < 1e-6,
            "segment 1 = 12"
        );
        for (pt, o) in multi.points.iter().zip(rest.iter()) {
            assert_vec_close(pt.pos, *o, "multi pos");
            assert_vec_close(pt.prev, *o, "multi prev == pos");
        }
        // Degenerate coincident offsets yield a zero rest length, not a panic/NaN.
        let coincident = SpringChain::new(
            vec!["x".into(), "y".into()],
            &[[0.0; 3]; 2],
            0.0,
            0.0,
            [0.0, 1.0, 0.0],
            0.0,
        );
        assert_eq!(coincident.rest_lengths, vec![0.0]);
    }

    #[test]
    fn tick_with_fewer_than_two_points_is_noop() {
        // Empty chain must not panic and gains no points.
        let mut empty = SpringChain::new(vec![], &[], 1.0, 1.0, [0.0, -1.0, 0.0], 0.0);
        empty.tick(1.0 / 60.0, Some(([0.0, 0.0, 0.0], 1.0)));
        assert!(empty.points.is_empty());

        // Single point: gravity/stiffness/collider must not move it (early return).
        let mut single = SpringChain::new(
            vec!["root".into()],
            &[[0.0, 0.0, 0.0]],
            10.0,
            5.0,
            [0.0, -1.0, 0.0],
            0.0,
        );
        single.tick(1.0 / 60.0, Some(([0.0, 0.0, 0.0], 2.0)));
        assert_vec_close(
            single.points[0].pos,
            [0.0, 0.0, 0.0],
            "single pos unchanged",
        );
        assert_vec_close(
            single.points[0].prev,
            [0.0, 0.0, 0.0],
            "single prev unchanged",
        );
        // Even a huge dt is a no-op for a sub-two-point chain.
        single.tick(100.0, None);
        assert_vec_close(
            single.points[0].pos,
            [0.0, 0.0, 0.0],
            "single pos unchanged after huge dt",
        );
    }

    #[test]
    fn tick_zero_dt_skips_acceleration_but_collider_still_pushes_out() {
        let rest = [[0.0, 0.0, 0.0], [0.0, -0.05, 0.0], [0.0, -0.1, 0.0]];
        // Zero dt, no collider, strong gravity: accel * dt^2 == 0 and vel is
        // zero at rest, so every point stays exactly at rest (prev updated to pos).
        let mut sim = SpringChain::new(
            vec!["h1".into(), "h2".into(), "h3".into()],
            &rest,
            5.0,
            3.0,
            [0.0, -1.0, 0.0],
            0.0,
        );
        sim.tick(0.0, None);
        for (pt, o) in sim.points.iter().zip(rest.iter()) {
            assert_vec_close(pt.pos, *o, "zero-dt pos stays at rest");
            assert_vec_close(pt.prev, *o, "zero-dt prev == pos");
        }

        // Zero dt does not disable the collider: a mid joint inside the sphere
        // is still pushed onto its surface.
        let mut sim = SpringChain::new(
            vec!["h1".into(), "h2".into(), "h3".into()],
            &rest,
            0.0,
            0.0,
            [0.0, 1.0, 0.0],
            0.0,
        );
        let center = [0.0, -0.05, 0.0];
        sim.tick(0.0, Some((center, 0.02)));
        let mid = sim.points[1].pos;
        assert!(
            (dist(mid, center) - 0.02).abs() < 1e-6,
            "zero-dt collider push-out must land on surface, got {mid:?} dist {}",
            dist(mid, center)
        );
        // Root is pinned even by the collider.
        assert_vec_close(sim.points[0].pos, rest[0], "zero-dt root pinned");
    }

    #[test]
    fn tick_none_leaves_point_at_centre_but_some_pushes_it_out() {
        let rest = [[0.0, 0.0, 0.0], [0.0, -0.05, 0.0]];
        let center = [0.0, -0.05, 0.0]; // exactly at the child joint

        // None disables collision entirely: with zero forces the child stays
        // at the sphere centre (segment length already equals rest length).
        let mut no_collider = SpringChain::new(
            vec!["root".into(), "tip".into()],
            &rest,
            0.0,
            0.0,
            [0.0, 1.0, 0.0],
            0.0,
        );
        no_collider.tick(1.0 / 60.0, None);
        assert_vec_close(
            no_collider.points[1].pos,
            center,
            "None collider must not push the child",
        );

        // Same setup with Some: the child is pushed out to the surface.
        let mut with_collider = SpringChain::new(
            vec!["root".into(), "tip".into()],
            &rest,
            0.0,
            0.0,
            [0.0, 1.0, 0.0],
            0.0,
        );
        with_collider.tick(1.0 / 60.0, Some((center, 0.02)));
        let tip = with_collider.points[1].pos;
        assert!(
            (dist(tip, center) - 0.02).abs() < 1e-6,
            "Some collider must push tip onto surface, got {tip:?}"
        );
        assert!(
            dist(tip, center) > 0.0,
            "tip must no longer sit at the centre"
        );
    }

    #[test]
    fn tick_missing_rest_length_uses_default_segment() {
        // rest_lengths shorter than points-1 (empty here): tick falls back to
        // the 0.05 default instead of panicking or skipping the constraint.
        let mut sim = SpringChain::new(
            vec!["root".into(), "tip".into()],
            &[[0.0, 0.0, 0.0], [0.1, 0.0, 0.0]],
            0.0,
            0.0,
            [0.0, 1.0, 0.0],
            0.0,
        );
        sim.rest_lengths.clear();
        assert!(sim.rest_lengths.is_empty());
        sim.tick(1.0 / 60.0, None);
        let tip = sim.points[1].pos;
        assert!(
            (dist(sim.points[0].pos, tip) - 0.05).abs() < 1e-6,
            "fallback rest 0.05 must pull tip to 0.05 from root, got {tip:?} dist {}",
            dist(sim.points[0].pos, tip)
        );
        assert!(
            tip[0] > 0.0 && tip[1].abs() < 1e-6 && tip[2].abs() < 1e-6,
            "tip must stay on +X axis: {tip:?}"
        );
    }

    #[test]
    fn tick_drag_above_one_clamps_velocity_to_zero() {
        // (1.0 - drag).max(0.0): drag > 1 must zero the velocity term rather
        // than reversing/flipping the point through the root.
        let mut sim = SpringChain::new(
            vec!["root".into(), "tip".into()],
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            0.0,
            0.0,
            [0.0, 1.0, 0.0],
            5.0, // > 1: unclamped factor would be -4
        );
        // Large +X velocity: pos - prev = [1, 0, 0].
        sim.points[1].prev = [0.0, 0.0, 0.0];
        sim.tick(1.0 / 60.0, None);
        let tip = sim.points[1];
        assert_vec_close(
            tip.pos,
            [1.0, 0.0, 0.0],
            "excess drag zeros velocity, tip stays",
        );
        assert_vec_close(tip.prev, [1.0, 0.0, 0.0], "prev updated to pre-step pos");
        assert!(
            tip.pos[0] > 0.0,
            "tip must not flip to the -X side from a negative velocity factor: {:?}",
            tip.pos
        );

        // Contrast: drag == 0 keeps the velocity, which the distance
        // constraint then projects back onto the rest-length sphere, and
        // prev records the pre-step position regardless.
        let mut free = SpringChain::new(
            vec!["root".into(), "tip".into()],
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            0.0,
            0.0,
            [0.0, 1.0, 0.0],
            0.0,
        );
        free.points[1].prev = [0.0, 0.0, 0.0];
        free.tick(1.0 / 60.0, None);
        assert_vec_close(
            free.points[1].prev,
            [1.0, 0.0, 0.0],
            "free prev == pre-step pos",
        );
        // Constraint restores unit distance from the pinned root.
        assert!(
            (dist(free.points[0].pos, free.points[1].pos) - 1.0).abs() < 1e-6,
            "free tip must return to rest length 1, got {:?}",
            free.points[1].pos
        );
    }
}
