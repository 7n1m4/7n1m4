// SPDX-License-Identifier: MIT
//
// Standalone pure-C++ unit tests for plugin_controller.{h,cc}.
//
// Zero external test-framework dependencies: a self-contained assert runner.
// Returns 0 on success, nonzero on any failure. Covers every method, branch,
// clamp, error code, double-dispose, multi-model lifecycle, and shutdown
// cleanup.
//
/*
 * Build & run (from the repository root):
 *   mkdir -p /tmp/p3-cpp-test &&
 *   clang++ -std=c++17 -Wall -Wextra -Werror -fprofile-instr-generate
 *     -fcoverage-mapping -I packages/flutter_anima_render/linux
 *     packages/flutter_anima_render/linux/plugin_controller.cc
 *     packages/flutter_anima_render/linux/test/plugin_controller_test.cc
 *     -o /tmp/p3-cpp-test/test_bin &&
 *   LLVM_PROFILE_FILE=/tmp/p3-cpp-test/test.profraw /tmp/p3-cpp-test/test_bin
 */

#include "../plugin_controller.h"

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <limits>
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
  std::string loadError = "fake load boom";
  bool failSetOptions = false;
  bool failSetLipSync = false;
  bool failSetEmotion = false;
  bool failSetAmbientPhase = false;
  std::string lastOptions;
  uint64_t nextId = 1;
  uint32_t nextTexture = 100;
  int disposeCalls = 0;
  std::vector<uint64_t> disposedIds;
  std::vector<std::string> loadedPaths;

  bool IsAvailable() override { return available; }

  bool Load(const std::string& path, const std::string& optionsJson,
            uint64_t* outId, uint32_t* outTextureId,
            std::vector<uint32_t>* outPages, std::string* outError) override {
    loadedPaths.push_back(path);
    lastOptions = optionsJson;
    if (failLoad) {
      if (outError != nullptr) *outError = loadError;
      return false;
    }
    const uint64_t id = nextId++;
    const uint32_t tex = nextTexture;
    nextTexture += 2;  // base page + shaded output page.
    if (outId != nullptr) *outId = id;
    if (outTextureId != nullptr) *outTextureId = tex;
    if (outPages != nullptr) *outPages = {tex, tex + 1};
    return true;
  }

  bool SetOptions(uint64_t id, uint32_t textureId,
                  const std::string& optionsJson,
                  std::string* outError) override {
    lastTextureId = textureId;
    lastOptionsId = id;
    lastOptions = optionsJson;
    if (failSetOptions) {
      if (outError != nullptr) *outError = "fake options boom";
      return false;
    }
    return true;
  }

  bool SetLipSync(uint64_t id, uint32_t textureId, float weight,
                  std::string* outError) override {
    lastTextureId = textureId;
    lastWeight = weight;
    lastLipSyncId = id;
    if (failSetLipSync) {
      if (outError != nullptr) *outError = "fake lipsync boom";
      return false;
    }
    return true;
  }
  float lastWeight = -1.0f;
  uint64_t lastLipSyncId = 0;

  bool SetVisemes(uint64_t id, uint32_t textureId, float aa, float ih,
                  float ou, float ee, float oh, std::string* outError) override {
    lastTextureId = textureId;
    lastLipSyncId = id;
    lastVisemes = {aa, ih, ou, ee, oh};
    if (failSetVisemes) {
      if (outError != nullptr) *outError = "fake visemes boom";
      return false;
    }
    return true;
  }
  bool failSetVisemes = false;
  std::vector<float> lastVisemes;

  bool SetEmotion(uint64_t id, uint32_t textureId, const std::string& tag,
                  const std::string& kind, float intensity, uint64_t seq,
                  int64_t tsMs, std::string* outError) override {
    lastTextureId = textureId;
    lastTag = tag;
    lastKind = kind;
    lastIntensity = intensity;
    lastSeq = seq;
    lastTsMs = tsMs;
    lastEmotionId = id;
    if (failSetEmotion) {
      if (outError != nullptr) *outError = "fake emotion boom";
      return false;
    }
    return true;
  }
  std::string lastTag;
  std::string lastKind;
  float lastIntensity = -1.0f;
  uint64_t lastSeq = 0;
  int64_t lastTsMs = 0;
  uint64_t lastEmotionId = 0;

  bool SetAmbientPhase(uint64_t id, uint32_t textureId, float phase,
                       std::string* outError) override {
    lastTextureId = textureId;
    lastPhase = phase;
    lastPhaseId = id;
    if (failSetAmbientPhase) {
      if (outError != nullptr) *outError = "fake phase boom";
      return false;
    }
    return true;
  }
  float lastPhase = -1.0f;
  uint64_t lastPhaseId = 0;
  uint32_t lastTextureId = 0;
  uint64_t lastOptionsId = 0;

  bool failMotion = false;
  std::string motionName;
  std::string motionPath;
  int32_t motionLoop = -1;
  float motionFade = 0.0f;
  float motionSpeed = 0.0f;
  bool LoadMotion(uint64_t id, uint32_t textureId, const std::string& name,
                  const std::string& path, std::string* error) {
    lastOptionsId = id;
    lastTextureId = textureId;
    motionName = name;
    motionPath = path;
    if (failMotion && error) *error = "bad clip";
    return !failMotion;
  }
  bool PlayMotion(uint64_t id, uint32_t textureId, const std::string& name,
                  int32_t loop, float fade, float speed, std::string* error) {
    lastOptionsId = id;
    lastTextureId = textureId;
    motionName = name;
    motionLoop = loop;
    motionFade = fade;
    motionSpeed = speed;
    if (failMotion && error) *error = "unknown clip";
    return !failMotion;
  }
  bool StopMotion(uint64_t id, uint32_t textureId, float fade, std::string* error) {
    lastOptionsId = id;
    lastTextureId = textureId;
    motionFade = fade;
    if (failMotion && error) *error = "stop rejected";
    return !failMotion;
  }

  void Dispose(uint64_t id, uint32_t) override {
    ++disposeCalls;
    disposedIds.push_back(id);
  }
};

