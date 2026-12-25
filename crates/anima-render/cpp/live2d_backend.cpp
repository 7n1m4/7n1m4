// SPDX-License-Identifier: MIT
// Live2D side of the frozen render/texture contract: the real Cubism Core
// backend.
//
// The mutable model state lives in the Core (moc/model buffers owned here)
// plus the Rust-side bundle (`src/live2d_native/mod.rs`, linked into the
// same archive): the bundle owns the model3/moc/expression/motion documents,
// evaluates parameters (physics, lip-sync, emotion, ambient) and rasterizes
// the Core's drawable geometry into one RGBA8 output page. This file owns
// only the frozen-contract plumbing around that pair:
//
//   * resolve the Core (compile-time linked, or dlopen'ed from an explicitly
//     user-placed libLive2DCubismCore.so — see live2d_cubism_abi.h);
//   * revive the .moc3 and instantiate the model in 64/16-byte aligned
//     buffers (C++17 aligned allocation), read the canvas info;
//   * per frame: push evaluated parameters into the Core, update it, extract
//     the drawables, hand them to the Rust rasterizer, and serialize the
//     frozen vertex/index/draw frame;
//   * mint/release the single output texture through the platform closures.
//
// When no Core resolves, every model-touching entry point fails loudly with
// AIRI_LIVE2D_NO_CORE and no frame is ever fabricated; dispose/shutdown stay
// idempotent no-ops. Per-model state is kept in a static registry keyed by
// backend pointer + handle id (render_contract_internal.h's ModelEntry has
// no live2d slot, and this backend owns no field there), cleaned up in
// dispose and shutdown.

#include "live2d_backend.h"

#include "live2d_cubism_abi.h"
#include "render_contract.h"
#include "render_contract_internal.h"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <map>
#include <memory>
#include <new>
#include <string>
#include <utility>
#include <vector>

namespace {

using airi_live2d_cubism::CubismCoreApi;
using airi_live2d_cubism::Model;
using airi_live2d_cubism::Vector2;

float clamp01(float v) { return v < 0.0f ? 0.0f : (v > 1.0f ? 1.0f : v); }

int32_t live2dFail(airi_render_backend *backend, const char *message) {
    if (backend) backend->lastError = message ? message : "live2d backend failure";
    return 1;
}

// Copy a Rust error buffer into the backend's last-error slot.
void setBundleError(airi_render_backend *backend, const char *context,
                    const char *err) {
    if (!backend) return;
    backend->lastError = context;
    if (err != nullptr && err[0] != '\0') {
        backend->lastError += ": ";
        backend->lastError += err;
    }
}

/// One loaded Live2D model: Core buffers, the Rust bundle, the minted
/// output texture and the sink read-back state.
struct Live2dModel {
    AnimaLive2dBundle *bundle = nullptr;
    void *moc_buffer = nullptr;   // 64-byte aligned placement storage
    Model *model = nullptr;      // placement storage in model_buffer
    void *model_buffer = nullptr; // 16-byte aligned; model points inside
    uint32_t texture_id = AIRI_RENDER_NO_TEXTURE;
    uint32_t page_width = 0;
    uint32_t page_height = 0;
    float canvas_width = 0.0f;
    float canvas_height = 0.0f;
    float origin_x = 0.0f;
    float origin_y = 0.0f;
    float pixels_per_unit = 1.0f;
    // Sink read-back (mirrors the frozen getters).
    float lip_sync = 0.0f;
    float ambient_phase = 0.0f;
    std::string emotion_tag;
    std::string emotion_kind;
    float emotion_intensity = 0.0f;
    uint64_t emotion_seq = 0;
    int64_t emotion_ts_ms = 0;

