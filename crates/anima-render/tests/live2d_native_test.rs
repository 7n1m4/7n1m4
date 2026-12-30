// SPDX-License-Identifier: MIT
//! End-to-end Live2D test with a clean-room mock Cubism Core.
//!
//! Proves the whole pipeline — Cubism Core C ABI (`csm*` symbols resolved via
//! `dlopen` per `cpp/live2d_cubism_abi.h`) → C++ backend → Rust
//! parser/evaluator/CPU rasterizer → frozen render/texture C ABI — without
//! needing, fetching, or committing any proprietary Cubism Core binary.
//!
//! The mock Core is a tiny C file written into a tempdir at test time and
//! compiled with `cc -shared -fPIC` into `libmock_cubism_core.so`. It
//! implements all 26 `csm*` entry points the backend resolves and drives a
//! synthetic two-drawable model whose mouth quad scales with
//! `ParamMouthOpenY`. The model bundle (moc3 stub, a real 16x16 PNG decoded
//! by the `image` crate, expression/motion JSON, and a `model.model3.json`)
//! is likewise synthesized in the tempdir, including a `model.zip` twin.
//!
//! Each test runs its body in a child subprocess (the
//! `ANIMA_SPINE_ZIP_TEST_CHILD` pattern from `spine_native_test.rs`) so the
//! process-wide `AIRI_CUBISM_CORE_LIB` / `AIRI_CUBISM_NATIVE_DIR` variables
//! the runtime loader reads can never leak into other tests or test threads.

use std::ffi::c_void;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::contract::{
    airi_render_handle, kind, CueStamp, RenderBackend, TextureFormat, TextureRegistry,
};

/// Fixture directory handed from the parent test process to its child.
const FIXTURE_ENV: &str = "ANIMA_LIVE2D_TEST_FIXTURE";

const OPTIONS_JSON: &str = r#"{"live2dShadowEnabled":true,"live2dAutoBlinkEnabled":true,"live2dIdleAnimationEnabled":true}"#;
const SET_OPTIONS_JSON: &str = r#"{"live2dDisableFocus":true,"live2dShadowEnabled":false}"#;

const MODEL3_JSON: &str = r##"{
  "Version": 3,
  "FileReferences": {
    "Moc": "test.moc3",
    "Textures": ["tex_00.png"],
    "Expressions": [
      { "Name": "happy", "File": "happy.exp3.json" }
    ],
    "Motions": {
      "Idle": [
        { "File": "idle.motion3.json" }
      ]
    }
  },
  "Groups": [
    { "Target": "Parameter", "Name": "LipSync", "Ids": ["ParamMouthOpenY"] },
    { "Target": "Parameter", "Name": "EyeBlink", "Ids": ["ParamEyeLOpen", "ParamEyeROpen"] }
  ],
  "HitAreas": []
}"##;

const HAPPY_EXP3_JSON: &str = r#"{"Type":"Live2D Expression","FadeInTime":0.1,"FadeOutTime":0.1,"Parameters":[{"Id":"ParamHappy","Value":1.0,"Blend":"Overwrite"}]}"#;

const IDLE_MOTION3_JSON: &str = r#"{"Version":3,"Meta":{"Duration":1.0,"Fps":30.0,"Loop":true},"Curves":[{"Target":"Parameter","Id":"ParamBreath","Segments":[0.0,0.0,0,1.0,1.0]}]}"#;

/// Clean-room Cubism Core: implements every `csm*` symbol
/// `cpp/live2d_cubism_abi.h` resolves via `dlsym`, with the official
/// signatures (mirroring `Live2DCubismCore.h`).
const MOCK_CUBISM_CORE_C: &str = r##"/* Clean-room mock of the Cubism Core C ABI (Live2DCubismCore.h subset).
 *
 * Implements the 26 csm* entry points the Live2D backend resolves via
 * dlopen, driving a synthetic two-drawable model. Written from the public
 * ABI signatures only; no proprietary Cubism code or binary is involved.
 */
#include <stddef.h>
#include <stdint.h>
#include <string.h>

/* Mirror of csmVector2 { float X; float Y; }. */
typedef struct { float X; float Y; } csmVector2;

#define PARAM_COUNT 6
#define DRAWABLE_COUNT 2

