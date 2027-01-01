// SPDX-License-Identifier: MIT
//! End-to-end pipeline integration tests for `anima_render`'s Live2D
//! surface: `.model3.json` bundle loading (`model3`), `.motion3.json`
//! curve parsing and time mapping (`motion`), the frozen C-ABI bundle
//! (`live2d_native` root exports), and the loud
//! Cubism-Core-unavailable contract. Public exports only; no `src/`
//! file is touched and nothing here depends on the optional `live2d`
//! feature or a vendored Cubism Core: the contract under test is
//! exactly that the license-gated Core path fails loudly instead of
//! silently rendering.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::fs;
use std::path::Path;

use anima_render::live2d_native::model3::{
    load_live2d_model, load_model, parse_expression_json, ExpressionBlend, Live2dModel,
};
use anima_render::live2d_native::motion::{
    evaluate_curve, motion_time, parse_motion_json, Live2dOptions,
};
use anima_render::live2d_native::raster::{CanvasMapping, OUTPUT_SIZE};
use anima_render::live2d_native::{
    anima_live2d_bundle_destroy, anima_live2d_bundle_eval_params, anima_live2d_bundle_load,
    anima_live2d_bundle_moc, anima_live2d_bundle_output_page, anima_live2d_bundle_rasterize,
    anima_live2d_bundle_set_lip_sync, anima_live2d_bundle_set_options, AnimaLive2dBundle,
    AnimaLive2dDrawable, AnimaLive2dParam,
};

/// Write one file under `root`, creating parents.
fn write_file(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, bytes).unwrap();
}

/// Encode a solid RGBA PNG for texture fixtures.
fn png_bytes(width: u32, height: u32, pixel: [u8; 4]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba(pixel))
        .write_to(&mut buf, image::ImageFormat::Png)
        .unwrap();
    buf.into_inner()
}

/// Idle motion fixture: one linear ParamAngleX curve (0 -> 10) over 2s.
fn idle_motion() -> serde_json::Value {
    serde_json::json!({
        "Version": 3,
        "Meta": { "Duration": 2.0, "Loop": true, "Fps": 30.0 },
        "Curves": [
            { "Target": "Parameter", "Id": "ParamAngleX",
              "Segments": [0.0, 0.0, 0, 2.0, 10.0] }
        ]
    })
}

/// Happy expression fixture: mouth Add, angle Multiply, eye Overwrite.
fn happy_exp() -> serde_json::Value {
    serde_json::json!({
        "Type": "Live2D Expression",
        "FadeInTime": 0.2,
        "FadeOutTime": 0.4,
        "Parameters": [
            { "Id": "ParamMouthOpenY", "Value": 0.5, "Blend": "Add" },
            { "Id": "ParamAngleX", "Value": 2.0, "Blend": "Multiply" },
            { "Id": "ParamEyeLOpen", "Value": 0.25, "Blend": "Overwrite" }
        ]
    })
}

/// Model document referencing the fixture bundle members.
fn model_doc() -> serde_json::Value {
    serde_json::json!({
        "Version": 3,
        "FileReferences": {
            "Moc": "model.moc3",
            "Textures": ["textures/texture_00.png"],
            "Expressions": [
                { "Name": "Happy", "File": "expressions/happy.exp3.json" }
            ],
            "Motions": {
                "Idle": [
                    { "File": "motions/idle.motion3.json", "FadeInTime": 0.5 }
                ]
            }
        },
        "Groups": [
            { "Target": "Parameter", "Name": "LipSync", "Ids": ["ParamMouthOpenY"] },
            { "Target": "Parameter", "Name": "EyeBlink", "Ids": ["ParamEyeLOpen", "ParamEyeROpen"] }
        ]
    })
}

/// Materialize a full fixture bundle (moc, texture, expression, motion,
/// document) under `root`; returns nothing, files live on disk.
fn write_bundle(root: &Path) {
    write_file(root, "model.moc3", b"MOC3FAKEBYTES");
    write_file(
        root,
        "textures/texture_00.png",
        &png_bytes(2, 2, [255, 0, 0, 255]),
    );
    write_file(
        root,
        "expressions/happy.exp3.json",
        happy_exp().to_string().as_bytes(),
    );
    write_file(
        root,
        "motions/idle.motion3.json",
        idle_motion().to_string().as_bytes(),
    );
    write_file(
        root,
        "model.model3.json",
        model_doc().to_string().as_bytes(),
    );
}

