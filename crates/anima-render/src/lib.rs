// SPDX-License-Identifier: GPL-3.0-or-later
#![deny(missing_docs)]

//! AIRI's Slint renderer crate.
//!
//! P0: seeded from `apps/stage-qt/src/vrm/**`.

pub mod bundle;
pub mod contract;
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
