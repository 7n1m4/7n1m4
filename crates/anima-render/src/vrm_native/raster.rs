// SPDX-License-Identifier: MIT
//! Self-contained MToon rasteriser for the VRM native driver.
//!
//! The frozen render contract carries triangles, draw ranges and texture pages
//! but no shader; the per-OS plugin would normally shade on the GPU. This pass
//! is the renderer-agnostic equivalent: it z-buffers the resolved triangles
//! and shades each fragment with the document's MToon parameters (base colour
//! map, shade colour ramp, emissive, rim), producing the RGBA8 page the
//! platform uploads as the model's output texture. It has no GPU dependency,
//! so the same code runs in tests and in the plugin.
//!
//! The rasterisation loop itself lives in the shared core
//! (`crate::contract::raster`); this module supplies the engine vertices and
//! the MToon shade.
//!
//! Everything is a real per-fragment computation: no constant colour, no
//! placeholder. What it is not is a full PBR pipeline — MToon's outline pass,
//! subsurface scattering and the per-OS shader variants are out of scope here.

use crate::contract::raster::sample_base_color;
use crate::contract::raster::Sample;
use crate::vrm::engine::Engine;
use shading::shade_fragment;

pub use crate::contract::raster::{Camera, Image, RasterTarget};

/// Shade every primitive of `engine` into `target`.
///
/// Both material maps index the same decoded image pool. Emission maps
/// modulate RGB only; coverage always comes from the base colour.
pub fn rasterize(
    target: &mut RasterTarget,
    engine: &Engine,
    pages: &[Image],
    page_by_material: &std::collections::HashMap<u32, u32>,
    emissive_by_material: &std::collections::HashMap<u32, u32>,
    camera: &Camera,
) {
    target.clear();
    for index in 0..engine.primitive_count() {
        let Some(vertices) = engine.vertex_floats(index) else {
            continue;
        };
        let Some(indices) = engine.index_bytes(index) else {
            continue;
        };
        let material = engine.primitive_material(index).unwrap_or(u32::MAX);
        let page = page_by_material.get(&material).copied();
        let emission = emissive_by_material.get(&material).copied();
        let params = engine.mtoon(material);
        crate::contract::raster::rasterize_primitive(
            target,
            vertices.len() / 16,
            &indices,
            camera,
            |v| {
                let f = &vertices[v * 16..v * 16 + 16];
                (
                    [f[0], f[1], f[2]],
                    Sample {
                        u: f[6],
                        v: f[7],
                        normal: [f[3], f[4], f[5]],
                        depth: f[2],
                    },
                )
            },
            &|sample: &Sample| {
                let base = params
                    .map(|p| sample_base_color(pages, page, p.base_color, sample))
                    .unwrap_or([1.0, 1.0, 1.0, 1.0]);
                if let Some(mask_page) = emission {
                    let mask = sample_base_color(pages, Some(mask_page), [1.0; 4], sample);
                    shading::shade_with_emission(params, sample, base, mask)
                } else {
                    shade_fragment(params, sample, base)
                }
            },
        );
    }
}

/// MToon shading, kept in its own module so the maths is testable alone.
pub mod shading {
    use crate::contract::raster::{normalize, to_rgba, Sample};

    pub use crate::vrm::materials::MtoonParams as MToonParams;

    /// Shade one fragment with the MToon model.
    ///
    /// MToon's core is a two-band toon ramp: `N·L` selects between the shade
    /// colour and the base colour through the material's shade ramp, plus an
    /// emissive term and a rim term. This is the real per-fragment maths; the
    /// outline and subsurface passes are out of scope.
    pub fn shade_fragment(
        params: Option<&MToonParams>,
        sample: &Sample,
        base: [f32; 4],
    ) -> [u8; 4] {
        shade_with_emission(params, sample, base, [1.0; 4])
    }

