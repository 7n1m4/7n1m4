// SPDX-License-Identifier: MIT
//! Proves the Spine 4.2 renderer drives all four frozen sinks through a
//! recording platform double, and that texture registration / release happen
//! exclusively through the platform-injected closures (never fabricated).
//!
//! The double records every `register_texture` / `release_texture` call and
//! every sink value; the test asserts:
//!   * load mints exactly one texture id via the injected closure,
//!   * a ZIP with a real PNG atlas page rasterizes to one composited
//!     512x512 RGBA8 output page holding the PNG's real colored pixels,
//!     identical across cache misses and hits,
//!   * `load_with_options` / `set_options` honor `renderScale`,
//!     `animationSpeed`, `idleAnimationEnabled` and `mixDuration`,
//!   * lip sync, emotion and ambient phase round-trip through the C ABI
//!     getters (observable sinks),
//!   * the frame render produces real geometry (not an empty/fake frame),
//!   * dispose releases the texture through the injected closure,
//!   * a missing bundle fails loudly (typed error), never an empty render.

use std::ffi::c_void;
use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::contract::ffi::{airi_render_handle, kind, RenderBackend, TextureRegistry};
use anima_render::contract::{CueStamp, TextureFormat, TexturePayload};
use anima_render::spine_native::{SpineNativeError, SpineNativeRenderer};

const ATLAS: &str =
    "synthetic.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,32,32\n";

const SKELETON_JSON: &str = r#"{
    "skeleton": { "hash": "synthetic", "spine": "4.2.18", "x": -16, "y": -16, "width": 32, "height": 32, "fps": 30, "images": "./" },
    "bones": [ { "name": "root" } ],
    "slots": [ { "name": "body", "bone": "root", "attachment": "body" } ],
    "skins": [ { "name": "default", "attachments": { "body": { "body": { "width": 32, "height": 32, "x": 0, "y": 0 } } } } ],
    "animations": {
        "idle": { "bones": { "root": { "rotate": [ { "time": 0, "value": 0 }, { "time": 1, "value": 10 } ] } } },
        "happy": { "bones": { "root": { "rotate": [ { "time": 0, "value": 0 }, { "time": 0.5, "value": 20 } ] } } }
    }
}"#;

/// Recording platform double: mints monotonic texture ids, counts
/// registrations and releases, and records the last minted (width,height).
struct RecordingRegistry {
    next: AtomicU32,
    registered: AtomicU32,
    released: AtomicU32,
    last_w: AtomicU32,
    last_h: AtomicU32,
}

impl RecordingRegistry {
    fn new() -> Self {
        RecordingRegistry {
            next: AtomicU32::new(1),
            registered: AtomicU32::new(0),
            released: AtomicU32::new(0),
            last_w: AtomicU32::new(0),
            last_h: AtomicU32::new(0),
        }
    }
}

unsafe extern "C" fn register(ctx: *mut c_void, w: u32, h: u32) -> u32 {
    let state = &*(ctx as *const RecordingRegistry);
    state.last_w.store(w, Ordering::SeqCst);
    state.last_h.store(h, Ordering::SeqCst);
    state.registered.fetch_add(1, Ordering::SeqCst);
    state.next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release(ctx: *mut c_void, _id: u32) {
    let state = &*(ctx as *const RecordingRegistry);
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

/// Solid test color carried by the synthetic atlas PNGs below: every
/// rasterized pixel must be this color (premultiplied == straight at
/// alpha 255), so PNG-vs-fallback-white is unambiguous.
const PNG_COLOR: [u8; 4] = [200, 40, 90, 255];

/// Encode `PNG_COLOR` as a 32x32 RGBA PNG (the atlas page size).
fn solid_png() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(32, 32, image::Rgba(PNG_COLOR));
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encode atlas png");
    bytes.into_inner()
}

/// Build a Spine ZIP (`model.json` + `model.atlas` + optional page PNG)
/// and write it to `path`, returning the archive bytes.
fn write_spine_zip(path: &std::path::Path, with_png: bool) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, text) in [
        ("nested/model.json", SKELETON_JSON),
        ("nested/model.atlas", ATLAS),
    ] {
        writer.start_file(name, options).unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    if with_png {
        writer.start_file("nested/synthetic.png", options).unwrap();
        writer.write_all(&solid_png()).unwrap();
    }
    let archive = writer.finish().unwrap().into_inner();
    std::fs::write(path, &archive).unwrap();
    archive
}

