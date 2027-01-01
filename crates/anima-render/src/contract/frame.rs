// SPDX-License-Identifier: MIT
//! The renderer-agnostic frame shape every backend produces.
//!
//! A frame is the complete, fully-resolved geometry for one render tick: the
//! platform uploads [`RenderFrame::pages`] as GPU textures once, then draws
//! [`RenderFrame::geometry`] every tick with the draw commands in
//! [`FrameGeometry::draws`]. Nothing here knows about a specific model format.

/// Texture pixel layout of a [`TexturePayload`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextureFormat {
    /// 8-bit RGBA, row-major, 4 bytes per pixel.
    #[default]
    Rgba8 = 0,
}

/// One texture page uploaded to the GPU once per model load.
///
/// The bytes are the fully-decoded image (PNG/JPEG already decoded by the
/// backend); the platform never sees the encoded container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TexturePayload {
    /// Stable name used by draw commands' page lookup (e.g. the atlas image
    /// name). Unique within one [`RenderFrame`].
    pub name: String,
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// Pixel format.
    pub format: TextureFormat,
    /// Whether texels are stored premultiplied by alpha.
    pub premultiplied_alpha: bool,
    /// Row-major pixel bytes, `width * height * 4` long.
    pub pixels: Vec<u8>,
}

/// How a draw command composites with the framebuffer.
///
/// The numeric values are the frozen wire values (`blend_mode` in the spine
/// shell and the native contract); do not reorder.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlendMode {
    /// Source-over (`GL_SRC_ALPHA`, `GL_ONE_MINUS_SRC_ALPHA`).
    #[default]
    Normal = 0,
    /// Additive (`GL_SRC_ALPHA`, `GL_ONE`).
    Additive = 1,
    /// Multiply (`GL_DST_COLOR`, `GL_ONE_MINUS_SRC_ALPHA`).
    Multiply = 2,
    /// Screen (`GL_ONE`, `GL_ONE_MINUS_SRC_COLOR`).
    Screen = 3,
}

impl BlendMode {
    /// Decode a wire `blend_mode` integer; unknown values fall back to
    /// [`BlendMode::Normal`] so a malformed frame degrades instead of
    /// corrupting the pipeline.
    pub fn from_wire(value: i32) -> Self {
        match value {
            1 => BlendMode::Additive,
            2 => BlendMode::Multiply,
            3 => BlendMode::Screen,
            _ => BlendMode::Normal,
        }
    }

    /// The frozen wire integer for this blend mode.
    pub fn to_wire(self) -> i32 {
        self as i32
    }
}

/// One textured vertex. Positions are in the model's world space (y-up for 2D
/// spine scenes, meters for 3D glTF/VRM scenes); `uv` is normalized `[0,1]`
/// into the draw's page.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vertex {
    /// World-space x.
    pub x: f32,
    /// World-space y.
    pub y: f32,
    /// World-space z (0.0 for flat 2D scenes).
    pub z: f32,
    /// Normalized u into the page.
    pub u: f32,
    /// Normalized v into the page.
    pub v: f32,
}

/// One draw range. Vertex and index offsets/counts index into
/// [`FrameGeometry::vertices`] / [`FrameGeometry::indices`]; `page` indexes
/// into [`RenderFrame::pages`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DrawCommand {
    /// Index into [`RenderFrame::pages`].
    pub page: u32,
    /// Compositing mode.
    pub blend: BlendMode,
    /// Slot/attachment alpha already multiplied in.
    pub alpha: f32,
    /// Start offset into the vertex buffer.
    pub vertex_offset: u32,
    /// Number of vertices.
    pub vertex_count: u32,
    /// Start offset into the index buffer.
    pub index_offset: u32,
    /// Number of indices.
    pub index_count: u32,
}

/// The flat geometry buffers for one frame, in the layout the platform's
/// `drawElements` pass consumes directly.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameGeometry {
    /// Vertices in world space.
    pub vertices: Vec<Vertex>,
    /// Triangle indices into `vertices`.
    pub indices: Vec<u32>,
    /// Draw ranges in slot draw order.
    pub draws: Vec<DrawCommand>,
}

/// One fully-resolved render frame.
///
/// `pages` are uploaded once at load; `geometry` is re-uploaded every tick.
/// A frame with no draws is valid (an empty/hidden model) and the platform
/// simply presents the cleared texture.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RenderFrame {
    /// Texture pages for this model, in page-index order.
    pub pages: Vec<TexturePayload>,
    /// The posed geometry for this tick.
    pub geometry: FrameGeometry,
}
#[cfg(test)]
mod tdd_w161_tests {
    use super::*;

    #[test]
    fn from_wire_known_values_decode_exactly() {
        assert_eq!(BlendMode::from_wire(0), BlendMode::Normal);
        assert_eq!(BlendMode::from_wire(1), BlendMode::Additive);
        assert_eq!(BlendMode::from_wire(2), BlendMode::Multiply);
        assert_eq!(BlendMode::from_wire(3), BlendMode::Screen);
    }

