---
name: airi-i18n-localization
description: >-
  Add/update Flutter translations in app_en.arb, regenerate app_localizations*.dart, and edit onboarding copy in OnboardingStrings. Fix missing ARB keys, Locale('en') gaps, stale generated getters, and hardcoded onboarding strings.
---

# Flutter Localization (ARB + Onboarding Strings)

Rust owns state; Flutter is the sole renderer. This skill covers Flutter copy only.

## Owned surfaces

- `apps/flutter/lib/l10n/app_en.arb` — only ARB template; flat camelCase keys (`navChat`, `connectionToken`), `"@@locale": "en"`.
- `apps/flutter/l10n.yaml` — `arb-dir: lib/l10n`, `template-arb-file: app_en.arb`, `output-localization-file: app_localizations.dart`; paths relative to `apps/flutter`.
- `apps/flutter/pubspec.yaml` — `generate: true`, `flutter_localizations` (sdk), `intl` constraint.
- `apps/flutter/lib/l10n/app_localizations.dart` + `app_localizations_en.dart` — generated `AppLocalizations` (`of`, `delegate`, `localizationsDelegates`, `supportedLocales=[Locale('en')]`) and `AppLocalizationsEn`. Never hand-edit — sole exception: after regeneration, re-apply the `material_ui`/`cupertino_ui` imports (see `apps/flutter/README.md`).
- `apps/flutter/lib/features/onboarding/onboarding_strings.dart` / `onboarding_strings.g.dart` — library + checked-in part: `final class OnboardingStrings`, `static const OnboardingStrings.instance`. No surviving generator found; edit getters directly, sync call sites.

## ARB strings

1. Add/change the camelCase key in `app_en.arb`, regenerate from `apps/flutter` so `l10n.yaml` resolves. Dart-only key = stale output; ARB-only key = generation not run.
2. Consume via `AppLocalizations.of(context)!.<key>`, e.g. `apps/flutter/lib/navigation/navigation_shell.dart` (`navControl`…`navStage`). Null from `of` = enclosing `MaterialApp` lacks `AppLocalizations.delegate`.
3. Production wiring: `_AnimaAppState.build` in `apps/flutter/lib/app.dart` — `AppLocalizations.delegate` plus `supportedLocales: const <Locale>[Locale('en')]`. Tests mirror it via `AppLocalizations.localizationsDelegates` / `.supportedLocales`. Only `en` exists; a new locale needs `app_<code>.arb`, regeneration, and both lists updated.
4. Hardcoded nav/chat/connection label → move into ARB (e.g. `connectionToken`), not a parallel const map.

## Onboarding strings

1. No ARB/`BuildContext` lookup. Callers read `OnboardingStrings.instance.<getter>` in `features/onboarding/onboarding_flow.dart`, `step_defs.dart`, `steps/onboarding_step_view.dart`.
2. Getters are const literals; placeholders stay literal (`stepperStepCount => 'Step {current} of {total}'`) — caller formats values in.
3. Change copy in `onboarding_strings.g.dart` (keep `part of` header), then update every `OnboardingStrings.instance.<getter>` call site; a stale call site is a compile error, the intended signal.
4. No test asserts this copy (nothing under `apps/flutter/test` references `OnboardingFlow`/`OnboardingStrings`). Concrete check: pump `AnimaApp` with `firstRunDecision: FirstRunDecision.onboard` (test-only override in `lib/app.dart`); welcome step must render `stepsWelcomeHeroTitle`, shell must show `shellNext` ("Continue").

## Symptoms → cause

- Raw key or stale label after an ARB edit → regeneration not run, or the Dart file was hand-edited and then overwritten.
- `AppLocalizations.of(context)` returns null in a widget test → that test's `MaterialApp` omitted `localizationsDelegates: AppLocalizations.localizationsDelegates`.
- Nav label missing in one locale list → `lib/app.dart` `supportedLocales` and generated `supportedLocales` disagree; only `Locale('en')` is wired today.
- Wizard shows `{count}` literally → caller passed the raw getter without formatting; getters never substitute placeholders.
- Compile error naming `OnboardingStrings` after a rename → a call site in `onboarding_flow.dart`, `step_defs.dart`, or `steps/onboarding_step_view.dart` still uses the old getter.

## Verification

**Red→Green (required):** any copy/behavior change starts with the smallest failing scoped check below (`flutter test test/navigation_tab_activation_refresh_test.dart` shows red → minimal fix → re-run shows green). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart changes must also clear the diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

- ARB: from `apps/flutter`, run `flutter gen-l10n`, re-apply the `material_ui`/`cupertino_ui` imports if the template restored `flutter_localizations` ones, run `flutter analyze`, then `flutter test test/navigation_tab_activation_refresh_test.dart`. Regenerated files gain the getter and the test passes.
- Onboarding: the `AnimaApp(firstRunDecision: onboard)` render check shows new copy (`app_theme_test.dart` drives `AnimaApp` but asserts theme only).

## Boundaries

- Onboarding flow/step wiring: `airi-onboarding-v3`.
- Theme surfaces consuming labels: `airi-ui-design-conventions`.
