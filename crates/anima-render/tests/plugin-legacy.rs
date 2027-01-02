// SPDX-License-Identifier: MIT
//! Behavioral coverage carried over from the retired Flutter Linux plugin
//! controller tests (`packages/flutter_anima_render/{test,linux/test}`).
//!
//! Those cases drove a fake `PluginController` over the Flutter method
//! channel. The surviving product seam is the in-process render contract
//! (`RenderBackend` -> `cpp/render_contract.cpp` + the VRM backend), so each
//! case here asserts the same lifecycle, handle and sink behavior against the
//! real contract with a deterministic synthetic VRM fixture. Channel-only
//! details (method names, error code strings, maxFps pacing) live in the
//! removed Flutter plugin and are not restated here.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::{airi_render_handle, kind, CueStamp, RenderBackend, TextureRegistry};

#[path = "support/minimal_vrm.rs"]
mod minimal_vrm;

struct RegistryState {
    next: AtomicU32,
    released: AtomicU32,
    last_released: AtomicU32,
}

unsafe extern "C" fn register(ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    let state = &*(ctx as *const RegistryState);
    state.next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release(ctx: *mut c_void, id: u32) {
    let state = &*(ctx as *const RegistryState);
    state.released.fetch_add(1, Ordering::SeqCst);
    state.last_released.store(id, Ordering::SeqCst);
}

unsafe extern "C" fn refuse_register(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    u32::MAX
}

unsafe extern "C" fn noop_release(_ctx: *mut c_void, _id: u32) {}

fn make_backend(kind_id: i32) -> (RenderBackend, *mut RegistryState) {
    let state = Box::into_raw(Box::new(RegistryState {
        next: AtomicU32::new(1),
        released: AtomicU32::new(0),
        last_released: AtomicU32::new(0),
    })) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    (
        RenderBackend::create(kind_id, registry),
        state as *mut RegistryState,
    )
}

fn reclaim_state(state: *mut RegistryState) {
    unsafe { drop(Box::from_raw(state)) };
}

fn minted_count(state: *mut RegistryState) -> u32 {
    unsafe { &*state }.next.load(Ordering::SeqCst) - 1
}

fn released_count(state: *mut RegistryState) -> u32 {
    unsafe { &*state }.released.load(Ordering::SeqCst)
}

fn last_released(state: *mut RegistryState) -> u32 {
    unsafe { &*state }.last_released.load(Ordering::SeqCst)
}

fn load(fixture: &tempfile::NamedTempFile, backend: &mut RenderBackend) -> airi_render_handle {
    backend
        .load(fixture.path().to_str().expect("utf8 fixture path"))
        .expect("synthetic VRM fixture loads")
}

#[test]
fn load_rejects_missing_and_empty_paths_without_minting() {
    let fixture = minimal_vrm::expression_fixture();
    let (mut backend, state) = make_backend(kind::VRM);

    // Missing and empty paths fail loudly with no texture minted or model
    // registered, then a valid fixture still loads and disposes cleanly.
    assert!(backend.load("").is_err(), "empty path must fail");
    assert!(
        backend
            .load("/nonexistent/plugin-legacy/missing.vrm")
            .is_err(),
        "missing path must fail"
    );
    assert!(
        backend.load_with_options("", Some("{}")).is_err(),
        "empty path with options must fail"
    );
    assert_eq!(minted_count(state), 0, "rejected loads mint nothing");
    assert_eq!(released_count(state), 0);

    let handle = load(&fixture, &mut backend);
    assert_ne!(handle.id, 0);
    backend
        .set_lip_sync(handle, 0.5)
        .expect("valid handle works");
    backend.dispose(handle).expect("dispose");
    assert_eq!(minted_count(state), 2);
    assert_eq!(released_count(state), 2);

    drop(backend);
    reclaim_state(state);
}

#[test]
fn unknown_handles_rejected_by_sinks_and_dispose_is_idempotent() {
    let fixture = minimal_vrm::expression_fixture();
    let (mut backend, state) = make_backend(kind::VRM);
    let live = load(&fixture, &mut backend);

    for bogus in [
        airi_render_handle {
            id: 0,
            texture_id: 0,
        },
        airi_render_handle {
            id: 999,
            texture_id: 0,
        },
        airi_render_handle {
            id: u64::MAX,
            texture_id: 0,
        },
    ] {
        assert!(backend.set_lip_sync(bogus, 0.5).is_err(), "{bogus:?}");
        assert!(
            backend
                .set_emotion(bogus, "happy", "expression", 0.5, CueStamp::default())
                .is_err(),
            "{bogus:?}"
        );
        assert!(backend.set_ambient_phase(bogus, 0.5).is_err(), "{bogus:?}");
        assert!(backend.set_options(bogus, "{}").is_err(), "{bogus:?}");
        assert!(backend.pages(bogus).is_err(), "{bogus:?}");
        assert!(backend.render(bogus, 0.0).is_err(), "{bogus:?}");
        // Unknown handles are no-ops on dispose and must not release the
        // live model's texture.
        backend
            .dispose(bogus)
            .expect("dispose unknown is idempotent");
    }
    assert_eq!(released_count(state), 0, "no live texture released");
    backend
        .set_lip_sync(live, 0.25)
        .expect("live handle still works");
    assert_eq!(backend.get_lip_sync(live).expect("readback"), 0.25);
    backend.dispose(live).expect("dispose live");
    assert_eq!(released_count(state), 2);

    drop(backend);
    reclaim_state(state);
}

#[test]
fn failed_loads_never_mint_and_sentinel_texture_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut backend, state) = make_backend(kind::VRM);

    let garbage = dir.path().join("garbage.vrm");
    std::fs::write(&garbage, b"not a vrm").expect("write garbage");
    assert!(
        backend.load(garbage.to_str().expect("utf8 path")).is_err(),
        "failed load fails loudly"
    );
    assert_eq!(minted_count(state), 0);
    assert_eq!(released_count(state), 0);
    assert!(
        backend
            .pages(airi_render_handle {
                id: 1,
                texture_id: 0
            })
            .is_err(),
        "failed load registers no model"
    );

    // The platform's "no texture" sentinel (u32::MAX) is refused instead of
    // attaching an unusable surface.
    let mut refusing = RenderBackend::create(
        kind::VRM,
        TextureRegistry::new(refuse_register, noop_release, std::ptr::null_mut()),
    );
    assert!(
        refusing.register_texture(4, 4).is_err(),
        "u32::MAX sentinel texture must be refused"
    );

    drop(backend);
    reclaim_state(state);
}

