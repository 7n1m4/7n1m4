// SPDX-License-Identifier: MIT

//! Minimal 44-byte WAV (RIFF/PCM s16le) writer used by providers that return raw PCM
//! (Gemini native and OpenRouter audio both emit 24 kHz mono s16 PCM). Port of the
//! `toWavFromPCM16` helper in `@proj-anima/audio/encoding`.

/// Wrap raw little-endian PCM16 bytes in a WAV header.
#[must_use]
pub fn wav_from_pcm16(pcm: &[u8], sample_rate: u32, channels: u16) -> Vec<u8> {
    let data_len = u32::try_from(pcm.len()).unwrap_or(u32::MAX);
    let byte_rate = sample_rate * u32::from(channels) * 2;
    let block_align = channels * 2;

    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

/// Decode a base64 string to bytes (used by Gemini/MiMo/Player2/OpenRouter payloads).
///
/// Returns `None` on invalid input.
#[must_use]
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(input.as_bytes())
        .ok()
}

/// Decode a hex string to bytes (used by MiniMax SSE audio chunks). Odd/invalid input yields `None`.
#[must_use]
pub fn decode_hex(input: &str) -> Option<Vec<u8>> {
    let clean = input.trim();
    if !clean.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    let bytes = clean.as_bytes();
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_val(pair[0])?;
        let lo = hex_val(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Lowercase hex encode (cache keys, signatures).
#[must_use]
pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(char::from(HEX[(b >> 4) as usize]));
        out.push(char::from(HEX[(b & 0x0f) as usize]));
    }
    out
}

#[cfg(test)]
mod tdd_w006_tests {
    use super::{decode_base64, decode_hex, encode_hex, wav_from_pcm16};

    fn u16_at(bytes: &[u8], off: usize) -> u16 {
        u16::from_le_bytes(bytes[off..off + 2].try_into().unwrap())
    }

    fn u32_at(bytes: &[u8], off: usize) -> u32 {
        u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
    }

