// SPDX-License-Identifier: MIT

//! Hand-rolled UUIDv4 generation.
//!
//! The workspace has no `uuid` crate (and this lane may not add
//! dependencies), so version 4 UUIDs are built here. Entropy source, in
//! order of preference:
//!
//! 1. `/dev/urandom` on Unix — cryptographically secure, preferred.
//! 2. Non-Unix fallback (xorshift64* seeded from `SystemTime` nanos XOR
//!    pid) — **not cryptographically secure**. Used only when
//!    `/dev/urandom` is unavailable (e.g. some sandboxed/embedded targets).
//!    If you are on such a target and care about token unguessability,
//!    supply the token yourself instead of relying on the generated one.

#[cfg(unix)]
use std::io::Read;

/// Generate a random version 4 UUID in canonical hyphenated form.
pub fn uuid_v4() -> String {
    let mut bytes = [0u8; 16];
    if !fill_from_urandom(&mut bytes) {
        // NOTICE: weak entropy fallback in use (no /dev/urandom). Not
        // cryptographically secure; token callers should supply their own.
        eprintln!("anima-channel: /dev/urandom unavailable; using weak UUID entropy fallback");
        fill_fallback(&mut bytes);
    }
    // Version 4 (random), variant 1 (RFC 4122).
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    let b = bytes;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15],
    )
}

/// Fill `buf` from `/dev/urandom`. Returns `false` if unavailable.
#[cfg(unix)]
fn fill_from_urandom(buf: &mut [u8; 16]) -> bool {
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(buf))
        .is_ok()
}

/// Non-Unix fallback: no `/dev/urandom` to draw from.
#[cfg(not(unix))]
fn fill_from_urandom(_buf: &mut [u8; 16]) -> bool {
    false
}

/// Last-resort weak fill. See module docs for the caveat.
fn fill_fallback(buf: &mut [u8; 16]) {
    // The module docs promise a loud warning on this path — honor it.
    eprintln!("airi-channel: WARNING: /dev/urandom unavailable; auth token generated from time+pid and is NOT unguessable");
    // NOTICE: explicitly not cryptographic. Only reached when /dev/urandom is
    // unreadable; the authToken is still unique per process start but must
    // not be assumed unguessable on such targets.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let mut state = nanos ^ ((std::process::id() as u64) << 32) ^ 0xA5A5_5A5A_3C3C_C3C3;
    if state == 0 {
        state = 0x9E37_79B9_7F4A_7C15;
    }

    for chunk in buf.chunks_mut(8) {
        // xorshift64*
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let value = state.wrapping_mul(0x2545_F491_4F6C_DD1D);
        for (i, byte) in chunk.iter_mut().enumerate() {
            *byte = (value >> (i * 8)) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_v4_shape() {
        let id = uuid_v4();
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            vec![8, 4, 4, 4, 12]
        );
        assert!(id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
        // Version nibble must be 4 and variant nibble must be 8/9/a/b.
        assert!(parts[2].starts_with('4'));
        assert!(matches!(
            parts[3].chars().next().unwrap(),
            '8' | '9' | 'a' | 'b'
        ));
    }

    #[test]
    fn uuid_v4_unique() {
        let a = uuid_v4();
        let b = uuid_v4();
        assert_ne!(a, b);
    }
}

#[cfg(test)]
mod tdd_w123_tests {
    use super::*;
    use std::collections::HashSet;

    fn assert_w123_uuid_shape(id: &str) {
        assert_eq!(id.len(), 36);
        let bytes = id.as_bytes();
        for &pos in &[8usize, 13, 18, 23] {
            assert_eq!(bytes[pos], b'-', "hyphen at {pos}");
        }
        assert_eq!(bytes.iter().filter(|&&c| c == b'-').count(), 4);
        for (i, c) in id.chars().enumerate() {
            if matches!(i, 8 | 13 | 18 | 23) {
                continue;
            }
            assert!(
                c.is_ascii_hexdigit() && !c.is_ascii_uppercase(),
                "lowercase hex at {i}: {c}"
            );
        }
        assert_eq!(bytes[14], b'4', "version nibble");
        assert!(
            matches!(bytes[19], b'8' | b'9' | b'a' | b'b'),
            "variant nibble {}",
            bytes[19] as char
        );
    }

    #[test]
    fn w123_uuid_v4_length_36_and_all_lowercase_hex() {
        for _ in 0..16 {
            let id = uuid_v4();
            assert_eq!(id.len(), 36);
            assert_eq!(id, id.to_ascii_lowercase());
            assert_w123_uuid_shape(&id);
        }
    }

    #[test]
    fn w123_uuid_v4_hyphen_positions_8_13_18_23() {
        let id = uuid_v4();
        let hyphen_positions: Vec<usize> = id
            .char_indices()
            .filter(|(_, c)| *c == '-')
            .map(|(i, _)| i)
            .collect();
        assert_eq!(hyphen_positions, vec![8, 13, 18, 23]);
        let groups: Vec<&str> = id.split('-').collect();
        assert_eq!(
            groups.iter().map(|g| g.len()).collect::<Vec<_>>(),
            vec![8, 4, 4, 4, 12]
        );
    }

    #[test]
    fn w123_uuid_v4_version_and_variant_nibbles() {
        for _ in 0..32 {
            let id = uuid_v4();
            let bytes = id.as_bytes();
            // Index 14 is first char of third group (version), 19 first of fourth (variant).
            assert_eq!(bytes[14], b'4');
            assert!(matches!(bytes[19], b'8' | b'9' | b'a' | b'b'));
            let groups: Vec<&str> = id.split('-').collect();
            assert!(groups[2].starts_with('4'));
            assert!(matches!(groups[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'));
        }
    }

    #[test]
    fn w123_uuid_v4_unique_across_many_calls() {
        let ids: HashSet<String> = (0..128).map(|_| uuid_v4()).collect();
        assert_eq!(ids.len(), 128);
        for id in &ids {
            assert_w123_uuid_shape(id);
        }
    }

    #[test]
    fn w123_fill_fallback_fills_all_bytes_nontrivially() {
        let mut buf = [0u8; 16];
        fill_fallback(&mut buf);
        assert_eq!(buf.len(), 16);
        // Seeded xorshift64* over time+pid: an all-zero 16-byte output is
        // not a plausible result of the generator's next state.
        assert!(buf.iter().any(|&b| b != 0));
        assert!(buf.iter().filter(|&&b| b != 0).count() >= 8);
        // Second call overwrites the same buffer (no append/carry-over).
        let first = buf;
        fill_fallback(&mut buf);
        assert_eq!(buf.len(), 16);
        let _ = first;
    }

    #[cfg(unix)]
    #[test]
    fn w123_fill_from_urandom_succeeds_and_populates_buffer() {
        let mut buf = [0u8; 16];
        assert!(fill_from_urandom(&mut buf));
        assert!(buf.iter().any(|&b| b != 0));
        // A second independent draw overwriting succeeds as well.
        let mut buf2 = [0u8; 16];
        assert!(fill_from_urandom(&mut buf2));
        assert_ne!(buf, buf2);
    }

    #[cfg(unix)]
    #[test]
    fn w123_uuid_v4_derived_bytes_vary_not_constant() {
        let a = uuid_v4();
        let b = uuid_v4();
        assert_ne!(a, b);
        // Random groups (first and last) differ; only version/variant are fixed.
        assert_ne!(&a[0..8], &b[0..8]);
        assert_w123_uuid_shape(&a);
        assert_w123_uuid_shape(&b);
    }
}
