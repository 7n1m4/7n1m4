// SPDX-License-Identifier: MIT
//
// Standalone C++17 integration test for the anima render plugin controller.
//
// Covers: multi-instance/multi-view interleaving, repeated load/unload
// cycles, texture resize/recreate edge cases (0x0, tiny, huge), rapid cue
// bursts before/after dispose, error-state recovery, and clean teardown with
// zero leaks.
//
// Build & run (from the repository root):
//   g++ -std=c++17 -Wall -Wextra -Werror -I packages/flutter_anima_render/linux
//   packages/flutter_anima_render/linux/plugin_controller.cc
//   packages/flutter_anima_render/linux/test/int_030_plugin_lifecycle_integration_test.cc
//   -o /tmp/int_030_test && /tmp/int_030_test

#include "../plugin_controller.h"

#include <cstdint>
#include <cstdio>
#include <map>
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

// --- Deterministic in-memory fake backend ----------------------------------

class IntegrationBackend : public anima::IRenderBackend {
 public:
  bool available = true;
  bool failLoad = false;
  bool failSetOptions = false;
  bool failSetLipSync = false;
  bool failSetEmotion = false;
  bool failSetAmbientPhase = false;
  std::string loadError = "backend load failure";
  std::string optionsError = "backend options failure";
  std::string lipSyncError = "backend lipsync failure";
  std::string emotionError = "backend emotion failure";
  std::string phaseError = "backend phase failure";

  int disposeCalls = 0;
  std::vector<uint64_t> disposedIds;
  std::vector<std::string> loadedPaths;
  std::vector<std::string> loadedSizes;
  std::vector<uint64_t> setOptionsIds;
  std::vector<uint64_t> lipSyncIds;
  std::vector<float> lipSyncWeights;
  std::vector<uint64_t> emotionIds;
  std::vector<std::string> emotionTags;
  std::vector<uint64_t> phaseIds;

  std::map<uint32_t, std::string> textureSize;
  std::set<uint32_t> liveTextures;

  uint64_t nextId = 1;
  uint32_t nextTexture = 100;

  bool IsAvailable() override { return available; }

  bool Load(const std::string& path, const std::string& optionsJson,
            uint64_t* outId, uint32_t* outTextureId,
            std::vector<uint32_t>* outPages, std::string* outError) override {
    loadedPaths.push_back(path);
    loadedSizes.push_back(optionsJson);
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
    textureSize[tex] = optionsJson;
    textureSize[tex + 1] = optionsJson;
    liveTextures.insert(tex);
    liveTextures.insert(tex + 1);
    return true;
  }

  bool SetOptions(uint64_t id, uint32_t textureId,
                  const std::string& optionsJson,
                  std::string* outError) override {
    (void)textureId;
    (void)optionsJson;
    setOptionsIds.push_back(id);
    if (failSetOptions) {
      if (outError != nullptr) *outError = optionsError;
      return false;
    }
    return true;
  }

  bool SetLipSync(uint64_t id, uint32_t textureId, float weight,
                  std::string* outError) override {
    (void)textureId;
    lipSyncIds.push_back(id);
    lipSyncWeights.push_back(weight);
    if (failSetLipSync) {
      if (outError != nullptr) *outError = lipSyncError;
      return false;
    }
    return true;
  }

  bool SetVisemes(uint64_t id, uint32_t textureId, float aa, float ih,
                  float ou, float ee, float oh, std::string* outError) override {
    (void)id;
    (void)textureId;
    (void)aa;
    (void)ih;
    (void)ou;
    (void)ee;
    (void)oh;
    (void)outError;
    return true;
  }

  bool SetEmotion(uint64_t id, uint32_t textureId, const std::string& tag,
                  const std::string& kind, float intensity, uint64_t seq,
                  int64_t tsMs, std::string* outError) override {
    (void)textureId;
    (void)kind;
    (void)intensity;
    (void)seq;
    (void)tsMs;
    emotionIds.push_back(id);
    emotionTags.push_back(tag);
    if (failSetEmotion) {
      if (outError != nullptr) *outError = emotionError;
      return false;
    }
    return true;
  }

