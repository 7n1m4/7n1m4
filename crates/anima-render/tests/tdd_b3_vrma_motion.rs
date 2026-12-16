// SPDX-License-Identifier: MIT

use anima_render::motion_mixer::{
    MotionOwnership, MotionPlayOptions, MotionRegistry, NamedMotionMixer, IDLE_CROSSFADE_SECS,
    MMD_CROSSFADE_SECS, STOP_CROSSFADE_SECS, VRM_CROSSFADE_SECS,
};
use anima_render::vrm::vrma::{build_test_vrma_glb, VrmaAnimation, VrmaClip};
use serde_json::{json, Value};

fn near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.0001, "{actual} != {expected}");
}

fn near_vec(actual: [f32; 3], expected: [f32; 3]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        near(actual, expected);
    }
}

fn near_rotation(actual: [f32; 4], expected: [f32; 4]) {
    let dot: f32 = actual.into_iter().zip(expected).map(|(a, b)| a * b).sum();
    near(dot.abs(), 1.0);
    near(actual.into_iter().map(|v| v * v).sum::<f32>(), 1.0);
}

fn pack_glb(mut document: Value, mut binary: Vec<u8>) -> Vec<u8> {
    document["buffers"] = json!([{ "byteLength": binary.len() }]);
    let mut json_bytes = serde_json::to_vec(&document).unwrap();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    while !binary.len().is_multiple_of(4) {
        binary.push(0);
    }
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"glTF");
    bytes.extend_from_slice(&2_u32.to_le_bytes());
    bytes.extend_from_slice(&((28 + json_bytes.len() + binary.len()) as u32).to_le_bytes());
    bytes.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"JSON");
    bytes.extend_from_slice(&json_bytes);
    bytes.extend_from_slice(&(binary.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"BIN\0");
    bytes.extend_from_slice(&binary);
    bytes
}

// Independent fixture: offset + byteStride exercise real accessor addressing,
// rather than merely round-tripping the production authoring helper.
fn fixture_document(interpolation: &str) -> (Value, Vec<u8>) {
    let mut binary = Vec::new();
    let values = [
        99.0_f32, 0.0, 1.0, // accessor-local offset before the two times
        0.0, 0.0, 0.0, 1.0, 99.0, // first strided rotation
        0.0, 0.0, 0.0, -1.0, 99.0, // antipodal rotation
        2.0, 3.0, 4.0, 4.0, 5.0, 6.0, // hips positions
        7.0, 8.0, 9.0, 8.0, 9.0, 10.0, // spine positions
        0.0, 0.0, 0.0, 1.0, 0.0, 0.0, // expression translations
    ];
    for value in values {
        binary.extend_from_slice(&value.to_le_bytes());
    }
    let document = json!({
        "asset": { "version": "2.0" },
        "extensionsUsed": ["VRMC_vrm_animation"],
        "extensions": { "VRMC_vrm_animation": {
            "specVersion": "1.0",
            "humanoid": { "humanBones": { "hips": {"node": 0}, "spine": {"node": 1} } },
            "expressions": { "preset": { "happy": { "node": 2 } } }
        } },
        "nodes": [{"name": "Hips"}, {"name": "Spine"}, {"name": "HappyController"}],
        "scenes": [{"nodes": [0, 1, 2]}],
        "scene": 0,
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 12},
            {"buffer": 0, "byteOffset": 12, "byteLength": 40, "byteStride": 20},
            {"buffer": 0, "byteOffset": 52, "byteLength": 24},
            {"buffer": 0, "byteOffset": 76, "byteLength": 24},
            {"buffer": 0, "byteOffset": 100, "byteLength": 24}
        ],
        "accessors": [
            {"bufferView": 0, "byteOffset": 4, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]},
            {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"},
            {"bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC3"},
            {"bufferView": 3, "componentType": 5126, "count": 2, "type": "VEC3"},
            {"bufferView": 4, "componentType": 5126, "count": 2, "type": "VEC3"}
        ],
        "animations": [{
            "name": "independent GLB",
            "samplers": [
                {"input": 0, "output": 1, "interpolation": interpolation},
                {"input": 0, "output": 2, "interpolation": interpolation},
                {"input": 0, "output": 3, "interpolation": interpolation},
                {"input": 0, "output": 4, "interpolation": interpolation}
            ],
            "channels": [
                {"sampler": 0, "target": {"node": 1, "path": "rotation"}},
                {"sampler": 1, "target": {"node": 0, "path": "translation"}},
                {"sampler": 2, "target": {"node": 1, "path": "translation"}},
                {"sampler": 3, "target": {"node": 2, "path": "translation"}}
            ]
        }]
    });
    (document, binary)
}

fn fixture(interpolation: &str) -> Vec<u8> {
    let (document, binary) = fixture_document(interpolation);
    pack_glb(document, binary)
}

