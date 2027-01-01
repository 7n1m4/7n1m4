// SPDX-License-Identifier: MIT
//! Public-API tests for cpp/mmd_backend.cpp (`airi_mmd_*`), driven only
//! through the safe Rust surface (`RenderBackend` + `RendererBackend`).
//!
//! The Rust wrapper (`contract::ffi`) always passes a non-null out-handle,
//! so the C++ null-argument / null-backend guards in mmd_backend.cpp are not
//! reachable from here; what is reachable, and asserted exactly, is every
//! other branch mmd_backend.cpp can take on real input:
//! - load: rc 2 mapped to `airi_render_load_with_options failed:
//!   airi_mmd_load: <driver error>` for missing / empty / garbage /
//!   unsupported-morph files, with zero textures minted, and
//!   `mmdRenderScale` option handling (0.5 -> 256, 0 -> clamped 51,
//!   wrong-typed / broken JSON -> default 512).
//! - pages: exact names (`mmd-page-0` ... `mmd-output`), sizes, format,
//!   premultiplied flag, and decoded pixel bytes from the synthetic PMX.
//! - render: frame counts (4 verts / 3 indices / 1 draw), draw ranges in
//!   bounds, lip-sync morph deformation, and emotion cross-fade deformation.
//! - sinks: lip-sync / ambient clamping at both ends, emotion
//!   tag/kind/intensity/stamp round-trip with clamping, unknown-tag failure
//!   leaving the live cue intact.
//! - invalid handles: every verb fails with the C++ `unknown handle` text.
//! - lifecycle: dispose releases each minted texture exactly once, is
//!   idempotent, blocks later verbs, and two models stay isolated.
//!
//! A synthetic PMX (4 vertices, 1 material/texture) and a 2x2 PNG are built
//! in a temp dir by the shared byte builders in anima-mmd's test-common
//! module — the same fixture style as mmd_native_test.rs / render_contract.rs.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use anima_render::contract::{
    airi_render_handle, kind, CueStamp, RenderBackend, RendererBackend, TextureFormat,
    TextureRegistry,
};

#[path = "../../anima-mmd/tests/common/mod.rs"]
mod common;

use common::*;

// ---------------------------------------------------------------------------
// Platform texture registry double (mirrors render_contract.rs)
// ---------------------------------------------------------------------------

struct RegistryState {
    next: AtomicU32,
    mint_sizes: Mutex<Vec<(u32, u32)>>,
    released_ids: Mutex<Vec<u32>>,
}

unsafe extern "C" fn register(ctx: *mut c_void, w: u32, h: u32) -> u32 {
    let state = &*(ctx as *const RegistryState);
    // Nounwind-safe: into_inner recovers data if a test failure poisoned
    // the mutex; panicking in this FFI callback aborts and masks the real
    // failure (backend Drop runs this during unwind).
    state
        .mint_sizes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((w, h));
    state.next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release(ctx: *mut c_void, id: u32) {
    let state = &*(ctx as *const RegistryState);
    state
        .released_ids
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(id);
}

/// Fresh MMD backend + registry state; reclaim the state box after drop.
fn make_backend(kind: i32) -> (RenderBackend, *mut RegistryState) {
    let state = Box::into_raw(Box::new(RegistryState {
        next: AtomicU32::new(1),
        mint_sizes: Mutex::new(Vec::new()),
        released_ids: Mutex::new(Vec::new()),
    }));
    let registry = TextureRegistry::new(register, release, state as *mut c_void);
    (RenderBackend::create(kind, registry), state)
}

fn reclaim_state(state: *mut RegistryState) {
    unsafe { drop(Box::from_raw(state)) }
}

fn mint_sizes(state: *mut RegistryState) -> Vec<(u32, u32)> {
    unsafe { &*state }.mint_sizes.lock().unwrap().clone()
}

fn minted(state: *mut RegistryState) -> usize {
    mint_sizes(state).len()
}

fn released_sorted(state: *mut RegistryState) -> Vec<u32> {
    let mut ids = unsafe { &*state }.released_ids.lock().unwrap().clone();
    ids.sort_unstable();
    ids
}

fn bogus_handle() -> airi_render_handle {
    airi_render_handle {
        id: 9999,
        texture_id: 0,
    }
}

/// Error string of a failed public call: wrapper prefix + C++ lastError text.
fn err_string<E: std::fmt::Display>(err: E) -> String {
    err.to_string()
}

// ---------------------------------------------------------------------------
// Synthetic PMX fixture (mirrors mmd_native/tests/mmd_native_test.rs)
// ---------------------------------------------------------------------------

const ENC: u8 = ENC_UTF8;
const BODY_PIXEL: [u8; 4] = [200, 120, 60, 255];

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
    w_u8(buf, 0u8);
    w_u8(buf, 0);
    w_index_signed(buf, 1, -1);
    w_str(buf, ENC, "");
    w_u32(buf, vertex_count);
}

