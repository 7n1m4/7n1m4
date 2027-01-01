// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `anima_render`'s Spine session
//! lifecycle, the CPU rasterizer's buffer invariants, and invalid asset /
//! handle error handling.
//!
//! Public surface only: the `anima_spine_load_zip` C ABI shim, the
//! `anima_spine_raster_*` C ABI, and the `RenderBackend` API
//! (`load_with_options`, `set_options`, `pages`, `render`, `dispose`).
//! No private internals are referenced; `src/` is never modified.
//!
//! Test-local helpers: a ZIP builder, a synthetic Spine 4.2 JSON skeleton +
//! atlas text, a PNG encoder, a recording `TextureRegistry` that counts
//! platform texture mints/releases, and a real shell session guard
//! (`airi_spine_create`/`airi_spine_destroy`, declared in
//! `cpp/spine_shell.h`) for the `anima_spine_load_zip` success path.

use std::ffi::{c_char, c_int, c_void, CString};
use std::io::{Cursor, Write};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::{
    contract::ffi::{airi_render_handle, RenderBackend, TextureRegistry},
    spine::session::{airi_spine_session, anima_spine_load_zip},
    spine_native::raster::{
        anima_spine_raster_create_from_dir, anima_spine_raster_create_from_zip,
        anima_spine_raster_destroy, anima_spine_raster_output, anima_spine_raster_render,
        anima_spine_raster_set_render_scale, AnimaSpineRaster, SpineRasterDraw, SpineRasterVertex,
    },
    TextureFormat, TexturePayload,
};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Shared fixtures
// ---------------------------------------------------------------------------

const SKELETON_JSON: &str = r#"{
  "skeleton": { "hash": "synthetic", "spine": "4.2.18", "x": -16, "y": -16, "width": 32, "height": 32, "fps": 30, "images": "./" },
  "bones": [ { "name": "root" } ],
  "slots": [ { "name": "body", "bone": "root", "attachment": "body" } ],
  "skins": [ { "name": "default", "attachments": { "body": { "body": { "width": 32, "height": 32, "x": 0, "y": 0 } } } } ],
  "animations": { "idle": { "bones": { "root": { "rotate": [ { "time": 0, "value": 0 }, { "time": 1, "value": 10 } ] } } } }
}"#;

/// Atlas page name (basename match pairs it with the ZIP texture entry).
const PAGE_NAME: &str = "page.png";

/// Atlas text referencing `PAGE_NAME`; the rasterizer decodes that page out
/// of the ZIP when the page bytes are present.
const ATLAS: &str =
    "page.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,32,32\n";

/// Solid color carried by the synthetic atlas page: every rasterized pixel
/// must be this color (premultiplied == straight at alpha 255), so a decoded
/// page is unambiguous against the white fallback.
const PNG_COLOR: [u8; 4] = [200, 40, 90, 255];

/// Build a ZIP archive in memory from `(name, bytes)` entries.
fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            writer.start_file(*name, options).expect("start zip member");
            writer.write_all(data).expect("write zip member");
        }
        writer.finish().expect("finish zip");
    }
    buf.into_inner()
}

/// Encode `pixel` as a solid RGBA PNG for the atlas page.
fn png_bytes(width: u32, height: u32, pixel: [u8; 4]) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba(pixel))
        .write_to(&mut buf, image::ImageFormat::Png)
        .expect("encode png");
    buf.into_inner()
}

/// ZIP with `model.json`, `model.atlas` and the decoded page, in a non-sorted
/// member order so page order comes from the atlas text, not the archive.
///
/// `salt` is folded into the skeleton JSON's `hash` field: the bundle layer
/// keys its on-disk cache by the archive bytes, so a per-test salt keeps
/// parallel tests from sharing one extraction directory (which would race on
/// the same temp sibling and yield spurious "No such file or directory"
/// errors). The load result is identical for any salt.
fn zip_with_png(salt: &str) -> Vec<u8> {
    let skeleton = SKELETON_JSON.replace(
        "\"hash\": \"synthetic\"",
        &format!("\"hash\": \"synthetic-{salt}\""),
    );
    build_zip(&[
        (PAGE_NAME, &png_bytes(32, 32, PNG_COLOR)),
        ("model.atlas", ATLAS.as_bytes()),
        ("model.json", skeleton.as_bytes()),
    ])
}