fn authored_clip(name: &str, duration: f32, z_degrees: f32, hips_x: f32) -> VrmaClip {
    let animation: VrmaAnimation = serde_json::from_value(json!({
        "name": name, "duration": duration, "loop": false,
        "tracks": { "spine": [{"t": 0, "r": [0, 0, z_degrees]}] },
        "hips": [{"t": 0, "p": [hips_x, 1, 0]}]
    }))
    .unwrap();
    let bytes = build_test_vrma_glb(&animation).unwrap();
    // Each registered clip is anchored to the model's hips, not to world zero.
    VrmaClip::from_glb(&bytes, [hips_x, 1.0, 0.0]).unwrap()
}

fn mixer() -> NamedMotionMixer {
    let mut registry = MotionRegistry::default();
    registry
        .register("idle", authored_clip("idle", 2.0, 0.0, 0.0))
        .unwrap();
    registry
        .register("wave", authored_clip("wave", 1.0, 180.0, 2.0))
        .unwrap();
    registry
        .register("turn", authored_clip("turn", 1.0, 90.0, 1.0))
        .unwrap();
    let mut mixer = NamedMotionMixer::new(registry);
    mixer.set_idle("idle").unwrap();
    mixer
}

#[test]
fn parses_real_glb_and_anchors_every_position_track() {
    let clip = VrmaClip::from_glb(&fixture("LINEAR"), [0.5, 1.0, 1.5]).unwrap();
    near(clip.duration_secs(), 1.0);
    let first = clip.sample(0.0, false);
    near_vec(first.hips_translation.unwrap(), [0.5, 1.0, 1.5]);
    near_vec(first.translations["spine"], [5.5, 6.0, 6.5]);
    let middle = clip.sample(0.5, false);
    near_vec(middle.hips_translation.unwrap(), [1.5, 2.0, 2.5]);
    near_vec(middle.translations["spine"], [6.0, 6.5, 7.0]);
    near_rotation(middle.rotations["spine"], [0.0, 0.0, 0.0, 1.0]);
}

#[test]
fn body_extraction_filters_extension_and_named_expression_tracks() {
    let (mut document, binary) = fixture_document("LINEAR");
    // A valid expression-only channel uses STEP; it cannot extend body duration
    // or become a synthetic skeleton translation.
    document["animations"][0]["samplers"][3]["interpolation"] = json!("STEP");
    document["nodes"][1]["name"] = json!("blendShapes.expressions.blink");
    let clip = VrmaClip::from_glb(&pack_glb(document, binary), [0.0; 3]).unwrap();
    let sample = clip.sample(0.5, false);
    assert!(sample.rotations.is_empty());
    assert_eq!(
        sample
            .translations
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["hips"]
    );
    assert!(!MotionOwnership::default().allow_facial_override);
}

#[test]
fn rejects_invalid_glb_version_extension_accessors_and_interpolation() {
    let mut invalid = fixture("LINEAR");
    invalid[0] = b'x';
    assert!(VrmaClip::from_glb(&invalid, [0.0; 3]).is_err());
    let mut invalid = fixture("LINEAR");
    invalid[4..8].copy_from_slice(&1_u32.to_le_bytes());
    assert!(VrmaClip::from_glb(&invalid, [0.0; 3]).is_err());
    let mut invalid = fixture("LINEAR");
    invalid.truncate(invalid.len() - 4);
    assert!(VrmaClip::from_glb(&invalid, [0.0; 3]).is_err());
    for mutation in 0..5 {
        let (mut document, binary) = fixture_document("LINEAR");
        match mutation {
            0 => {
                document.as_object_mut().unwrap().remove("extensions");
            }
            1 => document["extensions"]["VRMC_vrm_animation"]["specVersion"] = json!("0.0"),
            2 => document["accessors"][1]["count"] = json!(200),
            3 => document["accessors"][1]["componentType"] = json!(5123),
            _ => document["animations"][0]["samplers"][0]["interpolation"] = json!("CUBICSPLINE"),
        }
        assert!(
            VrmaClip::from_glb(&pack_glb(document, binary), [0.0; 3]).is_err(),
            "mutation {mutation}"
        );
    }
    let (document, mut binary) = fixture_document("LINEAR");
    binary[8..12].copy_from_slice(&(-1.0_f32).to_le_bytes());
    assert!(VrmaClip::from_glb(&pack_glb(document, binary), [0.0; 3]).is_err());
}

#[test]
fn step_looping_and_nonfinite_times_remain_bounded() {
    let clip = VrmaClip::from_glb(&fixture("STEP"), [0.0; 3]).unwrap();
    near_vec(clip.sample(0.99, false).hips_translation.unwrap(), [0.0; 3]);
    near_vec(clip.sample(1.0, false).hips_translation.unwrap(), [2.0; 3]);
    near_vec(clip.sample(1.0, true).hips_translation.unwrap(), [0.0; 3]);
    near_vec(
        clip.sample(f32::NAN, true).hips_translation.unwrap(),
        [0.0; 3],
    );
    near_vec(
        clip.sample(f32::INFINITY, false).hips_translation.unwrap(),
        [2.0; 3],
    );
    near_vec(
        clip.sample(f32::NEG_INFINITY, false)
            .hips_translation
            .unwrap(),
        [0.0; 3],
    );
}

