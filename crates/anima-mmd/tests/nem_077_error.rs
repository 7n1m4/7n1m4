// SPDX-License-Identifier: MIT

//! Integration tests for [`MmdError`] edge cases: Display/Debug formatting,
//! [`Error::source`], and real parse errors triggered through the public
//! exports [`crate::from_bytes`], [`crate::VmdMotion::parse`] and
//! [`crate::MmdModel::from_path`].
//!
//! No committed fixtures; every buffer is built byte-by-byte in memory.

use std::error::Error as _;
use std::io;

use anima_mmd::{from_bytes, MmdError, MmdModel, VmdMotion};

/// Minimal valid zero-section PMX 2.0 model (header + four empty name/comment
/// strings + six zero section counts).
fn minimal_model() -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(b"PMX ");
    b.extend_from_slice(&2.0f32.to_le_bytes());
    b.push(8); // header_size
    b.push(1); // encoding = UTF-8
    b.push(0); // additional_uv
    for sz in [4, 4, 4, 4, 4, 4] {
        b.push(sz); // index sizes
    }
    for _ in 0..4 {
        b.extend_from_slice(&0i32.to_le_bytes()); // empty name/comment strings
    }
    for _ in 0..6 {
        b.extend_from_slice(&0u32.to_le_bytes()); // zero section counts
    }
    b
}

#[test]
fn display_debug_and_source_across_variants() {
    // Display formatting carries the payload.
    assert_eq!(
        MmdError::Truncated { at: "vertices" }.to_string(),
        "truncated PMX data while reading vertices"
    );
    assert_eq!(
        MmdError::BadMagic.to_string(),
        "bad PMX magic (expected \"PMX \")"
    );
    assert_eq!(
        MmdError::UnsupportedVersion(2.1).to_string(),
        "unsupported PMX version 2.1 (only 2.0 is supported)"
    );
    assert_eq!(
        MmdError::UnsupportedDeformType(9).to_string(),
        "unsupported vertex deform type 9"
    );
    assert_eq!(
        MmdError::UnsupportedFeature("morphs").to_string(),
        "unsupported PMX feature: morphs"
    );
    assert_eq!(
        MmdError::UnsupportedMorphType(42).to_string(),
        "unsupported PMX morph type 42"
    );
    assert_eq!(
        MmdError::BadVmdSignature.to_string(),
        "bad VMD signature (expected \"Vocaloid Motion Data 0002\")"
    );
    assert_eq!(
        MmdError::InvalidData("bad index size").to_string(),
        "invalid PMX data: bad index size"
    );
    assert_eq!(
        MmdError::Io(io::Error::new(io::ErrorKind::NotFound, "missing pmx")).to_string(),
        "I/O error: missing pmx"
    );

    // Debug formatting distinguishes variants and payloads.
    assert_eq!(format!("{:?}", MmdError::BadMagic), "BadMagic");
    assert_eq!(
        format!("{:?}", MmdError::Truncated { at: "bones" }),
        "Truncated { at: \"bones\" }"
    );
    assert_eq!(
        format!("{:?}", MmdError::UnsupportedDeformType(4)),
        "UnsupportedDeformType(4)"
    );
    assert_eq!(
        format!("{:?}", MmdError::InvalidData("face index out of range")),
        "InvalidData(\"face index out of range\")"
    );
    assert_eq!(
        format!("{:?}", MmdError::BadVmdSignature),
        "BadVmdSignature"
    );

    // Only Io exposes a source; every other variant's source is None.
    let io_err = io::Error::new(io::ErrorKind::NotFound, "missing pmx");
    let e: MmdError = io_err.into();
    let source = e
        .source()
        .expect("Io variant must expose io::Error as source");
    let downcast = source
        .downcast_ref::<io::Error>()
        .expect("source must be io::Error");
    assert_eq!(downcast.kind(), io::ErrorKind::NotFound);
    assert_eq!(downcast.to_string(), "missing pmx");

    assert!(MmdError::BadMagic.source().is_none());
    assert!(MmdError::Truncated { at: "bones" }.source().is_none());
    assert!(MmdError::InvalidData("x").source().is_none());
    assert!(MmdError::UnsupportedVersion(3.0).source().is_none());
    assert!(MmdError::UnsupportedDeformType(5).source().is_none());
    assert!(MmdError::UnsupportedMorphType(7).source().is_none());
    assert!(MmdError::BadVmdSignature.source().is_none());
}

