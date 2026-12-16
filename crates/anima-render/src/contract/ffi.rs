// SPDX-License-Identifier: MIT
//! Safe Rust wrapper over the frozen render/texture C ABI (`cpp/render_contract.*`).
//!
//! This is the in-process entry point the Flutter plugin binds against. It
//! owns the backend handle, mints no texture ids itself (the platform's
//! closures do), and copies frame data out each tick. The higher-level
//! [`RendererBackend`] trait is implemented on top of this by per-OS modules.

#![allow(missing_docs)]
use std::ffi::{c_char, c_void, CStr, CString};
use std::os::raw::c_int;
use std::ptr::NonNull;

use super::frame::{
    DrawCommand, FrameGeometry, RenderFrame, TextureFormat, TexturePayload, Vertex,
};

/// Opaque backend handle (one per model kind).
#[repr(C)]
pub struct airi_render_backend {
    _private: [u8; 0],
}

/// Opaque model handle: native id plus the platform texture id Dart holds.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct airi_render_handle {
    pub id: u64,
    pub texture_id: u32,
}

/// One uploaded texture page as the C ABI reports it (pixels may be null at
/// the contract level; the Spine phase fills real pixels).
#[derive(Clone)]
#[repr(C)]
pub struct airi_render_page {
    pub name: *const c_char,
    pub width: u32,
    pub height: u32,
    pub format: i32,
    pub premultiplied_alpha: i32,
    pub pixels: *const u8,
    pub pixels_len: usize,
}

/// One textured vertex in the C ABI layout.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct airi_render_vertex {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub u: f32,
    pub v: f32,
}

/// One draw range in the C ABI layout.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct airi_render_draw {
    pub page: u32,
    pub blend: i32,
    pub alpha: f32,
    pub vertex_offset: u32,
    pub vertex_count: u32,
    pub index_offset: u32,
    pub index_count: u32,
}

pub type RegisterTexture = unsafe extern "C" fn(*mut c_void, u32, u32) -> u32;
pub type ReleaseTexture = unsafe extern "C" fn(*mut c_void, u32);

extern "C" {
    fn airi_render_create(
        kind: i32,
        register_texture: RegisterTexture,
        release_texture: ReleaseTexture,
        ctx: *mut c_void,
    ) -> *mut airi_render_backend;
    fn airi_render_destroy(backend: *mut airi_render_backend);
    fn airi_render_load_with_options(
        backend: *mut airi_render_backend,
        asset_path: *const c_char,
        options_json: *const c_char,
        out_handle: *mut airi_render_handle,
    ) -> i32;
    fn airi_render_set_options(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        options_json: *const c_char,
    ) -> i32;
    fn airi_render_is_available(backend: *mut airi_render_backend) -> i32;
    fn airi_render_last_error(backend: *mut airi_render_backend) -> *const c_char;
    fn airi_render_pages(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        out_pages: *mut airi_render_page,
        page_cap: usize,
        out_count: *mut usize,
    ) -> i32;
    fn airi_render_frame_counts(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        out_vertices: *mut usize,
        out_indices: *mut usize,
        out_draws: *mut usize,
    );
    fn airi_render_render(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        delta_seconds: f32,
        out_vertices: *mut airi_render_vertex,
        vertex_cap: usize,
        out_indices: *mut u32,
        index_cap: usize,
        out_draws: *mut airi_render_draw,
        draw_cap: usize,
    ) -> i32;
    fn airi_render_set_lip_sync(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        weight: f32,
    ) -> i32;
    fn airi_render_set_emotion(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        tag: *const c_char,
        kind: *const c_char,
        intensity: f32,
        seq: u64,
        ts_ms: i64,
    ) -> i32;
    fn airi_render_set_ambient_phase(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        phase: f32,
    ) -> i32;
    fn airi_render_dispose(backend: *mut airi_render_backend, handle: airi_render_handle) -> i32;
    fn airi_render_get_lip_sync(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        out_weight: *mut f32,
    ) -> i32;
    fn airi_render_get_emotion(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        out_tag: *mut *const c_char,
        out_kind: *mut *const c_char,
        out_intensity: *mut f32,
        out_seq: *mut u64,
        out_ts_ms: *mut i64,
    ) -> i32;
    fn airi_render_get_ambient_phase(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        out_phase: *mut f32,
    ) -> i32;
}

fn cstring(value: &str) -> CString {
    CString::new(value.replace('\0', "")).unwrap_or_default()
}

fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

/// The platform texture registry the backend calls back into. The `ctx` is an
/// opaque pointer the platform owns; the callbacks mint/release texture ids.
pub struct TextureRegistry {
    register: RegisterTexture,
    release: ReleaseTexture,
    ctx: *mut c_void,
}

impl TextureRegistry {
    /// Build a registry from the platform's texture callbacks and opaque ctx.
    pub fn new(register: RegisterTexture, release: ReleaseTexture, ctx: *mut c_void) -> Self {
        TextureRegistry {
            register,
            release,
            ctx,
        }
    }
}

// The callbacks are the platform's and are only invoked on the render thread
// that owns the backend; the registry is therefore Send (the ctx is the
// platform's to keep alive).
unsafe impl Send for TextureRegistry {}

/// Rolls back platform textures minted during a load that later fails. The
/// drivers move the ids into their model table only on success, so a `?`
/// between registration and that hand-off would otherwise leak them.
pub(crate) struct TextureRollback {
    ids: Vec<u32>,
    release: ReleaseTexture,
    ctx: *mut c_void,
}

impl TextureRollback {
    pub(crate) fn new(registry: &TextureRegistry) -> Self {
        Self {
            ids: Vec::new(),
            release: registry.release,
            ctx: registry.ctx,
        }
    }

    pub(crate) fn track(&mut self, id: u32) {
        self.ids.push(id);
    }

    /// Hand the ids to the successfully installed model; no rollback now.
    pub(crate) fn commit(mut self) -> Vec<u32> {
        std::mem::take(&mut self.ids)
    }
}

impl Drop for TextureRollback {
    fn drop(&mut self) {
        for id in &self.ids {
            unsafe { (self.release)(self.ctx, *id) };
        }
    }
}

/// A live render backend bound to a platform texture registry.
pub struct RenderBackend {
    handle: NonNull<airi_render_backend>,
    _registry: TextureRegistry,
    /// The wire kind this backend was created with (`kind::*`); the trait's
    /// [`RendererBackend::kind`] reports it instead of guessing.
    wire_kind: i32,
}

// The backend is confined to one render thread; moving it is fine as long as
// it is not used concurrently, which `&mut self` enforces.
unsafe impl Send for RenderBackend {}

/// Frozen `airi_render_page.format` wire constant (`AIRI_RENDER_TEX_RGBA8` in
/// `cpp/render_contract.h`).
const AIRI_RENDER_TEX_RGBA8: i32 = 0;

/// Decode a C ABI `airi_render_page.format` wire code into [`TextureFormat`].
///
/// Unknown format codes fail loudly instead of silently reinterpreting the
/// pixel buffer as RGBA8.
fn decode_texture_format(raw: i32) -> anyhow::Result<TextureFormat> {
    match raw {
        AIRI_RENDER_TEX_RGBA8 => Ok(TextureFormat::Rgba8),
        other => anyhow::bail!("airi_render_pages: unsupported pixel format {other}"),
    }
}

impl RenderBackend {
    /// Fallible constructor for a backend of `kind` (`AIRI_RENDER_KIND_*`)
    /// bound to the platform's texture registry callbacks.
    ///
    /// Returns an error if the native constructor returns null instead of
    /// panicking.
    pub fn try_create(kind: i32, registry: TextureRegistry) -> anyhow::Result<Self> {
        let handle =
            unsafe { airi_render_create(kind, registry.register, registry.release, registry.ctx) };
        Self::from_raw(handle, kind, registry)
    }

    /// Wrap a raw backend pointer from `airi_render_create`, converting a null
    /// pointer into an error instead of panicking.
    fn from_raw(
        handle: *mut airi_render_backend,
        kind: i32,
        registry: TextureRegistry,
    ) -> anyhow::Result<Self> {
        let handle = NonNull::new(handle)
            .ok_or_else(|| anyhow::anyhow!("airi_render_create returned null for kind {kind}"))?;
        Ok(RenderBackend {
            handle,
            _registry: registry,
            wire_kind: kind,
        })
    }

    /// Create a backend for `kind` (`AIRI_RENDER_KIND_*`) with the platform's
    /// texture registry callbacks.
    ///
    /// Prefer [`Self::try_create`] in fallible contexts.
    pub fn create(kind: i32, registry: TextureRegistry) -> Self {
        Self::try_create(kind, registry).expect("airi_render_create returned null")
    }