#[test]
fn authoring_schema_builds_deterministic_spec_valid_glb_and_slerps_rotations() {
    let animation: VrmaAnimation = serde_json::from_value(json!({
        "name": "authored", "duration": 2, "loop": true,
        "tracks": { "spine": [{"t": 0, "r": [0, 0, 0]}, {"t": 2, "r": [0, 0, 90]}] },
        "hips": [{"t": 0, "p": [2, 3, 4]}, {"t": 2, "p": [4, 5, 6]}],
        "expressions": {"happy": [{"t": 0, "w": -1}, {"t": 2, "w": 2}]}
    }))
    .unwrap();
    let bytes = build_test_vrma_glb(&animation).unwrap();
    assert_eq!(bytes, build_test_vrma_glb(&animation).unwrap());
    gltf::Gltf::from_slice(&bytes).unwrap();
    let clip = VrmaClip::from_glb(&bytes, [0.0; 3]).unwrap();
    assert_eq!(clip.name(), "authored");
    assert!(clip.default_loop());
    let pose = clip.sample(1.0, false);
    near_rotation(
        pose.rotations["spine"],
        [
            0.0,
            0.0,
            (22.5_f32).to_radians().sin(),
            (22.5_f32).to_radians().cos(),
        ],
    );
    near_vec(pose.hips_translation.unwrap(), [1.0; 3]);
    assert!(!pose.translations.contains_key("happy"));
}

#[test]
fn zero_duration_and_antipodal_quaternions_are_safe() {
    let clip = authored_clip("still", 0.0, 90.0, 0.0);
    near(clip.duration_secs(), 0.0);
    let first = clip.sample(0.0, true);
    assert_eq!(first, clip.sample(f32::INFINITY, true));
    let antipodal = VrmaClip::from_glb(&fixture("LINEAR"), [0.0; 3]).unwrap();
    near_rotation(
        antipodal.sample(0.5, false).rotations["spine"],
        [0.0, 0.0, 0.0, 1.0],
    );
}

#[test]
fn registry_resolves_custom_names_loop_suffix_and_case_without_mutating_on_error() {
    let mut registry = MotionRegistry::default();
    registry
        .register(
            "custom-vrma:Wave#loop",
            authored_clip("wave", 1.0, 90.0, 0.0),
        )
        .unwrap();
    assert!(registry.lookup("CUSTOM-VRMA:wave").unwrap().default_loop);
    let mut mixer = NamedMotionMixer::new(registry);
    mixer
        .play_motion("custom-vrma:WAVE", MotionPlayOptions::default())
        .unwrap();
    mixer.update(3.0);
    assert_eq!(mixer.active_motion(), Some("custom-vrma:Wave"));
    let before = mixer.sample();
    assert!(mixer
        .play_motion("missing", MotionPlayOptions::default())
        .is_err());
    assert_eq!(before, mixer.sample());
    assert!(mixer.registry().lookup("missing").is_none());
}

