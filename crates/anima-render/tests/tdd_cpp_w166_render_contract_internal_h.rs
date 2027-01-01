// SPDX-License-Identifier: MIT
//! Tests for `cpp/render_contract_internal.h` struct defaults via the public frozen ABI.
//!
//! The header defines only POD/table state (`struct ModelEntry` and
//! `struct airi_render_backend`), so every expectation below is observable
//! through the frozen ABI in `render_contract.cpp`, which is the header's
//! sole consumer alongside the VRM backend:
//!   * `nextId = 1` -> first successful load gets handle id 1, ids are
//!     post-incremented and never reused after dispose.
//!   * `ModelEntry{}` sink defaults (`lipSync/ambientPhase/emotion*` all
//!     zero/empty) read back verbatim before any setter runs.
//!   * `lastError` starts empty and carries the loud failure for unknown
//!     handles in the Spine `models` table (`models.find` miss -> rc 2).
//!   * `kind/callbacks/ctx` wired by `airi_render_create`; `destroy` walks
//!     `models` releasing each entry's `texture_ids`.
//!   * `register_texture/release_texture = nullptr` defaults: NULL
//!     callbacks yield texture id 0 and skip release (no null call-through).
//!   * `spine_render_scale = 1.0` default with [0.1, 4.0] clamp, observable
//!     as the composited page size through `airi_render_pages`.
//!   * Capacity guard in `airi_render_render`: exact `frame_counts` fit is
//!     accepted, one short in any dimension returns rc 3.
//!
//! Internal-only fields with no public observable (tested via nearest
//! contract above): `session/vrm/mmd/spine_raster` pointers (observable
//! only indirectly as "load succeeds / entry exists"), `kind` defaulting
//! to `AIRI_RENDER_KIND_VRM` before `create` overwrites it (no public
//! read-back of an unconfigured backend), and `texture_ids` ordering
//! inside one entry (Spine entries hold exactly one id).
//!
//! Spine fixtures are used for the entry-table assertions because the
//! internal `models` map is the Spine path (VRM/MMD/Live2D dispatch to
//! their own tables before touching it).

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use anima_render::contract::ffi as _ffi_anchor;
#[allow(dead_code)]
fn _link_anchor() -> *const u8 {
    std::mem::size_of::<_ffi_anchor::airi_render_handle>() as *const u8
}

const ATLAS: &str =
    "synthetic.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,32,32\nmouth\nbounds:0,0,16,16\n";

const SKELETON_JSON: &str = r#"{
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

const KIND_SPINE: i32 = 1;

/// Opaque backend, mirroring the frozen contract (defined privately in
/// `render_contract_internal.h`).
#[repr(C)]
struct airi_render_backend {
    _private: [u8; 0],
}
type Backend = *mut airi_render_backend;
const NULL_BACKEND: Backend = std::ptr::null_mut();

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct airi_render_handle {
    id: u64,
    texture_id: u32,
}

#[repr(C)]
struct airi_render_page {
    name: *const c_char,
    width: u32,
    height: u32,
    format: i32,
    premultiplied_alpha: i32,
    pixels: *const u8,
    pixels_len: usize,
}

type RegisterTexture = unsafe extern "C" fn(*mut c_void, u32, u32) -> u32;
type ReleaseTexture = unsafe extern "C" fn(*mut c_void, u32);

extern "C" {
    fn airi_render_create(
        kind: i32,
        register_texture: Option<RegisterTexture>,
        release_texture: Option<ReleaseTexture>,
        ctx: *mut c_void,
    ) -> Backend;
    fn airi_render_destroy(backend: Backend);
    fn airi_render_load_with_options(
        backend: Backend,
        asset_path: *const c_char,
        options_json: *const c_char,
        out_handle: *mut airi_render_handle,
    ) -> i32;
    fn airi_render_set_options(
        backend: Backend,
        handle: airi_render_handle,
        options_json: *const c_char,
    ) -> i32;
    fn airi_render_is_available(backend: Backend) -> i32;
    fn airi_render_last_error(backend: Backend) -> *const c_char;
    fn airi_render_pages(
        backend: Backend,
        handle: airi_render_handle,
        out_pages: *mut airi_render_page,
        page_cap: usize,
        out_count: *mut usize,
    ) -> i32;
    fn airi_render_frame_counts(
        backend: Backend,
        handle: airi_render_handle,
        out_vertices: *mut usize,
        out_indices: *mut usize,
        out_draws: *mut usize,
    );
    fn airi_render_set_lip_sync(backend: Backend, handle: airi_render_handle, weight: f32) -> i32;
    fn airi_render_set_emotion(
        backend: Backend,
        handle: airi_render_handle,
        tag: *const c_char,
        kind: *const c_char,
        intensity: f32,
        seq: u64,
        ts_ms: i64,
    ) -> i32;
    fn airi_render_set_ambient_phase(
        backend: Backend,
        handle: airi_render_handle,
        phase: f32,
    ) -> i32;
    fn airi_render_dispose(backend: Backend, handle: airi_render_handle) -> i32;
    fn airi_render_get_lip_sync(
        backend: Backend,
        handle: airi_render_handle,
        out_weight: *mut f32,
    ) -> i32;
    fn airi_render_get_emotion(
        backend: Backend,
        handle: airi_render_handle,
        out_tag: *mut *const c_char,
        out_kind: *mut *const c_char,
        out_intensity: *mut f32,
        out_seq: *mut u64,
        out_ts_ms: *mut i64,
    ) -> i32;
    fn airi_render_get_ambient_phase(
        backend: Backend,
        handle: airi_render_handle,
        out_phase: *mut f32,
    ) -> i32;
    fn airi_render_render(
        backend: Backend,
        handle: airi_render_handle,
        delta_seconds: f32,
        out_vertices: *mut airi_render_vertex,
        vertex_cap: usize,
        out_indices: *mut u32,
        index_cap: usize,
        out_draws: *mut airi_render_draw,
        draw_cap: usize,
    ) -> i32;
}