  bool SetAmbientPhase(uint64_t id, uint32_t textureId, float phase,
                       std::string* outError) override {
    (void)textureId;
    (void)phase;
    phaseIds.push_back(id);
    if (failSetAmbientPhase) {
      if (outError != nullptr) *outError = phaseError;
      return false;
    }
    return true;
  }

  bool LoadMotion(uint64_t id, uint32_t textureId, const std::string& name,
                  const std::string& assetPath, std::string* error) override {
    (void)id;
    (void)textureId;
    (void)name;
    (void)assetPath;
    (void)error;
    return true;
  }

  bool PlayMotion(uint64_t id, uint32_t textureId, const std::string& name,
                  int32_t loop, float fade, float speed,
                  std::string* error) override {
    (void)id;
    (void)textureId;
    (void)name;
    (void)loop;
    (void)fade;
    (void)speed;
    (void)error;
    return true;
  }

  bool StopMotion(uint64_t id, uint32_t textureId, float fade,
                  std::string* error) override {
    (void)id;
    (void)textureId;
    (void)fade;
    (void)error;
    return true;
  }

  void Dispose(uint64_t id, uint32_t textureId) override {
    ++disposeCalls;
    disposedIds.push_back(id);
    liveTextures.erase(textureId);
    liveTextures.erase(textureId + 1);
  }

  bool TextureAlive(uint32_t tex) const {
    return liveTextures.find(tex) != liveTextures.end();
  }

  size_t LiveTextureCount() const { return liveTextures.size(); }
};

int64_t g_now = 1000000;
int64_t IntegrationClock() { return g_now; }


// --- Test 1: Multi-instance / multi-view interleaving ----------------------

void TestMultiViewInterleaving() {
  IntegrationBackend backendA;
  IntegrationBackend backendB;
  anima::PluginController viewA(&backendA, IntegrationClock);
  anima::PluginController viewB(&backendB, IntegrationClock);

  // One model per view, separate backends => isolated identity spaces.
  auto a1 = viewA.Load("viewA/model.vrm", "{\"size\":\"512x512\"}", false, 0);
  auto b1 = viewB.Load("viewB/model.vrm", "{\"size\":\"1024x1024\"}", false, 0);
  CHECK(a1.ok && b1.ok);
  // Separate backends mint independent identity spaces; same ids are expected
  // because each backend has its own counter. What matters is call isolation.
  CHECK(viewA.ModelCount() == 1u);
  CHECK(viewB.ModelCount() == 1u);

  // Interleave cues across views.
  CHECK(viewA.SetLipSync(a1.HandleString(), 0.5).ok);
  CHECK(viewB.SetLipSync(b1.HandleString(), 0.75).ok);
  CHECK(viewA.SetAmbientPhase(a1.HandleString(), 0.25).ok);
  CHECK(viewB.SetEmotion(b1.HandleString(), "joy", "expression", 0.9, 1, 1000)
            .ok);

  // Backend isolation: each backend only saw its own view's calls.
  CHECK(backendA.lipSyncIds.size() == 1u);
  CHECK(backendA.lipSyncWeights[0] == 0.5f);
  CHECK(backendB.lipSyncIds.size() == 1u);
  CHECK(backendB.lipSyncWeights[0] == 0.75f);
  CHECK(backendA.phaseIds.size() == 1u);
  CHECK(backendB.emotionIds.size() == 1u);
  CHECK(backendB.emotionTags[0] == "joy");

  // Dispose viewA's model; viewB untouched.
  CHECK(viewA.Dispose(a1.HandleString()).ok);
  CHECK(viewA.ModelCount() == 0u);
  CHECK(viewB.ModelCount() == 1u);
  CHECK(backendA.disposeCalls == 1);
  CHECK(backendB.disposeCalls == 0);

  // Load a replacement into viewA; handle must be fresh.
  auto a2 = viewA.Load("viewA/model2.vrm", "{\"size\":\"256x256\"}", false, 0);
  CHECK(a2.ok);
  CHECK(a2.handleId != a1.handleId);
  CHECK(viewA.ModelCount() == 1u);

  // Shutdown both views; all live entries released.
  viewA.Shutdown();
  viewB.Shutdown();
  CHECK(viewA.ModelCount() == 0u);
  CHECK(viewB.ModelCount() == 0u);
  CHECK(backendA.disposeCalls == 2);   // a1 dispose + a2 shutdown
  CHECK(backendB.disposeCalls == 1);   // b1 shutdown
  CHECK(backendA.LiveTextureCount() == 0u);
  CHECK(backendB.LiveTextureCount() == 0u);

  // Post-shutdown handles are unknown.
  CHECK(!viewA.Dispose(a2.HandleString()).ok);
  CHECK(!viewB.Dispose(b1.HandleString()).ok);
}

