// SPDX-License-Identifier: MIT

// Linux backend of the frozen native render/texture contract.
//
// One `FlMethodChannel` per model kind (`org.moeru.airi/anima/model/<kind>`)
// answers the frozen method set (`load`, `setOptions`, `isAvailable`,
// `setLipSync`, `setEmotion`, `setAmbientPhase`, `dispose`) by driving the
// frozen C ABI in `crates/anima-render/cpp/render_contract.h`. The plugin
// owns the platform half of the texture registry: every texture id is
// minted here by `fl_texture_registrar_register_texture` and handed to Dart
// as the opaque integer the `Texture` widget paints; no id is ever invented
// in Dart, and `dispose` releases exactly the ids the backend reports
// through `release_texture`.
//
// All four kinds are registered: VRM, Spine, MMD and Live2D. `load` accepts
// an optional `optionsJson` string and an optional per-model `maxFps` cap
// (0 = default 30 Hz cadence, 1..120 = explicit cap), forwarded to
// `airi_render_load_with_options`; `setOptions` updates a loaded model's
// options (`airi_render_set_options`) and `maxFps` at runtime;
// `isAvailable` reports whether the backend can actually render. Live2D
// needs the user-fetched Cubism Core: when it is absent, `load` fails
// loudly with `AIRI_LIVE2D_NO_CORE` ("Cubism Core not present") and
// `isAvailable` returns false. Frames are never fabricated.
//
// The texture is an `FlPixelBufferTexture`: each driver shades/rasterizes
// into an RGBA8 page on the CPU (VRM: `crates/anima-render/src/vrm_native/
// raster.rs`; Spine, MMD and Live2D: their CPU-rasterized page paths behind
// the frozen C ABI), so the render thread copies that page into the
// texture and marks a frame available. No GPU API is required, which is
// what makes these backends real (rather than stubs) on a headless build.

#ifndef FLUTTER_ANIMA_RENDER_LINUX_PLUGIN_H_
#define FLUTTER_ANIMA_RENDER_LINUX_PLUGIN_H_

#include <flutter_linux/flutter_linux.h>

G_BEGIN_DECLS

G_MODULE_EXPORT
void flutter_anima_render_plugin_register_with_registrar(
    FlPluginRegistrar* registrar);

G_END_DECLS

#endif  // FLUTTER_ANIMA_RENDER_LINUX_PLUGIN_H_