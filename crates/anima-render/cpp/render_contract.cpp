// SPDX-License-Identifier: MIT
// Implementation of the frozen render/texture C ABI (render_contract.h).
//
// This file is the per-OS-agnostic part of the contract: it owns the backend
// table and dispatches to a concrete renderer registered beneath it. The first
// concrete renderer is the spine-cpp backend in spine_shell.{h,cpp}; 3D
// backends (VRM/MMD) register the same way. The GPU layer (texture mint /
// release) is injected by the platform at airi_render_create and never
// fabricated here, so Dart only ever holds the opaque texture_id.

#include "render_contract.h"
#include "render_contract_internal.h"
#include "vrm_backend.h"
#include "mmd_backend.h"
#include "live2d_backend.h"

// The VRM backend's per-model state, defined in vrm_backend.cpp.
struct VrmModel;

#include "spine_shell.h"

// Rust owns ZIP extraction and cache validation. Both formats populate the
// same session before platform texture registration.
struct AnimaSpineRaster;
extern "C" int32_t anima_spine_load_zip_and_raster(
    airi_spine_session *session, const char *path, const uint8_t *bytes,
    size_t len, char *error, size_t error_cap, const void *cache_root,
    float render_scale, AnimaSpineRaster **out_raster);

// CPU Spine rasterizer (Rust `spine_native::raster`); produces the single
// composited RGBA8 output page the contract reports for Spine models.
extern "C" {
AnimaSpineRaster *anima_spine_raster_create_from_dir(const char *asset_path, const char *const *page_names, size_t page_count, float render_scale);
void anima_spine_raster_set_render_scale(AnimaSpineRaster *raster, float render_scale);
void anima_spine_raster_render(AnimaSpineRaster *raster, const airi_render_vertex *vertices, size_t vertex_count, const uint32_t *indices, size_t index_count, const airi_render_draw *draws, size_t draw_count);
int32_t anima_spine_raster_output(const AnimaSpineRaster *raster, uint32_t *out_width, uint32_t *out_height, const uint8_t **out_pixels, size_t *out_pixels_len);
void anima_spine_raster_destroy(AnimaSpineRaster *raster);
}

// Additive options entry points declared by the per-kind backends
// (`mmd_backend.h`, `live2d_backend.h`, `spine_shell.h`); forward-declared
// here so the frozen dispatch below does not depend on their landing order.
extern "C" {
// cache_root is a borrowed Rust path, never dereferenced or retained in C++.
int32_t airi_render_load_in_cache(airi_render_backend *, const char *, const char *, const void *, airi_render_handle *);
int32_t airi_mmd_load_in_cache(airi_render_backend *, const char *, const char *, const void *, airi_render_handle *);
int32_t airi_mmd_set_options(struct airi_render_backend *backend, airi_render_handle handle, const char *options_json);
int32_t airi_live2d_load_with_options(struct airi_render_backend *backend, const char *asset_path, const char *options_json, airi_render_handle *out_handle);
int32_t airi_live2d_set_options(struct airi_render_backend *backend, airi_render_handle handle, const char *options_json);
int32_t airi_live2d_is_available(struct airi_render_backend *backend);
void airi_spine_set_animation_speed(airi_spine_session *session, float speed);
void airi_spine_set_render_scale(airi_spine_session *session, float scale);
int32_t airi_spine_has_animation(const airi_spine_session *session, const char *name);
int32_t anima_vrm_output(VrmCInstance *, uint64_t, float, airi_render_page *);
int32_t anima_vrm_head_uv(const VrmCInstance *, uint64_t, float *);
int32_t anima_mmd_output(MmdCInstance *, uint64_t, float, airi_render_page *);
int32_t anima_vrm_set_visemes(VrmCInstance *renderer, uint64_t id, float aa, float ih, float ou, float ee, float oh);
int32_t anima_mmd_set_visemes(MmdCInstance *renderer, uint64_t id, float aa, float ih, float ou, float ee, float oh);
int32_t anima_vrm_get_visemes(VrmCInstance *renderer, uint64_t id, float *aa, float *ih, float *ou, float *ee, float *oh);
int32_t anima_mmd_get_visemes(MmdCInstance *renderer, uint64_t id, float *aa, float *ih, float *ou, float *ee, float *oh);
int32_t anima_vrm_load_vrma(VrmCInstance *, uint64_t, const char *, const char *);
int32_t anima_vrm_play_motion(VrmCInstance *, uint64_t, const char *, int32_t, float, float);
int32_t anima_vrm_stop_motion(VrmCInstance *, uint64_t, float);
int32_t anima_vrm_get_active_motion(VrmCInstance *, uint64_t, const char **, int32_t *, float *, float *);
int32_t anima_mmd_load_motion(MmdCInstance *, uint64_t, const char *, const char *);
int32_t anima_mmd_play_motion(MmdCInstance *, uint64_t, const char *, int32_t, float, float);
int32_t anima_mmd_stop_motion(MmdCInstance *, uint64_t, float);
int32_t anima_mmd_get_active_motion(MmdCInstance *, uint64_t, const char **, int32_t *, float *, float *);
}