/* Parameter index 0 is ParamMouthOpenY (the mouth quad scales with it). */
static const char *kParamIds[PARAM_COUNT] = {
    "ParamMouthOpenY", "ParamEyeLOpen", "ParamEyeROpen",
    "ParamAngleX",     "ParamBreath",   "ParamHappy",
};
static const float kParamMinimumValues[PARAM_COUNT] = {0.0f, 0.0f, 0.0f, -30.0f, 0.0f, 0.0f};
static const float kParamMaximumValues[PARAM_COUNT] = {1.0f, 1.0f, 1.0f, 30.0f, 1.0f, 1.0f};
static const float kParamDefaultValues[PARAM_COUNT] = {0.0f, 1.0f, 1.0f, 0.0f, 0.0f, 0.0f};

typedef struct {
    float params[PARAM_COUNT];
    uint8_t dynamic_flags[DRAWABLE_COUNT];
    float mouth_positions[8]; /* 4 vertices x (x, y), recomputed per update */
    const csmVector2 *positions[DRAWABLE_COUNT];
    const csmVector2 *uvs[DRAWABLE_COUNT];
    const uint16_t *indices[DRAWABLE_COUNT];
    const int *masks[DRAWABLE_COUNT];
} MockModel;

/* Drawable 0: full quad covering the canvas extent [-0.8, 0.8]^2. */
static const csmVector2 kBodyPositions[4] = {
    {-0.8f, -0.8f}, {0.8f, -0.8f}, {0.8f, 0.8f}, {-0.8f, 0.8f},
};
static const csmVector2 kBodyUvs[4] = {{0.0f, 1.0f}, {1.0f, 1.0f}, {1.0f, 0.0f}, {0.0f, 0.0f}};
/* Drawable 1: mouth quad in the lower-center of the texture. */
static const csmVector2 kMouthUvs[4] = {
    {0.25f, 0.75f}, {0.75f, 0.75f}, {0.75f, 0.5f}, {0.25f, 0.5f},
};
static const uint16_t kIndices[6] = {0, 1, 2, 0, 2, 3};

static const uint8_t kConstantFlags[DRAWABLE_COUNT] = {0, 0};
static const int kTextureIndices[DRAWABLE_COUNT] = {0, 0};
static const int kRenderOrders[DRAWABLE_COUNT] = {1, 2};
static const float kOpacities[DRAWABLE_COUNT] = {1.0f, 1.0f};
static const int kMaskCounts[DRAWABLE_COUNT] = {0, 0};
static const int kVertexCounts[DRAWABLE_COUNT] = {4, 4};
static const int kIndexCounts[DRAWABLE_COUNT] = {6, 6};

/* Recompute the mouth quad: its height grows with ParamMouthOpenY. */
static void mock_update_mouth(MockModel *model) {
    float v = model->params[0];
    if (v < 0.0f) v = 0.0f;
    if (v > 1.0f) v = 1.0f;
    const float half_height = 0.02f + 0.13f * v;
    const float center_y = -0.35f;
    model->mouth_positions[0] = -0.2f; model->mouth_positions[1] = center_y - half_height;
    model->mouth_positions[2] =  0.2f; model->mouth_positions[3] = center_y - half_height;
    model->mouth_positions[4] =  0.2f; model->mouth_positions[5] = center_y + half_height;
    model->mouth_positions[6] = -0.2f; model->mouth_positions[7] = center_y + half_height;
}

unsigned int csmGetVersion(void) { return 0x05000000u; }

void *csmReviveMocInPlace(void *address, unsigned int size) {
    if (address == NULL || size < 8) return NULL;
    if (memcmp(address, "MOC3", 4) != 0) return NULL;
    return address;
}

unsigned int csmGetSizeofModel(const void *moc) {
    (void)moc;
    return (unsigned int)sizeof(MockModel);
}

void *csmInitializeModelInPlace(const void *moc, void *address, unsigned int size) {
    if (moc == NULL || address == NULL) return NULL;
    if (memcmp(moc, "MOC3", 4) != 0) return NULL;
    if (size < sizeof(MockModel)) return NULL;
    MockModel *model = (MockModel *)address;
    memset(model, 0, sizeof(MockModel));
    memcpy(model->params, kParamDefaultValues, sizeof(kParamDefaultValues));
    model->dynamic_flags[0] = 1; /* csmIsVisible */
    model->dynamic_flags[1] = 1;
    mock_update_mouth(model);
    model->positions[0] = kBodyPositions;
    model->positions[1] = (const csmVector2 *)model->mouth_positions;
    model->uvs[0] = kBodyUvs;
    model->uvs[1] = kMouthUvs;
    model->indices[0] = kIndices;
    model->indices[1] = kIndices;
    model->masks[0] = NULL;
    model->masks[1] = NULL;
    return model;
}

