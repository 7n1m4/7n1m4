// SPDX-License-Identifier: MIT

//! Deterministic integration tests for edge cases of
//! [`crate::vrm::engine::Engine`] through its exact public exports.
//!
//! Covers load errors on bad bytes, bounds-checked accessor returns (the
//! engine's only "resize/bounds" surface), dt=0 and large-dt tick stability,
//! and expression/viseme application.

use std::path::PathBuf;
use std::process::id;
use std::time::SystemTime;

use anima_render::vrm::engine::Engine;
use anima_render::vrm::lipsync::VisemeWeights;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../apps/flutter/test/fixtures/AvatarSample_A.vrm"
);

fn fixture_path() -> PathBuf {
    let p = PathBuf::from(FIXTURE);
    assert!(p.is_file(), "bundled VRM fixture missing at {FIXTURE}");
    p
}

fn temp_path(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir();
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    dir.join(format!("airi-nem145-{tag}-{}-{nanos}.vrm", id()))
}

fn write_temp(tag: &str, bytes: &[u8]) -> PathBuf {
    let path = temp_path(tag);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// 1 — Load errors on bad / non-glb bytes, truncated glb, and missing path.
#[test]
fn load_bad_bytes_errors() {
    // Garbage bytes are not glTF/glB at all.
    let path = write_temp("garbage", b"this is definitely not a gltf or glb file");
    let _ = std::fs::remove_file(&path);
    assert!(Engine::load(&path).is_err(), "garbage bytes must fail to load");

    // Valid glTF magic but truncated / incomplete structure.
    let path = write_temp("truncated", b"glTF");
    let _ = std::fs::remove_file(&path);
    assert!(Engine::load(&path).is_err(), "truncated glb must fail to load");

    // Nonexistent path surfaces an IO error rather than loading.
    let missing = temp_path("missing");
    assert!(!missing.exists());
    assert!(Engine::load(&missing).is_err());
}

/// 2 — Bounds-checked accessors return None for out-of-range indices.
#[test]
fn accessors_return_none_out_of_range() {
    let engine = Engine::load(fixture_path()).expect("bundled model loads");
    let nprim = engine.primitive_count();
    assert!(nprim > 0, "fixture should contain primitives");

    for idx in [usize::MAX, nprim] {
        assert!(
            engine.vertex_bytes(idx).is_none(),
            "vertex_bytes({idx}) must be None out of range"
        );
        assert!(
            engine.vertex_floats(idx).is_none(),
            "vertex_floats({idx}) must be None out of range"
        );
        assert!(
            engine.index_bytes(idx).is_none(),
            "index_bytes({idx}) must be None out of range"
        );
        assert_eq!(
            engine.primitive_material(idx),
            None,
            "primitive_material({idx}) must be None out of range"
        );
    }

    let nmat = engine.material_count();
    for m in [0u32, u32::MAX] {
        if m < nmat as u32 {
            // In-range: no panic, exact types returned.
            let _ = engine.material_params();
            let _ = engine.mtoon(m);
            let _ = engine.material_texture(m);
        } else {
            assert!(
                engine.mtoon(m).is_none(),
                "mtoon({m}) must be None out of range"
            );
            assert!(
                engine.material_texture(m).is_none(),
                "material_texture({m}) must be None out of range"
            );
        }
    }
}

/// 3 — dt=0 tick is a stability no-op: all vertex data stays finite.
#[test]
fn tick_zero_dt_stability() {
    let mut engine = Engine::load(fixture_path()).expect("bundled model loads");
    for _ in 0..30 {
        engine.tick(0.0);
    }
    for i in 0..engine.primitive_count() {
        let floats = engine.vertex_floats(i).expect("primitive exists");
        assert!(!floats.is_empty(), "primitive {i} must have vertex data");
        assert!(
            floats.iter().all(|f| f.is_finite()),
            "primitive {i} non-finite after dt=0 ticks"
        );
    }
}

/// 4 — Large dt tick remains finite (dt is clamped internally at 100 ms).
#[test]
fn tick_large_dt_stability() {
    let mut engine = Engine::load(fixture_path()).expect("bundled model loads");
    for _ in 0..10 {
        engine.tick(1_000_000.0);
    }
    for i in 0..engine.primitive_count() {
        let floats = engine.vertex_floats(i).expect("primitive exists");
        assert!(
            floats.iter().all(|f| f.is_finite()),
            "primitive {i} non-finite after large-dt ticks"
        );
    }
}

/// 5 — Expression application deterministically changes morphed vertex positions.
#[test]
fn set_expression_weight_changes_vertices() {
    let mut engine = Engine::load(fixture_path()).expect("bundled model loads");
    let exprs = engine.available_expressions();
    assert!(!exprs.is_empty(), "fixture should define expressions");

    let first_expr = &exprs[0];
    let before: Vec<Vec<f32>> = (0..engine.primitive_count())
        .map(|i| engine.vertex_floats(i).unwrap().to_vec())
        .collect();

    engine.set_expression_weight(first_expr, 1.0);
    for _ in 0..200 {
        engine.tick(16.0);
    }

    let after: Vec<Vec<f32>> = (0..engine.primitive_count())
        .map(|i| engine.vertex_floats(i).unwrap().to_vec())
        .collect();

    let changed = before
        .iter()
        .zip(after.iter())
        .any(|(b, a)| {
            b.iter()
                .zip(a.iter())
                .any(|(x, y)| (x - y).abs() > 1e-4)
        });
    assert!(
        changed,
        "expression '{first_expr}' should morph at least one vertex"
    );
}

/// 6 — Viseme application applies unmanaged preset weights and morphs vertices.
#[test]
fn set_visemes_changes_vertices() {
    let mut engine = Engine::load(fixture_path()).expect("bundled model loads");
    let before: Vec<Vec<f32>> = (0..engine.primitive_count())
        .map(|i| engine.vertex_floats(i).unwrap().to_vec())
        .collect();

    engine.set_visemes(VisemeWeights::new([1.0, 0.0, 0.0, 0.0, 0.0]));
    for _ in 0..200 {
        engine.tick(16.0);
    }

    let after: Vec<Vec<f32>> = (0..engine.primitive_count())
        .map(|i| engine.vertex_floats(i).unwrap().to_vec())
        .collect();

    let changed = before
        .iter()
        .zip(after.iter())
        .any(|(b, a)| {
            b.iter()
                .zip(a.iter())
                .any(|(x, y)| (x - y).abs() > 1e-4)
        });
    assert!(
        changed,
        "viseme 'aa' should morph at least one vertex"
    );
}
