// SPDX-License-Identifier: GPL-3.0-or-later
// Live2D side of the frozen render/texture contract — reserved, unbacked.
//
// The kind stays reserved on the wire (`AIRI_RENDER_KIND_LIVE2D`) and behind
// the Cubism licensing gate (`docs/design-live2d-legal-gate.md`). Everything
// around the gate is implemented here so the seam is complete: the backend
// creates, accepts the frozen dispatch, and fails loudly on every entry point
// with "Cubism Core not present" instead of reporting a fabricated frame.
//
// The single manual step that clears the gate is the user fetching the
// Cubism SDK for Native (Core + Framework) from Live2D after accepting the
// terms; see `docs/live2d-integration-notes.md`. Nothing here downloads,
// vendors or links a Cubism binary.

#ifndef AIRI_LIVE2D_BACKEND_H
#define AIRI_LIVE2D_BACKEND_H

#include "render_contract.h"

#ifdef __cplusplus
extern "C" {
#endif

// Message every entry point reports while the Core is absent. Kept as one
// constant so callers and tests match the exact wording.
#define AIRI_LIVE2D_NO_CORE "Cubism Core not present"

// Load `asset_path` (a `.model3.json` bundle root) into `backend`.
// Always fails with AIRI_LIVE2D_NO_CORE while the kind is reserved; leaves
// `out_handle` untouched and records the reason in the backend's last error.
int32_t airi_live2d_load(airi_render_backend *backend,
                         const char *asset_path,
                         airi_render_handle *out_handle);

// Texture pages for a Live2D model. Always fails loudly; never reports a page.
int32_t airi_live2d_pages(airi_render_backend *backend,
                          airi_render_handle handle,
                          airi_render_page *out_pages,
                          size_t page_cap,
                          size_t *out_count);

// Resolved geometry counts for the next frame (zeroed on failure).
void airi_live2d_frame_counts(airi_render_backend *backend,
                              airi_render_handle handle,
                              size_t *out_vertices,
                              size_t *out_indices,
                              size_t *out_draws);

// Advance and serialise one frame. Always fails loudly; never a fake frame.
int32_t airi_live2d_render(airi_render_backend *backend,
                           airi_render_handle handle,
                           float delta_seconds,
                           airi_render_vertex *out_vertices,
                           size_t vertex_cap,
                           uint32_t *out_indices,
                           size_t index_cap,
                           airi_render_draw *out_draws,
                           size_t draw_cap);

// Continuous mouth-open weight in [0, 1] (typically `ParamMouthOpenY`).
int32_t airi_live2d_set_lip_sync(airi_render_backend *backend,
                                  airi_render_handle handle,
                                  float weight);

// Expression/motion cue by semantic tag (`.exp3.json` activation).
int32_t airi_live2d_set_emotion(airi_render_backend *backend,
                                airi_render_handle handle,
                                const char *tag,
                                const char *kind,
                                float intensity,
                                uint64_t seq,
                                int64_t ts_ms);

// Continuous idle/ambient motion phase in [0, 1].
int32_t airi_live2d_set_ambient_phase(airi_render_backend *backend,
                                      airi_render_handle handle,
                                      float phase);

// Read the sinks back (diagnostics). Always fails loudly while unbacked.
int32_t airi_live2d_get_lip_sync(airi_render_backend *backend,
                                 airi_render_handle handle,
                                 float *out_weight);
int32_t airi_live2d_get_emotion(airi_render_backend *backend,
                                airi_render_handle handle,
                                const char **out_tag,
                                const char **out_kind,
                                float *out_intensity,
                                uint64_t *out_seq,
                                int64_t *out_ts_ms);
int32_t airi_live2d_get_ambient_phase(airi_render_backend *backend,
                                     airi_render_handle handle,
                                     float *out_phase);

// Release the model and its platform textures. Idempotent: with no Core there
// is never a model to release, so this always succeeds.
int32_t airi_live2d_dispose(airi_render_backend *backend,
                            airi_render_handle handle);

// Shut down the Live2D backend. Nothing is owned while the Core is absent.
void airi_live2d_shutdown(airi_render_backend *backend);

#ifdef __cplusplus
} // extern "C"
#endif

#endif // AIRI_LIVE2D_BACKEND_H