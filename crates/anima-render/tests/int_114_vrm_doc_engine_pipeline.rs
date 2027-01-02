// SPDX-License-Identifier: MIT

//! Deterministic integration tests spanning [`VrmDocument`] parse, [`Engine`]
//! state, [`ModelBundle`] resolution, and the contract frame raster pipeline —
//! exercised only through exact public exports. No `src/`, `Cargo.toml`, or
//! private internals are referenced.

use std::ffi::c_void;
use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::bundle::ModelBundle;
use anima_render::contract::frame::TextureFormat;
use anima_render::contract::{BackendKind, CueStamp, TextureRegistry};
use anima_render::vrm::doc::VrmExtensions;
use anima_render::vrm::engine::Engine;
use anima_render::vrm::lipsync::VisemeWeights;
use anima_render::vrm::VrmDocument;
use anima_render::vrm_native::{VrmNativeRenderer, OUTPUT_SIZE};
use image::RgbaImage;

/// Writes `bytes` to a temp `.vrm` file (auto-removed on drop).
fn temp_vrm(bytes: &[u8]) -> tempfile::NamedTempFile {
    let file = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
    std::fs::write(file.path(), bytes).unwrap();
    file
}

/// Builds a valid minimal GLB byte vector via `gltf::binary::Glb` (no bin).
fn valid_glb(json: &serde_json::Value) -> Vec<u8> {
    let glb = gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(json).unwrap().into(),
        bin: None,
    };
    glb.to_vec().unwrap()
}

/// Minimal VRM 1.0 document JSON with a humanoid and preset expression.
fn vrm1_json() -> serde_json::Value {
    serde_json::json!({
        "asset": { "version": "2.0" },
        "extensionsUsed": ["VRMC_vrm"],
        "extensions": {
            "VRMC_vrm": {
                "humanoid": {
                    "humanBones": {
                        "hips": { "node": 0 },
                        "spine": { "node": 1 }
                    }
                },
                "expressions": {
                    "preset": {
                        "happy": {
                            "morphTargetBinds": [{ "node": 0, "index": 0 }],
                            "isBinary": true
                        }
                    }
                }
            }
        }
    })
}

/// Minimal VRM with a textured triangle and two morph targets (happy, aa),
/// including interleaved vertex data, a base-colour texture, and bin.
fn expression_fixture_bytes() -> Vec<u8> {
    let (json, bin) = triangle_fixture([255; 4]);
    fixture_glb(&json, bin)
}

fn triangle_fixture(base: [u8; 4]) -> (serde_json::Value, Vec<u8>) {
    let mut bin = Vec::new();

    // geometry buffer: positions (36), normals (36), uvs (24),
    // morph1 positions (36), morph2 positions (36), indices (12)
    for p in [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.0, 0.5, 0.0]] {
        for f in p {
            bin.extend_from_slice(&(f as f32).to_le_bytes());
        }
    }
    for _ in 0..3 {
        for f in [0.0, 0.0, 1.0] {
            bin.extend_from_slice(&(f as f32).to_le_bytes());
        }
    }
    for uv in [[0.0, 0.0], [0.5, 0.0], [0.0, 0.5]] {
        for f in uv {
            bin.extend_from_slice(&(f as f32).to_le_bytes());
        }
    }
    for _ in 0..3 {
        for f in [0.25, 0.0, 0.0] {
            bin.extend_from_slice(&(f as f32).to_le_bytes());
        }
    }
    for _ in 0..3 {
        for f in [0.0, 0.5, 0.0] {
            bin.extend_from_slice(&(f as f32).to_le_bytes());
        }
    }
    for i in [0u32, 1, 2] {
        bin.extend_from_slice(&i.to_le_bytes());
    }

    let png = {
        let mut buf = Vec::new();
        RgbaImage::from_pixel(1, 1, image::Rgba(base))
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    };
    let png_start = bin.len();
    bin.extend_from_slice(&png);

    let json = serde_json::json!({
        "asset": { "version": "2.0" },
        "buffers": [
            { "byteLength": bin.len() },
        ],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36 },      // positions
            { "buffer": 0, "byteOffset": 36, "byteLength": 36 },     // normals
            { "buffer": 0, "byteOffset": 72, "byteLength": 24 },     // uvs
            { "buffer": 0, "byteOffset": 96, "byteLength": 36 },     // morph1 positions
            { "buffer": 0, "byteOffset": 132, "byteLength": 36 },    // morph2 positions
            { "buffer": 0, "byteOffset": 168, "byteLength": 12 },    // indices
            { "buffer": 0, "byteOffset": png_start, "byteLength": png.len() }, // texture image
        ],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0.0, 0.0, 0.0], "max": [0.5, 0.5, 0.0] },
            { "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0.0, 0.0, 1.0], "max": [0.0, 0.0, 1.0] },
            { "bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC2", "min": [0.0, 0.0], "max": [0.5, 0.5] },
            { "bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0.25, 0.0, 0.0], "max": [0.25, 0.0, 0.0] },
            { "bufferView": 4, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0.0, 0.5, 0.0], "max": [0.0, 0.5, 0.0] },
            { "bufferView": 5, "componentType": 5125, "count": 3, "type": "SCALAR", "min": [0.0], "max": [2.0] },
        ],
        "images": [{ "bufferView": 6, "mimeType": "image/png" }],
        "textures": [{ "source": 0 }],
        "materials": [{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": [{
            "attributes": { "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 },
            "indices": 5,
            "material": 0,
            "targets": [{ "POSITION": 3 }, { "POSITION": 4 }]
        }]}],
        "extensionsUsed": ["VRMC_vrm"],
        "extensions": {
            "VRMC_vrm": {
                "expressions": {
                    "preset": {
                        "happy": { "morphTargetBinds": [{ "node": 0, "index": 0 }] },
                        "aa": { "morphTargetBinds": [{ "node": 0, "index": 1 }] }
                    }
                }
            }
        }
    });

    (json, bin)
}

