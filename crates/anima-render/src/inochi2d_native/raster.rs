// SPDX-License-Identifier: MIT
//! Pure-Rust CPU rasterizer for Inox2D puppets.
//!
//! Implements [`InoxRenderer`] over a caller-owned straight-alpha RGBA8 surface
//! and the puppet's shared [`VertexBuffers`]. Unsupported puppet features are
//! recorded as explicit errors instead of panicking or dropping geometry.

use std::cell::RefCell;

use glam::{Vec2, Vec3, Vec4};
use inox2d::math::camera::Camera;
use inox2d::node::components::{BlendMode, Mask, MaskMode, Masks};
use inox2d::node::drawables::{CompositeComponents, TexturedMeshComponents};
use inox2d::node::InoxNodeUuid;
use inox2d::render::{CompositeRenderCtx, InoxRenderer, TexturedMeshRenderCtx, VertexBuffers};

use crate::contract::BlendMode as OutBlendMode;

fn map_blend(mode: BlendMode) -> Option<OutBlendMode> {
    match mode {
        BlendMode::Normal => Some(OutBlendMode::Normal),
        BlendMode::Multiply => Some(OutBlendMode::Multiply),
        BlendMode::Screen => Some(OutBlendMode::Screen),
        BlendMode::LinearDodge => Some(OutBlendMode::Additive),
        _ => None,
    }
}

struct Surface<'a> {
    rgba: &'a mut [u8],
    width: u32,
    height: u32,
    textures: &'a [Vec<u8>],
    texture_sizes: &'a [(u32, u32)],
    stencil: Vec<f32>,
    mask_threshold: f32,
    mask_mode: Option<MaskMode>,
    masked_content: bool,
    composite_stack: Vec<Vec<u8>>,
}

impl<'a> Surface<'a> {
    fn new(
        rgba: &'a mut [u8],
        width: u32,
        height: u32,
        textures: &'a [Vec<u8>],
        texture_sizes: &'a [(u32, u32)],
    ) -> Self {
        let pixels = (width as usize).saturating_mul(height as usize);
        Self {
            rgba,
            width,
            height,
            textures,
            texture_sizes,
            stencil: vec![0.0; pixels],
            mask_threshold: 0.5,
            mask_mode: None,
            masked_content: false,
            composite_stack: Vec::new(),
        }
    }

    fn compositing_target(&mut self) -> &mut [u8] {
        self.composite_stack
            .last_mut()
            .map_or(self.rgba, Vec::as_mut_slice)
    }

}

/// CPU rasterizer bound to one frame's output slice, decoded texture pages and
/// the puppet's vertex buffers.
pub(crate) struct CpuRasterizer<'a, 'p> {
    surface: RefCell<Surface<'a>>,
    error: RefCell<Option<String>>,
    buffers: &'p VertexBuffers,
}

impl<'a, 'p> CpuRasterizer<'a, 'p> {
    pub(crate) fn new(
        rgba: &'a mut [u8],
        width: u32,
        height: u32,
        textures: &'a [Vec<u8>],
        texture_sizes: &'a [(u32, u32)],
        buffers: &'p VertexBuffers,
    ) -> Self {
        Self {
            surface: RefCell::new(Surface::new(rgba, width, height, textures, texture_sizes)),
            error: RefCell::new(None),
            buffers,
        }
    }

    pub(crate) fn take_error(&self) -> Option<String> {
        self.error.borrow_mut().take()
    }

    fn fail(&self, message: impl Into<String>) {
        let mut slot = self.error.borrow_mut();
        if slot.is_none() {
            *slot = Some(message.into());
        }
    }
}

fn sample_texture(pixels: &[u8], (w, h): (u32, u32), u: f32, v: f32) -> [f32; 4] {
    if w == 0 || h == 0 || pixels.len() < (w as usize) * (h as usize) * 4 {
        return [1.0, 1.0, 1.0, 1.0];
    }
    let u = u.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let fx = u * (w as f32 - 1.0);
    let fy = v * (h as f32 - 1.0);
    let x0 = fx.floor() as u32;
    let y0 = fy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let texel = |x: u32, y: u32| -> [f32; 4] {
        let base = ((y as usize) * (w as usize) + (x as usize)) * 4;
        [
            pixels[base] as f32 / 255.0,
            pixels[base + 1] as f32 / 255.0,
            pixels[base + 2] as f32 / 255.0,
            pixels[base + 3] as f32 / 255.0,
        ]
    };
    let a = texel(x0, y0);
    let b = texel(x1, y0);
    let c = texel(x0, y1);
    let d = texel(x1, y1);
    std::array::from_fn(|i| {
        (a[i] * (1.0 - tx) + b[i] * tx) * (1.0 - ty)
            + (c[i] * (1.0 - tx) + d[i] * tx) * ty
    })
}

