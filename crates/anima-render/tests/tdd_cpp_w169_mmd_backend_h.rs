// SPDX-License-Identifier: MIT
//! MMD backend frozen-ABI tests for `cpp/mmd_backend.h`.
//!
//! Everything consumer-visible is exercised through the public Rust API
//! (`anima_render::{RenderBackend, RendererBackend, BackendKind, kind,
//! TextureRegistry, CueStamp}`) — the same surface `render_contract.rs`
//! uses. Only the null-backend / null-out-param branches that the public
//! wrapper cannot express reach the raw C ABI, and those assertions pin
//! the exact return codes / out-param effects read from
//! `cpp/mmd_backend.cpp` and `cpp/render_contract.cpp`:
//!   * `mmdFail` -> 1 (null backend, null argument, wrong kind, unknown
//!     handle except where noted).
//!   * `airi_mmd_load_with_options` driver failure -> 2, with
//!     `lastError = "airi_mmd_load: <driver reason>"`.
//!   * `airi_mmd_render` driver failure -> 3.
//!   * `airi_mmd_pages` overflow -> 3 *after* writing `*out_count`; a null
//!     buffer with a fitting cap is a count-only success (0), and a null
//!     `out_count` is tolerated (`if (out_count) ...`).
//!   * `airi_mmd_frame_counts` on an unknown handle zeroes every non-null
//!     out-param, then returns 1.
//!   * `airi_render_create` never returns NULL and `airi_render_destroy`
//!     (hence shutdown) is safe on NULL; `airi_render_last_error(NULL)`
//!     is "".
//!   * `airi_render_is_available`: null -> 0, MMD/VRM/Spine -> 1, unknown
//!     kind -> 0 (Live2D delegates to the Cubism gate and is not asserted
//!     here beyond the null/kind cases the switch spells out).
//!
//! The PMX fixture is byte-built below (same shape as
//! `src/mmd_native/tests/mmd_native_test.rs`), reusing the shared
//! `anima-mmd` byte builders via `#[path]`.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::contract::{
    airi_render_handle, kind, BackendKind, CueStamp, RenderBackend, RendererBackend,
    TextureRegistry,
};

// Shared byte-fixture builders from the `anima-mmd` crate (same #[path]
// include the in-crate MMD tests use).
#[path = "../../anima-mmd/tests/common/mod.rs"]
mod common;

use common::*;

// ---------------------------------------------------------------------------
// Platform texture registry double (same shape as render_contract.rs).
// ---------------------------------------------------------------------------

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
    fn registered(&self) -> u32 {
        self.registered.load(Ordering::SeqCst)
    }
    fn released(&self) -> u32 {
        self.released.load(Ordering::SeqCst)
    }
}

