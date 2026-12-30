// SPDX-License-Identifier: MIT
//! Deterministic integration tests for VRM material extraction edge cases.
//!
//! Tests only the exact public exports: [`MtoonParams`], [`extract_mtoon`],
//! [`Default for MtoonParams`], plus the public [`VrmDocument`] and the pub
//! extension structs in [`anima_render::vrm::doc`] used to build fixtures.

use anima_render::vrm::doc::{MaterialProperty, Vrm0, VrmExtensions, VrmMtoon1};
use anima_render::vrm::materials::{extract_mtoon, MtoonParams};
use anima_render::vrm::VrmDocument;
use std::collections::HashMap;

fn doc(materials: serde_json::Value, extensions: VrmExtensions) -> VrmDocument {
    let root: gltf::json::Root = serde_json::from_value(serde_json::json!({
        "asset": {"version": "2.0"},
        "materials": materials,
        "textures": [{"source": 0}, {"source": 0}, {"source": 0}],
        "images": [{"mimeType": "image/png"}],
    }))
    .unwrap();
    VrmDocument {
        gltf: gltf::Document::from_json_without_validation(root),
        blob: vec![],
        extensions,
    }
}

fn plain_material() -> serde_json::Value {
    serde_json::json!([{
        "pbrMetallicRoughness": {
            "baseColorFactor": [0.1, 0.2, 0.3, 0.4],
            "baseColorTexture": {"index": 2}
        },
        "emissiveFactor": [0.5, 0.6, 0.7]
    }])
}

