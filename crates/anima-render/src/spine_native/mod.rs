// SPDX-License-Identifier: MIT
//! The first real Spine 4.2 renderer behind the frozen render contract.
//!
//! This module is the per-format driver the platform binds to the
//! [`RendererBackend`] trait. It composes the frozen C ABI
//! ([`crate::contract::ffi::RenderBackend`]). Skeleton posing and draw
//! collection happen in the C++ shell (`cpp/spine_shell.cpp`); the Rust
//! side only hosts the ZIP load shim in [`crate::spine::session`]
//! (`anima_spine_load_zip`, called from `cpp/render_contract.cpp`).
//!
//! Texture registration is the platform's: the backend is created with the
//! platform's [`TextureRegistry`] and never mints a texture id itself. A
//! missing runtime fails loudly at load — [`SpineNativeRenderer::load`]
//! returns a typed [`SpineNativeError::MissingRuntime`] rather than an empty
//! frame.
//!
//! The four sinks the frozen contract exposes — lip sync, emotion, ambient
//! phase and the frame render — are all observable: the first three are read
//! back through the C ABI getters, and the frame is the resolved geometry.

/// CPU software rasterizer for Spine draws (`anima_spine_raster_*` C ABI).
pub mod raster;

use crate::contract::backend::{BackendKind, CueStamp, RendererBackend};
use crate::contract::ffi::{airi_render_handle, RenderBackend, TextureRegistry};
use crate::contract::frame::RenderFrame;

/// Typed diagnostics for the Spine renderer.
///
/// Every variant is a loud failure: the renderer never returns an empty frame
/// or a fabricated texture id to paper over a missing runtime or a bad bundle.
#[derive(Debug)]
pub enum SpineNativeError {
    /// The vendored spine-cpp runtime for the selected line is not compiled
    /// in (the crate was built without the `spine` feature / C toolchain).
    MissingRuntime(&'static str),

    /// The bundle could not be loaded through the frozen contract.
    Load(anyhow::Error),
}

impl std::fmt::Display for SpineNativeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpineNativeError::MissingRuntime(msg) => {
                write!(f, "spine runtime is not available: {msg}")
            }
            SpineNativeError::Load(err) => write!(f, "spine load failed: {err}"),
        }
    }
}

impl std::error::Error for SpineNativeError {}

impl From<anyhow::Error> for SpineNativeError {
    fn from(err: anyhow::Error) -> Self {
        SpineNativeError::Load(err)
    }
}

/// The Spine 4.2 renderer: a thin, format-specific driver over the frozen
/// [`RenderBackend`] and the vendored spine-cpp session.
///
/// It is `Send` (the backend is confined to one render thread) and not
/// `Sync`; the platform drives it from a single thread.
pub struct SpineNativeRenderer {
    pub(crate) backend: RenderBackend,
}

// The backend is Send; the renderer owns it and adds no shared state.
unsafe impl Send for SpineNativeRenderer {}

impl SpineNativeRenderer {
    /// Create a renderer bound to the platform's texture registry.
    ///
    /// `registry` carries the platform's `register_texture` / `release_texture`
    /// closures and opaque ctx; the renderer never fabricates a texture id.
    pub fn create(registry: TextureRegistry) -> Self {
        SpineNativeRenderer {
            backend: RenderBackend::create(crate::contract::kind::SPINE, registry),
        }
    }

    /// Wrap an already-built backend. Test-only: production always creates
    /// the backend through [`SpineNativeRenderer::create`] (kind
    /// [`crate::contract::kind::SPINE`]); this seam exists so tests can
    /// inject a mismatched backend kind and pin the `load` ->
    /// [`SpineNativeError::MissingRuntime`] mapping.
    #[cfg(test)]
    pub fn create_with_backend(backend: RenderBackend) -> Self {
        SpineNativeRenderer { backend }
    }

    /// The model kind this renderer serves.
    pub fn kind(&self) -> BackendKind {
        BackendKind::Spine
    }

