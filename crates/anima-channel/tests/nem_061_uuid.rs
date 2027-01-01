// SPDX-License-Identifier: MIT

//! Deterministic edge-case integration tests for `anima_channel::uuid::uuid_v4`.
//!
//! `uuid.rs` exposes a single public symbol, `uuid_v4`; `fill_from_urandom` and
//! `fill_fallback` are private. These tests cover uniqueness, canonical UUID v4
//! shape (hyphens, version/variant nibbles), and lowercase hex across repeated
//! generated IDs. No parser/validator functions are exposed, so none are tested.

use std::collections::HashSet;

const UUID_V4_LEN: usize = 36;
const HYPHEN_POSITIONS: [usize; 4] = [8, 13, 18, 23];

fn assert_uuid_v4_shape(id: &str) {
    assert_eq!(id.len(), UUID_V4_LEN, "id length must be 36: {id:?}");
    let bytes = id.as_bytes();
    for &pos in &HYPHEN_POSITIONS {
        assert_eq!(bytes[pos], b'-', "hyphen at {pos} in {id:?}");
    }
    assert_eq!(
        bytes.iter().filter(|&&c| c == b'-').count(),
        4,
        "exactly 4 hyphens in {id:?}"
    );
    let groups: Vec<&str> = id.split('-').collect();
    assert_eq!(
        groups.iter().map(|g| g.len()).collect::<Vec<usize>>(),
        vec![8, 4, 4, 4, 12],
        "canonical 8-4-4-4-12 groups in {id:?}"
    );
    for (i, c) in id.chars().enumerate() {
        if HYPHEN_POSITIONS.contains(&i) {
            continue;
        }
        assert!(
            c.is_ascii_hexdigit() && !c.is_ascii_uppercase(),
            "lowercase hex at {i}: {c:?} in {id:?}"
        );
    }
    // Version nibble (first char of 3rd group) must be '4'; variant nibble
    // (first char of 4th group) must be 8/9/a/b.
    assert_eq!(
        groups[2].chars().next(),
        Some('4'),
        "version nibble in {id:?}"
    );
    assert!(
        matches!(
            groups[3].chars().next(),
            Some('8') | Some('9') | Some('a') | Some('b')
        ),
        "variant nibble in {id:?}"
    );
}

#[test]
fn uuid_v4_canonical_shape_and_hyphen_positions() {
    for _ in 0..64 {
        let id = anima_channel::uuid::uuid_v4();
        assert_uuid_v4_shape(&id);
    }
}

#[test]
fn uuid_v4_version_and_variant_nibbles() {
    for _ in 0..64 {
        let id = anima_channel::uuid::uuid_v4();
        let bytes = id.as_bytes();
        assert_eq!(bytes[14], b'4', "version nibble in {id:?}");
        assert!(
            matches!(bytes[19], b'8' | b'9' | b'a' | b'b'),
            "variant nibble in {id:?}"
        );
    }
}

#[test]
fn uuid_v4_unique_across_one_hundred_ids() {
    let ids: HashSet<String> = (0..100).map(|_| anima_channel::uuid::uuid_v4()).collect();
    assert_eq!(ids.len(), 100, "all 100 generated IDs must be unique");
    for id in &ids {
        assert_uuid_v4_shape(id);
    }
}

#[test]
fn uuid_v4_consecutive_ids_differ() {
    let mut previous = anima_channel::uuid::uuid_v4();
    assert_uuid_v4_shape(&previous);
    for _ in 0..63 {
        let current = anima_channel::uuid::uuid_v4();
        assert_ne!(current, previous, "consecutive UUIDs must differ");
        assert_uuid_v4_shape(&current);
        previous = current;
    }
}

#[test]
fn uuid_v4_random_groups_vary() {
    let mut firsts = HashSet::new();
    let mut lasts = HashSet::new();
    for _ in 0..100 {
        let id = anima_channel::uuid::uuid_v4();
        assert_uuid_v4_shape(&id);
        firsts.insert(id[0..8].to_string());
        lasts.insert(id[24..36].to_string());
    }
    // With /dev/urandom available these random groups should not collapse to a
    // single value; at minimum both ends must show variation across 100 draws.
    assert!(firsts.len() > 1, "first 8 hex chars must vary");
    assert!(lasts.len() > 1, "last 12 hex chars must vary");
}

#[test]
fn uuid_v4_is_stable_shape_across_repeated_calls() {
    // Deterministic shape property: every call, no matter how many, must still
    // satisfy the canonical UUID v4 contract.
    for _ in 0..500 {
        let id = anima_channel::uuid::uuid_v4();
        assert_uuid_v4_shape(&id);
    }
}