fn blend_pixel(dst: &mut [u8], src: [f32; 4], mode: OutBlendMode, tint: Vec3, opacity: f32) {
    let sa = (src[3] * opacity).clamp(0.0, 1.0);
    if sa <= 0.0 {
        return;
    }
    let mut sr = (src[0] * tint.x).clamp(0.0, 1.0);
    let mut sg = (src[1] * tint.y).clamp(0.0, 1.0);
    let mut sb = (src[2] * tint.z).clamp(0.0, 1.0);
    let dr = dst[0] as f32 / 255.0;
    let dg = dst[1] as f32 / 255.0;
    let db = dst[2] as f32 / 255.0;
    let da = dst[3] as f32 / 255.0;

    let (or, og, ob, oa) = if matches!(mode, OutBlendMode::Additive) {
        (
            (dr + sr * sa).min(1.0),
            (dg + sg * sa).min(1.0),
            (db + sb * sa).min(1.0),
            da.max(sa),
        )
    } else if matches!(mode, OutBlendMode::Multiply) {
        (
            sr * dr * sa + dr * (1.0 - sa),
            sg * dg * sa + dg * (1.0 - sa),
            sb * db * sa + db * (1.0 - sa),
            sa + da * (1.0 - sa),
        )
    } else if matches!(mode, OutBlendMode::Screen) {
        sr = 1.0 - (1.0 - sr) * (1.0 - dr);
        sg = 1.0 - (1.0 - sg) * (1.0 - dg);
        sb = 1.0 - (1.0 - sb) * (1.0 - db);
        (
            sr * sa + dr * (1.0 - sa),
            sg * sa + dg * (1.0 - sa),
            sb * sa + db * (1.0 - sa),
            sa + da * (1.0 - sa),
        )
    } else {
        (
            sr * sa + dr * (1.0 - sa),
            sg * sa + dg * (1.0 - sa),
            sb * sa + db * (1.0 - sa),
            sa + da * (1.0 - sa),
        )
    };
    dst[0] = (or.clamp(0.0, 1.0) * 255.0).round() as u8;
    dst[1] = (og.clamp(0.0, 1.0) * 255.0).round() as u8;
    dst[2] = (ob.clamp(0.0, 1.0) * 255.0).round() as u8;
    dst[3] = (oa.clamp(0.0, 1.0) * 255.0).round() as u8;
}

fn edge(a: Vec2, b: Vec2, p: Vec2) -> f32 {
    (p.x - a.x) * (b.y - a.y) - (p.y - a.y) * (b.x - a.x)
}

#[allow(clippy::too_many_arguments)]
fn raster_triangle(
    p: [Vec2; 3],
    uv: [Vec2; 3],
    texture: &[u8],
    tex_size: (u32, u32),
    depth: &mut [f32],
    rgba: &mut [u8],
    width: u32,
    height: u32,
    mode: OutBlendMode,
    tint: Vec3,
    opacity: f32,
    as_mask: bool,
    masked: bool,
    threshold: f32,
) {
    let area = edge(p[0], p[1], p[2]);
    if area.abs() < 1e-6 {
        return;
    }
    let min_x = p.iter().map(|v| v.x).fold(f32::INFINITY, f32::min).max(0.0) as u32;
    let max_x = p
        .iter()
        .map(|v| v.x)
        .fold(f32::NEG_INFINITY, f32::max)
        .min(width as f32) as u32;
    let min_y = p.iter().map(|v| v.y).fold(f32::INFINITY, f32::min).max(0.0) as u32;
    let max_y = p
        .iter()
        .map(|v| v.y)
        .fold(f32::NEG_INFINITY, f32::max)
        .min(height as f32) as u32;
    for y in min_y..max_y {
        for x in min_x..max_x {
            let point = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let w0 = edge(p[1], p[2], point) / area;
            let w1 = edge(p[2], p[0], point) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                continue;
            }
            let index = (y as usize) * (width as usize) + (x as usize);
            let pixel = &mut rgba[index * 4..index * 4 + 4];
            let u = uv[0].x * w0 + uv[1].x * w1 + uv[2].x * w2;
            let v = uv[0].y * w0 + uv[1].y * w1 + uv[2].y * w2;
            let texel = sample_texture(texture, tex_size, u, v);
            if as_mask {
                depth[index] = depth[index].max((texel[3] * opacity).clamp(0.0, 1.0));
            } else if !masked || depth[index] >= threshold {
                blend_pixel(pixel, texel, mode, tint, opacity);
            }
        }
    }
}

impl InoxRenderer for CpuRasterizer<'_, '_> {
    fn on_begin_masks(&self, masks: &Masks) {
        let mut surface = self.surface.borrow_mut();
        surface.stencil.fill(0.0);
        surface.mask_threshold = masks.threshold.clamp(0.0, 1.0);
        surface.mask_mode = None;
    }

    fn on_begin_mask(&self, mask: &Mask) {
        if !matches!(mask.mode, MaskMode::Mask) {
            self.fail("Inochi2D puppet uses dodge masks, which is not supported yet");
            return;
        }
        let mut surface = self.surface.borrow_mut();
        surface.stencil.fill(0.0);
        surface.mask_mode = Some(MaskMode::Mask);
    }

