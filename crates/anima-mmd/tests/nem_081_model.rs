// SPDX-License-Identifier: MIT

//! Deterministic integration tests for edge cases of `anima-mmd`'s model API
//! (`crates/anima-mmd/src/model.rs`).
//!
//! Exercises only the public exports: `MmdModel` and its sections, the
//! `Deform`/`MmdToon`/`BoneTail`/`MmdMorphOffset` enums, `from_bytes`,
//! `MmdModel::from_path`, and the `bone_flags`/`morph_types` constants.
//! Every model is built in memory; no binary fixtures are committed.

use anima_mmd::{
    bone_flags, from_bytes, morph_types, BoneGrant, BoneIk, BoneIkLink, BoneTail, Deform, MmdBone,
    MmdError, MmdModel, MmdMorph, MmdMorphOffset, MmdToon, MmdVertex, PmxEncoding, MAX_VERTICES,
};
use std::path::Path;

fn metadata_model() -> MmdModel {
    MmdModel {
        name: "local".to_string(),
        name_global: "Global".to_string(),
        comment: "c".to_string(),
        comment_global: "CG".to_string(),
        version: 2.0,
        encoding: PmxEncoding::Utf8,
        vertices: vec![MmdVertex {
            position: [1.0, 2.0, 3.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.25, 0.75],
            edge_factor: 0.5,
            deform: Deform::Bdef1([0]),
        }],
        faces: vec![[0, 1, 2]],
        textures: vec!["tex.bmp".to_string()],
        materials: Vec::new(),
        bones: Vec::new(),
        morphs: Vec::new(),
    }
}

#[test]
fn model_metadata_fields_are_accessible_and_clone_independent() {
    let model = metadata_model();
    assert_eq!(model.name, "local");
    assert_eq!(model.name_global, "Global");
    assert_eq!(model.comment, "c");
    assert_eq!(model.comment_global, "CG");
    assert_eq!(model.version, 2.0);
    assert_eq!(model.encoding, PmxEncoding::Utf8);
    assert_eq!(model.vertices.len(), 1);
    assert_eq!(model.vertices[0].position, [1.0, 2.0, 3.0]);
    assert_eq!(model.faces, vec![[0, 1, 2]]);
    assert_eq!(model.textures, vec!["tex.bmp".to_string()]);
    assert!(model.materials.is_empty());
    assert!(model.bones.is_empty());
    assert!(model.morphs.is_empty());

    let mut cloned = model.clone();
    assert_eq!(cloned, model);
    cloned.name = "changed".to_string();
    cloned.vertices[0].edge_factor = 9.0;
    assert_ne!(cloned, model);
    assert_eq!(model.name, "local");
    assert_eq!(model.vertices[0].edge_factor, 0.5);
}

#[test]
fn bone_fields_and_flag_options_are_accessible() {
    let bone = MmdBone {
        name: "leg".to_string(),
        name_global: "Leg".to_string(),
        position: [0.0, -5.0, 0.0],
        parent_index: -1,
        layer: 2,
        flags: bone_flags::TAIL_INDEX | bone_flags::IK | bone_flags::FIXED_AXIS,
        tail: BoneTail::Bone(9),
        grant: Some(bone_grant()),
        fixed_axis: Some([0.0, 1.0, 0.0]),
        local_axes: Some(([1.0, 0.0, 0.0], [0.0, 0.0, 1.0])),
        external_parent_key: Some(3),
        ik: Some(bone_ik()),
    };
    assert_eq!(bone.parent_index, -1);
    assert_eq!(bone.layer, 2);
    assert!(bone.flags & bone_flags::TAIL_INDEX != 0);
    assert!(bone.flags & bone_flags::IK != 0);
    assert!(bone.flags & bone_flags::FIXED_AXIS != 0);
    assert!(!(bone.flags & bone_flags::LOCAL_AXES != 0));
    match bone.tail {
        BoneTail::Bone(idx) => assert_eq!(idx, 9),
        _ => panic!("expected BoneTail::Bone"),
    }
    let grant = bone.grant.expect("grant present");
    assert_eq!(grant.parent_index, 1);
    assert!((grant.ratio - 0.5).abs() < f32::EPSILON);
    assert!(grant.local && grant.rotation && !grant.translation);
    assert_eq!(bone.fixed_axis, Some([0.0, 1.0, 0.0]));
    assert_eq!(bone.local_axes, Some(([1.0, 0.0, 0.0], [0.0, 0.0, 1.0])));
    assert_eq!(bone.external_parent_key, Some(3));
    let ik = bone.ik.expect("ik present");
    assert_eq!(ik.effector_index, 8);
    assert_eq!(ik.links.len(), 1);
    assert_eq!(ik.links[0].index, 7);
}