int64_t g_now = 1000000;
int64_t TestClock() { return g_now; }

anima::CallArgs ArgsWithHandle(const std::string& handle) {
  anima::CallArgs args;
  args.handle = handle;
  return args;
}

void TestKindParsing() {
  anima::ModelKind kind = anima::ModelKind::kVrm;
  CHECK(anima::ParseKind("vrm", &kind) && kind == anima::ModelKind::kVrm);
  CHECK(anima::ParseKind("spine", &kind) && kind == anima::ModelKind::kSpine);
  CHECK(anima::ParseKind("mmd", &kind) && kind == anima::ModelKind::kMmd);
  CHECK(anima::ParseKind("live2d", &kind) &&
        kind == anima::ModelKind::kLive2d);
  CHECK(!anima::ParseKind("", nullptr));
  CHECK(!anima::ParseKind("VRM", nullptr));
  CHECK(!anima::ParseKind("Vrm", nullptr));
  CHECK(!anima::ParseKind("vr", nullptr));
  CHECK(!anima::ParseKind("vrm2", nullptr));
  CHECK(!anima::ParseKind(" vrm", nullptr));
  CHECK(!anima::ParseKind("vrm ", nullptr));
  CHECK(!anima::ParseKind("live 2d", nullptr));
  CHECK(!anima::ParseKind("cubism", nullptr));
  // Null out-param still validates.
  CHECK(anima::ParseKind("mmd", nullptr));

  CHECK(anima::KindName(anima::ModelKind::kVrm) == "vrm");
  CHECK(anima::KindName(anima::ModelKind::kSpine) == "spine");
  CHECK(anima::KindName(anima::ModelKind::kMmd) == "mmd");
  CHECK(anima::KindName(anima::ModelKind::kLive2d) == "live2d");

  CHECK(anima::ChannelNameForKind(anima::ModelKind::kVrm) ==
        "org.moeru.airi/anima/model/vrm");
  CHECK(anima::ChannelNameForKind(anima::ModelKind::kSpine) ==
        "org.moeru.airi/anima/model/spine");
  CHECK(anima::ChannelNameForKind(anima::ModelKind::kMmd) ==
        "org.moeru.airi/anima/model/mmd");
  CHECK(anima::ChannelNameForKind(anima::ModelKind::kLive2d) ==
        "org.moeru.airi/anima/model/live2d");

  CHECK(anima::KindFromChannel("org.moeru.airi/anima/model/vrm", &kind) &&
        kind == anima::ModelKind::kVrm);
  CHECK(anima::KindFromChannel("org.moeru.airi/anima/model/spine", &kind) &&
        kind == anima::ModelKind::kSpine);
  CHECK(anima::KindFromChannel("org.moeru.airi/anima/model/mmd", &kind) &&
        kind == anima::ModelKind::kMmd);
  CHECK(anima::KindFromChannel("org.moeru.airi/anima/model/live2d", &kind) &&
        kind == anima::ModelKind::kLive2d);
  CHECK(!anima::KindFromChannel("", nullptr));
  CHECK(!anima::KindFromChannel("org.moeru.airi/anima/model/", nullptr));
  CHECK(!anima::KindFromChannel("org.moeru.airi/anima/model/VRM", nullptr));
  CHECK(!anima::KindFromChannel("org.moeru.airi/anima/model/vrm/", nullptr));
  CHECK(!anima::KindFromChannel("org.moeru.airi/anima/vrm", nullptr));
  CHECK(!anima::KindFromChannel("vrm", nullptr));
  CHECK(!anima::KindFromChannel("org.moeru.airi/anima/model/bogus",
                                nullptr));
  // Round trip through every kind.
  for (int i = 0; i <= 3; ++i) {
    const auto want = static_cast<anima::ModelKind>(i);
    anima::ModelKind got = anima::ModelKind::kVrm;
    CHECK(anima::KindFromChannel(anima::ChannelNameForKind(want), &got) &&
          got == want);
  }
}

