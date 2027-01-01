// SPDX-License-Identifier: MIT

//! Deterministic integration tests for `anima_mmd` cursor bounds, truncated
//! and corrupt PMX/VMD rejection, and [`MmdError`] display invariants.
//!
//! Only the public exports [`anima_mmd::from_bytes`] and
//! [`anima_mmd::VmdMotion::parse`] are exercised — `Cursor` is `pub(crate)`.
//! Every buffer is built byte-by-byte in memory; no fixture files are read,
//! so all cases are hermetic and repeatable.

use anima_mmd::{
    from_bytes, MmdError, PmxEncoding, VmdMotion, MAX_ADDITIONAL_UV, MAX_BONES, MAX_FACE_INDICES,
    MAX_TEXTURES, MAX_VERTICES, MAX_VMD_BONE_KEYS,
};

/// PMX 2.0 fixed header (magic, version, header_size, encoding,
/// additional_uv, six index-size bytes). All index sizes default to 4.
fn pmx_header(encoding: u8, additional_uv: u8) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(b"PMX ");
    b.extend_from_slice(&2.0f32.to_le_bytes());
    b.push(8); // header_size (ignored by parser)
    b.push(encoding);
    b.push(additional_uv);
    b.extend(std::iter::repeat_n(4, 6));
    b
}

/// Header + four empty length-prefixed strings + six zero section counts:
/// one valid zero-section model.
fn minimal_model() -> Vec<u8> {
    let mut b = pmx_header(1, 0);
    for _ in 0..4 {
        b.extend_from_slice(&0i32.to_le_bytes());
    }
    for _ in 0..6 {
        b.extend_from_slice(&0u32.to_le_bytes());
    }
    b
}

/// Header + four empty strings (names/section layout only, no section
/// counts): the buffer stops right before the vertex-count u32.
fn header_with_empty_strings() -> Vec<u8> {
    let mut b = pmx_header(1, 0);
    for _ in 0..4 {
        b.extend_from_slice(&0i32.to_le_bytes());
    }
    b
}

/// One complete vertex record: position/normal/uv (8 f32), BDEF1 bone 0
/// (i32), edge factor 1.0 (f32). 41 bytes.
fn one_vertex_bdef1() -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&[0.0f32; 8].map(f32::to_le_bytes).concat());
    b.push(0); // deform type BDEF1
    b.extend_from_slice(&0i32.to_le_bytes()); // bone index
    b.extend_from_slice(&1.0f32.to_le_bytes()); // edge factor
    b
}

/// A length-prefixed PMX string: i32 byte length + raw bytes.
fn pmx_string(raw: &[u8]) -> Vec<u8> {
    let mut b = (raw.len() as i32).to_le_bytes().to_vec();
    b.extend_from_slice(raw);
    b
}

/// VMD header: 30-byte signature + 20-byte NUL-padded model name.
fn vmd_header(version: &[u8; 4], model: &[u8]) -> Vec<u8> {
    let mut sig = [0u8; 30];
    sig[..21].copy_from_slice(b"Vocaloid Motion Data ");
    sig[21..25].copy_from_slice(version);
    let mut mdl = [0u8; 20];
    mdl[..model.len()].copy_from_slice(model);
    sig.into_iter().chain(mdl).collect()
}

/// The exact error `from_bytes` produced, for reuse across assertions.
fn perr(bytes: &[u8]) -> MmdError {
    from_bytes(bytes).expect_err("corrupt input must be rejected")
}

