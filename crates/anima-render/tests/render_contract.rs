// SPDX-License-Identifier: MIT
//! End-to-end test of the frozen render/texture contract (C ABI + Rust wrapper).
//!
//! Builds a synthetic spine bundle fully in memory, registers a platform
//! texture registry that mints/releases ids, loads through `airi_render_load`,
//! renders frames, and verifies dispose releases the texture — with no GPU and
//! no disk assets beyond the one bundle file the contract reads.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::contract::{airi_render_handle, kind, CueStamp, RenderBackend, TextureRegistry};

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

/// Platform texture registry state: mints monotonic ids, counts releases.
struct RegistryState {
    next: AtomicU32,
    released: AtomicU32,
    last_w: AtomicU32,
    last_h: AtomicU32,
}

unsafe extern "C" fn register(ctx: *mut c_void, w: u32, h: u32) -> u32 {
    let state = &*(ctx as *const RegistryState);
    state.last_w.store(w, Ordering::SeqCst);
    state.last_h.store(h, Ordering::SeqCst);
    state.next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release(ctx: *mut c_void, _id: u32) {
    let state = &*(ctx as *const RegistryState);
    state.released.fetch_add(1, Ordering::SeqCst);
}

/// Encode the self-contained spine bundle the C ABI `load` decodes:
/// kind(1) | skel_is_binary(1) | skel_len(4 LE) | skel | atlas_len(4 LE) | atlas.
fn encode_bundle() -> Vec<u8> {
    let mut out = vec![kind::SPINE as u8, 0u8];
    out.extend_from_slice(&(SKELETON_JSON.len() as u32).to_le_bytes());
    out.extend_from_slice(SKELETON_JSON.as_bytes());
    out.extend_from_slice(&(ATLAS.len() as u32).to_le_bytes());
    out.extend_from_slice(ATLAS.as_bytes());
    out
}

/// Fresh backend + registry state for `kind`; reclaim the state box with
/// [`reclaim_state`] after dropping the backend.
fn make_backend(kind: i32) -> (RenderBackend, *mut RegistryState) {
    let state = Box::into_raw(Box::new(RegistryState {
        next: AtomicU32::new(1),
        released: AtomicU32::new(0),
        last_w: AtomicU32::new(0),
        last_h: AtomicU32::new(0),
    })) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    (
        RenderBackend::create(kind, registry),
        state as *mut RegistryState,
    )
}

fn reclaim_state(state: *mut RegistryState) {
    unsafe { drop(Box::from_raw(state)) };
}

/// Textures minted so far (`next` starts at 1 and only ever increments).
fn minted_count(state: *mut RegistryState) -> u32 {
    unsafe { &*state }.next.load(Ordering::SeqCst) - 1
}

fn released_count(state: *mut RegistryState) -> u32 {
    unsafe { &*state }.released.load(Ordering::SeqCst)
}

fn last_minted_size(state: *mut RegistryState) -> (u32, u32) {
    let state = unsafe { &*state };
    (
        state.last_w.load(Ordering::SeqCst),
        state.last_h.load(Ordering::SeqCst),
    )
}

/// Write the synthetic spine bundle into `dir` and return its path.
fn write_synthetic_bundle(dir: &std::path::Path) -> std::path::PathBuf {
    let bundle = dir.join("model.bundle");
    std::fs::write(&bundle, encode_bundle()).expect("write bundle");
    bundle
}

#[test]
fn contract_loads_renders_and_disposes_releasing_texture() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = dir.path().join("model.bundle");
    std::fs::write(&bundle, encode_bundle()).expect("write bundle");

    let state = Box::into_raw(Box::new(RegistryState {
        next: AtomicU32::new(1),
        released: AtomicU32::new(0),
        last_w: AtomicU32::new(0),
        last_h: AtomicU32::new(0),
    })) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);

    let mut backend = RenderBackend::create(kind::SPINE, registry);

    let handle: airi_render_handle = backend
        .load(bundle.to_str().unwrap())
        .expect("synthetic spine bundle should load through the contract");
    assert_ne!(handle.id, 0);
    // One page minted one texture id.
    assert_ne!(handle.texture_id, u32::MAX, "expected a minted texture id");

    let pages = backend.pages(handle).expect("pages");
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].name, "synthetic.png");

    let frame = backend.render(handle, 1.0 / 60.0).expect("render");
    assert!(!frame.geometry.vertices.is_empty(), "expected vertices");
    assert!(!frame.geometry.indices.is_empty());
    assert_eq!(frame.geometry.draws.len(), 2, "body + mouth slot");

    // The lip-sync weight must modulate the `mouth` slot's draw alpha, not
    // just land in a getter. The frozen load path has to wire the slot name
    // into the native Spine session for this to happen.
    backend.set_lip_sync(handle, 0.5).expect("lip sync");
    let spoken = backend.render(handle, 0.0).expect("spoken frame");
    let alphas: Vec<f32> = spoken.geometry.draws.iter().map(|d| d.alpha).collect();
    assert!(
        alphas.iter().any(|a| (*a - 0.5).abs() < 1e-5),
        "no mouth draw was modulated by lip sync: {alphas:?}"
    );
    assert!(
        alphas.iter().any(|a| (*a - 1.0).abs() < 1e-5),
        "the body draw must stay opaque: {alphas:?}"
    );
    backend
        .set_emotion(handle, "happy", "emotion", 0.8, CueStamp::default())
        .expect("emotion");
    backend.set_ambient_phase(handle, 0.25).expect("ambient");

    backend.dispose(handle).expect("dispose");
    // Idempotent: a second dispose is a no-op success.
    backend.dispose(handle).expect("dispose is idempotent");
    let raw = state as *mut RegistryState;
    let s = unsafe { &*raw };
    assert_eq!(
        s.released.load(Ordering::SeqCst),
        1,
        "texture released once"
    );

    drop(backend);
    unsafe { drop(Box::from_raw(raw)) };
}

