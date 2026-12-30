// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `anima_render::vrm_native::raster`
//! public exports only: [`rasterize`], [`Camera`], [`Image`], [`RasterTarget`],
//! [`shading::shade_fragment`], [`shading::MToonParams`], plus the
//! engine/document pub exports used to build VRM fixtures. No `src/` edits.

use std::collections::HashMap;
use std::path::PathBuf;

use anima_render::raster::sample_base_color;
use anima_render::raster::{Camera, Image, RasterTarget, Sample};
use anima_render::vrm::doc::Vrm1;
use anima_render::vrm::engine::Engine;
use anima_render::vrm::materials::MtoonParams;
use anima_render::vrm::VrmDocument;
use anima_render::vrm_native::raster::{rasterize, shading::shade_fragment};

fn glb(doc_value: serde_json::Value, bin: Vec<u8>) -> (PathBuf, tempfile::NamedTempFile) {
    let root: gltf::json::Root = serde_json::from_value(doc_value).unwrap();
    let glb = gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(&root).unwrap().into(),
        bin: Some(bin.into()),
    };
    let file = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
    std::fs::write(file.path(), glb.to_vec().unwrap()).unwrap();
    (file.path().to_path_buf(), file)
}

fn positions_accessor(count: usize) -> serde_json::Value {
    serde_json::json!({
        "bufferView": 0, "byteOffset": 0, "componentType": 5126,
        "count": count, "type": "VEC3",
        "min": [0.0, 0.0, 0.0], "max": [0.0, 0.0, 0.0]
    })
}

fn engine_with_positions(positions: &[[f32; 3]]) -> Engine {
    let mut bin = Vec::new();
    for p in positions {
        for v in p {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    let doc = serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
        "accessors": [positions_accessor(positions.len())],
        "materials": [{}],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{
            "attributes": {"POSITION": 0}, "material": 0
        }]}],
        "extensionsUsed": ["VRMC_vrm"],
        "extensions": {"VRMC_vrm": {}}
    });
    let (path, _temp) = glb(doc, bin);
    Engine::load(&path).unwrap()
}

fn rasterize_positions(positions: &[[f32; 3]], width: u32, height: u32) -> RasterTarget {
    let engine = engine_with_positions(positions);
    let mut target = RasterTarget::new(width, height);
    rasterize(
        &mut target,
        &engine,
        &[],
        &HashMap::new(),
        &HashMap::new(),
        &Camera::default(),
    );
    target
}

fn assert_cleared(target: &RasterTarget) {
    assert!(
        target.pixels.iter().all(|&p| p == 0),
        "degenerate/clipped geometry must not write colour: {:?}",
        target.pixels
    );
    assert!(
        target.depth.iter().all(|d| d.is_infinite()),
        "degenerate/clipped geometry must not write depth: {:?}",
        target.depth
    );
}

fn px(target: &RasterTarget, x: usize, y: usize) -> [u8; 4] {
    let o = (y * target.width as usize + x) * 4;
    target.pixels[o..o + 4].try_into().unwrap()
}

fn default_params() -> MtoonParams {
    MtoonParams {
        base_color: [1.0, 1.0, 1.0, 1.0],
        shade_color: [0.5, 0.5, 0.5, 1.0],
        toon_shades: vec![0.0, 1.0],
        ..MtoonParams::default()
    }
}

fn sample_normal(normal: [f32; 3]) -> Sample {
    Sample {
        u: 0.0,
        v: 0.0,
        normal,
        depth: 0.0,
    }
}

// ---------------------------------------------------------------------------
// Degenerate / clipped geometry through the public rasterize path.
// ---------------------------------------------------------------------------