    fn assert_wav_header(
        wav: &[u8],
        pcm_len: usize,
        sample_rate: u32,
        channels: u16,
    ) {
        assert_eq!(wav.len(), 44 + pcm_len);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32_at(wav, 4), 36 + pcm_len as u32);
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32_at(wav, 16), 16);
        assert_eq!(u16_at(wav, 20), 1, "audio format must be PCM");
        assert_eq!(u16_at(wav, 22), channels);
        assert_eq!(u32_at(wav, 24), sample_rate);
        assert_eq!(
            u32_at(wav, 28),
            sample_rate * u32::from(channels) * 2,
            "byte rate"
        );
        assert_eq!(u16_at(wav, 32), channels * 2, "block align");
        assert_eq!(u16_at(wav, 34), 16, "bits per sample");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32_at(wav, 40), pcm_len as u32);
    }

    #[test]
    fn wav_mono_24k_header_fields_exact() {
        let pcm = [0x01u8, 0x02, 0x03, 0x04];
        let wav = wav_from_pcm16(&pcm, 24_000, 1);
        assert_wav_header(&wav, pcm.len(), 24_000, 1);
        assert_eq!(u32_at(&wav, 28), 48_000);
        assert_eq!(u16_at(&wav, 32), 2);
        assert_eq!(&wav[44..], &pcm[..]);
    }

    #[test]
    fn wav_stereo_44100_header_and_payload() {
        let pcm: Vec<u8> = (0u8..=255).collect();
        let wav = wav_from_pcm16(&pcm, 44_100, 2);
        assert_wav_header(&wav, pcm.len(), 44_100, 2);
        assert_eq!(u32_at(&wav, 28), 176_400);
        assert_eq!(u16_at(&wav, 32), 4);
        assert_eq!(&wav[44..], &pcm[..]);
    }

    #[test]
    fn wav_empty_pcm_has_header_only() {
        let wav = wav_from_pcm16(&[], 16_000, 1);
        assert_wav_header(&wav, 0, 16_000, 1);
        assert_eq!(u32_at(&wav, 4), 36);
        assert!(wav[44..].is_empty());
    }

    #[test]
    fn wav_six_channel_byte_rate_and_block_align() {
        let pcm = [0xffu8, 0x00, 0x7f, 0x80, 0x42];
        let wav = wav_from_pcm16(&pcm, 48_000, 6);
        assert_wav_header(&wav, pcm.len(), 48_000, 6);
        assert_eq!(u32_at(&wav, 28), 48_000 * 6 * 2);
        assert_eq!(u16_at(&wav, 32), 12);
        assert_eq!(&wav[44..], &pcm[..]);
    }

    #[test]
    fn wav_odd_length_payload_preserved_verbatim() {
        let pcm = [0xabu8, 0xcd, 0xef];
        let wav = wav_from_pcm16(&pcm, 8_000, 1);
        assert_eq!(wav.len(), 47);
        assert_eq!(u32_at(&wav, 4), 39);
        assert_eq!(u32_at(&wav, 40), 3);
        assert_eq!(&wav[44..], &pcm[..]);
    }

    #[test]
    fn wav_zero_sample_rate_and_channels_propagate_formula() {
        let wav = wav_from_pcm16(&[1, 2], 0, 0);
        assert_eq!(u32_at(&wav, 24), 0);
        assert_eq!(u32_at(&wav, 28), 0);
        assert_eq!(u16_at(&wav, 22), 0);
        assert_eq!(u16_at(&wav, 32), 0);
        assert_eq!(&wav[44..], &[1, 2][..]);
    }

    #[test]
    fn decode_base64_padded_standard_strings() {
        assert_eq!(decode_base64(""), Some(Vec::<u8>::new()));
        assert_eq!(decode_base64("aGk="), Some(b"hi".to_vec()));
        assert_eq!(decode_base64("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(decode_base64("AAEC"), Some(vec![0, 1, 2]));
        assert_eq!(decode_base64("AAAA"), Some(vec![0, 0, 0]));
        // '+' and '/' are the standard-alphabet specials (not URL-safe '-','_').
        assert_eq!(decode_base64("+//+"), Some(vec![0xfb, 0xff, 0xfe]));
        assert_eq!(decode_base64("+/8="), Some(vec![0xfb, 0xff]));
    }

    #[test]
    fn decode_base64_invalid_input_returns_none() {
        assert_eq!(decode_base64("!!!"), None);
        assert_eq!(decode_base64("aGVs*bG8="), None);
        assert_eq!(decode_base64("aGVsbG8*"), None);
        assert_eq!(decode_base64("===="), None);
        assert_eq!(decode_base64("a==="), None);
        assert_eq!(decode_base64("-__-"), None, "URL-safe alphabet is not STANDARD");
    }

    #[test]
    fn decode_base64_unpadded_and_whitespace_return_none() {
        // STANDARD requires canonical padding.
        assert_eq!(decode_base64("aGVsbG8"), None);
        assert_eq!(decode_base64("aGk"), None);
        assert_eq!(decode_base64("aGVsbG8=="), None);
        // Whitespace anywhere is not skipped by the standard engine.
        assert_eq!(decode_base64(" aGVsbG8="), None);
        assert_eq!(decode_base64("aGVsbG8= "), None);
        assert_eq!(decode_base64("aGVs bG8="), None);
        assert_eq!(decode_base64("aGVsbG8=\n"), None);
    }

    #[test]
    fn decode_hex_lowercase_uppercase_and_mixed() {
        assert_eq!(decode_hex("00ffab"), Some(vec![0x00, 0xff, 0xab]));
        assert_eq!(decode_hex("00FFAB"), Some(vec![0x00, 0xff, 0xab]));
        assert_eq!(decode_hex("09afAF"), Some(vec![0x09, 0xaf, 0xaf]));
        assert_eq!(decode_hex("0123456789"), Some(vec![0x01, 0x23, 0x45, 0x67, 0x89]));
        assert_eq!(
            decode_hex("abcdefABCDEF"),
            Some(vec![0xab, 0xcd, 0xef, 0xab, 0xcd, 0xef])
        );
        assert_eq!(decode_hex("deadBEEF"), Some(vec![0xde, 0xad, 0xbe, 0xef]));
    }

    #[test]
    fn decode_hex_empty_and_surrounding_whitespace() {
        assert_eq!(decode_hex(""), Some(Vec::<u8>::new()));
        assert_eq!(decode_hex("   "), Some(Vec::<u8>::new()));
        assert_eq!(decode_hex("\t\n  \r"), Some(Vec::<u8>::new()));
        assert_eq!(decode_hex("  ab12  "), Some(vec![0xab, 0x12]));
        assert_eq!(decode_hex("\t00ff\n"), Some(vec![0x00, 0xff]));
    }

    #[test]
    fn decode_hex_odd_length_returns_none() {
        for s in ["a", "abc", "abcde", "0", "12345"] {
            assert_eq!(decode_hex(s), None, "odd-length {s:?} must be None");
        }
        // Trimming happens first, so padded odd content is still odd.
        assert_eq!(decode_hex("  abc  "), None);
        assert_eq!(decode_hex(" abcde "), None);
    }

    #[test]
    fn decode_hex_invalid_chars_in_either_nibble_return_none() {
        // Boundaries around each valid range, plus punctuation and letters past 'f'.
        for bad in ['g', 'G', 'z', 'Z', '/', ':', '@', '`', '-', '_', '.', ' ', '*'] {
            let hi_bad = format!("{bad}0");
            let lo_bad = format!("0{bad}");
            assert_eq!(decode_hex(&hi_bad), None, "invalid hi nibble {bad:?}");
            assert_eq!(decode_hex(&lo_bad), None, "invalid lo nibble {bad:?}");
            assert_eq!(decode_hex(&format!("ab{bad}c")), None);
            assert_eq!(decode_hex(&format!("ab0{bad}")), None);
        }
    }

    #[test]
    fn decode_hex_non_ascii_returns_none() {
        // 'é' and '€' are multi-byte UTF-8; every byte is outside 0-9/a-f/A-F.
        assert_eq!(decode_hex("éé"), None);
        assert_eq!(decode_hex("abéé"), None);
        assert_eq!(decode_hex("€€"), None);
        assert_eq!(decode_hex("é0"), None);
        assert_eq!(decode_hex("0é"), None);
    }

    #[test]
    fn decode_hex_internal_whitespace_returns_none() {
        assert_eq!(decode_hex("ab cd"), None);
        assert_eq!(decode_hex("ab c"), None);
        assert_eq!(decode_hex("a b0"), None);
        assert_eq!(decode_hex("ab\tc"), None);
    }

    #[test]
    fn encode_hex_empty_and_known_bytes() {
        assert_eq!(encode_hex(&[]), "");
        assert_eq!(encode_hex(&[0x00]), "00");
        assert_eq!(encode_hex(&[0xff]), "ff");
        assert_eq!(encode_hex(&[0xab, 0xcd]), "abcd");
        assert_eq!(
            encode_hex(&[0x00, 0x12, 0xab, 0xff, 0x0f, 0xf0, 0x9a]),
            "0012abff0ff09a"
        );
        assert_eq!(encode_hex(b"hello"), "68656c6c6f");
    }

    #[test]
    fn encode_hex_all_nibbles_lowercase() {
        let bytes: Vec<u8> = (0u16..=255).map(|v| v as u8).collect();
        let encoded = encode_hex(&bytes);
        assert_eq!(encoded.len(), 512);
        assert!(encoded.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_eq!(&encoded[0..8], "00010203");
        assert_eq!(&encoded[18..22], "090a");
        assert_eq!(&encoded[198..202], "6364");
        assert_eq!(&encoded[504..], "fcfdfeff");
        // Every high nibble 0..=f and low nibble 0..=f appears in order.
        for n in 0u8..=15 {
            let hi = format!("{n:x}0");
            let lo = format!("0{n:x}");
            assert!(encoded.contains(&hi), "missing {hi}");
            assert!(encoded.contains(&lo), "missing {lo}");
        }
    }

    #[test]
    fn hex_round_trip_all_256_byte_values() {
        let bytes: Vec<u8> = (0u16..=255).map(|v| v as u8).collect();
        let encoded = encode_hex(&bytes);
        assert_eq!(decode_hex(&encoded), Some(bytes.clone()));
        assert_eq!(decode_hex(&encoded.to_uppercase()), Some(bytes));
    }

    #[test]
    fn hex_round_trip_selected_values_and_uppercase_decode() {
        let cases: Vec<Vec<u8>> = vec![
            vec![],
            vec![0],
            vec![255],
            vec![0xde, 0xad, 0xbe, 0xef],
            (0u8..=15).collect(),
        ];
        for bytes in cases {
            assert_eq!(decode_hex(&encode_hex(&bytes)), Some(bytes.clone()));
            assert_eq!(decode_hex(&encode_hex(&bytes).to_uppercase()), Some(bytes));
        }
    }
}
