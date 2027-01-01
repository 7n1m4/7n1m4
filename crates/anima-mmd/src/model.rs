// SPDX-License-Identifier: MIT

//! Typed PMX 2.0 document model produced by [`crate::from_bytes`].

use std::path::Path;

use crate::error::MmdError;

/// Maximum number of vertices accepted (guards allocation on hostile input).
pub const MAX_VERTICES: usize = 1_000_000;
/// Maximum number of face indices accepted (i.e. 3× the face count).
pub const MAX_FACE_INDICES: usize = 5_000_000;
/// Maximum number of textures accepted.
pub const MAX_TEXTURES: usize = 10_000;
/// Maximum number of materials accepted.
pub const MAX_MATERIALS: usize = 4_096;
/// Maximum number of bones accepted.
pub const MAX_BONES: usize = 4_096;
/// Maximum number of IK links per IK bone accepted.
pub const MAX_IK_LINKS: usize = 256;
/// Maximum number of additional UV sets accepted (spec default is 4).
pub const MAX_ADDITIONAL_UV: usize = 16;
/// Maximum number of morphs accepted.
pub const MAX_MORPHS: usize = 4_096;
/// Maximum number of offsets per morph accepted (a full-model vertex morph
/// can legitimately carry tens of thousands).
pub const MAX_MORPH_OFFSETS: usize = 5_000_000;

/// String encoding flag stored in the PMX header.
///
/// The flag is trusted, never sniffed: `0` = UTF-16LE, `1` = UTF-8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PmxEncoding {
    /// UTF-16LE with a byte-length prefix on every string.
    Utf16Le,
    /// UTF-8 with a byte-length prefix on every string.
    Utf8,
}

/// Skinning deformation stored per vertex.
///
/// Weights always sum to 1.0 for well-formed models. `Sdef` carries the full
/// SDEF state (rotation center `c` and rotation references `r0`/`r1`) rather
/// than the single vector shown in a naïve abbreviation of the format, because
/// the renderer lane needs all three for correct (or BDEF2-fallback) skinning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Deform {
    /// Single bone influence (deform type 0).
    Bdef1([i32; 1]),
    /// Two bone influences with explicit weight pair (deform type 1).
    ///
    /// `[w0, w1]` with `w0 + w1 == 1.0`; the file stores only `w0`.
    Bdef2([i32; 2], [f32; 2]),
    /// Four bone influences with explicit weights (deform type 2).
    Bdef4([i32; 4], [f32; 4]),
    /// SDEF (deform type 3) — dual-quaternion-ish rigid skinning.
    Sdef {
        /// Bone indices for the two SDEF influences.
        indices: [i32; 2],
        /// Weights for the two influences (`w0` from file, `w1 = 1 - w0`).
        weights: [f32; 2],
        /// Rotation center (SDEF `C` vector).
        c: [f32; 3],
        /// Rotation reference 0 (SDEF `R0` vector).
        r0: [f32; 3],
        /// Rotation reference 1 (SDEF `R1` vector).
        r1: [f32; 3],
    },
}

/// A single mesh vertex.
#[derive(Debug, Clone, PartialEq)]
pub struct MmdVertex {
    /// Object-space position.
    pub position: [f32; 3],
    /// Object-space normal.
    pub normal: [f32; 3],
    /// Base UV set (set 0). Additional UV sets are parsed past but not stored.
    pub uv: [f32; 2],
    /// Edge (inverted-hull) scale factor; 1.0 = normal, 0.0 = no edge.
    pub edge_factor: f32,
    /// Skinning deformation (bone influences + weights).
    pub deform: Deform,
}

/// Toon-shading reference stored per material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmdToon {
    /// Index into the texture table (PMX toon mode 0).
    Index(i32),
    /// Index into MMD's built-in toon ramp set (PMX toon mode 1).
    ///
    /// AIRI does not redistribute the built-in `toonNN.bmp` ramps; the
    /// renderer falls back to a two-step ramp and logs once per model.
    Builtin(u8),
}

