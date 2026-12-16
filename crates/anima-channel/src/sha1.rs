// SPDX-License-Identifier: MIT

//! Minimal, dependency-free SHA-1 (FIPS 180-1) implementation.
//!
//! SHA-1 is **deprecated for collision resistance** and is used here only
//! because RFC 6455 mandates it for the `Sec-WebSocket-Accept` key. It is
//! never used to hash secrets or signatures. Do not reuse this module for
//! anything security-sensitive beyond the WebSocket handshake.

/// Compute the SHA-1 digest of `data`.
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0x00);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.as_chunks::<64>().0.iter() {
        let mut w = [0u32; 80];
        for (i, chunk) in block.as_chunks::<4>().0.iter().take(16).enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);

        for (t, &wt) in w.iter().enumerate() {
            let (f, k) = match t {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wt);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(digest: &[u8]) -> String {
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha1_empty() {
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    }

    #[test]
    fn sha1_abc() {
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
    }

    #[test]
    fn sha1_quick_brown_fox() {
        assert_eq!(
            hex(&sha1(b"The quick brown fox jumps over the lazy dog")),
            "2fd4e1c67a2d28fced849ee1bb76e7391b93eb12"
        );
    }

    #[test]
    fn sha1_long_message_spanning_blocks() {
        let msg = vec![b'a'; 1000];
        assert_eq!(hex(&sha1(&msg)), "291e9a6c66994949b57ba5e650361e98fc36b1ba");
    }

    #[test]
    fn sha1_padding_boundary_55_and_56_bytes() {
        assert_eq!(
            hex(&sha1(&[b'a'; 55])),
            "c1c8bbdc22796e28c0e15163d20899b65621d65a"
        );
        assert_eq!(
            hex(&sha1(&[b'a'; 56])),
            "c2db330f6083854c99d4b5bfb6e8f29f201be699"
        );
    }
}

#[cfg(test)]
mod tdd_w090_tests {
    use super::*;

    fn hex(digest: &[u8]) -> String {
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha1_single_byte_known_vector() {
        assert_eq!(hex(&sha1(b"a")), "86f7e437faa5a7fce15d1ddcb9eaeaea377667b8");
    }

    #[test]
    fn sha1_nist_56_byte_vector() {
        // FIPS 180-1 example 2: exactly 56 bytes, so padding spills into a
        // second block (0x80 no longer fits before the length field).
        assert_eq!(
            hex(&sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn sha1_one_million_a_known_vector() {
        // FIPS 180-1 example 3: exercises many blocks and the message
        // schedule for t >= 16 across all four round-function bands.
        let msg = vec![b'a'; 1_000_000];
        assert_eq!(
            hex(&sha1(&msg)),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
    }

    #[test]
    fn sha1_is_deterministic_and_length_sensitive() {
        assert_eq!(sha1(b"deterministic input"), sha1(b"deterministic input"));
        // Lengths straddling the 64-byte block boundary must not collide
        // to the same digest merely because the padded prefix matches.
        let d63 = sha1(&[b'x'; 63]);
        let d64 = sha1(&[b'x'; 64]);
        let d65 = sha1(&[b'x'; 65]);
        assert_ne!(d63, d64);
        assert_ne!(d64, d65);
        assert_ne!(d63, d65);
    }

    #[test]
    fn sha1_single_bit_flip_changes_digest() {
        let mut mutated = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".to_vec();
        let before = sha1(&mutated);
        mutated[0] ^= 0x01;
        assert_ne!(before, sha1(&mutated));
        // And the unmutated digest is still the published vector, proving
        // the inequality above is not just both-sides-garbage.
        assert_eq!(hex(&before), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
    }
}