/// A vertex morph named `name` offsetting vertex 0 along +x by 0.5.
fn w_vertex_morph(buf: &mut Vec<u8>, name: &str, global: &str) {
    w_str(buf, ENC, name);
    w_str(buf, ENC, global);
    w_u8(buf, 4); // panel: other
    w_u8(buf, 1); // VERTEX morph type
    w_u32(buf, 1);
    w_index_unsigned(buf, 2, 0);
    for v in [0.5_f32, 0.0, 0.0] {
        w_f32(buf, v);
    }
}

fn build_pmx(morphs: &[(&str, &str)]) -> Vec<u8> {
    let mut buf = base_header(ENC, 0);
    w_names(&mut buf, ENC);
    w_u32(&mut buf, 4);
    w_vertex(&mut buf, -1.0, 0.0, 0.0, 0.0, 0.0);
    w_vertex(&mut buf, 1.0, 0.0, 0.0, 1.0, 0.0);
    w_vertex(&mut buf, 0.0, 2.0, 0.0, 0.5, 1.0);
    w_vertex(&mut buf, 0.0, -2.0, 0.0, 0.5, 0.0);
    w_u32(&mut buf, 3);
    for &i in [0_u32, 1, 2].iter() {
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

/// Vowel model plus a flip morph (type 9, zero offsets): parses cleanly but
/// the driver rejects it at the morph-type gate before minting anything.
fn build_pmx_with_flip_morph() -> Vec<u8> {
    let mut buf = build_pmx(&[("あ", "a")]);
    // Truncate the trailing display/rigid/joint counts is fragile; rebuild
    // instead with the flip morph appended to the morph list.
    buf.clear();
    buf.extend_from_slice(&base_header(ENC, 0));
    w_names(&mut buf, ENC);
    w_u32(&mut buf, 4);
    w_vertex(&mut buf, -1.0, 0.0, 0.0, 0.0, 0.0);
    w_vertex(&mut buf, 1.0, 0.0, 0.0, 1.0, 0.0);
    w_vertex(&mut buf, 0.0, 2.0, 0.0, 0.5, 1.0);
    w_vertex(&mut buf, 0.0, -2.0, 0.0, 0.5, 0.0);
    w_u32(&mut buf, 3);
    for &i in [0_u32, 1, 2].iter() {
        w_index_unsigned(&mut buf, 2, i);
    }
    w_u32(&mut buf, 1);
    w_str(&mut buf, ENC, "body.png");
    w_u32(&mut buf, 1);
    w_material(&mut buf, "body", 0, 3);
    w_u32(&mut buf, 2);
    w_bone(&mut buf, "センター", "center", -1, [0.0, 0.0, 0.0]);
    w_bone(&mut buf, "足", "leg", 0, [0.0, -1.0, 0.0]);
    w_u32(&mut buf, 2);
    w_vertex_morph(&mut buf, "あ", "a");
    w_str(&mut buf, ENC, "flipmorph");
    w_str(&mut buf, ENC, "flipmorph");
    w_u8(&mut buf, 4); // panel: other
    w_u8(&mut buf, 9u8); // unsupported morph type
    w_u32(&mut buf, 0); // no offsets: parses, but the type is unsupported
    w_u32(&mut buf, 0);
    w_u32(&mut buf, 0);
    w_u32(&mut buf, 0);
    buf
}

fn write_body_png(dir: &std::path::Path) {
    image::ImageBuffer::from_pixel(2u32, 2u32, image::Rgba(BODY_PIXEL))
        .save(dir.join("body.png"))
        .expect("write body.png");
}

fn write_model(dir: &std::path::Path, name: &str, bytes: &[u8]) -> String {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write model");
    path.to_str().expect("utf-8 path").to_string()
}

/// Load a vowel-bearing model (あ morph) through the public API.
fn load_vowel_model(backend: &mut RenderBackend, dir: &std::path::Path) -> airi_render_handle {
    write_body_png(dir);
    let path = write_model(dir, "model.pmx", &build_pmx(&[("あ", "a")]));
    backend
        .load(&path)
        .expect("synthetic PMX loads via public API")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn mmd_backend_reports_kinds_and_availability() {
    // The public kind() mapping falls back to Spine for non-wire values;
    // MMD (wire 2) must report itself, and availability must be live.
    let (backend, state) = make_backend(kind::MMD);
    assert_eq!(backend.kind(), anima_render::BackendKind::Mmd);
    assert!(backend.is_available(), "MMD native renderer is compiled in");
    drop(backend);
    reclaim_state(state);
}

#[test]
fn invalid_loads_fail_with_cpp_load_prefix_and_mint_nothing() {
    // Every C++ rc-2 branch reachable from the public API surfaces as
    // "airi_render_load_with_options failed: airi_mmd_load: <driver error>".
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let (mut backend, state) = make_backend(kind::MMD);

    // Missing file.
    let missing = dir.path().join("nope.pmx");
    let err = err_string(backend.load(missing.to_str().unwrap()).unwrap_err());
    assert!(
        err.starts_with("airi_render_load_with_options failed: airi_mmd_load: "),
        "missing: {err}"
    );
    assert!(
        !err.trim().ends_with("airi_mmd_load:"),
        "driver detail present: {err}"
    );

    // Empty path (empty string reaches the driver as a real C string).
    let err = err_string(backend.load("").unwrap_err());
    assert!(
        err.starts_with("airi_render_load_with_options failed: airi_mmd_load: "),
        "empty: {err}"
    );

    // Empty file.
    let empty = write_model(dir.path(), "empty.pmx", b"");
    let err = err_string(backend.load(&empty).unwrap_err());
    assert!(
        err.starts_with("airi_render_load_with_options failed: airi_mmd_load: "),
        "empty file: {err}"
    );

    // Garbage bytes (not a PMX at all).
    let garbage = write_model(dir.path(), "garbage.pmx", b"this is not a pmx at all");
    let err = err_string(backend.load(&garbage).unwrap_err());
    assert!(
        err.starts_with("airi_render_load_with_options failed: airi_mmd_load: "),
        "garbage: {err}"
    );

    // Vowel-bearing but carrying an unsupported flip morph: rejected before
    // any texture is minted, with the morph named in the error.
    let flip = write_model(dir.path(), "flip.pmx", &build_pmx_with_flip_morph());
    let err = err_string(backend.load(&flip).unwrap_err());
    assert!(err.contains("airi_mmd_load:"), "flip morph: {err}");
    assert!(err.contains("flipmorph"), "flip morph named: {err}");
    assert!(
        err.contains("unsupported morph type 9"),
        "flip morph detail: {err}"
    );

    assert_eq!(minted(state), 0, "failed loads must mint no textures");
    assert!(
        released_sorted(state).is_empty(),
        "failed loads release nothing"
    );

    // A blink-only model remains usable without treating blink as a vowel.
    let mute = write_model(dir.path(), "mute.pmx", &build_pmx(&[("まばたき", "blink")]));
    let handle = backend.load(&mute).unwrap();
    let baseline = backend.render(handle, 0.0).unwrap().geometry.vertices[0].x;
    backend.set_visemes(handle, [0.8; 5]).unwrap();
    assert_eq!(
        backend.render(handle, 0.0).unwrap().geometry.vertices[0].x,
        baseline
    );
    assert_ne!(handle.id, 0);
    assert_eq!(minted(state), 2, "one base page + one output page");
    backend.dispose(handle).expect("dispose");
    assert_eq!(released_sorted(state), vec![1, 2]);

    drop(backend);
    reclaim_state(state);
}

#[test]
fn load_with_options_scales_output_page_and_falls_back_on_bad_values() {
    // mmdRenderScale reaches the page size through the C++ wrapper;
    // malformed / wrong-typed values fall back to the default 512 page.
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let path = write_model(dir.path(), "model.pmx", &build_pmx(&[("あ", "a")]));

    let cases: [(Option<&str>, u32, &str); 5] = [
        (None, 512, "None keeps the default 512 output"),
        (Some(""), 512, "empty options keep the default 512 output"),
        (Some("{broken"), 512, "malformed JSON falls back to default"),
        (
            Some(r#"{"mmdRenderScale":"not-a-number"}"#),
            512,
            "wrong-typed scale falls back",
        ),
        (
            Some(r#"{"mmdRenderScale":0.5}"#),
            256,
            "scale 0.5 halves the output edge",
        ),
    ];
    for (options, edge, why) in cases {
        let (mut backend, state) = make_backend(kind::MMD);
        let handle = backend
            .load_with_options(&path, options)
            .expect("load_with_options");
        assert_eq!(
            mint_sizes(state),
            vec![(2, 2), (edge, edge)],
            "{why} (minted)"
        );
        let pages = backend.pages(handle).expect("pages");
        assert_eq!(pages.len(), 2, "{why}");
        assert_eq!(
            (pages[1].width, pages[1].height),
            (edge, edge),
            "{why} (output page)"
        );
        assert_eq!(
            pages[1].pixels.len(),
            (edge as usize) * (edge as usize) * 4,
            "{why} (pixels)"
        );
        backend.dispose(handle).expect("dispose");
        assert_eq!(released_sorted(state), vec![1, 2], "{why}");
        drop(backend);
        reclaim_state(state);
    }

    // Scale 0 clamps to the 0.1 floor: round(512 * 0.1) = 51.
    let (mut backend, state) = make_backend(kind::MMD);
    let handle = backend
        .load_with_options(&path, Some(r#"{"mmdRenderScale":0.0}"#))
        .expect("scale-zero load");
    assert_eq!(
        mint_sizes(state),
        vec![(2, 2), (51, 51)],
        "scale 0 clamps to 51"
    );
    let pages = backend.pages(handle).expect("pages");
    assert_eq!((pages[1].width, pages[1].height), (51, 51));
    backend.dispose(handle).expect("dispose");
    drop(backend);
    reclaim_state(state);
}

#[test]
fn pages_and_render_match_the_synthetic_model_through_public_api() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut backend, state) = make_backend(kind::MMD);
    let handle = load_vowel_model(&mut backend, dir.path());
    assert_ne!(handle.id, 0);
    assert_ne!(
        handle.texture_id,
        u32::MAX,
        "platform minted the output texture"
    );
    // Base-colour page first (2x2 PNG), then the 512x512 shaded output.
    assert_eq!(mint_sizes(state), vec![(2, 2), (512, 512)]);
    assert_eq!(handle.texture_id, 2, "output texture is minted last");

    // C++ names every decoded page `mmd-page-<i>` and the last one
    // `mmd-output`; format/pma are pinned by the C++ filler.
    let pages = backend.pages(handle).expect("pages");
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].name, "mmd-page-0");
    assert_eq!((pages[0].width, pages[0].height), (2, 2));
    assert_eq!(pages[0].format, TextureFormat::Rgba8);
    assert!(!pages[0].premultiplied_alpha);
    assert_eq!(pages[0].pixels.len(), 2 * 2 * 4);
    assert!(
        pages[0]
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| px == &BODY_PIXEL),
        "base page is the decoded PNG colour: {:?}",
        pages[0].pixels
    );
    assert_eq!(pages[1].name, "mmd-output");
    assert_eq!((pages[1].width, pages[1].height), (512, 512));
    assert_eq!(pages[1].pixels.len(), 512 * 512 * 4);
    let opaque = pages[1]
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[3] > 0)
        .count();
    assert!(
        opaque > 100,
        "shaded output should carry a silhouette, got {opaque} opaque px"
    );

    // Frame contract through the wrapper's count-sized buffers.
    let frame = backend.render(handle, 0.0).expect("render");
    let g = &frame.geometry;
    assert_eq!(g.vertices.len(), 4);
    assert_eq!(g.indices.len(), 3);
    assert_eq!(g.draws.len(), 1);
    assert_eq!(g.vertices[0].x, -1.0);
    assert_eq!(g.vertices[0].y, 0.0);
    assert_eq!(g.vertices[0].z, 0.0);
    for d in &g.draws {
        let vend = (d.vertex_offset + d.vertex_count) as usize;
        let iend = (d.index_offset + d.index_count) as usize;
        assert!(
            vend <= g.vertices.len() && iend <= g.indices.len(),
            "draw escapes its buffers"
        );
        assert!(
            (d.page as usize) < pages.len(),
            "draw page indexes the page table"
        );
        assert_eq!(d.alpha, 1.0);
        assert_eq!(d.blend, anima_render::BlendMode::Normal);
    }
    let max_index = *g.indices.iter().max().unwrap() as usize;
    assert!(
        max_index < g.vertices.len(),
        "index {max_index} escapes the vertex buffer"
    );

    backend.dispose(handle).expect("dispose");
    assert_eq!(released_sorted(state), vec![1, 2]);
    drop(backend);
    reclaim_state(state);
}

#[test]
fn lip_sync_clamps_and_deforms_only_vertex0() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut backend, state) = make_backend(kind::MMD);
    let handle = load_vowel_model(&mut backend, dir.path());

    let baseline = backend.render(handle, 0.0).expect("baseline").geometry;
    assert_eq!(baseline.vertices[0].x, -1.0);
    assert_eq!(backend.get_lip_sync(handle).expect("fresh lip sync"), 0.0);

    // Weight 1 applies the あ morph at the driver's 0.7 mouth-open cap:
    // +0.5 offset * 0.7 = +0.35 on vertex 0 only.
    backend.set_lip_sync(handle, 1.0).expect("lip sync 1");
    assert_eq!(
        backend.get_lip_sync(handle).expect("lip sync readback"),
        1.0
    );
    let open = backend.render(handle, 0.0).expect("open frame").geometry;
    assert!(
        (open.vertices[0].x - (-1.0 + 0.35)).abs() < 1e-6,
        "x={}",
        open.vertices[0].x
    );
    assert_eq!(open.vertices[0].y, baseline.vertices[0].y);
    assert_eq!(open.vertices[0].z, baseline.vertices[0].z);
    assert_eq!(
        open.vertices[1..],
        baseline.vertices[1..],
        "only vertex 0 carries the morph"
    );
    assert_eq!(open.indices, baseline.indices);

    // Out-of-range weights clamp at both ends, in readback and geometry.
    backend
        .set_lip_sync(handle, 2.5)
        .expect("lip sync above range");
    assert_eq!(backend.get_lip_sync(handle).expect("clamped high"), 1.0);
    backend
        .set_lip_sync(handle, -1.0)
        .expect("lip sync below range");
    assert_eq!(backend.get_lip_sync(handle).expect("clamped low"), 0.0);
    let restored = backend
        .render(handle, 0.0)
        .expect("restored frame")
        .geometry;
    assert_eq!(
        restored.vertices, baseline.vertices,
        "zero lip-sync restores rest geometry exactly"
    );

    // The analyzer supplies final weights, not levels to scale a second time.
    backend
        .set_visemes(handle, [1.0, 0.0, 0.0, 0.0, 0.0])
        .unwrap();
    let vowel = backend.render(handle, 0.0).unwrap().geometry;
    assert_eq!(vowel.vertices[0].x, -0.5);
    backend.set_visemes(handle, [0.0; 5]).unwrap();
    assert_eq!(
        backend.render(handle, 0.0).unwrap().geometry.vertices,
        baseline.vertices
    );

    backend.dispose(handle).expect("dispose");
    drop(backend);
    reclaim_state(state);
}

