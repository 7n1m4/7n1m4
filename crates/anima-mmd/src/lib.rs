// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! `airi-mmd` — MMD model parsers for the `anima-render` renderer.
//!
//! This crate decodes PMX 2.0 binary models and VMD motions into typed
//! Rust structures for its live consumer, `anima-render`. It does **not**
//! render, load textures, simulate physics, evaluate IK, or animate;
//! the consumer owns playback.
//!
//! What parses today:
//!
//! - Header (magic, `f32` version = 2.0 only, encoding flag, index sizes)
//! - Model name / comment (local + global), length-prefixed strings in
//!   UTF-16LE or UTF-8 (the flag is trusted, never sniffed)
//! - Vertices (position, normal, UV0, additional UV sets skipped over,
//!   BDEF1/BDEF2/BDEF4/SDEF deform, edge factor)
//! - Faces (unsigned indices, stored as `[u32; 3]` triangles)
//! - Textures (raw path strings, not resolved or loaded)
//! - Materials (diffuse/specular/ambient/edge colors, flags, texture,
//!   sphere and toon references, memo, raw index count)
//! - Bones (names, parent, layer, position, tail, rotation/translation
//!   inheritance, fixed axis, local axes, external-parent key, IK
//!   definition with angle-limited links)
//! - Morphs (group/vertex/bone/UV/additional-UV/material; flip and
//!   display-frame morphs return [`MmdError::UnsupportedMorphType`])
//! - VMD motions (`.vmd`; signature, model name, bone keys with 64-byte
//!   interpolation, morph keys; camera/light/shadow sections are skipped,
//!   their counts stored; the trailing IK on/off section is never decoded)
//! - CP932 decoding — VMD names are decoded from CP932 with `encoding_rs`;
//!   PMX UTF-8 strings that are not valid UTF-8 fall back to CP932.
//!
//! What explicitly does **not** parse (a typed error is returned instead of
//! a misparse, or the section is never interpreted):
//!
//! - **PMX 2.1** and **PMD** — rejected by version/magic respectively. PMD and
//!   its CP932-only strings remain unsupported.
//! - **Display frames, rigid bodies and joints** — bytes after the morphs
//!   section are never read.
//! - **Physics / IK evaluation** — IK data is decoded and stored, never run.
//! - **QDEF** deform type — reported as [`MmdError::UnsupportedDeformType`].
//!
//! ## Rest-pose engine
//!
//! [`RestPoseEngine`] assembles an interleaved 64-byte vertex buffer (the
//! VRM layout) + per-material primitive index buffers from a parsed model,
//! expands BDEF1/BDEF2/BDEF4/SDEF deform data onto 4-slot joints/weights
//! (SDEF as an approved BDEF2-style approximation), and maps PMX materials
//! onto MToon-ish base/shade colors. It never animates: [`RestPoseEngine::tick`]
//! is a pure frame counter. Motion, IK and skinning land in M2+.
//!
//! Allocation is capped on hostile input (see [`MAX_VERTICES`] and friends),
//! and every read is bounds-checked; [`from_bytes`] never panics.
//!
//! # Live tests
//!
//! Env-gated and silently skipped when unset. No model is committed or
//! downloaded — the user supplies one locally (MMD models are usually
//! redistribution-restricted):
//!
//! ```sh
//! AIRI_TEST_MMD_MODEL=/path/to/model.pmx cargo test -p anima-mmd live_
//! AIRI_TEST_MMD_ZIP=/path/to/package.zip cargo test -p anima-mmd live_   # PMX inside a ZIP
//! ```
//!
//! `AIRI_TEST_MMD_ZIP` extracts to a per-process temp directory
//! (zip-slip-safe), parses the last `.pmx` found, and cleans up. The `zip`
//! crate is a **dev-dependency only**.
//!
//! # Verification
//!
//! ```sh
//! cargo test -p anima-mmd
//! cargo clippy -p anima-mmd --all-targets -- -D warnings
//! cargo fmt -p anima-mmd --check
//! ```
//!
//! The suite iterates the 14 `.vmd` motions formerly vendored in this repo
//! (`apps/stage-tamagotchi/src/renderer/public/assets/mmd/animations/`,
//! deleted with `apps/stage-tamagotchi`, T3-5a `7c945b5d4`) and
//! asserts each parses; it fails if the directory is empty or missing. See
//! `docs/archive/qt-port/p10-lane-mmd-m0.md` for the fixture strategy and
//! honesty notes (what is verified vs assumed).
//!
//! # Example
//!
//! ```no_run
//! let model = anima_mmd::MmdModel::from_path("/path/to/model.pmx")?;
//! println!("{}: {} vertices", model.name, model.vertices.len());
//! # Ok::<(), anima_mmd::MmdError>(())
//! ```

mod cursor;
mod error;
mod model;
mod pmx;
mod rest_pose;
mod vmd;

