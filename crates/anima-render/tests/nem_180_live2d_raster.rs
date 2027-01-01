// SPDX-License-Identifier: MIT
//! Deterministic edge-case integration tests for the public `raster`
//! exports of `anima_render` (CPU Live2D rasterizer), reached only
//! through [`anima_render::live2d_native::raster`] and
//! [`anima_render::live2d_native::model3::DecodedTexture`]. No private
//! helpers are touched and no `src/` file is modified.

use anima_render::live2d_native::model3::DecodedTexture;
use anima_render::live2d_native::raster::{
    rasterize, validate_drawable, BlendModeKind, CanvasMapping, RasterDrawable, OUTPUT_SIZE,
};

/// Solid 1x1 RGBA texture.
fn solid_texture(pixel: [u8; 4]) -> DecodedTexture {
    DecodedTexture {
        name: "solid.png".to_string(),
        width: 1,
        height: 1,
        rgba: vec![pixel[0], pixel[1], pixel[2], pixel[3]],
    }
}

/// Full-screen axis-aligned square in model space `[-1, 1]^2` that maps
/// edge-to-edge onto the 512 page under `mapping()`.
fn full_square(
    texture_index: i32,
    opacity: f32,
    constant_flags: u8,
    dynamic_flags: u8,
    render_order: i32,
) -> RasterDrawable {
    RasterDrawable {
        texture_index,
        render_order,
        opacity,
        constant_flags,
        dynamic_flags,
        masks: Vec::new(),
        positions: vec![-1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0],
        uvs: vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
        indices: vec![0, 1, 2, 0, 2, 3],
    }
}

/// Cubism canvas 512x512 px, origin at center, ppu 256 -> model span
/// [-1, 1] on both axes, fitting the page exactly.
fn mapping() -> CanvasMapping {
    CanvasMapping::new(512.0, 512.0, 256.0, 256.0, 256.0)
}

/// Read one RGBA pixel from a page.
fn pixel(frame: &[u8], x: usize, y: usize) -> [u8; 4] {
    let o = (y * OUTPUT_SIZE as usize + x) * 4;
    [frame[o], frame[o + 1], frame[o + 2], frame[o + 3]]
}

#[test]
fn empty_drawables_yields_clear_page() {
    let textures = vec![solid_texture([255, 0, 0, 255])];
    let frame = rasterize(&textures, mapping(), &[], false).unwrap();
    assert_eq!(frame.len(), OUTPUT_SIZE as usize * OUTPUT_SIZE as usize * 4);
    assert!(
        frame.iter().all(|&b| b == 0),
        "empty drawables page is fully transparent"
    );
}

#[test]
fn all_invisible_drawables_yield_clear_page() {
    let textures = vec![solid_texture([255, 0, 0, 255])];
    let hidden = full_square(0, 1.0, 0, 0, 0); // dynamic_flags bit0 clear -> invisible
    let frame = rasterize(&textures, mapping(), &[hidden], false).unwrap();
    assert_eq!(pixel(&frame, 256, 256), [0, 0, 0, 0]);
}

#[test]
fn opacity_clamps_to_valid_range() {
    let textures = vec![solid_texture([255, 0, 0, 255])];
    // Opacity above 1 clamps to full coverage: centre is opaque red.
    let over = full_square(0, 2.0, 0, 1, 0);
    let frame = rasterize(&textures, mapping(), &[over], false).unwrap();
    assert_eq!(
        pixel(&frame, 256, 256),
        [255, 0, 0, 255],
        "opacity > 1 clamps to opaque"
    );

    // Opacity below 0 clamps to transparent: centre stays clear.
    let under = full_square(0, -1.0, 0, 1, 0);
    let frame = rasterize(&textures, mapping(), &[under], false).unwrap();
    assert_eq!(
        pixel(&frame, 256, 256),
        [0, 0, 0, 0],
        "opacity < 0 clamps to transparent"
    );
}

#[test]
fn negative_texture_index_is_skipped() {
    let textures = vec![solid_texture([255, 0, 0, 255])];
    let missing = full_square(-1, 1.0, 0, 1, 0);
    let frame = rasterize(&textures, mapping(), &[missing], false).unwrap();
    assert_eq!(pixel(&frame, 256, 256), [0, 0, 0, 0]);
}

#[test]
fn out_of_bounds_mask_index_is_ignored_body_paints_fully() {
    let textures = vec![
        solid_texture([255, 0, 0, 255]),     // body: red
        solid_texture([255, 255, 255, 255]), // mask tex: white (unused, index OOB)
    ];
    let mut body = full_square(0, 1.0, 0, 1, 0);
    body.masks = vec![99]; // far past the drawable slice
    let frame = rasterize(&textures, mapping(), &[body], false).unwrap();
    // OOB mask reference is ignored: nothing clips the body.
    assert_eq!(pixel(&frame, 100, 256), [255, 0, 0, 255]);
    assert_eq!(pixel(&frame, 412, 256), [255, 0, 0, 255]);
}