/// A PMX material record.
#[derive(Debug, Clone, PartialEq)]
pub struct MmdMaterial {
    /// Local (authoring-language) material name.
    pub name: String,
    /// Global (English) material name, may be empty.
    pub name_global: String,
    /// Diffuse RGBA.
    pub diffuse: [f32; 4],
    /// Specular RGB.
    pub specular: [f32; 3],
    /// Specular strength (shininess).
    pub specular_strength: f32,
    /// Ambient RGB (used as the toon shade color).
    pub ambient: [f32; 3],
    /// Drawing flags bitfield (`0x10` = edge enabled).
    pub flags: u8,
    /// Edge (inverted-hull) color RGBA.
    pub edge_color: [f32; 4],
    /// Edge (inverted-hull) size.
    pub edge_size: f32,
    /// Index into the texture table, or -1 for none.
    pub texture_index: i32,
    /// Index into the texture table for the sphere map, or -1 for none.
    pub sphere_texture_index: i32,
    /// Sphere blend mode byte (`0` = none, `1` = multiply, `2` = add).
    pub sphere_mode: u8,
    /// Toon reference (texture-table index or built-in ramp id).
    pub toon: MmdToon,
    /// Free-form memo string stored by the authoring tool.
    pub comment: String,
    /// Raw vertex-index count consumed by this material (multiple of 3).
    ///
    /// The PMX spec calls this "face vertex count"; three.js and MMD both
    /// store the raw index count, not the face count. Divide by 3 for faces.
    pub vertex_count: i32,
}

/// Bone "tail" reference: either an offset from the bone position or a
/// reference to another bone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BoneTail {
    /// Tail offset relative to the bone position (flag `0x0001` clear).
    Offset([f32; 3]),
    /// Index of the bone whose position is the tail (flag `0x0001` set).
    Bone(i32),
}

/// Bone rotation/translation inheritance ("grant") data, present when the
/// `0x0100` or `0x0200` bone flag is set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneGrant {
    /// Index of the parent bone this bone inherits motion from.
    pub parent_index: i32,
    /// Inheritance ratio (0..=1 for rotation, can be >1 for translation).
    pub ratio: f32,
    /// True when inheritance is evaluated in the local (parent-relative)
    /// frame; false for global. Decoded from bone flag `0x0080`, matching
    /// three-stdlib's mmdparser.
    pub local: bool,
    /// Bone flag `0x0100`: inherits rotation.
    pub rotation: bool,
    /// Bone flag `0x0200`: inherits translation.
    pub translation: bool,
}

/// One link (constrained bone) in an IK chain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneIkLink {
    /// Index of the link bone.
    pub index: i32,
    /// Optional per-link angle limit (lower, upper) in radians.
    pub angle_limit: Option<([f32; 3], [f32; 3])>,
}

/// Inverse kinematics definition stored on the IK bone itself.
#[derive(Debug, Clone, PartialEq)]
pub struct BoneIk {
    /// Index of the end-effector bone (e.g. the toe for a leg IK).
    pub effector_index: i32,
    /// Solver iteration count.
    pub iteration: u32,
    /// Maximum angle (radians) a link may rotate per iteration.
    pub max_angle: f32,
    /// Chain links, outermost first.
    pub links: Vec<BoneIkLink>,
}

/// PMX bone record.
///
/// Note: PMX bones carry **no rest rotation/quaternion** — the rest pose is
/// pure translation in bone space. Poses come from motion data (`.vmd`).
#[derive(Debug, Clone, PartialEq)]
pub struct MmdBone {
    /// Local (authoring-language) bone name.
    pub name: String,
    /// Global (English) bone name, may be empty.
    pub name_global: String,
    /// Rest position in model space.
    pub position: [f32; 3],
    /// Parent bone index, or -1 for root bones.
    pub parent_index: i32,
    /// Transform layer (stacking order for evaluation).
    pub layer: i32,
    /// Raw bone flags bitfield (see [`bone_flags`]).
    pub flags: u16,
    /// Tail reference (offset or bone index).
    pub tail: BoneTail,
    /// Rotation/translation inheritance, if enabled.
    pub grant: Option<BoneGrant>,
    /// Fixed rotation axis, if flag `0x0400` is set.
    pub fixed_axis: Option<[f32; 3]>,
    /// Local X/Z axes, if flag `0x0800` is set.
    pub local_axes: Option<([f32; 3], [f32; 3])>,
    /// External-parent deform key, if flag `0x2000` is set.
    pub external_parent_key: Option<i32>,
    /// IK definition, if flag `0x0020` is set.
    pub ik: Option<BoneIk>,
}

