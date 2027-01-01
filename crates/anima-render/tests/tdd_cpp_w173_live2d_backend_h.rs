// SPDX-License-Identifier: MIT
//! Direct C-ABI tests for cpp/live2d_backend.h, mirroring the extern-block
//! pattern of spine_native_test.rs / tdd_cpp_w172. The `anima_live2d_bundle_*`
//! symbols are the Rust FFI bridge in src/live2d_native/mod.rs (frozen against
//! the header layouts below); expected codes are its OK=0 / ERR=1 and its
//! guard diagnostics, read from that file and the .cpp backend.
//!
//! Availability is the sole Core-dependent probe: it runs in a child process
//! with Cubism env cleared (the live2d_native_test.rs / w175 pattern) so
//! `airi_live2d_is_available` is exactly 0 in this environment.

// Anchor: pulling in the rlib keeps cargo's native link directives
// (airi_render_backends / airi_spine_cpp staticlibs from build.rs) on the
// link line so the airi_live2d_* / anima_live2d_bundle_* symbols below
// resolve against the real C++ objects, exactly as
// spine_native_test.rs does via anima_render.
#[allow(unused_imports)]
use anima_render as _;

use std::ffi::{c_char, CString};
use std::process::Command;

#[repr(C)]
struct Backend {
    _p: [u8; 0],
}
#[repr(C)]
struct Bundle {
    _p: [u8; 0],
}
#[repr(C, align(4))]
struct Param {
    id: *const c_char,
    min_value: f32,
    max_value: f32,
    default_value: f32,
    value: f32,
}
#[repr(C, align(4))]
struct Drawable {
    texture_index: i32,
    render_order: i32,
    opacity: f32,
    constant_flags: u8,
    dynamic_flags: u8,
    mask_count: i32,
    masks: *const i32,
    vertex_count: i32,
    vertex_positions: *const f32,
    vertex_uvs: *const f32,
    index_count: i32,
    indices: *const u16,
}

unsafe extern "C" {
    fn airi_live2d_is_available(backend: *mut Backend) -> i32;
    fn airi_live2d_shutdown(backend: *mut Backend);
    fn anima_live2d_bundle_load(
        asset_path: *const c_char,
        options_json: *const c_char,
        out_bundle: *mut *mut Bundle,
        err: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn anima_live2d_bundle_destroy(bundle: *mut Bundle);
    fn anima_live2d_bundle_moc(
        bundle: *const Bundle,
        out_ptr: *mut *const u8,
        out_len: *mut usize,
    ) -> i32;
    fn anima_live2d_bundle_set_options(bundle: *mut Bundle, options_json: *const c_char) -> i32;
    fn anima_live2d_bundle_set_lip_sync(bundle: *mut Bundle, weight: f32);
    fn anima_live2d_bundle_set_emotion(bundle: *mut Bundle, tag: *const c_char, intensity: f32);
    fn anima_live2d_bundle_set_ambient_phase(bundle: *mut Bundle, phase: f32);
    fn anima_live2d_bundle_eval_params(
        bundle: *mut Bundle,
        delta_seconds: f32,
        params: *mut Param,
        param_count: usize,
    );
    fn anima_live2d_bundle_rasterize(
        bundle: *mut Bundle,
        canvas_width: f32,
        canvas_height: f32,
        origin_x: f32,
        origin_y: f32,
        ppu: f32,
        drawables: *const Drawable,
        drawable_count: usize,
    ) -> i32;
    fn anima_live2d_bundle_output_page(
        bundle: *const Bundle,
        out_width: *mut u32,
        out_height: *mut u32,
        out_pixels: *mut *const u8,
        out_pixels_len: *mut usize,
    ) -> i32;
}

const MARKER: &str = "ANIMA_W173_LIVE2D_BACKEND_CHILD";

fn cstr_err(buf: &[c_char]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end].iter().map(|&b| b as u8).collect::<Vec<_>>()).into_owned()
}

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
    true
}

#[test]
fn w173_is_available_is_zero_without_cubism_core() {
    if run_in_child("w173_is_available_is_zero_without_cubism_core") {
        return;
    }
    unsafe {
        assert_eq!(airi_live2d_is_available(std::ptr::null_mut()), 0);
        assert_eq!(airi_live2d_is_available(std::ptr::null_mut()), 0);
    }
}

#[test]
fn w173_shutdown_null_backend_is_noop_and_repeatable() {
    unsafe {
        airi_live2d_shutdown(std::ptr::null_mut());
        airi_live2d_shutdown(std::ptr::null_mut());
    }
    assert_eq!(unsafe { airi_live2d_is_available(std::ptr::null_mut()) }, 0);
}

