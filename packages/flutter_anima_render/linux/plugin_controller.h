// SPDX-License-Identifier: MIT
//
// Pure-C++ seam of the Flutter Linux render plugin.
//
// This header has ZERO GTK/GLib/Flutter-embedder dependencies (C++17 + STL
// only) so it compiles and unit-tests on any host with a C++ compiler. It
// owns every piece of non-platform logic that used to live inline in
// `flutter_anima_render_plugin.cc`:
//
//   * channel/kind parsing and validation (`vrm`; Live2D/Spine/MMD are
//   retired),
//   * `maxFps` pacing math (clamping, frame intervals, due-frame decisions,
//     delta-time clamping),
//   * the handle/texture registry (minting via the backend, lookup,
//     double-dispose safety, shutdown release of all live entries),
//   * method dispatch (`isAvailable`, `load`, `setOptions`, `setLipSync`,
//     `setEmotion`, `setAmbientPhase`, `dispose`, unknown method) with the
//     exact wire error codes the Flutter method channel exposes.
//
// The GTK side (`flutter_anima_render_plugin.cc`) adapts the real
// `airi_render_*` C ABI plus `FlTextureRegistrar` behind `IRenderBackend`;
// unit tests inject a deterministic in-memory fake with no GPU/GTK/GLib.

#ifndef FLUTTER_ANIMA_RENDER_PLUGIN_CONTROLLER_H_
#define FLUTTER_ANIMA_RENDER_PLUGIN_CONTROLLER_H_

#include <chrono>
#include <cstdint>
#include <functional>
#include <map>
#include <string>
#include <vector>

namespace anima {

// Model kinds, mirroring AIRI_RENDER_KIND_* in render_contract.h and the
// `org.moeru.airi/anima/model/<kind>` channel suffixes. Wire indices 1-3 are
// reserved forever (the purged Live2D/Spine/MMD backends) and are never
// reused; the Open Avatar Stage registers VRM only.
enum class ModelKind : int32_t {
  kVrm = 0,
};

// Parses a channel suffix ("vrm", case-sensitive). Returns false for anything
// else, including the retired "spine"/"mmd"/"live2d" names and empty input.
bool ParseKind(const std::string &name, ModelKind *out);

// Canonical suffix for a kind ("vrm"). Never fails.
std::string KindName(ModelKind kind);

// Full method-channel name for a kind.
std::string ChannelNameForKind(ModelKind kind);

// Splits a full channel name; false unless it is exactly
// "org.moeru.airi/anima/model/vrm".
bool KindFromChannel(const std::string &channel, ModelKind *out);

// --- Frame pacing ----------------------------------------------------------

// Default cadence (Hz) when a model has no explicit cap (`maxFps == 0`).
inline constexpr double kDefaultFps = 30.0;
// Platform tick driving the frame pump (ms); caps above 30 Hz need a pump
// faster than the default cadence.
inline constexpr int kPumpIntervalMs = 16;
// Hard ceiling for an explicit per-model fps cap.
inline constexpr uint32_t kMaxFpsCeiling = 120;

// Clamps a raw `maxFps` argument to [0, 120]. Negative input means "no cap"
// (0), matching the historical `std::clamp<int64_t>(v, 0, 120)` behaviour.
uint32_t ClampMaxFps(int64_t value);
// Double overload for float-typed arguments: NaN and negatives map to 0
// (default cadence), infinities and huge values saturate at 120.
uint32_t ClampMaxFps(double value);

// Minimum frame interval in microseconds for a cap (0 = default 30 Hz).
int64_t FrameIntervalUs(uint32_t maxFps);

// True when a frame should be produced now. `lastUs == 0` ("never rendered")
// is always due.
bool IsFrameDue(int64_t nowUs, int64_t lastUs, uint32_t maxFps);

// Clamps a raw delta to the pump's sane range [0.001s, 0.1s].
float ClampDt(float dtSeconds);
// Derives the clamped delta for a tick (`lastUs == 0` = first frame: 1/30s).
float ComputeDt(int64_t nowUs, int64_t lastUs);

// --- Handles ----------------------------------------------------------------

// Parses the Dart-side opaque handle (decimal string, nonzero). Mirrors the
// historical `strtoull` semantics exactly: leading whitespace is skipped,
// trailing garbage after a numeric prefix is ignored ("12abc" == 12),
// and "0"/empty/non-numeric input is rejected.
bool ParseHandleString(const std::string &text, uint64_t *out);

// --- Backend abstraction ----------------------------------------------------

// Pure interface over one model-kind backend. The production adapter (in the
// GTK plugin file) forwards to `airi_render_*`; tests use an in-memory fake.
class IRenderBackend {
public:
  virtual ~IRenderBackend() = default;
  virtual bool IsAvailable() = 0;
  // Loads `path` with `optionsJson` (empty = backend defaults). On success
  // returns true and fills the minted handle id, the opaque output texture
  // id, and every page texture id minted during the load. On failure returns
  // false and (optionally) fills `outError`.
  virtual bool Load(const std::string &path, const std::string &optionsJson,
                    uint64_t *outId, uint32_t *outTextureId,
                    std::vector<uint32_t> *outPageTextures,
                    std::string *outError) = 0;
  virtual bool SetOptions(uint64_t id, uint32_t textureId,
                          const std::string &optionsJson,
                          std::string *outError) = 0;
  virtual bool SetLipSync(uint64_t id, uint32_t textureId, float weight,
                          std::string *outError) = 0;
  virtual bool SetVisemes(uint64_t id, uint32_t textureId, float aa, float ih,
                          float ou, float ee, float oh,
                          std::string *outError) = 0;
  virtual bool LoadMotion(uint64_t id, uint32_t textureId,
                          const std::string &name, const std::string &assetPath,
                          std::string *outError) = 0;
  virtual bool PlayMotion(uint64_t id, uint32_t textureId,
                          const std::string &name, int32_t loopMode,
                          float crossfadeSeconds, float timeScale,
                          std::string *outError) = 0;
  virtual bool StopMotion(uint64_t id, uint32_t textureId, float fadeSeconds,
                          std::string *outError) = 0;
  virtual bool SetEmotion(uint64_t id, uint32_t textureId,
                          const std::string &tag, const std::string &kind,
                          float intensity, uint64_t seq, int64_t tsMs,
                          std::string *outError) = 0;
  virtual bool SetAmbientPhase(uint64_t id, uint32_t textureId, float phase,
                               std::string *outError) = 0;
  // Releases all native resources for `id`. Must tolerate unknown ids
  // (the controller only calls it for live entries).
  virtual void Dispose(uint64_t id, uint32_t textureId) = 0;
};

// One loaded model: the backend-minted identity plus pacing state.
struct ModelRecord {
  uint64_t id = 0;
  uint32_t textureId = 0;
  std::vector<uint32_t> pageTextures;
  uint32_t maxFps = 0;      // 0 = default 30 Hz cadence, else 1..120 cap.
  int64_t lastRenderUs = 0; // 0 = never rendered.
};

// Heterogeneous method arguments, built by the GTK adapter from the
// `FlValue` map. `has*` flags distinguish "absent" from "present as zero".
struct CallArgs {
  std::string path;
  std::string optionsJson;
  bool hasMaxFps = false;
  int64_t maxFps = 0;
  std::string handle;
  double weight = 0.0;
  double aa = 0.0, ih = 0.0, ou = 0.0, ee = 0.0, oh = 0.0;
  std::string tag;
  std::string emotionKind;
  std::string name;
  std::string assetPath;
  int64_t loopMode = -1;
  double crossfadeSeconds = -1.0;
  double timeScale = 1.0;
  double fadeSeconds = 0.3;
  double intensity = 0.0;
  uint64_t seq = 0;
  int64_t tsMs = 0;
  double phase = 0.0;
};

// Dispatch outcome. `ok` maps to a method-success response; otherwise
// `errorCode`/`errorMessage` map to a method-error response with the exact
// historical wire codes ("invalid-argument", "invalid-handle",
// "load-failed", "setOptions-failed", "setLipSync-failed",
// "setEmotion-failed", "setAmbientPhase-failed", "not-implemented").
struct ControllerResult {
  bool ok = false;
  std::string errorCode;
  std::string errorMessage;
  bool boolValue = false; // `isAvailable` success payload.
  uint64_t handleId = 0;  // `load` success payload.
  uint32_t textureId = 0; // `load` success payload.
  std::string HandleString() const;

