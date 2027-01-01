// SPDX-License-Identifier: MIT
//! Edge-case integration tests for [`anima_render::live2d_native::model3`]
//! public exports only. Private internals (`AssetSource`, `normalize_rel`,
//! `parse_groups`, …) are exercised indirectly through the public loaders or
//! skipped — `src/` is never modified.

use std::fs;
use std::io::Write;
use std::path::Path;

use anima_render::live2d_native::model3::{
    load_live2d_model, load_model, parse_expression_json, DecodedTexture, Expression,
    ExpressionBlend, ExpressionParam, Live2dModel,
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

/// A minimal model document referencing the fixture files below.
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
                    { "File": "motions/idle.motion3.json", "FadeInTime": 0.5, "FadeOutTime": 0.5 }
                ],
                "Tap": [
                    { "File": "motions/tap.motion3.json" }
                ]
            }
        },
        "Groups": [
            { "Target": "Parameter", "Name": "LipSync", "Ids": ["ParamMouthOpenY"] },
            { "Target": "Parameter", "Name": "EyeBlink", "Ids": ["ParamEyeLOpen", "ParamEyeROpen"] }
        ]
    })
}

/// Expression fixture exercising all three blend modes.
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

/// Idle motion fixture: one linear ParamAngleX curve over 2 seconds.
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

/// Materialize the fixture bundle under `root`.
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
        "motions/tap.motion3.json",
        idle_motion().to_string().as_bytes(),
    );
    write_file(
        root,
        "model.model3.json",
        model_doc().to_string().as_bytes(),
    );
}

// 1 — loading a `.model3.json` file path yields the full bundle.
#[test]
fn load_model_from_model3_json_file_path() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let model = load_model(&dir.path().join("model.model3.json")).unwrap();
    assert_eq!(model.moc_bytes, b"MOC3FAKEBYTES");
    assert_eq!(model.textures.len(), 1);
    let tex = &model.textures[0];
    assert_eq!(tex.name, "textures/texture_00.png");
    assert_eq!((tex.width, tex.height), (2, 2));
    assert_eq!(tex.rgba.len(), 2 * 2 * 4);
    assert_eq!(model.lip_sync_params, ["ParamMouthOpenY"]);
    assert_eq!(model.eye_blink_params, ["ParamEyeLOpen", "ParamEyeROpen"]);
    let idle = model.idle_motion.expect("idle motion present");
    assert!(idle.is_loop);
    assert_eq!(idle.curves.len(), 1);
}

// 2 — loading a directory auto-discovers `model.model3.json`.
#[test]
fn load_model_from_directory_auto_finds_doc() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let model = load_model(dir.path()).unwrap();
    assert_eq!(model.moc_bytes, b"MOC3FAKEBYTES");
    assert!(model.expression_for_tag("HAPPY").is_some());
    assert!(model.expression_for_tag("happy").is_some());
    assert!(model.expression_for_tag("neutral").is_none());
    assert!(model.expression_for_tag("").is_none());
    assert!(model.expression_for_tag("   ").is_none());
    assert!(model.expression_for_tag("missing").is_none());
}

// 3 — `load_live2d_model` is an alias of `load_model`: same success and failure.
#[test]
fn load_live2d_model_aliases_load_model() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let path = dir.path().join("model.model3.json");
    let a = load_model(&path).unwrap();
    let b = load_live2d_model(&path).unwrap();
    assert_eq!(a.moc_bytes, b.moc_bytes);
    assert_eq!(a.textures.len(), b.textures.len());
    assert_eq!(b.moc_bytes, b"MOC3FAKEBYTES");
    assert_eq!(b.textures.len(), 1);
    let original = &b.textures[0];
    let texture_path = "textures/texture_00.png";
    let red = [
        255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
    ];
    assert_eq!(original.name, texture_path);
    assert_eq!((original.width, original.height), (2, 2));
    assert_eq!(original.rgba, red);

    write_file(
        dir.path(),
        texture_path,
        &png_bytes(1, 3, [12, 34, 56, 255]),
    );
    let reloaded = load_live2d_model(&path).unwrap();
    assert_eq!(reloaded.textures.len(), 1);
    let replacement = &reloaded.textures[0];
    assert_eq!(replacement.name, texture_path);
    assert_eq!((replacement.width, replacement.height), (1, 3));
    assert_eq!(
        replacement.rgba,
        [12, 34, 56, 255, 12, 34, 56, 255, 12, 34, 56, 255]
    );
    assert_eq!((original.width, original.height), (2, 2));
    assert_eq!(original.rgba, red);

    let gone = dir.path().join("nope.model3.json");
    assert!(load_model(&gone).is_err());
    assert!(load_live2d_model(&gone).is_err());
}

