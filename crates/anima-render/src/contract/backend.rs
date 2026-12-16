// SPDX-License-Identifier: MIT
//! The backend seam every per-OS GPU backend implements.
//!
//! This trait is the in-process, renderer-agnostic surface the Flutter plugin
//! and the rest of the crate program against. The concrete implementation is
//! [`crate::contract::ffi::RenderBackend`] (over the frozen C ABI); per-OS
//! modules (Metal/Vulkan/EGL) sit beneath it and only touch the GPU. The
//! lifecycle mirrors the frozen Dart seam exactly:
//! `load -> (setLipSync | setEmotion | setAmbientPhase | render)* -> dispose`.
//!
//! `load` returns the opaque [`airi_render_handle`] whose `texture_id` is the
//! GPU/PlatformView texture the platform minted; Dart only ever sees that
//! integer. The platform owns and releases the texture id; the backend frees
//! the GPU resources it allocated for the handle on the matching `dispose`.

use super::ffi::airi_render_handle;
use super::frame::RenderFrame;

/// Which model format a backend renders.
///
/// The numeric values are the frozen wire `ModelKind` indices used by the Dart
/// side (`vrm == 0`, `spine == 1`, `mmd == 2`, `live2d == 3`); do not reorder.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    /// glTF/VRM 3D.
    Vrm = 0,
    /// Spine 2D.
    Spine = 1,
    /// MMD (PMX/VMD) 3D.
    Mmd = 2,
    /// Live2D 2D (behind the Cubism licensing gate).
    Live2d = 3,
}

impl BackendKind {
    /// Decode a wire `ModelKind` index; unknown values are an error so a bad
    /// card fails loudly instead of rendering the wrong format.
    pub fn from_wire(value: i32) -> Option<Self> {
        match value {
            0 => Some(BackendKind::Vrm),
            1 => Some(BackendKind::Spine),
            2 => Some(BackendKind::Mmd),
            3 => Some(BackendKind::Live2d),
            _ => None,
        }
    }

    /// The frozen wire index for this kind.
    pub fn to_wire(self) -> i32 {
        self as i32
    }
}

/// One emotion cue's sequencing stamp, carried alongside the cue.
///
/// `seq` is the caller's monotonic cue sequence and `ts_ms` its wall-clock
/// timestamp; both are recorded verbatim (never generated here) so a stale
/// or out-of-order cue stays diagnosable through the getters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CueStamp {
    /// Caller cue sequence number.
    pub seq: u64,
    /// Caller cue timestamp, milliseconds.
    pub ts_ms: i64,
}

/// A per-OS GPU backend that renders one model kind.
///
/// Implementations live beneath this contract (one module per OS/Graphics API)
/// and are the only code that touches `wgpu`/`Metal`/Vulkan/EGL. The rest of
/// the crate and the Flutter plugin program against this trait only.
pub trait RendererBackend: Send {
    /// The model kind this backend renders.
    fn kind(&self) -> BackendKind;

    /// Load the self-contained model bundle at `asset_path` and return its
    /// handle plus the first fully-resolved frame.
    ///
    /// Must fail loudly (Err) rather than return a handle to an unloaded
    /// model. On success the model's pages are uploaded and the first frame is
    /// rendered into the texture.
    fn load(&mut self, asset_path: &str) -> anyhow::Result<(airi_render_handle, RenderFrame)>;

    /// Load like [`RendererBackend::load`], applying the flat camelCase
    /// `options_json` object (`None` keeps backend defaults).
    ///
    /// Default delegates to `load`; option-aware backends override it.
    fn load_with_options(
        &mut self,
        asset_path: &str,
        options_json: Option<&str>,
    ) -> anyhow::Result<(airi_render_handle, RenderFrame)> {
        let _ = options_json;
        self.load(asset_path)
    }

    /// Apply the flat camelCase `options_json` object to a loaded model.
    /// Only keys present are updated. Default is a no-op.
    fn set_options(
        &mut self,
        handle: airi_render_handle,
        options_json: &str,
    ) -> anyhow::Result<()> {
        let _ = (handle, options_json);
        Ok(())
    }

    /// Whether the native renderer for this backend's kind is compiled in.
    /// Default assumes the backend is present.
    fn is_available(&self) -> bool {
        true
    }

    /// Texture pages for a loaded model, in page-index order.
    fn pages(
        &mut self,
        handle: airi_render_handle,
    ) -> anyhow::Result<Vec<super::frame::TexturePayload>>;

    /// Advance by `delta_seconds` and return the fully-resolved geometry.
    fn render(
        &mut self,
        handle: airi_render_handle,
        delta_seconds: f32,
    ) -> anyhow::Result<RenderFrame>;

    /// Set a continuous mouth-open weight in `[0, 1]`.
    fn set_lip_sync(&mut self, handle: airi_render_handle, weight: f32) -> anyhow::Result<()>;

    /// Apply one expression/motion cue by semantic tag.
    ///
    /// `stamp` carries the caller's `seq`/`tsMs` verbatim; implementations
    /// record it alongside the cue instead of dropping it.
    fn set_emotion(
        &mut self,
        handle: airi_render_handle,
        tag: &str,
        kind: &str,
        intensity: f32,
        stamp: CueStamp,
    ) -> anyhow::Result<()>;

    /// Set a continuous idle/ambient motion phase in `[0, 1]`.
    fn set_ambient_phase(&mut self, handle: airi_render_handle, phase: f32) -> anyhow::Result<()>;

    /// Release all native resources for `handle` (and its texture). Idempotent.
    fn dispose(&mut self, handle: airi_render_handle) -> anyhow::Result<()>;

    /// Read back the current emotion cue with its sequencing stamp.
    ///
    /// Default implementations that predate the stamp report the zero stamp.
    fn get_emotion(
        &mut self,
        handle: airi_render_handle,
    ) -> anyhow::Result<(String, String, f32, CueStamp)> {
        let _ = handle;
        anyhow::bail!("get_emotion is not implemented for this backend")
    }
}
