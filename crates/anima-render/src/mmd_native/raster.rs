// SPDX-License-Identifier: MIT
//! Self-contained MMD toon rasteriser for the native MMD driver.
//!
//! The frozen render contract carries triangles, draw ranges and texture pages
//! but no shader; the per-OS plugin would normally shade on the GPU. This pass
//! is the renderer-agnostic equivalent: it z-buffers the posed triangles and
//! shades each fragment with the PMX material's base/shade colours through a
//! two-step toon ramp (the fallback MMD itself uses when no `toonNN.bmp` is
//! bundled), producing the RGBA8 page the platform uploads as the model's
//! output texture. It has no GPU dependency, so the same code runs in tests
//! and in the plugin.
//!
//! The rasterisation loop itself lives in the shared core
//! (`crate::contract::raster`); this module supplies the MMD vertices
//! (posed positions, UV-morphed uv0, rest normals) and the per-format shade.
//!
//! What it is not: MMD's outline pass, sphere maps, edge hulls and the
//! built-in toon ramps are out of scope (the parser stores the references and
//! this pass ignores them).

use super::Model;
use crate::contract::raster::{normalize, sample_base_color, to_rgba};

pub use crate::contract::raster::{Camera, Image, RasterTarget, Sample};

/// Two-step toon ramp threshold: below `0.5` N·L the fragment is shaded,
/// above it the fragment is lit.
const TOON_STEP: f32 = 0.5;

/// Shade every primitive of `model` into `target`.
pub(crate) fn rasterize(model: &Model, target: &mut RasterTarget, camera: &Camera) {
    target.clear();
    for primitive in 0..model.rest.primitive_count() {
        let Some(index_bytes) = model.rest.index_bytes(primitive) else {
            continue;
        };
        let material_index = model.rest.primitive_material(primitive).unwrap_or(-1);
        let material = if material_index >= 0 {
            model.rest.materials().get(material_index as usize)
        } else {
            None
        };
        let page = if material_index >= 0 {
            model
                .page_by_material
                .get(&(material_index as u32))
                .copied()
        } else {
            None
        };
        let positions = &model.positions;
        let vertices = &model.document.vertices;
        let uv0 = &model.uv0;
        let pages = &model.pages;
        // MATERIAL morphs fold into this per-material diffuse factor; the
        // shade uses it in place of the rest base colour.
        let diffuse = if material_index >= 0 {
            model
                .material_diffuse
                .get(material_index as usize)
                .copied()
                .unwrap_or_else(|| material.map(|m| m.base_color).unwrap_or([1.0; 4]))
        } else {
            [1.0, 1.0, 1.0, 1.0]
        };
        crate::contract::raster::rasterize_primitive(
            target,
            positions.len(),
            index_bytes,
            camera,
            |v| {
                (
                    positions[v],
                    Sample {
                        u: uv0[v][0],
                        v: uv0[v][1],
                        normal: vertices[v].normal,
                        depth: positions[v][2],
                    },
                )
            },
            &|sample: &Sample| {
                let base = if material.is_some() {
                    sample_base_color(pages, page, diffuse, sample)
                } else {
                    [1.0, 1.0, 1.0, 1.0]
                };
                shade_fragment(material, sample, base)
            },
        );
    }
}