void csmReadCanvasInfo(const void *model, csmVector2 *out_size_in_pixels,
                       csmVector2 *out_origin_in_pixels, float *out_pixels_per_unit) {
    (void)model;
    if (out_size_in_pixels != NULL) { out_size_in_pixels->X = 512.0f; out_size_in_pixels->Y = 512.0f; }
    if (out_origin_in_pixels != NULL) { out_origin_in_pixels->X = 256.0f; out_origin_in_pixels->Y = 256.0f; }
    if (out_pixels_per_unit != NULL) { *out_pixels_per_unit = 256.0f; }
}

int csmGetParameterCount(const void *model) { (void)model; return PARAM_COUNT; }

const char **csmGetParameterIds(const void *model) {
    (void)model;
    return (const char **)kParamIds;
}

const float *csmGetParameterMinimumValues(const void *model) {
    (void)model;
    return kParamMinimumValues;
}

const float *csmGetParameterMaximumValues(const void *model) {
    (void)model;
    return kParamMaximumValues;
}

const float *csmGetParameterDefaultValues(const void *model) {
    (void)model;
    return kParamDefaultValues;
}

float *csmGetParameterValues(void *model) {
    if (model == NULL) return NULL;
    return ((MockModel *)model)->params;
}

int csmGetDrawableCount(const void *model) { (void)model; return DRAWABLE_COUNT; }

const uint8_t *csmGetDrawableConstantFlags(const void *model) {
    (void)model;
    return kConstantFlags;
}

const uint8_t *csmGetDrawableDynamicFlags(const void *model) {
    if (model == NULL) return NULL;
    return ((const MockModel *)model)->dynamic_flags;
}

const int *csmGetDrawableTextureIndices(const void *model) {
    (void)model;
    return kTextureIndices;
}

const int *csmGetDrawableRenderOrders(const void *model) {
    (void)model;
    return kRenderOrders;
}

const float *csmGetDrawableOpacities(const void *model) {
    (void)model;
    return kOpacities;
}

const int *csmGetDrawableMaskCounts(const void *model) {
    (void)model;
    return kMaskCounts;
}

const int **csmGetDrawableMasks(const void *model) {
    if (model == NULL) return NULL;
    return (const int **)((const MockModel *)model)->masks;
}

const int *csmGetDrawableVertexCounts(const void *model) {
    (void)model;
    return kVertexCounts;
}

const csmVector2 **csmGetDrawableVertexPositions(const void *model) {
    if (model == NULL) return NULL;
    return (const csmVector2 **)((const MockModel *)model)->positions;
}

const csmVector2 **csmGetDrawableVertexUvs(const void *model) {
    if (model == NULL) return NULL;
    return (const csmVector2 **)((const MockModel *)model)->uvs;
}

const int *csmGetDrawableIndexCounts(const void *model) {
    (void)model;
    return kIndexCounts;
}

const uint16_t **csmGetDrawableVertexIndices(const void *model) {
    if (model == NULL) return NULL;
    return (const uint16_t **)((const MockModel *)model)->indices;
}

void csmResetDrawableDynamicFlags(void *model) {
    if (model == NULL) return;
    MockModel *m = (MockModel *)model;
    m->dynamic_flags[0] = 1; /* csmIsVisible */
    m->dynamic_flags[1] = 1;
}

void csmUpdateModel(void *model) {
    if (model == NULL) return;
    mock_update_mouth((MockModel *)model);
}
"##;

/// Recording platform double: mints monotonic texture ids and counts
/// registrations/releases (mirrors `spine_native_test.rs`).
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

/// Encode the synthetic 16x16 opaque coral-red texture the rasterizer draws.
fn encode_texture_png() -> Vec<u8> {
    let atlas = image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 63, 48, 255]));
    let mut buf = Cursor::new(Vec::new());
    atlas
        .write_to(&mut buf, image::ImageFormat::Png)
        .expect("encode tex_00.png");
    buf.into_inner()
}

