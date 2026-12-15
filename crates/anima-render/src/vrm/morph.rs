// SPDX-License-Identifier: MIT

//! Morph-target computation on top of a parsed [`super::VrmDocument`].
//!
//! Produces the *expression-bound* morph set: only morph targets referenced by
//! blendshape/expression presets and lip-sync vowels are kept, so the Slint
//! Quick 3D geometry stays under morph-count limits. Each [`MorphTarget`]
//! exposes interpolated position/normal deltas used by the expression engine
//! and consumed by [`super::geometry`] when emitting `TargetAttribute` data.

use super::VrmDocument;

/// One expression-bound morph target for a mesh primitive.
#[derive(Debug, Clone)]
pub struct MorphTarget {
    /// Mesh index.
    pub mesh: u32,
    /// Primitive index within the mesh.
    pub primitive: usize,
    /// Target index within the primitive (glTF `weights` slot).
    pub target: usize,
    /// Expression/preset name bound to this target (`happy`, `aa`, …).
    pub preset: String,
    /// Position deltas (2–3 per vertex; stored pre-interpolation).
    pub position_deltas: Vec<[f32; 3]>,
    /// Normal deltas (same length as `position_deltas`).
    pub normal_deltas: Vec<[f32; 3]>,
    /// Current weight `[0,1]` (mutated by the expression engine).
    pub weight: f32,
}

/// Collect all expression-bound morph targets from the document.
///
/// Both VRM versions are handled:
/// - 0.x: `blendShapeMaster.blendShapeGroups[].binds{mesh,index,index0}`.
/// - 1.0: `expressions.preset/custom[].morphTargetBinds{node,index}` —
///   resolved from node → mesh via `doc.nodes`.
pub fn collect_morph_targets(doc: &VrmDocument) -> Vec<MorphTarget> {
    let mut out = Vec::new();

    // VRM 0.x blendshape binds.
    if let Some(v0) = &doc.extensions.vrm0 {
        for group in &v0.blend_shape_master.blend_shape_groups {
            for bind in &group.binds {
                read_targets(doc, bind.mesh, bind.index as usize, &group.name, &mut out);
            }
        }
    }

    // VRM 1.0 expression morph binds (node → mesh).
    if let Some(v1) = &doc.extensions.vrm1 {
        let expressions = &v1.expressions;
        for (name, expression) in expressions.preset.iter().chain(&expressions.custom) {
            for bind in &expression.morph_target_binds {
                if let Some(mesh) = node_to_mesh(doc, bind.node) {
                    read_targets(doc, mesh, bind.index as usize, name, &mut out);
                }
            }
        }
    }

    // De-duplicate by (mesh, primitive, target, preset): VRM1 can bind the same target
    // twice via preset+custom aliasing; keep first.
    let mut seen = std::collections::HashSet::new();
    out.retain(|m| seen.insert((m.mesh, m.primitive, m.target, m.preset.clone())));
    out
}