#include <cmath>
#include <algorithm>
#include <cctype>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <utility>
#include <vector>

namespace {
airi_render_handle make_handle(airi_render_backend *b, uint32_t texture_id) {
    airi_render_handle h{};
    h.id = b->nextId++;
    h.texture_id = texture_id;
    return h;
}

void rasterizeSpine(AnimaSpineRaster *raster, const SpineFrame &frame) {
    anima_spine_raster_render(raster, frame.vertices.data(), frame.vertices.size(),
                              frame.indices.data(), frame.indices.size(),
                              frame.draws.data(), frame.draws.size());
}

const SpineFrame &advanceSpine(airi_render_backend *backend, airi_render_handle handle,
                               ModelEntry &model, float delta_seconds) {
    delta_seconds = std::isfinite(delta_seconds) ? std::max(0.0f, delta_seconds) : 0.0f;
    airi_spine_update(model.session, delta_seconds);
    if (!model.motion_name.empty() && !model.motion_loop) {
        model.motion_elapsed += delta_seconds * model.motion_time_scale *
                                airi_spine_get_animation_speed(model.session);
        if (model.motion_elapsed >= model.motion_duration)
            airi_render_stop_motion(backend, handle, model.motion_crossfade);
    }
    return collectSpineFrame(model.session);
}

static bool readFile(const char *path, std::vector<uint8_t> &out) {
    FILE *f = std::fopen(path, "rb");
    if (!f) return false;
    std::fseek(f, 0, SEEK_END);
    long sz = std::ftell(f);
    std::fseek(f, 0, SEEK_SET);
    if (sz < 0) { std::fclose(f); return false; }
    out.resize((size_t) sz);
    if (sz > 0 && std::fread(out.data(), 1, (size_t) sz, f) != (size_t) sz) {
        std::fclose(f);
        out.clear();
        return false;
    }
    std::fclose(f);
    return true;
}

static uint32_t rdU32(const uint8_t *p) {
    return (uint32_t) p[0] | ((uint32_t) p[1] << 8) |
           ((uint32_t) p[2] << 16) | ((uint32_t) p[3] << 24);
}

// Decode the original length-prefixed format alongside ordinary ZIP exports.
static bool loadSpine(airi_spine_session *session, const char *path,
                      const std::vector<uint8_t> &data, std::string &error,
                      const void *cache_root, float scale, AnimaSpineRaster **raster) {
    if (data.size() >= 4 && std::memcmp(data.data(), "PK\x03\x04", 4) == 0) {
        char message[512]{};
        if (!anima_spine_load_zip_and_raster(session, path, data.data(), data.size(),
                                            message, sizeof(message), cache_root, scale, raster)) {
            error = message;
            return false;
        }
        return true;
    }
    if (data.empty() || data[0] != (uint8_t) AIRI_RENDER_KIND_SPINE) {
        error = "airi_render_load: bad bundle kind";
        return false;
    }
    if (data.size() < 10) {
        error = "airi_render_load: truncated";
        return false;
    }
    uint32_t skel_len = rdU32(data.data() + 2);
    if (skel_len > data.size() - 10) {
        error = "airi_render_load: truncated";
        return false;
    }
    const uint8_t *skel = data.data() + 6;
    uint32_t atlas_len = rdU32(skel + skel_len);
    if (atlas_len > data.size() - 10 - skel_len) {
        error = "airi_render_load: truncated";
        return false;
    }
    const char *atlas = reinterpret_cast<const char *>(skel + skel_len + 4);
    if (!airi_spine_load(session, skel, skel_len, data[1] != 0, atlas, atlas_len)) {
        const char *err = airi_spine_last_error(session);
        error = err ? err : "airi_spine_load failed";
        return false;
    }
    return true;
}

static float clamp01(float v) {
    if (std::isnan(v)) return 0.0f;
    if (v < 0.0f) return 0.0f;
    if (v > 1.0f) return 1.0f;
    return v;
}

static float clampRange(float v, float lo, float hi) {
    if (std::isnan(v)) return lo;
    if (v < lo) return lo;
    if (v > hi) return hi;
    return v;
}

// Tiny safe extractor for flat camelCase keys in an options object such as
// {"renderScale":2.0,"idleAnimationEnabled":false}. No JSON dependency: it
// only locates `"key"` then parses the following bool/number after ':', so
// malformed input simply reports the key as absent.
static const char *jsonFieldValue(const char *json, const char *key) {
    if (!json || !key) return nullptr;
    std::string needle = std::string("\"") + key + "\"";
    const char *p = std::strstr(json, needle.c_str());
    if (!p) return nullptr;
    p += needle.size();
    while (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r') ++p;
    if (*p != ':') return nullptr;
    ++p;
    while (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r') ++p;
    return (*p == '\0') ? nullptr : p;
}

static bool jsonGetBool(const char *json, const char *key, bool &out) {
    const char *p = jsonFieldValue(json, key);
    if (!p) return false;
    if (std::strncmp(p, "true", 4) == 0) { out = true; return true; }
    if (std::strncmp(p, "false", 5) == 0) { out = false; return true; }
    return false;
}

static bool jsonGetNumber(const char *json, const char *key, float &out) {
    const char *p = jsonFieldValue(json, key);
    if (!p) return false;
    char *end = nullptr;
    double v = std::strtod(p, &end);
    if (end == p) return false;
    out = (float) v;
    return true;
}

struct SpineOptions {
    float renderScale = 1.0f;
    float mixDuration = 0.2f;
    float animationSpeed = 1.0f;
    bool idleAnimationEnabled = true;
};

// Fill `opts` from `json`, keeping defaults for absent keys; when
// `only_present` is set, report which keys were present via the flags.
static void parseSpineOptions(const char *json, SpineOptions &opts,
                              bool *hasScale, bool *hasMix, bool *hasSpeed,
                              bool *hasIdle) {
    float v = 0.0f;
    bool b = false;
    bool present = jsonGetNumber(json, "renderScale", v);
    if (hasScale) *hasScale = present;
    if (present) opts.renderScale = v;
    present = jsonGetNumber(json, "mixDuration", v);
    if (hasMix) *hasMix = present;
    if (present) opts.mixDuration = v;
    present = jsonGetNumber(json, "animationSpeed", v);
    if (hasSpeed) *hasSpeed = present;
    if (present) opts.animationSpeed = v;
    present = jsonGetBool(json, "idleAnimationEnabled", b);
    if (hasIdle) *hasIdle = present;
    if (present) opts.idleAnimationEnabled = b;
    opts.renderScale = clampRange(opts.renderScale, 0.1f, 4.0f);
    opts.mixDuration = clampRange(opts.mixDuration, 0.0f, 60.0f);
    opts.animationSpeed = clampRange(opts.animationSpeed, 0.0f, 16.0f);
}
} // namespace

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
        anima_spine_raster_destroy(
            reinterpret_cast<AnimaSpineRaster *>(kv.second.spine_raster));
        kv.second.spine_raster = nullptr;
        airi_spine_destroy(kv.second.session);
    }
    airi_vrm_shutdown(backend);
    airi_mmd_shutdown(backend);
    airi_live2d_shutdown(backend);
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
    if (!backend || !asset_path || !out_handle) {
        if (backend) backend->lastError = "airi_render_load: null argument";
        return 1;
    }
    backend->lastError.clear();
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        // The VRM driver owns its own per-model state, page ids and sink
        // read-back; the frozen signature and the Spine path are unchanged.
        airi_render_handle vrm_handle{};
        int32_t vrm_status = airi_vrm_load(backend, asset_path, &vrm_handle);
        if (vrm_status == 0) *out_handle = vrm_handle;
        return vrm_status;
    }
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        airi_render_handle mmd_handle{};
        int32_t mmd_status = airi_mmd_load_in_cache(backend, asset_path, options_json, cache_root, &mmd_handle);
        if (mmd_status == 0) *out_handle = mmd_handle;
        return mmd_status;
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        // Reserved kind: the backend is compiled in and fails loudly with
        // "Cubism Core not present" until the user fetches the Cubism SDK.
        return airi_live2d_load_with_options(backend, asset_path, options_json, out_handle);
    }
    if (backend->kind != AIRI_RENDER_KIND_SPINE) {
        // Every other kind still has no native backend.
        backend->lastError =
            "airi_render_load: no native backend for this model kind yet";
        return 2;
    }

    std::vector<uint8_t> data;
    if (!readFile(asset_path, data)) {
        backend->lastError = "airi_render_load: cannot read bundle";
        return 1;
    }
    SpineOptions opts;
    parseSpineOptions(options_json, opts, nullptr, nullptr, nullptr, nullptr);
    airi_spine_session *session = airi_spine_create();
    AnimaSpineRaster *raster = nullptr;
    if (!loadSpine(session, asset_path, data, backend->lastError, cache_root, opts.renderScale, &raster)) {
        airi_spine_destroy(session);
        return 1;
    }
    airi_spine_set_default_mix(session, opts.mixDuration);
    airi_spine_set_animation_speed(session, opts.animationSpeed);
    airi_spine_set_render_scale(session, opts.renderScale);
    if (opts.idleAnimationEnabled && airi_spine_has_animation(session, "idle")) {
        airi_spine_set_animation(session, 0, "idle", 1);
    }

    // CPU-rasterize the atlas into one composited RGBA8 output page. Exactly
    // one platform texture is minted for that page (never one per atlas page).
    if (!raster) {
        size_t count = airi_spine_page_count(session);
        std::vector<const char *> page_names;
        page_names.reserve(count);
        for (size_t i = 0; i < count; ++i) {
            const char *name = airi_spine_page_image(session, i);
            page_names.push_back(name ? name : "");
        }
        raster = anima_spine_raster_create_from_dir(asset_path, page_names.data(),
                                                   page_names.size(), opts.renderScale);
    }
    if (!raster) {
        backend->lastError = "airi_render_load: spine rasterizer unavailable";
        airi_spine_destroy(session);
        return 1;
    }

    // Pose once so the output page already holds real pixels after load.
    airi_spine_update(session, 0.0f);
    rasterizeSpine(raster, collectSpineFrame(session));

    uint32_t out_w = 0, out_h = 0;
    const uint8_t *out_pixels = nullptr;
    size_t out_pixels_len = 0;
    anima_spine_raster_output(raster, &out_w, &out_h, &out_pixels, &out_pixels_len);

    ModelEntry entry{};
    entry.session = session;
    entry.spine_raster = raster;
    entry.spine_render_scale = opts.renderScale;
    entry.spine_idle_enabled = opts.idleAnimationEnabled;
    if (airi_spine_page_count(session) > 0) {
        const char *first = airi_spine_page_image(session, 0);
        entry.spine_page_name = first ? first : "spine-output";
    } else {
        entry.spine_page_name = "spine-output";
    }
    uint32_t tid = backend->register_texture
        ? backend->register_texture(backend->ctx, out_w, out_h) : 0;
    entry.texture_ids.push_back(tid);
    uint64_t id = backend->nextId++;
    backend->models[id] = std::move(entry);
    airi_render_handle h{};
    h.id = id;
    h.texture_id = tid;
    *out_handle = h;
    return 0;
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
    // VRM/MMD models live in their own per-kind tables, not `models` (which
    // is Spine-only). Dispatch before looking up a Spine session.
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        return airi_mmd_pages(backend, handle, out_pages, page_cap, out_count);
    }
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        return airi_vrm_pages(backend, handle, out_pages, page_cap, out_count);
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        return airi_live2d_pages(backend, handle, out_pages, page_cap,
                                 out_count);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        backend->lastError = "airi_render_pages: unknown handle";
        return 2;
    }
    // One composited RGBA8 output page from the CPU rasterizer.
    if (out_count) *out_count = 1;
    if (page_cap < 1) return 3;
    {
        uint32_t out_w = 0, out_h = 0;
        const uint8_t *out_pixels = nullptr;
        size_t out_pixels_len = 0;
        auto *raster = reinterpret_cast<AnimaSpineRaster *>(it->second.spine_raster);
        if (raster) {
            anima_spine_raster_output(raster, &out_w, &out_h, &out_pixels, &out_pixels_len);
        }
        airi_render_page page{};
        page.name = it->second.spine_page_name.c_str();
        page.width = out_w;
        page.height = out_h;
        page.format = AIRI_RENDER_TEX_RGBA8;
        page.premultiplied_alpha = 1;
        page.pixels = out_pixels;
        page.pixels_len = out_pixels_len;
        out_pages[0] = page;
    }
    return 0;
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
    // The VRM driver owns the per-model geometry, so the counters must come
    // from airi_vrm_frame_counts; only the Spine table is reachable below.
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        airi_vrm_frame_counts(backend, handle, out_vertices, out_indices, out_draws);
        return;
    }
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        airi_mmd_frame_counts(backend, handle, out_vertices, out_indices, out_draws);
        return;
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        airi_live2d_frame_counts(backend, handle, out_vertices, out_indices,
                                 out_draws);
        return;
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        if (out_vertices) *out_vertices = 0;
        if (out_indices) *out_indices = 0;
        if (out_draws) *out_draws = 0;
        return;
    }
    airi_spine_draw_counts(it->second.session, out_vertices, out_indices,
                           out_draws);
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
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        return airi_mmd_render(backend, handle, delta_seconds, out_vertices,
                               vertex_cap, out_indices, index_cap, out_draws,
                               draw_cap);
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        return airi_live2d_render(backend, handle, delta_seconds, out_vertices,
                                  vertex_cap, out_indices, index_cap, out_draws,
                                  draw_cap);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        backend->lastError = "airi_render_render: unknown handle";
        return 2;
    }
    const auto &frame = advanceSpine(backend, handle, it->second, delta_seconds);
    if (frame.vertices.size() > vertex_cap || frame.indices.size() > index_cap ||
        frame.draws.size() > draw_cap) return 3;
    std::copy(frame.vertices.begin(), frame.vertices.end(), out_vertices);
    std::copy(frame.indices.begin(), frame.indices.end(), out_indices);
    std::copy(frame.draws.begin(), frame.draws.end(), out_draws);
    rasterizeSpine(static_cast<AnimaSpineRaster *>(it->second.spine_raster), frame);
    return 0;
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
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        return airi_live2d_output(backend, handle, delta_seconds, out_page);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        backend->lastError = "airi_render_output: unknown handle";
        return 2;
    }
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        auto *renderer = static_cast<VrmCInstance *>(backend->vrm);
        const auto rc = anima_vrm_output(renderer, handle.id, delta_seconds, out_page);
        if (rc != 0) backend->lastError = anima_vrm_last_error(renderer);
        return rc;
    }
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        auto *renderer = static_cast<MmdCInstance *>(backend->mmd);
        const auto rc = anima_mmd_output(renderer, handle.id, delta_seconds, out_page);
        if (rc != 0) backend->lastError = anima_mmd_last_error(renderer);
        return rc;
    }
    const auto &frame = advanceSpine(backend, handle, it->second, delta_seconds);
    rasterizeSpine(static_cast<AnimaSpineRaster *>(it->second.spine_raster), frame);
    size_t count = 0;
    return airi_render_pages(backend, handle, out_page, 1, &count);
}