#[test]
fn invisible_mask_drawable_yields_no_clipping() {
    let textures = vec![
        solid_texture([255, 0, 0, 255]),     // body: red
        solid_texture([255, 255, 255, 255]), // mask tex: white
    ];
    // Left-half mask cover, but the mask drawable itself is invisible.
    let mask = RasterDrawable {
        texture_index: 1,
        render_order: -1,
        opacity: 1.0,
        constant_flags: 0,
        dynamic_flags: 0, // invisible -> build_mask returns None
        masks: Vec::new(),
        positions: vec![-1.0, -1.0, 0.0, -1.0, 0.0, 1.0, -1.0, 1.0],
        uvs: vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
        indices: vec![0, 1, 2, 0, 2, 3],
    };
    let mut body = full_square(0, 1.0, 0, 1, 0);
    body.masks = vec![0];
    let frame = rasterize(&textures, mapping(), &[mask, body], false).unwrap();
    // No clipping applied: right half paints red too.
    assert_eq!(pixel(&frame, 100, 256), [255, 0, 0, 255]);
    assert_eq!(pixel(&frame, 412, 256), [255, 0, 0, 255]);
}

#[test]
fn multiple_masks_intersect_only_paints_overlap() {
    let textures = vec![
        solid_texture([255, 0, 0, 255]),     // body: red
        solid_texture([255, 255, 255, 255]), // mask A: left half
        solid_texture([255, 255, 255, 255]), // mask B: right half
    ];
    let mask_a = RasterDrawable {
        texture_index: 1,
        render_order: -2,
        opacity: 1.0,
        constant_flags: 0,
        dynamic_flags: 1,
        masks: Vec::new(),
        positions: vec![-1.0, -1.0, 0.0, -1.0, 0.0, 1.0, -1.0, 1.0],
        uvs: vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
        indices: vec![0, 1, 2, 0, 2, 3],
    };
    let mask_b = RasterDrawable {
        texture_index: 2,
        render_order: -1,
        opacity: 1.0,
        constant_flags: 0,
        dynamic_flags: 1,
        masks: Vec::new(),
        positions: vec![0.0, -1.0, 1.0, -1.0, 1.0, 1.0, 0.0, 1.0],
        uvs: vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
        indices: vec![0, 1, 2, 0, 2, 3],
    };
    let mut body = full_square(0, 1.0, 0, 1, 0);
    body.masks = vec![0, 1]; // intersect left-half and right-half -> empty
    let frame = rasterize(&textures, mapping(), &[mask_a, mask_b, body], false).unwrap();
    // Intersection of disjoint halves is empty: nothing paints.
    assert_eq!(pixel(&frame, 100, 256), [0, 0, 0, 0]);
    assert_eq!(pixel(&frame, 412, 256), [0, 0, 0, 0]);
}

#[test]
fn validate_drawable_public_api_edge_cases() {
    let valid = full_square(0, 1.0, 0, 1, 0);
    validate_drawable(&valid).expect("well-formed drawable is valid");

    // Odd position count.
    let mut bad = valid.clone();
    bad.positions = vec![0.0, 0.0, 1.0];
    bad.uvs = vec![0.0, 0.0];
    let err = validate_drawable(&bad).expect_err("odd positions rejected");
    assert!(err.to_string().contains("even-length"));

    // Odd UV count with even positions.
    let mut bad = valid.clone();
    bad.positions = vec![0.0, 0.0, 1.0, 1.0];
    bad.uvs = vec![0.0, 0.0, 1.0];
    let err = validate_drawable(&bad).expect_err("odd uvs rejected");
    assert!(err.to_string().contains("even-length"));

    // Even but mismatched vertex counts.
    let mut bad = valid.clone();
    bad.positions = vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
    bad.uvs = vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0];
    let err = validate_drawable(&bad).expect_err("count mismatch rejected");
    assert!(err.to_string().contains("differ"));
    assert!(!err.to_string().contains("even-length"));

    // Empty vertex arrays are valid (even, equal counts).
    let mut empty = valid.clone();
    empty.positions = Vec::new();
    empty.uvs = Vec::new();
    validate_drawable(&empty).expect("empty drawable is valid");
}

#[test]
fn blend_mode_from_flags_covers_all_flag_bytes() {
    for flags in 0u8..=255u8 {
        let expected = if flags & 1 != 0 {
            BlendModeKind::Additive
        } else if flags & 2 != 0 {
            BlendModeKind::Multiplicative
        } else {
            BlendModeKind::Normal
        };
        assert_eq!(
            BlendModeKind::from_flags(flags),
            expected,
            "flags={flags:#04x}"
        );
    }
}

#[test]
fn canvas_mapping_zero_and_negative_extents_fail_safe() {
    for m in [
        CanvasMapping::new(0.0, 512.0, 256.0, 256.0, 256.0),
        CanvasMapping::new(512.0, 0.0, 256.0, 256.0, 256.0),
        CanvasMapping::new(-512.0, -512.0, 256.0, 256.0, 256.0),
        CanvasMapping::new(512.0, 512.0, 256.0, 256.0, 0.0),
        CanvasMapping::new(512.0, 512.0, 256.0, 256.0, -256.0),
    ] {
        let scale = m.fit_scale(512);
        assert!(
            scale.is_finite() && scale > 0.0,
            "finite positive fit scale"
        );
        let (px, py) = m.map_point(0.0, 0.0, 512);
        assert!(px.is_finite() && py.is_finite(), "finite mapping point");
    }
    // Rasterize itself never panics on degenerate mappings.
    let textures = vec![solid_texture([255, 0, 0, 255])];
    let frame = rasterize(
        &textures,
        CanvasMapping::new(0.0, 0.0, 0.0, 0.0, 0.0),
        &[full_square(0, 1.0, 0, 1, 0)],
        false,
    )
    .unwrap();
    assert_eq!(frame.len(), OUTPUT_SIZE as usize * OUTPUT_SIZE as usize * 4);
}
