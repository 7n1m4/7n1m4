// SPDX-License-Identifier: MIT

//! MToon material parameter extraction.
//!
//! Reads VRM 0.x `materialProperties` (shader `VRM/MToon`) and VRM 1.0
//! `VRMC_materials_mtoon` into a uniform [`MtoonParams`] struct the Slint
//! material consumes.

use super::VrmDocument;

/// MToon parameters for one primitive/material.
#[derive(Debug, Clone)]
pub struct MtoonParams {
    /// Base color `[r, g, b, a]`.
    pub base_color: [f32; 4],
    /// Shade color `[r, g, b, a]`.
    pub shade_color: [f32; 4],
    /// Toon shading levels (0–1 entries, e.g. [0.0, 0.5, 1.0]).
    pub toon_shades: Vec<f32>,
    /// Shade multiplier texture URL (decided in scene layer).
    pub shade_multiply_texture: Option<String>,
    /// Main (base map) texture URL.
    pub main_texture: Option<String>,
    /// Emissive factor `[r, g, b]`.
    pub emissive: [f32; 3],
    /// Emissive map URL.
    pub emissive_texture: Option<String>,
    /// Rim tint, independent of self-illumination.
    pub rim_color: [f32; 3],
    /// Rim lighting mix (0 = off).
    pub rim_mix: f32,
    /// Alpha cutoff (0 = opaque).
    pub alpha_cutoff: f32,
}

impl Default for MtoonParams {
    fn default() -> Self {
        Self {
            base_color: [1.0, 1.0, 1.0, 1.0],
            shade_color: [0.7, 0.7, 0.7, 1.0],
            toon_shades: vec![0.0, 0.5, 1.0],
            shade_multiply_texture: None,
            main_texture: None,
            emissive: [0.0, 0.0, 0.0],
            emissive_texture: None,
            rim_color: [1.0; 3],
            rim_mix: 0.0,
            alpha_cutoff: 0.0,
        }
    }
}

/// Extract MToon params for every material in the document (index-aligned).
pub fn extract_mtoon(doc: &VrmDocument) -> Vec<MtoonParams> {
    doc.gltf
        .materials()
        .enumerate()
        .map(|(idx, _m)| extract_one(doc, idx))
        .collect()
}

/// MToon 0.x texture properties override the corresponding glTF maps independently.
/// Keep texture indices (not image indices) until the engine resolves each source.
pub(super) fn texture_indices(
    doc: &VrmDocument,
    idx: usize,
    material: &gltf::Material<'_>,
) -> (Option<usize>, Option<usize>) {
    let properties = doc
        .extensions
        .vrm0
        .as_ref()
        .and_then(|v| v.material_properties.get(idx));
    let texture = |name: &str, alias: &str| {
        let props = &properties?.texture_properties;
        props
            .get(name)
            .or_else(|| props.get(alias))
            .map(|&index| index as usize)
    };
    let base = texture("_MainTex", "mainTex").or_else(|| {
        material
            .pbr_metallic_roughness()
            .base_color_texture()
            .map(|t| t.texture().index())
    });
    let emission = texture("_EmissionMap", "emissionMap")
        .or_else(|| material.emissive_texture().map(|t| t.texture().index()));
    (base, emission)
}

/// Extract params for material `idx`.
fn extract_one(doc: &VrmDocument, idx: usize) -> MtoonParams {
    let mut p = MtoonParams::default();
    // glTF base color (pbrMetallicRoughness).
    if let Some(mat) = doc.gltf.materials().nth(idx) {
        let bc = mat.pbr_metallic_roughness().base_color_factor();
        p.base_color = [bc[0], bc[1], bc[2], bc[3]];
        let (base, emission) = texture_indices(doc, idx, &mat);
        p.main_texture = base.map(|index| format!("tex:{index}"));
        p.emissive_texture = emission.map(|index| format!("tex:{index}"));
        p.emissive = mat.emissive_factor();
    }
    // VRM 0.x materialProperties.
    if let Some(v0) = &doc.extensions.vrm0 {
        if let Some(mp) = v0.material_properties.get(idx) {
            let vec_get = |k: &str| mp.vector_properties.get(k);
            if let Some(c) = vec_get("color") {
                if c.len() >= 4 {
                    p.base_color = [c[0], c[1], c[2], c[3]];
                }
            }
            if let Some(c) = vec_get("shadeColor") {
                if c.len() >= 3 {
                    p.shade_color = [c[0], c[1], c[2], 1.0];
                }
            }
            if let Some(c) = vec_get("_EmissionColor").or_else(|| vec_get("emissionColor")) {
                if c.len() >= 3 {
                    p.emissive = [c[0], c[1], c[2]];
                }
            }
            if let Some(c) = vec_get("_RimColor").or_else(|| vec_get("rimColor")) {
                if c.len() >= 3 {
                    p.rim_color = [c[0], c[1], c[2]];
                }
            }
            if let Some(&f) = mp.float_properties.get("rimLightingMix") {
                p.rim_mix = f;
            }
            if let Some(&f) = mp.float_properties.get("cutoff") {
                p.alpha_cutoff = f;
            }
            if let Some(t) = mp.texture_properties.get("shadeMultiplyTex") {
                p.shade_multiply_texture = Some(format!("tex:{t}"));
            }
        }
    }
    // VRM 1.0 VRMC_materials_mtoon.
    if let Some(Some(m)) = doc.extensions.mtoon1.get(idx) {
        if let Some(c) = &m.base_color {
            if c.len() >= 4 {
                p.base_color = [c[0], c[1], c[2], c[3]];
            }
        }
        if let Some(c) = &m.shade_color {
            if c.len() >= 3 {
                p.shade_color = [c[0], c[1], c[2], 1.0];
            }
        }
        if !m.toon_shades.is_empty() {
            p.toon_shades = m.toon_shades.clone();
        }
        if let Some(f) = m.rim_mix {
            p.rim_mix = f;
        }
        if let Some(f) = m.alpha_cutoff {
            p.alpha_cutoff = f;
        }
    }
    p
}