#[test]
fn truncated_pmx_always_truncates_in_the_named_section() {
    // Empty and sub-magic inputs truncate in the header section.
    for bytes in [&[][..], b"P", b"PM", b"PMX "] {
        assert!(
            matches!(perr(bytes), MmdError::Truncated { at: "header" }),
            "input {bytes:?} must truncate in header"
        );
    }

    // Incomplete i32 length prefix for the first name string -> names.
    let mut b = pmx_header(1, 0);
    b.extend_from_slice(&[1, 0, 0]);
    assert!(matches!(perr(&b), MmdError::Truncated { at: "names" }));

    // Header + four empty strings + incomplete u32 vertex count -> vertices.
    let mut b = header_with_empty_strings();
    b.extend_from_slice(&[1, 2]);
    assert!(matches!(perr(&b), MmdError::Truncated { at: "vertices" }));

    // A complete vertex record, then the face-index count u32 is missing
    // entirely -> faces.
    let mut b = header_with_empty_strings();
    b.extend_from_slice(&1u32.to_le_bytes()); // one vertex
    b.extend_from_slice(&one_vertex_bdef1());
    assert!(matches!(perr(&b), MmdError::Truncated { at: "faces" }));

    // Declared string byte length exceeds the remaining bytes -> names.
    let mut b = pmx_header(1, 0);
    b.extend_from_slice(&pmx_string(b"")); // name = ""
    b.extend_from_slice(&100i32.to_le_bytes()); // claims 100 bytes
    b.extend_from_slice(b"ab"); // only 2 actually present
    assert!(matches!(perr(&b), MmdError::Truncated { at: "names" }));
}

#[test]
fn unsupported_pmx_header_values_are_rejected_loudly() {
    // Every non-`PMX ` magic is rejected before any other header field.
    for magic in [b"PMD\x00".as_slice(), b"PMX!", b"pmx ", b"PXM "] {
        let mut b = magic.to_vec();
        b.extend_from_slice(&minimal_model()[4..]);
        assert!(
            matches!(perr(&b), MmdError::BadMagic),
            "magic {magic:?} must be BadMagic"
        );
    }

    // A version other than 2.0 (including NaN, which never equals 2.0) is
    // rejected carrying the stored value.
    for version in [2.1f32, 1.0, 0.0, f32::NAN] {
        let mut b = minimal_model();
        b[4..8].copy_from_slice(&version.to_le_bytes());
        match perr(&b) {
            MmdError::UnsupportedVersion(v) => assert_eq!(v.to_bits(), version.to_bits()),
            other => panic!("version {version} must be UnsupportedVersion, got {other:?}"),
        }
    }

    // An encoding flag other than 0/1 is rejected as invalid data.
    let mut b = pmx_header(2, 0);
    for _ in 0..4 {
        b.extend_from_slice(&0i32.to_le_bytes());
    }
    for _ in 0..6 {
        b.extend_from_slice(&0u32.to_le_bytes());
    }
    match perr(&b) {
        MmdError::InvalidData(msg) => assert!(msg.contains("encoding"), "got {msg:?}"),
        other => panic!("encoding 2 must be InvalidData, got {other:?}"),
    }

    // An additional-UV count above the limit is rejected as invalid data.
    let mut b = pmx_header(1, MAX_ADDITIONAL_UV as u8 + 1);
    for _ in 0..4 {
        b.extend_from_slice(&0i32.to_le_bytes());
    }
    for _ in 0..6 {
        b.extend_from_slice(&0u32.to_le_bytes());
    }
    match perr(&b) {
        MmdError::InvalidData(msg) => assert!(msg.contains("UV"), "got {msg:?}"),
        other => panic!("additional_uv over limit must be InvalidData, got {other:?}"),
    }

    // An index size that is not 1, 2 or 4 is rejected as invalid data.
    let mut b = pmx_header(1, 0);
    b[13] = 3; // vertex-index-size byte
    for _ in 0..4 {
        b.extend_from_slice(&0i32.to_le_bytes());
    }
    for _ in 0..6 {
        b.extend_from_slice(&0u32.to_le_bytes());
    }
    match perr(&b) {
        MmdError::InvalidData(msg) => assert!(msg.contains("index size"), "got {msg:?}"),
        other => panic!("index size 3 must be InvalidData, got {other:?}"),
    }
}

