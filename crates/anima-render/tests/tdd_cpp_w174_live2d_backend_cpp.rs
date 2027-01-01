// SPDX-License-Identifier: MIT
//! Guard/FFI tests for `cpp/live2d_backend.cpp` via the frozen C ABI.
//!
//! Covers the null-argument and missing-model paths exactly as written in
//! the C++ guards (`live2dFail` returns 1 and records the message, bundle
//! guards in `src/live2d_native/mod.rs` return `ERR = 1`) and the
//! "Cubism Core not present" (`AIRI_LIVE2D_NO_CORE`) failures. No Cubism
//! Core is required: every case fails before any Core call.

use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;

use anima_render::contract::ffi::airi_render_page;
use anima_render::contract::{airi_render_handle, kind};

const NO_CORE: &str = "Cubism Core not present";
const NULL_ARG: &str = "airi_live2d_load: null argument";
const NOT_LIVE2D: &str = "airi_live2d_load: backend is not a Live2D backend";
const BUNDLE_NULL: &str = "live2d: null asset_path or out_bundle";

// --- Frozen C ABI (live2d_backend.h / render_contract.h) ------------------

#[repr(C)]
struct AnimaLive2dBundle {
    _opaque: [u8; 0],
}

#[repr(C)]
struct AnimaLive2dParam {
    id: *const c_char,
    min_value: f32,
    max_value: f32,
    default_value: f32,
    value: f32,
}