    ~Live2dModel() {
        if (bundle != nullptr) anima_live2d_bundle_destroy(bundle);
        ::operator delete(moc_buffer,
                          std::align_val_t{airi_live2d_cubism::kAlignofMoc});
        ::operator delete(model_buffer,
                          std::align_val_t{airi_live2d_cubism::kAlignofModel});
    }
};

// Per-backend registry: backend -> handle id -> model. `render_contract`'s
// own table is Spine-only, so Live2D state never enters it.
using Live2dRegistry =
    std::map<airi_render_backend *, std::map<uint64_t, std::unique_ptr<Live2dModel>>>;
Live2dRegistry &registry() {
    static Live2dRegistry instance;
    return instance;
}

Live2dModel *findLive2d(airi_render_backend *backend, uint64_t id) {
    if (backend == nullptr) return nullptr;
    auto backend_it = registry().find(backend);
    if (backend_it == registry().end()) return nullptr;
    auto model_it = backend_it->second.find(id);
    if (model_it == backend_it->second.end()) return nullptr;
    return model_it->second.get();
}

CubismCoreApi &core() { return airi_live2d_cubism::cubismCore(); }

// Counted drawables: visible drawables with vertices, in Core order.
struct DrawableRef {
    int32_t drawable_index;
    int32_t texture_index;
    int32_t render_order;
    float opacity;
    uint8_t constant_flags;
    uint8_t dynamic_flags;
    int32_t mask_count;
    int32_t vertex_count;
    int32_t index_count;
    uint32_t vertex_offset;
    uint32_t index_offset;
};

// True when `model` yields a complete drawable snapshot from the Core.
bool drawableSnapshot(CubismCoreApi &api, Model *model,
                      std::vector<DrawableRef> &out) {
    out.clear();
    const int count = api.csmGetDrawableCount(model);
    if (count <= 0) {
        return count == 0;
    }
    const uint8_t *constant_flags = api.csmGetDrawableConstantFlags(model);
    const uint8_t *dynamic_flags = api.csmGetDrawableDynamicFlags(model);
    const int *texture_indices = api.csmGetDrawableTextureIndices(model);
    const int *render_orders = api.csmGetDrawableRenderOrders(model);
    const float *opacities = api.csmGetDrawableOpacities(model);
    const int *mask_counts = api.csmGetDrawableMaskCounts(model);
    const int *vertex_counts = api.csmGetDrawableVertexCounts(model);
    const int *index_counts = api.csmGetDrawableIndexCounts(model);
    if (constant_flags == nullptr || dynamic_flags == nullptr ||
        texture_indices == nullptr || render_orders == nullptr ||
        opacities == nullptr || mask_counts == nullptr ||
        vertex_counts == nullptr || index_counts == nullptr) {
        return false;
    }
    uint32_t vertex_offset = 0;
    uint32_t index_offset = 0;
    for (int i = 0; i < count; ++i) {
        if ((dynamic_flags[i] & airi_live2d_cubism::kIsVisible) == 0) continue;
        const int32_t vertex_count = vertex_counts[i];
        const int32_t index_count = index_counts[i];
        if (vertex_count <= 0 || index_count <= 0) continue;
        DrawableRef ref{};
        ref.drawable_index = i;
        ref.texture_index = texture_indices[i];
        ref.render_order = render_orders[i];
        ref.opacity = opacities[i];
        ref.constant_flags = constant_flags[i];
        ref.dynamic_flags = dynamic_flags[i];
        ref.mask_count = mask_counts[i] < 0 ? 0 : mask_counts[i];
        ref.vertex_count = vertex_count;
        ref.index_count = index_count;
        ref.vertex_offset = vertex_offset;
        ref.index_offset = index_offset;
        out.push_back(ref);
        vertex_offset += static_cast<uint32_t>(vertex_count);
        index_offset += static_cast<uint32_t>(index_count);
    }
    return true;
}

// Pull the parameter table (id/min/max/default/current) out of the Core.
std::vector<AnimaLive2dParam> readParams(CubismCoreApi &api, Model *model) {
    std::vector<AnimaLive2dParam> params;
    const int count = api.csmGetParameterCount(model);
    if (count <= 0) return params;
    const char **ids = api.csmGetParameterIds(model);
    const float *mins = api.csmGetParameterMinimumValues(model);
    const float *maxs = api.csmGetParameterMaximumValues(model);
    const float *defaults = api.csmGetParameterDefaultValues(model);
    float *values = api.csmGetParameterValues(model);
    if (ids == nullptr || mins == nullptr || maxs == nullptr ||
        defaults == nullptr || values == nullptr) {
        return params;
    }
    params.reserve(static_cast<size_t>(count));
    for (int i = 0; i < count; ++i) {
        AnimaLive2dParam param{};
        param.id = ids[i];
        param.min_value = mins[i];
        param.max_value = maxs[i];
        param.default_value = defaults[i];
        param.value = values[i];
        params.push_back(param);
    }
    return params;
}

// Write evaluated parameter values back into the Core buffer.
void writeParams(CubismCoreApi &api, Model *model,
                 const std::vector<AnimaLive2dParam> &params) {
    float *values = api.csmGetParameterValues(model);
    if (values == nullptr) return;
    const size_t count = std::min(params.size(),
                                   static_cast<size_t>(api.csmGetParameterCount(model)));
    for (size_t i = 0; i < count; ++i) {
        values[i] = params[i].value;
    }
}

// One tick: evaluate parameters in the Rust bundle, push them into the Core,
// update the deformer and rasterize. Shared by load (delta 0) and render.
int32_t tickLive2d(airi_render_backend *backend, Live2dModel &model,
                   float delta_seconds) {
    CubismCoreApi &api = core();
    if (!api.loaded() || model.model == nullptr || model.bundle == nullptr) {
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }
    std::vector<AnimaLive2dParam> params = readParams(api, model.model);
    anima_live2d_bundle_eval_params(model.bundle, delta_seconds, params.data(),
                                    params.size());
    writeParams(api, model.model, params);
    api.csmResetDrawableDynamicFlags(model.model);
    api.csmUpdateModel(model.model);

    std::vector<DrawableRef> refs;
    if (!drawableSnapshot(api, model.model, refs)) {
        return live2dFail(backend, "airi_live2d: drawable snapshot failed");
    }
    const int **masks = api.csmGetDrawableMasks(model.model);
    const Vector2 **positions = api.csmGetDrawableVertexPositions(model.model);
    const Vector2 **uvs = api.csmGetDrawableVertexUvs(model.model);
    const uint16_t **indices = api.csmGetDrawableVertexIndices(model.model);
    std::vector<AnimaLive2dDrawable> drawables;
    drawables.reserve(refs.size());
    for (const DrawableRef &ref : refs) {
        const int32_t i = ref.drawable_index;
        AnimaLive2dDrawable drawable{};
        drawable.texture_index = ref.texture_index;
        drawable.render_order = ref.render_order;
        drawable.opacity = ref.opacity;
        drawable.constant_flags = ref.constant_flags;
        drawable.dynamic_flags = ref.dynamic_flags;
        drawable.mask_count = ref.mask_count;
        drawable.masks = (masks != nullptr && ref.mask_count > 0) ? masks[i] : nullptr;
        drawable.vertex_count = ref.vertex_count;
        drawable.vertex_positions =
            positions != nullptr
                ? reinterpret_cast<const float *>(positions[i])
                : nullptr;
        drawable.vertex_uvs =
            uvs != nullptr ? reinterpret_cast<const float *>(uvs[i]) : nullptr;
        drawable.index_count = ref.index_count;
        drawable.indices = indices != nullptr ? indices[i] : nullptr;
        if (drawable.vertex_positions == nullptr ||
            drawable.vertex_uvs == nullptr || drawable.indices == nullptr) {
            return live2dFail(backend, "airi_live2d: missing drawable geometry");
        }
        drawables.push_back(drawable);
    }
    char err[512]{};
    if (anima_live2d_bundle_rasterize(model.bundle, model.canvas_width,
                                      model.canvas_height, model.origin_x,
                                      model.origin_y, model.pixels_per_unit,
                                      drawables.data(), drawables.size()) != 0) {
        setBundleError(backend, "airi_live2d: rasterize failed", err);
        return 1;
    }
    return 0;
}

// Serialize the current frame into the frozen contract buffers. Returns the
// same codes as render_contract.cpp's Spine path (3 = undersized caller
// buffer) so the platform sees one convention.
int32_t serializeFrame(airi_render_backend *backend, Live2dModel &model,
                       airi_render_vertex *out_vertices, size_t vertex_cap,
                       uint32_t *out_indices, size_t index_cap,
                       airi_render_draw *out_draws, size_t draw_cap) {
    CubismCoreApi &api = core();
    std::vector<DrawableRef> refs;
    if (!drawableSnapshot(api, model.model, refs)) {
        return live2dFail(backend, "airi_live2d: drawable snapshot failed");
    }
    size_t total_vertices = 0;
    size_t total_indices = 0;
    for (const DrawableRef &ref : refs) {
        total_vertices += static_cast<size_t>(ref.vertex_count);
        total_indices += static_cast<size_t>(ref.index_count);
    }
    if (total_vertices > vertex_cap || total_indices > index_cap ||
        refs.size() > draw_cap) {
        return 3;
    }
    const Vector2 **positions = api.csmGetDrawableVertexPositions(model.model);
    const Vector2 **uvs = api.csmGetDrawableVertexUvs(model.model);
    const uint16_t **indices = api.csmGetDrawableVertexIndices(model.model);
    if (positions == nullptr || uvs == nullptr || indices == nullptr) {
        return live2dFail(backend, "airi_live2d: missing drawable geometry");
    }
    size_t draw_index = 0;
    for (const DrawableRef &ref : refs) {
        const int32_t i = ref.drawable_index;
        for (int32_t v = 0; v < ref.vertex_count; ++v) {
            airi_render_vertex vertex{};
            vertex.x = positions[i][v].X;
            vertex.y = positions[i][v].Y;
            vertex.z = 0.0f;
            vertex.u = uvs[i][v].X;
            vertex.v = uvs[i][v].Y;
            out_vertices[ref.vertex_offset + static_cast<uint32_t>(v)] = vertex;
        }
        const uint16_t *drawable_indices = indices[i];
        if (drawable_indices == nullptr) {
            return live2dFail(backend, "airi_live2d: missing drawable indices");
        }
        for (int32_t k = 0; k < ref.index_count; ++k) {
            out_indices[ref.index_offset + static_cast<uint32_t>(k)] =
                ref.vertex_offset + drawable_indices[k];
        }
        airi_render_draw draw{};
        draw.page = 0;
        if ((ref.constant_flags & airi_live2d_cubism::kBlendAdditive) != 0) {
            draw.blend = AIRI_RENDER_BLEND_ADDITIVE;
        } else if ((ref.constant_flags &
                    airi_live2d_cubism::kBlendMultiplicative) != 0) {
            draw.blend = AIRI_RENDER_BLEND_MULTIPLY;
        } else {
            draw.blend = AIRI_RENDER_BLEND_NORMAL;
        }
        draw.alpha = clamp01(ref.opacity);
        draw.vertex_offset = ref.vertex_offset;
        draw.vertex_count = static_cast<uint32_t>(ref.vertex_count);
        draw.index_offset = ref.index_offset;
        draw.index_count = static_cast<uint32_t>(ref.index_count);
        out_draws[draw_index++] = draw;
    }
    return 0;
}

void zeroCounts(size_t *out_vertices, size_t *out_indices, size_t *out_draws) {
    if (out_vertices) *out_vertices = 0;
    if (out_indices) *out_indices = 0;
    if (out_draws) *out_draws = 0;
}

} // namespace