#[repr(C)]
#[derive(Default, Clone)]
struct airi_render_vertex {
    x: f32,
    y: f32,
    z: f32,
    u: f32,
    v: f32,
}

#[repr(C)]
#[derive(Default, Clone)]
struct airi_render_draw {
    page: u32,
    blend: i32,
    alpha: f32,
    vertex_offset: u32,
    vertex_count: u32,
    index_offset: u32,
    index_count: u32,
}

/// Platform registry: mints monotonic ids starting at 1, records sizes and
/// every released id in order.
struct State {
    next: AtomicU32,
    released_ids: Mutex<Vec<u32>>,
    minted_sizes: Mutex<Vec<(u32, u32)>>,
}

unsafe extern "C" fn register(ctx: *mut c_void, w: u32, h: u32) -> u32 {
    let state = &*(ctx as *const State);
    // Nounwind-safe: into_inner recovers data if a test failure poisoned
    // the mutex; panicking in this FFI callback aborts and masks the real
    // failure (backend Drop runs this during unwind).
    state
        .minted_sizes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((w, h));
    state.next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release(ctx: *mut c_void, id: u32) {
    let state = &*(ctx as *const State);
    state
        .released_ids
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(id);
}

fn encode_bundle() -> Vec<u8> {
    let mut out = vec![KIND_SPINE as u8, 0u8];
    out.extend_from_slice(&(SKELETON_JSON.len() as u32).to_le_bytes());
    out.extend_from_slice(SKELETON_JSON.as_bytes());
    out.extend_from_slice(&(ATLAS.len() as u32).to_le_bytes());
    out.extend_from_slice(ATLAS.as_bytes());
    out
}

fn write_bundle(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("model.bundle");
    std::fs::write(&path, encode_bundle()).expect("write bundle");
    path
}

fn make_backend(kind: i32) -> (Backend, *mut State) {
    let state = Box::into_raw(Box::new(State {
        next: AtomicU32::new(1),
        released_ids: Mutex::new(Vec::new()),
        minted_sizes: Mutex::new(Vec::new()),
    }));
    let backend =
        unsafe { airi_render_create(kind, Some(register), Some(release), state as *mut c_void) };
    assert!(
        !backend.is_null(),
        "airi_render_create must never return NULL"
    );
    (backend, state)
}

fn cleanup(backend: Backend, state: *mut State) {
    destroy_only(backend);
    reclaim(state);
}

fn destroy_only(backend: Backend) {
    unsafe { airi_render_destroy(backend) };
}

fn reclaim(state: *mut State) {
    unsafe { drop(Box::from_raw(state)) };
}

fn minted(state: *mut State) -> u32 {
    unsafe { &*state }.next.load(Ordering::SeqCst) - 1
}

fn released(state: *mut State) -> Vec<u32> {
    unsafe { &*state }.released_ids.lock().unwrap().clone()
}

fn minted_sizes(state: *mut State) -> Vec<(u32, u32)> {
    unsafe { &*state }.minted_sizes.lock().unwrap().clone()
}

fn last_error(backend: Backend) -> String {
    let ptr = unsafe { airi_render_last_error(backend) };
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn cstring(s: &str) -> CString {
    CString::new(s).unwrap()
}

fn load_ok(backend: Backend, path: &std::path::Path) -> airi_render_handle {
    let cpath = cstring(path.to_str().unwrap());
    let mut out = airi_render_handle {
        id: 0,
        texture_id: 0,
    };
    let rc = unsafe {
        airi_render_load_with_options(backend, cpath.as_ptr(), std::ptr::null(), &mut out)
    };
    assert_eq!(
        rc,
        0,
        "load must succeed, last_error={}",
        last_error(backend)
    );
    out
}

fn get_lip_sync(backend: Backend, handle: airi_render_handle) -> (i32, f32) {
    let mut out = -999.0f32;
    let rc = unsafe { airi_render_get_lip_sync(backend, handle, &mut out) };
    (rc, out)
}

fn get_ambient(backend: Backend, handle: airi_render_handle) -> (i32, f32) {
    let mut out = -999.0f32;
    let rc = unsafe { airi_render_get_ambient_phase(backend, handle, &mut out) };
    (rc, out)
}

fn get_emotion(
    backend: Backend,
    handle: airi_render_handle,
) -> (i32, String, String, f32, u64, i64) {
    let mut tag: *const c_char = std::ptr::null();
    let mut kind: *const c_char = std::ptr::null();
    let (mut intensity, mut seq, mut ts_ms) = (-999.0f32, 999u64, 999i64);
    let rc = unsafe {
        airi_render_get_emotion(
            backend,
            handle,
            &mut tag,
            &mut kind,
            &mut intensity,
            &mut seq,
            &mut ts_ms,
        )
    };
    let to_string = |p: *const c_char| {
        if p.is_null() {
            String::from("<null>")
        } else {
            unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
        }
    };
    (rc, to_string(tag), to_string(kind), intensity, seq, ts_ms)
}

fn frame_count(backend: Backend, handle: airi_render_handle) -> (usize, usize, usize) {
    let (mut nv, mut ni, mut nd) = (usize::MAX, usize::MAX, usize::MAX);
    unsafe { airi_render_frame_counts(backend, handle, &mut nv, &mut ni, &mut nd) };
    (nv, ni, nd)
}

fn page_size(backend: Backend, handle: airi_render_handle) -> (u32, u32) {
    let mut pages = [airi_render_page {
        name: std::ptr::null(),
        width: 0,
        height: 0,
        format: 0,
        premultiplied_alpha: 0,
        pixels: std::ptr::null(),
        pixels_len: 0,
    }];
    let mut count = 0usize;
    let rc = unsafe { airi_render_pages(backend, handle, pages.as_mut_ptr(), 1, &mut count) };
    assert_eq!(rc, 0, "pages rc, last_error={}", last_error(backend));
    assert_eq!(count, 1, "one composited output page");
    let name = unsafe { CStr::from_ptr(pages[0].name) }
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        name, "synthetic.png",
        "spine_page_name from first atlas page"
    );
    assert_eq!(pages[0].format, 0, "AIRI_RENDER_TEX_RGBA8");
    (pages[0].width, pages[0].height)
}

#[test]
fn fresh_backend_has_empty_last_error_and_next_id_starts_at_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(KIND_SPINE);

    // `airi_render_backend{}` value-init: lastError empty, no models yet.
    assert_eq!(
        last_error(backend),
        "",
        "fresh backend lastError must be empty"
    );
    assert_eq!(
        unsafe { airi_render_is_available(backend) },
        1,
        "SPINE compiled in"
    );
    assert_eq!(minted(state), 0, "create must mint nothing");

    let handle = load_ok(backend, &bundle);
    // `nextId = 1` with post-increment in the load path.
    assert_eq!(handle.id, 1, "first handle id must be the initial nextId");
    assert_eq!(handle.texture_id, 1, "first minted texture id");
    assert_eq!(
        minted_sizes(state),
        vec![(512, 512)],
        "default renderScale page"
    );

    // Page-count probe with cap 0 reports 1 page but fails rc 3.
    let mut count = 0usize;
    let _probe = airi_render_page {
        name: std::ptr::null(),
        width: 0,
        height: 0,
        format: 0,
        premultiplied_alpha: 0,
        pixels: std::ptr::null(),
        pixels_len: 0,
    };
    let rc = unsafe { airi_render_pages(backend, handle, std::ptr::null_mut(), 0, &mut count) };
    assert_eq!(rc, 3, "cap 0 must fail after reporting the count");
    assert_eq!(count, 1);

    assert_eq!(unsafe { airi_render_dispose(backend, handle) }, 0);
    cleanup(backend, state);
}

