// SPDX-License-Identifier: MIT

//! Constructed-fixture tests for the VMD (Vocaloid Motion Data) parser.
//!
//! Fixtures are built byte-by-byte in memory; no binary blobs are committed.
//! The tests pin the 30-byte signature, **20-byte model name**, key records,
//! optional section boundaries and camera-record widths using distinct inputs.

use anima_mmd::*;

mod common;
use common::{assert_f32, w_f32, w_fixed, w_u32, w_u8};

const SIGNATURE_0002: &[u8; 30] = b"Vocaloid Motion Data 0002\0\0\0\0\0";
const SIGNATURE_0001: &[u8; 30] = b"Vocaloid Motion Data 0001\0\0\0\0\0";

/// `(min, max)` frame over `motion.bones`, or `None` when empty.
fn frame_range_of_bones(motion: &VmdMotion) -> Option<(u32, u32)> {
    motion
        .bones
        .iter()
        .map(|key| key.frame)
        .min()
        .zip(motion.bones.iter().map(|key| key.frame).max())
}

/// Build a VMD buffer: signature + model name + sections.
///
/// Section payloads (already serialized, without their counts; counts are
/// written by [`build_vmd`]). `trailing` is appended verbatim after the
/// shadow section.
struct Sections<'a> {
    bones: (&'a [u8], u32),
    morphs: (&'a [u8], u32),
    cameras: Option<(&'a [u8], u32)>, // payload (complete record bytes), count
    lights: Option<(&'a [u8], u32)>,
    shadows: Option<(&'a [u8], u32)>,
    trailing: &'a [u8],
}

impl<'a> Sections<'a> {
    fn empty() -> Self {
        Self {
            bones: (&[], 0),
            morphs: (&[], 0),
            cameras: None,
            lights: None,
            shadows: None,
            trailing: &[],
        }
    }
}

fn build_vmd(signature: &[u8; 30], model_name: &str, sections: &Sections<'_>) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(signature);
    w_fixed(&mut buf, model_name, 20);
    w_u32(&mut buf, sections.bones.1);
    buf.extend_from_slice(sections.bones.0);
    w_u32(&mut buf, sections.morphs.1);
    buf.extend_from_slice(sections.morphs.0);
    for section in [&sections.cameras, &sections.lights, &sections.shadows] {
        match section {
            Some((payload, count)) => {
                w_u32(&mut buf, *count);
                buf.extend_from_slice(payload);
            }
            None => w_u32(&mut buf, 0),
        }
    }
    buf.extend_from_slice(sections.trailing);
    buf
}

fn w_bone_key(buf: &mut Vec<u8>, name: &str, frame: u32, pos: [f32; 3], rot: [f32; 4]) {
    w_fixed(buf, name, 15);
    w_u32(buf, frame);
    for v in pos {
        w_f32(buf, v);
    }
    for v in rot {
        w_f32(buf, v);
    }
    for i in 0..64 {
        buf.push(i as u8); // interpolation: 0x00..0x3f — distinctive pattern
    }
}

/// Write a NUL-padded fixed-width field from raw CP932 bytes.
fn w_fixed_bytes(buf: &mut Vec<u8>, raw: &[u8], width: usize) {
    let mut field = vec![0_u8; width];
    let n = raw.len().min(width);
    field[..n].copy_from_slice(&raw[..n]);
    buf.extend_from_slice(&field);
}

/// Minimal 3-bone-key + 1-morph fixture with camera, light and shadow keys,
/// plus a trailing IK-section-shaped tail.
fn build_full_fixture() -> Vec<u8> {
    let mut bones = Vec::new();
    w_bone_key(
        &mut bones,
        "センタ",
        0,
        [0.0, 10.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    );
    w_bone_key(
        &mut bones,
        "Leg",
        10,
        [1.0, 5.0, 0.0],
        [
            0.0,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            std::f32::consts::FRAC_1_SQRT_2,
        ],
    );
    w_bone_key(
        &mut bones,
        "Arm",
        3,
        [0.5, 8.0, 0.5],
        [
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        ],
    );

    let mut morphs = Vec::new();
    // CP932 bytes for `まばたき`.
    w_fixed_bytes(
        &mut morphs,
        &[0x82, 0xdc, 0x82, 0xce, 0x82, 0xbd, 0x82, 0xab],
        15,
    );
    w_u32(&mut morphs, 5);
    w_f32(&mut morphs, 0.8);

    // Camera key: 61 bytes (frame, distance, target, rotation, 24 interp, fov, perspective).
    let mut camera = Vec::new();
    w_u32(&mut camera, 0); // frame
    w_f32(&mut camera, 45.5); // distance
    for v in [1.0_f32, 2.0, 3.0] {
        w_f32(&mut camera, v); // target
    }
    for v in [0.0_f32, 0.5, 0.1] {
        w_f32(&mut camera, v); // rotation
    }
    camera.extend_from_slice(&[7_u8; 24]); // interpolation
    w_u32(&mut camera, 30); // fov
    w_u8(&mut camera, 1); // perspective
    assert_eq!(camera.len(), 61);

    // Light key: 20 bytes (frame, color rgb, intensity).
    let mut light = Vec::new();
    w_u32(&mut light, 0);
    for v in [1.0_f32, 1.0, 1.0] {
        w_f32(&mut light, v);
    }
    w_f32(&mut light, 0.5); // intensity
    assert_eq!(light.len(), 20);

    // Shadow key: 9 bytes (frame, mode, distance).
    let mut shadow = Vec::new();
    w_u32(&mut shadow, 0);
    w_u8(&mut shadow, 1); // mode
    w_f32(&mut shadow, 0.3); // distance
    assert_eq!(shadow.len(), 9);

    // Trailing bytes shaped like the IK on/off section; must never be decoded.
    let trailing = [0x01, 0x00, 0x00, 0x00, 0x01, 0x04, 0x00, 0x00, 0x00];

    build_vmd(
        SIGNATURE_0002,
        "TestRig",
        &Sections {
            bones: (&bones, 3),
            morphs: (&morphs, 1),
            cameras: Some((&camera, 1)),
            lights: Some((&light, 1)),
            shadows: Some((&shadow, 1)),
            trailing: &trailing,
        },
    )
}

#[test]
fn parses_synthetic_motion_all_sections() {
    let bytes = build_full_fixture();
    let motion = VmdMotion::parse(&bytes).expect("fixture must parse");

    assert_eq!(motion.signature, "Vocaloid Motion Data 0002");
    assert!(!motion.legacy_signature);
    assert_eq!(motion.model_name, "TestRig");
    assert_eq!(&motion.model_name_raw[..7], b"TestRig");

    assert_eq!(motion.bones.len(), 3);
    let b = &motion.bones[2];
    assert_eq!(b.name, "Arm");
    assert_eq!(b.frame, 3);
    assert_eq!(b.position, [0.5, 8.0, 0.5]);
    assert_f32(b.rotation[1], std::f32::consts::FRAC_1_SQRT_2);
    assert_f32(b.rotation[3], std::f32::consts::FRAC_1_SQRT_2);
    // Interpolation pattern written by the fixture: 0x00..0x3f.
    assert_eq!(motion.bones[0].interpolation[0], 0x00);
    assert_eq!(motion.bones[0].interpolation[63], 0x3f);
    assert_eq!(
        motion.bones[0].name_raw[..6],
        [0x83, 0x5a, 0x83, 0x93, 0x83, 0x5e]
    );

    assert_eq!(motion.morphs.len(), 1);
    let m = &motion.morphs[0];
    assert_eq!(m.frame, 5);
    assert_f32(m.weight, 0.8);
    assert_eq!(m.name, "まばたき");
    assert_eq!(
        m.name_raw[..8],
        [0x82, 0xdc, 0x82, 0xce, 0x82, 0xbd, 0x82, 0xab]
    );

    assert_eq!(motion.camera_count, 1);
    assert_eq!(motion.light_count, 1);
    assert_eq!(motion.shadow_count, 1);
    assert_eq!(motion.trailing_bytes, 9);

    assert_eq!(frame_range_of_bones(&motion), Some((0, 10)));
}

#[test]
fn bone_frame_range_is_order_independent() {
    let mut bones = Vec::new();
    w_bone_key(&mut bones, "a", 10, [0.0; 3], [0.0, 0.0, 0.0, 1.0]);
    w_bone_key(&mut bones, "b", 3, [0.0; 3], [0.0, 0.0, 0.0, 1.0]);
    w_bone_key(&mut bones, "c", 7, [0.0; 3], [0.0, 0.0, 0.0, 1.0]);
    let bytes = build_vmd(
        SIGNATURE_0002,
        "m",
        &Sections {
            bones: (&bones, 3),
            ..Sections::empty()
        },
    );
    let motion = VmdMotion::parse(&bytes).expect("fixture must parse");
    assert_eq!(frame_range_of_bones(&motion), Some((3, 10)));
    assert_eq!(motion.camera_count, 0);
    assert_eq!(motion.light_count, 0);
    assert_eq!(motion.shadow_count, 0);
    assert_eq!(motion.trailing_bytes, 0);
}

#[test]
fn unordered_tracks_keep_frame_bounds() {
    let mut bones = Vec::new();
    w_bone_key(&mut bones, "A", 30, [0.0; 3], [0.0, 0.0, 0.0, 1.0]);
    w_bone_key(&mut bones, "B", 12, [0.0; 3], [0.0, 0.0, 0.0, 1.0]);
    w_bone_key(&mut bones, "A", 3, [0.0; 3], [0.0, 0.0, 0.0, 1.0]);
    let bytes = build_vmd(
        SIGNATURE_0002,
        "m",
        &Sections {
            bones: (&bones, 3),
            ..Sections::empty()
        },
    );
    let motion = VmdMotion::parse(&bytes).expect("fixture must parse");

    // Global bounds span both unordered tracks.
    assert_eq!(frame_range_of_bones(&motion), Some((3, 30)));

    // File order is preserved (not sorted/grouped): A30, B12, A3.
    let tracks: Vec<(&str, u32)> = motion
        .bones
        .iter()
        .map(|key| (key.name.as_str(), key.frame))
        .collect();
    assert_eq!(tracks, [("A", 30), ("B", 12), ("A", 3)]);

    // Per-track bounds derived from the preserved keys.
    let track_a: Vec<u32> = motion
        .bones
        .iter()
        .filter(|key| key.name == "A")
        .map(|key| key.frame)
        .collect();
    assert_eq!(track_a, [30, 3]);
    let track_b: Vec<u32> = motion
        .bones
        .iter()
        .filter(|key| key.name == "B")
        .map(|key| key.frame)
        .collect();
    assert_eq!(track_b, [12]);
}

#[test]
fn empty_motion_has_no_frame_range() {
    let bytes = build_vmd(SIGNATURE_0002, "m", &Sections::empty());
    let motion = VmdMotion::parse(&bytes).expect("fixture must parse");
    assert!(motion.bones.is_empty());
    assert_eq!(frame_range_of_bones(&motion), None);
}

#[test]
fn japanese_name_decoded_from_cp932() {
    // CP932 bytes for "右足ＩＫ" with NUL padding.
    let jp: [u8; 15] = [
        0x89, 0x45, 0x91, 0xab, 0x82, 0x68, 0x82, 0x6a, 0, 0, 0, 0, 0, 0, 0,
    ];
    let mut bones = Vec::new();
    bones.extend_from_slice(&jp);
    w_u32(&mut bones, 0);
    for v in [0.0_f32; 7] {
        w_f32(&mut bones, v); // position (3×f32) + rotation (4×f32)
    }
    bones.extend_from_slice(&[0u8; 64]);

    let bytes = build_vmd(
        SIGNATURE_0002,
        "m",
        &Sections {
            bones: (&bones, 1),
            ..Sections::empty()
        },
    );
    let motion = VmdMotion::parse(&bytes).expect("fixture must parse");
    assert_eq!(motion.bones[0].name_raw, jp);
    assert_eq!(motion.bones[0].name, "右足ＩＫ");
}

#[test]
fn legacy_signature_0001_tolerated_with_56byte_camera_records() {
    let mut camera = Vec::new();
    w_u32(&mut camera, 0); // frame
    w_f32(&mut camera, 45.5); // distance
    for v in [1.0_f32, 2.0, 3.0] {
        w_f32(&mut camera, v);
    }
    for v in [0.0_f32, 0.5, 0.1] {
        w_f32(&mut camera, v);
    }
    camera.extend_from_slice(&[7_u8; 24]); // interpolation
    assert_eq!(camera.len(), 56); // legacy size (no fov/perspective)

    let bytes = build_vmd(
        SIGNATURE_0001,
        "LegacyRig",
        &Sections {
            cameras: Some((&camera, 1)),
            ..Sections::empty()
        },
    );
    let motion = VmdMotion::parse(&bytes).expect("legacy fixture must parse");
    assert_eq!(motion.signature, "Vocaloid Motion Data 0001");
    assert!(motion.legacy_signature);
    assert_eq!(motion.camera_count, 1);
}

#[test]
fn unknown_signature_rejected() {
    for sig in [
        b"Vocaloid Motion Data 0003\0\0\0\0\0",
        b"Not a vmd signature!!!!!!!!!!!",
        b"Vocaloid Motion Data \0\0\0\0\0\0\0\0\0",
    ] {
        let bytes = build_vmd(sig, "m", &Sections::empty());
        assert!(
            matches!(VmdMotion::parse(&bytes), Err(MmdError::BadVmdSignature)),
            "expected BadVmdSignature for {sig:?}"
        );
    }
}

#[test]
fn inflated_section_counts_rejected_as_invalid_data() {
    // Counts above the documented allocation limits must be rejected
    // eagerly (InvalidData) rather than attempting huge allocations or
    // surfacing as a misleading Truncated error.
    let cases: Vec<Vec<u8>> = vec![
        build_vmd(
            SIGNATURE_0002,
            "m",
            &Sections {
                bones: (&[], (MAX_VMD_BONE_KEYS + 1) as u32),
                ..Sections::empty()
            },
        ),
        build_vmd(
            SIGNATURE_0002,
            "m",
            &Sections {
                morphs: (&[], (MAX_VMD_MORPH_KEYS + 1) as u32),
                ..Sections::empty()
            },
        ),
        build_vmd(
            SIGNATURE_0002,
            "m",
            &Sections {
                cameras: Some((&[], MAX_VMD_CAMERA_KEYS + 1)),
                ..Sections::empty()
            },
        ),
        build_vmd(
            SIGNATURE_0002,
            "m",
            &Sections {
                lights: Some((&[], MAX_VMD_LIGHT_KEYS + 1)),
                ..Sections::empty()
            },
        ),
        build_vmd(
            SIGNATURE_0002,
            "m",
            &Sections {
                shadows: Some((&[], MAX_VMD_SHADOW_KEYS + 1)),
                ..Sections::empty()
            },
        ),
    ];
    for (i, bytes) in cases.iter().enumerate() {
        assert!(
            matches!(VmdMotion::parse(bytes), Err(MmdError::InvalidData(_))),
            "case {i}: expected InvalidData for over-limit count"
        );
    }
}

#[test]
fn mutated_bytes_never_panic() {
    let bytes = build_full_fixture();
    // xorshift64 — deterministic; no external fuzzer needed.
    let mut state = 0x243F6A8885A308D3_u64;
    for _ in 0..512 {
        let mut mutated = bytes.clone();
        for _ in 0..8 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let pos = (state as usize) % mutated.len();
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            mutated[pos] = state as u8;
        }
        // A flip may produce Ok or a typed error; it may never panic.
        let _ = VmdMotion::parse(&mutated);
    }
}

#[test]
fn truncated_input_reports_typed_error() {
    let bytes = build_full_fixture();
    for cut in [0, 10, 29, 30, 49, 50, 60] {
        let result = VmdMotion::parse(&bytes[..cut]);
        assert!(
            matches!(result, Err(MmdError::Truncated { .. })),
            "cut at {cut}: expected Truncated, got {result:?}"
        );
    }

    // Cutting inside the opaque trailing bytes is not an error — the tail is
    // never interpreted, only counted.
    let cut = bytes.len() - 1;
    let motion = VmdMotion::parse(&bytes[..cut]).expect("opaque tail must not fail");
    assert_eq!(motion.trailing_bytes, 8);
}

#[test]
fn vmd_optional_sections_begin_at_eight_bytes() {
    let mut bones = Vec::new();
    w_bone_key(&mut bones, "Bone", 17, [0.0; 3], [0.0, 0.0, 0.0, 1.0]);
    let mut bytes = build_vmd(
        SIGNATURE_0002,
        "m",
        &Sections {
            bones: (&bones, 1),
            ..Sections::empty()
        },
    );
    // The final eight bytes are the zero light and shadow counts; cutting
    // them leaves the buffer ending right after the camera count.
    bytes.truncate(bytes.len() - 8);
    bytes.extend_from_slice(&[0xff; 7]);

    let motion = VmdMotion::parse(&bytes).expect("seven-byte tail must parse");
    assert_eq!(frame_range_of_bones(&motion), Some((17, 17)));
    assert_eq!(motion.light_count, 0);
    assert_eq!(motion.shadow_count, 0);
    assert_eq!(motion.trailing_bytes, 7);

    // At eight trailing bytes the parser enters the light section, where
    // 0xffff_ffff exceeds the light-key limit.
    bytes.push(0xff);
    assert!(
        matches!(VmdMotion::parse(&bytes), Err(MmdError::InvalidData(_))),
        "expected InvalidData for oversized light count at eight trailing bytes"
    );
}

#[test]
fn every_truncation_prefix_returns_without_panicking() {
    let bytes = build_full_fixture();
    let signature_end = 30;
    let model_end = signature_end + 20;
    let bones_end = model_end + 4 + 3 * 111;
    let morphs_end = bones_end + 4 + 23;
    let camera_end = morphs_end + 4 + 61;
    let light_end = camera_end + 4 + 20;
    let shadow_end = light_end + 4 + 9;
    assert_eq!(bytes.len(), shadow_end + 9);

    // Fewer than eight bytes after the camera remain opaque, not a partial light.
    let optional_start = camera_end + 8;
    for (range, section) in [
        (0..signature_end, "vmd-signature"),
        (signature_end..model_end, "vmd-model-name"),
        (model_end..bones_end, "vmd-bone-keys"),
        (bones_end..morphs_end, "vmd-morph-keys"),
        (morphs_end..camera_end, "vmd-cameras"),
        (optional_start..light_end, "vmd-lights"),
        (light_end..shadow_end, "vmd-shadows"),
    ] {
        for len in range {
            let result = VmdMotion::parse(&bytes[..len]);
            assert!(
                matches!(result, Err(MmdError::Truncated { at }) if at == section),
                "prefix {len}: expected truncation at {section}, got {result:?}"
            );
        }
    }

    for len in (camera_end..optional_start).chain(shadow_end..=bytes.len()) {
        let motion = VmdMotion::parse(&bytes[..len])
            .unwrap_or_else(|err| panic!("valid prefix {len}: {err}"));
        assert_eq!(motion.bones.len(), 3);
        assert_eq!(motion.morphs.len(), 1);
        assert_eq!(motion.camera_count, 1);
        let arm = &motion.bones[2];
        assert_eq!(
            (arm.name.as_str(), arm.frame, arm.position),
            ("Arm", 3, [0.5, 8.0, 0.5])
        );
        let expected = if len < optional_start {
            (0, 0, len - camera_end)
        } else {
            (1, 1, len - shadow_end)
        };
        assert_eq!(
            (
                motion.light_count,
                motion.shadow_count,
                motion.trailing_bytes
            ),
            expected,
            "prefix {len}"
        );
    }
}

#[test]
fn repo_vmd_directory_parses_every_motion() {
    let dir = std::env::temp_dir().join(format!(
        "airi-mmd-vmd-parse-test-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    // A directory holding one .vmd per animation, as the old repo sweep read
    // them: minimal single-track motions with distinct frame bounds plus one
    // full fixture. A parser that dropped files or lost tracks fails here.
    let mut minimal = Vec::new();
    for (name, frame) in [("idle", 0_u32), ("wave", 60), ("dance", 120)] {
        let mut bones = Vec::new();
        w_bone_key(
            &mut bones,
            name,
            frame,
            [frame as f32, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        );
        let bytes = build_vmd(
            SIGNATURE_0002,
            name,
            &Sections {
                bones: (&bones, 1),
                ..Sections::empty()
            },
        );
        std::fs::write(dir.join(format!("{name}.vmd")), &bytes).unwrap();
        minimal.push((name, frame));
    }
    std::fs::write(dir.join("full.vmd"), build_full_fixture()).unwrap();

    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "vmd"))
        .collect();
    paths.sort();
    assert_eq!(
        paths.len(),
        4,
        "synthetic animation directory must hold 4 VMDs"
    );

    for path in &paths {
        let motion = VmdMotion::from_path(path)
            .unwrap_or_else(|e| panic!("{}: failed to parse: {e}", path.display()));
        assert!(
            !motion.bones.is_empty(),
            "{}: parsed but carries zero bone keys",
            path.display()
        );
        assert_eq!(motion.signature, "Vocaloid Motion Data 0002");
    }

    for (name, frame) in &minimal {
        let motion = VmdMotion::from_path(dir.join(format!("{name}.vmd"))).expect("file parses");
        assert_eq!(motion.bones.len(), 1);
        assert_eq!(motion.bones[0].frame, *frame);
        assert_eq!(motion.bones[0].position[0], *frame as f32);
        assert_eq!(motion.morphs.len(), 0);
    }
    let full = VmdMotion::from_path(dir.join("full.vmd")).expect("full fixture parses");
    assert_eq!(full.bones.len(), 3);
    assert_eq!(full.morphs.len(), 1);
    assert_eq!(frame_range_of_bones(&full), Some((0, 10)));

    std::fs::remove_dir_all(&dir).unwrap();
}
