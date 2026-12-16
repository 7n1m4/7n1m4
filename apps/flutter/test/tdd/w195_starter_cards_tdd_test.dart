// SPDX-License-Identifier: MIT

// Coverage for starter_cards.dart branches the happy-path tests miss:
// _fallbackPersona (unknown starter id) and _substituteUser with an
// empty/whitespace user name falling back to 'there' (lines 86-103),
// plus the companionName empty-branch at line 126.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/onboarding/onboarding_rules.dart';
import 'package:anima_control/features/onboarding/starter_cards.dart';

const StarterCompanion unknownCompanion = StarterCompanion(
  id: 'mystery-x',
  name: 'Nova',
  title: 'Nova',
  tag: 'Star Guide',
  personality: 'Brisk and cosmic',
  personaCardId: 'mystery-x',
  vesselModelId: 'preset-vrm-9',
  kokoroVoice: 'k-voice',
  pocketTtsVoice: 'p-voice',
  mossNanoVoice: '',
);

Map<String, dynamic> build({
  required StarterCompanion starter,
  String companionName = '',
  String userName = 'Ada',
  String providerId = 'prov-1',
  String model = 'model-x',
}) => buildStarterCardDocument(
  starter: starter,
  companionName: companionName,
  userName: userName,
  providerId: providerId,
  model: model,
);

Map<String, dynamic> dataOf(Map<String, dynamic> doc) =>
    doc['data'] as Map<String, dynamic>;

void main() {
  group('fallback persona for unknown id', () {
    test('uses companion tag/personality and minimal greeting', () {
      final doc = build(starter: unknownCompanion);
      final data = dataOf(doc);

      expect(doc['spec'], 'chara_card_v3');
      expect(doc['spec_version'], '3.0');
      expect(data['description'], 'Star Guide');
      expect(data['personality'], 'Brisk and cosmic');
      expect(
        data['scenario'],
        'You accompany the user through their day inside AIRI.',
      );
      expect(
        data['system_prompt'],
        'You are Nova. Brisk and cosmic. Stay in character, keep replies concise and warm.',
      );
      expect(data['mes_example'], '');
      expect(
        data['first_mes'],
        'Hello, Ada! Everything is calibrated and ready to go.',
      );
      expect(data['alternate_greetings'], <String>[]);
      expect(data['tags'], <String>['starter', 'mystery-x']);
    });

    test('fallback greeting substitutes empty user name with there', () {
      final data = dataOf(build(starter: unknownCompanion, userName: ''));

      expect(
        data['first_mes'],
        'Hello, there! Everything is calibrated and ready to go.',
      );
    });

    test('fallback greeting substitutes whitespace user name with there', () {
      final data = dataOf(
        build(starter: unknownCompanion, userName: '   \t '),
      );

      expect(
        data['first_mes'],
        'Hello, there! Everything is calibrated and ready to go.',
      );
      // Scenario has no placeholder and must pass through untouched.
      expect(
        data['scenario'],
        'You accompany the user through their day inside AIRI.',
      );
    });

    test('fallback greeting uses trimmed non-empty user name', () {
      final data = dataOf(
        build(starter: unknownCompanion, userName: '  Ada  '),
      );

      expect(
        data['first_mes'],
        'Hello, Ada! Everything is calibrated and ready to go.',
      );
    });
  });

  group('known personas with empty user name', () {
    test('default greetings replace {user} with there', () {
      final data = dataOf(
        build(starter: starterCompanion('default')!, userName: ''),
      );

      expect(
        data['first_mes'],
        "Good morning, there! Nya~ I've been waiting for the screen to light up. Did you sleep well?",
      );
      expect(data['alternate_greetings'], <String>[
        'Welcome back! I was just trying to organize these data folders... but then I found a butterfly in the cache. 0_0',
        "there! You're finally here! My game controller was starting to feel lonely without you nearby.",
      ]);
    });

    test('default greetings keep non-empty name and mes_example literals', () {
      final data = dataOf(
        build(starter: starterCompanion('default')!, userName: 'Ada'),
      );

      expect(
        data['first_mes'],
        "Good morning, Ada! Nya~ I've been waiting for the screen to light up. Did you sleep well?",
      );
      // mes_example is not passed through _substituteUser: {{user}} stays.
      expect(
        (data['mes_example'] as String).startsWith('{{user}}: ReLU'),
        isTrue,
      );
      expect(data['mes_example'] as String, contains('{{char}}: 0_0'));
    });

    test('aria and lupin greetings substitute {user}', () {
      final aria = dataOf(
        build(starter: starterCompanion('aria')!, userName: 'Ben'),
      );
      expect(
        aria['alternate_greetings'],
        contains(
          'The multidimensional streams are unusually quiet today. I trust you\'ve brought something worthy of analysis, Ben?',
        ),
      );
      expect(
        (aria['alternate_greetings'] as List<dynamic>)[1],
        startsWith('Ben.'),
      );

      final lupin = dataOf(
        build(starter: starterCompanion('lupin')!, userName: ''),
      );
      expect(
        lupin['first_mes'],
        "[nods] I've been watching the perimeter. All is secure, there.",
      );

      final lupinNamed = dataOf(
        build(starter: starterCompanion('lupin')!, userName: 'Cy'),
      );
      expect(
        lupinNamed['first_mes'],
        "[nods] I've been watching the perimeter. All is secure, Cy.",
      );
    });
  });

  group('companion name branch (line 126)', () {
    test('empty companionName falls back to starter name', () {
      final data = dataOf(
        build(starter: unknownCompanion, companionName: ''),
      );

      expect(data['name'], 'Nova');
      expect(data['nickname'], 'Nova');
    });

    test('whitespace companionName falls back to starter name', () {
      final data = dataOf(
        build(starter: unknownCompanion, companionName: '   '),
      );

      expect(data['name'], 'Nova');
      expect(data['nickname'], 'Nova');
    });

    test('non-empty companionName is trimmed and used', () {
      final data = dataOf(
        build(starter: unknownCompanion, companionName: '  Nova Prime  '),
      );

      expect(data['name'], 'Nova Prime');
      expect(data['nickname'], 'Nova Prime');
    });

    test('display model and provider wiring survive fallback', () {
      final doc = build(
        starter: unknownCompanion,
        providerId: 'prov-9',
        model: 'model-9',
      );
      final airi =
          (dataOf(doc)['extensions'] as Map<String, dynamic>)['airi']
              as Map<String, dynamic>;
      final modules = airi['modules'] as Map<String, dynamic>;

      expect(modules['displayModelId'], 'preset-vrm-9');
      expect(
        (airi['active_state'] as Map<String, dynamic>)['displayModelId'],
        'preset-vrm-9',
      );
      expect(
        (modules['consciousness'] as Map<String, dynamic>)['provider'],
        'prov-9',
      );
      expect(
        (modules['consciousness'] as Map<String, dynamic>)['model'],
        'model-9',
      );
    });
  });
}