fn fixture_glb(json: &serde_json::Value, bin: Vec<u8>) -> Vec<u8> {
    let glb = gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(json).unwrap().into(),
        bin: Some(bin.into()),
    };
    glb.to_vec().unwrap()
}

/// Builds a zip archive from `(name, data)` entries.
fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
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

// ---------------------------------------------------------------------------
// 1–2 — VRM document parse
// ---------------------------------------------------------------------------

/// A valid minimal VRM 1.0 glTF parses: humanoid bones, preset expression,
/// and absent 0.x / spring / mtoon extensions.
#[test]
fn vrm_document_load_valid_vrm1_parses() {
    let file = temp_vrm(&valid_glb(&vrm1_json()));
    let doc = VrmDocument::load(file.path()).expect("minimal valid VRM must load");

    assert_eq!(doc.gltf.as_json().asset.version, "2.0");
    assert!(doc.blob.is_empty(), "no bin chunk must give empty blob");

    let v1 = doc
        .extensions
        .vrm1
        .as_ref()
        .expect("VRMC_vrm must be present");
    assert_eq!(v1.humanoid.bones.get("hips"), Some(&0));
    assert_eq!(v1.humanoid.bones.get("spine"), Some(&1));
    assert_eq!(v1.humanoid.bones.len(), 2);

    let happy = &v1.expressions.preset["happy"];
    assert!(happy.is_binary);
    assert_eq!(happy.morph_target_binds.len(), 1);
    assert_eq!(happy.morph_target_binds[0].node, 0);
    assert_eq!(happy.morph_target_binds[0].index, 0);

    assert!(doc.extensions.vrm0.is_none());
    assert!(doc.extensions.spring_bone1.is_none());
    assert!(doc.extensions.mtoon1.is_empty());
}

/// `VrmExtensions::extract` on a glTF document with no VRM extensions yields
/// all-default empty extensions.
#[test]
fn vrm_extract_missing_extension_yields_defaults() {
    let json = r#"{"asset":{"version":"2.0"}}"#;
    let doc = gltf::Gltf::from_slice(json.as_bytes()).unwrap().document;
    let ext = VrmExtensions::extract(&doc);
    assert!(ext.vrm0.is_none());
    assert!(ext.vrm1.is_none());
    assert!(ext.spring_bone1.is_none());
    assert!(ext.mtoon1.is_empty());
}

// ---------------------------------------------------------------------------
// 3–6 — Engine state
// ---------------------------------------------------------------------------

