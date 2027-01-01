// SPDX-License-Identifier: MIT
//! Cubism 3/4/5 `.model3.json` bundle loading.
//!
//! A bundle may be loaded from a `.model3.json` file, from a directory
//! containing one, or from a `live2d-zip` archive (detected by the
//! `PK\x03\x04` magic or a `.zip` extension) holding the model document
//! plus its relative `.moc3`, textures, expressions and motions. Zip
//! member names are normalized lexically and any member that would
//! escape the archive root (`..` past the root) is dropped, so a
//! hostile archive cannot traverse out of its in-memory file table.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};

use super::motion::{parse_motion_json, Motion};

/// One decoded texture page, RGBA8 row-major from the top-left.
#[derive(Debug, Clone)]
pub struct DecodedTexture {
    /// Model-relative texture path as written in `FileReferences.Textures`.
    pub name: String,
    /// Texture width in pixels.
    pub width: u32,
    /// Texture height in pixels.
    pub height: u32,
    /// Decoded RGBA8 pixels (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

/// Blend mode of one expression parameter, from `.exp3.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpressionBlend {
    /// Add `value * weight` to the parameter.
    Add,
    /// Multiply the parameter toward `value` by `weight`.
    Multiply,
    /// Overwrite the parameter toward `value` by `weight`.
    Overwrite,
}

/// One parameter override inside an `.exp3.json` expression.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpressionParam {
    /// Cubism parameter id, e.g. `ParamMouthOpenY`.
    pub id: String,
    /// Authored expression value for this parameter.
    pub value: f32,
    /// How the value blends into the evaluated parameter.
    pub blend: ExpressionBlend,
}

/// One parsed `.exp3.json` expression.
#[derive(Debug, Clone, PartialEq)]
pub struct Expression {
    /// Expression name as authored (`Name` in the model document).
    pub name: String,
    /// Fade-in duration in seconds (default `0.3` when unauthored).
    pub fade_in_time: f32,
    /// Fade-out duration in seconds (default `0.3` when unauthored).
    pub fade_out_time: f32,
    /// Parameter overrides this expression drives.
    pub parameters: Vec<ExpressionParam>,
}

/// One loaded Live2D model: moc bytes, decoded textures, expressions,
/// the idle motion, and the LipSync / EyeBlink parameter groups.
#[derive(Debug, Clone)]
pub struct Live2dModel {
    /// Raw `.moc3` bytes the C++ Cubism Core evaluator consumes.
    pub moc_bytes: Vec<u8>,
    /// Decoded texture pages in `FileReferences.Textures` order.
    pub textures: Vec<DecodedTexture>,
    /// Expressions keyed by lower-cased name for case-insensitive lookup.
    pub expressions: HashMap<String, Expression>,
    /// Idle motion parsed from the `Idle` group (first group fallback).
    pub idle_motion: Option<Motion>,
    /// Parameter ids in the `LipSync` group (fallback `ParamMouthOpenY`).
    pub lip_sync_params: Vec<String>,
    /// Parameter ids in the `EyeBlink` group (fallback eye-open pair).
    pub eye_blink_params: Vec<String>,
}

impl Live2dModel {
    /// Look up an expression by tag, case-insensitively.
    ///
    /// Empty and `neutral` tags never match: they mean "no expression".
    pub fn expression_for_tag(&self, tag: &str) -> Option<&Expression> {
        let key = tag.trim().to_lowercase();
        if key.is_empty() || key == "neutral" {
            return None;
        }
        self.expressions.get(&key)
    }
}

/// In-memory asset backend behind one load: a directory on disk or the
/// file table extracted from a zip archive.
enum AssetSource {
    /// Files read lazily from `base`.
    Dir {
        /// Directory the model-relative paths resolve against.
        base: PathBuf,
    },
    /// Zip members held in memory under normalized relative names.
    Zip {
        /// Archive-local directory of the model document (may be empty).
        prefix: String,
        /// Normalized member name → bytes.
        files: HashMap<String, Vec<u8>>,
    },
}

impl AssetSource {
    /// Read one model-relative asset, rejecting traversal outside the root.
    fn read_relative(&self, rel: &str) -> Result<Vec<u8>> {
        let normalized =
            normalize_rel(rel).with_context(|| format!("unsafe asset path: {rel:?}"))?;
        match self {
            AssetSource::Dir { base } => {
                let path = base.join(&normalized);
                fs::read(&path).with_context(|| format!("read asset {}", path.display()))
            }
            AssetSource::Zip { prefix, files } => {
                let key = if prefix.is_empty() {
                    normalized.clone()
                } else {
                    format!("{prefix}/{normalized}")
                };
                if let Some(bytes) = files.get(&key) {
                    return Ok(bytes.clone());
                }
                if let Some(bytes) = files.get(&normalized) {
                    return Ok(bytes.clone());
                }
                let suffix = format!("/{normalized}");
                match files
                    .iter()
                    .find(|(name, _)| name.ends_with(&suffix))
                    .map(|(_, bytes)| bytes.clone())
                {
                    Some(bytes) => Ok(bytes),
                    None => Err(anyhow!("asset not found in zip: {rel}")),
                }
            }
        }
    }
}

