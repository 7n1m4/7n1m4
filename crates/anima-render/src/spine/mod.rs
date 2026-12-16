// SPDX-License-Identifier: MIT
//! Spine runtime binding and parsers.
//!
//! * [`session`] — C ABI shim (`anima_spine_load_zip`) over the vendored
//!   spine-cpp shell in `cpp/spine_shell.{h,cpp}`.

pub mod session;

#[cfg(test)]
mod tdd_w155_tests {
    use crate::spine::session::{airi_spine_session, anima_spine_load_zip};
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int};

    fn error_text(buf: &[c_char]) -> String {
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        buf[..end].iter().map(|b| *b as u8 as char).collect()
    }

    #[test]
    fn opaque_session_handle_is_zero_sized_via_public_path() {
        // The C++ side owns the real session; the Rust handle must stay a
        // zero-sized opaque token usable only as a raw pointer target.
        assert_eq!(std::mem::size_of::<airi_spine_session>(), 0);
        assert_eq!(std::mem::align_of::<airi_spine_session>(), 1);
        let null_session: *mut airi_spine_session = std::ptr::null_mut();
        assert!(null_session.is_null());
    }

    #[test]
    fn load_zip_rejects_null_session_via_public_path() {
        // Resolved through `crate::spine::session`, the FFI entry must fail
        // cleanly (0) and write a diagnostic instead of dereferencing.
        let path = CString::new("model.zip").unwrap();
        let bytes = b"PK\x03\x04 placeholder";
        let mut error = [0 as c_char; 256];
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
    }

    #[test]
    fn load_zip_zero_and_tiny_error_caps_are_safe_noops_via_public_path() {
        let path = CString::new("model.zip").unwrap();
        let bytes = b"PK\x03\x04 placeholder";

        // Zero capacity: returns 0 without writing (and without underflow).
        let mut guard = [b'X' as c_char; 4];
        let rc = unsafe {
            anima_spine_load_zip(
                std::ptr::null_mut(),
                path.as_ptr(),
                bytes.as_ptr(),
                bytes.len(),
                guard.as_mut_ptr(),
                0,
            )
        };
        assert_eq!(rc, 0);
        assert!(guard.iter().all(|b| *b == b'X' as c_char));

        // Null path with a live (never dereferenced on this early return)
        // opaque session pointer also fails cleanly.
        let mut storage = [0u8; 8];
        let session = storage.as_mut_ptr().cast::<airi_spine_session>();
        let mut error = [0 as c_char; 256];
        let rc: c_int = unsafe {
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

        // Capacity 1: only the NUL terminator fits.
        let mut tiny = [b'X' as c_char; 1];
        let rc = unsafe {
            anima_spine_load_zip(
                std::ptr::null_mut(),
                path.as_ptr(),
                bytes.as_ptr(),
                bytes.len(),
                tiny.as_mut_ptr(),
                1,
            )
        };
        assert_eq!(rc, 0);
        assert_eq!(tiny[0], 0);
    }
}
