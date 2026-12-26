// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/legacy/user_profile/user_profile_values.dart';

void main() {
  group('userProfileValues edge cases', () {
    test('defaults cover every persisted key with daemon serde values', () {
      expect(userProfilePersistedKeys, <String>[
        'name',
        'description',
        'prompt',
        'voiceProfileId',
      ]);
      expect(userProfileDefaults, <String, dynamic>{
        'name': 'Richy',
        'description':
            'A hands-on, down-to-earth creator who loves building things from scratch. '
            'Prefers honest, direct conversation and cozy downtime after a long day of work.',
        'prompt': '',
        'voiceProfileId': '',
      });
    });

    test('validateUserProfile accepts absent fields and valid strings', () {
      expect(validateUserProfile(<String, dynamic>{}), equals(UserProfileValidation.valid));
      expect(validateUserProfile(<String, dynamic>{'name': 'Ada'}), equals(UserProfileValidation.valid));
      expect(validateUserProfile(<String, dynamic>{
        'name': 'Ada',
        'description': 'desc',
        'prompt': 'system: be helpful',
        'voiceProfileId': 'prof-1',
      }), equals(UserProfileValidation.valid));
      expect(UserProfileValidation.valid.isValid, isTrue);
      expect(UserProfileValidation.valid.error, isNull);
      expect(UserProfileValidation.invalid.isValid, isFalse);
      expect(UserProfileValidation.invalid.error, userProfileInvalidValuesError);
    });

    test('validateUserProfile fails closed on non-string present fields', () {
      for (final key in userProfilePersistedKeys) {
        final invalid = <String, dynamic>{key: 42};
        expect(validateUserProfile(invalid), equals(UserProfileValidation.invalid));
        final nullVal = <String, dynamic>{key: null};
        expect(validateUserProfile(nullVal), equals(UserProfileValidation.invalid));
      }
    });

    test('validateUserProfile rejects unsafe voiceProfileId and accepts safe ids', () {
      final safe = <String, dynamic>{'voiceProfileId': ''};
      expect(validateUserProfile(safe), equals(UserProfileValidation.valid));
      for (final id in <String>['prof_1', 'PROF-1', 'profile.v2', 'a']) {
        expect(validateUserProfile(<String, dynamic>{'voiceProfileId': id}), equals(UserProfileValidation.valid));
      }
      for (final id in <String>['prof 1', 'prof/1', 'prof:1', 'prof+1', 'prof\t1', 'prof\n1', ';drop table']) {
        expect(validateUserProfile(<String, dynamic>{'voiceProfileId': id}), equals(UserProfileValidation.invalid));
      }
    });

    test('normalizeUserProfile fills absent fields, keeps present values, preserves unknown keys', () {
      final input = <String, dynamic>{
        'name': 'Ada',
        'extra': 'kept',
      };
      final result = normalizeUserProfile(input);
      expect(result, <String, dynamic>{
        'name': 'Ada',
        'description': userProfileDefaults['description'],
        'prompt': '',
        'voiceProfileId': '',
        'extra': 'kept',
      });
      // Source map is not mutated.
      expect(input.containsKey('description'), isFalse);
      expect(input.containsKey('prompt'), isFalse);
      expect(input.containsKey('voiceProfileId'), isFalse);
    });

    test('normalizeUserProfile round-trips an empty map through defaults and re-validation', () {
      final empty = <String, dynamic>{};
      final patched = normalizeUserProfile(empty);
      expect(patched.length, 4);
      expect(patched, userProfileDefaults);
      expect(validateUserProfile(patched), equals(UserProfileValidation.valid));
      // JSON round-trip stability.
      final decoded = Map<String, dynamic>.from(patched);
      expect(validateUserProfile(decoded), equals(UserProfileValidation.valid));
    });
  });
}