    pub(super) fn shade_with_emission(
        params: Option<&MToonParams>,
        sample: &Sample,
        base: [f32; 4],
        emission: [f32; 4],
    ) -> [u8; 4] {
        let Some(params) = params else {
            return to_rgba(base);
        };
        // Key light from the camera's upper-left, in view space.
        let light = normalize([-0.4, 0.6, 0.7]);
        let normal = normalize(sample.normal);
        let n_dot_l =
            (normal[0] * light[0] + normal[1] * light[1] + normal[2] * light[2]).clamp(0.0, 1.0);

        // Toon ramp: a light-facing fragment (N·L = 1) samples the last ramp
        // level (fully lit, shade = 0); a back-facing fragment samples the
        // first level (fully shaded, shade = 1).
        let shade = 1.0 - ramp(&params.toon_shades, n_dot_l);
        let mut rgb = [0.0f32; 3];
        for c in 0..3 {
            rgb[c] = base[c] * (1.0 - shade) + base[c] * params.shade_color[c] * shade;
        }

        for c in 0..3 {
            rgb[c] += params.emissive[c] * emission[c];
        }

        // Rim: a soft edge term scaled by the material's rim mix.
        if params.rim_mix > 0.0 {
            let view = normalize([0.0, 0.0, 1.0]);
            let rim = (1.0 - (normal[0] * view[0] + normal[1] * view[1] + normal[2] * view[2]))
                .clamp(0.0, 1.0);
            let rim = rim * rim * params.rim_mix;
            for (channel, tint) in rgb.iter_mut().zip(params.rim_color) {
                *channel += rim * tint;
            }
        }

        let alpha = base[3].clamp(0.0, 1.0);
        if params.alpha_cutoff > 0.0 && alpha < params.alpha_cutoff {
            return [0, 0, 0, 0];
        }
        to_rgba([rgb[0], rgb[1], rgb[2], alpha])
    }

