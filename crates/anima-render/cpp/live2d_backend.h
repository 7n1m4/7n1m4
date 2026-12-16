// SPDX-License-Identifier: MIT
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

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Message every entry point reports while the Core is absent. Kept as one
// constant so callers and tests match the exact wording.
#define AIRI_LIVE2D_NO_CORE "Cubism Core not present"

// Load `asset_path` (a `.model3.json` bundle root) into `backend`, delegating
// to airi_live2d_load_with_options with no options.
int32_t airi_live2d_load(airi_render_backend *backend,
                         const char *asset_path,
                         airi_render_handle *out_handle);

// Load `asset_path` (a `.model3.json` bundle root) into `backend`, applying
// `options_json` (may be NULL) to the Rust-side bundle. Returns 0 on success;
// leaves `out_handle` untouched on failure and records the reason in the
// backend's last error.
int32_t airi_live2d_load_with_options(airi_render_backend *backend,
                                      const char *asset_path,
                                      const char *options_json,
                                      airi_render_handle *out_handle);

// Apply `options_json` to an already-loaded model. Returns 0 on success.
int32_t airi_live2d_set_options(airi_render_backend *backend,
                                airi_render_handle handle,
                                const char *options_json);

// 1 when a Cubism Core is linked/loaded, 0 otherwise. Never fails loudly:
// an absent Core is reported as 0, not as a last-error message.
int32_t airi_live2d_is_available(airi_render_backend *backend);

// --- Rust FFI bridge (implemented by src/live2d_native/mod.rs) ------------
// Opaque bundle the Rust driver owns; the C++ side holds parameters,
// drawables and the output page the driver reports. Every function returns
// 0 on success and nonzero on failure unless noted void.
struct AnimaLive2dBundle;
struct AnimaLive2dParam {
    const char *id;
    float min_value;
    float max_value;
    float default_value;
    float value;
};
struct AnimaLive2dDrawable {
    int32_t texture_index;
    int32_t render_order;
    float opacity;
    uint8_t constant_flags;
    uint8_t dynamic_flags;
    int32_t mask_count;
    const int32_t *masks;
    int32_t vertex_count;
    const float *vertex_positions;
    const float *vertex_uvs;
    int32_t index_count;
    const uint16_t *indices;
};

int32_t anima_live2d_bundle_load(const char *asset_path, const char *options_json, AnimaLive2dBundle **out_bundle, char *err, size_t err_cap);
void anima_live2d_bundle_destroy(AnimaLive2dBundle *bundle);
int32_t anima_live2d_bundle_moc(const AnimaLive2dBundle *bundle, const uint8_t **out_ptr, size_t *out_len);
int32_t anima_live2d_bundle_set_options(AnimaLive2dBundle *bundle, const char *options_json);
void anima_live2d_bundle_set_lip_sync(AnimaLive2dBundle *bundle, float weight);
void anima_live2d_bundle_set_emotion(AnimaLive2dBundle *bundle, const char *tag, float intensity);
void anima_live2d_bundle_set_ambient_phase(AnimaLive2dBundle *bundle, float phase);
void anima_live2d_bundle_eval_params(AnimaLive2dBundle *bundle, float delta_seconds, AnimaLive2dParam *params, size_t param_count);
int32_t anima_live2d_bundle_rasterize(AnimaLive2dBundle *bundle, float canvas_width, float canvas_height, float origin_x, float origin_y, float ppu, const AnimaLive2dDrawable *drawables, size_t drawable_count);
int32_t anima_live2d_bundle_output_page(const AnimaLive2dBundle *bundle, uint32_t *out_width, uint32_t *out_height, const uint8_t **out_pixels, size_t *out_pixels_len);

// Texture pages for a Live2D model: the single rasterized output page.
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

// Advance and serialise one frame (Core update + Rust rasterize).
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

// Read the sinks back (diagnostics).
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

// Release the model and its platform textures. Idempotent.
int32_t airi_live2d_dispose(airi_render_backend *backend,
                            airi_render_handle handle);

// Shut down the Live2D backend, releasing every remaining model.
void airi_live2d_shutdown(airi_render_backend *backend);

#ifdef __cplusplus
} // extern "C"
#endif

#endif // AIRI_LIVE2D_BACKEND_H