#[test]
fn model_entry_sink_defaults_read_back_zero_before_any_setter() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(KIND_SPINE);
    let handle = load_ok(backend, &bundle);

    // ModelEntry{} defaults: lipSync/ambientPhase/emotion* zero-initialized.
    assert_eq!(get_lip_sync(backend, handle), (0, 0.0), "lipSync default");
    assert_eq!(
        get_ambient(backend, handle),
        (0, 0.0),
        "ambientPhase default"
    );
    assert_eq!(
        get_emotion(backend, handle),
        (0, String::new(), String::new(), 0.0, 0, 0),
        "emotionTag/emotionKind/emotionIntensity/emotionSeq/emotionTsMs defaults"
    );

    assert_eq!(unsafe { airi_render_dispose(backend, handle) }, 0);
    cleanup(backend, state);
}

#[test]
fn sink_setters_round_trip_clamp_and_overwrite_entry_fields() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(KIND_SPINE);
    let handle = load_ok(backend, &bundle);

    // lipSync: exact round-trip (binary fractions), then clamp01 both ways.
    assert_eq!(
        unsafe { airi_render_set_lip_sync(backend, handle, 0.75) },
        0
    );
    assert_eq!(get_lip_sync(backend, handle), (0, 0.75));
    assert_eq!(
        unsafe { airi_render_set_lip_sync(backend, handle, -0.5) },
        0
    );
    assert_eq!(
        get_lip_sync(backend, handle),
        (0, 0.0),
        "negative clamps to 0"
    );
    assert_eq!(unsafe { airi_render_set_lip_sync(backend, handle, 2.0) }, 0);
    assert_eq!(
        get_lip_sync(backend, handle),
        (0, 1.0),
        "over-1 clamps to 1"
    );

    // ambientPhase: same clamp01 contract.
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(backend, handle, 0.25) },
        0
    );
    assert_eq!(get_ambient(backend, handle), (0, 0.25));
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(backend, handle, 7.0) },
        0
    );
    assert_eq!(get_ambient(backend, handle), (0, 1.0));

    // emotion: verbatim fields, intensity clamped, seq/ts unclamped (even negative ts).
    let tag = cstring("happy");
    let kind = cstring("emotion");
    assert_eq!(
        unsafe {
            airi_render_set_emotion(backend, handle, tag.as_ptr(), kind.as_ptr(), 1.5, 42, -123)
        },
        0
    );
    assert_eq!(
        get_emotion(backend, handle),
        (0, "happy".to_string(), "emotion".to_string(), 1.0, 42, -123),
        "intensity clamp01, seq/ts stored verbatim"
    );

    // Overwrite replaces (not appends); NULL tag/kind become empty strings.
    let tag2 = cstring("sad");
    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                backend,
                handle,
                tag2.as_ptr(),
                std::ptr::null(),
                0.5,
                43,
                1000,
            )
        },
        0
    );
    assert_eq!(
        get_emotion(backend, handle),
        (0, "sad".to_string(), String::new(), 0.5, 43, 1000),
        "NULL kind maps to empty emotionKind"
    );
    // NULL tag and empty tag map to empty emotionTag without aborting.
    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                backend,
                handle,
                std::ptr::null(),
                std::ptr::null(),
                0.25,
                44,
                1001,
            )
        },
        0
    );
    assert_eq!(
        get_emotion(backend, handle),
        (0, String::new(), String::new(), 0.25, 44, 1001),
        "NULL tag/kind map to empty strings on overwrite"
    );
    let empty_tag = cstring("");
    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                backend,
                handle,
                empty_tag.as_ptr(),
                std::ptr::null(),
                0.5,
                45,
                1002,
            )
        },
        0
    );
    assert_eq!(
        get_emotion(backend, handle),
        (0, String::new(), String::new(), 0.5, 45, 1002),
        "empty tag maps to empty emotionTag without aborting"
    );

    assert_eq!(unsafe { airi_render_dispose(backend, handle) }, 0);
    cleanup(backend, state);
}

