// SPDX-License-Identifier: MIT
//! CPU rasterizer for Cubism Core drawables into a `512x512` RGBA8 page.
//!
//! Coordinates follow the Cubism canvas: `x` in `[-w/2+origin_x,
//! w/2+origin_x]`-style space with **Y up**, fitted centered into the
//! output page with aspect ratio preserved and flipped to Y-down
//! raster space. Texture UVs use the OpenGL convention (`v=0` at the
//! bottom), so sampling reads `(u, 1.0 - v)`.
//!
//! Clipping masks rasterize each mask drawable's alpha into a scratch
//! `512x512` `u8` buffer (inverted when the mask drawable sets the
//! inverted-mask flag) and multiply the masked fragment's alpha.
//! Blend modes follow the Cubism constant flags: additive,
//! multiplicative, else Porter-Duff source-over (normal).

use anyhow::{anyhow, Result};

use super::model3::DecodedTexture;

/// The fixed output page edge length in pixels.
pub const OUTPUT_SIZE: u32 = 512;

/// One drawable as handed across the C ABI (mirrors the frozen
/// `AnimaLive2dDrawable` struct in [`super`]).
#[derive(Debug, Clone, PartialEq)]
pub struct RasterDrawable {
    /// Index into the model's texture list.
    pub texture_index: i32,
    /// Ascending paint order; lower draws first.
    pub render_order: i32,
    /// Drawable opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// Constant flags: bit0 additive, bit1 multiplicative,
    /// bit2 double-sided, bit3 inverted mask.
    pub constant_flags: u8,
    /// Dynamic flags: bit0 visible.
    pub dynamic_flags: u8,
    /// Indices into the drawable slice used as clipping masks.
    pub masks: Vec<i32>,
    /// Interleaved `(x, y)` canvas-space vertex positions.
    pub positions: Vec<f32>,
    /// Interleaved `(u, v)` texture coordinates.
    pub uvs: Vec<f32>,
    /// Triangle indices into the vertex arrays.
    pub indices: Vec<u16>,
}

/// Canvas mapping from Cubism coordinates to raster pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasMapping {
    /// Cubism canvas width in model units.
    pub canvas_width: f32,
    /// Cubism canvas height in model units.
    pub canvas_height: f32,
    /// Canvas origin X in Cubism coordinates.
    pub origin_x: f32,
    /// Canvas origin Y in Cubism coordinates.
    pub origin_y: f32,
    /// Pixels per (Cubism) unit.
    pub ppu: f32,
}

impl CanvasMapping {
    /// Mapping with sane fallbacks for zero/negative canvas extents.
    pub fn new(
        canvas_width: f32,
        canvas_height: f32,
        origin_x: f32,
        origin_y: f32,
        ppu: f32,
    ) -> Self {
        Self {
            canvas_width: if canvas_width > 0.0 {
                canvas_width
            } else {
                1.0
            },
            canvas_height: if canvas_height > 0.0 {
                canvas_height
            } else {
                1.0
            },
            origin_x,
            origin_y,
            ppu: if ppu > 0.0 { ppu } else { 1.0 },
        }
    }

    /// Page scale (page pixels per canvas pixel) fitting the whole
    /// canvas inside the page, aspect preserved:
    /// `min(page / size.x, page / size.y)`. Cubism canvas
    /// `size`/`origin` are already in pixels (`csmReadCanvasInfo`);
    /// `ppu` converts model units to canvas pixels first, then this
    /// scale fits the canvas into the page.
    pub fn fit_scale(&self, page: u32) -> f32 {
        let page = page as f32;
        let fit_w = page / self.canvas_width.max(f32::EPSILON);
        let fit_h = page / self.canvas_height.max(f32::EPSILON);
        fit_w.min(fit_h).max(f32::EPSILON)
    }

    /// Map a Cubism `(x, y)` point (Y up) to raster `(px, py)` (Y down).
    ///
    /// Canvas pixels: `cx = x * ppu + origin.x`, `cy = y * ppu +
    /// origin.y` (origin is where model `(0,0)` sits in canvas
    /// pixels). Model coordinates span `[-origin/ppu,
    /// (size-origin)/ppu]` per axis. Page: `px = cx * fit + off_x`,
    /// `py = page - (cy * fit + off_y)` with centering offsets, so
    /// the canvas is centered in the page with aspect preserved.
    pub fn map_point(&self, x: f32, y: f32, page: u32) -> (f32, f32) {
        let page_f = page as f32;
        let fit = self.fit_scale(page);
        let off_x = (page_f - self.canvas_width * fit) * 0.5;
        let off_y = (page_f - self.canvas_height * fit) * 0.5;
        let px = (x * self.ppu + self.origin_x) * fit + off_x;
        let py = page_f - ((y * self.ppu + self.origin_y) * fit + off_y);
        (px, py)
    }
}

/// Blend mode resolved from a drawable's constant flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendModeKind {
    /// Porter-Duff source-over (normal).
    Normal,
    /// Additive (`dst + src`).
    Additive,
    /// Multiplicative (`dst * src`).
    Multiplicative,
}

impl BlendModeKind {
    /// Resolve from constant flags: additive wins, then multiplicative.
    pub fn from_flags(constant_flags: u8) -> Self {
        if constant_flags & 1 != 0 {
            BlendModeKind::Additive
        } else if constant_flags & 2 != 0 {
            BlendModeKind::Multiplicative
        } else {
            BlendModeKind::Normal
        }
    }
}

