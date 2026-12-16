// SPDX-License-Identifier: MIT

//! Deterministic integration tests for SHA-1 (FIPS 180-1) and the
//! RFC 6455 `Sec-WebSocket-Accept` key, covering only public exports
//! (`anima_channel::sha1::sha1` and `anima_channel::accept_key`).

use anima_channel::accept_key;
use anima_channel::sha1::sha1;

fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn sha1_empty_matches_rfc3174() {
    assert_eq!(
        hex(&sha1(b"")),
        "da39a3ee5e6b4b0d3255bfef95601890afd80709"
    );
}

#[test]
fn sha1_abc_matches_rfc3174() {
    assert_eq!(
        hex(&sha1(b"abc")),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
}

#[test]
fn sha1_rfc3174_long_message_spanning_blocks() {
    // RFC 3174 §7.3 "long message" spanning multiple 64-byte blocks.
    assert_eq!(
        hex(&sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
        "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
    );
}

#[test]
fn sha1_padding_boundary_55_56_64_bytes() {
    assert_eq!(
        hex(&sha1(&[b'a'; 55])),
        "c1c8bbdc22796e28c0e15163d20899b65621d65a"
    );
    assert_eq!(
        hex(&sha1(&[b'a'; 56])),
        "c2db330f6083854c99d4b5bfb6e8f29f201be699"
    );
    assert_eq!(
        hex(&sha1(&[b'a'; 64])),
        "0098ba824b5c16427bd7a1122a5a442a25ec644d"
    );
}

#[test]
fn accept_key_rfc6455_example() {
    // RFC 6455 §1.3 worked example.
    assert_eq!(
        accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );
}

#[test]
fn accept_key_empty_key_matches_sha1_of_guid() {
    // Empty client key => base64(sha1(WS_GUID)).
    assert_eq!(accept_key(""), "Kfh9QIsMVZcl6xEPYxPHzW8SZ8w=");
}
