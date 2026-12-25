---
name: airi-controlstrip-customizer
description: >-
  Trace the Rune stage control strip and typed ControlStripSettings: visible action filtering, collapse and navigation, background entry, and the remaining gap for a dedicated metadata customizer. Historical Flutter control-strip behavior is comparison evidence only.
---

# Rune stage controls

The current Rune stage has a compact in-stage control dock. It is rendered and
mutated in [`apps/anima/src/stage/mod.rs`](../../../apps/anima/src/stage/mod.rs),
with typed settings supplied by
[`crates/anima-runtime/src/settings.rs`](../../../crates/anima-runtime/src/settings.rs).
There is no separate control-strip window, IPC dispatcher, or Flutter plugin
surface.

## Current path

1. `Stage::refresh` reads `ControlStripSettings` with
   `RuntimeHandle::settings` and stores a snapshot in `Stage::strip`.
2. `control_ids` turns the stored button list into a deduplicated, supported
   action list. Disabled rows and `enabled_buttons` false entries are removed.
   The default legacy button shape is translated to the current `mic` and
   `chat` controls. Unknown ids never render.
3. `controls` builds the dock. It always provides the window drag grip. A
   collapsed strip exposes only `stage-expand`; expanding is a typed
   `RuntimeHandle::update::<ControlStripSettings>` that sets `collapsed = false`.
4. Supported ids navigate directly: `mic` opens Voice, `chat` opens Chat,
   `actor`/`actor-characters` opens Cards, `settings` opens Settings,
   `stage-atmosphere` opens the scene panel, and `stage` hides or shows the
   character locally. The stage visibility button pauses the render worker and
   clears transient cue/mouth state while hidden.
5. Background actions use `scene_controls`, which calls typed runtime scene
   methods. It does not mutate a second local settings store.

The current Rune controls do not implement a standalone catalog editor and do
not render captions, actor panels or atmosphere presets as independent
controls. `caption` is not a Rune action. Do not advertise an action whose
handler does not exist.

## Invariants

- Stored order is preserved after filtering, then duplicate ids are removed.
  A disabled control cannot reappear because a different entry uses its id.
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
  `enabled_buttons`, the default translation in `control_ids`, and duplicate
  filtering before changing the view.
- Expand does not persist: trace `RuntimeHandle::update` for
  `ControlStripSettings`; the update is serialized by the runtime write gate.
- Character remains animated while hidden: inspect the `stage` handler in
  `controls`, `stage::pause` in `apps/anima/src/stage/mod.rs`, and shell
  navigation pause handling.
- Background action looks stale: use `Stage::refresh` after the scene runtime
  operation and verify `SceneLibrary` selection, rather than adding another
  control-strip cache.

## Focused checks for the coordinator

- `cargo test --locked -p anima-app --features ui-test --test stage`
- `cargo test --locked -p anima-runtime --test scenes`
- `cargo test --locked -p anima-runtime --test app-stage-legacy`

The stage target covers control visibility, navigation and background editor
mounting. The runtime scenes target covers atomic persistence and card/global
selection. A dedicated Rune catalog-editor test is unavailable until that
editor exists.

## Related paths

- Stage composition and lifecycle: [`airi-stage-ui-surfaces`](../airi-stage-ui-surfaces/SKILL.md)
- Scene persistence: [`airi-scenes-backgrounds`](../airi-scenes-backgrounds/SKILL.md)
- Typed settings: [`crates/anima-runtime/src/settings.rs`](../../../crates/anima-runtime/src/settings.rs)