/// Write the bundle plus the page PNG it references into `root`, and return
/// the ZIP path.
///
/// The rasterizer's `create_from_zip` extracts the archive to the cache dir
/// and resolves page files relative to the archive path; an on-disk asset
/// package keeps the page beside the archive, so mirror that layout here.
fn write_zip_with_png(root: &Path, name: &str, salt: &str) -> std::path::PathBuf {
    let zip = zip_with_png(salt);
    let path = write_bundle(root, name, &zip);
    let page = root.join(PAGE_NAME);
    std::fs::write(&page, png_bytes(32, 32, PNG_COLOR)).expect("write page png");
    path
}

/// Write `bytes` to `root/<name>` and return the path.
///
/// The bundle layer extracts into
/// `<data>/airi-slint/model-cache/<slug>-<hash>`, so each test must pass a
/// distinct name: parallel tests sharing one slug/hash would collide on the
/// same temp directory, and one test's cached extract would poison another's.
fn write_bundle(root: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = root.join(name);
    std::fs::write(&path, bytes).expect("write bundle");
    path
}

// ---------------------------------------------------------------------------
// Raw spine C ABI: real session + error buffer helpers
// ---------------------------------------------------------------------------

// The shell owns a real session: `anima_spine_load_zip` writes the load
// result into it on success, so the positive path needs one created by the
// shell rather than a fake pointer.
extern "C" {
    fn airi_spine_create() -> *mut airi_spine_session;
    fn airi_spine_destroy(session: *mut airi_spine_session);
}

/// A real, owned shell session, destroyed on drop.
struct ShellSession {
    ptr: *mut airi_spine_session,
}

impl ShellSession {
    fn new() -> Self {
        let ptr = unsafe { airi_spine_create() };
        assert!(!ptr.is_null(), "airi_spine_create returned null");
        ShellSession { ptr }
    }

    /// The raw handle, for calls that take `*mut airi_spine_session`.
    fn as_ptr(&self) -> *mut airi_spine_session {
        self.ptr
    }
}

impl Drop for ShellSession {
    fn drop(&mut self) {
        unsafe { airi_spine_destroy(self.ptr) };
    }
}

/// NUL-terminated slice view of a raw error buffer, for assertions.
fn error_text(buf: &[c_char]) -> String {
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    buf[..end].iter().map(|b| *b as u8 as char).collect()
}

/// Invoke `anima_spine_load_zip` and return `(rc, error_text)`.
fn load_zip(
    session: &ShellSession,
    path: *const c_char,
    zip: *const u8,
    zip_len: usize,
    error_cap: usize,
) -> (c_int, String) {
    let mut error = vec![0 as c_char; error_cap];
    let rc = unsafe {
        anima_spine_load_zip(
            session.as_ptr(),
            path,
            zip,
            zip_len,
            error.as_mut_ptr(),
            error_cap,
        )
    };
    (rc, error_text(&error))
}

// ---------------------------------------------------------------------------
// CPU rasterizer helpers
// ---------------------------------------------------------------------------

/// `(width, pixels)` of the live rasterizer output, with layout invariants
/// checked: square, tightly packed premultiplied RGBA8.
fn output(raster: *mut AnimaSpineRaster) -> (u32, Vec<u8>) {
    let mut w = 0u32;
    let mut h = 0u32;
    let mut pixels_ptr: *const u8 = ptr::null_mut();
    let mut len = 0usize;
    assert_eq!(
        unsafe {
            anima_spine_raster_output(
                raster as *const AnimaSpineRaster,
                &mut w,
                &mut h,
                &mut pixels_ptr,
                &mut len,
            )
        },
        0,
        "output should succeed on a live raster"
    );
    assert_eq!(w, h, "output is square");
    let pixels = unsafe { std::slice::from_raw_parts(pixels_ptr, len).to_vec() };
    assert_eq!(
        pixels.len(),
        (w as usize) * (w as usize) * 4,
        "tightly packed RGBA8"
    );
    (w, pixels)
}

fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let o = ((y * width + x) * 4) as usize;
    [pixels[o], pixels[o + 1], pixels[o + 2], pixels[o + 3]]
}

/// A large right triangle covering the bottom-left half of the output, in
/// spine world space (y-up, so world y = +10 maps to the top rows).
fn cover_triangle() -> ([SpineRasterVertex; 3], [u32; 3], [SpineRasterDraw; 1]) {
    let vertices = [
        SpineRasterVertex {
            x: -10.0,
            y: -10.0,
            z: 0.0,
            u: 0.0,
            v: 0.0,
        },
        SpineRasterVertex {
            x: 10.0,
            y: -10.0,
            z: 0.0,
            u: 1.0,
            v: 0.0,
        },
        SpineRasterVertex {
            x: -10.0,
            y: 10.0,
            z: 0.0,
            u: 0.0,
            v: 1.0,
        },
    ];
    let indices: [u32; 3] = [0, 1, 2];
    let draws = [SpineRasterDraw {
        page: 0,
        blend: 0,
        alpha: 1.0,
        vertex_offset: 0,
        vertex_count: 3,
        index_offset: 0,
        index_count: 3,
    }];
    (vertices, indices, draws)
}

fn render(
    raster: *mut AnimaSpineRaster,
    vertices: &[SpineRasterVertex],
    indices: &[u32],
    draws: &[SpineRasterDraw],
) {
    unsafe {
        anima_spine_raster_render(
            raster,
            vertices.as_ptr(),
            vertices.len(),
            indices.as_ptr(),
            indices.len(),
            draws.as_ptr(),
            draws.len(),
        );
    }
}

// ---------------------------------------------------------------------------
// Contract backend helpers (lifecycle + invalid handles)
// ---------------------------------------------------------------------------

struct RegistryState {
    next_id: AtomicU32,
    minted: AtomicU32,
    released: AtomicU32,
}

unsafe extern "C" fn register(ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    let state = &*(ctx as *const RegistryState);
    let id = state.next_id.fetch_add(1, Ordering::SeqCst);
    state.minted.fetch_add(1, Ordering::SeqCst);
    id
}

unsafe extern "C" fn release(ctx: *mut c_void, _id: u32) {
    let state = &*(ctx as *const RegistryState);
    state.released.fetch_add(1, Ordering::SeqCst);
}

/// A Spine backend with a recording texture registry, plus the registry
/// state so mint/release counts can be asserted.
fn spine_backend() -> (RenderBackend, *mut RegistryState) {
    let state = Box::into_raw(Box::new(RegistryState {
        next_id: AtomicU32::new(1),
        minted: AtomicU32::new(0),
        released: AtomicU32::new(0),
    }));
    let registry = TextureRegistry::new(register, release, state as *mut c_void);
    (RenderBackend::create(1, registry), state) // kind: Spine
}

fn minted(state: *mut RegistryState) -> u32 {
    unsafe { (*state).minted.load(Ordering::SeqCst) }
}

fn released(state: *mut RegistryState) -> u32 {
    unsafe { (*state).released.load(Ordering::SeqCst) }
}

/// The single composited page of a loaded Spine model.
fn page_of(backend: &mut RenderBackend, handle: airi_render_handle) -> TexturePayload {
    let pages = backend.pages(handle).expect("pages for a live handle");
    assert_eq!(
        pages.len(),
        1,
        "spine load mints exactly one composited page"
    );
    pages.into_iter().next().expect("one page")
}

