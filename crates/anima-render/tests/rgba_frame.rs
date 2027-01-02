// SPDX-License-Identifier: MIT
//! End-to-end tests for the caller-owned RGBA frame API.
//!
//! These go through the real C ABI and native rasterizers: a deterministic
//! valid VRM builder exercises the shaded 3D output page.

use std::ffi::c_void;
use std::io::Cursor;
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
