// SPDX-License-Identifier: MIT
//! End-to-end test of the frozen render/texture contract (C ABI + Rust wrapper)
//! for the surviving VRM backend.
//!
//! The removed 2D/MMD kinds keep their frozen wire slots but are no longer
//! created: reserved kinds are rejected before the C ABI is reached, and the
//! Inochi2D kind has no C++ renderer (the CPU driver lives in Rust).

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::contract::{airi_render_handle, kind, RenderBackend, TextureRegistry};

/// Platform texture registry state: mints monotonic ids, counts releases.
struct RegistryState {
    next: AtomicU32,
    released: AtomicU32,
}

unsafe extern "C" fn register(ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    let state = &*(ctx as *const RegistryState);
    state.next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release(ctx: *mut c_void, _id: u32) {
    let state = &*(ctx as *const RegistryState);
    state.released.fetch_add(1, Ordering::SeqCst);
}

/// Fresh backend + registry state for `kind`; reclaim the state box with
/// [`reclaim_state`] after dropping the backend.
fn make_backend(kind: i32) -> (RenderBackend, *mut RegistryState) {
    let state = Box::into_raw(Box::new(RegistryState {
        next: AtomicU32::new(1),
        released: AtomicU32::new(0),
    })) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    (
        RenderBackend::create(kind, registry),
        state as *mut RegistryState,
    )
}

fn reclaim_state(state: *mut RegistryState) {
    unsafe { drop(Box::from_raw(state)) };
}

/// Textures minted so far (`next` starts at 1 and only ever increments).
fn minted_count(state: *mut RegistryState) -> u32 {
    unsafe { &*state }.next.load(Ordering::SeqCst) - 1
}

fn released_count(state: *mut RegistryState) -> u32 {
    unsafe { &*state }.released.load(Ordering::SeqCst)
}

#[test]
fn contract_rejects_reserved_kinds_before_the_c_abi() {
    // 1-3 are reserved and never reused, so a reserved kind must fail loudly
    // instead of being created as a VRM fallback.
    for reserved in [1, 2, 3] {
        let probe = Box::into_raw(Box::new(RegistryState {
            next: AtomicU32::new(1),
            released: AtomicU32::new(0),
        })) as *mut c_void;
        let registry = TextureRegistry::new(register, release, probe);
        let err = RenderBackend::try_create(reserved, registry)
            .err()
            .expect("reserved kind must not create a backend");
        assert!(
            err.to_string().contains("unsupported model kind"),
            "unexpected error for {reserved}: {err}"
        );
        reclaim_state(probe as *mut RegistryState);
    }
}

#[test]
fn inochi2d_kind_has_no_cpp_backend_and_fails_loudly() {
    let (mut backend, state) = make_backend(kind::INOCHI2D);
    let err = backend.load("/nonexistent").unwrap_err().to_string();
    assert!(err.contains("no native backend"), "unexpected: {err}");
    assert!(!backend.is_available());
    drop(backend);
    reclaim_state(state);
}

#[test]
fn is_available_reports_vrm_available_and_other_kinds_unavailable() {
    let (backend, state) = make_backend(kind::VRM);
    assert!(
        backend.is_available(),
        "VRM native renderer must be compiled in"
    );
    drop(backend);
    reclaim_state(state);

    for reserved in [1, 2, 3, 99] {
        let state = Box::into_raw(Box::new(RegistryState {
            next: AtomicU32::new(1),
            released: AtomicU32::new(0),
        })) as *mut c_void;
        let registry = TextureRegistry::new(register, release, state);
        assert!(
            RenderBackend::try_create(reserved, registry).is_err(),
            "kind {reserved} must report unavailable"
        );
        reclaim_state(state as *mut RegistryState);
    }
}

#[test]
fn set_options_valid_handle_ok_invalid_handle_errors_loudly() {
    let (mut backend, state) = make_backend(kind::VRM);
    let bogus = airi_render_handle {
        id: 999999,
        texture_id: 0,
    };
    let err = backend
        .set_options(bogus, r#"{"renderScale":0.5}"#)
        .unwrap_err()
        .to_string();
    assert!(
        err.to_lowercase().contains("unknown handle"),
        "unexpected error: {err}"
    );
    drop(backend);
    reclaim_state(state);
}

#[test]
fn vrm_set_options_on_loaded_model_is_ok_noop() {
    mod minimal_vrm {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/minimal_vrm.rs"
        ));
    }

    let fixture = minimal_vrm::expression_fixture();
    let (mut backend, state) = make_backend(kind::VRM);
    let handle = backend
        .load(fixture.path().to_str().unwrap())
        .expect("synthetic VRM fixture should load");
    let mut baseline = Vec::new();
    let size = backend
        .render_rgba_into(handle, 0.0, &mut baseline)
        .expect("render before setting options");
    assert_eq!(size, (512, 512));
    assert_eq!(baseline.len(), 512 * 512 * 4);
    // The fitted triangle covers the lower-left half, below the diagonal.
    assert_eq!(baseline[(384 * 512 + 128) * 4 + 3], 255);
    assert_eq!(baseline[(128 * 512 + 384) * 4 + 3], 0);
    let minted = minted_count(state);
    assert!(minted >= 1, "VRM load mints output textures");
    assert_eq!(released_count(state), 0);

    let mut output = Vec::new();
    for options in [r#"{"renderScale":0.5}"#, ""] {
        backend
            .set_options(handle, options)
            .expect("VRM accepts unsupported options on a live handle");
        output.clear();
        let updated = backend
            .render_rgba_into(handle, 0.0, &mut output)
            .expect("render after setting options");
        assert_eq!(updated, size, "options: {options:?}");
        assert!(output == baseline, "VRM pixels changed for {options:?}");
        assert_eq!(minted_count(state), minted);
        assert_eq!(released_count(state), 0);
    }
    backend.dispose(handle).expect("dispose VRM");
    backend.dispose(handle).expect("VRM dispose is idempotent");
    assert_eq!(minted_count(state), minted);
    assert_eq!(
        minted,
        released_count(state),
        "VRM dispose must release every minted texture exactly once"
    );
    drop(backend);
    reclaim_state(state);
}
