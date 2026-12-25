// SPDX-License-Identifier: MIT
//! Direct C-ABI tests for `cpp/render_contract.h` (the frozen contract the
//! Flutter plugin binds against), bypassing the safe Rust wrapper in
//! `src/contract/ffi.rs` so the raw dispatch in `render_contract.cpp` is
//! exercised exactly as a C++/Dart caller would see it.
//!
//! Expected values come from `render_contract.cpp`:
//!   * NULL backend / NULL required args -> 1 (load also sets
//!     "airi_render_load: null argument"); `airi_render_destroy(NULL)` and
//!     `airi_render_last_error(NULL)` (returns "") are safe.
//!   * Unknown kind (> LIVE2D) -> load 2 ("no native backend..."),
//!     is_available 0; Spine-path verbs then miss the model table -> 2
//!     (dispose stays idempotent 0).
//!   * Model lookup keys on `handle.id` only; sink values clamp01 into
//!     [0, 1] (+-inf clamp to the ends; NaN sanitizes to 0.0).
//!   * `airi_render_pages` writes `*out_count = 1` before the cap check
//!     (cap < 1 -> 3); render cap shortfall -> 3 with buffers untouched.
//!   * Known kind wire indices: VRM 0, SPINE 1, MMD 2, LIVE2D 3 (proven by
//!     dispatch behaviour, since the #defines are not symbols).

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::Mutex;

use anima_render::contract::{kind, CueStamp, RenderBackend, TextureRegistry};

// ---------------------------------------------------------------------------
// ABI mirror (must match render_contract.h field-for-field)
// ---------------------------------------------------------------------------

