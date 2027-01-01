// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the public `contract::raster` exports.
//!
//! Covers raster pixel blending/clipping/bounds, zero/empty surfaces,
//! out-of-bounds coordinates, and deterministic RGBA output.

use anima_render::raster::{rasterize_primitive, sample_base_color, to_rgba};
use anima_render::raster::{Camera, Image, RasterTarget, Sample};

fn indices(ids: &[u32]) -> Vec<u8> {
    ids.iter().flat_map(|i| i.to_le_bytes()).collect()
}

fn px(t: &RasterTarget, x: usize, y: usize) -> [u8; 4] {
    let o = (y * t.width as usize + x) * 4;
    [
        t.pixels[o],
        t.pixels[o + 1],
        t.pixels[o + 2],
        t.pixels[o + 3],
    ]
}

fn sample(u: f32, v: f32, depth: f32) -> Sample {
    Sample {
        u,
        v,
        normal: [0.0, 0.0, 1.0],
        depth,
    }
}

/// Triangle (-2,2),(2,2),(-2,-2) on a 4x4 target with the default camera
/// covers pixel (0,0) and nothing at (3,3).
fn tri(depths: [f32; 3]) -> impl Fn(usize) -> ([f32; 3], Sample) {
    move |i| {
        let pos = [[-2.0, 2.0, 0.0], [2.0, 2.0, 0.0], [-2.0, -2.0, 0.0]][i];
        let us = [0.0f32, 1.0, 0.0][i];
        (
            pos,
            Sample {
                u: us,
                v: 0.0,
                normal: [0.0, 0.0, 1.0],
                depth: depths[i],
            },
        )
    }
}

/// Zero/empty surfaces: zero-filled `new`, `with_pixels` round trip, zero-sized
/// images, and the tight-packing assertion.
#[test]
fn image_zero_and_packed_round_trip() {
    let img = Image::new(2, 3);
    assert_eq!(img.width, 2);
    assert_eq!(img.height, 3);
    assert_eq!(img.pixels, vec![0u8; 24]);

    let img = img.with_pixels(vec![7u8; 24]);
    assert_eq!(img.pixels, vec![7u8; 24]);

    // Zero-sized surfaces are valid.
    assert!(Image::new(0, 5).pixels.is_empty());
    assert!(Image::new(5, 0).pixels.is_empty());
    assert!(Image::new(0, 0).pixels.is_empty());

    // Wrong pixel count panics (tight RGBA8 packing).
    let result = std::panic::catch_unwind(|| {
        Image::new(2, 2).with_pixels(vec![0u8; 15]);
    });
    assert!(result.is_err());
}

/// Zero/empty surfaces: `RasterTarget::new` clears colour and depth, `clear`
/// resets both, and `into_image` preserves dimensions.
#[test]
fn raster_target_clear_into_image_dimensions() {
    let mut t = RasterTarget::new(2, 2);
    assert_eq!(t.pixels, vec![0u8; 16]);
    assert!(t.depth.iter().all(|d| *d == f32::INFINITY));
    assert_eq!((t.width, t.height), (2, 2));

    t.pixels[0] = 99;
    t.depth[1] = 0.25;
    t.clear();
    assert_eq!(t.pixels, vec![0u8; 16]);
    assert!(t.depth.iter().all(|d| *d == f32::INFINITY));

    let img = t.into_image();
    assert_eq!((img.width, img.height, img.pixels.len()), (2, 2, 16));
    assert_eq!(img.pixels, vec![0u8; 16]);
}

/// Deterministic RGBA output: clamping at 0.0/1.0 and round-to-nearest
/// at half-way and sub-half boundaries.
#[test]
fn to_rgba_boundary_and_rounding() {
    // Exact clamps.
    assert_eq!(to_rgba([-1.0, 2.0, 0.0, 1.0]), [0, 255, 0, 255]);
    // Half rounds up; sub-half rounds down.
    assert_eq!(to_rgba([0.5, 0.5, 0.249, 0.75]), [128, 128, 63, 191]);
    // Tiny values round to zero; just-below-1 rounds to 255.
    assert_eq!(to_rgba([0.001, 0.999, 0.0, 1.0]), [0, 255, 0, 255]);
    // Intermediate values map linearly.
    assert_eq!(to_rgba([0.25, 0.0, 0.0, 0.0]), [64, 0, 0, 0]);
}

/// Pixel blending/clipping/bounds: wrapped UV selects texels deterministically,
/// missing/`None` pages pass `factor` through unchanged.
#[test]
fn sample_base_color_wrap_and_missing() {
    // 2x1 page: texel0 = (255,0,0,255), texel1 = (0,255,0,128).
    let img = Image::new(2, 1).with_pixels(vec![255, 0, 0, 255, 0, 255, 0, 128]);
    let pages = vec![img];
    let factor = [0.5, 0.5, 1.0, 1.0];
    let s = sample(0.0, 0.0, 0.0);

    // u in [0, 0.5) -> texel0.
    assert_eq!(
        sample_base_color(&pages, Some(0), factor, &sample(0.1, 0.0, 0.0)),
        [0.5, 0.0, 0.0, 1.0]
    );
    // Positive wrap: u=1.1 -> 0.1 -> texel0.
    assert_eq!(
        sample_base_color(&pages, Some(0), factor, &sample(1.1, 0.0, 0.0)),
        [0.5, 0.0, 0.0, 1.0]
    );
    // Negative wrap: u=-0.4 -> 0.6 -> texel1.
    let c = sample_base_color(&pages, Some(0), factor, &sample(-0.4, 0.0, 0.0));
    assert_eq!(c[0], 0.0);
    assert!((c[1] - 0.5).abs() < 1e-6);
    assert!((c[3] - 128.0 / 255.0).abs() < 1e-6);

    // Missing page and None page both return factor unchanged.
    assert_eq!(sample_base_color(&pages, Some(9), factor, &s), factor);
    assert_eq!(sample_base_color(&pages, None, factor, &s), factor);
    assert_eq!(sample_base_color(&[], Some(0), factor, &s), factor);
}

