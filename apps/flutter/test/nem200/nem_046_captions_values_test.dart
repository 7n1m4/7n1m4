// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/settings/captions_values.dart';

void main() {
  group('captions_values defaults', () {
    test('captionsDefaults carries every persisted key with daemon defaults', () {
      expect(captionsDefaults.keys.toSet(), captionsPersistedKeys.toSet());
      expect(captionsDefaults['enabled'], isTrue);
      expect(captionsDefaults['fontSize'], 100.0);
      expect(captionsDefaults['opacity'], 20.0);
      expect(captionsDefaults['docking'], 'none');
      expect(captionsDefaults['followStageVisibility'], isTrue);
      expect(captionsDefaults['followStagePosition'], isTrue);
      expect(captionsDefaults['layoutMode'], 'single');
      expect(captionsDefaults['resetTrigger'], 0);
      expect(captionsDefaults['headTetheredCaptionEnabled'], isFalse);
      expect(captionsDefaults['headTetheredCaptionOffset'],
          <String, dynamic>{'x': 0.0, 'y': -15.0});
      expect(captionsDefaults['headTetheredCaptionFollowStrength'], 100.0);
    });

    test('captionsDockingValues and captionsLayoutModes contain only wire spellings', () {
      expect(captionsDockingValues, <String>{'top', 'bottom', 'head', 'none'});
      expect(captionsLayoutModes, <String>{'single', 'multi'});
    });

    test('captionsInvalidValuesError is a sanitized message, never echoing raw input', () {
      expect(captionsInvalidValuesError,
          'Captions settings contain invalid values. Check each field and try again.');
    });
  });

  group('validateCaptions valid drafts', () {
    test('all fields present and in range validates', () {
      final result = validateCaptions(<String, dynamic>{
        'enabled': true,
        'fontSize': 100.0,
        'opacity': 20.0,
        'docking': 'none',
        'followStageVisibility': true,
        'followStagePosition': true,
        'layoutMode': 'single',
        'resetTrigger': 0,
        'headTetheredCaptionEnabled': false,
        'headTetheredCaptionOffset': <String, dynamic>{'x': 0.0, 'y': -15.0},
        'headTetheredCaptionFollowStrength': 100.0,
      });
      expect(result.isValid, isTrue);
      expect(result.error, isNull);
    });

    test('boundary numeric values validate at inclusive min and max', () {
      final result = validateCaptions(<String, dynamic>{
        'fontSize': 50,
        'opacity': 0,
        'headTetheredCaptionFollowStrength': 100,
        'resetTrigger': 0,
      });
      expect(result.isValid, isTrue);
      expect(result.error, isNull);
    });

    test('absent fields are left to daemon defaults and still validate', () {
      final result = validateCaptions(<String, dynamic>{'enabled': false});
      expect(result.isValid, isTrue);
      expect(result.error, isNull);
    });

    test('empty map validates because all fields are optional', () {
      final result = validateCaptions(<String, dynamic>{});
      expect(result.isValid, isTrue);
      expect(result.error, isNull);
    });
  });

  group('validateCaptions invalid drafts fail closed', () {
    test('bool fields reject non-bools', () {
      for (final key in <String>{
        'enabled',
        'followStageVisibility',
        'followStagePosition',
        'headTetheredCaptionEnabled',
      }) {
        final result = validateCaptions(<String, dynamic>{key: 'yes'});
        expect(result.isValid, isFalse, reason: '$key accepted a string');
        expect(result.error, captionsInvalidValuesError);
      }
    });

    test('numeric fields reject out-of-range, non-finite, and non-numeric', () {
      expect(validateCaptions(<String, dynamic>{'fontSize': 49}).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{'fontSize': 201}).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{'fontSize': double.nan}).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{'fontSize': 'big'}).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{'opacity': -0.1}).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{'opacity': 100.1}).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{'headTetheredCaptionFollowStrength': -1}).isValid,
          isFalse);
      expect(
          validateCaptions(<String, dynamic>{'headTetheredCaptionFollowStrength': 101}).isValid,
          isFalse);
    });

    test('enum fields reject unknown strings and non-strings', () {
      expect(validateCaptions(<String, dynamic>{'docking': 'center'}).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{'docking': 42}).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{'layoutMode': 'dual'}).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{'layoutMode': true}).isValid, isFalse);
    });

    test('resetTrigger rejects doubles, negatives, and non-ints', () {
      expect(validateCaptions(<String, dynamic>{'resetTrigger': 1.5}).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{'resetTrigger': -3}).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{'resetTrigger': '5'}).isValid, isFalse);
    });

    test('headTetheredCaptionOffset rejects non-maps and non-numeric components', () {
      expect(validateCaptions(<String, dynamic>{'headTetheredCaptionOffset': 'x'}).isValid,
          isFalse);
      expect(validateCaptions(<String, dynamic>{'headTetheredCaptionOffset': <String, dynamic>{}})
          .isValid,
          isFalse);
      expect(validateCaptions(<String, dynamic>{
        'headTetheredCaptionOffset': <String, dynamic>{'x': '0', 'y': -15.0}
      }).isValid, isFalse);
      expect(validateCaptions(<String, dynamic>{
        'headTetheredCaptionOffset': <String, dynamic>{'x': double.infinity, 'y': -15.0}
      }).isValid, isFalse);
    });
  });

  group('normalizeCaptions round-trip', () {
    test('fills only absent fields with defaults and leaves present values verbatim', () {
      final result = normalizeCaptions(<String, dynamic>{
        'enabled': false,
        'fontSize': 77.0,
      });
      expect(result['enabled'], isFalse);
      expect(result['fontSize'], 77.0);
      expect(result['opacity'], 20.0);
      expect(result['docking'], 'none');
      expect(result['resetTrigger'], 0);
      expect(result.length, captionsPersistedKeys.length);
    });

    test('legacy font_size migrates to fontSize and removes the legacy key', () {
      final result = normalizeCaptions(<String, dynamic>{
        'font_size': 123.0,
      });
      expect(result.containsKey('font_size'), isFalse);
      expect(result['fontSize'], 123.0);
    });

    test('an out-of-range migrated font_size stays so validateCaptions still fails closed', () {
      final normalized = normalizeCaptions(<String, dynamic>{
        'font_size': 999.0,
      });
      expect(normalized['fontSize'], 999.0);
      expect(validateCaptions(normalized).isValid, isFalse);
    });

    test('unknown keys survive the round-trip untouched', () {
      final result = normalizeCaptions(<String, dynamic>{
        'enabled': true,
        'customKey': 'customValue',
      });
      expect(result['customKey'], 'customValue');
      expect(result['enabled'], isTrue);
    });

    test('normalize then validate is stable: valid input stays valid after normalization', () {
      final input = <String, dynamic>{
        'fontSize': 150.0,
        'opacity': 50.0,
      };
      final normalized = normalizeCaptions(input);
      expect(validateCaptions(normalized).isValid, isTrue);
    });
  });

  group('CaptionsValidation', () {
    test('valid and invalid are canonical singletons with correct error and isValid', () {
      expect(CaptionsValidation.valid.isValid, isTrue);
      expect(CaptionsValidation.valid.error, isNull);
      expect(CaptionsValidation.invalid.isValid, isFalse);
      expect(CaptionsValidation.invalid.error, captionsInvalidValuesError);
    });
  });
}