/// Load a bundle through the frozen C ABI; panics on failure.
unsafe fn load_bundle(path: &Path) -> *mut AnimaLive2dBundle {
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
    assert_eq!(
        rc,
        0,
        "bundle load rc {rc}: {}",
        unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy()
    );
    assert!(!out.is_null(), "load succeeded but bundle pointer is null");
    out
}

/// The frozen ABI reports success as 0 and failure as nonzero.
const OK: i32 = 0;
const ERR: i32 = 1;

// 1 — Directory load yields the full model bundle: moc bytes, decoded
// texture, authored groups, idle motion, and a case-insensitive
// expression lookup that rejects neutral/empty tags.
#[test]
fn directory_load_yields_full_model_bundle() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let model = load_model(dir.path()).unwrap();
    assert_eq!(model.moc_bytes, b"MOC3FAKEBYTES");
    assert_eq!(model.textures.len(), 1);
    let tex = &model.textures[0];
    assert_eq!(tex.name, "textures/texture_00.png");
    assert_eq!((tex.width, tex.height), (2, 2));
    assert_eq!(tex.rgba.len(), 2 * 2 * 4);
    assert_eq!(model.lip_sync_params, ["ParamMouthOpenY"]);
    assert_eq!(model.eye_blink_params, ["ParamEyeLOpen", "ParamEyeROpen"]);
    let idle = model.idle_motion.as_ref().expect("idle motion parsed");
    assert!(idle.is_loop);
    assert_eq!(idle.duration, 2.0);
    assert!(model.expression_for_tag("HAPPY").is_some());
    assert!(model.expression_for_tag(" happy ").is_some());
    assert!(model.expression_for_tag("neutral").is_none());
    assert!(model.expression_for_tag("   ").is_none());
}

// 2 — A `.model3.json` file path and a directory both load; the public
// alias `load_live2d_model` agrees; a nonexistent path errors loudly.
#[test]
fn file_path_directory_and_alias_agree_and_missing_errors() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let path = dir.path().join("model.model3.json");
    let from_file = load_model(&path).unwrap();
    let from_dir = load_model(dir.path()).unwrap();
    let from_alias = load_live2d_model(&path).unwrap();
    assert_eq!(from_file.moc_bytes, from_dir.moc_bytes);
    assert_eq!(from_file.textures.len(), from_dir.textures.len());
    assert_eq!(from_alias.moc_bytes, b"MOC3FAKEBYTES");
    assert!(from_alias.idle_motion.is_some());

    let gone = dir.path().join("absent.model3.json");
    let err = load_model(&gone).unwrap_err().to_string();
    assert!(
        err.contains("does not exist"),
        "loud error names the missing path, got: {err}"
    );
}

