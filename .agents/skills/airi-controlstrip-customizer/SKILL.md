---
name: airi-controlstrip-customizer
description: >-
  Build/debug Flutter stage control strip and its settings-screen customizer: catalog order, enabled buttons, docked edge, collapsed/panel state, daemon settings round-trip. Not a floating window; embedded ModelCustomizer uses airi-model-customizer.
---

# AIRI Control Strip Customizer

Flutter-only surface. The strip is an in-stage pill plus a settings-screen editor over the same daemon-owned `control-strip` settings section. There is no separate window, no non-Flutter page, and no inter-process event bus for it.

## Owners

- `apps/flutter/lib/features/stage/stage_control_strip.dart` — `StageControlStrip` (dumb `StatelessWidget`), `StageStripAction(buttonId)`. Renders `state.activeButtons`, `_alignment(state.edge)`, collapsed `__expand` notch. Reports taps via `onAction`; never mutates state or calls the daemon.
- `apps/flutter/lib/features/stage/stage_control_strip_state.dart` — `StageControlStripState`, `StageStripEdge`, `kStageStripCatalog`, `kDefaultStageStripButtons`, `StageControlStripSettings.fromSettings`.
- `apps/flutter/lib/features/stage/stage_screen.dart` — host: owns `_strip`, passes `StageControlStrip(state: _strip, onAction: _onStripAction)` into `StageOverlays`. Action dispatch lives here, not in the strip widget.
- `apps/flutter/lib/features/settings/settings_screen.dart` — `_buildControlStripCard`: actual fields are `dockedEdge` (dropdown left/right/top/bottom), `collapsed` (switch), `captionOpen` (switch), `backgroundTint` (text field), and `buttons` (checkboxes). Its "Customizer catalog" section lists `_customizerGroups` prefixed only for ids in `kStageStripCatalog`; other entries render as disabled `ListTile`s. Helpers: `_toggleStripButton`, `_stripStoredButtons`, `_stripButtonLabel`, `_customizerGroups`.
- `crates/anima-core/src/settings.rs` — daemon authority: `ControlStripSettings`, `ControlStripDockedEdge`, `default_enabled_buttons()`. Rust daemon owns persisted state; Flutter is a thin client.
- `crates/anima-daemon/src/gateway.rs` (`control_strip.dispatch`) — daemon dispatch behind stage taps.

## Invariants

1. Catalog is closed and ordered: `kStageStripCatalog = ['stage','caption','chat','actor','mic','atmosphere']` (6 ids). `activeButtons` filters this list, so display order never follows toggle order.
2. Dispatch gap (load-bearing): the Rust gateway `control_strip.dispatch` accepts only `stage` (flips `settings/stage-window.visible`) and `caption` (flips `settings/control-strip.captionOpen`); `chat`, `actor`, `mic`, `atmosphere` return a typed `unknown action` error. `kDefaultStageStripButtons = {'stage','caption'}` matches the dispatchable set. Until daemon dispatch exists for the other four, do not present them as working controls or add panels implying they work; enabling them in the editor only changes the stored arrangement. Proven by `control_strip_dispatch_unknown_action_is_typed_error` in `crates/anima-daemon/src/gateway.rs` (payloads `chat`/`mic`/`actor`/`atmosphere`/`nope`/empty all `Err`).
3. Defaults: `kDefaultStageStripButtons = {'stage','caption'}`, edge `right`, `collapsed=false`, `openPanel=null`. `reset()` restores exactly these.
4. Unknown ids may be toggled in `enabledButtons` but never render: `_buttons` drops ids not in `kStageStripCatalog`, entries with `enabled==false`, and non-map entries. An empty result after filtering falls back to defaults, not to an empty strip.
5. Malformed/absent settings fall back to daemon defaults, never invented values: unknown `dockedEdge` -> `right`; non-list `buttons` -> defaults; non-string `backgroundTint` -> `'#171717'`; `captionOpen==false` -> `StageCaptionStyle(docking: none)`.
6. Wire names are camelCase: `dockedEdge`, `collapsed`, `buttons[].id`, `buttons[].enabled`, `captionOpen`, `backgroundTint`. Keep Flutter mirrors in `StageControlStripSettings.fromSettings` and the settings-screen replier in sync with `ControlStripSettings` serde fields.
7. Transient vs persisted: in `StageControlStripState`, `openPanel` is host-transient (`togglePanel`, `closePanel`); `collapsed` also round-trips through the settings section (`_buildControlStripCard` switch). Nothing in `stage_control_strip_state.dart` writes back automatically.
8. Collapsed strip shows only the expand notch; its tap reports `StageStripAction('__expand')`. A normal tap reports only the button id and does not mutate `StageControlStripState`.

## Button ids and icons

`StageControlStrip._defaultIcon` maps `stage`->theater, `caption`->closed caption, `chat`->chat bubble, `actor`->person, `mic`->mic, `atmosphere`->palette; anything else -> circle. The `iconFor` constructor parameter overrides the map so catalog evolution does not touch the widget.

## Troubleshooting

- Strip shows wrong buttons: check `enabledButtons` against `kStageStripCatalog` order, then `StageControlStripSettings.fromSettings` filtering. Symptom of a hidden button reappearing is usually an empty filtered set falling back to defaults.
- Settings edits do not stick: verify `_edit(_SettingsSection.controlStrip, ...)` and `_toggleStripButton` preserve unknown/other entries; check the daemon section name is `control-strip` (`settings.get`/`settings.set`).
- Tap on `chat`/`actor`/`mic`/`atmosphere` does nothing or errors: expected. The gateway has no dispatch for them (see invariant 2); the strip widget applies nothing itself. Trace `_onStripAction` in `apps/flutter/lib/features/stage/stage_screen.dart` and `control_strip.dispatch` in `crates/anima-daemon/src/gateway.rs`.
- Wrong docked side: check `StageStripEdge` from `dockedEdge` and `_alignment` mapping in `stage_control_strip.dart`.

## Verify

Red→Green first: any bug fix or behavior change here starts with the smallest failing scoped test (`flutter test test/stage_control_strip_test.dart`, cwd `apps/flutter`) → minimal fix → re-run green. Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); hold the Dart diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

From `apps/flutter/`:

```bash
flutter test test/stage_control_strip_test.dart
```

Expected: `StageControlStripState` tests pass (catalog order, unknown-id filtering, collapse/panel reset, camelCase round-trip, malformed fallback) and widget tests pass (enabled-only icons, tap reports id without mutating, collapsed expand intent, edge placement, custom `iconFor`).

## Boundaries

- Stage shell/layout embedding: [airi-stage-ui-surfaces](../airi-stage-ui-surfaces/SKILL.md)
- Per-model expression/motion editing: [airi-model-customizer](../airi-model-customizer/SKILL.md)
- Settings section plumbing: [airi-settings](../airi-settings/SKILL.md)
- Caption overlay behavior: [airi-caption-subsystem](../airi-caption-subsystem/SKILL.md)
