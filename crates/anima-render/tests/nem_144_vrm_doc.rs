//! Deterministic integration tests for [`VrmDocument`] and [`VrmExtensions`].
//!
//! Only the exact public exports are exercised: [`VrmDocument::load`],
//! [`VrmExtensions::extract`] and the public struct fields. No private
//! helpers from `doc.rs` or `mod.rs` are referenced.

use anima_render::vrm::{doc::VrmExtensions, VrmDocument};
use std::path::PathBuf;

fn err_chain_text(err: &anyhow::Error) -> String {
    err.chain()
        .map(|e| e.to_string().to_lowercase())
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Writes `bytes` to a temp `.vrm` file and returns its path.
fn temp_vrm(bytes: &[u8]) -> PathBuf {
    let mut path = std::env::temp_dir().join(format!(
        "nem_144_{}_{}.vrm",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    path.set_extension("vrm");
    std::fs::write(&path, bytes).unwrap();
    path
}

/// Minimal VRM 1.0 document JSON with a humanoid and preset expression.
fn vrm1_json() -> serde_json::Value {
    serde_json::json!({
        "asset": { "version": "2.0" },
        "extensionsUsed": ["VRMC_vrm"],
        "extensions": {
            "VRMC_vrm": {
                "humanoid": {
                    "humanBones": {
                        "hips": { "node": 0 },
                        "spine": { "node": 1 }
                    }
                },
                "expressions": {
                    "preset": {
                        "happy": {
                            "morphTargetBinds": [{ "node": 0, "index": 0 }],
                            "isBinary": true
                        }
                    }
                }
            }
        }
    })
}

/// Builds a valid minimal GLB byte vector via `gltf::binary::Glb`.
fn valid_glb(json: &serde_json::Value) -> Vec<u8> {
    let glb = gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(json).unwrap().into(),
        bin: None,
    };
    glb.to_vec().unwrap()
}

#[test]
fn load_bad_magic_errors() {
    // First four bytes are not "glTF"; gltf falls back to JSON parsing and
    // reports a serde "expected value" error.
    let path = temp_vrm(b"XXXXnot a gltf or json file at all");
    let err = VrmDocument::load(&path).expect_err("bad magic must fail");
    let text = err_chain_text(&err);
    assert!(
        text.contains("expected value") || text.contains("json") || text.contains("serde"),
        "expected json/serde wording, got: {text}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn load_bad_version_errors() {
    // Valid magic but version != 2.
    let path = temp_vrm(
        &[
            b"glTF".as_slice(),
            &3u32.to_le_bytes(),
            &12u32.to_le_bytes(),
        ]
        .concat(),
    );
    let err = VrmDocument::load(&path).expect_err("bad version must fail");
    let text = err_chain_text(&err);
    assert!(
        text.contains("version") || text.contains("unsupported"),
        "expected version wording, got: {text}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn load_missing_json_chunk_errors() {
    // Header only: length == header size, no chunks follow; reading the JSON
    // chunk header runs past the end of the buffer.
    let path = temp_vrm(
        &[
            b"glTF".as_slice(),
            &2u32.to_le_bytes(),
            &12u32.to_le_bytes(),
        ]
        .concat(),
    );
    let err = VrmDocument::load(&path).expect_err("missing JSON chunk must fail");
    let text = err_chain_text(&err);
    assert!(
        text.contains("fill")
            || text.contains("buffer")
            || text.contains("io")
            || text.contains("unexpected"),
        "expected io/fill/buffer wording, got: {text}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn load_truncated_glb_errors() {
    // Header claims a body far larger than the file actually contains.
    let mut header = Vec::new();
    header.extend_from_slice(b"glTF");
    header.extend_from_slice(&2u32.to_le_bytes());
    header.extend_from_slice(&1000u32.to_le_bytes());
    let path = temp_vrm(&[header.as_slice(), b"JSONshortchunk"].concat());
    let err = VrmDocument::load(&path).expect_err("truncated glb must fail");
    let text = err_chain_text(&err);
    assert!(
        text.contains("fill")
            || text.contains("buffer")
            || text.contains("length")
            || text.contains("io"),
        "expected io/fill/buffer/length wording, got: {text}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn load_minimal_valid_vrm_parses_vrm1() {
    let path = temp_vrm(&valid_glb(&vrm1_json()));
    let doc = VrmDocument::load(&path).expect("minimal valid VRM must load");
    let _ = std::fs::remove_file(&path);

    assert_eq!(doc.gltf.as_json().asset.version, "2.0");
    assert!(doc.blob.is_empty(), "no bin chunk must give empty blob");

    let v1 = doc
        .extensions
        .vrm1
        .as_ref()
        .expect("VRMC_vrm extension must be present");
    assert_eq!(v1.humanoid.bones.get("hips"), Some(&0));
    assert_eq!(v1.humanoid.bones.get("spine"), Some(&1));
    assert_eq!(v1.humanoid.bones.len(), 2);

    let happy = &v1.expressions.preset["happy"];
    assert!(happy.is_binary);
    assert_eq!(happy.morph_target_binds.len(), 1);
    assert_eq!(happy.morph_target_binds[0].node, 0);
    assert_eq!(happy.morph_target_binds[0].index, 0);

    assert!(doc.extensions.vrm0.is_none());
    assert!(doc.extensions.spring_bone1.is_none());
    assert!(doc.extensions.mtoon1.is_empty());
}

#[test]
fn extract_missing_extension_yields_defaults() {
    // A glTF document with no VRM extensions at all.
    let json = r#"{"asset":{"version":"2.0"}}"#;
    let doc = gltf::Gltf::from_slice(json.as_bytes()).unwrap().document;
    let ext = VrmExtensions::extract(&doc);
    assert!(ext.vrm0.is_none());
    assert!(ext.vrm1.is_none());
    assert!(ext.spring_bone1.is_none());
    assert!(ext.mtoon1.is_empty());
}
