// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend llm.complete roundtrip with the real DaemonClient over
// an in-memory ScriptedTransport. No socket, no daemon, no device.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';

import 'support/fakes.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

final Map<String, dynamic> _healthyCore = <String, dynamic>{
  'app': 'anima-daemon',
  'version': '0.1.0',
  'coreAvailable': true,
  'storeAvailable': true,
  'storeHealth': 'ok',
  'protocol': 'airi-channel/1',
  'sessionCount': 3,
  'messageCount': 12,
};

Future<(DaemonClient, ScriptedTransport)> _connectedClient() async {
  final fake = ScriptedTransport();
  final client = DaemonClient(
    transportFactory: () => fake,
    authTimeout: const Duration(seconds: 2),
    rpcTimeout: const Duration(seconds: 2),
  );
  addTearDown(client.dispose);

  final connecting = client.connect(
    const ConnectionSettings(authToken: 'tok'),
  );
  await _pump();
  fake.receive('{"type":"auth","ok":true}');
  await _pump();
  final probe = jsonDecode(fake.sent[1]) as Map<String, dynamic>;
  expect(probe['action'], 'core.status');
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'core.status',
      'ok': true,
      'data': _healthyCore,
      'id': probe['id'],
    }),
  );
  await connecting;
  expect(client.snapshot.state, DaemonConnectionState.connected);
  return (client, fake);
}

void _replyOk(ScriptedTransport fake, Map<String, dynamic> frame, Object? data) {
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'llm.complete',
      'ok': true,
      'data': data,
      'id': frame['id'],
    }),
  );
}

void main() {
  test('llmComplete emits llm.complete verb with full payload and decodes '
      'text/json/finishReason', () async {
    final (client, fake) = await _connectedClient();
    final sentBefore = fake.sent.length;

    final result = client.llmComplete(
      messages: <Map<String, dynamic>>[
        <String, dynamic>{'role': 'system', 'content': 'Be terse.'},
        <String, dynamic>{'role': 'user', 'content': 'Say hi.'},
      ],
      providerId: 'openai',
      model: 'gpt-4o-mini',
      schema: <String, dynamic>{'type': 'object'},
      responseFormat: 'json',
      temperature: 0.2,
      maxTokens: 128,
      timeoutMs: 30000,
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'llm.complete');
    expect(frame['payload'], <String, dynamic>{
      'messages': <Map<String, dynamic>>[
        <String, dynamic>{'role': 'system', 'content': 'Be terse.'},
        <String, dynamic>{'role': 'user', 'content': 'Say hi.'},
      ],
      'providerId': 'openai',
      'model': 'gpt-4o-mini',
      'schema': <String, dynamic>{'type': 'object'},
      'responseFormat': 'json',
      'temperature': 0.2,
      'maxTokens': 128,
      'timeoutMs': 30000,
    });
    expect(frame['id'], isA<int>());

    _replyOk(fake, frame, <String, dynamic>{
      'text': '{"reply":"hi"}',
      'json': <String, dynamic>{'reply': 'hi'},
      'finishReason': 'stop',
      'providerId': 'openai',
      'model': 'gpt-4o-mini',
    });

    final decoded = await result;
    expect(decoded.text, '{"reply":"hi"}');
    expect(decoded.json, <String, dynamic>{'reply': 'hi'});
    expect(decoded.finishReason, 'stop');
    expect(decoded.providerId, 'openai');
    expect(decoded.model, 'gpt-4o-mini');
  });

  test('llmComplete omits null optional payload fields', () async {
    final (client, fake) = await _connectedClient();

    final result = client.llmComplete(
      messages: <Map<String, dynamic>>[
        <String, dynamic>{'role': 'user', 'content': 'Hello'},
      ],
    );
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'llm.complete');
    expect(frame['payload'], <String, dynamic>{
      'messages': <Map<String, dynamic>>[
        <String, dynamic>{'role': 'user', 'content': 'Hello'},
      ],
    });
    expect(frame['id'], isA<int>());

    _replyOk(fake, frame, <String, dynamic>{
      'text': 'Hello!',
      'providerId': 'anthropic',
      'model': 'claude-sonnet-4',
    });

    final decoded = await result;
    expect(decoded.text, 'Hello!');
    expect(decoded.json, isNull);
    expect(decoded.finishReason, isNull);
    expect(decoded.providerId, 'anthropic');
    expect(decoded.model, 'claude-sonnet-4');
  });

  test('Optional completion fields do not leak across replies', () async {
    final (client, fake) = await _connectedClient();

    Future<LlmCompleteResult> reply(
      Map<String, dynamic> data,
    ) async {
      final pending = client.llmComplete(
        messages: <Map<String, dynamic>>[
          <String, dynamic>{'role': 'user', 'content': 'Hi'},
        ],
      );
      await _pump();
      final frame =
          jsonDecode(fake.sent.last) as Map<String, dynamic>;
      _replyOk(fake, frame, data);
      return pending;
    }

    final rich = await reply(<String, dynamic>{
      'text': '{"reply":"rich"}',
      'json': <String, dynamic>{'reply': 'rich'},
      'finishReason': 'stop',
      'providerId': 'openai',
      'model': 'gpt-4o-mini',
    });
    expect(rich.text, '{"reply":"rich"}');
    expect(rich.json, <String, dynamic>{'reply': 'rich'});
    expect(rich.finishReason, 'stop');
    expect(rich.providerId, 'openai');
    expect(rich.model, 'gpt-4o-mini');

    final minimal = await reply(<String, dynamic>{
      'text': 'plain',
      'providerId': 'anthropic',
      'model': 'claude-sonnet-4',
    });
    expect(minimal.text, 'plain');
    expect(minimal.json, isNull);
    expect(minimal.finishReason, isNull);
    expect(minimal.providerId, 'anthropic');
    expect(minimal.model, 'claude-sonnet-4');
  });

  test('llmComplete promotes rpc error reply to DaemonClientException',
      () async {
    final (client, fake) = await _connectedClient();

    final result = client.llmComplete(
      messages: <Map<String, dynamic>>[
        <String, dynamic>{'role': 'user', 'content': 'Hello'},
      ],
    );
    await _pump();

    final expectation = expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having(
              (e) => e.kind,
              'kind',
              DaemonFailureKind.rpc,
            )
            .having((e) => e.code, 'code', 'provider_unavailable')
            .having((e) => e.message, 'message', 'no llm provider'),
      ),
    );
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'llm.complete');
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'llm.complete',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'provider_unavailable',
          'message': 'no llm provider',
        },
        'id': frame['id'],
      }),
    );
    await expectation;
  });

  test('llmComplete rejects non-string finishReason as protocol failure',
      () async {
    final (client, fake) = await _connectedClient();

    final result = client.llmComplete(
      messages: <Map<String, dynamic>>[
        <String, dynamic>{'role': 'user', 'content': 'Hello'},
      ],
    );
    await _pump();
    final expectation = expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.protocol)
            .having(
              (e) => e.message,
              'message',
              'Invalid finishReason in llm.complete reply.',
            ),
      ),
    );
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'llm.complete');
    _replyOk(fake, frame, <String, dynamic>{
      'text': 'Hello!',
      'json': <String, dynamic>{'reply': 'hi'},
      'finishReason': 42,
      'providerId': 'openai',
      'model': 'gpt-4o-mini',
    });
    await expectation;
  });
}
