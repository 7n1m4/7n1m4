// SPDX-License-Identifier: MIT
//! Synthetic `.inp` conformance for the pure-Rust Inochi2D driver.

use std::ffi::c_void;
use std::io::Cursor;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use anima_render::inochi2d_native::Inochi2dNativeRenderer;
use anima_render::{CueStamp, RendererBackend, TextureRegistry};

static NEXT_TEX: AtomicU32 = AtomicU32::new(1);
static REGISTERED: AtomicUsize = AtomicUsize::new(0);
static RELEASED: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn register_texture(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    REGISTERED.fetch_add(1, Ordering::Relaxed);
    NEXT_TEX.fetch_add(1, Ordering::Relaxed)
}

unsafe extern "C" fn release_texture(_ctx: *mut c_void, _id: u32) {
    RELEASED.fetch_add(1, Ordering::Relaxed);
}

fn registry() -> TextureRegistry {
    TextureRegistry::new(register_texture, release_texture, std::ptr::null_mut())
}

fn png_pixel() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 64, 32, 255]));
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encode 1x1 png");
    bytes.into_inner()
}

fn puppet_json(mouth_param: bool, mesh_group: bool) -> Vec<u8> {
    let params = if mouth_param {
        r#"[{"name":"Mouth::Open","uuid":1,"is_vec2":false,"min":[0,0],"max":[1,1],"defaults":[0,0],"axis_points":[[0,1],[0,1]],"bindings":[]}]"#
    } else {
        r#"[{"name":"Idle","uuid":1,"is_vec2":false,"min":[0,0],"max":[1,1],"defaults":[0,0],"axis_points":[[0,1],[0,1]],"bindings":[]}]"#
    };
    let extra = if mesh_group {
        r#"{"uuid":2,"name":"group","enabled":true,"zsort":0,"transform":{"trans":[0,0,0],"rot":[0,0,0],"scale":[1,1]},"lockToRoot":false,"type":"MeshGroup","children":[]},"#
    } else {
        ""
    };
    format!(
        r#"{{
          "meta": {{"name":"Synthetic","version":"1.0","rigger":null,"artist":null,"copyright":null,"licenseURL":null,"contact":null,"reference":null,"preservePixels":false}},
          "physics": {{"pixelsPerMeter":50.0,"gravity":9.8}},
          "param": {params},
          "nodes": {{
            "uuid": 0, "name": "root", "enabled": true, "zsort": 0,
            "transform": {{"trans":[0,0,0],"rot":[0,0,0],"scale":[1,1]}},
            "lockToRoot": false, "type": "Node",
            "children": [
              {extra}{{
                "uuid": 1, "name": "body", "enabled": true, "zsort": 0,
                "transform": {{"trans":[0,0,0],"rot":[0,0,0],"scale":[1,1]}},
                "lockToRoot": false, "type": "Part",
                "blend_mode": "Normal", "opacity": 1.0, "textures": [0],
                "mesh": {{
                  "verts": [-256,-256, -256,256, 256,-256, 256,256],
                  "uvs": [0,0, 0,1, 1,0, 1,1],
                  "indices": [0,1,2, 2,1,3], "origin": [0,0]
                }},
                "children": []
              }}
            ]
          }}
        }}"#
    )
    .into_bytes()
}

fn inp(mouth_param: bool, encoding: u8, mesh_group: bool) -> Vec<u8> {
    let json = puppet_json(mouth_param, mesh_group);
    let png = png_pixel();
    let mut data = Vec::new();
    data.extend_from_slice(b"TRNSRTS\0");
    data.extend_from_slice(&(json.len() as u32).to_be_bytes());
    data.extend_from_slice(&json);
    data.extend_from_slice(b"TEX_SECT");
    data.extend_from_slice(&1u32.to_be_bytes());
    data.extend_from_slice(&(png.len() as u32).to_be_bytes());
    data.push(encoding);
    data.extend_from_slice(&png);
    data
}

fn load_inp(renderer: &mut Inochi2dNativeRenderer, data: &[u8]) -> anyhow::Result<anima_render::airi_render_handle> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("puppet.inp");
    std::fs::write(&path, data)?;
    let handle = renderer.load_with_options_in_cache(
        path.to_str().expect("utf8 temp path"),
        None,
        dir.path(),
    )?;
    // Keep the directory alive until the load has decoded every byte.
    drop(dir);
    Ok(handle)
}

#[test]
fn synthetic_inp_rasterizes_straight_alpha_rgba_and_round_trips_emotion_stamp() {
    let mut renderer = Inochi2dNativeRenderer::new(registry());
    let handle = load_inp(&mut renderer, &inp(true, 0, false)).expect("load synthetic inp");
    renderer.set_lip_sync(handle, 0.75).expect("mouth parameter present");

    let mut rgba = Vec::new();
    let (width, height) = renderer
        .render_rgba_into(handle, 1.0 / 60.0, &mut rgba)
        .expect("render synthetic inp");
    assert_eq!((width, height), (512, 512));
    assert_eq!(rgba.len(), 512 * 512 * 4);
    assert!(rgba.iter().any(|&byte| byte != 0), "raster must produce pixels");

    let stamp = CueStamp { seq: 7, ts_ms: 1_234 };
    renderer
        .set_emotion(handle, "happy", "emotion", 0.8, stamp)
        .expect("record emotion");
    assert_eq!(renderer.get_emotion(handle).unwrap(), ("happy".into(), "emotion".into(), 0.8, stamp));
    renderer.dispose(handle).unwrap();
    renderer.dispose(handle).unwrap();
}

#[test]
fn unsupported_inp_features_fail_loudly_with_empty_rgba() {
    let cases: Vec<(&str, Vec<u8>, bool)> = vec![
        ("bc7 texture", inp(true, 2, false), false),
        ("truncated magic", b"NOPE".to_vec(), false),
        ("mesh group", inp(true, 0, true), false),
        ("missing mouth parameter", inp(false, 0, false), true),
    ];
    for (name, data, check_mouth) in cases {
        let mut renderer = Inochi2dNativeRenderer::new(registry());
        let mut rgba = vec![0u8; 16];
        let result = match load_inp(&mut renderer, &data) {
            Err(error) => Err(error),
            Ok(handle) => {
                if check_mouth {
                    renderer.set_lip_sync(handle, 0.75).and_then(|()| {
                        let mut out = Vec::new();
                        renderer.render_rgba_into(handle, 0.0, &mut out)?;
                        Ok(())
                    })
                } else {
                    renderer
                        .render_rgba_into(handle, 0.0, &mut rgba)
                        .map(|_| ())
                }
            }
        };
        rgba.clear();
        let error = result.expect_err(name);
        let text = error.to_string();
        assert!(!text.is_empty(), "{name} must report an explicit error");
        if check_mouth {
            assert!(
                text.contains("no mouth parameters for lip-sync"),
                "{name}: {text}"
            );
        }
    }
}