#[repr(C)]
struct airi_render_backend {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Handle {
    id: u64,
    texture_id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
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
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Vertex {
    x: f32,
    y: f32,
    z: f32,
    u: f32,
    v: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Draw {
    page: u32,
    blend: i32,
    alpha: f32,
    vertex_offset: u32,
    vertex_count: u32,
    index_offset: u32,
    index_count: u32,
}

type RegisterTexture = unsafe extern "C" fn(*mut c_void, u32, u32) -> u32;
type ReleaseTexture = unsafe extern "C" fn(*mut c_void, u32);

const NULL_BACKEND: *mut airi_render_backend = std::ptr::null_mut();
const NO_TEXTURE: u32 = u32::MAX;
const SENTINEL_HANDLE: Handle = Handle {
    id: u64::MAX,
    texture_id: u32::MAX,
};

extern "C" {
    fn airi_render_create(
        kind_: i32,
        register_texture: Option<RegisterTexture>,
        release_texture: Option<ReleaseTexture>,
        ctx: *mut c_void,
    ) -> *mut airi_render_backend;
    fn airi_render_destroy(backend: *mut airi_render_backend);
    fn airi_render_load(
        backend: *mut airi_render_backend,
        asset_path: *const c_char,
        out_handle: *mut Handle,
    ) -> i32;
    fn airi_render_load_with_options(
        backend: *mut airi_render_backend,
        asset_path: *const c_char,
        options_json: *const c_char,
        out_handle: *mut Handle,
    ) -> i32;
    fn airi_render_set_options(
        backend: *mut airi_render_backend,
        handle: Handle,
        options_json: *const c_char,
    ) -> i32;
    fn airi_render_is_available(backend: *mut airi_render_backend) -> i32;
    fn airi_render_last_error(backend: *mut airi_render_backend) -> *const c_char;
    fn airi_render_pages(
        backend: *mut airi_render_backend,
        handle: Handle,
        out_pages: *mut Page,
        page_cap: usize,
        out_count: *mut usize,
    ) -> i32;
    fn airi_render_frame_counts(
        backend: *mut airi_render_backend,
        handle: Handle,
        out_vertices: *mut usize,
        out_indices: *mut usize,
        out_draws: *mut usize,
    );
    fn airi_render_render(
        backend: *mut airi_render_backend,
        handle: Handle,
        delta_seconds: f32,
        out_vertices: *mut Vertex,
        vertex_cap: usize,
        out_indices: *mut u32,
        index_cap: usize,
        out_draws: *mut Draw,
        draw_cap: usize,
    ) -> i32;
    fn airi_render_set_lip_sync(
        backend: *mut airi_render_backend,
        handle: Handle,
        weight: f32,
    ) -> i32;
    fn airi_render_set_emotion(
        backend: *mut airi_render_backend,
        handle: Handle,
        tag: *const c_char,
        kind_: *const c_char,
        intensity: f32,
        seq: u64,
        ts_ms: i64,
    ) -> i32;
    fn airi_render_set_ambient_phase(
        backend: *mut airi_render_backend,
        handle: Handle,
        phase: f32,
    ) -> i32;
    fn airi_render_dispose(backend: *mut airi_render_backend, handle: Handle) -> i32;
    fn airi_render_get_lip_sync(
        backend: *mut airi_render_backend,
        handle: Handle,
        out_weight: *mut f32,
    ) -> i32;
    fn airi_render_get_emotion(
        backend: *mut airi_render_backend,
        handle: Handle,
        out_tag: *mut *const c_char,
        out_kind: *mut *const c_char,
        out_intensity: *mut f32,
        out_seq: *mut u64,
        out_ts_ms: *mut i64,
    ) -> i32;
    fn airi_render_get_ambient_phase(
        backend: *mut airi_render_backend,
        handle: Handle,
        out_phase: *mut f32,
    ) -> i32;
}

// ---------------------------------------------------------------------------
// Platform texture registry + backend scaffolding
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RegistryState {
    next_id: u32,
    minted: Vec<(u32, u32, u32)>, // (texture_id, width, height)
    released: Vec<u32>,
}

unsafe extern "C" fn register_cb(ctx: *mut c_void, w: u32, h: u32) -> u32 {
    let state = &*(ctx as *const Mutex<RegistryState>);
    // Nounwind-safe: never panic inside this FFI callback. into_inner
    // recovers the data even if a test failure poisoned the mutex while a
    // guard was held; panicking here would abort during unwind and mask the
    // real assertion failure.
    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
    state.next_id += 1;
    let id = state.next_id;
    state.minted.push((id, w, h));
    id
}

unsafe extern "C" fn release_cb(ctx: *mut c_void, id: u32) {
    let state = &*(ctx as *const Mutex<RegistryState>);
    state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .released
        .push(id);
}

struct TestBackend {
    backend: *mut airi_render_backend,
    ctx: *mut Mutex<RegistryState>,
}

impl TestBackend {
    fn create(kind_: i32) -> Self {
        let ctx = Box::into_raw(Box::new(Mutex::new(RegistryState {
            next_id: 0,
            ..RegistryState::default()
        })));
        let backend = unsafe {
            airi_render_create(
                kind_,
                Some(register_cb),
                Some(release_cb),
                ctx as *mut c_void,
            )
        };
        assert!(!backend.is_null(), "airi_render_create never returns NULL");
        Self { backend, ctx }
    }

    fn null_callbacks(kind_: i32) -> Self {
        let ctx = Box::into_raw(Box::new(Mutex::new(RegistryState::default())));
        let backend = unsafe { airi_render_create(kind_, None, None, ctx as *mut c_void) };
        assert!(!backend.is_null(), "airi_render_create never returns NULL");
        Self { backend, ctx }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, RegistryState> {
        unsafe { &*self.ctx }.lock().unwrap()
    }

    fn last_error(&self) -> String {
        let ptr = unsafe { airi_render_last_error(self.backend) };
        assert!(!ptr.is_null(), "last_error must never return NULL");
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }

    fn load(&self, path: &std::path::Path) -> Result<Handle, i32> {
        let cpath = CString::new(path.to_str().unwrap()).unwrap();
        self.load_raw(cpath.as_ptr(), std::ptr::null())
    }

    fn load_with_options(
        &self,
        path: &std::path::Path,
        options: Option<&str>,
    ) -> Result<Handle, i32> {
        let cpath = CString::new(path.to_str().unwrap()).unwrap();
        let copts = options.map(|o| CString::new(o).unwrap());
        self.load_with_options_raw(
            cpath.as_ptr(),
            copts.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
        )
    }

    fn load_raw(&self, path: *const c_char, options: *const c_char) -> Result<Handle, i32> {
        self.load_with_options_raw(path, options)
    }

    fn load_with_options_raw(
        &self,
        path: *const c_char,
        options: *const c_char,
    ) -> Result<Handle, i32> {
        let mut handle = SENTINEL_HANDLE;
        let rc = unsafe { airi_render_load_with_options(self.backend, path, options, &mut handle) };
        if rc == 0 {
            Ok(handle)
        } else {
            Err(rc)
        }
    }

    /// Load a synthetic spine bundle `path` must point at (see fixture helpers
    /// below); returns the handle or panics with the backend's error.
    fn load_spine(&self, path: &std::path::Path) -> Handle {
        self.load(path)
            .unwrap_or_else(|rc| panic!("spine load rc={rc}: {}", self.last_error()))
    }

    fn counts(&self, handle: Handle) -> (usize, usize, usize) {
        let (mut v, mut i, mut d) = (usize::MAX, usize::MAX, usize::MAX);
        unsafe {
            airi_render_frame_counts(self.backend, handle, &mut v, &mut i, &mut d);
        }
        (v, i, d)
    }

    fn render_ok(&self, handle: Handle, delta: f32) -> (Vec<Vertex>, Vec<u32>, Vec<Draw>) {
        let (nv, ni, nd) = self.counts(handle);
        assert!(nv > 0 && ni > 0 && nd > 0, "expected a non-empty frame");
        let mut verts = vec![Vertex::default(); nv];
        let mut indices = vec![0u32; ni];
        let mut draws = vec![Draw::default(); nd];
        let rc = unsafe {
            airi_render_render(
                self.backend,
                handle,
                delta,
                verts.as_mut_ptr(),
                nv,
                indices.as_mut_ptr(),
                ni,
                draws.as_mut_ptr(),
                nd,
            )
        };
        assert_eq!(rc, 0, "render failed: {}", self.last_error());
        (verts, indices, draws)
    }
}

impl Drop for TestBackend {
    fn drop(&mut self) {
        unsafe {
            airi_render_destroy(self.backend);
            drop(Box::from_raw(self.ctx));
        }
    }
}

// Synthetic spine bundle fixture (same shape as tests/render_contract.rs):
// kind(1) | skel_is_binary(1) | skel_len(4 LE) | skel | atlas_len(4 LE) | atlas.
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

fn encode_bundle_with_skel(skel: &[u8]) -> Vec<u8> {
    let mut out = vec![kind::SPINE as u8, 0u8];
    out.extend_from_slice(&(skel.len() as u32).to_le_bytes());
    out.extend_from_slice(skel);
    out.extend_from_slice(&(ATLAS.len() as u32).to_le_bytes());
    out.extend_from_slice(ATLAS.as_bytes());
    out
}

fn encode_bundle() -> Vec<u8> {
    encode_bundle_with_skel(SKELETON_JSON.as_bytes())
}

fn write_bundle(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("model.bundle");
    std::fs::write(&path, encode_bundle()).expect("write bundle");
    path
}

fn cstr(s: &str) -> CString {
    CString::new(s).unwrap()
}

const BOGUS: Handle = Handle {
    id: 999_999,
    texture_id: 0,
};

// ---------------------------------------------------------------------------
// NULL-backend safety (every entry point, including frame_counts)
// ---------------------------------------------------------------------------

#[test]
fn null_backend_entry_points_fail_with_1_not_crash() {
    let path = cstr("/nonexistent/model.bundle");
    let mut handle = SENTINEL_HANDLE;
    assert_eq!(
        unsafe { airi_render_load(NULL_BACKEND, path.as_ptr(), &mut handle) },
        1
    );
    assert_eq!(
        handle, SENTINEL_HANDLE,
        "failed load must not write out_handle"
    );
    assert_eq!(
        unsafe {
            airi_render_load_with_options(
                NULL_BACKEND,
                path.as_ptr(),
                std::ptr::null(),
                &mut handle,
            )
        },
        1
    );
    assert_eq!(unsafe { airi_render_is_available(NULL_BACKEND) }, 0);
    assert_eq!(unsafe { airi_render_dispose(NULL_BACKEND, BOGUS) }, 1);
    assert_eq!(
        unsafe { airi_render_set_options(NULL_BACKEND, BOGUS, c"{}".as_ptr()) },
        1
    );
    assert_eq!(
        unsafe { airi_render_set_lip_sync(NULL_BACKEND, BOGUS, 0.5) },
        1
    );
    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                NULL_BACKEND,
                BOGUS,
                c"happy".as_ptr(),
                c"emotion".as_ptr(),
                0.5,
                1,
                2,
            )
        },
        1
    );
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(NULL_BACKEND, BOGUS, 0.5) },
        1
    );
    let mut w = 9.0f32;
    assert_eq!(
        unsafe { airi_render_get_lip_sync(NULL_BACKEND, BOGUS, &mut w) },
        1
    );
    assert_eq!(w, 9.0, "NULL-backend getter must not write its out-param");
    let mut p = 9.0f32;
    assert_eq!(
        unsafe { airi_render_get_ambient_phase(NULL_BACKEND, BOGUS, &mut p) },
        1
    );
    assert_eq!(p, 9.0);
    let (mut tag, mut ckind) = (c"s".as_ptr(), c"k".as_ptr());
    let (mut inten, mut seq, mut ts) = (9.0f32, 9u64, 9i64);
    assert_eq!(
        unsafe {
            airi_render_get_emotion(
                NULL_BACKEND,
                BOGUS,
                &mut tag,
                &mut ckind,
                &mut inten,
                &mut seq,
                &mut ts,
            )
        },
        1
    );
    assert_eq!((inten, seq, ts), (9.0, 9, 9));
    // render with NULL backend returns 1 before touching any buffer.
    let mut v = Vertex {
        x: 42.0,
        ..Vertex::default()
    };
    assert_eq!(
        unsafe {
            airi_render_render(
                NULL_BACKEND,
                BOGUS,
                0.0,
                &mut v,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
            )
        },
        1
    );
    assert_eq!(v.x, 42.0);
    // frame_counts with NULL backend zeroes non-null out-params without crashing.
    let (mut nv, mut ni, mut nd) = (99usize, 99usize, 99usize);
    unsafe {
        airi_render_frame_counts(NULL_BACKEND, BOGUS, &mut nv, &mut ni, &mut nd);
        airi_render_frame_counts(
            NULL_BACKEND,
            BOGUS,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
    }
    assert_eq!((nv, ni, nd), (0, 0, 0), "NULL backend zeroes frame counts");
}

