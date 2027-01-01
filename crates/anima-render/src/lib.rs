// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! AIRI's renderer crate: VRM/Spine/MMD parsing and native backends
//! behind the frozen C ABI in [`contract::ffi`], consumed by the
//! Flutter app's native plugin.

pub mod bundle;
pub mod contract;
pub mod live2d_native;
pub mod mmd_native;
pub mod motion_mixer;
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

#[cfg(test)]
mod tdd_w146_tests {
    use std::ffi::c_void;

    unsafe extern "C" fn fake_register(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
        0
    }
    unsafe extern "C" fn fake_release(_ctx: *mut c_void, _id: u32) {}

    #[test]
    fn backend_kind_wire_roundtrip_all_variants() {
        for (k, wire) in [
            (crate::BackendKind::Vrm, 0),
            (crate::BackendKind::Spine, 1),
            (crate::BackendKind::Mmd, 2),
            (crate::BackendKind::Live2d, 3),
        ] {
            assert_eq!(k.to_wire(), wire);
            assert_eq!(crate::BackendKind::from_wire(wire), Some(k));
            // Re-export resolves to same type as canonical contract path.
            let via_contract: crate::contract::backend::BackendKind = k;
            assert_eq!(via_contract, k);
        }
    }

    #[test]
    fn backend_kind_from_wire_rejects_unknown() {
        assert_eq!(crate::BackendKind::from_wire(-1), None);
        assert_eq!(crate::BackendKind::from_wire(4), None);
        assert_eq!(crate::BackendKind::from_wire(i32::MAX), None);
    }

    #[test]
    fn blend_mode_wire_fallback_and_roundtrip() {
        assert_eq!(crate::BlendMode::from_wire(0), crate::BlendMode::Normal);
        assert_eq!(crate::BlendMode::from_wire(1), crate::BlendMode::Additive);
        assert_eq!(crate::BlendMode::from_wire(2), crate::BlendMode::Multiply);
        assert_eq!(crate::BlendMode::from_wire(3), crate::BlendMode::Screen);
        for b in [
            crate::BlendMode::Normal,
            crate::BlendMode::Additive,
            crate::BlendMode::Multiply,
            crate::BlendMode::Screen,
        ] {
            assert_eq!(crate::BlendMode::from_wire(b.to_wire()), b);
        }
        // Unknown degrades to Normal rather than error/corruption.
        assert_eq!(crate::BlendMode::from_wire(99), crate::BlendMode::Normal);
        assert_eq!(crate::BlendMode::from_wire(-5), crate::BlendMode::Normal);
        assert_eq!(crate::BlendMode::default(), crate::BlendMode::Normal);
    }

    #[test]
    fn contract_version_and_json_reexport_match() {
        assert_eq!(crate::CONTRACT_VERSION, "1");
        let json = crate::render_contract_json();
        assert!(json.contains("\"version\":\"1\""), "json: {json}");
        assert!(json.contains("\"name\":\"load\""), "json: {json}");
        assert!(json.contains("\"name\":\"dispose\""), "json: {json}");
        // Re-exported fn is same fn as canonical path.
        assert_eq!(json, crate::contract::render_contract_json());
    }

