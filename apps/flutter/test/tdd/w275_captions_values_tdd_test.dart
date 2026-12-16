// SPDX-License-Identifier: MIT
import 'package:anima_control/features/settings/captions_values.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('bool fields', () {
    test('non-bool enabled/followStageVisibility/headTethered invalid', () {
      for (final key in [
        'enabled',
        'followStageVisibility',
        'headTetheredCaptionEnabled',
      ]) {
        for (final v in ['yes', 1, 0, null]) {
          final r = validateCaptions({key: v});
          expect(r.isValid, isFalse, reason: '$key=$v');
          expect(r.error, captionsInvalidValuesError);
        }
        expect(validateCaptions({key: true}).isValid, isTrue);
        expect(validateCaptions({key: false}).isValid, isTrue);
      }
    });
  });

  group('docking/layoutMode', () {
    test('unknown docking invalid, valid pass', () {
      expect(validateCaptions({'docking': 'left'}).isValid, isFalse);
      expect(validateCaptions({'docking': 'left'}).error,
          captionsInvalidValuesError);
      expect(validateCaptions({'docking': 123}).isValid, isFalse);
      for (final v in captionsDockingValues) {
        expect(validateCaptions({'docking': v}).isValid, isTrue, reason: v);
      }
    });

    test('unknown layoutMode invalid, valid pass', () {
      expect(validateCaptions({'layoutMode': 'grid'}).isValid, isFalse);
      expect(
          validateCaptions({'layoutMode': 'grid'}).error,
          captionsInvalidValuesError);
      expect(validateCaptions({'layoutMode': 1}).isValid, isFalse);
      for (final v in captionsLayoutModes) {
        expect(validateCaptions({'layoutMode': v}).isValid, isTrue, reason: v);
      }
    });
  });

  group('numeric ranges', () {
    test('fontSize 49/201 invalid 50/200 valid', () {
      expect(validateCaptions({'fontSize': 49}).isValid, isFalse);
      expect(validateCaptions({'fontSize': 49.9}).isValid, isFalse);
      expect(validateCaptions({'fontSize': 201}).isValid, isFalse);
      expect(validateCaptions({'fontSize': 50}).isValid, isTrue);
      expect(validateCaptions({'fontSize': 50.0}).isValid, isTrue);
      expect(validateCaptions({'fontSize': 200}).isValid, isTrue);
      expect(validateCaptions({'fontSize': double.nan}).isValid, isFalse);
      expect(validateCaptions({'fontSize': 'big'}).isValid, isFalse);
    });

    test('opacity -1/101 invalid boundaries valid', () {
      expect(validateCaptions({'opacity': -1}).isValid, isFalse);
      expect(validateCaptions({'opacity': 101}).isValid, isFalse);
      expect(validateCaptions({'opacity': 0}).isValid, isTrue);
      expect(validateCaptions({'opacity': 100}).isValid, isTrue);
      expect(validateCaptions({'opacity': double.infinity}).isValid, isFalse);
    });

    test('resetTrigger negative/double invalid 0 valid', () {
      expect(validateCaptions({'resetTrigger': -1}).isValid, isFalse);
      expect(validateCaptions({'resetTrigger': 1.0}).isValid, isFalse);
      expect(validateCaptions({'resetTrigger': 0.5}).isValid, isFalse);
      expect(validateCaptions({'resetTrigger': '0'}).isValid, isFalse);
      expect(validateCaptions({'resetTrigger': 0}).isValid, isTrue);
      expect(validateCaptions({'resetTrigger': 42}).isValid, isTrue);
    });
  });

  group('headTetheredCaptionOffset', () {
    test('non-Map invalid (line 110)', () {
      for (final v in ['offset', 15, -15, null, [0, -15]]) {
        final r = validateCaptions({'headTetheredCaptionOffset': v});
        expect(r.isValid, isFalse, reason: '$v');
        expect(r.error, captionsInvalidValuesError);
      }
    });

    test('map missing x/y invalid', () {
      expect(
          validateCaptions({
            'headTetheredCaptionOffset': {'x': 0}
          }).isValid,
          isFalse);
      expect(
          validateCaptions({
            'headTetheredCaptionOffset': {'y': -15}
          }).isValid,
          isFalse);
      expect(
          validateCaptions({'headTetheredCaptionOffset': <String, dynamic>{}})
              .isValid,
          isFalse);
      expect(
          validateCaptions({
            'headTetheredCaptionOffset': {'x': '0', 'y': -15}
          }).isValid,
          isFalse);
    });

    test('NaN/infinite invalid', () {
      expect(
          validateCaptions({
            'headTetheredCaptionOffset': {'x': double.nan, 'y': 0}
          }).isValid,
          isFalse);
      expect(
          validateCaptions({
            'headTetheredCaptionOffset': {'x': 0, 'y': double.infinity}
          }).isValid,
          isFalse);
      expect(
          validateCaptions({
            'headTetheredCaptionOffset': {'x': double.negativeInfinity, 'y': 0}
          }).isValid,
          isFalse);
    });

    test('valid {x:0,y:-15} valid (line 100)', () {
      final r = validateCaptions({
        'headTetheredCaptionOffset': {'x': 0, 'y': -15}
      });
      expect(r.isValid, isTrue);
      expect(r.error, isNull);
      expect(
          validateCaptions({
            'headTetheredCaptionOffset': {'x': 0.0, 'y': -15.0}
          }).isValid,
          isTrue);
    });
  });

  group('normalizeCaptions', () {
    test('legacy font_size migrated and removed', () {
      final r = normalizeCaptions({'font_size': 120.0});
      expect(r['fontSize'], 120.0);
      expect(r.containsKey('font_size'), isFalse);
      expect(validateCaptions(r).isValid, isTrue);
    });

    test('out-of-range migrated preserved so validate fails', () {
      final r = normalizeCaptions({'font_size': 999});
      expect(r['fontSize'], 999);
      expect(r.containsKey('font_size'), isFalse);
      expect(validateCaptions(r).isValid, isFalse);
      expect(validateCaptions(r).error, captionsInvalidValuesError);
    });

    test('present fontSize wins over legacy', () {
      // Existing fontSize present: migration skipped (fontSize != null).
      final r = normalizeCaptions({'fontSize': 80, 'font_size': 120});
      expect(r['fontSize'], 80);
    });

    test('absent filled from defaults, offset deep-copied', () {
      final r = normalizeCaptions({});
      for (final e in captionsDefaults.entries) {
        expect(r[e.key], e.value, reason: e.key);
      }
      expect(validateCaptions(r).isValid, isTrue);
      // Mutating result offset must not mutate defaults.
      (r['headTetheredCaptionOffset'] as Map<String, dynamic>)['x'] = 999;
      expect(captionsDefaults['headTetheredCaptionOffset'], {'x': 0.0, 'y': -15.0});
      // A fresh normalize still yields pristine offset.
      final r2 = normalizeCaptions({});
      expect(r2['headTetheredCaptionOffset'], {'x': 0.0, 'y': -15.0});
    });

    test('unknown keys survive, present invalid unchanged', () {
      final r = normalizeCaptions({'unknownKey': 'keep', 'fontSize': 999, 'enabled': 'yes'});
      expect(r['unknownKey'], 'keep');
      expect(r['fontSize'], 999);
      expect(r['enabled'], 'yes');
      expect(validateCaptions(r).isValid, isFalse);
    });

    test('input map not mutated by normalize', () {
      final input = <String, dynamic>{'font_size': 90};
      normalizeCaptions(input);
      expect(input, {'font_size': 90});
    });
  });
}