fn bone_grant() -> BoneGrant {
    BoneGrant {
        parent_index: 1,
        ratio: 0.5,
        local: true,
        rotation: true,
        translation: false,
    }
}

fn bone_ik() -> BoneIk {
    BoneIk {
        effector_index: 8,
        iteration: 20,
        max_angle: 0.25,
        links: vec![BoneIkLink {
            index: 7,
            angle_limit: Some(([0.0, 0.0, -1.0], [0.0, 0.0, 1.0])),
        }],
    }
}

#[test]
fn bone_flag_constants_are_distinct_single_bits() {
    let flags = [
        bone_flags::TAIL_INDEX,
        bone_flags::IK,
        bone_flags::GRANT_LOCAL,
        bone_flags::GRANT_ROTATION,
        bone_flags::GRANT_TRANSLATION,
        bone_flags::FIXED_AXIS,
        bone_flags::LOCAL_AXES,
        bone_flags::EXTERNAL_PARENT,
    ];
    for i in 0..flags.len() {
        assert!(
            flags[i].is_power_of_two(),
            "{{flags[i]:?}} is not a power of two"
        );
        assert!(
            !flags[..i].contains(&flags[i]),
            "duplicate flag {{flags[i]:?}}"
        );
    }
    assert_eq!(bone_flags::TAIL_INDEX, 0x0001);
    assert_eq!(bone_flags::IK, 0x0020);
    assert_eq!(bone_flags::GRANT_LOCAL, 0x0080);
    assert_eq!(bone_flags::GRANT_ROTATION, 0x0100);
    assert_eq!(bone_flags::GRANT_TRANSLATION, 0x0200);
    assert_eq!(bone_flags::FIXED_AXIS, 0x0400);
    assert_eq!(bone_flags::LOCAL_AXES, 0x0800);
    assert_eq!(bone_flags::EXTERNAL_PARENT, 0x2000);
}