/// Engine load populates accessors, materials, and textures; out-of-range
/// indices return `None` without panicking.
#[test]
fn vrm_engine_load_accessors_and_bounds() {
    let file = temp_vrm(&expression_fixture_bytes());
    let engine = Engine::load(file.path()).expect("fixture must load");

    assert_eq!(engine.primitive_count(), 1, "fixture has one primitive");
    assert!(engine.vertex_bytes(0).is_some());
    assert!(
        engine.vertex_bytes(1).is_none(),
        "out-of-range primitive must be None"
    );
    assert!(engine.index_bytes(0).is_some());
    assert!(engine.index_bytes(1).is_none());
    assert_eq!(engine.primitive_material(0), Some(0));
    assert_eq!(engine.primitive_material(1), None);

    assert_eq!(engine.material_count(), 1);
    assert!(engine.mtoon(0).is_some());
    assert!(engine.mtoon(1).is_none());
    assert!(engine.material_texture(0).is_some());
    assert!(engine.material_texture(1).is_none());
}

#[test]
fn vrm_idle_lowers_both_elbows_in_their_rest_frames() {
    let (mut json, bin) = triangle_fixture([255; 4]);
    // Attach a triangle's origin at each elbow. Both point along local -X;
    // the right upper arm's half-turn puts its elbow on world +X.
    json["nodes"] = serde_json::json!([
        {"translation": [-0.25, 1.0, 0.0], "children": [1]},
        {"translation": [-1.0, 0.0, 0.0], "mesh": 0},
        {"translation": [0.25, 1.0, 0.0], "rotation": [0.0, 1.0, 0.0, 0.0], "children": [3]},
        {"translation": [-1.0, 0.0, 0.0], "mesh": 1}
    ]);
    let mesh = json["meshes"][0].clone();
    json["meshes"] = serde_json::json!([mesh, mesh]);
    json["extensions"]["VRMC_vrm"] = serde_json::json!({"humanoid": {"humanBones": {
        "leftUpperArm": {"node": 0}, "leftLowerArm": {"node": 1},
        "rightUpperArm": {"node": 2}, "rightLowerArm": {"node": 3}
    }}});
    let file = temp_vrm(&fixture_glb(&json, bin));
    let mut engine = Engine::load(file.path()).unwrap();
    for dt in [0.0, 16.0] {
        engine.tick(dt);
        for (index, side) in [(0, -1.0), (1, 1.0)] {
            let elbow = &engine.vertex_floats(index).unwrap()[..3];
            let outward = side * elbow[0] - 0.25;
            let drop = 1.0 - elbow[1];
            assert!(outward > 0.0 && drop > 0.4, "elbow {index}: {elbow:?}");
            assert!(
                (outward.hypot(drop) - 1.0).abs() < 1e-5,
                "elbow {index}: {elbow:?}"
            );
        }
    }
}

/// `tick` with dt=0 and with a large (clamped) dt keeps all vertex data finite.
#[test]
fn vrm_engine_tick_stability() {
    let mut engine =
        Engine::load(temp_vrm(&expression_fixture_bytes()).path()).expect("fixture must load");

    for _ in 0..30 {
        engine.tick(0.0);
    }
    for i in 0..engine.primitive_count() {
        let floats = engine.vertex_floats(i).expect("primitive exists");
        assert!(!floats.is_empty(), "primitive {i} must have vertex data");
        assert!(
            floats.iter().all(|f| f.is_finite()),
            "primitive {i} non-finite after dt=0 ticks"
        );
    }

    for _ in 0..10 {
        engine.tick(1_000_000.0);
    }
    for i in 0..engine.primitive_count() {
        let floats = engine.vertex_floats(i).expect("primitive exists");
        assert!(
            floats.iter().all(|f| f.is_finite()),
            "primitive {i} non-finite after large-dt ticks"
        );
    }
}