#[test]
fn null_backend_last_error_is_empty_string_and_destroy_is_safe() {
    let ptr = unsafe { airi_render_last_error(NULL_BACKEND) };
    assert!(
        !ptr.is_null(),
        "last_error(NULL) returns a literal, not NULL"
    );
    assert_eq!(unsafe { CStr::from_ptr(ptr) }.to_bytes(), b"");
    unsafe { airi_render_destroy(NULL_BACKEND) };
}

#[test]
fn pages_with_null_backend_or_null_out_count_fails_and_preserves_sentinels() {
    let be = TestBackend::create(kind::SPINE);
    let mut count = 777usize;
    assert_eq!(
        unsafe { airi_render_pages(NULL_BACKEND, BOGUS, std::ptr::null_mut(), 1, &mut count) },
        1
    );
    assert_eq!(count, 777, "NULL backend must not write out_count");
    assert_eq!(
        unsafe {
            airi_render_pages(
                be.backend,
                BOGUS,
                std::ptr::null_mut(),
                1,
                std::ptr::null_mut(),
            )
        },
        1,
        "NULL out_count fails before the handle lookup"
    );
}

// ---------------------------------------------------------------------------
// Kind dispatch: wire indices 0..3 and unknown kinds
// ---------------------------------------------------------------------------

#[test]
fn is_available_by_kind_and_null() {
    // VRM 0 / SPINE 1 / MMD 2 are compiled in (return 1 unconditionally).
    for k in [kind::VRM, kind::SPINE, kind::MMD] {
        let be = TestBackend::create(k);
        assert_eq!(
            unsafe { airi_render_is_available(be.backend) },
            1,
            "kind {k}"
        );
        assert_eq!(be.last_error(), "", "fresh backend has no error (kind {k})");
    }
    for k in [99, -1, i32::MAX] {
        let be = TestBackend::create(k);
        assert_eq!(
            unsafe { airi_render_is_available(be.backend) },
            0,
            "unknown kind {k} must be unavailable"
        );
    }
    assert_eq!(unsafe { airi_render_is_available(NULL_BACKEND) }, 0);
}

#[test]
fn unknown_kind_load_fails_2_and_verbs_miss_the_model_table() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_bundle(dir.path());
    let be = TestBackend::create(99);
    let mut handle = SENTINEL_HANDLE;
    let cpath = CString::new(bundle.to_str().unwrap()).unwrap();
    let rc = unsafe { airi_render_load(be.backend, cpath.as_ptr(), &mut handle) };
    assert_eq!(rc, 2);
    assert!(
        be.last_error().contains("no native backend"),
        "unexpected error: {}",
        be.last_error()
    );
    assert_eq!(handle, SENTINEL_HANDLE, "failed load writes no handle");
    assert!(be.state().minted.is_empty(), "unknown kind mints nothing");

    // Spine-path verbs on a kind-unknown backend fall through to the (empty)
    // model table: rc 2, except idempotent dispose (0) and set_options (2,
    // rejected by the kind != SPINE guard before lookup).
    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, BOGUS, 0.5) },
        2
    );
    assert!(be.last_error().contains("set_lip_sync: unknown handle"));
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(be.backend, BOGUS, 0.5) },
        2
    );
    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                be.backend,
                BOGUS,
                c"happy".as_ptr(),
                c"emotion".as_ptr(),
                0.5,
                1,
                0,
            )
        },
        2
    );
    assert_eq!(
        unsafe { airi_render_set_options(be.backend, BOGUS, c"{}".as_ptr()) },
        2
    );
    assert_eq!(
        unsafe { airi_render_dispose(be.backend, BOGUS) },
        0,
        "dispose is idempotent"
    );
    let w = 3.0f32;
    let mut w = w;
    assert_eq!(
        unsafe { airi_render_get_lip_sync(be.backend, BOGUS, &mut w) },
        2
    );
    assert_eq!(w, 3.0, "failed getter writes nothing");
    assert_eq!(
        be.counts(BOGUS),
        (0, 0, 0),
        "unknown handle zeroes frame counts"
    );
}

#[test]
fn live2d_kind_without_core_fails_loudly_and_never_fabricates() {
    let be = TestBackend::create(kind::LIVE2D);
    let available = unsafe { airi_render_is_available(be.backend) };
    assert!(
        available == 0 || available == 1,
        "is_available must be a boolean, got {available}"
    );
    if available == 1 {
        // A user-fetched Cubism Core resolved on this machine; the no-core
        // contract (rc 1 + "Cubism Core not present") does not apply.
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_bundle(dir.path());
    let err = match be.load(&bundle) {
        Ok(h) => panic!("Live2D without Core must not load, got handle {h:?}"),
        Err(rc) => {
            assert_ne!(rc, 0);
            be.last_error()
        }
    };
    assert!(err.contains("Cubism Core not present"), "unexpected: {err}");
    assert!(
        be.state().minted.is_empty(),
        "no texture minted without a Core"
    );

    // Every model-touching verb fails loudly (rc 1); dispose stays a no-op 0
    // and frame counts zero out.
    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, BOGUS, 0.5) },
        1
    );
    assert!(be.last_error().contains("Cubism Core not present"));
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(be.backend, BOGUS, 0.5) },
        1
    );
    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                be.backend,
                BOGUS,
                c"happy".as_ptr(),
                c"emotion".as_ptr(),
                0.5,
                1,
                0,
            )
        },
        1
    );
    assert_eq!(unsafe { airi_render_dispose(be.backend, BOGUS) }, 0);
    assert_eq!(be.counts(BOGUS), (0, 0, 0));
}

// ---------------------------------------------------------------------------
// Load argument validation + failure hygiene (Spine)
// ---------------------------------------------------------------------------

#[test]
fn load_with_null_arguments_fails_1_sets_error_and_preserves_out_handle() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_bundle(dir.path());
    let be = TestBackend::create(kind::SPINE);
    let cpath = CString::new(bundle.to_str().unwrap()).unwrap();

    // NULL asset_path.
    let mut handle = SENTINEL_HANDLE;
    let rc = unsafe {
        airi_render_load_with_options(be.backend, std::ptr::null(), std::ptr::null(), &mut handle)
    };
    assert_eq!(rc, 1);
    assert!(
        be.last_error().contains("null argument"),
        "{}",
        be.last_error()
    );
    assert_eq!(handle, SENTINEL_HANDLE);

    // NULL out_handle (valid path).
    let rc = unsafe {
        airi_render_load_with_options(
            be.backend,
            cpath.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, 1);
    assert!(be.last_error().contains("null argument"));
    assert!(be.state().minted.is_empty(), "rejected loads mint nothing");
    assert_eq!(be.state().released.len(), 0);
}

