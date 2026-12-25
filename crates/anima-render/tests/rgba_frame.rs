// SPDX-License-Identifier: MIT
//! End-to-end tests for the caller-owned RGBA frame API.
//!
//! These go through the real C ABI and native rasterizers: a deterministic
//! valid VRM builder exercises the shaded 3D output page, and a synthetic but
//! real Spine bundle exercises premultiplied CPU-raster output.

use std::ffi::c_void;
use std::io::{Cursor, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::contract::{airi_render_handle, kind, RenderBackend, TextureRegistry};

#[path = "support/allocations.rs"]
pub mod allocations;
#[path = "support/minimal_vrm.rs"]
mod minimal_vrm;

const OUTPUT_SIZE: u32 = 512;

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
}

unsafe extern "C" fn register(ctx: *mut c_void, _width: u32, _height: u32) -> u32 {
    let state = unsafe { &*ctx.cast::<RegistryState>() };
    state.registered.fetch_add(1, Ordering::SeqCst);
    state.next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release(ctx: *mut c_void, _texture_id: u32) {
    let state = unsafe { &*ctx.cast::<RegistryState>() };
    state.released.fetch_add(1, Ordering::SeqCst);
}

/// Field order drops the backend before its callback context.
struct TestRenderer {
    backend: RenderBackend,
    registry: Box<RegistryState>,
}

impl TestRenderer {
    fn new(kind: i32) -> Self {
        let mut registry = Box::new(RegistryState::new());
        let ctx = (&mut *registry as *mut RegistryState).cast::<c_void>();
        let backend = RenderBackend::try_create(kind, TextureRegistry::new(register, release, ctx))
            .expect("native backend is available");
        Self { backend, registry }
    }
}

const SPINE_MODEL: &str = r#"{
  "skeleton": { "hash": "rgba-frame", "spine": "4.2.18", "x": -16, "y": -16, "width": 32, "height": 32, "images": "./" },
  "bones": [ { "name": "root" } ],
  "slots": [ { "name": "body", "bone": "root", "attachment": "body" } ],
  "skins": [ { "name": "default", "attachments": { "body": { "body": { "width": 32, "height": 32 } } } } ],
  "animations": { "idle": { "bones": { "root": { "rotate": [ { "time": 0, "value": 0 }, { "time": 1, "value": 10 } ] } } } }
}"#;

const SPINE_ATLAS: &str =
    "page.png\nsize:8,8\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,8,8\n";

fn spine_bundle(path: &Path, model: &str) {
    let mut png = Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 128]))
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("encode half-alpha red atlas page");

    let file = std::fs::File::create(path).expect("create Spine ZIP");
    let mut zip = zip::ZipWriter::new(file);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in [
        ("model.json", model.as_bytes()),
        ("model.atlas", SPINE_ATLAS.as_bytes()),
        ("page.png", png.get_ref().as_slice()),
    ] {
        zip.start_file(name, options).expect("start ZIP entry");
        zip.write_all(bytes).expect("write ZIP entry");
    }
    zip.finish().expect("finish Spine ZIP");
}

#[test]
fn vrm_rgba_frame_is_shaded_straight_alpha_and_disposal_clears_output() {
    let fixture = minimal_vrm::expression_fixture();
    let mut renderer = TestRenderer::new(kind::VRM);
    let handle = renderer
        .backend
        .load(fixture.path().to_str().expect("UTF-8 VRM fixture path"))
        .expect("deterministic VRM fixture loads");

    // Start with stale caller bytes: success replaces them with exactly the
    // current output surface, and this straight-alpha VRM page stays intact.
    let mut rgba = vec![0xA5; 17];
    let (width, height) = renderer
        .backend
        .render_rgba_into(handle, 0.0, &mut rgba)
        .expect("render shaded VRM output");
    assert_eq!((width, height), (OUTPUT_SIZE, OUTPUT_SIZE));
    assert_eq!(rgba.len(), (width as usize) * (height as usize) * 4);
    let covered = rgba.chunks_exact(4).filter(|pixel| pixel[3] > 0).count();
    assert!(
        covered > 0,
        "the shaded VRM surface must contain visible pixels"
    );
    assert!(
        covered < (width as usize) * (height as usize),
        "the shaded VRM surface must preserve transparent background"
    );

    let pages = renderer.backend.pages(handle).expect("VRM pages");
    let output = pages.last().expect("last VRM page is the shaded output");
    assert_eq!(output.name, "vrm-output");
    assert!(!output.premultiplied_alpha, "VRM output is straight alpha");
    assert_eq!(rgba, output.pixels, "straight-alpha bytes are unchanged");

    renderer.backend.dispose(handle).expect("dispose VRM");
    renderer
        .backend
        .dispose(handle)
        .expect("dispose is idempotent");
    assert_eq!(
        renderer.registry.released.load(Ordering::SeqCst),
        renderer.registry.registered.load(Ordering::SeqCst),
        "each platform texture is released exactly once"
    );

    let invalid = airi_render_handle {
        id: handle.id,
        texture_id: handle.texture_id,
    };
    assert!(
        renderer
            .backend
            .render_rgba_into(invalid, 1.0 / 60.0, &mut rgba)
            .is_err(),
        "disposed model handles fail"
    );
    assert!(rgba.is_empty(), "failed render publishes no stale pixels");
}

