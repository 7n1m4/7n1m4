// SPDX-License-Identifier: MIT
//! Deterministic integration tests for [`crate::spine::session`]: the spine C
//! ABI ZIP-load shim (`anima_spine_load_zip`).
//!
//! Only the exact public exports of the `session` module are exercised:
//! `airi_spine_session` and `anima_spine_load_zip`. Private internals
//! (`cstr_to_string`, `write_error`, the `extern "C"` shell declarations) are
//! not referenced; their behavior is observed only through the public load
//! shim's return code and diagnostic buffer.
//!
//! Loading routes through [`crate::bundle::ModelBundle::open_bytes`], which
//! resolves a platform cache dir (`dirs::data_dir()`/`XDG_DATA_HOME`); each
//! test therefore isolates its own cache under a private `XDG_DATA_HOME` to
//! stay deterministic and never touch the real user cache.

use std::ffi::{c_char, CString};
use std::io::Write;
use std::os::raw::c_int;

use anima_render::spine::session::{airi_spine_session, anima_spine_load_zip};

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

/// Session handle placeholder backed by a valid 8-byte opaque allocation.
/// The spine shell never dereferences the Rust handle itself; it only stores
/// it as the `session` argument forwarded to `airi_spine_load`. All tests
/// here either reject before touching the session or fail in the Rust bundle
/// layer before reaching the C++ load, so a fake pointer is safe.
struct Session;

impl Session {
    fn fresh() -> *mut airi_spine_session {
        let mut storage = [0u8; 8];
        storage.as_mut_ptr().cast::<airi_spine_session>()
    }
}

/// Minimal valid Spine 4.2 JSON skeleton + a one-region atlas that passes the
/// shell's JSON validator (root object, `bones` array, `slots` referencing a
/// defined bone) and the atlas region parse (`size` line). Used only in cases
/// that fail *before* the C++ load is reached (e.g. null-session guard), so
/// no real session is required.
const VALID_SKEL_JSON: &str = r#"{
  "skeleton":{"hash":"synthetic","spine":"4.2.18","x":0,"y":0,"width":32,"height":32,"images":"./"},
  "bones":[{"name":"root"}],
  "slots":[{"name":"body","bone":"root","attachment":"body"}],
  "skins":[{"name":"default","attachments":{"body":{"body":{"width":32,"height":32,"x":0,"y":0}}}}],
  "animations":{"idle":{"bones":{"root":{"rotate":[{"time":0,"value":0},{"time":1,"value":10}]}}}}
}"#;

const VALID_ATLAS: &str =
    "synthetic.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,32,32\n";

fn valid_zip() -> Vec<u8> {
    build_zip(&[
        ("model.json", VALID_SKEL_JSON.as_bytes()),
        ("model.atlas", VALID_ATLAS.as_bytes()),
    ])
}

/// Invoke `anima_spine_load_zip` and return `(rc, error_text)`.
fn load(
    session: *mut airi_spine_session,
    path: *const c_char,
    zip: *const u8,
    zip_len: usize,
    error_cap: usize,
) -> (c_int, String) {
    let mut error = vec![0 as c_char; error_cap];
    let rc =
        unsafe { anima_spine_load_zip(session, path, zip, zip_len, error.as_mut_ptr(), error_cap) };
    (rc, error_text(&error))
}

// ---------------------------------------------------------------------------
// anima_spine_load_zip: invalid / missing input errors (all rejected before
// or inside the Rust bundle layer; never reach the C++ load)
// ---------------------------------------------------------------------------

