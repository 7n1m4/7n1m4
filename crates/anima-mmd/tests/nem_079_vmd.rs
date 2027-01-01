//! Deterministic integration tests for `anima_mmd::vmd` edge cases.
//!
//! All inputs are built in memory — no fixture files on disk — so every case
//! is hermetic and repeatable.

use anima_mmd::{MmdError, VmdMotion};

const SIGNATURE_PREFIX: &[u8] = b"Vocaloid Motion Data ";
const SIGNATURE_LEN: usize = 30;
const MODEL_NAME_LEN: usize = 20;
const BONE_NAME_LEN: usize = 15;
const BONE_KEY_LEN: usize = 15 + 4 + 12 + 16 + 64; // 111
const MORPH_KEY_LEN: usize = 15 + 4 + 4; // 23

/// Build the 30-byte signature + 20-byte model-name header (no counts yet).
fn header(version: &[u8; 4], model: &[u8]) -> Vec<u8> {
    let mut sig = [0u8; SIGNATURE_LEN];
    sig[..21].copy_from_slice(SIGNATURE_PREFIX);
    sig[21..25].copy_from_slice(version);
    let mut v = sig.to_vec();
    let mut mdl = [0u8; MODEL_NAME_LEN];
    mdl[..model.len()].copy_from_slice(model);
    v.extend_from_slice(&mdl);
    v
}

/// Append a u32 little-endian count.
fn count(n: u32) -> Vec<u8> {
    n.to_le_bytes().to_vec()
}

/// Build one complete 111-byte bone key record.
fn bone_key(name: &str, frame: u32, position: [f32; 3], rotation: [f32; 4]) -> Vec<u8> {
    let mut raw = [0u8; BONE_NAME_LEN];
    raw[..name.len()].copy_from_slice(name.as_bytes());
    let mut v = raw.to_vec();
    v.extend_from_slice(&frame.to_le_bytes());
    for f in position {
        v.extend_from_slice(&f.to_le_bytes());
    }
    for f in rotation {
        v.extend_from_slice(&f.to_le_bytes());
    }
    v.extend_from_slice(&[0u8; 64]);
    assert_eq!(v.len(), BONE_KEY_LEN);
    v
}

/// Build one complete 23-byte morph key record.
fn morph_key(name: &str, frame: u32, weight: f32) -> Vec<u8> {
    let mut raw = [0u8; BONE_NAME_LEN];
    raw[..name.len()].copy_from_slice(name.as_bytes());
    let mut v = raw.to_vec();
    v.extend_from_slice(&frame.to_le_bytes());
    v.extend_from_slice(&weight.to_le_bytes());
    assert_eq!(v.len(), MORPH_KEY_LEN);
    v
}

#[test]
fn empty_input_is_truncated_at_signature() {
    match VmdMotion::parse(&[]) {
        Err(MmdError::Truncated { at }) => assert_eq!(at, "vmd-signature"),
        other => panic!("expected Truncated, got {:?}", other.map(|_| "Ok")),
    }
}

#[test]
fn invalid_vmd_header_signature_is_bad_vmd_signature() {
    // Wrong prefix byte.
    let mut v = header(b"0002", b"Miku");
    v[0] = b'X';
    v.extend_from_slice(&count(0));
    v.extend_from_slice(&count(0));
    v.extend_from_slice(&count(0));
    assert!(matches!(
        VmdMotion::parse(&v),
        Err(MmdError::BadVmdSignature)
    ));

    // Unsupported version digits.
    let mut v = header(b"0003", b"Miku");
    v.extend_from_slice(&count(0));
    v.extend_from_slice(&count(0));
    v.extend_from_slice(&count(0));
    assert!(matches!(
        VmdMotion::parse(&v),
        Err(MmdError::BadVmdSignature)
    ));

    // Non-UTF8 version bytes.
    let mut v = header(b"\xff\xfe\xfd\xfc", b"Miku");
    v.extend_from_slice(&count(0));
    v.extend_from_slice(&count(0));
    v.extend_from_slice(&count(0));
    assert!(matches!(
        VmdMotion::parse(&v),
        Err(MmdError::BadVmdSignature)
    ));
}

#[test]
fn truncated_bone_key_body_reports_bone_section() {
    let mut v = header(b"0002", b"Miku");
    v.extend_from_slice(&count(1)); // one bone key promised
    v.extend_from_slice(b"cen"); // partial 15-byte name, then EOF
    match VmdMotion::parse(&v) {
        Err(MmdError::Truncated { at }) => assert_eq!(at, "vmd-bone-keys"),
        other => panic!("expected Truncated, got {:?}", other.map(|_| "Ok")),
    }
}

#[test]
fn truncated_morph_key_body_reports_morph_section() {
    let mut v = header(b"0002", b"Miku");
    v.extend_from_slice(&count(0)); // no bones
    v.extend_from_slice(&count(1)); // one morph key promised
    v.extend_from_slice(b"smi"); // partial 15-byte name, then EOF
    match VmdMotion::parse(&v) {
        Err(MmdError::Truncated { at }) => assert_eq!(at, "vmd-morph-keys"),
        other => panic!("expected Truncated, got {:?}", other.map(|_| "Ok")),
    }
}

#[test]
fn minimal_valid_vmd_with_zero_keyframes() {
    let mut v = header(b"0002", b"Miku");
    v.extend_from_slice(&count(0)); // bones
    v.extend_from_slice(&count(0)); // morphs
    v.extend_from_slice(&count(0)); // cameras
    let m = VmdMotion::parse(&v).expect("minimal valid VMD parses");
    assert_eq!(m.signature, "Vocaloid Motion Data 0002");
    assert!(!m.legacy_signature);
    assert_eq!(m.model_name, "Miku");
    assert_eq!(&m.model_name_raw[..4], b"Miku");
    assert!(m.model_name_raw[4..].iter().all(|&b| b == 0));
    assert!(m.bones.is_empty());
    assert!(m.morphs.is_empty());
    assert_eq!((m.camera_count, m.light_count, m.shadow_count), (0, 0, 0));
    assert_eq!(m.trailing_bytes, 0);
}

#[test]
fn minimal_valid_vmd_with_one_bone_and_one_morph_keyframe() {
    let mut v = header(b"0002", b"Miku");
    v.extend_from_slice(&count(1)); // bones
    v.extend_from_slice(&bone_key(
        "center",
        42,
        [1.0, -2.0, 3.5],
        [0.0, 0.0, 0.0, 1.0],
    ));
    v.extend_from_slice(&count(1)); // morphs
    v.extend_from_slice(&morph_key("smile", 7, 0.25));
    v.extend_from_slice(&count(0)); // cameras
    let m = VmdMotion::parse(&v).expect("parses");
    assert_eq!(m.bones.len(), 1);
    let b = &m.bones[0];
    assert_eq!(b.name, "center");
    assert_eq!(&b.name_raw[..6], b"center");
    assert_eq!(b.frame, 42);
    assert_eq!(b.position, [1.0, -2.0, 3.5]);
    assert_eq!(b.rotation, [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(b.interpolation, [0u8; 64]);
    assert_eq!(m.morphs.len(), 1);
    assert_eq!(m.morphs[0].name, "smile");
    assert_eq!(m.morphs[0].frame, 7);
    assert_eq!(m.morphs[0].weight, 0.25);
}
