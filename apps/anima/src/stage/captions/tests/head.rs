// SPDX-License-Identifier: MIT

use super::*;
use anima_render::contract::{BackendKind, RenderBackend, TextureRegistry, kind};
use serde_json::json;
use std::{ffi::c_void, io::Write, path::Path};

// The large triangle fixes the camera centre at (3, 6), height 2. A separate
// small triangle surrounds the head joint, clear of the large triangle. Its
// depth relative to the hips makes even a small idle yaw visible in projection.
fn avatar(path: &Path, head: [f32; 2], bones: serde_json::Value) {
    let vertices = [
        2_f32, 5., 0., 4., 5., 0., 2., 7., 0., -0.08, -0.06, 0., 0.08, -0.06, 0., 0., 0.10, 0.,
    ];
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let mut png = png.into_inner();
    let png_len = png.len();
    png.resize(png_len.next_multiple_of(4), 0);
    let bin_len = 72 + png.len() as u32;
    let mut doc = serde_json::to_vec(&json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin_len}],
        "bufferViews": [
            {"buffer": 0, "byteLength": 72},
            {"buffer": 0, "byteOffset": 72, "byteLength": png_len}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [2,5,0], "max": [4,7,0]},
            {"bufferView": 0, "byteOffset": 36, "componentType": 5126, "count": 3, "type": "VEC3", "min": [-0.08,-0.06,0], "max": [0.08,0.10,0]}
        ],
        "images": [{"bufferView": 1, "mimeType": "image/png"}],
        "textures": [{"source": 0}],
        "materials": [
            {"doubleSided": true, "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "baseColorFactor": [1,0.25,0.1,1]}},
            {"doubleSided": true, "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "baseColorFactor": [0,0.3,1,1]}}
        ],
        "meshes": [
            {"primitives": [{"attributes": {"POSITION": 0}, "material": 0}]},
            {"primitives": [{"attributes": {"POSITION": 1}, "material": 1}]}
        ],
        "nodes": [
            {"mesh": 0},
            {"translation": [3,6,-4], "children": [2]},
            {"translation": [head[0],head[1],4], "mesh": 1}
        ],
        "scenes": [{"nodes": [0,1]}], "scene": 0,
        "extensionsUsed": ["VRMC_vrm"],
        "extensions": {"VRMC_vrm": {"humanoid": {"humanBones": bones}}}
    }))
    .unwrap();
    while !doc.len().is_multiple_of(4) {
        doc.push(b' ');
    }
    let mut file = std::fs::File::create(path).unwrap();
    file.write_all(b"glTF\x02\0\0\0").unwrap();
    file.write_all(&(28 + bin_len + doc.len() as u32).to_le_bytes())
        .unwrap();
    file.write_all(&(doc.len() as u32).to_le_bytes()).unwrap();
    file.write_all(b"JSON").unwrap();
    file.write_all(&doc).unwrap();
    file.write_all(&bin_len.to_le_bytes()).unwrap();
    file.write_all(b"BIN\0").unwrap();
    for value in vertices {
        file.write_all(&value.to_le_bytes()).unwrap();
    }
    file.write_all(&png).unwrap();
}

#[test]
fn projected_head_tracks_the_shaded_triangle_across_idle_poses_and_disposal() {
    unsafe extern "C" fn register(ctx: *mut c_void, _: u32, _: u32) -> u32 {
        let next = unsafe { &mut *ctx.cast::<u32>() };
        *next += 1;
        *next
    }
    unsafe extern "C" fn release(_: *mut c_void, _: u32) {}
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sway.vrm");
    avatar(
        &path,
        [0.25, 0.5],
        json!({"hips":{"node":1},"head":{"node":2}}),
    );
    let mut next = 0_u32;
    let registry = TextureRegistry::new(register, release, (&raw mut next).cast());
    let mut backend = RenderBackend::create(kind::VRM, registry);
    let model = backend.load(path.to_str().unwrap()).unwrap();
    let mut rgba = Vec::new();
    let (w, h) = backend.render_rgba_into(model, 0., &mut rgba).unwrap();
    let alpha = |pixels: &[u8], [u, v]: [f32; 2]| {
        let x = (u * w as f32) as u32;
        let y = (v * h as f32) as u32;
        pixels[((y * w + x) * 4 + 3) as usize]
    };
    let first = backend.head_uv(model).unwrap();
    assert_eq!(first, [0.625, 0.25]);
    assert!(alpha(&rgba, first) > 0);
    for _ in 0..20 {
        backend.render_rgba_into(model, 0.1, &mut rgba).unwrap();
    }
    let moved = backend.head_uv(model).unwrap();
    assert!((moved[0] - first[0]).abs() > 0.05);
    assert_eq!(alpha(&rgba, first), 0);
    assert!(alpha(&rgba, moved) > 0);
    backend.dispose(model).unwrap();
    assert_eq!(backend.head_uv(model), None);
}