    /// The platform callback registry, for rollback guards during load.
    pub(crate) fn registry(&self) -> &TextureRegistry {
        &self._registry
    }

    /// Mint a texture id for a `(width, height)` page through the platform's
    /// `register_texture` callback. The backend never invents an id.
    pub fn register_texture(&mut self, width: u32, height: u32) -> anyhow::Result<u32> {
        let id = unsafe { (self._registry.register)(self._registry.ctx, width, height) };
        if id == u32::MAX {
            anyhow::bail!("platform register_texture refused a {width}x{height} page");
        }
        Ok(id)
    }

    /// Release a texture id through the platform's `release_texture` callback.
    pub fn release_texture(&mut self, texture_id: u32) -> anyhow::Result<()> {
        unsafe { (self._registry.release)(self._registry.ctx, texture_id) };
        Ok(())
    }

    fn last_error(&self) -> String {
        cstr_to_string(unsafe { airi_render_last_error(self.handle.as_ptr()) })
    }

    /// Load the self-contained spine bundle at `asset_path`.
    pub fn load(&mut self, asset_path: &str) -> anyhow::Result<airi_render_handle> {
        self.load_with_options(asset_path, None)
    }

    /// Load the model at `asset_path`, applying the flat camelCase
    /// `options_json` object (`None` keeps backend defaults).
    pub fn load_with_options(
        &mut self,
        asset_path: &str,
        options_json: Option<&str>,
    ) -> anyhow::Result<airi_render_handle> {
        let cpath = cstring(asset_path);
        let copts = options_json.map(cstring);
        let mut out = airi_render_handle {
            id: 0,
            texture_id: 0,
        };
        let rc = unsafe {
            airi_render_load_with_options(
                self.handle.as_ptr(),
                cpath.as_ptr(),
                copts.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
                &mut out,
            )
        };
        if rc != 0 {
            anyhow::bail!(
                "airi_render_load_with_options failed: {}",
                self.last_error()
            );
        }
        Ok(out)
    }

    /// Apply the flat camelCase `options_json` object to a loaded model.
    /// Only keys present are updated.
    pub fn set_options(
        &mut self,
        handle: airi_render_handle,
        options_json: &str,
    ) -> anyhow::Result<()> {
        let copts = cstring(options_json);
        let rc = unsafe { airi_render_set_options(self.handle.as_ptr(), handle, copts.as_ptr()) };
        self.check(rc, "airi_render_set_options")
    }

    /// Whether the native renderer for this backend's kind is compiled in.
    pub fn is_available(&self) -> bool {
        (unsafe { airi_render_is_available(self.handle.as_ptr()) }) != 0
    }

    /// Texture pages for a loaded model (name/format/pma; pixels may be null).
    pub fn pages(&mut self, handle: airi_render_handle) -> anyhow::Result<Vec<TexturePayload>> {
        let mut count = 0usize;
        unsafe {
            airi_render_pages(
                self.handle.as_ptr(),
                handle,
                std::ptr::null_mut(),
                0,
                &mut count,
            )
        };
        let mut raw: Vec<airi_render_page> = vec![
            airi_render_page {
                name: std::ptr::null(),
                width: 0,
                height: 0,
                format: 0,
                premultiplied_alpha: 0,
                pixels: std::ptr::null(),
                pixels_len: 0,
            };
            count
        ];
        let rc = unsafe {
            airi_render_pages(
                self.handle.as_ptr(),
                handle,
                raw.as_mut_ptr(),
                count,
                &mut count,
            )
        };
        if rc != 0 {
            anyhow::bail!("airi_render_pages failed: {}", self.last_error());
        }
        let mut pages = Vec::with_capacity(count);
        for page in raw {
            let format = decode_texture_format(page.format)?;
            let pixels = if page.pixels.is_null() || page.pixels_len == 0 {
                Vec::new()
            } else {
                unsafe { std::slice::from_raw_parts(page.pixels, page.pixels_len) }.to_vec()
            };
            pages.push(TexturePayload {
                name: cstr_to_string(page.name),
                width: page.width,
                height: page.height,
                format,
                premultiplied_alpha: page.premultiplied_alpha != 0,
                pixels,
            });
        }
        Ok(pages)
    }

