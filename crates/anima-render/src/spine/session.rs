// SPDX-License-Identifier: MIT
//! C ABI spine shell shim: `anima_spine_load_zip` loads a ZIP bundle into
//! the C++ contract's existing session (`cpp/spine_shell.{h,cpp}`, called
//! from `cpp/render_contract.cpp`). No Rust wrapper type is exposed.

use crate::spine_native::raster::{raster_from_bundle, AnimaSpineRaster};
use std::ffi::{c_void, CStr};
use std::os::raw::{c_char, c_int};
use std::path::Path;

/// Opaque spine-cpp session handle.
#[repr(C)]
pub struct airi_spine_session {
    _private: [u8; 0],
}

extern "C" {
    /// Animation names for a loaded session (declared for completeness;
    /// the shim only loads). Count/name are the 2-arg C forms in
    /// `cpp/spine_shell.h`; the duration variant is C++-only.
    fn airi_spine_load(
        session: *mut airi_spine_session,
        skel: *const u8,
        skel_len: usize,
        skel_is_binary: c_int,
        atlas_text: *const c_char,
        atlas_len: usize,
    ) -> c_int;
    fn airi_spine_last_error(session: *mut airi_spine_session) -> *const c_char;
}

fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // Safety: the shell guarantees NUL-terminated, session-owned pointers.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

/// Write a NUL-terminated diagnostic into `error` (capacity `error_cap`),
/// truncating as needed. Null buffer or zero capacity is a no-op (the
/// previous `error_cap - 1` underflowed for a zero capacity).
fn write_error(error: *mut c_char, error_cap: usize, message: &str) {
    if error.is_null() || error_cap == 0 {
        return;
    }
    let count = message.len().min(error_cap - 1);
    // Safety: caller guarantees `error_cap` writable bytes at `error`.
    unsafe {
        std::ptr::copy_nonoverlapping(message.as_ptr(), error.cast::<u8>(), count);
        *error.add(count) = 0;
    }
}

/// Load a ZIP into the C++ contract's existing session. The caller owns the
/// session, the archive slice and a writable, nonempty diagnostic buffer.
/// Null `session`/`path`/`bytes` or a zero `error_cap` fail cleanly (0)
/// instead of dereferencing or underflowing.
///
/// # Safety
/// `path` must be NUL-terminated (or null, failing cleanly), `bytes` must
/// cover `len` bytes (or be null, failing cleanly), and `error` must cover
/// `error_cap` writable bytes (or be null).
#[no_mangle]
pub unsafe extern "C" fn anima_spine_load_zip(
    session: *mut airi_spine_session,
    path: *const c_char,
    bytes: *const u8,
    len: usize,
    error: *mut c_char,
    error_cap: usize,
) -> c_int {
    unsafe {
        anima_spine_load_zip_and_raster(
            session,
            path,
            bytes,
            len,
            error,
            error_cap,
            std::ptr::null(),
            1.0,
            std::ptr::null_mut(),
        )
    }
}