    /// Load a self-contained spine bundle and return its handle plus the first
    /// resolved frame.
    ///
    /// Fails loudly with [`SpineNativeError::MissingRuntime`] when the spine
    /// runtime is not compiled in, and with [`SpineNativeError::Load`] when the
    /// bundle is missing or malformed — never an empty render.
    pub fn load(
        &mut self,
        asset_path: &str,
    ) -> Result<(airi_render_handle, RenderFrame), SpineNativeError> {
        self.load_with_options(asset_path, None)
    }

    /// Load like [`SpineNativeRenderer::load`], applying the flat camelCase
    /// `options_json` object (`renderScale`, `mixDuration`,
    /// `animationSpeed`, `idleAnimationEnabled`; `None` keeps backend
    /// defaults).
    pub fn load_with_options(
        &mut self,
        asset_path: &str,
        options_json: Option<&str>,
    ) -> Result<(airi_render_handle, RenderFrame), SpineNativeError> {
        let handle = self
            .backend
            .load_with_options(asset_path, options_json)
            .map_err(|err| {
                let message = err.to_string();
                // A reserved kind (Live2D) reaches the spine renderer only through
                // a caller that picked the wrong backend; its loud "Cubism Core
                // not present" is a missing runtime, not a malformed bundle.
                if message.contains("no native backend")
                    || message.contains("Cubism Core not present")
                {
                    SpineNativeError::MissingRuntime(
                        "the vendored spine-cpp line was not compiled into this crate",
                    )
                } else {
                    SpineNativeError::Load(err)
                }
            })?;
        let frame = self
            .backend
            .render(handle, 0.0)
            .map_err(SpineNativeError::Load)?;
        Ok((handle, frame))
    }

    /// Apply the flat camelCase `options_json` object to a loaded model.
    /// Only keys present are updated.
    pub fn set_options(
        &mut self,
        handle: airi_render_handle,
        options_json: &str,
    ) -> anyhow::Result<()> {
        self.backend.set_options(handle, options_json)
    }

    /// Whether the native renderer for this backend's kind is compiled in.
    pub fn is_available(&self) -> bool {
        self.backend.is_available()
    }

    /// Texture pages for a loaded model, in page-index order.
    pub fn pages(
        &mut self,
        handle: airi_render_handle,
    ) -> anyhow::Result<Vec<crate::contract::frame::TexturePayload>> {
        self.backend.pages(handle)
    }

    /// Advance by `delta_seconds` and return the fully-resolved geometry.
    pub fn render(
        &mut self,
        handle: airi_render_handle,
        delta_seconds: f32,
    ) -> anyhow::Result<RenderFrame> {
        self.backend.render(handle, delta_seconds)
    }

    /// Set the continuous mouth-open weight in `[0, 1]`.
    pub fn set_lip_sync(&mut self, handle: airi_render_handle, weight: f32) -> anyhow::Result<()> {
        self.backend.set_lip_sync(handle, weight)
    }

    /// Apply one expression/motion cue by semantic tag.
    pub fn set_emotion(
        &mut self,
        handle: airi_render_handle,
        tag: &str,
        kind: &str,
        intensity: f32,
        stamp: CueStamp,
    ) -> anyhow::Result<()> {
        self.backend
            .set_emotion(handle, tag, kind, intensity, stamp)
    }

    /// Set a continuous idle/ambient motion phase in `[0, 1]`.
    pub fn set_ambient_phase(
        &mut self,
        handle: airi_render_handle,
        phase: f32,
    ) -> anyhow::Result<()> {
        self.backend.set_ambient_phase(handle, phase)
    }

    /// Read back the current mouth-open weight (observable lip-sync sink).
    pub fn lip_sync(&mut self, handle: airi_render_handle) -> anyhow::Result<f32> {
        self.backend.get_lip_sync(handle)
    }

    /// Read back the current emotion cue (observable emotion sink).
    pub fn emotion(
        &mut self,
        handle: airi_render_handle,
    ) -> anyhow::Result<(String, String, f32, CueStamp)> {
        self.backend.get_emotion(handle)
    }

    /// Read back the current ambient phase (observable ambient sink).
    pub fn ambient_phase(&mut self, handle: airi_render_handle) -> anyhow::Result<f32> {
        self.backend.get_ambient_phase(handle)
    }

