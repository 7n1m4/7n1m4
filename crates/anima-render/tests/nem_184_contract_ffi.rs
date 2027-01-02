// SPDX-License-Identifier: MIT
//! Deterministic edge-case integration tests for `crates/anima-render/src/contract/ffi.rs`.
//!
//! Only the exact public exports of `anima_render` are exercised:
//! `TextureRegistry`, `RenderBackend`, `airi_render_handle`, `kind`, plus the
//! repr(C) contract types reachable through `anima_render::contract::ffi`.
//! No private internals and no per-OS modules are referenced.
//!
//! Edge cases covered: null/invalid handles, buffer sizing, error codes, and
//! zero dimensions. `unsafe` is confined to the C-style callback trampolines
//! required by the texture registry.

use std::ffi::c_void;

use anima_render::{
    airi_render_handle, kind, BackendKind, CueStamp, RenderBackend, TextureRegistry,
};

/// A stub texture registry whose callbacks never refuse and never return
/// `u32::MAX`. Its `ctx` is null because the stubs do not touch platform state.
fn stub_registry() -> TextureRegistry {
    TextureRegistry::new(counting_register, counting_release, std::ptr::null_mut())
}

unsafe extern "C" fn counting_register(_ctx: *mut c_void, _width: u32, _height: u32) -> u32 {
    1
}

unsafe extern "C" fn counting_release(_ctx: *mut c_void, _texture_id: u32) {}

/// A handle that can never correspond to a loaded model in a fresh backend.
fn bogus_handle() -> airi_render_handle {
    airi_render_handle {
        id: u64::MAX,
        texture_id: 0,
    }
}

#[test]
fn register_texture_zero_dimensions_mints_id() {
    #[derive(Debug, PartialEq)]
    enum Event {
        Register(u32, u32),
        Release(u32),
    }

    unsafe extern "C" fn register(ctx: *mut c_void, width: u32, height: u32) -> u32 {
        // SAFETY: Only synchronous callbacks access the trace until the backend drops.
        let events = unsafe { &mut *ctx.cast::<Vec<Event>>() };
        let id = if events.is_empty() { 41 } else { 79 };
        events.push(Event::Register(width, height));
        id
    }

    unsafe extern "C" fn release(ctx: *mut c_void, id: u32) {
        // SAFETY: The same test-owned trace remains live through backend destruction.
        let events = unsafe { &mut *ctx.cast::<Vec<Event>>() };
        events.push(Event::Release(id));
    }

    let mut events = Vec::<Event>::with_capacity(4);
    let registry = TextureRegistry::new(register, release, std::ptr::from_mut(&mut events).cast());
    let mut backend = RenderBackend::create(kind::VRM, registry);
    let id = backend
        .register_texture(0, 0)
        .expect("a 0x0 page must still mint a texture id");
    assert_ne!(
        id,
        u32::MAX,
        "platform must not refuse a zero-dimension page"
    );
    let next = backend
        .register_texture(37, 19)
        .expect("a subsequent nonzero page must still register");
    assert_eq!((id, next), (41, 79));
    backend.release_texture(id).expect("release the 0x0 page");
    backend
        .release_texture(next)
        .expect("release the next page");
    drop(backend);
    assert_eq!(
        events,
        [
            Event::Register(0, 0),
            Event::Register(37, 19),
            Event::Release(41),
            Event::Release(79),
        ]
    );
}

#[test]
fn release_texture_never_fails_even_for_unknown_id() {
    #[derive(Debug, PartialEq)]
    enum Event {
        Register(u32, u32, u32),
        Release(u32),
    }

    unsafe extern "C" fn register(ctx: *mut c_void, width: u32, height: u32) -> u32 {
        // SAFETY: The test owns the trace and callbacks run synchronously.
        let events = unsafe { &mut *ctx.cast::<Vec<Event>>() };
        events.push(Event::Register(width, height, 57));
        57
    }

    unsafe extern "C" fn release(ctx: *mut c_void, id: u32) {
        // SAFETY: The same trace remains live through backend destruction.
        let events = unsafe { &mut *ctx.cast::<Vec<Event>>() };
        events.push(Event::Release(id));
    }

    let mut events = Vec::<Event>::with_capacity(3);
    let registry = TextureRegistry::new(register, release, std::ptr::from_mut(&mut events).cast());
    let mut backend = RenderBackend::create(kind::VRM, registry);
    let known = backend.register_texture(32, 16).expect("register texture");
    assert_eq!(known, 57);
    backend
        .release_texture(u32::MAX)
        .expect("release must not fail for an unknown texture id");
    let expected = [
        Event::Register(32, 16, 57),
        Event::Release(u32::MAX),
        Event::Release(57),
    ];
    assert_eq!(events, expected[..2]);
    backend
        .release_texture(known)
        .expect("release known texture");
    assert_eq!(events, expected);
    drop(backend);
    assert_eq!(events, expected);
}

