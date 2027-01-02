// SPDX-License-Identifier: MIT
//! Direct C-ABI tests for cpp/vrm_backend.h: the `airi_vrm_*` C++ dispatch
//! over a real `airi_render_backend` (created via `airi_render_create`), plus
//! the `anima_vrm_*` Rust-driver entry points the header declares. Expected
//! values come from vrm_backend.cpp (unknown-handle / null guards, clamp01 on
//! lip-sync and emotion intensity, page naming, rc 2 on load failure, rc 3 on
//! undersized render/page buffers) and the Rust driver (clamps ambient, null
//! emotion kind defaults to "motion", defaults 0/""/0).
//! The `w167_public_*` tests repeat the error paths through the public
//! `RenderBackend` wrapper (availability, invalid create/load, unknown-handle
//! getters) so the frozen-ABI codes are pinned at the surface callers use.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::contract::ffi::{
    airi_render_backend, airi_render_draw, airi_render_handle, airi_render_page, airi_render_vertex,
};
use anima_render::contract::{kind, CueStamp, RenderBackend, TextureRegistry};

#[path = "support/minimal_vrm.rs"]
mod minimal_vrm;

const KIND_VRM: i32 = 0;
const KIND_SPINE: i32 = 1;
const NO_TEXTURE: u32 = u32::MAX;

unsafe extern "C" {
    fn airi_render_create(
        kind: i32,
        register_texture: unsafe extern "C" fn(*mut c_void, u32, u32) -> u32,
        release_texture: unsafe extern "C" fn(*mut c_void, u32),
        ctx: *mut c_void,
    ) -> *mut airi_render_backend;
    fn airi_render_destroy(backend: *mut airi_render_backend);
    fn airi_render_last_error(backend: *mut airi_render_backend) -> *const c_char;
    fn airi_render_is_available(backend: *mut airi_render_backend) -> i32;

    fn airi_vrm_load(
        backend: *mut airi_render_backend,
        asset_path: *const c_char,
        out_handle: *mut airi_render_handle,
    ) -> i32;
    fn airi_vrm_pages(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        out_pages: *mut airi_render_page,
        page_cap: usize,
        out_count: *mut usize,
    ) -> i32;
    fn airi_vrm_frame_counts(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        out_vertices: *mut usize,
        out_indices: *mut usize,
        out_draws: *mut usize,
    ) -> i32;
    fn airi_vrm_render(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        delta_seconds: f32,
        out_vertices: *mut airi_render_vertex,
        vertex_cap: usize,
        out_indices: *mut u32,
        index_cap: usize,
        out_draws: *mut airi_render_draw,
        draw_cap: usize,
    ) -> i32;
    fn airi_vrm_set_lip_sync(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        weight: f32,
    ) -> i32;
    fn airi_vrm_set_emotion(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        tag: *const c_char,
        kind: *const c_char,
        intensity: f32,
        seq: u64,
        ts_ms: i64,
    ) -> i32;
    fn airi_vrm_set_ambient_phase(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        phase: f32,
    ) -> i32;
    fn airi_vrm_get_lip_sync(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        out_weight: *mut f32,
    ) -> i32;
    fn airi_vrm_get_emotion(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        out_tag: *mut *const c_char,
        out_kind: *mut *const c_char,
        out_intensity: *mut f32,
        out_seq: *mut u64,
        out_ts_ms: *mut i64,
    ) -> i32;
    fn airi_vrm_get_ambient_phase(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        out_phase: *mut f32,
    ) -> i32;
    fn airi_vrm_dispose(backend: *mut airi_render_backend, handle: airi_render_handle) -> i32;
    fn airi_vrm_shutdown(backend: *mut airi_render_backend);

    // Rust-driver entry points declared at the top of vrm_backend.h.
    fn anima_vrm_create(
        register: Option<unsafe extern "C" fn(*mut c_void, u32, u32) -> u32>,
        release: Option<unsafe extern "C" fn(*mut c_void, u32)>,
        ctx: *mut c_void,
        out_renderer: *mut *mut c_void,
    ) -> i32;
    fn anima_vrm_destroy(renderer: *mut c_void);
    fn anima_vrm_last_error(renderer: *const c_void) -> *const c_char;
    fn anima_vrm_load(
        renderer: *mut c_void,
        asset_path: *const c_char,
        out_id: *mut u64,
        out_texture_id: *mut u32,
    ) -> i32;
}

#[derive(Default)]
struct State {
    next: AtomicU32,
    registered: AtomicU32,
    released: AtomicU32,
}

impl State {
    fn new() -> Self {
        Self {
            next: AtomicU32::new(1),
            ..Self::default()
        }
    }
}

