// SPDX-License-Identifier: MIT

//! Geometry buffer emission for [`super::VrmDocument`].
//!
//! Emits per-primitive interleaved vertices (POSITION/NORMAL/TEXCOORD_0/
//! JOINTS_0/WEIGHTS_0 + u32 index) plus morph-target deltas as flat byte
//! vectors. The Rust-side [`PrimitiveGeometry`] decouples the `gltf` blob
//! layout from the runtime consumer: `super::engine::Engine` builds it
//! at load, and the native backend (via [`crate::contract::ffi`]) uploads
//! the resulting buffers to the platform renderer.

use super::morph::MorphTarget;
use super::VrmDocument;
use gltf::accessor::DataType;

/// One mesh primitive's buffers, ready for upload to the native renderer backend.
#[derive(Debug, Clone)]
pub struct PrimitiveGeometry {
    /// Mesh index.
    pub mesh: u32,
    /// Primitive index within the mesh.
    pub primitive: usize,
    /// Material index (if any).
    pub material: Option<u32>,
    /// Vertex count.
    pub vertex_count: usize,
    /// Interleaved vertex floats:
    /// pos(3) + norm(3) + uv(2) + joints(4) + weights(4) = 16 floats/vertex.
    pub vertices: Vec<f32>,
    /// u32 index list.
    pub indices: Vec<u32>,
    /// Morph targets for this primitive (subset of `morph::MorphTarget`,
    /// resolved to interpolation slots `0..N`).
    pub morphs: Vec<MorphSlot>,
}

/// One morph slot on a primitive.
#[derive(Debug, Clone)]
pub struct MorphSlot {
    /// Expression/preset name.
    pub preset: String,
    /// Position deltas, length = vertex count.
    pub position_deltas: Vec<[f32; 3]>,
    /// Normal deltas, length = vertex count.
    pub normal_deltas: Vec<[f32; 3]>,
}

/// Build all primitive geometries for the document.
///
/// `targets` is the expression-bound morph set ([`super::morph::collect_morph_targets`]);
/// each is attached to its (mesh, primitive) geometry as a morph slot.
pub fn build_document_geometry(
    doc: &VrmDocument,
    targets: &[MorphTarget],
) -> anyhow::Result<Vec<PrimitiveGeometry>> {
    let mut out = Vec::new();
    for mesh in doc.gltf.meshes() {
        for (pidx, prim) in mesh.primitives().enumerate() {
            let mut geom = build_primitive(doc, mesh.index() as u32, pidx, &prim)?;
            for t in targets
                .iter()
                .filter(|t| t.mesh == geom.mesh && t.primitive == pidx)
            {
                geom.morphs.push(MorphSlot {
                    preset: t.preset.clone(),
                    position_deltas: t.position_deltas.clone(),
                    normal_deltas: t.normal_deltas.clone(),
                });
            }
            out.push(geom);
        }
    }
    Ok(out)
}

/// Build one primitive.
fn build_primitive(
    doc: &VrmDocument,
    mesh: u32,
    pidx: usize,
    prim: &gltf::Primitive<'_>,
) -> anyhow::Result<PrimitiveGeometry> {
    // gltf `Reader` needs a closure Buffer -> Option<&[u8]>; our blob is a
    // single concatenated buffer (see VrmDocument::load).
    let reader = prim.reader(|_b| Some(doc.blob.as_slice()));
    let positions: Vec<[f32; 3]> = match reader.read_positions() {
        Some(p) => p.collect::<Vec<[f32; 3]>>(),
        None => return Ok(empty_geom(doc, mesh, pidx, prim)),
    };
    let vertex_count = positions.len();
    let normals = match reader.read_normals() {
        Some(n) => n.collect::<Vec<[f32; 3]>>(),
        None => vec![[0.0, 0.0, 1.0]; vertex_count],
    };
    let uvs = match reader.read_tex_coords(0) {
        Some(uv) => uv.into_f32().collect::<Vec<[f32; 2]>>(),
        None => vec![[0.0, 0.0]; vertex_count],
    };
    let (joints, weights) = read_skin_channels(doc, prim, vertex_count);
    let indices = read_indices(doc, prim, vertex_count)?;

    let mut vertices = Vec::with_capacity(vertex_count * 16);
    for i in 0..vertex_count {
        let p = positions.get(i).copied().unwrap_or([0.0; 3]);
        let n = normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]);
        let u = uvs.get(i).copied().unwrap_or([0.0, 0.0]);
        let j = joints.get(i).copied().unwrap_or([0, 0, 0, 0]);
        let w = weights.get(i).copied().unwrap_or([1.0, 0.0, 0.0, 0.0]);
        vertices.extend_from_slice(&[p[0], p[1], p[2], n[0], n[1], n[2], u[0], u[1]]);
        // JOINTS_0 is expected as 4× u32 on the renderer side; store bit-patterns.
        vertices.extend_from_slice(&[j[0] as f32, j[1] as f32, j[2] as f32, j[3] as f32]);
        vertices.extend_from_slice(&w);
    }

    Ok(PrimitiveGeometry {
        mesh,
        primitive: pidx,
        material: prim.material().index().map(|i| i as u32),
        vertex_count,
        vertices,
        indices,
        morphs: vec![],
    })
}

