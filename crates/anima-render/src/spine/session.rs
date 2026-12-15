// SPDX-License-Identifier: MIT
//! C ABI spine shell shim: `anima_spine_load_zip` loads a ZIP bundle into
//! the C++ contract's existing session (`cpp/spine_shell.{h,cpp}`, called
//! from `cpp/render_contract.cpp`). No Rust wrapper type is exposed.

use std::ffi::CStr;
use std::os::raw::{c_char, c_int};

/// Opaque spine-cpp session handle.
#[repr(C)]
pub struct airi_spine_session {
    _private: [u8; 0],
}

extern "C" {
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

/// Load a ZIP into the C++ contract's existing session. The caller owns the
/// session, the archive slice and a writable, nonempty diagnostic buffer.
#[no_mangle]
unsafe extern "C" fn anima_spine_load_zip(
    session: *mut airi_spine_session,
    path: *const c_char,
    bytes: *const u8,
    len: usize,
    error: *mut c_char,
    error_cap: usize,
) -> c_int {
    let path = CStr::from_ptr(path).to_string_lossy();
    let name = std::path::Path::new(path.as_ref())
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("model");
    let archive = std::slice::from_raw_parts(bytes, len);
    let result = crate::bundle::ModelBundle::open_bytes(archive, name).and_then(|bundle| {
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
        if airi_spine_load(
            session,
            skeleton.as_ptr(),
            skeleton.len(),
            c_int::from(layout.skeleton_binary),
            atlas.as_ptr().cast(),
            atlas.len(),
        ) == 0
        {
            anyhow::bail!("{}", cstr_to_string(airi_spine_last_error(session)));
        }
        Ok(())
    });
    if let Err(err) = result {
        let message = format!("airi_render_load: {err:#}");
        let count = message.len().min(error_cap - 1);
        std::ptr::copy_nonoverlapping(message.as_ptr(), error.cast(), count);
        *error.add(count) = 0;
        return 0;
    }
    1
}
