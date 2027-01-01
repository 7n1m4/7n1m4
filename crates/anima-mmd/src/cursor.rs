// SPDX-License-Identifier: MIT

//! Bounds-checking little-endian cursor over an untrusted byte slice.

use crate::error::MmdError;

/// Internal cursor that bounds-checks every read.
///
/// `section` names the area currently being decoded and is reported in
/// [`MmdError::Truncated`] so failures point at the offending section.
pub(crate) struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
    section: &'static str,
}

impl<'a> Cursor<'a> {
    /// Create a cursor at the start of `buf`.
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self {
            buf,
            pos: 0,
            section: "header",
        }
    }

    /// Set the section name reported in errors.
    pub(crate) fn set_section(&mut self, section: &'static str) {
        self.section = section;
    }

    /// Number of bytes not yet consumed.
    pub(crate) fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Read exactly `n` bytes (fixed-width fields such as the VMD name and
    /// interpolation blocks).
    pub(crate) fn take_bytes(&mut self, n: usize) -> Result<&'a [u8], MmdError> {
        self.take(n)
    }

    /// Read exactly 4 bytes (the magic).
    pub(crate) fn take_magic(&mut self) -> Result<[u8; 4], MmdError> {
        Ok(self.take(4)?.try_into().expect("4 bytes"))
    }

    /// Skip `n` bytes, failing with a typed error when out of input.
    pub(crate) fn skip(&mut self, n: usize) -> Result<(), MmdError> {
        self.take(n)?;
        Ok(())
    }

    /// Take the next `n` bytes.
    fn take(&mut self, n: usize) -> Result<&'a [u8], MmdError> {
        if self.buf.len() - self.pos < n {
            return Err(MmdError::Truncated { at: self.section });
        }
        let out = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    /// Read a single `u8`.
    pub(crate) fn u8(&mut self) -> Result<u8, MmdError> {
        Ok(self.take(1)?[0])
    }

    /// Read a single `u16` (little-endian).
    pub(crate) fn u16(&mut self) -> Result<u16, MmdError> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().expect("2 bytes"),
        ))
    }

    /// Read a single `i16` (little-endian).
    pub(crate) fn i16(&mut self) -> Result<i16, MmdError> {
        Ok(i16::from_le_bytes(
            self.take(2)?.try_into().expect("2 bytes"),
        ))
    }

    /// Read a single `u32` (little-endian).
    pub(crate) fn u32(&mut self) -> Result<u32, MmdError> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }

    /// Read a single `i32` (little-endian).
    pub(crate) fn i32(&mut self) -> Result<i32, MmdError> {
        Ok(i32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }

    /// Read a single `f32` (little-endian).
    pub(crate) fn f32(&mut self) -> Result<f32, MmdError> {
        Ok(f32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }

    /// Read `n` consecutive `f32`s into an array.
    pub(crate) fn f32_array<const N: usize>(&mut self) -> Result<[f32; N], MmdError> {
        let mut out = [0.0; N];
        for slot in &mut out {
            *slot = self.f32()?;
        }
        Ok(out)
    }

    /// Read a signed PMX index of the given byte `size` (1, 2 or 4).
    ///
    /// Returns the raw value sign-extended to `i32`; `-1` (all ones) means
    /// "no reference" everywhere PMX uses this idiom.
    pub(crate) fn index_signed(&mut self, size: u8) -> Result<i32, MmdError> {
        match size {
            1 => Ok(self.u8()? as i8 as i32),
            2 => Ok(self.i16()? as i32),
            4 => Ok(self.i32()?),
            _ => Err(MmdError::InvalidData("index size must be 1, 2 or 4")),
        }
    }

    /// Read an unsigned PMX index of the given byte `size` (1, 2 or 4).
    ///
    /// Used for face indices, which PMX stores unsigned.
    pub(crate) fn index_unsigned(&mut self, size: u8) -> Result<u32, MmdError> {
        match size {
            1 => Ok(self.u8()? as u32),
            2 => Ok(self.u16()? as u32),
            4 => Ok(self.u32()?),
            _ => Err(MmdError::InvalidData("index size must be 1, 2 or 4")),
        }
    }

    /// Read a length-prefixed string (`i32` byte length + bytes) and decode it
    /// with `encoding`.
    ///
    /// Invalid byte sequences are replaced with U+FFFD (lossy) so a single
    /// bad byte in a texture path cannot sink the whole model.
    pub(crate) fn string(
        &mut self,
        encoding: crate::model::PmxEncoding,
    ) -> Result<String, MmdError> {
        let len = self.i32()?;
        if len < 0 {
            return Err(MmdError::InvalidData("negative string byte length"));
        }
        let len = len as usize;
        if len > self.remaining() {
            return Err(MmdError::Truncated { at: self.section });
        }
        let raw = self.take(len)?;
        Ok(decode_string(raw, encoding))
    }
}

/// Decode a PMX string payload.
///
/// UTF-8-flagged strings are validated first and decoded as-is when valid.
/// Invalid UTF-8 is retried as CP932 via `encoding_rs::SHIFT_JIS` for Japanese
/// exports that mislabel Shift-JIS text as UTF-8.
fn decode_string(raw: &[u8], encoding: crate::model::PmxEncoding) -> String {
    match encoding {
        crate::model::PmxEncoding::Utf8 => match std::str::from_utf8(raw) {
            Ok(text) => text.to_owned(),
            Err(_) => match encoding_rs::SHIFT_JIS
                .decode_without_bom_handling_and_without_replacement(raw)
            {
                Some(text) => text.into_owned(),
                None => encoding_rs::SHIFT_JIS
                    .decode_without_bom_handling(raw)
                    .0
                    .into_owned(),
            },
        },
        crate::model::PmxEncoding::Utf16Le => {
            let (chunks, remainder) = raw.as_chunks::<2>();
            let mut units =
                std::char::decode_utf16(chunks.iter().map(|c| u16::from_le_bytes([c[0], c[1]])))
                    .map(|r| r.unwrap_or('\u{FFFD}'))
                    .collect::<String>();
            if !remainder.is_empty() {
                units.push('\u{FFFD}');
            }
            units
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_string, Cursor};
    use crate::error::MmdError;
    use crate::model::PmxEncoding;

    #[test]
    fn cp932_japanese_name_decodes_before_matching() {
        assert_eq!(decode_string(&[0x82, 0xa0], PmxEncoding::Utf8), "あ");
        assert_eq!(
            decode_string(
                &[0x82, 0xdc, 0x82, 0xce, 0x82, 0xbd, 0x82, 0xab],
                PmxEncoding::Utf8
            ),
            "まばたき"
        );
    }

    #[test]
    fn truncated_length_prefixed_cp932_string_is_truncated() {
        // Declares 4 bytes (two CP932 kana) but only the first kana is present.
        let mut cursor = Cursor::new(&[4, 0, 0, 0, 0x82, 0xa0]);
        assert!(matches!(
            cursor.string(PmxEncoding::Utf8),
            Err(MmdError::Truncated { .. })
        ));
        assert_eq!(cursor.remaining(), 2);
    }

    #[test]
    fn signed_and_unsigned_indices_decode_same_width_differently() {
        // PMX bone/material indices are signed (-1 = no reference); face
        // indices are unsigned. Same bytes must not sign-flip, and both
        // readers must consume exactly `size` bytes.
        for (size, unsigned) in [(1u8, 255u32), (2, 65535), (4, u32::MAX)] {
            let mut bytes = [0xFF; 5];
            bytes[size as usize] = 0x42;
            let mut signed = Cursor::new(&bytes);
            assert_eq!(signed.index_signed(size).unwrap(), -1);
            assert_eq!(signed.u8().unwrap(), 0x42);
            let mut unsigned_cursor = Cursor::new(&bytes);
            assert_eq!(unsigned_cursor.index_unsigned(size).unwrap(), unsigned);
            assert_eq!(unsigned_cursor.u8().unwrap(), 0x42);
        }
    }

    #[test]
    fn decodes_utf8_cp932_fallback_and_broken_utf16() {
        let utf8 = "あいうえお";
        assert_eq!(decode_string(utf8.as_bytes(), PmxEncoding::Utf8), utf8);

        // `あ` in CP932/Shift-JIS, often mislabeled as UTF-8 by JP exports.
        assert_eq!(decode_string(&[0x82, 0xA0], PmxEncoding::Utf8), "あ");

        assert_eq!(
            decode_string(&[0x42, 0x00, 0x30], PmxEncoding::Utf16Le),
            "B\u{FFFD}"
        );
    }
}

#[cfg(test)]
mod tdd_w125_tests {
    use super::*;
    use crate::model::PmxEncoding;

    fn is_truncated_at<T>(result: Result<T, MmdError>, at: &'static str) -> bool {
        matches!(result, Err(MmdError::Truncated { at: seen }) if seen == at)
    }

    fn is_invalid<T>(result: Result<T, MmdError>, message: &'static str) -> bool {
        matches!(result, Err(MmdError::InvalidData(seen)) if seen == message)
    }

    #[test]
    fn sequential_scalars_decode_little_endian_and_remaining_shrinks() {
        // 0x2A | u16 0x1234 | i16 -2 | u32 0xDEADBEEF | i32 -1, all LE.
        let buf = [
            0x2A, 0x34, 0x12, 0xFE, 0xFF, 0xEF, 0xBE, 0xAD, 0xDE, 0xFF, 0xFF, 0xFF, 0xFF,
        ];
        let mut c = Cursor::new(&buf);
        assert_eq!(c.remaining(), 13);
        assert_eq!(c.u8().unwrap(), 0x2A);
        assert_eq!(c.remaining(), 12);
        assert_eq!(c.u16().unwrap(), 0x1234);
        assert_eq!(c.remaining(), 10);
        assert_eq!(c.i16().unwrap(), -2);
        assert_eq!(c.remaining(), 8);
        assert_eq!(c.u32().unwrap(), 0xDEAD_BEEF);
        assert_eq!(c.remaining(), 4);
        assert_eq!(c.i32().unwrap(), -1);
        assert_eq!(c.remaining(), 0);
        assert!(is_truncated_at(c.u8(), "header"));
    }

    #[test]
    fn truncated_reads_report_section_and_do_not_consume() {
        // Default section is "header" before any set_section call.
        assert!(is_truncated_at(Cursor::new(&[]).u8(), "header"));

        // Every fixed-width read fails with the configured section name and
        // leaves pos untouched, so the available prefix stays readable.
        let mut c = Cursor::new(&[0x2A]);
        c.set_section("vertices");
        assert!(is_truncated_at(c.u16(), "vertices"));
        assert!(is_truncated_at(c.i16(), "vertices"));
        assert_eq!(c.remaining(), 1);
        assert_eq!(c.u8().unwrap(), 0x2A);
        assert!(is_truncated_at(c.u8(), "vertices"));

        let mut c = Cursor::new(&[1, 2, 3]);
        c.set_section("bones");
        assert!(is_truncated_at(c.u32(), "bones"));
        assert!(is_truncated_at(c.i32(), "bones"));
        assert!(is_truncated_at(c.f32(), "bones"));
        assert!(is_truncated_at(c.take_bytes(4), "bones"));
        assert_eq!(c.remaining(), 3);
        assert_eq!(c.take_bytes(3).unwrap(), &[1, 2, 3]);
        assert_eq!(c.remaining(), 0);
    }

    #[test]
    fn take_magic_skip_and_take_bytes_boundaries() {
        let mut c = Cursor::new(b"PMX \x01\x02");
        c.set_section("header");
        assert_eq!(c.take_magic().unwrap(), *b"PMX ");
        assert_eq!(c.remaining(), 2);
        assert_eq!(c.skip(0).unwrap(), ());
        assert_eq!(c.take_bytes(0).unwrap(), &[] as &[u8]);
        assert_eq!(c.remaining(), 2);
        c.skip(2).unwrap();
        assert_eq!(c.remaining(), 0);
        assert!(is_truncated_at(c.skip(1), "header"));

        // Short magic is truncated (not BadMagic: that is the caller's check),
        // and the consumed prefix stays put for a retry with take_bytes.
        let mut short = Cursor::new(b"PMX");
        short.set_section("header");
        assert!(is_truncated_at(short.take_magic(), "header"));
        assert_eq!(short.take_bytes(3).unwrap(), b"PMX");

        // Skip past EOF fails without advancing.
        let mut c = Cursor::new(&[9, 8, 7]);
        c.set_section("bones");
        assert!(is_truncated_at(c.skip(4), "bones"));
        assert_eq!(c.remaining(), 3);
        assert_eq!(c.u8().unwrap(), 9);
    }

    #[test]
    fn f32_array_reads_exactly_n_and_partial_failure_keeps_prefix_consumed() {
        // 1.0, -0.0, 2.5 as LE f32 bit patterns.
        let buf = [
            0x00, 0x00, 0x80, 0x3F, 0x00, 0x00, 0x00, 0x80, 0x00, 0x00, 0x20, 0x40,
        ];
        let mut c = Cursor::new(&buf);
        assert_eq!(c.f32_array::<0>().unwrap(), []);
        assert_eq!(c.remaining(), 12);
        let values = c.f32_array::<3>().unwrap();
        assert_eq!(values[0], 1.0);
        assert_eq!(values[1].to_bits(), (-0.0f32).to_bits());
        assert_eq!(values[2], 2.5);
        assert_eq!(c.remaining(), 0);

        // Second element truncated: first element was consumed, the two
        // leftover bytes remain readable.
        let mut partial = Cursor::new(&buf[..6]);
        partial.set_section("vertices");
        assert!(is_truncated_at(partial.f32_array::<2>(), "vertices"));
        assert_eq!(partial.remaining(), 2);
        assert_eq!(partial.u8().unwrap(), 0x00);

        // Special values survive the LE round trip.
        let mut specials = Cursor::new(&[0x00, 0x00, 0x80, 0x7F, 0x00, 0x00, 0xC0, 0x7F]);
        assert_eq!(specials.f32().unwrap(), f32::INFINITY);
        let nan = specials.f32().unwrap();
        assert!(nan.is_nan());
        assert_eq!(nan.to_bits(), 0x7FC0_0000);
    }

    #[test]
    fn indices_sign_extend_and_decode_positive_values_at_every_size() {
        // size 1: 0x80 is -128 signed, 128 unsigned.
        assert_eq!(Cursor::new(&[0x80]).index_signed(1).unwrap(), -128);
        assert_eq!(Cursor::new(&[0x80]).index_unsigned(1).unwrap(), 128);
        assert_eq!(Cursor::new(&[0x7F]).index_signed(1).unwrap(), 127);

        // size 2 (LE): 0x1234 = 4660; 0xFF80 = -128 signed.
        assert_eq!(Cursor::new(&[0x34, 0x12]).index_signed(2).unwrap(), 4660);
        assert_eq!(Cursor::new(&[0x34, 0x12]).index_unsigned(2).unwrap(), 4660);
        assert_eq!(Cursor::new(&[0x80, 0xFF]).index_signed(2).unwrap(), -128);

        // size 4 (LE): 0xFFFFFFFB is -5 signed, 4294967291 unsigned.
        let neg5 = [0xFB, 0xFF, 0xFF, 0xFF];
        assert_eq!(Cursor::new(&neg5).index_signed(4).unwrap(), -5);
        assert_eq!(Cursor::new(&neg5).index_unsigned(4).unwrap(), 4_294_967_291);

        // Each read consumes exactly `size` bytes.
        let mut c = Cursor::new(&[0x34, 0x12, 0x99]);
        assert_eq!(c.index_unsigned(2).unwrap(), 4660);
        assert_eq!(c.u8().unwrap(), 0x99);
    }

    #[test]
    fn invalid_index_sizes_are_rejected_without_consuming() {
        for size in [0u8, 3, 5, 255] {
            let mut signed = Cursor::new(&[0x42, 0x43]);
            assert!(is_invalid(
                signed.index_signed(size),
                "index size must be 1, 2 or 4"
            ));
            assert_eq!(signed.remaining(), 2);
            assert_eq!(signed.u8().unwrap(), 0x42);

            let mut unsigned = Cursor::new(&[0x42, 0x43]);
            assert!(is_invalid(
                unsigned.index_unsigned(size),
                "index size must be 1, 2 or 4"
            ));
            assert_eq!(unsigned.remaining(), 2);
            assert_eq!(unsigned.u8().unwrap(), 0x42);
        }

        // A valid size on a short buffer is Truncated, not InvalidData.
        let mut short = Cursor::new(&[0x01]);
        short.set_section("faces");
        assert!(is_truncated_at(short.index_unsigned(4), "faces"));
        assert_eq!(short.remaining(), 1);
    }

    #[test]
    fn negative_and_truncated_string_lengths_are_sectioned() {
        // Length -1 (FF FF FF FF): InvalidData; the 4 length bytes are
        // consumed but the following byte is untouched.
        let mut neg = Cursor::new(&[0xFF, 0xFF, 0xFF, 0xFF, 0x41]);
        neg.set_section("bones");
        assert!(is_invalid(
            neg.string(PmxEncoding::Utf8),
            "negative string byte length"
        ));
        assert_eq!(neg.remaining(), 1);
        assert_eq!(neg.u8().unwrap(), 0x41);

        // i32::MIN as a length is negative too, not a huge allocation.
        let mut min = Cursor::new(&[0x00, 0x00, 0x00, 0x80]);
        assert!(is_invalid(
            min.string(PmxEncoding::Utf16Le),
            "negative string byte length"
        ));
        assert_eq!(min.remaining(), 0);

        // Length prefix itself truncated: reports the section.
        let mut short_len = Cursor::new(&[3, 0]);
        short_len.set_section("materials");
        assert!(is_truncated_at(
            short_len.string(PmxEncoding::Utf8),
            "materials"
        ));
        assert_eq!(short_len.remaining(), 2);

        // Declared payload longer than remaining: Truncated at the section.
        let mut short_body = Cursor::new(&[5, 0, 0, 0, b'a', b'b']);
        short_body.set_section("materials");
        assert!(is_truncated_at(
            short_body.string(PmxEncoding::Utf8),
            "materials"
        ));
        assert_eq!(short_body.remaining(), 2);
    }

    #[test]
    fn string_via_cursor_prefers_utf8_falls_back_to_cp932_and_decodes_utf16() {
        // Valid UTF-8 wins even though the bytes are not valid Shift-JIS
        // for the same text: "あ" in UTF-8 is E3 81 82.
        let mut utf8 = Cursor::new(&[3, 0, 0, 0, 0xE3, 0x81, 0x82]);
        assert_eq!(utf8.string(PmxEncoding::Utf8).unwrap(), "あ");
        assert_eq!(utf8.remaining(), 0);

        // Same length prefix, CP932 bytes mislabeled as UTF-8: falls back.
        let mut cp932 = Cursor::new(&[2, 0, 0, 0, 0x82, 0xA0]);
        assert_eq!(cp932.string(PmxEncoding::Utf8).unwrap(), "あ");

        // Zero-length string decodes to empty and consumes only the prefix.
        let mut empty = Cursor::new(&[0, 0, 0, 0, 0x7E]);
        assert_eq!(empty.string(PmxEncoding::Utf8).unwrap(), "");
        assert_eq!(empty.u8().unwrap(), 0x7E);

        // UTF-16LE with a surrogate pair: "A" + U+1F600 (D83D DE00).
        let mut utf16 = Cursor::new(&[6, 0, 0, 0, 0x41, 0x00, 0x3D, 0xD8, 0x00, 0xDE]);
        assert_eq!(utf16.string(PmxEncoding::Utf16Le).unwrap(), "A\u{1F600}");
        assert_eq!(utf16.remaining(), 0);

        // Lone high surrogate and odd trailing byte each become U+FFFD.
        assert_eq!(
            decode_string(&[0x00, 0xD8], PmxEncoding::Utf16Le),
            "\u{FFFD}"
        );
        assert_eq!(decode_string(&[], PmxEncoding::Utf16Le), "");
        assert_eq!(decode_string(&[], PmxEncoding::Utf8), "");

        // Byte that is neither valid UTF-8 nor valid Shift-JIS: the
        // replacement fallback yields U+FFFD instead of an error.
        assert_eq!(decode_string(&[0xFF], PmxEncoding::Utf8), "\u{FFFD}");
    }
}