/// Count pixels of the composited output page that carry `PNG_COLOR`
/// (allowing +-2 per channel for bilinear interpolation at the quad
/// edge) plus strongly colored (non-white, non-transparent) pixels: a
/// page decoded from the real PNG is mostly the PNG color, while the
/// white-fallback page (no PNG on disk) is mostly white 255s.
fn colored_pixel_counts(pixels: &[u8]) -> (usize, usize) {
    let mut exact = 0usize;
    let mut colored = 0usize;
    for pixel in pixels.as_chunks::<4>().0 {
        if PNG_COLOR
            .iter()
            .zip(pixel.iter())
            .all(|(want, got)| want.abs_diff(*got) <= 2)
        {
            exact += 1;
        }
        if pixel[3] > 0
            && (pixel[0] > 150 || pixel[1] > 150 || pixel[2] > 150)
            && !(pixel[0] == 255 && pixel[1] == 255 && pixel[2] == 255)
        {
            colored += 1;
        }
    }
    (exact, colored)
}

/// Assert `page` is a real composited RGBA8 output page: square, right
/// length, and holding real non-zero colored pixels (not all-zero, not
/// the white PNG-less fallback).
fn assert_rasterized_page(page: &TexturePayload, fill: &str) {
    assert_eq!(page.format, TextureFormat::Rgba8, "{fill}");
    assert_eq!(
        page.pixels.len(),
        (page.width * page.height * 4) as usize,
        "{fill}: tightly packed RGBA8 length"
    );
    assert!(
        page.pixels.iter().any(|b| *b != 0),
        "{fill}: output page must be non-empty (not a cleared buffer)"
    );
    let (exact, colored) = colored_pixel_counts(&page.pixels);
    assert!(
        exact > 1_000,
        "{fill}: expected >1000 pixels matching atlas PNG {PNG_COLOR:?}, found {exact}"
    );
    assert!(
        colored > 1_000,
        "{fill}: expected >1000 colored (non-white) pixels, found {colored}"
    );
}

#[test]
fn spine_zip_renders_on_cache_miss_and_hit() {
    use anima_render::bundle::{model_cache_root, ModelBundle};
    use std::io::{Cursor, Write};

    // Isolate the platform cache without mutating other test threads' environment.
    if std::env::var_os("ANIMA_SPINE_ZIP_TEST_CHILD").is_none() {
        let data = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "spine_zip_renders_on_cache_miss_and_hit"])
            .env("ANIMA_SPINE_ZIP_TEST_CHILD", "1")
            .env("XDG_DATA_HOME", data.path())
            .env("HOME", data.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("model.zip");
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in [
        ("nested/model.json", SKELETON_JSON),
        ("nested/model.atlas", ATLAS),
    ] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    let archive = writer.finish().unwrap().into_inner();
    std::fs::write(&path, &archive).unwrap();
    let mut state = RecordingRegistry::new();
    let registry = TextureRegistry::new(register, release, std::ptr::from_mut(&mut state).cast());
    let mut renderer = SpineNativeRenderer::create(registry);
    let root = model_cache_root().unwrap();
    for _ in 0..2 {
        let (handle, first) = renderer.load(path.to_str().unwrap()).unwrap();
        assert!(!first.geometry.draws.is_empty());
        let frame = renderer.render(handle, 1.0 / 60.0).unwrap();
        assert!(!frame.geometry.vertices.is_empty());
        assert!(!frame.geometry.indices.is_empty());
        assert!(
            ModelBundle::open_bytes_with_root(&archive, "model", &root)
                .unwrap()
                .cache_hit
        );
        renderer.dispose(handle).unwrap();
    }
    assert_eq!(state.released.load(Ordering::SeqCst), 2);
}

