// SPDX-License-Identifier: MIT
//! Shared CPU rasterisation core for the CPU-shaded drivers (VRM and MMD).
//!
//! Both drivers z-buffer posed triangles into an RGBA8 output page with the
//! same orthographic front projection and barycentric fill; they differ only
//! in where vertex attributes come from and how a fragment is shaded. This
//! module owns the common loop ([`rasterize_primitive`]), the framebuffer
//! ([`RasterTarget`]), and the base-colour sampling both shading models
//! share. Per-format shading (`shade_fragment` in `vrm_native::raster` and
//! `mmd_native::raster`) stays with its driver.

/// A tightly packed RGBA8 image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Tightly packed RGBA8 pixel data, row-major.
    pub pixels: Vec<u8>,
}

impl Image {
    /// A zero-filled RGBA8 image of the given size.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0u8; (width * height * 4) as usize],
        }
    }

    /// Replace the pixels, asserting the buffer is tightly packed RGBA8.
    pub fn with_pixels(mut self, pixels: Vec<u8>) -> Self {
        assert_eq!(
            pixels.len(),
            self.width as usize * self.height as usize * 4,
            "image pixels must be tightly packed RGBA8"
        );
        self.pixels = pixels;
        self
    }
}

/// Orthographic front camera framing the model's bounds.
#[derive(Debug, Clone, Copy)]
pub struct Camera {
    /// Model-space center `[x, y]` mapped to the image center.
    pub center: [f32; 2],
    /// Pixels per model unit.
    pub scale: f32,
}

impl Camera {
    pub(crate) fn project(&self, point: [f32; 3], target: &RasterTarget) -> [f32; 2] {
        [
            (point[0] - self.center[0]) * self.scale + target.width as f32 * 0.5,
            target.height as f32 * 0.5 - (point[1] - self.center[1]) * self.scale,
        ]
    }
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            center: [0.0, 0.0],
            scale: 1.0,
        }
    }
}

/// A z-buffered RGBA8 render target.
#[derive(Debug, Clone)]
pub struct RasterTarget {
    /// Target width in pixels.
    pub width: u32,
    /// Target height in pixels.
    pub height: u32,
    /// RGBA8 colour buffer.
    pub pixels: Vec<u8>,
    /// Per-pixel depth buffer.
    pub depth: Vec<f32>,
}

impl RasterTarget {
    /// A cleared target (transparent black, depth = +inf).
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0u8; (width * height * 4) as usize],
            depth: vec![f32::INFINITY; (width * height) as usize],
        }
    }

    /// Reset the colour and depth buffers to transparent black.
    pub fn clear(&mut self) {
        self.pixels.fill(0);
        self.depth.fill(f32::INFINITY);
    }

    /// Convert into the plain RGBA8 image the platform uploads.
    pub fn into_image(self) -> Image {
        Image {
            width: self.width,
            height: self.height,
            pixels: self.pixels,
        }
    }
}

/// Interpolated per-fragment attributes.
#[derive(Debug, Clone, Copy)]
pub struct Sample {
    /// Texture u.
    pub u: f32,
    /// Texture v.
    pub v: f32,
    /// Interpolated world normal.
    pub normal: [f32; 3],
    /// View depth (z).
    pub depth: f32,
}