/// Render `drawables` (in slice order; painted by `render_order`) into
/// a fresh `512x512` RGBA8 page. Skips invisible / transparent /
/// degenerate drawables. Drop shadow composites behind the character
/// when `shadow_enabled`.
pub fn rasterize(
    textures: &[DecodedTexture],
    mapping: CanvasMapping,
    drawables: &[RasterDrawable],
    shadow_enabled: bool,
) -> Result<Vec<u8>> {
    let page = OUTPUT_SIZE as usize;
    let mut frame = vec![0u8; page * page * 4];

    // Paint order: stable ascending render_order.
    let mut order: Vec<usize> = (0..drawables.len()).collect();
    order.sort_by_key(|&i| drawables[i].render_order);

    let mut shadow_layer: Vec<u8> = Vec::new();
    if shadow_enabled {
        shadow_layer = vec![0u8; page * page * 4];
        for &index in &order {
            let drawable = &drawables[index];
            if !is_visible(drawable) {
                continue;
            }
            let Some(texture) = textures.get(drawable.texture_index.max(0) as usize) else {
                continue;
            };
            rasterize_drawable(
                &mut shadow_layer,
                texture,
                drawable,
                &mapping,
                1.0,
                BlendModeKind::Normal,
                None,
            );
        }
        // Soften: blur the shadow layer in place (cheap box blur),
        // then tint it to a dark translucent shadow color below.
        box_blur_alpha(&mut shadow_layer, page, 2);
    }

    // Mask drawables referenced by any drawable paint only as clips,
    // never as visible geometry (Cubism resolves masks separately).
    let mask_indices: std::collections::HashSet<i32> = drawables
        .iter()
        .flat_map(|d| d.masks.iter().copied())
        .collect();

    for &index in &order {
        if mask_indices.contains(&(index as i32)) {
            continue;
        }
        let drawable = &drawables[index];
        if !is_visible(drawable) {
            continue;
        }
        let Some(texture) = texture_for(textures, drawable) else {
            continue;
        };
        let blend = BlendModeKind::from_flags(drawable.constant_flags);
        let mask = build_mask(drawables, drawable, textures, &mapping);
        rasterize_drawable(
            &mut frame,
            texture,
            drawable,
            &mapping,
            drawable.opacity.clamp(0.0, 1.0),
            blend,
            mask.as_deref(),
        );
    }

    if shadow_enabled {
        composite_shadow(&mut frame, &shadow_layer, page);
    }
    Ok(frame)
}

/// A drawable paints only when visible, opaque enough, and non-degenerate.
fn is_visible(drawable: &RasterDrawable) -> bool {
    (drawable.dynamic_flags & 1) != 0
        && drawable.opacity > 0.0
        && drawable.positions.len() >= 6
        && drawable.uvs.len() >= 6
        && drawable.indices.len() >= 3
}

/// Resolve the texture page a drawable samples, if any exists.
fn texture_for<'a>(
    textures: &'a [DecodedTexture],
    drawable: &RasterDrawable,
) -> Option<&'a DecodedTexture> {
    if drawable.texture_index < 0 {
        return None;
    }
    textures.get(drawable.texture_index as usize)
}

/// Build the scratch alpha mask for `drawable`, or `None` unmasked.
///
/// Each mask drawable is rasterized (alpha only) into a `512x512`
/// buffer; inverted-mask flags flip it. Multiple masks intersect.
fn build_mask(
    drawables: &[RasterDrawable],
    drawable: &RasterDrawable,
    textures: &[DecodedTexture],
    mapping: &CanvasMapping,
) -> Option<Vec<u8>> {
    if drawable.masks.is_empty() {
        return None;
    }
    let page = OUTPUT_SIZE as usize;
    let mut combined = vec![255u8; page * page];
    let mut any = false;
    for &mask_index in &drawable.masks {
        if mask_index < 0 || mask_index as usize >= drawables.len() {
            continue;
        }
        let mask_drawable = &drawables[mask_index as usize];
        if !is_visible(mask_drawable) {
            continue;
        }
        let Some(texture) = texture_for(textures, mask_drawable) else {
            continue;
        };
        let mut layer = vec![0u8; page * page * 4];
        rasterize_drawable(
            &mut layer,
            texture,
            mask_drawable,
            mapping,
            mask_drawable.opacity.clamp(0.0, 1.0),
            BlendModeKind::Normal,
            None,
        );
        let invert = mask_drawable.constant_flags & (1 << 3) != 0;
        any = true;
        for i in 0..page * page {
            let alpha = layer[i * 4 + 3];
            let value = if invert { 255 - alpha } else { alpha };
            combined[i] = combined[i].min(value);
        }
    }
    if any {
        Some(combined)
    } else {
        None
    }
}

/// Rasterize one drawable's triangles into `dst` (RGBA8, page²).
fn rasterize_drawable(
    dst: &mut [u8],
    texture: &DecodedTexture,
    drawable: &RasterDrawable,
    mapping: &CanvasMapping,
    opacity: f32,
    blend: BlendModeKind,
    mask: Option<&[u8]>,
) {
    let page = OUTPUT_SIZE;
    if texture.rgba.is_empty() || texture.width == 0 || texture.height == 0 {
        return;
    }
    let vertex_count = drawable.positions.len() / 2;
    let mut tris: Vec<[usize; 3]> = Vec::new();
    for chunk in drawable.indices.as_chunks::<3>().0 {
        let idx = [chunk[0] as usize, chunk[1] as usize, chunk[2] as usize];
        if idx.iter().all(|&i| i < vertex_count) {
            tris.push(idx);
        }
    }

    for tri in tris {
        let (mut p0, mut p1, mut p2) = ((0.0f32, 0.0f32), (0.0f32, 0.0f32), (0.0f32, 0.0f32));
        let mut uv = [(0.0f32, 0.0f32); 3];
        for (slot, &vi) in tri.iter().enumerate() {
            let x = drawable.positions[vi * 2];
            let y = drawable.positions[vi * 2 + 1];
            let mapped = mapping.map_point(x, y, page);
            match slot {
                0 => p0 = mapped,
                1 => p1 = mapped,
                _ => p2 = mapped,
            }
            if vi * 2 + 1 < drawable.uvs.len() {
                uv[slot] = (drawable.uvs[vi * 2], drawable.uvs[vi * 2 + 1]);
            }
        }
        // Double-sided drawables (flag bit2) paint both windings.
        // Mapped (Y-flipped) space: CCW-authored Cubism triangles
        // land with positive signed area under `edge(p0,p1,p2)`;
        // cull the negative winding when single-sided.
        let double_sided = drawable.constant_flags & (1 << 2) != 0;
        let area2 = edge(p0, p1, p2);
        if area2 == 0.0 || (!double_sided && area2 < 0.0) {
            continue;
        }
        let _ = area2;
        rasterize_triangle(
            dst, texture, p0, p1, p2, uv[0], uv[1], uv[2], opacity, blend, mask,
        );
    }
}