/// Load a Live2D model from a `.model3.json` file, a directory holding
/// one, or a `.zip` archive holding one.
pub fn load_model(asset_path: &Path) -> Result<Live2dModel> {
    if !asset_path.exists() {
        return Err(anyhow!(
            "asset path does not exist: {}",
            asset_path.display()
        ));
    }

    if asset_path.is_dir() {
        let model_path = find_model3_json(asset_path, 0)
            .with_context(|| format!("no .model3.json under {}", asset_path.display()))?;
        let bytes =
            fs::read(&model_path).with_context(|| format!("read {}", model_path.display()))?;
        let base = model_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        return load_from_document(&bytes, AssetSource::Dir { base });
    }

    // Zip detection: `.zip` extension or the `PK\x03\x04` local-file magic.
    let is_zip_ext = asset_path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    let head = {
        let mut f =
            fs::File::open(asset_path).with_context(|| format!("open {}", asset_path.display()))?;
        let mut buf = [0u8; 4];
        let n = f.read(&mut buf).unwrap_or(0);
        buf[..n].to_vec()
    };
    if is_zip_ext || head == [0x50, 0x4B, 0x03, 0x04] {
        return load_from_zip(asset_path);
    }

    // A single `.model3.json` (any `.json`) file path.
    let bytes = fs::read(asset_path).with_context(|| format!("read {}", asset_path.display()))?;
    let base = asset_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    load_from_document(&bytes, AssetSource::Dir { base })
}

/// Alias of [`load_model`]: load a Cubism model bundle from `asset_path`.
pub fn load_live2d_model(asset_path: &Path) -> Result<Live2dModel> {
    load_model(asset_path)
}

/// Load every member of a zip archive into memory (dropping traversal
/// members), locate its `.model3.json`, and parse the bundle.
fn load_from_zip(asset_path: &Path) -> Result<Live2dModel> {
    let bytes = fs::read(asset_path).with_context(|| format!("read {}", asset_path.display()))?;
    let reader = std::io::Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(reader).context("not a readable zip archive")?;

    let mut files: HashMap<String, Vec<u8>> = HashMap::new();
    for index in 0..archive.len() {
        let mut member = archive.by_index(index).context("read zip member")?;
        if member.is_dir() {
            continue;
        }
        let raw_name: String = match member.name() {
            Ok(name) => (*name).to_owned(),
            Err(_) => continue,
        };
        // Path-traversal protection: members that escape the archive
        // root are dropped, never resolved against the filesystem.
        let Some(normalized) = normalize_rel(&raw_name) else {
            continue;
        };
        let mut buf = Vec::with_capacity(member.size() as usize);
        let name_for_err = raw_name.clone();
        member
            .read_to_end(&mut buf)
            .with_context(|| format!("extract zip member {name_for_err}"))?;
        files.insert(normalized, buf);
    }

    let model_entry = files
        .keys()
        .filter(|name| {
            let base = name.rsplit('/').next().unwrap_or(name.as_str());
            base.to_lowercase().ends_with(".model3.json")
        })
        .min_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)))
        .cloned()
        .ok_or_else(|| anyhow!("no .model3.json inside zip {}", asset_path.display()))?;
    let doc_bytes = files
        .get(&model_entry)
        .cloned()
        .ok_or_else(|| anyhow!("model document vanished from zip"))?;
    let prefix = match model_entry.rfind('/') {
        Some(pos) => model_entry[..pos].to_string(),
        None => String::new(),
    };
    load_from_document(&doc_bytes, AssetSource::Zip { prefix, files })
}

