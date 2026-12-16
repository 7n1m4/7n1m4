// SPDX-License-Identifier: MIT

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/theme/app_theme.dart';

void main() {
  group('AppThemeSettings defaults', () {
    test('daemonDefaults match the daemon serde defaults', () {
      expect(AppThemeSettings.daemonDefaults.hue, 220.44);
      expect(AppThemeSettings.daemonDefaults.hueDynamic, isFalse);
      expect(AppThemeSettings.daemonDefaults.chromaMultiplier, 1.0);
      expect(AppThemeSettings.daemonDefaults.dark, isTrue);
    });

    test('empty settings map falls back to daemon defaults', () {
      final settings = AppThemeSettings.fromSettings(const <String, dynamic>{});
      expect(settings, AppThemeSettings.daemonDefaults);
    });

    test('non-finite hue falls back to the daemon default', () {
      final nan = AppThemeSettings.fromSettings(const <String, dynamic>{'hue': double.nan});
      final inf = AppThemeSettings.fromSettings(const <String, dynamic>{'hue': double.infinity});
      final negInf = AppThemeSettings.fromSettings(const <String, dynamic>{'hue': double.negativeInfinity});
      expect(nan.hue, 220.44);
      expect(inf.hue, 220.44);
      expect(negInf.hue, 220.44);
    });
  });

  group('field round-trip (exact source field names)', () {
    test('constructor fields round-trip through fromSettings', () {
      const original = AppThemeSettings(
        hue: 210.5,
        hueDynamic: true,
        chromaMultiplier: 1.3,
        dark: false,
      );
      final fromMap = AppThemeSettings.fromSettings(<String, dynamic>{
        'hue': original.hue,
        'hueDynamic': original.hueDynamic,
        'chromaMultiplier': original.chromaMultiplier,
        'dark': original.dark,
      });
      expect(fromMap, original);
    });
  });

  group('hue sanitization', () {
    test('out-of-range hue wraps into valid degrees in seedColor', () {
      expect(AppTheme.seedColor(400, 1.0), AppTheme.seedColor(40, 1.0));
      expect(AppTheme.seedColor(-40, 1.0), AppTheme.seedColor(320, 1.0));
      expect(AppTheme.seedColor(720, 1.0), AppTheme.seedColor(0, 1.0));
    });
  });

  group('seedColor', () {
    test('produces distinct valid opaque colors for different hues', () {
      final red = AppTheme.seedColor(0, 1.0);
      final green = AppTheme.seedColor(120, 1.0);
      final blue = AppTheme.seedColor(240, 1.0);
      expect((red.a * 255).round(), 0xFF);
      expect((green.a * 255).round(), 0xFF);
      expect((blue.a * 255).round(), 0xFF);
      expect(red, isNot(equals(green)));
      expect(green, isNot(equals(blue)));
      expect(red, isNot(equals(blue)));
    });
  });

  group('fromParsed ThemeData', () {
    test('dark settings yield dark brightness and use material 3', () {
      final theme = AppTheme.fromParsed(const AppThemeSettings(
        hue: 220.44,
        hueDynamic: false,
        chromaMultiplier: 1.0,
        dark: true,
      ));
      expect(theme.useMaterial3, isTrue);
      expect(theme.brightness, Brightness.dark);
    });

    test('light settings yield light brightness', () {
      final theme = AppTheme.fromParsed(const AppThemeSettings(
        hue: 220.44,
        hueDynamic: false,
        chromaMultiplier: 1.0,
        dark: false,
      ));
      expect(theme.useMaterial3, isTrue);
      expect(theme.brightness, Brightness.light);
    });
  });

  group('palette swatches', () {
    test('exposes canvas, surface, subtle as non-transparent swatches', () {
      final swatches = <Color>[
        AppTheme.canvas,
        AppTheme.surface,
        AppTheme.subtle,
      ];
      expect(swatches.length, 3);
      for (final swatch in swatches) {
        expect((swatch.a * 255).round(), 0xFF);
      }
    });
  });
}