#[test]
fn next_id_is_monotonic_and_never_reused_after_dispose() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(KIND_SPINE);

    let h1 = load_ok(backend, &bundle);
    let h2 = load_ok(backend, &bundle);
    assert_eq!(
        (h1.id, h2.id),
        (1, 2),
        "concurrent models get sequential ids"
    );
    assert_eq!((h1.texture_id, h2.texture_id), (1, 2));

    assert_eq!(unsafe { airi_render_dispose(backend, h1) }, 0);
    assert_eq!(released(state), vec![1], "only h1's texture released");

    // The disposed id 1 must not be recycled for the next load.
    let h3 = load_ok(backend, &bundle);
    assert_eq!(h3.id, 3, "nextId never reuses a disposed slot");
    assert_eq!(h3.texture_id, 3);

    // Survivors stay fully usable after h1's disposal.
    assert_eq!(get_lip_sync(backend, h2).0, 0);
    assert_eq!(get_lip_sync(backend, h3).0, 0);
    assert_eq!(
        get_lip_sync(backend, h1),
        (2, -999.0),
        "disposed entry is gone, out untouched"
    );

    destroy_only(backend);
    let mut survivors = released(state);
    survivors.sort_unstable();
    assert_eq!(survivors, vec![1, 2, 3], "destroy releases survivors");
    reclaim(state);
}

