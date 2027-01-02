// SPDX-License-Identifier: MIT
//! Inochi2D native bridge backed by pure-Rust `inox2d` and a CPU rasterizer.
//!
//! Puppets are parsed from `.inp`/`.inx` bundles, decoded into RGBA8 texture
//! pages registered with the platform's [`TextureRegistry`], and rasterized
//! into straight-alpha RGBA8 each tick behind [`RendererBackend`]. A native
//! wgpu Inochi2D renderer can replace [`raster::CpuRasterizer`] later without
//! changing the stage worker contract.

pub mod params;
mod raster;

use std::collections::HashMap;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use inox2d::formats::inp::parse_inp;
use inox2d::puppet::Puppet;
use inox2d::render::InoxRendererExt;
use serde_json::Value;

use crate::contract::{
    BackendKind, CueStamp, RenderFrame, RendererBackend, TextureFormat, TexturePayload,
    TextureRegistry, airi_render_handle,
};
use crate::contract::ffi::TextureRollback;

use self::params::{EmotionCue, MouthPose, apply_frame, validate_mouth};
use self::raster::CpuRasterizer;

const DEFAULT_VIEWPORT: (u32, u32) = (512, 512);
const MAX_VIEWPORT: u32 = 2048;
const INP_MAGIC: &[u8; 8] = b"TRNSRTS\0";

struct Loaded {
    puppet: Puppet,
    textures: Vec<Vec<u8>>,
    texture_sizes: Vec<(u32, u32)>,
    texture_ids: Vec<u32>,
    mouth: MouthPose,
    emotion: Option<EmotionCue>,
    ambient: f32,
}

/// Native Inochi2D renderer producing straight-alpha RGBA8 frames on the CPU.
pub struct Inochi2dNativeRenderer {
    registry: TextureRegistry,
    next_id: u64,
    models: HashMap<u64, Loaded>,
    viewport: (u32, u32),
}

impl Inochi2dNativeRenderer {
    /// Bind the Inochi2D driver to the platform's texture registry.
    pub fn new(registry: TextureRegistry) -> Self {
        Self {
            registry,
            next_id: 1,
            models: HashMap::new(),
            viewport: DEFAULT_VIEWPORT,
        }
    }

    fn loaded(&mut self, handle: airi_render_handle) -> Result<&mut Loaded> {
        self.models
            .get_mut(&handle.id)
            .ok_or_else(|| anyhow!("Inochi2D handle {} is not loaded", handle.id))
    }

    fn decode_viewport(options: Option<&str>) -> Result<Option<(u32, u32)>> {
        let Some(options) = options else {
            return Ok(None);
        };
        if options.contains('\0') {
            bail!("Inochi2D options contain a NUL byte");
        }
        let value: Value = serde_json::from_str(options)
            .map_err(|_| anyhow!("Inochi2D options must be a JSON object"))?;
        if !value.is_object() {
            bail!("Inochi2D options must be a JSON object");
        }
        let size = value
            .get("outputSize")
            .or_else(|| value.get("viewport"))
            .or_else(|| value.get("stageSize"));
        let Some(size) = size else {
            return Ok(None);
        };
        let (width, height) = match size {
            Value::Array(items) if items.len() == 2 => {
                (items[0].as_u64(), items[1].as_u64())
            }
            Value::Object(map) => (
                map.get("width").and_then(Value::as_u64),
                map.get("height").and_then(Value::as_u64),
            ),
            _ => bail!("Inochi2D viewport option must be [width, height] or an object"),
        };
        let (Some(width), Some(height)) = (width, height) else {
            bail!("Inochi2D viewport width and height must be positive integers");
        };
        if width == 0 || height == 0 || width > MAX_VIEWPORT as u64 || height > MAX_VIEWPORT as u64
        {
            bail!("Inochi2D viewport must be between 1x1 and {MAX_VIEWPORT}x{MAX_VIEWPORT}");
        }
        Ok(Some((width as u32, height as u32)))
    }

    fn validate_payload(data: &[u8]) -> Result<()> {
        if data.len() < 12 || &data[..8] != INP_MAGIC {
            bail!("Inochi2D puppet has invalid magic bytes");
        }
        let len = u32::from_be_bytes([data[8], data[9], data[10], data[11]]) as usize;
        let end = 12usize
            .checked_add(len)
            .ok_or_else(|| anyhow!("Inochi2D payload length overflow"))?;
        if end > data.len() {
            bail!("Inochi2D puppet payload is truncated");
        }
        let payload: Value = serde_json::from_slice(&data[12..end])
            .map_err(|_| anyhow!("Inochi2D puppet payload is not valid JSON"))?;
        let mut stack = vec![&payload];
        while let Some(node) = stack.pop() {
            match node {
                Value::Object(map) => {
                    if map.get("type").and_then(Value::as_str) == Some("MeshGroup") {
                        bail!("Inochi2D puppet uses mesh groups, which is not supported yet");
                    }
                    if map.contains_key("animations") {
                        bail!("Inochi2D puppet uses animations, which is not supported yet");
                    }
                    stack.extend(map.values());
                }
                Value::Array(items) => stack.extend(items),
                _ => {}
            }
        }
        Ok(())
    }

