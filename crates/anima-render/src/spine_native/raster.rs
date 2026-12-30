// SPDX-License-Identifier: MIT
//! CPU software rasterizer for Spine draws.
//!
//! The frozen render contract (`cpp/render_contract.*`) serializes posed
//! Spine geometry (textured vertices, triangle indices, per-draw page /
//! blend / alpha) but owns no pixels: the platform must turn that geometry
//! into RGBA8 for a `FlPixelBufferTexture` upload. This module is that
//! last step. It decodes the atlas page PNGs (from a ZIP bundle via
//! [`crate::bundle::ModelBundle`] or from a directory beside the asset),
//! barycentric-rasterizes every draw triangle into a square, tightly
//! packed, premultiplied RGBA8 buffer, and exports a small C ABI
//! (`anima_spine_raster_*`) matching the consumer in
//! `cpp/render_contract.cpp`.
//!
//! Coordinate conventions: Spine world space is y-up, image rows are
//! top-down, and spine-cpp UVs are GL-style (`v = 0` at the bottom of the
//! page, `v = 1` at the top — see `AtlasRegion` after `Atlas::flipV` in
//! the vendored runtime). World `y` is therefore flipped when mapping to
//! output rows, and `v` is flipped when sampling page rows; a character
//! whose top vertex carries `v = 1` paints the atlas's top rows at the
//! top of the output.
//!
//! Fit policy: the first non-empty frame fits its vertex bounds with a
//! 10% margin; later frames union-expand the fitted bounds (never
//! shrink), so the character stays framed without frame-to-frame jitter
//! as limbs move. `renderScale` changes the output size and resets the
//! fit.

use std::ffi::{c_char, CStr};
use std::path::Path;

/// One textured vertex in skeleton world space (mirrors the C
/// `airi_render_vertex` written by `cpp/render_contract.cpp`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpineRasterVertex {
    /// World x (y-up space).
    pub x: f32,
    /// World y (y-up space).
    pub y: f32,
    /// World z (unused by the 2D rasterizer; 0 for flat scenes).
    pub z: f32,
    /// Horizontal texture coordinate in `[0, 1]`.
    pub u: f32,
    /// Vertical texture coordinate in `[0, 1]` (GL-style: 0 = page bottom).
    pub v: f32,
}

/// One draw range (mirrors the C `airi_render_draw`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpineRasterDraw {
    /// Atlas page index this draw samples.
    pub page: u32,
    /// Blend mode: 0 normal, 1 additive, 2 multiply, 3 screen.
    pub blend: i32,
    /// Draw alpha multiplier in `[0, 1]` (slot alpha already applied).
    pub alpha: f32,
    /// First vertex of this draw's range (fallback base for local indices).
    pub vertex_offset: u32,
    /// Vertex count of this draw's range.
    pub vertex_count: u32,
    /// First index of this draw's range in the index buffer.
    pub index_offset: u32,
    /// Index count of this draw's range (consumed in triangles of 3).
    pub index_count: u32,
}

/// One decoded atlas page: tightly packed RGBA8, row-major, top-down.
#[derive(Debug, Clone)]
struct PageImage {
    /// Page width in texels (0 for a missing/undecodable placeholder).
    width: u32,
    /// Page height in texels (0 for a missing/undecodable placeholder).
    height: u32,
    /// RGBA8 texels; empty for a placeholder page (samples as white).
    pixels: Vec<u8>,
}

/// Opaque CPU rasterizer handle handed to C (see the `anima_spine_raster_*`
/// exports below). Holds the decoded atlas pages plus the premultiplied
/// RGBA8 output buffer Flutter uploads.
pub struct AnimaSpineRaster {
    /// Decoded pages in atlas page order; index matches `draw.page`.
    pages: Vec<PageImage>,
    /// Output width in pixels (square: equals `height`).
    width: u32,
    /// Output height in pixels (square: equals `width`).
    height: u32,
    /// Clamped render scale the output size was derived from.
    render_scale: f32,
    /// Tightly packed premultiplied RGBA8 output (`width * height * 4`).
    output_pixels: Vec<u8>,
    /// Union of vertex bounds seen so far (`[min_x, min_y, max_x, max_y]`
    /// in world space); `None` until the first non-empty frame.
    fitted_bounds: Option<[f32; 4]>,
}

/// Clamp a render scale into `[0.1, 4.0]`; non-finite scales fall back to 1.
fn clamped_render_scale(render_scale: f32) -> f32 {
    if render_scale.is_finite() {
        render_scale.clamp(0.1, 4.0)
    } else {
        1.0
    }
}

/// Output edge length for `render_scale`: `512 * scale` rounded and
/// clamped to `[64, 2048]` (so 0.5 -> 256, 1.0 -> 512, 2.0 -> 1024,
/// 8.0 -> 2048, and the minimum clamp 0.1 -> 64).
fn output_size(render_scale: f32) -> u32 {
    let size = (512.0 * clamped_render_scale(render_scale)).round();
    size.clamp(64.0, 2048.0) as u32
}

/// Page names in atlas order: a bare line whose next non-empty line starts
/// with `size:` opens a page (region names are followed by `rotate:` /
/// `bounds:` etc., never `size:`).
fn atlas_page_names(atlas: &str) -> Vec<String> {
    let lines: Vec<&str> = atlas.lines().collect();
    let mut names = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.contains(':') {
            continue;
        }
        let next = lines[i + 1..]
            .iter()
            .find(|l| !l.trim().is_empty())
            .map(|l| l.trim_start());
        if next.is_some_and(|l| l.starts_with("size:")) {
            names.push(line.to_string());
        }
    }
    names
}

/// Final path component of a zip path or atlas page name.
fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Decode one PNG/JPEG/WebP byte slice into an RGBA8 page.
fn decode_page(bytes: &[u8]) -> Option<PageImage> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = (image.width(), image.height());
    Some(PageImage {
        width,
        height,
        pixels: image.into_raw(),
    })
}

/// Placeholder page that samples as solid opaque white (keeps page
/// indices aligned when a page file is missing or undecodable).
fn missing_page() -> PageImage {
    PageImage {
        width: 0,
        height: 0,
        pixels: Vec::new(),
    }
}

