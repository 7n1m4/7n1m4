---
name: anima-controlstrip-customizer
description: >-
  Trace the Rune dock and Stage controls editor, stable button order, collapsed state, edge selection, compact reset and typed actions on desktop and mobile.
---

# Rune stage controls

The current Rune stage has a compact in-stage control dock. It is rendered and
mutated in [`apps/anima/src/stage/mod.rs`](../../../apps/anima/src/stage/mod.rs),
with typed settings supplied by
[`crates/anima-runtime/src/settings.rs`](../../../crates/anima-runtime/src/settings.rs).
There is no separate control-strip window, IPC dispatcher, or Flutter plugin
surface.

## Current path

1. Follow the independent `ControlStripSettings` refresh in `stage/mod.rs`.
   A failed model load must not strand navigation or hide recovery actions.
2. Open **Stage controls** from Settings or the stage. The editor in
   [`stage/strip.rs`](../../../apps/anima/src/stage/strip.rs) moves rows by
   stable ID, not visible index. Inclusion, four dock edges, collapse and
   reset are drafts until Save. Cancel and Back leave the stored strip alone.
3. Check compact defaults separately from a sparse custom list. Canonicalize
   aliases before filtering disabled rows. Keep unknown entries and metadata
   on write, but never render a button with no working action.
   Fill missing actions as disabled only when the user edits a valid
   sparse list. An invalid edge or malformed list can force the visible
   dock open for recovery; it cannot authorize overwriting the saved row.
   Retry after correction.
4. Verify the result on the actual stage. The caption action changes the
   caption preference, not character visibility. The character action pauses
   the renderer when hidden. Chat, Cards, Voice, Settings and the background
   panel have their own local handlers. A collapsed dock must retain Expand;
   short or narrow panes must keep the grip and More reachable.

## Invariants

- The first canonical row determines order and inclusion. A disabled control
  cannot reappear because a second entry uses an alias.
- A background tint is a draft until Save. Changing it clears old success
  feedback; partial hex input must not change the dock. Favoriting the current
  character updates the global card list, not the per-character favorite maps.
  Never apply a stale favorite edit to a newly selected character.
- Collapsing is persisted through the typed settings update; open menus and
  panel state are view-local. A failed update leaves the prior visible state and
  reports safe feedback.
- `Stage::hidden`, shell screen selection and `Stage::paused` are separate:
  hiding keeps the selected card/model/scene, while leaving Stage or Chat pauses
  native cadence. Do not use a control-strip toggle as a substitute for shell
  lifecycle handling.
- Controls never expose paths, provider credentials, or raw runtime errors.
  Settings failures are safe `RuntimeError`/view messages.
- Stage action callbacks run on the Rune side and call direct typed methods.
  Never introduce a generic action string router or an in-process wire format.

## Historical comparison and migration

The former Flutter implementation under
[`apps/flutter/lib/features/stage`](../../../apps/flutter/lib/features/stage)
and [`apps/flutter/lib/features/settings`](../../../apps/flutter/lib/features/settings)
contains the old catalog editor and daemon `control_strip.dispatch` behavior.
Use it to inventory retained user behavior only. The old ids `stage`,
`caption`, `chat`, `actor`, `mic` and `atmosphere` do not automatically become
Rune actions. Port each action to a typed Rune handler or classify it as an
intentional gap. The old `stage_control_strip.dart` and
`stage_control_strip_state.dart` are not implementation dependencies.

Read [`../../../AGENTS.md`](../../../AGENTS.md) and
[`../../../ARCHITECTURE.md`](../../../ARCHITECTURE.md): Rune has one local
runtime and no daemon, gateway, method channel or fallback client.

## Troubleshooting

- Wrong visible buttons: inspect `ControlStripSettings.buttons`,
  `enabled_buttons`, compact defaults and alias filtering before changing the
  view. On Save, merge against the latest row, retaining other settings.
- Expand does not persist: trace `RuntimeHandle::update` for
  `ControlStripSettings`; the update is serialized by the runtime write gate.
- Character remains animated while hidden: inspect the `stage` handler in
  `controls`, `stage::pause` in `apps/anima/src/stage/mod.rs`, and shell
  navigation pause handling.
- Background action looks stale: use `Stage::refresh` after the scene runtime
  operation and verify `SceneLibrary` selection, rather than adding another
  control-strip cache.

## Focused checks for the coordinator

- `cargo test --locked -p anima-app --features ui-test --test control_strip --test stage --test settings --test adaptive`
- `cargo test --locked -p anima-runtime --test scenes`
- `cargo test --locked -p anima-runtime --test app-stage-legacy`

Compare the `strip-settings` capture with the stage after reopening the same
profile. The preview alone cannot establish persistence or action order.

## Related paths

- Stage composition and lifecycle: [`anima-stage-rendering`](../anima-stage-rendering/SKILL.md)
- Scene persistence: [`anima-scenes-backgrounds`](../anima-scenes-backgrounds/SKILL.md)
- Typed settings: [`crates/anima-runtime/src/settings.rs`](../../../crates/anima-runtime/src/settings.rs)
