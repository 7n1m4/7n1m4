// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the frame contract.
//!
//! Coverage: RGBA frame buffer allocation, zero/invalid dimension guards,
//! stride/byte-length invariants, and clear/pixel-equivalent operations
//! through the public contract surface.

use anima_render::contract::frame::{
    BlendMode, DrawCommand, FrameGeometry, RenderFrame, TextureFormat, TexturePayload, Vertex,
};

#[test]
fn rgba_frame_buffer_allocation_matches_dimensions() {
    // 1x1 RGBA = 4 bytes, Rgba8 is the default format.
    let p = TexturePayload {
        name: "one".to_string(),
        width: 1,
        height: 1,
        format: TextureFormat::Rgba8,
        premultiplied_alpha: false,
        pixels: vec![0, 0, 0, 0],
    };
    assert_eq!(p.format, TextureFormat::Rgba8);
    assert_eq!(TextureFormat::default(), TextureFormat::Rgba8);
    assert_eq!(p.pixels.len(), (p.width * p.height * 4) as usize);

    // 2x3 RGBA = 24 bytes.
    let p = TexturePayload {
        name: "atlas".to_string(),
        width: 2,
        height: 3,
        format: TextureFormat::Rgba8,
        premultiplied_alpha: true,
        pixels: vec![0u8; 2 * 3 * 4],
    };
    assert_eq!(p.pixels.len(), 24);
    assert_eq!(p.pixels.len(), (p.width * p.height * 4) as usize);
}

#[test]
fn zero_dimensions_yield_empty_buffer_and_valid_frame() {
    use anima_render::raster::{rasterize_primitive, Camera, RasterTarget, Sample};
    use std::cell::Cell;

    let draw = |width, height| {
        let triangle = [[-1.0, -1.0, 0.5], [1.0, -1.0, 0.5], [0.0, 1.0, 0.5]];
        let indices = [0, 1, 2].map(u32::to_le_bytes);
        let sample = Sample {
            u: 0.0,
            v: 0.0,
            normal: [0.0, 0.0, 1.0],
            depth: 0.5,
        };
        let shaded = Cell::new(0);
        let mut target = RasterTarget::new(width, height);
        rasterize_primitive(
            &mut target,
            triangle.len(),
            indices.as_flattened(),
            &Camera::default(),
            |i| (triangle[i], sample),
            &|_| {
                shaded.set(shaded.get() + 1);
                [25, 80, 160, 255]
            },
        );
        (target, shaded.get())
    };
    let (control, shaded) = draw(1, 1);
    assert_eq!(shaded, 1);
    assert_eq!(control.depth, [0.5]);
    assert_eq!(control.into_image().pixels, [25, 80, 160, 255]);

    let check_empty = |page: &TexturePayload| {
        let (target, shaded) = draw(page.width, page.height);
        assert_eq!(shaded, 0);
        assert!(target.pixels.is_empty());
        assert!(target.depth.is_empty());
        let image = target.into_image();
        assert_eq!((image.width, image.height), (page.width, page.height));
        assert_eq!(image.pixels, page.pixels);
    };

    // Zero width -> zero bytes, still structurally valid.
    let p = TexturePayload {
        name: "empty".to_string(),
        width: 0,
        height: 5,
        format: TextureFormat::Rgba8,
        premultiplied_alpha: false,
        pixels: vec![],
    };
    assert_eq!(p.pixels.len(), 0);
    assert_eq!(p.pixels.len(), (p.width * p.height * 4) as usize);
    check_empty(&p);

    // Zero height -> zero bytes.
    let p = TexturePayload {
        name: "empty".to_string(),
        width: 7,
        height: 0,
        format: TextureFormat::Rgba8,
        premultiplied_alpha: false,
        pixels: vec![],
    };
    assert_eq!(p.pixels.len(), 0);
    assert_eq!(p.pixels.len(), (p.width * p.height * 4) as usize);

    // A frame containing a zero-dimension page is valid.
    let frame = RenderFrame {
        pages: vec![p],
        geometry: FrameGeometry::default(),
    };
    assert_eq!(frame.pages.len(), 1);
    assert_eq!(frame.pages[0].pixels.len(), 0);
    check_empty(&frame.pages[0]);
}

