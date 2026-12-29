// SPDX-License-Identifier: MIT

//! Minimal 44-byte WAV (RIFF/PCM s16le) writer used by providers that return raw PCM
//! (including OpenRouter's 24 kHz mono s16 PCM). Port of the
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

/// Decode the base64 payload from Player2 or OpenRouter.
///
/// Returns `None` on invalid input.
#[must_use]
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(input.as_bytes())
        .ok()
}

#[cfg(test)]
mod tdd_w006_tests {
    use super::{decode_base64, wav_from_pcm16};

    fn u16_at(bytes: &[u8], off: usize) -> u16 {
        u16::from_le_bytes(bytes[off..off + 2].try_into().unwrap())
    }

    fn u32_at(bytes: &[u8], off: usize) -> u32 {
        u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
    }

    fn assert_wav_header(wav: &[u8], pcm_len: usize, sample_rate: u32, channels: u16) {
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
        assert_eq!(
            decode_base64("-__-"),
            None,
            "URL-safe alphabet is not STANDARD"
        );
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
}