fn mount(ui: &mut Runtime<State>, path: &Path) {
    ui.update(|s, _| {
        s.stage.player.load(
            BackendKind::Vrm,
            path.to_owned(),
            path.with_extension("cache"),
            "{}".into(),
            30,
            s.app.clone(),
        );
        assert_eq!(s.stage.player.head_uv(), None);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while ui.state.stage.player.loading() {
        ui.frame(0.);
        assert!(Instant::now() < deadline, "native frame not delivered");
        std::thread::yield_now();
    }
    ui.frame(0.);
    assert!(ui.state.stage.player.pixels().is_some());
}

fn capture(ui: &mut Runtime<State>, pose: &str) -> [f32; 4] {
    let phone = ui.state.mobile;
    let root = if phone {
        "mobile-root"
    } else {
        "companion-stage"
    };
    let prefix = if phone { "phone" } else { "head" };
    let rect = element(ui, "stage-caption-plank").rect;
    let [x, y, w, h] = rect;
    let bottom = if phone {
        element(ui, "mobile-conversation").rect[1]
    } else {
        element(ui, "stage-backdrop").rect[3]
    };
    assert!(
        y + h <= bottom - MARGIN + 0.5,
        "{prefix}-{pose}: plank={rect:?}, bottom={bottom}, margin={MARGIN}"
    );
    // Recover the blue triangle from the composited stage, independent of the
    // camera/fit math. Its base sits 0.06 below the joint, its tip 0.10 above.
    let pixels = ui.capture_subtree_pixels(root).unwrap();
    pixels
        .with_rgba(|width, height, bytes| {
            if let Some(directory) = std::env::var_os("ANIMA_CE04_CAPTURE_DIR") {
                let directory = Path::new(&directory);
                std::fs::create_dir_all(directory).unwrap();
                image::save_buffer(
                    directory.join(format!("{prefix}-{width}x{height}-{pose}.png")),
                    bytes,
                    width,
                    height,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
            let mut left = width;
            let mut right = 0;
            let mut top = height;
            let mut base = 0;
            for row in (y + h).ceil() as u32..(bottom as u32).min(height) {
                let start = (row * width * 4) as usize;
                for (col, pixel) in bytes[start..start + width as usize * 4]
                    .chunks_exact(4)
                    .enumerate()
                {
                    if pixel[2].saturating_sub(pixel[0]) > 100
                        && (col as f32 - x - w / 2.).abs() < 42.
                    {
                        left = left.min(col as u32);
                        right = right.max(col as u32);
                        top = top.min(row);
                        base = base.max(row);
                    }
                }
            }
            assert!(
                left < right && top < base,
                "missing head pixels in {prefix}-{pose}: plank={rect:?}, bottom={bottom}, pixels={left}..={right}, {top}..={base}"
            );
            let head_x = (left + right + 1) as f32 * 0.5;
            let head_y = top as f32 + (base + 1 - top) as f32 * 0.625;
            let center = x + w / 2.;
            let edge = y + h;
            assert!(
                (center - (head_x - 7.)).abs() < 2.,
                "{prefix}-{pose}: center={center}, head_x={head_x}, offset=-7, pixels={left}..={right}, plank={rect:?}"
            );
            assert!(
                (edge - (head_y - GUTTER - 16.)).abs() < 2.,
                "{prefix}-{pose}: bottom={edge}, head_y={head_y}, gutter={GUTTER}, offset=-16, pixels={top}..={base}, plank={rect:?}"
            );
        })
        .unwrap();
    rect
}

#[test]
fn head_docking_fits_two_poses_and_falls_back_on_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.vrm");
    let second = dir.path().join("second.vrm");
    let missing = dir.path().join("missing-head.vrm");
    avatar(&first, [-0.25, 0.65], json!({"head":{"node":2}}));
    avatar(&second, [-0.05, 0.39], json!({"head":{"node":2}}));
    avatar(&missing, [-0.25, 0.65], json!({}));
    for (size, phone) in [
        ((900., 600.), false),
        ((320., 740.), false),
        ((320., 740.), true),
    ] {
        let mut ui = app("stage", size);
        ui.update(|s, _| {
            if phone {
                crate::adaptive::seed(s, "phone");
            }
            let style = &mut s.stage.caption_settings;
            style.docking = "head".into();
            style.head_tethered_caption_follow_strength = 100.;
            style.head_tethered_caption_offset.x = -7.;
            style.head_tethered_caption_offset.y = -16.;
            s.stage.placement.scale = 0.75;
            s.stage.placement.x = 16.;
            // Keep the test head above the phone's conversation sheet.
            s.stage.placement.y = if phone { -245. } else { -12. };
        });
        ui.frame(0.);
        let turn = snapshot(&ui.state, "pose", 1, "Hi.", Some(TurnOutcome::Complete));
        submit(&mut ui, turn);
        let fixed = element(&ui, "stage-caption-plank").rect;
        mount(&mut ui, &first);
        let a = capture(&mut ui, "a");
        mount(&mut ui, &second);
        let b = capture(&mut ui, "b");
        let [left, top, width, height] = element(&ui, "stage-backdrop").rect;
        let side = (width - 32.).min(height - 88.);
        // If both caption and pixels silently lose placement they still align.
        // Also pin the first pose to its requested stage coordinates.
        let expected_x = left + width * 0.5 + (16. - side * 0.125) * 0.75;
        let dy = if phone { -245. } else { -12. };
        let expected_y = top + height * 0.5 + 20. + (dy - side * 0.325) * 0.75;
        assert!(
            (a[0] + a[2] * 0.5 - (expected_x - 7.)).abs() < 2.,
            "{size:?} phone={phone}: plank={a:?}, expected head x={expected_x}, offset=-7"
        );
        assert!(
            (a[1] + a[3] - (expected_y - GUTTER - 16.)).abs() < 2.,
            "{size:?} phone={phone}: plank={a:?}, expected head y={expected_y}, gutter={GUTTER}, offset=-16"
        );
        assert!(
            (b[1] - a[1] - side * 0.13 * 0.75).abs() < 1.,
            "{size:?} phone={phone}: a={a:?}, b={b:?}, expected dy={}",
            side * 0.13 * 0.75
        );
        assert!(
            (b[0] - a[0] - side * 0.10 * 0.75).abs() < 1.,
            "{size:?} phone={phone}: a={a:?}, b={b:?}, expected dx={}",
            side * 0.10 * 0.75
        );
        assert!(
            a[0] >= MARGIN && b[0] + b[2] <= size.0 - MARGIN,
            "{size:?} phone={phone}: a={a:?}, b={b:?}, margin={MARGIN}"
        );
        ui.update(|s, _| s.stage.caption_settings.head_tethered_caption_offset.x = 7.);
        ui.frame(0.);
        let shifted = element(&ui, "stage-caption-plank").rect;
        assert!(
            (shifted[0] - b[0] - 14.).abs() < 1.,
            "{size:?} phone={phone}: b={b:?}, shifted={shifted:?}, expected dx=14"
        );
        ui.update(|s, _| s.stage.caption_settings.head_tethered_caption_offset.x = -7.);
        ui.update(|s, _| {
            s.stage
                .caption_settings
                .head_tethered_caption_follow_strength = 50.
        });
        ui.frame(0.);
        let half = element(&ui, "stage-caption-plank").rect;
        assert!(
            (half[1] - (top + b[1] - 16.) / 2.).abs() < 1.,
            "{size:?} phone={phone}: b={b:?}, half={half:?}, top={top}, offset=-16"
        );
        mount(&mut ui, &missing);
        assert_eq!(element(&ui, "stage-caption-plank").rect, fixed);
    }
}

#[test]
fn new_and_growing_planks_fit_above_phone_chat_on_the_first_frame() {
    let mut ui = app("stage", (320., 740.));
    ui.update(|s, _| {
        crate::adaptive::seed(s, "phone");
        s.stage.caption_settings.docking = "head".into();
        s.stage.caption_settings.head_tethered_caption_offset.y = 900.;
    });
    ui.frame(0.);
    let limit = element(&ui, "mobile-conversation").rect[1] - MARGIN;
    let long = "W".repeat(78);
    for (id, text) in [
        ("new", long.as_str()),
        ("short", "Hi"),
        ("expanded", long.as_str()),
    ] {
        let turn = snapshot(&ui.state, id, 1, text, Some(TurnOutcome::Complete));
        submit(&mut ui, turn);
        let plank = element(&ui, "stage-caption-plank").rect;
        let phrase = element(&ui, "stage-caption-phrase").rect;
        assert!(
            plank[1] + plank[3] <= limit + 0.5,
            "{id}: plank={plank:?}, limit={limit}"
        );
        assert!(
            phrase[1] + phrase[3] <= limit + 0.5,
            "{id}: phrase={phrase:?}, limit={limit}"
        );
        if id != "short" {
            assert!(phrase[3] > 44., "expected multiple lines for {id}");
        }
    }
}
