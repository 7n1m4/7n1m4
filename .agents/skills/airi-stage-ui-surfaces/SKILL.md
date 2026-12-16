---
name: airi-stage-ui-surfaces
description: >-
  Build/debug Flutter stage shells: NavigationShell seven destinations, StageScreen overlays, StageControlStrip dispatch, ModelStage routing, sticker/presence/resource chips. Platform sensors use airi-proactivity-sensory-telemetry; strip catalog editing uses airi-controlstrip-customizer.
---

# AIRI Stage UI Surfaces

Flutter is the sole UI; the Rust daemon owns cards, sessions, settings, and platform telemetry. This skill owns shell layout and client-local render state only.

## Surface map

| Surface | Live path | Role |
|---|---|---|
| Shell | `apps/flutter/lib/navigation/navigation_shell.dart` (`NavigationShell`, `settingsDestinationIndex`) | Seven-destination `IndexedStack` + `NavigationBar`; selects stage card/scenes; gates settings search shortcut to index 2 |
| Stage page | `apps/flutter/lib/features/stage/stage_screen.dart` (`StageScreen`) | Builds `StageOverlays` + `ModelStage`, stickers, atmosphere picker, presence chip, resource island; owns strip-action handling |
| Model routing | `apps/flutter/lib/ui/model_stage.dart` (`ModelStage`, `DisplayModel`, `ModelStageError`) | Sole entry: `cards.get`, kind check, asset check, then `NativeModelSurface`; placeholder only when card names no model; loud error otherwise |
| Overlays | `apps/flutter/lib/features/stage/stage_overlays.dart` (`StageOverlays`, `StageBackgroundLayer`, `StageAtmosphereLayer`, `StageCueBadge`) | Back-to-front: background, atmosphere, model, captions, control strip. Pure client render state; no daemon reads/writes |
| Control strip | `apps/flutter/lib/features/stage/stage_control_strip.dart` (`StageControlStrip`) + `stage_control_strip_state.dart` (`StageControlStripState`, `kStageStripCatalog`) | Dumb pill: renders state, reports `StageStripAction(buttonId)`; never mutates daemon state itself |

## Navigation invariants

- Page order in `build()`: Home (Control), Chat, Settings (`settingsDestinationIndex = 2`), Connections, About, `_buildStage()` (Stage, index 5), SpeechPlayground (Speech). Bottom-bar labels must stay parallel to this list.
- Hidden `IndexedStack` pages stay alive. Selecting a non-stage destination sets `_stageVisible = false`, calls `_stageRender.setPaused(true)`, and wraps the stage in `TickerMode(enabled: _stageVisible)` — that is the only pause this shell performs; do not assume OS suspend/lock handling here.
- Selecting Chat (1) or Stage (5) reloads cards and caption settings; Chat also reloads its feed. `_loadCards` drains all `cards.list` pages (`cardsListPage(limit: 200, cursor: nextCursor)` while `truncated && nextCursor != null && items.isNotEmpty`, `_cardReadGeneration` checked after every page), so persisted `activeCardId`/selection resolves against the full library rather than the default-50 first page; a page failure surfaces `_cardError`. Shell surfaces `_cardError`/`_sceneError`/`_writeError` above the stage; `StageScreen` receives `cardId` and does not re-read cards.
- `SettingsSearchShortcut` is reachable only when `activeDestinationIndex == settingsDestinationIndex`; "Ctrl/Cmd+K does nothing on stage" is by design.

## Control strip dispatch

Daemon (`crates/anima-daemon/src/gateway.rs`, verb `control_strip.dispatch`, gated): `stage` flips bool `stage-window.visible`, `caption` flips bool `control-strip.captionOpen` (explicit `visible` wins, otherwise toggle), any other id returns typed error `control_strip.dispatch: unknown action: …`. Reply carries persisted `visible`. Wire types: `ControlStripDispatchRequest`/`Reply` in `crates/anima-channel/src/wire.rs`.

Flutter (`stage_screen.dart` `_onStripAction`):

1. `__expand` — local only: `_strip.setCollapsed(false)`.
2. `caption` — does **not** call the verb: persists `settings.set('captions', {docking, enabled?})`, applies locally, rolls back `_render.captionStyle` on failure. Hiding sets `docking: 'none'`; showing sends `enabled: true` and restores non-`none` docking (default `bottom`).
3. `stage` — optimistic `_strip.togglePanel('stage')`, then `client.controlStripDispatch('stage')`; rolls back `openPanel` on rejection, snackbar via `userSafeConnectionError`.
4. `chat`/`actor`/`mic`/`atmosphere` — routed through `control_strip.dispatch` anyway; daemon rejects them, so symptom is error snackbar, not silent no-op. Catalog: `kStageStripCatalog = [stage, caption, chat, actor, mic, atmosphere]`, defaults `{stage, caption}`. Catalog editing: `airi-controlstrip-customizer`.

