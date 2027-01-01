// SPDX-License-Identifier: MIT

//! Skinning metadata (joint list + inverse bind matrices) + skeleton
//! descriptor consumed by Slint's `Skin { joints, inverseBindPoses }`.

use super::VrmDocument;

/// Skin data for `Model.skin` in Slint.
#[derive(Debug, Clone)]
pub struct SkinData {
    /// Joint node indices (order matches `JOINTS_0`).
    pub joints: Vec<u32>,
    /// Column-major 4×4 inverse bind matrices per joint.
    pub inverse_bind_poses: Vec<[f32; 16]>,
    /// Joint node names (for the Node tree).
    pub joint_names: Vec<String>,
}

/// Extract skin 0 from the document (VRM ships a single skin in practice).
pub fn extract_skin(doc: &VrmDocument) -> Option<SkinData> {
    let skin = doc.gltf.skins().next()?;
    let joints: Vec<u32> = skin.joints().map(|j| j.index() as u32).collect();
    // Flatten [[f32; 4]; 4] (column-major) into [f32; 16] per joint.
    let reader = skin.reader(|_b| Some(doc.blob.as_slice()));
    let inverse_bind_poses: Vec<[f32; 16]> = match reader.read_inverse_bind_matrices() {
        Some(iter) => iter
            .map(|m| {
                [
                    m[0][0], m[0][1], m[0][2], m[0][3], m[1][0], m[1][1], m[1][2], m[1][3],
                    m[2][0], m[2][1], m[2][2], m[2][3], m[3][0], m[3][1], m[3][2], m[3][3],
                ]
            })
            .collect(),
        None => vec![identity16(); joints.len()],
    };
    let joint_names = joints
        .iter()
        .map(|&i| {
            doc.gltf
                .nodes()
                .nth(i as usize)
                .and_then(|n| n.name().map(|s| s.to_string()))
                .unwrap_or_else(|| format!("joint_{i}"))
        })
        .collect();
    Some(SkinData {
        joints,
        inverse_bind_poses,
        joint_names,
    })
}

fn identity16() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

#[cfg(test)]
mod tdd_w142_tests {
    use super::*;

    fn doc_from(root: serde_json::Value, blob: Vec<u8>) -> VrmDocument {
        let root: gltf::json::Root = serde_json::from_value(root).unwrap();
        VrmDocument {
            gltf: gltf::Document::from_json_without_validation(root),
            blob,
            extensions: super::super::doc::VrmExtensions::default(),
        }
    }

    fn doc_with_skins(skins: serde_json::Value, blob: Vec<u8>) -> VrmDocument {
        doc_from(
            serde_json::json!({
                "asset": {"version": "2.0"},
                "buffers": [{"byteLength": blob.len()}],
                "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": blob.len()}],
                "accessors": [{
                    "bufferView": 0, "componentType": 5126, "count": 2, "type": "MAT4"
                }],
                "nodes": [{"name": "hips"}, {}],
                "skins": skins,
            }),
            blob,
        )
    }

    #[test]
    fn extract_skin_without_skin_returns_none() {
        let doc = doc_from(
            serde_json::json!({
                "asset": {"version": "2.0"},
                "nodes": [{"name": "hips"}],
            }),
            vec![],
        );
        assert!(extract_skin(&doc).is_none());
    }

    #[test]
    fn identity16_has_ones_only_on_the_diagonal() {
        let m = identity16();
        assert_eq!(m.len(), 16);
        for (i, v) in m.iter().enumerate() {
            let expected = if matches!(i, 0 | 5 | 10 | 15) {
                1.0
            } else {
                0.0
            };
            assert_eq!(*v, expected, "index {i}");
        }
    }

    #[test]
    fn skin_without_inverse_binds_falls_back_to_identity_per_joint() {
        let doc = doc_with_skins(serde_json::json!([{"joints": [0, 1]}]), vec![]);
        let skin = extract_skin(&doc).expect("skin present");
        assert_eq!(skin.joints, vec![0, 1]);
        // Unnamed joint falls back to `joint_<index>`; named node keeps its name.
        assert_eq!(
            skin.joint_names,
            vec!["hips".to_string(), "joint_1".to_string()]
        );
        assert_eq!(skin.inverse_bind_poses.len(), skin.joints.len());
        assert!(skin.inverse_bind_poses.iter().all(|m| *m == identity16()));
    }

    #[test]
    fn skin_with_inverse_binds_flattens_each_matrix_in_stored_order() {
        // Two MAT4 accessors' worth of column-major data with distinct values
        // in every slot, so any transposition/reordering breaks the assertion.
        let values: Vec<f32> = (1u32..=32).map(|v| v as f32).collect();
        let blob: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let doc = doc_with_skins(
            serde_json::json!([{"joints": [0, 1], "inverseBindMatrices": 0}]),
            blob,
        );
        let skin = extract_skin(&doc).expect("skin present");
        assert_eq!(skin.joints, vec![0, 1]);
        assert_eq!(skin.inverse_bind_poses.len(), 2);
        assert_eq!(skin.inverse_bind_poses[0].to_vec(), values[0..16].to_vec());
        assert_eq!(skin.inverse_bind_poses[1].to_vec(), values[16..32].to_vec());
    }

    #[test]
    fn extract_skin_uses_first_skin_only() {
        let doc = doc_with_skins(
            serde_json::json!([{"joints": [1]}, {"joints": [0]}]),
            vec![],
        );
        let skin = extract_skin(&doc).expect("skin present");
        assert_eq!(skin.joints, vec![1]);
        assert_eq!(skin.joint_names, vec!["joint_1".to_string()]);
        assert_eq!(skin.inverse_bind_poses, vec![identity16()]);
    }

    #[test]
    fn skin_with_no_joints_returns_empty_collections() {
        let doc = doc_with_skins(serde_json::json!([{"joints": []}]), vec![]);
        let skin = extract_skin(&doc).expect("skin present");
        assert!(skin.joints.is_empty());
        assert!(skin.inverse_bind_poses.is_empty());
        assert!(skin.joint_names.is_empty());
    }
}