    /// Release all native resources for `handle` (and its textures). Idempotent.
    pub fn dispose(&mut self, handle: airi_render_handle) -> anyhow::Result<()> {
        self.backend.dispose(handle)
    }
}

impl RendererBackend for SpineNativeRenderer {
    fn kind(&self) -> BackendKind {
        BackendKind::Spine
    }

    fn load(&mut self, asset_path: &str) -> anyhow::Result<(airi_render_handle, RenderFrame)> {
        let (handle, frame) = self.load(asset_path)?;
        Ok((handle, frame))
    }

    fn load_with_options(
        &mut self,
        asset_path: &str,
        options_json: Option<&str>,
    ) -> anyhow::Result<(airi_render_handle, RenderFrame)> {
        let (handle, frame) = self.load_with_options(asset_path, options_json)?;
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

    fn pages(
        &mut self,
        handle: airi_render_handle,
    ) -> anyhow::Result<Vec<crate::contract::frame::TexturePayload>> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::ffi::kind;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct RecordingRegistry {
        next: AtomicU32,
        registered: AtomicU32,
        released: AtomicU32,
        last_w: AtomicU32,
        last_h: AtomicU32,
    }

    impl RecordingRegistry {
        fn new() -> Self {
            RecordingRegistry {
                next: AtomicU32::new(1),
                registered: AtomicU32::new(0),
                released: AtomicU32::new(0),
                last_w: AtomicU32::new(0),
                last_h: AtomicU32::new(0),
            }
        }
    }

    unsafe extern "C" fn register(ctx: *mut c_void, w: u32, h: u32) -> u32 {
        let state = &*(ctx as *const RecordingRegistry);
        state.last_w.store(w, Ordering::SeqCst);
        state.last_h.store(h, Ordering::SeqCst);
        state.registered.fetch_add(1, Ordering::SeqCst);
        state.next.fetch_add(1, Ordering::SeqCst)
    }

    unsafe extern "C" fn release(ctx: *mut c_void, _id: u32) {
        let state = &*(ctx as *const RecordingRegistry);
        state.released.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn spine_native_rejects_a_non_spine_kind_as_missing_runtime() {
        // A Live2D-kind backend has no native spine backend; the reserved kind's
        // own backend fails loudly ("Cubism Core not present"), which the renderer
        // surfaces as a typed MissingRuntime rather than an empty frame. (VRM and
        // MMD now have native backends of their own — see vrm_native_test /
        // mmd_native_test.)
        let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
        let registry = TextureRegistry::new(register, release, state);
        // Build a renderer whose backend is the wrong kind (Live2D): the reserved
        // kind's backend fails loudly, which the renderer surfaces as a typed
        // MissingRuntime rather than an empty frame.
        let backend = RenderBackend::create(kind::LIVE2D, registry);
        let mut renderer = SpineNativeRenderer::create_with_backend(backend);
        let err = renderer.load("/nonexistent").unwrap_err();
        match err {
            SpineNativeError::MissingRuntime(_) => {}
            other => panic!("expected MissingRuntime, got {other:?}"),
        }
        drop(renderer);
        unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };
    }
}

#[cfg(test)]
mod tdd_w157_tests {
    use super::*;
    use crate::contract::ffi::{airi_render_handle, kind};
    use std::ffi::c_void;

    // No model ever loads in these tests, so the platform callbacks are
    // never invoked; a null ctx is therefore safe.
    unsafe extern "C" fn noop_register(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
        1
    }

    unsafe extern "C" fn noop_release(_ctx: *mut c_void, _id: u32) {}

    fn make_spine_renderer() -> SpineNativeRenderer {
        let registry = TextureRegistry::new(noop_register, noop_release, std::ptr::null_mut());
        SpineNativeRenderer::create(registry)
    }

    /// A handle no backend table contains (id never minted).
    fn bogus_handle(id: u64) -> airi_render_handle {
        airi_render_handle {
            id,
            texture_id: 0,
        }
    }