unsafe extern "C" fn register_texture(ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    let state = unsafe { &*(ctx as *const RegistryState) };
    state.registered.fetch_add(1, Ordering::SeqCst);
    state.next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release_texture(ctx: *mut c_void, _id: u32) {
    let state = unsafe { &*(ctx as *const RegistryState) };
    state.released.fetch_add(1, Ordering::SeqCst);
}

/// Fresh public-API backend for `k`; the state box must outlive it and is
/// reclaimed by [`drop_state`] after the backend is dropped.
fn make_backend(k: i32) -> (RenderBackend, *mut RegistryState) {
    let state = Box::into_raw(Box::new(RegistryState::new()));
    let registry = TextureRegistry::new(register_texture, release_texture, state as *mut c_void);
    (RenderBackend::create(k, registry), state)
}

fn drop_state(state: *mut RegistryState) {
    unsafe { drop(Box::from_raw(state)) };
}

fn bogus_handle() -> airi_render_handle {
    airi_render_handle {
        id: 0xDEAD,
        texture_id: 7,
    }
}

fn approx(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-6
}

// ---------------------------------------------------------------------------
// Synthetic PMX fixture (byte-built; mirrors mmd_native_test.rs).
// ---------------------------------------------------------------------------

const ENC: u8 = ENC_UTF8;

fn w_vertex(buf: &mut Vec<u8>, x: f32, y: f32, z: f32, u: f32, v: f32) {
    w_f32(buf, x);
    w_f32(buf, y);
    w_f32(buf, z);
    w_f32(buf, 0.0);
    w_f32(buf, 1.0);
    w_f32(buf, 0.0);
    w_f32(buf, u);
    w_f32(buf, v);
    w_auvs(buf, 0);
    w_u8(buf, 0); // BDEF1
    w_index_signed(buf, 2, 0);
    w_f32(buf, 1.0);
}

fn w_bone(buf: &mut Vec<u8>, name: &str, name_global: &str, parent: i32, pos: [f32; 3]) {
    w_str(buf, ENC, name);
    w_str(buf, ENC, name_global);
    for v in pos {
        w_f32(buf, v);
    }
    w_index_signed(buf, 2, parent);
    w_i32(buf, 0);
    w_u16(buf, 0x0002u16 | 0x0008u16 | 0x0010u16);
    for v in [0.0_f32, -1.0, 0.0] {
        w_f32(buf, v);
    }
}

fn w_material(buf: &mut Vec<u8>, name: &str, texture: i32, vertex_count: u32) {
    w_str(buf, ENC, name);
    w_str(buf, ENC, name);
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
    w_u8(buf, 0);
    w_u8(buf, 0);
    w_index_signed(buf, 1, -1);
    w_str(buf, ENC, "");
    w_u32(buf, vertex_count);
}

fn w_vertex_morph(buf: &mut Vec<u8>, name: &str, global: &str) {
    w_str(buf, ENC, name);
    w_str(buf, ENC, global);
    w_u8(buf, 4); // panel: other
    w_u8(buf, anima_mmd::morph_types::VERTEX);
    w_u32(buf, 1);
    w_index_unsigned(buf, 2, 0);
    for v in [0.5_f32, 0.0, 0.0] {
        w_f32(buf, v);
    }
}

/// One texture, one material, two bones, four vertices, one face, and the
/// given vertex morphs. A `body.png` next to the model supplies the
/// base-colour page; without it the material is simply untextured.
fn build_pmx(morphs: &[(&str, &str)]) -> Vec<u8> {
    let mut buf = base_header(ENC, 0);
    w_names(&mut buf, ENC);
    w_u32(&mut buf, 4);
    w_vertex(&mut buf, -1.0, 0.0, 0.0, 0.0, 0.0);
    w_vertex(&mut buf, 1.0, 0.0, 0.0, 1.0, 0.0);
    w_vertex(&mut buf, 0.0, 2.0, 0.0, 0.5, 1.0);
    w_vertex(&mut buf, 0.0, -2.0, 0.0, 0.5, 0.0);

    w_u32(&mut buf, 3);
    for i in [0_u32, 1, 2] {
        w_index_unsigned(&mut buf, 2, i);
    }
    w_u32(&mut buf, 1);
    w_str(&mut buf, ENC, "body.png");
    w_u32(&mut buf, 1);
    w_material(&mut buf, "body", 0, 3);

    w_u32(&mut buf, 2);
    w_bone(&mut buf, "センター", "center", -1, [0.0, 0.0, 0.0]);
    w_bone(&mut buf, "足", "leg", 0, [0.0, -1.0, 0.0]);

    w_u32(&mut buf, morphs.len() as u32);
    for (name, global) in morphs {
        w_vertex_morph(&mut buf, name, global);
    }

    w_u32(&mut buf, 0); // display frames
    w_u32(&mut buf, 0); // rigid bodies
    w_u32(&mut buf, 0); // joints
    buf
}

fn write_body_png(dir: &std::path::Path) {
    let png = image::ImageBuffer::from_pixel(2u32, 2u32, image::Rgba([200u8, 120, 60, 255]));
    png.save(dir.join("body.png")).expect("write body.png");
}

fn write_model(dir: &std::path::Path, name: &str, bytes: &[u8]) -> String {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write model");
    path.to_str().expect("utf-8 path").to_string()
}

/// Load the synthetic vowel-bearing model through the public API.
fn load_model(backend: &mut RenderBackend, dir: &std::path::Path) -> airi_render_handle {
    let path = write_model(dir, "model.pmx", &build_pmx(&[("あ", "a")]));
    backend
        .load(&path)
        .expect("synthetic PMX loads through the public MMD backend")
}

// ---------------------------------------------------------------------------
// Raw C ABI surface the public wrapper cannot express (null backend /
// null out-params). Layouts mirror render_contract.h / mmd_backend.h.
// ---------------------------------------------------------------------------

#[repr(C)]
struct airi_render_backend {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct raw_handle {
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

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct airi_render_vertex {
    x: f32,
    y: f32,
    z: f32,
    u: f32,
    v: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct airi_render_draw {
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

extern "C" {
    fn airi_render_create(
        kind: i32,
        register_texture: RegisterTexture,
        release_texture: ReleaseTexture,
        ctx: *mut c_void,
    ) -> *mut airi_render_backend;
    fn airi_render_destroy(backend: *mut airi_render_backend);
    fn airi_render_is_available(backend: *mut airi_render_backend) -> i32;
    fn airi_render_last_error(backend: *mut airi_render_backend) -> *const c_char;
    fn airi_mmd_load(
        backend: *mut airi_render_backend,
        asset_path: *const c_char,
        out_handle: *mut raw_handle,
    ) -> i32;
    fn airi_mmd_load_with_options(
        backend: *mut airi_render_backend,
        asset_path: *const c_char,
        options_json: *const c_char,
        out_handle: *mut raw_handle,
    ) -> i32;
    fn airi_mmd_pages(
        backend: *mut airi_render_backend,
        handle: raw_handle,
        out_pages: *mut airi_render_page,
        page_cap: usize,
        out_count: *mut usize,
    ) -> i32;
    fn airi_mmd_frame_counts(
        backend: *mut airi_render_backend,
        handle: raw_handle,
        out_vertices: *mut usize,
        out_indices: *mut usize,
        out_draws: *mut usize,
    ) -> i32;
    fn airi_mmd_render(
        backend: *mut airi_render_backend,
        handle: raw_handle,
        delta_seconds: f32,
        out_vertices: *mut airi_render_vertex,
        vertex_cap: usize,
        out_indices: *mut u32,
        index_cap: usize,
        out_draws: *mut airi_render_draw,
        draw_cap: usize,
    ) -> i32;
    fn airi_mmd_get_lip_sync(
        backend: *mut airi_render_backend,
        handle: raw_handle,
        out_weight: *mut f32,
    ) -> i32;
    fn airi_mmd_get_ambient_phase(
        backend: *mut airi_render_backend,
        handle: raw_handle,
        out_phase: *mut f32,
    ) -> i32;
    fn airi_mmd_shutdown(backend: *mut airi_render_backend);
}

fn cstr(s: &str) -> CString {
    CString::new(s).unwrap()
}

fn txt(p: *const c_char) -> String {
    assert!(!p.is_null(), "error pointer must never be null");
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// Raw backend for `k`, for the null-path tests below.
fn raw_backend(k: i32, state: &RegistryState) -> *mut airi_render_backend {
    let ctx = state as *const RegistryState as *mut c_void;
    let raw = unsafe { airi_render_create(k, register_texture, release_texture, ctx) };
    assert!(!raw.is_null(), "airi_render_create never returns NULL");
    raw
}

// ---------------------------------------------------------------------------
// Public API: create / availability / kind.
// ---------------------------------------------------------------------------

#[test]
fn public_backend_reports_mmd_kind_and_availability() {
    let (backend, state) = make_backend(kind::MMD);
    assert_eq!(backend.kind(), BackendKind::Mmd);
    assert!(backend.is_available(), "MMD kind is compiled in");
    // Trait and inherent views agree.
    assert!(RendererBackend::is_available(&backend));
    drop(backend);
    drop_state(state);
}

#[test]
fn unknown_wire_kind_still_creates_but_reports_spine_and_unavailable() {
    // airi_render_create stores any kind verbatim and never fails; the
    // wrapper's kind() falls back to Spine for unknown wire values and
    // airi_render_is_available's switch returns 0 for them.
    let (backend, state) = make_backend(99);
    assert_eq!(backend.kind(), BackendKind::Spine);
    assert!(
        !backend.is_available(),
        "unknown kind has no native renderer"
    );
    drop(backend);
    drop_state(state);
}

#[test]
fn null_backend_availability_last_error_and_destroy_are_safe() {
    unsafe {
        assert_eq!(airi_render_is_available(std::ptr::null_mut()), 0);
        assert_eq!(txt(airi_render_last_error(std::ptr::null_mut())), "");
        airi_render_destroy(std::ptr::null_mut());
        airi_mmd_shutdown(std::ptr::null_mut());
    }
}

// ---------------------------------------------------------------------------
// Public API: load invalid inputs (message content via last_error).
// ---------------------------------------------------------------------------

#[test]
fn failed_loads_mint_nothing_but_a_morphless_model_renders() {
    let (mut backend, state) = make_backend(kind::MMD);
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());

    let missing = dir.path().join("nope.pmx");
    let err = backend.load(missing.to_str().unwrap()).unwrap_err();
    assert!(
        err.to_string().contains("airi_mmd_load"),
        "missing-file failure names the MMD load, got: {err}"
    );

    let corrupt = write_model(dir.path(), "corrupt.pmx", b"not a pmx at all");
    let err = backend.load(&corrupt).unwrap_err();
    assert!(
        err.to_string().contains("airi_mmd_load"),
        "corrupt failure names the MMD load, got: {err}"
    );

    assert_eq!(state_registered(state), 0, "failed loads mint no textures");
    assert_eq!(state_released(state), 0);

    let plain = write_model(dir.path(), "plain.pmx", &build_pmx(&[]));
    let handle = backend.load(&plain).expect("model with no morphs");
    backend.set_visemes(handle, [1.0; 5]).unwrap();
    let frame = backend.render(handle, 0.0).unwrap();
    assert_eq!(frame.geometry.indices.len(), 3);
    backend.dispose(handle).unwrap();
    assert_eq!(state_released(state), 2);
    drop(backend);
    drop_state(state);
}

fn state_registered(state: *mut RegistryState) -> u32 {
    unsafe { &*state }.registered()
}
fn state_released(state: *mut RegistryState) -> u32 {
    unsafe { &*state }.released()
}

#[test]
fn load_on_non_mmd_backend_fails_with_kind_diagnostic() {
    // The frozen dispatch routes VRM/Spine kinds away from the MMD loader;
    // a spine-kind backend must not serve a PMX, and vice versa the error
    // must say why rather than silently producing an empty model.
    let (mut backend, state) = make_backend(kind::SPINE);
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let path = write_model(dir.path(), "model.pmx", &build_pmx(&[("あ", "a")]));
    let err = backend.load(&path).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("bundle") || msg.contains("kind"),
        "spine backend rejecting a PMX names the kind/bundle problem, got: {msg}"
    );
    assert_eq!(state_registered(state), 0);
    drop(backend);
    drop_state(state);
}

// ---------------------------------------------------------------------------
// Public API: happy path — pages, frame, sinks, dispose.
// ---------------------------------------------------------------------------

#[test]
fn public_loaded_model_pages_and_geometry_match_the_synthetic_pmx() {
    let (mut backend, state) = make_backend(kind::MMD);
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let handle = load_model(&mut backend, dir.path());

    assert_ne!(handle.id, 0);
    assert_ne!(
        handle.texture_id,
        u32::MAX,
        "platform mints the output texture"
    );
    assert_eq!(state_registered(state), 2, "body.png page + shaded output");

    let pages = backend.pages(handle).expect("pages");
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].name, "mmd-page-0");
    assert_eq!((pages[0].width, pages[0].height), (2, 2));
    assert!(!pages[0].premultiplied_alpha);
    assert_eq!(pages[0].pixels.len(), 2 * 2 * 4);
    assert!(
        pages[0]
            .pixels
            .chunks(4)
            .all(|px| px == [200_u8, 120, 60, 255]),
        "base page is the decoded body.png: {:?}",
        pages[0].pixels
    );
    assert_eq!(pages[1].name, "mmd-output");
    assert_eq!(
        (pages[1].width, pages[1].height),
        (512, 512),
        "default scale 1.0 -> 512px"
    );
    assert_eq!(pages[1].pixels.len(), 512 * 512 * 4);
    let opaque = pages[1].pixels.chunks(4).filter(|px| px[3] > 0).count();
    assert!(
        opaque > 100,
        "shaded output contains a silhouette, got {opaque}"
    );

    let mut rgba = Vec::new();
    assert_eq!(
        backend.render_rgba_into(handle, 0.0, &mut rgba).unwrap(),
        (512, 512)
    );
    assert_eq!(
        rgba, pages[1].pixels,
        "MMD returns the shaded output, not the atlas"
    );

    let frame = backend.render(handle, 0.0).expect("render");
    assert_eq!(frame.geometry.vertices.len(), 4);
    assert!(frame
        .geometry
        .vertices
        .iter()
        .all(|v| v.x.is_finite() && v.y.is_finite() && v.z.is_finite()));
    assert_eq!(frame.geometry.indices, [0, 1, 2]);
    assert_eq!(frame.geometry.draws.len(), 1);
    let draw = &frame.geometry.draws[0];
    assert_eq!(draw.vertex_offset + draw.vertex_count, 4);
    assert!(draw.index_offset + draw.index_count <= 3);

    backend.dispose(handle).expect("dispose");
    assert_eq!(
        state_released(state),
        2,
        "dispose releases every minted texture"
    );
    backend.dispose(handle).expect("dispose is idempotent");
    assert_eq!(state_released(state), 2);
    drop(backend);
    drop_state(state);
}

#[test]
fn public_sinks_clamp_round_trip_and_emotion_reads_back_verbatim() {
    let (mut backend, state) = make_backend(kind::MMD);
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let handle = load_model(&mut backend, dir.path());

    assert_eq!(backend.get_lip_sync(handle).expect("default lip"), 0.0);
    assert_eq!(
        backend.get_ambient_phase(handle).expect("default phase"),
        0.0
    );

    backend.set_lip_sync(handle, 1.7).expect("lip above range");
    assert!(
        approx(backend.get_lip_sync(handle).unwrap(), 1.0),
        "lip clamps to 1"
    );
    backend.set_lip_sync(handle, -0.4).expect("lip below range");
    assert_eq!(backend.get_lip_sync(handle).unwrap(), 0.0);
    backend.set_lip_sync(handle, 0.35).expect("lip in range");
    assert!(approx(backend.get_lip_sync(handle).unwrap(), 0.35));

    backend
        .set_ambient_phase(handle, 2.5)
        .expect("phase above range");
    assert!(
        approx(backend.get_ambient_phase(handle).unwrap(), 1.0),
        "phase clamps to 1"
    );

    let stamp = CueStamp {
        seq: 42,
        ts_ms: 1_700_000_000_000,
    };
    backend
        .set_emotion(handle, "happy", "emotion", 0.8, stamp)
        .expect("emotion");
    let (tag, ekind, intensity, back) = backend.get_emotion(handle).expect("read emotion");
    assert_eq!((tag.as_str(), ekind.as_str()), ("happy", "emotion"));
    assert!(approx(intensity, 0.8), "{intensity}");
    assert_eq!(back, stamp);

    backend
        .set_emotion(
            handle,
            "happy",
            "emotion",
            3.0,
            CueStamp { seq: 43, ts_ms: 5 },
        )
        .expect("over-range intensity");
    let (_, _, intensity, back) = backend.get_emotion(handle).unwrap();
    assert!(
        approx(intensity, 1.0),
        "intensity clamps at the wrapper, got {intensity}"
    );
    assert_eq!(back, CueStamp { seq: 43, ts_ms: 5 });

    backend.dispose(handle).expect("dispose");
    drop(backend);
    drop_state(state);
}

#[test]
fn public_unknown_emotion_tag_fails_loudly_and_leaves_the_sink_intact() {
    let (mut backend, state) = make_backend(kind::MMD);
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let handle = load_model(&mut backend, dir.path());

    let stamp = CueStamp { seq: 7, ts_ms: 9 };
    backend
        .set_emotion(handle, "happy", "emotion", 0.5, stamp)
        .expect("baseline emotion");

    let err = backend
        .set_emotion(
            handle,
            "definitely-not-an-emotion",
            "emotion",
            0.5,
            CueStamp { seq: 8, ts_ms: 10 },
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("definitely-not-an-emotion"),
        "unknown tag is named, got: {err}"
    );

    let (tag, _, intensity, back) = backend.get_emotion(handle).expect("sink intact");
    assert_eq!(tag, "happy");
    assert!(approx(intensity, 0.5));
    assert_eq!(back, stamp);

    backend.dispose(handle).expect("dispose");
    drop(backend);
    drop_state(state);
}

#[test]
fn public_set_options_and_render_scale_option_are_accepted() {
    let (mut backend, state) = make_backend(kind::MMD);
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let path = write_model(dir.path(), "model.pmx", &build_pmx(&[("あ", "a")]));

    // mmdRenderScale 0.5 -> 256px output surface (512 * 0.5).
    let handle = backend
        .load_with_options(&path, Some(r#"{"mmdRenderScale": 0.5}"#))
        .expect("load with render scale");
    let pages = backend.pages(handle).expect("pages");
    assert_eq!(pages.len(), 2);
    assert_eq!((pages[1].width, pages[1].height), (256, 256));

    // set_options: present key updates, absent/invalid JSON is a no-op Ok.
    backend
        .set_options(handle, r#"{"mmdIdleAnimationEnabled": false}"#)
        .expect("set_options valid");
    backend
        .set_options(handle, "not json {{")
        .expect("set_options invalid JSON is fail-soft");

    let frame = backend
        .render(handle, 1.0 / 60.0)
        .expect("render after options");
    assert_eq!(frame.geometry.vertices.len(), 4);

    backend.dispose(handle).expect("dispose");
    assert_eq!(state_released(state), 2);
    drop(backend);
    drop_state(state);
}

#[test]
fn public_double_load_is_isolated_and_dispose_of_one_keeps_the_other() {
    let (mut backend, state) = make_backend(kind::MMD);
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let first = load_model(&mut backend, dir.path());
    let second = load_model(&mut backend, dir.path());
    assert_ne!(first.id, second.id);
    assert_ne!(first.texture_id, second.texture_id);
    assert_eq!(state_registered(state), 4);

    backend.set_lip_sync(first, 0.9).expect("cue first");
    assert_eq!(
        backend.get_lip_sync(second).unwrap(),
        0.0,
        "second model untouched"
    );

    backend.dispose(first).expect("dispose first");
    assert_eq!(state_released(state), 2);
    let frame = backend.render(second, 0.0).expect("survivor renders");
    assert_eq!(frame.geometry.vertices.len(), 4);
    backend.dispose(second).expect("dispose second");
    assert_eq!(state_released(state), 4);
    drop(backend);
    drop_state(state);
}

// ---------------------------------------------------------------------------
// Public API: unknown handle (bogus ids through the wrapper).
// ---------------------------------------------------------------------------

#[test]
fn unknown_handle_fails_loudly_through_the_public_api() {
    let (mut backend, state) = make_backend(kind::MMD);
    let bogus = bogus_handle();

    let cases: Vec<(&str, anyhow::Error)> = vec![
        ("pages", backend.pages(bogus).unwrap_err()),
        ("render", backend.render(bogus, 0.016).unwrap_err()),
        (
            "set_lip_sync",
            backend.set_lip_sync(bogus, 0.5).unwrap_err(),
        ),
        (
            "set_ambient_phase",
            backend.set_ambient_phase(bogus, 0.5).unwrap_err(),
        ),
        (
            "set_emotion",
            backend
                .set_emotion(bogus, "happy", "emotion", 1.0, CueStamp::default())
                .unwrap_err(),
        ),
        ("set_options", backend.set_options(bogus, "{}").unwrap_err()),
        ("get_lip_sync", backend.get_lip_sync(bogus).unwrap_err()),
        (
            "get_ambient_phase",
            backend.get_ambient_phase(bogus).unwrap_err(),
        ),
        ("get_emotion", backend.get_emotion(bogus).unwrap_err()),
    ];
    for (what, err) in cases {
        assert!(
            err.to_string().contains("unknown handle"),
            "{what} must name the cause, got: {err}"
        );
    }

    // Dispose is the exception: unknown handles are an idempotent Ok.
    backend
        .dispose(bogus)
        .expect("dispose unknown is idempotent");
    assert_eq!(
        state_released(state),
        0,
        "nothing was minted, nothing released"
    );
    drop(backend);
    drop_state(state);
}

#[test]
fn disposed_handle_becomes_unknown_through_the_public_api() {
    let (mut backend, state) = make_backend(kind::MMD);
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let handle = load_model(&mut backend, dir.path());
    backend.dispose(handle).expect("dispose");
    assert_eq!(state_released(state), 2);

    assert!(backend
        .get_lip_sync(handle)
        .unwrap_err()
        .to_string()
        .contains("unknown handle"));
    assert!(backend
        .render(handle, 0.0)
        .unwrap_err()
        .to_string()
        .contains("unknown handle"));
    assert!(backend
        .pages(handle)
        .unwrap_err()
        .to_string()
        .contains("unknown handle"));
    // And the second dispose is still a no-op Ok.
    backend.dispose(handle).expect("second dispose idempotent");
    assert_eq!(state_released(state), 2);
    drop(backend);
    drop_state(state);
}

// ---------------------------------------------------------------------------
// Raw ABI: null backend / null out-param exact codes (mmd_backend.cpp).
// ---------------------------------------------------------------------------

#[test]
fn raw_null_backend_calls_return_code_1() {
    let handle = raw_handle {
        id: 1,
        texture_id: 1,
    };
    let path = cstr("model.pmx");
    let sentinel = raw_handle {
        id: 0x1122_3344_5566_7788,
        texture_id: 0xAABB_CCDD,
    };
    let mut out = sentinel;
    unsafe {
        // mmdFail(nullptr, ...) == 1 and cannot record a lastError.
        assert_eq!(
            airi_mmd_load(std::ptr::null_mut(), path.as_ptr(), &mut out),
            1
        );
        assert_eq!(
            airi_mmd_load_with_options(
                std::ptr::null_mut(),
                path.as_ptr(),
                std::ptr::null(),
                &mut out
            ),
            1
        );
        assert_eq!(
            out, sentinel,
            "null-backend load leaves the out handle untouched"
        );
        assert_eq!(
            airi_mmd_render(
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
            1
        );
        assert_eq!(
            airi_mmd_get_lip_sync(std::ptr::null_mut(), handle, std::ptr::null_mut()),
            1
        );
        assert_eq!(
            airi_mmd_get_ambient_phase(std::ptr::null_mut(), handle, std::ptr::null_mut()),
            1
        );
        // findMmd tolerates null and fails as "unknown handle" (still 1),
        // without writing any out-param.
        let mut count = usize::MAX;
        assert_eq!(
            airi_mmd_pages(
                std::ptr::null_mut(),
                handle,
                std::ptr::null_mut(),
                0,
                &mut count
            ),
            1
        );
        assert_eq!(count, usize::MAX, "unknown-handle pages writes no count");
        let (mut v, mut i, mut d) = (usize::MAX, usize::MAX, usize::MAX);
        assert_eq!(
            airi_mmd_frame_counts(std::ptr::null_mut(), handle, &mut v, &mut i, &mut d),
            1
        );
        assert_eq!(
            (v, i, d),
            (0, 0, 0),
            "frame_counts zeroes outs before failing"
        );
        airi_mmd_shutdown(std::ptr::null_mut());
    }
}

#[test]
fn raw_load_null_arguments_return_1_and_leave_out_handle_untouched() {
    let state = RegistryState::new();
    let raw = raw_backend(kind::MMD, &state);
    let sentinel = raw_handle {
        id: 4242,
        texture_id: 77,
    };
    let mut out = sentinel;
    let path = cstr("model.pmx");
    unsafe {
        // Null asset path (mmdFail -> 1, records "null argument").
        assert_eq!(airi_mmd_load(raw, std::ptr::null(), &mut out), 1);
        assert_eq!(out, sentinel);
        assert_eq!(
            txt(airi_render_last_error(raw)),
            "airi_mmd_load: null argument"
        );
        // Null out handle.
        assert_eq!(airi_mmd_load(raw, path.as_ptr(), std::ptr::null_mut()), 1);
        assert_eq!(
            airi_mmd_load_with_options(raw, std::ptr::null(), std::ptr::null(), &mut out),
            1
        );
        assert_eq!(out, sentinel);
    }
    assert_eq!(state.registered(), 0);
    unsafe { airi_render_destroy(raw) };
}

#[test]
fn raw_load_on_wrong_kind_returns_1_with_kind_diagnostic() {
    let state = RegistryState::new();
    for k in [kind::VRM, kind::SPINE] {
        let raw = raw_backend(k, &state);
        let path = cstr("model.pmx");
        let sentinel = raw_handle {
            id: 9,
            texture_id: 9,
        };
        let mut out = sentinel;
        let rc = unsafe { airi_mmd_load(raw, path.as_ptr(), &mut out) };
        assert_eq!(rc, 1, "mmdFail code for kind {k}");
        assert_eq!(out, sentinel);
        assert_eq!(
            txt(unsafe { airi_render_last_error(raw) }),
            "airi_mmd_load: backend is not an MMD backend"
        );
        unsafe { airi_render_destroy(raw) };
    }
    assert_eq!(state.registered(), 0);
}

#[test]
fn raw_load_driver_failure_returns_2_and_writes_nothing() {
    let state = RegistryState::new();
    let raw = raw_backend(kind::MMD, &state);
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = cstr(&dir.path().join("nope.pmx").to_string_lossy());
    let sentinel = raw_handle {
        id: 1234,
        texture_id: 5678,
    };
    let mut out = sentinel;
    let rc = unsafe { airi_mmd_load(raw, missing.as_ptr(), &mut out) };
    assert_eq!(rc, 2, "anima_mmd_load_with_options failure -> 2");
    assert_eq!(out, sentinel, "failed load must not write the out handle");
    let err = txt(unsafe { airi_render_last_error(raw) });
    assert!(
        err.contains("airi_mmd_load: "),
        "wrapper prefixes the driver reason, got: {err}"
    );
    assert_eq!(state.registered(), 0);
    unsafe { airi_render_destroy(raw) };
}

#[test]
fn raw_pages_count_only_overflow_and_null_count_semantics() {
    let state = RegistryState::new();
    let raw = raw_backend(kind::MMD, &state);
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let path = cstr(&write_model(
        dir.path(),
        "model.pmx",
        &build_pmx(&[("あ", "a")]),
    ));
    let mut handle = raw_handle::default();
    assert_eq!(unsafe { airi_mmd_load(raw, path.as_ptr(), &mut handle) }, 0);
    assert_eq!(state.registered(), 2);

    unsafe {
        // Count-only query: null buffer, zero cap -> success once count fits
        // the (zero-sized) request is false, so this is the overflow branch:
        // count is written, then 3. (count=2 > cap=0.)
        let mut count = 0_usize;
        assert_eq!(
            airi_mmd_pages(raw, handle, std::ptr::null_mut(), 0, &mut count),
            3
        );
        assert_eq!(count, 2, "overflow still writes the count first");
        // Undersized buffer: same code, caller's slot untouched.
        let mut one = [airi_render_page {
            name: std::ptr::null(),
            width: 111,
            height: 222,
            format: -1,
            premultiplied_alpha: -1,
            pixels: std::ptr::null(),
            pixels_len: 999,
        }];
        let mut count2 = 0_usize;
        assert_eq!(
            airi_mmd_pages(raw, handle, one.as_mut_ptr(), 1, &mut count2),
            3
        );
        assert_eq!(count2, 2);
        assert_eq!(
            one[0].width, 111,
            "failed fill must not touch the caller slot"
        );
        // Null buffer with a fitting cap: count-only success.
        let mut count3 = 0_usize;
        assert_eq!(
            airi_mmd_pages(raw, handle, std::ptr::null_mut(), 2, &mut count3),
            0
        );
        assert_eq!(count3, 2);
        // Null out_count is tolerated when the buffer fits.
        let mut two = vec![
            airi_render_page {
                name: std::ptr::null(),
                width: 0,
                height: 0,
                format: 0,
                premultiplied_alpha: 0,
                pixels: std::ptr::null(),
                pixels_len: 0,
            },
            airi_render_page {
                name: std::ptr::null(),
                width: 0,
                height: 0,
                format: 0,
                premultiplied_alpha: 0,
                pixels: std::ptr::null(),
                pixels_len: 0,
            },
        ];
        assert_eq!(
            airi_mmd_pages(raw, handle, two.as_mut_ptr(), 2, std::ptr::null_mut()),
            0
        );
        assert_eq!(txt(two[1].name), "mmd-output");
    }
    unsafe { airi_render_destroy(raw) };
}

#[test]
fn raw_frame_counts_and_getters_tolerate_null_out_params_on_live_handle() {
    let state = RegistryState::new();
    let raw = raw_backend(kind::MMD, &state);
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let path = cstr(&write_model(
        dir.path(),
        "model.pmx",
        &build_pmx(&[("あ", "a")]),
    ));
    let mut handle = raw_handle::default();
    assert_eq!(unsafe { airi_mmd_load(raw, path.as_ptr(), &mut handle) }, 0);

    unsafe {
        // Partially-null frame_counts: only non-null outs are written.
        let (mut v, mut d) = (usize::MAX, usize::MAX);
        assert_eq!(
            airi_mmd_frame_counts(raw, handle, &mut v, std::ptr::null_mut(), &mut d),
            0
        );
        assert_eq!(
            (v, d),
            (4, 1),
            "vertex/draw counts written, null index out skipped"
        );
        // All-null frame_counts still succeeds (driver accepts null outs).
        assert_eq!(
            airi_mmd_frame_counts(
                raw,
                handle,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            0
        );
        // Null out pointers on the getters: the Rust driver rejects a null
        // out_weight/out_phase with its MMD_ERR (1) rather than writing.
        assert_ne!(airi_mmd_get_lip_sync(raw, handle, std::ptr::null_mut()), 0);
        assert_ne!(
            airi_mmd_get_ambient_phase(raw, handle, std::ptr::null_mut()),
            0
        );
        // Render with null buffers but zero caps fails in the driver (3 at
        // the wrapper) and writes nothing.
        let mut verts = [airi_render_vertex {
            x: 7.0,
            y: 7.0,
            z: 7.0,
            u: 7.0,
            v: 7.0,
        }];
        assert_eq!(
            airi_mmd_render(
                raw,
                handle,
                0.0,
                verts.as_mut_ptr(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0
            ),
            3,
            "driver too-small-buffer failure maps to wrapper code 3"
        );
        assert_eq!(verts[0].x, 7.0, "failed render writes nothing");
    }
    unsafe { airi_render_destroy(raw) };
}
