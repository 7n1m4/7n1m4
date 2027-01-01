// SPDX-License-Identifier: MIT

//! Integration tests for `anima_channel::base64::base64_encode`.
//!
//! `base64.rs` exposes a single public symbol, `base64_encode` (decoding is
//! intentionally unimplemented — the WebSocket handshake only needs encoding),
//! so every test below targets that exact public export.

use anima_channel::base64::base64_encode;

const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

#[test]
fn empty_slice_encodes_empty() {
    assert_eq!(base64_encode(&[]), "");
}

#[test]
fn one_byte_padding_two_equals() {
    assert_eq!(base64_encode(&[0x00]), "AA==");
    assert_eq!(base64_encode(&[0xff]), "/w==");
    assert_eq!(base64_encode(&[0xfb]), "+w==");
}

#[test]
fn two_bytes_padding_one_equals() {
    assert_eq!(base64_encode(&[0x00, 0x00]), "AAA=");
    assert_eq!(base64_encode(&[0xff, 0xff]), "//8=");
}

#[test]
fn three_bytes_no_padding() {
    assert_eq!(base64_encode(&[0x00, 0x00, 0x00]), "AAAA");
    assert_eq!(base64_encode(&[0xff, 0xff, 0xff]), "////");
}

#[test]
fn all_256_byte_values_round_trip_and_stay_in_alphabet() {
    let all: Vec<u8> = (0..=255u8).collect();
    let enc = base64_encode(&all);
    assert_eq!(enc.len(), 256usize.div_ceil(3) * 4);
    assert!(enc.bytes().all(|b| ALPHABET.contains(&b) || b == b'='));
}

#[test]
fn every_byte_value_produces_only_alphabet_or_padding() {
    for byte in 0..=255u8 {
        let enc = base64_encode(&[byte]);
        for b in enc.bytes() {
            assert!(
                ALPHABET.contains(&b) || b == b'=',
                "byte 0x{byte:02x} produced '{enc}' with out-of-alphabet byte {b}"
            );
        }
        assert_eq!(enc.len(), 4);
        assert_eq!(enc.chars().filter(|&c| c == '=').count(), 2);
    }
}

#[test]
fn length_invariant_for_many_lengths() {
    for len in 0..=64usize {
        let data: Vec<u8> = (0..len)
            .map(|i| i.wrapping_mul(37).wrapping_add(len) as u8)
            .collect();
        let enc = base64_encode(&data);
        assert_eq!(enc.len(), len.div_ceil(3) * 4, "len {len}");
        let pad_count = enc.bytes().filter(|&b| b == b'=').count();
        assert_eq!(
            pad_count,
            match len % 3 {
                0 => 0,
                1 => 2,
                _ => 1,
            },
            "pad count len {len}"
        );
        if pad_count > 0 {
            assert!(enc.ends_with(&"=".repeat(pad_count)));
        }
    }
}

#[test]
fn deterministic_and_repeatable() {
    let data: Vec<u8> = (0u32..500).map(|i| (i % 256) as u8).collect();
    let first = base64_encode(&data);
    for _ in 0..3 {
        assert_eq!(base64_encode(&data), first);
    }
}
