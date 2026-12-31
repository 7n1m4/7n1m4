// SPDX-License-Identifier: MIT

use super::{airi_render_backend, airi_render_handle, RenderBackend};

extern "C" {
    fn airi_render_head_uv(
        backend: *const airi_render_backend,
        handle: airi_render_handle,
        out_uv: *mut f32,
    ) -> i32;
}

impl RenderBackend {
    /// Head coordinates relative to the last shaded page, with the origin at
    /// its top left. Read alongside the pixels, before rendering another frame.
    pub fn head_uv(&self, handle: airi_render_handle) -> Option<[f32; 2]> {
        let mut uv = [0.; 2];
        // The backend lives through this call and writes exactly two floats on success.
        let rc = unsafe { airi_render_head_uv(self.handle.as_ptr(), handle, uv.as_mut_ptr()) };
        (rc == 0).then_some(uv)
    }
}