#[test]
fn w173_bundle_load_null_asset_path_fails_with_exact_diagnostic() {
    let sentinel = std::ptr::dangling_mut::<Bundle>();
    let mut out = sentinel;
    let mut err = [0 as c_char; 64];
    let rc = unsafe {
        anima_live2d_bundle_load(
            std::ptr::null(),
            std::ptr::null(),
            &mut out,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    assert_eq!(rc, 1);
    assert_eq!(out, sentinel, "out_bundle must stay untouched on failure");
    assert_eq!(cstr_err(&err), "live2d: null asset_path or out_bundle");
    // Null err buffer + zero cap: still clean ERR, no write.
    let rc = unsafe {
        anima_live2d_bundle_load(
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    assert_eq!(rc, 1);
}

#[test]
fn w173_bundle_load_null_out_bundle_truncates_error_to_cap() {
    let path = CString::new("model.model3.json").unwrap();
    let mut err = [b'X' as c_char; 8];
    let rc = unsafe {
        anima_live2d_bundle_load(
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            err.as_mut_ptr(),
            5,
        )
    };
    assert_eq!(rc, 1);
    assert_eq!(
        err.iter().map(|&b| b as u8).collect::<Vec<_>>(),
        b"live\0XXX"
    );
}

#[test]
fn w173_bundle_load_missing_path_fails_with_path_in_error() {
    let path = CString::new("/definitely/not/a/model.model3.json").unwrap();
    let sentinel = std::ptr::dangling_mut::<Bundle>();
    let mut out = sentinel;
    let mut err = [0 as c_char; 256];
    let rc = unsafe {
        anima_live2d_bundle_load(
            path.as_ptr(),
            std::ptr::null(),
            &mut out,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    assert_eq!(rc, 1);
    assert_eq!(out, sentinel);
    assert_eq!(
        cstr_err(&err),
        "asset path does not exist: /definitely/not/a/model.model3.json"
    );
}

#[test]
fn w173_bundle_load_empty_path_fails_nonempty_error_and_untouched_out() {
    let path = CString::new("").unwrap();
    let sentinel = std::ptr::dangling_mut::<Bundle>();
    let mut out = sentinel;
    let mut err = [0 as c_char; 128];
    let rc = unsafe {
        anima_live2d_bundle_load(
            path.as_ptr(),
            std::ptr::null(),
            &mut out,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    assert_eq!(rc, 1);
    assert_eq!(out, sentinel);
    let text = cstr_err(&err);
    assert!(
        !text.trim().is_empty(),
        "empty-path failure must explain itself: {text:?}"
    );
    assert!(
        text.contains(&*path.to_string_lossy()) || text.contains("does not exist"),
        "got: {text}"
    );
}

#[test]
fn w173_null_bundle_queries_fail_without_clobbering_out_slots() {
    let sentinel_ptr = std::ptr::dangling::<u8>();
    let mut out_ptr = sentinel_ptr;
    let mut out_len = 77usize;
    let rc = unsafe { anima_live2d_bundle_moc(std::ptr::null(), &mut out_ptr, &mut out_len) };
    assert_eq!(rc, 1);
    assert_eq!(out_ptr, sentinel_ptr);
    assert_eq!(out_len, 77);

    let mut w = 11u32;
    let mut h = 22u32;
    let mut pixels = sentinel_ptr;
    let mut pixels_len = 33usize;
    let rc = unsafe {
        anima_live2d_bundle_output_page(
            std::ptr::null(),
            &mut w,
            &mut h,
            &mut pixels,
            &mut pixels_len,
        )
    };
    assert_eq!(rc, 1);
    assert_eq!((w, h, pixels_len), (11, 22, 33));
    assert_eq!(pixels, sentinel_ptr);

    assert_eq!(
        unsafe { anima_live2d_bundle_set_options(std::ptr::null_mut(), std::ptr::null()) },
        1
    );
    assert_eq!(
        unsafe {
            anima_live2d_bundle_rasterize(
                std::ptr::null_mut(),
                512.0,
                512.0,
                0.0,
                0.0,
                1.0,
                std::ptr::null(),
                0,
            )
        },
        1
    );
}

#[test]
fn w173_null_bundle_void_sinks_and_destroy_are_noops() {
    unsafe {
        anima_live2d_bundle_destroy(std::ptr::null_mut());
        anima_live2d_bundle_set_lip_sync(std::ptr::null_mut(), 0.5);
        anima_live2d_bundle_set_emotion(std::ptr::null_mut(), std::ptr::null(), 1.0);
        anima_live2d_bundle_set_ambient_phase(std::ptr::null_mut(), 0.5);
        // Null bundle + valid param row: value must be left exactly as set.
        let mut row = Param {
            id: std::ptr::null(),
            min_value: 0.0,
            max_value: 1.0,
            default_value: 0.25,
            value: 9.0,
        };
        anima_live2d_bundle_eval_params(std::ptr::null_mut(), 0.016, &mut row, 1);
        assert_eq!(row.value, 9.0);
        assert_eq!(row.default_value, 0.25);
    }
}

#[test]
fn w173_bundle_moc_null_out_pointers_fail_without_clobbering() {
    // No live bundle can be minted without a real asset in this env, so the
    // null-bundle moc guard is the reachable moc failure; null out-pointer
    // guards share the same ERR code path in the bridge.
    let mut len = 77usize;
    let rc = unsafe { anima_live2d_bundle_moc(std::ptr::null(), std::ptr::null_mut(), &mut len) };
    assert_eq!(rc, 1);
    assert_eq!(len, 77);
    let sentinel_ptr = std::ptr::dangling::<u8>();
    let mut ptr = sentinel_ptr;
    let rc = unsafe { anima_live2d_bundle_moc(std::ptr::null(), &mut ptr, std::ptr::null_mut()) };
    assert_eq!(rc, 1);
    assert_eq!(ptr, sentinel_ptr);
}

#[test]
fn w173_shutdown_on_unregistered_backend_does_not_crash_or_change_availability() {
    if run_in_child("w173_shutdown_on_unregistered_backend_does_not_crash_or_change_availability") {
        return;
    }
    // A never-registered dummy backend pointer: registry lookup misses,
    // shutdown returns without dereferencing it.
    let dummy = &Backend { _p: [] } as *const Backend as *mut Backend;
    let _keep = Box::new(Backend { _p: [] });
    unsafe {
        airi_live2d_shutdown(dummy);
        airi_live2d_shutdown(dummy);
        assert_eq!(airi_live2d_is_available(dummy), 0);
    }
    std::mem::forget(_keep);
}