#[test]
fn pmx_section_counts_over_limit_are_rejected_before_allocating() {
    // Section-count layout: header (17 bytes) + four length-prefixed empty
    // strings (16 bytes) then six u32 counts. Counts start at absolute
    // offset 33.
    let counts_start = pmx_header(1, 0).len() + 4 * 4;

    // A section count above the allocation cap is rejected as invalid data
    // before any element is read (so no allocation storm on hostile input).
    let mut b = minimal_model();
    let at = counts_start; // vertex-count u32
    b[at..at + 4].copy_from_slice(&((MAX_VERTICES as u32) + 1).to_le_bytes());
    match perr(&b) {
        MmdError::InvalidData(msg) => assert!(msg.contains("limit"), "got {msg:?}"),
        other => panic!("vertex count over limit must be InvalidData, got {other:?}"),
    }

    // Face-index, texture and bone counts over their caps are rejected the
    // same way. (Materials and morphs share MAX_MATERIALS, covered by bones.)
    for (limit, count_offset) in [(MAX_FACE_INDICES, 1), (MAX_TEXTURES, 2), (MAX_BONES, 4)] {
        let mut b = minimal_model();
        let at = counts_start + count_offset * 4;
        b[at..at + 4].copy_from_slice(&((limit as u32) + 1).to_le_bytes());
        match perr(&b) {
            MmdError::InvalidData(msg) => assert!(msg.contains("limit"), "got {msg:?}"),
            other => panic!("count over limit must be InvalidData, got {other:?}"),
        }
    }
}

#[test]
fn corrupt_pmx_faces_and_morphs_are_rejected() {
    // One vertex, one triangle. Face index count not a multiple of 3.
    let mut b = header_with_empty_strings();
    b.extend_from_slice(&1u32.to_le_bytes()); // one vertex
    b.extend_from_slice(&one_vertex_bdef1());
    b.extend_from_slice(&4u32.to_le_bytes()); // four face indices: not /3
    b.extend_from_slice(&[0u8; 16]);
    match perr(&b) {
        MmdError::InvalidData(msg) => {
            assert!(msg.contains("multiple of 3"), "got {msg:?}")
        }
        other => panic!("face count not /3 must be InvalidData, got {other:?}"),
    }

    // One vertex, one triangle referencing vertex 1 (out of range).
    let mut b = header_with_empty_strings();
    b.extend_from_slice(&1u32.to_le_bytes()); // one vertex
    b.extend_from_slice(&one_vertex_bdef1());
    b.extend_from_slice(&3u32.to_le_bytes()); // one triangle
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes()); // index 1 >= 1 vertex
    b.extend_from_slice(&0u32.to_le_bytes());
    match perr(&b) {
        MmdError::InvalidData(msg) => {
            assert!(msg.contains("face index out of range"), "got {msg:?}")
        }
        other => panic!("face index out of range must be InvalidData, got {other:?}"),
    }

    // A vertex morph referencing vertex 5 of a one-vertex model. The morph
    // offsets are bounds-checked against the decoded document after the whole
    // morphs section is read.
    let mut b = header_with_empty_strings();
    b.extend_from_slice(&1u32.to_le_bytes()); // one vertex
    b.extend_from_slice(&one_vertex_bdef1());
    b.extend_from_slice(&3u32.to_le_bytes()); // one triangle
    b.extend_from_slice(&[0u32; 3].map(u32::to_le_bytes).concat());
    b.extend_from_slice(&0u32.to_le_bytes()); // textures
    b.extend_from_slice(&0u32.to_le_bytes()); // materials
    b.extend_from_slice(&0u32.to_le_bytes()); // bones
    b.extend_from_slice(&1u32.to_le_bytes()); // one morph
    b.extend_from_slice(&pmx_string(b"")); // morph name
    b.extend_from_slice(&pmx_string(b"")); // morph name (global)
    b.push(0); // panel
    b.push(1); // morph type = vertex
    b.extend_from_slice(&1u32.to_le_bytes()); // one offset
    b.extend_from_slice(&5u32.to_le_bytes()); // vertex index 5 (out of range)
    b.extend_from_slice(&[0.0f32; 3].map(f32::to_le_bytes).concat()); // offset
    match perr(&b) {
        MmdError::InvalidData(msg) => {
            assert!(msg.contains("out-of-range vertex"), "got {msg:?}")
        }
        other => panic!("morph vertex out of range must be InvalidData, got {other:?}"),
    }

    // A group morph referencing a non-existent morph (index 7, none exist).
    let mut b = header_with_empty_strings();
    for _ in 0..5 {
        b.extend_from_slice(&0u32.to_le_bytes()); // vertices..bones all zero
    }
    b.extend_from_slice(&1u32.to_le_bytes()); // one morph
    b.extend_from_slice(&pmx_string(b"")); // morph name
    b.extend_from_slice(&pmx_string(b"")); // morph name (global)
    b.push(0); // panel
    b.push(0); // morph type = group
    b.extend_from_slice(&1u32.to_le_bytes()); // one offset
    b.extend_from_slice(&7i32.to_le_bytes()); // morph index 7 (out of range)
    b.extend_from_slice(&1.0f32.to_le_bytes()); // weight
    match perr(&b) {
        MmdError::InvalidData(msg) => {
            assert!(msg.contains("out-of-range morph"), "got {msg:?}")
        }
        other => panic!("group morph out of range must be InvalidData, got {other:?}"),
    }
}

