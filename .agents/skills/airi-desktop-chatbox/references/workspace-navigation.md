# Workspace navigation: Flutter shell activation

## Entry points

- `apps/flutter/lib/navigation/navigation_shell.dart`: `NavigationShell`, `_NavigationShellState`, `SettingsSearchShortcut`, `settingsDestinationIndex`.
- `apps/flutter/lib/features/chat/chat_screen.dart`: chat destination; reload via `_chatKey.currentState?.reload()` / `ChatScreenState`.
- `apps/flutter/lib/features/stage/stage_screen.dart`: stage destination (index 5); receives `_captionStyle`, `cardId`, `paused: !_stageVisible`.
- `apps/flutter/test/navigation_tab_activation_refresh_test.dart`: tab-activation refresh, stale-reply, and search-chord tests.

Rust daemon owns settings/cards state; Flutter shell only caches and re-reads.

## Destinations and activation

`build()` constructs seven `IndexedStack` pages in order: Control/`HomeScreen` (0), Chat (1), Settings (2), Connections (3), About (4), Stage (5), Speech (6). `NavigationBar.onDestinationSelected` calls `_selectStageDestination(index)`.

Symptoms -> cause -> fix:

- Chat shows stale session/cards/captions after returning: `_selectStageDestination` must, for index 1 and 5, call `_loadCards()` and `_loadCaptionSettings()`; for index 1 additionally `_chatKey.currentState?.reload()`. Add the refresh there, not in the destination widget.
- Rapid A-B-A-B taps lose the last tab or apply a stale caption style: reads are generation-guarded (`_cardReadGeneration`, `_captionReadGeneration`, `mounted` checks). A reply whose generation is superseded must not `setState`; the last `_setIndex` wins. Do not remove generation checks when editing loads.
- Stage renders while hidden or stays paused when visible: `_stageVisible = index == 5` and `_stageRender.setPaused(!_stageVisible)` in `_selectStageDestination`; `StageScreen.paused` and `TickerMode(enabled: _stageVisible)` derive from it. Settings-driven shortcut activation via `_setIndex(3)` must not toggle stage visibility.
- Re-tapping the current tab: `_selectStageDestination` still runs and refreshes; treat activation as a refresh trigger, not state writing. Daemon stays authoritative.

## Settings events and persisted card

`_onSettingsChanged` subscribes in `initState` via `client.onEvent`, unsubscribes in `dispose`. It reads only `event.data['section']` (String); never trusts a payload value:

- `'cards'` -> `_loadCards()`; `'captions'` -> `_loadCaptionSettings()`; any other or non-String section -> no-op.
- `_loadCards` resolves selection in `_resolveSelectedCardId`: daemon `settings/cards.activeCardId` wins when it names an available card; empty string means explicit No card (`_noCardExplicitlySelected`); otherwise keep a valid local choice, else first card. `_persistActiveCard` writes `activeCardId ?? ''` to section `cards` via `settingsGet`+`settingsSet`.
- `_loadCaptionSettings`: `settingsGet('captions')` -> `StageCaptionStyle.fromSettings`; empty settings or a failed read leaves prior/default `docking: none`. Never substitute a visible client fallback.

## Search shortcut invariant

`SettingsSearchShortcut.instance` is installed on shell mount, removed on dispose. `_setIndex` sets `activeDestinationIndex`; `settingsDestinationIndex == 2` (Settings). `_onKeyEvent` handles `KeyDownEvent` only (held-key repeats ignored). Ctrl/Cmd+K gate, in order: `searchFocus != null`, `activeDestinationIndex == settingsDestinationIndex`, field context non-null with `ModalRoute.of(fieldContext)?.isCurrent == true`, and no other editor (`_isEditor` via `EditableText` ancestor) holding primary focus. Modifier is Meta on macOS/iOS (`_isApplePlatform`), Control otherwise. On match: save `_previousFocus`, `field.requestFocus()`, return true; re-press while focused does not overwrite `_previousFocus`. Escape gate: `field.hasFocus`; calls `clearSearch`, then post-frame restores `_previousFocus` if still mounted. Hidden `IndexedStack` pages are never reachable. Symptom: shortcut steals focus on a pushed sub-route or hidden tab -> check these gates before adding destinations.

## Adding/changing a destination

1. Append/insert in `pages` and the matching `NavigationDestination` in the same order.
2. If it needs refresh on activation, extend the index condition in `_selectStageDestination`; keep `_loadCards`/`_loadCaptionSettings` generation guards.
3. Stage visibility only for index 5. Settings search target stays `settingsDestinationIndex` (update it if Settings moves).
4. Delegate domain behavior to the destination screen and its peer skill (e.g. `airi-stage-ui-surfaces`, `airi-caption-subsystem`); shell holds no business logic beyond caches listed above.

## Verification

From `apps/flutter`: `flutter test test/navigation_tab_activation_refresh_test.dart` — expect all tests pass, including chat activation re-reading `sessions.list`/`cards.list`/captions, last-tab-wins under a deferred caption reply, section-scoped `settings.changed` reloads, stale reply after dispose writing nothing, and Ctrl/Cmd+K never focusing a hidden or obscured settings field.
