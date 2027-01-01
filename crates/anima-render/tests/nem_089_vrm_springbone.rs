// SPDX-License-Identifier: MIT

//! Deterministic integration tests for the VRM springbone public API.
//!
//! Only the exact public exports are exercised: [`SpringChain`], [`SpringPoint`],
//! [`SpringChain::new`] and [`SpringChain::tick`]. The private vector helpers
//! are re-implemented locally in this test file (not in source).

use anima_render::vrm::springbone::SpringChain;

const EPS: f32 = 1e-5;

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

fn all_finite(chain: &SpringChain) -> bool {
    chain
        .points
        .iter()
        .all(|p| p.pos.iter().all(|v| v.is_finite()))
}

fn chain_3d() -> SpringChain {
    SpringChain::new(
        vec!["h1".into(), "h2".into(), "h3".into()],
        &[[0.0, 0.0, 0.0], [0.0, -0.05, 0.0], [0.0, -0.1, 0.0]],
        0.1,
        1.0,
        [0.0, -1.0, 0.0],
        0.05,
    )
}

#[test]
fn empty_chain_tick_is_noop() {
    // Empty chain list: no points, no rest lengths, fields stored verbatim.
    let mut chain = SpringChain::new(vec![], &[], 1.0, 1.0, [0.0, -1.0, 0.0], 0.0);
    assert!(chain.bone_names.is_empty());
    assert!(chain.points.is_empty());
    assert!(chain.rest_lengths.is_empty());
    assert!((chain.stiffness - 1.0).abs() < EPS);
    assert!((chain.gravity_power - 1.0).abs() < EPS);

    // Tick with and without a collider must not panic or grow the chain.
    chain.tick(1.0 / 60.0, Some(([0.0, 0.0, 0.0], 1.0)));
    chain.tick(100.0, None);
    assert!(chain.points.is_empty());
    assert!(chain.rest_lengths.is_empty());
    assert!(chain.bone_names.is_empty());
}

#[test]
fn zero_dt_keeps_points_at_rest_and_pinned_root() {
    let rest = [[0.0, 0.0, 0.0], [0.0, -0.05, 0.0], [0.0, -0.1, 0.0]];
    let mut chain = chain_3d();
    chain.stiffness = 5.0;
    chain.gravity_power = 3.0;

    // Zero dt: accel * dt^2 == 0 and velocity is zero at rest, so every point
    // stays exactly at rest (prev updated to pos).
    chain.tick(0.0, None);
    for (pt, o) in chain.points.iter().zip(rest.iter()) {
        assert_eq!(pt.pos, *o, "zero-dt pos stays at rest");
        assert_eq!(pt.prev, *o, "zero-dt prev == pos");
    }
    assert!(all_finite(&chain));

    // Zero dt does not disable the collider: a mid joint starting at the sphere
    // centre is still pushed onto its surface, while the root stays pinned.
    let mut chain2 = chain_3d();
    let center = [0.0, -0.05, 0.0];
    chain2.tick(0.0, Some((center, 0.02)));
    assert_eq!(
        chain2.points[0].pos, rest[0],
        "zero-dt root pinned by collider"
    );
    assert!(
        (dist(chain2.points[1].pos, center) - 0.02).abs() < EPS,
        "zero-dt collider push-out lands on surface, got {:?} dist {}",
        chain2.points[1].pos,
        dist(chain2.points[1].pos, center)
    );
}