    /// Load a `.inp`/`.inx` puppet and return the platform handle for it.
    pub fn load_with_options_in_cache(
        &mut self,
        path: &str,
        options: Option<&str>,
        _cache_root: &Path,
    ) -> Result<airi_render_handle> {
        let requested_viewport = Self::decode_viewport(options)?;
        let file = Path::new(path);
        if !file.is_file() {
            bail!("Inochi2D model file does not exist: {path}");
        }
        let data = std::fs::read(file)?;
        Self::validate_payload(&data)?;
        let model = parse_inp(Cursor::new(&data))?;

        let mut decoded = Vec::with_capacity(model.textures.len());
        let mut sizes = Vec::with_capacity(model.textures.len());
        for tex in &model.textures {
            let image = image::load_from_memory_with_format(&tex.data, tex.format)?;
            let rgba = image.to_rgba8();
            sizes.push((rgba.width(), rgba.height()));
            decoded.push(rgba.into_raw());
        }

        let mut rollback = TextureRollback::new(&self.registry);
        let mut ids = Vec::with_capacity(decoded.len());
        for (_pixels, (width, height)) in decoded.iter().zip(sizes.iter()) {
            let id = self
                .registry
                .register(*width, *height)
                .ok_or_else(|| anyhow!("platform register_texture refused an Inochi2D page"))?;
            rollback.track(id);
            ids.push(id);
        }

        let mut puppet = model.puppet;
        let initialized = catch_unwind(AssertUnwindSafe(|| {
            puppet.init_transforms();
            puppet.init_rendering();
            puppet.init_params();
            puppet.init_physics();
        }));
        if initialized.is_err() {
            bail!("Inochi2D puppet components could not be initialized");
        }
        if puppet.render_ctx.is_none() || puppet.param_ctx.is_none() {
            bail!("Inochi2D puppet render or parameter context is missing");
        }

        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or_else(|| anyhow!("Inochi2D handle space exhausted"))?;
        let handle = airi_render_handle {
            id,
            texture_id: ids.first().copied().unwrap_or(0),
        };
        if let Some(viewport) = requested_viewport {
            self.viewport = viewport;
        }
        self.models.insert(
            id,
            Loaded {
                puppet,
                textures: decoded,
                texture_sizes: sizes,
                texture_ids: rollback.commit(),
                mouth: MouthPose::default(),
                emotion: None,
                ambient: 0.0,
            },
        );
        Ok(handle)
    }

    /// Apply five vowel weights to the loaded puppet's mouth parameters.
    pub fn set_visemes(&mut self, handle: airi_render_handle, weights: [f32; 5]) -> Result<()> {
        let level = weights.iter().copied().fold(0.0_f32, f32::max);
        self.set_mouth_pose(handle, MouthPose { vowels: weights, level })
    }

    fn set_mouth_pose(&mut self, handle: airi_render_handle, pose: MouthPose) -> Result<()> {
        let loaded = self.loaded(handle)?;
        validate_mouth(&mut loaded.puppet, &pose)?;
        loaded.mouth = pose;
        Ok(())
    }

    /// Advance and rasterize one frame into caller-owned straight-alpha RGBA8.
    ///
    /// The output vector is cleared first; on any error it stays empty so a
    /// stale prior frame is never presented.
    pub fn render_rgba_into(
        &mut self,
        handle: airi_render_handle,
        dt: f32,
        rgba: &mut Vec<u8>,
    ) -> Result<(u32, u32)> {
        rgba.clear();
        let (width, height) = self.viewport;
        let byte_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| anyhow!("Inochi2D viewport exceeds addressable size"))?;
        let loaded = self.loaded(handle)?;
        let result = catch_unwind(AssertUnwindSafe(|| {
            apply_frame(
                &mut loaded.puppet,
                &loaded.mouth,
                loaded.emotion.as_ref(),
                loaded.ambient,
                dt,
            )?;
            let Some(render_ctx) = loaded.puppet.render_ctx.as_ref() else {
                bail!("Inochi2D render context is missing");
            };
            rgba.try_reserve(byte_len)
                .map_err(|error| anyhow!("cannot reserve Inochi2D frame: {error}"))?;
            rgba.resize(byte_len, 0);
            let rasterizer = CpuRasterizer::new(
                rgba,
                width,
                height,
                &loaded.textures,
                &loaded.texture_sizes,
                &render_ctx.vertex_buffers,
            );
            rasterizer.draw(&loaded.puppet);
            if let Some(error) = rasterizer.take_error() {
                bail!("{error}");
            }
            Ok((width, height))
        }));
        match result {
            Ok(Ok(size)) => Ok(size),
            Ok(Err(error)) => {
                rgba.clear();
                Err(error)
            }
            Err(_) => {
                rgba.clear();
                bail!("Inochi2D rasterizer panicked on this puppet")
            }
        }
    }
}