#[test]
fn unknown_handle_fails_loudly_on_every_spine_entry_verb() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(KIND_SPINE);
    let live = load_ok(backend, &bundle);
    let bogus = airi_render_handle {
        id: 999_999,
        texture_id: 0,
    };

    // Getters: rc 2, out-params untouched, lastError names the failure.
    assert_eq!(get_lip_sync(backend, bogus), (2, -999.0));
    assert!(
        last_error(backend).contains("unknown handle"),
        "lip: {}",
        last_error(backend)
    );
    assert_eq!(get_ambient(backend, bogus), (2, -999.0));
    assert_eq!(get_emotion(backend, bogus).0, 2);
    assert!(last_error(backend).contains("unknown handle"));

    // Setters: rc 2 as well (never a silent write into a missing entry).
    assert_eq!(unsafe { airi_render_set_lip_sync(backend, bogus, 0.5) }, 2);
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(backend, bogus, 0.5) },
        2
    );
    let tag = cstring("happy");
    assert_eq!(
        unsafe { airi_render_set_emotion(backend, bogus, tag.as_ptr(), tag.as_ptr(), 0.5, 1, 1) },
        2
    );
    let empty_opts = cstring("{}");
    assert_eq!(
        unsafe { airi_render_set_options(backend, bogus, empty_opts.as_ptr()) },
        2
    );
    assert!(last_error(backend).contains("unknown handle"));

    // Pages: rc 2; frame counts: zeroes (sentinel overwritten).

    let mut count = 77usize;
    assert_eq!(
        unsafe { airi_render_pages(backend, bogus, std::ptr::null_mut(), 4, &mut count) },
        2
    );
    let (mut nv, mut ni, mut nd) = (9usize, 9usize, 9usize);
    unsafe { airi_render_frame_counts(backend, bogus, &mut nv, &mut ni, &mut nd) };
    assert_eq!(
        (nv, ni, nd),
        (0, 0, 0),
        "unknown handle frame counts are zeroed"
    );

    // The bogus-handle traffic must not disturb the live entry.
    assert_eq!(get_lip_sync(backend, live), (0, 0.0));
    assert_eq!(page_size(backend, live), (512, 512));

    cleanup(backend, state);
}

#[test]
fn dispose_releases_exact_entry_texture_ids_once_and_erases_entry() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(KIND_SPINE);
    let h1 = load_ok(backend, &bundle);
    let h2 = load_ok(backend, &bundle);

    assert_eq!(unsafe { airi_render_dispose(backend, h1) }, 0);
    assert_eq!(
        released(state),
        vec![h1.texture_id],
        "exact texture id, once"
    );

    // Erased: every other verb now misses the models table.
    assert_eq!(get_lip_sync(backend, h1).0, 2);
    assert_eq!(get_emotion(backend, h1).0, 2);
    assert_eq!(unsafe { airi_render_set_lip_sync(backend, h1, 0.5) }, 2);

    // Dispose itself is idempotent: success, no second release.
    assert_eq!(unsafe { airi_render_dispose(backend, h1) }, 0);
    assert_eq!(released(state), vec![h1.texture_id], "no double release");

    // h2 untouched.
    assert_eq!(get_lip_sync(backend, h2).0, 0);
    assert_eq!(page_size(backend, h2), (512, 512));

    destroy_only(backend);
    let mut both = released(state);
    both.sort_unstable();
    assert_eq!(both, vec![h1.texture_id, h2.texture_id]);
    reclaim(state);
}

#[test]
fn destroy_with_live_models_releases_every_entry_texture() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(KIND_SPINE);
    let h1 = load_ok(backend, &bundle);
    let h2 = load_ok(backend, &bundle);
    assert_eq!(minted(state), 2);
    assert!(
        released(state).is_empty(),
        "nothing released before destroy"
    );

    // No dispose: airi_render_destroy walks `models` and releases each
    // entry's texture_ids through the injected callback.
    destroy_only(backend);
    let mut both = released(state);
    both.sort_unstable();
    assert_eq!(
        both,
        vec![h1.texture_id, h2.texture_id],
        "destroy releases both live entries exactly once"
    );
    reclaim(state);
}

#[test]
fn two_backends_have_independent_next_id_and_model_tables() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend_a, state_a) = make_backend(KIND_SPINE);
    let (backend_b, state_b) = make_backend(KIND_SPINE);

    let ha = load_ok(backend_a, &bundle);
    let hb = load_ok(backend_b, &bundle);
    assert_eq!(ha.id, 1, "each backend's nextId starts at 1");
    assert_eq!(hb.id, 1);

    assert_eq!(unsafe { airi_render_set_lip_sync(backend_a, ha, 0.5) }, 0);
    assert_eq!(get_lip_sync(backend_a, ha), (0, 0.5));
    assert_eq!(
        get_lip_sync(backend_b, hb),
        (0, 0.0),
        "tables are per-backend"
    );

    // Disposing the same numeric id on A must not disturb B's entry.
    assert_eq!(unsafe { airi_render_dispose(backend_a, ha) }, 0);
    assert!(released(state_b).is_empty());
    assert_eq!(
        get_lip_sync(backend_b, hb),
        (0, 0.0),
        "B entry survives A dispose"
    );

    destroy_only(backend_a);
    destroy_only(backend_b);
    assert_eq!(released(state_a), vec![1]);
    assert_eq!(released(state_b), vec![1], "B released at its own destroy");
    reclaim(state_a);
    reclaim(state_b);
}