#[test]
fn spine_load_failures_report_errors_mint_nothing_and_leave_backend_usable() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);

    // Nonexistent bundle.
    let missing = dir.path().join("missing.bundle");
    assert_eq!(be.load(&missing), Err(1));
    assert!(
        be.last_error().contains("cannot read bundle"),
        "{}",
        be.last_error()
    );

    // Bad bundle kind byte (not SPINE, not a ZIP).
    let bad_kind = dir.path().join("bad-kind.bundle");
    let mut bytes = encode_bundle();
    bytes[0] = 9;
    std::fs::write(&bad_kind, &bytes).unwrap();
    assert_eq!(be.load(&bad_kind), Err(1));
    assert!(
        be.last_error().contains("bad bundle kind"),
        "{}",
        be.last_error()
    );

    // Truncated: kind byte present, length prefixes missing.
    let truncated = dir.path().join("truncated.bundle");
    std::fs::write(&truncated, &encode_bundle()[..5]).unwrap();
    assert_eq!(be.load(&truncated), Err(1));
    assert!(be.last_error().contains("truncated"), "{}", be.last_error());

    // Garbage / malformed / empty skeleton JSON must fail cleanly (rc=1) with
    // a descriptive last_error instead of aborting inside spine-cpp.
    for (idx, bad_skel) in [
        &b"not json at all"[..],
        &b"{bad"[..],
        &b""[..],
        &b"   "[..],
        &b"{}"[..],
        &b"[]"[..],
        &b"{\"bones\": [{\"name\":\"root\"}]} trailing"[..],
    ]
    .into_iter()
    .enumerate()
    {
        let p = dir.path().join(format!("garbage-skel-{idx}.bundle"));
        std::fs::write(&p, encode_bundle_with_skel(bad_skel)).unwrap();
        assert_eq!(
            be.load(&p),
            Err(1),
            "garbage skeleton case {idx} must return rc=1"
        );
        assert!(
            !be.last_error().is_empty(),
            "garbage skeleton case {idx} must set last_error"
        );
    }
    assert!(
        be.state().minted.is_empty(),
        "failed loads mint no textures"
    );
    assert!(be.state().released.is_empty());

    // The backend stays usable and a successful load clears the error.
    let good = write_bundle(dir.path());
    let handle = be.load_spine(&good);
    assert_eq!(be.last_error(), "", "successful load clears last_error");
    assert_eq!(unsafe { airi_render_dispose(be.backend, handle) }, 0);
    assert_eq!(be.state().minted.len(), 1);
    assert_eq!(be.state().released, vec![handle.texture_id]);
}

#[test]
fn successful_spine_load_mints_one_texture_at_default_page_size() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_bundle(dir.path());
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&bundle);
    assert_ne!(handle.id, 0);
    assert_ne!(handle.texture_id, NO_TEXTURE);
    let state = be.state();
    assert_eq!(
        state.minted.len(),
        1,
        "exactly one composited page is minted"
    );
    assert_eq!(
        state.minted[0].0, handle.texture_id,
        "handle carries the minted id"
    );
    assert_eq!(
        (state.minted[0].1, state.minted[0].2),
        (512, 512),
        "default renderScale 1.0 mints a 512x512 page"
    );
}

// ---------------------------------------------------------------------------
// Pages / frame counts / render (Spine happy path + caps)
// ---------------------------------------------------------------------------

#[test]
fn pages_reports_the_composited_rgba8_page_with_real_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));

    let mut pages = [Page {
        name: std::ptr::null(),
        width: 0,
        height: 0,
        format: -1,
        premultiplied_alpha: -1,
        pixels: std::ptr::null(),
        pixels_len: 0,
    }; 1];
    let mut count = 999usize;
    let rc = unsafe { airi_render_pages(be.backend, handle, pages.as_mut_ptr(), 1, &mut count) };
    assert_eq!(rc, 0, "{}", be.last_error());
    assert_eq!(count, 1);
    let page = &pages[0];
    assert!(!page.name.is_null());
    assert_eq!(
        unsafe { CStr::from_ptr(page.name) }.to_bytes(),
        b"synthetic.png",
        "page name is the first atlas page"
    );
    assert_eq!((page.width, page.height), (512, 512));
    assert_eq!(page.format, 0, "AIRI_RENDER_TEX_RGBA8");
    assert_eq!(page.premultiplied_alpha, 1);
    assert!(!page.pixels.is_null(), "rasterizer produced pixels");
    assert_eq!(
        page.pixels_len,
        512 * 512 * 4,
        "pixels_len == width*height*4 for RGBA8"
    );
}

#[test]
fn pages_cap_zero_returns_3_but_still_reports_count_and_leaves_buffer() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));

    let sentinel_name = b"sentinel\0";
    let mut pages = [Page {
        name: sentinel_name.as_ptr().cast(),
        width: 777,
        height: 888,
        format: -5,
        premultiplied_alpha: -6,
        pixels: std::ptr::null(),
        pixels_len: 12345,
    }; 1];
    let mut count = 0usize;
    let rc = unsafe { airi_render_pages(be.backend, handle, pages.as_mut_ptr(), 0, &mut count) };
    assert_eq!(rc, 3, "page_cap < 1 after the count is reported");
    assert_eq!(count, 1, "out_count is written before the cap check");
    assert_eq!(pages[0].width, 777, "cap-0 call must not write the page");
    assert_eq!(pages[0].pixels_len, 12345);
}

#[test]
fn pages_unknown_handle_fails_2_and_disposed_handle_fails_too() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));

    let mut pages = [Page {
        name: std::ptr::null(),
        width: 0,
        height: 0,
        format: 0,
        premultiplied_alpha: 0,
        pixels: std::ptr::null(),
        pixels_len: 0,
    }; 1];
    let mut count = 555usize;
    assert_eq!(
        unsafe { airi_render_pages(be.backend, BOGUS, pages.as_mut_ptr(), 1, &mut count) },
        2
    );
    assert!(
        be.last_error().contains("pages: unknown handle"),
        "{}",
        be.last_error()
    );
    assert_eq!(count, 555, "unknown handle writes no count");

    assert_eq!(unsafe { airi_render_dispose(be.backend, handle) }, 0);
    assert_eq!(
        unsafe { airi_render_pages(be.backend, handle, pages.as_mut_ptr(), 1, &mut count) },
        2,
        "disposed handle is forgotten"
    );
}

#[test]
fn frame_counts_zero_unknown_handles_and_tolerate_null_out_params() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));

    assert_eq!(be.counts(BOGUS), (0, 0, 0));

    // NULL out-params are skipped individually (no crash, others written).
    let mut draws = 999usize;
    unsafe {
        airi_render_frame_counts(
            be.backend,
            handle,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut draws,
        );
        airi_render_frame_counts(
            be.backend,
            BOGUS,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
    }
    assert!(draws > 0, "draw count written while neighbours are NULL");
    let (nv, ni, nd) = be.counts(handle);
    assert_eq!(draws, nd);
    assert!(nv > 0 && ni > 0 && nd > 0);
    // Draw ranges must tile the buffers exactly.
    let (_, _, draws_vec) = be.render_ok(handle, 0.0);
    let tiled_v: u32 = draws_vec.iter().map(|d| d.vertex_count).sum();
    let tiled_i: u32 = draws_vec.iter().map(|d| d.index_count).sum();
    assert_eq!(tiled_v as usize, nv);
    assert_eq!(tiled_i as usize, ni);
}

#[test]
fn render_produces_finite_geometry_with_consistent_draw_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));
    let (verts, indices, draws) = be.render_ok(handle, 1.0 / 60.0);

    for v in &verts {
        assert!(
            v.x.is_finite() && v.y.is_finite() && v.u.is_finite() && v.v.is_finite(),
            "vertex {v:?}"
        );
        assert_eq!(v.z, 0.0, "flat 2D scenes carry z = 0");
    }
    assert!(
        indices.iter().all(|&i| (i as usize) < verts.len()),
        "every index addresses a vertex"
    );
    assert_eq!(draws.len(), 2, "body + mouth slots");
    for d in &draws {
        assert_eq!(d.page, 0, "single composited output page");
        assert!(
            (0..=3).contains(&d.blend),
            "blend mode in AIRI_RENDER_BLEND_* range"
        );
        assert!(
            (0.0..=1.0).contains(&d.alpha),
            "alpha in [0,1], got {}",
            d.alpha
        );
        assert!(
            (d.vertex_offset as usize) + (d.vertex_count as usize) <= verts.len(),
            "draw vertex range inside the vertex buffer"
        );
        assert!(
            (d.index_offset as usize) + (d.index_count as usize) <= indices.len(),
            "draw index range inside the index buffer"
        );
    }
}