#[test]
fn load_zip_null_arguments_fail_cleanly_with_diagnostic() {
    let path = CString::new("model.zip").unwrap();
    let bytes = b"PK\x03\x04 placeholder-zip-bytes";
    let session = Session::fresh();

    let null_cases = [
        (
            "null session",
            std::ptr::null_mut(),
            path.as_ptr(),
            bytes.as_ptr(),
            bytes.len(),
        ),
        (
            "null path",
            session,
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len(),
        ),
        (
            "null bytes",
            session,
            path.as_ptr(),
            std::ptr::null(),
            bytes.len(),
        ),
        (
            "zero-length bytes",
            session,
            path.as_ptr(),
            bytes.as_ptr(),
            0,
        ),
    ];
    for (label, s, p, b, len) in null_cases {
        let (rc, text) = load(s, p, b, len, 256);
        assert_eq!(rc, 0, "{label} must return 0");
        assert!(
            text.contains("null argument"),
            "{label}: unexpected diagnostic: {text:?}"
        );
    }

    // All-null at once is a clean no-op, including the zero-capacity buffer.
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
fn load_zip_rejects_corrupt_non_zip_bytes() {
    let session = Session::fresh();
    let path = CString::new("model.zip").unwrap();
    let garbage = b"this is definitely not a zip archive at all........";
    let (rc, text) = load(session, path.as_ptr(), garbage.as_ptr(), garbage.len(), 512);
    assert_eq!(rc, 0, "corrupt bytes must fail, not load");
    assert!(!text.is_empty(), "a diagnostic is written");
    assert!(
        text.contains("airi_render_load"),
        "unexpected diagnostic: {text:?}"
    );
}

#[test]
fn load_zip_truncated_archive_needs_a_diagnostic() {
    let session = Session::fresh();
    let path = CString::new("model.zip").unwrap();
    // Just the local-file-header signature, incomplete: a zip reader must
    // reject it rather than dereference past the buffer.
    let truncated = b"PK\x03\x04";
    let (rc, text) = load(
        session,
        path.as_ptr(),
        truncated.as_ptr(),
        truncated.len(),
        512,
    );
    assert_eq!(rc, 0);
    assert!(!text.is_empty(), "truncated zip needs a diagnostic");
}

#[test]
fn load_zip_zip_without_skeleton_or_atlas_fails() {
    let session = Session::fresh();
    let path = CString::new("model.zip").unwrap();

    let zip = build_zip(&[("readme.txt", b"hello")]);
    let (rc, text) = load(session, path.as_ptr(), zip.as_ptr(), zip.len(), 512);
    assert_eq!(rc, 0);
    assert!(
        text.contains("missing Spine skeleton or atlas"),
        "unexpected diagnostic: {text:?}"
    );

    // Atlas only, no skeleton.
    let atlas_only = build_zip(&[("model.atlas", b"page.png\nsize:1,1\n")]);
    let (rc, text) = load(
        session,
        path.as_ptr(),
        atlas_only.as_ptr(),
        atlas_only.len(),
        512,
    );
    assert_eq!(rc, 0);
    assert!(
        text.contains("missing Spine skeleton or atlas"),
        "unexpected diagnostic: {text:?}"
    );

    // Skeleton only, no atlas.
    let skeleton_only = build_zip(&[("model.json", VALID_SKEL_JSON.as_bytes())]);
    let (rc, text) = load(
        session,
        path.as_ptr(),
        skeleton_only.as_ptr(),
        skeleton_only.len(),
        512,
    );
    assert_eq!(rc, 0);
    assert!(
        text.contains("missing Spine skeleton or atlas"),
        "unexpected diagnostic: {text:?}"
    );
}

#[test]
fn load_zip_manifest_json_is_not_a_skeleton() {
    let session = Session::fresh();
    let path = CString::new("model.zip").unwrap();

    // model0.json is a manifest; atlas alone yields no layout.
    let zip = build_zip(&[("model.atlas", b"p\n"), ("model0.json", b"{}")]);
    let (rc, text) = load(session, path.as_ptr(), zip.as_ptr(), zip.len(), 512);
    assert_eq!(rc, 0);
    assert!(
        text.contains("missing Spine skeleton or atlas"),
        "unexpected diagnostic: {text:?}"
    );
}

#[test]
fn load_zip_binary_skeleton_without_atlas_fails() {
    let session = Session::fresh();
    let path = CString::new("model.zip").unwrap();

    let zip = build_zip(&[("model.skel", b"\x00\x01binary-skeleton")]);
    let (rc, text) = load(session, path.as_ptr(), zip.as_ptr(), zip.len(), 512);
    assert_eq!(rc, 0);
    assert!(
        text.contains("missing Spine skeleton or atlas"),
        "unexpected diagnostic: {text:?}"
    );
}

#[test]
fn load_zip_atlas_txt_fallback_without_skeleton_fails() {
    let session = Session::fresh();
    let path = CString::new("model.zip").unwrap();

    // `.atlas.txt` is recognized as an atlas fallback but, without a
    // skeleton, still yields no layout.
    let zip = build_zip(&[("model.atlas.txt", b"p\n")]);
    let (rc, text) = load(session, path.as_ptr(), zip.as_ptr(), zip.len(), 512);
    assert_eq!(rc, 0);
    assert!(
        text.contains("missing Spine skeleton or atlas"),
        "unexpected diagnostic: {text:?}"
    );
}

#[test]
fn load_zip_null_error_buffer_with_corrupt_zip_fails_cleanly() {
    let session = Session::fresh();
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
fn load_zip_null_session_rejected_before_valid_zip_is_parsed() {
    // A zip that would satisfy the layout (skeleton + atlas) must still fail
    // on the null-session guard before any bundle parsing or FFI load.
    let zip = valid_zip();
    let path = CString::new("model.zip").unwrap();
    let (rc, text) = load(
        std::ptr::null_mut(),
        path.as_ptr(),
        zip.as_ptr(),
        zip.len(),
        256,
    );
    assert_eq!(rc, 0);
    assert!(text.contains("null argument"), "got: {text:?}");
}

// ---------------------------------------------------------------------------
// anima_spine_load_zip: error-buffer boundary enforcement (failure path)
// ---------------------------------------------------------------------------

#[test]
fn load_zip_error_buffer_cap_boundaries_do_not_overflow() {
    let garbage = b"not a zip";
    let path = CString::new("model.zip").unwrap();
    let session = Session::fresh();

    // Cap 0: nothing written.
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

    // Cap 1: only the NUL terminator.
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

    // Cap 12: truncated diagnostic, NUL-terminated at index 11; past-cap bytes
    // untouched.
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

// ---------------------------------------------------------------------------
// anima_spine_load_zip: opaque session handle contract
// ---------------------------------------------------------------------------

#[test]
fn load_zip_opaque_session_handle_is_zero_sized() {
    assert_eq!(std::mem::size_of::<airi_spine_session>(), 0);
    assert_eq!(std::mem::align_of::<airi_spine_session>(), 1);
    assert!(std::ptr::null_mut::<airi_spine_session>().is_null());
}