/// Write the synthetic Live2D bundle (directory form) into `dir` and return
/// the `(model3.json, model.zip)` paths. The zip twin carries the same files
/// at its root for the `live2d-zip` loading path.
fn write_bundle(dir: &Path) -> (PathBuf, PathBuf) {
    let png = encode_texture_png();
    let files: [(&str, Vec<u8>); 5] = [
        ("model.model3.json", MODEL3_JSON.as_bytes().to_vec()),
        ("test.moc3", b"MOC3\0\0\0\0".to_vec()),
        ("tex_00.png", png.clone()),
        ("happy.exp3.json", HAPPY_EXP3_JSON.as_bytes().to_vec()),
        ("idle.motion3.json", IDLE_MOTION3_JSON.as_bytes().to_vec()),
    ];
    for (name, bytes) in &files {
        std::fs::write(dir.join(name), bytes).expect("write bundle file");
    }

    use std::io::Write as _;
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in &files {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .expect("zip entry");
        writer.write_all(bytes).expect("zip entry bytes");
    }
    let archive = writer.finish().expect("finish zip").into_inner();
    let zip_path = dir.join("model.zip");
    std::fs::write(&zip_path, &archive).expect("write model.zip");

    (dir.join("model.model3.json"), zip_path)
}

/// Compile the clean-room mock Cubism Core into `dir/libmock_cubism_core.so`.
fn build_mock_cubism_core(dir: &Path) -> PathBuf {
    let src = dir.join("mock_cubism_core.c");
    std::fs::write(&src, MOCK_CUBISM_CORE_C).expect("write mock_cubism_core.c");
    let so = dir.join("libmock_cubism_core.so");
    let output = Command::new("cc")
        .args(["-shared", "-fPIC", "-O2", "-o"])
        .arg(&so)
        .arg(&src)
        .output()
        .expect("run cc to build the mock Cubism Core");
    assert!(
        output.status.success(),
        "cc failed to build mock_cubism_core.c: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    so
}

/// Parent-side isolation: when `marker` is unset this process is the test
/// harness parent, so spawn the same test in a child process with the
/// Cubism env vars set exactly as this case needs, then report handled.
/// The child (marker set) returns `false` and runs the real body. The
/// parent's fixture tempdir stays alive for the child's whole run.
fn run_in_child(
    test_name: &str,
    marker: &str,
    fixture_dir: &Path,
    cubism_lib: Option<&Path>,
) -> bool {
    if std::env::var_os(marker).is_some() {
        return false;
    }
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", test_name])
        .env(marker, "1")
        .env(FIXTURE_ENV, fixture_dir)
        .env("XDG_DATA_HOME", fixture_dir)
        .env("HOME", fixture_dir)
        .env_remove("AIRI_CUBISM_NATIVE_DIR");
    match cubism_lib {
        Some(lib) => {
            cmd.env("AIRI_CUBISM_CORE_LIB", lib);
        }
        None => {
            cmd.env_remove("AIRI_CUBISM_CORE_LIB");
        }
    }
    let status = cmd.status().expect("spawn child test process");
    assert!(status.success(), "child test {test_name} failed: {status}");
    true
}

/// Child-side fixture directory (set by the parent via [`FIXTURE_ENV`]).
fn fixture_dir() -> PathBuf {
    PathBuf::from(std::env::var_os(FIXTURE_ENV).expect("live2d test child fixture dir env var"))
}

/// Assert the page holds real rasterized pixels from `tex_00.png` (coral
/// red, fully opaque), not a cleared or fabricated buffer.
fn assert_red_pixels(pixels: &[u8]) {
    let red = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 150 && p[0] > p[1] && p[0] > p[2] && p[3] > 0)
        .count();
    assert!(
        red > 1000,
        "expected rasterized red pixels from tex_00.png, found {red}"
    );
}

