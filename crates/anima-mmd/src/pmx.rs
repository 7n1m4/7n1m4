// SPDX-License-Identifier: MIT

//! PMX 2.0 binary reader.
//!
//! Layout (all little-endian, verified against three-stdlib's mmdparser and
//! the P10 design note):
//!
//! ```text
//! "PMX " (4) | version: f32 (=2.0) | header_size: u8 (=8) |
//! encoding: u8 (0=UTF-16LE, 1=UTF-8) | additional_uv_count: u8 |
//! vertex/texture/material/bone/morph/rigid_body index sizes: u8 × 6
//! 4 × length-prefixed strings (model name, model-name-global, comment, comment-global)
//! vertices, faces, textures, materials, bones, morphs…
//! ```
//!
//! This reader decodes everything up to and including the morphs section.
//! Display frames, rigid bodies and joints (everything after morphs) are
//! never interpreted. Physics and IK *evaluation* remain out of scope for
//! the M0 parser milestone (IK data is decoded and stored, never run).

use crate::cursor::Cursor;
use crate::error::MmdError;
use crate::model::{
    BoneGrant, BoneIk, BoneIkLink, BoneTail, Deform, MmdBone, MmdMaterial, MmdModel, MmdMorph,
    MmdMorphOffset, MmdToon, MmdVertex, PmxEncoding, MAX_ADDITIONAL_UV, MAX_BONES,
    MAX_FACE_INDICES, MAX_IK_LINKS, MAX_MATERIALS, MAX_MORPHS, MAX_MORPH_OFFSETS, MAX_TEXTURES,
    MAX_VERTICES,
};

/// Deform type byte values as stored in the file.
const DEFORM_BDEF1: u8 = 0;
const DEFORM_BDEF2: u8 = 1;
const DEFORM_BDEF4: u8 = 2;
const DEFORM_SDEF: u8 = 3;

/// Parse a PMX 2.0 buffer into an [`MmdModel`].
pub(crate) fn parse(bytes: &[u8]) -> Result<MmdModel, MmdError> {
    let mut cur = Cursor::new(bytes);

    cur.set_section("header");
    let magic = cur.take_magic()?;
    if &magic != b"PMX " {
        return Err(MmdError::BadMagic);
    }
    let version = cur.f32()?;
    if version != 2.0 {
        return Err(MmdError::UnsupportedVersion(version));
    }
    // header_size (=8) is read and ignored: the layout is fixed, and using the
    // byte to skip would misparse any file that stores something unexpected.
    let _header_size = cur.u8()?;
    let encoding = match cur.u8()? {
        0 => PmxEncoding::Utf16Le,
        1 => PmxEncoding::Utf8,
        _ => {
            return Err(MmdError::InvalidData(
                "unknown encoding flag (only 0=UTF-16LE and 1=UTF-8 exist in PMX 2.0)",
            ));
        }
    };
    let additional_uv = cur.u8()?;
    if additional_uv as usize > MAX_ADDITIONAL_UV {
        return Err(MmdError::InvalidData("additional UV count exceeds limit"));
    }
    let vertex_index_size = index_size(cur.u8()?)?;
    let texture_index_size = index_size(cur.u8()?)?;
    // Validated but, apart from the morphs section, unused: morph element
    // indices are read with these sizes (display frames/physics sections are
    // never decoded).
    let material_index_size = index_size(cur.u8()?)?;
    let bone_index_size = index_size(cur.u8()?)?;
    let morph_index_size = index_size(cur.u8()?)?;
    let _rigid_body_index_size = index_size(cur.u8()?)?;

    cur.set_section("names");
    let name = cur.string(encoding)?;
    let name_global = cur.string(encoding)?;
    let comment = cur.string(encoding)?;
    let comment_global = cur.string(encoding)?;

    cur.set_section("vertices");
    let vertex_count = count(cur.u32()?, MAX_VERTICES)?;
    let mut vertices = Vec::with_capacity(vertex_count);
    for _ in 0..vertex_count {
        vertices.push(parse_vertex(&mut cur, additional_uv, bone_index_size)?);
    }

    cur.set_section("faces");
    let face_index_count = count(cur.u32()?, MAX_FACE_INDICES)?;
    if face_index_count % 3 != 0 {
        return Err(MmdError::InvalidData(
            "face index count is not a multiple of 3",
        ));
    }
    let mut faces = Vec::with_capacity(face_index_count / 3);
    for _ in 0..face_index_count / 3 {
        let a = cur.index_unsigned(vertex_index_size)?;
        let b = cur.index_unsigned(vertex_index_size)?;
        let c = cur.index_unsigned(vertex_index_size)?;
        for idx in [a, b, c] {
            if idx as usize >= vertices.len() {
                return Err(MmdError::InvalidData("face index out of range"));
            }
        }
        faces.push([a, b, c]);
    }

    cur.set_section("textures");
    let texture_count = count(cur.u32()?, MAX_TEXTURES)?;
    let mut textures = Vec::with_capacity(texture_count);
    for _ in 0..texture_count {
        textures.push(cur.string(encoding)?);
    }

    cur.set_section("materials");
    let material_count = count(cur.u32()?, MAX_MATERIALS)?;
    let mut materials = Vec::with_capacity(material_count);
    for _ in 0..material_count {
        materials.push(parse_material(&mut cur, encoding, texture_index_size)?);
    }

    cur.set_section("bones");
    let bone_count = count(cur.u32()?, MAX_BONES)?;
    let mut bones = Vec::with_capacity(bone_count);
    for _ in 0..bone_count {
        bones.push(parse_bone(&mut cur, encoding, bone_index_size)?);
    }

    // The morphs section follows bones. Display frames, rigid bodies and
    // joints (everything after morphs) are never interpreted — a file that
    // ends right after the morphs section is equally valid.
    cur.set_section("morphs");
    let morph_count = count(cur.u32()?, MAX_MORPHS)?;
    let mut morphs = Vec::with_capacity(morph_count);
    for _ in 0..morph_count {
        morphs.push(parse_morph(
            &mut cur,
            encoding,
            vertex_index_size,
            bone_index_size,
            material_index_size,
            morph_index_size,
        )?);
    }
    validate_morph_indices(&morphs, vertices.len(), bones.len(), materials.len())?;

    Ok(MmdModel {
        name,
        name_global,
        comment,
        comment_global,
        version,
        encoding,
        vertices,
        faces,
        textures,
        materials,
        bones,
        morphs,
    })
}

/// Validate a stored index-size byte.
fn index_size(raw: u8) -> Result<u8, MmdError> {
    match raw {
        1 | 2 | 4 => Ok(raw),
        _ => Err(MmdError::InvalidData("index size must be 1, 2 or 4")),
    }
}

/// Validate a section count stored as `u32` against an allocation limit.
fn count(raw: u32, limit: usize) -> Result<usize, MmdError> {
    let n = raw as usize;
    if n > limit {
        return Err(MmdError::InvalidData("section count exceeds limit"));
    }
    Ok(n)
}

