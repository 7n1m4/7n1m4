// SPDX-License-Identifier: MIT
//! Direct C-ABI tests for cpp/render_contract.cpp dispatch (airi_render_*).
//!
//! render_contract.rs already covers the wrapper happy path; these tests pin
//! the C++ layer itself: exact return codes (1 null / 2 unknown handle /
//! 3 undersized), exact last-error strings, clamp01 on the sink getters,
//! per-model table independence, and texture release on destroy.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::contract::ffi as _ffi_anchor;
#[allow(dead_code)]
fn _link_anchor() -> *const u8 {
    // Force the rlib archive (and its C++ staticlib) to link: reference a
    // public FFI type so the linker keeps airi_render_* symbols.
    std::mem::size_of::<_ffi_anchor::airi_render_handle>() as *const u8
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

unsafe extern "C" {
    fn airi_render_create(
        kind: i32,
        r: Option<Register>,
        rel: Option<Release>,
        ctx: *mut c_void,
    ) -> *mut Backend;
    fn airi_render_destroy(b: *mut Backend);
    fn airi_render_load(b: *mut Backend, p: *const c_char, o: *mut Handle) -> i32;
    fn airi_render_load_with_options(
        b: *mut Backend,
        p: *const c_char,
        opts: *const c_char,
        o: *mut Handle,
    ) -> i32;
    fn airi_render_last_error(b: *mut Backend) -> *const c_char;
    fn airi_render_is_available(b: *mut Backend) -> i32;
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
    fn airi_render_set_options(b: *mut Backend, h: Handle, opts: *const c_char) -> i32;
    fn airi_render_set_lip_sync(b: *mut Backend, h: Handle, w: f32) -> i32;
    fn airi_render_set_emotion(
        b: *mut Backend,
        h: Handle,
        tag: *const c_char,
        kind: *const c_char,
        inten: f32,
        seq: u64,
        ts: i64,
    ) -> i32;
    fn airi_render_set_ambient_phase(b: *mut Backend, h: Handle, phase: f32) -> i32;
    fn airi_render_dispose(b: *mut Backend, h: Handle) -> i32;
    fn airi_render_get_lip_sync(b: *mut Backend, h: Handle, out: *mut f32) -> i32;
    fn airi_render_get_emotion(
        b: *mut Backend,
        h: Handle,
        tag: *mut *const c_char,
        kind: *mut *const c_char,
        inten: *mut f32,
        seq: *mut u64,
        ts: *mut i64,
    ) -> i32;
    fn airi_render_get_ambient_phase(b: *mut Backend, h: Handle, out: *mut f32) -> i32;
}

const KIND_SPINE: i32 = 1;
const KIND_UNKNOWN: i32 = 99;

struct RegistryState {
    next: AtomicU32,
    released: AtomicU32,
    last_released: AtomicU32,
    last_w: AtomicU32,
    last_h: AtomicU32,
}
unsafe extern "C" fn register(ctx: *mut c_void, w: u32, h: u32) -> u32 {
    let s = &*(ctx as *const RegistryState);
    s.last_w.store(w, Ordering::SeqCst);
    s.last_h.store(h, Ordering::SeqCst);
    s.next.fetch_add(1, Ordering::SeqCst)
}
unsafe extern "C" fn release(ctx: *mut c_void, id: u32) {
    let s = &*(ctx as *const RegistryState);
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
        released: AtomicU32::new(0),
        last_released: AtomicU32::new(0),
        last_w: AtomicU32::new(0),
        last_h: AtomicU32::new(0),
    }));
    let b =
        unsafe { airi_render_create(kind, Some(register), Some(release), state as *mut c_void) };
    assert!(!b.is_null());
    (Guard(b), state)
}
fn reclaim(state: *mut RegistryState) {
    unsafe { drop(Box::from_raw(state)) }
}
fn minted(s: *mut RegistryState) -> u32 {
    unsafe { &*s }.next.load(Ordering::SeqCst) - 1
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
    assert!(!p.is_null(), "C string pointer must not be null");
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}
fn err(g: &Guard) -> String {
    txt(unsafe { airi_render_last_error(g.0) })
}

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