/// The full mock-Core pipeline every bundle form must survive: availability,
/// options-aware load minting exactly one platform texture, a 512x512 RGBA8
/// page with real pixels, all four sinks, a real two-drawable frame, and an
/// exactly-once (idempotent) dispose. Runs only in the child process.
fn exercise_mock_pipeline(asset_path: &str) {
    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut backend = RenderBackend::create(kind::LIVE2D, registry);

    assert!(
        backend.is_available(),
        "the mock Cubism Core must make the Live2D backend available"
    );

    let handle: airi_render_handle = backend
        .load_with_options(asset_path, Some(OPTIONS_JSON))
        .expect("Live2D bundle should load through the mock Cubism Core");
    assert_ne!(handle.id, 0);
    assert_ne!(handle.texture_id, u32::MAX, "expected a minted texture id");
    let s = unsafe { &*(state as *const RecordingRegistry) };
    assert_eq!(
        s.registered.load(Ordering::SeqCst),
        1,
        "exactly one platform texture minted on load"
    );
    assert_ne!(
        s.last_w.load(Ordering::SeqCst),
        0,
        "register closure received a real width"
    );

    // The rasterized output page: canvas-sized RGBA8 with the texture's real
    // pixels composited in.
    let pages = backend.pages(handle).expect("pages");
    assert_eq!(pages.len(), 1, "one rasterized output page");
    assert_eq!(pages[0].width, 512);
    assert_eq!(pages[0].height, 512);
    assert_eq!(pages[0].format, TextureFormat::Rgba8);
    assert_eq!(pages[0].pixels.len(), 512 * 512 * 4);
    assert_red_pixels(&pages[0].pixels);

    // All four sinks round-trip through the mock-driven model.
    backend.set_lip_sync(handle, 0.85).expect("lip sync");
    backend
        .set_emotion(
            handle,
            "happy",
            "emotion",
            1.0,
            CueStamp { seq: 1, ts_ms: 100 },
        )
        .expect("emotion");
    backend
        .set_ambient_phase(handle, 0.5)
        .expect("ambient phase");
    backend
        .set_options(handle, SET_OPTIONS_JSON)
        .expect("set options");

    // A real frame: both mock drawables (body quad + mouth quad), with the
    // mouth already opened by lip sync, and updated non-zero pixels.
    let frame = backend.render(handle, 0.1).expect("render");
    assert!(!frame.geometry.vertices.is_empty(), "expected vertices");
    assert!(!frame.geometry.indices.is_empty(), "expected indices");
    assert_eq!(frame.geometry.vertices.len(), 8, "4 vertices per drawable");
    assert_eq!(frame.geometry.indices.len(), 12, "6 indices per drawable");
    assert_eq!(frame.geometry.draws.len(), 2, "body + mouth drawable");
    assert!(
        frame.geometry.draws.iter().all(|d| d.page == 0),
        "every draw must land on the single output page"
    );
    if !frame.pages.is_empty() {
        assert_red_pixels(&frame.pages[0].pixels);
    }
    let pages_after = backend.pages(handle).expect("pages after render");
    assert_eq!(pages_after.len(), 1);
    assert_red_pixels(&pages_after[0].pixels);

    // Dispose releases the platform texture exactly once and is idempotent.
    backend.dispose(handle).expect("dispose");
    backend.dispose(handle).expect("dispose is idempotent");
    assert_eq!(
        s.released.load(Ordering::SeqCst),
        1,
        "platform texture released exactly once"
    );

    drop(backend);
    unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };
}

#[test]
fn live2d_fails_loudly_without_cubism_core() {
    // Parent: build a real bundle, then spawn the child with both Cubism env
    // vars removed so no Core can resolve in the child process.
    let dir = tempfile::tempdir().unwrap();
    let (model3, _zip) = write_bundle(dir.path());
    if run_in_child(
        "live2d_fails_loudly_without_cubism_core",
        "ANIMA_LIVE2D_NO_CORE_TEST_CHILD",
        dir.path(),
        None,
    ) {
        return;
    }

    // Child: same bundle, but no Core anywhere — availability must be false
    // and load must fail loudly instead of fabricating a frame.
    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut backend = RenderBackend::create(kind::LIVE2D, registry);
    assert!(
        !backend.is_available(),
        "Live2D must report unavailable when no Cubism Core resolves"
    );
    let err = backend
        .load(model3.to_str().unwrap())
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Cubism Core not present"),
        "expected the loud no-Core failure, got: {err}"
    );
    let s = unsafe { &*(state as *const RecordingRegistry) };
    assert_eq!(
        s.registered.load(Ordering::SeqCst),
        0,
        "a failed load must not mint platform textures"
    );

    drop(backend);
    unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };
}

