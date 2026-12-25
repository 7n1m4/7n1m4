---
name: airi-stage-ui-surfaces
description: >-
  Build and debug the in-process Rune stage: shell navigation, stage composition, native model and portrait display, cues, control dock, local scenes, pause lifecycle, and deterministic semantic or PNG capture. Legacy Flutter surfaces are comparison evidence only.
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

`Stage::backdrop` paints background, model/portrait, VFX aura and non-emotion
cue status. A missing model is `stage-no-model`; a selected broken model is
`stage-model-error`; a real native frame is `stage-model-frame`. Never replace a
selected failure with a fabricated character or gradient.

## Lifecycle and event rules

- `shell::open` subscribes before reading the initial snapshot. A lagged event
  causes a reread rather than replaying stale commands.
- `AppEvent::Cue` is filtered to the selected session/card before
  `stage::cue`. `AppEvent::Voice` levels go only to `stage::spoken_level`.
  `TurnFinished` starts shared voice playback, not an independent stage audio
  owner.
- Settings, card and scene invalidations call `Stage::refresh`. Refresh bumps a
  generation, performs blocking decode/native preparation off the Rune frame,
  and rejects superseded results.
- Navigation to Stage or Chat resumes the renderer. Other screens, window
  invisibility, explicit hidden state and reduced motion pause cadence and
  clear transient cue/mouth effects while retaining selected card and scene.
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

The stage currently has no caption overlay or model catalog editor. It reads
caption settings only as part of the registered typed settings surface, and it
uses catalog metadata for cue capability resolution. These are explicit
migration gaps; do not copy Flutter widgets or add a string action bus to hide
them.

## Cues and media invariants

`Stage::accept_cue` rejects wrong actors, empty tags, non-finite intensity and
paused/hidden state, then maps a usable catalog label to its raw key. Emotion
reaches the native worker; Motion remains a status label and VFX can add an
aura. Cue expiry is generation-fenced. The worker owns native handles and
recycles only the latest complete frame. Late loads are disposed and cannot
mount after a newer selection or clear.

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
[`apps/flutter/lib/features/stickers`](../../../apps/flutter/lib/features/stickers),
[`crates/anima-render`](../../../crates/anima-render),
[`crates/anima-mmd`](../../../crates/anima-mmd), and
[`packages/flutter_anima_render`](../../../packages/flutter_anima_render) are
read-only references until behavior is deliberately relocated. They do not
authorize a plugin, gateway, transport event or second state owner in Rune.

Read [`../../../AGENTS.md`](../../../AGENTS.md) and
[`../../../ARCHITECTURE.md`](../../../ARCHITECTURE.md) before changing stage
ownership, persisted keys, lifecycle or licensing.

## Focused checks for the coordinator

- `cargo test --locked -p anima-app --features ui-test --test stage`
- `cargo test --locked -p anima-runtime --test app-stage-legacy`
- `cargo test --locked -p anima-runtime --test rendering-legacy`
- `cargo test --locked -p anima-runtime --test scenes`

The [offscreen PNG runbook](../../../docs/agents/hillclimb-runbook.md) uses
`--snap` and `--tree` without a live surface or a `FramePixels` callback.
Inspect both the visible result and its corresponding stage state.