/// Default material colors and textures are exact and stable.
#[test]
fn default_exact_values() {
    use anima_render::raster::Sample;
    use anima_render::vrm_native::raster::shading::shade_fragment;

    let p = MtoonParams::default();
    assert_eq!(p.base_color, [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(p.shade_color, [0.7, 0.7, 0.7, 1.0]);
    assert_eq!(p.toon_shades, vec![0.0, 0.5, 1.0]);
    assert_eq!(p.shade_multiply_texture, None);
    assert_eq!(p.main_texture, None);
    assert_eq!(p.emissive, [0.0, 0.0, 0.0]);
    assert_eq!(p.emissive_texture, None);
    assert_eq!(p.rim_mix, 0.0);
    assert_eq!(p.alpha_cutoff, 0.0);

    let document = doc(
        serde_json::json!([
            {"pbrMetallicRoughness": {"baseColorFactor": [1.0, 0.0, 0.0, 1.0]}},
            {}
        ]),
        VrmExtensions::default(),
    );
    let materials = extract_mtoon(&document);
    assert_eq!(materials.len(), 2);
    let (red, neutral) = (&materials[0], &materials[1]);
    assert_eq!(red.base_color, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(neutral.base_color, p.base_color);
    assert_eq!(neutral.shade_color, p.shade_color);
    assert_eq!(neutral.toon_shades, p.toon_shades);
    assert_eq!(neutral.shade_multiply_texture, None);
    assert_eq!(neutral.main_texture, None);
    assert_eq!(neutral.emissive, [0.0; 3]);
    assert_eq!(neutral.emissive_texture, None);

    let sample = Sample {
        u: 0.0,
        v: 0.0,
        normal: [-0.4, 0.6, 0.7],
        depth: 0.0,
    };
    assert_eq!(
        shade_fragment(Some(red), &sample, red.base_color),
        [255, 0, 0, 255]
    );
    assert_eq!(
        shade_fragment(Some(neutral), &sample, neutral.base_color),
        [255, 255, 255, 255]
    );
}

/// Empty document yields an empty vec (no materials to iterate).
#[test]
fn empty_doc_extracts_empty_vec() {
    let d = VrmDocument {
        gltf: gltf::Document::from_json_without_validation(gltf::json::Root::default()),
        blob: vec![],
        extensions: VrmExtensions::default(),
    };
    assert!(extract_mtoon(&d).is_empty());
}

/// glTF-only material (no VRM extensions) uses base color and emissive from
/// pbrMetallicRoughness / emissiveFactor; everything else stays default.
#[test]
fn gltf_only_uses_base_and_emissive() {
    let d = doc(plain_material(), VrmExtensions::default());
    let v = extract_mtoon(&d);
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].base_color, [0.1, 0.2, 0.3, 0.4]);
    assert_eq!(v[0].main_texture.as_deref(), Some("tex:2"));
    assert_eq!(v[0].emissive, [0.5, 0.6, 0.7]);
    assert_eq!(v[0].shade_color, [0.7, 0.7, 0.7, 1.0]);
    assert_eq!(v[0].toon_shades, vec![0.0, 0.5, 1.0]);
    assert_eq!(v[0].shade_multiply_texture, None);
    assert_eq!(v[0].emissive_texture, None);
    assert_eq!(v[0].rim_mix, 0.0);
    assert_eq!(v[0].alpha_cutoff, 0.0);
}

/// Missing texture properties fall back to None for every texture field.
#[test]
fn missing_textures_fall_back_to_none() {
    let mp = MaterialProperty {
        vector_properties: HashMap::from([("color".into(), vec![0.9, 0.9, 0.9, 1.0])]),
        float_properties: HashMap::from([("cutoff".into(), 0.5)]),
        texture_properties: HashMap::from([("mainTex".into(), 5)]),
        ..Default::default()
    };
    let ext = VrmExtensions {
        vrm0: Some(Vrm0 {
            material_properties: vec![mp],
            ..Default::default()
        }),
        ..Default::default()
    };
    let d = doc(plain_material(), ext);
    let p = &extract_mtoon(&d)[0];
    assert_eq!(p.main_texture.as_deref(), Some("tex:5"));
    assert_eq!(p.shade_multiply_texture, None);
    assert_eq!(p.emissive_texture, None);

    // VRM1 without texture properties: textures stay None.
    let ext1 = VrmExtensions {
        mtoon1: vec![Some(VrmMtoon1 {
            base_color: Some(vec![0.1, 0.2, 0.3, 0.4]),
            ..Default::default()
        })],
        ..Default::default()
    };
    let d1 = doc(plain_material(), ext1);
    let p1 = &extract_mtoon(&d1)[0];
    assert_eq!(p1.main_texture.as_deref(), Some("tex:2"));
    assert_eq!(p1.shade_multiply_texture, None);
    assert_eq!(p1.emissive_texture, None);
}

/// Alpha cutoff handling: default 0 (opaque), set via VRM0 `cutoff` and VRM1
/// `alphaCutoff`, preserved exactly without clamping.
#[test]
fn alpha_cutoff_handling() {
    let mp = MaterialProperty {
        float_properties: HashMap::from([("cutoff".into(), 0.35)]),
        ..Default::default()
    };
    let ext0 = VrmExtensions {
        vrm0: Some(Vrm0 {
            material_properties: vec![mp],
            ..Default::default()
        }),
        ..Default::default()
    };
    let d0 = doc(plain_material(), ext0);
    assert_eq!(extract_mtoon(&d0)[0].alpha_cutoff, 0.35);

    let ext1 = VrmExtensions {
        mtoon1: vec![Some(VrmMtoon1 {
            alpha_cutoff: Some(0.77),
            ..Default::default()
        })],
        ..Default::default()
    };
    let d1 = doc(plain_material(), ext1);
    assert_eq!(extract_mtoon(&d1)[0].alpha_cutoff, 0.77);

    let d_empty = doc(plain_material(), VrmExtensions::default());
    assert_eq!(extract_mtoon(&d_empty)[0].alpha_cutoff, 0.0);
}

/// Out-of-range color factors are preserved exactly (no clamping into [0, 1]).
#[test]
fn out_of_range_color_factors_preserved() {
    let mp = MaterialProperty {
        vector_properties: HashMap::from([
            ("color".into(), vec![-0.5, 1.5, 2.0, 3.0]),
            ("shadeColor".into(), vec![-1.0, 0.0, 10.0]),
            ("rimColor".into(), vec![100.0, -50.0, 0.5]),
        ]),
        ..Default::default()
    };
    let ext = VrmExtensions {
        vrm0: Some(Vrm0 {
            material_properties: vec![mp],
            ..Default::default()
        }),
        ..Default::default()
    };
    let d = doc(plain_material(), ext);
    let p = &extract_mtoon(&d)[0];
    assert_eq!(p.base_color, [-0.5, 1.5, 2.0, 3.0]);
    assert_eq!(p.shade_color, [-1.0, 0.0, 10.0, 1.0]);
    assert_eq!(p.rim_color, [100.0, -50.0, 0.5]);
    assert_eq!(p.emissive, [0.5, 0.6, 0.7]);
}

/// VRM1 out-of-range color factors are likewise preserved exactly.
#[test]
fn vrm1_out_of_range_color_factors_preserved() {
    let ext = VrmExtensions {
        mtoon1: vec![Some(VrmMtoon1 {
            base_color: Some(vec![-2.0, 5.0, 0.0, 99.0]),
            shade_color: Some(vec![0.0, -7.0, 3.0]),
            ..Default::default()
        })],
        ..Default::default()
    };
    let d = doc(plain_material(), ext);
    let p = &extract_mtoon(&d)[0];
    assert_eq!(p.base_color, [-2.0, 5.0, 0.0, 99.0]);
    assert_eq!(p.shade_color, [0.0, -7.0, 3.0, 1.0]);
}

/// Short VRM1 vectors are ignored (length < required), leaving glTF defaults.
#[test]
fn vrm1_short_vectors_ignored_leave_gl_tf() {
    let ext = VrmExtensions {
        mtoon1: vec![Some(VrmMtoon1 {
            base_color: Some(vec![9.0, 9.0]),
            shade_color: Some(vec![9.0]),
            toon_shades: vec![],
            rim_mix: Some(0.42),
            alpha_cutoff: Some(0.43),
        })],
        ..Default::default()
    };
    let d = doc(plain_material(), ext);
    let p = &extract_mtoon(&d)[0];
    assert_eq!(p.base_color, [0.1, 0.2, 0.3, 0.4]);
    assert_eq!(p.shade_color, [0.7, 0.7, 0.7, 1.0]);
    assert_eq!(p.toon_shades, vec![0.0, 0.5, 1.0]);
    assert_eq!(p.rim_mix, 0.42);
    assert_eq!(p.alpha_cutoff, 0.43);
}

/// `extract_mtoon` is index-aligned: each glTF material yields one entry.
#[test]
fn extract_mtoon_is_index_aligned() {
    let materials = serde_json::json!([
        {"pbrMetallicRoughness": {"baseColorFactor": [1.0, 0.0, 0.0, 1.0]}},
        {"pbrMetallicRoughness": {"baseColorFactor": [0.0, 1.0, 0.0, 1.0]}},
        {"pbrMetallicRoughness": {"baseColorFactor": [0.0, 0.0, 1.0, 1.0]}},
    ]);
    let d = doc(materials, VrmExtensions::default());
    let v = extract_mtoon(&d);
    assert_eq!(v.len(), 3);
    assert_eq!(v[0].base_color, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(v[1].base_color, [0.0, 1.0, 0.0, 1.0]);
    assert_eq!(v[2].base_color, [0.0, 0.0, 1.0, 1.0]);
}

/// VRM0 `rimLightingMix` overrides default rim_mix.
#[test]
fn vrm0_rim_lighting_mix_overrides_default() {
    let mp = MaterialProperty {
        float_properties: HashMap::from([("rimLightingMix".into(), 0.625)]),
        ..Default::default()
    };
    let ext = VrmExtensions {
        vrm0: Some(Vrm0 {
            material_properties: vec![mp],
            ..Default::default()
        }),
        ..Default::default()
    };
    let d = doc(plain_material(), ext);
    assert_eq!(extract_mtoon(&d)[0].rim_mix, 0.625);
}
