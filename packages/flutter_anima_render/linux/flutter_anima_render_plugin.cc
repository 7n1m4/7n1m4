// SPDX-License-Identifier: MIT

#include "include/flutter_anima_render/flutter_anima_render_plugin.h"

#include <flutter_linux/flutter_linux.h>

#include <algorithm>
#include <cstdint>
#include <cstring>
#include <map>
#include <memory>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "plugin_controller.h"
#include "render_contract.h"

// One platform texture: an FlPixelBufferTexture the render thread refills from
// the native RGBA8 page, plus the id the platform minted for it. The id is
// owned by this plugin's registry; Dart only ever sees the integer.
struct PlatformTexture {
  FlPixelBufferTexture* texture = nullptr;
  int64_t id = -1;
  uint32_t width = 0;
  uint32_t height = 0;
  std::vector<uint8_t> pixels;
};

struct FlutterAnimaRenderPlugin;

// One registered model kind: the pure controller (handle registry, pacing,
// dispatch) over a backend adapter that drives the frozen C ABI, plus the
// GTK-owned platform textures keyed by the same handle ids and the method
// channel. Handle ids are minted per backend, so models are scoped per entry
// to avoid collisions across kinds.
struct KindEntry {
  FlutterAnimaRenderPlugin* plugin = nullptr;
  airi_render_backend* backend = nullptr;
  FlMethodChannel* channel = nullptr;
  std::unique_ptr<anima::IRenderBackend> adapter;
  std::unique_ptr<anima::PluginController> controller;
  // Staging area for textures minted while a load is in flight; moved into
  // `platform_textures[handle]` when the native load succeeds.
  bool loading = false;
  std::vector<PlatformTexture*> loading_textures;
  std::string loading_path;
  std::map<uint64_t, std::vector<PlatformTexture*>> platform_textures;
  std::set<uint64_t> cpu_less_warned;
};

struct FlutterAnimaRenderPlugin {
  GObject parent_instance;

  FlPluginRegistrar* registrar = nullptr;
  FlTextureRegistrar* texture_registrar = nullptr;
  std::vector<std::unique_ptr<KindEntry>> kinds;
  guint frame_timer = 0;
};

typedef struct _FlutterAnimaRenderPluginClass {
  GObjectClass parent_class;
} FlutterAnimaRenderPluginClass;

#define FLUTTER_ANIMA_RENDER_PLUGIN(obj) \
  (G_TYPE_CHECK_INSTANCE_CAST((obj), flutter_anima_render_plugin_get_type(), \
                              FlutterAnimaRenderPlugin))

G_DEFINE_TYPE(FlutterAnimaRenderPlugin, flutter_anima_render_plugin,
              G_TYPE_OBJECT)

static GType platform_texture_get_type(void);
static gboolean pump_frames(gpointer user_data);

// --- Backend adapter: IRenderBackend over the frozen C ABI ------------------
//
// GTK/GLib live here (texture registrar, load-progress events); the pure
// controller behind this interface never sees them.

class AiriBackendAdapter : public anima::IRenderBackend {
 public:
  explicit AiriBackendAdapter(KindEntry* entry) : entry_(entry) {}

  bool IsAvailable() override {
    return entry_ != nullptr && entry_->backend != nullptr &&
           airi_render_is_available(entry_->backend) != 0;
  }

  bool Load(const std::string& path, const std::string& optionsJson,
            uint64_t* outId, uint32_t* outTextureId,
            std::vector<uint32_t>* outPages,
            std::string* outError) override;

  bool SetOptions(uint64_t id, uint32_t textureId,
                  const std::string& optionsJson,
                  std::string* outError) override {
    airi_render_handle handle{id, textureId};
    if (airi_render_set_options(entry_->backend, handle,
                                optionsJson.c_str()) != 0) {
      if (outError != nullptr) *outError = LastError();
      return false;
    }
    return true;
  }

