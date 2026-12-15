---
name: airi-character-rendering
description: >-
  Load/render/debug VRM, Spine, MMD, Live2D stage playback: Linux-only native renderer availability, frozen texture contract, asset resolution, expression/lip-sync cues, runtime-unavailable failures. Live2D rendering is license-gated (stub); mapping editor uses airi-model-customizer; the former Live2D DSL VM was retired in w7387 (see airi-live2d-dsl-interpreter historical pointer).
---

# Character Rendering: Rust Native Backend + Flutter Sole UI

## Platform and format support (source wins)

| Kind (`ModelKind` in `apps/flutter/lib/ui/model_stage.dart`) | Linux native host | Other platforms | Status |
|---|---|---|---|
| VRM (`ModelKind.vrm`) | `org.moeru.airi/anima/model/vrm` | none | Frame output proven; see tests below |
| Spine (`ModelKind.spine`) | `org.moeru.airi/anima/model/spine` | none | Channel registered; end-to-end frame coverage lacking |
| MMD (`ModelKind.mmd`, PMX/VMD) | `org.moeru.airi/anima/model/mmd` | none | Channel registered; end-to-end frame coverage lacking |
| Live2D (`ModelKind.live2d`) | none | none | Hard-blocked: `ModelRuntimeBlocker.cubismLicense` in `apps/flutter/lib/features/stage/model_runtime.dart` (`kModelRuntimes`, `kLive2DLegalGateNote`); never bundle/commit Cubism Core |

- `packages/flutter_anima_render/pubspec.yaml` declares only the `linux` platform (`FlutterAnimaRenderPlugin`); `packages/flutter_anima_render/linux/flutter_anima_render_plugin.cc` registers the three channels against `AIRI_RENDER_KIND_{VRM,SPINE,MMD}` in `crates/anima-render` (`BackendKind` in `crates/anima-render/src/contract/mod.rs`).
- `supportedModelKinds(TargetPlatform.linux)` returns `{vrm, spine, mmd}`; every other platform returns `{}`. Unsupported kinds are hidden from choices, not offered then failed. Tests/hosts may pass `registeredKinds:` override.

## Owns vs neighbors

- This skill: native playback — resolve asset, load once, drive lip-sync/emotion/ambient, dispose — via `apps/flutter/lib/features/stage/model_stage_runtime.dart` (`ModelStageRuntime.load/lipSync/emotion/ambient/clear`), `apps/flutter/lib/features/stage/model_backend.dart` (`ModelBackend`, `ModelBackendRegistry`, `UnavailableModelBackend`), and `packages/flutter_anima_render/lib/flutter_anima_render.dart` (`FlutterAnimaRender`, `NativeRenderTexture`, `kAnimaRenderChannelPrefix`).
- `airi-model-customizer`: expression/motion mapping editor and saved metadata. `airi-live2d-dsl-interpreter`: historical pointer only — the Live2D DSL VM in `crates/anima-core/src/live2d_dsl/` was retired in w7387 (do not claim its files exist); Live2D rendering remains the license-gated stub above. `airi-stage-ui-surfaces`: stage shell/layout. `airi-binary-safety`: asset byte boundaries. `airi-acting-cue-act-tokens`: ACT marker parsing upstream of `emotion.tag` cues.

## Saved metadata vs active playback (do not conflate)

