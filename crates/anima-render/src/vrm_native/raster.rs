// SPDX-License-Identifier: GPL-3.0-or-later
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
/// `pages` are the decoded base-colour pages; `page_by_material` maps a glTF
/// material index to its page. Primitives with no material keep the default
/// white MToon material.
pub fn rasterize(
    target: &mut RasterTarget,
    engine: &Engine,
    pages: &[Image],
    page_by_material: &std::collections::HashMap<u32, u32>,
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
                shade_fragment(params, sample, base)
            },
        );
    }
}

/// MToon shading, kept in its own module so the maths is testable alone.
pub mod shading {
    use crate::contract::raster::{normalize, to_rgba, Sample};

    pub use crate::contract::raster::Sample as SampleAttrs;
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

        // Emissive adds directly.
        for c in 0..3 {
            rgb[c] += params.emissive[c];
        }

        // Rim: a soft edge term scaled by the material's rim mix.
        if params.rim_mix > 0.0 {
            let view = normalize([0.0, 0.0, 1.0]);
            let rim = (1.0 - (normal[0] * view[0] + normal[1] * view[1] + normal[2] * view[2]))
                .clamp(0.0, 1.0);
            let rim = rim * rim * params.rim_mix;
            for channel in &mut rgb {
                *channel += rim;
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

/// Re-export of the shared fragment sample, kept for existing callers.
pub use shading::SampleAttrs as RasterSample;