void TestMaxFpsClamp() {
  CHECK(anima::ClampMaxFps(static_cast<int64_t>(0)) == 0u);
  CHECK(anima::ClampMaxFps(static_cast<int64_t>(1)) == 1u);
  CHECK(anima::ClampMaxFps(static_cast<int64_t>(30)) == 30u);
  CHECK(anima::ClampMaxFps(static_cast<int64_t>(120)) == 120u);
  CHECK(anima::ClampMaxFps(static_cast<int64_t>(121)) == 120u);
  CHECK(anima::ClampMaxFps(static_cast<int64_t>(1000000)) == 120u);
  CHECK(anima::ClampMaxFps(std::numeric_limits<int64_t>::max()) == 120u);
  CHECK(anima::ClampMaxFps(static_cast<int64_t>(-1)) == 0u);
  CHECK(anima::ClampMaxFps(static_cast<int64_t>(-120)) == 0u);
  CHECK(anima::ClampMaxFps(std::numeric_limits<int64_t>::min()) == 0u);

  CHECK(anima::ClampMaxFps(0.0) == 0u);
  CHECK(anima::ClampMaxFps(30.0) == 30u);
  CHECK(anima::ClampMaxFps(59.9) == 59u);
  CHECK(anima::ClampMaxFps(119.999) == 119u);
  CHECK(anima::ClampMaxFps(120.0) == 120u);
  CHECK(anima::ClampMaxFps(200.5) == 120u);
  CHECK(anima::ClampMaxFps(-0.5) == 0u);
  CHECK(anima::ClampMaxFps(-60.0) == 0u);
  CHECK(anima::ClampMaxFps(std::nan("")) == 0u);
  CHECK(anima::ClampMaxFps(std::numeric_limits<double>::infinity()) == 120u);
  CHECK(anima::ClampMaxFps(-std::numeric_limits<double>::infinity()) == 0u);
  CHECK(anima::ClampMaxFps(1e18) == 120u);
}

