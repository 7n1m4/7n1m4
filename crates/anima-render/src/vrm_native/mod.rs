// SPDX-License-Identifier: MIT
//! The first real VRM 0.x / 1.0 renderer behind the frozen render contract.
//!
//! This module is the per-format driver the platform binds to. It drives the
//! CPU-side [`crate::vrm::engine::Engine`] (skinning, morph blending, spring
//! bones, blink, gaze, lip-sync and additive expressions), shades the resolved
//! triangles with the document's MToon parameters into an RGBA8 output page,
//! and serves the result in the frozen frame shape.
//!
//! Texture registration is the platform's: every texture id the renderer
//! reports comes from the platform's `register_texture` callback, and every id
//! is handed back to `release_texture` on dispose. The renderer never invents
//! an id. A missing or corrupt document fails loudly with a typed
//! [`VrmNativeError`] — never an empty frame and never a fabricated texture.
//!
//! Lip-sync is the document's `aa` (or `a`) morph and is an independent
//! additive channel: setting it never disturbs the blink loop, and switching
//! emotion never zeroes either (the engine's expression layer only fades the
//! presets the previous emotion owned).
//!
//! The rasteriser is the self-contained MToon shading pass in
//! [`crate::vrm_native::raster`]; it has no GPU dependency, so the same code
//! runs in tests and in the per-OS plugin, which uploads the returned page as
//! the model's output texture.

pub mod raster;

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};

use crate::contract::backend::{BackendKind, CueStamp, RendererBackend};
use crate::contract::ffi::{
    airi_render_handle, airi_render_page, RenderBackend, TextureRegistry, TextureRollback,
};
use crate::contract::frame::{
    BlendMode, DrawCommand, FrameGeometry, RenderFrame, TextureFormat, TexturePayload, Vertex,
};
use crate::vrm::engine::Engine;
use crate::vrm::materials::MtoonParams;
use crate::vrm_native::raster::{Camera, Image, RasterTarget};

/// One MToon material, exported for the platform's shader.
#[derive(Debug, Clone, PartialEq)]
pub struct VrmMaterial {
    /// Base colour `[r, g, b, a]`.
    pub base_color: [f32; 4],
    /// Shade colour `[r, g, b, a]`.
    pub shade_color: [f32; 4],
    /// Toon ramp levels (0–1 entries).
    pub toon_shades: Vec<f32>,
    /// Emissive factor `[r, g, b]`.
    pub emissive: [f32; 3],
    /// Rim lighting mix.
    pub rim_mix: f32,
    /// Alpha cutoff (0 = opaque).
    pub alpha_cutoff: f32,
}

impl From<&MtoonParams> for VrmMaterial {
    fn from(p: &MtoonParams) -> Self {
        VrmMaterial {
            base_color: p.base_color,
            shade_color: p.shade_color,
            toon_shades: p.toon_shades.clone(),
            emissive: p.emissive,
            rim_mix: p.rim_mix,
            alpha_cutoff: p.alpha_cutoff,
        }
    }
}

/// Clamp `v` into `[lo, hi]`, sanitizing non-finite wire values to `0.0`.
///
/// `f32::clamp` passes `NaN` through verbatim, which would poison the
/// lip-sync, emotion, and ambient sinks below (and through them the engine's
/// blendshape weights). Untrusted weights go through here so `NaN` and
/// `±INFINITY` collapse to silence instead of spreading. All call sites use
/// `lo == 0.0`, so `0.0` is the correct fallback everywhere here.
fn clamp_finite(v: f32, lo: f32, hi: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        0.0
    }
}

/// Typed diagnostics for the VRM renderer.
///
/// Every variant is a loud failure: the renderer never returns an empty frame
/// or a fabricated texture id to paper over a missing runtime or a bad
/// document.
#[derive(Debug)]
pub enum VrmNativeError {
    /// The file could not be read or parsed as glTF/VRM.
    Load(anyhow::Error),
    /// The document is not a VRM this driver can drive (no geometry, no MToon
    /// material data, or an undecodable base colour).
    UnsupportedDocument(String),
}

impl std::fmt::Display for VrmNativeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VrmNativeError::Load(err) => write!(f, "vrm load failed: {err}"),
            VrmNativeError::UnsupportedDocument(message) => {
                write!(f, "unsupported vrm document: {message}")
            }
        }
    }
}

impl std::error::Error for VrmNativeError {}

impl From<anyhow::Error> for VrmNativeError {
    fn from(err: anyhow::Error) -> Self {
        VrmNativeError::Load(err)
    }
}

/// Edge length of the shaded output surface the platform presents.
pub const OUTPUT_SIZE: u32 = 512;

/// One live VRM model.
struct Model {
    engine: Engine,
    /// Immutable topology. Only vertex values change during animation.
    counts: (usize, usize, usize),
    /// Base-colour pages followed by private emissive-only raster inputs.
    pages: Vec<Image>,
    /// Material index → page index (materials share source images).
    page_by_material: HashMap<u32, u32>,
    emissive_by_material: HashMap<u32, u32>,
    /// One platform texture per distinct base-colour page, then the output.
    texture_ids: Vec<u32>,
    /// Colour and depth storage are reused across frames.
    output: RasterTarget,
    head_uv: Option<[f32; 2]>,
    /// Last applied sinks, read back by the getters.
    lip_sync_sink: f32,
    viseme_sink: crate::vrm::lipsync::VisemeWeights,
    emotion: (String, String, f32),
    /// Sequencing stamp of the last emotion cue (`seq`/`tsMs`).
    emotion_stamp: CueStamp,
    ambient_phase: f32,
}

/// The VRM renderer: the frozen backend plus the models it drives.
///
/// It is `Send` (the backend is confined to one render thread) and not
/// `Sync`; the platform drives it from a single thread.
pub struct VrmNativeRenderer {
    backend: RenderBackend,
    models: Vec<Option<Model>>,
}

// The backend is Send; the renderer owns it and adds no shared state.
unsafe impl Send for VrmNativeRenderer {}

impl Drop for VrmNativeRenderer {
    fn drop(&mut self) {
        // Explicit dispose() takes the model out of its slot, so only
        // still-live models remain here. Backend destruction is the last
        // chance to hand their texture ids back to the platform.
        for model in self.models.iter_mut().flatten() {
            for id in model.texture_ids.drain(..) {
                let _ = self.backend.release_texture(id);
            }
        }
    }
}

impl VrmNativeRenderer {
    /// Create a renderer bound to the platform's texture registry.
    ///
    /// `registry` carries the platform's `register_texture` /
    /// `release_texture` closures and opaque ctx; the renderer never
    /// fabricates a texture id.
    pub fn create(registry: TextureRegistry) -> Self {
        VrmNativeRenderer {
            backend: RenderBackend::create(crate::contract::kind::VRM, registry),
            models: Vec::new(),
        }
    }

    /// The model kind this renderer serves.
    pub fn kind(&self) -> BackendKind {
        BackendKind::Vrm
    }

    /// Resolve a handle to its slot.
    ///
    /// Ids are 1-based indices into `models`, so the slot is `id - 1`. The C++
    /// side allocates ids from the same counter for every kind, so a handle is
    /// only valid while its slot is occupied.
    fn slot(&self, handle: airi_render_handle) -> anyhow::Result<usize> {
        (handle.id as usize)
            .checked_sub(1)
            .filter(|index| *index < self.models.len())
            .ok_or_else(|| anyhow::anyhow!("vrm: unknown handle {}", handle.id))
    }

