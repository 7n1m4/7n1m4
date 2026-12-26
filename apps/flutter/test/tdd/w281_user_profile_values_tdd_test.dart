// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/legacy/user_profile/user_profile_values.dart';

void main() {
  const err =
      'User profile settings contain invalid values. Check each field and try again.';

  group('validateUserProfile missing-key branch (line 59)', () {
    test('empty map is valid (all keys absent skipped)', () {
      final r = validateUserProfile(<String, dynamic>{});
      expect(r.isValid, isTrue);
      expect(r.error, isNull);
    });

    test('only name present valid, other 3 absent skipped', () {
      expect(validateUserProfile({'name': 'Ada'}).isValid, isTrue);
    });

    test('only description present valid', () {
      expect(validateUserProfile({'description': 'd'}).isValid, isTrue);
    });

    test('only prompt present valid (empty string)', () {
      expect(validateUserProfile({'prompt': ''}).isValid, isTrue);
    });

    test('only voiceProfileId present valid', () {
      expect(validateUserProfile({'voiceProfileId': 'v1'}).isValid, isTrue);
    });

    test('three keys present, missing voiceProfileId skipped', () {
      expect(
        validateUserProfile({'name': 'A', 'description': 'd', 'prompt': 'p'}).isValid,
        isTrue,
      );
    });

    test('missing name but present invalid prompt still fails closed', () {
      // Proves loop does not return early on first absent key.
      final r = validateUserProfile({'prompt': 42});
      expect(r.isValid, isFalse);
      expect(r.error, err);
    });

    test('absent first keys, invalid voiceProfileId at end still fails', () {
      final r = validateUserProfile({'voiceProfileId': 'a:b'});
      expect(r.isValid, isFalse);
      expect(r.error, err);
    });

    test('all four present and valid', () {
      expect(
        validateUserProfile({
          'name': 'Ada',
          'description': 'd',
          'prompt': 'p',
          'voiceProfileId': 'v-1_x.y',
        }).isValid,
        isTrue,
      );
    });

    test('unknown keys ignored by validation even if non-string', () {
      expect(
        validateUserProfile({'name': 'Ada', 'futureKey': 123, 'x': null}).isValid,
        isTrue,
      );
    });

    test('unknown key with injection-shaped voice value ignored', () {
      // Only persisted voiceProfileId key is checked.
      expect(validateUserProfile({'otherId': 'a:b|c'}).isValid, isTrue);
    });
  });

  group('validateUserProfile present-key type checks (no coercion)', () {
    for (final entry in {
      'name': 42,
      'description': true,
      'prompt': 3.14,
      'voiceProfileId': <String>['a'],
    }.entries) {
      test('${entry.key} non-string invalid, not coerced', () {
        final r = validateUserProfile({entry.key: entry.value});
        expect(r.isValid, isFalse);
        expect(r.error, err);
      });
    }

    test('null present value invalid for each persisted key', () {
      for (final k in userProfilePersistedKeys) {
        expect(validateUserProfile({k: null}).isValid, isFalse, reason: k);
      }
    });

    test('blank/whitespace strings valid for name/description/prompt', () {
      expect(
        validateUserProfile({'name': '   ', 'description': '', 'prompt': ' \n '}).isValid,
        isTrue,
      );
    });

    test('empty voiceProfileId valid (no-profile sentinel)', () {
      expect(validateUserProfile({'voiceProfileId': ''}).isValid, isTrue);
    });

    test('voiceProfileId with spaces/non-ascii/colon/slash invalid', () {
      for (final bad in ['a b', 'é', 'a:b', 'a/b', 'a|b', 'a\nb', '{}', 'a,b']) {
        expect(validateUserProfile({'voiceProfileId': bad}).isValid, isFalse, reason: bad);
      }
    });

    test('voiceProfileId allowed chars all pass', () {
      expect(validateUserProfile({'voiceProfileId': 'Az09._-'}).isValid, isTrue);
    });

    test('error constant exact and validation error equals it', () {
      expect(userProfileInvalidValuesError, err);
      expect(validateUserProfile({'name': 1}).error, userProfileInvalidValuesError);
      expect(UserProfileValidation.valid.error, isNull);
      expect(UserProfileValidation.invalid.error, err);
    });

    test('persisted keys exact order/spelling', () {
      expect(userProfilePersistedKeys,
          ['name', 'description', 'prompt', 'voiceProfileId']);
    });
  });

  group('normalizeUserProfile exact maps', () {
    test('empty map gets exactly the defaults', () {
      expect(normalizeUserProfile(<String, dynamic>{}), userProfileDefaults);
    });

    test('single present key fills only other three, preserves unknown', () {
      final out = normalizeUserProfile({'name': 'Ada', 'future': 7});
      expect(out, {
        'name': 'Ada',
        'future': 7,
        'description': userProfileDefaults['description'],
        'prompt': '',
        'voiceProfileId': '',
      });
    });

    test('present empty-string not overwritten by defaults', () {
      final out = normalizeUserProfile({'name': '', 'description': '', 'prompt': '', 'voiceProfileId': ''});
      expect(out, {'name': '', 'description': '', 'prompt': '', 'voiceProfileId': ''});
    });

    test('present null / non-string preserved unchanged (fails validation later)', () {
      final out = normalizeUserProfile({'name': null, 'prompt': 42});
      expect(out['name'], isNull);
      expect(out['prompt'], 42);
      expect(out['description'], userProfileDefaults['description']);
      expect(validateUserProfile(out).isValid, isFalse);
    });

    test('does not mutate input map', () {
      final input = <String, dynamic>{'name': 'Ada'};
      final out = normalizeUserProfile(input);
      expect(input, {'name': 'Ada'});
      expect(out.keys, containsAll(['description', 'prompt', 'voiceProfileId']));
    });

    test('defaults constant exact values', () {
      expect(userProfileDefaults['name'], 'Richy');
      expect(userProfileDefaults['prompt'], '');
      expect(userProfileDefaults['voiceProfileId'], '');
      expect((userProfileDefaults['description'] as String).isNotEmpty, isTrue);
      expect(userProfileDefaults.keys.toSet(), userProfilePersistedKeys.toSet());
    });
  });
}