void TestPacingMath() {
  CHECK(anima::FrameIntervalUs(0) == 33333);
  CHECK(anima::FrameIntervalUs(30) == 33333);
  CHECK(anima::FrameIntervalUs(60) == 16666);
  CHECK(anima::FrameIntervalUs(120) == 8333);
  CHECK(anima::FrameIntervalUs(1) == 1000000);

  // Never-rendered is always due.
  CHECK(anima::IsFrameDue(1000000, 0, 0));
  CHECK(anima::IsFrameDue(1000000, 0, 120));
  // Default 30 Hz cadence.
  CHECK(anima::IsFrameDue(1033333, 1000000, 0));
  CHECK(!anima::IsFrameDue(1033332, 1000000, 0));
  // Explicit cap: exact boundary is due.
  CHECK(anima::IsFrameDue(1000000 + 16666, 1000000, 60));
  CHECK(!anima::IsFrameDue(1000000 + 16665, 1000000, 60));
  // Fast cap passes, slow elapsed time blocks.
  CHECK(anima::IsFrameDue(1000000 + 9000, 1000000, 120));
  CHECK(!anima::IsFrameDue(1000000 + 8000, 1000000, 120));
  CHECK(!anima::IsFrameDue(1000000 + 1000, 1000000, 1));

  CHECK(anima::ClampDt(0.016f) == 0.016f);
  CHECK(anima::ClampDt(0.001f) == 0.001f);
  CHECK(anima::ClampDt(0.1f) == 0.1f);
  CHECK(anima::ClampDt(0.0001f) == 0.001f);
  CHECK(anima::ClampDt(0.0f) == 0.001f);
  CHECK(anima::ClampDt(-1.0f) == 0.001f);
  CHECK(anima::ClampDt(5.0f) == 0.1f);
  CHECK(anima::ClampDt(0.09f) == 0.09f);

  CHECK(anima::ComputeDt(9999999, 0) == 1.0f / 30.0f);
  CHECK(anima::ComputeDt(1016000, 1000000) == 0.016f);
  CHECK(anima::ComputeDt(1000100, 1000000) == 0.001f);  // clamped up.
  CHECK(anima::ComputeDt(6000000, 1000000) == 0.1f);    // clamped down.
  CHECK(anima::ComputeDt(999000, 1000000) == 0.001f);   // clock skew.
}

void TestHandleParsing() {
  uint64_t id = 0;
  CHECK(anima::ParseHandleString("1", &id) && id == 1u);
  CHECK(anima::ParseHandleString("42", &id) && id == 42u);
  CHECK(anima::ParseHandleString("007", &id) && id == 7u);
  CHECK(anima::ParseHandleString("18446744073709551615", &id) &&
        id == 18446744073709551615ULL);
  CHECK(!anima::ParseHandleString("", nullptr));
  CHECK(!anima::ParseHandleString("0", nullptr));
  CHECK(!anima::ParseHandleString("00", nullptr));
  CHECK(!anima::ParseHandleString("abc", nullptr));
  CHECK(!anima::ParseHandleString("handle-1", nullptr));
  // Legacy strtoull semantics pinned: numeric prefix wins, leading space ok.
  CHECK(anima::ParseHandleString("12abc", &id) && id == 12u);
  CHECK(anima::ParseHandleString(" 12", &id) && id == 12u);
  // Null out-param still validates.
  CHECK(anima::ParseHandleString("9", nullptr));
  CHECK(!anima::ParseHandleString("nope", nullptr));
}

void TestIsAvailable() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  CHECK(controller.IsAvailable());
  backend.available = false;
  CHECK(!controller.IsAvailable());

  anima::CallArgs args;
  backend.available = true;
  auto ok = controller.Dispatch("isAvailable", args);
  CHECK(ok.ok && ok.boolValue);
  CHECK(ok.errorCode.empty());
  backend.available = false;
  ok = controller.Dispatch("isAvailable", args);
  CHECK(ok.ok && !ok.boolValue);
}

