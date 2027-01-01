// SPDX-License-Identifier: MIT
//! Deterministic integration tests for edge cases of
//! [`anima_render::vrm_native::VrmNativeRenderer`] and its frozen C ABI.
//!
//! Covers invalid-bytes load rejection, missing-file errors,
//! output-surface/viewport bounds, and expression/viseme/motion setters on a
//! minimal valid VRM. Tests only the crate's public exports.

use std::ffi::{c_void, CString};
use std::sync::atomic::{AtomicU32, Ordering};

use anima_render::contract::{CueStamp, TextureFormat, TextureRegistry};
use anima_render::vrm_native::{
    anima_vrm_create, anima_vrm_destroy, anima_vrm_load, anima_vrm_load_vrma,
    anima_vrm_play_motion, anima_vrm_stop_motion, VrmCInstance, VrmNativeError, VrmNativeRenderer,
    OUTPUT_SIZE,
};

#[path = "support/minimal_vrm.rs"]
mod minimal_vrm;

const VRM_OK: i32 = 0;
const VRM_ERR: i32 = 1;

struct RegistryState {
    next: AtomicU32,
    registered: AtomicU32,
    released: AtomicU32,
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

struct Harness {
    state: Box<RegistryState>,
}

impl Harness {
    fn new() -> Self {
        Self {
            state: Box::new(RegistryState {
                next: AtomicU32::new(1),
                registered: AtomicU32::new(0),
                released: AtomicU32::new(0),
            }),
        }
    }

    fn state_ptr(&self) -> *mut c_void {
        &*self.state as *const RegistryState as *mut c_void
    }

    fn registry(&self) -> TextureRegistry {
        TextureRegistry::new(register_cb, release_cb, self.state_ptr())
    }

    fn registered(&self) -> u32 {
        self.state.registered.load(Ordering::SeqCst)
    }

