// SPDX-License-Identifier: MIT

//! Error type for PMX/VMD parsing.

use std::io;

/// Error returned when a PMX file cannot be decoded into an [`crate::MmdModel`],
/// or a VMD file cannot be decoded into an [`crate::VmdMotion`].
///
/// `from_bytes` / [`crate::VmdMotion::parse`] never panic on untrusted input;
/// every bounds failure surfaces here.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MmdError {
    /// The input ended before a complete structure could be read.
    ///
    /// The `at` field names the section being decoded when the bounds check
    /// fired (for example `"vertices"` or `"bones"`).
    #[error("truncated PMX data while reading {at}")]
    Truncated {
        /// Section being decoded when input ran out.
        at: &'static str,
    },

    /// The 4-byte magic was not `PMX `.
    #[error("bad PMX magic (expected \"PMX \")")]
    BadMagic,

    /// The `f32` version field was not `2.0`.
    #[error("unsupported PMX version {0} (only 2.0 is supported)")]
    UnsupportedVersion(f32),

    /// A vertex deform type other than BDEF1/BDEF2/BDEF4/SDEF (0..=3) was found.
    #[error("unsupported vertex deform type {0}")]
    UnsupportedDeformType(u8),

    /// A correctly-formed section was found that this crate deliberately does
    /// not decode.
    ///
    /// Reserved; morphs were the canonical use case until the morph parser
    /// landed (they are decoded now). Kept for future correctly-formed but
    /// unsupported sections.
    #[error("unsupported PMX feature: {0}")]
    UnsupportedFeature(&'static str),

    /// A morph type byte this crate does not decode (flip, display-frame or
    /// an unknown value).
    ///
    /// Group/vertex/bone/UV/additional-UV/material morphs (types 0..=8) are
    /// decoded; anything else is a loud, typed error rather than a misparse.
    #[error("unsupported PMX morph type {0}")]
    UnsupportedMorphType(u8),

    /// The 30-byte VMD signature was not `Vocaloid Motion Data 0000/0001/0002`.
    #[error("bad VMD signature (expected \"Vocaloid Motion Data 0002\")")]
    BadVmdSignature,

    /// A structurally impossible value was found (bad index size, count not
    /// divisible by 3, limit exceeded, face index out of range, …).
    #[error("invalid PMX data: {0}")]
    InvalidData(&'static str),

    /// Filesystem error when loading through [`crate::MmdModel::from_path`].
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

#[cfg(test)]
mod tdd_w126_tests {
    use super::*;
    use std::error::Error as _;
    use std::io;

    #[test]
    fn truncated_display_names_section() {
        let e = MmdError::Truncated { at: "vertices" };
        assert_eq!(e.to_string(), "truncated PMX data while reading vertices");
        assert_eq!(format!("{e:?}"), "Truncated { at: \"vertices\" }");
    }

    #[test]
    fn bad_magic_and_bad_vmd_signature_display() {
        assert_eq!(
            MmdError::BadMagic.to_string(),
            "bad PMX magic (expected \"PMX \")"
        );
        assert_eq!(
            MmdError::BadVmdSignature.to_string(),
            "bad VMD signature (expected \"Vocaloid Motion Data 0002\")"
        );
        assert_ne!(
            MmdError::BadMagic.to_string(),
            MmdError::BadVmdSignature.to_string()
        );
    }

    #[test]
    fn unsupported_version_display_includes_value() {
        assert_eq!(
            MmdError::UnsupportedVersion(2.1).to_string(),
            "unsupported PMX version 2.1 (only 2.0 is supported)"
        );
        assert_eq!(
            MmdError::UnsupportedVersion(1.0).to_string(),
            "unsupported PMX version 1 (only 2.0 is supported)"
        );
    }

    #[test]
    fn unsupported_numeric_variants_display_value() {
        assert_eq!(
            MmdError::UnsupportedDeformType(9).to_string(),
            "unsupported vertex deform type 9"
        );
        assert_eq!(
            MmdError::UnsupportedMorphType(42).to_string(),
            "unsupported PMX morph type 42"
        );
        assert_eq!(
            MmdError::UnsupportedDeformType(0).to_string(),
            "unsupported vertex deform type 0"
        );
    }

    #[test]
    fn unsupported_feature_and_invalid_data_display_payload() {
        assert_eq!(
            MmdError::UnsupportedFeature("morphs").to_string(),
            "unsupported PMX feature: morphs"
        );
        assert_eq!(
            MmdError::InvalidData("bad index size").to_string(),
            "invalid PMX data: bad index size"
        );
    }

    #[test]
    fn io_variant_from_io_error_preserves_kind_and_message() {
        let io_err = io::Error::new(io::ErrorKind::NotFound, "missing pmx");
        let e: MmdError = io_err.into();
        assert_eq!(e.to_string(), "I/O error: missing pmx");
        let source = e
            .source()
            .expect("Io variant must expose io::Error as source");
        let downcast = source
            .downcast_ref::<io::Error>()
            .expect("source must be io::Error");
        assert_eq!(downcast.kind(), io::ErrorKind::NotFound);
        assert_eq!(downcast.to_string(), "missing pmx");
    }

    #[test]
    fn non_io_variants_have_no_source() {
        assert!(MmdError::BadMagic.source().is_none());
        assert!(MmdError::Truncated { at: "bones" }.source().is_none());
        assert!(MmdError::InvalidData("x").source().is_none());
        assert!(MmdError::UnsupportedVersion(3.0).source().is_none());
    }

    #[test]
    fn debug_distinguishes_variants_and_payloads() {
        assert_eq!(format!("{:?}", MmdError::BadMagic), "BadMagic");
        assert_eq!(
            format!("{:?}", MmdError::UnsupportedDeformType(4)),
            "UnsupportedDeformType(4)"
        );
        assert_eq!(
            format!("{:?}", MmdError::InvalidData("face index out of range")),
            "InvalidData(\"face index out of range\")"
        );
        assert_ne!(
            format!("{:?}", MmdError::UnsupportedMorphType(1)),
            format!("{:?}", MmdError::UnsupportedDeformType(1))
        );
    }
}