#[test]
fn emotion_roundtrips_kind_stamp_and_clamps_and_unknown_tag_keeps_previous_cue() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut backend, state) = make_backend(kind::MMD);
    let handle = load_vowel_model(&mut backend, dir.path());

    // Fresh model: empty cue.
    let (tag, kind, intensity, stamp) = backend.get_emotion(handle).expect("fresh emotion");
    assert_eq!((tag.as_str(), kind.as_str()), ("", ""));
    assert_eq!((intensity, stamp.seq, stamp.ts_ms), (0.0, 0, 0));

    // Trait view must agree with the inherent view, and only once: the
    // driver's get_emotion is what the C++ forwards to.
    let (ttag, ..) = RendererBackend::get_emotion(&mut backend, handle).expect("trait emotion");
    assert_eq!(ttag, "");

    // Tag/kind/stamp round-trip verbatim; intensity 2.5 clamps to 1.
    backend
        .set_emotion(
            handle,
            "happy",
            "custom-kind",
            2.5,
            CueStamp {
                seq: 41,
                ts_ms: 1700,
            },
        )
        .expect("emotion happy");
    let (tag, kind, intensity, stamp) = backend.get_emotion(handle).expect("emotion readback");
    assert_eq!(tag, "happy");
    assert_eq!(
        kind, "custom-kind",
        "kind comes back verbatim, never hardcoded"
    );
    assert_eq!(intensity, 1.0, "intensity clamps to [0,1]");
    assert_eq!((stamp.seq, stamp.ts_ms), (41, 1700));

    // Unknown tag fails loudly through the C++ wrapper prefix and leaves
    // the live cue readable: the failed call must not replace it.
    let err = err_string(
        backend
            .set_emotion(
                handle,
                "not-an-emotion",
                "custom-kind",
                1.0,
                CueStamp {
                    seq: 42,
                    ts_ms: 1800,
                },
            )
            .unwrap_err(),
    );
    assert!(
        err.contains("airi_render_set_emotion failed"),
        "unknown tag: {err}"
    );
    assert!(
        err.contains("unknown emotion tag"),
        "unknown tag detail: {err}"
    );
    let (tag2, _, _, stamp2) = backend
        .get_emotion(handle)
        .expect("previous cue after failure");
    assert_eq!(tag2, "happy", "failed cue must not replace the live one");
    assert_eq!(stamp2.seq, 41);

    // Empty tag is likewise an unknown tag, never a silent clear.
    let err = err_string(
        backend
            .set_emotion(
                handle,
                "",
                "custom-kind",
                1.0,
                CueStamp {
                    seq: 43,
                    ts_ms: 1900,
                },
            )
            .unwrap_err(),
    );
    assert!(err.contains("unknown emotion tag"), "empty tag: {err}");
    let (tag3, ..) = backend
        .get_emotion(handle)
        .expect("cue after empty-tag failure");
    assert_eq!(tag3, "happy");

    // A second valid cue replaces tag/kind/stamp wholesale; negative
    // intensity clamps to 0 through both the C++ table and the driver.
    backend
        .set_emotion(
            handle,
            "sad",
            "motion",
            -0.5,
            CueStamp {
                seq: 44,
                ts_ms: 2000,
            },
        )
        .expect("emotion sad");
    let (tag4, kind4, intensity4, stamp4) = backend.get_emotion(handle).expect("sad readback");
    assert_eq!((tag4.as_str(), kind4.as_str()), ("sad", "motion"));
    assert_eq!(intensity4, 0.0, "negative intensity clamps to 0");
    assert_eq!((stamp4.seq, stamp4.ts_ms), (44, 2000));

    backend.dispose(handle).expect("dispose");
    drop(backend);
    reclaim_state(state);
}