extern "C" int32_t airi_render_set_options(airi_render_backend *backend,
                                           airi_render_handle handle,
                                           const char *options_json) {
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        return airi_mmd_set_options(backend, handle, options_json);
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        return airi_live2d_set_options(backend, handle, options_json);
    }
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        // VRM takes no options yet; validate the handle then no-op.
        float probe = 0.0f;
        return airi_vrm_get_lip_sync(backend, handle, &probe);
    }
    if (backend->kind != AIRI_RENDER_KIND_SPINE) return 2;
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        backend->lastError = "airi_render_set_options: unknown handle";
        return 2;
    }
    SpineOptions opts;
    opts.renderScale = it->second.spine_render_scale;
    opts.idleAnimationEnabled = it->second.spine_idle_enabled;
    bool hasScale = false, hasMix = false, hasSpeed = false, hasIdle = false;
    parseSpineOptions(options_json, opts, &hasScale, &hasMix, &hasSpeed, &hasIdle);
    if (hasMix) airi_spine_set_default_mix(it->second.session, opts.mixDuration);
    if (hasSpeed) airi_spine_set_animation_speed(it->second.session, opts.animationSpeed);
    if (hasScale) {
        it->second.spine_render_scale = opts.renderScale;
        airi_spine_set_render_scale(it->second.session, opts.renderScale);
        if (it->second.spine_raster) {
            anima_spine_raster_set_render_scale(
                reinterpret_cast<AnimaSpineRaster *>(it->second.spine_raster),
                opts.renderScale);
        }
    }
    if (hasIdle && opts.idleAnimationEnabled != it->second.spine_idle_enabled) {
        it->second.spine_idle_enabled = opts.idleAnimationEnabled;
        if (!opts.idleAnimationEnabled) {
            airi_spine_set_empty_animation(it->second.session, 0, 0.0f);
        } else if (airi_spine_has_animation(it->second.session, "idle")) {
            airi_spine_set_animation(it->second.session, 0, "idle", 1);
        }
    }
    return 0;
}

