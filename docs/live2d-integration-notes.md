# Live2D Native Integration Notes (Cubism Core)

> **Partially superseded (web-stage claims):** The former web Live2D stack
> (`packages/stage-ui-live2d`, `apps/stage-web`) was deleted with the
> TypeScript/Vue tree. The Linux native Live2D channel below is now **wired
> (user-fetched Cubism Core required)**; the web-stage bullet in §1 is
> historical. See [`design-live2d-legal-gate.md`](./design-live2d-legal-gate.md)
> and [`feature-parity-checklist.md`](./feature-parity-checklist.md).

Status: **wired (user-fetched Cubism Core required)**. The Linux channel
`org.moeru.airi/anima/model/live2d` is registered in
`packages/flutter_anima_render/linux/flutter_anima_render_plugin.cc` against
`AIRI_RENDER_KIND_LIVE2D`, and the C++ backend
(`crates/anima-render/cpp/live2d_backend.{h,cpp}`) drives a real Cubism Core
plus the Rust engine in `crates/anima-render/src/live2d_native/`. No Core is
vendored, downloaded, or committed by this repository: absent a user-fetched
Core, `load` fails loudly with `AIRI_LIVE2D_NO_CORE`
(`"Cubism Core not present"`) and no frame is fabricated. §3 (SDK acquisition
and license gates) and the §7 manual fetch step remain in force.

See also: [`design-live2d-legal-gate.md`](./design-live2d-legal-gate.md)
(binding policy), [`plan-flutter-native-model-rendering.md`](./plan-flutter-native-model-rendering.md)
Phase 6 / gate C6, [`research-godot-renderer-spike.md`](./research-godot-renderer-spike.md) §1
(licensing stack).

## 1. Current state (verified 2026-12-16)

- `crates/anima-render/cpp/render_contract.h` reserves `AIRI_RENDER_KIND_LIVE2D 3`
  (mirrors `BackendKind::Live2d = 3` in `crates/anima-render/src/contract/backend.rs`
  and `kind::LIVE2D` in `crates/anima-render/src/contract/ffi.rs`).
- `crates/anima-render/cpp/render_contract.cpp` accepts the kind at
  `airi_render_create` and dispatches every entry point (`load` via
  `airi_live2d_load_with_options`, `setOptions` via `airi_live2d_set_options`,
  `pages`, `frame_counts`, `render`, `set_lip_sync`, `set_emotion`,
  `set_ambient_phase`, `dispose`, `is_available`, getters) to
  `crates/anima-render/cpp/live2d_backend.{h,cpp}`. `crates/anima-render/build.rs`
  compiles the backend into `libairi_render_backends.a`.
- **Build-time linkage (`AIRI_CUBISM_NATIVE_DIR`).**
  `crates/anima-render/build.rs` (`find_cubism_sdk`) probes the user-supplied
  SDK root for `Core/include/Live2DCubismCore.h` plus
  `libLive2DCubismCore.a`/`.so` under `Core/lib/linux/x86_64/` or
  `Core/dll/linux/x86_64/`; `cargo build -p anima-render --features live2d`
  (feature declared in `crates/anima-render/Cargo.toml`) **panics at build
  time** when the feature is set but no valid SDK is found. When found, it
  defines `AIRI_HAS_CUBISM_SDK`, adds the Core include/lib dirs and links
  `Live2DCubismCore` static or dylib. `packages/flutter_anima_render/linux/CMakeLists.txt`
  mirrors this (links the user-fetched Core from `AIRI_CUBISM_NATIVE_DIR` when
  set and always links `dl` for the runtime loader).
- **Runtime dynamic load (`cpp/live2d_cubism_abi.h`).** Without a
  compile-time link, `CubismCoreApi::resolve()` `dlopen`s a user-placed Core:
  `AIRI_CUBISM_CORE_LIB` wins, then well-known paths under
  `AIRI_CUBISM_NATIVE_DIR`. A partial symbol table is never exposed; when no
  Core resolves, `airi_live2d_is_available` returns 0 and every
  model-touching entry point fails with `AIRI_LIVE2D_NO_CORE`
  (`"Cubism Core not present"`, `cpp/live2d_backend.h`). Nothing is guessed,
  downloaded, or fabricated.