  bool SetLipSync(uint64_t id, uint32_t textureId, float weight,
                  std::string* outError) override {
    airi_render_handle handle{id, textureId};
    if (airi_render_set_lip_sync(entry_->backend, handle, weight) != 0) {
      if (outError != nullptr) *outError = LastError();
      return false;
    }
    return true;
  }

  bool SetVisemes(uint64_t id, uint32_t textureId, float aa, float ih,
                  float ou, float ee, float oh, std::string* outError) override {
    airi_render_handle handle{id, textureId};
    if (airi_render_set_visemes(entry_->backend, handle, aa, ih, ou, ee, oh) != 0) {
      if (outError != nullptr) *outError = LastError();
      return false;
    }
    return true;
  }

  bool LoadMotion(uint64_t id, uint32_t textureId, const std::string& name,
                  const std::string& path, std::string* outError) override {
    if (airi_render_load_motion(entry_->backend, {id, textureId}, name.c_str(), path.c_str()) != 0) {
      if (outError != nullptr) *outError = LastError();
      return false;
    }
    return true;
  }

  bool PlayMotion(uint64_t id, uint32_t textureId, const std::string& name,
                  int32_t loopMode, float crossfadeSeconds, float timeScale,
                  std::string* outError) override {
    if (airi_render_play_motion(entry_->backend, {id, textureId}, name.c_str(), loopMode,
                               crossfadeSeconds, timeScale) != 0) {
      if (outError != nullptr) *outError = LastError();
      return false;
    }
    return true;
  }

  bool StopMotion(uint64_t id, uint32_t textureId, float fadeSeconds,
                  std::string* outError) override {
    if (airi_render_stop_motion(entry_->backend, {id, textureId}, fadeSeconds) != 0) {
      if (outError != nullptr) *outError = LastError();
      return false;
    }
    return true;
  }

  bool SetEmotion(uint64_t id, uint32_t textureId, const std::string& tag,
                  const std::string& kind, float intensity, uint64_t seq,
                  int64_t tsMs, std::string* outError) override {
    airi_render_handle handle{id, textureId};
    if (airi_render_set_emotion(entry_->backend, handle, tag.c_str(),
                                kind.c_str(), intensity, seq, tsMs) != 0) {
      if (outError != nullptr) *outError = LastError();
      return false;
    }
    return true;
  }

  bool SetAmbientPhase(uint64_t id, uint32_t textureId, float phase,
                       std::string* outError) override {
    airi_render_handle handle{id, textureId};
    if (airi_render_set_ambient_phase(entry_->backend, handle, phase) != 0) {
      if (outError != nullptr) *outError = LastError();
      return false;
    }
    return true;
  }

  void Dispose(uint64_t id, uint32_t textureId) override {
    if (entry_ == nullptr || entry_->backend == nullptr) return;
    airi_render_handle handle{id, textureId};
    // The native driver releases each minted id first: its callback finds
    // the still-live platform texture and unregisters it.
    airi_render_dispose(entry_->backend, handle);
    auto it = entry_->platform_textures.find(id);
    if (it == entry_->platform_textures.end()) return;
    // Clean up any leftovers (e.g. ids that never registered) for the model.
    while (!it->second.empty()) {
      ReleasePlatformTexture(entry_->plugin, it->second,
                             it->second.back());
    }
    entry_->platform_textures.erase(it);
    entry_->cpu_less_warned.erase(id);
  }

  static void ReleasePlatformTexture(FlutterAnimaRenderPlugin* self,
                                     std::vector<PlatformTexture*>& textures,
                                     PlatformTexture* platform);

 private:
  std::string LastError() const {
    const char* reason = airi_render_last_error(entry_->backend);
    return reason != nullptr ? reason : "";
  }

  KindEntry* entry_;
};

// --- Texture registry the frozen C ABI calls back into --------------------
//
// The frozen ABI is given the per-kind `KindEntry*` as its `ctx`; the
// plugin pointer is reached through it. Every texture minted for a kind is
// owned by that kind's GTK texture table (keyed by the controller's handle
// ids); the controller record mirrors the integer ids.