extern "C" int32_t airi_live2d_load_with_options(airi_render_backend *backend,
                                                 const char *asset_path,
                                                 const char *options_json,
                                                 airi_render_handle *out_handle) {
    if (!backend || !asset_path || !out_handle) {
        return live2dFail(backend, "airi_live2d_load: null argument");
    }
    if (backend->kind != AIRI_RENDER_KIND_LIVE2D) {
        return live2dFail(backend, "airi_live2d_load: backend is not a Live2D backend");
    }
    backend->lastError.clear();
    CubismCoreApi &api = core();
    if (!api.resolve()) {
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }

    auto model = std::make_unique<Live2dModel>();
    char err[512]{};
    if (anima_live2d_bundle_load(asset_path, options_json, &model->bundle, err,
                                 sizeof(err)) != 0 ||
        model->bundle == nullptr) {
        setBundleError(backend, "airi_live2d_load: bundle load failed", err);
        return 1;
    }

    const uint8_t *moc_ptr = nullptr;
    size_t moc_len = 0;
    if (anima_live2d_bundle_moc(model->bundle, &moc_ptr, &moc_len) != 0 ||
        moc_ptr == nullptr || moc_len == 0) {
        backend->lastError = "airi_live2d_load: bundle returned no moc";
        return 1;
    }
    void *moc_storage = ::operator new(
        moc_len, std::align_val_t{airi_live2d_cubism::kAlignofMoc}, std::nothrow);
    if (moc_storage == nullptr) {
        backend->lastError = "airi_live2d_load: moc allocation failed";
        return 1;
    }
    model->moc_buffer = moc_storage;
    std::memcpy(moc_storage, moc_ptr, moc_len);
    airi_live2d_cubism::Moc *moc =
        api.csmReviveMocInPlace(moc_storage, static_cast<unsigned int>(moc_len));
    if (moc == nullptr) {
        backend->lastError = "airi_live2d_load: moc revive failed";
        return 1;
    }
    const unsigned int model_size = api.csmGetSizeofModel(moc);
    if (model_size == 0) {
        backend->lastError = "airi_live2d_load: model size query failed";
        return 1;
    }
    void *model_storage = ::operator new(
        model_size, std::align_val_t{airi_live2d_cubism::kAlignofModel}, std::nothrow);
    if (model_storage == nullptr) {
        backend->lastError = "airi_live2d_load: model allocation failed";
        return 1;
    }
    model->model_buffer = model_storage;
    model->model =
        api.csmInitializeModelInPlace(moc, model_storage, model_size);
    if (model->model == nullptr) {
        backend->lastError = "airi_live2d_load: model initialize failed";
        return 1;
    }
    Vector2 size{};
    Vector2 origin{};
    float pixels_per_unit = 1.0f;
    api.csmReadCanvasInfo(model->model, &size, &origin, &pixels_per_unit);
    model->canvas_width = size.X;
    model->canvas_height = size.Y;
    model->origin_x = origin.X;
    model->origin_y = origin.Y;
    model->pixels_per_unit = pixels_per_unit != 0.0f ? pixels_per_unit : 1.0f;

    if (tickLive2d(backend, *model, 0.0f) != 0) {
        return 1;
    }

    uint32_t page_width = 0;
    uint32_t page_height = 0;
    const uint8_t *pixels = nullptr;
    size_t pixels_len = 0;
    if (anima_live2d_bundle_output_page(model->bundle, &page_width, &page_height,
                                        &pixels, &pixels_len) != 0 ||
        page_width == 0 || page_height == 0) {
        backend->lastError = "airi_live2d_load: output page query failed";
        return 1;
    }
    model->page_width = page_width;
    model->page_height = page_height;
    model->texture_id = backend->register_texture
        ? backend->register_texture(backend->ctx, page_width, page_height)
        : 0;

    const uint64_t id = backend->nextId++;
    registry()[backend][id] = std::move(model);
    out_handle->id = id;
    out_handle->texture_id = findLive2d(backend, id)->texture_id;
    return 0;
}

