// SPDX-License-Identifier: MIT
//! Live2D native engine: Cubism `.model3.json` loading, motion and
//! expression evaluation, and CPU rasterization behind the frozen C
//! ABI the C++ backend (`cpp/live2d_backend.cpp`) drives.
//!
//! The C++ side owns the Cubism Core model (parameter table, drawable
//! geometry) and calls into this bundle for three services: the raw
//! `.moc3` bytes to revive in the Core, parameter evaluation
//! (idle motion, auto-blink, gaze, expression, lip-sync) over the
//! Core's parameter table, and rasterization of the Core's drawable
//! snapshot into one `512x512` RGBA8 output page.
//!
//! # Frozen C ABI
//!
//! Ten `anima_live2d_bundle_*` exports. Every function returns `0` on
//! success and nonzero on failure unless noted `void`; `load` writes a
//! NUL-terminated diagnostic into the caller's error buffer. Null
//! bundle pointers are tolerated by the setters/destroy (no-ops) and
//! reported as failures by the queries.

pub mod model3;
pub mod motion;
pub mod raster;

use std::ffi::{c_char, CStr};
use std::path::Path;

use model3::Live2dModel;
use motion::{Live2dOptions, ParamEvaluator};
use raster::{CanvasMapping, RasterDrawable};

/// Opaque Live2D bundle + evaluator + CPU rasterizer handle owned
/// across the C ABI.
pub struct AnimaLive2dBundle {
    /// Loaded model document (moc, textures, expressions, idle motion).
    model: Live2dModel,
    /// Options parsed from the latest `options_json`.
    options: Live2dOptions,
    /// Parameter evaluator state (time, blink, gaze, expression, lip-sync).
    evaluator: ParamEvaluator,
    /// Latest rasterized `512x512` RGBA8 page (empty until rasterized).
    output_page: Vec<u8>,
}

/// One Cubism parameter row exchanged with the C++ Core.
///
/// Layout is frozen against `AnimaLive2dParam` in `cpp/live2d_backend.h`.
#[repr(C)]
pub struct AnimaLive2dParam {
    /// NUL-terminated Cubism parameter id (owned by the C++ side).
    pub id: *const c_char,
    /// Authored minimum value.
    pub min_value: f32,
    /// Authored maximum value.
    pub max_value: f32,
    /// Authored default value.
    pub default_value: f32,
    /// Evaluated value (written back by `eval_params`).
    pub value: f32,
}

/// One drawable handed from the Cubism Core to the rasterizer.
///
/// Layout is frozen against `AnimaLive2dDrawable` in
/// `cpp/live2d_backend.h`.
#[repr(C)]
pub struct AnimaLive2dDrawable {
    /// Index into the model's texture list.
    pub texture_index: i32,
    /// Ascending paint order; lower draws first.
    pub render_order: i32,
    /// Drawable opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// Constant flags: bit0 additive, bit1 multiplicative,
    /// bit2 double-sided, bit3 inverted mask.
    pub constant_flags: u8,
    /// Dynamic flags: bit0 visible.
    pub dynamic_flags: u8,
    /// Number of entries in `masks`.
    pub mask_count: i32,
    /// Drawable indices (into the same slice) used as clipping masks.
    pub masks: *const i32,
    /// Number of vertices.
    pub vertex_count: i32,
    /// Interleaved `(x, y)` canvas-space positions (`vertex_count * 2`).
    pub vertex_positions: *const f32,
    /// Interleaved `(u, v)` texture coordinates (`vertex_count * 2`).
    pub vertex_uvs: *const f32,
    /// Number of triangle indices.
    pub index_count: i32,
    /// Triangle indices into the vertex arrays.
    pub indices: *const u16,
}

/// Frozen C ABI success code.
const OK: i32 = 0;
/// Frozen C ABI failure code.
const ERR: i32 = 1;

/// Read a nullable C string as Rust text (`""` when null/invalid UTF-8).
///
/// # Safety
///
/// `ptr` must be null or a valid NUL-terminated string for the call.
unsafe fn c_str_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: caller guarantees NUL-terminated validity.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

/// Write `message` NUL-terminated into `err[..err_cap]` when writable.
///
/// # Safety
///
/// `err` must be null or writable for `err_cap` bytes.
unsafe fn write_error(err: *mut c_char, err_cap: usize, message: &str) {
    if err.is_null() || err_cap == 0 {
        return;
    }
    let bytes = message.as_bytes();
    let room = err_cap - 1;
    let n = bytes.len().min(room);
    // SAFETY: caller guarantees `err` writable for `err_cap` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), err as *mut u8, n);
        *err.add(n) = 0;
    }
}

/// Borrow the bundle behind `ptr` mutably, or `None` when null.
///
/// # Safety
///
/// `ptr` must be null or a live bundle from [`anima_live2d_bundle_load`].
unsafe fn bundle_mut<'a>(ptr: *mut AnimaLive2dBundle) -> Option<&'a mut AnimaLive2dBundle> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller guarantees a live, exclusively-held bundle.
    Some(unsafe { &mut *ptr })
}

/// Borrow the bundle behind `ptr` immutably, or `None` when null.
///
/// # Safety
///
/// `ptr` must be null or a live bundle from [`anima_live2d_bundle_load`].
unsafe fn bundle_ref<'a>(ptr: *const AnimaLive2dBundle) -> Option<&'a AnimaLive2dBundle> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller guarantees a live bundle.
    Some(unsafe { &*ptr })
}