## Two chips, two sources — do not conflate

- `ResourceStatusIsland` (`resource_status_island.dart`): **backend load progress only**, client-local. Keyed to `ModelStageStatus` (only `loading`/`resolving` count): the **first** loading transition shows the pill immediately (no timers scheduled), **later** transitions delay 5s (pill) / 10s (detail); "Ready!" inherits the previous timing and hides after its 5s timer. `progress` (`Stream<ModelLoadProgress>` from `_backends.loadProgress`) appends detail rows only and never drives pill timing. No daemon events involved. Test: `apps/flutter/test/resource_status_island_test.dart` (`first loading transition is immediate, later ones delay`).
- `PresenceStatusChip` (`presence_status_chip.dart`): **daemon events only**. Owns `PresenceEventStateBinding` consuming `presence.changed`/`status.changed` via `presence_event_state.dart`; renders only payloads the daemon sent, drops stale seqs, and clears values when the client leaves the connected state. Null = no valid frame yet, never "offline"/"unhealthy". Sensors themselves live daemon-side (`crates/anima-daemon/src/observe/`, `screen.rs`, `wake_facts.rs`) — see `airi-proactivity-sensory-telemetry`.
- Empty/stale chip diagnosis forks here: resource island empty = no backend load started; presence chip empty = no daemon frame consumed.

## Overlays and model invariants

- `StageOverlays.model` is required: never substitute a placeholder/gradient for an unavailable renderer; missing background file is a loud failure (`_BackgroundFailure`).
- Atmosphere particles are deterministic (`kAtmosphereParticleCount = 18`, per-index hash, no RNG), driven by `StageRenderState.tickAmbient` under the shell's `TickerMode`.
- `StageCueBadge`: native backend already blended the cue; `motion`/`vfx` are labelled as such, never facial expressions (`CueKind`, `crates/anima-channel/src/wire.rs`).
- Stickers are transient client-local state above model/captions, below chips; `StickerOverlay` does not persist placements.

## Troubleshooting

| Symptom | Check first |
|---|---|
| Strip tap errors, no effect | Daemon rejected `control_strip.dispatch:<id>` — only `stage`/`caption` accepted, and Flutter `caption` never calls it |
| Caption toggle looks dead | Persisted `captions.enabled:false`; showing must send `enabled:true` + non-`none` docking |
| Loud error card on stage | Card names an asset `DisplayModel`/`model_asset_resolver` cannot resolve — intended, not fallback bug |
| Presence chip empty/stale | No daemon frame consumed; inspect `PresenceEventStateBinding` and daemon `events.rs` |
| Resource pill never shows | No `loading`/`resolving` transition yet, or backend load never started (first load shows immediately; only later transitions wait 5s) |
| Animation runs while stage hidden | `_stageVisible`/`TickerMode` gate in `_selectStageDestination` lost |

## Verification

**Red→Green TDD:** any stage-shell bug fix or behavior change starts with the smallest failing scoped test (`flutter test test/stage_control_strip_test.dart` red → minimal fix → same green; TDD anchors `apps/flutter/test/tdd/w241_stage_screen_tdd_test.dart`, `apps/flutter/test/tdd/w249_stage_control_strip_tdd_test.dart`, `apps/flutter/test/tdd/w253_resource_status_island_tdd_test.dart`), per [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) — including its Dart coverage/diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

From `apps/flutter`: `flutter test test/stage_control_strip_test.dart test/resource_status_island_test.dart test/presence_ui_consumer_test.dart test/navigation_tab_activation_refresh_test.dart test/stage_parity_test.dart` — expected: defaults `{stage, caption}` pinned, taps report without mutating, collapsed strip reports only `__expand`, presence chip renders only daemon-published state, resource pill first-immediate/later-5s-10s.
From repo root, separately: `cargo test -p anima-daemon control_strip_dispatch` — expected: `control_strip_dispatch_stage_toggles_stage_window_visible`, `control_strip_dispatch_explicit_visible_sets_caption_open`, `control_strip_dispatch_unknown_action_is_typed_error`, gated-blocks test all pass (`crates/anima-daemon/src/gateway.rs`).

## Related

`airi-controlstrip-customizer` (catalog editing) · `airi-proactivity-sensory-telemetry` (sensor sources) · `airi-caption-subsystem` · `airi-scenes-backgrounds` · `airi-app-entry-wiring`