/// PMX bone flags (bitfield, re-exported for convenience).
pub mod bone_flags {
    /// Tail reference is a bone index rather than a position offset.
    pub const TAIL_INDEX: u16 = 0x0001;
    /// Bone carries an IK definition.
    pub const IK: u16 = 0x0020;
    /// Grant (inheritance) is evaluated in local frame (see [`super::BoneGrant::local`]).
    pub const GRANT_LOCAL: u16 = 0x0080;
    /// Bone inherits rotation from its grant parent.
    pub const GRANT_ROTATION: u16 = 0x0100;
    /// Bone inherits translation from its grant parent.
    pub const GRANT_TRANSLATION: u16 = 0x0200;
    /// Bone has a fixed rotation axis.
    pub const FIXED_AXIS: u16 = 0x0400;
    /// Bone rotates around local X/Z axes instead of world axes.
    pub const LOCAL_AXES: u16 = 0x0800;
    /// Bone carries an external-parent deform key (PhysX/outside motion link).
    pub const EXTERNAL_PARENT: u16 = 0x2000;
}

/// PMX morph type byte values as stored in the file.
pub mod morph_types {
    /// Group morph — a weighted sum of member morphs.
    pub const GROUP: u8 = 0;
    /// Vertex morph — per-vertex position offsets.
    pub const VERTEX: u8 = 1;
    /// Bone morph — per-bone position/rotation offsets.
    pub const BONE: u8 = 2;
    /// UV morph — per-vertex UV offset (vec4).
    pub const UV: u8 = 3;
    /// Additional-UV morph 1 — per-vertex offset (vec4).
    pub const ADDITIONAL_UV_1: u8 = 4;
    /// Additional-UV morph 2 — per-vertex offset (vec4).
    pub const ADDITIONAL_UV_2: u8 = 5;
    /// Additional-UV morph 3 — per-vertex offset (vec4).
    pub const ADDITIONAL_UV_3: u8 = 6;
    /// Additional-UV morph 4 — per-vertex offset (vec4).
    pub const ADDITIONAL_UV_4: u8 = 7;
    /// Material morph — per-material parameter offsets.
    pub const MATERIAL: u8 = 8;
}

/// One offset entry inside an [`MmdMorph`].
///
/// The variant matches the morph's `morph_type` byte (see [`morph_types`]).
/// Vertex and UV morph indices are **unsigned** on the wire; the others are
/// signed (`-1` = "no reference", kept as `-1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MmdMorphOffset {
    /// Group member reference (`morph_types::GROUP`).
    Group {
        /// Index of the member morph (unsigned value as stored; never `-1`).
        morph_index: i32,
        /// Weight of the member morph (`0..=1` typical, not enforced).
        weight: f32,
    },
    /// Per-vertex position offset (`morph_types::VERTEX`).
    Vertex {
        /// Vertex index (unsigned on the wire).
        vertex_index: u32,
        /// Position offset added to the base position.
        offset: [f32; 3],
    },
    /// Per-bone position/rotation offset (`morph_types::BONE`).
    Bone {
        /// Bone index, or `-1` for none.
        bone_index: i32,
        /// Position offset.
        position: [f32; 3],
        /// Rotation offset (quaternion, as stored: x, y, z, w).
        rotation: [f32; 4],
    },
    /// Per-vertex UV offset (`morph_types::UV`).
    Uv {
        /// Vertex index (unsigned on the wire).
        vertex_index: u32,
        /// UV offset (vec4, as stored).
        offset: [f32; 4],
    },
    /// Per-vertex additional-UV offset (`morph_types::ADDITIONAL_UV_1..=4`).
    ///
    /// The on-wire element layout (vertex index + vec4 offset) is the same as
    /// [`MmdMorphOffset::Uv`]; the additional-UV channel is carried in
    /// `uv_index` (1..=4). Layout verified against the PMX spec, not against a
    /// real model — three-stdlib does not decode these elements.
    AdditionalUv {
        /// Which additional-UV channel (1..=4) this morph edits.
        uv_index: u8,
        /// Vertex index (unsigned on the wire).
        vertex_index: u32,
        /// Offset for the additional-UV channel (vec4).
        offset: [f32; 4],
    },
    /// Per-material parameter offset (`morph_types::MATERIAL`).
    ///
    /// `material_index == -1` means "all materials" per the PMX spec.
    Material {
        /// Material index, or `-1` for all materials.
        material_index: i32,
        /// Offset mode: 0 = add, 1 = multiply.
        mode: u8,
        /// Diffuse RGBA offset/factor.
        diffuse: [f32; 4],
        /// Specular RGB offset/factor.
        specular: [f32; 3],
        /// Specular strength offset/factor.
        shininess: f32,
        /// Ambient RGB offset/factor.
        ambient: [f32; 3],
        /// Edge color RGBA offset/factor.
        edge_color: [f32; 4],
        /// Edge size offset/factor.
        edge_size: f32,
        /// Texture color offset/factor.
        texture_color: [f32; 4],
        /// Sphere-texture (environment) color offset/factor.
        sphere_texture_color: [f32; 4],
        /// Toon color offset/factor.
        toon_color: [f32; 4],
    },
}