#[test]
fn render_with_short_buffers_returns_3_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));
    let (nv, ni, nd) = be.counts(handle);

    let sentinel_v = Vertex {
        x: 111.0,
        y: 222.0,
        z: 333.0,
        u: 444.0,
        v: 555.0,
    };
    let sentinel_d = Draw {
        page: 9,
        blend: 9,
        alpha: 9.0,
        vertex_offset: 9,
        vertex_count: 9,
        index_offset: 9,
        index_count: 9,
    };
    // Each dimension short by one (and all-zero caps) must fail with 3.
    for (vc, ic, dc) in [
        (nv - 1, ni, nd),
        (nv, ni - 1, nd),
        (nv, ni, nd - 1),
        (0, 0, 0),
    ] {
        let mut verts = vec![sentinel_v; nv];
        let mut indices = vec![777u32; ni];
        let mut draws = vec![sentinel_d; nd];
        let rc = unsafe {
            airi_render_render(
                be.backend,
                handle,
                1.0 / 60.0,
                verts.as_mut_ptr(),
                vc,
                indices.as_mut_ptr(),
                ic,
                draws.as_mut_ptr(),
                dc,
            )
        };
        assert_eq!(rc, 3, "caps ({vc},{ic},{dc}) vs counts ({nv},{ni},{nd})");
        assert_eq!(
            verts[0], sentinel_v,
            "short-buffer render writes no vertices"
        );
        assert_eq!(indices[0], 777, "short-buffer render writes no indices");
        assert_eq!(draws[0], sentinel_d, "short-buffer render writes no draws");
    }
}

#[test]
fn render_unknown_and_disposed_handles_fail_2() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));
    let (mut v, mut i, mut d) = (0usize, 0usize, 0usize);
    let render = |be: &TestBackend, h: Handle| unsafe {
        airi_render_render(
            be.backend,
            h,
            0.0,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            0,
        )
    };
    assert_eq!(render(&be, BOGUS), 2);
    assert!(
        be.last_error().contains("render: unknown handle"),
        "{}",
        be.last_error()
    );
    assert_eq!(unsafe { airi_render_dispose(be.backend, handle) }, 0);
    assert_eq!(render(&be, handle), 2, "disposed handle cannot render");
    let _ = (&mut v, &mut i, &mut d);
}

// ---------------------------------------------------------------------------
// Sinks: set/get round-trips, clamping, isolation, NULL tolerance
// ---------------------------------------------------------------------------

#[test]
fn fresh_handle_sink_readbacks_are_zeroed_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));

    let mut w = -1.0f32;
    assert_eq!(
        unsafe { airi_render_get_lip_sync(be.backend, handle, &mut w) },
        0
    );
    assert_eq!(w, 0.0);
    let mut phase = -1.0f32;
    assert_eq!(
        unsafe { airi_render_get_ambient_phase(be.backend, handle, &mut phase) },
        0
    );
    assert_eq!(phase, 0.0);

    let (mut tag, mut ckind): (*const c_char, *const c_char) = (std::ptr::null(), std::ptr::null());
    let (mut inten, mut seq, mut ts) = (-1.0f32, 42u64, -42i64);
    assert_eq!(
        unsafe {
            airi_render_get_emotion(
                be.backend, handle, &mut tag, &mut ckind, &mut inten, &mut seq, &mut ts,
            )
        },
        0
    );
    assert!(
        !tag.is_null() && !ckind.is_null(),
        "defaults are empty strings, not NULL"
    );
    assert_eq!(unsafe { CStr::from_ptr(tag) }.to_bytes(), b"");
    assert_eq!(unsafe { CStr::from_ptr(ckind) }.to_bytes(), b"");
    assert_eq!((inten, seq, ts), (0.0, 0, 0));
}

#[test]
fn sinks_round_trip_and_clamp_into_unit_interval() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));

    let lip = |be: &TestBackend, h: Handle| -> f32 {
        let mut w = f32::NAN;
        assert_eq!(
            unsafe { airi_render_get_lip_sync(be.backend, h, &mut w) },
            0
        );
        w
    };
    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, handle, 0.25) },
        0
    );
    assert_eq!(lip(&be, handle), 0.25);
    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, handle, 1.7) },
        0
    );
    assert_eq!(lip(&be, handle), 1.0, "above-range weight clamps to 1");
    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, handle, -0.3) },
        0
    );
    assert_eq!(lip(&be, handle), 0.0, "below-range weight clamps to 0");
    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, handle, f32::INFINITY) },
        0
    );
    assert_eq!(lip(&be, handle), 1.0);
    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, handle, f32::NEG_INFINITY) },
        0
    );
    assert_eq!(lip(&be, handle), 0.0);

    let phase = |be: &TestBackend, h: Handle| -> f32 {
        let mut p = f32::NAN;
        assert_eq!(
            unsafe { airi_render_get_ambient_phase(be.backend, h, &mut p) },
            0
        );
        p
    };
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(be.backend, handle, 0.75) },
        0
    );
    assert_eq!(phase(&be, handle), 0.75);
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(be.backend, handle, 2.0) },
        0
    );
    assert_eq!(phase(&be, handle), 1.0);
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(be.backend, handle, -2.0) },
        0
    );
    assert_eq!(phase(&be, handle), 0.0);
}