// 4 — a nonexistent path errors loudly naming the missing file.
#[test]
fn nonexistent_path_errors_loudly() {
    let path = std::env::temp_dir().join("nem178_absent_model_dir/nope.model3.json");
    assert!(!path.exists());
    let err = load_model(&path).unwrap_err().to_string();
    assert!(
        err.contains("does not exist"),
        "error should name the missing path, got: {err}"
    );
}

// 5 — a directory without any `.model3.json` errors loudly.
#[test]
fn directory_without_model3_json_errors() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "lonely.txt", b"not a model");
    let err = load_model(dir.path()).unwrap_err().to_string();
    assert!(
        err.contains(".model3.json"),
        "error should mention the missing doc, got: {err}"
    );
}

// 6 — `parse_expression_json`: all blend modes, fade defaults, missing fields.
#[test]
fn parse_expression_json_blend_modes_and_defaults() {
    let expr = parse_expression_json("Happy", happy_exp().to_string().as_bytes()).unwrap();
    assert_eq!(expr.name, "Happy");
    assert_eq!(expr.fade_in_time, 0.2);
    assert_eq!(expr.fade_out_time, 0.4);
    assert_eq!(expr.parameters.len(), 3);
    assert_eq!(
        expr.parameters[0],
        ExpressionParam {
            id: "ParamMouthOpenY".to_string(),
            value: 0.5,
            blend: ExpressionBlend::Add,
        }
    );
    assert_eq!(
        expr.parameters[1],
        ExpressionParam {
            id: "ParamAngleX".to_string(),
            value: 2.0,
            blend: ExpressionBlend::Multiply,
        }
    );
    assert_eq!(
        expr.parameters[2],
        ExpressionParam {
            id: "ParamEyeLOpen".to_string(),
            value: 0.25,
            blend: ExpressionBlend::Overwrite,
        }
    );

    // Missing FadeInTime/FadeOutTime and absent Blend fall back to defaults.
    let bytes = br#"{"Parameters":[{"Id":"ParamAngleX","Value":1.5}]}"#;
    let plain = parse_expression_json("Plain", bytes).unwrap();
    assert_eq!(plain.fade_in_time, 0.3);
    assert_eq!(plain.fade_out_time, 0.3);
    assert_eq!(plain.parameters[0].blend, ExpressionBlend::Add);
    assert_eq!(plain.parameters[0].value, 1.5);
}

