---
name: airi-model-customizer
description: >-
  Trace model capability metadata and editing during the Rune migration: typed stage-model catalog reads, cue label resolution, card outfit persistence, and the missing dedicated catalog editor. Use legacy Flutter customizer code only to recover behavior requirements.
---

# Model metadata and customizer

The Rune app currently reads model catalog metadata but does not have a
standalone model customizer screen. Do not claim that labels, usable flags,
outfit slots or VFX mappings are editable until a Rune view and typed write
path exist.

## Current owners

- `StageModelSettings` is read through
  [`crates/anima-runtime/src/settings.rs`](../../../crates/anima-runtime/src/settings.rs)
  by `Stage::refresh` in
  [`apps/anima/src/stage/mod.rs`](../../../apps/anima/src/stage/mod.rs).
  The stage stores the catalog rows and uses them for descriptor lookup and
  cue capability matching.
- `playable_tag` accepts a case-insensitive raw key or label only when the row
  is usable (default true). It returns the raw key used by the backend. Empty
  capability lists preserve the incoming semantic tag; a non-empty list blocks
  unknown or disabled tags.
- Card-level outfits are edited by the card/library path in
  [`apps/anima/src/library.rs`](../../../apps/anima/src/library.rs) and are
  carried in the card document. `load_portrait` reads selected outfit ids for
  portrait layers. Native model playback receives no generic catalog-editor
  command.
- Placement and per-kind render options are read as typed settings in
  `Stage::refresh` (`PositioningSettings`, `SpineSettings`, `MmdSettings`, and
  `Live2dSettings`). They control the active surface, not catalog metadata.

## Required migration behavior

The old Flutter editor under
[`apps/flutter/lib/features/models`](../../../apps/flutter/lib/features/models)
and its stage capability reader under
[`apps/flutter/lib/features/stage`](../../../apps/flutter/lib/features/stage)
are comparison sources. Preserve these user-visible rules when implementing a
Rune editor:

- Match the requested catalog row by stable id. Never fall back to another
  model when the id is absent.
- Read and write the whole typed section while retaining sibling rows and
  unknown fields. A failed write must leave the view's draft and persisted
  values distinguishable.
- Reject malformed capability, outfit and VFX shapes rather than coercing
  untrusted values. Keep `rawKey` as identity; an empty display label falls
  back to it.
- Keep saved metadata separate from active playback. Renaming or disabling a
  catalog row changes future cue resolution, not a currently running backend
  frame. Card outfits are not model-catalog rows.
- Preserve licensing and asset ownership. Metadata cannot grant a renderer,
  download a model, or supply Cubism Core.

Until a Rune editor exists, route users through existing card/model selection
and report the missing editing capability explicitly. Do not copy
`model_customizer_screen.dart` into the app or reintroduce settings IPC.

## Debugging cue metadata

When a label appears not to work, inspect in order:

1. `Stage::descriptor` selected the expected catalog id or inline model.
2. The catalog row contains a JSON array of capability maps with string
   `rawKey`; malformed rows are intentionally not interpreted by the stage.
3. `playable_tag` sees `usable != false` and resolves label to raw key.
4. `Stage::accept_cue` has the expected actor, finite intensity and cue kind.
5. `worker::Player` receives an emotion only for `CueKind::Emotion`.

Motion and VFX labels never become facial morphs. A catalog label has no effect
on native playback unless it participates in this explicit cue path.

Read [`../../../AGENTS.md`](../../../AGENTS.md) and
[`../../../ARCHITECTURE.md`](../../../ARCHITECTURE.md) for typed ownership and
privacy rules. For active renderer lifecycle use
[`airi-character-rendering`](../airi-character-rendering/SKILL.md).

## Focused checks for the coordinator

- `cargo test --locked -p anima-app --features ui-test --test stage`
- `cargo test --locked -p anima-runtime --test app-stage-legacy`
- `cargo test --locked -p anima-runtime --test rendering-legacy`

The current stage target covers capability label resolution and cue filtering.
A Rune catalog-editor test is a migration gap, not something the old Flutter
widget tests can satisfy.