/// Parse one `.model3.json` document and resolve every referenced asset
/// through `source`.
fn load_from_document(doc_bytes: &[u8], source: AssetSource) -> Result<Live2dModel> {
    let doc: serde_json::Value = serde_json::from_slice(doc_bytes).context("parse .model3.json")?;
    let refs = doc
        .get("FileReferences")
        .ok_or_else(|| anyhow!("model document has no FileReferences"))?;

    let moc_rel = refs
        .get("Moc")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("FileReferences.Moc is missing"))?;
    let moc_bytes = source
        .read_relative(moc_rel)
        .with_context(|| format!("load moc {moc_rel}"))?;
    if moc_bytes.is_empty() {
        return Err(anyhow!("moc file is empty: {moc_rel}"));
    }

    let mut textures = Vec::new();
    if let Some(list) = refs.get("Textures").and_then(|v| v.as_array()) {
        for entry in list {
            let Some(rel) = entry.as_str() else {
                continue;
            };
            let bytes = source
                .read_relative(rel)
                .with_context(|| format!("load texture {rel}"))?;
            let image = image::load_from_memory(&bytes)
                .with_context(|| format!("decode texture {rel}"))?
                .to_rgba8();
            let (width, height) = (image.width(), image.height());
            textures.push(DecodedTexture {
                name: rel.to_string(),
                width,
                height,
                rgba: image.into_raw(),
            });
        }
    }

    let mut expressions: HashMap<String, Expression> = HashMap::new();
    if let Some(list) = refs.get("Expressions").and_then(|v| v.as_array()) {
        for entry in list {
            let name = entry.get("Name").and_then(|v| v.as_str()).unwrap_or("");
            let Some(rel) = entry.get("File").and_then(|v| v.as_str()) else {
                continue;
            };
            let bytes = source
                .read_relative(rel)
                .with_context(|| format!("load expression {rel}"))?;
            let expression = parse_expression_json(name, &bytes)
                .with_context(|| format!("parse expression {rel}"))?;
            expressions.insert(name.trim().to_lowercase(), expression);
        }
    }

    let idle_motion = parse_idle_motion(refs, &source)?;

    let (lip_sync_params, eye_blink_params) = parse_groups(&doc);

    Ok(Live2dModel {
        moc_bytes,
        textures,
        expressions,
        idle_motion,
        lip_sync_params,
        eye_blink_params,
    })
}

/// Pick the `Idle` motion group (case-insensitive) or fall back to the
/// first group, and parse its first motion file.
fn parse_idle_motion(refs: &serde_json::Value, source: &AssetSource) -> Result<Option<Motion>> {
    let Some(motions) = refs.get("Motions") else {
        return Ok(None);
    };
    let Some(groups) = motions.as_object() else {
        return Ok(None);
    };
    if groups.is_empty() {
        return Ok(None);
    }
    let idle_key = groups
        .keys()
        .find(|key| key.eq_ignore_ascii_case("idle"))
        .or_else(|| groups.keys().next());
    let Some(key) = idle_key else {
        return Ok(None);
    };
    let Some(entries) = groups.get(key).and_then(|v| v.as_array()) else {
        return Ok(None);
    };
    let Some(first) = entries.first() else {
        return Ok(None);
    };
    let rel_owned;
    let rel = match first {
        serde_json::Value::String(s) => {
            rel_owned = s.clone();
            &rel_owned
        }
        other => match other.get("File").and_then(|v| v.as_str()) {
            Some(file) => file,
            None => return Ok(None),
        },
    };
    let bytes = source
        .read_relative(rel)
        .with_context(|| format!("load idle motion {rel}"))?;
    let motion = parse_motion_json(&bytes).with_context(|| format!("parse motion {rel}"))?;
    Ok(Some(motion))
}

/// Extract the `LipSync` and `EyeBlink` parameter groups with their
/// Cubism fallbacks when a group is unauthored.
fn parse_groups(doc: &serde_json::Value) -> (Vec<String>, Vec<String>) {
    let mut lip_sync: Option<Vec<String>> = None;
    let mut eye_blink: Option<Vec<String>> = None;
    if let Some(groups) = doc.get("Groups").and_then(|v| v.as_array()) {
        for group in groups {
            let name = group.get("Name").and_then(|v| v.as_str()).unwrap_or("");
            let ids: Vec<String> = group
                .get("Ids")
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .filter(|id| !id.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                continue;
            }
            if name.eq_ignore_ascii_case("LipSync") {
                lip_sync = Some(ids);
            } else if name.eq_ignore_ascii_case("EyeBlink") {
                eye_blink = Some(ids);
            }
        }
    }
    (
        lip_sync.unwrap_or_else(|| vec!["ParamMouthOpenY".to_string()]),
        eye_blink.unwrap_or_else(|| vec!["ParamEyeLOpen".to_string(), "ParamEyeROpen".to_string()]),
    )
}

/// Parse one `.exp3.json` document under the authored expression `name`.
pub fn parse_expression_json(name: &str, bytes: &[u8]) -> Result<Expression> {
    let doc: serde_json::Value = serde_json::from_slice(bytes).context("parse .exp3.json")?;
    let fade_in_time = number_or(&doc, "FadeInTime", 0.3);
    let fade_out_time = number_or(&doc, "FadeOutTime", 0.3);
    let mut parameters = Vec::new();
    if let Some(list) = doc.get("Parameters").and_then(|v| v.as_array()) {
        for entry in list {
            let Some(id) = entry.get("Id").and_then(|v| v.as_str()) else {
                continue;
            };
            let value = entry.get("Value").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            let blend_raw = entry.get("Blend").and_then(|v| v.as_str()).unwrap_or("Add");
            let blend = if blend_raw.eq_ignore_ascii_case("Multiply") {
                ExpressionBlend::Multiply
            } else if blend_raw.eq_ignore_ascii_case("Overwrite") {
                ExpressionBlend::Overwrite
            } else {
                ExpressionBlend::Add
            };
            parameters.push(ExpressionParam {
                id: id.to_string(),
                value,
                blend,
            });
        }
    }
    Ok(Expression {
        name: name.to_string(),
        fade_in_time,
        fade_out_time,
        parameters,
    })
}