#[test]
fn sinks_clamp01_sanitizes_nan_to_zero() {
    // clamp01 sanitizes NaN to 0.0 (matching the Rust-side clamp contract)
    // across lip-sync, ambient phase, and emotion intensity.
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));

    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, handle, 0.5) },
        0
    );
    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, handle, f32::NAN) },
        0
    );
    let mut w = -1.0f32;
    assert_eq!(
        unsafe { airi_render_get_lip_sync(be.backend, handle, &mut w) },
        0
    );
    assert_eq!(w, 0.0, "NaN lip-sync weight must sanitize to 0.0");

    assert_eq!(
        unsafe { airi_render_set_ambient_phase(be.backend, handle, 0.5) },
        0
    );
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(be.backend, handle, f32::NAN) },
        0
    );
    let mut p = -1.0f32;
    assert_eq!(
        unsafe { airi_render_get_ambient_phase(be.backend, handle, &mut p) },
        0
    );
    assert_eq!(p, 0.0, "NaN ambient phase must sanitize to 0.0");

    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                be.backend,
                handle,
                c"happy".as_ptr(),
                c"emotion".as_ptr(),
                f32::NAN,
                9,
                10,
            )
        },
        0
    );
    let mut inten = -1.0f32;
    assert_eq!(
        unsafe {
            airi_render_get_emotion(
                be.backend,
                handle,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut inten,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    assert_eq!(inten, 0.0, "NaN emotion intensity must sanitize to 0.0");
}

#[test]
fn emotion_round_trips_and_clamps_and_null_strings_become_empty() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));

    let get = |be: &TestBackend, h: Handle| -> (String, String, f32, u64, i64) {
        let (mut tag, mut ckind): (*const c_char, *const c_char) =
            (std::ptr::null(), std::ptr::null());
        let (mut inten, mut seq, mut ts) = (f32::NAN, 0u64, 0i64);
        assert_eq!(
            unsafe {
                airi_render_get_emotion(
                    be.backend, h, &mut tag, &mut ckind, &mut inten, &mut seq, &mut ts,
                )
            },
            0
        );
        (
            unsafe { CStr::from_ptr(tag) }
                .to_string_lossy()
                .into_owned(),
            unsafe { CStr::from_ptr(ckind) }
                .to_string_lossy()
                .into_owned(),
            inten,
            seq,
            ts,
        )
    };

    let tag = cstr("happy");
    let ckind = cstr("emotion");
    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                be.backend,
                handle,
                tag.as_ptr(),
                ckind.as_ptr(),
                0.8,
                1234,
                1_700_000_000_000,
            )
        },
        0
    );
    assert_eq!(
        get(&be, handle),
        (
            "happy".into(),
            "emotion".into(),
            0.8,
            1234,
            1_700_000_000_000
        )
    );

    // Over-range intensity clamps; a second cue fully replaces the first.
    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                be.backend,
                handle,
                tag.as_ptr(),
                ckind.as_ptr(),
                5.0,
                1235,
                -7,
            )
        },
        0
    );
    assert_eq!(
        get(&be, handle),
        ("happy".into(), "emotion".into(), 1.0, 1235, -7),
        "intensity clamps to 1, seq/ts overwrite verbatim"
    );

    // NULL tag and kind map to empty strings without aborting in spine-cpp.
    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                be.backend,
                handle,
                std::ptr::null(),
                std::ptr::null(),
                0.0,
                0,
                0,
            )
        },
        0
    );
    assert_eq!(get(&be, handle), (String::new(), String::new(), 0.0, 0, 0));

    // Explicit empty tag and kind also succeed cleanly without aborting.
    let empty = cstr("");
    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                be.backend,
                handle,
                empty.as_ptr(),
                empty.as_ptr(),
                0.25,
                1236,
                42,
            )
        },
        0
    );
    assert_eq!(
        get(&be, handle),
        (String::new(), String::new(), 0.25, 1236, 42)
    );
}

#[test]
fn sink_getters_tolerate_null_out_params_on_valid_handle() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));
    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, handle, 0.5) },
        0
    );
    assert_eq!(
        unsafe { airi_render_get_lip_sync(be.backend, handle, std::ptr::null_mut()) },
        0
    );
    assert_eq!(
        unsafe { airi_render_get_ambient_phase(be.backend, handle, std::ptr::null_mut()) },
        0
    );
    assert_eq!(
        unsafe {
            airi_render_get_emotion(
                be.backend,
                handle,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0,
        "all-NULL emotion readback still succeeds on a live handle"
    );
}

#[test]
fn sink_verbs_on_unknown_handle_fail_2_and_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let _handle = be.load_spine(&write_bundle(dir.path())); // live model exists, wrong id below

    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, BOGUS, 0.5) },
        2
    );
    assert!(be.last_error().contains("set_lip_sync: unknown handle"));
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(be.backend, BOGUS, 0.5) },
        2
    );
    assert!(be
        .last_error()
        .contains("set_ambient_phase: unknown handle"));
    assert_eq!(
        unsafe {
            airi_render_set_emotion(
                be.backend,
                BOGUS,
                c"happy".as_ptr(),
                c"emotion".as_ptr(),
                0.5,
                1,
                1,
            )
        },
        2
    );
    assert!(be.last_error().contains("set_emotion: unknown handle"));

    let mut w = 7.0f32;
    assert_eq!(
        unsafe { airi_render_get_lip_sync(be.backend, BOGUS, &mut w) },
        2
    );
    assert_eq!(w, 7.0, "failed getter must not clobber the out-param");
    let mut p = 7.0f32;
    assert_eq!(
        unsafe { airi_render_get_ambient_phase(be.backend, BOGUS, &mut p) },
        2
    );
    assert_eq!(p, 7.0);
    let (mut tag, mut ckind): (*const c_char, *const c_char) = (c"s".as_ptr(), c"k".as_ptr());
    let (mut inten, mut seq, mut ts) = (7.0f32, 7u64, 7i64);
    assert_eq!(
        unsafe {
            airi_render_get_emotion(
                be.backend, BOGUS, &mut tag, &mut ckind, &mut inten, &mut seq, &mut ts,
            )
        },
        2
    );
    assert_eq!((inten, seq, ts), (7.0, 7, 7));
    assert_eq!(unsafe { CStr::from_ptr(tag) }.to_bytes(), b"s");
}

#[test]
fn sinks_are_isolated_per_handle() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let path = write_bundle(dir.path());
    let h1 = be.load_spine(&path);
    let h2 = be.load_spine(&path);
    assert_ne!(h1.id, h2.id);

    assert_eq!(unsafe { airi_render_set_lip_sync(be.backend, h1, 0.9) }, 0);
    assert_eq!(
        unsafe { airi_render_set_ambient_phase(be.backend, h1, 0.4) },
        0
    );
    let mut w1 = 0.0f32;
    let mut w2 = -1.0f32;
    assert_eq!(
        unsafe { airi_render_get_lip_sync(be.backend, h1, &mut w1) },
        0
    );
    assert_eq!(
        unsafe { airi_render_get_lip_sync(be.backend, h2, &mut w2) },
        0
    );
    assert_eq!((w1, w2), (0.9, 0.0), "lip sync on h1 must not leak into h2");
    let mut p2 = -1.0f32;
    assert_eq!(
        unsafe { airi_render_get_ambient_phase(be.backend, h2, &mut p2) },
        0
    );
    assert_eq!(p2, 0.0);
}

#[test]
fn handle_lookup_keys_on_id_the_texture_id_field_is_ignored() {
    // The C++ table is keyed by handle.id alone: a handle carrying the right
    // id but a forged texture_id still resolves, and dispose releases the
    // *stored* texture id, not the caller-supplied one.
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));
    let forged = Handle {
        id: handle.id,
        texture_id: 424242,
    };
    assert_eq!(
        unsafe { airi_render_set_lip_sync(be.backend, forged, 0.3) },
        0
    );
    let mut w = 0.0f32;
    assert_eq!(
        unsafe { airi_render_get_lip_sync(be.backend, handle, &mut w) },
        0
    );
    assert_eq!(w, 0.3);
    assert_eq!(unsafe { airi_render_dispose(be.backend, forged) }, 0);
    assert_eq!(
        be.state().released,
        vec![handle.texture_id],
        "dispose releases the stored id, ignoring the forged texture_id"
    );
}

// ---------------------------------------------------------------------------
// Options: load_with_options clamps, set_options partial updates
// ---------------------------------------------------------------------------

fn page_size(be: &TestBackend, handle: Handle) -> (u32, u32, usize) {
    let mut pages = [Page {
        name: std::ptr::null(),
        width: 0,
        height: 0,
        format: 0,
        premultiplied_alpha: 0,
        pixels: std::ptr::null(),
        pixels_len: 0,
    }; 1];
    let mut count = 0usize;
    let rc = unsafe { airi_render_pages(be.backend, handle, pages.as_mut_ptr(), 1, &mut count) };
    assert_eq!(rc, 0, "{}", be.last_error());
    (pages[0].width, pages[0].height, pages[0].pixels_len)
}