#[test]
fn mutating_ops_on_unknown_handle_return_error_codes() {
    let mut backend = RenderBackend::create(kind::VRM, stub_registry());
    let h = bogus_handle();
    assert!(
        backend.set_options(h, "{}").is_err(),
        "set_options on unknown handle must fail"
    );
    assert!(
        backend.set_lip_sync(h, 0.5).is_err(),
        "set_lip_sync on unknown handle must fail"
    );
    assert!(
        backend
            .set_emotion(h, "happy", "emotion", 0.5, CueStamp::default())
            .is_err(),
        "set_emotion on unknown handle must fail"
    );
    assert!(
        backend.set_ambient_phase(h, 0.5).is_err(),
        "set_ambient_phase on unknown handle must fail"
    );
}

#[test]
fn query_ops_on_unknown_handle_return_error_codes() {
    let mut backend = RenderBackend::create(kind::VRM, stub_registry());
    let h = bogus_handle();
    assert!(
        backend.get_lip_sync(h).is_err(),
        "get_lip_sync on unknown handle must fail"
    );
    assert!(
        backend.get_emotion(h).is_err(),
        "get_emotion on unknown handle must fail"
    );
    assert!(
        backend.get_ambient_phase(h).is_err(),
        "get_ambient_phase on unknown handle must fail"
    );
    assert!(
        backend.pages(h).is_err(),
        "pages on unknown handle must fail"
    );
    assert!(
        backend.render(h, 1.0 / 60.0).is_err(),
        "render on unknown handle must fail"
    );
}

#[test]
fn dispose_unknown_handle_is_idempotent_ok() {
    let mut backend = RenderBackend::create(kind::VRM, stub_registry());
    assert!(
        backend.dispose(bogus_handle()).is_ok(),
        "dispose of an unknown handle must be idempotent Ok"
    );
}

#[test]
fn load_nonexistent_path_returns_error() {
    let mut backend = RenderBackend::create(kind::VRM, stub_registry());
    assert!(
        backend.load("/nonexistent/model.vrm").is_err(),
        "loading a missing model must fail"
    );
}

#[test]
fn inochi2d_has_no_cpp_backend_and_reserved_kinds_are_never_created() {
    let backend = RenderBackend::create(kind::INOCHI2D, stub_registry());
    assert!(
        !backend.is_available(),
        "Inochi2D is served by the Rust CPU driver, not the C ABI"
    );
    for reserved in [1, 2, 3] {
        assert!(
            RenderBackend::try_create(reserved, stub_registry()).is_err(),
            "reserved kind {reserved} must be rejected, never aliased to VRM"
        );
    }
}

#[test]
fn kind_constants_match_backend_kind() {
    assert_eq!(kind::VRM, 0);
    assert_eq!(kind::INOCHI2D, 4);
    assert_eq!(BackendKind::from_wire(kind::VRM), Some(BackendKind::Vrm));
    assert_eq!(
        BackendKind::from_wire(kind::INOCHI2D),
        Some(BackendKind::Inochi2D)
    );
    for reserved in [1, 2, 3, 5] {
        assert_eq!(BackendKind::from_wire(reserved), None);
    }
}

#[test]
fn zero_initialized_contract_types() {
    let h = airi_render_handle {
        id: 0,
        texture_id: 0,
    };
    assert_eq!(h.id, 0);
    assert_eq!(h.texture_id, 0);

    let v = anima_render::contract::ffi::airi_render_vertex::default();
    assert_eq!((v.x, v.y, v.z, v.u, v.v), (0.0, 0.0, 0.0, 0.0, 0.0));

    let d = anima_render::contract::ffi::airi_render_draw::default();
    assert_eq!(
        (
            d.page,
            d.blend,
            d.alpha,
            d.vertex_offset,
            d.vertex_count,
            d.index_offset,
            d.index_count
        ),
        (0, 0, 0.0, 0, 0, 0, 0)
    );
}