#[test]
fn two_frames_release_resources_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = dir.path().join("model.bundle");
    std::fs::write(&bundle, encode_bundle()).expect("write bundle");

    let state = Box::into_raw(Box::new(RegistryState {
        next: AtomicU32::new(1),
        released: AtomicU32::new(0),
        last_w: AtomicU32::new(0),
        last_h: AtomicU32::new(0),
    })) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut backend = RenderBackend::create(kind::SPINE, registry);
    let handle: airi_render_handle = backend
        .load(bundle.to_str().unwrap())
        .expect("synthetic spine bundle should load through the contract");
    assert_ne!(handle.id, 0);
    assert_ne!(handle.texture_id, u32::MAX);

    for _ in 0..2 {
        let frame = backend.render(handle, 1.0 / 60.0).expect("render");
        assert!(!frame.geometry.vertices.is_empty());
        assert!(!frame.geometry.indices.is_empty());
        assert_eq!(frame.geometry.draws.len(), 2);
    }

    backend.dispose(handle).expect("dispose");
    backend.dispose(handle).expect("dispose is idempotent");
    let raw = state as *mut RegistryState;
    let s = unsafe { &*raw };
    assert_eq!(
        s.released.load(Ordering::SeqCst),
        1,
        "texture released once"
    );

    drop(backend);
    unsafe { drop(Box::from_raw(raw)) };
}

#[test]
fn contract_rejects_a_backend_kind_without_a_native_renderer_loudly() {
    // Live2D is reserved: its compiled backend fails loudly with "Cubism Core
    // not present" instead of an empty frame. VRM, Spine and MMD have native
    // backends and are covered by vrm_native_test / spine_native_test /
    // mmd_native_test / the test above.
    let probe = Box::into_raw(Box::new(RegistryState {
        next: AtomicU32::new(1),
        released: AtomicU32::new(0),
        last_w: AtomicU32::new(0),
        last_h: AtomicU32::new(0),
    })) as *mut c_void;
    let registry = TextureRegistry::new(register, release, probe);
    let mut backend = RenderBackend::create(kind::LIVE2D, registry);
    let err = backend.load("/nonexistent").unwrap_err().to_string();
    assert!(err.contains("Cubism Core not present"), "unexpected: {err}");
    drop(backend);
    unsafe { drop(Box::from_raw(probe as *mut RegistryState)) };
}