fn encode_bundle() -> Vec<u8> {
    encode_bundle_parts(SKEL.as_bytes(), ATLAS.as_bytes())
}
fn encode_bundle_parts(skel: &[u8], atlas: &[u8]) -> Vec<u8> {
    let mut out = vec![KIND_SPINE as u8, 0u8];
    out.extend_from_slice(&(skel.len() as u32).to_le_bytes());
    out.extend_from_slice(skel);
    out.extend_from_slice(&(atlas.len() as u32).to_le_bytes());
    out.extend_from_slice(atlas);
    out
}
fn write_file(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}
fn load_good(g: &Guard, path: &std::path::Path) -> Handle {
    let cp = c(path.to_str().unwrap());
    let mut h = Handle {
        id: 0,
        texture_id: 0,
    };
    let rc = unsafe { airi_render_load(g.0, cp.as_ptr(), &mut h) };
    assert_eq!(rc, 0, "load failed: {}", err(g));
    assert_ne!(h.id, 0);
    h
}
struct PageInfo {
    name: String,
    width: u32,
    height: u32,
    format: i32,
    pma: i32,
    pixels_len: usize,
    pixels_nonnull: bool,
}
fn pages1(g: &Guard, h: Handle) -> PageInfo {
    let mut page = Page {
        name: std::ptr::null(),
        width: 0,
        height: 0,
        format: 0,
        premultiplied_alpha: 0,
        pixels: std::ptr::null(),
        pixels_len: 0,
    };
    let mut count = 0usize;
    let rc = unsafe { airi_render_pages(g.0, h, &mut page, 1, &mut count) };
    assert_eq!(rc, 0, "pages failed: {}", err(g));
    assert_eq!(count, 1);
    PageInfo {
        name: txt(page.name),
        width: page.width,
        height: page.height,
        format: page.format,
        pma: page.premultiplied_alpha,
        pixels_len: page.pixels_len,
        pixels_nonnull: !page.pixels.is_null(),
    }
}
fn counts(g: &Guard, h: Handle) -> (usize, usize, usize) {
    let (mut v, mut i, mut d) = (0usize, 0usize, 0usize);
    unsafe { airi_render_frame_counts(g.0, h, &mut v, &mut i, &mut d) };
    (v, i, d)
}
const BOGUS: Handle = Handle {
    id: 999_999,
    texture_id: 0,
};