1. Saved metadata: card descriptor (`DisplayModel`/`ModelAssetRef` from `cards.get`, schema in `airi-card-schema`) names kind + `file`/`url` asset or model id. It renders nothing by itself.
2. Resolution: `apps/flutter/lib/features/stage/model_asset_resolver.dart` (`ModelAssetResolver`, `ResolvedModelAsset`) turns it into a local path; remote bytes go to a content-named app-cache dir (`modelCacheDirectory`, atomic rename), never `Directory.systemTemp`. Failure = loud `ModelAssetException` with stable code.
3. Active playback: `ModelStage` (`apps/flutter/lib/ui/model_stage.dart`) routes kind → presence → render. `NativeModelSurface` (`apps/flutter/lib/features/stage/native_model_surface.dart`) drives `ModelStageRuntime` and paints only when the native handle is ready. Handle lifecycle is owned by the production `MethodChannelModelBackend` (`apps/flutter/lib/features/stage/method_channel_backend.dart`): `load(asset)` mints a `NativeModelHandle(id, textureId:)` (`model_backend.dart`), sink calls pass `handle.id` over `org.moeru.airi/anima/model/<kind>`, and `dispose(handle)` releases it. No model = placeholder; unresolvable/unsupported = loud error, never a fabricated fallback model.
4. Cues: actor filtering is split. `parseExpressionCue` in `apps/flutter/lib/features/stage/model_expression.dart` drops `emotion.tag` frames whose `actor_id` != expected `actorId`, rejects nonfinite `intensity`, and clamps finite intensity to `[0, 1]` (plus malformed tag/kind/seq/ts). `ModelStageRuntime.lipSync(frame, actorId:)` in `model_stage_runtime.dart` drops RMS frames for other actors; its `emotion(cue)` path does **not** re-check `cue.actorId` — it relies on the parser having filtered. Both runtime paths drop non-monotonic seq (`_lastFrameSeq`/`_lastCueSeq`); stale loads drop via `_generation`. Dart sends only `setLipSync`/`setEmotion`/`setAmbientPhase` weights; vertices/draws never cross the channel.

## Symptoms → actions

- `runtime-unavailable` / kind missing from picker: check `supportedModelKinds(Theme.of(context).platform)` — expected on macOS/Windows/Android/iOS and for Live2D everywhere. Do not add a fallback renderer.
- Blank/broken texture but load succeeded: inspect `packages/flutter_anima_render/linux/flutter_anima_render_plugin.cc` `KindEntry`/`PlatformTexture` and the verified Rust backend dirs `crates/anima-render/src/vrm_native/` (`mod.rs`, `raster.rs`), `crates/anima-render/src/spine_native/` (`mod.rs`, composes `crate::spine::SpineSession`), `crates/anima-render/src/mmd_native/` (`mod.rs`, `raster.rs`); Dart side is opaque-id only.
- Emotion/lip-sync frozen: verify upstream seq monotonicity in `ModelStageRuntime`; a replayed cue is intentionally ignored, not a backend bug.
- Asset re-downloads every launch: remote cache dir changed or temp dir used; production must use path_provider app cache via `modelCacheDirectory`.

## Invariants

- One loaded model at a time per surface; `load` replaces and disposes the previous handle; `dispose` is idempotent (`NativeRenderTexture.isDisposed`).
- Backend decides expression blending; unmanaged blink/lip-sync morphs must survive an emotion switch — never zero all morphs.
- User models are supplied at runtime via the card descriptor; the license notes in `kModelRuntimes` state no model is bundled and Cubism Core is never committed. (A test fixture VRM exists — see Verification — it is not runtime content.)
- Native archive: build in repo root with `cargo build --locked -p anima-render --lib` (add `--release` for release) before linking the Linux plugin.

## Verification (scoped)

- VRM client gate (Flutter, mock platform channel — no GPU claimed): cwd `apps/flutter`, `flutter test test/vrm_desktop_integration_test.dart` — prerequisite: fixture `apps/flutter/test/fixtures/AvatarSample_A.vrm` present (path built from `Directory.current.parent.parent` in the test); drives `StageScreen → ModelStage → NativeModelSurface → ModelStageRuntime → MethodChannelModelBackend` over `org.moeru.airi/anima/model/vrm` and asserts the no-renderer platform fails loudly. Expect pass.
- VRM Rust gate (frozen C ABI, texture-registry double): cwd repo root, `cargo test --locked -p anima-render --test vrm_desktop_integration` — prerequisite: same fixture via `CARGO_MANIFEST_DIR/../../apps/flutter/test/fixtures/AvatarSample_A.vrm`; proves real RGBA8 pages/posed mesh/MToon/spring bones and sink round-trips, not platform paint.
- Support matrix/routing: cwd `apps/flutter`, `flutter test test/model_runtime_test.dart test/vrm_platform_backend_test.dart test/model_stage_router_test.dart test/stage_native_surface_test.dart` — expect pass.
- GPU/`Texture` paint cannot be proven headless; the human check is `flutter run -d linux` with a real VRM. State that limit instead of claiming visual verification from tests.
