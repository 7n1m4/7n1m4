// SPDX-License-Identifier: MIT
// Private model table shared by the frozen contract and the VRM backend.
//
// `render_contract.h` is frozen: `airi_render_backend` stays opaque to callers.
// This header is the contract's own implementation detail, included only by
// `render_contract.cpp` and `vrm_backend.cpp`, so the VRM dispatch can reach the
// per-model slot without widening the public ABI.

#pragma once

#include "render_contract.h"

#include <cstddef>
#include <cstdint>
#include <string>
#include <unordered_map>
#include <vector>

/// One loaded model's slot. The `vrm` pointer is the per-model bookkeeping the
/// VRM backend owns; the sink fields are shared because the frozen getters
/// read them back.
struct ModelEntry {
    void *vrm = nullptr;
    /// Platform texture ids: one per page, in page order.
    std::vector<uint32_t> texture_ids;
    std::string motion_name;
    bool motion_loop = false;
    float motion_crossfade = 0.5f;
    float motion_time_scale = 1.0f;
    float motion_elapsed = 0.0f;
    float motion_duration = 0.0f;
    float lipSync = 0.0f;
    float visemes[5] = {};
    float ambientPhase = 0.0f;
    std::string emotionTag;
    std::string emotionKind;
    float emotionIntensity = 0.0f;
    uint64_t emotionSeq = 0;
    int64_t emotionTsMs = 0;
};

struct airi_render_backend {
    int32_t kind = AIRI_RENDER_KIND_VRM;
    uint32_t (*register_texture)(void *, uint32_t, uint32_t) = nullptr;
    void (*release_texture)(void *, uint32_t) = nullptr;
    void *ctx = nullptr;
    void *vrm = nullptr;
    std::string lastError;
    uint64_t nextId = 1;
    std::unordered_map<uint64_t, ModelEntry> models;
};