/// A PMX morph record.
///
/// `panel` is stored raw (PMX editor display-panel byte; meaning varies by
/// tool). `morph_type` is stored raw and matches the offset variant tags
/// (see [`morph_types`]).
#[derive(Debug, Clone, PartialEq)]
pub struct MmdMorph {
    /// Local (authoring-language) morph name.
    pub name: String,
    /// Global (English) morph name, may be empty.
    pub name_global: String,
    /// Display panel byte (0 = system, 1 = eyebrow, 2 = eye, 3 = mouth,
    /// 4 = other; tools vary — stored raw, not interpreted).
    pub panel: u8,
    /// Morph type byte (see [`morph_types`]).
    pub morph_type: u8,
    /// Offsets in file order.
    pub offsets: Vec<MmdMorphOffset>,
}

/// A fully decoded PMX 2.0 model, limited to the sections AIRI consumes.
///
/// Sections after morphs (display frames, rigid bodies, joints) are **not**
/// decoded — the parser stops after the morphs section and ignores any bytes
/// after it (a file that ends there is equally valid).
#[derive(Debug, Clone, PartialEq)]
pub struct MmdModel {
    /// Local (authoring-language) model name.
    pub name: String,
    /// Global (English) model name, may be empty.
    pub name_global: String,
    /// Local (authoring-language) model comment.
    pub comment: String,
    /// Global (English) model comment, may be empty.
    pub comment_global: String,
    /// PMX version as read from the `f32` version field (2.0 for PMX 2.0).
    pub version: f32,
    /// String encoding flag from the header.
    pub encoding: PmxEncoding,
    /// Vertices in file order.
    pub vertices: Vec<MmdVertex>,
    /// Triangles as absolute vertex indices (always 3 per triangle).
    pub faces: Vec<[u32; 3]>,
    /// Texture paths as stored (Windows separators, mojibake and all).
    pub textures: Vec<String>,
    /// Materials in file order.
    pub materials: Vec<MmdMaterial>,
    /// Bones in file order.
    pub bones: Vec<MmdBone>,
    /// Morphs in file order.
    ///
    /// Display frames, rigid bodies and joints (everything after morphs) are
    /// never interpreted.
    pub morphs: Vec<MmdMorph>,
}

impl MmdModel {
    /// Read and parse a `.pmx` file from disk.
    ///
    /// # Errors
    ///
    /// Returns [`MmdError::Io`] if the file cannot be read, otherwise any
    /// error [`crate::from_bytes`] can produce.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, MmdError> {
        let bytes = std::fs::read(path)?;
        crate::from_bytes(&bytes)
    }
}

#[cfg(test)]
mod tdd_w127_tests {
    use super::*;
    use crate::error::MmdError;
    use std::io;
    use std::path::Path;

    fn sample_vertex() -> MmdVertex {
        MmdVertex {
            position: [1.0, 2.0, 3.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.25, 0.75],
            edge_factor: 0.5,
            deform: Deform::Bdef2([3, 7], [0.6, 0.4]),
        }
    }

    fn sample_material() -> MmdMaterial {
        MmdMaterial {
            name: "skin".to_string(),
            name_global: "Skin".to_string(),
            diffuse: [1.0, 0.8, 0.6, 1.0],
            specular: [0.1, 0.1, 0.1],
            specular_strength: 5.0,
            ambient: [0.2, 0.2, 0.2],
            flags: 0x10,
            edge_color: [0.0, 0.0, 0.0, 1.0],
            edge_size: 1.5,
            texture_index: 2,
            sphere_texture_index: -1,
            sphere_mode: 1,
            toon: MmdToon::Builtin(3),
            comment: "memo".to_string(),
            vertex_count: 36,
        }
    }