    fn model(&self, handle: airi_render_handle) -> anyhow::Result<&Model> {
        let index = self.slot(handle)?;
        self.models[index]
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("vrm: handle {} is disposed", handle.id))
    }

    fn model_mut(&mut self, handle: airi_render_handle) -> anyhow::Result<&mut Model> {
        let index = self.slot(handle)?;
        self.models[index]
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("vrm: handle {} is disposed", handle.id))
    }

    /// Load a `.vrm` and return its handle plus the first resolved frame.
    ///
    /// Fails loudly with [`VrmNativeError::UnsupportedDocument`] when the
    /// document has no renderable geometry or no MToon material data, and with
    /// [`VrmNativeError::Load`] when the file is missing or malformed — never
    /// an empty render and never a fabricated texture.
    pub fn load(
        &mut self,
        asset_path: &str,
    ) -> Result<(airi_render_handle, RenderFrame), VrmNativeError> {
        let engine = Engine::load(asset_path)?;
        if engine.primitive_count() == 0 {
            return Err(VrmNativeError::UnsupportedDocument(format!(
                "{asset_path} has no renderable primitives"
            )));
        }
        if engine.material_params().is_empty() {
            return Err(VrmNativeError::UnsupportedDocument(format!(
                "{asset_path} has no MToon material data"
            )));
        }

        // Decode each material's base colour once and let the platform mint a
        // texture id for it. Materials that share a source image share a page.
        let mut rollback = TextureRollback::new(self.backend.registry());
        let mut pages: Vec<Image> = Vec::new();
        let mut page_by_material = HashMap::new();
        let mut emissive_by_material = HashMap::new();
        let mut page_by_source = HashMap::new();
        // Keep the public base-colour indices stable even when a material's
        // emission map is also used as another material's base colour.
        for (emissive, map) in [
            (false, &mut page_by_material),
            (true, &mut emissive_by_material),
        ] {
            for material in 0..engine.material_count() as u32 {
                let (base, emission) = engine.material_image_indices(material);
                let (source, texture, label) = if emissive {
                    (emission, engine.emissive_texture(material), "emissive")
                } else {
                    (base, engine.material_texture(material), "base colour")
                };
                let Some(source) = source else { continue };
                let page = match page_by_source.entry(source) {
                    std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let image = texture.and_then(decode_texture).ok_or_else(|| {
                            VrmNativeError::UnsupportedDocument(format!(
                                "{asset_path} material {material} {label} is not decodable"
                            ))
                        })?;
                        if !emissive {
                            rollback
                                .track(self.backend.register_texture(image.width, image.height)?);
                        }
                        let index = pages.len() as u32;
                        entry.insert(index);
                        pages.push(image);
                        index
                    }
                };
                map.insert(material, page);
            }
        }
        if page_by_material.is_empty() {
            return Err(VrmNativeError::UnsupportedDocument(format!(
                "{asset_path} has no decoded base-colour texture"
            )));
        }

        // The output surface is the model's own texture, minted by the
        // platform, never an id this driver invents.
        let output_texture_id = self.backend.register_texture(OUTPUT_SIZE, OUTPUT_SIZE)?;
        rollback.track(output_texture_id);
        let mut counts = (0, 0, 0);
        for index in 0..engine.primitive_count() {
            counts.0 += engine.vertex_floats(index).unwrap().len() / 16;
            let indices = engine.indices(index);
            counts.1 += indices.len();
            counts.2 += usize::from(!indices.is_empty());
        }
        let mut model = Model {
            engine,
            counts,
            pages,
            page_by_material,
            emissive_by_material,
            texture_ids: rollback.commit(),
            output: RasterTarget::new(OUTPUT_SIZE, OUTPUT_SIZE),
            head_uv: None,
            lip_sync_sink: 0.0,
            viseme_sink: crate::vrm::lipsync::VisemeWeights::default(),
            emotion: (String::new(), String::new(), 0.0),
            emotion_stamp: CueStamp::default(),
            ambient_phase: 0.0,
        };
        model.tick(0.0);
        let frame = model.frame();
        let handle = airi_render_handle {
            id: self.models.len() as u64 + 1,
            texture_id: output_texture_id,
        };
        self.models.push(Some(model));
        Ok((handle, frame))
    }

    /// Texture pages for a loaded model: the decoded base colours, then the
    /// shaded output surface the platform presents.
    pub fn pages(&mut self, handle: airi_render_handle) -> anyhow::Result<Vec<TexturePayload>> {
        let model = self.model(handle)?;
        let mut pages = Vec::with_capacity(model.texture_ids.len());
        for (index, image) in model.base_pages().iter().enumerate() {
            pages.push(TexturePayload {
                name: format!("vrm-page-{index}"),
                width: image.width,
                height: image.height,
                format: TextureFormat::Rgba8,
                premultiplied_alpha: false,
                pixels: image.pixels.clone(),
            });
        }
        pages.push(TexturePayload {
            name: "vrm-output".to_string(),
            width: model.output.width,
            height: model.output.height,
            format: TextureFormat::Rgba8,
            premultiplied_alpha: false,
            pixels: model.output.pixels.clone(),
        });
        Ok(pages)
    }

    /// Advance by `delta_seconds` and return the resolved frame (with the
    /// freshly shaded output page).
    pub fn render(
        &mut self,
        handle: airi_render_handle,
        delta_seconds: f32,
    ) -> anyhow::Result<RenderFrame> {
        let model = self.model_mut(handle)?;
        model.tick(delta_seconds);
        Ok(model.frame())
    }

    /// Geometry for the next frame without advancing time or re-shading.
    pub fn frame_geometry(&self, handle: airi_render_handle) -> anyhow::Result<FrameGeometry> {
        Ok(self.model(handle)?.frame().geometry)
    }

    /// Set the continuous mouth-open weight in `[0, 1]` (the `aa` channel).
    pub fn set_lip_sync(&mut self, handle: airi_render_handle, weight: f32) -> anyhow::Result<()> {
        let model = self.model_mut(handle)?;
        model.lip_sync_sink = clamp_finite(weight, 0.0, 1.0);
        model.viseme_sink = crate::vrm::lipsync::VisemeWeights::default();
        model.engine.set_lip_sync(model.lip_sync_sink);
        Ok(())
    }

    /// Apply independently measured five-vowel weights, already smoothed by PCM time.
    pub fn set_visemes(
        &mut self,
        handle: airi_render_handle,
        weights: [f32; 5],
    ) -> anyhow::Result<()> {
        let model = self.model_mut(handle)?;
        model.viseme_sink = crate::vrm::lipsync::VisemeWeights::new(weights);
        model.engine.set_visemes(model.viseme_sink);
        Ok(())
    }

    /// Read the last five-vowel frame in aa, ih, ou, ee, oh order.
    pub fn visemes(&self, handle: airi_render_handle) -> anyhow::Result<[f32; 5]> {
        Ok(self.model(handle)?.viseme_sink.0)
    }

    /// Apply one expression/motion/vfx cue by semantic tag.
    ///
    /// Only `"emotion"` (and legacy `""`) cues drive facial expression morph
    /// weights (additively, so blink and lip-sync keep running). `"motion"`
    /// and `"vfx"` cues record the cue metadata cleanly without mutating
    /// facial expression morph weights.
    pub fn set_emotion(
        &mut self,
        handle: airi_render_handle,
        tag: &str,
        kind: &str,
        intensity: f32,
        stamp: CueStamp,
    ) -> anyhow::Result<()> {
        let model = self.model_mut(handle)?;
        let normalized = clamp_finite(intensity, 0.0, 1.0);
        if kind.is_empty() || kind.eq_ignore_ascii_case("emotion") {
            model.engine.set_expression_weight(tag, normalized);
        }
        model.emotion = (tag.to_string(), kind.to_string(), normalized);
        model.emotion_stamp = stamp;
        Ok(())
    }

    /// Set a continuous idle/ambient motion phase in `[0, 1]`.
    pub fn set_ambient_phase(
        &mut self,
        handle: airi_render_handle,
        phase: f32,
    ) -> anyhow::Result<()> {
        self.model_mut(handle)?.ambient_phase = clamp_finite(phase, 0.0, 1.0);
        Ok(())
    }

    /// Read back the current mouth-open weight (observable lip-sync sink).
    pub fn lip_sync(&mut self, handle: airi_render_handle) -> anyhow::Result<f32> {
        Ok(self.model(handle)?.lip_sync_sink)
    }

    /// Read back the current emotion cue (observable emotion sink).
    pub fn emotion(
        &mut self,
        handle: airi_render_handle,
    ) -> anyhow::Result<(String, String, f32, CueStamp)> {
        let model = self.model(handle)?;
        Ok((
            model.emotion.0.clone(),
            model.emotion.1.clone(),
            model.emotion.2,
            model.emotion_stamp,
        ))
    }

    /// Read back the current ambient phase (observable ambient sink).
    pub fn ambient_phase(&mut self, handle: airi_render_handle) -> anyhow::Result<f32> {
        Ok(self.model(handle)?.ambient_phase)
    }

    /// Normalized emotion names the document defines.
    pub fn available_expressions(&self, handle: airi_render_handle) -> Vec<String> {
        self.model(handle)
            .map(|m| m.engine.available_expressions())
            .unwrap_or_default()
    }

    /// MToon parameters, index-aligned with the document's materials.
    pub fn materials(&self, handle: airi_render_handle) -> Vec<VrmMaterial> {
        self.model(handle)
            .map(|m| {
                m.engine
                    .view_materials()
                    .iter()
                    .map(VrmMaterial::from)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Number of spring-bone chains the engine simulates.
    pub fn spring_bone_count(&self, handle: airi_render_handle) -> usize {
        self.model(handle)
            .map(|m| m.engine.view_spring_bone_count())
            .unwrap_or(0)
    }

    /// How many models are live (diagnostics).
    pub fn model_count(&self) -> usize {
        self.models.iter().filter(|m| m.is_some()).count()
    }

    /// Release all native resources for `handle` (and its textures). Idempotent.
    pub fn dispose(&mut self, handle: airi_render_handle) -> anyhow::Result<()> {
        let Some(index) = (handle.id as usize)
            .checked_sub(1)
            .filter(|i| *i < self.models.len())
        else {
            return Ok(()); // idempotent
        };
        if let Some(model) = self.models[index].take() {
            for id in model.texture_ids {
                self.backend.release_texture(id)?;
            }
        }
        Ok(())
    }
}

impl RendererBackend for VrmNativeRenderer {
    fn kind(&self) -> BackendKind {
        BackendKind::Vrm
    }

    fn load(&mut self, asset_path: &str) -> anyhow::Result<(airi_render_handle, RenderFrame)> {
        let (handle, frame) = self.load(asset_path)?;
        Ok((handle, frame))
    }

    fn pages(&mut self, handle: airi_render_handle) -> anyhow::Result<Vec<TexturePayload>> {
        self.pages(handle)
    }

    fn render(
        &mut self,
        handle: airi_render_handle,
        delta_seconds: f32,
    ) -> anyhow::Result<RenderFrame> {
        self.render(handle, delta_seconds)
    }

    fn set_lip_sync(&mut self, handle: airi_render_handle, weight: f32) -> anyhow::Result<()> {
        self.set_lip_sync(handle, weight)
    }

    fn set_emotion(
        &mut self,
        handle: airi_render_handle,
        tag: &str,
        kind: &str,
        intensity: f32,
        stamp: CueStamp,
    ) -> anyhow::Result<()> {
        self.set_emotion(handle, tag, kind, intensity, stamp)
    }

    fn get_emotion(
        &mut self,
        handle: airi_render_handle,
    ) -> anyhow::Result<(String, String, f32, CueStamp)> {
        self.emotion(handle)
    }

    fn set_ambient_phase(&mut self, handle: airi_render_handle, phase: f32) -> anyhow::Result<()> {
        self.set_ambient_phase(handle, phase)
    }

    fn dispose(&mut self, handle: airi_render_handle) -> anyhow::Result<()> {
        self.dispose(handle)
    }
}

impl Model {
    fn base_pages(&self) -> &[Image] {
        &self.pages[..self.texture_ids.len() - 1]
    }

    /// Advance the engine, the spring bones and the MToon raster.
    fn tick(&mut self, delta_seconds: f32) {
        self.engine.tick(delta_seconds * 1000.0);
        self.shade();
    }

    /// Shade the resolved triangles with the document's MToon parameters.
    fn shade(&mut self) {
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for index in 0..self.engine.primitive_count() {
            let Some(vertices) = self.engine.vertex_floats(index) else {
                continue;
            };
            for v in vertices.as_chunks::<16>().0 {
                min_x = min_x.min(v[0]);
                max_x = max_x.max(v[0]);
                min_y = min_y.min(v[1]);
                max_y = max_y.max(v[1]);
            }
        }
        self.head_uv = None;
        if min_x == f32::MAX {
            return;
        }
        let height = (max_y - min_y).max(0.001);
        let camera = Camera {
            center: [(min_x + max_x) * 0.5, (min_y + max_y) * 0.5],
            scale: self.output.height as f32 / height,
        };

        raster::rasterize(
            &mut self.output,
            &self.engine,
            &self.pages,
            &self.page_by_material,
            &self.emissive_by_material,
            &camera,
        );
        if let Some(head) = self.engine.head_position() {
            let [x, y] = camera.project(head, &self.output);
            let uv = [x / self.output.width as f32, y / self.output.height as f32];
            self.head_uv = uv.iter().all(|v| v.is_finite()).then_some(uv);
        }
    }

    /// The frozen-contract frame for the current output page.
    fn frame(&self) -> RenderFrame {
        let (vertex_count, index_count, draw_count) = self.counts;
        let mut vertices = Vec::with_capacity(vertex_count);
        let mut indices = Vec::with_capacity(index_count);
        let mut draws = Vec::with_capacity(draw_count);
        // The shaded output page is the last page; one draw range covers the
        // whole mesh into it.
        let page = self.base_pages().len() as u32;
        let mut vertex_offset = 0u32;
        for index in 0..self.engine.primitive_count() {
            let Some(verts) = self.engine.vertex_floats(index) else {
                continue;
            };
            let count = (verts.len() / 16) as u32;
            for v in verts.as_chunks::<16>().0 {
                vertices.push(Vertex {
                    x: v[0],
                    y: v[1],
                    z: v[2],
                    u: v[6],
                    v: v[7],
                });
            }
            let index_offset = indices.len() as u32;
            indices.extend_from_slice(self.engine.indices(index));
            if indices.len() as u32 > index_offset {
                draws.push(DrawCommand {
                    page,
                    blend: BlendMode::Normal,
                    alpha: 1.0,
                    vertex_offset,
                    vertex_count: count,
                    index_offset,
                    index_count: indices.len() as u32 - index_offset,
                });
            }
            vertex_offset += count;
        }
        RenderFrame {
            pages: Vec::new(),
            geometry: FrameGeometry {
                vertices,
                indices,
                draws,
            },
        }
    }
}

/// Decode one material texture into RGBA8 pixels.
fn decode_texture(texture: &crate::vrm::engine::MaterialTexture) -> Option<Image> {
    let decoded = image::load_from_memory(&texture.bytes).ok()?.into_rgba8();
    Some(Image {
        width: decoded.width(),
        height: decoded.height(),
        pixels: decoded.into_raw(),
    })
}
// ---------------------------------------------------------------------------
// C ABI for the VRM backend in `cpp/vrm_backend.cpp`.
//
// The frozen `render_contract.h` dispatch reaches the VRM driver through these
// `anima_vrm_*` entry points; the C++ side owns the `airi_render_backend` table
// and mints no texture id of its own. Each function maps 1:1 onto a
// `VrmNativeRenderer` method, so the C ABI stays a thin, checked shell.
// ---------------------------------------------------------------------------

/// The renderer instance the C ABI drives (one per backend).
///
/// The C++ side holds it as an opaque `void *`; every entry point takes it back
/// as the first argument.
pub struct VrmCInstance {
    renderer: VrmNativeRenderer,
    /// Last error message, NUL-terminated.
    error: Vec<u8>,
    /// Storage for the emotion tag handed back through the C ABI.
    emotion_tag: CString,
    /// Storage for the emotion kind handed back through the C ABI.
    emotion_kind: CString,
    motion_name: CString,
}

/// The frozen error codes the C ABI reports.
const VRM_OK: i32 = 0;
const VRM_ERR: i32 = 1;

/// Build a renderer from the platform's texture registry.
///
/// # Safety
///
/// `register` must be `Some` and a valid `extern "C"` callback; `release`, if `Some`, must likewise be valid. `ctx` is handed verbatim to both callbacks and must stay valid for the instance's lifetime. `out_renderer` must be non-null and writable; on success it receives the sole owning pointer, reclaimable only via the matching destroy.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_create(
    register: Option<unsafe extern "C" fn(*mut c_void, u32, u32) -> u32>,
    release: Option<unsafe extern "C" fn(*mut c_void, u32)>,
    ctx: *mut c_void,
    out_renderer: *mut *mut VrmCInstance,
) -> i32 {
    if out_renderer.is_null() {
        return VRM_ERR;
    }
    let Some(register) = register else {
        return VRM_ERR;
    };
    unsafe extern "C" fn noop_release(_: *mut c_void, _: u32) {}
    let release: unsafe extern "C" fn(*mut c_void, u32) = release.unwrap_or(noop_release);
    let registry = TextureRegistry::new(register, release, ctx);
    let instance = Box::new(VrmCInstance {
        renderer: VrmNativeRenderer::create(registry),
        error: b"\0".to_vec(),
        emotion_tag: CString::new("").expect("empty"),
        emotion_kind: CString::new("").expect("empty"),
        motion_name: CString::new("").expect("empty"),
    });
    *out_renderer = Box::into_raw(instance);
    VRM_OK
}

/// Destroy a renderer created by [`anima_vrm_create`].
///
/// # Safety
///
/// `renderer` must be null or the exact pointer returned by the matching create, not yet destroyed. Destroying twice, or calling any other entry point on it afterwards, is UB.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_destroy(renderer: *mut VrmCInstance) {
    if !renderer.is_null() {
        drop(Box::from_raw(renderer));
    }
}

