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

/// Resolve a node index to its mesh index (VRM 1.0 morph binds use nodes).
fn node_to_mesh(doc: &VrmDocument, node: u32) -> Option<u32> {
    doc.gltf
        .nodes()
        .nth(node as usize)?
        .mesh()
        .map(|m| m.index() as u32)
}

/// A mesh bind addresses the same target slot on each of its primitives.
///
/// Enforces the [`MorphTarget`] invariant that `position_deltas` and
/// `normal_deltas` always have identical lengths: targets where both
/// attributes are present with disagreeing counts are skipped cleanly.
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
        let (position_deltas, normal_deltas) = match (positions, normals) {
            (Some(p), Some(n)) => {
                if p.len() != n.len() {
                    continue;
                }
                let p: Vec<[f32; 3]> = p.collect();
                let n: Vec<[f32; 3]> = n.collect();
                if p.len() != n.len() {
                    continue;
                }
                (p, n)
            }
            (Some(p), None) => {
                let p: Vec<[f32; 3]> = p.collect();
                let n = vec![[0.0; 3]; p.len()];
                (p, n)
            }
            (None, Some(n)) => {
                let n: Vec<[f32; 3]> = n.collect();
                let p = vec![[0.0; 3]; n.len()];
                (p, n)
            }
            (None, None) => continue,
        };
        out.push(MorphTarget {
            mesh: mesh_idx,
            primitive,
            target: target_idx,
            preset: preset.to_owned(),
            position_deltas,
            normal_deltas,
            weight: 0.0,
        });
    }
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

#[cfg(test)]
mod tdd_w141_tests {
    use super::super::doc::{
        BlendShapeBind, BlendShapeGroup, BlendShapeMaster, ExprPreset1, Expressions1, MorphBind1,
        Vrm0, Vrm1, VrmExtensions,
    };
    use super::*;

