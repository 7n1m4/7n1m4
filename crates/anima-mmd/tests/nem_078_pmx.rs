// SPDX-License-Identifier: MIT

//! Integration tests for [`anima_mmd::from_bytes`] covering PMX edge cases.
//!
//! Every test builds its buffer byte-by-byte in memory and exercises the
//! exact public export [`crate::from_bytes`] — no committed fixtures, no
//! retired internals.

use anima_mmd::{from_bytes, MmdError, PmxEncoding};

/// Header with empty local/global name and comment strings.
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
fn bad_magic_is_rejected() {
    for magic in [b"PMD\x00", b"PMX!", b"pmx ", b"PXM "] {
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
    // NaN != 2.0, so it is rejected too.
    let mut b = minimal_model();
    b[4..8].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(matches!(err(&b), MmdError::UnsupportedVersion(v) if v.is_nan()));
    assert_eq!(
        MmdError::UnsupportedVersion(2.1).to_string(),
        "unsupported PMX version 2.1 (only 2.0 is supported)"
    );
}

#[test]
fn truncated_globals_and_vertex_count_overflow() {
    // Valid header bytes only: first name string missing -> truncates in names.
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

    // Vertex count above MAX_VERTICES is rejected before any vertex read.
    let mut b = minimal_model();
    let at = header(1, 0, 4).len();
    b[at..at + 4].copy_from_slice(&((anima_mmd::MAX_VERTICES as u32) + 1).to_le_bytes());
    let e = err(&b);
    assert!(
        matches!(&e, MmdError::InvalidData(msg) if msg.contains("limit")),
        "got {e:?}"
    );
}

#[test]
fn minimal_valid_synthetic_pmx_parses() {
    let model = from_bytes(&minimal_model()).expect("zero-section model must parse");
    assert_eq!(model.version, 2.0);
    assert_eq!(model.encoding, PmxEncoding::Utf8);
    assert!(
        model.name.is_empty()
            && model.name_global.is_empty()
            && model.comment.is_empty()
            && model.comment_global.is_empty()
    );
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
    assert_eq!(model.encoding, PmxEncoding::Utf16Le);
}

#[test]
fn synthetic_pmx_with_vertices_faces_and_material_round_trips() {
    use anima_mmd::morph_types;

    let enc = 1u8; // UTF-8
    let mut buf = header(enc, 0, 2);

    // Two BDEF1 vertices, bone index size = 2.
    buf.extend_from_slice(&2u32.to_le_bytes());
    fn w_vertex(buf: &mut Vec<u8>, bone: i16) {
        for v in [0.0_f32, 1.0, 0.0] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        for v in [0.0_f32, 1.0, 0.0] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.extend_from_slice(&0.5f32.to_le_bytes());
        buf.extend_from_slice(&0.5f32.to_le_bytes()); // uv
        buf.push(0); // BDEF1
        buf.extend_from_slice(&(bone as i32).to_le_bytes()[..2]);
        buf.extend_from_slice(&1.0f32.to_le_bytes()); // edge factor
    }
    w_vertex(&mut buf, 0);
    w_vertex(&mut buf, 1);

    // One triangle.
    buf.extend_from_slice(&3u32.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());

    // One texture.
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&("textures/body.png".len() as i32).to_le_bytes());
    buf.extend_from_slice(b"textures/body.png");

    // One material referencing the texture.
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&("body".len() as i32).to_le_bytes());
    buf.extend_from_slice(b"body");
    buf.extend_from_slice(&("body-en".len() as i32).to_le_bytes());
    buf.extend_from_slice(b"body-en");
    for v in [0.8_f32, 0.8, 0.8, 1.0] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    for v in [0.0_f32, 0.0, 0.0] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    buf.extend_from_slice(&0.0f32.to_le_bytes());
    for v in [0.2_f32, 0.2, 0.2] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    buf.push(0x10);
    for v in [0.0_f32, 0.0, 0.0, 1.0] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    buf.extend_from_slice(&1.0f32.to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes()[..2]); // texture index 0
    buf.extend_from_slice(&(-1i32).to_le_bytes()[..2]); // sphere: none
    buf.push(0);
    buf.push(0); // toon mode: texture index
    buf.extend_from_slice(&(-1i32).to_le_bytes()[..2]); // toon: none
    buf.extend_from_slice(&("synthetic memo".len() as i32).to_le_bytes());
    buf.extend_from_slice(b"synthetic memo");
    buf.extend_from_slice(&3i32.to_le_bytes()); // material vertex count

    // Two bones: parent (root) and child parented to bone 0.
    buf.extend_from_slice(&2u32.to_le_bytes());
    fn w_bone(buf: &mut Vec<u8>, name: &str, parent: i32, pos: [f32; 3]) {
        buf.extend_from_slice(&(name.len() as i32).to_le_bytes());
        buf.extend_from_slice(name.as_bytes());
        buf.extend_from_slice(&0i32.to_le_bytes()); // name_global empty
        for v in pos {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.extend_from_slice(&parent.to_le_bytes()[..2]);
        buf.extend_from_slice(&0i32.to_le_bytes()); // layer
        buf.extend_from_slice(&0u16.to_le_bytes()); // flags
        for v in [0.0_f32, -1.0, 0.0] {
            buf.extend_from_slice(&v.to_le_bytes()); // tail offset
        }
    }
    w_bone(&mut buf, "center", -1, [0.0, 10.0, 0.0]);
    w_bone(&mut buf, "leg", 0, [0.0, 5.0, 0.0]);

    // One vertex morph referencing vertex 0.
    buf.extend_from_slice(&1u32.to_le_bytes());
    buf.extend_from_slice(&("smile".len() as i32).to_le_bytes());
    buf.extend_from_slice(b"smile");
    buf.extend_from_slice(&0i32.to_le_bytes()); // name_global empty
    buf.push(0); // panel
    buf.push(morph_types::VERTEX);
    buf.extend_from_slice(&1u32.to_le_bytes()); // offset count
    buf.extend_from_slice(&0u16.to_le_bytes()); // vertex index 0
    buf.extend_from_slice(&[0.25f32, 0.0, 0.0].map(|v| v.to_le_bytes()).concat());

    // Trailing section counts (display frames / rigid bodies / joints = 0).
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    let model = from_bytes(&buf).expect("synthetic fixture must parse");
    assert_eq!(model.version, 2.0);
    assert_eq!(model.vertices.len(), 2);
    assert_eq!(model.vertices[0].position, [0.0, 1.0, 0.0]);
    assert_eq!(model.vertices[1].position, [0.0, 1.0, 0.0]);
    assert_eq!(model.faces, vec![[0, 1, 0]]);
    assert_eq!(model.textures, vec!["textures/body.png".to_string()]);
    assert_eq!(model.materials.len(), 1);
    assert_eq!(model.materials[0].name, "body");
    assert_eq!(model.materials[0].texture_index, 0);
    assert_eq!(model.bones.len(), 2);
    assert_eq!(model.bones[0].parent_index, -1);
    assert_eq!(model.bones[1].parent_index, 0);
    assert_eq!(model.bones[1].position, [0.0, 5.0, 0.0]);
    assert_eq!(model.morphs.len(), 1);
    assert_eq!(model.morphs[0].morph_type, morph_types::VERTEX);
}
