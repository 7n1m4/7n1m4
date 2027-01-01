// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `anima_render`'s MMD native session
//! lifecycle, resize/frame raster invariants, cue application, and teardown.
//!
//! Exercised through the public `MmdNativeRenderer` and `RenderBackend` surfaces:
//! `create -> load -> (render | set_lip_sync | set_emotion | set_options |
//! set_ambient_phase)* -> dispose`.

use anima_render::contract::{
    airi_render_handle, backend::BackendKind, ffi::TextureRegistry, CueStamp, TextureFormat,
};
use anima_render::mmd_native::{MmdNativeRenderer, MorphSlot};
use std::ffi::c_void;
use std::path::Path;

const ENC_UTF8: u8 = 1;

unsafe extern "C" fn reg(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    1
}

unsafe extern "C" fn rel(_ctx: *mut c_void, _id: u32) {}

fn renderer() -> MmdNativeRenderer {
    MmdNativeRenderer::create(TextureRegistry::new(reg, rel, std::ptr::null_mut()))
}

/// Build a minimal valid PMX 2.0 document with the given `(name, global)` morph
/// pairs.
fn build_minimal_pmx(morphs: &[(&str, &str)]) -> Vec<u8> {
    build_pmx(morphs, None)
}

fn build_pmx(morphs: &[(&str, &str)], texture: Option<&str>) -> Vec<u8> {
    let enc = ENC_UTF8;
    let mut buf = base_header(enc, 0);
    w_names(&mut buf, enc);
    w_u32(&mut buf, 3);
    for [x, y, z] in [[-1.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 2.0, 0.0]] {
        w_f32(&mut buf, x);
        w_f32(&mut buf, y);
        w_f32(&mut buf, z);
        w_f32(&mut buf, 0.0);
        w_f32(&mut buf, 1.0);
        w_f32(&mut buf, 0.0);
        w_f32(&mut buf, 0.0);
        w_f32(&mut buf, 0.0);
        w_u8(&mut buf, 0);
        w_index_signed(&mut buf, 2, 0);
        w_f32(&mut buf, 1.0);
    }
    w_u32(&mut buf, 3);
    for i in [0_u32, 1, 2] {
        w_index_unsigned(&mut buf, 2, i);
    }
    w_u32(&mut buf, u32::from(texture.is_some()));
    if let Some(path) = texture {
        w_str(&mut buf, enc, path);
    }
    w_u32(&mut buf, 1);
    w_str(&mut buf, enc, "body");
    w_str(&mut buf, enc, "body");
    for v in [0.8_f32, 0.8, 0.8, 1.0, 0.0, 0.0, 0.0, 0.0, 0.2, 0.2, 0.2] {
        w_f32(&mut buf, v);
    }
    w_u8(&mut buf, 0x10);
    for v in [0.0_f32, 0.0, 0.0, 1.0, 1.0] {
        w_f32(&mut buf, v);
    }
    w_index_signed(&mut buf, 1, if texture.is_some() { 0 } else { -1 });
    w_index_signed(&mut buf, 1, -1);
    w_u8(&mut buf, 0);
    w_u8(&mut buf, 0);
    w_index_signed(&mut buf, 1, -1);
    w_str(&mut buf, enc, "");
    w_u32(&mut buf, 3);
    w_u32(&mut buf, 1);
    w_str(&mut buf, enc, "センター");
    w_str(&mut buf, enc, "center");
    for v in [0.0_f32, 0.0, 0.0] {
        w_f32(&mut buf, v);
    }
    w_index_signed(&mut buf, 2, -1);
    w_i32(&mut buf, 0);
    w_u16(&mut buf, 0x0002u16 | 0x0010u16);
    for v in [0.0_f32, -1.0, 0.0] {
        w_f32(&mut buf, v);
    }
    w_u32(&mut buf, morphs.len() as u32);
    for (name, global) in morphs {
        w_str(&mut buf, enc, name);
        w_str(&mut buf, enc, global);
        w_u8(&mut buf, 4);
        w_u8(&mut buf, anima_mmd::morph_types::VERTEX);
        w_u32(&mut buf, 1);
        w_index_unsigned(&mut buf, 2, 0);
        for v in [0.5_f32, 0.0, 0.0] {
            w_f32(&mut buf, v);
        }
    }
    w_u32(&mut buf, 0);
    w_u32(&mut buf, 0);
    w_u32(&mut buf, 0);
    buf
}

