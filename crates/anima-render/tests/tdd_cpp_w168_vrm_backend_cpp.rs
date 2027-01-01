// SPDX-License-Identifier: MIT
//! Direct C-ABI tests for cpp/vrm_backend.cpp (`airi_vrm_*`), no GPU.
//! Drives the raw backend from `airi_render_create` (not the Rust wrapper)
//! with a synthetic minimal VRM, covering the guards, page bookkeeping,
//! sink clamps and dispose paths that file owns.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::contract::ffi::{
    airi_render_draw, airi_render_handle, airi_render_page, airi_render_vertex,
};

#[repr(C)]
struct Backend {
    _p: [u8; 0],
}

unsafe extern "C" {
    fn airi_render_create(
        kind: i32,
        register_texture: Option<unsafe extern "C" fn(*mut c_void, u32, u32) -> u32>,
        release_texture: Option<unsafe extern "C" fn(*mut c_void, u32)>,
        ctx: *mut c_void,
    ) -> *mut Backend;
    fn airi_render_destroy(backend: *mut Backend);
    fn airi_render_last_error(backend: *mut Backend) -> *const c_char;
    fn airi_vrm_load(
        backend: *mut Backend,
        asset_path: *const c_char,
        out_handle: *mut airi_render_handle,
    ) -> i32;
    fn airi_vrm_pages(
        backend: *mut Backend,
        handle: airi_render_handle,
        out_pages: *mut airi_render_page,
        page_cap: usize,
        out_count: *mut usize,
    ) -> i32;
    fn airi_vrm_frame_counts(
        backend: *mut Backend,
        handle: airi_render_handle,
        out_vertices: *mut usize,
        out_indices: *mut usize,
        out_draws: *mut usize,
    ) -> i32;
    fn airi_vrm_render(
        backend: *mut Backend,
        handle: airi_render_handle,
        delta_seconds: f32,
        out_vertices: *mut airi_render_vertex,
        vertex_cap: usize,
        out_indices: *mut u32,
        index_cap: usize,
        out_draws: *mut airi_render_draw,
        draw_cap: usize,
    ) -> i32;
    fn airi_vrm_set_lip_sync(backend: *mut Backend, handle: airi_render_handle, weight: f32)
        -> i32;
    fn airi_vrm_set_emotion(
        backend: *mut Backend,
        handle: airi_render_handle,
        tag: *const c_char,
        kind: *const c_char,
        intensity: f32,
        seq: u64,
        ts_ms: i64,
    ) -> i32;
    fn airi_vrm_set_ambient_phase(
        backend: *mut Backend,
        handle: airi_render_handle,
        phase: f32,
    ) -> i32;
    fn airi_vrm_get_lip_sync(
        backend: *mut Backend,
        handle: airi_render_handle,
        out_weight: *mut f32,
    ) -> i32;
    fn airi_vrm_get_emotion(
        backend: *mut Backend,
        handle: airi_render_handle,
        out_tag: *mut *const c_char,
        out_kind: *mut *const c_char,
        out_intensity: *mut f32,
        out_seq: *mut u64,
        out_ts_ms: *mut i64,
    ) -> i32;
    fn airi_vrm_get_ambient_phase(
        backend: *mut Backend,
        handle: airi_render_handle,
        out_phase: *mut f32,
    ) -> i32;
    fn airi_vrm_dispose(backend: *mut Backend, handle: airi_render_handle) -> i32;
    fn airi_vrm_shutdown(backend: *mut Backend);
}

const KIND_VRM: i32 = 0;
const KIND_SPINE: i32 = 1;
const NO_TEXTURE: u32 = u32::MAX;
const OUTPUT_SIZE: u32 = 512;

struct RegistryState {
    next: AtomicU32,
    registered: AtomicU32,
    released: AtomicU32,
}

impl RegistryState {
    fn new() -> Self {
        Self {
            next: AtomicU32::new(1),
            registered: AtomicU32::new(0),
            released: AtomicU32::new(0),
        }
    }
}

unsafe extern "C" fn register(ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    let state = unsafe { &*(ctx as *const RegistryState) };
    state.registered.fetch_add(1, Ordering::SeqCst);
    state.next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release(ctx: *mut c_void, _id: u32) {
    let state = unsafe { &*(ctx as *const RegistryState) };
    state.released.fetch_add(1, Ordering::SeqCst);
}

/// Backend + registry state; destroy/reclaim in Drop so tests stay leak-free.
struct Guard {
    backend: *mut Backend,
    state: *mut RegistryState,
}

impl Guard {
    fn new(kind: i32) -> Self {
        let state = Box::into_raw(Box::new(RegistryState::new()));
        let backend =
            unsafe { airi_render_create(kind, Some(register), Some(release), state.cast()) };
        assert!(!backend.is_null(), "airi_render_create returned null");
        Self { backend, state }
    }
    fn registered(&self) -> u32 {
        unsafe { &*self.state }.registered.load(Ordering::SeqCst)
    }
    fn released(&self) -> u32 {
        unsafe { &*self.state }.released.load(Ordering::SeqCst)
    }
    fn last_error(&self) -> String {
        txt(unsafe { airi_render_last_error(self.backend) })
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            airi_render_destroy(self.backend);
            drop(Box::from_raw(self.state));
        }
    }
}

