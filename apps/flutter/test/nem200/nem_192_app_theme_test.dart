// SPDX-License-Identifier: MIT

/// Deterministic edge-case coverage of `AppTheme` and `AppThemeSettings`:
/// daemon default fallbacks for missing/malformed keys, dark/light polarity,
/// seed colour hue wrapping and saturation clamping, and settings equality.
/// Every test is deterministic: no wall-clock reads (a fixed `now` is used
/// wherever `hueDynamic` is involved).
library nem_192_app_theme_test;

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/theme/app_theme.dart';

final _now = DateTime(2026, 1, 1, 12, 7, 30);

void main() {
  group('AppThemeSettings.fromSettings', () {
    test('missing keys fall back to the daemon serde defaults', () {
      final parsed = AppThemeSettings.fromSettings(const <String, dynamic>{});
      expect(parsed, AppThemeSettings.daemonDefaults);
      expect(parsed.hue, 220.44);
      expect(parsed.hueDynamic, isFalse);
      expect(parsed.chromaMultiplier, 1.0);
      expect(parsed.dark, isTrue);
    });

    test('partial settings keep the daemon defaults for missing fields', () {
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
  });

  group('AppTheme.fromParsed dark/light polarity', () {
    test('dark true yields dark brightness and canvas scaffold background', () {
      final settings = AppThemeSettings.fromSettings(const <String, dynamic>{
        'dark': true,
      });
      final theme = AppTheme.fromParsed(settings);
      expect(theme.colorScheme.brightness, Brightness.dark);
      expect(theme.scaffoldBackgroundColor, AppTheme.canvas);
    });

    test('dark false yields light brightness and scheme surface scaffold background', () {
      final settings = AppThemeSettings.fromSettings(const <String, dynamic>{
        'dark': false,
      });
      final theme = AppTheme.fromParsed(settings);
      expect(theme.colorScheme.brightness, Brightness.light);
      expect(theme.scaffoldBackgroundColor, theme.colorScheme.surface);
      expect(theme.scaffoldBackgroundColor, isNot(AppTheme.canvas));
    });
  });

  group('AppTheme.seedColor', () {
    test('hue wraps at 360 in both directions', () {
      expect(AppTheme.seedColor(370.0, 1.0), AppTheme.seedColor(10.0, 1.0));
      expect(AppTheme.seedColor(-10.0, 1.0), AppTheme.seedColor(350.0, 1.0));
    });

    test('saturation clamps to [0, 1] across chroma multiplier bounds', () {
      expect(
        HSLColor.fromColor(AppTheme.seedColor(0.0, 0.0)).saturation,
        0.0,
      );
      expect(
        HSLColor.fromColor(AppTheme.seedColor(0.0, -5.0)).saturation,
        0.0,
      );
      expect(
        HSLColor.fromColor(AppTheme.seedColor(0.0, 1000.0)).saturation,
        1.0,
      );
    });

    test('hueDynamic applies a deterministic offset from a fixed now', () {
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
        HSLColor.fromColor(shifted).hue,
        closeTo(HSLColor.fromColor(base).hue + 45.0, 1.0),
      );
      // A fixed now is reproducible across calls.
      expect(
        AppTheme.seedColor(220.44, 1.0, hueDynamic: true, now: () => _now),
        shifted,
      );
    });
  });

  group('AppThemeSettings equality', () {
    test('equality and hashCode reflect all four fields', () {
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

  group('AppTheme.fromParsed options', () {
    test('disableTransitions and reduceMotion behave from parsed settings', () {
      final dynamicSettings = AppThemeSettings.fromSettings(const <String, dynamic>{
        'hueDynamic': true,
        'hue': 220.44,
        'chromaMultiplier': 1.0,
        'dark': true,
      });
      final withMotion = AppTheme.fromParsed(
        dynamicSettings,
        now: () => _now,
        reduceMotion: false,
      );
      final reduced = AppTheme.fromParsed(
        dynamicSettings,
        now: () => _now,
        reduceMotion: true,
      );
      expect(withMotion.colorScheme, isNot(reduced.colorScheme));

      final instant = AppTheme.fromParsed(
        AppThemeSettings.daemonDefaults,
        disableTransitions: true,
      );
      expect(instant.pageTransitionsTheme, isNotNull);
      final normal = AppTheme.fromParsed(AppThemeSettings.daemonDefaults);
      expect(normal.pageTransitionsTheme, isNot(instant.pageTransitionsTheme));
    });
  });
}