/// A temp-dir bundle path with the page PNG beside it, unique per call.
fn bundle(tmp: &Path, name: &str, salt: &str) -> std::path::PathBuf {
    write_zip_with_png(tmp, name, salt)
}

// ---------------------------------------------------------------------------
// Spine session load lifecycle
// ---------------------------------------------------------------------------

#[test]
fn load_zip_accepts_a_valid_bundle_and_reports_no_error() {
    let tmp = TempDir::new().expect("temp dir");
    let archive = bundle(tmp.path(), "zip-load.zip", "zip-load");
    let zip = std::fs::read(&archive).expect("read zip");
    let path = CString::new(archive.to_str().expect("utf8 path")).expect("cstring");

    // A valid bundle must succeed (1) through the Rust bundle layer and
    // reach the C++ load; a null error buffer must not be touched.
    let session = ShellSession::new();
    let rc = unsafe {
        anima_spine_load_zip(
            session.as_ptr(),
            path.as_ptr(),
            zip.as_ptr(),
            zip.len(),
            std::ptr::null_mut(),
            0,
        )
    };
    assert_eq!(rc, 1, "valid bundle loads");
}

#[test]
fn load_zip_null_arguments_are_clean_noops() {
    let path = CString::new("model.zip").expect("cstring");
    let bytes = b"PK\x03\x04 placeholder-zip-bytes";
    let session = ShellSession::new();

    // Each case passes its own session pointer; the null-session case must be
    // a raw null so the guard rejects it before any dereference.
    let cases: [(
        &str,
        *mut airi_spine_session,
        *const c_char,
        *const u8,
        usize,
    ); 4] = [
        (
            "null session",
            std::ptr::null_mut(),
            path.as_ptr(),
            bytes.as_ptr(),
            bytes.len(),
        ),
        (
            "null path",
            session.as_ptr(),
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len(),
        ),
        (
            "null bytes",
            session.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            bytes.len(),
        ),
        (
            "zero-length bytes",
            session.as_ptr(),
            path.as_ptr(),
            bytes.as_ptr(),
            0,
        ),
    ];
    for (label, s, p, b, len) in cases {
        let (rc, text) = load_zip_raw(s, p, b, len, 256);
        assert_eq!(rc, 0, "{label} must return 0");
        assert!(
            text.contains("null argument"),
            "{label}: unexpected diagnostic: {text:?}"
        );
    }

    // All-null at once, including a zero-capacity buffer and null error ptr.
    let rc = unsafe {
        anima_spine_load_zip(
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
        )
    };
    assert_eq!(rc, 0);
}

/// Invoke `anima_spine_load_zip` with a raw session pointer and return
/// `(rc, error_text)`.
fn load_zip_raw(
    session: *mut airi_spine_session,
    path: *const c_char,
    zip: *const u8,
    zip_len: usize,
    error_cap: usize,
) -> (c_int, String) {
    let mut error = vec![0 as c_char; error_cap];
    let rc =
        unsafe { anima_spine_load_zip(session, path, zip, zip_len, error.as_mut_ptr(), error_cap) };
    (rc, error_text(&error))
}

