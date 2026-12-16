// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/settings/chat_values.dart';

void main() {
  group('defaults', () {
    test('chatPersistedKeys lists exactly the three persisted fields', () {
      expect(chatPersistedKeys, <String>[
        'sendMode',
        'suggestMode',
        'streamIdleTimeoutMs',
      ]);
    });

    test('chatDefaults are the daemon serde defaults', () {
      expect(chatDefaults, <String, dynamic>{
        'sendMode': 'enter',
        'suggestMode': 'double-enter',
        'streamIdleTimeoutMs': 600000,
      });
    });

    test('chatLegacyStreamIdleTimeoutMs is the TS-store 30s value', () {
      expect(chatLegacyStreamIdleTimeoutMs, 30000);
    });
  });

  group('valid values parse', () {
    test('all three valid fields validate cleanly', () {
      final result = validateChat(<String, dynamic>{
        'sendMode': 'ctrl-enter',
        'suggestMode': 'disabled',
        'streamIdleTimeoutMs': 120000,
      });
      expect(result.isValid, isTrue);
      expect(result.error, isNull);
    });

    test('each sendMode accepts all enum spellings', () {
      for (final mode in chatSendModes) {
        final result = validateChat(<String, dynamic>{'sendMode': mode});
        expect(result.isValid, isTrue, reason: 'mode $mode');
      }
    });

    test('each suggestMode accepts all enum spellings', () {
      for (final mode in chatSuggestModes) {
        final result = validateChat(<String, dynamic>{'suggestMode': mode});
        expect(result.isValid, isTrue, reason: 'mode $mode');
      }
    });
  });

  group('wrong-type / missing fields fail closed', () {
    test('missing fields fall back to daemon defaults (still valid)', () {
      final result = validateChat(<String, dynamic>{});
      expect(result.isValid, isTrue);
    });

    test('wrong-type sendMode invalid', () {
      expect(validateChat(<String, dynamic>{'sendMode': 42}).isValid, isFalse);
      expect(validateChat(<String, dynamic>{'sendMode': null}).isValid, isFalse);
    });

    test('wrong-type suggestMode invalid', () {
      expect(validateChat(<String, dynamic>{'suggestMode': true}).isValid,
          isFalse);
      expect(validateChat(<String, dynamic>{'suggestMode': 1}).isValid, isFalse);
    });

    test('unknown sendMode / suggestMode invalid', () {
      expect(validateChat(<String, dynamic>{'sendMode': 'shift-enter'}).isValid,
          isFalse);
      expect(validateChat(<String, dynamic>{'suggestMode': 'never'}).isValid,
          isFalse);
    });

    test('streamIdleTimeoutMs wrong types invalid', () {
      expect(validateChat(<String, dynamic>{
        'streamIdleTimeoutMs': '600000',
      }).isValid, isFalse);
      expect(validateChat(<String, dynamic>{
        'streamIdleTimeoutMs': 600000.0,
      }).isValid, isFalse);
    });
  });

  group('bounds', () {
    test('streamIdleTimeoutMs zero is valid, negative is invalid', () {
      expect(validateChat(<String, dynamic>{
        'streamIdleTimeoutMs': 0,
      }).isValid, isTrue);
      expect(validateChat(<String, dynamic>{
        'streamIdleTimeoutMs': -1,
      }).isValid, isFalse);
    });

    test('valid large streamIdleTimeoutMs is accepted', () {
      expect(validateChat(<String, dynamic>{
        'streamIdleTimeoutMs': 86400000,
      }).isValid, isTrue);
    });

    test('a present field invalid fails closed even when others valid', () {
      expect(validateChat(<String, dynamic>{
        'sendMode': 'enter',
        'suggestMode': 'disabled',
        'streamIdleTimeoutMs': -5,
      }).isValid, isFalse);
    });
  });

  group('normalizeChat round-trip', () {
    test('fills absent persisted fields from defaults', () {
      final result = normalizeChat(<String, dynamic>{});
      expect(result, <String, dynamic>{
        'sendMode': 'enter',
        'suggestMode': 'double-enter',
        'streamIdleTimeoutMs': 600000,
      });
    });

    test('leaves present values unchanged, valid or not', () {
      final result = normalizeChat(<String, dynamic>{
        'sendMode': 'not-a-mode',
        'streamIdleTimeoutMs': -5,
      });
      expect(result['sendMode'], 'not-a-mode');
      expect(result['streamIdleTimeoutMs'], -5);
      expect(result.containsKey('suggestMode'), isTrue);
      expect(result['suggestMode'], 'double-enter');
    });

    test('unknown keys survive the round-trip untouched', () {
      final result = normalizeChat(<String, dynamic>{
        'sendMode': 'enter',
        'extraKey': 'extraValue',
        'another': 123,
      });
      expect(result['extraKey'], 'extraValue');
      expect(result['another'], 123);
      expect(result.containsKey('suggestMode'), isTrue);
    });

    test('legacy 30000 streamIdleTimeoutMs migrates to 600000 default', () {
      final result = normalizeChat(<String, dynamic>{
        'streamIdleTimeoutMs': chatLegacyStreamIdleTimeoutMs,
      });
      expect(result['streamIdleTimeoutMs'], 600000);
    });

    test('a malformed double 30000.0 survives and fails validation', () {
      final result = normalizeChat(<String, dynamic>{
        'streamIdleTimeoutMs': 30000.0,
      });
      expect(result['streamIdleTimeoutMs'], 30000.0);
      expect(validateChat(result).isValid, isFalse);
    });

    test('input map is not mutated by normalizeChat', () {
      final input = <String, dynamic>{'sendMode': 'enter'};
      normalizeChat(input);
      expect(input, <String, dynamic>{'sendMode': 'enter'});
    });
  });
}