static KindEntry* kind_entry_from_ctx(void* ctx) {
  return static_cast<KindEntry*>(ctx);
}

static void emit_load_progress(KindEntry* entry, const char* stage,
                               const char* detail) {
  if (entry == nullptr || entry->channel == nullptr ||
      entry->loading_path.empty()) {
    return;
  }
  g_autoptr(FlValue) args = fl_value_new_map();
  fl_value_set_string_take(args, "path",
                           fl_value_new_string(entry->loading_path.c_str()));
  fl_value_set_string_take(args, "stage", fl_value_new_string(stage));
  fl_value_set_string_take(args, "detail",
                           fl_value_new_string(detail != nullptr ? detail : ""));
  fl_method_channel_invoke_method(entry->channel, "onLoadProgress", args,
                                  nullptr, nullptr, nullptr);
}

static uint32_t platform_register_texture(void* ctx, uint32_t width,
                                          uint32_t height) {
  auto* entry = kind_entry_from_ctx(ctx);
  auto* self = entry != nullptr ? entry->plugin : nullptr;
  if (self == nullptr || self->texture_registrar == nullptr) {
    return AIRI_RENDER_NO_TEXTURE;
  }
  auto* platform = new PlatformTexture();
  platform->texture = static_cast<FlPixelBufferTexture*>(
      g_object_new(platform_texture_get_type(), nullptr));
  platform->width = width;
  platform->height = height;
  platform->pixels.assign(static_cast<size_t>(width) * height * 4, 0);
  g_object_set_data(G_OBJECT(platform->texture), "anima-plugin", self);
  if (!fl_texture_registrar_register_texture(
          self->texture_registrar, FL_TEXTURE(platform->texture))) {
    platform->id = -1;
  } else {
    platform->id = fl_texture_get_id(FL_TEXTURE(platform->texture));
  }
  if (entry->loading) {
    entry->loading_textures.push_back(platform);
    const std::string size = std::to_string(width) + "x" +
                             std::to_string(height);
    emit_load_progress(entry, "texture", size.c_str());
  } else {
    // A texture minted outside a load (there is none today) is owned by the
    // plugin and released with it.
    g_object_unref(platform->texture);
    delete platform;
  }
  return platform->id < 0 ? AIRI_RENDER_NO_TEXTURE
                          : static_cast<uint32_t>(platform->id);
}

// Release one platform texture owned by either an in-flight load (the
// backend calls `release_texture` before `airi_render_load` returns) or a
// fully loaded model. Registration failures have id -1 and are destroyed
// locally; they cannot be looked up by id.
void AiriBackendAdapter::ReleasePlatformTexture(
    FlutterAnimaRenderPlugin* self, std::vector<PlatformTexture*>& textures,
    PlatformTexture* platform) {
  auto it = std::find(textures.begin(), textures.end(), platform);
  if (it == textures.end()) return;
  if (platform->id >= 0 && self != nullptr &&
      self->texture_registrar != nullptr) {
    fl_texture_registrar_unregister_texture(
        self->texture_registrar, FL_TEXTURE(platform->texture));
  }
  g_object_unref(platform->texture);
  delete platform;
  textures.erase(it);
}

static void release_all_textures(FlutterAnimaRenderPlugin* self,
                                 std::vector<PlatformTexture*>& textures) {
  while (!textures.empty()) {
    AiriBackendAdapter::ReleasePlatformTexture(self, textures,
                                               textures.back());
  }
}