impl RendererBackend for Inochi2dNativeRenderer {
    fn kind(&self) -> BackendKind {
        BackendKind::Inochi2D
    }

    fn is_available(&self) -> bool {
        true
    }

    fn load(&mut self, asset_path: &str) -> Result<(airi_render_handle, RenderFrame)> {
        self.load_with_options(asset_path, None)
    }

    fn load_with_options(
        &mut self,
        asset_path: &str,
        options_json: Option<&str>,
    ) -> Result<(airi_render_handle, RenderFrame)> {
        let root = Path::new(asset_path)
            .parent()
            .unwrap_or_else(|| Path::new("."));
        let handle = self.load_with_options_in_cache(asset_path, options_json, root)?;
        let frame = self.render(handle, 0.0)?;
        Ok((handle, frame))
    }

    fn set_options(&mut self, handle: airi_render_handle, options_json: &str) -> Result<()> {
        let _ = self.loaded(handle)?;
        if let Some(viewport) = Self::decode_viewport(Some(options_json))? {
            self.viewport = viewport;
        }
        Ok(())
    }

    fn set_lip_sync(&mut self, handle: airi_render_handle, weight: f32) -> Result<()> {
        self.set_mouth_pose(
            handle,
            MouthPose {
                vowels: [0.0; 5],
                level: weight,
            },
        )
    }

    fn set_emotion(
        &mut self,
        handle: airi_render_handle,
        tag: &str,
        kind: &str,
        intensity: f32,
        stamp: CueStamp,
    ) -> Result<()> {
        let loaded = self.loaded(handle)?;
        loaded.emotion = Some(EmotionCue {
            tag: tag.to_owned(),
            kind: kind.to_owned(),
            intensity,
            stamp,
        });
        Ok(())
    }

    fn get_emotion(&mut self, handle: airi_render_handle) -> Result<(String, String, f32, CueStamp)> {
        let loaded = self.loaded(handle)?;
        Ok(loaded
            .emotion
            .as_ref()
            .map(|cue| (cue.tag.clone(), cue.kind.clone(), cue.intensity, cue.stamp))
            .unwrap_or_default())
    }

    fn set_ambient_phase(&mut self, handle: airi_render_handle, phase: f32) -> Result<()> {
        self.loaded(handle)?.ambient = phase;
        Ok(())
    }

    fn pages(&mut self, handle: airi_render_handle) -> Result<Vec<TexturePayload>> {
        let loaded = self.loaded(handle)?;
        Ok(loaded
            .textures
            .iter()
            .zip(loaded.texture_sizes.iter())
            .enumerate()
            .map(|(index, (pixels, &(width, height)))| TexturePayload {
                name: format!("inochi2d-{index}"),
                width,
                height,
                format: TextureFormat::Rgba8,
                premultiplied_alpha: false,
                pixels: pixels.clone(),
            })
            .collect())
    }

    fn render(
        &mut self,
        handle: airi_render_handle,
        delta_seconds: f32,
    ) -> Result<RenderFrame> {
        let mut rgba = Vec::new();
        let (width, height) = self.render_rgba_into(handle, delta_seconds, &mut rgba)?;
        let vertices = vec![
            crate::contract::Vertex { x: 0.0, y: 0.0, z: 0.0, u: 0.0, v: 0.0 },
            crate::contract::Vertex { x: 0.0, y: height as f32, z: 0.0, u: 0.0, v: 1.0 },
            crate::contract::Vertex { x: width as f32, y: 0.0, z: 0.0, u: 1.0, v: 0.0 },
            crate::contract::Vertex { x: width as f32, y: height as f32, z: 0.0, u: 1.0, v: 1.0 },
        ];
        Ok(RenderFrame {
            pages: vec![TexturePayload {
                name: "inochi2d-output".to_owned(),
                width,
                height,
                format: TextureFormat::Rgba8,
                premultiplied_alpha: false,
                pixels: rgba,
            }],
            geometry: crate::contract::FrameGeometry {
                vertices,
                indices: vec![0, 1, 2, 2, 1, 3],
                draws: vec![crate::contract::DrawCommand {
                    page: 0,
                    blend: crate::contract::BlendMode::Normal,
                    alpha: 1.0,
                    vertex_offset: 0,
                    vertex_count: 4,
                    index_offset: 0,
                    index_count: 6,
                }],
            },
        })
    }

    fn dispose(&mut self, handle: airi_render_handle) -> Result<()> {
        if let Some(loaded) = self.models.remove(&handle.id) {
            for id in loaded.texture_ids {
                self.registry.release(id);
            }
        }
        Ok(())
    }
}