#[test]
fn null_backend_calls_return_documented_codes_and_empty_error() {
    unsafe {
        let h = BOGUS;
        let path = c("/nonexistent.bundle");
        let mut out = Handle {
            id: 7,
            texture_id: 7,
        };
        assert_eq!(
            airi_render_load(std::ptr::null_mut(), path.as_ptr(), &mut out),
            1
        );
        assert_eq!(
            airi_render_load_with_options(
                std::ptr::null_mut(),
                path.as_ptr(),
                std::ptr::null(),
                &mut out
            ),
            1
        );
        assert_eq!(
            (out.id, out.texture_id),
            (7, 7),
            "null load must not write the handle"
        );
        let mut count = 5usize;
        assert_eq!(
            airi_render_pages(std::ptr::null_mut(), h, std::ptr::null_mut(), 0, &mut count),
            1
        );
        assert_eq!(count, 5);
        assert_eq!(
            airi_render_render(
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
        assert_eq!(
            airi_render_set_options(std::ptr::null_mut(), h, c("{}").as_ptr()),
            1
        );
        assert_eq!(airi_render_set_lip_sync(std::ptr::null_mut(), h, 0.5), 1);
        assert_eq!(
            airi_render_set_emotion(
                std::ptr::null_mut(),
                h,
                std::ptr::null(),
                std::ptr::null(),
                0.5,
                1,
                2
            ),
            1
        );
        assert_eq!(
            airi_render_set_ambient_phase(std::ptr::null_mut(), h, 0.5),
            1
        );
        assert_eq!(airi_render_dispose(std::ptr::null_mut(), h), 1);
        let mut f = 9.0f32;
        assert_eq!(airi_render_get_lip_sync(std::ptr::null_mut(), h, &mut f), 1);
        assert_eq!(f, 9.0);
        assert_eq!(
            airi_render_get_emotion(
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
            airi_render_get_ambient_phase(std::ptr::null_mut(), h, &mut f),
            1
        );
        assert_eq!(airi_render_is_available(std::ptr::null_mut()), 0);
        assert_eq!(txt(airi_render_last_error(std::ptr::null_mut())), "");
        let (mut nv, mut ni, mut nd) = (9usize, 9usize, 9usize);
        airi_render_frame_counts(std::ptr::null_mut(), h, &mut nv, &mut ni, &mut nd);
        assert_eq!((nv, ni, nd), (0, 0, 0), "null backend zeroes frame counts");
        airi_render_frame_counts(
            std::ptr::null_mut(),
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        airi_render_destroy(std::ptr::null_mut()); // must be a safe no-op
    }
}

#[test]
fn load_null_arguments_fail_rc1_exact_message_and_null_options_succeed() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let (g, state) = make_backend(KIND_SPINE);
    let cp = c(bundle.to_str().unwrap());
    let mut h = Handle {
        id: 0,
        texture_id: 0,
    };
    unsafe {
        assert_eq!(airi_render_load(g.0, std::ptr::null(), &mut h), 1);
        assert_eq!(err(&g), "airi_render_load: null argument");
        assert_eq!(airi_render_load(g.0, cp.as_ptr(), std::ptr::null_mut()), 1);
        assert_eq!(err(&g), "airi_render_load: null argument");
        assert_eq!(minted(state), 0, "null-argument loads must not mint");
        // NULL options_json is the documented default path, not an error.
        assert_eq!(
            airi_render_load_with_options(g.0, cp.as_ptr(), std::ptr::null(), &mut h),
            0,
            "{}",
            err(&g)
        );
    }
    assert_ne!(h.id, 0);
    assert_eq!(minted(state), 1);
    assert_eq!(unsafe { airi_render_dispose(g.0, h) }, 0);
    drop(g);
    reclaim(state);
}

#[test]
fn fresh_spine_handle_sink_defaults_read_back_zero_and_empty() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let (g, state) = make_backend(KIND_SPINE);
    let h = load_good(&g, &bundle);
    unsafe {
        let mut lip = -1.0f32;
        assert_eq!(airi_render_get_lip_sync(g.0, h, &mut lip), 0);
        assert_eq!(lip, 0.0);
        let mut phase = -1.0f32;
        assert_eq!(airi_render_get_ambient_phase(g.0, h, &mut phase), 0);
        assert_eq!(phase, 0.0);
        let (mut tag, mut kind) = (std::ptr::null(), std::ptr::null());
        let (mut inten, mut seq, mut ts) = (-1.0f32, 9u64, 9i64);
        assert_eq!(
            airi_render_get_emotion(g.0, h, &mut tag, &mut kind, &mut inten, &mut seq, &mut ts),
            0
        );
        assert_eq!(
            (txt(tag), txt(kind), inten, seq, ts),
            (String::new(), String::new(), 0.0, 0, 0)
        );
    }
    assert_eq!(unsafe { airi_render_dispose(g.0, h) }, 0);
    drop(g);
    reclaim(state);
}

#[test]
fn lip_and_ambient_clamp_to_unit_interval_on_readback() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let (g, state) = make_backend(KIND_SPINE);
    let h = load_good(&g, &bundle);
    for (set, want) in [
        (-1.0f32, 0.0f32),
        (2.0, 1.0),
        (0.37, 0.37),
        (f32::NAN, 0.0),
        (f32::NEG_INFINITY, 0.0),
        (f32::INFINITY, 1.0),
    ] {
        assert_eq!(unsafe { airi_render_set_lip_sync(g.0, h, set) }, 0);
        let mut lip = -1.0f32;
        assert_eq!(unsafe { airi_render_get_lip_sync(g.0, h, &mut lip) }, 0);
        assert!(
            (lip - want).abs() < 1e-6,
            "lip set {set} read {lip}, want {want}"
        );
    }
    for (set, want) in [
        (-0.5f32, 0.0f32),
        (1.5, 1.0),
        (0.25, 0.25),
        (f32::NAN, 0.0),
        (f32::NEG_INFINITY, 0.0),
        (f32::INFINITY, 1.0),
    ] {
        assert_eq!(unsafe { airi_render_set_ambient_phase(g.0, h, set) }, 0);
        let mut phase = -1.0f32;
        assert_eq!(
            unsafe { airi_render_get_ambient_phase(g.0, h, &mut phase) },
            0
        );
        assert!(
            (phase - want).abs() < 1e-6,
            "phase set {set} read {phase}, want {want}"
        );
    }
    drop(g);
    reclaim(state);
}

#[test]
fn emotion_roundtrip_clamps_intensity_preserves_stamp_and_null_strings() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let (g, state) = make_backend(KIND_SPINE);
    let h = load_good(&g, &bundle);
    let (tag_c, kind_c) = (c("happy"), c("emotion"));
    assert_eq!(
        unsafe {
            airi_render_set_emotion(g.0, h, tag_c.as_ptr(), kind_c.as_ptr(), 1.7, 42, -12345)
        },
        0
    );
    unsafe {
        let (mut tag, mut kind) = (std::ptr::null(), std::ptr::null());
        let (mut inten, mut seq, mut ts) = (0.0f32, 0u64, 0i64);
        assert_eq!(
            airi_render_get_emotion(g.0, h, &mut tag, &mut kind, &mut inten, &mut seq, &mut ts),
            0
        );
        assert_eq!(txt(tag), "happy");
        assert_eq!(txt(kind), "emotion");
        assert!(
            (inten - 1.0).abs() < 1e-6,
            "intensity 1.7 must clamp to 1, got {inten}"
        );
        assert_eq!((seq, ts), (42, -12345), "stamp must round-trip verbatim");
    }
    // NULL tag and kind become empty strings; negative intensity clamps to 0.
    assert_eq!(
        unsafe {
            airi_render_set_emotion(g.0, h, std::ptr::null(), std::ptr::null(), -0.5, 43, 100)
        },
        0
    );
    unsafe {
        let (mut tag, mut kind) = (std::ptr::null(), std::ptr::null());
        let (mut inten, mut seq, mut ts) = (9.0f32, 0u64, 0i64);
        assert_eq!(
            airi_render_get_emotion(g.0, h, &mut tag, &mut kind, &mut inten, &mut seq, &mut ts),
            0
        );
        assert_eq!((txt(tag), txt(kind)), (String::new(), String::new()));
        assert_eq!((inten, seq, ts), (0.0, 43, 100));
    }
    // Explicit empty tag also succeeds cleanly without aborting.
    let empty_c = c("");
    assert_eq!(
        unsafe { airi_render_set_emotion(g.0, h, empty_c.as_ptr(), kind_c.as_ptr(), 0.5, 44, 101) },
        0
    );
    unsafe {
        let (mut tag, mut kind) = (std::ptr::null(), std::ptr::null());
        let (mut inten, mut seq, mut ts) = (9.0f32, 0u64, 0i64);
        assert_eq!(
            airi_render_get_emotion(g.0, h, &mut tag, &mut kind, &mut inten, &mut seq, &mut ts),
            0
        );
        assert_eq!(
            (txt(tag), txt(kind)),
            (String::new(), "emotion".to_string())
        );
        assert_eq!((inten, seq, ts), (0.5, 44, 101));
    }
    drop(g);
    reclaim(state);
}

