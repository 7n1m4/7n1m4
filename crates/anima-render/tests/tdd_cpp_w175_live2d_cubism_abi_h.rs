// SPDX-License-Identifier: MIT
//! CubismCoreApi (cpp/live2d_cubism_abi.h) observable through Rust:
//! with no Core resolvable (`candidatePath()` empty -> `resolve()` false,
//! `loaded()==false`), the frozen-contract Live2D backend is unavailable
//! and every load fails loudly with the no-Core error, minting nothing.
//! Each test re-runs itself in a child with Cubism env cleared + bundled
//! lookup disabled, so the C++ `resolve()` env re-read is isolated.

use std::ffi::c_void;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::contract::{kind, RenderBackend, TextureRegistry};

const MARKER: &str = "ANIMA_W175_CUBISM_ABI_CHILD";
const NO_CORE: &str = "Cubism Core not present";

struct State {
    next: AtomicU32,
    released: AtomicU32,
}

unsafe extern "C" fn register(ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    (*(ctx as *const State)).next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release(ctx: *mut c_void, _id: u32) {
    (*(ctx as *const State)).released.fetch_add(1, Ordering::SeqCst);
}

fn make_backend() -> (RenderBackend, *mut State) {
    let state = Box::into_raw(Box::new(State {
        next: AtomicU32::new(1),
        released: AtomicU32::new(0),
    })) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    (RenderBackend::create(kind::LIVE2D, registry), state as *mut State)
}

fn cleanup(backend: RenderBackend, state: *mut State) {
    drop(backend);
    unsafe { drop(Box::from_raw(state)) };
}

fn minted(state: *mut State) -> u32 {
    unsafe { &*state }.next.load(Ordering::SeqCst) - 1
}

/// Parent: spawn this exact test in a child with no resolvable Core.
/// Returns true when handled by the parent; child runs the real body.
fn run_in_child(test_name: &str) -> bool {
    if std::env::var_os(MARKER).is_some() {
        return false;
    }
    let dir = tempfile::tempdir().unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env(MARKER, "1")
        .env("HOME", dir.path())
        .env("XDG_DATA_HOME", dir.path())
        .env("AIRI_CUBISM_CORE_LIB", "")
        .env("AIRI_CUBISM_NATIVE_DIR", "")
        .env("AIRI_CUBISM_DISABLE_BUNDLED_LOOKUP", "1")
        .status()
        .expect("spawn child test process");
    assert!(status.success(), "child {test_name} failed: {status}");
    let _ = Path::new(".");
    true
}

#[test]
fn w175_availability_is_false_and_stable_without_core() {
    if run_in_child("w175_availability_is_false_and_stable_without_core") {
        return;
    }
    let (backend, state) = make_backend();
    assert!(!backend.is_available(), "first check must be unavailable");
    assert!(!backend.is_available(), "second check must be unavailable");
    assert!(!backend.is_available(), "third check must be unavailable");
    assert_eq!(minted(state), 0, "availability probe must mint nothing");
    cleanup(backend, state);
}

#[test]
fn w175_load_nonexistent_fails_with_stable_no_core_error() {
    if run_in_child("w175_load_nonexistent_fails_with_stable_no_core_error") {
        return;
    }
    let (mut backend, state) = make_backend();
    assert!(!backend.is_available());
    let e1 = backend.load("/definitely/not/a/model.model3.json").unwrap_err().to_string();
    let e2 = backend.load("/definitely/not/a/model.model3.json").unwrap_err().to_string();
    assert!(e1.contains(NO_CORE), "expected no-Core failure, got: {e1}");
    assert_eq!(e1, e2, "repeated load failures must be identical");
    assert!(!e1.trim().is_empty());
    assert_eq!(minted(state), 0, "failed load must mint no textures");
    cleanup(backend, state);
}

#[test]
fn w175_load_empty_and_options_empty_fail_with_no_core_error() {
    if run_in_child("w175_load_empty_and_options_empty_fail_with_no_core_error") {
        return;
    }
    let (mut backend, state) = make_backend();
    let e1 = backend.load("").unwrap_err().to_string();
    let e2 = backend.load_with_options("", Some("{}")).unwrap_err().to_string();
    let e3 = backend.load("/nonexistent/model.zip").unwrap_err().to_string();
    for (label, e) in [("empty path", &e1), ("empty+options", &e2), ("zip path", &e3)] {
        assert!(e.contains(NO_CORE), "{label}: expected no-Core failure, got: {e}");
        assert!(!e.trim().is_empty(), "{label}: error must be non-empty");
    }
    assert_eq!(minted(state), 0);
    cleanup(backend, state);
}

#[test]
fn w175_availability_stays_false_after_failed_loads() {
    if run_in_child("w175_availability_stays_false_after_failed_loads") {
        return;
    }
    let (mut backend, state) = make_backend();
    for path in ["/nonexistent/a.model3.json", "", "/nonexistent/b.zip"] {
        let err = backend.load(path).unwrap_err().to_string();
        assert!(err.contains(NO_CORE), "path {path:?}: got {err}");
        assert!(!backend.is_available(), "must stay unavailable after load of {path:?}");
    }
    assert_eq!(minted(state), 0, "no failed load may mint a texture");
    assert_eq!(unsafe { &*state }.released.load(Ordering::SeqCst), 0);
    cleanup(backend, state);
}

#[test]
fn w175_two_backends_both_unavailable_and_fail_identically() {
    if run_in_child("w175_two_backends_both_unavailable_and_fail_identically") {
        return;
    }
    let (mut b1, s1) = make_backend();
    let (mut b2, s2) = make_backend();
    assert!(!b1.is_available() && !b2.is_available());
    let e1 = b1.load("/nonexistent/model.model3.json").unwrap_err().to_string();
    let e2 = b2.load("/nonexistent/model.model3.json").unwrap_err().to_string();
    assert!(e1.contains(NO_CORE), "got: {e1}");
    assert_eq!(e1, e2, "independent backends must report the same no-Core error");
    assert_eq!(minted(s1), 0);
    assert_eq!(minted(s2), 0);
    cleanup(b1, s1);
    cleanup(b2, s2);
}