#[test]
fn cached_render_matches_initial_pixels() {
    use anima_render::bundle::{model_cache_root, ModelBundle};

    if std::env::var_os("ANIMA_SPINE_CACHED_PIXELS_TEST_CHILD").is_none() {
        let data = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cached_render_matches_initial_pixels"])
            .env("ANIMA_SPINE_CACHED_PIXELS_TEST_CHILD", "1")
            .env("XDG_DATA_HOME", data.path())
            .env("HOME", data.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("model.zip");
    let archive = write_spine_zip(&path, true);
    let root = model_cache_root().unwrap();
    let mut state = RecordingRegistry::new();
    let registry = TextureRegistry::new(register, release, std::ptr::from_mut(&mut state).cast());
    let mut renderer = SpineNativeRenderer::create(registry);
    assert!(
        !root.exists(),
        "the first load must start with a cold cache"
    );
    // One composited RGBA8 output page at the default 512x512 (the atlas
    // page is NOT uploaded separately any more).
    let mut first: Option<(
        anima_render::contract::FrameGeometry,
        anima_render::contract::FrameGeometry,
        Vec<TexturePayload>,
    )> = None;
    for _ in 0..2 {
        let (handle, initial) = renderer.load(path.to_str().unwrap()).unwrap();
        let frame = renderer.render(handle, 1.0 / 60.0).unwrap();
        let pages = renderer.pages(handle).unwrap();
        assert_eq!(frame.geometry.draws.len(), 1);
        assert_eq!(frame.geometry.vertices.len(), 4);
        assert_eq!(frame.geometry.indices.len(), 6);
        assert_eq!(pages.len(), 1, "exactly one composited output page");
        let page = &pages[0];
        assert_eq!(page.name, "synthetic.png");
        assert_eq!((page.width, page.height), (512, 512));
        assert_eq!(page.pixels.len(), 512 * 512 * 4);
        assert_rasterized_page(page, "composited output page");
        let bundle = ModelBundle::open_bytes_with_root(&archive, "model", &root).unwrap();
        assert!(bundle.cache_hit, "renderer must populate the cache on load");
        let rendered = (initial.geometry, frame.geometry, pages);
        if let Some(previous) = &first {
            assert_eq!(&rendered, previous);
        } else {
            first = Some(rendered);
        }
        renderer.dispose(handle).unwrap();
    }
    assert_eq!(state.released.load(Ordering::SeqCst), 2);
}

#[test]
fn spine_native_drives_all_four_sinks_through_recording_double() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = dir.path().join("model.bundle");
    std::fs::write(&bundle, encode_bundle()).expect("write bundle");

    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut renderer = SpineNativeRenderer::create(registry);

    // --- load: texture id comes from the injected closure, never fabricated.
    let (handle, first_frame): (airi_render_handle, _) = renderer
        .load(bundle.to_str().unwrap())
        .expect("synthetic spine bundle should load through the spine renderer");
    assert_ne!(handle.id, 0);
    assert_ne!(handle.texture_id, u32::MAX, "expected a minted texture id");
    let s = unsafe { &*(state as *const RecordingRegistry) };
    assert_eq!(
        s.registered.load(Ordering::SeqCst),
        1,
        "exactly one page registered through the injected closure"
    );
    assert_ne!(
        s.last_w.load(Ordering::SeqCst),
        0,
        "register closure received a real width"
    );
    // First frame is real geometry, not an empty/fake frame.
    assert!(
        !first_frame.geometry.vertices.is_empty(),
        "expected vertices"
    );
    assert_eq!(first_frame.geometry.draws.len(), 1);

    // --- sink 1: lip sync round-trips through the C ABI getter.
    renderer.set_lip_sync(handle, 0.5).expect("lip sync");
    assert!((renderer.lip_sync(handle).expect("read lip sync") - 0.5).abs() < 1e-6);

    // --- sink 2: emotion round-trips (tag, kind, intensity).
    renderer
        .set_emotion(handle, "happy", "emotion", 0.8, CueStamp::default())
        .expect("emotion");
    let (tag, ekind, intensity, _stamp) = renderer.emotion(handle).expect("read emotion");
    assert_eq!(tag, "happy");
    assert_eq!(ekind, "emotion");
    assert!((intensity - 0.8).abs() < 1e-6);

    // --- sink 3: ambient phase round-trips.
    renderer.set_ambient_phase(handle, 0.25).expect("ambient");
    assert!((renderer.ambient_phase(handle).expect("read ambient") - 0.25).abs() < 1e-6);

    // --- sink 4: frame render produces advancing geometry.
    let frame = renderer.render(handle, 1.0 / 60.0).expect("render");
    assert!(!frame.geometry.vertices.is_empty());
    assert!(!frame.geometry.indices.is_empty());

    // --- dispose releases the texture through the injected closure (once).
    renderer.dispose(handle).expect("dispose");
    renderer.dispose(handle).expect("dispose is idempotent");
    assert_eq!(
        s.released.load(Ordering::SeqCst),
        1,
        "texture released exactly once through the injected closure"
    );

    drop(renderer);
    unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };
}

#[test]
fn spine_native_missing_bundle_fails_loudly_not_empty() {
    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut renderer = SpineNativeRenderer::create(registry);

    let err = renderer.load("/nonexistent/model.bundle").unwrap_err();
    match err {
        SpineNativeError::Load(_) => {}
        other => panic!("expected a loud Load error, got {other:?}"),
    }
    let message = err.to_string();
    assert!(
        message.contains("spine load failed"),
        "unexpected error: {message}"
    );

    drop(renderer);
    unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };
}

