// SPDX-License-Identifier: MIT

//! Integration tests for [`crate::vrm::geometry`] public exports.
//!
//! Covers bounding box/normal/transform math edge cases, degenerate
//! zero-area triangles, and empty vertex slices through
//! [`build_document_geometry`] only — no private functions are touched.

use anima_render::vrm::doc::VrmExtensions;
use anima_render::vrm::geometry::build_document_geometry;
use anima_render::vrm::morph::MorphTarget;
use anima_render::VrmDocument;
use gltf::Document;

fn doc_from_json(root_value: serde_json::Value, blob: Vec<u8>) -> VrmDocument {
    let root: gltf::json::Root = serde_json::from_value(root_value).unwrap();
    VrmDocument {
        gltf: Document::from_json_without_validation(root),
        blob,
        extensions: VrmExtensions::default(),
    }
}

fn f32s(vals: &[f32]) -> Vec<u8> {
    vals.iter().flat_map(|v| v.to_le_bytes()).collect()
}

#[test]
fn empty_document_yields_no_geometry() {
    let doc = doc_from_json(serde_json::json!({"asset": {"version": "2.0"}}), vec![]);
    let out = build_document_geometry(&doc, &[]).unwrap();
    assert!(out.is_empty());
}

#[test]
fn empty_vertex_slice_zero_positions() {
    // Primitive with no POSITION attribute: gltf::import would reject this,
    // so build the document directly (public exports only) to reach
    // build_primitive's no-positions fallback -> empty_geom (vertex_count 0).
    let doc = VrmDocument {
        gltf: gltf::Document::from_json_without_validation(
            serde_json::from_value(serde_json::json!({
                "asset": {"version": "2.0"},
                "meshes": [{"primitives": [{"attributes": {}}]}]
            }))
            .unwrap(),
        ),
        blob: vec![],
        extensions: VrmExtensions::default(),
    };
    let out = build_document_geometry(&doc, &[]).unwrap();
    assert_eq!(out.len(), 1);
    let g = &out[0];
    assert_eq!(g.vertex_count, 0);
    assert!(g.vertices.is_empty());
    assert!(g.indices.is_empty());
    assert!(g.morphs.is_empty());
}

#[test]
fn degenerate_zero_area_triangle() {
    let mut bin = f32s(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    // u16 indices [0, 1, 2] — all point to the same position, zero-area.
    bin.extend_from_slice(&[0u8, 0, 1, 0, 2, 0]);
    let doc = doc_from_json(
        serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteLength": 36},
                {"buffer": 0, "byteOffset": 36, "byteLength": 6}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [0, 0, 0]},
                {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}
            ],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}]
        }),
        bin,
    );
    let out = build_document_geometry(&doc, &[]).unwrap();
    assert_eq!(out.len(), 1);
    let g = &out[0];
    assert_eq!(g.vertex_count, 3);
    assert_eq!(g.indices, vec![0, 1, 2]);
    // All three vertices are at the origin: zero-area triangle.
    for i in 0..3 {
        assert_eq!(&g.vertices[i * 16..i * 16 + 3], &[0.0, 0.0, 0.0]);
    }
}

#[test]
fn extreme_float_positions_pass_through() {
    let bin = f32s(&[
        1e30, 1e-30, 0.0,
        -1e30, 0.0, 1e-30,
        0.0, -1e-30, 0.0,
    ]);
    let doc = doc_from_json(
        serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}]
        }),
        bin,
    );
    let out = build_document_geometry(&doc, &[]).unwrap();
    let g = &out[0];
    assert_eq!(g.vertex_count, 3);
    assert_eq!(&g.vertices[0..3], &[1e30, 1e-30, 0.0]);
    assert_eq!(&g.vertices[16..19], &[-1e30, 0.0, 1e-30]);
    assert_eq!(&g.vertices[32..35], &[0.0, -1e-30, 0.0]);
}

#[test]
fn default_normals_and_uvs_when_missing() {
    let bin = f32s(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    let doc = doc_from_json(
        serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3", "min": [1.0, 2.0, 3.0], "max": [4.0, 5.0, 6.0]}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}]
        }),
        bin,
    );
    let out = build_document_geometry(&doc, &[]).unwrap();
    let g = &out[0];
    assert_eq!(g.vertex_count, 2);
    // v0: pos [1,2,3], default normal [0,0,1], uv [0,0], joints [0;4], weights [1,0,0,0]
    assert_eq!(
        &g.vertices[0..16],
        &[
            1.0, 2.0, 3.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
        ]
    );
    // v1: pos [4,5,6], same defaults
    assert_eq!(
        &g.vertices[16..32],
        &[
            4.0, 5.0, 6.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
        ]
    );
}

#[test]
fn morph_slot_attached_to_matching_primitive_only() {
    let bin = f32s(&[
        0.0, 0.0, 0.0, // prim0 position
        10.0, 10.0, 10.0, // prim1 position
    ]);
    let doc = doc_from_json(
        serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteLength": 12},
                {"buffer": 0, "byteOffset": 12, "byteLength": 12}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 1, "type": "VEC3"},
                {"bufferView": 1, "componentType": 5126, "count": 1, "type": "VEC3"}
            ],
            "meshes": [{"primitives": [
                {"attributes": {"POSITION": 0}},
                {"attributes": {"POSITION": 1}}
            ]}]
        }),
        bin,
    );
    let targets = vec![MorphTarget {
        mesh: 0,
        primitive: 0,
        target: 0,
        preset: "happy".to_string(),
        position_deltas: vec![[0.5, 0.0, 0.0]],
        normal_deltas: vec![[0.0, 0.5, 0.0]],
        weight: 0.0,
    }];
    let out = build_document_geometry(&doc, &targets).unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].morphs.len(), 1);
    assert_eq!(out[0].morphs[0].preset, "happy");
    assert_eq!(out[1].morphs.len(), 0);
}