/// Applying an expression weight deterministically changes morphed vertices.
#[test]
fn vrm_engine_expression_changes_vertices() {
    let file = temp_vrm(&expression_fixture_bytes());
    let mut engine = Engine::load(file.path()).expect("fixture must load");
    let mut neutral = Engine::load(file.path()).expect("neutral fixture must load");
    let exprs = engine.available_expressions();
    assert!(!exprs.is_empty(), "fixture should define expressions");
    assert!(exprs.iter().any(|name| name == "happy"));

    engine.set_expression_weight("happy", 1.0);
    for _ in 0..200 {
        engine.tick(16.0);
        neutral.tick(16.0);
    }

    let happy = engine.vertex_floats(0).unwrap();
    let rest = neutral.vertex_floats(0).unwrap();
    let deltas = [0usize, 1, 2].map(|vertex| {
        let offset = vertex * 16;
        [0usize, 1, 2].map(|axis| happy[offset + axis] - rest[offset + axis])
    });
    let changed = deltas.iter().flatten().any(|delta| delta.abs() > 1e-4);
    assert!(
        changed,
        "expression 'happy' should morph at least one vertex"
    );
    for (vertex, [x, y, z]) in deltas.into_iter().enumerate() {
        assert!(
            (x - 0.25).abs() < 1e-4 && y.abs() < 1e-4 && z.abs() < 1e-4,
            "unexpected 'happy' displacement at vertex {vertex}: [{x}, {y}, {z}]"
        );
    }
}

/// Applying five-vowel viseme weights deterministically changes vertices.
#[test]
fn vrm_engine_visemes_changes_vertices() {
    let file = temp_vrm(&expression_fixture_bytes());
    let mut engine = Engine::load(file.path()).expect("fixture must load");
    let mut neutral = Engine::load(file.path()).expect("neutral fixture must load");

    engine.set_visemes(VisemeWeights::new([1.0, 0.0, 0.0, 0.0, 0.0]));
    for _ in 0..200 {
        engine.tick(16.0);
        neutral.tick(16.0);
    }

    let aa = engine.vertex_floats(0).unwrap();
    let rest = neutral.vertex_floats(0).unwrap();
    let deltas = [0usize, 1, 2].map(|vertex| {
        let offset = vertex * 16;
        [0usize, 1, 2].map(|axis| aa[offset + axis] - rest[offset + axis])
    });
    let changed = deltas.iter().flatten().any(|delta| delta.abs() > 1e-4);
    assert!(changed, "viseme 'aa' should morph at least one vertex");
    for (vertex, [x, y, z]) in deltas.into_iter().enumerate() {
        assert!(
            x.abs() < 1e-4 && (y - 0.5).abs() < 1e-4 && z.abs() < 1e-4,
            "unexpected 'aa' displacement at vertex {vertex}: [{x}, {y}, {z}]"
        );
    }
}

// ---------------------------------------------------------------------------
// 7–8 — Bundle resolution
// ---------------------------------------------------------------------------

