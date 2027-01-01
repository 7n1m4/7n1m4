// SPDX-License-Identifier: MIT
//! Deterministic integration tests for edge cases of
//! `anima_render::vrm::morph` (public exports only: `collect_morph_targets`
//! and `MorphTarget`).
//!
//! Covers morph weight clamping ([0,1] neutral default), empty target meshes,
//! zero weight no-op, and finite vertex offsets.

use anima_render::vrm::doc::{ExprPreset1, Expressions1, MorphBind1, Vrm1, VrmExtensions};
use anima_render::vrm::morph::{collect_morph_targets, MorphTarget};
use anima_render::vrm::VrmDocument;

fn doc_from(
    primitives: serde_json::Value,
    nodes: serde_json::Value,
    floats: &[f32],
    extensions: VrmExtensions,
) -> VrmDocument {
    let blob: Vec<u8> = floats.iter().flat_map(|v| v.to_le_bytes()).collect();
    let n_acc = floats.len() / 3;
    let acc = |i: usize| {
        serde_json::json!({
            "bufferView": i, "componentType": 5126, "count": 1, "type": "VEC3"
        })
    };
    let root: gltf::json::Root = serde_json::from_value(serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": blob.len()}],
        "bufferViews": (0..n_acc.max(1)).map(|i| serde_json::json!({"buffer": 0, "byteOffset": i * 12, "byteLength": 12})).collect::<Vec<_>>(),
        "accessors": (0..n_acc).map(acc).collect::<Vec<_>>(),
        "meshes": [{"primitives": primitives}],
        "nodes": nodes,
    }))
    .unwrap();
    VrmDocument {
        gltf: gltf::Document::from_json_without_validation(root),
        blob,
        extensions,
    }
}

fn expr1(binds: Vec<MorphBind1>) -> ExprPreset1 {
    ExprPreset1 {
        morph_target_binds: binds,
        texture_binds: vec![],
        is_binary: false,
    }
}

