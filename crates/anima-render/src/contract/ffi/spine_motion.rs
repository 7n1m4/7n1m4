// SPDX-License-Identifier: MIT

use super::{airi_render_backend, airi_render_handle, c_char, BackendKind, CStr, RenderBackend};

unsafe extern "C" {
    fn airi_render_play_spine_clip(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        name: *const c_char,
        looping: i32,
    ) -> i32;
    fn airi_render_stop_motion(
        backend: *mut airi_render_backend,
        handle: airi_render_handle,
        fade_secs: f32,
    ) -> i32;
}

impl RenderBackend {
    /// Start an embedded animation on the Spine motion track, independent of idle.
    /// A name not present in the skeleton leaves the current track intact.
    pub fn play_spine_motion(
        &mut self,
        handle: airi_render_handle,
        name: &CStr,
        looping: bool,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.wire_kind == BackendKind::Spine.to_wire(), "not Spine");
        // Pass the resolved key literally, even for an animation named Stop.
        let rc = unsafe {
            airi_render_play_spine_clip(
                self.handle.as_ptr(),
                handle,
                name.as_ptr(),
                i32::from(looping),
            )
        };
        self.check(rc, "airi_render_play_spine_clip")
    }

    /// Clear the named motion without changing the Spine idle track.
    pub fn stop_spine_motion(&mut self, handle: airi_render_handle) -> anyhow::Result<()> {
        anyhow::ensure!(self.wire_kind == BackendKind::Spine.to_wire(), "not Spine");
        let rc = unsafe { airi_render_stop_motion(self.handle.as_ptr(), handle, 0.0) };
        self.check(rc, "airi_render_stop_motion")
    }
}