#[test]
fn live2d_loads_renders_and_drives_sinks_with_mock_cubism_core() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let mock_lib = build_mock_cubism_core(dir.path());
    if run_in_child(
        "live2d_loads_renders_and_drives_sinks_with_mock_cubism_core",
        "ANIMA_LIVE2D_MOCK_TEST_CHILD",
        dir.path(),
        Some(&mock_lib),
    ) {
        return;
    }

    // Child: AIRI_CUBISM_CORE_LIB points at the clean-room mock built above.
    let model = fixture_dir().join("model.model3.json");
    let path = model.to_str().unwrap();
    exercise_mock_pipeline(path);

    // The callback state outlives the backend, including its final texture cleanup.
    let mut state = RecordingRegistry::new();
    let registry = TextureRegistry::new(register, release, std::ptr::from_mut(&mut state).cast());
    let mut backend = RenderBackend::create(kind::LIVE2D, registry);
    let handle = backend.load(path).expect("load lip-sync control");
    assert_eq!(state.registered.load(Ordering::SeqCst), 1);

    // Freeze animation time. Both quads use the same coral texture, so measure
    // the mouth opening in the posed geometry rather than a pixel difference.
    let [(neutral, closed_span), (speaking, open_span)] = [0.0, 0.5].map(|weight| {
        backend.set_lip_sync(handle, weight).expect("lip sync");
        let geometry = backend.render(handle, 0.0).expect("matched frame").geometry;
        let pages = backend.pages(handle).expect("rasterized output");
        assert_eq!(pages.len(), 1);
        assert_red_pixels(&pages[0].pixels);
        assert_eq!(geometry.draws.len(), 2);
        let body = geometry.draws[0];
        let mouth = geometry.draws[1];
        assert_eq!((body.vertex_offset, body.vertex_count), (0, 4));
        assert_eq!((mouth.vertex_offset, mouth.vertex_count), (4, 4));
        let vertices = geometry.vertices;
        let span = vertices[6].y - vertices[4].y;
        assert!((span - 2.0 * (0.02 + 0.13 * weight)).abs() < 1e-6);
        (vertices, span)
    });
    assert_eq!(&neutral[..4], &speaking[..4], "lip sync moved the body");
    assert!(open_span > closed_span, "lip sync must open the mouth");

    assert_eq!(state.released.load(Ordering::SeqCst), 0);
    backend.dispose(handle).expect("dispose lip-sync control");
    drop(backend);
    assert_eq!(state.registered.load(Ordering::SeqCst), 1);
    assert_eq!(state.released.load(Ordering::SeqCst), 1);
}

/// Second clean-room Core variant: every symbol except `csmUpdateModel`,
/// which is deliberately absent so the runtime loader must refuse it.
const INCOMPLETE_CUBISM_CORE_C: &str = r##"/* Broken mock Core: `csmUpdateModel` is missing on purpose. */
#include <stddef.h>
#include <stdint.h>
#include <string.h>
typedef struct { float X; float Y; } csmVector2;
static const char *kParamIds[1] = {"ParamMouthOpenY"};
static const float kZero[1] = {0.0f};
static const float kOne[1] = {1.0f};
static const csmVector2 kQuad[4] = {{-0.8f,-0.8f},{0.8f,-0.8f},{0.8f,0.8f},{-0.8f,0.8f}};
static const uint16_t kIndices[6] = {0,1,2,0,2,3};
static const uint8_t kFlags[2] = {0,0};
static const int kVals[2] = {0,0};
static const float kOpacities[2] = {1.0f,1.0f};
static const int kCounts[2] = {4,4};
static const int kIndexCounts[2] = {6,6};
typedef struct { float params[1]; } M;
unsigned int csmGetVersion(void) { return 0x05000000u; }
void *csmReviveMocInPlace(void *a, unsigned int s) { return (a && s >= 4 && memcmp(a, "MOC3", 4) == 0) ? a : NULL; }
unsigned int csmGetSizeofModel(const void *m) { (void)m; return (unsigned int)sizeof(M); }
void *csmInitializeModelInPlace(const void *moc, void *addr, unsigned int size) {
    if (!moc || !addr || memcmp(moc, "MOC3", 4) != 0 || size < sizeof(M)) return NULL;
    M *model = (M *)addr; memset(model, 0, sizeof(M)); return model;
}
void csmReadCanvasInfo(const void *model, csmVector2 *s, csmVector2 *o, float *p) {
    (void)model;
    if (s) { s->X = 512.0f; s->Y = 512.0f; }
    if (o) { o->X = 256.0f; o->Y = 256.0f; }
    if (p) { *p = 256.0f; }
}
int csmGetParameterCount(const void *model) { (void)model; return 1; }
const char **csmGetParameterIds(const void *model) { (void)model; return (const char **)kParamIds; }
const float *csmGetParameterMinimumValues(const void *model) { (void)model; return kZero; }
const float *csmGetParameterMaximumValues(const void *model) { (void)model; return kOne; }
const float *csmGetParameterDefaultValues(const void *model) { (void)model; return kZero; }
float *csmGetParameterValues(void *model) { return model ? ((M *)model)->params : NULL; }
int csmGetDrawableCount(const void *model) { (void)model; return 2; }
const uint8_t *csmGetDrawableConstantFlags(const void *model) { (void)model; return kFlags; }
const uint8_t *csmGetDrawableDynamicFlags(const void *model) { (void)model; return kFlags; }
const int *csmGetDrawableTextureIndices(const void *model) { (void)model; return kVals; }
const int *csmGetDrawableRenderOrders(const void *model) { (void)model; return kVals; }
const float *csmGetDrawableOpacities(const void *model) { (void)model; return kOpacities; }
const int *csmGetDrawableMaskCounts(const void *model) { (void)model; return kVals; }
const int **csmGetDrawableMasks(const void *model) { (void)model; return NULL; }
const int *csmGetDrawableVertexCounts(const void *model) { (void)model; return kCounts; }
const csmVector2 **csmGetDrawableVertexPositions(const void *model) { (void)model; return (const csmVector2 **)&kQuad; }
const csmVector2 **csmGetDrawableVertexUvs(const void *model) { (void)model; return (const csmVector2 **)&kQuad; }
const int *csmGetDrawableIndexCounts(const void *model) { (void)model; return kIndexCounts; }
const uint16_t **csmGetDrawableVertexIndices(const void *model) { (void)model; return (const uint16_t **)&kIndices; }
void csmResetDrawableDynamicFlags(void *model) { (void)model; }
/* csmUpdateModel intentionally omitted. */
"##;