    /// Advance and render one frame, returning the fully-resolved geometry.
    pub fn render(
        &mut self,
        handle: airi_render_handle,
        delta_seconds: f32,
    ) -> anyhow::Result<RenderFrame> {
        let (mut nv, mut ni, mut nd) = (0usize, 0usize, 0usize);
        unsafe {
            airi_render_frame_counts(self.handle.as_ptr(), handle, &mut nv, &mut ni, &mut nd);
        }
        let mut vertices = vec![airi_render_vertex::default(); nv];
        let mut indices = vec![0u32; ni];
        let mut draws = vec![airi_render_draw::default(); nd];
        let rc = unsafe {
            airi_render_render(
                self.handle.as_ptr(),
                handle,
                delta_seconds,
                vertices.as_mut_ptr(),
                nv,
                indices.as_mut_ptr(),
                ni,
                draws.as_mut_ptr(),
                nd,
            )
        };
        if rc != 0 {
            anyhow::bail!("airi_render_render failed: {}", self.last_error());
        }
        Ok(RenderFrame {
            pages: Vec::new(),
            geometry: FrameGeometry {
                vertices: vertices
                    .into_iter()
                    .map(|v| Vertex {
                        x: v.x,
                        y: v.y,
                        z: v.z,
                        u: v.u,
                        v: v.v,
                    })
                    .collect(),
                indices,
                draws: draws
                    .into_iter()
                    .map(|d| DrawCommand {
                        page: d.page,
                        blend: super::frame::BlendMode::from_wire(d.blend),
                        alpha: d.alpha,
                        vertex_offset: d.vertex_offset,
                        vertex_count: d.vertex_count,
                        index_offset: d.index_offset,
                        index_count: d.index_count,
                    })
                    .collect(),
            },
        })
    }

    /// Set a continuous mouth-open weight in `[0, 1]`.
    pub fn set_lip_sync(&mut self, handle: airi_render_handle, weight: f32) -> anyhow::Result<()> {
        let rc = unsafe { airi_render_set_lip_sync(self.handle.as_ptr(), handle, weight) };
        self.check(rc, "airi_render_set_lip_sync")
    }

    /// Apply one expression/motion cue by semantic tag.
    ///
    /// `stamp` carries the caller's `seq`/`tsMs` through to the backend;
    /// the default zero stamp is what callers without sequencing pass.
    pub fn set_emotion(
        &mut self,
        handle: airi_render_handle,
        tag: &str,
        kind: &str,
        intensity: f32,
        stamp: super::backend::CueStamp,
    ) -> anyhow::Result<()> {
        let ctag = cstring(tag);
        let ckind = cstring(kind);
        let rc = unsafe {
            airi_render_set_emotion(
                self.handle.as_ptr(),
                handle,
                ctag.as_ptr(),
                ckind.as_ptr(),
                intensity,
                stamp.seq,
                stamp.ts_ms,
            )
        };
        self.check(rc, "airi_render_set_emotion")
    }

    /// Set a continuous idle/ambient motion phase in `[0, 1]`.
    pub fn set_ambient_phase(
        &mut self,
        handle: airi_render_handle,
        phase: f32,
    ) -> anyhow::Result<()> {
        let rc = unsafe { airi_render_set_ambient_phase(self.handle.as_ptr(), handle, phase) };
        self.check(rc, "airi_render_set_ambient_phase")
    }

    /// Release all native resources for `handle` (and its textures). Idempotent.
    pub fn dispose(&mut self, handle: airi_render_handle) -> anyhow::Result<()> {
        let rc = unsafe { airi_render_dispose(self.handle.as_ptr(), handle) };
        self.check(rc, "airi_render_dispose")
    }

    /// Read back the current mouth-open weight.
    pub fn get_lip_sync(&mut self, handle: airi_render_handle) -> anyhow::Result<f32> {
        let mut out = 0f32;
        let rc = unsafe { airi_render_get_lip_sync(self.handle.as_ptr(), handle, &mut out) };
        self.check(rc, "airi_render_get_lip_sync")?;
        Ok(out)
    }

    /// Read back the current emotion (tag, kind, intensity, stamp).
    pub fn get_emotion(
        &mut self,
        handle: airi_render_handle,
    ) -> anyhow::Result<(String, String, f32, super::backend::CueStamp)> {
        let mut tag: *const c_char = std::ptr::null();
        let mut kind: *const c_char = std::ptr::null();
        let mut intensity = 0f32;
        let (mut seq, mut ts_ms) = (0u64, 0i64);
        let rc = unsafe {
            airi_render_get_emotion(
                self.handle.as_ptr(),
                handle,
                &mut tag,
                &mut kind,
                &mut intensity,
                &mut seq,
                &mut ts_ms,
            )
        };
        self.check(rc, "airi_render_get_emotion")?;
        Ok((
            cstr_to_string(tag),
            cstr_to_string(kind),
            intensity,
            super::backend::CueStamp { seq, ts_ms },
        ))
    }