#[test]
fn getters_tolerate_null_outs_and_unknown_handle_preserves_sentinels() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let (g, state) = make_backend(KIND_SPINE);
    let h = load_good(&g, &bundle);
    unsafe {
        // Valid handle, every out NULL: documented no-op success.
        assert_eq!(airi_render_get_lip_sync(g.0, h, std::ptr::null_mut()), 0);
        assert_eq!(
            airi_render_get_ambient_phase(g.0, h, std::ptr::null_mut()),
            0
        );
        assert_eq!(
            airi_render_get_emotion(
                g.0,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            0
        );
        // Unknown handle: rc 2 and outs untouched.
        let mut lip = 3.0f32;
        assert_eq!(airi_render_get_lip_sync(g.0, BOGUS, &mut lip), 2);
        assert_eq!(lip, 3.0);
        assert_eq!(err(&g), "airi_render_get_lip_sync: unknown handle");
        let mut phase = 4.0f32;
        assert_eq!(airi_render_get_ambient_phase(g.0, BOGUS, &mut phase), 2);
        assert_eq!(phase, 4.0);
        assert_eq!(err(&g), "airi_render_get_ambient_phase: unknown handle");
        let (mut tag, mut kind) = (
            c("keep").into_raw() as *const c_char,
            c("keep").into_raw() as *const c_char,
        );
        let (mut inten, mut seq, mut ts) = (5.0f32, 6u64, 7i64);
        assert_eq!(
            airi_render_get_emotion(g.0, BOGUS, &mut tag, &mut kind, &mut inten, &mut seq, &mut ts),
            2
        );
        assert_eq!((inten, seq, ts), (5.0, 6, 7));
        assert_eq!(err(&g), "airi_render_get_emotion: unknown handle");
        let _ = CString::from_raw(tag as *mut c_char);
        let _ = CString::from_raw(kind as *mut c_char);
    }
    drop(g);
    reclaim(state);
}