// 7 — `parse_expression_json` rejects invalid, empty, and malformed bytes.
#[test]
fn parse_expression_json_rejects_invalid_bytes() {
    assert!(parse_expression_json("X", b"{ not json").is_err());
    assert!(parse_expression_json("X", b"").is_err());
    assert!(parse_expression_json("X", br#"{"Parameters":]"#).is_err());
    assert!(parse_expression_json("X", br#"not even close"#).is_err());
}

// 8 — `Live2dModel::expression_for_tag`: case-insensitive, trims, rejects neutral/empty.
#[test]
fn expression_for_tag_case_insensitive_rejects_neutral() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let model = load_model(dir.path()).unwrap();
    assert!(model.expression_for_tag("  HAPPY ").is_some());
    assert!(model.expression_for_tag("Happy").is_some());
    assert!(model.expression_for_tag("happy").is_some());
    assert!(model.expression_for_tag(" NEUTRAL ").is_none());
    assert!(model.expression_for_tag("Neutral").is_none());
    assert!(model.expression_for_tag("").is_none());
    assert!(model.expression_for_tag("   ").is_none());
    assert!(model.expression_for_tag("sad").is_none());
}

// 9 — zip loading drops traversal members and detects the `PK\x03\x04` magic
//     under a non-`.zip` name.
#[test]
fn zip_load_drops_traversal_members_and_magic_detection() {
    let dir = tempfile::tempdir().unwrap();
    write_bundle(dir.path());
    let zip_path = dir.path().join("bundle.zip");
    {
        let file = fs::File::create(&zip_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for rel in [
            "model.moc3",
            "textures/texture_00.png",
            "expressions/happy.exp3.json",
            "motions/idle.motion3.json",
            "motions/tap.motion3.json",
            "model.model3.json",
        ] {
            writer.start_file(rel, options).unwrap();
            writer
                .write_all(&fs::read(dir.path().join(rel)).unwrap())
                .unwrap();
        }
        // Traversal members must be dropped, never resolved.
        writer.start_file("../evil.txt", options).unwrap();
        writer.write_all(b"evil").unwrap();
        writer.finish().unwrap();
    }
    let model = load_model(&zip_path).unwrap();
    assert_eq!(model.moc_bytes, b"MOC3FAKEBYTES");
    assert_eq!(model.textures.len(), 1);
    assert!(model.idle_motion.is_some());
    assert!(!dir.path().join("../evil.txt").exists());

    // Magic-only detection: a zip under a non-`.zip` name still loads.
    let renamed = dir.path().join("data.bin");
    fs::copy(&zip_path, &renamed).unwrap();
    let model = load_model(&renamed).unwrap();
    assert_eq!(model.textures[0].rgba.len(), 16);
}

// 10 — directory traversal texture reference and missing moc are rejected loudly.
#[test]
fn directory_traversal_and_missing_moc_are_rejected() {
    // Traversal texture reference is rejected.
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "m.moc3", b"x");
    let doc = serde_json::json!({
        "FileReferences": { "Moc": "m.moc3", "Textures": ["../tex.png"] }
    });
    write_file(dir.path(), "t.model3.json", doc.to_string().as_bytes());
    assert!(load_model(dir.path()).is_err());

    // Missing moc file is a loud error.
    let dir2 = tempfile::tempdir().unwrap();
    write_bundle(dir2.path());
    fs::remove_file(dir2.path().join("model.moc3")).unwrap();
    assert!(load_model(dir2.path()).is_err());
}

// Public-type construction / equality sanity (pub exports are usable as types).
#[test]
fn decoded_texture_and_expression_are_constructible_and_eq() {
    let tex = DecodedTexture {
        name: "a.png".to_string(),
        width: 1,
        height: 1,
        rgba: vec![255, 0, 0, 255],
    };
    assert_eq!(tex.rgba.len(), 4);

    let expr = Expression {
        name: "Neutral".to_string(),
        fade_in_time: 0.3,
        fade_out_time: 0.3,
        parameters: vec![ExpressionParam {
            id: "ParamEyeLOpen".to_string(),
            value: 1.0,
            blend: ExpressionBlend::Add,
        }],
    };
    assert_eq!(expr.parameters.len(), 1);
    assert_eq!(expr.parameters[0].blend, ExpressionBlend::Add);

    let model = Live2dModel {
        moc_bytes: vec![1, 2, 3],
        textures: vec![tex],
        expressions: std::collections::HashMap::from([("happy".to_string(), expr.clone())]),
        idle_motion: None,
        lip_sync_params: vec!["ParamMouthOpenY".to_string()],
        eye_blink_params: vec!["ParamEyeLOpen".to_string()],
    };
    assert_eq!(model.moc_bytes, vec![1, 2, 3]);
    assert_eq!(model.textures.len(), 1);
    assert!(model.expression_for_tag("Neutral").is_none());
    assert!(model.expression_for_tag("happy").is_some());
    assert_eq!(model.lip_sync_params, ["ParamMouthOpenY"]);

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_file(root, "model.moc3", b"MOC3FAKEBYTES");
    write_file(root, "z.png", &png_bytes(1, 1, [255, 0, 0, 255]));
    write_file(root, "a.png", &png_bytes(1, 1, [0, 0, 255, 255]));
    write_file(
        root,
        "neutral.exp3.json",
        br#"{"Parameters":[{"Id":"ParamAngleX","Value":1.0,"Blend":"Add"}]}"#,
    );
    write_file(
        root,
        "happy.exp3.json",
        br#"{"Parameters":[{"Id":"ParamMouthForm","Value":0.75,"Blend":"Overwrite"}]}"#,
    );
    let doc = serde_json::json!({
        "Version": 3,
        "FileReferences": {
            "Moc": "model.moc3",
            "Textures": ["z.png", "a.png"],
            "Expressions": [
                { "Name": "Happy", "File": "happy.exp3.json" },
                { "Name": "Neutral", "File": "neutral.exp3.json" }
            ]
        }
    });
    write_file(root, "model.model3.json", doc.to_string().as_bytes());

    let loaded = load_model(root).unwrap();
    assert_eq!(loaded.textures.len(), 2);
    let red = &loaded.textures[0];
    assert_eq!(red.name, "z.png");
    assert_eq!((red.width, red.height), (1, 1));
    assert_eq!(red.rgba, [255, 0, 0, 255]);
    let blue = &loaded.textures[1];
    assert_eq!(blue.name, "a.png");
    assert_eq!((blue.width, blue.height), (1, 1));
    assert_eq!(blue.rgba, [0, 0, 255, 255]);

    let neutral = &loaded.expressions["neutral"];
    assert_eq!(neutral.parameters.len(), 1);
    assert_eq!(neutral.parameters[0].id, "ParamAngleX");
    assert_eq!(neutral.parameters[0].value, 1.0);
    assert_eq!(neutral.parameters[0].blend, ExpressionBlend::Add);
    assert!(loaded.expression_for_tag(" NEUTRAL ").is_none());
    let happy = loaded.expression_for_tag(" HaPpY ").unwrap();
    assert_eq!(happy.parameters.len(), 1);
    assert_eq!(happy.parameters[0].id, "ParamMouthForm");
    assert_eq!(happy.parameters[0].value, 0.75);
    assert_eq!(happy.parameters[0].blend, ExpressionBlend::Overwrite);
}