#[test]
fn emotion_cue_deforms_the_smile_morph_after_crossfade_frames() {
    // "happy" drives the Smile slot at 0.8; the morph offsets vertex 0 by
    // +0.5, so after the 0.4s crossfade vertex 0 sits near -1 + 0.4 = -0.6.
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let path = write_model(
        dir.path(),
        "smile.pmx",
        &build_pmx(&[("あ", "a"), ("笑い", "smile")]),
    );
    let (mut backend, state) = make_backend(kind::MMD);
    let handle = backend.load(&path).expect("smile model loads");

    let baseline = backend.render(handle, 0.0).expect("baseline").geometry;
    assert_eq!(baseline.vertices[0].x, -1.0);

    backend
        .set_emotion(
            handle,
            "happy",
            "emotion",
            1.0,
            CueStamp { seq: 7, ts_ms: 700 },
        )
        .expect("happy cue");
    let mut frame = baseline.clone();
    for _ in 0..60 {
        frame = backend
            .render(handle, 1.0 / 60.0)
            .expect("crossfade frame")
            .geometry;
    }
    let moved = frame.vertices[0].x;
    assert!(
        (moved - (-0.6)).abs() < 0.1,
        "smile crossfade should move vertex 0 toward -0.6, got {moved}"
    );
    assert_eq!(
        frame.vertices[1..],
        baseline.vertices[1..],
        "smile morph touches vertex 0 only"
    );

    backend.dispose(handle).expect("dispose");
    drop(backend);
    reclaim_state(state);
}

