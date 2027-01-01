// SPDX-License-Identifier: MIT
//! The frozen native render/texture contract.
//!
//! This module is the single cross-platform seam every per-OS GPU backend
//! implements and the only native surface the Flutter plugin sees. It is
//! renderer-agnostic: a 2D Spine scene and a 3D VRM/MMD scene both reduce to
//! the same frame shape — texture pages, a flat vertex/index buffer, and draw
//! ranges — defined in [`frame`].
//!
//! The platform (Dart) side is frozen: `MethodChannelModelBackend` on channel
//! `org.moeru.airi/anima/model/<kind>` exchanges the methods and argument keys
//! declared by [`crate::contract::wire::render_contract_json`]. Dart never
//! sees vertices, draws or pages; it registers one GPU texture per
//! [`TexturePayload`] and thereafter holds only the opaque `textureId` that
//! [`RendererBackend::load`] returns.
//!
//! Ownership: a backend is created with [`RenderBackend::create`] and torn
//! down with [`RenderBackend::drop`] (which calls `airi_render_destroy`,
//! idempotent and null-safe). `load`
//! returns the opaque texture id of the model's output surface; the platform
//! owns that id and releases it when it disposes the handle, and the backend
//! frees the GPU resources it allocated for the handle on the matching
//! `dispose`. A backend is `Send` but not `Sync`: the platform confines it to
//! one render thread.

pub mod backend;
pub mod ffi;
pub mod frame;
pub mod raster;
pub mod wire;

pub use backend::{BackendKind, CueStamp, RendererBackend};
pub use ffi::{airi_render_handle, kind, RenderBackend, TextureRegistry};
pub use frame::{
    BlendMode, DrawCommand, FrameGeometry, RenderFrame, TextureFormat, TexturePayload, Vertex,
};
pub use wire::{render_contract_json, CONTRACT_VERSION};

#[cfg(test)]
mod tdd_w148_tests {
    use super::*;

    #[test]
    fn backend_kind_wire_indices_round_trip_through_reexport() {
        let cases = [
            (BackendKind::Vrm, 0),
            (BackendKind::Spine, 1),
            (BackendKind::Mmd, 2),
            (BackendKind::Live2d, 3),
        ];
        for (kind, wire) in cases {
            assert_eq!(kind.to_wire(), wire);
            assert_eq!(BackendKind::from_wire(wire), Some(kind));
        }
    }

    #[test]
    fn backend_kind_rejects_unknown_wire_indices() {
        assert_eq!(BackendKind::from_wire(-1), None);
        assert_eq!(BackendKind::from_wire(4), None);
        assert_eq!(BackendKind::from_wire(i32::MAX), None);
    }

    #[test]
    fn contract_version_is_exported_and_embedded_in_contract_json() {
        assert_eq!(CONTRACT_VERSION, "1");
        let doc = render_contract_json();
        assert!(doc.contains("\"version\":\"1\""), "contract json: {doc}");
        assert!(
            doc.contains("\"channel_prefix\":\"org.moeru.airi/anima/model/\""),
            "contract json: {doc}"
        );
    }

    #[test]
    fn contract_json_lists_each_frozen_method_once() {
        let doc = render_contract_json();
        for (name, args_fragment) in [
            ("load", "\"args\":[\"path\",\"source\"]"),
            ("setLipSync", "\"args\":[\"handle\",\"weight\"]"),
            (
                "setEmotion",
                "\"args\":[\"handle\",\"tag\",\"kind\",\"intensity\",\"seq\",\"tsMs\"]",
            ),
            ("setAmbientPhase", "\"args\":[\"handle\",\"phase\"]"),
            ("dispose", "\"args\":[\"handle\"]"),
        ] {
            let needle = format!("\"name\":\"{name}\"");
            assert_eq!(doc.matches(&needle).count(), 1, "{name} in: {doc}");
            assert!(doc.contains(args_fragment), "{name} args in: {doc}");
        }
    }

    #[test]
    fn airi_render_handle_reexport_constructs_and_copies() {
        let handle = airi_render_handle {
            id: 42,
            texture_id: 7,
        };
        let copied = handle;
        assert_eq!(copied.id, 42);
        assert_eq!(copied.texture_id, 7);
        assert_eq!(copied, handle);
        assert_ne!(
            copied,
            airi_render_handle {
                id: 42,
                texture_id: 8
            }
        );
    }

    #[test]
    fn kind_module_wire_constants_match_backend_kind() {
        assert_eq!(kind::VRM, BackendKind::Vrm.to_wire());
        assert_eq!(kind::SPINE, BackendKind::Spine.to_wire());
        assert_eq!(kind::MMD, BackendKind::Mmd.to_wire());
        assert_eq!(kind::LIVE2D, BackendKind::Live2d.to_wire());
    }
}
