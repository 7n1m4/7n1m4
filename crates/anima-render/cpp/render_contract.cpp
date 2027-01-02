// SPDX-License-Identifier: MIT
// Implementation of the frozen render/texture C ABI (render_contract.h).
//
// This file is the per-OS-agnostic part of the contract: it owns the backend
// table and dispatches to the VRM backend in vrm_backend.{h,cpp}. The GPU
// layer (texture mint / release) is injected by the platform at
// airi_render_create and never fabricated here, so Dart only ever holds the
// opaque texture_id.

#include "render_contract.h"
#include "render_contract_internal.h"
#include "vrm_backend.h"

// The VRM backend's per-model state, defined in vrm_backend.cpp.
struct VrmModel;

extern "C" {
// cache_root is a borrowed Rust path, never dereferenced or retained in C++.
int32_t airi_render_load_in_cache(airi_render_backend *, const char *, const char *, const void *, airi_render_handle *);
int32_t anima_vrm_output(VrmCInstance *, uint64_t, float, airi_render_page *);
int32_t anima_vrm_head_uv(const VrmCInstance *, uint64_t, float *);
int32_t anima_vrm_set_visemes(VrmCInstance *renderer, uint64_t id, float aa, float ih, float ou, float ee, float oh);
int32_t anima_vrm_get_visemes(VrmCInstance *renderer, uint64_t id, float *aa, float *ih, float *ou, float *ee, float *oh);
int32_t anima_vrm_load_vrma(VrmCInstance *, uint64_t, const char *, const char *);
int32_t anima_vrm_play_motion(VrmCInstance *, uint64_t, const char *, int32_t, float, float);
int32_t anima_vrm_stop_motion(VrmCInstance *, uint64_t, float);
int32_t anima_vrm_get_active_motion(VrmCInstance *, uint64_t, const char **, int32_t *, float *, float *);
}

#include <algorithm>
#include <cctype>
#include <cmath>
#include <string>

extern "C" airi_render_backend *airi_render_create(
    int32_t kind,
    uint32_t (*register_texture)(void *ctx, uint32_t width, uint32_t height),
    void (*release_texture)(void *ctx, uint32_t texture_id),
    void *ctx) {
    auto *b = new airi_render_backend();
    b->kind = kind;
    b->register_texture = register_texture;
    b->release_texture = release_texture;
    b->ctx = ctx;
    return b;
}

extern "C" void airi_render_destroy(airi_render_backend *backend) {
    if (!backend) return;
    for (auto &kv : backend->models) {
        if (backend->release_texture) {
            for (uint32_t id : kv.second.texture_ids) {
                backend->release_texture(backend->ctx, id);
            }
        }
    }
    airi_vrm_shutdown(backend);
    delete backend;
}

extern "C" int32_t airi_render_load(airi_render_backend *backend,
                                    const char *asset_path,
                                    airi_render_handle *out_handle) {
    return airi_render_load_with_options(backend, asset_path, nullptr, out_handle);
}

extern "C" int32_t airi_render_load_with_options(airi_render_backend *backend,
                                                 const char *asset_path,
                                                 const char *options_json,
                                                 airi_render_handle *out_handle) {
    return airi_render_load_in_cache(backend, asset_path, options_json, nullptr, out_handle);
}

extern "C" int32_t airi_render_load_in_cache(airi_render_backend *backend,
                                            const char *asset_path,
                                            const char *options_json,
                                            const void *cache_root,
                                            airi_render_handle *out_handle) {
    (void) options_json;
    (void) cache_root;
    if (!backend || !asset_path || !out_handle) {
        if (backend) backend->lastError = "airi_render_load: null argument";
        return 1;
    }
    backend->lastError.clear();
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        // The VRM driver owns its own per-model state, page ids and sink
        // read-back; the frozen signature is unchanged.
        airi_render_handle vrm_handle{};
        int32_t vrm_status = airi_vrm_load(backend, asset_path, &vrm_handle);
        if (vrm_status == 0) *out_handle = vrm_handle;
        return vrm_status;
    }
    // Every other kind (including the reserved 1-3 and the Inochi2D CPU
    // driver, which lives entirely in Rust) has no native C++ backend.
    backend->lastError =
        "airi_render_load: no native backend for this model kind yet";
    return 2;
}

extern "C" const char *airi_render_last_error(airi_render_backend *backend) {
    return backend ? backend->lastError.c_str() : "";
}