// --- Test 2: Repeated load/unload cycles ----------------------------------

void TestRepeatedLoadUnloadCycles() {
  IntegrationBackend backend;
  anima::PluginController controller(&backend, IntegrationClock);

  constexpr int kCycles = 5;
  std::vector<std::string> handles;
  handles.reserve(kCycles);

  for (int i = 0; i < kCycles; ++i) {
    auto r = controller.Load("cycle.vrm", "{\"size\":\"512x512\"}", false, 0);
    CHECK(r.ok);
    handles.push_back(r.HandleString());
    CHECK(controller.ModelCount() == static_cast<size_t>(i + 1));
  }

  // Handles must all be distinct (fresh identity each load).
  for (size_t i = 0; i < handles.size(); ++i) {
    for (size_t j = i + 1; j < handles.size(); ++j) {
      CHECK(handles[i] != handles[j]);
    }
  }

  // Unload in reverse order.
  for (int i = kCycles - 1; i >= 0; --i) {
    CHECK(controller.Dispose(handles[i]).ok);
    CHECK(controller.ModelCount() == static_cast<size_t>(i));
  }
  CHECK(backend.disposeCalls == kCycles);
  CHECK(controller.ModelCount() == 0u);
  CHECK(backend.LiveTextureCount() == 0u);

  // After full unload, all handles are invalid; no extra disposes.
  for (const auto& h : handles) {
    CHECK(!controller.Dispose(h).ok);
  }
  CHECK(backend.disposeCalls == kCycles);

  // Reload after full teardown still works.
  auto fresh = controller.Load("fresh.vrm", "{}", false, 0);
  CHECK(fresh.ok);
  CHECK(controller.ModelCount() == 1u);
  controller.Shutdown();
  CHECK(controller.ModelCount() == 0u);
  CHECK(backend.disposeCalls == kCycles + 1);
  CHECK(backend.LiveTextureCount() == 0u);
}

// --- Test 3: Texture resize/recreate edge cases ---------------------------

void TestTextureResizeRecreate() {
  IntegrationBackend backend;
  anima::PluginController controller(&backend, IntegrationClock);

  constexpr int kSizeCount = 3;
  const char* sizes[kSizeCount] = {"0x0", "1x1", "8192x8192"};
  std::vector<uint64_t> ids;
  std::vector<uint32_t> textures;

  // Load one model per size; each load recreates fresh textures.
  for (int i = 0; i < kSizeCount; ++i) {
    std::string options = "{\"size\":\"" + std::string(sizes[i]) + "\"}";
    auto r = controller.Load("resize.vrm", options, false, 0);
    CHECK(r.ok);
    ids.push_back(r.handleId);
    textures.push_back(r.textureId);
    CHECK(backend.textureSize[r.textureId] == options);
    CHECK(controller.Find(r.handleId) != nullptr);
  }

  // Handles and textures must all be distinct (recreate, not reuse).
  for (int i = 0; i < kSizeCount; ++i) {
    for (int j = i + 1; j < kSizeCount; ++j) {
      CHECK(ids[i] != ids[j]);
      CHECK(textures[i] != textures[j]);
    }
  }
  CHECK(controller.ModelCount() == static_cast<size_t>(kSizeCount));
  CHECK(backend.LiveTextureCount() == static_cast<size_t>(kSizeCount * 2));

  // Dispose the "tiny" (middle) model; its textures released, others intact.
  CHECK(controller.Dispose(std::to_string(ids[1])).ok);
  CHECK(!backend.TextureAlive(textures[1]));
  CHECK(!backend.TextureAlive(textures[1] + 1));
  CHECK(backend.TextureAlive(textures[0]));
  CHECK(backend.TextureAlive(textures[2]));
  CHECK(controller.ModelCount() == static_cast<size_t>(kSizeCount - 1));

  // Reload at the same "tiny" size: brand-new texture ids.
  auto reloaded = controller.Load("resize.vrm", "{\"size\":\"1x1\"}", false, 0);
  CHECK(reloaded.ok);
  CHECK(reloaded.textureId != textures[1]);
  CHECK(backend.TextureAlive(reloaded.textureId));
  CHECK(controller.ModelCount() == static_cast<size_t>(kSizeCount));

  // Shutdown releases every remaining texture.
  controller.Shutdown();
  CHECK(controller.ModelCount() == 0u);
  CHECK(backend.LiveTextureCount() == 0u);
  CHECK(backend.disposeCalls == 1 + kSizeCount);
}