extern "C" int32_t airi_render_is_available(airi_render_backend *backend) {
    if (!backend) return 0;
    switch (backend->kind) {
        case AIRI_RENDER_KIND_VRM:
        case AIRI_RENDER_KIND_SPINE:
        case AIRI_RENDER_KIND_MMD:
            return 1;
        case AIRI_RENDER_KIND_LIVE2D:
            return airi_live2d_is_available(backend);
        default:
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
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        return airi_mmd_set_lip_sync(backend, handle, weight);
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        return airi_live2d_set_lip_sync(backend, handle, weight);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        backend->lastError = "airi_render_set_lip_sync: unknown handle";
        return 2;
    }
    it->second.lipSync = clamp01(weight);
    airi_spine_set_lip_sync(it->second.session, it->second.lipSync);
    return 0;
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
    float maximum = 0.0f;
    for (float &value : values) {
        value = std::isfinite(value) ? clamp01(value) : 0.0f;
        if (value > maximum) maximum = value;
    }
    int32_t status = 0;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        auto *renderer = static_cast<VrmCInstance *>(backend->vrm);
        status = anima_vrm_set_visemes(renderer, handle.id, values[0], values[1], values[2], values[3], values[4]);
        if (status != 0) backend->lastError = anima_vrm_last_error(renderer);
    } else if (backend->kind == AIRI_RENDER_KIND_MMD) {
        auto *renderer = static_cast<MmdCInstance *>(backend->mmd);
        status = anima_mmd_set_visemes(renderer, handle.id, values[0], values[1], values[2], values[3], values[4]);
        if (status != 0) backend->lastError = anima_mmd_last_error(renderer);
    } else {
        status = airi_render_set_lip_sync(backend, handle, maximum);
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
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        return anima_mmd_get_visemes(static_cast<MmdCInstance *>(backend->mmd), handle.id, aa, ih, ou, ee, oh);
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
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        return airi_mmd_set_emotion(backend, handle, tag, kind, intensity, seq, ts_ms);
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        return airi_live2d_set_emotion(backend, handle, tag, kind, intensity, seq, ts_ms);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        backend->lastError = "airi_render_set_emotion: unknown handle";
        return 2;
    }
    it->second.emotionTag = tag ? tag : "";
    it->second.emotionKind = kind ? kind : "";
    it->second.emotionIntensity = clamp01(intensity);
    it->second.emotionSeq = seq;
    it->second.emotionTsMs = ts_ms;
    if (it->second.emotionKind != "motion") {
        if (it->second.emotionIntensity == 0.0f) {
            // Release the overlay even on skeletons without a named neutral clip.
            airi_spine_set_empty_animation(it->second.session, 2, 0.0f);
        } else if (!it->second.emotionTag.empty()) {
            airi_spine_set_animation(it->second.session, 2, it->second.emotionTag.c_str(), 0);
        }
    }
    return 0;
}

