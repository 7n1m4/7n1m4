// SPDX-License-Identifier: MIT
//
// Standalone pure-C++ stress tests for plugin_controller.{h,cc}.
//
// Zero external test-framework dependencies: a self-contained assert runner.
// Returns 0 on success, nonzero on any failure. Six focused deterministic
// checks cover handle lifecycle, double-dispose safety, viseme sanitization,
// motion ABI dispatch, unknown-handle error paths, and clean compilation.
//
// Build & run (from the repository root):
//   g++ -std=c++17 -Wall -Wextra -Werror -I packages/flutter_anima_render/linux
//     packages/flutter_anima_render/linux/plugin_controller.cc
//     packages/flutter_anima_render/linux/test/jr50_controller_stress_test.cc
//     -o /tmp/jr50_controller_stress_test &&
//   /tmp/jr50_controller_stress_test

#include "plugin_controller.h"

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <limits>
#include <set>
#include <string>
#include <vector>

namespace {

int g_checks = 0;
int g_failures = 0;

void CheckImpl(bool cond, const char* expr, const char* file, int line) {
  ++g_checks;
  if (!cond) {
    ++g_failures;
    std::printf("FAIL %s:%d: %s\n", file, line, expr);
  }
}
#define CHECK(cond) CheckImpl((cond), #cond, __FILE__, __LINE__)

// --- Deterministic in-memory fake backend (zero GPU/GTK/GLib) ---------------

class FakeBackend : public anima::IRenderBackend {
 public:
  bool available = true;
  bool failLoad = false;
  bool failMotion = false;
  std::string loadError = "fake load boom";

  int disposeCalls = 0;
  std::vector<uint64_t> disposedIds;
  uint64_t nextId = 1;
  uint32_t nextTexture = 100;

  // setVisemes capture.
  int visemesCalls = 0;
  uint64_t visemesId = 0;
  uint32_t visemesTexture = 0;
  std::vector<float> visemesValues;

  // motion capture.
  int loadMotionCalls = 0;
  int playMotionCalls = 0;
  int stopMotionCalls = 0;
  uint64_t motionId = 0;
  uint32_t motionTexture = 0;
  std::string motionName;
  std::string motionPath;
  int32_t motionLoop = 0;
  float motionFade = 0.0f;
  float motionSpeed = 0.0f;

  // setEmotion / setLipSync capture (must NOT fire on unknown handles).
  int emotionCalls = 0;
  uint64_t emotionId = 0;
  int lipSyncCalls = 0;
  uint64_t lipSyncId = 0;

  bool IsAvailable() override { return available; }

  bool Load(const std::string& /*path*/, const std::string& /*optionsJson*/,
            uint64_t* outId, uint32_t* outTextureId,
            std::vector<uint32_t>* outPages, std::string* outError) override {
    if (failLoad) {
      if (outError != nullptr) *outError = loadError;
      return false;
    }
    const uint64_t id = nextId++;
    const uint32_t tex = nextTexture;
    nextTexture += 2;
    if (outId != nullptr) *outId = id;
    if (outTextureId != nullptr) *outTextureId = tex;
    if (outPages != nullptr) *outPages = {tex, tex + 1};
    return true;
  }

  bool SetOptions(uint64_t /*id*/, uint32_t /*textureId*/,
                  const std::string& /*optionsJson*/,
                  std::string* /*outError*/) override {
    return true;
  }

  bool SetLipSync(uint64_t id, uint32_t /*textureId*/, float /*weight*/,
                  std::string* /*outError*/) override {
    lipSyncId = id;
    ++lipSyncCalls;
    return true;
  }

  bool SetVisemes(uint64_t id, uint32_t textureId, float aa, float ih,
                  float ou, float ee, float oh,
                  std::string* /*outError*/) override {
    visemesId = id;
    visemesTexture = textureId;
    visemesValues = {aa, ih, ou, ee, oh};
    ++visemesCalls;
    return true;
  }

  bool LoadMotion(uint64_t id, uint32_t textureId, const std::string& name,
                  const std::string& path, std::string* error) override {
    motionId = id;
    motionTexture = textureId;
    motionName = name;
    motionPath = path;
    ++loadMotionCalls;
    if (failMotion && error != nullptr) *error = "bad clip";
    return !failMotion;
  }