static void platform_release_texture(void* ctx, uint32_t texture_id) {
  auto* entry = kind_entry_from_ctx(ctx);
  if (entry == nullptr) return;
  auto* self = entry->plugin;
  if (self == nullptr) return;
  for (auto* platform : entry->loading_textures) {
    if (platform->id != static_cast<int64_t>(texture_id)) continue;
    AiriBackendAdapter::ReleasePlatformTexture(self, entry->loading_textures,
                                               platform);
    return;
  }
  for (auto& model_entry : entry->platform_textures) {
    for (auto* platform : model_entry.second) {
      if (platform->id != static_cast<int64_t>(texture_id)) continue;
      AiriBackendAdapter::ReleasePlatformTexture(self, model_entry.second,
                                                 platform);
      return;
    }
  }
  // A release for a texture this plugin already forgot is not an error: the
  // frozen contract is idempotent on dispose.
}

bool AiriBackendAdapter::Load(const std::string& path,
                              const std::string& optionsJson, uint64_t* outId,
                              uint32_t* outTextureId,
                              std::vector<uint32_t>* outPages,
                              std::string* outError) {
  entry_->loading = true;
  entry_->loading_path = path;
  emit_load_progress(entry_, "begin", "");
  airi_render_handle handle = {0, AIRI_RENDER_NO_TEXTURE};
  const int rc = airi_render_load_with_options(
      entry_->backend, path.c_str(),
      optionsJson.empty() ? nullptr : optionsJson.c_str(), &handle);
  entry_->loading = false;
  if (rc != 0) {
    // The backend has finished releasing the native pages; tear down any
    // platform textures (including failed registrations) still owned by
    // the in-flight load before dropping it.
    release_all_textures(entry_->plugin, entry_->loading_textures);
    entry_->loading_textures.clear();
    emit_load_progress(entry_, "failed", "");
    entry_->loading_path.clear();
    if (outError != nullptr) *outError = LastError();
    return false;
  }
  emit_load_progress(entry_, "loaded", "");
  entry_->loading_path.clear();
  auto& textures = entry_->platform_textures[handle.id];
  textures = std::move(entry_->loading_textures);
  entry_->loading_textures.clear();
  if (outId != nullptr) *outId = handle.id;
  if (outTextureId != nullptr) *outTextureId = handle.texture_id;
  if (outPages != nullptr) {
    outPages->clear();
    for (const auto* platform : textures) {
      outPages->push_back(platform->id < 0
                               ? AIRI_RENDER_NO_TEXTURE
                               : static_cast<uint32_t>(platform->id));
    }
  }
  return true;
}

// Copy the native page bytes for one texture index into the platform buffer.
// The frozen ABI reports every page (base colours, then shaded output) as
// tightly packed RGBA8; the C++ backend owns the pixel lifetime, so the copy
// is complete before it returns.
static bool fill_texture_page(KindEntry* entry, airi_render_handle handle,
                              std::vector<PlatformTexture*>& textures,
                              size_t page_index) {
  auto* backend = entry->backend;
  if (backend == nullptr) return false;
  size_t page_count = 0;
  if (airi_render_pages(backend, handle, nullptr, 0, &page_count) != 0 ||
      page_count != textures.size() || page_index >= page_count) {
    return false;
  }
  std::vector<airi_render_page> buffer(page_count);
  if (airi_render_pages(backend, handle, buffer.data(), buffer.size(),
                        &page_count) != 0 || page_count != buffer.size()) {
    return false;
  }
  const airi_render_page& page = buffer[page_index];
  PlatformTexture* texture = textures[page_index];
  const size_t bytes = static_cast<size_t>(page.width) * page.height * 4;
  if (page.pixels == nullptr || page.pixels_len < bytes || bytes == 0 ||
      texture->pixels.size() != bytes) {
    return false;
  }
  std::memcpy(texture->pixels.data(), page.pixels, bytes);
  return true;
}