fn empty_geom(
    doc: &VrmDocument,
    mesh: u32,
    pidx: usize,
    prim: &gltf::Primitive<'_>,
) -> PrimitiveGeometry {
    let _ = doc;
    PrimitiveGeometry {
        mesh,
        primitive: pidx,
        material: prim.material().index().map(|i| i as u32),
        vertex_count: 0,
        vertices: vec![],
        indices: vec![],
        morphs: vec![],
    }
}

/// Read JOINTS_0/WEIGHTS_0 (defaults: joint 0, weight 1).
fn read_skin_channels(
    doc: &VrmDocument,
    prim: &gltf::Primitive<'_>,
    count: usize,
) -> (Vec<[u32; 4]>, Vec<[f32; 4]>) {
    let joints = prim
        .get(&gltf::mesh::Semantic::Joints(0))
        .and_then(|acc| read_joints(doc, acc, count))
        .unwrap_or_else(|| vec![[0, 0, 0, 0]; count]);
    let weights = prim
        .get(&gltf::mesh::Semantic::Weights(0))
        .and_then(|acc| read_weights(doc, acc, count))
        .unwrap_or_else(|| vec![[1.0, 0.0, 0.0, 0.0]; count]);
    (joints, weights)
}

/// Read a JOINTS accessor (u8/u16/u32 per component).
fn read_joints(doc: &VrmDocument, acc: gltf::Accessor<'_>, count: usize) -> Option<Vec<[u32; 4]>> {
    let view = acc.view()?;
    let data = &doc.blob[view.offset()..];
    let mut out = Vec::with_capacity(count);
    let comp_size: usize = match acc.data_type() {
        DataType::U8 => 1,
        DataType::U16 => 2,
        DataType::U32 => 4,
        _ => return None,
    };
    let stride = 4 * comp_size;
    for chunk in data.chunks_exact(stride) {
        let mut j = [0u32; 4];
        for (i, c) in chunk.chunks_exact(comp_size).enumerate() {
            j[i] = match comp_size {
                1 => c[0] as u32,
                2 => u16::from_le_bytes([c[0], c[1]]) as u32,
                _ => u32::from_le_bytes([c[0], c[1], c[2], c[3]]),
            };
        }
        out.push(j);
    }
    out.truncate(count);
    Some(out)
}

/// Read a WEIGHTS accessor (u8/u16/f32 per component, normalized to f32).
fn read_weights(doc: &VrmDocument, acc: gltf::Accessor<'_>, count: usize) -> Option<Vec<[f32; 4]>> {
    let view = acc.view()?;
    let data = &doc.blob[view.offset()..];
    let mut out = Vec::with_capacity(count);
    let comp_size: usize = match acc.data_type() {
        DataType::U8 => 1,
        DataType::U16 => 2,
        DataType::F32 => 4,
        _ => return None,
    };
    let stride = 4 * comp_size;
    for chunk in data.chunks_exact(stride) {
        let mut w = [0f32; 4];
        for (i, c) in chunk.chunks_exact(comp_size).enumerate() {
            w[i] = match comp_size {
                1 => c[0] as f32 / 255.0,
                2 => u16::from_le_bytes([c[0], c[1]]) as f32 / 65535.0,
                _ => f32::from_le_bytes([c[0], c[1], c[2], c[3]]),
            };
        }
        out.push(w);
    }
    out.truncate(count);
    Some(out)
}

/// Read triangle indices (u8/u16/u32).
fn read_indices(
    doc: &VrmDocument,
    prim: &gltf::Primitive<'_>,
    vertex_count: usize,
) -> anyhow::Result<Vec<u32>> {
    let Some(acc) = prim.indices() else {
        return Ok((0..vertex_count as u32).collect());
    };
    let Some(view) = acc.view() else {
        return Ok((0..vertex_count as u32).collect());
    };
    let data = &doc.blob[view.offset()..];
    let mut out = Vec::with_capacity(acc.count());
    match acc.data_type() {
        DataType::U8 => {
            for i in 0..acc.count() {
                let Some((c, _)) = data[i..].split_first() else {
                    break;
                };
                out.push(*c as u32);
            }
        }
        DataType::U16 => {
            for chunk in data.as_chunks::<2>().0 {
                out.push(u16::from_le_bytes([chunk[0], chunk[1]]) as u32);
            }
        }
        DataType::U32 => {
            for chunk in data.as_chunks::<4>().0 {
                out.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
            }
        }
        _ => anyhow::bail!("unsupported index type"),
    }
    out.truncate(acc.count());
    Ok(out)
}