    fn err_text<T>(result: anyhow::Result<T>, what: &str) -> String {
        match result {
            Ok(_) => panic!("{what} on an unknown handle must fail"),
            Err(err) => err.to_string(),
        }
    }

    #[test]
    fn backend_kind_debug_strings_and_wire_indices() {
        // BackendKind has no Display impl; Debug is its string form.
        let cases = [
            (BackendKind::Vrm, "Vrm", 0),
            (BackendKind::Spine, "Spine", 1),
            (BackendKind::Mmd, "Mmd", 2),
            (BackendKind::Live2d, "Live2d", 3),
        ];
        for (kind_value, debug, wire) in cases {
            assert_eq!(format!("{kind_value:?}"), debug);
            assert_eq!(kind_value.to_wire(), wire);
            assert_eq!(BackendKind::from_wire(wire), Some(kind_value));
        }
        assert_eq!(BackendKind::from_wire(-1), None);
        assert_eq!(BackendKind::from_wire(4), None);
        assert_eq!(BackendKind::from_wire(99), None);
    }

    #[test]
    fn spine_native_error_display_strings_for_both_variants() {
        let missing = SpineNativeError::MissingRuntime(
            "the vendored spine-cpp line was not compiled into this crate",
        );
        assert_eq!(
            missing.to_string(),
            "spine runtime is not available: the vendored spine-cpp line was not compiled into this crate"
        );
        let load = SpineNativeError::Load(anyhow::anyhow!("malformed bundle: bad json"));
        assert_eq!(load.to_string(), "spine load failed: malformed bundle: bad json");
        // Usable as a std error through dynamic dispatch, message intact.
        let boxed: Box<dyn std::error::Error> =
            Box::new(SpineNativeError::MissingRuntime("nope"));
        assert_eq!(boxed.to_string(), "spine runtime is not available: nope");
    }

    #[test]
    fn spine_native_error_from_anyhow_preserves_message() {
        let err: SpineNativeError = anyhow::anyhow!("bundle vanished mid-load").into();
        match &err {
            SpineNativeError::Load(inner) => {
                assert_eq!(inner.to_string(), "bundle vanished mid-load");
            }
            other => panic!("expected Load, got {other:?}"),
        }
        assert_eq!(
            err.to_string(),
            "spine load failed: bundle vanished mid-load"
        );
        let empty: SpineNativeError = anyhow::anyhow!("").into();
        assert_eq!(empty.to_string(), "spine load failed: ");
    }

    #[test]
    fn created_spine_renderer_reports_spine_kind_and_availability() {
        let renderer = make_spine_renderer();
        assert_eq!(renderer.kind(), BackendKind::Spine);
        assert_eq!(
            <SpineNativeRenderer as RendererBackend>::kind(&renderer),
            BackendKind::Spine
        );
        assert_eq!(renderer.kind().to_wire(), kind::SPINE);
        assert!(renderer.is_available());
        assert!(<SpineNativeRenderer as RendererBackend>::is_available(
            &renderer
        ));
    }