unsafe extern "C" fn register(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    // ctx is the State in direct-create tests; mint from a fresh counter there.
    let state = unsafe { &*(_ctx as *const State) };
    state.registered.fetch_add(1, Ordering::SeqCst);
    state.next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release(_ctx: *mut c_void, _id: u32) {
    let state = unsafe { &*(_ctx as *const State) };
    state.released.fetch_add(1, Ordering::SeqCst);
}

fn txt(p: *const c_char) -> String {
    assert!(!p.is_null(), "error pointer must not be null");
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}

/// Raw backend + registry state, destroyed/reclaimed on drop.
struct Backend {
    ptr: *mut airi_render_backend,
    state: *mut State,
}

impl Backend {
    fn new(kind: i32) -> Self {
        let state = Box::into_raw(Box::new(State::new()));
        let ptr = unsafe { airi_render_create(kind, register, release, state as *mut c_void) };
        assert!(!ptr.is_null(), "airi_render_create must not return null");
        Self { ptr, state }
    }
    fn last_error(&self) -> String {
        txt(unsafe { airi_render_last_error(self.ptr) })
    }
    fn registered(&self) -> u32 {
        unsafe { &*self.state }.registered.load(Ordering::SeqCst)
    }
    fn released(&self) -> u32 {
        unsafe { &*self.state }.released.load(Ordering::SeqCst)
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        unsafe {
            airi_render_destroy(self.ptr);
            drop(Box::from_raw(self.state));
        }
    }
}

/// VRM backend with the minimal triangle fixture loaded through airi_vrm_load.
struct Loaded {
    backend: Backend,
    _file: tempfile::NamedTempFile,
    handle: airi_render_handle,
    disposed: bool,
}

impl Loaded {
    fn new() -> Self {
        let backend = Backend::new(KIND_VRM);
        let file = minimal_vrm::expression_fixture();
        let path = c(file.path().to_str().unwrap());
        let mut handle = airi_render_handle {
            id: 0,
            texture_id: 0,
        };
        let rc = unsafe { airi_vrm_load(backend.ptr, path.as_ptr(), &mut handle) };
        assert_eq!(rc, 0, "airi_vrm_load failed: {}", backend.last_error());
        assert_ne!(handle.id, 0);
        assert_ne!(
            handle.texture_id, NO_TEXTURE,
            "platform must mint the output texture"
        );
        Self {
            backend,
            _file: file,
            handle,
            disposed: false,
        }
    }

    fn dispose(&mut self) {
        let rc = unsafe { airi_vrm_dispose(self.backend.ptr, self.handle) };
        assert_eq!(rc, 0, "dispose failed: {}", self.backend.last_error());
        self.disposed = true;
    }
}

impl Drop for Loaded {
    fn drop(&mut self) {
        if !self.disposed {
            unsafe {
                airi_vrm_dispose(self.backend.ptr, self.handle);
            }
        }
    }
}

fn sentinel_handle() -> airi_render_handle {
    airi_render_handle {
        id: 0xDEAD_BEEF,
        texture_id: 0x1234_5678,
    }
}

#[test]
fn w167_null_backend_fails_every_entrypoint_and_shutdown_is_noop() {
    let handle = sentinel_handle();
    let path = c("anything.vrm");
    let mut out_count = 99usize;
    let (mut nv, mut ni, mut nd) = (7usize, 8usize, 9usize);
    let mut weight = 0.5f32;
    let mut phase = 0.5f32;
    let mut tag: *const c_char = std::ptr::null();
    unsafe {
        assert_ne!(
            airi_vrm_load(std::ptr::null_mut(), path.as_ptr(), &mut sentinel_handle()),
            0
        );
        assert_ne!(
            airi_vrm_pages(
                std::ptr::null_mut(),
                handle,
                std::ptr::null_mut(),
                0,
                &mut out_count
            ),
            0
        );
        assert_ne!(
            airi_vrm_frame_counts(std::ptr::null_mut(), handle, &mut nv, &mut ni, &mut nd),
            0
        );
        assert_eq!((nv, ni, nd), (0, 0, 0), "null backend must zero the counts");
        assert_ne!(
            airi_vrm_render(
                std::ptr::null_mut(),
                handle,
                0.0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0
            ),
            0
        );
        assert_ne!(airi_vrm_set_lip_sync(std::ptr::null_mut(), handle, 0.5), 0);
        assert_ne!(
            airi_vrm_set_emotion(
                std::ptr::null_mut(),
                handle,
                c("happy").as_ptr(),
                std::ptr::null(),
                0.5,
                1,
                2
            ),
            0
        );
        assert_ne!(
            airi_vrm_set_ambient_phase(std::ptr::null_mut(), handle, 0.5),
            0
        );
        assert_ne!(
            airi_vrm_get_lip_sync(std::ptr::null_mut(), handle, &mut weight),
            0
        );
        assert_ne!(
            airi_vrm_get_ambient_phase(std::ptr::null_mut(), handle, &mut phase),
            0
        );
        assert_ne!(
            airi_vrm_get_emotion(
                std::ptr::null_mut(),
                handle,
                &mut tag,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            0
        );
        assert_ne!(airi_vrm_dispose(std::ptr::null_mut(), handle), 0);
        airi_vrm_shutdown(std::ptr::null_mut()); // must be a safe no-op
    }
}

#[test]
fn w167_load_null_arguments_and_wrong_kind_leave_out_handle_untouched() {
    let backend = Backend::new(KIND_VRM);
    let path = c("anything.vrm");
    let mut out = sentinel_handle();
    unsafe {
        assert_eq!(airi_vrm_load(backend.ptr, std::ptr::null(), &mut out), 1);
        assert_eq!(
            out,
            sentinel_handle(),
            "null path must not touch out_handle"
        );
        assert!(
            backend.last_error().contains("null argument"),
            "got: {}",
            backend.last_error()
        );
        assert_eq!(
            airi_vrm_load(backend.ptr, path.as_ptr(), std::ptr::null_mut()),
            1
        );
    }
    assert_eq!(backend.registered(), 0);

    let spine = Backend::new(KIND_SPINE);
    let mut out2 = sentinel_handle();
    let rc = unsafe { airi_vrm_load(spine.ptr, path.as_ptr(), &mut out2) };
    assert_eq!(rc, 1, "non-VRM backend must be rejected");
    assert_eq!(out2, sentinel_handle());
    assert!(
        spine.last_error().contains("not a VRM backend"),
        "got: {}",
        spine.last_error()
    );
    assert_eq!(spine.registered(), 0);
}

#[test]
fn w167_load_missing_file_returns_2_mints_nothing_and_preserves_out_handle() {
    let backend = Backend::new(KIND_VRM);
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("definitely-missing.vrm");
    let path = c(missing.to_str().unwrap());
    let mut out = sentinel_handle();
    let rc = unsafe { airi_vrm_load(backend.ptr, path.as_ptr(), &mut out) };
    assert_eq!(rc, 2, "driver load failure must surface as 2, got {rc}");
    assert_eq!(
        out,
        sentinel_handle(),
        "failed load must not write out_handle"
    );
    assert!(
        backend.last_error().contains("airi_vrm_load:"),
        "error must carry the airi_vrm_load prefix, got: {}",
        backend.last_error()
    );
    assert_eq!(
        backend.registered(),
        0,
        "missing model must mint no textures"
    );
    assert_eq!(backend.released(), 0);
    // The failure must not poison the backend: a later valid load succeeds.
    let file = minimal_vrm::expression_fixture();
    let good = c(file.path().to_str().unwrap());
    let mut handle = airi_render_handle {
        id: 0,
        texture_id: 0,
    };
    assert_eq!(
        unsafe { airi_vrm_load(backend.ptr, good.as_ptr(), &mut handle) },
        0
    );
    assert_ne!(handle.id, 0);
    assert_eq!(unsafe { airi_vrm_dispose(backend.ptr, handle) }, 0);
}

#[test]
fn w167_pages_names_sizes_sizing_call_and_undersized_cap() {
    let mut loaded = Loaded::new();
    let b = &loaded.backend;
    // Sizing call: null buffer, cap 0 -> rc 3 with the count written.
    let mut count = 0usize;
    let rc = unsafe { airi_vrm_pages(b.ptr, loaded.handle, std::ptr::null_mut(), 0, &mut count) };
    assert!(count >= 2, "expected base page(s) plus output, got {count}");
    assert_eq!(rc, 3, "count > cap must report 3 even for the sizing call");

    // Undersized real buffer -> rc 3, count still written.
    let mut small = vec![
        airi_render_page {
            name: std::ptr::null(),
            width: 0,
            height: 0,
            format: -1,
            premultiplied_alpha: -1,
            pixels: std::ptr::null(),
            pixels_len: 0,
        };
        count - 1
    ];
    let mut count2 = 0usize;
    let rc = unsafe {
        airi_vrm_pages(
            b.ptr,
            loaded.handle,
            small.as_mut_ptr(),
            count - 1,
            &mut count2,
        )
    };
    assert_eq!(rc, 3);
    assert_eq!(count2, count);

    // Full read.
    let mut pages = vec![
        airi_render_page {
            name: std::ptr::null(),
            width: 0,
            height: 0,
            format: -1,
            premultiplied_alpha: -1,
            pixels: std::ptr::null(),
            pixels_len: 0,
        };
        count
    ];
    let mut count3 = 0usize;
    let rc =
        unsafe { airi_vrm_pages(b.ptr, loaded.handle, pages.as_mut_ptr(), count, &mut count3) };
    assert_eq!(rc, 0, "full page read failed: {}", b.last_error());
    assert_eq!(count3, count);
    for (i, page) in pages.iter().enumerate() {
        let name = txt(page.name);
        let expected_name = if i + 1 == count {
            "vrm-output".to_string()
        } else {
            format!("vrm-page-{i}")
        };
        assert_eq!(name, expected_name, "page {i} name");
        assert_eq!(page.format, 0, "page {i} must be RGBA8");
        assert_eq!(
            page.premultiplied_alpha, 0,
            "page {i} must not be premultiplied"
        );
        assert!(!page.pixels.is_null(), "page {i} must carry pixels");
        assert_eq!(
            page.pixels_len,
            page.width as usize * page.height as usize * 4,
            "page {i} pixels must be tightly packed RGBA8"
        );
        let bytes = unsafe { std::slice::from_raw_parts(page.pixels, page.pixels_len) };
        assert!(bytes.iter().any(|x| *x != 0), "page {i} is blank");
    }
    let output = pages.last().unwrap();
    assert_eq!(
        (output.width, output.height),
        (512, 512),
        "shaded output surface"
    );
    assert!(
        output.pixels_len > 4,
        "output must be larger than the 1x1 base page"
    );
    let first = &pages[0];
    assert_eq!(
        (first.width, first.height),
        (1, 1),
        "fixture base colour is 1x1"
    );
    loaded.dispose();
}

#[test]
fn w167_frame_counts_loaded_unknown_zeroes_and_null_outs_skipped() {
    let mut loaded = Loaded::new();
    let b = &loaded.backend;
    let (mut nv, mut ni, mut nd) = (99usize, 99usize, 99usize);
    let rc = unsafe { airi_vrm_frame_counts(b.ptr, loaded.handle, &mut nv, &mut ni, &mut nd) };
    assert_eq!(rc, 0, "frame counts failed: {}", b.last_error());
    assert_eq!((nv, ni, nd), (3, 3, 1), "minimal triangle frame");

    // Null outs are skipped individually.
    let mut ni2 = 99usize;
    let rc = unsafe {
        airi_vrm_frame_counts(
            b.ptr,
            loaded.handle,
            std::ptr::null_mut(),
            &mut ni2,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, 0);
    assert_eq!(ni2, 3);

    // Unknown handle: rc 1, outs zeroed, loud error.
    let (mut uv, mut ui, mut ud) = (11usize, 22usize, 33usize);
    let rc = unsafe { airi_vrm_frame_counts(b.ptr, sentinel_handle(), &mut uv, &mut ui, &mut ud) };
    assert_eq!(rc, 1);
    assert_eq!((uv, ui, ud), (0, 0, 0));
    assert!(
        b.last_error().contains("unknown handle"),
        "got: {}",
        b.last_error()
    );
    loaded.dispose();
}

#[test]
fn w167_render_serializes_triangle_and_rejects_undersized_caps() {
    let mut loaded = Loaded::new();
    let b = &loaded.backend;
    // Full lip-sync morphs vertex 0 up by the aa delta (0.5) at weight 1.
    assert_eq!(
        unsafe { airi_vrm_set_lip_sync(b.ptr, loaded.handle, 1.0) },
        0
    );

    let mut vertices = vec![airi_render_vertex::default(); 3];
    let mut indices = vec![0u32; 3];
    let mut draws = vec![airi_render_draw::default(); 1];
    let rc = unsafe {
        airi_vrm_render(
            b.ptr,
            loaded.handle,
            1.0 / 60.0,
            vertices.as_mut_ptr(),
            3,
            indices.as_mut_ptr(),
            3,
            draws.as_mut_ptr(),
            1,
        )
    };
    assert_eq!(rc, 0, "render failed: {}", b.last_error());
    assert!(
        (vertices[0].y - 0.5).abs() < 1e-5,
        "lip-sync 1.0 must raise vertex 0 by the aa morph delta, got {}",
        vertices[0].y
    );
    let mut sorted = indices.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, vec![0, 1, 2]);
    let draw = draws[0];
    assert_eq!((draw.vertex_offset, draw.vertex_count), (0, 3));
    assert_eq!((draw.index_offset, draw.index_count), (0, 3));
    // The draw must target the shaded-output page (last page).
    let mut count = 0usize;
    assert_eq!(
        unsafe { airi_vrm_pages(b.ptr, loaded.handle, std::ptr::null_mut(), 0, &mut count) },
        3
    );
    assert_eq!(
        draw.page as usize,
        count - 1,
        "draw must index the vrm-output page"
    );

    // Each undersized cap independently fails with rc 3.
    for (vc, ic, dc) in [(2usize, 3usize, 1usize), (3, 2, 1), (3, 3, 0)] {
        let rc = unsafe {
            airi_vrm_render(
                b.ptr,
                loaded.handle,
                0.0,
                vertices.as_mut_ptr(),
                vc,
                indices.as_mut_ptr(),
                ic,
                draws.as_mut_ptr(),
                dc,
            )
        };
        assert_eq!(rc, 3, "caps ({vc},{ic},{dc}) must fail undersized");
    }
    loaded.dispose();
}

#[test]
fn w167_lip_sync_and_ambient_phase_clamp_and_roundtrip() {
    let mut loaded = Loaded::new();
    let b = &loaded.backend;
    let mut lip = -1.0f32;
    let mut phase = -1.0f32;
    // Fresh-load defaults.
    assert_eq!(
        unsafe { airi_vrm_get_lip_sync(b.ptr, loaded.handle, &mut lip) },
        0
    );
    assert_eq!(lip, 0.0);
    assert_eq!(
        unsafe { airi_vrm_get_ambient_phase(b.ptr, loaded.handle, &mut phase) },
        0
    );
    assert_eq!(phase, 0.0);

    for (input, expected) in [(0.25f32, 0.25f32), (2.0, 1.0), (-0.5, 0.0), (1.0, 1.0)] {
        assert_eq!(
            unsafe { airi_vrm_set_lip_sync(b.ptr, loaded.handle, input) },
            0
        );
        assert_eq!(
            unsafe { airi_vrm_get_lip_sync(b.ptr, loaded.handle, &mut lip) },
            0
        );
        assert!(
            (lip - expected).abs() < 1e-6,
            "lip {input} -> {lip}, expected {expected}"
        );
        assert_eq!(
            unsafe { airi_vrm_set_ambient_phase(b.ptr, loaded.handle, input) },
            0
        );
        assert_eq!(
            unsafe { airi_vrm_get_ambient_phase(b.ptr, loaded.handle, &mut phase) },
            0
        );
        assert!(
            (phase - expected).abs() < 1e-6,
            "ambient {input} -> {phase}, expected {expected} (Rust driver clamps)"
        );
    }
    loaded.dispose();
}

#[test]
fn w167_emotion_roundtrip_clamps_intensity_and_defaults_null_kind() {
    let mut loaded = Loaded::new();
    let b = &loaded.backend;
    let mut tag: *const c_char = std::ptr::null();
    let mut kind: *const c_char = std::ptr::null();
    let (mut intensity, mut seq, mut ts_ms) = (-1.0f32, 9u64, 9i64);
    // Defaults before any cue.
    assert_eq!(
        unsafe {
            airi_vrm_get_emotion(
                b.ptr,
                loaded.handle,
                &mut tag,
                &mut kind,
                &mut intensity,
                &mut seq,
                &mut ts_ms,
            )
        },
        0
    );
    assert_eq!(
        (txt(tag), txt(kind), intensity, seq, ts_ms),
        (String::new(), String::new(), 0.0, 0, 0)
    );

    let happy = c("happy");
    let emotion = c("emotion");
    assert_eq!(
        unsafe {
            airi_vrm_set_emotion(
                b.ptr,
                loaded.handle,
                happy.as_ptr(),
                emotion.as_ptr(),
                2.0,
                42,
                1234,
            )
        },
        0
    );
    assert_eq!(
        unsafe {
            airi_vrm_get_emotion(
                b.ptr,
                loaded.handle,
                &mut tag,
                &mut kind,
                &mut intensity,
                &mut seq,
                &mut ts_ms,
            )
        },
        0
    );
    assert_eq!(txt(tag), "happy");
    assert_eq!(txt(kind), "emotion");
    assert!(
        (intensity - 1.0).abs() < 1e-6,
        "intensity 2.0 must clamp to 1.0, got {intensity}"
    );
    assert_eq!((seq, ts_ms), (42, 1234));

    // Null kind defaults to "motion" in the Rust driver.
    let relaxed = c("relaxed");
    assert_eq!(
        unsafe {
            airi_vrm_set_emotion(
                b.ptr,
                loaded.handle,
                relaxed.as_ptr(),
                std::ptr::null(),
                0.5,
                43,
                -5,
            )
        },
        0
    );
    assert_eq!(
        unsafe {
            airi_vrm_get_emotion(
                b.ptr,
                loaded.handle,
                &mut tag,
                &mut kind,
                &mut intensity,
                &mut seq,
                &mut ts_ms,
            )
        },
        0
    );
    assert_eq!(
        (txt(tag), txt(kind)),
        ("relaxed".to_string(), "motion".to_string())
    );
    assert!((intensity - 0.5).abs() < 1e-6);
    assert_eq!((seq, ts_ms), (43, -5));

    // Null tag is rejected and the previous cue survives.
    assert_ne!(
        unsafe {
            airi_vrm_set_emotion(
                b.ptr,
                loaded.handle,
                std::ptr::null(),
                emotion.as_ptr(),
                1.0,
                44,
                0,
            )
        },
        0
    );
    assert_eq!(
        unsafe {
            airi_vrm_get_emotion(
                b.ptr,
                loaded.handle,
                &mut tag,
                &mut kind,
                &mut intensity,
                &mut seq,
                &mut ts_ms,
            )
        },
        0
    );
    assert_eq!(
        txt(tag),
        "relaxed",
        "rejected cue must not clobber the live one"
    );
    loaded.dispose();
}

#[test]
fn w167_unknown_handle_fails_loudly_on_every_sink_and_page_read() {
    let mut loaded = Loaded::new();
    let b = &loaded.backend;
    let unknown = sentinel_handle();
    let mut weight = 0.0f32;
    let mut count = 77usize;
    let happy = c("happy");
    let cases: Vec<(&str, i32)> = vec![
        ("pages", unsafe {
            airi_vrm_pages(b.ptr, unknown, std::ptr::null_mut(), 0, &mut count)
        }),
        ("set_lip_sync", unsafe {
            airi_vrm_set_lip_sync(b.ptr, unknown, 0.5)
        }),
        ("set_emotion", unsafe {
            airi_vrm_set_emotion(b.ptr, unknown, happy.as_ptr(), std::ptr::null(), 0.5, 1, 1)
        }),
        ("set_ambient_phase", unsafe {
            airi_vrm_set_ambient_phase(b.ptr, unknown, 0.5)
        }),
        ("get_lip_sync", unsafe {
            airi_vrm_get_lip_sync(b.ptr, unknown, &mut weight)
        }),
        ("get_ambient_phase", unsafe {
            airi_vrm_get_ambient_phase(b.ptr, unknown, &mut weight)
        }),
        ("render", unsafe {
            airi_vrm_render(
                b.ptr,
                unknown,
                0.0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
            )
        }),
    ];
    for (name, rc) in cases {
        assert_ne!(rc, 0, "{name} on an unknown handle must fail");
    }
    let mut tag: *const c_char = std::ptr::null();
    assert_ne!(
        unsafe {
            airi_vrm_get_emotion(
                b.ptr,
                unknown,
                &mut tag,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    assert!(
        b.last_error().contains("unknown handle"),
        "last error must name the failure, got: {}",
        b.last_error()
    );
    // The live model is untouched by the unknown-handle probes.
    assert_eq!(
        unsafe { airi_vrm_set_lip_sync(b.ptr, loaded.handle, 0.25) },
        0
    );
    assert_eq!(
        unsafe { airi_vrm_get_lip_sync(b.ptr, loaded.handle, &mut weight) },
        0
    );
    assert!((weight - 0.25).abs() < 1e-6);
    loaded.dispose();
}

#[test]
fn w167_getters_reject_null_required_outs_but_tolerate_null_optionals() {
    let mut loaded = Loaded::new();
    let b = &loaded.backend;
    assert_eq!(
        unsafe { airi_vrm_set_lip_sync(b.ptr, loaded.handle, 0.75) },
        0
    );
    assert_ne!(
        unsafe { airi_vrm_get_lip_sync(b.ptr, loaded.handle, std::ptr::null_mut()) },
        0
    );
    assert_ne!(
        unsafe { airi_vrm_get_ambient_phase(b.ptr, loaded.handle, std::ptr::null_mut()) },
        0
    );

    let happy = c("happy");
    assert_eq!(
        unsafe {
            airi_vrm_set_emotion(
                b.ptr,
                loaded.handle,
                happy.as_ptr(),
                std::ptr::null(),
                0.5,
                7,
                8,
            )
        },
        0
    );
    // out_tag is required.
    assert_ne!(
        unsafe {
            airi_vrm_get_emotion(
                b.ptr,
                loaded.handle,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    // Every other out may be null; only the tag comes back.
    let mut tag: *const c_char = std::ptr::null();
    assert_eq!(
        unsafe {
            airi_vrm_get_emotion(
                b.ptr,
                loaded.handle,
                &mut tag,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    assert_eq!(txt(tag), "happy");
    loaded.dispose();
}

#[test]
fn w167_dispose_releases_every_texture_once_is_idempotent_and_forgets_handle() {
    let mut loaded = Loaded::new();
    let ptr = loaded.backend.ptr;
    let registered = loaded.backend.registered();
    assert!(registered > 0, "load must mint platform textures");
    assert_eq!(loaded.backend.released(), 0);

    loaded.dispose();
    assert_eq!(
        loaded.backend.released(),
        registered,
        "dispose must release each minted id once"
    );

    // Idempotent: second dispose succeeds and releases nothing more.
    assert_eq!(unsafe { airi_vrm_dispose(ptr, loaded.handle) }, 0);
    assert_eq!(loaded.backend.released(), registered);

    // The handle is forgotten: sinks now fail loudly.
    let mut weight = 0.0f32;
    assert_ne!(unsafe { airi_vrm_set_lip_sync(ptr, loaded.handle, 0.5) }, 0);
    assert_ne!(
        unsafe { airi_vrm_get_lip_sync(ptr, loaded.handle, &mut weight) },
        0
    );
    assert!(
        loaded.backend.last_error().contains("unknown handle"),
        "post-dispose error must be loud, got: {}",
        loaded.backend.last_error()
    );
}

#[test]
fn w167_anima_create_guards_and_null_instance_error() {
    let state = Box::into_raw(Box::new(State::new()));
    let ctx = state as *mut c_void;
    // Null out_renderer cannot be written.
    assert_ne!(
        unsafe { anima_vrm_create(Some(register), Some(release), ctx, std::ptr::null_mut()) },
        0
    );
    // Null register callback is rejected and out is left untouched.
    let sentinel: *mut c_void = 0x1234 as *mut c_void;
    let mut out: *mut c_void = sentinel;
    assert_ne!(
        unsafe { anima_vrm_create(None, Some(release), ctx, &mut out) },
        0
    );
    assert_eq!(out, sentinel, "rejected create must not write out_renderer");
    // Null instance error message + safe destroy.
    assert_eq!(
        txt(unsafe { anima_vrm_last_error(std::ptr::null()) }),
        "vrm: null instance"
    );
    unsafe { anima_vrm_destroy(std::ptr::null_mut()) };
    // Load on a null renderer fails without touching outs.
    let path = c("anything.vrm");
    let mut id = 55u64;
    let mut tex = 66u32;
    assert_ne!(
        unsafe { anima_vrm_load(std::ptr::null_mut(), path.as_ptr(), &mut id, &mut tex) },
        0
    );
    assert_eq!((id, tex), (55, 66));
    // A valid create/destroy pair works and destroy is null-tolerant.
    let mut raw: *mut c_void = std::ptr::null_mut();
    assert_eq!(
        unsafe { anima_vrm_create(Some(register), Some(release), ctx, &mut raw) },
        0
    );
    assert!(!raw.is_null());
    assert_eq!(txt(unsafe { anima_vrm_last_error(raw) }), "");
    unsafe {
        anima_vrm_destroy(raw);
        anima_vrm_destroy(std::ptr::null_mut());
        drop(Box::from_raw(state));
    }
}

// ---------------------------------------------------------------------------
// Public Rust API (`RenderBackend`) surface: same frozen error paths, seen
// through the safe wrapper callers actually use.
// ---------------------------------------------------------------------------

fn public_backend(kind_value: i32) -> (RenderBackend, *mut State) {
    let state = Box::into_raw(Box::new(State::new()));
    let registry = TextureRegistry::new(register, release, state as *mut c_void);
    (RenderBackend::create(kind_value, registry), state)
}

fn cleanup_public(backend: RenderBackend, state: *mut State) {
    drop(backend);
    unsafe { drop(Box::from_raw(state)) };
}

#[test]
fn w167_public_availability_reports_compiled_kinds_and_rejects_unknown() {
    // airi_render_is_available: null -> 0, VRM -> 1, everything else -> 0.
    assert_eq!(
        unsafe { airi_render_is_available(core::ptr::null_mut()) },
        0
    );
    for (k, expected) in [
        (KIND_VRM, true),
        (kind::INOCHI2D, false),
    ] {
        let (backend, state) = public_backend(k);
        assert_eq!(backend.is_available(), expected, "kind {k} availability");
        cleanup_public(backend, state);
    }
    for unsupported in [KIND_SPINE, 99, -1] {
        let state = Box::into_raw(Box::new(State::new()));
        let registry = TextureRegistry::new(register, release, state as *mut c_void);
        assert!(
            RenderBackend::try_create(unsupported, registry).is_err(),
            "kind {unsupported} must be rejected"
        );
        unsafe { drop(Box::from_raw(state)) };
    }
}

#[test]
fn w167_public_create_with_unknown_kind_is_unavailable_and_fails_load() {
    let state = Box::into_raw(Box::new(State::new()));
    let registry = TextureRegistry::new(register, release, state as *mut c_void);
    let err = RenderBackend::try_create(99, registry)
        .err()
        .expect("unknown kind must fail loudly");
    assert!(
        err.to_string().contains("unsupported model kind"),
        "got: {err}"
    );
    unsafe { drop(Box::from_raw(state)) };
}

#[test]
fn w167_public_load_invalid_inputs_fail_without_minting() {
    let (mut backend, state) = public_backend(KIND_VRM);
    assert!(backend.is_available());

    // Empty path and missing file both fail; nothing is minted.
    let dir = tempfile::tempdir().unwrap();
    for bad in ["", dir.path().join("missing.vrm").to_str().unwrap()] {
        let err = backend.load(bad).expect_err("invalid load must fail");
        assert!(
            !err.to_string().is_empty(),
            "error must be non-empty for {bad:?}"
        );
    }
    let s = unsafe { &*state };
    assert_eq!(
        s.registered.load(Ordering::SeqCst),
        0,
        "failed loads mint nothing"
    );
    assert_eq!(s.released.load(Ordering::SeqCst), 0);

    // A corrupt (non-glTF) file fails the same way.
    let corrupt = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
    std::fs::write(corrupt.path(), b"not a vrm at all").unwrap();
    let err = backend
        .load(corrupt.path().to_str().unwrap())
        .expect_err("corrupt load must fail");
    assert!(!err.to_string().is_empty());
    // No leak: anything minted during the failed parse must be rolled back.
    assert_eq!(
        s.registered.load(Ordering::SeqCst),
        s.released.load(Ordering::SeqCst),
        "failed corrupt load must not leak minted textures"
    );

    // The backend is not poisoned: a valid load still succeeds afterwards.
    let file = minimal_vrm::expression_fixture();
    let handle = backend
        .load(file.path().to_str().unwrap())
        .expect("valid load after failures");
    assert_ne!(handle.id, 0);
    assert_ne!(handle.texture_id, NO_TEXTURE);
    backend.dispose(handle).expect("dispose");
    cleanup_public(backend, state);
}

#[test]
fn w167_public_unknown_handle_getters_and_setters_fail_loudly() {
    let (mut backend, state) = public_backend(KIND_VRM);
    let unknown = sentinel_handle();

    for (what, result) in [
        ("get_lip_sync", backend.get_lip_sync(unknown).map(|_| ())),
        (
            "get_ambient_phase",
            backend.get_ambient_phase(unknown).map(|_| ()),
        ),
        ("get_emotion", backend.get_emotion(unknown).map(|_| ())),
        ("set_lip_sync", backend.set_lip_sync(unknown, 0.5)),
        ("set_ambient_phase", backend.set_ambient_phase(unknown, 0.5)),
        (
            "set_emotion",
            backend.set_emotion(unknown, "happy", "emotion", 0.5, CueStamp::default()),
        ),
    ] {
        let err = result.expect_err(&format!("{what} on unknown handle must fail"));
        assert!(
            err.to_string().contains("unknown handle"),
            "{what} error must name the failure, got: {err}"
        );
    }
    let err = backend
        .pages(unknown)
        .expect_err("pages on unknown handle must fail");
    assert!(err.to_string().contains("unknown handle"), "got: {err}");
    let err = backend
        .render(unknown, 0.0)
        .expect_err("render on unknown handle must fail");
    assert!(err.to_string().contains("unknown handle"), "got: {err}");

    // Dispose stays idempotent even for a handle that never existed.
    backend
        .dispose(unknown)
        .expect("unknown-handle dispose is idempotent");
    cleanup_public(backend, state);
}

#[test]
fn w167_public_disposed_handle_getters_fail_and_dispose_stays_idempotent() {
    let (mut backend, state) = public_backend(KIND_VRM);
    let file = minimal_vrm::expression_fixture();
    let handle = backend.load(file.path().to_str().unwrap()).expect("load");
    let s = unsafe { &*state };
    let registered = s.registered.load(Ordering::SeqCst);
    assert!(registered > 0, "load must mint platform textures");

    backend.dispose(handle).expect("first dispose");
    assert_eq!(s.released.load(Ordering::SeqCst), registered);
    backend
        .dispose(handle)
        .expect("second dispose is idempotent");
    assert_eq!(
        s.released.load(Ordering::SeqCst),
        registered,
        "no double release"
    );

    let err = backend
        .get_lip_sync(handle)
        .expect_err("get on disposed handle must fail");
    assert!(err.to_string().contains("unknown handle"), "got: {err}");
    let err = backend
        .get_emotion(handle)
        .expect_err("emotion on disposed handle must fail");
    assert!(err.to_string().contains("unknown handle"), "got: {err}");
    cleanup_public(backend, state);
}

#[test]
fn w167_public_sinks_roundtrip_through_wrapper() {
    let (mut backend, state) = public_backend(KIND_VRM);
    let file = minimal_vrm::expression_fixture();
    let handle = backend.load(file.path().to_str().unwrap()).expect("load");

    // Defaults before any cue.
    assert_eq!(backend.get_lip_sync(handle).unwrap(), 0.0);
    assert_eq!(backend.get_ambient_phase(handle).unwrap(), 0.0);
    let (tag, ckind, intensity, stamp) = backend.get_emotion(handle).unwrap();
    assert_eq!(
        (tag.as_str(), ckind.as_str(), intensity, stamp),
        ("", "", 0.0, CueStamp::default())
    );

    backend.set_lip_sync(handle, 0.4).unwrap();
    backend
        .set_emotion(
            handle,
            "happy",
            "emotion",
            0.8,
            CueStamp { seq: 3, ts_ms: 99 },
        )
        .unwrap();
    backend.set_ambient_phase(handle, 0.2).unwrap();

    assert!((backend.get_lip_sync(handle).unwrap() - 0.4).abs() < 1e-6);
    assert!((backend.get_ambient_phase(handle).unwrap() - 0.2).abs() < 1e-6);
    let (tag, ckind, intensity, stamp) = backend.get_emotion(handle).unwrap();
    assert_eq!((tag.as_str(), ckind.as_str()), ("happy", "emotion"));
    assert!((intensity - 0.8).abs() < 1e-6);
    assert_eq!(stamp, CueStamp { seq: 3, ts_ms: 99 });
    backend.dispose(handle).expect("dispose");
    cleanup_public(backend, state);
}
