// SPDX-License-Identifier: MIT

// Deterministic edge-case unit tests for `use_starter_card_commit.dart`.
// Scope is exactly that library's public API:
// `StarterCardCommitResult`, `StarterCardCommit.starter`,
// `StarterCardCommit.companionName`, `StarterCardCommit.buildDocument`, and
// `StarterCardCommit.commit`. Coverage targets: companionName fallback,
// starter fallbacks for unknown/default/missing persona ids, provider/model
// defaults and overrides (incl. native platform and provider list scanning),
// pacing profile mapping in acting.pacing, commit payload/result mapping,
// idempotency, RPC/handler/protocol failure handling, and missing draft
// fields. No store writes, no daemon behavior beyond the double.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/draft_store.dart';
import 'package:anima_control/features/onboarding/onboarding_rules.dart';
import 'package:anima_control/features/onboarding/use_starter_card_commit.dart';

import '../support/fakes.dart';

StarterCardCommit _commit(
  FakeChatClient client,
  Map<String, dynamic> values, {
  bool nativePlatform = false,
  List<String> availableProviders = const <String>[],
}) =>
    StarterCardCommit(
      client,
      draft: OnboardingDraft(values),
      nativePlatform: nativePlatform,
      availableProviders: availableProviders,
    );

Map<String, dynamic> airiOf(Map<String, dynamic> doc) =>
    ((doc['data'] as Map<String, dynamic>)['extensions'] as Map<String, dynamic>)
        ['airi'] as Map<String, dynamic>;