/// In addition to `anima_spine_load_zip`'s safety requirements, `cache_root`
/// must be null or point to the caller's live `&Path` and `out_raster` must
/// be null or writable. Neither borrow survives the load.
#[no_mangle]
unsafe extern "C" fn anima_spine_load_zip_and_raster(
    session: *mut airi_spine_session,
    path: *const c_char,
    bytes: *const u8,
    len: usize,
    error: *mut c_char,
    error_cap: usize,
    cache_root: *const c_void,
    render_scale: f32,
    out_raster: *mut *mut AnimaSpineRaster,
) -> c_int {
    if session.is_null() || path.is_null() || bytes.is_null() || len == 0 {
        write_error(error, error_cap, "airi_render_load: null argument");
        return 0;
    }
    // Safety: validity checked above; caller guarantees the slices.
    let path = unsafe { CStr::from_ptr(path) }.to_string_lossy();
    let name = std::path::Path::new(path.as_ref())
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("model");
    // Safety: non-null and `len > 0` checked above; caller guarantees cover.
    let archive = unsafe { std::slice::from_raw_parts(bytes, len) };
    let root = unsafe { cache_root.cast::<&Path>().as_ref().copied() };
    let bundle = crate::bundle::load_cache_root(root)
        .and_then(|root| crate::bundle::ModelBundle::open_bytes_with_root(archive, name, &root));
    let result = bundle.and_then(|bundle| {
        let layout = bundle
            .spine_layout()
            .ok_or_else(|| anyhow::anyhow!("missing Spine skeleton or atlas"))?;
        let read = |path: &str| {
            let entry = bundle
                .entries
                .iter()
                .find(|e| e.zip_path == path)
                .ok_or_else(|| anyhow::anyhow!("missing Spine entry {path}"))?;
            bundle.read_entry(entry)
        };
        let skeleton = read(&layout.skeleton_zip_path)?;
        let atlas = read(&layout.atlas_zip_path)?;
        if skeleton.len() > i32::MAX as usize || atlas.len() > i32::MAX as usize {
            anyhow::bail!("Spine entry exceeds runtime size limit");
        }
        // Safety: `session` non-null (checked); both slices are owned
        // Vec<u8> alive for the call; sizes bounded above.
        if unsafe {
            airi_spine_load(
                session,
                skeleton.as_ptr(),
                skeleton.len(),
                c_int::from(layout.skeleton_binary),
                atlas.as_ptr().cast(),
                atlas.len(),
            )
        } == 0
        {
            anyhow::bail!(
                "{}",
                cstr_to_string(unsafe { airi_spine_last_error(session) })
            );
        }
        // The session and its texture pages must use the very same extraction.
        if !out_raster.is_null() {
            unsafe { out_raster.write(raster_from_bundle(&bundle, render_scale)) };
        }
        Ok(())
    });
    if let Err(err) = result {
        write_error(error, error_cap, &format!("airi_render_load: {err:#}"));
        return 0;
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::io::Write;

    /// NUL-terminated slice view of a raw error buffer, for assertions.
    fn error_text(buf: &[c_char]) -> String {
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        buf[..end]
            .iter()
            .map(|b| *b as u8 as char)
            .collect::<String>()
    }

    /// Build a ZIP archive in memory from `(name, bytes)` entries.
    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, data) in entries {
                writer.start_file(*name, options).expect("start zip member");
                writer.write_all(data).expect("write zip member");
            }
            writer.finish().expect("finish zip");
        }
        buf.into_inner()
    }

    #[test]
    fn write_error_respects_capacity_boundaries() {
        // error_cap == 0: no write, no underflow (`cap - 1` would wrap).
        let mut guard = [b'X' as c_char; 4];
        write_error(guard.as_mut_ptr(), 0, "message");
        assert!(guard.iter().all(|b| *b == b'X' as c_char));

        // Null buffer is a no-op at any capacity.
        write_error(std::ptr::null_mut(), 0, "message");
        write_error(std::ptr::null_mut(), 16, "message");

        // error_cap == 1: writes the NUL terminator only.
        let mut tiny = [b'X' as c_char; 1];
        write_error(tiny.as_mut_ptr(), 1, "message");
        assert_eq!(tiny[0], 0);

        // Small cap truncates cleanly and stays NUL-terminated.
        let mut buf = [b'X' as c_char; 12];
        write_error(buf.as_mut_ptr(), 12, "airi_render_load: null argument");
        assert_eq!(buf[11], 0, "last byte is the NUL terminator");
        assert_eq!(error_text(&buf), "airi_render");
        assert!(
            buf[..11].iter().all(|b| *b != 0i8),
            "no early NUL inside the truncated prefix"
        );

        // Exact fit: message plus NUL fills the buffer.
        let mut exact = [b'X' as c_char; 6];
        write_error(exact.as_mut_ptr(), 6, "hello");
        assert_eq!(error_text(&exact), "hello");
    }

    #[test]
    fn load_zip_null_arguments_fail_cleanly() {
        let path = CString::new("model.zip").unwrap();
        let bytes = b"PK\x03\x04 placeholder-zip-bytes";
        let mut error = [0 as c_char; 256];

        // Null session.
        let rc = unsafe {
            anima_spine_load_zip(
                std::ptr::null_mut(),
                path.as_ptr(),
                bytes.as_ptr(),
                bytes.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        assert_eq!(rc, 0);
        assert!(
            error_text(&error).contains("null argument"),
            "got: {:?}",
            error_text(&error)
        );

        // Null path (session still null-free: use a dangling-free fake
        // by passing a valid non-null pointer never dereferenced
        // because the null-path check returns first... actually the
        // guard checks session first, so use a live allocation as the
        // opaque session pointer; it is never dereferenced on the
        // null-path early return).
        let mut session_storage = [0u8; 8];
        let session = session_storage.as_mut_ptr().cast::<airi_spine_session>();
        for b in error.iter_mut() {
            *b = 0;
        }
        let rc = unsafe {
            anima_spine_load_zip(
                session,
                std::ptr::null(),
                bytes.as_ptr(),
                bytes.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        assert_eq!(rc, 0);
        assert!(error_text(&error).contains("null argument"));

        // Null bytes.
        for b in error.iter_mut() {
            *b = 0;
        }
        let rc = unsafe {
            anima_spine_load_zip(
                session,
                path.as_ptr(),
                std::ptr::null(),
                bytes.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        assert_eq!(rc, 0);
        assert!(error_text(&error).contains("null argument"));

        // Zero-length bytes.
        for b in error.iter_mut() {
            *b = 0;
        }
        let rc = unsafe {
            anima_spine_load_zip(
                session,
                path.as_ptr(),
                bytes.as_ptr(),
                0,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        assert_eq!(rc, 0);
        assert!(error_text(&error).contains("null argument"));

        // Null-path error through a zero-capacity buffer: clean no-op.
        let rc = unsafe {
            anima_spine_load_zip(
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
            )
        };
        assert_eq!(rc, 0);
    }

    #[test]
    fn load_zip_rejects_corrupt_and_incomplete_archives() {
        let mut session_storage = [0u8; 8];
        let session = session_storage.as_mut_ptr().cast::<airi_spine_session>();
        let path = CString::new("model.zip").unwrap();

        // Corrupt non-ZIP bytes fail cleanly with a diagnostic.
        let garbage = b"this is definitely not a zip archive at all........";
        let mut error = [0 as c_char; 512];
        let rc = unsafe {
            anima_spine_load_zip(
                session,
                path.as_ptr(),
                garbage.as_ptr(),
                garbage.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        assert_eq!(rc, 0, "corrupt bytes must fail, not load");
        let text = error_text(&error);
        assert!(!text.is_empty(), "a diagnostic is written");
        assert!(
            text.contains("airi_render_load"),
            "unexpected diagnostic: {text:?}"
        );

        // Valid ZIP missing the skeleton/atlas layout.
        let lonely = build_zip(&[("readme.txt", b"hello")]);
        for b in error.iter_mut() {
            *b = 0;
        }
        let rc = unsafe {
            anima_spine_load_zip(
                session,
                path.as_ptr(),
                lonely.as_ptr(),
                lonely.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        assert_eq!(rc, 0, "ZIP without skeleton/atlas must fail");
        let text = error_text(&error);
        assert!(
            text.contains("missing Spine skeleton or atlas"),
            "unexpected diagnostic: {text:?}"
        );

        // ZIP with an atlas but no skeleton.
        let atlas_only = build_zip(&[("model.atlas", b"page.png\nsize:1,1\n")]);
        for b in error.iter_mut() {
            *b = 0;
        }
        let rc = unsafe {
            anima_spine_load_zip(
                session,
                path.as_ptr(),
                atlas_only.as_ptr(),
                atlas_only.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        assert_eq!(rc, 0);
        assert!(error_text(&error).contains("missing Spine skeleton or atlas"));

        // ZIP with a skeleton but no atlas.
        let skeleton_only = build_zip(&[("model.json", br#"{"skeleton":{"spine":"4.2"}}"#)]);
        for b in error.iter_mut() {
            *b = 0;
        }
        let rc = unsafe {
            anima_spine_load_zip(
                session,
                path.as_ptr(),
                skeleton_only.as_ptr(),
                skeleton_only.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        assert_eq!(rc, 0);
        assert!(error_text(&error).contains("missing Spine skeleton or atlas"));
    }

    #[test]
    fn load_zip_error_buffer_boundaries_do_not_overflow() {
        // The full error path (not just write_error) must respect
        // every capacity: 0 (no write), 1 (NUL only), 12 (truncated
        // prefix + NUL). Bytes past the cap stay untouched.
        let garbage = b"not a zip";
        let path = CString::new("model.zip").unwrap();
        let mut session_storage = [0u8; 8];
        let session = session_storage.as_mut_ptr().cast::<airi_spine_session>();

        // Cap 0 with a live buffer: byte untouched.
        let mut guard = [b'X' as c_char; 4];
        let rc = unsafe {
            anima_spine_load_zip(
                session,
                path.as_ptr(),
                garbage.as_ptr(),
                garbage.len(),
                guard.as_mut_ptr(),
                0,
            )
        };
        assert_eq!(rc, 0);
        assert!(
            guard.iter().all(|b| *b == b'X' as c_char),
            "cap 0 must not write"
        );

        // Cap 1: only the NUL terminator is written.
        let mut one = [b'X' as c_char; 8];
        let rc = unsafe {
            anima_spine_load_zip(
                session,
                path.as_ptr(),
                garbage.as_ptr(),
                garbage.len(),
                one.as_mut_ptr(),
                1,
            )
        };
        assert_eq!(rc, 0);
        assert_eq!(one[0], 0);
        assert!(
            one[1..].iter().all(|b| *b == b'X' as c_char),
            "cap 1 writes only the terminator"
        );

        // Cap 12: truncated diagnostic, NUL-terminated at index 11.
        let mut twelve = [b'X' as c_char; 16];
        let rc = unsafe {
            anima_spine_load_zip(
                session,
                path.as_ptr(),
                garbage.as_ptr(),
                garbage.len(),
                twelve.as_mut_ptr(),
                12,
            )
        };
        assert_eq!(rc, 0);
        assert_eq!(twelve[11], 0, "NUL terminator at cap-1");
        assert!(
            twelve[12..].iter().all(|b| *b == b'X' as c_char),
            "bytes past the cap stay untouched"
        );
        let text = error_text(&twelve[..12]);
        assert_eq!(text.len(), 11);
        assert!(
            text.starts_with("airi_render"),
            "truncated prefix of the diagnostic: {text:?}"
        );
    }
}

#[cfg(test)]
mod tdd_w156_tests {
    use super::*;
    use std::ffi::CString;
    use std::io::Write;

    fn w156_error_text(buf: &[c_char]) -> String {
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        buf[..end].iter().map(|b| *b as u8 as char).collect()
    }

    fn w156_build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, data) in entries {
                writer.start_file(*name, options).expect("start zip member");
                writer.write_all(data).expect("write zip member");
            }
            writer.finish().expect("finish zip");
        }
        buf.into_inner()
    }

    #[test]
    fn cstr_to_string_null_is_empty() {
        assert_eq!(cstr_to_string(std::ptr::null()), "");
    }

    #[test]
    fn cstr_to_string_valid_empty_and_stops_at_nul() {
        let hello = CString::new("hello spine").unwrap();
        assert_eq!(cstr_to_string(hello.as_ptr()), "hello spine");

        let empty = CString::new("").unwrap();
        assert_eq!(cstr_to_string(empty.as_ptr()), "");

        // Bytes after the first NUL are not part of the C string.
        let raw: [u8; 6] = [b'a', b'b', 0, b'c', b'd', 0];
        assert_eq!(cstr_to_string(raw.as_ptr().cast::<c_char>()), "ab");
    }

    #[test]
    fn cstr_to_string_invalid_utf8_is_lossy() {
        let raw: [u8; 4] = [b'a', 0xff, b'b', 0];
        assert_eq!(
            cstr_to_string(raw.as_ptr().cast::<c_char>()),
            "a\u{fffd}b",
            "invalid bytes become U+FFFD instead of panicking/erroring"
        );
    }

    #[test]
    fn write_error_empty_and_short_messages_preserve_tail() {
        // Empty message: writes only the terminator at index 0.
        let mut buf = [b'X' as c_char; 8];
        write_error(buf.as_mut_ptr(), buf.len(), "");
        assert_eq!(buf[0], 0);
        assert!(
            buf[1..].iter().all(|b| *b == b'X' as c_char),
            "bytes after the NUL stay untouched: {buf:?}"
        );

        // Short message in a larger buffer: sentinel bytes past the
        // terminator are not zeroed or otherwise disturbed.
        let mut buf = [b'X' as c_char; 16];
        write_error(buf.as_mut_ptr(), buf.len(), "hi");
        assert_eq!(w156_error_text(&buf), "hi");
        assert_eq!(buf[2], 0);
        assert!(
            buf[3..].iter().all(|b| *b == b'X' as c_char),
            "tail past terminator untouched: {buf:?}"
        );
    }

    #[test]
    fn write_error_unicode_is_copied_as_bytes_and_may_split() {
        // Full fit: the UTF-8 bytes of "héllo" (é = 2 bytes) plus NUL.
        let mut buf = [b'X' as c_char; 16];
        write_error(buf.as_mut_ptr(), buf.len(), "héllo");
        let expected: Vec<u8> = "héllo".as_bytes().to_vec();
        assert_eq!(
            buf[..expected.len()]
                .iter()
                .map(|b| *b as u8)
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(buf[expected.len()], 0);

        // Truncation is byte-based: cap 3 keeps 2 payload bytes, which
        // split the é sequence (0xC3 ..), then the NUL terminator.
        let mut tiny = [b'X' as c_char; 3];
        write_error(tiny.as_mut_ptr(), tiny.len(), "héllo");
        assert_eq!(tiny[0] as u8, b'h');
        assert_eq!(tiny[1] as u8, 0xc3);
        assert_eq!(tiny[2], 0);
    }

    #[test]
    fn load_zip_null_session_rejected_before_valid_zip_is_parsed() {
        // A zip that would satisfy the layout (skeleton + atlas) must
        // still fail on the null-session guard before any FFI load.
        let zip = w156_build_zip(&[
            ("model.json", br#"{"skeleton":{"spine":"4.2"}}"#),
            ("model.atlas", b"page.png\nsize:1,1\n"),
        ]);
        let path = CString::new("model.zip").unwrap();
        let mut error = [0 as c_char; 256];
        let rc = unsafe {
            anima_spine_load_zip(
                std::ptr::null_mut(),
                path.as_ptr(),
                zip.as_ptr(),
                zip.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        assert_eq!(rc, 0);
        assert!(
            w156_error_text(&error).contains("null argument"),
            "got: {:?}",
            w156_error_text(&error)
        );
    }

    #[test]
    fn load_zip_null_error_buffer_with_corrupt_zip_fails_cleanly() {
        let mut session_storage = [0u8; 8];
        let session = session_storage.as_mut_ptr().cast::<airi_spine_session>();
        let path = CString::new("model.zip").unwrap();
        let garbage = b"not a zip at all........";
        let rc = unsafe {
            anima_spine_load_zip(
                session,
                path.as_ptr(),
                garbage.as_ptr(),
                garbage.len(),
                std::ptr::null_mut(),
                512,
            )
        };
        assert_eq!(
            rc, 0,
            "null error buffer must be a clean no-op, not a crash"
        );
    }

    #[test]
    fn load_zip_manifest_json_and_binary_skeleton_layout_rejections() {
        let mut session_storage = [0u8; 8];
        let session = session_storage.as_mut_ptr().cast::<airi_spine_session>();
        let path = CString::new("model.zip").unwrap();
        let mut error = [0 as c_char; 512];

        // model0.json is a manifest, not a skeleton: atlas alone (in
        // either .atlas or .atlas.txt form) yields no layout.
        for zip in [
            w156_build_zip(&[("model.atlas", b"p\n"), ("model0.json", b"{}")]),
            w156_build_zip(&[("model.atlas.txt", b"p\n")]),
            // Binary skeleton present but no atlas at all.
            w156_build_zip(&[("model.skel", b"\x00\x01binary-skeleton")]),
        ] {
            for b in error.iter_mut() {
                *b = 0;
            }
            let rc = unsafe {
                anima_spine_load_zip(
                    session,
                    path.as_ptr(),
                    zip.as_ptr(),
                    zip.len(),
                    error.as_mut_ptr(),
                    error.len(),
                )
            };
            assert_eq!(rc, 0);
            let text = w156_error_text(&error);
            assert!(
                text.contains("missing Spine skeleton or atlas"),
                "unexpected diagnostic: {text:?}"
            );
        }
    }
}