#[cfg(test)]
mod tdd_w136_tests {
    use super::*;
    use std::path::PathBuf;

    fn load_doc(json: serde_json::Value, bin: Vec<u8>, tag: &str) -> VrmDocument {
        let glb = gltf::binary::Glb {
            header: gltf::binary::Header {
                magic: *b"glTF",
                version: 2,
                length: 0,
            },
            json: serde_json::to_vec(&json).unwrap().into(),
            bin: if bin.is_empty() {
                None
            } else {
                Some(bin.into())
            },
        };
        let path =
            std::env::temp_dir().join(format!("tdd_w136_{}_{}.vrm", tag, std::process::id()));
        std::fs::write(&path, glb.to_vec().unwrap()).unwrap();
        let doc = VrmDocument::load(PathBuf::from(&path)).expect("fixture glb must load");
        let _ = std::fs::remove_file(&path);
        doc
    }

    fn f32s(vals: &[f32]) -> Vec<u8> {
        let mut v = Vec::new();
        for x in vals {
            v.extend_from_slice(&x.to_le_bytes());
        }
        v
    }

    #[test]
    fn empty_document_yields_no_geometry() {
        let doc = load_doc(
            serde_json::json!({ "asset": { "version": "2.0" } }),
            vec![],
            "empty",
        );
        let out = build_document_geometry(&doc, &[]).unwrap();
        assert_eq!(out.len(), 0);
    }

    #[test]
    fn positions_only_falls_back_for_normals_uvs_skin_and_indices() {
        // 2 vertices, nothing else.
        let bin = f32s(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3", "min": [1.0, 2.0, 3.0], "max": [4.0, 5.0, 6.0]}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}]
        });
        let doc = load_doc(json, bin, "posonly");
        let out = build_document_geometry(&doc, &[]).unwrap();
        assert_eq!(out.len(), 1);
        let g = &out[0];
        assert_eq!(
            (g.mesh, g.primitive, g.material, g.vertex_count),
            (0, 0, None, 2)
        );
        assert_eq!(g.indices, vec![0, 1]);
        assert_eq!(g.vertices.len(), 32);
        // v0: pos, default normal [0,0,1], uv [0,0], joints [0;4], weights [1,0,0,0]
        assert_eq!(
            &g.vertices[0..16],
            &[1.0, 2.0, 3.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(
            &g.vertices[16..32],
            &[4.0, 5.0, 6.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]
        );
        assert!(g.morphs.is_empty());
    }

    #[test]
    fn primitive_without_positions_is_rejected_by_gltf_validation() {
        let file = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
        let load = |json: &serde_json::Value, bin: Option<&[u8]>| {
            let glb = gltf::binary::Glb {
                header: gltf::binary::Header {
                    magic: *b"glTF",
                    version: 2,
                    length: 0,
                },
                json: serde_json::to_vec(json).unwrap().into(),
                bin: bin.map(Into::into),
            };
            std::fs::write(file.path(), glb.to_vec().unwrap()).unwrap();
            VrmDocument::load(file.path())
        };
        let assert_missing = |err: anyhow::Error, index: usize| {
            let Some(gltf::Error::Validation(errors)) = err.downcast_ref::<gltf::Error>() else {
                panic!("expected glTF validation failure, got: {err}");
            };
            let path = gltf::json::Path::new()
                .field("meshes")
                .index(0)
                .field("primitives")
                .index(index)
                .field("attributes")
                .key("POSITION");
            assert_eq!(
                errors.as_slice(),
                &[(path, gltf::json::validation::Error::Missing)]
            );
        };

        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "materials": [{}],
            "meshes": [{"primitives": [{"material": 0, "attributes": {}}]}]
        });
        assert_missing(load(&json, None).unwrap_err(), 0);

