// SPDX-License-Identifier: MIT

//! Minimal standard-alphabet Base64 encoder (RFC 4648, `A–Za–z0–9+/`, `=`
//! padding). Decoding is not implemented: the WebSocket handshake only needs
//! encoding.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encode `data` as standard Base64 with padding.
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;

        out.push(ALPHABET[(n >> 18) as usize & 0x3f] as char);
        out.push(ALPHABET[(n >> 12) as usize & 0x3f] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 0x3f] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn base64_binary_bytes_crossing_final_padding() {
        assert_eq!(base64_encode(&[0xff]), "/w==");
        assert_eq!(base64_encode(&[0xff, 0xff]), "//8=");
        assert_eq!(base64_encode(&[0, 0, 0, 0xff]), "AAAA/w==");
        assert_eq!(base64_encode(&[0, 0, 0, 0xff, 0xff]), "AAAA//8=");
    }
}

#[cfg(test)]
mod tdd_w089_tests {
    use super::*;

    #[test]
    fn empty_and_all_zero_inputs() {
        assert_eq!(base64_encode(&[]), "");
        assert_eq!(base64_encode(&[0]), "AA==");
        assert_eq!(base64_encode(&[0, 0]), "AAA=");
        assert_eq!(base64_encode(&[0, 0, 0]), "AAAA");
        assert_eq!(base64_encode(&[0; 6]), "AAAAAAAA");
    }

    #[test]
    fn padding_branches_by_remainder() {
        // len % 3 == 1 -> two '='; ==2 -> one '='; ==0 -> none
        assert_eq!(base64_encode(b"a"), "YQ==");
        assert_eq!(base64_encode(b"ab"), "YWI=");
        assert_eq!(base64_encode(b"abc"), "YWJj");
        assert_eq!(base64_encode(b"abcd"), "YWJjZA==");
        assert_eq!(base64_encode(b"abcde"), "YWJjZGU=");
        assert_eq!(base64_encode(b"abcdef"), "YWJjZGVm");
        assert_eq!(base64_encode(b"abcdefg"), "YWJjZGVmZw==");
    }

    #[test]
    fn high_bit_and_alphabet_extremes() {
        assert_eq!(base64_encode(&[0xff, 0xff, 0xff]), "////");
        assert_eq!(base64_encode(&[0xfb, 0xff, 0xff]), "+///");
        assert_eq!(base64_encode(&[0xf8]), "+A==");
        assert_eq!(base64_encode(&[0x04]), "BA==");
        assert_eq!(base64_encode(&[0x00, 0x10, 0x83]), "ABCD");
        // '>' = 0x3e exercises '+'/'/' boundary region in text data
        assert_eq!(base64_encode(b">>>"), "Pj4+");
        assert_eq!(base64_encode(b"???"), "Pz8/");
    }

    #[test]
    fn output_length_and_charset_invariants() {
        for len in 0..=20usize {
            let data: Vec<u8> = (0..len).map(|i| (i * 37 + len) as u8).collect();
            let enc = base64_encode(&data);
            assert_eq!(enc.len(), len.div_ceil(3) * 4, "len {len}");
            assert!(
                enc.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'='),
                "charset for len {len}: {enc}"
            );
            // Padding only at end, count matches remainder.
            let pad = enc.bytes().filter(|&b| b == b'=').count();
            let expected_pad = match len % 3 {
                0 => 0,
                1 => 2,
                _ => 1,
            };
            assert_eq!(pad, expected_pad, "pad len {len}");
            if pad > 0 {
                assert!(enc.ends_with(&"=".repeat(pad)));
            }
            // Deterministic: re-encoding same input yields same output.
            assert_eq!(enc, base64_encode(&data));
        }
    }

    #[test]
    fn long_input_no_panic_and_grouping() {
        let data: Vec<u8> = (0u32..300).map(|i| (i % 256) as u8).collect();
        let enc = base64_encode(&data);
        assert_eq!(enc.len(), 400);
        assert!(!enc.contains('='));
        // First 3 bytes 0,1,2 -> "AAEC"; encoding is prefix-stable per 3-byte group when aligned.
        assert!(enc.starts_with("AAEC"));
        let enc_aligned = base64_encode(&data[..297]);
        assert!(enc.starts_with(&enc_aligned));
    }
}
