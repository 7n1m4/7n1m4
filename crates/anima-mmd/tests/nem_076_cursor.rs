//! Deterministic integration tests for `anima_mmd` cursor edge cases,
//! exercised only through the exact public exports [`from_bytes`] and
//! [`VmdMotion::parse`] — [`Cursor`] is `pub(crate)` and is not tested
//! directly here.
//!
//! Every buffer is built byte-by-byte in memory; no fixture files on disk,
//! so every case is hermetic and repeatable.

use anima_mmd::{from_bytes, MmdError, PmxEncoding, VmdMotion};

const PMX: &[u8; 4] = b"PMX ";
const VMD_SIG_PREFIX: &[u8; 21] = b"Vocaloid Motion Data ";

/// PMX header: magic + version 2.0 + header_size + encoding +
/// additional_uv + 6 index-size bytes.
fn pmx_header(encoding: u8, index_size: u8) -> Vec<u8> {
    let mut b = PMX.to_vec();
    b.extend_from_slice(&2.0f32.to_le_bytes());
    b.push(8); // header_size (ignored by parser)
    b.push(encoding);
    b.push(0); // additional_uv
    for _ in 0..6 {
        b.push(index_size);
    }
    b
}

/// A length-prefixed PMX string: i32 byte length + raw bytes.
fn pmx_string(len: i32, raw: &[u8]) -> Vec<u8> {
    let mut b = len.to_le_bytes().to_vec();
    b.extend_from_slice(raw);
    b
}

/// Four empty length-prefixed strings (name, name_global, comment,
/// comment_global).
fn pmx_empty_strings() -> Vec<u8> {
    let mut b = Vec::new();
    for _ in 0..4 {
        b.extend_from_slice(&0i32.to_le_bytes());
    }
    b
}

/// Six zero u32 section counts (vertices, faces, textures, materials,
/// bones, morphs).
fn pmx_zero_section_counts() -> Vec<u8> {
    let mut b = Vec::new();
    for _ in 0..6 {
        b.extend_from_slice(&0u32.to_le_bytes());
    }
    b
}

/// VMD header: 30-byte signature + 20-byte model name.
fn vmd_header(version: &[u8; 4], model: &[u8]) -> Vec<u8> {
    let mut sig = [0u8; 30];
    sig[..21].copy_from_slice(VMD_SIG_PREFIX);
    sig[21..25].copy_from_slice(version);
    let mut v = sig.to_vec();
    let mut mdl = [0u8; 20];
    mdl[..model.len()].copy_from_slice(model);
    v.extend_from_slice(&mdl);
    v
}

/// A u32 little-endian count.
fn vmd_count(n: u32) -> Vec<u8> {
    n.to_le_bytes().to_vec()
}

#[test]
fn truncated_pmx_reports_section_and_never_panics() {
    // Truncated inside the magic (header section).
    assert!(matches!(
        from_bytes(&[]).unwrap_err(),
        MmdError::Truncated { at: "header" }
    ));
    assert!(matches!(
        from_bytes(b"PM").unwrap_err(),
        MmdError::Truncated { at: "header" }
    ));

    // Valid header, then the first name string's i32 length prefix is cut
    // off (names section). No panic on untrusted input.
    let mut b = pmx_header(1, 4);
    b.extend_from_slice(&[1, 0, 0]); // incomplete i32 length prefix
    assert!(matches!(
        from_bytes(&b).unwrap_err(),
        MmdError::Truncated { at: "names" }
    ));

    // Header + four empty strings, then the vertex-count u32 is cut off
    // (vertices section).
    let mut b = pmx_header(1, 4);
    b.extend_from_slice(&pmx_empty_strings());
    b.extend_from_slice(&[1, 2]); // incomplete u32
    assert!(matches!(
        from_bytes(&b).unwrap_err(),
        MmdError::Truncated { at: "vertices" }
    ));

    // Declared string byte length exceeds the remaining bytes: the
    // remaining-bytes guard in `Cursor::string` fires (names section).
    let mut b = pmx_header(1, 4);
    b.extend_from_slice(&pmx_string(0, &[])); // name = ""
    b.extend_from_slice(&100i32.to_le_bytes()); // claims 100 bytes
    b.extend_from_slice(b"ab"); // only 2 actually present
    assert!(matches!(
        from_bytes(&b).unwrap_err(),
        MmdError::Truncated { at: "names" }
    ));
}

#[test]
fn little_endian_scalars_round_trip_through_from_bytes() {
    // One BDEF1 vertex at a known position, plus one degenerate triangle,
    // all multi-byte fields stored little-endian.
    let mut buf = pmx_header(1, 4);
    buf.extend_from_slice(&pmx_empty_strings());

    // 1 vertex.
    buf.extend_from_slice(&1u32.to_le_bytes());
    // position = [1.5, -2.25, 3.125]
    buf.extend_from_slice(&1.5f32.to_le_bytes());
    buf.extend_from_slice(&(-2.25f32).to_le_bytes());
    buf.extend_from_slice(&3.125f32.to_le_bytes());
    // normal = [0.0, 1.0, 0.0]
    buf.extend_from_slice(&0.0f32.to_le_bytes());
    buf.extend_from_slice(&1.0f32.to_le_bytes());
    buf.extend_from_slice(&0.0f32.to_le_bytes());
    // uv = [0.25, 0.75]
    buf.extend_from_slice(&0.25f32.to_le_bytes());
    buf.extend_from_slice(&0.75f32.to_le_bytes());
    // BDEF1 (type 0), bone index 0 (u32 LE), edge factor 1.0
    buf.push(0);
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&1.0f32.to_le_bytes());

    // 1 triangle = 3 unsigned u32 indices, all referencing vertex 0.
    buf.extend_from_slice(&3u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    // Textures, materials, bones, morphs: all zero.
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    let model = from_bytes(&buf).expect("minimal PMX with a vertex must parse");
    assert_eq!(model.version, 2.0);
    assert_eq!(model.vertices.len(), 1);
    let v = &model.vertices[0];
    assert_eq!(v.position, [1.5, -2.25, 3.125]);
    assert_eq!(v.normal, [0.0, 1.0, 0.0]);
    assert_eq!(v.uv, [0.25, 0.75]);
    assert_eq!(v.edge_factor, 1.0);
    assert_eq!(model.faces, vec![[0, 0, 0]]);
}