#[test]
fn load_zip_invalid_archives_fail_with_diagnostic_not_crash() {
    let path = CString::new("model.zip").expect("cstring");
    let session = ShellSession::new();

    // Corrupt non-ZIP bytes: clean failure with a diagnostic.
    let garbage = b"this is definitely not a zip archive at all........";
    let (rc, text) = load_zip(
        &session,
        path.as_ptr(),
        garbage.as_ptr(),
        garbage.len(),
        256,
    );
    assert_eq!(rc, 0);
    assert!(!text.is_empty(), "corrupt bytes need a diagnostic");
    assert!(
        text.contains("airi_render_load"),
        "unexpected diagnostic: {text:?}"
    );

    // Truncated local-file-header signature: must not read past the buffer.
    let truncated = b"PK\x03\x04";
    let (rc, text) = load_zip(
        &session,
        path.as_ptr(),
        truncated.as_ptr(),
        truncated.len(),
        256,
    );
    assert_eq!(rc, 0);
    assert!(!text.is_empty(), "truncated zip needs a diagnostic");

    // Missing skeleton or atlas: clean error, no partial load.
    let atlas_only = build_zip(&[("model.atlas", ATLAS.as_bytes())]);
    let (rc, text) = load_zip(
        &session,
        path.as_ptr(),
        atlas_only.as_ptr(),
        atlas_only.len(),
        256,
    );
    assert_eq!(rc, 0);
    assert!(
        text.contains("missing Spine skeleton or atlas"),
        "unexpected diagnostic: {text:?}"
    );

    // Skeleton only, no atlas.
    let skeleton_only = build_zip(&[("model.json", SKELETON_JSON.as_bytes())]);
    let (rc, text) = load_zip(
        &session,
        path.as_ptr(),
        skeleton_only.as_ptr(),
        skeleton_only.len(),
        256,
    );
    assert_eq!(rc, 0);
    assert!(
        text.contains("missing Spine skeleton or atlas"),
        "unexpected diagnostic: {text:?}"
    );
}

#[test]
fn load_zip_error_buffer_caps_never_overflow() {
    let path = CString::new("model.zip").expect("cstring");
    let session = ShellSession::new();
    let garbage = b"not a zip";

    // Cap 0: nothing written, no underflow.
    let mut guard = [b'X' as c_char; 4];
    let rc = unsafe {
        anima_spine_load_zip(
            session.as_ptr(),
            path.as_ptr(),
            garbage.as_ptr(),
            garbage.len(),
            guard.as_mut_ptr(),
            0,
        )
    };
    assert_eq!(rc, 0);
    assert!(
        guard.iter().all(|b| *b == b'X' as c_char),
        "cap 0 must not write"
    );

    // Cap 1: only the NUL terminator.
    let mut one = [b'X' as c_char; 8];
    let rc = unsafe {
        anima_spine_load_zip(
            session.as_ptr(),
            path.as_ptr(),
            garbage.as_ptr(),
            garbage.len(),
            one.as_mut_ptr(),
            1,
        )
    };
    assert_eq!(rc, 0);
    assert_eq!(one[0], 0);
    assert!(
        one[1..].iter().all(|b| *b == b'X' as c_char),
        "cap 1 writes only the terminator"
    );

    // Cap 12: truncated diagnostic, NUL at index 11, past-cap bytes untouched.
    let mut twelve = [b'X' as c_char; 16];
    let rc = unsafe {
        anima_spine_load_zip(
            session.as_ptr(),
            path.as_ptr(),
            garbage.as_ptr(),
            garbage.len(),
            twelve.as_mut_ptr(),
            12,
        )
    };
    assert_eq!(rc, 0);
    assert_eq!(twelve[11], 0, "NUL terminator at cap-1");
    assert!(
        twelve[12..].iter().all(|b| *b == b'X' as c_char),
        "bytes past the cap stay untouched"
    );
    let text = error_text(&twelve[..12]);
    assert_eq!(text.len(), 11);
    assert!(
        text.starts_with("airi_render"),
        "truncated prefix: {text:?}"
    );
}

// ---------------------------------------------------------------------------
// Rasterizer lifecycle and buffer invariants
// ---------------------------------------------------------------------------