namespace {
int32_t motion_result(airi_render_backend *backend, int32_t status) {
    if (status != 0) {
        if (backend->kind == AIRI_RENDER_KIND_VRM)
            backend->lastError = anima_vrm_last_error(static_cast<VrmCInstance *>(backend->vrm));
        else if (backend->kind == AIRI_RENDER_KIND_MMD)
            backend->lastError = anima_mmd_last_error(static_cast<MmdCInstance *>(backend->mmd));
    }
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
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        backend->lastError = "named motions unsupported: Cubism Core not present";
        return false;
    }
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
    if (backend->kind == AIRI_RENDER_KIND_MMD)
        return motion_result(backend, anima_mmd_load_motion(static_cast<MmdCInstance *>(backend->mmd), handle.id, name, asset_path));
    backend->lastError = "Spine motions are embedded in the loaded skeleton; external clips are unsupported";
    return 1;
}

extern "C" int32_t airi_render_stop_motion(airi_render_backend *backend,
    airi_render_handle handle, float fade_secs) {
    if (!motion_backend(backend, handle)) return 1;
    fade_secs = motion_option(fade_secs, 0.3f, 60.0f);
    if (backend->kind == AIRI_RENDER_KIND_VRM)
        return motion_result(backend, anima_vrm_stop_motion(static_cast<VrmCInstance *>(backend->vrm), handle.id, fade_secs));
    if (backend->kind == AIRI_RENDER_KIND_MMD)
        return motion_result(backend, anima_mmd_stop_motion(static_cast<MmdCInstance *>(backend->mmd), handle.id, fade_secs));
    auto &model = backend->models.at(handle.id);
    airi_spine_set_empty_animation(model.session, 1, fade_secs);
    model.motion_name.clear();
    return 0;
}

