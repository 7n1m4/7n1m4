// SPDX-License-Identifier: MIT

//! VMD (Vocaloid Motion Data) reader.
//!
//! Layout (all little-endian; verified against all 14 `.vmd` files vendored in
//! this repo **and** against three-stdlib's `mmdparser.js`, which is what
//! AIRI's Vue stage actually runs):
//!
//! ```text
//! 30-byte NUL-padded signature  "Vocaloid Motion Data 0002"
//! 20-byte NUL-padded model name (CP932 / Shift-JIS on the wire, e.g. the
//!   model the motion was authored for; NUL-padded, not length-prefixed)
//! u32 bone-key count
//! per bone key: 15-byte name | u32 frame | 3×f32 position |
//!   4×f32 rotation (quaternion, as stored: x, y, z, w) | 64 bytes interpolation
//! u32 morph-key count
//! per morph key: 15-byte name | u32 frame | f32 weight
//! u32 camera-key count
//! per camera key: 61 bytes (u32 frame | f32 distance | 3×f32 target |
//!   3×f32 rotation | 24 bytes interpolation | u32 fov | u8 perspective)
//! u32 light-key count
//! per light key: 20 bytes (u32 frame | 3×f32 color | f32 intensity)
//! u32 shadow-key count
//! per shadow key: 9 bytes (u32 frame | u8 mode | f32 distance)
//! …any trailing bytes are the IK on/off section (see below) and are NOT parsed
//! ```
//!
//! Deliberate deviations from the design note, verified against the bytes:
//!
//! - **The 20-byte model-name field after the signature exists.** The design
//!   note describes only a 30-byte signature; real files (and three-stdlib)
//!   carry a 20-byte CP932 model name after it. Without accounting for it,
//!   every repo VMD misparses by 20 bytes.
//! - **Camera records are 61 bytes, not 56.** three-stdlib reads
//!   frame+distance+position(12)+rotation(12)+interpolation(24)+fov(4)+
//!   perspective(1) = 61 B. The "56" in the design note drops fov+perspective.
//!   All 14 repo VMDs carry `camera_count == 0`, so this is verified against
//!   the vendored parser only, not against a file containing camera keys.
//! - **Signatures `0000`/`0001`** are accepted with [`VmdMotion::legacy_signature`]
//!   set and camera records skipped with the legacy 56-byte record size from
//!   the design note (unverified — no `0000`/`0001` file exists in-repo). The
//!   rest of the layout is identical.
//! - **The trailing IK on/off section is parsed and discarded, not decoded.**
//!   All 14 repo files carry, after light/shadow, a `u32` count (=2) followed by
//!   two batches of 21-byte records — `name(15) + frame(u32) + on/off(u8) +
//!   pad(u8)` — one batch per IK-toggle keyframe. The file stores **no record
//!   count anywhere** and there are no field boundaries between "disabled"
//!   records (whose frame bytes are uninitialized exporter garbage — `00 00 00 01`
//!   in healthy files, `0xFDFDFDFD` in two of them) and batch headers.
//!   Decoding it would require a heuristic that cannot be validated; the data
//!   is irrelevant to AIRI (IK runs kinematically from PMX). It is measured and
//!   reported as [`VmdMotion::trailing_bytes`], never interpreted.
//!
//! **Encoding:** names and model names are decoded as CP932 (Shift-JIS),
//! trimmed at the first NUL. The raw bytes remain available in `name_raw`
//! and `model_name_raw`.
//!
//! Nothing is validated semantically: quaternion norms, frame monotonicity and
//! bone-name resolution against a model are **not** checked (a VMD is
//! meaningless without its target model). Bounds checks still apply to every
//! read; `parse` never panics on untrusted input.

use std::path::Path;

use encoding_rs::SHIFT_JIS;

use crate::cursor::Cursor;
use crate::error::MmdError;

/// Maximum number of bone keys accepted (guards allocation on hostile input).
pub const MAX_VMD_BONE_KEYS: usize = 1_000_000;
/// Maximum number of morph keys accepted (guards allocation on hostile input).
pub const MAX_VMD_MORPH_KEYS: usize = 1_000_000;
/// Maximum number of camera keys accepted (guards allocation/skip on hostile input).
pub const MAX_VMD_CAMERA_KEYS: u32 = 100_000;
/// Maximum number of light keys accepted (guards allocation/skip on hostile input).
pub const MAX_VMD_LIGHT_KEYS: u32 = 100_000;
/// Maximum number of shadow keys accepted (guards allocation/skip on hostile input).
pub const MAX_VMD_SHADOW_KEYS: u32 = 100_000;