#[test]
fn crossfade_midpoint_slerps_and_linearly_blends_hips() {
    let mut mixer = mixer();
    mixer
        .play_motion(
            "turn",
            MotionPlayOptions {
                crossfade_secs: 1.0,
                loop_clip: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    mixer.update(0.5);
    let pose = mixer.sample();
    near_rotation(
        pose.rotations["spine"],
        [
            0.0,
            0.0,
            (22.5_f32).to_radians().sin(),
            (22.5_f32).to_radians().cos(),
        ],
    );
    near_vec(pose.hips_translation.unwrap(), [0.5, 1.0, 0.0]);
    assert!(!mixer.ownership().allow_facial_override);
}

#[test]
fn outgoing_and_incoming_clips_advance_during_crossfade() {
    let animation: VrmaAnimation = serde_json::from_value(json!({
        "name": "moving", "duration": 2, "loop": true,
        "tracks": { "spine": [{"t": 0, "r": [0, 0, 0]}, {"t": 2, "r": [0, 0, 90]}] }
    }))
    .unwrap();
    let clip = VrmaClip::from_glb(&build_test_vrma_glb(&animation).unwrap(), [0.0; 3]).unwrap();
    let mut registry = MotionRegistry::default();
    registry.register("moving", clip).unwrap();
    registry
        .register("turn", authored_clip("turn", 2.0, 90.0, 0.0))
        .unwrap();
    let mut mixer = NamedMotionMixer::new(registry);
    mixer.set_idle("moving").unwrap();
    mixer
        .play_motion(
            "turn",
            MotionPlayOptions {
                crossfade_secs: 1.0,
                ..Default::default()
            },
        )
        .unwrap();
    mixer.update(0.5);
    near_rotation(
        mixer.sample().rotations["spine"],
        [
            0.0,
            0.0,
            (28.125_f32).to_radians().sin(),
            (28.125_f32).to_radians().cos(),
        ],
    );
}

#[test]
fn one_shot_clamps_then_crossfades_back_to_idle_in_same_timeline() {
    let mut mixer = mixer();
    mixer
        .play_motion(
            "turn",
            MotionPlayOptions {
                crossfade_secs: 0.2,
                ..Default::default()
            },
        )
        .unwrap();
    mixer.update(1.1);
    assert_eq!(mixer.active_motion(), None);
    near_rotation(
        mixer.sample().rotations["spine"],
        [
            0.0,
            0.0,
            (22.5_f32).to_radians().sin(),
            (22.5_f32).to_radians().cos(),
        ],
    );
    mixer.update(0.1);
    near_rotation(mixer.sample().rotations["spine"], [0.0, 0.0, 0.0, 1.0]);
}

#[test]
fn stop_aliases_restore_idle_with_point_three_second_fade() {
    for name in ["stop", "__STOP__", ""] {
        let mut mixer = mixer();
        mixer
            .play_motion(
                "turn#loop",
                MotionPlayOptions {
                    crossfade_secs: 0.0,
                    ..Default::default()
                },
            )
            .unwrap();
        mixer.update(0.1);
        mixer
            .play_motion(name, MotionPlayOptions::default())
            .unwrap();
        mixer.update(0.15);
        near_rotation(
            mixer.sample().rotations["spine"],
            [
                0.0,
                0.0,
                (22.5_f32).to_radians().sin(),
                (22.5_f32).to_radians().cos(),
            ],
        );
        mixer.update(0.15);
        near_rotation(mixer.sample().rotations["spine"], [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(mixer.active_motion(), None);
    }
}

#[test]
fn explicit_loop_override_time_scale_and_interrupted_fades_are_continuous() {
    let mut mixer = mixer();
    mixer
        .play_motion(
            "turn#loop",
            MotionPlayOptions {
                loop_clip: Some(false),
                time_scale: 2.0,
                crossfade_secs: 0.0,
            },
        )
        .unwrap();
    mixer.update(0.5);
    assert_eq!(mixer.active_motion(), None);
    near_rotation(mixer.sample().rotations["spine"], [0.0, 0.0, 0.0, 1.0]);
    mixer
        .play_motion(
            "turn",
            MotionPlayOptions {
                crossfade_secs: 1.0,
                ..Default::default()
            },
        )
        .unwrap();
    mixer.update(0.25);
    let before = mixer.sample();
    mixer
        .play_motion(
            "wave",
            MotionPlayOptions {
                crossfade_secs: 1.0,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(before, mixer.sample());
}

#[test]
fn multiple_idle_clips_advance_and_crossfade_while_one_idle_repeats() {
    let mut mixer = mixer();
    mixer.set_idle_cycle(&["idle", "turn"]).unwrap();
    mixer.update(2.0);
    assert_eq!(mixer.current_idle(), Some("turn"));
    near_rotation(mixer.sample().rotations["spine"], [0.0, 0.0, 0.0, 1.0]);
    mixer.update(0.4);
    near_rotation(
        mixer.sample().rotations["spine"],
        [
            0.0,
            0.0,
            (22.5_f32).to_radians().sin(),
            (22.5_f32).to_radians().cos(),
        ],
    );
    mixer.update(0.6);
    assert_eq!(mixer.current_idle(), Some("idle"));
    mixer.update(0.8);
    near_rotation(mixer.sample().rotations["spine"], [0.0, 0.0, 0.0, 1.0]);
    mixer.set_idle("turn").unwrap();
    mixer.update(4.8);
    assert_eq!(mixer.current_idle(), Some("turn"));
    near_rotation(
        mixer.sample().rotations["spine"],
        [
            0.0,
            0.0,
            (45.0_f32).to_radians().sin(),
            (45.0_f32).to_radians().cos(),
        ],
    );
}

#[test]
fn nan_options_and_zero_duration_cycles_cannot_poison_or_spin_the_mixer() {
    let sanitized = MotionPlayOptions {
        loop_clip: None,
        crossfade_secs: f32::NAN,
        time_scale: f32::INFINITY,
    }
    .sanitized();
    near(sanitized.crossfade_secs, VRM_CROSSFADE_SECS);
    near(sanitized.time_scale, 1.0);
    near(MMD_CROSSFADE_SECS, 0.4);
    near(IDLE_CROSSFADE_SECS, 0.8);
    near(STOP_CROSSFADE_SECS, 0.3);
    let mut registry = MotionRegistry::default();
    registry
        .register("a", authored_clip("a", 0.0, 0.0, 0.0))
        .unwrap();
    registry
        .register("b", authored_clip("b", 0.0, 90.0, 0.0))
        .unwrap();
    let mut mixer = NamedMotionMixer::new(registry);
    mixer.set_idle_cycle(&["a", "b"]).unwrap();
    mixer.update(f32::NAN);
    mixer.update(f32::INFINITY);
    mixer.update(10.0);
    for value in mixer.sample().rotations.values().flatten() {
        assert!(value.is_finite());
    }
}

#[path = "../../anima-mmd/tests/common/mod.rs"]
mod common;

const ENC: u8 = common::ENC_UTF8;

fn w_vertex(buf: &mut Vec<u8>, x: f32, y: f32, z: f32) {
    common::w_f32(buf, x);
    common::w_f32(buf, y);
    common::w_f32(buf, z);
    for v in [0.0_f32, 1.0, 0.0, 0.0, 0.0] {
        common::w_f32(buf, v);
    }
    common::w_u8(buf, 0);
    common::w_index_signed(buf, 2, 0);
    common::w_f32(buf, 1.0);
}

fn w_vertex_morph(buf: &mut Vec<u8>, name: &str, global: &str, delta: [f32; 3]) {
    common::w_str(buf, ENC, name);
    common::w_str(buf, ENC, global);
    common::w_u8(buf, 4);
    common::w_u8(buf, anima_mmd::morph_types::VERTEX);
    common::w_u32(buf, 1);
    common::w_index_unsigned(buf, 2, 0);
    for v in delta {
        common::w_f32(buf, v);
    }
}

fn mmd_fixture() -> tempfile::NamedTempFile {
    let mut buf = common::base_header(ENC, 0);
    common::w_names(&mut buf, ENC);
    common::w_u32(&mut buf, 3);
    w_vertex(&mut buf, -1.0, 0.0, 0.0);
    w_vertex(&mut buf, 1.0, 0.0, 0.0);
    w_vertex(&mut buf, 0.0, 2.0, 0.0);
    common::w_u32(&mut buf, 3);
    for i in [0_u32, 1, 2] {
        common::w_index_unsigned(&mut buf, 2, i);
    }
    common::w_u32(&mut buf, 0);
    common::w_u32(&mut buf, 1);
    // material
    common::w_str(&mut buf, ENC, "body");
    common::w_str(&mut buf, ENC, "body");
    for v in [0.8_f32, 0.8, 0.8, 1.0] {
        common::w_f32(&mut buf, v);
    }
    for v in [0.0_f32; 3] {
        common::w_f32(&mut buf, v);
    }
    common::w_f32(&mut buf, 0.0);
    for v in [0.2_f32, 0.2, 0.2] {
        common::w_f32(&mut buf, v);
    }
    common::w_u8(&mut buf, 0x10);
    for v in [0.0_f32, 0.0, 0.0, 1.0] {
        common::w_f32(&mut buf, v);
    }
    common::w_f32(&mut buf, 1.0);
    common::w_index_signed(&mut buf, 1, -1);
    common::w_index_signed(&mut buf, 1, -1);
    common::w_u8(&mut buf, 0);
    common::w_u8(&mut buf, 0);
    common::w_index_signed(&mut buf, 1, -1);
    common::w_str(&mut buf, ENC, "");
    common::w_u32(&mut buf, 3);
    // one bone
    common::w_u32(&mut buf, 1);
    common::w_str(&mut buf, ENC, "センター");
    common::w_str(&mut buf, ENC, "center");
    for v in [0.0_f32; 3] {
        common::w_f32(&mut buf, v);
    }
    common::w_index_signed(&mut buf, 2, -1);
    common::w_i32(&mut buf, 0);
    common::w_u16(&mut buf, 0x0002 | 0x0010);
    for v in [0.0_f32, -1.0, 0.0] {
        common::w_f32(&mut buf, v);
    }
    // five vowel morphs
    common::w_u32(&mut buf, 5);
    let names = [
        ("あ", "a"),
        ("い", "i"),
        ("う", "u"),
        ("え", "e"),
        ("お", "o"),
    ];
    for (index, (name, global)) in names.iter().enumerate() {
        w_vertex_morph(
            &mut buf,
            name,
            global,
            [0.1 * (index as f32 + 1.0), 0.0, 0.0],
        );
    }
    common::w_u32(&mut buf, 0);
    common::w_u32(&mut buf, 0);
    common::w_u32(&mut buf, 0);
    let file = tempfile::Builder::new().suffix(".pmx").tempfile().unwrap();
    std::fs::write(file.path(), buf).unwrap();
    file
}

#[test]
fn mmd_named_vmd_crossfades_body_without_stealing_live_vowels() {
    use std::ffi::{CStr, CString};
    let fixture = mmd_fixture();
    let fixture = CString::new(fixture.path().to_str().unwrap()).unwrap();
    let mut bytes = Vec::new();
    common::w_fixed(&mut bytes, "Vocaloid Motion Data 0002", 30);
    common::w_fixed(&mut bytes, "body", 20);
    common::w_u32(&mut bytes, 2);
    for frame in [0, 30] {
        common::w_fixed(&mut bytes, "center", 15);
        common::w_u32(&mut bytes, frame);
        for value in [2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0] {
            common::w_f32(&mut bytes, value);
        }
        bytes.extend_from_slice(&[0; 64]);
    }
    common::w_u32(&mut bytes, 1);
    common::w_fixed(&mut bytes, "あ", 15);
    common::w_u32(&mut bytes, 0);
    common::w_f32(&mut bytes, 1.0);
    for _ in 0..4 {
        common::w_u32(&mut bytes, 0);
    }
    let clip = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(clip.path(), bytes).unwrap();
    let path = CString::new(clip.path().to_str().unwrap()).unwrap();
    unsafe {
        let backend = NativeMotionGuard(airi_render_create(
            2,
            Some(motion_register),
            Some(motion_release),
            std::ptr::null_mut(),
        ));
        let mut handle = anima_render::airi_render_handle {
            id: 0,
            texture_id: 0,
        };
        assert_eq!(
            airi_render_load(backend.0, fixture.as_ptr(), &mut handle),
            0
        );
        assert_eq!(
            airi_render_set_visemes(backend.0, handle, 0.2, 0.1, 0.0, 0.0, 0.0),
            0
        );
        let before = native_tick(backend.0, handle, 0.0);
        assert_eq!(
            airi_render_load_motion(backend.0, handle, c"body".as_ptr(), path.as_ptr()),
            0
        );
        assert_eq!(
            airi_render_play_motion(backend.0, handle, c"BODY#loop".as_ptr(), -1, f32::NAN, 1.0),
            0
        );
        let half = native_tick(backend.0, handle, 0.2);
        near(half[0].x - before[0].x, 1.0);
        let (mut name, mut looping, mut fade, mut speed) = (std::ptr::null(), 0, 0.0, 0.0);
        assert_eq!(
            airi_render_get_active_motion(
                backend.0,
                handle,
                &mut name,
                &mut looping,
                &mut fade,
                &mut speed
            ),
            0
        );
        assert_eq!(CStr::from_ptr(name).to_str().unwrap(), "body");
        assert_eq!(looping, 1);
        near(fade, 0.4);
        assert_eq!(airi_render_stop_motion(backend.0, handle, 0.0), 0);
        let stopped = native_tick(backend.0, handle, 0.0);
        near(stopped[0].x, before[0].x);
        assert_eq!(
            airi_render_play_motion(backend.0, handle, c"body".as_ptr(), 0, 0.0, 2.0),
            0
        );
        native_tick(backend.0, handle, 0.6);
        assert_eq!(
            airi_render_get_active_motion(
                backend.0,
                handle,
                &mut name,
                &mut looping,
                &mut fade,
                &mut speed
            ),
            0
        );
        assert_eq!(CStr::from_ptr(name).to_str().unwrap(), "");
    }
}

#[repr(C)]
struct NativeBackend {
    _opaque: [u8; 0],
}

unsafe extern "C" {
    fn airi_render_create(
        kind: i32,
        register: Option<unsafe extern "C" fn(*mut std::ffi::c_void, u32, u32) -> u32>,
        release: Option<unsafe extern "C" fn(*mut std::ffi::c_void, u32)>,
        ctx: *mut std::ffi::c_void,
    ) -> *mut NativeBackend;
    fn airi_render_destroy(backend: *mut NativeBackend);
    fn airi_render_load(
        backend: *mut NativeBackend,
        path: *const std::ffi::c_char,
        out: *mut anima_render::airi_render_handle,
    ) -> i32;
    fn airi_render_load_motion(
        backend: *mut NativeBackend,
        handle: anima_render::airi_render_handle,
        name: *const std::ffi::c_char,
        path: *const std::ffi::c_char,
    ) -> i32;
    fn airi_render_play_motion(
        backend: *mut NativeBackend,
        handle: anima_render::airi_render_handle,
        name: *const std::ffi::c_char,
        loop_mode: i32,
        fade: f32,
        speed: f32,
    ) -> i32;
    fn airi_render_stop_motion(
        backend: *mut NativeBackend,
        handle: anima_render::airi_render_handle,
        fade: f32,
    ) -> i32;
    fn airi_render_get_active_motion(
        backend: *mut NativeBackend,
        handle: anima_render::airi_render_handle,
        name: *mut *const std::ffi::c_char,
        looping: *mut i32,
        fade: *mut f32,
        speed: *mut f32,
    ) -> i32;
}

unsafe extern "C" fn motion_register(_: *mut std::ffi::c_void, _: u32, _: u32) -> u32 {
    1
}
unsafe extern "C" fn motion_release(_: *mut std::ffi::c_void, _: u32) {}
unsafe extern "C" {
    fn airi_render_render(
        backend: *mut NativeBackend,
        handle: anima_render::airi_render_handle,
        dt: f32,
        vertices: *mut anima_render::contract::ffi::airi_render_vertex,
        vertex_cap: usize,
        indices: *mut u32,
        index_cap: usize,
        draws: *mut anima_render::contract::ffi::airi_render_draw,
        draw_cap: usize,
    ) -> i32;
    fn airi_render_frame_counts(
        backend: *mut NativeBackend,
        handle: anima_render::airi_render_handle,
        vertices: *mut usize,
        indices: *mut usize,
        draws: *mut usize,
    );
    fn airi_render_set_options(
        backend: *mut NativeBackend,
        handle: anima_render::airi_render_handle,
        options: *const std::ffi::c_char,
    ) -> i32;
    fn airi_render_set_visemes(
        backend: *mut NativeBackend,
        handle: anima_render::airi_render_handle,
        aa: f32,
        ih: f32,
        ou: f32,
        ee: f32,
        oh: f32,
    ) -> i32;
}

fn native_tick(
    backend: *mut NativeBackend,
    handle: anima_render::airi_render_handle,
    dt: f32,
) -> Vec<anima_render::contract::ffi::airi_render_vertex> {
    unsafe {
        let (mut nv, mut ni, mut nd) = (0, 0, 0);
        airi_render_frame_counts(backend, handle, &mut nv, &mut ni, &mut nd);
        let mut vertices = vec![std::mem::zeroed(); nv];
        let mut indices = vec![0; ni];
        let mut draws = vec![std::mem::zeroed(); nd];
        assert_eq!(
            airi_render_render(
                backend,
                handle,
                dt,
                vertices.as_mut_ptr(),
                nv,
                indices.as_mut_ptr(),
                ni,
                draws.as_mut_ptr(),
                nd
            ),
            0
        );
        vertices
    }
}

struct NativeMotionGuard(*mut NativeBackend);
impl Drop for NativeMotionGuard {
    fn drop(&mut self) {
        unsafe { airi_render_destroy(self.0) }
    }
}

#[test]
fn vrm_engine_motion_changes_skeleton_then_restores_idle_without_changing_visemes() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../apps/flutter/test/fixtures/AvatarSample_A.vrm"
    );
    let mut engine = anima_render::vrm::engine::Engine::load(fixture).unwrap();
    engine.tick(0.0);
    let before = engine.vertex_floats(0).unwrap().to_vec();
    let animation: VrmaAnimation = serde_json::from_value(json!({
        "name": "body", "duration": 1, "loop": false,
        "tracks": {"hips": [{"t": 0, "r": [0, 0, 90]}]},
        "expressions": {"aa": [{"t": 0, "w": 1}]}
    }))
    .unwrap();
    let glb = build_test_vrma_glb(&animation).unwrap();
    engine.load_vrma("body", &glb).unwrap();
    engine.set_visemes(anima_render::vrm::lipsync::VisemeWeights::new([
        0.2, 0.1, 0.05, 0.0, 0.0,
    ]));
    engine
        .play_motion(
            "body#loop",
            MotionPlayOptions {
                crossfade_secs: 0.0,
                ..Default::default()
            },
        )
        .unwrap();
    engine.tick(0.0);
    let animated = engine.vertex_floats(0).unwrap();
    assert!(before
        .iter()
        .zip(animated)
        .any(|(a, b)| (a - b).abs() > 0.05));
    assert_eq!(engine.active_motion().unwrap().0, "body");
    engine.stop_motion(0.0);
    engine.tick(0.0);
    assert!(engine.active_motion().is_none());
    // Geometry returns to the same idle plus the independent live vowel pose.
    let mut reference = anima_render::vrm::engine::Engine::load(fixture).unwrap();
    reference.set_visemes(anima_render::vrm::lipsync::VisemeWeights::new([
        0.2, 0.1, 0.05, 0.0, 0.0,
    ]));
    reference.tick(0.0);
    for (actual, expected) in engine
        .vertex_floats(0)
        .unwrap()
        .iter()
        .zip(reference.vertex_floats(0).unwrap())
    {
        near(*actual, *expected);
    }
}

#[test]
fn spine_named_motion_isolated_from_idle_rate_and_cleared_after_completion() {
    use std::ffi::{CStr, CString};
    let dir = tempfile::tempdir().unwrap();
    image::RgbaImage::from_pixel(32, 32, image::Rgba([255, 255, 255, 255]))
        .save(dir.path().join("synthetic.png"))
        .unwrap();
    let skeleton = br#"{"skeleton":{"spine":"4.2.18"},"bones":[{"name":"root"}],"slots":[{"name":"body","bone":"root","attachment":"body"}],"skins":[{"name":"default","attachments":{"body":{"body":{"width":32,"height":32}}}}],"animations":{"idle":{"bones":{"root":{"rotate":[{"time":0,"value":0},{"time":1,"value":10}]}}},"Wave":{"bones":{"root":{"rotate":[{"time":0,"value":45},{"time":1,"value":90}]}}}}}"#;
    let atlas = b"synthetic.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,32,32\n";
    let mut bundle = vec![1, 0];
    bundle.extend_from_slice(&(skeleton.len() as u32).to_le_bytes());
    bundle.extend_from_slice(skeleton);
    bundle.extend_from_slice(&(atlas.len() as u32).to_le_bytes());
    bundle.extend_from_slice(atlas);
    let file = dir.path().join("model.airi");
    std::fs::write(&file, bundle).unwrap();
    let file = CString::new(file.to_str().unwrap()).unwrap();
    unsafe {
        let backend = NativeMotionGuard(airi_render_create(
            1,
            Some(motion_register),
            Some(motion_release),
            std::ptr::null_mut(),
        ));
        let mut handle = anima_render::airi_render_handle {
            id: 0,
            texture_id: 0,
        };
        assert_eq!(airi_render_load(backend.0, file.as_ptr(), &mut handle), 0);
        assert_eq!(
            airi_render_set_options(backend.0, handle, c"{\"animationSpeed\":0}".as_ptr()),
            0
        );
        let idle = native_tick(backend.0, handle, 0.0);
        assert_eq!(
            airi_render_play_motion(backend.0, handle, c"wave".as_ptr(), 0, 1.0, 4.0),
            0
        );
        let start = native_tick(backend.0, handle, 0.0);
        near(idle[0].x, start[0].x);
        near(idle[0].y, start[0].y);
        assert_eq!(
            airi_render_play_motion(backend.0, handle, c"wave".as_ptr(), 0, 0.0, 4.0),
            0
        );
        let before = native_tick(backend.0, handle, 0.0);
        let frozen = native_tick(backend.0, handle, 0.5);
        near(before[0].x, frozen[0].x);
        near(before[0].y, frozen[0].y);
        let (mut name, mut looping, mut fade, mut speed) = (std::ptr::null(), 0, 0.0, 0.0);
        assert_eq!(
            airi_render_get_active_motion(
                backend.0,
                handle,
                &mut name,
                &mut looping,
                &mut fade,
                &mut speed
            ),
            0
        );
        assert_eq!(CStr::from_ptr(name).to_str().unwrap(), "Wave");
        assert_eq!(
            airi_render_set_options(backend.0, handle, c"{\"animationSpeed\":1}".as_ptr()),
            0
        );
        let moving = native_tick(backend.0, handle, 0.125);
        assert!((moving[0].x - frozen[0].x).abs() > 1.0);
        native_tick(backend.0, handle, 0.2);
        assert_eq!(
            airi_render_get_active_motion(
                backend.0,
                handle,
                &mut name,
                &mut looping,
                &mut fade,
                &mut speed
            ),
            0
        );
        assert_eq!(CStr::from_ptr(name).to_str().unwrap(), "");
        assert_eq!(
            airi_render_play_motion(
                backend.0,
                handle,
                c"Wave#loop".as_ptr(),
                -1,
                f32::NAN,
                f32::NAN
            ),
            0
        );
        native_tick(backend.0, handle, 1.2);
        assert_eq!(
            airi_render_get_active_motion(
                backend.0,
                handle,
                &mut name,
                &mut looping,
                &mut fade,
                &mut speed
            ),
            0
        );
        assert_eq!(looping, 1);
        near(fade, 0.5);
        near(speed, 1.0);
        assert_eq!(
            airi_render_play_motion(backend.0, handle, c"__STOP__".as_ptr(), -1, 9.0, 1.0),
            0
        );
        assert_ne!(
            airi_render_play_motion(backend.0, handle, c"absent".as_ptr(), -1, 0.0, 1.0),
            0
        );
        assert_ne!(
            airi_render_load_motion(backend.0, handle, c"external".as_ptr(), file.as_ptr()),
            0
        );
    }
}

#[test]
fn c_abi_registers_vrma_reports_real_playback_and_rejects_unknown_motion() {
    use std::ffi::{CStr, CString};
    let fixture = CString::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../apps/flutter/test/fixtures/AvatarSample_A.vrm"
    ))
    .unwrap();
    let animation: VrmaAnimation = serde_json::from_value(
        json!({"name": "wave", "duration": 1, "tracks": {"hips": [{"t": 0, "r": [0, 0, 30]}]}}),
    )
    .unwrap();
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), build_test_vrma_glb(&animation).unwrap()).unwrap();
    let path = CString::new(file.path().to_str().unwrap()).unwrap();
    unsafe {
        let backend = NativeMotionGuard(airi_render_create(
            0,
            Some(motion_register),
            Some(motion_release),
            std::ptr::null_mut(),
        ));
        let mut handle = anima_render::airi_render_handle {
            id: 0,
            texture_id: 0,
        };
        assert_eq!(
            airi_render_load(backend.0, fixture.as_ptr(), &mut handle),
            0
        );
        assert_eq!(
            airi_render_load_motion(
                backend.0,
                handle,
                c"custom-vrma:wave".as_ptr(),
                path.as_ptr()
            ),
            0
        );
        assert_eq!(
            airi_render_play_motion(
                backend.0,
                handle,
                c"custom-vrma:wave#loop".as_ptr(),
                -1,
                f32::NAN,
                f32::INFINITY
            ),
            0
        );
        let (mut name, mut looping, mut fade, mut speed) = (std::ptr::null(), 0, 0.0, 0.0);
        assert_eq!(
            airi_render_get_active_motion(
                backend.0,
                handle,
                &mut name,
                &mut looping,
                &mut fade,
                &mut speed
            ),
            0
        );
        assert_eq!(CStr::from_ptr(name).to_str().unwrap(), "custom-vrma:wave");
        assert_eq!(looping, 1);
        near(fade, 0.5);
        near(speed, 1.0);
        assert_ne!(
            airi_render_play_motion(backend.0, handle, c"missing".as_ptr(), 0, 0.0, 1.0),
            0
        );
        assert_eq!(airi_render_stop_motion(backend.0, handle, 0.0), 0);
        assert_eq!(
            airi_render_get_active_motion(
                backend.0,
                handle,
                &mut name,
                &mut looping,
                &mut fade,
                &mut speed
            ),
            0
        );
        assert_eq!(CStr::from_ptr(name).to_str().unwrap(), "");
        assert_ne!(
            airi_render_load_motion(backend.0, handle, c"bad".as_ptr(), fixture.as_ptr()),
            0
        );
        assert_ne!(
            airi_render_play_motion(backend.0, handle, c"custom-vrma:wave".as_ptr(), 2, 0.0, 1.0),
            0
        );
    }
}
