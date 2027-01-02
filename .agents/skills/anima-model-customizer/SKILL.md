---
name: anima-model-customizer
description: >-
  Trace the Rune model catalog editor: target and revision checks, capability labels and usable flags, outfit slots, VFX bindings, cue consumption and the independent card wardrobe.
---

# Model metadata and customizer

Start in [`stage/customizer.rs`](../../../apps/anima/src/stage/customizer.rs).
The editor selects a catalog entry by ID, not the first available model. Its
selection is not a playback change. Trace `RuntimeHandle::model_catalog` and
`edit_model` in [`models.rs`](../../../crates/anima-runtime/src/models.rs).
The writer compares the original descriptor with the latest matching row
before committing. A missing, changed or ambiguous row requires a reload;
never recreate or retarget it. Preserve unknown fields and unrelated edits.

## Current owners

- `StageModelSettings` is read through
  [`crates/anima-runtime/src/settings.rs`](../../../crates/anima-runtime/src/settings.rs)
  by `Stage::refresh` in
  [`apps/anima/src/stage/mod.rs`](../../../apps/anima/src/stage/mod.rs).
  The stage stores the catalog rows and uses them for descriptor lookup and
  cue capability matching.
- [`Discover Avatars`](../../../apps/anima/src/settings/discover.rs) browses without writing.
  [`Display Models`](../../../apps/anima/src/settings/display.rs) can change the
  profile default. Guard both the selected row and the previous default before
  committing. Resolve an explicit character choice separately; neither a stale
  catalog ID nor an ambiguous match is permission to substitute another model.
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
  `Stage::refresh` (`PositioningSettings` and the active `Vrm`/`Inochi2d`
  options from `render_options.rs`). They control the active surface, not
  catalog metadata. The deleted `settings/spine`, `settings/mmd` and
  `settings/live2d` sections are intentionally unreadable: old rows survive
  through ignored-unknown-keys and are never passively rewritten.

## Editing invariants

The old Flutter editor under
[`apps/flutter/lib/features/models`](../../../apps/flutter/lib/features/models)
and its stage capability reader under
[`apps/flutter/lib/features/stage`](../../../apps/flutter/lib/features/stage)
are comparison sources. Check these rules in the current editor:

- Match the requested catalog row by stable id. Never fall back to another
  model when the id is absent.
- Use the scoped edit rather than serializing a projected catalog back over
  the whole section. Show committed counts and retain the draft on failure.
 - Reject malformed capability, outfit and VFX shapes rather than coercing
   untrusted values. Keep `rawKey` as identity; an empty display label falls
   back to it. A malformed catalog disables editing and preserves the stored
   row; a refused write leaves the committed row and its unknown fields intact
   until a successful retry. Typed format families choose the supported tabs;
   do not require legacy Flutter literal labels. `CatalogFormat` is only `Vrm` or
   `Inochi2d` and `ModelKind` is only `Vrm`, `Inochi2d` or `Tachie`; Tachie rows
   have no editable catalog format.
 - Keep saved metadata separate from active playback. Renaming or disabling a
   catalog row changes future cue resolution, not a currently running backend
   frame. Card outfits are not model-catalog rows.
 - Preserve licensing and asset ownership. Metadata cannot grant a renderer,
  download a model, or re-add a purged engine. Live2D/Cubism, Spine and
  MMD/PMX/VMD are no longer catalog formats and must not reappear as
  unavailable-but-selectable rows.
 - `supports_outfits()` is VRM-only; `supports_vfx()` accepts `Vrm | Inochi2d`.
   Do not widen outfits to Inochi2D.

Check the model format before diagnosing a missing tab. Unsupported formats
are not editable. The live formats are VRM (glTF 2.0) and Inochi2D
(`.inp`/`.inx` via pure-Rust `inox2d`, pinned rev
`d4dd9dd7f16b775042cbda44370570abf9a8cf81`, BSD-2-Clause); Tachie portraits are
card-level, not catalog rows. For outfits verify the eight-slot limit, parsed mesh names,
default selection and deletion confirmation. For effects verify a reset after
reloading and check that another binding survived unchanged. Missing effect
mappings display defaults but must remain absent on unrelated edits. Only an
explicit effect change initializes them. A sparse map is not a missing map.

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

Read [`../../../AGENTS.md`](../../../AGENTS.md#12-repository-and-dependency-direction) for typed ownership and
privacy rules. For active renderer lifecycle and the authoritative
`docs/design-vrm-only-build.md` architecture record use
[`anima-stage-rendering`](../anima-stage-rendering/SKILL.md).

Inochi2D attribution lives in the `INOCHI2D_NOTICE` literal in
`apps/anima/src/settings.rs`. Never restore the purged
`third-party/spine-runtimes`, root `THIRD_PARTY_NOTICES.md` or root `LICENSES/`,
and never run `scripts/anima_notices.py` as a gate (it hard-fails on those
intentionally absent root files).

## Focused checks for the coordinator

- `cargo test --locked -p anima-app --features ui-test --test model_customizer --test stage`
- `cargo test --locked -p anima-runtime --test models`
- `cargo test --locked -p anima-runtime --test app-stage-legacy`
- `cargo test --locked -p anima-runtime --test rendering-legacy`

Use the `model-customizer` capture for labels and counts. Verify the edited
row after reload and its effect on a future stage cue separately.
