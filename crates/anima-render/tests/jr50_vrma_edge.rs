// SPDX-License-Identifier: MIT

//! Edge-case tests for `VRMC_vrm_animation` GLB decoding and sampling.
//!
//! Covers malformed inputs, missing extensions, expression-track filtering,
//! and clamped/looped sampling boundaries.

use anima_render::vrm::vrma::{build_test_vrma_glb, VrmaAnimation, VrmaClip};

fn near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.0001, "{actual} != {expected}");
}

fn unit_quat(q: [f32; 4]) {
    let len: f32 = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    near(len, 1.0);
    assert!(
        q.iter().all(|v| v.is_finite()),
        "nonfinite quaternion {q:?}"
    );
}

/// Minimal glTF 2.0 GLB packer for synthetic malformed/valid documents.
fn pack_glb(document: &serde_json::Value, binary: &[u8]) -> Vec<u8> {
    let mut json_bytes = serde_json::to_vec(document).unwrap();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let mut padded = binary.to_vec();
    while !padded.len().is_multiple_of(4) {
        padded.push(0);
    }
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"glTF");
    bytes.extend_from_slice(&2_u32.to_le_bytes());
    bytes.extend_from_slice(&(28u32 + json_bytes.len() as u32 + padded.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"JSON");
    bytes.extend_from_slice(&json_bytes);
    bytes.extend_from_slice(&(padded.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"BIN\0");
    bytes.extend_from_slice(&padded);
    bytes
}

fn valid_glb_without_extension() -> Vec<u8> {
    let document = serde_json::json!({
        "asset": { "version": "2.0" },
        "nodes": [{"name": "Hips"}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
        "animations": [{
            "name": "no-ext",
            "samplers": [{"input": 0, "output": 0, "interpolation": "LINEAR"}],
            "channels": [{"sampler": 0, "target": {"node": 0, "path": "rotation"}}]
        }],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 1, "type": "SCALAR"},
            {"bufferView": 1, "componentType": 5126, "count": 1, "type": "VEC4"}
        ],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 4},
            {"buffer": 0, "byteOffset": 4, "byteLength": 16}
        ],
        "buffers": [{"byteLength": 20}]
    });
    let mut binary = Vec::new();
    binary.extend_from_slice(&0.0f32.to_le_bytes());
    for _ in 0..4 {
        binary.extend_from_slice(&0.0f32.to_le_bytes());
    }
    pack_glb(&document, &binary)
}

fn authored_clip(name: &str, duration: f32) -> VrmaClip {
    let animation: VrmaAnimation = serde_json::from_value(serde_json::json!({
        "name": name,
        "duration": duration,
        "loop": false,
        "tracks": {
            "spine": [
                { "t": 0.0, "r": [0.0, 0.0, 0.0] },
                { "t": duration, "r": [0.0, 0.0, 90.0] }
            ]
        },
        "hips": [{ "t": 0.0, "p": [0.0, 1.0, 0.0] }],
        "expressions": {}
    }))
    .unwrap();
    let bytes = build_test_vrma_glb(&animation).unwrap();
    VrmaClip::from_glb(&bytes, [0.0, 1.0, 0.0]).unwrap()
}

#[test]
fn empty_bytes_and_bad_magic_return_error() {
    // Empty input: fails the GLB magic/header length check, no panic.
    let result = VrmaClip::from_glb(&[], [0.0, 1.0, 0.0]);
    assert!(
        result.is_err(),
        "empty bytes should error, got {:?}",
        result
    );

    // Bad magic: first four bytes are not "glTF".
    let bad_magic = b"NotAGLTF!!!!!!"; // 14 bytes, first 4 wrong
    let result = VrmaClip::from_glb(bad_magic, [0.0, 1.0, 0.0]);
    assert!(result.is_err(), "bad magic should error, got {:?}", result);
}

#[test]
fn truncated_header_and_length_mismatch_return_error() {
    // Truncated header: only the magic, fewer than 12 bytes.
    let truncated = b"glTF";
    let result = VrmaClip::from_glb(truncated, [0.0, 1.0, 0.0]);
    assert!(
        result.is_err(),
        "truncated header should error, got {:?}",
        result
    );

    // Declared GLB length does not match the actual input length.
    let mut header = Vec::new();
    header.extend_from_slice(b"glTF");
    header.extend_from_slice(&2_u32.to_le_bytes());
    header.extend_from_slice(&1000u32.to_le_bytes()); // claims 1000 bytes
    let result = VrmaClip::from_glb(&header, [0.0, 1.0, 0.0]);
    assert!(
        result.is_err(),
        "length mismatch should error, got {:?}",
        result
    );
}