// --- Test 4: Rapid cue bursts before/after dispose ------------------------

void TestCueBurstBeforeAfterDispose() {
  IntegrationBackend backend;
  anima::PluginController controller(&backend, IntegrationClock);

  constexpr int kModels = 4;
  std::string handles[kModels];
  for (int i = 0; i < kModels; ++i) {
    auto r = controller.Load("burst.vrm", "{}", false, 0);
    CHECK(r.ok);
    handles[i] = r.HandleString();
  }

  // Rapid cue burst: interleave lip-sync, emotion, phase across all models.
  for (int i = 0; i < kModels; ++i) {
    CHECK(controller.SetLipSync(handles[i], 0.25f * (i + 1)).ok);
    CHECK(controller.SetEmotion(handles[i], "tag" + std::to_string(i),
                                "expression", 0.5, static_cast<uint64_t>(i),
                                1000 + i)
              .ok);
    CHECK(controller.SetAmbientPhase(handles[i], 0.1 * (i + 1)).ok);
  }
  CHECK(backend.lipSyncIds.size() == static_cast<size_t>(kModels));
  CHECK(backend.emotionIds.size() == static_cast<size_t>(kModels));
  CHECK(backend.phaseIds.size() == static_cast<size_t>(kModels));

  // Dispose two models; cues against them must now fail.
  CHECK(controller.Dispose(handles[0]).ok);
  CHECK(controller.Dispose(handles[2]).ok);
  CHECK(!controller.SetLipSync(handles[0], 0.5).ok);
  CHECK(controller.SetLipSync(handles[0], 0.5).errorCode == "invalid-handle");
  CHECK(!controller.SetEmotion(handles[0], "x", "y", 0.5, 0, 0).ok);
  CHECK(controller.SetEmotion(handles[0], "x", "y", 0.5, 0, 0).errorCode ==
        "invalid-handle");
  CHECK(!controller.SetAmbientPhase(handles[0], 0.5).ok);
  CHECK(controller.SetAmbientPhase(handles[0], 0.5).errorCode ==
        "invalid-handle");
  CHECK(!controller.SetLipSync(handles[2], 0.5).ok);
  CHECK(controller.SetLipSync(handles[2], 0.5).errorCode == "invalid-handle");

  // Undisposed models still accept cues.
  CHECK(controller.SetLipSync(handles[1], 0.9).ok);
  CHECK(controller.SetAmbientPhase(handles[3], 0.7).ok);

  // Backend recorded the burst cues plus the two post-dispose successes.
  CHECK(backend.lipSyncIds.size() == static_cast<size_t>(kModels + 1));
  CHECK(backend.emotionIds.size() == static_cast<size_t>(kModels));
  CHECK(backend.phaseIds.size() == static_cast<size_t>(kModels + 1));
  CHECK(controller.ModelCount() == static_cast<size_t>(kModels - 2));

  // Teardown.
  controller.Shutdown();
  CHECK(controller.ModelCount() == 0u);
  CHECK(backend.LiveTextureCount() == 0u);
}

// --- Test 5: Error-state recovery ----------------------------------------

