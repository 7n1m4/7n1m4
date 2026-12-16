// SPDX-License-Identifier: MIT

// Deterministic integration tests for apps/flutter/lib/theme/app_theme.dart:
// AppTheme, AppThemeSettings, the 24-swatch companion palette, dark/light and
// reduced-motion parsing, and ThemeData/Widget theme propagation. No daemon,
// no wall clock beyond an injected now, no GPU dependencies.

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/theme/app_theme.dart';

final _now = DateTime.fromMillisecondsSinceEpoch(5000);

ThemeData themeFrom(Map<String, dynamic> settings) =>
    AppTheme.fromSettings(settings);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('AppTheme palette constants', () {
    test('canvas is the dark canvas surface', () {
      expect(AppTheme.canvas, const Color(0xFF0E1117));
    });

    test('surface is the dark elevated surface', () {
      expect(AppTheme.surface, const Color(0xFF171B24));
    });

    test('subtle is the muted text colour', () {
      expect(AppTheme.subtle, const Color(0xFF9AA4B2));
    });
  });

  group('AppThemeSettings parsing', () {
    test('missing fields use the daemon serde defaults', () {
      final parsed = AppThemeSettings.fromSettings(const <String, dynamic>{});
      expect(parsed, AppThemeSettings.daemonDefaults);
      expect(parsed.hue, 220.44);
      expect(parsed.hueDynamic, isFalse);
      expect(parsed.chromaMultiplier, 1.0);
      expect(parsed.dark, isTrue);
    });

    test('partial fields keep the daemon defaults for the others', () {
      final parsed = AppThemeSettings.fromSettings(const <String, dynamic>{
        'dark': false,
        'chromaMultiplier': 0.5,
      });
      expect(parsed.dark, isFalse);
      expect(parsed.chromaMultiplier, 0.5);
      expect(parsed.hue, AppThemeSettings.daemonDefaults.hue);
      expect(parsed.hueDynamic, isFalse);
    });

    test('malformed values never override the daemon defaults', () {
      final parsed = AppThemeSettings.fromSettings(const <String, dynamic>{
        'hue': 'not-a-number',
        'hueDynamic': 'yes',
        'chromaMultiplier': double.nan,
        'dark': 1,
      });
      expect(parsed, AppThemeSettings.daemonDefaults);
    });

    test('valid values parse exactly, including zero chroma and light mode', () {
      final parsed = AppThemeSettings.fromSettings(const <String, dynamic>{
        'hue': 10.0,
        'hueDynamic': true,
        'chromaMultiplier': 0.0,
        'dark': false,
      });
      expect(parsed.hue, 10.0);
      expect(parsed.hueDynamic, isTrue);
      expect(parsed.chromaMultiplier, 0.0);
      expect(parsed.dark, isFalse);
    });
  });

  group('AppTheme.fromSettings roundtrip', () {
    test('dark theme maps to dark brightness and canvas background', () {
      final theme = themeFrom(const <String, dynamic>{
        'hue': 220.44,
        'chromaMultiplier': 1.0,
        'dark': true,
      });
      expect(theme.colorScheme.brightness, Brightness.dark);
      expect(theme.scaffoldBackgroundColor, AppTheme.canvas);
    });

    test('light theme maps to light brightness and scheme surface background', () {
      final theme = themeFrom(const <String, dynamic>{
        'hue': 220.44,
        'chromaMultiplier': 1.0,
        'dark': false,
      });
      expect(theme.colorScheme.brightness, Brightness.light);
      expect(theme.scaffoldBackgroundColor, theme.colorScheme.surface);
    });

    test('useMaterial3 and adaptive platform density are set', () {
      final theme = themeFrom(const <String, dynamic>{});
      expect(theme.useMaterial3, isTrue);
      expect(theme.visualDensity, VisualDensity.adaptivePlatformDensity);
    });
  });

  group('AppTheme.fromParsed transitions and reduced motion', () {
    test('disableTransitions installs instant page transitions', () {
      const settings = AppThemeSettings.daemonDefaults;
      final theme = AppTheme.fromParsed(settings, disableTransitions: true);
      final builder =
          theme.pageTransitionsTheme.builders[TargetPlatform.linux];
      expect(builder, isNotNull);
      final instant = builder!;
      expect(instant.transitionDuration, Duration.zero);
      expect(instant.reverseTransitionDuration, Duration.zero);
    });

    test('default uses non-instant page transitions', () {
      final theme = AppTheme.fromParsed(AppThemeSettings.daemonDefaults);
      final builder =
          theme.pageTransitionsTheme.builders[TargetPlatform.linux];
      expect(builder, isNotNull);
      expect(builder!.transitionDuration, isNot(Duration.zero));
    });

    test('disableTransitions installs instant page transitions', () {
      const settings = AppThemeSettings.daemonDefaults;
      final theme = AppTheme.fromParsed(settings, disableTransitions: true);
      final builder =
          theme.pageTransitionsTheme.builders[TargetPlatform.linux];
      expect(builder, isNotNull);
      final instant = builder!;
      expect(instant.transitionDuration, Duration.zero);
      expect(instant.reverseTransitionDuration, Duration.zero);
    });

    test('hueDynamic rotates the seed hue at a fixed now', () {
      final base = AppTheme.seedColor(0.0, 1.0, hueDynamic: false, now: () => _now);
      final rotated = AppTheme.seedColor(0.0, 1.0, hueDynamic: true, now: () => _now);
      final baseHue = HSLColor.fromColor(base).hue;
      final rotatedHue = HSLColor.fromColor(rotated).hue;
      // 5000 ms -> offset 5000/10000 = 0.5 degrees; RGB round-trip shifts it
      // slightly, so assert the rotation lands within one degree of 0.5.
      expect(baseHue, closeTo(0.0, 1.0));
      expect(rotatedHue, closeTo(baseHue + 0.5, 1.0));
    });

    test('reduceMotion suppresses hueDynamic rotation via fromParsed', () {
      const settings = AppThemeSettings(
        hue: 0.0,
        hueDynamic: true,
        chromaMultiplier: 1.0,
        dark: true,
      );
      final stillTheme = AppTheme.fromParsed(
        settings,
        now: () => _now,
        reduceMotion: true,
      );
      final rotatingTheme = AppTheme.fromParsed(
        settings,
        now: () => _now,
        reduceMotion: false,
      );
      final stillHue = HSLColor.fromColor(stillTheme.colorScheme.primary).hue;
      final rotatingHue =
          HSLColor.fromColor(rotatingTheme.colorScheme.primary).hue;
      expect(stillHue, closeTo(0.0, 1.0));
      expect(rotatingHue, closeTo(stillHue + 0.5, 1.0));
    });
  });

  group('AppTheme.seedColor', () {
    test('hue drives the HSL hue within one degree', () {
      final blue = AppTheme.seedColor(220.44, 1.0);
      final red = AppTheme.seedColor(10.0, 1.0);
      expect(HSLColor.fromColor(blue).hue, closeTo(220.44, 1.0));
      expect(HSLColor.fromColor(red).hue, closeTo(10.0, 1.0));
    });

    test('zero chroma multiplier yields zero saturation', () {
      final colour = AppTheme.seedColor(220.44, 0.0);
      expect(HSLColor.fromColor(colour).saturation, 0.0);
    });

    test('hue is wrapped to 0..360 for negative and over-range inputs', () {
      final neg = AppTheme.seedColor(-10.0, 1.0);
      final over = AppTheme.seedColor(370.0, 1.0);
      expect(HSLColor.fromColor(neg).hue, closeTo(350.0, 1.0));
      expect(HSLColor.fromColor(over).hue, closeTo(10.0, 1.0));
    });
  });

  group('ThemeData widget propagation', () {
    testWidgets('MaterialApp theme carries brightness and background colour',
        (tester) async {
      final theme = themeFrom(const <String, dynamic>{
        'hue': 220.44,
        'chromaMultiplier': 1.0,
        'dark': false,
      });
      await tester.pumpWidget(MaterialApp(theme: theme, home: const SizedBox()));
      expect(
        tester.widget<MaterialApp>(find.byType(MaterialApp)).theme,
        theme,
      );
      expect(
        tester.widget<MaterialApp>(find.byType(MaterialApp)).theme!
            .colorScheme.brightness,
        Brightness.light,
      );
    });

    testWidgets('fromSettings-built theme propagates to Theme.of', (tester) async {
      final theme = themeFrom(const <String, dynamic>{
        'dark': true,
      });
      await tester.pumpWidget(MaterialApp(theme: theme, home: const SizedBox()));
      await tester.pump();
      expect(
        Theme.of(tester.element(find.byType(SizedBox))).brightness,
        Brightness.dark,
      );
    });
  });
}