/// Signed doubled area / edge function.
fn edge(a: (f32, f32), b: (f32, f32), p: (f32, f32)) -> f32 {
    (p.0 - a.0) * (b.1 - a.1) - (p.1 - a.1) * (b.0 - a.0)
}

/// Fill one triangle with barycentric UV interpolation and blending.
#[allow(clippy::too_many_arguments)]
fn rasterize_triangle(
    dst: &mut [u8],
    texture: &DecodedTexture,
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    uv0: (f32, f32),
    uv1: (f32, f32),
    uv2: (f32, f32),
    opacity: f32,
    blend: BlendModeKind,
    mask: Option<&[u8]>,
) {
    let page = OUTPUT_SIZE as i32;
    let min_x = p0.0.min(p1.0).min(p2.0).floor().max(0.0) as i32;
    let max_x = p0.0.max(p1.0).max(p2.0).ceil().min(page as f32) as i32;
    let min_y = p0.1.min(p1.1).min(p2.1).floor().max(0.0) as i32;
    let max_y = p0.1.max(p1.1).max(p2.1).ceil().min(page as f32) as i32;

    // Barycentric weights: w_i = edge(p_{i+1}, p_{i+2}, c) / edge(p_{i+1}, p_{i+2}, p_i).
    let d0 = edge(p1, p2, p0);
    let d1 = edge(p2, p0, p1);
    let d2 = edge(p0, p1, p2);
    if d0 == 0.0 || d1 == 0.0 || d2 == 0.0 {
        return;
    }

    for py in min_y..max_y {
        for px in min_x..max_x {
            let center = (px as f32 + 0.5, py as f32 + 0.5);
            let w0 = edge(p1, p2, center) / d0;
            let w1 = edge(p2, p0, center) / d1;
            let w2 = edge(p0, p1, center) / d2;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let u = w0 * uv0.0 + w1 * uv1.0 + w2 * uv2.0;
            let v = w0 * uv0.1 + w1 * uv1.1 + w2 * uv2.1;
            // Cubism UVs: v=0 at bottom (OpenGL). Sample (u, 1-v).
            let sample = sample_texture(texture, u, 1.0 - v);
            let offset = ((py as usize) * OUTPUT_SIZE as usize + px as usize) * 4;
            if offset + 3 >= dst.len() {
                continue;
            }
            let mut src = [
                sample[0] as f32 / 255.0,
                sample[1] as f32 / 255.0,
                sample[2] as f32 / 255.0,
                sample[3] as f32 / 255.0 * opacity,
            ];
            if let Some(mask_alpha) = mask {
                let m =
                    mask_alpha[(py as usize) * OUTPUT_SIZE as usize + px as usize] as f32 / 255.0;
                src[3] *= m;
                if src[3] <= 0.0 {
                    continue;
                }
            }
            blend_pixel(dst, offset, src, blend);
        }
    }
}

/// Nearest-neighbour texture sample with clamped coordinates.
fn sample_texture(texture: &DecodedTexture, u: f32, v: f32) -> [u8; 4] {
    let (w, h) = (texture.width as i32, texture.height as i32);
    let x = (u.clamp(0.0, 1.0) * (w as f32 - 1.0).max(0.0)).round() as i32;
    let y = (v.clamp(0.0, 1.0) * (h as f32 - 1.0).max(0.0)).round() as i32;
    let x = x.clamp(0, (w - 1).max(0)) as usize;
    let y = y.clamp(0, (h - 1).max(0)) as usize;
    let offset = (y * texture.width as usize + x) * 4;
    if offset + 3 < texture.rgba.len() {
        [
            texture.rgba[offset],
            texture.rgba[offset + 1],
            texture.rgba[offset + 2],
            texture.rgba[offset + 3],
        ]
    } else {
        [0, 0, 0, 0]
    }
}

/// Blend one normalized `src` pixel into `dst` at byte `offset`.
fn blend_pixel(dst: &mut [u8], offset: usize, src: [f32; 4], blend: BlendModeKind) {
    let d = [
        dst[offset] as f32 / 255.0,
        dst[offset + 1] as f32 / 255.0,
        dst[offset + 2] as f32 / 255.0,
        dst[offset + 3] as f32 / 255.0,
    ];
    let sa = src[3].clamp(0.0, 1.0);
    let out = match blend {
        BlendModeKind::Normal => {
            let da = d[3];
            let out_a = sa + da * (1.0 - sa);
            if out_a <= 0.0 {
                [0.0, 0.0, 0.0, 0.0]
            } else {
                [
                    (src[0] * sa + d[0] * da * (1.0 - sa)) / out_a,
                    (src[1] * sa + d[1] * da * (1.0 - sa)) / out_a,
                    (src[2] * sa + d[2] * da * (1.0 - sa)) / out_a,
                    out_a,
                ]
            }
        }
        BlendModeKind::Additive => [
            (d[0] + src[0] * sa).clamp(0.0, 1.0),
            (d[1] + src[1] * sa).clamp(0.0, 1.0),
            (d[2] + src[2] * sa).clamp(0.0, 1.0),
            (d[3] + sa).clamp(0.0, 1.0),
        ],
        BlendModeKind::Multiplicative => {
            // dst * src (separable), alpha still source-over.
            let keep = 1.0 - sa;
            [
                ((d[0] * src[0]) * sa + d[0] * keep).clamp(0.0, 1.0),
                ((d[1] * src[1]) * sa + d[1] * keep).clamp(0.0, 1.0),
                ((d[2] * src[2]) * sa + d[2] * keep).clamp(0.0, 1.0),
                (d[3] + sa * (1.0 - d[3])).clamp(0.0, 1.0),
            ]
        }
    };
    dst[offset] = (out[0].clamp(0.0, 1.0) * 255.0).round() as u8;
    dst[offset + 1] = (out[1].clamp(0.0, 1.0) * 255.0).round() as u8;
    dst[offset + 2] = (out[2].clamp(0.0, 1.0) * 255.0).round() as u8;
    dst[offset + 3] = (out[3].clamp(0.0, 1.0) * 255.0).round() as u8;
}