#[test]
fn unsupported_pmx_morph_and_deform_types_are_rejected() {
    // A vertex record with deform type 9 (not BDEF1/2/4/SDEF) is rejected.
    // The type byte is checked before any deform payload is read, so the
    // buffer ends right after it.
    let mut b = header_with_empty_strings();
    b.extend_from_slice(&1u32.to_le_bytes()); // one vertex
    b.extend_from_slice(&[0.0f32; 8].map(f32::to_le_bytes).concat()); // pos/normal/uv
    b.push(9); // deform type 9
    match perr(&b) {
        MmdError::UnsupportedDeformType(t) => assert_eq!(t, 9),
        other => panic!("deform 9 must be UnsupportedDeformType, got {other:?}"),
    }

    // A morph with type 255 (outside the decoded 0..=8 range) is rejected.
    // The unsupported-type error fires while decoding the first offset, so
    // one offset entry is declared.
    let mut b = header_with_empty_strings();
    for _ in 0..6 {
        b.extend_from_slice(&0u32.to_le_bytes()); // all section counts zero
    }
    // Overwrite the morph count (sixth zero count, offset 5) to 1, then
    // append a morph.
    let morph_count_at = pmx_header(1, 0).len() + 4 * 4 + 5 * 4;
    b.splice(morph_count_at..morph_count_at + 4, 1u32.to_le_bytes());
    b.extend_from_slice(&pmx_string(b"")); // morph name
    b.extend_from_slice(&pmx_string(b"")); // morph name (global)
    b.push(0); // panel
    b.push(255); // morph type 255
    b.extend_from_slice(&1u32.to_le_bytes()); // one offset (triggers the type check)
    match perr(&b) {
        MmdError::UnsupportedMorphType(t) => assert_eq!(t, 255),
        other => panic!("morph type 255 must be UnsupportedMorphType, got {other:?}"),
    }
}

#[test]
fn corrupt_vmd_is_rejected_with_typed_errors() {
    // Empty and short signatures truncate in vmd-signature.
    assert!(matches!(
        VmdMotion::parse(&[]).unwrap_err(),
        MmdError::Truncated {
            at: "vmd-signature"
        }
    ));
    let mut short = vmd_header(b"0002", b"Miku");
    short.truncate(29);
    assert!(matches!(
        VmdMotion::parse(&short).unwrap_err(),
        MmdError::Truncated {
            at: "vmd-signature"
        }
    ));

    // Signature present but the 20-byte model name is missing entirely.
    let mut v = vmd_header(b"0002", b"Miku");
    v.truncate(30);
    assert!(matches!(
        VmdMotion::parse(&v).unwrap_err(),
        MmdError::Truncated {
            at: "vmd-model-name"
        }
    ));

    // A bogus prefix and an unsupported version field are BadVmdSignature.
    let mut bad_prefix = vmd_header(b"0002", b"Miku");
    bad_prefix[..4].copy_from_slice(b"XXXX");
    assert!(matches!(
        VmdMotion::parse(&bad_prefix),
        Err(MmdError::BadVmdSignature)
    ));
    let mut bad_version = vmd_header(b"0002", b"Miku");
    bad_version[21..25].copy_from_slice(b"9999");
    assert!(matches!(
        VmdMotion::parse(&bad_version),
        Err(MmdError::BadVmdSignature)
    ));

    // A declared bone count above the cap is rejected before allocating.
    let mut v = vmd_header(b"0002", b"Miku");
    v.extend_from_slice(&((MAX_VMD_BONE_KEYS as u32) + 1).to_le_bytes());
    match VmdMotion::parse(&v).unwrap_err() {
        MmdError::InvalidData(msg) => {
            assert!(msg.contains("bone-key count"), "got {msg:?}")
        }
        other => panic!("VMD bone count over limit must be InvalidData, got {other:?}"),
    }

    // A declared bone count present but a partial 15-byte name truncates in
    // vmd-bone-keys.
    let mut v = vmd_header(b"0002", b"Miku");
    v.extend_from_slice(&1u32.to_le_bytes());
    v.extend_from_slice(b"cen"); // partial 15-byte name
    assert!(matches!(
        VmdMotion::parse(&v).unwrap_err(),
        MmdError::Truncated {
            at: "vmd-bone-keys"
        }
    ));
}