extern "C" int32_t airi_render_pages(airi_render_backend *backend,
                                     airi_render_handle handle,
                                     airi_render_page *out_pages,
                                     size_t page_cap,
                                     size_t *out_count) {
    if (!backend || !out_count) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        return airi_vrm_pages(backend, handle, out_pages, page_cap, out_count);
    }
    backend->lastError = "airi_render_pages: no native backend for this model kind";
    return 2;
}

extern "C" void airi_render_frame_counts(airi_render_backend *backend,
                                         airi_render_handle handle,
                                         size_t *out_vertices,
                                         size_t *out_indices,
                                         size_t *out_draws) {
    if (!backend) {
        if (out_vertices) *out_vertices = 0;
        if (out_indices) *out_indices = 0;
        if (out_draws) *out_draws = 0;
        return;
    }
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        airi_vrm_frame_counts(backend, handle, out_vertices, out_indices, out_draws);
        return;
    }
    if (out_vertices) *out_vertices = 0;
    if (out_indices) *out_indices = 0;
    if (out_draws) *out_draws = 0;
}

extern "C" int32_t airi_render_render(airi_render_backend *backend,
                                      airi_render_handle handle,
                                      float delta_seconds,
                                      airi_render_vertex *out_vertices,
                                      size_t vertex_cap,
                                      uint32_t *out_indices,
                                      size_t index_cap,
                                      airi_render_draw *out_draws,
                                      size_t draw_cap) {
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        return airi_vrm_render(backend, handle, delta_seconds, out_vertices,
                               vertex_cap, out_indices, index_cap, out_draws,
                               draw_cap);
    }
    backend->lastError = "airi_render_render: no native backend for this model kind";
    return 2;
}

extern "C" int32_t airi_render_head_uv(const airi_render_backend *backend,
                                         airi_render_handle handle,
                                         float *out_uv) {
    if (!backend || backend->kind != AIRI_RENDER_KIND_VRM) return 1;
    return anima_vrm_head_uv(static_cast<const VrmCInstance *>(backend->vrm), handle.id, out_uv);
}

extern "C" int32_t airi_render_output(airi_render_backend *backend,
                                      airi_render_handle handle,
                                      float delta_seconds,
                                      airi_render_page *out_page) {
    if (!backend || !out_page) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        auto *renderer = static_cast<VrmCInstance *>(backend->vrm);
        const auto rc = anima_vrm_output(renderer, handle.id, delta_seconds, out_page);
        if (rc != 0) backend->lastError = anima_vrm_last_error(renderer);
        return rc;
    }
    backend->lastError = "airi_render_output: no native backend for this model kind";
    return 2;
}

extern "C" int32_t airi_render_set_options(airi_render_backend *backend,
                                           airi_render_handle handle,
                                           const char *options_json) {
    (void) options_json;
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        // VRM takes no options yet; validate the handle then no-op.
        float probe = 0.0f;
        return airi_vrm_get_lip_sync(backend, handle, &probe);
    }
    backend->lastError = "airi_render_set_options: no native backend for this model kind";
    return 2;
}

extern "C" int32_t airi_render_is_available(airi_render_backend *backend) {
    if (!backend) return 0;
    switch (backend->kind) {
        case AIRI_RENDER_KIND_VRM:
            return 1;
        default:
            // Reserved 1-3 and Inochi2D (4) have no C++ backend.
            return 0;
    }
}

extern "C" int32_t airi_render_set_lip_sync(airi_render_backend *backend,
                                            airi_render_handle handle,
                                            float weight) {
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        return airi_vrm_set_lip_sync(backend, handle, weight);
    }
    backend->lastError = "airi_render_set_lip_sync: no native backend for this model kind";
    return 2;
}

extern "C" int32_t airi_render_set_visemes(airi_render_backend *backend,
                                           airi_render_handle handle,
                                           float aa, float ih, float ou, float ee, float oh) {
    if (!backend) return 1;
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        backend->lastError = "airi_render_set_visemes: unknown handle";
        return 2;
    }
    float values[] = {aa, ih, ou, ee, oh};
    for (float &value : values) {
        value = std::isfinite(value) ? (value < 0.0f ? 0.0f : (value > 1.0f ? 1.0f : value)) : 0.0f;
    }
    int32_t status = 0;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        auto *renderer = static_cast<VrmCInstance *>(backend->vrm);
        status = anima_vrm_set_visemes(renderer, handle.id, values[0], values[1], values[2], values[3], values[4]);
        if (status != 0) backend->lastError = anima_vrm_last_error(renderer);
    } else {
        backend->lastError = "airi_render_set_visemes: no native backend for this model kind";
        status = 2;
    }
    if (status == 0) {
        for (size_t i = 0; i < 5; ++i) it->second.visemes[i] = values[i];
    }
    return status;
}