/// Read an optional f64 JSON number field, falling back to `fallback`.
fn number_or(doc: &serde_json::Value, key: &str, fallback: f32) -> f32 {
    doc.get(key)
        .and_then(|v| v.as_f64())
        .map(|v| v as f32)
        .unwrap_or(fallback)
}

/// Normalize a relative asset path lexically: backslashes become
/// slashes, `.` and empty components drop, `..` pops one component.
/// Returns `None` when a `..` would escape the root.
fn normalize_rel(rel: &str) -> Option<String> {
    let unified = rel.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in unified.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

/// Find the first `*.model3.json` under `dir` (direct children first,
/// then subdirectories, depth-bounded), sorted for determinism.
fn find_model3_json(dir: &Path, depth: usize) -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in &entries {
        if path.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_lowercase().ends_with(".model3.json"))
        {
            return Some(path.clone());
        }
    }
    if depth < 4 {
        for path in &entries {
            if path.is_dir() {
                if let Some(found) = find_model3_json(path, depth + 1) {
                    return Some(found);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Write one file under `root`, creating parents.
    fn write_file(root: &Path, rel: &str, bytes: &[u8]) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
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

    #[test]
    fn loads_model3_json_file_path() {
        let dir = tempfile::tempdir().unwrap();
        write_bundle(dir.path());
        let model = load_model(&dir.path().join("model.model3.json")).unwrap();
        assert_eq!(model.moc_bytes, b"MOC3FAKEBYTES");
        assert_eq!(model.textures.len(), 1);
        assert_eq!((model.textures[0].width, model.textures[0].height), (2, 2));
        assert_eq!(model.textures[0].rgba.len(), 2 * 2 * 4);
        assert_eq!(model.lip_sync_params, ["ParamMouthOpenY"]);
        assert_eq!(model.eye_blink_params, ["ParamEyeLOpen", "ParamEyeROpen"]);
        let idle = model.idle_motion.expect("idle motion");
        assert!(idle.is_loop);
        assert_eq!(idle.curves.len(), 1);
    }

    #[test]
    fn loads_model3_from_directory() {
        let dir = tempfile::tempdir().unwrap();
        write_bundle(dir.path());
        let model = load_model(dir.path()).unwrap();
        assert_eq!(model.moc_bytes, b"MOC3FAKEBYTES");
        assert!(model.expression_for_tag("HAPPY").is_some());
        assert!(model.expression_for_tag("happy").is_some());
        assert!(model.expression_for_tag("neutral").is_none());
        assert!(model.expression_for_tag("").is_none());
        assert!(model.expression_for_tag("missing").is_none());
    }

    #[test]
    fn parses_exp3_all_blend_modes() {
        let expr = parse_expression_json("Happy", happy_exp().to_string().as_bytes()).unwrap();
        assert_eq!(expr.name, "Happy");
        assert_eq!(expr.fade_in_time, 0.2);
        assert_eq!(expr.fade_out_time, 0.4);
        assert_eq!(expr.parameters.len(), 3);
        assert_eq!(expr.parameters[0].blend, ExpressionBlend::Add);
        assert_eq!(expr.parameters[0].value, 0.5);
        assert_eq!(expr.parameters[1].blend, ExpressionBlend::Multiply);
        assert_eq!(expr.parameters[1].value, 2.0);
        assert_eq!(expr.parameters[2].blend, ExpressionBlend::Overwrite);
        assert_eq!(expr.parameters[2].value, 0.25);
    }

    #[test]
    fn exp3_defaults_fade_times_and_add_blend() {
        let bytes = br#"{"Parameters":[{"Id":"ParamAngleX","Value":1.5}]}"#;
        let expr = parse_expression_json("Plain", bytes).unwrap();
        assert_eq!(expr.fade_in_time, 0.3);
        assert_eq!(expr.fade_out_time, 0.3);
        assert_eq!(expr.parameters[0].blend, ExpressionBlend::Add);
    }

    #[test]
    fn loads_live2d_zip_and_ignores_traversal_members() {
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
            // Traversal members must be dropped, never extracted.
            writer.start_file("../evil.txt", options).unwrap();
            writer.write_all(b"evil").unwrap();
            writer.start_file("/abs.txt", options).unwrap();
            writer.write_all(b"abs").unwrap();
            writer.finish().unwrap();
        }
        let model = load_model(&zip_path).unwrap();
        assert_eq!(model.moc_bytes, b"MOC3FAKEBYTES");
        assert_eq!(model.textures.len(), 1);
        assert!(model.idle_motion.is_some());
        assert!(!dir.path().join("../evil.txt").exists());
        // Magic-only detection: a zip under a non-.zip name still loads.
        let renamed = dir.path().join("data.bin");
        fs::copy(&zip_path, &renamed).unwrap();
        let model = load_model(&renamed).unwrap();
        assert_eq!(model.textures[0].rgba.len(), 16);
    }

    #[test]
    fn zip_traversal_reference_is_rejected() {
        let evil = serde_json::json!({
            "FileReferences": {
                "Moc": "../outside.moc3",
                "Textures": []
            }
        });
        let doc = evil.to_string();
        let moc = b"MOC3\x00\x01\xff";
        let unsafe_path = r#"unsafe asset path: "../outside.moc3""#;
        // Keep each lookup route independently reachable by the safe name.
        for (prefix, member) in [
            ("", "outside.moc3"),
            ("model", "model/outside.moc3"),
            ("model", "outside.moc3"),
            ("model", "assets/outside.moc3"),
        ] {
            let document = if prefix.is_empty() {
                "evil.model3.json"
            } else {
                "model/evil.model3.json"
            };
            let source = AssetSource::Zip {
                prefix: prefix.to_string(),
                files: HashMap::from([
                    (document.to_string(), doc.as_bytes().to_vec()),
                    (member.to_string(), moc.to_vec()),
                ]),
            };
            assert_eq!(source.read_relative("outside.moc3").unwrap(), moc);
            let err = source.read_relative("../outside.moc3").unwrap_err();
            assert_eq!(err.to_string(), unsafe_path, "member: {member}");

            let bytes = source.read_relative("evil.model3.json").unwrap();
            let err = load_from_document(&bytes, source).unwrap_err();
            assert_eq!(err.to_string(), "load moc ../outside.moc3");
            assert_eq!(
                err.root_cause().to_string(),
                unsafe_path,
                "member: {member}"
            );
        }
    }

    #[test]
    fn missing_moc_is_a_loud_error() {
        let dir = tempfile::tempdir().unwrap();
        write_bundle(dir.path());
        fs::remove_file(dir.path().join("model.moc3")).unwrap();
        assert!(load_model(dir.path()).is_err());
    }

    #[test]
    fn group_fallbacks_when_unauthored() {
        let dir = tempfile::tempdir().unwrap();
        write_file(dir.path(), "m.moc3", b"x");
        let doc = serde_json::json!({
            "FileReferences": { "Moc": "m.moc3", "Textures": [] }
        });
        write_file(dir.path(), "bare.model3.json", doc.to_string().as_bytes());
        let model = load_model(dir.path()).unwrap();
        assert_eq!(model.lip_sync_params, ["ParamMouthOpenY"]);
        assert_eq!(model.eye_blink_params, ["ParamEyeLOpen", "ParamEyeROpen"]);
        assert!(model.idle_motion.is_none());
    }

    #[test]
    fn idle_group_is_case_insensitive_with_first_group_fallback() {
        let mut tap = idle_motion();
        tap["Curves"][0]["Segments"] = serde_json::json!([0.0, 0.0, 0, 2.0, -20.0]);
        let tap = tap.to_string();
        let idle = idle_motion().to_string();
        let dir = tempfile::tempdir().unwrap();
        write_file(dir.path(), "m.moc3", b"x");
        write_file(dir.path(), "tap.motion3.json", tap.as_bytes());
        write_file(dir.path(), "idle.motion3.json", idle.as_bytes());
        let doc = serde_json::json!({
            "FileReferences": {
                "Moc": "m.moc3",
                "Textures": [],
                "Motions": {
                    "Tap": [{ "File": "tap.motion3.json" }],
                    "iDlE": [{ "File": "idle.motion3.json" }]
                }
            }
        });
        write_file(dir.path(), "g.model3.json", doc.to_string().as_bytes());
        let selected = load_model(dir.path()).unwrap().idle_motion.expect("iDlE");
        assert_eq!(
            selected.evaluate("Parameter", "ParamAngleX", 1.0),
            Some(5.0)
        );

        let dir2 = tempfile::tempdir().unwrap();
        write_file(dir2.path(), "m.moc3", b"x");
        write_file(dir2.path(), "tap.motion3.json", tap.as_bytes());
        write_file(dir2.path(), "wave.motion3.json", idle.as_bytes());
        let doc2 = serde_json::json!({
            "FileReferences": {
                "Moc": "m.moc3",
                "Textures": [],
                "Motions": {
                    "Tap": [{ "File": "tap.motion3.json" }],
                    "Wave": [{ "File": "wave.motion3.json" }]
                }
            }
        });
        write_file(dir2.path(), "g.model3.json", doc2.to_string().as_bytes());
        let fallback = load_model(dir2.path()).unwrap().idle_motion.expect("Tap");
        assert_eq!(
            fallback.evaluate("Parameter", "ParamAngleX", 1.0),
            Some(-10.0)
        );
    }

    #[test]
    fn directory_without_model3_json_is_a_loud_error() {
        let dir = tempfile::tempdir().unwrap();
        write_file(dir.path(), "lonely.txt", b"not a model");
        let err = load_model(dir.path()).unwrap_err().to_string();
        assert!(
            err.contains(".model3.json"),
            "error names the missing doc: {err}"
        );
    }

    #[test]
    fn corrupt_zip_bytes_are_a_loud_error() {
        let dir = tempfile::tempdir().unwrap();
        // `.zip` extension forces the archive path; the bytes are not a
        // readable archive, so loading must fail rather than fabricate.
        let path = dir.path().join("broken.zip");
        fs::write(&path, b"PK\x03\x04 not really a zip archive").unwrap();
        assert!(load_model(&path).is_err());
    }

    #[test]
    fn directory_traversal_texture_reference_is_rejected() {
        let outer = tempfile::tempdir().unwrap();
        write_file(outer.path(), "tex.png", &png_bytes(1, 1, [255, 0, 0, 255]));
        let model_dir = outer.path().join("model");
        write_file(&model_dir, "m.moc3", b"x");
        let doc = serde_json::json!({
            "FileReferences": { "Moc": "m.moc3", "Textures": ["../tex.png"] }
        });
        write_file(&model_dir, "t.model3.json", doc.to_string().as_bytes());
        let result = load_model(&model_dir);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            err.chain()
                .any(|cause| cause.to_string() == "unsafe asset path: \"../tex.png\""),
            "expected explicit traversal rejection, got {err:#}"
        );
    }

    #[test]
    fn malformed_model_document_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        write_file(dir.path(), "bad.model3.json", b"{ not json");
        assert!(load_model(&dir.path().join("bad.model3.json")).is_err());
    }

    #[test]
    fn missing_texture_file_is_a_loud_error() {
        let dir = tempfile::tempdir().unwrap();
        write_file(dir.path(), "m.moc3", b"x");
        let doc = serde_json::json!({
            "FileReferences": { "Moc": "m.moc3", "Textures": ["gone.png"] }
        });
        write_file(dir.path(), "t.model3.json", doc.to_string().as_bytes());
        assert!(load_model(dir.path()).is_err());
    }

    #[test]
    fn authored_groups_override_fallbacks() {
        let dir = tempfile::tempdir().unwrap();
        write_file(dir.path(), "m.moc3", b"x");
        // Custom group ids (not the Cubism defaults) must win verbatim.
        let doc = serde_json::json!({
            "FileReferences": { "Moc": "m.moc3", "Textures": [] },
            "Groups": [
                { "Target": "Parameter", "Name": "LipSync", "Ids": ["ParamCustomMouth"] },
                { "Target": "Parameter", "Name": "EyeBlink", "Ids": ["ParamCustomEye"] }
            ]
        });
        write_file(dir.path(), "g.model3.json", doc.to_string().as_bytes());
        let model = load_model(dir.path()).unwrap();
        assert_eq!(model.lip_sync_params, ["ParamCustomMouth"]);
        assert_eq!(model.eye_blink_params, ["ParamCustomEye"]);
    }

    #[test]
    fn normalize_rel_rejects_escape() {
        assert_eq!(normalize_rel("a/b.png").as_deref(), Some("a/b.png"));
        assert_eq!(normalize_rel("./a/../b.png").as_deref(), Some("b.png"));
        assert_eq!(normalize_rel("a\\b.png").as_deref(), Some("a/b.png"));
        assert!(normalize_rel("../evil").is_none());
        assert!(normalize_rel("a/../../evil").is_none());
        assert!(normalize_rel("").is_none());
    }
}

