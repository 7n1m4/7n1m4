// SPDX-License-Identifier: MIT
//! Spine runtime binding and parsers.
//!
//! * [`session`] — C ABI shim (`anima_spine_load_zip`) over the vendored
//!   spine-cpp shell in `cpp/spine_shell.{h,cpp}`.

pub mod session;
