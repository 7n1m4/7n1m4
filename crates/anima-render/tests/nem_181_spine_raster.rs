// SPDX-License-Identifier: MIT
//! Deterministic edge-case integration tests for the public `spine_native::raster`
//! exports of `anima_render`.
//!
//! Only the exact public API surface is exercised:
//! `SpineRasterVertex`, `SpineRasterDraw`, `AnimaSpineRaster`, and the
//! `anima_spine_raster_*` C ABI functions. No private internals are referenced.

use std::ffi::CString;
use std::ptr;

use anima_render::spine_native::raster::{
    AnimaSpineRaster, SpineRasterDraw, SpineRasterVertex,
    anima_spine_raster_create_from_dir, anima_spine_raster_create_from_zip,
    anima_spine_raster_output, anima_spine_raster_render,
    anima_spine_raster_set_render_scale, anima_spine_raster_destroy,
};
use tempfile::TempDir;

fn output_wh(raster: *mut AnimaSpineRaster) -> (u32, u32) {
    let mut w = 0u32;
    let mut h = 0u32;
    unsafe {
        anima_spine_raster_output(
            raster as *const AnimaSpineRaster,
            &mut w,
            &mut h,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    (w, h)
}

fn output_pixels(raster: *mut AnimaSpineRaster) -> (u32, u32, Vec<u8>) {
    let mut w = 0u32;
    let mut h = 0u32;
    let mut pixels_ptr: *const u8 = ptr::null_mut();
    let mut len = 0usize;
    assert_eq!(
        unsafe {
            anima_spine_raster_output(
                raster as *const AnimaSpineRaster,
                &mut w,
                &mut h,
                &mut pixels_ptr,
                &mut len,
            )
        },
        0,
        "output should succeed on a live raster"
    );
    let pixels = unsafe { std::slice::from_raw_parts(pixels_ptr, len).to_vec() };
    (w, h, pixels)
}

fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let o = ((y * width + x) * 4) as usize;
    [pixels[o], pixels[o + 1], pixels[o + 2], pixels[o + 3]]
}

#[test]
fn create_from_zip_null_and_empty_return_null() {
    assert!(
        unsafe { anima_spine_raster_create_from_zip(ptr::null::<u8>(), 0, 1.0) }.is_null(),
        "null bytes returns null"
    );
    assert!(
        unsafe { anima_spine_raster_create_from_zip(ptr::null::<u8>(), 10, 1.0) }.is_null(),
        "null bytes with nonzero len returns null"
    );
    assert!(
        unsafe { anima_spine_raster_create_from_zip(ptr::null::<u8>(), 0, 1.0) }.is_null(),
        "zero-length non-null bytes returns null"
    );
}

#[test]
fn create_from_zip_corrupt_bytes_degrades_to_rasterizer() {
    let garbage: Vec<u8> = (0u8..=255).cycle().take(1024).collect();
    let raster = unsafe {
        anima_spine_raster_create_from_zip(garbage.as_ptr(), garbage.len(), 1.0)
    };
    assert!(
        !raster.is_null(),
        "corrupt archive degrades to white-fallback rasterizer instead of failing"
    );
    let (w, h) = output_wh(raster);
    assert_eq!((w, h), (512, 512), "default scale 1.0 yields 512x512 output");
    unsafe { anima_spine_raster_destroy(raster) };
}

#[test]
fn create_from_dir_null_asset_path_returns_null() {
    assert!(
        unsafe {
            anima_spine_raster_create_from_dir(ptr::null(), ptr::null(), 0, 1.0)
        }
        .is_null(),
        "null asset path returns null"
    );
}

#[test]
fn set_render_scale_changes_size_and_is_safe_on_null() {
    let tmp = TempDir::new().expect("temp dir");
    let cpath = CString::new(tmp.path().to_str().expect("utf8 path")).expect("cstring");
    let raster = unsafe {
        anima_spine_raster_create_from_dir(cpath.as_ptr(), ptr::null(), 0, 1.0)
    };
    assert!(!raster.is_null());
    assert_eq!(output_wh(raster), (512, 512), "scale 1.0 -> 512x512");

    // Scaling up to 2.0 -> 1024x1024.
    unsafe { anima_spine_raster_set_render_scale(raster, 2.0) };
    assert_eq!(output_wh(raster), (1024, 1024), "scale 2.0 -> 1024x1024");

    // Non-finite scales are ignored: size stays 1024x1024.
    unsafe { anima_spine_raster_set_render_scale(raster, f32::NAN) };
    assert_eq!(output_wh(raster), (1024, 1024), "non-finite scale is ignored");
    unsafe { anima_spine_raster_set_render_scale(raster, f32::INFINITY) };
    assert_eq!(output_wh(raster), (1024, 1024), "infinite scale is ignored");

    // Safe on null.
    unsafe { anima_spine_raster_set_render_scale(ptr::null_mut(), 2.0) };

    unsafe { anima_spine_raster_destroy(raster) };
    drop(tmp);
}

#[test]
fn output_on_null_returns_one() {
    let mut w = 999u32;
    let mut h = 999u32;
    let mut pixels_ptr: *const u8 = ptr::null_mut();
    let mut len = 999usize;
    let rc = unsafe {
        anima_spine_raster_output(
            ptr::null(),
            &mut w,
            &mut h,
            &mut pixels_ptr,
            &mut len,
        )
    };
    assert_eq!(rc, 1, "null raster reports failure via return code 1");
}

#[test]
fn render_null_raster_is_noop() {
    let tmp = TempDir::new().expect("temp dir");
    let cpath = CString::new(tmp.path().to_str().expect("utf8 path")).expect("cstring");
    let raster =
        unsafe { anima_spine_raster_create_from_dir(cpath.as_ptr(), ptr::null(), 0, 0.125) };
    assert!(!raster.is_null());

    // Paint a white triangle on a separate live target before either null call.
    let vertices = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0)].map(|(x, y)| SpineRasterVertex {
        x,
        y,
        z: 0.0,
        u: (x + 1.0) * 0.5,
        v: (y + 1.0) * 0.5,
    });
    let indices: [u32; 3] = [0, 1, 2];
    let paint = SpineRasterDraw {
        alpha: 1.0,
        vertex_count: 3,
        index_count: 3,
        ..Default::default()
    };
    unsafe {
        anima_spine_raster_render(raster, vertices.as_ptr(), 3, indices.as_ptr(), 3, &paint, 1)
    };
    let before = output_pixels(raster);
    assert_eq!(pixel(&before.2, before.0, 16, 48), [255; 4]);
    assert_eq!(pixel(&before.2, before.0, 48, 16), [0; 4]);

    let v = SpineRasterVertex::default();
    let draw = SpineRasterDraw::default();
    // Must not panic even with non-null geometry slices; null raster is a no-op.
    unsafe { anima_spine_raster_render(ptr::null_mut(), &v, 1, indices.as_ptr(), 3, &draw, 1) };
    assert_eq!(v, SpineRasterVertex::default());
    assert_eq!(indices, [0, 1, 2]);
    assert_eq!(draw, SpineRasterDraw::default());
    assert!(
        output_pixels(raster) == before,
        "null render changed the live frame"
    );

    // A valid draw at half opacity would visibly replace the control if misdirected.
    let mut sentinels = vertices;
    let mut order = [2, 0, 1];
    let mut draws = [SpineRasterDraw {
        alpha: 0.5,
        ..paint
    }];
    let inputs = (sentinels, order, draws);
    unsafe {
        anima_spine_raster_render(
            ptr::null_mut(),
            sentinels.as_mut_ptr(),
            3,
            order.as_mut_ptr(),
            3,
            draws.as_mut_ptr(),
            1,
        )
    };
    let after = output_pixels(raster);
    unsafe { anima_spine_raster_destroy(raster) };
    assert_eq!((sentinels, order, draws), inputs);
    assert!(
        after == before,
        "null triangle render changed the live frame"
    );
}

