// SPDX-License-Identifier: MIT

//! Deterministic integration tests for the synthetic PMX + VMD pose pipeline:
//! parse a hand-built PMX model into rest-pose buffers, parse a hand-built VMD
//! motion into keyframes, and assert both sides of the pipeline independently
//! and together. No binary fixtures are committed; every buffer is built
//! byte-by-byte. All names are ASCII because the shared `encode_fixture_cp932`
//! helper (in tests/common, which this binary may not modify) only covers a
//! closed set of Japanese names.

use anima_mmd::*;

mod common;
use common::*;

/// Bone index size used by all fixtures here (realistic for a small model).
const BONE_IDX: u8 = 2;

/// Write the fixed vertex preamble (position, normal, uv0).
fn w_vertex_preamble(buf: &mut Vec<u8>, pos: [f32; 3]) {
    for v in pos {
        w_f32(buf, v);
    }
    for v in [0.0_f32, 1.0, 0.0] {
        w_f32(buf, v); // normal
    }
    for v in [0.0_f32, 0.0] {
        w_f32(buf, v); // uv0
    }
}

/// BDEF1 vertex.
fn w_vertex_bdef1(buf: &mut Vec<u8>, pos: [f32; 3], bone: i32) {
    w_vertex_preamble(buf, pos);
    w_u8(buf, 0); // BDEF1 deform type
    w_index_signed(buf, BONE_IDX, bone);
    w_f32(buf, 1.0); // edge factor
}

/// BDEF2 vertex.
fn w_vertex_bdef2(buf: &mut Vec<u8>, pos: [f32; 3], a: i32, b: i32, w: f32) {
    w_vertex_preamble(buf, pos);
    w_u8(buf, 1); // BDEF2 deform type
    w_index_signed(buf, BONE_IDX, a);
    w_index_signed(buf, BONE_IDX, b);
    w_f32(buf, w);
    w_f32(buf, 1.0); // edge factor
}

/// BDEF4 vertex.
fn w_vertex_bdef4(buf: &mut Vec<u8>, pos: [f32; 3], indices: [i32; 4], weights: [f32; 4]) {
    w_vertex_preamble(buf, pos);
    w_u8(buf, 2); // BDEF4 deform type
    for i in indices {
        w_index_signed(buf, BONE_IDX, i);
    }
    for weight in weights {
        w_f32(buf, weight);
    }
    w_f32(buf, 1.0); // edge factor
}

/// SDEF vertex.
fn w_vertex_sdef(buf: &mut Vec<u8>, pos: [f32; 3], a: i32, b: i32, w: f32) {
    w_vertex_preamble(buf, pos);
    w_u8(buf, 3); // SDEF deform type
    w_index_signed(buf, BONE_IDX, a);
    w_index_signed(buf, BONE_IDX, b);
    w_f32(buf, w);
    for _ in 0..3 {
        w_f32(buf, 0.0); // c
    }
    for _ in 0..3 {
        w_f32(buf, 0.0); // r0
    }
    for _ in 0..3 {
        w_f32(buf, 0.0); // r1
    }
    w_f32(buf, 1.0); // edge factor
}

/// Write one PMX material (record only, no leading count).
fn w_material(
    buf: &mut Vec<u8>,
    enc: u8,
    name: &str,
    diffuse: [f32; 4],
    ambient: [f32; 3],
    texture_index: i32,
    vertex_count: i32,
) {
    w_str(buf, enc, name);
    w_str(buf, enc, name);
    for v in diffuse {
        w_f32(buf, v);
    }
    for v in [0.0_f32; 3] {
        w_f32(buf, v); // specular
    }
    w_f32(buf, 0.0); // specular strength
    for v in ambient {
        w_f32(buf, v);
    }
    w_u8(buf, 0x10); // edge enabled
    for v in [0.0_f32; 4] {
        w_f32(buf, v); // edge color
    }
    w_f32(buf, 1.0); // edge size
    w_index_signed(buf, 1, texture_index);
    w_index_signed(buf, 1, -1); // sphere: none
    w_u8(buf, 0);
    w_u8(buf, 0); // toon mode: texture index
    w_index_signed(buf, 1, -1); // toon: none
    w_str(buf, enc, "synthetic memo");
    w_u32(buf, vertex_count as u32);
}