    #[test]
    fn unknown_handle_is_rejected_by_every_sink_getter_and_query() {
        let mut renderer = make_spine_renderer();
        let bogus = bogus_handle(u64::MAX);
        let stamp = CueStamp {
            seq: 7,
            ts_ms: 1_700_000_000_000,
        };

        let err = err_text(renderer.set_lip_sync(bogus, 0.5), "set_lip_sync");
        assert!(
            err.contains("airi_render_set_lip_sync failed:") && err.contains("unknown handle"),
            "{err}"
        );
        let err = err_text(
            renderer.set_emotion(bogus, "happy", "emotion", 0.5, stamp),
            "set_emotion",
        );
        assert!(
            err.contains("airi_render_set_emotion failed:") && err.contains("unknown handle"),
            "{err}"
        );
        let err = err_text(renderer.set_ambient_phase(bogus, 0.25), "set_ambient_phase");
        assert!(
            err.contains("airi_render_set_ambient_phase failed:")
                && err.contains("unknown handle"),
            "{err}"
        );
        let err = err_text(renderer.lip_sync(bogus), "lip_sync");
        assert!(
            err.contains("airi_render_get_lip_sync failed:") && err.contains("unknown handle"),
            "{err}"
        );
        let err = err_text(renderer.emotion(bogus), "emotion");
        assert!(
            err.contains("airi_render_get_emotion failed:") && err.contains("unknown handle"),
            "{err}"
        );
        let err = err_text(renderer.ambient_phase(bogus), "ambient_phase");
        assert!(
            err.contains("airi_render_get_ambient_phase failed:")
                && err.contains("unknown handle"),
            "{err}"
        );
        let err = err_text(renderer.pages(bogus), "pages");
        assert!(
            err.contains("airi_render_pages failed:") && err.contains("unknown handle"),
            "{err}"
        );
        let err = err_text(renderer.render(bogus, 1.0 / 60.0), "render");
        assert!(
            err.contains("airi_render_render failed:") && err.contains("unknown handle"),
            "{err}"
        );
        let err = err_text(renderer.set_options(bogus, r#"{"animationSpeed":2}"#), "set_options");
        assert!(
            err.contains("airi_render_set_options failed:") && err.contains("unknown handle"),
            "{err}"
        );

        // A never-minted small id is rejected the same way.
        let err = err_text(
            renderer.set_lip_sync(bogus_handle(999), 0.5),
            "set_lip_sync with id 999",
        );
        assert!(err.contains("unknown handle"), "{err}");
    }

    #[test]
    fn dispose_of_unknown_handle_is_ok_and_idempotent() {
        let mut renderer = make_spine_renderer();
        for handle in [bogus_handle(u64::MAX), bogus_handle(999), bogus_handle(0)] {
            renderer.dispose(handle).expect("dispose unknown handle");
            renderer
                .dispose(handle)
                .expect("dispose unknown handle again");
            // Disposing an unknown handle does not mint or validate it:
            // the sinks still fail loudly afterwards.
            let err = err_text(
                renderer.set_lip_sync(handle, 0.5),
                "set_lip_sync after dispose",
            );
            assert!(err.contains("unknown handle"), "{err}");
        }
    }

    #[test]
    fn load_of_missing_bundle_is_a_load_error() {
        let mut renderer = make_spine_renderer();
        let err = match renderer.load("/nonexistent/spine/model.bundle") {
            Ok(_) => panic!("a missing bundle must not load"),
            Err(err) => err,
        };
        match &err {
            SpineNativeError::Load(inner) => {
                assert!(inner.to_string().contains("cannot read bundle"), "{inner}");
            }
            other => panic!("expected Load, got {other:?}"),
        }
        assert!(err.to_string().starts_with("spine load failed:"), "{err}");
    }

    #[test]
    fn load_with_uncompiled_kind_maps_to_missing_runtime() {
        // Wire kind 99 has no native backend; the renderer surfaces the
        // backend's loud refusal as a typed MissingRuntime.
        let registry = TextureRegistry::new(noop_register, noop_release, std::ptr::null_mut());
        let backend = RenderBackend::create(99, registry);
        let mut renderer = SpineNativeRenderer::create_with_backend(backend);
        let err = match renderer.load("/nonexistent/spine/model.bundle") {
            Ok(_) => panic!("an uncompiled kind must not load"),
            Err(err) => err,
        };
        match &err {
            SpineNativeError::MissingRuntime(msg) => {
                assert_eq!(
                    *msg,
                    "the vendored spine-cpp line was not compiled into this crate"
                );
            }
            other => panic!("expected MissingRuntime, got {other:?}"),
        }
        assert_eq!(
            err.to_string(),
            "spine runtime is not available: the vendored spine-cpp line was not compiled into this crate"
        );

        // The trait surface forwards the same loud message as anyhow.
        let registry = TextureRegistry::new(noop_register, noop_release, std::ptr::null_mut());
        let mut trait_renderer =
            SpineNativeRenderer::create_with_backend(RenderBackend::create(99, registry));
        let err = err_text(
            RendererBackend::load(&mut trait_renderer, "/nonexistent/spine/model.bundle"),
            "trait load",
        );
        assert!(err.contains("spine runtime is not available:"), "{err}");
    }
}