/// Convert one C drawable into the owned rasterizer form.
///
/// # Safety
///
/// The drawable's arrays must be valid for its counts; null arrays
/// with a positive count yield an empty (size-0) copy, which the
/// rasterizer then skips.
unsafe fn convert_drawable(d: &AnimaLive2dDrawable) -> RasterDrawable {
    // SAFETY: caller guarantees the arrays valid for their counts.
    unsafe {
        let vc = d.vertex_count.max(0) as usize;
        let positions: Vec<f32> = if d.vertex_positions.is_null() || vc == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(d.vertex_positions, vc * 2).to_vec()
        };
        let uvs: Vec<f32> = if d.vertex_uvs.is_null() || vc == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(d.vertex_uvs, vc * 2).to_vec()
        };
        let ic = d.index_count.max(0) as usize;
        let indices: Vec<u16> = if d.indices.is_null() || ic == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(d.indices, ic).to_vec()
        };
        let mc = d.mask_count.max(0) as usize;
        let masks: Vec<i32> = if d.masks.is_null() || mc == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(d.masks, mc).to_vec()
        };
        RasterDrawable {
            texture_index: d.texture_index,
            render_order: d.render_order,
            opacity: d.opacity,
            constant_flags: d.constant_flags,
            dynamic_flags: d.dynamic_flags,
            masks,
            positions,
            uvs,
            indices,
        }
    }
}

/// Load a Live2D bundle from `asset_path` (`.model3.json`, its
/// directory, or a `live2d-zip` archive).
///
/// # Safety
///
/// `asset_path` must be non-null and NUL-terminated; `options_json`
/// may be null. `out_bundle` must be non-null and writable; `err`,
/// when non-null, must be writable for `err_cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn anima_live2d_bundle_load(
    asset_path: *const c_char,
    options_json: *const c_char,
    out_bundle: *mut *mut AnimaLive2dBundle,
    err: *mut c_char,
    err_cap: usize,
) -> i32 {
    // SAFETY: caller guarantees the pointer contracts above.
    unsafe {
        if asset_path.is_null() || out_bundle.is_null() {
            write_error(err, err_cap, "live2d: null asset_path or out_bundle");
            return ERR;
        }
        let path_text = c_str_to_string(asset_path);
        let options_text = if options_json.is_null() {
            None
        } else {
            Some(c_str_to_string(options_json))
        };
        let run = (|| -> anyhow::Result<AnimaLive2dBundle> {
            let model = model3::load_model(Path::new(&path_text))?;
            let options = Live2dOptions::from_json(options_text.as_deref())?;
            Ok(AnimaLive2dBundle {
                model,
                options,
                evaluator: ParamEvaluator::default(),
                output_page: Vec::new(),
            })
        })();
        match run {
            Ok(bundle) => {
                *out_bundle = Box::into_raw(Box::new(bundle));
                OK
            }
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                ERR
            }
        }
    }
}

/// Destroy a bundle from [`anima_live2d_bundle_load`]. Null is a no-op.
///
/// # Safety
///
/// `bundle` must be null or the exact pointer from the matching load,
/// not yet destroyed.
#[no_mangle]
pub unsafe extern "C" fn anima_live2d_bundle_destroy(bundle: *mut AnimaLive2dBundle) {
    if bundle.is_null() {
        return;
    }
    // SAFETY: caller guarantees the sole owning pointer.
    unsafe {
        drop(Box::from_raw(bundle));
    }
}

/// Borrow the bundle's raw `.moc3` bytes for Cubism Core revival.
///
/// # Safety
///
/// `bundle` must be live; `out_ptr`/`out_len` must be non-null and writable.
#[no_mangle]
pub unsafe extern "C" fn anima_live2d_bundle_moc(
    bundle: *const AnimaLive2dBundle,
    out_ptr: *mut *const u8,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: caller guarantees the contracts above.
    unsafe {
        let Some(bundle) = bundle_ref(bundle) else {
            return ERR;
        };
        if out_ptr.is_null() || out_len.is_null() {
            return ERR;
        }
        *out_ptr = bundle.model.moc_bytes.as_ptr();
        *out_len = bundle.model.moc_bytes.len();
        OK
    }
}

/// Replace the bundle's options from camelCase JSON server settings.
///
/// # Safety
///
/// `bundle` must be live or null; `options_json` may be null (defaults).
#[no_mangle]
pub unsafe extern "C" fn anima_live2d_bundle_set_options(
    bundle: *mut AnimaLive2dBundle,
    options_json: *const c_char,
) -> i32 {
    // SAFETY: caller guarantees the contracts above.
    unsafe {
        let Some(bundle) = bundle_mut(bundle) else {
            return ERR;
        };
        let text = if options_json.is_null() {
            None
        } else {
            Some(c_str_to_string(options_json))
        };
        match Live2dOptions::from_json(text.as_deref()) {
            Ok(options) => {
                bundle.options = options;
                OK
            }
            Err(_) => ERR,
        }
    }
}

/// Record the continuous mouth-open weight.
///
/// # Safety
///
/// `bundle` must be live or null (null is a no-op).
#[no_mangle]
pub unsafe extern "C" fn anima_live2d_bundle_set_lip_sync(
    bundle: *mut AnimaLive2dBundle,
    weight: f32,
) {
    // SAFETY: caller guarantees the contract above.
    unsafe {
        if let Some(bundle) = bundle_mut(bundle) {
            bundle.evaluator.set_lip_sync(weight);
        }
    }
}

/// Record an emotion cue by tag and intensity.
///
/// # Safety
///
/// `bundle` must be live or null; `tag` must be non-null and
/// NUL-terminated, or null (treated as empty/`neutral`).
#[no_mangle]
pub unsafe extern "C" fn anima_live2d_bundle_set_emotion(
    bundle: *mut AnimaLive2dBundle,
    tag: *const c_char,
    intensity: f32,
) {
    // SAFETY: caller guarantees the contracts above.
    unsafe {
        if let Some(bundle) = bundle_mut(bundle) {
            let text = c_str_to_string(tag);
            bundle.evaluator.set_emotion(&text, intensity);
        }
    }
}