static gboolean copy_pixels(FlPixelBufferTexture* texture,
                            const uint8_t** out_buffer, uint32_t* width,
                            uint32_t* height, GError** error) {
  auto* self = static_cast<FlutterAnimaRenderPlugin*>(
      g_object_get_data(G_OBJECT(texture), "anima-plugin"));
  if (self == nullptr) {
    g_set_error(error, 1, 1, "texture has no owning plugin");
    return FALSE;
  }
  for (const auto& kind_entry : self->kinds) {
    for (auto& entry : kind_entry->platform_textures) {
      for (auto* platform : entry.second) {
        if (platform->texture != texture) continue;
        *out_buffer = platform->pixels.data();
        *width = platform->width;
        *height = platform->height;
        return TRUE;
      }
    }
  }
  g_set_error(error, 1, 1, "texture is not registered with the plugin");
  return FALSE;
}

static void pixel_buffer_texture_init(FlPixelBufferTexture* self) {
  FL_PIXEL_BUFFER_TEXTURE_CLASS(G_OBJECT_GET_CLASS(self))->copy_pixels =
      copy_pixels;
}

// FlPixelBufferTexture subclass whose copy_pixels reads the owning plugin's
// texture table. The class is registered once, lazily.
static GType platform_texture_get_type(void) {
  static GType type = 0;
  if (g_once_init_enter(&type) == FALSE) {
    static const GTypeInfo info = {
        sizeof(FlPixelBufferTextureClass),
        nullptr,
        nullptr,
        reinterpret_cast<GClassInitFunc>(pixel_buffer_texture_init),
        nullptr,
        nullptr,
        sizeof(FlPixelBufferTexture),
        0,
        nullptr,
        nullptr,
    };
    GType new_type = g_type_register_static(
        fl_pixel_buffer_texture_get_type(), "AnimaPlatformTexture", &info,
        static_cast<GTypeFlags>(0));
    g_once_init_leave(&type, new_type);
  }
  return type;
}

// --- Method channel: thin FlValue <-> controller translation ----------------

static void respond_success(FlMethodCall* call, FlValue* result) {
  g_autoptr(FlMethodResponse) response =
      FL_METHOD_RESPONSE(fl_method_success_response_new(result));
  g_autoptr(GError) error = nullptr;
  if (!fl_method_call_respond(call, response, &error)) {
    g_warning("flutter_anima_render: respond failed: %s", error->message);
  }
}

static void respond_error(FlMethodCall* call, const char* code,
                          const char* message) {
  g_autoptr(FlMethodResponse) response = FL_METHOD_RESPONSE(
      fl_method_error_response_new(code, message, nullptr));
  g_autoptr(GError) error = nullptr;
  if (!fl_method_call_respond(call, response, &error)) {
    g_warning("flutter_anima_render: respond failed: %s", error->message);
  }
}

static void respond_result(FlMethodCall* call,
                           const anima::ControllerResult& result) {
  if (!result.ok) {
    respond_error(call, result.errorCode.c_str(),
                  result.errorMessage.c_str());
  } else {
    respond_success(call, nullptr);
  }
}

static std::string arg_string(FlValue* args, const char* key) {
  FlValue* value = fl_value_lookup_string(args, key);
  return value != nullptr && fl_value_get_type(value) == FL_VALUE_TYPE_STRING
             ? fl_value_get_string(value)
             : std::string();
}

static int64_t arg_int64(FlValue* args, const char* key) {
  FlValue* value = fl_value_lookup_string(args, key);
  return value != nullptr && fl_value_get_type(value) == FL_VALUE_TYPE_INT
             ? fl_value_get_int(value)
             : 0;
}

static double arg_double(FlValue* args, const char* key) {
  FlValue* value = fl_value_lookup_string(args, key);
  if (value == nullptr) return 0.0;
  if (fl_value_get_type(value) == FL_VALUE_TYPE_INT) {
    return static_cast<double>(fl_value_get_int(value));
  }
  return fl_value_get_float(value);
}