void TestLoad() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);

  // Empty path rejected before touching the backend.
  auto r = controller.Load("", "{}", true, 30);
  CHECK(!r.ok && r.errorCode == "invalid-argument");
  CHECK(r.errorMessage == "load requires a path");
  CHECK(backend.loadedPaths.empty());
  CHECK(controller.ModelCount() == 0u);

  // Backend failure maps to load-failed with the backend message.
  backend.failLoad = true;
  r = controller.Load("model.vrm", "", false, 0);
  CHECK(!r.ok && r.errorCode == "load-failed");
  CHECK(r.errorMessage == "fake load boom");
  CHECK(controller.ModelCount() == 0u);

  // Empty backend message falls back to the historical default.
  backend.loadError.clear();
  r = controller.Load("model.vrm", "", false, 0);
  CHECK(!r.ok && r.errorCode == "load-failed");
  CHECK(r.errorMessage == "airi_render_load failed");
  backend.loadError = "fake load boom";
  backend.failLoad = false;

  // Success: handle/texture payload, registry entry, pacing defaults.
  g_now = 5000000;
  r = controller.Load("model.vrm", "{\"a\":1}", true, 60);
  CHECK(r.ok && r.errorCode.empty());
  CHECK(r.handleId == 1u);
  CHECK(r.textureId == 100u);
  CHECK(r.HandleString() == "1");
  CHECK(controller.ModelCount() == 1u);
  const anima::ModelRecord* rec = controller.Find(1);
  CHECK(rec != nullptr);
  CHECK(rec->pageTextures.size() == 2u);
  CHECK(rec->pageTextures[0] == 100u && rec->pageTextures[1] == 101u);
  CHECK(rec->maxFps == 60u);
  CHECK(rec->lastRenderUs == 5000000);
  CHECK(backend.loadedPaths.back() == "model.vrm");
  CHECK(backend.lastOptions == "{\"a\":1}");

  // maxFps clamping on load: huge saturates, negative/absent mean default.
  auto r2 = controller.Load("m2.spine", "", true, 999);
  CHECK(r2.ok && controller.Find(r2.handleId)->maxFps == 120u);
  auto r3 = controller.Load("m3.mmd", "", true, -5);
  CHECK(r3.ok && controller.Find(r3.handleId)->maxFps == 0u);
  auto r4 = controller.Load("m4.live2d", "", false, 0);
  CHECK(r4.ok && controller.Find(r4.handleId)->maxFps == 0u);
  CHECK(controller.ModelCount() == 4u);
  CHECK(controller.Find(999) == nullptr);
}

void TestMultiModelLifecycle() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  auto a = controller.Load("a.vrm", "", false, 0);
  auto b = controller.Load("b.vrm", "", false, 0);
  auto c = controller.Load("c.vrm", "", false, 0);
  CHECK(a.ok && b.ok && c.ok);
  CHECK(a.handleId != b.handleId && b.handleId != c.handleId);
  CHECK(controller.ModelCount() == 3u);
  CHECK(controller.Models().size() == 3u);

  // Dispose the middle model; neighbours untouched.
  auto ok = controller.Dispose(std::to_string(b.handleId));
  CHECK(ok.ok);
  CHECK(controller.ModelCount() == 2u);
  CHECK(controller.Find(a.handleId) != nullptr);
  CHECK(controller.Find(b.handleId) == nullptr);
  CHECK(controller.Find(c.handleId) != nullptr);
  CHECK(backend.disposeCalls == 1);
  CHECK(backend.disposedIds.back() == b.handleId);

  controller.Shutdown();
  CHECK(controller.ModelCount() == 0u);
  CHECK(backend.disposeCalls == 3);  // 1 dispose + 2 remaining via shutdown.
}

void TestDoubleDispose() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  auto r = controller.Load("x.vrm", "", false, 0);
  CHECK(r.ok);
  const std::string handle = r.HandleString();
  auto first = controller.Dispose(handle);
  CHECK(first.ok);
  CHECK(backend.disposeCalls == 1);
  // Second dispose is safe (no double-free, no extra backend call) and
  // reports the historical unknown-handle error.
  auto second = controller.Dispose(handle);
  CHECK(!second.ok && second.errorCode == "invalid-handle");
  CHECK(second.errorMessage == "unknown model handle");
  CHECK(backend.disposeCalls == 1);
  // Malformed handles never reach the backend.
  auto bad = controller.Dispose("bogus");
  CHECK(!bad.ok && bad.errorCode == "invalid-handle");
  CHECK(bad.errorMessage == "missing or malformed model handle");
  CHECK(backend.disposeCalls == 1);
  auto zero = controller.Dispose("0");
  CHECK(!zero.ok && zero.errorCode == "invalid-handle");
  CHECK(backend.disposeCalls == 1);
}

