// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! AIRI's renderer crate: VRM/Spine/MMD parsing and native backends
//! behind the frozen C ABI in [`contract::ffi`], consumed by the
//! Flutter app's native plugin.

pub mod bundle;
pub mod contract;
pub mod live2d_native;
pub mod mmd_native;
pub mod spine;
pub mod spine_native;
pub mod vrm;
pub mod vrm_native;

pub use contract::raster;
pub use contract::{
    airi_render_handle, kind, render_contract_json, BackendKind, BlendMode, CueStamp, DrawCommand,
    FrameGeometry, RenderBackend, RenderFrame, RendererBackend, TextureFormat, TexturePayload,
    TextureRegistry, Vertex, CONTRACT_VERSION,
};
pub use mmd_native::*;
pub use vrm::*;
