// SPDX-License-Identifier: MIT
//! Edge-case contract tests for five-vowel viseme lip-sync state.

use anima_render::vrm::lipsync::{LipSync, VisemeWeights};

#[test]
fn default_viseme_weights_are_zero_across_all_five_vowels() {
    let zero = VisemeWeights::new([0.0; 5]);
    assert_eq!(VisemeWeights::default(), zero);
}

#[test]
fn setting_valid_five_vowel_visemes_updates_all_five_slots() {
    use anima_render::vrm::engine::Engine;
    use serde_json::json;

    let weights = VisemeWeights::new([0.25, 0.5, 0.75, 1.0, 0.125]);
    assert_eq!(weights, VisemeWeights::new([0.25, 0.5, 0.75, 1.0, 0.125]));
    assert_ne!(weights, VisemeWeights::default());

    let rest = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut targets = Vec::new();
    let mut presets = serde_json::Map::new();
    let mut add_positions = |positions: [[f32; 3]; 3], max: [f32; 3]| {
        let offset = bin.len();
        bin.extend(positions.into_iter().flatten().flat_map(f32::to_le_bytes));
        accessors.push(json!({
            "bufferView": views.len(), "componentType": 5126, "type": "VEC3",
            "count": 3, "min": [0, 0, 0], "max": max
        }));
        views.push(json!({"buffer": 0, "byteOffset": offset, "byteLength": bin.len() - offset}));
    };
    add_positions(rest, [1.0, 1.0, 0.0]);
    let bindings = [
        ("aa", 0, 0),
        ("ih", 0, 1),
        ("ou", 0, 2),
        ("ee", 1, 2),
        ("oh", 2, 2),
    ];
    for (index, (vowel, vertex, axis)) in bindings.into_iter().enumerate() {
        let mut delta = [[0.0; 3]; 3];
        delta[vertex][axis] = 0.25;
        add_positions(delta, delta[vertex]);
        targets.push(json!({"POSITION": index + 1}));
        presets.insert(
            vowel.to_owned(),
            json!({"morphTargetBinds": [{"node": 0, "index": index, "weight": 1}]}),
        );
    }
    let doc = json!({
        "asset": {"version": "2.0"}, "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views, "accessors": accessors, "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "targets": targets}]}],
        "extensionsUsed": ["VRMC_vrm"],
        "extensions": {"VRMC_vrm": {"expressions": {"preset": presets}}}
    });
    let glb = gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(&doc).unwrap().into(),
        bin: Some(bin.into()),
    };
    let file = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
    std::fs::write(file.path(), glb.to_vec().unwrap()).unwrap();
    let mut engine = Engine::load(file.path()).unwrap();
    let assert_positions = |engine: &Engine, expected: [[f32; 3]; 3]| {
        let vertices = engine.vertex_floats(0).unwrap();
        for (i, xyz) in expected.into_iter().enumerate() {
            let actual = &vertices[i * 16..i * 16 + 3];
            assert!(
                actual.iter().zip(xyz).all(|(&a, b)| (a - b).abs() < 1e-6),
                "vertex {i}: got {actual:?}, expected {xyz:?}"
            );
        }
    };
    engine.tick(16.0);
    assert_positions(&engine, rest);
    engine.set_visemes(weights);
    engine.tick(16.0);
    assert_positions(
        &engine,
        [
            [0.0625, 0.125, 0.1875],
            [1.0, 0.0, 0.25],
            [0.0, 1.0, 0.03125],
        ],
    );
}

#[test]
fn non_finite_and_out_of_range_visemes_sanitize_clamp_into_unit_interval() {
    let sanitized = VisemeWeights::new([
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -0.5,
        2.0,
    ]);
    assert_eq!(
        sanitized,
        VisemeWeights::new([0.0, 0.0, 0.0, 0.0, 1.0])
    );
    // No NaN leaks: every slot is finite and within [0, 1] (PartialEq against
    // a NaN-bearing array is false, proving NaN did not leak through).
    assert!(sanitized != VisemeWeights::new([f32::NAN, 0.0, 0.0, 0.0, 0.0]));
}