    fn on_begin_masked_content(&self) {
        self.surface.borrow_mut().masked_content = true;
    }

    fn on_end_mask(&self) {
        let mut surface = self.surface.borrow_mut();
        surface.masked_content = false;
        surface.mask_mode = None;
        surface.stencil.fill(0.0);
    }

    fn draw_textured_mesh_content(
        &self,
        as_mask: bool,
        components: &TexturedMeshComponents,
        render_ctx: &TexturedMeshRenderCtx,
        _id: InoxNodeUuid,
    ) {
        let mode = match map_blend(components.drawable.blending.mode) {
            Some(mode) => mode,
            None => {
                self.fail(
                    "Inochi2D puppet uses an unsupported blend mode, which is not supported yet",
                );
                return;
            }
        };
        let blending = &components.drawable.blending;
        let vert_base = render_ctx.vert_offset as usize;
        let idx_base = render_ctx.index_offset as usize;
        let vert_end = vert_base + render_ctx.vert_len;
        let idx_end = idx_base + render_ctx.index_len;
        let buffers = self.buffers;
        if vert_end > buffers.verts.len()
            || buffers.uvs.len() < vert_end
            || buffers.deforms.len() < vert_end
            || buffers.indices.len() < idx_end
        {
            self.fail("Inochi2D puppet has out-of-range mesh vertex buffers");
            return;
        }
        let mut surface = self.surface.borrow_mut();
        let tex_id = components.texture.tex_albedo.raw();
        let Surface {
            rgba: base_rgba,
            width,
            height,
            textures,
            texture_sizes,
            stencil,
            mask_threshold: threshold,
            masked_content,
            composite_stack,
            ..
        } = &mut *surface;
        let Some(texture) = textures.get(tex_id) else {
            self.fail("Inochi2D puppet references a missing texture page");
            return;
        };
        let tex_size = texture_sizes.get(tex_id).copied().unwrap_or((0, 0));
        let mvp = Camera::default().matrix(Vec2::new(*width as f32, *height as f32))
            * *components.transform;
        let mask_active = *masked_content && !as_mask;
        let rgba = composite_stack
            .last_mut()
            .map_or(&mut **base_rgba, Vec::as_mut_slice);

        for tri in buffers.indices[idx_base..idx_end].chunks_exact(3) {
            let mut projected = [(Vec2::ZERO, Vec2::ZERO); 3];
            for (slot, index) in projected.iter_mut().zip(tri) {
                let vi = *index as usize;
                let pos = buffers.verts[vi] + buffers.deforms[vi];
                let clip = mvp * Vec4::new(pos.x, pos.y, 0.0, 1.0);
                *slot = (Vec2::new(clip.x, clip.y), buffers.uvs[vi]);
            }
            raster_triangle(
                [projected[0].0, projected[1].0, projected[2].0],
                [projected[0].1, projected[1].1, projected[2].1],
                texture,
                tex_size,
                stencil,
                rgba,
                *width,
                *height,
                mode,
                blending.tint,
                blending.opacity,
                as_mask,
                mask_active,
                *threshold,
            );
        }
    }

    fn begin_composite_content(
        &self,
        as_mask: bool,
        _components: &CompositeComponents,
        _render_ctx: &CompositeRenderCtx,
        _id: InoxNodeUuid,
    ) {
        if as_mask {
            self.fail("Inochi2D puppet uses composite masks, which is not supported yet");
            return;
        }
        let mut surface = self.surface.borrow_mut();
        if !surface.composite_stack.is_empty() {
            self.fail("Inochi2D puppet uses nested composites, which is not supported yet");
            return;
        }
        let scratch = vec![0u8; (surface.width as usize) * (surface.height as usize) * 4];
        surface.composite_stack.push(scratch);
    }

    fn finish_composite_content(
        &self,
        as_mask: bool,
        components: &CompositeComponents,
        _render_ctx: &CompositeRenderCtx,
        _id: InoxNodeUuid,
    ) {
        if as_mask {
            return;
        }
        let blending = &components.drawable.blending;
        let mode = match map_blend(blending.mode) {
            Some(mode) => mode,
            None => {
                self.fail(
                    "Inochi2D puppet uses an unsupported blend mode, which is not supported yet",
                );
                return;
            }
        };
        let mut surface = self.surface.borrow_mut();
        let Some(composite) = surface.composite_stack.pop() else {
            return;
        };
        let dst = surface.compositing_target();
        for (d, s) in dst.chunks_exact_mut(4).zip(composite.chunks_exact(4)) {
            if s[3] == 0 {
                continue;
            }
            blend_pixel(
                d,
                [
                    s[0] as f32 / 255.0,
                    s[1] as f32 / 255.0,
                    s[2] as f32 / 255.0,
                    s[3] as f32 / 255.0,
                ],
                mode,
                blending.tint,
                blending.opacity,
            );
        }
    }
}
