// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend vision.describe roundtrip with the real DaemonClient over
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
      'action': 'vision.describe',
      'ok': true,
      'data': data,
      'id': frame['id'],
    }),
  );
}

void main() {
  test('visionDescribe emits vision.describe verb with full payload and '
      'decodes the caption reply', () async {
    final (client, fake) = await _connectedClient();
    final sentBefore = fake.sent.length;

    final result = client.visionDescribe(
      imageB64: 'aGVsbG8=',
      mimeType: 'image/png',
      providerId: 'openai',
      model: 'gpt-4o-mini',
      prompt: 'Describe this image.',
      timeoutMs: 30000,
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'vision.describe');
    expect(frame['payload'], <String, dynamic>{
      'imageB64': 'aGVsbG8=',
      'mimeType': 'image/png',
      'providerId': 'openai',
      'model': 'gpt-4o-mini',
      'prompt': 'Describe this image.',
      'timeoutMs': 30000,
    });
    expect(frame['id'], isA<int>());

    _replyOk(fake, frame, <String, dynamic>{
      'caption': 'A red square on a white background.',
      'finishReason': 'stop',
      'providerId': 'openai',
      'model': 'gpt-4o-mini',
    });

    final decoded = await result;
    expect(decoded.caption, 'A red square on a white background.');
    expect(decoded.finishReason, 'stop');
    expect(decoded.providerId, 'openai');
    expect(decoded.model, 'gpt-4o-mini');
  });

  test('visionDescribe omits null optional payload fields', () async {
    final (client, fake) = await _connectedClient();

    final result = client.visionDescribe(
      imageB64: 'aGVsbG8=',
      mimeType: 'image/jpeg',
    );
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'vision.describe');
    expect(frame['payload'], <String, dynamic>{
      'imageB64': 'aGVsbG8=',
      'mimeType': 'image/jpeg',
    });
    expect(frame['id'], isA<int>());

    _replyOk(fake, frame, <String, dynamic>{
      'caption': 'A plain image.',
      'providerId': 'anthropic',
      'model': 'claude-sonnet-4',
    });

    final decoded = await result;
    expect(decoded.caption, 'A plain image.');
    expect(decoded.finishReason, isNull);
    expect(decoded.providerId, 'anthropic');
    expect(decoded.model, 'claude-sonnet-4');
  });

  test('Successive images use independent options', () async {
    final (client, fake) = await _connectedClient();

    final first = client.visionDescribe(
      imageB64: 'QQ==',
      mimeType: 'image/png',
      providerId: 'openai',
      model: 'gpt-4o-mini',
      prompt: 'First image.',
      timeoutMs: 10000,
    );
    await _pump();
    final firstFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(firstFrame['payload'], <String, dynamic>{
      'imageB64': 'QQ==',
      'mimeType': 'image/png',
      'providerId': 'openai',
      'model': 'gpt-4o-mini',
      'prompt': 'First image.',
      'timeoutMs': 10000,
    });
    _replyOk(fake, firstFrame, <String, dynamic>{
      'caption': 'First caption.',
      'finishReason': 'stop',
      'providerId': 'openai',
      'model': 'gpt-4o-mini',
    });
    final firstDecoded = await first;
    expect(firstDecoded.caption, 'First caption.');
    expect(firstDecoded.providerId, 'openai');
    expect(firstDecoded.model, 'gpt-4o-mini');

    final second = client.visionDescribe(
      imageB64: 'Qg==',
      mimeType: 'image/jpeg',
      providerId: 'anthropic',
      model: 'claude-sonnet-4',
      prompt: 'Second image.',
      timeoutMs: 45000,
    );
    await _pump();
    final secondFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(secondFrame['type'], 'rpc');
    expect(secondFrame['action'], 'vision.describe');
    expect(secondFrame['id'], isNot(firstFrame['id']));
    expect(secondFrame['payload'], <String, dynamic>{
      'imageB64': 'Qg==',
      'mimeType': 'image/jpeg',
      'providerId': 'anthropic',
      'model': 'claude-sonnet-4',
      'prompt': 'Second image.',
      'timeoutMs': 45000,
    });
    _replyOk(fake, secondFrame, <String, dynamic>{
      'caption': 'Second caption.',
      'finishReason': 'length',
      'providerId': 'anthropic',
      'model': 'claude-sonnet-4',
    });
    final secondDecoded = await second;
    expect(secondDecoded.caption, 'Second caption.');
    expect(secondDecoded.finishReason, 'length');
    expect(secondDecoded.providerId, 'anthropic');
    expect(secondDecoded.model, 'claude-sonnet-4');
  });

  test('visionDescribe promotes rpc error reply to DaemonClientException',
      () async {
    final (client, fake) = await _connectedClient();

    final result = client.visionDescribe(
      imageB64: 'aGVsbG8=',
      mimeType: 'image/png',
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
            .having((e) => e.message, 'message', 'no vision provider'),
      ),
    );
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'vision.describe');
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'vision.describe',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'provider_unavailable',
          'message': 'no vision provider',
        },
        'id': frame['id'],
      }),
    );
    await expectation;
  });

  test('visionDescribe rejects a reply with a non-string finishReason',
      () async {
    final (client, fake) = await _connectedClient();

    final result = client.visionDescribe(
      imageB64: 'aGVsbG8=',
      mimeType: 'image/png',
    );
    final expectation = expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having(
              (e) => e.kind,
              'kind',
              DaemonFailureKind.protocol,
            )
            .having(
              (e) => e.message,
              'message',
              'Invalid finishReason in vision.describe reply.',
            ),
      ),
    );
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'vision.describe');
    _replyOk(fake, frame, <String, dynamic>{
      'caption': 'A red square.',
      'finishReason': 42,
      'providerId': 'openai',
      'model': 'gpt-4o-mini',
    });

    await expectation;
  });

  test('visionDescribe rejects an otherwise valid reply missing caption',
      () async {
    final (client, fake) = await _connectedClient();

    final result = client.visionDescribe(
      imageB64: 'aGVsbG8=',
      mimeType: 'image/png',
    );
    final expectation = expectLater(
      result,
      throwsA(
        isA<DaemonClientException>().having(
          (e) => e.kind,
          'kind',
          DaemonFailureKind.protocol,
        ),
      ),
    );
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'vision.describe');
    _replyOk(fake, frame, <String, dynamic>{
      'finishReason': 'stop',
      'providerId': 'openai',
      'model': 'gpt-4o-mini',
    });

    await expectation;
  });
}
