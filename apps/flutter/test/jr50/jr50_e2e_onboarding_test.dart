// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/onboarding/draft_store.dart';
import 'package:anima_control/features/onboarding/use_starter_card_commit.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import '../support/mock_daemon_server.dart';

void main() {
  group('StarterCardCommit E2E', () {
    Future<({DaemonClient client, MockDaemonServer server})> connected() =>
        createConnectedMockClient();

    OnboardingDraft buildDraft({
      String? companionName,
      String? userName,
      String pacingPreset = 'balanced',
      bool thinkingEnabled = false,
    }) {
      final draft = OnboardingDraft()
        ..['userName'] = userName ?? 'Richy'
        ..['pacingPreset'] = pacingPreset;
      if (companionName != null) draft['companionName'] = companionName;
      if (thinkingEnabled) draft.setModule('thinking', true);
      return draft;
    }

    test('commit sends onboarding.commit_starter with acting.pacing in the card document', () async {
      final c = await connected();
      final draft = buildDraft(
        companionName: 'ReLU',
        userName: 'Richy',
        pacingPreset: 'snappy',
        thinkingEnabled: true,
      );

      final commit = StarterCardCommit(
        c.client,
        draft: draft,
        nativePlatform: false,
        availableProviders: const <String>['openai'],
      );

      final result = await commit.commit();

      expect(result.cardId, isA<String>());
      expect(result.cardId, isNotEmpty);
      expect(result.name, equals('ReLU'));

      final call = c.server.recordedCalls.last;
      expect(call.action, equals('onboarding.commit_starter'));
      expect(call.payload['name'], equals('ReLU'));

      final document = call.payload['document'] as Map<String, dynamic>;
      final data = document['data'] as Map<String, dynamic>;
      final airi = data['extensions'] as Map<String, dynamic>;
      final airiExt = airi['airi'] as Map<String, dynamic>;
      final acting = airiExt['acting'] as Map<String, dynamic>;
      final pacing = acting['pacing'] as Map<String, dynamic>;
      expect(pacing['enabled'], isTrue);
      expect(pacing['pacingProfile'], equals('snappy'));
    });

    test('null llmProvider resolves fallback initial provider cleanly', () async {
      final c = await connected();
      final draft = buildDraft(
        companionName: 'Dr. Aria',
        userName: 'Richy',
        pacingPreset: 'balanced',
      );

      final commit = StarterCardCommit(
        c.client,
        draft: draft,
        nativePlatform: false,
        availableProviders: const <String>['openai'],
      );

      final result = await commit.commit();

      expect(result.cardId, isA<String>());
      expect(result.cardId, isNotEmpty);
      expect(result.name, equals('Dr. Aria'));

      final call = c.server.recordedCalls.last;
      expect(call.action, equals('onboarding.commit_starter'));

      final document = call.payload['document'] as Map<String, dynamic>;
      final data = document['data'] as Map<String, dynamic>;
      final airi = data['extensions'] as Map<String, dynamic>;
      final airiExt = airi['airi'] as Map<String, dynamic>;

      // Fallback initial provider for availableProviders=['openai'] is 'openai'.
      expect(
        (airiExt['modules'] as Map<String, dynamic>)['consciousness']
            as Map<String, dynamic>,
        equals(<String, dynamic>{
          'provider': 'openai',
          'model': 'default',
        }),
      );
      expect(
        (airiExt['generation'] as Map<String, dynamic>)['provider'],
        equals('openai'),
      );
      expect(
        (airiExt['generation'] as Map<String, dynamic>)['model'],
        equals('default'),
      );
    });

    test('custom character name and persona fields propagate into the committed card payload', () async {
      final c = await connected();
      final draft = buildDraft(
        companionName: 'Custom Companion',
        userName: 'Ada',
        pacingPreset: 'balanced',
      );

      final commit = StarterCardCommit(
        c.client,
        draft: draft,
        nativePlatform: false,
        availableProviders: const <String>['openai'],
      );

      await commit.commit();

      final call = c.server.recordedCalls.last;
      expect(call.action, equals('onboarding.commit_starter'));
      expect(call.payload['name'], equals('Custom Companion'));

      final document = call.payload['document'] as Map<String, dynamic>;
      final data = document['data'] as Map<String, dynamic>;
      expect(document['spec'], equals('chara_card_v3'));
      expect(document['spec_version'], equals('3.0'));
      expect(data['name'], equals('Custom Companion'));
      expect(data['nickname'], equals('Custom Companion'));
      expect(data['creator'], equals('Anima Onboarding'));

      final firstMes = data['first_mes'] as String;
      expect(firstMes, contains('Ada'));
    });

    test('pacing presets map to expected acting.pacing payload fields', () async {
      final cases = <String, String>{
        'snappy': 'snappy',
        'deep': 'deep_cot',
        'balanced': 'balanced',
        'weird-preset': 'balanced',
      };

      for (final preset in cases.keys) {
        final c = await connected();
        final draft = buildDraft(
          companionName: 'Lupin',
          userName: 'Richy',
          pacingPreset: preset,
        );

        final commit = StarterCardCommit(
          c.client,
          draft: draft,
          nativePlatform: false,
          availableProviders: const <String>['openai'],
        );

        await commit.commit();

        final call = c.server.recordedCalls.last;
        expect(call.action, equals('onboarding.commit_starter'));

        final document = call.payload['document'] as Map<String, dynamic>;
        final data = document['data'] as Map<String, dynamic>;
        final airi = data['extensions'] as Map<String, dynamic>;
        final airiExt = airi['airi'] as Map<String, dynamic>;
        final pacing =
            (airiExt['acting'] as Map<String, dynamic>)['pacing']
                as Map<String, dynamic>;

        expect(pacing['pacingProfile'], equals(cases[preset]),
            reason: 'preset $preset');
      }
    });

    test('daemon RPC error propagates cleanly without silently succeeding', () async {
      final c = await connected();
      c.server.failNext(
        'onboarding.commit_starter',
        'rpc_handler_error',
        'commit failed',
      );

      final draft = buildDraft(companionName: 'ReLU', userName: 'Richy');

      final commit = StarterCardCommit(
        c.client,
        draft: draft,
        nativePlatform: false,
        availableProviders: const <String>['openai'],
      );

      expect(
        () async => await commit.commit(),
        throwsA(isA<Exception>()),
      );
    });
  });
}