#[test]
fn is_available_reports_every_kind() {
    for (name, kind) in [
        ("VRM", kind::VRM),
        ("SPINE", kind::SPINE),
        ("MMD", kind::MMD),
    ] {
        let (backend, state) = make_backend(kind);
        assert!(
            backend.is_available(),
            "{name} native renderer must be compiled in"
        );
        drop(backend);
        reclaim_state(state);
    }

    let (backend, state) = make_backend(99);
    assert!(
        !backend.is_available(),
        "unknown kind 99 must report unavailable"
    );
    drop(backend);
    reclaim_state(state);

    // Live2D needs a Cubism Core. Force the unset path (empty candidates +
    // bundled lookup disabled); `resolve()` re-reads the env on every call.
    // Other tests in this binary only assert Live2D failure, which an empty
    // Core path reinforces, so the mutation cannot flip them green to red.
    let keys = [
        "AIRI_CUBISM_CORE_LIB",
        "AIRI_CUBISM_NATIVE_DIR",
        "AIRI_CUBISM_DISABLE_BUNDLED_LOOKUP",
    ];
    let saved: Vec<Option<std::ffi::OsString>> = keys.iter().map(std::env::var_os).collect();
    std::env::set_var("AIRI_CUBISM_CORE_LIB", "");
    std::env::set_var("AIRI_CUBISM_NATIVE_DIR", "");
    std::env::set_var("AIRI_CUBISM_DISABLE_BUNDLED_LOOKUP", "1");
    let (backend, state) = make_backend(kind::LIVE2D);
    let available = backend.is_available();
    drop(backend);
    reclaim_state(state);
    for (key, value) in keys.iter().zip(saved) {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
    assert!(
        !available,
        "Live2D without a Cubism Core must report unavailable"
    );
}

#[test]
fn spine_load_with_options_variants_mint_expected_page_sizes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_synthetic_bundle(dir.path());
    let path = bundle.to_str().unwrap();
    // (options, minted output edge, why)
    let cases: [(Option<&str>, u32, &str); 4] = [
        (None, 512, "None options keep the default 512x512 page"),
        (Some(""), 512, "empty options keep the default 512x512 page"),
        (
            Some("{broken"),
            512,
            "malformed options are treated as absent (default 512x512)",
        ),
        (
            Some(r#"{"renderScale":0.5}"#),
            256,
            "renderScale 0.5 mints a 256x256 page",
        ),
    ];
    for (options, edge, why) in cases {
        let (mut backend, state) = make_backend(kind::SPINE);
        let handle = backend
            .load_with_options(path, options)
            .expect("spine load_with_options");
        assert_eq!(last_minted_size(state), (edge, edge), "{why} (minted)");
        let pages = backend.pages(handle).expect("pages");
        assert_eq!(pages.len(), 1, "{why}");
        assert_eq!(
            (pages[0].width, pages[0].height),
            (edge, edge),
            "{why} (pages)"
        );
        assert_eq!(
            pages[0].pixels.len(),
            (edge as usize) * (edge as usize) * 4,
            "{why} (pixels)"
        );
        backend.dispose(handle).expect("dispose");
        assert_eq!(minted_count(state), 1, "{why}");
        assert_eq!(released_count(state), 1, "{why}");
        drop(backend);
        reclaim_state(state);
    }
}

#[test]
fn set_options_valid_handle_ok_invalid_handle_errors_loudly() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_synthetic_bundle(dir.path());
    let (mut backend, state) = make_backend(kind::SPINE);
    let handle = backend.load(bundle.to_str().unwrap()).expect("load");
    backend
        .set_options(handle, r#"{"renderScale":0.5}"#)
        .expect("set_options on a valid Spine handle");
    let pages = backend.pages(handle).expect("pages after set_options");
    assert_eq!(
        (pages[0].width, pages[0].height),
        (256, 256),
        "set_options renderScale must resize the output page"
    );

    let bogus = airi_render_handle {
        id: 999999,
        texture_id: 0,
    };
    let err = backend
        .set_options(bogus, r#"{"renderScale":0.5}"#)
        .unwrap_err()
        .to_string();
    assert!(err.contains("unknown handle"), "unexpected error: {err}");

    backend.dispose(handle).expect("dispose");
    drop(backend);
    reclaim_state(state);

    // VRM validates the handle the same way (its options are a no-op once
    // the handle checks out; see the fixture test below).
    let (mut vrm, vrm_state) = make_backend(kind::VRM);
    assert!(
        vrm.set_options(bogus, "{}").is_err(),
        "VRM set_options must reject an unknown handle"
    );
    drop(vrm);
    reclaim_state(vrm_state);
}

#[test]
fn post_dispose_calls_fail_loudly_dispose_stays_idempotent() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_synthetic_bundle(dir.path());
    let (mut backend, state) = make_backend(kind::SPINE);
    let handle = backend.load(bundle.to_str().unwrap()).expect("load");

    backend.dispose(handle).expect("first dispose");
    assert_eq!(
        released_count(state),
        1,
        "dispose releases the texture once"
    );

    // Every other verb on the disposed handle must fail loudly, never a
    // silent success against freed native state.
    let err = backend.render(handle, 1.0 / 60.0).unwrap_err().to_string();
    assert!(err.contains("unknown handle"), "render: {err}");
    assert!(backend.pages(handle).is_err(), "pages after dispose");
    assert!(
        backend.set_lip_sync(handle, 0.5).is_err(),
        "set_lip_sync after dispose"
    );
    assert!(
        backend
            .set_emotion(handle, "happy", "emotion", 0.8, CueStamp::default())
            .is_err(),
        "set_emotion after dispose"
    );
    assert!(
        backend.set_ambient_phase(handle, 0.25).is_err(),
        "set_ambient_phase after dispose"
    );
    assert!(
        backend
            .set_options(handle, r#"{"renderScale":0.5}"#)
            .is_err(),
        "set_options after dispose"
    );

    // Dispose itself stays idempotent and must not double-release.
    backend
        .dispose(handle)
        .expect("second dispose is idempotent");
    assert_eq!(released_count(state), 1, "no double release");

    drop(backend);
    reclaim_state(state);
}

#[test]
fn failed_loads_mint_and_leak_no_textures() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut backend, state) = make_backend(kind::SPINE);

    // Nonexistent path.
    assert!(
        backend
            .load("/nonexistent/airi-render-contract/missing.bundle")
            .is_err(),
        "nonexistent bundle must fail loudly"
    );
    assert_eq!(minted_count(state), 0, "nonexistent load minted a texture");
    assert_eq!(released_count(state), 0);

    // Garbage bytes (not a bundle at all).
    let garbage = dir.path().join("garbage.bundle");
    std::fs::write(&garbage, b"this is not a bundle").expect("write garbage");
    assert!(backend.load(garbage.to_str().unwrap()).is_err());
    assert_eq!(minted_count(state), 0, "garbage load minted a texture");

    // Truncated bundle (header claims a skeleton the file does not hold).
    let mut truncated = encode_bundle();
    truncated.truncate(16);
    let corrupt = dir.path().join("truncated.bundle");
    std::fs::write(&corrupt, &truncated).expect("write truncated bundle");
    assert!(
        backend.load(corrupt.to_str().unwrap()).is_err(),
        "truncated bundle must fail loudly"
    );
    assert_eq!(
        minted_count(state),
        released_count(state),
        "failed loads must not leak textures"
    );
    assert_eq!(minted_count(state), 0);

    // The backend stays usable: a valid bundle loads and disposes cleanly.
    let good = write_synthetic_bundle(dir.path());
    let handle = backend.load(good.to_str().unwrap()).expect("valid load");
    backend.dispose(handle).expect("dispose");
    assert_eq!(minted_count(state), 1);
    assert_eq!(released_count(state), 1);

    drop(backend);
    reclaim_state(state);
}