#[test]
fn ambient_phase_clamps_at_both_ends_through_public_api() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut backend, state) = make_backend(kind::MMD);
    let handle = load_vowel_model(&mut backend, dir.path());

    assert_eq!(
        backend.get_ambient_phase(handle).expect("fresh ambient"),
        0.0
    );
    backend
        .set_ambient_phase(handle, 0.25)
        .expect("ambient 0.25");
    assert_eq!(
        backend.get_ambient_phase(handle).expect("ambient readback"),
        0.25
    );
    backend
        .set_ambient_phase(handle, 7.0)
        .expect("ambient above range");
    assert_eq!(
        backend.get_ambient_phase(handle).expect("clamped high"),
        1.0
    );
    backend
        .set_ambient_phase(handle, -3.0)
        .expect("ambient below range");
    assert_eq!(backend.get_ambient_phase(handle).expect("clamped low"), 0.0);

    backend.dispose(handle).expect("dispose");
    drop(backend);
    reclaim_state(state);
}

#[test]
fn invalid_handle_fails_every_verb_with_exact_cpp_unknown_handle_text() {
    // Each verb's C++ branch sets "airi_mmd_<verb>: unknown handle" (rc 1);
    // the wrapper prefixes it. Pages/render carry their own wrapper text.
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut backend, state) = make_backend(kind::MMD);
    let handle = load_vowel_model(&mut backend, dir.path());
    let bogus = bogus_handle();
    assert_ne!(bogus.id, handle.id);

    let err = err_string(backend.pages(bogus).unwrap_err());
    assert!(
        err.contains("airi_mmd_pages: unknown handle"),
        "pages: {err}"
    );

    let err = err_string(backend.render(bogus, 0.0).unwrap_err());
    assert!(
        err.contains("airi_mmd_render: unknown handle"),
        "render: {err}"
    );

    let err = err_string(backend.set_lip_sync(bogus, 0.5).unwrap_err());
    assert!(
        err.contains("airi_render_set_lip_sync failed"),
        "lip: {err}"
    );
    assert!(
        err.contains("airi_mmd_set_lip_sync: unknown handle"),
        "lip detail: {err}"
    );

    let err = err_string(backend.set_ambient_phase(bogus, 0.5).unwrap_err());
    assert!(
        err.contains("airi_mmd_set_ambient_phase: unknown handle"),
        "ambient: {err}"
    );

    let err = err_string(
        backend
            .set_emotion(
                bogus,
                "happy",
                "emotion",
                1.0,
                CueStamp { seq: 1, ts_ms: 1 },
            )
            .unwrap_err(),
    );
    assert!(
        err.contains("airi_mmd_set_emotion: unknown handle"),
        "emotion: {err}"
    );

    let err = err_string(backend.set_options(bogus, "{}").unwrap_err());
    assert!(
        err.contains("airi_mmd_set_options: unknown handle"),
        "options: {err}"
    );

    let err = err_string(backend.get_lip_sync(bogus).unwrap_err());
    assert!(
        err.contains("airi_mmd_get_lip_sync: unknown handle"),
        "get lip: {err}"
    );

    let err = err_string(backend.get_emotion(bogus).unwrap_err());
    assert!(
        err.contains("airi_mmd_get_emotion: unknown handle"),
        "get emotion: {err}"
    );

    let err = err_string(backend.get_ambient_phase(bogus).unwrap_err());
    assert!(
        err.contains("airi_mmd_get_ambient_phase: unknown handle"),
        "get ambient: {err}"
    );

    // The live model is unaffected by all of the above.
    assert!(backend.pages(handle).is_ok());
    assert_eq!(backend.get_lip_sync(handle).expect("live lip"), 0.0);
    backend.dispose(handle).expect("dispose");
    drop(backend);
    reclaim_state(state);
}