#[test]
fn valid_glb_without_vrma_extension_fails() {
    let glb = valid_glb_without_extension();
    let result = VrmaClip::from_glb(&glb, [0.0, 1.0, 0.0]);
    assert!(
        result.is_err(),
        "missing VRMC_vrm_animation extension should error, got {:?}",
        result
    );
}

#[test]
fn valid_vrma_glb_parses_tracks_and_duration() {
    let clip = authored_clip("edge-clip", 2.0);
    assert_eq!(clip.name(), "edge-clip");
    near(clip.duration_secs(), 2.0);
    assert!(!clip.default_loop());

    // At t = 0 the spine holds its first keyframe (identity rotation).
    let pose = clip.sample(0.0, false);
    let rotation = pose.rotations.get("spine").expect("spine rotation track");
    near(rotation[0], 0.0);
    near(rotation[1], 0.0);
    near(rotation[2], 0.0);
    near(rotation[3], 1.0);
    unit_quat(*rotation);

    // Hips are anchored to the model initial hip position.
    let hips = pose.hips_translation.expect("hips translation");
    near(hips[0], 0.0);
    near(hips[1], 1.0);
    near(hips[2], 0.0);
}

#[test]
fn expression_and_blendshape_tracks_are_filtered() {
    let animation: VrmaAnimation = serde_json::from_value(serde_json::json!({
        "name": "expr-filter",
        "duration": 1.0,
        "loop": false,
        "tracks": { "spine": [{ "t": 0.0, "r": [0.0, 0.0, 0.0] }] },
        "hips": [{ "t": 0.0, "p": [0.0, 1.0, 0.0] }],
        "expressions": {
            "happy": [{ "t": 0.0, "w": 0.5 }]
        }
    }))
    .unwrap();
    let bytes = build_test_vrma_glb(&animation).unwrap();
    let clip = VrmaClip::from_glb(&bytes, [0.0, 1.0, 0.0]).unwrap();

    // The expression node ("expressions.happy") must not enter the body pose.
    let pose = clip.sample(0.5, false);
    assert!(
        !pose.translations.contains_key("expressions.happy"),
        "expression track leaked into body pose: {:?}",
        pose.translations.keys().collect::<Vec<_>>()
    );

    // Blendshape-named nodes are likewise excluded by the name rule.
    let animation: VrmaAnimation = serde_json::from_value(serde_json::json!({
        "name": "blendshape-filter",
        "duration": 1.0,
        "loop": false,
        "tracks": { "spine": [{ "t": 0.0, "r": [0.0, 0.0, 0.0] }] },
        "hips": [{ "t": 0.0, "p": [0.0, 1.0, 0.0] }],
        "expressions": {
            "blink": [{ "t": 0.0, "w": 1.0 }]
        }
    }))
    .unwrap();
    let bytes = build_test_vrma_glb(&animation).unwrap();
    let clip = VrmaClip::from_glb(&bytes, [0.0, 1.0, 0.0]).unwrap();
    let pose = clip.sample(0.5, false);
    assert!(
        !pose.translations.contains_key("expressions.blink"),
        "blendshape expression track leaked: {:?}",
        pose.translations.keys().collect::<Vec<_>>()
    );
}

#[test]
fn sampling_boundaries_return_unit_quaternions() {
    let clip = authored_clip("boundary", 2.0);

    // t = 0 clamps to the start key.
    let start = clip.sample(0.0, false);
    let start_rot = start.rotations.get("spine").expect("spine at t=0");
    unit_quat(*start_rot);
    near(start_rot[3], 1.0); // identity

    // Midpoint interpolates between identity and 90-degree Z rotation.
    let mid = clip.sample(1.0, false);
    let mid_rot = mid.rotations.get("spine").expect("spine at midpoint");
    unit_quat(*mid_rot);
    near(mid_rot[0], 0.0);
    near(mid_rot[1], 0.0);
    // slerp(identity, [0,0,sin45,cos45], 0.5) => [0,0,sin22.5,cos22.5]
    near(mid_rot[2], 0.382683);
    near(mid_rot[3], 0.923880);

    // t > duration clamps to the end key when not looping.
    let clamped = clip.sample(99.0, false);
    let clamped_rot = clamped.rotations.get("spine").expect("spine clamped");
    unit_quat(*clamped_rot);
    near(clamped_rot[2], std::f32::consts::FRAC_1_SQRT_2);
    near(clamped_rot[3], std::f32::consts::FRAC_1_SQRT_2);

    // t > duration wraps into [0, duration) when looping.
    let looped = clip.sample(99.0, true);
    let looped_rot = looped.rotations.get("spine").expect("spine looped");
    unit_quat(*looped_rot);
    // 99 rem_euclid 2 = 1.0, same as midpoint.
    near(looped_rot[2], mid_rot[2]);
    near(looped_rot[3], mid_rot[3]);
}
