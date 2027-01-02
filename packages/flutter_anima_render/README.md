# flutter_anima_render

Native model rendering plugin for AIRI. On Linux it registers **one GPU
texture per loaded model** and pumps frames on the platform thread; Dart
holds **only the opaque integer texture id**. The native half of the frozen
contract lives in `crates/anima-render` (`src/contract/**`,
`cpp/render_contract.{h,cpp}`).

## The frozen contract

The Dart method-channel shape and the native C ABI are both fixed; neither
changes without a version bump (`CONTRACT_VERSION` in
`crates/anima-render/src/contract/wire.rs`, currently `"1"`).

### Dart surface (this package)

This package exports only the shared constants both sides must agree on. It
has **no Dart `load()` client** of its own:

```dart
import 'package:flutter_anima_render/flutter_anima_render.dart';

kAnimaRenderChannelPrefix // 'org.moeru.airi/anima/model/'
kAnimaRenderNoTexture     // 0xFFFFFFFF (native AIRI_RENDER_NO_TEXTURE)
```

* `kAnimaRenderChannelPrefix` — the full channel for a model kind is
  `<prefix><kind>`, e.g. `org.moeru.airi/anima/model/vrm`.
* `kAnimaRenderNoTexture` — the native `AIRI_RENDER_NO_TEXTURE` sentinel
  (`UINT32_MAX`): a `load` reply carrying this texture id minted no output
  surface and must be treated as a failed load, never painted.

The **single canonical Dart client** is `MethodChannelModelBackend` in the
AIRI app (`apps/flutter/lib/features/stage/method_channel_backend.dart`). It
owns the lifecycle over the frozen channel, the per-path
`onLoadProgress(path, stage, detail)` progress stream (`begin` / `texture` /
`loaded` / `failed`), texture-id validation (missing, malformed, or sentinel
ids throw `invalid-texture`), and the typed `ModelBackendException`
failures. There is deliberately no second client in this package.

The wire methods the app client drives (implemented by the Linux host):

| method | arguments | returns |
| --- | --- | --- |
| `load` | `path`, `source` | `handle:string`, `textureId:int` |
| `setLipSync` | `handle`, `weight` | void |
| `setEmotion` | `handle`, `tag`, `kind`, `intensity`, `seq`, `tsMs` | void |
| `setAmbientPhase` | `handle`, `phase` | void |
| `dispose` | `handle` | void |

**The only plugin host implemented today is Linux**
(`pubspec.yaml` declares only `linux`, plugin class
`FlutterAnimaRenderPlugin`), and it registers the VRM channel
(`org.moeru.airi/anima/model/vrm` in `linux/flutter_anima_render_plugin.cc`).
Live2D/Cubism, Spine and MMD are not part of the Open Avatar Stage (see
`docs/design-vrm-only-build.md`); calling an unregistered channel fails loudly
(`runtime-unavailable`) rather than returning a fabricated texture.
macOS/Windows/Android/iOS have no implementation.

### Native surface (`crates/anima-render`)

* `cpp/render_contract.h` — the frozen C ABI the platform binds against.
  Lifecycle: `airi_render_create -> airi_render_load -> (setLipSync |
  setEmotion | setAmbientPhase | render)* -> airi_render_dispose ->
  airi_render_destroy`. `airi_render_load` returns an opaque
  `airi_render_handle` whose `texture_id` is minted by the platform's injected
  registry (`register_texture`/`release_texture` at create time); the backend
  never fabricates ids.
* `src/contract/frame.rs` — the renderer-agnostic frame shape (`TexturePayload`,
  `Vertex`, `DrawCommand`/`BlendMode`, `FrameGeometry`, `RenderFrame`).
* `src/contract/backend.rs` — `BackendKind` (`Vrm = 0`, `Inochi2D = 4`; wire
  indices 1–3 are reserved forever and never reused) and the `RendererBackend`
  trait every per-OS GPU backend implements.
* `src/contract/ffi.rs` — safe Rust wrapper (`RenderBackend`, `TextureRegistry`)
  over the C ABI.

Dart never sees vertices, draws or pages — only the integer `textureId`.

## Per-OS GPU backends (beneath the contract)

The C ABI is implemented once (`cpp/render_contract.cpp`). The Linux plugin
links the Rust staticlib `libanima_render.a` plus the C++ VRM backend archive
`libairi_render_backends.a` (built by `crates/anima-render/build.rs` from
`cpp/render_contract.cpp` and `cpp/vrm_backend.cpp`). Before building the
Linux app, run `cargo build --locked -p anima-render --lib` from the repository
root. Add `--release` for release archives. If both profiles exist, CMake
selects the debug archives first.

The Open Avatar Stage is VRM-only. The live host registers exactly one kind:
VRM (`cpp/vrm_backend.*`, a Rust-driven CPU rasterizer writing RGBA into
platform-minted `FlTexture`s, dispatched through `AIRI_RENDER_KIND_VRM`). It
gets its own backend instance, method channel and model table inside the
plugin. The app's VRM desktop integration test proves real frame output through
this path. The GPU layer (texture mint/release, raster) is injected by the
platform, so the contract is designed to back other OSes. **Follow-ups:**
macOS/Windows/Android/iOS hosts and Metal/Vulkan/EGL backends (see
`docs/design-vrm-only-build.md`).

## Testing

```
cd packages/flutter_anima_render && dart analyze
cd packages/flutter_anima_render && flutter test
```

`test/render_contract_test.dart` is hermetic: it pins the exported prefix and
no-texture sentinel to the native contract. Client behavior (load/dispose,
progress, loud failures) is covered app-side by
`apps/flutter/test/vrm_platform_backend_test.dart` and
`apps/flutter/test/vrm_desktop_integration_test.dart`, which drive
`MethodChannelModelBackend` against mock and recording platform channels.

Native-side tests live in `crates/anima-render/tests/render_contract.rs`
(end-to-end load/render/dispose through the C ABI) and the wire-stability test
in `src/contract/wire.rs`.

## License

MIT. See [LICENSE](LICENSE). VRM assets and Inochi2D models are user-supplied;
no third-party avatar runtime is vendored or shipped.