  bool PlayMotion(uint64_t id, uint32_t textureId, const std::string& name,
                  int32_t loop, float fade, float speed,
                  std::string* error) override {
    motionId = id;
    motionTexture = textureId;
    motionName = name;
    motionLoop = loop;
    motionFade = fade;
    motionSpeed = speed;
    ++playMotionCalls;
    if (failMotion && error != nullptr) *error = "unknown clip";
    return !failMotion;
  }

  bool StopMotion(uint64_t id, uint32_t textureId, float fade,
                  std::string* error) override {
    motionId = id;
    motionTexture = textureId;
    motionFade = fade;
    ++stopMotionCalls;
    if (failMotion && error != nullptr) *error = "stop rejected";
    return !failMotion;
  }

  bool SetEmotion(uint64_t id, uint32_t /*textureId*/, const std::string& /*tag*/,
                  const std::string& /*kind*/, float /*intensity*/,
                  uint64_t /*seq*/, int64_t /*tsMs*/,
                  std::string* /*outError*/) override {
    emotionId = id;
    ++emotionCalls;
    return true;
  }

  bool SetAmbientPhase(uint64_t /*id*/, uint32_t /*textureId*/,
                       float /*phase*/,
                       std::string* /*outError*/) override {
    return true;
  }

  void Dispose(uint64_t id, uint32_t /*textureId*/) override {
    ++disposeCalls;
    disposedIds.push_back(id);
  }
};

int64_t g_now = 1000000;
int64_t TestClock() { return g_now; }

// --- Check 1: 16 handles, distinct ids, freed cleanly -----------------------

void TestSixteenHandles() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);

  std::vector<uint64_t> ids;
  ids.reserve(16);
  for (int i = 0; i < 16; ++i) {
    auto r = controller.Load("model.vrm", "", false, 0);
    CHECK(r.ok);
    CHECK(r.handleId != 0u);
    CHECK(r.textureId != 0u);
    ids.push_back(r.handleId);
  }
  CHECK(controller.ModelCount() == 16u);

  // All ids distinct.
  std::set<uint64_t> uniqueIds(ids.begin(), ids.end());
  CHECK(uniqueIds.size() == 16u);

  // Each handle resolves to a live record.
  for (uint64_t id : ids) {
    CHECK(controller.Find(id) != nullptr);
  }

  // Dispose all 16; each freed exactly once, count back to zero.
  for (uint64_t id : ids) {
    auto ok = controller.Dispose(std::to_string(id));
    CHECK(ok.ok);
  }
  CHECK(controller.ModelCount() == 0u);
  CHECK(backend.disposeCalls == 16);
  CHECK(backend.disposedIds.size() == 16u);
  for (size_t i = 0; i < backend.disposedIds.size(); ++i) {
    CHECK(backend.disposedIds[i] == ids[i]);
  }

  // Post-disposal every handle is unknown.
  for (uint64_t id : ids) {
    auto again = controller.Dispose(std::to_string(id));
    CHECK(!again.ok && again.errorCode == "invalid-handle");
  }
  CHECK(backend.disposeCalls == 16);  // no extra backend calls.
}

// --- Check 2: double-dispose returns invalid-handle, no crash ---------------

void TestDoubleDispose() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  auto r = controller.Load("x.vrm", "", false, 0);
  CHECK(r.ok);
  const std::string handle = r.HandleString();

  auto first = controller.Dispose(handle);
  CHECK(first.ok);
  CHECK(backend.disposeCalls == 1);

  // Second dispose: safe, idempotent error, no extra native call.
  auto second = controller.Dispose(handle);
  CHECK(!second.ok && second.errorCode == "invalid-handle");
  CHECK(second.errorMessage == "unknown model handle");
  CHECK(backend.disposeCalls == 1);

  // Malformed / zero handles never reach the backend.
  auto bad = controller.Dispose("bogus");
  CHECK(!bad.ok && bad.errorCode == "invalid-handle");
  CHECK(bad.errorMessage == "missing or malformed model handle");
  auto zero = controller.Dispose("0");
  CHECK(!zero.ok && zero.errorCode == "invalid-handle");
  CHECK(backend.disposeCalls == 1);
}