/// Cheap separable box blur over the alpha channel (shadow softening).
fn box_blur_alpha(layer: &mut [u8], page: usize, radius: i32) {
    if radius <= 0 {
        return;
    }
    let mut tmp = layer.to_vec();
    // Horizontal pass.
    for y in 0..page {
        for x in 0..page {
            let mut sum = 0u32;
            let mut count = 0u32;
            for dx in -radius..=radius {
                let nx = x as i32 + dx;
                if nx >= 0 && (nx as usize) < page {
                    sum += layer[(y * page + nx as usize) * 4 + 3] as u32;
                    count += 1;
                }
            }
            tmp[(y * page + x) * 4 + 3] = (sum / count.max(1)) as u8;
        }
    }
    // Vertical pass back into layer.
    for y in 0..page {
        for x in 0..page {
            let mut sum = 0u32;
            let mut count = 0u32;
            for dy in -radius..=radius {
                let ny = y as i32 + dy;
                if ny >= 0 && (ny as usize) < page {
                    sum += tmp[(ny as usize * page + x) * 4 + 3] as u32;
                    count += 1;
                }
            }
            layer[(y * page + x) * 4 + 3] = (sum / count.max(1)) as u8;
        }
    }
}

/// Composite the softened silhouette as a dark translucent shadow,
/// offset down-right behind the character (drawn first = beneath).
fn composite_shadow(frame: &mut [u8], shadow_layer: &[u8], page: usize) {
    let (offset_x, offset_y): (isize, isize) = (10, 14);
    for y in 0..page {
        for x in 0..page {
            let sx = x as isize - offset_x;
            let sy = y as isize - offset_y;
            if sx < 0 || sy < 0 || sx as usize >= page || sy as usize >= page {
                continue;
            }
            let src_alpha =
                shadow_layer[((sy as usize) * page + sx as usize) * 4 + 3] as f32 / 255.0;
            if src_alpha <= 0.0 {
                continue;
            }
            let dst_offset = (y * page + x) * 4;
            // Darken toward black proportional to shadow alpha, but
            // only where the page is still transparent (shadow sits
            // behind the character, never over it).
            let existing_alpha = frame[dst_offset + 3] as f32 / 255.0;
            if existing_alpha > 0.0 {
                continue;
            }
            let a = (src_alpha * 0.45).clamp(0.0, 1.0);
            frame[dst_offset] = 0;
            frame[dst_offset + 1] = 0;
            frame[dst_offset + 2] = 0;
            frame[dst_offset + 3] = (a * 255.0).round() as u8;
        }
    }
}