extern "C" int32_t airi_render_get_visemes(airi_render_backend *backend,
                                           airi_render_handle handle,
                                           float *aa, float *ih, float *ou, float *ee, float *oh) {
    if (!backend) return 1;
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        backend->lastError = "airi_render_get_visemes: unknown handle";
        return 2;
    }
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        return anima_vrm_get_visemes(static_cast<VrmCInstance *>(backend->vrm), handle.id, aa, ih, ou, ee, oh);
    }
    float *outputs[] = {aa, ih, ou, ee, oh};
    for (size_t i = 0; i < 5; ++i) {
        if (outputs[i]) *outputs[i] = it->second.visemes[i];
    }
    return 0;
}

extern "C" int32_t airi_render_set_emotion(airi_render_backend *backend,
                                           airi_render_handle handle,
                                           const char *tag,
                                           const char *kind,
                                           float intensity,
                                           uint64_t seq,
                                           int64_t ts_ms) {
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        return airi_vrm_set_emotion(backend, handle, tag, kind, intensity, seq, ts_ms);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        backend->lastError = "airi_render_set_emotion: unknown handle";
        return 2;
    }
    it->second.emotionTag = tag ? tag : "";
    it->second.emotionKind = kind ? kind : "";
    it->second.emotionIntensity = std::isfinite(intensity) ? (intensity < 0.0f ? 0.0f : (intensity > 1.0f ? 1.0f : intensity)) : 0.0f;
    it->second.emotionSeq = seq;
    it->second.emotionTsMs = ts_ms;
    return 0;
}

namespace {
int32_t motion_result(airi_render_backend *backend, int32_t status) {
    if (status != 0 && backend->kind == AIRI_RENDER_KIND_VRM)
        backend->lastError = anima_vrm_last_error(static_cast<VrmCInstance *>(backend->vrm));
    return status;
}
bool motion_equal(const std::string &a, const std::string &b) {
    return a.size() == b.size() && std::equal(a.begin(), a.end(), b.begin(),
        [](unsigned char x, unsigned char y) { return std::tolower(x) == std::tolower(y); });
}
float motion_option(float value, float fallback, float maximum) {
    return std::isfinite(value) ? std::clamp(value, 0.0f, maximum) : fallback;
}
bool motion_backend(airi_render_backend *backend, airi_render_handle handle) {
    if (!backend) return false;
    if (backend->models.find(handle.id) == backend->models.end()) {
        backend->lastError = "named motion: unknown handle";
        return false;
    }
    return true;
}
}

extern "C" int32_t airi_render_load_motion(airi_render_backend *backend,
    airi_render_handle handle, const char *name, const char *asset_path) {
    if (!motion_backend(backend, handle)) return 1;
    if (!name || !asset_path) { backend->lastError = "motion name and path are required"; return 1; }
    if (backend->kind == AIRI_RENDER_KIND_VRM)
        return motion_result(backend, anima_vrm_load_vrma(static_cast<VrmCInstance *>(backend->vrm), handle.id, name, asset_path));
    backend->lastError = "external motion clips are unsupported for this model kind";
    return 1;
}

extern "C" int32_t airi_render_stop_motion(airi_render_backend *backend,
    airi_render_handle handle, float fade_secs) {
    if (!motion_backend(backend, handle)) return 1;
    fade_secs = motion_option(fade_secs, 0.3f, 60.0f);
    if (backend->kind == AIRI_RENDER_KIND_VRM)
        return motion_result(backend, anima_vrm_stop_motion(static_cast<VrmCInstance *>(backend->vrm), handle.id, fade_secs));
    backend->lastError = "motions are unsupported for this model kind";
    return 1;
}