extern "C" int32_t airi_live2d_load(airi_render_backend *backend,
                                    const char *asset_path,
                                    airi_render_handle *out_handle) {
    return airi_live2d_load_with_options(backend, asset_path, nullptr, out_handle);
}

extern "C" int32_t airi_live2d_set_options(airi_render_backend *backend,
                                           airi_render_handle handle,
                                           const char *options_json) {
    Live2dModel *model = findLive2d(backend, handle.id);
    if (model == nullptr || model->bundle == nullptr) {
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }
    return anima_live2d_bundle_set_options(model->bundle, options_json) == 0
               ? 0
               : live2dFail(backend, "airi_live2d_set_options: options rejected");
}

extern "C" int32_t airi_live2d_is_available(airi_render_backend *backend) {
    (void) backend;
    return core().resolve() ? 1 : 0;
}

extern "C" int32_t airi_live2d_pages(airi_render_backend *backend,
                                     airi_render_handle handle,
                                     airi_render_page *out_pages,
                                     size_t page_cap,
                                     size_t *out_count) {
    Live2dModel *model = findLive2d(backend, handle.id);
    if (model == nullptr || model->bundle == nullptr) {
        if (out_count) *out_count = 0;
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }
    if (out_count) *out_count = 1;
    if (out_pages == nullptr || page_cap < 1) {
        return 0;
    }
    uint32_t width = 0;
    uint32_t height = 0;
    const uint8_t *pixels = nullptr;
    size_t pixels_len = 0;
    if (anima_live2d_bundle_output_page(model->bundle, &width, &height, &pixels,
                                        &pixels_len) != 0) {
        if (out_count) *out_count = 0;
        return live2dFail(backend, "airi_live2d_pages: output page query failed");
    }
    airi_render_page page{};
    page.name = "live2d-output";
    page.width = width;
    page.height = height;
    page.format = AIRI_RENDER_TEX_RGBA8;
    page.premultiplied_alpha = 0;
    page.pixels = pixels;
    page.pixels_len = pixels_len;
    out_pages[0] = page;
    return 0;
}

