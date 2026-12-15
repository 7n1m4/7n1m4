// SPDX-License-Identifier: MIT
//! Spine runtime binding and parsers.
//!
//! * [`animation`] — track conventions and name resolution (Vue semantics).
//! * [`session`] — safe wrapper over the vendored spine-cpp via the C ABI
//!   shell in `cpp/spine_shell.{h,cpp}`.

pub mod animation;
pub mod session;

pub use animation::{resolve_animation, resolve_idle, EMOTION_TRACK, IDLE_TRACK};
pub use session::{Bounds, DrawData, DrawGroup, DrawVertex, PageInfo, SpineSession};