    fn released(&self) -> u32 {
        self.state.released.load(Ordering::SeqCst)
    }
}

/// A missing file must fail loudly with [`VrmNativeError::Load`] and mint no
/// textures.
#[test]
fn load_missing_file_returns_load_error() {
    let harness = Harness::new();
    let mut renderer = VrmNativeRenderer::create(harness.registry());

    let err = renderer
        .load("/nonexistent/does-not-exist.vrm")
        .expect_err("a missing file must fail loudly");
    assert!(
        matches!(err, VrmNativeError::Load(_)),
        "unexpected error: {err}"
    );
    assert!(!err.to_string().is_empty());
    assert_eq!(harness.registered(), 0);
    assert_eq!(harness.released(), 0);
    assert_eq!(renderer.model_count(), 0);
}

/// Corrupt bytes must fail loudly and mint no textures.
#[test]
fn load_invalid_bytes_returns_load_error() {
    let harness = Harness::new();
    let mut renderer = VrmNativeRenderer::create(harness.registry());

    let dir = tempfile::tempdir().expect("temp dir");
    let corrupt = dir.path().join("corrupt.vrm");
    std::fs::write(&corrupt, b"not a glTF binary at all").expect("write corrupt");
    let err = renderer
        .load(corrupt.to_str().unwrap())
        .expect_err("a corrupt VRM must fail loudly");
    assert!(
        matches!(
            err,
            VrmNativeError::Load(_) | VrmNativeError::UnsupportedDocument(_)
        ),
        "unexpected error: {err}"
    );
    assert!(!err.to_string().is_empty());
    assert_eq!(harness.registered(), 0);
    assert_eq!(harness.released(), 0);
}

/// The shaded output surface is always [`OUTPUT_SIZE`] x [`OUTPUT_SIZE`]
/// regardless of model content, and rendering does not resize it.
#[test]
fn output_page_is_frozen_output_size() {
    let harness = Harness::new();
    let mut renderer = VrmNativeRenderer::create(harness.registry());

    let file = minimal_vrm::expression_fixture();
    let (handle, _frame) = renderer
        .load(file.path().to_str().unwrap())
        .expect("minimal VRM should load");

    let pages = renderer.pages(handle).expect("pages");
    let output = pages.last().expect("output page");
    assert_eq!(output.name, "vrm-output");
    assert_eq!(output.width, OUTPUT_SIZE);
    assert_eq!(output.height, OUTPUT_SIZE);
    assert_eq!(output.format, TextureFormat::Rgba8);
    assert_eq!(
        output.pixels.len(),
        (OUTPUT_SIZE as usize * OUTPUT_SIZE as usize * 4)
    );

    // Rendering does not resize the output surface.
    let _ = renderer.render(handle, 1.0 / 60.0).expect("render");
    let pages = renderer.pages(handle).expect("pages");
    let output = pages.last().expect("output page");
    assert_eq!(output.width, OUTPUT_SIZE);
    assert_eq!(output.height, OUTPUT_SIZE);

    renderer.dispose(handle).expect("dispose");
}

/// Lip-sync and viseme weights are clamped to `[0, 1]`; NaN and +/-Inf
/// collapse to `0.0` instead of poisoning blendshape weights.
#[test]
fn lip_sync_and_viseme_weights_clamp_to_unit_bounds() {
    let harness = Harness::new();
    let mut renderer = VrmNativeRenderer::create(harness.registry());

    let file = minimal_vrm::expression_fixture();
    let (handle, _) = renderer
        .load(file.path().to_str().unwrap())
        .expect("minimal VRM should load");

    // NaN and +/-Inf collapse to 0.0.
    renderer.set_lip_sync(handle, f32::NAN).unwrap();
    assert_eq!(renderer.lip_sync(handle).unwrap(), 0.0);
    renderer.set_lip_sync(handle, f32::INFINITY).unwrap();
    assert_eq!(renderer.lip_sync(handle).unwrap(), 0.0);
    renderer.set_lip_sync(handle, f32::NEG_INFINITY).unwrap();
    assert_eq!(renderer.lip_sync(handle).unwrap(), 0.0);

    // Above 1 clamps to 1, below 0 clamps to 0.
    renderer.set_lip_sync(handle, 2.5).unwrap();
    assert_eq!(renderer.lip_sync(handle).unwrap(), 1.0);
    renderer.set_lip_sync(handle, -0.5).unwrap();
    assert_eq!(renderer.lip_sync(handle).unwrap(), 0.0);
    renderer.set_lip_sync(handle, 0.7).unwrap();
    assert!((renderer.lip_sync(handle).unwrap() - 0.7).abs() < f32::EPSILON);

    // Visemes: NaN/Inf collapse to 0, out-of-range clamps per channel.
    renderer
        .set_visemes(handle, [f32::NAN, 2.0, -1.0, f32::INFINITY, 0.5])
        .unwrap();
    let v = renderer.visemes(handle).unwrap();
    assert_eq!(v[0], 0.0);
    assert_eq!(v[1], 1.0);
    assert_eq!(v[2], 0.0);
    assert_eq!(v[3], 0.0);
    assert!((v[4] - 0.5).abs() < f32::EPSILON);

    renderer.dispose(handle).expect("dispose");
}

/// Emotion intensity clamps to `[0, 1]`; NaN collapses to `0.0`. The cue
/// (tag, kind, intensity, stamp) is recorded verbatim for both `"emotion"`
/// and `"motion"` kinds.
#[test]
fn emotion_setter_clamps_and_records_metadata() {
    let harness = Harness::new();
    let mut renderer = VrmNativeRenderer::create(harness.registry());

    let file = minimal_vrm::expression_fixture();
    let (handle, _) = renderer
        .load(file.path().to_str().unwrap())
        .expect("minimal VRM should load");

    let stamp = CueStamp {
        seq: 7,
        ts_ms: 1_234_567,
    };

    // Intensity above 1 clamps to 1.
    renderer
        .set_emotion(handle, "happy", "emotion", 2.5, stamp)
        .unwrap();
    let (tag, kind, intensity, recorded) = renderer.emotion(handle).unwrap();
    assert_eq!(tag, "happy");
    assert_eq!(kind, "emotion");
    assert!((intensity - 1.0).abs() < f32::EPSILON);
    assert_eq!(recorded, stamp);

    // Negative intensity clamps to 0.
    renderer
        .set_emotion(handle, "sad", "emotion", -0.5, stamp)
        .unwrap();
    let (tag, kind, intensity, _) = renderer.emotion(handle).unwrap();
    assert_eq!(tag, "sad");
    assert_eq!(kind, "emotion");
    assert!((intensity - 0.0).abs() < f32::EPSILON);

    // NaN intensity collapses to 0.
    renderer
        .set_emotion(handle, "angry", "emotion", f32::NAN, stamp)
        .unwrap();
    let (tag, _, intensity, _) = renderer.emotion(handle).unwrap();
    assert_eq!(tag, "angry");
    assert!((intensity - 0.0).abs() < f32::EPSILON);

    // "motion" kind records metadata without driving expression weights.
    renderer
        .set_emotion(handle, "wave", "motion", 1.0, stamp)
        .unwrap();
    let (tag, kind, intensity, _) = renderer.emotion(handle).unwrap();
    assert_eq!(tag, "wave");
    assert_eq!(kind, "motion");
    assert!((intensity - 1.0).abs() < f32::EPSILON);

    renderer.dispose(handle).expect("dispose");
}

/// Motion setters via the frozen C ABI: playing an unknown clip fails loudly,
/// stopping with nothing playing is a no-op, and loading invalid VRMA bytes
/// fails loudly.
#[test]
fn motion_unknown_and_invalid_fail_loudly_via_c_abi() {
    let harness = Harness::new();

    let mut renderer: *mut VrmCInstance = std::ptr::null_mut();
    let ret = unsafe {
        anima_vrm_create(
            Some(register_cb),
            Some(release_cb),
            harness.state_ptr(),
            &mut renderer,
        )
    };
    assert_eq!(ret, VRM_OK);
    assert!(!renderer.is_null());

    let file = minimal_vrm::expression_fixture();
    let path = CString::new(file.path().to_str().unwrap()).unwrap();

    let mut id: u64 = 0;
    let mut texture_id: u32 = 0;
    let ret = unsafe { anima_vrm_load(renderer, path.as_ptr(), &mut id, &mut texture_id) };
    assert_eq!(ret, VRM_OK);
    assert_ne!(id, 0);
    assert_ne!(texture_id, 0);

    // Playing an unknown motion fails loudly.
    let name = CString::new("nonexistent").unwrap();
    let ret = unsafe { anima_vrm_play_motion(renderer, id, name.as_ptr(), 0, 0.5, 1.0) };
    assert_eq!(ret, VRM_ERR);

    // Stopping with nothing playing is a no-op (succeeds).
    let ret = unsafe { anima_vrm_stop_motion(renderer, id, 0.5) };
    assert_eq!(ret, VRM_OK);

    // load_vrma with invalid bytes fails loudly.
    let dir = tempfile::tempdir().expect("temp dir");
    let invalid = dir.path().join("bad.vrm");
    std::fs::write(&invalid, b"not a vrma at all").expect("write invalid");
    let invalid_name = CString::new("bad-clip").unwrap();
    let invalid_path = CString::new(invalid.to_str().unwrap()).unwrap();
    let ret =
        unsafe { anima_vrm_load_vrma(renderer, id, invalid_name.as_ptr(), invalid_path.as_ptr()) };
    assert_eq!(ret, VRM_ERR);

    unsafe {
        anima_vrm_destroy(renderer);
    }
}
