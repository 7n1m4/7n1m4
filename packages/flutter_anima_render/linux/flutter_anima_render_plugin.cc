// SPDX-License-Identifier: MIT

#include "include/flutter_anima_render/flutter_anima_render_plugin.h"

#include <flutter_linux/flutter_linux.h>

#include <algorithm>
#include <cstdint>
#include <cstring>
#include <map>
#include <memory>
#include <string>
#include <utility>
#include <vector>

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

// One loaded model: the native handle plus the platform textures the backend
// minted for its pages and shaded output surface.
struct LoadedModel {
  airi_render_handle handle = {0, AIRI_RENDER_NO_TEXTURE};
  std::vector<PlatformTexture*> textures;
  bool cpu_less_warned = false;
  // Per-model render pacing: 0 = default 30 Hz cadence, 1..120 = explicit
  // fps cap. `last_render_us` is a monotonic timestamp
  // (`g_get_monotonic_time()`); 0 means "not rendered yet".
  uint32_t max_fps = 0;
  int64_t last_render_us = 0;
};

struct FlutterAnimaRenderPlugin;

// One registered model kind: its own backend instance, method channel and
// model table. Handle ids are minted per backend, so models are scoped per
// entry to avoid collisions across kinds.
struct KindEntry {
  FlutterAnimaRenderPlugin* plugin = nullptr;
  airi_render_backend* backend = nullptr;
  FlMethodChannel* channel = nullptr;
  LoadedModel* loading_model = nullptr;
  std::string loading_path;
  std::map<uint64_t, LoadedModel> models;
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

// --- Texture registry the frozen C ABI calls back into --------------------
//
// The frozen C ABI is given the per-kind `KindEntry*` as its `ctx`; the
// plugin pointer is reached through it. Every texture minted for a kind is
// owned by that kind's model table.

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
  if (entry->loading_model != nullptr) {
    entry->loading_model->textures.push_back(platform);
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
// locally by `release_all_textures` below; they cannot be looked up by id.
static void release_platform_texture(FlutterAnimaRenderPlugin* self,
                                     std::vector<PlatformTexture*>& textures,
                                     PlatformTexture* platform) {
  auto it = std::find(textures.begin(), textures.end(), platform);
  if (it == textures.end()) return;
  if (platform->id >= 0 && self->texture_registrar != nullptr) {
    fl_texture_registrar_unregister_texture(
        self->texture_registrar, FL_TEXTURE(platform->texture));
  }
  g_object_unref(platform->texture);
  delete platform;
  textures.erase(it);
}

static void release_all_textures(FlutterAnimaRenderPlugin* self,
                                 LoadedModel& model) {
  while (!model.textures.empty()) {
    release_platform_texture(self, model.textures, model.textures.back());
  }
}

static void platform_release_texture(void* ctx, uint32_t texture_id) {
  auto* entry = kind_entry_from_ctx(ctx);
  if (entry == nullptr) return;
  auto* self = entry->plugin;
  if (self == nullptr) return;
  if (entry->loading_model != nullptr) {
    for (auto* platform : entry->loading_model->textures) {
      if (platform->id != static_cast<int64_t>(texture_id)) continue;
      release_platform_texture(self, entry->loading_model->textures,
                               platform);
      return;
    }
  }
  for (auto& model_entry : entry->models) {
    for (auto* platform : model_entry.second.textures) {
      if (platform->id != static_cast<int64_t>(texture_id)) continue;
      release_platform_texture(self, model_entry.second.textures, platform);
      return;
    }
  }
  // A release for a texture this plugin already forgot is not an error: the
  // frozen contract is idempotent on dispose.
}

// Copy the native page bytes for one texture index into the platform buffer.
// The frozen ABI reports every page (base colours, then shaded output) as
// tightly packed RGBA8; the C++ backend owns the pixel lifetime, so the copy
// is complete before it returns.
static bool fill_texture_page(KindEntry* entry, LoadedModel& model,
                              size_t page_index) {
  auto* backend = entry->backend;
  if (backend == nullptr) return false;
  size_t page_count = 0;
  if (airi_render_pages(backend, model.handle, nullptr, 0, &page_count) != 0 ||
      page_count != model.textures.size() || page_index >= page_count) {
    return false;
  }
  std::vector<airi_render_page> buffer(page_count);
  if (airi_render_pages(backend, model.handle, buffer.data(), buffer.size(),
                        &page_count) != 0 || page_count != buffer.size()) {
    return false;
  }
  const airi_render_page& page = buffer[page_index];
  PlatformTexture* texture = model.textures[page_index];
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
    for (auto& entry : kind_entry->models) {
      for (auto* platform : entry.second.textures) {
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

// --- Method channel -------------------------------------------------------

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

static LoadedModel* find_model(KindEntry* entry, uint64_t id) {
  auto it = entry->models.find(id);
  return it == entry->models.end() ? nullptr : &it->second;
}

static bool parse_handle(FlValue* args, uint64_t* out_id) {
  FlValue* value = fl_value_lookup_string(args, "handle");
  if (value == nullptr || fl_value_get_type(value) != FL_VALUE_TYPE_STRING) {
    return false;
  }
  const char* text = fl_value_get_string(value);
  char* end = nullptr;
  unsigned long long id = strtoull(text, &end, 10);
  if (end == text || id == 0) return false;
  *out_id = static_cast<uint64_t>(id);
  return true;
}

static void method_call_cb(FlMethodChannel* channel, FlMethodCall* call,
                           gpointer user_data) {
  auto* entry = static_cast<KindEntry*>(user_data);
  if (entry == nullptr) {
    respond_error(call, "not-implemented", "unknown model kind channel");
    return;
  }
  auto* backend = entry->backend;
  const gchar* method = fl_method_call_get_name(call);
  FlValue* args = fl_method_call_get_args(call);

  if (strcmp(method, "isAvailable") == 0) {
    g_autoptr(FlValue) result =
        fl_value_new_bool(airi_render_is_available(backend) != 0);
    respond_success(call, result);
    return;
  }

  if (strcmp(method, "load") == 0) {
    const std::string path = arg_string(args, "path");
    // `source` (the load-context root the Dart caller passes) is accepted
    // and retained for progress reporting; the native load keys on `path`.
    const std::string source = arg_string(args, "source");
    (void) source;
    const std::string options_json = arg_string(args, "optionsJson");
    const uint32_t clamped_max_fps = static_cast<uint32_t>(
        std::clamp<int64_t>(arg_int64(args, "maxFps"), 0, 120));
    if (path.empty()) {
      respond_error(call, "invalid-argument", "load requires a path");
      return;
    }
    airi_render_handle handle = {0, AIRI_RENDER_NO_TEXTURE};
    LoadedModel model;
    model.handle = handle;
    entry->loading_model = &model;
    entry->loading_path = path;
    emit_load_progress(entry, "begin", "");
    if (airi_render_load_with_options(
            backend, path.c_str(),
            options_json.empty() ? nullptr : options_json.c_str(), &handle) !=
        0) {
      // The backend has finished releasing the native pages; tear down any
      // platform textures (including failed registrations) still owned by
      // the in-flight model before dropping it.
      release_all_textures(entry->plugin, model);
      emit_load_progress(entry, "failed", "");
      entry->loading_model = nullptr;
      entry->loading_path.clear();
      const char* reason = airi_render_last_error(backend);
      respond_error(call, "load-failed",
                    reason != nullptr ? reason : "airi_render_load failed");
      return;
    }
    entry->loading_model = nullptr;
    emit_load_progress(entry, "loaded", "");
    entry->loading_path.clear();
    model.handle = handle;
    model.max_fps = clamped_max_fps;
    model.last_render_us = g_get_monotonic_time();
    // Upload base colours once and the shaded output page immediately, so
    // the very first presented frame has real pixels instead of a blank
    // buffer. Later ticks refresh the output page in `pump_frames`.
    for (size_t i = 0; i < model.textures.size(); ++i) {
      fill_texture_page(entry, model, i);
    }
    entry->models[handle.id] = std::move(model);
    g_autoptr(FlValue) result = fl_value_new_map();
    fl_value_set_string_take(
        result, "handle", fl_value_new_string(std::to_string(handle.id).c_str()));
    fl_value_set_string_take(result, "textureId",
                             fl_value_new_int(handle.texture_id));
    respond_success(call, result);
    return;
  }

  uint64_t id = 0;
  if (!parse_handle(args, &id)) {
    respond_error(call, "invalid-handle", "missing or malformed model handle");
    return;
  }
  LoadedModel* model = find_model(entry, id);
  if (model == nullptr) {
    respond_error(call, "invalid-handle", "unknown model handle");
    return;
  }

  if (strcmp(method, "dispose") == 0) {
    // Let the native driver release each minted id first: its callback finds
    // the still-live platform texture and unregisters it. Then clean up any
    // leftovers (e.g. ids that never registered) before erasing the model.
    airi_render_dispose(backend, model->handle);
    release_all_textures(entry->plugin, *model);
    entry->models.erase(id);
    respond_success(call, nullptr);
    return;
  }

  airi_render_handle native = model->handle;
  if (strcmp(method, "setOptions") == 0) {
    const std::string options_json = arg_string(args, "optionsJson");
    if (fl_value_lookup_string(args, "maxFps") != nullptr) {
      model->max_fps = static_cast<uint32_t>(
          std::clamp<int64_t>(arg_int64(args, "maxFps"), 0, 120));
    }
    if (airi_render_set_options(backend, native, options_json.c_str()) != 0) {
      respond_error(call, "setOptions-failed",
                    airi_render_last_error(backend));
      return;
    }
    respond_success(call, nullptr);
    return;
  }
  if (strcmp(method, "setLipSync") == 0) {
    if (airi_render_set_lip_sync(
            backend, native,
            static_cast<float>(arg_double(args, "weight"))) != 0) {
      respond_error(call, "setLipSync-failed",
                    airi_render_last_error(backend));
      return;
    }
    respond_success(call, nullptr);
    return;
  }
    if (strcmp(method, "setEmotion") == 0) {
    const std::string tag = arg_string(args, "tag");
    const std::string kind = arg_string(args, "kind");
    if (airi_render_set_emotion(
            backend, native, tag.c_str(), kind.c_str(),
            static_cast<float>(arg_double(args, "intensity")),
            static_cast<uint64_t>(arg_int64(args, "seq")),
            arg_int64(args, "tsMs")) != 0) {
      respond_error(call, "setEmotion-failed",
                    airi_render_last_error(backend));
      return;
    }
    respond_success(call, nullptr);
    return;
  }
  if (strcmp(method, "setAmbientPhase") == 0) {
    if (airi_render_set_ambient_phase(
            backend, native,
            static_cast<float>(arg_double(args, "phase"))) != 0) {
      respond_error(call, "setAmbientPhase-failed",
                    airi_render_last_error(backend));
      return;
    }
    respond_success(call, nullptr);
    return;
  }

  respond_error(call, "not-implemented", "unknown method");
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
    if (backend == nullptr) continue;
    for (auto& entry : kind_entry->models) {
      LoadedModel& model = entry.second;
      const size_t page_count = model.textures.size();
      if (page_count == 0) continue;
      const int64_t now_us = g_get_monotonic_time();
      const double target_fps =
          (model.max_fps == 0) ? 30.0 : static_cast<double>(model.max_fps);
      const int64_t min_interval_us =
          static_cast<int64_t>(1000000.0 / target_fps);
      if (model.last_render_us != 0 &&
          (now_us - model.last_render_us) < min_interval_us) {
        continue;
      }
      size_t vertex_count = 0, index_count = 0, draw_count = 0;
      airi_render_frame_counts(backend, model.handle, &vertex_count,
                               &index_count, &draw_count);
      std::vector<airi_render_vertex> vertices(vertex_count);
      std::vector<uint32_t> indices(index_count);
      std::vector<airi_render_draw> draws(draw_count);
      float dt = (model.last_render_us == 0)
                     ? (1.0f / 30.0f)
                     : static_cast<float>(now_us - model.last_render_us) /
                           1000000.0f;
      dt = std::clamp(dt, 0.001f, 0.1f);
      model.last_render_us = now_us;
      airi_render_render(backend, model.handle, dt, vertices.data(),
                         vertices.size(), indices.data(), indices.size(),
                         draws.data(), draws.size());
      // Refresh every page each tick (base colours are static, the shaded
      // output page changes); mark each page that actually copied. A page
      // with null pixels is CPU-less (Spine atlas): skip copy and mark
      // without failing the pump, and warn once per model.
      for (size_t i = 0; i < page_count; ++i) {
        if (fill_texture_page(kind_entry.get(), model, i)) {
          fl_texture_registrar_mark_texture_frame_available(
              self->texture_registrar,
              FL_TEXTURE(model.textures[i]->texture));
        } else if (!model.cpu_less_warned) {
          model.cpu_less_warned = true;
          g_warning("anima_render: model %llu page %zu has no CPU pixels "
                    "(CPU-less page; skipped)",
                    static_cast<unsigned long long>(model.handle.id), i);
        }
      }
    }
  }
  return TRUE;
}

// --- Object lifecycle -----------------------------------------------------

// Tear down one registered kind: release every model through the frozen ABI
// (which routes each minted id back through `platform_release_texture`),
// drop the channel handler, and destroy the backend. Safe on a partially
// constructed entry.
static void teardown_kind_entry(KindEntry* entry) {
  if (entry == nullptr) return;
  for (auto& entry_model : entry->models) {
    if (entry->backend != nullptr) {
      airi_render_dispose(entry->backend, entry_model.second.handle);
    }
    if (entry->plugin != nullptr) {
      release_all_textures(entry->plugin, entry_model.second);
    }
  }
  entry->models.clear();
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
static bool register_kind(FlutterAnimaRenderPlugin* self, int32_t kind,
                          const char* channel_name) {
  auto entry = std::make_unique<KindEntry>();
  entry->plugin = self;
  entry->backend = airi_render_create(
      kind, platform_register_texture, platform_release_texture, entry.get());
  if (entry->backend == nullptr) {
    g_warning("flutter_anima_render: airi_render_create failed for %s",
              channel_name);
    return false;
  }
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  entry->channel = fl_method_channel_new(
      fl_plugin_registrar_get_messenger(self->registrar), channel_name,
      FL_METHOD_CODEC(codec));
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
  const bool vrm_ok = register_kind(self, AIRI_RENDER_KIND_VRM,
                                    "org.moeru.airi/anima/model/vrm");
  const bool spine_ok = register_kind(self, AIRI_RENDER_KIND_SPINE,
                                      "org.moeru.airi/anima/model/spine");
  const bool mmd_ok = register_kind(self, AIRI_RENDER_KIND_MMD,
                                    "org.moeru.airi/anima/model/mmd");
  const bool live2d_ok = register_kind(self, AIRI_RENDER_KIND_LIVE2D,
                                       "org.moeru.airi/anima/model/live2d");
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
  self->frame_timer = g_timeout_add(16, pump_frames, self);
}