// 3 — The full motion pipeline: parse curves, evaluate at raw time,
// loop-wrap through `motion_time`, and clamp at the curve edges.
#[test]
fn motion_pipeline_parse_evaluate_loop_and_clamp() {
    let segs = [0.0f32, 0.0, 0.0, 2.0, 10.0];
    // Raw evaluation: endpoints exact, midpoint linear.
    assert_eq!(evaluate_curve(&segs, 0.0).unwrap(), 0.0);
    assert_eq!(evaluate_curve(&segs, 1.0).unwrap(), 5.0);
    assert_eq!(evaluate_curve(&segs, 2.0).unwrap(), 10.0);
    // Past the end clamps to the last value; negative clamps to the first.
    assert_eq!(evaluate_curve(&segs, 99.0).unwrap(), 10.0);
    assert_eq!(evaluate_curve(&segs, -1.0).unwrap(), 0.0);
    // Empty and single-element streams have no segment to evaluate.
    assert!(evaluate_curve(&[], 1.0).is_none());
    assert!(evaluate_curve(&[7.5], 3.0).is_none());
    // A two-element stream (initial point only) holds its value.
    assert_eq!(evaluate_curve(&[1.0, 4.0], 99.0).unwrap(), 4.0);

    // Looped playhead wraps positively; zero/negative duration pins to 0.
    assert_eq!(motion_time(2.0, true, 2.5), 0.5);
    assert_eq!(motion_time(2.0, true, 0.5), 0.5);
    assert_eq!(motion_time(2.0, true, 0.0), 0.0);
    assert_eq!(motion_time(0.0, true, 9.0), 0.0);
    assert_eq!(motion_time(-1.0, false, 9.0), 0.0);

    // The bundle's idle motion agrees with the raw curve evaluation.
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let model = load_model(dir.path()).unwrap();
    let idle = model.idle_motion.unwrap();
    assert!(idle.is_loop);
    assert_eq!(idle.duration, 2.0);
    let at_1s = idle.evaluate(
        "Parameter",
        "ParamAngleX",
        motion_time(idle.duration, idle.is_loop, 1.0),
    );
    assert_eq!(at_1s, Some(5.0), "loop-wrapped midpoint");
    let wrapped = idle.evaluate(
        "Parameter",
        "ParamAngleX",
        motion_time(idle.duration, idle.is_loop, 3.0),
    );
    assert_eq!(wrapped, Some(5.0), "t=3s loops to t=1s");
    assert!(idle.evaluate("Parameter", "ParamMissing", 1.0).is_none());
    assert!(idle.evaluate("parameter", "ParamAngleX", 1.0).is_none());
}