#[cfg(test)]
mod tdd_w152_tests {
    use super::*;

    fn bare_model(expressions: HashMap<String, Expression>) -> Live2dModel {
        Live2dModel {
            moc_bytes: vec![1],
            textures: Vec::new(),
            expressions,
            idle_motion: None,
            lip_sync_params: Vec::new(),
            eye_blink_params: Vec::new(),
        }
    }

    fn zip_source(files: &[(&str, Vec<u8>)]) -> AssetSource {
        AssetSource::Zip {
            prefix: String::new(),
            files: files
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        }
    }

    const MOTION_JSON: &[u8] = br#"{"Version":3,"Meta":{"Duration":1.0,"Loop":false,"Fps":30.0},"Curves":[{"Target":"Parameter","Id":"ParamAngleX","Segments":[0.0,0.0,0,1.0,5.0]}]}"#;

    #[test]
    fn parse_expression_json_rejects_invalid_and_empty_bytes() {
        assert!(parse_expression_json("X", b"{ not json").is_err());
        assert!(parse_expression_json("X", b"").is_err());
        assert!(parse_expression_json("X", br#"{"Parameters":]"#).is_err());
    }

    #[test]
    fn parse_expression_json_skips_idless_and_defaults_missing_value() {
        let expr = parse_expression_json(
            "E",
            br#"{"FadeInTime":"soon","Parameters":[{"Value":9.0},{"Id":"P1"},{"Id":7,"Value":1.0},{"Id":"P2","Value":"bad","Blend":"bogus"}]}"#,
        )
        .unwrap();
        // Non-numeric FadeInTime falls back; absent FadeOutTime defaults.
        assert_eq!(expr.fade_in_time, 0.3);
        assert_eq!(expr.fade_out_time, 0.3);
        assert_eq!(expr.parameters.len(), 2);
        assert_eq!(expr.parameters[0].id, "P1");
        assert_eq!(expr.parameters[0].value, 0.0);
        assert_eq!(expr.parameters[1].value, 0.0);
        assert_eq!(expr.parameters[1].blend, ExpressionBlend::Add);
    }

    #[test]
    fn parse_expression_json_missing_or_nonarray_parameters_is_empty() {
        let no_params = parse_expression_json("E", br#"{}"#).unwrap();
        assert!(no_params.parameters.is_empty());
        let obj_params = parse_expression_json("E", br#"{"Parameters":{"Id":"P"}}"#).unwrap();
        assert!(obj_params.parameters.is_empty());
        let null_params = parse_expression_json("E", br#"{"Parameters":null}"#).unwrap();
        assert!(null_params.parameters.is_empty());
    }

    #[test]
    fn parse_expression_json_blend_is_case_insensitive() {
        let expr = parse_expression_json(
            "E",
            br#"{"Parameters":[{"Id":"A","Value":1,"Blend":"multiply"},{"Id":"B","Value":1,"Blend":"OVERWRITE"}]}"#,
        )
        .unwrap();
        assert_eq!(expr.parameters[0].blend, ExpressionBlend::Multiply);
        assert_eq!(expr.parameters[1].blend, ExpressionBlend::Overwrite);
    }

    #[test]
    fn normalize_rel_backslash_traversal_and_dot_segments() {
        assert_eq!(normalize_rel("..\\evil.png"), None);
        assert_eq!(normalize_rel("a\\..\\..\\evil"), None);
        assert_eq!(normalize_rel("./"), None);
        assert_eq!(normalize_rel("."), None);
        assert_eq!(normalize_rel("/"), None);
        assert_eq!(normalize_rel("a/./b//c.png").as_deref(), Some("a/b/c.png"));
        assert_eq!(normalize_rel("a/b/../c").as_deref(), Some("a/c"));
        assert_eq!(normalize_rel("a\\b\\c").as_deref(), Some("a/b/c"));
        // Leading slash components are empty and dropped, not kept absolute.
        assert_eq!(
            normalize_rel("/textures/t.png").as_deref(),
            Some("textures/t.png")
        );
    }

    #[test]
    fn number_or_present_missing_and_wrong_type() {
        let doc = serde_json::json!({"a": 2, "b": -1.5, "c": "3", "d": null, "e": 0});
        assert_eq!(number_or(&doc, "a", 9.0), 2.0);
        assert_eq!(number_or(&doc, "b", 9.0), -1.5);
        assert_eq!(number_or(&doc, "e", 9.0), 0.0);
        assert_eq!(number_or(&doc, "c", 9.0), 9.0);
        assert_eq!(number_or(&doc, "d", 9.0), 9.0);
        assert_eq!(number_or(&doc, "missing", 9.0), 9.0);

        let cases: [(&str, &[u8], f32, f32); 3] = [
            (
                "Smile",
                br#"{"Type":"Live2D Expression","FadeInTime":2,"FadeOutTime":-1.5,"Parameters":[]}"#,
                2.0,
                -1.5,
            ),
            (
                "Surprise",
                br#"{"Type":"Live2D Expression","FadeInTime":0,"FadeOutTime":"3","Parameters":[]}"#,
                0.0,
                0.3,
            ),
            (
                "Calm",
                br#"{"Type":"Live2D Expression","FadeInTime":null,"Parameters":[]}"#,
                0.3,
                0.3,
            ),
        ];
        for (name, bytes, fade_in, fade_out) in cases {
            let expression = parse_expression_json(name, bytes).unwrap();
            assert_eq!(expression.name, name);
            assert_eq!(expression.fade_in_time, fade_in, "{name} fade in");
            assert_eq!(expression.fade_out_time, fade_out, "{name} fade out");
        }
    }

    #[test]
    fn expression_for_tag_trims_cases_and_rejects_neutral_variants() {
        let mut map = HashMap::new();
        map.insert(
            "happy".to_string(),
            Expression {
                name: "Happy".to_string(),
                fade_in_time: 0.3,
                fade_out_time: 0.3,
                parameters: Vec::new(),
            },
        );
        let model = bare_model(map);
        assert!(model.expression_for_tag("  HAPPY ").is_some());
        assert!(model.expression_for_tag("Happy").is_some());
        assert!(model.expression_for_tag(" NEUTRAL ").is_none());
        assert!(model.expression_for_tag("Neutral").is_none());
        assert!(model.expression_for_tag("   ").is_none());
        assert!(model.expression_for_tag("sad").is_none());
    }

    #[test]
    fn parse_groups_missing_malformed_and_filtered_ids_fall_back() {
        let (lip, eye) = parse_groups(&serde_json::json!({}));
        assert_eq!(lip, ["ParamMouthOpenY"]);
        assert_eq!(eye, ["ParamEyeLOpen", "ParamEyeROpen"]);
        let (lip, eye) = parse_groups(&serde_json::json!({"Groups": {"Name": "LipSync"}}));
        assert_eq!(lip, ["ParamMouthOpenY"]);
        assert_eq!(eye, ["ParamEyeLOpen", "ParamEyeROpen"]);
        // Empty-string and non-string ids filter out; empty result skips group.
        let doc = serde_json::json!({"Groups": [
            {"Name": "LipSync", "Ids": ["", 3, null]},
            {"Name": "EyeBlink"},
            {"Name": "Other", "Ids": ["ParamX"]}
        ]});
        let (lip, eye) = parse_groups(&doc);
        assert_eq!(lip, ["ParamMouthOpenY"]);
        assert_eq!(eye, ["ParamEyeLOpen", "ParamEyeROpen"]);
    }

    #[test]
    fn parse_groups_case_insensitive_and_keeps_valid_ids() {
        let doc = serde_json::json!({"Groups": [
            {"Name": "lipsync", "Ids": ["ParamA", "", "ParamB"]},
            {"Name": "EYEBLINK", "Ids": ["ParamEyeLOpen"]}
        ]});
        let (lip, eye) = parse_groups(&doc);
        assert_eq!(lip, ["ParamA", "ParamB"]);
        assert_eq!(eye, ["ParamEyeLOpen"]);
    }

    #[test]
    fn load_model_and_alias_err_on_nonexistent_path() {
        let path =
            std::env::temp_dir().join("tdd_w152_absent_crate_anima_render_9f3a/model.model3.json");
        assert!(!path.exists());
        let err = load_model(&path).unwrap_err().to_string();
        assert!(err.contains("does not exist"), "err: {err}");
        assert!(load_live2d_model(&path).is_err());
    }

    #[test]
    fn parse_idle_motion_missing_and_malformed_groups_are_none() {
        let source = zip_source(&[("idle.motion3.json", MOTION_JSON.to_vec())]);
        assert!(parse_idle_motion(&serde_json::json!({}), &source)
            .unwrap()
            .is_none());
        assert!(
            parse_idle_motion(&serde_json::json!({"Motions": []}), &source)
                .unwrap()
                .is_none()
        );
        assert!(
            parse_idle_motion(&serde_json::json!({"Motions": {}}), &source)
                .unwrap()
                .is_none()
        );
        assert!(
            parse_idle_motion(&serde_json::json!({"Motions": {"Idle": {}}}), &source)
                .unwrap()
                .is_none()
        );
        assert!(
            parse_idle_motion(&serde_json::json!({"Motions": {"Idle": []}}), &source)
                .unwrap()
                .is_none()
        );
        assert!(parse_idle_motion(
            &serde_json::json!({"Motions": {"Idle": [{"Nope": 1}]}}),
            &source
        )
        .unwrap()
        .is_none());
    }

    #[test]
    fn parse_idle_motion_accepts_string_entry_and_prefers_idle_case_insensitive() {
        let source = zip_source(&[("idle.motion3.json", MOTION_JSON.to_vec())]);
        let string_form = serde_json::json!({"Motions": {"iDLE": ["idle.motion3.json"]}});
        assert!(parse_idle_motion(&string_form, &source).unwrap().is_some());
        // Idle wins even when another group appears first in the object.
        let preferred = serde_json::json!({"Motions": {
            "Tap": [{"File": "missing.motion3.json"}],
            "IDLE": [{"File": "idle.motion3.json"}]
        }});
        assert!(parse_idle_motion(&preferred, &source).unwrap().is_some());
    }

    #[test]
    fn parse_idle_motion_missing_file_is_loud_error() {
        let source = zip_source(&[]);
        let refs = serde_json::json!({"Motions": {"Idle": [{"File": "gone.motion3.json"}]}});
        assert!(parse_idle_motion(&refs, &source).is_err());
    }

    #[test]
    fn find_model3_json_none_for_missing_or_empty_dir() {
        let missing = std::env::temp_dir().join("tdd_w152_absent_find_9f3a/sub");
        assert!(find_model3_json(&missing, 0).is_none());
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"x").unwrap();
        assert!(find_model3_json(dir.path(), 0).is_none());
    }
}