#[test]
fn vrm_set_options_on_loaded_model_is_ok_noop() {
    mod minimal_vrm {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/minimal_vrm.rs"
        ));
    }

    let fixture = minimal_vrm::expression_fixture();
    let (mut backend, state) = make_backend(kind::VRM);
    let handle = backend
        .load(fixture.path().to_str().unwrap())
        .expect("synthetic VRM fixture should load");
    let mut baseline = Vec::new();
    let size = backend
        .render_rgba_into(handle, 0.0, &mut baseline)
        .expect("render before setting options");
    assert_eq!(size, (512, 512));
    assert_eq!(baseline.len(), 512 * 512 * 4);
    // The fitted triangle covers the lower-left half, below the diagonal.
    assert_eq!(baseline[(384 * 512 + 128) * 4 + 3], 255);
    assert_eq!(baseline[(128 * 512 + 384) * 4 + 3], 0);
    let minted = minted_count(state);
    assert!(minted >= 1, "VRM load mints output textures");
    assert_eq!(released_count(state), 0);

    let mut output = Vec::new();
    for options in [r#"{"renderScale":0.5}"#, ""] {
        backend
            .set_options(handle, options)
            .expect("VRM accepts unsupported options on a live handle");
        output.clear();
        let updated = backend
            .render_rgba_into(handle, 0.0, &mut output)
            .expect("render after setting options");
        assert_eq!(updated, size, "options: {options:?}");
        assert!(output == baseline, "VRM pixels changed for {options:?}");
        assert_eq!(minted_count(state), minted);
        assert_eq!(released_count(state), 0);
    }
    backend.dispose(handle).expect("dispose VRM");
    backend.dispose(handle).expect("VRM dispose is idempotent");
    assert_eq!(minted_count(state), minted);
    assert_eq!(
        minted,
        released_count(state),
        "VRM dispose must release every minted texture exactly once"
    );
    drop(backend);
    reclaim_state(state);
}