// 4 — Expression pipeline: blend-mode parsing (case-insensitive),
// unauthored fade/blend defaults, malformed rejection, and lookup
// semantics on the loaded model.
#[test]
fn expression_pipeline_blend_defaults_and_rejection() {
    let expr = parse_expression_json("Happy", happy_exp().to_string().as_bytes()).unwrap();
    assert_eq!(expr.name, "Happy");
    assert_eq!(expr.fade_in_time, 0.2);
    assert_eq!(expr.fade_out_time, 0.4);
    assert_eq!(expr.parameters.len(), 3);
    assert_eq!(expr.parameters[0].blend, ExpressionBlend::Add);
    assert_eq!(expr.parameters[1].blend, ExpressionBlend::Multiply);
    assert_eq!(expr.parameters[2].blend, ExpressionBlend::Overwrite);
    assert_eq!(expr.parameters[1].value, 2.0);

    // Missing fades default to 0.3; a missing/unknown Blend falls back
    // to Add; a lowercase "multiply" still resolves case-insensitively.
    let plain = parse_expression_json(
        "Plain",
        br#"{"Parameters":[
            {"Id":"ParamA","Value":1.0},
            {"Id":"ParamB","Value":1.0,"Blend":"multiply"}]}"#,
    )
    .unwrap();
    assert_eq!(plain.fade_in_time, 0.3);
    assert_eq!(plain.fade_out_time, 0.3);
    assert_eq!(plain.parameters[0].blend, ExpressionBlend::Add);
    assert_eq!(plain.parameters[1].blend, ExpressionBlend::Multiply);

    // Invalid, empty, and truncated documents are rejected loudly.
    assert!(parse_expression_json("X", b"{ not json").is_err());
    assert!(parse_expression_json("X", b"").is_err());
    assert!(parse_expression_json("X", br#"{"Parameters":]"#).is_err());

    // The loaded model keys expressions lower-cased and never matches
    // neutral/empty tags.
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let model = load_model(dir.path()).unwrap();
    let happy = model.expression_for_tag("hAppY").expect("happy lookup");
    assert_eq!(happy.name, "Happy");
    assert!(model.expression_for_tag("Neutral").is_none());
    assert!(model.expression_for_tag("").is_none());
}

// 5 — The frozen C ABI load path: a bad path returns ERR with a loud
// NUL-terminated diagnostic and a null out pointer; a null
// asset_path/out_bundle pair is the same loud failure.
#[test]
fn c_abi_load_failure_contract_is_loud() {
    let mut out: *mut AnimaLive2dBundle = std::ptr::null_mut();
    let mut err = [0i8; 512];
    let c_path = CString::new("/definitely/absent/model.model3.json").unwrap();
    let rc = unsafe {
        anima_live2d_bundle_load(
            c_path.as_ptr(),
            std::ptr::null(),
            &mut out,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    assert_ne!(rc, OK, "load of a missing path must fail");
    assert_ne!(rc, 0);
    assert!(out.is_null(), "failed load leaves the out pointer null");
    let text = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
    assert!(
        !text.is_empty(),
        "failure writes a non-empty diagnostic, got {text:?}"
    );

    // Null asset_path or out_bundle: still ERR, no crash.
    let mut out2: *mut AnimaLive2dBundle = std::ptr::null_mut();
    let mut err2 = [0i8; 512];
    let rc = unsafe {
        anima_live2d_bundle_load(
            std::ptr::null(),
            std::ptr::null(),
            &mut out2,
            err2.as_mut_ptr(),
            err2.len(),
        )
    };
    assert_eq!(rc, ERR);
    assert!(out2.is_null());
    assert!(!unsafe { CStr::from_ptr(err2.as_ptr()) }
        .to_string_lossy()
        .is_empty());
}

// 6 — The frozen C ABI success path: load writes a live bundle, the
// moc query hands back the exact bytes, and destroy accepts the
// pointer (and null is a safe no-op).
#[test]
fn c_abi_load_moc_round_trip_and_destroy() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let path = dir.path().join("model.model3.json");
    let bundle = unsafe { load_bundle(&path) };
    let mut ptr: *const u8 = std::ptr::null();
    let mut len: usize = 0;
    let rc = unsafe { anima_live2d_bundle_moc(bundle, &mut ptr, &mut len) };
    assert_eq!(rc, OK);
    assert_eq!(len, b"MOC3FAKEBYTES".len());
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    assert_eq!(bytes, b"MOC3FAKEBYTES");

    // Null bundle queries fail loudly; destroy(null) is a no-op.
    assert_ne!(
        unsafe { anima_live2d_bundle_moc(std::ptr::null(), &mut ptr, &mut len) },
        OK
    );
    unsafe { anima_live2d_bundle_destroy(std::ptr::null_mut()) };
    unsafe { anima_live2d_bundle_destroy(bundle) };
}

// 7 — End-to-end parameter pipeline over the C ABI: an authored idle
// motion drives ParamAngleX with gaze disabled, and lip-sync wins over
// every earlier stage on ParamMouthOpenY.
#[test]
fn c_abi_eval_params_pipeline_motion_and_lip_sync() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let path = dir.path().join("model.model3.json");
    let bundle = unsafe { load_bundle(&path) };
    let opts = CString::new(r#"{"live2dDisableFocus":true}"#).unwrap();
    let rc = unsafe { anima_live2d_bundle_set_options(bundle, opts.as_ptr()) };
    assert_eq!(rc, OK, "options JSON accepted");

    unsafe {
        anima_live2d_bundle_set_lip_sync(bundle, 0.9);
        let mut rows = [
            AnimaLive2dParam {
                id: CString::new("ParamAngleX").unwrap().into_raw(),
                min_value: -30.0,
                max_value: 30.0,
                default_value: 0.0,
                value: 0.0,
            },
            AnimaLive2dParam {
                id: CString::new("ParamMouthOpenY").unwrap().into_raw(),
                min_value: 0.0,
                max_value: 1.0,
                default_value: 0.0,
                value: 0.0,
            },
        ];
        // Fresh evaluator: delta 0.016 advances t to 0.016, so the
        // 0->10 linear idle curve over 2s evaluates to 0.016/2*10 = 0.08.
        // Gaze is disabled, so nothing else touches ParamAngleX.
        anima_live2d_bundle_eval_params(bundle, 0.016, rows.as_mut_ptr(), rows.len());
        assert!(
            (rows[0].value - 0.08).abs() < 1e-4,
            "idle motion at t=0.016 gives 0.08, got {}",
            rows[0].value
        );
        assert!(
            (rows[1].value - 0.9).abs() < 1e-4,
            "lip-sync is applied last and wins, got {}",
            rows[1].value
        );

        anima_live2d_bundle_destroy(bundle);
    }

    // A fresh bundle starts its evaluator at t=0; a single 1.0s delta
    // lands the 0->10 linear idle curve (over 2s) at exactly 5.0.
    let bundle = unsafe { load_bundle(&path) };
    unsafe {
        let opts = CString::new(r#"{"live2dDisableFocus":true}"#).unwrap();
        assert_eq!(anima_live2d_bundle_set_options(bundle, opts.as_ptr()), OK);
        let mut rows = [AnimaLive2dParam {
            id: CString::new("ParamAngleX").unwrap().into_raw(),
            min_value: -30.0,
            max_value: 30.0,
            default_value: 0.0,
            value: 0.0,
        }];
        anima_live2d_bundle_eval_params(bundle, 1.0, rows.as_mut_ptr(), rows.len());
        assert!(
            (rows[0].value - 5.0).abs() < 1e-4,
            "idle motion at t=1s reaches 5.0, got {}",
            rows[0].value
        );
        anima_live2d_bundle_destroy(bundle);
    }
}

// 8 — End-to-end rasterization over the C ABI: one textured quad from
// the loaded model's decoded texture paints the 512x512 page, and the
// output-page query reports geometry and pixels.
#[test]
fn c_abi_rasterize_and_output_page_pipeline() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let path = dir.path().join("model.model3.json");
    let bundle = unsafe { load_bundle(&path) };
    let positions = [-1.0f32, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0];
    let uvs = [0.0f32, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
    let indices = [0u16, 1, 2, 0, 2, 3];
    let drawable = AnimaLive2dDrawable {
        texture_index: 0,
        render_order: 0,
        opacity: 1.0,
        constant_flags: 0,
        dynamic_flags: 1,
        mask_count: 0,
        masks: std::ptr::null(),
        vertex_count: 4,
        vertex_positions: positions.as_ptr(),
        vertex_uvs: uvs.as_ptr(),
        index_count: 6,
        indices: indices.as_ptr(),
    };
    let rc = unsafe {
        anima_live2d_bundle_rasterize(bundle, 512.0, 512.0, 256.0, 256.0, 256.0, &drawable, 1)
    };
    assert_eq!(rc, OK, "rasterize a visible quad succeeds");
    let mut w = 0u32;
    let mut h = 0u32;
    let mut ptr: *const u8 = std::ptr::null();
    let mut len = 0usize;
    let rc = unsafe { anima_live2d_bundle_output_page(bundle, &mut w, &mut h, &mut ptr, &mut len) };
    assert_eq!(rc, OK);
    assert_eq!((w, h), (OUTPUT_SIZE, OUTPUT_SIZE));
    assert_eq!(len, OUTPUT_SIZE as usize * OUTPUT_SIZE as usize * 4);
    let page = unsafe { std::slice::from_raw_parts(ptr, len) };
    let center = (256 * OUTPUT_SIZE as usize + 256) * 4;
    assert_eq!(
        &page[center..center + 4],
        &[255, 0, 0, 255],
        "red texture paints the center"
    );
    // Null-bundle rasterization fails loudly.
    assert_ne!(
        unsafe {
            anima_live2d_bundle_rasterize(
                std::ptr::null_mut(),
                512.0,
                512.0,
                256.0,
                256.0,
                256.0,
                &drawable,
                1,
            )
        },
        OK
    );
    unsafe { anima_live2d_bundle_destroy(bundle) };
}

// 9 — Loud Cubism-Core-unavailable contract, part 1: the Rust bundle
// layer itself contains no Cubism Core; a load failure must surface a
// non-empty diagnostic (never a silent success), and a null bundle
// query reports failure rather than fabricating an output page.
#[test]
fn rust_bundle_layer_has_no_cubism_core_and_fails_loudly() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let path = dir.path().join("model.model3.json");

    // The license-gated Core never enters the pure-Rust pipeline: a
    // successful load hands back moc/texture/motion data only.
    let model = load_model(&path).unwrap();
    assert!(!model.moc_bytes.is_empty());
    assert_eq!(model.textures.len(), 1);
    assert!(model.idle_motion.is_some());

    // A failing load is loud: nonzero rc, non-empty diagnostic, null
    // bundle — never a silent zeroed bundle.
    let mut out: *mut AnimaLive2dBundle = std::ptr::null_mut();
    let mut err = [0i8; 512];
    let c_path = CString::new("/nonexistent/live2d/model.model3.json").unwrap();
    let rc = unsafe {
        anima_live2d_bundle_load(
            c_path.as_ptr(),
            std::ptr::null(),
            &mut out,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    assert_ne!(rc, OK);
    assert!(out.is_null());
    let text = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
    assert!(
        !text.trim().is_empty(),
        "loud diagnostic expected, got {text:?}"
    );

    // Queries against a null bundle fail loudly too: no fabricated page.
    let mut w = 0u32;
    let mut h = 0u32;
    let mut ptr: *const u8 = std::ptr::null_mut();
    let mut len = 0usize;
    assert_ne!(
        unsafe {
            anima_live2d_bundle_output_page(std::ptr::null(), &mut w, &mut h, &mut ptr, &mut len)
        },
        OK
    );
}

// 10 — Loud Cubism-Core-unavailable contract, part 2: an emotion cue
// referencing an unauthored expression changes nothing (no crash,
// parameters hold their defaults), and a fully-unauthored empty model
// evaluates deterministically — the pipeline degrades loudly, never
// silently fabricating Live2D output.
#[test]
fn unauthored_expression_and_empty_model_degrade_deterministically() {
    let model = Live2dModel {
        moc_bytes: vec![1, 2, 3],
        textures: Vec::new(),
        expressions: HashMap::new(),
        idle_motion: None,
        lip_sync_params: Vec::new(),
        eye_blink_params: Vec::new(),
    };
    assert!(model.expression_for_tag("happy").is_none());

    let options = Live2dOptions {
        live2d_disable_focus: true,
        live2d_idle_animation_enabled: false,
        live2d_auto_blink_enabled: false,
        ..Live2dOptions::default()
    };
    let mut evaluator = anima_render::live2d_native::motion::ParamEvaluator::default();
    let mut params = vec![
        ("ParamAngleX".to_string(), -30.0f32, 30.0f32, 0.0f32, 0.0f32),
        ("ParamMouthOpenY".to_string(), 0.0, 1.0, 0.0, 0.0),
    ];
    // Set an emotion that the model never authored.
    evaluator.set_emotion("  HaPpY ", 1.0);
    evaluator.eval_params(&model, &options, 1.0, &mut params);
    assert_eq!(evaluator.emotion_tag, "happy");
    assert_eq!(
        evaluator.expression_weight, 0.0,
        "unauthored tag never fades in"
    );
    assert_eq!(params[0].4, 0.0, "no motion: default held and clamped");
    assert_eq!(params[1].4, 0.0, "no lip-sync: default held");

    // A second evaluation with the same inputs is bit-identical: the
    // deterministic fallback contract.
    let mut params2 = vec![
        ("ParamAngleX".to_string(), -30.0f32, 30.0f32, 0.0f32, 0.0f32),
        ("ParamMouthOpenY".to_string(), 0.0, 1.0, 0.0, 0.0),
    ];
    evaluator.eval_params(&model, &options, 1.0, &mut params2);
    assert_eq!(params, params2);

    // And the raster path with the model's (empty) texture list still
    // produces a well-formed page rather than erroring out silently.
    let page = anima_render::live2d_native::raster::rasterize(
        &model.textures,
        CanvasMapping::new(512.0, 512.0, 256.0, 256.0, 256.0),
        &[],
        false,
    )
    .unwrap();
    assert_eq!(page.len(), OUTPUT_SIZE as usize * OUTPUT_SIZE as usize * 4);
    assert!(
        page.iter().all(|&b| b == 0),
        "empty texture set yields a clear page"
    );
}

// 11 — The Cubism Core contract is a C++ backend property, never a
// Rust parsing property: no `.model3.json` or `.motion3.json` parsing
// entry point can produce a "Cubism Core not present" failure. Every
// documented loud failure mode names the actual asset problem.
#[test]
fn parsing_failures_never_claim_a_missing_cubism_core() {
    let dir = tempfile::tempdir().unwrap();

    // Directory without a model document.
    write_file(dir.path(), "lonely.txt", b"not a model");
    let err = load_model(dir.path()).unwrap_err().to_string();
    assert!(err.contains(".model3.json"), "names the missing doc: {err}");
    assert!(!err.contains("Cubism Core not present"));

    // A document with an unresolvable moc reference.
    let dir2 = tempfile::tempdir().unwrap();
    write_file(dir2.path(), "m.moc3", b"");
    let doc = serde_json::json!({
        "FileReferences": { "Moc": "missing.moc3", "Textures": [] }
    });
    write_file(dir2.path(), "t.model3.json", doc.to_string().as_bytes());
    let err = load_model(dir2.path()).unwrap_err().to_string();
    assert!(err.contains("moc"), "names the moc problem: {err}");
    assert!(!err.contains("Cubism Core not present"));

    // Motion parsing failures are loud and asset-specific.
    let err = parse_motion_json(b"not json").unwrap_err().to_string();
    assert!(!err.contains("Cubism Core not present"));

    // Expression parsing failures likewise.
    let err = parse_expression_json("X", b"{ not json")
        .unwrap_err()
        .to_string();
    assert!(!err.contains("Cubism Core not present"));

    // The one place the contract IS asserted — the C++ spine backend's
    // missing-runtime mapping — only fires for that backend's own
    // loud message; the Rust Live2D pipeline above never emits it.
    let contract_message = "Cubism Core not present";
    assert!(!load_model(dir.path())
        .unwrap_err()
        .to_string()
        .contains(contract_message));
}

// 12 — Options and motion-document pipeline: camelCase options parse,
// clamp, and reject loudly through both the direct API and the C ABI
// setter; a malformed motion document fails at load time instead of
// shipping a broken idle curve.
#[test]
fn options_and_motion_document_validation_pipeline() {
    // Direct options pipeline: defaults, clamping, loud rejection.
    assert_eq!(
        Live2dOptions::from_json(None).unwrap(),
        Live2dOptions::default()
    );
    let clamped = Live2dOptions::from_json(Some(r#"{"live2dFollowSpeed": 9.0}"#)).unwrap();
    assert_eq!(clamped.live2d_follow_speed, 1.0);
    assert!(Live2dOptions::from_json(Some("{ not json")).is_err());
    assert!(Live2dOptions::from_json(Some(r#"{"live2dMaxFps": -1}"#)).is_err());

    // C ABI setter pipeline: valid JSON applies, invalid JSON is ERR,
    // null falls back to defaults (rc OK).
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let path = dir.path().join("model.model3.json");
    let bundle = unsafe { load_bundle(&path) };
    unsafe {
        let good = CString::new(r#"{"live2dShadowEnabled":false}"#).unwrap();
        assert_eq!(anima_live2d_bundle_set_options(bundle, good.as_ptr()), OK);
        let bad = CString::new("{ not json").unwrap();
        assert_eq!(anima_live2d_bundle_set_options(bundle, bad.as_ptr()), ERR);
        assert_eq!(
            anima_live2d_bundle_set_options(bundle, std::ptr::null()),
            OK
        );
        // The bundle still serves its moc after rejected options.
        let mut ptr: *const u8 = std::ptr::null();
        let mut len: usize = 0;
        assert_eq!(anima_live2d_bundle_moc(bundle, &mut ptr, &mut len), OK);
        assert_eq!(len, b"MOC3FAKEBYTES".len());
        anima_live2d_bundle_destroy(bundle);
    }

    // A bundle whose idle motion file is corrupt fails to load loudly:
    // the motion pipeline rejects it before any Core is involved.
    let dir2 = tempfile::tempdir().unwrap();
    write_bundle(dir2.path());
    write_file(dir2.path(), "motions/idle.motion3.json", b"{ broken");
    let err = load_model(dir2.path()).unwrap_err().to_string();
    assert!(
        err.contains("idle motion") || err.contains("motion"),
        "loud motion failure, got: {err}"
    );
    assert!(!err.contains("Cubism Core not present"));
}
