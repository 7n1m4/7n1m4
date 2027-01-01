// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the public MMD native renderer surface
//! (`crates/anima-render/src/mmd_native/mod.rs`).
//!
//! Covers: invalid/corrupt PMX load rejection, missing path error, viewport
//! (render scale) bounds, and backend availability/capability checks.

use anima_render::contract::{airi_render_handle, backend::BackendKind, ffi::TextureRegistry};
use anima_render::mmd_native::{MmdNativeError, MmdNativeRenderer, MorphSlot};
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
    w_u32(&mut buf, 0);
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
    w_index_signed(&mut buf, 1, -1);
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

// ---------------------------------------------------------------------------
// 1. Corrupt / invalid PMX load rejection
// ---------------------------------------------------------------------------

#[test]
fn load_rejects_bad_magic() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("bad.pmx");
    std::fs::write(&path, b"NOTPMX").expect("write corrupt pmx");
    let mut renderer = renderer();
    let err = renderer.load(path.to_str().expect("utf8")).unwrap_err();
    assert!(
        matches!(err, MmdNativeError::Load(_)),
        "expected Load variant, got {err:?}"
    );
    assert!(err.to_string().contains("bad PMX magic"), "{err}");
}

#[test]
fn load_rejects_truncated_pmx() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("trunc.pmx");
    // Valid header but truncated before the vertex section completes.
    std::fs::write(&path, &base_header(ENC_UTF8, 0)[..10]).expect("write truncated pmx");
    let mut renderer = renderer();
    let err = renderer.load(path.to_str().expect("utf8")).unwrap_err();
    assert!(
        matches!(err, MmdNativeError::Load(_)),
        "expected Load variant, got {err:?}"
    );
}

#[test]
fn load_rejects_unsupported_version() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("ver.pmx");
    let mut buf = base_header(ENC_UTF8, 0);
    // Overwrite the version f32 (bytes 4..8) with 1.0.
    buf[4..8].copy_from_slice(&1.0f32.to_le_bytes());
    std::fs::write(&path, buf).expect("write pmx");
    let mut renderer = renderer();
    let err = renderer.load(path.to_str().expect("utf8")).unwrap_err();
    assert!(
        matches!(err, MmdNativeError::Load(_)),
        "expected Load variant, got {err:?}"
    );
    assert!(err.to_string().contains("unsupported PMX version"), "{err}");
}

#[test]
fn loading_another_model_does_not_inherit_the_previous_vowels() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pmx(dir.path(), "speaking.pmx", &[("お", "o")]);
    let mut renderer = renderer();
    let (first, _) = renderer.load(path.to_str().unwrap()).unwrap();
    renderer
        .set_visemes(first, [0.0, 0.0, 0.0, 0.0, 1.0])
        .unwrap();
    assert_eq!(
        renderer.render(first, 0.0).unwrap().geometry.vertices[0].x,
        -0.5
    );
    renderer.dispose(first).unwrap();
    let replacement = write_pmx(dir.path(), "replacement.pmx", &[("お", "o")]);
    let (second, _) = renderer.load(replacement.to_str().unwrap()).unwrap();
    assert_eq!(
        renderer.render(second, 0.0).unwrap().geometry.vertices[0].x,
        -1.0
    );
}

// ---------------------------------------------------------------------------
// 2. Missing path error
// ---------------------------------------------------------------------------

#[test]
fn load_rejects_missing_path() {
    let mut renderer = renderer();
    let err = renderer
        .load("/nonexistent/definitely-missing-nem154-model.pmx")
        .unwrap_err();
    assert!(
        matches!(err, MmdNativeError::Load(_)),
        "expected Load variant for missing file, got {err:?}"
    );
}

// ---------------------------------------------------------------------------
// 3. Viewport / render-scale bounds
// ---------------------------------------------------------------------------

#[test]
fn load_with_options_clamps_output_surface() {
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

    // Zero/negative scale clamps to the 51 px minimum.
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
fn load_with_options_invalid_json_uses_defaults() {
    let dir = tempfile::tempdir().expect("dir");
    let path = write_pmx(dir.path(), "opts.pmx", &[("あ", "a")]);
    for garbage in [
        "not json",
        "{",
        "42",
        "null",
        "true",
        "{\"mmdRenderScale\": \"big\"}",
    ] {
        let mut r = renderer();
        let (handle, _) = r
            .load_with_options(path.to_str().expect("utf8"), Some(garbage))
            .expect("load with garbage options must fall back to defaults");
        let pages = r.pages(handle).expect("pages");
        let output = pages
            .iter()
            .find(|p| p.name == "mmd-output")
            .expect("output page");
        assert_eq!(output.width, 512, "garbage {garbage:?}");
        assert_eq!(output.height, 512, "garbage {garbage:?}");
    }
}

// ---------------------------------------------------------------------------
// 4. Backend availability / capability checks
// ---------------------------------------------------------------------------

#[test]
fn backend_kind_and_model_count() {
    let r = renderer();
    assert_eq!(r.kind(), BackendKind::Mmd);
    assert_eq!(r.model_count(), 0);

    let dir = tempfile::tempdir().expect("dir");
    let path = write_pmx(dir.path(), "cap.pmx", &[("あ", "a")]);
    let mut r = renderer();
    let (handle, _) = r.load(path.to_str().expect("utf8")).expect("load pmx");
    assert_eq!(r.model_count(), 1);
    assert_eq!(handle.id, 1);
    assert_ne!(handle.texture_id, 0);
    assert_ne!(handle.texture_id, u32::MAX);

    // Resolved vowel must be present for a model that has あ.
    assert_eq!(r.resolved_vowels(handle), vec![MorphSlot::VowelA]);
}

#[test]
fn dispose_is_idempotent_and_releases_model() {
    let dir = tempfile::tempdir().expect("dir");
    let path = write_pmx(dir.path(), "disp.pmx", &[("あ", "a")]);
    let mut r = renderer();
    let (handle, _) = r.load(path.to_str().expect("utf8")).expect("load pmx");
    assert_eq!(r.model_count(), 1);
    r.dispose(handle).expect("dispose");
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
