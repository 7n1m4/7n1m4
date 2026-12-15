// SPDX-License-Identifier: MIT
//! Spine runtime binding and parsers.
//!
//! * [`animation`] — track conventions and name resolution (Vue semantics).
//! * [`session`] — C ABI shim (`anima_spine_load_zip`) over the vendored
//!   spine-cpp shell in `cpp/spine_shell.{h,cpp}`.

pub mod animation;
pub mod session;

pub use animation::{resolve_animation, resolve_idle, EMOTION_TRACK, IDLE_TRACK};
