// SPDX-License-Identifier: MIT

// Linux backend of the frozen native render/texture contract.
//
// The VRM `FlMethodChannel` (`org.moeru.airi/anima/model/vrm`) answers the
// frozen method set (`load`, `setOptions`, `isAvailable`,
// `setLipSync`, `setEmotion`, `setAmbientPhase`, `dispose`) by driving the
// frozen C ABI in `crates/anima-render/cpp/render_contract.h`. The plugin
// owns the platform half of the texture registry: every texture id is
// minted here by `fl_texture_registrar_register_texture` and handed to Dart
// as the opaque integer the `Texture` widget paints; no id is ever invented
// in Dart, and `dispose` releases exactly the ids the backend reports
// through `release_texture`.
//
// The Open Avatar Stage is VRM-only: the plugin registers only the VRM
// channel. Wire indices 1-3 are reserved forever (the purged Live2D, Spine
// and MMD backends) and are never registered. `load` accepts an optional
// `optionsJson` string and an optional per-model `maxFps` cap (0 = default
// 30 Hz cadence, 1..120 = explicit cap), forwarded to
// `airi_render_load_with_options`; `setOptions` updates a loaded model's
// options (`airi_render_set_options`) and `maxFps` at runtime;
// `isAvailable` reports whether the backend can actually render. Frames are
// never fabricated.
//
// The texture is an `FlPixelBufferTexture`: the VRM driver shades/rasterizes
// into an RGBA8 page on the CPU (`crates/anima-render/src/vrm_native/
// raster.rs`) behind the frozen C ABI, so the render thread copies that page
// into the texture and marks a frame available. No GPU API is required,
// which is what makes the backend real (rather than a stub) on a headless
// build.

#ifndef FLUTTER_ANIMA_RENDER_LINUX_PLUGIN_H_
#define FLUTTER_ANIMA_RENDER_LINUX_PLUGIN_H_

#include <flutter_linux/flutter_linux.h>

G_BEGIN_DECLS

G_MODULE_EXPORT
void flutter_anima_render_plugin_register_with_registrar(
    FlPluginRegistrar *registrar);

G_END_DECLS

#endif // FLUTTER_ANIMA_RENDER_LINUX_PLUGIN_H_