/// Compile the incomplete Core (missing `csmUpdateModel`) into `dir`.
fn build_incomplete_cubism_core(dir: &Path) -> PathBuf {
    let src = dir.join("incomplete_cubism_core.c");
    std::fs::write(&src, INCOMPLETE_CUBISM_CORE_C).expect("write incomplete core");
    let so = dir.join("libincomplete_cubism_core.so");
    let output = Command::new("cc")
        .args(["-shared", "-fPIC", "-O2", "-o"])
        .arg(&so)
        .arg(&src)
        .output()
        .expect("run cc to build the incomplete mock Core");
    assert!(
        output.status.success(),
        "cc failed to build incomplete mock Core: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    so
}

/// Shared child body for both no-Core failure cases: availability false,
/// a loud load failure naming the missing Core, and zero minted textures.
fn assert_no_core_failure(asset_path: &str) {
    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut backend = RenderBackend::create(kind::LIVE2D, registry);
    assert!(
        !backend.is_available(),
        "Live2D must report unavailable when no usable Cubism Core resolves"
    );
    let err = backend.load(asset_path).unwrap_err().to_string();
    assert!(
        err.contains("Cubism Core not present"),
        "expected the loud no-Core failure, got: {err}"
    );
    let s = unsafe { &*(state as *const RecordingRegistry) };
    assert_eq!(
        s.registered.load(Ordering::SeqCst),
        0,
        "a failed load must not mint platform textures"
    );
    drop(backend);
    unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };
}

#[test]
fn live2d_incomplete_cubism_core_fails_loudly() {
    let dir = tempfile::tempdir().unwrap();
    let (model3, _zip) = write_bundle(dir.path());
    let broken_lib = build_incomplete_cubism_core(dir.path());
    if run_in_child(
        "live2d_incomplete_cubism_core_fails_loudly",
        "ANIMA_LIVE2D_INCOMPLETE_CORE_TEST_CHILD",
        dir.path(),
        Some(&broken_lib),
    ) {
        return;
    }
    let _ = model3;
    assert_no_core_failure(fixture_dir().join("model.model3.json").to_str().unwrap());
}

#[test]
fn live2d_nonexistent_cubism_core_path_fails_loudly() {
    let dir = tempfile::tempdir().unwrap();
    let (model3, _zip) = write_bundle(dir.path());
    let missing_lib = dir.path().join("no_such_cubism_core.so");
    if run_in_child(
        "live2d_nonexistent_cubism_core_path_fails_loudly",
        "ANIMA_LIVE2D_MISSING_CORE_TEST_CHILD",
        dir.path(),
        Some(&missing_lib),
    ) {
        return;
    }
    let _ = model3;
    assert_no_core_failure(fixture_dir().join("model.model3.json").to_str().unwrap());
}