#[test]
fn load_with_options_render_scale_clamps_to_rasterizer_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_bundle(dir.path());
    // (options, expected minted edge) — clampRange [0.1, 4] on 512 base.
    let cases: [(Option<&str>, u32); 5] = [
        (None, 512),
        (Some(""), 512),
        (Some("{broken"), 512), // malformed JSON: keys absent, defaults kept
        (Some(r#"{"renderScale":100.0}"#), 2048), // clamped to 4.0
        // 0.01 clamps to 0.1 (51.2px) but the rasterizer floors the output
        // edge at 64px, so the minted page is 64x64 (same floor W165/W166 pin).
        (Some(r#"{"renderScale":0.01}"#), 64),
    ];
    for (options, edge) in cases {
        let be = TestBackend::create(kind::SPINE);
        let handle = be
            .load_with_options(&bundle, options)
            .unwrap_or_else(|rc| panic!("load {options:?} rc={rc}: {}", be.last_error()));
        let state = be.state();
        assert_eq!(
            (state.minted[0].1, state.minted[0].2),
            (edge, edge),
            "options {options:?} minted size"
        );
        drop(state);
        assert_eq!(
            page_size(&be, handle),
            (edge, edge, edge as usize * edge as usize * 4)
        );
        assert_eq!(unsafe { airi_render_dispose(be.backend, handle) }, 0);
    }
}

#[test]
fn set_options_applies_only_present_keys_and_validates_handle() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));
    assert_eq!(page_size(&be, handle).0, 512);

    // Unknown handle -> 2 with error, page untouched.
    assert_eq!(
        unsafe { airi_render_set_options(be.backend, BOGUS, c"{}".as_ptr()) },
        2
    );
    assert!(
        be.last_error().contains("set_options: unknown handle"),
        "{}",
        be.last_error()
    );

    // NULL options: no key present, success no-op.
    assert_eq!(
        unsafe { airi_render_set_options(be.backend, handle, std::ptr::null()) },
        0
    );
    assert_eq!(page_size(&be, handle).0, 512);

    // renderScale present -> rasterizer resized.
    let opts = cstr(r#"{"renderScale":0.5}"#);
    assert_eq!(
        unsafe { airi_render_set_options(be.backend, handle, opts.as_ptr()) },
        0
    );
    assert_eq!(page_size(&be, handle), (256, 256, 256 * 256 * 4));

    // Only another key present: the earlier scale survives (partial update).
    let opts = cstr(r#"{"animationSpeed":2.0}"#);
    assert_eq!(
        unsafe { airi_render_set_options(be.backend, handle, opts.as_ptr()) },
        0
    );
    assert_eq!(
        page_size(&be, handle).0,
        256,
        "absent renderScale must be preserved"
    );

    // RenderScale clamps like the load path.
    let opts = cstr(r#"{"renderScale":16.0}"#);
    assert_eq!(
        unsafe { airi_render_set_options(be.backend, handle, opts.as_ptr()) },
        0
    );
    assert_eq!(
        page_size(&be, handle).0,
        2048,
        "renderScale 16 clamps to 4.0"
    );
}

// ---------------------------------------------------------------------------
// Dispose / destroy lifecycle
// ---------------------------------------------------------------------------

#[test]
fn dispose_releases_exactly_once_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));

    assert_eq!(unsafe { airi_render_dispose(be.backend, handle) }, 0);
    assert_eq!(be.state().released, vec![handle.texture_id]);
    assert_eq!(
        unsafe { airi_render_dispose(be.backend, handle) },
        0,
        "second dispose"
    );
    assert_eq!(
        be.state().released,
        vec![handle.texture_id],
        "idempotent dispose must not double-release"
    );
    // Disposing a never-seen handle is also a silent 0.
    assert_eq!(unsafe { airi_render_dispose(be.backend, BOGUS) }, 0);
    assert_eq!(be.state().released.len(), 1);
}

#[test]
fn disposing_one_handle_leaves_the_other_fully_usable() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::create(kind::SPINE);
    let path = write_bundle(dir.path());
    let h1 = be.load_spine(&path);
    let h2 = be.load_spine(&path);
    assert_eq!(be.state().minted.len(), 2);
    assert_ne!(h1.texture_id, h2.texture_id);

    assert_eq!(unsafe { airi_render_dispose(be.backend, h1) }, 0);
    assert_eq!(be.state().released, vec![h1.texture_id]);
    assert_eq!(
        page_size(&be, h2).0,
        512,
        "surviving handle still reports pages"
    );
    let (verts, _, _) = be.render_ok(h2, 0.0);
    assert!(!verts.is_empty(), "surviving handle still renders");
    assert_eq!(unsafe { airi_render_dispose(be.backend, h2) }, 0);
    assert_eq!(be.state().released, vec![h1.texture_id, h2.texture_id]);
}

#[test]
fn destroy_releases_every_live_texture_exactly_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_bundle(dir.path());
    let be = TestBackend::create(kind::SPINE);
    let h1 = be.load_spine(&path);
    let h2 = be.load_spine(&path);
    // Dispose h1 first: destroy must release only h2's texture.
    assert_eq!(unsafe { airi_render_dispose(be.backend, h1) }, 0);
    assert_eq!(be.state().released, vec![h1.texture_id]);

    let (backend, ctx) = (be.backend, be.ctx);
    std::mem::forget(be);
    unsafe {
        airi_render_destroy(backend);
        let state = &*ctx;
        let released = state.lock().unwrap().released.clone();
        assert_eq!(
            released,
            vec![h1.texture_id, h2.texture_id],
            "destroy releases the survivor once"
        );
        drop(Box::from_raw(ctx));
    }
}

#[test]
fn null_texture_callbacks_yield_texture_id_zero_and_dispose_safely() {
    let dir = tempfile::tempdir().unwrap();
    let be = TestBackend::null_callbacks(kind::SPINE);
    let handle = be.load_spine(&write_bundle(dir.path()));
    assert_eq!(
        handle.texture_id, 0,
        "no register callback -> tid 0, not fabricated"
    );
    assert_eq!(
        page_size(&be, handle).0,
        512,
        "pages still produced without a registry"
    );
    assert_eq!(unsafe { airi_render_dispose(be.backend, handle) }, 0);
    assert_eq!(unsafe { airi_render_dispose(be.backend, handle) }, 0);
}

#[test]
fn register_callback_returning_no_texture_is_carried_verbatim() {
    // A platform registry that mints AIRI_RENDER_NO_TEXTURE (u32::MAX) gets
    // that sentinel back in the handle, and dispose hands it to release.
    unsafe extern "C" fn register_none(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
        NO_TEXTURE
    }
    let dir = tempfile::tempdir().unwrap();
    let ctx = Box::into_raw(Box::new(Mutex::new(RegistryState::default())));
    let backend = unsafe {
        airi_render_create(
            kind::SPINE,
            Some(register_none),
            Some(release_cb),
            ctx as *mut c_void,
        )
    };
    assert!(!backend.is_null());
    let be = TestBackend { backend, ctx };
    let handle = be.load_spine(&write_bundle(dir.path()));
    assert_eq!(handle.texture_id, NO_TEXTURE);
    assert_eq!(unsafe { airi_render_dispose(be.backend, handle) }, 0);
    assert_eq!(
        be.state().released,
        vec![NO_TEXTURE],
        "spine dispose releases stored ids unconditionally"
    );
}
// ---------------------------------------------------------------------------
// Public Rust wrapper (`RenderBackend` in src/contract/ffi.rs) over the same
// frozen ABI. The wrapper always passes a non-null backend and non-null
// out-params and collapses the C++ rc to "{what} failed: {lastError}"
// (ffi.rs `check`), so exact rc values (1 NULL / 2 unknown handle, per
// render_contract.cpp) are asserted at the raw layer above and the exact
// propagated messages are asserted here.
// ---------------------------------------------------------------------------