const SIGNATURE_LEN: usize = 30;
const SIGNATURE_PREFIX: &[u8; 21] = b"Vocaloid Motion Data ";
const MODEL_NAME_LEN: usize = 20;
const BONE_NAME_LEN: usize = 15;
const BONE_KEY_LEN: usize = 15 + 4 + 12 + 16 + 64; // 111
const MORPH_KEY_LEN: usize = 15 + 4 + 4; // 23
const CAMERA_RECORD_LEN_0002: usize = 61;
const CAMERA_RECORD_LEN_LEGACY: usize = 56; // 0000/0001, unverified
const LIGHT_RECORD_LEN: usize = 4 + 12 + 4; // 20
const SHADOW_RECORD_LEN: usize = 4 + 1 + 4; // 9

/// Decode a NUL-padded fixed-width CP932 (Shift-JIS) field, trimmed at the
/// first NUL.
fn decode_fixed(raw: &[u8]) -> String {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    SHIFT_JIS
        .decode_without_bom_handling(&raw[..end])
        .0
        .into_owned()
}

/// A single bone keyframe.
#[derive(Debug, Clone, PartialEq)]
pub struct VmdBoneKey {
    /// Bone name decoded from CP932 bytes.
    ///
    /// The raw CP932 bytes are preserved in [`VmdBoneKey::name_raw`].
    pub name: String,
    /// Raw 15-byte CP932 name field, exactly as stored (NUL-padded).
    pub name_raw: [u8; BONE_NAME_LEN],
    /// Frame index (30 frames per second in MMD).
    pub frame: u32,
    /// Object-space position.
    pub position: [f32; 3],
    /// Rotation quaternion, as stored (x, y, z, w).
    pub rotation: [f32; 4],
    /// Interpolation curves — 16 × 4 values (x/y moving bspline for x, y,
    /// rotation, and each of x/y/z/w position/rotation channels). Stored raw.
    pub interpolation: [u8; 64],
}

/// A single morph keyframe.
#[derive(Debug, Clone, PartialEq)]
pub struct VmdMorphKey {
    /// Morph name decoded from CP932 bytes (see [`VmdBoneKey::name`]).
    pub name: String,
    /// Raw 15-byte CP932 name field, exactly as stored (NUL-padded).
    pub name_raw: [u8; BONE_NAME_LEN],
    /// Frame index.
    pub frame: u32,
    /// Morph weight (0..=1 typical, not enforced).
    pub weight: f32,
}

/// A fully decoded VMD motion, limited to the sections AIRI consumes.
///
/// Camera and light sections are skipped over (they are motion for the
/// camera, not the model); their counts are stored. The trailing IK on/off
/// section is never interpreted — only its byte length is reported in
/// [`VmdMotion::trailing_bytes`].
#[derive(Debug, Clone, PartialEq)]
pub struct VmdMotion {
    /// The signature string as stored (e.g. `"Vocaloid Motion Data 0002"`).
    ///
    /// `"0000"`/`"0001"` signatures are tolerated (see
    /// [`VmdMotion::legacy_signature`]); anything else fails with
    /// [`MmdError::BadVmdSignature`].
    pub signature: String,
    /// `true` when the signature is not `0002` (parsed with the legacy
    /// 56-byte camera record size; unverified — no legacy file exists in-repo).
    pub legacy_signature: bool,
    /// Model name decoded from CP932 bytes (see [`VmdBoneKey::name`]).
    /// This is informational only — the motion is not bound to any model by
    /// this crate.
    pub model_name: String,
    /// Raw 20-byte CP932 model-name field, exactly as stored (NUL-padded).
    pub model_name_raw: [u8; MODEL_NAME_LEN],
    /// Bone keyframes in file order (not necessarily frame-sorted).
    pub bones: Vec<VmdBoneKey>,
    /// Morph keyframes in file order (not necessarily frame-sorted).
    pub morphs: Vec<VmdMorphKey>,
    /// Number of camera keyframes skipped (records are not decoded).
    pub camera_count: u32,
    /// Number of light keyframes skipped (records are not decoded).
    pub light_count: u32,
    /// Number of shadow keyframes skipped (records are not decoded).
    pub shadow_count: u32,
    /// Bytes after the light/shadow sections that were not interpreted (the
    /// IK on/off section, if present). Never decoded; counted only.
    ///
    /// `0` in every well-formed file that ends after the light/shadow
    /// sections. All 14 VMDs vendored in this repo carry a non-zero IK
    /// section here.
    pub trailing_bytes: usize,
}