void TestSetOptions() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  auto r = controller.Load("o.vrm", "", true, 30);
  CHECK(r.ok);
  const std::string handle = r.HandleString();

  // Unknown + malformed handles.
  auto u = controller.SetOptions("999", "{}", false, 0);
  CHECK(!u.ok && u.errorCode == "invalid-handle");
  auto m = controller.SetOptions("", "{}", false, 0);
  CHECK(!m.ok && m.errorCode == "invalid-handle");

  // Success without maxFps leaves the cap alone.
  auto ok = controller.SetOptions(handle, "{\"k\":1}", false, 0);
  CHECK(ok.ok);
  CHECK(controller.Find(r.handleId)->maxFps == 30u);
  CHECK(backend.lastOptions == "{\"k\":1}");
  CHECK(backend.lastTextureId == r.textureId);
  CHECK(backend.lastOptionsId == r.handleId);

  // maxFps updates and clamps.
  ok = controller.SetOptions(handle, "{}", true, 200);
  CHECK(ok.ok && controller.Find(r.handleId)->maxFps == 120u);
  ok = controller.SetOptions(handle, "{}", true, -3);
  CHECK(ok.ok && controller.Find(r.handleId)->maxFps == 0u);

  // Backend failure keeps the fps update (historical ordering) and reports
  // the method-specific code.
  backend.failSetOptions = true;
  ok = controller.SetOptions(handle, "{\"k\":2}", true, 45);
  CHECK(!ok.ok && ok.errorCode == "setOptions-failed");
  CHECK(ok.errorMessage == "fake options boom");
  CHECK(controller.Find(r.handleId)->maxFps == 45u);
}

void TestSinks() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  auto r = controller.Load("s.vrm", "", false, 0);
  CHECK(r.ok);
  const std::string handle = r.HandleString();

  // setLipSync.
  auto ok = controller.SetLipSync(handle, 0.75);
  CHECK(ok.ok && backend.lastWeight == 0.75f);
  CHECK(backend.lastLipSyncId == r.handleId);
  CHECK(!controller.SetLipSync("4242", 0.5).ok);
  CHECK(!controller.SetLipSync("", 0.5).ok);
  backend.failSetLipSync = true;
  auto fail = controller.SetLipSync(handle, 0.1);
  CHECK(!fail.ok && fail.errorCode == "setLipSync-failed");
  CHECK(fail.errorMessage == "fake lipsync boom");
  backend.failSetLipSync = false;

  // setEmotion forwards every field.
  anima::CallArgs args = ArgsWithHandle(handle);
  args.tag = "happy";
  args.emotionKind = "expression";
  args.intensity = 0.9;
  args.seq = 7;
  args.tsMs = 123456;
  auto e = controller.Dispatch("setEmotion", args);
  CHECK(e.ok);
  CHECK(backend.lastTag == "happy" && backend.lastKind == "expression");
  CHECK(backend.lastIntensity == 0.9f);
  CHECK(backend.lastSeq == 7u && backend.lastTsMs == 123456);
  CHECK(backend.lastEmotionId == r.handleId);
  backend.failSetEmotion = true;
  e = controller.Dispatch("setEmotion", args);
  CHECK(!e.ok && e.errorCode == "setEmotion-failed");
  backend.failSetEmotion = false;
  args.handle = "nope";
  e = controller.Dispatch("setEmotion", args);
  CHECK(!e.ok && e.errorCode == "invalid-handle");

  // setAmbientPhase.
  auto p = controller.SetAmbientPhase(handle, 0.25);
  CHECK(p.ok && backend.lastPhase == 0.25f);
  backend.failSetAmbientPhase = true;
  p = controller.SetAmbientPhase(handle, 0.5);
  CHECK(!p.ok && p.errorCode == "setAmbientPhase-failed");
  backend.failSetAmbientPhase = false;
  CHECK(!controller.SetAmbientPhase("777", 0.5).ok);
}

void TestVisemes() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  auto model = controller.Load("visemes.vrm", "", false, 0);
  anima::CallArgs args = ArgsWithHandle(model.HandleString());
  args.aa = 0.2;
  args.ih = 0.4;
  args.ou = 0.6;
  args.ee = 0.8;
  args.oh = 1.0;
  auto result = controller.Dispatch("setVisemes", args);
  CHECK(result.ok);
  CHECK((backend.lastVisemes == std::vector<float>{0.2f, 0.4f, 0.6f, 0.8f, 1.0f}));
  CHECK(backend.lastLipSyncId == model.handleId);
  CHECK(backend.lastTextureId == model.textureId);
  args.aa = std::numeric_limits<double>::quiet_NaN();
  args.ih = std::numeric_limits<double>::infinity();
  args.ou = -std::numeric_limits<double>::infinity();
  args.ee = -2.0;
  args.oh = 2.0;
  CHECK(controller.Dispatch("setVisemes", args).ok);
  CHECK((backend.lastVisemes == std::vector<float>{0, 0, 0, 0, 1}));
  backend.failSetVisemes = true;
  result = controller.Dispatch("setVisemes", args);
  CHECK(!result.ok && result.errorCode == "setVisemes-failed");
  CHECK(result.errorMessage == "fake visemes boom");
  args.handle = "missing";
  CHECK(controller.Dispatch("setVisemes", args).errorCode == "invalid-handle");
  args.handle = "9876";
  CHECK(controller.Dispatch("setVisemes", args).errorCode == "invalid-handle");
}

