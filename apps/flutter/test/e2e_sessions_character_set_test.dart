// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend sessions.character.set roundtrip with the real
// DaemonClient over an in-memory ScriptedTransport. No socket, no daemon.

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

DaemonClient _client(ScriptedTransport fake) {
  final client = DaemonClient(
    transportFactory: () => fake,
    authTimeout: const Duration(seconds: 2),
    rpcTimeout: const Duration(seconds: 2),
  );
  addTearDown(client.dispose);
  return client;
}

Map<String, dynamic> _requestFrame(ScriptedTransport fake) =>
    jsonDecode(fake.sent.last) as Map<String, dynamic>;

void _expectSetFrame(
  Map<String, dynamic> frame,
  String sessionId,
  String characterId,
) {
  expect(frame['type'], 'rpc');
  expect(frame['action'], 'sessions.character.set');
  expect(frame['payload'], <String, dynamic>{
    'session_id': sessionId,
    'character_id': characterId,
  });
  expect(frame['id'], isA<int>());
}

void _replyOk(ScriptedTransport fake, Object? id, Object? data) {
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'sessions.character.set',
      'ok': true,
      'data': data,
      'id': id,
    }),
  );
}

void main() {
  test('sessionsCharacterSet emits verb, snake_case payload, decodes reply',
      () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    await _connect(client, fake);

    final sentBefore = fake.sent.length;
    final result = client.sessionsCharacterSet('sess-1', 'char-9');
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = _requestFrame(fake);
    _expectSetFrame(frame, 'sess-1', 'char-9');

    _replyOk(fake, frame['id'], <String, dynamic>{
      'character_id': 'char-9',
    });

    expect(await result, 'char-9');
  });

  test('sessionsCharacterSet propagates an rpc error reply', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    await _connect(client, fake);

    final result = client.sessionsCharacterSet('sess-2', 'char-10');
    final expectation = expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
            .having((e) => e.code, 'code', 'not_found')
            .having((e) => e.message, 'message', 'no such session'),
      ),
    );
    await _pump();
    final frame = _requestFrame(fake);
    _expectSetFrame(frame, 'sess-2', 'char-10');

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'sessions.character.set',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'not_found',
          'message': 'no such session',
        },
        'id': frame['id'],
      }),
    );

    await expectation;
  });
}