#[test]
fn unknown_handle_verbs_return_rc2_exact_messages_and_dispose_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let (g, state) = make_backend(KIND_SPINE);
    let h = load_good(&g, &bundle);
    unsafe {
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
        assert_eq!(airi_render_pages(g.0, BOGUS, &mut page, 1, &mut count), 2);
        assert_eq!(err(&g), "airi_render_pages: unknown handle");
        let (mut v, mut i, mut d) = (Vertex::default(), 0u32, Draw::default());
        assert_eq!(
            airi_render_render(g.0, BOGUS, 0.0, &mut v, 1, &mut i, 1, &mut d, 1),
            2
        );
        assert_eq!(err(&g), "airi_render_render: unknown handle");
        assert_eq!(airi_render_set_lip_sync(g.0, BOGUS, 0.5), 2);
        assert_eq!(err(&g), "airi_render_set_lip_sync: unknown handle");
        assert_eq!(
            airi_render_set_emotion(
                g.0,
                BOGUS,
                c("happy").as_ptr(),
                c("emotion").as_ptr(),
                0.5,
                1,
                1
            ),
            2
        );
        assert_eq!(err(&g), "airi_render_set_emotion: unknown handle");
        assert_eq!(airi_render_set_ambient_phase(g.0, BOGUS, 0.5), 2);
        assert_eq!(err(&g), "airi_render_set_ambient_phase: unknown handle");
        assert_eq!(airi_render_set_options(g.0, BOGUS, c("{}").as_ptr()), 2);
        assert_eq!(err(&g), "airi_render_set_options: unknown handle");
        // Dispose of an unknown handle is the one idempotent success.
        assert_eq!(airi_render_dispose(g.0, BOGUS), 0);
        assert_eq!(
            released(state),
            0,
            "bogus dispose must not release the live texture"
        );
        assert_eq!(airi_render_dispose(g.0, h), 0);
        assert_eq!(released(state), 1);
        assert_eq!(
            airi_render_dispose(g.0, h),
            0,
            "second dispose stays idempotent"
        );
        assert_eq!(released(state), 1, "no double release");
    }
    drop(g);
    reclaim(state);
}

#[test]
fn pages_cap_zero_returns_rc3_reports_count_one_and_null_count_fails() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let (g, state) = make_backend(KIND_SPINE);
    let h = load_good(&g, &bundle);
    unsafe {
        let mut count = 99usize;
        assert_eq!(
            airi_render_pages(g.0, h, std::ptr::null_mut(), 0, &mut count),
            3
        );
        assert_eq!(
            count, 1,
            "cap-0 probe must still report the one composited page"
        );
        assert_eq!(
            airi_render_pages(g.0, h, std::ptr::null_mut(), 1, std::ptr::null_mut()),
            1
        );
    }
    let p = pages1(&g, h);
    assert_eq!(p.name, "synthetic.png");
    assert_eq!((p.width, p.height), (512, 512));
    assert_eq!(p.format, 0, "AIRI_RENDER_TEX_RGBA8");
    assert_eq!(
        p.pma, 1,
        "Spine output page is premultiplied and the Rune surface unpremultiplies it once"
    );
    assert!(p.pixels_nonnull);
    assert_eq!(p.pixels_len, 512 * 512 * 4);
    drop(g);
    reclaim(state);
}

#[test]
fn frame_counts_exact_unknown_zeroes_and_null_outs_tolerated() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let (g, state) = make_backend(KIND_SPINE);
    let h = load_good(&g, &bundle);
    // Two visible slots, one quad each: 8 vertices, 12 indices, 2 draws.
    assert_eq!(counts(&g, h), (8, 12, 2));
    unsafe {
        let (mut v, mut i, mut d) = (99usize, 99usize, 99usize);
        airi_render_frame_counts(g.0, BOGUS, &mut v, &mut i, &mut d);
        assert_eq!((v, i, d), (0, 0, 0), "unknown handle must zero all counts");
        let mut only_i = 0usize;
        airi_render_frame_counts(
            g.0,
            h,
            std::ptr::null_mut(),
            &mut only_i,
            std::ptr::null_mut(),
        );
        assert_eq!(only_i, 12);
    }
    drop(g);
    reclaim(state);
}