#[repr(C)]
struct AnimaLive2dDrawable {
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

type RegisterTexture = unsafe extern "C" fn(*mut c_void, u32, u32) -> u32;
type ReleaseTexture = unsafe extern "C" fn(*mut c_void, u32);

unsafe extern "C" fn register_noop(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    777
}
unsafe extern "C" fn release_noop(_ctx: *mut c_void, _id: u32) {}

extern "C" {
    fn airi_render_create(
        kind: i32,
        register_texture: RegisterTexture,
        release_texture: ReleaseTexture,
        ctx: *mut c_void,
    ) -> *mut c_void;
    fn airi_render_destroy(backend: *mut c_void);
    fn airi_render_last_error(backend: *mut c_void) -> *const c_char;

    fn airi_live2d_is_available(backend: *mut c_void) -> i32;
    fn airi_live2d_load(
        backend: *mut c_void,
        asset_path: *const c_char,
        out_handle: *mut airi_render_handle,
    ) -> i32;
    fn airi_live2d_set_options(
        backend: *mut c_void,
        handle: airi_render_handle,
        options_json: *const c_char,
    ) -> i32;
    fn airi_live2d_pages(
        backend: *mut c_void,
        handle: airi_render_handle,
        out_pages: *mut airi_render_page,
        page_cap: usize,
        out_count: *mut usize,
    ) -> i32;
    fn airi_live2d_frame_counts(
        backend: *mut c_void,
        handle: airi_render_handle,
        out_vertices: *mut usize,
        out_indices: *mut usize,
        out_draws: *mut usize,
    );
    fn airi_live2d_render(
        backend: *mut c_void,
        handle: airi_render_handle,
        delta_seconds: f32,
        out_vertices: *mut c_void,
        vertex_cap: usize,
        out_indices: *mut u32,
        index_cap: usize,
        out_draws: *mut c_void,
        draw_cap: usize,
    ) -> i32;
    fn airi_live2d_set_lip_sync(
        backend: *mut c_void,
        handle: airi_render_handle,
        weight: f32,
    ) -> i32;
    fn airi_live2d_set_emotion(
        backend: *mut c_void,
        handle: airi_render_handle,
        tag: *const c_char,
        kind: *const c_char,
        intensity: f32,
        seq: u64,
        ts_ms: i64,
    ) -> i32;
    fn airi_live2d_set_ambient_phase(
        backend: *mut c_void,
        handle: airi_render_handle,
        phase: f32,
    ) -> i32;
    fn airi_live2d_get_lip_sync(
        backend: *mut c_void,
        handle: airi_render_handle,
        out_weight: *mut f32,
    ) -> i32;
    fn airi_live2d_get_emotion(
        backend: *mut c_void,
        handle: airi_render_handle,
        out_tag: *mut *const c_char,
        out_kind: *mut *const c_char,
        out_intensity: *mut f32,
        out_seq: *mut u64,
        out_ts_ms: *mut i64,
    ) -> i32;
    fn airi_live2d_get_ambient_phase(
        backend: *mut c_void,
        handle: airi_render_handle,
        out_phase: *mut f32,
    ) -> i32;
    fn airi_live2d_dispose(backend: *mut c_void, handle: airi_render_handle) -> i32;
    fn airi_live2d_shutdown(backend: *mut c_void);

    fn anima_live2d_bundle_load(
        asset_path: *const c_char,
        options_json: *const c_char,
        out_bundle: *mut *mut AnimaLive2dBundle,
        err: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn anima_live2d_bundle_destroy(bundle: *mut AnimaLive2dBundle);
    fn anima_live2d_bundle_moc(
        bundle: *const AnimaLive2dBundle,
        out_ptr: *mut *const u8,
        out_len: *mut usize,
    ) -> i32;
    fn anima_live2d_bundle_set_options(
        bundle: *mut AnimaLive2dBundle,
        options_json: *const c_char,
    ) -> i32;
    fn anima_live2d_bundle_set_lip_sync(bundle: *mut AnimaLive2dBundle, weight: f32);
    fn anima_live2d_bundle_set_emotion(
        bundle: *mut AnimaLive2dBundle,
        tag: *const c_char,
        intensity: f32,
    );
    fn anima_live2d_bundle_set_ambient_phase(bundle: *mut AnimaLive2dBundle, phase: f32);
    fn anima_live2d_bundle_eval_params(
        bundle: *mut AnimaLive2dBundle,
        delta_seconds: f32,
        params: *mut AnimaLive2dParam,
        param_count: usize,
    );
    fn anima_live2d_bundle_rasterize(
        bundle: *mut AnimaLive2dBundle,
        canvas_width: f32,
        canvas_height: f32,
        origin_x: f32,
        origin_y: f32,
        ppu: f32,
        drawables: *const AnimaLive2dDrawable,
        drawable_count: usize,
    ) -> i32;
    fn anima_live2d_bundle_output_page(
        bundle: *const AnimaLive2dBundle,
        out_width: *mut u32,
        out_height: *mut u32,
        out_pixels: *mut *const u8,
        out_pixels_len: *mut usize,
    ) -> i32;
}

// --- Helpers ----------------------------------------------------------------

fn make_backend(kind: i32) -> *mut c_void {
    let b = unsafe { airi_render_create(kind, register_noop, release_noop, ptr::null_mut()) };
    assert!(!b.is_null(), "airi_render_create returned null");
    b
}

fn last_error(backend: *mut c_void) -> String {
    let p = unsafe { airi_render_last_error(backend) };
    assert!(!p.is_null());
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn err_text(buf: &[u8]) -> String {
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..nul]).into_owned()
}

const UNKNOWN: airi_render_handle = airi_render_handle {
    id: 999_999,
    texture_id: 4242,
};

// --- Null backend -----------------------------------------------------------

#[test]
fn null_backend_availability_matches_real_backend_and_shutdown_is_noop() {
    // airi_live2d_is_available ignores its argument ((void)backend) and
    // reports only whether a Core resolves, so null must equal a real backend.
    let backend = make_backend(kind::LIVE2D);
    let null_avail = unsafe { airi_live2d_is_available(ptr::null_mut()) };
    let real_avail = unsafe { airi_live2d_is_available(backend) };
    assert_eq!(null_avail, real_avail);
    assert!(null_avail == 0 || null_avail == 1);

    // Shutdown on null / on a backend with no models is an idempotent no-op.
    unsafe {
        airi_live2d_shutdown(ptr::null_mut());
        airi_live2d_shutdown(backend);
        airi_live2d_shutdown(backend);
        airi_render_destroy(backend);
    }
}

#[test]
fn null_backend_frame_counts_zeroes_and_dispose_returns_zero() {
    // zeroCounts runs even when findLive2d fails on a null backend.
    let (mut v, mut i, mut d) = (11usize, 22usize, 33usize);
    unsafe {
        airi_live2d_frame_counts(ptr::null_mut(), UNKNOWN, &mut v, &mut i, &mut d);
    }
    assert_eq!((v, i, d), (0, 0, 0));

    // airi_live2d_dispose(nullptr, ...) returns 0 before touching the registry.
    assert_eq!(unsafe { airi_live2d_dispose(ptr::null_mut(), UNKNOWN) }, 0);
}

// --- airi_live2d_load guards --------------------------------------------------

#[test]
fn load_with_null_asset_or_null_out_handle_fails_with_null_argument() {
    let backend = make_backend(kind::LIVE2D);
    let path = CString::new("model.model3.json").unwrap();
    let mut out = airi_render_handle {
        id: 424_242,
        texture_id: 3131,
    };

    // Null asset_path.
    let rc = unsafe { airi_live2d_load(backend, ptr::null(), &mut out) };
    assert_eq!(rc, 1);
    assert_eq!(last_error(backend), NULL_ARG);
    // Guard returns before touching *out_handle.
    assert_eq!(
        out,
        airi_render_handle {
            id: 424_242,
            texture_id: 3131
        }
    );

    // Null out_handle (valid asset path).
    let rc = unsafe { airi_live2d_load(backend, path.as_ptr(), ptr::null_mut()) };
    assert_eq!(rc, 1);
    assert_eq!(last_error(backend), NULL_ARG);

    // Null backend: live2dFail returns 1 without dereferencing it.
    let rc = unsafe { airi_live2d_load(ptr::null_mut(), path.as_ptr(), &mut out) };
    assert_eq!(rc, 1);
    assert_eq!(out.id, 424_242);

    unsafe { airi_render_destroy(backend) };
}

#[test]
fn load_on_non_live2d_backend_fails_with_not_live2d_message() {
    let backend = make_backend(kind::VRM);
    let path = CString::new("model.model3.json").unwrap();
    let mut out = airi_render_handle {
        id: 7,
        texture_id: 8,
    };
    let rc = unsafe { airi_live2d_load(backend, path.as_ptr(), &mut out) };
    assert_eq!(rc, 1);
    assert_eq!(last_error(backend), NOT_LIVE2D);
    assert_eq!(
        out,
        airi_render_handle {
            id: 7,
            texture_id: 8
        }
    );
    unsafe { airi_render_destroy(backend) };
}

// --- Unknown-handle guards on a real Live2D backend ---------------------------

#[test]
fn setters_and_render_on_unknown_handle_fail_with_no_core() {
    let backend = make_backend(kind::LIVE2D);
    let opts = CString::new("{}").unwrap();
    let tag = CString::new("happy").unwrap();
    let kind_s = CString::new("emotion").unwrap();

    let cases: Vec<i32> = vec![
        unsafe { airi_live2d_set_options(backend, UNKNOWN, opts.as_ptr()) },
        unsafe { airi_live2d_set_lip_sync(backend, UNKNOWN, 0.5) },
        unsafe {
            airi_live2d_set_emotion(backend, UNKNOWN, tag.as_ptr(), kind_s.as_ptr(), 1.0, 9, 123)
        },
        unsafe { airi_live2d_set_ambient_phase(backend, UNKNOWN, 0.25) },
        unsafe {
            airi_live2d_render(
                backend,
                UNKNOWN,
                0.1,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                0,
            )
        },
    ];
    assert_eq!(cases, vec![1, 1, 1, 1, 1]);
    assert_eq!(last_error(backend), NO_CORE);
    unsafe { airi_render_destroy(backend) };
}

#[test]
fn getters_on_unknown_handle_fail_with_no_core_and_leave_outs_untouched() {
    let backend = make_backend(kind::LIVE2D);

    let mut weight = 0.75f32;
    assert_eq!(
        unsafe { airi_live2d_get_lip_sync(backend, UNKNOWN, &mut weight) },
        1
    );
    assert_eq!(weight, 0.75);
    assert_eq!(last_error(backend), NO_CORE);

    let sentinel: *const c_char = c"s".as_ptr();
    let (mut out_tag, mut out_kind) = (sentinel, sentinel);
    let (mut intensity, mut seq, mut ts) = (0.5f32, 99u64, 777i64);
    let rc = unsafe {
        airi_live2d_get_emotion(
            backend,
            UNKNOWN,
            &mut out_tag,
            &mut out_kind,
            &mut intensity,
            &mut seq,
            &mut ts,
        )
    };
    assert_eq!(rc, 1);
    assert_eq!(out_tag, sentinel);
    assert_eq!(out_kind, sentinel);
    assert_eq!((intensity, seq, ts), (0.5, 99, 777));

    let mut phase = 0.3f32;
    assert_eq!(
        unsafe { airi_live2d_get_ambient_phase(backend, UNKNOWN, &mut phase) },
        1
    );
    assert_eq!(phase, 0.3);

    unsafe { airi_render_destroy(backend) };
}

#[test]
fn pages_and_frame_counts_on_unknown_handle_zero_their_outputs() {
    let backend = make_backend(kind::LIVE2D);

    // pages: out_count is forced to 0, rc 1, NO_CORE recorded.
    let mut count = 99usize;
    let rc = unsafe { airi_live2d_pages(backend, UNKNOWN, ptr::null_mut(), 0, &mut count) };
    assert_eq!(rc, 1);
    assert_eq!(count, 0);
    assert_eq!(last_error(backend), NO_CORE);

    // frame_counts: zeroCounts overwrites sentinels and records NO_CORE.
    let (mut v, mut i, mut d) = (11usize, 22usize, 33usize);
    unsafe { airi_live2d_frame_counts(backend, UNKNOWN, &mut v, &mut i, &mut d) };
    assert_eq!((v, i, d), (0, 0, 0));
    assert_eq!(last_error(backend), NO_CORE);

    // dispose of an unknown handle on a live backend is a 0-returning no-op.
    assert_eq!(unsafe { airi_live2d_dispose(backend, UNKNOWN) }, 0);

    unsafe { airi_render_destroy(backend) };
}

// --- anima_live2d_bundle_* null guards (Rust bundle impls) --------------------

#[test]
fn bundle_load_null_arguments_return_err_with_exact_message() {
    let path = CString::new("model.model3.json").unwrap();
    let mut err = [0u8; 512];
    let mut out: *mut AnimaLive2dBundle = ptr::null_mut();

    // Null asset_path.
    let rc = unsafe {
        anima_live2d_bundle_load(
            ptr::null(),
            ptr::null(),
            &mut out,
            err.as_mut_ptr() as *mut c_char,
            err.len(),
        )
    };
    assert_eq!(rc, 1);
    assert_eq!(err_text(&err), BUNDLE_NULL);
    assert!(out.is_null());

    // Null out_bundle (valid path): same message, no bundle written anywhere.
    err = [0u8; 512];
    let rc = unsafe {
        anima_live2d_bundle_load(
            path.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            err.as_mut_ptr() as *mut c_char,
            err.len(),
        )
    };
    assert_eq!(rc, 1);
    assert_eq!(err_text(&err), BUNDLE_NULL);
}

#[test]
fn bundle_load_empty_and_nonexistent_paths_fail_without_writing_out_bundle() {
    // Sentinel: a leaked allocation whose address must survive untouched.
    let sentinel: *mut AnimaLive2dBundle =
        Box::into_raw(Box::new(AnimaLive2dBundle { _opaque: [] }));

    for p in ["", "/definitely/not/a/real/model.model3.json"] {
        let cpath = CString::new(p).unwrap();
        let mut err = [0u8; 512];
        let mut out = sentinel;
        let rc = unsafe {
            anima_live2d_bundle_load(
                cpath.as_ptr(),
                ptr::null(),
                &mut out,
                err.as_mut_ptr() as *mut c_char,
                err.len(),
            )
        };
        assert_eq!(rc, 1, "path {p:?} must fail");
        assert!(
            !err_text(&err).is_empty(),
            "path {p:?} must record an error"
        );
        // On failure the impl never writes *out_bundle.
        assert_eq!(out, sentinel);
    }
    // Intentionally leaked, never destroyed: the sentinel is a fake
    // zero-sized stand-in whose address must simply survive the failed
    // loads untouched; the real `anima_live2d_bundle_destroy` drops a
    // `Box<AnimaLive2dBundle>` of the full Rust struct layout, so calling
    // it on this sentinel would be UB (segfault).
}

#[test]
fn bundle_null_guards_return_err_and_leave_out_params_untouched() {
    // moc / set_options / rasterize / output_page on a null bundle -> ERR (1).
    let sentinel_x = c"x".as_ptr().cast::<u8>();
    let (mut ptr_out, mut len_out): (*const u8, usize) = (sentinel_x, 12345usize);
    assert_eq!(
        unsafe { anima_live2d_bundle_moc(ptr::null(), &mut ptr_out, &mut len_out) },
        1
    );
    assert_eq!(ptr_out, sentinel_x);
    assert_eq!(len_out, 12345);

    let opts = CString::new("{}").unwrap();
    assert_eq!(
        unsafe { anima_live2d_bundle_set_options(ptr::null_mut(), opts.as_ptr()) },
        1
    );
    assert_eq!(
        unsafe {
            anima_live2d_bundle_rasterize(ptr::null_mut(), 1.0, 1.0, 0.0, 0.0, 1.0, ptr::null(), 0)
        },
        1
    );

    let sentinel_y = c"y".as_ptr().cast::<u8>();
    let (mut w, mut h, mut pixels, mut pixels_len): (u32, u32, *const u8, usize) =
        (41, 42, sentinel_y, 6789);
    assert_eq!(
        unsafe {
            anima_live2d_bundle_output_page(
                ptr::null(),
                &mut w,
                &mut h,
                &mut pixels,
                &mut pixels_len,
            )
        },
        1
    );
    assert_eq!((w, h, pixels_len), (41, 42, 6789));
    assert_eq!(pixels, sentinel_y);
}

#[test]
fn bundle_void_setters_and_eval_params_on_null_are_noops() {
    // Void setters on a null bundle must not crash and must not touch params:
    // eval_params returns early (bundle_mut None) leaving values as passed.
    let tag = CString::new("happy").unwrap();
    unsafe {
        anima_live2d_bundle_destroy(ptr::null_mut());
        anima_live2d_bundle_set_lip_sync(ptr::null_mut(), 0.9);
        anima_live2d_bundle_set_emotion(ptr::null_mut(), tag.as_ptr(), 1.0);
        anima_live2d_bundle_set_emotion(ptr::null_mut(), ptr::null(), 0.0);
        anima_live2d_bundle_set_ambient_phase(ptr::null_mut(), 0.5);
    }

    let id = CString::new("ParamMouthOpenY").unwrap();
    let mut params = [AnimaLive2dParam {
        id: id.as_ptr(),
        min_value: 0.0,
        max_value: 1.0,
        default_value: 0.0,
        value: 0.5,
    }];
    unsafe {
        anima_live2d_bundle_eval_params(ptr::null_mut(), 0.1, params.as_mut_ptr(), params.len());
    }
    assert_eq!(params[0].value, 0.5f32);
}