#[test]
fn stride_byte_length_invariant_holds_for_various_dimensions() {
    let cases: &[(u32, u32)] = &[
        (0, 0),
        (0, 1),
        (1, 0),
        (1, 1),
        (2, 3),
        (4, 4),
        (16, 16),
        (100, 1),
    ];
    for &(w, h) in cases {
        let expected = (w as usize) * (h as usize) * 4;
        let p = TexturePayload {
            name: "case".to_string(),
            width: w,
            height: h,
            format: TextureFormat::Rgba8,
            premultiplied_alpha: false,
            pixels: vec![0u8; expected],
        };
        assert_eq!(
            p.pixels.len(),
            expected,
            "dimensions {}x{} should allocate {} bytes",
            w,
            h,
            expected
        );
        assert_eq!(
            p.pixels.len(),
            (p.width * p.height * 4) as usize,
            "byte-length invariant broken for {}x{}",
            w,
            h
        );
    }
}

#[test]
fn cleared_frame_has_all_zero_bytes() {
    let w: u32 = 4;
    let h: u32 = 3;
    let bytes: usize = (w * h * 4) as usize;
    let p = TexturePayload {
        name: "cleared".to_string(),
        width: w,
        height: h,
        format: TextureFormat::Rgba8,
        premultiplied_alpha: false,
        pixels: vec![0u8; bytes],
    };
    assert_eq!(p.pixels.len(), bytes);
    assert!(p.pixels.iter().all(|&b| b == 0));
    // Equivalent of a clear: every RGBA channel of every texel is zero.
    for y in 0..h {
        for x in 0..w {
            let base = ((y * w + x) * 4) as usize;
            assert_eq!(&p.pixels[base..base + 4], &[0, 0, 0, 0]);
        }
    }
}

#[test]
fn individual_pixel_byte_readback_matches_offset_formula() {
    use anima_render::raster::{
        rasterize_primitive, sample_base_color, to_rgba, Camera, Image, RasterTarget, Sample,
    };

    let w: u32 = 3;
    let h: u32 = 2;
    let mut p = TexturePayload {
        name: "pixels".to_string(),
        width: w,
        height: h,
        format: TextureFormat::Rgba8,
        premultiplied_alpha: false,
        pixels: vec![0u8; (w * h * 4) as usize],
    };

    // Write distinct RGBA values per texel via the row-major offset formula.
    for y in 0..h {
        for x in 0..w {
            let base = ((y * w + x) * 4) as usize;
            p.pixels[base] = x as u8; // R
            p.pixels[base + 1] = y as u8; // G
            p.pixels[base + 2] = 128; // B
            p.pixels[base + 3] = 255; // A
        }
    }

    // Invariant still holds after mutation.
    assert_eq!(p.pixels.len(), (p.width * p.height * 4) as usize);

    // Read back each texel.
    for y in 0..h {
        for x in 0..w {
            let base = ((y * w + x) * 4) as usize;
            assert_eq!(p.pixels[base], x as u8, "R at ({x},{y})");
            assert_eq!(p.pixels[base + 1], y as u8, "G at ({x},{y})");
            assert_eq!(p.pixels[base + 2], 128, "B at ({x},{y})");
            assert_eq!(p.pixels[base + 3], 255, "A at ({x},{y})");
        }
    }

    let pages = [Image {
        width: w,
        height: h,
        pixels: vec![
            1, 2, 3, 4, 11, 12, 13, 14, 21, 22, 23, 24, // top
            31, 32, 33, 34, 41, 42, 43, 44, 51, 52, 53, 54, // bottom
        ],
    }];
    // Mirror U across the full frame so pixel centers sample reversed texel centers.
    let quad = [
        ([-1.5, 1.0, 0.0], 1.0, 0.0),
        ([1.5, 1.0, 0.0], 0.0, 0.0),
        ([1.5, -1.0, 0.0], 0.0, 1.0),
        ([-1.5, -1.0, 0.0], 1.0, 1.0),
    ];
    let indices = [0, 1, 2, 0, 2, 3].map(u32::to_le_bytes);
    let mut target = RasterTarget::new(w, h);
    rasterize_primitive(
        &mut target,
        quad.len(),
        indices.as_flattened(),
        &Camera::default(),
        |i| {
            let (position, u, v) = quad[i];
            let sample = Sample {
                u,
                v,
                normal: [0.0, 0.0, 1.0],
                depth: 0.0,
            };
            (position, sample)
        },
        &|sample| to_rgba(sample_base_color(&pages, Some(0), [1.0; 4], sample)),
    );
    assert_eq!(
        target.pixels,
        [
            21, 22, 23, 24, 11, 12, 13, 14, 1, 2, 3, 4, // top
            51, 52, 53, 54, 41, 42, 43, 44, 31, 32, 33, 34, // bottom
        ]
    );
}