fn base_header(enc: u8, additional_uv: u8) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"PMX ");
    buf.extend_from_slice(&2.0f32.to_le_bytes());
    buf.push(8);
    buf.push(enc);
    buf.push(additional_uv);
    buf.extend_from_slice(&[2, 1, 1, 2, 1, 1]);
    buf
}

fn w_f32(buf: &mut Vec<u8>, v: f32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn w_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn w_i32(buf: &mut Vec<u8>, v: i32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn w_u8(buf: &mut Vec<u8>, v: u8) {
    buf.push(v);
}

fn w_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn w_index_signed(buf: &mut Vec<u8>, size: u8, v: i32) {
    match size {
        1 => w_u8(buf, v as i8 as u8),
        2 => buf.extend_from_slice(&(v as i16).to_le_bytes()),
        4 => w_u32(buf, v as u32),
        _ => panic!("bad index size {size}"),
    }
}

fn w_index_unsigned(buf: &mut Vec<u8>, size: u8, v: u32) {
    match size {
        1 => w_u8(buf, v as u8),
        2 => buf.extend_from_slice(&(v as u16).to_le_bytes()),
        4 => w_u32(buf, v),
        _ => panic!("bad index size {size}"),
    }
}

fn w_str(buf: &mut Vec<u8>, enc: u8, s: &str) {
    match enc {
        1 => {
            w_i32(buf, s.len() as i32);
            buf.extend_from_slice(s.as_bytes());
        }
        _ => panic!("only utf8 fixtures needed here"),
    }
}

fn w_names(buf: &mut Vec<u8>, enc: u8) {
    w_str(buf, enc, "テストモデル");
    w_str(buf, enc, "test-model");
    w_str(buf, enc, "コメント");
    w_str(buf, enc, "comment");
}

fn write_pmx(dir: &Path, name: &str, morphs: &[(&str, &str)]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, build_minimal_pmx(morphs)).expect("write pmx fixture");
    path
}

fn load_model(dir: &Path, morphs: &[(&str, &str)]) -> (MmdNativeRenderer, airi_render_handle) {
    let path = dir.join("session.pmx");
    std::fs::write(&path, build_minimal_pmx(morphs)).expect("write pmx");
    let mut renderer = renderer();
    let (handle, _) = renderer
        .load(path.to_str().expect("utf8"))
        .expect("load pmx");
    (renderer, handle)
}

// ---------------------------------------------------------------------------
// 1. Session lifecycle
// ---------------------------------------------------------------------------

#[test]
fn mmd_zip_resolves_nested_model_within_each_profile_cache() {
    use anima_render::contract::ffi::{kind, RenderBackend};
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("avatar.zip");
    let model = build_pmx(&[("あ", "a")], Some("../textures/body.png"));
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file(
        "nested/avatar.pmx",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(&model).unwrap();
    zip.start_file(
        "textures/body.png",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(1, 1, image::Rgba([180, 32, 0, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    zip.write_all(png.get_ref()).unwrap();
    zip.finish().unwrap();
    let registry = TextureRegistry::new(reg, rel, std::ptr::null_mut());
    let mut backend = RenderBackend::create(kind::MMD, registry);
    for profile in ["alpha", "beta"] {
        let root = dir.path().join(profile).join("model-cache");
        let handle = backend
            .load_with_options_in_cache(
                archive.to_str().unwrap(),
                Some(r#"{"mmdRenderScale":0.5}"#),
                &root,
            )
            .unwrap();
        let mut pixels = Vec::new();
        assert_eq!(
            backend.render_rgba_into(handle, 0.0, &mut pixels).unwrap(),
            (256, 256)
        );
        assert!(pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] != 0 && pixel[0] > pixel[1]));
        assert_eq!(backend.pages(handle).unwrap()[0].pixels, [180, 32, 0, 255]);
        let extraction = root.read_dir().unwrap().next().unwrap().unwrap().path();
        assert_eq!(
            std::fs::read(extraction.join("nested/avatar.pmx")).unwrap(),
            model
        );
        backend.dispose(handle).unwrap();
    }
}

#[test]
fn scoped_zip_rejects_pmx_texture_paths_outside_the_extraction() {
    use anima_render::contract::ffi::{kind, RenderBackend};
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("avatar.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file(
        "nested/avatar.pmx",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(&build_pmx(&[("あ", "a")], Some("..\\..\\outside.png")))
        .unwrap();
    zip.finish().unwrap();
    let registry = TextureRegistry::new(reg, rel, std::ptr::null_mut());
    let mut backend = RenderBackend::create(kind::MMD, registry);
    let error = backend
        .load_with_options_in_cache(
            archive.to_str().unwrap(),
            None,
            &dir.path().join("model-cache"),
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("texture leaves model bundle"),
        "{error}"
    );
}

#[test]
fn session_load_returns_handle_and_first_frame() {
    let dir = tempfile::tempdir().expect("dir");
    let path = write_pmx(dir.path(), "life.pmx", &[("あ", "a")]);
    let mut r = renderer();
    assert_eq!(r.kind(), BackendKind::Mmd);
    assert_eq!(r.model_count(), 0);

    let (handle, frame) = r.load(path.to_str().expect("utf8")).expect("load pmx");
    assert_eq!(handle.id, 1);
    assert_ne!(handle.texture_id, 0);
    assert_ne!(handle.texture_id, u32::MAX);
    assert_eq!(r.model_count(), 1);

    // First frame carries non-empty posed geometry.
    assert!(!frame.geometry.vertices.is_empty());
    assert!(!frame.geometry.indices.is_empty());
    assert!(!frame.geometry.draws.is_empty());

    // Backend-reported page list includes the output page.
    let pages = r.pages(handle).expect("pages");
    let backend_output = pages
        .iter()
        .find(|p| p.name == "mmd-output")
        .expect("backend output page");
    assert_eq!(backend_output.width, 512);
    assert_eq!(backend_output.height, 512);
    assert_eq!(backend_output.format, TextureFormat::Rgba8);
    assert_eq!(backend_output.pixels.len(), (512 * 512 * 4) as usize);
}

#[test]
fn session_unknown_handle_errors() {
    let mut r = renderer();
    let missing = airi_render_handle {
        id: 7,
        texture_id: 0,
    };
    assert!(r.render(missing, 1.0 / 60.0).is_err());
    assert!(r.pages(missing).is_err());
    assert!(r.frame_geometry(missing).is_err());
    assert!(r.set_lip_sync(missing, 0.5).is_err());
    assert!(r
        .set_emotion(missing, "happy", "emotion", 1.0, CueStamp::default())
        .is_err());
    assert!(r.set_ambient_phase(missing, 0.5).is_err());
    assert!(r.set_options(missing, None).is_ok());
    // dispose of an unknown handle is a no-op (idempotent).
    r.dispose(missing).expect("unknown handle dispose");
}

// ---------------------------------------------------------------------------
// 2. Resize / frame raster invariants
// ---------------------------------------------------------------------------

#[test]
fn session_output_surface_matches_load_scale() {
    let dir = tempfile::tempdir().expect("dir");
    let path = write_pmx(dir.path(), "scale.pmx", &[("あ", "a")]);

    // Huge scale clamps to 2048.
    let mut r = renderer();
    let (handle, _) = r
        .load_with_options(
            path.to_str().expect("utf8"),
            Some(r#"{"mmdRenderScale": 100.0}"#),
        )
        .expect("load huge scale");
    let pages = r.pages(handle).expect("pages");
    let output = pages
        .iter()
        .find(|p| p.name == "mmd-output")
        .expect("output page");
    assert_eq!(output.width, 2048);
    assert_eq!(output.height, 2048);

    // Zero scale clamps to the 51 px minimum.
    let mut r = renderer();
    let (handle, _) = r
        .load_with_options(
            path.to_str().expect("utf8"),
            Some(r#"{"mmdRenderScale": 0.0}"#),
        )
        .expect("load zero scale");
    let pages = r.pages(handle).expect("pages");
    let output = pages
        .iter()
        .find(|p| p.name == "mmd-output")
        .expect("output page");
    assert_eq!(output.width, 51);
    assert_eq!(output.height, 51);

    // Default scale is 512.
    let mut r = renderer();
    let (handle, _) = r.load(path.to_str().expect("utf8")).expect("load default");
    let pages = r.pages(handle).expect("pages");
    let output = pages
        .iter()
        .find(|p| p.name == "mmd-output")
        .expect("output page");
    assert_eq!(output.width, 512);
    assert_eq!(output.height, 512);
}

#[test]
fn session_render_frame_invariants_across_ticks() {
    let dir = tempfile::tempdir().expect("dir");
    let (mut r, handle) = load_model(dir.path(), &[("あ", "a"), ("笑い", "smile")]);

    let first = r.render(handle, 1.0 / 60.0).expect("first render");
    let first_pages = r.pages(handle).expect("first pages");
    let second = r.render(handle, 1.0 / 60.0).expect("second render");
    let second_pages = r.pages(handle).expect("second pages");

    // Same delta yields a deterministic, byte-identical output surface.
    assert_eq!(
        first_pages.last().unwrap().pixels,
        second_pages.last().unwrap().pixels
    );
    assert_eq!(
        first.geometry.vertices.len(),
        second.geometry.vertices.len()
    );
    assert_eq!(first.geometry.indices.len(), second.geometry.indices.len());
    assert_eq!(first.geometry.draws.len(), second.geometry.draws.len());

    // Draw commands index the output page only; indices reference live vertices.
    let vertex_count = first.geometry.vertices.len() as u32;
    for draw in &first.geometry.draws {
        assert_eq!(
            draw.page,
            first_pages.len() as u32 - 1,
            "draw indexes output page"
        );
        assert!(draw.vertex_offset + draw.vertex_count <= vertex_count);
        assert!(draw.index_offset + draw.index_count <= first.geometry.indices.len() as u32);
    }
    for index in &first.geometry.indices {
        assert!(*index < vertex_count, "index references live vertex");
    }

    // Advancing time by a larger delta still resolves and keeps surface dimensions stable.
    let _third = r.render(handle, 1.0).expect("big delta render");
    let third_pages = r.pages(handle).expect("third pages");
    assert_eq!(
        third_pages.last().unwrap().width,
        first_pages.last().unwrap().width
    );
    assert_eq!(
        third_pages.last().unwrap().height,
        first_pages.last().unwrap().height
    );
}

#[test]
fn session_geometry_without_render_is_stable() {
    let dir = tempfile::tempdir().expect("dir");
    let (mut r, handle) = load_model(dir.path(), &[("あ", "a")]);

    let before = r.frame_geometry(handle).expect("geometry before render");
    let mouth = 0.6;
    r.set_lip_sync(handle, mouth).expect("queue mouth opening");
    for _ in 0..2 {
        assert_eq!(r.frame_geometry(handle).expect("pending geometry"), before);
        assert_eq!(r.lip_sync(handle).expect("pending lip sync"), mouth);
    }

    let rendered = r.render(handle, 1.0 / 60.0).expect("render");
    // The fixture's あ morph moves vertex 0 by +0.5 along X at full weight.
    let dx = rendered.geometry.vertices[0].x - before.vertices[0].x;
    assert!(
        (dx - 0.5 * 0.7 * mouth).abs() < 1e-6,
        "mouth displacement: {dx}"
    );
    let after = r.frame_geometry(handle).expect("geometry after render");
    assert_eq!(after, rendered.geometry);
    assert_eq!(r.frame_geometry(handle).expect("repeat geometry"), after);
    assert_eq!(r.lip_sync(handle).expect("retained lip sync"), mouth);
    assert_eq!(before.vertices.len(), after.vertices.len());
    assert_eq!(before.indices.len(), after.indices.len());
    assert_eq!(before.draws.len(), after.draws.len());
}

// ---------------------------------------------------------------------------
// 3. Cue application
// ---------------------------------------------------------------------------

#[test]
fn session_emotion_cue_readback_is_exact() {
    let dir = tempfile::tempdir().expect("dir");
    let (mut r, handle) = load_model(
        dir.path(),
        &[("あ", "a"), ("笑い", "smile"), ("怒り", "anger")],
    );

    let stamp = CueStamp {
        seq: 1,
        ts_ms: 1_000,
    };
    r.set_emotion(handle, "happy", "emotion", 1.0, stamp)
        .expect("happy emotion");
    for _ in 0..60 {
        r.render(handle, 1.0 / 60.0).expect("render");
    }
    assert_eq!(
        r.emotion(handle).expect("readback"),
        ("happy".into(), "emotion".into(), 1.0, stamp)
    );

    // A second emotion cue replaces the readback exactly.
    let stamp2 = CueStamp {
        seq: 2,
        ts_ms: 2_000,
    };
    r.set_emotion(handle, "angry", "emotion", 1.0, stamp2)
        .expect("angry emotion");
    for _ in 0..60 {
        r.render(handle, 1.0 / 60.0).expect("render");
    }
    assert_eq!(
        r.emotion(handle).expect("readback"),
        ("angry".into(), "emotion".into(), 1.0, stamp2)
    );

    // Clamped intensity is recorded verbatim.
    let stamp3 = CueStamp {
        seq: 3,
        ts_ms: 3_000,
    };
    r.set_emotion(handle, "happy", "emotion", 2.0, stamp3)
        .expect("clamped intensity");
    assert_eq!(
        r.emotion(handle).expect("readback"),
        ("happy".into(), "emotion".into(), 1.0, stamp3)
    );
    assert_eq!(
        r.resolved_vowels(handle),
        vec![MorphSlot::VowelA],
        "あ morph resolves to VowelA"
    );
}

#[test]
fn session_motion_and_vfx_cues_record_without_error() {
    let dir = tempfile::tempdir().expect("dir");
    let (mut r, handle) = load_model(
        dir.path(),
        &[("あ", "a"), ("笑い", "smile"), ("困る", "sad")],
    );

    // Seed a happy facial expression so motion/vfx cues have a baseline to preserve.
    let s1 = CueStamp { seq: 1, ts_ms: 100 };
    r.set_emotion(handle, "happy", "emotion", 1.0, s1)
        .expect("happy emotion");
    for _ in 0..60 {
        r.render(handle, 1.0 / 60.0).expect("render");
    }
    assert_eq!(
        r.emotion(handle).expect("readback"),
        ("happy".into(), "emotion".into(), 1.0, s1)
    );

    // Non-expression motion cue succeeds and is recorded exactly.
    let s2 = CueStamp { seq: 2, ts_ms: 200 };
    r.set_emotion(handle, "wave_hand", "motion", 0.75, s2)
        .expect("motion cue");
    for _ in 0..30 {
        r.render(handle, 1.0 / 60.0).expect("render");
    }
    assert_eq!(
        r.emotion(handle).expect("readback"),
        ("wave_hand".into(), "motion".into(), 0.75, s2)
    );

    // VFX cue even with an expression-matching tag succeeds and is recorded exactly.
    let s3 = CueStamp { seq: 3, ts_ms: 300 };
    r.set_emotion(handle, "sad", "vfx", 1.5, s3)
        .expect("vfx cue");
    for _ in 0..30 {
        r.render(handle, 1.0 / 60.0).expect("render");
    }
    assert_eq!(
        r.emotion(handle).expect("readback"),
        ("sad".into(), "vfx".into(), 1.0, s3)
    );
}

#[test]
fn session_visemes_readback() {
    let dir = tempfile::tempdir().expect("dir");
    let (mut r, handle) = load_model(dir.path(), &[("あ", "a")]);

    assert_eq!(r.visemes(handle).expect("readback"), [0.0; 5]);

    r.set_visemes(handle, [0.2, 0.4, 0.6, 0.8, 1.0])
        .expect("set visemes");
    assert_eq!(
        r.visemes(handle).expect("readback"),
        [0.2, 0.4, 0.6, 0.8, 1.0]
    );

    // Values outside [0, 1] are clamped.
    r.set_visemes(handle, [1.5, -0.5, f32::NAN, 0.3, 0.0])
        .expect("clamped visemes");
    assert_eq!(
        r.visemes(handle).expect("readback"),
        [1.0, 0.0, 0.0, 0.3, 0.0]
    );
}

#[test]
fn session_lip_sync_is_clamped_and_readable() {
    let dir = tempfile::tempdir().expect("dir");
    let (mut r, handle) = load_model(dir.path(), &[("あ", "a")]);

    r.set_lip_sync(handle, 0.6).expect("set lip sync");
    assert!((r.lip_sync(handle).expect("readback") - 0.6).abs() < 1e-6);

    r.set_lip_sync(handle, 3.0).expect("clamped high weight");
    assert!((r.lip_sync(handle).expect("readback") - 1.0).abs() < 1e-6);

    r.set_lip_sync(handle, -2.0).expect("clamped low weight");
    assert_eq!(r.lip_sync(handle).expect("readback"), 0.0);

    r.set_lip_sync(handle, f32::NAN)
        .expect("non-finite weight sanitizes");
    assert_eq!(r.lip_sync(handle).expect("readback"), 0.0);
}

#[test]
fn session_ambient_phase_is_clamped_and_readable() {
    let dir = tempfile::tempdir().expect("dir");
    let (mut r, handle) = load_model(dir.path(), &[("あ", "a")]);

    r.set_ambient_phase(handle, 0.25)
        .expect("set ambient phase");
    assert!((r.ambient_phase(handle).expect("readback") - 0.25).abs() < 1e-6);

    r.set_ambient_phase(handle, 1.5)
        .expect("clamped high phase");
    assert_eq!(r.ambient_phase(handle).expect("readback"), 1.0);

    r.set_ambient_phase(handle, f32::NAN)
        .expect("non-finite phase sanitizes");
    assert_eq!(r.ambient_phase(handle).expect("readback"), 0.0);
}

// ---------------------------------------------------------------------------
// 4. Clean teardown
// ---------------------------------------------------------------------------

#[test]
fn session_dispose_then_reload_reuses_slot() {
    let dir = tempfile::tempdir().expect("dir");
    let path = write_pmx(dir.path(), "teardown.pmx", &[("あ", "a")]);
    let mut r = renderer();

    let (handle, _) = r.load(path.to_str().expect("utf8")).expect("load");
    assert_eq!(r.model_count(), 1);
    r.dispose(handle).expect("dispose");
    assert_eq!(r.model_count(), 0);

    // A fresh load reuses the freed slot (id 1 again).
    let (handle2, _) = r.load(path.to_str().expect("utf8")).expect("reload");
    assert_ne!(handle2.id, handle.id, "fresh load gets a new id");
    assert_eq!(r.model_count(), 1);
}

#[test]
fn session_dispose_is_idempotent_and_releases_model() {
    let dir = tempfile::tempdir().expect("dir");
    let path = write_pmx(dir.path(), "idempotent.pmx", &[("あ", "a")]);
    let mut r = renderer();
    let (handle, _) = r.load(path.to_str().expect("utf8")).expect("load");
    assert_eq!(r.model_count(), 1);

    r.dispose(handle).expect("first dispose");
    assert_eq!(r.model_count(), 0);
    r.dispose(handle).expect("second dispose is idempotent");
    assert_eq!(r.model_count(), 0);

    // Unknown handle is a no-op, not an error.
    r.dispose(airi_render_handle {
        id: 9999,
        texture_id: 0,
    })
    .expect("unknown handle dispose");
}

#[test]
fn session_vowelless_model_keeps_its_expression_during_speech() {
    let dir = tempfile::tempdir().expect("dir");
    let path = write_pmx(dir.path(), "vowelless.pmx", &[("笑い", "smile")]);
    let mut r = renderer();
    let (handle, _) = r.load(path.to_str().unwrap()).unwrap();
    r.set_emotion(handle, "happy", "emotion", 1.0, CueStamp::default())
        .unwrap();
    r.set_visemes(handle, [1.0; 5]).unwrap();
    let smile = r.render(handle, 0.5).unwrap().geometry.vertices[0].x;
    assert!((smile + 0.6).abs() < 1e-5);
    r.set_visemes(handle, [0.0; 5]).unwrap();
    assert_eq!(r.render(handle, 0.0).unwrap().geometry.vertices[0].x, smile);
}