/// FNV-1a checksum over a page's pixels (shadow-toggle comparison).
fn page_checksum(pixels: &[u8]) -> u64 {
    pixels.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[test]
fn live2d_mock_core_rejects_missing_model_and_bad_handles() {
    let dir = tempfile::tempdir().unwrap();
    let (_model3, _zip) = write_bundle(dir.path());
    let mock_lib = build_mock_cubism_core(dir.path());
    if run_in_child(
        "live2d_mock_core_rejects_missing_model_and_bad_handles",
        "ANIMA_LIVE2D_BAD_HANDLE_TEST_CHILD",
        dir.path(),
        Some(&mock_lib),
    ) {
        return;
    }

    // Child (valid mock Core): a nonexistent model path must fail with a
    // bundle/load error, NOT the no-Core error, and mint no textures.
    let state = Box::into_raw(Box::new(RecordingRegistry::new())) as *mut c_void;
    let registry = TextureRegistry::new(register, release, state);
    let mut backend = RenderBackend::create(kind::LIVE2D, registry);
    assert!(backend.is_available(), "mock Core resolves");

    let missing = fixture_dir().join("does_not_exist.model3.json");
    let err = backend
        .load(missing.to_str().unwrap())
        .unwrap_err()
        .to_string();
    assert!(
        !err.contains("Cubism Core not present"),
        "missing model must not blame the Core: {err}"
    );
    let s = unsafe { &*(state as *const RecordingRegistry) };
    assert_eq!(
        s.registered.load(Ordering::SeqCst),
        0,
        "a failed load must not mint platform textures"
    );

    // Load a real model for the shadow-toggle and bad-handle checks.
    let handle = backend
        .load_with_options(
            fixture_dir().join("model.model3.json").to_str().unwrap(),
            Some(OPTIONS_JSON),
        )
        .expect("valid bundle loads through the mock Core");
    assert_eq!(s.registered.load(Ordering::SeqCst), 1);

    // Shadow on (load options) vs off (set_options): the rendered page
    // must change where the softened silhouette darkens.
    let shadowed = backend.pages(handle).expect("pages with shadow");
    assert_eq!(shadowed.len(), 1);
    let before = page_checksum(&shadowed[0].pixels);
    backend.render(handle, 0.05).expect("render with shadow");
    backend
        .set_options(handle, r#"{"live2dShadowEnabled":false}"#)
        .expect("toggle shadow off");
    backend.render(handle, 0.05).expect("render without shadow");
    let plain = backend.pages(handle).expect("pages without shadow");
    let after = page_checksum(&plain[0].pixels);
    assert_ne!(
        before, after,
        "toggling live2dShadowEnabled must change the output page"
    );

    // Invalid and disposed handles fail cleanly on every sink.
    let bogus = airi_render_handle {
        id: u64::MAX,
        texture_id: u32::MAX,
    };
    assert!(
        backend.set_options(bogus, "{}").is_err(),
        "bad-handle set_options"
    );
    assert!(backend.render(bogus, 0.016).is_err(), "bad-handle render");
    assert!(
        backend.set_lip_sync(bogus, 0.5).is_err(),
        "bad-handle set_lip_sync"
    );

    backend.dispose(handle).expect("dispose");
    assert!(
        backend.set_options(handle, "{}").is_err(),
        "disposed-handle set_options"
    );
    assert!(
        backend.render(handle, 0.016).is_err(),
        "disposed-handle render"
    );
    assert!(
        backend.set_lip_sync(handle, 0.5).is_err(),
        "disposed-handle set_lip_sync"
    );

    drop(backend);
    unsafe { drop(Box::from_raw(state as *mut RecordingRegistry)) };
}

#[test]
fn live2d_loads_zip_bundle_with_mock_cubism_core() {
    let dir = tempfile::tempdir().unwrap();
    let (_model3, zip) = write_bundle(dir.path());
    let mock_lib = build_mock_cubism_core(dir.path());
    if run_in_child(
        "live2d_loads_zip_bundle_with_mock_cubism_core",
        "ANIMA_LIVE2D_ZIP_TEST_CHILD",
        dir.path(),
        Some(&mock_lib),
    ) {
        return;
    }

    // Child: the identical bundle, loaded through the zip path.
    let _ = zip;
    exercise_mock_pipeline(fixture_dir().join("model.zip").to_str().unwrap());
}