/// Bilinear sample of `page` at `(u, v)` in straight RGBA `[0, 1]`.
///
/// `v` is GL-style (0 = bottom), so it is flipped to image rows here.
/// A missing/empty page (or non-finite UV) samples as opaque white
/// (`[1, 1, 1, 1]`) so synthetic bundles without PNGs still paint their
/// silhouette instead of disappearing.
fn sample_page(page: Option<&PageImage>, u: f32, v: f32) -> [f32; 4] {
    let Some(page) = page.filter(|p| p.width > 0 && p.height > 0 && !p.pixels.is_empty()) else {
        return [1.0, 1.0, 1.0, 1.0];
    };
    let (w, h) = (page.width as f32, page.height as f32);
    let u = if u.is_finite() {
        u.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let v = if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let fx = u * (w - 1.0).max(0.0);
    let fy = (1.0 - v) * (h - 1.0).max(0.0);
    let x0 = fx.floor() as u32;
    let y0 = fy.floor() as u32;
    let x1 = (x0 + 1).min(page.width.saturating_sub(1));
    let y1 = (y0 + 1).min(page.height.saturating_sub(1));
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let texel = |x: u32, y: u32| -> [f32; 4] {
        let base = ((y * page.width + x) * 4) as usize;
        let mut out = [1.0f32; 4];
        for (i, slot) in out.iter_mut().enumerate() {
            if let Some(byte) = page.pixels.get(base + i) {
                *slot = *byte as f32 / 255.0;
            }
        }
        out
    };
    let top = lerp4(texel(x0, y0), texel(x1, y0), tx);
    let bottom = lerp4(texel(x0, y1), texel(x1, y1), tx);
    lerp4(top, bottom, ty)
}

/// Component-wise lerp between two RGBA quads.
fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

/// Composite straight-alpha `src` over premultiplied `dst` bytes.
///
/// The output buffer is premultiplied RGBA8 (the layout
/// `FlPixelBufferTexture` uploads), so the stored destination RGB is
/// already scaled by its alpha. Normal is Porter-Duff source-over in
/// premultiplied form; additive adds the premultiplied source; multiply
/// and screen evaluate their blend equation against the stored
/// destination and mix by the source alpha. Alpha always composites
/// source-over (`sa + da * (1 - sa))`) except additive, which saturates
/// the same sum at 1. Unknown blend modes fall back to normal.
fn composite(dst: [u8; 4], src: [f32; 4], blend: i32) -> [u8; 4] {
    let sa = src[3].clamp(0.0, 1.0);
    let d = [
        dst[0] as f32 / 255.0,
        dst[1] as f32 / 255.0,
        dst[2] as f32 / 255.0,
    ];
    let da = dst[3] as f32 / 255.0;
    // Premultiplied source RGB.
    let s = [src[0] * sa, src[1] * sa, src[2] * sa];
    let out_a = (sa + da * (1.0 - sa)).clamp(0.0, 1.0);
    let rgb = match blend {
        1 => [
            (d[0] + s[0]).clamp(0.0, 1.0),
            (d[1] + s[1]).clamp(0.0, 1.0),
            (d[2] + s[2]).clamp(0.0, 1.0),
        ],
        2 => [
            d[0] * (1.0 - sa) + d[0] * src[0] * sa,
            d[1] * (1.0 - sa) + d[1] * src[1] * sa,
            d[2] * (1.0 - sa) + d[2] * src[2] * sa,
        ],
        3 => [
            d[0] * (1.0 - sa) + (1.0 - (1.0 - d[0]) * (1.0 - src[0])) * sa,
            d[1] * (1.0 - sa) + (1.0 - (1.0 - d[1]) * (1.0 - src[1])) * sa,
            d[2] * (1.0 - sa) + (1.0 - (1.0 - d[2]) * (1.0 - src[2])) * sa,
        ],
        // 0 (normal) and anything unknown: Porter-Duff source-over.
        _ => [
            s[0] + d[0] * (1.0 - sa),
            s[1] + d[1] * (1.0 - sa),
            s[2] + d[2] * (1.0 - sa),
        ],
    };
    [
        (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        (out_a * 255.0).round() as u8,
    ]
}

impl AnimaSpineRaster {
    /// Build a rasterizer over already-decoded pages at `render_scale`.
    fn new(pages: Vec<PageImage>, render_scale: f32) -> Self {
        let size = output_size(render_scale);
        AnimaSpineRaster {
            pages,
            width: size,
            height: size,
            render_scale: clamped_render_scale(render_scale),
            output_pixels: vec![0; (size as usize) * (size as usize) * 4],
            fitted_bounds: None,
        }
    }

    /// Apply a new render scale: resize (and clear) the output and reset
    /// the fitted bounds so the next frame re-fits at the new size.
    fn apply_render_scale(&mut self, render_scale: f32) {
        let scale = clamped_render_scale(render_scale);
        let size = output_size(scale);
        self.render_scale = scale;
        if size != self.width || size != self.height {
            self.width = size;
            self.height = size;
            self.output_pixels = vec![0; (size as usize) * (size as usize) * 4];
            self.fitted_bounds = None;
        }
    }

    /// Rasterize one frame into the output buffer (see the module docs
    /// for the fit policy and coordinate conventions).
    fn render_frame(
        &mut self,
        vertices: &[SpineRasterVertex],
        indices: &[u32],
        draws: &[SpineRasterDraw],
    ) {
        self.output_pixels.fill(0);
        if vertices.is_empty() || draws.is_empty() {
            return;
        }

        // Frame bounds over finite vertices, unioned into the fitted
        // bounds so the framing only ever grows (no jitter).
        let mut frame_bounds: Option<[f32; 4]> = None;
        for vertex in vertices {
            if !vertex.x.is_finite() || !vertex.y.is_finite() {
                continue;
            }
            frame_bounds = Some(match frame_bounds {
                None => [vertex.x, vertex.y, vertex.x, vertex.y],
                Some([min_x, min_y, max_x, max_y]) => [
                    min_x.min(vertex.x),
                    min_y.min(vertex.y),
                    max_x.max(vertex.x),
                    max_y.max(vertex.y),
                ],
            });
        }
        let Some(frame_bounds) = frame_bounds else {
            return;
        };
        let raw_bounds = match self.fitted_bounds {
            None => frame_bounds,
            Some([min_x, min_y, max_x, max_y]) => [
                min_x.min(frame_bounds[0]),
                min_y.min(frame_bounds[1]),
                max_x.max(frame_bounds[2]),
                max_y.max(frame_bounds[3]),
            ],
        };
        self.fitted_bounds = Some(raw_bounds);

        // View = fitted bounds + 10% margin (of the larger span).
        let span_x = (raw_bounds[2] - raw_bounds[0]).max(0.0);
        let span_y = (raw_bounds[3] - raw_bounds[1]).max(0.0);
        let span = span_x.max(span_y);
        let (view_min_x, view_min_y, view_max_x, view_max_y) = if span <= 0.0 {
            // Degenerate (single point): frame a unit box around it.
            let cx = (raw_bounds[0] + raw_bounds[2]) * 0.5;
            let cy = (raw_bounds[1] + raw_bounds[3]) * 0.5;
            (cx - 0.5, cy - 0.5, cx + 0.5, cy + 0.5)
        } else {
            let pad = span * 0.1;
            (
                raw_bounds[0] - pad,
                raw_bounds[1] - pad,
                raw_bounds[2] + pad,
                raw_bounds[3] + pad,
            )
        };
        let view_w = (view_max_x - view_min_x).max(f32::EPSILON);
        let view_h = (view_max_y - view_min_y).max(f32::EPSILON);
        let size = self.width as f32;
        let scale = (size / view_w).min(size / view_h);
        let offset_x = (size - view_w * scale) * 0.5;
        let offset_y = (size - view_h * scale) * 0.5;
        // World (y-up) -> pixel (y-down, flipped).
        let to_pixel = |x: f32, y: f32| -> (f32, f32) {
            (
                offset_x + (x - view_min_x) * scale,
                offset_y + (view_max_y - y) * scale,
            )
        };

        for draw in draws {
            let draw_alpha = if draw.alpha.is_finite() {
                draw.alpha.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let page = self.pages.get(draw.page as usize);
            let Some(draw_indices) = indices.get(
                draw.index_offset as usize
                    ..(draw.index_offset as usize).saturating_add(draw.index_count as usize),
            ) else {
                continue;
            };
            for tri in draw_indices.chunks(3) {
                if tri.len() < 3 {
                    continue;
                }
                // Indices from the render contract are global vertex
                // indices; fall back to `vertex_offset + index` so a
                // local-index producer rasterizes too.
                let resolve = |index: u32| -> Option<&SpineRasterVertex> {
                    vertices
                        .get(index as usize)
                        .or_else(|| vertices.get(index as usize + draw.vertex_offset as usize))
                };
                let (Some(a), Some(b), Some(c)) =
                    (resolve(tri[0]), resolve(tri[1]), resolve(tri[2]))
                else {
                    continue;
                };
                if !a.x.is_finite()
                    || !a.y.is_finite()
                    || !b.x.is_finite()
                    || !b.y.is_finite()
                    || !c.x.is_finite()
                    || !c.y.is_finite()
                {
                    continue;
                }
                let (ax, ay) = to_pixel(a.x, a.y);
                let (bx, by) = to_pixel(b.x, b.y);
                let (cx, cy) = to_pixel(c.x, c.y);
                let denom = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy);
                if denom.abs() < 1e-9 {
                    continue;
                }
                let min_x = ax.min(bx).min(cx).floor().max(0.0) as i32;
                let max_x = ax.max(bx).max(cx).ceil().min(size - 1.0) as i32;
                let min_y = ay.min(by).min(cy).floor().max(0.0) as i32;
                let max_y = ay.max(by).max(cy).ceil().min(size - 1.0) as i32;
                for py in min_y..=max_y {
                    for px in min_x..=max_x {
                        let (sample_x, sample_y) = (px as f32 + 0.5, py as f32 + 0.5);
                        let wa =
                            ((by - cy) * (sample_x - cx) + (cx - bx) * (sample_y - cy)) / denom;
                        let wb =
                            ((cy - ay) * (sample_x - cx) + (ax - cx) * (sample_y - cy)) / denom;
                        let wc = 1.0 - wa - wb;
                        if wa < -1e-6 || wb < -1e-6 || wc < -1e-6 {
                            continue;
                        }
                        let u = wa * a.u + wb * b.u + wc * c.u;
                        let v = wa * a.v + wb * b.v + wc * c.v;
                        let mut src = sample_page(page, u, v);
                        src[3] = (src[3] * draw_alpha).clamp(0.0, 1.0);
                        let base = ((py as u32 * self.width + px as u32) * 4) as usize;
                        let dst = [
                            self.output_pixels[base],
                            self.output_pixels[base + 1],
                            self.output_pixels[base + 2],
                            self.output_pixels[base + 3],
                        ];
                        let out = composite(dst, src, draw.blend);
                        self.output_pixels[base..base + 4].copy_from_slice(&out);
                    }
                }
            }
        }
    }
}

/// Create a rasterizer from in-memory ZIP bytes.
///
/// Opens the bundle via [`crate::bundle::ModelBundle::open_bytes`], reads
/// the atlas page order from the `.atlas` text (so `draw.page` matches
/// atlas order regardless of ZIP member order), and decodes each matched
/// texture entry into an RGBA8 page. A ZIP with no decodable PNGs still
/// returns a rasterizer with an empty page list — draws then paint the
/// solid-white fallback silhouette. Returns null only for null/empty
/// input; bytes that cannot be opened as a ZIP still return a
/// rasterizer with an empty page list (the white fallback), so a
/// corrupt archive degrades to the silhouette instead of failing the
/// load.
///
/// # Safety
/// `zip_bytes` must point to `zip_len` readable bytes (or be null, which
/// returns null). `render_scale` is clamped to `[0.1, 4.0]`.
#[no_mangle]
pub unsafe extern "C" fn anima_spine_raster_create_from_zip(
    zip_bytes: *const u8,
    zip_len: usize,
    render_scale: f32,
) -> *mut AnimaSpineRaster {
    if zip_bytes.is_null() || zip_len == 0 {
        return std::ptr::null_mut();
    }
    // Safety: caller guarantees `zip_len` readable bytes at `zip_bytes`.
    let bytes = unsafe { std::slice::from_raw_parts(zip_bytes, zip_len) };
    let bundle = match crate::bundle::ModelBundle::open_bytes(bytes, "model") {
        Ok(bundle) => bundle,
        // Unopenable bytes (corrupt / non-ZIP) degrade to an empty page
        // list: every draw then paints the solid-white fallback
        // silhouette instead of the caller losing its rasterizer.
        Err(_) => {
            return Box::into_raw(Box::new(AnimaSpineRaster::new(Vec::new(), render_scale)));
        }
    };

    raster_from_bundle(&bundle, render_scale)
}

pub(crate) fn raster_from_bundle(
    bundle: &crate::bundle::ModelBundle,
    render_scale: f32,
) -> *mut AnimaSpineRaster {
    // Atlas page order (authoritative for `draw.page`) plus every image
    // entry in the bundle as the fallback pool.
    let layout = bundle.spine_layout();
    let atlas_order: Vec<String> = layout
        .as_ref()
        .and_then(|layout| {
            bundle
                .entries
                .iter()
                .find(|e| e.zip_path == layout.atlas_zip_path)
        })
        .and_then(|entry| bundle.read_entry(entry).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|text| atlas_page_names(&text))
        .unwrap_or_default();
    let texture_paths: Vec<String> = match &layout {
        Some(layout) => layout.texture_zip_paths.clone(),
        None => bundle
            .entries
            .iter()
            .filter(|e| {
                let lower = e.zip_path.to_lowercase();
                [".png", ".webp", ".jpg", ".jpeg"]
                    .iter()
                    .any(|ext| lower.ends_with(ext))
            })
            .map(|e| e.zip_path.clone())
            .collect(),
    };
    let decode_path = |path: &str| -> Option<PageImage> {
        let entry = bundle.entries.iter().find(|e| e.zip_path == path)?;
        let bytes = bundle.read_entry(entry).ok()?;
        decode_page(&bytes)
    };

    let pages: Vec<PageImage> = if atlas_order.is_empty() {
        texture_paths
            .iter()
            .map(|path| decode_path(path).unwrap_or_else(missing_page))
            .collect()
    } else {
        atlas_order
            .iter()
            .map(|name| {
                let matched = texture_paths
                    .iter()
                    .find(|path| basename(path).eq_ignore_ascii_case(basename(name)));
                matched
                    .and_then(|path| decode_path(path))
                    .unwrap_or_else(missing_page)
            })
            .collect()
    };
    Box::into_raw(Box::new(AnimaSpineRaster::new(pages, render_scale)))
}

/// Create a rasterizer from page PNGs on disk.
///
/// For each entry of `page_names` (in atlas page order), tries
/// `<parent of asset_path>/<page_name>` and decodes it. When a synthetic
/// bundle has no PNG files on disk the page list stays empty (missing
/// entries become white-fallback placeholders), so rasterization of a
/// synthetic bundle paints a real non-zero silhouette instead of
/// returning null. Returns null only when `asset_path` is null.
///
/// # Safety
/// `asset_path` must be a NUL-terminated string (or null, which returns
/// null). `page_names` must point to `page_count` NUL-terminated strings
/// (or be null when `page_count` is 0).
#[no_mangle]
pub unsafe extern "C" fn anima_spine_raster_create_from_dir(
    asset_path: *const c_char,
    page_names: *const *const c_char,
    page_count: usize,
    render_scale: f32,
) -> *mut AnimaSpineRaster {
    if asset_path.is_null() {
        return std::ptr::null_mut();
    }
    // Safety: caller guarantees NUL-terminated `asset_path`.
    let asset = unsafe { CStr::from_ptr(asset_path) }
        .to_string_lossy()
        .into_owned();
    let parent = Path::new(&asset)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();

    let mut pages: Vec<PageImage> = Vec::new();
    if !page_names.is_null() && page_count > 0 {
        // Safety: caller guarantees `page_count` valid C strings.
        let names = unsafe { std::slice::from_raw_parts(page_names, page_count) };
        for name_ptr in names {
            if name_ptr.is_null() {
                pages.push(missing_page());
                continue;
            }
            // Safety: each `page_names[i]` is NUL-terminated per contract.
            let name = unsafe { CStr::from_ptr(*name_ptr) }
                .to_string_lossy()
                .into_owned();
            let on_disk = parent.join(&name);
            let decoded = image::open(&on_disk)
                .ok()
                .map(|image| image.to_rgba8())
                .map(|image| PageImage {
                    width: image.width(),
                    height: image.height(),
                    pixels: image.into_raw(),
                });
            pages.push(decoded.unwrap_or_else(missing_page));
        }
    }
    Box::into_raw(Box::new(AnimaSpineRaster::new(pages, render_scale)))
}

/// Change the output size derived from `render_scale` (clamped to
/// `[0.1, 4.0]`; non-finite values are ignored). Safe on null.
///
/// # Safety
/// `raster` must be a live handle from a create call (or null).
#[no_mangle]
pub unsafe extern "C" fn anima_spine_raster_set_render_scale(
    raster: *mut AnimaSpineRaster,
    render_scale: f32,
) {
    if raster.is_null() || !render_scale.is_finite() {
        return;
    }
    // Safety: caller guarantees a live handle.
    unsafe { &mut *raster }.apply_render_scale(render_scale);
}

/// Rasterize one frame: clears the output to transparent black, then
/// paints every draw's triangles. Null pointers / zero counts are a
/// no-op (the previous output is kept only when `raster` is null; a null
/// geometry slice with a live raster clears to transparent).
///
/// # Safety
/// Each non-null slice pointer must be valid for its count:
/// `vertices`/`vertex_count`, `indices`/`index_count`,
/// `draws`/`draw_count`. Indices are global vertex indices (the
/// `airi_render_*` layout); `vertex_offset + index` is the fallback.
#[no_mangle]
pub unsafe extern "C" fn anima_spine_raster_render(
    raster: *mut AnimaSpineRaster,
    vertices: *const SpineRasterVertex,
    vertex_count: usize,
    indices: *const u32,
    index_count: usize,
    draws: *const SpineRasterDraw,
    draw_count: usize,
) {
    if raster.is_null() {
        return;
    }
    // Safety: caller guarantees each slice is valid for its count.
    let vertices = if vertices.is_null() || vertex_count == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(vertices, vertex_count) }
    };
    let indices = if indices.is_null() || index_count == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(indices, index_count) }
    };
    let draws = if draws.is_null() || draw_count == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(draws, draw_count) }
    };
    // Safety: caller guarantees a live handle.
    unsafe { &mut *raster }.render_frame(vertices, indices, draws);
}