impl VmdMotion {
    /// Parse a VMD buffer.
    ///
    /// # Errors
    ///
    /// See [`MmdError`]. Notably:
    ///
    /// - [`MmdError::BadVmdSignature`] when the 30-byte signature is not
    ///   `Vocaloid Motion Data 0000/0001/0002`,
    /// - [`MmdError::Truncated`] when the buffer ends early,
    /// - [`MmdError::InvalidData`] when a key count exceeds the allocation
    ///   limits or a skip would run past the end of the buffer.
    ///
    /// Never panics on untrusted input.
    pub fn parse(bytes: &[u8]) -> Result<Self, MmdError> {
        let mut cur = Cursor::new(bytes);

        cur.set_section("vmd-signature");
        let raw_sig = cur.take_bytes(SIGNATURE_LEN)?;
        let signature = decode_fixed(raw_sig);
        let version =
            std::str::from_utf8(&raw_sig[21..25]).map_err(|_| MmdError::BadVmdSignature)?;
        if &raw_sig[..21] != SIGNATURE_PREFIX {
            return Err(MmdError::BadVmdSignature);
        }
        match version {
            "0000" | "0001" | "0002" => {}
            _ => return Err(MmdError::BadVmdSignature),
        }
        let legacy_signature = version != "0002";

        cur.set_section("vmd-model-name");
        let raw_model: [u8; MODEL_NAME_LEN] = cur
            .take_bytes(MODEL_NAME_LEN)?
            .try_into()
            .expect("take_bytes returns exactly MODEL_NAME_LEN bytes");
        let model_name = decode_fixed(&raw_model);

        cur.set_section("vmd-bone-keys");
        let bone_count = cur.u32()? as usize;
        if bone_count > MAX_VMD_BONE_KEYS {
            return Err(MmdError::InvalidData("VMD bone-key count exceeds limit"));
        }
        let mut bones = Vec::with_capacity(bone_count);
        for _ in 0..bone_count {
            let raw_name: [u8; BONE_NAME_LEN] = cur
                .take_bytes(BONE_NAME_LEN)?
                .try_into()
                .expect("take_bytes returns exactly BONE_NAME_LEN bytes");
            let frame = cur.u32()?;
            let position = cur.f32_array::<3>()?;
            let rotation = cur.f32_array::<4>()?;
            let raw_interp = cur.take_bytes(64)?;
            let mut interpolation = [0_u8; 64];
            interpolation.copy_from_slice(raw_interp);
            bones.push(VmdBoneKey {
                name: decode_fixed(&raw_name),
                name_raw: raw_name,
                frame,
                position,
                rotation,
                interpolation,
            });
        }

        cur.set_section("vmd-morph-keys");
        let morph_count = cur.u32()? as usize;
        if morph_count > MAX_VMD_MORPH_KEYS {
            return Err(MmdError::InvalidData("VMD morph-key count exceeds limit"));
        }
        let mut morphs = Vec::with_capacity(morph_count);
        for _ in 0..morph_count {
            let raw_name: [u8; BONE_NAME_LEN] = cur
                .take_bytes(BONE_NAME_LEN)?
                .try_into()
                .expect("take_bytes returns exactly BONE_NAME_LEN bytes");
            let frame = cur.u32()?;
            let weight = cur.f32()?;
            morphs.push(VmdMorphKey {
                name: decode_fixed(&raw_name),
                name_raw: raw_name,
                frame,
                weight,
            });
        }

        // The motion sections below are all parsed and discarded — AIRI only
        // consumes bone/morph channels, and the camera/light/shadow records
        // exist for camera motion only.
        cur.set_section("vmd-cameras");
        let camera_count = cur.u32()?;
        if camera_count > MAX_VMD_CAMERA_KEYS {
            return Err(MmdError::InvalidData("VMD camera-key count exceeds limit"));
        }
        let camera_record_len = if legacy_signature {
            CAMERA_RECORD_LEN_LEGACY
        } else {
            CAMERA_RECORD_LEN_0002
        };
        cur.skip(camera_count as usize * camera_record_len)?;

        // Light and shadow sections are optional: files that end right after
        // the cameras (or that don't carry these sections at all) are valid.
        // A file that ends with 0..=7 trailing bytes carries no readable
        // counts, so those bytes are reported opaquely.
        let (mut light_count, mut shadow_count) = (0_u32, 0_u32);
        if cur.remaining() >= 8 {
            cur.set_section("vmd-lights");
            light_count = cur.u32()?;
            if light_count > MAX_VMD_LIGHT_KEYS {
                return Err(MmdError::InvalidData("VMD light-key count exceeds limit"));
            }
            cur.skip(light_count as usize * LIGHT_RECORD_LEN)?;

            cur.set_section("vmd-shadows");
            shadow_count = cur.u32()?;
            if shadow_count > MAX_VMD_SHADOW_KEYS {
                return Err(MmdError::InvalidData("VMD shadow-key count exceeds limit"));
            }
            cur.skip(shadow_count as usize * SHADOW_RECORD_LEN)?;
        }

        Ok(Self {
            signature,
            legacy_signature,
            model_name,
            model_name_raw: raw_model,
            bones,
            morphs,
            camera_count,
            light_count,
            shadow_count,
            trailing_bytes: cur.remaining(),
        })
    }

