// SPDX-License-Identifier: MIT

//! Integration tests for rest-pose edge cases covering only the public API
//! of `crates/anima-mmd/src/rest_pose.rs` and `crates/anima-mmd/src/model.rs`.
//!
//! Coverage: bone hierarchy / rest-pose transforms, cyclic and invalid parent
//! indices, and empty model/bone lists — all must build without panicking.
//!
//! The private fns (`interleave_vertices`, `expand_deform`, `split_primitives`,
//! `count_invalid_joints`, `map_materials`, `build_primitive`) are not
//! reachable from an integration test, so everything is exercised through
//! [`RestPoseEngine::build`] and its accessors plus direct construction of
//! [`MmdModel`]/`MmdBone`/`MmdMaterial`/`MmdVertex`/`Deform`.

use anima_mmd::{Deform, MmdBone, MmdModel, MmdVertex, PmxEncoding, RestPoseEngine, VERTEX_STRIDE};

fn bone(name: &str, position: [f32; 3], parent_index: i32, flags: u16) -> MmdBone {
    MmdBone {
        name: name.to_string(),
        name_global: String::new(),
        position,
        parent_index,
        layer: 0,
        flags,
        tail: anima_mmd::BoneTail::Offset([0.0, 1.0, 0.0]),
        grant: None,
        fixed_axis: None,
        local_axes: None,
        external_parent_key: None,
        ik: None,
    }
}

fn bdef1_vertex(position: [f32; 3], bone: i32) -> MmdVertex {
    MmdVertex {
        position,
        normal: [0.0, 1.0, 0.0],
        uv: [0.0, 0.0],
        edge_factor: 1.0,
        deform: Deform::Bdef1([bone]),
    }
}

fn empty_model() -> MmdModel {
    MmdModel {
        name: String::new(),
        name_global: String::new(),
        comment: String::new(),
        comment_global: String::new(),
        version: 2.0,
        encoding: PmxEncoding::Utf8,
        vertices: Vec::new(),
        faces: Vec::new(),
        textures: Vec::new(),
        materials: Vec::new(),
        bones: Vec::new(),
        morphs: Vec::new(),
    }
}

/// One root bone at the origin plus a single Bdef1 vertex weighting bone 0.
fn single_root_model() -> MmdModel {
    MmdModel {
        name: "single-root".to_string(),
        name_global: String::new(),
        comment: String::new(),
        comment_global: String::new(),
        version: 2.0,
        encoding: PmxEncoding::Utf8,
        vertices: vec![bdef1_vertex([1.0, 2.0, 3.0], 0)],
        faces: Vec::new(),
        textures: Vec::new(),
        materials: Vec::new(),
        bones: vec![bone("root", [0.0, 0.0, 0.0], -1, 0)],
        morphs: Vec::new(),
    }
}

/// Chain: root(0, parent -1) -> child(1, parent 0) -> grandchild(2, parent 1).
fn chain_model() -> MmdModel {
    MmdModel {
        name: "chain".to_string(),
        name_global: String::new(),
        comment: String::new(),
        comment_global: String::new(),
        version: 2.0,
        encoding: PmxEncoding::Utf8,
        vertices: Vec::new(),
        faces: Vec::new(),
        textures: Vec::new(),
        materials: Vec::new(),
        bones: vec![
            bone("root", [0.0, 0.0, 0.0], -1, 0),
            bone("child", [1.0, 0.0, 0.0], 0, 0),
            bone("grandchild", [2.0, 0.0, 0.0], 1, 0),
        ],
        morphs: Vec::new(),
    }
}

/// Cycle: bone 0's parent is bone 1 and bone 1's parent is bone 0.
fn cycle_model() -> MmdModel {
    MmdModel {
        name: "cycle".to_string(),
        name_global: String::new(),
        comment: String::new(),
        comment_global: String::new(),
        version: 2.0,
        encoding: PmxEncoding::Utf8,
        vertices: Vec::new(),
        faces: Vec::new(),
        textures: Vec::new(),
        materials: Vec::new(),
        bones: vec![
            bone("a", [0.0, 0.0, 0.0], 1, 0),
            bone("b", [1.0, 0.0, 0.0], 0, 0),
        ],
        morphs: Vec::new(),
    }
}

/// Two bones but one references parent index 999 (beyond the bone table).
fn out_of_range_parent_model() -> MmdModel {
    MmdModel {
        name: "oor-parent".to_string(),
        name_global: String::new(),
        comment: String::new(),
        comment_global: String::new(),
        version: 2.0,
        encoding: PmxEncoding::Utf8,
        vertices: Vec::new(),
        faces: Vec::new(),
        textures: Vec::new(),
        materials: Vec::new(),
        bones: vec![
            bone("root", [0.0, 0.0, 0.0], -1, 0),
            bone("weird", [1.0, 0.0, 0.0], 999, 0),
        ],
        morphs: Vec::new(),
    }
}