#[test]
fn set_options_updates_stored_render_scale_and_absent_keys_preserve_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(KIND_SPINE);
    let handle = load_ok(backend, &bundle);
    assert_eq!(
        page_size(backend, handle),
        (512, 512),
        "default spine_render_scale 1.0"
    );

    // Present renderScale updates ModelEntry::spine_render_scale (and the
    // raster), observable as the resized output page.
    let opts = cstring(r#"{"renderScale":0.5}"#);
    assert_eq!(
        unsafe { airi_render_set_options(backend, handle, opts.as_ptr()) },
        0
    );
    assert_eq!(page_size(backend, handle), (256, 256));

    // Absent renderScale (other key, empty object, empty string) preserves
    // the stored scale instead of resetting to the struct default.
    for json in [r#"{"animationSpeed":2.0}"#, "{}", ""] {
        let opts = cstring(json);
        assert_eq!(
            unsafe { airi_render_set_options(backend, handle, opts.as_ptr()) },
            0,
            "set_options {json}"
        );
        assert_eq!(
            page_size(backend, handle),
            (256, 256),
            "preserved after {json}"
        );
    }

    // Sinks stored in the same entry are untouched by options traffic.
    assert_eq!(unsafe { airi_render_set_lip_sync(backend, handle, 0.5) }, 0);
    let opts = cstring(r#"{"renderScale":1.0}"#);
    assert_eq!(
        unsafe { airi_render_set_options(backend, handle, opts.as_ptr()) },
        0
    );
    assert_eq!(get_lip_sync(backend, handle), (0, 0.5));
    assert_eq!(page_size(backend, handle), (512, 512));

    assert_eq!(unsafe { airi_render_dispose(backend, handle) }, 0);
    cleanup(backend, state);
}

#[test]
fn failed_loads_consume_no_id_mint_nothing_and_leave_out_handle_untouched() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let garbage = dir.path().join("garbage.bundle");
    std::fs::write(&garbage, b"not a bundle").expect("write garbage");
    let (backend, state) = make_backend(KIND_SPINE);

    let sentinel = airi_render_handle {
        id: 777,
        texture_id: 888,
    };
    for path in ["/nonexistent/missing.bundle", garbage.to_str().unwrap()] {
        let cpath = cstring(path);
        let mut out = sentinel;
        let rc = unsafe {
            airi_render_load_with_options(backend, cpath.as_ptr(), std::ptr::null(), &mut out)
        };
        assert_ne!(rc, 0, "load of {path} must fail");
        assert_eq!(out, sentinel, "failed load must not write out_handle");
        assert!(!last_error(backend).is_empty(), "failure is loud");
    }
    assert_eq!(minted(state), 0, "failed loads mint no texture");
    assert!(released(state).is_empty());

    // nextId only advances on the success path: still 1.
    let handle = load_ok(backend, &bundle);
    assert_eq!(handle.id, 1, "failures must not consume ids");

    cleanup(backend, state);
}

#[test]
fn null_backend_guards_fail_without_crashing_or_touching_out_params() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let cpath = cstring(bundle.to_str().unwrap());

    // last_error/is_available/destroy have explicit NULL contracts.
    assert_eq!(last_error(NULL_BACKEND), "");
    assert_eq!(unsafe { airi_render_is_available(NULL_BACKEND) }, 0);
    unsafe { airi_render_destroy(NULL_BACKEND) }; // must be a safe no-op

    // Sink getters/setters and dispose: rc 1, out-params untouched.
    let handle = airi_render_handle {
        id: 1,
        texture_id: 1,
    };
    assert_eq!(get_lip_sync(NULL_BACKEND, handle), (1, -999.0));
    assert_eq!(get_ambient(NULL_BACKEND, handle), (1, -999.0));
    assert_eq!(get_emotion(NULL_BACKEND, handle).0, 1);
    assert_eq!(
        unsafe { airi_render_set_lip_sync(NULL_BACKEND, handle, 0.5) },
        1
    );
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(NULL_BACKEND, handle, 0.5) },
        1
    );
    assert_eq!(unsafe { airi_render_dispose(NULL_BACKEND, handle) }, 1);

    // Load with NULL backend: rc 1 and out_handle untouched.
    let sentinel = airi_render_handle {
        id: 777,
        texture_id: 888,
    };
    let mut out = sentinel;
    let rc = unsafe {
        airi_render_load_with_options(NULL_BACKEND, cpath.as_ptr(), std::ptr::null(), &mut out)
    };
    assert_eq!(rc, 1);
    assert_eq!(out, sentinel);

    // frame_counts with NULL backend zeroes counts cleanly.
    let (mut nv, mut ni, mut nd) = (77usize, 88usize, 99usize);
    unsafe { airi_render_frame_counts(NULL_BACKEND, handle, &mut nv, &mut ni, &mut nd) };
    assert_eq!((nv, ni, nd), (0, 0, 0), "NULL backend zeroes frame counts");
}