static int32_t play_spine_clip(airi_render_backend *backend, airi_render_handle handle,
                               const std::string &key, bool looping, float fade, float speed);

extern "C" int32_t airi_render_play_spine_clip(airi_render_backend *backend,
    airi_render_handle handle, const char *name, int32_t looping) {
    if (!motion_backend(backend, handle)) return 1;
    if (backend->kind != AIRI_RENDER_KIND_SPINE || !name || !*name || (looping != 0 && looping != 1)) {
        backend->lastError = "expected a Spine clip name and a boolean loop flag";
        return 1;
    }
    return play_spine_clip(backend, handle, name, looping != 0, 0.0f, 1.0f);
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
    if (backend->kind == AIRI_RENDER_KIND_MMD)
        return motion_result(backend, anima_mmd_play_motion(static_cast<MmdCInstance *>(backend->mmd), handle.id, name, loop_mode, crossfade_secs, time_scale));
    std::string key(name);
    const auto first = key.find_first_not_of(" \t\r\n");
    key = first == std::string::npos ? "" : key.substr(first, key.find_last_not_of(" \t\r\n") - first + 1);
    bool suffix = key.size() >= 5 && motion_equal(key.substr(key.size() - 5), "#loop");
    if (suffix) key.resize(key.size() - 5);
    if (key.empty() || motion_equal(key, "stop") || motion_equal(key, "__STOP__"))
        return airi_render_stop_motion(backend, handle, 0.3f);
    const float fade = crossfade_secs < 0.0f ? 0.5f : motion_option(crossfade_secs, 0.5f, 60.0f);
    const float speed = motion_option(time_scale, 1.0f, 100.0f);
    const bool looping = loop_mode == -1 ? suffix : loop_mode == 1;
    return play_spine_clip(backend, handle, key, looping, fade, speed);
}