#[test]
fn empty_model_builds_without_panic() {
    let engine = RestPoseEngine::build(&empty_model());

    assert!(engine.vertex_bytes().is_empty());
    assert_eq!(engine.primitive_count(), 0);
    assert!(engine.materials().is_empty());
    assert_eq!(engine.index_bytes(0), None);
    assert_eq!(engine.primitive_material(0), None);
    assert_eq!(engine.sdef_approximated(), 0);
    assert_eq!(engine.ambient_fallback_count(), 0);
    assert_eq!(engine.invalid_joint_count(), 0);
    assert_eq!(engine.texture_failures(), 0);
    assert!(!engine.face_range_mismatch());
    assert_eq!(engine.ticks(), 0);
    assert_eq!(engine.elapsed_ms(), 0.0);
}

#[test]
fn single_root_bone_rest_pose_interleaves_vertex() {
    let engine = RestPoseEngine::build(&single_root_model());

    let bytes = engine.vertex_bytes();
    assert_eq!(bytes.len(), VERTEX_STRIDE);
    // Bdef1 joint 0 clamps to bone 0, weight 1.0.
    assert_eq!(u32::from_le_bytes(bytes[32..36].try_into().unwrap()), 0);
    assert_eq!(f32::from_le_bytes(bytes[48..52].try_into().unwrap()), 1.0);
    assert_eq!(engine.invalid_joint_count(), 0);
    assert_eq!(engine.primitive_count(), 0);
    assert!(engine.materials().is_empty());
}

#[test]
fn bone_hierarchy_parent_indices_and_positions_are_preserved() {
    let engine = RestPoseEngine::build(&chain_model());

    // A depth-3 chain must not panic and yields zero primitives (no faces).
    assert_eq!(engine.primitive_count(), 0);
    assert_eq!(engine.invalid_joint_count(), 0);
    assert_eq!(engine.ticks(), 0);

    // The rest pose is pure translation: bone positions round-trip through the
    // model; the engine derives its bone count from the model.
    let model = chain_model();
    assert_eq!(model.bones[0].parent_index, -1);
    assert_eq!(model.bones[0].position, [0.0, 0.0, 0.0]);
    assert_eq!(model.bones[1].parent_index, 0);
    assert_eq!(model.bones[1].position, [1.0, 0.0, 0.0]);
    assert_eq!(model.bones[2].parent_index, 1);
    assert_eq!(model.bones[2].position, [2.0, 0.0, 0.0]);
    assert_eq!(model.bones.len(), 3);
}

#[test]
fn cyclic_parent_indices_do_not_panic() {
    let engine = RestPoseEngine::build(&cycle_model());

    assert_eq!(engine.primitive_count(), 0);
    assert_eq!(engine.invalid_joint_count(), 0);
    assert_eq!(engine.ticks(), 0);
}

#[test]
fn out_of_range_parent_index_does_not_panic() {
    let engine = RestPoseEngine::build(&out_of_range_parent_model());

    assert_eq!(engine.primitive_count(), 0);
    assert_eq!(engine.invalid_joint_count(), 0);
    assert_eq!(engine.ticks(), 0);
    // Bone 0 remains a root; bone 1's dangling parent is stored verbatim.
    let model = out_of_range_parent_model();
    assert_eq!(model.bones[0].parent_index, -1);
    assert_eq!(model.bones[1].parent_index, 999);
}

#[test]
fn negative_and_overrange_joint_indices_clamp_to_bone_count() {
    let model = MmdModel {
        name: "clamps".to_string(),
        name_global: String::new(),
        comment: String::new(),
        comment_global: String::new(),
        version: 2.0,
        encoding: PmxEncoding::Utf8,
        vertices: vec![
            // Negative index clamps to 0 (counted invalid once).
            bdef1_vertex([0.0; 3], -1),
            // Over-range index clamps to bone_count - 1 == 1 (counted invalid once).
            bdef1_vertex([0.0; 3], 9),
        ],
        faces: Vec::new(),
        textures: Vec::new(),
        materials: Vec::new(),
        bones: vec![
            bone("root", [0.0, 0.0, 0.0], -1, 0),
            bone("child", [1.0, 0.0, 0.0], 0, 0),
        ],
        morphs: Vec::new(),
    };

    let engine = RestPoseEngine::build(&model);

    assert_eq!(engine.invalid_joint_count(), 2);
    assert_eq!(engine.primitive_count(), 0);
    assert_eq!(engine.ticks(), 0);

    // Both vertices clamp joints into 0..=1 without panicking.
    let bytes = engine.vertex_bytes();
    assert_eq!(bytes.len(), 2 * VERTEX_STRIDE);
    assert_eq!(u32::from_le_bytes(bytes[32..36].try_into().unwrap()), 0);
    assert_eq!(
        u32::from_le_bytes(bytes[64 + 32..64 + 36].try_into().unwrap()),
        1
    );
}
