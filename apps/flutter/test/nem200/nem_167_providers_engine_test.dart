// SPDX-License-Identifier: MIT

// Deterministic edge-case coverage for
// features/providers/providers_engine.dart:
// provider filtering (registry/voices/capabilities/catalog),
// credential masking/validation state (validate/credential fields),
// primary selection (getInstance composite id/isPrimary),
// and error edge cases (_dataMap protocol rejection).
// No socket, no daemon: every reply is fabricated through a FakeChatClient.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/providers/providers_engine.dart';

import '../support/fakes.dart';

typedef _Call = ({String action, Map<String, dynamic>? payload});

FakeChatClient _clientFor(
  RpcReply Function(String action, Map<String, dynamic>? payload) handler, {
  List<_Call>? calls,
}) {
  final client = FakeChatClient()
    ..onCall = (action, payload) {
      calls?.add((action: action, payload: payload));
      return handler(action, payload);
    };
  return client;
}

RpcReply okWith(Object? data, [String action = 'providers.get_instance']) =>
    RpcReply(action: action, ok: true, data: data);

void main() {
  group('_dataMap rejects non-map reply data', () {
    test('get_instance with string data throws protocol error naming action', () async {
      final client = _clientFor((_, _) => okWith('not-a-map'));
      await expectLater(
        client.providersGetInstance('openai'),
        throwsA(
          isA<DaemonClientException>()
              .having((e) => e.kind, 'kind', DaemonFailureKind.protocol)
              .having(
                (e) => e.message,
                'message',
                contains('Invalid providers.get_instance reply.'),
              ),
        ),
      );
    });

    test('catalog with null data throws protocol error naming catalog action', () async {
      final client = _clientFor((_, _) => okWith(null, 'providers.catalog'));
      await expectLater(
        client.providersCatalog(),
        throwsA(
          isA<DaemonClientException>()
              .having((e) => e.kind, 'kind', DaemonFailureKind.protocol)
              .having(
                (e) => e.message,
                'message',
                'Invalid providers.catalog reply.',
              ),
        ),
      );
    });

    test('validate with list data throws protocol error naming validate action', () async {
      final client = _clientFor((_, _) => okWith(const <Object?>[1, 2], 'providers.validate'));
      await expectLater(
        client.providersValidate(definitionId: 'def-1'),
        throwsA(
          isA<DaemonClientException>()
              .having((e) => e.kind, 'kind', DaemonFailureKind.protocol)
              .having((e) => e.message, 'message', contains('providers.validate')),
        ),
      );
    });
  });

  group('getInstance primary selection and composite id', () {
    test('snake_case is_primary is read alongside camelCase isPrimary', () async {
      final client = _clientFor((_, _) => okWith({
        'id': 'openai',
        'instance_id': 'work',
        'is_primary': true,
      }));
      final instance = await client.providersGetInstance('openai', instanceId: 'work');
      expect(instance.compositeId, 'openai:work');
      expect(instance.isPrimary, isTrue);
    });

    test('camelCase or snake_case isPrimary both set the flag', () async {
      final client = _clientFor((_, _) => okWith({'id': 'openai', 'isPrimary': false, 'is_primary': true}));
      final instance = await client.providersGetInstance('openai');
      expect(instance.compositeId, 'openai');
      expect(instance.isPrimary, isTrue);
    });

    test('isPrimary true via camelCase alone sets the flag', () async {
      final client = _clientFor((_, _) => okWith({'id': 'openai', 'isPrimary': true}));
      final instance = await client.providersGetInstance('openai');
      expect(instance.isPrimary, isTrue);
    });

    test('updatedAt non-numeric yields 0 and missing fields default empty', () async {
      final client = _clientFor((_, _) => okWith({'id': 'openai', 'updatedAt': 'now'}));
      final instance = await client.providersGetInstance('openai');
      expect(instance.id, 'openai');
      expect(instance.kind, '');
      expect(instance.config, isEmpty);
      expect(instance.enabled, isFalse);
      expect(instance.updatedAtMs, 0);
      expect(instance.instanceId, '');
      expect(instance.label, '');
      expect(instance.isPrimary, isFalse);
    });
  });

  group('validate credential masking and verdict state', () {
    test('force and instanceId are both omitted when empty/false', () async {
      final calls = <_Call>[];
      final client = _clientFor(
        (action, _) => okWith({'valid': true, 'reason': 'ok'}, action),
        calls: calls,
      );
      final verdict = await client.providersValidate(definitionId: 'def-1', instanceId: '', force: false);
      expect(calls.single.action, 'providers.validate');
      expect(calls.single.payload, {'definitionId': 'def-1'});
      expect(verdict.valid, isTrue);
      expect(verdict.reason, 'ok');
      expect(verdict.hasCredentials, isFalse);
      expect(verdict.cached, isFalse);
    });

    test('hasCredentials and cached parse from wire verdict', () async {
      final client = _clientFor((_, _) => okWith({
        'valid': false,
        'reason': 'missing key',
        'hasCredentials': true,
        'cached': true,
      }));
      final verdict = await client.providersValidate(definitionId: 'def-1', force: true);
      expect(verdict.valid, isFalse);
      expect(verdict.reason, 'missing key');
      expect(verdict.hasCredentials, isTrue);
      expect(verdict.cached, isTrue);
    });
  });

  group('provider filtering: voices, capabilities, registry', () {
    test('voices provider override and empty list for non-list/missing voices', () async {
      final client = _clientFor((action, _) => okWith({
        'provider': 'kokoro',
        'voices': 'not-a-list',
      }, action));
      final (provider, voices) = await client.providersVoices('openai');
      expect(provider, 'kokoro');
      expect(voices, isEmpty);
    });

    test('capabilities absent booleans default false and tasks default empty', () async {
      final client = _clientFor((_, _) => okWith({'providerId': 'kokoro'}));
      final caps = await client.providersCapabilities('kokoro');
      expect(caps.providerId, 'kokoro');
      expect(caps.category, '');
      expect(caps.tasks, isEmpty);
      expect(caps.chat, isFalse);
      expect(caps.streaming, isFalse);
      expect(caps.tools, isFalse);
      expect(caps.speechSynthesize, isFalse);
      expect(caps.requiresApiKey, isFalse);
    });

    test('registry missing providers yields empty list and entries default absent fields', () async {
      final client = _clientFor((_, _) => okWith({'providers': 'not-a-list'}));
      final registry = await client.providersRegistry();
      expect(registry.version, 0);
      expect(registry.providers, isEmpty);
    });

    test('registry entry credentials and absent fields stay null/empty', () async {
      final client = _clientFor((_, _) => okWith({
        'providers': [
          {
            'id': 'chat-gpt',
            'label': 'Chat GPT',
            'category': 'chat',
            'credentials': [
              {'key': 'api_key', 'label': 'API key', 'secret': true, 'required': true},
              {'key': 'org', 'label': 'Org', 'secret': false, 'required': false},
            ],
            'compat': {'note': 'gated'},
          },
          {'id': 'bare', 'label': 'Bare', 'category': 'speech'},
        ],
      }));
      final registry = await client.providersRegistry();
      expect(registry.providers, hasLength(2));
      final entry = registry.providers.first;
      expect(entry.id, 'chat-gpt');
      expect(entry.category, 'chat');
      expect(entry.kind, '');
      expect(entry.baseUrl, isNull);
      expect(entry.defaultModel, isNull);
      expect(entry.requiresApiKey, isFalse);
      expect(entry.credentials, hasLength(2));
      expect(entry.credentials.first.key, 'api_key');
      expect(entry.credentials.first.secret, isTrue);
      expect(entry.credentials.first.required, isTrue);
      expect(entry.compatNote, 'gated');
      final bare = registry.providers.last;
      expect(bare.credentials, isEmpty);
      expect(bare.compatNote, isNull);
    });
  });

  group('credential field flags', () {
    test('credential field secret and required default false', () {
      final field = ProviderCredentialField.fromJson({'key': 'api_key', 'label': 'API key'});
      expect(field.key, 'api_key');
      expect(field.label, 'API key');
      expect(field.secret, isFalse);
      expect(field.required, isFalse);
    });
  });

  group('voice designs and lifecycle edge cases', () {
    test('save without a stored design returns an empty-id design (never copies from request)', () async {
      final client = _clientFor((_, _) => okWith(<String, dynamic>{}));
      final design = await client.providersVoiceDesignsSave('kokoro', {'name': 'draft'});
      expect(design.id, '');
      expect(design.name, '');
      expect(design.designPrompt, '');
      expect(design.provider, '');
    });

    test('delete returns false when deleted is absent or not true', () async {
      final client = _clientFor((_, _) => okWith(<String, dynamic>{'deleted': false}));
      expect(await client.providersVoiceDesignsDelete('kokoro', 'd1'), isFalse);
      final client2 = _clientFor((_, _) => okWith(<String, dynamic>{}));
      expect(await client2.providersVoiceDesignsDelete('kokoro', 'd2'), isFalse);
    });

    test('load_model and dispose_instance report loaded/disposed flags', () async {
      final client = _clientFor((action, _) => okWith({
        'providerId': 'kokoro',
        'loaded': true,
        'disposed': action == 'providers.dispose_instance',
        'note': 'ok',
      }));
      final loaded = await client.providersLoadModel('kokoro');
      expect(loaded.providerId, 'kokoro');
      expect(loaded.loaded, isTrue);
      expect(loaded.disposed, isFalse);
      expect(loaded.note, 'ok');

      final disposed = await client.providersDisposeInstance('kokoro');
      expect(disposed.disposed, isTrue);
    });
  });

  group('catalog opaque sections', () {
    test('missing sections default empty and non-map counts default empty', () async {
      final client = _clientFor((_, _) => okWith({'version': '1', 'counts': 42}));
      final catalog = await client.providersCatalog();
      expect(catalog.version, '1');
      expect(catalog.counts, isEmpty);
      expect(catalog.platforms, isEmpty);
      expect(catalog.models, isEmpty);
    });
  });
}