extern "C" void airi_live2d_frame_counts(airi_render_backend *backend,
                                         airi_render_handle handle,
                                         size_t *out_vertices,
                                         size_t *out_indices,
                                         size_t *out_draws) {
    Live2dModel *model = findLive2d(backend, handle.id);
    if (model == nullptr || model->model == nullptr) {
        if (backend) backend->lastError = AIRI_LIVE2D_NO_CORE;
        zeroCounts(out_vertices, out_indices, out_draws);
        return;
    }
    std::vector<DrawableRef> refs;
    if (!drawableSnapshot(core(), model->model, refs)) {
        if (backend) backend->lastError = "airi_live2d_frame_counts: snapshot failed";
        zeroCounts(out_vertices, out_indices, out_draws);
        return;
    }
    size_t vertices = 0;
    size_t indices = 0;
    for (const DrawableRef &ref : refs) {
        vertices += static_cast<size_t>(ref.vertex_count);
        indices += static_cast<size_t>(ref.index_count);
    }
    if (out_vertices) *out_vertices = vertices;
    if (out_indices) *out_indices = indices;
    if (out_draws) *out_draws = refs.size();
}

int32_t airi_live2d_output(airi_render_backend *backend, airi_render_handle handle,
                           float delta_seconds, airi_render_page *out_page) {
    Live2dModel *model = findLive2d(backend, handle.id);
    if (model == nullptr || model->bundle == nullptr) {
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }
    if (tickLive2d(backend, *model, delta_seconds) != 0) return 1;
    return airi_live2d_pages(backend, handle, out_page, 1, nullptr);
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
    Live2dModel *model = findLive2d(backend, handle.id);
    if (model == nullptr || model->bundle == nullptr) {
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }
    if (tickLive2d(backend, *model, delta_seconds) != 0) {
        return 1;
    }
    return serializeFrame(backend, *model, out_vertices, vertex_cap, out_indices,
                            index_cap, out_draws, draw_cap);
}

