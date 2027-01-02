---
name: anima-stage-rendering
description: >-
  Trace Rune stage composition, shell navigation, visibility, controls, sticker placement, scenes, cue overlays and offscreen PNG readiness, and debug model selection, native anima-render workers, textures, stale loads, lip sync and the three Open Avatar Stage paths: VRM (glTF 2.0) and Inochi2D via pure-Rust inox2d, both native, plus layered PNG Tachie portraits. Live2D/Cubism, Spine and MMD/PMX/VMD are purged from active code and manifests and must never be restored.
---

# Character rendering in Rune

`apps/anima` owns the Rune view and `crates/anima-runtime` owns profile
services. Native model work is direct in-process Rust through `anima-render`.
There is no WebSocket, daemon relay, Flutter method channel, or
`packages/flutter_anima_render` dependency in this path.

## Owners and lifecycle

- [`apps/anima/src/stage/mod.rs`](../../../apps/anima/src/stage/mod.rs) resolves
  the selected card descriptor, model catalog row, local cache path, placement,
  render options and background. `refresh` increments a generation before
  starting work; the completion callback drops results for an older generation.
- [`apps/anima/src/stage/worker.rs`](../../../apps/anima/src/stage/worker.rs)
  owns the lazy render thread, native handle, texture callback context and
  latest-frame mailbox. `Player::load` replaces the pending load, `clear`
  invalidates pending output, and `Drop` marks the worker quit without blocking
  the Rune thread on native teardown.
- [`crates/anima-render`](../../../crates/anima-render) is the native backend
  library. The worker calls `RendererBackend::try_create`, `load_with_options_in_cache`,
  `set_options`, `set_emotion`, `set_lip_sync`, `set_ambient_phase`,
  `render_rgba_into` and `dispose` directly.
- [`crates/anima-runtime/src/scenes.rs`](../../../crates/anima-runtime/src/scenes.rs)
  owns persisted scene entries and card/global selection. It does not own
  renderer handles or view pixels.

## Supported display paths

The Open Avatar Stage has exactly three paths, declared as `ModelKind { Vrm,
Inochi2d, Tachie }` in `stage/mod.rs`:

