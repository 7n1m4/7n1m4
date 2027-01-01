// SPDX-License-Identifier: MIT
//! Deterministic edge-case integration tests for `anima_render`'s public
//! `mmd_native::raster` exports, exercised through the crate root.
//!
//! Covers [`shade_fragment`] boundary behaviour, alpha handling, and
//! parameter irrelevance, plus [`sample_base_color`] page-selection and
//! UV-wrapping edge cases.

use anima_mmd::RestPoseMaterial;
use anima_render::mmd_native::raster::shade_fragment;
use anima_render::raster::sample_base_color;
use anima_render::raster::{Image, Sample};

fn material(base: [f32; 4], shade: [f32; 4]) -> RestPoseMaterial {
    RestPoseMaterial {
        name: "edge".to_string(),
        name_global: String::new(),
        base_color: base,
        shade_color: shade,
        texture_index: -1,
        texture: None,
    }
}

fn sample_at(normal: [f32; 3], u: f32, v: f32, depth: f32) -> Sample {
    Sample {
        u,
        v,
        normal,
        depth,
    }
}

/// Unit normal whose dot with [`shade_fragment`]'s key light
/// (`normalize([-0.4, 0.6, 0.7])`) is `dot`.
fn normal_with_n_dot_l(dot: f32) -> [f32; 3] {
    let len: f32 = (0.16_f32 + 0.36 + 0.49).sqrt();
    let light = [-0.4 / len, 0.6 / len, 0.7 / len];
    let perp_raw = [light[1], -light[0], 0.0];
    let perp_len = (perp_raw[0] * perp_raw[0] + perp_raw[1] * perp_raw[1]).sqrt();
    let perp = [perp_raw[0] / perp_len, perp_raw[1] / perp_len, 0.0];
    let side = (1.0 - dot * dot).sqrt();
    [
        dot * light[0] + side * perp[0],
        dot * light[1] + side * perp[1],
        dot * light[2] + side * perp[2],
    ]
}

/// N·L == 0.5 exactly: the `>=` comparison takes the lit band.
#[test]
fn shade_fragment_exact_half_step_is_lit() {
    let m = material([1.0, 1.0, 1.0, 1.0], [0.5, 0.5, 0.5, 1.0]);
    let out = shade_fragment(
        Some(&m),
        &sample_at(normal_with_n_dot_l(0.5), 0.0, 0.0, 0.0),
        [1.0, 1.0, 1.0, 1.0],
    );
    assert_eq!(out, [255, 255, 255, 255], "N·L == 0.5 is lit");
}

/// Normal pointing exactly at the key light (N·L == 1.0) is full bright.
#[test]
fn shade_fragment_normal_at_key_light_is_full_bright() {
    let m = material([1.0, 1.0, 1.0, 1.0], [0.0, 0.0, 0.0, 0.0]);
    let len: f32 = (0.16_f32 + 0.36 + 0.49).sqrt();
    let normal = [-0.4 / len, 0.6 / len, 0.7 / len];
    let out = shade_fragment(
        Some(&m),
        &sample_at(normal, 0.0, 0.0, 0.0),
        [1.0, 1.0, 1.0, 1.0],
    );
    assert_eq!(out, [255, 255, 255, 255], "N·L == 1.0 is full bright");
}

/// `u`, `v`, and `depth` do not affect shading output at all.
#[test]
fn shade_fragment_depth_and_uv_do_not_affect_output() {
    let m = material([1.0, 0.0, 0.0, 1.0], [0.5, 0.5, 0.5, 1.0]);
    let base = [1.0, 0.0, 0.0, 1.0];
    let normal = [0.0, 0.0, -1.0]; // away from key light → shade band
    let a = shade_fragment(Some(&m), &sample_at(normal, 0.1, 0.2, 0.5), base);
    let b = shade_fragment(Some(&m), &sample_at(normal, -3.7, 9.3, -12.0), base);
    assert_eq!(a, b, "u/v/depth must not change shading");
    assert_eq!(a, [128, 0, 0, 255]);
}