fn make_wrapper(kind_: i32) -> (RenderBackend, *mut Mutex<RegistryState>) {
    let state = Box::into_raw(Box::new(Mutex::new(RegistryState::default())));
    let registry = TextureRegistry::new(register_cb, release_cb, state as *mut c_void);
    (RenderBackend::create(kind_, registry), state)
}

fn reclaim_wrapper_state(state: *mut Mutex<RegistryState>) {
    unsafe { drop(Box::from_raw(state)) };
}

const WRAPPER_BOGUS: anima_render::contract::airi_render_handle =
    anima_render::contract::airi_render_handle {
        id: 999_999,
        texture_id: 0,
    };

#[test]
fn public_wrapper_is_available_reports_compiled_kinds_and_rejects_unknown() {
    for k in [kind::VRM, kind::SPINE, kind::MMD] {
        let (backend, state) = make_wrapper(k);
        assert!(
            backend.is_available(),
            "kind {k} has a compiled-in renderer"
        );
        drop(backend);
        reclaim_wrapper_state(state);
    }
    for k in [99, -1] {
        let (backend, state) = make_wrapper(k);
        assert!(
            !backend.is_available(),
            "unknown kind {k} must be unavailable"
        );
        drop(backend);
        reclaim_wrapper_state(state);
    }
}

#[test]
fn public_wrapper_getters_on_unknown_handle_fail_with_exact_contract_messages() {
    let (mut backend, state) = make_wrapper(kind::SPINE);
    // Exact strings: ffi.rs check() prefixes "{fn} failed: " onto the C++
    // lastError set at rc 2 in render_contract.cpp.
    assert_eq!(
        backend.get_lip_sync(WRAPPER_BOGUS).unwrap_err().to_string(),
        "airi_render_get_lip_sync failed: airi_render_get_lip_sync: unknown handle"
    );
    assert_eq!(
        backend
            .get_ambient_phase(WRAPPER_BOGUS)
            .unwrap_err()
            .to_string(),
        "airi_render_get_ambient_phase failed: airi_render_get_ambient_phase: unknown handle"
    );
    assert_eq!(
        backend.get_emotion(WRAPPER_BOGUS).unwrap_err().to_string(),
        "airi_render_get_emotion failed: airi_render_get_emotion: unknown handle"
    );
    drop(backend);
    reclaim_wrapper_state(state);
}

#[test]
fn public_wrapper_sink_getters_round_trip_on_valid_handle() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_bundle(dir.path());
    let (mut backend, state) = make_wrapper(kind::SPINE);
    let handle = backend
        .load(bundle.to_str().unwrap())
        .expect("wrapper loads the synthetic spine bundle");
    assert_ne!(handle.id, 0);
    assert_ne!(handle.texture_id, u32::MAX);

    // Zeroed defaults before any sink call.
    assert_eq!(backend.get_lip_sync(handle).expect("default lip sync"), 0.0);
    assert_eq!(
        backend.get_ambient_phase(handle).expect("default ambient"),
        0.0
    );
    assert_eq!(
        backend.get_emotion(handle).expect("default emotion"),
        (String::new(), String::new(), 0.0, CueStamp::default())
    );

    backend.set_lip_sync(handle, 0.75).expect("set lip sync");
    assert_eq!(
        backend.get_lip_sync(handle).expect("lip sync read-back"),
        0.75
    );
    backend
        .set_lip_sync(handle, 1.7)
        .expect("set clamped lip sync");
    assert_eq!(
        backend.get_lip_sync(handle).expect("clamped lip sync"),
        1.0,
        "wrapper surfaces the C++ clamp01 result"
    );

    backend
        .set_emotion(
            handle,
            "happy",
            "emotion",
            0.8,
            CueStamp {
                seq: 42,
                ts_ms: 1_700_000_000_000,
            },
        )
        .expect("set emotion");
    assert_eq!(
        backend.get_emotion(handle).expect("emotion read-back"),
        (
            "happy".to_string(),
            "emotion".to_string(),
            0.8,
            CueStamp {
                seq: 42,
                ts_ms: 1_700_000_000_000
            }
        )
    );

    backend
        .set_ambient_phase(handle, 0.25)
        .expect("set ambient");
    assert_eq!(
        backend
            .get_ambient_phase(handle)
            .expect("ambient read-back"),
        0.25
    );

    backend.dispose(handle).expect("dispose");
    assert_eq!(
        unsafe { &*state }.lock().unwrap().released,
        vec![handle.texture_id]
    );
    drop(backend);
    reclaim_wrapper_state(state);
}

#[test]
fn public_wrapper_getters_after_dispose_fail_and_dispose_stays_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_bundle(dir.path());
    let (mut backend, state) = make_wrapper(kind::SPINE);
    let handle = backend.load(bundle.to_str().unwrap()).expect("load");
    backend.dispose(handle).expect("first dispose");
    let err = backend.get_lip_sync(handle).unwrap_err().to_string();
    assert!(
        err.contains("unknown handle"),
        "post-dispose get_lip_sync: {err}"
    );
    assert!(
        backend.get_emotion(handle).is_err(),
        "post-dispose get_emotion"
    );
    assert!(
        backend.get_ambient_phase(handle).is_err(),
        "post-dispose get_ambient_phase"
    );
    backend.dispose(handle).expect("dispose is idempotent");
    assert_eq!(
        unsafe { &*state }.lock().unwrap().released.len(),
        1,
        "no double release through the wrapper"
    );
    drop(backend);
    reclaim_wrapper_state(state);
}

#[test]
fn public_wrapper_drop_destroys_backend_and_releases_live_texture() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = write_bundle(dir.path());
    let (mut backend, state) = make_wrapper(kind::SPINE);
    let handle = backend.load(bundle.to_str().unwrap()).expect("load");
    assert_eq!(unsafe { &*state }.lock().unwrap().minted.len(), 1);
    drop(backend); // Drop calls airi_render_destroy, which releases live textures.
    assert_eq!(
        unsafe { &*state }.lock().unwrap().released,
        vec![handle.texture_id],
        "destroy without dispose releases the texture exactly once"
    );
    reclaim_wrapper_state(state);
}

#[test]
fn public_wrapper_failed_load_surfaces_backend_last_error() {
    let (mut backend, state) = make_wrapper(kind::SPINE);
    let err = backend
        .load("/nonexistent/airi-render-contract/missing.bundle")
        .unwrap_err()
        .to_string();
    assert_eq!(
        err,
        "airi_render_load_with_options failed: airi_render_load: cannot read bundle"
    );
    assert!(
        unsafe { &*state }.lock().unwrap().minted.is_empty(),
        "failed wrapper load mints nothing"
    );
    drop(backend);
    reclaim_wrapper_state(state);
}