/// Write one PMX bone (record only, no leading count).
fn w_bone(buf: &mut Vec<u8>, enc: u8, name: &str, parent: i32, pos: [f32; 3]) {
    w_str(buf, enc, name);
    w_str(buf, enc, name);
    for v in pos {
        w_f32(buf, v);
    }
    w_index_signed(buf, BONE_IDX, parent);
    w_i32(buf, 0); // layer
    w_u16(buf, 0x0002 | 0x0008 | 0x0010);
    for v in [0.0_f32, -1.0, 0.0] {
        w_f32(buf, v); // tail offset
    }
}

/// Builds a PMX model buffer from parts, avoiding `too_many_arguments`.
#[derive(Default)]
struct PmxModelBuilder {
    enc: u8,
    vertex_count: u32,
    vertices: Vec<u8>,
    face_count: u32,
    faces: Vec<u8>,
    texture_count: u32,
    textures: Vec<u8>,
    material_count: u32,
    materials: Vec<u8>,
    bone_count: u32,
    bones: Vec<u8>,
    morph_count: u32,
    morphs: Vec<u8>,
}

impl PmxModelBuilder {
    fn build(self) -> Vec<u8> {
        let PmxModelBuilder {
            enc,
            vertex_count,
            vertices,
            face_count,
            faces,
            texture_count,
            textures,
            material_count,
            materials,
            bone_count,
            bones,
            morph_count,
            morphs,
        } = self;
        let mut buf = base_header(enc, 0);
        w_names(&mut buf, enc);

        w_u32(&mut buf, vertex_count);
        buf.extend_from_slice(&vertices);

        w_u32(&mut buf, face_count);
        buf.extend_from_slice(&faces);

        w_u32(&mut buf, texture_count);
        buf.extend_from_slice(&textures);

        w_u32(&mut buf, material_count);
        buf.extend_from_slice(&materials);

        w_u32(&mut buf, bone_count);
        buf.extend_from_slice(&bones);

        w_u32(&mut buf, morph_count);
        buf.extend_from_slice(&morphs);

        // Trailing section counts (never read by the parser).
        w_u32(&mut buf, 0);
        w_u32(&mut buf, 0);
        w_u32(&mut buf, 0);

        buf
    }
}

/// VMD signature "Vocaloid Motion Data 0002" (30 bytes, NUL-padded).
const SIGNATURE_0002: &[u8; 30] = b"Vocaloid Motion Data 0002\0\0\0\0\0";

/// VMD bone key record (111 bytes).
fn w_vmd_bone_key(buf: &mut Vec<u8>, name: &str, frame: u32, pos: [f32; 3], rot: [f32; 4]) {
    w_fixed(buf, name, 15);
    w_u32(buf, frame);
    for v in pos {
        w_f32(buf, v);
    }
    for v in rot {
        w_f32(buf, v);
    }
    for i in 0..64 {
        buf.push(i as u8); // distinctive 0x00..0x3f interpolation pattern
    }
}

/// VMD morph key record (23 bytes).
fn w_vmd_morph_key(buf: &mut Vec<u8>, name: &str, frame: u32, weight: f32) {
    w_fixed(buf, name, 15);
    w_u32(buf, frame);
    w_f32(buf, weight);
}

/// Build a minimal VMD motion buffer.
fn build_vmd_motion(
    bone_keys: &[(&str, u32, [f32; 3], [f32; 4])],
    morph_keys: &[(&str, u32, f32)],
) -> Vec<u8> {
    let mut bones = Vec::new();
    for (name, frame, pos, rot) in bone_keys {
        w_vmd_bone_key(&mut bones, name, *frame, *pos, *rot);
    }
    let mut morphs = Vec::new();
    for (name, frame, weight) in morph_keys {
        w_vmd_morph_key(&mut morphs, name, *frame, *weight);
    }

    let mut buf = Vec::new();
    buf.extend_from_slice(SIGNATURE_0002);
    w_fixed(&mut buf, "PoseRig", 20);
    w_u32(&mut buf, bone_keys.len() as u32);
    buf.extend_from_slice(&bones);
    w_u32(&mut buf, morph_keys.len() as u32);
    buf.extend_from_slice(&morphs);
    w_u32(&mut buf, 0); // camera count
    w_u32(&mut buf, 0); // light count
    w_u32(&mut buf, 0); // shadow count
    buf
}