#[test]
fn render_zero_counts_clears_to_transparent() {
    let tmp = TempDir::new().expect("temp dir");
    let cpath = CString::new(tmp.path().to_str().expect("utf8 path")).expect("cstring");
    let raster = unsafe {
        anima_spine_raster_create_from_dir(cpath.as_ptr(), ptr::null(), 0, 1.0)
    };
    assert!(!raster.is_null());

    // Zero counts: output is cleared to transparent black.
    unsafe {
        anima_spine_raster_render(raster, ptr::null(), 0, ptr::null(), 0, ptr::null(), 0);
    }
    let (_, _, pixels) = output_pixels(raster);
    assert!(
        pixels.iter().all(|&b| b == 0),
        "zero-count render is fully transparent"
    );

    unsafe { anima_spine_raster_destroy(raster) };
    drop(tmp);
}

#[test]
fn render_triangle_paints_white_fallback_silhouette() {
    // Empty page list -> every draw samples the solid-white fallback.
    let tmp = TempDir::new().expect("temp dir");
    let cpath = CString::new(tmp.path().to_str().expect("utf8 path")).expect("cstring");
    let raster = unsafe {
        anima_spine_raster_create_from_dir(cpath.as_ptr(), ptr::null(), 0, 1.0)
    };
    assert!(!raster.is_null());

    // Large right triangle covering the bottom-left half of the output.
    let vertices = [
        SpineRasterVertex {
            x: -10.0,
            y: -10.0,
            z: 0.0,
            u: 0.0,
            v: 0.0,
        },
        SpineRasterVertex {
            x: 10.0,
            y: -10.0,
            z: 0.0,
            u: 1.0,
            v: 0.0,
        },
        SpineRasterVertex {
            x: -10.0,
            y: 10.0,
            z: 0.0,
            u: 0.0,
            v: 1.0,
        },
    ];
    let indices: [u32; 3] = [0, 1, 2];
    let draws = [SpineRasterDraw {
        page: 0,
        blend: 0,
        alpha: 1.0,
        vertex_offset: 0,
        vertex_count: 3,
        index_offset: 0,
        index_count: 3,
    }];

    unsafe {
        anima_spine_raster_render(
            raster,
            vertices.as_ptr(),
            3,
            indices.as_ptr(),
            3,
            draws.as_ptr(),
            1,
        )
    };

    let (w, h, pixels) = output_pixels(raster);
    assert_eq!((w, h), (512, 512));

    // Pixel (100, 400): deep inside the triangle -> opaque white.
    assert_eq!(
        pixel(&pixels, w, 100, 400),
        [255, 255, 255, 255],
        "inside triangle paints opaque white fallback"
    );
    // Pixel (400, 100): outside the triangle -> transparent black.
    assert_eq!(
        pixel(&pixels, w, 400, 100),
        [0, 0, 0, 0],
        "outside triangle stays transparent"
    );

    unsafe { anima_spine_raster_destroy(raster) };
    drop(tmp);
}