// --- Check 3: setVisemes sanitizes NaN/Inf/negative/>1.0 without crash ------

void TestVisemesSanitize() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  auto model = controller.Load("visemes.vrm", "", false, 0);
  CHECK(model.ok);
  const uint64_t id = model.handleId;
  const uint32_t tex = model.textureId;

  const double nan = std::numeric_limits<double>::quiet_NaN();
  const double inf = std::numeric_limits<double>::infinity();
  const double ninf = -std::numeric_limits<double>::infinity();

  anima::CallArgs args;
  args.handle = model.HandleString();
  args.aa = nan;
  args.ih = inf;
  args.ou = ninf;
  args.ee = -2.0;
  args.oh = 2.0;

  auto result = controller.Dispatch("setVisemes", args);
  CHECK(result.ok);
  CHECK(backend.visemesCalls == 1);
  CHECK(backend.visemesId == id);
  CHECK(backend.visemesTexture == tex);
  // Non-finite or negative -> 0; >1.0 -> 1.0.
  CHECK(backend.visemesValues.size() == 5u);
  CHECK(backend.visemesValues[0] == 0.0f);  // NaN
  CHECK(backend.visemesValues[1] == 0.0f);  // +Inf
  CHECK(backend.visemesValues[2] == 0.0f);  // -Inf
  CHECK(backend.visemesValues[3] == 0.0f);  // negative
  CHECK(backend.visemesValues[4] == 1.0f);  // >1.0 clamped

  // Well-formed values pass through unchanged.
  args.aa = 0.2;
  args.ih = 0.4;
  args.ou = 0.6;
  args.ee = 0.8;
  args.oh = 1.0;
  result = controller.Dispatch("setVisemes", args);
  CHECK(result.ok);
  CHECK((backend.visemesValues ==
         std::vector<float>{0.2f, 0.4f, 0.6f, 0.8f, 1.0f}));

  // Unknown handle: explicit error, no native visemes call.
  args.handle = "nope";
  result = controller.Dispatch("setVisemes", args);
  CHECK(!result.ok && result.errorCode == "invalid-handle");
  CHECK(backend.visemesCalls == 2);  // unchanged by the unknown-handle call.
}

// --- Check 4: motion ABI dispatch on valid handle; error on invalid ---------

void TestMotionDispatch() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  auto loaded = controller.Load("model.vrm", "", false, 0);
  CHECK(loaded.ok);
  const uint64_t id = loaded.handleId;
  const uint32_t tex = loaded.textureId;

  anima::CallArgs args;
  args.handle = loaded.HandleString();
  args.name = "custom-vrma:wave#loop";
  args.assetPath = "/wave.vrma";

  // loadMotion dispatches exact ABI call.
  auto lr = controller.Dispatch("loadMotion", args);
  CHECK(lr.ok);
  CHECK(backend.loadMotionCalls == 1);
  CHECK(backend.motionId == id);
  CHECK(backend.motionTexture == tex);
  CHECK(backend.motionName == "custom-vrma:wave#loop");
  CHECK(backend.motionPath == "/wave.vrma");

  // playMotion dispatches exact ABI call.
  args.loopMode = 1;
  args.crossfadeSeconds = 0.5;
  args.timeScale = 1.5;
  auto pr = controller.Dispatch("playMotion", args);
  CHECK(pr.ok);
  CHECK(backend.playMotionCalls == 1);
  CHECK(backend.motionId == id);
  CHECK(backend.motionTexture == tex);
  CHECK(backend.motionLoop == 1);
  CHECK(backend.motionFade == 0.5f);
  CHECK(backend.motionSpeed == 1.5f);

  // stopMotion dispatches exact ABI call.
  args.fadeSeconds = 0.25;
  auto sr = controller.Dispatch("stopMotion", args);
  CHECK(sr.ok);
  CHECK(backend.stopMotionCalls == 1);
  CHECK(backend.motionId == id);
  CHECK(backend.motionTexture == tex);
  CHECK(backend.motionFade == 0.25f);

  // Invalid handle: explicit error on every motion method, no native call.
  const int loadBefore = backend.loadMotionCalls;
  const int playBefore = backend.playMotionCalls;
  const int stopBefore = backend.stopMotionCalls;
  args.handle = "unknown";
  CHECK(controller.Dispatch("loadMotion", args).errorCode == "invalid-handle");
  CHECK(controller.Dispatch("playMotion", args).errorCode == "invalid-handle");
  CHECK(controller.Dispatch("stopMotion", args).errorCode == "invalid-handle");
  CHECK(backend.loadMotionCalls == loadBefore);
  CHECK(backend.playMotionCalls == playBefore);
  CHECK(backend.stopMotionCalls == stopBefore);

  // Backend failure propagates method-specific error codes.
  args.handle = loaded.HandleString();
  backend.failMotion = true;
  CHECK(controller.Dispatch("loadMotion", args).errorCode == "loadMotion-failed");
  CHECK(controller.Dispatch("playMotion", args).errorCode == "playMotion-failed");
  CHECK(controller.Dispatch("stopMotion", args).errorCode == "stopMotion-failed");
}