    /// Read and parse a `.vmd` file from disk.
    ///
    /// # Errors
    ///
    /// Returns [`MmdError::Io`] if the file cannot be read, otherwise any
    /// error [`VmdMotion::parse`] can produce.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, MmdError> {
        let bytes = std::fs::read(path)?;
        Self::parse(&bytes)
    }
}

// Exercise the constant sanity relationship in debug builds: the parsed
// sections must line up with the on-wire record sizes.
const _: () = {
    assert!(BONE_KEY_LEN == 111);
    assert!(MORPH_KEY_LEN == 23);
    assert!(CAMERA_RECORD_LEN_0002 == 61);
    assert!(LIGHT_RECORD_LEN == 20);
    assert!(SHADOW_RECORD_LEN == 9);
};

#[cfg(test)]
mod tdd_w130_tests {
    use super::*;

    fn header(version: &[u8; 4], model: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        let mut sig = [0u8; SIGNATURE_LEN];
        sig[..21].copy_from_slice(SIGNATURE_PREFIX);
        sig[21..25].copy_from_slice(version);
        v.extend_from_slice(&sig);
        let mut mdl = [0u8; MODEL_NAME_LEN];
        mdl[..model.len()].copy_from_slice(model);
        v.extend_from_slice(&mdl);
        v
    }

    fn push_u32(v: &mut Vec<u8>, n: u32) {
        v.extend_from_slice(&n.to_le_bytes());
    }

    /// Valid 0002 header + bone/morph/camera zero counts, nothing after.
    fn minimal() -> Vec<u8> {
        let mut v = header(b"0002", b"Miku");
        push_u32(&mut v, 0);
        push_u32(&mut v, 0);
        push_u32(&mut v, 0);
        v
    }

    #[test]
    fn empty_and_short_inputs_are_truncated_at_signature() {
        let short = minimal()[..29].to_vec();
        for bytes in [&[][..], &short[..]] {
            match VmdMotion::parse(bytes) {
                Err(MmdError::Truncated { at }) => assert_eq!(at, "vmd-signature"),
                other => panic!("expected Truncated, got {:?}", other.map(|_| "Ok")),
            }
        }
    }

    #[test]
    fn truncated_after_signature_reports_model_name_section() {
        let mut v = minimal()[..SIGNATURE_LEN].to_vec();
        v.truncate(SIGNATURE_LEN);
        match VmdMotion::parse(&v) {
            Err(MmdError::Truncated { at }) => assert_eq!(at, "vmd-model-name"),
            other => panic!("expected Truncated, got {:?}", other.map(|_| "Ok")),
        }
    }