static void method_call_cb(FlMethodChannel* channel, FlMethodCall* call,
                           gpointer user_data) {
  (void)channel;
  auto* entry = static_cast<KindEntry*>(user_data);
  if (entry == nullptr || entry->controller == nullptr) {
    respond_error(call, "not-implemented", "unknown model kind channel");
    return;
  }
  const gchar* method = fl_method_call_get_name(call);
  FlValue* args = fl_method_call_get_args(call);

  if (strcmp(method, "isAvailable") == 0) {
    anima::CallArgs empty;
    anima::ControllerResult result =
        entry->controller->Dispatch("isAvailable", empty);
    g_autoptr(FlValue) value = fl_value_new_bool(result.boolValue);
    respond_success(call, value);
    return;
  }

  if (strcmp(method, "load") == 0) {
    anima::CallArgs load_args;
    load_args.path = arg_string(args, "path");
    // `source` (the load-context root the Dart caller passes) is accepted
    // and retained for progress reporting; the native load keys on `path`.
    // (Progress reporting keys on the path via the backend adapter.)
    load_args.optionsJson = arg_string(args, "optionsJson");
    load_args.hasMaxFps = fl_value_lookup_string(args, "maxFps") != nullptr;
    load_args.maxFps = arg_int64(args, "maxFps");
    anima::ControllerResult result =
        entry->controller->Dispatch("load", load_args);
    if (!result.ok) {
      respond_error(call, result.errorCode.c_str(),
                    result.errorMessage.c_str());
      return;
    }
    // Upload base colours once and the shaded output page immediately, so
    // the very first presented frame has real pixels instead of a blank
    // buffer. Later ticks refresh the output page in `pump_frames`.
    auto tex_it = entry->platform_textures.find(result.handleId);
    if (tex_it != entry->platform_textures.end()) {
      airi_render_handle native{result.handleId, result.textureId};
      for (size_t i = 0; i < tex_it->second.size(); ++i) {
        fill_texture_page(entry, native, tex_it->second, i);
      }
    }
    g_autoptr(FlValue) response = fl_value_new_map();
    fl_value_set_string_take(
        response, "handle",
        fl_value_new_string(result.HandleString().c_str()));
    fl_value_set_string_take(response, "textureId",
                             fl_value_new_int(result.textureId));
    respond_success(call, response);
    return;
  }

  anima::CallArgs call_args;
  call_args.handle = arg_string(args, "handle");
  call_args.optionsJson = arg_string(args, "optionsJson");
  call_args.hasMaxFps = fl_value_lookup_string(args, "maxFps") != nullptr;
  call_args.maxFps = arg_int64(args, "maxFps");
  call_args.weight = arg_double(args, "weight");
  call_args.aa = arg_double(args, "aa");
  call_args.ih = arg_double(args, "ih");
  call_args.ou = arg_double(args, "ou");
  call_args.ee = arg_double(args, "ee");
  call_args.oh = arg_double(args, "oh");
  call_args.tag = arg_string(args, "tag");
  call_args.emotionKind = arg_string(args, "kind");
  call_args.intensity = arg_double(args, "intensity");
  call_args.seq = static_cast<uint64_t>(arg_int64(args, "seq"));
  call_args.tsMs = arg_int64(args, "tsMs");
  call_args.phase = arg_double(args, "phase");
  call_args.name = arg_string(args, "name");
  call_args.assetPath = arg_string(args, "assetPath");
  if (fl_value_lookup_string(args, "loopMode") != nullptr)
    call_args.loopMode = arg_int64(args, "loopMode");
  if (fl_value_lookup_string(args, "crossfadeSeconds") != nullptr)
    call_args.crossfadeSeconds = arg_double(args, "crossfadeSeconds");
  if (fl_value_lookup_string(args, "timeScale") != nullptr)
    call_args.timeScale = arg_double(args, "timeScale");
  if (fl_value_lookup_string(args, "fadeSeconds") != nullptr)
    call_args.fadeSeconds = arg_double(args, "fadeSeconds");
  respond_result(call, entry->controller->Dispatch(method, call_args));
}

// --- Frame pump -----------------------------------------------------------