- **Rust asset/motion/expression/CPU-rasterizer engine**
  (`crates/anima-render/src/live2d_native/{mod,model3,motion,raster}.rs`,
  exposed as `pub mod live2d_native` in `src/lib.rs`): `model3::load_model`
  accepts a `.model3.json` file, a directory holding one, or a `live2d-zip`
  archive (`PK\x03\x04` magic or `.zip` extension); `.exp3.json` expressions
  parse with all three blend modes (Add/Multiply/Overwrite); `.motion3.json`
  curves evaluate in `motion.rs` (`ParamEvaluator`: lip-sync, emotion,
  ambient/blink); `raster.rs` CPU-rasterizes Core drawables with clipping
  masks (incl. inverted masks), blend modes, and the drop-shadow pass. All
  7 `Live2dSettings` fields (`crates/anima-core/src/settings.rs`, key
  `settings/live2d`) are consumed via `Live2dOptions` in `motion.rs`.
- Linux plugin (`packages/flutter_anima_render/linux/flutter_anima_render_plugin.cc`)
  registers VRM, Spine, MMD and Live2D channels
  (`org.moeru.airi/anima/model/{vrm,spine,mmd,live2d}`). The Dart side
  (`apps/flutter/lib/features/stage/model_runtime.dart`) lists `ModelKind.live2d`
  with `blocker: null` and includes it in `supportedModelKinds` on Linux;
  `ModelRuntimeBlocker.cubismLicense` is retained only for existing
  callers/tests. A load without a user-fetched Core surfaces the loud
  native failure above, never a substitute.
- **Headless verification:** `crates/anima-render/tests/live2d_native_test.rs`
  compiles a clean-room mock Cubism Core (26 `csm*` symbols) at test time and
  drives the full Core → C++ backend → Rust rasterizer → frozen ABI pipeline
  with a synthetic two-drawable model. No proprietary Core is needed,
  fetched, or committed; a real Core + real model still need a device smoke.
- The former web stage had a working Live2D stack (`packages/stage-ui-live2d`,
  `packages/live2d-runtime`, patched `pixi-live2d-display`; deleted with the
  TypeScript/Vue tree); it was a web/WASM path and was **not** a source of a
  native backend, only of behavioral reference (expression parameters,
  lip-sync mapping, `.model3.json` parsing).

## 2. What remains (in dependency order)

1. **User-fetched Cubism Native Core.** The proprietary `Live2D Cubism Core`
   (the `.a`/`.lib`/`.so` binary, e.g. `libLive2DCubismCore.a`) is downloaded
   by the *user* from Live2D after accepting the Live2D terms. It is never
   committed, never mirrored, never fetched by CI. Placement is the user's
   choice (e.g. the git-ignored `.cache/cubism-native/`), exposed as
   `AIRI_CUBISM_NATIVE_DIR` (build and/or runtime) or `AIRI_CUBISM_CORE_LIB`
   (runtime `dlopen` path); see §1 and §7.
2. **Real-asset device smoke.** The wired pipeline is proven headlessly
   against a clean-room mock Core (`live2d_native_test.rs`); rendering a real
   `.model3.json` model through a real user-fetched Core still needs a human
   `flutter run -d linux` check. No GPU/`Texture` paint is claimed from tests.
3. **Release approval.** Shipping a Live2D-capable build still needs the
   maintainer's recorded legal review (§3, gate 3; `design-live2d-legal-gate.md`
   §6 records the wiring decision, not a redistribution grant).

## 3. SDK acquisition and license gates

**Do not download, commit, or vendor any Cubism artifact as part of this work.**
The gates, in order:

1. **SDK Release License** — the Cubism SDK (Framework + Core) is distributed
   under the *Live2D Proprietary Software License Agreement* / *Cubism SDK
   Release License*. Summary from Live2D's published terms (verify against the
   current text before acting):
   - Publication of an SDK-based application is free below a revenue threshold;
     above it, a paid *Publication License* is required. Thresholds and terms
     change; read the current text, do not rely on numbers quoted here.
   - The Core binary may not be modified, reverse-engineered, or redistributed
     standalone; it may only ship embedded in an application under the agreement.
   - Live2D grants no patent license beyond the SDK's scope.
   - Authoritative URL: <https://www.live2d.com/en/sdk/license> (SDK Release
     License) and the per-SDK download page
     <https://www.live2d.com/en/sdk/download/> — the *Cubism SDK for Native*
     (C++) is the one this backend needs, not the Web SDK.
   - Documentation: <https://docs.live2d.com/en/cubism-sdk-manual/platform/>
     (platform setup, Core placement, Framework build).
2. **Model licenses are separate.** `.model3.json` bundles (e.g. from
   BOOTH/nizima) are licensed per-creator; shipping one in-repo or in a build
   requires the creator's terms to allow it. AIRI ships *no* Live2D model; all
   assets stay user-supplied.