/// Rasterise one primitive's triangle list into `target`.
///
/// `indices` are little-endian u32 triangle indices into the primitive's
/// vertices. `vertex` resolves a vertex index to its model-space position
/// and its (non-interpolated) attributes; `shade` turns the interpolated
/// [`Sample`] into the fragment colour. This is the loop both CPU drivers
/// share: orthographic projection, barycentric fill, depth test.
pub fn rasterize_primitive<V, S>(
    target: &mut RasterTarget,
    vertex_count: usize,
    indices: &[u8],
    camera: &Camera,
    vertex: V,
    shade: &S,
) where
    V: Fn(usize) -> ([f32; 3], Sample),
    S: Fn(&Sample) -> [u8; 4],
{
    let index_count = indices.len() / 4;
    let index = |i: usize| -> u32 {
        u32::from_le_bytes([
            indices[i * 4],
            indices[i * 4 + 1],
            indices[i * 4 + 2],
            indices[i * 4 + 3],
        ])
    };
    // Project every vertex once: screen x/y.
    let mut sx = vec![0.0f32; vertex_count];
    let mut sy = vec![0.0f32; vertex_count];
    for v in 0..vertex_count {
        let (p, _) = vertex(v);
        [sx[v], sy[v]] = camera.project(p, target);
    }

    for t in 0..index_count / 3 {
        let (i0, i1, i2) = (
            index(t * 3) as usize,
            index(t * 3 + 1) as usize,
            index(t * 3 + 2) as usize,
        );
        if i0 >= vertex_count || i1 >= vertex_count || i2 >= vertex_count {
            continue;
        }
        let (x0, y0) = (sx[i0], sy[i0]);
        let (x1, y1) = (sx[i1], sy[i1]);
        let (x2, y2) = (sx[i2], sy[i2]);
        let area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
        if area.abs() < 1e-9 {
            continue; // degenerate on screen
        }
        let min_x = x0.min(x1).min(x2).max(0.0).floor() as i64;
        let max_x = x0.max(x1).max(x2).min(target.width as f32 - 1.0).ceil() as i64;
        let min_y = y0.min(y1).min(y2).max(0.0).floor() as i64;
        let max_y = y0.max(y1).max(y2).min(target.height as f32 - 1.0).ceil() as i64;
        if min_x > max_x || min_y > max_y {
            continue;
        }

        let (_, a0) = vertex(i0);
        let (_, a1) = vertex(i1);
        let (_, a2) = vertex(i2);

        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let w0 = ((x1 - px) * (y2 - py) - (x2 - px) * (y1 - py)) / area;
                let w1 = ((x2 - px) * (y0 - py) - (x0 - px) * (y2 - py)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let z = a0.depth * w0 + a1.depth * w1 + a2.depth * w2;
                let offset = (y as usize * target.width as usize + x as usize) * 4;
                if z >= target.depth[y as usize * target.width as usize + x as usize] {
                    continue;
                }
                let sample = Sample {
                    u: a0.u * w0 + a1.u * w1 + a2.u * w2,
                    v: a0.v * w0 + a1.v * w1 + a2.v * w2,
                    normal: [
                        a0.normal[0] * w0 + a1.normal[0] * w1 + a2.normal[0] * w2,
                        a0.normal[1] * w0 + a1.normal[1] * w1 + a2.normal[1] * w2,
                        a0.normal[2] * w0 + a1.normal[2] * w1 + a2.normal[2] * w2,
                    ],
                    depth: z,
                };
                let shaded = shade(&sample);
                target.depth[y as usize * target.width as usize + x as usize] = z;
                target.pixels[offset..offset + 4].copy_from_slice(&shaded);
            }
        }
    }
}

/// Sample the base colour: the page texture (wrapped UV, nearest texel)
/// multiplied by `factor` when the fragment has a page, else `factor`.
pub fn sample_base_color(
    pages: &[Image],
    page: Option<u32>,
    factor: [f32; 4],
    sample: &Sample,
) -> [f32; 4] {
    if let Some(page) = page {
        if let Some(image) = pages.get(page as usize) {
            let u = sample.u.rem_euclid(1.0);
            let v = sample.v.rem_euclid(1.0);
            let x = ((u * image.width as f32) as u32).min(image.width - 1);
            let y = ((v * image.height as f32) as u32).min(image.height - 1);
            let offset = (y as usize * image.width as usize + x as usize) * 4;
            let texel = [
                image.pixels[offset] as f32 / 255.0,
                image.pixels[offset + 1] as f32 / 255.0,
                image.pixels[offset + 2] as f32 / 255.0,
                image.pixels[offset + 3] as f32 / 255.0,
            ];
            return [
                texel[0] * factor[0],
                texel[1] * factor[1],
                texel[2] * factor[2],
                texel[3] * factor[3],
            ];
        }
    }
    factor
}