#[test]
fn frame_geometry_draws_reference_valid_pages_and_buffers() {
    let frame = RenderFrame {
        pages: vec![
            TexturePayload {
                name: "a".to_string(),
                width: 2,
                height: 2,
                format: TextureFormat::Rgba8,
                premultiplied_alpha: false,
                pixels: vec![0u8; 16],
            },
            TexturePayload {
                name: "b".to_string(),
                width: 1,
                height: 1,
                format: TextureFormat::Rgba8,
                premultiplied_alpha: false,
                pixels: vec![0u8; 4],
            },
        ],
        geometry: FrameGeometry {
            vertices: vec![
                Vertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    u: 0.0,
                    v: 0.0,
                },
                Vertex {
                    x: 1.0,
                    y: 0.0,
                    z: 0.0,
                    u: 1.0,
                    v: 0.0,
                },
                Vertex {
                    x: 0.5,
                    y: 1.0,
                    z: 0.0,
                    u: 0.5,
                    v: 1.0,
                },
            ],
            indices: vec![0, 1, 2],
            draws: vec![
                DrawCommand {
                    page: 0,
                    blend: BlendMode::Normal,
                    alpha: 1.0,
                    vertex_offset: 0,
                    vertex_count: 3,
                    index_offset: 0,
                    index_count: 3,
                },
                DrawCommand {
                    page: 1,
                    blend: BlendMode::Additive,
                    alpha: 0.5,
                    vertex_offset: 0,
                    vertex_count: 3,
                    index_offset: 0,
                    index_count: 3,
                },
            ],
        },
    };

    // Every draw's page indexes into pages.
    for draw in &frame.geometry.draws {
        assert!(
            (draw.page as usize) < frame.pages.len(),
            "draw page {} out of range for {} pages",
            draw.page,
            frame.pages.len()
        );
    }

    // Each page's pixel buffer respects the RGBA byte-length invariant.
    for page in &frame.pages {
        assert_eq!(
            page.pixels.len(),
            (page.width * page.height * 4) as usize,
            "page {} violates RGBA byte-length invariant",
            page.name
        );
    }

    // Draw ranges stay within vertex/index buffers.
    for draw in &frame.geometry.draws {
        assert!(
            (draw.vertex_offset as usize) + (draw.vertex_count as usize)
                <= frame.geometry.vertices.len(),
            "draw vertex range out of bounds"
        );
        assert!(
            (draw.index_offset as usize) + (draw.index_count as usize)
                <= frame.geometry.indices.len(),
            "draw index range out of bounds"
        );
    }

    // Deep clone preserves draw/page independence.
    let mut cloned = frame.clone();
    cloned.geometry.draws[0].blend = BlendMode::Screen;
    assert_eq!(frame.geometry.draws[0].blend, BlendMode::Normal);
    assert_eq!(cloned.geometry.draws[0].blend, BlendMode::Screen);
    assert_eq!(frame.pages[0].pixels.len(), cloned.pages[0].pixels.len());
}
