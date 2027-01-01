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
fn spine_zip_uses_only_the_requested_profile_cache_per_load() {
    let temp = tempfile::tempdir().unwrap();
    let archive = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/test-models/synthetic/synthetic.zip");
    let path = archive.to_str().unwrap();
    let mut state = RecordingRegistry::new();
    let registry = TextureRegistry::new(register, release, std::ptr::from_mut(&mut state).cast());
    let mut backend = RenderBackend::create(kind::SPINE, registry);
    let first = temp.path().join("first/model-cache");
    let second = temp.path().join("second/model-cache");
    let blocked = temp.path().join("not-a-directory");
    std::fs::write(&blocked, b"not a directory").unwrap();
    assert!(backend
        .load_with_options_in_cache(path, None, &blocked)
        .is_err());
    assert!(backend
        .load_with_options_in_cache(path, None, std::path::Path::new(""))
        .is_err());
    assert_eq!(state.registered.load(Ordering::SeqCst), 0);

    let mut pixels = Vec::new();
    for (load, root) in [&first, &second, &first, &first].into_iter().enumerate() {
        let handle = backend
            .load_with_options_in_cache(path, Some(r#"{"renderScale":0.5}"#), root)
            .unwrap();
        assert_eq!(
            backend.render_rgba_into(handle, 0.0, &mut pixels).unwrap(),
            (256, 256)
        );
        assert!(pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] > 0 && p[0] != p[2]));
        let mut entries = root.read_dir().unwrap();
        let extracted = entries.next().unwrap().unwrap().path();
        assert!(
            entries.next().is_none(),
            "session and atlas must share one extraction"
        );
        assert!(extracted.join("skeleton.json").is_file());
        assert!(extracted.join("synthetic.atlas").is_file());
        assert!(extracted.join("synthetic.png").is_file());
        assert!(extracted.join("manifest.json").is_file());
        assert!(extracted.join(".complete").is_file());
        let sentinel = extracted.join("reuse-probe");
        match load {
            0 => std::fs::write(sentinel, b"first profile").unwrap(),
            2 => {
                assert_eq!(std::fs::read(sentinel).unwrap(), b"first profile");
                std::fs::remove_file(extracted.join(".complete")).unwrap();
            }
            _ => assert!(!sentinel.exists()),
        }
        backend.dispose(handle).unwrap();
    }
    assert_eq!(state.released.load(Ordering::SeqCst), 4);
}