#[test]
fn render_undersized_caps_return_rc3_then_exact_caps_fill_valid_geometry() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let (g, state) = make_backend(KIND_SPINE);
    let h = load_good(&g, &bundle);
    let (nv, ni, nd) = counts(&g, h);
    assert_eq!((nv, ni, nd), (8, 12, 2));
    let mut verts = vec![Vertex::default(); nv];
    let mut idx = vec![0u32; ni];
    let mut draws = vec![Draw::default(); nd];
    unsafe {
        assert_eq!(
            airi_render_render(
                g.0,
                h,
                0.0,
                verts.as_mut_ptr(),
                nv - 1,
                idx.as_mut_ptr(),
                ni,
                draws.as_mut_ptr(),
                nd
            ),
            3,
            "vertex cap nv-1"
        );
        assert_eq!(
            airi_render_render(
                g.0,
                h,
                0.0,
                verts.as_mut_ptr(),
                nv,
                idx.as_mut_ptr(),
                ni - 1,
                draws.as_mut_ptr(),
                nd
            ),
            3,
            "index cap ni-1"
        );
        assert_eq!(
            airi_render_render(
                g.0,
                h,
                0.0,
                verts.as_mut_ptr(),
                nv,
                idx.as_mut_ptr(),
                ni,
                draws.as_mut_ptr(),
                nd - 1
            ),
            3,
            "draw cap nd-1"
        );
        assert_eq!(
            airi_render_render(
                g.0,
                h,
                1.0 / 60.0,
                verts.as_mut_ptr(),
                nv,
                idx.as_mut_ptr(),
                ni,
                draws.as_mut_ptr(),
                nd
            ),
            0,
            "{}",
            err(&g)
        );
    }
    for vtx in &verts {
        assert_eq!(vtx.z, 0.0, "flat 2D contract pins z=0");
        assert!(vtx.x.is_finite() && vtx.y.is_finite());
        assert!(
            (0.0..=1.0).contains(&vtx.u) && (0.0..=1.0).contains(&vtx.v),
            "uv out of page: {vtx:?}"
        );
    }
    for &index in &idx {
        assert!((index as usize) < nv, "index {index} out of vertex range");
    }
    for d in &draws {
        assert_eq!(d.page, 0, "single composited output page");
        assert!(
            d.alpha.is_finite() && (0.0..=1.0).contains(&d.alpha),
            "alpha {}",
            d.alpha
        );
        assert!((d.vertex_offset + d.vertex_count) as usize <= nv);
        assert!((d.index_offset + d.index_count) as usize <= ni);
    }
    let covered: u32 = draws.iter().map(|d| d.vertex_count).sum();
    assert_eq!(
        covered as usize, nv,
        "draws must cover every vertex exactly"
    );
    drop(g);
    reclaim(state);
}

#[test]
fn unknown_kind_load_is_rc2_unavailable_and_set_options_rc2() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    for (kind, available) in [(0, 1), (1, 1), (2, 1), (KIND_UNKNOWN, 0), (-1, 0)] {
        let (g, state) = make_backend(kind);
        assert_eq!(
            unsafe { airi_render_is_available(g.0) },
            available,
            "kind {kind}"
        );
        drop(g);
        reclaim(state);
    }
    let (g, state) = make_backend(KIND_UNKNOWN);
    let cp = c(bundle.to_str().unwrap());
    let mut h = Handle {
        id: 3,
        texture_id: 3,
    };
    assert_eq!(unsafe { airi_render_load(g.0, cp.as_ptr(), &mut h) }, 2);
    assert_eq!(
        err(&g),
        "airi_render_load: no native backend for this model kind yet"
    );
    assert_eq!(
        (h.id, h.texture_id),
        (3, 3),
        "failed load must not write the handle"
    );
    assert_eq!(minted(state), 0);
    assert_eq!(
        unsafe { airi_render_set_options(g.0, h, c("{}").as_ptr()) },
        2
    );
    drop(g);
    reclaim(state);
}