#[test]
fn set_options_accepts_valid_empty_and_broken_json_on_live_model() {
    // airi_mmd_set_options forwards to the driver; only the idle flag is
    // dynamic, and this fixture has no companion VMD, so geometry must be
    // identical after every accepted options payload.
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut backend, state) = make_backend(kind::MMD);
    let handle = load_vowel_model(&mut backend, dir.path());

    let baseline = backend.render(handle, 0.0).expect("baseline").geometry;

    for options in [
        r#"{"mmdIdleAnimationEnabled":false}"#,
        r#"{"mmdIdleAnimationEnabled":true}"#,
        "{}",
        "",
        "{broken",
        r#"{"mmdRenderScale":0.5}"#,
    ] {
        backend
            .set_options(handle, options)
            .unwrap_or_else(|e| panic!("set_options {options:?} must succeed: {e}"));
    }
    let after = backend
        .render(handle, 0.0)
        .expect("frame after options")
        .geometry;
    assert_eq!(after.vertices, baseline.vertices);
    assert_eq!(after.indices, baseline.indices);
    assert_eq!(after.draws, baseline.draws);

    backend.dispose(handle).expect("dispose");
    drop(backend);
    reclaim_state(state);
}

#[test]
fn dispose_releases_exactly_once_is_idempotent_and_blocks_later_verbs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut backend, state) = make_backend(kind::MMD);
    let handle = load_vowel_model(&mut backend, dir.path());
    assert_eq!(minted(state), 2);

    backend.dispose(handle).expect("first dispose");
    assert_eq!(
        released_sorted(state),
        vec![1, 2],
        "dispose releases both minted textures"
    );

    // Second dispose (through both inherent and trait surfaces) and dispose
    // of a never-known id succeed without releasing anything again: the C++
    // branch is `return 0` when the id is absent from the model table.
    backend
        .dispose(handle)
        .expect("second dispose is idempotent");
    RendererBackend::dispose(&mut backend, handle).expect("trait dispose idempotent");
    backend
        .dispose(bogus_handle())
        .expect("unknown-handle dispose is a no-op success");
    assert_eq!(released_sorted(state), vec![1, 2], "no double release");

    // Every other verb now fails loudly against the dead handle.
    let err = err_string(backend.pages(handle).unwrap_err());
    assert!(
        err.contains("airi_mmd_pages: unknown handle"),
        "pages after dispose: {err}"
    );
    let err = err_string(backend.render(handle, 0.0).unwrap_err());
    assert!(
        err.contains("airi_mmd_render: unknown handle"),
        "render after dispose: {err}"
    );
    assert!(
        backend.set_lip_sync(handle, 0.5).is_err(),
        "set_lip_sync after dispose"
    );
    assert!(
        backend.set_ambient_phase(handle, 0.5).is_err(),
        "set_ambient_phase after dispose"
    );
    assert!(
        backend
            .set_emotion(handle, "happy", "emotion", 1.0, CueStamp::default())
            .is_err(),
        "set_emotion after dispose"
    );
    assert!(
        backend.set_options(handle, "{}").is_err(),
        "set_options after dispose"
    );
    assert!(
        backend.get_lip_sync(handle).is_err(),
        "get_lip_sync after dispose"
    );
    assert!(
        backend.get_emotion(handle).is_err(),
        "get_emotion after dispose"
    );
    assert!(
        backend.get_ambient_phase(handle).is_err(),
        "get_ambient_phase after dispose"
    );

    assert_eq!(
        released_sorted(state),
        vec![1, 2],
        "post-dispose verbs release nothing"
    );

    drop(backend);
    reclaim_state(state);
}