#[cfg(unix)]
#[test]
fn spine_zip_never_extracts_through_a_redirected_profile_directory() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("model.zip");
    let bytes = write_spine_zip(&archive, true);
    let path = archive.to_str().unwrap();
    let mut state = RecordingRegistry::new();
    let registry = TextureRegistry::new(register, release, std::ptr::from_mut(&mut state).cast());
    let mut backend = RenderBackend::create(kind::SPINE, registry);
    let other = temp.path().join("other");
    let root = temp.path().join("model-cache");
    std::fs::create_dir(&other).unwrap();
    std::os::unix::fs::symlink(&other, &root).unwrap();
    assert!(backend
        .load_with_options_in_cache(path, None, &root)
        .is_err());
    assert!(other.read_dir().unwrap().next().is_none());

    std::fs::remove_file(&root).unwrap();
    let bundle =
        anima_render::bundle::ModelBundle::open_bytes_with_root(&bytes, "model", &root).unwrap();
    let moved = other.join("moved");
    std::fs::rename(&bundle.root, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &bundle.root).unwrap();
    assert!(backend
        .load_with_options_in_cache(path, None, &root)
        .is_err());
    assert_eq!(state.registered.load(Ordering::SeqCst), 0);

    // A bad member invalidates the local entry, never the symlink target.
    std::fs::remove_file(&bundle.root).unwrap();
    std::fs::rename(&moved, &bundle.root).unwrap();
    let png = bundle.root.join("synthetic.png");
    let outside = other.join("outside.png");
    std::fs::write(&outside, b"unrelated").unwrap();
    std::fs::remove_file(&png).unwrap();
    std::os::unix::fs::symlink(&outside, &png).unwrap();
    let handle = backend
        .load_with_options_in_cache(path, None, &root)
        .unwrap();
    assert_rasterized_page(&backend.pages(handle).unwrap()[0], "repaired atlas");
    assert!(!png.is_symlink());
    assert_eq!(std::fs::read(outside).unwrap(), b"unrelated");
    backend.dispose(handle).unwrap();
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
    assert!(!root.try_exists().unwrap(), "expected a cold private cache");
    let mut snapshot = || {
        let (handle, first) = renderer.load(path.to_str().unwrap()).unwrap();
        assert!(!first.geometry.draws.is_empty());
        let frame = renderer.render(handle, 1.0 / 60.0).unwrap();
        assert!(!frame.geometry.vertices.is_empty());
        assert!(!frame.geometry.indices.is_empty());
        for geometry in [&first.geometry, &frame.geometry] {
            assert_eq!(geometry.vertices.len(), 4);
            assert_eq!(geometry.indices.len(), 6);
            assert_eq!(geometry.draws.len(), 1);
        }
        let pages = renderer.pages(handle).unwrap();
        assert_eq!(pages.len(), 1);
        let page = &pages[0];
        assert_eq!(page.name, "synthetic.png");
        assert_eq!(page.format, TextureFormat::Rgba8);
        assert_eq!((page.width, page.height), (512, 512));
        assert_eq!(page.pixels.len(), 512 * 512 * 4);
        let interior = (240 * 512 + 256) * 4;
        assert_eq!(&page.pixels[interior..interior + 4], &[255; 4]);
        assert_eq!(&page.pixels[..4], &[0; 4]);

        let bundle = ModelBundle::open_bytes_with_root(&archive, "model", &root).unwrap();
        assert!(bundle.cache_hit);
        assert!(bundle.find_first("png").is_none());
        assert!(!bundle.root.join("synthetic.png").try_exists().unwrap());
        renderer.dispose(handle).unwrap();
        (bundle.root, first.geometry, frame.geometry, pages)
    };
    let (original, initial, stepped, pages) = snapshot();

    let colored = write_spine_zip(&dir.path().join("neighbor.zip"), true);
    let neighbor = ModelBundle::open_bytes_with_root(&colored, "model", &root).unwrap();
    assert_ne!(neighbor.root, original);
    let png = neighbor.find_first("png").expect("colored atlas member");
    assert_eq!(png.extracted_path, neighbor.root.join("synthetic.png"));
    assert_eq!(neighbor.read_entry(png).unwrap(), solid_png());
    assert!(original.is_dir());

    let (reopened, warm_initial, warm_stepped, warm_pages) = snapshot();
    assert_eq!(reopened, original);
    assert_eq!(warm_initial, initial);
    assert_eq!(warm_stepped, stepped);
    assert!(warm_pages == pages, "cached fallback page changed");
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

/// Spawn this test binary in a child process with an isolated platform
/// cache when `marker` is unset; return true when this process is the
/// child (i.e. the caller must run the real body). Mirrors the
/// child-process isolation the ZIP tests above use for the shared
/// cache dir, except the env values are parameters so each new test
/// gets its own marker.
fn spine_test_child(marker: &str, test_name: &str) -> bool {
    if std::env::var_os(marker).is_some() {
        return true;
    }
    let data = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name])
        .env(marker, "1")
        .env("XDG_DATA_HOME", data.path())
        .env("HOME", data.path())
        .status()
        .unwrap();
    assert!(status.success(), "{test_name} child process failed");
    false
}

/// Bogus handle no backend table contains (id never minted).
fn bogus_handle() -> airi_render_handle {
    airi_render_handle {
        id: u64::MAX,
        texture_id: 0,
    }
}

