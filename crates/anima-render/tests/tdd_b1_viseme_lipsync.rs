// SPDX-License-Identifier: MIT
//! Red->green contract tests for five-vowel viseme lip-sync across the frozen
//! C ABI, VRM expression presets, and MMD vowel morph slots.

use std::ffi::{c_char, c_void, CString};
use std::sync::atomic::{AtomicU32, Ordering};

#[path = "../../anima-mmd/tests/common/mod.rs"]
mod common;

#[repr(C)]
struct Backend {
    _p: [u8; 0],
}
use anima_render::contract::ffi::{
    airi_render_draw as Draw, airi_render_handle as Handle, airi_render_vertex as Vertex,
};

type Register = unsafe extern "C" fn(*mut c_void, u32, u32) -> u32;
type Release = unsafe extern "C" fn(*mut c_void, u32);

unsafe extern "C" {
    fn airi_render_create(
        kind: i32,
        register: Option<Register>,
        release: Option<Release>,
        ctx: *mut c_void,
    ) -> *mut Backend;
    fn airi_render_destroy(backend: *mut Backend);
    fn airi_render_load(backend: *mut Backend, path: *const c_char, out: *mut Handle) -> i32;
    fn airi_render_frame_counts(
        backend: *mut Backend,
        handle: Handle,
        vertices: *mut usize,
        indices: *mut usize,
        draws: *mut usize,
    );
    fn airi_render_render(
        backend: *mut Backend,
        handle: Handle,
        dt: f32,
        vertices: *mut Vertex,
        vertex_cap: usize,
        indices: *mut u32,
        index_cap: usize,
        draws: *mut Draw,
        draw_cap: usize,
    ) -> i32;
    fn airi_render_set_lip_sync(backend: *mut Backend, handle: Handle, weight: f32) -> i32;
    fn airi_render_get_lip_sync(backend: *mut Backend, handle: Handle, weight: *mut f32) -> i32;
    fn airi_render_set_visemes(
        backend: *mut Backend,
        handle: Handle,
        aa: f32,
        ih: f32,
        ou: f32,
        ee: f32,
        oh: f32,
    ) -> i32;
    fn airi_render_get_visemes(
        backend: *mut Backend,
        handle: Handle,
        aa: *mut f32,
        ih: *mut f32,
        ou: *mut f32,
        ee: *mut f32,
        oh: *mut f32,
    ) -> i32;
    fn airi_render_dispose(backend: *mut Backend, handle: Handle) -> i32;
}

struct Registry {
    next: AtomicU32,
}
unsafe extern "C" fn register(ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    let state = &*(ctx as *const Registry);
    state.next.fetch_add(1, Ordering::SeqCst)
}
unsafe extern "C" fn release(_ctx: *mut c_void, _id: u32) {}

struct Harness {
    backend: *mut Backend,
    registry: *mut Registry,
}

impl Harness {
    fn new(kind: i32) -> Self {
        let registry = Box::into_raw(Box::new(Registry {
            next: AtomicU32::new(1),
        }));
        let backend = unsafe {
            airi_render_create(kind, Some(register), Some(release), registry as *mut c_void)
        };
        assert!(!backend.is_null());
        Self { backend, registry }
    }

    fn load(&self, path: &std::path::Path) -> Handle {
        let text = CString::new(path.to_str().expect("utf8")).unwrap();
        let mut handle = Handle {
            id: 0,
            texture_id: 0,
        };
        assert_eq!(
            unsafe { airi_render_load(self.backend, text.as_ptr(), &mut handle) },
            0
        );
        handle
    }

    fn render_vertex0_x(&self, handle: Handle) -> f32 {
        let (mut vc, mut ic, mut dc) = (0usize, 0usize, 0usize);
        unsafe { airi_render_frame_counts(self.backend, handle, &mut vc, &mut ic, &mut dc) };
        assert!(vc > 0, "fixture must emit vertices");
        let mut vertices = vec![Vertex::default(); vc];
        let mut indices = vec![0u32; ic];
        let mut draws = vec![Draw::default(); dc];
        assert_eq!(
            unsafe {
                airi_render_render(
                    self.backend,
                    handle,
                    0.0,
                    vertices.as_mut_ptr(),
                    vc,
                    indices.as_mut_ptr(),
                    ic,
                    draws.as_mut_ptr(),
                    dc,
                )
            },
            0
        );
        vertices[0].x
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        unsafe {
            airi_render_destroy(self.backend);
            drop(Box::from_raw(self.registry));
        }
    }
}