/// Shade one fragment with the PMX two-step toon model.
///
/// MMD's core is a two-band ramp: `N·L` selects between the shade colour and
/// the base colour, with the step at [`TOON_STEP`]. This is the real
/// per-fragment maths; the outline, sphere-map and edge passes are out of
/// scope.
pub fn shade_fragment(
    material: Option<&anima_mmd::RestPoseMaterial>,
    sample: &Sample,
    base: [f32; 4],
) -> [u8; 4] {
    let Some(material) = material else {
        return to_rgba(base);
    };
    // Key light from the camera's upper-left, in view space.
    let light = normalize([-0.4, 0.6, 0.7]);
    let normal = normalize(sample.normal);
    let n_dot_l =
        (normal[0] * light[0] + normal[1] * light[1] + normal[2] * light[2]).clamp(0.0, 1.0);
    let lit = f32::from(n_dot_l >= TOON_STEP);
    let shade = 1.0 - lit;
    let mut rgb = [0.0f32; 3];
    for c in 0..3 {
        rgb[c] = base[c] * (1.0 - shade) + base[c] * material.shade_color[c] * shade;
    }
    let alpha = base[3].clamp(0.0, 1.0);
    to_rgba([rgb[0], rgb[1], rgb[2], alpha])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn material() -> anima_mmd::RestPoseMaterial {
        anima_mmd::RestPoseMaterial {
            name: "m".to_string(),
            name_global: String::new(),
            base_color: [1.0, 1.0, 1.0, 1.0],
            shade_color: [0.5, 0.5, 0.5, 1.0],
            texture_index: -1,
            texture: None,
        }
    }

    #[test]
    fn lit_fragment_is_brighter_than_shaded() {
        let m = material();
        let lit = shade_fragment(
            Some(&m),
            &Sample {
                u: 0.0,
                v: 0.0,
                normal: [0.0, 0.0, 1.0],
                depth: 0.0,
            },
            [1.0, 1.0, 1.0, 1.0],
        );
        let shade = shade_fragment(
            Some(&m),
            &Sample {
                u: 0.0,
                v: 0.0,
                normal: [0.0, 0.0, -1.0],
                depth: 0.0,
            },
            [1.0, 1.0, 1.0, 1.0],
        );
        assert!(lit[0] > shade[0], "lit {lit:?} vs shade {shade:?}");
    }

    #[test]
    fn mapped_material_changes_shading() {
        // Same shaded fragment (normal away from the key light) for both;
        // only the material mapping / diffuse differs.
        let sample = Sample {
            u: 0.0,
            v: 0.0,
            normal: [0.0, 0.0, -1.0],
            depth: 0.0,
        };
        let mut mapped = material();
        mapped.base_color = [1.0, 0.0, 0.0, 1.0];
        let mapped_out = shade_fragment(Some(&mapped), &sample, mapped.base_color);
        let unmapped_out = shade_fragment(None, &sample, [1.0, 1.0, 1.0, 1.0]);
        // SHADE band: red diffuse * 0.5 shade colour vs plain white base.
        assert_eq!(mapped_out, [128, 0, 0, 255]);
        assert_eq!(unmapped_out, [255, 255, 255, 255]);
        assert_eq!(unmapped_out[1] - mapped_out[1], 255);
        assert_eq!(unmapped_out[0] - mapped_out[0], 127);
    }

    #[test]
    fn missing_material_returns_base() {
        let out = shade_fragment(
            None,
            &Sample {
                u: 0.0,
                v: 0.0,
                normal: [0.0, 0.0, 1.0],
                depth: 0.0,
            },
            [0.25, 0.5, 0.75, 1.0],
        );
        assert_eq!(out, [64, 128, 191, 255]);
    }

    #[test]
    fn alpha_preserved_across_toon_threshold() {
        let m = material();
        let base = [1.0, 1.0, 1.0, 0.25];
        let lit = shade_fragment(
            Some(&m),
            &Sample {
                u: 0.0,
                v: 0.0,
                normal: [0.0, 0.0, 1.0],
                depth: 0.0,
            },
            base,
        );
        let shaded = shade_fragment(
            Some(&m),
            &Sample {
                u: 0.0,
                v: 0.0,
                normal: [0.0, 0.0, -1.0],
                depth: 0.0,
            },
            base,
        );
        assert_eq!(lit, [255, 255, 255, 64]);
        assert_eq!(shaded, [128, 128, 128, 64]);
        let over = shade_fragment(
            Some(&m),
            &Sample {
                u: 0.0,
                v: 0.0,
                normal: [0.0, 0.0, -1.0],
                depth: 0.0,
            },
            [1.0, 1.0, 1.0, 2.0],
        );
        assert_eq!(over, [128, 128, 128, 255]);
    }
}
