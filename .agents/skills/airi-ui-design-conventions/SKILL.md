---
name: airi-ui-design-conventions
description: >-
  Apply Flutter Material 3 theme conventions: AppTheme and AppThemeSettings
  parsing of daemon theme settings, seedColor, dark/light, 24-swatch palette,
  companion canvas/surface/subtle colors, shared ui/ widgets, and reduced-motion
  rules. Stage layout uses airi-stage-ui-surfaces; theme persistence uses
  airi-settings.
---

# AIRI UI Design Conventions (Flutter)

Flutter is the sole renderer; the Rust daemon owns theme settings. Never
invent client-side defaults or hardcode a competing palette.

## Theme pipeline

- Import Material types from `package:material_ui/material_ui.dart` (and
  Cupertino types from `package:cupertino_ui/cupertino_ui.dart` where
  needed), not the deprecated `package:flutter/material.dart` /
  `package:flutter/cupertino.dart`. `flutter_localizations` is retained only
  for `GlobalWidgetsLocalizations` (see `apps/flutter/lib/app.dart`).
- `apps/flutter/lib/theme/app_theme.dart`: `AppTheme.fromSettings(map)` →
  `AppThemeSettings.fromSettings` → `AppTheme.fromParsed` → Material 3
  `ThemeData(useMaterial3: true, colorScheme: ColorScheme.fromSeed(...))`.
- `AppThemeSettings.daemonDefaults` mirrors `ThemeSettings` serde defaults
  in `crates/anima-core/src/settings.rs`: `hue 220.44`, `hueDynamic false`,
  `chromaMultiplier 1.0`, `dark true`. Each field is validated separately:
  an invalid field falls back to that field's daemon default while valid
  fields in the same reply survive.
- `AppTheme.seedColor(hue, chromaMultiplier)` converts the daemon's stored
  hue/chroma to a Material seed. Call it; never reimplement its conversion
  elsewhere. It is an approximation, not a second source of settings.
- Dark scaffold uses `AppTheme.canvas`; light uses `scheme.surface`.

## Startup and reconnect (`apps/flutter/lib/app.dart`)

- `_theme` is initialized to `AppTheme.fromParsed(AppThemeSettings.daemonDefaults)`,
  so the first frame uses daemon defaults until the reply arrives.
- `initState` calls `unawaited(_loadTheme())` and subscribes to
  `client.statusStream`; on the disconnected→connected edge it calls
  `_loadTheme()` again (reconnect reload).
- `_loadTheme()` does `client.settingsGet('theme')`, then `setState` with
  `AppTheme.fromSettings(settings)` if still mounted. On failure it keeps
  the current `_theme` (startup: defaults; reconnect: last loaded theme)
  and never writes a local fallback back to the daemon.

## Companion colors (direct paint only)

`AppTheme.canvas` (`0xFF0E1117`), `surface` (`0xFF171B24`), `subtle`
(`0xFF9AA4B2`) in `app_theme.dart` are for surfaces that paint directly
(cards, chat bubbles). Theme-driven widgets use
`Theme.of(context).colorScheme` instead.

## Swatch palette

- `_themeHueGroups` in `apps/flutter/lib/features/settings/settings_screen.dart`:
  24 swatches, 4 groups of 6 (`warm`, `flora`, `ocean`, `bloom`), each
  `({key, label, hue})`. Keys are `theme-swatch-<group>-<key>`.
- `_applyThemeHue` sets `hue` and `hueDynamic=false` together. `_resetTheme`
  restores hue/hueDynamic/chromaMultiplier from `daemonDefaults` only;
  it must not flip `dark`. Ocean `cyan` hue `220.44` is the daemon default.
- Hue slider (`0..360`) is disabled while `hueDynamic`; Vibrancy slider
  (`chromaMultiplier`, `0..2`) stays enabled. Persist via `Save theme`;
  see `airi-settings`.

## Shared widgets (`apps/flutter/lib/ui/`)

- `app_snackbar.dart` `showAppSnackbar`: hides the current SnackBar first
  (replace, never queue); message capped at 2 lines with ellipsis.
- `status_bits.dart` `ConnectionBadge`: `StreamBuilder` over
  `client.statusStream` seeded with `client.snapshot`; color is paired
  with a text label inside `Semantics(liveRegion: true, label: 'Connection …')`
  wrapping `ExcludeSemantics` content.
- `loading_placeholder.dart` `LoadingPlaceholder`: child defines skeleton
  shape; pulses opacity `0.4→1.0` over 1200ms reversed. Honor
  `MediaQuery.maybeDisableAnimationsOf`: static at `0.7` opacity, announce
  only the label (`ExcludeSemantics` on the child).
- `model_stage.dart` is the stage surface; layout ownership is
  `airi-stage-ui-surfaces`, not this skill.

## Pitfalls

- Daemon `dark=false` or a new hue has no effect → check `_loadTheme` ran
  and `AppTheme.fromSettings` got the reply; do not add a hardcoded theme.
- Malformed field wipes valid siblings → per-field fallback belongs in
  `AppThemeSettings.fromSettings`, not callers.
- Swatch tap leaves dynamic hue on, or reset flips dark mode → broken
  `_applyThemeHue`/`_resetTheme` contract above.

## Verification

**Red→Green TDD:** any theme/UI-convention bug fix or behavior change starts with the smallest failing scoped test (`flutter test test/app_theme_test.dart` red → minimal fix → same green; TDD anchors `apps/flutter/test/tdd/w255_app_snackbar_tdd_test.dart`, `apps/flutter/test/tdd/w258_loading_placeholder_tdd_test.dart`, `apps/flutter/test/tdd/w260_app_theme_tdd_test.dart`), per [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md) — including its Dart coverage/diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

```bash
# cwd: apps/flutter
flutter test test/app_theme_test.dart test/theme_swatch_palette_test.dart test/loading_placeholder_test.dart test/app_snackbar_test.dart
```

Expected: invalid fields fall back per-field while valid ones survive,
hue/chroma drive `seedColor`, reconnect reloads theme, failure keeps the
current theme, all 24 swatches write their exact hue with
`hueDynamic=false`, reset leaves dark mode alone, placeholder is static
under reduced motion.