#[test]
fn vrm_repeated_rgba_frames_do_not_clone_source_atlases() {
    // Keep the geometry tiny and make both source maps much larger than its
    // working set. The caller-owned output is already warm when we measure.
    let fixture = minimal_vrm::expression_fixture();
    let bytes = std::fs::read(fixture.path()).unwrap();
    let mut glb = gltf::binary::Glb::from_slice(&bytes).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&glb.json).unwrap();
    let bin = glb.bin.as_mut().unwrap().to_mut();
    let views = json["bufferViews"].as_array_mut().unwrap();
    let original = views.pop().unwrap();
    bin.truncate(original["byteOffset"].as_u64().unwrap() as usize);
    const EDGE: u32 = 256;
    const PAGE_BYTES: usize = (EDGE * EDGE * 4) as usize;
    for color in [[180, 50, 20, 255], [20, 180, 50, 255]] {
        let mut png = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(EDGE, EDGE, image::Rgba(color))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        bin.resize(bin.len().next_multiple_of(4), 0);
        views.push(serde_json::json!({
            "buffer":0, "byteOffset":bin.len(), "byteLength":png.get_ref().len()
        }));
        bin.extend_from_slice(png.get_ref());
    }
    json["buffers"][0]["byteLength"] = bin.len().into();
    json["images"] = serde_json::json!([
        {"bufferView":3,"mimeType":"image/png"}, {"bufferView":4,"mimeType":"image/png"}
    ]);
    json["textures"] = serde_json::json!([{"source":0}, {"source":1}]);
    json["materials"] = serde_json::json!([
        {"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}},
        {"pbrMetallicRoughness":{"baseColorTexture":{"index":1}}}
    ]);
    glb.json = serde_json::to_vec(&json).unwrap().into();
    std::fs::write(fixture.path(), glb.to_vec().unwrap()).unwrap();

    let mut renderer = TestRenderer::new(kind::VRM);
    let handle = renderer
        .backend
        .load(fixture.path().to_str().unwrap())
        .unwrap();
    let pages = renderer.backend.pages(handle).unwrap();
    assert_eq!(pages.len(), 3);
    assert_eq!(&pages[0].pixels[..4], &[180, 50, 20, 255]);
    assert_eq!(&pages[1].pixels[..4], &[20, 180, 50, 255]);
    let mut rgba = Vec::with_capacity(pages[2].pixels.len());
    for _ in 0..3 {
        let (result, _, allocated) = allocations::measure_with_bytes(|| {
            renderer
                .backend
                .render_rgba_into(handle, 1.0 / 60.0, &mut rgba)
        });
        assert_eq!(result.unwrap(), (OUTPUT_SIZE, OUTPUT_SIZE));
        assert!(
            allocated < PAGE_BYTES,
            "frame allocated {allocated} bytes for one triangle"
        );
        assert!(rgba.chunks_exact(4).any(|p| p[3] != 0 && p[0] > p[1]));
    }
}

#[test]
fn spine_idle_reveals_and_hides_an_attachment_without_losing_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reveal.zip");
    let mut model: serde_json::Value = serde_json::from_str(SPINE_MODEL).unwrap();
    model["slots"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"name":"overlay", "bone":"root"}));
    model["skins"][0]["attachments"]["overlay"] =
        serde_json::json!({"body":{"width":32,"height":32}});
    model["animations"]["idle"] = serde_json::json!({
        "slots":{"overlay":{"attachment":[
            {"time":0.0, "name":null}, {"time":0.25, "name":"body"},
            {"time":0.75, "name":null}, {"time":1.0, "name":null}
        ]}}
    });
    spine_bundle(&path, &model.to_string());
    let mut renderer = TestRenderer::new(kind::SPINE);
    let handle = renderer.backend.load(path.to_str().unwrap()).unwrap();
    let mut rgba = Vec::new();
    // Probe off the quad's diagonal so each visible layer contributes once.
    for (dt, alpha) in [
        (0.0, 128),
        (0.375, 192),
        (0.125, 192),
        (0.375, 128),
        (0.5, 192),
    ] {
        let (width, height) = renderer
            .backend
            .render_rgba_into(handle, dt, &mut rgba)
            .unwrap();
        let offset = ((height / 2 * width + width / 3) * 4) as usize;
        assert_eq!(&rgba[offset..offset + 4], &[255, 0, 0, alpha]);
    }
}

#[test]
fn spine_half_red_premultiplied_pixel_is_unpremultiplied_once() {
    let dir = tempfile::tempdir().expect("temp directory");
    let path = dir.path().join("half-red.zip");
    spine_bundle(&path, SPINE_MODEL);

    let mut renderer = TestRenderer::new(kind::SPINE);
    let handle = renderer
        .backend
        .load(path.to_str().expect("UTF-8 fixture path"))
        .expect("valid Spine ZIP loads");
    let mut rgba = Vec::new();
    let (width, height) = renderer
        .backend
        .render_rgba_into(handle, 0.0, &mut rgba)
        .expect("render real Spine CPU raster output");

    assert_eq!((width, height), (OUTPUT_SIZE, OUTPUT_SIZE));
    assert_eq!(rgba.len(), (width as usize) * (height as usize) * 4);
    assert!(
        rgba.chunks_exact(4).any(|pixel| pixel == [255, 0, 0, 128]),
        "premultiplied [128, 0, 0, 128] becomes straight [255, 0, 0, 128]"
    );
    assert!(
        rgba.chunks_exact(4).any(|pixel| pixel == [0, 0, 0, 0]),
        "transparent output remains transparent black"
    );

    renderer
        .backend
        .dispose(handle)
        .expect("dispose Spine model");
    assert_eq!(
        renderer.registry.released.load(Ordering::SeqCst),
        renderer.registry.registered.load(Ordering::SeqCst),
        "Spine disposal releases its output texture"
    );
}