#[test]
fn morph_offset_variants_and_type_constants_are_accessible() {
    let morph = MmdMorph {
        name: "smile".to_string(),
        name_global: "Smile".to_string(),
        panel: 3,
        morph_type: morph_types::VERTEX,
        offsets: vec![
            MmdMorphOffset::Group {
                morph_index: 2,
                weight: 0.5,
            },
            MmdMorphOffset::Vertex {
                vertex_index: 0,
                offset: [0.0, 0.1, 0.0],
            },
            MmdMorphOffset::Bone {
                bone_index: -1,
                position: [1.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            MmdMorphOffset::Uv {
                vertex_index: 1,
                offset: [0.0; 4],
            },
            MmdMorphOffset::AdditionalUv {
                uv_index: 2,
                vertex_index: 3,
                offset: [0.0; 4],
            },
            MmdMorphOffset::Material {
                material_index: -1,
                mode: 1,
                diffuse: [0.0; 4],
                specular: [0.0; 3],
                shininess: 0.0,
                ambient: [0.0; 3],
                edge_color: [0.0; 4],
                edge_size: 0.0,
                texture_color: [0.0; 4],
                sphere_texture_color: [0.0; 4],
                toon_color: [0.0; 4],
            },
        ],
    };
    assert_eq!(morph.panel, 3);
    assert_eq!(morph.morph_type, morph_types::VERTEX);
    assert_eq!(morph.offsets.len(), 6);

    match morph.offsets[0] {
        MmdMorphOffset::Group {
            morph_index,
            weight,
        } => {
            assert_eq!(morph_index, 2);
            assert!((weight - 0.5).abs() < f32::EPSILON);
        }
        other => panic!("expected Group, got {other:?}"),
    }
    match morph.offsets[1] {
        MmdMorphOffset::Vertex {
            vertex_index,
            offset,
        } => {
            assert_eq!(vertex_index, 0);
            assert_eq!(offset, [0.0, 0.1, 0.0]);
        }
        other => panic!("expected Vertex, got {other:?}"),
    }
    match morph.offsets[2] {
        MmdMorphOffset::Bone { bone_index, .. } => assert_eq!(bone_index, -1),
        other => panic!("expected Bone, got {other:?}"),
    }
    match morph.offsets[3] {
        MmdMorphOffset::Uv { vertex_index, .. } => assert_eq!(vertex_index, 1),
        other => panic!("expected Uv, got {other:?}"),
    }
    match morph.offsets[4] {
        MmdMorphOffset::AdditionalUv { uv_index, .. } => assert_eq!(uv_index, 2),
        other => panic!("expected AdditionalUv, got {other:?}"),
    }
    match morph.offsets[5] {
        MmdMorphOffset::Material {
            material_index,
            mode,
            ..
        } => {
            assert_eq!(material_index, -1);
            assert_eq!(mode, 1);
        }
        other => panic!("expected Material, got {other:?}"),
    }

    assert_eq!(morph_types::GROUP, 0);
    assert_eq!(morph_types::VERTEX, 1);
    assert_eq!(morph_types::BONE, 2);
    assert_eq!(morph_types::UV, 3);
    assert_eq!(morph_types::ADDITIONAL_UV_1, 4);
    assert_eq!(morph_types::ADDITIONAL_UV_2, 5);
    assert_eq!(morph_types::ADDITIONAL_UV_3, 6);
    assert_eq!(morph_types::ADDITIONAL_UV_4, 7);
    assert_eq!(morph_types::MATERIAL, 8);
}

#[test]
fn empty_vertex_material_morph_lists_are_valid() {
    let model = MmdModel {
        name: "empty".to_string(),
        name_global: String::new(),
        comment: String::new(),
        comment_global: String::new(),
        version: 2.0,
        encoding: PmxEncoding::Utf16Le,
        vertices: Vec::new(),
        faces: Vec::new(),
        textures: Vec::new(),
        materials: Vec::new(),
        bones: Vec::new(),
        morphs: Vec::new(),
    };
    assert!(model.vertices.is_empty());
    assert!(model.faces.is_empty());
    assert!(model.textures.is_empty());
    assert!(model.materials.is_empty());
    assert!(model.bones.is_empty());
    assert!(model.morphs.is_empty());
    assert_eq!(model.encoding, PmxEncoding::Utf16Le);

    // Round-trip a minimal valid PMX (zero sections) through the public parser.
    let parsed = from_bytes(&minimal_pmx()).expect("zero-section PMX must parse");
    assert!(parsed.vertices.is_empty());
    assert!(parsed.faces.is_empty());
    assert!(parsed.textures.is_empty());
    assert!(parsed.materials.is_empty());
    assert!(parsed.bones.is_empty());
    assert!(parsed.morphs.is_empty());
    assert_eq!(parsed.version, 2.0);
    assert_eq!(parsed.encoding, PmxEncoding::Utf8);
}

fn minimal_pmx() -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(b"PMX ");
    b.extend_from_slice(&2.0f32.to_le_bytes());
    b.push(8); // header_size
    b.push(1); // encoding UTF-8
    b.push(0); // additional_uv
    b.extend_from_slice(&[4u8; 6]); // index sizes: vertex, texture, material, bone, morph, rigid_body
    for _ in 0..4 {
        b.extend_from_slice(&0i32.to_le_bytes()); // four empty UTF-8 strings
    }
    for _ in 0..6 {
        b.extend_from_slice(&0u32.to_le_bytes()); // zero counts for every section
    }
    b
}

#[test]
fn deform_toon_and_tail_payloads_preserve_equality() {
    assert_eq!(Deform::Bdef1([4]), Deform::Bdef1([4]));
    assert_ne!(Deform::Bdef1([4]), Deform::Bdef1([5]));
    let bdef4 = Deform::Bdef4([0, 1, 2, 3], [0.25, 0.25, 0.25, 0.25]);
    match bdef4 {
        Deform::Bdef4(idx, w) => {
            assert_eq!(idx, [0, 1, 2, 3]);
            assert!((w.iter().sum::<f32>() - 1.0).abs() < f32::EPSILON);
        }
        other => panic!("expected Bdef4, got {other:?}"),
    }
    let sdef = Deform::Sdef {
        indices: [5, 6],
        weights: [0.3, 0.7],
        c: [1.0, 0.0, 0.0],
        r0: [0.0, 1.0, 0.0],
        r1: [0.0, 0.0, 1.0],
    };
    match sdef {
        Deform::Sdef {
            indices,
            weights,
            c,
            r0,
            r1,
        } => {
            assert_eq!(indices, [5, 6]);
            assert_eq!(weights, [0.3, 0.7]);
            assert_eq!(c, [1.0, 0.0, 0.0]);
            assert_eq!(r0, [0.0, 1.0, 0.0]);
            assert_eq!(r1, [0.0, 0.0, 1.0]);
        }
        other => panic!("expected Sdef, got {other:?}"),
    }

    assert_eq!(MmdToon::Index(-1), MmdToon::Index(-1));
    assert_ne!(MmdToon::Index(1), MmdToon::Builtin(1));
    assert_eq!(MmdToon::Builtin(3), MmdToon::Builtin(3));

    assert_eq!(
        BoneTail::Offset([1.0, 2.0, 3.0]),
        BoneTail::Offset([1.0, 2.0, 3.0])
    );
    assert_ne!(BoneTail::Bone(2), BoneTail::Offset([0.0, 0.0, 0.0]));
}

#[test]
fn from_bytes_rejects_unsafe_input_without_panicking() {
    // Empty input truncates in the header.
    assert!(matches!(
        from_bytes(&[]),
        Err(MmdError::Truncated { at }) if at == "header"
    ));
    // Short input truncates in the header.
    assert!(matches!(
        from_bytes(b"PM"),
        Err(MmdError::Truncated { at }) if at == "header"
    ));
    // Bad magic is rejected.
    assert!(matches!(from_bytes(b"PMD\x00"), Err(MmdError::BadMagic)));
    // Unsupported version carries the value.
    match from_bytes(&bad_version_pmx(2.1)) {
        Err(MmdError::UnsupportedVersion(v)) => assert_eq!(v.to_bits(), 2.1f32.to_bits()),
        other => panic!("expected UnsupportedVersion, got {other:?}"),
    }
    // Vertex count above the allocation limit is rejected, not panicked.
    assert!(matches!(
        from_bytes(&over_limit_pmx()),
        Err(MmdError::InvalidData(_))
    ));
    // Missing file via from_path surfaces an I/O error.
    match MmdModel::from_path(Path::new("/nonexistent/nem_081-model-must-not-exist.pmx")) {
        Err(MmdError::Io(io_err)) => {
            assert_eq!(io_err.kind(), std::io::ErrorKind::NotFound);
            assert!(!io_err.to_string().is_empty());
        }
        other => panic!("expected MmdError::Io(NotFound), got {other:?}"),
    }
}

fn bad_version_pmx(version: f32) -> Vec<u8> {
    let mut b = minimal_pmx();
    b[4..8].copy_from_slice(&version.to_le_bytes());
    b
}

/// Minimal PMX with the vertex count field patched above MAX_VERTICES.
fn over_limit_pmx() -> Vec<u8> {
    let mut b = minimal_pmx();
    // Layout: "PMX "(4) + version(4) + header_size(1) + encoding(1) + additional_uv(1)
    // + index_sizes(6) = 17, then 4 empty UTF-8 strings (4 x 4 bytes) = 16 → offset 33
    // is the vertex count u32.
    let at = 17 + 16;
    b[at..at + 4].copy_from_slice(&((MAX_VERTICES as u32) + 1).to_le_bytes());
    b
}
