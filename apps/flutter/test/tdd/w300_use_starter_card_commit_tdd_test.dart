// SPDX-License-Identifier: MIT

// TDD coverage for StarterCardCommit (use_starter_card_commit.dart).
// Primary target: line 45 `return starter.name;` — the companionName
// fallback when the draft custom name is null/empty/whitespace-only.
// Also pins: provider/model defaults, starter fallback for unknown or
// default persona ids, document payload shape, commit result mapping,
// and error propagation with no fallback write.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/draft_store.dart';
import 'package:anima_control/features/onboarding/onboarding_rules.dart';
import 'package:anima_control/features/onboarding/use_starter_card_commit.dart';

import '../support/fakes.dart';

StarterCardCommit _commit(
  FakeChatClient client,
  Map<String, dynamic> values,
) =>
    StarterCardCommit(client, draft: OnboardingDraft(values));

void main() {
  group('companionName fallback to starter.name (line 45)', () {
    test('null companionName falls back to starter name for aria', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      // personaCardId 'aria' -> starter Companion id 'aria', name 'Dr. Aria'
      final commit = _commit(client, {'personaCardId': 'aria'});
      expect(commit.starter.id, 'aria');
      expect(commit.companionName, 'Dr. Aria');
      // document must carry the same fallback name
      final doc = commit.buildDocument();
      final data = doc['data'] as Map<String, dynamic>;
      expect(data['name'], 'Dr. Aria');
      expect(data['nickname'], 'Dr. Aria');
    });

    test('empty companionName falls back to starter name for lupin', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {
        'personaCardId': 'lupin',
        'companionName': '',
      });
      expect(commit.starter.id, 'lupin');
      expect(commit.companionName, 'Lupin');
      final data = commit.buildDocument()['data'] as Map<String, dynamic>;
      expect(data['name'], 'Lupin');
    });

    test('whitespace-only companionName falls back to starter name', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {
        'personaCardId': 'aria',
        'companionName': '   \t ',
      });
      expect(commit.companionName, 'Dr. Aria');
      final data = commit.buildDocument()['data'] as Map<String, dynamic>;
      expect(data['name'], 'Dr. Aria');
      expect(data['nickname'], 'Dr. Aria');
    });

    test('whitespace-only with unknown persona falls back to head starter', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      // Unknown id -> starterCompanions.first (id 'default', name 'ReLU')
      final commit = _commit(client, {
        'personaCardId': 'no-such-starter',
        'companionName': '  ',
      });
      expect(commit.starter, starterCompanions.first);
      expect(commit.companionName, starterCompanions.first.name);
      expect(commit.companionName, 'ReLU');
    });

    test('explicit companionName wins and is trimmed', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {
        'personaCardId': 'aria',
        'companionName': '  Aria-chan  ',
      });
      expect(commit.companionName, 'Aria-chan');
      final data = commit.buildDocument()['data'] as Map<String, dynamic>;
      expect(data['name'], 'Aria-chan');
    });

    test('null companionName with default persona uses catalog head name', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {'personaCardId': 'default'});
      expect(commit.starter.id, 'default');
      expect(commit.companionName, 'ReLU');
    });
  });

  group('starter selection edge cases', () {
    test('non-string personaCardId defaults draft to relu then head', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      // Non-string value -> draft.personaCardId getter defaults to 'relu',
      // which is not a catalog id, so StarterCardCommit falls back to first.
      final commit = StarterCardCommit(
        client,
        draft: OnboardingDraft({'personaCardId': 42}),
      );
      expect(commit.draft.personaCardId, 'relu');
      expect(commit.starter, starterCompanions.first);
      expect(commit.companionName, 'ReLU');
    });

    test('empty personaCardId defaults to relu then head starter', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {'personaCardId': ''});
      expect(commit.draft.personaCardId, 'relu');
      expect(commit.starter, starterCompanions.first);
    });

    test('missing personaCardId defaults to head starter', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, <String, dynamic>{});
      expect(commit.starter, starterCompanions.first);
      expect(commit.companionName, 'ReLU');
    });

    test('aria starter carries aria vessel and tags in document', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {'personaCardId': 'aria'});
      final doc = commit.buildDocument();
      final data = doc['data'] as Map<String, dynamic>;
      expect(data['tags'], ['starter', 'aria']);
      final airi = (data['extensions'] as Map<String, dynamic>)['airi']
          as Map<String, dynamic>;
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

    test('lupin starter carries lupin vessel in document', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {'personaCardId': 'lupin'});
      final data = commit.buildDocument()['data'] as Map<String, dynamic>;
      expect(data['tags'], ['starter', 'lupin']);
      final airi = (data['extensions'] as Map<String, dynamic>)['airi']
          as Map<String, dynamic>;
      expect(
        (airi['modules'] as Map<String, dynamic>)['displayModelId'],
        'preset-vrm-2',
      );
    });
  });

  group('buildDocument provider/model defaults and overrides', () {
    Map<String, dynamic> generationFor(Map<String, dynamic> values) {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final doc = _commit(client, values).buildDocument();
      final data = doc['data'] as Map<String, dynamic>;
      final airi = (data['extensions'] as Map<String, dynamic>)['airi']
          as Map<String, dynamic>;
      return airi['generation'] as Map<String, dynamic>;
    }

    test('missing provider/model default to openai/default', () {
      final gen = generationFor({'personaCardId': 'aria'});
      expect(gen['provider'], 'openai');
      expect(gen['model'], 'default');
      expect(gen['enabled'], true);
    });

    test('explicit provider/model propagate to generation and consciousness', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final commit = _commit(client, {
        'personaCardId': 'lupin',
        'llmProvider': 'anthropic',
        'llmModel': 'claude-sonnet-4',
      });
      final data = commit.buildDocument()['data'] as Map<String, dynamic>;
      final airi = (data['extensions'] as Map<String, dynamic>)['airi']
          as Map<String, dynamic>;
      final gen = airi['generation'] as Map<String, dynamic>;
      expect(gen['provider'], 'anthropic');
      expect(gen['model'], 'claude-sonnet-4');
      final consciousness =
          (airi['modules'] as Map<String, dynamic>)['consciousness']
              as Map<String, dynamic>;
      expect(consciousness['provider'], 'anthropic');
      expect(consciousness['model'], 'claude-sonnet-4');
    });

    test('empty-string provider/model are kept verbatim (null-coalescing only)', () {
      // Prod uses ?? so '' does not fall back. Pin that consumer-visible shape.
      final gen = generationFor({
        'personaCardId': 'default',
        'llmProvider': '',
        'llmModel': '',
      });
      expect(gen['provider'], '');
      expect(gen['model'], '');
    });

    test('non-string provider/model default via draft getters', () {
      final gen = generationFor({
        'personaCardId': 'default',
        'llmProvider': 7,
        'llmModel': true,
      });
      expect(gen['provider'], 'openai');
      expect(gen['model'], 'default');
    });
  });

  group('commit payload and result', () {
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

    test('commit maps daemon-returned name even when it differs from request', () async {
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

    test('commit document carries explicit provider/model in payload', () async {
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

  group('commit idempotency and error propagation', () {
    test('repeated commits send identical payloads (no draft mutation)', () async {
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
      // Draft unchanged by commit
      expect(commit.draft.companionName, isNull);
      expect(commit.draft.personaCardId, 'aria');
    });

    test('rpc failure propagates DaemonClientException and sends one call', () async {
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
        throwsA(
          same(boom),
        ),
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

    test('non-string companionName in draft falls back to starter name', () {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      // Draft getter returns null for non-String, hitting line 45 path.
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
  });
}