void TestErrorStateRecovery() {
  IntegrationBackend backend;
  anima::PluginController controller(&backend, IntegrationClock);

  // Load failure: backend reports failure, controller returns load-failed.
  backend.failLoad = true;
  auto r = controller.Load("bad.vrm", "{}", false, 0);
  CHECK(!r.ok);
  CHECK(r.errorCode == "load-failed");
  CHECK(r.errorMessage == "backend load failure");
  CHECK(controller.ModelCount() == 0u);

  // Recover: backend no longer fails; load succeeds.
  backend.failLoad = false;
  auto okLoad = controller.Load("good.vrm", "{}", false, 0);
  CHECK(okLoad.ok);
  CHECK(controller.ModelCount() == 1u);
  const std::string handle = okLoad.HandleString();

  // setOptions failure, then recovery.
  backend.failSetOptions = true;
  auto o = controller.SetOptions(handle, "{}", false, 0);
  CHECK(!o.ok);
  CHECK(o.errorCode == "setOptions-failed");
  CHECK(o.errorMessage == "backend options failure");
  backend.failSetOptions = false;
  o = controller.SetOptions(handle, "{\"k\":1}", false, 0);
  CHECK(o.ok);

  // Lip-sync failure, then recovery.
  backend.failSetLipSync = true;
  auto l = controller.SetLipSync(handle, 0.5);
  CHECK(!l.ok);
  CHECK(l.errorCode == "setLipSync-failed");
  backend.failSetLipSync = false;
  l = controller.SetLipSync(handle, 0.5);
  CHECK(l.ok);

  // Emotion failure, then recovery.
  backend.failSetEmotion = true;
  auto e = controller.SetEmotion(handle, "sad", "expression", 0.3, 0, 0);
  CHECK(!e.ok);
  CHECK(e.errorCode == "setEmotion-failed");
  backend.failSetEmotion = false;
  e = controller.SetEmotion(handle, "sad", "expression", 0.3, 0, 0);
  CHECK(e.ok);

  // Ambient phase failure, then recovery.
  backend.failSetAmbientPhase = true;
  auto p = controller.SetAmbientPhase(handle, 0.5);
  CHECK(!p.ok);
  CHECK(p.errorCode == "setAmbientPhase-failed");
  backend.failSetAmbientPhase = false;
  p = controller.SetAmbientPhase(handle, 0.5);
  CHECK(p.ok);

  // Model still healthy after all errors; clean dispose + shutdown.
  CHECK(controller.Dispose(handle).ok);
  CHECK(controller.ModelCount() == 0u);
  CHECK(backend.LiveTextureCount() == 0u);
}

// --- Test 6: Clean teardown with zero leaks ------------------------------

void TestCleanTeardownZeroLeaks() {
  IntegrationBackend backend;
  anima::PluginController controller(&backend, IntegrationClock);

  constexpr int kLoads = 7;
  std::string handles[kLoads];
  for (int i = 0; i < kLoads; ++i) {
    auto r = controller.Load("leak.vrm", "{}", false, 0);
    CHECK(r.ok);
    handles[i] = r.HandleString();
  }
  CHECK(controller.ModelCount() == static_cast<size_t>(kLoads));
  CHECK(backend.LiveTextureCount() == static_cast<size_t>(kLoads * 2));

  // Dispose half individually (even indices).
  const int disposedIndividually = (kLoads + 1) / 2;
  for (int i = 0; i < kLoads; i += 2) {
    CHECK(controller.Dispose(handles[i]).ok);
  }
  CHECK(controller.ModelCount() ==
        static_cast<size_t>(kLoads - disposedIndividually));
  CHECK(backend.disposeCalls == disposedIndividually);

  // Shutdown releases the rest; zero textures left behind.
  controller.Shutdown();
  CHECK(controller.ModelCount() == 0u);
  CHECK(backend.disposeCalls == kLoads);
  CHECK(backend.LiveTextureCount() == 0u);

  // Double shutdown is safe and disposes nothing extra.
  controller.Shutdown();
  CHECK(controller.ModelCount() == 0u);
  CHECK(backend.disposeCalls == kLoads);
  CHECK(backend.LiveTextureCount() == 0u);

  // All handles invalid after teardown; no extra disposes.
  for (int i = 0; i < kLoads; ++i) {
    CHECK(!controller.Dispose(handles[i]).ok);
  }
  CHECK(backend.disposeCalls == kLoads);
}

}  // namespace

int main() {
  TestMultiViewInterleaving();
  TestRepeatedLoadUnloadCycles();
  TestTextureResizeRecreate();
  TestCueBurstBeforeAfterDispose();
  TestErrorStateRecovery();
  TestCleanTeardownZeroLeaks();
  std::printf("integration lifecycle tests: %d checks, %d failures\n", g_checks,
              g_failures);
  return g_failures == 0 ? 0 : 1;
}
