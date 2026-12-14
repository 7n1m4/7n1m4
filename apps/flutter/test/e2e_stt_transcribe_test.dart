// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend stt.transcribe roundtrip with the real DaemonClient over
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

Future<void> _connect(DaemonClient client, ScriptedTransport fake) async {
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
}

void main() {
  test('sttTranscribe emits stt.transcribe verb and decodes the transcript',
      () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final sentBefore = fake.sent.length;
    final result = client.sttTranscribe(
      path: '/tmp/clip.wav',
      audio: 'UklGRg==',
      sampleRate: 16000,
      language: 'en',
      providerId: 'whisper-local',
      model: 'small',
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'stt.transcribe');
    expect(frame['payload'], <String, dynamic>{
      'path': '/tmp/clip.wav',
      'audio': 'UklGRg==',
      'sample_rate': 16000,
      'language': 'en',
      'providerId': 'whisper-local',
      'model': 'small',
    });
    expect(frame['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stt.transcribe',
        'ok': true,
        'data': <String, dynamic>{'text': 'hello world'},
        'id': frame['id'],
      }),
    );

    expect(await result, 'hello world');
  });

  test('sttTranscribe rejects a reply without a string text field', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.sttTranscribe(data: 'UklGRg==');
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
    expect(frame['action'], 'stt.transcribe');
    expect(frame['payload'], <String, dynamic>{'data': 'UklGRg=='});

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stt.transcribe',
        'ok': true,
        'data': <String, dynamic>{'text': 42},
        'id': frame['id'],
      }),
    );

    await expectation;
  });

  test('Unicode transcription succeeds after invalid reply', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final invalid = client.sttTranscribe(data: 'UklGRg==');
    final expectation = expectLater(
      invalid,
      throwsA(
        isA<DaemonClientException>().having(
          (e) => e.kind,
          'kind',
          DaemonFailureKind.protocol,
        ),
      ),
    );
    await _pump();
    final invalidFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stt.transcribe',
        'ok': true,
        'data': <String, dynamic>{'text': 42},
        'id': invalidFrame['id'],
      }),
    );
    await expectation;

    final valid = client.sttTranscribe(data: 'UklGRg==');
    await _pump();
    final validFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(validFrame['action'], 'stt.transcribe');
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stt.transcribe',
        'ok': true,
        'data': <String, dynamic>{'text': 'こんにちは'},
        'id': validFrame['id'],
      }),
    );
    expect(await valid, 'こんにちは');
  });
}