#[test]
fn try_create_loads_and_decodes_rgba8_pages() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = write_synthetic_bundle(dir.path());
    let rgba = [37, 109, 211, 255];
    image::RgbaImage::from_pixel(32, 32, image::Rgba(rgba))
        .save(dir.path().join("synthetic.png"))
        .expect("write synthetic atlas page");
    let state = Box::into_raw(Box::new(RegistryState {
        next: AtomicU32::new(1),
        released: AtomicU32::new(0),
        last_w: AtomicU32::new(0),
        last_h: AtomicU32::new(0),
    })) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);

    let mut backend =
        RenderBackend::try_create(kind::SPINE, registry).expect("try_create spine backend");
    let handle = backend.load(bundle.to_str().unwrap()).expect("load");
    let pages = backend.pages(handle).expect("pages");
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].format, anima_render::TextureFormat::Rgba8);
    let page = &pages[0];
    assert_eq!(page.name, "synthetic.png");
    assert_eq!((page.width, page.height), (512, 512));
    assert!(page.premultiplied_alpha);
    let (width, height) = (page.width as usize, page.height as usize);
    assert_eq!(page.pixels.len(), width * height * 4);
    let center = (height / 2 * width + width / 2) * 4;
    assert_eq!(&page.pixels[center..center + 4], &rgba);

    backend.dispose(handle).expect("dispose");
    drop(backend);
    reclaim_state(state as *mut RegistryState);
}