extern "C" int32_t airi_render_play_motion(airi_render_backend *backend,
    airi_render_handle handle, const char *name, int32_t loop_mode,
    float crossfade_secs, float time_scale) {
    if (!motion_backend(backend, handle)) return 1;
    if (!name || loop_mode < -1 || loop_mode > 1) {
        backend->lastError = "motion name is required and loop mode must be -1, 0, or 1";
        return 1;
    }
    if (backend->kind == AIRI_RENDER_KIND_VRM)
        return motion_result(backend, anima_vrm_play_motion(static_cast<VrmCInstance *>(backend->vrm), handle.id, name, loop_mode, crossfade_secs, time_scale));
    std::string key(name);
    const auto first = key.find_first_not_of(" \t\r\n");
    key = first == std::string::npos ? "" : key.substr(first, key.find_last_not_of(" \t\r\n") - first + 1);
    if (key.size() >= 5 && motion_equal(key.substr(key.size() - 5), "#loop")) key.resize(key.size() - 5);
    if (key.empty() || motion_equal(key, "stop") || motion_equal(key, "__STOP__"))
        return airi_render_stop_motion(backend, handle, 0.3f);
    backend->lastError = "external motion clips are unsupported for this model kind";
    return 1;
}

extern "C" int32_t airi_render_get_active_motion(airi_render_backend *backend,
    airi_render_handle handle, const char **out_name, int32_t *out_loop,
    float *out_crossfade, float *out_time_scale) {
    if (!motion_backend(backend, handle)) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM)
        return motion_result(backend, anima_vrm_get_active_motion(static_cast<VrmCInstance *>(backend->vrm), handle.id, out_name, out_loop, out_crossfade, out_time_scale));
    const auto &model = backend->models.at(handle.id);
    if (out_name) *out_name = model.motion_name.c_str();
    if (out_loop) *out_loop = model.motion_loop ? 1 : 0;
    if (out_crossfade) *out_crossfade = motion_option(model.motion_crossfade, 0.5f, 60.0f);
    if (out_time_scale) *out_time_scale = motion_option(model.motion_time_scale, 1.0f, 100.0f);
    return 0;
}

extern "C" int32_t airi_render_set_ambient_phase(airi_render_backend *backend,
                                                 airi_render_handle handle,
                                                 float phase) {
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        return airi_vrm_set_ambient_phase(backend, handle, phase);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        backend->lastError = "airi_render_set_ambient_phase: unknown handle";
        return 2;
    }
    it->second.ambientPhase = std::isfinite(phase) ? (phase < 0.0f ? 0.0f : (phase > 1.0f ? 1.0f : phase)) : 0.0f;
    return 0;
}

extern "C" int32_t airi_render_dispose(airi_render_backend *backend,
                                       airi_render_handle handle) {
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        return airi_vrm_dispose(backend, handle);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) return 0; // idempotent
    if (backend->release_texture) {
        for (uint32_t id : it->second.texture_ids) {
            backend->release_texture(backend->ctx, id);
        }
    }
    backend->models.erase(it);
    return 0;
}

extern "C" int32_t airi_render_get_lip_sync(airi_render_backend *backend, airi_render_handle handle, float *out_weight) {
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        // Read the sink back from the native renderer, not the table copy.
        return airi_vrm_get_lip_sync(backend, handle, out_weight);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) { backend->lastError = "airi_render_get_lip_sync: unknown handle"; return 2; }
    if (out_weight) *out_weight = it->second.lipSync;
    return 0;
}

extern "C" int32_t airi_render_get_emotion(airi_render_backend *backend, airi_render_handle handle, const char **out_tag, const char **out_kind, float *out_intensity, uint64_t *out_seq, int64_t *out_ts_ms) {
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        return airi_vrm_get_emotion(backend, handle, out_tag, out_kind,
                                    out_intensity, out_seq, out_ts_ms);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) { backend->lastError = "airi_render_get_emotion: unknown handle"; return 2; }
    if (out_tag) *out_tag = it->second.emotionTag.c_str();
    if (out_kind) *out_kind = it->second.emotionKind.c_str();
    if (out_intensity) *out_intensity = it->second.emotionIntensity;
    if (out_seq) *out_seq = it->second.emotionSeq;
    if (out_ts_ms) *out_ts_ms = it->second.emotionTsMs;
    return 0;
}

extern "C" int32_t airi_render_get_ambient_phase(airi_render_backend *backend, airi_render_handle handle, float *out_phase) {
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        return airi_vrm_get_ambient_phase(backend, handle, out_phase);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) { backend->lastError = "airi_render_get_ambient_phase: unknown handle"; return 2; }
    if (out_phase) *out_phase = it->second.ambientPhase;
    return 0;
}