    /// Read back the current ambient phase.
    pub fn get_ambient_phase(&mut self, handle: airi_render_handle) -> anyhow::Result<f32> {
        let mut out = 0f32;
        let rc = unsafe { airi_render_get_ambient_phase(self.handle.as_ptr(), handle, &mut out) };
        self.check(rc, "airi_render_get_ambient_phase")?;
        Ok(out)
    }

    fn check(&self, rc: c_int, what: &str) -> anyhow::Result<()> {
        if rc != 0 {
            anyhow::bail!("{what} failed: {}", self.last_error());
        }
        Ok(())
    }
}

impl Drop for RenderBackend {
    fn drop(&mut self) {
        unsafe { airi_render_destroy(self.handle.as_ptr()) }
    }
}

use super::backend::{BackendKind, CueStamp, RendererBackend};

impl RendererBackend for RenderBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::from_wire(self.wire_kind).unwrap_or(BackendKind::Spine)
    }

    fn load(&mut self, path: &str) -> anyhow::Result<(airi_render_handle, RenderFrame)> {
        let handle = self.load(path)?;
        let frame = self.render(handle, 0.0)?;
        Ok((handle, frame))
    }
    // Inherent `load` above (handle only) is the raw C-ABI step; the trait
    // `load` (handle + first frame) is the aligned per-driver shape.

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
        self.get_emotion(handle)
    }

    fn set_ambient_phase(&mut self, handle: airi_render_handle, phase: f32) -> anyhow::Result<()> {
        self.set_ambient_phase(handle, phase)
    }

    fn dispose(&mut self, handle: airi_render_handle) -> anyhow::Result<()> {
        self.dispose(handle)
    }

    fn pages(&mut self, handle: airi_render_handle) -> anyhow::Result<Vec<TexturePayload>> {
        self.pages(handle)
    }

    fn load_with_options(
        &mut self,
        asset_path: &str,
        options_json: Option<&str>,
    ) -> anyhow::Result<(airi_render_handle, RenderFrame)> {
        let handle = self.load_with_options(asset_path, options_json)?;
        let frame = self.render(handle, 0.0)?;
        Ok((handle, frame))
    }

    fn set_options(
        &mut self,
        handle: airi_render_handle,
        options_json: &str,
    ) -> anyhow::Result<()> {
        self.set_options(handle, options_json)
    }

    fn is_available(&self) -> bool {
        self.is_available()
    }
}

/// The frozen kind wire indices, mirrored from `BackendKind`.
pub mod kind {
    pub const VRM: i32 = 0;
    pub const SPINE: i32 = 1;
    pub const MMD: i32 = 2;
    pub const LIVE2D: i32 = 3;
}

#[cfg(test)]
mod tdd_w150_tests {
    use super::super::backend::BackendKind;
    use super::*;
    use std::ffi::{CStr, CString};
    use std::os::raw::c_void;

    #[derive(Default)]
    struct CountingCtx {
        register_calls: Vec<(u32, u32)>,
        release_calls: Vec<u32>,
        next_id: u32,
        refuse: bool,
    }

    unsafe extern "C" fn counting_register(ctx: *mut c_void, width: u32, height: u32) -> u32 {
        let state = unsafe { &mut *ctx.cast::<CountingCtx>() };
        state.register_calls.push((width, height));
        if state.refuse {
            u32::MAX
        } else {
            let id = state.next_id;
            state.next_id += 1;
            id
        }
    }

    unsafe extern "C" fn counting_release(ctx: *mut c_void, texture_id: u32) {
        let state = unsafe { &mut *ctx.cast::<CountingCtx>() };
        state.release_calls.push(texture_id);
    }

    fn counting_registry() -> (Box<CountingCtx>, TextureRegistry) {
        let mut ctx = Box::new(CountingCtx {
            next_id: 100,
            ..Default::default()
        });
        let ptr = (&mut *ctx) as *mut CountingCtx as *mut c_void;
        (
            ctx,
            TextureRegistry::new(counting_register, counting_release, ptr),
        )
    }