#[cfg(test)]
mod tdd_w139_tests {
    use super::*;
    use crate::vrm::doc::{MaterialProperty, Vrm0, VrmExtensions, VrmMtoon1};
    use crate::vrm::VrmDocument;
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
    fn assert_defaults(p: &MtoonParams) {
        assert_eq!(p.shade_color, [0.7, 0.7, 0.7, 1.0]);
        assert_eq!(p.toon_shades, vec![0.0, 0.5, 1.0]);
        assert_eq!(p.shade_multiply_texture, None);
        assert_eq!(p.emissive_texture, None);
    }

    #[test]
    fn default_exact_values() {
        use crate::contract::raster::Sample;
        use crate::vrm_native::raster::shading::shade_fragment;

        let p = MtoonParams::default();
        assert_eq!(p.base_color, [1.0, 1.0, 1.0, 1.0]);
        assert_defaults(&p);
        assert_eq!(p.main_texture, None);
        assert_eq!(p.emissive, [0.0, 0.0, 0.0]);
        assert_eq!(p.rim_mix, 0.0);
        assert_eq!(p.alpha_cutoff, 0.0);

        let light_facing = Sample {
            u: 0.0,
            v: 0.0,
            normal: [-0.4, 0.6, 0.7],
            depth: 0.0,
        };
        let opposite_facing = Sample {
            normal: [0.4, -0.6, -0.7],
            ..light_facing
        };
        assert_eq!(
            shade_fragment(Some(&p), &light_facing, p.base_color),
            [255, 255, 255, 255]
        );
        assert_eq!(
            shade_fragment(Some(&p), &opposite_facing, p.base_color),
            [179, 179, 179, 255]
        );
        for (sample, expected) in [
            (&light_facing, [255, 255, 255, 64]),
            (&opposite_facing, [179, 179, 179, 64]),
        ] {
            assert_eq!(
                shade_fragment(Some(&p), sample, [1.0, 1.0, 1.0, 0.25]),
                expected
            );
        }
    }

    #[test]
    fn empty_doc_extracts_empty_vec() {
        use crate::vrm::engine::Engine;
        use crate::vrm_native::raster::{rasterize, Camera, RasterTarget};

        let d = VrmDocument {
            gltf: gltf::Document::from_json_without_validation(gltf::json::Root::default()),
            blob: vec![],
            extensions: VrmExtensions::default(),
        };
        assert!(extract_mtoon(&d).is_empty());
        // extract_one on missing idx still yields pure defaults.
        let p = extract_one(&d, 7);
        assert_eq!(p.base_color, [1.0, 1.0, 1.0, 1.0]);
        assert_defaults(&p);

        // Give the empty material table drawable geometry without assigning a material.
        let positions = [[0.0_f32, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
        let bin: Vec<u8> = positions
            .into_iter()
            .flatten()
            .flat_map(f32::to_le_bytes)
            .collect();
        let root = serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
            "accessors": [{
                "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0]
            }],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "extensionsUsed": ["VRMC_vrm"],
            "extensions": {"VRMC_vrm": {}}
        });
        let glb = gltf::binary::Glb {
            header: gltf::binary::Header {
                magic: *b"glTF",
                version: 2,
                length: 0,
            },
            json: serde_json::to_vec(&root).unwrap().into(),
            bin: Some(bin.into()),
        };
        let file = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
        std::fs::write(file.path(), glb.to_vec().unwrap()).unwrap();
        let engine = Engine::load(file.path()).unwrap();
        assert_eq!(engine.primitive_count(), 1);
        assert_eq!(engine.material_count(), 0);
        assert_eq!(engine.primitive_material(0), None);

        let mut target = RasterTarget::new(16, 16);
        let camera = Camera {
            scale: 8.0,
            ..Camera::default()
        };
        let no_maps = HashMap::new();
        rasterize(&mut target, &engine, &[], &no_maps, &no_maps, &camera);

        // The triangle projects to (8,8), (8,0), (16,8); (10,5) is strictly inside.
        let inside = 5 * 16 + 10;
        let offset = inside * 4;
        assert_eq!(&target.pixels[offset..offset + 4], &[255, 255, 255, 255]);
        assert_eq!(target.depth[inside], 0.0);
        assert_eq!(&target.pixels[..4], &[0, 0, 0, 0]);
        assert_eq!(target.depth[0], f32::INFINITY);
    }