#[test]
fn two_backends_isolate_handles_and_disposal() {
    let fixture = minimal_vrm::expression_fixture();
    let (mut view_a, state_a) = make_backend(kind::VRM);
    let (mut view_b, state_b) = make_backend(kind::VRM);

    let a1 = load(&fixture, &mut view_a);
    let b1 = load(&fixture, &mut view_b);
    view_a.set_lip_sync(a1, 0.25).expect("view A cue");
    view_b.set_lip_sync(b1, 0.75).expect("view B cue");
    assert_eq!(view_a.get_lip_sync(a1).expect("A readback"), 0.25);
    assert_eq!(view_b.get_lip_sync(b1).expect("B readback"), 0.75);
    assert_eq!(minted_count(state_a), 2);
    assert_eq!(minted_count(state_b), 2);

    view_a.dispose(a1).expect("dispose A");
    assert_eq!(released_count(state_a), 2);
    assert_eq!(released_count(state_b), 0, "B is untouched");
    assert!(view_b.render(b1, 0.0).is_ok(), "B stays usable");
    assert!(
        view_a.set_lip_sync(a1, 0.5).is_err(),
        "A's disposed handle is unknown"
    );
    view_b.dispose(b1).expect("dispose B");
    assert_eq!(released_count(state_b), 2);

    drop(view_a);
    drop(view_b);
    reclaim_state(state_a);
    reclaim_state(state_b);
}

#[test]
fn repeated_load_unload_cycles_mint_fresh_handles() {
    let fixture = minimal_vrm::expression_fixture();
    let (mut backend, state) = make_backend(kind::VRM);

    let mut handles = Vec::new();
    for _ in 0..5 {
        handles.push(load(&fixture, &mut backend));
    }
    for (i, a) in handles.iter().enumerate() {
        for b in &handles[i + 1..] {
            assert_ne!(a.id, b.id, "each cycle mints a fresh handle id");
            assert_ne!(a.texture_id, b.texture_id);
        }
    }
    assert_eq!(minted_count(state), 10);

    for handle in &handles {
        backend.dispose(*handle).expect("dispose each model");
        assert!(backend.render(*handle, 0.0).is_err());
    }
    assert_eq!(released_count(state), 10, "every model released once");

    // Loading again after the cycles still works.
    let fresh = load(&fixture, &mut backend);
    assert!(!handles.iter().any(|h| h.id == fresh.id));
    backend.dispose(fresh).expect("dispose fresh");
    assert_eq!(released_count(state), 12);

    drop(backend);
    reclaim_state(state);
}