    #[test]
    fn cstring_round_trips_through_cstr_to_string() {
        for value in ["", "hello", "model/spine/atlas.atlas", "ünïcödé ✓"] {
            let c = cstring(value);
            assert_eq!(cstr_to_string(c.as_ptr()), value);
            assert_eq!(
                unsafe { CStr::from_ptr(c.as_ptr()) }.to_bytes(),
                value.as_bytes()
            );
        }
    }

    #[test]
    fn cstring_strips_embedded_nuls_instead_of_truncating() {
        let c = cstring("a\0b\0c");
        assert_eq!(c.as_bytes(), b"abc");
        assert_eq!(cstr_to_string(c.as_ptr()), "abc");
        let only_nuls = cstring("\0\0");
        assert_eq!(only_nuls.as_bytes(), b"");
        assert_eq!(cstr_to_string(only_nuls.as_ptr()), "");
    }

    #[test]
    fn cstr_to_string_null_ptr_is_empty_string() {
        assert_eq!(cstr_to_string(std::ptr::null()), "");
    }

    #[test]
    fn cstr_to_string_is_lossy_on_invalid_utf8() {
        let c = CString::new(vec![0xFF, b'a', 0xC3]).unwrap();
        assert_eq!(cstr_to_string(c.as_ptr()), "\u{fffd}a\u{fffd}");
    }

    #[test]
    fn texture_registry_invokes_callbacks_with_its_opaque_ctx() {
        let (ctx, registry) = counting_registry();
        let first = unsafe { (registry.register)(registry.ctx, 64, 32) };
        let second = unsafe { (registry.register)(registry.ctx, 128, 64) };
        unsafe { (registry.release)(registry.ctx, first) };
        assert_eq!((first, second), (100, 101));
        assert_eq!(ctx.register_calls, [(64, 32), (128, 64)]);
        assert_eq!(ctx.release_calls, [100]);
    }

    #[test]
    fn texture_rollback_releases_tracked_ids_in_order_on_drop() {
        let (ctx, registry) = counting_registry();
        {
            let empty = TextureRollback::new(&registry);
            drop(empty);
        }
        assert!(ctx.release_calls.is_empty());
        {
            let mut rollback = TextureRollback::new(&registry);
            rollback.track(7);
            rollback.track(9);
            assert!(ctx.release_calls.is_empty());
            drop(rollback);
        }
        assert_eq!(ctx.release_calls, [7, 9]);
    }

    #[test]
    fn texture_rollback_commit_transfers_ids_without_releasing() {
        let (ctx, registry) = counting_registry();
        let mut rollback = TextureRollback::new(&registry);
        rollback.track(3);
        rollback.track(4);
        assert_eq!(rollback.commit(), [3, 4]);
        assert!(ctx.release_calls.is_empty());
    }

    #[test]
    fn kind_wire_constants_agree_with_backend_kind() {
        for (wire, expected) in [
            (kind::VRM, BackendKind::Vrm),
            (kind::SPINE, BackendKind::Spine),
            (kind::MMD, BackendKind::Mmd),
            (kind::LIVE2D, BackendKind::Live2d),
        ] {
            assert_eq!(BackendKind::from_wire(wire), Some(expected));
            assert_eq!(expected.to_wire(), wire);
        }
        for unknown in [-1, 4, i32::MIN, i32::MAX] {
            assert_eq!(BackendKind::from_wire(unknown), None);
        }
    }

    #[test]
    fn try_create_succeeds_and_from_raw_rejects_null_without_panicking() {
        let (_ctx, registry) = counting_registry();
        let backend = RenderBackend::try_create(kind::SPINE, registry)
            .expect("try_create for valid kind must succeed");
        assert_eq!(RendererBackend::kind(&backend), BackendKind::Spine);
        drop(backend);

        let (_ctx2, registry2) = counting_registry();
        let err = RenderBackend::from_raw(std::ptr::null_mut(), kind::SPINE, registry2)
            .err()
            .expect("null native pointer must return Err instead of panicking");
        assert!(
            err.to_string().contains("returned null"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn decode_texture_format_accepts_rgba8_and_rejects_unknown_codes() {
        assert_eq!(
            decode_texture_format(AIRI_RENDER_TEX_RGBA8).expect("RGBA8 format code must decode"),
            TextureFormat::Rgba8
        );
        for unknown in [-1, 1, 2, 99, i32::MIN, i32::MAX] {
            let err = decode_texture_format(unknown)
                .expect_err("unknown pixel format must fail loudly");
            assert!(
                err.to_string().contains("unsupported pixel format"),
                "unexpected error for {unknown}: {err}"
            );
        }
    }
}

