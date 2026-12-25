---
name: airi-live2d-dsl-interpreter
description: >-
  Historical pointer for the retired Live2D DSL interpreter. Explain its retirement, preserve provenance, and route current Live2D work to the direct Rune stage worker and licensed anima-render backend; never recreate the old VM or an IPC transport.
---

# Live2D DSL interpreter: retired

The former DSL VM is retired. The old
`crates/anima-core/src/live2d_dsl/` tree, `DslVirtualMachine`, `Live2dPorts`,
manifest command parser and reactive var store are not a current implementation
surface. Do not add callers, re-export the VM, or rebuild a second interpreter
for the Rune migration.

## Current Live2D path

- [`apps/anima/src/stage/mod.rs`](../../../apps/anima/src/stage/mod.rs) resolves
  a card or catalog descriptor to `ModelKind::Live2d`, validates the local
  asset/cache path and serializes `Live2dSettings` for the renderer.
- [`apps/anima/src/stage/worker.rs`](../../../apps/anima/src/stage/worker.rs)
  sends direct typed calls through `RenderBackend`: load, options, emotion,
  lip sync, ambient phase, frame and dispose. The worker has no DSL command
  parser or callback port map.
- [`crates/anima-render`](../../../crates/anima-render) contains the current
  native Live2D backend and its C++ Cubism ABI. It is only usable with a
  user-fetched Cubism Core when the build/runtime licensing gate is satisfied.
  The Core is never downloaded, bundled, mirrored or committed.
- Live2D model metadata, saved expression labels and outfits belong to card or
  catalog persistence. They do not imply that a DSL command is executable.

The legacy Flutter renderer and plugin trees are read-only comparison roots:
[`apps/flutter/lib/features/stage`](../../../apps/flutter/lib/features/stage),
[`crates/anima-render`](../../../crates/anima-render), and
[`packages/flutter_anima_render`](../../../packages/flutter_anima_render). A
Flutter method channel or the old `change_cos`/`start_mtn` grammar is not a Rune
API.

## Retired behavior kept as provenance

Historical records may mention these concepts:

- `capture_dsl_groups` extracted non-empty DSL payloads from a model3 manifest.
- `parse_command_chain` preserved command order and made unknown verbs no-ops.
- `ReactiveVarStore` evaluated conditions and mutations with absent variables
  reading as zero.
- `DslVirtualMachine` applied selector gates, bounded `NextMtn` hops and
  suspended on choices; `change_cos` only called a host port and did not load a
  model itself.

These details explain old behavior during parity review. They do not justify a
new VM, a generic command bus, or a port callback abstraction. If a retained
user-visible behavior is required, define a typed runtime operation and direct
Rune action at its real owner, then record the old grammar as comparison data.

## Failure and licensing rules

An absent Cubism Core is a visible unavailable state. `Native::load` must not
claim readiness or fabricate a frame when `RenderBackend::is_available()` is
false. A stale or superseded Live2D load is disposed by the worker generation
fence. Emotion and lip-sync cues are bounded typed values; motion/VFX remain
separate stage channels.

Read [`../../../AGENTS.md`](../../../AGENTS.md) and
[`../../../ARCHITECTURE.md`](../../../ARCHITECTURE.md) before touching native
rendering or license boundaries. For current implementation guidance use
[`airi-character-rendering`](../airi-character-rendering/SKILL.md), not this
historical pointer.

## Focused checks for the coordinator

- `cargo test --locked -p anima-app --features ui-test --test stage`
- `cargo test --locked -p anima-runtime --test rendering-legacy`
- `cargo test --locked -p anima-runtime --test rendering-legacy-i`

There is no valid `anima-core live2d_dsl` test target in the Rune path. Human
verification of a real Live2D asset requires the operator's licensed,
user-fetched Core and Wayland compositor; a headless semantic tree cannot prove
GPU presentation.