/// Borrow the current output: writes the square size and a pointer/length
/// for the tightly packed premultiplied RGBA8 buffer (`width*height*4`
/// bytes, valid until the next render / scale change / destroy on this
/// raster). `out_*` pointers may be null (skipped). Returns 0 on success,
/// 1 when `raster` is null.
///
/// # Safety
/// Non-null `out_*` pointers must be writable for their pointee types.
#[no_mangle]
pub unsafe extern "C" fn anima_spine_raster_output(
    raster: *const AnimaSpineRaster,
    out_width: *mut u32,
    out_height: *mut u32,
    out_pixels: *mut *const u8,
    out_pixels_len: *mut usize,
) -> i32 {
    if raster.is_null() {
        return 1;
    }
    // Safety: caller guarantees a live handle and writable out-pointers.
    let raster = unsafe { &*raster };
    if !out_width.is_null() {
        unsafe { *out_width = raster.width };
    }
    if !out_height.is_null() {
        unsafe { *out_height = raster.height };
    }
    if !out_pixels.is_null() {
        unsafe { *out_pixels = raster.output_pixels.as_ptr() };
    }
    if !out_pixels_len.is_null() {
        unsafe { *out_pixels_len = raster.output_pixels.len() };
    }
    0
}

/// Destroy a rasterizer (safe on null).
///
/// # Safety
/// `raster` must be a live handle from a create call (or null); must not
/// be used after this call.
#[no_mangle]
pub unsafe extern "C" fn anima_spine_raster_destroy(raster: *mut AnimaSpineRaster) {
    if raster.is_null() {
        return;
    }
    // Safety: caller guarantees a live, uniquely owned handle.
    drop(unsafe { Box::from_raw(raster) });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::io::Write;

    /// Solid-color page.
    fn page(width: u32, height: u32, pixel: [u8; 4]) -> PageImage {
        PageImage {
            width,
            height,
            pixels: image::RgbaImage::from_pixel(width, height, image::Rgba(pixel)).into_raw(),
        }
    }

    /// Page whose rows are solid colors (top row first) for UV-flip tests.
    fn striped_page(rows: &[[u8; 4]]) -> PageImage {
        let height = rows.len() as u32;
        let mut image = image::RgbaImage::new(1, height);
        for (y, row) in rows.iter().enumerate() {
            image.put_pixel(0, y as u32, image::Rgba(*row));
        }
        PageImage {
            width: 1,
            height,
            pixels: image.into_raw(),
        }
    }

    /// Rasterizer over `pages` at `scale`, leaked for the C ABI helpers.
    // Named differently from the ubiquitous local `raster` bindings so
    // callers can keep a handle named `raster` and still build a second.
    fn make_raster(pages: Vec<PageImage>, scale: f32) -> *mut AnimaSpineRaster {
        Box::into_raw(Box::new(AnimaSpineRaster::new(pages, scale)))
    }

    fn destroy(raster: *mut AnimaSpineRaster) {
        unsafe {
            anima_spine_raster_destroy(raster);
        }
    }

    /// Output snapshot `(width, height, pixels)` via the C ABI.
    fn output(raster: *const AnimaSpineRaster) -> (u32, u32, Vec<u8>) {
        let (mut w, mut h, mut ptr, mut len) = (0u32, 0u32, std::ptr::null(), 0usize);
        let rc = unsafe { anima_spine_raster_output(raster, &mut w, &mut h, &mut ptr, &mut len) };
        assert_eq!(rc, 0);
        assert!(!ptr.is_null());
        assert_eq!(len, (w * h * 4) as usize);
        let pixels = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
        (w, h, pixels)
    }

    fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let base = ((y * width + x) * 4) as usize;
        [
            pixels[base],
            pixels[base + 1],
            pixels[base + 2],
            pixels[base + 3],
        ]
    }

    fn center(pixels: &[u8], width: u32, height: u32) -> [u8; 4] {
        pixel(pixels, width, width / 2, height / 2)
    }

    /// Symmetric triangle covering the output center (world origin is
    /// inside it under the fitted-bounds mapping).
    fn cover_triangle() -> (Vec<SpineRasterVertex>, Vec<u32>, Vec<SpineRasterDraw>) {
        let vertices = vec![
            SpineRasterVertex {
                x: -50.0,
                y: -50.0,
                z: 0.0,
                u: 0.0,
                v: 0.0,
            },
            SpineRasterVertex {
                x: 50.0,
                y: -50.0,
                z: 0.0,
                u: 1.0,
                v: 0.0,
            },
            SpineRasterVertex {
                x: 0.0,
                y: 50.0,
                z: 0.0,
                u: 0.5,
                v: 1.0,
            },
        ];
        let indices = vec![0, 1, 2];
        let draws = vec![SpineRasterDraw {
            page: 0,
            blend: 0,
            alpha: 1.0,
            vertex_offset: 0,
            vertex_count: 3,
            index_offset: 0,
            index_count: 3,
        }];
        (vertices, indices, draws)
    }

    fn render(
        raster: *mut AnimaSpineRaster,
        vertices: &[SpineRasterVertex],
        indices: &[u32],
        draws: &[SpineRasterDraw],
    ) {
        unsafe {
            anima_spine_raster_render(
                raster,
                vertices.as_ptr(),
                vertices.len(),
                indices.as_ptr(),
                indices.len(),
                draws.as_ptr(),
                draws.len(),
            )
        };
    }

    fn png_bytes(width: u32, height: u32, pixel: [u8; 4]) -> Vec<u8> {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba(pixel),
        ));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("encode png");
        bytes
    }

    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, data) in entries {
                writer.start_file(*name, options).expect("start zip member");
                writer.write_all(data).expect("write zip member");
            }
            writer.finish().expect("finish zip");
        }
        buf.into_inner()
    }

    /// Is `value` within `tol` of `expected`?
    fn near(value: u8, expected: u8, tol: u8) -> bool {
        value.abs_diff(expected) <= tol
    }

    #[test]
    fn textured_triangle_rasterizes_opaque_texel() {
        let raster = make_raster(vec![page(4, 4, [10, 200, 30, 255])], 0.5);
        let (vertices, indices, draws) = cover_triangle();
        render(raster, &vertices, &indices, &draws);
        let (w, h, pixels) = output(raster);
        assert_eq!((w, h), (256, 256));
        assert_eq!(center(&pixels, w, h), [10, 200, 30, 255]);
        // A corner outside the triangle stays transparent.
        assert_eq!(pixel(&pixels, w, 0, 0), [0, 0, 0, 0]);
        destroy(raster);
    }

    #[test]
    fn uv_v_is_gl_style_top_row_at_v_one() {
        // Rows top-down: red, green, blue. GL-style v=1 samples the top
        // row (red); v=0 samples the bottom row (blue).
        let page = striped_page(&[[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]);
        let top = sample_page(Some(&page), 0.0, 1.0);
        let bottom = sample_page(Some(&page), 0.0, 0.0);
        assert_eq!(top, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(bottom, [0.0, 0.0, 1.0, 1.0]);
        // Missing/empty pages sample as opaque white.
        assert_eq!(sample_page(None, 0.5, 0.5), [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(
            sample_page(Some(&missing_page()), 0.5, 0.5),
            [1.0, 1.0, 1.0, 1.0]
        );
    }

    #[test]
    fn blend_modes_composite_over_opaque_red() {
        // dst = opaque red (page 0); src = opaque green (page 1) at
        // alpha 0.5 (page 1). Expected center pixel per blend mode.
        let cases: &[(i32, [u8; 4], &str)] = &[
            (0, [128, 128, 0, 255], "normal source-over"),
            (1, [255, 128, 0, 255], "additive"),
            (2, [128, 0, 0, 255], "multiply"),
            (3, [255, 128, 0, 255], "screen"),
        ];
        for &(blend, expected, label) in cases {
            let raster = make_raster(
                vec![page(2, 2, [255, 0, 0, 255]), page(2, 2, [0, 255, 0, 255])],
                0.5,
            );
            let (vertices, indices, mut draws) = cover_triangle();
            draws.push(SpineRasterDraw {
                page: 1,
                blend,
                alpha: 0.5,
                vertex_offset: 0,
                vertex_count: 3,
                index_offset: 0,
                index_count: 3,
            });
            render(raster, &vertices, &indices, &draws);
            let (w, h, pixels) = output(raster);
            let got = center(&pixels, w, h);
            for channel in 0..4 {
                assert!(
                    near(got[channel], expected[channel], 2),
                    "{label}: channel {channel} got {got:?}, expected {expected:?}"
                );
            }
            destroy(raster);
        }
    }

    #[test]
    fn draw_alpha_modulates_source_alpha() {
        // Half-alpha red over transparent black -> premultiplied
        // (128, 0, 0, 128); zero alpha paints nothing.
        let half = make_raster(vec![page(2, 2, [255, 0, 0, 255])], 0.5);
        let (vertices, indices, mut draws) = cover_triangle();
        draws[0].alpha = 0.5;
        render(half, &vertices, &indices, &draws);
        let (w, h, pixels) = output(half);
        let got = center(&pixels, w, h);
        assert!(
            near(got[0], 128, 2) && got[1] == 0 && got[2] == 0 && near(got[3], 128, 2),
            "half alpha: {got:?}"
        );
        destroy(half);

        let zero = make_raster(vec![page(2, 2, [255, 0, 0, 255])], 0.5);
        draws[0].alpha = 0.0;
        render(zero, &vertices, &indices, &draws);
        let (w, h, pixels) = output(zero);
        assert_eq!(center(&pixels, w, h), [0, 0, 0, 0]);
        destroy(zero);
    }

    #[test]
    fn fitted_bounds_expand_without_painting_outside_view() {
        // Frame 1 near the origin; frame 2 far away at (1000, 1000). The
        // fitted bounds union-expand, so frame 2 still paints inside
        // the output instead of being fitted away or clipped.
        let raster = make_raster(vec![page(2, 2, [9, 9, 9, 255])], 0.5);
        let (mut vertices, indices, draws) = cover_triangle();
        render(raster, &vertices, &indices, &draws);
        let (_, _, first) = output(raster);
        assert!(first.iter().any(|b| *b != 0));

        for vertex in &mut vertices {
            vertex.x += 1000.0;
            vertex.y += 1000.0;
        }
        render(raster, &vertices, &indices, &draws);
        let (_, _, second) = output(raster);
        assert!(
            second.iter().any(|b| *b != 0),
            "far triangle must still paint"
        );
        destroy(raster);
    }

    #[test]
    fn empty_frame_clears_output() {
        let raster = make_raster(vec![page(2, 2, [255, 255, 255, 255])], 0.5);
        let (vertices, indices, draws) = cover_triangle();
        render(raster, &vertices, &indices, &draws);
        let (_, _, painted) = output(raster);
        assert!(painted.iter().any(|b| *b != 0));
        render(raster, &[], &[], &[]);
        let (_, _, cleared) = output(raster);
        assert!(cleared.iter().all(|b| *b == 0));
        destroy(raster);
    }

    #[test]
    fn render_scale_sizes_output_with_clamps() {
        // 0.5 -> 256, 2.0 -> 1024, 8.0 is clamped to 4.0 -> 2048.
        for (scale, expected) in [(0.5f32, 256u32), (2.0, 1024), (8.0, 2048), (0.1, 64)] {
            let raster = unsafe {
                anima_spine_raster_create_from_dir(
                    CString::new("model.zip").unwrap().as_ptr(),
                    std::ptr::null(),
                    0,
                    scale,
                )
            };
            assert!(!raster.is_null(), "scale {scale}");
            let (w, h, pixels) = output(raster);
            assert_eq!((w, h), (expected, expected), "scale {scale}");
            assert_eq!(pixels.len(), (expected * expected * 4) as usize);
            destroy(raster);
        }
        assert_eq!(output_size(1.0), 512);
        assert_eq!(output_size(f32::NAN), 512);
    }

    #[test]
    fn set_render_scale_resizes_and_ignores_non_finite() {
        let raster = make_raster(vec![], 0.5);
        let (w, _, _) = output(raster);
        assert_eq!(w, 256);
        unsafe {
            anima_spine_raster_set_render_scale(raster, 2.0);
        }
        let (w, h, pixels) = output(raster);
        assert_eq!((w, h), (1024, 1024));
        assert_eq!(pixels.len(), 1024 * 1024 * 4);
        // NaN/inf are ignored (size unchanged); 0 clamps to 0.1 -> 64.
        unsafe {
            anima_spine_raster_set_render_scale(raster, f32::NAN);
        }
        unsafe {
            anima_spine_raster_set_render_scale(raster, f32::INFINITY);
        }
        let (w, _, _) = output(raster);
        assert_eq!(w, 1024);
        unsafe {
            anima_spine_raster_set_render_scale(raster, 0.0);
        }
        let (w, _, _) = output(raster);
        assert_eq!(w, 64);
        destroy(raster);
    }

    #[test]
    fn zip_atlas_png_decodes_in_atlas_page_order() {
        // ZIP member order is [b.png, skeleton, atlas, a.png] but the
        // atlas lists a.png first: page 0 must be red, page 1 blue,
        // regardless of member order.
        let atlas = "a.png\nsize:4,4\nformat:RGBA8888\nfilter:Linear,Linear\nbody\nbounds:0,0,4,4\n\
                     b.png\nsize:4,4\nformat:RGBA8888\nfilter:Linear,Linear\nbody2\nbounds:0,0,4,4\n";
        let skeleton = br#"{"skeleton":{"spine":"4.2.18"},"bones":[{"name":"root"}]}"#;
        let red = png_bytes(4, 4, [255, 0, 0, 255]);
        let blue = png_bytes(4, 4, [0, 0, 255, 255]);
        let zip = build_zip(&[
            ("b.png", &blue),
            ("skeleton.json", skeleton),
            ("model.atlas", atlas.as_bytes()),
            ("a.png", &red),
        ]);
        let raster = unsafe { anima_spine_raster_create_from_zip(zip.as_ptr(), zip.len(), 0.5) };
        assert!(!raster.is_null());
        let (vertices, indices, mut draws) = cover_triangle();
        draws[0].page = 1;
        render(raster, &vertices, &indices, &draws);
        let (w, h, pixels) = output(raster);
        assert_eq!((w, h), (256, 256));
        assert_eq!(
            center(&pixels, w, h),
            [0, 0, 255, 255],
            "page 1 is b.png (blue)"
        );
        draws[0].page = 0;
        render(raster, &vertices, &indices, &draws);
        let (_, _, pixels) = output(raster);
        assert_eq!(
            center(&pixels, w, h),
            [255, 0, 0, 255],
            "page 0 is a.png (red)"
        );
        destroy(raster);
    }

    #[test]
    fn zip_without_pngs_paints_white_silhouette() {
        // A bundle with atlas + skeleton but no PNG entries: rasterizer
        // is non-null and draws paint opaque white.
        let atlas = "synthetic.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,32,32\n";
        let skeleton = br#"{"skeleton":{"spine":"4.2.18"},"bones":[{"name":"root"}]}"#;
        let zip = build_zip(&[
            ("model.atlas", atlas.as_bytes()),
            ("skeleton.json", skeleton),
        ]);
        let raster = unsafe { anima_spine_raster_create_from_zip(zip.as_ptr(), zip.len(), 0.5) };
        assert!(!raster.is_null());
        let (vertices, indices, draws) = cover_triangle();
        render(raster, &vertices, &indices, &draws);
        let (w, h, pixels) = output(raster);
        assert_eq!(center(&pixels, w, h), [255, 255, 255, 255]);
        destroy(raster);
    }

    #[test]
    fn dir_without_pngs_paints_white_silhouette() {
        // Synthetic bundle: no PNG on disk next to the asset. The
        // rasterizer must still be created and paint a white silhouette.
        let dir = tempfile::tempdir().expect("tempdir");
        let asset = dir.path().join("model.bundle");
        let name = CString::new("synthetic.png").unwrap();
        let names: [*const c_char; 1] = [name.as_ptr()];
        let raster = unsafe {
            anima_spine_raster_create_from_dir(
                CString::new(asset.to_str().unwrap()).unwrap().as_ptr(),
                names.as_ptr(),
                1,
                0.5,
            )
        };
        assert!(!raster.is_null());
        let (vertices, indices, draws) = cover_triangle();
        render(raster, &vertices, &indices, &draws);
        let (w, h, pixels) = output(raster);
        assert_eq!(center(&pixels, w, h), [255, 255, 255, 255]);
        destroy(raster);
    }

    #[test]
    fn dir_decodes_png_beside_asset() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("page.png"),
            png_bytes(4, 4, [0, 200, 0, 255]),
        )
        .expect("write page png");
        let asset = dir.path().join("model.zip");
        let name = CString::new("page.png").unwrap();
        let names: [*const c_char; 1] = [name.as_ptr()];
        let raster = unsafe {
            anima_spine_raster_create_from_dir(
                CString::new(asset.to_str().unwrap()).unwrap().as_ptr(),
                names.as_ptr(),
                1,
                0.5,
            )
        };
        assert!(!raster.is_null());
        let (vertices, indices, draws) = cover_triangle();
        render(raster, &vertices, &indices, &draws);
        let (w, h, pixels) = output(raster);
        assert_eq!(center(&pixels, w, h), [0, 200, 0, 255]);
        destroy(raster);
    }

    #[test]
    fn null_arguments_are_safe() {
        assert!(unsafe { anima_spine_raster_create_from_zip(std::ptr::null(), 0, 1.0) }.is_null());
        let byte = 0u8;
        assert!(unsafe { anima_spine_raster_create_from_zip(&byte, 0, 1.0) }.is_null());
        assert!(unsafe {
            anima_spine_raster_create_from_dir(std::ptr::null(), std::ptr::null(), 0, 1.0)
        }
        .is_null());
        assert_eq!(
            unsafe {
                anima_spine_raster_output(
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            },
            1
        );
        unsafe {
            anima_spine_raster_render(
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
            )
        };
        unsafe {
            anima_spine_raster_set_render_scale(std::ptr::null_mut(), 2.0);
        }
        unsafe {
            anima_spine_raster_destroy(std::ptr::null_mut());
        }
    }

    /// Count pixels close to `color` (per-channel tolerance 2), for
    /// multi-page / multi-draw assertions.
    fn count_color(pixels: &[u8], color: [u8; 4]) -> usize {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p.iter().zip(color.iter()).all(|(a, b)| near(*a, *b, 2)))
            .count()
    }

    #[test]
    fn multi_page_atlas_draws_sample_their_own_pages() {
        // Two pages (0 = opaque red, 1 = opaque blue) and one draw per
        // page painting the same center-covering triangle. The draws
        // run back to back, so the second (normal blend over an opaque
        // first) replaces the center with blue; the red-first render
        // proves page 0. Both pixel colors must appear at the triangle
        // location across the two frames, and a single frame holding
        // both draws must still sample blue at the center (source-over
        // of an opaque draw covers whatever painted before it).
        let raster = make_raster(
            vec![page(4, 4, [255, 0, 0, 255]), page(4, 4, [0, 0, 255, 255])],
            0.5,
        );
        let (vertices, indices, mut draws) = cover_triangle();

        draws[0].page = 0;
        render(raster, &vertices, &indices, &draws);
        let (w, h, pixels) = output(raster);
        assert_eq!(center(&pixels, w, h), [255, 0, 0, 255], "draw on page 0");
        assert!(
            count_color(&pixels, [255, 0, 0, 255]) > 1_000,
            "page 0 red paints a real area"
        );

        draws[0].page = 1;
        render(raster, &vertices, &indices, &draws);
        let (_, _, pixels) = output(raster);
        assert_eq!(center(&pixels, w, h), [0, 0, 255, 255], "draw on page 1");
        assert!(
            count_color(&pixels, [0, 0, 255, 255]) > 1_000,
            "page 1 blue paints a real area"
        );

        // Both draws in one frame, page-normal order: the later opaque
        // blue draw covers the center.
        draws.push(SpineRasterDraw {
            page: 1,
            blend: 0,
            alpha: 1.0,
            vertex_offset: 0,
            vertex_count: 3,
            index_offset: 0,
            index_count: 3,
        });
        draws[0].page = 0;
        render(raster, &vertices, &indices, &draws);
        let (_, _, pixels) = output(raster);
        assert_eq!(
            center(&pixels, w, h),
            [0, 0, 255, 255],
            "second opaque draw wins the center"
        );
        destroy(raster);
    }

    #[test]
    fn out_of_bounds_page_falls_back_to_white() {
        // A draw whose page index has no decoded page samples as
        // opaque white (the missing-page fallback) instead of
        // panicking or painting nothing.
        let raster = make_raster(vec![page(4, 4, [255, 0, 0, 255])], 0.5);
        let (vertices, indices, mut draws) = cover_triangle();
        draws[0].page = 99;
        render(raster, &vertices, &indices, &draws);
        let (w, h, pixels) = output(raster);
        assert_eq!(center(&pixels, w, h), [255, 255, 255, 255]);
        assert!(
            count_color(&pixels, [255, 255, 255, 255]) > 1_000,
            "white fallback paints a real area"
        );
        destroy(raster);
    }

    #[test]
    fn degenerate_and_out_of_range_triangles_are_skipped() {
        // Zero-area (collinear / coincident vertices) and triangles
        // with out-of-range vertex indices paint nothing and never
        // panic; a valid triangle in the same frame still paints.
        let raster = make_raster(vec![page(4, 4, [255, 0, 0, 255])], 0.5);
        let (mut vertices, _, draws) = cover_triangle();
        // Collinear degenerate triangle reusing vertex slots 0..2.
        vertices.push(SpineRasterVertex {
            x: 0.0,
            y: -50.0,
            z: 0.0,
            u: 0.5,
            v: 0.0,
        });
        let mut indices: Vec<u32> = vec![0, 3, 1]; // collinear: zero area
                                                   // Valid triangle on the cover vertices.
        indices.extend_from_slice(&[0, 1, 2]);
        // Out-of-range vertex indices (neither global nor offset base).
        indices.extend_from_slice(&[999, 1000, 1001]);
        // Trailing partial triangle (2 indices) is ignored.
        indices.extend_from_slice(&[0, 1]);
        let draw = SpineRasterDraw {
            page: 0,
            blend: 0,
            alpha: 1.0,
            vertex_offset: 0,
            vertex_count: 4,
            index_offset: 0,
            index_count: indices.len() as u32,
        };
        render(raster, &vertices, &indices, &[draw]);
        let (w, h, pixels) = output(raster);
        assert_eq!(
            center(&pixels, w, h),
            [255, 0, 0, 255],
            "the valid triangle still paints"
        );
        destroy(raster);

        // A frame of only a degenerate triangle paints nothing.
        let only_degenerate = make_raster(vec![page(4, 4, [255, 0, 0, 255])], 0.5);
        let points = vec![
            SpineRasterVertex {
                x: 5.0,
                y: 5.0,
                z: 0.0,
                u: 0.0,
                v: 0.0,
            },
            SpineRasterVertex {
                x: 5.0,
                y: 5.0,
                z: 0.0,
                u: 1.0,
                v: 0.0,
            },
            SpineRasterVertex {
                x: 5.0,
                y: 5.0,
                z: 0.0,
                u: 0.5,
                v: 1.0,
            },
        ];
        let draw = SpineRasterDraw {
            index_count: 3,
            ..draws[0]
        };
        render(only_degenerate, &points, &[0, 1, 2], &[draw]);
        let (_, _, pixels) = output(only_degenerate);
        assert!(
            pixels.iter().all(|b| *b == 0),
            "coincident-vertex triangle paints nothing"
        );
        destroy(only_degenerate);
    }

    #[test]
    fn viewport_edge_triangles_clip_to_output_bounds() {
        // Triangles extending far beyond the fitted view (negative and
        // positive sides) clip to the output rectangle: painted pixels
        // stay in `[0, 256) x [0, 256)`, the buffer keeps its exact
        // length, and edge/corner pixels receive paint.
        let raster = make_raster(
            vec![page(2, 2, [255, 0, 0, 255]), page(2, 2, [0, 0, 255, 255])],
            0.5,
        );
        let vertices = vec![
            // Oversized right triangle spilling past every edge; its
            // legs along the bottom and right sides leave the
            // top-left output corner inside the triangle.
            SpineRasterVertex {
                x: -10_000.0,
                y: 10_000.0,
                z: 0.0,
                u: 0.0,
                v: 1.0,
            },
            SpineRasterVertex {
                x: -10_000.0,
                y: -10_000.0,
                z: 0.0,
                u: 0.0,
                v: 0.0,
            },
            SpineRasterVertex {
                x: 10_000.0,
                y: -10_000.0,
                z: 0.0,
                u: 1.0,
                v: 0.0,
            },
            // Triangle entirely outside the first frame's bounds,
            // extending the fitted view on the positive-x side.
            SpineRasterVertex {
                x: 20_000.0,
                y: 20_000.0,
                z: 0.0,
                u: 0.0,
                v: 0.0,
            },
            SpineRasterVertex {
                x: 30_000.0,
                y: 20_000.0,
                z: 0.0,
                u: 1.0,
                v: 0.0,
            },
            SpineRasterVertex {
                x: 25_000.0,
                y: 30_000.0,
                z: 0.0,
                u: 0.5,
                v: 1.0,
            },
        ];
        let indices: Vec<u32> = vec![0, 1, 2, 3, 4, 5];
        let draws = vec![
            SpineRasterDraw {
                page: 0,
                blend: 0,
                alpha: 1.0,
                vertex_offset: 0,
                vertex_count: 6,
                index_offset: 0,
                index_count: 3,
            },
            SpineRasterDraw {
                page: 1,
                blend: 0,
                alpha: 1.0,
                vertex_offset: 0,
                vertex_count: 6,
                index_offset: 3,
                index_count: 3,
            },
        ];
        render(raster, &vertices, &indices, &draws);
        let (w, h, pixels) = output(raster);
        assert_eq!(pixels.len(), (w * h * 4) as usize);
        // The fitted view always contains every vertex (10% margin),
        // so extreme world coordinates paint inside the output
        // rectangle instead of indexing outside it: a large interior
        // area is red, the far-away second triangle is blue, and the
        // margin corners stay transparent. No pixel is ever written
        // outside `[0, w) x [0, h)` (the buffer keeps its exact
        // length and every painted pixel sits at a valid index).
        assert!(
            count_color(&pixels, [255, 0, 0, 255]) > 5_000,
            "oversized negative/positive triangle paints a large area"
        );
        assert_eq!(pixel(&pixels, w, 0, 0), [0, 0, 0, 0], "margin corner");
        assert_eq!(
            pixel(&pixels, w, w - 1, h - 1),
            [0, 0, 0, 0],
            "opposite margin corner"
        );
        // The far-away second triangle paints within bounds too.
        assert!(
            count_color(&pixels, [0, 0, 255, 255]) > 0,
            "off-view triangle still paints inside the output"
        );
        destroy(raster);
    }

    #[test]
    fn alpha_out_of_range_clamps() {
        // alpha > 1 clamps to 1 (fully opaque paint); negative alpha
        // clamps to 0 and paints nothing.
        let (vertices, indices, mut draws) = cover_triangle();

        let over = make_raster(vec![page(2, 2, [255, 0, 0, 255])], 0.5);
        draws[0].alpha = 2.5;
        render(over, &vertices, &indices, &draws);
        let (w, h, pixels) = output(over);
        assert_eq!(center(&pixels, w, h), [255, 0, 0, 255]);
        destroy(over);

        let under = make_raster(vec![page(2, 2, [255, 0, 0, 255])], 0.5);
        draws[0].alpha = -0.5;
        render(under, &vertices, &indices, &draws);
        let (_, _, pixels) = output(under);
        assert_eq!(center(&pixels, w, h), [0, 0, 0, 0]);
        destroy(under);
    }

    #[test]
    fn unknown_blend_falls_back_to_normal() {
        // blend 99 (and negative blends) take the normal source-over
        // path, identical to blend 0: half-alpha green over opaque red
        // yields the normal result (128, 128, 0, 255).
        for blend in [99i32, -1] {
            let raster = make_raster(
                vec![page(2, 2, [255, 0, 0, 255]), page(2, 2, [0, 255, 0, 255])],
                0.5,
            );
            let (vertices, indices, mut draws) = cover_triangle();
            draws.push(SpineRasterDraw {
                page: 1,
                blend,
                alpha: 0.5,
                vertex_offset: 0,
                vertex_count: 3,
                index_offset: 0,
                index_count: 3,
            });
            render(raster, &vertices, &indices, &draws);
            let (w, h, pixels) = output(raster);
            let got = center(&pixels, w, h);
            for channel in 0..4 {
                assert!(
                    near(got[channel], [128, 128, 0, 255][channel], 2),
                    "blend {blend}: channel {channel} got {got:?}"
                );
            }
            destroy(raster);
        }
    }

    #[test]
    fn dynamic_render_scale_resizes_output() {
        // 0.5 -> 256, 2.0 -> 1024, NaN ignored (existing coverage
        // pins the creation-time sizes and the clamp floor; this pins
        // repeated dynamic resizes on one handle).
        let raster = make_raster(vec![], 1.0);
        let (w, h, pixels) = output(raster);
        assert_eq!((w, h), (512, 512));
        assert_eq!(pixels.len(), 512 * 512 * 4);

        unsafe { anima_spine_raster_set_render_scale(raster, 0.5) };
        let (w, h, pixels) = output(raster);
        assert_eq!((w, h), (256, 256));
        assert_eq!(pixels.len(), 256 * 256 * 4);

        unsafe { anima_spine_raster_set_render_scale(raster, 2.0) };
        let (w, h, pixels) = output(raster);
        assert_eq!((w, h), (1024, 1024));
        assert_eq!(pixels.len(), 1024 * 1024 * 4);

        unsafe { anima_spine_raster_set_render_scale(raster, f32::NAN) };
        let (w, _, _) = output(raster);
        assert_eq!(w, 1024, "NaN scale is ignored");
        destroy(raster);
    }

    #[test]
    fn null_pointer_ffi_calls_are_safe() {
        // Every entry point tolerates null handles, null buffers and
        // null out-pointers without crashing.
        unsafe {
            anima_spine_raster_set_render_scale(std::ptr::null_mut(), 2.0);
            anima_spine_raster_set_render_scale(std::ptr::null_mut(), f32::NAN);
            anima_spine_raster_destroy(std::ptr::null_mut());
        }
        assert_eq!(
            unsafe {
                anima_spine_raster_output(
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            },
            1
        );
        // Live raster, null render buffers: clears to transparent.
        let raster = make_raster(vec![page(2, 2, [255, 0, 0, 255])], 0.5);
        let (vertices, indices, draws) = cover_triangle();
        render(raster, &vertices, &indices, &draws);
        let (_, _, painted) = output(raster);
        assert!(painted.iter().any(|b| *b != 0));
        unsafe {
            anima_spine_raster_render(
                raster,
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
            );
        }
        let (_, _, cleared) = output(raster);
        assert!(cleared.iter().all(|b| *b == 0));
        // Null out-pointers are skipped; the call still succeeds.
        assert_eq!(
            unsafe {
                anima_spine_raster_output(
                    raster,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            },
            0
        );
        destroy(raster);
    }

    #[test]
    fn corrupt_zip_bytes_return_fallback_rasterizer() {
        // Non-ZIP bytes degrade to a valid rasterizer with an empty
        // page list: draws paint the opaque-white fallback silhouette
        // instead of returning null (which would fail the C++ load).
        let garbage = b"this is definitely not a zip archive at all........";
        let raster =
            unsafe { anima_spine_raster_create_from_zip(garbage.as_ptr(), garbage.len(), 0.5) };
        assert!(
            !raster.is_null(),
            "corrupt bytes must still yield a rasterizer"
        );
        let (w, h, _) = output(raster);
        assert_eq!((w, h), (256, 256));
        let (vertices, indices, draws) = cover_triangle();
        render(raster, &vertices, &indices, &draws);
        let (_, _, pixels) = output(raster);
        assert_eq!(center(&pixels, w, h), [255, 255, 255, 255]);
        destroy(raster);
    }

    #[test]
    fn atlas_page_names_follow_size_lines() {
        let atlas = "first.png\nsize:64,64\nformat:RGBA8888\n\nregion-a\nbounds:0,0,10,10\n\
                     second.png\nsize:32,32\nformat:RGBA8888\n\nregion-b\nbounds:0,0,5,5\n";
        assert_eq!(atlas_page_names(atlas), vec!["first.png", "second.png"]);
    }
}

#[cfg(test)]
mod tdd_w158_tests {
    use super::*;

    fn near4(got: [f32; 4], expected: [f32; 4]) {
        for i in 0..4 {
            assert!(
                (got[i] - expected[i]).abs() <= 1e-6,
                "channel {i}: got {got:?}, expected {expected:?}"
            );
        }
    }

    /// 2x2 page: top row red/green, bottom row blue/white.
    fn quad_page() -> PageImage {
        PageImage {
            width: 2,
            height: 2,
            pixels: vec![
                255, 0, 0, 255, 0, 255, 0, 255, //
                0, 0, 255, 255, 255, 255, 255, 255,
            ],
        }
    }

    #[test]
    fn clamped_render_scale_bounds_and_nonfinite() {
        assert_eq!(clamped_render_scale(f32::NAN), 1.0);
        assert_eq!(clamped_render_scale(f32::INFINITY), 1.0);
        assert_eq!(clamped_render_scale(f32::NEG_INFINITY), 1.0);
        assert_eq!(clamped_render_scale(-100.0), 0.1);
        assert_eq!(clamped_render_scale(-0.0), 0.1);
        assert_eq!(clamped_render_scale(0.0), 0.1);
        assert_eq!(clamped_render_scale(0.09), 0.1);
        assert_eq!(clamped_render_scale(0.1), 0.1);
        assert_eq!(clamped_render_scale(2.5), 2.5);
        assert_eq!(clamped_render_scale(4.0), 4.0);
        assert_eq!(clamped_render_scale(4.1), 4.0);
        assert_eq!(clamped_render_scale(1e30), 4.0);
        assert_eq!(clamped_render_scale(f32::MAX), 4.0);
    }

    #[test]
    fn output_size_rounding_and_extremes() {
        // Non-finite fallback goes through scale 1.0 (512), not a clamp bound.
        assert_eq!(output_size(f32::NEG_INFINITY), 512);
        assert_eq!(output_size(f32::INFINITY), 512);
        assert_eq!(output_size(-10.0), 64);
        assert_eq!(output_size(0.0), 64);
        // Rounding just above/below .5px, and just under the 2048 cap.
        assert_eq!(output_size(0.126), 65); // 64.512 -> 65
        assert_eq!(output_size(0.999), 511); // 511.488 -> 511
        assert_eq!(output_size(1.001), 513); // 512.512 -> 513
        assert_eq!(output_size(3.999), 2047); // 2047.488 -> 2047
        assert_eq!(output_size(4.0), 2048);
        assert_eq!(output_size(f32::MAX), 2048);
    }

    #[test]
    fn atlas_page_names_empty_and_no_size_line() {
        assert!(atlas_page_names("").is_empty());
        assert!(atlas_page_names("   \n\n\t\n").is_empty());
        // A region name followed by `bounds:` is not a page.
        assert!(atlas_page_names("only-region\nbounds:0,0,1,1\n").is_empty());
        // Bare name at EOF has no following line at all.
        assert!(atlas_page_names("bare-eof.png").is_empty());
        // `size:` must be the *next* non-empty line; a `format:` in
        // between disqualifies the candidate.
        assert!(atlas_page_names("a.png\nformat:RGBA8888\nsize:1,1\n").is_empty());
        // A name containing ':' is treated as a key line, never a page.
        assert!(atlas_page_names("weird:name.png\nsize:1,1\n").is_empty());
    }

    #[test]
    fn atlas_page_names_blank_lines_indent_and_crlf() {
        // Blank lines before `size:` are skipped, the size line may be
        // indented, and the page name is trimmed.
        let atlas = "  spaced.png  \n\n  size:8,8\nregion\nbounds:0,0,2,2\n";
        assert_eq!(atlas_page_names(atlas), vec!["spaced.png".to_string()]);
        // CRLF line endings still recognise pages.
        let atlas = "crlf.png\r\nsize:2,2\r\nregion\r\nbounds:0,0,1,1\r\n";
        assert_eq!(atlas_page_names(atlas), vec!["crlf.png".to_string()]);
        // Two pages back-to-back with no region lines between them.
        let atlas = "one.png\nsize:1,1\ntwo.png\nsize:2,2\n";
        assert_eq!(
            atlas_page_names(atlas),
            vec!["one.png".to_string(), "two.png".to_string()]
        );
    }

    #[test]
    fn basename_separators_and_edges() {
        assert_eq!(basename("a/b/c.png"), "c.png");
        assert_eq!(basename("a\\b\\c.png"), "c.png");
        assert_eq!(basename("a/b\\c.png"), "c.png");
        assert_eq!(basename("a\\b/c.png"), "c.png");
        assert_eq!(basename("no-separator.png"), "no-separator.png");
        assert_eq!(basename(""), "");
        assert_eq!(basename("/"), "");
        assert_eq!(basename("\\"), "");
        assert_eq!(basename("a/b/"), "");
        assert_eq!(basename("a\\"), "");
        assert_eq!(basename("/rooted.png"), "rooted.png");
        assert_eq!(basename("dir/.hidden"), ".hidden");
    }

    #[test]
    fn decode_page_rejects_invalid_bytes() {
        assert!(decode_page(&[]).is_none());
        assert!(decode_page(b"not an image at all").is_none());
        assert!(decode_page(&[0u8; 64]).is_none());
        // Truncated PNG signature / header.
        assert!(decode_page(&[0x89, b'P', b'N', b'G', 0, 0, 0]).is_none());
        assert!(decode_page(b"\x89PNG\r\n\x1a\n").is_none());
    }

    #[test]
    fn decode_page_decodes_valid_png_dimensions_and_pixels() {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2,
            1,
            image::Rgba([9, 8, 7, 6]),
        ));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("encode png");
        let page = decode_page(&bytes).expect("valid png decodes");
        assert_eq!((page.width, page.height), (2, 1));
        assert_eq!(page.pixels, vec![9, 8, 7, 6, 9, 8, 7, 6]);
    }

    #[test]
    fn missing_page_is_zero_sized_placeholder() {
        let page = missing_page();
        assert_eq!(page.width, 0);
        assert_eq!(page.height, 0);
        assert!(page.pixels.is_empty());

        let green = PageImage {
            width: 1,
            height: 1,
            pixels: vec![0, 255, 0, 255],
        };
        let mut raster = AnimaSpineRaster::new(vec![page, green], 0.1);
        let vertices = [(-1.0, -1.0), (1.0, -1.0), (0.0, 1.0)].map(|(x, y)| SpineRasterVertex {
            x,
            y,
            ..Default::default()
        });
        let center = ((raster.height / 2 * raster.width + raster.width / 2) * 4) as usize;
        for (slot, expected) in [(0, [128, 128, 128, 128]), (1, [0, 128, 0, 128])] {
            let draw = SpineRasterDraw {
                page: slot,
                blend: 0,
                alpha: 0.5,
                vertex_count: 3,
                index_count: 3,
                ..Default::default()
            };
            raster.render_frame(&vertices, &[0, 1, 2], &[draw]);
            assert_eq!(
                &raster.output_pixels[center..center + 4],
                &expected,
                "slot {slot}"
            );
            assert_eq!(&raster.output_pixels[..4], &[0, 0, 0, 0], "slot {slot}");
        }
    }

    #[test]
    fn sample_page_clamps_uv_and_nonfinite_to_edges() {
        let page = quad_page();
        // u clamped to 0/1 selects the edge columns; v is GL-style.
        near4(sample_page(Some(&page), -3.0, 1.0), [1.0, 0.0, 0.0, 1.0]);
        near4(sample_page(Some(&page), 5.0, 1.0), [0.0, 1.0, 0.0, 1.0]);
        near4(sample_page(Some(&page), 5.0, -2.0), [1.0, 1.0, 1.0, 1.0]);
        near4(sample_page(Some(&page), -3.0, -2.0), [0.0, 0.0, 1.0, 1.0]);
        // Non-finite UVs map to 0.0: left column, bottom row.
        near4(
            sample_page(Some(&page), f32::NAN, f32::NAN),
            [0.0, 0.0, 1.0, 1.0],
        );
        near4(
            sample_page(Some(&page), f32::INFINITY, f32::NEG_INFINITY),
            [0.0, 0.0, 1.0, 1.0],
        );
        near4(
            sample_page(Some(&page), f32::NAN, 1.0),
            [1.0, 0.0, 0.0, 1.0],
        );
        // A 1x1 page samples its only texel at every UV.
        let single = PageImage {
            width: 1,
            height: 1,
            pixels: vec![10, 20, 30, 40],
        };
        let expected = [10.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 40.0 / 255.0];
        near4(sample_page(Some(&single), 0.0, 0.0), expected);
        near4(sample_page(Some(&single), 1.0, 1.0), expected);
        near4(sample_page(Some(&single), 99.0, -99.0), expected);
    }

    #[test]
    fn sample_page_bilinear_midpoint() {
        let page = quad_page();
        // Centre of a 2x2 page averages all four texels.
        near4(sample_page(Some(&page), 0.5, 0.5), [0.5, 0.5, 0.5, 1.0]);
        // Horizontal midpoint of the top row: red/green average.
        near4(sample_page(Some(&page), 0.5, 1.0), [0.5, 0.5, 0.0, 1.0]);
    }

    #[test]
    fn sample_page_truncated_pixels_default_white_and_zero_dims_white() {
        // Only texel (0,0) present; missing bytes default to 1.0.
        let truncated = PageImage {
            width: 2,
            height: 2,
            pixels: vec![0, 0, 0, 255],
        };
        near4(
            sample_page(Some(&truncated), 0.0, 1.0),
            [0.0, 0.0, 0.0, 1.0],
        );
        near4(
            sample_page(Some(&truncated), 1.0, 0.0),
            [1.0, 1.0, 1.0, 1.0],
        );
        // Zero dimension with non-empty pixels still counts as missing.
        let zero_height = PageImage {
            width: 2,
            height: 0,
            pixels: vec![255; 8],
        };
        assert_eq!(
            sample_page(Some(&zero_height), 0.5, 0.5),
            [1.0, 1.0, 1.0, 1.0]
        );
        let zero_width = PageImage {
            width: 0,
            height: 2,
            pixels: vec![255; 8],
        };
        assert_eq!(
            sample_page(Some(&zero_width), 0.5, 0.5),
            [1.0, 1.0, 1.0, 1.0]
        );
    }

    #[test]
    fn lerp4_endpoints_midpoint_extrapolation_and_nan() {
        let a = [0.0, 10.0, 20.0, 30.0];
        let b = [10.0, 20.0, 30.0, 40.0];
        assert_eq!(lerp4(a, b, 0.0), a);
        assert_eq!(lerp4(a, b, 1.0), b);
        assert_eq!(lerp4(a, b, 0.5), [5.0, 15.0, 25.0, 35.0]);
        // t outside [0, 1] extrapolates linearly.
        assert_eq!(lerp4(a, b, 2.0), [20.0, 30.0, 40.0, 50.0]);
        assert_eq!(lerp4(a, b, -1.0), [-10.0, 0.0, 10.0, 20.0]);
        // Identical endpoints are invariant for finite t.
        assert_eq!(lerp4([1.0; 4], [1.0; 4], 0.25), [1.0; 4]);
        // NaN t poisons every channel.
        assert!(lerp4(a, b, f32::NAN).iter().all(|v| v.is_nan()));
        // Infinite t: zero-difference channels become NaN (0 * inf).
        let blown = lerp4([1.0, 1.0, 1.0, 1.0], [1.0, 2.0, 1.0, 1.0], f32::INFINITY);
        assert!(blown[0].is_nan() && blown[2].is_nan() && blown[3].is_nan());
        assert_eq!(blown[1], f32::INFINITY);
    }

    #[test]
    fn composite_normal_over_transparent_and_premultiplied_dst() {
        // Half-alpha red over transparent black stays half-strength.
        assert_eq!(
            composite([0, 0, 0, 0], [1.0, 0.0, 0.0, 0.5], 0),
            [128, 0, 0, 128]
        );
        // Opaque green fully replaces a premultiplied half-red dst.
        assert_eq!(
            composite([128, 0, 0, 128], [0.0, 1.0, 0.0, 1.0], 0),
            [0, 255, 0, 255]
        );
        // Half-alpha green over premultiplied half-red:
        // rgb = (0, .5, 0) + (.502, 0, 0) * .5, alpha = .5 + .502*.5.
        assert_eq!(
            composite([128, 0, 0, 128], [0.0, 1.0, 0.0, 0.5], 0),
            [64, 128, 0, 192]
        );
    }

    #[test]
    fn composite_additive_saturates_and_differs_from_normal() {
        // Same inputs as the normal case above; additive adds the
        // premultiplied source instead of scaling the destination down.
        assert_eq!(
            composite([128, 0, 0, 128], [0.0, 1.0, 0.0, 0.5], 1),
            [128, 128, 0, 192]
        );
        // Channel sums above 1.0 clamp at 255.
        assert_eq!(
            composite([200, 100, 50, 255], [1.0, 1.0, 1.0, 1.0], 1),
            [255, 255, 255, 255]
        );
    }

    #[test]
    fn composite_multiply_and_screen_formulas() {
        // Premultiplied mid-grey dst, opaque red src distinguishes all
        // four modes: multiply keeps only the red channel's share of
        // dst; screen lifts every channel.
        let dst = [128, 128, 128, 128];
        let src = [1.0, 0.0, 0.0, 1.0];
        assert_eq!(composite(dst, src, 0), [255, 0, 0, 255]);
        assert_eq!(composite(dst, src, 1), [255, 128, 128, 255]);
        assert_eq!(composite(dst, src, 2), [128, 0, 0, 255]);
        assert_eq!(composite(dst, src, 3), [255, 128, 128, 255]);
        // Multiply/screen with a zero-alpha source leave dst untouched.
        let dst = [10, 20, 30, 40];
        assert_eq!(composite(dst, [1.0, 1.0, 1.0, 0.0], 2), dst);
        assert_eq!(composite(dst, [1.0, 1.0, 1.0, 0.0], 3), dst);
    }

    #[test]
    fn composite_unknown_modes_fall_back_to_normal() {
        let cases: &[([u8; 4], [f32; 4])] = &[
            ([128, 0, 0, 128], [0.0, 1.0, 0.0, 0.5]),
            ([0, 0, 0, 0], [1.0, 0.5, 0.25, 0.5]),
            ([255, 255, 255, 255], [0.0, 0.0, 0.0, 0.25]),
        ];
        for &(dst, src) in cases {
            let normal = composite(dst, src, 0);
            for blend in [4i32, 99, -100, i32::MIN, i32::MAX] {
                assert_eq!(
                    composite(dst, src, blend),
                    normal,
                    "blend {blend} dst {dst:?} src {src:?}"
                );
            }
        }
    }

    #[test]
    fn composite_alpha_clamping_and_out_of_range_src() {
        // src alpha > 1 clamps to opaque.
        assert_eq!(
            composite([0, 0, 0, 0], [1.0, 0.0, 0.0, 2.0], 0),
            [255, 0, 0, 255]
        );
        // Negative src alpha clamps to 0: dst passes through unchanged
        // in every mode that mixes by src alpha, additive included.
        let dst = [10, 20, 30, 40];
        for blend in [0, 1, 2, 3] {
            assert_eq!(
                composite(dst, [1.0, 1.0, 1.0, -1.0], blend),
                dst,
                "blend {blend}"
            );
        }
        // src RGB above 1.0 saturates in the final byte clamp.
        assert_eq!(
            composite([0, 0, 0, 0], [2.0, 0.0, 0.0, 1.0], 0),
            [255, 0, 0, 255]
        );
        // Negative src RGB clamps at 0, alpha still composites.
        assert_eq!(
            composite([0, 0, 0, 0], [-1.0, 0.0, 0.0, 0.5], 0),
            [0, 0, 0, 128]
        );
    }
}