// ---------------------------------------------------------------------------
// Rest-pose tests (PMX parse → RestPoseEngine)
// ---------------------------------------------------------------------------

#[test]
fn rest_pose_bdef1_vertex_layout() {
    let enc = ENC_UTF8;
    let mut vertices = Vec::new();
    w_vertex_bdef1(&mut vertices, [0.0, 1.0, 0.0], 0);
    w_vertex_bdef1(&mut vertices, [-1.0, 0.0, 0.0], 1);
    w_vertex_bdef1(&mut vertices, [1.0, 0.0, 0.0], 2);

    let mut faces = Vec::new();
    for i in [0_u32, 1, 2] {
        w_index_unsigned(&mut faces, 2, i);
    }

    let mut textures = Vec::new();
    w_str(&mut textures, enc, "textures/body.png");

    let mut materials = Vec::new();
    w_material(
        &mut materials,
        enc,
        "body",
        [0.8, 0.4, 0.2, 1.0],
        [0.3, 0.3, 0.3],
        0,
        3,
    );

    let mut bones = Vec::new();
    w_bone(&mut bones, enc, "root", -1, [0.0, 10.0, 0.0]);
    w_bone(&mut bones, enc, "hip", 0, [0.0, 5.0, 0.0]);
    w_bone(&mut bones, enc, "leg", 1, [0.0, 0.0, 0.0]);

    let bytes = PmxModelBuilder {
        enc,
        vertex_count: 3,
        vertices,
        face_count: 3,
        faces,
        texture_count: 1,
        textures,
        material_count: 1,
        materials,
        bone_count: 3,
        bones,
        morph_count: 0,
        morphs: Vec::new(),
    }
    .build();

    let model = from_bytes(&bytes).expect("fixture must parse");
    let engine = RestPoseEngine::build(&model);

    // Vertex buffer: 3 vertices × 64-byte stride.
    assert_eq!(engine.vertex_bytes().len(), 3 * VERTEX_STRIDE);
    assert_eq!(VERTEX_STRIDE, 64);

    // Position of vertex 0 at buffer offset 0.
    let v0 = &engine.vertex_bytes()[0..12];
    assert_eq!(
        v0,
        &[
            0.0_f32.to_le_bytes(),
            1.0_f32.to_le_bytes(),
            0.0_f32.to_le_bytes()
        ]
        .concat()
    );

    // BDEF1 → joint 0, weight 1.
    let joint = u32::from_le_bytes(engine.vertex_bytes()[32..36].try_into().unwrap());
    let weight = f32::from_le_bytes(engine.vertex_bytes()[48..52].try_into().unwrap());
    assert_eq!(joint, 0);
    assert_eq!(weight, 1.0);

    // One primitive, material 0, indices [0,1,2].
    assert_eq!(engine.primitive_count(), 1);
    assert_eq!(engine.primitive_material(0), Some(0));
    let indices: Vec<u32> = engine
        .index_bytes(0)
        .unwrap()
        .chunks(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect();
    assert_eq!(indices, vec![0, 1, 2]);

    // Material mapping.
    assert_eq!(engine.materials().len(), 1);
    assert_eq!(engine.materials()[0].base_color, [0.8, 0.4, 0.2, 1.0]);
    assert_eq!(engine.materials()[0].shade_color, [0.3, 0.3, 0.3, 1.0]);
    assert_eq!(engine.ambient_fallback_count(), 0);
}

#[test]
fn rest_pose_bdef2_bdef4_deform_expansion() {
    let enc = ENC_UTF8;
    let mut vertices = Vec::new();
    // v0: BDEF2 bones [0,1], w=[0.25, 0.75].
    w_vertex_bdef2(&mut vertices, [0.0, 0.0, 0.0], 0, 1, 0.25);
    // v1: BDEF4 bones [0,1,2,3], w=[0.1,0.2,0.3,0.4].
    w_vertex_bdef4(
        &mut vertices,
        [1.0, 0.0, 0.0],
        [0, 1, 2, 3],
        [0.1, 0.2, 0.3, 0.4],
    );

    let faces: Vec<u8> = Vec::new();
    let textures = Vec::new();
    let mut materials = Vec::new();
    w_material(
        &mut materials,
        enc,
        "m",
        [1.0, 1.0, 1.0, 1.0],
        [0.5, 0.5, 0.5],
        -1,
        6,
    );
    let mut bones = Vec::new();
    for i in 0..4 {
        w_bone(
            &mut bones,
            enc,
            &format!("b{i}"),
            if i == 0 { -1 } else { i - 1 },
            [0.0; 3],
        );
    }

    let bytes = PmxModelBuilder {
        enc,
        vertex_count: 2,
        vertices,
        face_count: 0,
        faces,
        texture_count: 0,
        textures,
        material_count: 1,
        materials,
        bone_count: 4,
        bones,
        morph_count: 0,
        morphs: Vec::new(),
    }
    .build();

    let model = from_bytes(&bytes).expect("fixture must parse");
    let engine = RestPoseEngine::build(&model);

    assert_eq!(engine.vertex_bytes().len(), 2 * VERTEX_STRIDE);

    // v0 BDEF2 → joints [0,1,0,0], weights [0.25,0.75,0,0].
    let j0: [u32; 4] = engine.vertex_bytes()[32..48]
        .chunks(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let w0: [f32; 4] = engine.vertex_bytes()[48..64]
        .chunks(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(j0, [0, 1, 0, 0]);
    assert_eq!(w0, [0.25, 0.75, 0.0, 0.0]);

    // v1 BDEF4 → joints [0,1,2,3], weights [0.1,0.2,0.3,0.4].
    let j1: [u32; 4] = engine.vertex_bytes()[96..112]
        .chunks(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let w1: [f32; 4] = engine.vertex_bytes()[112..128]
        .chunks(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(j1, [0, 1, 2, 3]);
    assert_eq!(w1, [0.1, 0.2, 0.3, 0.4]);
}

#[test]
fn rest_pose_sdef_approximation_counted() {
    let enc = ENC_UTF8;
    let mut vertices = Vec::new();
    // v0: SDEF bones [0,1] w=0.3. v1: SDEF bones [2,3] w=0.7.
    w_vertex_sdef(&mut vertices, [0.0, 0.0, 0.0], 0, 1, 0.3);
    w_vertex_sdef(&mut vertices, [1.0, 0.0, 0.0], 2, 3, 0.7);

    let faces: Vec<u8> = Vec::new();
    let textures = Vec::new();
    let mut materials = Vec::new();
    w_material(
        &mut materials,
        enc,
        "m",
        [1.0, 1.0, 1.0, 1.0],
        [0.5, 0.5, 0.5],
        -1,
        6,
    );
    let mut bones = Vec::new();
    for i in 0..4 {
        w_bone(
            &mut bones,
            enc,
            &format!("b{i}"),
            if i == 0 { -1 } else { i - 1 },
            [0.0; 3],
        );
    }

    let bytes = PmxModelBuilder {
        enc,
        vertex_count: 2,
        vertices,
        face_count: 0,
        faces,
        texture_count: 0,
        textures,
        material_count: 1,
        materials,
        bone_count: 4,
        bones,
        morph_count: 0,
        morphs: Vec::new(),
    }
    .build();

    let model = from_bytes(&bytes).expect("fixture must parse");
    let engine = RestPoseEngine::build(&model);

    // Both SDEF vertices count as approximated.
    assert_eq!(engine.sdef_approximated(), 2);

    // SDEF → BDEF2-style weights [w, 1-w].
    let w0: [f32; 4] = engine.vertex_bytes()[48..64]
        .chunks(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(w0, [0.3, 0.7, 0.0, 0.0]);

    let j1: [u32; 4] = engine.vertex_bytes()[32 + 64..32 + 64 + 16]
        .chunks(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(j1, [2, 3, 0, 0]);
}

#[test]
fn rest_pose_primitive_split_and_ambient_fallback() {
    let enc = ENC_UTF8;
    let mut vertices = Vec::new();
    w_vertex_bdef1(&mut vertices, [0.0, 0.0, 0.0], 0);
    w_vertex_bdef1(&mut vertices, [1.0, 0.0, 0.0], 0);
    w_vertex_bdef1(&mut vertices, [0.0, 1.0, 0.0], 0);

    let mut faces = Vec::new();
    // Two faces (6 indices) so each material consumes exactly one (vertex_count=3 → 1 face).
    for i in [0_u32, 1, 2] {
        w_index_unsigned(&mut faces, 2, i);
    }
    for i in [1_u32, 2, 0] {
        w_index_unsigned(&mut faces, 2, i);
    }

    let textures = Vec::new();
    let mut materials = Vec::new();
    // mat0: 1 face (3 indices), nonzero ambient → shade = ambient.
    w_material(
        &mut materials,
        enc,
        "mat0",
        [1.0, 0.0, 0.0, 1.0],
        [0.2, 0.2, 0.2],
        0,
        3,
    );
    // mat1: 1 face (3 indices), zero ambient → shade = diffuse * 0.6 (fallback counted).
    w_material(
        &mut materials,
        enc,
        "mat1",
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 0.0, 0.0],
        -1,
        3,
    );

    let mut bones = Vec::new();
    w_bone(&mut bones, enc, "root", -1, [0.0; 3]);

    let bytes = PmxModelBuilder {
        enc,
        vertex_count: 3,
        vertices,
        face_count: 6,
        faces,
        texture_count: 0,
        textures,
        material_count: 2,
        materials,
        bone_count: 1,
        bones,
        morph_count: 0,
        morphs: Vec::new(),
    }
    .build();

    let model = from_bytes(&bytes).expect("fixture must parse");
    let engine = RestPoseEngine::build(&model);

    assert_eq!(engine.primitive_count(), 2);
    assert_eq!(engine.primitive_material(0), Some(0));
    assert_eq!(engine.primitive_material(1), Some(1));
    assert!(!engine.face_range_mismatch());

    assert_eq!(engine.materials().len(), 2);
    assert_eq!(engine.materials()[0].base_color, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(engine.materials()[0].shade_color, [0.2, 0.2, 0.2, 1.0]);
    assert_eq!(engine.materials()[1].base_color, [0.0, 1.0, 0.0, 1.0]);
    // Ambient exactly [0,0,0] → shade = diffuse.rgb * 0.6 = [0, 0.6, 0].
    assert_eq!(engine.materials()[1].shade_color, [0.0, 0.6, 0.0, 1.0]);
    assert_eq!(engine.ambient_fallback_count(), 1);
}

#[test]
fn rest_pose_invalid_joints_clamped() {
    let enc = ENC_UTF8;
    let mut vertices = Vec::new();
    // Single vertex skinned to bone 99, but only one bone exists → clamped to 0.
    w_vertex_bdef1(&mut vertices, [0.0, 0.0, 0.0], 99);

    let faces: Vec<u8> = Vec::new();
    let textures = Vec::new();
    let mut materials = Vec::new();
    w_material(
        &mut materials,
        enc,
        "m",
        [1.0, 1.0, 1.0, 1.0],
        [0.5, 0.5, 0.5],
        -1,
        3,
    );
    let mut bones = Vec::new();
    w_bone(&mut bones, enc, "root", -1, [0.0; 3]);

    let bytes = PmxModelBuilder {
        enc,
        vertex_count: 1,
        vertices,
        face_count: 0,
        faces,
        texture_count: 0,
        textures,
        material_count: 1,
        materials,
        bone_count: 1,
        bones,
        morph_count: 0,
        morphs: Vec::new(),
    }
    .build();

    let model = from_bytes(&bytes).expect("fixture must parse");
    let engine = RestPoseEngine::build(&model);

    assert_eq!(engine.invalid_joint_count(), 1);
    let joint = u32::from_le_bytes(engine.vertex_bytes()[32..36].try_into().unwrap());
    assert_eq!(joint, 0);
}

// ---------------------------------------------------------------------------
// VMD motion tests (parse → keyframes + interpolation)
// ---------------------------------------------------------------------------

#[test]
fn vmd_bone_keys_round_trip_and_interpolation() {
    let bytes = build_vmd_motion(
        &[
            ("center", 0, [0.0, 10.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
            ("leg", 30, [0.0, 5.0, 0.0], [0.0, 0.0, 1.0, 0.0]),
            ("arm", 15, [1.0, 8.0, 1.0], [0.0, 1.0, 0.0, 0.0]),
        ],
        &[],
    );
    let motion = VmdMotion::parse(&bytes).expect("fixture must parse");

    assert_eq!(motion.signature, "Vocaloid Motion Data 0002");
    assert!(!motion.legacy_signature);
    assert_eq!(motion.model_name, "PoseRig");
    assert_eq!(motion.bones.len(), 3);

    // File order preserved; frames and transforms decoded exactly.
    assert_eq!(motion.bones[0].name, "center");
    assert_eq!(motion.bones[0].frame, 0);
    assert_eq!(motion.bones[0].position, [0.0, 10.0, 0.0]);
    assert_eq!(motion.bones[0].rotation, [0.0, 0.0, 0.0, 1.0]);

    assert_eq!(motion.bones[1].name, "leg");
    assert_eq!(motion.bones[1].frame, 30);
    assert_eq!(motion.bones[1].position, [0.0, 5.0, 0.0]);
    assert_eq!(motion.bones[1].rotation, [0.0, 0.0, 1.0, 0.0]);

    assert_eq!(motion.bones[2].name, "arm");
    assert_eq!(motion.bones[2].frame, 15);
    assert_eq!(motion.bones[2].position, [1.0, 8.0, 1.0]);
    assert_eq!(motion.bones[2].rotation, [0.0, 1.0, 0.0, 0.0]);

    // Interpolation bytes are stored raw: 0x00..0x3f pattern.
    assert_eq!(motion.bones[0].interpolation[0], 0x00);
    assert_eq!(motion.bones[0].interpolation[63], 0x3f);
    assert_eq!(motion.bones[1].interpolation[31], 0x1f);

    // ASCII raw name "center" padded to 15 bytes.
    assert_eq!(&motion.bones[0].name_raw[..6], b"center");

    assert_eq!(motion.morphs.len(), 0);
    assert_eq!(motion.camera_count, 0);
    assert_eq!(motion.light_count, 0);
    assert_eq!(motion.shadow_count, 0);
    assert_eq!(motion.trailing_bytes, 0);
    assert_eq!(frame_range_of_bones(&motion), Some((0, 30)));
}

#[test]
fn vmd_morph_keys_and_frame_bounds() {
    let bytes = build_vmd_motion(&[], &[("blink", 5, 0.8), ("smile", 20, 1.0)]);
    let motion = VmdMotion::parse(&bytes).expect("fixture must parse");

    assert_eq!(motion.bones.len(), 0);
    assert_eq!(motion.morphs.len(), 2);

    assert_eq!(motion.morphs[0].name, "blink");
    assert_eq!(motion.morphs[0].frame, 5);
    assert_f32(motion.morphs[0].weight, 0.8);

    assert_eq!(motion.morphs[1].name, "smile");
    assert_eq!(motion.morphs[1].frame, 20);
    assert_f32(motion.morphs[1].weight, 1.0);

    // No bone keys → no frame range.
    assert_eq!(frame_range_of_bones(&motion), None);
}

#[test]
fn vmd_interpolation_pattern_is_raw_bytes() {
    // Every bone key writes the same 0x00..0x3f pattern; assert it survives
    // parse byte-for-byte, proving interpolation is not transformed.
    let bytes = build_vmd_motion(&[("a", 0, [0.0; 3], [0.0, 0.0, 0.0, 1.0])], &[]);
    let motion = VmdMotion::parse(&bytes).expect("fixture must parse");
    let expected: [u8; 64] = (0..64)
        .map(|i| i as u8)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(motion.bones[0].interpolation, expected);
}

// ---------------------------------------------------------------------------
// End-to-end pipeline test (PMX model + VMD motion together)
// ---------------------------------------------------------------------------

#[test]
fn pmx_vmd_pose_pipeline_end_to_end() {
    let enc = ENC_UTF8;

    // PMX: two bones "center" (root) and "leg" (child).
    let mut vertices = Vec::new();
    w_vertex_bdef1(&mut vertices, [0.0, 10.0, 0.0], 0);
    w_vertex_bdef1(&mut vertices, [0.0, 5.0, 0.0], 1);
    let mut faces = Vec::new();
    // One face (3 indices).
    for i in [0_u32, 1, 0] {
        w_index_unsigned(&mut faces, 2, i);
    }
    let textures = Vec::new();
    let mut materials = Vec::new();
    w_material(
        &mut materials,
        enc,
        "body",
        [1.0, 1.0, 1.0, 1.0],
        [0.5, 0.5, 0.5],
        -1,
        3,
    );
    let mut bones = Vec::new();
    w_bone(&mut bones, enc, "center", -1, [0.0, 10.0, 0.0]);
    w_bone(&mut bones, enc, "leg", 0, [0.0, 5.0, 0.0]);

    let pmx_bytes = PmxModelBuilder {
        enc,
        vertex_count: 2,
        vertices,
        face_count: 3,
        faces,
        texture_count: 0,
        textures,
        material_count: 1,
        materials,
        bone_count: 2,
        bones,
        morph_count: 0,
        morphs: Vec::new(),
    }
    .build();

    // VMD: motion keys on the same two bones.
    let vmd_bytes = build_vmd_motion(
        &[
            ("center", 0, [0.0, 10.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
            ("leg", 30, [0.0, 5.0, 0.0], [0.0, 0.0, 1.0, 0.0]),
        ],
        &[],
    );

    let pmx_model = from_bytes(&pmx_bytes).expect("pmx must parse");
    let vmd_motion = VmdMotion::parse(&vmd_bytes).expect("vmd must parse");

    // Rest pose assembled from the model.
    let engine = RestPoseEngine::build(&pmx_model);
    assert_eq!(engine.vertex_bytes().len(), 2 * VERTEX_STRIDE);
    assert_eq!(engine.primitive_count(), 1);
    assert_eq!(engine.sdef_approximated(), 0);
    assert_eq!(engine.invalid_joint_count(), 0);

    // VMD keyframes reference the PMX bones by name.
    let vmd_bone_names: Vec<&str> = vmd_motion.bones.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(vmd_bone_names, vec!["center", "leg"]);
    let pmx_bone_names: Vec<&str> = pmx_model.bones.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(pmx_bone_names, vec!["center", "leg"]);

    // Frame range spans the motion; each VMD bone has a matching PMX bone.
    assert_eq!(frame_range_of_bones(&vmd_motion), Some((0, 30)));
    for key in &vmd_motion.bones {
        assert!(
            pmx_model.bones.iter().any(|b| b.name == key.name),
            "vmd bone {:?} has no pmx counterpart",
            key.name
        );
    }
}

// ---------------------------------------------------------------------------
// Helper accessors (mirror the private helper in vmd_parse.rs, self-contained)
// ---------------------------------------------------------------------------

/// `(min, max)` frame over `motion.bones`, or `None` when empty.
fn frame_range_of_bones(motion: &VmdMotion) -> Option<(u32, u32)> {
    motion
        .bones
        .iter()
        .map(|key| key.frame)
        .min()
        .zip(motion.bones.iter().map(|key| key.frame).max())
}