static int32_t play_spine_clip(airi_render_backend *backend, airi_render_handle handle,
                               const std::string &key, bool looping, float fade, float speed) {
    auto &model = backend->models.at(handle.id);
    const char *canonical = nullptr;
    float duration = 0.0f;
    for (size_t i = 0; i < airi_spine_animation_count(model.session); ++i) {
        const char *candidate = airi_spine_animation_name(model.session, i, &duration);
        if (candidate && key == candidate) { canonical = candidate; break; }
    }
    if (!canonical) {
        for (size_t i = 0; i < airi_spine_animation_count(model.session); ++i) {
            const char *candidate = airi_spine_animation_name(model.session, i, &duration);
            if (candidate && motion_equal(key, candidate)) { canonical = candidate; break; }
        }
    }
    if (!canonical) { backend->lastError = "unknown Spine motion: " + key; return 1; }
    if (!airi_spine_play_motion(model.session, canonical, looping, fade, speed)) {
        backend->lastError = "could not play Spine motion: " + key;
        return 1;
    }
    model.motion_name = canonical;
    model.motion_loop = looping;
    model.motion_crossfade = fade;
    model.motion_time_scale = speed;
    model.motion_elapsed = 0.0f;
    model.motion_duration = motion_option(duration, 0.0f, 1.0e20f);
    return 0;
}