void TestDispatch() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);

  // Unknown method without a handle: handle validation wins.
  anima::CallArgs noHandle;
  auto r = controller.Dispatch("bogus", noHandle);
  CHECK(!r.ok && r.errorCode == "invalid-handle");

  // Unknown method with a malformed handle: still invalid-handle.
  noHandle.handle = "junk";
  r = controller.Dispatch("bogus", noHandle);
  CHECK(!r.ok && r.errorCode == "invalid-handle");
  CHECK(r.errorMessage == "missing or malformed model handle");

  // Unknown method with a well-formed but unknown id: unknown-handle.
  noHandle.handle = "314159";
  r = controller.Dispatch("bogus", noHandle);
  CHECK(!r.ok && r.errorCode == "invalid-handle");
  CHECK(r.errorMessage == "unknown model handle");

  // Unknown method with a live handle: not-implemented.
  auto loaded = controller.Load("d.vrm", "", false, 0);
  CHECK(loaded.ok);
  anima::CallArgs live = ArgsWithHandle(loaded.HandleString());
  r = controller.Dispatch("frobnicate", live);
  CHECK(!r.ok && r.errorCode == "not-implemented");
  CHECK(r.errorMessage == "unknown method");

  // Every known method routes through Dispatch.
  anima::CallArgs load;
  load.path = "via-dispatch.vrm";
  load.hasMaxFps = true;
  load.maxFps = 50;
  auto l = controller.Dispatch("load", load);
  CHECK(l.ok && controller.Find(l.handleId)->maxFps == 50u);

  anima::CallArgs empty;
  auto badLoad = controller.Dispatch("load", empty);
  CHECK(!badLoad.ok && badLoad.errorCode == "invalid-argument");

  anima::CallArgs opts = ArgsWithHandle(l.HandleString());
  opts.optionsJson = "{}";
  CHECK(controller.Dispatch("setOptions", opts).ok);

  anima::CallArgs lip = ArgsWithHandle(l.HandleString());
  lip.weight = 0.3;
  CHECK(controller.Dispatch("setLipSync", lip).ok);

  anima::CallArgs amb = ArgsWithHandle(l.HandleString());
  amb.phase = 0.8;
  CHECK(controller.Dispatch("setAmbientPhase", amb).ok);

  CHECK(controller.Dispatch("dispose", live).ok);
  CHECK(!controller.Dispatch("dispose", live).ok);  // idempotent-safe.
  CHECK(controller.ModelCount() == 1u);             // dispatch-loaded lives.
}