/// Collinear triangle projects to zero screen area → nothing written.
#[test]
fn degenerate_collinear_triangle_leaves_target_cleared() {
    let target = rasterize_positions(&[[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [1.0, 0.0, 0.0]], 8, 8);
    assert_cleared(&target);
}

/// Two vertices cannot form a triangle → target stays cleared.
#[test]
fn two_vertices_leaves_target_cleared() {
    let target = rasterize_positions(&[[0.0, 0.0, 0.0], [1.0, 1.0, 0.0]], 8, 8);
    assert_cleared(&target);
}

/// Fully out-of-bounds triangle is clipped without writing or panicking.
#[test]
fn fully_out_of_bounds_triangle_is_clipped() {
    let target = rasterize_positions(
        &[
            [100.0, 100.0, 0.0],
            [101.0, 100.0, 0.0],
            [100.0, 101.0, 0.0],
        ],
        8,
        8,
    );
    assert_cleared(&target);
}

/// Partially visible triangle writes only in-bounds pixels.
#[test]
fn partially_visible_triangle_only_writes_in_bounds() {
    let target = rasterize_positions(
        &[[-10.0, -1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 1.0, 0.0]],
        8,
        8,
    );
    assert_ne!(px(&target, 0, 4), [0, 0, 0, 0], "visible corner shaded");
    assert_eq!(px(&target, 7, 4), [0, 0, 0, 0], "right of triangle clear");
    assert_eq!(px(&target, 0, 0), [0, 0, 0, 0], "above triangle clear");
    assert!(
        target.depth.iter().all(|d| !d.is_nan()),
        "no NaN depth from clipping"
    );
}

// ---------------------------------------------------------------------------
// Material / page mapping edge cases through public rasterize.
// ---------------------------------------------------------------------------

/// Engine with one material and no pages → default white base colour, shaded.
#[test]
fn default_material_no_pages_shades_white_base() {
    let engine = engine_with_positions(&[[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]]);
    let mut target = RasterTarget::new(16, 16);
    rasterize(
        &mut target,
        &engine,
        &[],
        &HashMap::new(),
        &HashMap::new(),
        &Camera::default(),
    );
    assert!(
        target.pixels.iter().any(|&p| p != 0),
        "triangle must shade something"
    );

    let camera = Camera {
        scale: 8.0,
        ..Camera::default()
    };
    let mut target = RasterTarget::new(16, 16);
    rasterize(
        &mut target,
        &engine,
        &[],
        &HashMap::new(),
        &HashMap::new(),
        &camera,
    );
    // The +Z normal gives round(255 * (0.7 + 0.3 * 0.7 / sqrt(1.01))) on the default ramp.
    assert_eq!(px(&target, 10, 5), [232, 232, 232, 255]);
    assert_eq!(target.depth[5 * target.width as usize + 10], 0.0);
    assert_eq!(px(&target, 0, 0), [0, 0, 0, 0]);
    assert_eq!(target.depth[0], f32::INFINITY);
}

/// page_by_material mapping a material to a page uses the page texel.
#[test]
fn page_by_material_uses_mapped_page() {
    let engine = engine_with_positions(&[[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]]);
    let pages = [
        Image::with_pixels(Image::new(1, 1), vec![255, 0, 0, 255]),
        Image::with_pixels(Image::new(1, 1), vec![0, 255, 0, 255]),
    ];
    let camera = Camera {
        scale: 8.0,
        ..Camera::default()
    };
    let mut target = RasterTarget::new(16, 16);
    let mut render = |page| {
        rasterize(
            &mut target,
            &engine,
            &pages,
            &HashMap::from([(0, page)]),
            &HashMap::new(),
            &camera,
        );
        assert!(
            target.pixels.iter().any(|&p| p != 0),
            "mapped page must shade non-black"
        );
        // Inside the projected triangle (8, 8), (8, 0), (16, 8).
        px(&target, 10, 5)
    };
    assert!(matches!(render(0), [1..=255, 0, 0, 255]));
    assert!(matches!(render(1), [0, 1..=255, 0, 255]));
}

// ---------------------------------------------------------------------------
// sample_base_color public export edge cases.
// ---------------------------------------------------------------------------

/// Wrapped UV nearest texel; missing page passes factor through unchanged.
#[test]
fn sample_base_color_wrap_and_missing() {
    let page = Image::with_pixels(Image::new(2, 1), vec![255, 0, 0, 255, 0, 255, 0, 255]);
    let pages = &[page];

    // u = 1.5 → rem_euclid(1.0) = 0.5 → texel x = 1 → green.
    let s = Sample {
        u: 1.5,
        v: 0.0,
        normal: [0.0, 0.0, 1.0],
        depth: 0.0,
    };
    let got = sample_base_color(pages, Some(0), [1.0, 1.0, 1.0, 1.0], &s);
    assert_eq!(got, [0.0, 1.0, 0.0, 1.0]);

    // u negative wraps: u = -0.25 → 0.75 → texel x = 1 → green.
    let s = Sample {
        u: -0.25,
        v: 0.0,
        normal: [0.0, 0.0, 1.0],
        depth: 0.0,
    };
    let got = sample_base_color(pages, Some(0), [1.0, 1.0, 1.0, 1.0], &s);
    assert_eq!(got, [0.0, 1.0, 0.0, 1.0]);

    // None page → factor unchanged (white).
    let s = Sample {
        u: 0.0,
        v: 0.0,
        normal: [0.0, 0.0, 1.0],
        depth: 0.0,
    };
    let got = sample_base_color(pages, None, [0.2, 0.3, 0.4, 1.0], &s);
    assert_eq!(got, [0.2, 0.3, 0.4, 1.0]);

    // page out of range → factor unchanged.
    let got = sample_base_color(pages, Some(99), [0.2, 0.3, 0.4, 1.0], &s);
    assert_eq!(got, [0.2, 0.3, 0.4, 1.0]);
}

// ---------------------------------------------------------------------------
// shade_fragment edge cases through public shading module.
// ---------------------------------------------------------------------------

/// Zero normal falls back to +z, identical to explicit +z shading.
#[test]
fn zero_normal_falls_back_to_plus_z_shading() {
    let p = default_params();
    let zero = shade_fragment(
        Some(&p),
        &sample_normal([0.0, 0.0, 0.0]),
        [1.0, 1.0, 1.0, 1.0],
    );
    let plus_z = shade_fragment(
        Some(&p),
        &sample_normal([0.0, 0.0, 1.0]),
        [1.0, 1.0, 1.0, 1.0],
    );
    assert_eq!(zero, plus_z);
    assert_eq!(zero, [216, 216, 216, 255]);
}

/// to_rgba clamps overbright and out-of-range colours.
#[test]
fn shade_fragment_clamps_overbright_and_out_of_range_colours() {
    let mut p = default_params();
    p.emissive = [2.0, 2.0, 2.0];
    let out = shade_fragment(
        Some(&p),
        &sample_normal([-0.4, 0.6, 0.7]),
        [1.0, 1.0, 1.0, 2.0],
    );
    assert_eq!(out, [255, 255, 255, 255]);

    let bare = shade_fragment(None, &sample_normal([0.0, 0.0, 1.0]), [2.0, -1.0, 0.5, 2.0]);
    assert_eq!(bare, [255, 0, 128, 255]);
}

/// Alpha cutoff drops below cutoff; above and at opaque visible.
#[test]
fn alpha_cutoff_drops_fragments() {
    let mut p = default_params();
    p.alpha_cutoff = 0.5;
    let sample = sample_normal([0.0, 0.0, 1.0]);
    assert_eq!(
        shade_fragment(Some(&p), &sample, [1.0, 1.0, 1.0, 0.49]),
        [0, 0, 0, 0]
    );
    let above = shade_fragment(Some(&p), &sample, [1.0, 1.0, 1.0, 0.51]);
    assert!(above[3] > 0);
    let opaque = shade_fragment(Some(&p), &sample, [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(&above[..3], &opaque[..3]);
}

/// Ramp branches: empty / single / three levels.
#[test]
fn ramp_levels_via_shade_fragment() {
    let sample = sample_normal([0.0, 0.0, 1.0]);
    let white = [1.0, 1.0, 1.0, 1.0];

    let mut p = default_params();
    p.toon_shades = Vec::new();
    assert_eq!(
        shade_fragment(Some(&p), &sample, white),
        [128, 128, 128, 255]
    );

    let mut p = default_params();
    p.toon_shades = vec![0.25];
    assert_eq!(
        shade_fragment(Some(&p), &sample, white),
        [159, 159, 159, 255]
    );

    let mut p = default_params();
    p.toon_shades = vec![0.0, 0.2, 1.0];
    assert_eq!(
        shade_fragment(Some(&p), &sample, white),
        [193, 193, 193, 255]
    );
}

/// Rim mix adds a soft edge term; zero mix leaves the base shade result.
#[test]
fn rim_mix_adds_soft_edge_term() {
    let mut p = default_params();
    p.rim_mix = 1.0;
    // Normal perpendicular to view (+z view) → rim = 1 → rgb = base + rim.
    let out = shade_fragment(
        Some(&p),
        &sample_normal([1.0, 0.0, 0.0]),
        [1.0, 1.0, 1.0, 1.0],
    );
    assert!(out[0] > 128, "rim should brighten: {out:?}");

    // rim_mix 0 leaves the base shade (lit → shade_color applies → 128 each).
    let mut p = default_params();
    p.rim_mix = 0.0;
    let out = shade_fragment(
        Some(&p),
        &sample_normal([1.0, 0.0, 0.0]),
        [1.0, 1.0, 1.0, 1.0],
    );
    assert_eq!(
        out,
        [128, 128, 128, 255],
        "no rim mix leaves shade result: {out:?}"
    );
}

/// Default MToonParams preserved exactly; not clamped.
#[test]
fn default_mtoon_params_exact_and_unclamped() {
    let p = MtoonParams::default();
    assert_eq!(p.base_color, [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(p.shade_color, [0.7, 0.7, 0.7, 1.0]);
    assert_eq!(p.toon_shades, vec![0.0, 0.5, 1.0]);
    assert_eq!(p.emissive, [0.0, 0.0, 0.0]);
    assert_eq!(p.rim_mix, 0.0);
    assert_eq!(p.alpha_cutoff, 0.0);

    // The key-light dots (~0.398 and ~0.697) fall on opposite sides of the middle stop.
    let base = [0.875, 0.75, 0.25, 0.375];
    assert_eq!(
        shade_fragment(Some(&p), &sample_normal([-1.0, 0.0, 0.0]), base),
        [183, 157, 52, 96]
    );
    assert_eq!(
        shade_fragment(Some(&p), &sample_normal([0.0, 0.0, 1.0]), base),
        [203, 174, 58, 96]
    );
}

/// Engine material_params index-aligned with document materials.
#[test]
fn engine_material_params_index_aligned() {
    let engine = engine_with_positions(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    assert_eq!(engine.material_count(), 1);
    assert_eq!(engine.mtoon(0).unwrap().base_color, [1.0, 1.0, 1.0, 1.0]);
    assert!(engine.mtoon(99).is_none());

    // Reverse material order so using the primitive index as the material fails.
    let mut bin = Vec::new();
    let mut triangle = |x: f32| {
        let mut accessor = positions_accessor(3);
        accessor["byteOffset"] = bin.len().into();
        accessor["min"] = serde_json::json!([x, -3.0, 0.0]);
        accessor["max"] = serde_json::json!([x + 6.0, 3.0, 0.0]);
        for v in [x, -3.0, 0.0, x + 6.0, -3.0, 0.0, x, 3.0, 0.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        accessor
    };
    let accessors = [triangle(-7.0), triangle(1.0)];
    let doc = serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
        "accessors": accessors,
        "materials": [
            {"pbrMetallicRoughness": {"baseColorFactor": [1.0, 0.0, 0.0, 1.0]}},
            {"pbrMetallicRoughness": {"baseColorFactor": [0.0, 0.0, 1.0, 1.0]}}
        ],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [
            {"attributes": {"POSITION": 0}, "material": 1},
            {"attributes": {"POSITION": 1}, "material": 0}
        ]}],
        "extensionsUsed": ["VRMC_vrm"],
        "extensions": {"VRMC_vrm": {}}
    });
    let (path, _temp) = glb(doc, bin);
    let engine = Engine::load(&path).unwrap();
    assert_eq!(engine.material_count(), 2);
    assert_eq!(engine.mtoon(0).unwrap().base_color, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(engine.mtoon(1).unwrap().base_color, [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(engine.primitive_material(0), Some(1));
    assert_eq!(engine.primitive_material(1), Some(0));

    let mut target = RasterTarget::new(16, 8);
    rasterize(
        &mut target,
        &engine,
        &[],
        &HashMap::new(),
        &HashMap::new(),
        &Camera::default(),
    );
    assert!(matches!(px(&target, 2, 5), [0, 0, 1..=255, 255]));
    assert!(matches!(px(&target, 10, 5), [1..=255, 0, 0, 255]));
}

/// VrmDocument VRM extension round trip through public doc exports.
#[test]
fn vrm_extensions_round_trip_public_exports() {
    let extensions = anima_render::vrm::doc::VrmExtensions {
        vrm1: Some(Vrm1::default()),
        ..Default::default()
    };
    let doc = VrmDocument {
        gltf: gltf::Document::from_json_without_validation(
            serde_json::from_value(serde_json::json!({"asset": {"version": "2.0"}})).unwrap(),
        ),
        blob: vec![],
        extensions,
    };
    assert!(doc.extensions.vrm1.is_some());

    let texture_binds = [serde_json::json!({
        "material": 0, "scale": [0.5, 1.0], "offset": [0.25, 0.0]
    })];
    let authored = serde_json::json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": 4}],
        "nodes": [{"children": [1]}, {}],
        "materials": [{}],
        "extensionsUsed": ["VRMC_vrm"],
        "extensions": {"VRMC_vrm": {
            "humanoid": {"humanBones": {"head": {"node": 1}}},
            "expressions": {
                "preset": {"happy": {"isBinary": false}},
                "custom": {"sparkle": {"isBinary": true, "textureBinds": texture_binds}}
            }
        }}
    });
    let (path, _temp) = glb(authored, vec![0; 4]);
    let loaded = VrmDocument::load(&path).expect("load authored VRM");
    let vrm = loaded.extensions.vrm1.expect("VRMC_vrm extension");
    assert_eq!(vrm.humanoid.bones["head"], 1);
    let expressions = vrm.expressions;
    assert_eq!(expressions.preset.len(), 1);
    assert_eq!(expressions.custom.len(), 1);
    assert!(!expressions.preset["happy"].is_binary);
    assert!(expressions.custom["sparkle"].is_binary);
    assert_eq!(expressions.custom["sparkle"].texture_binds, texture_binds);
}

// ---------------------------------------------------------------------------
// RasterTarget public export edge cases.
// ---------------------------------------------------------------------------

/// RasterTarget::new clears colour and depth; clear resets both.
#[test]
fn raster_target_clear_and_into_image() {
    let mut target = RasterTarget::new(4, 4);
    target.pixels[0] = 42;
    target.depth[0] = 1.0;
    target.clear();
    assert!(target.pixels.iter().all(|&p| p == 0));
    assert!(target.depth.iter().all(|d| d.is_infinite()));
    let img = target.into_image();
    assert_eq!((img.width, img.height, img.pixels.len()), (4, 4, 64));
}

/// Default camera maps center to image centre.
#[test]
fn default_camera_centres_model() {
    let camera = Camera::default();
    assert_eq!(camera.center, [0.0, 0.0]);
    assert_eq!(camera.scale, 1.0);

    let engine = engine_with_positions(&[[-2.0, 1.0, 0.0], [2.0, 1.0, 0.0], [-2.0, -2.0, 0.0]]);
    for (width, height, covered) in [
        (12, 8, [(4, 3), (5, 3), (6, 3), (4, 4), (5, 4), (4, 5)]),
        (8, 12, [(2, 5), (3, 5), (4, 5), (2, 6), (3, 6), (2, 7)]),
    ] {
        let mut target = RasterTarget::new(width, height);
        rasterize(
            &mut target,
            &engine,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &camera,
        );
        for y in 0..height as usize {
            for x in 0..width as usize {
                let pixel = px(&target, x, y);
                let depth = target.depth[y * width as usize + x];
                if covered.contains(&(x, y)) {
                    assert_eq!(pixel[3], 255, "{width}x{height} at ({x}, {y})");
                    assert_eq!(depth, 0.0, "{width}x{height} at ({x}, {y})");
                } else {
                    assert_eq!(pixel, [0; 4], "{width}x{height} at ({x}, {y})");
                    assert_eq!(depth, f32::INFINITY, "{width}x{height} at ({x}, {y})");
                }
            }
        }
    }
}