pub use error::MmdError;
pub use model::{
    bone_flags, morph_types, BoneGrant, BoneIk, BoneIkLink, BoneTail, Deform, MmdBone, MmdMaterial,
    MmdModel, MmdMorph, MmdMorphOffset, MmdToon, MmdVertex, PmxEncoding, MAX_ADDITIONAL_UV,
    MAX_BONES, MAX_FACE_INDICES, MAX_IK_LINKS, MAX_MATERIALS, MAX_MORPHS, MAX_MORPH_OFFSETS,
    MAX_TEXTURES, MAX_VERTICES,
};
pub use rest_pose::{
    RestPoseEngine, RestPoseMaterial, RestPosePrimitive, RestPoseTexture, VERTEX_STRIDE,
};
pub use vmd::{
    VmdBoneKey, VmdMorphKey, VmdMotion, MAX_VMD_BONE_KEYS, MAX_VMD_CAMERA_KEYS, MAX_VMD_LIGHT_KEYS,
    MAX_VMD_MORPH_KEYS, MAX_VMD_SHADOW_KEYS,
};

/// Parse a PMX 2.0 model from an in-memory buffer.
///
/// Returns either a complete [`MmdModel`] (everything up to and including the
/// morphs section; sections past morphs are not decoded) or a typed [`MmdError`].
/// Never panics on untrusted input.
///
/// # Errors
///
/// See [`MmdError`]. Notably:
///
/// - [`MmdError::Truncated`] when the buffer ends early,
/// - [`MmdError::BadMagic`] when the first 4 bytes are not `PMX `,
/// - [`MmdError::UnsupportedVersion`] when the `f32` version is not `2.0`,
/// - [`MmdError::UnsupportedDeformType`] for deform types other than
///   BDEF1/BDEF2/BDEF4/SDEF,
/// - [`MmdError::UnsupportedMorphType`] for morph types other than
///   group/vertex/bone/UV/additional-UV/material (types 0..=8).
pub fn from_bytes(bytes: &[u8]) -> Result<MmdModel, MmdError> {
    pmx::parse(bytes)
}

#[cfg(test)]
mod tdd_w124_tests {
    use super::*;