#[test]
fn malformed_spine_bundles_fail_rc1_no_mint_distinct_messages_then_recover() {
    let dir = tempfile::tempdir().unwrap();
    let (g, state) = make_backend(KIND_SPINE);
    let good = encode_bundle();
    let skel_len = u32::from_le_bytes(good[2..6].try_into().unwrap()) as usize;

    let mut wrong_kind = good.clone();
    wrong_kind[0] = 0; // VRM byte on a Spine backend
    let mut skel_over = good.clone();
    skel_over[2..6].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut atlas_over = good.clone();
    let atlas_at = 6 + skel_len;
    atlas_over[atlas_at..atlas_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());

    let cases: Vec<(Vec<u8>, &str)> = vec![
        (wrong_kind, "airi_render_load: bad bundle kind"),
        (Vec::new(), "airi_render_load: bad bundle kind"),
        (vec![KIND_SPINE as u8, 0], "airi_render_load: truncated"),
        (skel_over, "airi_render_load: truncated"),
        (atlas_over, "airi_render_load: truncated"),
    ];
    for (i, (bytes, want_err)) in cases.into_iter().enumerate() {
        let p = write_file(dir.path(), &format!("bad{i}.bundle"), &bytes);
        let cp = c(p.to_str().unwrap());
        let mut h = Handle {
            id: 0,
            texture_id: 0,
        };
        assert_eq!(
            unsafe { airi_render_load(g.0, cp.as_ptr(), &mut h) },
            1,
            "case {i}"
        );
        assert_eq!(err(&g), want_err, "case {i}");
        assert_eq!(minted(state), 0, "case {i} minted a texture");
    }

    // Syntactically invalid / malformed / empty skeletons inside a valid
    // bundle frame must fail with rc=1, descriptive last_error, and no mint.
    for (idx, bad_skel) in [&b"not json at all"[..], &b"{bad"[..], &b""[..], &b"{}"[..]]
        .into_iter()
        .enumerate()
    {
        let p = write_file(
            dir.path(),
            &format!("bad_skel_{idx}.bundle"),
            &encode_bundle_parts(bad_skel, ATLAS.as_bytes()),
        );
        let cp = c(p.to_str().unwrap());
        let mut h = Handle {
            id: 0,
            texture_id: 0,
        };
        assert_eq!(
            unsafe { airi_render_load(g.0, cp.as_ptr(), &mut h) },
            1,
            "bad_skel {idx}"
        );
        assert!(!err(&g).is_empty(), "bad_skel {idx} must set last_error");
        assert_eq!(minted(state), 0, "bad_skel {idx} must not mint a texture");
    }

    // Unreadable path.
    let cp = c("/nonexistent/airi-render-contract/missing.bundle");
    let mut h = Handle {
        id: 0,
        texture_id: 0,
    };
    assert_eq!(unsafe { airi_render_load(g.0, cp.as_ptr(), &mut h) }, 1);
    assert_eq!(err(&g), "airi_render_load: cannot read bundle");
    assert_eq!(minted(state), 0);

    // Backend stays usable and a successful load clears the stale error.
    let p = write_file(dir.path(), "good.bundle", &good);
    let h = load_good(&g, &p);
    assert_eq!(err(&g), "", "successful load must clear last_error");
    assert_eq!(minted(state), 1);
    assert_eq!(unsafe { airi_render_dispose(g.0, h) }, 0);
    drop(g);
    reclaim(state);
}