fn vrm_fixture() -> tempfile::NamedTempFile {
    let mut bin = Vec::new();
    let mut push_vec3 = |v: [f32; 3]| {
        for x in v {
            bin.extend_from_slice(&x.to_le_bytes());
        }
    };
    for vertex in [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        push_vec3(vertex);
    }
    for target in 0..5 {
        let mut verts = vec![[0.0_f32; 3]; 3];
        verts[0][0] = 0.1 * (target as f32 + 1.0);
        for v in &verts {
            push_vec3(*v);
        }
    }
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png_len = png.get_ref().len();
    let png_offset = bin.len();
    bin.extend_from_slice(png.get_ref());

    let mut views = Vec::new();
    for index in 0..6 {
        views.push(serde_json::json!({
            "buffer": 0, "byteOffset": index * 36, "byteLength": 36
        }));
    }
    views.push(serde_json::json!({
        "buffer": 0, "byteOffset": png_offset, "byteLength": png_len
    }));
    let mut accessors = vec![serde_json::json!({
        "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
        "min": [0, 0, 0], "max": [1, 1, 0]
    })];
    for index in 0..5 {
        accessors.push(serde_json::json!({
            "bufferView": index + 1, "componentType": 5126, "count": 3, "type": "VEC3",
            "min": [0, 0, 0], "max": [0.1 * (index as f32 + 1.0), 0, 0]
        }));
    }
    let targets: Vec<_> = (0..5)
        .map(|i| serde_json::json!({"POSITION": i + 1}))
        .collect();
    let presets: serde_json::Map<String, serde_json::Value> = ["aa", "ih", "ou", "ee", "oh"]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            (
                name.to_string(),
                serde_json::json!({"morphTargetBinds": [{"node": 0, "index": i, "weight": 1}]}),
            )
        })
        .collect();
    let json = serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views,
        "accessors": accessors,
        "images": [{"bufferView": 6, "mimeType": "image/png"}],
        "textures": [{"source": 0}],
        "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{
            "attributes": {"POSITION": 0}, "material": 0, "targets": targets
        }]}],
        "extensionsUsed": ["VRMC_vrm"],
        "extensions": {"VRMC_vrm": {"expressions": {"preset": presets}}}
    });
    let glb = gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(&json).unwrap().into(),
        bin: Some(bin.into()),
    };
    let file = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
    std::fs::write(file.path(), glb.to_vec().unwrap()).unwrap();
    file
}

const ENC: u8 = common::ENC_UTF8;

fn w_vertex(buf: &mut Vec<u8>, x: f32, y: f32, z: f32) {
    common::w_f32(buf, x);
    common::w_f32(buf, y);
    common::w_f32(buf, z);
    for v in [0.0_f32, 1.0, 0.0, 0.0, 0.0] {
        common::w_f32(buf, v);
    }
    common::w_u8(buf, 0);
    common::w_index_signed(buf, 2, 0);
    common::w_f32(buf, 1.0);
}

fn w_vertex_morph(buf: &mut Vec<u8>, name: &str, global: &str, delta: [f32; 3]) {
    common::w_str(buf, ENC, name);
    common::w_str(buf, ENC, global);
    common::w_u8(buf, 4);
    common::w_u8(buf, anima_mmd::morph_types::VERTEX);
    common::w_u32(buf, 1);
    common::w_index_unsigned(buf, 2, 0);
    for v in delta {
        common::w_f32(buf, v);
    }
}