  static ControllerResult Success();
  static ControllerResult Error(const std::string &code,
                                const std::string &message);
};

class PluginController {
public:
  using Clock = std::function<int64_t()>; // monotonic microseconds.

  explicit PluginController(IRenderBackend *backend, Clock clock = {});
  PluginController(const PluginController &) = delete;
  PluginController &operator=(const PluginController &) = delete;

  bool IsAvailable();
  ControllerResult Load(const std::string &path, const std::string &optionsJson,
                        bool hasMaxFps, int64_t maxFps);
  ControllerResult SetOptions(const std::string &handle,
                              const std::string &optionsJson, bool hasMaxFps,
                              int64_t maxFps);
  ControllerResult SetLipSync(const std::string &handle, double weight);
  ControllerResult SetVisemes(const std::string &handle, double aa, double ih,
                              double ou, double ee, double oh);
  ControllerResult SetEmotion(const std::string &handle, const std::string &tag,
                              const std::string &kind, double intensity,
                              uint64_t seq, int64_t tsMs);
  ControllerResult SetAmbientPhase(const std::string &handle, double phase);
  ControllerResult Dispose(const std::string &handle);

  // Full wire dispatch: routes `method` over `args` exactly as the channel
  // handler did (including `invalid-handle` precedence for handle-less calls
  // to handle-taking methods, and `not-implemented` for unknown methods with
  // a live handle).
  ControllerResult Dispatch(const std::string &method, const CallArgs &args);

  const ModelRecord *Find(uint64_t id) const;
  const std::map<uint64_t, ModelRecord> &Models() const;
  size_t ModelCount() const;

  // Combined due-check + timestamp advance for the frame pump. Returns false
  // (leaving the timestamp untouched) when the frame is not due or the model
  // is unknown; otherwise writes the clamped delta and stamps `nowUs`.
  bool NoteRenderedIfDue(uint64_t id, int64_t nowUs, float *outDt);

  // Disposes every live entry through the backend. Safe on empty; leaves the
  // controller with zero models. The GTK adapter additionally drops any
  // leftover platform textures afterwards.
  void Shutdown();

private:
  static int64_t SteadyClockUs();
  const ModelRecord *FindRecord(const std::string &handle, uint64_t *outId,
                                ControllerResult *outError) const;
  ModelRecord *FindRecordMutable(const std::string &handle, uint64_t *outId,
                                 ControllerResult *outError);

  IRenderBackend *backend_; // Non-owning; must outlive the controller.
  Clock clock_;
  std::map<uint64_t, ModelRecord> models_;
};

} // namespace anima

#endif // FLUTTER_ANIMA_RENDER_PLUGIN_CONTROLLER_H_