        let bin = f32s(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let mut mesh = serde_json::json!({
            "asset": {"version": "2.0"},
            "materials": [{}],
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3,
                           "type": "VEC3", "min": [0,0,0], "max": [1,1,0]}],
            "meshes": [{"primitives": [
                {"material": 0, "attributes": {"POSITION": 0}},
                {"material": 0, "attributes": {"POSITION": 0}}
            ]}]
        });
        let control = load(&mesh, Some(&bin)).expect("both primitives have positions");
        let primitives = control.gltf.meshes().next().unwrap().primitives();
        assert_eq!(primitives.len(), 2);
        for primitive in primitives {
            assert_eq!(
                primitive.get(&gltf::Semantic::Positions).unwrap().index(),
                0
            );
        }

        for index in 0..2 {
            mesh["meshes"][0]["primitives"][index]["attributes"] = serde_json::json!({});
            let err = load(&mesh, Some(&bin))
                .expect_err("primitive without POSITION must fail glTF validation");
            assert_missing(err, index);
            mesh["meshes"][0]["primitives"][index]["attributes"]["POSITION"] = 0.into();
        }
    }

    #[test]
    fn read_indices_unsupported_type_bails() {
        // Positions present (so build reaches read_indices); indices accessor is f32 SCALAR.
        let mut bin = f32s(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        bin.extend_from_slice(&f32s(&[0.0, 1.0, 2.0]));
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteLength": 36},
                {"buffer": 0, "byteOffset": 36, "byteLength": 12}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]},
                {"bufferView": 1, "componentType": 5126, "count": 3, "type": "SCALAR"}
            ],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}]
        });
        let doc = load_doc(json, bin, "badidx");
        let err = build_document_geometry(&doc, &[]).expect_err("f32 indices must bail");
        assert!(
            err.to_string().contains("unsupported index type"),
            "got: {err}"
        );
    }

    #[test]
    fn skin_channels_decode_u8_joints_weights_and_u16_indices() {
        let mut bin = f32s(&[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
        bin.extend_from_slice(&[1u8, 2, 3, 4, 5, 6, 7, 8]); // JOINTS_0 u8 x2 VEC4
        bin.extend_from_slice(&[255u8, 0, 128, 0, 0, 255, 0, 0]); // WEIGHTS_0 u8 x2 VEC4
        let mut idx = Vec::new();
        for v in [0u16, 1, 0] {
            idx.extend_from_slice(&v.to_le_bytes());
        }
        let joints_off = 24usize;
        let weights_off = joints_off + 8;
        let idx_off = weights_off + 8;
        bin.extend_from_slice(&idx);
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteLength": 24},
                {"buffer": 0, "byteOffset": joints_off, "byteLength": 8},
                {"buffer": 0, "byteOffset": weights_off, "byteLength": 8},
                {"buffer": 0, "byteOffset": idx_off, "byteLength": 6}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3", "min": [0,0,0], "max": [1,1,1]},
                {"bufferView": 1, "componentType": 5121, "count": 2, "type": "VEC4"},
                {"bufferView": 2, "componentType": 5121, "count": 2, "type": "VEC4"},
                {"bufferView": 3, "componentType": 5123, "count": 3, "type": "SCALAR"}
            ],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2}, "indices": 3}]}]
        });
        let doc = load_doc(json, bin, "skin8");
        let out = build_document_geometry(&doc, &[]).unwrap();
        let g = &out[0];
        assert_eq!(g.indices, vec![0, 1, 0]);
        assert_eq!(
            &g.vertices[8..16],
            &[1.0, 2.0, 3.0, 4.0, 1.0, 0.0, 128.0f32 / 255.0, 0.0]
        );
        assert_eq!(
            &g.vertices[24..32],
            &[5.0, 6.0, 7.0, 8.0, 0.0, 1.0, 0.0, 0.0]
        );
    }

    #[test]
    fn skin_channels_decode_u16_joints_and_f32_weights() {
        let mut bin = f32s(&[0.0, 0.0, 0.0]);
        let mut joints = Vec::new();
        for v in [300u16, 0, 7, 65535] {
            joints.extend_from_slice(&v.to_le_bytes());
        }
        let weights_off = 12 + joints.len();
        bin.extend_from_slice(&joints);
        bin.extend_from_slice(&f32s(&[0.25, 0.5, 0.125, 0.0]));
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteLength": 12},
                {"buffer": 0, "byteOffset": 12, "byteLength": 8},
                {"buffer": 0, "byteOffset": weights_off, "byteLength": 16}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 1, "type": "VEC3", "min": [0,0,0], "max": [0,0,0]},
                {"bufferView": 1, "componentType": 5123, "count": 1, "type": "VEC4"},
                {"bufferView": 2, "componentType": 5126, "count": 1, "type": "VEC4"}
            ],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2}}]}]
        });
        let doc = load_doc(json, bin, "skin16");
        let out = build_document_geometry(&doc, &[]).unwrap();
        let g = &out[0];
        assert_eq!(g.vertex_count, 1);
        assert_eq!(g.indices, vec![0]);
        assert_eq!(
            &g.vertices[8..16],
            &[300.0, 0.0, 7.0, 65535.0, 0.25, 0.5, 0.125, 0.0]
        );
    }
}