extern "C" int32_t airi_render_get_active_motion(airi_render_backend *backend,
    airi_render_handle handle, const char **out_name, int32_t *out_loop,
    float *out_crossfade, float *out_time_scale) {
    if (!motion_backend(backend, handle)) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM)
        return motion_result(backend, anima_vrm_get_active_motion(static_cast<VrmCInstance *>(backend->vrm), handle.id, out_name, out_loop, out_crossfade, out_time_scale));
    if (backend->kind == AIRI_RENDER_KIND_MMD)
        return motion_result(backend, anima_mmd_get_active_motion(static_cast<MmdCInstance *>(backend->mmd), handle.id, out_name, out_loop, out_crossfade, out_time_scale));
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
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        return airi_mmd_set_ambient_phase(backend, handle, phase);
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        return airi_live2d_set_ambient_phase(backend, handle, phase);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) {
        backend->lastError = "airi_render_set_ambient_phase: unknown handle";
        return 2;
    }
    it->second.ambientPhase = clamp01(phase);
    return 0;
}

extern "C" int32_t airi_render_dispose(airi_render_backend *backend,
                                       airi_render_handle handle) {
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        return airi_vrm_dispose(backend, handle);
    }
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        return airi_mmd_dispose(backend, handle);
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        return airi_live2d_dispose(backend, handle);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) return 0; // idempotent
    if (backend->release_texture) {
        for (uint32_t id : it->second.texture_ids) {
            backend->release_texture(backend->ctx, id);
        }
    }
    anima_spine_raster_destroy(
        reinterpret_cast<AnimaSpineRaster *>(it->second.spine_raster));
    it->second.spine_raster = nullptr;
    airi_spine_destroy(it->second.session);
    backend->models.erase(it);
    return 0;
}

extern "C" int32_t airi_render_get_lip_sync(airi_render_backend *backend, airi_render_handle handle, float *out_weight) {
    if (!backend) return 1;
    if (backend->kind == AIRI_RENDER_KIND_VRM) {
        // Read the sink back from the native renderer, not the table copy.
        return airi_vrm_get_lip_sync(backend, handle, out_weight);
    }
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        return airi_mmd_get_lip_sync(backend, handle, out_weight);
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        return airi_live2d_get_lip_sync(backend, handle, out_weight);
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
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        return airi_mmd_get_emotion(backend, handle, out_tag, out_kind,
                                    out_intensity, out_seq, out_ts_ms);
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        return airi_live2d_get_emotion(backend, handle, out_tag, out_kind,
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
    if (backend->kind == AIRI_RENDER_KIND_MMD) {
        return airi_mmd_get_ambient_phase(backend, handle, out_phase);
    }
    if (backend->kind == AIRI_RENDER_KIND_LIVE2D) {
        return airi_live2d_get_ambient_phase(backend, handle, out_phase);
    }
    auto it = backend->models.find(handle.id);
    if (it == backend->models.end()) { backend->lastError = "airi_render_get_ambient_phase: unknown handle"; return 2; }
    if (out_phase) *out_phase = it->second.ambientPhase;
    return 0;
}