#[test]
fn valid_vmd_round_trips_and_reports_section_counts() {
    // Header + one bone key + zero morphs/cameras + 2 lights + 1 shadow +
    // 13 opaque trailing (IK-section) bytes.
    let mut v = vmd_header(b"0002", b"Miku");
    v.extend_from_slice(&1u32.to_le_bytes()); // one bone key
    let mut name = [0u8; 15];
    name[..6].copy_from_slice(b"center");
    v.extend_from_slice(&name);
    v.extend_from_slice(&5u32.to_le_bytes()); // frame
    v.extend_from_slice(&[1.0f32, 2.0, 3.0].map(f32::to_le_bytes).concat()); // position
    v.extend_from_slice(&[0.0f32, 0.0, 0.0, 1.0].map(f32::to_le_bytes).concat()); // rotation
    v.extend_from_slice(&[7u8; 64]); // interpolation block
    v.extend_from_slice(&0u32.to_le_bytes()); // morph keys
    v.extend_from_slice(&0u32.to_le_bytes()); // cameras
    v.extend_from_slice(&2u32.to_le_bytes()); // lights
    for _ in 0..2 {
        v.extend_from_slice(&[0u8; 20]); // light record
    }
    v.extend_from_slice(&1u32.to_le_bytes()); // shadows
    v.extend_from_slice(&[0u8; 9]); // shadow record
    v.extend_from_slice(&[0xAA; 13]); // trailing IK section

    let m = VmdMotion::parse(&v).expect("VMD with counts must parse");
    assert_eq!(m.signature, "Vocaloid Motion Data 0002");
    assert!(!m.legacy_signature);
    assert_eq!(m.model_name, "Miku");
    assert_eq!(m.bones.len(), 1);
    assert_eq!(m.bones[0].name, "center");
    assert_eq!(m.bones[0].frame, 5);
    assert_eq!(m.bones[0].position, [1.0, 2.0, 3.0]);
    assert!(m.morphs.is_empty());
    assert_eq!((m.camera_count, m.light_count, m.shadow_count), (0, 2, 1));
    assert_eq!(m.trailing_bytes, 13);
}

#[test]
fn legacy_vmd_signature_parses_and_is_flagged_legacy() {
    // 0000 is a tolerated legacy signature (56-byte camera record size).
    let mut v = vmd_header(b"0000", b"Miku");
    v.extend_from_slice(&0u32.to_le_bytes()); // bones
    v.extend_from_slice(&0u32.to_le_bytes()); // morphs
    v.extend_from_slice(&0u32.to_le_bytes()); // cameras
    v.extend_from_slice(&0u32.to_le_bytes()); // lights
    v.extend_from_slice(&0u32.to_le_bytes()); // shadows

    let m = VmdMotion::parse(&v).expect("legacy VMD must parse");
    assert_eq!(m.signature, "Vocaloid Motion Data 0000");
    assert!(m.legacy_signature);
    assert_eq!(m.model_name, "Miku");
}