#[test]
fn raster_null_arguments_and_corrupt_input_are_safe() {
    // create_from_zip: null bytes (any len) and zero-length non-null bytes
    // both return null.
    assert!(unsafe { anima_spine_raster_create_from_zip(ptr::null(), 0, 1.0) }.is_null());
    let byte = 0u8;
    assert!(
        unsafe { anima_spine_raster_create_from_zip(ptr::null(), 10, 1.0) }.is_null(),
        "null bytes with nonzero len returns null"
    );
    assert!(
        unsafe { anima_spine_raster_create_from_zip(&byte, 0, 1.0) }.is_null(),
        "zero-length non-null bytes returns null"
    );

    // Corrupt (non-ZIP) input degrades to a white-fallback rasterizer rather
    // than returning null: the caller keeps a usable silhouette.
    let garbage: Vec<u8> = (0u8..=255).cycle().take(1024).collect();
    let raster =
        unsafe { anima_spine_raster_create_from_zip(garbage.as_ptr(), garbage.len(), 1.0) };
    assert!(
        !raster.is_null(),
        "corrupt archive degrades to a white-fallback rasterizer"
    );
    let (w, pixels) = output(raster);
    assert_eq!(w, 512, "default scale 1.0 -> 512");
    assert_eq!(pixels.len(), 512 * 512 * 4);
    unsafe { anima_spine_raster_destroy(raster) };

    // destroy/render on null are no-ops, not crashes.
    unsafe { anima_spine_raster_destroy(ptr::null_mut()) };
    unsafe { anima_spine_raster_destroy(ptr::null_mut()) };
    let vertices = [SpineRasterVertex::default(); 3];
    let indices: [u32; 3] = [0, 1, 2];
    let draws = [SpineRasterDraw::default()];
    unsafe {
        anima_spine_raster_render(
            ptr::null_mut(),
            vertices.as_ptr(),
            3,
            indices.as_ptr(),
            3,
            draws.as_ptr(),
            1,
        );
    }
}

#[test]
fn raster_output_null_returns_one_and_live_output_is_stable() {
    // Null raster: rc 1 and every out-parameter untouched.
    let mut w = 999u32;
    let mut h = 999u32;
    let mut pixels_ptr: *const u8 = ptr::null_mut();
    let mut len = 999usize;
    let rc = unsafe {
        anima_spine_raster_output(ptr::null(), &mut w, &mut h, &mut pixels_ptr, &mut len)
    };
    assert_eq!(rc, 1, "null raster reports failure via return code 1");
    assert_eq!((w, h), (999, 999), "unwritten width/height");
    assert!(pixels_ptr.is_null(), "unwritten pixels");
    assert_eq!(len, 999, "unwritten length");

    // set_render_scale: 1.0 -> 512, 2.0 -> 1024, non-finite ignored, safe
    // on null.
    let tmp = TempDir::new().expect("temp dir");
    let cpath = CString::new(tmp.path().to_str().expect("utf8 path")).expect("cstring");
    let raster = unsafe { anima_spine_raster_create_from_dir(cpath.as_ptr(), ptr::null(), 0, 1.0) };
    assert!(!raster.is_null());
    assert_eq!(output(raster).0, 512);

    unsafe { anima_spine_raster_set_render_scale(raster, 2.0) };
    let (w, pixels) = output(raster);
    assert_eq!((w, w), (1024, 1024));
    assert_eq!(pixels.len(), 1024 * 1024 * 4);

    unsafe { anima_spine_raster_set_render_scale(raster, f32::NAN) };
    assert_eq!(output(raster).0, 1024);
    unsafe { anima_spine_raster_set_render_scale(raster, f32::INFINITY) };
    assert_eq!(output(raster).0, 1024);

    // Safe on null.
    unsafe { anima_spine_raster_set_render_scale(ptr::null_mut(), 2.0) };

    // Repeated output reads agree on size/length and the buffer is stable
    // until the next render / scale change / destroy.
    let mut snapshots = Vec::new();
    for _ in 0..3 {
        let (w, pixels) = output(raster);
        assert_eq!(w, 1024);
        snapshots.push(pixels);
    }
    assert_eq!(snapshots[0], snapshots[1]);
    assert_eq!(snapshots[1], snapshots[2]);

    unsafe { anima_spine_raster_destroy(raster) };
    drop(tmp);
}