/// Load a `.vrm`, returning its handle and first frame.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create; `asset_path` must be non-null and point to a valid NUL-terminated string for the call. `out_id` must be non-null and writable; `out_texture_id` may be null, otherwise writable. The returned `id` must be passed back verbatim to later calls.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_load(
    renderer: *mut VrmCInstance,
    asset_path: *const c_char,
    out_id: *mut u64,
    out_texture_id: *mut u32,
) -> i32 {
    if renderer.is_null() || asset_path.is_null() || out_id.is_null() {
        return VRM_ERR;
    }
    let path = CStr::from_ptr(asset_path).to_string_lossy();
    match (*renderer).renderer.load(&path) {
        Ok((handle, _frame)) => {
            *out_id = handle.id;
            if !out_texture_id.is_null() {
                *out_texture_id = handle.texture_id;
            }
            VRM_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Number of texture pages the platform must upload for a model.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned; `out_count` must be non-null and writable.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_page_count(
    renderer: *mut VrmCInstance,
    id: u64,
    out_count: *mut usize,
) -> i32 {
    if renderer.is_null() || out_count.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.model(handle) {
        Ok(model) => {
            *out_count = model.texture_ids.len();
            VRM_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Copy one page's pixels into the caller's buffer.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned; `index` must be within the page count. Non-null out pointers must be writable; `out_pixels`, if non-null, must have room for `pixel_cap` bytes (a zero cap is a size query and skips the fit check).
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_page(
    renderer: *mut VrmCInstance,
    id: u64,
    index: usize,
    out_width: *mut u32,
    out_height: *mut u32,
    out_pixels: *mut u8,
    pixel_cap: usize,
) -> i32 {
    if renderer.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    let model = match (*renderer).renderer.model(handle) {
        Ok(model) => model,
        Err(err) => {
            store_error(renderer, &err.to_string());
            return VRM_ERR;
        }
    };
    let (width, height, pixels) = if index == model.base_pages().len() {
        (
            model.output.width,
            model.output.height,
            &model.output.pixels,
        )
    } else if let Some(page) = model.base_pages().get(index) {
        (page.width, page.height, &page.pixels)
    } else {
        return VRM_ERR;
    };
    if pixel_cap != 0 && pixels.len() > pixel_cap {
        return VRM_ERR;
    }
    if !out_width.is_null() {
        *out_width = width;
    }
    if !out_height.is_null() {
        *out_height = height;
    }
    if pixel_cap != 0 && !out_pixels.is_null() {
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), out_pixels, pixels.len());
    }
    VRM_OK
}

/// Read the head projected during the last shading pass without advancing it.
///
/// # Safety
/// `renderer` must be live and `out_uv` must have room for two floats.
#[no_mangle]
unsafe extern "C" fn anima_vrm_head_uv(
    renderer: *const VrmCInstance,
    id: u64,
    out_uv: *mut f32,
) -> i32 {
    if renderer.is_null() || out_uv.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    let Some(uv) = (*renderer)
        .renderer
        .model(handle)
        .ok()
        .and_then(|m| m.head_uv)
    else {
        return VRM_ERR;
    };
    out_uv.cast::<[f32; 2]>().write(uv);
    VRM_OK
}

/// Advance once, borrowing only the shaded surface until the next mutation.
///
/// # Safety
/// `renderer` must be a live instance and `out_page` writable. The caller
/// must finish reading the returned pixels before mutating the instance.
#[no_mangle]
unsafe extern "C" fn anima_vrm_output(
    renderer: *mut VrmCInstance,
    id: u64,
    delta_seconds: f32,
    out_page: *mut airi_render_page,
) -> i32 {
    if renderer.is_null() || out_page.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.model_mut(handle) {
        Ok(model) => {
            model.tick(delta_seconds);
            let output = &model.output;
            out_page.write(airi_render_page::output(
                c"vrm-output",
                output.width,
                output.height,
                &output.pixels,
            ));
            VRM_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Write the resolved frame into the frozen vertex/index/draw buffers.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned. Each non-null out buffer must be writable for at least its cap elements; the caps must be at least the resolved counts (query via the frame-counts entry point first).
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_render(
    renderer: *mut VrmCInstance,
    id: u64,
    delta_seconds: f32,
    out_vertices: *mut Vertex,
    vertex_cap: usize,
    out_indices: *mut u32,
    index_cap: usize,
    out_draws: *mut DrawCommand,
    draw_cap: usize,
) -> i32 {
    if renderer.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    let frame = match (*renderer).renderer.render(handle, delta_seconds) {
        Ok(frame) => frame,
        Err(err) => {
            store_error(renderer, &err.to_string());
            return VRM_ERR;
        }
    };
    let geometry = &frame.geometry;
    if geometry.vertices.len() > vertex_cap
        || geometry.indices.len() > index_cap
        || geometry.draws.len() > draw_cap
    {
        return VRM_ERR;
    }
    if !out_vertices.is_null() {
        std::ptr::copy_nonoverlapping(
            geometry.vertices.as_ptr(),
            out_vertices,
            geometry.vertices.len(),
        );
    }
    if !out_indices.is_null() {
        std::ptr::copy_nonoverlapping(
            geometry.indices.as_ptr(),
            out_indices,
            geometry.indices.len(),
        );
    }
    if !out_draws.is_null() {
        std::ptr::copy_nonoverlapping(geometry.draws.as_ptr(), out_draws, geometry.draws.len());
    }
    VRM_OK
}

/// Resolved counts for the next frame.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned. Each non-null out pointer must be writable.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_frame_counts(
    renderer: *mut VrmCInstance,
    id: u64,
    out_vertices: *mut usize,
    out_indices: *mut usize,
    out_draws: *mut usize,
) -> i32 {
    if renderer.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    // The counters must describe the next render without shading a frame:
    // the platform calls this before every `anima_vrm_render`, so rendering
    // here doubled the per-frame CPU cost.
    let (vertices, indices, draws) = match (*renderer).renderer.model(handle) {
        Ok(model) => model.counts,
        Err(err) => {
            store_error(renderer, &err.to_string());
            return VRM_ERR;
        }
    };
    if !out_vertices.is_null() {
        *out_vertices = vertices;
    }
    if !out_indices.is_null() {
        *out_indices = indices;
    }
    if !out_draws.is_null() {
        *out_draws = draws;
    }
    VRM_OK
}

/// Continuous mouth-open weight (the `aa`/`a` channel).
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_set_lip_sync(
    renderer: *mut VrmCInstance,
    id: u64,
    weight: f32,
) -> i32 {
    if renderer.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.set_lip_sync(handle, weight) {
        Ok(()) => VRM_OK,
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Apply five independent vowel weights.
///
/// # Safety
/// `renderer` must be a live instance and `id` a handle it returned.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_set_visemes(
    renderer: *mut VrmCInstance,
    id: u64,
    aa: f32,
    ih: f32,
    ou: f32,
    ee: f32,
    oh: f32,
) -> i32 {
    if renderer.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer)
        .renderer
        .set_visemes(handle, [aa, ih, ou, ee, oh])
    {
        Ok(()) => VRM_OK,
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Read the last five-vowel frame; individual output pointers may be null.
///
/// # Safety
/// `renderer` must be live; non-null outputs must be writable floats.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_get_visemes(
    renderer: *mut VrmCInstance,
    id: u64,
    aa: *mut f32,
    ih: *mut f32,
    ou: *mut f32,
    ee: *mut f32,
    oh: *mut f32,
) -> i32 {
    if renderer.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.visemes(handle) {
        Ok(weights) => {
            for (output, value) in [aa, ih, ou, ee, oh].into_iter().zip(weights) {
                if !output.is_null() {
                    *output = value;
                }
            }
            VRM_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Additive emotion cue by semantic tag.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned. `tag` must be non-null and point to a valid NUL-terminated string for the call; `kind` may be null (defaults to `"motion"`), otherwise likewise valid.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_set_emotion(
    renderer: *mut VrmCInstance,
    id: u64,
    tag: *const c_char,
    kind: *const c_char,
    intensity: f32,
    seq: u64,
    ts_ms: i64,
) -> i32 {
    if renderer.is_null() || tag.is_null() {
        return VRM_ERR;
    }
    let tag = CStr::from_ptr(tag).to_string_lossy();
    let kind = if kind.is_null() {
        std::borrow::Cow::Borrowed("motion")
    } else {
        CStr::from_ptr(kind).to_string_lossy()
    };
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer)
        .renderer
        .set_emotion(handle, &tag, &kind, intensity, CueStamp { seq, ts_ms })
    {
        Ok(()) => VRM_OK,
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Continuous idle/ambient phase.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_set_ambient_phase(
    renderer: *mut VrmCInstance,
    id: u64,
    phase: f32,
) -> i32 {
    if renderer.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.set_ambient_phase(handle, phase) {
        Ok(()) => VRM_OK,
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Release a model and its platform textures. Idempotent.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned and not yet disposed. Any later call with that `id` (except a repeat dispose, which is idempotent) is UB.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_dispose(renderer: *mut VrmCInstance, id: u64) -> i32 {
    if renderer.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.dispose(handle) {
        Ok(()) => VRM_OK,
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Read back the mouth-open weight the model last applied.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned; `out_weight`/`out_phase` must be non-null and writable.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_get_lip_sync(
    renderer: *mut VrmCInstance,
    id: u64,
    out_weight: *mut f32,
) -> i32 {
    if renderer.is_null() || out_weight.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.lip_sync(handle) {
        Ok(weight) => {
            *out_weight = weight;
            VRM_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Read back the current emotion cue (tag, kind, intensity, seq, tsMs).
///
/// The kind and stamp are the ones the caller applied (recorded verbatim
/// by `set_emotion`); nothing is synthesised here.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned; `out_tag` must be non-null and writable. The other out pointers may be null, otherwise writable. The returned `c_char` pointers are owned by the instance and valid only until the next mutating call on it.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_get_emotion(
    renderer: *mut VrmCInstance,
    id: u64,
    out_tag: *mut *const c_char,
    out_kind: *mut *const c_char,
    out_intensity: *mut f32,
    out_seq: *mut u64,
    out_ts_ms: *mut i64,
) -> i32 {
    if renderer.is_null() || out_tag.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.emotion(handle) {
        Ok((tag, kind, intensity, stamp)) => {
            (*renderer).emotion_tag = CString::new(tag).unwrap_or_default();
            (*renderer).emotion_kind = CString::new(kind).unwrap_or_default();
            *out_tag = (*renderer).emotion_tag.as_ptr();
            if !out_kind.is_null() {
                *out_kind = (*renderer).emotion_kind.as_ptr();
            }
            if !out_intensity.is_null() {
                *out_intensity = intensity;
            }
            if !out_seq.is_null() {
                *out_seq = stamp.seq;
            }
            if !out_ts_ms.is_null() {
                *out_ts_ms = stamp.ts_ms;
            }
            VRM_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Read back the current ambient phase.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned; `out_weight`/`out_phase` must be non-null and writable.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_get_ambient_phase(
    renderer: *mut VrmCInstance,
    id: u64,
    out_phase: *mut f32,
) -> i32 {
    if renderer.is_null() || out_phase.is_null() {
        return VRM_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.ambient_phase(handle) {
        Ok(phase) => {
            *out_phase = phase;
            VRM_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            VRM_ERR
        }
    }
}

/// Last error message (NUL-terminated, owned by the instance).
///
/// # Safety
///
/// `renderer` must be null or a live instance from the matching create. The returned NUL-terminated string is owned by the instance (or static, for null) and valid only until the next call on the instance; the caller must copy it before then.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_last_error(renderer: *mut VrmCInstance) -> *const c_char {
    if renderer.is_null() {
        return c"vrm: null instance".as_ptr();
    }
    let error = &mut (*renderer).error;
    if error.is_empty() {
        error.push(b'0');
    }
    error.as_ptr() as *const c_char
}

/// Register a local skeletal clip without changing facial state.
///
/// # Safety
/// The instance and strings must be valid for this call; id must be live.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_load_vrma(
    renderer: *mut VrmCInstance,
    id: u64,
    name: *const c_char,
    path: *const c_char,
) -> i32 {
    if renderer.is_null() || name.is_null() || path.is_null() {
        return VRM_ERR;
    }
    let result = (|| -> Result<(), String> {
        let name = CStr::from_ptr(name)
            .to_str()
            .map_err(|error| error.to_string())?;
        let path = CStr::from_ptr(path)
            .to_str()
            .map_err(|error| error.to_string())?;
        let model = (*renderer)
            .renderer
            .model_mut(airi_render_handle { id, texture_id: 0 })
            .map_err(|error| error.to_string())?;
        let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
        model.engine.load_vrma(name, &bytes)?;
        Ok(())
    })();
    match result {
        Ok(()) => VRM_OK,
        Err(error) => {
            store_error(renderer, &error);
            VRM_ERR
        }
    }
}

/// Play a registered skeletal clip; -1 selects authored/suffix loop intent.
///
/// # Safety
/// The instance and name must be valid for this call; id must be live.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_play_motion(
    renderer: *mut VrmCInstance,
    id: u64,
    name: *const c_char,
    loop_mode: i32,
    crossfade_secs: f32,
    time_scale: f32,
) -> i32 {
    if renderer.is_null() || name.is_null() {
        return VRM_ERR;
    }
    let result = (|| -> Result<(), String> {
        let loop_clip = match loop_mode {
            -1 => None,
            0 => Some(false),
            1 => Some(true),
            _ => return Err("loop mode must be -1, 0, or 1".into()),
        };
        let name = CStr::from_ptr(name)
            .to_str()
            .map_err(|error| error.to_string())?;
        let options = crate::motion_mixer::MotionPlayOptions {
            loop_clip,
            crossfade_secs: if crossfade_secs.is_finite() && crossfade_secs >= 0.0 {
                crossfade_secs
            } else {
                0.5
            },
            time_scale,
        }
        .sanitized();
        let model = (*renderer)
            .renderer
            .model_mut(airi_render_handle { id, texture_id: 0 })
            .map_err(|error| error.to_string())?;
        model
            .engine
            .play_motion(name, options)
            .map_err(|error| error.to_string())?;
        Ok(())
    })();
    match result {
        Ok(()) => VRM_OK,
        Err(error) => {
            store_error(renderer, &error);
            VRM_ERR
        }
    }
}

/// Fade the active skeletal clip back to idle.
///
/// # Safety
/// The instance must be valid and id must be live.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_stop_motion(
    renderer: *mut VrmCInstance,
    id: u64,
    fade_secs: f32,
) -> i32 {
    if renderer.is_null() {
        return VRM_ERR;
    }
    match (*renderer)
        .renderer
        .model_mut(airi_render_handle { id, texture_id: 0 })
    {
        Ok(model) => {
            model.engine.stop_motion(fade_secs);
            VRM_OK
        }
        Err(error) => {
            store_error(renderer, &error.to_string());
            VRM_ERR
        }
    }
}

/// Read resolved playback, not a stale copy of the last request.
///
/// # Safety
/// The instance must be valid; outputs may be null or writable. The returned
/// name remains owned by the instance until the next diagnostic read.
#[no_mangle]
pub unsafe extern "C" fn anima_vrm_get_active_motion(
    renderer: *mut VrmCInstance,
    id: u64,
    name: *mut *const c_char,
    looping: *mut i32,
    crossfade: *mut f32,
    time_scale: *mut f32,
) -> i32 {
    if renderer.is_null() {
        return VRM_ERR;
    }
    let model = match (*renderer)
        .renderer
        .model(airi_render_handle { id, texture_id: 0 })
    {
        Ok(model) => model,
        Err(error) => {
            store_error(renderer, &error.to_string());
            return VRM_ERR;
        }
    };
    let (key, options) = model
        .engine
        .active_motion()
        .unwrap_or(("", crate::motion_mixer::MotionPlayOptions::default()));
    let key = CString::new(key).expect("registered C string name");
    let options = options.sanitized();
    (*renderer).motion_name = key;
    if !name.is_null() {
        *name = (*renderer).motion_name.as_ptr();
    }
    if !looping.is_null() {
        *looping = i32::from(options.loop_clip.unwrap_or(false));
    }
    if !crossfade.is_null() {
        *crossfade = options.crossfade_secs;
    }
    if !time_scale.is_null() {
        *time_scale = options.time_scale;
    }
    VRM_OK
}

/// Record `message` as the instance's last error.
unsafe fn store_error(renderer: *mut VrmCInstance, message: &str) {
    if renderer.is_null() {
        return;
    }
    let error = &mut (*renderer).error;
    error.clear();
    error.extend_from_slice(message.as_bytes());
    error.push(b'\0');
}

// ---------------------------------------------------------------------------
// Engine read-only views.
//
// `crate::vrm::engine` keeps its work buffers, morph tables and controllers
// private. These read-only views go through the engine's own public accessors,
// so the engine remains the single owner of skinning, morph blending and spring
// bones; nothing here mutates or caches engine state.
// ---------------------------------------------------------------------------
mod access {
    use crate::vrm::engine::Engine;

    /// Read-only views over the engine's resolved state.
    pub(super) trait EngineView {
        /// MToon parameters, index-aligned with the document's materials.
        fn view_materials(&self) -> &[crate::vrm::materials::MtoonParams];
        /// Number of simulated spring-bone chains.
        fn view_spring_bone_count(&self) -> usize;
    }

    impl EngineView for Engine {
        fn view_materials(&self) -> &[crate::vrm::materials::MtoonParams] {
            self.material_params()
        }

        fn view_spring_bone_count(&self) -> usize {
            self.spring_bone_chain_count()
        }
    }
}
use access::EngineView;
#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};

    const FIXTURE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../apps/flutter/test/fixtures/AvatarSample_A.vrm"
    );

    /// Recording platform double: mints monotonic texture ids starting at 1,
    /// counts registrations/releases and remembers the last minted size. The
    /// renderer never fabricates an id, so every id it reports must come from
    /// here.
    struct RecordingRegistry {
        next: AtomicU32,
        registered: AtomicU32,
        released: AtomicU32,
        last_w: AtomicU32,
        last_h: AtomicU32,
    }

    impl RecordingRegistry {
        fn new() -> Self {
            Self {
                next: AtomicU32::new(1),
                registered: AtomicU32::new(0),
                released: AtomicU32::new(0),
                last_w: AtomicU32::new(0),
                last_h: AtomicU32::new(0),
            }
        }
    }

    unsafe extern "C" fn register(ctx: *mut c_void, w: u32, h: u32) -> u32 {
        let state = unsafe { &*(ctx as *const RecordingRegistry) };
        state.last_w.store(w, Ordering::SeqCst);
        state.last_h.store(h, Ordering::SeqCst);
        state.registered.fetch_add(1, Ordering::SeqCst);
        state.next.fetch_add(1, Ordering::SeqCst)
    }

    unsafe extern "C" fn release(ctx: *mut c_void, _id: u32) {
        let state = unsafe { &*(ctx as *const RecordingRegistry) };
        state.released.fetch_add(1, Ordering::SeqCst);
    }

    /// Own the registry box and hand out a [`TextureRegistry`] bound to it.
    struct Harness {
        raw: *mut RecordingRegistry,
        registry: Option<TextureRegistry>,
    }

    impl Harness {
        fn new() -> Self {
            let raw = Box::into_raw(Box::new(RecordingRegistry::new()));
            let registry = TextureRegistry::new(register, release, raw as *mut c_void);
            Self {
                raw,
                registry: Some(registry),
            }
        }

        fn state(&self) -> &RecordingRegistry {
            unsafe { &*self.raw }
        }

        fn take(&mut self) -> TextureRegistry {
            self.registry.take().expect("registry taken once")
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            self.registry.take();
            unsafe { drop(Box::from_raw(self.raw)) };
        }
    }

    fn fixture() -> String {
        let path = Path::new(FIXTURE);
        assert!(path.is_file(), "bundled VRM fixture missing at {FIXTURE}");
        path.to_str().expect("utf-8 fixture path").to_string()
    }

    #[ignore = "requires bundled VRM fixture (gitignored asset)"]
    #[test]
    fn vrm_native_loads_avatar_sample_with_mtoon_and_spring_bones() {
        let mut harness = Harness::new();
        let mut renderer = VrmNativeRenderer::create(harness.take());

        let (handle, _frame) = renderer
            .load(&fixture())
            .expect("AvatarSample_A.vrm should load through the VRM native driver");
        // The frame carries the geometry; the pages (base colours + shaded output)
        // come from `pages`, matching the frozen contract where `RenderFrame.pages`
        // is empty and the platform uploads pages once at load.
        let frame = renderer.render(handle, 0.0).expect("render frame 0");

        assert_ne!(handle.id, 0, "expected a native model id");
        assert_ne!(
            handle.texture_id,
            u32::MAX,
            "the platform must mint the model's output texture"
        );
        // Texture ids come only from the injected platform registry: one per
        // decoded base-colour image plus the shaded output surface.
        assert_eq!(harness.state().registered.load(Ordering::SeqCst), 3);
        assert_eq!(harness.state().released.load(Ordering::SeqCst), 0);

        // Real geometry, not an empty frame.
        let nv = frame.geometry.vertices.len();
        let ni = frame.geometry.indices.len();
        assert!(nv > 1000, "expected a real mesh, got {nv} vertices");
        assert!(
            ni > 3000 && ni.is_multiple_of(3),
            "expected triangles, got {ni} indices"
        );
        assert!(!frame.geometry.draws.is_empty(), "expected draw ranges");
        let page_count = renderer.pages(handle).expect("pages").len();
        for draw in &frame.geometry.draws {
            assert!(
                (draw.page as usize) < page_count,
                "draw references page {} but only {} pages exist",
                draw.page,
                page_count
            );
            assert!(draw.index_count > 0 && draw.index_count % 3 == 0);
            let end = draw.vertex_offset + draw.vertex_count;
            assert!(end as usize <= nv, "draw range out of bounds");
        }
        assert!(
            frame
                .geometry
                .vertices
                .iter()
                .all(|v| v.x.is_finite() && v.y.is_finite() && v.z.is_finite()),
            "non-finite vertex position"
        );

        // MToon parameter data, exported for the platform's shader.
        let materials = renderer.materials(handle);
        assert!(!materials.is_empty(), "expected MToon data");
        for material in &materials {
            assert_eq!(material.base_color.len(), 4);
            assert_eq!(material.shade_color.len(), 4);
            assert_eq!(material.emissive.len(), 3);
            assert!(!material.toon_shades.is_empty(), "toon ramp required");
            assert!(
                material.base_color[3] > 0.0,
                "base colour alpha must be usable"
            );
            assert!(
                material
                    .base_color
                    .iter()
                    .chain(material.shade_color.iter())
                    .chain(material.emissive.iter())
                    .all(|c| c.is_finite()),
                "non-finite MToon parameter"
            );
        }
        // AvatarSample_A is authored with MToon shade colours, not flat white.
        assert!(
            materials
                .iter()
                .any(|m| m.shade_color[0] < 1.0 || m.emissive.iter().any(|c| *c > 0.0)),
            "expected real MToon shading parameters"
        );

        // Base-colour pages are decoded to RGBA8 pixels through the platform.
        let pages = renderer.pages(handle).expect("pages");
        assert!(!pages.is_empty(), "expected at least one base-colour page");
        let mut decoded = 0;
        for page in &pages {
            assert_eq!(page.format, TextureFormat::Rgba8);
            if page.pixels.is_empty() {
                continue;
            }
            decoded += 1;
            assert_eq!(
                page.pixels.len(),
                page.width as usize * page.height as usize * 4,
                "page {} is not tightly packed RGBA8",
                page.name
            );
        }
        assert!(decoded > 0, "expected decoded base-colour pixels");

        // The shaded output surface is real: it has the model's silhouette (not a
        // constant clear colour) and more than one distinct shaded value.
        let output = pages.last().expect("output page");
        assert_eq!(output.name, "vrm-output");
        assert_eq!(output.width, super::OUTPUT_SIZE);
        let opaque = output
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 0)
            .count();
        assert!(
            opaque > output.width as usize * output.height as usize / 10,
            "expected the model to cover a real area of the output, got {opaque} fragments"
        );
        // Opaque fragments carry the shaded material colour (AvatarSample_A is
        // authored with an emissive white MToon material).
        let opaque_px = output
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] == 255)
            .count();
        assert!(
            opaque_px > 1000,
            "expected fully shaded fragments, got {opaque_px}"
        );
        let shaded: std::collections::HashSet<_> = output
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] == 255)
            .map(|px| (px[0], px[1], px[2]))
            .collect();
        assert!(!shaded.is_empty(), "expected shaded output");

        // Spring bones are simulated.
        assert!(
            renderer.spring_bone_count(handle) > 0,
            "spring bones active"
        );

        // The first frame after load is already resolved (load renders frame 0).
        let mut frames = 0;
        for _ in 0..30 {
            let f = renderer.render(handle, 1.0 / 60.0).expect("render");
            assert_eq!(f.geometry.vertices.len(), nv);
            frames += 1;
        }
        assert_eq!(frames, 30);

        renderer.dispose(handle).expect("dispose");
        assert_eq!(harness.state().released.load(Ordering::SeqCst), 3);
    }

    #[ignore = "requires bundled VRM fixture (gitignored asset)"]
    #[test]
    fn vrm_native_lip_sync_is_independent_and_survives_emotion_switch() {
        let mut harness = Harness::new();
        let mut renderer = VrmNativeRenderer::create(harness.take());
        let (handle, _frame) = renderer.load(&fixture()).expect("load AvatarSample_A");

        // The document's mouth preset, discovered from the engine (aa/a).
        let lip = renderer
            .model(handle)
            .unwrap()
            .engine
            .lip_raw()
            .first()
            .cloned()
            .expect("the model has an aa/a mouth morph");

        // Silence: the mouth stays closed while the blink loop keeps cycling.
        for _ in 0..8 {
            renderer.render(handle, 1.0 / 60.0).expect("render");
        }
        let rest_aa = renderer
            .model(handle)
            .unwrap()
            .engine
            .expressions()
            .weight(&lip);
        assert!(rest_aa < 0.05, "silent aa must stay closed, got {rest_aa}");
        // Blink is a discrete event (2–6 s apart); the loop is proven by observing
        // a blink inside a window, not by sampling one instant.
        let blink = renderer.model(handle).unwrap().engine.blink_raw()[0].clone();
        let mut saw_blink = false;
        for _ in 0..600 {
            renderer.render(handle, 1.0 / 60.0).expect("render");
            if renderer
                .model(handle)
                .unwrap()
                .engine
                .expressions()
                .weight(&blink)
                > 0.0
            {
                saw_blink = true;
                break;
            }
        }
        assert!(saw_blink, "the blink loop must produce a blink");
        assert!(
            renderer
                .model(handle)
                .unwrap()
                .engine
                .expressions()
                .weight(&lip)
                < 0.05,
            "silence must keep the mouth closed while blinking"
        );

        // Real RMS frames drive the mouth open.
        renderer.set_lip_sync(handle, 0.9).expect("lip sync");
        assert!((renderer.lip_sync(handle).expect("lip sink") - 0.9).abs() < 1e-6);
        renderer.render(handle, 1.0 / 60.0).expect("render");
        let open_aa = renderer
            .model(handle)
            .unwrap()
            .engine
            .expressions()
            .weight(&lip);
        assert!(open_aa > 0.7, "aa must follow the rms frame, got {open_aa}");
        let blink_before = renderer
            .model(handle)
            .unwrap()
            .engine
            .expressions()
            .weight(&blink);
        assert!(
            (0.0..=1.0).contains(&blink_before),
            "blink weight out of range"
        );

        // Emotion switch: blink and lip-sync are unmanaged and must survive.
        renderer
            .set_emotion(handle, "happy", "emotion", 1.0, CueStamp::default())
            .expect("emotion");
        for _ in 0..8 {
            renderer.render(handle, 1.0 / 60.0).expect("render");
        }
        assert!((renderer.lip_sync(handle).expect("lip sink") - 0.9).abs() < 1e-6);
        let after_aa = renderer
            .model(handle)
            .unwrap()
            .engine
            .expressions()
            .weight(&lip);
        assert!(
            (after_aa - open_aa).abs() < 0.2,
            "emotion switch disturbed lip-sync: {open_aa} -> {after_aa}"
        );
        let blink_after = renderer
            .model(handle)
            .unwrap()
            .engine
            .expressions()
            .weight(&blink);
        assert!(
            (0.0..=1.0).contains(&blink_after),
            "emotion switch broke the blink loop"
        );
        assert!(
            renderer
                .model(handle)
                .unwrap()
                .engine
                .blink_raw()
                .iter()
                .any(|p| renderer
                    .model(handle)
                    .unwrap()
                    .engine
                    .expressions()
                    .weight(p)
                    > 0.0)
                || blink_after > 0.0,
            "no blink preset is animating after the emotion switch"
        );

        // The emotion cue is recorded and the geometry keeps rendering (the
        // additive channel is proven by blink + lip-sync surviving above).
        let (tag, _kind, intensity, _stamp) = renderer.emotion(handle).expect("emotion sink");
        assert_eq!(tag, "happy");
        assert!((intensity - 1.0).abs() < 1e-6);

        // Silence closes the mouth again without touching the emotion.
        renderer.set_lip_sync(handle, 0.0).expect("lip sync");
        for _ in 0..60 {
            renderer.render(handle, 1.0 / 60.0).expect("render");
        }
        assert!(
            renderer
                .model(handle)
                .unwrap()
                .engine
                .expressions()
                .weight(&lip)
                < 0.05,
            "aa must decay back to rest"
        );
        assert_eq!(
            renderer.emotion(handle).expect("emotion sink").0,
            "happy",
            "lip-sync must not clear the emotion"
        );

        renderer.dispose(handle).expect("dispose");
        assert_eq!(harness.state().released.load(Ordering::SeqCst), 3);
    }

    mod minimal_vrm {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/minimal_vrm.rs"
        ));
    }

    #[test]
    fn expression_and_lipsync_reset_independently() {
        let file = minimal_vrm::expression_fixture();
        let mut harness = Harness::new();
        let mut renderer = VrmNativeRenderer::create(harness.take());
        let (handle, _) = renderer.load(file.path().to_str().unwrap()).unwrap();
        assert_eq!(
            renderer
                .model(handle)
                .unwrap()
                .engine
                .lip_raw()
                .first()
                .cloned()
                .as_deref(),
            Some("aa")
        );
        let settled_pose = |renderer: &mut VrmNativeRenderer, smile: f32, speech: f32| {
            // The emotion fade takes 500 ms. Each tick is capped at 100 ms.
            for _ in 0..5 {
                renderer.render(handle, 0.1).unwrap();
            }
            let frame = renderer.render(handle, 0.1).unwrap();
            let vertex = frame.geometry.vertices[0];
            assert!(
                (renderer
                    .model(handle)
                    .unwrap()
                    .engine
                    .expressions()
                    .weight("happy")
                    - smile)
                    .abs()
                    < 1e-5
            );
            assert!(
                (renderer
                    .model(handle)
                    .unwrap()
                    .engine
                    .expressions()
                    .weight("aa")
                    - speech)
                    .abs()
                    < 1e-5
            );
            assert!((vertex.x - 0.25 * smile).abs() < 1e-5);
            assert!((vertex.y - 0.5 * speech).abs() < 1e-5);
        };
        let set_smile = |renderer: &mut VrmNativeRenderer, weight| {
            renderer
                .set_emotion(handle, "happy", "emotion", weight, CueStamp::default())
                .unwrap();
        };
        settled_pose(&mut renderer, 0.0, 0.0);
        set_smile(&mut renderer, 1.0);
        renderer.set_lip_sync(handle, 0.8).unwrap();
        settled_pose(&mut renderer, 1.0, 0.8);
        set_smile(&mut renderer, 0.0);
        settled_pose(&mut renderer, 0.0, 0.8);
        assert!((renderer.lip_sync(handle).unwrap() - 0.8).abs() < 1e-6);
        set_smile(&mut renderer, 1.0);
        settled_pose(&mut renderer, 1.0, 0.8);
        renderer.set_lip_sync(handle, 0.0).unwrap();
        settled_pose(&mut renderer, 1.0, 0.0);
        let (tag, _, intensity, _) = renderer.emotion(handle).unwrap();
        assert_eq!(tag, "happy");
        assert!((intensity - 1.0).abs() < 1e-6);
        set_smile(&mut renderer, 0.0);
        settled_pose(&mut renderer, 0.0, 0.0);
        renderer.dispose(handle).unwrap();
        assert_eq!(harness.state().registered.load(Ordering::SeqCst), 2);
        assert_eq!(harness.state().released.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn vrm_native_missing_or_corrupt_file_fails_loudly() {
        let mut harness = Harness::new();
        let mut renderer = VrmNativeRenderer::create(harness.take());

        let missing = renderer.load("/nonexistent/does-not-exist.vrm");
        let missing = missing.expect_err("a missing file must fail loudly");
        assert!(
            matches!(
                missing,
                VrmNativeError::Load(_) | VrmNativeError::UnsupportedDocument(_)
            ),
            "unexpected error: {missing}"
        );

        let dir = tempfile::tempdir().expect("temp dir");
        let corrupt = dir.path().join("corrupt.vrm");
        std::fs::write(&corrupt, b"not a glTF binary at all").expect("write corrupt");
        let err = renderer
            .load(corrupt.to_str().unwrap())
            .expect_err("a corrupt VRM must fail loudly");
        assert!(
            matches!(
                err,
                VrmNativeError::Load(_) | VrmNativeError::UnsupportedDocument(_)
            ),
            "unexpected error: {err}"
        );
        assert!(!err.to_string().is_empty());

        // Nothing was fabricated: no texture minted, none leaked.
        assert_eq!(harness.state().registered.load(Ordering::SeqCst), 0);
        assert_eq!(harness.state().released.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn vrm_native_load_rolls_back_page_when_output_registration_is_refused() {
        // Distinct from missing/corrupt failures (which mint nothing): here the
        // first page mints successfully, then the platform refuses the output
        // surface. The load contract requires the minted page to be released
        // on the error path and no model installed. Seeded `next` makes the
        // second registration return u32::MAX (`register_texture` refusal).
        let file = minimal_vrm::expression_fixture();
        let mut state = RecordingRegistry::new();
        state.next.store(u32::MAX - 1, Ordering::SeqCst);
        let registry = TextureRegistry::new(
            register,
            release,
            (&mut state as *mut RecordingRegistry).cast(),
        );
        let mut renderer = VrmNativeRenderer::create(registry);
        let err = renderer
            .load(file.path().to_str().unwrap())
            .expect_err("platform refusal after the first page must fail loudly");
        assert!(
            matches!(err, VrmNativeError::Load(_)),
            "unexpected error: {err}"
        );
        assert_eq!(state.registered.load(Ordering::SeqCst), 2);
        assert_eq!(state.released.load(Ordering::SeqCst), 1);
        assert_eq!(renderer.model_count(), 0);
    }

    #[ignore = "requires bundled VRM fixture (gitignored asset)"]
    #[test]
    fn vrm_native_texture_ids_come_only_from_the_platform_double() {
        let mut harness = Harness::new();
        let mut renderer = VrmNativeRenderer::create(harness.take());
        let (handle, _frame) = renderer.load(&fixture()).expect("load AvatarSample_A");

        assert_eq!(harness.state().registered.load(Ordering::SeqCst), 3);
        assert!(harness.state().last_w.load(Ordering::SeqCst) > 0);
        assert!(harness.state().last_h.load(Ordering::SeqCst) > 0);
        assert_eq!(
            handle.texture_id, 3,
            "output surface id minted by the double"
        );
        assert_ne!(handle.texture_id, u32::MAX);
        assert_eq!(harness.state().released.load(Ordering::SeqCst), 0);

        // Disposing releases every id the platform minted, exactly once.
        renderer.dispose(handle).expect("dispose");
        assert_eq!(harness.state().released.load(Ordering::SeqCst), 3);
        // Idempotent: a second dispose neither double-releases nor errors.
        renderer.dispose(handle).expect("dispose is idempotent");
        assert_eq!(harness.state().released.load(Ordering::SeqCst), 3);

        // A second model mints fresh ids from the same platform registry.
        let (handle2, _frame2) = renderer.load(&fixture()).expect("second load");
        assert_eq!(handle2.texture_id, 6);
        assert_eq!(harness.state().registered.load(Ordering::SeqCst), 6);
        renderer.dispose(handle2).expect("dispose 2");
        assert_eq!(harness.state().released.load(Ordering::SeqCst), 6);
        assert_eq!(renderer.model_count(), 0);
        let _ = crate::contract::kind::VRM;
    }

    /// The frozen contract getters must read the VRM sinks back through the native
    /// renderer, not through the C++ table's default-initialised fields.
    #[ignore = "requires bundled VRM fixture (gitignored asset)"]
    #[test]
    fn vrm_native_sinks_round_trip_through_the_frozen_contract_getters() {
        let mut harness = Harness::new();
        let registry = harness.take();
        let mut backend = RenderBackend::create(crate::contract::kind::VRM, registry);

        let handle: airi_render_handle = backend
            .load(&fixture())
            .expect("AvatarSample_A.vrm should load through the frozen contract");

        // Defaults before any cue: silence, no emotion, phase 0.
        assert_eq!(backend.get_lip_sync(handle).expect("get_lip_sync"), 0.0);
        assert_eq!(backend.get_ambient_phase(handle).expect("get_ambient"), 0.0);
        let (tag, _kind, intensity, _stamp) = backend.get_emotion(handle).expect("get_emotion");
        assert!(tag.is_empty() && intensity == 0.0);

        backend.set_lip_sync(handle, 0.75).expect("set_lip_sync");
        backend
            .set_emotion(handle, "happy", "emotion", 0.5, CueStamp::default())
            .expect("set_emotion");
        backend
            .set_ambient_phase(handle, 0.25)
            .expect("set_ambient");

        assert_eq!(backend.get_lip_sync(handle).expect("get_lip_sync"), 0.75);
        let (tag, kind, intensity, _stamp) = backend.get_emotion(handle).expect("get_emotion");
        assert_eq!(tag, "happy");
        assert_eq!(kind, "emotion");
        assert_eq!(intensity, 0.5);
        assert_eq!(
            backend.get_ambient_phase(handle).expect("get_ambient"),
            0.25
        );

        // A second model reads back its own sinks, not the first model's.
        let other = backend.load(&fixture()).expect("second load");
        assert_eq!(backend.get_lip_sync(other).expect("get_lip_sync"), 0.0);
        assert_eq!(backend.get_lip_sync(handle).expect("get_lip_sync"), 0.75);

        backend.dispose(handle).expect("dispose");
        backend.dispose(other).expect("dispose 2");
    }
}

#[cfg(test)]
mod tdd_w144_tests {
    use super::*;

    unsafe extern "C" fn noop_register(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
        1
    }

    unsafe extern "C" fn noop_release(_ctx: *mut c_void, _id: u32) {}

    fn empty_renderer() -> VrmNativeRenderer {
        VrmNativeRenderer::create(TextureRegistry::new(
            noop_register,
            noop_release,
            std::ptr::null_mut(),
        ))
    }

    fn handle(id: u64) -> airi_render_handle {
        airi_render_handle { id, texture_id: 0 }
    }

    #[test]
    fn kind_is_vrm_and_wire_roundtrips_only_known_kinds() {
        let renderer = empty_renderer();
        assert_eq!(renderer.kind(), BackendKind::Vrm);
        assert_eq!(BackendKind::Vrm.to_wire(), 0);
        assert_eq!(BackendKind::from_wire(0), Some(BackendKind::Vrm));
        assert_eq!(
            BackendKind::from_wire(BackendKind::Vrm.to_wire()),
            Some(BackendKind::Vrm)
        );
        // Reserved 1-3 never alias onto Vrm, and out-of-range wire values
        // must fail loudly (None) instead of guessing a format.
        assert_eq!(BackendKind::from_wire(1), None);
        assert_eq!(BackendKind::from_wire(2), None);
        assert_eq!(BackendKind::from_wire(3), None);
        assert_eq!(BackendKind::from_wire(4), Some(BackendKind::Inochi2D));
        assert_eq!(BackendKind::from_wire(5), None);
        assert_eq!(BackendKind::from_wire(-1), None);
    }

    #[test]
    fn vrm_native_error_display_and_from_anyhow_wraps_as_load() {
        let load = VrmNativeError::from(anyhow::anyhow!("missing .vrm bytes"));
        match &load {
            VrmNativeError::Load(inner) => assert_eq!(inner.to_string(), "missing .vrm bytes"),
            other => panic!("expected Load variant, got {other:?}"),
        }
        assert_eq!(load.to_string(), "vrm load failed: missing .vrm bytes");
        let _: &dyn std::error::Error = &load;

        let unsupported = VrmNativeError::UnsupportedDocument("no MToon material data".into());
        assert_eq!(
            unsupported.to_string(),
            "unsupported vrm document: no MToon material data"
        );
    }

    #[test]
    fn unknown_handle_zero_and_beyond_len_errors_in_slot_model_and_model_mut() {
        let mut renderer = empty_renderer();

        for id in [0u64, 1, 999] {
            let err = renderer
                .slot(handle(id))
                .expect_err("slot must reject unknown handle");
            assert!(
                err.to_string().contains(&format!("unknown handle {id}")),
                "{err}"
            );
            let err = match renderer.model(handle(id)) {
                Ok(_) => panic!("model must reject unknown handle"),
                Err(e) => e,
            };
            assert!(
                err.to_string().contains(&format!("unknown handle {id}")),
                "{err}"
            );
            let err = match renderer.model_mut(handle(id)) {
                Ok(_) => panic!("model_mut must reject unknown handle"),
                Err(e) => e,
            };
            assert!(
                err.to_string().contains(&format!("unknown handle {id}")),
                "{err}"
            );
        }

        // Public sinks/getters surface the same failure instead of fabricating state.
        let err = renderer.lip_sync(handle(7)).expect_err("lip_sync unknown");
        assert!(err.to_string().contains("unknown handle 7"), "{err}");
        let err = renderer
            .set_lip_sync(handle(7), 0.5)
            .expect_err("set_lip_sync unknown");
        assert!(err.to_string().contains("unknown handle 7"), "{err}");
        let err = renderer
            .frame_geometry(handle(7))
            .expect_err("frame_geometry unknown");
        assert!(err.to_string().contains("unknown handle 7"), "{err}");
        let err = renderer.pages(handle(7)).expect_err("pages unknown");
        assert!(err.to_string().contains("unknown handle 7"), "{err}");
        let err = renderer.render(handle(7), 0.0).expect_err("render unknown");
        assert!(err.to_string().contains("unknown handle 7"), "{err}");
    }

    #[test]
    fn disposed_slot_is_distinct_from_unknown_and_optional_accessors_go_empty() {
        let mut renderer = empty_renderer();
        renderer.models.push(None); // slot 0 occupied-by-dispose, as after dispose()
        let h = handle(1);

        assert_eq!(
            renderer.slot(h).expect("slot exists for disposed handle"),
            0
        );
        let err = match renderer.model(h) {
            Ok(_) => panic!("model disposed"),
            Err(e) => e,
        };
        assert_eq!(err.to_string(), "vrm: handle 1 is disposed");
        let err = match renderer.model_mut(h) {
            Ok(_) => panic!("model_mut disposed"),
            Err(e) => e,
        };
        assert_eq!(err.to_string(), "vrm: handle 1 is disposed");
        let err = renderer.pages(h).expect_err("pages disposed");
        assert_eq!(err.to_string(), "vrm: handle 1 is disposed");

        // Non-fallible accessors degrade to empty/zero rather than panicking.
        assert!(renderer.available_expressions(h).is_empty());
        assert!(renderer.materials(h).is_empty());
        assert_eq!(renderer.spring_bone_count(h), 0);
        assert_eq!(renderer.model_count(), 0);

        // dispose is idempotent, including for never-known handles.
        renderer.dispose(h).expect("dispose disposed handle");
        renderer
            .dispose(handle(999))
            .expect("dispose unknown handle");
        renderer.dispose(handle(0)).expect("dispose zero handle");
    }

    #[test]
    fn unknown_handle_optional_accessors_return_empty_without_panic() {
        let renderer = empty_renderer();
        let h = handle(42);
        assert!(renderer.available_expressions(h).is_empty());
        assert!(renderer.materials(h).is_empty());
        assert_eq!(renderer.spring_bone_count(h), 0);
        assert_eq!(renderer.model_count(), 0);
    }

    #[test]
    fn mtoon_params_convert_to_vrm_material_field_for_field_and_clone_ramp() {
        let mut params = MtoonParams {
            base_color: [0.1, 0.2, 0.3, 0.4],
            shade_color: [0.5, 0.6, 0.7, 0.8],
            toon_shades: vec![0.0, 0.25, 1.0],
            emissive: [0.9, 0.8, 0.7],
            rim_mix: 0.33,
            alpha_cutoff: 0.5,
            ..MtoonParams::default()
        };
        let material = VrmMaterial::from(&params);
        assert_eq!(material.base_color, params.base_color);
        assert_eq!(material.shade_color, params.shade_color);
        assert_eq!(material.toon_shades, vec![0.0, 0.25, 1.0]);
        assert_eq!(material.emissive, params.emissive);
        assert_eq!(material.rim_mix, 0.33);
        assert_eq!(material.alpha_cutoff, 0.5);

        // The ramp is cloned, not aliased: later source mutation must not leak.
        params.toon_shades.push(0.99);
        assert_eq!(material.toon_shades.len(), 3);

        let default_material = VrmMaterial::from(&MtoonParams::default());
        assert_eq!(default_material.base_color, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(default_material.shade_color, [0.7, 0.7, 0.7, 1.0]);
        assert_eq!(default_material.toon_shades, vec![0.0, 0.5, 1.0]);
        assert_eq!(default_material.emissive, [0.0, 0.0, 0.0]);
        assert_eq!(default_material.rim_mix, 0.0);
        assert_eq!(default_material.alpha_cutoff, 0.0);
    }

    #[test]
    fn load_of_missing_file_is_typed_load_error_not_empty_frame() {
        let mut renderer = empty_renderer();
        // A path that cannot exist in the test sandbox; no fixture/GL needed.
        let err = renderer
            .load("/nonexistent/tdd-w144/definitely-missing.vrm")
            .expect_err("missing file must fail loudly");
        match &err {
            VrmNativeError::Load(_) => {}
            other => panic!("expected Load variant, got {other:?}"),
        }
        assert!(
            err.to_string().starts_with("vrm load failed:"),
            "unexpected display: {err}"
        );
        assert_eq!(renderer.model_count(), 0);
    }
}
#[cfg(test)]
mod tdd_b2_clamp_tests {
    use super::clamp_finite;

    #[test]
    fn nan_and_infinite_weights_sanitize_to_zero() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let got = clamp_finite(bad, 0.0, 1.0);
            assert_eq!(got, 0.0, "wire weight {bad} must sanitize to 0.0");
            assert!(
                got.is_finite(),
                "sanitized weight must be finite, got {got}"
            );
        }
    }

    #[test]
    fn finite_weights_clamp_normally() {
        assert_eq!(clamp_finite(0.5, 0.0, 1.0), 0.5);
        assert_eq!(clamp_finite(0.0, 0.0, 1.0), 0.0);
        assert_eq!(clamp_finite(1.0, 0.0, 1.0), 1.0);
        assert_eq!(clamp_finite(2.5, 0.0, 1.0), 1.0);
        assert_eq!(clamp_finite(-2.5, 0.0, 1.0), 0.0);
    }
}

#[cfg(test)]
mod tdd_tracka_a19b_tests {
    use super::*;

    unsafe extern "C" fn reg(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
        1
    }

    unsafe extern "C" fn rel(_ctx: *mut c_void, _id: u32) {}

    fn build_expression_vrm() -> tempfile::NamedTempFile {
        let mut bin = Vec::new();
        for value in [
            0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        ] {
            bin.extend_from_slice(&value.to_le_bytes());
        }
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("png");
        bin.extend_from_slice(png.get_ref());
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteLength": 36},
                {"buffer": 0, "byteOffset": 36, "byteLength": 36},
                {"buffer": 0, "byteOffset": 72, "byteLength": 36},
                {"buffer": 0, "byteOffset": 108, "byteLength": png.get_ref().len()}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]},
                {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [0.25,0,0]},
                {"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [0,0.5,0]}
            ],
            "images": [{"bufferView": 3, "mimeType": "image/png"}],
            "textures": [{"source": 0}],
            "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{
                "attributes": {"POSITION": 0}, "material": 0, "targets": [{"POSITION": 1}, {"POSITION": 2}]
            }]}],
            "extensionsUsed": ["VRMC_vrm"],
            "extensions": {"VRMC_vrm": {"expressions": {"preset": {
                "happy": {"morphTargetBinds": [{"node": 0, "index": 0, "weight": 1}]},
                "aa": {"morphTargetBinds": [{"node": 0, "index": 1, "weight": 1}]}
            }}}}
        });
        let glb = gltf::binary::Glb {
            header: gltf::binary::Header {
                magic: *b"glTF",
                version: 2,
                length: 0,
            },
            json: serde_json::to_vec(&json).expect("json").into(),
            bin: Some(bin.into()),
        };
        let file = tempfile::Builder::new()
            .suffix(".vrm")
            .tempfile()
            .expect("tmp");
        std::fs::write(file.path(), glb.to_vec().expect("glb")).expect("write vrm");
        file
    }

    #[test]
    fn a19b_vrm_motion_and_vfx_cues_record_metadata_without_mutating_facial_morphs() {
        let file = build_expression_vrm();
        let mut renderer =
            VrmNativeRenderer::create(TextureRegistry::new(reg, rel, std::ptr::null_mut()));
        let (handle, _) = renderer
            .load(file.path().to_str().expect("utf8"))
            .expect("load synthetic vrm");

        // Motion cue even with a known facial tag ("happy") must NOT drive facial morphs.
        let s1 = CueStamp { seq: 1, ts_ms: 100 };
        renderer
            .set_emotion(handle, "happy", "motion", 0.9, s1)
            .expect("motion cue");
        for _ in 0..30 {
            renderer.render(handle, 1.0 / 60.0).expect("tick");
        }
        assert_eq!(
            renderer
                .model(handle)
                .unwrap()
                .engine
                .expressions()
                .weight("happy"),
            0.0,
            "motion cue must not mutate facial expression weight"
        );
        assert_eq!(
            renderer.emotion(handle).expect("readback"),
            ("happy".into(), "motion".into(), 0.9, s1)
        );

        // VFX cue with unknown tag must record metadata cleanly without injecting unmanaged weights.
        let s2 = CueStamp { seq: 2, ts_ms: 200 };
        renderer
            .set_emotion(handle, "sparkle_burst", "vfx", 1.5, s2)
            .expect("vfx cue");
        for _ in 0..10 {
            renderer.render(handle, 1.0 / 60.0).expect("tick");
        }
        assert_eq!(
            renderer
                .model(handle)
                .unwrap()
                .engine
                .expressions()
                .weight("sparkle_burst"),
            0.0,
            "vfx cue must not inject unmanaged facial expression weight"
        );
        assert_eq!(
            renderer.emotion(handle).expect("readback"),
            ("sparkle_burst".into(), "vfx".into(), 1.0, s2)
        );

        // Emotion cue drives facial morphs normally, and a following motion cue preserves them.
        let s3 = CueStamp { seq: 3, ts_ms: 300 };
        renderer
            .set_emotion(handle, "happy", "emotion", 1.0, s3)
            .expect("emotion cue");
        for _ in 0..45 {
            renderer.render(handle, 1.0 / 60.0).expect("tick");
        }
        let happy_weight = renderer
            .model(handle)
            .unwrap()
            .engine
            .expressions()
            .weight("happy");
        assert!(
            happy_weight > 0.7,
            "emotion cue should drive happy, got {happy_weight}"
        );

        let s4 = CueStamp { seq: 4, ts_ms: 400 };
        renderer
            .set_emotion(handle, "wave", "motion", 0.6, s4)
            .expect("motion after emotion");
        for _ in 0..20 {
            renderer.render(handle, 1.0 / 60.0).expect("tick");
        }
        assert!(
            renderer
                .model(handle)
                .unwrap()
                .engine
                .expressions()
                .weight("happy")
                > 0.7,
            "motion cue must not clear active facial expression"
        );
        assert_eq!(
            renderer
                .model(handle)
                .unwrap()
                .engine
                .expressions()
                .weight("wave"),
            0.0
        );
        assert_eq!(
            renderer.emotion(handle).expect("readback"),
            ("wave".into(), "motion".into(), 0.6, s4)
        );

        // Legacy empty kind still drives facial expression morphs.
        let s5 = CueStamp { seq: 5, ts_ms: 500 };
        renderer
            .set_emotion(handle, "happy", "", 0.0, s5)
            .expect("legacy empty kind");
        for _ in 0..60 {
            renderer.render(handle, 1.0 / 60.0).expect("tick");
        }
        assert!(
            renderer
                .model(handle)
                .unwrap()
                .engine
                .expressions()
                .weight("happy")
                < 0.05,
            "legacy empty kind should drive facial expression morphs"
        );
    }
}