#[test]
fn two_models_on_one_backend_are_isolated() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut backend, state) = make_backend(kind::MMD);
    let first = load_vowel_model(&mut backend, dir.path());
    let second = load_vowel_model(&mut backend, dir.path());
    assert_ne!(first.id, second.id, "each load mints a distinct model id");
    assert_eq!(
        (first.texture_id, second.texture_id),
        (2, 4),
        "output textures minted per model"
    );
    assert_eq!(
        mint_sizes(state),
        vec![(2, 2), (512, 512), (2, 2), (512, 512)]
    );

    // Sinks are per-model: moving the first model's mouth leaves the second's.
    backend.set_lip_sync(first, 1.0).expect("first lip sync");
    backend
        .set_ambient_phase(second, 0.75)
        .expect("second ambient");
    assert_eq!(backend.get_lip_sync(first).expect("first lip"), 1.0);
    assert_eq!(backend.get_lip_sync(second).expect("second lip"), 0.0);
    assert_eq!(
        backend.get_ambient_phase(first).expect("first ambient"),
        0.0
    );
    assert_eq!(
        backend.get_ambient_phase(second).expect("second ambient"),
        0.75
    );

    // Disposing the first releases only its textures; the second still works.
    backend.dispose(first).expect("dispose first");
    assert_eq!(released_sorted(state), vec![1, 2]);
    let frame = backend
        .render(second, 0.0)
        .expect("second still renders")
        .geometry;
    assert_eq!(
        frame.vertices[0].x, -1.0,
        "second model unaffected by first model's lip-sync"
    );
    let pages = backend.pages(second).expect("second pages");
    assert_eq!(pages[1].name, "mmd-output");

    backend.dispose(second).expect("dispose second");
    assert_eq!(released_sorted(state), vec![1, 2, 3, 4]);
    drop(backend);
    reclaim_state(state);
}

