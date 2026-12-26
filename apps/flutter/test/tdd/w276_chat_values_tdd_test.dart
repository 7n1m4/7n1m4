// SPDX-License-Identifier: MIT

import 'package:anima_control/legacy/settings/chat_values.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('validateChat absent-key branch (line 65)', () {
    test('empty map validates valid (all absent -> daemon defaults)', () {
      expect(validateChat(<String, dynamic>{}).isValid, isTrue);
      expect(validateChat(<String, dynamic>{}).error, isNull);
    });

    test('partial map with only sendMode valid', () {
      final r = validateChat(<String, dynamic>{'sendMode': 'ctrl-enter'});
      expect(r.isValid, isTrue);
      expect(r.error, isNull);
    });

    test('partial map with only suggestMode valid', () {
      expect(validateChat(<String, dynamic>{'suggestMode': 'enter'}).isValid, isTrue);
    });

    test('partial map with only streamIdleTimeoutMs valid', () {
      expect(
        validateChat(<String, dynamic>{'streamIdleTimeoutMs': 5000}).isValid,
        isTrue,
      );
    });

    test('unknown keys alone do not invalidate (absent persisted keys)', () {
      expect(
        validateChat(<String, dynamic>{'unknown': 42}).isValid,
        isTrue,
      );
    });
  });

  group('validateChat mode values', () {
    test('unknown sendMode invalid with sanitized error', () {
      final r = validateChat(<String, dynamic>{'sendMode': 'space-bar'});
      expect(r.isValid, isFalse);
      expect(r.error, chatInvalidValuesError);
    });

    test('unknown suggestMode invalid with sanitized error', () {
      final r = validateChat(<String, dynamic>{'suggestMode': 'sometimes'});
      expect(r.isValid, isFalse);
      expect(r.error, chatInvalidValuesError);
    });

    test('non-string sendMode invalid', () {
      expect(validateChat(<String, dynamic>{'sendMode': 1}).isValid, isFalse);
    });

    test("suggestMode 'disabled' valid", () {
      expect(
        validateChat(<String, dynamic>{'suggestMode': 'disabled'}).isValid,
        isTrue,
      );
    });

    test('all known sendModes valid', () {
      for (final m in chatSendModes) {
        expect(validateChat(<String, dynamic>{'sendMode': m}).isValid, isTrue, reason: m);
      }
    });

    test('all known suggestModes valid', () {
      for (final m in chatSuggestModes) {
        expect(
          validateChat(<String, dynamic>{'suggestMode': m}).isValid,
          isTrue,
          reason: m,
        );
      }
    });

    test("suggestMode 'disabled' invalid as sendMode", () {
      expect(validateChat(<String, dynamic>{'sendMode': 'disabled'}).isValid, isFalse);
    });
  });

  group('validateChat streamIdleTimeoutMs', () {
    test('negative invalid', () {
      final r = validateChat(<String, dynamic>{'streamIdleTimeoutMs': -1});
      expect(r.isValid, isFalse);
      expect(r.error, chatInvalidValuesError);
    });

    test('double invalid even integral', () {
      expect(
        validateChat(<String, dynamic>{'streamIdleTimeoutMs': 30000.0}).isValid,
        isFalse,
      );
      expect(
        validateChat(<String, dynamic>{'streamIdleTimeoutMs': 1.5}).isValid,
        isFalse,
      );
    });

    test('string invalid', () {
      expect(
        validateChat(<String, dynamic>{'streamIdleTimeoutMs': '600000'}).isValid,
        isFalse,
      );
    });

    test('null present invalid', () {
      expect(
        validateChat(<String, dynamic>{'streamIdleTimeoutMs': null}).isValid,
        isFalse,
      );
    });

    test('0 valid', () {
      expect(
        validateChat(<String, dynamic>{'streamIdleTimeoutMs': 0}).isValid,
        isTrue,
      );
    });

    test('600000 valid', () {
      expect(
        validateChat(<String, dynamic>{'streamIdleTimeoutMs': 600000}).isValid,
        isTrue,
      );
    });

    test('legacy 30000 int is a valid timeout value', () {
      expect(
        validateChat(<String, dynamic>{
          'streamIdleTimeoutMs': chatLegacyStreamIdleTimeoutMs,
        }).isValid,
        isTrue,
      );
      expect(chatLegacyStreamIdleTimeoutMs, 30000);
    });
  });

  group('normalizeChat', () {
    test('empty map gains all chatDefaults exactly', () {
      final out = normalizeChat(<String, dynamic>{});
      expect(out, equals(chatDefaults));
      expect(out['sendMode'], 'enter');
      expect(out['suggestMode'], 'double-enter');
      expect(out['streamIdleTimeoutMs'], 600000);
      expect(out.length, 3);
    });

    test('legacy int 30000 migrates to 600000', () {
      final out = normalizeChat(<String, dynamic>{
        'streamIdleTimeoutMs': chatLegacyStreamIdleTimeoutMs,
      });
      expect(out['streamIdleTimeoutMs'], 600000);
      expect(out['streamIdleTimeoutMs'], isA<int>());
      expect(out['sendMode'], 'enter');
      expect(out['suggestMode'], 'double-enter');
    });

    test('legacy double 30000.0 NOT migrated, preserved, validation fails closed', () {
      final input = <String, dynamic>{'streamIdleTimeoutMs': 30000.0};
      final out = normalizeChat(input);
      expect(out['streamIdleTimeoutMs'], 30000.0);
      expect(out['streamIdleTimeoutMs'], isA<double>());
      expect(validateChat(out).isValid, isFalse);
      expect(validateChat(out).error, chatInvalidValuesError);
      // absent fields still filled around the preserved invalid value
      expect(out['sendMode'], 'enter');
      expect(out['suggestMode'], 'double-enter');
    });

    test('present invalid values copied unchanged', () {
      final out = normalizeChat(<String, dynamic>{
        'sendMode': 'bogus',
        'suggestMode': 42,
        'streamIdleTimeoutMs': -5,
      });
      expect(out['sendMode'], 'bogus');
      expect(out['suggestMode'], 42);
      expect(out['streamIdleTimeoutMs'], -5);
      expect(validateChat(out).isValid, isFalse);
    });

    test('present valid values not overwritten by defaults', () {
      final out = normalizeChat(<String, dynamic>{
        'sendMode': 'double-enter',
        'suggestMode': 'disabled',
        'streamIdleTimeoutMs': 0,
      });
      expect(out, equals(<String, dynamic>{
        'sendMode': 'double-enter',
        'suggestMode': 'disabled',
        'streamIdleTimeoutMs': 0,
      }));
    });

    test('unknown keys survive round-trip untouched', () {
      final out = normalizeChat(<String, dynamic>{
        'unknown': 42,
        'extra': 'keep',
        'sendMode': 'enter',
      });
      expect(out['unknown'], 42);
      expect(out['extra'], 'keep');
      expect(out['sendMode'], 'enter');
      expect(out['suggestMode'], 'double-enter');
      expect(out['streamIdleTimeoutMs'], 600000);
      expect(out.length, 5);
    });

    test('non-legacy int timeout preserved', () {
      final out = normalizeChat(<String, dynamic>{'streamIdleTimeoutMs': 30001});
      expect(out['streamIdleTimeoutMs'], 30001);
    });

    test('input map not mutated', () {
      final input = <String, dynamic>{'streamIdleTimeoutMs': 30000, 'x': 1};
      final out = normalizeChat(input);
      expect(input['streamIdleTimeoutMs'], 30000);
      expect(input.containsKey('sendMode'), isFalse);
      expect(out['streamIdleTimeoutMs'], 600000);
    });

    test('normalized empty map validates valid', () {
      expect(validateChat(normalizeChat(<String, dynamic>{})).isValid, isTrue);
    });
  });
}