/// Base alpha of 0.0 produces a fully transparent fragment even when lit.
#[test]
fn shade_fragment_base_alpha_zero_passes_through() {
    let m = material([1.0, 1.0, 1.0, 0.0], [0.5, 0.5, 0.5, 1.0]);
    let out = shade_fragment(
        Some(&m),
        &sample_at([0.0, 0.0, 1.0], 0.0, 0.0, 0.0),
        [1.0, 1.0, 1.0, 0.0],
    );
    assert_eq!(
        out,
        [255, 255, 255, 0],
        "lit with alpha 0 → transparent white"
    );
}

/// `shade_color` alpha is ignored; alpha always comes from `base`.
#[test]
fn shade_fragment_shade_color_alpha_is_ignored() {
    let m = material([1.0, 1.0, 1.0, 0.25], [0.5, 0.5, 0.5, 0.9]);
    let out = shade_fragment(
        Some(&m),
        &sample_at([0.0, 0.0, -1.0], 0.0, 0.0, 0.0),
        [1.0, 1.0, 1.0, 0.25],
    );
    assert_eq!(out, [128, 128, 128, 64], "alpha from base, not shade_color");
}

/// `None` page passes `factor` through unchanged.
#[test]
fn sample_base_color_none_page_passthrough() {
    let sample = sample_at([0.0, 0.0, 1.0], 0.3, 0.7, 0.0);
    let factor = [0.5, 0.25, 0.75, 1.0];
    assert_eq!(
        sample_base_color(&[], None, factor, &sample),
        factor,
        "None page returns factor unchanged"
    );
}

/// Page index beyond `pages.len()` passes `factor` through unchanged.
#[test]
fn sample_base_color_out_of_range_page_passthrough() {
    let page = Image::new(4, 4);
    let sample = sample_at([0.0, 0.0, 1.0], 0.3, 0.7, 0.0);
    let factor = [0.5, 0.25, 0.75, 1.0];
    assert_eq!(
        sample_base_color(&[page], Some(5), factor, &sample),
        factor,
        "OOB page index returns factor unchanged"
    );
}

/// UV coordinates wrap via `rem_euclid`: values above 1.0 and below 0.0
/// select the correct wrapped texel.
#[test]
fn sample_base_color_uv_wrap_via_rem_euclid() {
    // 2x2 page: (0,0)=red, (1,0)=green, (0,1)=blue, (1,1)=yellow
    let make_page = || {
        Image::new(2, 2).with_pixels(vec![
            255, 0, 0, 255, // (0,0) red
            0, 255, 0, 255, // (1,0) green
            0, 0, 255, 255, // (0,1) blue
            255, 255, 0, 255, // (1,1) yellow
        ])
    };
    let factor = [1.0, 1.0, 1.0, 1.0];
    let sample = |u, v| sample_at([0.0, 0.0, 1.0], u, v, 0.0);

    assert_eq!(
        sample_base_color(&[make_page()], Some(0), factor, &sample(1.0, 0.0)),
        [1.0, 0.0, 0.0, 1.0],
        "u=1.0 wraps to texel x=0"
    );
    assert_eq!(
        sample_base_color(&[make_page()], Some(0), factor, &sample(1.5, 0.0)),
        [0.0, 1.0, 0.0, 1.0],
        "u=1.5 wraps to texel x=1"
    );
    assert_eq!(
        sample_base_color(&[make_page()], Some(0), factor, &sample(-0.25, 0.0)),
        [0.0, 1.0, 0.0, 1.0],
        "u=-0.25 wraps to texel x=1"
    );
    assert_eq!(
        sample_base_color(&[make_page()], Some(0), factor, &sample(-0.75, 0.0)),
        [1.0, 0.0, 0.0, 1.0],
        "u=-0.75 wraps to texel x=0"
    );
}

/// Empty `pages` vec with `Some(page)` passes `factor` through unchanged.
#[test]
fn sample_base_color_empty_pages_passthrough() {
    let sample = sample_at([0.0, 0.0, 1.0], 0.5, 0.5, 0.0);
    let factor = [0.25, 0.5, 0.75, 1.0];
    assert_eq!(
        sample_base_color(&[], Some(0), factor, &sample),
        factor,
        "empty pages with Some page returns factor unchanged"
    );
}