#[test]
fn unknown_kind_backend_is_unavailable_and_load_fails_loudly() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(99);

    assert_eq!(
        unsafe { airi_render_is_available(backend) },
        0,
        "kind 99 has no renderer"
    );

    let cpath = cstring(bundle.to_str().unwrap());
    let sentinel = airi_render_handle {
        id: 777,
        texture_id: 888,
    };
    let mut out = sentinel;
    let rc = unsafe {
        airi_render_load_with_options(backend, cpath.as_ptr(), std::ptr::null(), &mut out)
    };
    assert_eq!(rc, 2, "unknown kind load rc");
    assert_eq!(out, sentinel);
    assert!(
        last_error(backend).contains("no native backend"),
        "loud: {}",
        last_error(backend)
    );
    assert_eq!(minted(state), 0);

    // Sink reads fall through to the (empty) Spine models table and miss.
    let bogus = airi_render_handle {
        id: 1,
        texture_id: 0,
    };
    assert_eq!(get_lip_sync(backend, bogus).0, 2);

    cleanup(backend, state);
}

#[test]
fn null_callbacks_default_to_no_texture_and_no_release() {
    // `register_texture/release_texture = nullptr` defaults: `create` wired
    // with NULL callbacks must not call through null. Load mints texture id
    // 0 (the `register_texture ? ... : 0` fallback) and dispose/destroy
    // skip release entirely.
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let backend = unsafe { airi_render_create(KIND_SPINE, None, None, std::ptr::null_mut()) };
    assert!(!backend.is_null());

    let handle = load_ok(backend, &bundle);
    assert_eq!(handle.id, 1);
    assert_eq!(
        handle.texture_id, 0,
        "NULL register_texture falls back to texture 0"
    );
    assert_eq!(page_size(backend, handle), (512, 512));
    assert_eq!(get_lip_sync(backend, handle), (0, 0.0));

    // NULL release_texture: dispose still erases the entry and succeeds.
    assert_eq!(unsafe { airi_render_dispose(backend, handle) }, 0);
    assert_eq!(
        get_lip_sync(backend, handle).0,
        2,
        "entry erased despite NULL release"
    );

    // Destroy with a live entry also tolerates NULL release.
    let h2 = load_ok(backend, &bundle);
    assert_eq!(h2.id, 2);
    unsafe { airi_render_destroy(backend) };
}

#[test]
fn render_capacity_boundary_exact_fit_ok_one_short_rc3() {
    // `airi_render_render` capacity guard: `nv > vertex_cap || ...` -> rc 3.
    // Exactly `frame_counts` is accepted; one short in any dimension is
    // rejected with rc 3.
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(KIND_SPINE);
    let handle = load_ok(backend, &bundle);

    let (nv, ni, nd) = frame_count(backend, handle);
    assert!(
        nv > 0 && ni > 0 && nd > 0,
        "synthetic bundle must produce geometry: ({:?}, {:?}, {:?})",
        nv,
        ni,
        nd
    );

    let render_with = |vc: usize, ic: usize, dc: usize| -> i32 {
        let mut vertices = vec![airi_render_vertex::default(); vc.max(1)];
        let mut indices = vec![0xDEADu32; ic.max(1)];
        let mut draws = vec![airi_render_draw::default(); dc.max(1)];
        let rc = unsafe {
            airi_render_render(
                backend,
                handle,
                0.0,
                vertices.as_mut_ptr(),
                vc,
                indices.as_mut_ptr(),
                ic,
                draws.as_mut_ptr(),
                dc,
            )
        };
        if vc == nv && ic == ni && dc == nd {
            assert_eq!(
                rc,
                0,
                "exact-fit caps must render, last_error={}",
                last_error(backend)
            );
        }
        rc
    };

    assert_eq!(render_with(nv, ni, nd), 0, "exact fit accepted");
    assert_eq!(render_with(nv - 1, ni, nd), 3, "one vertex short");
    assert_eq!(render_with(nv, ni - 1, nd), 3, "one index short");
    assert_eq!(render_with(nv, ni, nd - 1), 3, "one draw short");
    assert_eq!(render_with(0, 0, 0), 3, "all-zero caps");
    assert_eq!(
        render_with(nv + 8, ni + 8, nd + 8),
        0,
        "over-capacity accepted"
    );

    // Unknown handle: rc 2 regardless of capacity.
    let bogus = airi_render_handle {
        id: 999_999,
        texture_id: 0,
    };
    let mut vertices = vec![airi_render_vertex::default(); nv];
    let mut indices = vec![0u32; ni];
    let mut draws = vec![airi_render_draw::default(); nd];
    let rc = unsafe {
        airi_render_render(
            backend,
            bogus,
            0.0,
            vertices.as_mut_ptr(),
            nv,
            indices.as_mut_ptr(),
            ni,
            draws.as_mut_ptr(),
            nd,
        )
    };
    assert_eq!(rc, 2, "unknown handle");
    assert!(last_error(backend).contains("unknown handle"));

    // NULL backend: rc 1.
    let rc = unsafe {
        airi_render_render(
            NULL_BACKEND,
            handle,
            0.0,
            vertices.as_mut_ptr(),
            nv,
            indices.as_mut_ptr(),
            ni,
            draws.as_mut_ptr(),
            nd,
        )
    };
    assert_eq!(rc, 1, "NULL backend");

    assert_eq!(unsafe { airi_render_dispose(backend, handle) }, 0);
    cleanup(backend, state);
}