void main() {
  group('companionName fallback to starter.name', () {
    test('null companionName falls back to starter name for aria', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {'personaCardId': 'aria'});
      expect(commit.companionName, 'Dr. Aria');
      expect(commit.buildDocument()['data']['name'], 'Dr. Aria');
    });

    test('empty companionName falls back to starter name for lupin', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {
        'personaCardId': 'lupin',
        'companionName': '',
      });
      expect(commit.companionName, 'Lupin');
      expect(commit.buildDocument()['data']['name'], 'Lupin');
    });

    test('whitespace-only companionName falls back to starter name', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {
        'personaCardId': 'aria',
        'companionName': '   \t ',
      });
      expect(commit.companionName, 'Dr. Aria');
    });

    test('non-string companionName falls back to starter name', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = StarterCardCommit(
        client,
        draft: OnboardingDraft({
          'personaCardId': 'aria',
          'companionName': 123,
        }),
      );
      expect(commit.draft.companionName, isNull);
      expect(commit.companionName, 'Dr. Aria');
    });

    test('explicit companionName wins and is trimmed', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {
        'personaCardId': 'aria',
        'companionName': '  Aria-chan  ',
      });
      expect(commit.companionName, 'Aria-chan');
      expect(commit.buildDocument()['data']['nickname'], 'Aria-chan');
    });
  });

  group('starter selection edge cases', () {
    test('unknown personaCardId falls back to catalog head starter', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {
        'personaCardId': 'no-such-starter',
        'companionName': '  ',
      });
      expect(commit.starter, starterCompanions.first);
      expect(commit.companionName, 'ReLU');
      expect(commit.buildDocument()['data']['tags'],
          <String>['starter', 'default']);
    });

    test('missing personaCardId defaults to catalog head', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, <String, dynamic>{});
      expect(commit.starter, starterCompanions.first);
      expect(commit.companionName, 'ReLU');
    });

    test('empty personaCardId defaults to relu then head starter', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {'personaCardId': ''});
      expect(commit.draft.personaCardId, 'relu');
      expect(commit.starter, starterCompanions.first);
      expect(commit.companionName, 'ReLU');
    });

    test('non-string personaCardId defaults draft to relu then head', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = StarterCardCommit(
        client,
        draft: OnboardingDraft({'personaCardId': 42}),
      );
      expect(commit.draft.personaCardId, 'relu');
      expect(commit.starter, starterCompanions.first);
      expect(commit.companionName, 'ReLU');
    });

    test('aria starter carries aria vessel and tags in document', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client, {'personaCardId': 'aria'}).buildDocument();
      final data = doc['data'] as Map<String, dynamic>;
      expect(data['tags'], <String>['starter', 'aria']);
      final airi = airiOf(doc);
      expect(
        (airi['modules'] as Map<String, dynamic>)['displayModelId'],
        'preset-vrm-1',
      );
      expect(
        (airi['active_state'] as Map<String, dynamic>)['displayModelId'],
        'preset-vrm-1',
      );
      expect(doc['spec'], 'chara_card_v3');
      expect(doc['spec_version'], '3.0');
    });
  });

  group('provider/model defaults and overrides', () {
    test('missing provider/model default to openai/default', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client, {'personaCardId': 'aria'}).buildDocument();
      final airi = airiOf(doc);
      final generation =
          airi['generation'] as Map<String, dynamic>;
      expect(generation['provider'], 'openai');
      expect(generation['model'], 'default');
      expect(generation['enabled'], isTrue);
      final consciousness =
          (airi['modules'] as Map<String, dynamic>)['consciousness']
              as Map<String, dynamic>;
      expect(consciousness['provider'], 'openai');
      expect(consciousness['model'], 'default');
    });

    test('explicit provider/model propagate to generation and consciousness',
        () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client, {
        'personaCardId': 'lupin',
        'llmProvider': 'anthropic',
        'llmModel': 'claude-sonnet-4',
      }).buildDocument();
      final airi = airiOf(doc);
      final generation =
          airi['generation'] as Map<String, dynamic>;
      expect(generation['provider'], 'anthropic');
      expect(generation['model'], 'claude-sonnet-4');
      final consciousness =
          (airi['modules'] as Map<String, dynamic>)['consciousness']
              as Map<String, dynamic>;
      expect(consciousness['provider'], 'anthropic');
      expect(consciousness['model'], 'claude-sonnet-4');
    });

    test('empty-string provider/model are kept verbatim (null-coalescing only)',
        () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client, {
        'personaCardId': 'default',
        'llmProvider': '',
        'llmModel': '',
      }).buildDocument();
      final generation =
          (airiOf(doc)['generation'] as Map<String, dynamic>);
      expect(generation['provider'], '');
      expect(generation['model'], '');
    });

    test('non-string provider/model default via draft getters', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client, {
        'personaCardId': 'default',
        'llmProvider': 7,
        'llmModel': true,
      }).buildDocument();
      final generation =
          (airiOf(doc)['generation'] as Map<String, dynamic>);
      expect(generation['provider'], 'openai');
      expect(generation['model'], 'default');
    });

    test('nativePlatform selects apple-core-ai when no draft provider', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client,
              {'personaCardId': 'default'},
              nativePlatform: true).buildDocument();
      final generation =
          (airiOf(doc)['generation'] as Map<String, dynamic>);
      expect(generation['provider'], 'apple-core-ai');
    });

    test('availableProviders scans web-llm/webllm ahead of providers[0]', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client,
              {'personaCardId': 'default'},
              availableProviders: <String>['foo', 'web-llm']).buildDocument();
      expect(
        (airiOf(doc)['generation'] as Map<String, dynamic>)['provider'],
        'web-llm',
      );
    });

    test('availableProviders scans kilo ahead of providers[0]', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client,
              {'personaCardId': 'default'},
              availableProviders: <String>['foo', 'kilo']).buildDocument();
      expect(
        (airiOf(doc)['generation'] as Map<String, dynamic>)['provider'],
        'kilo',
      );
    });

    test('availableProviders falls back to providers[0], then openai', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client,
              {'personaCardId': 'default'},
              availableProviders: <String>['bar', 'baz']).buildDocument();
      expect(
        (airiOf(doc)['generation'] as Map<String, dynamic>)['provider'],
        'bar',
      );
    });

    test('empty availableProviders list falls back to openai', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client,
              {'personaCardId': 'default'},
              availableProviders: const <String>[]).buildDocument();
      expect(
        (airiOf(doc)['generation'] as Map<String, dynamic>)['provider'],
        'openai',
      );
    });
  });

  group('acting.pacing wiring from draft', () {
    test('thinking disabled and balanced preset emits disabled pacing', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = StarterCardCommit(
        client,
        draft: OnboardingDraft(<String, dynamic>{
          'personaCardId': 'aria',
          'pacingPreset': 'balanced',
        })..setModule('thinking', false),
      );
      final doc = commit.buildDocument();
      final acting =
          airiOf(doc)['acting'] as Map<String, dynamic>;
      final pacing = acting['pacing'] as Map<String, dynamic>;
      expect(pacing['enabled'], isFalse);
      expect(pacing['pacingProfile'], 'balanced');
    });

    test('thinking enabled and snappy preset emits enabled pacing', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      // Force thinking on via module toggle to pin enabled=true.
      final commit = StarterCardCommit(
        client,
        draft: OnboardingDraft(<String, dynamic>{
          'personaCardId': 'aria',
          'pacingPreset': 'snappy',
        })..setModule('thinking', true),
      );
      final acting =
          airiOf(commit.buildDocument())['acting'] as Map<String, dynamic>;
      final pacing = acting['pacing'] as Map<String, dynamic>;
      expect(pacing['enabled'], isTrue);
      expect(pacing['pacingProfile'], 'snappy');
    });

    test('deep preset maps to deep_cot', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = StarterCardCommit(
        client,
        draft: OnboardingDraft(<String, dynamic>{
          'personaCardId': 'aria',
          'pacingPreset': 'deep',
        })..setModule('thinking', true),
      );
      final pacing =
          airiOf(commit.buildDocument())['acting']['pacing']
              as Map<String, dynamic>;
      expect(pacing['pacingProfile'], 'deep_cot');
    });

    test('unknown pacing preset defaults to balanced', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client, {
        'personaCardId': 'aria',
        'pacingPreset': 'not-a-preset',
      }).buildDocument();
      final pacing =
          airiOf(doc)['acting']['pacing'] as Map<String, dynamic>;
      expect(pacing['pacingProfile'], 'balanced');
    });
  });

  group('commit payload and result mapping', () {
    test('commit sends fallback name and returns daemon id/name', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final calls = <(String, Map<String, dynamic>?)>[];
      client.onCall = (action, payload) {
        calls.add((action, payload));
        expect(action, 'onboarding.commit_starter');
        expect(payload, isNotNull);
        expect(payload!['name'], 'Dr. Aria');
        final document = payload['document'] as Map<String, dynamic>;
        final data = document['data'] as Map<String, dynamic>;
        expect(data['name'], 'Dr. Aria');
        expect(data['nickname'], 'Dr. Aria');
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'id': 'card-aria-1', 'name': 'Dr. Aria'},
        );
      };

      final result = await _commit(client, {
        'personaCardId': 'aria',
      }).commit();

      expect(result.cardId, 'card-aria-1');
      expect(result.name, 'Dr. Aria');
      expect(calls, hasLength(1));
      expect(calls.single.$1, 'onboarding.commit_starter');
    });

    test('commit with whitespace name sends starter name, not blanks', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) {
        expect(payload!['name'], 'Lupin');
        final document = payload['document'] as Map<String, dynamic>;
        final data = document['data'] as Map<String, dynamic>;
        expect(data['name'], 'Lupin');
        expect(data['nickname'], 'Lupin');
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'id': 'card-lupin-9', 'name': 'Lupin'},
        );
      };

      final result = await _commit(client, {
        'personaCardId': 'lupin',
        'companionName': '   ',
      }).commit();

      expect(result.cardId, 'card-lupin-9');
      expect(result.name, 'Lupin');
    });

    test('commit maps daemon-returned name even when it differs from request',
        () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) {
        expect(payload!['name'], 'Aria-chan');
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'id': 'card-server-2',
            'name': 'Aria-chan (daemon)',
          },
        );
      };

      final result = await _commit(client, {
        'personaCardId': 'aria',
        'companionName': 'Aria-chan',
      }).commit();

      expect(result.cardId, 'card-server-2');
      expect(result.name, 'Aria-chan (daemon)');
    });

    test('commit falls back to request name when daemon omits name', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) {
        expect(payload!['name'], 'ReLU');
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'id': 'card-noname'},
        );
      };

      final result = await _commit(client, {
        'personaCardId': 'default',
      }).commit();

      expect(result.cardId, 'card-noname');
      expect(result.name, 'ReLU');
    });

    test('commit document carries explicit provider/model in payload',
        () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) {
        final document = payload!['document'] as Map<String, dynamic>;
        final data = document['data'] as Map<String, dynamic>;
        final airi = (data['extensions'] as Map<String, dynamic>)['airi']
            as Map<String, dynamic>;
        final gen = airi['generation'] as Map<String, dynamic>;
        expect(gen['provider'], 'openai');
        expect(gen['model'], 'gpt-4o-mini');
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'id': 'card-prov', 'name': 'X'},
        );
      };

      final result = await _commit(client, {
        'personaCardId': 'default',
        'companionName': 'X',
        'llmProvider': 'openai',
        'llmModel': 'gpt-4o-mini',
      }).commit();

      expect(result.cardId, 'card-prov');
      expect(result.name, 'X');
    });
  });

  group('commit idempotency and failure handling', () {
    test('repeated commits send identical payloads (no draft mutation)',
        () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final payloads = <Map<String, dynamic>?>[];
      client.onCall = (action, payload) {
        payloads.add(payload);
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'id': 'card-repeat', 'name': 'Dr. Aria'},
        );
      };

      final commit = _commit(client, {'personaCardId': 'aria'});
      final first = await commit.commit();
      final second = await commit.commit();

      expect(first.cardId, 'card-repeat');
      expect(second.cardId, 'card-repeat');
      expect(first.name, second.name);
      expect(payloads, hasLength(2));
      expect(payloads[0]!['name'], payloads[1]!['name']);
      expect(payloads[0]!['document'], payloads[1]!['document']);
      // Draft unchanged by commit.
      expect(commit.draft.companionName, isNull);
      expect(commit.draft.personaCardId, 'aria');
    });

    test('rpc failure propagates DaemonClientException and sends one call',
        () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      var calls = 0;
      client.onCall = (action, payload) {
        calls++;
        return RpcReply(
          action: action,
          ok: false,
          error: const RpcError(code: 'rpc_error', message: 'commit failed'),
        );
      };

      final commit = _commit(client, {'personaCardId': 'aria'});
      await expectLater(
        commit.commit(),
        throwsA(
          isA<DaemonClientException>()
              .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
              .having((e) => e.message, 'message', 'commit failed')
              .having((e) => e.code, 'code', 'rpc_error'),
        ),
      );
      expect(calls, 1);
    });

    test('handler-thrown DaemonClientException propagates unchanged', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      const boom = DaemonClientException(
        kind: DaemonFailureKind.timeout,
        message: 'timed out',
        code: 'rpc_timeout',
      );
      var calls = 0;
      client.onCall = (action, payload) {
        calls++;
        throw boom;
      };

      final commit = _commit(client, {
        'personaCardId': 'lupin',
        'companionName': '  ',
      });
      await expectLater(
        commit.commit(),
        throwsA(same(boom)),
      );
      expect(calls, 1);
    });

    test('failure without error object uses action-failed message', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) => RpcReply(action: action, ok: false);

      final commit = _commit(client, {'personaCardId': 'default'});
      await expectLater(
        commit.commit(),
        throwsA(
          isA<DaemonClientException>()
              .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
              .having(
                (e) => e.message,
                'message',
                'onboarding.commit_starter failed.',
              )
              .having((e) => e.code, 'code', isNull),
        ),
      );
    });

    test('missing id in ok reply is a protocol error', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) => RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'name': 'ReLU'},
      );

      final commit = _commit(client, {'personaCardId': 'default'});
      await expectLater(
        commit.commit(),
        throwsA(
          isA<DaemonClientException>().having(
            (e) => e.kind,
            'kind',
            DaemonFailureKind.protocol,
          ),
        ),
      );
    });
  });
}