/// Unit-normalise `v`, falling back to +z for degenerate vectors.
pub fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len < 1e-8 {
        return [0.0, 0.0, 1.0];
    }
    [v[0] / len, v[1] / len, v[2] / len]
}

/// Convert linear RGBA floats to packed RGBA8 (clamped, round-to-nearest).
pub fn to_rgba(c: [f32; 4]) -> [u8; 4] {
    [
        (c[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (c[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (c[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (c[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    ]
}

#[cfg(test)]
mod tdd_w162_tests {
    use super::*;
    use std::cell::RefCell;

    fn sample(u: f32, v: f32, depth: f32) -> Sample {
        Sample {
            u,
            v,
            normal: [0.0, 0.0, 1.0],
            depth,
        }
    }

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

    #[test]
    fn image_new_zero_filled_and_with_pixels_replaces() {
        let img = Image::new(2, 3);
        assert_eq!(img.width, 2);
        assert_eq!(img.height, 3);
        assert_eq!(img.pixels, vec![0u8; 24]);
        let img = img.with_pixels(vec![7u8; 24]);
        assert_eq!(img.pixels, vec![7u8; 24]);
        // 0-sized image is valid
        assert!(Image::new(0, 5).pixels.is_empty());
    }

    #[test]
    #[should_panic(expected = "tightly packed")]
    fn image_with_pixels_rejects_wrong_length() {
        let _ = Image::new(2, 2).with_pixels(vec![0u8; 15]);
    }

    #[test]
    fn camera_default_is_origin_unit_scale() {
        let c = Camera::default();
        assert_eq!(c.center, [0.0, 0.0]);
        assert_eq!(c.scale, 1.0);
    }

    #[test]
    fn raster_target_new_clear_and_into_image() {
        let mut t = RasterTarget::new(2, 2);
        assert_eq!(t.pixels, vec![0u8; 16]);
        assert!(t.depth.iter().all(|d| *d == f32::INFINITY));
        t.pixels[0] = 99;
        t.depth[1] = 0.25;
        t.clear();
        assert_eq!(t.pixels, vec![0u8; 16]);
        assert!(t.depth.iter().all(|d| *d == f32::INFINITY));
        let img = t.into_image();
        assert_eq!((img.width, img.height, img.pixels.len()), (2, 2, 16));
    }

    #[test]
    fn normalize_unit_degenerate_and_scaled() {
        assert_eq!(normalize([0.0, 0.0, 0.0]), [0.0, 0.0, 1.0]);
        assert_eq!(normalize([1e-12, 0.0, 0.0]), [0.0, 0.0, 1.0]);
        let n = normalize([3.0, 4.0, 0.0]);
        assert!((n[0] - 0.6).abs() < 1e-6 && (n[1] - 0.8).abs() < 1e-6 && n[2] == 0.0);
        let n = normalize([0.0, -2.0, 0.0]);
        assert_eq!(n, [0.0, -1.0, 0.0]);
        let n = normalize([1.0, 2.0, 2.0]);
        let len = (n[0].powi(2) + n[1].powi(2) + n[2].powi(2)).sqrt();
        assert!((len - 1.0).abs() < 1e-6);
    }

    #[test]
    fn to_rgba_clamps_and_rounds() {
        assert_eq!(to_rgba([0.0, 1.0, 0.5, -1.0]), [0, 255, 128, 0]);
        assert_eq!(to_rgba([2.0, 0.25, 0.249, 0.75]), [255, 64, 63, 191]);
        assert_eq!(to_rgba([0.001, 0.999, 0.0, 1.0]), [0, 255, 0, 255]);
    }

    #[test]
    fn sample_base_color_none_and_missing_page_return_factor() {
        let pages = vec![Image::new(2, 2).with_pixels(vec![255u8; 16])];
        let s = sample(0.2, 0.3, 0.0);
        assert_eq!(
            sample_base_color(&pages, None, [0.1, 0.2, 0.3, 0.4], &s),
            [0.1, 0.2, 0.3, 0.4]
        );
        assert_eq!(
            sample_base_color(&pages, Some(9), [0.1, 0.2, 0.3, 0.4], &s),
            [0.1, 0.2, 0.3, 0.4]
        );
        assert_eq!(
            sample_base_color(&[], Some(0), [0.1, 0.2, 0.3, 0.4], &s),
            [0.1, 0.2, 0.3, 0.4]
        );
    }

    #[test]
    fn sample_base_color_multiplies_wrapped_texel() {
        // 2x1 page: texel0 = (255,0,0,255), texel1 = (0,255,0,128)
        let img = Image::new(2, 1).with_pixels(vec![255, 0, 0, 255, 0, 255, 0, 128]);
        let pages = vec![img];
        let f = [0.5, 0.5, 1.0, 1.0];
        // u in [0,.5) -> texel0
        let c = sample_base_color(&pages, Some(0), f, &sample(0.1, 0.0, 0.0));
        assert_eq!(c, [0.5, 0.0, 0.0, 1.0]);
        // wrap: u=1.1 -> 0.1 -> texel0; u=-0.4 -> 0.6 -> texel1
        assert_eq!(
            sample_base_color(&pages, Some(0), f, &sample(1.1, 0.0, 0.0)),
            [0.5, 0.0, 0.0, 1.0]
        );
        let c = sample_base_color(&pages, Some(0), f, &sample(-0.4, 0.0, 0.0));
        assert_eq!(c[0], 0.0);
        assert!((c[1] - 0.5).abs() < 1e-6 && (c[3] - 128.0 / 255.0).abs() < 1e-6);
        // v wrap near 1.0 selects last row (only row here); u=0.99 -> texel1
        let c = sample_base_color(&pages, Some(0), f, &sample(0.99, 5.99, 0.0));
        assert!((c[1] - 0.5).abs() < 1e-6);
    }

    // Vertices for a 4x4 target, camera default (scale 1, centre origin):
    // screen (0,0),(4,0),(0,4) triangle covering upper-left half.
    fn tri_vertices(depths: [f32; 3]) -> impl Fn(usize) -> ([f32; 3], Sample) {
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

    #[test]
    fn rasterize_draws_triangle_and_leaves_outside_clear() {
        let mut t = RasterTarget::new(4, 4);
        rasterize_primitive(
            &mut t,
            3,
            &indices(&[0, 1, 2]),
            &Camera::default(),
            tri_vertices([0.5, 0.5, 0.5]),
            &|_| [10, 20, 30, 255],
        );
        assert_eq!(px(&t, 0, 0), [10, 20, 30, 255]);
        assert_ne!(px(&t, 2, 0), [0, 0, 0, 0]);
        assert_eq!(px(&t, 3, 3), [0, 0, 0, 0]); // outside triangle
        assert!(t.depth[0] == 0.5);
    }

    #[test]
    fn rasterize_depth_nearer_wins_farther_and_equal_lose() {
        let mut t = RasterTarget::new(4, 4);
        let cam = Camera::default();
        rasterize_primitive(
            &mut t,
            3,
            &indices(&[0, 1, 2]),
            &cam,
            tri_vertices([0.5, 0.5, 0.5]),
            &|_| [255, 0, 0, 255],
        );
        // farther (larger z) must not overwrite
        rasterize_primitive(
            &mut t,
            3,
            &indices(&[0, 1, 2]),
            &cam,
            tri_vertices([0.9, 0.9, 0.9]),
            &|_| [0, 0, 255, 255],
        );
        assert_eq!(px(&t, 0, 0), [255, 0, 0, 255]);
        // equal depth must not overwrite (>= test)
        rasterize_primitive(
            &mut t,
            3,
            &indices(&[0, 1, 2]),
            &cam,
            tri_vertices([0.5, 0.5, 0.5]),
            &|_| [0, 255, 0, 255],
        );
        assert_eq!(px(&t, 0, 0), [255, 0, 0, 255]);
        // nearer overwrites
        rasterize_primitive(
            &mut t,
            3,
            &indices(&[0, 1, 2]),
            &cam,
            tri_vertices([0.1, 0.1, 0.1]),
            &|_| [0, 255, 0, 255],
        );
        assert_eq!(px(&t, 0, 0), [0, 255, 0, 255]);
        assert!((t.depth[0] - 0.1).abs() < 1e-6, "depth[0]={}", t.depth[0]);
    }

    #[test]
    fn rasterize_skips_oob_degenerate_empty_and_partial_indices() {
        let cam = Camera::default();
        // out-of-bounds index
        let mut t = RasterTarget::new(4, 4);
        rasterize_primitive(
            &mut t,
            3,
            &indices(&[0, 1, 99]),
            &cam,
            tri_vertices([0.5; 3]),
            &|_| [1, 1, 1, 255],
        );
        assert!(t.pixels.iter().all(|p| *p == 0));
        // degenerate (collinear / repeated) triangle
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
        // empty indices, and trailing bytes not forming a full u32 / triangle
        let mut t = RasterTarget::new(4, 4);
        rasterize_primitive(&mut t, 3, &[], &cam, tri_vertices([0.5; 3]), &|_| {
            [1, 1, 1, 255]
        });
        assert!(t.pixels.iter().all(|p| *p == 0));
        let mut partial = indices(&[0, 1]);
        partial.extend([9, 9]);
        rasterize_primitive(&mut t, 3, &partial, &cam, tri_vertices([0.5; 3]), &|_| {
            [1, 1, 1, 255]
        });
        assert!(t.pixels.iter().all(|p| *p == 0));
        // vertex_count = 0 with an index buffer must not panic/draw
        let mut t = RasterTarget::new(4, 4);
        rasterize_primitive(
            &mut t,
            0,
            &indices(&[0, 1, 2]),
            &cam,
            tri_vertices([0.5; 3]),
            &|_| [1, 1, 1, 255],
        );
        assert!(t.pixels.iter().all(|p| *p == 0));
    }

    #[test]
    fn rasterize_interpolates_attributes_into_sample() {
        let seen = RefCell::new(Vec::<(f32, f32)>::new());
        let samples = RefCell::new(Vec::<Sample>::new());
        let mut t = RasterTarget::new(4, 4);
        let vertex = |i| {
            let (position, mut sample) = tri_vertices([0.0, 1.0, 0.0])(i);
            sample.v = if i == 2 { 1.0 } else { 0.0 };
            (position, sample)
        };
        rasterize_primitive(
            &mut t,
            3,
            &indices(&[0, 1, 2]),
            &Camera::default(),
            vertex,
            &|s| {
                seen.borrow_mut().push((s.u, s.depth));
                let mut samples = samples.borrow_mut();
                samples.push(*s);
                [u8::try_from(samples.len()).unwrap(), 9, 9, 255]
            },
        );
        let seen = seen.into_inner();
        assert!(!seen.is_empty());
        // u interpolates 0..1 across triangle; depth likewise; some fragment mid-range exists
        assert!(seen.iter().any(|(u, _)| *u > 0.2 && *u < 0.8));
        assert!(seen.iter().any(|(_, d)| *d > 0.2 && *d < 0.8));
        assert!(seen
            .iter()
            .all(|(u, d)| (0.0..=1.0).contains(u) && (0.0..=1.0).contains(d)));
        // Screen vertices (0,0), (4,0), (0,4) give u=x/4, v=y/4,
        // depth=x/4 at pixel centers, independently of traversal order.
        let samples = samples.into_inner();
        for (x, y, expected_u, expected_v, expected_depth) in [
            (0, 0, 0.125, 0.125, 0.125),
            (2, 0, 0.625, 0.125, 0.625),
            (0, 2, 0.125, 0.625, 0.125),
        ] {
            let pixel = px(&t, x, y);
            assert_eq!(pixel[3], 255, "pixel ({x}, {y}) must be covered");
            let sample = samples[usize::from(pixel[0]) - 1];
            assert!((sample.u - expected_u).abs() < 1e-6, "u at ({x}, {y})");
            assert!((sample.v - expected_v).abs() < 1e-6, "v at ({x}, {y})");
            assert!(
                (sample.depth - expected_depth).abs() < 1e-6,
                "depth at ({x}, {y})"
            );
            assert!((t.depth[y * 4 + x] - expected_depth).abs() < 1e-6);
        }
    }

    #[test]
    fn rasterize_clips_partially_offscreen_triangle() {
        // Triangle mostly off-screen left; only right sliver inside 4x4.
        let v = |i: usize| {
            let pos = [[-3.0, 2.0, 0.0], [1.0, 2.0, 0.0], [-3.0, -2.0, 0.0]][i];
            (pos, sample(0.0, 0.0, 0.5))
        };
        let mut t = RasterTarget::new(4, 4);
        rasterize_primitive(
            &mut t,
            3,
            &indices(&[0, 1, 2]),
            &Camera::default(),
            v,
            &|_| [5, 5, 5, 255],
        );
        assert_eq!(px(&t, 0, 0), [5, 5, 5, 255]);
        assert_eq!(px(&t, 3, 3), [0, 0, 0, 0]);
        // Fully off-screen: no draw, no panic
        let v2 = |i: usize| {
            let pos = [100.0 + i as f32, 100.0, 0.0];
            (pos, sample(0.0, 0.0, 0.5))
        };
        let mut t = RasterTarget::new(4, 4);
        rasterize_primitive(
            &mut t,
            3,
            &indices(&[0, 1, 2]),
            &Camera::default(),
            v2,
            &|_| [5, 5, 5, 255],
        );
        assert!(t.pixels.iter().all(|p| *p == 0));
    }

    #[test]
    fn rasterize_respects_camera_center_and_scale() {
        // scale 2, centre (0,0): triangle (-1,1),(1,1),(-1,-1) -> screen (0,0),(4,0),(0,4)
        let cam = Camera {
            center: [0.0, 0.0],
            scale: 2.0,
        };
        let v = |i: usize| {
            let pos = [[-1.0, 1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, -1.0, 0.0]][i];
            (pos, sample(0.0, 0.0, 0.5))
        };
        let mut t = RasterTarget::new(4, 4);
        rasterize_primitive(&mut t, 3, &indices(&[0, 1, 2]), &cam, v, &|_| {
            [7, 7, 7, 255]
        });
        assert_eq!(px(&t, 0, 0), [7, 7, 7, 255]);
        // same geometry at scale 1 only covers (1,1)-ish pixel area -> (0,0) stays clear
        let v1 = |i: usize| {
            let pos = [[-1.0, 1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, -1.0, 0.0]][i];
            (pos, sample(0.0, 0.0, 0.5))
        };
        let mut t1 = RasterTarget::new(4, 4);
        rasterize_primitive(
            &mut t1,
            3,
            &indices(&[0, 1, 2]),
            &Camera::default(),
            v1,
            &|_| [7, 7, 7, 255],
        );
        assert_eq!(px(&t1, 0, 0), [0, 0, 0, 0]);
        assert_eq!(px(&t1, 1, 1), [7, 7, 7, 255]);
    }
}
