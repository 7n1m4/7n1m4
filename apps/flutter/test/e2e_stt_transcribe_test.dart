// SPDX-License-Identifier: MIT

// Frontend-backend stt.transcribe roundtrip with the real DaemonClient over
// an in-memory ScriptedTransport. No socket, no daemon, no device.

import 'dart:convert';
import 'dart:typed_data';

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

  test('full dictation fits the channel and oversized requests leave it usable', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(transportFactory: () => fake);
    addTearDown(client.dispose);
    await _connect(client, fake);
    final before = fake.sent.length;
    const limit = 1 << 20;
    final audio = base64Encode(Uint8List(24 * 16000 * 2));
    final rejected = throwsA(isA<DaemonClientException>().having(
      (error) => error.message,
      'reason',
      contains('1 MiB request limit'),
    ));
    // The UTF-16 length fits, but the serialized UTF-8 metadata does not.
    await expectLater(client.sttTranscribe(audio: audio, model: '話' * 8300), rejected);
    // Base64 fits by itself; the RPC envelope alone takes this clip over.
    await expectLater(client.sttTranscribe(data: 'A' * (limit - 4)), rejected);
    await expectLater(client.sttTranscribe(audio: 'A' * (limit + 4)), rejected);
    expect(fake.sent, hasLength(before));
    expect(fake.connected, isTrue);
    final result = client.sttTranscribe(
      audio: audio,
      sampleRate: 16000,
      providerId: 'openai-compatible-audio-transcription:primary',
      model: 'transcribe',
    );
    await _pump();
    expect(fake.sent, hasLength(before + 1));
    expect(utf8.encode(fake.sent.last).length, lessThanOrEqualTo(limit));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['payload']['audio'], audio);
    fake.receive(jsonEncode({
      'type': 'rpc', 'action': 'stt.transcribe', 'id': frame['id'],
      'ok': true, 'data': {'text': 'all words'},
    }));
    expect(await result, 'all words');
  });

  test('partial or mismatched cloud guards never send audio', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(transportFactory: () => fake);
    addTearDown(client.dispose);
    await _connect(client, fake);
    final before = fake.sent.length;
    const family = 'openai-compatible-audio-transcription';
    const named = '$family:desk';
    for (final (original, exact, revision) in <(String?, String?, int?)>[
      (null, named, 1),
      (family, null, 1),
      (family, named, null),
      (family, named, 0),
      (family, family, 1),
      (family, 'openai-audio-transcription:desk', 1),
      (named, '$family:*', 1),
      ('$family:*', named, 1),
      ('whisper-local', named, 1),
    ]) {
      await expectLater(
        client.sttTranscribe(
          audio: 'AQI=',
          providerId: original,
          expectedProviderId: exact,
          expectedUpdatedAt: revision,
        ),
        throwsA(isA<DaemonClientException>().having(
          (error) => error.kind, 'kind', DaemonFailureKind.protocol,
        )),
      );
    }
    expect(fake.sent, hasLength(before));
  });

  test('the 1 MiB frame includes the reviewed account and permits a full guarded take', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(transportFactory: () => fake);
    addTearDown(client.dispose);
    await _connect(client, fake);
    final before = fake.sent.length;
    const family = 'openai-compatible-audio-transcription';
    final audio = base64Encode(Uint8List(24 * 16000 * 2));
    await expectLater(
      client.sttTranscribe(
        audio: audio,
        providerId: family,
        expectedProviderId: '$family:${'話' * 8200}',
        expectedUpdatedAt: 123,
      ),
      throwsA(isA<DaemonClientException>().having(
        (error) => error.message, 'reason', contains('1 MiB request limit'),
      )),
    );
    expect(fake.sent, hasLength(before));
    final result = client.sttTranscribe(
      audio: audio,
      sampleRate: 16000,
      providerId: family,
      expectedProviderId: '$family:*',
      expectedUpdatedAt: 123,
    );
    await _pump();
    expect(fake.sent, hasLength(before + 1));
    expect(utf8.encode(fake.sent.last).length, lessThanOrEqualTo(1 << 20));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['payload'], {
      'audio': audio,
      'sample_rate': 16000,
      'providerId': family,
      'expectedProviderId': '$family:*',
      'expectedUpdatedAt': 123,
    });
    fake.receive(jsonEncode({
      'type': 'rpc', 'action': 'stt.transcribe', 'id': frame['id'],
      'ok': true, 'data': {'text': 'reviewed words'},
    }));
    expect(await result, 'reviewed words');
  });

  test('retired voice routes never send text or audio', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(transportFactory: () => fake);
    addTearDown(client.dispose);
    await _connect(client, fake);
    final before = fake.sent.length;
    for (final id in ['deepgram-transcription:old', 'browser', '', 'unknown']) {
      await expectLater(
        client.sttTranscribe(providerId: id, audio: 'AQI='),
        throwsA(isA<DaemonClientException>().having(
          (error) => error.message,
          'rejection',
          contains('supported transcription provider'),
        )),
      );
    }
    await expectLater(
      client.sttTranscribe(
        providerId: 'openai-compatible-audio-transcription:desk',
        model: '/home/private/whisper.bin',
        audio: 'AQI=',
      ),
      throwsA(isA<DaemonClientException>().having(
        (error) => error.message,
        'rejection',
        allOf(contains('hosted model'), isNot(contains('/home/private'))),
      )),
    );
    await expectLater(
      client.speechSynthesize(providerId: 'google-gemini-audio-speech:old', text: 'private'),
      throwsA(isA<DaemonClientException>().having(
        (error) => error.message,
        'rejection',
        contains('supported speech provider'),
      )),
    );
    expect(fake.sent, hasLength(before));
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
