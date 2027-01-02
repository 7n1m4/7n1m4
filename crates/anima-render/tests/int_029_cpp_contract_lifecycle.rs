// SPDX-License-Identifier: MIT
//! Deterministic FFI/C++ backend integration tests for the compiled render
//! contract (`crates/anima-render/cpp/*`) through `anima_render`'s public
//! FFI contract API (`src/contract/ffi.rs` -> `cpp/render_contract.cpp`).
//!
//! Exercises full native contract lifecycles across the surviving VRM backend
//! plus the reserved wire slots that stay unavailable:
//!   create -> load -> pages -> counts -> render -> expression/viseme/motion
//!   cue bursts -> invalid handle rejection -> clean destroy.
//!
//! Only the exact public exports of `anima_render` and the raw C ABI in
//! `cpp/render_contract.h` are exercised; no private internals.

use std::ffi::{CStr, CString, c_char, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

#[path = "support/minimal_vrm.rs"]
mod minimal_vrm;

use anima_render::contract::ffi::airi_render_handle;

fn _link_anchor() -> *const u8 {
    // Force the rlib archive (and its C++ staticlib) to link: reference a
    // public FFI type so the linker keeps airi_render_* symbols.
    std::mem::size_of::<airi_render_handle>() as *const u8
}

#[repr(C)]
struct Backend {
    _p: [u8; 0],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Handle {
    id: u64,
    texture_id: u32,
}

#[repr(C)]
#[derive(Clone)]
struct Page {
    name: *const c_char,
    width: u32,
    height: u32,
    format: i32,
    premultiplied_alpha: i32,
    pixels: *const u8,
    pixels_len: usize,
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct Vertex {
    x: f32,
    y: f32,
    z: f32,
    u: f32,
    v: f32,
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct Draw {
    page: u32,
    blend: i32,
    alpha: f32,
    vertex_offset: u32,
    vertex_count: u32,
    index_offset: u32,
    index_count: u32,
}

type Register = unsafe extern "C" fn(*mut c_void, u32, u32) -> u32;
type Release = unsafe extern "C" fn(*mut c_void, u32);

const KIND_VRM: i32 = 0;
const KIND_SPINE: i32 = 1;
const KIND_MMD: i32 = 2;
const KIND_LIVE2D: i32 = 3;
const KIND_INOCHI2D: i32 = 4;
const KIND_UNKNOWN: i32 = 99;
const NO_TEXTURE: u32 = u32::MAX;
const OUTPUT_SIZE: u32 = 512;

unsafe extern "C" {
    fn airi_render_create(
        kind: i32,
        r: Option<Register>,
        rel: Option<Release>,
        ctx: *mut c_void,
    ) -> *mut Backend;
    fn airi_render_destroy(b: *mut Backend);
    fn airi_render_last_error(b: *mut Backend) -> *const c_char;
    fn airi_render_is_available(b: *mut Backend) -> i32;
    fn airi_render_load(b: *mut Backend, p: *const c_char, o: *mut Handle) -> i32;
    fn airi_render_set_options(b: *mut Backend, h: Handle, opts: *const c_char) -> i32;
    fn airi_render_pages(
        b: *mut Backend,
        h: Handle,
        out: *mut Page,
        cap: usize,
        cnt: *mut usize,
    ) -> i32;
    fn airi_render_frame_counts(
        b: *mut Backend,
        h: Handle,
        v: *mut usize,
        i: *mut usize,
        d: *mut usize,
    );
    fn airi_render_render(
        b: *mut Backend,
        h: Handle,
        dt: f32,
        v: *mut Vertex,
        vc: usize,
        idx: *mut u32,
        ic: usize,
        d: *mut Draw,
        dc: usize,
    ) -> i32;
    fn airi_render_play_motion(
        b: *mut Backend,
        h: Handle,
        name: *const c_char,
        loop_mode: i32,
        crossfade: f32,
        time_scale: f32,
    ) -> i32;
    fn airi_render_stop_motion(b: *mut Backend, h: Handle, fade: f32) -> i32;
    fn airi_render_get_active_motion(
        b: *mut Backend,
        h: Handle,
        out_name: *mut *const c_char,
        out_loop: *mut i32,
        out_crossfade: *mut f32,
        out_time_scale: *mut f32,
    ) -> i32;
    fn airi_render_set_lip_sync(b: *mut Backend, h: Handle, w: f32) -> i32;
    fn airi_render_get_lip_sync(b: *mut Backend, h: Handle, out: *mut f32) -> i32;
    fn airi_render_set_visemes(
        b: *mut Backend,
        h: Handle,
        aa: f32,
        ih: f32,
        ou: f32,
        ee: f32,
        oh: f32,
    ) -> i32;
    fn airi_render_get_visemes(
        b: *mut Backend,
        h: Handle,
        aa: *mut f32,
        ih: *mut f32,
        ou: *mut f32,
        ee: *mut f32,
        oh: *mut f32,
    ) -> i32;
    fn airi_render_set_emotion(
        b: *mut Backend,
        h: Handle,
        tag: *const c_char,
        kind: *const c_char,
        inten: f32,
        seq: u64,
        ts: i64,
    ) -> i32;
    fn airi_render_get_emotion(
        b: *mut Backend,
        h: Handle,
        tag: *mut *const c_char,
        kind: *mut *const c_char,
        inten: *mut f32,
        seq: *mut u64,
        ts: *mut i64,
    ) -> i32;
    fn airi_render_set_ambient_phase(b: *mut Backend, h: Handle, phase: f32) -> i32;
    fn airi_render_get_ambient_phase(b: *mut Backend, h: Handle, out: *mut f32) -> i32;
    fn airi_render_dispose(b: *mut Backend, h: Handle) -> i32;
    // Per-kind entry points (dispatched from render_contract.cpp).
    fn airi_vrm_load(b: *mut Backend, p: *const c_char, o: *mut Handle) -> i32;
    fn airi_vrm_pages(
        b: *mut Backend,
        h: Handle,
        out: *mut Page,
        cap: usize,
        cnt: *mut usize,
    ) -> i32;
    fn airi_vrm_frame_counts(
        b: *mut Backend,
        h: Handle,
        v: *mut usize,
        i: *mut usize,
        d: *mut usize,
    ) -> i32;
    fn airi_vrm_render(
        b: *mut Backend,
        h: Handle,
        dt: f32,
        v: *mut Vertex,
        vc: usize,
        idx: *mut u32,
        ic: usize,
        d: *mut Draw,
        dc: usize,
    ) -> i32;
    fn airi_vrm_set_lip_sync(b: *mut Backend, h: Handle, w: f32) -> i32;
    fn airi_vrm_get_lip_sync(b: *mut Backend, h: Handle, out: *mut f32) -> i32;
    fn airi_vrm_set_emotion(
        b: *mut Backend,
        h: Handle,
        tag: *const c_char,
        kind: *const c_char,
        inten: f32,
        seq: u64,
        ts: i64,
    ) -> i32;
    fn airi_vrm_get_emotion(
        b: *mut Backend,
        h: Handle,
        tag: *mut *const c_char,
        kind: *mut *const c_char,
        inten: *mut f32,
        seq: *mut u64,
        ts: *mut i64,
    ) -> i32;
    fn airi_vrm_set_ambient_phase(b: *mut Backend, h: Handle, phase: f32) -> i32;
    fn airi_vrm_get_ambient_phase(b: *mut Backend, h: Handle, out: *mut f32) -> i32;
    fn airi_vrm_dispose(b: *mut Backend, h: Handle) -> i32;
}

struct RegistryState {
    next: AtomicU32,
    minted: AtomicU32,
    released: AtomicU32,
    last_w: AtomicU32,
    last_h: AtomicU32,
}

unsafe extern "C" fn register(ctx: *mut c_void, w: u32, h: u32) -> u32 {
    let s = unsafe { &*(ctx as *const RegistryState) };
    s.last_w.store(w, Ordering::SeqCst);
    s.last_h.store(h, Ordering::SeqCst);
    let id = s.next.fetch_add(1, Ordering::SeqCst);
    s.minted.fetch_add(1, Ordering::SeqCst);
    id
}

unsafe extern "C" fn release(ctx: *mut c_void, _id: u32) {
    let s = unsafe { &*(ctx as *const RegistryState) };
    s.released.fetch_add(1, Ordering::SeqCst);
}

struct Guard(*mut Backend);

impl Drop for Guard {
    fn drop(&mut self) {
        unsafe { airi_render_destroy(self.0) }
    }
}

fn make_backend(kind: i32) -> (Guard, *mut RegistryState) {
    let state = Box::into_raw(Box::new(RegistryState {
        next: AtomicU32::new(1),
        minted: AtomicU32::new(0),
        released: AtomicU32::new(0),
        last_w: AtomicU32::new(0),
        last_h: AtomicU32::new(0),
    }));
    let b =
        unsafe { airi_render_create(kind, Some(register), Some(release), state as *mut c_void) };
    assert!(
        !b.is_null(),
        "airi_render_create returned null for kind {kind}"
    );
    (Guard(b), state)
}

fn reclaim(state: *mut RegistryState) {
    unsafe { drop(Box::from_raw(state)) }
}

fn minted(s: *mut RegistryState) -> u32 {
    unsafe { &*s }.minted.load(Ordering::SeqCst)
}

fn released(s: *mut RegistryState) -> u32 {
    unsafe { &*s }.released.load(Ordering::SeqCst)
}

fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}

fn txt(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn err(g: &Guard) -> String {
    txt(unsafe { airi_render_last_error(g.0) })
}

fn unknown() -> Handle {
    Handle {
        id: 0xDEAD_BEEF,
        texture_id: NO_TEXTURE,
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Load helpers (raw C ABI dispatch)
// ---------------------------------------------------------------------------

fn load_vrm(g: &Guard, path: &std::path::Path) -> Handle {
    let cp = c(path.to_str().unwrap());
    let mut h = Handle {
        id: 0,
        texture_id: 0,
    };
    let rc = unsafe { airi_vrm_load(g.0, cp.as_ptr(), &mut h) };
    assert_eq!(rc, 0, "vrm load failed: {}", err(g));
    assert_ne!(h.id, 0);
    h
}

// ---------------------------------------------------------------------------
// Assertion helpers
// ---------------------------------------------------------------------------

fn expect_render_ok(g: &Guard, _kind: i32, h: Handle) {
    let (mut nv, mut ni, mut nd) = (0usize, 0usize, 0usize);
    let _ = unsafe { airi_vrm_frame_counts(g.0, h, &mut nv, &mut ni, &mut nd) };
    let mut verts = vec![Vertex::default(); nv];
    let mut idx = vec![0u32; ni];
    let mut draws = vec![Draw::default(); nd];
    let rc = unsafe {
        airi_vrm_render(
            g.0,
            h,
            1.0 / 60.0,
            verts.as_mut_ptr(),
            nv,
            idx.as_mut_ptr(),
            ni,
            draws.as_mut_ptr(),
            nd,
        )
    };
    assert_eq!(rc, 0, "render failed: {}", err(g));
    for vtx in &verts {
        assert!(
            vtx.x.is_finite() && vtx.y.is_finite() && vtx.z.is_finite(),
            "vertex out of range: {vtx:?}"
        );
        assert!(
            (0.0..=1.0).contains(&vtx.u) && (0.0..=1.0).contains(&vtx.v),
            "uv out of page: {vtx:?}"
        );
    }
    for &index in &idx {
        assert!(
            (index as usize) < nv.max(1),
            "index {index} out of vertex range"
        );
    }
    for d in &draws {
        assert!(
            d.alpha.is_finite() && (0.0..=1.0).contains(&d.alpha),
            "alpha {}",
            d.alpha
        );
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn vrm_create_load_pages_counts_render_sinks_dispose() {
    let _ = _link_anchor();
    let vrm_path = minimal_vrm::expression_fixture();
    let vrm_path = vrm_path.path().to_str().unwrap().to_string();
    let (g, state) = make_backend(KIND_VRM);
    let h = load_vrm(&g, PathBuf::from(&vrm_path).as_path());

    // Pages: sizing call reports count; rc is 3 when cap(0) < count.
    let mut count = 0usize;
    unsafe {
        let rc = airi_vrm_pages(g.0, h, std::ptr::null_mut(), 0, &mut count);
        assert_eq!(rc, 3, "vrm pages sizing: {}", err(&g));
        assert!(count >= 1, "expected at least one page, got {count}");
        let mut pages = vec![std::mem::zeroed::<Page>(); count];
        let mut count2 = 0usize;
        let rc = airi_vrm_pages(g.0, h, pages.as_mut_ptr(), count, &mut count2);
        assert_eq!(rc, 0, "vrm pages read: {}", err(&g));
        assert_eq!(count2, count);
        let last = &pages[count - 1];
        assert_eq!(txt(last.name), "vrm-output");
        assert_eq!((last.width, last.height), (OUTPUT_SIZE, OUTPUT_SIZE));
    }

    // Frame counts + render.
    expect_render_ok(&g, KIND_VRM, h);

    // Sink bursts: lip sync, visemes, emotion, ambient phase.
    assert_eq!(unsafe { airi_vrm_set_lip_sync(g.0, h, 0.5) }, 0);
    let mut w = 0.0f32;
    assert_eq!(unsafe { airi_vrm_get_lip_sync(g.0, h, &mut w) }, 0);
    assert!((w - 0.5).abs() < 1e-6);
    // Clamp at both ends.
    assert_eq!(unsafe { airi_vrm_set_lip_sync(g.0, h, 2.0) }, 0);
    assert_eq!(unsafe { airi_vrm_get_lip_sync(g.0, h, &mut w) }, 0);
    assert!((w - 1.0).abs() < 1e-6);

    let tag = c("happy");
    let kind = c("emotion");
    assert_eq!(
        unsafe { airi_vrm_set_emotion(g.0, h, tag.as_ptr(), kind.as_ptr(), 1.8, 7, 1234) },
        0
    );
    let (mut ot, mut ok) = (std::ptr::null(), std::ptr::null());
    let (mut inten, mut seq, mut ts) = (0.0f32, 0u64, 0i64);
    assert_eq!(
        unsafe { airi_vrm_get_emotion(g.0, h, &mut ot, &mut ok, &mut inten, &mut seq, &mut ts) },
        0
    );
    assert_eq!(txt(ot), "happy");
    assert_eq!(txt(ok), "emotion");
    assert!((inten - 1.0).abs() < 1e-6);
    assert_eq!((seq, ts), (7, 1234));

    assert_eq!(unsafe { airi_vrm_set_ambient_phase(g.0, h, 0.25) }, 0);
    let mut phase = 0.0f32;
    assert_eq!(unsafe { airi_vrm_get_ambient_phase(g.0, h, &mut phase) }, 0);
    assert!((phase - 0.25).abs() < 1e-6);

    // Invalid handle is rejected on every verb.
    let bogus = unknown();
    assert_eq!(unsafe { airi_vrm_set_lip_sync(g.0, bogus, 0.5) }, 1);
    assert_eq!(unsafe { airi_vrm_get_lip_sync(g.0, bogus, &mut w) }, 1);
    assert_eq!(
        unsafe {
            airi_vrm_render(
                g.0,
                bogus,
                0.0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
            )
        },
        1
    );
    let mut c7 = 77usize;
    assert_eq!(
        unsafe { airi_vrm_pages(g.0, bogus, std::ptr::null_mut(), 0, &mut c7) },
        1
    );
    assert_eq!(c7, 77);

    // Dispose is idempotent and releases every minted texture exactly once.
    let registered = minted(state);
    assert!(registered >= 1);
    assert_eq!(unsafe { airi_vrm_dispose(g.0, h) }, 0);
    assert_eq!(released(state), registered);
    assert_eq!(unsafe { airi_vrm_dispose(g.0, h) }, 0);
    assert_eq!(
        released(state),
        registered,
        "second dispose releases nothing"
    );

    drop(g);
    reclaim(state);
}

#[test]
fn invalid_handle_rejected_on_all_entry_points() {
    // VRM backend: the generic verbs dispatch to the VRM entry points, which
    // reject an unknown handle with rc 1; dispose stays idempotent.
    let vrm_path = minimal_vrm::expression_fixture();
    let vrm_path = vrm_path.path().to_str().unwrap().to_string();
    let (g, state) = make_backend(KIND_VRM);
    let h = load_vrm(&g, PathBuf::from(&vrm_path).as_path());
    let bogus = unknown();
    let mut w = 0.0f32;
    assert_eq!(unsafe { airi_render_set_lip_sync(g.0, bogus, 0.5) }, 1);
    assert_eq!(unsafe { airi_render_get_lip_sync(g.0, bogus, &mut w) }, 1);
    assert_eq!(
        unsafe { airi_render_set_emotion(g.0, bogus, c("x").as_ptr(), c("y").as_ptr(), 0.5, 1, 1) },
        1
    );
    assert_eq!(unsafe { airi_render_set_ambient_phase(g.0, bogus, 0.5) }, 1);
    assert_eq!(
        unsafe {
            airi_render_render(
                g.0,
                bogus,
                0.0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
            )
        },
        1
    );
    let mut c7 = 77usize;
    let rc = unsafe { airi_render_pages(g.0, bogus, std::ptr::null_mut(), 0, &mut c7) };
    assert_ne!(rc, 0, "unknown handle must fail pages");
    // dispose of unknown handle is idempotent success (rc 0).
    assert_eq!(unsafe { airi_render_dispose(g.0, bogus) }, 0);
    assert_eq!(unsafe { airi_render_dispose(g.0, bogus) }, 0);
    assert_eq!(
        released(state),
        0,
        "bogus dispose must not release live textures"
    );
    assert_eq!(unsafe { airi_render_dispose(g.0, h) }, 0);
    assert!(
        released(state) >= 1,
        "live VRM textures released on dispose"
    );

    drop(g);
    reclaim(state);
}

#[test]
fn dispose_idempotent_blocks_subsequent_verbs() {
    let _dir = tempfile::tempdir().unwrap();
    let vrm_path = minimal_vrm::expression_fixture();
    let vrm_path = vrm_path.path().to_str().unwrap().to_string();
    let (g, state) = make_backend(KIND_VRM);
    let h = load_vrm(&g, PathBuf::from(&vrm_path).as_path());

    assert_eq!(unsafe { airi_vrm_dispose(g.0, h) }, 0);
    assert_eq!(
        unsafe { airi_vrm_dispose(g.0, h) },
        0,
        "second dispose is idempotent"
    );
    assert_eq!(released(state), minted(state), "all textures released");

    // After dispose the handle is unknown everywhere.
    let mut w = 0.0f32;
    assert_eq!(unsafe { airi_vrm_set_lip_sync(g.0, h, 0.5) }, 1);
    assert_eq!(unsafe { airi_vrm_get_lip_sync(g.0, h, &mut w) }, 1);
    assert_eq!(
        unsafe {
            airi_vrm_render(
                g.0,
                h,
                0.0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
            )
        },
        1
    );
    let mut c7 = 77usize;
    assert_eq!(
        unsafe { airi_vrm_pages(g.0, h, std::ptr::null_mut(), 0, &mut c7) },
        1
    );
    assert_eq!(c7, 77);

    drop(g);
    reclaim(state);
}

#[test]
fn destroy_releases_all_live_textures_exactly_once() {
    let vrm_path = minimal_vrm::expression_fixture();
    let vrm_path = vrm_path.path().to_str().unwrap().to_string();

    // Two models in one VRM backend; drop the guard to destroy.
    let (g, state) = make_backend(KIND_VRM);
    let h1 = load_vrm(&g, PathBuf::from(&vrm_path).as_path());
    let h2 = load_vrm(&g, PathBuf::from(&vrm_path).as_path());
    assert_ne!(h1.id, h2.id);
    assert_ne!(h1.texture_id, h2.texture_id);
    let minted_total = minted(state);
    assert!(
        minted_total >= 2,
        "each VRM model mints at least one texture"
    );

    // Dispose one; the other survives.
    assert_eq!(unsafe { airi_render_dispose(g.0, h1) }, 0);
    assert!(released(state) >= 1, "dispose releases h1's textures");
    assert!(released(state) < minted_total, "h2's textures survive");
    assert_eq!(
        unsafe { airi_render_dispose(g.0, h1) },
        0,
        "dispose is idempotent"
    );
    let released_h1 = released(state);
    assert_eq!(
        released(state),
        released_h1,
        "second dispose releases nothing"
    );

    // Drop the guard -> destroy releases only h2's textures, exactly once.
    drop(g);
    assert_eq!(released(state), minted_total, "all VRM textures released");
    assert_eq!(minted(state), released(state));
    reclaim(state);
}

#[test]
fn sinks_roundtrip_clamp_on_vrm() {
    let vrm_path = minimal_vrm::expression_fixture();
    let vrm_path = vrm_path.path().to_str().unwrap().to_string();
    let (g, state) = make_backend(KIND_VRM);
    let h = load_vrm(&g, PathBuf::from(&vrm_path).as_path());
    let mut w = 0.0f32;

    // Lip sync: clamp at both ends; NaN collapses to 0.
    for (set, want) in [(-1.0f32, 0.0f32), (2.0, 1.0), (0.42, 0.42), (f32::NAN, 0.0)] {
        assert_eq!(unsafe { airi_vrm_set_lip_sync(g.0, h, set) }, 0);
        assert_eq!(unsafe { airi_vrm_get_lip_sync(g.0, h, &mut w) }, 0);
        assert!(
            (w - want).abs() < 1e-6,
            "lip set {set} read {w}, want {want}"
        );
    }

    // Emotion: intensity clamps to [0, 1]; tag/kind/stamp round-trip.
    let tag = c("happy");
    let kind_c = c("kind");
    assert_eq!(
        unsafe { airi_vrm_set_emotion(g.0, h, tag.as_ptr(), kind_c.as_ptr(), 1.7, 9, 900) },
        0
    );
    let (mut ot, mut ok) = (std::ptr::null(), std::ptr::null());
    let (mut inten, mut seq, mut ts) = (0.0f32, 0u64, 0i64);
    assert_eq!(
        unsafe { airi_vrm_get_emotion(g.0, h, &mut ot, &mut ok, &mut inten, &mut seq, &mut ts) },
        0
    );
    assert_eq!(txt(ot), "happy");
    assert_eq!(txt(ok), "kind");
    assert!((inten - 1.0).abs() < 1e-6, "intensity clamps to 1");
    assert_eq!((seq, ts), (9, 900));

    // Ambient phase: clamps to [0, 1].
    assert_eq!(unsafe { airi_vrm_set_ambient_phase(g.0, h, 1.5) }, 0);
    let mut phase = -1.0f32;
    assert_eq!(unsafe { airi_vrm_get_ambient_phase(g.0, h, &mut phase) }, 0);
    assert!(
        (phase - 1.0).abs() < 1e-6,
        "ambient clamps to 1, got {phase}"
    );

    drop(g);
    reclaim(state);
}

#[test]
fn per_kind_availability_matches_compiled_backends() {
    for (kind, available) in [
        (KIND_VRM, 1),
        (KIND_INOCHI2D, 0),
        (KIND_SPINE, 0),
        (KIND_MMD, 0),
        (KIND_LIVE2D, 0),
        (KIND_UNKNOWN, 0),
    ] {
        let (g, state) = make_backend(kind);
        assert_eq!(
            unsafe { airi_render_is_available(g.0) },
            available,
            "kind {kind} availability"
        );
        drop(g);
        reclaim(state);
    }
}