/// Record the continuous ambient phase (`0.0..=1.0`).
///
/// # Safety
///
/// `bundle` must be live or null (null is a no-op).
#[no_mangle]
pub unsafe extern "C" fn anima_live2d_bundle_set_ambient_phase(
    bundle: *mut AnimaLive2dBundle,
    phase: f32,
) {
    // SAFETY: caller guarantees the contract above.
    unsafe {
        if let Some(bundle) = bundle_mut(bundle) {
            bundle.evaluator.set_ambient_phase(phase);
        }
    }
}

/// Evaluate parameters: reset to defaults, then idle motion, gaze,
/// expression, auto-blink, and lip-sync (in that order), clamped per
/// parameter to `[min_value, max_value]`. Writes each row's `value`.
///
/// # Safety
///
/// `bundle` must be live or null; `params`, when non-null, must be
/// writable for `param_count` rows with valid NUL-terminated ids.
#[no_mangle]
pub unsafe extern "C" fn anima_live2d_bundle_eval_params(
    bundle: *mut AnimaLive2dBundle,
    delta_seconds: f32,
    params: *mut AnimaLive2dParam,
    param_count: usize,
) {
    // SAFETY: caller guarantees the contracts above.
    unsafe {
        let Some(bundle) = bundle_mut(bundle) else {
            return;
        };
        if params.is_null() || param_count == 0 {
            return;
        }
        let slice = std::slice::from_raw_parts_mut(params, param_count);
        let mut rows: Vec<(String, f32, f32, f32, f32)> = slice
            .iter()
            .map(|p| {
                (
                    c_str_to_string(p.id),
                    p.min_value,
                    p.max_value,
                    p.default_value,
                    p.value,
                )
            })
            .collect();
        bundle
            .evaluator
            .eval_params(&bundle.model, &bundle.options, delta_seconds, &mut rows);
        for (slot, row) in slice.iter_mut().zip(rows.iter()) {
            slot.value = row.4;
        }
    }
}

/// Rasterize the Core drawable snapshot into the bundle's output page.
///
/// # Safety
///
/// `bundle` must be live; `drawables`, when non-null, must be valid
/// for `drawable_count` rows (each array valid for its counts).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn anima_live2d_bundle_rasterize(
    bundle: *mut AnimaLive2dBundle,
    canvas_width: f32,
    canvas_height: f32,
    origin_x: f32,
    origin_y: f32,
    ppu: f32,
    drawables: *const AnimaLive2dDrawable,
    drawable_count: usize,
) -> i32 {
    // SAFETY: caller guarantees the contracts above.
    unsafe {
        let Some(bundle) = bundle_mut(bundle) else {
            return ERR;
        };
        let owned: Vec<RasterDrawable> = if drawables.is_null() || drawable_count == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(drawables, drawable_count)
                .iter()
                .map(|d| convert_drawable(d))
                .collect()
        };
        let mapping = CanvasMapping::new(canvas_width, canvas_height, origin_x, origin_y, ppu);
        match raster::rasterize(
            &bundle.model.textures,
            mapping,
            &owned,
            bundle.options.shadow_enabled(),
        ) {
            Ok(frame) => {
                bundle.output_page = frame;
                OK
            }
            Err(_) => ERR,
        }
    }
}