#[test]
fn trait_load_returns_first_frame_and_kind() {
    // RendererBackend::load is the aligned per-driver shape: handle plus a
    // fully resolved first frame, without a separate render call.
    let dir = tempfile::tempdir().expect("temp dir");
    write_body_png(dir.path());
    let path = write_model(dir.path(), "model.pmx", &build_pmx(&[("あ", "a")]));
    let (mut backend, state) = make_backend(kind::MMD);

    assert_eq!(backend.kind(), anima_render::BackendKind::Mmd);
    let (handle, frame) = RendererBackend::load(&mut backend, &path).expect("trait load");
    assert_ne!(handle.id, 0);
    assert_eq!(frame.geometry.vertices.len(), 4);
    assert_eq!(frame.geometry.indices.len(), 3);
    assert_eq!(frame.geometry.draws.len(), 1);
    assert_eq!(frame.geometry.vertices[0].x, -1.0);

    let (handle2, frame2) =
        RendererBackend::load_with_options(&mut backend, &path, Some(r#"{"mmdRenderScale":0.5}"#))
            .expect("trait load_with_options");
    assert_ne!(handle2.id, handle.id);
    assert_eq!(frame2.geometry.vertices.len(), 4);
    let pages = backend.pages(handle2).expect("scaled pages");
    assert_eq!((pages[1].width, pages[1].height), (256, 256));

    backend.dispose(handle).expect("dispose first");
    backend.dispose(handle2).expect("dispose second");
    assert_eq!(released_sorted(state), vec![1, 2, 3, 4]);
    drop(backend);
    reclaim_state(state);
}

#[test]
fn backend_drop_releases_live_model_textures() {
    // airi_render_destroy reaches airi_mmd_shutdown, which destroys the
    // Rust renderer; its drop releases any still-live model's textures.
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut backend, state) = make_backend(kind::MMD);
    let handle = load_vowel_model(&mut backend, dir.path());
    assert_eq!(minted(state), 2);
    assert!(
        released_sorted(state).is_empty(),
        "nothing released while the model lives"
    );
    let _ = handle;

    drop(backend);
    assert_eq!(
        released_sorted(state),
        vec![1, 2],
        "destroy releases the live model's textures"
    );
    reclaim_state(state);
}