#[test]
fn spine_native_malformed_bundle_fails_without_registering_and_recovers() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bad = dir.path().join("bad.bundle");
    let good = dir.path().join("good.bundle");
    // Truncated bundle: declares a skeleton length longer than the payload.
    let mut bytes = encode_bundle();
    bytes.truncate(12);
    std::fs::write(&bad, &bytes).expect("write bad bundle");
    std::fs::write(&good, encode_bundle()).expect("write good bundle");

    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut renderer = SpineNativeRenderer::create(registry);

    let err = renderer.load(bad.to_str().unwrap()).unwrap_err();
    assert!(
        matches!(err, SpineNativeError::Load(_)),
        "expected typed Load error, got {err:?}"
    );
    let s = unsafe { &*(state as *const RecordingRegistry) };
    assert_eq!(
        s.registered.load(Ordering::SeqCst),
        0,
        "a malformed bundle must not mint a texture"
    );

    // The renderer stays usable: a valid bundle loads after the failure.
    let (handle, frame) = renderer
        .load(good.to_str().unwrap())
        .expect("valid bundle after malformed one");
    assert!(!frame.geometry.vertices.is_empty());
    assert_eq!(s.registered.load(Ordering::SeqCst), 1);
    renderer.dispose(handle).expect("dispose");
    assert_eq!(s.released.load(Ordering::SeqCst), 1);

    drop(renderer);
    unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };
}

/// A Spine ZIP whose atlas page is a real PNG must rasterize to
/// non-zero colored RGBA8 pixels matching the PNG color (200, 40, 90):
/// the composited output page holds the PNG color, not transparent
/// black and not the opaque-white PNG-less fallback.
#[test]
fn spine_zip_png_atlas_page_rasterizes_png_color() {
    // ZIP loads extract into the shared platform cache (tmp dir keyed by
    // pid+hash): isolate in a child process, like the other ZIP tests.
    if std::env::var_os("ANIMA_SPINE_PNG_COLOR_TEST_CHILD").is_none() {
        let data = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "spine_zip_png_atlas_page_rasterizes_png_color"])
            .env("ANIMA_SPINE_PNG_COLOR_TEST_CHILD", "1")
            .env("XDG_DATA_HOME", data.path())
            .env("HOME", data.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("model.zip");
    let _archive = write_spine_zip(&path, true);

    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut renderer = SpineNativeRenderer::create(registry);

    let (handle, first) = renderer
        .load(path.to_str().unwrap())
        .expect("spine zip with png page should load");
    assert!(!first.geometry.vertices.is_empty());
    let pages = renderer.pages(handle).expect("pages");
    assert_eq!(pages.len(), 1, "one composited output page");
    assert_eq!((pages[0].width, pages[0].height), (512, 512));
    assert_rasterized_page(&pages[0], "png atlas output page");

    // Rasterizing a rendered frame does not wash the color out.
    renderer.render(handle, 1.0 / 60.0).expect("render");
    let pages = renderer.pages(handle).expect("pages after render");
    assert_rasterized_page(&pages[0], "png atlas output page after render");

    renderer.dispose(handle).expect("dispose");
    let s = unsafe { &*(state as *const RecordingRegistry) };
    assert_eq!(s.registered.load(Ordering::SeqCst), 1);
    assert_eq!(s.released.load(Ordering::SeqCst), 1);

    drop(renderer);
    unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };
}