/// Borrow the latest rasterized page (`512x512` RGBA8).
///
/// # Safety
///
/// `bundle` must be live; every non-null out pointer must be writable.
#[no_mangle]
pub unsafe extern "C" fn anima_live2d_bundle_output_page(
    bundle: *const AnimaLive2dBundle,
    out_width: *mut u32,
    out_height: *mut u32,
    out_pixels: *mut *const u8,
    out_pixels_len: *mut usize,
) -> i32 {
    // SAFETY: caller guarantees the contracts above.
    unsafe {
        let Some(bundle) = bundle_ref(bundle) else {
            return ERR;
        };
        if !out_width.is_null() {
            *out_width = raster::OUTPUT_SIZE;
        }
        if !out_height.is_null() {
            *out_height = raster::OUTPUT_SIZE;
        }
        if !out_pixels.is_null() {
            *out_pixels = bundle.output_page.as_ptr();
        }
        if !out_pixels_len.is_null() {
            *out_pixels_len = bundle.output_page.len();
        }
        OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    /// Write the minimal bundle fixture and return its directory path.
    fn fixture_dir() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        // 1x1 red PNG texture.
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255u8, 0, 0, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let write = |rel: &str, bytes: &[u8]| {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
        };
        write("m.moc3", b"MOCBYTES!");
        write("t.png", &png.into_inner());
        write(
            "happy.exp3.json",
            br#"{"FadeInTime":0.3,"FadeOutTime":0.3,"Parameters":[{"Id":"ParamMouthOpenY","Value":0.5,"Blend":"Add"}]}"#,
        );
        write(
            "idle.motion3.json",
            br#"{"Meta":{"Duration":2.0,"Loop":true,"Fps":30},"Curves":[{"Target":"Parameter","Id":"ParamAngleX","Segments":[0,0,0,2,10]}]}"#,
        );
        write(
            "model.model3.json",
            br#"{"FileReferences":{"Moc":"m.moc3","Textures":["t.png"],"Expressions":[{"Name":"Happy","File":"happy.exp3.json"}],"Motions":{"Idle":[{"File":"idle.motion3.json"}]}},
            "Groups":[{"Target":"Parameter","Name":"LipSync","Ids":["ParamMouthOpenY"]},{"Target":"Parameter","Name":"EyeBlink","Ids":["ParamEyeLOpen","ParamEyeROpen"]}]}"#,
        );
        let path = dir.path().join("model.model3.json");
        (dir, path)
    }

    /// Load a bundle through the C ABI and hand back the raw pointer.
    fn load_bundle(path: &Path) -> *mut AnimaLive2dBundle {
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let mut out: *mut AnimaLive2dBundle = std::ptr::null_mut();
        let mut err = [0i8; 512];
        let rc = unsafe {
            anima_live2d_bundle_load(
                c_path.as_ptr(),
                std::ptr::null(),
                &mut out,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        assert_eq!(rc, 0, "load rc {rc}");
        assert!(!out.is_null());
        out
    }

    #[test]
    fn load_moc_and_destroy_round_trip() {
        let (_dir, path) = fixture_dir();
        let bundle = load_bundle(&path);
        let mut ptr: *const u8 = std::ptr::null();
        let mut len: usize = 0;
        let rc = unsafe { anima_live2d_bundle_moc(bundle, &mut ptr, &mut len) };
        assert_eq!(rc, 0);
        assert_eq!(len, 9);
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        assert_eq!(bytes, b"MOCBYTES!");
        unsafe { anima_live2d_bundle_destroy(bundle) };
    }

    #[test]
    fn bad_path_fails_loudly_with_error_text() {
        let mut out: *mut AnimaLive2dBundle = std::ptr::null_mut();
        let mut err = [0i8; 512];
        let c_path = CString::new("/nonexistent/model.model3.json").unwrap();
        let rc = unsafe {
            anima_live2d_bundle_load(
                c_path.as_ptr(),
                std::ptr::null(),
                &mut out,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        assert_ne!(rc, 0);
        assert!(out.is_null());
        let text = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
        assert!(!text.is_empty(), "error buffer filled: {text:?}");
    }

    #[test]
    fn null_arguments_are_safe() {
        unsafe {
            anima_live2d_bundle_destroy(std::ptr::null_mut());
            anima_live2d_bundle_set_lip_sync(std::ptr::null_mut(), 0.5);
            anima_live2d_bundle_set_emotion(std::ptr::null_mut(), std::ptr::null(), 1.0);
            anima_live2d_bundle_set_ambient_phase(std::ptr::null_mut(), 0.5);
            anima_live2d_bundle_eval_params(std::ptr::null_mut(), 0.016, std::ptr::null_mut(), 0);
            assert_ne!(
                anima_live2d_bundle_moc(std::ptr::null(), &mut std::ptr::null(), &mut 0usize),
                0
            );
            assert_ne!(
                anima_live2d_bundle_set_options(std::ptr::null_mut(), std::ptr::null()),
                0
            );
        }
    }

    #[test]
    fn options_json_round_trips_through_c_abi() {
        let (_dir, path) = fixture_dir();
        let bundle = load_bundle(&path);
        let opts = CString::new(
            r#"{"live2dDisableFocus":true,"live2dFollowSpeed":0.25,"live2dShadowEnabled":false}"#,
        )
        .unwrap();
        let rc = unsafe { anima_live2d_bundle_set_options(bundle, opts.as_ptr()) };
        assert_eq!(rc, 0);
        let b = unsafe { &*bundle };
        assert!(b.options.live2d_disable_focus);
        assert_eq!(b.options.live2d_follow_speed, 0.25);
        assert!(!b.options.live2d_shadow_enabled);
        unsafe { anima_live2d_bundle_destroy(bundle) };
    }

    #[test]
    fn eval_params_writes_back_through_c_array() {
        let (_dir, path) = fixture_dir();
        let bundle = load_bundle(&path);
        unsafe {
            let tag = CString::new("Happy").unwrap();
            anima_live2d_bundle_set_emotion(bundle, tag.as_ptr(), 1.0);
            anima_live2d_bundle_set_lip_sync(bundle, 0.9);
            let id = CString::new("ParamMouthOpenY").unwrap();
            let mut params = [AnimaLive2dParam {
                id: id.as_ptr(),
                min_value: 0.0,
                max_value: 1.0,
                default_value: 0.0,
                value: 0.0,
            }];
            anima_live2d_bundle_eval_params(bundle, 1.0, params.as_mut_ptr(), 1);
            assert!(
                (params[0].value - 0.9).abs() < 1e-4,
                "lip sync wins: {}",
                params[0].value
            );
            anima_live2d_bundle_destroy(bundle);
        }
    }

    #[test]
    fn rasterize_and_output_page_round_trip() {
        let (_dir, path) = fixture_dir();
        let bundle = load_bundle(&path);
        let positions = [-1.0f32, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0];
        let uvs = [0.0f32, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
        let indices = [0u16, 1, 2, 0, 2, 3];
        let mut masks = [0i32; 0];
        let drawable = AnimaLive2dDrawable {
            texture_index: 0,
            render_order: 0,
            opacity: 1.0,
            constant_flags: 0,
            dynamic_flags: 1,
            mask_count: 0,
            masks: masks.as_mut_ptr(),
            vertex_count: 4,
            vertex_positions: positions.as_ptr(),
            vertex_uvs: uvs.as_ptr(),
            index_count: 6,
            indices: indices.as_ptr(),
        };
        let rc = unsafe {
            anima_live2d_bundle_rasterize(bundle, 512.0, 512.0, 256.0, 256.0, 256.0, &drawable, 1)
        };
        assert_eq!(rc, 0);
        let mut w = 0u32;
        let mut h = 0u32;
        let mut ptr: *const u8 = std::ptr::null();
        let mut len = 0usize;
        let rc =
            unsafe { anima_live2d_bundle_output_page(bundle, &mut w, &mut h, &mut ptr, &mut len) };
        assert_eq!(rc, 0);
        assert_eq!((w, h), (512, 512));
        assert_eq!(len, 512 * 512 * 4);
        let center = unsafe { std::slice::from_raw_parts(ptr, len) }[(256 * 512 + 256) * 4];
        assert_eq!(center, 255, "red texture center");
        unsafe { anima_live2d_bundle_destroy(bundle) };
    }
}

#[cfg(test)]
mod tdd_w151_tests {
    use super::*;
    use std::ffi::CString;

    /// In-memory live bundle (no files): moc `[9, 8]`, no textures /
    /// expressions / idle motion, default options and evaluator.
    fn boxed_bundle() -> *mut AnimaLive2dBundle {
        Box::into_raw(Box::new(AnimaLive2dBundle {
            model: Live2dModel {
                moc_bytes: vec![9, 8],
                textures: Vec::new(),
                expressions: std::collections::HashMap::new(),
                idle_motion: None,
                lip_sync_params: Vec::new(),
                eye_blink_params: Vec::new(),
            },
            options: Live2dOptions::default(),
            evaluator: ParamEvaluator::default(),
            output_page: Vec::new(),
        }))
    }

    fn null_drawable() -> AnimaLive2dDrawable {
        AnimaLive2dDrawable {
            texture_index: 2,
            render_order: 3,
            opacity: 0.25,
            constant_flags: 0b1011,
            dynamic_flags: 1,
            mask_count: 0,
            masks: std::ptr::null(),
            vertex_count: 0,
            vertex_positions: std::ptr::null(),
            vertex_uvs: std::ptr::null(),
            index_count: 0,
            indices: std::ptr::null(),
        }
    }

    #[test]
    fn c_str_null_and_empty_are_empty_string() {
        assert_eq!(unsafe { c_str_to_string(std::ptr::null()) }, "");
        let empty = CString::new("").unwrap();
        assert_eq!(unsafe { c_str_to_string(empty.as_ptr()) }, "");
        // Bytes past the first NUL are not part of the C string.
        let bytes: [c_char; 5] = [b'a' as c_char, b'b' as c_char, 0, b'c' as c_char, 0];
        assert_eq!(unsafe { c_str_to_string(bytes.as_ptr()) }, "ab");
    }

    #[test]
    fn c_str_valid_and_invalid_utf8_lossy() {
        let valid = CString::new("héllo").unwrap();
        assert_eq!(unsafe { c_str_to_string(valid.as_ptr()) }, "héllo");
        // 0xFF is invalid UTF-8: lossy replacement, following byte kept.
        let raw: [c_char; 3] = [-1, b'a' as c_char, 0];
        assert_eq!(unsafe { c_str_to_string(raw.as_ptr()) }, "\u{fffd}a");
    }

    #[test]
    fn write_error_null_and_zero_cap_are_noops() {
        // Null buffer with a roomy cap, and non-null buffer with cap 0:
        // neither may write (cap-0 sentinel buffer stays untouched).
        unsafe { write_error(std::ptr::null_mut(), 16, "boom") };
        let mut buf = [b'X'; 8];
        unsafe { write_error(buf.as_mut_ptr() as *mut c_char, 0, "boom") };
        assert_eq!(&buf, b"XXXXXXXX");
    }

    #[test]
    fn write_error_truncates_and_nul_terminates() {
        // Message longer than cap-1: truncated, byte cap-1 is the NUL,
        // bytes at/past cap are untouched.
        let mut buf = [b'X'; 8];
        unsafe { write_error(buf.as_mut_ptr() as *mut c_char, 4, "abcdef") };
        assert_eq!(&buf, b"abc\0XXXX");
        // Exact fit: message fills cap-1, then NUL.
        let mut buf = [b'X'; 8];
        unsafe { write_error(buf.as_mut_ptr() as *mut c_char, 4, "abc") };
        assert_eq!(&buf, b"abc\0XXXX");
        // Empty message: only the terminating NUL is written.
        let mut buf = [b'X'; 8];
        unsafe { write_error(buf.as_mut_ptr() as *mut c_char, 8, "") };
        assert_eq!(&buf, b"\0XXXXXXX");
    }

    #[test]
    fn write_error_cap_one_writes_only_nul() {
        let mut buf = [b'X'; 4];
        unsafe { write_error(buf.as_mut_ptr() as *mut c_char, 1, "message") };
        assert_eq!(&buf, b"\0XXX");
    }

    #[test]
    fn bundle_null_ptrs_return_none_and_exports_fail() {
        assert!(unsafe { bundle_mut(std::ptr::null_mut()) }.is_none());
        assert!(unsafe { bundle_ref(std::ptr::null()) }.is_none());
        // moc on null bundle fails without touching the out slots.
        let sentinel_ptr = std::ptr::dangling::<u8>();
        let mut out_ptr: *const u8 = sentinel_ptr;
        let mut out_len: usize = 77;
        let rc = unsafe {
            anima_live2d_bundle_moc(std::ptr::null(), &mut out_ptr, &mut out_len)
        };
        assert_eq!(rc, ERR);
        assert_eq!(out_ptr, sentinel_ptr);
        assert_eq!(out_len, 77);
        // output_page on null bundle fails without touching out slots.
        let mut w = 11u32;
        let mut h = 22u32;
        let mut pixels: *const u8 = sentinel_ptr;
        let mut pixels_len = 33usize;
        let rc = unsafe {
            anima_live2d_bundle_output_page(
                std::ptr::null(),
                &mut w,
                &mut h,
                &mut pixels,
                &mut pixels_len,
            )
        };
        assert_eq!(rc, ERR);
        assert_eq!((w, h, pixels_len), (11, 22, 33));
        assert_eq!(pixels, sentinel_ptr);
        // Query/setter exports that report failure on a null bundle.
        assert_eq!(
            unsafe { anima_live2d_bundle_set_options(std::ptr::null_mut(), std::ptr::null()) },
            ERR
        );
        assert_eq!(
            unsafe {
                anima_live2d_bundle_rasterize(
                    std::ptr::null_mut(),
                    512.0,
                    512.0,
                    0.0,
                    0.0,
                    1.0,
                    std::ptr::null(),
                    0,
                )
            },
            ERR
        );
        unsafe { anima_live2d_bundle_destroy(std::ptr::null_mut()) };
    }

    #[test]
    fn bundle_live_ref_and_mut_borrow_the_same_bundle() {
        let bundle = boxed_bundle();
        let shared = unsafe { bundle_ref(bundle) }.expect("live bundle");
        assert!(std::ptr::eq(shared, unsafe { &*bundle }));
        assert_eq!(shared.model.moc_bytes, vec![9, 8]);
        let exclusive = unsafe { bundle_mut(bundle) }.expect("live bundle");
        assert_eq!(
            exclusive as *const AnimaLive2dBundle,
            bundle as *const AnimaLive2dBundle
        );
        exclusive.evaluator.set_lip_sync(0.3);
        assert_eq!(
            unsafe { bundle_ref(bundle) }
                .unwrap()
                .evaluator
                .lip_sync_weight,
            0.3
        );

        let other = boxed_bundle();
        let mouth = CString::new("SyntheticMouth").unwrap();
        let control = CString::new("SyntheticControl").unwrap();
        for handle in [bundle, other] {
            // SAFETY: each fixture is live and exclusively borrowed only for setup.
            let fixture = unsafe { bundle_mut(handle) }.expect("live bundle");
            fixture
                .model
                .lip_sync_params
                .push(mouth.to_str().unwrap().to_owned());
        }
        let evaluate = |handle| {
            let mut params = [
                AnimaLive2dParam {
                    id: mouth.as_ptr(),
                    min_value: 0.0,
                    max_value: 1.0,
                    default_value: 0.0,
                    value: 1.0,
                },
                AnimaLive2dParam {
                    id: control.as_ptr(),
                    min_value: 0.0,
                    max_value: 1.0,
                    default_value: 0.125,
                    value: 1.0,
                },
            ];
            // SAFETY: the handle and both IDs are live, and params owns all writable rows.
            unsafe {
                anima_live2d_bundle_eval_params(handle, 0.016, params.as_mut_ptr(), params.len());
            }
            (params[0].value, params[1].value)
        };

        // SAFETY: both handles remain live and unborrowed through the final evaluation.
        unsafe {
            anima_live2d_bundle_set_lip_sync(bundle, 0.75);
            anima_live2d_bundle_set_lip_sync(other, 0.25);
        }
        assert_eq!(evaluate(bundle), (0.75, 0.125));
        assert_eq!(evaluate(other), (0.25, 0.125));

        unsafe { anima_live2d_bundle_set_lip_sync(bundle, 0.0) };
        assert_eq!(evaluate(bundle), (0.0, 0.125));
        assert_eq!(evaluate(other), (0.25, 0.125));
        unsafe { anima_live2d_bundle_destroy(other) };
        unsafe { anima_live2d_bundle_destroy(bundle) };
    }

    #[test]
    fn load_null_args_fail_with_diagnostic() {
        // Null asset_path: diagnostic written, out_bundle untouched.
        let sentinel = std::ptr::dangling_mut::<AnimaLive2dBundle>();
        let mut out: *mut AnimaLive2dBundle = sentinel;
        let mut err = [0i8; 64];
        let rc = unsafe {
            anima_live2d_bundle_load(
                std::ptr::null(),
                std::ptr::null(),
                &mut out,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        assert_eq!(rc, ERR);
        assert_eq!(out, sentinel);
        let text = String::from_utf8_lossy(
            &err[..err.iter().position(|&b| b == 0).unwrap_or(err.len())]
                .iter()
                .map(|&b| b as u8)
                .collect::<Vec<u8>>(),
        )
        .into_owned();
        assert_eq!(text, "live2d: null asset_path or out_bundle");
        // Null out_bundle: diagnostic truncated to the small cap.
        let path = CString::new("model.model3.json").unwrap();
        let mut err = [b'X' as c_char; 8];
        let rc = unsafe {
            anima_live2d_bundle_load(
                path.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                err.as_mut_ptr(),
                5,
            )
        };
        assert_eq!(rc, ERR);
        assert_eq!(&err[..].iter().map(|&b| b as u8).collect::<Vec<u8>>(), b"live\0XXX");
        // Null everywhere (including err buffer): still a clean ERR.
        let rc = unsafe {
            anima_live2d_bundle_load(
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        };
        assert_eq!(rc, ERR);
    }

    #[test]
    fn moc_null_out_pointers_fail_without_clobbering() {
        let bundle = boxed_bundle();
        let sentinel_ptr = std::ptr::dangling::<u8>();
        // out_ptr null: out_len sentinel preserved.
        let mut len = 77usize;
        let rc = unsafe { anima_live2d_bundle_moc(bundle, std::ptr::null_mut(), &mut len) };
        assert_eq!(rc, ERR);
        assert_eq!(len, 77);
        // out_len null: out_ptr sentinel preserved.
        let mut ptr: *const u8 = sentinel_ptr;
        let rc = unsafe { anima_live2d_bundle_moc(bundle, &mut ptr, std::ptr::null_mut()) };
        assert_eq!(rc, ERR);
        assert_eq!(ptr, sentinel_ptr);
        // Both valid: points at the bundle's moc bytes.
        let rc = unsafe { anima_live2d_bundle_moc(bundle, &mut ptr, &mut len) };
        assert_eq!(rc, OK);
        assert_eq!(len, 2);
        assert_eq!(ptr, unsafe { bundle_ref(bundle) }.unwrap().model.moc_bytes.as_ptr());
        assert_eq!(unsafe { std::slice::from_raw_parts(ptr, len) }, &[9u8, 8][..]);
        unsafe { anima_live2d_bundle_destroy(bundle) };
    }

    #[test]
    fn set_options_bad_json_fails_and_preserves_existing() {
        let bundle = boxed_bundle();
        unsafe {
            let b = &mut *bundle;
            b.options.live2d_disable_focus = true;
            b.options.live2d_follow_speed = 0.25;
            b.options.live2d_shadow_enabled = false;
        }
        let bad = CString::new(r#"{"live2dFollowSpeed":"#).unwrap();
        let rc = unsafe { anima_live2d_bundle_set_options(bundle, bad.as_ptr()) };
        assert_eq!(rc, ERR);
        let b = unsafe { bundle_ref(bundle) }.unwrap();
        assert!(b.options.live2d_disable_focus);
        assert_eq!(b.options.live2d_follow_speed, 0.25);
        assert!(!b.options.live2d_shadow_enabled);
        // Null options_json resets to defaults, including follow speed.
        let rc = unsafe { anima_live2d_bundle_set_options(bundle, std::ptr::null()) };
        assert_eq!(rc, OK);
        let b = unsafe { bundle_ref(bundle) }.unwrap();
        assert!(!b.options.live2d_disable_focus);
        assert_eq!(b.options.live2d_follow_speed, 0.5);
        assert!(b.options.live2d_shadow_enabled);
        unsafe { anima_live2d_bundle_destroy(bundle) };
    }

    #[test]
    fn setters_on_live_bundle_normalize_inputs() {
        let bundle = boxed_bundle();
        unsafe {
            anima_live2d_bundle_set_lip_sync(bundle, -2.0);
            assert_eq!(bundle_ref(bundle).unwrap().evaluator.lip_sync_weight, 0.0);
            anima_live2d_bundle_set_lip_sync(bundle, f32::NAN);
            assert_eq!(bundle_ref(bundle).unwrap().evaluator.lip_sync_weight, 0.0);
            anima_live2d_bundle_set_lip_sync(bundle, 0.4);
            assert_eq!(bundle_ref(bundle).unwrap().evaluator.lip_sync_weight, 0.4);
            anima_live2d_bundle_set_ambient_phase(bundle, 2.0);
            assert_eq!(bundle_ref(bundle).unwrap().evaluator.ambient_phase, 1.0);
            anima_live2d_bundle_set_ambient_phase(bundle, f32::NAN);
            assert_eq!(bundle_ref(bundle).unwrap().evaluator.ambient_phase, 0.0);
            // Null tag is treated as empty (neutral): fading out, but the
            // clamped intensity is still recorded.
            anima_live2d_bundle_set_emotion(bundle, std::ptr::null(), 2.0);
            let ev = &bundle_ref(bundle).unwrap().evaluator;
            assert_eq!(ev.emotion_tag, "");
            assert_eq!(ev.emotion_intensity, 1.0);
            assert!(ev.expression_fading_out);
            // Tag is trimmed/lowercased; NaN intensity becomes 0.
            let tag = CString::new("  HAPPY ").unwrap();
            anima_live2d_bundle_set_emotion(bundle, tag.as_ptr(), f32::NAN);
            let ev = &bundle_ref(bundle).unwrap().evaluator;
            assert_eq!(ev.emotion_tag, "happy");
            assert_eq!(ev.emotion_intensity, 0.0);
            assert!(!ev.expression_fading_out);
            anima_live2d_bundle_destroy(bundle);
        }
    }

    #[test]
    fn eval_params_null_params_and_zero_count_are_noops() {
        let bundle = boxed_bundle();
        unsafe {
            // Null params (any count) and a valid slice with count 0 both
            // return before evaluation: evaluator time does not advance.
            anima_live2d_bundle_eval_params(bundle, 1.0, std::ptr::null_mut(), 3);
            anima_live2d_bundle_eval_params(bundle, 1.0, std::ptr::null_mut(), 0);
            let mut one = [AnimaLive2dParam {
                id: std::ptr::null(),
                min_value: 0.0,
                max_value: 1.0,
                default_value: 0.0,
                value: 9.0,
            }];
            anima_live2d_bundle_eval_params(bundle, 1.0, one.as_mut_ptr(), 0);
            assert_eq!(bundle_ref(bundle).unwrap().evaluator.time_seconds, 0.0);
            assert_eq!(one[0].value, 9.0);
            anima_live2d_bundle_destroy(bundle);
        }
    }

    #[test]
    fn eval_params_resets_to_default_and_clamps() {
        let bundle = boxed_bundle();
        let unknown = CString::new("NoSuchParam").unwrap();
        let also_unknown = CString::new("AnotherMissing").unwrap();
        let mut params = [
            AnimaLive2dParam {
                id: unknown.as_ptr(),
                min_value: 0.0,
                max_value: 1.0,
                default_value: 0.75,
                value: 123.0,
            },
            // Null id reads as "" (unknown): default clamped to max.
            AnimaLive2dParam {
                id: std::ptr::null(),
                min_value: 0.0,
                max_value: 1.0,
                default_value: 2.0,
                value: 0.0,
            },
            // Default below min clamps up to min.
            AnimaLive2dParam {
                id: also_unknown.as_ptr(),
                min_value: -1.0,
                max_value: 1.0,
                default_value: -2.0,
                value: 0.5,
            },
        ];
        unsafe {
            anima_live2d_bundle_eval_params(bundle, 0.016, params.as_mut_ptr(), params.len());
            assert_eq!(params[0].value, 0.75);
            assert_eq!(params[1].value, 1.0);
            assert_eq!(params[2].value, -1.0);
            anima_live2d_bundle_destroy(bundle);
        }
    }

    #[test]
    fn output_page_partial_outs_and_empty_page() {
        let bundle = boxed_bundle();
        // Only out_width non-null: returns OK, writes just the width,
        // and leaves every other out slot untouched.
        let sentinel_ptr = std::ptr::dangling::<u8>();
        let mut w = 77u32;
        let mut h = 88u32;
        let mut pixels: *const u8 = sentinel_ptr;
        let mut pixels_len = 99usize;
        let rc = unsafe {
            anima_live2d_bundle_output_page(bundle, &mut w, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
        };
        assert_eq!(rc, OK);
        assert_eq!((w, h, pixels_len), (512, 88, 99));
        assert_eq!(pixels, sentinel_ptr);
        // All outs null: still OK.
        let rc = unsafe {
            anima_live2d_bundle_output_page(
                bundle,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, OK);
        // Full outs on a never-rasterized bundle: 512x512, empty page
        // whose pointer is the (empty) vec's pointer.
        let rc = unsafe {
            anima_live2d_bundle_output_page(bundle, &mut w, &mut h, &mut pixels, &mut pixels_len)
        };
        assert_eq!(rc, OK);
        assert_eq!((w, h, pixels_len), (512, 512, 0));
        assert_eq!(
            pixels,
            unsafe { bundle_ref(bundle) }.unwrap().output_page.as_ptr()
        );
        unsafe { anima_live2d_bundle_destroy(bundle) };
    }

    #[test]
    fn rasterize_null_drawables_on_live_bundle_yields_blank_page() {
        let bundle = boxed_bundle();
        let rc = unsafe {
            anima_live2d_bundle_rasterize(
                bundle,
                512.0,
                512.0,
                0.0,
                0.0,
                1.0,
                std::ptr::null(),
                3,
            )
        };
        assert_eq!(rc, OK);
        let page = unsafe { bundle_ref(bundle) }.unwrap().output_page.clone();
        assert_eq!(page.len(), 512 * 512 * 4);
        assert!(page.iter().all(|&b| b == 0), "no drawables, blank page");
        // Count 0 with a valid (ignored) slice pointer also succeeds.
        let drawable = null_drawable();
        let rc = unsafe {
            anima_live2d_bundle_rasterize(
                bundle,
                512.0,
                512.0,
                0.0,
                0.0,
                1.0,
                &drawable,
                0,
            )
        };
        assert_eq!(rc, OK);
        assert_eq!(
            unsafe { bundle_ref(bundle) }.unwrap().output_page.len(),
            512 * 512 * 4
        );
        unsafe { anima_live2d_bundle_destroy(bundle) };
    }

    #[test]
    fn convert_drawable_copies_scalars_and_arrays() {
        let positions = [1.0f32, 2.0, 3.0, 4.0];
        let uvs = [0.1f32, 0.2, 0.3, 0.4];
        let indices = [0u16, 1, 1];
        let masks = [5i32, -2];
        let d = AnimaLive2dDrawable {
            texture_index: 7,
            render_order: -3,
            opacity: 0.6,
            constant_flags: 0b0101,
            dynamic_flags: 0,
            mask_count: 2,
            masks: masks.as_ptr(),
            vertex_count: 2,
            vertex_positions: positions.as_ptr(),
            vertex_uvs: uvs.as_ptr(),
            index_count: 3,
            indices: indices.as_ptr(),
        };
        let out = unsafe { convert_drawable(&d) };
        assert_eq!(out.texture_index, 7);
        assert_eq!(out.render_order, -3);
        assert_eq!(out.opacity, 0.6);
        assert_eq!(out.constant_flags, 0b0101);
        assert_eq!(out.dynamic_flags, 0);
        assert_eq!(out.positions, vec![1.0, 2.0, 3.0, 4.0]);
        assert_eq!(out.uvs, vec![0.1, 0.2, 0.3, 0.4]);
        assert_eq!(out.indices, vec![0u16, 1, 1]);
        assert_eq!(out.masks, vec![5, -2]);
    }

    #[test]
    fn convert_drawable_null_arrays_and_negative_counts_are_empty() {
        // Positive counts with null arrays: empty copies (rasterizer
        // skips the drawable), scalars still preserved verbatim.
        let mut d = null_drawable();
        d.vertex_count = 4;
        d.index_count = 6;
        d.mask_count = 2;
        let out = unsafe { convert_drawable(&d) };
        assert!(out.positions.is_empty());
        assert!(out.uvs.is_empty());
        assert!(out.indices.is_empty());
        assert!(out.masks.is_empty());
        assert_eq!(out.texture_index, 2);
        assert_eq!(out.render_order, 3);
        assert_eq!(out.opacity, 0.25);
        assert_eq!(out.constant_flags, 0b1011);
        assert_eq!(out.dynamic_flags, 1);
        // Negative counts clamp to zero even with null pointers.
        let mut d = null_drawable();
        d.vertex_count = -5;
        d.index_count = -1;
        d.mask_count = -9;
        let out = unsafe { convert_drawable(&d) };
        assert!(out.positions.is_empty() && out.uvs.is_empty());
        assert!(out.indices.is_empty() && out.masks.is_empty());
    }

    #[test]
    fn convert_drawable_zero_counts_ignore_nonnull_pointers() {
        // Valid arrays behind zero counts must not be read: every
        // converted vector stays empty.
        let positions = [9.0f32; 4];
        let uvs = [8.0f32; 4];
        let indices = [7u16; 3];
        let masks = [6i32; 2];
        let mut d = null_drawable();
        d.masks = masks.as_ptr();
        d.vertex_positions = positions.as_ptr();
        d.vertex_uvs = uvs.as_ptr();
        d.indices = indices.as_ptr();
        let out = unsafe { convert_drawable(&d) };
        assert!(out.positions.is_empty());
        assert!(out.uvs.is_empty());
        assert!(out.indices.is_empty());
        assert!(out.masks.is_empty());
        // Vertex count dominates: positions/uvs ignored at count 0
        // while a positive index/mask count is still copied.
        let mut d = null_drawable();
        d.vertex_positions = positions.as_ptr();
        d.vertex_uvs = uvs.as_ptr();
        d.indices = indices.as_ptr();
        d.masks = masks.as_ptr();
        d.index_count = 3;
        d.mask_count = 2;
        let out = unsafe { convert_drawable(&d) };
        assert!(out.positions.is_empty() && out.uvs.is_empty());
        assert_eq!(out.indices, vec![7u16, 7, 7]);
        assert_eq!(out.masks, vec![6, 6]);
    }
}