#[test]
fn large_dt_remains_finite_no_nan_explosion() {
    let root = [0.0; 3];
    let mut chain = chain_3d();
    let mut free = chain_3d();
    for sim in [&mut chain, &mut free] {
        sim.stiffness = 2.0;
        sim.gravity_power = 5.0;
    }
    for tick in 1..=100 {
        chain.tick(10.0, Some((root, 0.1)));
        free.tick(10.0, None);
        for sim in [&chain, &free] {
            assert_eq!(sim.points[0].pos, root, "root moved at tick {tick}");
            assert!(all_finite(sim), "large dt produced NaN/inf at tick {tick}");
            // The full chain reach and the root-centred sphere both measure 0.1.
            for pt in &sim.points {
                assert!(
                    dist(root, pt.pos) <= 0.1 + EPS,
                    "point escaped at tick {tick}: {:?}",
                    pt.pos
                );
            }
        }
        // Sphere push-out overrides the first 0.05 segment, so check lengths without contact.
        for child in 1..=2 {
            let length = dist(free.points[child - 1].pos, free.points[child].pos);
            assert!(
                (length - 0.05).abs() < EPS,
                "segment {child} length was {length} at tick {tick}"
            );
        }
    }
}

#[test]
fn collider_sphere_repels_point_to_surface() {
    let mut chain = chain_3d();
    chain.stiffness = 0.0;
    chain.gravity_power = 0.0;
    chain.drag = 0.0;

    let center = [0.0, -0.05, 0.0];
    chain.tick(1.0 / 60.0, Some((center, 0.02)));

    // Root is pinned and never moved by the collider.
    assert_eq!(chain.points[0].pos, [0.0, 0.0, 0.0]);
    // Mid starts exactly at the sphere centre: the degenerate-radial fallback
    // pushes it away from the parent onto the surface.
    let mid = chain.points[1].pos;
    assert!(
        (dist(mid, center) - 0.02).abs() < EPS,
        "mid must land on sphere surface, got {:?} dist {}",
        mid,
        dist(mid, center)
    );
    assert!(
        mid[1] < center[1],
        "mid must be pushed away from parent: {:?}",
        mid
    );
    assert!(all_finite(&chain));
}

#[test]
fn repeated_tick_sequence_is_deterministic() {
    // Two identically configured chains ticked through the same sequence must
    // produce bit-identical results (no randomness, no clock dependence).
    let mut a = chain_3d();
    let mut b = chain_3d();
    for _ in 0..120 {
        a.tick(1.0 / 60.0, Some(([0.0, 0.02, 0.0], 0.06)));
        b.tick(1.0 / 60.0, Some(([0.0, 0.02, 0.0], 0.06)));
    }
    assert!(all_finite(&a));
    assert!(all_finite(&b));
    for (pa, pb) in a.points.iter().zip(b.points.iter()) {
        assert_eq!(pa.pos, pb.pos, "deterministic pos mismatch");
        assert_eq!(pa.prev, pb.prev, "deterministic prev mismatch");
    }
}

#[test]
fn reset_to_rest_then_retick_matches_fresh_chain() {
    // Reset determinism: after perturbing with a collider, resetting every
    // point to its rest offset (pos == prev) and re-ticking must match a
    // fresh chain ticked the same way.
    let mut chain = chain_3d();
    for _ in 0..30 {
        chain.tick(1.0 / 60.0, Some(([0.0, -0.05, 0.0], 0.02)));
    }
    let offsets = [[0.0, 0.0, 0.0], [0.0, -0.05, 0.0], [0.0, -0.1, 0.0]];
    for (pt, o) in chain.points.iter_mut().zip(offsets.iter()) {
        pt.pos = *o;
        pt.prev = *o;
    }
    assert_eq!(chain.points[0].pos, offsets[0], "reset root pos");
    assert_eq!(chain.points[0].prev, offsets[0], "reset root prev");

    let mut fresh = chain_3d();
    for _ in 0..10 {
        chain.tick(1.0 / 60.0, None);
        fresh.tick(1.0 / 60.0, None);
    }
    assert!(all_finite(&chain));
    assert!(all_finite(&fresh));
    for (pa, pb) in chain.points.iter().zip(fresh.points.iter()) {
        assert_eq!(
            pa.pos, pb.pos,
            "reset-then-retick must match fresh chain pos"
        );
        assert_eq!(
            pa.prev, pb.prev,
            "reset-then-retick must match fresh chain prev"
        );
    }
}