extern "C" int32_t airi_live2d_set_lip_sync(airi_render_backend *backend,
                                            airi_render_handle handle,
                                            float weight) {
    Live2dModel *model = findLive2d(backend, handle.id);
    if (model == nullptr || model->bundle == nullptr) {
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }
    model->lip_sync = clamp01(weight);
    anima_live2d_bundle_set_lip_sync(model->bundle, model->lip_sync);
    return 0;
}

extern "C" int32_t airi_live2d_set_emotion(airi_render_backend *backend,
                                           airi_render_handle handle,
                                           const char *tag,
                                           const char *kind,
                                           float intensity,
                                           uint64_t seq,
                                           int64_t ts_ms) {
    Live2dModel *model = findLive2d(backend, handle.id);
    if (model == nullptr || model->bundle == nullptr) {
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }
    (void) kind;
    (void) seq;
    (void) ts_ms;
    model->emotion_tag = tag ? tag : "";
    model->emotion_kind = kind ? kind : "";
    model->emotion_intensity = clamp01(intensity);
    model->emotion_seq = seq;
    model->emotion_ts_ms = ts_ms;
    anima_live2d_bundle_set_emotion(model->bundle, model->emotion_tag.c_str(),
                                    model->emotion_intensity);
    return 0;
}

extern "C" int32_t airi_live2d_set_ambient_phase(airi_render_backend *backend,
                                                 airi_render_handle handle,
                                                 float phase) {
    Live2dModel *model = findLive2d(backend, handle.id);
    if (model == nullptr || model->bundle == nullptr) {
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }
    model->ambient_phase = clamp01(phase);
    anima_live2d_bundle_set_ambient_phase(model->bundle, model->ambient_phase);
    return 0;
}

