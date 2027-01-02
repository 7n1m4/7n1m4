// SPDX-License-Identifier: MIT
//
// Pure-C++ controller implementation. See plugin_controller.h for the seam
// contract. No GTK/GLib/Flutter includes here by construction.

#include "plugin_controller.h"

#include <algorithm>
#include <cmath>
#include <cstdlib>

namespace anima {
namespace {

constexpr char kChannelPrefix[] = "org.moeru.airi/anima/model/";
constexpr int64_t kDefaultIntervalUs = 33333; // 1e6 / 30 Hz.

} // namespace

bool ParseKind(const std::string &name, ModelKind *out) {
  // The retired "spine", "mmd" and "live2d" suffixes (wire indices 1-3) are
  // reserved and never registered, so they fail here instead of misrouting.
  if (name != "vrm")
    return false;
  if (out != nullptr)
    *out = ModelKind::kVrm;
  return true;
}

std::string KindName(ModelKind kind) {
  switch (kind) {
  case ModelKind::kVrm:
    return "vrm";
  }
  return "vrm"; // Unreachable; keeps -Wreturn-type quiet.
}

std::string ChannelNameForKind(ModelKind kind) {
  return std::string(kChannelPrefix) + KindName(kind);
}

bool KindFromChannel(const std::string &channel, ModelKind *out) {
  const std::string prefix(kChannelPrefix);
  if (channel.size() <= prefix.size() ||
      channel.compare(0, prefix.size(), prefix) != 0) {
    return false;
  }
  return ParseKind(channel.substr(prefix.size()), out);
}

uint32_t ClampMaxFps(int64_t value) {
  if (value < 0)
    return 0;
  if (value > static_cast<int64_t>(kMaxFpsCeiling))
    return kMaxFpsCeiling;
  return static_cast<uint32_t>(value);
}

uint32_t ClampMaxFps(double value) {
  if (std::isnan(value) || value <= 0.0)
    return 0;
  if (std::isinf(value) || value >= static_cast<double>(kMaxFpsCeiling)) {
    return kMaxFpsCeiling;
  }
  return static_cast<uint32_t>(value);
}

int64_t FrameIntervalUs(uint32_t maxFps) {
  if (maxFps == 0)
    return kDefaultIntervalUs;
  return static_cast<int64_t>(1000000.0 / static_cast<double>(maxFps));
}

bool IsFrameDue(int64_t nowUs, int64_t lastUs, uint32_t maxFps) {
  if (lastUs == 0)
    return true;
  return (nowUs - lastUs) >= FrameIntervalUs(maxFps);
}

float ClampDt(float dtSeconds) {
  if (dtSeconds < 0.001f)
    return 0.001f;
  if (dtSeconds > 0.1f)
    return 0.1f;
  return dtSeconds;
}

float ComputeDt(int64_t nowUs, int64_t lastUs) {
  if (lastUs == 0)
    return 1.0f / 30.0f;
  const double dt = static_cast<double>(nowUs - lastUs) / 1000000.0;
  return ClampDt(static_cast<float>(dt));
}

bool ParseHandleString(const std::string &text, uint64_t *out) {
  if (text.empty())
    return false;
  const char *cstr = text.c_str();
  char *end = nullptr;
  unsigned long long id = std::strtoull(cstr, &end, 10);
  if (end == cstr || id == 0)
    return false;
  if (out != nullptr)
    *out = static_cast<uint64_t>(id);
  return true;
}

std::string ControllerResult::HandleString() const {
  return std::to_string(handleId);
}

ControllerResult ControllerResult::Success() {
  ControllerResult r;
  r.ok = true;
  return r;
}

ControllerResult ControllerResult::Error(const std::string &code,
                                         const std::string &message) {
  ControllerResult r;
  r.ok = false;
  r.errorCode = code;
  r.errorMessage = message;
  return r;
}

int64_t PluginController::SteadyClockUs() {
  using namespace std::chrono;
  return duration_cast<microseconds>(steady_clock::now().time_since_epoch())
      .count();
}

PluginController::PluginController(IRenderBackend *backend, Clock clock)
    : backend_(backend), clock_(std::move(clock)) {
  if (!clock_) {
    clock_ = &PluginController::SteadyClockUs;
  }
}

bool PluginController::IsAvailable() { return backend_->IsAvailable(); }

ControllerResult PluginController::Load(const std::string &path,
                                        const std::string &optionsJson,
                                        bool hasMaxFps, int64_t maxFps) {
  if (path.empty()) {
    return ControllerResult::Error("invalid-argument", "load requires a path");
  }
  const uint32_t clamped =
      hasMaxFps ? ClampMaxFps(maxFps) : ClampMaxFps(static_cast<int64_t>(0));
  uint64_t id = 0;
  uint32_t textureId = 0;
  std::vector<uint32_t> pages;
  std::string error;
  if (!backend_->Load(path, optionsJson, &id, &textureId, &pages, &error)) {
    return ControllerResult::Error(
        "load-failed", error.empty() ? "airi_render_load failed" : error);
  }
  ModelRecord record;
  record.id = id;
  record.textureId = textureId;
  record.pageTextures = pages;
  record.maxFps = clamped;
  record.lastRenderUs = clock_();
  models_[id] = record;
  ControllerResult r = ControllerResult::Success();
  r.handleId = id;
  r.textureId = textureId;
  return r;
}

const ModelRecord *
PluginController::FindRecord(const std::string &handle, uint64_t *outId,
                             ControllerResult *outError) const {
  uint64_t id = 0;
  if (!ParseHandleString(handle, &id)) {
    if (outError != nullptr) {
      *outError = ControllerResult::Error("invalid-handle",
                                          "missing or malformed model handle");
    }
    return nullptr;
  }
  auto it = models_.find(id);
  if (it == models_.end()) {
    if (outError != nullptr) {
      *outError =
          ControllerResult::Error("invalid-handle", "unknown model handle");
    }
    return nullptr;
  }
  if (outId != nullptr)
    *outId = id;
  return &it->second;
}

ModelRecord *PluginController::FindRecordMutable(const std::string &handle,
                                                 uint64_t *outId,
                                                 ControllerResult *outError) {
  const ModelRecord *found = FindRecord(handle, outId, outError);
  if (found == nullptr)
    return nullptr;
  auto it = models_.find(*outId);
  return it == models_.end() ? nullptr : &it->second;
}

ControllerResult PluginController::SetOptions(const std::string &handle,
                                              const std::string &optionsJson,
                                              bool hasMaxFps, int64_t maxFps) {
  uint64_t id = 0;
  ControllerResult error = ControllerResult::Success();
  ModelRecord *model = FindRecordMutable(handle, &id, &error);
  if (model == nullptr)
    return error;
  // The fps cap applies even when the native options update fails, matching
  // the historical handler ordering.
  if (hasMaxFps)
    model->maxFps = ClampMaxFps(maxFps);
  const uint32_t textureId = model->textureId;
  std::string backendError;
  if (!backend_->SetOptions(id, textureId, optionsJson, &backendError)) {
    return ControllerResult::Error("setOptions-failed", backendError);
  }
  return ControllerResult::Success();
}

ControllerResult PluginController::SetLipSync(const std::string &handle,
                                              double weight) {
  uint64_t id = 0;
  ControllerResult error = ControllerResult::Success();
  const ModelRecord *model = FindRecord(handle, &id, &error);
  if (model == nullptr)
    return error;
  std::string backendError;
  if (!backend_->SetLipSync(id, model->textureId, static_cast<float>(weight),
                            &backendError)) {
    return ControllerResult::Error("setLipSync-failed", backendError);
  }
  return ControllerResult::Success();
}

ControllerResult PluginController::SetVisemes(const std::string &handle,
                                              double aa, double ih, double ou,
                                              double ee, double oh) {
  uint64_t id = 0;
  ControllerResult error = ControllerResult::Success();
  const ModelRecord *model = FindRecord(handle, &id, &error);
  if (model == nullptr)
    return error;
  const auto clamp = [](double value) -> float {
    if (!std::isfinite(value) || value < 0.0)
      return 0.0f;
    return value > 1.0 ? 1.0f : static_cast<float>(value);
  };
  std::string backendError;
  if (!backend_->SetVisemes(id, model->textureId, clamp(aa), clamp(ih),
                            clamp(ou), clamp(ee), clamp(oh), &backendError)) {
    return ControllerResult::Error("setVisemes-failed", backendError);
  }
  return ControllerResult::Success();
}

ControllerResult PluginController::SetEmotion(const std::string &handle,
                                              const std::string &tag,
                                              const std::string &kind,
                                              double intensity, uint64_t seq,
                                              int64_t tsMs) {
  uint64_t id = 0;
  ControllerResult error = ControllerResult::Success();
  const ModelRecord *model = FindRecord(handle, &id, &error);
  if (model == nullptr)
    return error;
  std::string backendError;
  if (!backend_->SetEmotion(id, model->textureId, tag, kind,
                            static_cast<float>(intensity), seq, tsMs,
                            &backendError)) {
    return ControllerResult::Error("setEmotion-failed", backendError);
  }
  return ControllerResult::Success();
}

ControllerResult PluginController::SetAmbientPhase(const std::string &handle,
                                                   double phase) {
  uint64_t id = 0;
  ControllerResult error = ControllerResult::Success();
  const ModelRecord *model = FindRecord(handle, &id, &error);
  if (model == nullptr)
    return error;
  std::string backendError;
  if (!backend_->SetAmbientPhase(id, model->textureId,
                                 static_cast<float>(phase), &backendError)) {
    return ControllerResult::Error("setAmbientPhase-failed", backendError);
  }
  return ControllerResult::Success();
}

ControllerResult PluginController::Dispose(const std::string &handle) {
  uint64_t id = 0;
  ControllerResult error = ControllerResult::Success();
  const ModelRecord *model = FindRecord(handle, &id, &error);
  if (model == nullptr)
    return error;
  const uint32_t textureId = model->textureId;
  // Erase first so a re-entrant release callback cannot observe a stale entry;
  // a second dispose then reports `invalid-handle` instead of double-freeing.
  models_.erase(id);
  backend_->Dispose(id, textureId);
  return ControllerResult::Success();
}

ControllerResult PluginController::Dispatch(const std::string &method,
                                            const CallArgs &args) {
  if (method == "isAvailable") {
    ControllerResult r = ControllerResult::Success();
    r.boolValue = IsAvailable();
    return r;
  }
  if (method == "load") {
    return Load(args.path, args.optionsJson, args.hasMaxFps, args.maxFps);
  }
  if (method == "dispose") {
    return Dispose(args.handle);
  }
  if (method == "setOptions") {
    return SetOptions(args.handle, args.optionsJson, args.hasMaxFps,
                      args.maxFps);
  }
  if (method == "setLipSync") {
    return SetLipSync(args.handle, args.weight);
  }
  if (method == "setVisemes") {
    return SetVisemes(args.handle, args.aa, args.ih, args.ou, args.ee, args.oh);
  }
  if (method == "setEmotion") {
    return SetEmotion(args.handle, args.tag, args.emotionKind, args.intensity,
                      args.seq, args.tsMs);
  }
  if (method == "setAmbientPhase") {
    return SetAmbientPhase(args.handle, args.phase);
  }
  if (method == "loadMotion" || method == "playMotion" ||
      method == "stopMotion") {
    uint64_t id = 0;
    ControllerResult error = ControllerResult::Success();
    const ModelRecord *model = FindRecord(args.handle, &id, &error);
    if (model == nullptr)
      return error;
    std::string backendError;
    bool ok;
    if (method == "loadMotion") {
      if (args.name.empty() || args.assetPath.empty()) {
        return ControllerResult::Error("invalid-argument",
                                       "name and assetPath are required");
      }
      ok = backend_->LoadMotion(id, model->textureId, args.name, args.assetPath,
                                &backendError);
    } else if (method == "playMotion") {
      if (args.loopMode < -1 || args.loopMode > 1) {
        return ControllerResult::Error("invalid-argument",
                                       "loopMode must be -1, 0, or 1");
      }
      const float fade = std::isfinite(args.crossfadeSeconds)
                             ? static_cast<float>(std::clamp(
                                   args.crossfadeSeconds, -1.0, 60.0))
                             : -1.0f;
      const float speed =
          std::isfinite(args.timeScale)
              ? static_cast<float>(std::clamp(args.timeScale, 0.0, 100.0))
              : 1.0f;
      ok = backend_->PlayMotion(id, model->textureId, args.name,
                                static_cast<int32_t>(args.loopMode), fade,
                                speed, &backendError);
    } else {
      const float fade =
          std::isfinite(args.fadeSeconds)
              ? static_cast<float>(std::clamp(args.fadeSeconds, 0.0, 60.0))
              : 0.3f;
      ok = backend_->StopMotion(id, model->textureId, fade, &backendError);
    }
    return ok ? ControllerResult::Success()
              : ControllerResult::Error(method + "-failed", backendError);
  }
  // Unknown methods still require a live handle first, matching the
  // historical handler fall-through order.
  uint64_t id = 0;
  ControllerResult error = ControllerResult::Success();
  if (FindRecord(args.handle, &id, &error) == nullptr)
    return error;
  return ControllerResult::Error("not-implemented", "unknown method");
}

const ModelRecord *PluginController::Find(uint64_t id) const {
  auto it = models_.find(id);
  return it == models_.end() ? nullptr : &it->second;
}

const std::map<uint64_t, ModelRecord> &PluginController::Models() const {
  return models_;
}

size_t PluginController::ModelCount() const { return models_.size(); }

bool PluginController::NoteRenderedIfDue(uint64_t id, int64_t nowUs,
                                         float *outDt) {
  auto it = models_.find(id);
  if (it == models_.end())
    return false;
  ModelRecord &model = it->second;
  if (!IsFrameDue(nowUs, model.lastRenderUs, model.maxFps))
    return false;
  if (outDt != nullptr)
    *outDt = ComputeDt(nowUs, model.lastRenderUs);
  model.lastRenderUs = nowUs;
  return true;
}

void PluginController::Shutdown() {
  for (const auto &entry : models_) {
    backend_->Dispose(entry.first, entry.second.textureId);
  }
  models_.clear();
}

} // namespace anima
