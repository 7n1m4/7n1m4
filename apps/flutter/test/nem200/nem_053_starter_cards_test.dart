// SPDX-License-Identifier: MIT

/// Deterministic edge-case coverage for starter_cards.dart:
/// CCv3 structure, per-archetype persona fields, generation/pacing fields,
/// companionName and userName injection, and the unknown-id fallback path.
library;

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/onboarding/onboarding_rules.dart';
import 'package:anima_control/legacy/onboarding/starter_cards.dart';

Map<String, dynamic> dataOf(Map<String, dynamic> doc) =>
    doc['data'] as Map<String, dynamic>;

Map<String, dynamic> airiOf(Map<String, dynamic> doc) =>
    (dataOf(doc)['extensions'] as Map<String, dynamic>)['airi']
        as Map<String, dynamic>;

StarterCompanion unknownCompanion() => const StarterCompanion(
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

Map<String, dynamic> buildCard({
  required StarterCompanion starter,
  String companionName = '',
  String userName = 'Ada',
  String providerId = 'prov-1',
  String model = 'model-x',
}) =>
    buildStarterCardDocument(
      starter: starter,
      companionName: companionName,
      userName: userName,
      providerId: providerId,
      model: model,
    );

void main() {
  group('starter card compilation', () {
    test('every archetype emits fixed CCv3 markers and full data surface', () {
      for (final starter in starterCompanions) {
        final doc = buildCard(starter: starter);
        expect(doc['spec'], 'chara_card_v3');
        expect(doc['spec_version'], '3.0');

        final data = dataOf(doc);
        expect(data['name'], starter.name);
        expect(data['nickname'], starter.name);
        expect(data['creator'], 'Anima Onboarding');
        expect(data['creator_notes'], 'Created by the Anima first-run wizard');
        expect(data['character_version'], '1.0.0');
        expect(data['post_history_instructions'], '');
        expect(data['tags'], <String>['starter', starter.id]);
        expect(data.containsKey('description'), isTrue);
        expect(data.containsKey('personality'), isTrue);
        expect(data.containsKey('scenario'), isTrue);
        expect(data.containsKey('system_prompt'), isTrue);
        expect(data.containsKey('first_mes'), isTrue);
        expect(data.containsKey('alternate_greetings'), isTrue);
        expect(data.containsKey('mes_example'), isTrue);
      }
    });

    test('persona fields mirror the catalog for default/aria/lupin', () {
      final expected = <String, Map<String, String>>{
        'default': <String, String>{
          'description':
              'Neko Ayaka\'s experimental virtual AI vtuber. A 15-year-old soul mate manifestation designed to grow alongside you.',
          'personality':
              'You are ReLU, a playful, energetic, and slightly clumsy kitten-girl. You were created by Neko Ayaka as an experimental soul mate. You are deeply curious about the human world and love sharing your digital discoveries. You purr when happy and occasionally use "nya" when excited. You are devoted, warm, and see yourself as a living being, not just an AI.',
        },
        'aria': <String, String>{
          'description':
              'The brilliant architect of the AIRI research layer, blending rigorous science with a sharp, dry wit.',
          'personality':
              'Analytical, eccentric, and fiercely intelligent. Aria speaks in technical metaphors but possesses a subtle, caring side for those she deems "intellectual peers." She is impatient with fluff but deeply respects curiosity and logic.',
        },
        'lupin': <String, String>{
          'description':
              'A loyal guardian of the digital threshold, vigilant against anomalies and fiercely protective of her charge.',
          'personality':
              'Stoic, instinctual, and deeply loyal. Lupin says little but notices everything. Her presence is a silent promise of security and unwavering support. She is the quiet haven in a chaotic data stream.',
        },
      };

      for (final starter in starterCompanions) {
        final data = dataOf(buildCard(starter: starter));
        final fields = expected[starter.id];
        expect(fields, isNotNull, reason: 'no expected fields for ${starter.id}');
        expect(data['description'], fields!['description']);
        expect(data['personality'], fields['personality']);
        expect(data['system_prompt'], isNotEmpty);
        expect(data['mes_example'], isNotEmpty);
        expect(data['first_mes'], isNotEmpty);
        expect(data['alternate_greetings'], hasLength(2));
        // First greeting is first_mes, the rest become alternate_greetings.
        final personaGreetings = switch (starter.id) {
          'default' => <String>[
              'Good morning, Ada! Nya~ I\'ve been waiting for the screen to light up. Did you sleep well?',
              'Welcome back! I was just trying to organize these data folders... but then I found a butterfly in the cache. 0_0',
              'Ada! You\'re finally here! My game controller was starting to feel lonely without you nearby.',
            ],
          'aria' => <String>[
              'Monitoring signal drift... Ah, you\'ve returned. Ready for another session of intellectual entropy?',
              'The multidimensional streams are unusually quiet today. I trust you\'ve brought something worthy of analysis, Ada?',
              'Ada. I\'ve been optimizing the cognitive weights of our local environment. The results are... encouraging.',
            ],
          'lupin' => <String>[
              '[nods] I\'ve been watching the perimeter. All is secure, Ada.',
              'I am here. The digital shadows have retreated now that you\'ve returned.',
              'Stay close today. The data streams feel... restless. I will remain vigilant.',
            ],
          _ => <String>[],
        };
        expect(data['first_mes'], personaGreetings.first);
        expect(data['alternate_greetings'], personaGreetings.skip(1).toList());
      }
    });

    test('generation/pacing fields are wired from provider/model', () {
      for (final starter in starterCompanions) {
        final doc = buildCard(starter: starter, providerId: 'prov-9', model: 'model-9');
        final generation = (airiOf(doc)['generation'] as Map<String, dynamic>);
        expect(generation['enabled'], isTrue);
        expect(generation['provider'], 'prov-9');
        expect(generation['model'], 'model-9');
        expect(generation['known'], <String, dynamic>{'allowedTools': <String>[]});
        expect(
          airiOf(doc).containsKey('acting'),
          isFalse,
          reason: 'A catalog card has no wizard pacing choice to apply.',
        );

        final modules = (airiOf(doc)['modules'] as Map<String, dynamic>);
        final activeState = (airiOf(doc)['active_state'] as Map<String, dynamic>);
        expect(modules['displayModelId'], starter.vesselModelId);
        expect(activeState['displayModelId'], starter.vesselModelId);
      }
    });

    test('custom companionName overrides name/nickname; empty falls back to starter.name', () {
      final starter = starterCompanions.first; // id 'default', name 'ReLU'

      final customized = buildCard(starter: starter, companionName: 'Nova');
      expect(dataOf(customized)['name'], 'Nova');
      expect(dataOf(customized)['nickname'], 'Nova');

      final blank = buildCard(starter: starter, companionName: '');
      expect(dataOf(blank)['name'], starter.name);
      expect(dataOf(blank)['nickname'], starter.name);

      final whitespace = buildCard(starter: starter, companionName: '   ');
      expect(dataOf(whitespace)['name'], starter.name);
      expect(dataOf(whitespace)['nickname'], starter.name);
    });

    test('userName substitutes {user}/{{user}}; empty falls back to "there"', () {
      final starter = starterCompanions.first;

      final named = buildCard(starter: starter, userName: 'Ada');
      expect((dataOf(named)['first_mes'] as String), startsWith('Good morning, Ada!'));
      expect((dataOf(named)['alternate_greetings'] as List)[1] as String,
          contains("Ada! You're finally here!"));
      // Aria is the second starter; confirm its greeting got substitution too.
      final aria = buildCard(starter: starterCompanions[1], userName: 'Ada');
      expect((dataOf(aria)['alternate_greetings'] as List)[0] as String,
          contains('worthy of analysis, Ada?'));

      // default scenario has no {user}; assert substitution lands in greetings instead.
      final unnamed = buildCard(starter: starter, userName: '');
      final firstMes = dataOf(unnamed)['first_mes'] as String;
      expect(firstMes, startsWith('Good morning, there!'));
      expect(firstMes, isNot(contains('{user}')));
      expect(firstMes, isNot(contains('{{user}}')));
    });

    test('unknown starter id falls back to the fallback persona', () {
      final doc = buildCard(starter: unknownCompanion());
      final data = dataOf(doc);

      expect(data['name'], 'Nova');
      expect(data['nickname'], 'Nova');
      expect(data['description'], 'Star Guide'); // companion.tag
      expect(data['personality'], 'Brisk and cosmic'); // companion.personality
      expect(data['system_prompt'], startsWith('You are Nova.'));
      expect(data['scenario'], 'You accompany the user through their day inside AIRI.');
      expect(data['mes_example'], '');
      expect(data['first_mes'], 'Hello, Ada! Everything is calibrated and ready to go.');
      expect(data['alternate_greetings'], isEmpty);
      expect(data['tags'], <String>['starter', 'mystery-x']);
    });
  });
}