extern "C" int32_t airi_live2d_get_lip_sync(airi_render_backend *backend,
                                            airi_render_handle handle,
                                            float *out_weight) {
    Live2dModel *model = findLive2d(backend, handle.id);
    if (model == nullptr) {
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }
    if (out_weight) *out_weight = model->lip_sync;
    return 0;
}

extern "C" int32_t airi_live2d_get_emotion(airi_render_backend *backend,
                                           airi_render_handle handle,
                                           const char **out_tag,
                                           const char **out_kind,
                                           float *out_intensity,
                                           uint64_t *out_seq,
                                           int64_t *out_ts_ms) {
    Live2dModel *model = findLive2d(backend, handle.id);
    if (model == nullptr) {
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }
    if (out_tag) *out_tag = model->emotion_tag.c_str();
    if (out_kind) *out_kind = model->emotion_kind.c_str();
    if (out_intensity) *out_intensity = model->emotion_intensity;
    if (out_seq) *out_seq = model->emotion_seq;
    if (out_ts_ms) *out_ts_ms = model->emotion_ts_ms;
    return 0;
}

extern "C" int32_t airi_live2d_get_ambient_phase(airi_render_backend *backend,
                                                 airi_render_handle handle,
                                                 float *out_phase) {
    Live2dModel *model = findLive2d(backend, handle.id);
    if (model == nullptr) {
        return live2dFail(backend, AIRI_LIVE2D_NO_CORE);
    }
    if (out_phase) *out_phase = model->ambient_phase;
    return 0;
}

extern "C" int32_t airi_live2d_dispose(airi_render_backend *backend,
                                       airi_render_handle handle) {
    if (backend == nullptr) return 0;
    auto backend_it = registry().find(backend);
    if (backend_it == registry().end()) return 0;
    auto model_it = backend_it->second.find(handle.id);
    if (model_it == backend_it->second.end()) return 0;
    std::unique_ptr<Live2dModel> model = std::move(model_it->second);
    backend_it->second.erase(model_it);
    if (backend_it->second.empty()) {
        registry().erase(backend_it);
    }
    if (model != nullptr && backend->release_texture &&
        model->texture_id != AIRI_RENDER_NO_TEXTURE) {
        backend->release_texture(backend->ctx, model->texture_id);
    }
    return 0;
}

extern "C" void airi_live2d_shutdown(airi_render_backend *backend) {
    if (backend == nullptr) return;
    auto backend_it = registry().find(backend);
    if (backend_it == registry().end()) return;
    std::map<uint64_t, std::unique_ptr<Live2dModel>> models =
        std::move(backend_it->second);
    registry().erase(backend_it);
    for (auto &entry : models) {
        if (backend->release_texture && entry.second != nullptr &&
            entry.second->texture_id != AIRI_RENDER_NO_TEXTURE) {
            backend->release_texture(backend->ctx, entry.second->texture_id);
        }
    }
}