    #[test]
    fn from_wire_unknown_values_fall_back_to_normal() {
        for v in [-1, -2, 4, 5, 255, i32::MIN, i32::MAX] {
            assert_eq!(BlendMode::from_wire(v), BlendMode::Normal, "wire={v}");
        }
    }

    #[test]
    fn to_wire_preserves_frozen_integer_values() {
        assert_eq!(BlendMode::Normal.to_wire(), 0);
        assert_eq!(BlendMode::Additive.to_wire(), 1);
        assert_eq!(BlendMode::Multiply.to_wire(), 2);
        assert_eq!(BlendMode::Screen.to_wire(), 3);
    }

    #[test]
    fn blend_mode_wire_roundtrip_for_all_variants() {
        for m in [
            BlendMode::Normal,
            BlendMode::Additive,
            BlendMode::Multiply,
            BlendMode::Screen,
        ] {
            assert_eq!(BlendMode::from_wire(m.to_wire()), m);
        }
    }

    #[test]
    fn blend_mode_and_texture_format_default_to_first_variant() {
        assert_eq!(BlendMode::default(), BlendMode::Normal);
        assert_eq!(TextureFormat::default(), TextureFormat::Rgba8);
        assert_eq!(TextureFormat::Rgba8 as u8, 0);
    }

    #[test]
    fn default_frame_is_empty_but_structurally_valid() {
        let frame = RenderFrame::default();
        assert!(frame.pages.is_empty());
        assert!(frame.geometry.vertices.is_empty());
        assert!(frame.geometry.indices.is_empty());
        assert!(frame.geometry.draws.is_empty());
        assert_eq!(frame, RenderFrame::default());
    }

    #[test]
    fn vertex_and_draw_command_defaults_are_zeroed() {
        let v = Vertex::default();
        assert_eq!((v.x, v.y, v.z, v.u, v.v), (0.0, 0.0, 0.0, 0.0, 0.0));
        let d = DrawCommand::default();
        assert_eq!(d.page, 0);
        assert_eq!(d.blend, BlendMode::Normal);
        assert_eq!(d.alpha, 0.0);
        assert_eq!((d.vertex_offset, d.vertex_count), (0, 0));
        assert_eq!((d.index_offset, d.index_count), (0, 0));
    }

    #[test]
    fn texture_payload_carries_fields_and_clones_independently() {
        let p = TexturePayload {
            name: "atlas".to_string(),
            width: 2,
            height: 1,
            format: TextureFormat::Rgba8,
            premultiplied_alpha: true,
            pixels: vec![255, 0, 0, 128, 0, 255, 0, 255],
        };
        assert_eq!(p.pixels.len(), (p.width * p.height * 4) as usize);
        let mut q = p.clone();
        assert_eq!(p, q);
        q.pixels[0] = 0;
        q.premultiplied_alpha = false;
        assert_eq!(p.pixels[0], 255);
        assert!(p.premultiplied_alpha);
        assert_ne!(p, q);
    }

    #[test]
    fn frame_with_geometry_retains_buffers_and_draw_order() {
        let frame = RenderFrame {
            pages: vec![TexturePayload {
                name: "page0".to_string(),
                width: 1,
                height: 1,
                format: TextureFormat::Rgba8,
                premultiplied_alpha: false,
                pixels: vec![0, 0, 0, 0],
            }],
            geometry: FrameGeometry {
                vertices: vec![
                    Vertex {
                        x: 1.0,
                        y: 2.0,
                        z: 0.0,
                        u: 0.5,
                        v: 0.5,
                    },
                    Vertex::default(),
                    Vertex::default(),
                ],
                indices: vec![0, 1, 2],
                draws: vec![DrawCommand {
                    page: 0,
                    blend: BlendMode::Additive,
                    alpha: 0.75,
                    vertex_offset: 0,
                    vertex_count: 3,
                    index_offset: 0,
                    index_count: 3,
                }],
            },
        };
        assert_eq!(frame.pages.len(), 1);
        assert_eq!(frame.pages[0].name, "page0");
        assert_eq!(frame.geometry.vertices[0].x, 1.0);
        assert_eq!(frame.geometry.indices, vec![0, 1, 2]);
        let draw = &frame.geometry.draws[0];
        assert_eq!(draw.blend.to_wire(), 1);
        assert_eq!(draw.alpha, 0.75);
        assert_eq!(draw.vertex_count, 3);
        assert_eq!(draw.index_count, 3);
        // Clone is deep: mutating a copy does not affect the original.
        let mut cloned = frame.clone();
        cloned.geometry.draws[0].blend = BlendMode::Screen;
        assert_eq!(frame.geometry.draws[0].blend, BlendMode::Additive);
    }

    #[test]
    fn vertex_equality_distinguishes_uv_and_position() {
        let base = Vertex {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            u: 0.0,
            v: 0.0,
        };
        assert_eq!(base, Vertex::default());
        assert_ne!(base, Vertex { u: 1.0, ..base });
        assert_ne!(base, Vertex { z: -1.0, ..base });
    }
}