    /// Header through the four name strings, all empty (UTF-8, no extra UV).
    fn header(encoding: u8, additional_uv: u8, index_size: u8) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"PMX ");
        b.extend_from_slice(&2.0f32.to_le_bytes());
        b.push(8); // header_size (ignored by parser)
        b.push(encoding);
        b.push(additional_uv);
        for _ in 0..6 {
            b.push(index_size);
        }
        for _ in 0..4 {
            b.extend_from_slice(&0i32.to_le_bytes());
        }
        b
    }

    /// One valid zero-section model: no vertices/faces/textures/materials/bones/morphs.
    fn minimal_model() -> Vec<u8> {
        let mut b = header(1, 0, 4);
        for _ in 0..6 {
            b.extend_from_slice(&0u32.to_le_bytes());
        }
        b
    }

    fn err(bytes: &[u8]) -> MmdError {
        from_bytes(bytes).expect_err("invalid input must be rejected")
    }

    #[test]
    fn empty_and_short_inputs_truncate_in_header() {
        for bytes in [&[][..], b"P", b"PM", b"PMX"] {
            assert!(
                matches!(err(bytes), MmdError::Truncated { at: "header" }),
                "input {bytes:?} must truncate in header"
            );
        }
        assert_eq!(
            MmdError::Truncated { at: "header" }.to_string(),
            "truncated PMX data while reading header"
        );
    }

    #[test]
    fn bad_magic_is_rejected_with_exact_message() {
        for magic in [
            b"PMD\x00".as_slice(),
            b"PMX!".as_slice(),
            b"pmx ".as_slice(),
        ] {
            let mut b = magic.to_vec();
            b.extend_from_slice(&minimal_model()[4..]);
            assert!(
                matches!(err(&b), MmdError::BadMagic),
                "magic {magic:?} must be BadMagic"
            );
        }
        assert_eq!(
            MmdError::BadMagic.to_string(),
            "bad PMX magic (expected \"PMX \")"
        );
    }

    #[test]
    fn unsupported_versions_are_rejected_carrying_the_value() {
        for version in [2.1f32, 1.0, 0.0] {
            let mut b = minimal_model();
            b[4..8].copy_from_slice(&version.to_le_bytes());
            match err(&b) {
                MmdError::UnsupportedVersion(v) => {
                    assert_eq!(v.to_bits(), version.to_bits());
                }
                other => panic!("version {version} must be UnsupportedVersion, got {other:?}"),
            }
        }
        // NaN != 2.0, so it is rejected too (variant match, no equality on NaN).
        let mut b = minimal_model();
        b[4..8].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(matches!(err(&b), MmdError::UnsupportedVersion(v) if v.is_nan()));
        assert_eq!(
            MmdError::UnsupportedVersion(2.1).to_string(),
            "unsupported PMX version 2.1 (only 2.0 is supported)"
        );
    }

    #[test]
    fn unknown_encoding_flag_and_bad_index_size_are_invalid_data() {
        let e = err(&header(2, 0, 4));
        assert!(
            matches!(&e, MmdError::InvalidData(msg) if *msg == "unknown encoding flag (only 0=UTF-16LE and 1=UTF-8 exist in PMX 2.0)"),
            "got {e:?}"
        );
        for size in [0u8, 3, 5, 255] {
            let e = err(&header(1, 0, size));
            assert!(
                matches!(&e, MmdError::InvalidData(msg) if *msg == "index size must be 1, 2 or 4"),
                "index size {size} must be invalid, got {e:?}"
            );
        }
    }

    #[test]
    fn additional_uv_above_limit_is_invalid_data() {
        let over = (MAX_ADDITIONAL_UV + 1) as u8;
        let e = err(&header(1, over, 4));
        assert!(
            matches!(&e, MmdError::InvalidData(msg) if *msg == "additional UV count exceeds limit"),
            "got {e:?}"
        );
        // Exactly at the limit passes the header gate and truncates later
        // (no name strings follow), proving the boundary is inclusive.
        let at_limit = header(1, MAX_ADDITIONAL_UV as u8, 4);
        assert!(matches!(
            err(&at_limit),
            MmdError::Truncated { at: "vertices" }
        ));
    }

    #[test]
    fn truncation_after_header_reports_the_names_section() {
        // Valid header bytes only, through the index sizes: first name string is missing.
        let mut b = Vec::new();
        b.extend_from_slice(b"PMX ");
        b.extend_from_slice(&2.0f32.to_le_bytes());
        b.extend_from_slice(&[8, 1, 0, 4, 1, 4, 2, 4, 4]);
        assert!(matches!(err(&b), MmdError::Truncated { at: "names" }));
        // A string length that overruns the buffer also truncates in names.
        let mut b = header(1, 0, 4);
        b.truncate(b.len() - 16); // drop the four empty strings
        b.extend_from_slice(&100i32.to_le_bytes());
        b.extend_from_slice(b"ab");
        assert!(matches!(err(&b), MmdError::Truncated { at: "names" }));
    }

    #[test]
    fn truncated_after_names_reports_vertices_and_valid_minimal_parses() {
        let mut b = header(1, 0, 4);
        assert!(matches!(err(&b), MmdError::Truncated { at: "vertices" }));
        b.extend_from_slice(&0u32.to_le_bytes()); // vertex count: 0, then faces truncated
        assert!(matches!(err(&b), MmdError::Truncated { at: "faces" }));

        let model = from_bytes(&minimal_model()).expect("zero-section model must parse");
        assert_eq!(model.version, 2.0);
        assert!(model.encoding == PmxEncoding::Utf8);
        assert!(model.name.is_empty() && model.name_global.is_empty());
        assert!(model.comment.is_empty() && model.comment_global.is_empty());
        assert!(
            model.vertices.is_empty()
                && model.faces.is_empty()
                && model.textures.is_empty()
                && model.materials.is_empty()
                && model.bones.is_empty()
                && model.morphs.is_empty()
        );
        // UTF-16LE encoding flag round-trips through a minimal model too.
        let mut b = header(0, 0, 4);
        for _ in 0..6 {
            b.extend_from_slice(&0u32.to_le_bytes());
        }
        let model = from_bytes(&b).expect("UTF-16LE minimal model must parse");
        assert!(model.encoding == PmxEncoding::Utf16Le);
    }

    #[test]
    fn section_count_over_limit_is_invalid_data() {
        // Vertex count above MAX_VERTICES is rejected before any vertex read.
        let mut b = minimal_model();
        let at = header(1, 0, 4).len();
        b[at..at + 4].copy_from_slice(&((MAX_VERTICES as u32) + 1).to_le_bytes());
        let e = err(&b);
        assert!(
            matches!(&e, MmdError::InvalidData(msg) if msg.contains("limit")),
            "got {e:?}"
        );
    }

    #[test]
    fn reexports_expose_the_documented_limits_and_stride() {
        assert_eq!(MAX_VERTICES, 1_000_000);
        assert_eq!(MAX_FACE_INDICES, 5_000_000);
        assert_eq!(MAX_TEXTURES, 10_000);
        assert_eq!(MAX_MATERIALS, 4_096);
        assert_eq!(MAX_BONES, 4_096);
        assert_eq!(MAX_MORPHS, 4_096);
        assert_eq!(MAX_ADDITIONAL_UV, 16);
        assert_eq!(VERTEX_STRIDE, 64);
        assert!(PmxEncoding::Utf8 != PmxEncoding::Utf16Le);
        // Types are reachable through the crate re-exports (compile-time proof):
        let _limits: (usize, usize, usize) = (MAX_IK_LINKS, MAX_MORPH_OFFSETS, MAX_VMD_BONE_KEYS);
        assert_eq!(
            format!("{:?}", MmdError::BadVmdSignature),
            "BadVmdSignature"
        );
        assert_eq!(
            MmdError::UnsupportedDeformType(9).to_string(),
            "unsupported vertex deform type 9"
        );
        assert_eq!(
            MmdError::UnsupportedMorphType(7).to_string(),
            "unsupported PMX morph type 7"
        );
    }
}