#[test]
fn utf16le_strings_decode_japanese() {
    // encoding = 0 (UTF-16LE). "テスト" in UTF-16LE: C6 30 B9 30 C8 30.
    let name = "テスト";
    let name_raw: Vec<u8> = name.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    let mut buf = pmx_header(0, 4);
    buf.extend_from_slice(&pmx_string(name_raw.len() as i32, &name_raw));
    for _ in 0..3 {
        buf.extend_from_slice(&0i32.to_le_bytes());
    }
    buf.extend_from_slice(&pmx_zero_section_counts());

    let model = from_bytes(&buf).expect("UTF-16LE PMX must parse");
    assert_eq!(model.encoding, PmxEncoding::Utf16Le);
    assert_eq!(model.name, name);
    assert!(model.name_global.is_empty());
    assert!(model.comment.is_empty());
    assert!(model.comment_global.is_empty());
}

#[test]
fn utf8_strings_decode_with_cp932_fallback() {
    // Valid UTF-8: "あ" = E3 81 82.
    let mut buf = pmx_header(1, 4);
    let a_utf8 = "あ".as_bytes();
    buf.extend_from_slice(&pmx_string(a_utf8.len() as i32, a_utf8));
    for _ in 0..3 {
        buf.extend_from_slice(&0i32.to_le_bytes());
    }
    buf.extend_from_slice(&pmx_zero_section_counts());
    let model = from_bytes(&buf).expect("UTF-8 PMX must parse");
    assert_eq!(model.encoding, PmxEncoding::Utf8);
    assert_eq!(model.name, "あ");

    // CP932 bytes [0x82, 0xA0] mislabeled as UTF-8: the decoder falls back
    // to SHIFT_JIS and yields "あ" instead of erroring.
    let mut buf = pmx_header(1, 4);
    buf.extend_from_slice(&pmx_string(2, &[0x82, 0xA0]));
    for _ in 0..3 {
        buf.extend_from_slice(&0i32.to_le_bytes());
    }
    buf.extend_from_slice(&pmx_zero_section_counts());
    let model = from_bytes(&buf).expect("CP932-as-UTF-8 must fall back");
    assert_eq!(model.name, "あ");
}

#[test]
fn vmd_trailing_bytes_and_section_counts() {
    // Header + zero bones/morphs/cameras + 2 lights + 1 shadow + 13 opaque
    // trailing (IK-section) bytes.
    let mut v = vmd_header(b"0002", b"Miku");
    v.extend_from_slice(&vmd_count(0)); // bones
    v.extend_from_slice(&vmd_count(0)); // morphs
    v.extend_from_slice(&vmd_count(0)); // cameras
                                        // 2 light records, 20 bytes each (count first, then records).
    v.extend_from_slice(&vmd_count(2));
    for _ in 0..2 {
        v.extend_from_slice(&[0u8; 20]);
    }
    // 1 shadow record (count first, then record).
    v.extend_from_slice(&vmd_count(1));
    v.extend_from_slice(&[0u8; 9]);
    // Trailing IK section: 13 opaque bytes never interpreted.
    v.extend_from_slice(&[0xAA; 13]);

    let m = VmdMotion::parse(&v).expect("VMD with counts must parse");
    assert_eq!(m.signature, "Vocaloid Motion Data 0002");
    assert!(!m.legacy_signature);
    assert_eq!(m.model_name, "Miku");
    assert_eq!((m.camera_count, m.light_count, m.shadow_count), (0, 2, 1));
    // remaining-bytes check: everything past the shadow section is counted.
    assert_eq!(m.trailing_bytes, 13);
}

#[test]
fn vmd_truncated_sections_report_section_names() {
    // Empty input truncates at the signature.
    assert!(matches!(
        VmdMotion::parse(&[]).unwrap_err(),
        MmdError::Truncated {
            at: "vmd-signature"
        }
    ));
    // 29 of the 30 signature bytes: still truncated at the signature.
    assert!(matches!(
        VmdMotion::parse(&vmd_header(b"0002", b"Miku")[..29]).unwrap_err(),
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

    // Bone count declared (1) but the 15-byte bone name body is cut off to
    // 3 bytes, then EOF.
    let mut v = vmd_header(b"0002", b"Miku");
    v.extend_from_slice(&vmd_count(1));
    v.extend_from_slice(b"cen"); // partial 15-byte name
    assert!(matches!(
        VmdMotion::parse(&v).unwrap_err(),
        MmdError::Truncated {
            at: "vmd-bone-keys"
        }
    ));
}