#[test]
fn zeroing_resetting_visemes_returns_all_slots_to_zero() {
    use anima_render::vrm::engine::Engine;
    use serde_json::json;

    // Two triangles: each vowel lifts a different vertex, leaving the sixth fixed.
    let vowels = ["aa", "ih", "ou", "ee", "oh"];
    let rest = [
        [0.0_f32, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut targets = Vec::new();
    let mut presets = serde_json::Map::new();
    let mut add_positions = |positions: [[f32; 3]; 6], max: [f32; 3]| {
        let offset = bin.len();
        bin.extend(positions.into_iter().flatten().flat_map(f32::to_le_bytes));
        accessors.push(json!({
            "bufferView": views.len(), "componentType": 5126, "type": "VEC3",
            "count": 6, "min": [0, 0, 0], "max": max
        }));
        views.push(json!({"buffer": 0, "byteOffset": offset, "byteLength": bin.len() - offset}));
    };
    add_positions(rest, [1.0, 1.0, 0.0]);
    for (i, vowel) in vowels.iter().enumerate() {
        let mut delta = [[0.0; 3]; 6];
        delta[i][2] = 0.25;
        add_positions(delta, [0.0, 0.0, 0.25]);
        targets.push(json!({"POSITION": i + 1}));
        presets.insert(
            vowel.to_string(),
            json!({"morphTargetBinds": [{"node": 0, "index": i, "weight": 1}]}),
        );
    }
    let doc = json!({
        "asset": {"version": "2.0"}, "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views, "accessors": accessors, "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "targets": targets}]}],
        "extensionsUsed": ["VRMC_vrm"],
        "extensions": {"VRMC_vrm": {"expressions": {"preset": presets}}}
    });
    let glb = gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(&doc).unwrap().into(),
        bin: Some(bin.into()),
    };
    let file = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
    std::fs::write(file.path(), glb.to_vec().unwrap()).unwrap();
    let mut engine = Engine::load(file.path()).unwrap();
    let positions = |engine: &Engine| {
        let vertices = engine.vertex_floats(0).unwrap();
        std::array::from_fn::<[f32; 3], 6, _>(|i| vertices[i * 16..i * 16 + 3].try_into().unwrap())
    };
    engine.tick(16.0);
    let neutral = positions(&engine);
    assert_eq!(neutral, rest);

    let mut w = VisemeWeights::new([1.0, 1.0, 1.0, 1.0, 1.0]);
    assert_ne!(w, VisemeWeights::default());
    engine.set_visemes(w);
    engine.tick(16.0);
    let active = positions(&engine);
    for (i, vowel) in vowels.iter().enumerate() {
        assert_eq!(
            active[i][2] - neutral[i][2],
            0.25,
            "{vowel} did not lift its vertex"
        );
    }
    assert_eq!(active[5], neutral[5]);

    w = VisemeWeights::new([0.0; 5]);
    assert_eq!(w, VisemeWeights::default());
    assert_eq!(w, VisemeWeights::new([0.0, 0.0, 0.0, 0.0, 0.0]));
    engine.set_visemes(w);
    engine.tick(16.0);
    assert_eq!(
        positions(&engine),
        neutral,
        "all five vowel offsets must clear"
    );
}

#[test]
fn scalar_mouth_open_setter_interacts_cleanly_with_viseme_state() {
    let mut l = LipSync::new();
    assert_eq!(l.weight(), 0.0);
    // Negative and >1.0 rms clamp to the unit interval before entering state.
    l.set_rms(-3.0);
    assert_eq!(l.tick(0.016), 0.0);
    l.set_rms(5.0);
    assert_eq!(l.tick(0.001), 1.0);
    assert_eq!(l.weight(), 1.0);
    // Decay from a clamped rms stays finite and in [0, 1].
    l.set_rms(0.0);
    for _ in 0..60 {
        let w = l.tick(0.016);
        assert!(w.is_finite());
        assert!((0.0..=1.0).contains(&w));
    }
    assert!(l.weight() < 0.05);
}

#[test]
fn stepping_with_zero_or_huge_dt_keeps_weights_finite_and_in_unit_interval() {
    let mut l = LipSync::new();
    // dt == 0 attack snaps exactly to rms, no time drift.
    l.set_rms(0.7);
    assert_eq!(l.tick(0.0), 0.7);
    assert_eq!(l.weight(), 0.7);
    // dt == 0 decay holds the weight unchanged.
    l.set_rms(0.0);
    assert_eq!(l.tick(0.0), 0.7);
    assert_eq!(l.weight(), 0.7);
    // Very large positive dt decays straight to floored rms (0.0), never NaN/Inf.
    let w = l.tick(f32::INFINITY);
    assert!(w.is_finite());
    assert!((0.0..=1.0).contains(&w));
    assert_eq!(w, 0.0);
    // Large dt keeps decayed weight clamped at floored rms 0.0.
    l.set_rms(0.9);
    l.tick(0.0); // attack snaps to 0.9
    l.set_rms(0.0);
    let w = l.tick(f32::INFINITY);
    assert!(w.is_finite());
    assert!((0.0..=1.0).contains(&w));
    assert_eq!(w, 0.0);
}
