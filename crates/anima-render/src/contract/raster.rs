// SPDX-License-Identifier: GPL-3.0-or-later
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
        sx[v] = (p[0] - camera.center[0]) * camera.scale + target.width as f32 * 0.5;
        sy[v] = target.height as f32 * 0.5 - (p[1] - camera.center[1]) * camera.scale;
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