    fn doc_from(
        primitives: serde_json::Value,
        nodes: serde_json::Value,
        floats: &[f32],
        extensions: VrmExtensions,
    ) -> VrmDocument {
        let blob: Vec<u8> = floats.iter().flat_map(|v| v.to_le_bytes()).collect();
        let n_acc = floats.len() / 3;
        let acc = |i: usize| {
            serde_json::json!({
                "bufferView": i, "componentType": 5126, "count": 1, "type": "VEC3"
            })
        };
        let root: gltf::json::Root = serde_json::from_value(serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": blob.len()}],
            "bufferViews": (0..n_acc.max(1)).map(|i| serde_json::json!({"buffer": 0, "byteOffset": i * 12, "byteLength": 12})).collect::<Vec<_>>(),
            "accessors": (0..n_acc).map(acc).collect::<Vec<_>>(),
            "meshes": [{"primitives": primitives}],
            "nodes": nodes,
        }))
        .unwrap();
        VrmDocument {
            gltf: gltf::Document::from_json_without_validation(root),
            blob,
            extensions,
        }
    }

    fn expr1(binds: Vec<MorphBind1>) -> ExprPreset1 {
        ExprPreset1 {
            morph_target_binds: binds,
            texture_binds: vec![],
            is_binary: false,
        }
    }

    #[test]
    fn node_to_mesh_resolves_mesh_index_and_rejects_meshless_or_missing_nodes() {
        let doc = doc_from(
            serde_json::json!([{"attributes": {"POSITION": 0}}]),
            serde_json::json!([{"mesh": 0}, {}, {"mesh": 0}]),
            &[0.0, 0.0, 0.0],
            VrmExtensions::default(),
        );
        assert_eq!(node_to_mesh(&doc, 0), Some(0));
        assert_eq!(node_to_mesh(&doc, 1), None);
        assert_eq!(node_to_mesh(&doc, 2), Some(0));
        assert_eq!(node_to_mesh(&doc, 99), None);
    }

    #[test]
    fn vrm1_preset_and_custom_binds_resolve_via_node_with_pos_and_normals() {
        let mut expressions = Expressions1::default();
        expressions.preset.insert(
            "happy".into(),
            expr1(vec![MorphBind1 { node: 0, index: 0 }]),
        );
        expressions
            .custom
            .insert("aa".into(), expr1(vec![MorphBind1 { node: 0, index: 1 }]));
        let doc = doc_from(
            serde_json::json!([{
                "attributes": {"POSITION": 0},
                "targets": [{"POSITION": 1, "NORMAL": 2}, {"POSITION": 3, "NORMAL": 4}],
            }]),
            serde_json::json!([{"mesh": 0}]),
            &[
                0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0, 0.0,
            ],
            VrmExtensions {
                vrm1: Some(Vrm1 {
                    expressions,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let targets = collect_morph_targets(&doc);
        assert_eq!(targets.len(), 2);
        let happy = targets.iter().find(|t| t.preset == "happy").unwrap();
        assert_eq!((happy.mesh, happy.primitive, happy.target), (0, 0, 0));
        assert_eq!(happy.position_deltas, vec![[1.0, 0.0, 0.0]]);
        assert_eq!(happy.normal_deltas, vec![[0.0, 1.0, 0.0]]);
        assert_eq!(happy.weight, 0.0);
        let aa = targets.iter().find(|t| t.preset == "aa").unwrap();
        assert_eq!(aa.target, 1);
        assert_eq!(aa.position_deltas, vec![[2.0, 0.0, 0.0]]);
        assert_eq!(aa.normal_deltas, vec![[0.0, 2.0, 0.0]]);
    }

    #[test]
    fn vrm1_binds_to_unknown_or_meshless_nodes_are_skipped() {
        let mut expressions = Expressions1::default();
        expressions.preset.insert(
            "happy".into(),
            expr1(vec![
                MorphBind1 { node: 99, index: 0 },
                MorphBind1 { node: 1, index: 0 },
            ]),
        );
        let doc = doc_from(
            serde_json::json!([{"attributes": {"POSITION": 0}, "targets": [{"POSITION": 1}]}]),
            serde_json::json!([{"mesh": 0}, {}]),
            &[0.0, 0.0, 0.0, 5.0, 0.0, 0.0],
            VrmExtensions {
                vrm1: Some(Vrm1 {
                    expressions,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        assert!(collect_morph_targets(&doc).is_empty());
    }

    #[test]
    fn duplicate_binds_deduplicated_but_same_target_other_preset_kept() {
        let bind = || BlendShapeBind {
            mesh: 0,
            index: 0,
            index0: 0,
        };
        let group = |name: &str, binds: Vec<BlendShapeBind>| BlendShapeGroup {
            name: name.into(),
            is_preset: true,
            binds,
        };
        let doc = doc_from(
            serde_json::json!([{"attributes": {"POSITION": 0}, "targets": [{"POSITION": 1}]}]),
            serde_json::json!([{"mesh": 0}]),
            &[0.0, 0.0, 0.0, 3.0, 0.0, 0.0],
            VrmExtensions {
                vrm0: Some(Vrm0 {
                    blend_shape_master: BlendShapeMaster {
                        blend_shape_groups: vec![
                            group("happy", vec![bind(), bind()]),
                            group("sad", vec![bind()]),
                        ],
                    },
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let targets = collect_morph_targets(&doc);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets.iter().filter(|t| t.preset == "happy").count(), 1);
        assert_eq!(targets.iter().filter(|t| t.preset == "sad").count(), 1);
        assert!(targets
            .iter()
            .all(|t| t.position_deltas == vec![[3.0, 0.0, 0.0]]));
    }

    #[test]
    fn read_targets_normals_only_zero_fills_positions_by_normal_count() {
        let doc = doc_from(
            serde_json::json!([{"attributes": {"POSITION": 0}, "targets": [{"NORMAL": 1}]}]),
            serde_json::json!([{"mesh": 0}]),
            &[0.0, 0.0, 0.0, 0.0, 7.0, 0.0],
            VrmExtensions::default(),
        );
        let mut out = Vec::new();
        read_targets(&doc, 0, 0, "n_only", &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].position_deltas, vec![[0.0; 3]]);
        assert_eq!(out[0].normal_deltas, vec![[0.0, 7.0, 0.0]]);
        assert_eq!(out[0].preset, "n_only");
    }

    #[test]
    fn read_targets_positions_only_zero_fills_normals_and_skips_empty_or_oob() {
        let doc = doc_from(
            serde_json::json!([{
                "attributes": {"POSITION": 0},
                "targets": [{"POSITION": 1}, {}],
            }]),
            serde_json::json!([{"mesh": 0}]),
            &[0.0, 0.0, 0.0, 4.0, 0.0, 0.0],
            VrmExtensions::default(),
        );
        let mut out = Vec::new();
        read_targets(&doc, 0, 0, "p_only", &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].position_deltas, vec![[4.0, 0.0, 0.0]]);
        assert_eq!(out[0].normal_deltas, vec![[0.0; 3]]);
        // Empty target (no POSITION/NORMAL) hits the count match's skip arm.
        read_targets(&doc, 0, 1, "empty", &mut out);
        // Target index past the primitive's targets.
        read_targets(&doc, 0, 5, "oob", &mut out);
        // Mesh index past the document's meshes.
        read_targets(&doc, 99, 0, "no_mesh", &mut out);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn read_targets_skips_mismatched_position_and_normal_delta_counts() {
        // Accessor 0: base POSITION (2 verts, 24 bytes)
        // Accessor 1: target POSITION (2 verts, 24 bytes)
        // Accessor 2: target NORMAL (1 vert, 12 bytes) -> disagrees with Accessor 1
        // Accessor 3: target NORMAL (2 verts, 24 bytes) -> matches Accessor 1
        let floats: Vec<f32> = vec![
            0.0, 0.0, 0.0, 1.0, 0.0, 0.0, // acc 0 (2 vec3)
            0.1, 0.0, 0.0, 0.2, 0.0, 0.0, // acc 1 (2 vec3)
            0.0, 1.0, 0.0, // acc 2 (1 vec3)
            0.0, 0.5, 0.0, 0.0, 0.6, 0.0, // acc 3 (2 vec3)
        ];
        let blob: Vec<u8> = floats.iter().flat_map(|v| v.to_le_bytes()).collect();
        let root: gltf::json::Root = serde_json::from_value(serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": blob.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 24},
                {"buffer": 0, "byteOffset": 24, "byteLength": 24},
                {"buffer": 0, "byteOffset": 48, "byteLength": 12},
                {"buffer": 0, "byteOffset": 60, "byteLength": 24},
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3"},
                {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC3"},
                {"bufferView": 2, "componentType": 5126, "count": 1, "type": "VEC3"},
                {"bufferView": 3, "componentType": 5126, "count": 2, "type": "VEC3"},
            ],
            "meshes": [{"primitives": [{
                "attributes": {"POSITION": 0},
                "targets": [
                    {"POSITION": 1, "NORMAL": 2},
                    {"POSITION": 2, "NORMAL": 3},
                    {"POSITION": 1, "NORMAL": 3},
                ],
            }]}],
            "nodes": [{"mesh": 0}],
        }))
        .unwrap();
        let doc = VrmDocument {
            gltf: gltf::Document::from_json_without_validation(root),
            blob,
            extensions: VrmExtensions::default(),
        };

        let mut out = Vec::new();
        // Mismatched (2 pos vs 1 norm) and (1 pos vs 2 norm) must both be skipped.
        read_targets(&doc, 0, 0, "pos_longer", &mut out);
        read_targets(&doc, 0, 1, "norm_longer", &mut out);
        assert!(
            out.is_empty(),
            "mismatched pos/normal targets must be rejected, got {out:?}"
        );

        // Matching target (2 pos vs 2 norm) still succeeds and preserves the invariant.
        read_targets(&doc, 0, 2, "matched", &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].preset, "matched");
        assert_eq!(out[0].position_deltas.len(), 2);
        assert_eq!(out[0].normal_deltas.len(), 2);
    }
}
