---
name: airi-stage-ui-surfaces
description: >-
  Trace Rune stage composition, shell navigation, visibility, controls,
  sticker placement, scenes, cue overlays and offscreen PNG readiness.
  Use airi-character-rendering for native backend loading, textures and disposal.
---

# Rune stage UI surfaces

The stage is one Rune view backed by one profile-owned runtime. The shell owns
navigation and event subscription; `Stage` owns view-local display state; the
runtime owns cards, typed settings, scenes and voice services. No daemon,
listener, wire event, Flutter renderer or plugin fallback belongs in this path.

## Surface map

| Surface | Current owner | Behavior |
| --- | --- | --- |
| Shell/navigation | [`apps/anima/src/shell.rs`](../../../apps/anima/src/shell.rs) | Screens, runtime subscription, card refresh, pause/resume and typed event routing |
| Stage composition | [`apps/anima/src/stage/mod.rs`](../../../apps/anima/src/stage/mod.rs) | Backdrop, model/portrait, cue badge or aura, control dock and scene panel |
| Native media | [`apps/anima/src/stage/worker.rs`](../../../apps/anima/src/stage/worker.rs) | Lazy `anima-render` worker, latest RGBA frame, texture callbacks and disposal |
| Durable scenes | [`crates/anima-runtime/src/scenes.rs`](../../../crates/anima-runtime/src/scenes.rs) | Built-ins, local image/tint entries and global/card selection |
| Typed settings | [`crates/anima-runtime/src/settings.rs`](../../../crates/anima-runtime/src/settings.rs) | Control strip, stage model, placement, captions and renderer options |

`Stage::backdrop` paints background, model/portrait, VFX aura and cue status.
An aura can accompany an Emotion as well as VFX. Spine motion bypasses the badge.
A missing model is `stage-no-model`; a selected broken model is
`stage-model-error`; a real native frame is `stage-model-frame`. Never replace a
selected failure with a fabricated character or gradient.

## Lifecycle and event rules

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

## Controls and scenes

The control dock is rendered by `controls`; it filters typed
`ControlStripSettings`, keeps supported action order, and uses direct Rune
navigation or runtime updates. The background panel calls `SceneLibrary`
operations and refreshes after successful writes. See
[`airi-controlstrip-customizer`](../airi-controlstrip-customizer/SKILL.md) and
[`airi-scenes-backgrounds`](../airi-scenes-backgrounds/SKILL.md) for the detailed
contracts.

- [Captions](../airi-caption-subsystem/SKILL.md) belong to the current reply.
  Floating text can follow the visible VRM frame's `head_uv`; without a usable
  anchor or follow strength it uses the fixed stage position.
- [Model controls](../airi-model-customizer/SKILL.md) edit catalog metadata.
  They neither choose a different playback model nor change a card's outfits.
- [Stickers](../../../apps/anima/src/stage/stickers.rs) use the profile's
  [typed library](../../../crates/anima-runtime/src/stickers.rs). List metadata
  without loading every BLOB. Decode bounded previews off the frame thread.
  Keep original bytes for retrieval. On a replacement or deletion, suspend
  input until the cached revision is checked. [Placements](../../../apps/anima/src/stage/stickers/overlay.rs)
  are temporary: moving, expiring or dismissing a copy is not a library edit.
  Confirm deletion separately. A confirmed write must finish even after Back.

## Cues and media invariants

`Stage::spine_motion` routes Spine motion attempts to the worker without
replacing the current expression or claiming playback. For other cues,
`Stage::accept_cue` rejects wrong actors, empty tags, non-finite intensity and
paused/hidden state, then maps a usable catalog label to its raw key. Emotion
can reach the native worker and may carry a saved mood aura; non-Spine Motion
is a status label and VFX can add an aura. A later accepted badge replaces the prior effect;
expiry is keyed to the current Rune deadline, and an emotion aura remains when
its playable morph is absent. The worker owns native handles and recycles only
the latest complete frame. Late loads are disposed and cannot mount after a
newer selection or clear.

Preserve native and model licenses. Live2D remains unavailable without the
user-fetched Cubism Core. Do not bundle, download, mirror or infer proprietary
model data.

## Deterministic evidence and capture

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

## Historical comparison

The former Flutter paths under
[`apps/flutter/lib/features/stage`](../../../apps/flutter/lib/features/stage),
[`apps/flutter/lib/features/models`](../../../apps/flutter/lib/features/models),
[`apps/flutter/lib/legacy/captions`](../../../apps/flutter/lib/legacy/captions),
[`apps/flutter/lib/legacy/stickers`](../../../apps/flutter/lib/legacy/stickers) and
[`packages/flutter_anima_render`](../../../packages/flutter_anima_render) are
read-only references. For the current in-process Rust backend and Live2D
licensing see [character rendering](../airi-character-rendering/SKILL.md).
A plugin, gateway, transport event or second state owner is not a Rune fallback.

Read [`../../../AGENTS.md`](../../../AGENTS.md) and
[`../../../ARCHITECTURE.md`](../../../ARCHITECTURE.md) before changing stage
ownership, persisted keys, lifecycle or licensing.

## Focused checks for the coordinator

- `cargo test --locked -p anima-app --features ui-test --test stage --test stage_studio --test stickers --test sticker_placement`
- `cargo test --locked -p anima-runtime --test stickers`
- `cargo test --locked -p anima-runtime --test app-stage-legacy`
- `cargo test --locked -p anima-runtime --test rendering-legacy`
- `cargo test --locked -p anima-runtime --test scenes`

The [offscreen PNG runbook](../../../docs/agents/hillclimb-runbook.md) uses
`--snap` and `--tree` without a live surface or a `FramePixels` callback.
Inspect both the visible result and its corresponding stage state.
