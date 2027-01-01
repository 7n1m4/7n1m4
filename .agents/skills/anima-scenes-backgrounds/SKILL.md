---
name: anima-scenes-backgrounds
description: >-
  Build and debug Rune stage scenes and backgrounds: profile-local SceneLibrary persistence, built-in asset seeding, global and per-card selection, safe image/tint decoding, and direct Rune stage composition. Legacy Flutter scenes are read-only behavior evidence.
---

# Rune scenes and backgrounds

Scene state is local to one profile. The runtime owns the durable scene library
and card document write-back; the Rune stage owns only the current view snapshot
and decoded pixels. There is no background gateway verb, remote image download,
or competing Flutter scene store.

## Owners and flow

- [`crates/anima-runtime/src/scenes.rs`](../../../crates/anima-runtime/src/scenes.rs)
  implements `SceneLibrary`, `SceneEntry`, atomic `scenes.json` writes, two
  bundled JPEGs, global `activeId`, and per-card `activeByCard` selections.
  `RuntimeHandle::scenes`, `select_scene`, `add_scene`, `remove_scene` and
  `seed_scene_for_card` are the typed operations.
- [`crates/anima-runtime/src/cards.rs`](../../../crates/anima-runtime/src/cards.rs)
  owns card document mutations. `set_card_background` writes
  `activeBackgroundId` into both `extensions.airi.active_state` and
  `extensions.airi.modules` mirrors while preserving the rest of the document.
- [`apps/anima/src/stage/mod.rs`](../../../apps/anima/src/stage/mod.rs) reads the
  card selection during `Stage::refresh`, seeds the runtime's per-card view,
  resolves the effective scene, decodes an image off the interactive path and
  paints image or ARGB tint behind the model. `scene_controls` calls typed
  runtime methods and refreshes after commit.

## Persistence invariants

- `SceneLibrary::open` rejects malformed entries, duplicate ids, non-absolute or
  remote image paths, symlinked support files and invalid kinds. It fails closed
  without replacing a broken `scenes.json` or seeding assets after a parse
  error.
- Writes use a private temporary file and atomic replacement. In-memory state is
  replaced only after persistence succeeds. A failed write cannot appear as a
  successful selection or removal.
- Built-ins are seeded into `support/builtins` only when absent. A stale file
  that still belongs to a built-in is repaired; a user entry reusing a built-in
  id is preserved. User scenes are never overwritten by seeding.
- `active_for(card)` uses the card override first, then the global selection.
  `active_for_card` intentionally omits the global fallback. `none` clears a
  card override or global selection according to the typed operation.
- Removing a scene clears every global and card reference to that id. Unknown
  removal is a no-op; unknown selection is an error.
- Tints accept six or eight hexadecimal digits and normalize six-digit input to
  opaque ARGB. Image scenes store a canonical absolute path and require a real
  regular file at add time; decode failure remains a visible stage error later.

## Stage behavior

A missing card selection shows the stage's no-model state. A selected but
unreadable image shows `stage-background-error` with Retry and Choose
background. The stage never silently substitutes a tint, bundled image, or
placeholder image for an active broken file. Model and background failures are
separate so a usable character can be diagnosed independently.

## Save for later or use now

- **Save** calls `add_scene` only. `AppEvent::ScenesChanged` refreshes the
  list. Check that the backdrop, global selection and card overrides stay
  unchanged. An image entry references the original file, not a copy. The
  picker must supply a usable local path; bytes alone are not an image path.
- **Use now** adds the entry, then applies it. Choosing a saved entry later
  skips the add. In both cases trace `set_card_background` for the active
  card or `select_scene` for the global background when no card is active.
  A successful add alone does not establish that selection succeeded.
- **Back during a pick:** discard a late picker result if its editor or
  target has changed. Distinguish that from a write already accepted by the
  runtime. Leaving the editor does not roll it back. Background and model
  changes share `Stage::saving`; after Quit, reopen the profile and inspect
  the saved entry and the effective selection separately.

## Historical comparison

The former Flutter implementation under
[`apps/flutter/lib/features/stage`](../../../apps/flutter/lib/features/stage)
and the old navigation card write-back are read-only comparison sources. Keep
its useful behavior: bundled scenes, per-card override precedence, explicit
clear, non-destructive user images and atomic persistence. Do not restore its
client-only store or invent a daemon/IPC background verb. All new work should
use the direct runtime methods above.

Read [`../../../AGENTS.md`](../../../AGENTS.md) and
[`../../../ARCHITECTURE.md`](../../../ARCHITECTURE.md) before changing profile
paths, persisted keys, image licensing or card document mirrors.

## Troubleshooting

- A listed scene that paints nothing: inspect `SceneEntry.image_path`, decode
  error state and the stage's effective `active_for(card)` selection.
- Selection changes after switching cards: verify `seed_scene_for_card` reads
  both card mirrors and that card write-back used `set_card_background`.
- A built-in changes unexpectedly: inspect `SceneLibrary::open`'s `builtin`
  flag/path repair condition before changing seeding.
- A failed save appears selected: inspect `persist` and the runtime write
  operation; do not mutate `SceneLibrary` before atomic commit.

## Focused checks for the coordinator

- `cargo test --locked -p anima-runtime --test scenes`
- `cargo test --locked -p anima-app --features ui-test --test stage`
- `cargo test --locked -p anima-runtime --test app-stage-legacy`

The scenes target covers reload, malformed input, builtin repair, symlink
rejection, atomic failure and card/global fallback. The app target covers the
Rune scene editor and backdrop states.
