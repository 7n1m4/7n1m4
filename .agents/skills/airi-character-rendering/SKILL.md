---
name: airi-character-rendering
description: >-
  Debug Rune model selection, native anima-render workers, textures, stale
  loads, Spine motion, lip sync and Tachie portraits. Trace VRM, MMD and Live2D rendering,
  Cubism Core availability and the retired Live2D DSL interpreter boundary.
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
  library. The worker calls `RenderBackend::try_create`, `load_with_options_in_cache`,
  `set_options`, `set_emotion`, `set_lip_sync`, `set_ambient_phase`,
  `render_rgba_into` and `dispose` directly.
- [`crates/anima-runtime/src/scenes.rs`](../../../crates/anima-runtime/src/scenes.rs)
  owns persisted scene entries and card/global selection. It does not own
  renderer handles or view pixels.

## Supported display paths

`ModelKind` in `stage/mod.rs` maps VRM, Live2D, Spine and MMD to
`BackendKind`. Tachie/portrait files use Rune `Pixels` directly and do not
create a native backend. A descriptor may be inline in the card's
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
both Spine and MMD loading, not the default desktop data directory.
See the [storage contract](../../../docs/data-catalog.md).

The render worker validates options as a JSON object before native loading.
Invalid options, unavailable backends, missing files, bad textures and render
failures become explicit stage errors. Live2D must remain unavailable with the
message that a user-fetched Cubism Core is required when the Core is absent.
Never bundle, mirror, fetch or infer a Cubism license or model asset.

## Live2D and the retired DSL

For `ModelKind::Live2d`, trace `renderer_for_stage::<Live2dSettings>()` in
`stage/mod.rs` to `Native::load` in `stage/worker.rs`. The direct backend uses
`anima-render`'s Cubism ABI. If `RenderBackend::is_available()` is false,
expect `CUBISM_REQUIRED`, never readiness or a fabricated frame. A licensed,
user-fetched Core and real asset are prerequisites for manual visual evidence.
Saved labels and [card outfit defaults](../airi-modular-outfits-system/SKILL.md)
are data, not executable manifest commands.

For historical parity only, `crates/anima-core/src/live2d_dsl/` retired in
w7387. `capture_dsl_groups` extracted nonempty model3 payloads;
`parse_command_chain` kept order and treated unknown verbs as no-ops.
`ReactiveVarStore` read absent variables as zero. `DslVirtualMachine` gated
selectors, bounded `NextMtn` hops and suspended for choices. `change_cos`
called a `Live2dPorts` host callback; it did not load a model. Neither it nor
`start_mtn` is a Rune API. There is no current `anima-core live2d_dsl` test
target. Trace retained behavior to its typed owner and Rune control rather
than recreating the VM, callback map, command bus or IPC.

## Frame and cue invariants

- The UI sees only the latest complete RGBA frame. Replaced frames recycle
  their buffers; no unbounded frame queue is allowed.
- `generation` and `visibility` fence late frames and stale loads. A model
  selected after a slow load must stay active; the late model is disposed and
  never announces readiness. Clear during load must leave no visible frame.
- `Player::pause` increments visibility, discards queued output and resets
  cadence. Resume starts with a bounded initial delta; it does not fast-forward
  animation while hidden.
- `Stage::spine_motion` in `stage/spine_motion.rs` handles Spine `Motion`
  before `Stage::accept_cue`. Literal catalog matches, even disabled ones,
  take precedence over `stop` and `#loop`. In `stage/worker/spine_motion.rs`,
  Stop clears earlier attempts; the last playable clip wins. A missing clip
  must not cancel a valid one or displace an expression with a status badge.
- `Stage::accept_cue` filters the remaining cues by actor, visibility and
  finite intensity. Only `Emotion` reaches the emotion sink. Other models'
  `Motion` cues are status labels; `Vfx` can add an aura.
- `shell.rs::poll_speech` sends the current reply's consumed `MouthPose` to
  `Stage::spoken_sample`. Check actor and increasing sequence, including quiet
  samples. `stage::spoken_level` handles resets and unscoped PCM; global meter
  and stop events cannot override a playing reply. Follow `Player::lip_sync`
  to `Native::mouth`: VRM and MMD use `set_visemes` for vowel weights or
  silence, otherwise the backend receives a clamped `set_lip_sync` level.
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
`anima-render` and [`anima-mmd`](../../../crates/anima-mmd) are native Rust code,
not Flutter-only references. Read [`../../../AGENTS.md`](../../../AGENTS.md)
and [`../../../ARCHITECTURE.md`](../../../ARCHITECTURE.md) before changing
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