fn mmd_fixture() -> tempfile::NamedTempFile {
    let mut buf = common::base_header(ENC, 0);
    common::w_names(&mut buf, ENC);
    common::w_u32(&mut buf, 3);
    w_vertex(&mut buf, -1.0, 0.0, 0.0);
    w_vertex(&mut buf, 1.0, 0.0, 0.0);
    w_vertex(&mut buf, 0.0, 2.0, 0.0);
    common::w_u32(&mut buf, 3);
    for i in [0_u32, 1, 2] {
        common::w_index_unsigned(&mut buf, 2, i);
    }
    common::w_u32(&mut buf, 0);
    common::w_u32(&mut buf, 1);
    // material
    common::w_str(&mut buf, ENC, "body");
    common::w_str(&mut buf, ENC, "body");
    for v in [0.8_f32, 0.8, 0.8, 1.0] {
        common::w_f32(&mut buf, v);
    }
    for v in [0.0_f32; 3] {
        common::w_f32(&mut buf, v);
    }
    common::w_f32(&mut buf, 0.0);
    for v in [0.2_f32, 0.2, 0.2] {
        common::w_f32(&mut buf, v);
    }
    common::w_u8(&mut buf, 0x10);
    for v in [0.0_f32, 0.0, 0.0, 1.0] {
        common::w_f32(&mut buf, v);
    }
    common::w_f32(&mut buf, 1.0);
    common::w_index_signed(&mut buf, 1, -1);
    common::w_index_signed(&mut buf, 1, -1);
    common::w_u8(&mut buf, 0);
    common::w_u8(&mut buf, 0);
    common::w_index_signed(&mut buf, 1, -1);
    common::w_str(&mut buf, ENC, "");
    common::w_u32(&mut buf, 3);
    // one bone
    common::w_u32(&mut buf, 1);
    common::w_str(&mut buf, ENC, "センター");
    common::w_str(&mut buf, ENC, "center");
    for v in [0.0_f32; 3] {
        common::w_f32(&mut buf, v);
    }
    common::w_index_signed(&mut buf, 2, -1);
    common::w_i32(&mut buf, 0);
    common::w_u16(&mut buf, 0x0002 | 0x0010);
    for v in [0.0_f32, -1.0, 0.0] {
        common::w_f32(&mut buf, v);
    }
    // five vowel morphs
    common::w_u32(&mut buf, 5);
    let names = [
        ("あ", "a"),
        ("い", "i"),
        ("う", "u"),
        ("え", "e"),
        ("お", "o"),
    ];
    for (index, (name, global)) in names.iter().enumerate() {
        w_vertex_morph(
            &mut buf,
            name,
            global,
            [0.1 * (index as f32 + 1.0), 0.0, 0.0],
        );
    }
    common::w_u32(&mut buf, 0);
    common::w_u32(&mut buf, 0);
    common::w_u32(&mut buf, 0);
    let file = tempfile::Builder::new().suffix(".pmx").tempfile().unwrap();
    std::fs::write(file.path(), buf).unwrap();
    file
}