3. **Release approval** — `design-live2d-legal-gate.md` §1: the maintainer owns
   legal/release approval; user consent to fetch the Core does not substitute
   for it. 3D ships first.
4. **No-commit rule** — `.gitignore` already covers `**/.cache/`. Any build
   script that fetches the SDK must place it under `.cache/` or an external
   path supplied via env var, and must fail loudly (not silently skip) when
   absent. CI must not fetch or cache it.

## 4. Exact native integration points

### 4.1 New files (Rust/C++ backend)

- `crates/anima-render/cpp/live2d_backend.h` / `live2d_backend.cpp` — the
  wired C++ backend. It resolves the Core via `cpp/live2d_cubism_abi.h`
  (compile-time link under `AIRI_HAS_CUBISM_SDK`, else runtime `dlopen`),
  loads the Rust bundle (`anima_live2d_bundle_load`), revives the `.moc3`
  in place (`csmReviveMocInPlace` / `csmInitializeModelInPlace`), evaluates
  parameters per frame (`anima_live2d_bundle_eval_params` →
  `csmUpdateModel`), and rasterizes through the Rust engine
  (`anima_live2d_bundle_rasterize`). Entry points: `airi_live2d_load_with_options`,
  `airi_live2d_set_options`, `airi_live2d_render`, `airi_live2d_frame_counts`,
  `airi_live2d_pages`, `airi_live2d_set_lip_sync`, `airi_live2d_set_emotion`,
  `airi_live2d_set_ambient_phase`, `airi_live2d_is_available`,
  `airi_live2d_dispose`, `airi_live2d_last_error`. When no Core resolves,
  every model-touching entry point fails with `AIRI_LIVE2D_NO_CORE`
  ("Cubism Core not present"); `dispose`/`shutdown` stay idempotent.
- `crates/anima-render/cpp/live2d_cubism_abi.h` — the Cubism Core C ABI
  loader: function-pointer table over the 26 `csm*` symbols the backend
  drives, compile-time aliases when the SDK is linked, `dlopen`/`dlsym`
  otherwise (`CubismCoreApi::resolve()`; `AIRI_CUBISM_CORE_LIB` first, then
  well-known `AIRI_CUBISM_NATIVE_DIR` paths).
- `crates/anima-render/src/live2d_native/` — the Rust-owned engine behind the
  C++ FFI bridge (`anima_live2d_bundle_*` in `live2d_backend.h`, implemented
  in `mod.rs`): `model3.rs` (bundle/expression parsing), `motion.rs`
  (`.motion3.json` curves, `Live2dOptions`, `ParamEvaluator`), `raster.rs`
  (CPU rasterizer: clipping masks, blend modes, drop shadow). This follows
  option (a) for CPU rasterization: Core deformer output (vertex positions,
  UVs, indices, masks) feeds the CPU rasterizer into the RGBA8 output page,
  matching the VRM/MMD/Spine pattern; no OpenGL/Vulkan draw path was added.

### 4.2 Existing files to touch

| File | Change |
| --- | --- |
| `crates/anima-render/build.rs` | Done: compiles `cpp/live2d_backend.cpp` into `libairi_render_backends.a` with `cargo:rerun-if-changed`; probes `AIRI_CUBISM_NATIVE_DIR` (`find_cubism_sdk`), defines `AIRI_HAS_CUBISM_SDK` and links `Live2DCubismCore` when found, and panics when `--features live2d` is set but no valid SDK is found. Always links `dl` on Unix for the runtime loader. |
| `crates/anima-render/cpp/render_contract.cpp` | Done: includes `live2d_backend.h` and dispatches every entry point to `airi_live2d_*` (incl. `load_with_options`/`set_options`/`is_available`); dispatch fails loudly with "Cubism Core not present" when no Core resolves. |
| `crates/anima-render/src/contract/backend.rs` | No change (`Live2d = 3` already present). |
| `crates/anima-render/src/contract/ffi.rs` | No change (`LIVE2D = 3` already present). |
| `crates/anima-render/tests/live2d_native_test.rs` | Clean-room mock-Core end-to-end test (see §1); subprocess-isolated so `AIRI_CUBISM_CORE_LIB`/`AIRI_CUBISM_NATIVE_DIR` cannot leak between tests. |
| `packages/flutter_anima_render/linux/flutter_anima_render_plugin.cc` | Done: `register_kind(self, AIRI_RENDER_KIND_LIVE2D, "org.moeru.airi/anima/model/live2d")` alongside VRM/Spine/MMD; `isAvailable` reports false without a Core. |
| `packages/flutter_anima_render/linux/CMakeLists.txt` | Done: links the user-fetched Core from `${AIRI_CUBISM_NATIVE_DIR}` when set (`.a`/`.so` candidates under `Core/lib…`/`Core/dll…`/`lib…`); links `dl` unconditionally. |
| `apps/flutter/lib/features/stage/model_runtime.dart` | Done: `ModelKind.live2d` has `blocker: null` and is in the Linux `supportedModelKinds` set; `ModelRuntimeBlocker.cubismLicense` retained for existing callers/tests. |
| `packages/flutter_anima_render/pubspec.yaml` | No per-channel declaration exists; nothing to change. |
| `docs/design-live2d-legal-gate.md` | Done: §6 addendum (2026-12-16) records the wiring decision and restates the no-commit / loud-failure rules. |