#[test]
fn raster_zero_count_render_clears_to_transparent() {
    let tmp = TempDir::new().expect("temp dir");
    let cpath = CString::new(tmp.path().to_str().expect("utf8 path")).expect("cstring");
    let raster = unsafe { anima_spine_raster_create_from_dir(cpath.as_ptr(), ptr::null(), 0, 1.0) };
    assert!(!raster.is_null());

    // Paint something first, then a zero-count render must fully clear.
    let (vertices, indices, draws) = cover_triangle();
    render(raster, &vertices, &indices, &draws);
    let (w, painted) = output(raster);
    assert_eq!(w, 512);
    assert!(painted.iter().any(|b| *b != 0), "frame 1 paints");

    unsafe {
        anima_spine_raster_render(raster, ptr::null(), 0, ptr::null(), 0, ptr::null(), 0);
    }
    let (_, cleared) = output(raster);
    assert!(
        cleared.iter().all(|&b| b == 0),
        "zero-count render clears the previous frame"
    );

    unsafe { anima_spine_raster_destroy(raster) };
    drop(tmp);
}

#[test]
fn raster_white_fallback_paints_inside_and_outside_the_triangle() {
    // No pages on disk -> every draw samples solid opaque white.
    let tmp = TempDir::new().expect("temp dir");
    let cpath = CString::new(tmp.path().to_str().expect("utf8 path")).expect("cstring");
    let raster = unsafe { anima_spine_raster_create_from_dir(cpath.as_ptr(), ptr::null(), 0, 1.0) };
    assert!(!raster.is_null());

    let (vertices, indices, draws) = cover_triangle();
    render(raster, &vertices, &indices, &draws);
    let (w, pixels) = output(raster);
    assert_eq!((w, w), (512, 512));

    // Deep inside the triangle -> opaque white.
    assert_eq!(pixel(&pixels, w, 100, 400), [255, 255, 255, 255]);
    // Outside the triangle -> still transparent black.
    assert_eq!(pixel(&pixels, w, 400, 100), [0, 0, 0, 0]);

    unsafe { anima_spine_raster_destroy(raster) };
    drop(tmp);
}

#[test]
fn raster_decodes_the_atlas_page_from_the_zip() {
    // A real PNG page paints its exact color: proves the page is decoded
    // from the ZIP rather than replaced by the white fallback.
    let tmp = TempDir::new().expect("temp dir");
    let zip_path = bundle(tmp.path(), "decode.zip", "decode");
    let zip = std::fs::read(&zip_path).expect("read zip");
    let raster = unsafe { anima_spine_raster_create_from_zip(zip.as_ptr(), zip.len(), 0.5) };
    assert!(!raster.is_null());
    let (w, _) = output(raster);
    assert_eq!((w, w), (256, 256), "scale 0.5 -> 256x256");

    let (vertices, indices, draws) = cover_triangle();
    render(raster, &vertices, &indices, &draws);
    let (_, pixels) = output(raster);
    let center = pixel(&pixels, w, w / 2, w / 2);
    assert_eq!(
        center, PNG_COLOR,
        "center pixel is the decoded atlas page color, got {center:?}"
    );

    unsafe { anima_spine_raster_destroy(raster) };
}

// ---------------------------------------------------------------------------
// Contract backend lifecycle and invalid handles
// ---------------------------------------------------------------------------