    #[test]
    fn texture_registry_constructible_via_root_reexport() {
        #[derive(Default)]
        struct RecordedTextureCalls {
            register_thread: Option<std::thread::ThreadId>,
            release_thread: Option<std::thread::ThreadId>,
            width: Option<u32>,
            height: Option<u32>,
            issued: Vec<u32>,
            released: Vec<u32>,
        }

        unsafe extern "C" fn record_register(ctx: *mut c_void, width: u32, height: u32) -> u32 {
            if ctx.is_null() {
                return u32::MAX;
            }
            let recorded = unsafe { &*(ctx.cast::<std::sync::Mutex<RecordedTextureCalls>>()) };
            if let Ok(mut calls) = recorded.lock() {
                calls.register_thread = Some(std::thread::current().id());
                calls.width = Some(width);
                calls.height = Some(height);
                calls.issued.push(7);
                7
            } else {
                u32::MAX
            }
        }

        unsafe extern "C" fn record_release(ctx: *mut c_void, id: u32) {
            if ctx.is_null() {
                return;
            }
            let recorded = unsafe { &*(ctx.cast::<std::sync::Mutex<RecordedTextureCalls>>()) };
            if let Ok(mut calls) = recorded.lock() {
                calls.release_thread = Some(std::thread::current().id());
                calls.released.push(id);
            }
        }

        let registry: crate::TextureRegistry =
            crate::TextureRegistry::new(fake_register, fake_release, std::ptr::null_mut());
        // Send bound required for cross-thread handoff to render thread.
        fn assert_send<T: Send>(_: &T) {}
        assert_send(&registry);

        // Separate recording registry: callbacks run on the worker that owns
        // the backend, and the exact issued id is released exactly once.
        let parent = std::thread::current().id();
        let recorded = std::sync::Mutex::new(RecordedTextureCalls::default());
        let ctx = std::ptr::from_ref(&recorded).cast_mut().cast::<c_void>();
        let recording = crate::TextureRegistry::new(record_register, record_release, ctx);
        let worker = std::thread::scope(|scope| {
            let recording = recording;
            scope
                .spawn(move || {
                    let worker = std::thread::current().id();
                    let mut backend = crate::RenderBackend::create(crate::kind::VRM, recording);
                    let id = backend
                        .register_texture(64, 32)
                        .expect("worker register_texture");
                    backend.release_texture(id).expect("worker release_texture");
                    drop(backend);
                    worker
                })
                .join()
                .expect("worker panicked")
        });

        let calls = recorded.lock().expect("recording lock");
        assert_ne!(worker, parent, "worker must differ from parent thread");
        assert_eq!(
            calls.register_thread,
            Some(worker),
            "register ran on worker"
        );
        assert_eq!(calls.release_thread, Some(worker), "release ran on worker");
        assert_eq!((calls.width, calls.height), (Some(64), Some(32)));
        assert_eq!(calls.issued, vec![7], "one texture registered");
        assert_eq!(calls.released, vec![7], "issued id released exactly once");
    }

    #[test]
    fn frame_types_defaults_and_payload_constructible_via_reexports() {
        assert_eq!(crate::TextureFormat::default(), crate::TextureFormat::Rgba8);
        let stamp = crate::CueStamp::default();
        assert_eq!((stamp.seq, stamp.ts_ms), (0, 0));
        let payload = crate::TexturePayload {
            name: "atlas".to_owned(),
            width: 2,
            height: 1,
            format: crate::TextureFormat::Rgba8,
            premultiplied_alpha: true,
            pixels: vec![255u8; 8],
        };
        assert_eq!(
            payload.pixels.len(),
            (payload.width * payload.height * 4) as usize
        );
        let v = crate::Vertex {
            x: 1.0,
            y: 2.0,
            z: 0.0,
            u: 0.5,
            v: 0.25,
        };
        assert_eq!((v.x, v.y, v.u, v.v), (1.0, 2.0, 0.5, 0.25));
        // Frozen kind constants re-exported at crate root agree with BackendKind.
        assert_eq!(crate::kind::VRM, crate::BackendKind::Vrm.to_wire());
        assert_eq!(crate::kind::SPINE, crate::BackendKind::Spine.to_wire());
        assert_eq!(crate::kind::MMD, crate::BackendKind::Mmd.to_wire());
        assert_eq!(crate::kind::LIVE2D, crate::BackendKind::Live2d.to_wire());
        // raster re-export resolves as a module path and constructs.
        let img = crate::raster::Image::new(2, 3);
        assert_eq!((img.width, img.height, img.pixels.len()), (2, 3, 24));
    }
}