/// Validate a drawable slice shape before rasterization (used by tests
/// and by the C ABI shim for loud failures).
pub fn validate_drawable(drawable: &RasterDrawable) -> Result<()> {
    if !drawable.positions.len().is_multiple_of(2) || !drawable.uvs.len().is_multiple_of(2) {
        return Err(anyhow!("drawable vertex arrays must be even-length"));
    }
    if drawable.positions.len() / 2 != drawable.uvs.len() / 2 {
        return Err(anyhow!("drawable position/uv vertex counts differ"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Solid-color texture fixture.
    fn solid_texture(width: u32, height: u32, pixel: [u8; 4]) -> DecodedTexture {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..width * height {
            rgba.extend_from_slice(&pixel);
        }
        DecodedTexture {
            name: "tex.png".to_string(),
            width,
            height,
            rgba,
        }
    }

    /// 2x2 texture: TL red, TR green, BL blue, BR white (row-major).
    fn quad_texture() -> DecodedTexture {
        DecodedTexture {
            name: "quad.png".to_string(),
            width: 2,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, //
                0, 255, 0, 255, //
                0, 0, 255, 255, //
                255, 255, 255, 255,
            ],
        }
    }

    /// Axis-aligned square drawable in model space [-1,1]^2.
    fn square(
        render_order: i32,
        texture_index: i32,
        opacity: f32,
        constant_flags: u8,
        dynamic_flags: u8,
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

    fn mapping() -> CanvasMapping {
        // Cubism canvas info is in pixels: size 512x512, origin at
        // the center (256,256), ppu 256 -> model span [-1, 1].
        CanvasMapping::new(512.0, 512.0, 256.0, 256.0, 256.0)
    }

    /// Read one RGBA pixel from a page.
    fn pixel(frame: &[u8], x: usize, y: usize) -> [u8; 4] {
        let o = (y * OUTPUT_SIZE as usize + x) * 4;
        [frame[o], frame[o + 1], frame[o + 2], frame[o + 3]]
    }

    #[test]
    fn renders_square_into_center_with_uv_flip() {
        let textures = vec![quad_texture()];
        let frame = rasterize(&textures, mapping(), &[square(0, 0, 1.0, 0, 1)], false).unwrap();
        assert_eq!(frame.len(), 512 * 512 * 4);
        // Center pixels are painted. UV (u,v): v=0 at bottom samples
        // texture row y=1 (after 1-v flip): bottom-left texel = blue.
        let center = pixel(&frame, 256, 256);
        assert_eq!(center[3], 255, "center painted: {center:?}");
        // Corners of the page stay transparent (canvas fits exactly,
        // so the square fills the page edge to edge — sample near the
        // middle of each quadrant instead).
        let tl = pixel(&frame, 100, 100);
        let br = pixel(&frame, 412, 412);
        assert_eq!(tl[3], 255);
        assert_eq!(br[3], 255);
        // TL quadrant (small u, large v) -> texture (0,0) after flip = red.
        assert_eq!(tl[0], 255, "TL red channel: {tl:?}");
        assert_eq!(tl[1], 0);
        // BR quadrant (large u, small v) -> texture (1,1) = white.
        assert_eq!(br, [255, 255, 255, 255], "BR white: {br:?}");
    }

    #[test]
    fn skips_invisible_and_transparent_drawables() {
        let textures = vec![solid_texture(1, 1, [255, 0, 0, 255])];
        let hidden = square(0, 0, 1.0, 0, 0);
        let frame = rasterize(&textures, mapping(), &[hidden], false).unwrap();
        assert_eq!(pixel(&frame, 256, 256), [0, 0, 0, 0]);

        let ghost = square(0, 0, 0.0, 0, 1);
        let frame = rasterize(&textures, mapping(), &[ghost], false).unwrap();
        assert_eq!(pixel(&frame, 256, 256), [0, 0, 0, 0]);
    }

    #[test]
    fn respects_render_order() {
        let textures = vec![
            solid_texture(1, 1, [255, 0, 0, 255]),
            solid_texture(1, 1, [0, 0, 255, 255]),
        ];
        // Red listed first but render_order 2; blue render_order 1 draws
        // first, red paints over it.
        let red = square(2, 0, 1.0, 0, 1);
        let blue = square(1, 1, 1.0, 0, 1);
        let frame = rasterize(&textures, mapping(), &[red, blue], false).unwrap();
        assert_eq!(pixel(&frame, 256, 256), [255, 0, 0, 255]);
    }

    #[test]
    fn additive_and_multiplicative_blends_differ_from_normal() {
        let textures = vec![
            solid_texture(1, 1, [128, 128, 128, 255]),
            solid_texture(1, 1, [128, 128, 128, 255]),
        ];
        let base = square(0, 0, 1.0, 0, 1);

        let normal_top = square(1, 1, 1.0, 0, 1);
        let f = rasterize(&textures, mapping(), &[base.clone(), normal_top], false).unwrap();
        assert_eq!(pixel(&f, 256, 256)[0], 128);

        let additive_top = square(1, 1, 1.0, 1, 1);
        let f = rasterize(&textures, mapping(), &[base.clone(), additive_top], false).unwrap();
        // 128 + 128 clamps to 255.
        assert_eq!(pixel(&f, 256, 256)[0], 255);

        let multiply_top = square(1, 1, 1.0, 2, 1);
        let f = rasterize(&textures, mapping(), &[base.clone(), multiply_top], false).unwrap();
        // 128/255 * 128/255 -> ~64.
        let v = pixel(&f, 256, 256)[0] as i32;
        assert!((v - 64).abs() <= 2, "multiplicative ~64, got {v}");
    }

    #[test]
    fn clipping_mask_restricts_painted_area() {
        let textures = vec![
            solid_texture(1, 1, [255, 0, 0, 255]),
            solid_texture(1, 1, [255, 255, 255, 255]),
        ];
        // Mask drawable covers only the left half in model space.
        let mask = RasterDrawable {
            texture_index: 1,
            render_order: -1,
            opacity: 1.0,
            constant_flags: 0,
            dynamic_flags: 1,
            masks: Vec::new(),
            positions: vec![-1.0, -1.0, 0.0, -1.0, 0.0, 1.0, -1.0, 1.0],
            uvs: vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
            indices: vec![0, 1, 2, 0, 2, 3],
        };
        let mut body = square(0, 0, 1.0, 0, 1);
        body.masks = vec![0];
        let frame = rasterize(&textures, mapping(), &[mask, body], false).unwrap();
        // Left-center is inside the mask: painted red.
        assert_eq!(pixel(&frame, 100, 256), [255, 0, 0, 255]);
        // Right-center is outside the mask: transparent (mask alpha 0).
        assert_eq!(pixel(&frame, 412, 256), [0, 0, 0, 0]);
    }

    #[test]
    fn inverted_mask_flips_clipped_area() {
        let textures = vec![
            solid_texture(1, 1, [255, 0, 0, 255]),
            solid_texture(1, 1, [255, 255, 255, 255]),
        ];
        // Same left-half mask, but inverted via constant flag bit3:
        // the right half is now visible.
        let mask = RasterDrawable {
            texture_index: 1,
            render_order: -1,
            opacity: 1.0,
            constant_flags: 1 << 3,
            dynamic_flags: 1,
            masks: Vec::new(),
            positions: vec![-1.0, -1.0, 0.0, -1.0, 0.0, 1.0, -1.0, 1.0],
            uvs: vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
            indices: vec![0, 1, 2, 0, 2, 3],
        };
        let mut body = square(0, 0, 1.0, 0, 1);
        body.masks = vec![0];
        let frame = rasterize(&textures, mapping(), &[mask, body], false).unwrap();
        assert_eq!(pixel(&frame, 412, 256), [255, 0, 0, 255]);
        assert_eq!(pixel(&frame, 100, 256), [0, 0, 0, 0]);
    }

    #[test]
    fn drop_shadow_appears_behind_character_only_when_enabled() {
        let textures = vec![solid_texture(1, 1, [200, 50, 50, 255])];
        // Small square in the center so shadow fringe is visible.
        let mut small = square(0, 0, 1.0, 0, 1);
        small.positions = vec![-0.5, -0.5, 0.5, -0.5, 0.5, 0.5, -0.5, 0.5];

        let without = rasterize(&textures, mapping(), &[small.clone()], false).unwrap();
        let with = rasterize(&textures, mapping(), &[small], true).unwrap();

        // Just below-right of the character square (offset shadow
        // region): without shadow it is transparent, with shadow it
        // carries dark translucent pixels.
        // Character spans raster x [128,384), y [128,384). Probe
        // (390, 390): inside the offset shadow, outside the character.
        assert_eq!(pixel(&without, 390, 390), [0, 0, 0, 0]);
        let shadowed = pixel(&with, 390, 390);
        assert!(
            shadowed[3] > 0 && shadowed[0] == 0 && shadowed[1] == 0 && shadowed[2] == 0,
            "shadow pixel dark translucent: {shadowed:?}"
        );
        // The character itself is untouched by the shadow pass.
        assert_eq!(pixel(&with, 256, 256), [200, 50, 50, 255]);
    }

    #[test]
    fn canvas_mapping_preserves_aspect_and_centers() {
        // Canvas info in pixels: size 128x512, origin (64,256),
        // ppu 128 -> model span x [-0.5, 0.5], y [-2, 2]. Tall
        // canvas in a square page: fit = min(512/128, 512/512) = 1,
        // height fills the page, width (128px) centers at 192..320.
        let m = CanvasMapping::new(128.0, 512.0, 64.0, 256.0, 128.0);
        assert_eq!(m.fit_scale(512), 1.0);
        let (px, py) = m.map_point(0.0, 0.0, 512);
        assert_eq!(px, 256.0);
        assert_eq!(py, 256.0);
        let (px_left, py_top) = m.map_point(-0.5, 2.0, 512);
        assert_eq!(px_left, 192.0);
        assert_eq!(py_top, 0.0);
        let (px_right, py_bottom) = m.map_point(0.5, -2.0, 512);
        assert_eq!(px_right, 320.0);
        assert_eq!(py_bottom, 512.0);
    }

    #[test]
    fn malformed_drawable_validation_is_loud() {
        let mut d = square(0, 0, 1.0, 0, 1);
        d.uvs.truncate(3);
        assert!(validate_drawable(&d).is_err());
        let mut d = square(0, 0, 1.0, 0, 1);
        d.positions.push(9.0);
        assert!(validate_drawable(&d).is_err());
    }

    #[test]
    fn degenerate_triangle_paints_nothing() {
        let textures = vec![solid_texture(1, 1, [255, 0, 0, 255])];
        // Collinear vertices: zero signed area, skipped without panic.
        let mut d = square(0, 0, 1.0, 0, 1);
        d.positions = vec![-1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        d.indices = vec![0, 1, 2];
        let frame = rasterize(&textures, mapping(), &[d], false).unwrap();
        assert!(
            frame.iter().all(|&b| b == 0),
            "degenerate triangle paints nothing"
        );
    }

    #[test]
    fn out_of_bounds_texture_index_is_skipped() {
        let textures = vec![solid_texture(1, 1, [255, 0, 0, 255])];
        // Far past the texture list, and a negative index: both skip.
        let frame = rasterize(&textures, mapping(), &[square(0, 99, 1.0, 0, 1)], false).unwrap();
        assert_eq!(pixel(&frame, 256, 256), [0, 0, 0, 0]);
        let frame = rasterize(&textures, mapping(), &[square(0, -1, 1.0, 0, 1)], false).unwrap();
        assert_eq!(pixel(&frame, 256, 256), [0, 0, 0, 0]);
    }

    #[test]
    fn uv_flip_places_top_and_bottom_halves() {
        // 1x2 texture: row 0 red (top after the flip), row 1 blue.
        // A square spanning v [0,1] bottom-to-top must put blue at
        // the raster bottom and red at the raster top.
        let tex = DecodedTexture {
            name: "strip.png".to_string(),
            width: 1,
            height: 2,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
        };
        let frame = rasterize(&[tex], mapping(), &[square(0, 0, 1.0, 0, 1)], false).unwrap();
        assert_eq!(pixel(&frame, 256, 100), [255, 0, 0, 255], "top half red");
        assert_eq!(
            pixel(&frame, 256, 412),
            [0, 0, 255, 255],
            "bottom half blue"
        );
    }

    #[test]
    fn zero_and_negative_canvas_extents_fail_safe() {
        // The constructor substitutes 1.0 fallbacks, so degenerate
        // canvas parameters stay finite and rasterize never panics.
        for m in [
            CanvasMapping::new(0.0, 512.0, 256.0, 256.0, 256.0),
            CanvasMapping::new(512.0, 0.0, 256.0, 256.0, 256.0),
            CanvasMapping::new(-512.0, -512.0, 256.0, 256.0, 256.0),
            CanvasMapping::new(512.0, 512.0, 256.0, 256.0, 0.0),
            CanvasMapping::new(512.0, 512.0, 256.0, 256.0, -256.0),
        ] {
            assert!(m.fit_scale(512).is_finite() && m.fit_scale(512) > 0.0);
            let (px, py) = m.map_point(0.0, 0.0, 512);
            assert!(
                px.is_finite() && py.is_finite(),
                "finite mapping: ({px}, {py})"
            );
        }
        let textures = vec![solid_texture(1, 1, [255, 0, 0, 255])];
        let frame = rasterize(
            &textures,
            CanvasMapping::new(0.0, 0.0, 0.0, 0.0, 0.0),
            &[square(0, 0, 1.0, 0, 1)],
            false,
        )
        .unwrap();
        assert_eq!(frame.len(), 512 * 512 * 4);
    }

    #[test]
    fn blend_mode_resolution_from_flags() {
        assert_eq!(BlendModeKind::from_flags(0), BlendModeKind::Normal);
        assert_eq!(BlendModeKind::from_flags(1), BlendModeKind::Additive);
        assert_eq!(BlendModeKind::from_flags(2), BlendModeKind::Multiplicative);
        assert_eq!(BlendModeKind::from_flags(3), BlendModeKind::Additive);
    }
}

#[cfg(test)]
mod tdd_w154_tests {
    use super::*;

    fn drawable(positions: Vec<f32>, uvs: Vec<f32>) -> RasterDrawable {
        RasterDrawable {
            texture_index: 0,
            render_order: 0,
            opacity: 1.0,
            constant_flags: 0,
            dynamic_flags: 1,
            masks: Vec::new(),
            positions,
            uvs,
            indices: Vec::new(),
        }
    }

    fn quad_texture() -> DecodedTexture {
        DecodedTexture {
            name: "quad.png".to_string(),
            width: 2,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, // (0,0) red
                0, 255, 0, 255, // (1,0) green
                0, 0, 255, 255, // (0,1) blue
                255, 255, 255, 255, // (1,1) white
            ],
        }
    }

    #[test]
    fn fit_scale_uses_limiting_dimension_for_known_page_sizes() {
        // Square canvas: scale is page/size on both axes.
        let square = CanvasMapping::new(256.0, 256.0, 128.0, 128.0, 256.0);
        assert_eq!(square.fit_scale(512), 2.0);
        assert_eq!(square.fit_scale(256), 1.0);
        assert_eq!(square.fit_scale(128), 0.5);

        // Wide canvas (1024x256) into 512: width limits (0.5), not height (2.0).
        let wide = CanvasMapping::new(1024.0, 256.0, 512.0, 128.0, 256.0);
        assert_eq!(wide.fit_scale(512), 0.5);
        assert_eq!(wide.fit_scale(1024), 1.0);

        // Tall canvas (256x1024) into 512: height limits (0.5), not width (2.0).
        let tall = CanvasMapping::new(256.0, 1024.0, 128.0, 512.0, 256.0);
        assert_eq!(tall.fit_scale(512), 0.5);
        assert_eq!(tall.fit_scale(2048), 2.0);
    }

    #[test]
    fn fit_scale_is_linear_in_page_and_never_below_epsilon() {
        let m = CanvasMapping::new(512.0, 512.0, 256.0, 256.0, 256.0);
        // Doubling the page doubles the fit on the limiting axis.
        assert_eq!(m.fit_scale(256), 0.5);
        assert_eq!(m.fit_scale(512), 1.0);
        assert_eq!(m.fit_scale(1024), 2.0);
        // A zero page floors at EPSILON instead of returning 0.
        assert_eq!(m.fit_scale(0), f32::EPSILON);
    }

    #[test]
    fn map_point_centers_wide_canvas_with_vertical_offset_only() {
        // Wide canvas 512x128, ppu 256: model span x [-1,1], y [-0.25,0.25].
        // fit = min(512/512, 512/128) = 1, off_x = 0, off_y = 192.
        let m = CanvasMapping::new(512.0, 128.0, 256.0, 64.0, 256.0);
        assert_eq!(m.map_point(0.0, 0.0, 512), (256.0, 256.0));
        // Top edge of the canvas region (max model y maps to small py).
        assert_eq!(m.map_point(-1.0, 0.25, 512), (0.0, 192.0));
        // Bottom edge.
        assert_eq!(m.map_point(1.0, -0.25, 512), (512.0, 320.0));
        // A smaller page keeps the center centred.
        assert_eq!(m.map_point(0.0, 0.0, 256), (128.0, 128.0));
    }

    #[test]
    fn map_point_honours_asymmetric_origin_ppu_and_y_flip() {
        // Origin off-center: model (0,0) sits at canvas px (128,384),
        // so on a 512 page with fit 1 it lands at raster (128,128).
        let m = CanvasMapping::new(512.0, 512.0, 128.0, 384.0, 256.0);
        assert_eq!(m.map_point(0.0, 0.0, 512), (128.0, 128.0));
        // +x moves right by ppu pixels.
        assert_eq!(m.map_point(1.0, 0.0, 512), (384.0, 128.0));
        // Y-up model space: -y moves DOWN in raster space (larger py).
        assert_eq!(m.map_point(0.0, -1.0, 512), (128.0, 384.0));

        // Halving ppu halves the distance from the origin point.
        let centered = CanvasMapping::new(512.0, 512.0, 256.0, 256.0, 256.0);
        let half_ppu = CanvasMapping::new(512.0, 512.0, 256.0, 256.0, 128.0);
        assert_eq!(centered.map_point(1.0, 1.0, 512), (512.0, 0.0));
        assert_eq!(half_ppu.map_point(1.0, 1.0, 512), (384.0, 128.0));
        // The origin point itself is ppu-invariant.
        assert_eq!(half_ppu.map_point(0.0, 0.0, 512), (256.0, 256.0));
    }

    #[test]
    fn from_flags_maps_all_256_flag_bytes_with_additive_priority() {
        // Bits 2..7 (double-sided, inverted mask, unused) must not
        // affect blend resolution; bit0 additive beats bit1 multiplicative.
        for flags in 0u16..=255 {
            let flags = flags as u8;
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
        // Spot-check masking-irrelevant bits explicitly.
        assert_eq!(
            BlendModeKind::from_flags(0b0000_1100),
            BlendModeKind::Normal
        );
        assert_eq!(
            BlendModeKind::from_flags(0b1111_1110),
            BlendModeKind::Multiplicative
        );
        assert_eq!(
            BlendModeKind::from_flags(0b1111_1111),
            BlendModeKind::Additive
        );
    }

    #[test]
    fn validate_drawable_accepts_valid_and_empty_vertex_arrays() {
        let valid = drawable(vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]);
        validate_drawable(&valid).expect("matched even vertex counts are valid");
        // Zero vertices is even-length with equal counts: valid.
        let empty = drawable(Vec::new(), Vec::new());
        validate_drawable(&empty).expect("empty drawable is valid");
    }

    #[test]
    fn validate_drawable_rejects_odd_lengths_with_even_length_message() {
        // Odd positions (counts would also mismatch, but the
        // even-length check fires first and says so).
        let odd_pos = drawable(vec![0.0, 0.0, 1.0], vec![0.0, 0.0]);
        let err = validate_drawable(&odd_pos).expect_err("odd positions rejected");
        assert!(err.to_string().contains("even-length"), "msg: {err}");

        // Odd uvs with even positions.
        let odd_uvs = drawable(vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0]);
        let err = validate_drawable(&odd_uvs).expect_err("odd uvs rejected");
        assert!(err.to_string().contains("even-length"), "msg: {err}");

        // Both odd (equal counts) still fails the even-length check.
        let both_odd = drawable(vec![0.0, 0.0, 1.0], vec![0.0, 0.0, 1.0]);
        assert!(validate_drawable(&both_odd)
            .expect_err("both odd rejected")
            .to_string()
            .contains("even-length"));
    }

    #[test]
    fn validate_drawable_rejects_even_but_mismatched_counts() {
        // 4 positions vs 3 uvs: both even, counts differ.
        let fewer_uvs = drawable(
            vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
            vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0],
        );
        let err = validate_drawable(&fewer_uvs).expect_err("count mismatch rejected");
        assert!(err.to_string().contains("differ"), "msg: {err}");
        assert!(
            !err.to_string().contains("even-length"),
            "distinct from odd-length msg: {err}"
        );

        // Reverse direction: 2 positions vs 4 uvs.
        let more_uvs = drawable(vec![0.0, 0.0], vec![0.0, 0.0, 1.0, 1.0]);
        let err = validate_drawable(&more_uvs).expect_err("reverse mismatch rejected");
        assert!(err.to_string().contains("differ"), "msg: {err}");
    }

    #[test]
    fn edge_sign_zero_on_line_and_translation_invariance() {
        // a->b along +x: points below the line (larger y) have edge < 0.
        assert_eq!(edge((0.0, 0.0), (1.0, 0.0), (0.0, 1.0)), -1.0);
        assert_eq!(edge((0.0, 0.0), (1.0, 0.0), (0.0, -1.0)), 1.0);
        // Point exactly on segment line: zero area.
        assert_eq!(edge((0.0, 0.0), (2.0, 2.0), (1.0, 1.0)), 0.0);
        // Doubled signed area of the right triangle (0,0)-(3,0)-(0,4) is -12 (winding dependent).
        assert_eq!(edge((0.0, 0.0), (3.0, 0.0), (0.0, 4.0)), -12.0);
        assert_eq!(edge((0.0, 0.0), (0.0, 4.0), (3.0, 0.0)), 12.0);
        // Translating every point by the same vector leaves edge unchanged.
        let base = edge((0.0, 0.0), (3.0, 0.0), (0.0, 4.0));
        let shifted = edge((10.0, -7.0), (13.0, -7.0), (10.0, -3.0));
        assert_eq!(base, shifted);
    }

    #[test]
    fn sample_texture_rounds_clamps_and_defaults_transparent() {
        let tex = quad_texture();
        assert_eq!(sample_texture(&tex, 0.0, 0.0), [255, 0, 0, 255]);
        assert_eq!(sample_texture(&tex, 1.0, 1.0), [255, 255, 255, 255]);
        // Rounding to nearest texel: u=0.4 -> x=0, v=0.6 -> y=1 (blue).
        assert_eq!(sample_texture(&tex, 0.4, 0.6), [0, 0, 255, 255]);
        assert_eq!(sample_texture(&tex, 0.6, 0.4), [0, 255, 0, 255]);
        // Out-of-range UVs clamp to edge texels rather than wrapping/panicking.
        assert_eq!(sample_texture(&tex, -5.0, 99.0), [0, 0, 255, 255]);
        assert_eq!(sample_texture(&tex, 99.0, -5.0), [0, 255, 0, 255]);

        // Truncated/short rgba: in-bounds texel past the buffer is transparent.
        let short = DecodedTexture {
            name: "short.png".to_string(),
            width: 4,
            height: 4,
            rgba: vec![9, 8, 7, 255],
        };
        assert_eq!(sample_texture(&short, 0.0, 0.0), [9, 8, 7, 255]);
        assert_eq!(sample_texture(&short, 1.0, 1.0), [0, 0, 0, 0]);

        // Empty texture never panics and samples transparent.
        let empty = DecodedTexture {
            name: "empty.png".to_string(),
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
        assert_eq!(sample_texture(&empty, 0.5, 0.5), [0, 0, 0, 0]);
    }

    #[test]
    fn blend_pixel_normal_semitransparent_multiplicative_zero_and_transparent() {
        // Source-over at sa=0.5: opaque blue dst + half red src -> (128,0,128,255).
        let mut dst = vec![0u8, 0, 255, 255];
        blend_pixel(&mut dst, 0, [1.0, 0.0, 0.0, 0.5], BlendModeKind::Normal);
        assert_eq!(dst, vec![128, 0, 128, 255]);

        // Fully transparent src over transparent dst: out_a == 0 branch.
        let mut dst = vec![0u8, 0, 0, 0];
        blend_pixel(&mut dst, 0, [1.0, 0.0, 0.0, 0.0], BlendModeKind::Normal);
        assert_eq!(dst, vec![0, 0, 0, 0]);

        // Multiplicative with black src at full alpha blacks out colour, keeps alpha.
        let mut dst = vec![200u8, 100, 50, 255];
        blend_pixel(
            &mut dst,
            0,
            [0.0, 0.0, 0.0, 1.0],
            BlendModeKind::Multiplicative,
        );
        assert_eq!(dst, vec![0, 0, 0, 255]);

        // Multiplicative at sa=0 leaves dst untouched.
        let mut dst = vec![200u8, 100, 50, 255];
        blend_pixel(
            &mut dst,
            0,
            [0.0, 0.0, 0.0, 0.0],
            BlendModeKind::Multiplicative,
        );
        assert_eq!(dst, vec![200, 100, 50, 255]);

        // Additive respects the offset: only the addressed pixel changes.
        let mut dst = vec![0u8, 0, 0, 0, 10, 20, 30, 40];
        blend_pixel(&mut dst, 4, [1.0, 0.0, 0.0, 1.0], BlendModeKind::Additive);
        assert_eq!(&dst[0..4], &[0, 0, 0, 0]);
        assert_eq!(&dst[4..8], &[255, 20, 30, 255]);
    }
}