#[test]
fn cue_burst_survives_dispose_of_other_models() {
    let fixture = minimal_vrm::expression_fixture();
    let (mut backend, state) = make_backend(kind::VRM);

    let models: Vec<_> = (0..4).map(|_| load(&fixture, &mut backend)).collect();
    for (i, &handle) in models.iter().enumerate() {
        backend
            .set_lip_sync(handle, 0.25 * (i as f32 + 1.0))
            .expect("lip sync cue");
        backend
            .set_emotion(
                handle,
                &format!("tag{i}"),
                "expression",
                0.5,
                CueStamp {
                    seq: i as u64,
                    ts_ms: 1000 + i as i64,
                },
            )
            .expect("emotion cue");
        backend
            .set_ambient_phase(handle, 0.1 * (i as f32 + 1.0))
            .expect("ambient cue");
    }

    backend.dispose(models[0]).expect("dispose first");
    backend.dispose(models[3]).expect("dispose last");
    assert!(
        backend.set_lip_sync(models[0], 0.5).is_err(),
        "disposed model rejects cues"
    );
    assert!(
        backend.set_ambient_phase(models[3], 0.5).is_err(),
        "disposed model rejects cues"
    );
    for &handle in &models[1..3] {
        backend
            .set_lip_sync(handle, 0.4)
            .expect("surviving model accepts lip sync");
        backend
            .set_ambient_phase(handle, 0.3)
            .expect("surviving model accepts phase");
    }
    backend.dispose(models[1]).expect("dispose survivor");
    backend.dispose(models[2]).expect("dispose survivor");
    assert_eq!(minted_count(state), 8);
    assert_eq!(released_count(state), 8);

    drop(backend);
    reclaim_state(state);
}

#[test]
fn failed_load_leaves_backend_usable_for_later_load_and_cues() {
    let fixture = minimal_vrm::expression_fixture();
    let (mut backend, state) = make_backend(kind::VRM);

    assert!(
        backend
            .load("/nonexistent/plugin-legacy/missing.vrm")
            .is_err(),
        "missing model fails loudly"
    );
    assert_eq!(minted_count(state), 0);
    assert_eq!(released_count(state), 0);

    let handle = load(&fixture, &mut backend);
    assert!(
        backend
            .load("/nonexistent/plugin-legacy/missing-second.vrm")
            .is_err(),
        "failed second load fails loudly"
    );
    assert_eq!(minted_count(state), 2, "failed second load mints nothing");
    assert_eq!(released_count(state), 0, "surviving model is not released");
    backend
        .set_lip_sync(handle, 0.25)
        .expect("surviving model accepts cues after failed second load");
    backend
        .set_options(handle, r#"{"renderScale":0.5}"#)
        .expect("options recover after failed load");
    let pages = backend.pages(handle).expect("pages after options");
    assert!(!pages.is_empty(), "a loaded VRM reports its pages");
    backend
        .set_ambient_phase(handle, 0.5)
        .expect("cues recover after failed load");
    assert_eq!(backend.get_ambient_phase(handle).expect("readback"), 0.5);
    backend.dispose(handle).expect("dispose");
    assert_eq!(minted_count(state), 2);
    assert_eq!(released_count(state), 2);

    let survivor = load(&fixture, &mut backend);
    assert_ne!(survivor.id, handle.id);
    assert_eq!(minted_count(state), 4);
    drop(backend);
    assert_eq!(
        released_count(state),
        4,
        "drop releases the surviving model once"
    );
    reclaim_state(state);
}

#[test]
fn sixteen_handles_dispose_independently() {
    let fixture = minimal_vrm::expression_fixture();
    let (mut backend, state) = make_backend(kind::VRM);

    let handles: Vec<_> = (0..16).map(|_| load(&fixture, &mut backend)).collect();
    let ids: std::collections::HashSet<u64> = handles.iter().map(|h| h.id).collect();
    assert_eq!(ids.len(), 16, "sixteen distinct handle ids");
    assert_eq!(minted_count(state), 32);
    for handle in &handles {
        assert_ne!(handle.texture_id, 0);
    }

    for (i, handle) in handles.iter().enumerate() {
        backend.dispose(*handle).expect("dispose each model");
        assert_eq!(released_count(state), (i + 1) as u32 * 2);
        assert_eq!(last_released(state), handle.texture_id);
        backend
            .dispose(*handle)
            .expect("repeated dispose is idempotent");
        assert_eq!(
            released_count(state),
            (i + 1) as u32 * 2,
            "repeated dispose releases nothing"
        );
    }

    drop(backend);
    reclaim_state(state);
}

#[test]
fn multi_model_lifecycle_removes_only_target() {
    let fixture = minimal_vrm::expression_fixture();
    let (mut backend, state) = make_backend(kind::VRM);

    let a = load(&fixture, &mut backend);
    let b = load(&fixture, &mut backend);
    let c = load(&fixture, &mut backend);
    assert_ne!(a.id, b.id);
    assert_ne!(b.id, c.id);
    assert_eq!(minted_count(state), 6);

    backend.dispose(b).expect("dispose middle model");
    assert_eq!(released_count(state), 2);
    assert_eq!(last_released(state), b.texture_id);
    assert!(backend.render(a, 0.0).is_ok(), "A remains usable");
    assert!(backend.render(c, 0.0).is_ok(), "C remains usable");
    assert!(backend.render(b, 0.0).is_err(), "B is gone");

    // Dropping the backend releases the two survivors exactly once.
    drop(backend);
    assert_eq!(released_count(state), 6);
    reclaim_state(state);
}