    fn sample_bone() -> MmdBone {
        MmdBone {
            name: "leg".to_string(),
            name_global: "Leg".to_string(),
            position: [0.0, -5.0, 0.0],
            parent_index: -1,
            layer: 2,
            flags: bone_flags::TAIL_INDEX | bone_flags::IK,
            tail: BoneTail::Bone(9),
            grant: Some(BoneGrant {
                parent_index: 1,
                ratio: 0.5,
                local: true,
                rotation: true,
                translation: false,
            }),
            fixed_axis: None,
            local_axes: None,
            external_parent_key: None,
            ik: Some(BoneIk {
                effector_index: 8,
                iteration: 20,
                max_angle: 0.25,
                links: vec![BoneIkLink {
                    index: 7,
                    angle_limit: Some(([0.0, 0.0, -1.0], [0.0, 0.0, 1.0])),
                }],
            }),
        }
    }

    fn sample_model() -> MmdModel {
        MmdModel {
            name: "local".to_string(),
            name_global: "global".to_string(),
            comment: "c".to_string(),
            comment_global: "cg".to_string(),
            version: 2.0,
            encoding: PmxEncoding::Utf8,
            vertices: vec![sample_vertex()],
            faces: vec![[0, 1, 2]],
            textures: vec!["tex.bmp".to_string()],
            materials: vec![sample_material()],
            bones: vec![sample_bone()],
            morphs: vec![MmdMorph {
                name: "smile".to_string(),
                name_global: "Smile".to_string(),
                panel: 3,
                morph_type: morph_types::VERTEX,
                offsets: vec![MmdMorphOffset::Vertex {
                    vertex_index: 0,
                    offset: [0.0, 0.1, 0.0],
                }],
            }],
        }
    }

    #[test]
    fn limits_match_documented_guards() {
        assert_eq!(MAX_VERTICES, 1_000_000);
        assert_eq!(MAX_FACE_INDICES, 5_000_000);
        assert_eq!(MAX_TEXTURES, 10_000);
        assert_eq!(MAX_MATERIALS, 4_096);
        assert_eq!(MAX_BONES, 4_096);
        assert_eq!(MAX_IK_LINKS, 256);
        assert_eq!(MAX_ADDITIONAL_UV, 16);
        assert_eq!(MAX_MORPHS, 4_096);
        assert_eq!(MAX_MORPH_OFFSETS, 5_000_000);
    }

    #[test]
    fn pmx_encoding_variants_are_distinct_and_copyable() {
        let a = PmxEncoding::Utf16Le;
        let b = a;
        assert_eq!(a, b);
        assert_ne!(PmxEncoding::Utf16Le, PmxEncoding::Utf8);
        assert_eq!(format!("{:?}", PmxEncoding::Utf8), "Utf8");
        assert_eq!(format!("{:?}", PmxEncoding::Utf16Le), "Utf16Le");
    }