#[test]
fn spine_backend_load_render_and_pages_roundtrip() {
    let tmp = TempDir::new().expect("temp dir");
    let path = bundle(tmp.path(), "roundtrip.zip", "roundtrip");
    let (mut backend, state) = spine_backend();

    let handle = backend
        .load_with_options(path.to_str().expect("utf8 path"), None)
        .expect("spine load");
    let frame = backend.render(handle, 0.0).expect("first frame");
    assert_ne!(handle.id, 0, "load mints a non-zero handle");
    assert!(
        !frame.geometry.vertices.is_empty(),
        "first frame has geometry"
    );
    assert!(
        !frame.geometry.indices.is_empty(),
        "first frame has indices"
    );
    assert!(!frame.geometry.draws.is_empty(), "first frame has draws");

    // One composited RGBA8 page, tightly packed and non-empty.
    let page = page_of(&mut backend, handle);
    assert_eq!(page.format, TextureFormat::Rgba8);
    assert_eq!(page.pixels.len(), (page.width * page.height * 4) as usize);
    assert_eq!(page.width, page.height, "spine output page is square");
    assert!(
        page.pixels.iter().any(|b| *b != 0),
        "page holds the rasterized frame, not a cleared buffer"
    );

    // Advancing the session by one tick still yields geometry and a page.
    let advanced = backend.render(handle, 1.0 / 60.0).expect("render");
    assert!(!advanced.geometry.vertices.is_empty());
    assert!(!advanced.geometry.draws.is_empty());
    let after = page_of(&mut backend, handle);
    assert_eq!(after.pixels.len(), page.pixels.len());

    // One texture is minted and disposed exactly once on destroy.
    assert_eq!(minted(state), 1, "one composited page minted");
    assert_eq!(released(state), 0, "nothing released before dispose");
    backend.dispose(handle).expect("dispose");
    assert_eq!(released(state), 1, "dispose releases exactly one texture");
}

#[test]
fn spine_backend_set_options_resizes_the_composited_page() {
    let tmp = TempDir::new().expect("temp dir");
    let path = bundle(tmp.path(), "resize.zip", "resize");
    let (mut backend, _state) = spine_backend();
    let handle = backend
        .load_with_options(path.to_str().expect("utf8 path"), None)
        .expect("spine load");

    let page = page_of(&mut backend, handle);
    assert_eq!(page.width, 512, "default renderScale 1.0 -> 512");

    backend
        .set_options(handle, r#"{"renderScale":0.5}"#)
        .expect("set_options renderScale");

    let resized = page_of(&mut backend, handle);
    assert_eq!((resized.width, resized.height), (256, 256), "0.5 -> 256");
    assert_eq!(resized.pixels.len(), 256 * 256 * 4);

    // The rendered frame still succeeds at the new size.
    let frame = backend.render(handle, 0.0).expect("render after resize");
    assert!(!frame.geometry.vertices.is_empty());
}

#[test]
fn spine_backend_unknown_handle_and_bad_assets_fail_loudly() {
    let (mut backend, _state) = spine_backend();
    let bogus = airi_render_handle {
        id: 0xDEAD_BEEF,
        texture_id: 0,
    };

    // set_options / pages / render on an unknown handle must fail, not
    // silently succeed or panic.
    assert!(
        backend
            .set_options(bogus, r#"{"renderScale":2.0}"#)
            .is_err(),
        "set_options on an unknown handle must fail"
    );
    assert!(
        backend.pages(bogus).is_err(),
        "pages on an unknown handle must fail"
    );
    assert!(
        backend.render(bogus, 0.0).is_err(),
        "render on an unknown handle must fail"
    );

    // dispose is idempotent and succeeds for an unknown handle.
    assert!(
        backend.dispose(bogus).is_ok(),
        "dispose of an unknown handle is idempotent and ok"
    );

    // Missing file: fails with a diagnostic, not an empty frame.
    let missing = std::env::temp_dir().join("int_079_absent_spine_bundle.zip");
    let _ = std::fs::remove_file(&missing);
    let err = backend
        .load_with_options(missing.to_str().expect("utf8 path"), None)
        .expect_err("missing file must fail");
    assert!(!err.to_string().is_empty(), "failure carries a diagnostic");

    // Corrupt bytes: fail loudly, never produce an empty frame.
    let tmp = TempDir::new().expect("temp dir");
    let path = write_bundle(
        tmp.path(),
        "corrupt.zip",
        b"not a zip archive at all........",
    );
    let err = backend
        .load_with_options(path.to_str().expect("utf8 path"), None)
        .expect_err("corrupt bundle must fail, not produce an empty frame");
    assert!(
        err.to_string().contains("airi_render_load") || err.to_string().contains("missing Spine"),
        "unexpected error: {err}"
    );
}