#[test]
fn bad_magic_via_from_bytes() {
    for magic in [b"PMD\x00", b"PMX!", b"pmx ", b"PXM "] {
        let mut buf = magic.to_vec();
        buf.extend_from_slice(&minimal_model()[4..]);
        match from_bytes(&buf) {
            Err(MmdError::BadMagic) => {}
            other => panic!("magic {magic:?} must yield BadMagic, got {other:?}"),
        }
    }
    assert_eq!(
        MmdError::BadMagic.to_string(),
        "bad PMX magic (expected \"PMX \")"
    );
}

#[test]
fn truncated_via_from_bytes() {
    // Empty input and inputs shorter than the 4-byte magic all truncate in the
    // header section.
    for bytes in [&[][..], b"P", b"PM", b"PMX"] {
        match from_bytes(bytes) {
            Err(MmdError::Truncated { at }) => assert_eq!(at, "header"),
            other => panic!("input {bytes:?} must truncate in header, got {other:?}"),
        }
    }
    assert_eq!(
        MmdError::Truncated { at: "header" }.to_string(),
        "truncated PMX data while reading header"
    );
}

#[test]
fn unsupported_version_via_from_bytes() {
    for version in [2.1f32, 1.0, 0.0, f32::NAN] {
        let mut buf = minimal_model();
        buf[4..8].copy_from_slice(&version.to_le_bytes());
        match from_bytes(&buf) {
            Err(MmdError::UnsupportedVersion(v)) => {
                assert_eq!(v.to_bits(), version.to_bits());
            }
            other => panic!("version {version} must be UnsupportedVersion, got {other:?}"),
        }
    }
    assert_eq!(
        MmdError::UnsupportedVersion(2.1).to_string(),
        "unsupported PMX version 2.1 (only 2.0 is supported)"
    );
}

#[test]
fn bad_vmd_signature_via_vmd_parse() {
    // 30 bytes with a valid-looking prefix but an unsupported version field.
    let mut sig = [0u8; 30];
    sig[..21].copy_from_slice(b"Vocaloid Motion Data ");
    sig[21..25].copy_from_slice(b"9999");
    assert!(matches!(
        VmdMotion::parse(&sig),
        Err(MmdError::BadVmdSignature)
    ));

    // Completely bogus 30-byte payload fails the UTF-8 version check.
    assert!(matches!(
        VmdMotion::parse(&[0u8; 30]),
        Err(MmdError::BadVmdSignature)
    ));

    // Shorter than the 30-byte signature truncates before the signature check.
    assert!(matches!(
        VmdMotion::parse(b"Vocaloid Motion Data 0002"),
        Err(MmdError::Truncated { .. })
    ));

    assert_eq!(
        MmdError::BadVmdSignature.to_string(),
        "bad VMD signature (expected \"Vocaloid Motion Data 0002\")"
    );
    assert_eq!(
        format!("{:?}", MmdError::BadVmdSignature),
        "BadVmdSignature"
    );
}

#[test]
fn io_variant_from_missing_file_exposes_source() {
    let e = MmdModel::from_path("/no/such/file.pmx").expect_err("missing file must error");
    match e {
        MmdError::Io(_) => {}
        other => panic!("missing file must yield Io, got {other:?}"),
    }
    let source = e
        .source()
        .expect("Io variant must expose io::Error as source");
    let downcast = source
        .downcast_ref::<io::Error>()
        .expect("source must be io::Error");
    assert_eq!(downcast.kind(), io::ErrorKind::NotFound);
    assert_eq!(
        MmdError::Io(io::Error::new(io::ErrorKind::NotFound, "missing pmx")).to_string(),
        "I/O error: missing pmx"
    );
}
