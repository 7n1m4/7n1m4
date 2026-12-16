// SPDX-License-Identifier: MIT
//! Deterministic integration tests for edge cases of the Live2D and Spine
//! native renderers.
//!
//! Covers: loud Cubism-Core-absent error for Live2D, corrupt/invalid Spine
//! skeleton rejection, and model3/atlas parser edge cases.

use anima_render::contract::ffi::{kind, RenderBackend, TextureRegistry};
use anima_render::live2d_native::model3::load_model;
use anima_render::spine_native::{SpineNativeError, SpineNativeRenderer};
use std::ffi::c_void;
use std::ptr;
use tempfile::TempDir;

unsafe extern "C" fn noop_register(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
    1
}

unsafe extern "C" fn noop_release(_ctx: *mut c_void, _id: u32) {}

fn test_registry() -> TextureRegistry {
    TextureRegistry::new(noop_register, noop_release, ptr::null_mut())
}

#[test]
fn live2d_loud_cubism_core_absent_error() {
    let mut backend = RenderBackend::create(kind::LIVE2D, test_registry());
    assert!(
        !backend.is_available(),
        "Live2D backend must report unavailable without Cubism Core"
    );
    let dir = TempDir::new().expect("temp dir");
    let model_path = dir.path().join("model.model3.json");
    std::fs::write(
        &model_path,
        br#"{"FileReferences":{"Moc":"m.moc3","Textures":[]}}"#,
    )
    .unwrap();
    let err = backend
        .load(model_path.to_str().unwrap())
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Cubism Core not present"),
        "expected loud Core-absent error, got: {err}"
    );
}

#[test]
fn spine_load_missing_bundle_is_load_error() {
    let mut renderer = SpineNativeRenderer::create(test_registry());
    let err = renderer.load("/nonexistent/path.bundle").unwrap_err();
    match &err {
        SpineNativeError::Load(inner) => {
            assert!(inner.to_string().contains("cannot read bundle"), "{inner}");
        }
        other => panic!("expected Load, got {other:?}"),
    }
    assert!(err.to_string().starts_with("spine load failed:"));
}

#[test]
fn spine_load_corrupt_skeleton_is_load_error() {
    // A bundle with a non-JSON skeleton body must fail loudly as a load
    // error, never fabricate a frame.
    let dir = TempDir::new().expect("temp dir");
    let bundle_path = dir.path().join("model.bundle");
    let mut bundle = Vec::new();
    bundle.push(kind::SPINE as u8);
    bundle.push(0u8); // skel_is_binary = 0 (text)
    bundle.extend_from_slice(&(5u32).to_le_bytes());
    bundle.extend_from_slice(b"notjson"); // invalid skeleton JSON
    bundle.extend_from_slice(&(0u32).to_le_bytes()); // empty atlas
    std::fs::write(&bundle_path, &bundle).unwrap();

    let mut renderer = SpineNativeRenderer::create(test_registry());
    let err = renderer.load(bundle_path.to_str().unwrap()).unwrap_err();
    match &err {
        SpineNativeError::Load(_) => {}
        other => panic!("expected Load, got {other:?}"),
    }
    assert!(err.to_string().starts_with("spine load failed:"));
}

#[test]
fn live2d_model3_missing_file_references() {
    let dir = TempDir::new().expect("temp dir");
    let model_path = dir.path().join("model.model3.json");
    std::fs::write(&model_path, br#"{"Version":3}"#).unwrap();
    let err = load_model(&model_path).unwrap_err();
    assert!(err.to_string().contains("FileReferences"), "{err}");
}

#[test]
fn live2d_model3_missing_moc() {
    let dir = TempDir::new().expect("temp dir");
    let model_path = dir.path().join("model.model3.json");
    std::fs::write(
        &model_path,
        br#"{"FileReferences":{"Textures":[]}}"#,
    )
    .unwrap();
    let err = load_model(&model_path).unwrap_err();
    assert!(err.to_string().contains("Moc is missing"), "{err}");
}

#[test]
fn live2d_model3_empty_moc() {
    let dir = TempDir::new().expect("temp dir");
    std::fs::write(dir.path().join("m.moc3"), b"").unwrap();
    let model_path = dir.path().join("model.model3.json");
    std::fs::write(
        &model_path,
        br#"{"FileReferences":{"Moc":"m.moc3","Textures":[]}}"#,
    )
    .unwrap();
    let err = load_model(&model_path).unwrap_err();
    assert!(err.to_string().contains("moc file is empty"), "{err}");
}

#[test]
fn spine_renderer_kind_reports_spine() {
    let renderer = SpineNativeRenderer::create(test_registry());
    assert_eq!(renderer.kind(), anima_render::BackendKind::Spine);
    assert!(renderer.is_available());
}