/// Names of lip-sync vowel presets carried by this document
/// (subset of `aa/ih/ou/ee/oh` actually bound).
pub fn lip_sync_presets(targets: &[MorphTarget]) -> Vec<&str> {
    let mut v: Vec<&str> = targets
        .iter()
        .map(|t| t.preset.as_str())
        .filter(|p| ["aa", "ih", "ou", "ee", "oh"].contains(p))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Resolve a node index to its mesh index (VRM 1.0 morph binds use nodes).
fn node_to_mesh(doc: &VrmDocument, node: u32) -> Option<u32> {
    doc.gltf
        .nodes()
        .nth(node as usize)?
        .mesh()
        .map(|m| m.index() as u32)
}

/// A mesh bind addresses the same target slot on each of its primitives.
fn read_targets(
    doc: &VrmDocument,
    mesh_idx: u32,
    target_idx: usize,
    preset: &str,
    out: &mut Vec<MorphTarget>,
) {
    let Some(mesh) = doc.gltf.meshes().nth(mesh_idx as usize) else {
        return;
    };
    for (primitive, prim) in mesh.primitives().enumerate() {
        let reader = prim.reader(|_| Some(doc.blob.as_slice()));
        let Some((positions, normals, _)) = reader.read_morph_targets().nth(target_idx) else {
            continue;
        };
        let count = match (&positions, &normals) {
            (Some(p), _) => p.len(),
            (_, Some(n)) => n.len(),
            _ => continue,
        };
        out.push(MorphTarget {
            mesh: mesh_idx,
            primitive,
            target: target_idx,
            preset: preset.to_owned(),
            position_deltas: positions.map_or_else(|| vec![[0.0; 3]; count], Iterator::collect),
            normal_deltas: normals.map_or_else(|| vec![[0.0; 3]; count], Iterator::collect),
            weight: 0.0,
        });
    }
}

/// Decode a `VEC3` f32 accessor from the document blob.
#[allow(dead_code)]
fn read_vec3_accessor(
    doc: &VrmDocument,
    accessor: gltf::accessor::Accessor<'_>,
) -> anyhow::Result<Vec<[f32; 3]>> {
    let view = accessor
        .view()
        .ok_or_else(|| anyhow::anyhow!("accessor has no view"))?;
    let data = &doc.blob[view.offset()..];
    let mut out = Vec::with_capacity(accessor.count());
    for chunk in data.as_chunks::<12>().0 {
        out.push([
            f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
            f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            f32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]),
        ]);
    }
    out.truncate(accessor.count());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_doc_has_no_targets() {
        // gltf::Document default has no meshes/extensions.
        let doc = VrmDocument {
            gltf: gltf::Document::from_json_without_validation(gltf::json::Root::default()),
            blob: vec![],
            extensions: super::super::doc::VrmExtensions::default(),
        };
        assert!(collect_morph_targets(&doc).is_empty());
    }

    #[test]
    fn competing_names_resolve_per_primitive() {
        // Two primitives share target slots [blink=0, smile=1]; binds are listed
        // in reversed (smile first) order and must still resolve by index.
        let blob: Vec<f32> = vec![
            0.0, 0.0, 0.0, // prim0 POSITION
            1.0, 1.0, 1.0, // prim0 blink delta (target 0)
            2.0, 2.0, 2.0, // prim0 smile delta (target 1)
            9.0, 9.0, 9.0, // prim1 POSITION
            3.0, 3.0, 3.0, // prim1 blink delta (target 0)
            4.0, 4.0, 4.0, // prim1 smile delta (target 1)
        ];
        let blob: Vec<u8> = blob.iter().flat_map(|v| v.to_le_bytes()).collect();
        let acc = |off: u32| {
            serde_json::json!({
                "bufferView": off / 12, "componentType": 5126, "count": 1, "type": "VEC3"
            })
        };
        let root: gltf::json::Root = serde_json::from_value(serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": blob.len()}],
            "bufferViews": (0..6).map(|i| serde_json::json!({"buffer": 0, "byteOffset": i * 12, "byteLength": 12})).collect::<Vec<_>>(),
            "accessors": (0..6).map(|i| acc(i * 12)).collect::<Vec<_>>(),
            "meshes": [{"primitives": [
                {"attributes": {"POSITION": 0}, "targets": [{"POSITION": 1}, {"POSITION": 2}]},
                {"attributes": {"POSITION": 3}, "targets": [{"POSITION": 4}, {"POSITION": 5}]},
            ]}],
            "nodes": [{"mesh": 0}],
        }))
        .unwrap();
        let ext = |name: &str, index: i32| super::super::doc::BlendShapeGroup {
            name: name.into(),
            is_preset: true,
            binds: vec![super::super::doc::BlendShapeBind {
                mesh: 0,
                index,
                index0: 0,
            }],
        };
        let doc = VrmDocument {
            gltf: gltf::Document::from_json_without_validation(root),
            blob,
            extensions: super::super::doc::VrmExtensions {
                vrm0: Some(super::super::doc::Vrm0 {
                    blend_shape_master: super::super::doc::BlendShapeMaster {
                        blend_shape_groups: vec![ext("smile", 1), ext("blink", 0)],
                    },
                    ..Default::default()
                }),
                ..Default::default()
            },
        };
        let targets = collect_morph_targets(&doc);
        let pick = |preset: &str| -> Vec<(usize, usize, f32)> {
            targets
                .iter()
                .filter(|t| t.preset == preset)
                .map(|t| (t.primitive, t.target, t.position_deltas[0][0]))
                .collect()
        };
        assert_eq!(pick("smile"), vec![(0, 1, 2.0), (1, 1, 4.0)]);
        assert_eq!(pick("blink"), vec![(0, 0, 1.0), (1, 0, 3.0)]);
    }
}