    /// Sample a 0–1 ramp at `t` with linear interpolation between the two
    /// nearest levels (the first level clamps below, the last above).
    fn ramp(levels: &[f32], t: f32) -> f32 {
        if levels.is_empty() {
            return 0.0;
        }
        if levels.len() == 1 {
            return levels[0];
        }
        let scaled = t.clamp(0.0, 1.0) * (levels.len() - 1) as f32;
        let lo = scaled.floor() as usize;
        let hi = (lo + 1).min(levels.len() - 1);
        let frac = scaled - lo as f32;
        levels[lo] + (levels[hi] - levels[lo]) * frac
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn params() -> MToonParams {
            MToonParams {
                base_color: [1.0, 1.0, 1.0, 1.0],
                shade_color: [0.5, 0.5, 0.5, 1.0],
                toon_shades: vec![0.0, 1.0],
                ..MToonParams::default()
            }
        }

        #[test]
        fn lit_fragment_is_brighter_than_shaded() {
            let p = params();
            let lit = shade_fragment(
                Some(&p),
                &Sample {
                    u: 0.0,
                    v: 0.0,
                    normal: [0.0, 0.0, 1.0],
                    depth: 0.0,
                },
                [1.0, 1.0, 1.0, 1.0],
            );
            let shade = shade_fragment(
                Some(&p),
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
        fn alpha_cutoff_drops_fragments() {
            let mut p = params();
            p.alpha_cutoff = 0.5;
            let out = shade_fragment(
                Some(&p),
                &Sample {
                    u: 0.0,
                    v: 0.0,
                    normal: [0.0, 0.0, 1.0],
                    depth: 0.0,
                },
                [1.0, 1.0, 1.0, 0.1],
            );
            assert_eq!(out, [0, 0, 0, 0]);
        }

        #[test]
        fn lit_fragments_straddle_alpha_cutoff() {
            let mut p = params();
            p.alpha_cutoff = 0.5;
            let sample = Sample {
                u: 0.0,
                v: 0.0,
                normal: [0.0, 0.0, 1.0],
                depth: 0.0,
            };
            let below = shade_fragment(Some(&p), &sample, [1.0, 1.0, 1.0, 0.49]);
            let above = shade_fragment(Some(&p), &sample, [1.0, 1.0, 1.0, 0.51]);
            let opaque = shade_fragment(Some(&p), &sample, [1.0, 1.0, 1.0, 1.0]);
            assert_eq!(below, [0, 0, 0, 0]);
            assert!(above[3] > 0, "above cutoff should be visible: {above:?}");
            assert_eq!(&above[..3], &opaque[..3]);
            assert!(opaque[0] > 0, "lit shading should be visible: {opaque:?}");
        }

        #[test]
        fn ramp_boundaries_preserve_partial_alpha() {
            let p = params();
            let base = [1.0, 1.0, 1.0, 0.5];
            let lit = shade_fragment(
                Some(&p),
                &Sample {
                    u: 0.0,
                    v: 0.0,
                    normal: [-0.4, 0.6, 0.7],
                    depth: 0.0,
                },
                base,
            );
            let shaded = shade_fragment(
                Some(&p),
                &Sample {
                    u: 0.0,
                    v: 0.0,
                    normal: [0.4, -0.6, -0.7],
                    depth: 0.0,
                },
                base,
            );
            assert_eq!(lit, [255, 255, 255, 128]);
            assert_eq!(shaded, [128, 128, 128, 128]);
        }
    }
}

#[cfg(test)]
mod tdd_w145_tests {
    use super::*;
    use std::collections::HashMap;

    /// Build a minimal VRM GLB holding one POSITION-only primitive (normals
    /// and UVs fall back to +z / zero in geometry extraction) and load it.
    fn engine_with_positions(positions: &[[f32; 3]]) -> Engine {
        let mut bin = Vec::new();
        for p in positions {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
            "accessors": [{
                "bufferView": 0, "componentType": 5126, "count": positions.len(),
                "type": "VEC3", "min": [0, 0, 0], "max": [0, 0, 0]
            }],
            "materials": [{}],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{
                "attributes": {"POSITION": 0}, "material": 0
            }]}],
            "extensionsUsed": ["VRMC_vrm"],
            "extensions": {"VRMC_vrm": {}}
        });
        let glb = gltf::binary::Glb {
            header: gltf::binary::Header {
                magic: *b"glTF",
                version: 2,
                length: 0,
            },
            json: serde_json::to_vec(&json).unwrap().into(),
            bin: Some(bin.into()),
        };
        let file = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
        std::fs::write(file.path(), glb.to_vec().unwrap()).unwrap();
        Engine::load(file.path()).unwrap()
    }

    fn rasterize_positions(positions: &[[f32; 3]], width: u32, height: u32) -> RasterTarget {
        let engine = engine_with_positions(positions);
        let mut target = RasterTarget::new(width, height);
        rasterize(
            &mut target,
            &engine,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &Camera::default(),
        );
        target
    }

    fn assert_cleared(target: &RasterTarget) {
        assert!(
            target.pixels.iter().all(|&p| p == 0),
            "degenerate/clipped geometry must not write colour: {:?}",
            target.pixels
        );
        assert!(
            target.depth.iter().all(|d| d.is_infinite()),
            "degenerate/clipped geometry must not write depth: {:?}",
            target.depth
        );
    }

    #[test]
    fn degenerate_collinear_triangle_leaves_target_cleared() {
        // All three vertices project onto one horizontal screen line (area 0).
        let target =
            rasterize_positions(&[[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [1.0, 0.0, 0.0]], 8, 8);
        assert_cleared(&target);
    }

    #[test]
    fn empty_vertex_slice_leaves_target_cleared() {
        let file = tempfile::Builder::new().suffix(".gltf").tempfile().unwrap();
        std::fs::write(file.path(), br#"{"asset":{"version":"2.0"}}"#).unwrap();
        let empty = Engine::load(file.path()).expect("load mesh-free glTF");
        assert_eq!(empty.primitive_count(), 0);
        let pair = engine_with_positions(&[[0.0, 0.0, 0.0], [1.0, 1.0, 0.0]]);
        assert_eq!(pair.primitive_count(), 1);
        let visible =
            engine_with_positions(&[[0.25, 0.25, 0.0], [1.25, 0.25, 0.0], [0.25, 1.25, 0.0]]);
        let mut target = RasterTarget::new(8, 8);
        let camera = Camera::default();
        let unmapped = HashMap::new();
        let covered = 3 * 8 + 4;
        for (case, engine) in [("no meshes", &empty), ("two vertices", &pair)] {
            rasterize(&mut target, &visible, &[], &unmapped, &unmapped, &camera);
            assert_eq!(target.pixels[covered * 4 + 3], 255, "before {case}");
            assert_eq!(target.depth[covered], 0.0, "before {case}");

            rasterize(&mut target, engine, &[], &unmapped, &unmapped, &camera);
            assert_eq!(target.pixels, [0; 256], "stale color after {case}");
            assert_eq!(
                target.depth,
                [f32::INFINITY; 64],
                "stale depth after {case}"
            );
            assert_cleared(&target);
        }
    }

    #[test]
    fn fully_out_of_bounds_triangle_is_clipped() {
        // Projected far past the top-right corner: the clamped bounding box
        // is empty (min > max), so nothing may be written (or panic).
        let target = rasterize_positions(
            &[
                [100.0, 100.0, 0.0],
                [101.0, 100.0, 0.0],
                [100.0, 101.0, 0.0],
            ],
            8,
            8,
        );
        assert_cleared(&target);
        assert_eq!((target.width, target.height), (8, 8));
        assert_eq!(target.pixels, [0; 256]);
        assert_eq!(target.depth, [f32::INFINITY; 64]);

        // Translate the same triangle so pixel (4, 3) samples strictly inside it.
        let visible = rasterize_positions(
            &[[0.25, 0.25, 0.0], [1.25, 0.25, 0.0], [0.25, 1.25, 0.0]],
            8,
            8,
        );
        let covered = 3 * 8 + 4;
        assert_ne!(&visible.pixels[covered * 4..covered * 4 + 4], &[0; 4]);
        assert!(visible.depth[covered].is_finite());
    }

    #[test]
    fn partially_visible_triangle_only_writes_in_bounds_pixels() {
        // Screen x in [-6, 4], y in [3, 5] on an 8x8 target: only the left
        // portion is visible; pixels right of x=4 or above y=3 stay cleared.
        let target = rasterize_positions(
            &[[-10.0, -1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 1.0, 0.0]],
            8,
            8,
        );
        let px = |x: usize, y: usize| -> [u8; 4] {
            let o = (y * 8 + x) * 4;
            target.pixels[o..o + 4].try_into().unwrap()
        };
        assert_ne!(px(0, 4), [0, 0, 0, 0], "visible corner must be shaded");
        assert_eq!(
            px(7, 4),
            [0, 0, 0, 0],
            "right of the triangle must stay clear"
        );
        assert_eq!(px(0, 0), [0, 0, 0, 0], "above the triangle must stay clear");
        assert!(
            target.depth.iter().all(|d| !d.is_nan()),
            "clipped rasterisation must not produce NaN depth"
        );
    }

    fn shade_params() -> shading::MToonParams {
        shading::MToonParams {
            base_color: [1.0, 1.0, 1.0, 1.0],
            shade_color: [0.5, 0.5, 0.5, 1.0],
            toon_shades: vec![0.0, 1.0],
            ..shading::MToonParams::default()
        }
    }

    fn sample_with_normal(normal: [f32; 3]) -> Sample {
        Sample {
            u: 0.0,
            v: 0.0,
            normal,
            depth: 0.0,
        }
    }

    #[test]
    fn zero_normal_falls_back_to_plus_z_shading() {
        // normalize() degenerates to +z, so a zero normal shades exactly like
        // an explicit +z normal (N.L = 0.6965.. -> rgb 0.8482.. -> 216).
        let p = shade_params();
        let zero = shade_fragment(
            Some(&p),
            &sample_with_normal([0.0, 0.0, 0.0]),
            [1.0, 1.0, 1.0, 1.0],
        );
        let plus_z = shade_fragment(
            Some(&p),
            &sample_with_normal([0.0, 0.0, 1.0]),
            [1.0, 1.0, 1.0, 1.0],
        );
        assert_eq!(zero, plus_z);
        assert_eq!(zero, [216, 216, 216, 255]);
    }

    #[test]
    fn shade_fragment_clamps_overbright_and_out_of_range_colours() {
        let mut p = shade_params();
        p.emissive = [2.0, 2.0, 2.0];
        // Fully lit (normal == light direction): rgb = base + emissive > 1,
        // alpha 2.0 > 1; to_rgba must clamp every channel to 255.
        let out = shade_fragment(
            Some(&p),
            &sample_with_normal([-0.4, 0.6, 0.7]),
            [1.0, 1.0, 1.0, 2.0],
        );
        assert_eq!(out, [255, 255, 255, 255]);

        // The no-params branch goes straight through to_rgba's clamping too.
        let bare = shade_fragment(
            None,
            &sample_with_normal([0.0, 0.0, 1.0]),
            [2.0, -1.0, 0.5, 2.0],
        );
        assert_eq!(bare, [255, 0, 128, 255]);
    }

    #[test]
    fn ramp_empty_single_and_three_level_via_shade_fragment() {
        // ramp() is private to `shading`, so exercise its branches through
        // shade_fragment with a +z normal (N.L = 0.696526..).
        let sample = sample_with_normal([0.0, 0.0, 1.0]);
        let white = [1.0, 1.0, 1.0, 1.0];

        // Empty ramp -> ramp() = 0 -> shade = 1 -> rgb = shade_color * base.
        let mut p = shade_params();
        p.toon_shades = Vec::new();
        assert_eq!(
            shade_fragment(Some(&p), &sample, white),
            [128, 128, 128, 255]
        );

        // Single level 0.25 -> shade = 0.75 -> rgb = 0.25 + 0.5 * 0.75 = 0.625.
        let mut p = shade_params();
        p.toon_shades = vec![0.25];
        assert_eq!(
            shade_fragment(Some(&p), &sample, white),
            [159, 159, 159, 255]
        );

        // Three non-uniform levels [0, 0.2, 1]: t = 0.696526.. interpolates
        // between levels 1 and 2 -> ramp = 0.51444.., rgb = 0.75722.. -> 193.
        let mut p = shade_params();
        p.toon_shades = vec![0.0, 0.2, 1.0];
        assert_eq!(
            shade_fragment(Some(&p), &sample, white),
            [193, 193, 193, 255]
        );
    }
}