/// Weight clamping: freshly collected targets always start at the neutral
/// weight 0.0, inside [0, 1]. morph.rs never writes out-of-range weights;
/// the expression engine clamps at consumption time.
#[test]
fn collected_weights_start_neutral_in_unit_interval() {
    let mut expressions = Expressions1::default();
    expressions.preset.insert(
        "happy".into(),
        expr1(vec![MorphBind1 { node: 0, index: 0 }]),
    );
    let doc = doc_from(
        serde_json::json!([{
            "attributes": {"POSITION": 0},
            "targets": [{"POSITION": 1}],
        }]),
        serde_json::json!([{"mesh": 0}]),
        &[0.0, 0.0, 0.0, 3.0, 0.0, 0.0],
        VrmExtensions {
            vrm1: Some(Vrm1 {
                expressions,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let targets = collect_morph_targets(&doc);
    assert_eq!(targets.len(), 1);
    assert!(targets.iter().all(|t| (0.0..=1.0).contains(&t.weight)));
    assert_eq!(targets[0].weight, 0.0);
}

/// Empty target meshes: a mesh with no primitives contributes nothing.
#[test]
fn empty_mesh_no_primitives_yields_no_targets() {
    let mut expressions = Expressions1::default();
    expressions.preset.insert(
        "happy".into(),
        expr1(vec![MorphBind1 { node: 0, index: 0 }]),
    );
    let doc = doc_from(
        serde_json::json!([]),
        serde_json::json!([{"mesh": 0}]),
        &[],
        VrmExtensions {
            vrm1: Some(Vrm1 {
                expressions,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    assert!(collect_morph_targets(&doc).is_empty());
}

/// Empty target meshes: a primitive with no targets contributes nothing.
#[test]
fn primitive_no_targets_yields_no_targets() {
    let mut expressions = Expressions1::default();
    expressions.preset.insert(
        "happy".into(),
        expr1(vec![MorphBind1 { node: 0, index: 0 }]),
    );
    let doc = doc_from(
        serde_json::json!([{"attributes": {"POSITION": 0}}]),
        serde_json::json!([{"mesh": 0}]),
        &[0.0, 0.0, 0.0],
        VrmExtensions {
            vrm1: Some(Vrm1 {
                expressions,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    assert!(collect_morph_targets(&doc).is_empty());
}

/// Zero weight no-op: a target collected at weight 0.0 contributes no vertex
/// offset (identity) under any application weight.
#[test]
fn zero_weight_is_neutral_no_op() {
    use anima_render::vrm::engine::Engine;

    let mut expressions = Expressions1::default();
    expressions.preset.insert(
        "happy".into(),
        expr1(vec![MorphBind1 { node: 0, index: 0 }]),
    );
    let doc = doc_from(
        serde_json::json!([{
            "attributes": {"POSITION": 0},
            "targets": [{"POSITION": 1}],
        }]),
        serde_json::json!([{"mesh": 0}]),
        &[0.0, 0.0, 0.0, 3.0, 0.0, 0.0],
        VrmExtensions {
            vrm1: Some(Vrm1 {
                expressions,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let targets = collect_morph_targets(&doc);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].weight, 0.0);
    // A zero-weight target is a no-op: applying it leaves the vertex unchanged.
    let applied: [f32; 3] = [
        targets[0].position_deltas[0][0] * targets[0].weight,
        targets[0].position_deltas[0][1] * targets[0].weight,
        targets[0].position_deltas[0][2] * targets[0].weight,
    ];
    assert_eq!(applied, [0.0, 0.0, 0.0]);

    let rest = [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let deltas = [[3.0, 0.0, 0.0], [0.0, -2.0, 0.0], [0.0, 0.0, 0.0]];
    let bin: Vec<u8> = rest
        .into_iter()
        .chain(deltas)
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    let root = serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 36},
            {"buffer": 0, "byteOffset": 36, "byteLength": 36}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
             "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3",
             "min": [0, -2, 0], "max": [3, 0, 0]}
        ],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{
            "attributes": {"POSITION": 0}, "targets": [{"POSITION": 1}]
        }]}],
        "extensionsUsed": ["VRMC_vrm"],
        "extensions": {"VRMC_vrm": {"expressions": {"preset": {
            "happy": {"morphTargetBinds": [{"node": 0, "index": 0}]}
        }}}}
    });
    let glb = gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(&root).unwrap().into(),
        bin: Some(bin.into()),
    };
    let file = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
    std::fs::write(file.path(), glb.to_vec().unwrap()).unwrap();
    let mut engine = Engine::load(file.path()).unwrap();
    let assert_positions = |engine: &Engine, expected: [[f32; 3]; 3]| {
        let vertices = engine.vertex_floats(0).unwrap();
        assert_eq!(vertices.len(), 3 * 16);
        for (vertex, xyz) in vertices.as_chunks::<16>().0.iter().zip(expected) {
            assert_eq!(&vertex[..3], &xyz);
        }
    };
    let active = [[3.0, 0.0, 0.0], [1.0, -2.0, 0.0], [0.0, 1.0, 0.0]];
    for (weight, expected) in [(0.0, rest), (1.0, active), (0.0, rest)] {
        engine.set_expression_weight("happy", weight);
        // Settle the managed 500 ms transition with ticks capped at 100 ms.
        for _ in 0..6 {
            engine.tick(100.0);
        }
        assert_positions(&engine, expected);
    }
    engine.tick(100.0);
    assert_positions(&engine, rest);
}

/// Finite vertex offsets are preserved exactly through collection.
#[test]
fn finite_vertex_offsets_preserved_exactly() {
    let mut expressions = Expressions1::default();
    expressions.preset.insert(
        "happy".into(),
        expr1(vec![MorphBind1 { node: 0, index: 0 }]),
    );
    // One vertex with finite, non-integer offsets.
    let doc = doc_from(
        serde_json::json!([{
            "attributes": {"POSITION": 0},
            "targets": [{"POSITION": 1}],
        }]),
        serde_json::json!([{"mesh": 0}]),
        &[
            0.0, 0.0, 0.0, // base POSITION (ignored)
            0.25, -0.5, 1.25, // vertex 0 delta
        ],
        VrmExtensions {
            vrm1: Some(Vrm1 {
                expressions,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let targets = collect_morph_targets(&doc);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].position_deltas.len(), 1);
    assert!(targets[0]
        .position_deltas
        .iter()
        .all(|d| d.iter().all(|v| v.is_finite())));
    assert_eq!(targets[0].position_deltas, vec![[0.25, -0.5, 1.25]]);
    assert!(targets[0]
        .normal_deltas
        .iter()
        .all(|d| d.iter().all(|v| v.is_finite())));
}

/// Finite vertex offsets: normal deltas are finite and match position count.
#[test]
fn finite_normal_offsets_match_position_count() {
    let mut expressions = Expressions1::default();
    expressions.preset.insert(
        "happy".into(),
        expr1(vec![MorphBind1 { node: 0, index: 0 }]),
    );
    let doc = doc_from(
        serde_json::json!([{
            "attributes": {"POSITION": 0, "NORMAL": 2},
            "targets": [{"POSITION": 1, "NORMAL": 3}],
        }]),
        serde_json::json!([{"mesh": 0}]),
        &[
            0.0, 0.0, 0.0, // base POSITION
            1.0, 0.0, 0.0, // target POSITION (1 vertex)
            0.0, 1.0, 0.0, // base NORMAL
            0.0, 0.0, 1.0, // target NORMAL (1 vertex)
        ],
        VrmExtensions {
            vrm1: Some(Vrm1 {
                expressions,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let targets = collect_morph_targets(&doc);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].position_deltas.len(), 1);
    assert_eq!(targets[0].normal_deltas.len(), 1);
    assert_eq!(targets[0].position_deltas, vec![[1.0, 0.0, 0.0]]);
    assert_eq!(targets[0].normal_deltas, vec![[0.0, 0.0, 1.0]]);
    assert!(targets[0]
        .position_deltas
        .iter()
        .chain(targets[0].normal_deltas.iter())
        .all(|d| d.iter().all(|v| v.is_finite())));
    // The MorphTarget is constructible with all public fields set.
    let _ = MorphTarget {
        mesh: targets[0].mesh,
        primitive: targets[0].primitive,
        target: targets[0].target,
        preset: targets[0].preset.clone(),
        position_deltas: targets[0].position_deltas.clone(),
        normal_deltas: targets[0].normal_deltas.clone(),
        weight: targets[0].weight,
    };
}