/// Parse a single vertex record.
fn parse_vertex(
    cur: &mut Cursor<'_>,
    additional_uv: u8,
    bone_index_size: u8,
) -> Result<MmdVertex, MmdError> {
    let position = cur.f32_array::<3>()?;
    let normal = cur.f32_array::<3>()?;
    let uv = cur.f32_array::<2>()?;
    // Additional UV sets are vec4 each; parse and discard (the renderer lane
    // does not consume them yet).
    for _ in 0..additional_uv {
        cur.skip(16)?;
    }

    let deform_type = cur.u8()?;
    let deform = match deform_type {
        DEFORM_BDEF1 => Deform::Bdef1([cur.index_signed(bone_index_size)?]),
        DEFORM_BDEF2 => {
            let a = cur.index_signed(bone_index_size)?;
            let b = cur.index_signed(bone_index_size)?;
            let w = cur.f32()?;
            Deform::Bdef2([a, b], [w, 1.0 - w])
        }
        DEFORM_BDEF4 => {
            let indices = [
                cur.index_signed(bone_index_size)?,
                cur.index_signed(bone_index_size)?,
                cur.index_signed(bone_index_size)?,
                cur.index_signed(bone_index_size)?,
            ];
            let weights = cur.f32_array::<4>()?;
            Deform::Bdef4(indices, weights)
        }
        DEFORM_SDEF => {
            let a = cur.index_signed(bone_index_size)?;
            let b = cur.index_signed(bone_index_size)?;
            let w = cur.f32()?;
            let c = cur.f32_array::<3>()?;
            let r0 = cur.f32_array::<3>()?;
            let r1 = cur.f32_array::<3>()?;
            Deform::Sdef {
                indices: [a, b],
                weights: [w, 1.0 - w],
                c,
                r0,
                r1,
            }
        }
        other => return Err(MmdError::UnsupportedDeformType(other)),
    };

    let edge_factor = cur.f32()?;
    Ok(MmdVertex {
        position,
        normal,
        uv,
        edge_factor,
        deform,
    })
}

/// Parse a single material record.
fn parse_material(
    cur: &mut Cursor<'_>,
    encoding: PmxEncoding,
    texture_index_size: u8,
) -> Result<MmdMaterial, MmdError> {
    let name = cur.string(encoding)?;
    let name_global = cur.string(encoding)?;
    let diffuse = cur.f32_array::<4>()?;
    let specular = cur.f32_array::<3>()?;
    let specular_strength = cur.f32()?;
    let ambient = cur.f32_array::<3>()?;
    let flags = cur.u8()?;
    let edge_color = cur.f32_array::<4>()?;
    let edge_size = cur.f32()?;
    let texture_index = cur.index_signed(texture_index_size)?;
    let sphere_texture_index = cur.index_signed(texture_index_size)?;
    let sphere_mode = cur.u8()?;
    let toon_mode = cur.u8()?;
    let toon = match toon_mode {
        0 => MmdToon::Index(cur.index_signed(texture_index_size)?),
        1 => MmdToon::Builtin(cur.u8()?),
        _ => {
            return Err(MmdError::InvalidData(
                "unknown toon mode (expected 0=texture index, 1=built-in)",
            ))
        }
    };
    let comment = cur.string(encoding)?;
    let raw_vertex_count = i64::from(cur.u32()?);
    if raw_vertex_count > i32::MAX as i64 {
        return Err(MmdError::InvalidData("material vertex count exceeds i32"));
    }
    Ok(MmdMaterial {
        name,
        name_global,
        diffuse,
        specular,
        specular_strength,
        ambient,
        flags,
        edge_color,
        edge_size,
        texture_index,
        sphere_texture_index,
        sphere_mode,
        toon,
        comment,
        vertex_count: raw_vertex_count as i32,
    })
}

/// Parse a single morph record.
///
/// Element layouts are verified against three-stdlib's mmdparser.js (what
/// AIRI's Vue stage runs), with two exceptions: additional-UV morphs
/// (types 4..=7) are parsed spec-consistently as `vertex index + vec4` but
/// cannot be verified against a real file (three-stdlib does not decode
/// them), and flip/display morphs (types 9 and 10) return
/// [`MmdError::UnsupportedMorphType`] because no layout is confirmed.
fn parse_morph(
    cur: &mut Cursor<'_>,
    encoding: PmxEncoding,
    vertex_index_size: u8,
    bone_index_size: u8,
    material_index_size: u8,
    morph_index_size: u8,
) -> Result<MmdMorph, MmdError> {
    use crate::model::morph_types;

    let name = cur.string(encoding)?;
    let name_global = cur.string(encoding)?;
    let panel = cur.u8()?;
    let morph_type = cur.u8()?;
    let offset_count = count(cur.u32()?, MAX_MORPH_OFFSETS)?;
    let mut offsets = Vec::with_capacity(offset_count);

    for _ in 0..offset_count {
        match morph_type {
            morph_types::GROUP => offsets.push(MmdMorphOffset::Group {
                morph_index: cur.index_signed(morph_index_size)?,
                weight: cur.f32()?,
            }),
            morph_types::VERTEX => offsets.push(MmdMorphOffset::Vertex {
                vertex_index: cur.index_unsigned(vertex_index_size)?,
                offset: cur.f32_array::<3>()?,
            }),
            morph_types::BONE => offsets.push(MmdMorphOffset::Bone {
                bone_index: cur.index_signed(bone_index_size)?,
                position: cur.f32_array::<3>()?,
                rotation: cur.f32_array::<4>()?,
            }),
            morph_types::UV => offsets.push(MmdMorphOffset::Uv {
                vertex_index: cur.index_unsigned(vertex_index_size)?,
                offset: cur.f32_array::<4>()?,
            }),
            morph_types::ADDITIONAL_UV_1
            | morph_types::ADDITIONAL_UV_2
            | morph_types::ADDITIONAL_UV_3
            | morph_types::ADDITIONAL_UV_4 => offsets.push(MmdMorphOffset::AdditionalUv {
                uv_index: morph_type - morph_types::ADDITIONAL_UV_1 + 1,
                vertex_index: cur.index_unsigned(vertex_index_size)?,
                offset: cur.f32_array::<4>()?,
            }),
            morph_types::MATERIAL => offsets.push(MmdMorphOffset::Material {
                material_index: cur.index_signed(material_index_size)?,
                mode: cur.u8()?,
                diffuse: cur.f32_array::<4>()?,
                specular: cur.f32_array::<3>()?,
                shininess: cur.f32()?,
                ambient: cur.f32_array::<3>()?,
                edge_color: cur.f32_array::<4>()?,
                edge_size: cur.f32()?,
                texture_color: cur.f32_array::<4>()?,
                sphere_texture_color: cur.f32_array::<4>()?,
                toon_color: cur.f32_array::<4>()?,
            }),
            other => return Err(MmdError::UnsupportedMorphType(other)),
        }
    }

    Ok(MmdMorph {
        name,
        name_global,
        panel,
        morph_type,
        offsets,
    })
}

