# Live2D Native Integration Notes (Cubism Core)

> **Partially superseded (web-stage claims):** The former web Live2D stack
> (`packages/stage-ui-live2d`, `apps/stage-web`) was deleted with the
> TypeScript/Vue tree. Live2D rendering in the current Rust daemon + Flutter
> app remains a license-gated stub (no Cubism Core linked, no channel
> registered); see [`design-live2d-legal-gate.md`](./design-live2d-legal-gate.md)
> and [`feature-parity-checklist.md`](./feature-parity-checklist.md). The
> native-backend gate notes below remain the current record; the web-stage
> bullet in §1 is historical.

Status: **blocked on the licensing gate**. This document lists the exact
integration points for the native Live2D backend in the Flutter client
(`packages/flutter_anima_render` + `crates/anima-render`) and the license gates
that must clear before the renderer lands. It does **not** vendor, download, or
reference any Cubism binary. The native tree carries the reserved
`AIRI_RENDER_KIND_LIVE2D` and a loud `crates/anima-render/cpp/live2d_backend.{h,cpp}`
seam that reports "Cubism Core not present" on every entry point; no Core is
linked and no frame is ever fabricated.

See also: [`design-live2d-legal-gate.md`](./design-live2d-legal-gate.md)
(binding policy), [`plan-flutter-native-model-rendering.md`](./plan-flutter-native-model-rendering.md)
Phase 6 / gate C6, [`research-godot-renderer-spike.md`](./research-godot-renderer-spike.md) §1
(licensing stack).

## 1. Current state (verified 2026-12-04)

- `crates/anima-render/cpp/render_contract.h` reserves `AIRI_RENDER_KIND_LIVE2D 3`
  (mirrors `BackendKind::Live2d = 3` in `crates/anima-render/src/contract/backend.rs`
  and `kind::LIVE2D` in `crates/anima-render/src/contract/ffi.rs`).
- `crates/anima-render/cpp/render_contract.cpp` accepts the kind at
  `airi_render_create` and dispatches every entry point (`load`, `pages`,
  `frame_counts`, `render`, `set_lip_sync`, `set_emotion`, `set_ambient_phase`,
  `dispose`, getters) to `crates/anima-render/cpp/live2d_backend.{h,cpp}`,
  which fails loudly with `"Cubism Core not present"` and never fabricates a
  frame. `crates/anima-render/build.rs` compiles the backend into
  `libairi_render_backends.a`.
- Linux plugin (`packages/flutter_anima_render/linux/flutter_anima_render_plugin.cc`)
  registers VRM, Spine and MMD channels only; no `org.moeru.airi/anima/model/live2d`
  channel exists. The Dart side (`apps/flutter/lib/features/stage/model_runtime.dart`)
  carries `ModelRuntimeBlocker.cubismLicense` for `ModelKind.live2d`, so the
  stage advertises it as unavailable.
- The former web stage had a working Live2D stack (`packages/stage-ui-live2d`,
  `packages/live2d-runtime`, patched `pixi-live2d-display`; deleted with the
  TypeScript/Vue tree); it was a web/WASM path and was **not** a source of a
  native backend, only of behavioral reference (expression parameters,
  lip-sync mapping, `.model3.json` parsing).

## 2. What is missing (in dependency order)

1. **Legal gate resolution.** Maintainer records the legal review as resolved
   in `docs/design-live2d-legal-gate.md`. Nothing below may start before this.
2. **User-fetched Cubism Native Core.** The proprietary `Live2D Cubism Core`
   (the `.a`/`.lib`/`.so` binary, e.g. `libLive2DCubismCore.a`) is downloaded
   by the *user* from Live2D after accepting the Live2D terms. It is never
   committed, never mirrored, never fetched by CI. Expected local location is
   the git-ignored `.cache/` (historical precedent in the deleted web tree:
   `apps/stage-web/.cache/assets/js/CubismSdkForWeb-5-r.3/`);
   a native analogue such as `.cache/cubism-native/` with the SDK unpacked
   there is the natural choice. The exact path is a build-time decision, not a
   runtime one.
3. **Cubism Native Framework + Core linkage.** The Native SDK ships
   (a) Cubism Core (proprietary binary, user-fetched), (b) Cubism Native
   Framework (open-source-ish C++ layer, distributed with the SDK under the
   Live2D SDK Release License; still not redistributable without the terms),
   (c) samples. The Framework is what parses `.model3.json`, `.moc3`,
   `.exp3.json`, `.motion3.json` and drives the parameter update loop.
4. **Backend implementation.** Done as the loud, unbacked seam in
   `crates/anima-render/cpp/live2d_backend.{h,cpp}` (compiled, fails with
   "Cubism Core not present"). The real renderer replaces the bodies once the
   Core is linked; see §4.
5. **Plugin registration** in `flutter_anima_render_plugin.cc` (`register_kind(self, AIRI_RENDER_KIND_LIVE2D, "org.moeru.airi/anima/model/live2d")`),
   behind the same availability check the gate implies (the channel must stay
   unregistered until the gate is resolved at build time).
6. **Dart gate removal.** `model_runtime.dart` drops
   `ModelRuntimeBlocker.cubismLicense` for `live2d`; a separate PR reviewed by
   the maintainer, recorded in `design-live2d-legal-gate.md`.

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