#[test]
fn vrm_drives_five_vowel_presets_and_preserves_scalar_lip_sync() {
    let fixture = vrm_fixture();
    let harness = Harness::new(0);
    let handle = harness.load(fixture.path());
    let base = harness.render_vertex0_x(handle);
    for (channel, delta) in [0.1_f32, 0.2, 0.3, 0.4, 0.5].iter().enumerate() {
        let mut weights = [0.0_f32; 5];
        weights[channel] = 0.5;
        assert_eq!(
            unsafe {
                airi_render_set_visemes(
                    harness.backend,
                    handle,
                    weights[0],
                    weights[1],
                    weights[2],
                    weights[3],
                    weights[4],
                )
            },
            0
        );
        let moved = harness.render_vertex0_x(handle);
        assert!(
            ((moved - base) - 0.5 * delta).abs() < 1e-4,
            "channel {channel}: moved {moved}, base {base}, delta {delta}"
        );
    }
    let mut out = [9.0_f32; 5];
    assert_eq!(
        unsafe {
            airi_render_get_visemes(
                harness.backend,
                handle,
                &mut out[0],
                &mut out[1],
                &mut out[2],
                &mut out[3],
                &mut out[4],
            )
        },
        0
    );
    assert_eq!(out, [0.0, 0.0, 0.0, 0.0, 0.5]);
    assert_eq!(
        unsafe {
            airi_render_set_visemes(
                harness.backend,
                handle,
                f32::NAN,
                2.0,
                -1.0,
                f32::INFINITY,
                0.25,
            )
        },
        0
    );
    let mut out = [9.0_f32; 5];
    assert_eq!(
        unsafe {
            airi_render_get_visemes(
                harness.backend,
                handle,
                &mut out[0],
                &mut out[1],
                &mut out[2],
                &mut out[3],
                &mut out[4],
            )
        },
        0
    );
    assert_eq!(out, [0.0, 1.0, 0.0, 0.0, 0.25]);
    // Legacy scalar channel still works after explicit viseme mode.
    assert_eq!(
        unsafe { airi_render_set_lip_sync(harness.backend, handle, 0.8) },
        0
    );
    let scalar = harness.render_vertex0_x(handle);
    assert!(
        (scalar - base - 0.8 * 0.1).abs() < 1e-4,
        "scalar {scalar} base {base}"
    );
    let missing = Handle {
        id: 999,
        texture_id: 0,
    };
    assert_ne!(
        unsafe { airi_render_set_visemes(harness.backend, missing, 0.1, 0.0, 0.0, 0.0, 0.0) },
        0
    );
    assert_ne!(
        unsafe {
            airi_render_get_visemes(
                harness.backend,
                missing,
                &mut out[0],
                &mut out[1],
                &mut out[2],
                &mut out[3],
                &mut out[4],
            )
        },
        0
    );
    assert_eq!(
        unsafe { airi_render_set_lip_sync(harness.backend, handle, 0.0) },
        0
    );
    assert_eq!(
        unsafe { airi_render_set_visemes(harness.backend, handle, 0.0, 0.0, 0.0, 0.0, 0.0) },
        0
    );
    assert_eq!(unsafe { airi_render_dispose(harness.backend, handle) }, 0);
}

const SPINE_ATLAS: &str =
    "synthetic.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,32,32\n";
const SPINE_SKEL: &str = r#"{
    "skeleton": { "hash": "synthetic", "spine": "4.2.18", "x": -16, "y": -16, "width": 32, "height": 32, "fps": 30, "images": "./" },
    "bones": [ { "name": "root" } ],
    "slots": [ { "name": "body", "bone": "root", "attachment": "body" } ],
    "skins": [ { "name": "default", "attachments": {
      "body": { "body": { "width": 32, "height": 32, "x": 0, "y": 0 } }
    } } ]
}"#;

fn spine_fixture() -> tempfile::NamedTempFile {
    let mut out = vec![1u8, 0u8];
    out.extend_from_slice(&(SPINE_SKEL.len() as u32).to_le_bytes());
    out.extend_from_slice(SPINE_SKEL.as_bytes());
    out.extend_from_slice(&(SPINE_ATLAS.len() as u32).to_le_bytes());
    out.extend_from_slice(SPINE_ATLAS.as_bytes());
    let file = tempfile::Builder::new()
        .suffix(".spine")
        .tempfile()
        .unwrap();
    std::fs::write(file.path(), out).unwrap();
    file
}

#[test]
fn spine_falls_back_to_max_weight_and_null_backend_is_rejected() {
    let fixture = spine_fixture();
    let harness = Harness::new(1);
    let handle = harness.load(fixture.path());
    assert_eq!(
        unsafe { airi_render_set_visemes(harness.backend, handle, 0.1, 0.3, 0.2, 0.6, 0.4) },
        0
    );
    let mut lip = -1.0f32;
    assert_eq!(
        unsafe { airi_render_get_lip_sync(harness.backend, handle, &mut lip) },
        0
    );
    assert!(
        (lip - 0.6).abs() < 1e-6,
        "fallback should use max weight, got {lip}"
    );
    let mut out = [9.0f32; 5];
    assert_eq!(
        unsafe {
            airi_render_get_visemes(
                harness.backend,
                handle,
                &mut out[0],
                &mut out[1],
                &mut out[2],
                &mut out[3],
                &mut out[4],
            )
        },
        0
    );
    assert_eq!(out, [0.1, 0.3, 0.2, 0.6, 0.4]);
    assert_eq!(
        unsafe {
            airi_render_set_visemes(
                std::ptr::null_mut(),
                handle,
                f32::NAN,
                2.0,
                f32::NEG_INFINITY,
                -1.0,
                0.5,
            )
        },
        1
    );
    assert_eq!(
        unsafe {
            airi_render_get_visemes(
                std::ptr::null_mut(),
                handle,
                &mut out[0],
                &mut out[1],
                &mut out[2],
                &mut out[3],
                &mut out[4],
            )
        },
        1
    );
    let missing = Handle {
        id: 999,
        texture_id: 0,
    };
    assert_eq!(
        unsafe { airi_render_set_visemes(harness.backend, missing, 0.1, 0.0, 0.0, 0.0, 0.0) },
        2
    );
    assert_eq!(
        unsafe {
            airi_render_get_visemes(
                harness.backend,
                missing,
                &mut out[0],
                &mut out[1],
                &mut out[2],
                &mut out[3],
                &mut out[4],
            )
        },
        2
    );
    assert_eq!(unsafe { airi_render_dispose(harness.backend, handle) }, 0);
}