    #[test]
    fn bone_flag_and_morph_type_constants_have_spec_values() {
        assert_eq!(bone_flags::TAIL_INDEX, 0x0001);
        assert_eq!(bone_flags::IK, 0x0020);
        assert_eq!(bone_flags::GRANT_LOCAL, 0x0080);
        assert_eq!(bone_flags::GRANT_ROTATION, 0x0100);
        assert_eq!(bone_flags::GRANT_TRANSLATION, 0x0200);
        assert_eq!(bone_flags::FIXED_AXIS, 0x0400);
        assert_eq!(bone_flags::LOCAL_AXES, 0x0800);
        assert_eq!(bone_flags::EXTERNAL_PARENT, 0x2000);
        // each bone flag is a single distinct bit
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
            assert!(flags[i].is_power_of_two());
            assert!(!flags[..i].contains(&flags[i]));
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
    fn deform_toon_and_tail_variants_preserve_payloads() {
        assert_eq!(Deform::Bdef1([4]), Deform::Bdef1([4]));
        assert_ne!(Deform::Bdef1([4]), Deform::Bdef1([5]));
        let bdef4 = Deform::Bdef4([0, 1, 2, 3], [0.25, 0.25, 0.25, 0.25]);
        match bdef4 {
            Deform::Bdef4(idx, w) => {
                assert_eq!(idx, [0, 1, 2, 3]);
                assert_eq!(w.iter().sum::<f32>(), 1.0);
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
        assert_eq!(
            BoneTail::Offset([1.0, 2.0, 3.0]),
            BoneTail::Offset([1.0, 2.0, 3.0])
        );
        assert_ne!(BoneTail::Bone(2), BoneTail::Offset([0.0, 0.0, 0.0]));
    }

    #[test]
    fn model_construction_stores_sections_and_clones_independently() {
        let model = sample_model();
        assert_eq!(model.name, "local");
        assert_eq!(model.name_global, "global");
        assert_eq!(model.version, 2.0);
        assert_eq!(model.encoding, PmxEncoding::Utf8);
        assert_eq!(model.vertices.len(), 1);
        assert_eq!(model.vertices[0].position, [1.0, 2.0, 3.0]);
        assert_eq!(model.vertices[0].uv, [0.25, 0.75]);
        assert_eq!(model.faces, vec![[0, 1, 2]]);
        assert_eq!(model.textures, vec!["tex.bmp".to_string()]);

        let mut cloned = model.clone();
        assert_eq!(cloned, model);
        cloned.name = "changed".to_string();
        cloned.vertices[0].edge_factor = 9.0;
        assert_ne!(cloned, model);
        assert_eq!(model.name, "local");
        assert_eq!(model.vertices[0].edge_factor, 0.5);
    }

    #[test]
    fn material_bone_and_morph_fields_are_accessible() {
        let mat = sample_material();
        assert_eq!(mat.name, "skin");
        assert_eq!(mat.diffuse, [1.0, 0.8, 0.6, 1.0]);
        assert_eq!(mat.texture_index, 2);
        assert_eq!(mat.sphere_texture_index, -1);
        assert_eq!(mat.toon, MmdToon::Builtin(3));
        assert_eq!(mat.vertex_count, 36);
        assert_eq!(mat.vertex_count % 3, 0);

        let bone = sample_bone();
        assert_eq!(bone.parent_index, -1);
        assert_eq!(bone.flags, bone_flags::TAIL_INDEX | bone_flags::IK);
        assert_eq!(bone.tail, BoneTail::Bone(9));
        let grant = bone.grant.expect("grant present");
        assert_eq!(grant.parent_index, 1);
        assert!((grant.ratio - 0.5).abs() < f32::EPSILON);
        assert!(grant.local && grant.rotation && !grant.translation);
        let ik = bone.ik.expect("ik present");
        assert_eq!(ik.effector_index, 8);
        assert_eq!(ik.links.len(), 1);
        assert_eq!(ik.links[0].index, 7);
        assert_eq!(
            ik.links[0].angle_limit,
            Some(([0.0, 0.0, -1.0], [0.0, 0.0, 1.0]))
        );
        assert!(bone.fixed_axis.is_none());
        assert!(bone.local_axes.is_none());
        assert!(bone.external_parent_key.is_none());

        let morph = &sample_model().morphs[0];
        assert_eq!(morph.panel, 3);
        assert_eq!(morph.morph_type, morph_types::VERTEX);
        match morph.offsets[0] {
            MmdMorphOffset::Vertex {
                vertex_index,
                offset,
            } => {
                assert_eq!(vertex_index, 0);
                assert_eq!(offset, [0.0, 0.1, 0.0]);
            }
            other => panic!("expected Vertex offset, got {other:?}"),
        }
    }

    #[test]
    fn morph_offset_variants_preserve_distinct_payloads() {
        assert_eq!(
            MmdMorphOffset::Group {
                morph_index: 2,
                weight: 0.5
            },
            MmdMorphOffset::Group {
                morph_index: 2,
                weight: 0.5
            }
        );
        assert_ne!(
            MmdMorphOffset::Uv {
                vertex_index: 1,
                offset: [0.0; 4]
            },
            MmdMorphOffset::AdditionalUv {
                uv_index: 1,
                vertex_index: 1,
                offset: [0.0; 4]
            }
        );
        let bone_off = MmdMorphOffset::Bone {
            bone_index: -1,
            position: [1.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        match bone_off {
            MmdMorphOffset::Bone {
                bone_index,
                position,
                rotation,
            } => {
                assert_eq!(bone_index, -1);
                assert_eq!(position, [1.0, 0.0, 0.0]);
                assert_eq!(rotation, [0.0, 0.0, 0.0, 1.0]);
            }
            other => panic!("expected Bone, got {other:?}"),
        }
        let mat_off = MmdMorphOffset::Material {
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
        };
        match mat_off {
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
    }

    #[test]
    fn from_path_missing_file_yields_io_not_found() {
        let err = MmdModel::from_path(Path::new("/nonexistent/w127-definitely-missing-model.pmx"))
            .expect_err("missing file must fail");
        match err {
            MmdError::Io(io_err) => {
                assert_eq!(io_err.kind(), io::ErrorKind::NotFound);
                assert!(!io_err.to_string().is_empty());
            }
            other => panic!("expected MmdError::Io(NotFound), got {other:?}"),
        }
    }
}