#[test]
fn render_does_not_persist_between_frames() {
    let tmp = TempDir::new().expect("temp dir");
    let cpath = CString::new(tmp.path().to_str().expect("utf8 path")).expect("cstring");
    let raster = unsafe {
        anima_spine_raster_create_from_dir(cpath.as_ptr(), ptr::null(), 0, 1.0)
    };
    assert!(!raster.is_null());

    let vertices = [
        SpineRasterVertex {
            x: -10.0,
            y: -10.0,
            z: 0.0,
            u: 0.0,
            v: 0.0,
        },
        SpineRasterVertex {
            x: 10.0,
            y: -10.0,
            z: 0.0,
            u: 1.0,
            v: 0.0,
        },
        SpineRasterVertex {
            x: -10.0,
            y: 10.0,
            z: 0.0,
            u: 0.0,
            v: 1.0,
        },
    ];
    let indices: [u32; 3] = [0, 1, 2];
    let draws = [SpineRasterDraw {
        page: 0,
        blend: 0,
        alpha: 1.0,
        vertex_offset: 0,
        vertex_count: 3,
        index_offset: 0,
        index_count: 3,
    }];

    // Frame 1: paint a white triangle.
    unsafe {
        anima_spine_raster_render(
            raster,
            vertices.as_ptr(),
            3,
            indices.as_ptr(),
            3,
            draws.as_ptr(),
            1,
        )
    };
    let (w, _, pixels1) = output_pixels(raster);
    assert_eq!(
        pixel(&pixels1, w, 100, 400),
        [255, 255, 255, 255],
        "frame 1 paints white inside triangle"
    );

    // Frame 2: zero counts -> output cleared, previous frame not persisted.
    unsafe {
        anima_spine_raster_render(raster, ptr::null(), 0, ptr::null(), 0, ptr::null(), 0);
    }
    let (_, _, pixels2) = output_pixels(raster);
    assert_eq!(
        pixel(&pixels2, w, 100, 400),
        [0, 0, 0, 0],
        "frame 2 clears previous frame"
    );
    assert!(
        pixels2.iter().all(|&b| b == 0),
        "frame 2 output is fully transparent"
    );

    unsafe { anima_spine_raster_destroy(raster) };
    drop(tmp);
}
