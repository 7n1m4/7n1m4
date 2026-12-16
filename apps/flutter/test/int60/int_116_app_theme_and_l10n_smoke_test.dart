// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for AppLocalizations (Locale('en')),
// OnboardingStrings, and AppTheme light/dark/high-contrast/reduced-motion
// integration. No daemon, no wall-clock reads (a fixed now is used wherever
// hueDynamic is involved).

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/onboarding/onboarding_strings.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/theme/app_theme.dart';

final _now = DateTime(2026, 1, 1, 12, 7, 30);

double _contrastRatio(Color light, Color dark) {
  final lightLum = light.computeLuminance();
  final darkLum = dark.computeLuminance();
  final high = lightLum > darkLum ? lightLum : darkLum;
  final low = lightLum > darkLum ? darkLum : lightLum;
  return (high + 0.05) / (low + 0.05);
}

void main() {
  group('int60_app_theme_and_l10n', () {
    testWidgets('AppLocalizations with Locale("en") resolves English strings',
        (WidgetTester tester) async {
      await tester.pumpWidget(
        MaterialApp(
          locale: const Locale('en'),
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: Builder(
            builder: (context) {
              final l10n = AppLocalizations.of(context)!;
              return Column(
                children: <Widget>[
                  Text(l10n.navControl),
                  Text(l10n.navChat),
                  Text(l10n.navSettings),
                  Text(l10n.connectionHost),
                  Text(l10n.chatInputHint),
                  Text(l10n.sendDeferred),
                ],
              );
            },
          ),
        ),
      );

      expect(find.text('Control'), findsOneWidget);
      expect(find.text('Chat'), findsOneWidget);
      expect(find.text('Settings'), findsOneWidget);
      expect(find.text('Host'), findsOneWidget);
      expect(find.text('Chat input — deferred'), findsOneWidget);
      expect(find.text('Send — deferred'), findsOneWidget);
    });

    test('AppLocalizations.supportedLocales is en only', () {
      expect(AppLocalizations.supportedLocales, <Locale>[const Locale('en')]);
    });

    test('OnboardingStrings is a canonical const singleton', () {
      expect(identical(OnboardingStrings.instance, OnboardingStrings.instance),
          isTrue);
      expect(identical(const OnboardingStrings(), const OnboardingStrings()),
          isTrue);
      expect(identical(OnboardingStrings.instance, const OnboardingStrings()),
          isTrue);
    });

    test('OnboardingStrings shell, welcome, and finale literals', () {
      const s = OnboardingStrings.instance;
      expect(s.shellBrand, 'Anima Companion Setup');
      expect(s.shellFinish, 'Launch Stage');
      expect(s.shellPrevious, 'Back');
      expect(s.shellNext, 'Continue');
      expect(s.shellSkip, 'Setup Later');
      expect(s.stepsWelcomeHeroTitle, 'Welcome to Anima');
      expect(s.stepsWelcomeHeroSubtitle,
          'Your companion\'s stage — set up in minutes, 100% on your machine.');
      expect(s.stepsFinaleLaunchButton, 'Launch Anima Stage');
      expect(s.quickStartTitle, '60-Second Quick Start');
    });

    test('OnboardingStrings triage and appearance literals', () {
      const s = OnboardingStrings.instance;
      expect(s.stepsTriageTitle, 'Account Sign-In & Architecture');
      expect(s.stepsAppearanceTitle, 'Language & Appearance');
      expect(s.stepsAppearanceThemeSectionTitle, 'Theme Mode');
      expect(s.stepsAppearanceThemeSectionDark, 'Dark');
      expect(s.stepsAppearanceThemeSectionLight, 'Light');
      expect(s.stepsAppearanceThemeSectionSystem, 'System Synchronized');
      expect(s.stepsAppearanceThemeSectionDarkDesc, 'Deep obsidian tones');
      expect(s.stepsAppearanceThemeSectionLightDesc, 'Bright daylit studio');
      expect(s.stepsAppearanceLanguagesEn, 'English');
    });

    test('OnboardingStrings placeholders survive verbatim', () {
      const s = OnboardingStrings.instance;
      expect(s.stepperAllSteps, 'All Onboarding Steps ({count})');
      expect(s.stepperStepCount, 'Step {current} of {total}');
      expect(s.stepsVesselMountedValueAsCompanionVessel,
          '{name} mounted as companion vessel');
      expect(s.stepsExperienceEnabledAvailableSteps,
          '{length} modules enabled · {lengthValue} steps available (of {totalSteps})');
      expect(s.stepsConsciousnessVerifyFailed, 'Connection Failed: {reason}');
    });

    test('AppTheme missing settings fall back to daemon serde defaults', () {
      final parsed = AppThemeSettings.fromSettings(const <String, dynamic>{});
      expect(parsed, AppThemeSettings.daemonDefaults);
      final theme = AppTheme.fromParsed(parsed);
      expect(theme.colorScheme.brightness, Brightness.dark);
      expect(theme.scaffoldBackgroundColor, AppTheme.canvas);
    });

    test('AppTheme light polarity uses scheme surface scaffold background', () {
      final settings = AppThemeSettings.fromSettings(
        const <String, dynamic>{'dark': false},
      );
      final theme = AppTheme.fromParsed(settings);
      expect(theme.colorScheme.brightness, Brightness.light);
      expect(theme.scaffoldBackgroundColor, theme.colorScheme.surface);
      expect(theme.scaffoldBackgroundColor, isNot(AppTheme.canvas));
    });

    test('AppTheme high contrast: canvas < surface < subtle luminance', () {
      final canvasLum = AppTheme.canvas.computeLuminance();
      final surfaceLum = AppTheme.surface.computeLuminance();
      final subtleLum = AppTheme.subtle.computeLuminance();
      expect(canvasLum, lessThan(surfaceLum));
      expect(surfaceLum, lessThan(subtleLum));
      // WCAG AA large-text threshold for subtle text on canvas.
      expect(_contrastRatio(AppTheme.subtle, AppTheme.canvas),
          greaterThanOrEqualTo(4.5));
    });

    test('AppTheme reduced motion installs instant page transitions', () {
      const settings = AppThemeSettings.daemonDefaults;
      final reduced = AppTheme.fromParsed(settings, disableTransitions: true);
      expect(
        reduced.pageTransitionsTheme.builders[TargetPlatform.linux]!
            .transitionDuration,
        Duration.zero,
      );
      final normal = AppTheme.fromParsed(settings);
      expect(
        normal.pageTransitionsTheme.builders[TargetPlatform.linux]!
            .transitionDuration,
        isNot(Duration.zero),
      );
    });

    test('AppTheme seedColor wraps hue and is deterministic with a fixed now', () {
      expect(AppTheme.seedColor(370.0, 1.0), AppTheme.seedColor(10.0, 1.0));
      expect(AppTheme.seedColor(-10.0, 1.0), AppTheme.seedColor(350.0, 1.0));

      final base = AppTheme.seedColor(
        220.44,
        1.0,
        hueDynamic: false,
        now: () => _now,
      );
      final shifted = AppTheme.seedColor(
        220.44,
        1.0,
        hueDynamic: true,
        now: () => _now,
      );
      expect(
        AppTheme.seedColor(220.44, 1.0, hueDynamic: true, now: () => _now),
        shifted,
      );
      expect(
        HSLColor.fromColor(shifted).hue,
        closeTo(HSLColor.fromColor(base).hue + 45.0, 1.0),
      );
    });

    test('AppThemeSettings equality and hashCode reflect all four fields', () {
      const a = AppThemeSettings(
        hue: 10.0,
        hueDynamic: false,
        chromaMultiplier: 1.0,
        dark: true,
      );
      const b = AppThemeSettings(
        hue: 10.0,
        hueDynamic: false,
        chromaMultiplier: 1.0,
        dark: true,
      );
      expect(a, b);
      expect(a.hashCode, b.hashCode);

      expect(
        const AppThemeSettings(
          hue: 20.0,
          hueDynamic: false,
          chromaMultiplier: 1.0,
          dark: true,
        ),
        isNot(a),
      );
      expect(
        const AppThemeSettings(
          hue: 10.0,
          hueDynamic: true,
          chromaMultiplier: 1.0,
          dark: true,
        ),
        isNot(a),
      );
      expect(
        const AppThemeSettings(
          hue: 10.0,
          hueDynamic: false,
          chromaMultiplier: 2.0,
          dark: true,
        ),
        isNot(a),
      );
      expect(
        const AppThemeSettings(
          hue: 10.0,
          hueDynamic: false,
          chromaMultiplier: 1.0,
          dark: false,
        ),
        isNot(a),
      );
    });
  });
}