    #[test]
    fn material_without_extensions_uses_gltf_base_and_emissive() {
        let d = doc(plain_material(), VrmExtensions::default());
        let v = extract_mtoon(&d);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].base_color, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(v[0].main_texture.as_deref(), Some("tex:2"));
        assert_eq!(v[0].emissive, [0.5, 0.6, 0.7]);
        assert_defaults(&v[0]);
        assert_eq!(v[0].rim_mix, 0.0);
        assert_eq!(v[0].alpha_cutoff, 0.0);
    }

    #[test]
    fn vrm0_properties_override_gltf() {
        let mp = MaterialProperty {
            vector_properties: HashMap::from([
                ("color".into(), vec![0.11, 0.22, 0.33, 0.44]),
                ("shadeColor".into(), vec![0.55, 0.66, 0.77]),
                ("rimColor".into(), vec![0.88, 0.99, 0.12]),
            ]),
            float_properties: HashMap::from([
                ("rimLightingMix".into(), 0.25),
                ("cutoff".into(), 0.35),
            ]),
            texture_properties: HashMap::from([
                ("mainTex".into(), 5),
                ("shadeMultiplyTex".into(), 6),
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
        assert_eq!(p.base_color, [0.11, 0.22, 0.33, 0.44]);
        assert_eq!(p.shade_color, [0.55, 0.66, 0.77, 1.0]);
        assert_eq!(p.rim_color, [0.88, 0.99, 0.12]);
        assert_eq!(p.emissive, [0.5, 0.6, 0.7]);
        assert_eq!(p.rim_mix, 0.25);
        assert_eq!(p.alpha_cutoff, 0.35);
        assert_eq!(p.main_texture.as_deref(), Some("tex:5"));
        assert_eq!(p.shade_multiply_texture.as_deref(), Some("tex:6"));
        assert_eq!(p.toon_shades, vec![0.0, 0.5, 1.0]);
    }

    #[test]
    fn vrm0_emission_overrides_gltf_per_property_including_zero() {
        let mut materials = plain_material();
        materials[0]["emissiveTexture"] = serde_json::json!({"index": 1});
        for (color, map, factor, texture) in [
            (Some([0.0; 3]), None, [0.0; 3], "tex:1"),
            (None, Some(0), [0.5, 0.6, 0.7], "tex:0"),
        ] {
            let mut property = MaterialProperty::default();
            if let Some(rgb) = color {
                property
                    .vector_properties
                    .insert("_EmissionColor".into(), rgb.to_vec());
            }
            if let Some(index) = map {
                property
                    .texture_properties
                    .insert("_EmissionMap".into(), index);
            }
            let extensions = VrmExtensions {
                vrm0: Some(Vrm0 {
                    material_properties: vec![property],
                    ..Default::default()
                }),
                ..Default::default()
            };
            let params = extract_mtoon(&doc(materials.clone(), extensions));
            assert_eq!(params[0].emissive, factor);
            assert_eq!(params[0].emissive_texture.as_deref(), Some(texture));
        }
    }

    #[test]
    fn vrm1_mtoon_overrides_and_short_vectors_ignored() {
        // Short VRM1 vectors + empty toon_shades: nothing replaces defaults/glTF.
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

    #[test]
    fn vrm1_mtoon_full_mapping() {
        let ext = VrmExtensions {
            mtoon1: vec![Some(VrmMtoon1 {
                base_color: Some(vec![0.21, 0.32, 0.43, 0.54]),
                shade_color: Some(vec![0.65, 0.76, 0.87]),
                toon_shades: vec![0.1, 0.9],
                rim_mix: None,
                alpha_cutoff: None,
            })],
            ..Default::default()
        };
        let d = doc(plain_material(), ext);
        let p = &extract_mtoon(&d)[0];
        assert_eq!(p.base_color, [0.21, 0.32, 0.43, 0.54]);
        assert_eq!(p.shade_color, [0.65, 0.76, 0.87, 1.0]);
        assert_eq!(p.toon_shades, vec![0.1, 0.9]);
        assert_eq!(p.rim_mix, 0.0);
        assert_eq!(p.alpha_cutoff, 0.0);
        assert_eq!(p.emissive, [0.5, 0.6, 0.7]);
        assert_eq!(p.main_texture.as_deref(), Some("tex:2"));
    }
}
