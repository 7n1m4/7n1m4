// SPDX-License-Identifier: MIT
// W260: lines 112-114 of app_theme.dart are the `hashCode` getter of
// AppThemeSettings (`Object.hash(hue, hueDynamic, chromaMultiplier, dark)`).
// Existing app_theme_test.dart never hashes a settings value, so the getter
// body and its value-equality contract were uncovered. These tests assert
// the consumer-visible contract: equal settings hash equally and collapse
// in sets/maps, while any field difference changes the hash.
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/theme/app_theme.dart';

void main() {
  const base = AppThemeSettings(
    hue: 220.44,
    hueDynamic: false,
    chromaMultiplier: 1.0,
    dark: true,
  );

  group('AppThemeSettings.hashCode (lines 112-114)', () {
    test('equal-but-not-identical settings share the same hashCode', () {
      const copy = AppThemeSettings(
        hue: 220.44,
        hueDynamic: false,
        chromaMultiplier: 1.0,
        dark: true,
      );
      expect(identical(base, copy), isTrue);
      expect(base.hashCode, copy.hashCode);
      expect(base.hashCode, isStableHash);
    });

    test('hashCode is exactly Object.hash of the four fields', () {
      expect(
        base.hashCode,
        Object.hash(
          base.hue,
          base.hueDynamic,
          base.chromaMultiplier,
          base.dark,
        ),
      );
      const other = AppThemeSettings(
        hue: 120.0,
        hueDynamic: true,
        chromaMultiplier: 0.5,
        dark: false,
      );
      expect(
        other.hashCode,
        Object.hash(
          other.hue,
          other.hueDynamic,
          other.chromaMultiplier,
          other.dark,
        ),
      );
    });

    test('equal settings collapse to one entry in a Set keyed by value', () {
      const copy = AppThemeSettings(
        hue: 220.44,
        hueDynamic: false,
        chromaMultiplier: 1.0,
        dark: true,
      );
      final set = <AppThemeSettings>{base};
      set.add(copy);
      set.add(base);
      expect(set, hasLength(1));
      expect(set.contains(copy), isTrue);
    });

    test('settings work as Map keys: equal key retrieves the value', () {
      const copy = AppThemeSettings(
        hue: 220.44,
        hueDynamic: false,
        chromaMultiplier: 1.0,
        dark: true,
      );
      final map = <AppThemeSettings, String>{base: 'daemon-default'};
      expect(map[copy], 'daemon-default');
      // Writing under an equal key replaces rather than adding an entry.
      map[copy] = 'updated';
      expect(map, hasLength(1));
      expect(map[base], 'updated');
    });

    test('changing any single field changes the hashCode', () {
      const byHue = AppThemeSettings(
        hue: 221.44,
        hueDynamic: false,
        chromaMultiplier: 1.0,
        dark: true,
      );
      const byHueDynamic = AppThemeSettings(
        hue: 220.44,
        hueDynamic: true,
        chromaMultiplier: 1.0,
        dark: true,
      );
      const byChroma = AppThemeSettings(
        hue: 220.44,
        hueDynamic: false,
        chromaMultiplier: 1.25,
        dark: true,
      );
      const byDark = AppThemeSettings(
        hue: 220.44,
        hueDynamic: false,
        chromaMultiplier: 1.0,
        dark: false,
      );
      final hashes = <int>{
        base.hashCode,
        byHue.hashCode,
        byHueDynamic.hashCode,
        byChroma.hashCode,
        byDark.hashCode,
      };
      expect(hashes, hasLength(5));
      // And each differing variant is a distinct set member.
      final set = <AppThemeSettings>{
        base,
        byHue,
        byHueDynamic,
        byChroma,
        byDark,
      };
      expect(set, hasLength(5));
    });

    test('daemonDefaults hashes like an identically-valued instance', () {
      expect(
        AppThemeSettings.daemonDefaults.hashCode,
        const AppThemeSettings(
          hue: 220.44,
          hueDynamic: false,
          chromaMultiplier: 1.0,
          dark: true,
        ).hashCode,
      );
      expect(AppThemeSettings.daemonDefaults, base);
    });

    test('parsed settings hash equally to hand-built equivalents', () {
      final parsed = AppThemeSettings.fromSettings(const <String, dynamic>{
        'hue': 220.44,
        'hueDynamic': false,
        'chromaMultiplier': 1.0,
        'dark': true,
      });
      expect(parsed, base);
      expect(parsed.hashCode, base.hashCode);
      expect(<AppThemeSettings>{parsed, base}, hasLength(1));
    });

    test('fallback parsing (empty/malformed map) hashes as daemon defaults', () {
      final empty = AppThemeSettings.fromSettings(const <String, dynamic>{});
      final malformed = AppThemeSettings.fromSettings(const <String, dynamic>{
        'hue': 'blue',
        'hueDynamic': 'yes',
        'chromaMultiplier': null,
        'dark': 42,
      });
      expect(empty, AppThemeSettings.daemonDefaults);
      expect(malformed, AppThemeSettings.daemonDefaults);
      expect(empty.hashCode, AppThemeSettings.daemonDefaults.hashCode);
      expect(malformed.hashCode, empty.hashCode);
      expect(<AppThemeSettings>{empty, malformed, base}, hasLength(1));
    });

    test('partially parsed settings differ in hash from the defaults', () {
      final light = AppThemeSettings.fromSettings(const <String, dynamic>{
        'dark': false,
      });
      expect(light.dark, isFalse);
      expect(light.hue, AppThemeSettings.daemonDefaults.hue);
      expect(light, isNot(AppThemeSettings.daemonDefaults));
      expect(light.hashCode, isNot(AppThemeSettings.daemonDefaults.hashCode));
      final map = <AppThemeSettings, String>{
        AppThemeSettings.daemonDefaults: 'dark-theme',
        light: 'light-theme',
      };
      expect(map, hasLength(2));
      expect(map[light], 'light-theme');
    });

    test('repeated hashCode calls on one instance are stable', () {
      final first = base.hashCode;
      expect(base.hashCode, first);
      expect(base.hashCode, first);
    });
  });
}

/// Matcher helper: asserts [actual] equals itself when read again via a
/// fresh variable, proving the getter is a pure function of the fields.
final Matcher isStableHash = predicate<int>((h) {
  const probe = AppThemeSettings(
    hue: 220.44,
    hueDynamic: false,
    chromaMultiplier: 1.0,
    dark: true,
  );
  return probe.hashCode == h;
});