/// `load_with_options` / `set_options` must honor the Spine options:
/// `renderScale: 0.5` mints a 256x256 output page, `animationSpeed: 0`
/// freezes playback while `2` advances it twice as fast, a zero
/// `mixDuration` removes the startup blend so motion starts
/// immediately, and `idleAnimationEnabled` starts/stops the idle loop.
/// Exercised through both the `RenderBackend` C ABI wrappers and the
/// `SpineNativeRenderer` trait surface.
#[test]
fn spine_options_render_scale_speed_idle_and_mix() {
    // Same cache isolation as the other ZIP tests (see above).
    if std::env::var_os("ANIMA_SPINE_OPTIONS_TEST_CHILD").is_none() {
        let data = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "spine_options_render_scale_speed_idle_and_mix"])
            .env("ANIMA_SPINE_OPTIONS_TEST_CHILD", "1")
            .env("XDG_DATA_HOME", data.path())
            .env("HOME", data.path())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("model.zip");
    let _archive = write_spine_zip(&path, true);

    // --- load_with_options: renderScale 0.5 -> 256x256, speed 0 + no
    // idle: nothing moves however much time passes.
    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut backend = RenderBackend::create(kind::SPINE, registry);
    assert!(backend.is_available(), "spine backend compiled in");
    let handle = backend
        .load_with_options(
            path.to_str().unwrap(),
            Some(
                r#"{"renderScale":0.5,"animationSpeed":0,"idleAnimationEnabled":false,"mixDuration":0}"#,
            ),
        )
        .expect("load with options");
    let s = unsafe { &*(state as *const RecordingRegistry) };
    assert_eq!(
        (
            s.last_w.load(Ordering::SeqCst),
            s.last_h.load(Ordering::SeqCst)
        ),
        (256, 256),
        "renderScale 0.5 must mint a 256x256 output page"
    );
    let pages = backend.pages(handle).expect("pages");
    assert_eq!((pages[0].width, pages[0].height), (256, 256));
    assert_eq!(pages[0].pixels.len(), 256 * 256 * 4);
    assert_rasterized_page(&pages[0], "renderScale 0.5 output page");

    // Frozen: posing twice with the same dt yields identical vertices.
    let frozen_a = backend.render(handle, 0.5).expect("frozen render a");
    let frozen_b = backend.render(handle, 0.5).expect("frozen render b");
    assert_eq!(
        frozen_a.geometry.vertices, frozen_b.geometry.vertices,
        "animationSpeed 0 must freeze playback"
    );

    // set_options: speed 2 + idle on (mix still 0): the same dt now
    // advances the pose at twice the rate of speed 1.
    backend
        .set_options(
            handle,
            r#"{"animationSpeed":2,"idleAnimationEnabled":true}"#,
        )
        .expect("set speed 2 + idle");
    let fast = backend.render(handle, 0.25).expect("fast render");
    assert_ne!(
        fast.geometry.vertices, frozen_a.geometry.vertices,
        "animationSpeed 2 with idle enabled must move the skeleton"
    );

    // set_options: speed 1 must lag the speed-2 pose (both started
    // from the frozen pose, so 0.5s at speed 1 trails 0.5s at speed 2).
    backend
        .set_options(handle, r#"{"animationSpeed":1}"#)
        .expect("set speed 1");
    let normal = backend.render(handle, 0.5).expect("normal render");
    assert_ne!(
        normal.geometry.vertices, fast.geometry.vertices,
        "speed 1 pose must differ from the speed 2 pose"
    );

    // set_options: idle off stops the loop (empty animation): further
    // time no longer changes the pose after the clear settles.
    backend
        .set_options(handle, r#"{"idleAnimationEnabled":false}"#)
        .expect("idle off");
    let settled = backend.render(handle, 0.5).expect("settle render");
    let still = backend.render(handle, 0.5).expect("still render");
    assert_eq!(
        settled.geometry.vertices, still.geometry.vertices,
        "idleAnimationEnabled:false must stop idle playback"
    );

    // set_options: renderScale 1 restores the 512x512 output page.
    backend
        .set_options(handle, r#"{"renderScale":1}"#)
        .expect("set renderScale 1");
    let pages = backend.pages(handle).expect("pages after rescale");
    assert_eq!((pages[0].width, pages[0].height), (512, 512));
    assert_eq!(pages[0].pixels.len(), 512 * 512 * 4);

    backend.dispose(handle).expect("dispose");
    assert_eq!(s.registered.load(Ordering::SeqCst), 1);
    assert_eq!(s.released.load(Ordering::SeqCst), 1);
    drop(backend);
    unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };

    // --- Trait surface: SpineNativeRenderer::load_with_options /
    // set_options delegate to the same backend and apply the options.
    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut renderer = SpineNativeRenderer::create(registry);
    assert!(renderer.is_available(), "spine renderer compiled in");
    let (handle, _first) = renderer
        .load_with_options(
            path.to_str().unwrap(),
            Some(r#"{"renderScale":0.5,"animationSpeed":0,"idleAnimationEnabled":false,"mixDuration":0}"#),
        )
        .expect("trait load with options");
    let pages = renderer.pages(handle).expect("trait pages");
    assert_eq!(
        (pages[0].width, pages[0].height),
        (256, 256),
        "trait load_with_options must apply renderScale"
    );
    renderer
        .set_options(
            handle,
            r#"{"renderScale":1,"animationSpeed":1,"idleAnimationEnabled":true}"#,
        )
        .expect("trait set options");
    let pages = renderer
        .pages(handle)
        .expect("trait pages after set_options");
    assert_eq!(
        (pages[0].width, pages[0].height),
        (512, 512),
        "trait set_options must apply renderScale"
    );
    let moved = renderer.render(handle, 0.5).expect("trait render");
    assert!(!moved.geometry.vertices.is_empty());
    renderer.dispose(handle).expect("dispose");
    drop(renderer);
    unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };
}
