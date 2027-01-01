// SPDX-License-Identifier: MIT

//! VRM document model.
//!
//! Parses `.vrm` (binary glTF) with the `gltf` crate and layers the VRM
//! extension schemas (0.x and 1.0) into a single [`VrmDocument`] that the
//! geometry builder, skeleton, and engines consume.

pub mod doc;
pub mod engine;
pub mod expression;
pub mod gaze;
pub mod geometry;
pub mod idle;
pub mod lipsync;
pub mod materials;
pub mod math;
pub mod morph;
pub mod skin;
pub mod springbone;
pub mod vrma;

use doc::VrmExtensions;
use std::path::Path;

/// Parsed VRM document ready for geometry building.
#[derive(Debug)]
pub struct VrmDocument {
    /// glTF document (nodes, meshes, skins, materials, images).
    pub gltf: gltf::Document,
    /// Binary blob (accessor buffer data).
    pub blob: Vec<u8>,
    /// VRM extension data (0.x and/or 1.0).
    pub extensions: VrmExtensions,
}

impl VrmDocument {
    /// Load and parse a `.vrm` file from disk.
    pub fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let (doc, buffers, _images) = gltf::import(path)?;
        let blob = buffers.into_iter().next().map(|b| b.0).unwrap_or_default();
        let extensions = VrmExtensions::extract(&doc);
        Ok(Self {
            gltf: doc,
            blob,
            extensions,
        })
    }
}

#[cfg(test)]
mod tdd_w131_tests {
    use super::*;
    use std::path::PathBuf;

    fn unique_temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "tdd_w131_{}_{}_{}.vrm",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn err_chain_text(err: &anyhow::Error) -> String {
        err.chain()
            .map(|e| e.to_string().to_lowercase())
            .collect::<Vec<_>>()
            .join(" | ")
    }

    #[test]
    fn load_nonexistent_path_errors_with_io_not_found() {
        let path = unique_temp_path("missing");
        assert!(!path.exists());
        let err = VrmDocument::load(&path).expect_err("missing file must fail");
        let text = err_chain_text(&err);
        assert!(
            text.contains("no such file") || text.contains(&path.to_string_lossy().to_lowercase()),
            "expected io not-found or path in error, got: {text}"
        );
    }

    #[test]
    fn load_invalid_non_glb_file_errors() {
        let path = unique_temp_path("invalid");
        std::fs::write(&path, b"this is definitely not a gltf or glb file").unwrap();
        let result = VrmDocument::load(&path);
        let _ = std::fs::remove_file(&path);
        let err = result.expect_err("invalid content must fail to parse");
        let text = err_chain_text(&err);
        assert!(
            text.contains("magic")
                || text.contains("expected")
                || text.contains("invalid")
                || text.contains("gltf")
                || text.contains("json"),
            "expected parse/magic/json wording, got: {text}"
        );
    }

    #[test]
    fn load_directory_path_errors() {
        let dir = std::env::temp_dir();
        let err = VrmDocument::load(&dir).expect_err("directory path must fail to import");
        let text = err_chain_text(&err);
        assert!(
            text.contains("is a directory")
                || text.contains("no such file")
                || text.contains("invalid")
                || text.contains("magic")
                || text.contains("expected"),
            "expected io/parse error for directory, got: {text}"
        );
    }

    #[test]
    fn load_minimal_glb_with_no_buffers_yields_empty_blob_and_default_extensions() {
        let json = serde_json::json!({ "asset": { "version": "2.0" } });
        let glb = gltf::binary::Glb {
            header: gltf::binary::Header {
                magic: *b"glTF",
                version: 2,
                length: 0,
            },
            json: serde_json::to_vec(&json).unwrap().into(),
            bin: None,
        };
        let path = unique_temp_path("minimal");
        std::fs::write(&path, glb.to_vec().unwrap()).unwrap();
        let doc = VrmDocument::load(PathBuf::from(&path))
            .expect("minimal valid glb must load via PathBuf");
        let _ = std::fs::remove_file(&path);
        assert_eq!(doc.gltf.as_json().asset.version, "2.0");
        assert_eq!(doc.gltf.nodes().count(), 0);
        assert_eq!(doc.gltf.meshes().count(), 0);
        assert!(doc.blob.is_empty(), "no buffers must give empty blob");
        assert!(doc.extensions.vrm0.is_none());
        assert!(doc.extensions.vrm1.is_none());
        assert!(doc.extensions.spring_bone1.is_none());
        assert!(doc.extensions.mtoon1.is_empty());
    }

    #[test]
    fn load_accepts_str_path_argument() {
        // `impl AsRef<Path>` also accepts `&str`; a missing str path must surface
        // the same io error rather than a type-level rejection.
        let path = unique_temp_path("str_arg");
        let name = path.to_str().unwrap().to_owned();
        let err = VrmDocument::load(name.as_str()).expect_err("missing str path must fail");
        let text = err_chain_text(&err);
        assert!(
            text.contains("no such file") || text.contains("tdd_w131_str_arg"),
            "got: {text}"
        );
    }
}