- `crates/anima-render/cpp/live2d_backend.h` / `live2d_backend.cpp` — exists as
  the loud, unbacked seam (every `airi_live2d_*` entry point fails with
  "Cubism Core not present"; `airi_live2d_dispose` is idempotent). The real
  bodies land here once the Core is linked, mirroring `mmd_backend.{h,cpp}`:
  - Opaque `Live2DInstance` created by `anima_live2d_create(register_texture,
    release_texture, ctx, core_path, &out)`.
  - `anima_live2d_load(instance, model3_json_path, &out_id, &out_texture_id)`:
    parse `.model3.json`, resolve referenced `.moc3`, textures, physics,
    pose, expressions (`.exp3.json`) and motions (`.motion3.json`) relative to
    the model directory; mint one platform texture per texture image plus the
    RGBA8 output page.
  - `anima_live2d_render` / `anima_live2d_frame_counts` /
    `anima_live2d_pages` / `anima_live2d_set_lip_sync` (mouth-open parameter,
    typically `ParamMouthOpenY`), `anima_live2d_set_emotion` (expression
    activation), `anima_live2d_set_ambient_phase` (idle motion phase),
    `anima_live2d_dispose`, `anima_live2d_last_error`.
  - CPU rasterization is the established pattern (VRM/MMD/Spine all render on
    the CPU into the output page). Cubism Core, however, is a GPU-agnostic
    *deformer*; it computes vertex positions but does not rasterize. The
    backend must either (a) feed Core's drawable vertex buffers into the same
    span/triangle CPU rasterizer the VRM path uses, or (b) add a minimal
    OpenGL/Vulkan draw path — (a) is strongly preferred for consistency.
- `crates/anima-render/src/live2d_native/` (optional) if the Rust-owned driver
  pattern of `mmd_native` is preferred over pure C++. Either way the C ABI
  stays the seam.

### 4.2 Existing files to touch

| File | Change |
| --- | --- |
| `crates/anima-render/build.rs` | Done: compiles `cpp/live2d_backend.cpp` into `libairi_render_backends.a` with `cargo:rerun-if-changed`. SDK location via `AIRI_CUBISM_NATIVE_DIR` lands with the real backend. |
| `crates/anima-render/cpp/render_contract.cpp` | Done: includes `live2d_backend.h` and dispatches every entry point to `airi_live2d_*`, which fails loudly with "Cubism Core not present". |
| `crates/anima-render/cpp/render_contract_internal.h` | Add `void *live2d = nullptr;` to the backend table and `void *live2d = nullptr;` to `ModelEntry` if per-model state is needed on the C++ side. |
| `crates/anima-render/src/contract/backend.rs` | No change (`Live2d = 3` already present). |
| `crates/anima-render/src/contract/ffi.rs` | No change (`LIVE2D = 3` already present). |
| `crates/anima-render/tests/render_contract.rs` | The `LIVE2D` rejection test still passes: the loud message changed, so the assertion must match `"Cubism Core not present"` (or be inverted when the real backend lands). |
| `packages/flutter_anima_render/linux/flutter_anima_render_plugin.cc` | `register_kind(self, AIRI_RENDER_KIND_LIVE2D, "org.moeru.airi/anima/model/live2d")` — only when built with the feature/SDK present; otherwise leave unregistered (current behaviour). |
| `packages/flutter_anima_render/linux/CMakeLists.txt` | Link the Core static lib from `${AIRI_CUBISM_NATIVE_DIR}` when the real backend lands. |
| `apps/flutter/lib/features/stage/model_runtime.dart` | Remove `ModelRuntimeBlocker.cubismLicense` and add `ModelKind.live2d` to the Linux registered set — maintainer-only, after gate resolution. |
| `packages/flutter_anima_render/pubspec.yaml` | No per-channel declaration exists; nothing to change. |
| `docs/design-live2d-legal-gate.md` | Record the gate resolution; do not edit the policy unilaterally. |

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

## 5. What this task does NOT do

- No SDK download, no vendoring, no Core linkage. The `live2d_backend.{h,cpp}`
  seam is compiled and fails loudly with "Cubism Core not present"; it never
  links or fabricates a Core.
- No change to the legal gate or any release-facing document; the Dart blocker
  (`ModelRuntimeBlocker.cubismLicense`) stays.

## 6. Acceptance checklist for whoever picks this up

1. Gate recorded resolved in `design-live2d-legal-gate.md` by the maintainer.
2. User (not CI, not an agent) downloads Cubism SDK for Native after accepting
   the terms; path exported as `AIRI_CUBISM_NATIVE_DIR`.
3. `cargo build -p anima-render --features live2d` links the Core; without the
   env var the build fails with a clear message naming the variable.
4. A user-supplied `.model3.json` renders through the `live2d` channel; frame
   pump marks frames; `set_lip_sync` moves the mouth parameter; dispose
   releases textures exactly once.
5. `flutter test` green; the Live2D rejection test flipped behind the feature.
6. Release review includes the Live2D notices (SDK Release License text,
   user-asset notices) per `plan-flutter-native-model-rendering.md` maintainer
   decisions.

## 7. The single manual step

Everything around the gate is implemented: the kind is reserved on the wire
(`AIRI_RENDER_KIND_LIVE2D`), the C++ backend
(`crates/anima-render/cpp/live2d_backend.{h,cpp}`) is compiled into
`libairi_render_backends.a`, and every entry point fails loudly with
`"Cubism Core not present"` instead of fabricating a frame. The one step no
script or agent may do is the **user** fetching the Cubism SDK for Native
(Core + Framework) from <https://www.live2d.com/en/sdk/download/> after
accepting the Live2D terms, unpacking it to a git-ignored path (for example
`.cache/cubism-native/`) and exporting it as `AIRI_CUBISM_NATIVE_DIR`. Only
then may the maintainer record the gate resolved in
`design-live2d-legal-gate.md` and land the real backend behind that path.