/// Bounds-check every morph offset against the decoded document.
///
/// Indices are validated against the sections they reference (a forward
/// reference to a not-yet-declared morph is not possible here because this
/// runs after the whole morphs section is decoded):
/// - group members must reference an existing morph,
/// - vertex/UV/additional-UV indices must reference an existing vertex,
/// - bone indices must be `-1` (none) or reference an existing bone,
/// - material indices must be `-1` ("all materials") or reference an existing
///   material.
fn validate_morph_indices(
    morphs: &[MmdMorph],
    vertex_count: usize,
    bone_count: usize,
    material_count: usize,
) -> Result<(), MmdError> {
    for morph in morphs {
        for offset in &morph.offsets {
            match offset {
                MmdMorphOffset::Group { morph_index, .. } => {
                    if *morph_index < 0 || *morph_index as usize >= morphs.len() {
                        return Err(MmdError::InvalidData(
                            "group morph references out-of-range morph",
                        ));
                    }
                }
                MmdMorphOffset::Vertex { vertex_index, .. }
                | MmdMorphOffset::Uv { vertex_index, .. }
                | MmdMorphOffset::AdditionalUv { vertex_index, .. } => {
                    if *vertex_index as usize >= vertex_count {
                        return Err(MmdError::InvalidData(
                            "morph references out-of-range vertex",
                        ));
                    }
                }
                MmdMorphOffset::Bone { bone_index, .. } => {
                    if *bone_index != -1 && *bone_index as usize >= bone_count {
                        return Err(MmdError::InvalidData("morph references out-of-range bone"));
                    }
                }
                MmdMorphOffset::Material { material_index, .. } => {
                    if *material_index != -1 && *material_index as usize >= material_count {
                        return Err(MmdError::InvalidData(
                            "morph references out-of-range material",
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Parse a single bone record.
fn parse_bone(
    cur: &mut Cursor<'_>,
    encoding: PmxEncoding,
    bone_index_size: u8,
) -> Result<MmdBone, MmdError> {
    let name = cur.string(encoding)?;
    let name_global = cur.string(encoding)?;
    let position = cur.f32_array::<3>()?;
    let parent_index = cur.index_signed(bone_index_size)?;
    // Reserved/legacy "transform layer" — read as i32 (three-stdlib uses u32;
    // identical byte layout, only the sign interpretation differs).
    let layer = cur.i32()?;
    let flags = cur.u16()?;

    let tail = if flags & crate::model::bone_flags::TAIL_INDEX != 0 {
        BoneTail::Bone(cur.index_signed(bone_index_size)?)
    } else {
        BoneTail::Offset(cur.f32_array::<3>()?)
    };

    let grant = if flags
        & (crate::model::bone_flags::GRANT_ROTATION | crate::model::bone_flags::GRANT_TRANSLATION)
        != 0
    {
        Some(BoneGrant {
            parent_index: cur.index_signed(bone_index_size)?,
            ratio: cur.f32()?,
            local: flags & crate::model::bone_flags::GRANT_LOCAL != 0,
            rotation: flags & crate::model::bone_flags::GRANT_ROTATION != 0,
            translation: flags & crate::model::bone_flags::GRANT_TRANSLATION != 0,
        })
    } else {
        None
    };

    let fixed_axis = if flags & crate::model::bone_flags::FIXED_AXIS != 0 {
        Some(cur.f32_array::<3>()?)
    } else {
        None
    };

    let local_axes = if flags & crate::model::bone_flags::LOCAL_AXES != 0 {
        Some((cur.f32_array::<3>()?, cur.f32_array::<3>()?))
    } else {
        None
    };

    let external_parent_key = if flags & crate::model::bone_flags::EXTERNAL_PARENT != 0 {
        Some(cur.i32()?)
    } else {
        None
    };

    let ik = if flags & crate::model::bone_flags::IK != 0 {
        let effector_index = cur.index_signed(bone_index_size)?;
        let iteration = cur.u32()?;
        let max_angle = cur.f32()?;
        let link_count = count(cur.u32()?, MAX_IK_LINKS)?;
        let mut links = Vec::with_capacity(link_count);
        for _ in 0..link_count {
            let index = cur.index_signed(bone_index_size)?;
            let angle_limit = match cur.u8()? {
                0 => None,
                1 => Some((cur.f32_array::<3>()?, cur.f32_array::<3>()?)),
                _ => {
                    return Err(MmdError::InvalidData(
                        "IK link angle-limit flag must be 0 or 1",
                    ))
                }
            };
            links.push(BoneIkLink { index, angle_limit });
        }
        Some(BoneIk {
            effector_index,
            iteration,
            max_angle,
            links,
        })
    } else {
        None
    };

    Ok(MmdBone {
        name,
        name_global,
        position,
        parent_index,
        layer,
        flags,
        tail,
        grant,
        fixed_axis,
        local_axes,
        external_parent_key,
        ik,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encoding flags: 0 = UTF-16LE, 1 = UTF-8.
    const UTF16LE: u8 = 0;
    const UTF8: u8 = 1;

    /// Append a length-prefixed PMX string.
    fn put_string(buf: &mut Vec<u8>, encoding: u8, text: &str) {
        if encoding == UTF8 {
            buf.extend_from_slice(&(text.len() as i32).to_le_bytes());
            buf.extend_from_slice(text.as_bytes());
        } else {
            let units: Vec<u16> = text.encode_utf16().collect();
            buf.extend_from_slice(&((units.len() * 2) as i32).to_le_bytes());
            for unit in units {
                buf.extend_from_slice(&unit.to_le_bytes());
            }
        }
    }

    /// Append a little-endian `f32`.
    fn put_f32(buf: &mut Vec<u8>, value: f32) {
        buf.extend_from_slice(&value.to_le_bytes());
    }

    /// Append the PMX header (magic, version, globals) plus the four
    /// length-prefixed name/comment strings.
    fn put_header(buf: &mut Vec<u8>, encoding: u8) {
        buf.extend_from_slice(b"PMX ");
        put_f32(buf, 2.0);
        buf.push(8); // header_size, read and ignored
        buf.push(encoding);
        buf.push(0); // additional UV count
        for size in [1u8, 1, 1, 1, 1, 1] {
            buf.push(size); // vertex/texture/material/bone/morph/rigid-body index sizes
        }
        put_string(buf, encoding, "test model");
        put_string(buf, encoding, "");
        put_string(buf, encoding, "comment");
        put_string(buf, encoding, "");
    }

    /// Append the count that opens a section.
    fn put_count(buf: &mut Vec<u8>, n: u32) {
        buf.extend_from_slice(&n.to_le_bytes());
    }

    /// Build a minimal valid PMX 2.0 buffer: one model name and comment, zero
    /// vertices, faces, textures, materials, bones and morphs. Bytes after the
    /// morphs section (display frames, rigid bodies, joints) are never read, so
    /// the buffer ends there.
    fn minimal_pmx(encoding: u8) -> Vec<u8> {
        let mut buf = Vec::new();
        put_header(&mut buf, encoding);
        for _ in 0..6 {
            put_count(&mut buf, 0);
        }
        buf
    }

    /// Assert that `bytes` is rejected with a bounds error naming `section`.
    fn assert_truncated(bytes: &[u8], section: &str) {
        let error = parse(bytes).expect_err("truncated input must fail");
        assert!(
            matches!(&error, MmdError::Truncated { at } if *at == section),
            "expected Truncated {{ at: {section:?} }}, got {error:?}"
        );
    }

    #[test]
    fn parse_minimal_pmx_succeeds() {
        let model = parse(&minimal_pmx(1)).expect("minimal model must parse");

        assert_eq!(model.name, "test model");
        assert_eq!(model.name_global, "");
        assert_eq!(model.comment, "comment");
        assert_eq!(model.comment_global, "");
        assert_eq!(model.version, 2.0);
        assert_eq!(model.encoding, PmxEncoding::Utf8);
        assert!(model.vertices.is_empty());
        assert!(model.faces.is_empty());
        assert!(model.textures.is_empty());
        assert!(model.materials.is_empty());
        assert!(model.bones.is_empty());
        assert!(model.morphs.is_empty());
    }

    /// The same minimal model, encoded as UTF-16LE (the PMX default).
    #[test]
    fn parse_minimal_pmx_utf16_succeeds() {
        let buf = minimal_pmx(UTF16LE);

        let model = parse(&buf).expect("minimal UTF-16 model must parse");
        assert_eq!(model.name, "test model");
        assert_eq!(model.encoding, PmxEncoding::Utf16Le);
    }

    /// Both string encodings with the model name `猫`, under mixed 1/2/4-byte
    /// index widths. The widths are asserted through the indices they decode
    /// (faces, deform, texture/toon, bone parent, every morph offset kind):
    /// `MmdModel` does not retain the header width bytes, so a wrong width
    /// shows up as a misread index or a truncated parse.
    #[test]
    fn encodings_with_mixed_index_widths() {
        fn put_index(buf: &mut Vec<u8>, width: u8, value: i32) {
            match width {
                1 => buf.extend_from_slice(&(value as i8).to_le_bytes()),
                2 => buf.extend_from_slice(&(value as i16).to_le_bytes()),
                _ => buf.extend_from_slice(&value.to_le_bytes()),
            }
        }
        fn put_index_u(buf: &mut Vec<u8>, width: u8, value: u32) {
            match width {
                1 => buf.push(value as u8),
                2 => buf.extend_from_slice(&(value as u16).to_le_bytes()),
                _ => buf.extend_from_slice(&value.to_le_bytes()),
            }
        }
        fn put_floats(buf: &mut Vec<u8>, values: &[f32]) {
            for value in values {
                put_f32(buf, *value);
            }
        }

        // (vertex, texture, material, bone, morph, rigid-body) widths.
        let width_sets: [[u8; 6]; 3] = [[1, 2, 4, 1, 2, 4], [2, 4, 1, 2, 4, 1], [4, 1, 2, 4, 1, 2]];
        for encoding in [UTF8, UTF16LE] {
            for [vertex_w, texture_w, material_w, bone_w, morph_w, rigid_w] in width_sets {
                let mut buf = Vec::new();
                buf.extend_from_slice(b"PMX ");
                put_f32(&mut buf, 2.0);
                buf.push(8);
                buf.push(encoding);
                buf.push(0);
                for size in [vertex_w, texture_w, material_w, bone_w, morph_w, rigid_w] {
                    buf.push(size);
                }
                put_string(&mut buf, encoding, "猫");
                put_string(&mut buf, encoding, "");
                put_string(&mut buf, encoding, "");
                put_string(&mut buf, encoding, "");

                // One BDEF1 vertex pointing at bone 0.
                put_count(&mut buf, 1);
                put_floats(&mut buf, &[1.0, 2.0, 3.0, 0.0, 1.0, 0.0, 0.5, 0.5]);
                buf.push(DEFORM_BDEF1);
                put_index(&mut buf, bone_w, 0);
                put_f32(&mut buf, 0.0);

                // One face, all indices 0.
                put_count(&mut buf, 3);
                for _ in 0..3 {
                    put_index_u(&mut buf, vertex_w, 0);
                }

                put_count(&mut buf, 1);
                put_string(&mut buf, encoding, "t.png");

                // One material with no textures (toon by index).
                put_count(&mut buf, 1);
                put_string(&mut buf, encoding, "");
                put_string(&mut buf, encoding, "");
                put_floats(&mut buf, &[1.0, 1.0, 1.0, 1.0]);
                put_floats(&mut buf, &[0.0, 0.0, 0.0]);
                put_f32(&mut buf, 5.0);
                put_floats(&mut buf, &[0.1, 0.1, 0.1]);
                buf.push(0);
                put_floats(&mut buf, &[0.0, 0.0, 0.0, 1.0]);
                put_f32(&mut buf, 1.0);
                put_index(&mut buf, texture_w, -1);
                put_index(&mut buf, texture_w, -1);
                buf.push(0); // sphere mode
                buf.push(0); // toon mode: texture index
                put_index(&mut buf, texture_w, -1);
                put_string(&mut buf, encoding, "");
                put_count(&mut buf, 0);

                // One bone with no parent and an offset tail.
                put_count(&mut buf, 1);
                put_string(&mut buf, encoding, "root");
                put_string(&mut buf, encoding, "");
                put_floats(&mut buf, &[0.0, 1.0, 0.0]);
                put_index(&mut buf, bone_w, -1);
                buf.extend_from_slice(&0i32.to_le_bytes());
                buf.extend_from_slice(&0u16.to_le_bytes());
                put_floats(&mut buf, &[0.0, 0.5, 0.0]);

                // Five morphs, one offset each, covering group / vertex /
                // bone / UV / material index widths.
                put_count(&mut buf, 5);
                let morph_types = [
                    crate::model::morph_types::GROUP,
                    crate::model::morph_types::VERTEX,
                    crate::model::morph_types::BONE,
                    crate::model::morph_types::UV,
                    crate::model::morph_types::MATERIAL,
                ];
                for morph_type in morph_types {
                    put_string(&mut buf, encoding, "");
                    put_string(&mut buf, encoding, "");
                    buf.push(0); // panel
                    buf.push(morph_type);
                    put_count(&mut buf, 1);
                    match morph_type {
                        crate::model::morph_types::GROUP => {
                            put_index(&mut buf, morph_w, 0);
                            put_f32(&mut buf, 1.0);
                        }
                        crate::model::morph_types::VERTEX => {
                            put_index_u(&mut buf, vertex_w, 0);
                            put_floats(&mut buf, &[1.0, 0.0, 0.0]);
                        }
                        crate::model::morph_types::BONE => {
                            put_index(&mut buf, bone_w, 0);
                            put_floats(&mut buf, &[0.0, 1.0, 0.0]);
                            put_floats(&mut buf, &[0.0, 0.0, 0.0, 1.0]);
                        }
                        crate::model::morph_types::UV => {
                            put_index_u(&mut buf, vertex_w, 0);
                            put_floats(&mut buf, &[0.5, 0.0, 0.0, 0.0]);
                        }
                        _ => {
                            put_index(&mut buf, material_w, -1);
                            buf.push(0); // mode
                            put_floats(
                                &mut buf,
                                &[
                                    1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 5.0, 0.1, 0.1, 0.1, 0.0,
                                    0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0,
                                    1.0, 1.0, 1.0, 1.0,
                                ],
                            );
                        }
                    }
                }

                let model = parse(&buf).unwrap_or_else(|e| {
                    panic!(
                        "encoding {encoding}, widths v{vertex_w} t{texture_w} m{material_w} \
                         b{bone_w} morph{morph_w} rigid{rigid_w} must parse: {e:?}"
                    )
                });
                assert_eq!(model.name, "猫");
                assert_eq!(
                    model.encoding,
                    if encoding == UTF8 {
                        PmxEncoding::Utf8
                    } else {
                        PmxEncoding::Utf16Le
                    }
                );
                assert_eq!(model.vertices[0].position, [1.0, 2.0, 3.0]);
                assert_eq!(model.vertices[0].deform, Deform::Bdef1([0]));
                assert_eq!(model.faces, [[0, 0, 0]]);
                assert_eq!(model.textures, ["t.png"]);
                assert_eq!(model.materials[0].texture_index, -1);
                assert_eq!(model.materials[0].sphere_texture_index, -1);
                assert_eq!(model.materials[0].toon, MmdToon::Index(-1));
                assert_eq!(model.bones[0].parent_index, -1);
                assert_eq!(
                    model.morphs[0].offsets,
                    [MmdMorphOffset::Group {
                        morph_index: 0,
                        weight: 1.0
                    }]
                );
                assert!(matches!(
                    &model.morphs[1].offsets[0],
                    MmdMorphOffset::Vertex {
                        vertex_index: 0,
                        offset: [1.0, 0.0, 0.0]
                    }
                ));
                assert!(matches!(
                    &model.morphs[2].offsets[0],
                    MmdMorphOffset::Bone {
                        bone_index: 0,
                        position: [0.0, 1.0, 0.0],
                        ..
                    }
                ));
                assert!(matches!(
                    &model.morphs[3].offsets[0],
                    MmdMorphOffset::Uv {
                        vertex_index: 0,
                        offset: [0.5, 0.0, 0.0, 0.0]
                    }
                ));
                assert!(matches!(
                    &model.morphs[4].offsets[0],
                    MmdMorphOffset::Material {
                        material_index: -1,
                        ..
                    }
                ));
            }
        }
    }

    #[test]
    fn parse_rejects_bad_signature() {
        let mut bytes = minimal_pmx(1);
        bytes[0] = b'X';

        assert!(matches!(parse(&bytes), Err(MmdError::BadMagic)));
    }

    #[test]
    fn parse_rejects_truncated_header() {
        // The header is 16 bytes (magic 4 + version 4 + 8 global bytes): every
        // cut below that fails inside "header", and cutting into the model-name
        // length prefix reports "names".
        let bytes = minimal_pmx(1);
        for cut in [1, 4, 8, 15] {
            assert_truncated(&bytes[..cut], "header");
        }
        assert_truncated(&bytes[..17], "names");
    }

    /// Append one BDEF1 vertex record: position (3) + normal (3) + UV (2) +
    /// deform byte + bone index + edge factor = 52 bytes with 1-byte indices.
    fn put_vertex(buf: &mut Vec<u8>) {
        for value in [
            1.0f32, 2.0, 3.0, // position
            0.0, 1.0, 0.0, // normal
            0.5, 0.5, // uv
        ] {
            put_f32(buf, value);
        }
        buf.push(DEFORM_BDEF1);
        buf.push(0); // bone index 0
        put_f32(buf, 0.0); // edge factor
    }

    /// Length of one BDEF1 vertex record built by [`put_vertex`].
    const VERTEX_LEN: usize = 8 * 4 + 2 + 4;

    /// A model with one BDEF1 vertex. Returns the buffer and the offset of the
    /// vertex count inside it.
    fn one_vertex_pmx() -> (Vec<u8>, usize) {
        let mut buf = minimal_pmx(1);
        let vertex_count_at = buf.len() - 6 * 4;
        buf.truncate(vertex_count_at);
        put_count(&mut buf, 1);
        put_vertex(&mut buf);
        // Faces, textures, materials, bones, morphs (all empty).
        for _ in 0..5 {
            put_count(&mut buf, 0);
        }
        assert!(parse(&buf).is_ok());
        (buf, vertex_count_at)
    }

    #[test]
    fn parse_rejects_truncated_mid_body() {
        // Every cut inside the 52-byte record is a cut inside the vertex array.
        let (buf, vertex_count_at) = one_vertex_pmx();
        let vertex_at = vertex_count_at + 4;
        for cut in [1, 27, VERTEX_LEN - 1] {
            assert_truncated(&buf[..vertex_at + cut], "vertices");
        }

        // A count that promises more records than the buffer holds runs out of
        // input mid-array instead of reading past the end: the count says 4,
        // the buffer still carries exactly one record.
        let mut over_counted = buf;
        over_counted[vertex_count_at..vertex_at].copy_from_slice(&4u32.to_le_bytes());
        assert_truncated(&over_counted, "vertices");
    }

    #[test]
    fn parse_rejects_truncated_variable_width_index() {
        // Widen the vertex index to 4 bytes (header offset 11), promise one
        // face, then supply only 2 of the 4 bytes of its first index.
        let (mut buf, vertex_count_at) = one_vertex_pmx();
        buf[11] = 4;
        let face_count_at = vertex_count_at + 4 + VERTEX_LEN;
        buf[face_count_at..face_count_at + 4].copy_from_slice(&3u32.to_le_bytes());
        buf.truncate(face_count_at + 4 + 2);
        assert_truncated(&buf, "faces");
    }
}

#[cfg(test)]
mod tdd_w128_tests {
    use super::*;

    fn w128_put_str(buf: &mut Vec<u8>, text: &str) {
        buf.extend_from_slice(&(text.len() as i32).to_le_bytes());
        buf.extend_from_slice(text.as_bytes());
    }

    fn w128_put_f32(buf: &mut Vec<u8>, value: f32) {
        buf.extend_from_slice(&value.to_le_bytes());
    }

    fn w128_put_floats(buf: &mut Vec<u8>, values: &[f32]) {
        for value in values {
            w128_put_f32(buf, *value);
        }
    }

    fn w128_put_count(buf: &mut Vec<u8>, n: u32) {
        buf.extend_from_slice(&n.to_le_bytes());
    }

    /// UTF-8 header with empty name/comment strings and 1-byte index sizes.
    fn w128_header(additional_uv: u8) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"PMX ");
        w128_put_f32(&mut buf, 2.0);
        buf.push(8); // header_size at offset 8
        buf.push(1); // UTF-8 at offset 9
        buf.push(additional_uv); // offset 10; index sizes occupy 11..=16
        buf.extend_from_slice(&[1u8; 6]);
        for _ in 0..4 {
            w128_put_str(&mut buf, "");
        }
        buf
    }

    fn w128_minimal() -> Vec<u8> {
        let mut buf = w128_header(0);
        for _ in 0..6 {
            w128_put_count(&mut buf, 0);
        }
        buf
    }

    fn w128_assert_invalid<T>(result: Result<T, MmdError>, expected: &str) {
        match result {
            Err(MmdError::InvalidData(msg)) => assert_eq!(msg, expected),
            Err(other) => panic!("expected InvalidData({expected:?}), got {other:?}"),
            Ok(_) => panic!("expected InvalidData({expected:?}), got Ok"),
        }
    }

    #[test]
    fn index_size_and_count_limits() {
        for raw in [1u8, 2, 4] {
            assert_eq!(index_size(raw).expect("valid index size"), raw);
        }
        for raw in [0u8, 3, 5, 255] {
            w128_assert_invalid(index_size(raw), "index size must be 1, 2 or 4");
        }
        assert_eq!(count(0, 4).expect("zero within limit"), 0);
        assert_eq!(count(4, 4).expect("count at limit"), 4);
        w128_assert_invalid(count(5, 4), "section count exceeds limit");
        w128_assert_invalid(
            count(MAX_VERTICES as u32 + 1, MAX_VERTICES),
            "section count exceeds limit",
        );
        w128_assert_invalid(
            count(u32::MAX, MAX_MORPH_OFFSETS),
            "section count exceeds limit",
        );

        use crate::model::morph_types;

        let mut doc = w128_header(0);
        for _ in 0..5 {
            w128_put_count(&mut doc, 0); // vertices through bones
        }
        w128_put_count(&mut doc, 2);
        let mut group = vec![1]; // one-byte index of the second morph
        w128_put_f32(&mut group, 0.5);
        doc.extend(w128_morph_bytes(morph_types::GROUP, 1, &group));
        w128_put_str(&mut doc, "target");
        w128_put_str(&mut doc, "");
        doc.extend_from_slice(&[4, morph_types::VERTEX]);
        let count_at = doc.len();
        w128_put_count(&mut doc, 0);

        let model = parse(&doc).expect("group followed by a zero-offset morph");
        assert_eq!(model.morphs[1].name, "target");
        assert!(model.morphs[1].offsets.is_empty());

        doc[15] = 3; // invalid morph index width
        w128_assert_invalid(parse(&doc), "index size must be 1, 2 or 4");
        doc[15] = 1;
        doc.truncate(count_at);
        w128_put_count(&mut doc, MAX_MORPH_OFFSETS as u32 + 1);
        w128_assert_invalid(parse(&doc), "section count exceeds limit");
    }

    #[test]
    fn parse_rejects_bad_version_encoding_additional_uv_and_index_size() {
        for version in [1.0f32, 2.1, 0.0] {
            let mut buf = w128_minimal();
            buf[4..8].copy_from_slice(&version.to_le_bytes());
            match parse(&buf) {
                Err(MmdError::UnsupportedVersion(v)) => assert_eq!(v, version),
                other => panic!("expected UnsupportedVersion({version}), got {other:?}"),
            }
        }
        for encoding in [2u8, 255] {
            let mut buf = w128_minimal();
            buf[9] = encoding;
            w128_assert_invalid(
                parse(&buf),
                "unknown encoding flag (only 0=UTF-16LE and 1=UTF-8 exist in PMX 2.0)",
            );
        }
        let mut buf = w128_minimal();
        buf[10] = 17;
        w128_assert_invalid(parse(&buf), "additional UV count exceeds limit");
        // Boundary: 16 is accepted (with zero vertices there is nothing to skip).
        let mut buf = w128_minimal();
        buf[10] = 16;
        assert!(parse(&buf).is_ok());
        for slot in 11usize..=16 {
            let mut buf = w128_minimal();
            buf[slot] = 3;
            w128_assert_invalid(parse(&buf), "index size must be 1, 2 or 4");
        }
        for bad in [0u8, 5, 255] {
            let mut buf = w128_minimal();
            buf[11] = bad;
            w128_assert_invalid(parse(&buf), "index size must be 1, 2 or 4");
        }
    }

    #[test]
    fn parse_rejects_section_count_above_limit_in_each_section() {
        let limits: [u32; 6] = [
            MAX_VERTICES as u32 + 1,
            MAX_FACE_INDICES as u32 + 1,
            MAX_TEXTURES as u32 + 1,
            MAX_MATERIALS as u32 + 1,
            MAX_BONES as u32 + 1,
            MAX_MORPHS as u32 + 1,
        ];
        for (idx, over) in limits.iter().enumerate() {
            let mut buf = w128_header(0);
            for _ in 0..idx {
                w128_put_count(&mut buf, 0);
            }
            w128_put_count(&mut buf, *over);
            w128_assert_invalid(parse(&buf), "section count exceeds limit");
        }
    }

    #[test]
    fn parse_rejects_face_count_not_multiple_of_3_and_out_of_range_index() {
        fn buffer(face_count: u32, indices: &[u8]) -> Vec<u8> {
            let mut buf = w128_header(0);
            w128_put_count(&mut buf, 1);
            w128_put_floats(&mut buf, &[1.0, 2.0, 3.0, 0.0, 1.0, 0.0, 0.5, 0.5]);
            buf.push(DEFORM_BDEF1);
            buf.push(0);
            w128_put_f32(&mut buf, 0.0);
            w128_put_count(&mut buf, face_count);
            buf.extend_from_slice(indices);
            buf
        }
        w128_assert_invalid(
            parse(&buffer(4, &[])),
            "face index count is not a multiple of 3",
        );
        w128_assert_invalid(parse(&buffer(3, &[0, 1, 0])), "face index out of range");
        w128_assert_invalid(parse(&buffer(3, &[1, 0, 0])), "face index out of range");
        let mut ok = buffer(3, &[0, 0, 0]);
        for _ in 0..4 {
            w128_put_count(&mut ok, 0);
        }
        let model = parse(&ok).expect("single valid face must parse");
        assert_eq!(model.faces, [[0, 0, 0]]);
    }

    #[test]
    fn parse_vertex_deform_variants_and_unknown_type() {
        fn record(deform: u8, body: &[u8]) -> Vec<u8> {
            let mut buf = Vec::new();
            w128_put_floats(&mut buf, &[1.0, 2.0, 3.0, 0.0, 1.0, 0.0, 0.5, 0.25]);
            buf.push(deform);
            buf.extend_from_slice(body);
            w128_put_f32(&mut buf, 0.75);
            buf
        }
        let mut bdef2_body = vec![2u8, 5];
        w128_put_f32(&mut bdef2_body, 0.25);
        let bytes = record(DEFORM_BDEF2, &bdef2_body);
        let mut cur = Cursor::new(&bytes);
        let v = parse_vertex(&mut cur, 0, 1).expect("BDEF2 vertex");
        assert_eq!(v.position, [1.0, 2.0, 3.0]);
        assert_eq!(v.uv, [0.5, 0.25]);
        assert_eq!(v.deform, Deform::Bdef2([2, 5], [0.25, 0.75]));
        assert_eq!(v.edge_factor, 0.75);

        let mut bdef4_body = vec![0u8, 1, 2, 3];
        w128_put_floats(&mut bdef4_body, &[0.125, 0.25, 0.375, 0.25]);
        let bytes = record(DEFORM_BDEF4, &bdef4_body);
        let mut cur = Cursor::new(&bytes);
        let v = parse_vertex(&mut cur, 0, 1).expect("BDEF4 vertex");
        assert_eq!(
            v.deform,
            Deform::Bdef4([0, 1, 2, 3], [0.125, 0.25, 0.375, 0.25])
        );

        let mut sdef_body = vec![4u8, 6];
        w128_put_f32(&mut sdef_body, 0.25);
        w128_put_floats(
            &mut sdef_body,
            &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        );
        let bytes = record(DEFORM_SDEF, &sdef_body);
        let mut cur = Cursor::new(&bytes);
        let v = parse_vertex(&mut cur, 0, 1).expect("SDEF vertex");
        assert_eq!(
            v.deform,
            Deform::Sdef {
                indices: [4, 6],
                weights: [0.25, 0.75],
                c: [1.0, 0.0, 0.0],
                r0: [0.0, 1.0, 0.0],
                r1: [0.0, 0.0, 1.0],
            }
        );

        for unknown in [4u8, 99, 255] {
            let bytes = record(unknown, &[]);
            let mut cur = Cursor::new(&bytes);
            match parse_vertex(&mut cur, 0, 1) {
                Err(MmdError::UnsupportedDeformType(t)) => assert_eq!(t, unknown),
                other => panic!("expected UnsupportedDeformType({unknown}), got {other:?}"),
            }
        }
    }

    #[test]
    fn parse_vertex_skips_additional_uv_records() {
        let mut bytes = Vec::new();
        w128_put_floats(&mut bytes, &[1.0, 2.0, 3.0, 0.0, 1.0, 0.0, 0.5, 0.25]);
        // Two additional UV vec4 sets that must be skipped over.
        w128_put_floats(&mut bytes, &[9.0, 9.0, 9.0, 9.0, 8.0, 8.0, 8.0, 8.0]);
        bytes.push(DEFORM_BDEF1);
        bytes.push(0xFF);
        w128_put_f32(&mut bytes, 1.5);
        let mut cur = Cursor::new(&bytes);
        let v = parse_vertex(&mut cur, 2, 1).expect("vertex with additional UVs");
        assert_eq!(v.uv, [0.5, 0.25]);
        assert_eq!(v.deform, Deform::Bdef1([-1]));
        assert_eq!(v.edge_factor, 1.5);
    }

    fn w128_material_bytes(toon_mode: u8, toon_payload: &[u8], vertex_count: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        w128_put_str(&mut buf, "");
        w128_put_str(&mut buf, "");
        w128_put_floats(&mut buf, &[1.0, 0.5, 0.25, 1.0]);
        w128_put_floats(&mut buf, &[0.2, 0.3, 0.4]);
        w128_put_f32(&mut buf, 9.0);
        w128_put_floats(&mut buf, &[0.1, 0.1, 0.1]);
        buf.push(0x10);
        w128_put_floats(&mut buf, &[0.0, 0.0, 0.0, 1.0]);
        w128_put_f32(&mut buf, 2.0);
        buf.push(0xFF);
        buf.push(0xFF);
        buf.push(2);
        buf.push(toon_mode);
        buf.extend_from_slice(toon_payload);
        w128_put_str(&mut buf, "memo");
        w128_put_count(&mut buf, vertex_count);
        buf
    }

    #[test]
    fn parse_material_toon_modes_and_invalid_payloads() {
        let bytes = w128_material_bytes(1, &[7], 123);
        let mut cur = Cursor::new(&bytes);
        let m = parse_material(&mut cur, PmxEncoding::Utf8, 1).expect("builtin toon material");
        assert_eq!(m.diffuse, [1.0, 0.5, 0.25, 1.0]);
        assert_eq!(m.specular_strength, 9.0);
        assert_eq!(m.flags, 0x10);
        assert_eq!(m.edge_size, 2.0);
        assert_eq!(m.texture_index, -1);
        assert_eq!(m.sphere_texture_index, -1);
        assert_eq!(m.sphere_mode, 2);
        assert_eq!(m.toon, MmdToon::Builtin(7));
        assert_eq!(m.comment, "memo");
        assert_eq!(m.vertex_count, 123);

        let bytes = w128_material_bytes(0, &[3], 0);
        let mut cur = Cursor::new(&bytes);
        let m = parse_material(&mut cur, PmxEncoding::Utf8, 1).expect("indexed toon material");
        assert_eq!(m.toon, MmdToon::Index(3));

        let bytes = w128_material_bytes(2, &[], 0);
        let mut cur = Cursor::new(&bytes);
        w128_assert_invalid(
            parse_material(&mut cur, PmxEncoding::Utf8, 1),
            "unknown toon mode (expected 0=texture index, 1=built-in)",
        );

        let bytes = w128_material_bytes(1, &[0], u32::MAX);
        let mut cur = Cursor::new(&bytes);
        w128_assert_invalid(
            parse_material(&mut cur, PmxEncoding::Utf8, 1),
            "material vertex count exceeds i32",
        );

        let bytes = w128_material_bytes(1, &[0], i32::MAX as u32);
        let mut cur = Cursor::new(&bytes);
        let m = parse_material(&mut cur, PmxEncoding::Utf8, 1).expect("i32::MAX vertex count");
        assert_eq!(m.vertex_count, i32::MAX);
    }

    fn w128_morph_bytes(morph_type: u8, offset_count: u32, payload: &[u8]) -> Vec<u8> {
        let mut buf = Vec::new();
        w128_put_str(&mut buf, "");
        w128_put_str(&mut buf, "");
        buf.push(4);
        buf.push(morph_type);
        w128_put_count(&mut buf, offset_count);
        buf.extend_from_slice(payload);
        buf
    }

    #[test]
    fn parse_morph_additional_uv_types_and_unsupported_types() {
        for morph_type in 4u8..=7 {
            let mut payload = vec![9u8];
            w128_put_floats(&mut payload, &[1.0, 0.5, -0.25, 2.0]);
            let bytes = w128_morph_bytes(morph_type, 1, &payload);
            let mut cur = Cursor::new(&bytes);
            let morph =
                parse_morph(&mut cur, PmxEncoding::Utf8, 1, 1, 1, 1).expect("additional-UV morph");
            assert_eq!(morph.panel, 4);
            assert_eq!(morph.morph_type, morph_type);
            assert_eq!(
                morph.offsets,
                [MmdMorphOffset::AdditionalUv {
                    uv_index: morph_type - 3,
                    vertex_index: 9,
                    offset: [1.0, 0.5, -0.25, 2.0],
                }]
            );
        }
        for morph_type in [9u8, 10, 255] {
            let bytes = w128_morph_bytes(morph_type, 1, &[]);
            let mut cur = Cursor::new(&bytes);
            match parse_morph(&mut cur, PmxEncoding::Utf8, 1, 1, 1, 1) {
                Err(MmdError::UnsupportedMorphType(t)) => assert_eq!(t, morph_type),
                other => panic!("expected UnsupportedMorphType({morph_type}), got {other:?}"),
            }
        }
        let bytes = w128_morph_bytes(1, MAX_MORPH_OFFSETS as u32 + 1, &[]);
        let mut cur = Cursor::new(&bytes);
        w128_assert_invalid(
            parse_morph(&mut cur, PmxEncoding::Utf8, 1, 1, 1, 1),
            "section count exceeds limit",
        );
    }

    fn w128_morph_with(offset: MmdMorphOffset) -> MmdMorph {
        MmdMorph {
            name: String::new(),
            name_global: String::new(),
            panel: 0,
            morph_type: 0,
            offsets: vec![offset],
        }
    }

    #[test]
    fn validate_morph_indices_accepts_valid_and_minus_one_refs() {
        let morphs = vec![
            w128_morph_with(MmdMorphOffset::Group {
                morph_index: 4,
                weight: 1.0,
            }),
            w128_morph_with(MmdMorphOffset::Vertex {
                vertex_index: 2,
                offset: [0.0, 0.0, 0.0],
            }),
            w128_morph_with(MmdMorphOffset::Uv {
                vertex_index: 0,
                offset: [0.0, 0.0, 0.0, 0.0],
            }),
            w128_morph_with(MmdMorphOffset::AdditionalUv {
                uv_index: 1,
                vertex_index: 1,
                offset: [0.0, 0.0, 0.0, 0.0],
            }),
            w128_morph_with(MmdMorphOffset::Bone {
                bone_index: 0,
                position: [0.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            }),
        ];
        validate_morph_indices(&morphs, 3, 1, 0).expect("in-range refs");
        let morphs = vec![
            w128_morph_with(MmdMorphOffset::Bone {
                bone_index: -1,
                position: [0.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            }),
            w128_morph_with(MmdMorphOffset::Material {
                material_index: -1,
                mode: 0,
                diffuse: [0.0; 4],
                specular: [0.0; 3],
                shininess: 0.0,
                ambient: [0.0; 3],
                edge_color: [0.0; 4],
                edge_size: 0.0,
                texture_color: [0.0; 4],
                sphere_texture_color: [0.0; 4],
                toon_color: [0.0; 4],
            }),
        ];
        validate_morph_indices(&morphs, 0, 0, 0).expect("-1 sentinels with empty sections");
        validate_morph_indices(&[], 0, 0, 0).expect("no morphs");
    }

    #[test]
    fn validate_morph_indices_rejects_out_of_range_refs() {
        let group_neg = [w128_morph_with(MmdMorphOffset::Group {
            morph_index: -1,
            weight: 1.0,
        })];
        w128_assert_invalid(
            validate_morph_indices(&group_neg, 0, 0, 0),
            "group morph references out-of-range morph",
        );
        let group_far = [w128_morph_with(MmdMorphOffset::Group {
            morph_index: 1,
            weight: 1.0,
        })];
        w128_assert_invalid(
            validate_morph_indices(&group_far, 0, 0, 0),
            "group morph references out-of-range morph",
        );
        let vertex = [w128_morph_with(MmdMorphOffset::Vertex {
            vertex_index: 3,
            offset: [0.0; 3],
        })];
        w128_assert_invalid(
            validate_morph_indices(&vertex, 3, 0, 0),
            "morph references out-of-range vertex",
        );
        let uv = [w128_morph_with(MmdMorphOffset::Uv {
            vertex_index: 3,
            offset: [0.0; 4],
        })];
        w128_assert_invalid(
            validate_morph_indices(&uv, 3, 0, 0),
            "morph references out-of-range vertex",
        );
        let add_uv = [w128_morph_with(MmdMorphOffset::AdditionalUv {
            uv_index: 2,
            vertex_index: 99,
            offset: [0.0; 4],
        })];
        w128_assert_invalid(
            validate_morph_indices(&add_uv, 3, 0, 0),
            "morph references out-of-range vertex",
        );
        for bone_index in [1i32, -2] {
            let bone = [w128_morph_with(MmdMorphOffset::Bone {
                bone_index,
                position: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
            })];
            w128_assert_invalid(
                validate_morph_indices(&bone, 0, 1, 0),
                "morph references out-of-range bone",
            );
        }
        for material_index in [1i32, -2] {
            let material = [w128_morph_with(MmdMorphOffset::Material {
                material_index,
                mode: 0,
                diffuse: [0.0; 4],
                specular: [0.0; 3],
                shininess: 0.0,
                ambient: [0.0; 3],
                edge_color: [0.0; 4],
                edge_size: 0.0,
                texture_color: [0.0; 4],
                sphere_texture_color: [0.0; 4],
                toon_color: [0.0; 4],
            })];
            w128_assert_invalid(
                validate_morph_indices(&material, 0, 0, 1),
                "morph references out-of-range material",
            );
        }
    }

    fn w128_bone_prefix(buf: &mut Vec<u8>, flags: u16) {
        w128_put_str(buf, "bone");
        w128_put_str(buf, "global");
        w128_put_floats(buf, &[1.0, 2.0, 3.0]);
        buf.push(0xFF);
        buf.extend_from_slice(&3i32.to_le_bytes());
        buf.extend_from_slice(&flags.to_le_bytes());
    }

    #[test]
    fn parse_bone_decodes_tail_grant_axes_external_parent_and_ik_links() {
        use crate::model::bone_flags as bf;
        let flags = bf::TAIL_INDEX
            | bf::IK
            | bf::GRANT_LOCAL
            | bf::GRANT_ROTATION
            | bf::GRANT_TRANSLATION
            | bf::FIXED_AXIS
            | bf::LOCAL_AXES
            | bf::EXTERNAL_PARENT;
        let mut bytes = Vec::new();
        w128_bone_prefix(&mut bytes, flags);
        bytes.push(2);
        bytes.push(1);
        w128_put_f32(&mut bytes, 0.5);
        w128_put_floats(&mut bytes, &[1.0, 0.0, 0.0]);
        w128_put_floats(&mut bytes, &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        bytes.extend_from_slice(&42i32.to_le_bytes());
        bytes.push(3);
        bytes.extend_from_slice(&7u32.to_le_bytes());
        w128_put_f32(&mut bytes, 0.25);
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.push(0);
        bytes.push(0);
        bytes.push(1);
        bytes.push(1);
        w128_put_floats(&mut bytes, &[-0.5, -0.5, -0.5, 0.5, 0.5, 0.5]);
        let mut cur = Cursor::new(&bytes);
        let bone = parse_bone(&mut cur, PmxEncoding::Utf8, 1).expect("fully flagged bone");
        assert_eq!(bone.name, "bone");
        assert_eq!(bone.position, [1.0, 2.0, 3.0]);
        assert_eq!(bone.parent_index, -1);
        assert_eq!(bone.layer, 3);
        assert_eq!(bone.flags, flags);
        assert_eq!(bone.tail, BoneTail::Bone(2));
        assert_eq!(
            bone.grant,
            Some(BoneGrant {
                parent_index: 1,
                ratio: 0.5,
                local: true,
                rotation: true,
                translation: true,
            })
        );
        assert_eq!(bone.fixed_axis, Some([1.0, 0.0, 0.0]));
        assert_eq!(bone.local_axes, Some(([1.0, 0.0, 0.0], [0.0, 1.0, 0.0])));
        assert_eq!(bone.external_parent_key, Some(42));
        assert_eq!(
            bone.ik,
            Some(BoneIk {
                effector_index: 3,
                iteration: 7,
                max_angle: 0.25,
                links: vec![
                    BoneIkLink {
                        index: 0,
                        angle_limit: None,
                    },
                    BoneIkLink {
                        index: 1,
                        angle_limit: Some(([-0.5, -0.5, -0.5], [0.5, 0.5, 0.5])),
                    },
                ],
            })
        );
    }

    #[test]
    fn parse_bone_rejects_bad_ik_link_flag_and_excess_link_count() {
        use crate::model::bone_flags as bf;
        let mut bytes = Vec::new();
        w128_bone_prefix(&mut bytes, bf::IK);
        w128_put_floats(&mut bytes, &[0.0, 1.0, 0.0]);
        bytes.push(0);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        w128_put_f32(&mut bytes, 0.5);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.push(0);
        bytes.push(2);
        let mut cur = Cursor::new(&bytes);
        w128_assert_invalid(
            parse_bone(&mut cur, PmxEncoding::Utf8, 1),
            "IK link angle-limit flag must be 0 or 1",
        );

        let mut bytes = Vec::new();
        w128_bone_prefix(&mut bytes, bf::IK);
        w128_put_floats(&mut bytes, &[0.0, 1.0, 0.0]);
        bytes.push(0);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        w128_put_f32(&mut bytes, 0.5);
        bytes.extend_from_slice(&(MAX_IK_LINKS as u32 + 1).to_le_bytes());
        let mut cur = Cursor::new(&bytes);
        w128_assert_invalid(
            parse_bone(&mut cur, PmxEncoding::Utf8, 1),
            "section count exceeds limit",
        );
    }

    #[test]
    fn parse_ignores_header_size_byte_and_trailing_bytes() {
        for header_size in [0u8, 255] {
            let mut buf = w128_minimal();
            buf[8] = header_size;
            let model = parse(&buf).expect("header_size byte is ignored");
            assert_eq!(model.name, "");
            assert!(model.morphs.is_empty());
        }
        let mut buf = w128_minimal();
        buf.extend_from_slice(&[0xAB; 7]);
        let model = parse(&buf).expect("bytes after morphs are ignored");
        assert_eq!(model.version, 2.0);
        assert!(model.vertices.is_empty());
    }
}