// --- Check 5: setEmotion / setLipSync on unknown handle, no native ABI ------

void TestUnknownHandleSinks() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  auto loaded = controller.Load("s.vrm", "", false, 0);
  CHECK(loaded.ok);

  // setEmotion on unknown handle: explicit error, no native call.
  const int emotionBefore = backend.emotionCalls;
  auto er = controller.SetEmotion("999", "happy", "expression", 0.9, 7, 123456);
  CHECK(!er.ok && er.errorCode == "invalid-handle");
  CHECK(er.errorMessage == "unknown model handle");
  CHECK(backend.emotionCalls == emotionBefore);
  CHECK(backend.emotionId == 0u);

  // setLipSync on unknown handle: explicit error, no native call.
  const int lipBefore = backend.lipSyncCalls;
  auto lr = controller.SetLipSync("nope", 0.75);
  CHECK(!lr.ok && lr.errorCode == "invalid-handle");
  CHECK(backend.lipSyncCalls == lipBefore);
  CHECK(backend.lipSyncId == 0u);

  // Malformed handle also rejected without native call.
  auto m = controller.SetLipSync("", 0.5);
  CHECK(!m.ok && m.errorCode == "invalid-handle");
  CHECK(backend.lipSyncCalls == lipBefore);

  // On a live handle both sink cleanly through the native ABI.
  auto ok = controller.SetEmotion(loaded.HandleString(), "happy", "expression",
                                  0.9, 7, 123456);
  CHECK(ok.ok);
  CHECK(backend.emotionCalls == emotionBefore + 1);
  CHECK(backend.emotionId == loaded.handleId);

  ok = controller.SetLipSync(loaded.HandleString(), 0.75);
  CHECK(ok.ok);
  CHECK(backend.lipSyncCalls == lipBefore + 1);
  CHECK(backend.lipSyncId == loaded.handleId);
}

// --- Check 6: mixed create/dispose churn under steady clock -----------------

void TestChurn() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);

  for (int round = 0; round < 8; ++round) {
    std::vector<std::string> handles;
    handles.reserve(4);
    for (int i = 0; i < 4; ++i) {
      auto r = controller.Load("churn.vrm", "", false, 0);
      CHECK(r.ok);
      handles.push_back(r.HandleString());
    }
    CHECK(controller.ModelCount() == 4u);
    for (const auto& h : handles) {
      auto ok = controller.Dispose(h);
      CHECK(ok.ok);
    }
    CHECK(controller.ModelCount() == 0u);
  }
  CHECK(backend.disposeCalls == 32);
}

// --- Runner -----------------------------------------------------------------

}  // namespace

int main() {
  TestSixteenHandles();
  TestDoubleDispose();
  TestVisemesSanitize();
  TestMotionDispatch();
  TestUnknownHandleSinks();
  TestChurn();
  std::printf("jr50 controller stress: %d checks, %d failures\n", g_checks,
              g_failures);
  return g_failures == 0 ? 0 : 1;
}