// Advance the CPU-shaded driver and upload its output page before marking a
// new frame. The frozen ABI exposes the shaded RGBA8 page through
// `airi_render_pages`; without the copy, every platform texture stays zero
// filled even though the model is animating.
static gboolean pump_frames(gpointer user_data) {
  auto* self = static_cast<FlutterAnimaRenderPlugin*>(user_data);
  if (self == nullptr) return TRUE;
  for (const auto& kind_entry : self->kinds) {
    auto* backend = kind_entry->backend;
    if (backend == nullptr || kind_entry->controller == nullptr) continue;
    const int64_t now_us = g_get_monotonic_time();
    for (const auto& model_entry : kind_entry->controller->Models()) {
      const uint64_t id = model_entry.first;
      const anima::ModelRecord& model = model_entry.second;
      auto tex_it = kind_entry->platform_textures.find(id);
      if (tex_it == kind_entry->platform_textures.end() ||
          tex_it->second.empty()) {
        continue;
      }
      std::vector<PlatformTexture*>& textures = tex_it->second;
      float dt = 0.0f;
      if (!kind_entry->controller->NoteRenderedIfDue(id, now_us, &dt)) {
        continue;
      }
      const airi_render_handle native{model.id, model.textureId};
      size_t vertex_count = 0, index_count = 0, draw_count = 0;
      airi_render_frame_counts(backend, native, &vertex_count, &index_count,
                               &draw_count);
      std::vector<airi_render_vertex> vertices(vertex_count);
      std::vector<uint32_t> indices(index_count);
      std::vector<airi_render_draw> draws(draw_count);
      airi_render_render(backend, native, dt, vertices.data(), vertices.size(),
                         indices.data(), indices.size(), draws.data(),
                         draws.size());
      // Refresh every page each tick (base colours are static, the shaded
      // output page changes); mark each page that actually copied. A page
      // with null pixels is CPU-less (Spine atlas): skip copy and mark
      // without failing the pump, and warn once per model.
      for (size_t i = 0; i < textures.size(); ++i) {
        if (fill_texture_page(kind_entry.get(), native, textures, i)) {
          fl_texture_registrar_mark_texture_frame_available(
              self->texture_registrar,
              FL_TEXTURE(textures[i]->texture));
        } else if (kind_entry->cpu_less_warned.count(id) == 0) {
          kind_entry->cpu_less_warned.insert(id);
          g_warning("anima_render: model %llu page %zu has no CPU pixels "
                    "(CPU-less page; skipped)",
                    static_cast<unsigned long long>(model.id), i);
        }
      }
    }
  }
  return TRUE;
}

// --- Object lifecycle -----------------------------------------------------

// Tear down one registered kind: release every model through the controller
// (which routes each minted id back through `platform_release_texture`),
// drop leftover platform textures, the channel handler, and the backend.
// Safe on a partially constructed entry.
static void teardown_kind_entry(KindEntry* entry) {
  if (entry == nullptr) return;
  if (entry->controller != nullptr) {
    entry->controller->Shutdown();
  }
  if (entry->plugin != nullptr) {
    for (auto& model_entry : entry->platform_textures) {
      release_all_textures(entry->plugin, model_entry.second);
    }
  }
  entry->platform_textures.clear();
  if (entry->plugin != nullptr) {
    release_all_textures(entry->plugin, entry->loading_textures);
  }
  entry->loading_textures.clear();
  entry->loading_path.clear();
  if (entry->channel != nullptr) {
    fl_method_channel_set_method_call_handler(entry->channel, nullptr, nullptr,
                                              nullptr);
    g_object_unref(entry->channel);
    entry->channel = nullptr;
  }
  if (entry->backend != nullptr) {
    airi_render_destroy(entry->backend);
    entry->backend = nullptr;
  }
  entry->controller.reset();
  entry->adapter.reset();
}