- **VRM** (glTF 2.0, 3D) → `BackendKind::Vrm = 0`.
- **Inochi2D** (`.inp`/`.inx`, 2D) via pure-Rust
  [`inox2d`](https://github.com/Inochi2D/inox2d), pinned rev
  `d4dd9dd7f16b775042cbda44370570abf9a8cf81`, BSD-2-Clause → `BackendKind::Inochi2D = 4`.
  Discriminants 1–3 stay reserved and are never renumbered.
- **Tachie** (layered PNG portraits) uses Rune `Pixels` directly and does not
  create a native backend.

`CatalogFormat { Vrm, Inochi2d }` selects the supported catalog families.
`BackendKind::from_wire` rejects unknown indices so a bad card fails loudly
instead of rendering the wrong format. `docs/design-vrm-only-build.md` is the
authoritative architecture record.

Live2D/Cubism, Spine and MMD/PMX/VMD are purged from active Rust/Rune code and
manifests: there is no Cubism SDK, no Spine C++ vendor tree and no D runtime/GC.
Never restore the purged `third-party/spine-runtimes`, root
`THIRD_PARTY_NOTICES.md` or root `LICENSES/`. Saved settings rows referencing
those formats (including the deleted sections `settings/spine`, `settings/mmd`,
`settings/live2d`) stay untouched through ignored-unknown-keys; do not passively
rewrite them.

A descriptor may be inline in the card's
`extensions.airi` document or refer to a catalog id in `StageModelSettings`.
The active state is preferred over the legacy `modules` mirror. Unknown catalog
ids, invalid source kinds, bad URLs and missing files produce user-safe errors.
A starter with an explicit no-body choice suppresses the profile fallback. A later
inline model or explicit card selection wins. Do not reinterpret an unknown ID,
malformed descriptor or unmarked card with empty IDs as a no-body choice.

Remote model URLs are offline-only in this app: `resolve_asset` looks up the
existing URL-keyed file beneath the profile cache, canonicalizes it, and
rejects a symlink escape or missing cache entry. It does not download. Local
`file://` values are percent-decoded and must resolve to a local path.

For an explicit mobile import, distinguish a transient document handle from a
saved path. [`models.rs`](../../../crates/anima-runtime/src/models.rs) stores a
bounded, self-contained asset under the profile's `support/models/` and resolves
its `model-asset:` reference on reopen. A file picker grant for one manifest does
not grant access to arbitrary sibling files. Keep the original file separate
from disposable ZIP extraction. Pass the owning profile's cache root through
both Inochi2D and VRM loading, not the default desktop data directory.
See the [storage contract](../../../docs/data-catalog.md).

The render worker validates options as a JSON object before native loading.
Invalid options, unavailable backends, missing files, bad textures and render
failures become explicit stage errors.

## Inochi2D rendering

`ModelKind::Inochi2d` resolves to `BackendKind::Inochi2D`; the worker's
`RendererBackend::try_create` is available when the selected puppet parses. The
current implementation is a pure-Rust CPU rasterizer in
[`crates/anima-render/src/inochi2d_native/`](../../../crates/anima-render/src/inochi2d_native)
(output from `params.rs` and `raster.rs`) behind the `RendererBackend` trait. It
feeds the stage worker's latest-frame RGBA mailbox with no extra copy. A native
wgpu Inochi2D renderer is a later, self-contained pass; it replaces the CPU
rasterizer behind the same trait and never changes the wire contract.

Unsupported puppet features and malformed puppets return explicit user-safe
errors, never a placeholder frame or a silently degraded render. `inox2d` is
used only as a pure-Rust parser and deformer: no `inox2d-opengl`, no fork, no
network fetch, and its BSD-2-Clause attribution is carried by the
`INOCHI2D_NOTICE` literal in `apps/anima/src/settings.rs`.

## Frame and cue invariants

- The UI sees only the latest complete RGBA frame. Replaced frames recycle
  their buffers; no unbounded frame queue is allowed.
- `generation` and `visibility` fence late frames and stale loads. A model
  selected after a slow load must stay active; the late model is disposed and
  never announces readiness. Clear during load must leave no visible frame.
- `Player::pause` increments visibility, discards queued output and resets
  cadence. Resume starts with a bounded initial delta; it does not fast-forward
  animation while hidden.
- `Stage::accept_cue` filters remaining cues by actor, visibility and
  finite intensity. Only `Emotion` reaches the emotion sink. Other models'
  `Motion` cues are status labels; `Vfx` can add an aura.
- `shell.rs::poll_speech` sends the current reply's consumed `MouthPose` to
  `Stage::spoken_sample`. Check actor and increasing sequence, including quiet
  samples. `stage::spoken_level` handles resets and unscoped PCM; global meter
  and stop events cannot override a playing reply. Follow `Player::lip_sync`
  to `Native::mouth`: VRM uses `set_visemes` for vowel weights or silence,
  otherwise the backend receives a clamped `set_lip_sync` level.
- `TextureBook` callback lifetime extends through backend destruction. A
  released texture is never used for a subsequent frame; dispose must release
  every registered texture exactly once.

## Portrait path

Tachie manifests are parsed and resolved in `load_portrait`. It supports a base
sprite, expression and mouth maps, blink sprite, ordered outfit layers, finite
scale and offsets. Images are bounded before decode. Relative manifest sprites
resolve beside the manifest; remote sprites still require the existing local
cache. Missing or malformed assets fail the selected model and never turn into
placeholder character pixels. Selected outfit ids come from the card document,
while the model catalog metadata is only used for cue capability lookup.

## Troubleshooting

- `stage-no-model` means no card/model was selected. `stage-model-error` means a
  selected asset or renderer failed. Keep these states distinct.
- A frame from the wrong character indicates a missing generation or visibility
  fence in `worker.rs`, not a Rune layout issue.
- Frozen emotion or mouth movement: inspect `AppEvent::Cue` and `poll_speech`
  in [`apps/anima/src/shell.rs`](../../../apps/anima/src/shell.rs), then
  `Stage::accept_cue`, `spoken_sample` and the worker's `Cues` mailbox.
- A blank native surface: inspect texture registration, `TextureBook::contains`,
  and `Player::poll`; do not add a plugin fallback or fabricate pixels.
- A model that renders briefly after navigation: verify `Stage::pause` and the
  shell's stage visibility gate. Hidden or non-stage views must stop cadence and
  clear transient cues while retaining the selection.

The [Flutter stage](../../../apps/flutter/lib/features/stage) and
[plugin](../../../packages/flutter_anima_render) are comparison evidence only.
`anima-render` is native Rust code, not a Flutter-only reference. Read [`../../../AGENTS.md`](../../../AGENTS.md#13-product-boundaries-security-and-licensing) before changing
licensing or ownership.

## Focused checks for the coordinator

- `cargo test --locked -p anima-app --features ui-test --test stage`
- `cargo test --locked -p anima-runtime --test rendering-legacy`
- `cargo test --locked -p anima-runtime --test rendering-legacy-d`
- `cargo test --locked -p anima-runtime --test rendering-legacy-e`
- `cargo test --locked -p anima-runtime --test rendering-legacy-f`
- `cargo test --locked -p anima-runtime --test rendering-legacy-g`
- `cargo test --locked -p anima-runtime --test rendering-legacy-h`
- `cargo test --locked -p anima-runtime --test rendering-legacy-i`

Use only the target that covers the changed behavior. Human visual validation
of actual GPU presentation remains manual on the operator's Wayland compositor.

## Merged from anima-stage-ui-surfaces

## Rune stage UI surfaces

The stage is one Rune view backed by one profile-owned runtime. The shell owns
navigation and event subscription; `Stage` owns view-local display state; the
runtime owns cards, typed settings, scenes and voice services. No daemon,
listener, wire event, Flutter renderer or plugin fallback belongs in this path.

### Surface map

| Surface | Current owner | Behavior |
| --- | --- | --- |
| Shell/navigation | [`apps/anima/src/shell.rs`](../../../apps/anima/src/shell.rs) | Screens, runtime subscription, card refresh, pause/resume and typed event routing |
| Stage composition | [`apps/anima/src/stage/mod.rs`](../../../apps/anima/src/stage/mod.rs) | Backdrop, model/portrait, cue badge or aura, control dock and scene panel |
| Native media | [`apps/anima/src/stage/worker.rs`](../../../apps/anima/src/stage/worker.rs) | Lazy `anima-render` worker, latest RGBA frame, texture callbacks and disposal |
| Durable scenes | [`crates/anima-runtime/src/scenes.rs`](../../../crates/anima-runtime/src/scenes.rs) | Built-ins, local image/tint entries and global/card selection |
| Typed settings | [`crates/anima-runtime/src/settings.rs`](../../../crates/anima-runtime/src/settings.rs) | Control strip, stage model, placement, captions and renderer options |

`Stage::backdrop` paints background, model/portrait, VFX aura and cue status.
An aura can accompany an Emotion as well as VFX.
A missing model is `stage-no-model`; a selected broken model is
`stage-model-error`; a real native frame is `stage-model-frame`. Never replace a
selected failure with a fabricated character or gradient.

### Lifecycle and event rules

- `shell::open` subscribes before reading the initial snapshot. A lagged event
  causes a reread rather than replaying stale commands.
- Bind turn effects to the actor admitted for the selected session and
  assistant message. A finished reply can start shared voice playback, never
  an independent player. Only the job's consumed samples can advance captions;
  a global level event cannot identify the spoken sentence.
- Settings, card and scene invalidations call `Stage::refresh`. Refresh bumps a
  generation, performs blocking decode/native preparation off the Rune frame,
  and rejects superseded results.
- Navigation to Stage or Chat resumes the renderer. Other screens, window
  invisibility and explicit hidden state pause cadence. Reduced motion keeps a
  mapped aura static instead of animating it, while retaining selected card and
  scene; non-reduced motion can animate the aura.
- `character_visible` is true only for actual mounted native pixels or a loaded
  portrait, with no errors, while Stage/Chat is visible and unpaused. Loading
  and placeholders do not count as a character.

### Controls and scenes

The control dock is rendered by `controls`; it filters typed
`ControlStripSettings`, keeps supported action order, and uses direct Rune
navigation or runtime updates. The background panel calls `SceneLibrary`
operations and refreshes after successful writes. See
[`anima-controlstrip-customizer`](../anima-controlstrip-customizer/SKILL.md) and
[`anima-scenes-backgrounds`](../anima-scenes-backgrounds/SKILL.md) for the detailed
contracts.

- [Captions](../anima-caption-subsystem/SKILL.md) belong to the current reply.
  Floating text can follow the visible VRM frame's `head_uv`; without a usable
  anchor or follow strength it uses the fixed stage position.
- [Model controls](../anima-model-customizer/SKILL.md) edit catalog metadata.
  They neither choose a different playback model nor change a card's outfits.
- [Stickers](../../../apps/anima/src/stage/stickers.rs) use the profile's
  [typed library](../../../crates/anima-runtime/src/stickers.rs). List metadata
  without loading every BLOB. Decode bounded previews off the frame thread.
  Keep original bytes for retrieval. On a replacement or deletion, suspend
  input until the cached revision is checked. [Placements](../../../apps/anima/src/stage/stickers/overlay.rs)
  are temporary: moving, expiring or dismissing a copy is not a library edit.
  Confirm deletion separately. A confirmed write must finish even after Back.

### Cues and media invariants

`Stage::accept_cue` rejects wrong actors, empty tags, non-finite intensity and
paused/hidden state, then maps a usable catalog label to its raw key. Emotion
can reach the native worker and may carry a saved mood aura; Motion is a status
label and VFX can add an aura. The purged Spine path is gone, so no cue kind
reaches a motion-clip resolver. A later accepted badge replaces the prior effect;
expiry is keyed to the current Rune deadline, and an emotion aura remains when
its playable morph is absent. The worker owns native handles and recycles only
the latest complete frame. Late loads are disposed and cannot mount after a
newer selection or clear.

Preserve native and model licenses. VRM, Inochi2D and Tachie are the only live
paths; do not bundle, download, mirror or infer proprietary model data, and do
not re-add a licensed engine (Cubism, Spine, MMD) that was deliberately purged.

### Deterministic evidence and capture

Rune's pinned revision exposes `Tx::capture_frame` and
`Tx::capture_frame_rect` in its `rune-el` frame capture module. They capture the
next rendered frame asynchronously and deliver straight sRGB RGBA8
`FramePixels`; `FramePixels::to_png()` returns PNG bytes or `None` for invalid
pixel dimensions. `CaptureError` reports closed windows, unsupported surfaces
or formats, device loss and other readback failures. A headless `--snap` plus
`App::settle_ready` waits on an app-owned predicate, but times out explicitly.
Check `settle.ready` and `settle.timedOut` in the paired tree when using a
predicate. `RUNE_CPU_FIRST=only` requests CPU rasterization for eligible scenes,
including CPU-capable compositors. GPU-only compositors, GPU sinks, HDR or
unsupported effects can require a different path. Inspect the render log.
The pinned Rune CPU subtree capture can draw a non-quarter-turn layer without
its rotation. Check a marked off-center pixel at an exact quarter turn; a
changed angle label alone is not visual evidence of arbitrary rotation.

For stage capture, a readiness predicate must wait until resolution and native
loading finish, then require either a terminal error or a mounted portrait/frame:

```text
!state.stage.resolving
&& !state.stage.player.loading()
&& (state.stage.error.is_some()
    || state.stage.player.error().is_some()
    || state.stage.player.pixels().is_some()
    || state.stage.portrait.as_ref().is_some_and(|p| p.base.is_some()))
```

For visual model evidence, additionally require
`stage::character_visible(state)`. Capture failure or a timeout is reported as
failure; do not call a semantic `Runtime::frame` or accessibility tree a PNG or
GPU proof. Actual native visual acceptance remains manual on the operator's
Wayland compositor.

### Historical comparison

The former Flutter paths under
[`apps/flutter/lib/features/stage`](../../../apps/flutter/lib/features/stage),
[`apps/flutter/lib/features/models`](../../../apps/flutter/lib/features/models),
[`apps/flutter/lib/legacy/captions`](../../../apps/flutter/lib/legacy/captions),
[`apps/flutter/lib/legacy/stickers`](../../../apps/flutter/lib/legacy/stickers) and
[`packages/flutter_anima_render`](../../../packages/flutter_anima_render) are
read-only references. For the current in-process Rust backends and open-avatar
licensing see [character rendering](../anima-stage-rendering/SKILL.md).
A plugin, gateway, transport event or second state owner is not a Rune fallback.

Read [`../../../AGENTS.md`](../../../AGENTS.md#17-runtime-ownership-concurrency-and-service-lifetimes) before changing stage
ownership, persisted keys, lifecycle or licensing.

### Focused checks for the coordinator

- `cargo test --locked -p anima-app --features ui-test --test stage --test stage_studio --test stickers --test sticker_placement`
- `cargo test --locked -p anima-runtime --test stickers`
- `cargo test --locked -p anima-runtime --test app-stage-legacy`
- `cargo test --locked -p anima-runtime --test rendering-legacy`
- `cargo test --locked -p anima-runtime --test scenes`

The offscreen PNG workflow in [anima-wave-parity](../anima-wave-parity/SKILL.md) uses
`--snap` and `--tree` without a live surface or a `FramePixels` callback.
Inspect both the visible result and its corresponding stage state.