#[test]
fn set_options_clamps_render_scale_absent_and_malformed_keys_preserve_it() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let (g, state) = make_backend(KIND_SPINE);
    let h = load_good(&g, &bundle);
    assert_eq!((pages1(&g, h).width, pages1(&g, h).height), (512, 512));

    // parseSpineOptions clamps renderScale to [0.1, 4]; raster output edge is
    // 512*scale clamped to [64, 2048]: 4 -> 2048, 0.1 -> 64.
    let set = |g: &Guard, json: Option<&str>| {
        let ptr = json.map(|j| c(j).into_raw());
        let rc = unsafe { airi_render_set_options(g.0, h, ptr.unwrap_or(core::ptr::null_mut())) };
        if let Some(p) = ptr {
            unsafe {
                let _ = CString::from_raw(p);
            }
        }
        rc
    };
    assert_eq!(set(&g, Some(r#"{"renderScale":10}"#)), 0);
    assert_eq!(pages1(&g, h).width, 2048, "renderScale 10 clamps to 4");
    assert_eq!(set(&g, Some(r#"{"renderScale":0.01}"#)), 0);
    assert_eq!(
        pages1(&g, h).width,
        64,
        "renderScale 0.01 clamps to 0.1 then edge to 64"
    );
    // Absent key, malformed value, and NULL json all preserve the last scale.
    for json in [
        Some("{}"),
        Some(r#"{"renderScale":}"#),
        Some(r#"{"mixDuration":1.0}"#),
        None,
    ] {
        assert_eq!(set(&g, json), 0, "json {json:?}");
        assert_eq!(
            pages1(&g, h).width,
            64,
            "json {json:?} must not change scale"
        );
    }
    // Whitespace/newlines around ':' are skipped by the tiny extractor.
    assert_eq!(set(&g, Some("{\n \"renderScale\" \t : \n 0.5 }")), 0);
    let p = pages1(&g, h);
    assert_eq!((p.width, p.height), (256, 256));
    assert_eq!(p.pixels_len, 256 * 256 * 4);
    // Idle toggle branches execute and leave a renderable model.
    assert_eq!(set(&g, Some(r#"{"idleAnimationEnabled":false}"#)), 0);
    assert_eq!(set(&g, Some(r#"{"idleAnimationEnabled":true}"#)), 0);
    assert_eq!(counts(&g, h), (8, 12, 2));
    drop(g);
    reclaim(state);
}

#[test]
fn two_models_independent_handles_sinks_and_destroy_releases_only_survivor() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let (g, state) = make_backend(KIND_SPINE);
    let h1 = load_good(&g, &bundle);
    let h2 = load_good(&g, &bundle);
    assert_eq!(
        h2.id,
        h1.id + 1,
        "ids come from the monotonic nextId counter"
    );
    assert_ne!(h1.texture_id, h2.texture_id);
    assert_eq!(minted(state), 2);

    assert_eq!(unsafe { airi_render_set_lip_sync(g.0, h1, 0.8) }, 0);
    let mut lip2 = -1.0f32;
    assert_eq!(unsafe { airi_render_get_lip_sync(g.0, h2, &mut lip2) }, 0);
    assert_eq!(lip2, 0.0, "sinks are per-model, not per-backend");
    assert_eq!(
        unsafe {
            airi_render_set_emotion(g.0, h2, c("sad").as_ptr(), c("emotion").as_ptr(), 0.6, 9, 9)
        },
        0
    );
    unsafe {
        let (mut tag, mut kind) = (std::ptr::null(), std::ptr::null());
        let (mut inten, mut seq, mut ts) = (0.0f32, 0u64, 0i64);
        assert_eq!(
            airi_render_get_emotion(g.0, h1, &mut tag, &mut kind, &mut inten, &mut seq, &mut ts),
            0
        );
        assert_eq!(
            (txt(tag), seq),
            (String::new(), 0),
            "h1 must not see h2's emotion"
        );
    }

    assert_eq!(unsafe { airi_render_dispose(g.0, h1) }, 0);
    assert_eq!(released(state), 1);
    assert_eq!(last_released(state), h1.texture_id);
    // Destroy releases only the survivor's texture, exactly once.
    drop(g);
    assert_eq!(released(state), 2);
    assert_eq!(last_released(state), h2.texture_id);
    assert_eq!(minted(state), released(state));
    reclaim(state);
}

#[test]
fn null_texture_callbacks_yield_zero_texture_id_and_safe_dispose_destroy() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_file(dir.path(), "m.bundle", &encode_bundle());
    let b = unsafe { airi_render_create(KIND_SPINE, None, None, std::ptr::null_mut()) };
    assert!(!b.is_null());
    let g = Guard(b);
    let h = load_good(&g, &bundle);
    assert_eq!(
        h.texture_id, 0,
        "no register callback means texture id 0, never fabricated"
    );
    assert_eq!(
        pages1(&g, h).width,
        512,
        "null callbacks must not block the CPU raster page"
    );
    assert_eq!(unsafe { airi_render_dispose(g.0, h) }, 0);
    drop(g); // destroy with a live-null release callback must not crash
}