/// Fresh recording-double spine renderer with one synthetic bundle
/// already loaded under `dir`; returns the renderer, its recording
/// state pointer, and the loaded handle.
fn loaded_bundle_renderer(
    dir: &tempfile::TempDir,
    file: &str,
) -> (SpineNativeRenderer, *mut c_void, airi_render_handle) {
    let bundle = dir.path().join(file);
    std::fs::write(&bundle, encode_bundle()).expect("write bundle");
    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut renderer = SpineNativeRenderer::create(registry);
    let (handle, _frame) = renderer
        .load(bundle.to_str().unwrap())
        .expect("synthetic bundle loads");
    (renderer, state, handle)
}

fn drop_recording_state(state: *mut c_void) {
    unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };
}

/// Partial `set_options` updates only the keys present: setting
/// `{"animationSpeed": 2.0}` must preserve the previously configured
/// `idleAnimationEnabled`, `mixDuration` (observable: the startup
/// blend still runs) and `renderScale`.
#[test]
fn spine_partial_set_options_preserves_untouched_keys() {
    if !spine_test_child(
        "ANIMA_SPINE_PARTIAL_OPTIONS_TEST_CHILD",
        "spine_partial_set_options_preserves_untouched_keys",
    ) {
        return;
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("model.zip");
    let _archive = write_spine_zip(&path, true);

    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut backend = RenderBackend::create(kind::SPINE, registry);
    // Configure everything at load: idle on, speed 0 (frozen), mix 0
    // (no startup blend), scale 0.5.
    let path = path.to_str().unwrap();
    let options =
        r#"{"renderScale":0.5,"animationSpeed":0,"idleAnimationEnabled":true,"mixDuration":0}"#;
    let handle = backend
        .load_with_options(path, Some(options))
        .expect("load with full options");
    let control = backend
        .load_with_options(path, Some(options))
        .expect("load control");
    let pages = backend.pages(handle).expect("pages at load");
    assert_eq!((pages[0].width, pages[0].height), (256, 256));

    // Frozen baseline (speed 0): two renders agree exactly.
    let frozen_a = backend.render(handle, 0.5).expect("frozen a");
    let frozen_b = backend.render(handle, 0.5).expect("frozen b");
    assert_eq!(frozen_a.geometry.vertices, frozen_b.geometry.vertices);
    for frozen in [&frozen_a, &frozen_b] {
        let expected = backend.render(control, 0.5).expect("frozen control");
        assert_eq!(frozen.geometry, expected.geometry);
    }

    // Partial update: only animationSpeed. renderScale is untouched,
    // so the output page stays 256x256.
    let speed = r#"{"animationSpeed":2.0}"#;
    for model in [handle, control] {
        backend
            .set_options(model, speed)
            .expect("partial set_options");
    }
    let pages = backend.pages(handle).expect("pages after partial update");
    assert_eq!(
        (pages[0].width, pages[0].height),
        (256, 256),
        "partial set_options must preserve renderScale"
    );

    // idleAnimationEnabled was true at load and untouched by the
    // partial update, so playback now advances (speed 2 over the
    // idle animation) instead of staying frozen.
    let advanced = backend.render(handle, 0.25).expect("advanced render");
    assert_ne!(
        advanced.geometry.vertices, frozen_a.geometry.vertices,
        "preserved idleAnimationEnabled=true lets the pose advance"
    );

    let matched = backend.render(control, 0.25).expect("advanced control");
    assert_eq!(advanced.geometry, matched.geometry);

    // Repeat only on the subject. Sample at 0.75s, before the 1s idle loop wraps.
    backend
        .set_options(handle, speed)
        .expect("repeat partial update");
    let expected = backend
        .render(control, 0.125)
        .expect("uninterrupted playback");
    let continued = backend.render(handle, 0.125).expect("render after repeat");
    assert!(!continued.geometry.vertices.is_empty());
    assert_ne!(continued.geometry.vertices, advanced.geometry.vertices);
    assert_ne!(continued.geometry.vertices, frozen_a.geometry.vertices);
    assert_eq!(continued.geometry, expected.geometry);
    let pages = backend.pages(handle).expect("pages after repeat");
    assert_eq!((pages[0].width, pages[0].height), (256, 256));

    backend.dispose(control).expect("dispose control");
    backend.dispose(handle).expect("dispose");
    drop(backend);
    drop_recording_state(state);
}

/// Malformed `options_json` fails soft: keys are simply absent, so
/// `load_with_options` keeps the defaults and `set_options` is a
/// no-op. Neither render nor load breaks.
#[test]
fn spine_malformed_options_fail_soft() {
    if !spine_test_child(
        "ANIMA_SPINE_MALFORMED_OPTIONS_TEST_CHILD",
        "spine_malformed_options_fail_soft",
    ) {
        return;
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut renderer, state, helper_handle) = loaded_bundle_renderer(&dir, "model.bundle");
    // The helper loaded a handle; dispose it before the real loads.
    renderer.dispose(helper_handle).expect("dispose helper");

    let path = dir.path().join("model.zip");
    let _archive = write_spine_zip(&path, true);

    // Malformed JSON at load: defaults apply (512x512 page).
    let path = path.to_str().unwrap();
    let (control, default_frame) = renderer.load(path).expect("default load");
    let (handle, frame) = renderer
        .load_with_options(path, Some("{not-json"))
        .expect("malformed options must not break load");
    assert!(!frame.geometry.vertices.is_empty());
    assert_eq!(frame.geometry, default_frame.geometry);
    let mut pages = renderer.pages(handle).expect("pages after malformed load");
    assert!(pages == renderer.pages(control).expect("default pages"));
    assert_rasterized_page(&pages[0], "malformed load");
    assert_eq!(
        (pages[0].width, pages[0].height),
        (512, 512),
        "malformed options keep the default renderScale"
    );

    for options in ["{not-json", "", "   "] {
        renderer.set_options(handle, options).expect("set options");
        assert!(
            renderer.pages(handle).expect("pages after update") == pages,
            "{options:?} changed the page before rendering"
        );

        // Compare the current pose and the next tick against untouched playback.
        for dt in [0.0, 1.0 / 60.0] {
            let expected = renderer.render(control, dt).expect("default render");
            let frame = renderer.render(handle, dt).expect("render after update");
            assert!(!frame.geometry.vertices.is_empty());
            assert_eq!(frame.geometry, expected.geometry, "{options:?}, dt={dt}");
            pages = renderer.pages(handle).expect("pages after render");
            assert_eq!((pages[0].width, pages[0].height), (512, 512));
            assert!(
                pages == renderer.pages(control).expect("default pages"),
                "page mismatch for {options:?}, dt={dt}"
            );
        }
    }

    renderer.dispose(control).expect("dispose control");
    renderer.dispose(handle).expect("dispose");
    drop(renderer);
    drop_recording_state(state);
}

/// An emotion tag with no matching animation is stored verbatim
/// (readback preserves tag/kind/intensity/stamp) and never crashes:
/// the shell's set-animation lookup no-ops on the unknown name.
#[test]
fn spine_unknown_emotion_tag_is_handled_cleanly() {
    if !spine_test_child(
        "ANIMA_SPINE_UNKNOWN_EMOTION_TEST_CHILD",
        "spine_unknown_emotion_tag_is_handled_cleanly",
    ) {
        return;
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut renderer, state, handle) = loaded_bundle_renderer(&dir, "model.bundle");
    let (control, _) = renderer
        .load(dir.path().join("model.bundle").to_str().unwrap())
        .expect("load control");
    // Start partway through idle so an unintended restart is observable.
    for model in [handle, control] {
        renderer.render(model, 0.125).expect("advance idle");
    }

    let stamp = CueStamp {
        seq: 42,
        ts_ms: 1_700_000_000_000,
    };
    renderer
        .set_emotion(handle, "nonexistent_tag", "emotion", 0.7, stamp)
        .expect("unknown emotion tag must not fail");

    // Readback preserves the stamp and the tag verbatim.
    let (tag, ekind, intensity, readback) = renderer.emotion(handle).expect("read emotion");
    assert_eq!(tag, "nonexistent_tag");
    assert_eq!(ekind, "emotion");
    assert!((intensity - 0.7).abs() < 1e-6);
    assert_eq!(readback, stamp);

    let frame = renderer
        .render(handle, 1.0 / 60.0)
        .expect("render after emotion");
    let idle = renderer.render(control, 1.0 / 60.0).expect("idle control");
    assert!(!frame.geometry.vertices.is_empty());
    assert_eq!(frame.geometry, idle.geometry, "unknown tag changed idle");

    // Sample happy halfway through its authored half-second rotation.
    renderer
        .set_emotion(handle, "happy", "emotion", 0.5, CueStamp::default())
        .expect("known emotion tag");
    let (tag, _, intensity, _) = renderer.emotion(handle).expect("read known emotion");
    assert_eq!(tag, "happy");
    assert!((intensity - 0.5).abs() < 1e-6);
    let happy = renderer.render(handle, 0.25).expect("render happy");
    let idle = renderer.render(control, 0.25).expect("continued idle");
    assert!(!happy.geometry.vertices.is_empty());
    assert!(!idle.geometry.vertices.is_empty());
    assert_ne!(happy.geometry.vertices, idle.geometry.vertices);

    renderer.dispose(control).expect("dispose control");
    renderer.dispose(handle).expect("dispose");
    drop(renderer);
    drop_recording_state(state);
}

/// Post-dispose and never-minted handles fail loudly (typed error,
/// unknown-handle diagnostic) on every mutating sink, while dispose
/// itself stays idempotent.
#[test]
fn spine_disposed_and_invalid_handles_error_cleanly() {
    if !spine_test_child(
        "ANIMA_SPINE_DISPOSED_HANDLE_TEST_CHILD",
        "spine_disposed_and_invalid_handles_error_cleanly",
    ) {
        return;
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut renderer, state, handle) = loaded_bundle_renderer(&dir, "model.bundle");

    renderer.dispose(handle).expect("dispose");
    // Dispose is idempotent, even on a disposed handle.
    renderer.dispose(handle).expect("dispose is idempotent");

    // Reload the same synthetic bundle on the same renderer. The replacement
    // must get a fresh live handle and keep its own state while the stale
    // handle is still rejected.
    let bundle = dir.path().join("model.bundle");
    let (replacement, first) = renderer
        .load(bundle.to_str().unwrap())
        .expect("reload synthetic bundle");
    assert_ne!(
        replacement.id, handle.id,
        "replacement must mint a distinct live handle"
    );
    assert!(
        !first.geometry.vertices.is_empty(),
        "replacement load must resolve nonempty geometry"
    );
    renderer
        .set_lip_sync(replacement, 0.35)
        .expect("set replacement lip sync");
    renderer
        .set_ambient_phase(replacement, 0.6)
        .expect("set replacement ambient phase");
    let stamp = CueStamp {
        seq: 7,
        ts_ms: 1_700_000_000_123,
    };
    renderer
        .set_emotion(replacement, "happy", "emotion", 0.75, stamp)
        .expect("set replacement emotion");

    // Every mutating call on the disposed handle errors (never
    // panics, never silently succeeds) while the replacement stays live.
    let err = renderer
        .set_options(handle, r#"{"animationSpeed":2}"#)
        .unwrap_err();
    assert!(
        err.to_string().contains("unknown handle"),
        "set_options on disposed handle: {err}"
    );
    let err = renderer.render(handle, 1.0 / 60.0).unwrap_err();
    assert!(
        err.to_string().contains("unknown handle"),
        "render on disposed handle: {err}"
    );
    let err = renderer.set_lip_sync(handle, 0.5).unwrap_err();
    assert!(
        err.to_string().contains("unknown handle"),
        "set_lip_sync on disposed handle: {err}"
    );
    let err = renderer
        .set_emotion(handle, "happy", "emotion", 0.5, CueStamp::default())
        .unwrap_err();
    assert!(
        err.to_string().contains("unknown handle"),
        "set_emotion on disposed handle: {err}"
    );
    let err = renderer.set_ambient_phase(handle, 0.25).unwrap_err();
    assert!(
        err.to_string().contains("unknown handle"),
        "set_ambient_phase on disposed handle: {err}"
    );

    // A never-minted handle behaves the same.
    let bogus = bogus_handle();
    assert!(renderer
        .set_options(bogus, r#"{"animationSpeed":2}"#)
        .is_err());
    assert!(renderer.render(bogus, 1.0 / 60.0).is_err());
    assert!(renderer.set_lip_sync(bogus, 0.5).is_err());
    assert!(renderer
        .set_emotion(bogus, "happy", "emotion", 0.5, CueStamp::default())
        .is_err());
    assert!(renderer.set_ambient_phase(bogus, 0.25).is_err());
    // Dispose of a never-minted handle is a silent no-op.
    renderer
        .dispose(bogus)
        .expect("dispose bogus is idempotent");

    // The replacement retains its exact cue readbacks after the stale and
    // bogus operations.
    assert!(
        (renderer
            .lip_sync(replacement)
            .expect("read replacement lip")
            - 0.35)
            .abs()
            < 1e-6
    );
    assert!(
        (renderer
            .ambient_phase(replacement)
            .expect("read replacement ambient")
            - 0.6)
            .abs()
            < 1e-6
    );
    let (tag, kind, intensity, readback) = renderer
        .emotion(replacement)
        .expect("read replacement emotion");
    assert_eq!(tag, "happy");
    assert_eq!(kind, "emotion");
    assert!((intensity - 0.75).abs() < 1e-6);
    assert_eq!(readback, stamp);

    // It still renders real geometry and stays registered after the old
    // handle is disposed again.
    let frame = renderer
        .render(replacement, 1.0 / 60.0)
        .expect("render replacement");
    assert!(!frame.geometry.vertices.is_empty());
    renderer
        .dispose(handle)
        .expect("stale dispose stays idempotent");
    let after_stale = renderer
        .render(replacement, 1.0 / 60.0)
        .expect("replacement remains registered");
    assert!(!after_stale.geometry.vertices.is_empty());
    assert!(
        (renderer
            .lip_sync(replacement)
            .expect("read replacement lip")
            - 0.35)
            .abs()
            < 1e-6
    );

    let counts = unsafe { &*(state as *const RecordingRegistry) };
    let registered = counts.registered.load(Ordering::SeqCst);
    let released_before = counts.released.load(Ordering::SeqCst);
    assert_eq!(registered, 2, "both loads must register one texture");
    assert_eq!(released_before, 1, "first handle releases one texture");

    renderer.dispose(replacement).expect("dispose replacement");
    assert_eq!(
        counts.released.load(Ordering::SeqCst),
        released_before + 1,
        "replacement disposal releases its own texture"
    );
    assert_eq!(
        counts.registered.load(Ordering::SeqCst),
        registered,
        "disposal must not register textures"
    );
    renderer
        .dispose(replacement)
        .expect("replacement dispose is idempotent");
    assert_eq!(
        counts.released.load(Ordering::SeqCst),
        released_before + 1,
        "repeated disposal must not release again"
    );

    drop(renderer);
    assert_eq!(
        counts.released.load(Ordering::SeqCst),
        counts.registered.load(Ordering::SeqCst),
        "backend drop leaves release totals equal to registration totals"
    );
    drop_recording_state(state);
}
