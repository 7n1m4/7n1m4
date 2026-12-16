// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/providers/providers_engine.dart';

import '../support/fakes.dart';

typedef _Call = ({String action, Map<String, dynamic>? payload});

void main() {
  final clients = <FakeChatClient>[];

  FakeChatClient clientFor(
    RpcReply Function(String action, Map<String, dynamic>? payload) handler, {
    List<_Call>? calls,
  }) {
    final client = FakeChatClient()
      ..onCall = (action, payload) {
        calls?.add((action: action, payload: payload));
        return handler(action, payload);
      };
    clients.add(client);
    return client;
  }

  RpcReply okWith(Object? data, [String action = 'providers.get_instance']) =>
      RpcReply(action: action, ok: true, data: data);

  tearDown(() {
    for (final client in clients) {
      client.dispose();
    }
    clients.clear();
  });

  group('_dataMap rejects non-map reply data (lines 15-16)', () {
    test('get_instance with string data throws protocol error naming action', () async {
      final client = clientFor((_, _) => okWith('not-a-map'));
      await expectLater(
        client.providersGetInstance('openai'),
        throwsA(
          isA<DaemonClientException>()
              .having((e) => e.kind, 'kind', DaemonFailureKind.protocol)
              .having((e) => e.message, 'message', contains('Invalid providers.get_instance reply.')),
        ),
      );
    });

    test('catalog with null data throws protocol error naming catalog action', () async {
      final client = clientFor((_, _) => okWith(null, 'providers.catalog'));
      await expectLater(
        client.providersCatalog(),
        throwsA(
          isA<DaemonClientException>()
              .having((e) => e.kind, 'kind', DaemonFailureKind.protocol)
              .having((e) => e.message, 'message', 'Invalid providers.catalog reply.'),
        ),
      );
    });

    test('validate with list data throws protocol error naming validate action', () async {
      final client = clientFor((_, _) => okWith(const <Object?>[1, 2], 'providers.validate'));
      await expectLater(
        client.providersValidate(definitionId: 'def-1'),
        throwsA(
          isA<DaemonClientException>()
              .having((e) => e.kind, 'kind', DaemonFailureKind.protocol)
              .having((e) => e.message, 'message', contains('providers.validate')),
        ),
      );
    });

    test('numeric data is also rejected rather than parsed as empty instance', () async {
      final client = clientFor((_, _) => okWith(42));
      await expectLater(
        client.providersGetInstance('openai', instanceId: 'work'),
        throwsA(isA<DaemonClientException>().having((e) => e.kind, 'kind', DaemonFailureKind.protocol)),
      );
    });
  });

  group('providersGetInstance instanceId payload (lines 34-35)', () {
    test('non-empty instanceId is sent alongside providerId', () async {
      final calls = <_Call>[];
      final client = clientFor(
        (action, _) => okWith(
          <String, dynamic>{'id': 'openai', 'instanceId': 'work', 'config': <String, dynamic>{}},
          action,
        ),
        calls: calls,
      );
      final instance = await client.providersGetInstance('openai', instanceId: 'work');
      expect(calls, hasLength(1));
      expect(calls.single.action, 'providers.get_instance');
      expect(calls.single.payload, {'providerId': 'openai', 'instanceId': 'work'});
      expect(instance.compositeId, 'openai:work');
    });

    test('empty instanceId is omitted (legacy row)', () async {
      final calls = <_Call>[];
      final client = clientFor((action, _) => okWith(<String, dynamic>{'id': 'openai'}, action), calls: calls);
      await client.providersGetInstance('openai', instanceId: '');
      expect(calls.single.payload, {'providerId': 'openai'});
      expect(calls.single.payload, isNot(contains('instanceId')));
    });

    test('omitted instanceId stays omitted', () async {
      final calls = <_Call>[];
      final client = clientFor((action, _) => okWith(<String, dynamic>{'id': 'openai'}, action), calls: calls);
      await client.providersGetInstance('openai');
      expect(calls.single.payload, {'providerId': 'openai'});
    });
  });

  group('providersValidate instanceId and force payload (lines 53-55)', () {
    test('non-empty instanceId and force:true are both sent', () async {
      final calls = <_Call>[];
      final client = clientFor(
        (action, _) => okWith(<String, dynamic>{'valid': true, 'reason': 'ok'}, action),
        calls: calls,
      );
      final verdict = await client.providersValidate(definitionId: 'def-1', instanceId: 'work', force: true);
      expect(calls.single.action, 'providers.validate');
      expect(calls.single.payload, {'definitionId': 'def-1', 'instanceId': 'work', 'force': true});
      expect(verdict.valid, isTrue);
      expect(verdict.reason, 'ok');
    });

    test('empty instanceId and force:false are both omitted', () async {
      final calls = <_Call>[];
      final client = clientFor((action, _) => okWith(<String, dynamic>{'valid': false}, action), calls: calls);
      await client.providersValidate(definitionId: 'def-1', instanceId: '', force: false);
      expect(calls.single.payload, {'definitionId': 'def-1'});
    });

    test('force:true without instanceId sends only definitionId and force', () async {
      final calls = <_Call>[];
      final client = clientFor((action, _) => okWith(<String, dynamic>{'valid': true}, action), calls: calls);
      await client.providersValidate(definitionId: 'def-1', force: true);
      expect(calls.single.payload, {'definitionId': 'def-1', 'force': true});
    });
  });

  group('ProviderVoice compatibleModels mapping (line 259)', () {
    test('list models are stringified element-wise, preserving order', () {
      final voice = ProviderVoice.fromJson(<String, dynamic>{
        'id': 'v1',
        'name': 'Voice One',
        'provider': 'kokoro',
        'compatibleModels': <Object?>['kokoro-v1', 42, true],
      });
      expect(voice.compatibleModels, ['kokoro-v1', '42', 'true']);
    });

    test('missing compatibleModels yields empty list, not null', () {
      final voice = ProviderVoice.fromJson(<String, dynamic>{'id': 'v1', 'name': 'V', 'provider': 'p'});
      expect(voice.compatibleModels, isEmpty);
    });

    test('non-list compatibleModels yields empty list', () {
      final voice = ProviderVoice.fromJson(<String, dynamic>{
        'id': 'v1',
        'name': 'V',
        'provider': 'p',
        'compatibleModels': 'kokoro-v1',
      });
      expect(voice.compatibleModels, isEmpty);
    });

    test('empty compatibleModels list stays empty', () {
      final voice = ProviderVoice.fromJson(<String, dynamic>{
        'id': 'v1',
        'name': 'V',
        'provider': 'p',
        'compatibleModels': const <Object?>[],
      });
      expect(voice.compatibleModels, isEmpty);
    });

    test('providersVoices surfaces mapped models from the wire reply', () async {
      final client = clientFor(
        (action, _) => okWith(<String, dynamic>{
          'provider': 'kokoro',
          'voices': <Object?>[
            <String, dynamic>{
              'id': 'v1',
              'name': 'Voice One',
              'provider': 'kokoro',
              'compatibleModels': <Object?>['m-a', 7],
              'languages': <Object?>[
                <String, dynamic>{'code': 'en'},
                <String, dynamic>{'code': ''},
              ],
            },
            'not-a-map',
          ],
        }, action),
      );
      final (provider, voices) = await client.providersVoices('kokoro');
      expect(provider, 'kokoro');
      expect(voices, hasLength(1));
      expect(voices.single.compatibleModels, ['m-a', '7']);
      expect(voices.single.languages, ['en']);
    });
  });
}
