// SPDX-License-Identifier: GPL-3.0-or-later
// Live2D side of the frozen render/texture contract: the loud, unbacked branch.
//
// While `AIRI_RENDER_KIND_LIVE2D` stays reserved (Cubism licensing gate), no
// Cubism Core is linked and no model can load. Every entry point that would
// touch a model fails with AIRI_LIVE2D_NO_CORE so the contract never reports a
// fabricated Live2D frame. The seam is otherwise complete: when the gate is
// resolved and the user-fetched Core is linked, only the bodies below change —
// the frozen signatures, the dispatch in `render_contract.cpp` and the Dart
// channel contract stay as they are.

#include "live2d_backend.h"

#include "render_contract.h"
#include "render_contract_internal.h"

#include <cstdint>

namespace {

int32_t live2dFail(airi_render_backend *backend) {
    if (backend) backend->lastError = AIRI_LIVE2D_NO_CORE;
    return 1;
}

} // namespace

extern "C" int32_t airi_live2d_load(airi_render_backend *backend,
                                    const char *asset_path,
                                    airi_render_handle *out_handle) {
    (void) asset_path;
    (void) out_handle;
    // No Core means no model: `out_handle` is left untouched on purpose.
    return live2dFail(backend);
}

extern "C" int32_t airi_live2d_pages(airi_render_backend *backend,
                                     airi_render_handle handle,
                                     airi_render_page *out_pages,
                                     size_t page_cap,
                                     size_t *out_count) {
    (void) handle;
    (void) out_pages;
    (void) page_cap;
    if (out_count) *out_count = 0;
    return live2dFail(backend);
}

extern "C" void airi_live2d_frame_counts(airi_render_backend *backend,
                                         airi_render_handle handle,
                                         size_t *out_vertices,
                                         size_t *out_indices,
                                         size_t *out_draws) {
    (void) backend;
    (void) handle;
    if (out_vertices) *out_vertices = 0;
    if (out_indices) *out_indices = 0;
    if (out_draws) *out_draws = 0;
}

extern "C" int32_t airi_live2d_render(airi_render_backend *backend,
                                      airi_render_handle handle,
                                      float delta_seconds,
                                      airi_render_vertex *out_vertices,
                                      size_t vertex_cap,
                                      uint32_t *out_indices,
                                      size_t index_cap,
                                      airi_render_draw *out_draws,
                                      size_t draw_cap) {
    (void) handle;
    (void) delta_seconds;
    (void) out_vertices;
    (void) vertex_cap;
    (void) out_indices;
    (void) index_cap;
    (void) out_draws;
    (void) draw_cap;
    return live2dFail(backend);
}

extern "C" int32_t airi_live2d_set_lip_sync(airi_render_backend *backend,
                                            airi_render_handle handle,
                                            float weight) {
    (void) handle;
    (void) weight;
    return live2dFail(backend);
}

extern "C" int32_t airi_live2d_set_emotion(airi_render_backend *backend,
                                           airi_render_handle handle,
                                           const char *tag,
                                           const char *kind,
                                           float intensity,
                                           uint64_t seq,
                                           int64_t ts_ms) {
    (void) handle;
    (void) tag;
    (void) kind;
    (void) intensity;
    (void) seq;
    (void) ts_ms;
    return live2dFail(backend);
}

extern "C" int32_t airi_live2d_set_ambient_phase(airi_render_backend *backend,
                                                 airi_render_handle handle,
                                                 float phase) {
    (void) handle;
    (void) phase;
    return live2dFail(backend);
}

extern "C" int32_t airi_live2d_get_lip_sync(airi_render_backend *backend,
                                            airi_render_handle handle,
                                            float *out_weight) {
    (void) handle;
    (void) out_weight;
    return live2dFail(backend);
}

extern "C" int32_t airi_live2d_get_emotion(airi_render_backend *backend,
                                           airi_render_handle handle,
                                           const char **out_tag,
                                           const char **out_kind,
                                           float *out_intensity,
                                           uint64_t *out_seq,
                                           int64_t *out_ts_ms) {
    (void) handle;
    (void) out_tag;
    (void) out_kind;
    (void) out_intensity;
    (void) out_seq;
    (void) out_ts_ms;
    return live2dFail(backend);
}

extern "C" int32_t airi_live2d_get_ambient_phase(airi_render_backend *backend,
                                                 airi_render_handle handle,
                                                 float *out_phase) {
    (void) handle;
    (void) out_phase;
    return live2dFail(backend);
}

extern "C" int32_t airi_live2d_dispose(airi_render_backend *backend,
                                       airi_render_handle handle) {
    (void) handle;
    // Idempotent by contract; with no Core there is never a model to release.
    (void) backend;
    return 0;
}

extern "C" void airi_live2d_shutdown(airi_render_backend *backend) {
    // Nothing is owned while the Core is absent.
    (void) backend;
}