/// Out-of-bounds coordinates: OOB indices, degenerate/collinear triangles,
/// empty indices, trailing partial bytes, and vertex_count = 0 all draw
/// nothing and never panic.
#[test]
fn rasterize_oob_and_degenerate_inputs() {
    let cam = Camera::default();

    // Out-of-bounds index.
    let mut t = RasterTarget::new(4, 4);
    rasterize_primitive(
        &mut t,
        3,
        &indices(&[0, 1, 99]),
        &cam,
        tri([0.5; 3]),
        &|_| [1, 1, 1, 255],
    );
    assert!(t.pixels.iter().all(|p| *p == 0));

    // Degenerate (collinear / repeated) triangle.
    let flat = |i: usize| {
        let pos = [-2.0 + i as f32, 0.0, 0.0];
        (
            pos,
            Sample {
                u: 0.0,
                v: 0.0,
                normal: [0.0, 0.0, 1.0],
                depth: 0.5,
            },
        )
    };
    let mut t = RasterTarget::new(4, 4);
    rasterize_primitive(&mut t, 3, &indices(&[0, 1, 2]), &cam, flat, &|_| {
        [1, 1, 1, 255]
    });
    assert!(t.pixels.iter().all(|p| *p == 0));

    // Empty indices.
    let mut t = RasterTarget::new(4, 4);
    rasterize_primitive(&mut t, 3, &[], &cam, tri([0.5; 3]), &|_| [1, 1, 1, 255]);
    assert!(t.pixels.iter().all(|p| *p == 0));

    // Trailing bytes that do not form a full u32 / triangle.
    let mut partial = indices(&[0, 1]);
    partial.extend([9, 9]);
    let mut t = RasterTarget::new(4, 4);
    rasterize_primitive(&mut t, 3, &partial, &cam, tri([0.5; 3]), &|_| {
        [1, 1, 1, 255]
    });
    assert!(t.pixels.iter().all(|p| *p == 0));

    // vertex_count = 0 with an index buffer must not panic or draw.
    let mut t = RasterTarget::new(4, 4);
    rasterize_primitive(
        &mut t,
        0,
        &indices(&[0, 1, 2]),
        &cam,
        tri([0.5; 3]),
        &|_| [1, 1, 1, 255],
    );
    assert!(t.pixels.iter().all(|p| *p == 0));
}

/// Blending/clipping/bounds: depth test (nearer wins, farther and equal lose)
/// and off-screen clipping (no draw, no panic).
#[test]
fn rasterize_depth_and_offscreen_clipping() {
    let cam = Camera::default();

    // Nearer depth wins.
    let mut t = RasterTarget::new(4, 4);
    rasterize_primitive(
        &mut t,
        3,
        &indices(&[0, 1, 2]),
        &cam,
        tri([0.5, 0.5, 0.5]),
        &|_| [255, 0, 0, 255],
    );
    rasterize_primitive(
        &mut t,
        3,
        &indices(&[0, 1, 2]),
        &cam,
        tri([0.1, 0.1, 0.1]),
        &|_| [0, 255, 0, 255],
    );
    assert_eq!(px(&t, 0, 0), [0, 255, 0, 255]);
    assert!((t.depth[0] - 0.1).abs() < 1e-6);

    // Farther depth loses.
    let mut t = RasterTarget::new(4, 4);
    rasterize_primitive(
        &mut t,
        3,
        &indices(&[0, 1, 2]),
        &cam,
        tri([0.5, 0.5, 0.5]),
        &|_| [255, 0, 0, 255],
    );
    rasterize_primitive(
        &mut t,
        3,
        &indices(&[0, 1, 2]),
        &cam,
        tri([0.9, 0.9, 0.9]),
        &|_| [0, 0, 255, 255],
    );
    assert_eq!(px(&t, 0, 0), [255, 0, 0, 255]);

    // Equal depth loses (>= test).
    let mut t = RasterTarget::new(4, 4);
    rasterize_primitive(
        &mut t,
        3,
        &indices(&[0, 1, 2]),
        &cam,
        tri([0.5, 0.5, 0.5]),
        &|_| [255, 0, 0, 255],
    );
    rasterize_primitive(
        &mut t,
        3,
        &indices(&[0, 1, 2]),
        &cam,
        tri([0.5, 0.5, 0.5]),
        &|_| [0, 255, 0, 255],
    );
    assert_eq!(px(&t, 0, 0), [255, 0, 0, 255]);

    // Fully off-screen triangle: no draw, no panic.
    let off = |i: usize| {
        let pos = [100.0 + i as f32, 100.0, 0.0];
        (pos, sample(0.0, 0.0, 0.5))
    };
    let mut t = RasterTarget::new(4, 4);
    rasterize_primitive(&mut t, 3, &indices(&[0, 1, 2]), &cam, off, &|_| {
        [5, 5, 5, 255]
    });
    assert!(t.pixels.iter().all(|p| *p == 0));
    assert!(t.depth.iter().all(|d| *d == f32::INFINITY));
}