    #[test]
    fn bad_prefix_unsupported_version_and_non_utf8_version_are_bad_signature() {
        // Wrong prefix.
        let mut v = minimal();
        v[0] = b'X';
        assert!(matches!(
            VmdMotion::parse(&v),
            Err(MmdError::BadVmdSignature)
        ));
        // Unsupported version digits.
        let mut v2 = minimal();
        v2[21..25].copy_from_slice(b"0003");
        assert!(matches!(
            VmdMotion::parse(&v2),
            Err(MmdError::BadVmdSignature)
        ));
        // Non-UTF8 version bytes.
        let mut v3 = minimal();
        v3[21..25].copy_from_slice(&[0xFF, 0xFE, 0xFD, 0xFC]);
        assert!(matches!(
            VmdMotion::parse(&v3),
            Err(MmdError::BadVmdSignature)
        ));
    }

    #[test]
    fn minimal_valid_header_parses_to_empty_sections() {
        let m = VmdMotion::parse(&minimal()).expect("minimal VMD parses");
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
    fn model_name_trims_at_first_nul_but_raw_is_preserved() {
        let mut v = header(b"0002", b"Ab\0ZZZZ");
        push_u32(&mut v, 0);
        push_u32(&mut v, 0);
        push_u32(&mut v, 0);
        let m = VmdMotion::parse(&v).expect("parses");
        assert_eq!(m.model_name, "Ab");
        assert_eq!(&m.model_name_raw[..6], b"Ab\0ZZZ");
    }

    #[test]
    fn decode_fixed_trims_at_nul_and_handles_no_nul_and_empty() {
        assert_eq!(decode_fixed(b"abc\0def"), "abc");
        assert_eq!(decode_fixed(b"abc"), "abc");
        assert_eq!(decode_fixed(b""), "");
        assert_eq!(decode_fixed(b"\0abc"), "");
        assert_eq!(decode_fixed(b"\0\0"), "");
        // Full-width field with no NUL at all.
        assert_eq!(decode_fixed(b"123456789012345"), "123456789012345");
    }

    #[test]
    fn bone_and_morph_keys_decode_all_fields() {
        let mut v = header(b"0002", b"Miku");
        push_u32(&mut v, 1); // bone count
        let mut name = [0u8; BONE_NAME_LEN];
        name[..6].copy_from_slice(b"center");
        v.extend_from_slice(&name);
        push_u32(&mut v, 42);
        for f in [1.0f32, -2.0, 3.5] {
            v.extend_from_slice(&f.to_le_bytes());
        }
        for f in [0.0f32, 0.0, 0.0, 1.0] {
            v.extend_from_slice(&f.to_le_bytes());
        }
        let interp: Vec<u8> = (0u8..64).collect();
        v.extend_from_slice(&interp);
        push_u32(&mut v, 1); // morph count
        let mut mname = [0u8; BONE_NAME_LEN];
        mname[..5].copy_from_slice(b"smile");
        v.extend_from_slice(&mname);
        push_u32(&mut v, 7);
        v.extend_from_slice(&0.25f32.to_le_bytes());
        push_u32(&mut v, 0); // camera
        let m = VmdMotion::parse(&v).expect("parses");
        assert_eq!(m.bones.len(), 1);
        let b = &m.bones[0];
        assert_eq!(b.name, "center");
        assert_eq!(&b.name_raw[..6], b"center");
        assert_eq!(b.frame, 42);
        assert_eq!(b.position, [1.0, -2.0, 3.5]);
        assert_eq!(b.rotation, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(&b.interpolation[..], interp.as_slice());
        assert_eq!(m.morphs.len(), 1);
        assert_eq!(m.morphs[0].name, "smile");
        assert_eq!(m.morphs[0].frame, 7);
        assert_eq!(m.morphs[0].weight, 0.25);
    }

    #[test]
    fn bone_count_over_limit_is_invalid_data_without_reading_keys() {
        let mut v = header(b"0002", b"Miku");
        push_u32(&mut v, (MAX_VMD_BONE_KEYS + 1) as u32);
        match VmdMotion::parse(&v) {
            Err(MmdError::InvalidData(msg)) => {
                assert_eq!(msg, "VMD bone-key count exceeds limit")
            }
            other => panic!("expected InvalidData, got {:?}", other.map(|_| "Ok")),
        }
    }

    #[test]
    fn morph_camera_light_and_shadow_counts_over_limit_are_invalid_data() {
        // Morph over limit (bone count 0 first).
        let mut v = header(b"0002", b"Miku");
        push_u32(&mut v, 0);
        push_u32(&mut v, (MAX_VMD_MORPH_KEYS + 1) as u32);
        assert!(matches!(
            VmdMotion::parse(&v),
            Err(MmdError::InvalidData("VMD morph-key count exceeds limit"))
        ));
        // Camera over limit.
        let mut v = header(b"0002", b"Miku");
        push_u32(&mut v, 0);
        push_u32(&mut v, 0);
        push_u32(&mut v, MAX_VMD_CAMERA_KEYS + 1);
        assert!(matches!(
            VmdMotion::parse(&v),
            Err(MmdError::InvalidData("VMD camera-key count exceeds limit"))
        ));
        // Light over limit: need >=8 bytes remaining to enter the block.
        let mut v = minimal();
        push_u32(&mut v, MAX_VMD_LIGHT_KEYS + 1);
        push_u32(&mut v, 0);
        assert!(matches!(
            VmdMotion::parse(&v),
            Err(MmdError::InvalidData("VMD light-key count exceeds limit"))
        ));
        // Shadow over limit (light count 0, records skipped = 0).
        let mut v = minimal();
        push_u32(&mut v, 0);
        push_u32(&mut v, MAX_VMD_SHADOW_KEYS + 1);
        assert!(matches!(
            VmdMotion::parse(&v),
            Err(MmdError::InvalidData("VMD shadow-key count exceeds limit"))
        ));
    }

    #[test]
    fn light_shadow_sections_skip_records_and_count_trailing() {
        let mut v = minimal();
        push_u32(&mut v, 1); // light
        v.extend_from_slice(&[0xAA; LIGHT_RECORD_LEN]);
        push_u32(&mut v, 1); // shadow
        v.extend_from_slice(&[0xBB; SHADOW_RECORD_LEN]);
        v.extend_from_slice(&[1, 2, 3]); // trailing IK bytes, not interpreted
        let m = VmdMotion::parse(&v).expect("parses");
        assert_eq!(m.light_count, 1);
        assert_eq!(m.shadow_count, 1);
        assert_eq!(m.trailing_bytes, 3);
    }

    #[test]
    fn fewer_than_eight_bytes_after_cameras_are_opaque_trailing() {
        let mut v = minimal();
        v.extend_from_slice(&[9, 9, 9]);
        let m = VmdMotion::parse(&v).expect("parses");
        assert_eq!((m.light_count, m.shadow_count), (0, 0));
        assert_eq!(m.trailing_bytes, 3);
    }

    #[test]
    fn legacy_signature_uses_56_byte_camera_records() {
        let mut v = header(b"0001", b"Old");
        push_u32(&mut v, 0);
        push_u32(&mut v, 0);
        push_u32(&mut v, 1); // one camera key
        v.extend_from_slice(&[0xCC; CAMERA_RECORD_LEN_LEGACY]);
        let m = VmdMotion::parse(&v).expect("legacy parses");
        assert!(m.legacy_signature);
        assert_eq!(m.signature, "Vocaloid Motion Data 0001");
        assert_eq!(m.camera_count, 1);
        assert_eq!(m.trailing_bytes, 0);

        // Same 56-byte payload under 0002 needs 61 and is truncated.
        let mut v2 = header(b"0002", b"Old");
        push_u32(&mut v2, 0);
        push_u32(&mut v2, 0);
        push_u32(&mut v2, 1);
        v2.extend_from_slice(&[0xCC; CAMERA_RECORD_LEN_LEGACY]);
        match VmdMotion::parse(&v2) {
            Err(MmdError::Truncated { at }) => assert_eq!(at, "vmd-cameras"),
            other => panic!("expected Truncated, got {:?}", other.map(|_| "Ok")),
        }
    }

    #[test]
    fn truncated_bone_key_body_reports_bone_section() {
        let mut v = header(b"0002", b"Miku");
        push_u32(&mut v, 1);
        v.extend_from_slice(b"cen"); // partial 15-byte name
        match VmdMotion::parse(&v) {
            Err(MmdError::Truncated { at }) => assert_eq!(at, "vmd-bone-keys"),
            other => panic!("expected Truncated, got {:?}", other.map(|_| "Ok")),
        }
    }

    #[test]
    fn from_path_missing_file_is_io_not_found() {
        match VmdMotion::from_path("/tmp/tdd-w130-definitely-missing-9f3a7c.vmd") {
            Err(MmdError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
            other => panic!("expected Io(NotFound), got {:?}", other.map(|_| "Ok")),
        }
    }
}