/// A valid minimal bundle zip extracts, locates entries by extension, and
/// reports a fresh (non-cache-hit) bundle.
#[test]
fn vrm_bundle_valid_extracts_and_locates_entries() {
    let dir = tempfile::tempdir().expect("temp dir");
    let cache_root = dir.path();
    let zip = build_zip(&[
        ("skeleton.json", br#"{"bones":[{"name":"root"}]}"#),
        ("body.atlas", b"atlas data"),
        ("tex.png", &[]),
    ]);
    let bundle = ModelBundle::open_bytes_with_root(&zip, "model", cache_root)
        .expect("valid bundle must open");

    assert!(!bundle.cache_hit, "first open must be a cache miss");
    assert!(!bundle.hash.is_empty(), "hash must be recorded");
    assert!(bundle.root.exists(), "cache root must be created");
    let skeleton: &[u8] = br#"{"bones":[{"name":"root"}]}"#;
    let expected: [(&str, &[u8]); 3] = [
        ("skeleton.json", skeleton),
        ("body.atlas", b"atlas data"),
        ("tex.png", &[]),
    ];
    assert_eq!(bundle.entries.len(), expected.len());
    for (entry, (name, bytes)) in bundle.entries.iter().zip(expected) {
        assert_eq!(entry.zip_path, name);
        assert_eq!(entry.extracted_path, bundle.root.join(name));
        assert!(entry.extracted_path.is_file(), "missing {name}");
        assert_eq!(entry.len, bytes.len() as u64, "size of {name}");
        assert_eq!(
            bundle.read_entry(entry).expect("read member"),
            bytes,
            "{name}"
        );
    }

    let json_entries = bundle.find(&["json"]);
    assert_eq!(json_entries.len(), 1);
    let first = bundle.find_first("json").expect("locate skeleton.json");
    let skeleton_path = bundle.root.join("skeleton.json");
    for entry in [json_entries[0], first] {
        assert_eq!(entry.zip_path, "skeleton.json");
        assert_eq!(entry.extracted_path, skeleton_path);
        assert_eq!(bundle.read_entry(entry).expect("read skeleton"), skeleton);
    }
}

/// Reopening the same archive bytes hits the cache with the same root, hash,
/// and entries.
#[test]
fn vrm_bundle_cache_hit_same_root_and_entries() {
    let dir = tempfile::tempdir().expect("temp dir");
    let cache_root = dir.path();
    let zip = build_zip(&[
        ("skeleton.json", br#"{"bones":[{"name":"root"}]}"#),
        ("body.atlas", b"atlas data"),
    ]);
    let bundle = ModelBundle::open_bytes_with_root(&zip, "model", cache_root).expect("first open");
    let bundle2 = ModelBundle::open_bytes_with_root(&zip, "model", cache_root)
        .expect("reopen must hit cache");

    assert!(bundle2.cache_hit, "reopen must be a cache hit");
    assert_eq!(bundle2.root, bundle.root, "cache root must be stable");
    assert_eq!(bundle2.hash, bundle.hash, "hash must be stable");
    assert_eq!(
        bundle2.entries.len(),
        bundle.entries.len(),
        "entries must match"
    );
}

// ---------------------------------------------------------------------------
// 9–10 — Contract frame raster pipeline
// ---------------------------------------------------------------------------

#[test]
fn vrm_emission_multiplies_the_sampled_rgb_and_preserves_base_alpha() {
    let (mut json, mut bin) = triangle_fixture([0, 140, 0, 128]);
    // The triangle spans u = 0..0.5; only the second texel emits light.
    let mut emission = RgbaImage::new(4, 1);
    emission.put_pixel(1, 0, image::Rgba([255, 0, 255, 0]));
    let mut png = std::io::Cursor::new(Vec::new());
    emission
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let offset = bin.len().next_multiple_of(4);
    bin.resize(offset, 0);
    bin.extend_from_slice(png.get_ref());
    json["buffers"][0]["byteLength"] = serde_json::json!(bin.len());
    json["bufferViews"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "buffer": 0, "byteOffset": offset, "byteLength": png.get_ref().len()
        }));
    json["images"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "bufferView": 7, "mimeType": "image/png"
        }));
    json["textures"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"source": 1}));
    json["materials"][0]["emissiveFactor"] = serde_json::json!([0.5, 1.0, 0.25]);
    json["materials"][0]["emissiveTexture"] = serde_json::json!({"index": 1});
    let file = temp_vrm(&fixture_glb(&json, bin));
    let state = RegistryState {
        registered: AtomicU32::new(0),
        released: AtomicU32::new(0),
        next: AtomicU32::new(1),
    };
    let ctx = &state as *const RegistryState as *mut c_void;
    let registry = TextureRegistry::new(register_cb, release_cb, ctx);
    let mut renderer = VrmNativeRenderer::create(registry);
    let (handle, frame) = renderer.load(file.path().to_str().unwrap()).unwrap();
    let pages = renderer.pages(handle).unwrap();
    assert_eq!(
        pages.len(),
        2,
        "the emission mask is not a platform texture"
    );
    assert_eq!(
        frame.geometry.draws[0].page, 1,
        "draw must target the shaded output page"
    );
    let output = pages.last().unwrap();
    let pixel = |x: u32| {
        let offset = ((output.height * 7 / 8 * output.width + x) * 4) as usize;
        &output.pixels[offset..offset + 4]
    };
    let unlit = pixel(output.width / 8);
    assert_eq!(
        unlit,
        [0, 127, 0, 128],
        "black emission must preserve the shaded green base"
    );
    assert_eq!(pixel(output.width * 5 / 8), [128, 127, 64, 128]);
    renderer.dispose(handle).unwrap();
    assert_eq!(
        state.released.load(Ordering::SeqCst),
        state.registered.load(Ordering::SeqCst)
    );
}