fn txt(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}
fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}
fn unknown() -> airi_render_handle {
    airi_render_handle {
        id: 0xDEAD_BEEF,
        texture_id: NO_TEXTURE,
    }
}

#[path = "support/minimal_vrm.rs"]
mod minimal_vrm;

fn loaded_guard() -> (Guard, tempfile::NamedTempFile, airi_render_handle) {
    let file = minimal_vrm::expression_fixture();
    let guard = Guard::new(KIND_VRM);
    let mut handle = airi_render_handle {
        id: 0,
        texture_id: 0,
    };
    let path = c(file.path().to_str().unwrap());
    let rc = unsafe { airi_vrm_load(guard.backend, path.as_ptr(), &mut handle) };
    assert_eq!(rc, 0, "minimal VRM load failed: {}", guard.last_error());
    assert_ne!(handle.id, 0);
    assert_ne!(handle.texture_id, NO_TEXTURE);
    (guard, file, handle)
}

#[test]
fn null_backend_and_null_load_arguments_fail_loudly() {
    let h = unknown();
    let path = c("model.vrm");
    let mut out = h;
    unsafe {
        assert_eq!(
            airi_vrm_load(std::ptr::null_mut(), path.as_ptr(), &mut out),
            1
        );
        assert_eq!(
            airi_vrm_pages(
                std::ptr::null_mut(),
                h,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut()
            ),
            1
        );
        let mut v = 99usize;
        assert_eq!(
            airi_vrm_frame_counts(
                std::ptr::null_mut(),
                h,
                &mut v,
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            1
        );
        assert_eq!(v, 0, "unknown handle must zero vertices count");
        assert_eq!(
            airi_vrm_render(
                std::ptr::null_mut(),
                h,
                0.0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0
            ),
            1
        );
        assert_eq!(airi_vrm_set_lip_sync(std::ptr::null_mut(), h, 0.5), 1);
        assert_eq!(
            airi_vrm_set_emotion(
                std::ptr::null_mut(),
                h,
                path.as_ptr(),
                path.as_ptr(),
                0.5,
                0,
                0
            ),
            1
        );
        assert_eq!(airi_vrm_set_ambient_phase(std::ptr::null_mut(), h, 0.5), 1);
        assert_eq!(
            airi_vrm_get_lip_sync(std::ptr::null_mut(), h, std::ptr::null_mut()),
            1
        );
        assert_eq!(
            airi_vrm_get_emotion(
                std::ptr::null_mut(),
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            1
        );
        assert_eq!(
            airi_vrm_get_ambient_phase(std::ptr::null_mut(), h, std::ptr::null_mut()),
            1
        );
        assert_eq!(airi_vrm_dispose(std::ptr::null_mut(), h), 1);
        airi_vrm_shutdown(std::ptr::null_mut()); // must be a safe no-op
    }

    // Null arguments on a live backend: rc 1, exact message, handle untouched.
    let guard = Guard::new(KIND_VRM);
    let mut sentinel = airi_render_handle {
        id: 0xABCD,
        texture_id: 7,
    };
    let rc = unsafe { airi_vrm_load(guard.backend, std::ptr::null(), &mut sentinel) };
    assert_eq!(rc, 1);
    assert_eq!(
        sentinel,
        airi_render_handle {
            id: 0xABCD,
            texture_id: 7
        }
    );
    assert_eq!(guard.last_error(), "airi_vrm_load: null argument");
    let rc = unsafe { airi_vrm_load(guard.backend, path.as_ptr(), std::ptr::null_mut()) };
    assert_eq!(rc, 1);
    assert_eq!(guard.last_error(), "airi_vrm_load: null argument");
    assert_eq!(guard.registered(), 0);
}

#[test]
fn load_rejects_non_vrm_backend_kind_without_minting() {
    let guard = Guard::new(KIND_SPINE);
    let mut sentinel = airi_render_handle {
        id: 0xABCD,
        texture_id: 7,
    };
    let path = c("/definitely/irrelevant.vrm");
    let rc = unsafe { airi_vrm_load(guard.backend, path.as_ptr(), &mut sentinel) };
    assert_eq!(rc, 1);
    assert_eq!(
        guard.last_error(),
        "airi_vrm_load: backend is not a VRM backend"
    );
    assert_eq!(
        sentinel,
        airi_render_handle {
            id: 0xABCD,
            texture_id: 7
        }
    );
    assert_eq!(
        guard.registered(),
        0,
        "rejected load must not mint textures"
    );
}

#[test]
fn load_missing_file_returns_2_and_leaves_handle_untouched() {
    let guard = Guard::new(KIND_VRM);
    let mut sentinel = airi_render_handle {
        id: 0x1234,
        texture_id: 9,
    };
    let path = c("/definitely/missing/model.vrm");
    let rc = unsafe { airi_vrm_load(guard.backend, path.as_ptr(), &mut sentinel) };
    assert_eq!(rc, 2, "driver load failure maps to 2");
    assert_eq!(
        sentinel,
        airi_render_handle {
            id: 0x1234,
            texture_id: 9
        }
    );
    assert!(
        guard.last_error().starts_with("airi_vrm_load: "),
        "unexpected error: {}",
        guard.last_error()
    );
    assert_eq!(guard.registered(), 0);
}

#[test]
fn unknown_handle_fails_every_entrypoint_and_dispose_is_idempotent() {
    let guard = Guard::new(KIND_VRM);
    let h = unknown();
    unsafe {
        assert_eq!(airi_vrm_set_lip_sync(guard.backend, h, 0.5), 1);
        assert_eq!(guard.last_error(), "airi_vrm_set_lip_sync: unknown handle");
        let tag = c("happy");
        let kind = c("emotion");
        assert_eq!(
            airi_vrm_set_emotion(guard.backend, h, tag.as_ptr(), kind.as_ptr(), 0.5, 1, 2),
            1
        );
        assert_eq!(guard.last_error(), "airi_vrm_set_emotion: unknown handle");
        assert_eq!(airi_vrm_set_ambient_phase(guard.backend, h, 0.5), 1);
        assert_eq!(
            guard.last_error(),
            "airi_vrm_set_ambient_phase: unknown handle"
        );
        let mut w = 9.0f32;
        assert_eq!(airi_vrm_get_lip_sync(guard.backend, h, &mut w), 1);
        assert_eq!(guard.last_error(), "airi_vrm_get_lip_sync: unknown handle");
        let mut p = 9.0f32;
        assert_eq!(airi_vrm_get_ambient_phase(guard.backend, h, &mut p), 1);
        assert_eq!(
            guard.last_error(),
            "airi_vrm_get_ambient_phase: unknown handle"
        );
        let mut t: *const c_char = std::ptr::null();
        assert_eq!(
            airi_vrm_get_emotion(
                guard.backend,
                h,
                &mut t,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            1
        );
        assert_eq!(guard.last_error(), "airi_vrm_get_emotion: unknown handle");
        assert_eq!(
            airi_vrm_render(
                guard.backend,
                h,
                0.0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0
            ),
            1
        );
        assert_eq!(guard.last_error(), "airi_vrm_render: unknown handle");

        // Pages: out_count untouched on unknown handle.
        let mut count = 77usize;
        assert_eq!(
            airi_vrm_pages(guard.backend, h, std::ptr::null_mut(), 0, &mut count),
            1
        );
        assert_eq!(guard.last_error(), "airi_vrm_pages: unknown handle");
        assert_eq!(count, 77);

        // Frame counts zero all three outs.
        let (mut v, mut i, mut d) = (99usize, 99usize, 99usize);
        assert_eq!(
            airi_vrm_frame_counts(guard.backend, h, &mut v, &mut i, &mut d),
            1
        );
        assert_eq!((v, i, d), (0, 0, 0));
        assert_eq!(guard.last_error(), "airi_vrm_frame_counts: unknown handle");

        // Dispose of an unknown handle is a successful no-op, twice.
        assert_eq!(airi_vrm_dispose(guard.backend, h), 0);
        assert_eq!(airi_vrm_dispose(guard.backend, h), 0);
    }
    assert_eq!(guard.released(), 0);
}

#[test]
fn loaded_model_pages_sizing_truncation_and_pixels() {
    let (guard, _file, handle) = loaded_guard();
    unsafe {
        // Sizing call: null output reports count; rc is 3 when count > cap (0).
        let mut count = 0usize;
        assert_eq!(
            airi_vrm_pages(guard.backend, handle, std::ptr::null_mut(), 0, &mut count),
            3
        );
        assert!(count >= 1, "expected at least the output page, got {count}");

        // Truncated cap: rc 3, count still reported, buffer untouched.
        let sentinel_name = c("sentinel");
        let mut buf = vec![airi_render_page {
            name: sentinel_name.as_ptr(),
            width: 123,
            height: 456,
            format: -1,
            premultiplied_alpha: -1,
            pixels: std::ptr::null(),
            pixels_len: 55,
        }];
        let mut count2 = 0usize;
        let rc = airi_vrm_pages(
            guard.backend,
            handle,
            buf.as_mut_ptr(),
            count - 1,
            &mut count2,
        );
        assert_eq!(rc, 3, "cap below count must report 3");
        assert_eq!(count2, count);
        assert_eq!(buf[0].width, 123, "truncated call must not write pages");
        assert_eq!(buf[0].pixels_len, 55);

        // Full read.
        let mut pages = vec![std::mem::zeroed::<airi_render_page>(); count];
        let mut count3 = 0usize;
        assert_eq!(
            airi_vrm_pages(
                guard.backend,
                handle,
                pages.as_mut_ptr(),
                count,
                &mut count3
            ),
            0
        );
        assert_eq!(count3, count);
        for (idx, page) in pages.iter().enumerate() {
            assert!(!page.name.is_null(), "page {idx} name");
            assert_eq!(page.format, 0, "page {idx} RGBA8");
            assert_eq!(page.premultiplied_alpha, 0);
            assert!(!page.pixels.is_null(), "page {idx} pixels");
            assert_eq!(
                page.pixels_len,
                page.width as usize * page.height as usize * 4,
                "page {idx} {}",
                txt(page.name)
            );
            let bytes = std::slice::from_raw_parts(page.pixels, page.pixels_len);
            assert!(bytes.iter().any(|b| *b != 0), "page {idx} blank");
        }
        let last = &pages[count - 1];
        assert_eq!(txt(last.name), "vrm-output");
        assert_eq!((last.width, last.height), (OUTPUT_SIZE, OUTPUT_SIZE));
        if count > 1 {
            assert_eq!(txt(pages[0].name), "vrm-page-0");
        }
    }
}

#[test]
fn loaded_model_frame_render_sinks_clamps_and_dispose_releases() {
    let (guard, _file, handle) = loaded_guard();
    let mut count = 0usize;
    unsafe {
        assert_eq!(
            airi_vrm_pages(guard.backend, handle, std::ptr::null_mut(), 0, &mut count),
            3
        );
        // Partial-null frame counts: null out is allowed, others filled.
        let (mut idx, mut draws) = (0usize, 0usize);
        assert_eq!(
            airi_vrm_frame_counts(
                guard.backend,
                handle,
                std::ptr::null_mut(),
                &mut idx,
                &mut draws
            ),
            0
        );
        assert_eq!((idx, draws), (3, 1));

        // Render sized exactly from full counts.
        let (mut v, mut i, mut d) = (0usize, 0usize, 0usize);
        assert_eq!(
            airi_vrm_frame_counts(guard.backend, handle, &mut v, &mut i, &mut d),
            0
        );
        assert_eq!((v, i, d), (3, 3, 1));
        let mut verts = vec![airi_render_vertex::default(); v];
        let mut indices = vec![0u32; i];
        let mut draw_buf = vec![airi_render_draw::default(); d];
        assert_eq!(
            airi_vrm_render(
                guard.backend,
                handle,
                1.0 / 60.0,
                verts.as_mut_ptr(),
                v,
                indices.as_mut_ptr(),
                i,
                draw_buf.as_mut_ptr(),
                d
            ),
            0,
            "render failed: {}",
            guard.last_error()
        );
        let mut sorted = indices.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, vec![0, 1, 2], "triangle indices");
        let draw = draw_buf[0];
        assert_eq!(draw.page, (count - 1) as u32, "draw targets output page");
        assert_eq!((draw.vertex_offset, draw.vertex_count), (0, 3));
        assert_eq!((draw.index_offset, draw.index_count), (0, 3));
        assert_eq!(draw.blend, 0);
        assert!((draw.alpha - 1.0).abs() < 1e-6);

        // Lip sync roundtrip + clamp01 in the C++ layer.
        assert_eq!(airi_vrm_set_lip_sync(guard.backend, handle, 0.5), 0);
        let mut w = 0.0f32;
        assert_eq!(airi_vrm_get_lip_sync(guard.backend, handle, &mut w), 0);
        assert!((w - 0.5).abs() < 1e-6, "lip {w}");
        assert_eq!(airi_vrm_set_lip_sync(guard.backend, handle, 2.0), 0);
        assert_eq!(airi_vrm_get_lip_sync(guard.backend, handle, &mut w), 0);
        assert!((w - 1.0).abs() < 1e-6, "lip clamped high {w}");
        assert_eq!(airi_vrm_set_lip_sync(guard.backend, handle, -0.5), 0);
        assert_eq!(airi_vrm_get_lip_sync(guard.backend, handle, &mut w), 0);
        assert!(w.abs() < 1e-6, "lip clamped low {w}");

        // Emotion roundtrip verbatim + intensity clamp; null tag rejected.
        let tag = c("happy");
        let kind = c("emotion");
        assert_ne!(
            airi_vrm_set_emotion(
                guard.backend,
                handle,
                std::ptr::null(),
                kind.as_ptr(),
                0.5,
                1,
                2
            ),
            0
        );
        assert_eq!(
            airi_vrm_set_emotion(
                guard.backend,
                handle,
                tag.as_ptr(),
                kind.as_ptr(),
                1.8,
                7,
                1234
            ),
            0
        );
        let (mut ot, mut ok) = (std::ptr::null::<c_char>(), std::ptr::null::<c_char>());
        let (mut inten, mut seq, mut ts) = (0.0f32, 0u64, 0i64);
        assert_eq!(
            airi_vrm_get_emotion(
                guard.backend,
                handle,
                &mut ot,
                &mut ok,
                &mut inten,
                &mut seq,
                &mut ts
            ),
            0
        );
        assert_eq!(txt(ot), "happy");
        assert_eq!(txt(ok), "emotion");
        assert!((inten - 1.0).abs() < 1e-6, "intensity clamped {inten}");
        assert_eq!((seq, ts), (7, 1234));
        // Optional outs may be null; tag still returned.
        let mut ot2 = std::ptr::null::<c_char>();
        assert_eq!(
            airi_vrm_get_emotion(
                guard.backend,
                handle,
                &mut ot2,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            0
        );
        assert_eq!(txt(ot2), "happy");

        // Ambient phase roundtrip (passed through unclamped by this layer).
        assert_eq!(airi_vrm_set_ambient_phase(guard.backend, handle, 0.25), 0);
        let mut phase = 0.0f32;
        assert_eq!(
            airi_vrm_get_ambient_phase(guard.backend, handle, &mut phase),
            0
        );
        assert!((phase - 0.25).abs() < 1e-6);

        // Dispose releases every minted texture exactly once; then the
        // handle is unknown everywhere and dispose stays idempotent.
        let registered = guard.registered();
        assert!(registered >= 1);
        assert_eq!(airi_vrm_dispose(guard.backend, handle), 0);
        assert_eq!(guard.released(), registered);
        assert_eq!(airi_vrm_dispose(guard.backend, handle), 0);
        assert_eq!(
            guard.released(),
            registered,
            "second dispose releases nothing"
        );
        assert_eq!(airi_vrm_set_lip_sync(guard.backend, handle, 0.5), 1);
        let (mut v2, mut i2, mut d2) = (9usize, 9usize, 9usize);
        assert_eq!(
            airi_vrm_frame_counts(guard.backend, handle, &mut v2, &mut i2, &mut d2),
            1
        );
        assert_eq!((v2, i2, d2), (0, 0, 0));
    }
}

#[test]
fn render_with_undersized_buffers_returns_3_then_recovers() {
    let (guard, _file, handle) = loaded_guard();
    unsafe {
        let (mut v, mut i, mut d) = (0usize, 0usize, 0usize);
        assert_eq!(
            airi_vrm_frame_counts(guard.backend, handle, &mut v, &mut i, &mut d),
            0
        );
        assert_eq!((v, i, d), (3, 3, 1));
        let mut verts = vec![airi_render_vertex::default(); v];
        let mut indices = vec![0u32; i];
        let mut draws = vec![airi_render_draw::default(); d];

        // Vertex cap and index cap each one short -> rc 3 with driver message.
        assert_eq!(
            airi_vrm_render(
                guard.backend,
                handle,
                0.0,
                verts.as_mut_ptr(),
                v - 1,
                indices.as_mut_ptr(),
                i,
                draws.as_mut_ptr(),
                d
            ),
            3
        );
        assert!(
            guard.last_error().starts_with("airi_vrm_render: "),
            "{}",
            guard.last_error()
        );
        assert_eq!(
            airi_vrm_render(
                guard.backend,
                handle,
                0.0,
                verts.as_mut_ptr(),
                v,
                indices.as_mut_ptr(),
                i - 1,
                draws.as_mut_ptr(),
                d
            ),
            3
        );

        // Full-size retry succeeds and yields the triangle.
        assert_eq!(
            airi_vrm_render(
                guard.backend,
                handle,
                0.0,
                verts.as_mut_ptr(),
                v,
                indices.as_mut_ptr(),
                i,
                draws.as_mut_ptr(),
                d
            ),
            0,
            "recovery render failed: {}",
            guard.last_error()
        );
        assert_eq!(draws[0].index_count, 3);
    }
}

#[test]
fn two_loaded_models_have_independent_sinks_and_dispose_one_leaves_other() {
    let file = minimal_vrm::expression_fixture();
    let guard = Guard::new(KIND_VRM);
    let path = c(file.path().to_str().unwrap());
    let mut h1 = airi_render_handle {
        id: 0,
        texture_id: 0,
    };
    let mut h2 = airi_render_handle {
        id: 0,
        texture_id: 0,
    };
    unsafe {
        assert_eq!(
            airi_vrm_load(guard.backend, path.as_ptr(), &mut h1),
            0,
            "{}",
            guard.last_error()
        );
        assert_eq!(
            airi_vrm_load(guard.backend, path.as_ptr(), &mut h2),
            0,
            "{}",
            guard.last_error()
        );
        assert_ne!(h1.id, h2.id);
        assert_ne!(h1.texture_id, h2.texture_id);

        assert_eq!(airi_vrm_set_lip_sync(guard.backend, h1, 0.25), 0);
        assert_eq!(airi_vrm_set_lip_sync(guard.backend, h2, 0.75), 0);
        let (mut w1, mut w2) = (0.0f32, 0.0f32);
        assert_eq!(airi_vrm_get_lip_sync(guard.backend, h1, &mut w1), 0);
        assert_eq!(airi_vrm_get_lip_sync(guard.backend, h2, &mut w2), 0);
        assert!(
            (w1 - 0.25).abs() < 1e-6 && (w2 - 0.75).abs() < 1e-6,
            "independent lips {w1} {w2}"
        );

        assert_eq!(airi_vrm_dispose(guard.backend, h1), 0);
        assert_eq!(
            airi_vrm_set_lip_sync(guard.backend, h1, 0.5),
            1,
            "disposed model unknown"
        );
        // Survivor still renders and reports its own lip value.
        let (mut v, mut i, mut d) = (0usize, 0usize, 0usize);
        assert_eq!(
            airi_vrm_frame_counts(guard.backend, h2, &mut v, &mut i, &mut d),
            0
        );
        assert_eq!((v, i, d), (3, 3, 1));
        assert_eq!(airi_vrm_dispose(guard.backend, h2), 0);
        assert_eq!(guard.released(), guard.registered());
    }
}

/// Gap coverage (Step-2 audit): empty path, garbage file, null release,
/// draw-cap shortfall, null outs/kind on a live handle, create failure,
/// failed-then-good load, ambient clamp, post-shutdown lifecycle.

#[test]
fn load_with_empty_path_fails_2_and_preserves_handle() {
    let guard = Guard::new(KIND_VRM);
    let mut sentinel = airi_render_handle {
        id: 0x1234,
        texture_id: 9,
    };
    let empty = c("");
    let rc = unsafe { airi_vrm_load(guard.backend, empty.as_ptr(), &mut sentinel) };
    assert_eq!(rc, 2, "empty path reaches driver and fails there");
    assert_eq!(
        sentinel,
        airi_render_handle {
            id: 0x1234,
            texture_id: 9
        }
    );
    assert!(
        guard.last_error().starts_with("airi_vrm_load: "),
        "unexpected error: {}",
        guard.last_error()
    );
    assert_eq!(guard.registered(), 0);
}

#[test]
fn load_of_garbage_file_fails_2_and_preserves_handle() {
    let guard = Guard::new(KIND_VRM);
    let file = tempfile::NamedTempFile::new().expect("tempfile");
    std::fs::write(file.path(), b"this is not a VRM/GLB").expect("write garbage");
    let mut sentinel = airi_render_handle {
        id: 0x1234,
        texture_id: 9,
    };
    let path = c(file.path().to_str().unwrap());
    let rc = unsafe { airi_vrm_load(guard.backend, path.as_ptr(), &mut sentinel) };
    assert_eq!(rc, 2, "undecodable asset maps to 2");
    assert_eq!(
        sentinel,
        airi_render_handle {
            id: 0x1234,
            texture_id: 9
        }
    );
    assert!(
        guard.last_error().starts_with("airi_vrm_load: "),
        "unexpected error: {}",
        guard.last_error()
    );
    assert_eq!(guard.registered(), 0);
}

#[test]
fn null_register_texture_create_succeeds_but_load_fails_1() {
    // C++ `airi_render_create` never nulls out the backend; the failure
    // surfaces lazily in `vrmRenderer` via `anima_vrm_create` (driver
    // requires a register callback) -> rc 1, "anima_vrm_create failed".
    let state = Box::into_raw(Box::new(RegistryState::new()));
    let backend = unsafe { airi_render_create(KIND_VRM, None, Some(release), state.cast()) };
    assert!(!backend.is_null(), "create itself must not fail");
    let file = minimal_vrm::expression_fixture();
    let path = c(file.path().to_str().unwrap());
    let mut sentinel = airi_render_handle {
        id: 0x1234,
        texture_id: 9,
    };
    let rc = unsafe { airi_vrm_load(backend, path.as_ptr(), &mut sentinel) };
    assert_eq!(rc, 1);
    let err = txt(unsafe { airi_render_last_error(backend) });
    assert_eq!(err, "anima_vrm_create failed");
    assert_eq!(
        sentinel,
        airi_render_handle {
            id: 0x1234,
            texture_id: 9
        }
    );
    unsafe {
        airi_render_destroy(backend);
        drop(Box::from_raw(state));
    }
}

#[test]
fn null_release_texture_still_loads_and_disposes_without_releasing() {
    // Driver substitutes a no-op release (see `anima_vrm_create`), so the
    // platform sees registrations but no releases; load/dispose still work.
    let state = Box::into_raw(Box::new(RegistryState::new()));
    let backend = unsafe { airi_render_create(KIND_VRM, Some(register), None, state.cast()) };
    assert!(!backend.is_null());
    let file = minimal_vrm::expression_fixture();
    let path = c(file.path().to_str().unwrap());
    let mut handle = airi_render_handle {
        id: 0,
        texture_id: 0,
    };
    unsafe {
        assert_eq!(airi_vrm_load(backend, path.as_ptr(), &mut handle), 0);
        assert_ne!(handle.id, 0);
        assert_ne!(handle.texture_id, NO_TEXTURE);
        let (mut v, mut i, mut d) = (0usize, 0usize, 0usize);
        assert_eq!(
            airi_vrm_frame_counts(backend, handle, &mut v, &mut i, &mut d),
            0
        );
        assert_eq!((v, i, d), (3, 3, 1));
        assert_eq!(airi_vrm_dispose(backend, handle), 0);
    }
    let st = unsafe { &*state };
    assert!(st.registered.load(Ordering::SeqCst) >= 1, "textures minted");
    assert_eq!(
        st.released.load(Ordering::SeqCst),
        0,
        "null release callback means the platform is never notified"
    );
    unsafe {
        airi_render_destroy(backend);
        drop(Box::from_raw(state));
    }
}

#[test]
fn null_out_params_on_loaded_handle() {
    let (guard, _file, handle) = loaded_guard();
    unsafe {
        // get_lip_sync / get_ambient_phase: driver requires non-null out.
        assert_ne!(
            airi_vrm_get_lip_sync(guard.backend, handle, std::ptr::null_mut()),
            0
        );
        assert_ne!(
            airi_vrm_get_ambient_phase(guard.backend, handle, std::ptr::null_mut()),
            0
        );
        // get_emotion: driver requires non-null out_tag.
        let mut tag: *const c_char = std::ptr::null();
        assert_ne!(
            airi_vrm_get_emotion(
                guard.backend,
                handle,
                std::ptr::null_mut(),
                &mut tag,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            0
        );
        // pages with null out_count: sizing + full read both still succeed.
        let mut count = 0usize;
        assert_eq!(
            airi_vrm_pages(guard.backend, handle, std::ptr::null_mut(), 0, &mut count),
            3
        );
        let mut pages = vec![std::mem::zeroed::<airi_render_page>(); count];
        assert_eq!(
            airi_vrm_pages(
                guard.backend,
                handle,
                pages.as_mut_ptr(),
                count,
                std::ptr::null_mut()
            ),
            0
        );
        assert_eq!(txt(pages[count - 1].name), "vrm-output");
        // frame_counts with all outs null on a live handle.
        assert_eq!(
            airi_vrm_frame_counts(
                guard.backend,
                handle,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            0
        );
        assert_eq!(airi_vrm_dispose(guard.backend, handle), 0);
    }
    assert_eq!(guard.released(), guard.registered());
}

#[test]
fn set_emotion_with_null_kind_defaults_to_motion() {
    let (guard, _file, handle) = loaded_guard();
    let tag = c("happy");
    unsafe {
        // Driver: null kind -> "motion" (see `anima_vrm_set_emotion`).
        assert_eq!(
            airi_vrm_set_emotion(
                guard.backend,
                handle,
                tag.as_ptr(),
                std::ptr::null(),
                0.5,
                42,
                9000
            ),
            0,
            "{}",
            guard.last_error()
        );
        let mut ot: *const c_char = std::ptr::null();
        let mut ok: *const c_char = std::ptr::null();
        let (mut inten, mut seq, mut ts) = (0.0f32, 0u64, 0i64);
        assert_eq!(
            airi_vrm_get_emotion(
                guard.backend,
                handle,
                &mut ot,
                &mut ok,
                &mut inten,
                &mut seq,
                &mut ts
            ),
            0
        );
        assert_eq!(txt(ot), "happy");
        assert_eq!(txt(ok), "motion");
        assert!((inten - 0.5).abs() < 1e-6);
        assert_eq!((seq, ts), (42, 9000));
        assert_eq!(airi_vrm_dispose(guard.backend, handle), 0);
    }
}

#[test]
fn render_with_draw_cap_short_by_one_returns_3() {
    let (guard, _file, handle) = loaded_guard();
    unsafe {
        let (mut v, mut i, mut d) = (0usize, 0usize, 0usize);
        assert_eq!(
            airi_vrm_frame_counts(guard.backend, handle, &mut v, &mut i, &mut d),
            0
        );
        assert_eq!((v, i, d), (3, 3, 1));
        let mut verts = vec![airi_render_vertex::default(); v];
        let mut indices = vec![0u32; i];
        let mut draws = vec![airi_render_draw::default(); d];
        assert_eq!(
            airi_vrm_render(
                guard.backend,
                handle,
                0.0,
                verts.as_mut_ptr(),
                v,
                indices.as_mut_ptr(),
                i,
                draws.as_mut_ptr(),
                d - 1
            ),
            3
        );
        assert!(
            guard.last_error().starts_with("airi_vrm_render: "),
            "{}",
            guard.last_error()
        );
        assert_eq!(airi_vrm_dispose(guard.backend, handle), 0);
    }
}

#[test]
fn failed_load_then_good_load_on_same_backend() {
    let guard = Guard::new(KIND_VRM);
    let file = minimal_vrm::expression_fixture();
    let missing = c("/definitely/missing/model.vrm");
    let mut sentinel = airi_render_handle {
        id: 0x1234,
        texture_id: 9,
    };
    let rc = unsafe { airi_vrm_load(guard.backend, missing.as_ptr(), &mut sentinel) };
    assert_eq!(rc, 2);
    assert_eq!(sentinel.id, 0x1234);
    assert_eq!(guard.registered(), 0, "failed load mints nothing");
    // Backend (and its lazily created renderer) survive the failure.
    let path = c(file.path().to_str().unwrap());
    let mut handle = airi_render_handle {
        id: 0,
        texture_id: 0,
    };
    unsafe {
        assert_eq!(
            airi_vrm_load(guard.backend, path.as_ptr(), &mut handle),
            0,
            "recovery load failed: {}",
            guard.last_error()
        );
        assert_ne!(handle.id, 0);
        assert_eq!(airi_vrm_dispose(guard.backend, handle), 0);
    }
    assert_eq!(guard.released(), guard.registered());
}

#[test]
fn ambient_phase_clamps_and_shutdown_with_live_model_then_reload() {
    let (guard, _file, handle) = loaded_guard();
    unsafe {
        // Driver clamps ambient to [0,1] (C++ passes through verbatim).
        assert_eq!(airi_vrm_set_ambient_phase(guard.backend, handle, 2.0), 0);
        let mut phase = 0.0f32;
        assert_eq!(
            airi_vrm_get_ambient_phase(guard.backend, handle, &mut phase),
            0
        );
        assert!((phase - 1.0).abs() < 1e-6, "ambient clamped high {phase}");
        assert_eq!(airi_vrm_set_ambient_phase(guard.backend, handle, -1.0), 0);
        assert_eq!(
            airi_vrm_get_ambient_phase(guard.backend, handle, &mut phase),
            0
        );
        assert!(phase.abs() < 1e-6, "ambient clamped low {phase}");
    }
    // Shutdown with a live model: destroys the Rust renderer and nulls the
    // slot. The C++ model table entry remains, so sink calls now fail in
    // the driver (rc 1, no "unknown handle" message) while dispose still
    // succeeds (table-only). then a fresh load re-creates the renderer.
    unsafe {
        airi_vrm_shutdown(guard.backend);
        assert_eq!(airi_vrm_set_lip_sync(guard.backend, handle, 0.5), 1);
        // Failure came from forwarding into a null plugin (driver error),
        // not `vrmFail`'s table guard, which would have recorded the
        // handle message: C++ `vrmFail` was never called on this path, so
        // lastError keeps the pre-shutdown value. Assert only that it is
        // not the table-guard message.
        assert_ne!(
            guard.last_error(),
            "airi_vrm_set_lip_sync: unknown handle",
            "post-shutdown failure must come from the driver, not the table guard"
        );
        assert_eq!(airi_vrm_dispose(guard.backend, handle), 0);
    }
    let file2 = minimal_vrm::expression_fixture();
    let path = c(file2.path().to_str().unwrap());
    let mut handle2 = airi_render_handle {
        id: 0,
        texture_id: 0,
    };
    unsafe {
        assert_eq!(
            airi_vrm_load(guard.backend, path.as_ptr(), &mut handle2),
            0,
            "reload after shutdown failed: {}",
            guard.last_error()
        );
        assert_ne!(handle2.id, 0);
        assert_eq!(airi_vrm_dispose(guard.backend, handle2), 0);
        airi_vrm_shutdown(guard.backend);
    }
    // Handle was disposed after shutdown (table-only dispose releases
    // nothing); handle2 disposed then final shutdown drops its renderer.
    assert_eq!(guard.registered(), guard.released());
}

#[test]
fn shutdown_on_fresh_backend_then_load_still_works() {
    let file = minimal_vrm::expression_fixture();
    let guard = Guard::new(KIND_VRM);
    unsafe {
        airi_vrm_shutdown(guard.backend); // no renderer yet: no-op
        airi_vrm_shutdown(guard.backend); // idempotent
        let path = c(file.path().to_str().unwrap());
        let mut handle = airi_render_handle {
            id: 0,
            texture_id: 0,
        };
        assert_eq!(
            airi_vrm_load(guard.backend, path.as_ptr(), &mut handle),
            0,
            "{}",
            guard.last_error()
        );
        assert_eq!(airi_vrm_dispose(guard.backend, handle), 0);
        airi_vrm_shutdown(guard.backend);
    }
    assert!(guard.registered() >= 1);
    assert_eq!(guard.released(), guard.registered());
}