#[test]
fn mmd_drives_five_vowel_slots_all_channel_sanitization_and_scalar_reset() {
    let fixture = mmd_fixture();
    let harness = Harness::new(2);
    let handle = harness.load(fixture.path());
    let base = harness.render_vertex0_x(handle);
    assert_eq!(
        unsafe { airi_render_set_visemes(harness.backend, handle, 0.1, 0.2, 0.3, 0.4, 0.5) },
        0
    );
    let mut out = [9.0_f32; 5];
    assert_eq!(
        unsafe {
            airi_render_get_visemes(
                harness.backend,
                handle,
                &mut out[0],
                &mut out[1],
                &mut out[2],
                &mut out[3],
                &mut out[4],
            )
        },
        0
    );
    assert_eq!(out, [0.1, 0.2, 0.3, 0.4, 0.5]);
    let mixed = harness.render_vertex0_x(handle);
    let expected = 0.1 * 0.1 + 0.2 * 0.2 + 0.3 * 0.3 + 0.4 * 0.4 + 0.5 * 0.5;
    assert!(
        ((mixed - base) - expected).abs() < 1e-4,
        "mixed {mixed}, base {base}, expected {expected}"
    );
    assert_eq!(
        unsafe {
            airi_render_set_visemes(
                harness.backend,
                handle,
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
                2.0,
                -1.0,
            )
        },
        0
    );
    let mut out = [9.0_f32; 5];
    assert_eq!(
        unsafe {
            airi_render_get_visemes(
                harness.backend,
                handle,
                &mut out[0],
                &mut out[1],
                &mut out[2],
                &mut out[3],
                &mut out[4],
            )
        },
        0
    );
    assert_eq!(out, [0.0, 0.0, 0.0, 1.0, 0.0]);
    let sanitized = harness.render_vertex0_x(handle);
    assert!(
        (sanitized - base - 0.4).abs() < 1e-4,
        "sanitized {sanitized} base {base}"
    );
    // Switching back to scalar lip-sync clears the other vowel slots.
    assert_eq!(
        unsafe { airi_render_set_lip_sync(harness.backend, handle, 0.5) },
        0
    );
    let scalar = harness.render_vertex0_x(handle);
    assert!(
        (scalar - base - 0.5 * 0.7 * 0.1).abs() < 1e-4,
        "scalar {scalar} base {base}"
    );
    let missing = Handle {
        id: 999,
        texture_id: 0,
    };
    assert_ne!(
        unsafe { airi_render_set_visemes(harness.backend, missing, 0.1, 0.0, 0.0, 0.0, 0.0) },
        0
    );
    assert_ne!(
        unsafe {
            airi_render_get_visemes(
                harness.backend,
                missing,
                &mut out[0],
                &mut out[1],
                &mut out[2],
                &mut out[3],
                &mut out[4],
            )
        },
        0
    );
    assert_eq!(
        unsafe { airi_render_set_lip_sync(harness.backend, handle, 0.0) },
        0
    );
    assert_eq!(
        unsafe { airi_render_set_visemes(harness.backend, handle, 0.0, 0.0, 0.0, 0.0, 0.0) },
        0
    );
    assert_eq!(unsafe { airi_render_dispose(harness.backend, handle) }, 0);
}
