// SPDX-License-Identifier: MIT
//! Deterministic FFI/C++ backend integration tests for the compiled render
//! contract (`crates/anima-render/cpp/*`) through `anima_render`'s public
//! FFI contract API (`src/contract/ffi.rs` -> `cpp/render_contract.cpp`).
//!
//! Exercises full native contract lifecycles across VRM, MMD, Spine, and
//! Live2D (loud unavailable error when Cubism Core is absent):
//!   create -> load -> pages -> counts -> render -> expression/viseme/motion
//!   cue bursts -> invalid handle rejection -> clean destroy.
//!
//! Only the exact public exports of `anima_render` and the raw C ABI in
//! `cpp/render_contract.h` are exercised; no private internals.

use std::ffi::{c_char, c_void, CStr, CString};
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

#[path = "../../anima-mmd/tests/common/mod.rs"]
mod common;

use common::{base_header, w_f32, w_index_signed, w_index_unsigned, w_str, w_u32, w_u8};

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
    fn airi_mmd_load_with_options(
        b: *mut Backend,
        p: *const c_char,
        opts: *const c_char,
        o: *mut Handle,
    ) -> i32;
    fn airi_mmd_pages(
        b: *mut Backend,
        h: Handle,
        out: *mut Page,
        cap: usize,
        cnt: *mut usize,
    ) -> i32;
    fn airi_mmd_frame_counts(
        b: *mut Backend,
        h: Handle,
        v: *mut usize,
        i: *mut usize,
        d: *mut usize,
    ) -> i32;
    fn airi_mmd_render(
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
    fn airi_mmd_set_lip_sync(b: *mut Backend, h: Handle, w: f32) -> i32;
    fn airi_mmd_get_lip_sync(b: *mut Backend, h: Handle, out: *mut f32) -> i32;
    fn airi_mmd_set_emotion(
        b: *mut Backend,
        h: Handle,
        tag: *const c_char,
        kind: *const c_char,
        inten: f32,
        seq: u64,
        ts: i64,
    ) -> i32;
    fn airi_mmd_get_emotion(
        b: *mut Backend,
        h: Handle,
        tag: *mut *const c_char,
        kind: *mut *const c_char,
        inten: *mut f32,
        seq: *mut u64,
        ts: *mut i64,
    ) -> i32;
    fn airi_mmd_set_ambient_phase(b: *mut Backend, h: Handle, phase: f32) -> i32;
    fn airi_mmd_get_ambient_phase(b: *mut Backend, h: Handle, out: *mut f32) -> i32;
    fn airi_mmd_dispose(b: *mut Backend, h: Handle) -> i32;
    fn airi_live2d_load_with_options(
        b: *mut Backend,
        p: *const c_char,
        opts: *const c_char,
        o: *mut Handle,
    ) -> i32;
    fn airi_live2d_is_available(b: *mut Backend) -> i32;
    fn airi_live2d_pages(
        b: *mut Backend,
        h: Handle,
        out: *mut Page,
        cap: usize,
        cnt: *mut usize,
    ) -> i32;
    fn airi_live2d_frame_counts(
        b: *mut Backend,
        h: Handle,
        v: *mut usize,
        i: *mut usize,
        d: *mut usize,
    );
    fn airi_live2d_render(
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
    fn airi_live2d_set_lip_sync(b: *mut Backend, h: Handle, w: f32) -> i32;
    fn airi_live2d_get_lip_sync(b: *mut Backend, h: Handle, out: *mut f32) -> i32;
    fn airi_live2d_set_emotion(
        b: *mut Backend,
        h: Handle,
        tag: *const c_char,
        kind: *const c_char,
        inten: f32,
        seq: u64,
        ts: i64,
    ) -> i32;
    fn airi_live2d_set_ambient_phase(b: *mut Backend, h: Handle, phase: f32) -> i32;
    fn airi_live2d_dispose(b: *mut Backend, h: Handle) -> i32;
}

struct RegistryState {
    next: AtomicU32,
    minted: AtomicU32,
    released: AtomicU32,
    last_released: AtomicU32,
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

unsafe extern "C" fn release(ctx: *mut c_void, id: u32) {
    let s = unsafe { &*(ctx as *const RegistryState) };
    s.last_released.store(id, Ordering::SeqCst);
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
        last_released: AtomicU32::new(0),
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

fn last_released(s: *mut RegistryState) -> u32 {
    unsafe { &*s }.last_released.load(Ordering::SeqCst)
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

const ATLAS: &str =
    "synthetic.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,32,32\nmouth\nbounds:0,0,16,16\n";
const SKEL: &str = r#"{
    "skeleton": { "hash": "synthetic", "spine": "4.2.18", "x": -16, "y": -16, "width": 32, "height": 32, "fps": 30, "images": "./" },
    "bones": [ { "name": "root" } ],
    "slots": [
      { "name": "body", "bone": "root", "attachment": "body" },
      { "name": "mouth", "bone": "root", "attachment": "mouth" }
    ],
    "skins": [ { "name": "default", "attachments": {
      "body": { "body": { "width": 32, "height": 32, "x": 0, "y": 0 } },
      "mouth": { "mouth": { "width": 16, "height": 16, "x": 0, "y": 0 } }
    } } ],
    "animations": { "idle": { "bones": { "root": { "rotate": [ { "time": 0, "value": 0 }, { "time": 1, "value": 10 } ] } } } }
}"#;

fn encode_spine_bundle() -> Vec<u8> {
    let mut out = vec![KIND_SPINE as u8, 0u8];
    out.extend_from_slice(&(SKEL.len() as u32).to_le_bytes());
    out.extend_from_slice(SKEL.as_bytes());
    out.extend_from_slice(&(ATLAS.len() as u32).to_le_bytes());
    out.extend_from_slice(ATLAS.as_bytes());
    out
}

fn write_bytes(dir: &std::path::Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn write_spine_bundle(dir: &std::path::Path) -> PathBuf {
    write_bytes(dir, "model.bundle", &encode_spine_bundle())
}

const BODY_PIXEL: [u8; 4] = [200, 120, 60, 255];

fn write_body_png(dir: &std::path::Path) {
    image::ImageBuffer::from_pixel(2u32, 2u32, image::Rgba(BODY_PIXEL))
        .save(dir.join("body.png"))
        .expect("write body.png");
}

fn write_pmx_model(dir: &std::path::Path) -> String {
    write_body_png(dir);
    let path = dir.join("model.pmx");
    // Shared byte builders from anima-mmd's test-common module; the same
    // fixture style as mmd_native_test.rs / render_contract.rs.
    std::fs::write(&path, build_pmx2()).expect("write pmx");
    path.to_str().expect("utf-8 path").to_string()
}

/// A minimal PMX with 4 vertices, one triangle, one texture and one vowel
/// (`あ`) vertex morph — same shape as mmd_native_test.rs's fixture.
fn build_pmx2() -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&base_header(common::ENC_UTF8, 0));
    w_str(&mut buf, common::ENC_UTF8, "テストモデル");
    w_str(&mut buf, common::ENC_UTF8, "test-model");
    w_str(&mut buf, common::ENC_UTF8, "コメント");
    w_str(&mut buf, common::ENC_UTF8, "comment");
    w_u32(&mut buf, 4);
    for (x, y, z, u, v) in [
        (-1.0f32, 0.0, 0.0, 0.0, 0.0),
        (1.0, 0.0, 0.0, 1.0, 0.0),
        (0.0, 2.0, 0.0, 0.5, 1.0),
        (0.0, -2.0, 0.0, 0.5, 0.0),
    ] {
        w_vertex(&mut buf, x, y, z, u, v);
    }
    w_u32(&mut buf, 3);
    for &i in [0_u32, 1, 2].iter() {
        w_index_unsigned(&mut buf, 2, i);
    }
    w_u32(&mut buf, 1);
    w_str(&mut buf, common::ENC_UTF8, "body.png");
    w_u32(&mut buf, 1);
    w_material(&mut buf, "body", 0, 3);
    w_u32(&mut buf, 2);
    w_bone(&mut buf, "センター", "center", -1, [0.0, 0.0, 0.0]);
    w_bone(&mut buf, "足", "leg", 0, [0.0, -1.0, 0.0]);
    w_u32(&mut buf, 1);
    w_vertex_morph(&mut buf, "あ", "a");
    w_u32(&mut buf, 0);
    w_u32(&mut buf, 0);
    w_u32(&mut buf, 0);
    buf
}

fn w_vertex(buf: &mut Vec<u8>, x: f32, y: f32, z: f32, u: f32, v: f32) {
    w_f32(buf, x);
    w_f32(buf, y);
    w_f32(buf, z);
    w_f32(buf, 0.0);
    w_f32(buf, 1.0);
    w_f32(buf, 0.0);
    w_f32(buf, u);
    w_f32(buf, v);
    w_u8(buf, 0);
    w_index_signed(buf, 2, 0);
    w_f32(buf, 1.0);
}

fn w_bone(buf: &mut Vec<u8>, name: &str, name_global: &str, parent: i32, pos: [f32; 3]) {
    w_str(buf, common::ENC_UTF8, name);
    w_str(buf, common::ENC_UTF8, name_global);
    for v in pos {
        w_f32(buf, v);
    }
    w_index_signed(buf, 2, parent);
    w_u8(buf, 0);
    w_u16(buf, 0x0002u16 | 0x0008u16 | 0x0010u16);
    for v in [0.0_f32, -1.0, 0.0] {
        w_f32(buf, v);
    }
    w_u8(buf, 0x02 | 0x08 | 0x10);
    w_u8(buf, 0);
    w_index_signed(buf, 1, 0);
}

fn w_material(buf: &mut Vec<u8>, name: &str, texture: i32, vertex_count: u32) {
    w_str(buf, common::ENC_UTF8, name);
    w_str(buf, common::ENC_UTF8, name);
    for v in [0.8_f32, 0.8, 0.8, 1.0] {
        w_f32(buf, v);
    }
    for v in [0.0_f32, 0.0, 0.0] {
        w_f32(buf, v);
    }
    w_f32(buf, 0.0);
    for v in [0.2_f32, 0.2, 0.2] {
        w_f32(buf, v);
    }
    w_u8(buf, 0x10);
    for v in [0.0_f32, 0.0, 0.0, 1.0] {
        w_f32(buf, v);
    }
    w_f32(buf, 1.0);
    w_index_signed(buf, 1, texture);
    w_index_signed(buf, 1, -1);
    w_u8(buf, 0u8);
    w_u8(buf, 0);
    w_index_signed(buf, 1, -1);
    w_str(buf, common::ENC_UTF8, "");
    w_u32(buf, vertex_count);
}

fn w_vertex_morph(buf: &mut Vec<u8>, name: &str, global: &str) {
    w_str(buf, common::ENC_UTF8, name);
    w_str(buf, common::ENC_UTF8, global);
    w_u8(buf, 4);
    w_u8(buf, 1);
    w_u32(buf, 1);
    w_index_unsigned(buf, 1, 0);
    for v in [0.5_f32, 0.0, 0.0] {
        w_f32(buf, v);
    }
}

fn w_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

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

fn load_spine(g: &Guard, path: &std::path::Path) -> Handle {
    let cp = c(path.to_str().unwrap());
    let mut h = Handle {
        id: 0,
        texture_id: 0,
    };
    let rc = unsafe { airi_render_load(g.0, cp.as_ptr(), &mut h) };
    assert_eq!(rc, 0, "spine load failed: {}", err(g));
    assert_ne!(h.id, 0);
    h
}

fn load_mmd(g: &Guard, path: &std::path::Path) -> Handle {
    let cp = c(path.to_str().unwrap());
    let mut h = Handle {
        id: 0,
        texture_id: 0,
    };
    let rc = unsafe { airi_mmd_load_with_options(g.0, cp.as_ptr(), std::ptr::null(), &mut h) };
    assert_eq!(rc, 0, "mmd load failed: {}", err(g));
    assert_ne!(h.id, 0);
    h
}

// ---------------------------------------------------------------------------
// Assertion helpers
// ---------------------------------------------------------------------------

fn expect_render_ok(g: &Guard, kind: i32, h: Handle) {
    let (mut nv, mut ni, mut nd) = (0usize, 0usize, 0usize);
    match kind {
        KIND_VRM => unsafe {
            let _rc = airi_vrm_frame_counts(g.0, h, &mut nv, &mut ni, &mut nd);
        },
        KIND_MMD => unsafe {
            let _rc = airi_mmd_frame_counts(g.0, h, &mut nv, &mut ni, &mut nd);
        },
        KIND_LIVE2D => unsafe {
            airi_live2d_frame_counts(g.0, h, &mut nv, &mut ni, &mut nd);
        },
        _ => unsafe {
            airi_render_frame_counts(g.0, h, &mut nv, &mut ni, &mut nd);
        },
    }
    let mut verts = vec![Vertex::default(); nv];
    let mut idx = vec![0u32; ni];
    let mut draws = vec![Draw::default(); nd];
    let rc = match kind {
        KIND_VRM => unsafe {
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
        },
        KIND_MMD => unsafe {
            airi_mmd_render(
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
        },
        KIND_LIVE2D => unsafe {
            airi_live2d_render(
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
        },
        _ => unsafe {
            airi_render_render(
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
        },
    };
    assert_eq!(rc, 0, "render failed for kind {kind}: {}", err(g));
    for vtx in &verts {
        assert_eq!(vtx.z, 0.0, "flat 2D contract pins z=0");
        assert!(vtx.x.is_finite() && vtx.y.is_finite());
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
fn spine_create_load_pages_counts_render_sinks_dispose() {
    let _dir = tempfile::tempdir().unwrap();
    let spine_path = write_spine_bundle(_dir.path());
    let (g, state) = make_backend(KIND_SPINE);
    let h = load_spine(&g, &spine_path);

    // Pages: one composited RGBA8 output page.
    let mut count = 0usize;
    let mut page = Page {
        name: std::ptr::null(),
        width: 0,
        height: 0,
        format: 0,
        premultiplied_alpha: 0,
        pixels: std::ptr::null(),
        pixels_len: 0,
    };
    unsafe {
        assert_eq!(
            airi_render_pages(g.0, h, &mut page, 1, &mut count),
            0,
            "spine pages: {}",
            err(&g)
        );
        assert_eq!(count, 1);
        assert_eq!(page.format, 0, "AIRI_RENDER_TEX_RGBA8");
        assert!(!page.pixels.is_null());
        assert_eq!(
            page.pixels_len,
            page.width as usize * page.height as usize * 4
        );
    }

    // Frame counts + render.
    expect_render_ok(&g, KIND_SPINE, h);

    // Resize via set_options renderScale changes page size (512 -> 256).
    assert_eq!(
        unsafe { airi_render_set_options(g.0, h, c(r#"{"renderScale":0.5}"#).as_ptr()) },
        0,
        "set_options: {}",
        err(&g)
    );
    let mut page2 = Page {
        name: std::ptr::null(),
        width: 0,
        height: 0,
        format: 0,
        premultiplied_alpha: 0,
        pixels: std::ptr::null(),
        pixels_len: 0,
    };
    let mut count2 = 0usize;
    unsafe {
        assert_eq!(
            airi_render_pages(g.0, h, &mut page2, 1, &mut count2),
            0,
            "spine pages after resize: {}",
            err(&g)
        );
        assert_eq!(count2, 1);
    }
    assert_eq!((page2.width, page2.height), (256, 256));
    // Render still works at the new size.
    expect_render_ok(&g, KIND_SPINE, h);

    // Sink bursts: lip sync, emotion, ambient phase.
    assert_eq!(unsafe { airi_render_set_lip_sync(g.0, h, 0.75) }, 0);
    let mut w = 0.0f32;
    assert_eq!(unsafe { airi_render_get_lip_sync(g.0, h, &mut w) }, 0);
    assert!((w - 0.75).abs() < 1e-6);

    let tag = c("surprised");
    let kind = c("motion");
    assert_eq!(
        unsafe { airi_render_set_emotion(g.0, h, tag.as_ptr(), kind.as_ptr(), 0.6, 11, -555) },
        0
    );
    let (mut ot, mut ok) = (std::ptr::null(), std::ptr::null());
    let (mut inten, mut seq, mut ts) = (0.0f32, 0u64, 0i64);
    assert_eq!(
        unsafe { airi_render_get_emotion(g.0, h, &mut ot, &mut ok, &mut inten, &mut seq, &mut ts) },
        0
    );
    assert_eq!(txt(ot), "surprised");
    assert_eq!(txt(ok), "motion");
    assert!((inten - 0.6).abs() < 1e-6);
    assert_eq!((seq, ts), (11, -555));

    assert_eq!(unsafe { airi_render_set_ambient_phase(g.0, h, 0.9) }, 0);
    let mut phase = 0.0f32;
    assert_eq!(
        unsafe { airi_render_get_ambient_phase(g.0, h, &mut phase) },
        0
    );
    assert!((phase - 0.9).abs() < 1e-6);

    // Visemes: five-vowel burst round-trip (Spine maps to lip-sync max).
    assert_eq!(
        unsafe { airi_render_set_visemes(g.0, h, 0.1, 0.2, 0.3, 0.4, 0.5) },
        0
    );
    let (mut aa, mut ih, mut ou, mut ee, mut oh) = (0.0f32, 0.0, 0.0, 0.0, 0.0);
    assert_eq!(
        unsafe { airi_render_get_visemes(g.0, h, &mut aa, &mut ih, &mut ou, &mut ee, &mut oh) },
        0
    );
    assert!((aa - 0.1).abs() < 1e-6);
    assert!((ih - 0.2).abs() < 1e-6);
    assert!((ou - 0.3).abs() < 1e-6);
    assert!((ee - 0.4).abs() < 1e-6);
    assert!((oh - 0.5).abs() < 1e-6);

    // Invalid handle is rejected on every verb.
    let bogus = unknown();
    assert_eq!(unsafe { airi_render_set_lip_sync(g.0, bogus, 0.5) }, 2);
    assert_eq!(unsafe { airi_render_get_lip_sync(g.0, bogus, &mut w) }, 2);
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
        2
    );
    let mut c7 = 77usize;
    assert_eq!(
        unsafe { airi_render_pages(g.0, bogus, std::ptr::null_mut(), 0, &mut c7) },
        2
    );
    assert_eq!(c7, 77);

    // Dispose is idempotent and releases every minted texture exactly once.
    let registered = minted(state);
    assert!(registered >= 1);
    assert_eq!(unsafe { airi_render_dispose(g.0, h) }, 0);
    assert_eq!(released(state), registered);
    assert_eq!(unsafe { airi_render_dispose(g.0, h) }, 0);
    assert_eq!(
        released(state),
        registered,
        "second dispose releases nothing"
    );

    drop(g);
    reclaim(state);
}

#[test]
fn mmd_create_load_pages_counts_render_sinks_dispose() {
    let _dir = tempfile::tempdir().unwrap();
    let mmd_path = write_pmx_model(_dir.path());
    let (g, state) = make_backend(KIND_MMD);
    let h = load_mmd(&g, PathBuf::from(&mmd_path).as_path());

    // Pages: base colour page (2x2) + shaded output (512x512).
    let mut count = 0usize;
    let mut pages: Vec<Page>;
    unsafe {
        let rc = airi_mmd_pages(g.0, h, std::ptr::null_mut(), 0, &mut count);
        assert_eq!(rc, 3, "mmd pages sizing: {}", err(&g));
        pages = vec![std::mem::zeroed::<Page>(); count];
        let mut count2 = 0usize;
        let rc = airi_mmd_pages(g.0, h, pages.as_mut_ptr(), count, &mut count2);
        assert_eq!(rc, 0, "mmd pages read: {}", err(&g));
        assert_eq!(count2, count);
        assert_eq!(count, 2, "base colour + output page");
    }
    let out = &pages[count - 1];
    assert_eq!(txt(out.name), "mmd-output");
    assert_eq!((out.width, out.height), (512, 512));
    assert_eq!(txt(out.name), "mmd-output");
    assert_eq!((out.width, out.height), (512, 512));

    // Frame counts + render.
    expect_render_ok(&g, KIND_MMD, h);

    // Sink bursts: lip sync, emotion, ambient phase.
    assert_eq!(unsafe { airi_mmd_set_lip_sync(g.0, h, 0.33) }, 0);
    let mut w = 0.0f32;
    assert_eq!(unsafe { airi_mmd_get_lip_sync(g.0, h, &mut w) }, 0);
    assert!((w - 0.33).abs() < 1e-6);
    assert_eq!(unsafe { airi_mmd_set_lip_sync(g.0, h, -0.5) }, 0);
    assert_eq!(unsafe { airi_mmd_get_lip_sync(g.0, h, &mut w) }, 0);
    assert!(w.abs() < 1e-6);

    let tag = c("neutral");
    let kind = c("expression");
    assert_eq!(
        unsafe { airi_mmd_set_emotion(g.0, h, tag.as_ptr(), kind.as_ptr(), 2.5, 3, 777) },
        0
    );
    let (mut ot, mut ok) = (std::ptr::null(), std::ptr::null());
    let (mut inten, mut seq, mut ts) = (0.0f32, 0u64, 0i64);
    assert_eq!(
        unsafe { airi_mmd_get_emotion(g.0, h, &mut ot, &mut ok, &mut inten, &mut seq, &mut ts) },
        0
    );
    assert_eq!(txt(ot), "neutral");
    assert_eq!(txt(ok), "expression");
    assert!((inten - 1.0).abs() < 1e-6);
    assert_eq!((seq, ts), (3, 777));

    assert_eq!(unsafe { airi_mmd_set_ambient_phase(g.0, h, 0.1) }, 0);
    let mut phase = 0.0f32;
    assert_eq!(unsafe { airi_mmd_get_ambient_phase(g.0, h, &mut phase) }, 0);
    assert!((phase - 0.1).abs() < 1e-6);

    // Invalid handle is rejected on every verb.
    let bogus = unknown();
    assert_eq!(unsafe { airi_mmd_set_lip_sync(g.0, bogus, 0.5) }, 1);
    assert_eq!(unsafe { airi_mmd_get_lip_sync(g.0, bogus, &mut w) }, 1);
    assert_eq!(
        unsafe {
            airi_mmd_render(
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
        unsafe { airi_mmd_pages(g.0, bogus, std::ptr::null_mut(), 0, &mut c7) },
        1
    );
    assert_eq!(c7, 77);

    // Dispose is idempotent and releases every minted texture exactly once.
    let registered = minted(state);
    assert!(registered >= 1);
    assert_eq!(unsafe { airi_mmd_dispose(g.0, h) }, 0);
    assert_eq!(released(state), registered);
    assert_eq!(unsafe { airi_mmd_dispose(g.0, h) }, 0);
    assert_eq!(
        released(state),
        registered,
        "second dispose releases nothing"
    );

    drop(g);
    reclaim(state);
}

#[test]
fn live2d_unavailable_without_core_loud_errors() {
    let (g, state) = make_backend(KIND_LIVE2D);

    // is_available reports 0 without the Cubism Core.
    assert_eq!(unsafe { airi_live2d_is_available(g.0) }, 0);

    // Load fails loudly with "Cubism Core not present" and mints nothing.
    let mut h = Handle {
        id: 5,
        texture_id: 5,
    };
    let rc = unsafe {
        airi_live2d_load_with_options(
            g.0,
            c("/any/model3.json").as_ptr(),
            std::ptr::null(),
            &mut h,
        )
    };
    assert_ne!(rc, 0, "live2d load must fail without Core");
    assert_eq!(
        (h.id, h.texture_id),
        (5, 5),
        "failed load must not write the handle"
    );
    assert!(
        err(&g).contains("Cubism Core not present"),
        "unexpected error: {}",
        err(&g)
    );
    assert_eq!(minted(state), 0, "failed live2d load must not mint");

    // Every model-touching entry point fails loudly with the same message.
    let bogus = unknown();
    let mut w = 0.0f32;
    assert_eq!(unsafe { airi_live2d_set_lip_sync(g.0, bogus, 0.5) }, 1);
    assert_eq!(unsafe { airi_live2d_get_lip_sync(g.0, bogus, &mut w) }, 1);
    assert_eq!(
        unsafe {
            airi_live2d_set_emotion(
                g.0,
                bogus,
                c("happy").as_ptr(),
                c("emotion").as_ptr(),
                0.5,
                1,
                2,
            )
        },
        1
    );
    assert_eq!(unsafe { airi_live2d_set_ambient_phase(g.0, bogus, 0.5) }, 1);
    assert_eq!(
        unsafe {
            airi_live2d_render(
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
        unsafe { airi_live2d_pages(g.0, bogus, std::ptr::null_mut(), 0, &mut c7) },
        1
    );
    assert_eq!(c7, 0, "live2d pages zeroes count on unknown handle");
    assert!(
        err(&g).contains("Cubism Core not present"),
        "unexpected error: {}",
        err(&g)
    );

    // Dispose and shutdown are safe no-ops without any model.
    assert_eq!(unsafe { airi_live2d_dispose(g.0, bogus) }, 0);

    drop(g);
    // airi_render_destroy -> airi_live2d_shutdown must not crash.
    reclaim(state);
}

#[test]
fn invalid_handle_rejected_on_all_entry_points() {
    // Spine backend: unknown handle returns rc 2 on mutating/query verbs.
    let _dir = tempfile::tempdir().unwrap();
    let spine_path = write_spine_bundle(_dir.path());
    let (g, state) = make_backend(KIND_SPINE);
    let h = load_spine(&g, &spine_path);
    let bogus = unknown();
    let mut w = 0.0f32;
    assert_eq!(unsafe { airi_render_set_lip_sync(g.0, bogus, 0.5) }, 2);
    assert_eq!(unsafe { airi_render_get_lip_sync(g.0, bogus, &mut w) }, 2);
    assert_eq!(
        unsafe { airi_render_set_emotion(g.0, bogus, c("x").as_ptr(), c("y").as_ptr(), 0.5, 1, 1) },
        2
    );
    assert_eq!(unsafe { airi_render_set_ambient_phase(g.0, bogus, 0.5) }, 2);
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
        2
    );
    let mut c7 = 77usize;
    assert_eq!(
        unsafe { airi_render_pages(g.0, bogus, std::ptr::null_mut(), 0, &mut c7) },
        2
    );
    assert_eq!(c7, 77);
    // dispose of unknown handle is idempotent success (rc 0).
    assert_eq!(unsafe { airi_render_dispose(g.0, bogus) }, 0);
    assert_eq!(unsafe { airi_render_dispose(g.0, bogus) }, 0);
    assert_eq!(
        released(state),
        0,
        "bogus dispose must not release live textures"
    );
    assert_eq!(unsafe { airi_render_dispose(g.0, h) }, 0);
    assert_eq!(released(state), 1);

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
    let _dir = tempfile::tempdir().unwrap();
    let spine_path = write_spine_bundle(_dir.path());
    let vrm_path = minimal_vrm::expression_fixture();
    let vrm_path = vrm_path.path().to_str().unwrap().to_string();

    // Two backends, two models each; drop the guards to destroy.
    {
        let (g1, state1) = make_backend(KIND_SPINE);
        let h1 = load_spine(&g1, &spine_path);
        let h2 = load_spine(&g1, &spine_path);
        assert_ne!(h1.id, h2.id);
        assert_ne!(h1.texture_id, h2.texture_id);
        assert_eq!(minted(state1), 2);
        // Dispose one; the other survives.
        assert_eq!(unsafe { airi_render_dispose(g1.0, h1) }, 0);
        assert_eq!(released(state1), 1);
        assert_eq!(last_released(state1), h1.texture_id);
        // Drop g1 -> destroy releases only h2's texture, exactly once.
        drop(g1);
        assert_eq!(released(state1), 2);
        assert_eq!(last_released(state1), h2.texture_id);
        assert_eq!(minted(state1), released(state1));
        reclaim(state1);
    }
    {
        let (g2, state2) = make_backend(KIND_VRM);
        let _h3 = load_vrm(&g2, PathBuf::from(&vrm_path).as_path());
        let _h4 = load_vrm(&g2, PathBuf::from(&vrm_path).as_path());
        let minted_total = minted(state2);
        assert!(
            minted_total >= 2,
            "each VRM model mints at least one texture"
        );
        // Drop g2 -> destroy releases all textures, exactly once each.
        drop(g2);
        assert_eq!(released(state2), minted_total, "all VRM textures released");
        assert_eq!(minted(state2), released(state2));
        reclaim(state2);
    }
}

#[test]
fn sinks_roundtrip_clamp_on_all_kinds() {
    let _dir = tempfile::tempdir().unwrap();
    let spine_path = write_spine_bundle(_dir.path());
    let vrm_path = minimal_vrm::expression_fixture();
    let vrm_path = vrm_path.path().to_str().unwrap().to_string();
    let mmd_path = write_pmx_model(_dir.path());

    let cases: Vec<(i32, &str)> = vec![(KIND_SPINE, "spine"), (KIND_VRM, "vrm"), (KIND_MMD, "mmd")];
    for (kind, label) in cases {
        let (g, state) = make_backend(kind);
        let h = match kind {
            KIND_SPINE => load_spine(&g, &spine_path),
            KIND_VRM => load_vrm(&g, PathBuf::from(&vrm_path).as_path()),
            KIND_MMD => load_mmd(&g, PathBuf::from(&mmd_path).as_path()),
            _ => unreachable!(),
        };
        let mut w = 0.0f32;
        // Lip sync: clamp at both ends; NaN collapses to 0.
        for (set, want) in [(-1.0f32, 0.0f32), (2.0, 1.0), (0.42, 0.42), (f32::NAN, 0.0)] {
            let rc = match kind {
                KIND_VRM => unsafe { airi_vrm_set_lip_sync(g.0, h, set) },
                KIND_MMD => unsafe { airi_mmd_set_lip_sync(g.0, h, set) },
                _ => unsafe { airi_render_set_lip_sync(g.0, h, set) },
            };
            assert_eq!(rc, 0, "{label} set_lip_sync({set})");
            let get = match kind {
                KIND_VRM => unsafe { airi_vrm_get_lip_sync(g.0, h, &mut w) },
                KIND_MMD => unsafe { airi_mmd_get_lip_sync(g.0, h, &mut w) },
                _ => unsafe { airi_render_get_lip_sync(g.0, h, &mut w) },
            };
            assert_eq!(get, 0, "{label} get_lip_sync");
            assert!(
                (w - want).abs() < 1e-6,
                "{label} lip set {set} read {w}, want {want}"
            );
        }

        // Emotion: intensity clamps to [0, 1]; tag/kind/stamp round-trip.
        let tag = c("happy");
        let kind_c = c("kind");
        let rc = match kind {
            KIND_VRM => unsafe {
                airi_vrm_set_emotion(g.0, h, tag.as_ptr(), kind_c.as_ptr(), 1.7, 9, 900)
            },
            KIND_MMD => unsafe {
                airi_mmd_set_emotion(g.0, h, tag.as_ptr(), kind_c.as_ptr(), 1.7, 9, 900)
            },
            _ => unsafe {
                airi_render_set_emotion(g.0, h, tag.as_ptr(), kind_c.as_ptr(), 1.7, 9, 900)
            },
        };
        assert_eq!(rc, 0, "{label} set_emotion");
        let (mut ot, mut ok) = (std::ptr::null(), std::ptr::null());
        let (mut inten, mut seq, mut ts) = (0.0f32, 0u64, 0i64);
        let get = match kind {
            KIND_VRM => unsafe {
                airi_vrm_get_emotion(g.0, h, &mut ot, &mut ok, &mut inten, &mut seq, &mut ts)
            },
            KIND_MMD => unsafe {
                airi_mmd_get_emotion(g.0, h, &mut ot, &mut ok, &mut inten, &mut seq, &mut ts)
            },
            _ => unsafe {
                airi_render_get_emotion(g.0, h, &mut ot, &mut ok, &mut inten, &mut seq, &mut ts)
            },
        };
        assert_eq!(get, 0, "{label} get_emotion");
        assert_eq!(txt(ot), "happy", "{label} emotion tag");
        assert_eq!(txt(ok), "kind");
        assert!((inten - 1.0).abs() < 1e-6, "{label} intensity clamps to 1");
        assert_eq!((seq, ts), (9, 900));

        // Ambient phase: clamps to [0, 1].
        assert_eq!(
            match kind {
                KIND_VRM => unsafe { airi_vrm_set_ambient_phase(g.0, h, 1.5) },
                KIND_MMD => unsafe { airi_mmd_set_ambient_phase(g.0, h, 1.5) },
                _ => unsafe { airi_render_set_ambient_phase(g.0, h, 1.5) },
            },
            0,
            "{label} set_ambient_phase"
        );
        let mut phase = -1.0f32;
        assert_eq!(
            match kind {
                KIND_VRM => unsafe { airi_vrm_get_ambient_phase(g.0, h, &mut phase) },
                KIND_MMD => unsafe { airi_mmd_get_ambient_phase(g.0, h, &mut phase) },
                _ => unsafe { airi_render_get_ambient_phase(g.0, h, &mut phase) },
            },
            0,
            "{label} get_ambient_phase"
        );
        assert!(
            (phase - 1.0).abs() < 1e-6,
            "{label} ambient clamps to 1, got {phase}"
        );

        drop(g);
        reclaim(state);
    }
}

#[test]
fn motion_cue_play_stop_get_active_on_spine() {
    let _dir = tempfile::tempdir().unwrap();
    let spine_path = write_spine_bundle(_dir.path());
    let (g, _state) = make_backend(KIND_SPINE);
    let h = load_spine(&g, &spine_path);

    // play_motion("idle#loop", loop=-1) plays the built-in idle animation.
    assert_eq!(
        unsafe { airi_render_play_motion(g.0, h, c("idle#loop").as_ptr(), -1, 0.5, 1.0) },
        0,
        "spine play_motion: {}",
        err(&g)
    );
    let (mut name, mut loop_) = (std::ptr::null(), 0i32);
    let (mut cf, mut ts) = (0.0f32, 0.0f32);
    assert_eq!(
        unsafe { airi_render_get_active_motion(g.0, h, &mut name, &mut loop_, &mut cf, &mut ts) },
        0,
        "spine get_active_motion: {}",
        err(&g)
    );
    assert_eq!(txt(name), "idle", "spine active motion name");
    assert_eq!(loop_, 1, "spine loop flag");
    assert!((cf - 0.5).abs() < 1e-6, "spine crossfade");
    assert!((ts - 1.0).abs() < 1e-6, "spine time_scale");

    // stop_motion clears the active motion.
    assert_eq!(
        unsafe { airi_render_stop_motion(g.0, h, 0.3) },
        0,
        "spine stop_motion: {}",
        err(&g)
    );
    let (mut name2, mut loop2) = (std::ptr::null(), 99i32);
    let (mut cf2, mut ts2) = (9.0f32, 9.0f32);
    assert_eq!(
        unsafe {
            airi_render_get_active_motion(g.0, h, &mut name2, &mut loop2, &mut cf2, &mut ts2)
        },
        0,
        "spine get_active_motion after stop: {}",
        err(&g)
    );
    assert_eq!(txt(name2), "", "spine active motion cleared after stop");
    // stop clears the name but leaves the loop flag as last set.
    assert_eq!(loop2, 1, "spine loop flag keeps its last value after stop");

    // play_motion("stop") returns to idle (rc 0).
    assert_eq!(
        unsafe { airi_render_play_motion(g.0, h, c("stop").as_ptr(), 0, 0.3, 1.0) },
        0,
        "spine play_motion stop: {}",
        err(&g)
    );

    // Unknown motion name fails loudly.
    assert_eq!(
        unsafe { airi_render_play_motion(g.0, h, c("no-such-animation").as_ptr(), 0, 0.3, 1.0) },
        1,
        "spine play_motion unknown name must fail"
    );
    assert!(
        err(&g).contains("unknown Spine motion"),
        "unexpected error: {}",
        err(&g)
    );

    // Invalid handle is rejected.
    let bogus = unknown();
    assert_eq!(
        unsafe { airi_render_play_motion(g.0, bogus, c("idle").as_ptr(), 0, 0.3, 1.0) },
        1,
        "spine play_motion on bogus handle"
    );
    assert_eq!(
        unsafe { airi_render_stop_motion(g.0, bogus, 0.3) },
        1,
        "spine stop_motion on bogus handle"
    );

    drop(g);
    reclaim(_state);
}

#[test]
fn per_kind_availability_matches_compiled_backends() {
    for (kind, available) in [
        (KIND_VRM, 1),
        (KIND_SPINE, 1),
        (KIND_MMD, 1),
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