void TestNamedMotions() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  auto loaded = controller.Load("model.vrm", "", false, 0);
  auto args = ArgsWithHandle(loaded.HandleString());
  args.name = "custom-vrma:wave#loop";
  args.assetPath = "/wave.vrma";
  CHECK(controller.Dispatch("loadMotion", args).ok);
  CHECK(backend.motionPath == "/wave.vrma");
  CHECK(backend.lastTextureId == loaded.textureId);
  args.loopMode = -1;
  args.crossfadeSeconds = std::numeric_limits<double>::quiet_NaN();
  args.timeScale = std::numeric_limits<double>::infinity();
  CHECK(controller.Dispatch("playMotion", args).ok);
  CHECK(backend.motionLoop == -1);
  CHECK(backend.motionName == args.name);
  CHECK(backend.motionFade == -1.0f);  // native renderer chooses format default
  CHECK(backend.motionSpeed == 1.0f);
  args.crossfadeSeconds = 0.0;
  args.timeScale = 0.0;
  args.loopMode = 0;
  CHECK(controller.Dispatch("playMotion", args).ok);
  CHECK(backend.motionFade == 0.0f && backend.motionSpeed == 0.0f);
  args.loopMode = 2;
  CHECK(controller.Dispatch("playMotion", args).errorCode == "invalid-argument");
  args.loopMode = 1;
  backend.failMotion = true;
  CHECK(controller.Dispatch("loadMotion", args).errorCode == "loadMotion-failed");
  CHECK(controller.Dispatch("playMotion", args).errorCode == "playMotion-failed");
  CHECK(controller.Dispatch("stopMotion", args).errorCode == "stopMotion-failed");
  backend.failMotion = false;
  args.fadeSeconds = std::numeric_limits<double>::quiet_NaN();
  CHECK(controller.Dispatch("stopMotion", args).ok);
  CHECK(backend.motionFade == 0.3f);
  args.assetPath.clear();
  CHECK(controller.Dispatch("loadMotion", args).errorCode == "invalid-argument");
  args.handle = "unknown";
  CHECK(controller.Dispatch("loadMotion", args).errorCode == "invalid-handle");
  CHECK(controller.Dispatch("playMotion", args).errorCode == "invalid-handle");
  CHECK(controller.Dispatch("stopMotion", args).errorCode == "invalid-handle");
}

void TestPacingState() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  g_now = 2000000;
  auto r = controller.Load("p.vrm", "", true, 60);
  CHECK(r.ok);
  const uint64_t id = r.handleId;
  float dt = -1.0f;
  // Just loaded at t=2000000: an immediate tick is not due at 60 Hz.
  CHECK(!controller.NoteRenderedIfDue(id, 2000000, &dt));
  CHECK(dt == -1.0f);  // untouched when skipped.
  CHECK(!controller.NoteRenderedIfDue(9999, 3000000, &dt));  // unknown id.
  // After one interval the frame renders and stamps the clock.
  CHECK(controller.NoteRenderedIfDue(id, 2000000 + 16666, &dt));
  CHECK(dt > 0.016f && dt < 0.018f);
  CHECK(controller.Find(id)->lastRenderUs == 2000000 + 16666);
  // Back-to-back tick skips again.
  CHECK(!controller.NoteRenderedIfDue(id, 2000000 + 16667, nullptr));
  // Null dt out-param is safe.
  CHECK(controller.NoteRenderedIfDue(id, 2000000 + 16666 * 2, nullptr));

  // Default-cadence model: 30 Hz pacing from its load timestamp.
  auto d = controller.Load("q.vrm", "", false, 0);
  CHECK(d.ok);
  CHECK(!controller.NoteRenderedIfDue(d.handleId, 2000000 + 10000, nullptr));
  CHECK(controller.NoteRenderedIfDue(d.handleId, 2000000 + 33333, nullptr));
}

void TestShutdown() {
  FakeBackend backend;
  anima::PluginController controller(&backend, TestClock);
  // Empty shutdown is a no-op.
  controller.Shutdown();
  CHECK(controller.ModelCount() == 0u && backend.disposeCalls == 0);

  auto a = controller.Load("s1.vrm", "", false, 0);
  auto b = controller.Load("s2.vrm", "", false, 0);
  CHECK(a.ok && b.ok);
  controller.Shutdown();
  CHECK(controller.ModelCount() == 0u);
  CHECK(backend.disposeCalls == 2);
  CHECK(backend.disposedIds[0] == a.handleId);
  CHECK(backend.disposedIds[1] == b.handleId);
  // Post-shutdown handles are unknown; double shutdown is safe.
  CHECK(!controller.Dispose(a.HandleString()).ok);
  controller.Shutdown();
  CHECK(backend.disposeCalls == 2);
}

}  // namespace

int main() {
  TestKindParsing();
  TestMaxFpsClamp();
  TestPacingMath();
  TestHandleParsing();
  TestIsAvailable();
  TestLoad();
  TestMultiModelLifecycle();
  TestDoubleDispose();
  TestSetOptions();
  TestSinks();
  TestVisemes();
  TestNamedMotions();
  TestDispatch();
  TestPacingState();
  TestShutdown();
  std::printf("controller tests: %d checks, %d failures\n", g_checks,
              g_failures);
  return g_failures == 0 ? 0 : 1;
}