static void flutter_anima_render_plugin_dispose(GObject* object) {
  auto* self = FLUTTER_ANIMA_RENDER_PLUGIN(object);
  if (self->frame_timer != 0) {
    g_source_remove(self->frame_timer);
    self->frame_timer = 0;
  }
  for (auto& kind_entry : self->kinds) {
    teardown_kind_entry(kind_entry.get());
  }
  self->kinds.clear();
  G_OBJECT_CLASS(flutter_anima_render_plugin_parent_class)->dispose(object);
}

static void flutter_anima_render_plugin_class_init(
    FlutterAnimaRenderPluginClass* klass) {
  G_OBJECT_CLASS(klass)->dispose = flutter_anima_render_plugin_dispose;
}

static void flutter_anima_render_plugin_init(FlutterAnimaRenderPlugin* self) {
  self->registrar = nullptr;
  self->texture_registrar = nullptr;
  self->frame_timer = 0;
}

// Create one backend + channel pair for a registered kind. Returns false if
// the backend cannot be created; the caller decides whether that is fatal.
static bool register_kind(FlutterAnimaRenderPlugin* self,
                          anima::ModelKind kind) {
  const std::string channel_name = anima::ChannelNameForKind(kind);
  auto entry = std::make_unique<KindEntry>();
  entry->plugin = self;
  entry->backend = airi_render_create(
      static_cast<int32_t>(kind), platform_register_texture,
      platform_release_texture, entry.get());
  if (entry->backend == nullptr) {
    g_warning("flutter_anima_render: airi_render_create failed for %s",
              channel_name.c_str());
    return false;
  }
  entry->adapter = std::make_unique<AiriBackendAdapter>(entry.get());
  entry->controller = std::make_unique<anima::PluginController>(
      entry->adapter.get(),
      []() -> int64_t { return g_get_monotonic_time(); });
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  entry->channel = fl_method_channel_new(
      fl_plugin_registrar_get_messenger(self->registrar),
      channel_name.c_str(), FL_METHOD_CODEC(codec));
  fl_method_channel_set_method_call_handler(entry->channel, method_call_cb,
                                            entry.get(), nullptr);
  self->kinds.push_back(std::move(entry));
  return true;
}

void flutter_anima_render_plugin_register_with_registrar(
    FlPluginRegistrar* registrar) {
  auto* self = FLUTTER_ANIMA_RENDER_PLUGIN(
      g_object_new(flutter_anima_render_plugin_get_type(), nullptr));

  self->registrar = registrar;
  self->texture_registrar =
      fl_plugin_registrar_get_texture_registrar(registrar);

  // VRM, Spine, MMD and Live2D all ship native backends behind the frozen
  // C ABI and are registered here, one channel per kind:
  //   org.moeru.airi/anima/model/{vrm,spine,mmd,live2d}
  // Live2D needs the user-fetched Cubism Core: when it is absent, the
  // backend fails `load` loudly with `AIRI_LIVE2D_NO_CORE`
  // ("Cubism Core not present") and `isAvailable` returns false. Frames
  // are never fabricated here.
  const bool vrm_ok = register_kind(self, anima::ModelKind::kVrm);
  const bool spine_ok = register_kind(self, anima::ModelKind::kSpine);
  const bool mmd_ok = register_kind(self, anima::ModelKind::kMmd);
  const bool live2d_ok = register_kind(self, anima::ModelKind::kLive2d);
  if (!vrm_ok && !spine_ok && !mmd_ok && !live2d_ok) {
    g_warning("flutter_anima_render: no model backend could be created");
    g_object_unref(self);
    return;
  }

  // Pump the shaded output page into the platform texture on a 16 ms
  // (~60 Hz) tick so per-model `maxFps` caps above 30 Hz can actually
  // render that fast; models with `maxFps == 0` still pace at ~30 Hz in
  // `pump_frames`, keeping their CPU usage unchanged. The driver renders
  // on the CPU, so the pump is a memcpy plus a frame mark.
  self->frame_timer = g_timeout_add(anima::kPumpIntervalMs, pump_frames, self);
}