/// The contract pipeline (`load` -> `pages` -> `render`) resolves a frame:
/// base-colour page plus the `OUTPUT_SIZE` shaded output surface, and
/// non-empty geometry on every tick.
#[test]
fn contract_frame_raster_pipeline_produces_frame() {
    let state = Box::new(RegistryState {
        registered: AtomicU32::new(0),
        released: AtomicU32::new(0),
        next: AtomicU32::new(1),
    });
    let ctx = &*state as *const RegistryState as *mut c_void;
    let registry = TextureRegistry::new(register_cb, release_cb, ctx);
    let mut renderer = VrmNativeRenderer::create(registry);

    let file = temp_vrm(&expression_fixture_bytes());
    let (handle, frame) = renderer
        .load(file.path().to_str().unwrap())
        .expect("textured VRM must load through the contract");
    assert!(
        state.registered.load(Ordering::SeqCst) > 0,
        "load must mint textures"
    );

    assert!(
        !frame.geometry.vertices.is_empty(),
        "first frame must resolve vertices"
    );
    assert!(
        !frame.geometry.indices.is_empty(),
        "first frame must resolve indices"
    );
    assert!(
        !frame.geometry.draws.is_empty(),
        "first frame must resolve draws"
    );

    let pages = renderer.pages(handle).expect("pages must be resolvable");
    assert_eq!(
        pages.len(),
        2,
        "one base-colour page plus the shaded output surface"
    );
    let output = pages.last().expect("output page is last");
    assert_eq!(output.name, "vrm-output");
    assert_eq!(output.width, OUTPUT_SIZE);
    assert_eq!(output.height, OUTPUT_SIZE);
    assert_eq!(output.format, TextureFormat::Rgba8);
    assert_eq!(
        output.pixels.len(),
        (OUTPUT_SIZE as usize * OUTPUT_SIZE as usize * 4),
        "output surface is tightly packed RGBA8"
    );

    // Rendering advances time and re-shades without resizing the output.
    let frame2 = renderer
        .render(handle, 1.0 / 60.0)
        .expect("render must succeed");
    assert!(
        !frame2.geometry.vertices.is_empty(),
        "rendered frame must have vertices"
    );
    let pages2 = renderer.pages(handle).expect("pages after render");
    let output2 = pages2.last().expect("output page after render");
    assert_eq!(output2.width, OUTPUT_SIZE);
    assert_eq!(output2.height, OUTPUT_SIZE);

    renderer.dispose(handle).expect("dispose must succeed");
}

/// `BackendKind` round-trips through its frozen wire indices and rejects
/// unknowns; `CueStamp` carries seq/ts_ms verbatim and defaults to zero.
#[test]
fn contract_backend_kind_cue_wire_roundtrip() {
    let pairs = [(BackendKind::Vrm, 0), (BackendKind::Inochi2D, 4)];
    for (kind, wire) in pairs {
        assert_eq!(kind.to_wire(), wire);
        assert_eq!(BackendKind::from_wire(wire), Some(kind));
    }
    assert_eq!(BackendKind::from_wire(-1), None);
    assert_eq!(BackendKind::from_wire(1), None);
    assert_eq!(BackendKind::from_wire(2), None);
    assert_eq!(BackendKind::from_wire(3), None);
    assert_eq!(BackendKind::from_wire(i32::MIN), None);
    assert_eq!(BackendKind::from_wire(i32::MAX), None);

    let stamp = CueStamp {
        seq: 42,
        ts_ms: 9_876_543,
    };
    assert_eq!(stamp.seq, 42);
    assert_eq!(stamp.ts_ms, 9_876_543);

    let default = CueStamp::default();
    assert_eq!(default.seq, 0);
    assert_eq!(default.ts_ms, 0);
}

struct RegistryState {
    registered: AtomicU32,
    released: AtomicU32,
    next: AtomicU32,
}

unsafe extern "C" fn register_cb(ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    let state = unsafe { &*(ctx as *const RegistryState) };
    state.registered.fetch_add(1, Ordering::SeqCst);
    state.next.fetch_add(1, Ordering::SeqCst)
}

unsafe extern "C" fn release_cb(ctx: *mut c_void, _id: u32) {
    let state = unsafe { &*(ctx as *const RegistryState) };
    state.released.fetch_add(1, Ordering::SeqCst);
}