#[test]
fn mmd_error_display_and_debug_carry_the_payload() {
    // Display formatting embeds the offending value/section.
    assert_eq!(
        MmdError::Truncated { at: "vertices" }.to_string(),
        "truncated PMX data while reading vertices"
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
}

#[test]
fn display_error_matches_the_error_returned_by_the_parser() {
    // A truncated buffer's Display string names the exact section the parser
    // reports, and the payload survives Debug formatting.
    let mut b = header_with_empty_strings();
    b.extend_from_slice(&[1, 2]); // incomplete u32 vertex count
    let e = perr(&b);
    assert_eq!(e.to_string(), "truncated PMX data while reading vertices");
    assert_eq!(format!("{:?}", e), "Truncated { at: \"vertices\" }");

    // An out-of-range face index's Display/Debug carry the stored message.
    let mut b = header_with_empty_strings();
    b.extend_from_slice(&1u32.to_le_bytes()); // one vertex
    b.extend_from_slice(&one_vertex_bdef1());
    b.extend_from_slice(&3u32.to_le_bytes()); // one triangle
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&9u32.to_le_bytes()); // index 9 >= 1 vertex
    b.extend_from_slice(&0u32.to_le_bytes());
    // The face loop runs before the textures/materials sections, so the
    // trailing zeros are never read.
    let e = perr(&b);
    match &e {
        MmdError::InvalidData(msg) => assert_eq!(*msg, "face index out of range"),
        other => panic!("expected InvalidData, got {other:?}"),
    }
    assert_eq!(e.to_string(), "invalid PMX data: face index out of range");
}

#[test]
fn valid_pmx_section_counts_round_trip() {
    // A model with one vertex, one triangle and one bone round-trips through
    // the public parser (proves the rejection paths above are the only ones).
    let mut b = pmx_header(1, 0);
    b.extend_from_slice(&pmx_string(b"Miku"));
    b.extend_from_slice(&pmx_string(b""));
    b.extend_from_slice(&pmx_string(b""));
    b.extend_from_slice(&pmx_string(b""));

    // One vertex at a known position with BDEF1 bone 0.
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&1.5f32.to_le_bytes());
    b.extend_from_slice(&(-2.25f32).to_le_bytes());
    b.extend_from_slice(&3.125f32.to_le_bytes());
    b.extend_from_slice(&0.0f32.to_le_bytes());
    b.extend_from_slice(&1.0f32.to_le_bytes());
    b.extend_from_slice(&0.0f32.to_le_bytes());
    b.extend_from_slice(&0.25f32.to_le_bytes());
    b.extend_from_slice(&0.75f32.to_le_bytes());
    b.push(0); // BDEF1
    b.extend_from_slice(&0i32.to_le_bytes()); // bone index
    b.extend_from_slice(&1.0f32.to_le_bytes()); // edge factor

    // One triangle referencing vertex 0.
    b.extend_from_slice(&3u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());

    b.extend_from_slice(&0u32.to_le_bytes()); // textures
    b.extend_from_slice(&0u32.to_le_bytes()); // materials

    // One bone (name + position + parent/layer/flags/tail-offset).
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&pmx_string(b"root"));
    b.extend_from_slice(&pmx_string(b""));
    b.extend_from_slice(&[0.0f32; 3].map(f32::to_le_bytes).concat()); // position
    b.extend_from_slice(&(-1i32).to_le_bytes()); // parent index (-1 = root)
    b.extend_from_slice(&0i32.to_le_bytes()); // layer
    b.extend_from_slice(&0u16.to_le_bytes()); // flags (no TAIL_INDEX)
    b.extend_from_slice(&[0.0f32; 3].map(f32::to_le_bytes).concat()); // tail offset

    b.extend_from_slice(&0u32.to_le_bytes()); // morphs

    let model = from_bytes(&b).expect("valid PMX with sections must parse");
    assert_eq!(model.version, 2.0);
    assert_eq!(model.encoding, PmxEncoding::Utf8);
    assert_eq!(model.name, "Miku");
    assert_eq!(model.vertices.len(), 1);
    assert_eq!(model.vertices[0].position, [1.5, -2.25, 3.125]);
    assert_eq!(model.faces, vec![[0, 0, 0]]);
    assert_eq!(model.bones.len(), 1);
    assert_eq!(model.bones[0].name, "root");
    assert_eq!(model.bones[0].parent_index, -1);
    assert!(model.morphs.is_empty());
}