#[test]
fn clamp_endpoints_and_just_outside_values() {
    // Boundary inputs at exactly the storage limits: 0.0 and 1.0 pass
    // unaltered; values an epsilon outside clamp to the edge.
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(KIND_SPINE);
    let handle = load_ok(backend, &bundle);

    for v in [0.0f32, 1.0f32] {
        assert_eq!(unsafe { airi_render_set_lip_sync(backend, handle, v) }, 0);
        assert_eq!(
            get_lip_sync(backend, handle),
            (0, v),
            "endpoint {v} unaltered"
        );
        assert_eq!(
            unsafe { airi_render_set_ambient_phase(backend, handle, v) },
            0
        );
        assert_eq!(
            get_ambient(backend, handle),
            (0, v),
            "endpoint {v} unaltered"
        );
    }
    for v in [-f32::EPSILON, 1.0 + f32::EPSILON] {
        let expected = if v < 0.0 { 0.0 } else { 1.0 };
        assert_eq!(unsafe { airi_render_set_lip_sync(backend, handle, v) }, 0);
        assert_eq!(
            get_lip_sync(backend, handle),
            (0, expected),
            "just-outside {v}"
        );
        assert_eq!(
            unsafe { airi_render_set_ambient_phase(backend, handle, v) },
            0
        );
        assert_eq!(
            get_ambient(backend, handle),
            (0, expected),
            "just-outside {v}"
        );
    }
    // Non-finite NaN sanitizes to 0.0.
    assert_eq!(
        unsafe { airi_render_set_lip_sync(backend, handle, f32::NAN) },
        0
    );
    assert_eq!(
        get_lip_sync(backend, handle),
        (0, 0.0),
        "NaN lipSync sanitizes to 0.0"
    );
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(backend, handle, f32::NAN) },
        0
    );
    assert_eq!(
        get_ambient(backend, handle),
        (0, 0.0),
        "NaN ambientPhase sanitizes to 0.0"
    );
    // Untouched entry fields stay at struct defaults after sink traffic.
    assert_eq!(
        get_emotion(backend, handle),
        (0, String::new(), String::new(), 0.0, 0, 0),
        "emotion defaults unaffected by lip/ambient writes"
    );

    assert_eq!(unsafe { airi_render_dispose(backend, handle) }, 0);
    cleanup(backend, state);
}

#[test]
fn spine_render_scale_clamp_boundaries_via_set_options() {
    // `parseSpineOptions` clamps renderScale to [0.1, 4.0] before it is
    // stored in ModelEntry::spine_render_scale: below-range inputs land on
    // the low edge (raster clamps output edge to [64, 2048], so the 0.1
    // scale yields the 64px floor), above-range on the high edge, and
    // exact endpoints pass through.
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_bundle(dir.path());
    let (backend, state) = make_backend(KIND_SPINE);
    let handle = load_ok(backend, &bundle);
    assert_eq!(page_size(backend, handle), (512, 512));

    let set_scale = |json: &str| {
        let opts = cstring(json);
        assert_eq!(
            unsafe { airi_render_set_options(backend, handle, opts.as_ptr()) },
            0,
            "set_options {json}"
        );
        page_size(backend, handle)
    };

    // Exact bounds and just-inside values.
    assert_eq!(
        set_scale(r#"{"renderScale":0.1}"#),
        (64, 64),
        "low endpoint 0.1 -> 64px output floor"
    );
    assert_eq!(
        set_scale(r#"{"renderScale":0.5}"#),
        (256, 256),
        "inside 0.5"
    );

    // Below / above range clamp to the edges.
    assert_eq!(
        set_scale(r#"{"renderScale":0.01}"#),
        (64, 64),
        "below clamps to 0.1"
    );
    assert_eq!(
        set_scale(r#"{"renderScale":0}"#),
        (64, 64),
        "zero clamps to 0.1"
    );
    assert_eq!(
        set_scale(r#"{"renderScale":-1}"#),
        (64, 64),
        "negative clamps to 0.1"
    );
    let hi = set_scale(r#"{"renderScale":4.0}"#);
    assert_eq!(hi, (2048, 2048), "high endpoint 4.0");

    // Shrink first so an ignored above-range request cannot pass by retaining the maximum.
    assert_eq!(
        set_scale(r#"{"renderScale":0.5}"#),
        (256, 256),
        "shrink from 4.0"
    );
    let above = set_scale(r#"{"renderScale":99}"#);
    assert_eq!(above, (2048, 2048), "above-range 99 restores the maximum");
    assert_eq!(above, hi, "above-range clamps to the 4.0 edge");

    assert_eq!(unsafe { airi_render_dispose(backend, handle) }, 0);
    cleanup(backend, state);
}