### 4.3 Plugin/asset contract details

- Asset bundle: a directory (or archive) containing `model3.json`, `.moc3`,
  textures, and motion/expression JSON — this matches the catalog formats
  `live2d-directory` / `live2d-zip` already declared in the display-model
  catalog (`crates/anima-daemon/src/core.rs`).
- Texture ids minted per texture image + one output page, same as MMD/VRM;
  Dart still sees one opaque `textureId`.
- Lip-sync: map `setLipSync(weight)` to `ParamMouthOpenY` (or the model's
  declared mouth-open parameter from `.model3.json` `Groups`/`HitAreas` if
  present); the mapping table lives renderer-side, not in Dart.
- Expressions: `set_emotion(tag, kind, intensity)` maps onto `.exp3.json`
  activation weights; unknown tags are a no-op + `last_error`, not a crash.

## 5. What this wiring does NOT do

- No SDK download, no vendoring, no committed Core, on any path: build-time
  linkage and runtime `dlopen` both consume only a user-placed SDK/Core.
  Without one, the backend fails loudly with "Cubism Core not present" and
  never fabricates a frame.
- No GPU draw path and no shipped model: rendering is the CPU rasterizer into
  the frozen RGBA8 output page, and every `.model3.json` asset is
  user-supplied.

## 6. Acceptance checklist

1. Wiring decision recorded in `design-live2d-legal-gate.md` §6 (2026-12-16).
2. User (not CI, not an agent) downloads Cubism SDK for Native after accepting
   the terms; path exported as `AIRI_CUBISM_NATIVE_DIR` (build) and/or
   `AIRI_CUBISM_CORE_LIB` (runtime).
3. `cargo build -p anima-render --features live2d` links the Core when the
   SDK is present at `AIRI_CUBISM_NATIVE_DIR`; without it the build fails
   loudly naming the variable. Without the feature, the runtime `dlopen`
   path applies and `isAvailable` is false until a Core is placed.
4. Headless: `cargo test --locked -p anima-render --test live2d_native_test`
   green against the clean-room mock Core (load, render, lip-sync, emotion,
   options, dispose). Remaining human check: a user-supplied
   `.model3.json` renders through the `live2d` channel on a real Core via
   `flutter run -d linux`; frame pump marks frames; `set_lip_sync` moves the
   mouth parameter; dispose releases textures exactly once.
5. Release review includes the Live2D notices (SDK Release License text,
   user-asset notices) per `plan-flutter-native-model-rendering.md` maintainer
   decisions.

## 7. The single manual step

Everything around the Core is implemented: the kind is reserved on the wire
(`AIRI_RENDER_KIND_LIVE2D`), the Linux channel
`org.moeru.airi/anima/model/live2d` is registered, the C++ backend
(`crates/anima-render/cpp/live2d_backend.{h,cpp}` +
`live2d_cubism_abi.h`) is compiled into `libairi_render_backends.a`, and the
Rust engine (`crates/anima-render/src/live2d_native/`) parses, evaluates and
rasterizes. The one step no script or agent may do is the **user** fetching
the Cubism SDK for Native (Core + Framework) from
<https://www.live2d.com/en/sdk/download/> after accepting the Live2D terms,
unpacking it to a git-ignored path (for example `.cache/cubism-native/`) and
exporting it as `AIRI_CUBISM_NATIVE_DIR` (build-time link; `--features live2d`
enforces presence) and/or placing the shared Core and naming it
`AIRI_CUBISM_CORE_LIB` (runtime `dlopen`). Absent the user-fetched Core the
backend fails loudly with `"Cubism Core not present"` and fabricates nothing;
the maintainer's release approval (`design-live2d-legal-gate.md` §6, §3 gate 3)
is still required before shipping a Live2D-capable build.
